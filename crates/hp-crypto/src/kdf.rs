//! HKDF-SHA-256, BLAKE3 modes and tag derivation (spec §2.8, §2.9).

use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroize;

use crate::labels::{self, external, Label};
use crate::secret::SecretBytes;

/// HKDF-SHA-256 with the default salt (RFC 5869: HashLen zero bytes); Expand info is
/// `u8(len(label)) ‖ label ‖ info`. For use inside handshakes and ratchets only (HLD §4).
pub fn kdf<const N: usize>(label: &Label, ikm: &[u8], info: &[u8]) -> SecretBytes<N> {
    kdf_inner(label, None, ikm, info)
}

/// As [`kdf`], with an explicit salt (chaining-key handshakes).
pub fn kdf_salted<const N: usize>(label: &Label, salt: &[u8], ikm: &[u8], info: &[u8]) -> SecretBytes<N> {
    kdf_inner(label, Some(salt), ikm, info)
}

fn kdf_inner<const N: usize>(label: &Label, salt: Option<&[u8]>, ikm: &[u8], info: &[u8]) -> SecretBytes<N> {
    const { assert!(N > 0 && N <= 255 * 32, "HKDF-SHA-256 output must be 1..=8160 bytes") };
    let hk = Hkdf::<Sha256>::new(salt, ikm);
    let l = label.as_bytes();
    let mut out = SecretBytes::<N>::zero();
    // The length bound above makes `expand` infallible.
    let _ = hk.expand_multi_info(&[&[l.len() as u8], l, info], out.as_mut());
    out
}

/// BLAKE3 derive-key mode with the label as context, extended with the XOF for `N > 32`.
pub fn derive_key<const N: usize>(label: &Label, material: &[u8]) -> SecretBytes<N> {
    let mut h = blake3::Hasher::new_derive_key(label.as_str());
    h.update(material);
    let mut out = SecretBytes::<N>::zero();
    let mut xof = h.finalize_xof();
    xof.fill(out.as_mut());
    // the hasher's buffer holds the tail of `material`, and the reader the root chaining value:
    // both are wiped (the blake3 `zeroize` feature; not used in the postage loop)
    xof.zeroize();
    h.zeroize();
    out
}

/// BLAKE3 keyed hash. The output is not secret (tags, MACs).
/// BLAKE3 keyed hash in XOF mode: fills `out` with the output stream (M3 spec §2.4.3).
pub fn keyed_xof(key: &SecretBytes<32>, data: &[u8], out: &mut [u8]) {
    let mut h = blake3::Hasher::new_keyed(key.expose_secret());
    h.update(data);
    h.finalize_xof().fill(out);
}

pub fn keyed_hash(key: &SecretBytes<32>, data: &[u8]) -> [u8; 32] {
    *blake3::keyed_hash(key.expose_secret(), data).as_bytes()
}

/// BLAKE3 hash.
pub fn hash(data: &[u8]) -> [u8; 32] {
    *blake3::hash(data).as_bytes()
}

/// BLAKE3 hash over input given in parts; `finish` equals [`hash`] over the parts joined. For
/// long streams (the device-link state stream's `End` hash) without holding them whole. The
/// stream holds secrets, so the hasher's buffer and chaining values are wiped on drop.
#[derive(Default)]
pub struct StreamHash(blake3::Hasher);

impl Drop for StreamHash {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl core::fmt::Debug for StreamHash {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("StreamHash(..)")
    }
}

impl StreamHash {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn update(&mut self, data: &[u8]) {
        self.0.update(data);
    }

    /// The hash of everything so far; more parts may follow.
    pub fn finish(&self) -> [u8; 32] {
        *self.0.finalize().as_bytes()
    }
}

/// Tag kinds of ALGORITHMS §1.
#[derive(Clone, Copy, Debug)]
pub enum TagKind<'a> {
    /// Device tag; `ctx` is the 16-byte `device_id`.
    Device(&'a [u8; 16]),
    Mailbox,
    Group,
    /// Account tag, listened for by every device of the account (M2 approval C1).
    Account,
}

/// `BLAKE3_keyed(key, code ‖ ctx ‖ u64_be(epoch))[0..8]`, `epoch = unix_seconds / 86400`.
pub fn tag(key: &SecretBytes<32>, kind: TagKind<'_>, epoch: u64) -> [u8; 8] {
    let mut h = blake3::Hasher::new_keyed(key.expose_secret());
    match kind {
        TagKind::Device(id) => {
            h.update(external::TAG_DEV);
            h.update(id);
        }
        TagKind::Mailbox => {
            h.update(external::TAG_MBOX);
        }
        TagKind::Group => {
            h.update(external::TAG_GRP);
        }
        TagKind::Account => {
            h.update(external::TAG_ACCT);
        }
    }
    h.update(&epoch.to_be_bytes());
    first8(h.finalize().as_bytes())
}

fn first8(b: &[u8; 32]) -> [u8; 8] {
    let mut t = [0u8; 8];
    t.copy_from_slice(&b[..8]);
    t
}

/// `invite_tag = derive_key("hushpeer/v1/invite/tag", invite_seed)[0..8]` (HLD §5.3).
pub fn invite_tag(seed: &SecretBytes<32>) -> [u8; 8] {
    first8(derive_key::<32>(&labels::INVITE_TAG, seed.expose_secret()).expose_secret())
}

/// `reply_tag = derive_key("hushpeer/v1/invite/reply", reply_key)[0..8]` (M1a §6.6): the tag of the
/// answer to a contact request, from the key that the request carries.
pub fn reply_tag(reply_key: &SecretBytes<32>) -> [u8; 8] {
    first8(derive_key::<32>(&labels::INVITE_REPLY, reply_key.expose_secret()).expose_secret())
}
