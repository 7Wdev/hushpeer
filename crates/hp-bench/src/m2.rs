//! M2 benchmarks: the A2 rows of ALGORITHMS §0.1 with production code (brief step 3, item 12).
//! Lower is better for every row.

use std::collections::BTreeSet;
use std::time::Instant;

use hp_crypto::test_rng::TestRng;
use hp_crypto::{postage_bits, postage_mint, tag, SecretBytes, TagKind};
use hp_route::filter::{positions, positions_with, salt_key, BitFilter, HeardSketch};
use hp_route::store::{From, Held, Quotas, StoreKind, Stores, ITEM_SIZE};
use hp_wire::route::PositionSet;
use hp_wire::{Bundle, BundleFields, BundleKind, Payload};
use rand_core::Rng;

fn med_us(iters: u32, rounds: usize, mut f: impl FnMut()) -> f64 {
    for _ in 0..iters.min(10) {
        f();
    }
    let mut v: Vec<f64> = (0..rounds)
        .map(|_| {
            let t = Instant::now();
            for _ in 0..iters {
                f();
            }
            t.elapsed().as_secs_f64() * 1e6 / f64::from(iters)
        })
        .collect();
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn row(name: &str, v: String, note: &str) {
    println!("{name:<60} {v:>12}  {note}");
}

fn rtag(r: &mut TestRng) -> [u8; 8] {
    let mut t = [0u8; 8];
    r.fill_bytes(&mut t);
    t
}

pub fn run() {
    println!();
    println!("M2  routing (A2 rows, production code; lower is better)");
    println!("{:<60} {:>12}  note", "operation", "measured");
    let mut rng = TestRng::seeded(3);
    let key = SecretBytes::from_array([7; 32]);
    let period = 1_764_000_000 / 3600;
    let mut e = 0u64;
    let t_tag = med_us(20_000, 9, || {
        e += 1;
        std::hint::black_box(tag(&key, TagKind::Device(&[1; 16]), e));
    });
    let salt = salt_key(period);
    let tg = rtag(&mut rng);
    let t_pos = med_us(20_000, 9, || {
        std::hint::black_box(positions_with(&salt, &tg));
    });
    row("derive a tag", format!("{t_tag:.3} µs"), "A2: 0.08 µs");
    row("derive its 4 filter positions (salt cached)", format!("{t_pos:.3} µs"), "A2: 0.08 µs");
    // interest filter of 96 tags
    let tags96: Vec<[u8; 8]> = (0..96).map(|_| rtag(&mut rng)).collect();
    let mut filt = BitFilter::new(15);
    let t_build = med_us(200, 9, || {
        let s = salt_key(period);
        let mut f = BitFilter::new(15);
        for t in &tags96 {
            for p in positions_with(&s, t) {
                f.set(p);
            }
        }
        filt = f;
    });
    row("build own interest filter (96 tags)", format!("{t_build:.1} µs"), "A2: 15 µs");
    let set = filt.to_set();
    let enc = set.encode();
    let t_enc = med_us(2_000, 9, || {
        std::hint::black_box(set.encode());
    });
    let t_dec = med_us(2_000, 9, || {
        std::hint::black_box(PositionSet::decode(&enc).unwrap_or_else(|_| PositionSet::new(15, vec![]).expect("empty")));
    });
    row(&format!("encode / decode an interest filter ({} positions, {} B)", set.positions().len(), enc.len()), format!("{t_enc:.1} / {t_dec:.1} µs"), "A2: 1.0 / 1.4 µs, 390 B");
    // scans: N distinct carried tags against a neighbour's filter and both heard sketches
    let sk = {
        let mut s = HeardSketch::new(1_764_000_000, 4, 15, 1800);
        for _ in 0..30 {
            let other: Vec<[u8; 8]> = (0..96).map(|_| rtag(&mut rng)).collect();
            let mut f = BitFilter::new(15);
            for t in &other {
                for p in positions(t, period) {
                    f.set(p);
                }
            }
            s.learn(period, &f.fold(15));
        }
        s
    };
    for n in [2_000usize, 100_000] {
        let carried: Vec<[u8; 4 * 2]> = (0..n).map(|_| rtag(&mut rng)).collect();
        let cached: Vec<[u16; 4]> = carried.iter().map(|t| positions_with(&salt, t)).collect();
        let mut hits = 0usize;
        let t_scan = med_us(1, 7, || {
            for p in &cached {
                if filt.contains(p) || sk.buckets[0].1.contains(p) || sk.buckets[1].1.contains(p) {
                    hits += 1;
                }
            }
        });
        let label = if n == 2_000 { "A2: 10 µs" } else { "A2: 2.8 ms" };
        row(&format!("scan {n} distinct carried tags (filter + 2 sketch buckets)"), if n == 2_000 { format!("{t_scan:.1} µs") } else { format!("{:.2} ms", t_scan / 1000.0) }, label);
        if n == 100_000 {
            let t_re = med_us(1, 5, || {
                let s = salt_key(period + 1);
                let v: Vec<[u16; 4]> = carried.iter().map(|t| positions_with(&s, t)).collect();
                std::hint::black_box(v);
            });
            row("recompute cached positions hourly, 100 000 tags", format!("{:.1} ms", t_re / 1000.0), "A2: 7.8 ms");
        }
    }
    // store: evict lowest + insert at 400 000 entries
    let mk = |i: u64, prio: u8| -> Bundle {
        let mut p = [0u8; 408];
        p[..8].copy_from_slice(&i.to_be_bytes());
        Bundle::new(BundleKind::Msg, BundleFields { priority: prio, hops_left: 32, copies: 8, expiry: 29_400_000 + (i % 4000) as u32, postage_nonce: [0; 8], tags: [[0; 8]; 5], payload: Payload::Sealed(Box::new(p)) }).expect("bundle")
    };
    let n = 400_000u64;
    let q = Quotas { own: 1 << 20, relay: n * ITEM_SIZE, mailbox_owner: 1 << 20, mailbox_total: 1 << 20 };
    let mut st = Stores::default();
    let mut ev = Vec::new();
    let held = |b: Bundle, seq: u64| Held { copies: 8, store: StoreKind::Relay, stored_expiry_min: b.expiry(), relay_until_min: b.expiry(), from: From::Internet, arrival_seq: seq, eligible_at_ms: 0, uplinked: false, postage_bits: (seq % 20) as u8, handed: BTreeSet::new(), via_gateway: false, unsent: false, not_out: false, handed_on: false, given_ms: None, had: BTreeSet::new(), written: None, beside: false, bundle: b };
    for i in 0..n {
        let b = mk(i, (i % 8) as u8);
        let seq = st.next_seq();
        let _ = st.admit(*b.bundle_id(), held(b, seq), &q, &mut ev);
    }
    let pre: Vec<Bundle> = (0..20_000u64).map(|i| mk(n + i, 0)).collect();
    let mut k = 0usize;
    let t_ev = med_us(2_000, 9, || {
        let b = pre[k % pre.len()].clone();
        k += 1;
        let seq = st.next_seq();
        ev.clear();
        let _ = st.admit(*b.bundle_id(), held(b, seq), &q, &mut ev);
    });
    row("relay store, evict lowest + insert, 400 000 entries", format!("{t_ev:.2} µs"), "A2: 0.12 µs (index only; this includes the bundle)");
    let probe: Vec<[u8; 16]> = (0..1000u64).map(|i| *mk(i * 397, 0).bundle_id()).collect();
    let mut j = 0usize;
    let t_dup = med_us(100_000, 9, || {
        j += 1;
        std::hint::black_box(st.contains(&probe[j % probe.len()]));
    });
    row("duplicate check by bundle_id among 400 000", format!("{:.0} ns", t_dup * 1000.0), "A2: 6 ns");
    let b = mk(1, 2);
    let nonce = postage_mint(b.bundle_id(), 8).unwrap_or([0; 8]);
    let t_ver = med_us(20_000, 9, || {
        std::hint::black_box(postage_bits(b.bundle_id(), &nonce));
    });
    row("postage verify", format!("{t_ver:.3} µs"), "A2: 0.07 µs");
    let mut mint_ms = Vec::new();
    for i in 0..8u64 {
        let bb = mk(1_000_000 + i, 2);
        let t = Instant::now();
        let _ = postage_mint(bb.bundle_id(), 18);
        mint_ms.push(t.elapsed().as_secs_f64() * 1e3);
    }
    mint_ms.sort_by(f64::total_cmp);
    row("postage mint, 18 bits (median of 8)", format!("{:.1} ms", mint_ms[4]), "A2: 18 ms");
}
