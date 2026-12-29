//! M5a (stand-in, issue #1): a neighbour whose summary claims what it does not have must not learn
//! from the answer which bundles this device wrote (HLD §9, origin ambiguity).

use std::collections::BTreeMap;

use hp_crypto::test_rng::TestRng;
use hp_crypto::{postage_mint, SecretBytes};
use hp_route::filter::{bloom_build, bloom_filled, bloom_honest, bloom_test, link_salt, positions, BitFilter};
use hp_route::{Case, Input, LinkId, Output, RouteEvent, RouteParams, Router, TagSource};
use hp_wire::consts::{ACK_OFFER_MAX, SUMMARY_MAX};
use hp_wire::route::{split, Bloom, Hello, Reassembly, RouteMsg, RoutePart};
use hp_wire::{Bundle, BundleFields, BundleKind, Frame, FrameSize, Payload};
use rand_core::Rng;

const T0: u64 = 1_764_000_000_000;
const SPY: LinkId = 9;
const SECRET: [u8; 32] = [9; 32];
/// How many bundles router 0 gets while the link stands; number 0 was there before.
const N: u16 = 200;

fn node(i: u8) -> Router {
    let mut r = Router::new(RouteParams::production().with_min_postage(4, 4), T0);
    let own = TagSource { tag_key: SecretBytes::from_array([i; 32]), device_id: [i; 16] };
    r.step(Input::SetSources { own, duties: vec![] }, T0, &mut TestRng::seeded(u64::from(i)));
    r
}

/// The recipient's tag, on every bundle here.
const TO: [u8; 8] = [0xD0; 8];

/// Bundle number `n`, for device `TO`, which is not here.
fn bundle(n: u16) -> Bundle {
    let [x, y] = n.to_be_bytes();
    let t = |k: u8| [k, x, y, k, k, k, k, k];
    let mut payload = Box::new([0u8; 408]);
    payload[..2].copy_from_slice(&[x, y]);
    let mut b = Bundle::new(
        BundleKind::Msg,
        BundleFields { priority: 2, hops_left: 31, copies: 8, expiry: (T0 / 60_000) as u32 + 72 * 60, postage_nonce: [0; 8], tags: [TO, t(1), t(2), t(3), t(4)], payload: Payload::Sealed(payload) },
    )
    .unwrap();
    b.set_postage_nonce(postage_mint(b.bundle_id(), 4).unwrap());
    b
}

/// What a neighbour says it holds.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Claim {
    Nothing,
    /// Everything, in the smallest filter there is.
    All,
    /// The bundles with an even number, which it has seen elsewhere.
    Even,
}

fn say(r: &mut Router, seq: &mut u16, m: &RouteMsg, now: u64, rng: &mut TestRng) {
    for p in split(m, *seq, FrameSize::M.cap()).unwrap() {
        let plaintext = Frame::Control(p.encode().unwrap()).encode(FrameSize::M).unwrap();
        r.step(Input::Frame { link: SPY, plaintext }, now, rng);
    }
    *seq = seq.wrapping_add(1);
}

