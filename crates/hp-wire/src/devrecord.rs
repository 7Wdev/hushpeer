//! The bodies of the device link's state and history records (M5a spec §2.5, §2.7, §7.3).
//!
//! A [`Record`] carries a kind and an opaque body; this module turns each kind's body into a
//! typed item and back. Every body is fixed-size or has explicit lengths, rejects trailing
//! bytes, and reuses the existing encodings (manifest, prekey record, `AddressKeySet`). Names
//! and labels are bytes, zero padded to a fixed size, as display names in M1a; the receiver
//! normalises them. Integers are big-endian; a time or epoch of `0` means "none".
//!
//! What is never sent (§2.5): ratchet sessions, skipped keys, own signed prekey seeds, the
//! sending device's keys, outbox rows, held envelopes, fragments, received requests, the relay
//! store, `engine_state`. Invite prekeys travel as their 32-byte seeds; the receiver derives the
//! public key. Secrets are `SecretKey32` (wiped on drop, not `Clone`, not printed).
//!
//! Stream rules that span records (order, `End`, the hash, padding) are checked by the
//! receiver's state machine (`hp-identity`), not here.

use zeroize::Zeroizing;

use crate::codec::Reader;
use crate::consts::{
    ACCOUNT_ID_LEN, ADDRESS_KEY_SET_LEN, OWN_ADDRESS_KEY_SET_LEN, DEVICE_ID_LEN, DEVICE_LABEL_MAX, DEVLINK_SEALED_PLAIN_MAX, DISPLAY_NAME_MAX,
    INVITE_LABEL_MAX, MAILBOXES_MAX, PREKEY_RECORD_LEN, REACTION_EMOJI_MAX, SYNC_COUNTER_MAX, SYNC_KEY_HASH_LEN, SYNC_LWW_KEY_MAX, TAG_LEN,
};
use crate::devlink::{history_kind, state_kind, Record};
use crate::sync::{sync_kind, OpId, SyncOp};
use crate::error::{ErrorKind, Field, Result, WireError};
use crate::identity::{AddressKeySet, OwnAddressKeySet, SecretKey32};
use crate::manifest::{Manifest, PrekeyRecord};

/// Bytes the user typed or wrote (a name, a label, a message body, an emoji). `Debug` prints
/// only the length, so none of it reaches a log.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct UserText(pub Vec<u8>);

impl core::fmt::Debug for UserText {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "UserText(len {})", self.0.len())
    }
}

impl From<&[u8]> for UserText {
    fn from(b: &[u8]) -> Self {
        Self(b.to_vec())
    }
}

impl UserText {
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

pub(crate) fn oor(f: Field, at: usize) -> WireError {
    WireError::new(ErrorKind::OutOfRange(f), at)
}

pub(crate) fn bad(at: usize) -> WireError {
    oor(Field::DevlinkValue, at)
}

pub(crate) fn secret(r: &mut Reader<'_>) -> Result<SecretKey32> {
    Ok(SecretKey32::from_bytes(*r.array::<32>()?))
}

pub(crate) fn opt(v: u64) -> Option<u64> {
    (v != 0).then_some(v)
}

pub(crate) fn some_or_zero(v: Option<u64>) -> u64 {
    v.unwrap_or(0)
}

pub(crate) fn write_padded(v: &mut Vec<u8>, s: &[u8], max: usize, field: Field) -> Result<()> {
    if s.len() > max {
        return Err(oor(field, v.len()));
    }
    v.push(s.len() as u8);
    v.extend_from_slice(s);
    v.resize(v.len() + max - s.len(), 0);
    Ok(())
}

pub(crate) fn read_padded(r: &mut Reader<'_>, max: usize, field: Field) -> Result<UserText> {
    let at = r.offset();
    let len = usize::from(r.u8()?);
    if len > max {
        return Err(oor(field, at));
    }
    let raw = r.bytes(max)?;
    let (s, pad) = raw.split_at(len);
    if let Some(i) = pad.iter().position(|&b| b != 0) {
        return Err(WireError::new(ErrorKind::PaddingNonZero, at + 1 + len + i));
    }
    Ok(UserText(s.to_vec()))
}

pub(crate) fn nonzero_id<const N: usize>(r: &mut Reader<'_>, field: Field) -> Result<[u8; N]> {
    let at = r.offset();
    let id = *r.array::<N>()?;
    if id == [0u8; N] {
        return Err(oor(field, at));
    }
    Ok(id)
}

fn record(kind: u8, body: Zeroizing<Vec<u8>>) -> Result<Record> {
    if body.len() > DEVLINK_SEALED_PLAIN_MAX {
        return Err(oor(Field::DevlinkLen, 0));
    }
    Ok(Record { kind, body })
}

// ------------------------------------------------------------------------------ state items

/// A contact row (§2.5 step 3.4). 251 B.
#[derive(Debug)]
pub struct ContactRow {
    pub account_id: [u8; ACCOUNT_ID_LEN],
    /// As received, `len (1) ‖ 64 B`.
    pub display_name: UserText,
    /// Local nickname, `len (1) ‖ 64 B`; empty = none.
    pub nickname: UserText,
    pub verified: bool,
    /// Until the requester's manifest proves its claim (M1a §6.9): the deadline and the device
    /// and `BLAKE3(dik_pub)[0..16]` the setup authenticated.
    pub provisional: Option<Provisional>,
    /// The invite tag of the own invite it came from, if any.
    pub origin_invite_tag: Option<[u8; TAG_LEN]>,
    pub added_ms: u64,
    /// §6.3; none for contacts made before migration 8.
    pub reintro_secret: Option<SecretKey32>,
    /// They came in by the user's link and the user hasn't answered yet (M5c layouts §6).
    pub unanswered: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Provisional {
    pub until_ms: u64,
    pub claimed_device_id: [u8; DEVICE_ID_LEN],
    pub claimed_dik_hash: [u8; 16],
}

const CONTACT_FLAG_VERIFIED: u8 = 1;
const CONTACT_FLAG_PROVISIONAL: u8 = 2;
const CONTACT_FLAG_ORIGIN: u8 = 4;
const CONTACT_FLAG_REINTRO: u8 = 8;
const CONTACT_FLAG_UNANSWERED: u8 = 16;
/// `ContactRow`'s body length.
pub const CONTACT_ROW_LEN: usize = ACCOUNT_ID_LEN + 2 * (1 + DISPLAY_NAME_MAX) + 1 + 8 + DEVICE_ID_LEN + 16 + TAG_LEN + 8 + 32;

impl ContactRow {
    pub fn encode_into(&self, v: &mut Vec<u8>) -> Result<()> {
        v.extend_from_slice(&self.account_id);
        write_padded(v, &self.display_name.0, DISPLAY_NAME_MAX, Field::Name)?;
        write_padded(v, &self.nickname.0, DISPLAY_NAME_MAX, Field::Name)?;
        let bit = |on: bool, f: u8| if on { f } else { 0 };
        let flags = bit(self.verified, CONTACT_FLAG_VERIFIED)
            | bit(self.provisional.is_some(), CONTACT_FLAG_PROVISIONAL)
            | bit(self.origin_invite_tag.is_some(), CONTACT_FLAG_ORIGIN)
            | bit(self.reintro_secret.is_some(), CONTACT_FLAG_REINTRO)
            | bit(self.unanswered, CONTACT_FLAG_UNANSWERED);
        v.push(flags);
        match &self.provisional {
            Some(p) => {
                if p.until_ms == 0 {
                    return Err(bad(v.len()));
                }
                v.extend_from_slice(&p.until_ms.to_be_bytes());
                v.extend_from_slice(&p.claimed_device_id);
                v.extend_from_slice(&p.claimed_dik_hash);
            }
            None => v.resize(v.len() + 8 + DEVICE_ID_LEN + 16, 0),
        }
        v.extend_from_slice(&self.origin_invite_tag.unwrap_or([0; TAG_LEN]));
        v.extend_from_slice(&self.added_ms.to_be_bytes());
        match &self.reintro_secret {
            Some(k) => v.extend_from_slice(k.expose_secret()),
            None => v.extend_from_slice(&[0u8; 32]),
        }
        Ok(())
    }

