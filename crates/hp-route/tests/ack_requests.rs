//! M5a, M2 §4.4: what a device asks for tells nobody what it holds. A peer that is played by the
//! test sends ack offers that claim every ack.

use hp_crypto::test_rng::TestRng;
use hp_crypto::{postage_mint, SecretBytes};
use hp_route::filter::{bloom_build, bloom_honest, link_salt};
use hp_route::{Input, LinkId, Output, OwnKept, OwnPlace, RouteEvent, RouteParams, Router, TagSource};
use hp_wire::route::{split, Bloom, Hello, PositionSet, Reassembly, RouteMsg, RoutePart};
use hp_wire::{Bundle, BundleFields, BundleKind, Frame, FrameSize, Payload};
use rand_core::Rng;

const T0: u64 = 1_785_542_400_000;
const HOUR: u64 = 3_600_000;

fn node() -> Router {
    let mut r = Router::new(RouteParams::production().with_min_postage(4, 4), T0);
    let own = TagSource { tag_key: SecretBytes::from_array([1; 32]), device_id: [1; 16] };
    r.step(Input::SetSources { own, duties: vec![] }, T0, &mut TestRng::seeded(1));
    r
}

fn bundle(seed: u8) -> Bundle {
    let tags = [[0x77; 8], [seed ^ 0x81; 8], [seed ^ 0x42; 8], [seed ^ 0x23; 8], commit(seed)];
    let fields = BundleFields { priority: 2, hops_left: 32, copies: 8, expiry: (T0 / 60_000) as u32 + 72 * 60, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new([seed; 408])) };
    let mut b = Bundle::new(BundleKind::Msg, fields).unwrap();
    b.set_postage_nonce(postage_mint(b.bundle_id(), 4).unwrap());
    b
}

fn commit(seed: u8) -> [u8; 8] {
    [seed ^ 0x14; 8]
}

struct Peer {
    link: LinkId,
    seq: u16,
    re: Reassembly,
}

impl Peer {
    fn new(r: &mut Router, link: LinkId, now: u64, rng: &mut TestRng) -> Self {
        r.step(Input::LinkUp { link, frame: FrameSize::S, link_secret: [link as u8; 32], uplink: false, metered: false }, now, rng);
        let mut p = Self { link, seq: 0, re: Reassembly::default() };
        p.say(r, RouteMsg::Hello(Hello { period: now / HOUR, frame_m: false, uplink: false, metered: false, battery: 3, store_free_kib: 1 << 20 }), now, rng);
        p
    }

    fn say(&mut self, r: &mut Router, m: RouteMsg, now: u64, rng: &mut TestRng) {
        for part in split(&m, self.seq, FrameSize::S.cap()).unwrap() {
            let plaintext = Frame::Control(part.encode().unwrap()).encode(FrameSize::S).unwrap();
            r.step(Input::Frame { link: self.link, plaintext }, now, rng);
        }
        self.seq += 1;
    }

