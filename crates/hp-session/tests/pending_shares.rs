//! M1b §6.4: every account and every link has its share of the pending fragment objects, so that
//! nobody keeps other devices' setups out with a few bundles.

use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_session::testkit::Drbg;
use hp_session::{Bringer, Device, Event, Known};
use hp_wire::consts::{BUNDLE_MAX_LIFETIME, FRAGMENT_DATA_LEN, FRAGMENT_OBJECTS_MAX, FRAGMENT_OBJECTS_PER_LINK};
use hp_wire::session::{Envelope, Fragment};
use std::collections::BTreeSet;

type Env = [u8; 408];
const LIFE: u64 = BUNDLE_MAX_LIFETIME.as_millis() as u64;
const PER: u32 = FRAGMENT_OBJECTS_PER_LINK;
const HOUR: u64 = 3_600_000;

fn dev(i: u8, account: u8) -> Device {
    Device::new([account; 32], [i; 16], XWingSecretKey::from_seed(SecretBytes::from_array([i ^ 0x55; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([i ^ 0xAA; 32])))
}
fn known(d: &Device) -> Known {
    let (spk_id, spk_pub) = d.spk_public();
    Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
}

/// Fragment `index` of made-up object `n`, which has 64.
fn made_up(n: u64, index: u8) -> Env {
    let f = Fragment { obj: 1, object_id: n.to_be_bytes(), index, count: 64, total_len: 64 * FRAGMENT_DATA_LEN as u16, data: Box::new([n as u8; FRAGMENT_DATA_LEN]) };
    Envelope::Fragment(f).encode().unwrap()
}

/// Device B, which gets setups from A.
struct W {
    b: Device,
    rng: Drbg,
    tag: u64,
}

impl W {
    fn new(seed: u64) -> W {
        let mut b = dev(2, 0xB);
        b.known = vec![known(&dev(1, 0xA))];
        W { b, rng: Drbg::new(seed, "B"), tag: 0 }
    }
    fn hears(&mut self, e: &Env, now: u64, from: Bringer) -> &'static str {
        self.tag += 1;
        let ev = self.b.deliver_on(self.tag, e, now, &mut self.rng, from);
        ev.iter().find_map(|x| if let Event::Recv { tag, result } = x { (*tag == self.tag).then_some(*result) } else { None }).unwrap_or_else(|| panic!("{ev:?}"))
    }
    fn all(&mut self, envs: &[Env], now: u64, from: Bringer) -> &'static str {
        envs.iter().map(|e| self.hears(e, now, from)).last().unwrap()
    }
    fn pieces(&self, n: u64) -> usize {
        self.b.pending_objects().iter().find(|x| x.0 == n.to_be_bytes()).map_or(0, |x| x.1)
    }
}

/// The fragments of a setup from A to B.
fn setup(seed: u64) -> Vec<Env> {
    let (mut a, b) = (dev(1, 0xA), dev(2, 0xB));
    let ev = a.setup(&known(&b), None, 0, &mut Drbg::new(seed, "A")).unwrap();
    ev.iter().filter_map(|e| if let Event::Emit { envelope, .. } = e { Some(*envelope) } else { None }).collect()
}

#[test]
fn one_link_fills_its_own_share_only() {
    let (mut w, s) = (W::new(1), setup(1));
    for n in 1..=1_000 {
        assert_eq!(w.hears(&made_up(n, 0), 1, Bringer::Link(1)), "held");
    }
    assert_eq!(w.b.pending_objects().len(), PER as usize);
    assert_eq!(w.all(&s, 2, Bringer::Link(2)), "ok");
}

/// All places taken by strangers: there is room for a stranger's object and a contact's, and what a
/// contact's device brought stays, whoever sends what.
#[test]
fn a_strangers_object_never_takes_the_place_of_a_contacts() {
    let (mut w, s) = (W::new(2), setup(2));
    let contact = Bringer::Account([0xC; 32]);
    let (first, rest) = s.split_at(3);
    w.all(first, 1, contact);
    for n in 1..=2_000 {
        assert_eq!(w.hears(&made_up(n, 0), 2, Bringer::Link(n % 50)), "held");
        assert!(w.b.pending_objects().len() <= FRAGMENT_OBJECTS_MAX as usize);
    }
    assert_eq!(w.b.pending_objects().len(), FRAGMENT_OBJECTS_MAX as usize);
    assert_eq!(w.all(rest, 3, contact), "ok");
    // the contact's own share is its own too
    for n in 5_001..=5_100 {
        assert_eq!(w.hears(&made_up(n, 0), 4, contact), "held");
    }
    assert_eq!(w.b.pending_objects().iter().filter(|(id, _)| u64::from_be_bytes(*id) > 5_000).count(), PER as usize);
}