    pub fn decode_from(r: &mut Reader<'_>) -> Result<Self> {
        let account_id = *r.array::<ACCOUNT_ID_LEN>()?;
        let display_name = read_padded(r, DISPLAY_NAME_MAX, Field::Name)?;
        let nickname = read_padded(r, DISPLAY_NAME_MAX, Field::Name)?;
        let f_at = r.offset();
        let flags = r.u8()?;
        if flags & !(CONTACT_FLAG_VERIFIED | CONTACT_FLAG_PROVISIONAL | CONTACT_FLAG_ORIGIN | CONTACT_FLAG_REINTRO | CONTACT_FLAG_UNANSWERED) != 0 {
            return Err(WireError::new(ErrorKind::ReservedNonZero, f_at));
        }
        let p_at = r.offset();
        let until_ms = r.u64()?;
        let claimed_device_id = *r.array::<DEVICE_ID_LEN>()?;
        let claimed_dik_hash = *r.array::<16>()?;
        let provisional = if flags & CONTACT_FLAG_PROVISIONAL != 0 {
            if until_ms == 0 {
                return Err(bad(p_at));
            }
            Some(Provisional { until_ms, claimed_device_id, claimed_dik_hash })
        } else {
            if until_ms != 0 || claimed_device_id != [0; DEVICE_ID_LEN] || claimed_dik_hash != [0; 16] {
                return Err(WireError::new(ErrorKind::PaddingNonZero, p_at));
            }
            None
        };
        let o_at = r.offset();
        let tag = *r.array::<TAG_LEN>()?;
        let origin_invite_tag = if flags & CONTACT_FLAG_ORIGIN != 0 {
            Some(tag)
        } else if tag != [0; TAG_LEN] {
            return Err(WireError::new(ErrorKind::PaddingNonZero, o_at));
        } else {
            None
        };
        let added_ms = r.u64()?;
        let k_at = r.offset();
        let k = secret(r)?;
        let reintro_secret = if flags & CONTACT_FLAG_REINTRO != 0 {
            if k.expose_secret() == &[0u8; 32] {
                return Err(bad(k_at));
            }
            Some(k)
        } else {
            if k.expose_secret() != &[0u8; 32] {
                return Err(WireError::new(ErrorKind::PaddingNonZero, k_at));
            }
            None
        };
        Ok(Self {
            account_id,
            display_name,
            nickname,
            verified: flags & CONTACT_FLAG_VERIFIED != 0,
            provisional,
            origin_invite_tag,
            added_ms,
            reintro_secret,
            unanswered: flags & CONTACT_FLAG_UNANSWERED != 0,
        })
    }
}

/// An own invite (§2.5 step 3.6; M1a `invite`). 201 B. The sealed invite bundle is not sent:
/// it names the device that made it, and any device can build its own.
#[derive(Debug)]
pub struct InviteRow {
    pub invite_tag: [u8; TAG_LEN],
    /// 1 single-use, 2 reusable.
    pub kind: u8,
    pub seed: SecretKey32,
    /// Reusable with an access word only.
    pub access_key: Option<SecretKey32>,
    /// Reusable always, never with a single-use one: of this the words and tags in the copies of the
    /// link are made (M5c layouts §6). Not zero.
    pub key_secret: Option<SecretKey32>,
    pub label: UserText,
    pub created_ms: u64,
    /// Unix minutes as in the link; 0 = none.
    pub expiry_min: u32,
    /// 1 open, 2 used, 3 expired, 4 revoked.
    pub state: u8,
    pub min_work: u8,
    /// The device that made it: a single-use invite is answered only there (§4.2).
    pub creator_device_id: [u8; DEVICE_ID_LEN],
}

/// `InviteRow`'s body length.
pub const INVITE_ROW_LEN: usize = TAG_LEN + 1 + 32 + 1 + 32 + 32 + 1 + INVITE_LABEL_MAX + 8 + 4 + 1 + 1 + DEVICE_ID_LEN;

/// An own address key set, with its `beacon_seed`, and how long this account listens on it.
/// 350 B.
#[derive(Debug)]
pub struct OwnAks {
    /// Last epoch still listened on; `None` for the current set.
    pub listen_until_epoch: Option<u64>,
    pub set: OwnAddressKeySet,
}

/// A mailbox this account asked or uses (`mailbox_own`, §5.2, §7.7). 82 B.
#[derive(Debug)]
pub struct MailboxOwn {
    /// 0..=4.
    pub slot: u8,
    pub account_id: [u8; ACCOUNT_ID_LEN],
    pub key: SecretKey32,
    /// 1 asked, 2 active, 3 released.
    pub state: u8,
    pub asked_ms: u64,
    pub listen_until_epoch: Option<u64>,
}

/// An owner this account serves (`mailbox_duty`, §5.4, §7.7). 82 B.
#[derive(Debug)]
pub struct MailboxDuty {
    pub owner: [u8; ACCOUNT_ID_LEN],
    pub key: SecretKey32,
    /// The owner's slot, 0..=4.
    pub slot: u8,
    pub accepted_ms: u64,
    pub last_owner_seen_ms: u64,
    /// 1 serving, 2 released.
    pub state: u8,
}

/// One synced setting (§4.2 `Setting`). Each has a fixed size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Setting {
    /// `1`: 1 B, 0 or 1.
    ReadReceipts(bool),
    /// `2`: 1 B, 0 or 1.
    LinkPreviews(bool),
    /// `3`: 4 B, seconds; 0 = off.
    DisappearDefault(u32),
    /// `4`: the account's display name, `len (1) ‖ 64 B`.
    DisplayName(UserText),
    /// `5`: "Ask me first", 1 B, 0 or 1 (M5c layouts §4).
    AskFirst(bool),
}

/// The newest sync op applied for one key (`sync_lww`, §4.2). Kinds 1 to 20 but `Block`, and
/// `Answered`: those of M5c whose body isn't in another record come as [`StateItem::Op`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncLww {
    /// The `SyncOp` kind.
    pub kind: u8,
    /// 1..=`SYNC_LWW_KEY_MAX` (56) B; for kind 6 exactly a `block_key` (56 B) naming its `undoes`.
    pub key: Vec<u8>,
    pub counter: u64,
    pub device_id: [u8; DEVICE_ID_LEN],
    pub tombstone_until_ms: Option<u64>,
    /// `sync_lww.undoes`: the `Block` an `Unblock` names. On the wire, 24 B after the tombstone:
    /// `counter (8, BE) ‖ device_id (16)`. It is present exactly for kind 6 (`Unblock`) and all
    /// zero for every other kind; anything else is refused.
    pub undoes: Option<OpId>,
}

