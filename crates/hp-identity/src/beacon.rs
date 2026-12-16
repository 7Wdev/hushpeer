//! The account beacon, the manifest object and the reintroduction notice (M5a §6.3), pure.
//!
//! - [`seal_beacon`], [`open_beacon`]: the BEP-44 value, under
//!   `derive_key(IDENTITY_BEACON_SEAL, addr_key ‖ epoch_be8)` with a fresh nonce.
//! - [`beacon_signer`], [`beacon_lookup_key`]: the epoch's blinded `BK`, as presence blinds a
//!   device key, so only holders of the address key set can find the item.
//! - [`seal_object`], [`object_tag`], [`check_object`]: the manifest object under a random
//!   `object_key`, and the three checks of "Checking an object".
//! - [`reintro_secret`], [`seal_notice`], [`open_notice`]: the per-pair secret and the notice.
//!
//! Nothing here touches the network or the store. Layouts are `hp_wire::beacon`.

use hp_crypto::{derive_key, hash, keyed_hash, labels, BlindedSigningKey, BlindingFactor, Ed25519PublicKey, Ed25519SigningKey, RandomNonceAead, SecretBytes};
use hp_wire::backup::BackupPiece;
use hp_wire::beacon::{
    beacon_ad, manifest_object_ad, reintro_notice_ad, AccountBeacon, AccountBeaconSealed, ManifestObject, ManifestObjectSealed, ObjectRef, ReintroNotice,
    ReintroNoticePlain,
};
use hp_wire::consts::{BEACON_SEALED_LEN, BEACON_VALUE_LEN, PRESENCE_EPOCH, PREKEY_RECORD_LEN, REINTRO_NOTICE_LEN, REINTRO_NOTICE_PLAIN_LEN, XNONCE_LEN};
use hp_wire::{Manifest, PrekeyRecord, SecretKey32};
use rand_core::CryptoRng;
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, Zeroizing};

use crate::aks::beacon_key_seed;
use crate::error::{IdentityError, Result};
use crate::manifest::verify_manifest;
use crate::prekey::verify_prekey;

/// The beacon epoch of `unix_s`: the presence epoch (`PRESENCE_EPOCH`, 6 h).
pub fn beacon_epoch(unix_s: u64) -> u64 {
    unix_s / PRESENCE_EPOCH.as_secs()
}

fn secret(k: &SecretKey32) -> SecretBytes<32> {
    SecretBytes::from_array(*k.expose_secret())
}

fn beacon_seal_key(addr_key: &SecretKey32, epoch: u64) -> SecretBytes<32> {
    let mut m = [0u8; 40];
    m[..32].copy_from_slice(addr_key.expose_secret());
    m[32..].copy_from_slice(&epoch.to_be_bytes());
    let k = derive_key::<32>(&labels::IDENTITY_BEACON_SEAL, &m);
    m.zeroize();
    k
}

// ---------------------------------------------------------------------------------- beacon

/// The sealed beacon for `epoch` (552 B, the BEP-44 value), with a fresh random nonce.
pub fn seal_beacon(b: &AccountBeacon, addr_key: &SecretKey32, epoch: u64, rng: &mut dyn CryptoRng) -> Result<[u8; BEACON_SEALED_LEN]> {
    let plain = b.encode()?;
    let mut out = [0u8; BEACON_SEALED_LEN];
    RandomNonceAead::new(beacon_seal_key(addr_key, epoch))
        .seal(rng, &beacon_ad(epoch), &plain, &mut out)
        .map_err(|_| IdentityError::Corrupt("beacon seal"))?;
    Ok(out)
}

/// Opens a beacon found for `epoch`. A value for another key or epoch, or a tampered one, is
/// [`IdentityError::NotOpened`].
pub fn open_beacon(bytes: &[u8], addr_key: &SecretKey32, epoch: u64) -> Result<AccountBeacon> {
    AccountBeaconSealed::decode(bytes)?;
    let mut plain = Zeroizing::new([0u8; BEACON_VALUE_LEN]);
    RandomNonceAead::new(beacon_seal_key(addr_key, epoch))
        .open(&beacon_ad(epoch), bytes, plain.as_mut_slice())
        .map_err(|_| IdentityError::NotOpened)?;
    Ok(AccountBeacon::decode(plain.as_slice())?)
}

