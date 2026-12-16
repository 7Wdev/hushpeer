//! Own-device sync ops and the mailbox content types (M5a spec §4.2, §5.2, §6.1, §7.4).
//!
//! A [`SyncOp`] is the payload of a `SYNC` (0x15) content object, sent only to the account's own
//! other devices: `ver (1) ‖ kind (1) ‖ counter (8) ‖ device_id (16) ‖ len (4) ‖ body`. Each
//! body reuses the layout of the matching state record (`devrecord`, §7.3), so a field means the
//! same in a link transfer and in a sync op. A body is fixed-size or carries its own lengths, and
//! every parser rejects trailing bytes.
//!
//! The receiver rules that need state (the sender is a device of the current own manifest and is
//! the op's `device_id`, `SYNC_COUNTER_JUMP`, last writer wins per key, block wins over a
//! concurrent unblock, tombstones) are in `hp-identity`, not here. This module checks only what
//! the bytes alone can show, including `counter < SYNC_COUNTER_MAX`.
//!
//! Secrets (a contact's `reintro_secret`, invite seeds, mailbox keys) are `SecretKey32`; the
//! encoders build into one `Zeroizing` buffer sized once.

use zeroize::Zeroizing;

use crate::codec::Reader;
use crate::consts::{
    ACCOUNT_ID_LEN, ADDRESS_KEY_SET_LEN, OWN_ADDRESS_KEY_SET_LEN, BACKUP_PIECES_MAX, DEVICE_ID_LEN, DEVICE_LABEL_MAX, DISPLAY_NAME_MAX, MAILBOXES_MAX,
    MAILBOX_QUOTA_PER_OWNER, MANIFEST_MAX_LEN, MANIFEST_MIN_LEN, PREKEY_RECORD_LEN, SYNC_COUNTER_MAX, TAG_LEN,
};
use crate::devrecord::{
    get_aks, get_invite_prekey, get_own_aks, get_prekey, nonzero_id, put_aks, put_own_aks, put_invite_prekey, read_padded, secret, write_padded, ContactRow,
    InviteRow, MailboxDuty, MailboxOwn, Setting, UserText, CONTACT_ROW_LEN, INVITE_PREKEY_LEN, INVITE_ROW_LEN, MAILBOX_ROW_LEN,
};
use crate::backup::BackupPiece;
use crate::error::{ErrorKind, Field, Result, WireError};
use crate::identity::{AddressKeySet, OwnAddressKeySet, SecretKey32};
use crate::manifest::{Manifest, PrekeyRecord};

/// `ver` of a `SyncOp` and of the mailbox content bodies.
pub const SYNC_VERSION: u8 = 0x01;
/// `ver ‖ kind ‖ counter ‖ device_id ‖ len`.
pub const SYNC_HEADER_LEN: usize = 1 + 1 + 8 + DEVICE_ID_LEN + 4;
/// Largest encoded `SyncOp`: one content payload (u16 length).
pub const SYNC_OP_MAX: usize = u16::MAX as usize;

/// `SyncOp` kinds (§4.2). Each names the key the receiver keeps the newest op for.
pub mod sync_kind {
    /// Key `account_id`.
    pub const CONTACT_ADDED: u8 = 1;
    /// Key `account_id`, `device_id` of the record (provisional: one record per op, §7.4).
    pub const CONTACT_PREKEY: u8 = 2;
    /// Key `account_id`.
    pub const CONTACT_UPDATE: u8 = 3;
    /// Key `account_id`; a tombstone for `SYNC_TOMBSTONE`.
    pub const CONTACT_REMOVED: u8 = 4;
    /// Key `account_id`.
    pub const BLOCK: u8 = 5;
    /// Key `account_id`; applies only if it names the newest `Block` op stored for it.
    pub const UNBLOCK: u8 = 6;
    /// Own `account_id`; the highest `aks_version` wins.
    pub const AKS_UPDATE: u8 = 7;
    /// Key `invite_tag`.
    pub const INVITE_CREATED: u8 = 8;
    /// Key `invite_tag`.
    pub const INVITE_CHANGED: u8 = 9;
    /// Key `invite_tag ‖ prekey_id` (provisional: one prekey per op, §7.4).
    pub const INVITE_PREKEY: u8 = 10;
    /// Key `invite_tag`.
    pub const INVITE_REVOKED: u8 = 11;
    /// Key `request_id`.
    pub const REQUEST_DONE: u8 = 12;
    /// Key the setting id.
    pub const SETTING: u8 = 13;
    /// Key `conv_id`.
    pub const CONVERSATION_SETTING: u8 = 14;
    /// Key `slot`.
    pub const MAILBOX_CHOICE: u8 = 15;
    /// Key `account_id`: the user's exclusion list (§5.1).
    pub const MAILBOX_EXCLUDE: u8 = 16;
    /// Key owner `account_id`.
    pub const MAILBOX_DUTY: u8 = 17;
    /// Key `device_id`.
    pub const DEVICE_LABEL: u8 = 18;
    /// Key `week`.
    pub const BACKUP_POSTED: u8 = 19;
    /// Key `account_id`: ALGORITHMS §10 rings, merged by OR (§5.2; provisional).
    pub const CONTACT_PRESENCE: u8 = 20;
}

