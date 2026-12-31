//! The cover of an envelope in a bundle (M1b §6.7), and the ack tag, which goes with the bundle's
//! first tag in the same way. Whoever doesn't have the secret behind that tag sees random bytes.

use subtle::ConstantTimeEq;
use zeroize::Zeroize;

use crate::kdf::{derive_key, hash};
use crate::labels::{ENVELOPE_COVER, SESSION_ACK_TAG};
use crate::secret::SecretBytes;

const NONCE: usize = 8;
const ENVELOPE: usize = 400;
const COVERED: usize = NONCE + ENVELOPE;

/// What kind of tag slot 0 of a bundle with an envelope is (M1b §6.7). There is no other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum CoverKind {
    /// Secret: the account's `tag_key`; `ctx` = the `device_id`; the tag's epoch.
    Device = 1,
    /// The same secret and epoch; `ctx` zero.
    Account = 2,
    /// Secret: the invite's seed; no `ctx` and no epoch.
    Invite = 3,
    /// Secret: the request's `reply_key` (M1a §6.6).
    Reply = 4,
    /// The LAN tag of an invite bundle. Secret: the invite's seed.
    Lan = 5,
    /// A member's device tag in a group (M5b layouts §1). Secret: the member's `inbox_key`; `ctx` = the
    /// `device_id`; the tag's epoch.
    Group = 6,
    /// A tag of a group's door. Secret: `door_sub(s)`; `ctx` zero; the tag's epoch.
    Door = 7,
}

/// The two keys of one tag's cover.
pub struct CoverKey {
    k_s: SecretBytes<32>,
    k_e: SecretBytes<32>,
}

impl CoverKey {
    /// `K = DERIVE(ENVELOPE_COVER, u8(kind) ‖ secret ‖ ctx ‖ u64(epoch), 64)`.
    pub fn derive(kind: CoverKind, secret: &SecretBytes<32>, ctx: &[u8; 16], epoch: u64) -> Self {
        let mut m = [0u8; 1 + 32 + 16 + 8];
        m[0] = kind as u8;
        m[1..33].copy_from_slice(secret.expose_secret());
        m[33..49].copy_from_slice(ctx);
        m[49..].copy_from_slice(&epoch.to_be_bytes());
        let k = derive_key::<64>(&ENVELOPE_COVER, &m);
        m.zeroize();
        Self::from_bytes(&k)
    }

    /// A device tag's: `tag_key`, the device and the tag's epoch.
    pub fn device(tag_key: &SecretBytes<32>, device_id: &[u8; 16], epoch: u64) -> Self {
        Self::derive(CoverKind::Device, tag_key, device_id, epoch)
    }

    /// An account tag's.
    pub fn account(tag_key: &SecretBytes<32>, epoch: u64) -> Self {
        Self::derive(CoverKind::Account, tag_key, &[0; 16], epoch)
    }

    /// That of a member's device tag in a group.
    pub fn group(inbox_key: &SecretBytes<32>, device_id: &[u8; 16], epoch: u64) -> Self {
        Self::derive(CoverKind::Group, inbox_key, device_id, epoch)
    }

    /// That of a door's tag.
    pub fn door(door_sub: &SecretBytes<32>, epoch: u64) -> Self {
        Self::derive(CoverKind::Door, door_sub, &[0; 16], epoch)
    }

    /// The one of a tag without a day: an invite's, a reply tag's or a LAN tag's.
    pub fn undated(kind: CoverKind, secret: &SecretBytes<32>) -> Self {
        Self::derive(kind, secret, &[0; 16], 0)
    }

    /// `k_s ‖ k_e`, for the rows kept of an old own set.
    pub fn to_bytes(&self) -> SecretBytes<64> {
        let mut b = SecretBytes::<64>::zero();
        let o: &mut [u8] = b.as_mut();
        o[..32].copy_from_slice(self.k_s.expose_secret());
        o[32..].copy_from_slice(self.k_e.expose_secret());
        b
    }

    pub fn from_bytes(b: &SecretBytes<64>) -> Self {
        let (mut k_s, mut k_e) = (SecretBytes::<32>::zero(), SecretBytes::<32>::zero());
        k_s.as_mut().copy_from_slice(&b.expose_secret()[..32]);
        k_e.as_mut().copy_from_slice(&b.expose_secret()[32..]);
        Self { k_s, k_e }
    }