/// Whether a `SyncLww` record may have this kind.
fn lww_kind(kind: u8) -> bool {
    ((sync_kind::CONTACT_ADDED..=sync_kind::CONTACT_PRESENCE).contains(&kind) && kind != sync_kind::BLOCK) || kind == sync_kind::ANSWERED
}

/// Whether ops of this kind go to a new device whole, as [`StateItem::Op`], and to the backup
/// (M5c layouts §6; blocks have a section of their own there).
pub fn whole_op_kind(kind: u8) -> bool {
    use sync_kind::*;
    matches!(kind, BLOCK | CAME | MARK | LINK_SHARED | DOOR_OPENED | HEARD_AHEAD | DOOR_LIST | BLOCKED_BY)
}

/// A `sync_gone` row (§4.4, §7.3; orch, 2026-12-17): a deletion, or a `Block` and its `Unblock`,
/// shrunk to its key hash and op id. On the wire `kind (1) ‖ key_hash (8) ‖ counter (8) ‖
/// device_id (16)`, 33 B. `kind` is 4, 5, 6 or 11, the counter 1 to `SYNC_COUNTER_MAX` − 1, the
/// device not zero. `Debug` leaves the key hash out.
#[derive(Clone, PartialEq, Eq)]
pub struct SyncGone {
    pub kind: u8,
    pub key_hash: [u8; SYNC_KEY_HASH_LEN],
    pub counter: u64,
    pub device_id: [u8; DEVICE_ID_LEN],
}

impl core::fmt::Debug for SyncGone {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SyncGone").field("kind", &self.kind).field("counter", &self.counter).field("device_id", &self.device_id).finish_non_exhaustive()
    }
}

/// `SyncGone`'s body length.
pub const SYNC_GONE_LEN: usize = 1 + SYNC_KEY_HASH_LEN + 8 + DEVICE_ID_LEN;

/// The kinds a `sync_gone` row may have (§4.4): `ContactRemoved`, `Block`, `Unblock`, `InviteRevoked`.
fn gone_kind(kind: u8) -> bool {
    matches!(kind, sync_kind::CONTACT_REMOVED | sync_kind::BLOCK | sync_kind::UNBLOCK | sync_kind::INVITE_REVOKED)
}

/// `SyncLww.undoes` is a valid op id for kind 6 and absent for every other kind.
fn undoes_fits(kind: u8, undoes: Option<&OpId>) -> bool {
    match undoes {
        Some(u) => kind == sync_kind::UNBLOCK && u.counter != 0 && u.counter < SYNC_COUNTER_MAX && u.device_id != [0; DEVICE_ID_LEN],
        None => kind != sync_kind::UNBLOCK,
    }
}

/// The key of a kind 6 row is the [`crate::sync::block_key`] of the `Block` in its `undoes` (§4.4;
/// orch, 7808384432). Other kinds: any key.
fn block_key_fits(l: &SyncLww) -> bool {
    match (l.kind, l.undoes) {
        (sync_kind::UNBLOCK, Some(u)) => crate::sync::split_block_key(&l.key).is_some_and(|(_, id)| id == u),
        (sync_kind::UNBLOCK, None) => false,
        _ => true,
    }
}

impl InviteRow {
    pub fn encode_into(&self, v: &mut Vec<u8>) -> Result<()> {
        let key_fits = match &self.key_secret {
            Some(k) => self.kind == 2 && k.expose_secret() != &[0u8; 32],
            None => self.kind == 1,
        };
        if !(1..=2).contains(&self.kind) || !(1..=4).contains(&self.state) || (self.access_key.is_some() && self.kind != 2) || !key_fits {
            return Err(bad(TAG_LEN));
        }
        v.extend_from_slice(&self.invite_tag);
        v.push(self.kind);
        v.extend_from_slice(self.seed.expose_secret());
        v.push(u8::from(self.access_key.is_some()));
        match &self.access_key {
            Some(k) => v.extend_from_slice(k.expose_secret()),
            None => v.extend_from_slice(&[0u8; 32]),
        }
        match &self.key_secret {
            Some(k) => v.extend_from_slice(k.expose_secret()),
            None => v.extend_from_slice(&[0u8; 32]),
        }
        write_padded(v, &self.label.0, INVITE_LABEL_MAX, Field::Name)?;
        v.extend_from_slice(&self.created_ms.to_be_bytes());
        v.extend_from_slice(&self.expiry_min.to_be_bytes());
        v.push(self.state);
        v.push(self.min_work);
        v.extend_from_slice(&self.creator_device_id);
        Ok(())
    }

    pub fn decode_from(r: &mut Reader<'_>) -> Result<Self> {
        let invite_tag = *r.array()?;
        let k_at = r.offset();
        let kind = r.u8()?;
        if !(1..=2).contains(&kind) {
            return Err(bad(k_at));
        }
        let seed = secret(r)?;
        let a_at = r.offset();
        let has_access = r.u8()?;
        let ak = secret(r)?;
        let access_key = match has_access {
            0 if ak.expose_secret() == &[0u8; 32] => None,
            0 => return Err(WireError::new(ErrorKind::PaddingNonZero, a_at + 1)),
            1 if kind == 2 => Some(ak),
            _ => return Err(bad(a_at)),
        };
        let s_at = r.offset();
        let k = secret(r)?;
        let key_secret = match (kind, k.expose_secret() == &[0u8; 32]) {
            (1, true) => None,
            (2, false) => Some(k),
            _ => return Err(bad(s_at)),
        };
        let label = read_padded(r, INVITE_LABEL_MAX, Field::Name)?;
        let created_ms = r.u64()?;
        let expiry_min = r.u32()?;
        let s_at = r.offset();
        let state = r.u8()?;
        if !(1..=4).contains(&state) {
            return Err(bad(s_at));
        }
        let min_work = r.u8()?;
        let creator_device_id = nonzero_id::<DEVICE_ID_LEN>(r, Field::Device)?;
        Ok(Self { invite_tag, kind, seed, access_key, key_secret, label, created_ms, expiry_min, state, min_work, creator_device_id })
    }
}

