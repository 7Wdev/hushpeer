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
//! [`BODY_KINDS`] so far: `ContactUpdate`, `ContactRemoved`, `Block`, `Unblock`, `MailboxExclude`,
//! `DeviceLabel` and `BackupPosted`. An op of any other kind is dropped after the sender and clock checks and
//! leaves **no** `sync_lww` row, as an op whose contact is missing does (§4.4, "What an op
//! needs"), so once its body is built the repair brings it again; an entry of such a kind (from a
//! link transfer) is compared, but its op cannot be rebuilt and is skipped, as a `sync_gone` entry
//! is. No op bytes are stored.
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
use hp_wire::consts::{ACCOUNT_ID_LEN, DEVICE_ID_LEN, SYNC_KEY_HASH_LEN, SYNC_TOMBSTONE};
use hp_wire::devrecord::{StateItem, UserText};
use hp_wire::sync::{block_key, split_block_key, sync_kind, ListEntry, OpId, SyncBody, SyncDigest, SyncOp, DIGEST_KINDS};
use hp_wire::Manifest;
use rand_core::CryptoRng;

use crate::account::{arr, current_aks, txn, Account};
use crate::error::{IdentityError, Result};
use crate::names::{normalize_name, skeleton};
use crate::sync::{op_sender_ok, sender_ok, BlockState, SyncClock};
use crate::syncrepair::{
    aks_entry, build_digest, build_lists, compare, covered, gone_entry, guarded_by, kind_digest, kind_entries, lww_entry, needs, owner_key, removal_deletes,
    repair_op_id, ListGate, ListRoute, RepairMemory, SyncHashKey,
};

pub type Dev = [u8; DEVICE_ID_LEN];

/// The kinds whose bodies the node applies and rebuilds (step 6b so far). Any other kind is
/// dropped without a `sync_lww` row (module docs).
pub const BODY_KINDS: [u8; 7] = [
    sync_kind::CONTACT_UPDATE,
    sync_kind::CONTACT_REMOVED,
    sync_kind::BLOCK,
    sync_kind::UNBLOCK,
    sync_kind::MAILBOX_EXCLUDE,
    sync_kind::DEVICE_LABEL,
    sync_kind::BACKUP_POSTED,
];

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

    fn load_conn(conn: &Connection, account: &Account) -> Result<Self> {
        let bytes: Vec<u8> = conn
            .query_row("SELECT bytes FROM manifest WHERE account_id = ?1", [&account.account_id[..]], |r| r.get(0))
            .optional()?
            .ok_or(IdentityError::Corrupt("own manifest"))?;
        let m = Manifest::decode(&bytes)?;
        Ok(Self { account: account.account_id, device: account.device.device_id, current: m.devices.iter().map(|d| d.device_id).collect(), revoked: m.revoked })
    }

    /// The own other devices of the current manifest, ascending.
    pub fn others(&self) -> Vec<Dev> {
        let mut v: Vec<Dev> = self.current.iter().copied().filter(|d| *d != self.device).collect();
        v.sort_unstable();
        v
    }
}

// ----------------------------------------------------------------------------------- tables