/// R's signer for the epoch's BEP-44 item: `BK` blinded with
/// `h = H(IDENTITY_BEACON_BLIND ‖ addr_key ‖ BK_pub ‖ epoch)`.
pub fn beacon_signer(beacon_seed: &SecretKey32, addr_key: &SecretKey32, epoch: u64) -> BlindedSigningKey {
    let bk = Ed25519SigningKey::from_seed(&beacon_key_seed(beacon_seed));
    let h = BlindingFactor::derive_beacon(&secret(addr_key), &bk.public_key(), epoch);
    bk.blind(&h)
}

/// A contact's lookup key for the epoch's item: `h · BK_pub`, from the address key set.
pub fn beacon_lookup_key(beacon_pub: &[u8; 32], addr_key: &SecretKey32, epoch: u64) -> Result<Ed25519PublicKey> {
    let pk = Ed25519PublicKey::from_bytes(*beacon_pub);
    let h = BlindingFactor::derive_beacon(&secret(addr_key), &pk, epoch);
    pk.blind(&h).map_err(|_| IdentityError::BadKey)
}

// ------------------------------------------------------------------------- manifest object

/// A sealed manifest object and the reference that finds and opens it.
#[derive(Debug)]
pub struct SealedObject {
    /// `nonce ‖ ct`, what the pieces are cut from.
    pub sealed: ManifestObjectSealed,
    pub object: ObjectRef,
}

impl SealedObject {
    /// The pieces to cache, piece `i` under [`object_tag`]`(object_key, i)`.
    pub fn pieces(&self) -> Result<Vec<BackupPiece>> {
        Ok(self.sealed.pieces()?)
    }
}

/// Seals `obj` under a new random `object_key`; the `ObjectRef` carries BLAKE3 of the sealed
/// bytes and the piece count.
pub fn seal_object(obj: &ManifestObject, account_id: &[u8; 32], rng: &mut dyn CryptoRng) -> Result<SealedObject> {
    let plain = Zeroizing::new(obj.encode()?);
    let key = loop {
        let k = SecretBytes::<32>::random(rng);
        // a zero key is refused by the `ObjectRef` layout; drawing one has probability 2^-256
        if k.expose_secret() != &[0u8; 32] {
            break k;
        }
    };
    let object_key = SecretKey32::from_bytes(*key.expose_secret());
    let mut out = vec![0u8; plain.len() + XNONCE_LEN + hp_wire::consts::AEAD_TAG_LEN];
    RandomNonceAead::new(key)
        .seal(rng, &manifest_object_ad(account_id), &plain, &mut out)
        .map_err(|_| IdentityError::Corrupt("object seal"))?;
    let sealed = ManifestObjectSealed::decode(&out)?;
    let piece_count = u8::try_from(ManifestObjectSealed::piece_count(out.len())).map_err(|_| IdentityError::Corrupt("object pieces"))?;
    Ok(SealedObject { sealed, object: ObjectRef { object_key, object_hash: hash(&out), piece_count } })
}

/// `object_tag(i) = keyed_hash(derive_key(IDENTITY_MANIFEST_OBJECT, object_key), u8(i))[..8]`.
pub fn object_tag(object_key: &SecretKey32, index: u8) -> [u8; 8] {
    let k = derive_key::<32>(&labels::IDENTITY_MANIFEST_OBJECT, object_key.expose_secret());
    let mut t = [0u8; 8];
    t.copy_from_slice(&keyed_hash(&k, &[index])[..8]);
    t
}

