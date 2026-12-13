//! AEAD (spec §2.7). Two key types so a counter-nonce key can never be used with random nonces.

use chacha20poly1305::aead::{AeadInOut, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce, Tag, XChaCha20Poly1305, XNonce};
use rand_core::CryptoRng;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::error::CryptoError;
use crate::params::{AEAD_KEY_LEN, AEAD_TAG_LEN, XNONCE_LEN};
use crate::secret::SecretBytes;

/// ChaCha20-Poly1305 (RFC 8439) with counter nonces `prefix ‖ u64_be(counter)`; the prefix is
/// `[0; 4]` unless made with [`CounterAead::with_prefix`]. Secret.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct CounterAead {
    key: SecretBytes<AEAD_KEY_LEN>,
    next: u64,
    prefix: [u8; 4],
}

impl core::fmt::Debug for CounterAead {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "CounterAead(next {}, <redacted>)", self.next)
    }
}

fn counter_nonce(prefix: [u8; 4], n: u64) -> Nonce {
    let mut b = [0u8; 12];
    b[..4].copy_from_slice(&prefix);
    b[4..].copy_from_slice(&n.to_be_bytes());
    Nonce::from(b)
}

impl CounterAead {
    pub fn new(key: SecretBytes<AEAD_KEY_LEN>) -> Self {
        Self::with_prefix(key, [0; 4])
    }

    /// A key whose nonces start with `prefix`, such as the device link's `dir ‖ 0x000000` (M5a
    /// §7.2). Each key has one fixed prefix, so its nonces never repeat while the counter does not.
    pub fn with_prefix(key: SecretBytes<AEAD_KEY_LEN>, prefix: [u8; 4]) -> Self {
        Self { key, next: 0, prefix }
    }

    fn cipher(&self) -> ChaCha20Poly1305 {
        ChaCha20Poly1305::new(&Key::from(*self.key.expose_secret()))
    }

    /// The counter the next `seal` will use.
    pub fn next_counter(&self) -> u64 {
        self.next
    }

    /// Encrypts `buf` in place and returns the counter used and the tag. Refuses at `u64::MAX`;
    /// the counter never wraps.
    pub fn seal(&mut self, aad: &[u8], buf: &mut [u8]) -> Result<(u64, [u8; AEAD_TAG_LEN]), CryptoError> {
        let n = self.next;
        if n == u64::MAX {
            return Err(CryptoError::CounterExhausted);
        }
        let tag = self
            .cipher()
            .encrypt_inout_detached(&counter_nonce(self.prefix, n), aad, buf.into())
            .map_err(|_| CryptoError::InvalidLength)?;
        self.next = n + 1;
        Ok((n, tag.into()))
    }

    /// Decrypts `buf` in place. On failure `buf` is zeroed.
    pub fn open(&self, counter: u64, aad: &[u8], buf: &mut [u8], tag: &[u8; AEAD_TAG_LEN]) -> Result<(), CryptoError> {
        let r = self
            .cipher()
            .decrypt_inout_detached(&counter_nonce(self.prefix, counter), aad, (&mut *buf).into(), &Tag::from(*tag));
        if r.is_err() {
            buf.zeroize();
            return Err(CryptoError::AeadOpenFailed);
        }
        Ok(())
    }
}

/// XChaCha20-Poly1305 with a fresh random 24-byte nonce per message. Secret.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct RandomNonceAead {
    key: SecretBytes<AEAD_KEY_LEN>,
}

impl core::fmt::Debug for RandomNonceAead {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("RandomNonceAead(<redacted>)")
    }
}

/// Bytes added by [`RandomNonceAead::seal`]: nonce and tag.
pub const RANDOM_NONCE_OVERHEAD: usize = XNONCE_LEN + AEAD_TAG_LEN;

impl RandomNonceAead {
    pub fn new(key: SecretBytes<AEAD_KEY_LEN>) -> Self {
        Self { key }
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new(&Key::from(*self.key.expose_secret()))
    }

    /// `out = nonce (24) ‖ ciphertext ‖ tag (16)`; `out.len()` must be `plaintext.len() + 40`.
    pub fn seal<R: CryptoRng + ?Sized>(&self, rng: &mut R, aad: &[u8], plaintext: &[u8], out: &mut [u8]) -> Result<usize, CryptoError> {
        let mut nonce = [0u8; XNONCE_LEN];
        rng.fill_bytes(&mut nonce);
        self.seal_with_nonce(&nonce, aad, plaintext, out)
    }

    pub(crate) fn seal_with_nonce(&self, nonce: &[u8; XNONCE_LEN], aad: &[u8], plaintext: &[u8], out: &mut [u8]) -> Result<usize, CryptoError> {
        if out.len() != plaintext.len() + RANDOM_NONCE_OVERHEAD {
            return Err(CryptoError::InvalidLength);
        }
        let (n, rest) = out.split_at_mut(XNONCE_LEN);
        let (body, tag_out) = rest.split_at_mut(plaintext.len());
        n.copy_from_slice(nonce);
        body.copy_from_slice(plaintext);
        let tag = self
            .cipher()
            .encrypt_inout_detached(&XNonce::from(*nonce), aad, body.into())
            .map_err(|_| CryptoError::InvalidLength)?;
        tag_out.copy_from_slice(&tag);
        Ok(out.len())
    }

    /// Opens `nonce ‖ ciphertext ‖ tag` into `out` (`sealed.len() - 40` bytes). On failure
    /// `out` is zeroed.
    pub fn open(&self, aad: &[u8], sealed: &[u8], out: &mut [u8]) -> Result<usize, CryptoError> {
        if sealed.len() < RANDOM_NONCE_OVERHEAD || out.len() != sealed.len() - RANDOM_NONCE_OVERHEAD {
            return Err(CryptoError::InvalidLength);
        }
        let (n, rest) = sealed.split_at(XNONCE_LEN);
        let (ct, tag) = rest.split_at(out.len());
        let mut nonce = [0u8; XNONCE_LEN];
        nonce.copy_from_slice(n);
        let mut t = [0u8; AEAD_TAG_LEN];
        t.copy_from_slice(tag);
        out.copy_from_slice(ct);
        let r = self
            .cipher()
            .decrypt_inout_detached(&XNonce::from(nonce), aad, (&mut *out).into(), &Tag::from(t));
        if r.is_err() {
            out.zeroize();
            return Err(CryptoError::AeadOpenFailed);
        }
        Ok(out.len())
    }
}