/// Accounts own at most 48 of the 64 places together, so that four of them don't keep every setup
/// of a stranger out for months. With their places taken, a new object of an account takes one of
/// the account that owns the most, and of its own if none owns more.
#[test]
fn accounts_together_leave_places_for_links() {
    let (mut w, s) = (W::new(3), setup(3));
    let acc = |k: u64| Bringer::Account([k as u8; 32]);
    let count = |w: &W, b: Bringer| w.b.pending_objects().iter().filter(|x| w.b.pending_owner(&x.0) == Some(b)).count();
    for n in 0..200 {
        assert_eq!(w.hears(&made_up(n, 0), 1, acc(n % 5)), "held");
    }
    let all: Vec<usize> = (0..5).map(|k| count(&w, acc(k))).collect();
    assert_eq!((all.iter().sum::<usize>(), w.b.pending_objects().len()), (48, 48));
    assert!(all.iter().all(|n| (9..=10).contains(n)), "{all:?}");
    // two take their whole share: they push out only what others have more of than they do
    for n in 0..100 {
        w.hears(&made_up(1_000 + n, 0), 2, acc(n % 2));
    }
    let now: Vec<usize> = (0..5).map(|k| count(&w, acc(k))).collect();
    assert_eq!(now.iter().sum::<usize>(), 48);
    assert!(now.iter().all(|n| *n >= 9), "{now:?}");
    // a sixth comes in, and a stranger's setup opens beside a flood of theirs
    assert_eq!(w.hears(&made_up(2_000, 0), 3, acc(9)), "held");
    assert_eq!(count(&w, acc(9)), 1);
    for (k, e) in s.iter().enumerate() {
        let r = w.hears(e, 4, Bringer::Link(1));
        assert_eq!(r, if k == s.len() - 1 { "ok" } else { "held" });
        for n in 0..20 {
            w.hears(&made_up(3_000 + 100 * k as u64 + n, 0), 4, acc(n));
        }
    }
}

/// No takeover makes a 49th object of accounts.
#[test]
fn a_takeover_keeps_to_the_places_of_accounts() {
    let mut w = W::new(12);
    let acc = |k: u64| Bringer::Account([k as u8; 32]);
    for n in 0..48 {
        w.hears(&made_up(n, 0), 1, acc(n / 16));
    }
    w.hears(&made_up(900, 0), 1, Bringer::Link(1));
    for k in 1..4 {
        w.hears(&made_up(900, k), 1, acc(7));
    }
    assert_eq!(w.b.pending_owner(&900u64.to_be_bytes()), Some(Bringer::Link(1)));
    // but one account may take over what another had
    for k in 1..4 {
        w.hears(&made_up(3, k), 1, acc(7));
    }
    assert_eq!(w.b.pending_owner(&3u64.to_be_bytes()), Some(acc(7)));
}

/// What went is unseen: the same bytes complete it later.
#[test]
fn a_setup_that_had_to_go_opens_when_it_comes_again() {
    let (mut w, s) = (W::new(4), setup(4));
    let link = Bringer::Link(1);
    let id: [u8; 8] = s[0][3..11].try_into().unwrap();
    w.hears(&s[0], 1, link);
    let mut n = 0;
    while w.b.pending_objects().iter().any(|x| x.0 == id) {
        n += 1;
        w.hears(&made_up(n, 0), 2, link);
    }
    assert!(n >= u64::from(PER));
    assert_eq!(w.all(&s, 3, link), "ok");
}

/// An object belongs to whoever has brought most of its different pieces, an account or a link; with
/// a tie to the one it belonged to.
#[test]
fn who_brings_most_has_it() {
    let mut w = W::new(5);
    let (contact, one, two) = (Bringer::Account([0xC; 32]), Bringer::Link(1), Bringer::Link(2));
    let id = 1u64.to_be_bytes();
    let mut k = 0;
    let mut brings = |w: &mut W, from: Bringer| {
        assert_eq!(w.hears(&made_up(1, k), 1, from), "held");
        k += 1;
        w.b.pending_owner(&id)
    };
    assert_eq!(brings(&mut w, one), Some(one));
    assert_eq!(brings(&mut w, contact), Some(one), "a tie");
    assert_eq!(brings(&mut w, contact), Some(contact));
    assert_eq!(brings(&mut w, two), Some(contact));
    assert_eq!(brings(&mut w, two), Some(contact));
    assert_eq!(brings(&mut w, Bringer::Unknown), Some(contact), "nobody knows whose: it changes nothing");
    assert_eq!(brings(&mut w, two), Some(two), "a link from an account, too");
    // a repeated piece is no new one
    for _ in 0..5 {
        assert_eq!(w.hears(&made_up(1, 0), 1, one), "dup");
    }
    assert_eq!(w.b.pending_owner(&id), Some(two));
    // what nobody is known to have brought belongs to the first who brings a new piece
    w.hears(&made_up(2, 0), 1, Bringer::Unknown);
    w.hears(&made_up(2, 1), 1, one);
    assert_eq!(w.b.pending_owner(&2u64.to_be_bytes()), Some(one));
}

