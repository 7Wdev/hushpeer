//! M1b §3.7 rule 6: a device goes on in a new session before the run of envelopes its peer may not
//! have read is longer than the peer can skip. Without it, more than `MAX_SKIPPED_KEYS` envelopes
//! lost in a row end the session in that direction for good, and neither user learns of it
//! (issue #1, 7976584886 and 7976604232).

use std::path::PathBuf;

use hp_crypto::test_rng::TestRng;
use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_platform::{InMemoryVault, NoAuth};
use hp_session::session::Status;
use hp_session::testkit::Drbg;
use hp_session::{store, Device, Event, Known};
use hp_store::Store;
use hp_wire::consts::{MAX_SKIPPED_KEYS, REQUEST_BODY_LEN, SESSIONS_PER_PEER_DEVICE, SETUP_RESEND};
use hp_wire::session::{ctype, ContentObject};

const T0: u64 = 1_764_000_000_000;
const DAY: u64 = 86_400_000;
const HALF: usize = MAX_SKIPPED_KEYS as usize / 2;
type Env = [u8; 408];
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
    e[1] == 3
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
    assert!(a.usable(2) <= SESSIONS_PER_PEER_DEVICE as usize && b.usable(1) <= SESSIONS_PER_PEER_DEVICE as usize && a.with(2).len() <= 3 && b.with(1).len() <= 3);
}

/// The finding itself: a contact is away, and more than 2 000 envelopes to it are lost. It reads
/// the next message, and both directions work, whoever started the first session and whichever id
/// is lower.
#[test]
fn a_contact_reads_again_after_2500_lost_envelopes() {
    let mut orders = std::collections::BTreeSet::new();
    for (seed, a_starts) in [(1, true), (2, true), (3, true), (4, true), (5, true), (6, false), (7, false), (8, false)] {
        let (mut a, mut b, first) = pair(seed, a_starts);
        let mut started = 0;
        for k in 0..2500 {
            let e = a.say(2, 2, T0 + 1000 + k);
            started += usize::from(setups(&e));
        }
        assert_eq!(started, 1, "at half of what can be skipped");
        assert!(a.with(2).contains(&first), "the session b still sends in stays");
        // the setup goes again with a message once `SETUP_RESEND` has passed
        let t = T0 + 10_000 + SETUP_RESEND.as_millis() as u64;
        let e = a.say(2, 2, t);
        assert!(setups(&e));
        assert_eq!(b.hear(&e, t), 1, "seed {seed}: b reads a again");
        orders.insert((a_starts, a.active(2, 2) < first));
        both_ways(&mut a, &mut b, t + 1, &format!("seed {seed}"));
    }
    assert_eq!(orders.len(), 4, "a lower and a higher id, with either end as the first one: {orders:?}");
}

/// The same with an own device, which gets a copy of everything and answers nothing while off.
#[test]
fn an_own_device_reads_again_after_2500_lost_copies() {
    let (mut a, mut b, _) = pair(1, true);
    let mut n = Node::new(1, 3, 1);
    a.dev.known = vec![b.known(), n.known()];
    n.dev.known = vec![a.known(), b.known()];
    let ev = a.dev.setup(&n.known(), None, T0, &mut a.rng).unwrap();
    n.hear(&for_device(&ev, 3), T0);
    for k in 0..2500 {
        // the contact reads and answers all of it: its session is not renewed
        let ev = a.say_ev(2, T0 + 10 + 2 * k);
        assert!(!setups(&for_device(&ev, 2)));
        if k % 50 == 0 {
            b.hear(&for_device(&ev, 2), T0 + 10 + 2 * k);
            let e = b.say(1, 1, T0 + 11 + 2 * k);
            a.hear(&e, T0 + 11 + 2 * k);
        }
    }
    let t = T0 + DAY;
    let ev = a.say_ev(2, t);
    assert_eq!(n.hear(&for_device(&ev, 3), t), 1, "the own device reads a's copy again");
    // and what it sends itself reaches a
    let ev = n.say_ev(2, t + 1);
    assert_eq!(a.hear(&for_device(&ev, 1), t + 1), 1);
}