fn oor(f: Field, at: usize) -> WireError {
    WireError::new(ErrorKind::OutOfRange(f), at)
}

fn flag(r: &mut Reader<'_>) -> Result<bool> {
    let at = r.offset();
    match r.u8()? {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(oor(Field::DevlinkValue, at)),
    }
}

fn counter(r: &mut Reader<'_>) -> Result<u64> {
    let at = r.offset();
    let c = r.u64()?;
    if c == 0 || c >= SYNC_COUNTER_MAX {
        return Err(oor(Field::SyncCounter, at));
    }
    Ok(c)
}

fn slot(r: &mut Reader<'_>) -> Result<u8> {
    let at = r.offset();
    let s = r.u8()?;
    if u32::from(s) >= MAILBOXES_MAX {
        return Err(oor(Field::MailboxSlot, at));
    }
    Ok(s)
}

/// A sync op's identity: ops are ordered by `counter`, then `device_id` (§4.2). The derived
/// order is exactly that.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpId {
    /// `1..SYNC_COUNTER_MAX`.
    pub counter: u64,
    /// The device that made the op; never all zero.
    pub device_id: [u8; DEVICE_ID_LEN],
}

impl OpId {
    fn check(&self) -> Result<()> {
        if self.counter == 0 || self.counter >= SYNC_COUNTER_MAX {
            return Err(oor(Field::SyncCounter, 2));
        }
        if self.device_id == [0; DEVICE_ID_LEN] {
            return Err(oor(Field::Device, 10));
        }
        Ok(())
    }

    fn put(&self, v: &mut Vec<u8>) {
        v.extend_from_slice(&self.counter.to_be_bytes());
        v.extend_from_slice(&self.device_id);
    }

    fn get(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self { counter: counter(r)?, device_id: nonzero_id(r, Field::Device)? })
    }
}

/// `ContactAdded` (§4.2): `ContactRow (251) ‖ manifest_len (4) ‖ manifest ‖ aks_count (1, 1..=2) ‖
/// AddressKeySet × aks_count`. The contact's prekey records follow as `ContactPrekey` ops.
#[derive(Debug)]
pub struct ContactAdded {
    pub row: ContactRow,
    pub manifest: Manifest,
    /// The newest one or two address key sets, newest first.
    pub aks: Vec<AddressKeySet>,
}

/// ALGORITHMS §10 inputs for one contact, 14 days (§5.2, §7.7 `contact_presence`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContactPresence {
    pub account_id: [u8; ACCOUNT_ID_LEN],
    /// 336 hour bits.
    pub hours: [u8; 42],
    /// 14 daily encounter counts.
    pub meets: [u8; 14],
    /// 336 hour bits with an unmetered internet link.
    pub unmetered: [u8; 42],
    /// The hour (since the Unix epoch) of the newest bit.
    pub ring_hour: u64,
}