/// What router 0 gives, over 10 min, to a neighbour that says `claim` every `every` seconds: how
/// long after the last claim (ms), the bundle's number, and by which case. With `asks`, the
/// neighbour's interest filter covers the recipient's tag.
fn told(seed: u64, author: bool, claim: Claim, every: u64, asks: bool) -> Vec<(u64, u16, Case)> {
    let mut r = node(1);
    let (mut rng, mut seq) = (TestRng::seeded(seed), 0u16);
    let ids: BTreeMap<[u8; 16], u16> = (0..=N).map(|n| (*bundle(n).bundle_id(), n)).collect();
    let give = |r: &mut Router, n: u16, now: u64, rng: &mut TestRng| {
        let bundle = bundle(n);
        r.step(if author { Input::Own { bundle, ack_secret: None } } else { Input::OracleBundle { bundle } }, now, rng);
    };
    // the bundles come at random times, the same for an author and a relay
    let mut at: Vec<u64> = (0..N).map(|_| TestRng::next_u64(&mut rng) % 590_000).collect();
    at.sort_unstable();
    give(&mut r, 0, T0, &mut rng);
    let up = T0 + 10_000;
    r.step(Input::Tick, up, &mut rng);
    r.step(Input::LinkUp { link: SPY, frame: FrameSize::M, link_secret: SECRET, uplink: false, metered: false }, up, &mut rng);
    say(&mut r, &mut seq, &RouteMsg::Hello(Hello { period: up / 3_600_000, frame_m: true, uplink: false, metered: false, battery: 3, store_free_kib: 1 }), up, &mut rng);
    let (mut seen, mut next, mut last) = (Vec::new(), 0usize, 0);
    for ms in (0..600_000u64).step_by(50) {
        let now = up + ms;
        if ms % (every * 1_000) == 0 {
            if asks && ms == 0 {
                let mut f = BitFilter::new(15);
                positions(&TO, now / 3_600_000).iter().for_each(|p| f.set(*p));
                say(&mut r, &mut seq, &RouteMsg::Interest { period: now / 3_600_000, set: f.to_set() }, now, &mut rng);
            }
            let even: Vec<[u8; 16]> = ids.iter().filter(|(_, n)| *n % 2 == 0).map(|(id, _)| *id).collect();
            let b = match claim {
                Claim::Nothing => Bloom { n: 0, bits: vec![0; Bloom::bits_for(0) / 8] },
                Claim::All => Bloom { n: 1, bits: vec![0xFF; Bloom::bits_for(1) / 8] },
                Claim::Even => bloom_build(&link_salt(&SECRET), even.iter().map(|i| &i[..])),
            };
            say(&mut r, &mut seq, &RouteMsg::Summary(b), now, &mut rng);
            last = ms;
        }
        while at.get(next).is_some_and(|t| *t <= ms) {
            next += 1;
            give(&mut r, next as u16, now, &mut rng);
        }
        r.step(Input::Tick, now, &mut rng);
        for o in r.step(Input::Pull { link: SPY, max_frames: 1_000 }, now, &mut rng) {
            if let Output::Event(RouteEvent::Transfer { bundle_id, case, .. }) = o {
                seen.push((ms - last, ids[&bundle_id], case));
            }
        }
    }
    seen
}

/// A neighbour that claims to hold everything cannot tell an author from a relay. Before, it got
/// every bundle this device wrote and none that it carried: an own bundle that was not sent yet, or
/// that came after the claim, went out whatever the neighbour said.
///
/// Now either goes only if it became sendable more than `MIX_DELAY_MAX` (2 s) after the last claim,
/// which it can't be in then. (A relayed one becomes sendable when its mix delay ends, so
/// author and relay do not give the same bundles; they give as many, and at the same times.)
#[test]
fn a_neighbour_that_claims_everything_cannot_tell_an_author_from_a_relay() {
    const SEEDS: u64 = 20;
    for every in [1, 2, 3, 5, 30] {
        // what is given, and how long after the last claim, over all seeds
        let sums = [true, false].map(|author| {
            let (mut given, mut after) = (0.0, 0.0);
            for seed in 0..SEEDS {
                let v = told(seed, author, Claim::All, every, false);
                assert!(v.iter().all(|x| x.0 > 2_000 && x.2 == Case::R), "a claim every {every} s, author {author}: {v:?}");
                assert!(v.iter().all(|x| x.1 != 0), "what was there before the link is claimed for as long as the link stands");
                given += v.len() as f64;
                after += v.iter().map(|x| x.0 as f64).sum::<f64>();
            }
            (given / (SEEDS as f64 * f64::from(N)), after / given)
        });
        let [(own, own_ms), (relayed, relayed_ms)] = sums;
        if every <= 2 {
            assert_eq!((own, relayed), (0.0, 0.0), "a claim every {every} s");
            continue;
        }
        eprintln!("a claim every {every} s: {:.1} % of the own ones given, {:.1} % of the relayed, {own_ms:.0} and {relayed_ms:.0} ms after it", own * 100.0, relayed * 100.0);
        // four standard deviations of the difference of two such shares, and of two such means (the
        // moments lie evenly between 2 s and the next claim)
        let n = SEEDS as f64 * f64::from(N);
        let share = 4.0 * (2.0 * own * (1.0 - own) / n).sqrt();
        assert!((own - relayed).abs() < share, "a claim every {every} s: {own} and {relayed}");
        let mean = 4.0 * (every - 2) as f64 * 1_000.0 / 12f64.sqrt() * (2.0 / (n * own)).sqrt();
        assert!((own_ms - relayed_ms).abs() < mean, "a claim every {every} s: {own_ms} and {relayed_ms}");
    }
}

