//! The derivations of groups (docs/spec/M5b-layouts.md §1, §2.2, §4): keys, tags, chains and
//! hashes. Pure functions of bytes; the layouts are in `hp-wire`, the rules in `hp-group`.
//!
//! **`group_secret` gives addresses only.** No content hangs on anything derived from it.

use zeroize::Zeroize;

use crate::aead::{RandomNonceAead, RANDOM_NONCE_OVERHEAD};
use crate::error::CryptoError;
use crate::kdf::{derive_key, hash, keyed_hash};
use crate::labels::{self, external, Label};
use crate::params::{AEAD_TAG_LEN, XNONCE_LEN};
use crate::secret::SecretBytes;
use crate::sig::{bound_message, Ed25519PublicKey, Ed25519Signature, Ed25519SigningKey, HybridSigningKey};

fn first<const N: usize>(h: &[u8; 32]) -> [u8; N] {
    const { assert!(N <= 32) };
    let mut o = [0u8; N];
    o.copy_from_slice(&h[..N]);
    o
}

/// `DERIVE(label, parts joined, N)`, for what isn't secret. The joined bytes are wiped all the same:
/// some of them hold a key.
fn open<const N: usize>(label: &Label, parts: &[&[u8]]) -> [u8; N] {
    *secret::<N>(label, parts).expose_secret()
}

fn secret<const N: usize>(label: &Label, parts: &[&[u8]]) -> SecretBytes<N> {
    // sized once, so that no growth leaves a copy behind
    let mut m = Vec::with_capacity(parts.iter().map(|p| p.len()).sum());
    for p in parts {
        m.extend_from_slice(p);
    }
    let out = derive_key::<N>(label, &m);
    m.zeroize();
    out
}

// ------------------------------------------------------------------------------- keys and tags

/// The 4 bytes by which a message names a group's secret.
pub fn secret_id(group_secret: &SecretBytes<32>) -> [u8; 4] {
    open(&labels::GROUP_SECRET_ID, &[group_secret.expose_secret()])
}

/// The first 8 bytes of a `group_id`: what a device message names its group by.
pub fn group_ref(group_id: &[u8; 32]) -> [u8; 8] {
    first(group_id)
}

/// A member's address key. Every member can work out everybody's; whoever has one alone gets to no
/// other.
pub fn inbox_key(group_secret: &SecretBytes<32>, account_id: &[u8; 32]) -> SecretBytes<32> {
    secret(&labels::GROUP_INBOX, &[group_secret.expose_secret(), account_id])
}

/// The key of a member's mailbox `i` (0, 1, 2) in a group.
pub fn mbox_key(inbox_key: &SecretBytes<32>, i: u8) -> SecretBytes<32> {
    secret(&labels::GROUP_MBOX, &[inbox_key.expose_secret(), &[i]])
}

/// The key of a group's door `s` (0, 1, 2).
pub fn door_sub(door_key: &SecretBytes<32>, s: u8) -> SecretBytes<32> {
    secret(&labels::GROUP_DOOR, &[door_key.expose_secret(), &[s]])
}

/// The key that seals a door's notice (§5.3).
pub fn door_seal_key(door_key: &SecretBytes<32>) -> SecretBytes<32> {
    secret(&labels::GROUP_DOOR_SEAL, &[door_key.expose_secret()])
}

/// The secret that two changes at the same moment make (spec §4). In whichever order they come.
pub fn merged_secret(a: &SecretBytes<32>, b: &SecretBytes<32>) -> SecretBytes<32> {
    let (x, y) = (a.expose_secret(), b.expose_secret());
    let (small, large) = if x <= y { (x, y) } else { (y, x) };
    secret(&labels::GROUP_MERGE, &[small, large])
}

/// What `RotateSecret` says of a secret or a door key.
pub fn secret_hash(k: &SecretBytes<32>) -> [u8; 32] {
    open(&labels::GROUP_SECRET_HASH, &[k.expose_secret()])
}

