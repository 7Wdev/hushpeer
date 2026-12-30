//! An open fault (`docs/reports/spec-audit.md`, 5): what the hop count says to a neighbour about who wrote a bundle.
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

#[test]
#[ignore = "an open fault: docs/reports/spec-audit.md, 5"]
fn the_hop_count_does_not_name_the_author() {
    // as `hp-node`'s outbound.rs makes every own bundle
    let mut b = Bundle::new(BundleKind::Msg, BundleFields { priority: 2, hops_left: hp_wire::consts::BUNDLE_HOPS_INITIAL, copies: 8, expiry: (T0 / 60_000) as u32 + 4320, postage_nonce: [0; 8], tags: [[1; 8], [2; 8], [3; 8], [4; 8], [5; 8]], payload: Payload::Sealed(Box::new([1; 408])) }).unwrap();
    b.set_postage_nonce(postage_mint(b.bundle_id(), 4).unwrap());
    let mut r: Vec<Router> = (1..=3).map(node).collect();
    let mut rng = TestRng::seeded(9);
    r[0].step(Input::Own { bundle: b.clone(), ack_secret: Some([9; 16]) }, T0, &mut rng);
    // 0 (the author) - 1 (a relay) - 2 (the neighbour who looks)
    let links: [(LinkId, usize, usize); 2] = [(1, 0, 1), (2, 1, 2)];
    for (l, a, z) in links {
        for i in [a, z] {
            r[i].step(Input::LinkUp { link: l, frame: FrameSize::M, link_secret: [l as u8; 32], uplink: false, metered: false }, T0, &mut rng);
        }
    }
    let mut now = T0;
    let mut said = Vec::new();
    for _ in 0..120 {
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
                            Output::Event(RouteEvent::Transfer { bundle_id, hops_left, .. }) if bundle_id == *b.bundle_id() => said.push((from, hops_left)),
                            _ => {}
                        }
                    }
                }
            }
        }
    }
    let of = |i: usize| said.iter().find(|x| x.0 == i).map(|x| x.1);
    assert!(of(0).is_some() && of(1).is_some(), "control: both handed it on");
    assert_eq!(of(0), of(1), "the author's hand-over differs from a relay's");
}