/// `InvitePrekey`'s body length.
pub const INVITE_PREKEY_LEN: usize = TAG_LEN + 4 + 8 + 32 + 8 + 8;

/// An invite prekey's fields, as `StateItem::InvitePrekey` and the `InvitePrekey` sync op.
pub(crate) type InvitePrekeyFields = ([u8; TAG_LEN], u32, u64, SecretKey32, Option<u64>, Option<u64>);

pub(crate) fn put_invite_prekey(v: &mut Vec<u8>, invite_tag: &[u8; TAG_LEN], prekey_id: u32, created_s: u64, seed: &SecretKey32, superseded_ms: Option<u64>, delete_after_ms: Option<u64>) {
    v.extend_from_slice(invite_tag);
    v.extend_from_slice(&prekey_id.to_be_bytes());
    v.extend_from_slice(&created_s.to_be_bytes());
    v.extend_from_slice(seed.expose_secret());
    v.extend_from_slice(&some_or_zero(superseded_ms).to_be_bytes());
    v.extend_from_slice(&some_or_zero(delete_after_ms).to_be_bytes());
}

pub(crate) fn get_invite_prekey(r: &mut Reader<'_>) -> Result<InvitePrekeyFields> {
    Ok((*r.array()?, r.u32()?, r.u64()?, secret(r)?, opt(r.u64()?), opt(r.u64()?)))
}

impl Setting {
    /// `id (1) ‖ value`.
    pub fn encoded_len(&self) -> usize {
        match self {
            Self::ReadReceipts(_) | Self::LinkPreviews(_) | Self::AskFirst(_) => 2,
            Self::DisappearDefault(_) => 5,
            Self::DisplayName(_) => 2 + DISPLAY_NAME_MAX,
        }
    }

    pub fn encode_into(&self, v: &mut Vec<u8>) -> Result<()> {
        match self {
            Self::ReadReceipts(b) => v.extend_from_slice(&[1, u8::from(*b)]),
            Self::LinkPreviews(b) => v.extend_from_slice(&[2, u8::from(*b)]),
            Self::DisappearDefault(secs) => {
                v.push(3);
                v.extend_from_slice(&secs.to_be_bytes());
            }
            Self::DisplayName(n) => {
                v.push(4);
                write_padded(v, &n.0, DISPLAY_NAME_MAX, Field::Name)?;
            }
            Self::AskFirst(b) => v.extend_from_slice(&[5, u8::from(*b)]),
        }
        Ok(())
    }

    pub fn decode_from(r: &mut Reader<'_>) -> Result<Self> {
        let at = r.offset();
        Ok(match r.u8()? {
            id @ (1 | 2 | 5) => {
                let b_at = r.offset();
                let b = match r.u8()? {
                    0 => false,
                    1 => true,
                    _ => return Err(bad(b_at)),
                };
                match id {
                    1 => Self::ReadReceipts(b),
                    2 => Self::LinkPreviews(b),
                    _ => Self::AskFirst(b),
                }
            }
            3 => Self::DisappearDefault(r.u32()?),
            4 => Self::DisplayName(read_padded(r, DISPLAY_NAME_MAX, Field::Name)?),
            _ => return Err(bad(at)),
        })
    }
}

/// `MailboxOwn`'s and `MailboxDuty`'s body length.
pub const MAILBOX_ROW_LEN: usize = 1 + ACCOUNT_ID_LEN + 32 + 1 + 8 + 8;

impl MailboxOwn {
    pub fn encode_into(&self, v: &mut Vec<u8>) -> Result<()> {
        if u32::from(self.slot) >= MAILBOXES_MAX || !(1..=3).contains(&self.state) {
            return Err(bad(0));
        }
        v.push(self.slot);
        v.extend_from_slice(&self.account_id);
        v.extend_from_slice(self.key.expose_secret());
        v.push(self.state);
        v.extend_from_slice(&self.asked_ms.to_be_bytes());
        v.extend_from_slice(&some_or_zero(self.listen_until_epoch).to_be_bytes());
        Ok(())
    }

    pub fn decode_from(r: &mut Reader<'_>) -> Result<Self> {
        let at = r.offset();
        let slot = r.u8()?;
        if u32::from(slot) >= MAILBOXES_MAX {
            return Err(bad(at));
        }
        let account_id = *r.array()?;
        let key = secret(r)?;
        let s_at = r.offset();
        let state = r.u8()?;
        if !(1..=3).contains(&state) {
            return Err(bad(s_at));
        }
        Ok(Self { slot, account_id, key, state, asked_ms: r.u64()?, listen_until_epoch: opt(r.u64()?) })
    }
}

impl MailboxDuty {
    pub fn encode_into(&self, v: &mut Vec<u8>) -> Result<()> {
        if u32::from(self.slot) >= MAILBOXES_MAX || !(1..=2).contains(&self.state) {
            return Err(bad(64));
        }
        v.extend_from_slice(&self.owner);
        v.extend_from_slice(self.key.expose_secret());
        v.push(self.slot);
        v.extend_from_slice(&self.accepted_ms.to_be_bytes());
        v.extend_from_slice(&self.last_owner_seen_ms.to_be_bytes());
        v.push(self.state);
        Ok(())
    }

    pub fn decode_from(r: &mut Reader<'_>) -> Result<Self> {
        let owner = *r.array()?;
        let key = secret(r)?;
        let at = r.offset();
        let slot = r.u8()?;
        if u32::from(slot) >= MAILBOXES_MAX {
            return Err(bad(at));
        }
        let accepted_ms = r.u64()?;
        let last_owner_seen_ms = r.u64()?;
        let s_at = r.offset();
        let state = r.u8()?;
        if !(1..=2).contains(&state) {
            return Err(bad(s_at));
        }
        Ok(Self { owner, key, slot, accepted_ms, last_owner_seen_ms, state })
    }
}