/// A peer that reads everything and never answers (receipts off) reads all of it, with a new
/// session after 1 000 messages and then every 2 000; its first answer is read.
#[test]
fn a_peer_that_only_reads_misses_nothing() {
    for seed in 1..=4 {
        let (mut a, mut b, _) = pair(seed, seed % 2 == 0);
        let mut started = 0;
        for k in 0..5500 {
            let e = a.say(2, 2, T0 + 1000 + k);
            started += usize::from(setups(&e));
            assert_eq!(b.hear(&e, T0 + 1000 + k), 1, "seed {seed}, message {k}");
        }
        assert_eq!(started, 3);
        both_ways(&mut a, &mut b, T0 + 5000, &format!("seed {seed}"));
    }
}

/// An envelope of the peer that opens is no proof that the peer reads: here everything from a is
/// lost and everything from b arrives. b's messages never start a new chain at a, so a count that
/// each of them reset would let a's chain grow past what b can skip.
#[test]
fn a_peer_that_writes_but_does_not_hear_us_is_not_an_answer() {
    for seed in 1..=4 {
        let (mut a, mut b, _) = pair(seed, seed % 2 == 0);
        let mut started = 0;
        for k in 0..6000 {
            let e = a.say(2, 2, T0 + 1000 + 2 * k);
            started += usize::from(setups(&e));
            if k % 40 == 0 {
                let e = b.say(1, 1, T0 + 1001 + 2 * k);
                assert_eq!(a.hear(&e, T0 + 1001 + 2 * k), 1, "seed {seed}: a reads b all along, {k}");
            }
        }
        assert!((3..=6).contains(&started), "seed {seed}: {started} setups, not one per message of b");
        let t = T0 + DAY;
        let e = a.say(2, 2, t);
        assert_eq!(b.hear(&e, t), 1, "seed {seed}: b reads a again");
        both_ways(&mut a, &mut b, t + 1, &format!("seed {seed}"));
    }
}

/// Nothing is lost that is only late: with everything up to the switch still on its way, b reads
/// the new session first, then every message of the old one, in reverse.
#[test]
fn what_was_on_its_way_in_the_old_session_still_opens() {
    let (mut a, mut b, _) = pair(1, true);
    let sent: Vec<Vec<Env>> = (0..HALF as u64 + 200).map(|k| a.say(2, 2, T0 + 1000 + k)).collect();
    let at = sent.iter().position(|e| setups(e)).unwrap();
    assert!((HALF - 3..=HALF).contains(&at), "{at}");
    let t = T0 + 10_000;
    for e in &sent[at..] {
        assert_eq!(b.hear(e, t), 1);
    }
    for (i, e) in sent[..at].iter().enumerate().rev() {
        assert_eq!(b.hear(e, t), 1, "message {i}");
    }
    both_ways(&mut a, &mut b, t + 1, "late");
}

/// A third session. a keeps the one b was last heard in, since a b that read nothing since still
/// sends there, and drops the one in the middle. b, which may read the setups in either order,
/// ends in a session that a holds.
#[test]
fn the_third_session_never_takes_the_one_the_peer_sends_in() {
    for seed in 1..=12 {
        let (mut a, mut b, first) = pair(seed, seed % 2 == 0);
        let mut made: Vec<Vec<Env>> = Vec::new();
        for k in 0..3 * HALF as u64 + 50 {
            let e = a.say(2, 2, T0 + 1000 + k);
            if setups(&e) {
                made.push(e);
            }
        }
        assert_eq!(made.len(), 2);
        assert_eq!((a.with(2).len(), a.status(first)), (3, Some(Status::Established)), "seed {seed}");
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
                // a's next message shows b which one a uses
                let e = a.say(2, 2, t + 1);
                assert_eq!(b.hear(&e, t + 1), 1);
            }
        }
        let e = b.say(1, 1, t + 2);
        assert_eq!(a.hear(&e, t + 2), 1, "seed {seed}: a reads b's first answer");
        let t = t + SETUP_RESEND.as_millis() as u64;
        let e = a.say(2, 2, t);
        assert_eq!(b.hear(&e, t), 1, "seed {seed}");
        both_ways(&mut a, &mut b, t + 1, &format!("seed {seed}"));
    }
}

