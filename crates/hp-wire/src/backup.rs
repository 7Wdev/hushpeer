//! The account-state backup version 2 and its pieces (M5a spec §6.2, §7.4; M5c layouts §6). "Version 2"
//! is the kind of backup; the `ver` of its bytes is 3 since M5c.
//!
//! - [`AccountBackupV2`]: `ver (1) = 0x03 ‖ seq (8) ‖ seq_device (16) ‖ made_week (4) ‖ body_len (4)
//!   ‖ body ‖ pad`. The body is ten counted sections in order, each `section (1) ‖ count (2) ‖
//!   entries`; `pad` is zero bytes up to the next multiple of `BACKUP_V2_STEP`, and the whole is at
//!   most `BACKUP_V2_MAX`. It is sealed in `hp-identity` with the associated data
//!   `NET_RECOVERY_BACKUP ‖ 0x02 ‖ account_id`, with no week in it, so a weekly retag (§6.1) keeps
//!   it readable; `seq` inside the seal orders the posts. A mailbox sees only its size, to within
//!   16 KiB.
//! - [`BackupPiece`]: `ver (1) = 0x03 ‖ index (1) ‖ count (1) ‖ data`, a cut of the sealed blob
//!   small enough to be held and served as one cached bundle (`BACKUP_PIECE_MAX`; provisional).
//!
//! `Reintroduce` (`ver = 0x01`) is retired; its replacement is `beacon::ReintroNotice`.
//!
//! The backup holds no messages, sessions, device keys or `root_seed` (§6.2). Every buffer that
//! holds a secret is one `Zeroizing` allocation sized up front.

use zeroize::Zeroizing;

use crate::codec::Reader;
use crate::consts::{
    ACCOUNT_ID_LEN, ADDRESS_KEY_SET_LEN, OWN_ADDRESS_KEY_SET_LEN, BACKUP_PIECES_MAX, BACKUP_PIECE_DATA_MAX, BACKUP_V2_MAX, BACKUP_V2_SEALED_MAX,
    BACKUP_V2_STEP, DEVICE_ID_LEN, SYNC_BLOCK_KEY_LEN, SYNC_COUNTER_MAX, DISPLAY_NAME_MAX, MAILBOXES_MAX, MANIFEST_MAX_DEVICES, TAG_LEN,
};
use crate::devrecord::{
    get_aks, get_invite_prekey, get_own_aks, put_aks, put_own_aks, put_invite_prekey, secret, InvitePrekeyFields, InviteRow, MailboxOwn, Setting,
    UserText, INVITE_PREKEY_LEN, INVITE_ROW_LEN, MAILBOX_ROW_LEN,
};
use crate::error::{ErrorKind, Field, Result, WireError};
use crate::identity::{AddressKeySet, OwnAddressKeySet, SecretKey32};
use crate::sync::{block_key, sync_kind, whole_op_key, OpId, SyncOp, SYNC_HEADER_LEN};

/// `ver` of `AccountBackupV2` and of a `BackupPiece`.
pub const BACKUP_V2_VERSION: u8 = 0x03;
/// `ver` of a [`BackupPiece`] (M5a §7.4), a number of its own: other objects are cut into the same
/// pieces, and what is in the backup doesn't change them.
pub const BACKUP_PIECE_VERSION: u8 = 0x02;
/// `ver ‖ body_len`.
pub const BACKUP_V2_HEADER_LEN: usize = 1 + 8 + DEVICE_ID_LEN + 4 + 4;

/// Section ids, in the order they appear (§7.4).
pub mod section {
    /// The own current address key set (count 1).
    pub const OWN_AKS: u8 = 1;
    pub const CONTACTS: u8 = 2;
    pub const BLOCKS: u8 = 3;
    /// At most `MAILBOXES_MAX`, distinct slots.
    pub const MAILBOXES: u8 = 4;
    /// Reusable invites only.
    pub const INVITES: u8 = 5;
    pub const INVITE_PREKEYS: u8 = 6;
    pub const SETTINGS: u8 = 7;
    /// `manifest_floor (8)` (count 1).
    pub const MANIFEST_FLOOR: u8 = 8;
    /// `left_out (4)`: contacts that did not fit (count 1).
    pub const LEFT_OUT: u8 = 9;
    /// Sync ops, whole: `len (2) ‖ op`, strictly ascending by kind and key (M5c layouts §6). 10 is
    /// kept for groups.
    pub const OPS: u8 = 11;
}

