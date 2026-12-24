//! M1b §3.7 rule 5: a device goes on in a new session before the run of envelopes its peer may not
//! have read is longer than the peer can skip. Without it, more than `MAX_SKIPPED_KEYS` envelopes
//! lost in a row end the session in that direction for good, and neither user learns of it
//! (issue #1, 7976584886, 7980649143 and 7981283274). Which session is used then, over a link that
//! delays and loses: `tests/numbers.rs`.

use std::path::PathBuf;

use hp_crypto::test_rng::TestRng;
use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_platform::{InMemoryVault, NoAuth};
use hp_session::session::Status;
use hp_session::testkit::Drbg;
use hp_session::{store, Device, Event, Known};
use hp_store::Store;
use hp_wire::consts::{MAX_SKIPPED_KEYS, REQUEST_BODY_LEN, SESSIONS_HELD_MAX, SESSIONS_PER_PEER_DEVICE, SETUP_RESEND};
use hp_wire::session::{ctype, ContentObject};

const T0: u64 = 1_764_000_000_000;
const DAY: u64 = 86_400_000;
const FULL: usize = MAX_SKIPPED_KEYS as usize;
type Env = [u8; 400];
type Sid = [u8; 16];

fn spk(i: u8, id: u32) -> XwhSecretKey {
    XwhSecretKey::from_seed(SecretBytes::from_array([!i ^ (id as u8).wrapping_mul(16); 32]))
}

/// One device: `acc` its account, `id` its device id.
struct Node {
    dev: Device,
    rng: Drbg,
    tag: u64,
}

impl Node {
    fn new(acc: u8, id: u8, seed: u64) -> Node {
        let dik = XWingSecretKey::from_seed(SecretBytes::from_array([id; 32]));
        Node { dev: Device::new([acc; 32], [id; 16], dik, 1, spk(id, 1)), rng: Drbg::new(seed, &format!("{id}")), tag: 0 }
    }
    fn known(&self) -> Known {
        let (spk_id, spk_pub) = self.dev.spk_public();
        Known { account: self.dev.account, device_id: self.dev.device_id, dik_pub: self.dev.dik_public(), spk_id, spk_pub }
    }
    /// A text to account `to`; every event of the send.
    fn say_ev(&mut self, to: u8, now: u64) -> Vec<Event> {
        self.tag += 1;
        let c = ContentObject { ctype: ctype::TEXT, sent_ms: now, parents: vec![], payload: format!("{} from {}", self.tag, self.dev.device_id[0]).into_bytes() };
        self.dev.send_content(&[to; 32], &c, now, &mut self.rng).unwrap()
    }
    /// A text to account `to`; the envelopes for device `dev`.
    fn say(&mut self, to: u8, dev: u8, now: u64) -> Vec<Env> {
        for_device(&self.say_ev(to, now), dev)
    }
    /// Delivers envelopes; the number of messages they brought.
    fn hear(&mut self, envs: &[Env], now: u64) -> usize {
        let mut n = 0;
        for e in envs {
            self.tag += 1;
            n += self.dev.deliver(self.tag, e, now, &mut self.rng).iter().filter(|e| matches!(e, Event::Msg { .. })).count();
        }
        n
    }
    fn active(&self, acc: u8, dev: u8) -> Sid {
        self.dev.active_session(&[acc; 32], &[dev; 16]).unwrap()
    }
    /// Texts to account `to`, one an hour, until the peer reads: then it must have read every one
    /// of them, and at the latest a day after the first (the setup's copies are a day apart at most).
    fn until_read(&mut self, to: u8, peer: &mut Node, t: u64, why: &str) -> u64 {
        let mut n = 0;
        for h in 0..=25 {
            let e = self.say(to, to, t + h * DAY / 24);
            n += peer.hear(&e, t + h * DAY / 24);
            if n > 0 {
                assert_eq!(n as u64, h + 1, "{why}: all of them");
                return t + h * DAY / 24 + 1;
            }
        }
        panic!("{why}: nothing read in a day")
    }
    /// The sessions with a device that are not leaving or retired.
    fn usable(&self, dev: u8) -> usize {
        self.dev.sessions.iter().filter(|s| s.peer_device == [dev; 16] && s.status != Status::Retired).count()
    }
    fn status(&self, sid: Sid) -> Option<Status> {
        self.dev.sessions.iter().find(|s| s.id == sid).map(|s| s.status)
    }
    fn with(&self, dev: u8) -> Vec<Sid> {
        self.dev.sessions.iter().filter(|s| s.peer_device == [dev; 16]).map(|s| s.id).collect()
    }
}

fn for_device(ev: &[Event], dev: u8) -> Vec<Env> {
    ev.iter().filter_map(|e| if let Event::Emit { envelope, to } = e { to.is_none_or(|t| t.device == [dev; 16]).then_some(*envelope) } else { None }).collect()
}
/// Whether an envelope is a fragment of a setup.
fn frag(e: &Env) -> bool {
    e[0] == hp_wire::session::ETYPE_SETUP
}
fn setups(envs: &[Env]) -> bool {
    envs.iter().any(frag)
}

/// A and B with one session, that A started (`a_starts`) or B did, and a message read each way.
fn pair(seed: u64, a_starts: bool) -> (Node, Node, Sid) {
    let (mut a, mut b) = (Node::new(1, 1, seed), Node::new(2, 2, seed));
    a.dev.known = vec![b.known()];
    b.dev.known = vec![a.known()];
    if a_starts {
        let ev = a.dev.setup(&b.known(), None, T0, &mut a.rng).unwrap();
        b.hear(&for_device(&ev, 2), T0);
    } else {
        let ev = b.dev.setup(&a.known(), None, T0, &mut b.rng).unwrap();
        a.hear(&for_device(&ev, 1), T0);
    }
    for k in 1..4 {
        let e = a.say(2, 2, T0 + k);
        assert_eq!(b.hear(&e, T0 + k), 1);
        let e = b.say(1, 1, T0 + k);
        assert_eq!(a.hear(&e, T0 + k), 1);
    }
    let sid = a.active(2, 2);
    assert_eq!((a.with(2), b.with(1)), (vec![sid], vec![sid]));
    (a, b, sid)
}

