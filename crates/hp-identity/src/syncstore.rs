//! Own-device sync over the store (M5a §4.2 to §4.4, step 6b): the node's part of the lost-op
//! repair, in SQL, following [`crate::syncsm`] rule for rule. Applying an op (the sender, the
//! clock, the removal guard and its send-back, what an op needs, last writer wins, the removal's
//! deletions and the orphan rule, block state), rebuilding a waiting or re-sent op from the state
//! at its key with the id stored in `sync_lww`, the entries and digests, the answers to a peer's
//! `SyncDigest` and `SyncList`, shrinking old removals to `sync_gone`, and `sync_hash_key`.
//!
//! **Blocks** (§4.3; orch's ruling on the Block keys, issue #1): each `Block` is a
//! `sync_lww` row of its own, keyed by `block_key(account, its id)`, with its `blocked_ms` and
//! `source`; each `Unblock` is a row keyed by the `Block` it names. An account is blocked while
//! some `Block` has no `Unblock` naming it; the `blocklist` row then shows the newest such
//! `Block`'s values. An `Unblock` row (with its `Block`) shrinks to `sync_gone` after
//! `SYNC_TOMBSTONE` once no `sync_mark` row is left for it, that is once every own other device has
//! shown an equal kind 6 digest.
//!
//! **Bodies.** An op's body is applied to, and rebuilt from, the tables only for the kinds of
//! [`BODY_KINDS`] so far: `ContactAdded`, `ContactPrekey`, `ContactUpdate`, `ContactRemoved`,
//! `Block`, `Unblock`, `AksUpdate`, the invite kinds 8 to 11, `RequestDone`, `Setting`,
//! `ConversationSetting`, `MailboxChoice`, `MailboxExclude`, `MailboxDuty`, `DeviceLabel`,
//! `BackupPosted` and those of blocking, 23 to 29 and 31 (steps 6b, 6d, 6e and opkinds, M5c; the mailbox
//! rows in [`crate::mailbox_store`], what blocking does with its own in [`crate::blockstore`]; `body_at` builds
//! kinds 1 to 3, 8 to 10, 13 and 14 from the state here, [`body_now`] kinds 7, 15 and 17). `MailboxChoice` and `MailboxDuty` carry a key, sealed into their
//! rows: applying an op ([`apply_op`], [`make_op`], [`receive`]) takes the store's sealer and an
//! rng, and rebuilding one ([`rebuild`], [`waiting`]) takes the `Store`.
//! `ContactPresence` is merged into `contact_presence` and leaves no `sync_lww` row (§4.4: it is
//! merged, not repaired). An op of any other kind is dropped after the sender and clock checks and
//! leaves **no** `sync_lww` row, as an op whose contact is missing does (§4.4, "What an op
//! needs"), so once its body is built the repair brings it again; an entry of such a kind (from a
//! link transfer) is compared, but its op cannot be rebuilt and is skipped, as a `sync_gone` entry
//! is. Of the kinds that `hp_wire::devrecord::whole_op_kind` names no other table has the body: the op
//! stands in its own row, sealed (`body_sealed`). Of no other kind are op bytes stored.
//!
//! **Backup posts** (`BackupPosted`, §6.1; orch, 2026-12-22): `sync_lww` keeps the newest op of the
//! newest week, as for any key, and `backup_post` the last post of each own device, since a post
//! that loses to a higher one can still cover a change of its maker. Neither is in the digest.
//!
//! Nothing here logs: key hashes, keys and account ids stay out of every trace.

use std::collections::{BTreeMap, BTreeSet};

use hp_crypto::SecretBytes;
use hp_store::sql::{params, Connection, OptionalExtension, Transaction};
use hp_store::{ColumnSealer, Store};
use hp_wire::consts::{ACCOUNT_ID_LEN, DEVICE_ID_LEN, INVITE_LIFETIME, SYNC_KEY_HASH_LEN, SYNC_TOMBSTONE, TAG_LEN};
use hp_wire::devrecord::{whole_op_kind, InviteRow, Setting, StateItem, UserText};
use hp_wire::sync::{block_key, split_block_key, sync_kind, whole_op_key, ListEntry, OpId, SyncBody, SyncDigest, SyncOp, DIGEST_KINDS};
use hp_wire::{Manifest, SecretKey32};
use rand_core::CryptoRng;

use crate::account::{self, arr, current_aks, txn, Account, ContactNews};
use crate::aks_lag;
use crate::blockstore::{self, HowBlocked};
use crate::error::{IdentityError, Result};
use crate::mailbox_store::{self, MailboxNews};
use crate::names::{normalize_name, skeleton};
use crate::own_again::Dropped;
use crate::sync::{aks_order, aks_tie_wins, op_sender_ok, sender_ok, AksOrder, BlockState, SyncClock};
use crate::syncrepair::{
    aks_entry, build_digest, build_lists, compare, covered, gone_entry, guarded_by, kind_digest, kind_entries, lww_entry, needs, owner_key, removal_deletes,
    repair_op_id, ListGate, ListRoute, RepairMemory, SyncHashKey,
};

pub type Dev = [u8; DEVICE_ID_LEN];

/// The kinds whose bodies the node applies and rebuilds (steps 6b, 6d, 6e and opkinds, M5c). Any
/// other kind is dropped without a `sync_lww` row (module docs).
pub const BODY_KINDS: [u8; 26] = [
    sync_kind::CONTACT_ADDED,
    sync_kind::CONTACT_PREKEY,
    sync_kind::CONTACT_UPDATE,
    sync_kind::CONTACT_REMOVED,
    sync_kind::BLOCK,
    sync_kind::UNBLOCK,
    sync_kind::AKS_UPDATE,
    sync_kind::INVITE_CREATED,
    sync_kind::INVITE_CHANGED,
    sync_kind::INVITE_PREKEY,
    sync_kind::INVITE_REVOKED,
    sync_kind::REQUEST_DONE,
    sync_kind::SETTING,
    sync_kind::CONVERSATION_SETTING,
    sync_kind::MAILBOX_CHOICE,
    sync_kind::MAILBOX_EXCLUDE,
    sync_kind::MAILBOX_DUTY,
    sync_kind::DEVICE_LABEL,
    sync_kind::BACKUP_POSTED,
    sync_kind::CAME,
    sync_kind::MARK,
    sync_kind::ANSWERED,
    sync_kind::LINK_SHARED,
    sync_kind::DOOR_OPENED,
    sync_kind::DOOR_LIST,
    sync_kind::BLOCKED_BY,
];

/// What a body that carries a key needs to be stored: the store's sealer and an rng.
pub(crate) struct Sealing<'a> {
    pub(crate) sealer: &'a ColumnSealer,
    pub(crate) rng: &'a mut dyn CryptoRng,
}

// ------------------------------------------------------------------------------ the hash key

/// `sync_hash_key` sealed under the device key, for `account.sync_hash_key_sealed` (§4.4, §7.7):
/// made where `root_seed` is at hand (creation, restore, linking).
pub(crate) fn seal_hash_key(sealer: &ColumnSealer, rng: &mut dyn CryptoRng, account_id: &[u8; ACCOUNT_ID_LEN], root_seed: &SecretBytes<32>) -> Result<Vec<u8>> {
    let hk = SyncHashKey::derive(root_seed);
    Ok(sealer.seal(rng, "account", "sync_hash_key_sealed", account_id, hk.expose_secret())?)
}

/// This account's `sync_hash_key`, `None` for an account made without one (the repair is off).
pub fn hash_key(store: &Store) -> Result<Option<SyncHashKey>> {
    let row: Option<(Vec<u8>, Option<Vec<u8>>)> = store.conn().query_row("SELECT account_id, sync_hash_key_sealed FROM account WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    let Some((acc, Some(sealed))) = row else { return Ok(None) };
    let acc: [u8; ACCOUNT_ID_LEN] = arr(&acc, "account_id")?;
    Ok(Some(SyncHashKey::from_secret(store.sealer().open_array::<32>("account", "sync_hash_key_sealed", &acc, &sealed)?)))
}

/// The `sync_hash_key` of an account made before it was kept (`None` in its column): made from
/// `root_seed` and stored, as at creation. An account that has one keeps it.
pub fn ensure_hash_key(store: &mut Store, rng: &mut dyn CryptoRng, root_seed: &SecretBytes<32>) -> Result<SyncHashKey> {
    if let Some(k) = hash_key(store)? {
        return Ok(k);
    }
    let acc: Vec<u8> = store.conn().query_row("SELECT account_id FROM account WHERE id = 1", [], |r| r.get(0))?;
    let acc: [u8; ACCOUNT_ID_LEN] = arr(&acc, "account_id")?;
    let sealed = seal_hash_key(store.sealer(), rng, &acc, root_seed)?;
    txn(store, |tx, _| Ok(tx.execute("UPDATE account SET sync_hash_key_sealed = ?1 WHERE id = 1 AND sync_hash_key_sealed IS NULL", [&sealed])?))?;
    hash_key(store)?.ok_or(IdentityError::Corrupt("sync_hash_key"))
}

// ------------------------------------------------------------------------------ own devices

/// The own account, this device, and the current own manifest's devices and `revoked` list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnDevices {
    pub account: [u8; ACCOUNT_ID_LEN],
    pub device: Dev,
    pub current: Vec<Dev>,
    pub revoked: Vec<Dev>,
}

impl OwnDevices {
    pub fn load(store: &Store, account: &Account) -> Result<Self> {
        Self::load_conn(store.conn(), account)
    }

    pub(crate) fn load_conn(conn: &Connection, account: &Account) -> Result<Self> {
        let bytes: Vec<u8> = conn
            .query_row("SELECT bytes FROM manifest WHERE account_id = ?1", [&account.account_id[..]], |r| r.get(0))
            .optional()?
            .ok_or(IdentityError::Corrupt("own manifest"))?;
        let m = Manifest::decode(&bytes)?;
        Ok(Self { account: account.account_id, device: account.device.device_id, current: m.devices.iter().map(|d| d.device_id).collect(), revoked: m.revoked })
    }

    /// The own devices as this store holds them, with no [`Account`] at hand (an op made inside
    /// another module's transaction). `None` while the store has no own manifest: no own other
    /// device can be named, and no op is made.
    pub(crate) fn load_here(conn: &Connection) -> Result<Option<Self>> {
        let acc: Option<Vec<u8>> = conn.query_row("SELECT account_id FROM account WHERE id = 1", [], |r| r.get(0)).optional()?;
        let dev: Option<Vec<u8>> = conn.query_row("SELECT device_id FROM device_self WHERE id = 1", [], |r| r.get(0)).optional()?;
        let (Some(acc), Some(dev)) = (acc, dev) else { return Ok(None) };
        let bytes: Option<Vec<u8>> = conn.query_row("SELECT bytes FROM manifest WHERE account_id = ?1", [&acc[..]], |r| r.get(0)).optional()?;
        let Some(bytes) = bytes else { return Ok(None) };
        let m = Manifest::decode(&bytes)?;
        Ok(Some(Self { account: arr(&acc, "account_id")?, device: arr(&dev, "device_id")?, current: m.devices.iter().map(|d| d.device_id).collect(), revoked: m.revoked }))
    }

    /// The own other devices of the current manifest, ascending.
    pub fn others(&self) -> Vec<Dev> {
        let mut v: Vec<Dev> = self.current.iter().copied().filter(|d| *d != self.device).collect();
        v.sort_unstable();
        v
    }
}

// ----------------------------------------------------------------------------------- tables

pub(crate) fn id_of(counter: i64, dev: &[u8]) -> Result<OpId> {
    if counter < 1 {
        return Err(IdentityError::Corrupt("sync counter"));
    }
    Ok(OpId { counter: counter as u64, device_id: arr(dev, "sync device_id")? })
}

fn undoes_bytes(id: &OpId) -> Vec<u8> {
    [&id.counter.to_be_bytes()[..], &id.device_id[..]].concat()
}

fn undoes_of(b: &[u8]) -> Result<OpId> {
    let (c, d) = b.split_at_checked(8).ok_or(IdentityError::Corrupt("sync_lww.undoes"))?;
    id_of(i64::from_be_bytes(arr(c, "sync_lww.undoes")?), d)
}

/// The sync clock as stored (0 on an account with no row yet).
pub fn clock(conn: &Connection) -> Result<SyncClock> {
    let c: Option<i64> = conn.query_row("SELECT counter FROM sync_clock WHERE id = 1", [], |r| r.get(0)).optional()?;
    SyncClock::new(c.unwrap_or(0).max(0) as u64)
}

fn put_clock(tx: &Transaction<'_>, c: &SyncClock) -> Result<()> {
    tx.execute("INSERT INTO sync_clock (id, counter) VALUES (1, ?1) ON CONFLICT (id) DO UPDATE SET counter = excluded.counter", [c.counter() as i64])?;
    Ok(())
}

/// The clock moves up to `to`, if it is lower (a restore, M5a §6.1).
pub(crate) fn raise_clock(tx: &Transaction<'_>, to: u64) -> Result<()> {
    let c = clock(tx)?;
    put_clock(tx, &SyncClock::new(c.counter().max(to))?)
}

