//! The account beacon of M5a Q9 (docs/spec/M5a-devices-mailboxes.md §6.3, §7.4):
//!
//! - [`ObjectRef`]: `object_key (32) ‖ object_hash (32) ‖ piece_count (1)`, 65 B. The key is a
//!   secret; the hash is BLAKE3 of the sealed [`ManifestObjectSealed`].
//! - [`AccountBeacon`]: `ver (1) = 0x01 ‖ manifest_version (8) ‖ ObjectRef ‖ anchor_count (1,
//!   0..=3) ‖ anchors ‖ zeros`, padded to `BEACON_VALUE_LEN`, sealed with XChaCha20-Poly1305 under
//!   `derive_key(IDENTITY_BEACON_SEAL, addr_key ‖ epoch_be8)` and [`beacon_ad`] into
//!   [`AccountBeaconSealed`] (552 B, the BEP-44 value).
//! - [`ManifestObject`]: `ver (1) = 0x01 ‖ manifest_len (4) ‖ manifest ‖ count (1) ‖ (record_len
//!   (4) ‖ prekey record) × count`, one record per device in the manifest's order, sealed under
//!   `object_key` and [`manifest_object_ad`] into [`ManifestObjectSealed`], at most
//!   `MANIFEST_OBJECT_MAX`, cut into `BackupPiece`s.
//!
//! - [`ReintroNotice`]: `suite (1) = 0x02 ‖ ver (1) = 0x02 ‖ nonce (24) ‖ ct`, where `ct` is
//!   XChaCha20-Poly1305 of [`ReintroNoticePlain`] (`manifest_version (8) ‖ ObjectRef ‖
//!   anchor_count (1) ‖ anchors ‖ zeros`, padded to `REINTRO_NOTICE_PLAIN_LEN`) under
//!   `derive_key(REINTRODUCE, reintro_secret)` and [`reintro_notice_ad`], 266 B, one fragment
//!   (type `0x16`, `ETYPE_REINTRO`, M1b §6.4). It replaces `Reintroduce` (`ver = 0x01`), which is accepted nowhere.
//!
//! Sealing, opening, the blinded BEP-44 key and the signature checks are done by `hp-identity`;
//! this module checks layout only. Layouts are provisional, for orch.

use zeroize::Zeroizing;

use crate::backup::BackupPiece;
use crate::codec::{Reader, Writer};
use crate::consts::{
    ACCOUNT_ID_LEN, AEAD_TAG_LEN, ANCHORS_MAX, BACKUP_PIECE_DATA_MAX, BEACON_SEALED_LEN, BEACON_VALUE_LEN, MANIFEST_MAX_LEN, MANIFEST_MIN_LEN,
    MANIFEST_OBJECT_MAX, MANIFEST_OBJECT_PIECES_MAX, OBJECT_REF_LEN, PREKEY_RECORD_LEN, PRESENCE_ANCHOR_LEN, REINTRO_NOTICE_LEN, REINTRO_NOTICE_PLAIN_LEN, SUITE_V2,
    XNONCE_LEN,
};
use crate::devrecord::get_prekey;
use crate::endpoint::Endpoint;
use crate::error::{ErrorKind, Field, Result, WireError};
use crate::identity::SecretKey32;
use crate::manifest::{Manifest, PrekeyRecord};
use crate::presence::Anchor;

fn oor(f: Field, at: usize) -> WireError {
    WireError::new(ErrorKind::OutOfRange(f), at)
}

/// `AccountBeacon.ver`.
pub const BEACON_VERSION: u8 = 0x01;
/// `ManifestObject.ver`.
pub const MANIFEST_OBJECT_VERSION: u8 = 0x01;
/// The beacon's AEAD AD type byte (`0x02 ‖ 0x10 ‖ epoch_be8`).
pub const BEACON_AD_TYPE: u8 = 0x10;
/// The manifest object's AEAD AD type byte (`0x02 ‖ 0x11 ‖ account_id`).
pub const MANIFEST_OBJECT_AD_TYPE: u8 = 0x11;
/// Smallest sealed manifest object: one device and its record.
pub const MANIFEST_OBJECT_SEALED_MIN: usize = XNONCE_LEN + 1 + 4 + MANIFEST_MIN_LEN + 1 + 4 + PREKEY_RECORD_LEN + AEAD_TAG_LEN;