/// Both directions work, for longer than a session lasts without an answer, and the ends go on in
/// one session.
fn both_ways(a: &mut Node, b: &mut Node, t: u64, why: &str) {
    for k in 0..6 {
        let e = a.say(2, 2, t + 2 * k);
        assert_eq!(b.hear(&e, t + 2 * k), 1, "{why}: a to b, {k}");
        let e = b.say(1, 1, t + 2 * k + 1);
        assert_eq!(a.hear(&e, t + 2 * k + 1), 1, "{why}: b to a, {k}");
    }
    assert_eq!(a.active(2, 2), b.active(1, 1), "{why}: one session in the end");
    assert!(a.usable(2) <= SESSIONS_PER_PEER_DEVICE as usize && b.usable(1) <= SESSIONS_PER_PEER_DEVICE as usize && a.with(2).len() <= SESSIONS_HELD_MAX as usize && b.with(1).len() <= SESSIONS_HELD_MAX as usize);
}

/// The finding itself: a contact is away, and more than 2 000 envelopes to it are lost. It reads
/// the next messages, and both directions work, whoever started the first session.
#[test]
fn a_contact_reads_again_after_2500_lost_envelopes() {
    for (seed, a_starts) in [(1, true), (2, true), (3, true), (4, false), (5, false), (6, false)] {
        let (mut a, mut b, first) = pair(seed, a_starts);
        for k in 0..2500 {
            a.say(2, 2, T0 + 1000 + k);
        }
        assert_eq!(a.with(2).len(), 2, "one new session");
        assert!(a.with(2).contains(&first), "the session b still sends in stays");
        let t = a.until_read(2, &mut b, T0 + 10_000, &format!("seed {seed}"));
        both_ways(&mut a, &mut b, t, &format!("seed {seed}"));
        assert_ne!(a.active(2, 2), first);
    }
}

/// The same with an own device, which gets a copy of everything and answers nothing while off. The
/// setup's copies to it are the node's to send (M5a §4.1): this device only says that one is due.
#[test]
fn an_own_device_reads_again_after_2500_lost_copies() {
    let (mut a, mut b, _) = pair(1, true);
    let mut n = Node::new(1, 3, 1);
    a.dev.known = vec![b.known(), n.known()];
    n.dev.known = vec![a.known(), b.known()];
    let ev = a.dev.setup(&n.known(), None, T0, &mut a.rng).unwrap();
    n.hear(&for_device(&ev, 3), T0);
    for k in 0..2500 {
        // the contact reads and answers all of it: it needs no new session
        let ev = a.say_ev(2, T0 + 10 + 2 * k);
        assert!(!setups(&for_device(&ev, 2)));
        if k % 50 == 0 {
            b.hear(&for_device(&ev, 2), T0 + 10 + 2 * k);
            let e = b.say(1, 1, T0 + 11 + 2 * k);
            a.hear(&e, T0 + 11 + 2 * k);
        }
    }
    let t = T0 + DAY;
    let mut ev = a.say_ev(2, t);
    assert!(!setups(&for_device(&ev, 3)) && a.dev.setup_due.contains(&[3; 16]));
    // both sessions' setups: a has heard nothing in either
    let due = a.dev.own_setups_due(&[3; 16], t);
    assert_eq!(due.iter().map(|s| s.in_use).collect::<Vec<_>>(), [false, true]);
    for s in due {
        ev.extend(a.dev.resend_setup(&s.session, t, &mut a.rng).unwrap());
    }
    assert!(a.dev.own_setups_due(&[3; 16], t).is_empty());
    assert_eq!(n.hear(&for_device(&ev, 3), t), 1, "the own device reads a's copy again");
    // and what it sends itself reaches a
    let ev = n.say_ev(2, t + 1);
    assert_eq!(a.hear(&for_device(&ev, 1), t + 1), 1);
}

/// A peer that reads everything and never answers (receipts off) reads all of it, with a new
/// session every 2 000 messages; its first answer is read.
#[test]
fn a_peer_that_only_reads_misses_nothing() {
    for seed in 1..=4 {
        let (mut a, mut b, _) = pair(seed, seed % 2 == 0);
        let mut used = std::collections::BTreeSet::new();
        for k in 0..5500 {
            let e = a.say(2, 2, T0 + 1000 + k);
            used.insert(a.active(2, 2));
            assert_eq!(b.hear(&e, T0 + 1000 + k), 1, "seed {seed}, message {k}");
        }
        assert_eq!(used.len(), 3);
        both_ways(&mut a, &mut b, T0 + 7000, &format!("seed {seed}"));
    }
}

/// An envelope of the peer that opens is no proof that the peer reads: here everything from a is
/// lost and everything from b arrives. b's messages never start a new chain at a, so a count that
/// each of them reset would let a's chain grow past what b can skip.
#[test]
fn a_peer_that_writes_but_does_not_hear_us_is_not_an_answer() {
    for seed in 1..=4 {
        let (mut a, mut b, first) = pair(seed, seed % 2 == 0);
        let mut used = std::collections::BTreeSet::new();
        for k in 0..6000 {
            a.say(2, 2, T0 + 1000 + 2 * k);
            used.insert(a.active(2, 2));
            if k % 40 == 0 {
                let e = b.say(1, 1, T0 + 1001 + 2 * k);
                assert_eq!(a.hear(&e, T0 + 1001 + 2 * k), 1, "seed {seed}: a reads b all along, {k}");
            }
        }
        assert!((3..=4).contains(&used.len()), "seed {seed}: {} sessions, not one per message of b", used.len());
        assert!(a.with(2).contains(&first), "the one b sends in");
        let t = a.until_read(2, &mut b, T0 + 20_000, &format!("seed {seed}"));
        both_ways(&mut a, &mut b, t, &format!("seed {seed}"));
    }
}