fn oor(f: Field, at: usize) -> WireError {
    WireError::new(ErrorKind::OutOfRange(f), at)
}

const CONTACT_FLAG_VERIFIED: u8 = 1;
const CONTACT_FLAG_REINTRO: u8 = 2;
const CONTACT_FLAG_UNANSWERED: u8 = 4;

/// One contact in the backup (§6.2): `account_id (32) ‖ name_len (1) ‖ name ‖ nickname_len (1) ‖
/// nickname ‖ flags (1: 1 verified, 2 reintro, 4 not answered yet) ‖ AddressKeySet (318) ‖ device_count (1, 1..=8) ‖
/// device_id (16) × device_count ‖ reintro_secret (32, when the flag is set)`. Names are length
/// prefixed here (the blob is padded as a whole), at most `DISPLAY_NAME_MAX` bytes each.
#[derive(Debug)]
pub struct BackupContact {
    pub account_id: [u8; ACCOUNT_ID_LEN],
    pub name: UserText,
    pub nickname: UserText,
    pub verified: bool,
    /// Its newest address key set.
    pub aks: AddressKeySet,
    /// Distinct, never all zero.
    pub device_ids: Vec<[u8; DEVICE_ID_LEN]>,
    pub reintro_secret: Option<SecretKey32>,
    /// As in the contact's row (M5c layouts §6).
    pub unanswered: bool,
}

impl BackupContact {
    pub fn encoded_len(&self) -> usize {
        ACCOUNT_ID_LEN
            + 1
            + self.name.len()
            + 1
            + self.nickname.len()
            + 1
            + ADDRESS_KEY_SET_LEN
            + 1
            + DEVICE_ID_LEN * self.device_ids.len()
            + if self.reintro_secret.is_some() { 32 } else { 0 }
    }

    fn encode_into(&self, v: &mut Vec<u8>) -> Result<()> {
        if self.name.len() > DISPLAY_NAME_MAX || self.nickname.len() > DISPLAY_NAME_MAX {
            return Err(oor(Field::Name, v.len()));
        }
        let n = self.device_ids.len();
        if n == 0 || n > usize::from(MANIFEST_MAX_DEVICES) {
            return Err(oor(Field::DeviceCount, v.len()));
        }
        check_ids(&self.device_ids, v.len())?;
        if self.reintro_secret.as_ref().is_some_and(|k| k.expose_secret() == &[0u8; 32]) {
            return Err(oor(Field::DevlinkValue, v.len()));
        }
        v.extend_from_slice(&self.account_id);
        v.push(self.name.len() as u8);
        v.extend_from_slice(&self.name.0);
        v.push(self.nickname.len() as u8);
        v.extend_from_slice(&self.nickname.0);
        let mut flags = 0;
        if self.verified {
            flags |= CONTACT_FLAG_VERIFIED;
        }
        if self.reintro_secret.is_some() {
            flags |= CONTACT_FLAG_REINTRO;
        }
        if self.unanswered {
            flags |= CONTACT_FLAG_UNANSWERED;
        }
        v.push(flags);
        put_aks(v, &self.aks)?;
        v.push(n as u8);
        for d in &self.device_ids {
            v.extend_from_slice(d);
        }
        if let Some(k) = &self.reintro_secret {
            v.extend_from_slice(k.expose_secret());
        }
        Ok(())
    }

    fn decode_from(r: &mut Reader<'_>) -> Result<Self> {
        let account_id = *r.array()?;
        let name = text(r)?;
        let nickname = text(r)?;
        let f_at = r.offset();
        let flags = r.u8()?;
        if flags & !(CONTACT_FLAG_VERIFIED | CONTACT_FLAG_REINTRO | CONTACT_FLAG_UNANSWERED) != 0 {
            return Err(WireError::new(ErrorKind::ReservedNonZero, f_at));
        }
        let aks = get_aks(r)?;
        let n_at = r.offset();
        let n = usize::from(r.u8()?);
        if n == 0 || n > usize::from(MANIFEST_MAX_DEVICES) {
            return Err(oor(Field::DeviceCount, n_at));
        }
        let mut device_ids = Vec::with_capacity(n);
        for _ in 0..n {
            device_ids.push(*r.array::<DEVICE_ID_LEN>()?);
        }
        check_ids(&device_ids, n_at + 1)?;
        let reintro_secret = if flags & CONTACT_FLAG_REINTRO != 0 {
            let at = r.offset();
            let k = secret(r)?;
            if k.expose_secret() == &[0u8; 32] {
                return Err(oor(Field::DevlinkValue, at));
            }
            Some(k)
        } else {
            None
        };
        Ok(Self {
            account_id,
            name,
            nickname,
            verified: flags & CONTACT_FLAG_VERIFIED != 0,
            aks,
            device_ids,
            reintro_secret,
            unanswered: flags & CONTACT_FLAG_UNANSWERED != 0,
        })
    }
}

