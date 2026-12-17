//! Own-device sync over the store (M5a §4.2 to §4.4, step 6b): the node's part of the lost-op
//! repair, in SQL, following [`crate::syncsm`] rule for rule. Applying an op (the sender, the
//! clock, the removal guard and its send-back, what an op needs, last writer wins, the removal's
//! deletions and the orphan rule, block state), rebuilding a waiting or re-sent op from the state
//! at its key with the id stored in `sync_lww`, the entries and digests, the answers to a peer's
//! `SyncDigest` and `SyncList`, shrinking old removals to `sync_gone`, and `sync_hash_key`.
//!
//! **Bodies.** An op's body is applied to, and rebuilt from, the tables only for the kinds of
//! [`BODY_KINDS`] so far: `ContactUpdate`, `ContactRemoved`, `Block`, `Unblock`, `MailboxChoice`,
//! `MailboxExclude`, `MailboxDuty` and `DeviceLabel` (the mailbox rows in
//! [`crate::mailbox_store`]). `MailboxChoice` and `MailboxDuty` carry a key, sealed into their
//! rows, so they are applied only where an rng is at hand ([`receive`], [`make_sealed_op`]).
//! `ContactPresence` is merged into `contact_presence` and leaves no `sync_lww` row (§4.4: it is
//! merged, not repaired). An op of any other kind is dropped after the sender and clock checks and
//! leaves **no** `sync_lww` row, as an op whose contact is missing does (§4.4, "What an op
//! needs"), so once its body is built the repair brings it again; an entry of such a kind (from a
//! link transfer) is compared, but its op cannot be rebuilt and is skipped, as a `sync_gone` entry
//! is. No op bytes are stored.
//!
//! Nothing here logs: key hashes, keys and account ids stay out of every trace.

use std::collections::BTreeMap;

use hp_crypto::SecretBytes;
use hp_store::sql::{params, Connection, OptionalExtension, Transaction};
use hp_store::{BucketKind, ColumnSealer, Store};
use hp_wire::consts::{ACCOUNT_ID_LEN, DEVICE_ID_LEN, SYNC_KEY_HASH_LEN, SYNC_TOMBSTONE};
use hp_wire::devrecord::UserText;
use hp_wire::sync::{sync_kind, ListEntry, OpId, SyncBody, SyncDigest, SyncOp, DIGEST_KINDS};
use hp_wire::Manifest;
use rand_core::CryptoRng;

use crate::account::{arr, current_aks, txn, Account};
use crate::error::{IdentityError, Result};
use crate::mailbox_store::{self, MailboxNews};
use crate::names::{normalize_name, skeleton};
use crate::sync::{op_sender_ok, sender_ok, BlockState, SyncClock};
use crate::syncrepair::{
    aks_entry, build_digest, build_lists, compare, covered, gone_entry, guarded_by, kind_digest, kind_entries, lww_entry, needs, owner_key, removal_deletes,
    repair_op_id, ListGate, ListRoute, RepairMemory, SyncHashKey,
};

pub type Dev = [u8; DEVICE_ID_LEN];

/// The kinds whose bodies the node applies and rebuilds (step 6b so far). Any other kind is
/// dropped without a `sync_lww` row (module docs).
pub const BODY_KINDS: [u8; 8] = [
    sync_kind::CONTACT_UPDATE,
    sync_kind::CONTACT_REMOVED,
    sync_kind::BLOCK,
    sync_kind::UNBLOCK,
    sync_kind::MAILBOX_CHOICE,
    sync_kind::MAILBOX_EXCLUDE,
    sync_kind::MAILBOX_DUTY,
    sync_kind::DEVICE_LABEL,
];

/// The kinds whose body carries a key that is sealed into its row: applied and made only with an
/// rng ([`Sealing`]).
const SEALED_KINDS: [u8; 2] = [sync_kind::MAILBOX_CHOICE, sync_kind::MAILBOX_DUTY];

/// What a body that carries a key needs to be stored: the store's sealer and an rng.
pub struct Sealing<'a> {
    pub sealer: &'a ColumnSealer,
    pub rng: &'a mut dyn CryptoRng,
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