/// Nothing is lost that is only late: with everything up to the switch still on its way, b reads
/// the new session first, then every message of the old one, in reverse.
#[test]
fn what_was_on_its_way_in_the_old_session_still_opens() {
    let (mut a, mut b, _) = pair(1, true);
    let sent: Vec<Vec<Env>> = (0..FULL as u64 + 200).map(|k| a.say(2, 2, T0 + 1000 + k)).collect();
    let at = sent.iter().position(|e| setups(e)).unwrap();
    assert!((FULL - 8..=FULL).contains(&at), "{at}");
    let t = T0 + 10_000;
    for e in &sent[at..] {
        assert_eq!(b.hear(e, t), 1);
    }
    for (i, e) in sent[..at].iter().enumerate().rev() {
        assert_eq!(b.hear(e, t), 1, "message {i}");
    }
    both_ways(&mut a, &mut b, t + 1, "late");
}

/// A third session. a keeps the one b was heard in, since a b that read nothing still sends there,
/// and none leaves. b, which may read the setups in either order, ends in the greatest.
#[test]
fn the_third_session_never_takes_the_one_the_peer_sends_in() {
    for seed in 1..=9 {
        let (mut a, mut b, first) = pair(seed, seed % 2 == 0);
        let mut made: Vec<Vec<Env>> = Vec::new();
        let mut used = first;
        for k in 0..2 * FULL as u64 + 50 {
            let e = a.say(2, 2, T0 + 1000 + k);
            if a.active(2, 2) != used {
                used = a.active(2, 2);
                made.push(e);
            }
        }
        assert_eq!(made.len(), 2);
        assert_eq!((a.with(2).len(), a.usable(2), a.status(first)), (3, 3, Some(Status::Established)), "seed {seed}");
        let t = T0 + 20_000;
        match seed % 3 {
            // b read nothing: its message in the first session is read
            0 => {}
            // both setups, in order and the other way round
            1 => {
                b.hear(&made[0], t);
                b.hear(&made[1], t);
            }
            _ => {
                b.hear(&made[1], t);
                b.hear(&made[0], t);
            }
        }
        let e = b.say(1, 1, t + 2);
        assert_eq!(a.hear(&e, t + 2), 1, "seed {seed}: a reads b's first answer");
        let t = a.until_read(2, &mut b, t + 3, &format!("seed {seed}"));
        both_ways(&mut a, &mut b, t, &format!("seed {seed}"));
        // the wrong way round, the first of the two looks as if a had forgotten the second: one more
        assert_eq!(a.active(2, 2) == used, seed % 3 != 2, "seed {seed}");
        assert_eq!(b.with(1).iter().filter(|s| !a.with(2).contains(s)).count(), 0);
    }
}

/// One silence after another, with answers in between: one new session for each, and the oldest
/// leaves.
#[test]
fn a_second_silence_takes_one_session_too() {
    for seed in 1..=2 {
        let (mut a, mut b, _) = pair(seed, seed % 2 == 0);
        let mut t = T0 + 1000;
        for silence in 1..=3 {
            let mut used = std::collections::BTreeSet::from([a.active(2, 2)]);
            for _ in 0..FULL + 200 {
                t += 1;
                a.say(2, 2, t);
                used.insert(a.active(2, 2));
            }
            assert_eq!(used.len(), 2, "seed {seed}, silence {silence}");
            t = a.until_read(2, &mut b, t + 1, &format!("seed {seed}, silence {silence}"));
            both_ways(&mut a, &mut b, t, &format!("seed {seed}, silence {silence}"));
            assert!(used.contains(&a.active(2, 2)));
            t += 100;
        }
    }
}

/// Both wrote for long and both renewed: a third session at each end, while messages of the old one
/// are still on their way. The one that leaves takes nothing with it: every message opens, in
/// whatever order the old and the new ones come. It is deleted after `BUNDLE_MAX_LIFETIME`, in days
/// counted, and the end that is heard goes on.
#[test]
fn the_session_that_leaves_still_opens_what_is_on_its_way() {
    for seed in 1..=6u64 {
        let (mut a, mut b, _) = pair(seed, seed % 2 == 0);
        let n = FULL as u64 + 100;
        let ea: Vec<Vec<Env>> = (0..n).map(|k| a.say(2, 2, T0 + 1000 + k)).collect();
        let eb: Vec<Vec<Env>> = (0..n).map(|k| b.say(1, 1, T0 + 1000 + k)).collect();
        // the new sessions first, then the old one, newest first
        let t = T0 + 10_000;
        let (ma, mb) = (ea.iter().position(|e| setups(e)).unwrap(), eb.iter().position(|e| setups(e)).unwrap());
        let order = |m: usize| (m..n as usize).chain((0..m).rev()).collect::<Vec<_>>();
        for (x, y) in order(ma).into_iter().zip(order(mb)) {
            assert_eq!((b.hear(&ea[x], t), a.hear(&eb[y], t)), (1, 1), "seed {seed}: {x}, {y}");
        }
        assert_eq!((a.with(2).len(), b.with(1).len()), (3, 3));
        both_ways(&mut a, &mut b, t + 1, &format!("seed {seed}"));
        assert_eq!((a.usable(2), b.usable(1)), (2, 2), "seed {seed}: one is leaving at each end");
        for d in 0..=3 {
            a.dev.tick(t + 100 + d * DAY, &mut a.rng);
            b.dev.tick(t + 100 + d * DAY, &mut b.rng);
            assert_eq!((a.with(2).len(), b.with(1).len()), (3, 3), "day {d}");
        }
        a.dev.tick(t + 100 + 4 * DAY, &mut a.rng);
        b.dev.tick(t + 100 + 4 * DAY, &mut b.rng);
        assert_eq!((a.with(2).len(), b.with(1).len(), a.usable(2), b.usable(1)), (2, 2, 2, 2), "seed {seed}");
        both_ways(&mut a, &mut b, t + 200 + 4 * DAY, &format!("seed {seed}, after"));
    }
}

