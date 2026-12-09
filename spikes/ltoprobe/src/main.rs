//! Times `hp_crypto::postage_mint` on one thread: the same bundle ids every run, so every variant
//! does exactly the same tries. Prints ns per try (best of `ROUNDS`).
use std::time::Instant;

const IDS: u64 = 400;
const BITS: u8 = 16;
const ROUNDS: usize = 5;

fn main() {
    let ids: Vec<[u8; 16]> = (0..IDS).map(|k| {
        let mut id = [0u8; 16];
        id[..8].copy_from_slice(&k.wrapping_mul(0x9E37_79B9_7F4A_7C15).to_le_bytes());
        id[8..].copy_from_slice(&(k ^ 0xA5A5).to_be_bytes());
        id
    }).collect();
    let mut best = f64::MAX;
    let mut tries = 0u64;
    for _ in 0..ROUNDS {
        let t = Instant::now();
        let mut sum = 0u64;
        for id in &ids {
            let n = hp_crypto::postage_mint(id, BITS).expect("mint");
            sum += u64::from_be_bytes(n) + 1;
        }
        let ns = t.elapsed().as_nanos() as f64 / sum as f64;
        tries = sum;
        best = best.min(ns);
    }
    println!("{best:.2} ns/try ({tries} tries per round, {IDS} ids at {BITS} bits, best of {ROUNDS})");
}