fn lww_id(conn: &Connection, kind: u8, key: &[u8]) -> Result<Option<OpId>> {
    let r: Option<(i64, Vec<u8>)> = conn.query_row("SELECT counter, device_id FROM sync_lww WHERE kind = ?1 AND key = ?2", params![kind, key], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    r.map(|(c, d)| id_of(c, &d)).transpose()
}

/// Block state of `account` from its stored `Block` and `Unblock` rows (§4.3).
pub fn block_state(conn: &Connection, account: &[u8]) -> Result<BlockState> {
    let block = lww_id(conn, sync_kind::BLOCK, account)?;
    let u: Option<(i64, Vec<u8>, Option<Vec<u8>>)> = conn
        .query_row("SELECT counter, device_id, undoes FROM sync_lww WHERE kind = 6 AND key = ?1", [account], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
    let unblock = match u {
        Some((c, d, Some(n))) => Some((id_of(c, &d)?, undoes_of(&n)?)),
        Some(_) => return Err(IdentityError::Corrupt("sync_lww.undoes")),
        None => None,
    };
    Ok(BlockState { block, unblock })
}

/// The key of an op (§4.4, the key bytes), for the kinds of [`BODY_KINDS`].
pub fn key_of(body: &SyncBody) -> Option<Vec<u8>> {
    match body {
        SyncBody::ContactUpdate { account_id, .. } | SyncBody::ContactRemoved { account_id } | SyncBody::Block { account_id, .. } | SyncBody::Unblock { account_id, .. } => {
            Some(account_id.to_vec())
        }
        SyncBody::MailboxExclude { account_id, .. } => Some(account_id.to_vec()),
        SyncBody::MailboxChoice(m) => Some(vec![m.slot]),
        SyncBody::MailboxDuty(d) => Some(d.owner.to_vec()),
        SyncBody::DeviceLabel { device_id, .. } => Some(device_id.to_vec()),
        _ => None,
    }
}

/// Whether an op names the own account where it must name another one (a contact, a block):
/// such an op is dropped.
fn names_own(body: &SyncBody, own: &[u8; ACCOUNT_ID_LEN]) -> bool {
    matches!(body,
        SyncBody::ContactUpdate { account_id, .. } | SyncBody::ContactRemoved { account_id } | SyncBody::Block { account_id, .. }
            | SyncBody::Unblock { account_id, .. } | SyncBody::MailboxExclude { account_id, .. } if account_id == own)
        || matches!(body, SyncBody::MailboxChoice(m) if m.account_id == *own)
        || matches!(body, SyncBody::MailboxDuty(d) if d.owner == *own)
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
    /// A setting without a node-side effect (an exclusion, a device label).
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
}

/// A guarding removal's id, and the `sync_gone` row's `(kind, id)` if that is it.
type Guard = (Option<OpId>, Option<(u8, OpId)>);

/// The newest removal guarding `(kind, key)`: its id, and the `sync_gone` row's id if that is it.
fn removal_id(conn: &Connection, hk: &SyncHashKey, kind: u8, key: &[u8]) -> Result<Guard> {
    let (Some(rk), Some(ok)) = (guarded_by(kind), owner_key(kind, key)) else { return Ok((None, None)) };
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

/// M1a §8.5 on this device for a `Block` op: no rotation of its own (the device that blocked
/// requests it, and the new set arrives by `AksUpdate`). A blocked owner's duty ends here (§5.6);
/// [`receive`] deletes its bucket after the commit.
/// Returns whether a duty ended.
fn block_here(tx: &Transaction<'_>, account: &[u8; ACCOUNT_ID_LEN], blocked_ms: u64, source: u8) -> Result<bool> {
    tx.execute("INSERT OR IGNORE INTO blocklist (account_id, blocked_ms, source) VALUES (?1, ?2, ?3)", params![&account[..], blocked_ms as i64, source])?;
    drop_contact_state(tx, account)?;
    mailbox_store::end_duty(tx, account)
}

/// The rows `account::block` deletes (its stored manifest stays, as there).
fn drop_contact_state(tx: &Transaction<'_>, account: &[u8; ACCOUNT_ID_LEN]) -> Result<()> {
    for t in ["DELETE FROM session WHERE peer_account_id = ?1", "DELETE FROM prekey WHERE account_id = ?1", "DELETE FROM request WHERE requester_id = ?1"] {
        tx.execute(t, [&account[..]])?;
    }
    for t in ["DELETE FROM address_key_set WHERE account_id = ?1", "DELETE FROM contact WHERE account_id = ?1"] {
        tx.execute(t, [&account[..]])?;
    }
    // a removed or blocked account is no mailbox (§5.2)
    tx.execute("DELETE FROM mailbox_own WHERE account_id = ?1", [&account[..]])?;
    Ok(())
}

fn text(t: &UserText) -> Option<String> {
    String::from_utf8(t.0.clone()).ok()
}

/// The body's effect on the tables, once its `sync_lww` row is stored. `sealing` is `Some` for
/// the kinds of [`SEALED_KINDS`] (checked by [`apply_op`]).
fn apply_body(tx: &Transaction<'_>, own: &OwnDevices, body: &SyncBody, sealing: Option<&mut Sealing<'_>>, news: &mut MailboxNews, now_ms: u64) -> Result<Option<Effect>> {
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
            drop_contact_state(tx, account_id)?;
            Some(Effect::ContactRemoved(*account_id))
        }
        SyncBody::Block { account_id, blocked_ms, source } => {
            if block_state(tx, account_id)?.blocked() {
                news.duties_changed |= block_here(tx, account_id, *blocked_ms, *source)?;
                Some(Effect::Blocked(*account_id))
            } else {
                None
            }
        }
        SyncBody::Unblock { account_id, .. } => {
            if !block_state(tx, account_id)?.blocked() && tx.execute("DELETE FROM blocklist WHERE account_id = ?1", [&account_id[..]])? > 0 {
                Some(Effect::Unblocked(*account_id))
            } else {
                None
            }
        }
        SyncBody::MailboxExclude { account_id, excluded } => {
            if *excluded {
                tx.execute("INSERT OR IGNORE INTO mailbox_exclude (account_id) VALUES (?1)", [&account_id[..]])?;
            } else {
                tx.execute("DELETE FROM mailbox_exclude WHERE account_id = ?1", [&account_id[..]])?;
            }
            Some(Effect::Other)
        }
        SyncBody::MailboxChoice(m) => {
            let Some(s) = sealing else { return Ok(None) };
            *news = mailbox_store::apply_choice(tx, s, m, now_ms)?;
            Some(Effect::Other)
        }
        SyncBody::MailboxDuty(d) => {
            let Some(s) = sealing else { return Ok(None) };
            *news = mailbox_store::apply_duty(tx, s, d)?;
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

/// Applies `op` (§4.2, §4.4). `session` is the own device whose session it came over, `None` for
/// an op made here. Mirrors [`crate::syncsm`]'s `apply`: the sender and the counter (the clock
/// moves even if a later rule drops the op), the removal guard (with the send-back against
/// `sync_gone`, once per key per round), what the op needs, last writer wins, the removal's
/// deletions and the orphan rule, then the body. A dropped op changes no table but the clock.
/// A body that carries a key (kinds 15, 17) needs `sealing`; without it the op is dropped after
/// the clock, as one of a kind whose body is not built. A `ContactPresence` is merged
/// ([`mailbox_store::merge_presence`]) and leaves no `sync_lww` row. A `MailboxChoice` that loses
/// to the slot's row by the rule of §5.2 makes the row's op again here, with a new id, so that
/// every own device ends with the same row.
#[allow(clippy::too_many_arguments)]
pub fn apply_op(
    tx: &Transaction<'_>,
    hk: &SyncHashKey,
    own: &OwnDevices,
    mem: &mut RepairMemory,
    session: Option<Dev>,
    op: &SyncOp,
    now_ms: u64,
    sealing: Option<&mut Sealing<'_>>,
) -> Result<Applied> {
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
    if let SyncBody::ContactPresence(p) = &op.body {
        if p.account_id != own.account {
            mailbox_store::merge_presence(tx, p, now_ms)?;
        }
        return Ok(out);
    }
    if SEALED_KINDS.contains(&kind) && sealing.is_none() {
        return Ok(out);
    }
    let Some(key) = key_of(&op.body) else { return Ok(out) };
    if names_own(&op.body, &own.account) {
        return Ok(out);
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
    let until = (!cov.is_empty()).then(|| now_ms.saturating_add(SYNC_TOMBSTONE.as_millis() as u64) as i64);
    let undoes = match &op.body {
        SyncBody::Unblock { undoes, .. } => Some(undoes_bytes(undoes)),
        _ => None,
    };
    tx.execute(
        "INSERT INTO sync_lww (kind, key, counter, device_id, tombstone_until_ms, undoes) VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
         ON CONFLICT (kind, key) DO UPDATE SET counter = excluded.counter, device_id = excluded.device_id, tombstone_until_ms = excluded.tombstone_until_ms, undoes = excluded.undoes",
        params![kind, &key, op.id.counter as i64, &op.id.device_id[..], until, undoes],
    )?;
    out.stored = true;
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
    out.effect = apply_body(tx, own, &op.body, sealing, &mut out.mailbox, now_ms)?;
    for slot in std::mem::take(&mut out.mailbox.reassert) {
        remake(tx, own, sync_kind::MAILBOX_CHOICE, &[slot])?;
    }
    Ok(out)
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

/// Makes an op here (§4.2, §4.4): a new id from the clock, applied by the rules as any op, and a
/// `sync_pending` row for each own other device of the current manifest (a newer op for the same
/// key keeps the one row). Only the kinds of [`BODY_KINDS`], and not those whose body carries a key
/// ([`make_sealed_op`]).
pub fn make_op(store: &mut Store, hk: &SyncHashKey, own: &OwnDevices, body: SyncBody, now_ms: u64) -> Result<(OpId, Applied)> {
    make_op_with(store, hk, own, body, now_ms, None)
}

/// [`make_op`] for every kind of [`BODY_KINDS`], those whose body carries a key (`MailboxChoice`,
/// `MailboxDuty`) included: the key is sealed into its row with `rng`.
pub fn make_sealed_op(store: &mut Store, hk: &SyncHashKey, own: &OwnDevices, body: SyncBody, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<(OpId, Applied)> {
    make_op_with(store, hk, own, body, now_ms, Some(rng))
}

fn make_op_with(store: &mut Store, hk: &SyncHashKey, own: &OwnDevices, body: SyncBody, now_ms: u64, rng: Option<&mut dyn CryptoRng>) -> Result<(OpId, Applied)> {
    let kind = body.kind();
    let key = key_of(&body).filter(|_| BODY_KINDS.contains(&kind)).ok_or(IdentityError::InvalidInput("sync op kind"))?;
    if SEALED_KINDS.contains(&kind) && rng.is_none() {
        return Err(IdentityError::InvalidInput("sync op kind needs an rng"));
    }
    txn(store, |tx, sealer| {
        let mut c = clock(tx)?;
        let id = c.next(own.device)?;
        put_clock(tx, &c)?;
        let mut sealing = rng.map(|rng| Sealing { sealer, rng });
        let applied = apply_op(tx, hk, own, &mut RepairMemory::default(), None, &SyncOp { id, body }, now_ms, sealing.as_mut())?;
        for d in own.others() {
            tx.execute("INSERT OR IGNORE INTO sync_pending (to_device, kind, key) VALUES (?1, ?2, ?3)", params![&d[..], kind, &key])?;
        }
        Ok((id, applied))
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

/// The body of an `Unblock` of `account` made here (§4.3): it names the `Block` stored at that
/// key, `None` when there is none (a block made before sync ops were made names no op).
pub fn unblock_body(conn: &Connection, account: &[u8; ACCOUNT_ID_LEN]) -> Result<Option<SyncBody>> {
    Ok(lww_id(conn, sync_kind::BLOCK, account)?.map(|undoes| SyncBody::Unblock { undoes, account_id: *account }))
}

// ---------------------------------------------------------------------------------- rebuilding

/// The op stored at `(kind, key)`, rebuilt from the state at its key now with the id stored in
/// `sync_lww` (§4.4, re-sending). `None` when there is no row, the kind's body is not built yet,
/// or the state behind it is gone (a contact a block removed). An `Unblock` names the id stored
/// with its row, never the `Block` stored now. The kinds whose body carries a key need the sealer
/// ([`rebuild_with`]); here they are `None`.
pub fn rebuild(conn: &Connection, kind: u8, key: &[u8]) -> Result<Option<SyncOp>> {
    rebuild_with(conn, None, kind, key)
}

/// [`rebuild`], with the sealer for the kinds whose body carries a key: a `MailboxChoice` is the
/// slot's `mailbox_own` row, or a released slot's body (§4.4) when the slot has none; a
/// `MailboxDuty` is the owner's `mailbox_duty` row.
pub fn rebuild_with(conn: &Connection, sealer: Option<&ColumnSealer>, kind: u8, key: &[u8]) -> Result<Option<SyncOp>> {
    let row: Option<(i64, Vec<u8>, Option<Vec<u8>>)> =
        conn.query_row("SELECT counter, device_id, undoes FROM sync_lww WHERE kind = ?1 AND key = ?2", params![kind, key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
    let Some((c, d, undoes)) = row else { return Ok(None) };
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
            // an undone block has no blocklist row left; it is re-sent with its id alone
            let r: Option<(i64, u8)> = conn.query_row("SELECT blocked_ms, source FROM blocklist WHERE account_id = ?1", [key], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
            let (ms, source) = r.unwrap_or((0, 1));
            SyncBody::Block { account_id: acc()?, blocked_ms: ms.max(0) as u64, source }
        }
        sync_kind::UNBLOCK => {
            let n = undoes.ok_or(IdentityError::Corrupt("sync_lww.undoes"))?;
            SyncBody::Unblock { undoes: undoes_of(&n)?, account_id: acc()? }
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
        sync_kind::MAILBOX_CHOICE => {
            let (Some(sealer), [slot]) = (sealer, key) else { return Ok(None) };
            SyncBody::MailboxChoice(mailbox_store::choice_row(conn, sealer, *slot)?)
        }
        sync_kind::MAILBOX_DUTY => {
            let Some(sealer) = sealer else { return Ok(None) };
            let Some(d) = mailbox_store::duty_row(conn, sealer, &acc()?)? else { return Ok(None) };
            SyncBody::MailboxDuty(d)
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
pub fn waiting(store: &Store, peer: &Dev) -> Result<Vec<Waiting>> {
    let (conn, sealer) = (store.conn(), store.sealer());
    let mut st = conn.prepare("SELECT kind, key FROM sync_pending WHERE to_device = ?1 ORDER BY kind, key")?;
    let rows: Vec<(u8, Vec<u8>)> = st.query_map([&peer[..]], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<core::result::Result<_, _>>()?;
    rows.into_iter().map(|(kind, key)| Ok(Waiting { id: lww_id(conn, kind, &key)?, op: rebuild_with(conn, Some(sealer), kind, &key)?, kind, key })).collect()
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

/// Removals older than `SYNC_TOMBSTONE` shrink to `sync_gone` (§4.4): `now_ms ≥
/// tombstone_until_ms`, on this device's own clock (Q-S14). Returns how many shrank.
pub fn shrink(store: &mut Store, hk: &SyncHashKey, now_ms: u64) -> Result<usize> {
    txn(store, |tx, _| {
        let mut st = tx.prepare("SELECT kind, key, counter, device_id FROM sync_lww WHERE tombstone_until_ms IS NOT NULL AND tombstone_until_ms <= ?1 AND kind IN (4, 11)")?;
        let rows: Vec<(u8, Vec<u8>, i64, Vec<u8>)> = st.query_map([now_ms.min(i64::MAX as u64) as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<core::result::Result<_, _>>()?;
        drop(st);
        for (k, key, c, d) in &rows {
            let kh = hk.key_hash(*k, key);
            tx.execute("INSERT OR IGNORE INTO sync_gone (kind, key_hash, counter, device_id) VALUES (?1, ?2, ?3, ?4)", params![k, &kh[..], c, d])?;
            tx.execute("DELETE FROM sync_lww WHERE kind = ?1 AND key = ?2", params![k, key])?;
        }
        Ok(rows.len())
    })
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
            Some(Some(key)) => out.extend(rebuild_with(store.conn(), Some(store.sealer()), kind, key)?),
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
}

/// A `SYNC` payload from own device `peer` (the session's device): an op of kinds 1 to 20 is
/// applied ([`apply_op`]); a `SyncDigest` or `SyncList` header must name `peer`, which must be in
/// the current own manifest, and pass the counter checks, then the round goes on (§4.4). Anything
/// that does not parse or is refused is dropped without an answer. A `Block` also deletes the
/// blocked owner's mailbox bucket, if this device served it (§5.6).
#[allow(clippy::too_many_arguments)]
pub fn receive(store: &mut Store, hk: &SyncHashKey, own: &OwnDevices, mem: &mut RepairMemory, peer: Dev, payload: &[u8], route: Route, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Answer> {
    let mut ans = Answer::default();
    let Ok(op) = SyncOp::decode(payload) else { return Ok(ans) };
    if !matches!(op.body, SyncBody::SyncDigest(_) | SyncBody::SyncList(_)) {
        let a = txn(store, |tx, sealer| apply_op(tx, hk, own, mem, Some(peer), &op, now_ms, Some(&mut Sealing { sealer, rng })))?;
        ans.send.extend(a.send_back);
        ans.effects.extend(a.effect);
        ans.mailbox = a.mailbox;
        if let Some(Effect::Blocked(acc)) = a.effect {
            store.relay().drop_bucket(BucketKind::Mailbox, &acc)?;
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