fn tag(key: &SecretBytes<32>, parts: &[&[u8]], epoch: u64) -> [u8; 8] {
    let mut m = Vec::with_capacity(4 + 16 + 8);
    for p in parts {
        m.extend_from_slice(p);
    }
    m.extend_from_slice(&epoch.to_be_bytes());
    first(&keyed_hash(key, &m))
}

/// A member's device tag in a group: `KEYED(inbox_key, "gdev" ‖ device_id ‖ u64(epoch))[0..8]`.
pub fn device_tag(inbox_key: &SecretBytes<32>, device_id: &[u8; 16], epoch: u64) -> [u8; 8] {
    tag(inbox_key, &[external::TAG_GDEV, device_id], epoch)
}

/// A member's mailbox tag in a group: `KEYED(mbox_key(i), "gmbx" ‖ u64(epoch))[0..8]`.
pub fn mailbox_tag(mbox_key: &SecretBytes<32>, epoch: u64) -> [u8; 8] {
    tag(mbox_key, &[external::TAG_GMBX], epoch)
}

/// A door's tag: `KEYED(door_sub(s), "gdor" ‖ u64(epoch))[0..8]`.
pub fn door_tag(door_sub: &SecretBytes<32>, epoch: u64) -> [u8; 8] {
    tag(door_sub, &[external::TAG_GDOR], epoch)
}

// ------------------------------------------------------------------------------------ messages

/// `message_id = DERIVE(GROUP_MESSAGE_ID, group_id ‖ account_id ‖ device_id ‖ content object, 8)`.
pub fn message_id(group_id: &[u8; 32], account_id: &[u8; 32], device_id: &[u8; 16], content: &[u8]) -> [u8; 8] {
    open(&labels::GROUP_MESSAGE_ID, &[group_id, account_id, device_id, content])
}

/// Key and nonce of the envelope with the chain key `ck`. Each chain key seals one envelope.
pub fn message_key(ck: &SecretBytes<32>) -> (SecretBytes<32>, [u8; 24]) {
    let k = secret::<56>(&labels::GROUP_MESSAGE, &[ck.expose_secret()]);
    let (a, b) = k.expose_secret().split_at(32);
    let (mut mk, mut nonce) = (SecretBytes::<32>::zero(), [0u8; 24]);
    mk.as_mut().copy_from_slice(a);
    nonce.copy_from_slice(b);
    (mk, nonce)
}

/// Seals what an envelope `0x17` carries: `out` is 16 B longer than `plain`. **The nonce comes with
/// the key** ([`message_key`]), so each chain key may seal one plaintext and never a second.
pub fn seal_message(mk: &SecretBytes<32>, nonce: &[u8; XNONCE_LEN], ad: &[u8], plain: &[u8], out: &mut [u8]) -> Result<(), CryptoError> {
    if out.len() != plain.len() + AEAD_TAG_LEN {
        return Err(CryptoError::InvalidLength);
    }
    let mut buf = vec![0u8; plain.len() + RANDOM_NONCE_OVERHEAD];
    aead(mk).seal_with_nonce(nonce, ad, plain, &mut buf)?;
    out.copy_from_slice(&buf[XNONCE_LEN..]);
    Ok(())
}

/// Opens it again. Nothing of it is anybody's before its signature holds ([`verify_message`]). On a
/// failure `out` is zeroed.
pub fn open_message(mk: &SecretBytes<32>, nonce: &[u8; XNONCE_LEN], ad: &[u8], sealed: &[u8], out: &mut [u8]) -> Result<(), CryptoError> {
    let mut buf = Vec::with_capacity(XNONCE_LEN + sealed.len());
    buf.extend_from_slice(nonce);
    buf.extend_from_slice(sealed);
    aead(mk).open(ad, &buf, out).map(|_| ())
}

fn aead(mk: &SecretBytes<32>) -> RandomNonceAead {
    let mut k = SecretBytes::<32>::zero();
    k.as_mut().copy_from_slice(mk.expose_secret());
    RandomNonceAead::new(k)
}

/// The next chain key. The one before is to be wiped once this is stored.
pub fn next_chain_key(ck: &SecretBytes<32>) -> SecretBytes<32> {
    secret(&labels::GROUP_CHAIN, &[ck.expose_secret()])
}

