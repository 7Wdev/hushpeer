//! M1-review D8 (M1a §2.7, Q7 method with its control run): after a message is received and
//! committed through `hp_session::store::commit`, the previous state — which holds the receive
//! chain key that the message consumed — is in no database, WAL or journal file.
//!
//! The store is the unencrypted test store, so page contents are visible to the scan. The session
//! state column itself is still sealed: the raw chain key is never written in plaintext (checked in
//! every run). The marker for "the previous state" is therefore its sealed bytes; since M3 decision
//! 7 that is the session's `session.state_sealed` row, not the `engine_state` blob.
//!
//! Runs:
//! 1. `secure_delete = ON` (the store's setting), commit more than 1 s after the last checkpoint:
//!    the commit checkpoints, and the previous state must be gone.
//! 2. Control: the same, but the commit comes within the 1 s rate limit of M1a §2.7, so no
//!    checkpoint runs; the previous state must still be found (in the main file, while the WAL
//!    holds the new one). This shows the scan can see it.
//! 3. `secure_delete = OFF`, as the Q7 control: reported, not asserted. Replacing the one
//!    `engine_state` row frees the old blob's pages and the new blob reuses them at once, so the
//!    old bytes are overwritten either way; this control cannot show them.

use std::path::Path;

use hp_crypto::test_rng::TestRng;
use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_session::testkit::Drbg;
use hp_session::{store, Device, Event, Known};
use hp_store::Store;
use hp_wire::session::{ctype, ContentObject};

const T0: u64 = 1_764_000_000_000;

