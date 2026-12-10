//! Cryptographic parameters of HLD §4. They live here, not in `hp-wire::consts`, because
//! `hp-crypto` does not depend on `hp-wire` (CLAUDE.md; M0 approval Q8).

/// `suite_id` of the suite in HLD §4.
pub const SUITE_V1: u8 = 0x01;
/// `suite_id` of M4c (spec D4): XWH prekeys, the AIK triple signature, the Braid's HQC rekey.
pub const SUITE_V2: u8 = 0x02;

/// X-Wing secret key (seed) length (draft-connolly-cfrg-xwing-kem-11 §5.1).
pub const XWING_SECRET_KEY_LEN: usize = 32;
/// X-Wing public key length: ML-KEM-768 (1184) ‖ X25519 (32).
pub const XWING_PUBLIC_KEY_LEN: usize = 1216;
/// X-Wing ciphertext length: ML-KEM-768 (1088) ‖ X25519 (32).
pub const XWING_CIPHERTEXT_LEN: usize = 1120;
/// Shared secret length.
pub const SHARED_SECRET_LEN: usize = 32;
/// ML-KEM-768 encapsulation key length.
pub const MLKEM768_PUBLIC_KEY_LEN: usize = 1184;
/// ML-KEM-768 decapsulation key length.
pub const MLKEM768_SECRET_KEY_LEN: usize = 2400;
/// ML-KEM-768 ciphertext length.
pub const MLKEM768_CIPHERTEXT_LEN: usize = 1088;

/// HQC-1, v5.1.0 (M4c spec §2.1): public key, ciphertext, secret key (a seed), shared secret.
pub const HQC_PUBLIC_KEY_LEN: usize = 2241;
pub const HQC_CIPHERTEXT_LEN: usize = 4433;
pub const HQC_SEED_LEN: usize = 32;
pub const HQC_SHARED_SECRET_LEN: usize = 32;
/// HQC `Encaps` draws: `m`, then `salt` (M4c spec §2.1).
pub const HQC_M_LEN: usize = 16;
pub const HQC_SALT_LEN: usize = 16;

/// XWH = X-Wing + HQC-1 (M4c spec §2.2; S7 §9.2): secret key (a seed), public key
/// `pk_xw ‖ pk_hqc`, ciphertext `ct_xw ‖ ct_hqc`.
pub const XWH_SECRET_KEY_LEN: usize = 32;
pub const XWH_PUBLIC_KEY_LEN: usize = XWING_PUBLIC_KEY_LEN + HQC_PUBLIC_KEY_LEN;
pub const XWH_CIPHERTEXT_LEN: usize = XWING_CIPHERTEXT_LEN + HQC_CIPHERTEXT_LEN;

/// Ed25519 public key length.
pub const ED25519_PUBLIC_KEY_LEN: usize = 32;
/// Ed25519 signature length.
pub const ED25519_SIGNATURE_LEN: usize = 64;
/// ML-DSA-65 verification key length.
pub const MLDSA65_PUBLIC_KEY_LEN: usize = 1952;
/// ML-DSA-65 signing key length (expanded).
pub const MLDSA65_SECRET_KEY_LEN: usize = 4032;
/// ML-DSA-65 signature length.
pub const MLDSA65_SIGNATURE_LEN: usize = 3309;
/// Hybrid verifying key: Ed25519 ‖ ML-DSA-65 (HLD §4).
pub const HYBRID_PUBLIC_KEY_LEN: usize = ED25519_PUBLIC_KEY_LEN + MLDSA65_PUBLIC_KEY_LEN;
/// Hybrid signature: Ed25519 ‖ ML-DSA-65 (HLD §4).
pub const HYBRID_SIGNATURE_LEN: usize = ED25519_SIGNATURE_LEN + MLDSA65_SIGNATURE_LEN;

/// SLH-DSA-SHA2-128s (FIPS 205): verifying key, key-generation seed `SK.seed ‖ SK.prf ‖
/// PK.seed`, signature, and the hedging randomness `addrnd` (M4c spec §3.5).
pub const SLHDSA_PUBLIC_KEY_LEN: usize = 32;
pub const SLHDSA_SEED_LEN: usize = 48;
pub const SLHDSA_SIGNATURE_LEN: usize = 7856;
pub const SLHDSA_ADDRND_LEN: usize = 16;
/// The AIK's key, `ed (32) ‖ mldsa (1952) ‖ slh (32)` (M4c spec D5).
pub const AIK_PUBLIC_KEY_LEN: usize = HYBRID_PUBLIC_KEY_LEN + SLHDSA_PUBLIC_KEY_LEN;
/// The AIK triple signature, Ed25519 ‖ ML-DSA-65 ‖ SLH-DSA-SHA2-128s (M4c spec D2).
pub const AIK_SIGNATURE_LEN: usize = HYBRID_SIGNATURE_LEN + SLHDSA_SIGNATURE_LEN;

/// AEAD key length (ChaCha20-Poly1305, XChaCha20-Poly1305).
pub const AEAD_KEY_LEN: usize = 32;
/// AEAD tag length.
pub const AEAD_TAG_LEN: usize = 16;
/// XChaCha20-Poly1305 nonce length.
pub const XNONCE_LEN: usize = 24;

/// Argon2id memory for both profiles, KiB (HLD §4: 64 MiB).
pub const ARGON2_MEMORY_KIB: u32 = 65_536;
/// Argon2id passes for password hardening (HLD §4; RFC 9106 second profile).
pub const ARGON2_PASSWORD_T: u32 = 3;
/// Argon2id lanes for password hardening (HLD §4; RFC 9106 second profile).
pub const ARGON2_PASSWORD_P: u32 = 4;
/// Argon2id passes per request-work evaluation (HLD §4).
pub const ARGON2_REQUEST_T: u32 = 1;
/// Argon2id lanes per request-work evaluation (HLD §4).
pub const ARGON2_REQUEST_P: u32 = 1;
/// Argon2id salt length (spec §2.10).
pub const ARGON2_SALT_LEN: usize = 16;
/// Argon2id output length (spec §2.10).
pub const ARGON2_OUT_LEN: usize = 32;

/// Largest secret Shamir splits (spec §2.11).
pub const SHAMIR_MAX_SECRET_LEN: usize = 1024;

/// Most leading zero bits postage can be minted for (spec §2.13).
pub const POSTAGE_MAX_BITS: u8 = 32;

/// BIP-39 words for a 32-byte seed.
pub const BIP39_WORDS: usize = 24;

#[cfg(test)]
mod tests {
    use super::*;

    /// The sizes of M4c spec §2 and S7 §9.6.
    #[test]
    fn m4c_sizes() {
        assert_eq!(XWH_PUBLIC_KEY_LEN, 3457);
        assert_eq!(XWH_CIPHERTEXT_LEN, 5553);
        assert_eq!(AIK_PUBLIC_KEY_LEN, 2016);
        assert_eq!(AIK_SIGNATURE_LEN, 11229);
    }
}