/// Whether a beacon's or a notice's `manifest_version` is worth a fetch: only one above the
/// stored manifest's. A lower or equal one is ignored, so a stale beacon or a replayed notice
/// cannot roll a contact back; [`check_object`] refuses such an object again on its own version.
pub fn newer_than_stored(claimed: u64, stored: Option<u64>) -> bool {
    stored.is_none_or(|s| claimed > s)
}

/// Whether a beacon's or a notice's object is worth a fetch: a newer `manifest_version`
/// ([`newer_than_stored`]), or the stored version with an `object_hash` other than the last
/// object fetched for it. The object is remade when a prekey record rotates, with the same
/// manifest, so a contact holding an old record still gets the fresh one while that device is off
/// (Stand-in's review of step 3). [`check_object`] then takes the object only if its manifest
/// bytes are the stored ones, and the caller keeps only the newer prekey records. *Provisional,
/// for orch*: a replayed older object at the stored version costs one fetch, after which its
/// hash is the last one fetched.
pub fn worth_a_fetch(claimed: u64, object_hash: &[u8; 32], stored: Option<(u64, &[u8; 32])>) -> bool {
    match stored {
        None => true,
        Some((v, last)) => claimed > v || (claimed == v && !bool::from(object_hash.ct_eq(last))),
    }
}

/// An object that passed every check: the manifest (with its exact bytes, to store) and one
/// verified prekey record per device, in manifest order. `same_manifest` is set when the
/// manifest is the stored one, byte for byte: the caller then stores nothing of the manifest
/// and only the prekey records newer than its stored ones (M1a §5.4, `PrekeyOutcome::Store`).
#[derive(Debug)]
pub struct CheckedObject {
    pub manifest: Manifest,
    pub manifest_bytes: Vec<u8>,
    pub prekeys: Vec<(PrekeyRecord, Vec<u8>)>,
    pub same_manifest: bool,
}

/// Checks a fetched object (M5a §6.3, "Checking an object"), contacts and R alike:
///
/// 1. BLAKE3 of `sealed` equals the `ObjectRef`'s hash (in constant time), and it opens under
///    `object_key` with the account's associated data;
/// 2. the manifest verifies by M1a §5.2 for `account_id`, and its version is above the stored
///    one (`None` for R's pull), or equal with exactly the stored manifest bytes (a prekey
///    update, `same_manifest`);
/// 3. each prekey record is signed by its device in that manifest (M1a §5.4).
///
/// Any failure discards the whole object; the caller keeps its stored manifest.
pub fn check_object(sealed: &[u8], r: &ObjectRef, account_id: &[u8; 32], stored: Option<(u64, &[u8])>, now_s: u64) -> Result<CheckedObject> {
    if !bool::from(hash(sealed).ct_eq(&r.object_hash)) {
        return Err(IdentityError::NotOpened);
    }
    let s = ManifestObjectSealed::decode(sealed)?;
    if ManifestObjectSealed::piece_count(sealed.len()) != usize::from(r.piece_count) {
        return Err(IdentityError::NotOpened);
    }
    let mut plain = Zeroizing::new(vec![0u8; s.ct.len() - hp_wire::consts::AEAD_TAG_LEN]);
    RandomNonceAead::new(secret(&r.object_key))
        .open(&manifest_object_ad(account_id), sealed, &mut plain)
        .map_err(|_| IdentityError::NotOpened)?;
    // layout: ver (1) ‖ manifest_len (4) ‖ manifest ‖ count (1) ‖ (len (4) ‖ record) × count;
    // decode checks it in full, then the exact bytes are taken from their offsets
    let obj = ManifestObject::decode(&plain)?;
    let mlen = obj.manifest.encode()?.len();
    let mbytes = plain.get(5..5 + mlen).ok_or(IdentityError::Corrupt("object layout"))?.to_vec();
    let manifest = verify_manifest(&mbytes, Some(account_id))?;
    let mut same_manifest = false;
    if let Some((v, stored_bytes)) = stored {
        if manifest.version == v && mbytes == stored_bytes {
            same_manifest = true;
        } else if manifest.version <= v {
            return Err(IdentityError::StaleVersion { stored: v });
        }
    }
    let mut prekeys = Vec::with_capacity(obj.prekeys.len());
    let mut at = 5 + mlen + 1;
    for _ in &obj.prekeys {
        let b = plain.get(at + 4..at + 4 + PREKEY_RECORD_LEN).ok_or(IdentityError::Corrupt("object layout"))?;
        let (rec, _) = verify_prekey(b, &manifest, None, now_s)?;
        prekeys.push((rec, b.to_vec()));
        at += 4 + PREKEY_RECORD_LEN;
    }
    Ok(CheckedObject { manifest, manifest_bytes: mbytes, prekeys, same_manifest })
}

