//! M2 acceptance checks 2 and 3 (brief step 3; spec §12.12).

use hp_crypto::test_rng::TestRng;
use hp_crypto::{postage_mint, SecretBytes};
use hp_route::filter::{positions, BitFilter};
use hp_route::{Input, Output, RouteEvent, RouteParams, Router, TagSource};
use hp_wire::{Bundle, BundleFields, BundleKind, FrameSize, Payload};
use rand_core::Rng;

const T0: u64 = 1_764_000_000_000;
const PERIOD: u64 = T0 / 3_600_000;

fn rand_tag(r: &mut TestRng) -> [u8; 8] {
    let mut t = [0u8; 8];
    r.fill_bytes(&mut t);
    t
}

/// A device's interest filter for `tags` (2^15, ALGORITHMS §1).
fn interest(tags: &[[u8; 8]]) -> BitFilter {
    let mut f = BitFilter::new(15);
    for t in tags {
        for p in positions(t, PERIOD) {
            f.set(p);
        }
    }
    f
}

/// Check 2 (ALGORITHMS §5): probes through R1 at 8 neighbours, and the collapse under saturation.
/// Each device listens for 96 tags (the ALGORITHMS sizing: about 380 set bits).
fn star(second: usize, rng: &mut TestRng) -> (u64, u64, u64, f64) {
    // the star's 8 neighbours B_i, each with `second` neighbours M_ij of 96 tags
    let mut b_r1: Vec<BitFilter> = Vec::new();
    let mut b_nb: Vec<Vec<(Vec<[u8; 8]>, BitFilter)>> = Vec::new();
    let mut present: Vec<[u8; 8]> = Vec::new();
    for _ in 0..8 {
        let mut nbs = Vec::new();
        let mut r1 = BitFilter::new(14);
        for _ in 0..second {
            let tags: Vec<[u8; 8]> = (0..96).map(|_| rand_tag(rng)).collect();
            let i = interest(&tags);
            for p in i.iter() {
                r1.set(p);
            }
            present.extend_from_slice(&tags);
            nbs.push((tags, i));
        }
        b_r1.push(r1);
        b_nb.push(nbs);
    }
    let fill = b_r1.iter().map(|f| f.fill_pct() as f64).sum::<f64>() / 8.0;
    let (mut probes, mut dead, mut false_dead) = (0u64, 0u64, 0u64);
    for k in 0..10_000 {
        let t = if k % 2 == 0 { present[(rng.next_u32() as usize) % present.len()] } else { rand_tag(rng) };
        let pos = positions(&t, PERIOD);
        for (i, r1) in b_r1.iter().enumerate() {
            if r1.fill_pct() > 50 || !r1.contains(&pos) {
                continue;
            }
            probes += 1;
            // B passes the probe to a neighbour whose I matches; it succeeds if that neighbour
            // really listens, else it dead-ends after 2 s
            let real = b_nb[i].iter().any(|(tags, _)| tags.contains(&t));
            if !real {
                dead += 1;
                false_dead += 1;
            }
            let _ = &b_nb[i][0].1;
        }
    }
    let _ = dead;
    (probes, false_dead, 10_000, fill)
}

#[test]
fn check2_live_reachability() {
    let mut rng = TestRng::seeded(21);
    let (p, fd, n, fill) = star(8, &mut rng);
    let rate = 100.0 * fd as f64 / p.max(1) as f64;
    println!("check 2, 8 neighbours each: {n} lookups, {p} probes, {fd} false dead-ends ({rate:.2} %), R1 fill {fill:.1} %");
    assert!(rate < 5.0, "false dead-ends {rate:.2} % of probes");
    // ALGORITHMS §5 sizes 30 neighbours at about 50 % fill: the boundary, reported as measured
    let (p30, fd30, _, fill30) = star(30, &mut rng);
    println!("check 2, 30 neighbours each: R1 fill {fill30:.1} %, probes {p30}, false dead-ends {fd30} (filters above 50 % are treated as unknown)");
    // beyond it every R1 is saturated and the live horizon collapses to direct neighbours
    let (p40, _, _, fill40) = star(40, &mut rng);
    println!("check 2, 40 neighbours each: R1 fill {fill40:.1} %, probes {p40}");
    assert!(fill40 > 50.0, "R1 saturates in a crowd");
    assert_eq!(p40, 0, "the live horizon collapses to direct neighbours");
}