/// One silence after another, with answers in between: the third session is the first one that was
/// never answered, so it is not the one that leaves, and one setup is enough for each silence.
#[test]
fn a_second_silence_takes_one_setup_too() {
    for seed in 1..=4 {
        let (mut a, mut b, _) = pair(seed, seed % 2 == 0);
        let mut t = T0 + 1000;
        for silence in 1..=4 {
            let mut started = 0;
            for _ in 0..HALF + 200 {
                t += 1;
                started += usize::from(setups(&a.say(2, 2, t)));
            }
            assert_eq!(started, 1, "seed {seed}, silence {silence}");
            t += SETUP_RESEND.as_millis() as u64;
            let e = a.say(2, 2, t);
            assert_eq!(b.hear(&e, t), 1, "seed {seed}, silence {silence}");
            both_ways(&mut a, &mut b, t + 1, &format!("seed {seed}, silence {silence}"));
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
        let n = HALF as u64 + 100;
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
            a.dev.tick(t + 100 + d * DAY);
            b.dev.tick(t + 100 + d * DAY);
            assert_eq!((a.with(2).len(), b.with(1).len()), (3, 3), "day {d}");
        }
        a.dev.tick(t + 100 + 4 * DAY);
        b.dev.tick(t + 100 + 4 * DAY);
        assert_eq!((a.with(2).len(), b.with(1).len(), a.usable(2), b.usable(1)), (2, 2, 2, 2), "seed {seed}");
        both_ways(&mut a, &mut b, t + 200 + 4 * DAY, &format!("seed {seed}, after"));
    }
}

/// However many setups a peer sends, three sessions with it are the most there are, and the newest
/// always works.
#[test]
fn never_more_than_three_sessions() {
    let (mut a, mut b, _) = pair(1, true);
    for k in 0..10 {
        let ev = b.dev.setup(&a.known(), None, T0 + 100 + 10 * k, &mut b.rng).unwrap();
        a.hear(&for_device(&ev, 1), T0 + 100 + 10 * k);
        assert!(a.with(2).len() <= 3 && b.with(1).len() <= 3);
        assert!(a.usable(2) <= 2 && b.usable(1) <= 2);
        let e = a.say(2, 2, T0 + 101 + 10 * k);
        assert_eq!(b.hear(&e, T0 + 101 + 10 * k), 1, "{k}");
        let e = b.say(1, 1, T0 + 102 + 10 * k);
        assert_eq!(a.hear(&e, T0 + 102 + 10 * k), 1, "{k}");
    }
}

/// b answers in the old session, because it never got the new one's setup: a goes back to the old
/// one, where b can still skip what it missed, and never sends more there than b can skip.
#[test]
fn an_answer_in_the_old_session_brings_it_back() {
    let (mut a, mut b, first) = pair(1, true);
    for k in 0..HALF as u64 + 300 {
        a.say(2, 2, T0 + 1000 + k);
    }
    assert_ne!(a.active(2, 2), first);
    let t = T0 + 10_000;
    let e = b.say(1, 1, t);
    assert_eq!(a.hear(&e, t), 1);
    assert_eq!(a.active(2, 2), first);
    // still not read by b: a stays in it only as long as b can skip
    let lost = (0..HALF as u64 + 100).take_while(|k| {
        a.say(2, 2, t + 1 + k);
        a.active(2, 2) == first
    });
    let lost = lost.count();
    assert!((HALF - 10..HALF).contains(&lost), "{lost}");
    let t = t + DAY;
    let e = a.say(2, 2, t);
    assert_eq!(b.hear(&e, t), 1);
    both_ways(&mut a, &mut b, t + 1, "brought back");
    // the same, read at once: one message is enough, and no setup goes
    let (mut a, mut b, first) = pair(2, false);
    for k in 0..HALF as u64 + 300 {
        a.say(2, 2, T0 + 1000 + k);
    }
    let e = b.say(1, 1, t);
    a.hear(&e, t);
    let e = a.say(2, 2, t + 1);
    assert!(!setups(&e));
    assert_eq!(b.hear(&e, t + 1), 1);
    both_ways(&mut a, &mut b, t + 2, "read at once");
    assert_eq!(a.active(2, 2), first);
}