fn text(r: &mut Reader<'_>) -> Result<UserText> {
    let at = r.offset();
    let n = usize::from(r.u8()?);
    if n > DISPLAY_NAME_MAX {
        return Err(oor(Field::Name, at));
    }
    Ok(UserText(r.bytes(n)?.to_vec()))
}

fn check_ids(ids: &[[u8; DEVICE_ID_LEN]], at: usize) -> Result<()> {
    for (i, d) in ids.iter().enumerate() {
        if d == &[0; DEVICE_ID_LEN] {
            return Err(oor(Field::Device, at + DEVICE_ID_LEN * i));
        }
        if ids.iter().take(i).any(|o| o == d) {
            return Err(WireError::new(ErrorKind::Duplicate(Field::Device), at + DEVICE_ID_LEN * i));
        }
    }
    Ok(())
}

/// A `Block` that stands, with the id of its op, so that an `Unblock` can name it after a restore
/// (M5c layouts §6): `counter (8) ‖ device_id (16) ‖ account_id (32) ‖ blocked_ms (8) ‖ source (1) ‖
/// again (1) ‖ S (32)`. An account can have several; they're in the order of [`BackupBlock::order`].
#[derive(Debug)]
pub struct BackupBlock {
    pub id: OpId,
    pub account_id: [u8; ACCOUNT_ID_LEN],
    pub blocked_ms: u64,
    pub source: u8,
    pub again: bool,
    /// Not zero.
    pub secret: SecretKey32,
}

/// `BackupBlock`'s length.
pub const BACKUP_BLOCK_LEN: usize = 8 + DEVICE_ID_LEN + ACCOUNT_ID_LEN + 8 + 1 + 1 + 32;

impl BackupBlock {
    /// `account_id ‖ counter ‖ device_id`.
    pub fn order(&self) -> [u8; SYNC_BLOCK_KEY_LEN] {
        block_key(&self.account_id, &self.id)
    }

    fn encode_into(&self, v: &mut Vec<u8>) -> Result<()> {
        if !self.id.is_valid() || !(1..=3).contains(&self.source) || self.secret.expose_secret() == &[0; 32] {
            return Err(oor(Field::DevlinkValue, v.len()));
        }
        v.extend_from_slice(&self.id.counter.to_be_bytes());
        v.extend_from_slice(&self.id.device_id);
        v.extend_from_slice(&self.account_id);
        v.extend_from_slice(&self.blocked_ms.to_be_bytes());
        v.extend_from_slice(&[self.source, u8::from(self.again)]);
        v.extend_from_slice(self.secret.expose_secret());
        Ok(())
    }

    fn decode_from(r: &mut Reader<'_>) -> Result<Self> {
        let at = r.offset();
        let id = OpId { counter: r.u64()?, device_id: *r.array()? };
        let account_id = *r.array()?;
        let blocked_ms = r.u64()?;
        let (source, again) = (r.u8()?, r.u8()?);
        let secret = secret(r)?;
        if !id.is_valid() || !(1..=3).contains(&source) || again > 1 || secret.expose_secret() == &[0; 32] {
            return Err(oor(Field::DevlinkValue, at));
        }
        Ok(Self { id, account_id, blocked_ms, source, again: again == 1, secret })
    }
}

/// What a backup may say as a whole op: blocks have a section of their own, and to whom the copies
/// of the link went isn't in it (M5c layouts §4).
pub fn backup_op_kind(kind: u8) -> bool {
    use sync_kind::*;
    matches!(kind, CAME | MARK | DOOR_OPENED | DOOR_LIST | BLOCKED_BY)
}