/// One item of the account-state stream (§2.5 step 3), in stream order.
#[derive(Debug)]
pub enum StateItem {
    /// `root_seed` (32).
    RootSeed(SecretKey32),
    /// The new own manifest, as signed.
    OwnManifest(Manifest),
    /// `device_id (16, not zero)`: E's own device, the one that sends this stream (kind 23,
    /// right after `OwnManifest`; a device link only).
    LinkedBy([u8; DEVICE_ID_LEN]),
    /// The prekey record of one own device (6 860).
    OwnPrekey(PrekeyRecord),
    /// `listen_until_epoch (8) ‖ AddressKeySet (318) ‖ beacon_seed (32)`.
    OwnAks(OwnAks),
    /// `ContactRow` (251).
    Contact(ContactRow),
    /// A contact's stored manifest, after its row.
    ContactManifest(Manifest),
    /// `account_id (32) ‖ prekey record (6 860)`.
    ContactPrekey { account_id: [u8; ACCOUNT_ID_LEN], record: PrekeyRecord },
    /// `account_id (32) ‖ AddressKeySet (318)`; the newest two per contact.
    ContactAks { account_id: [u8; ACCOUNT_ID_LEN], set: AddressKeySet },
    /// `InviteRow` (201).
    Invite(InviteRow),
    /// `invite_tag (8) ‖ prekey_id (4) ‖ created_s (8) ‖ seed (32) ‖ superseded_ms (8) ‖
    /// delete_after_ms (8)`.
    InvitePrekey { invite_tag: [u8; TAG_LEN], prekey_id: u32, created_s: u64, seed: SecretKey32, superseded_ms: Option<u64>, delete_after_ms: Option<u64> },
    /// `id (1) ‖ value` (fixed size per id).
    Setting(Setting),
    /// `conv_id (16) ‖ peer (32) ‖ disappearing_s (4; 0 = off)`.
    ConversationSetting { conv_id: [u8; 16], peer: [u8; ACCOUNT_ID_LEN], disappearing_s: u32 },
    /// `MailboxOwn` (82).
    MailboxOwn(MailboxOwn),
    /// `account_id (32)`: a contact the user excluded from being a mailbox.
    MailboxExclude([u8; ACCOUNT_ID_LEN]),
    /// `MailboxDuty` (82).
    MailboxDuty(MailboxDuty),
    /// `counter (8)`, below `SYNC_COUNTER_MAX`.
    SyncClock(u64),
    /// `kind (1) ‖ key_len (1) ‖ key ‖ counter (8) ‖ device_id (16) ‖ tombstone_until_ms (8) ‖
    /// undoes (24)`.
    SyncLww(SyncLww),
    /// One sync op as it is encoded, header included, of a kind that [`whole_op_kind`] names (M5c
    /// layouts §6).
    Op(Box<SyncOp>),
    /// `kind (1) ‖ key_hash (8) ‖ counter (8) ‖ device_id (16)`: a `sync_gone` row (kind 22,
    /// after the `SyncLww` rows in the stream).
    SyncGone(SyncGone),
    /// `account_id (32) ‖ until_ms (8)`: a removed contact's tombstone.
    SyncTombstone { account_id: [u8; ACCOUNT_ID_LEN], until_ms: u64 },
    /// `device_id (16) ‖ label (1 + 32) ‖ last_seen_ms (8)`.
    DeviceLabel { device_id: [u8; DEVICE_ID_LEN], label: UserText, last_seen_ms: Option<u64> },
    /// `count (4) ‖ hash (32)`: the number of records before it and the BLAKE3 hash of their
    /// encodings (`kind ‖ ver ‖ len ‖ body`, in order, padding included).
    End { count: u32, hash: [u8; 32] },
    /// Zero bytes (`DEVLINK_STATE_PAD_STEP`).
    Padding(usize),
}

pub(crate) fn put_aks(v: &mut Vec<u8>, set: &AddressKeySet) -> Result<()> {
    v.extend_from_slice(&Zeroizing::new(set.encode()?));
    Ok(())
}

pub(crate) fn get_aks(r: &mut Reader<'_>) -> Result<AddressKeySet> {
    let at = r.offset();
    AddressKeySet::decode(r.bytes(ADDRESS_KEY_SET_LEN)?).map_err(|e| WireError::new(e.kind, e.offset + at))
}

pub(crate) fn put_own_aks(v: &mut Vec<u8>, set: &OwnAddressKeySet) -> Result<()> {
    v.extend_from_slice(&Zeroizing::new(set.encode()?));
    Ok(())
}

pub(crate) fn get_own_aks(r: &mut Reader<'_>) -> Result<OwnAddressKeySet> {
    let at = r.offset();
    OwnAddressKeySet::decode(r.bytes(OWN_ADDRESS_KEY_SET_LEN)?).map_err(|e| WireError::new(e.kind, e.offset + at))
}

pub(crate) fn get_manifest(r: &mut Reader<'_>) -> Result<Manifest> {
    let at = r.offset();
    Manifest::decode(r.bytes(r.remaining())?).map_err(|e| WireError::new(e.kind, e.offset + at))
}

pub(crate) fn get_prekey(r: &mut Reader<'_>) -> Result<PrekeyRecord> {
    let at = r.offset();
    PrekeyRecord::decode(r.bytes(PREKEY_RECORD_LEN)?).map_err(|e| WireError::new(e.kind, e.offset + at))
}

impl StateItem {
    pub fn kind(&self) -> u8 {
        use state_kind::*;
        match self {
            Self::RootSeed(_) => ROOT_SEED,
            Self::OwnManifest(_) => OWN_MANIFEST,
            Self::LinkedBy(_) => LINKED_BY,
            Self::OwnPrekey(_) => OWN_PREKEY,
            Self::OwnAks(_) => OWN_AKS,
            Self::Contact(_) => CONTACT,
            Self::ContactManifest(_) => CONTACT_MANIFEST,
            Self::ContactPrekey { .. } => CONTACT_PREKEY,
            Self::ContactAks { .. } => CONTACT_AKS,
            Self::Invite(_) => INVITE,
            Self::InvitePrekey { .. } => INVITE_PREKEY,
            Self::Setting(_) => SETTING,
            Self::ConversationSetting { .. } => CONVERSATION_SETTING,
            Self::MailboxOwn(_) => MAILBOX_OWN,
            Self::MailboxExclude(_) => MAILBOX_EXCLUDE,
            Self::MailboxDuty(_) => MAILBOX_DUTY,
            Self::SyncClock(_) => SYNC_CLOCK,
            Self::SyncLww(_) => SYNC_LWW,
            Self::Op(_) => OP,
            Self::SyncGone(_) => SYNC_GONE,
            Self::SyncTombstone { .. } => SYNC_TOMBSTONE,
            Self::DeviceLabel { .. } => DEVICE_LABEL,
            Self::End { .. } => END,
            Self::Padding(_) => PADDING,
        }
    }