/// However many setups a peer sends, `SESSIONS_HELD_MAX` sessions with it are the most there are,
/// the newest always works, and all but two are leaving.
#[test]
fn never_more_than_five_sessions() {
    let (mut a, mut b, _) = pair(1, true);
    for k in 0..10 {
        let ev = b.dev.setup(&a.known(), None, T0 + 100 + 10 * k, &mut b.rng).unwrap();
        a.hear(&for_device(&ev, 1), T0 + 100 + 10 * k);
        let most = (k as usize + 2).min(SESSIONS_HELD_MAX as usize);
        assert_eq!((a.with(2).len(), b.with(1).len()), (most, most));
        assert!(a.usable(2) <= 2 && b.usable(1) <= 2);
        let e = a.say(2, 2, T0 + 101 + 10 * k);
        assert_eq!(b.hear(&e, T0 + 101 + 10 * k), 1, "{k}");
        let e = b.say(1, 1, T0 + 102 + 10 * k);
        assert_eq!(a.hear(&e, T0 + 102 + 10 * k), 1, "{k}");
    }
}

/// b answers in the old session, because it never got the new one's setup: that changes nothing.
/// a goes on in the new one, and its setup goes again until b has it.
#[test]
fn an_answer_in_the_old_session_changes_nothing() {
    let (mut a, mut b, first) = pair(1, true);
    for k in 0..FULL as u64 + 300 {
        a.say(2, 2, T0 + 1000 + k);
    }
    let used = a.active(2, 2);
    assert_ne!(used, first);
    for k in 0..5 {
        let e = b.say(1, 1, T0 + 10_000 + k);
        assert_eq!(a.hear(&e, T0 + 10_000 + k), 1);
        assert_eq!(a.active(2, 2), used);
    }
    let t = a.until_read(2, &mut b, T0 + 20_000, "from the old one");
    both_ways(&mut a, &mut b, t, "from the old one");
    assert_eq!(a.active(2, 2), used);
}

/// Rule 4's schedule: with the 32nd, 64th, 128th … envelope of an unanswered session, or 10, 20,
/// 40 … minutes after the copy before, a day at most; a clock set back starts the time again.
#[test]
fn a_setups_copies_come_at_doubling_distances() {
    let (mut a, b) = (Node::new(1, 1, 1), Node::new(2, 2, 1));
    a.dev.known = vec![b.known()];
    a.dev.setup(&b.known(), None, T0, &mut a.rng).unwrap();
    // by number, all in one moment
    let at: Vec<u64> = (1..=1100).filter(|_| setups(&a.say(2, 2, T0))).collect();
    assert_eq!(at, vec![32, 64, 128, 256, 512, 1024]);
    // by time, with a few envelopes only; then after each copy the step is the next
    let (mut a, min) = (Node::new(1, 1, 2), 60_000);
    a.dev.known = vec![b.known()];
    a.dev.setup(&b.known(), None, T0, &mut a.rng).unwrap();
    let mut t = T0;
    let mut wait = SETUP_RESEND.as_millis() as u64;
    // the time to each is up to a quarter longer, drawn when the one before went (§6.7 point 3)
    let drawn = |a: &Node, wait: u64| wait + a.dev.sessions[0].copy_x % (wait / 4 + 1);
    for copy in 0..10 {
        let next = drawn(&a, wait);
        assert!((wait..=wait + wait / 4).contains(&next));
        assert!(!setups(&a.say(2, 2, t + next - 1)), "copy {copy}");
        t += next;
        assert!(setups(&a.say(2, 2, t)), "copy {copy}");
        wait = (wait * 2).min(DAY);
    }
    assert_eq!(wait, DAY);
    // set back by a year: a day from that reading, not a year
    let (back, day) = (t - 365 * DAY, drawn(&a, DAY));
    assert!(!setups(&a.say(2, 2, back)));
    assert_eq!(drawn(&a, DAY), day, "nothing is drawn by looking at the clock");
    assert!(!setups(&a.say(2, 2, back + day - min)));
    assert!(setups(&a.say(2, 2, back + day)));
}

/// Both together: a copy by time moves the number of envelopes on too, and the other way round.
#[test]
fn a_copy_moves_both_steps_on() {
    let (mut a, b) = (Node::new(1, 1, 1), Node::new(2, 2, 1));
    a.dev.known = vec![b.known()];
    a.dev.setup(&b.known(), None, T0, &mut a.rng).unwrap();
    let min = 60_000;
    assert!(setups(&a.say(2, 2, T0 + 13 * min)), "the first envelope, 13 min after the setup");
    let at: Vec<u64> = (2..=200).filter(|_| setups(&a.say(2, 2, T0 + 13 * min))).collect();
    assert_eq!(at, vec![64, 128], "not the 32nd");
    // three steps are done, so the next one by time is 80 to 100 min
    assert!(!setups(&a.say(2, 2, T0 + 92 * min)));
    assert!(setups(&a.say(2, 2, T0 + 113 * min)));
}