/// b was off for 40 days: the setup under the prekey a last had of it, long past its 14 days,
/// opens, since b's own rotation starts the grace only when b is on again.
#[test]
fn a_device_off_for_40_days_opens_the_setup() {
    let (mut a, mut b, _) = pair(1, true);
    for k in 0..2100u64 {
        a.say(2, 2, T0 + 1000 + k * (40 * DAY / 2100));
        if k % 50 == 0 {
            a.dev.tick(T0 + 1000 + k * (40 * DAY / 2100));
        }
    }
    // b starts: it makes a new prekey, holds the old one for its grace, and its tick runs first
    let t = T0 + 40 * DAY;
    b.dev.set_prekeys((2, spk(2, 2)), vec![(1, spk(2, 1))]);
    b.dev.tick(t);
    let e = a.say(2, 2, t);
    assert_eq!(b.hear(&e, t), 1);
    both_ways(&mut a, &mut b, t + 1, "40 days");
}

/// b was on, but out of reach, and has deleted the prekey that a's new session names: a renews
/// that session with the first newer record it gets, not only after another 1 000 messages.
#[test]
fn a_newer_prekey_replaces_a_session_that_was_never_answered() {
    let (mut a, mut b, first) = pair(1, true);
    for k in 0..2 * HALF as u64 + 10 {
        a.say(2, 2, T0 + 1000 + k);
    }
    let stale = a.active(2, 2);
    b.dev.set_prekeys((3, spk(2, 3)), vec![(2, spk(2, 2))]);
    let t = T0 + 21 * DAY;
    let e = a.say(2, 2, t);
    assert_eq!(b.hear(&e, t), 0, "b cannot open a setup under prekey 1 any more");
    // its new record reaches a
    a.dev.known = vec![b.known()];
    let e = a.say(2, 2, t + 1);
    assert!(setups(&e));
    assert_eq!(b.hear(&e, t + 1), 1);
    // the one b cannot open leaves, not the one b still sends in
    assert_eq!((a.status(first), a.status(stale)), (Some(Status::Established), Some(Status::Retired)));
    // once only
    let e = a.say(2, 2, t + 2);
    assert!(!setups(&e));
    assert_eq!(b.hear(&e, t + 2), 1);
    both_ways(&mut a, &mut b, t + 3, "a newer prekey");
}

/// Where no setup could be opened, none is made, and the session goes on: a device with no prekey
/// record yet (id 0), a provisional contact (this device's own key as a placeholder), and a
/// contact request that is not accepted yet.
#[test]
fn no_setup_that_nobody_could_open() {
    let (mut a, _, first) = pair(1, true);
    a.dev.known[0].spk_id = 0;
    for k in 0..HALF as u64 + 10 {
        assert!(!setups(&a.say(2, 2, T0 + 1000 + k)));
    }
    a.dev.known[0].spk_id = 1;
    let real = a.dev.known[0].dik_pub.clone();
    a.dev.known[0].dik_pub = a.dev.dik_public();
    assert!(!setups(&a.say(2, 2, T0 + 3000)));
    assert_eq!(a.with(2), vec![first]);
    a.dev.known[0].dik_pub = real;
    assert!(setups(&a.say(2, 2, T0 + 3001)), "with a record it goes");
    // a contact request, not accepted
    let (mut a, b) = (Node::new(1, 1, 9), Node::new(2, 2, 9));
    a.dev.known = vec![b.known()];
    let psk = SecretBytes::<32>::from_array([7; 32]);
    a.dev.setup(&b.known(), Some((&psk, &[0u8; REQUEST_BODY_LEN])), T0, &mut a.rng).unwrap();
    for k in 0..HALF as u64 + 10 {
        assert!(!setups(&a.say(2, 2, T0 + 1 + k)));
    }
    assert_eq!(a.with(2).len(), 1);
}