/// The body of one sync op, by kind (§4.2).
#[derive(Debug)]
pub enum SyncBody {
    ContactAdded(ContactAdded),
    /// `account_id (32) ‖ prekey record (6 860)`.
    ContactPrekey { account_id: [u8; ACCOUNT_ID_LEN], record: PrekeyRecord },
    /// `account_id (32) ‖ nickname (1 + 64) ‖ verified (1)`.
    ContactUpdate { account_id: [u8; ACCOUNT_ID_LEN], nickname: UserText, verified: bool },
    /// `account_id (32)`.
    ContactRemoved { account_id: [u8; ACCOUNT_ID_LEN] },
    /// `account_id (32) ‖ blocked_ms (8) ‖ source (1: 1 contact, 2 group member, 3 request)`.
    Block { account_id: [u8; ACCOUNT_ID_LEN], blocked_ms: u64, source: u8 },
    /// `undone counter (8) ‖ undone device_id (16) ‖ account_id (32)`: the `Block` op it undoes.
    Unblock { undoes: OpId, account_id: [u8; ACCOUNT_ID_LEN] },
    /// The new own address key set with its `beacon_seed` (318 + 32).
    AksUpdate(OwnAddressKeySet),
    /// `InviteRow` (169).
    InviteCreated(InviteRow),
    /// `InviteRow` (169).
    InviteChanged(InviteRow),
    /// `invite_tag (8) ‖ prekey_id (4) ‖ created_s (8) ‖ seed (32) ‖ superseded_ms (8) ‖
    /// delete_after_ms (8)`.
    InvitePrekey { invite_tag: [u8; TAG_LEN], prekey_id: u32, created_s: u64, seed: SecretKey32, superseded_ms: Option<u64>, delete_after_ms: Option<u64> },
    /// `invite_tag (8)`.
    InviteRevoked { invite_tag: [u8; TAG_LEN] },
    /// `request_id (16)`.
    RequestDone { request_id: [u8; 16] },
    /// `id (1) ‖ value`.
    Setting(Setting),
    /// `conv_id (16) ‖ peer (32) ‖ disappearing_s (4; 0 = off)`.
    ConversationSetting { conv_id: [u8; 16], peer: [u8; ACCOUNT_ID_LEN], disappearing_s: u32 },
    /// `MailboxOwn` (82).
    MailboxChoice(MailboxOwn),
    /// `account_id (32) ‖ excluded (1)`.
    MailboxExclude { account_id: [u8; ACCOUNT_ID_LEN], excluded: bool },
    /// `MailboxDuty` (82).
    MailboxDuty(MailboxDuty),
    /// `device_id (16) ‖ label (1 + 32)`.
    DeviceLabel { device_id: [u8; DEVICE_ID_LEN], label: UserText },
    /// `week (4) ‖ posted_ms (8)`.
    BackupPosted { week: u32, posted_ms: u64 },
    /// `account_id (32) ‖ hours (42) ‖ meets (14) ‖ unmetered (42) ‖ ring_hour (8)`.
    ContactPresence(ContactPresence),
}

impl SyncBody {
    pub fn kind(&self) -> u8 {
        use sync_kind::*;
        match self {
            Self::ContactAdded(_) => CONTACT_ADDED,
            Self::ContactPrekey { .. } => CONTACT_PREKEY,
            Self::ContactUpdate { .. } => CONTACT_UPDATE,
            Self::ContactRemoved { .. } => CONTACT_REMOVED,
            Self::Block { .. } => BLOCK,
            Self::Unblock { .. } => UNBLOCK,
            Self::AksUpdate(_) => AKS_UPDATE,
            Self::InviteCreated(_) => INVITE_CREATED,
            Self::InviteChanged(_) => INVITE_CHANGED,
            Self::InvitePrekey { .. } => INVITE_PREKEY,
            Self::InviteRevoked { .. } => INVITE_REVOKED,
            Self::RequestDone { .. } => REQUEST_DONE,
            Self::Setting(_) => SETTING,
            Self::ConversationSetting { .. } => CONVERSATION_SETTING,
            Self::MailboxChoice(_) => MAILBOX_CHOICE,
            Self::MailboxExclude { .. } => MAILBOX_EXCLUDE,
            Self::MailboxDuty(_) => MAILBOX_DUTY,
            Self::DeviceLabel { .. } => DEVICE_LABEL,
            Self::BackupPosted { .. } => BACKUP_POSTED,
            Self::ContactPresence(_) => CONTACT_PRESENCE,
        }
    }

