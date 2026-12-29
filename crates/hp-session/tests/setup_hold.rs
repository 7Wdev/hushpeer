//! M5a §2.5 (orch's ruling on the L1 race): a completed setup that claims a device of an account
//! that is already known (a contact, or the own account), but that the account's manifest does
//! not list yet, is held sealed, not refused. It opens only when the account's next accepted
//! manifest lists the device, with every check as for any setup; each for at most
//! `HISTORY_RESUME`. Caps (orch, issue #1, 7808489675, 7808579486, 7808670964): one per (account,
//! claimed device), `SETUP_HOLD_MAX` in all, `SETUP_HOLD_PER_SENDER` per account of the bound link
//! that brought it; when one is full the new setup is not held and nothing held goes. A setup that
//! leaves the hold (or is refused) without opening opens when it is sent again: its fragments
//! leave `seen_envelope`. The hold is stored sealed, so it survives a restart.

use hp_crypto::test_rng::TestRng;
use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_session::testkit::Drbg;
use hp_session::{store, Device, Event, Known};
use hp_store::Store;
use hp_wire::consts::{HISTORY_RESUME, SETUP_HOLD_MAX, SETUP_HOLD_PER_SENDER};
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

fn emits(ev: &[Event]) -> Vec<[u8; 400]> {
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
    /// The account of the bound link the envelopes come on (`deliver_from`).
    via: Option<[u8; 32]>,
}

impl World {
    fn new() -> World {
        let mut b = dev(2, B);
        b.known = vec![known(&dev(1, A))];
        World { b, rb: Drbg::new(1, "B"), tag: 0, via: None }
    }

