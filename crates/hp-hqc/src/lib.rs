//! HQC-1 (HQC v5.1.0, NIST level 1) for Hushpeer: `KeyGen(seed_kem)`, `Encaps(pk, m, salt)` and
//! `Decaps(seed_kem, ct)` with implicit rejection (M4c spec §2.1, §5.1).
//!
//! A port of RustCrypto `hqc-kem` 0.1.0-rc.0 to the official HQC reference v5.1.0, cut to level 1
//! with the software multiply only (no PCLMULQDQ: it needs `unsafe`). Origin, licences and every
//! change are in `PROVENANCE.md`.
//!
//! Deterministic: the caller draws `seed_kem`, `m` and `salt`. The secret key is `seed_kem`
//! itself; decapsulation re-derives everything from it. Secrets come in and go out as plain
//! arrays, and the caller wipes them (`hp-crypto` does); intermediates are wiped here.
//!
//! Hushpeer's own public-key rule (the padding bits of `s` above `n` are zero) is checked in
//! `hp-crypto` (`hqc::check_public_key`), not here: v5.1.0 does not have it. [`keygen`] never
//! sets those bits (tested).
//!
//! Constant time: `CONSTANT-TIME.md` (the A5 review) and `ct_asm_check.py`.

#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

extern crate alloc;

use alloc::boxed::Box;

mod code;
mod gf256;
mod kem;
mod params;
mod pke;
mod poly;
mod reed_muller;
mod reed_solomon;
mod sampling;
mod shake;
mod tables;
mod v51_vectors;

pub(crate) use params::Hqc128Params;

/// Public key length in bytes: `seed_ek (32) ‖ s (2209)`.
pub const PK_LEN: usize = 2241;
/// Ciphertext length in bytes: `u (2209) ‖ v (2208) ‖ salt (16)`.
pub const CT_LEN: usize = 4433;
/// `seed_kem` length in bytes; the seed is the secret key.
pub const SEED_LEN: usize = 32;
/// Shared secret length in bytes.
pub const SS_LEN: usize = 32;
/// Message `m` length in bytes (HQC-1's `k`).
pub const M_LEN: usize = 16;
/// Salt length in bytes.
pub const SALT_LEN: usize = 16;

const _: () = {
    assert!(params::HQC_128.pk_bytes == PK_LEN);
    assert!(params::HQC_128.ct_bytes == CT_LEN);
    assert!(params::SEED_BYTES == SEED_LEN);
    assert!(params::SS_BYTES == SS_LEN);
    assert!(params::HQC_128.k == M_LEN);
    assert!(params::SALT_BYTES == SALT_LEN);
};

/// An encapsulation error. It has no values: v5.1.0's `parsing.c` copies the public key without
/// any check, so [`encaps`] cannot fail. The `Result` keeps the signature posted on issue #1
/// (2026-12-10); `match e {}` handles it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {}

impl core::fmt::Display for Error {
    fn fmt(&self, _: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match *self {}
    }
}

impl core::error::Error for Error {}

/// `KeyGen(seed_kem)`: the public key. The secret key is `seed` itself.
#[must_use]
pub fn keygen(seed: &[u8; SEED_LEN]) -> Box<[u8; PK_LEN]> {
    Box::new(kem::keygen_deterministic::<Hqc128Params>(seed))
}

/// `Encaps(pk, m, salt)`: the ciphertext and the shared secret.
///
/// # Errors
///
/// None: [`Error`] has no values (see there).
pub fn encaps(pk: &[u8; PK_LEN], m: &[u8; M_LEN], salt: &[u8; SALT_LEN]) -> Result<(Box<[u8; CT_LEN]>, [u8; SS_LEN]), Error> {
    let (ss, ct) = kem::encaps_deterministic::<Hqc128Params>(pk, m, salt);
    Ok((Box::new(ct), ss))
}

/// `Decaps(seed_kem, ct)` with implicit rejection: a ciphertext that does not re-encrypt to
/// itself gives the pseudo-random rejection key, chosen in constant time. Never fails.
#[must_use]
pub fn decaps(seed: &[u8; SEED_LEN], ct: &[u8; CT_LEN]) -> [u8; SS_LEN] {
    kem::decaps::<Hqc128Params>(seed, ct)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Seeds from SHAKE256 of a label; not secret, only varied.
    fn seeds(n: usize) -> impl Iterator<Item = [u8; SEED_LEN]> {
        let mut xof = shake::SeedExpander::new(b"hp-hqc test seeds");
        (0..n).map(move |_| {
            let mut s = [0u8; SEED_LEN];
            xof.get_bytes(&mut s);
            s
        })
    }

    /// `s` is reduced mod `X^n - 1`, so the 3 bits of the last byte above `n` stay clear: every
    /// key `keygen` makes passes `hp-crypto`'s `check_public_key`.
    #[test]
    fn keygen_never_sets_the_padding_bits() {
        let pad = (PK_LEN - SEED_LEN) * 8 - params::HQC_128.n;
        assert_eq!(pad, 3);
        let mask = !(0xFFu8 >> pad);
        for (i, seed) in seeds(256).enumerate() {
            assert_eq!(keygen(&seed)[PK_LEN - 1] & mask, 0, "seed {i}");
        }
    }

    #[test]
    fn round_trip_and_implicit_rejection() {
        for (i, seed) in seeds(8).enumerate() {
            let pk = keygen(&seed);
            let m = [i as u8; M_LEN];
            let salt = [0xA5 ^ i as u8; SALT_LEN];
            let (ct, ss) = encaps(&pk, &m, &salt).unwrap_or_else(|e| match e {});
            assert_eq!(decaps(&seed, &ct), ss);
            // Another seed's key: implicit rejection, not the encapsulated key.
            let other = [!seed[0]; SEED_LEN];
            assert_ne!(decaps(&other, &ct), ss);
        }
    }
}