    /// All that the router sends: the commits it asks for, and how many secrets it pushes.
    fn hears(&mut self, r: &mut Router, now: u64, rng: &mut TestRng) -> (Vec<[u8; 8]>, usize, Vec<[u8; 16]>) {
        let (mut asked, mut pushed, mut given) = (Vec::new(), 0, Vec::new());
        for o in r.step(Input::Pull { link: self.link, max_frames: 1000 }, now, rng) {
            match o {
                Output::Event(RouteEvent::Transfer { bundle_id, .. }) => given.push(bundle_id),
                Output::Frame { plaintext, .. } => {
                    let Frame::Control(body) = Frame::decode(FrameSize::S, &plaintext).unwrap() else { continue };
                    match self.re.push(RoutePart::decode(&body).unwrap()).unwrap() {
                        Some(RouteMsg::AckRequest(cs)) => asked.extend(cs),
                        Some(RouteMsg::AckPush(s)) => pushed += s.len(),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        (asked, pushed, given)
    }

    /// What the router asks for after an offer of `commits`.
    fn offers(&mut self, r: &mut Router, commits: &[[u8; 8]], now: u64, rng: &mut TestRng) -> Vec<[u8; 8]> {
        let b = bloom_build(&link_salt(&[self.link as u8; 32]), commits.iter().map(|c| &c[..]));
        self.say(r, RouteMsg::AckOffer(b), now, rng);
        self.hears(r, now, rng).0
    }

    /// Takes the bundles as a stranger with an empty store.
    fn takes(&mut self, r: &mut Router, now: u64, rng: &mut TestRng) -> Vec<[u8; 16]> {
        self.say(r, RouteMsg::Interest { period: now / HOUR, set: PositionSet::new(15, vec![]).unwrap() }, now, rng);
        self.say(r, RouteMsg::Summary(Bloom { n: 0, bits: vec![0; 8] }), now, rng);
        self.hears(r, now, rng).2
    }
}

/// An own bundle is not asked for while it has never left. Once a stranger has it, it is asked for
/// as at any relay.
#[test]
fn an_own_bundle_is_not_asked_for_before_it_has_left() {
    let mut rng = TestRng::seeded(2);
    let mut r = node();
    let x = bundle(9);
    let id = *x.bundle_id();
    r.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    let mut p = Peer::new(&mut r, 5, T0, &mut rng);
    for ms in [1, 60_000, 120_000] {
        assert_eq!(p.offers(&mut r, &[commit(9)], T0 + ms, &mut rng), Vec::<[u8; 8]>::new(), "{ms} ms");
    }
    let mut q = Peer::new(&mut r, 6, T0 + 130_000, &mut rng);
    assert_eq!(q.takes(&mut r, T0 + 131_000, &mut rng), vec![id]);
    assert_eq!(p.offers(&mut r, &[commit(9)], T0 + 132_000, &mut rng), vec![commit(9)]);
}

/// After a restart the same: only one that a stranger had before is asked for at once.
#[test]
fn after_a_restart_only_what_a_stranger_had_is_asked_for() {
    let mut rng = TestRng::seeded(3);
    let mut r = node();
    let kept = OwnKept { given_ms: T0 - HOUR, copies: 4, handed_on: false, place: OwnPlace::Held };
    r.step(Input::OwnAgain { bundle: bundle(1), ack_secret: None, kept: None }, T0, &mut rng);
    r.step(Input::OwnAgain { bundle: bundle(2), ack_secret: None, kept: Some(kept) }, T0, &mut rng);
    let mut p = Peer::new(&mut r, 5, T0, &mut rng);
    assert_eq!(p.offers(&mut r, &[commit(1), commit(2)], T0 + 1, &mut rng), vec![commit(2)]);
}

/// A relayed bundle is not asked for in its mix delay, and is after it.
#[test]
fn a_relayed_bundle_is_not_asked_for_in_its_mix_delay() {
    let mut rng = TestRng::seeded(4);
    let mut waited = 0;
    for _ in 0..20 {
        let mut r = node();
        let mut from = Peer::new(&mut r, 6, T0, &mut rng);
        from.hears(&mut r, T0, &mut rng);
        let mut p = Peer::new(&mut r, 5, T0, &mut rng);
        let plaintext = Frame::Bundles(Box::new(bundle(9)), None).encode(FrameSize::S).unwrap();
        r.step(Input::Frame { link: 6, plaintext }, T0, &mut rng);
        let mut first = None;
        for ms in (0..=5_100).step_by(100) {
            let asked = p.offers(&mut r, &[commit(9)], T0 + ms, &mut rng);
            if asked == vec![commit(9)] {
                first = Some(ms);
                break;
            }
            assert_eq!(asked, Vec::<[u8; 8]>::new());
        }
        waited += u32::from(first.expect("asked for once the delay is over") > 0);
    }
    assert!(waited >= 15, "{waited} of 20 waited");
}

/// An offer with more bits set than an honest one counts as empty: nothing is asked for. An honest
/// one that lists the same bundles is answered.
#[test]
fn an_offer_that_claims_every_ack_is_answered_as_an_empty_one() {
    let mut rng = TestRng::seeded(5);
    for n in [1, 6, 7, 20, 100, 400] {
        let mut r = node();
        let kept = OwnKept { given_ms: T0 - HOUR, copies: 4, handed_on: false, place: OwnPlace::Held };
        for s in 1..=40 {
            r.step(Input::OwnAgain { bundle: bundle(s), ack_secret: None, kept: Some(kept) }, T0, &mut rng);
        }
        let mut p = Peer::new(&mut r, 5, T0, &mut rng);
        p.say(&mut r, RouteMsg::AckOffer(Bloom { n, bits: vec![0xFF; Bloom::bits_for(usize::from(n)) / 8] }), T0, &mut rng);
        assert_eq!(p.hears(&mut r, T0, &mut rng).0, Vec::<[u8; 8]>::new(), "{n} items, all bits set");
        let all: Vec<[u8; 8]> = (1..=40).map(commit).collect();
        assert_eq!(p.offers(&mut r, &all, T0, &mut rng).len(), 40, "an honest offer on the same link");
    }
}

/// `n` bundles of others, past their mix delay, with their commits.
fn holds(r: &mut Router, n: u32, own: bool, rng: &mut TestRng) -> Vec<[u8; 8]> {
    let kept = OwnKept { given_ms: T0 - HOUR, copies: 4, handed_on: false, place: OwnPlace::Held };
    (0..n)
        .map(|k| {
            let mut c = [0xC0; 8];
            c[..4].copy_from_slice(&k.to_be_bytes());
            let tags = [[0x77; 8], [1; 8], [2; 8], [3; 8], c];
            let fields = BundleFields { priority: 2, hops_left: 32, copies: 8, expiry: (T0 / 60_000) as u32 + 72 * 60, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new([k as u8; 408])) };
            let mut b = Bundle::new(BundleKind::Msg, fields).unwrap();
            b.set_postage_nonce(postage_mint(b.bundle_id(), 4).unwrap());
            if own {
                r.step(Input::OwnAgain { bundle: b, ack_secret: None, kept: Some(kept) }, T0 - 60_000, rng);
            } else {
                r.step(Input::OracleBundle { bundle: b }, T0 - 60_000, rng);
            }
            c
        })
        .collect()
}

/// How many different commits a stranger has heard after 1 h and after 2 h, with an offer a second.
/// `guess`: it lists the commits themselves, as if it knew them, else as many random items as an
/// honest offer can have. `relink`: it comes back as somebody new each minute.
fn learned(own: bool, guess: bool, relink: bool, bound: bool) -> [usize; 2] {
    let mut rng = TestRng::seeded(7);
    let mut r = node();
    let held = holds(&mut r, 1_000, own, &mut rng);
    let mut heard = std::collections::BTreeSet::new();
    let mut p = Peer::new(&mut r, 5, T0, &mut rng);
    if bound {
        r.step(Input::SetBoundLinks(vec![5]), T0, &mut rng);
    }
    let mut after = [0; 2];
    for s in 0..7_200u64 {
        let now = T0 + s * 1_000;
        if relink && s > 0 && s.is_multiple_of(60) {
            r.step(Input::LinkDown { link: p.link }, now, &mut rng);
            p = Peer::new(&mut r, 5 + s, now, &mut rng);
        }
        let offer: Vec<[u8; 8]> = if guess { held[(s as usize * 400) % 1_000..].iter().chain(&held).take(400).copied().collect() } else { (0..400).map(|_| rng.next_u64().to_be_bytes()).collect() };
        heard.extend(p.offers(&mut r, &offer, now, &mut rng));
        after[(s / 3_600) as usize] = heard.len();
    }
    after
}

/// A stranger that offers all the time hears a limited number of the commits held here, also when it
/// comes back as somebody new, and of an author's bundles as many as of a relay's.
#[test]
fn a_stranger_hears_a_limited_number_of_commits() {
    for own in [false, true] {
        for (guess, relink, bound, most) in [(false, false, false, [128, 192]), (true, false, false, [128, 192]), (false, true, false, [256, 384]), (true, true, false, [256, 384]), (true, false, true, [128, 192])] {
            let n = learned(own, guess, relink, bound);
            println!("own {own}, lists them {guess}, a new link each minute {relink}, bound {bound}: {} of 1000 after an hour, {} after two", n[0], n[1]);
            assert!(n[0] <= most[0] && n[1] <= most[1], "{n:?}");
            assert!(n[1] >= n[0] + 40, "and more with the time: {n:?}");
        }
    }
}

/// Strangers that have used up what they get leave a contact's link what it has.
#[test]
fn a_contact_is_asked_when_strangers_have_used_up_theirs() {
    let mut rng = TestRng::seeded(10);
    let mut r = node();
    let held = holds(&mut r, 1_000, false, &mut rng);
    let mut asked = |link: LinkId, bound: bool| {
        let mut p = Peer::new(&mut r, link, T0, &mut rng);
        r.step(Input::SetBoundLinks(if bound { vec![link] } else { vec![] }), T0, &mut rng);
        p.offers(&mut r, &held[..400], T0, &mut rng).len()
    };
    assert_eq!([asked(1, false), asked(2, false), asked(3, false), asked(4, true)], [64, 64, 0, 64]);
}

/// Which ones are named first is drawn, so the list is no mark of the device.
#[test]
fn the_commits_named_first_are_drawn() {
    let first = |seed: u64| {
        let mut rng = TestRng::seeded(seed);
        let mut r = node();
        let held = holds(&mut r, 1_000, false, &mut TestRng::seeded(1));
        Peer::new(&mut r, 5, T0, &mut rng).offers(&mut r, &held[..400], T0, &mut rng)
    };
    let (a, b) = (first(8), first(9));
    let same = a.iter().filter(|c| b.contains(c)).count();
    assert_eq!((a.len(), b.len()), (64, 64));
    assert!(same < 32, "{same} of 64 the same");
}

/// An honest filter is never taken for a full one, whatever its size; one with a bit more than any
/// honest one can have is.
#[test]
fn an_honest_filter_is_never_too_full() {
    let mut rng = TestRng::seeded(6);
    let mut fullest = 0.0f64;
    for n in 0..=400usize {
        for _ in 0..if n < 30 { 1_000 } else { 60 } {
            let mut key = [0; 32];
            rng.fill_bytes(&mut key);
            let items: Vec<[u8; 8]> = (0..n).map(|_| rng.next_u64().to_be_bytes()).collect();
            let b = bloom_build(&link_salt(&key), items.iter().map(|c| &c[..]));
            assert!(bloom_honest(&b), "{n} items");
            let set: u32 = b.bits.iter().map(|x| x.count_ones()).sum();
            let m = b.bits.len() as f64 * 8.0;
            fullest = fullest.max((f64::from(set) - m * (1.0 - (-7.0 * n as f64 / m).exp())) / (0.0775 * m).sqrt());
        }
    }
    println!("the fullest was {fullest:.1} standard deviations above the average");
    for (n, most) in [(0, 0), (1, 7), (6, 42), (100, 557), (400, 2_122)] {
        let with = |k: usize| {
            let mut bits = vec![0u8; Bloom::bits_for(usize::from(n)) / 8];
            (0..k).for_each(|p| bits[p / 8] |= 0x80 >> (p % 8));
            Bloom { n, bits }
        };
        assert!(bloom_honest(&with(most)), "{n} items, {most} bits");
        assert!(!bloom_honest(&with(most + 1)), "{n} items, {} bits", most + 1);
    }
}
