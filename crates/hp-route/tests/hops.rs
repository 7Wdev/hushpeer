//! HLD §9.1, M2 §7.2: what the hop count says to a neighbour about who wrote a bundle.
use std::collections::BTreeMap;

use hp_crypto::test_rng::TestRng;
use hp_crypto::{postage_mint, SecretBytes};
use hp_route::{Input, LinkId, Output, RouteEvent, RouteParams, Router, TagSource};
use hp_wire::{Bundle, BundleFields, BundleKind, FrameSize, Payload};

const T0: u64 = 1_764_000_000_000;

fn node(i: u8) -> Router {
    let mut r = Router::new(RouteParams::production().with_min_postage(4, 4), T0);
    r.step(Input::SetSources { own: TagSource { tag_key: SecretBytes::from_array([i; 32]), device_id: [i; 16] }, duties: vec![] }, T0, &mut TestRng::seeded(u64::from(i)));
    r
}

/// `n` bundles of one author go over a relay to a neighbour, all starting with `hops`: the count that each
/// of the two sent, by its value.
fn sent(n: u16, hops: u8) -> [BTreeMap<u8, usize>; 2] {
    let mut r: Vec<Router> = (1..=3).map(node).collect();
    let mut rng = TestRng::seeded(9);
    for i in 0..n {
        // as `hp-node`'s outbound.rs makes every own bundle, but for the count
        let t = |k: u8| {
            let [a, b] = i.to_be_bytes();
            [k, a, b, 1, 1, 1, 1, 1]
        };
        let mut b = Bundle::new(BundleKind::Msg, BundleFields { priority: 2, hops_left: hops, copies: 8, expiry: (T0 / 60_000) as u32 + 4320, postage_nonce: [0; 8], tags: [t(1), t(2), t(3), t(4), t(5)], payload: Payload::Sealed(Box::new([1; 408])) }).unwrap();
        b.set_postage_nonce(postage_mint(b.bundle_id(), 4).unwrap());
        r[0].step(Input::Own { bundle: b, ack_secret: Some([9; 16]) }, T0, &mut rng);
    }
    // 0 (the author) - 1 (a relay) - 2 (the neighbour who looks)
    let links: [(LinkId, usize, usize); 2] = [(1, 0, 1), (2, 1, 2)];
    for (l, a, z) in links {
        for i in [a, z] {
            r[i].step(Input::LinkUp { link: l, frame: FrameSize::M, link_secret: [l as u8; 32], uplink: false, metered: false }, T0, &mut rng);
        }
    }
    let mut now = T0;
    let mut said = [BTreeMap::new(), BTreeMap::new()];
    for _ in 0..200 {
        now += 1_000;
        for x in &mut r {
            x.step(Input::Tick, now, &mut rng);
        }
        for _ in 0..4 {
            for (l, a, z) in links {
                for (from, to) in [(a, z), (z, a)] {
                    for o in r[from].step(Input::Pull { link: l, max_frames: 100 }, now, &mut rng) {
                        match o {
                            Output::Frame { plaintext, .. } => {
                                r[to].step(Input::Frame { link: l, plaintext }, now, &mut rng);
                            }
                            Output::Event(RouteEvent::Transfer { hops_left, .. }) if from < to => *said[from].entry(hops_left).or_default() += 1,
                            _ => {}
                        }
                    }
                }
            }
        }
    }
    said
}

/// The author's hand-over shows the start value, and so do most of a relay's: before, the author alone
/// sent 31. A relay takes the first one off by lot, in 1 of 16 cases.
#[test]
fn the_hop_count_does_not_name_the_author() {
    let start = hp_wire::consts::BUNDLE_HOPS_INITIAL;
    let [author, relay] = sent(320, start);
    eprintln!("the author sent {author:?}, the relay {relay:?}");
    assert_eq!(author.keys().copied().collect::<Vec<_>>(), [start], "the author never counts");
    let (n, down) = (relay.values().sum::<usize>(), relay.get(&(start - 1)).copied().unwrap_or(0));
    assert!(n >= 300 && author[&start] >= n, "control: both handed them on");
    assert_eq!(relay.get(&start).copied().unwrap_or(0) + down, n, "one off at most");
    // 20 of 320 on average, with a standard deviation of 4.3
    assert!((5..=40).contains(&down), "{down} of {n}");
}

/// Below the start everybody counts, the author too: every bundle comes to an end.
#[test]
fn below_its_start_the_hop_count_goes_down_at_every_hand_over() {
    let start = hp_wire::consts::BUNDLE_HOPS_INITIAL;
    let [author, relay] = sent(40, start - 1);
    assert_eq!(author.keys().copied().collect::<Vec<_>>(), [start - 2]);
    assert_eq!(relay.keys().copied().collect::<Vec<_>>(), [start - 3]);
}