    pub fn body_len(&self) -> usize {
        match self {
            Self::ContactAdded(c) => CONTACT_ROW_LEN + 4 + c.manifest.encoded_len() + 1 + c.aks.len() * ADDRESS_KEY_SET_LEN,
            Self::ContactPrekey { .. } => ACCOUNT_ID_LEN + PREKEY_RECORD_LEN,
            Self::ContactUpdate { .. } => ACCOUNT_ID_LEN + 1 + DISPLAY_NAME_MAX + 1,
            Self::ContactRemoved { .. } => ACCOUNT_ID_LEN,
            Self::Block { .. } => ACCOUNT_ID_LEN + 8 + 1,
            Self::Unblock { .. } => 8 + DEVICE_ID_LEN + ACCOUNT_ID_LEN,
            Self::AksUpdate(_) => OWN_ADDRESS_KEY_SET_LEN,
            Self::InviteCreated(_) | Self::InviteChanged(_) => INVITE_ROW_LEN,
            Self::InvitePrekey { .. } => INVITE_PREKEY_LEN,
            Self::InviteRevoked { .. } => TAG_LEN,
            Self::RequestDone { .. } => 16,
            Self::Setting(s) => s.encoded_len(),
            Self::ConversationSetting { .. } => 16 + ACCOUNT_ID_LEN + 4,
            Self::MailboxChoice(_) | Self::MailboxDuty(_) => MAILBOX_ROW_LEN,
            Self::MailboxExclude { .. } => ACCOUNT_ID_LEN + 1,
            Self::DeviceLabel { .. } => DEVICE_ID_LEN + 1 + DEVICE_LABEL_MAX,
            Self::BackupPosted { .. } => 4 + 8,
            Self::ContactPresence(_) => ACCOUNT_ID_LEN + 42 + 14 + 42 + 8,
        }
    }

    fn encode_into(&self, v: &mut Vec<u8>) -> Result<()> {
        match self {
            Self::ContactAdded(c) => {
                if c.aks.is_empty() || c.aks.len() > 2 {
                    return Err(oor(Field::DevlinkValue, SYNC_HEADER_LEN + CONTACT_ROW_LEN));
                }
                c.row.encode_into(v)?;
                let m = c.manifest.encode()?;
                v.extend_from_slice(&(m.len() as u32).to_be_bytes());
                v.extend_from_slice(&m);
                v.push(c.aks.len() as u8);
                for a in &c.aks {
                    put_aks(v, a)?;
                }
            }
            Self::ContactPrekey { account_id, record } => {
                v.extend_from_slice(account_id);
                v.extend_from_slice(&record.encode());
            }
            Self::ContactUpdate { account_id, nickname, verified } => {
                v.extend_from_slice(account_id);
                write_padded(v, &nickname.0, DISPLAY_NAME_MAX, Field::Name)?;
                v.push(u8::from(*verified));
            }
            Self::ContactRemoved { account_id } => v.extend_from_slice(account_id),
            Self::Block { account_id, blocked_ms, source } => {
                if !(1..=3).contains(source) {
                    return Err(oor(Field::DevlinkValue, SYNC_HEADER_LEN + 40));
                }
                v.extend_from_slice(account_id);
                v.extend_from_slice(&blocked_ms.to_be_bytes());
                v.push(*source);
            }
            Self::Unblock { undoes, account_id } => {
                undoes.check()?;
                undoes.put(v);
                v.extend_from_slice(account_id);
            }
            Self::AksUpdate(a) => put_own_aks(v, a)?,
            Self::InviteCreated(i) | Self::InviteChanged(i) => i.encode_into(v)?,
            Self::InvitePrekey { invite_tag, prekey_id, created_s, seed, superseded_ms, delete_after_ms } => {
                put_invite_prekey(v, invite_tag, *prekey_id, *created_s, seed, *superseded_ms, *delete_after_ms)
            }
            Self::InviteRevoked { invite_tag } => v.extend_from_slice(invite_tag),
            Self::RequestDone { request_id } => v.extend_from_slice(request_id),
            Self::Setting(s) => s.encode_into(v)?,
            Self::ConversationSetting { conv_id, peer, disappearing_s } => {
                if conv_id == &[0; 16] {
                    return Err(oor(Field::DevlinkValue, SYNC_HEADER_LEN));
                }
                v.extend_from_slice(conv_id);
                v.extend_from_slice(peer);
                v.extend_from_slice(&disappearing_s.to_be_bytes());
            }
            Self::MailboxChoice(m) => m.encode_into(v)?,
            Self::MailboxExclude { account_id, excluded } => {
                v.extend_from_slice(account_id);
                v.push(u8::from(*excluded));
            }
            Self::MailboxDuty(d) => d.encode_into(v)?,
            Self::DeviceLabel { device_id, label } => {
                if device_id == &[0; DEVICE_ID_LEN] {
                    return Err(oor(Field::Device, SYNC_HEADER_LEN));
                }
                v.extend_from_slice(device_id);
                write_padded(v, &label.0, DEVICE_LABEL_MAX, Field::DeviceLabel)?;
            }
            Self::BackupPosted { week, posted_ms } => {
                v.extend_from_slice(&week.to_be_bytes());
                v.extend_from_slice(&posted_ms.to_be_bytes());
            }
            Self::ContactPresence(p) => {
                v.extend_from_slice(&p.account_id);
                v.extend_from_slice(&p.hours);
                v.extend_from_slice(&p.meets);
                v.extend_from_slice(&p.unmetered);
                v.extend_from_slice(&p.ring_hour.to_be_bytes());
            }
        }
        Ok(())
    }