/// Typing never starts a session, and is not sent in one that is due for another.
#[test]
fn typing_starts_no_session() {
    let (mut a, _, _) = pair(1, true);
    let mut n = 0;
    for k in 0..2 * HALF as u64 {
        let c = ContentObject { ctype: ctype::TYPING, sent_ms: T0, parents: vec![], payload: vec![1] };
        let e = for_device(&a.dev.send_ephemeral(&[2; 32], &c, T0 + k, &mut a.rng).unwrap(), 2);
        assert!(!setups(&e));
        n += e.len();
    }
    assert!((HALF - 3..=HALF).contains(&n), "{n}");
}

/// Two devices silent to each other for long, each sending: both start a new session, and once
/// they reach each other both directions work.
#[test]
fn both_renew_at_the_same_time() {
    for seed in 1..=6 {
        let (mut a, mut b, _) = pair(seed, seed % 2 == 0);
        for k in 0..HALF as u64 * 2 + 100 {
            a.say(2, 2, T0 + 1000 + k);
            b.say(1, 1, T0 + 1000 + k);
        }
        let t = T0 + DAY;
        let (ea, eb) = (a.say(2, 2, t), b.say(1, 1, t));
        assert_eq!((b.hear(&ea, t), a.hear(&eb, t)), (1, 1), "seed {seed}");
        both_ways(&mut a, &mut b, t + 1, &format!("seed {seed}"));
    }
}

/// The days of rule 2 go on over all this: the session in use on either end is never retired, the
/// one that was left goes on both, and with it its keys.
#[test]
fn the_old_session_retires_after_the_switch() {
    for seed in 1..=6 {
        let (mut a, mut b, first) = pair(seed, seed % 2 == 0);
        for k in 0..HALF as u64 + 10 {
            let e = a.say(2, 2, T0 + 1000 + k);
            assert_eq!(b.hear(&e, T0 + 1000 + k), 1);
        }
        both_ways(&mut a, &mut b, T0 + 5000, "after the switch");
        let used = a.active(2, 2);
        assert_ne!(used, first, "seed {seed}");
        for d in 0..=40 {
            a.dev.tick(T0 + 6000 + d * DAY);
            b.dev.tick(T0 + 6000 + d * DAY);
            for n in [&a, &b] {
                assert!(n.dev.sessions.iter().any(|s| s.id == used && s.status != Status::Retired), "seed {seed}, day {d}");
            }
        }
        assert_eq!((a.with(2), b.with(1)), (vec![used], vec![used]), "seed {seed}: the old one is gone, whichever id is lower");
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
                a.dev.tick(t);
                b.dev.tick(t);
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
            t += SETUP_RESEND.as_millis() as u64;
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
    chance(0..16, 900);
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
        assert!(k <= 2 * HALF as u64, "the switch never came");
    }
    assert!((HALF as u64 - 3..=HALF as u64).contains(&k), "{k}");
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
    assert_eq!(b.active(1, 1), used, "b answers in the new one, whichever id is lower");
    both_ways(&mut a, &mut b, T0 + 6002, "after the stop");
    disk.commit(&mut a, T0 + 7000);
    disk.restart(&mut a);
    both_ways(&mut a, &mut b, T0 + 7001, "after another");
    assert_eq!(a.active(2, 2), used);
}
