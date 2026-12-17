//! M5a §2.5 (orch's ruling on the L1 race): a completed setup that claims a device of an account
//! that is already known (a contact, or the own account), but that the account's manifest does
//! not list yet, is held sealed, not refused. It opens only when the account's next accepted
//! manifest lists the device, with every check as for any setup; at most `SETUP_HOLD_MAX` per
//! account, each for at most `HISTORY_RESUME`, the oldest going first.

use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_session::testkit::Drbg;
use hp_session::{Device, Event, Known};
use hp_wire::consts::{HISTORY_RESUME, SETUP_HOLD_MAX};
use hp_wire::session::{ctype, ContentObject};

const A: [u8; 32] = [0xA; 32];
const B: [u8; 32] = [0xB; 32];
const C: [u8; 32] = [0xC; 32];
const T0: u64 = 1_000_000;

fn dev(i: u8, account: [u8; 32]) -> Device {
    Device::new(
        account,
        [i; 16],
        XWingSecretKey::from_seed(SecretBytes::from_array([i.wrapping_mul(3).wrapping_add(1); 32])),
        1,
        XwhSecretKey::from_seed(SecretBytes::from_array([i.wrapping_mul(5).wrapping_add(2); 32])),
    )
}

fn known(d: &Device) -> Known {
    let (spk_id, spk_pub) = d.spk_public();
    Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
}

fn emits(ev: &[Event]) -> Vec<[u8; 408]> {
    ev.iter().filter_map(|e| if let Event::Emit { envelope, .. } = e { Some(*envelope) } else { None }).collect()
}

fn results(ev: &[Event]) -> Vec<&'static str> {
    ev.iter().filter_map(|e| if let Event::Recv { result, .. } = e { Some(*result) } else { None }).collect()
}

fn texts(ev: &[Event]) -> usize {
    ev.iter().filter(|e| matches!(e, Event::Msg { .. })).count()
}

/// Bob (account B, one device) knows Alice's old device E. Each new device `n` of `account` sets
/// up a session to Bob and sends him one text.
struct World {
    b: Device,
    rb: Drbg,
    tag: u64,
}

impl World {
    fn new() -> World {
        let mut b = dev(2, B);
        b.known = vec![known(&dev(1, A))];
        World { b, rb: Drbg::new(1, "B"), tag: 0 }
    }

    fn deliver(&mut self, ev: &[Event], now: u64) -> Vec<Event> {
        let mut out = Vec::new();
        for env in emits(ev) {
            self.tag += 1;
            out.extend(self.b.deliver(self.tag, &env, now, &mut self.rb));
        }
        out
    }

    /// Device `i` of `account`, knowing Bob, sets up a session to him at `now` and sends a text;
    /// Bob gets the setup, then the text. Returns the new device and what Bob's device emitted.
    fn new_device(&mut self, i: u8, account: [u8; 32], now: u64) -> (Device, Vec<Event>) {
        let mut n = dev(i, account);
        let mut rn = Drbg::new(u64::from(i), "N");
        n.known = vec![known(&self.b)];
        let kb = known(&self.b);
        let setup = n.setup(&kb, None, now, &mut rn).unwrap();
        let mut got = self.deliver(&setup, now);
        let text = ContentObject { ctype: ctype::TEXT, sent_ms: now, parents: vec![], payload: b"hi".to_vec() };
        let sent = n.send_content(&B, &text, now, &mut rn).unwrap();
        got.extend(self.deliver(&sent, now));
        (n, got)
    }

    fn sessions_with(&self, d: &Device) -> usize {
        self.b.sessions.iter().filter(|s| s.peer_account == d.account && s.peer_device == d.device_id).count()
    }
}

#[test]
fn a_setup_from_a_new_device_of_a_contact_is_held_then_opened_by_the_manifest_that_lists_it() {
    let mut w = World::new();
    let (n, got) = w.new_device(3, A, T0);
    assert_eq!(results(&got).last(), Some(&"held"), "the text waits for its session");
    assert!(results(&got).contains(&"held") && !results(&got).contains(&"UnknownInitiator"), "held, not refused: {:?}", results(&got));
    assert_eq!(w.b.held_setups(), 1);
    assert_eq!(w.sessions_with(&n), 0);
    // the next accepted manifest of A lists N
    w.b.known.push(known(&n));
    let ev = w.b.open_held_setups(T0 + 12_000, &mut w.rb);
    assert!(results(&ev).contains(&"ok"), "{:?}", results(&ev));
    assert_eq!(w.sessions_with(&n), 1, "the session opens");
    assert_eq!(texts(&ev), 1, "and the text that waited for it");
    assert_eq!(w.b.held_setups(), 0);
    // once opened, it is a setup seen: a second call opens nothing more
    assert!(results(&w.b.open_held_setups(T0 + 13_000, &mut w.rb)).is_empty());
    assert_eq!(w.sessions_with(&n), 1);
}

#[test]
fn a_held_setup_derives_no_keys_and_sends_nothing() {
    let mut w = World::new();
    let mut n = dev(3, A);
    let mut rn = Drbg::new(3, "N");
    let kb = known(&w.b);
    let setup = n.setup(&kb, None, T0, &mut rn).unwrap();
    let got = w.deliver(&setup, T0);
    assert!(got.iter().all(|e| matches!(e, Event::Recv { result: "held", .. })), "only Recv held: {got:?}");
    assert!(!got.iter().any(|e| matches!(e, Event::Key(..) | Event::Emit { .. } | Event::Ack { .. } | Event::FragmentAck { .. })));
    assert!(w.b.sessions.is_empty());
    assert_eq!(w.b.held_setups(), 1);
    // nothing about it persists (the hold is in memory) and no setup is marked seen
    w.b.known.push(known(&n));
    let ev = w.b.open_held_setups(T0 + 1, &mut w.rb);
    assert!(results(&ev).contains(&"ok"), "not marked seen while held: {:?}", results(&ev));
    assert!(ev.iter().any(|e| matches!(e, Event::FragmentAck { .. })), "the routing acks come only when it opens");
}

