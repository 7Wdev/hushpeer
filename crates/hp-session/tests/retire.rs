//! M1b §3.7 rule 2: a session whose peer device uses another one is retired after
//! `SESSION_RETIRE_AFTER` (7 days counted on it) and deleted after `SKIPPED_KEY_LIFETIME` (30),
//! never the only one and never the one in use. The days are counted, at most one a day, and
//! stored, so neither a restart nor a clock that jumps ahead ends one early.

use std::path::PathBuf;

use hp_crypto::test_rng::TestRng;
use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_platform::{InMemoryVault, NoAuth};
use hp_session::session::Status;
use hp_session::testkit::Drbg;
use hp_session::{store, Device, Event, Known};
use hp_store::Store;
use hp_wire::session::{ctype, ContentObject};

const T0: u64 = 1_764_000_000_000;
const DAY: u64 = 86_400_000;
type Env = [u8; 408];

struct Node {
    i: u8,
    dir: PathBuf,
    vault: InMemoryVault,
    store: Option<Store>,
    dev: Device,
    rng: Drbg,
}

fn keys(i: u8) -> (XWingSecretKey, XwhSecretKey) {
    (XWingSecretKey::from_seed(SecretBytes::from_array([i; 32])), XwhSecretKey::from_seed(SecretBytes::from_array([!i; 32])))
}
fn known(d: &Device) -> Known {
    let (spk_id, spk_pub) = d.spk_public();
    Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
}
fn emits(ev: &[Event]) -> Vec<Env> {
    ev.iter().filter_map(|e| if let Event::Emit { envelope, .. } = e { Some(*envelope) } else { None }).collect()
}