/// Somebody with one piece of a setup that the device lacks doesn't get the setup into their own
/// share, where every object of theirs might push it out: not over a link, and not a contact, whose
/// bundles cost no postage.
#[test]
fn one_piece_does_not_buy_a_setup() {
    for (seed, from) in [(13, Bringer::Link(2)), (14, Bringer::Account([0xC; 32]))] {
        let (mut w, s) = (W::new(seed), setup(seed));
        w.all(&s[..12], 1, Bringer::Link(1));
        w.hears(&s[12], 1, from);
        for n in 0..3_000 {
            w.hears(&made_up(n, 0), 2, from);
        }
        assert_eq!(w.all(&s[13..], 3, Bringer::Link(1)), "ok");
    }
}

/// A full share takes over no object: it would hold more than its part.
#[test]
fn a_full_share_takes_over_nothing() {
    let mut w = W::new(6);
    for n in 0..u64::from(PER) {
        w.hears(&made_up(n, 0), 1, Bringer::Link(1));
        w.hears(&made_up(100 + n, 0), 1, Bringer::Link(2));
    }
    for n in 0..u64::from(PER) {
        w.hears(&made_up(n, 1), 1, Bringer::Link(2));
        w.hears(&made_up(n, 2), 1, Bringer::Link(2));
    }
    for n in 1_000..1_200 {
        w.hears(&made_up(n, 0), 1, Bringer::Link(2));
    }
    assert!((0..u64::from(PER)).all(|n| w.pieces(n) == 3), "link 1's are still its own");
    assert_eq!(w.b.pending_objects().len(), 2 * PER as usize);
}

/// However often a new piece comes, an object ends 144 h after its first one, also over a restart.
#[test]
fn an_object_has_an_end() {
    let end = hp_wire::consts::FRAGMENT_OBJECT_LIFE.as_millis() as u64;
    assert_eq!(end, 2 * LIFE);
    let mut w = W::new(9);
    for k in 0..12 {
        w.hears(&made_up(1, k), 5 + u64::from(k) * 12 * HOUR, Bringer::Link(1));
        w.b.tick(5 + u64::from(k) * 12 * HOUR);
    }
    let blob = w.b.save();
    // the keys of `dev(2, _)`
    let (dik, spk) = (XWingSecretKey::from_seed(SecretBytes::from_array([2 ^ 0x55; 32])), XwhSecretKey::from_seed(SecretBytes::from_array([2 ^ 0xAA; 32])));
    w.b = Device::load(&blob, dik, 1, spk).unwrap();
    w.hears(&made_up(1, 12), 5 + end, Bringer::Link(1));
    w.b.tick(5 + end);
    assert_eq!(w.pieces(1), 13);
    w.b.tick(5 + end + 1);
    assert_eq!(w.b.pending_objects().len(), 0);
    assert_eq!(w.hears(&made_up(1, 3), 5 + end + 2, Bringer::Link(1)), "held", "its pieces are unseen");
}

/// An envelope that no session opened within 72 h is unseen again (§6.5): its bundle can come once
/// more, when the setup is there.
#[test]
fn a_held_envelope_that_ended_can_come_again() {
    let (mut a, b) = (dev(1, 0xA), dev(2, 0xB));
    a.known = vec![known(&b)];
    let mut rng = Drbg::new(10, "A");
    let envs = |ev: Vec<Event>| -> Vec<Env> { ev.iter().filter_map(|e| if let Event::Emit { envelope, .. } = e { Some(*envelope) } else { None }).collect() };
    let s = envs(a.setup(&known(&b), None, 0, &mut rng).unwrap());
    let c = hp_wire::session::ContentObject { ctype: 1, sent_ms: 1, parents: vec![], payload: b"hi".to_vec() };
    let m = envs(a.send_content(&[0xB; 32], &c, 1, &mut rng).unwrap());
    let mut w = W::new(10);
    let link = Bringer::Link(1);
    assert_eq!((w.all(&m, 1, link), w.all(&m, 2, link)), ("held", "dup"));
    w.b.tick(1 + LIFE);
    assert_eq!(w.all(&m, 1 + LIFE, link), "dup");
    w.b.tick(2 + LIFE);
    assert_eq!(w.all(&s, 3 + LIFE, link), "ok");
    assert_eq!(w.all(&m, 4 + LIFE, link), "ok");
}