/// b was off for 40 days: the setup under the prekey a last had of it, long past its 14 days,
/// opens, since b's own rotation starts the grace only when b is on again.
#[test]
fn a_device_off_for_40_days_opens_the_setup() {
    let (mut a, mut b, _) = pair(1, true);
    for k in 0..2100u64 {
        a.say(2, 2, T0 + 1000 + k * (40 * DAY / 2100));
        if k % 50 == 0 {
            a.dev.tick(T0 + 1000 + k * (40 * DAY / 2100), &mut a.rng);
        }
    }
    // b starts: it makes a new prekey, holds the old one for its grace, and its tick runs first
    let t = T0 + 40 * DAY;
    b.dev.set_prekeys((2, spk(2, 2)), vec![(1, spk(2, 1))]);
    b.dev.tick(t, &mut b.rng);
    let t = a.until_read(2, &mut b, t, "40 days");
    both_ways(&mut a, &mut b, t, "40 days");
}

/// b was on, but out of reach, and has deleted the prekey that a's new session names: a starts
/// another with the first newer record it gets, not only after another 2 000 messages.
#[test]
fn a_newer_prekey_replaces_a_session_that_was_never_answered() {
    let (mut a, mut b, first) = pair(1, true);
    for k in 0..FULL as u64 + 10 {
        a.say(2, 2, T0 + 1000 + k);
    }
    let stale = a.active(2, 2);
    assert_ne!(stale, first);
    b.dev.set_prekeys((3, spk(2, 3)), vec![(2, spk(2, 2))]);
    let t = T0 + 21 * DAY;
    let e = a.say(2, 2, t);
    assert!(setups(&e));
    assert_eq!(b.hear(&e, t), 0, "b cannot open a setup under prekey 1 any more");
    // its new record reaches a
    a.dev.known = vec![b.known()];
    let e = a.say(2, 2, t + 1);
    let used = a.active(2, 2);
    assert_ne!(used, stale);
    assert_eq!(b.hear(&e, t + 1), 1);
    assert_eq!((a.status(first), a.status(stale)), (Some(Status::Established), Some(Status::Initiated)), "b was heard in none of the greater ones");
    // once only
    let e = a.say(2, 2, t + 2);
    assert_eq!((setups(&e), a.active(2, 2)), (false, used));
    assert_eq!(b.hear(&e, t + 2), 1);
    both_ways(&mut a, &mut b, t + 3, "a newer prekey");
    // a newer record of a peer that has answered changes nothing
    a.dev.known[0].spk_id = 9;
    a.say(2, 2, t + 100);
    assert_eq!(a.active(2, 2), used);
}

/// Where no setup could be opened, none is made, and the session goes on: a device with no prekey
/// record yet (id 0), a provisional contact (this device's own key as a placeholder), and a
/// contact request that is not accepted yet.
#[test]
fn no_setup_that_nobody_could_open() {
    let (mut a, _, first) = pair(1, true);
    a.dev.known[0].spk_id = 0;
    for k in 0..FULL as u64 + 10 {
        assert!(!setups(&a.say(2, 2, T0 + 1000 + k)));
    }
    a.dev.known[0].spk_id = 1;
    let real = a.dev.known[0].dik_pub.clone();
    a.dev.known[0].dik_pub = a.dev.dik_public();
    assert!(!setups(&a.say(2, 2, T0 + 4000)));
    assert_eq!(a.with(2), vec![first]);
    a.dev.known[0].dik_pub = real;
    assert!(setups(&a.say(2, 2, T0 + 4001)), "with a record it goes");
    // a contact request, not accepted
    let (mut a, b) = (Node::new(1, 1, 9), Node::new(2, 2, 9));
    a.dev.known = vec![b.known()];
    let psk = SecretBytes::<32>::from_array([7; 32]);
    a.dev.setup(&b.known(), Some((&psk, &[0u8; REQUEST_BODY_LEN])), T0, &mut a.rng).unwrap();
    for k in 0..FULL as u64 + 10 {
        a.say(2, 2, T0 + 1 + k);
    }
    assert_eq!(a.with(2).len(), 1);
}

/// Typing never starts a session, and is not sent in one that is due for another.
#[test]
fn typing_starts_no_session() {
    let (mut a, _, _) = pair(1, true);
    let mut n = 0;
    for k in 0..2 * FULL as u64 {
        let c = ContentObject { ctype: ctype::TYPING, sent_ms: T0, parents: vec![], payload: vec![1] };
        let e = for_device(&a.dev.send_ephemeral(&[2; 32], &c, T0 + k, &mut a.rng).unwrap(), 2);
        assert!(!setups(&e));
        n += e.len();
    }
    assert!((FULL - 8..=FULL).contains(&n), "{n}");
}

/// Two devices silent to each other for long, each sending: both start a new session, and once
/// they reach each other both directions work.
#[test]
fn both_renew_at_the_same_time() {
    for seed in 1..=6 {
        let (mut a, mut b, _) = pair(seed, seed % 2 == 0);
        for k in 0..FULL as u64 + 100 {
            a.say(2, 2, T0 + 1000 + k);
            b.say(1, 1, T0 + 1000 + k);
        }
        let t = T0 + DAY;
        let (ea, eb) = (a.say(2, 2, t), b.say(1, 1, t));
        assert_eq!((b.hear(&ea, t), a.hear(&eb, t)), (1, 1), "seed {seed}");
        both_ways(&mut a, &mut b, t + 1, &format!("seed {seed}"));
    }
}

