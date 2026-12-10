//! 4d (the friend's traces, 2026-12-09; spec §15.33): in a first contact the joiner refused 12–13
//! bundles as duplicates, which the inviter had sent it twice on the same link. The inviter sent
//! its own bundles and marked them "sent since summary"; the joiner's next summary, built before
//! they reached it, arrived and cleared those marks, so they were offered again. A bundle sent on
//! the link within `m4_summary_race_ms` of a summary that does not list it keeps its mark.

use hp_crypto::test_rng::TestRng;
use hp_crypto::{postage_mint, SecretBytes};
use hp_route::{Input, Output, RouteEvent, RouteParams, Router, TagSource};
use hp_wire::{Bundle, BundleFields, BundleKind, FrameSize, Payload};

const T0: u64 = 1_764_000_000_000;

fn node(i: u8, extra: Vec<[u8; 8]>) -> Router {
    let mut r = Router::new(RouteParams::production().with_min_postage(4, 4), T0);
    let mut rng = TestRng::seeded(u64::from(i));
    r.step(Input::SetSources { own: TagSource { tag_key: SecretBytes::from_array([i; 32]), device_id: [i; 16] }, duties: vec![] }, T0, &mut rng);
    r.step(Input::SetExtraTags(extra), T0, &mut rng);
    r
}

fn bundle(t: [u8; 8], seed: u8, now: u64) -> Bundle {
    let mut b = Bundle::new(
        BundleKind::Msg,
        BundleFields { priority: 2, hops_left: 32, copies: 1, expiry: (now / 60_000) as u32 + 72 * 60, postage_nonce: [0; 8], tags: [t, [seed; 8], [seed; 8], [seed; 8], [seed; 8]], payload: Payload::Sealed(Box::new([seed; 408])) },
    )
    .expect("bundle");
    b.set_postage_nonce(postage_mint(b.bundle_id(), 4).expect("mint"));
    b
}

/// Everything `r` sends on link 1 now: the frames, and the bundles it hands over.
fn pull(r: &mut Router, now: u64, rng: &mut TestRng) -> (Vec<Vec<u8>>, Vec<[u8; 16]>) {
    let (mut frames, mut sent) = (Vec::new(), Vec::new());
    for o in r.step(Input::Pull { link: 1, max_frames: 100 }, now, rng) {
        match o {
            Output::Frame { plaintext, .. } => frames.push(plaintext.to_vec()),
            Output::Event(RouteEvent::Transfer { bundle_id, .. }) => sent.push(bundle_id),
            _ => {}
        }
    }
    (frames, sent)
}

fn deliver(r: &mut Router, frames: Vec<Vec<u8>>, now: u64, rng: &mut TestRng) {
    for f in frames {
        for o in r.step(Input::Frame { link: 1, plaintext: f }, now, rng) {
            if let Output::ToSession { bundle_id, .. } = o {
                r.step(Input::DecryptFailed { bundle_id }, now, rng);
            }
        }
    }
}

#[test]
fn a_bundle_in_flight_when_the_peers_summary_was_built_is_not_sent_twice() {
    let mut rng = TestRng::seeded(7);
    let t = [0x5a; 8];
    // B listens on `t` (a joiner on its inviter's invite tag); A does not
    let (mut a, mut b) = (node(1, vec![]), node(2, vec![t]));
    for r in [&mut a, &mut b] {
        r.step(Input::LinkUp { link: 1, frame: FrameSize::M, link_secret: [1; 32], uplink: false, metered: false }, T0, &mut rng);
    }
    // the link settles: hello, interest, summary both ways
    let mut now = T0;
    for _ in 0..20 {
        let (fa, _) = pull(&mut a, now, &mut rng);
        let (fb, _) = pull(&mut b, now, &mut rng);
        if fa.is_empty() && fb.is_empty() {
            break;
        }
        deliver(&mut b, fa, now, &mut rng);
        deliver(&mut a, fb, now, &mut rng);
        now += 10;
    }
    // A's interest changes (it accepted a contact), and B gets it: B answers with a summary
    now += 1_000;
    a.step(Input::SetExtraTags(vec![[0x77; 8]]), now, &mut rng);
    let (fi, _) = pull(&mut a, now, &mut rng);
    assert!(!fi.is_empty(), "A's new interest");
    // meanwhile A sends its own bundle X, which B listens for; X is still in flight
    let x = bundle(t, 9, now);
    let id = *x.bundle_id();
    a.step(Input::Own { bundle: x, ack_secret: None }, now + 50, &mut rng);
    let (fx, sent) = pull(&mut a, now + 100, &mut rng);
    assert!(sent.contains(&id), "A sent X");
    // B's summary, built on A's interest before X arrived, reaches A
    deliver(&mut b, fi, now + 200, &mut rng);
    let (fs, _) = pull(&mut b, now + 200, &mut rng);
    assert!(!fs.is_empty(), "B's summary");
    deliver(&mut a, fs, now + 400, &mut rng);
    // X arrives at B
    deliver(&mut b, fx, now + 500, &mut rng);
    // A must not send X again: B has it, and the summary that did not list it was older than X
    let (_, again) = pull(&mut a, now + 600, &mut rng);
    assert!(!again.contains(&id), "A sent X twice on the same link");
}
