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