/// [`check_object`] on fetched pieces, joined by `ManifestObjectSealed::from_pieces`.
pub fn check_object_pieces(pieces: &[BackupPiece], r: &ObjectRef, account_id: &[u8; 32], stored: Option<(u64, &[u8])>, now_s: u64) -> Result<CheckedObject> {
    let s = ManifestObjectSealed::from_pieces(pieces, r.piece_count)?;
    check_object(&s.encode()?, r, account_id, stored, now_s)
}

// --------------------------------------------------------------------------- reintro notice

/// `reintro_secret = derive_key(REINTRO_SECRET, S ‖ TH)`, from the setup of the contact request
/// that created the contact (its 128 B output `S` and transcript hash `TH`, M1b §3.2 step 9).
pub fn reintro_secret(s: &SecretBytes<128>, th: &[u8; 32]) -> SecretKey32 {
    let mut m = Zeroizing::new([0u8; 160]);
    m[..128].copy_from_slice(s.expose_secret());
    m[128..].copy_from_slice(th);
    SecretKey32::from_bytes(*derive_key::<32>(&labels::IDENTITY_REINTRO_SECRET, m.as_slice()).expose_secret())
}

fn notice_key(reintro_secret: &SecretKey32) -> SecretBytes<32> {
    derive_key(&labels::IDENTITY_REINTRODUCE, reintro_secret.expose_secret())
}

/// R's notice to one contact, under `derive_key(REINTRODUCE, reintro_secret)` with a fresh
/// random nonce and the associated data binding both accounts.
pub fn seal_notice(plain: &ReintroNoticePlain, reintro_secret: &SecretKey32, sender: &[u8; 32], recipient: &[u8; 32], rng: &mut dyn CryptoRng) -> Result<ReintroNotice> {
    let p = plain.encode()?;
    let mut out = [0u8; REINTRO_NOTICE_LEN - 2];
    RandomNonceAead::new(notice_key(reintro_secret))
        .seal(rng, &reintro_notice_ad(sender, recipient), &p, &mut out)
        .map_err(|_| IdentityError::Corrupt("notice seal"))?;
    let mut b = Vec::with_capacity(REINTRO_NOTICE_LEN);
    b.extend_from_slice(&[hp_wire::consts::SUITE_V2, hp_wire::beacon::REINTRO_NOTICE_VERSION]);
    b.extend_from_slice(&out);
    Ok(ReintroNotice::decode(&b)?)
}

/// Opens a notice from `sender` to `recipient` (this account). A notice for another pair, a
/// reflected one or a tampered one is [`IdentityError::NotOpened`].
pub fn open_notice(n: &ReintroNotice, reintro_secret: &SecretKey32, sender: &[u8; 32], recipient: &[u8; 32]) -> Result<ReintroNoticePlain> {
    let enc = n.encode();
    let mut p = Zeroizing::new([0u8; REINTRO_NOTICE_PLAIN_LEN]);
    RandomNonceAead::new(notice_key(reintro_secret))
        .open(&reintro_notice_ad(sender, recipient), enc.get(2..).ok_or(IdentityError::NotOpened)?, p.as_mut_slice())
        .map_err(|_| IdentityError::NotOpened)?;
    Ok(ReintroNoticePlain::decode(p.as_slice())?)
}