/// A neighbour that says what is so, or claims some bundles it knows of: it gets the rest, all of
/// them, whoever wrote them.
#[test]
fn a_neighbour_gets_what_it_does_not_claim() {
    for author in [true, false] {
        let got = |claim| {
            let mut v: Vec<u16> = told(5, author, claim, 30, false).into_iter().map(|x| x.1).collect();
            v.sort_unstable();
            v.dedup();
            v
        };
        assert_eq!(got(Claim::Nothing), (0..=N).collect::<Vec<_>>(), "author {author}");
        let some = got(Claim::Even);
        assert!((0..=N).filter(|n| n % 2 == 1).all(|n| some.contains(&n)), "author {author}: {some:?}");
        // it claimed them before they came here: a claim says nothing about what comes 2 s later
        assert!(!some.contains(&0), "author {author}");
    }
}

/// The recipient of the bundles does not wait for a summary that seems to list them, nor does
/// anybody who claims its tag: each goes to it once at least, own or relayed, and as fast.
#[test]
fn a_false_claim_does_not_hold_up_the_recipient() {
    for every in [1, 5, 30] {
        for author in [true, false] {
            let mut v: Vec<u16> = told(5, author, Claim::All, every, true).into_iter().map(|x| x.1).collect();
            v.sort_unstable();
            assert_eq!(v, (0..=N).collect::<Vec<_>>(), "author {author}, a claim every {every} s");
        }
    }
}

// ------------------------------------------------------------------------ filters that fill a frame

fn items(n: usize) -> Vec<[u8; 16]> {
    let mut rng = TestRng::seeded(77);
    (0..n)
        .map(|_| {
            let mut i = [0u8; 16];
            i[..8].copy_from_slice(&rng.next_u64().to_be_bytes());
            i[8..].copy_from_slice(&rng.next_u64().to_be_bytes());
            i
        })
        .collect()
}

fn filled(v: &[[u8; 16]], frame: FrameSize, max: usize, less: usize) -> Bloom {
    bloom_filled(&link_salt(&SECRET), v.iter().map(|i| &i[..]), frame, max, less, &[3; 16])
}

fn ones(b: &Bloom) -> u32 {
    b.bits.iter().map(|x| x.count_ones()).sum()
}

/// The filters of `Summary` and `AckOffer` take no more frames than before, and go on the wire at
/// every number of items.
#[test]
fn a_filled_filter_costs_no_frame_and_lists_every_item() {
    let v = items(SUMMARY_MAX as usize);
    let salt = link_salt(&SECRET);
    for frame in [FrameSize::S, FrameSize::M] {
        for (max, offer) in [(SUMMARY_MAX as usize, false), (ACK_OFFER_MAX as usize, true)] {
            for n in (0..=max).step_by(7).chain([1, 2, 377, 378, 380, 381, 382, 787, 788, 790, 791, 792, max - 3, max]).filter(|n| *n <= max) {
                for less in 0..if offer { 1 } else { 4 } {
                    let v = &v[..n.min(max - less)];
                    let b = filled(v, frame, max, less);
                    let m = |b: Bloom| if offer { RouteMsg::AckOffer(b) } else { RouteMsg::Summary(b) };
                    // the most items a filter could have needed before: the padding of `d288c43`
                    let before = split(&m(bloom_build(&salt, items(v.len() + less).iter().map(|i| &i[..]))), 0, frame.cap()).unwrap().len();
                    assert!(v.iter().all(|i| bloom_test(&salt, &b, i)), "{n}");
                    let parts = split(&m(b.clone()), 0, frame.cap()).unwrap();
                    assert!(parts.len() <= before, "{n} items: {} frames, {before} before", parts.len());
                    let mut re = Reassembly::default();
                    let back = parts.into_iter().find_map(|p| re.push(RoutePart::decode(&p.encode().unwrap()).unwrap()).unwrap());
                    assert_eq!(back, Some(m(b)), "{n}");
                }
            }
        }
    }
}

/// A count that changes slowly tells a neighbour which device it meets again under a new link
/// identity. The filter's size says nothing below one frame, and the bits set say which quarter.
#[test]
fn a_filled_filter_does_not_tell_how_many_items_it_holds() {
    let v = items(791);
    let of = |n: usize| filled(&v[..n], FrameSize::M, SUMMARY_MAX as usize, 0);
    for (from, to) in [(0, 198), (199, 396), (397, 594), (595, 791)] {
        let few = of(from);
        let sd = 2.5 * f64::from(ones(&few)).sqrt();
        for n in from..=to {
            let b = of(n);
            assert_eq!((b.n, b.bits.len()), (few.n, few.bits.len()));
            assert!(f64::from(ones(&b).abs_diff(ones(&few))) < sd, "{n} items: {} bits, {from}: {}", ones(&b), ones(&few));
        }
    }
    let offers: Vec<u16> = (0..=400).map(|n| filled(&v[..n], FrameSize::M, ACK_OFFER_MAX as usize, 0).n).collect();
    assert!(offers.iter().all(|n| *n == 400));
    // the padding is this router's secret: with other bytes it is somewhere else
    let other = bloom_filled(&link_salt(&SECRET), v[..5].iter().map(|i| &i[..]), FrameSize::M, SUMMARY_MAX as usize, 0, &[4; 16]);
    let same = other.bits.iter().zip(&of(5).bits).map(|(a, b)| (a & b).count_ones()).sum::<u32>();
    assert!(same < ones(&other) / 3, "{same} bits in common, of {}", ones(&other));
}

