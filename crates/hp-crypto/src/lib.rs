//! Hushpeer cryptographic building blocks (HLD §4; `docs/spec/M0-wire-and-crypto.md` §2–§5).
//!
//! Wrappers, not re-exports: every primitive is reached through a small API with secret types
//! that zeroize on drop, are not `Clone`, print `<redacted>`, and compare in constant time.
//! All randomness comes from an injected `rand_core::CryptoRng`.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod aead;
pub mod argon;
mod backend;
pub mod bip39;
mod cover;
pub mod error;
pub mod group;
pub mod hqc;
pub mod kdf;
pub mod labels;
pub mod mlkem_incremental;
pub mod params;
pub mod postage;
pub mod ratchet;
pub mod secret;
pub mod shamir;
pub mod sig;
pub mod xwing;
pub mod xwh;

#[cfg(any(test, feature = "test-rng"))]
pub mod test_rng;

#[cfg(test)]
mod kat_tests;

/// Benchmark-only access to raw primitives (feature `bench`, used by `hp-bench` only).
#[cfg(feature = "bench")]
#[doc(hidden)]
pub mod bench_api;

pub use aead::{CounterAead, RandomNonceAead};
pub use argon::{argon2id, Argon2Profile};
pub use backend::lattice_backend;
pub use bip39::{mnemonic_from_seed, public_word, seed_from_mnemonic, Mnemonic};
pub use cover::{ack_commit, ack_tag, CoverKey, CoverKind};
pub use error::CryptoError;
pub use kdf::{derive_key, hash, invite_tag, kdf, kdf_salted, keyed_hash, keyed_xof, reply_tag, tag, StreamHash, TagKind};
pub use labels::Label;
pub use postage::{postage_bits, postage_mint, postage_mint_parallel, postage_mint_with, postage_verify, set_mint_helper, MintCall, MintHelper, MintHelperFailed, MintNext, MintSource, PostageBurst};
pub use ratchet::{aead_open, aead_seal, hkdf_sha256, hmac_sha256, sha256, sha3_256, X25519Secret};
pub use secret::{SecretBytes, SecretVec};
pub use shamir::Share;
pub use sig::{AikPublicKey, AikSignature, AikSigningKey, BlindedSigningKey, BlindingFactor, Ed25519PublicKey, Ed25519Signature, Ed25519SigningKey, HybridSignature, HybridSigningKey, HybridVerifyingKey};
pub use xwing::{SharedSecret, XWingCiphertext, XWingKeyPair, XWingPublicKey, XWingSecretKey};
pub use xwh::{XwhCiphertext, XwhPublicKey, XwhSecretKey};

/// Crate-internal hooks used by known-answer tests and `hp-bench`. Not part of the API.
#[cfg(any(test, feature = "test-vectors"))]
pub mod hazmat_for_tests {
    use crate::secret::SecretBytes;
    use crate::xwing::{SharedSecret, XWingCiphertext, XWingPublicKey};

    /// X-Wing `EncapsulateDerand` (draft §5.4.1).
    pub fn xwing_encapsulate_derand(pk: &XWingPublicKey, eseed: &SecretBytes<64>) -> (XWingCiphertext, SharedSecret) {
        pk.encapsulate_derand(eseed)
    }

    /// Full-parameter Argon2id (RFC 9106 vector).
    #[allow(clippy::too_many_arguments)]
    pub fn argon2id_raw(m_kib: u32, t: u32, p: u32, secret: Option<&[u8]>, ad: &[u8], password: &[u8], salt: &[u8], out: &mut [u8]) -> Result<(), crate::CryptoError> {
        crate::argon::argon2id_raw(m_kib, t, p, secret, ad, password, salt, out)
    }

    /// XChaCha20-Poly1305 with a given nonce (draft-irtf-cfrg-xchacha vector).
    pub fn xchacha_seal_with_nonce(key: SecretBytes<32>, nonce: &[u8; 24], aad: &[u8], pt: &[u8], out: &mut [u8]) -> Result<usize, crate::CryptoError> {
        crate::aead::RandomNonceAead::new(key).seal_with_nonce(nonce, aad, pt, out)
    }

    /// Raw HKDF-SHA-256 (RFC 5869 vectors).
    pub fn hkdf_raw(salt: Option<&[u8]>, ikm: &[u8], info: &[u8], out: &mut [u8]) {
        let _ = hkdf::Hkdf::<sha2::Sha256>::new(salt, ikm).expand(info, out);
    }
}
