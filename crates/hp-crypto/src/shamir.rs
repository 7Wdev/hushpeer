//! Shamir secret sharing over GF(2⁸), per byte (spec §2.11). Field polynomial
//! x⁸ + x⁴ + x³ + x + 1 (0x11B). Arithmetic is constant-time: no tables, no secret-dependent
//! branches.

use rand_core::CryptoRng;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::error::CryptoError;
use crate::params::SHAMIR_MAX_SECRET_LEN;
use crate::secret::SecretVec;

/// Constant-time multiplication in GF(2⁸).
pub(crate) fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0u8;
    for _ in 0..8 {
        // mask = 0xFF if the low bit of b is set, else 0x00.
        p ^= a & 0u8.wrapping_sub(b & 1);
        let carry = 0u8.wrapping_sub(a >> 7);
        a = (a << 1) ^ (0x1B & carry);
        b >>= 1;
    }
    p
}

/// `a^254 = a^-1` for `a ≠ 0` (and 0 for 0), by square-and-multiply over a fixed exponent.
pub(crate) fn gf_inv(a: u8) -> u8 {
    let mut result = 1u8;
    let mut base = a;
    // 254 = 0b1111_1110: fixed schedule, independent of `a`.
    for bit in [0u8, 1, 1, 1, 1, 1, 1, 1] {
        if bit == 1 {
            result = gf_mul(result, base);
        }
        base = gf_mul(base, base);
    }
    result
}

/// One share: `x` in 1..=255 and one `y` byte per secret byte. Secret.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Share {
    pub x: u8,
    pub y: SecretVec,
}

impl core::fmt::Debug for Share {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Share(x {}, <redacted>)", self.x)
    }
}

/// Splits `secret` into `n` shares, any `t` of which recover it. `2 ≤ t ≤ n ≤ 255`,
/// `1 ≤ secret.len() ≤ 1024`.
pub fn split<R: CryptoRng + ?Sized>(secret: &[u8], t: u8, n: u8, rng: &mut R) -> Result<Vec<Share>, CryptoError> {
    if t < 2 || t > n || secret.is_empty() || secret.len() > SHAMIR_MAX_SECRET_LEN {
        return Err(CryptoError::ShamirInvalidParameters);
    }
    let mut shares: Vec<Share> = (1..=n).map(|x| Share { x, y: SecretVec::from_vec(Vec::with_capacity(secret.len())) }).collect();
    let mut coeffs = vec![0u8; usize::from(t)];
    for &s in secret {
        coeffs[0] = s;
        rng.fill_bytes(&mut coeffs[1..]);
        for sh in &mut shares {
            // Horner's rule: highest coefficient first.
            let mut y = 0u8;
            for &c in coeffs.iter().rev() {
                y = gf_mul(y, sh.x) ^ c;
            }
            sh.y.as_mut_vec().push(y);
        }
    }
    coeffs.zeroize();
    Ok(shares)
}

/// Lagrange interpolation at 0. Rejects an empty list, `x = 0`, duplicate `x` and unequal
/// lengths. Wrong shares, or fewer than `t`, give an unrelated value without error; the
/// caller's AEAD check detects that.
pub fn combine(shares: &[Share]) -> Result<SecretVec, CryptoError> {
    let first = shares.first().ok_or(CryptoError::ShamirInvalidShares)?;
    let len = first.y.len();
    for (i, s) in shares.iter().enumerate() {
        if s.x == 0 || s.y.len() != len || shares[..i].iter().any(|o| o.x == s.x) {
            return Err(CryptoError::ShamirInvalidShares);
        }
    }
    // Lagrange basis at 0: l_i = Π_{j≠i} x_j / (x_j − x_i); subtraction is XOR.
    let basis: Vec<u8> = shares
        .iter()
        .map(|si| {
            let mut num = 1u8;
            let mut den = 1u8;
            for sj in shares.iter().filter(|sj| sj.x != si.x) {
                num = gf_mul(num, sj.x);
                den = gf_mul(den, sj.x ^ si.x);
            }
            gf_mul(num, gf_inv(den))
        })
        .collect();
    let mut out = vec![0u8; len];
    for (s, &l) in shares.iter().zip(&basis) {
        for (o, &y) in out.iter_mut().zip(s.y.expose_secret()) {
            *o ^= gf_mul(l, y);
        }
    }
    Ok(SecretVec::from_vec(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_arithmetic() {
        // FIPS 197 §4.2: {57} · {83} = {c1}; {57} · {13} = {fe}.
        assert_eq!(gf_mul(0x57, 0x83), 0xc1);
        assert_eq!(gf_mul(0x57, 0x13), 0xfe);
        for a in 1..=255u8 {
            assert_eq!(gf_mul(a, gf_inv(a)), 1, "inverse of {a}");
            assert_eq!(gf_mul(a, 1), a);
            assert_eq!(gf_mul(a, 0), 0);
        }
        assert_eq!(gf_inv(0), 0);
        // Commutativity on a sample.
        for a in (0..=255u8).step_by(7) {
            for b in (0..=255u8).step_by(11) {
                assert_eq!(gf_mul(a, b), gf_mul(b, a));
            }
        }
    }
}
