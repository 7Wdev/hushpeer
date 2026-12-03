//! Postage proof of work (HLD §8.4; spec §2.13): leading zero bits of
//! `BLAKE3(bundle_id ‖ nonce)`, most significant bit of byte 0 first.

use crate::error::CryptoError;
use crate::params::POSTAGE_MAX_BITS;

pub fn postage_bits(bundle_id: &[u8; 16], nonce: &[u8; 8]) -> u32 {
    let mut h = blake3::Hasher::new();
    h.update(bundle_id);
    h.update(nonce);
    let d = h.finalize();
    let mut first = [0u8; 8];
    first.copy_from_slice(&d.as_bytes()[..8]);
    // 64 bits are more than POSTAGE_MAX_BITS; counting beyond them is not needed.
    u64::from_be_bytes(first).leading_zeros()
}

pub fn postage_verify(bundle_id: &[u8; 16], nonce: &[u8; 8], min_bits: u8) -> bool {
    postage_bits(bundle_id, nonce) >= u32::from(min_bits)
}

/// Tries `u64_be(0), u64_be(1), …` and returns the first nonce that reaches `bits`.
/// Deterministic; no RNG. `bits > 32` is refused.
pub fn postage_mint(bundle_id: &[u8; 16], bits: u8) -> Result<[u8; 8], CryptoError> {
    if bits > POSTAGE_MAX_BITS {
        return Err(CryptoError::PostageBitsOutOfRange);
    }
    let mut n: u64 = 0;
    loop {
        let nonce = n.to_be_bytes();
        if postage_bits(bundle_id, &nonce) >= u32::from(bits) {
            return Ok(nonce);
        }
        // 2^64 attempts cannot be exhausted for bits ≤ 32 in practice; wrap defensively.
        n = n.wrapping_add(1);
    }
}

/// Nonces per block handed to one thread by `postage_mint_parallel` (about 0.25 ms of hashing).
const MINT_BLOCK: u64 = 1 << 12;

/// `postage_mint` on up to `threads` threads, with the same result: the first qualifying nonce of
/// the same sequence (M4 latency pass, stand-in 2026-12-03; provisional for orch).
///
/// The search cost of one bundle is random (geometric, mean `2^bits` tries), so a burst minted
/// one bundle per core waits for its unluckiest bundle; all cores on one bundle at a time finish
/// the burst in about the total work divided by the cores. Blocks of `MINT_BLOCK` nonces are
/// handed out in increasing order; a thread stops at its first hit, and once a hit is known no
/// block above it is started. Every block below the smallest hit is searched to its end or to
/// an earlier hit, so the smallest hit is the sequential result. Below 16 bits the threads cost
/// more than they save and the search is sequential.
pub fn postage_mint_parallel(bundle_id: &[u8; 16], bits: u8, threads: usize) -> Result<[u8; 8], CryptoError> {
    use core::sync::atomic::{AtomicU64, Ordering};
    if bits > POSTAGE_MAX_BITS {
        return Err(CryptoError::PostageBitsOutOfRange);
    }
    if threads <= 1 || bits < 16 {
        return postage_mint(bundle_id, bits);
    }
    let next = AtomicU64::new(0);
    let best = AtomicU64::new(u64::MAX);
    let search = || {
        let mut buf = [0u8; 24];
        buf[..16].copy_from_slice(bundle_id);
        loop {
            let start = next.fetch_add(1, Ordering::Relaxed).saturating_mul(MINT_BLOCK);
            if start >= best.load(Ordering::Relaxed) {
                return;
            }
            for n in start..start.saturating_add(MINT_BLOCK) {
                buf[16..].copy_from_slice(&n.to_be_bytes());
                // the same digest as `postage_bits` (one 24-byte input), without the incremental
                // hasher's set-up per try
                let d = blake3::hash(&buf);
                let mut first = [0u8; 8];
                first.copy_from_slice(&d.as_bytes()[..8]);
                if u64::from_be_bytes(first).leading_zeros() >= u32::from(bits) {
                    best.fetch_min(n, Ordering::Relaxed);
                    return;
                }
            }
        }
    };
    std::thread::scope(|s| {
        for _ in 1..threads {
            s.spawn(search);
        }
        search();
    });
    Ok(best.load(Ordering::Relaxed).to_be_bytes())
}