/// The hint of the envelope with number `n` of a chain.
pub fn hint(hint_key: &SecretBytes<32>, n: u32) -> [u8; 8] {
    open(&labels::GROUP_HINT, &[hint_key.expose_secret(), &n.to_be_bytes()])
}

/// `E`: an envelope `0x17` by what everybody has of it, so without its arc: `BLAKE3(0x17 ‖
/// envelope[5..400])[0..16]`. Give it these 396 bytes.
pub fn envelope_name(without_arc: &[u8; 396]) -> [u8; 16] {
    first(&hash(without_arc))
}

/// A device's place on the ring for the envelope `e`: `u16(BLAKE3(E ‖ account_id ‖ device_id)[0..2])`.
pub fn place(e: &[u8; 16], account_id: &[u8; 32], device_id: &[u8; 16]) -> u16 {
    let mut m = [0u8; 64];
    m[..16].copy_from_slice(e);
    m[16..48].copy_from_slice(account_id);
    m[48..].copy_from_slice(device_id);
    u16::from_be_bytes(first(&hash(&m)))
}

/// The key that a device tells another one for the acks of its copies: `DERIVE(GROUP_ACK, own ack
/// root ‖ group_id ‖ account_id ‖ device_id of that one, 32)`.
pub fn ack_key(ack_root: &SecretBytes<32>, group_id: &[u8; 32], sender_account: &[u8; 32], sender_device: &[u8; 16]) -> SecretBytes<32> {
    secret(&labels::GROUP_ACK, &[ack_root.expose_secret(), group_id, sender_account, sender_device])
}

/// `KEYED(ack_key, E)[0..16]`; from it `cover::ack_tag` and `ack_commit` as for every bundle.
pub fn ack_secret(ack_key: &SecretBytes<32>, e: &[u8; 16]) -> [u8; 16] {
    first(&keyed_hash(ack_key, e))
}

/// Signs an envelope `0x17`: Ed25519 over `u8(len(label)) ‖ label ‖ sign_pub ‖ ad ‖ rest`, M0 §4.1's
/// way, with `rest` the plaintext after the signature.
pub fn sign_message(key: &Ed25519SigningKey, ad: &[u8], rest: &[u8]) -> Ed25519Signature {
    let mut m = signable(&key.public_key(), ad, rest);
    let s = key.sign(&m);
    m.zeroize();
    s
}

pub fn verify_message(sign_pub: &Ed25519PublicKey, ad: &[u8], rest: &[u8], sig: &Ed25519Signature) -> Result<(), CryptoError> {
    let mut m = signable(sign_pub, ad, rest);
    let r = sign_pub.verify_strict(&m, sig);
    m.zeroize();
    r
}

fn signable(sign_pub: &Ed25519PublicKey, ad: &[u8], rest: &[u8]) -> Vec<u8> {
    // one buffer of the right size: `rest` is the message in the clear
    let mut msg = Vec::with_capacity(ad.len() + rest.len());
    msg.extend_from_slice(ad);
    msg.extend_from_slice(rest);
    let m = bound_message(&labels::SIG_GROUP_MESSAGE, sign_pub.as_bytes(), &msg);
    msg.zeroize();
    m
}

// ------------------------------------------------------------------------------------- the log

/// An operation's hash: all its fields before the key, then the hash of the key, and in a `Devices`
/// that is signed with the join key as well also the hash of that one. `Create`'s is the `group_id`.
///
/// The keys are in it so that nobody can sign another member's operation with a key of their own and
/// put that worthless copy in front of the real one (orch, 8217531303).
pub fn op_hash(before_key: &[u8], op_key_hash: &[u8; 32], join_key_hash: Option<&[u8; 32]>) -> [u8; 32] {
    open(&labels::GROUP_OP, &[before_key, op_key_hash, join_key_hash.map_or(&[], |j| &j[..])])
}

/// The hash by which a `Devices`, a `Hello` or an `Add` names a public key for operations (Ed25519 ‖
/// ML-DSA-65).
pub fn op_key_hash(key: &[u8; crate::params::HYBRID_PUBLIC_KEY_LEN]) -> [u8; 32] {
    open(&labels::GROUP_OP_KEY, &[key])
}

