//! M1b benchmarks (docs/spec/M1b-session.md §15; brief item 11). Printed, not gated.

use std::path::Path;
use std::time::Instant;

use hp_crypto::mlkem_incremental as inc;
use hp_crypto::ratchet::aead_open;
use hp_crypto::test_rng::TestRng;
use hp_crypto::{SecretBytes, XWingPublicKey, XWingSecretKey, XwhPublicKey, XwhSecretKey};
use hp_platform::{InMemoryVault, NoAuth};
use hp_session::session::Session;
use hp_session::setup::{self, SetupKeysB, SetupTo};
use hp_session::{Device, Event, Known, NoTrace};
use hp_store::Store;
use hp_wire::consts::RATCHET_BODY_LEN;
use hp_wire::session::{ctype, encode_body, ContentObject, DeviceMessage, DmBody, Envelope, RatchetEnvelope, SetupMode};
use rand_core::Rng;

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// Median over `rounds` batches of `iters` calls, µs per call.
fn med_us(iters: u32, rounds: usize, mut f: impl FnMut()) -> f64 {
    for _ in 0..iters.min(20) {
        f();
    }
    median(
        (0..rounds)
            .map(|_| {
                let t = Instant::now();
                for _ in 0..iters {
                    f();
                }
                t.elapsed().as_secs_f64() * 1e6 / f64::from(iters)
            })
            .collect(),
    )
}

struct Bob {
    dik: XWingSecretKey,
    spk: XwhSecretKey,
    a_dik: XWingPublicKey,
}
impl SetupKeysB for Bob {
    fn prekey(&self, id: u32) -> Option<(XwhSecretKey, XwhPublicKey)> {
        (id == 1).then(|| (XwhSecretKey::from_seed(SecretBytes::from_array(*self.spk.expose_seed())), self.spk.public_key()))
    }
    fn dik(&self) -> &XWingSecretKey {
        &self.dik
    }
    fn initiator_dik(&self, _: &[u8; 32], _: &[u8; 16]) -> Option<XWingPublicKey> {
        Some(self.a_dik.clone())
    }
    fn own_account(&self) -> [u8; 32] {
        [2; 32]
    }
    fn own_device(&self) -> [u8; 16] {
        [2; 16]
    }
}

fn row(name: &str, value: String, note: &str) {
    println!("{name:<52} {value:>14}  {note}");
}