/// The beacon's AD: `0x02 ‖ 0x10 ‖ epoch_be8`, so a value cannot be moved to another epoch.
pub fn beacon_ad(epoch: u64) -> [u8; 10] {
    let mut a = [0u8; 10];
    a[0] = SUITE_V2;
    a[1] = BEACON_AD_TYPE;
    a[2..].copy_from_slice(&epoch.to_be_bytes());
    a
}

/// The manifest object's AD: `0x02 ‖ 0x11 ‖ account_id`, so an object cannot be passed off as
/// another account's.
pub fn manifest_object_ad(account_id: &[u8; ACCOUNT_ID_LEN]) -> [u8; 2 + ACCOUNT_ID_LEN] {
    let mut a = [0u8; 2 + ACCOUNT_ID_LEN];
    a[0] = SUITE_V2;
    a[1] = MANIFEST_OBJECT_AD_TYPE;
    a[2..].copy_from_slice(account_id);
    a
}

// ------------------------------------------------------------------------------- object ref

/// Where a manifest object is and how to open it. `object_key` is non-zero (it is random);
/// `piece_count` is `1..=MANIFEST_OBJECT_PIECES_MAX`. `Debug` prints only the piece count: the
/// hash names the object, which anchors hold under tags.
pub struct ObjectRef {
    pub object_key: SecretKey32,
    pub object_hash: [u8; 32],
    pub piece_count: u8,
}

impl core::fmt::Debug for ObjectRef {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ObjectRef").field("piece_count", &self.piece_count).finish_non_exhaustive()
    }
}

impl ObjectRef {
    fn check(&self, at: usize) -> Result<()> {
        if self.object_key.expose_secret() == &[0u8; 32] {
            return Err(oor(Field::ObjectKey, at));
        }
        if self.piece_count == 0 || usize::from(self.piece_count) > MANIFEST_OBJECT_PIECES_MAX {
            return Err(oor(Field::ObjectPieces, at + 64));
        }
        Ok(())
    }

    pub(crate) fn put(&self, v: &mut Vec<u8>, at: usize) -> Result<()> {
        self.check(at)?;
        v.extend_from_slice(self.object_key.expose_secret());
        v.extend_from_slice(&self.object_hash);
        v.push(self.piece_count);
        Ok(())
    }

    pub(crate) fn get(r: &mut Reader<'_>) -> Result<Self> {
        let at = r.offset();
        let o = Self { object_key: SecretKey32::from_bytes(*r.array()?), object_hash: *r.array()?, piece_count: r.u8()? };
        o.check(at)?;
        Ok(o)
    }

    /// The 65-byte encoding. Secret (it holds `object_key`).
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        let mut v = Zeroizing::new(Vec::with_capacity(OBJECT_REF_LEN));
        self.put(&mut v, 0)?;
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        let o = Self::get(&mut r)?;
        r.finish()?;
        Ok(o)
    }
}

/// `anchor_count (1, 0..=3) ‖ anchors` as presence writes them (M0 §6.7), entries only.
pub(crate) fn put_anchors(v: &mut Vec<u8>, anchors: &[Anchor], at: usize) -> Result<()> {
    if anchors.len() > usize::from(ANCHORS_MAX) {
        return Err(oor(Field::AnchorCount, at));
    }
    v.push(anchors.len() as u8);
    for (i, a) in anchors.iter().enumerate() {
        if a.endpoint.port == 0 {
            return Err(oor(Field::Anchor, at + 1 + i * PRESENCE_ANCHOR_LEN));
        }
        let mut b = [0u8; PRESENCE_ANCHOR_LEN];
        let mut w = Writer::new(&mut b);
        a.endpoint.write(&mut w)?;
        w.bytes(&a.node_key)?;
        w.finish()?;
        v.extend_from_slice(&b);
    }
    Ok(())
}