    /// `s = BLAKE3_keyed(k_s, tags ‖ envelope)[0..8]`.
    fn nonce(&self, tags: &[[u8; 8]; 5], envelope: &[u8; ENVELOPE]) -> [u8; NONCE] {
        let mut h = blake3::Hasher::new_keyed(self.k_s.expose_secret());
        for t in tags {
            h.update(t);
        }
        h.update(envelope);
        let mut s = [0u8; NONCE];
        s.copy_from_slice(&h.finalize().as_bytes()[..NONCE]);
        h.zeroize();
        s
    }

    fn mask(&self, s: &[u8; NONCE], b: &mut [u8]) {
        let mut stream = [0u8; ENVELOPE];
        crate::kdf::keyed_xof(&self.k_e, s, &mut stream);
        for (x, y) in b.iter_mut().zip(stream) {
            *x ^= y;
        }
        stream.zeroize();
    }

    /// The payload of a bundle with these five tags, `ack_commit` included: `s ‖ covered envelope`.
    pub fn cover(&self, tags: &[[u8; 8]; 5], envelope: &[u8; ENVELOPE]) -> [u8; COVERED] {
        let s = self.nonce(tags, envelope);
        let mut out = [0u8; COVERED];
        out[..NONCE].copy_from_slice(&s);
        out[NONCE..].copy_from_slice(envelope);
        self.mask(&s, &mut out[NONCE..]);
        out
    }

    /// The envelope under the cover, or `None` if the payload wasn't made with this key for these
    /// tags. Compared in constant time.
    pub fn uncover(&self, tags: &[[u8; 8]; 5], payload: &[u8; COVERED]) -> Option<[u8; ENVELOPE]> {
        let (mut s, mut e) = ([0u8; NONCE], [0u8; ENVELOPE]);
        s.copy_from_slice(&payload[..NONCE]);
        e.copy_from_slice(&payload[NONCE..]);
        self.mask(&s, &mut e);
        bool::from(self.nonce(tags, &e).ct_eq(&s)).then_some(e)
    }
}

/// What goes round as the routing ack of a bundle (M1b §6.7): `DERIVE(SESSION_ACK_TAG, ack_secret ‖
/// slot 0, 16)`. The `ack_secret` itself never leaves the two ends, so copies of one envelope under
/// two days' tags have nothing in common.
pub fn ack_tag(ack_secret: &[u8; 16], slot0: &[u8; 8]) -> [u8; 16] {
    let mut m = [0u8; 24];
    m[..16].copy_from_slice(ack_secret);
    m[16..].copy_from_slice(slot0);
    let t = *derive_key::<16>(&SESSION_ACK_TAG, &m).expose_secret();
    m.zeroize();
    t
}

/// Slot 4 of a bundle: `BLAKE3(ack_t)[0..8]`.
pub fn ack_commit(ack_t: &[u8; 16]) -> [u8; 8] {
    let mut c = [0u8; 8];
    c.copy_from_slice(&hash(ack_t)[..8]);
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_key_and_tags_take_the_cover_off() {
        let secret = SecretBytes::from_array([7; 32]);
        let k = CoverKey::device(&secret, &[1; 16], 20_446);
        let tags: [[u8; 8]; 5] = core::array::from_fn(|i| [i as u8; 8]);
        let env: [u8; 400] = core::array::from_fn(|i| i as u8);
        let p = k.cover(&tags, &env);
        assert_eq!(k.uncover(&tags, &p), Some(env));
        assert_eq!(CoverKey::from_bytes(&k.to_bytes()).uncover(&tags, &p), Some(env));
        // every tag counts, the ack's too, and every byte
        for i in 0..5 {
            let mut t = tags;
            t[i][7] ^= 1;
            assert_eq!(k.uncover(&t, &p), None, "slot {i}");
            assert_ne!(k.cover(&t, &env)[..], p[..]);
        }
        for i in 0..408 {
            let mut q = p;
            q[i] ^= 0x10;
            assert_eq!(k.uncover(&tags, &q), None, "byte {i}");
        }
        for other in [
            CoverKey::device(&secret, &[2; 16], 20_446),
            CoverKey::device(&secret, &[1; 16], 20_447),
            CoverKey::account(&secret, 20_446),
            CoverKey::undated(CoverKind::Invite, &secret),
            CoverKey::undated(CoverKind::Reply, &secret),
            CoverKey::undated(CoverKind::Lan, &secret),
        ] {
            assert_eq!(other.uncover(&tags, &p), None);
        }
    }

    #[test]
    fn an_ack_differs_from_tag_to_tag() {
        let (a, b) = (ack_tag(&[9; 16], &[1; 8]), ack_tag(&[9; 16], &[2; 8]));
        assert_ne!(a, b);
        assert_ne!(ack_commit(&a), ack_commit(&b));
        assert_eq!(a, ack_tag(&[9; 16], &[1; 8]));
    }
}