fn id_of(counter: i64, dev: &[u8]) -> Result<OpId> {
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

fn lww_id(conn: &Connection, kind: u8, key: &[u8]) -> Result<Option<OpId>> {
    let r: Option<(i64, Vec<u8>)> = conn.query_row("SELECT counter, device_id FROM sync_lww WHERE kind = ?1 AND key = ?2", params![kind, key], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    r.map(|(c, d)| id_of(c, &d)).transpose()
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
/// `Block`'s is the `block_key` of its own id, an `Unblock`'s that of the `Block` it names.
pub fn key_of(id: &OpId, body: &SyncBody) -> Option<Vec<u8>> {
    match body {
        SyncBody::ContactUpdate { account_id, .. } | SyncBody::ContactRemoved { account_id } => Some(account_id.to_vec()),
        SyncBody::Block { account_id, .. } => Some(block_key(account_id, id).to_vec()),
        SyncBody::Unblock { account_id, undoes } => Some(block_key(account_id, undoes).to_vec()),
        SyncBody::MailboxExclude { account_id, .. } => Some(account_id.to_vec()),
        SyncBody::DeviceLabel { device_id, .. } => Some(device_id.to_vec()),
        SyncBody::BackupPosted { week, .. } => Some(week.to_be_bytes().to_vec()),
        _ => None,
    }
}

/// Whether an op names the own account where it must name another one (a contact, a block):
/// such an op is dropped.
fn names_own(body: &SyncBody, own: &[u8; ACCOUNT_ID_LEN]) -> bool {
    matches!(body,
        SyncBody::ContactUpdate { account_id, .. } | SyncBody::ContactRemoved { account_id } | SyncBody::Block { account_id, .. }
            | SyncBody::Unblock { account_id, .. } | SyncBody::MailboxExclude { account_id, .. } if account_id == own)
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
    /// The contact's nickname or verified flag changed.
    ContactChanged([u8; ACCOUNT_ID_LEN]),
    /// A setting without a node-side effect (an exclusion, a device label, a backup post).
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
}

/// A guarding removal's id, and the `sync_gone` row's `(kind, id)` if that is it.
type Guard = (Option<OpId>, Option<(u8, OpId)>);

/// The newest removal guarding `(kind, key)`: its id, and the `sync_gone` row's id if that is it.
fn removal_id(conn: &Connection, hk: Option<&SyncHashKey>, kind: u8, key: &[u8]) -> Result<Guard> {
    let (Some(rk), Some(ok)) = (guarded_by(kind), owner_key(kind, key)) else { return Ok((None, None)) };
    // a guarded kind is checked against `sync_gone`, whose rows are keyed by the hash key
    let hk = hk.ok_or(IdentityError::InvalidInput("sync hash key"))?;
    let mut best = lww_id(conn, rk, ok)?;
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
/// with no `Block` row at all (blocked before sync ops were made) keeps its row.
fn refresh_block(tx: &Transaction<'_>, account: &[u8; ACCOUNT_ID_LEN]) -> Result<Option<Effect>> {
    let st = block_state(tx, account)?;
    let was = tx.query_row("SELECT 1 FROM blocklist WHERE account_id = ?1", [&account[..]], |_| Ok(())).optional()?.is_some();
    match st.newest_live() {
        Some(id) => {
            let (ms, source): (i64, u8) =
                tx.query_row("SELECT blocked_ms, source FROM sync_lww WHERE kind = 5 AND key = ?1", [&block_key(account, &id)[..]], |r| Ok((r.get(0)?, r.get(1)?)))?;
            tx.execute(
                "INSERT INTO blocklist (account_id, blocked_ms, source) VALUES (?1, ?2, ?3) ON CONFLICT (account_id) DO UPDATE SET blocked_ms = excluded.blocked_ms, source = excluded.source",
                params![&account[..], ms, source],
            )?;
            if was {
                return Ok(None);
            }
            // every session, and a join under way with all it has: nothing is taken from a blocked
            // account and nothing goes to it
            tx.execute("DELETE FROM session WHERE peer_account_id = ?1", [&account[..]])?;
            drop_contact_state(tx, account)?;
            crate::account::end_join(tx, account)?;
            Ok(Some(Effect::Blocked(*account)))
        }
        None if was && !st.blocks.is_empty() => {
            tx.execute("DELETE FROM blocklist WHERE account_id = ?1", [&account[..]])?;
            Ok(Some(Effect::Unblocked(*account)))
        }
        None => Ok(None),
    }
}

/// The rows `account::block` deletes but the sessions, which the caller does (its stored manifest
/// stays, as there).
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
    Ok(())
}

fn text(t: &UserText) -> Option<String> {
    String::from_utf8(t.0.clone()).ok()
}

/// The body's effect on the tables, once its `sync_lww` row is stored.
fn apply_body(tx: &Transaction<'_>, own: &OwnDevices, body: &SyncBody) -> Result<Option<Effect>> {
    Ok(match body {
        SyncBody::ContactUpdate { account_id, nickname, verified } => {
            let nick = (!nickname.0.is_empty()).then(|| normalize_name(&nickname.0));
            let n = tx.execute(
                "UPDATE contact SET nickname = ?1, nickname_skeleton = ?2, verified = ?3 WHERE account_id = ?4",
                params![nick, nick.as_deref().map(skeleton), i64::from(*verified), &account_id[..]],
            )?;
            (n > 0).then_some(Effect::ContactChanged(*account_id))
        }
        SyncBody::ContactRemoved { account_id } => {
            crate::account::drop_contact_sessions(tx, account_id)?;
            drop_contact_state(tx, account_id)?;
            Some(Effect::ContactRemoved(*account_id))
        }
        SyncBody::Block { account_id, .. } | SyncBody::Unblock { account_id, .. } => refresh_block(tx, account_id)?,
        SyncBody::MailboxExclude { account_id, excluded } => {
            if *excluded {
                tx.execute("INSERT OR IGNORE INTO mailbox_exclude (account_id) VALUES (?1)", [&account_id[..]])?;
            } else {
                tx.execute("DELETE FROM mailbox_exclude WHERE account_id = ?1", [&account_id[..]])?;
            }
            Some(Effect::Other)
        }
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
    let is_block = matches!(op.body, SyncBody::Block { .. });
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
pub fn apply_op(tx: &Transaction<'_>, hk: &SyncHashKey, own: &OwnDevices, mem: &mut RepairMemory, session: Option<Dev>, op: &SyncOp, now_ms: u64) -> Result<Applied> {
    apply_op_in(tx, Some(hk), own, mem, session, op, now_ms)
}

/// [`apply_op`], with the hash key needed only for a kind a removal guards.
fn apply_op_in(tx: &Transaction<'_>, hk: Option<&SyncHashKey>, own: &OwnDevices, mem: &mut RepairMemory, session: Option<Dev>, op: &SyncOp, now_ms: u64) -> Result<Applied> {
    let mut out = Applied::default();
    let kind = op.body.kind();
    if !(sync_kind::CONTACT_ADDED..=sync_kind::CONTACT_PRESENCE).contains(&kind) {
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
    let Some(key) = key_of(&op.id, &op.body) else { return Ok(out) };
    if names_own(&op.body, &own.account) {
        return Ok(out);
    }
    if let SyncBody::BackupPosted { week, posted_ms } = op.body {
        return backup_posted(tx, &op.id, week, posted_ms, now_ms);
    }
    // a Block or Unblock whose Unblock is gone (Q-S18); one made here is new and cannot be
    // (orch 7808489675 point 6), so a block needs no hash key
    if let (SyncBody::Block { account_id, .. } | SyncBody::Unblock { account_id, .. }, Some(s)) = (&op.body, session) {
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
    if lww_id(tx, kind, &key)?.is_some_and(|s| s >= op.id) {
        return Ok(out);
    }
    let cov = covered(kind);
    let until = (!cov.is_empty() || kind == sync_kind::UNBLOCK).then(|| now_ms.saturating_add(SYNC_TOMBSTONE.as_millis() as u64) as i64);
    let undoes = match &op.body {
        SyncBody::Unblock { undoes, .. } => Some(undoes_bytes(undoes)),
        _ => None,
    };
    let (blocked_ms, source) = match &op.body {
        SyncBody::Block { blocked_ms, source, .. } => (Some(i64::try_from(*blocked_ms).map_err(|_| IdentityError::InvalidInput("blocked_ms"))?), Some(*source)),
        _ => (None, None),
    };
    tx.execute(
        "INSERT INTO sync_lww (kind, key, counter, device_id, tombstone_until_ms, undoes, blocked_ms, source) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
         ON CONFLICT (kind, key) DO UPDATE SET counter = excluded.counter, device_id = excluded.device_id, tombstone_until_ms = excluded.tombstone_until_ms, undoes = excluded.undoes, \
         blocked_ms = excluded.blocked_ms, source = excluded.source",
        params![kind, &key, op.id.counter as i64, &op.id.device_id[..], until, undoes, blocked_ms, source],
    )?;
    out.stored = true;
    if kind == sync_kind::UNBLOCK {
        // Q-S19: every own other device must show it holds this row before it shrinks
        for d in own.others() {
            tx.execute("INSERT OR IGNORE INTO sync_mark (to_device, key) VALUES (?1, ?2)", params![&d[..], &key])?;
        }
    }
    if let Some(ok) = owner_key(kind, &key).filter(|_| !cov.is_empty()) {
        let mut rows: Vec<(u8, Vec<u8>, OpId)> = Vec::new();
        for k in cov {
            let mut st = tx.prepare("SELECT key, counter, device_id FROM sync_lww WHERE kind = ?1")?;
            let it: Vec<(Vec<u8>, i64, Vec<u8>)> = st.query_map([k], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<core::result::Result<_, _>>()?;
            for (rk, c, d) in it {
                if owner_key(*k, &rk) == Some(ok) {
                    rows.push((*k, rk, id_of(c, &d)?));
                }
            }
        }
        let refs: Vec<(u8, &[u8], OpId)> = rows.iter().map(|(k, key, id)| (*k, &key[..], *id)).collect();
        for i in removal_deletes(kind, op.id, &refs) {
            if let Some((k, key, _)) = rows.get(i) {
                tx.execute("DELETE FROM sync_lww WHERE kind = ?1 AND key = ?2", params![k, key])?;
            }
        }
    }
    out.effect = apply_body(tx, own, &op.body)?;
    if session.is_some() && op.id.device_id != own.device && crate::posting::changes_backup(kind) {
        // §6.1: it waits for a post that covers it
        crate::posting::heard(tx, &op.id.device_id, Some(op.id.counter), now_ms)?;
    }
    Ok(out)
}

/// Makes an op here (§4.2, §4.4): a new id from the clock, applied by the rules as any op, and a
/// `sync_pending` row for each own other device of the current manifest (a newer op for the same
/// key keeps the one row). Only the kinds of [`BODY_KINDS`].
pub fn make_op(store: &mut Store, hk: &SyncHashKey, own: &OwnDevices, body: SyncBody, now_ms: u64) -> Result<(OpId, Applied)> {
    txn(store, |tx, _| make_op_in(tx, Some(hk), own, body, now_ms))
}

/// [`make_op`] in the caller's transaction. The hash key is needed only for a kind a removal
/// guards (kinds 1 to 3, 8 to 10): a `Block` or `Unblock` is made without it.
fn make_op_in(tx: &Transaction<'_>, hk: Option<&SyncHashKey>, own: &OwnDevices, body: SyncBody, now_ms: u64) -> Result<(OpId, Applied)> {
    let kind = body.kind();
    if !BODY_KINDS.contains(&kind) {
        return Err(IdentityError::InvalidInput("sync op kind"));
    }
    let id = next_id(tx, own.device)?;
    let key = key_of(&id, &body).ok_or(IdentityError::InvalidInput("sync op kind"))?;
    let applied = apply_op_in(tx, hk, own, &mut RepairMemory::default(), None, &SyncOp { id, body }, now_ms)?;
    for d in own.others() {
        tx.execute("INSERT OR IGNORE INTO sync_pending (to_device, kind, key) VALUES (?1, ?2, ?3)", params![&d[..], kind, &key])?;
    }
    Ok((id, applied))
}

/// The next op id of this device, taken from the clock.
pub(crate) fn next_id(tx: &Transaction<'_>, device: Dev) -> Result<OpId> {
    let mut c = clock(tx)?;
    let id = c.next(device)?;
    put_clock(tx, &c)?;
    Ok(id)
}

/// An op made here under an id taken before ([`next_id`]), as [`make_op`] makes one.
pub(crate) fn put_op(tx: &Transaction<'_>, own: &OwnDevices, id: OpId, body: SyncBody, now_ms: u64) -> Result<Applied> {
    let kind = body.kind();
    let key = key_of(&id, &body).ok_or(IdentityError::InvalidInput("sync op kind"))?;
    let applied = apply_op_in(tx, None, own, &mut RepairMemory::default(), None, &SyncOp { id, body }, now_ms)?;
    for d in own.others() {
        tx.execute("INSERT OR IGNORE INTO sync_pending (to_device, kind, key) VALUES (?1, ?2, ?3)", params![&d[..], kind, &key])?;
    }
    Ok(applied)
}

/// The user blocks `blocked` here (M1a §8.5, M5a §4.2): `account::block`'s rows and the `Block`
/// op for the own other devices in one transaction (Stand-in's review of 6b, point 3), so no stop
/// leaves a block that they never learn of; on any error nothing is stored. With no hash key yet
/// (`hk` `None`: an account made before it was kept, whose key the next unlock makes), the op is
/// made all the same: its `sync_pending` rows wait until the repair has the key.
pub fn block_with_op(store: &mut Store, hk: Option<&SyncHashKey>, account: &Account, blocked: &[u8; ACCOUNT_ID_LEN], source: u8, now_ms: u64) -> Result<()> {
    txn(store, |tx, _| {
        crate::account::block_rows(tx, blocked, source, now_ms)?;
        let own = OwnDevices::load_conn(tx, account)?;
        make_op_in(tx, hk, &own, SyncBody::Block { account_id: *blocked, blocked_ms: now_ms, source }, now_ms)?;
        Ok(())
    })?;
    crate::account::drop_backup_of(store, blocked);
    store.note_key_deletion();
    Ok(())
}

/// The user unblocks `blocked` here (M5a §4.3): the blocklist row goes and one `Unblock` is made
/// for each `Block` that stands here (orch's ruling, rule 2), all in one transaction, as
/// [`block_with_op`]. With no `Block` standing (a block made before sync ops were made) no op goes.
/// Returns the ops' effects: one `Unblocked` when a `Block` stood, none otherwise.
pub fn unblock_with_op(store: &mut Store, hk: Option<&SyncHashKey>, account: &Account, blocked: &[u8; ACCOUNT_ID_LEN], now_ms: u64) -> Result<Vec<Effect>> {
    txn(store, |tx, _| {
        // the ops first, while the row stands: an `Unblock` that leaves another `Block` standing
        // then only updates the row, and the last one deletes it (no stray `Blocked` on the way)
        let bodies = unblock_bodies(tx, blocked)?;
        let mut effects = Vec::new();
        if !bodies.is_empty() {
            let own = OwnDevices::load_conn(tx, account)?;
            for body in bodies {
                effects.extend(make_op_in(tx, hk, &own, body, now_ms)?.1.effect);
            }
        }
        // a block made before sync ops were made has no `Block` row: its blocklist row goes here
        crate::account::unblock_rows(tx, blocked)?;
        Ok(effects)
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
/// with its row, never the `Block` stored now.
pub fn rebuild(conn: &Connection, kind: u8, key: &[u8]) -> Result<Option<SyncOp>> {
    type Row = (i64, Vec<u8>, Option<Vec<u8>>, Option<i64>, Option<u8>);
    let row: Option<Row> = conn
        .query_row("SELECT counter, device_id, undoes, blocked_ms, source FROM sync_lww WHERE kind = ?1 AND key = ?2", params![kind, key], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .optional()?;
    let Some((c, d, undoes, blocked_ms, source)) = row else { return Ok(None) };
    let id = id_of(c, &d)?;
    let acc = || -> Result<[u8; ACCOUNT_ID_LEN]> { arr(key, "sync key") };
    let body = match kind {
        sync_kind::CONTACT_UPDATE => {
            let r: Option<(Option<String>, i64)> = conn.query_row("SELECT nickname, verified FROM contact WHERE account_id = ?1", [key], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
            let Some((nick, verified)) = r else { return Ok(None) };
            SyncBody::ContactUpdate { account_id: acc()?, nickname: UserText(nick.unwrap_or_default().into_bytes()), verified: verified != 0 }
        }
        sync_kind::CONTACT_REMOVED => SyncBody::ContactRemoved { account_id: acc()? },
        sync_kind::BLOCK => {
            // its own blocked_ms and source, stored with the row (orch's ruling, rule 5)
            let (account_id, _) = split_block_key(key).ok_or(IdentityError::Corrupt("sync_lww block key"))?;
            let (Some(ms), Some(source)) = (blocked_ms, source) else { return Err(IdentityError::Corrupt("sync_lww block body")) };
            SyncBody::Block { account_id, blocked_ms: ms.max(0) as u64, source }
        }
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
pub fn waiting(conn: &Connection, peer: &Dev) -> Result<Vec<Waiting>> {
    let mut st = conn.prepare("SELECT kind, key FROM sync_pending WHERE to_device = ?1 ORDER BY kind, key")?;
    let rows: Vec<(u8, Vec<u8>)> = st.query_map([&peer[..]], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<core::result::Result<_, _>>()?;
    rows.into_iter().map(|(kind, key)| Ok(Waiting { id: lww_id(conn, kind, &key)?, op: rebuild(conn, kind, &key)?, kind, key })).collect()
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
        Ok(rows.len())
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

/// Q-S11: a side that sees kind 7 differ re-sends its own set once in that round. The own set is
/// not rebuilt yet (kind 7 is not in [`BODY_KINDS`]), so nothing goes; the once-mark is kept.
fn resend_aks(conn: &Connection, own: &OwnDevices, mem: &mut RepairMemory, peer: Dev) -> Result<Vec<SyncOp>> {
    if lww_id(conn, sync_kind::AKS_UPDATE, &own.account)?.is_none() || !mem.aks_once(peer) {
        return Ok(Vec::new());
    }
    Ok(rebuild(conn, sync_kind::AKS_UPDATE, &own.account)?.into_iter().collect())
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
            Some(Some(_)) if kind == sync_kind::AKS_UPDATE => out.extend(resend_aks(store.conn(), own, mem, peer)?),
            Some(Some(key)) => out.extend(rebuild(store.conn(), kind, key)?),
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
}

/// A `SYNC` payload from own device `peer` (the session's device): an op of kinds 1 to 20 is
/// applied ([`apply_op`]); a `SyncDigest` or `SyncList` header must name `peer`, which must be in
/// the current own manifest, and pass the counter checks, then the round goes on (§4.4). Anything
/// that does not parse or is refused is dropped without an answer.
#[allow(clippy::too_many_arguments)]
pub fn receive(store: &mut Store, hk: &SyncHashKey, own: &OwnDevices, mem: &mut RepairMemory, peer: Dev, payload: &[u8], route: Route, now_ms: u64) -> Result<Answer> {
    let mut ans = Answer::default();
    let Ok(op) = SyncOp::decode(payload) else { return Ok(ans) };
    if !matches!(op.body, SyncBody::SyncDigest(_) | SyncBody::SyncList(_)) {
        let a = txn(store, |tx, _| apply_op(tx, hk, own, mem, Some(peer), &op, now_ms))?;
        ans.send.extend(a.send_back);
        ans.effects.extend(a.effect);
        if let Some(Effect::Blocked(acc)) = &a.effect {
            crate::account::drop_backup_of(store, acc);
        }
        if matches!(a.effect, Some(Effect::Blocked(_) | Effect::ContactRemoved(_))) {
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
            // Q-S19: the peer holds every Unblock row this device holds
            if mine.get(sync_kind::UNBLOCK).is_some() && mine.get(sync_kind::UNBLOCK) == theirs.get(sync_kind::UNBLOCK) {
                txn(store, |tx, _| Ok(tx.execute("DELETE FROM sync_mark WHERE to_device = ?1", [&peer[..]])?))?;
            }
            for ((k, a), b) in DIGEST_KINDS.iter().zip(mine.digests.iter()).zip(theirs.digests.iter()) {
                if a != b {
                    if *k == sync_kind::AKS_UPDATE {
                        ans.send.extend(resend_aks(store.conn(), own, mem, peer)?);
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