/// The order of the section `OPS`: by kind and key.
fn op_order(op: &SyncOp) -> Option<(u8, Vec<u8>)> {
    let kind = op.body.kind();
    let key = whole_op_key(op)?;
    backup_op_kind(kind).then_some((kind, key))
}

/// Whether the ops are of these kinds and strictly ascending by kind and key.
fn ops_in_order(ops: &[SyncOp]) -> bool {
    let mut before = None;
    for op in ops {
        let Some(o) = op_order(op) else { return false };
        if before.as_ref().is_some_and(|b| *b >= o) {
            return false;
        }
        before = Some(o);
    }
    true
}

/// An invite prekey, as the state record (68 B).
#[derive(Debug)]
pub struct BackupInvitePrekey {
    pub invite_tag: [u8; TAG_LEN],
    pub prekey_id: u32,
    pub created_s: u64,
    pub seed: SecretKey32,
    pub superseded_ms: Option<u64>,
    pub delete_after_ms: Option<u64>,
}

impl From<InvitePrekeyFields> for BackupInvitePrekey {
    fn from((invite_tag, prekey_id, created_s, seed, superseded_ms, delete_after_ms): InvitePrekeyFields) -> Self {
        Self { invite_tag, prekey_id, created_s, seed, superseded_ms, delete_after_ms }
    }
}

/// The account-state backup, version 2 (§6.2).
#[derive(Debug)]
pub struct AccountBackupV2 {
    /// The post's order (§6.1): the `(counter, device_id)` of its own `BackupPosted` sync op. A
    /// restorer keeps the blob with the greatest pair, never the one under the newest week's tag.
    /// `counter` is in `1..SYNC_COUNTER_MAX`; `device_id` is non-zero.
    pub seq: u64,
    pub seq_device: [u8; DEVICE_ID_LEN],
    /// The week the blob was made (`week_of`). A blob found under an earlier week's tag than this
    /// is discarded.
    pub made_week: u32,
    /// The own set with its `beacon_seed` (§7.4).
    pub own_aks: OwnAddressKeySet,
    /// The newest-active contacts that fit.
    pub contacts: Vec<BackupContact>,
    /// Strictly ascending by [`BackupBlock::order`].
    pub blocks: Vec<BackupBlock>,
    pub mailboxes: Vec<MailboxOwn>,
    /// Reusable invites (kind 2) with their options and labels.
    pub invites: Vec<InviteRow>,
    pub invite_prekeys: Vec<BackupInvitePrekey>,
    pub settings: Vec<Setting>,
    /// The newest own manifest version (M1a §0.4, C5).
    pub manifest_floor: u64,
    /// How many contacts were left out because they did not fit.
    pub left_out: u32,
    /// Of the kinds that [`backup_op_kind`] names, strictly ascending by kind and key.
    pub ops: Vec<SyncOp>,
}

fn count(n: usize, at: usize) -> Result<[u8; 2]> {
    u16::try_from(n).map(u16::to_be_bytes).map_err(|_| oor(Field::BackupSection, at))
}

impl AccountBackupV2 {
    /// The body's length (sections only).
    pub fn body_len(&self) -> usize {
        10 * 3
            + OWN_ADDRESS_KEY_SET_LEN
            + self.contacts.iter().map(BackupContact::encoded_len).sum::<usize>()
            + self.blocks.len() * BACKUP_BLOCK_LEN
            + self.mailboxes.len() * MAILBOX_ROW_LEN
            + self.invites.len() * INVITE_ROW_LEN
            + self.invite_prekeys.len() * INVITE_PREKEY_LEN
            + self.settings.iter().map(Setting::encoded_len).sum::<usize>()
            + 8
            + 4
            + self.ops.iter().map(|o| 2 + o.encoded_len()).sum::<usize>()
    }