pub(crate) fn get_anchors(r: &mut Reader<'_>) -> Result<Vec<Anchor>> {
    let at = r.offset();
    let n = r.u8()?;
    if n > ANCHORS_MAX {
        return Err(oor(Field::AnchorCount, at));
    }
    let mut out = Vec::with_capacity(usize::from(n));
    for _ in 0..n {
        let a_at = r.offset();
        let endpoint = Endpoint::read(r)?;
        if endpoint.port == 0 {
            return Err(oor(Field::Anchor, a_at));
        }
        out.push(Anchor { endpoint, node_key: *r.array()? });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------- beacon

/// The beacon's plaintext. `manifest_version` is non-zero.
#[derive(Debug)]
pub struct AccountBeacon {
    pub manifest_version: u64,
    pub object: ObjectRef,
    pub anchors: Vec<Anchor>,
}

impl AccountBeacon {
    /// The padded plaintext, `BEACON_VALUE_LEN` B. Secret (it holds `object_key`).
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        if self.manifest_version == 0 {
            return Err(oor(Field::Version, 1));
        }
        let mut v = Zeroizing::new(Vec::with_capacity(BEACON_VALUE_LEN));
        v.push(BEACON_VERSION);
        v.extend_from_slice(&self.manifest_version.to_be_bytes());
        self.object.put(&mut v, 9)?;
        put_anchors(&mut v, &self.anchors, 9 + OBJECT_REF_LEN)?;
        v.resize(BEACON_VALUE_LEN, 0);
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        if input.len() != BEACON_VALUE_LEN {
            let at = input.len().min(BEACON_VALUE_LEN);
            return Err(WireError::new(if input.len() < BEACON_VALUE_LEN { ErrorKind::Truncated } else { ErrorKind::TrailingBytes }, at));
        }
        let mut r = Reader::new(input);
        if r.u8()? != BEACON_VERSION {
            return Err(WireError::new(ErrorKind::UnknownVersion, 0));
        }
        let manifest_version = r.u64()?;
        if manifest_version == 0 {
            return Err(oor(Field::Version, 1));
        }
        let object = ObjectRef::get(&mut r)?;
        let anchors = get_anchors(&mut r)?;
        let n = r.remaining();
        r.zeros(n, ErrorKind::PaddingNonZero)?;
        r.finish()?;
        Ok(Self { manifest_version, object, anchors })
    }
}

/// The sealed beacon, the BEP-44 value: `nonce (24) ‖ ct (512 + 16)`, 552 B.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountBeaconSealed {
    pub nonce: [u8; XNONCE_LEN],
    pub ct: Box<[u8; BEACON_VALUE_LEN + AEAD_TAG_LEN]>,
}

impl AccountBeaconSealed {
    pub fn encode(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(BEACON_SEALED_LEN);
        v.extend_from_slice(&self.nonce);
        v.extend_from_slice(self.ct.as_slice());
        v
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        let nonce = *r.array()?;
        let ct = Box::new(*r.array::<{ BEACON_VALUE_LEN + AEAD_TAG_LEN }>()?);
        r.finish()?;
        Ok(Self { nonce, ct })
    }
}

// ------------------------------------------------------------------------- manifest object

/// The manifest object's plaintext: the account's current manifest and one signed prekey record
/// per device, in the manifest's device order. Public keys only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestObject {
    pub manifest: Manifest,
    pub prekeys: Vec<PrekeyRecord>,
}

