//! The seam to HQC-1, v5.1.0 (M4c spec §2.1, §5.1): `KeyGen(seed_kem)`, `Encaps(pk, m, salt)`,
//! `Decaps(seed_kem, ct)` with implicit rejection, from the crate `hp-hqc`; and Hushpeer's own
//! public-key check.
//!
//! Secrets cross this seam as plain arrays; the callers in `xwh.rs` wipe them.

use rand_core::CryptoRng;
use zeroize::Zeroize;

use crate::error::CryptoError;
use crate::params::{HQC_CIPHERTEXT_LEN, HQC_M_LEN, HQC_PUBLIC_KEY_LEN, HQC_SALT_LEN, HQC_SEED_LEN, HQC_SHARED_SECRET_LEN};
use crate::secret::SecretBytes;

// the seam's sizes are `hp-hqc`'s
const _: () = {
    assert!(HQC_PUBLIC_KEY_LEN == hp_hqc::PK_LEN);
    assert!(HQC_CIPHERTEXT_LEN == hp_hqc::CT_LEN);
    assert!(HQC_SEED_LEN == hp_hqc::SEED_LEN);
    assert!(HQC_SHARED_SECRET_LEN == hp_hqc::SS_LEN);
    assert!(HQC_M_LEN == hp_hqc::M_LEN);
    assert!(HQC_SALT_LEN == hp_hqc::SALT_LEN);
};

/// `KeyGen(seed_kem)`: the public key. The secret key is the seed itself.
pub(crate) fn keygen(seed: &[u8; HQC_SEED_LEN]) -> Box<[u8; HQC_PUBLIC_KEY_LEN]> {
    hp_hqc::keygen(seed)
}

/// `Encaps(pk, m, salt)`: ciphertext and shared secret. Fails if `pk` fails Hushpeer's check
/// ([`check_public_key`]); `hp-hqc` itself, like v5.1.0, takes any key.
pub(crate) fn encaps(pk: &[u8; HQC_PUBLIC_KEY_LEN], m: &[u8; HQC_M_LEN], salt: &[u8; HQC_SALT_LEN]) -> Result<(Box<[u8; HQC_CIPHERTEXT_LEN]>, [u8; HQC_SHARED_SECRET_LEN]), CryptoError> {
    check_public_key(pk)?;
    Ok(hp_hqc::encaps(pk, m, salt))
}

/// `Decaps(seed_kem, ct)`, implicit rejection: infallible.
pub(crate) fn decaps(seed: &[u8; HQC_SEED_LEN], ct: &[u8; HQC_CIPHERTEXT_LEN]) -> [u8; HQC_SHARED_SECRET_LEN] {
    hp_hqc::decaps(seed, ct)
}

/// HQC-1's `n`, in bits: `s` fills 2 209 bytes, so the top 3 bits of the key's last byte are
/// padding (`pk = seed_ek (32) ‖ s (2209)`, `s` loaded little-endian).
const HQC1_N: usize = 17_669;

/// **Hushpeer's own check** of an HQC-1 public key (orch's ruling, 2026-12-10; M4c spec §2.1): the
/// padding bits of `s` above `n` must be zero. HQC v5.1.0 does not check this; Hushpeer enforces
/// it wherever an HQC key is decoded (XWH keys, the Braid rekey header), so one key has one
/// encoding. The key is public; the check need not be constant-time.
pub fn check_public_key(pk: &[u8; HQC_PUBLIC_KEY_LEN]) -> Result<(), CryptoError> {
    let pad_bits = (HQC_PUBLIC_KEY_LEN - 32) * 8 - HQC1_N;
    let mask = !(0xFFu8 >> pad_bits);
    if pk[HQC_PUBLIC_KEY_LEN - 1] & mask == 0 { Ok(()) } else { Err(CryptoError::InvalidPublicKey) }
}

/// The Braid rekey (M4c spec §2 item 6; S7 §9.4), keygen side, transition 1: the public key of
/// the 32 B `seed_kem` the Braid drew. The seed is the secret key; the Braid keeps it until
/// transition 5 and wipes it there.
pub fn rekey_public_key(seed_kem: &SecretBytes<HQC_SEED_LEN>) -> Box<[u8; HQC_PUBLIC_KEY_LEN]> {
    keygen(seed_kem.expose_secret())
}

/// The Braid rekey, encapsulating side, transition 7: draws `m` (16) then `salt` (16), in that
/// order, after the Braid's own 32 B for `Encaps1`. Fails if `pk` fails [`check_public_key`]
/// (transition 6 has already checked it).
pub fn rekey_encapsulate<R: CryptoRng + ?Sized>(pk: &[u8; HQC_PUBLIC_KEY_LEN], rng: &mut R) -> Result<(Box<[u8; HQC_CIPHERTEXT_LEN]>, SecretBytes<HQC_SHARED_SECRET_LEN>), CryptoError> {
    let mut m = SecretBytes::<HQC_M_LEN>::zero();
    rng.fill_bytes(m.as_mut());
    let mut salt = [0u8; HQC_SALT_LEN];
    rng.fill_bytes(&mut salt);
    let (ct, mut ss) = encaps(pk, m.expose_secret(), &salt)?;
    let out = SecretBytes::from_array(ss);
    ss.zeroize();
    Ok((ct, out))
}

/// The Braid rekey, keygen side, transition 5: `Decaps(seed_kem, ct)`, implicit rejection.
pub fn rekey_decapsulate(seed_kem: &SecretBytes<HQC_SEED_LEN>, ct: &[u8; HQC_CIPHERTEXT_LEN]) -> SecretBytes<HQC_SHARED_SECRET_LEN> {
    let mut ss = decaps(seed_kem.expose_secret(), ct);
    let out = SecretBytes::from_array(ss);
    ss.zeroize();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rekey API agrees with itself: both sides get the same secret, and a changed ciphertext
    /// gives a different one (implicit rejection).
    #[test]
    fn rekey_round_trip() {
        let mut rng = crate::test_rng::TestRng::seeded(30);
        let seed = SecretBytes::from_array([0x30u8; HQC_SEED_LEN]);
        let pk = rekey_public_key(&seed);
        assert!(check_public_key(&pk).is_ok());
        let (mut ct, ss) = rekey_encapsulate(&pk, &mut rng).unwrap();
        assert_eq!(rekey_decapsulate(&seed, &ct).expose_secret(), ss.expose_secret());
        ct[100] ^= 1;
        assert_ne!(rekey_decapsulate(&seed, &ct).expose_secret(), ss.expose_secret());
        let mut bad = pk.clone();
        bad[HQC_PUBLIC_KEY_LEN - 1] |= 0x80;
        assert!(rekey_encapsulate(&bad, &mut rng).is_err());
    }

    #[test]
    fn the_three_padding_bits_must_be_zero() {
        let mut pk = [0x5Au8; HQC_PUBLIC_KEY_LEN];
        pk[HQC_PUBLIC_KEY_LEN - 1] = 0x1F;
        assert!(check_public_key(&pk).is_ok());
        for bit in 5..8 {
            pk[HQC_PUBLIC_KEY_LEN - 1] = 0x1F | (1 << bit);
            assert!(check_public_key(&pk).is_err(), "bit {bit}");
        }
    }
}