    fn decode_from(kind: u8, r: &mut Reader<'_>) -> Result<Self> {
        use sync_kind::*;
        Ok(match kind {
            CONTACT_ADDED => {
                let row = ContactRow::decode_from(r)?;
                let at = r.offset();
                let n = r.u32()? as usize;
                if !(MANIFEST_MIN_LEN..=MANIFEST_MAX_LEN).contains(&n) {
                    return Err(oor(Field::SyncLen, at));
                }
                let m_at = r.offset();
                let manifest = Manifest::decode(r.bytes(n)?).map_err(|e| WireError::new(e.kind, e.offset + m_at))?;
                let c_at = r.offset();
                let count = r.u8()?;
                if !(1..=2).contains(&count) {
                    return Err(oor(Field::DevlinkValue, c_at));
                }
                let mut aks = Vec::with_capacity(usize::from(count));
                for _ in 0..count {
                    aks.push(get_aks(r)?);
                }
                Self::ContactAdded(ContactAdded { row, manifest, aks })
            }
            CONTACT_PREKEY => Self::ContactPrekey { account_id: *r.array()?, record: get_prekey(r)? },
            CONTACT_UPDATE => {
                Self::ContactUpdate { account_id: *r.array()?, nickname: read_padded(r, DISPLAY_NAME_MAX, Field::Name)?, verified: flag(r)? }
            }
            CONTACT_REMOVED => Self::ContactRemoved { account_id: *r.array()? },
            BLOCK => {
                let account_id = *r.array()?;
                let blocked_ms = r.u64()?;
                let at = r.offset();
                let source = r.u8()?;
                if !(1..=3).contains(&source) {
                    return Err(oor(Field::DevlinkValue, at));
                }
                Self::Block { account_id, blocked_ms, source }
            }
            UNBLOCK => Self::Unblock { undoes: OpId::get(r)?, account_id: *r.array()? },
            AKS_UPDATE => Self::AksUpdate(get_own_aks(r)?),
            INVITE_CREATED => Self::InviteCreated(InviteRow::decode_from(r)?),
            INVITE_CHANGED => Self::InviteChanged(InviteRow::decode_from(r)?),
            INVITE_PREKEY => {
                let (invite_tag, prekey_id, created_s, seed, superseded_ms, delete_after_ms) = get_invite_prekey(r)?;
                Self::InvitePrekey { invite_tag, prekey_id, created_s, seed, superseded_ms, delete_after_ms }
            }
            INVITE_REVOKED => Self::InviteRevoked { invite_tag: *r.array()? },
            REQUEST_DONE => Self::RequestDone { request_id: *r.array()? },
            SETTING => Self::Setting(Setting::decode_from(r)?),
            CONVERSATION_SETTING => {
                Self::ConversationSetting { conv_id: nonzero_id(r, Field::DevlinkValue)?, peer: *r.array()?, disappearing_s: r.u32()? }
            }
            MAILBOX_CHOICE => Self::MailboxChoice(MailboxOwn::decode_from(r)?),
            MAILBOX_EXCLUDE => Self::MailboxExclude { account_id: *r.array()?, excluded: flag(r)? },
            MAILBOX_DUTY => Self::MailboxDuty(MailboxDuty::decode_from(r)?),
            DEVICE_LABEL => {
                Self::DeviceLabel { device_id: nonzero_id(r, Field::Device)?, label: read_padded(r, DEVICE_LABEL_MAX, Field::DeviceLabel)? }
            }
            BACKUP_POSTED => Self::BackupPosted { week: r.u32()?, posted_ms: r.u64()? },
            CONTACT_PRESENCE => Self::ContactPresence(ContactPresence {
                account_id: *r.array()?,
                hours: *r.array()?,
                meets: *r.array()?,
                unmetered: *r.array()?,
                ring_hour: r.u64()?,
            }),
            _ => return Err(oor(Field::SyncKind, 1)),
        })
    }
}

