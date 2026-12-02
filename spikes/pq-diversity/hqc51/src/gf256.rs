//! GF(2^8) arithmetic, HQC v5.1.0: polynomial x^8 + x^4 + x^3 + x + 1 (0x11B), alpha = 3
//! (the reference's `PARAM_GF_POLY` and `gf_alpha`). The exp/log tables live in
//! `tables.rs`, generated from the reference headers.

/// GF(2^8) multiplication, constant time (bitwise; no table lookup on secret data).
#[inline]
pub(crate) fn gf_mul(a: u16, b: u16) -> u16 {
    let mut a = a & 0xFF;
    let mut r = a & (0u16.wrapping_sub(b & 1));
    for i in 1..8 {
        a = ((a << 1) & 0x1FF) ^ ((0u16.wrapping_sub(a >> 7)) & 0x11B);
        r ^= a & (0u16.wrapping_sub((b >> i) & 1));
    }
    r & 0xFF
}

/// GF(2^8) squaring.
#[inline]
pub(crate) fn gf_square(a: u16) -> u16 {
    gf_mul(a, a)
}

/// Multiplicative inverse via the reference's addition chain to a^254 (0 maps to 0).
#[inline]
pub(crate) fn gf_inverse(a: u16) -> u16 {
    let inv = gf_square(a); // a^2
    let tmp1 = gf_mul(inv, a); // a^3
    let inv = gf_square(inv); // a^4
    let tmp2 = gf_mul(inv, tmp1); // a^7
    let tmp1 = gf_mul(inv, tmp2); // a^11
    let mut inv = gf_mul(tmp1, inv); // a^15
    inv = gf_square(inv); // a^30
    inv = gf_square(inv); // a^60
    inv = gf_square(inv); // a^120
    inv = gf_mul(inv, tmp2); // a^127
    gf_square(inv) // a^254
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tables::{GF_EXP, GF_LOG};

    #[test]
    fn mul_matches_reference_tables() {
        for a in 1u16..256 {
            for b in 1u16..256 {
                let la = GF_LOG[a as usize] as usize;
                let lb = GF_LOG[b as usize] as usize;
                assert_eq!(gf_mul(a, b), GF_EXP[(la + lb) % 255]);
            }
            assert_eq!(gf_mul(a, gf_inverse(a)), 1);
        }
    }
}