fn dev(i: u8) -> Device {
    Device::new([i; 32], [i; 16], XWingSecretKey::from_seed(SecretBytes::from_array([i; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([!i; 32])))
}
fn known(d: &Device) -> Known {
    let (spk_id, spk_pub) = d.spk_public();
    Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
}
fn emits(ev: Vec<Event>) -> Vec<[u8; 408]> {
    ev.into_iter().filter_map(|e| if let Event::Emit { envelope, .. } = e { Some(envelope) } else { None }).collect()
}
fn files(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut v = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if n.starts_with("hushpeer.db") {
            v.push((n, std::fs::read(e.path()).unwrap()));
        }
    }
    v
}
fn found(files: &[(String, Vec<u8>)], marker: &[u8]) -> Vec<String> {
    files.iter().filter(|(_, b)| b.windows(marker.len()).any(|w| w == marker)).map(|(n, _)| n.clone()).collect()
}

/// Returns (raw previous chain key found in, previous sealed state found in).
#[derive(Clone, Copy, Debug)]
enum After {
    Nothing,
    /// The driver's tick, this many ms after the commit (D10).
    Tick(u64),
    /// The app goes to the background (D10).
    Background,
}

fn run(secure: bool, gap_ms: u64, after: After) -> (Vec<String>, Vec<String>, usize) {
    let dir = std::env::temp_dir().join(format!("hp-session-deletion-{secure}-{gap_ms}-{after:?}-{}", std::process::id()).replace(['(', ')'], ""));
    let _ = std::fs::remove_dir_all(&dir);
    let mut rng = TestRng::seeded(11);
    let mut st = Store::create_plain_for_test(&dir, &mut rng).unwrap();
    if !secure {
        st.conn().execute_batch("PRAGMA secure_delete = OFF;").unwrap();
    }
    let (mut a, mut b) = (dev(1), dev(2));
    a.known = vec![known(&b)];
    b.known = vec![known(&a)];
    let (mut ra, mut rb) = (Drbg::new(1, "A"), Drbg::new(1, "B"));
    let mut now = T0;
    let mut tag = 0;
    for e in emits(a.setup(&known(&b), None, now, &mut ra).unwrap()) {
        tag += 1;
        b.deliver(tag, &e, now, &mut rb);
    }
    store::commit(&mut st, &mut b, &[], now, &mut rng).unwrap();
    // message 1: B's state now holds the receive chain key that message 2 will consume
    now += 2000;
    let send = |a: &mut Device, ra: &mut Drbg, t: u64| {
        let parents = a.graphs.get(&[2u8; 32]).map(|g| g.parents_for_new()).unwrap_or_default();
        let c = ContentObject { ctype: ctype::TEXT, sent_ms: t, parents, payload: format!("text {t}").into_bytes() };
        emits(a.send_content(&[2u8; 32], &c, t, ra).unwrap())
    };
    for e in send(&mut a, &mut ra, now) {
        tag += 1;
        b.deliver(tag, &e, now, &mut rb);
    }
    store::commit(&mut st, &mut b, &[], now, &mut rng).unwrap();
    let ckr = b.sessions[0].ec.ckr.as_ref().map(|k| k.expose_secret().to_vec()).expect("a receive chain");
    // since M3 decision 7 the session's state is its own sealed `session` row (`engine_state` holds
    // only the bounded rest), so "the previous state" is that row's previous sealed bytes
    let sid = b.sessions[0].id;
    let sealed_prev: Vec<u8> = st.conn().query_row("SELECT state_sealed FROM session WHERE session_id = ?1", [&sid[..]], |r| r.get(0)).unwrap();
    let marker = sealed_prev[sealed_prev.len() / 2..sealed_prev.len() / 2 + 64].to_vec();
    // message 2 consumes that chain key; commit `gap_ms` later
    now += gap_ms;
    for e in send(&mut a, &mut ra, now) {
        tag += 1;
        b.deliver(tag, &e, now, &mut rb);
    }
    assert_ne!(b.sessions[0].ec.ckr.as_ref().map(|k| k.expose_secret().to_vec()), Some(ckr.clone()), "the chain advanced");
    store::commit(&mut st, &mut b, &[], now, &mut rng).unwrap();
    match after {
        After::Nothing => {}
        After::Tick(ms) => drop(store::tick(&mut st, &mut b, now + ms, &mut rng).unwrap()),
        After::Background => store::background(&mut st, now).unwrap(),
    }
    let f = files(&dir);
    let wal = f.iter().find(|(n, _)| n.ends_with("-wal")).map(|(_, b)| b.len()).unwrap_or(0);
    let out = (found(&f, &ckr), found(&f, &marker), wal);
    drop(st);
    let _ = std::fs::remove_dir_all(&dir);
    out
}

#[test]
fn previous_state_is_gone_after_commit_and_checkpoint() {
    let runs = [
        ("1 secure_delete on,  commit 2 s later         ", true, 2000, After::Nothing),
        ("2 secure_delete on,  commit within 1 s        ", true, 500, After::Nothing),
        ("3 secure_delete on,  within 1 s, tick +1 s    ", true, 500, After::Tick(1000)),
        ("4 secure_delete on,  within 1 s, tick +0.2 s  ", true, 500, After::Tick(200)),
        ("5 secure_delete on,  within 1 s, background   ", true, 500, After::Background),
        ("6 secure_delete off, commit 2 s later         ", false, 2000, After::Nothing),
    ];
    let mut res = Vec::new();
    for (name, secure, gap, after) in runs {
        let (raw, sealed, wal) = run(secure, gap, after);
        println!("{name} raw chain key in {raw:?}, previous sealed state in {sealed:?}, WAL {wal} B");
        assert!(raw.is_empty(), "{name}: a raw chain key reached a file");
        res.push((sealed, wal));
    }
    // D8: a commit more than 1 s after the last checkpoint checkpoints, and the old state is gone
    assert!(res[0].0.is_empty() && res[0].1 == 0, "run 1: {:?}", res[0]);
    // control: inside the 1 s limit no checkpoint runs, and the scan finds the old state
    assert!(!res[1].0.is_empty() && res[1].1 > 0, "run 2 (control): {:?}", res[1]);
    // D10: the next tick at least 1 s later runs the held-back checkpoint
    assert!(res[2].0.is_empty() && res[2].1 == 0, "run 3: {:?}", res[2]);
    // a tick still inside the limit does not (second control)
    assert!(!res[3].0.is_empty(), "run 4 (control): {:?}", res[3]);
    // D10: going to the background checkpoints at once
    assert!(res[4].0.is_empty() && res[4].1 == 0, "run 5: {:?}", res[4]);
}
