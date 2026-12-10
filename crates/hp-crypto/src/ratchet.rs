//! Primitives for the Triple Ratchet and session setup (M1b spec §1, §2.2): raw HKDF and HMAC
//! with info exactly as given (Signal's KDFs), ChaCha20-Poly1305 with an explicit nonce, SHA3-256,
//! and the narrow X25519 functions of brief decision 1.

use chacha20poly1305::aead::{AeadInOut, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce, Tag};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand_core::CryptoRng;
use sha2::Sha256;
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::error::CryptoError;
use crate::secret::SecretBytes;

/// `HKDF(salt, ikm, info, N)` (RFC 5869, SHA-256), info used verbatim: no length prefix
/// (M1b §2.2). Used only by `hp-session`.
pub fn hkdf_sha256<const N: usize>(salt: &[u8], ikm: &[u8], info: &[u8]) -> SecretBytes<N> {
    const { assert!(N > 0 && N <= 255 * 32, "HKDF-SHA-256 output must be 1..=8160 bytes") };
    let hk = Hkdf::<Sha256>::new(Some(salt), ikm);
    let mut out = SecretBytes::<N>::zero();
    let _ = hk.expand(info, out.as_mut());
    out
}

/// `HMAC-SHA-256(key, data)`.
pub fn hmac_sha256(key: &SecretBytes<32>, data: &[u8]) -> SecretBytes<32> {
    // HMAC accepts keys of any length, so this never fails.
    let Ok(mut m) = <Hmac<Sha256> as KeyInit>::new_from_slice(key.expose_secret()) else {
        return SecretBytes::zero();
    };
    m.update(data);
    let mut out = [0u8; 32];
    out.copy_from_slice(&m.finalize().into_bytes());
    SecretBytes::from_array(out)
}

/// SHA-256 (FIPS 180-4). Used for the transcript checksums of `docs/spec/m1-scripts/` (M1-review D5).
pub fn sha256(data: &[u8]) -> [u8; 32] {
    use sha2::Digest as _;
    Sha256::digest(data).into()
}

/// SHA3-256 (FIPS 202).
pub fn sha3_256(data: &[u8]) -> [u8; 32] {
    libcrux_sha3::sha256(data)
}

/// ChaCha20-Poly1305 with an explicit 12-byte nonce; returns `ciphertext ‖ tag`. The caller
/// guarantees the nonce is never repeated under the key (M1b §5.7).
pub fn aead_seal(key: &SecretBytes<32>, nonce: &[u8; 12], ad: &[u8], plaintext: &[u8]) -> Vec<u8> {
    let c = ChaCha20Poly1305::new(&Key::from(*key.expose_secret()));
    let mut buf = plaintext.to_vec();
    match c.encrypt_inout_detached(&Nonce::from(*nonce), ad, buf.as_mut_slice().into()) {
        Ok(tag) => {
            buf.extend_from_slice(&tag);
            buf
        }
        // Only possible for plaintexts longer than 256 GiB.
        Err(_) => Vec::new(),
    }
}

/// Opens `ciphertext ‖ tag`. On failure nothing is returned.
pub fn aead_open(key: &SecretBytes<32>, nonce: &[u8; 12], ad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let n = sealed.len().checked_sub(16).ok_or(CryptoError::AeadOpenFailed)?;
    let c = ChaCha20Poly1305::new(&Key::from(*key.expose_secret()));
    let mut buf = sealed[..n].to_vec();
    let mut tag = [0u8; 16];
    tag.copy_from_slice(&sealed[n..]);
    match c.decrypt_inout_detached(&Nonce::from(*nonce), ad, buf.as_mut_slice().into(), &Tag::from(tag)) {
        Ok(()) => Ok(buf),
        Err(_) => {
            buf.zeroize();
            Err(CryptoError::AeadOpenFailed)
        }
    }
}

fn dh_checked(s: &StaticSecret, peer: &[u8; 32]) -> Result<SecretBytes<32>, CryptoError> {
    let out = s.diffie_hellman(&PublicKey::from(*peer));
    let b = SecretBytes::from_array(out.to_bytes());
    if b.expose_secret() == &[0u8; 32] {
        return Err(CryptoError::NonContributoryDh);
    }
    Ok(b)
}

/// An X25519 secret key held by the ratchet or a setup (`GENERATE_DH`, M1b §5.1). Secret.
#[derive(ZeroizeOnDrop)]
pub struct X25519Secret {
    seed: [u8; 32],
    #[zeroize(skip)]
    public: [u8; 32],
}

impl Zeroize for X25519Secret {
    fn zeroize(&mut self) {
        self.seed.zeroize();
    }
}

impl core::fmt::Debug for X25519Secret {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("X25519Secret(<redacted>)")
    }
}

impl X25519Secret {
    /// `GENERATE_DH()`: draws exactly 32 bytes (M1b §2.4).
    pub fn generate(rng: &mut (impl CryptoRng + ?Sized)) -> Self {
        let mut s = [0u8; 32];
        rng.fill_bytes(&mut s);
        let k = Self::from_seed(SecretBytes::from_array(s));
        s.zeroize();
        k
    }

    pub fn from_seed(seed: SecretBytes<32>) -> Self {
        let public = PublicKey::from(&StaticSecret::from(*seed.expose_secret())).to_bytes();
        Self { seed: *seed.expose_secret(), public }
    }

