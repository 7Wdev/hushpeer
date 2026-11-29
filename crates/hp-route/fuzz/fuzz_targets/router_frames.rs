#![no_main]
//! Arbitrary link frames into a router that holds a populated store and a standing link
//! (docs/spec/M2-route-sim.md §14). Input: a sequence of 496-byte S-frame plaintexts. No input
//! may panic, the store must stay within its quotas, and the link may only be dropped, never
//! corrupt the router (a fresh contact afterwards still works).

use hp_crypto::test_rng::TestRng;
use hp_crypto::{postage_mint, SecretBytes};
use hp_route::{Input, RouteParams, Router, TagSource};
use hp_wire::{Bundle, BundleFields, BundleKind, FrameSize, Payload};

const T0: u64 = 1_764_000_000_000;

fn router() -> Router {
    let p = RouteParams::production().with_min_postage(4, 4).with_quotas(1 << 20, 64 * 544, 1 << 20, 1 << 20);
    let mut r = Router::new(p, T0);
    let mut rng = TestRng::seeded(1);
    r.step(Input::SetSources { own: TagSource { tag_key: SecretBytes::from_array([1; 32]), device_id: [1; 16] }, duties: vec![] }, T0, &mut rng);
    for i in 0..40u8 {
        let mut b = Bundle::new(BundleKind::Msg, BundleFields { priority: i % 8, hops_left: 32, copies: 8, expiry: (T0 / 60_000) as u32 + 4320, postage_nonce: [0; 8], tags: [[i; 8]; 5], payload: Payload::Sealed(Box::new([i; 408])) }).unwrap();
        b.set_postage_nonce(postage_mint(b.bundle_id(), 4).unwrap());
        r.step(Input::OracleBundle { bundle: b }, T0, &mut rng);
    }
    r
}

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let mut r = router();
    let mut rng = TestRng::seeded(2);
    r.step(Input::LinkUp { link: 1, frame: FrameSize::S, link_secret: [3; 32], uplink: false, metered: false }, T0, &mut rng);
    let mut now = T0;
    for chunk in data.chunks(FrameSize::S.plain_len()) {
        let mut pt = vec![0u8; FrameSize::S.plain_len()];
        pt[..chunk.len()].copy_from_slice(chunk);
        now += 100;
        let _ = r.step(Input::Frame { link: 1, plaintext: pt }, now, &mut rng);
        let _ = r.step(Input::Pull { link: 1, max_frames: 64 }, now, &mut rng);
        let _ = r.step(Input::Tick, now, &mut rng);
        assert!(r.stores().within(&r.quotas()));
    }
    r.step(Input::LinkDown { link: 1 }, now, &mut rng);
    r.step(Input::LinkUp { link: 2, frame: FrameSize::S, link_secret: [4; 32], uplink: false, metered: false }, now, &mut rng);
    let out = r.step(Input::Pull { link: 2, max_frames: 8 }, now, &mut rng);
    assert!(!out.is_empty(), "a new contact still starts with Hello");
});