    /// The padded length: header and body, rounded up to `BACKUP_V2_STEP`. The caller drops the
    /// least recently active contacts while this is above `BACKUP_V2_MAX`.
    pub fn padded_len(&self) -> usize {
        (BACKUP_V2_HEADER_LEN + self.body_len()).div_ceil(BACKUP_V2_STEP) * BACKUP_V2_STEP
    }

    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        let total = self.padded_len();
        if total > BACKUP_V2_MAX {
            return Err(oor(Field::BackupLen, 1));
        }
        if self.mailboxes.len() > MAILBOXES_MAX as usize {
            return Err(oor(Field::MailboxCount, 0));
        }
        for (i, m) in self.mailboxes.iter().enumerate() {
            if self.mailboxes.iter().take(i).any(|o| o.slot == m.slot) {
                return Err(WireError::new(ErrorKind::Duplicate(Field::MailboxSlot), 0));
            }
        }
        if self.invites.iter().any(|i| i.kind != 2) {
            return Err(oor(Field::Kind, 0));
        }
        if self.blocks.windows(2).any(|w| w.first().map(BackupBlock::order) >= w.last().map(BackupBlock::order)) {
            return Err(WireError::new(ErrorKind::NotSorted(Field::BackupSection), 0));
        }
        if !ops_in_order(&self.ops) {
            return Err(WireError::new(ErrorKind::NotSorted(Field::SyncKind), 0));
        }
        if self.seq == 0 || self.seq >= SYNC_COUNTER_MAX {
            return Err(oor(Field::BackupSeq, 1));
        }
        if self.seq_device == [0u8; DEVICE_ID_LEN] {
            return Err(oor(Field::Device, 9));
        }
        let mut v = Zeroizing::new(Vec::with_capacity(total));
        v.push(BACKUP_V2_VERSION);
        v.extend_from_slice(&self.seq.to_be_bytes());
        v.extend_from_slice(&self.seq_device);
        v.extend_from_slice(&self.made_week.to_be_bytes());
        v.extend_from_slice(&(self.body_len() as u32).to_be_bytes());
        let head = |v: &mut Vec<u8>, id: u8, n: usize| -> Result<()> {
            let c = count(n, v.len())?;
            v.push(id);
            v.extend_from_slice(&c);
            Ok(())
        };
        head(&mut v, section::OWN_AKS, 1)?;
        put_own_aks(&mut v, &self.own_aks)?;
        head(&mut v, section::CONTACTS, self.contacts.len())?;
        for c in &self.contacts {
            c.encode_into(&mut v)?;
        }
        head(&mut v, section::BLOCKS, self.blocks.len())?;
        for b in &self.blocks {
            b.encode_into(&mut v)?;
        }
        head(&mut v, section::MAILBOXES, self.mailboxes.len())?;
        for m in &self.mailboxes {
            m.encode_into(&mut v)?;
        }
        head(&mut v, section::INVITES, self.invites.len())?;
        for i in &self.invites {
            i.encode_into(&mut v)?;
        }
        head(&mut v, section::INVITE_PREKEYS, self.invite_prekeys.len())?;
        for p in &self.invite_prekeys {
            put_invite_prekey(&mut v, &p.invite_tag, p.prekey_id, p.created_s, &p.seed, p.superseded_ms, p.delete_after_ms);
        }
        head(&mut v, section::SETTINGS, self.settings.len())?;
        for s in &self.settings {
            s.encode_into(&mut v)?;
        }
        head(&mut v, section::MANIFEST_FLOOR, 1)?;
        v.extend_from_slice(&self.manifest_floor.to_be_bytes());
        head(&mut v, section::LEFT_OUT, 1)?;
        v.extend_from_slice(&self.left_out.to_be_bytes());
        head(&mut v, section::OPS, self.ops.len())?;
        for o in &self.ops {
            let b = o.encode()?;
            v.extend_from_slice(&u16::try_from(b.len()).map_err(|_| oor(Field::SyncLen, 0))?.to_be_bytes());
            v.extend_from_slice(&b);
        }
        debug_assert_eq!(v.len(), BACKUP_V2_HEADER_LEN + self.body_len());
        v.resize(total, 0);
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        if input.is_empty() || input.len() > BACKUP_V2_MAX || !input.len().is_multiple_of(BACKUP_V2_STEP) {
            return Err(oor(Field::BackupLen, 0));
        }
        let mut r = Reader::new(input);
        if r.u8()? != BACKUP_V2_VERSION {
            return Err(WireError::new(ErrorKind::UnknownVersion, 0));
        }
        let seq = r.u64()?;
        if seq == 0 || seq >= SYNC_COUNTER_MAX {
            return Err(oor(Field::BackupSeq, 1));
        }
        let seq_device = *r.array::<DEVICE_ID_LEN>()?;
        if seq_device == [0u8; DEVICE_ID_LEN] {
            return Err(oor(Field::Device, 9));
        }
        let made_week = r.u32()?;
        let body_len = r.u32()? as usize;
        // the padding is the shortest that reaches a step, so one backup has one encoding
        if body_len > r.remaining() || (BACKUP_V2_HEADER_LEN + body_len).div_ceil(BACKUP_V2_STEP) * BACKUP_V2_STEP != input.len() {
            return Err(oor(Field::BackupLen, BACKUP_V2_HEADER_LEN - 4));
        }
        let mut b = Reader::new(r.bytes(body_len)?);
        let b = &mut b;
        let base = BACKUP_V2_HEADER_LEN;
        let sec = |b: &mut Reader<'_>, id: u8| -> Result<usize> {
            let at = base + b.offset();
            if b.u8()? != id {
                return Err(oor(Field::BackupSection, at));
            }
            Ok(usize::from(b.u16()?))
        };
        let one = |n: usize, b: &Reader<'_>| if n == 1 { Ok(()) } else { Err(oor(Field::BackupSection, base + b.offset() - 2)) };
        let wrap = |e: WireError| WireError::new(e.kind, e.offset + base);

        let n = sec(b, section::OWN_AKS)?;
        one(n, b)?;
        let own_aks = get_own_aks(b).map_err(wrap)?;
        let n = sec(b, section::CONTACTS)?;
        let mut contacts = Vec::with_capacity(n.min(b.remaining() / ADDRESS_KEY_SET_LEN));
        for _ in 0..n {
            contacts.push(BackupContact::decode_from(b).map_err(wrap)?);
        }
        let n = sec(b, section::BLOCKS)?;
        let mut blocks: Vec<BackupBlock> = Vec::with_capacity(n.min(b.remaining() / BACKUP_BLOCK_LEN));
        for _ in 0..n {
            let at = base + b.offset();
            let x = BackupBlock::decode_from(b).map_err(wrap)?;
            if blocks.last().is_some_and(|l| l.order() >= x.order()) {
                return Err(WireError::new(ErrorKind::NotSorted(Field::BackupSection), at));
            }
            blocks.push(x);
        }
        let at = base + b.offset();
        let n = sec(b, section::MAILBOXES)?;
        if n > MAILBOXES_MAX as usize {
            return Err(oor(Field::MailboxCount, at + 1));
        }
        let mut mailboxes: Vec<MailboxOwn> = Vec::with_capacity(n);
        for _ in 0..n {
            let at = base + b.offset();
            let m = MailboxOwn::decode_from(b).map_err(wrap)?;
            if mailboxes.iter().any(|o| o.slot == m.slot) {
                return Err(WireError::new(ErrorKind::Duplicate(Field::MailboxSlot), at));
            }
            mailboxes.push(m);
        }
        let n = sec(b, section::INVITES)?;
        let mut invites = Vec::with_capacity(n.min(b.remaining() / INVITE_ROW_LEN));
        for _ in 0..n {
            let at = base + b.offset() + TAG_LEN;
            let i = InviteRow::decode_from(b).map_err(wrap)?;
            if i.kind != 2 {
                return Err(oor(Field::Kind, at));
            }
            invites.push(i);
        }
        let n = sec(b, section::INVITE_PREKEYS)?;
        let mut invite_prekeys = Vec::with_capacity(n.min(b.remaining() / INVITE_PREKEY_LEN));
        for _ in 0..n {
            invite_prekeys.push(get_invite_prekey(b).map_err(wrap)?.into());
        }
        let n = sec(b, section::SETTINGS)?;
        let mut settings = Vec::with_capacity(n.min(b.remaining() / 2));
        for _ in 0..n {
            settings.push(Setting::decode_from(b).map_err(wrap)?);
        }
        let n = sec(b, section::MANIFEST_FLOOR)?;
        one(n, b)?;
        let manifest_floor = b.u64().map_err(wrap)?;
        let n = sec(b, section::LEFT_OUT)?;
        one(n, b)?;
        let left_out = b.u32().map_err(wrap)?;
        let ops_at = base + b.offset();
        let n = sec(b, section::OPS)?;
        let mut ops = Vec::with_capacity(n.min(b.remaining() / SYNC_HEADER_LEN));
        for _ in 0..n {
            let len = usize::from(b.u16().map_err(wrap)?);
            let at = base + b.offset();
            ops.push(SyncOp::decode(b.bytes(len).map_err(wrap)?).map_err(|e| WireError::new(e.kind, e.offset + at))?);
        }
        if !ops_in_order(&ops) {
            return Err(WireError::new(ErrorKind::NotSorted(Field::SyncKind), ops_at));
        }
        if b.remaining() != 0 {
            return Err(WireError::new(ErrorKind::TrailingBytes, base + b.offset()));
        }
        let pad = r.remaining();
        r.zeros(pad, ErrorKind::PaddingNonZero)?;
        r.finish()?;
        Ok(Self { seq, seq_device, made_week, own_aks, contacts, blocks, mailboxes, invites, invite_prekeys, settings, manifest_floor, left_out, ops })
    }
}

