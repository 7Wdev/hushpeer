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
        ev.iter().find_map(|x| if let Event::Recv { tag, result } = x { (*tag == self.tag).then_some(*result) } else { None }).unwrap()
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

/// With every place taken over bound links there is no room, for a contact neither.
#[test]
fn no_room_when_contacts_have_all() {
    let mut w = W::new(3);
    for n in 0..u64::from(FRAGMENT_OBJECTS_MAX) {
        assert_eq!(w.hears(&made_up(n, 0), 1, Bringer::Account([(n / u64::from(PER)) as u8; 32])), "held");
    }
    let before = w.b.pending_objects();
    for from in [Bringer::Link(1), Bringer::Unknown, Bringer::Account([0xC; 32])] {
        assert_eq!(w.hears(&made_up(900, 0), 2, from), "HoldFull");
    }
    assert_eq!(w.b.pending_objects(), before);
    assert_eq!(w.hears(&made_up(3, 1), 2, Bringer::Link(1)), "held", "a piece of a pending one");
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

/// An object belongs to who brought its last new piece, but a contact's stays the contact's.
#[test]
fn who_brings_the_next_piece_has_it() {
    let mut w = W::new(5);
    let contact = Bringer::Account([0xC; 32]);
    // a contact's device carries on what a stranger began, and a stranger adds to it
    w.hears(&made_up(1, 0), 1, Bringer::Link(1));
    w.hears(&made_up(1, 1), 1, contact);
    w.hears(&made_up(1, 2), 1, Bringer::Link(2));
    // a repeated piece is no new one
    w.hears(&made_up(2, 0), 1, Bringer::Link(3));
    assert_eq!(w.hears(&made_up(2, 0), 1, contact), "dup");
    for n in 100..3_000 {
        w.hears(&made_up(n, 0), 2, Bringer::Link(n % 7));
    }
    assert_eq!((w.pieces(1), w.pieces(2)), (3, 0));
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
    }
    for n in 1_000..1_200 {
        w.hears(&made_up(n, 0), 1, Bringer::Link(2));
    }
    assert!((0..u64::from(PER)).all(|n| w.pieces(n) == 2), "link 1's are still its own");
    assert_eq!(w.b.pending_objects().len(), 2 * PER as usize);
}

/// The 72 h count from the last new piece, so that copies add up.
#[test]
fn an_object_that_makes_progress_stays() {
    let mut w = W::new(7);
    let link = Bringer::Link(1);
    for k in 0..5 {
        w.hears(&made_up(1, k), u64::from(k) * (LIFE - 1), link);
        w.hears(&made_up(2, 0), u64::from(k) * (LIFE - 1), link);
        w.b.tick(u64::from(k) * (LIFE - 1) + 5);
    }
    assert_eq!(w.pieces(1), 5);
    let t = 4 * (LIFE - 1);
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

/// Somebody on the same relay as a real setup keeps 15 objects there that look further along than it,
/// and sends a first fragment again and again, `rate` an hour. The setup and its copies (§3.7
/// rule 4) lose 30 % of their fragments. In how many of `runs` it opens within 72 h.
fn opened(runs: u64, pieces: u8, rate: u64) -> u64 {
    // the times of a setup and its copies, in minutes
    const AT: [u64; 10] = [0, 10, 30, 70, 150, 310, 630, 1_270, 2_550, 3_990];
    let relay = Bringer::Link(1);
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
        let ok = opened(60, pieces, rate);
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