impl ManifestObject {
    fn check_order(&self, at: usize) -> Result<()> {
        if self.prekeys.len() != self.manifest.devices.len() {
            return Err(oor(Field::DeviceCount, at));
        }
        if self.manifest.devices.iter().zip(&self.prekeys).any(|(d, p)| d.device_id != p.device_id) {
            return Err(oor(Field::Device, at + 1));
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        let m = self.manifest.encode()?;
        let count_at = 1 + 4 + m.len();
        self.check_order(count_at)?;
        let mut v = Vec::with_capacity(count_at + 1 + self.prekeys.len() * (4 + PREKEY_RECORD_LEN));
        v.push(MANIFEST_OBJECT_VERSION);
        v.extend_from_slice(&(m.len() as u32).to_be_bytes());
        v.extend_from_slice(&m);
        v.push(self.prekeys.len() as u8);
        for p in &self.prekeys {
            v.extend_from_slice(&(PREKEY_RECORD_LEN as u32).to_be_bytes());
            v.extend_from_slice(&p.encode());
        }
        if XNONCE_LEN + v.len() + AEAD_TAG_LEN > MANIFEST_OBJECT_MAX {
            return Err(oor(Field::ManifestObjectLen, 0));
        }
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        if XNONCE_LEN + input.len() + AEAD_TAG_LEN > MANIFEST_OBJECT_MAX {
            return Err(oor(Field::ManifestObjectLen, 0));
        }
        let mut r = Reader::new(input);
        if r.u8()? != MANIFEST_OBJECT_VERSION {
            return Err(WireError::new(ErrorKind::UnknownVersion, 0));
        }
        let n = r.u32()? as usize;
        if !(MANIFEST_MIN_LEN..=MANIFEST_MAX_LEN).contains(&n) {
            return Err(oor(Field::ManifestObjectLen, 1));
        }
        let manifest = Manifest::decode(r.bytes(n)?).map_err(|e| WireError::new(e.kind, e.offset + 5))?;
        let count_at = r.offset();
        let count = r.u8()?;
        if usize::from(count) != manifest.devices.len() {
            return Err(oor(Field::DeviceCount, count_at));
        }
        let mut prekeys = Vec::with_capacity(usize::from(count));
        for _ in 0..count {
            let len_at = r.offset();
            if r.u32()? as usize != PREKEY_RECORD_LEN {
                return Err(oor(Field::ManifestObjectLen, len_at));
            }
            prekeys.push(get_prekey(&mut r)?);
        }
        r.finish()?;
        let o = Self { manifest, prekeys };
        o.check_order(count_at)?;
        Ok(o)
    }
}

/// The sealed manifest object: `nonce (24) ‖ ct`, `MANIFEST_OBJECT_SEALED_MIN..=MANIFEST_OBJECT_MAX`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestObjectSealed {
    pub nonce: [u8; XNONCE_LEN],
    pub ct: Vec<u8>,
}