/// Runs the M1b rows; `base` is a scratch directory.
pub fn run(base: &Path) {
    println!();
    println!("M1b  sessions (not gated; lower is better unless the note says higher)");
    println!("{:<52} {:>14}  note", "operation", "measured");
    let mut rng = TestRng::seeded(7);
    let a_dik = XWingSecretKey::from_seed(SecretBytes::from_array([1; 32]));
    let bob = Bob { dik: XWingSecretKey::from_seed(SecretBytes::from_array([2; 32])), spk: XwhSecretKey::from_seed(SecretBytes::from_array([3; 32])), a_dik: a_dik.public_key() };
    let spk_pub = bob.spk.public_key();
    let dik_pub = bob.dik.public_key();
    let to = SetupTo { mode: SetupMode::Contact, peer_account: [2; 32], peer_device: [2; 16], spk_id: 1, spk: &spk_pub, dik_b: &dik_pub, psk: None, body: None, number: 1, known: 0 };

    // ---- setup, both sides
    let mut last_setup = Vec::new();
    let init_us = med_us(20, 9, || {
        let (_, b) = setup::initiate(&[1; 32], &[1; 16], &a_dik, &to, None, 0, &mut rng, &mut NoTrace).unwrap();
        last_setup = b;
    });
    let resp_us = med_us(20, 9, || {
        let _ = setup::respond(&last_setup, &bob, None, 0, &mut rng, &mut NoTrace).unwrap();
    });
    row("session setup, initiator", format!("{:.0} µs", init_us), "lower is better");
    row("session setup, responder", format!("{:.0} µs", resp_us), "lower is better");
    row("setup message size, contact / invite", format!("{} / {} B", SetupMode::Contact.total_len(), SetupMode::Invite.total_len()), "report (C2)");

    // ---- longest single-bundle text: a text content object inline in one ratchet message. §7.3:
    // the piece count adapts to the free space, but while the Braid sends data at least one piece
    // must fit; when it sends None no piece is needed.
    for (pieces, braid) in [(0usize, "Braid idle"), (1, "Braid sending")] {
        let p = vec![[0u8; 32]; pieces];
        for parents in [1u8, 4] {
            let mut best = 0;
            for len in 1..RATCHET_BODY_LEN {
                let c = ContentObject { ctype: ctype::TEXT, sent_ms: 1, parents: (0..parents).map(|i| [i; 8]).collect(), payload: vec![b'a'; len] };
                let dm = DeviceMessage { conv_peer: None, orig_device: None, forward: false, body: DmBody::Inline(c.encode().unwrap().into()) }.encode().unwrap();
                if encode_body(&p, &dm).is_ok() {
                    best = len;
                }
            }
            row(&format!("longest single-bundle text, {braid}, {parents} parent(s)"), format!("{best} B"), "report (UTF-8 bytes)");
        }
    }

    // ---- 2000 established sessions (Bob's side), for trial decryption and hints
    let mut sessions: Vec<Session> = Vec::with_capacity(2000);
    let mut alices: Vec<Session> = Vec::with_capacity(2000);
    for i in 0..2000u32 {
        let mut acc = [1u8; 32];
        acc[..4].copy_from_slice(&i.to_be_bytes());
        let (a, b) = setup::initiate(&acc, &[1; 16], &a_dik, &to, None, 0, &mut rng, &mut NoTrace).unwrap();
        let s = setup::respond(&b, &bob, None, 0, &mut rng, &mut NoTrace).unwrap().session;
        alices.push(a);
        sessions.push(s);
    }
    // an envelope from a session Bob does not have
    let (mut stranger, _) = setup::initiate(&[9; 32], &[9; 16], &a_dik, &to, None, 0, &mut rng, &mut NoTrace).unwrap();
    let dm = DeviceMessage { conv_peer: None, orig_device: None, forward: false, body: DmBody::Ack }.encode().unwrap();
    let foreign = stranger.encrypt(&dm, 1, &mut rng, &mut NoTrace).unwrap();
    let Ok(Envelope::Ratchet(fr)) = Envelope::decode(&foreign) else { return };
    // one attempt: one AEAD open of the 76 B header ciphertext with a wrong key
    let wrong = SecretBytes::<32>::random(&mut rng);
    let per_attempt = med_us(20_000, 15, || {
        let _ = aead_open(&wrong, &fr.header_nonce(), &fr.prefix(), &fr.c_h);
    });
    row("header trial decryption, one attempt", format!("{per_attempt:.3} µs"), "lower is better; HLD §6.3: 2 µs");
    let attempts: usize = sessions.iter().map(|s| s.ec.candidates().len()).sum();
    let mut v = Vec::new();
    for _ in 0..9 {
        let t = Instant::now();
        let mut hit = 0;
        for s in &sessions {
            if s.open_header(&fr).is_some() {
                hit += 1;
            }
        }
        assert_eq!(hit, 0);
        v.push(t.elapsed().as_secs_f64() * 1e3);
    }
    row("header trial decryption, 2000 sessions, no match", format!("{:.2} ms", median(v)), &format!("lower is better; {attempts} attempts; HLD §6.3: 4 ms"));

    // ---- hint lookups
    let mut dev = Device::new([2; 32], [2; 16], XWingSecretKey::from_seed(SecretBytes::from_array([2; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([3; 32])));
    let mut hints: Vec<[u8; 8]> = Vec::new();
    for (a, s) in alices.iter_mut().zip(sessions) {
        let e = a.encrypt(&dm, 1, &mut rng, &mut NoTrace).unwrap();
        if let Ok(Envelope::Ratchet(RatchetEnvelope { hint, .. })) = Envelope::decode(&e) {
            hints.push(hint);
        }
        dev.insert_session(s);
    }
    let mut found = 0usize;
    let n = hints.len() as u32;
    let per = med_us(1, 15, || {
        for h in &hints {
            if dev.session_for_hint(h).is_some() {
                found += 1;
            }
        }
    }) / f64::from(n);
    assert!(found > 0);
    row("hint lookup, 2000 sessions", format!("{:.1} M/s", 1.0 / per), "higher is better");

    // ---- text message: encrypt / decrypt including the database write
    cover();
    text_with_db(base, &mut rng);

    // ---- incremental ML-KEM (O2)
    let seed = SecretBytes::<64>::random(&mut rng);
    let (dk, ek_seed, hek, ekv) = inc::keygen(SecretBytes::from_array(*seed.expose_secret()));
    let kg = med_us(200, 15, || {
        let _ = inc::keygen(SecretBytes::from_array(*seed.expose_secret()));
    });
    let (st, ct1, _) = inc::encaps1(&ek_seed, &hek, SecretBytes::random(&mut rng)).unwrap();
    let e1 = med_us(200, 15, || {
        let _ = inc::encaps1(&ek_seed, &hek, SecretBytes::from_array([5; 32])).unwrap();
    });
    let ct2 = inc::encaps2(&st, &ekv);
    let e2 = med_us(200, 15, || {
        let _ = inc::encaps2(&st, &ekv);
    });
    let de = med_us(200, 15, || {
        let _ = inc::decaps(&dk, &ct1, &ct2).unwrap();
    });
    row("incremental ML-KEM-768 keygen", format!("{kg:.1} µs"), "lower is better");
    row("incremental ML-KEM-768 encaps1", format!("{e1:.1} µs"), "lower is better");
    row("incremental ML-KEM-768 encaps2", format!("{e2:.1} µs"), "lower is better");
    row("incremental ML-KEM-768 decaps", format!("{de:.1} µs"), "lower is better");
}

fn known(d: &Device) -> Known {
    let (spk_id, spk_pub) = d.spk_public();
    Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
}

/// Commits as the node will: `hp_session::store::commit` (sealed engine state and outbox in one
/// transaction, then the key-deletion checkpoint policy), then releases the outbox.
fn commit(store: &mut Store, dev: &mut Device, out: &[[u8; hp_wire::consts::ENVELOPE_LEN]], now_ms: u64, rng: &mut TestRng) -> usize {
    let n = hp_session::store::commit(store, dev, out, now_ms, rng).unwrap();
    let _ = hp_session::store::release(store).unwrap();
    n
}

/// The cover (M1b §6.7): a bundle's when it is built, one that fits, one that doesn't, and the table of a
/// device's own tags, which is made once a day.
fn cover() {
    use hp_crypto::{tag, CoverKey, TagKind};
    let (key, dev) = (SecretBytes::from_array([7; 32]), [8u8; 16]);
    let tags = [[1; 8], [2; 8], [3; 8], [4; 8], [5; 8]];
    let k = CoverKey::device(&key, &dev, 20_446);
    let env = [9u8; hp_wire::consts::ENVELOPE_LEN];
    let p = k.cover(&tags, &env);
    let other = CoverKey::device(&key, &dev, 20_447);
    let us = |f: &mut dyn FnMut()| med_us(2_000, 9, f);
    row("cover an envelope", format!("{:.2} µs", us(&mut || drop(std::hint::black_box(k.cover(&tags, &env))))), "lower is better");
    row("take a cover off", format!("{:.2} µs", us(&mut || drop(std::hint::black_box(k.uncover(&tags, &p))))), "lower is better");
    row("a cover that doesn't fit", format!("{:.2} µs", us(&mut || drop(std::hint::black_box(other.uncover(&tags, &p))))), "lower is better");
    let table = || {
        for e in 0..35u64 {
            std::hint::black_box((tag(&key, TagKind::Device(&dev), e), CoverKey::device(&key, &dev, e), tag(&key, TagKind::Account, e), CoverKey::account(&key, e)));
        }
    };
    row("own tags and covers of 35 days", format!("{:.0} µs", med_us(50, 9, table)), "lower is better; once a day");
}

fn text_with_db(base: &Path, rng: &mut TestRng) {
    let mk = |name: &str, rng: &mut TestRng| {
        let dir = base.join(format!("hp-bench-m1b-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        let mut vault = InMemoryVault::new(rng);
        let s = Store::create(&dir, &mut vault, &mut NoAuth, rng).unwrap().finalize().unwrap();
        (dir, s)
    };
    let (da, mut sa) = mk("a", rng);
    let (db, mut sb) = mk("b", rng);
    let mut a = Device::new([1; 32], [1; 16], XWingSecretKey::from_seed(SecretBytes::from_array([11; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([12; 32])));
    let mut b = Device::new([2; 32], [2; 16], XWingSecretKey::from_seed(SecretBytes::from_array([21; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([22; 32])));
    a.known = vec![known(&b)];
    b.known = vec![known(&a)];
    let mut ra = TestRng::seeded(1);
    let mut rb = TestRng::seeded(2);
    let emits = |ev: Vec<Event>| -> Vec<[u8; hp_wire::consts::ENVELOPE_LEN]> { ev.into_iter().filter_map(|e| if let Event::Emit { envelope, .. } = e { Some(envelope) } else { None }).collect() };
    let mut tag = 0u64;
    for e in emits(a.setup(&known(&b), None, 0, &mut ra).unwrap()) {
        tag += 1;
        b.deliver(tag, &e, 1, &mut rb);
    }
    // 100 messages of history first (both directions), then measure 200 more
    let mut enc = Vec::new();
    let mut dec = Vec::new();
    let mut blob = 0;
    for i in 0..300u64 {
        let (s, r, ss, sr, rs, rr, to) = if i % 2 == 0 { (&mut a, &mut b, &mut sa, &mut sb, &mut ra, &mut rb, [2u8; 32]) } else { (&mut b, &mut a, &mut sb, &mut sa, &mut rb, &mut ra, [1u8; 32]) };
        let parents = s.graphs.get(&to).map(|g| g.parents_for_new()).unwrap_or_default();
        let c = ContentObject { ctype: ctype::TEXT, sent_ms: i, parents, payload: format!("text message number {i}, about forty bytes").into_bytes() };
        let t = Instant::now();
        let out = emits(s.send_content(&to, &c, i, rs).unwrap());
        blob = commit(ss, s, &out, 1_764_000_000_000 + i * 10, rng);
        let te = t.elapsed().as_secs_f64() * 1e6;
        let t = Instant::now();
        for e in &out {
            tag += 1;
            r.deliver(tag, e, i, rr);
        }
        commit(sr, r, &[], 1_764_000_000_000 + i * 10 + 5, rng);
        let td = t.elapsed().as_secs_f64() * 1e6;
        if i >= 100 {
            enc.push(te);
            dec.push(td);
        }
    }
    row("text encrypt + database write", format!("{:.0} µs", median(enc)), &format!("lower is better; median of 200; sealed state {blob} B"));
    row("text decrypt + database write", format!("{:.0} µs", median(dec)), "lower is better; median of 200");
    drop(sa);
    drop(sb);
    let _ = std::fs::remove_dir_all(da);
    let _ = std::fs::remove_dir_all(db);
    let _ = rng.next_u32();
}