#[test]
fn a_held_setup_goes_after_history_resume() {
    let mut w = World::new();
    let (n, _) = w.new_device(3, A, T0);
    assert_eq!(w.b.held_setups(), 1);
    let life = HISTORY_RESUME.as_millis() as u64;
    w.b.tick(T0 + life);
    assert_eq!(w.b.held_setups(), 1, "kept for HISTORY_RESUME");
    w.b.tick(T0 + life + 1);
    assert_eq!(w.b.held_setups(), 0, "then dropped");
    w.b.known.push(known(&n));
    let ev = w.b.open_held_setups(T0 + life + 2, &mut w.rb);
    assert!(!results(&ev).contains(&"ok"));
    assert_eq!(w.sessions_with(&n), 0);
}

#[test]
fn an_expired_held_setup_does_not_open_even_before_the_tick() {
    let mut w = World::new();
    let (n, _) = w.new_device(3, A, T0);
    w.b.known.push(known(&n));
    let ev = w.b.open_held_setups(T0 + HISTORY_RESUME.as_millis() as u64 + 1, &mut w.rb);
    assert!(!results(&ev).contains(&"ok"));
    assert_eq!(w.sessions_with(&n), 0);
    assert_eq!(w.b.held_setups(), 0);
}

#[test]
fn a_fifth_held_setup_from_one_account_drops_the_oldest() {
    let mut w = World::new();
    let max = SETUP_HOLD_MAX as u8;
    let mut ns = Vec::new();
    for i in 0..=max {
        let (n, got) = w.new_device(10 + i, A, T0 + u64::from(i) * 1000);
        assert!(results(&got).contains(&"held"));
        ns.push(n);
    }
    assert_eq!(w.b.held_setups(), usize::from(max), "at most SETUP_HOLD_MAX per account");
    // another account's hold does not count against A's
    let (c, _) = {
        w.b.known.push(known(&dev(40, C)));
        w.new_device(41, C, T0 + 9000)
    };
    assert_eq!(w.b.held_setups(), usize::from(max) + 1);
    for n in &ns {
        w.b.known.push(known(n));
    }
    w.b.known.push(known(&c));
    let ev = w.b.open_held_setups(T0 + 10_000, &mut w.rb);
    assert_eq!(texts(&ev), usize::from(max) + 1, "the texts of the opened sessions: {:?}", results(&ev));
    assert_eq!(w.sessions_with(&ns[0]), 0, "the oldest went");
    for n in &ns[1..] {
        assert_eq!(w.sessions_with(n), 1);
    }
    assert_eq!(w.sessions_with(&c), 1);
}

#[test]
fn a_setup_from_a_device_of_a_non_contact_is_still_refused() {
    let mut w = World::new();
    let (n, got) = w.new_device(5, C, T0);
    assert!(results(&got).contains(&"UnknownInitiator"), "{:?}", results(&got));
    assert_eq!(w.b.held_setups(), 0);
    // learning the device later does not open the refused setup
    w.b.known.push(known(&n));
    let ev = w.b.open_held_setups(T0 + 1000, &mut w.rb);
    assert!(results(&ev).is_empty());
    assert_eq!(w.sessions_with(&n), 0);
}

#[test]
fn a_setup_from_a_blocked_account_is_not_held() {
    let mut w = World::new();
    w.b.block(A);
    let (_, got) = w.new_device(3, A, T0);
    assert!(results(&got).contains(&"UnknownInitiator"), "{:?}", results(&got));
    assert_eq!(w.b.held_setups(), 0);
}

#[test]
fn a_manifest_that_does_not_list_the_device_leaves_it_held_until_it_expires() {
    let mut w = World::new();
    let (n, _) = w.new_device(3, A, T0);
    // A's next manifest lists another new device, not N
    w.b.known.push(known(&dev(4, A)));
    let ev = w.b.open_held_setups(T0 + 1000, &mut w.rb);
    assert!(results(&ev).is_empty());
    assert_eq!(w.b.held_setups(), 1, "still held");
    let life = HISTORY_RESUME.as_millis() as u64;
    w.b.tick(T0 + life + 1);
    assert_eq!(w.b.held_setups(), 0, "then expired");
    w.b.known.push(known(&n));
    assert!(!results(&w.b.open_held_setups(T0 + life + 2, &mut w.rb)).contains(&"ok"));
    assert_eq!(w.sessions_with(&n), 0);
}

#[test]
fn a_held_setup_meets_every_check_when_it_opens() {
    let mut w = World::new();
    let (n, _) = w.new_device(3, A, T0);
    // the manifest lists N, but with another device key than the one N's setup used
    let mut wrong = known(&n);
    wrong.dik_pub = dev(9, A).dik_public();
    w.b.known.push(wrong);
    let ev = w.b.open_held_setups(T0 + 1000, &mut w.rb);
    assert_eq!(results(&ev), vec!["KeyConfirmationFailed"]);
    assert_eq!(w.sessions_with(&n), 0);
    assert_eq!(w.b.held_setups(), 0, "refused when it opens, as any setup");
}

#[test]
fn a_revoked_device_loses_its_held_setup() {
    let mut w = World::new();
    let (n, _) = w.new_device(3, A, T0);
    w.b.forget_device(&A, &n.device_id);
    assert_eq!(w.b.held_setups(), 0);
}