/// What seems to be listed and is not: one in 120 before, now about one in 50 000 for up to 198
/// items and one in 4 000 for up to 396; and it doesn't last from one summary to the next.
#[test]
fn hardly_anything_seems_to_be_listed_and_is_not() {
    let all = items(400_000);
    let salt = link_salt(&SECRET);
    let (listed, not) = all.split_at(396);
    let wrong = |b: &Bloom| -> Vec<&[u8; 16]> { not.iter().filter(|i| bloom_test(&salt, b, &i[..])).collect() };
    let few = wrong(&filled(&listed[..26], FrameSize::M, SUMMARY_MAX as usize, 0)).len();
    let more = filled(listed, FrameSize::M, SUMMARY_MAX as usize, 0);
    let w = wrong(&more);
    eprintln!("wrong of {}: {few} at 26 items, {} at 396", not.len(), w.len());
    assert!(few <= 20, "{few}");
    assert!((20..=160).contains(&w.len()), "{}", w.len());
    let next = filled(listed, FrameSize::M, SUMMARY_MAX as usize, 1);
    assert!(w.iter().filter(|i| bloom_test(&salt, &next, &i[..])).count() <= 2, "they last");
}

/// The router sends them: with nothing, with 150 bundles and with their acks, one size of each.
#[test]
fn summaries_and_offers_of_two_devices_have_one_size() {
    let sent = |bundles: u16, acks: u8| {
        let mut r = node(1);
        let mut rng = TestRng::seeded(6);
        for n in 0..bundles {
            r.step(Input::OracleBundle { bundle: bundle(n) }, T0, &mut rng);
        }
        for a in 0..acks {
            let id = [a; 16];
            r.step(Input::AckProduced { bundle_id: id, ack_secret: Some(id) }, T0, &mut rng);
        }
        let now = T0 + 10_000;
        r.step(Input::Tick, now, &mut rng);
        r.step(Input::LinkUp { link: SPY, frame: FrameSize::M, link_secret: SECRET, uplink: false, metered: false }, now, &mut rng);
        let mut seq = 0;
        say(&mut r, &mut seq, &RouteMsg::Interest { period: now / 3_600_000, set: BitFilter::new(15).to_set() }, now, &mut rng);
        let (mut re, mut v) = (Reassembly::default(), Vec::new());
        for o in r.step(Input::Pull { link: SPY, max_frames: 100 }, now, &mut rng) {
            if let Output::Frame { plaintext, .. } = o
                && let Ok(Frame::Control(body)) = Frame::decode(FrameSize::M, &plaintext)
                && let Ok(Some(RouteMsg::Summary(b) | RouteMsg::AckOffer(b))) = re.push(RoutePart::decode(&body).unwrap())
            {
                v.push((b.n, b.bits.len(), ones(&b) / 200));
            }
        }
        v
    };
    let none = sent(0, 0);
    assert_eq!(none.len(), 2, "an offer and a summary");
    assert_eq!(sent(150, 90), none);
}

/// M2 §4.4 counts an offer with too many bits set as empty, and its sender would hear of no
/// delivery. The padding must never bring one there: every number of commits, both frames.
#[test]
fn a_filled_offer_always_counts_as_honest() {
    let all = items(2 * ACK_OFFER_MAX as usize);
    for frame in [FrameSize::M, FrameSize::S] {
        for n in 0..=ACK_OFFER_MAX as usize {
            let v = &all[n..2 * n];
            for less in 0..4 {
                let b = filled(v, frame, ACK_OFFER_MAX as usize, less);
                assert!(bloom_honest(&b), "{n} commits, {frame:?}, {less} less: {} of {} bits set", ones(&b), b.bits.len() * 8);
            }
        }
    }
}