impl Node {
    fn new(i: u8, seed: u64, name: &str) -> Node {
        let mut r = TestRng::seeded(u64::from(i));
        let mut vault = InMemoryVault::new(&mut r);
        let dir = std::env::temp_dir().join(format!("hp-session-retire-{name}-{i}-{seed}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::create(&dir, &mut vault, &mut NoAuth, &mut r).unwrap().finalize().unwrap();
        let (dik, spk) = keys(i);
        Node { i, dir, vault, store: Some(store), dev: Device::new([i; 32], [i; 16], dik, 1, spk), rng: Drbg::new(seed, if i == 1 { "A" } else { "B" }) }
    }
    fn commit(&mut self, now: u64) {
        store::commit(self.store.as_mut().unwrap(), &mut self.dev, &[], now, &mut TestRng::seeded(now)).unwrap();
    }
    /// The driver's tick: `Device::tick` and its commit.
    fn tick(&mut self, now: u64) {
        store::tick(self.store.as_mut().unwrap(), &mut self.dev, now, &mut TestRng::seeded(now)).unwrap();
    }
    /// Kills the process and starts it again from the store.
    fn restart(&mut self) {
        let peers = self.dev.known.clone();
        drop(self.store.take());
        let s = Store::open(&self.dir, &mut self.vault, &mut NoAuth).unwrap();
        let (dik, spk) = keys(self.i);
        self.dev = store::load(&s, dik, 1, spk).unwrap().expect("a committed device");
        self.dev.known = peers;
        self.store = Some(s);
    }
    /// A text to the other device; its envelopes, not delivered yet.
    fn say(&mut self, now: u64) -> Vec<Env> {
        let to = [3 - self.i; 32];
        let c = ContentObject { ctype: ctype::TEXT, sent_ms: now, parents: vec![], payload: format!("m{now} from {}", self.i).into_bytes() };
        emits(&self.dev.send_content(&to, &c, now, &mut self.rng).unwrap())
    }
    /// Delivers envelopes; the number of texts they brought.
    fn hear(&mut self, envs: &[Env], now: u64) -> usize {
        envs.iter().enumerate().map(|(i, e)| self.dev.deliver(now + i as u64, e, now, &mut self.rng).iter().filter(|e| matches!(e, Event::Msg { .. })).count()).sum()
    }
    fn status(&self, sid: &[u8; 16]) -> Option<Status> {
        self.dev.sessions.iter().find(|s| &s.id == sid).map(|s| s.status)
    }
    /// The session's row: its stored status and `quiet_days`.
    fn row(&self, sid: &[u8; 16]) -> Option<(i64, Option<i64>)> {
        let mut st = self.store.as_ref().unwrap().conn().prepare("SELECT status, quiet_days FROM session WHERE session_id = ?1").unwrap();
        let mut rows = st.query([&sid[..]]).unwrap();
        rows.next().unwrap().map(|r| (r.get(0).unwrap(), r.get(1).unwrap()))
    }
    fn active(&self) -> [u8; 16] {
        self.dev.active_session(&[3 - self.i; 32], &[3 - self.i; 16]).unwrap()
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        drop(self.store.take());
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Two devices that started at the same time: each holds its own session and the other's.
/// Returns them with the lower and the higher session id.
fn both_started(seed: u64, name: &str) -> (Node, Node, [u8; 16], [u8; 16]) {
    let (mut a, mut b) = (Node::new(1, seed, name), Node::new(2, seed, name));
    a.dev.known = vec![known(&b.dev)];
    b.dev.known = vec![known(&a.dev)];
    let (kb, ka) = (known(&b.dev), known(&a.dev));
    let fa = emits(&a.dev.setup(&kb, None, T0, &mut a.rng).unwrap());
    let fb = emits(&b.dev.setup(&ka, None, T0, &mut b.rng).unwrap());
    b.hear(&fa, T0 + 1);
    a.hear(&fb, T0 + 1);
    let mut ids: Vec<[u8; 16]> = a.dev.sessions.iter().map(|s| s.id).collect();
    ids.sort();
    assert_eq!(ids.len(), 2);
    (a, b, ids[0], ids[1])
}

/// `both_started`, then a message each way until both send in the lower session. The third value
/// is what one device sent in the higher session before that, still on its way (`late`).
fn converged(name: &str) -> (Node, Node, Vec<Env>, [u8; 16], [u8; 16]) {
    let (mut a, mut b, lower, higher) = both_started(5, name);
    // each has heard only the other's session, so one of the two still sends in the higher one
    assert_ne!(a.active(), b.active());
    let late = if a.active() == higher { a.say(T0 + 2) } else { b.say(T0 + 2) };
    let late_is_as = a.active() == higher;
    for k in 0..3u64 {
        let e = a.say(T0 + 10 + 2 * k);
        assert_eq!(b.hear(&e, T0 + 10 + 2 * k), 1);
        let e = b.say(T0 + 11 + 2 * k);
        assert_eq!(a.hear(&e, T0 + 11 + 2 * k), 1);
    }
    assert_eq!((a.active(), b.active()), (lower, lower), "both converged (C5)");
    a.tick(T0 + 100);
    b.tick(T0 + 100);
    // the receiver of `late` first
    if late_is_as { (b, a, late, lower, higher) } else { (a, b, late, lower, higher) }
}

/// Two devices that started at the same time: the session neither uses is retired on both after
/// 7 days and deleted after 30, with a restart every day; a message sent in it earlier still
/// opens within the 30 days and makes it active again; the session in use stays, and works.
#[test]
fn the_session_neither_uses_retires_and_goes_on_both_devices() {
    let (mut a, mut b, late, lower, higher) = converged("both");
    for d in 1..=7 {
        for n in [&mut a, &mut b] {
            let was = n.status(&higher);
            n.tick(T0 + 100 + d * DAY);
            n.restart();
            assert!(was != Some(Status::Retired) && n.status(&higher) == was, "day {d}: {was:?}");
            assert_eq!((n.dev.quiet_days(&higher), n.dev.quiet_days(&lower)), (Some(d as u32), None));
        }
    }
    for n in [&mut a, &mut b] {
        n.tick(T0 + 100 + 8 * DAY);
        assert_eq!((n.status(&higher), n.status(&lower)), (Some(Status::Retired), Some(Status::Established)));
        n.restart();
        assert_eq!(n.status(&higher), Some(Status::Retired), "kept over a restart");
        assert_eq!(n.row(&higher), Some((3, Some(8))));
        assert_eq!(n.active(), lower);
    }
    // a message in the retired session opens, and the session is not retired any more
    let t = T0 + 20 * DAY;
    assert_eq!(a.hear(&late, t), 1);
    assert_eq!((a.status(&higher), a.dev.quiet_days(&higher)), (Some(Status::Established), None));
    assert_eq!(a.active(), lower, "rule 4: both were heard, so still the lower one");
    // the other session is now the quiet one, but it is the one in use: it never retires
    for d in 21..=70 {
        a.tick(T0 + 200 + d * DAY);
        assert_eq!((a.status(&lower), a.status(&higher)), (Some(Status::Established), Some(Status::Established)));
    }
    // the next message in the lower one starts the count of the higher one again
    let e = b.say(T0 + 71 * DAY);
    assert_eq!(a.hear(&e, T0 + 71 * DAY), 1);
    assert_eq!((a.dev.quiet_days(&lower), a.dev.quiet_days(&higher)), (None, Some(0)));
    for d in 1..=31 {
        assert!(a.row(&higher).is_some(), "day {d}");
        a.tick(T0 + (71 + d) * DAY + 200);
    }
    // deleted: the session, its row and its hints, and a restart brings nothing back
    assert_eq!((a.status(&higher), a.row(&higher)), (None, None));
    a.restart();
    assert_eq!(a.dev.sessions.iter().map(|s| s.id).collect::<Vec<_>>(), vec![lower]);
    // the peer, which heard nothing in it, deleted it on day 31
    for d in 9..=31 {
        assert_eq!(b.status(&higher), Some(Status::Retired), "day {d}");
        b.tick(T0 + 100 + d * DAY);
    }
    assert_eq!((b.status(&higher), b.row(&higher)), (None, None));
    // both go on in the one that is left, each way
    let t = T0 + 110 * DAY;
    let e = b.say(t);
    assert_eq!(a.hear(&e, t), 1);
    let e = a.say(t + 1);
    assert_eq!(b.hear(&e, t + 1), 1);
}

/// The only session with a device is never retired, however long nothing comes in it.
#[test]
fn the_only_session_stays() {
    let (mut a, mut b) = (Node::new(1, 1, "only"), Node::new(2, 1, "only"));
    a.dev.known = vec![known(&b.dev)];
    b.dev.known = vec![known(&a.dev)];
    let kb = known(&b.dev);
    let f = emits(&a.dev.setup(&kb, None, T0, &mut a.rng).unwrap());
    b.hear(&f, T0);
    for d in 1..=100 {
        a.tick(T0 + d * DAY);
        b.tick(T0 + d * DAY);
    }
    let sid = b.active();
    assert_eq!((a.status(&sid), b.status(&sid)), (Some(Status::Initiated), Some(Status::Established)));
    assert_eq!((a.dev.quiet_days(&sid), b.dev.quiet_days(&sid)), (None, None));
    let t = T0 + 101 * DAY;
    let e = b.say(t);
    assert_eq!(a.hear(&e, t), 1);
    let e = a.say(t + 1);
    assert_eq!(b.hear(&e, t + 1), 1);
}

/// A clock that jumps ahead counts one day, and counts none when it comes back; so it neither
/// retires nor deletes a session at once. A device that was off counts one day when it starts.
#[test]
fn a_clock_that_jumps_ahead_counts_one_day() {
    let (mut a, _b, late, _, higher) = converged("jump");
    // a started it and has heard nothing in it yet
    assert_eq!(a.status(&higher), Some(Status::Initiated));
    let year = T0 + 100 + 365 * DAY;
    a.tick(year);
    assert_eq!((a.status(&higher), a.dev.quiet_days(&higher)), (Some(Status::Initiated), Some(1)));
    a.restart();
    // still fast, and more ticks in the same day
    for m in 1..=600 {
        a.tick(year + m * 60_000);
    }
    assert_eq!(a.dev.quiet_days(&higher), Some(1));
    // right again: the day restarts from here
    a.tick(T0 + 200);
    a.tick(T0 + DAY);
    assert_eq!((a.status(&higher), a.dev.quiet_days(&higher)), (Some(Status::Initiated), Some(1)));
    a.tick(T0 + 200 + DAY);
    assert_eq!(a.dev.quiet_days(&higher), Some(2));
    // retired by days, a jump then still does not delete it, and it opens what was on its way
    for d in 2..=7 {
        a.tick(T0 + 200 + d * DAY);
    }
    assert_eq!(a.status(&higher), Some(Status::Retired));
    a.tick(year);
    a.restart();
    assert_eq!((a.status(&higher), a.dev.quiet_days(&higher)), (Some(Status::Retired), Some(9)));
    assert_eq!(a.hear(&late, year + 1), 1);
    assert_eq!(a.status(&higher), Some(Status::Established));
}

/// A crash at the deletion, before its commit or in it: the session is there again, whole, with
/// the days it had, and still opens its messages; the next tick deletes it. After the commit it
/// is gone with its row.
#[test]
fn a_crash_at_the_deletion_keeps_all_of_it_or_none() {
    let (mut a, _b, late, lower, higher) = converged("crash");
    for d in 1..=30 {
        a.tick(T0 + 100 + d * DAY);
    }
    assert_eq!(a.row(&higher), Some((3, Some(30))));
    let sealed = |n: &Node| -> Vec<u8> { n.store.as_ref().unwrap().conn().query_row("SELECT state_sealed FROM session WHERE session_id = ?1", [&higher[..]], |r| r.get(0)).unwrap() };
    let before = sealed(&a);
    let t = T0 + 100 + 31 * DAY;
    // before the commit
    a.dev.tick(t);
    assert_eq!(a.status(&higher), None);
    a.restart();
    assert_eq!((a.status(&higher), a.dev.quiet_days(&higher), sealed(&a) == before), (Some(Status::Retired), Some(30), true));
    // in the commit: the transaction fails after the deletes, so all of them come back
    a.dev.tick(t);
    let r = store::commit_rows(a.store.as_mut().unwrap(), &mut a.dev, &[], t, &mut TestRng::seeded(t), |tx| {
        let left: i64 = tx.query_row("SELECT count(*) FROM session", [], |r| r.get(0))?;
        assert_eq!(left, 1, "deleted in this transaction");
        Err(hp_store::StoreError::Corrupt("a test's failure"))
    });
    assert!(r.is_err());
    assert_eq!((a.row(&higher), sealed(&a) == before), (Some((3, Some(30))), true));
    a.restart();
    assert_eq!(a.hear(&late, t), 1, "whole: it still opens its messages");
    // back to the committed state, then the tick with its commit
    a.restart();
    a.tick(t);
    assert_eq!((a.status(&higher), a.row(&higher)), (None, None));
    a.restart();
    assert_eq!(a.dev.sessions.iter().map(|s| s.id).collect::<Vec<_>>(), vec![lower]);
    assert_eq!(a.hear(&late, t + 1), 0, "nothing of it is left to open its messages");
}

/// Two devices that started at the same time, and one was off before it answered: the other one
/// never heard anything in its own, lower session. It retires but stays, because the peer has
/// heard both and sends in the lower one for good (C5); deleting it would lose every message from
/// that device from then on.
#[test]
fn the_lower_session_stays_when_the_peer_may_choose_it() {
    // b's own session is the lower one
    let (mut a, mut b, lower, higher) = (0..64).map(|s| both_started(s, "lower")).find(|(_, b, lower, _)| b.active() != *lower).expect("a seed");
    a.commit(T0 + 2);
    // a heard both: it sends in the lower one, which b has heard nothing in
    assert_eq!((a.active(), b.active()), (lower, higher));
    for d in 0..=40 {
        b.tick(T0 + 10 + d * DAY);
    }
    assert_eq!((b.status(&lower), b.status(&higher)), (Some(Status::Retired), Some(Status::Established)));
    b.restart();
    let t = T0 + 41 * DAY;
    let e = a.say(t);
    assert_eq!(b.hear(&e, t), 1, "a's message opens");
    assert_eq!((b.status(&lower), b.active()), (Some(Status::Established), lower));
    let e = b.say(t + 1);
    assert_eq!(a.hear(&e, t + 1), 1);
}