/// The days of rule 2 go on over all this: the session in use on either end is never retired, and
/// the one that was left goes on both, with its keys.
#[test]
fn the_old_session_retires_after_the_switch() {
    for seed in 1..=6 {
        let (mut a, mut b, first) = pair(seed, seed % 2 == 0);
        for k in 0..FULL as u64 + 10 {
            let e = a.say(2, 2, T0 + 1000 + k);
            assert_eq!(b.hear(&e, T0 + 1000 + k), 1);
        }
        both_ways(&mut a, &mut b, T0 + 5000, "after the switch");
        let used = a.active(2, 2);
        assert_ne!(used, first, "seed {seed}");
        for d in 0..=40 {
            a.dev.tick(T0 + 6000 + d * DAY, &mut a.rng);
            b.dev.tick(T0 + 6000 + d * DAY, &mut b.rng);
            for n in [&a, &b] {
                assert!(n.dev.sessions.iter().any(|s| s.id == used && s.status != Status::Retired), "seed {seed}, day {d}");
            }
        }
        assert_eq!((a.with(2), b.with(1)), (vec![used], vec![used]), "seed {seed}: the old one is gone");
        both_ways(&mut a, &mut b, T0 + 50 * DAY, "after the deletion");
    }
}

/// Chance: envelopes lost, late and out of order, long silences one way or both ways, answers at any
/// point of them, weeks without a message. Whatever happened, once the link is good again each end
/// reads the other's next messages, and no session ever has more on its way than its reader can
/// skip.
fn chance(seeds: core::ops::Range<u64>, long: u32) {
    use rand_core::Rng;
    for seed in seeds {
        let (mut a, mut b, _) = pair(seed, seed % 2 == 0);
        let mut r = Drbg::new(seed, "chance");
        let mut t = T0 + DAY;
        // (from a, envelopes), late
        let mut late: Vec<(bool, Vec<Env>)> = Vec::new();
        for _phase in 0..6 {
            let len = u64::from(r.next_u32() % long);
            // some days without a message, each with its tick
            for _ in 0..[0, 0, 1, 9, 40][(r.next_u32() % 5) as usize] {
                t += DAY;
                a.dev.tick(t, &mut a.rng);
                b.dev.tick(t, &mut b.rng);
            }
            let (loss_a, loss_b) = ([0, 50, 95, 100][(r.next_u32() % 4) as usize], [0, 50, 95, 100][(r.next_u32() % 4) as usize]);
            let share = [1, 10, 50, 90, 99][(r.next_u32() % 5) as usize];
            for _ in 0..len {
                t += u64::from(r.next_u32() % 400_000);
                let from_a = r.next_u32() % 100 < share;
                let e = if from_a { a.say(2, 2, t) } else { b.say(1, 1, t) };
                for s in a.dev.sessions.iter().chain(&b.dev.sessions) {
                    assert!(s.ec.pn + s.ec.ns <= MAX_SKIPPED_KEYS, "seed {seed}: {} + {}", s.ec.pn, s.ec.ns);
                }
                let lost = r.next_u32() % 100 < if from_a { loss_a } else { loss_b };
                if lost {
                    continue;
                }
                if r.next_u32().is_multiple_of(4) {
                    late.push((from_a, e));
                } else if from_a {
                    b.hear(&e, t);
                } else {
                    a.hear(&e, t);
                }
                if !late.is_empty() && r.next_u32().is_multiple_of(6) {
                    let (fa, e) = late.swap_remove(r.next_u32() as usize % late.len());
                    if fa { b.hear(&e, t) } else { a.hear(&e, t) };
                }
            }
        }
        // the link is good again: a message each way, with the setup again if it was not answered
        for k in 0..4 {
            // (a copy of a setup comes after a day at the latest)
            t += DAY;
            let e = a.say(2, 2, t);
            let got_a = b.hear(&e, t);
            let e = b.say(1, 1, t + 1);
            let got_b = a.hear(&e, t + 1);
            if k > 0 {
                assert_eq!((got_a, got_b), (1, 1), "seed {seed}, message {k}");
            }
        }
        both_ways(&mut a, &mut b, t + 2, &format!("seed {seed}"));
    }
}

#[test]
fn chance_never_leaves_a_dead_direction() {
    chance(0..12, 900);
}

#[test]
fn chance_never_leaves_a_dead_direction_in_long_silences() {
    chance(100..106, 3500);
}

// ------------------------------------------------------------------------------ with the store

struct Disk {
    dir: PathBuf,
    vault: InMemoryVault,
    store: Option<Store>,
}