    /// The body's length (sizes the buffer once, so no reallocation leaves an unwiped copy).
    pub fn body_len(&self) -> usize {
        match self {
            Self::RootSeed(_) => 32,
            Self::OwnManifest(m) | Self::ContactManifest(m) => m.encoded_len(),
            Self::LinkedBy(_) => DEVICE_ID_LEN,
            Self::OwnPrekey(_) => PREKEY_RECORD_LEN,
            Self::OwnAks(_) => 8 + OWN_ADDRESS_KEY_SET_LEN,
            Self::Contact(_) => CONTACT_ROW_LEN,
            Self::ContactPrekey { .. } => ACCOUNT_ID_LEN + PREKEY_RECORD_LEN,
            Self::ContactAks { .. } => ACCOUNT_ID_LEN + ADDRESS_KEY_SET_LEN,
            Self::Invite(_) => INVITE_ROW_LEN,
            Self::InvitePrekey { .. } => INVITE_PREKEY_LEN,
            Self::Setting(s) => s.encoded_len(),
            Self::ConversationSetting { .. } => 16 + ACCOUNT_ID_LEN + 4,
            Self::MailboxOwn(_) => MAILBOX_ROW_LEN,
            Self::MailboxExclude(_) => ACCOUNT_ID_LEN,
            Self::MailboxDuty(_) => MAILBOX_ROW_LEN,
            Self::SyncClock(_) => 8,
            Self::SyncLww(l) => 2 + l.key.len() + 8 + DEVICE_ID_LEN + 8 + 8 + DEVICE_ID_LEN,
            Self::Op(o) => o.encoded_len(),
            Self::SyncGone(_) => SYNC_GONE_LEN,
            Self::SyncTombstone { .. } => ACCOUNT_ID_LEN + 8,
            Self::DeviceLabel { .. } => DEVICE_ID_LEN + 1 + DEVICE_LABEL_MAX + 8,
            Self::End { .. } => 4 + 32,
            Self::Padding(n) => *n,
        }
    }

    pub fn to_record(&self) -> Result<Record> {
        if self.body_len() > DEVLINK_SEALED_PLAIN_MAX {
            return Err(oor(Field::DevlinkLen, 0));
        }
        let mut v = Zeroizing::new(Vec::with_capacity(self.body_len()));
        match self {
            Self::RootSeed(k) => v.extend_from_slice(k.expose_secret()),
            Self::OwnManifest(m) | Self::ContactManifest(m) => v.extend_from_slice(&m.encode()?),
            Self::LinkedBy(d) => {
                if *d == [0; DEVICE_ID_LEN] {
                    return Err(oor(Field::Device, 0));
                }
                v.extend_from_slice(d);
            }
            Self::OwnPrekey(p) => v.extend_from_slice(&p.encode()),
            Self::OwnAks(a) => {
                v.extend_from_slice(&some_or_zero(a.listen_until_epoch).to_be_bytes());
                put_own_aks(&mut v, &a.set)?;
            }
            Self::Contact(c) => c.encode_into(&mut v)?,
            Self::ContactPrekey { account_id, record } => {
                v.extend_from_slice(account_id);
                v.extend_from_slice(&record.encode());
            }
            Self::ContactAks { account_id, set } => {
                v.extend_from_slice(account_id);
                put_aks(&mut v, set)?;
            }
            Self::Invite(i) => i.encode_into(&mut v)?,
            Self::InvitePrekey { invite_tag, prekey_id, created_s, seed, superseded_ms, delete_after_ms } => {
                put_invite_prekey(&mut v, invite_tag, *prekey_id, *created_s, seed, *superseded_ms, *delete_after_ms)
            }
            Self::Setting(s) => s.encode_into(&mut v)?,
            Self::ConversationSetting { conv_id, peer, disappearing_s } => {
                v.extend_from_slice(conv_id);
                v.extend_from_slice(peer);
                v.extend_from_slice(&disappearing_s.to_be_bytes());
            }
            Self::MailboxOwn(m) => m.encode_into(&mut v)?,
            Self::MailboxExclude(a) => v.extend_from_slice(a),
            Self::MailboxDuty(d) => d.encode_into(&mut v)?,
            Self::SyncClock(c) => {
                if *c >= SYNC_COUNTER_MAX {
                    return Err(bad(0));
                }
                v.extend_from_slice(&c.to_be_bytes());
            }
            Self::SyncLww(l) => {
                if !lww_kind(l.kind) || l.key.is_empty() || l.key.len() > SYNC_LWW_KEY_MAX || l.counter >= SYNC_COUNTER_MAX || !undoes_fits(l.kind, l.undoes.as_ref()) || !block_key_fits(l) {
                    return Err(bad(1));
                }
                v.push(l.kind);
                v.push(l.key.len() as u8);
                v.extend_from_slice(&l.key);
                v.extend_from_slice(&l.counter.to_be_bytes());
                v.extend_from_slice(&l.device_id);
                v.extend_from_slice(&some_or_zero(l.tombstone_until_ms).to_be_bytes());
                let u = l.undoes.unwrap_or(OpId { counter: 0, device_id: [0; DEVICE_ID_LEN] });
                v.extend_from_slice(&u.counter.to_be_bytes());
                v.extend_from_slice(&u.device_id);
            }
            Self::Op(o) => {
                if !whole_op_kind(o.body.kind()) {
                    return Err(oor(Field::SyncKind, 1));
                }
                v.extend_from_slice(&o.encode()?);
            }
            Self::SyncGone(g) => {
                if !gone_kind(g.kind) || g.counter == 0 || g.counter >= SYNC_COUNTER_MAX || g.device_id == [0; DEVICE_ID_LEN] {
                    return Err(bad(0));
                }
                v.push(g.kind);
                v.extend_from_slice(&g.key_hash);
                v.extend_from_slice(&g.counter.to_be_bytes());
                v.extend_from_slice(&g.device_id);
            }
            Self::SyncTombstone { account_id, until_ms } => {
                v.extend_from_slice(account_id);
                v.extend_from_slice(&until_ms.to_be_bytes());
            }
            Self::DeviceLabel { device_id, label, last_seen_ms } => {
                v.extend_from_slice(device_id);
                write_padded(&mut v, &label.0, DEVICE_LABEL_MAX, Field::DeviceLabel)?;
                v.extend_from_slice(&some_or_zero(*last_seen_ms).to_be_bytes());
            }
            Self::End { count, hash } => {
                v.extend_from_slice(&count.to_be_bytes());
                v.extend_from_slice(hash);
            }
            Self::Padding(n) => v.resize(*n, 0),
        }
        record(self.kind(), v)
    }