fn bundle(seed: u32, rng: &mut TestRng) -> Bundle {
    let tags = [rand_tag(rng), rand_tag(rng), rand_tag(rng), rand_tag(rng), rand_tag(rng)];
    let mut payload = [0u8; 408];
    payload[..4].copy_from_slice(&seed.to_be_bytes());
    let mut b = Bundle::new(BundleKind::Msg, BundleFields { priority: 2, hops_left: 32, copies: 8, expiry: (T0 / 60_000) as u32 + 4320, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new(payload)) }).unwrap();
    b.set_postage_nonce(postage_mint(b.bundle_id(), 4).unwrap());
    b
}

/// Check 3 (ALGORITHMS §4.3): with a relay store full of strangers' bundles, the node's own
/// messages leave within the first half of a 10 s Bluetooth contact (50 kB/s, 512 B frames).
#[test]
fn check3_own_traffic_leaves_in_the_first_half() {
    let mut rng = TestRng::seeded(22);
    let p = RouteParams::production().with_min_postage(4, 4).with_quotas(50 << 20, 2000 * 544, 100 << 20, 1 << 30);
    let mut a = Router::new(p.clone(), T0);
    let mut b = Router::new(p, T0);
    a.step(Input::SetSources { own: TagSource { tag_key: SecretBytes::from_array([1; 32]), device_id: [1; 16] }, duties: vec![] }, T0, &mut rng);
    b.step(Input::SetSources { own: TagSource { tag_key: SecretBytes::from_array([2; 32]), device_id: [2; 16] }, duties: vec![] }, T0, &mut rng);
    for i in 0..2000u32 {
        let x = bundle(i, &mut rng);
        a.step(Input::OracleBundle { bundle: x }, T0 - 60_000, &mut rng);
    }
    assert!(a.stores().used_relay >= 1999 * 544, "relay store full: {}", a.stores().used_relay);
    let mut own = std::collections::BTreeSet::new();
    for i in 0..20u32 {
        let x = bundle(10_000 + i, &mut rng);
        own.insert(*x.bundle_id());
        a.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    }
    let now = T0;
    for r in [&mut a, &mut b] {
        r.step(Input::LinkUp { link: 1, frame: FrameSize::S, link_secret: [5; 32], uplink: false, metered: false }, now, &mut rng);
    }
    // one round at a time: B answers so A gets B's interest and summary
    let mut sent_bytes = 0u64;
    let mut last_own_at = None;
    let budget = 500_000u64;
    for _ in 0..100 {
        let mut any = false;
        for side in 0..2 {
            let (x, y) = if side == 0 { (&mut a, &mut b) } else { (&mut b, &mut a) };
            let max = if side == 0 { ((budget - sent_bytes) / 512) as usize } else { 1000 };
            if max == 0 {
                continue;
            }
            let outs = x.step(Input::Pull { link: 1, max_frames: max }, now, &mut rng);
            for o in outs {
                match o {
                    Output::Frame { plaintext, .. } => {
                        any = true;
                        if side == 0 {
                            sent_bytes += 512;
                        }
                        y.step(Input::Frame { link: 1, plaintext }, now, &mut rng);
                    }
                    Output::Event(RouteEvent::Transfer { bundle_id, .. }) if side == 0 && own.contains(&bundle_id) => {
                        last_own_at = Some(sent_bytes + 512);
                    }
                    _ => {}
                }
            }
        }
        if !any {
            break;
        }
    }
    let at = last_own_at.expect("own bundles were sent");
    let secs = at as f64 / 50_000.0;
    println!("check 3: last own bundle left after {at} B = {secs:.2} s of a 10 s contact ({sent_bytes} B sent in all)");
    assert!(secs <= 5.0, "own traffic left at {secs:.2} s");
}