impl Disk {
    fn new(name: &str) -> Disk {
        let mut r = TestRng::seeded(1);
        let mut vault = InMemoryVault::new(&mut r);
        let dir = std::env::temp_dir().join(format!("hp-session-silence-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::create(&dir, &mut vault, &mut NoAuth, &mut r).unwrap().finalize().unwrap();
        Disk { dir, vault, store: Some(store) }
    }
    fn commit(&mut self, n: &mut Node, now: u64) {
        store::commit(self.store.as_mut().unwrap(), &mut n.dev, &[], now, &mut TestRng::seeded(now)).unwrap();
    }
    fn restart(&mut self, n: &mut Node) {
        let peers = n.dev.known.clone();
        drop(self.store.take());
        let s = Store::open(&self.dir, &mut self.vault, &mut NoAuth).unwrap();
        let id = n.dev.device_id[0];
        let dik = XWingSecretKey::from_seed(SecretBytes::from_array([id; 32]));
        n.dev = store::load(&s, dik, 1, spk(id, 1)).unwrap().expect("a committed device");
        n.dev.known = peers;
        self.store = Some(s);
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        drop(self.store.take());
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A stop at the switch: before the commit that holds the new session and the message in it, and in
/// that commit, neither is there and the next message makes the switch; after it, both are. The
/// count itself is in the session's state, so it holds over a restart.
#[test]
fn a_stop_at_the_switch_keeps_all_of_it_or_none() {
    let (mut a, mut b, first) = pair(3, true);
    let mut disk = Disk::new("stop");
    disk.commit(&mut a, T0 + 500);
    let mut k = 0;
    // up to the last message in the old session, with restarts on the way
    loop {
        disk.commit(&mut a, T0 + 1000 + k);
        if k % 300 == 0 {
            disk.restart(&mut a);
        }
        if setups(&a.say(2, 2, T0 + 1000 + k)) {
            break;
        }
        k += 1;
        assert!(k <= 2 * FULL as u64, "the switch never came");
    }
    assert!((FULL as u64 - 8..=FULL as u64).contains(&k), "{k}");
    // before the commit
    disk.restart(&mut a);
    assert_eq!(a.with(2), vec![first]);
    // in the commit
    let e = a.say(2, 2, T0 + 5000);
    assert!(setups(&e));
    let r = store::commit_rows(disk.store.as_mut().unwrap(), &mut a.dev, &[], T0 + 5000, &mut TestRng::seeded(5), |_| Err(hp_store::StoreError::Corrupt("a test's failure")));
    assert!(r.is_err());
    disk.restart(&mut a);
    assert_eq!(a.with(2), vec![first]);
    // with the commit
    let e = a.say(2, 2, T0 + 6000);
    assert!(setups(&e));
    disk.commit(&mut a, T0 + 6000);
    disk.restart(&mut a);
    assert_eq!(a.with(2).len(), 2);
    let used = a.active(2, 2);
    assert_ne!(used, first);
    assert_eq!(b.hear(&e, T0 + 6000), 1);
    // which of the two sessions the new one is holds over a restart too, on both ends
    let mut disk_b = Disk::new("stop-b");
    disk_b.commit(&mut b, T0 + 6001);
    disk_b.restart(&mut b);
    assert_eq!(b.active(1, 1), used, "b answers in the new one");
    both_ways(&mut a, &mut b, T0 + 6002, "after the stop");
    disk.commit(&mut a, T0 + 7000);
    disk.restart(&mut a);
    both_ways(&mut a, &mut b, T0 + 7001, "after another");
    assert_eq!(a.active(2, 2), used);
}

/// What the peer forgot, that a new session is owed for it, and the highest number: all hold over a
/// restart, and the number outlives the sessions but not the contact.
#[test]
fn the_numbers_and_what_is_owed_hold_over_a_restart() {
    let (mut a, mut b, old) = pair(4, true);
    let mut disk = Disk::new("numbers");
    let (peer, peer_dev) = ([2; 32], [2; 16]);
    let rows = |d: &Disk| -> Vec<(i64, i64)> {
        let mut st = d.store.as_ref().unwrap().conn().prepare("SELECT highest, renew FROM session_number").unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect()
    };
    disk.commit(&mut a, T0 + 100);
    assert_eq!(rows(&disk), vec![((T0 / 1000) as i64, 0)]);
    // b lost its sessions, and its clock is ten days behind
    b.dev.block([1; 32]);
    b.dev.blocked.clear();
    let ev = b.dev.setup(&a.known(), None, T0 - 10 * DAY, &mut b.rng).unwrap();
    a.hear(&for_device(&ev, 1), T0 + 200);
    let is = |n: &Node, sid: Sid| n.dev.sessions.iter().find(|s| s.id == sid).map(|s| (s.forgotten, s.leaving));
    assert_eq!(is(&a, old), Some((true, Some(0))));
    disk.commit(&mut a, T0 + 200);
    assert_eq!(rows(&disk), vec![((T0 / 1000) as i64, 1)]);
    disk.restart(&mut a);
    assert_eq!(is(&a, old), Some((true, Some(0))));
    let e = a.say(2, 2, T0 + 300);
    let used = a.active(2, 2);
    assert!(setups(&e) && used != old);
    assert_eq!((b.hear(&e, T0 + 300), b.active(1, 1)), (1, used));
    disk.commit(&mut a, T0 + 300);
    assert_eq!(rows(&disk), vec![((T0 / 1000) as i64 + 1, 0)]);
    disk.restart(&mut a);
    assert!(!setups(&a.say(2, 2, T0 + 301)), "one new session, once");
    // b answers in the new one: from here the days of the forgotten one count (rule 7)
    a.dev.tick(T0 + 302, &mut a.rng);
    let e = b.say(1, 1, T0 + 303);
    assert_eq!((a.hear(&e, T0 + 303), is(&a, old)), (1, Some((true, Some(0)))));
    disk.commit(&mut a, T0 + 303);
    // the leaving one goes by its own count, over restarts
    for d in 0..=4 {
        assert_eq!(is(&a, old), Some((true, Some((d as u32).saturating_sub(1)))), "day {d}");
        a.dev.tick(T0 + 400 + d * DAY, &mut a.rng);
        disk.commit(&mut a, T0 + 400 + d * DAY);
        disk.restart(&mut a);
    }
    assert_eq!(is(&a, old), None);
    // the contact goes, and its numbers with it, but not that of the device that a join under way
    // has its session with
    let join = a.dev.sessions.iter().find(|s| s.id == used).unwrap().setup_id;
    let number = a.dev.highest_number(&peer, &peer_dev);
    a.dev.set_highest_number(&peer, &[9; 16], 7);
    a.dev.forget_account(&peer, Some(&join));
    assert_eq!((a.dev.highest_number(&peer, &peer_dev), a.dev.highest_number(&peer, &[9; 16])), (number, 0));
    disk.commit(&mut a, T0 + 5 * DAY);
    assert_eq!(rows(&disk), vec![(number as i64, 0)]);
    a.dev.forget_account(&peer, None);
    assert_eq!(a.dev.highest_number(&peer, &peer_dev), 0);
    disk.commit(&mut a, T0 + 5 * DAY + 1);
    assert_eq!(rows(&disk), vec![]);
    a.dev.set_highest_number(&peer, &peer_dev, 7);
    a.dev.block(peer);
    assert_eq!(a.dev.highest_number(&peer, &peer_dev), 0, "with a block too");
}

/// A session the peer has forgotten isn't sent in, although it has the greatest number and no new
/// one can be made: the peer's prekey isn't here. What goes in the peer's own new one is read.
#[test]
fn a_forgotten_session_is_not_used_when_no_new_one_can_be_made() {
    let (mut a, mut b, old) = pair(5, true);
    b.dev.block([1; 32]);
    b.dev.blocked.clear();
    let ev = b.dev.setup(&a.known(), None, T0 - 10 * DAY, &mut b.rng).unwrap();
    a.hear(&for_device(&ev, 1), T0 + 200);
    assert!(a.dev.sessions.iter().any(|s| s.id == old && s.forgotten));
    a.dev.known.iter_mut().for_each(|k| k.spk_id = 0);
    let e = a.say(2, 2, T0 + 300);
    assert!(!setups(&e));
    assert_ne!(a.active(2, 2), old);
    assert_eq!(b.hear(&e, T0 + 300), 1);
}

/// `F` holds a valid `Setup` or the setup is refused, with nothing kept; and a `Setup` in any later
/// message is dropped, whatever it carries (§3.4 step 7, §7.1).
#[test]
fn a_setup_message_is_only_in_f() {
    use hp_session::setup::{self, SetupTo};
    use hp_session::NoTrace;
    use hp_wire::session::{DeviceMessage, DmBody, SetupMode};
    let (a, mut b) = (Node::new(1, 1, 1), Node::new(2, 2, 1));
    b.dev.known = vec![a.known()];
    let (k, dik, mut rng) = (b.known(), XWingSecretKey::from_seed(SecretBytes::from_array([1; 32])), Drbg::new(1, "x"));
    let to = SetupTo { mode: SetupMode::Contact, peer_account: [2; 32], peer_device: [2; 16], spk_id: 1, spk: &k.spk_pub, dik_b: &k.dik_pub, psk: None, body: None, number: 5, known: 0 };
    let dm = |body| DeviceMessage { conv_peer: None, orig_device: None, forward: false, body }.encode().unwrap();
    let text = ContentObject { ctype: ctype::TEXT, sent_ms: 1, parents: vec![], payload: b"x".to_vec() }.encode().unwrap();
    let (mut s, good) = setup::initiate(&[1; 32], &[1; 16], &dik, &to, None, T0, &mut rng, &mut NoTrace).unwrap();
    // the same setup with another first message, under keys that are right
    let mut bad = good.clone();
    let ack = s.encrypt(&dm(DmBody::Ack), T0, &mut rng, &mut NoTrace).unwrap();
    let at = bad.len() - ack.len();
    bad[at..].copy_from_slice(&ack);
    let mut deliver = |b: &mut Node, setup: &[u8]| -> Vec<Event> { hp_session::device::fragment(hp_wire::session::ETYPE_SETUP, setup).unwrap().iter().enumerate().flat_map(|(i, f)| b.dev.deliver(i as u64, f, T0, &mut rng)).collect() };
    let ev = deliver(&mut b, &bad);
    assert!(ev.iter().any(|e| matches!(e, Event::Recv { result: "Malformed", .. })));
    assert_eq!((b.with(1).len(), b.dev.highest_number(&[1; 32], &[1; 16])), (0, 0));
    let ev = deliver(&mut b, &good);
    assert!(ev.iter().any(|e| matches!(e, Event::Recv { result: "ok", .. })));
    assert_eq!((b.with(1).len(), b.dev.highest_number(&[1; 32], &[1; 16])), (1, 5));
    let late = s.encrypt(&dm(DmBody::Setup { number: 99, known: 7, content: Some(text) }), T0, &mut rng, &mut NoTrace).unwrap();
    assert_eq!(b.hear(&[late], T0), 0, "no message of it");
    assert_eq!(b.dev.highest_number(&[1; 32], &[1; 16]), 5);
}

/// Rule 4: the copies that go by themselves leave by peer (account, device), whatever the order in
/// which the sessions were started, and only to that device.
#[test]
fn copies_by_themselves_go_by_peer() {
    let mut a = Node::new(1, 1, 77);
    let peers: Vec<Known> = [(4, 4), (3, 6), (3, 5)].map(|(acc, d)| Node::new(acc, d, 77).known()).to_vec();
    a.dev.known = peers.clone();
    for k in &peers {
        a.dev.setup(k, None, T0, &mut a.rng).unwrap();
    }
    for acc in [4, 3] {
        a.say_ev(acc, T0);
    }
    let resend = SETUP_RESEND.as_millis() as u64;
    assert!(a.dev.tick(T0 + resend - 1, &mut a.rng).is_empty());
    let mut to: Vec<([u8; 32], [u8; 16])> = a.dev.tick(T0 + resend * 5 / 4, &mut a.rng).iter().map(|e| if let Event::Emit { envelope, to: Some(t) } = e { (frag(envelope), (t.account, t.device)) } else { panic!() }).map(|(f, t)| if f { t } else { panic!() }).collect();
    assert_eq!(to.len(), 3 * 19);
    to.dedup();
    assert_eq!(to, [([3; 32], [5; 16]), ([3; 32], [6; 16]), ([4; 32], [4; 16])]);
}