    pub fn from_record(rec: &Record) -> Result<Self> {
        use state_kind::*;
        let mut r = Reader::new(&rec.body);
        let r = &mut r;
        let item = match rec.kind {
            ROOT_SEED => Self::RootSeed(secret(r)?),
            OWN_MANIFEST => Self::OwnManifest(get_manifest(r)?),
            LINKED_BY => Self::LinkedBy(nonzero_id(r, Field::Device)?),
            OWN_PREKEY => Self::OwnPrekey(get_prekey(r)?),
            OWN_AKS => {
                let listen_until_epoch = opt(r.u64()?);
                Self::OwnAks(OwnAks { listen_until_epoch, set: get_own_aks(r)? })
            }
            CONTACT => Self::Contact(ContactRow::decode_from(r)?),
            CONTACT_MANIFEST => Self::ContactManifest(get_manifest(r)?),
            CONTACT_PREKEY => Self::ContactPrekey { account_id: *r.array()?, record: get_prekey(r)? },
            CONTACT_AKS => Self::ContactAks { account_id: *r.array()?, set: get_aks(r)? },
            INVITE => Self::Invite(InviteRow::decode_from(r)?),
            INVITE_PREKEY => {
                let (invite_tag, prekey_id, created_s, seed, superseded_ms, delete_after_ms) = get_invite_prekey(r)?;
                Self::InvitePrekey { invite_tag, prekey_id, created_s, seed, superseded_ms, delete_after_ms }
            }
            SETTING => Self::Setting(Setting::decode_from(r)?),
            CONVERSATION_SETTING => Self::ConversationSetting { conv_id: nonzero_id(r, Field::DevlinkValue)?, peer: *r.array()?, disappearing_s: r.u32()? },
            MAILBOX_OWN => Self::MailboxOwn(MailboxOwn::decode_from(r)?),
            MAILBOX_EXCLUDE => Self::MailboxExclude(*r.array()?),
            MAILBOX_DUTY => Self::MailboxDuty(MailboxDuty::decode_from(r)?),
            SYNC_CLOCK => {
                let c = r.u64()?;
                if c >= SYNC_COUNTER_MAX {
                    return Err(bad(0));
                }
                Self::SyncClock(c)
            }
            SYNC_LWW => {
                let k_at = r.offset();
                let kind = r.u8()?;
                if !lww_kind(kind) {
                    return Err(bad(k_at));
                }
                let at = r.offset();
                let n = usize::from(r.u8()?);
                if n == 0 || n > SYNC_LWW_KEY_MAX {
                    return Err(bad(at));
                }
                let key = r.bytes(n)?.to_vec();
                let c_at = r.offset();
                let counter = r.u64()?;
                if counter >= SYNC_COUNTER_MAX {
                    return Err(bad(c_at));
                }
                let device_id = nonzero_id(r, Field::Device)?;
                let tombstone_until_ms = opt(r.u64()?);
                let u_at = r.offset();
                let u = OpId { counter: r.u64()?, device_id: *r.array()? };
                let undoes = (u.counter != 0 || u.device_id != [0; DEVICE_ID_LEN]).then_some(u);
                if !undoes_fits(kind, undoes.as_ref()) {
                    return Err(bad(u_at));
                }
                let l = SyncLww { kind, key, counter, device_id, tombstone_until_ms, undoes };
                if !block_key_fits(&l) {
                    return Err(bad(at));
                }
                Self::SyncLww(l)
            }
            OP => {
                let o = SyncOp::decode(r.bytes(r.remaining())?)?;
                if !whole_op_kind(o.body.kind()) {
                    return Err(oor(Field::SyncKind, 1));
                }
                Self::Op(Box::new(o))
            }
            SYNC_GONE => {
                let k_at = r.offset();
                let kind = r.u8()?;
                if !gone_kind(kind) {
                    return Err(bad(k_at));
                }
                let key_hash = *r.array()?;
                let c_at = r.offset();
                let counter = r.u64()?;
                if counter == 0 || counter >= SYNC_COUNTER_MAX {
                    return Err(bad(c_at));
                }
                Self::SyncGone(SyncGone { kind, key_hash, counter, device_id: nonzero_id(r, Field::Device)? })
            }
            SYNC_TOMBSTONE => Self::SyncTombstone { account_id: *r.array()?, until_ms: r.u64()? },
            DEVICE_LABEL => Self::DeviceLabel {
                device_id: nonzero_id(r, Field::Device)?,
                label: read_padded(r, DEVICE_LABEL_MAX, Field::DeviceLabel)?,
                last_seen_ms: opt(r.u64()?),
            },
            END => Self::End { count: r.u32()?, hash: *r.array()? },
            PADDING => {
                let n = r.remaining();
                r.zeros(n, ErrorKind::PaddingNonZero)?;
                Self::Padding(n)
            }
            _ => return Err(oor(Field::DevlinkRecordKind, 0)),
        };
        if r.remaining() != 0 {
            return Err(r.err(ErrorKind::TrailingBytes));
        }
        Ok(item)
    }
}

// ------------------------------------------------------------------------------ history items

/// A message row (§2.7; M1b, M3 §6). The body may continue in `MessageMore` records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageHead {
    pub conv_id: [u8; 16],
    pub message_id: [u8; 8],
    pub sender_account: [u8; ACCOUNT_ID_LEN],
    pub sender_device: [u8; DEVICE_ID_LEN],
    pub sent_ms: u64,
    pub received_ms: u64,
    pub content_type: u8,
    pub state: u8,
    /// 0 queued, 1 carried, 2 delivered, 3 read.
    pub delivery: u8,
    pub edited: bool,
    pub deleted: bool,
    pub read_ms: Option<u64>,
    /// Absolute; records whose time has passed are not sent.
    pub expires_ms: Option<u64>,
    pub graph_pos: u64,
    /// The whole body's length.
    pub body_len: u32,
    /// Its first part, at most `body_len` bytes.
    pub body: UserText,
}

/// Fixed part of a `Message` record, before the first body bytes.
pub const MESSAGE_HEAD_LEN: usize = 16 + 8 + ACCOUNT_ID_LEN + DEVICE_ID_LEN + 8 + 8 + 1 + 1 + 1 + 1 + 8 + 8 + 8 + 4;

/// One item of the history copy (§2.7): per conversation its row, then its messages in
/// `graph_pos` order with their reactions and parent edges.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryItem {
    /// `conv_id (16) ‖ kind (1: 1 one-to-one) ‖ peer (32) ‖ disappearing_s (4; 0 = off)`.
    Conversation { conv_id: [u8; 16], kind: u8, peer: [u8; ACCOUNT_ID_LEN], disappearing_s: u32 },
    /// `MessageHead` (`MESSAGE_HEAD_LEN` ‖ the first body bytes).
    Message(MessageHead),
    /// `conv_id (16) ‖ message_id (8) ‖ offset (4) ‖ data (≥ 1)`: more of the body.
    MessageMore { conv_id: [u8; 16], message_id: [u8; 8], offset: u32, data: UserText },
    /// `conv_id (16) ‖ target (8) ‖ account (32) ‖ op (1: 1 add, 2 remove) ‖ graph_pos (8) ‖
    /// emoji_len (1, ≥ 1) ‖ emoji`.
    Reaction { conv_id: [u8; 16], target: [u8; 8], account: [u8; ACCOUNT_ID_LEN], add: bool, graph_pos: u64, emoji: UserText },
    /// `conv_id (16) ‖ message_id (8) ‖ parent_id (8)`.
    ParentEdge { conv_id: [u8; 16], message_id: [u8; 8], parent_id: [u8; 8] },
}

const MSG_FLAG_EDITED: u8 = 1;
const MSG_FLAG_DELETED: u8 = 2;

impl HistoryItem {
    pub fn kind(&self) -> u8 {
        use history_kind::*;
        match self {
            Self::Conversation { .. } => CONVERSATION,
            Self::Message(_) => MESSAGE,
            Self::MessageMore { .. } => MESSAGE_MORE,
            Self::Reaction { .. } => REACTION,
            Self::ParentEdge { .. } => PARENT_EDGE,
        }
    }