pub(crate) fn lww_id(conn: &Connection, kind: u8, key: &[u8]) -> Result<Option<OpId>> {
    let r: Option<(i64, Vec<u8>)> = conn.query_row("SELECT counter, device_id FROM sync_lww WHERE kind = ?1 AND key = ?2", params![kind, key], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    r.map(|(c, d)| id_of(c, &d)).transpose()
}

/// Whether an op stands at `(kind, key)`.
pub(crate) fn has_row(conn: &Connection, kind: u8, key: &[u8]) -> Result<bool> {
    Ok(lww_id(conn, kind, key)?.is_some())
}

/// Block state of `account` from its stored `Block` and `Unblock` rows (§4.3).
pub fn block_state(conn: &Connection, account: &[u8]) -> Result<BlockState> {
    let mut st = BlockState::default();
    let mut q = conn.prepare("SELECT kind, key, counter, device_id FROM sync_lww WHERE kind IN (5, 6) AND substr(key, 1, 32) = ?1")?;
    let rows: Vec<(u8, Vec<u8>, i64, Vec<u8>)> = q.query_map([account], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<core::result::Result<_, _>>()?;
    for (k, key, c, d) in rows {
        let (_, named) = split_block_key(&key).ok_or(IdentityError::Corrupt("sync_lww block key"))?;
        let id = id_of(c, &d)?;
        if k == sync_kind::BLOCK {
            st.on_block(id);
        } else {
            st.on_unblock(id, named);
        }
    }
    Ok(st)
}

/// The key of an op with id `id` (§4.4, the key bytes), for the kinds of [`BODY_KINDS`]: a
/// `Block`'s is the `block_key` of its own id, an `Unblock`'s that of the `Block` it names. `own`
/// is the own `account_id`, the key of an `AksUpdate`.
pub fn key_of(op: &SyncOp, own: &[u8; ACCOUNT_ID_LEN]) -> Option<Vec<u8>> {
    if let Some(key) = whole_op_key(op) {
        return Some(key);
    }
    match &op.body {
        SyncBody::AksUpdate(_) => Some(own.to_vec()),
        SyncBody::ContactUpdate { account_id, .. } | SyncBody::ContactRemoved { account_id } | SyncBody::Answered { account_id } => Some(account_id.to_vec()),
        SyncBody::Unblock { account_id, undoes } => Some(block_key(account_id, undoes).to_vec()),
        SyncBody::MailboxExclude { account_id, .. } => Some(account_id.to_vec()),
        SyncBody::ContactAdded(c) => Some(c.row.account_id.to_vec()),
        SyncBody::ContactPrekey { account_id, record } => Some([&account_id[..], &record.device_id[..]].concat()),
        SyncBody::MailboxChoice(m) => Some(vec![m.slot]),
        SyncBody::MailboxDuty(d) => Some(d.owner.to_vec()),
        SyncBody::DeviceLabel { device_id, .. } => Some(device_id.to_vec()),
        SyncBody::InviteCreated(r) | SyncBody::InviteChanged(r) => Some(r.invite_tag.to_vec()),
        SyncBody::InvitePrekey { invite_tag, prekey_id, .. } => Some([&invite_tag[..], &prekey_id.to_be_bytes()[..]].concat()),
        SyncBody::InviteRevoked { invite_tag } => Some(invite_tag.to_vec()),
        SyncBody::RequestDone { request_id } => Some(request_id.to_vec()),
        SyncBody::Setting(s) => Some(vec![setting_id(s)?]),
        SyncBody::ConversationSetting { conv_id, .. } => Some(conv_id.to_vec()),
        SyncBody::BackupPosted { week, .. } => Some(week.to_be_bytes().to_vec()),
        _ => None,
    }
}

/// Whether an op names the own account where it must name another one (a contact, a block):
/// such an op is dropped.
pub(crate) fn names_own(body: &SyncBody, own: &[u8; ACCOUNT_ID_LEN]) -> bool {
    matches!(body,
        SyncBody::ContactUpdate { account_id, .. } | SyncBody::ContactRemoved { account_id } | SyncBody::Unblock { account_id, .. }
            | SyncBody::MailboxExclude { account_id, .. } | SyncBody::Came { account_id, .. } | SyncBody::Mark { account_id, .. }
            | SyncBody::Answered { account_id } | SyncBody::BlockedBy { account_id, .. } if account_id == own)
        || matches!(body, SyncBody::Block(b) if b.account_id == *own)
        || matches!(body, SyncBody::ContactAdded(c) if c.row.account_id == *own)
        || matches!(body, SyncBody::ContactPrekey { account_id, .. } if account_id == own)
        || matches!(body, SyncBody::MailboxChoice(m) if m.account_id == *own)
        || matches!(body, SyncBody::MailboxDuty(d) if d.owner == *own)
        || matches!(body, SyncBody::ConversationSetting { peer, .. } if peer == own)
}

/// A setting's id, its first byte on the wire (§7.3).
fn setting_id(s: &Setting) -> Option<u8> {
    let mut v = Vec::new();
    s.encode_into(&mut v).ok()?;
    v.first().copied()
}

/// The `settings` row hp-node reads for a setting, with its value; `None` for the account's
/// name, which is the `account` row's.
fn setting_row(s: &Setting) -> Option<(&'static str, Vec<u8>)> {
    match s {
        Setting::ReadReceipts(b) => Some(("read_receipts", vec![u8::from(*b)])),
        Setting::LinkPreviews(b) => Some(("link_previews", vec![u8::from(*b)])),
        Setting::DisappearDefault(secs) => Some(("disappear_default", secs.to_be_bytes().to_vec())),
        Setting::AskFirst(b) => Some(("ask_first", vec![u8::from(*b)])),
        Setting::DisplayName(_) => None,
    }
}

/// The settings held here, as the link transfer reads them: each `settings` row hp-node reads,
/// and the account's name.
fn settings_here(conn: &Connection) -> Result<Vec<Setting>> {
    let row = |k: &str| -> Result<Option<Vec<u8>>> { Ok(conn.query_row("SELECT value FROM settings WHERE key = ?1", [k], |r| r.get(0)).optional()?) };
    let mut out = Vec::new();
    if let Some(v) = row("read_receipts")? {
        out.push(Setting::ReadReceipts(v.first().is_some_and(|&b| b != 0)));
    }
    if let Some(v) = row("link_previews")? {
        out.push(Setting::LinkPreviews(v.first().is_some_and(|&b| b != 0)));
    }
    if let Some(v) = row("disappear_default")? {
        out.push(Setting::DisappearDefault(u32::from_be_bytes(arr(&v, "disappear_default")?)));
    }
    if let Some(v) = row("ask_first")? {
        out.push(Setting::AskFirst(v.first().is_some_and(|&b| b != 0)));
    }
    let name: Option<String> = conn.query_row("SELECT display_name FROM account WHERE id = 1", [], |r| r.get(0)).optional()?;
    if let Some(n) = name {
        out.push(Setting::DisplayName(UserText(n.into_bytes())));
    }
    Ok(out)
}

/// Whether a body of step 6d's kinds holds what its kind needs; one that does not is dropped
/// with no `sync_lww` row (it came from an own device with a fault).
/// - `AksUpdate`: `beacon_pub` is the key made from `beacon_seed`, and both versions fit the store.
/// - `MailboxChoice`: an asked or active row names an account and carries a key; a released row
///   (state 3) is all zeros but its slot (§4.4, "A released mailbox"): a key never travels in it.
/// - `MailboxDuty`: a key.
/// - `Block`, `Came`, `DoorOpened`: a time that fits the store.
fn body_ok(body: &SyncBody) -> bool {
    let zero = |k: &SecretKey32| bool::from(subtle::ConstantTimeEq::ct_eq(&k.expose_secret()[..], &[0u8; 32][..]));
    match body {
        SyncBody::AksUpdate(s) => crate::aks::check_own(s) && i64::try_from(s.set.manifest_version).is_ok() && i64::try_from(s.set.aks_version).is_ok(),
        SyncBody::MailboxChoice(m) if m.state == 3 => m.account_id == [0u8; ACCOUNT_ID_LEN] && zero(&m.key) && m.asked_ms == 0 && m.listen_until_epoch.is_none(),
        SyncBody::MailboxChoice(m) => m.account_id != [0u8; ACCOUNT_ID_LEN] && !zero(&m.key),
        SyncBody::MailboxDuty(d) => !zero(&d.key),
        SyncBody::ContactAdded(c) => contact_added_ok(c),
        SyncBody::Block(b) => i64::try_from(b.blocked_ms).is_ok(),
        SyncBody::Came { at_ms, .. } | SyncBody::DoorOpened { at_ms, .. } => i64::try_from(*at_ms).is_ok(),
        SyncBody::InviteCreated(r) | SyncBody::InviteChanged(r) => invite_row_ok(r),
        SyncBody::InvitePrekey { prekey_id, created_s, superseded_ms, delete_after_ms, .. } => {
            *prekey_id >= 1 && i64::try_from(*created_s).is_ok() && [superseded_ms, delete_after_ms].iter().all(|t| t.is_none_or(|t| i64::try_from(t).is_ok()))
        }
        _ => true,
    }
}

/// An invite row holds what kinds 8 and 9 need (opkinds): a known kind, an open or (single-use)
/// used state, since a link that expired or was revoked has no seed left to send, an access key
/// only on a reusable link, the secret for the copies on that one and on no other, and the tag its own
/// seed makes, so no op can tie a seed to another link's tag.
fn invite_row_ok(r: &InviteRow) -> bool {
    let seed = SecretBytes::<32>::from_array(*r.seed.expose_secret());
    matches!((r.kind, r.state), (1, 1 | 2) | (2, 1))
        && (r.kind == 2 || r.access_key.is_none())
        && (r.kind == 2) == r.key_secret.is_some()
        && i64::try_from(r.created_ms).is_ok()
        && crate::invite::InviteSecrets::derive(&seed).invite_tag == r.invite_tag
}

/// Whether an op that passed the removal guard and what it needs is dropped here with no row
/// (opkinds): an invite op past a time it carries (the link's expiry, a prekey's
/// `delete_after_ms`), whose rows every device has deleted at that time (§4.4), and a prekey op
/// for an invite stored here as single-use (§4.2: its prekey seed never travels).
fn dropped_here(tx: &Transaction<'_>, body: &SyncBody, now_ms: u64) -> Result<bool> {
    Ok(match body {
        SyncBody::InviteCreated(r) | SyncBody::InviteChanged(r) => (r.kind == 1 || r.expiry_min != 0) && u64::from(r.expiry_min) * 60_000 <= now_ms,
        SyncBody::InvitePrekey { invite_tag, delete_after_ms, .. } => {
            let kind: Option<i64> = tx.query_row("SELECT kind FROM invite WHERE invite_tag = ?1", [&invite_tag[..]], |r| r.get(0)).optional()?;
            delete_after_ms.is_some_and(|t| t <= now_ms) || kind != Some(2)
        }
        _ => false,
    })
}

/// A `ContactAdded` holds what kind 1 needs (opkinds): a final contact (a provisional one is never
/// sent: its manifest is not here yet), its own manifest, signed by its account, and sets whose
/// versions fit the store.
fn contact_added_ok(c: &hp_wire::sync::ContactAdded) -> bool {
    let acc = c.row.account_id;
    c.row.provisional.is_none()
        && c.manifest.account_id == acc
        && c.manifest.encode().is_ok_and(|b| crate::manifest::verify_manifest(&b, Some(&acc)).is_ok())
        && c.aks.iter().all(|s| i64::try_from(s.aks_version).is_ok() && i64::try_from(s.manifest_version).is_ok())
}

// ---------------------------------------------------------------------------------- applying

/// What applying an op changed beyond the sync tables, for the node (its sessions, its contact
/// list, its tags).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// The account is blocked now (its contact, sessions and keys are gone).
    Blocked([u8; ACCOUNT_ID_LEN]),
    /// The account is no longer blocked.
    Unblocked([u8; ACCOUNT_ID_LEN]),
    /// The contact was removed (its sessions and keys are gone).
    ContactRemoved([u8; ACCOUNT_ID_LEN]),
    /// The contact was added here, with its manifest and address key sets (opkinds).
    ContactAdded([u8; ACCOUNT_ID_LEN]),
    /// The contact's nickname or verified flag changed.
    ContactChanged([u8; ACCOUNT_ID_LEN]),
    /// A prekey record of the contact's device was stored here (opkinds): the node sets up a
    /// session with a device it can reach now (M5a §2.5 step 6, the session rule).
    ContactPrekey([u8; ACCOUNT_ID_LEN]),
    /// An invite was stored or changed here, or got a prekey (opkinds): its tags are listened on
    /// again, and a reusable one's bundle is sealed again here ([`account::reseal_invite`]).
    InviteChanged([u8; TAG_LEN]),
    /// The invite was revoked here: its prekeys and stored requests are gone.
    InviteRevoked([u8; TAG_LEN]),
    /// A request on a reusable link was answered on another own device and left the lanes here.
    RequestDone([u8; 16]),
    /// A setting changed (read receipts, link previews, the default timer, the account's name):
    /// the node reads them again.
    SettingChanged,
    /// A conversation's disappearing timer changed.
    ConversationChanged([u8; 16]),
    /// Another own device's address key set stands now (§4.3): the router listens on it.
    AksChanged,
    /// The own mailboxes changed (§5.2): one asked, accepted, keyed again or released.
    /// [`Applied::mailbox`] says what to send.
    MailboxesChanged,
    /// This account serves the owner now, or released it, or its row changed (§5.4): the router's
    /// duties are set again ([`crate::mailbox_store::duties`]).
    DutyChanged([u8; ACCOUNT_ID_LEN]),
    /// The list behind the personal link changed (M5c §3.2): its bundle is sealed again.
    DoorList,
    /// This account has blocked the user, or it's over (M5c §2.2): [`blockstore::blocked_by_whom`].
    BlockedBy([u8; ACCOUNT_ID_LEN]),
    /// A change without a node-side effect (an exclusion, a device label, a backup post, a mailbox op that
    /// changed nothing here; what the door is worked out from, which is read when somebody comes).
    Other,
}

/// The outcome of one op.
#[derive(Debug, Default)]
pub struct Applied {
    /// A removal to send back at once to the op's session (Q-S8), outside the pace and
    /// `SYNC_RESEND_MAX`.
    pub send_back: Option<SyncOp>,
    pub effect: Option<Effect>,
    /// Whether a `sync_lww` row was written (the op was newest and applied).
    pub stored: bool,
    /// What a mailbox op changed (kinds 15, 17), for the node.
    pub mailbox: MailboxNews,
    /// What a `ContactAdded` took from what this device had of that contact, for the node.
    pub contact: Option<ContactNews>,
    /// The outbox rows that a `Block` took (M5a §5.3), for the node.
    pub waiting: Dropped,
    pub(crate) aks: AksHeard,
}

/// What an own device's `AksUpdate` shows of that device (`aks_lag`).
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) enum AksHeard {
    /// No `AksUpdate`, or one with another set than the one that stands here after it.
    #[default]
    Nothing,
    /// It holds the set that stands here (`caught_up`: it was behind until now).
    Same { caught_up: bool },
    /// It sent a set that will stand here once the own manifest it names arrives.
    Waiting,
}

/// Whether an own set stored here waits for the own manifest it names (step 6a): the set that
/// stands is an older one until then.
pub fn aks_waits(conn: &Connection, own: &[u8; ACCOUNT_ID_LEN]) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM address_key_set WHERE account_id = ?1 AND from_device IS NULL AND manifest_version > (SELECT version FROM manifest WHERE account_id = ?1))",
        [&own[..]],
        |r| r.get(0),
    )?)
}

/// A guarding removal's id, and the `sync_gone` row's `(kind, id)` if that is it.
type Guard = (Option<OpId>, Option<(u8, OpId)>);