    fn deliver(&mut self, ev: &[Event], now: u64) -> Vec<Event> {
        let mut out = Vec::new();
        for env in emits(ev) {
            self.tag += 1;
            out.extend(self.b.deliver_from(self.tag, &env, now, &mut self.rb, self.via));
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
    // no setup is marked seen while it is held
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
    w.b.tick(T0 + life, &mut w.rb);
    assert_eq!(w.b.held_setups(), 1, "kept for HISTORY_RESUME");
    w.b.tick(T0 + life + 1, &mut w.rb);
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

/// Orch's ruling (7808489675) replaces "the oldest of an account goes": a held setup is never
/// pushed out. One per (account, claimed device); further claims of the same account are held
/// beside it, and all open.
#[test]
fn held_setups_of_one_account_are_held_side_by_side_and_none_is_pushed_out() {
    let mut w = World::new();
    let mut ns = Vec::new();
    for i in 0..5u8 {
        let (n, got) = w.new_device(10 + i, A, T0 + u64::from(i) * 1000);
        assert_eq!(w.b.held_setups(), usize::from(i) + 1, "{:?}", results(&got));
        ns.push(n);
    }
    assert_eq!(w.b.held_setups(), 5, "no cap per account");
    // another account's hold
    let (c, _) = {
        w.b.known.push(known(&dev(40, C)));
        w.new_device(41, C, T0 + 9000)
    };
    assert_eq!(w.b.held_setups(), 6);
    for n in &ns {
        w.b.known.push(known(n));
    }
    w.b.known.push(known(&c));
    let ev = w.b.open_held_setups(T0 + 10_000, &mut w.rb);
    assert_eq!(texts(&ev), 6, "the texts of the opened sessions: {:?}", results(&ev));
    for n in &ns {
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

/// A device with the id of `i` of `account`, and keys that are not its own.
fn false_dev(i: u8, account: [u8; 32]) -> Device {
    Device::new(account, [i; 16], XWingSecretKey::from_seed(SecretBytes::from_array([77; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([78; 32])))
}

/// M5a §6.3: a restore brings contacts without their manifests. The setup of such a contact is held, with
/// the bounds of every held setup; one in any other unknown name, or in a blocked one, is refused as
/// before, and nobody is answered either way.
#[test]
fn a_contact_whose_manifest_is_missing_has_its_setup_held() {
    for (what, waits, blocked, want) in [("waits", true, false, "held"), ("a stranger", false, false, "UnknownInitiator"), ("blocked", true, true, "UnknownInitiator")] {
        let mut w = World::new();
        w.b.known.clear();
        w.b.no_manifest.extend(waits.then_some(A));
        if blocked {
            w.b.block(A);
        }
        let mut n = dev(3, A);
        let b = known(&w.b);
        n.known = vec![b.clone()];
        let setup = n.setup(&b, None, T0, &mut Drbg::new(3, "N")).unwrap();
        let got = w.deliver(&setup, T0);
        assert_eq!(results(&got).last(), Some(&want), "{what}");
        assert!(got.iter().all(|e| matches!(e, Event::Recv { .. })), "{what}: nothing goes out");
        assert_eq!(w.b.held_setups(), usize::from(want == "held"), "{what}");
        w.b.known.push(known(&n));
        w.b.no_manifest.clear();
        let ev = w.b.open_held_setups(T0 + 1, &mut w.rb);
        assert_eq!(results(&ev).contains(&"ok"), want == "held", "{what}");
    }
}

/// Nothing in a held setup is proven: any contact can claim to be another one that waits for its
/// manifest. A claim takes a place as all do: it pushes out nothing that is held, one bringer has
/// `SETUP_HOLD_PER_SENDER` of them, and once the manifest is here it is dropped, and the contact's own
/// setup opens, whichever of the two came first.
#[test]
fn a_false_claim_keeps_nobody_out_once_the_manifest_is_here() {
    for false_first in [true, false] {
        let mut w = World::new();
        w.b.known.clear();
        w.b.no_manifest.insert(A);
        let b = known(&w.b);
        let setup = |mut n: Device, seed: u64| {
            n.known = vec![b.clone()];
            n.setup(&b, None, T0, &mut Drbg::new(seed, "N")).unwrap()
        };
        let (real, liar) = (setup(dev(3, A), 3), setup(false_dev(3, A), 4));
        let (first, second) = if false_first { (&liar, &real) } else { (&real, &liar) };
        w.via = Some(C);
        assert_eq!(results(&w.deliver(first, T0)).last(), Some(&"held"));
        assert_eq!(results(&w.deliver(second, T0 + 5)).last(), Some(&"HoldFull"), "what is held stays");
        assert_eq!(w.b.held_senders(), [(A, T0 + 5)], "and it is a reason to look for the manifest again");
        // C claims more devices of A: its share, and no more
        for i in 0..SETUP_HOLD_PER_SENDER as u8 {
            let want = if u32::from(i) + 1 < SETUP_HOLD_PER_SENDER { "held" } else { "HoldFull" };
            assert_eq!(results(&w.deliver(&setup(false_dev(100 + i, A), 50 + u64::from(i)), T0)).last(), Some(&want), "{i}");
        }
        w.via = Some([0xE; 32]);
        assert_eq!(results(&w.deliver(&setup(dev(4, A), 5), T0)).last(), Some(&"held"), "another device of A, by another way");
        // the manifest lists devices 3 and 4
        w.b.known.extend([known(&dev(3, A)), known(&dev(4, A))]);
        w.b.no_manifest.clear();
        let ev = w.b.open_held_setups(T0 + 1, &mut w.rb);
        assert_eq!(results(&ev).iter().filter(|r| **r == "ok").count(), if false_first { 1 } else { 2 });
        if false_first {
            // A's device sends it until it is acknowledged
            assert_eq!(results(&w.deliver(&real, T0 + 2)).last(), Some(&"ok"), "A's own opens at its next sending");
        }
        assert_eq!((w.sessions_with(&dev(3, A)), w.sessions_with(&dev(4, A))), (1, 1));
    }
}

/// Whatever becomes of a setup that opened, it was for this device (`setup_opened`): only one that
/// doesn't open says otherwise.
#[test]
fn a_setup_that_opened_says_so_whatever_becomes_of_it() {
    let mut w = World::new();
    w.b.block(C);
    let opened = |w: &mut World, mut n: Device, seed: u64, to: &Known| {
        let mut rn = Drbg::new(seed, "N");
        n.known = vec![to.clone()];
        let ev = n.setup(to, None, T0, &mut rn).unwrap();
        let got = w.deliver(&ev, T0);
        (*results(&got).last().unwrap(), w.b.setup_opened())
    };
    let b = known(&w.b);
    assert_eq!(opened(&mut w, dev(3, A), 1, &b), ("held", true));
    assert_eq!(opened(&mut w, dev(3, A), 2, &b), ("HoldFull", true), "a second one for the same device");
    // the id of a device that is known, with other keys
    let wrong = Device::new(A, [1; 16], XWingSecretKey::from_seed(SecretBytes::from_array([77; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([78; 32])));
    assert_eq!(opened(&mut w, wrong, 3, &b), ("KeyConfirmationFailed", true));
    assert_eq!(opened(&mut w, dev(5, C), 4, &b), ("UnknownInitiator", true), "blocked");
    assert_eq!(opened(&mut w, dev(6, [0xD; 32]), 5, &b), ("UnknownInitiator", true), "unknown");
    assert_eq!(opened(&mut w, dev(1, A), 6, &b), ("ok", true));
    let other = known(&dev(7, B));
    assert_eq!(opened(&mut w, dev(1, A), 7, &other), ("BadIdentityBlock", false), "for another device");
    let ev = w.b.deliver(999, &[7; 400], T0, &mut Drbg::new(8, "x"));
    assert!(!results(&ev).is_empty() && !w.b.setup_opened(), "it speaks of the last envelope");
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
    w.b.tick(T0 + life + 1, &mut w.rb);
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


// ---- review probes: what happens after a held (or refused) setup is gone ----

/// N (device 3 of A) sets up a session to Bob at T0 and sends a text; `gone` then makes Bob lose
/// the held setup. The manifest that lists N comes, and N's next text after `SETUP_RESEND` carries
/// the setup again. Returns whether Bob has a session with N then, and what he answered.
fn lh_resend(mut w: World, account: [u8; 32], gone: impl FnOnce(&mut World)) -> (usize, Vec<&'static str>) {
    let mut n = dev(3, account);
    let mut rn = Drbg::new(3, "N");
    let kb = known(&w.b);
    n.known = vec![known(&w.b)];
    let setup = n.setup(&kb, None, T0, &mut rn).unwrap();
    w.deliver(&setup, T0);
    let t = |now: u64| ContentObject { ctype: ctype::TEXT, sent_ms: now, parents: vec![], payload: b"hi".to_vec() };
    let first = n.send_content(&B, &t(T0), T0, &mut rn).unwrap();
    w.deliver(&first, T0);
    gone(&mut w);
    w.b.known.push(known(&n));
    let at = T0 + 5 * 60_000 + 10_000;
    w.b.open_held_setups(at, &mut w.rb);
    // N's setup goes again with the first message at most a quarter more than SETUP_RESEND (10 min)
    // after it
    let later = T0 + 13 * 60_000;
    let again = n.send_content(&B, &t(later), later, &mut rn).unwrap();
    assert!(emits(&again).len() > 1, "the setup goes again");
    let got = w.deliver(&again, later);
    (w.sessions_with(&n), results(&got))
}

/// Control: nothing was lost, only the re-send after the session opened.
#[test]
fn lh_0_control_a_setup_first_sent_after_the_manifest_opens() {
    let mut w = World::new();
    let (n, _) = {
        w.b.known.push(known(&dev(3, A)));
        w.new_device(3, A, T0)
    };
    assert_eq!(w.sessions_with(&n), 1);
}

#[test]
fn lh_1_a_setup_whose_hold_expired_opens_when_it_is_sent_again() {
    let (s, r) = lh_resend(World::new(), A, |w| {
        let _ = w.b.tick(T0 + HISTORY_RESUME.as_millis() as u64 + 1, &mut w.rb);
    });
    assert_eq!(s, 1, "{r:?}");
}

/// Another account that knows Bob's prekey claims devices of A: no signature or key of A's is
/// needed to be held, only A's account id.
#[test]
fn lh_2_a_setup_pushed_out_by_forged_claims_opens_when_it_is_sent_again() {
    let (s, r) = lh_resend(World::new(), A, |w| {
        for i in 0..SETUP_HOLD_MAX as u8 {
            // device keys made up by a third party; only the account id is A's
            w.new_device(60 + i, A, T0 + 1000 + u64::from(i));
        }
    });
    assert_eq!(s, 1, "{r:?}");
}

/// The same without the hold: the account was not known yet when the setup came (refused).
#[test]
fn lh_3_a_refused_setup_opens_when_it_is_sent_again() {
    let (s, r) = lh_resend(World::new(), C, |_| ());
    assert_eq!(s, 1, "{r:?}");
}

// ---- orch's rulings on the hold (issue #1, 7808489675, 7808579486, 7808670964) ----

/// Device `i` of `account` sets up a session to Bob at `now` and sends a text, as `new_device`,
/// but keeps its generator for a re-send.
fn start(w: &mut World, i: u8, account: [u8; 32], now: u64) -> (Device, Drbg, Vec<Event>) {
    let mut n = dev(i, account);
    let mut rn = Drbg::new(u64::from(i), "N");
    n.known = vec![known(&w.b)];
    let kb = known(&w.b);
    let setup = n.setup(&kb, None, now, &mut rn).unwrap();
    let mut got = w.deliver(&setup, now);
    let text = ContentObject { ctype: ctype::TEXT, sent_ms: now, parents: vec![], payload: b"hi".to_vec() };
    let sent = n.send_content(&B, &text, now, &mut rn).unwrap();
    got.extend(w.deliver(&sent, now));
    (n, rn, got)
}

/// N's next text, a quarter more than `SETUP_RESEND` after `first`, carries its setup again; Bob gets both.
fn send_again(w: &mut World, n: &mut Device, rn: &mut Drbg, first: u64) -> Vec<Event> {
    let later = first + 13 * 60_000;
    let t = ContentObject { ctype: ctype::TEXT, sent_ms: later, parents: vec![], payload: b"again".to_vec() };
    let again = n.send_content(&B, &t, later, rn).unwrap();
    assert!(emits(&again).len() > 1, "the setup goes again");
    w.deliver(&again, later)
}

/// `count` setups from devices made up by a third party, each claiming a device of `account`
/// (only the account id is A's), from device id `first` on. Returns how many were held.
fn fakes(w: &mut World, first: u8, count: u8, account: [u8; 32], now: u64) -> usize {
    let before = w.b.held_setups();
    for i in 0..count {
        w.new_device(first + i, account, now + u64::from(i));
    }
    w.b.held_setups() - before
}

fn bob_store(name: &str) -> (Store, TestRng) {
    let dir = std::env::temp_dir().join(format!("hp-session-hold-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut rng = TestRng::seeded(7);
    (Store::create_plain_for_test(&dir, &mut rng).unwrap(), rng)
}

fn held_rows(st: &Store) -> i64 {
    st.conn().query_row("SELECT count(*) FROM held_setup", [], |r| r.get(0)).unwrap()
}

#[test]
fn sixty_five_made_up_claims_leave_sixty_four_held_and_stored() {
    let max = SETUP_HOLD_MAX as usize;
    assert_eq!(max, 64);
    let mut w = World::new();
    assert_eq!(fakes(&mut w, 100, 65, A, T0), max, "the 65th is not held");
    assert_eq!(w.b.held_setups(), max);
    let (mut st, mut rng) = bob_store("rows");
    store::commit(&mut st, &mut w.b, &[], T0 + 1000, &mut rng).unwrap();
    assert_eq!(held_rows(&st), 64, "one sealed row per held setup");
    // a row leaves with its setup
    w.b.tick(T0 + HISTORY_RESUME.as_millis() as u64 + 1000, &mut w.rb);
    store::commit(&mut st, &mut w.b, &[], T0 + HISTORY_RESUME.as_millis() as u64 + 1000, &mut rng).unwrap();
    assert_eq!(held_rows(&st), 0);
}

#[test]
fn a_real_setup_held_before_sixty_five_fakes_still_opens_with_its_manifest() {
    let mut w = World::new();
    let (n, _, got) = start(&mut w, 3, A, T0);
    assert_eq!(w.b.held_setups(), 1, "{:?}", results(&got));
    assert_eq!(fakes(&mut w, 100, 65, A, T0 + 1000), SETUP_HOLD_MAX as usize - 1);
    w.b.known.push(known(&n));
    let ev = w.b.open_held_setups(T0 + 5000, &mut w.rb);
    assert!(results(&ev).contains(&"ok"), "{:?}", results(&ev));
    assert_eq!(w.sessions_with(&n), 1);
    assert_eq!(texts(&ev), 1, "with the text that waited");
}

#[test]
fn a_real_setup_that_came_after_a_full_hold_opens_when_it_is_sent_again() {
    let mut w = World::new();
    assert_eq!(fakes(&mut w, 100, 64, A, T0), SETUP_HOLD_MAX as usize);
    let (mut n, mut rn, got) = start(&mut w, 3, A, T0 + 1000);
    assert_eq!(w.sessions_with(&n), 0, "{:?}", results(&got));
    assert_eq!(w.b.held_setups(), SETUP_HOLD_MAX as usize, "not held, and nothing held went");
    // A's manifest lists N; the hold had nothing of N's to open
    w.b.known.push(known(&n));
    assert!(!results(&w.b.open_held_setups(T0 + 2000, &mut w.rb)).contains(&"ok"));
    let ev = send_again(&mut w, &mut n, &mut rn, T0 + 1000);
    assert_eq!(w.sessions_with(&n), 1, "{:?}", results(&ev));
    assert_eq!(texts(&ev), 2, "both texts");
}

/// The same when the share of the link's account was full from the start: A's own link brought
/// 16 made-up claims before N's real setup.
#[test]
fn a_real_setup_refused_by_its_links_full_share_opens_when_it_is_sent_again() {
    let mut w = World::new();
    w.via = Some(A);
    let share = SETUP_HOLD_PER_SENDER as u8;
    assert_eq!(share, 16);
    assert_eq!(fakes(&mut w, 100, share, A, T0), usize::from(share));
    let (mut n, mut rn, _) = start(&mut w, 3, A, T0 + 1000);
    assert_eq!(w.b.held_setups(), usize::from(share), "not held");
    w.b.known.push(known(&n));
    let ev = send_again(&mut w, &mut n, &mut rn, T0 + 1000);
    assert_eq!(w.sessions_with(&n), 1, "{:?}", results(&ev));
    assert_eq!(texts(&ev), 2);
}

#[test]
fn one_contacts_seventeenth_fake_is_refused_while_another_contacts_real_setup_stays_held() {
    let mut w = World::new();
    w.b.known.push(known(&dev(40, C)));
    // N, A's new device, on A's link
    w.via = Some(A);
    let (n, _, _) = start(&mut w, 3, A, T0);
    assert_eq!(w.b.held_setups(), 1);
    // contact C's link brings 17 made-up claims of A's devices
    w.via = Some(C);
    let share = SETUP_HOLD_PER_SENDER as u8;
    assert_eq!(fakes(&mut w, 100, share, A, T0 + 1000), usize::from(share));
    assert_eq!(fakes(&mut w, 100 + share, 1, A, T0 + 2000), 0, "the 17th from C is not held");
    assert_eq!(w.b.held_setups(), usize::from(share) + 1);
    // a claim with no known sender still counts only against the total
    w.via = None;
    assert_eq!(fakes(&mut w, 150, 1, A, T0 + 3000), 1);
    w.b.known.push(known(&n));
    let ev = w.b.open_held_setups(T0 + 5000, &mut w.rb);
    assert_eq!(w.sessions_with(&n), 1, "{:?}", results(&ev));
}

#[test]
fn a_second_setup_for_a_held_pair_is_not_held_and_the_first_still_opens() {
    let mut w = World::new();
    let (n, _, _) = start(&mut w, 3, A, T0);
    assert_eq!(w.b.held_setups(), 1);
    // another setup claiming the same device (other keys: made up, or N's own second try)
    let mut other = dev(3, A);
    let mut ro = Drbg::new(99, "other");
    let s2 = other.setup(&known(&w.b), None, T0 + 1000, &mut ro).unwrap();
    w.deliver(&s2, T0 + 1000);
    assert_eq!(w.b.held_setups(), 1, "not held beside the first");
    w.b.known.push(known(&n));
    let ev = w.b.open_held_setups(T0 + 2000, &mut w.rb);
    assert_eq!(w.sessions_with(&n), 1, "{:?}", results(&ev));
    assert_eq!(texts(&ev), 1);
}

#[test]
fn a_setup_held_before_a_restart_opens_after_it() {
    let (mut st, mut rng) = bob_store("restart");
    let mut w = World::new();
    w.via = Some(A);
    let (n, _, got) = start(&mut w, 3, A, T0);
    assert_eq!(w.b.held_setups(), 1, "{:?}", results(&got));
    store::commit(&mut st, &mut w.b, &[], T0 + 1000, &mut rng).unwrap();
    // the app stops; Bob's device is loaded again from the store
    let known_before = w.b.known.clone();
    let b = dev(2, B);
    let (spk_id, _) = b.spk_public();
    let dik = XWingSecretKey::from_seed(SecretBytes::from_array([2u8.wrapping_mul(3).wrapping_add(1); 32]));
    let spk = XwhSecretKey::from_seed(SecretBytes::from_array([2u8.wrapping_mul(5).wrapping_add(2); 32]));
    w.b = store::load(&st, dik, spk_id, spk).unwrap().unwrap();
    w.b.known = known_before;
    assert_eq!(w.b.held_setups(), 1, "the hold was stored");
    w.b.known.push(known(&n));
    let ev = w.b.open_held_setups(T0 + 60_000, &mut w.rb);
    assert_eq!(w.sessions_with(&n), 1, "{:?}", results(&ev));
    assert_eq!(texts(&ev), 1, "and the text, held as an envelope, opens with it");
    store::commit(&mut st, &mut w.b, &[], T0 + 61_000, &mut rng).unwrap();
    assert_eq!(held_rows(&st), 0);
}

// ---- a forgotten contact (reviewer, issue #1, 7831185767 and 7924602360) ----

/// A is removed: its held setups go, of devices there is no session with too, with their rows;
/// C's stays and opens. A's setup sent again is judged as any new one: refused while A is not
/// known, opened once if A is a contact again and lists the device, never a second time.
#[test]
fn a_forgotten_accounts_held_setups_go_and_another_accounts_stay() {
    let (mut st, mut rng) = bob_store("forget");
    let mut w = World::new();
    w.b.known.push(known(&dev(40, C)));
    let mut n = dev(3, A);
    n.known = vec![known(&w.b)];
    let setup = n.setup(&known(&w.b), None, T0, &mut Drbg::new(3, "N")).unwrap();
    w.deliver(&setup, T0);
    start(&mut w, 4, A, T0);
    let (c, _, _) = start(&mut w, 41, C, T0);
    assert_eq!(w.b.held_setups(), 3);
    store::commit(&mut st, &mut w.b, &[], T0 + 1000, &mut rng).unwrap();
    assert_eq!(held_rows(&st), 3);

    w.b.forget_held_setups(&A);
    w.b.known.retain(|k| k.account != A);
    assert_eq!(w.b.held_setups(), 1);
    store::commit(&mut st, &mut w.b, &[], T0 + 2000, &mut rng).unwrap();
    assert_eq!(held_rows(&st), 1);
    let seen: i64 = st.conn().query_row("SELECT count(*) FROM seen_envelope", [], |r| r.get(0)).unwrap();
    assert_eq!(seen as usize, w.b.seen_envelopes(), "the rows follow the memory");

    // sent again after the removal: a stranger's setup
    let again = results(&w.deliver(&setup, T0 + 3000));
    assert_eq!(again.last(), Some(&"UnknownInitiator"), "{again:?}");
    assert_eq!((w.b.held_setups(), w.sessions_with(&n)), (1, 0));
    // A is a contact again, with the device listed: it opens, once
    w.b.known.push(known(&n));
    assert!(results(&w.deliver(&setup, T0 + 4000)).contains(&"ok"));
    let replay = results(&w.deliver(&setup, T0 + 5000));
    assert!(replay.iter().all(|r| *r == "dup"), "{replay:?}");
    assert_eq!(w.sessions_with(&n), 1);

    w.b.known.push(known(&c));
    let ev = w.b.open_held_setups(T0 + 6000, &mut w.rb);
    assert!(results(&ev).contains(&"ok"), "{:?}", results(&ev));
    assert_eq!(w.sessions_with(&c), 1);
}

/// Forgetting never touches a setup that opened: its replay stays a duplicate, though the
/// session it made is gone, whether the setup came straight or through the hold.
#[test]
fn a_setup_that_opened_before_its_account_was_forgotten_does_not_open_again() {
    for through_hold in [false, true] {
        let mut w = World::new();
        let mut n = dev(3, A);
        n.known = vec![known(&w.b)];
        let setup = n.setup(&known(&w.b), None, T0, &mut Drbg::new(3, "N")).unwrap();
        if through_hold {
            w.deliver(&setup, T0);
            assert_eq!(w.b.held_setups(), 1);
        }
        w.b.known.push(known(&n));
        let ev = if through_hold { w.b.open_held_setups(T0 + 1000, &mut w.rb) } else { w.deliver(&setup, T0) };
        assert!(results(&ev).contains(&"ok"));
        w.b.forget_held_setups(&A);
        w.b.forget_device(&A, &n.device_id);
        assert_eq!(w.sessions_with(&n), 0);
        w.b.known.push(known(&n));
        let replay = results(&w.deliver(&setup, T0 + 2000));
        assert!(!replay.is_empty() && replay.iter().all(|r| *r == "dup"), "{replay:?}");
        assert_eq!((w.sessions_with(&n), w.b.held_setups()), (0, 0));
    }
}