/// One sync op (§4.2, §7.4).
#[derive(Debug)]
pub struct SyncOp {
    pub id: OpId,
    pub body: SyncBody,
}

impl SyncOp {
    pub fn encoded_len(&self) -> usize {
        SYNC_HEADER_LEN + self.body.body_len()
    }

    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        self.id.check()?;
        let len = self.encoded_len();
        if len > SYNC_OP_MAX {
            return Err(oor(Field::SyncLen, SYNC_HEADER_LEN - 4));
        }
        let mut v = Zeroizing::new(Vec::with_capacity(len));
        v.push(SYNC_VERSION);
        v.push(self.body.kind());
        self.id.put(&mut v);
        v.extend_from_slice(&(self.body.body_len() as u32).to_be_bytes());
        self.body.encode_into(&mut v)?;
        debug_assert_eq!(v.len(), len);
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        if input.len() > SYNC_OP_MAX {
            return Err(oor(Field::SyncLen, 0));
        }
        let mut r = Reader::new(input);
        if r.u8()? != SYNC_VERSION {
            return Err(WireError::new(ErrorKind::UnknownVersion, 0));
        }
        let kind = r.u8()?;
        if !(sync_kind::CONTACT_ADDED..=sync_kind::CONTACT_PRESENCE).contains(&kind) {
            return Err(oor(Field::SyncKind, 1));
        }
        let id = OpId::get(&mut r)?;
        let at = r.offset();
        let len = r.u32()? as usize;
        if len != r.remaining() {
            return Err(oor(Field::SyncLen, at));
        }
        let body = SyncBody::decode_from(kind, &mut r)?;
        r.finish()?;
        Ok(Self { id, body })
    }
}

// ------------------------------------------------------------------------------ mailbox content

/// Answers to a `MailboxAsk` (§5.2).
pub mod mailbox_answer {
    pub const ACCEPT: u8 = 1;
    pub const FULL: u8 = 2;
}

/// `MAILBOX_ASK` (0x16): `slot (1) ‖ key (32) ‖ quota (8)`.
#[derive(Debug)]
pub struct MailboxAsk {
    /// 0..=4.
    pub slot: u8,
    /// `mbox_key`.
    pub key: SecretKey32,
    /// Bytes asked for; the mailbox grants at most `MAILBOX_QUOTA_PER_OWNER` (§5.4).
    pub quota: u64,
}

/// `MailboxAsk`'s length.
pub const MAILBOX_ASK_LEN: usize = 1 + 32 + 8;

impl MailboxAsk {
    /// The quota a mailbox grants: a larger ask is clamped, never honoured (§5.4).
    pub fn granted_quota(&self) -> u64 {
        self.quota.min(MAILBOX_QUOTA_PER_OWNER)
    }

    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        if u32::from(self.slot) >= MAILBOXES_MAX {
            return Err(oor(Field::MailboxSlot, 0));
        }
        let mut v = Zeroizing::new(Vec::with_capacity(MAILBOX_ASK_LEN));
        v.push(self.slot);
        v.extend_from_slice(self.key.expose_secret());
        v.extend_from_slice(&self.quota.to_be_bytes());
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        let slot = slot(&mut r)?;
        let key = secret(&mut r)?;
        if key.expose_secret() == &[0u8; 32] {
            return Err(oor(Field::DevlinkValue, 1));
        }
        let quota = r.u64()?;
        r.finish()?;
        Ok(Self { slot, key, quota })
    }
}

/// `MAILBOX_ANSWER` (0x17): `slot (1) ‖ answer (1: accept, full)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MailboxAnswer {
    pub slot: u8,
    pub accept: bool,
}