/// The 72 h count from the last new piece, so that copies add up.
#[test]
fn an_object_that_makes_progress_stays() {
    let mut w = W::new(7);
    let link = Bringer::Link(1);
    let step = LIFE / 4 - 1;
    for k in 0..5 {
        w.hears(&made_up(1, k), u64::from(k) * step, link);
        w.hears(&made_up(2, 0), u64::from(k) * step, link);
        w.b.tick(u64::from(k) * step + 5);
    }
    assert_eq!(w.pieces(1), 5);
    let t = 4 * step;
    w.b.tick(t + LIFE);
    assert_eq!(w.pieces(1), 5);
    w.b.tick(t + LIFE + 1);
    assert_eq!((w.pieces(1), w.b.pending_objects().len()), (0, 0));
}

/// Whoever sees a setup's fragments go by can add a made-up one. It costs that one try: the
/// setup's own fragments are unseen again.
#[test]
fn a_made_up_piece_does_not_end_a_setup() {
    let (mut w, s) = (W::new(8), setup(8));
    let link = Bringer::Link(1);
    let mut bad = s[4];
    bad[20] ^= 1;
    w.hears(&bad, 1, link);
    let r: Vec<&str> = s.iter().map(|e| w.hears(e, 1, link)).collect();
    assert_eq!(r.iter().filter(|x| **x == "Malformed").count(), 2, "its own piece 4, and the whole");
    assert_eq!(w.b.sessions.len(), 0);
    assert_eq!(w.all(&s, 2, link), "ok");
}

/// Somebody on the same relay as a real setup, or a contact on whose bound link it comes, keeps 15 objects there that look further along than it,
/// and sends a first fragment again and again, `rate` an hour. The setup and its copies (§3.7
/// rule 4) lose 30 % of their fragments. In how many of `runs` it opens within 72 h.
fn opened(relay: Bringer, runs: u64, pieces: u8, rate: u64) -> u64 {
    // the times of a setup and its copies, in minutes
    const AT: [u64; 10] = [0, 10, 30, 70, 150, 310, 630, 1_270, 2_550, 3_990];
    (0..runs)
        .filter(|&run| {
            let (mut w, s) = (W::new(100 + run), setup(run));
            let mut dice = Drbg::new(run, "dice");
            let mut draw = |n: u64| {
                use rand_core::Rng;
                dice.next_u64() % n
            };
            for n in 0..u64::from(PER) - 1 {
                for k in 0..pieces {
                    w.hears(&made_up(n, k), 0, relay);
                }
            }
            let mut all: Vec<(u64, Env)> = Vec::new();
            for m in AT {
                all.extend(s.iter().enumerate().filter(|_| draw(10) >= 3).map(|(i, e)| (1 + m * 60_000 + i as u64 * 1_000, *e)).collect::<Vec<_>>());
            }
            let every = HOUR / rate;
            let from = draw(every);
            all.extend((0..72 * rate).map(|k| (from + k * every, made_up(1_000 + k, 0))));
            all.sort_by_key(|x| x.0);
            all.iter().any(|(t, e)| w.hears(e, *t, relay) == "ok")
        })
        .count() as u64
}

/// M1b §6.4, "what it costs": pushing the setup out takes a flood, not one bundle after each copy.
#[test]
fn a_flood_on_the_same_relay_rarely_keeps_a_setup_out() {
    for (pieces, rate) in [(0, 60), (18, 4), (60, 4), (18, 16)] {
        let ok = opened(Bringer::Link(1), 60, pieces, rate);
        println!("15 objects of {pieces} pieces and {rate} first fragments an hour: the setup opens in {ok} of 60 runs");
        assert!(ok >= 45, "{pieces} {rate}");
    }
}

#[test]
fn the_shares_add_up() {
    assert_eq!(FRAGMENT_OBJECTS_MAX % PER, 0);
    let ids: BTreeSet<Env> = (0..4).map(|k| made_up(1, k)).collect();
    assert_eq!(ids.len(), 4);
}

/// The table of M1b §6.4: run by hand, `--ignored --nocapture`.
#[test]
#[ignore = "a table, some minutes"]
fn what_a_flood_costs() {
    for (name, relay) in [("link", Bringer::Link(1)), ("bound link", Bringer::Account([0xC; 32]))] {
        let rates = [1, 2, 4, 8, 16, 64, 128, 256];
        let ok: Vec<u64> = std::thread::scope(|s| {
            let all: Vec<_> = rates.iter().map(|r| s.spawn(move || opened(relay, 60, 18, *r))).collect();
            all.into_iter().map(|h| h.join().unwrap()).collect()
        });
        println!("{name}: 60 runs, 15 objects of 18 pieces, then {rates:?} an hour: {ok:?}; single pieces, 60 an hour: {}", opened(relay, 60, 0, 60));
    }
}