    /// The body's length (sizes the buffer once).
    pub fn body_len(&self) -> usize {
        match self {
            Self::Conversation { .. } => 16 + 1 + ACCOUNT_ID_LEN + 4,
            Self::Message(m) => MESSAGE_HEAD_LEN + m.body.len(),
            Self::MessageMore { data, .. } => 16 + 8 + 4 + data.len(),
            Self::Reaction { emoji, .. } => 16 + 8 + ACCOUNT_ID_LEN + 1 + 8 + 1 + emoji.len(),
            Self::ParentEdge { .. } => 16 + 8 + 8,
        }
    }

    pub fn to_record(&self) -> Result<Record> {
        if self.body_len() > DEVLINK_SEALED_PLAIN_MAX {
            return Err(oor(Field::DevlinkLen, 0));
        }
        let mut v = Zeroizing::new(Vec::with_capacity(self.body_len()));
        match self {
            Self::Conversation { conv_id, kind, peer, disappearing_s } => {
                if *kind != 1 {
                    return Err(bad(16));
                }
                v.extend_from_slice(conv_id);
                v.push(*kind);
                v.extend_from_slice(peer);
                v.extend_from_slice(&disappearing_s.to_be_bytes());
            }
            Self::Message(m) => {
                if m.delivery > 3 || m.body.len() > m.body_len as usize {
                    return Err(bad(0));
                }
                v.extend_from_slice(&m.conv_id);
                v.extend_from_slice(&m.message_id);
                v.extend_from_slice(&m.sender_account);
                v.extend_from_slice(&m.sender_device);
                v.extend_from_slice(&m.sent_ms.to_be_bytes());
                v.extend_from_slice(&m.received_ms.to_be_bytes());
                v.push(m.content_type);
                v.push(m.state);
                v.push(m.delivery);
                v.push(if m.edited { MSG_FLAG_EDITED } else { 0 } | if m.deleted { MSG_FLAG_DELETED } else { 0 });
                v.extend_from_slice(&some_or_zero(m.read_ms).to_be_bytes());
                v.extend_from_slice(&some_or_zero(m.expires_ms).to_be_bytes());
                v.extend_from_slice(&m.graph_pos.to_be_bytes());
                v.extend_from_slice(&m.body_len.to_be_bytes());
                v.extend_from_slice(&m.body.0);
            }
            Self::MessageMore { conv_id, message_id, offset, data } => {
                if data.is_empty() {
                    return Err(bad(28));
                }
                v.extend_from_slice(conv_id);
                v.extend_from_slice(message_id);
                v.extend_from_slice(&offset.to_be_bytes());
                v.extend_from_slice(&data.0);
            }
            Self::Reaction { conv_id, target, account, add, graph_pos, emoji } => {
                if emoji.is_empty() || emoji.len() > REACTION_EMOJI_MAX {
                    return Err(bad(65));
                }
                v.extend_from_slice(conv_id);
                v.extend_from_slice(target);
                v.extend_from_slice(account);
                v.push(if *add { 1 } else { 2 });
                v.extend_from_slice(&graph_pos.to_be_bytes());
                v.push(emoji.len() as u8);
                v.extend_from_slice(&emoji.0);
            }
            Self::ParentEdge { conv_id, message_id, parent_id } => {
                v.extend_from_slice(conv_id);
                v.extend_from_slice(message_id);
                v.extend_from_slice(parent_id);
            }
        }
        record(self.kind(), v)
    }

    pub fn from_record(rec: &Record) -> Result<Self> {
        use history_kind::*;
        let mut r = Reader::new(&rec.body);
        let r = &mut r;
        let item = match rec.kind {
            CONVERSATION => {
                let conv_id = nonzero_id(r, Field::DevlinkValue)?;
                let at = r.offset();
                let kind = r.u8()?;
                if kind != 1 {
                    return Err(bad(at));
                }
                Self::Conversation { conv_id, kind, peer: *r.array()?, disappearing_s: r.u32()? }
            }
            MESSAGE => {
                let conv_id = nonzero_id(r, Field::DevlinkValue)?;
                let message_id = *r.array()?;
                let sender_account = *r.array()?;
                let sender_device = *r.array()?;
                let sent_ms = r.u64()?;
                let received_ms = r.u64()?;
                let content_type = r.u8()?;
                let state = r.u8()?;
                let d_at = r.offset();
                let delivery = r.u8()?;
                if delivery > 3 {
                    return Err(bad(d_at));
                }
                let f_at = r.offset();
                let flags = r.u8()?;
                if flags & !(MSG_FLAG_EDITED | MSG_FLAG_DELETED) != 0 {
                    return Err(WireError::new(ErrorKind::ReservedNonZero, f_at));
                }
                let read_ms = opt(r.u64()?);
                let expires_ms = opt(r.u64()?);
                let graph_pos = r.u64()?;
                let l_at = r.offset();
                let body_len = r.u32()?;
                if r.remaining() > body_len as usize {
                    return Err(oor(Field::DevlinkLen, l_at));
                }
                let body = UserText(r.bytes(r.remaining())?.to_vec());
                Self::Message(MessageHead {
                    conv_id,
                    message_id,
                    sender_account,
                    sender_device,
                    sent_ms,
                    received_ms,
                    content_type,
                    state,
                    delivery,
                    edited: flags & MSG_FLAG_EDITED != 0,
                    deleted: flags & MSG_FLAG_DELETED != 0,
                    read_ms,
                    expires_ms,
                    graph_pos,
                    body_len,
                    body,
                })
            }
            MESSAGE_MORE => {
                let conv_id = nonzero_id(r, Field::DevlinkValue)?;
                let message_id = *r.array()?;
                let offset = r.u32()?;
                if r.remaining() == 0 {
                    return Err(r.err(ErrorKind::Truncated));
                }
                Self::MessageMore { conv_id, message_id, offset, data: UserText(r.bytes(r.remaining())?.to_vec()) }
            }
            REACTION => {
                let conv_id = nonzero_id(r, Field::DevlinkValue)?;
                let target = *r.array()?;
                let account = *r.array()?;
                let at = r.offset();
                let add = match r.u8()? {
                    1 => true,
                    2 => false,
                    _ => return Err(bad(at)),
                };
                let graph_pos = r.u64()?;
                let e_at = r.offset();
                let n = usize::from(r.u8()?);
                if n == 0 {
                    return Err(bad(e_at));
                }
                Self::Reaction { conv_id, target, account, add, graph_pos, emoji: UserText(r.bytes(n)?.to_vec()) }
            }
            PARENT_EDGE => Self::ParentEdge { conv_id: nonzero_id(r, Field::DevlinkValue)?, message_id: *r.array()?, parent_id: *r.array()? },
            _ => return Err(oor(Field::DevlinkRecordKind, 0)),
        };
        if r.remaining() != 0 {
            return Err(r.err(ErrorKind::TrailingBytes));
        }
        Ok(item)
    }
}