/// The pair that an adder makes for an account, from the seed that goes into its welcome.
pub fn join_key(join_seed: &SecretBytes<32>) -> HybridSigningKey {
    HybridSigningKey::from_seed(secret::<64>(&labels::GROUP_JOIN_KEY, &[join_seed.expose_secret()]))
}

/// A device in a cut-off. The salt is new in each operation, so nobody can choose a `device_id` that
/// looks like another member's.
pub fn cut_id(salt: &[u8; 8], account_id: &[u8; 32], device_id: &[u8; 16]) -> [u8; 8] {
    open(&labels::GROUP_CUT, &[salt, account_id, device_id])
}

/// `log`, over the heads in ascending order.
pub fn log_tag(group_id: &[u8; 32], heads: &[[u8; 32]]) -> [u8; 8] {
    let mut parts: Vec<&[u8]> = Vec::with_capacity(1 + heads.len());
    parts.push(group_id);
    parts.extend(heads.iter().map(|h| &h[..]));
    open(&labels::GROUP_LOG_TAG, &parts)
}

/// `state = DERIVE(GROUP_STATE, S, 8)`, `S` being `hp_wire::group_welcome::StateDigest`'s bytes.
pub fn state_hash(s: &[u8]) -> [u8; 8] {
    open(&labels::GROUP_STATE, &[s])
}