// ------------------------------------------------------------------------------ pieces

/// One piece of a sealed backup (§6.1; provisional, for orch): `ver (1) = 0x03 ‖ index (1) ‖
/// count (1) ‖ data`. Every piece but the last carries `BACKUP_PIECE_DATA_MAX` bytes. A piece is
/// a cut of sealed bytes, so it reveals nothing alone; the restorer authenticates only the whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupPiece {
    pub index: u8,
    /// `1..=BACKUP_PIECES_MAX`.
    pub count: u8,
    /// `1..=BACKUP_PIECE_DATA_MAX` bytes.
    pub data: Vec<u8>,
}

impl BackupPiece {
    fn check(&self) -> Result<()> {
        if self.count == 0 || usize::from(self.count) > BACKUP_PIECES_MAX || self.index >= self.count {
            return Err(oor(Field::BackupPiece, 1));
        }
        let last = self.index + 1 == self.count;
        if self.data.is_empty() || self.data.len() > BACKUP_PIECE_DATA_MAX || (!last && self.data.len() != BACKUP_PIECE_DATA_MAX) {
            return Err(oor(Field::BackupLen, 3));
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        self.check()?;
        let mut v = Vec::with_capacity(3 + self.data.len());
        v.extend_from_slice(&[BACKUP_PIECE_VERSION, self.index, self.count]);
        v.extend_from_slice(&self.data);
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        if r.u8()? != BACKUP_PIECE_VERSION {
            return Err(WireError::new(ErrorKind::UnknownVersion, 0));
        }
        let index = r.u8()?;
        let count = r.u8()?;
        let n = r.remaining();
        let p = Self { index, count, data: r.bytes(n)?.to_vec() };
        p.check()?;
        Ok(p)
    }

    /// Cuts a sealed backup into pieces, in order.
    pub fn split(sealed: &[u8]) -> Result<Vec<Self>> {
        if sealed.is_empty() || sealed.len() > BACKUP_V2_SEALED_MAX {
            return Err(oor(Field::BackupLen, 0));
        }
        let count = sealed.len().div_ceil(BACKUP_PIECE_DATA_MAX) as u8;
        Ok(sealed.chunks(BACKUP_PIECE_DATA_MAX).enumerate().map(|(i, d)| Self { index: i as u8, count, data: d.to_vec() }).collect())
    }

    /// Joins pieces in any order back into the sealed backup. Refuses a missing, repeated or
    /// mismatched piece.
    pub fn join(pieces: &[Self]) -> Result<Vec<u8>> {
        let count = pieces.first().map(|p| p.count).ok_or_else(|| oor(Field::BackupPiece, 0))?;
        if pieces.len() != usize::from(count) {
            return Err(oor(Field::BackupPiece, 2));
        }
        let mut slots: Vec<Option<&Self>> = vec![None; usize::from(count)];
        for p in pieces {
            p.check()?;
            if p.count != count {
                return Err(oor(Field::BackupPiece, 2));
            }
            let s = slots.get_mut(usize::from(p.index)).ok_or_else(|| oor(Field::BackupPiece, 1))?;
            if s.is_some() {
                return Err(WireError::new(ErrorKind::Duplicate(Field::BackupPiece), 1));
            }
            *s = Some(p);
        }
        let mut out = Vec::with_capacity(pieces.iter().map(|p| p.data.len()).sum());
        for p in slots.into_iter().flatten() {
            out.extend_from_slice(&p.data);
        }
        Ok(out)
    }
}