/// The newest removal guarding `(kind, key)`, or for a contact's kinds the newest `Block`, if that
/// is newer: its id, and the `sync_gone` row's id if that is it.
fn removal_id(conn: &Connection, hk: Option<&SyncHashKey>, kind: u8, key: &[u8]) -> Result<Guard> {
    let (Some(rk), Some(ok)) = (guarded_by(kind), owner_key(kind, key)) else { return Ok((None, None)) };
    // a guarded kind is checked against `sync_gone`, whose rows are keyed by the hash key
    let hk = hk.ok_or(IdentityError::InvalidInput("sync hash key"))?;
    let mut best = lww_id(conn, rk, ok)?;
    if rk == sync_kind::CONTACT_REMOVED {
        // a block closes what was before it, also once it is undone (§4.3)
        best = best.max(block_state(conn, ok)?.cut());
    }
    let mut hit = None;
    let kh = hk.key_hash(rk, ok);
    let mut st = conn.prepare("SELECT counter, device_id FROM sync_gone WHERE kind = ?1 AND key_hash = ?2")?;
    let rows: Vec<(i64, Vec<u8>)> = st.query_map(params![rk, &kh[..]], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<core::result::Result<_, _>>()?;
    for (c, d) in rows {
        let gid = id_of(c, &d)?;
        if best.is_none_or(|b| gid > b) {
            best = Some(gid);
            hit = Some((rk, gid));
        }
    }
    Ok((best, hit))
}

/// The body of a removal sent back against `sync_gone`, built from the op's key.
fn removal_body(removal: u8, owner: &[u8]) -> Option<SyncBody> {
    match removal {
        sync_kind::CONTACT_REMOVED => Some(SyncBody::ContactRemoved { account_id: owner.try_into().ok()? }),
        sync_kind::INVITE_REVOKED => Some(SyncBody::InviteRevoked { invite_tag: owner.try_into().ok()? }),
        _ => None,
    }
}

/// The `blocklist` row of `account` after its `Block` or `Unblock` rows changed (§4.3): while
/// some `Block` stands, the row shows the newest such `Block`'s `blocked_ms` and `source`, the
/// same on every device (orch's ruling, rule 5), and an account blocked just now loses its
/// contact state (M1a §8.5, without a rotation of its own: the device that blocked requests it,
/// and the new set arrives by `AksUpdate`). With every `Block` undone the row goes. An account
/// with no `Block` row at all (blocked before sync ops were made) keeps its row. While a `Block`
/// stands, a blocked owner's mailbox duty ends here (§5.6; `news.duties_changed` when one did);
/// [`receive`] deletes its bucket after the commit. `first_word`: the op told of a newer `Block` of
/// the account than any known here ([`BlockState::cut`] rose). `waiting`: the outbox rows that went
/// with a block (§5.3).
fn refresh_block(tx: &Transaction<'_>, account: &[u8; ACCOUNT_ID_LEN], first_word: bool, news: &mut MailboxNews, waiting: &mut Dropped) -> Result<Option<Effect>> {
    let st = block_state(tx, account)?;
    let was = tx.query_row("SELECT 1 FROM blocklist WHERE account_id = ?1", [&account[..]], |_| Ok(())).optional()?.is_some();
    match st.newest_live() {
        Some(_) => {
            list_block_in(tx, account)?;
            news.duties_changed |= mailbox_store::end_duty(tx, account)?;
            if was {
                return Ok(None);
            }
            *waiting = cut_off(tx, account)?;
            Ok(Some(Effect::Blocked(*account)))
        }
        None if was && !st.blocks.is_empty() => {
            tx.execute("DELETE FROM blocklist WHERE account_id = ?1", [&account[..]])?;
            // a `ContactAdded` that came during the block has a row and no effect: the row goes, so
            // that the repair brings it once more, now with its effect
            if !is_contact(tx, account)? {
                for kind in covered(sync_kind::CONTACT_REMOVED) {
                    tx.execute("DELETE FROM sync_lww WHERE kind = ?1 AND substr(key, 1, 32) = ?2", params![kind, &account[..]])?;
                }
            }
            Ok(Some(Effect::Unblocked(*account)))
        }
        // the first word here of a block that is over already (its `Unblock` came before it, or
        // alone): the contact from before it goes, as if both had come in their order
        None if first_word && lww_id(tx, sync_kind::CONTACT_ADDED, account)?.is_none() && is_contact(tx, account)? => {
            news.duties_changed |= mailbox_store::end_duty(tx, account)?;
            *waiting = cut_off(tx, account)?;
            // an `Unblock` alone doesn't say when the block was: nothing written until now goes again
            crate::account::give_up(tx, account, None)?;
            Ok(Some(Effect::ContactRemoved(*account)))
        }
        None => Ok(None),
    }
}

/// Writes the blocklist's row of `account` from the newest `Block` that stands, if one does.
pub(crate) fn list_block_in(tx: &Transaction<'_>, account: &[u8; ACCOUNT_ID_LEN]) -> Result<bool> {
    let Some(id) = block_state(tx, account)?.newest_live() else { return Ok(false) };
    let (ms, source): (i64, u8) =
        tx.query_row("SELECT blocked_ms, source FROM sync_lww WHERE kind = 5 AND key = ?1", [&block_key(account, &id)[..]], |r| Ok((r.get(0)?, r.get(1)?)))?;
    tx.execute(
        "INSERT INTO blocklist (account_id, blocked_ms, source) VALUES (?1, ?2, ?3) ON CONFLICT (account_id) DO UPDATE SET blocked_ms = excluded.blocked_ms, source = excluded.source",
        params![&account[..], ms, source],
    )?;
    Ok(true)
}

/// [`list_block_in`] for every account of which a `Block` is stored: on a device just linked, which got
/// the blocks as ops.
pub(crate) fn list_blocks_in(tx: &Transaction<'_>) -> Result<()> {
    let accounts: BTreeSet<Vec<u8>> = {
        let mut st = tx.prepare("SELECT key FROM sync_lww WHERE kind = 5")?;
        st.query_map([], |r| r.get::<_, Vec<u8>>(0))?.map(|k| Ok(k?.get(..ACCOUNT_ID_LEN).unwrap_or_default().to_vec())).collect::<Result<_>>()?
    };
    for a in accounts {
        list_block_in(tx, &arr(&a, "sync_lww block key")?)?;
    }
    Ok(())
}

fn is_contact(tx: &Transaction<'_>, account: &[u8; ACCOUNT_ID_LEN]) -> Result<bool> {
    Ok(tx.query_row("SELECT 1 FROM contact WHERE account_id = ?1", [&account[..]], |_| Ok(())).optional()?.is_some())
}

/// What a block takes from an account at once: every session, a join under way with all it has, and
/// the outbox rows to it, which it returns (§5.3). Nothing is taken from a blocked account and
/// nothing goes to it. What the user wrote before the block is given up where its time is known (`apply_body`):
/// a device may hear of it only when it's over, and what the user wrote after it is to go.
fn cut_off(tx: &Transaction<'_>, account: &[u8; ACCOUNT_ID_LEN]) -> Result<Dropped> {
    tx.execute("DELETE FROM session WHERE peer_account_id = ?1", [&account[..]])?;
    tx.execute("DELETE FROM session_number WHERE account_id = ?1", [&account[..]])?;
    drop_contact_state(tx, account)?;
    crate::account::end_join(tx, account)?;
    crate::account::drop_claims(tx, account)?;
    crate::account::drop_waiting_rows(tx, account)
}

/// The rows `account::block` deletes but the sessions and their numbers, which the caller does (its
/// stored manifest stays, as there).
pub(crate) fn drop_contact_state(tx: &Transaction<'_>, account: &[u8; ACCOUNT_ID_LEN]) -> Result<()> {
    for t in ["DELETE FROM prekey WHERE account_id = ?1", "DELETE FROM request WHERE requester_id = ?1"] {
        tx.execute(t, [&account[..]])?;
    }
    for t in ["DELETE FROM address_key_set WHERE account_id = ?1", "DELETE FROM contact WHERE account_id = ?1"] {
        tx.execute(t, [&account[..]])?;
    }
    // nor are its prekey records still waiting for its manifest kept (M1a §5.4)
    crate::account::drop_waiting_prekeys(tx, &account[..])?;
    // a removed or blocked account is no mailbox (§5.2)
    tx.execute("DELETE FROM mailbox_own WHERE account_id = ?1", [&account[..]])?;
    // nor forwarded, offered or re-sent to (§4.5, B9)
    crate::account::drop_forwards(tx, account)?;
    // and the finished join by its invite: only a new one lets it be a contact again (§2.5)
    crate::account::drop_finished_join(tx, account)?;
    // nor does anything of it that waits here come back at a later start (§7.7)
    crate::account::drop_pending(tx, account)?;
    Ok(())
}

/// A `ContactAdded` here (§4.2): the contact's manifest through the steps of any manifest
/// ([`account::take_added_manifest_in`]); its row (a new
/// contact takes the row's nickname and verified flag; one held keeps its own, which kind 3
/// decides; "not answered yet" only ever ends), and its sets as a link brings them, with no sending device. `origin_invite_tag`
/// names the invite as this device stores it, if it does.
fn put_contact(tx: &Transaction<'_>, sealing: &mut Sealing<'_>, c: &hp_wire::sync::ContactAdded, now_ms: u64) -> Result<ContactNews> {
    let acc = c.row.account_id;
    let (news, late) = account::take_added_manifest_in(tx, sealing.sealer, &c.manifest, &c.manifest.encode()?, now_ms)?;
    let name = normalize_name(&c.row.display_name.0);
    let nick = (!c.row.nickname.0.is_empty()).then(|| normalize_name(&c.row.nickname.0));
    let origin: Option<i64> = match c.row.origin_invite_tag {
        Some(t) => tx.query_row("SELECT invite_id FROM invite WHERE invite_tag = ?1", [&t[..]], |r| r.get(0)).optional()?,
        None => None,
    };
    let reintro = match &c.row.reintro_secret {
        Some(k) => Some(sealing.sealer.seal(sealing.rng, "contact", "reintro_secret_sealed", &acc, k.expose_secret())?),
        None => None,
    };
    tx.execute(
        "INSERT INTO contact (account_id, display_name, name_skeleton, nickname, nickname_skeleton, verified, provisional, origin_invite, added_ms, reintro_secret_sealed, unanswered) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, ?8, ?9, ?10) \
         ON CONFLICT (account_id) DO UPDATE SET display_name = excluded.display_name, name_skeleton = excluded.name_skeleton, provisional = 0, \
         provisional_until_ms = NULL, origin_invite = coalesce(excluded.origin_invite, contact.origin_invite), \
         reintro_secret_sealed = coalesce(excluded.reintro_secret_sealed, contact.reintro_secret_sealed), unanswered = min(contact.unanswered, excluded.unanswered)",
        params![&acc[..], name, skeleton(&name), nick, nick.as_deref().map(skeleton), i64::from(c.row.verified), origin, c.row.added_ms as i64, reintro, c.row.unanswered],
    )?;
    for set in &c.aks {
        let (v, mv) = (set.aks_version as i64, set.manifest_version as i64);
        let held: Option<i64> =
            tx.query_row("SELECT 1 FROM address_key_set WHERE account_id = ?1 AND aks_version = ?2 AND from_device IS NULL", params![&acc[..], v], |r| r.get(0)).optional()?;
        if held.is_some() {
            continue;
        }
        let enc = zeroize::Zeroizing::new(set.encode()?);
        let sealed = sealing.sealer.seal(sealing.rng, "address_key_set", "keys_sealed", &account::aks_row_key(&acc, set.aks_version), &enc)?;
        tx.execute(
            "INSERT INTO address_key_set (account_id, aks_version, manifest_version, effective_epoch, intro_permitted, keys_sealed, received_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![&acc[..], v, mv, set.effective_epoch as i64, i64::from(set.intro_key.is_some()), sealed, now_ms as i64],
        )?;
    }
    account::prune_contact_sets(tx, sealing.sealer, &acc)?;
    // a prekey record that waited here for this manifest goes to the own other devices, as one
    // that came late in any other way (§4.1); this op's own row is stored already
    contact_changed_in(tx, sealing.sealer, &acc, &late, now_ms)?;
    Ok(news)
}

/// Kinds 8 and 9 (opkinds): stores the invite `r`, as the link transfer does (a new local id, its
/// seed, access key and the secret for its copies sealed, no bundle: [`account::reseal_invite`] makes a reusable one's
/// bundle with the account here), or updates the one stored here: its label, and its state, which
/// only moves on (open, used). A link that expired or was revoked here stays so. Its `min_work`
/// stays this device's own (each device's flood control sets it).
fn put_invite(tx: &Transaction<'_>, sealing: &mut Sealing<'_>, own: &OwnDevices, r: &InviteRow, now_ms: u64) -> Result<Option<Effect>> {
    let label = text(&r.label).filter(|l| !l.is_empty());
    let here: Option<(i64, i64)> = tx.query_row("SELECT invite_id, state FROM invite WHERE invite_tag = ?1", [&r.invite_tag[..]], |q| Ok((q.get(0)?, q.get(1)?))).optional()?;
    // a link whose maker the own manifest lists as revoked is stored revoked, with no seed, access
    // key or prekey seed: the revoked device knows them (orch 7812318125, ruling B). Not a reusable
    // one whose maker left by itself: it belongs to another device now (M5a §3.4)
    let maker = if r.kind == 2 { crate::leave::maker_now(tx, &r.creator_device_id)? } else { r.creator_device_id };
    let revoked_maker = own.revoked.contains(&maker);
    match here {
        Some((_, state)) if state >= 3 => return Ok(None),
        Some((id, _)) if revoked_maker => {
            account::close_invite_in(tx, id)?;
            return Ok(Some(Effect::InviteRevoked(r.invite_tag)));
        }
        None if revoked_maker => {
            let id: i64 = tx.query_row("SELECT coalesce(max(invite_id), 0) + 1 FROM invite", [], |q| q.get(0))?;
            tx.execute(
                "INSERT INTO invite (invite_id, kind, seed_sealed, invite_tag, access_key_sealed, label, created_ms, expiry_min, state, min_work, bundle_sealed, creator_device_id) \
                 VALUES (?1, ?2, x'', ?3, NULL, ?4, ?5, ?6, 4, ?7, x'', ?8)",
                params![id, r.kind, &r.invite_tag[..], label, r.created_ms as i64, r.expiry_min, r.min_work, &r.creator_device_id[..]],
            )?;
            return Ok(None);
        }
        Some((id, _)) => {
            tx.execute("UPDATE invite SET label = ?1, state = max(state, ?2) WHERE invite_id = ?3", params![label, r.state, id])?;
        }
        None => {
            let id: i64 = tx.query_row("SELECT coalesce(max(invite_id), 0) + 1 FROM invite", [], |q| q.get(0))?;
            let rk = (id as u64).to_be_bytes();
            let seed = sealing.sealer.seal(sealing.rng, "invite", "seed_sealed", &rk, r.seed.expose_secret())?;
            let access = match &r.access_key {
                Some(k) => Some(sealing.sealer.seal(sealing.rng, "invite", "access_key_sealed", &rk, k.expose_secret())?),
                None => None,
            };
            let secret = match &r.key_secret {
                Some(k) => Some(sealing.sealer.seal(sealing.rng, "invite", "key_secret_sealed", &rk, k.expose_secret())?),
                None => None,
            };
            let creator = (maker != own.device).then_some(&maker[..]);
            tx.execute(
                "INSERT INTO invite (invite_id, kind, seed_sealed, invite_tag, access_key_sealed, label, created_ms, expiry_min, state, min_work, bundle_sealed, creator_device_id, key_secret_sealed) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, x'', ?11, ?12)",
                params![id, r.kind, seed, &r.invite_tag[..], access, label, r.created_ms as i64, r.expiry_min, r.state, r.min_work, creator, secret],
            )?;
            if r.kind == 2 {
                tx.execute(
                    "INSERT INTO flood_state (invite_id, ring, ring_hour, protected, quiet_hours, min_work_prev, min_work_changed_ms) VALUES (?1, ?2, ?3, 0, 0, ?4, 0)",
                    params![id, crate::lanes::FloodState::new(now_ms).ring_bytes(), (now_ms / 3_600_000) as i64, r.min_work],
                )?;
            }
        }
    }
    Ok(Some(Effect::InviteChanged(r.invite_tag)))
}

/// Kind 14: a one-to-one conversation's timer (0 = off), its row made if there is none yet (as
/// the link transfer makes it).
fn put_timer(tx: &Transaction<'_>, conv_id: &[u8; 16], peer: &[u8; ACCOUNT_ID_LEN], disappearing_s: u32) -> Result<()> {
    let d = (disappearing_s != 0).then_some(i64::from(disappearing_s));
    tx.execute(
        "INSERT INTO conversation (conv_id, kind, peer_account_id, disappearing_s) VALUES (?1, 1, ?2, ?3) ON CONFLICT (conv_id) DO UPDATE SET disappearing_s = excluded.disappearing_s",
        params![&conv_id[..], &peer[..], d],
    )?;
    Ok(())
}

/// Revokes the invite `tag` here, as [`account::revoke_invite`] does. False if none is stored.
fn revoke_here(tx: &Transaction<'_>, tag: &[u8; TAG_LEN]) -> Result<bool> {
    let id: Option<i64> = tx.query_row("SELECT invite_id FROM invite WHERE invite_tag = ?1", [&tag[..]], |r| r.get(0)).optional()?;
    let Some(id) = id else { return Ok(false) };
    account::close_invite_in(tx, id)?;
    Ok(true)
}

fn text(t: &UserText) -> Option<String> {
    String::from_utf8(t.0.clone()).ok()
}

/// Kind 7 (§4.3, step 6a's order): whether the own set `s`, made by `maker`, wins over the set that
/// stands, made by the device stored in `sync_lww`. Never by the counter. The higher
/// `(manifest_version, aks_version)` pair wins among makers of the current own manifest; equal
/// pairs from two makers go to the lower BLAKE3 of the public set, the same maker's never wins;
/// with no stored row it wins (as [`crate::syncsm`]).
fn aks_wins_here(tx: &Transaction<'_>, sealer: &ColumnSealer, own: &OwnDevices, s: &hp_wire::OwnAddressKeySet, maker: &Dev) -> Result<bool> {
    let Some(stored) = lww_id(tx, sync_kind::AKS_UPDATE, &own.account)? else { return Ok(true) };
    let Some(cur) = account::current_aks_tx(tx, sealer, &own.account)? else { return Ok(true) };
    Ok(match aks_order(((cur.manifest_version, cur.aks_version), stored.device_id), ((s.set.manifest_version, s.set.aks_version), *maker), &own.current) {
        AksOrder::Wins => true,
        AksOrder::Loses => false,
        AksOrder::Tie => stored.device_id != *maker && aks_tie_wins(&cur, &s.set)?,
    })
}

/// The body's effect on the tables, once its `sync_lww` row is stored. `sealing` seals the key
/// that a `MailboxChoice` or a `MailboxDuty` carries; `by_peer`: another own device made the op;
/// `cut_rose`: [`put_row`]'s answer.
#[allow(clippy::too_many_arguments)]
fn apply_body(tx: &Transaction<'_>, own: &OwnDevices, body: &SyncBody, by_peer: bool, cut_rose: bool, sealing: &mut Sealing<'_>, news: &mut MailboxNews, contact: &mut Option<ContactNews>, waiting: &mut Dropped, now_ms: u64) -> Result<Option<Effect>> {
    Ok(match body {
        SyncBody::ContactUpdate { account_id, nickname, verified } => {
            let nick = (!nickname.0.is_empty()).then(|| normalize_name(&nickname.0));
            let n = tx.execute(
                "UPDATE contact SET nickname = ?1, nickname_skeleton = ?2, verified = ?3 WHERE account_id = ?4",
                params![nick, nick.as_deref().map(skeleton), i64::from(*verified), &account_id[..]],
            )?;
            (n > 0).then_some(Effect::ContactChanged(*account_id))
        }
        // a removal has its effect only if no `ContactAdded` is left for the key after its
        // deletions: an older removal never deletes a contact added again (Stand-in, si_r1)
        SyncBody::ContactRemoved { account_id } => {
            if lww_id(tx, sync_kind::CONTACT_ADDED, account_id)?.is_some() {
                return Ok(None);
            }
            // a removed mailbox is a released one: its key is held, so the next own set drops it
            let slot: Option<u8> = tx.query_row("SELECT slot FROM mailbox_own WHERE account_id = ?1", [&account_id[..]], |r| r.get(0)).optional()?;
            if let Some(slot) = slot {
                account::release_slot(tx, sealing.sealer, &mut *sealing.rng, slot, crate::aks::tag_epoch(now_ms))?;
                news.mailboxes_changed = true;
            }
            crate::account::drop_contact_sessions(tx, account_id)?;
            drop_contact_state(tx, account_id)?;
            // nor is a removed contact served (§5.6); `receive` deletes its bucket after the commit
            news.duties_changed |= mailbox_store::end_duty(tx, account_id)?;
            Some(Effect::ContactRemoved(*account_id))
        }
        SyncBody::ContactAdded(c) => {
            // a blocked account gets no contact (§4.3): its row is kept, its effect is not
            if block_state(tx, &c.row.account_id)?.blocked() {
                return Ok(None);
            }
            *contact = Some(put_contact(tx, sealing, c, now_ms)?);
            Some(Effect::ContactAdded(c.row.account_id))
        }
        SyncBody::ContactPrekey { account_id, record } => {
            let m: Option<Vec<u8>> = tx.query_row("SELECT bytes FROM manifest WHERE account_id = ?1", [&account_id[..]], |r| r.get(0)).optional()?;
            let Some(m) = m else { return Ok(None) };
            let m = Manifest::decode(&m)?;
            let stored: Option<i64> =
                tx.query_row("SELECT created_s FROM prekey WHERE account_id = ?1 AND device_id = ?2", params![&account_id[..], &record.device_id[..]], |r| r.get(0)).optional()?;
            let bytes = record.encode();
            // checked as a record from the contact itself (M1b), against its stored manifest
            match crate::prekey::verify_prekey(&bytes, &m, stored.map(|s| s.max(0) as u64), now_ms / 1000) {
                Ok((rec, crate::prekey::PrekeyOutcome::Store)) => {
                    tx.execute(
                        "INSERT INTO prekey (account_id, device_id, spk_id, created_s, record) VALUES (?1, ?2, ?3, ?4, ?5) \
                         ON CONFLICT (account_id, device_id) DO UPDATE SET spk_id = excluded.spk_id, created_s = excluded.created_s, record = excluded.record",
                        params![&account_id[..], &rec.device_id[..], rec.spk_id, rec.created_at as i64, bytes],
                    )?;
                    Some(Effect::ContactPrekey(*account_id))
                }
                _ => None,
            }
        }
        SyncBody::Block(b) => {
            // also if it's over already, and the account is a contact again: what was written before it
            crate::account::give_up(tx, &b.account_id, Some(b.blocked_ms))?;
            refresh_block(tx, &b.account_id, cut_rose, news, waiting)?
        }
        SyncBody::Unblock { account_id, .. } => refresh_block(tx, account_id, cut_rose, news, waiting)?,
        // the user wrote or called on another own device: nothing is held back here any more either
        SyncBody::Answered { account_id } => {
            (tx.execute("UPDATE contact SET unanswered = 0 WHERE account_id = ?1 AND unanswered = 1", [&account_id[..]])? > 0).then_some(Effect::ContactChanged(*account_id))
        }
        SyncBody::DoorList(_) => Some(Effect::DoorList),
        SyncBody::BlockedBy { account_id, .. } => Some(Effect::BlockedBy(*account_id)),
        SyncBody::Came { .. } | SyncBody::Mark { .. } | SyncBody::LinkShared(_) | SyncBody::DoorOpened { .. } => Some(Effect::Other),
        SyncBody::MailboxExclude { account_id, excluded } => {
            if *excluded {
                tx.execute("INSERT OR IGNORE INTO mailbox_exclude (account_id) VALUES (?1)", [&account_id[..]])?;
            } else {
                tx.execute("DELETE FROM mailbox_exclude WHERE account_id = ?1", [&account_id[..]])?;
            }
            Some(Effect::Other)
        }
        SyncBody::MailboxChoice(m) => {
            *news = mailbox_store::apply_choice(tx, sealing, m, by_peer, now_ms)?;
            Some(if news.mailboxes_changed { Effect::MailboxesChanged } else { Effect::Other })
        }
        SyncBody::MailboxDuty(d) => {
            *news = mailbox_store::apply_duty(tx, sealing, d)?;
            Some(if news.duties_changed { Effect::DutyChanged(d.owner) } else { Effect::Other })
        }
        SyncBody::InviteCreated(r) | SyncBody::InviteChanged(r) => put_invite(tx, sealing, own, r, now_ms)?,
        SyncBody::InvitePrekey { invite_tag, prekey_id, created_s, seed, superseded_ms, delete_after_ms } => {
            let here: Option<(i64, i64, i64, Option<Vec<u8>>)> = tx
                .query_row("SELECT invite_id, kind, state, creator_device_id FROM invite WHERE invite_tag = ?1", [&invite_tag[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .optional()?;
            // an invite that expired or was revoked here keeps no prekey seed, nor one whose maker
            // the own manifest lists as revoked (ruling B)
            let Some((id, 2, 1, creator)) = here else { return Ok(None) };
            if creator.is_some_and(|c| own.revoked.iter().any(|d| d[..] == c[..])) {
                return Ok(None);
            }
            let s = SecretBytes::<32>::from_array(*seed.expose_secret());
            let pubk = *hp_crypto::XwhSecretKey::from_seed(account::copy32(&s)).public_key().as_bytes();
            let mut rk = (id as u64).to_be_bytes().to_vec();
            rk.extend_from_slice(&prekey_id.to_be_bytes());
            let sealed = sealing.sealer.seal(sealing.rng, "invite_prekey", "seed_sealed", &rk, s.expose_secret())?;
            // a newer op for the same id wins whole (the seed too), so every device holds one key
            tx.execute(
                "INSERT INTO invite_prekey (invite_id, prekey_id, created_s, pub, seed_sealed, superseded_ms, delete_after_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
                 ON CONFLICT (invite_id, prekey_id) DO UPDATE SET created_s = excluded.created_s, pub = excluded.pub, seed_sealed = excluded.seed_sealed, \
                 superseded_ms = excluded.superseded_ms, delete_after_ms = excluded.delete_after_ms",
                params![id, prekey_id, *created_s as i64, &pubk[..], sealed, superseded_ms.map(|t| t as i64), delete_after_ms.map(|t| t as i64)],
            )?;
            Some(Effect::InviteChanged(*invite_tag))
        }
        // as `ContactRemoved`: a revocation has its effect only if no `InviteCreated` is left for
        // the tag after its deletions
        SyncBody::InviteRevoked { invite_tag } => {
            if lww_id(tx, sync_kind::INVITE_CREATED, invite_tag)?.is_some() {
                return Ok(None);
            }
            let was_here = revoke_here(tx, invite_tag)?;
            blockstore::tidy_in(tx)?;
            was_here.then_some(Effect::InviteRevoked(*invite_tag))
        }
        SyncBody::Setting(st) => {
            match (setting_row(st), st) {
                (Some((k, v)), _) => {
                    tx.execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)", params![k, v])?;
                }
                (None, Setting::DisplayName(n)) => {
                    tx.execute("UPDATE account SET display_name = ?1 WHERE id = 1", [normalize_name(&n.0)])?;
                }
                (None, _) => return Ok(None),
            }
            Some(Effect::SettingChanged)
        }
        SyncBody::ConversationSetting { conv_id, peer, disappearing_s } => {
            // once a message that sets the timer is here, the messages decide (§4.1): the contact can
            // set it too, and its message may have come before this op
            let c = i64::from(hp_wire::session::ctype::DISAPPEARING);
            if tx.query_row("SELECT EXISTS (SELECT 1 FROM message WHERE conv_id = ?1 AND content_type = ?2)", params![&conv_id[..], c], |r| r.get(0))? {
                return Ok(None);
            }
            put_timer(tx, conv_id, peer, *disappearing_s)?;
            Some(Effect::ConversationChanged(*conv_id))
        }
        SyncBody::RequestDone { request_id } => (tx.execute("DELETE FROM request WHERE request_id = ?1", [&request_id[..]])? > 0).then_some(Effect::RequestDone(*request_id)),
        SyncBody::DeviceLabel { device_id, label } => {
            let l = text(label).filter(|s| !s.is_empty());
            if *device_id == own.device {
                tx.execute("UPDATE device_self SET label = ?1 WHERE id = 1", [&l])?;
            } else {
                tx.execute("INSERT INTO own_device (device_id, label) VALUES (?1, ?2) ON CONFLICT (device_id) DO UPDATE SET label = excluded.label", params![&device_id[..], l])?;
            }
            Some(Effect::Other)
        }
        _ => None,
    })
}

/// A `Block` or `Unblock` from `session` whose pair is in `sync_gone` (§4.3; Q-S17, Q-S18,
/// Q-S20), as [`crate::syncsm`]: `None` if it is not; otherwise the op is dropped, whatever its
/// id, and what to send back comes (`Some(None)`: nothing). Only a `Block` whose `Unblock` is
/// gone gets that `Unblock` back, under its stored id, once per round, and is kept as a gone
/// kind 5 row if there is none (a lone `Unblock` left none); an `Unblock` changes nothing.
fn block_gone(tx: &Transaction<'_>, hk: &SyncHashKey, mem: &mut RepairMemory, session: Dev, op: &SyncOp, account: &[u8; ACCOUNT_ID_LEN], key: &[u8]) -> Result<Option<Option<SyncOp>>> {
    let Some((_, named)) = split_block_key(key) else { return Ok(None) };
    let gone = |kind: u8| -> Result<Option<OpId>> {
        let h = hk.key_hash(kind, key);
        let mut st = tx.prepare("SELECT counter, device_id FROM sync_gone WHERE kind = ?1 AND key_hash = ?2")?;
        let rows: Vec<(i64, Vec<u8>)> = st.query_map(params![kind, &h[..]], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<core::result::Result<_, _>>()?;
        let mut min: Option<OpId> = None;
        for (c, d) in rows {
            let id = id_of(c, &d)?;
            min = Some(min.map_or(id, |m| m.min(id)));
        }
        Ok(min)
    };
    let is_block = matches!(op.body, SyncBody::Block(_));
    let g6 = gone(sync_kind::UNBLOCK)?;
    let g5 = if is_block { gone(sync_kind::BLOCK)? } else { None };
    if g6.is_none() && g5.is_none() {
        return Ok(None);
    }
    if is_block && g6.is_some() && g5.is_none() {
        // Q-S20 as changed (orch, 2026-12-17): kept as a gone kind 5 row, so the kind 5 digests
        // agree with a device that held the pair
        let h5 = hk.key_hash(sync_kind::BLOCK, key);
        tx.execute("INSERT OR IGNORE INTO sync_gone (kind, key_hash, counter, device_id) VALUES (5, ?1, ?2, ?3)", params![&h5[..], op.id.counter as i64, &op.id.device_id[..]])?;
    }
    match g6 {
        Some(gid) if is_block && mem.send_back_once(session, sync_kind::UNBLOCK, key) => {
            Ok(Some(Some(SyncOp { id: gid, body: SyncBody::Unblock { undoes: named, account_id: *account } })))
        }
        _ => Ok(Some(None)),
    }
}

/// An own device's last post of the backup to the mailboxes, from its `BackupPosted` op (§6.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackupPost {
    pub id: OpId,
    /// The week whose tags the pieces were put under.
    pub week: u32,
    /// When the full post was made; a retag's op repeats it.
    pub posted_ms: u64,
    /// The device's last full post: its op's counter and its time. Only a full post is dated in
    /// its own week.
    pub full: Option<(u64, u64)>,
}

/// The last post of each own device, this one included, the highest op first.
pub fn backup_posts(conn: &Connection) -> Result<Vec<BackupPost>> {
    type Row = (i64, Vec<u8>, u32, i64, Option<i64>, Option<i64>);
    let mut st = conn.prepare("SELECT counter, device_id, week, posted_ms, full_counter, full_ms FROM backup_post ORDER BY counter DESC, device_id DESC")?;
    let rows: Vec<Row> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?.collect::<core::result::Result<_, _>>()?;
    rows.into_iter()
        .map(|(c, d, week, ms, fc, fm)| Ok(BackupPost { id: id_of(c, &d)?, week, posted_ms: ms.max(0) as u64, full: fc.zip(fm).map(|(c, m)| (c.max(0) as u64, m.max(0) as u64)) }))
        .collect()
}

/// A `BackupPosted` op (module docs). One whose week is more than one ahead of this device's
/// clock, or whose full post is dated after its own week, is ignored, and a row stored under a
/// clock that ran fast goes: otherwise a device a year ahead would hold up every other device's
/// posts for a year (orch). Of the weeks only the newest is kept.
fn backup_posted(tx: &Transaction<'_>, id: &OpId, week: u32, posted_ms: u64, now_ms: u64) -> Result<Applied> {
    let last = crate::backup::week_of(now_ms).saturating_add(1);
    tx.execute("DELETE FROM sync_lww WHERE kind = ?1 AND key > ?2", params![sync_kind::BACKUP_POSTED, &last.to_be_bytes()[..]])?;
    tx.execute("DELETE FROM backup_post WHERE week > ?1", [last])?;
    let Ok(ms) = i64::try_from(posted_ms) else { return Ok(Applied::default()) };
    if week > last || crate::backup::week_of(posted_ms) > week {
        return Ok(Applied::default());
    }
    tx.execute(
        "INSERT INTO backup_post (device_id, counter, week, posted_ms) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (device_id) DO UPDATE SET counter = excluded.counter, week = excluded.week, posted_ms = excluded.posted_ms WHERE excluded.counter > counter",
        params![&id.device_id[..], id.counter as i64, week, ms],
    )?;
    if crate::backup::week_of(posted_ms) == week {
        // a full post, also one that arrives after its device's retag of it
        tx.execute(
            "UPDATE backup_post SET full_counter = ?2, full_ms = ?3 WHERE device_id = ?1 AND coalesce(full_counter, 0) < ?2",
            params![&id.device_id[..], id.counter as i64, ms],
        )?;
    }
    let key = week.to_be_bytes();
    let newer_week = tx.query_row("SELECT 1 FROM sync_lww WHERE kind = ?1 AND key > ?2", params![sync_kind::BACKUP_POSTED, &key[..]], |_| Ok(())).optional()?.is_some();
    let stored = !newer_week && lww_id(tx, sync_kind::BACKUP_POSTED, &key)?.is_none_or(|s| s < *id);
    if stored {
        tx.execute("DELETE FROM sync_lww WHERE kind = ?1", [sync_kind::BACKUP_POSTED])?;
        tx.execute(
            "INSERT INTO sync_lww (kind, key, counter, device_id) VALUES (?1, ?2, ?3, ?4)",
            params![sync_kind::BACKUP_POSTED, &key[..], id.counter as i64, &id.device_id[..]],
        )?;
    }
    Ok(Applied { effect: Some(Effect::Other), stored, ..Applied::default() })
}

/// Applies `op` (§4.2, §4.4). `session` is the own device whose session it came over, `None` for
/// an op made here. Mirrors [`crate::syncsm`]'s `apply`: the sender and the counter (the clock
/// moves even if a later rule drops the op), the removal guard (with the send-back against
/// `sync_gone`, once per key per round), what the op needs, last writer wins, the removal's
/// deletions and the orphan rule, then the body. A dropped op changes no table but the clock.
/// A body that carries a key (kinds 15, 17) is sealed into its row with `sealer` and `rng`. A
/// `ContactPresence` is merged
/// ([`mailbox_store::merge_presence`]) and leaves no `sync_lww` row. A `MailboxChoice` that loses
/// to the slot's row by the rule of §5.2 makes the row's op again here, with a new id, so that
/// every own device ends with the same row. An `AksUpdate` goes by the order of §4.3, never by
/// the counter ([`aks_wins_here`]); one whose maker the current own manifest lists as revoked is
/// refused, also with no kind 7 row stored (Q-6d-3).
#[allow(clippy::too_many_arguments)]
pub fn apply_op(
    tx: &Transaction<'_>,
    sealer: &ColumnSealer,
    rng: &mut dyn CryptoRng,
    hk: &SyncHashKey,
    own: &OwnDevices,
    mem: &mut RepairMemory,
    session: Option<Dev>,
    op: &SyncOp,
    now_ms: u64,
) -> Result<Applied> {
    apply_op_in(tx, sealer, rng, Some(hk), own, mem, session, op, now_ms)
}

/// [`apply_op`], with the hash key needed only for a kind a removal guards.
#[allow(clippy::too_many_arguments)]
fn apply_op_in(
    tx: &Transaction<'_>,
    sealer: &ColumnSealer,
    rng: &mut dyn CryptoRng,
    hk: Option<&SyncHashKey>,
    own: &OwnDevices,
    mem: &mut RepairMemory,
    session: Option<Dev>,
    op: &SyncOp,
    now_ms: u64,
) -> Result<Applied> {
    let mut out = Applied::default();
    let kind = op.body.kind();
    if !BODY_KINDS.contains(&kind) && kind != sync_kind::CONTACT_PRESENCE {
        return Ok(out);
    }
    if let Some(s) = session {
        if !op_sender_ok(&op.id, &s, &own.current, &own.revoked) {
            return Ok(out);
        }
        let mut c = clock(tx)?;
        if c.observe(op.id.counter).is_err() {
            return Ok(out);
        }
        put_clock(tx, &c)?;
    }
    if let SyncBody::ContactPresence(p) = &op.body {
        if p.account_id != own.account {
            mailbox_store::merge_presence(tx, p, now_ms)?;
        }
        return Ok(out);
    }
    let Some(key) = key_of(op, &own.account) else { return Ok(out) };
    if names_own(&op.body, &own.account) || !body_ok(&op.body) {
        return Ok(out);
    }
    if let SyncBody::BackupPosted { week, posted_ms } = op.body {
        return backup_posted(tx, &op.id, week, posted_ms, now_ms);
    }
    // a Block or Unblock whose Unblock is gone (Q-S18); one made here is new and cannot be
    // (orch 7808489675 point 6), so a block needs no hash key
    if let (SyncBody::Block(hp_wire::sync::BlockOp { account_id, .. }) | SyncBody::Unblock { account_id, .. }, Some(s)) = (&op.body, session) {
        let hk = hk.ok_or(IdentityError::InvalidInput("sync hash key"))?;
        if let Some(back) = block_gone(tx, hk, mem, s, op, account_id, &key)? {
            out.send_back = back;
            return Ok(out);
        }
    }
    // a removal guards its key; one held only as sync_gone is sent back (Q-S2, Q-S3, Q-S8)
    let (rid, hit) = removal_id(tx, hk, kind, &key)?;
    if rid.is_some_and(|r| r > op.id) {
        if let (Some((rk, gid)), Some(s), Some(ok)) = (hit, session, owner_key(kind, &key))
            && mem.send_back_once(s, rk, ok)
            && let Some(body) = removal_body(rk, ok)
        {
            out.send_back = Some(SyncOp { id: gid, body });
        }
        return Ok(out);
    }
    // what an op needs: no row if it is missing
    if let (Some(head), Some(ok)) = (needs(kind), owner_key(kind, &key))
        && lww_id(tx, head, ok)?.is_none()
    {
        return Ok(out);
    }
    if !blockstore::may_stand(tx, &op.body)? || dropped_here(tx, &op.body, now_ms)? {
        return Ok(out);
    }
    if let SyncBody::AksUpdate(s) = &op.body {
        // a revoked maker's set is refused, row or no row (Q-6d-3); the clock has moved
        if own.revoked.contains(&op.id.device_id) {
            return Ok(out);
        }
        // one made here stands: it was just made, above every pair stored (as in `syncsm`)
        let cur = if session.is_some() { account::current_aks_tx(tx, sealer, &own.account)? } else { None };
        if let Some(peer) = session
            && !aks_wins_here(tx, sealer, own, s, &op.id.device_id)?
        {
            account::hold_lost_set_tx(tx, sealer, rng, &own.account, s, now_ms)?;
            // what the sender knows (`aks_lag`): this very set, or one that gives way to it
            let holds = match &cur {
                Some(c) => bool::from(subtle::ConstantTimeEq::ct_eq(&c.encode()?[..], &s.set.encode()?[..])),
                None => false,
            };
            if holds {
                out.aks = AksHeard::Same { caught_up: aks_lag::confirmed(tx, &peer)? };
            } else {
                aks_lag::knows(tx, sealer, rng, &peer, &s.set)?;
            }
            return Ok(out);
        }
        let changed = session.is_some() && account::put_own_set_tx(tx, sealer, rng, &own.account, s, now_ms)?;
        if let (Some(peer), Some(c)) = (session, &cur) {
            // the sender holds the set that stands now; the others may know only the one before
            let caught_up = aks_lag::confirmed(tx, &peer)?;
            if changed {
                let rest: Vec<Dev> = own.others().into_iter().filter(|d| *d != peer).collect();
                aks_lag::replaced(tx, sealer, rng, &rest, c, &s.set)?;
                aks_lag::moved(tx, &peer, c, &s.set)?;
            }
            // after a revocation the set stands only once the manifest it names is here
            out.aks = if aks_waits(tx, &own.account)? { AksHeard::Waiting } else { AksHeard::Same { caught_up } };
        }
        tx.execute(
            "INSERT INTO sync_lww (kind, key, counter, device_id) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT (kind, key) DO UPDATE SET counter = excluded.counter, device_id = excluded.device_id, tombstone_until_ms = NULL, undoes = NULL",
            params![kind, &key, op.id.counter as i64, &op.id.device_id[..]],
        )?;
        out.stored = true;
        out.effect = Some(if changed { Effect::AksChanged } else { Effect::Other });
        if changed {
            // §6.1: the own set is in the backup; its maker posts it
            crate::posting::heard(tx, &op.id.device_id, Some(op.id.counter), now_ms)?;
        }
        return Ok(out);
    }
    let before = lww_id(tx, kind, &key)?;
    if before.is_some_and(|s| s >= op.id) {
        return Ok(out);
    }
    let whole = if whole_op_kind(kind) { Some(blockstore::seal_whole(&mut Sealing { sealer, rng }, &key, op)?) } else { None };
    let cut_rose = put_row(tx, own, kind, &key, op, whole.as_deref(), now_ms)?;
    out.stored = true;
    blockstore::after_stored(tx, &op.body)?;
    // §6.1: only a reusable invite is in the backup, and not that it was used
    let theirs = session.is_some() && op.id.device_id != own.device && crate::posting::changes_backup(kind);
    let invite = if theirs { crate::posting::invite_decided(tx, &op.body)? } else { None };
    // whoever claims to be an account that another own device blocks goes with it here; by what they
    // came, only this device knows
    let ways = match (&op.body, session) {
        (SyncBody::Block(b), Some(_)) => Some((b.account_id, blockstore::ways_at_block(tx, &b.account_id)?)),
        _ => None,
    };
    out.effect = apply_body(tx, own, &op.body, op.id.device_id != own.device, cut_rose, &mut Sealing { sealer, rng }, &mut out.mailbox, &mut out.contact, &mut out.waiting, now_ms)?;
    if let Some((who, ways)) = &ways {
        blockstore::say_blocked_ways(tx, sealer, rng, own, who, ways, now_ms)?;
    }
    for slot in std::mem::take(&mut out.mailbox.reassert) {
        remake(tx, own, sync_kind::MAILBOX_CHOICE, &[slot])?;
    }
    if theirs && (!crate::posting::about_invite(kind) || crate::posting::invite_decided(tx, &op.body)? != invite) {
        // it waits for a post that covers it
        crate::posting::heard(tx, &op.id.device_id, Some(op.id.counter), now_ms)?;
    }
    if let SyncBody::ContactAdded(c) = &op.body
        && session.is_some()
    {
        blockstore::say_again_in(tx, own, &c.row.account_id)?;
    }
    Ok(out)
}

/// Stores `op` as the newest at `(kind, key)` (its `sync_lww` row, a removal's tombstone and the
/// `undoes` of an `Unblock`), then a removal's deletions and the orphan rule (§4.4). A `Block`, or
/// the `Unblock` that names one, deletes what was before the newest `Block` as a `ContactRemoved`
/// of that id would; the answer is whether it told of a newer one than was known ([`BlockState::cut`]).
/// `whole`: the sealed op, for the kinds that `whole_op_kind` names.
fn put_row(tx: &Transaction<'_>, own: &OwnDevices, kind: u8, key: &[u8], op: &SyncOp, whole: Option<&[u8]>, now_ms: u64) -> Result<bool> {
    let cov = covered(kind);
    let blocked = split_block_key(key).map(|(a, _)| a).filter(|_| matches!(kind, sync_kind::BLOCK | sync_kind::UNBLOCK));
    let cut_was = match &blocked {
        Some(a) => block_state(tx, &a[..])?.cut(),
        None => None,
    };
    // a removal's tombstone, and an `Unblock`'s (Q-S19); a `RequestDone` is kept as long as a
    // link is (opkinds), so a request sent again is not stored again ([`request_done`]), and then
    // deleted ([`shrink`])
    let until = if kind == sync_kind::REQUEST_DONE {
        Some(now_ms.saturating_add(INVITE_LIFETIME.as_millis() as u64) as i64)
    } else {
        (!cov.is_empty() || kind == sync_kind::UNBLOCK).then(|| now_ms.saturating_add(SYNC_TOMBSTONE.as_millis() as u64) as i64)
    };
    let undoes = match &op.body {
        SyncBody::Unblock { undoes, .. } => Some(undoes_bytes(undoes)),
        _ => None,
    };
    let (blocked_ms, source) = match &op.body {
        SyncBody::Block(b) => (Some(i64::try_from(b.blocked_ms).map_err(|_| IdentityError::InvalidInput("blocked_ms"))?), Some(b.source)),
        _ => (None, None),
    };
    let stored_ms = (kind == sync_kind::MARK).then(|| now_ms.min(i64::MAX as u64) as i64);
    tx.execute(
        "INSERT INTO sync_lww (kind, key, counter, device_id, tombstone_until_ms, undoes, blocked_ms, source, body_sealed, stored_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) \
         ON CONFLICT (kind, key) DO UPDATE SET counter = excluded.counter, device_id = excluded.device_id, tombstone_until_ms = excluded.tombstone_until_ms, undoes = excluded.undoes, \
         blocked_ms = excluded.blocked_ms, source = excluded.source, body_sealed = excluded.body_sealed, stored_ms = excluded.stored_ms",
        params![kind, key, op.id.counter as i64, &op.id.device_id[..], until, undoes, blocked_ms, source, whole, stored_ms],
    )?;
    if kind == sync_kind::UNBLOCK {
        // Q-S19: every own other device must show it holds this row before it shrinks
        for d in own.others() {
            tx.execute("INSERT OR IGNORE INTO sync_mark (to_device, key) VALUES (?1, ?2)", params![&d[..], key])?;
        }
    }
    let mut cut_rose = false;
    let removal = match &blocked {
        Some(a) => {
            let cut = block_state(tx, &a[..])?.cut();
            cut_rose = cut > cut_was;
            cut.filter(|_| cut_rose).map(|c| (sync_kind::CONTACT_REMOVED, c, &a[..]))
        }
        None => owner_key(kind, key).filter(|_| !cov.is_empty()).map(|ok| (kind, op.id, ok)),
    };
    if let Some((kind, id, ok)) = removal {
        let mut rows: Vec<(u8, Vec<u8>, OpId)> = Vec::new();
        for k in covered(kind) {
            let mut st = tx.prepare("SELECT key, counter, device_id FROM sync_lww WHERE kind = ?1")?;
            let it: Vec<(Vec<u8>, i64, Vec<u8>)> = st.query_map([k], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<core::result::Result<_, _>>()?;
            for (rk, c, d) in it {
                if owner_key(*k, &rk) == Some(ok) {
                    rows.push((*k, rk, id_of(c, &d)?));
                }
            }
        }
        let refs: Vec<(u8, &[u8], OpId)> = rows.iter().map(|(k, key, id)| (*k, &key[..], *id)).collect();
        for i in removal_deletes(kind, id, &refs) {
            if let Some((k, key, _)) = rows.get(i) {
                tx.execute("DELETE FROM sync_lww WHERE kind = ?1 AND key = ?2", params![k, key])?;
            }
        }
    }
    Ok(cut_rose)
}

/// Makes the op stored at `(kind, key)` again here with a new id from the clock, waiting for every
/// own other device: its row stands, and the other devices take it by last writer wins.
fn remake(tx: &Transaction<'_>, own: &OwnDevices, kind: u8, key: &[u8]) -> Result<()> {
    let mut c = clock(tx)?;
    let id = c.next(own.device)?;
    put_clock(tx, &c)?;
    tx.execute(
        "INSERT INTO sync_lww (kind, key, counter, device_id) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (kind, key) DO UPDATE SET counter = excluded.counter, device_id = excluded.device_id",
        params![kind, key, id.counter as i64, &id.device_id[..]],
    )?;
    for d in own.others() {
        tx.execute("INSERT OR IGNORE INTO sync_pending (to_device, kind, key) VALUES (?1, ?2, ?3)", params![&d[..], kind, key])?;
    }
    Ok(())
}

/// Makes the op of a change made here, in the change's own transaction (opkinds; the pattern of
/// 6b's `block_with_op`): the state is already changed, so the op's body is not applied again; its
/// `sync_lww` row is stored with a new id from the clock (a removal's deletions included) and a
/// `sync_pending` row waits for each own other device of the current manifest. A new id is above
/// every id stored, so no removal can guard it and no hash key is needed. An op that needs a
/// contact or an invite (kinds 2, 3, 9, 10) is made only while its `sync_lww` row is there. An op
/// that is stored whole needs a sealer: [`make_op_in`].
/// Returns the new id, `None` when nothing was made.
pub(crate) fn make_in(tx: &Transaction<'_>, own: &OwnDevices, body: SyncBody, now_ms: u64) -> Result<Option<OpId>> {
    let kind = body.kind();
    if !BODY_KINDS.contains(&kind) || kind == sync_kind::AKS_UPDATE || whole_op_kind(kind) {
        return Err(IdentityError::InvalidInput("sync op kind"));
    }
    if names_own(&body, &own.account) {
        return Err(IdentityError::InvalidInput("sync op names the own account"));
    }
    // the id first, as a `Block`'s key is made from it; the clock is kept only once the op is made
    let mut c = clock(tx)?;
    let op = SyncOp { id: c.next(own.device)?, body };
    let key = key_of(&op, &own.account).ok_or(IdentityError::InvalidInput("sync op kind"))?;
    if let (Some(head), Some(ok)) = (needs(kind), owner_key(kind, &key))
        && lww_id(tx, head, ok)?.is_none()
    {
        return Ok(None);
    }
    put_clock(tx, &c)?;
    put_row(tx, own, kind, &key, &op, None, now_ms)?;
    for d in own.others() {
        tx.execute("INSERT OR IGNORE INTO sync_pending (to_device, kind, key) VALUES (?1, ?2, ?3)", params![&d[..], kind, &key])?;
    }
    Ok(Some(op.id))
}

/// [`make_in`] for the op of `(kind, key)`, its body built from the state here now ([`body_at`]).
/// Nothing is made when the state is not there.
pub(crate) fn make_from_state_in(tx: &Transaction<'_>, sealer: &ColumnSealer, own: &OwnDevices, kind: u8, key: &[u8], now_ms: u64) -> Result<Option<OpId>> {
    match body_at(tx, sealer, kind, key)? {
        Some(b) => make_in(tx, own, b, now_ms),
        None => Ok(None),
    }
}

/// Contact `account` changed here (its manifest, a prekey record or an address key set was
/// stored, or it became final), inside that change's transaction: once it is complete (final,
/// with its manifest and a usable set) and no `ContactAdded` is stored for it, its `ContactAdded`
/// and a `ContactPrekey` for each record held are made; with one stored, a `ContactPrekey` for
/// each of `prekeys_of` (the devices whose records were just stored). Nothing on a store with no own manifest.
pub(crate) fn contact_changed_in(tx: &Transaction<'_>, sealer: &ColumnSealer, account: &[u8; ACCOUNT_ID_LEN], prekeys_of: &[Dev], now_ms: u64) -> Result<()> {
    let Some(own) = OwnDevices::load_here(tx)? else { return Ok(()) };
    if *account == own.account {
        return Ok(());
    }
    if lww_id(tx, sync_kind::CONTACT_ADDED, account)?.is_none() {
        if make_from_state_in(tx, sealer, &own, sync_kind::CONTACT_ADDED, account, now_ms)?.is_none() {
            return Ok(());
        }
        let mut st = tx.prepare("SELECT device_id FROM prekey WHERE account_id = ?1 ORDER BY device_id")?;
        let devs: Vec<Vec<u8>> = st.query_map([&account[..]], |r| r.get(0))?.collect::<core::result::Result<_, _>>()?;
        drop(st);
        for d in devs {
            make_from_state_in(tx, sealer, &own, sync_kind::CONTACT_PREKEY, &[&account[..], &d[..]].concat(), now_ms)?;
        }
        blockstore::say_again_in(tx, &own, account)?;
    } else {
        for d in prekeys_of {
            make_from_state_in(tx, sealer, &own, sync_kind::CONTACT_PREKEY, &[&account[..], &d[..]].concat(), now_ms)?;
        }
    }
    Ok(())
}

/// The user renames or verifies contact `contact` here (§4.1): the contact row and its
/// `ContactUpdate` in one transaction. `nickname` `None` clears it.
pub fn update_contact_with_op(store: &mut Store, account: &Account, contact: &[u8; ACCOUNT_ID_LEN], nickname: Option<&str>, verified: bool, now_ms: u64, _rng: &mut dyn CryptoRng) -> Result<()> {
    if nickname.is_some_and(|n| n.len() > hp_wire::consts::DISPLAY_NAME_MAX) {
        return Err(IdentityError::InvalidInput("nickname longer than 64 bytes"));
    }
    txn(store, |tx, sealer| {
        let nick = nickname.filter(|n| !n.is_empty()).map(|n| normalize_name(n.as_bytes()));
        let n = tx.execute(
            "UPDATE contact SET nickname = ?1, nickname_skeleton = ?2, verified = ?3 WHERE account_id = ?4",
            params![nick, nick.as_deref().map(skeleton), i64::from(verified), &contact[..]],
        )?;
        if n == 0 {
            return Err(IdentityError::InvalidInput("no such contact"));
        }
        let own = OwnDevices::load_conn(tx, account)?;
        make_from_state_in(tx, sealer, &own, sync_kind::CONTACT_UPDATE, contact, now_ms)?;
        Ok(())
    })
}

/// The user removes contact `contact` here (§4.1): its contact state goes (as on a device that
/// applies the op) and its `ContactRemoved` is made, in one transaction.
pub fn remove_contact_with_op(store: &mut Store, account: &Account, contact: &[u8; ACCOUNT_ID_LEN], now_ms: u64, _rng: &mut dyn CryptoRng) -> Result<()> {
    txn(store, |tx, _| {
        drop_contact_state(tx, contact)?;
        let own = OwnDevices::load_conn(tx, account)?;
        make_in(tx, &own, SyncBody::ContactRemoved { account_id: *contact }, now_ms)?;
        Ok(())
    })?;
    store.note_key_deletion();
    Ok(())
}

/// The user changes a setting here (§4.1): its row (the account's name: the `account` row) and its
/// `Setting` op in one transaction. A name longer than the wire allows is refused.
pub fn set_setting_with_op(store: &mut Store, setting: Setting, now_ms: u64) -> Result<()> {
    if let Setting::DisplayName(n) = &setting
        && n.0.len() > hp_wire::consts::DISPLAY_NAME_MAX
    {
        return Err(IdentityError::InvalidInput("display name longer than the wire allows"));
    }
    txn(store, |tx, _| {
        match (setting_row(&setting), &setting) {
            (Some((k, v)), _) => {
                tx.execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)", params![k, v])?;
            }
            (None, Setting::DisplayName(n)) => {
                tx.execute("UPDATE account SET display_name = ?1 WHERE id = 1", [normalize_name(&n.0)])?;
            }
            (None, _) => return Err(IdentityError::InvalidInput("setting")),
        }
        if let Some(own) = OwnDevices::load_here(tx)? {
            make_in(tx, &own, SyncBody::Setting(setting), now_ms)?;
        }
        Ok(())
    })
}

/// The user sets a one-to-one conversation's disappearing timer here (§4.1; 0 = off): the
/// conversation row and its `ConversationSetting` op in one transaction. The peer still gets
/// `DISAPPEARING`, sent by the node as before. A conversation with the own account is refused.
pub fn set_disappearing_with_op(store: &mut Store, conv_id: &[u8; 16], peer: &[u8; ACCOUNT_ID_LEN], disappearing_s: u32, now_ms: u64) -> Result<()> {
    txn(store, |tx, _| {
        let own = OwnDevices::load_here(tx)?;
        let me: Option<Vec<u8>> = tx.query_row("SELECT account_id FROM account WHERE id = 1", [], |r| r.get(0)).optional()?;
        if me.as_deref() == Some(&peer[..]) {
            return Err(IdentityError::InvalidInput("own account"));
        }
        put_timer(tx, conv_id, peer, disappearing_s)?;
        if let Some(own) = own {
            make_in(tx, &own, SyncBody::ConversationSetting { conv_id: *conv_id, peer: *peer, disappearing_s }, now_ms)?;
        }
        Ok(())
    })
}

/// Invite `invite_id` was made here (§4.1), inside its transaction: its `InviteCreated`, and a
/// reusable one's `InvitePrekey` for each prekey held. Nothing on a store with no own manifest.
pub(crate) fn invite_made_in(tx: &Transaction<'_>, sealer: &ColumnSealer, invite_id: i64, now_ms: u64) -> Result<()> {
    let Some(own) = OwnDevices::load_here(tx)? else { return Ok(()) };
    let tag = invite_tag_of(tx, invite_id)?;
    if make_from_state_in(tx, sealer, &own, sync_kind::INVITE_CREATED, &tag, now_ms)?.is_some() {
        invite_prekeys_in(tx, sealer, &own, invite_id, &tag, now_ms, None)?;
    }
    Ok(())
}

/// Invite `invite_id` changed here (it was used), inside that change's transaction: its
/// `InviteChanged`, made only while its `InviteCreated` is stored (what an op needs).
pub(crate) fn invite_changed_in(tx: &Transaction<'_>, sealer: &ColumnSealer, invite_id: i64, now_ms: u64) -> Result<()> {
    let Some(own) = OwnDevices::load_here(tx)? else { return Ok(()) };
    let tag = invite_tag_of(tx, invite_id)?;
    make_from_state_in(tx, sealer, &own, sync_kind::INVITE_CHANGED, &tag, now_ms)?;
    Ok(())
}

/// A reusable invite's prekeys were rotated here, inside that transaction: an `InvitePrekey` for
/// the new prekey (no deadline) and for each one the rotation gave the deadline `delete_after_ms`.
pub(crate) fn invite_rotated_in(tx: &Transaction<'_>, sealer: &ColumnSealer, invite_id: i64, delete_after_ms: u64, now_ms: u64) -> Result<()> {
    let Some(own) = OwnDevices::load_here(tx)? else { return Ok(()) };
    let tag = invite_tag_of(tx, invite_id)?;
    invite_prekeys_in(tx, sealer, &own, invite_id, &tag, now_ms, Some(delete_after_ms))
}

/// The user revoked invite `invite_id` here, inside that transaction: its `InviteRevoked`.
pub(crate) fn invite_revoked_in(tx: &Transaction<'_>, invite_id: i64, now_ms: u64) -> Result<()> {
    let Some(own) = OwnDevices::load_here(tx)? else { return Ok(()) };
    let tag = invite_tag_of(tx, invite_id)?;
    make_in(tx, &own, SyncBody::InviteRevoked { invite_tag: tag }, now_ms)?;
    blockstore::tidy_in(tx)
}

/// This device applies an own manifest that removes `removed`, inside that transaction (M5a §3.2
/// step 4; orch 7812318125 and 7812439098, the Stand-in's 7812342121). The open links, single-use
/// and reusable, that a removed or revoked device made are closed here, and so are the ones this
/// device made itself: it cannot know which of its ops the removed device already took by sync.
/// Each goes as an `InviteRevoked` to the own other devices of the new manifest. A link made by
/// another current device is left alone (that device closes its own), so the revoker's
/// replacement links stay open. Returns the links closed, `None` when none was, in the form the
/// revoker reports them ([`account::Revocation`]): the single-use ones, and the reusable ones for
/// the user to replace.
///
/// If the manifest is a leave that came from the leaving device itself, the reusable links stay
/// open ([`crate::leave::links_stay`]); the single-use ones close as said.
#[allow(clippy::type_complexity)]
pub(crate) fn links_closed_by_removal_in(tx: &Transaction<'_>, removed: &[Dev], now_ms: u64) -> Result<Option<(Vec<i64>, Vec<account::ReplacedLink>)>> {
    let Some(own) = OwnDevices::load_here(tx)? else { return Ok(None) };
    let stay = crate::leave::links_stay(tx, &own, removed)?;
    let open: Vec<(i64, Vec<u8>, i64, Option<String>, i64, bool, Option<Vec<u8>>)> = {
        let mut st = tx.prepare(
            "SELECT invite_id, invite_tag, kind, label, expiry_min, access_key_sealed IS NOT NULL, creator_device_id FROM invite WHERE state = 1 ORDER BY invite_id",
        )?;
        let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    let (mut single, mut reusable) = (Vec::new(), Vec::new());
    for (id, tag, kind, label, expiry, word, creator) in open {
        let maker: Dev = match creator {
            Some(c) => arr(&c, "creator_device_id")?,
            None => own.device,
        };
        if (maker != own.device && !removed.contains(&maker) && !own.revoked.contains(&maker)) || (stay && kind == 2) {
            continue;
        }
        let tag: [u8; TAG_LEN] = arr(&tag, "invite_tag")?;
        account::close_invite_in(tx, id)?;
        make_in(tx, &own, SyncBody::InviteRevoked { invite_tag: tag }, now_ms)?;
        if kind == 1 {
            single.push(id);
        } else {
            let expiry_min = u32::try_from(expiry).map_err(|_| IdentityError::Corrupt("invite expiry"))?;
            reusable.push(account::ReplacedLink { invite_id: id, label, expiry_min, had_access_word: word });
        }
    }
    if !reusable.is_empty() {
        blockstore::tidy_in(tx)?;
    }
    Ok((!single.is_empty() || !reusable.is_empty()).then_some((single, reusable)))
}

/// A request on a reusable link was answered here (accepted or declined), inside that
/// transaction: its `RequestDone`, so the other own devices drop it from their lanes.
pub(crate) fn request_done_in(tx: &Transaction<'_>, request_id: &[u8; 16], now_ms: u64) -> Result<()> {
    let Some(own) = OwnDevices::load_here(tx)? else { return Ok(()) };
    make_in(tx, &own, SyncBody::RequestDone { request_id: *request_id }, now_ms)?;
    Ok(())
}

/// Whether request `request_id` was already answered on an own device (a `RequestDone` is kept
/// for `INVITE_LIFETIME`): the same request sent again is not stored again.
pub(crate) fn request_done(conn: &Connection, request_id: &[u8; 16]) -> Result<bool> {
    Ok(lww_id(conn, sync_kind::REQUEST_DONE, request_id)?.is_some())
}

/// The `sync_lww` rows of invite ops deleted at a time the op carries (§4.4), on every device
/// alike: kinds 8 to 10 of a link past its expiry, and kind 10 of a prekey past its
/// `delete_after_ms`. Nothing is sent for them.
pub(crate) fn invite_rows_due_in(tx: &Transaction<'_>, now_ms: u64) -> Result<()> {
    let now_min = (now_ms / 60_000) as i64;
    let mut st = tx.prepare("SELECT invite_tag FROM invite WHERE (kind = 1 OR expiry_min != 0) AND expiry_min <= ?1")?;
    let tags: Vec<Vec<u8>> = st.query_map([now_min], |r| r.get(0))?.collect::<core::result::Result<_, _>>()?;
    drop(st);
    for t in tags {
        tx.execute("DELETE FROM sync_lww WHERE kind IN (?1, ?2, ?3) AND substr(key, 1, ?4) = ?5", params![sync_kind::INVITE_CREATED, sync_kind::INVITE_CHANGED, sync_kind::INVITE_PREKEY, TAG_LEN as i64, t])?;
    }
    let mut st = tx.prepare("SELECT i.invite_tag, p.prekey_id FROM invite_prekey p JOIN invite i ON i.invite_id = p.invite_id WHERE p.delete_after_ms IS NOT NULL AND p.delete_after_ms <= ?1")?;
    let pks: Vec<(Vec<u8>, u32)> = st.query_map([now_ms.min(i64::MAX as u64) as i64], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<core::result::Result<_, _>>()?;
    drop(st);
    for (t, pid) in pks {
        tx.execute("DELETE FROM sync_lww WHERE kind = ?1 AND key = ?2", params![sync_kind::INVITE_PREKEY, [&t[..], &pid.to_be_bytes()[..]].concat()])?;
    }
    Ok(())
}

fn invite_tag_of(conn: &Connection, invite_id: i64) -> Result<[u8; TAG_LEN]> {
    let t: Vec<u8> = conn.query_row("SELECT invite_tag FROM invite WHERE invite_id = ?1", [invite_id], |r| r.get(0))?;
    arr(&t, "invite_tag")
}

/// An `InvitePrekey` for each prekey of `invite_id` not yet past its deadline, or, with `only`,
/// for those with no deadline or that deadline.
fn invite_prekeys_in(tx: &Transaction<'_>, sealer: &ColumnSealer, own: &OwnDevices, invite_id: i64, tag: &[u8; TAG_LEN], now_ms: u64, only: Option<u64>) -> Result<()> {
    let mut st = tx.prepare(
        "SELECT prekey_id FROM invite_prekey WHERE invite_id = ?1 AND (delete_after_ms IS NULL OR (delete_after_ms > ?2 AND (?3 IS NULL OR delete_after_ms = ?3))) ORDER BY prekey_id",
    )?;
    let ids: Vec<u32> = st.query_map(params![invite_id, now_ms.min(i64::MAX as u64) as i64, only.map(|t| t.min(i64::MAX as u64) as i64)], |r| r.get(0))?.collect::<core::result::Result<_, _>>()?;
    drop(st);
    for pid in ids {
        make_from_state_in(tx, sealer, own, sync_kind::INVITE_PREKEY, &[&tag[..], &pid.to_be_bytes()[..]].concat(), now_ms)?;
    }
    Ok(())
}

/// Makes an op here (§4.2, §4.4): a new id from the clock, applied by the rules as any op, and a
/// `sync_pending` row for each own other device of the current manifest (a newer op for the same
/// key keeps the one row). Only the kinds of [`BODY_KINDS`]; a key the body carries is sealed into
/// its row with `rng`. [`body_now`] builds the bodies of step 6d's kinds from the state here. An
/// `AksUpdate` is made only for the own set that stands here, just made (a rotation, a revocation,
/// a mailbox update): it stands, as in `syncsm`, where a new set's pair is above every stored one.
pub fn make_op(store: &mut Store, hk: &SyncHashKey, own: &OwnDevices, body: SyncBody, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<(OpId, Applied)> {
    if let SyncBody::AksUpdate(s) = &body {
        let cur = current_aks(store, &own.account)?.ok_or(IdentityError::Corrupt("own address key set"))?;
        if !bool::from(subtle::ConstantTimeEq::ct_eq(&cur.encode()?[..], &s.set.encode()?[..])) {
            return Err(IdentityError::InvalidInput("sync op: not the own set that stands"));
        }
    }
    txn(store, |tx, sealer| make_op_in(tx, sealer, rng, Some(hk), own, body, now_ms))
}

/// [`make_op`] in the caller's transaction. The hash key is needed only for a kind a removal
/// guards (kinds 1 to 3, 8 to 10, 25): a `Block` or `Unblock` is made without it.
pub(crate) fn make_op_in(tx: &Transaction<'_>, sealer: &ColumnSealer, rng: &mut dyn CryptoRng, hk: Option<&SyncHashKey>, own: &OwnDevices, body: SyncBody, now_ms: u64) -> Result<(OpId, Applied)> {
    let kind = body.kind();
    if !BODY_KINDS.contains(&kind) {
        return Err(IdentityError::InvalidInput("sync op kind"));
    }
    let mut c = clock(tx)?;
    let op = SyncOp { id: c.next(own.device)?, body };
    let (id, key) = (op.id, key_of(&op, &own.account).ok_or(IdentityError::InvalidInput("sync op kind"))?);
    put_clock(tx, &c)?;
    let applied = apply_op_in(tx, sealer, rng, hk, own, &mut RepairMemory::default(), None, &op, now_ms)?;
    for d in own.others() {
        tx.execute("INSERT OR IGNORE INTO sync_pending (to_device, kind, key) VALUES (?1, ?2, ?3)", params![&d[..], kind, &key])?;
    }
    Ok((id, applied))
}

/// The highest counter that this device knows, as the counter of a `Came` (M5c layouts §4): at or above that of
/// every word heard by now, and below that of every one made by a device that has heard as much. No id is taken: one that nobody hears of
/// would put this clock ahead of the own other devices', and the next word made on one of those would seem to
/// have been known here. It's at least 1, as no op has 0.
pub(crate) fn heard_by_now(tx: &Transaction<'_>, device: Dev) -> Result<u64> {
    match clock(tx)?.counter() {
        0 => Ok(next_id_in(tx, device)?.counter),
        c => Ok(c),
    }
}

/// This device's own op under a counter from before ([`heard_by_now`]): applied here, and waiting for the own
/// other devices if it stands. It need not, unlike one that is made with the newest id ([`make_op_in`]).
pub(crate) fn put_op_in(tx: &Transaction<'_>, sealer: &ColumnSealer, rng: &mut dyn CryptoRng, own: &OwnDevices, op: &SyncOp, now_ms: u64) -> Result<bool> {
    let key = key_of(op, &own.account).ok_or(IdentityError::InvalidInput("sync op kind"))?;
    let stored = apply_op_in(tx, sealer, rng, None, own, &mut RepairMemory::default(), None, op, now_ms)?.stored;
    if stored {
        for d in own.others() {
            tx.execute("INSERT OR IGNORE INTO sync_pending (to_device, kind, key) VALUES (?1, ?2, ?3)", params![&d[..], op.body.kind(), &key])?;
        }
    }
    Ok(stored)
}

/// [`next_id`], inside a transaction.
pub(crate) fn next_id_in(tx: &Transaction<'_>, device: Dev) -> Result<OpId> {
    let mut c = clock(tx)?;
    let id = c.next(device)?;
    put_clock(tx, &c)?;
    Ok(id)
}

/// This device's `BackupPosted` op under an id taken before ([`next_id_in`]), since the blob holds
/// it (§6.1): applied here, and waiting for the own other devices.
pub(crate) fn put_backup_posted(tx: &Transaction<'_>, own: &OwnDevices, id: OpId, week: u32, posted_ms: u64, now_ms: u64) -> Result<()> {
    backup_posted(tx, &id, week, posted_ms, now_ms)?;
    for d in own.others() {
        tx.execute("INSERT OR IGNORE INTO sync_pending (to_device, kind, key) VALUES (?1, ?2, ?3)", params![&d[..], sync_kind::BACKUP_POSTED, &week.to_be_bytes()[..]])?;
    }
    Ok(())
}

/// The user blocks `blocked` here (M1a §8.5, M5a §4.2): `account::block`'s rows and the `Block`
/// op for the own other devices in one transaction (Stand-in's review of 6b, point 3), so no stop
/// leaves a block that they never learn of; on any error nothing is stored. With no hash key yet
/// (`hk` `None`: an account made before it was kept, whose key the next unlock makes), the op is
/// made all the same: its `sync_pending` rows wait until the repair has the key. A blocked
/// owner's mailbox duty ends in the same transaction and its bucket is deleted after (§5.6).
pub fn block_with_op(store: &mut Store, hk: Option<&SyncHashKey>, account: &Account, blocked: &[u8; ACCOUNT_ID_LEN], source: u8, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<()> {
    block_as_with_op(store, hk, account, blocked, source, &HowBlocked::default(), now_ms, rng)
}

/// [`block_with_op`], and what the user says beyond it: who it is, that they came back, and the
/// devices that will be told (M5c §2.1, §3.5).
#[allow(clippy::too_many_arguments)]
pub fn block_as_with_op(
    store: &mut Store,
    hk: Option<&SyncHashKey>,
    account: &Account,
    blocked: &[u8; ACCOUNT_ID_LEN],
    source: u8,
    how: &HowBlocked,
    now_ms: u64,
    rng: &mut dyn CryptoRng,
) -> Result<()> {
    txn(store, |tx, sealer| {
        let body = blockstore::block_body(tx, sealer, rng, blocked, source, how, now_ms)?;
        let ways = blockstore::ways_at_block(tx, blocked)?;
        crate::account::block_rows(tx, blocked, source, now_ms)?;
        let own = OwnDevices::load_conn(tx, account)?;
        make_op_in(tx, sealer, rng, hk, &own, body, now_ms)?;
        blockstore::say_blocked_ways(tx, sealer, rng, &own, blocked, &ways, now_ms)?;
        Ok(())
    })?;
    mailbox_store::drop_owner_bucket(store, blocked);
    store.note_key_deletion();
    Ok(())
}

/// The user unblocks `blocked` here (M5a §4.3): the blocklist row goes and one `Unblock` is made
/// for each `Block` that stands here (orch's ruling, rule 2), all in one transaction, as
/// [`block_with_op`]. With no `Block` standing (a block made before sync ops were made) no op goes.
/// Returns the ops' effects: one `Unblocked` when a `Block` stood, none otherwise.
pub fn unblock_with_op(store: &mut Store, hk: Option<&SyncHashKey>, account: &Account, blocked: &[u8; ACCOUNT_ID_LEN], now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Effect>> {
    txn(store, |tx, sealer| {
        // the ops first, while the row stands: an `Unblock` that leaves another `Block` standing
        // then only updates the row, and the last one deletes it (no stray `Blocked` on the way)
        let bodies = unblock_bodies(tx, blocked)?;
        let mut effects = Vec::new();
        if !bodies.is_empty() {
            let own = OwnDevices::load_conn(tx, account)?;
            for body in bodies {
                effects.extend(make_op_in(tx, sealer, rng, hk, &own, body, now_ms)?.1.effect);
            }
        }
        // a block made before sync ops were made has no `Block` row: its blocklist row goes here
        crate::account::unblock_rows(tx, blocked)?;
        Ok(effects)
    })
}

/// A new op id from the sync clock, for an op that is sent to the own other devices and not stored
/// (`ContactPresence`, §5.2).
pub fn next_id(store: &mut Store, own: &OwnDevices) -> Result<OpId> {
    txn(store, |tx, _| {
        let mut c = clock(tx)?;
        let id = c.next(own.device)?;
        put_clock(tx, &c)?;
        Ok(id)
    })
}

/// The bodies of the `Unblock`s a user's unblock of `account` makes here (§4.3): one naming each
/// `Block` that stands, oldest first; none when none stands (a block made before sync ops were
/// made names no op).
pub fn unblock_bodies(conn: &Connection, account: &[u8; ACCOUNT_ID_LEN]) -> Result<Vec<SyncBody>> {
    Ok(block_state(conn, account)?.live().map(|undoes| SyncBody::Unblock { undoes: *undoes, account_id: *account }).collect())
}

// ---------------------------------------------------------------------------------- rebuilding

/// The op stored at `(kind, key)`, rebuilt from the state at its key now with the id stored in
/// `sync_lww` (§4.4, re-sending). `None` when there is no row, the kind's body is not built yet,
/// or the state behind it is gone (a contact a block removed). An `Unblock` names the id stored
/// with its row, never the `Block` stored now. A `MailboxChoice` is the slot's `mailbox_own` row,
/// or a released slot's body (§4.4) when the slot has none; a `MailboxDuty` is the owner's
/// `mailbox_duty` row (their keys opened with the store's sealer).
pub fn rebuild(store: &Store, kind: u8, key: &[u8]) -> Result<Option<SyncOp>> {
    let conn = store.conn();
    if whole_op_kind(kind) {
        return blockstore::whole_op(conn, store.sealer(), kind, key);
    }
    type Row = (i64, Vec<u8>, Option<Vec<u8>>);
    let row: Option<Row> = conn.query_row("SELECT counter, device_id, undoes FROM sync_lww WHERE kind = ?1 AND key = ?2", params![kind, key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
    let Some((c, d, undoes)) = row else { return Ok(None) };
    let id = id_of(c, &d)?;
    let acc = || -> Result<[u8; ACCOUNT_ID_LEN]> { arr(key, "sync key") };
    let body = match kind {
        sync_kind::CONTACT_REMOVED => SyncBody::ContactRemoved { account_id: acc()? },
        sync_kind::INVITE_REVOKED => SyncBody::InviteRevoked { invite_tag: arr(key, "sync key")? },
        sync_kind::REQUEST_DONE => SyncBody::RequestDone { request_id: arr(key, "sync key")? },
        sync_kind::ANSWERED => SyncBody::Answered { account_id: acc()? },
        sync_kind::UNBLOCK => {
            let (account_id, _) = split_block_key(key).ok_or(IdentityError::Corrupt("sync_lww block key"))?;
            let n = undoes.ok_or(IdentityError::Corrupt("sync_lww.undoes"))?;
            SyncBody::Unblock { undoes: undoes_of(&n)?, account_id }
        }
        sync_kind::MAILBOX_EXCLUDE => {
            let excluded = conn.query_row("SELECT 1 FROM mailbox_exclude WHERE account_id = ?1", [key], |_| Ok(())).optional()?.is_some();
            SyncBody::MailboxExclude { account_id: acc()?, excluded }
        }
        sync_kind::DEVICE_LABEL => {
            let device_id: Dev = arr(key, "sync key")?;
            let own: Option<Vec<u8>> = conn.query_row("SELECT device_id FROM device_self WHERE id = 1", [], |r| r.get(0)).optional()?;
            let label: Option<String> = if own.as_deref() == Some(key) {
                conn.query_row("SELECT label FROM device_self WHERE id = 1", [], |r| r.get(0))?
            } else {
                conn.query_row("SELECT label FROM own_device WHERE device_id = ?1", [key], |r| r.get(0)).optional()?.flatten()
            };
            SyncBody::DeviceLabel { device_id, label: UserText(label.unwrap_or_default().into_bytes()) }
        }
        sync_kind::CONTACT_ADDED
        | sync_kind::CONTACT_PREKEY
        | sync_kind::CONTACT_UPDATE
        | sync_kind::INVITE_CREATED
        | sync_kind::INVITE_CHANGED
        | sync_kind::INVITE_PREKEY
        | sync_kind::SETTING
        | sync_kind::CONVERSATION_SETTING => {
            let Some(b) = body_at(conn, store.sealer(), kind, key)? else { return Ok(None) };
            b
        }
        sync_kind::AKS_UPDATE | sync_kind::MAILBOX_CHOICE | sync_kind::MAILBOX_DUTY => {
            let Some(b) = body_now(store, kind, key)? else { return Ok(None) };
            b
        }
        sync_kind::BACKUP_POSTED => {
            // `None` on a device linked since: the link copies the row, not the post behind it
            let r: Option<i64> = conn.query_row("SELECT posted_ms FROM backup_post WHERE device_id = ?1 AND counter = ?2", params![&d[..], c], |r| r.get(0)).optional()?;
            let Some(ms) = r else { return Ok(None) };
            SyncBody::BackupPosted { week: u32::from_be_bytes(arr(key, "sync key")?), posted_ms: ms.max(0) as u64 }
        }
        _ => return Ok(None),
    };
    Ok(Some(SyncOp { id, body }))
}

/// The body of an op of step 6d's kinds, built from the state at `key` now (§4.2, §4.4): for
/// [`make_op`] when that state changes here, and for re-sending. `None` when the state is gone.
/// - `AksUpdate` (key: the own `account_id`): the own set that stands, with its `beacon_seed`.
/// - `MailboxChoice` (key: the slot): the `mailbox_own` row (`listen_until_epoch` 0), `None` while
///   its key is one that a newer own set dropped; a slot with no row is the released row: state 3, the account, the key, `asked_ms` and
///   `listen_until_epoch` all zeros (§4.4, "A released mailbox").
/// - `MailboxDuty` (key: the owner): the `mailbox_duty` row.
pub fn body_now(store: &Store, kind: u8, key: &[u8]) -> Result<Option<SyncBody>> {
    let (conn, sealer) = (store.conn(), store.sealer());
    Ok(match kind {
        sync_kind::AKS_UPDATE => {
            let acc: [u8; ACCOUNT_ID_LEN] = arr(key, "sync key")?;
            let Some(v) = account::current_aks_version(store, &acc)? else { return Ok(None) };
            account::load_own_aks(store, &acc, v)?.map(SyncBody::AksUpdate)
        }
        sync_kind::MAILBOX_CHOICE => {
            let [slot] = *key else { return Err(IdentityError::Corrupt("sync key")) };
            // a key that a newer own set dropped leaves no more (§4.3): the slot's next key has a
            // newer op
            if account::mailbox_dropped(conn, slot)? {
                return Ok(None);
            }
            Some(SyncBody::MailboxChoice(mailbox_store::choice_row(conn, sealer, slot)?))
        }
        sync_kind::MAILBOX_DUTY => mailbox_store::duty_row(conn, sealer, &arr(key, "sync key")?)?.map(SyncBody::MailboxDuty),
        _ => None,
    })
}

/// The body of an op of the opkinds built from the state at `key` now, on a connection (inside a
/// transaction too): for [`make_in`] when that state changes here, and for re-sending. `None`
/// when the state is not there.
/// - `ContactAdded` (key: `account_id`): a final contact with its manifest and its one or two
///   newest usable sets, newest first (as the link transfer: of two with one `aks_version`, the
///   higher pair alone). A provisional contact, or one with no manifest or no usable set, has none.
/// - `ContactUpdate` (key: `account_id`): the contact's nickname and verified flag.
/// - `ContactPrekey` (key: `account_id ‖ device_id`): that device's stored record.
pub(crate) fn body_at(conn: &Connection, sealer: &ColumnSealer, kind: u8, key: &[u8]) -> Result<Option<SyncBody>> {
    Ok(match kind {
        sync_kind::CONTACT_ADDED => {
            let acc: [u8; ACCOUNT_ID_LEN] = arr(key, "sync key")?;
            type Cols = (String, Option<String>, i64, i64, Option<i64>, i64, Option<Vec<u8>>, bool);
            let row: Option<Cols> = conn
                .query_row(
                    "SELECT display_name, nickname, verified, provisional, origin_invite, added_ms, reintro_secret_sealed, unanswered FROM contact WHERE account_id = ?1",
                    [&acc[..]],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
                )
                .optional()?;
            let Some((name, nick, verified, provisional, origin, added, reintro, unanswered)) = row else { return Ok(None) };
            let m: Option<Vec<u8>> = conn.query_row("SELECT bytes FROM manifest WHERE account_id = ?1", [&acc[..]], |r| r.get(0)).optional()?;
            let (Some(m), 0) = (m, provisional) else { return Ok(None) };
            let mut aks = account::usable_aks_conn(conn, sealer, &acc, 2)?;
            if let [hi, lo] = aks.as_slice()
                && hi.aks_version == lo.aks_version
            {
                aks.truncate(1);
            }
            if aks.is_empty() {
                return Ok(None);
            }
            let origin_invite_tag = match origin {
                Some(i) => conn.query_row("SELECT invite_tag FROM invite WHERE invite_id = ?1", [i], |r| r.get::<_, Vec<u8>>(0)).optional()?.map(|t| arr(&t, "invite_tag")).transpose()?,
                None => None,
            };
            let reintro_secret = match reintro {
                Some(s) => Some(SecretKey32::from_bytes(*sealer.open_array::<32>("contact", "reintro_secret_sealed", &acc, &s)?.expose_secret())),
                None => None,
            };
            let row = hp_wire::devrecord::ContactRow {
                account_id: acc,
                display_name: UserText(name.into_bytes()),
                nickname: UserText(nick.unwrap_or_default().into_bytes()),
                verified: verified != 0,
                provisional: None,
                origin_invite_tag,
                added_ms: added.max(0) as u64,
                reintro_secret,
                unanswered,
            };
            Some(SyncBody::ContactAdded(hp_wire::sync::ContactAdded { row, manifest: Manifest::decode(&m)?, aks }))
        }
        sync_kind::CONTACT_UPDATE => {
            let r: Option<(Option<String>, i64)> = conn.query_row("SELECT nickname, verified FROM contact WHERE account_id = ?1", [key], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
            let Some((nick, verified)) = r else { return Ok(None) };
            Some(SyncBody::ContactUpdate { account_id: arr(key, "sync key")?, nickname: UserText(nick.unwrap_or_default().into_bytes()), verified: verified != 0 })
        }
        sync_kind::CONTACT_PREKEY => {
            let (acc, dev) = key.split_at_checked(ACCOUNT_ID_LEN).ok_or(IdentityError::Corrupt("sync key"))?;
            let rec: Option<Vec<u8>> = conn.query_row("SELECT record FROM prekey WHERE account_id = ?1 AND device_id = ?2", params![acc, dev], |r| r.get(0)).optional()?;
            match rec {
                Some(r) => Some(SyncBody::ContactPrekey { account_id: arr(acc, "sync key")?, record: hp_wire::PrekeyRecord::decode(&r)? }),
                None => None,
            }
        }
        sync_kind::INVITE_CREATED | sync_kind::INVITE_CHANGED => {
            type Cols = (i64, u8, Vec<u8>, Option<Vec<u8>>, Option<String>, i64, i64, u8, u8, Option<Vec<u8>>, Option<Vec<u8>>);
            let row: Option<Cols> = conn
                .query_row(
                    "SELECT invite_id, kind, seed_sealed, access_key_sealed, label, created_ms, expiry_min, state, min_work, creator_device_id, key_secret_sealed FROM invite WHERE invite_tag = ?1",
                    [key],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?)),
                )
                .optional()?;
            // a link that expired or was revoked has no seed left: nothing to send
            let Some((id, k, seed, access, label, created, expiry, state, min_work, creator, secret)) = row.filter(|r| !r.2.is_empty() && matches!(r.7, 1 | 2)) else { return Ok(None) };
            let rk = (id as u64).to_be_bytes();
            let seed = sealer.open_array::<32>("invite", "seed_sealed", &rk, &seed)?;
            let access_key = match access {
                Some(a) => Some(SecretKey32::from_bytes(*sealer.open_array::<32>("invite", "access_key_sealed", &rk, &a)?.expose_secret())),
                None => None,
            };
            let key_secret = match secret {
                Some(s) => Some(SecretKey32::from_bytes(*sealer.open_array::<32>("invite", "key_secret_sealed", &rk, &s)?.expose_secret())),
                None => None,
            };
            let creator_device_id = match creator {
                Some(c) => arr(&c, "creator_device_id")?,
                None => {
                    let d: Vec<u8> = conn.query_row("SELECT device_id FROM device_self WHERE id = 1", [], |r| r.get(0))?;
                    arr(&d, "device_id")?
                }
            };
            let r = InviteRow {
                invite_tag: arr(key, "sync key")?,
                kind: k,
                seed: SecretKey32::from_bytes(*seed.expose_secret()),
                access_key,
                key_secret,
                label: UserText(label.unwrap_or_default().into_bytes()),
                created_ms: created.max(0) as u64,
                expiry_min: u32::try_from(expiry).map_err(|_| IdentityError::Corrupt("invite expiry"))?,
                state,
                min_work,
                creator_device_id,
            };
            Some(if kind == sync_kind::INVITE_CREATED { SyncBody::InviteCreated(r) } else { SyncBody::InviteChanged(r) })
        }
        sync_kind::SETTING => settings_here(conn)?.into_iter().find(|s| setting_id(s).is_some_and(|id| key == [id])).map(SyncBody::Setting),
        sync_kind::CONVERSATION_SETTING => {
            let row: Option<(Option<Vec<u8>>, Option<i64>)> =
                conn.query_row("SELECT peer_account_id, disappearing_s FROM conversation WHERE conv_id = ?1 AND kind = 1", [key], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
            match row {
                Some((Some(peer), d)) => Some(SyncBody::ConversationSetting {
                    conv_id: arr(key, "sync key")?,
                    peer: arr(&peer, "peer_account_id")?,
                    disappearing_s: u32::try_from(d.unwrap_or(0)).map_err(|_| IdentityError::Corrupt("disappearing_s"))?,
                }),
                _ => None,
            }
        }
        sync_kind::INVITE_PREKEY => {
            let (tag, pid) = key.split_at_checked(TAG_LEN).ok_or(IdentityError::Corrupt("sync key"))?;
            let pid = u32::from_be_bytes(arr(pid, "sync key")?);
            type Cols = (i64, i64, Vec<u8>, Option<i64>, Option<i64>);
            // a single-use link's prekey seed never leaves its maker (§4.2)
            let row: Option<Cols> = conn
                .query_row(
                    "SELECT i.invite_id, p.created_s, p.seed_sealed, p.superseded_ms, p.delete_after_ms FROM invite i JOIN invite_prekey p ON p.invite_id = i.invite_id \
                     WHERE i.invite_tag = ?1 AND i.kind = 2 AND p.prekey_id = ?2",
                    params![tag, pid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;
            let Some((id, created_s, sealed, sup, del)) = row else { return Ok(None) };
            let mut rk = (id as u64).to_be_bytes().to_vec();
            rk.extend_from_slice(&pid.to_be_bytes());
            let seed = sealer.open_array::<32>("invite_prekey", "seed_sealed", &rk, &sealed)?;
            Some(SyncBody::InvitePrekey {
                invite_tag: arr(tag, "sync key")?,
                prekey_id: pid,
                created_s: created_s.max(0) as u64,
                seed: SecretKey32::from_bytes(*seed.expose_secret()),
                superseded_ms: sup.map(|t| t.max(0) as u64),
                delete_after_ms: del.map(|t| t.max(0) as u64),
            })
        }
        _ => None,
    })
}

// ------------------------------------------------------------------------- waiting ops

/// One `sync_pending` row for a peer, with the id stored at its key now and its op rebuilt
/// (`None`: the row goes without a send: its key has no `sync_lww` row any more (Q-S12), or its
/// op cannot be rebuilt now, and the repair brings it once it can).
#[derive(Debug)]
pub struct Waiting {
    pub kind: u8,
    pub key: Vec<u8>,
    pub id: Option<OpId>,
    pub op: Option<SyncOp>,
}

/// The waiting ops for `peer`, in ascending kind order, then by key (§4.4).
pub fn waiting(store: &Store, peer: &Dev) -> Result<Vec<Waiting>> {
    let conn = store.conn();
    let mut st = conn.prepare("SELECT kind, key FROM sync_pending WHERE to_device = ?1 ORDER BY kind, key")?;
    let rows: Vec<(u8, Vec<u8>)> = st.query_map([&peer[..]], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<core::result::Result<_, _>>()?;
    rows.into_iter().map(|(kind, key)| Ok(Waiting { id: lww_id(conn, kind, &key)?, op: rebuild(store, kind, &key)?, kind, key })).collect()
}

/// How many `sync_pending` rows wait for `peer`.
pub fn pending_count(conn: &Connection, peer: &Dev) -> Result<usize> {
    let n: i64 = conn.query_row("SELECT count(*) FROM sync_pending WHERE to_device = ?1", [&peer[..]], |r| r.get(0))?;
    Ok(n.max(0) as usize)
}

/// The commit that writes a waiting op's `outbox` rows deletes its row (§4.4), unless the id
/// stored at its key changed since it was read (`seen`, [`Waiting::id`]): a newer op for the key
/// was made meanwhile, and its row must still leave.
pub fn clear_waiting(tx: &Transaction<'_>, peer: &Dev, kind: u8, key: &[u8], seen: Option<OpId>) -> core::result::Result<(), hp_store::sql::Error> {
    let now = tx.query_row("SELECT counter, device_id FROM sync_lww WHERE kind = ?1 AND key = ?2", params![kind, key], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))).optional()?;
    let same = match (now, seen) {
        (None, None) => true,
        (Some((c, d)), Some(s)) => c == s.counter as i64 && d == s.device_id,
        _ => false,
    };
    if same {
        tx.execute("DELETE FROM sync_pending WHERE to_device = ?1 AND kind = ?2 AND key = ?3", params![&peer[..], kind, key])?;
    }
    Ok(())
}

// ---------------------------------------------------------------------- entries and digests

/// Each entry's bytes, with the key of its `sync_lww` row (`None` for a `sync_gone` row).
pub type EntrySources = BTreeMap<Vec<u8>, Option<Vec<u8>>>;

/// One kind's entries in order (§4.4), each with its key.
pub fn entries(store: &Store, hk: &SyncHashKey, own: &[u8; ACCOUNT_ID_LEN], kind: u8) -> Result<(Vec<ListEntry>, EntrySources)> {
    let conn = store.conn();
    let mut src = EntrySources::new();
    let mut list = Vec::new();
    if kind == sync_kind::AKS_UPDATE {
        // the set that stands, with the maker of its op (Q-S15)
        if let Some(maker) = lww_id(conn, kind, own)? {
            let set = current_aks(store, own)?.ok_or(IdentityError::Corrupt("own address key set"))?;
            let e = aks_entry(hk, own, set.manifest_version, set.aks_version, maker.device_id)?;
            src.insert(e.to_bytes(), Some(own.to_vec()));
            list.push(e);
        }
    } else {
        let mut st = conn.prepare("SELECT key, counter, device_id FROM sync_lww WHERE kind = ?1")?;
        let rows: Vec<(Vec<u8>, i64, Vec<u8>)> = st.query_map([kind], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<core::result::Result<_, _>>()?;
        for (key, c, d) in rows {
            let e = lww_entry(hk, kind, &key, id_of(c, &d)?)?;
            src.insert(e.to_bytes(), Some(key));
            list.push(e);
        }
        let mut st = conn.prepare("SELECT key_hash, counter, device_id FROM sync_gone WHERE kind = ?1")?;
        let rows: Vec<(Vec<u8>, i64, Vec<u8>)> = st.query_map([kind], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<core::result::Result<_, _>>()?;
        for (kh, c, d) in rows {
            let kh: [u8; SYNC_KEY_HASH_LEN] = arr(&kh, "sync_gone.key_hash")?;
            let e = gone_entry(kind, kh, id_of(c, &d)?)?;
            src.entry(e.to_bytes()).or_insert(None);
            list.push(e);
        }
    }
    Ok((kind_entries(kind, list)?, src))
}

/// The `SyncDigest` of every digest kind.
pub fn digest(store: &Store, hk: &SyncHashKey, own: &[u8; ACCOUNT_ID_LEN]) -> Result<SyncDigest> {
    build_digest(|k| Ok(entries(store, hk, own, k)?.0))
}

/// The `SyncDigest` op to send now: `None` while the clock is 0 (§4.4, the header).
pub fn digest_op(store: &Store, hk: &SyncHashKey, own: &OwnDevices) -> Result<Option<SyncOp>> {
    let Some(id) = repair_op_id(&clock(store.conn())?, own.device) else { return Ok(None) };
    Ok(Some(SyncOp { id, body: SyncBody::SyncDigest(digest(store, hk, &own.account)?) }))
}

/// Rows older than `SYNC_TOMBSTONE` shrink to `sync_gone` (§4.4): `now_ms ≥ tombstone_until_ms`,
/// on this device's own clock (Q-S14). Removals (kinds 4 and 11) always; an `Unblock` (kind 6)
/// only once no `sync_mark` row is left for it (Q-S19), and then with the `Block` it names, if
/// that came (a lone `Unblock` shrinks alone, Q-S20). Returns how many rows shrank.
pub fn shrink(store: &mut Store, hk: &SyncHashKey, now_ms: u64) -> Result<usize> {
    txn(store, |tx, _| {
        let mut st = tx.prepare(
            "SELECT kind, key, counter, device_id FROM sync_lww WHERE tombstone_until_ms IS NOT NULL AND tombstone_until_ms <= ?1 AND kind IN (4, 6, 11) \
             AND NOT (kind = 6 AND EXISTS (SELECT 1 FROM sync_mark m WHERE m.key = sync_lww.key))",
        )?;
        let mut rows: Vec<(u8, Vec<u8>, i64, Vec<u8>)> = st.query_map([now_ms.min(i64::MAX as u64) as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<core::result::Result<_, _>>()?;
        drop(st);
        let blocks: Vec<(u8, Vec<u8>, i64, Vec<u8>)> = rows
            .iter()
            .filter(|(k, ..)| *k == sync_kind::UNBLOCK)
            .map(|(_, key, ..)| {
                let b: Option<(i64, Vec<u8>)> =
                    tx.query_row("SELECT counter, device_id FROM sync_lww WHERE kind = 5 AND key = ?1", [key], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
                Ok(b.map(|(c, d)| (sync_kind::BLOCK, key.clone(), c, d)))
            })
            .filter_map(Result::transpose)
            .collect::<Result<_>>()?;
        rows.extend(blocks);
        for (k, key, c, d) in &rows {
            let kh = hk.key_hash(*k, key);
            tx.execute("INSERT OR IGNORE INTO sync_gone (kind, key_hash, counter, device_id) VALUES (?1, ?2, ?3, ?4)", params![k, &kh[..], c, d])?;
            tx.execute("DELETE FROM sync_lww WHERE kind = ?1 AND key = ?2", params![k, key])?;
        }
        // a `RequestDone` past its time just goes (kind 12 is not in the digest)
        let done = tx.execute("DELETE FROM sync_lww WHERE kind = ?1 AND tombstone_until_ms IS NOT NULL AND tombstone_until_ms <= ?2", params![sync_kind::REQUEST_DONE, now_ms.min(i64::MAX as u64) as i64])?;
        // who is neither a contact nor blocked any more, now that this is forgotten, has no `Came` and
        // no `Mark` but by the key that still opens the door
        blockstore::tidy_in(tx)?;
        Ok(rows.len() + done)
    })
}

/// Own device `device` was linked by another own device (§2.5): it is marked for every `Unblock`
/// row here, which it must show it holds before the row may shrink (Q-S19). In the transaction
/// that adds it to the own manifest. On the new device itself, for each other own device but the
/// one that linked it ([`crate::transfer`]).
pub fn mark_linked(tx: &Transaction<'_>, device: &Dev) -> Result<()> {
    tx.execute("INSERT OR IGNORE INTO sync_mark (to_device, key) SELECT ?1, key FROM sync_lww WHERE kind = 6", [&device[..]])?;
    Ok(())
}

/// Own device `device` (N) was linked by this one (E), at the commit point (§2.5, §4.3; orch,
/// 2026-12-17): N holds exactly the `Unblock` rows of `sent`, the state stream E sent it, so it is
/// marked only on a row whose key and id are not among them (one stored or replaced here since
/// the export).
pub fn mark_linked_here(tx: &Transaction<'_>, device: &Dev, sent: &[StateItem]) -> Result<()> {
    let held: BTreeSet<(&[u8], i64, &[u8])> = sent
        .iter()
        .filter_map(|i| match i {
            StateItem::SyncLww(l) if l.kind == sync_kind::UNBLOCK => Some((&l.key[..], l.counter as i64, &l.device_id[..])),
            _ => None,
        })
        .collect();
    let mut st = tx.prepare("SELECT key, counter, device_id FROM sync_lww WHERE kind = 6")?;
    let rows: Vec<(Vec<u8>, i64, Vec<u8>)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<core::result::Result<_, _>>()?;
    for (key, c, d) in rows {
        if !held.contains(&(&key[..], c, &d[..])) {
            tx.execute("INSERT OR IGNORE INTO sync_mark (to_device, key) VALUES (?1, ?2)", params![&device[..], &key])?;
        }
    }
    Ok(())
}

// -------------------------------------------------------------------------------- the rounds

/// What the node knows of the peer's link when a list would go (§4.4): the route
/// [`crate::syncrepair::list_route`] gives, `None` for no route now.
pub type Route = Option<ListRoute>;

fn header(store: &Store, own: &OwnDevices, body: SyncBody) -> Result<Option<SyncOp>> {
    Ok(repair_op_id(&clock(store.conn())?, own.device).map(|id| SyncOp { id, body }))
}

/// The `AksUpdate` to send to an own device that is behind (`aks_lag`): the own set that stands,
/// with the id of its op, and the version of the manifest it names. `None` while a newer set waits
/// here for its manifest: a revocation made it, and the devices listed here may still count the
/// revoked one, which must never get the new keys.
pub fn aks_op(store: &Store, account: &Account) -> Result<Option<(SyncOp, u64)>> {
    let own = account.account_id;
    if aks_waits(store.conn(), &own)? {
        return Ok(None);
    }
    let Some(op) = rebuild(store, sync_kind::AKS_UPDATE, &own)? else { return Ok(None) };
    let mv = match &op.body {
        SyncBody::AksUpdate(s) => s.set.manifest_version,
        _ => return Err(IdentityError::Corrupt("sync op: not an own set")),
    };
    Ok(Some((op, mv)))
}

/// Q-S11: a side that sees kind 7 differ re-sends its own set once in that round: the stored
/// `AksUpdate`, with its id and the set that stands (Q-S15).
/// `pair`: the two digests, when a digest showed it ([`RepairMemory::aks_differs`]).
fn resend_aks(store: &Store, own: &OwnDevices, mem: &mut RepairMemory, peer: Dev, pair: Option<([u8; 16], [u8; 16])>) -> Result<Vec<SyncOp>> {
    if lww_id(store.conn(), sync_kind::AKS_UPDATE, &own.account)?.is_none() {
        return Ok(Vec::new());
    }
    let go = match pair {
        Some((a, b)) => mem.aks_differs(peer, a, b),
        None => mem.aks_once(peer),
    };
    if !go {
        return Ok(Vec::new());
    }
    Ok(rebuild(store, sync_kind::AKS_UPDATE, &own.account)?.into_iter().collect())
}

#[allow(clippy::too_many_arguments)]
fn send_list(store: &Store, hk: &SyncHashKey, own: &OwnDevices, mem: &mut RepairMemory, peer: Dev, kind: u8, pair: ([u8; 16], [u8; 16]), route: Route, now_ms: u64) -> Result<Vec<SyncOp>> {
    if route.is_none() || mem.take_list(peer, kind, pair.0, pair.1, now_ms) != ListGate::Send {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for l in build_lists(kind, entries(store, hk, &own.account, kind)?.0)? {
        out.extend(header(store, own, SyncBody::SyncList(l))?);
    }
    Ok(out)
}

/// The answer to a whole list of `kind` from `peer` (§4.4, comparing): the own ops it lacks or
/// holds older, rebuilt with their ids, cut at `SYNC_RESEND_MAX` (a digest is then due at the end
/// of the hour), then the own list if the peer holds newer.
#[allow(clippy::too_many_arguments)]
fn compare_list(store: &Store, hk: &SyncHashKey, own: &OwnDevices, mem: &mut RepairMemory, peer: Dev, kind: u8, theirs: &[ListEntry], route: Route, now_ms: u64) -> Result<Vec<SyncOp>> {
    let (mine, src) = entries(store, hk, &own.account, kind)?;
    let c = compare(kind, &mine, theirs, &own.current);
    let mut out = Vec::new();
    for e in &c.resend {
        match src.get(&e.to_bytes()) {
            Some(Some(_)) if kind == sync_kind::AKS_UPDATE => out.extend(resend_aks(store, own, mem, peer, None)?),
            Some(Some(key)) => out.extend(rebuild(store, kind, key)?),
            // a sync_gone entry keeps no key: skipped (the send-back covers it)
            _ => {}
        }
    }
    if c.more {
        mem.cut(peer, now_ms);
    }
    if c.they_hold_newer {
        out.extend(send_list(store, hk, own, mem, peer, kind, (kind_digest(kind, &mine), kind_digest(kind, theirs)), route, now_ms)?);
    }
    Ok(out)
}

/// What a `SYNC` from an own device asks of this one.
#[derive(Debug, Default)]
pub struct Answer {
    /// Ops to send back to that device, in order.
    pub send: Vec<SyncOp>,
    pub effects: Vec<Effect>,
    /// What a mailbox op changed (kinds 15, 17), for the node.
    pub mailbox: MailboxNews,
    /// What a `ContactAdded` took from what this device had of that contact, for the node.
    pub contact: Option<ContactNews>,
    /// The outbox rows that a `Block` took (M5a §5.3), for the node.
    pub waiting: Dropped,
    /// It sent the own address key set that stands here now, or will once its manifest is here
    /// ([`aks_waits`]): then it wants to be shown that this device holds it, by a digest
    /// (`aks_lag`; orch, 7972913017).
    pub confirm: bool,
    /// It was behind the own set and is not any more: what waited for it can go.
    pub caught_up: bool,
}

/// A `SYNC` payload from own device `peer` (the session's device): an op of kinds 1 to 20, 23 to 29 or 31 is
/// applied ([`apply_op`]); a `SyncDigest` or `SyncList` header must name `peer`, which must be in
/// the current own manifest, and pass the counter checks, then the round goes on (§4.4). Anything
/// that does not parse or is refused is dropped without an answer. A `Block` also deletes the
/// blocked owner's mailbox bucket, if this device served it (§5.6).
#[allow(clippy::too_many_arguments)]
pub fn receive(store: &mut Store, hk: &SyncHashKey, own: &OwnDevices, mem: &mut RepairMemory, peer: Dev, payload: &[u8], route: Route, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Answer> {
    let mut ans = Answer::default();
    let Ok(op) = SyncOp::decode(payload) else { return Ok(ans) };
    if !matches!(op.body, SyncBody::SyncDigest(_) | SyncBody::SyncList(_)) {
        let a = txn(store, |tx, sealer| apply_op(tx, sealer, rng, hk, own, mem, Some(peer), &op, now_ms))?;
        ans.send.extend(a.send_back);
        ans.effects.extend(a.effect);
        ans.mailbox = a.mailbox;
        ans.confirm = a.aks != AksHeard::Nothing;
        ans.caught_up = matches!(a.aks, AksHeard::Same { caught_up: true });
        let sessions_gone = a.contact.as_ref().is_some_and(|c| !c.removed.is_empty());
        ans.contact = a.contact;
        ans.waiting = a.waiting;
        if let Some(Effect::Blocked(acc) | Effect::ContactRemoved(acc)) = a.effect {
            mailbox_store::drop_owner_bucket(store, &acc);
        }
        // a superseded or lost own set, a released mailbox key moved: sealed keys were deleted
        if sessions_gone || ans.caught_up || matches!(a.effect, Some(Effect::Blocked(_) | Effect::ContactRemoved(_) | Effect::AksChanged | Effect::MailboxesChanged)) {
            store.note_key_deletion();
        }
        return Ok(ans);
    }
    if !sender_ok(&op.id, &peer, &own.current) {
        return Ok(ans);
    }
    let moved = txn(store, |tx, _| {
        let mut c = clock(tx)?;
        if c.observe(op.id.counter).is_err() {
            return Ok(false);
        }
        put_clock(tx, &c)?;
        Ok(true)
    })?;
    if !moved {
        return Ok(ans);
    }
    match op.body {
        SyncBody::SyncDigest(theirs) => {
            mem.digest_received(peer);
            let mine = digest(store, hk, &own.account)?;
            // the peer holds the own set that stands here: no old key is needed for it any more
            if mine.get(sync_kind::AKS_UPDATE) == theirs.get(sync_kind::AKS_UPDATE)
                && lww_id(store.conn(), sync_kind::AKS_UPDATE, &own.account)?.is_some()
                && txn(store, |tx, _| aks_lag::confirmed(tx, &peer))?
            {
                ans.caught_up = true;
                store.note_key_deletion();
            }
            // Q-S19: the peer holds every Unblock row this device holds
            if mine.get(sync_kind::UNBLOCK).is_some() && mine.get(sync_kind::UNBLOCK) == theirs.get(sync_kind::UNBLOCK) {
                txn(store, |tx, _| Ok(tx.execute("DELETE FROM sync_mark WHERE to_device = ?1", [&peer[..]])?))?;
            }
            // M5a §3.4: this device is leaving, and hears for the first time since then what the peer
            // holds. Of each kind that differs it gets everything there is here, and of the one kind
            // no digest covers (kind 12): these ops wait, and go also with no link up, where no
            // list would
            let leaving = !own.current.contains(&own.device) && crate::leave::unheard(store.conn(), &peer)?;
            if leaving {
                let pairs = DIGEST_KINDS.iter().zip(mine.digests.iter()).zip(theirs.digests.iter());
                let mut differs: Vec<u8> = pairs.filter(|((k, a), b)| a != b && **k != sync_kind::AKS_UPDATE).map(|((k, _), _)| *k).collect();
                differs.push(sync_kind::REQUEST_DONE);
                txn(store, |tx, _| crate::leave::heard(tx, &peer, &differs))?;
            }
            for ((k, a), b) in DIGEST_KINDS.iter().zip(mine.digests.iter()).zip(theirs.digests.iter()) {
                if a != b && (!leaving || *k == sync_kind::AKS_UPDATE) {
                    if *k == sync_kind::AKS_UPDATE {
                        ans.send.extend(resend_aks(store, own, mem, peer, Some((*a, *b)))?);
                    }
                    ans.send.extend(send_list(store, hk, own, mem, peer, *k, (*a, *b), route, now_ms)?);
                }
            }
        }
        SyncBody::SyncList(l) => {
            if let Some(Ok((kind, theirs))) = mem.add_page(peer, l) {
                ans.send.extend(compare_list(store, hk, own, mem, peer, kind, &theirs, route, now_ms)?);
            }
        }
        _ => {}
    }
    Ok(ans)
}