/// `state_tag = DERIVE(GROUP_STATE_TAG, log ‖ state, 8)`.
pub fn state_tag(log: &[u8; 8], state: &[u8; 8]) -> [u8; 8] {
    open(&labels::GROUP_STATE_TAG, &[log, state])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::labels::SIG_GROUP_JOIN;
    use crate::test_rng::TestRng;

    fn s(b: u8) -> SecretBytes<32> {
        SecretBytes::from_array([b; 32])
    }

    #[test]
    fn merging_does_not_ask_who_came_first() {
        assert_eq!(merged_secret(&s(1), &s(2)).expose_secret(), merged_secret(&s(2), &s(1)).expose_secret());
        assert_ne!(merged_secret(&s(1), &s(2)).expose_secret(), merged_secret(&s(1), &s(3)).expose_secret());
        // as bytes from the left, not as a little-endian number
        let (mut a, mut b) = ([0u8; 32], [0u8; 32]);
        a[0] = 1;
        b[31] = 2;
        let want = secret::<32>(&labels::GROUP_MERGE, &[&b, &a]);
        assert_eq!(merged_secret(&SecretBytes::from_array(a), &SecretBytes::from_array(b)).expose_secret(), want.expose_secret());
    }

    /// Every member's address, day, device and way is another tag, and one inbox key gives no other's.
    #[test]
    fn no_two_tags_are_alike() {
        let gs = s(7);
        let mut seen = std::collections::HashSet::new();
        for account in [[1u8; 32], [2; 32]] {
            let inbox = inbox_key(&gs, &account);
            for epoch in [20_000, 20_001] {
                for device in [[3u8; 16], [4; 16]] {
                    assert!(seen.insert(device_tag(&inbox, &device, epoch)));
                }
                for i in 0..3 {
                    assert!(seen.insert(mailbox_tag(&mbox_key(&inbox, i), epoch)));
                }
                assert!(seen.insert(mailbox_tag(&inbox, epoch)));
            }
        }
        for epoch in [20_000, 20_001] {
            for i in 0..3 {
                assert!(seen.insert(door_tag(&door_sub(&gs, i), epoch)));
            }
        }
    }

    #[test]
    fn an_envelopes_signature_holds_for_its_place_and_words_alone() {
        let key = Ed25519SigningKey::from_seed(&s(9));
        let sig = sign_message(&key, b"where and who", b"what");
        let pk = key.public_key();
        verify_message(&pk, b"where and who", b"what", &sig).unwrap();
        assert!(verify_message(&pk, b"where and wh0", b"what", &sig).is_err());
        assert!(verify_message(&pk, b"where and who", b"that", &sig).is_err());
        assert!(verify_message(&Ed25519SigningKey::from_seed(&s(8)).public_key(), b"where and who", b"what", &sig).is_err());
        // never the bare label before the data
        let bare = [labels::SIG_GROUP_MESSAGE.as_bytes(), b"where and who", b"what"].concat();
        assert!(pk.verify_strict(&bare, &sig).is_err());
    }

    #[test]
    fn a_join_key_is_its_seeds_and_signs_as_every_hybrid_key() {
        let (a, b) = (join_key(&s(5)), join_key(&s(5)));
        assert_eq!(a.verifying_key().as_bytes(), b.verifying_key().as_bytes());
        assert_ne!(op_key_hash(a.verifying_key().as_bytes()), op_key_hash(join_key(&s(6)).verifying_key().as_bytes()));
        let sig = a.sign(&SIG_GROUP_JOIN, &[1; 32], &mut TestRng::seeded(1)).unwrap();
        b.verifying_key().verify(&SIG_GROUP_JOIN, &[1; 32], &sig).unwrap();
        assert!(b.verifying_key().verify(&labels::SIG_GROUP_OP, &[1; 32], &sig).is_err());
    }

    /// The first 8 bytes of a chosen id say nothing about its place in a cut-off.
    #[test]
    fn a_cut_id_takes_the_whole_device_its_account_and_the_salt() {
        let (mut d, e) = ([1u8; 16], [1u8; 16]);
        d[15] = 2;
        assert_ne!(cut_id(&[0; 8], &[3; 32], &d), cut_id(&[0; 8], &[3; 32], &e));
        assert_ne!(cut_id(&[0; 8], &[3; 32], &e), cut_id(&[0; 8], &[4; 32], &e));
        assert_ne!(cut_id(&[0; 8], &[3; 32], &e), cut_id(&[1; 8], &[3; 32], &e));
    }

    /// A device chooses its own id, so the account goes in beside it: a device with the id of another
    /// member's has a place and an ack key of its own.
    #[test]
    fn a_device_with_anothers_id_is_not_that_device() {
        let e = [6; 16];
        assert_ne!(place(&e, &[1; 32], &[3; 16]), place(&e, &[2; 32], &[3; 16]));
        assert_ne!(ack_key(&s(1), &[7; 32], &[1; 32], &[3; 16]).expose_secret(), ack_key(&s(1), &[7; 32], &[2; 32], &[3; 16]).expose_secret());
        assert_ne!(cut_id(&[0; 8], &[1; 32], &[3; 16]), cut_id(&[0; 8], &[2; 32], &[3; 16]));
    }

    #[test]
    fn what_is_sealed_opens_under_its_key_nonce_and_place_alone() {
        let (mk, nonce) = message_key(&s(1));
        let mut sealed = [0u8; 21];
        seal_message(&mk, &nonce, b"ad", b"hello", &mut sealed).unwrap();
        let mut out = [0u8; 5];
        open_message(&mk, &nonce, b"ad", &sealed, &mut out).unwrap();
        assert_eq!(&out, b"hello");
        let (other, n2) = message_key(&s(2));
        for (k, n, ad) in [(&other, &nonce, &b"ad"[..]), (&mk, &n2, b"ad"), (&mk, &nonce, b"da")] {
            assert!(open_message(k, n, ad, &sealed, &mut out).is_err());
            assert_eq!(out, [0; 5]);
        }
        sealed[3] ^= 1;
        assert!(open_message(&mk, &nonce, b"ad", &sealed, &mut out).is_err());
        assert!(seal_message(&mk, &nonce, b"ad", b"hello", &mut [0; 20]).is_err());
    }

    #[test]
    fn a_chain_goes_one_way() {
        let c0 = s(1);
        let c1 = next_chain_key(&c0);
        let (k0, n0) = message_key(&c0);
        let (k1, n1) = message_key(&c1);
        assert_ne!(k0.expose_secret(), k1.expose_secret());
        assert_ne!(n0, n1);
        assert_ne!(k0.expose_secret(), c1.expose_secret());
        assert_ne!(hint(&s(2), 0), hint(&s(2), 1));
    }
}
