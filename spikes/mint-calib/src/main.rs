//! Calibration of the old-phone model (M4 spec §15.14). Every measurement does the same work on
//! every machine (postage nonces are deterministic per bundle id), so the times compare directly:
//!
//! - `burst`: the 41 bundles a first contact mints at `POSTAGE_BITS_MSG` = 22 bits, one bundle
//!   at a time on `threads` threads (`postage_mint_parallel`, as `hp-node` mints);
//! - `sort` and `btree`: single-thread scalar work, a stand-in for the engine thread.
//!
//! `cargo run --release [THREADS…]`; for the phone, cross-build as in `CLAUDE.md` and run from
//! `/data/local/tmp`.
use std::collections::BTreeMap;
use std::hint::black_box;
use std::time::Instant;

use hp_crypto::postage_mint_parallel;

const BUNDLES: usize = 41;
const BITS: u8 = 22;

fn ids() -> Vec<[u8; 16]> {
    (0..BUNDLES).map(|k| {
        let mut id = [0x5a; 16];
        id[0] = k as u8;
        id[15] = (k * 7) as u8;
        id
    }).collect()
}

/// Wall time of the burst on `threads` threads, and the tries it needs (the same everywhere).
fn burst(threads: usize) -> (f64, u64) {
    let t = Instant::now();
    let mut tries = 0u64;
    for id in ids() {
        let n = postage_mint_parallel(&id, BITS, threads).expect("bits in range");
        tries += u64::from_be_bytes(n) + 1;
    }
    (t.elapsed().as_secs_f64(), tries)
}

fn xorshift(x: &mut u64) -> u64 {
    *x ^= *x << 13;
    *x ^= *x >> 7;
    *x ^= *x << 17;
    *x
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn main() {
    let all = std::thread::available_parallelism().map_or(1, |n| n.get());
    println!("mint-calib  {}-{}  threads {all}", std::env::consts::ARCH, std::env::consts::OS);
    // scalar first, while the device is cool
    let sort = median((0..5).map(|r| {
        let mut x = 0x9E37_79B9_7F4A_7C15u64 ^ r;
        let mut v: Vec<u64> = (0..2_000_000).map(|_| xorshift(&mut x)).collect();
        let t = Instant::now();
        v.sort_unstable();
        black_box(&v);
        t.elapsed().as_secs_f64() * 1e3
    }).collect());
    let btree = median((0..5).map(|r| {
        let mut x = 0xD1B5_4A32_D192_ED03u64 ^ r;
        let t = Instant::now();
        let mut m = BTreeMap::new();
        for i in 0..300_000u64 {
            m.insert(xorshift(&mut x) % 1_000_000, i);
        }
        let mut hit = 0u64;
        for _ in 0..300_000 {
            hit += u64::from(m.contains_key(&(xorshift(&mut x) % 1_000_000)));
        }
        black_box(hit);
        t.elapsed().as_secs_f64() * 1e3
    }).collect());
    println!("sort 2M u64 (median of 5)        {sort:8.1} ms");
    println!("btree 300k insert+get (median 5) {btree:8.1} ms");
    // thread counts: the arguments, or all, 4, 2, 1
    let mut counts: Vec<usize> = std::env::args().skip(1).filter_map(|a| a.parse().ok()).collect();
    if counts.is_empty() {
        counts = vec![all, 4, 2, 1];
    }
    counts.dedup();
    counts.retain(|&c| (1..=all).contains(&c));
    for c in counts {
        let (s, tries) = burst(c);
        println!("burst {BUNDLES} x {BITS} bits, {c:2} threads   {:8.2} s   ({tries} tries, {:.1} ns/try/thread)", s, s * 1e9 * c as f64 / tries as f64);
    }
}