impl MailboxAnswer {
    pub fn encode(&self) -> Result<[u8; 2]> {
        if u32::from(self.slot) >= MAILBOXES_MAX {
            return Err(oor(Field::MailboxSlot, 0));
        }
        Ok([self.slot, if self.accept { mailbox_answer::ACCEPT } else { mailbox_answer::FULL }])
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        let slot = slot(&mut r)?;
        let accept = match r.u8()? {
            mailbox_answer::ACCEPT => true,
            mailbox_answer::FULL => false,
            _ => return Err(oor(Field::MailboxAnswer, 1)),
        };
        r.finish()?;
        Ok(Self { slot, accept })
    }
}

/// `MAILBOX_RELEASE` (0x18): `slot (1)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MailboxRelease {
    pub slot: u8,
}

impl MailboxRelease {
    pub fn encode(&self) -> Result<[u8; 1]> {
        if u32::from(self.slot) >= MAILBOXES_MAX {
            return Err(oor(Field::MailboxSlot, 0));
        }
        Ok([self.slot])
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        let slot = slot(&mut r)?;
        r.finish()?;
        Ok(Self { slot })
    }
}

/// `MAILBOX_BACKUP` (0x19): `week (4) ‖ piece_tag (8) ‖ len (2) ‖ BackupPiece`, one piece of the
/// sealed backup per content object (§6.1; provisional, for orch). The mailbox files the piece
/// under `piece_tag` and keeps the newest week's pieces per owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MailboxBackup {
    pub week: u32,
    pub piece_tag: [u8; TAG_LEN],
    pub piece: BackupPiece,
}

impl MailboxBackup {
    pub fn encode(&self) -> Result<Vec<u8>> {
        let p = self.piece.encode()?;
        let mut v = Vec::with_capacity(4 + TAG_LEN + 2 + p.len());
        v.extend_from_slice(&self.week.to_be_bytes());
        v.extend_from_slice(&self.piece_tag);
        v.extend_from_slice(&(p.len() as u16).to_be_bytes());
        v.extend_from_slice(&p);
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        let week = r.u32()?;
        let piece_tag = *r.array()?;
        let at = r.offset();
        let n = usize::from(r.u16()?);
        if n != r.remaining() {
            return Err(oor(Field::BackupLen, at));
        }
        let p_at = r.offset();
        let piece = BackupPiece::decode(r.bytes(n)?).map_err(|e| WireError::new(e.kind, e.offset + p_at))?;
        r.finish()?;
        Ok(Self { week, piece_tag, piece })
    }
}

/// `MAILBOX_BACKUP_RETAG` (0x1A): `from_week (4) ‖ to_week (4) ‖ count (1) ‖ piece_tag (8) ×
/// count`. Moves an unchanged backup's stored pieces from `from_week` to `to_week`: piece `i` is
/// filed under the `i`-th tag (M5a §6.1; provisional, for orch). `to_week > from_week`, `count` in
/// `1..=BACKUP_PIECES_MAX`, and the tags are distinct. A mailbox that does not hold exactly
/// `count` pieces of `from_week` for the owner ignores it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MailboxBackupRetag {
    pub from_week: u32,
    pub to_week: u32,
    pub piece_tags: Vec<[u8; TAG_LEN]>,
}

impl MailboxBackupRetag {
    fn check(&self) -> Result<()> {
        if self.to_week <= self.from_week {
            return Err(oor(Field::BackupPiece, 4));
        }
        if self.piece_tags.is_empty() || self.piece_tags.len() > BACKUP_PIECES_MAX {
            return Err(oor(Field::BackupPiece, 8));
        }
        let mut seen = std::collections::BTreeSet::new();
        for (i, t) in self.piece_tags.iter().enumerate() {
            if !seen.insert(*t) {
                return Err(oor(Field::BackupPiece, 9 + i * TAG_LEN));
            }
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        self.check()?;
        let mut v = Vec::with_capacity(9 + self.piece_tags.len() * TAG_LEN);
        v.extend_from_slice(&self.from_week.to_be_bytes());
        v.extend_from_slice(&self.to_week.to_be_bytes());
        v.push(self.piece_tags.len() as u8);
        for t in &self.piece_tags {
            v.extend_from_slice(t);
        }
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        let from_week = r.u32()?;
        let to_week = r.u32()?;
        let n = usize::from(r.u8()?);
        let mut piece_tags = Vec::with_capacity(n.min(BACKUP_PIECES_MAX));
        for _ in 0..n {
            piece_tags.push(*r.array()?);
        }
        r.finish()?;
        let m = Self { from_week, to_week, piece_tags };
        m.check()?;
        Ok(m)
    }
}