impl ManifestObjectSealed {
    fn check_len(total: usize) -> Result<()> {
        if !(MANIFEST_OBJECT_SEALED_MIN..=MANIFEST_OBJECT_MAX).contains(&total) {
            return Err(oor(Field::ManifestObjectLen, XNONCE_LEN));
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        Self::check_len(XNONCE_LEN + self.ct.len())?;
        let mut v = Vec::with_capacity(XNONCE_LEN + self.ct.len());
        v.extend_from_slice(&self.nonce);
        v.extend_from_slice(&self.ct);
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        Self::check_len(input.len())?;
        let mut r = Reader::new(input);
        let nonce = *r.array()?;
        let n = r.remaining();
        Ok(Self { nonce, ct: r.bytes(n)?.to_vec() })
    }

    /// The pieces to cache, piece `i` under `object_tag(i)`: as many as `ObjectRef.piece_count`.
    pub fn pieces(&self) -> Result<Vec<BackupPiece>> {
        let p = BackupPiece::split(&self.encode()?)?;
        debug_assert!(p.len() <= MANIFEST_OBJECT_PIECES_MAX);
        Ok(p)
    }

    /// Joins fetched pieces; their count must be `piece_count` from the `ObjectRef`.
    pub fn from_pieces(pieces: &[BackupPiece], piece_count: u8) -> Result<Self> {
        if pieces.first().map(|p| p.count) != Some(piece_count) || usize::from(piece_count) > MANIFEST_OBJECT_PIECES_MAX {
            return Err(oor(Field::ObjectPieces, 2));
        }
        Self::decode(&BackupPiece::join(pieces)?)
    }

    /// Pieces of a sealed object of `len` bytes.
    pub fn piece_count(len: usize) -> usize {
        len.div_ceil(BACKUP_PIECE_DATA_MAX)
    }
}

// --------------------------------------------------------------------------- reintro notice

/// `ReintroNotice.ver`. `0x01` was `Reintroduce`, retired and never released.
pub const REINTRO_NOTICE_VERSION: u8 = 0x02;

/// The notice's AEAD AD: `0x02 ‖ 0x02 ‖ sender account_id ‖ recipient account_id`, so a notice
/// cannot be reflected to its sender or moved to another contact.
pub fn reintro_notice_ad(sender: &[u8; ACCOUNT_ID_LEN], recipient: &[u8; ACCOUNT_ID_LEN]) -> [u8; 2 + 2 * ACCOUNT_ID_LEN] {
    let mut a = [0u8; 2 + 2 * ACCOUNT_ID_LEN];
    a[0] = SUITE_V2;
    a[1] = REINTRO_NOTICE_VERSION;
    a[2..2 + ACCOUNT_ID_LEN].copy_from_slice(sender);
    a[2 + ACCOUNT_ID_LEN..].copy_from_slice(recipient);
    a
}

/// The notice's plaintext: where the restored account's manifest object is. `manifest_version`
/// is non-zero. Padded with zeros to `REINTRO_NOTICE_PLAIN_LEN`, so the anchor count does not
/// show in its size.
#[derive(Debug)]
pub struct ReintroNoticePlain {
    pub manifest_version: u64,
    pub object: ObjectRef,
    pub anchors: Vec<Anchor>,
}

impl ReintroNoticePlain {
    /// The padded plaintext, `REINTRO_NOTICE_PLAIN_LEN` B. Secret (it holds `object_key`).
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        if self.manifest_version == 0 {
            return Err(oor(Field::Version, 0));
        }
        let mut v = Zeroizing::new(Vec::with_capacity(REINTRO_NOTICE_PLAIN_LEN));
        v.extend_from_slice(&self.manifest_version.to_be_bytes());
        self.object.put(&mut v, 8)?;
        put_anchors(&mut v, &self.anchors, 8 + OBJECT_REF_LEN)?;
        v.resize(REINTRO_NOTICE_PLAIN_LEN, 0);
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        if input.len() != REINTRO_NOTICE_PLAIN_LEN {
            let at = input.len().min(REINTRO_NOTICE_PLAIN_LEN);
            return Err(WireError::new(if input.len() < REINTRO_NOTICE_PLAIN_LEN { ErrorKind::Truncated } else { ErrorKind::TrailingBytes }, at));
        }
        let mut r = Reader::new(input);
        let manifest_version = r.u64()?;
        if manifest_version == 0 {
            return Err(oor(Field::Version, 0));
        }
        let object = ObjectRef::get(&mut r)?;
        let anchors = get_anchors(&mut r)?;
        let n = r.remaining();
        r.zeros(n, ErrorKind::PaddingNonZero)?;
        r.finish()?;
        Ok(Self { manifest_version, object, anchors })
    }
}

/// A restored account's notice to one contact (M5a §6.3), `REINTRO_NOTICE_LEN` B: one fragment
/// of type `0x16` (`ETYPE_REINTRO`, M1b §6.4) in one message-kind bundle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReintroNotice {
    pub nonce: [u8; XNONCE_LEN],
    pub ct: Box<[u8; REINTRO_NOTICE_PLAIN_LEN + AEAD_TAG_LEN]>,
}

impl ReintroNotice {
    pub fn encode(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(REINTRO_NOTICE_LEN);
        v.extend_from_slice(&[SUITE_V2, REINTRO_NOTICE_VERSION]);
        v.extend_from_slice(&self.nonce);
        v.extend_from_slice(self.ct.as_slice());
        v
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        if r.u8()? != SUITE_V2 {
            return Err(WireError::new(ErrorKind::UnknownSuite, 0));
        }
        if r.u8()? != REINTRO_NOTICE_VERSION {
            return Err(WireError::new(ErrorKind::UnknownVersion, 1));
        }
        let nonce = *r.array()?;
        let ct = Box::new(*r.array::<{ REINTRO_NOTICE_PLAIN_LEN + AEAD_TAG_LEN }>()?);
        r.finish()?;
        Ok(Self { nonce, ct })
    }
}