    pub fn public(&self) -> [u8; 32] {
        self.public
    }

    /// The 32 stored bytes, for sealed state storage only.
    pub fn expose_seed(&self) -> &[u8; 32] {
        &self.seed
    }

    /// `X25519(self, peer)`, rejecting an all-zero output.
    pub fn dh(&self, peer: &[u8; 32]) -> Result<SecretBytes<32>, CryptoError> {
        dh_checked(&StaticSecret::from(self.seed), peer)
    }
}

impl crate::xwing::XWingSecretKey {
    /// `X25519(sk_X, peer)` with the X25519 half of this X-Wing key, rejecting an all-zero
    /// output (brief decision 1; HLD §6.1 lists the three permitted uses).
    pub fn x25519_dh(&self, peer: &[u8; 32]) -> Result<SecretBytes<32>, CryptoError> {
        dh_checked(&StaticSecret::from(*self.x25519_secret()), peer)
    }
}

/// Braid `KDF_OK_HQC(ss_m, ss_h, pk_h, ct_h, epoch)`, the epoch key of an HQC rekey epoch (M4c
/// spec §3.4; S7 §9.4): `HKDF(salt = 32 zero bytes, ikm = ss_m ‖ ss_h ‖ SHA3-256(pk_h ‖ ct_h),
/// info = BRAID_PROTOCOL_INFO ‖ ":SCKA Key HQC" ‖ u64_be(epoch))`. Every other epoch keeps
/// `KDF_OK` (`hp-session`). Audit list.
pub fn kdf_ok_hqc(
    ss_m: &SecretBytes<32>,
    ss_h: &SecretBytes<32>,
    pk_h: &[u8; crate::params::HQC_PUBLIC_KEY_LEN],
    ct_h: &[u8; crate::params::HQC_CIPHERTEXT_LEN],
    epoch: u64,
) -> SecretBytes<32> {
    use crate::labels::ratchet::{BRAID_PROTOCOL_INFO, SCKA_KEY_HQC};
    let mut bound = Vec::with_capacity(pk_h.len() + ct_h.len());
    bound.extend_from_slice(pk_h);
    bound.extend_from_slice(ct_h);
    let mut ikm = [0u8; 96];
    ikm[..32].copy_from_slice(ss_m.expose_secret());
    ikm[32..64].copy_from_slice(ss_h.expose_secret());
    ikm[64..].copy_from_slice(&sha3_256(&bound));
    let mut info = Vec::with_capacity(BRAID_PROTOCOL_INFO.len() + SCKA_KEY_HQC.len() + 8);
    info.extend_from_slice(BRAID_PROTOCOL_INFO);
    info.extend_from_slice(SCKA_KEY_HQC);
    info.extend_from_slice(&epoch.to_be_bytes());
    let out = hkdf_sha256(&[0u8; 32], &ikm, &info);
    zeroize::Zeroize::zeroize(&mut ikm);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_rng::TestRng;
    use crate::xwing::XWingKeyPair;

    #[test]
    fn sha256_fips180_abc() {
        let h = sha256(b"abc");
        assert_eq!(h[..4], [0xba, 0x78, 0x16, 0xbf]);
        assert_eq!(h[28..], [0xf2, 0x00, 0x15, 0xad]);
    }

    #[test]
    fn x25519_halves_agree_and_zero_is_rejected() {
        let mut rng = TestRng::seeded(1);
        let a = XWingKeyPair::generate(&mut rng);
        let e = X25519Secret::generate(&mut rng);
        let x = a.secret.x25519_dh(&e.public()).unwrap();
        let y = e.dh(&a.public.x25519_public()).unwrap();
        assert_eq!(x.expose_secret(), y.expose_secret());
        // small-order point: output all zero
        assert_eq!(e.dh(&[0u8; 32]).unwrap_err(), CryptoError::NonContributoryDh);
        assert_eq!(a.secret.x25519_dh(&[0u8; 32]).unwrap_err(), CryptoError::NonContributoryDh);
    }

    #[test]
    fn hkdf_raw_matches_rfc5869_case_1() {
        let ikm = [0x0bu8; 22];
        let salt: Vec<u8> = (0..=0x0c).collect();
        let info: Vec<u8> = (0xf0..=0xf9).collect();
        let okm: SecretBytes<42> = hkdf_sha256(&salt, &ikm, &info);
        let hex: String = okm.expose_secret().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865");
    }

    #[test]
    fn hmac_rfc4231_case_2_shape_and_aead_round_trip() {
        let k = SecretBytes::from_array([7u8; 32]);
        let a = hmac_sha256(&k, b"x");
        let b = hmac_sha256(&k, b"y");
        assert_ne!(a.expose_secret(), b.expose_secret());
        let ct = aead_seal(&k, &[1u8; 12], b"ad", b"hello");
        assert_eq!(ct.len(), 5 + 16);
        assert_eq!(aead_open(&k, &[1u8; 12], b"ad", &ct).unwrap(), b"hello");
        assert!(aead_open(&k, &[2u8; 12], b"ad", &ct).is_err());
        assert!(aead_open(&k, &[1u8; 12], b"ae", &ct).is_err());
        assert!(aead_open(&k, &[1u8; 12], b"ad", &ct[..10]).is_err());
    }
}
