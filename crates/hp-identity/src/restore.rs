//! The restore from version 2 backups over the store (M5a §6.1, §6.3 step 1): the first blob, a
//! newer one that replaces it, the version 1 copy's blocks, and the end of the search.
//!
//! **The merge** (orch, 2026-12-22). Three states meet: the **base** (the blob the restore stands
//! on, or none), the store **now**, and the **newer** blob. What the user changed since the base
//! wins; everything else follows the newer blob whole, so what it no longer holds goes. The user's
//! changes are the differences between the base and the store, plus the own sync ops of a block or
//! a removal. If in doubt whether the user blocked an account, the block stays.
//!
//! **A block is an op again, with the id that it had** (M5c layouts §6), so that an unblock reaches the
//! devices linked later. As long as the search goes on, a `Block` that the base has is no decision of
//! the user's on this device; one that the base doesn't have is, and so is every `Unblock`. The block of a
//! version 1 copy, which names accounts only, gets an op of this device's once the search is over.
//!
//! **What the backup says of who came, "Open now" and the list behind the link** stands beside what is
//! here: these are facts, and a newer backup doesn't take one back.
//!
//! **The base kept for the next blob** is the newer blob with every decision of the user taken out
//! of it (a contact the user removed is in it, one the user added is not), so each decision still
//! shows as a difference when a third blob comes. It is sealed with the store's own sealer, so a
//! merge after a restart needs no root seed.
//!
//! Nothing here logs.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use hp_crypto::{hash, SecretBytes, XwhSecretKey};
use hp_store::sql::{params, Connection, OptionalExtension, Transaction};
use hp_store::Store;
use hp_wire::backup::{AccountBackupV2, BackupBlock, BackupContact};
use hp_wire::consts::{DEVICE_ID_LEN, RESTORE_BEACON_HOLD, SYNC_BLOCK_KEY_LEN, SYNC_COUNTER_JUMP, SYNC_COUNTER_MAX};
use hp_wire::devrecord::{InviteRow, Setting};
use hp_wire::sync::{sync_kind, BlockOp, OpId, SyncBody, SyncOp};
use hp_wire::{Manifest, OwnAddressKeySet, SecretKey32};
use rand_core::CryptoRng;
use subtle::ConstantTimeEq;
use zeroize::Zeroize;

use crate::account::{self, aks_row_key, arr, copy32, load_manifest, own_aks, secs, txn, user_text, Account, RestoredV2};
use crate::aks;
use crate::backup::{v1_adds_blocks, week_of};
use crate::error::{IdentityError, Result};
use crate::blockstore::{self, HowBlocked};
use crate::invite::InviteSecrets;
use crate::keys::AccountKeys;
use crate::lanes::FloodState;
use crate::mailbox_store;
use crate::manifest::build_manifest;
use crate::names::{normalize_name, skeleton};
use crate::syncstore;

type Id = [u8; 32];

/// How long a restored account looks for its backups (M4 §6.6, M5a §6.3). The store keeps the
/// deadline, so a restart does not end the search.
pub const RESTORE_SEARCH_MS: u64 = 10 * 60_000;

/// `restore_state`'s row key for the sealer.
const ROW: [u8; 1] = [1];
/// One entry of `restore_state.v1_blocks`: the copy's week (4, BE) ‖ the account.
const V1_ENTRY: usize = 4 + 32;

/// The restore under way (`restore_state`, §7.7).
pub struct RestoreState {
    /// When the search ends.
    pub deadline_ms: u64,
    /// The order and week of the blob the restore stands on, if one was found.
    pub chosen: Option<(u64, [u8; DEVICE_ID_LEN], u32)>,
    /// A newer blob kept until the account slot is unlocked ([`keep_newer`]).
    pub newer: Option<AccountBackupV2>,
    base: Option<AccountBackupV2>,
    v1: BTreeMap<Id, u32>,
}

impl RestoreState {
    /// Whether the search has found anything of the account and put it in: a blob, or a block of a
    /// version 1 copy that still stands.
    pub fn found(&self) -> bool {
        self.chosen.is_some() || !self.v1.is_empty()
    }
}

/// Starts the search (in the transaction that makes a restored account).
pub(crate) fn begin_search(tx: &Transaction<'_>, now_ms: u64) -> Result<()> {
    tx.execute("INSERT OR REPLACE INTO restore_state (id, deadline_ms) VALUES (1, ?1)", [now_ms.saturating_add(RESTORE_SEARCH_MS) as i64])?;
    Ok(())
}

/// The restore under way, `None` when there is none (or its search has ended).
pub fn state(store: &Store) -> Result<Option<RestoreState>> {
    type Row = (i64, Option<i64>, Option<Vec<u8>>, Option<u32>, Option<Vec<u8>>, Option<Vec<u8>>, Vec<u8>);
    let row: Option<Row> = store
        .conn()
        .query_row("SELECT deadline_ms, seq, seq_device, made_week, base_sealed, newer_sealed, v1_blocks FROM restore_state WHERE id = 1", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
        })
        .optional()?;
    let Some((deadline, seq, dev, week, base, newer, v1b)) = row else { return Ok(None) };
    let open = |col: &str, s: Option<Vec<u8>>| -> Result<Option<AccountBackupV2>> {
        let Some(s) = s else { return Ok(None) };
        Ok(Some(AccountBackupV2::decode(store.sealer().open("restore_state", col, &ROW, &s)?.expose_secret())?))
    };
    let chosen = match (seq, dev, week) {
        (Some(s), Some(d), Some(w)) => Some((s.max(0) as u64, arr(&d, "restore_state.seq_device")?, w)),
        _ => None,
    };
    Ok(Some(RestoreState { deadline_ms: deadline.max(0) as u64, chosen, newer: open("newer_sealed", newer)?, base: open("base_sealed", base)?, v1: v1_of(&v1b)? }))
}

fn v1_of(b: &[u8]) -> Result<BTreeMap<Id, u32>> {
    let mut v1 = BTreeMap::new();
    let (entries, rest) = b.as_chunks::<V1_ENTRY>();
    if !rest.is_empty() {
        return Err(IdentityError::Corrupt("restore_state.v1_blocks"));
    }
    for e in entries {
        let (w, a) = e.split_at(4);
        v1.insert(arr(a, "restore_state.v1_blocks")?, u32::from_be_bytes(arr(w, "restore_state.v1_blocks")?));
    }
    Ok(v1)
}

fn v1_bytes(v1: &BTreeMap<Id, u32>) -> Vec<u8> {
    v1.iter().flat_map(|(a, w)| w.to_be_bytes().into_iter().chain(*a)).collect()
}

fn seal_blob(store: &Store, col: &str, b: &AccountBackupV2, rng: &mut dyn CryptoRng) -> Result<Vec<u8>> {
    Ok(store.sealer().seal(rng, "restore_state", col, &ROW, &b.encode()?)?)
}

/// When the search under way ends, `None` when there is none. Never further away than a whole
/// search: a clock set back since must not keep this device from posting and linking, so a later
/// deadline is written down. Unlike [`state`] this opens nothing sealed.
pub fn deadline(store: &mut Store, now_ms: u64) -> Result<Option<u64>> {
    let at: Option<i64> = store.conn().query_row("SELECT deadline_ms FROM restore_state WHERE id = 1", [], |r| r.get(0)).optional()?;
    let Some(at) = at.map(|x| x.max(0) as u64) else { return Ok(None) };
    let most = now_ms.saturating_add(RESTORE_SEARCH_MS);
    if at <= most {
        return Ok(Some(at));
    }
    txn(store, |tx, _| {
        tx.execute("UPDATE restore_state SET deadline_ms = ?1 WHERE id = 1", [most as i64])?;
        Ok(())
    })?;
    Ok(Some(most))
}

/// Drops the blob that waits for the unlock ([`keep_newer`]): the slot was open and it could not be
/// applied all the same, so it would keep the search for good.
pub fn drop_newer(store: &mut Store) -> Result<()> {
    txn(store, |tx, _| {
        tx.execute("UPDATE restore_state SET newer_sealed = NULL WHERE id = 1", [])?;
        Ok(())
    })
}

/// Where a restored device's sync clock starts by the time (orch): below `SYNC_COUNTER_JUMP`, so
/// a clock far off cannot make its ops ones that another device refuses.
fn clock_start(now_ms: u64) -> u64 {
    secs(now_ms).min(SYNC_COUNTER_JUMP - 1)
}

/// The search ends: its state goes, in one transaction with the clock's start. So with no blob
/// found, this device's posts still rank above the lost device's. A block that only a version 1 copy
/// brought becomes an op of this device now: nothing can take it out again but the user.
pub fn end_search(store: &mut Store, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<()> {
    txn(store, |tx, sealer| {
        syncstore::raise_clock(tx, clock_start(now_ms))?;
        let v1b: Option<Vec<u8>> = tx.query_row("SELECT v1_blocks FROM restore_state WHERE id = 1", [], |r| r.get(0)).optional()?;
        tx.execute("DELETE FROM restore_state", [])?;
        let Some(own) = syncstore::OwnDevices::load_here(tx)? else { return Ok(()) };
        for a in v1_of(&v1b.unwrap_or_default())?.keys() {
            let source: Option<u8> = tx.query_row("SELECT source FROM blocklist WHERE account_id = ?1", [&a[..]], |r| r.get(0)).optional()?;
            let Some(source) = source else { continue };
            if syncstore::block_state(tx, a)?.blocked() {
                continue;
            }
            let body = blockstore::block_body(tx, sealer, rng, a, source, &HowBlocked::default(), now_ms)?;
            syncstore::make_op_in(tx, sealer, rng, None, &own, body, now_ms)?;
        }
        Ok(())
    })
}

/// Whether applying `b` needs a new own manifest, and so the AIK: its floor is not below the
/// stored manifest's version.
pub fn needs_manifest(store: &Store, account: &Account, b: &AccountBackupV2) -> Result<bool> {
    let (cur, _) = load_manifest(store, &account.account_id)?.ok_or(IdentityError::Corrupt("own manifest missing"))?;
    Ok(floor_of(b) >= cur.version)
}

/// A set never names a manifest above the floor; if one did, the new manifest passes it too.
fn floor_of(b: &AccountBackupV2) -> u64 {
    b.manifest_floor.max(b.own_aks.set.manifest_version)
}

fn order(b: &AccountBackupV2) -> (u64, [u8; DEVICE_ID_LEN]) {
    (b.seq, b.seq_device)
}

/// Keeps `b` for the next unlock of the account slot, when applying it needs the AIK and the
/// authentication was refused; nothing else changes. Of several, the one with the greatest order
/// is kept. `false` if it is not newer than what is held.
pub fn keep_newer(store: &mut Store, b: &AccountBackupV2, rng: &mut dyn CryptoRng) -> Result<bool> {
    let st = state(store)?.ok_or(IdentityError::InvalidInput("no restore under way"))?;
    let held = st.newer.as_ref().map(order).max(st.chosen.map(|(s, d, _)| (s, d)));
    if held.is_some_and(|h| h >= order(b)) {
        return Ok(false);
    }
    let sealed = seal_blob(store, "newer_sealed", b, rng)?;
    txn(store, |tx, _| {
        tx.execute("UPDATE restore_state SET newer_sealed = ?1 WHERE id = 1", [&sealed])?;
        Ok(())
    })?;
    Ok(true)
}

// ---------------------------------------------------------------------------- the store now

struct NowContact {
    name: String,
    nick: Option<String>,
    verified: bool,
}

struct NowInvite {
    id: i64,
    label: Option<String>,
    open: bool,
}

/// What the merge compares, as the store holds it.
struct Now {
    contacts: BTreeMap<Id, NowContact>,
    blocks: BTreeSet<Id>,
    invites: HashMap<[u8; 8], NowInvite>,
    settings: BTreeMap<&'static str, Vec<u8>>,
    /// Accounts whose removal is stored here (a sync op, or its tombstone).
    removed: BTreeSet<Id>,
}

const SETTINGS: [&str; 5] = ["read_receipts", "link_previews", "disappear_default", "ask_first", "display_name"];

pub(crate) fn setting_row(s: &Setting) -> Result<(&'static str, Vec<u8>)> {
    Ok(match s {
        Setting::ReadReceipts(b) => ("read_receipts", vec![u8::from(*b)]),
        Setting::LinkPreviews(b) => ("link_previews", vec![u8::from(*b)]),
        Setting::DisappearDefault(s) => ("disappear_default", s.to_be_bytes().to_vec()),
        Setting::AskFirst(b) => ("ask_first", vec![u8::from(*b)]),
        Setting::DisplayName(n) => ("display_name", user_text(n, "backup: display name")?.into_bytes()),
    })
}

fn setting_in(v: &[Setting], key: &str) -> Result<Option<Vec<u8>>> {
    for s in v {
        let (k, val) = setting_row(s)?;
        if k == key {
            return Ok(Some(val));
        }
    }
    Ok(None)
}

fn ids(c: &Connection, sql: &str) -> Result<BTreeSet<Id>> {
    let mut st = c.prepare(sql)?;
    let v: Vec<Vec<u8>> = st.query_map([], |r| r.get(0))?.collect::<core::result::Result<_, _>>()?;
    v.iter().map(|b| arr(b, "account_id")).collect()
}

fn now_of(c: &Connection) -> Result<Now> {
    let mut contacts = BTreeMap::new();
    {
        let mut st = c.prepare("SELECT account_id, display_name, nickname, verified FROM contact")?;
        let rows: Vec<(Vec<u8>, String, Option<String>, i64)> =
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<core::result::Result<_, _>>()?;
        for (id, name, nick, verified) in rows {
            contacts.insert(arr(&id, "account_id")?, NowContact { name, nick, verified: verified != 0 });
        }
    }
    let mut invites = HashMap::new();
    {
        let mut st = c.prepare("SELECT invite_tag, invite_id, label, state FROM invite WHERE kind = 2")?;
        let rows: Vec<(Vec<u8>, i64, Option<String>, i64)> =
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<core::result::Result<_, _>>()?;
        for (tag, id, label, state) in rows {
            invites.insert(arr(&tag, "invite_tag")?, NowInvite { id, label, open: state == 1 });
        }
    }
    let mut settings = BTreeMap::new();
    for k in SETTINGS {
        if let Some(v) = c.query_row("SELECT value FROM settings WHERE key = ?1", [k], |r| r.get::<_, Vec<u8>>(0)).optional()? {
            settings.insert(k, v);
        }
    }
    let mut removed = ids(c, "SELECT account_id FROM sync_tombstone_contact")?;
    let kind = sync_kind::CONTACT_REMOVED;
    removed.extend(ids(c, &format!("SELECT key FROM sync_lww WHERE kind = {kind}"))?);
    Ok(Now { contacts, blocks: ids(c, "SELECT account_id FROM blocklist")?, invites, settings, removed })
}

/// A `Block`'s place among the blocks: its account and its op's id.
type BlockKey = [u8; SYNC_BLOCK_KEY_LEN];

/// Whether the user's own ops decide `account`'s block: `Some(true)` blocked, `Some(false)`
/// unblocked. A block that the backup brought which the restore stands on (`base`) decides nothing.
fn decided_by_op(c: &Connection, account: &Id, base: &BTreeSet<BlockKey>) -> Result<Option<bool>> {
    let st = syncstore::block_state(c, account)?;
    Ok(if st.live().any(|id| !base.contains(&hp_wire::sync::block_key(account, id))) {
        Some(true)
    } else if st.blocks.is_empty() || st.blocked() {
        None
    } else {
        Some(false)
    })
}

/// The op that a block in a backup is.
fn block_op(b: &BackupBlock) -> SyncOp {
    let secret = SecretKey32::from_bytes(*b.secret.expose_secret());
    SyncOp { id: b.id, body: SyncBody::Block(BlockOp { account_id: b.account_id, blocked_ms: b.blocked_ms, source: b.source, again: b.again, secret, told: Vec::new() }) }
}

fn nick_of(c: &BackupContact) -> Option<String> {
    (!c.nickname.is_empty()).then(|| normalize_name(&c.nickname.0))
}

fn label_of(i: &InviteRow) -> Result<Option<String>> {
    if i.label.is_empty() {
        return Ok(None);
    }
    Ok(Some(user_text(&i.label, "backup: invite label")?))
}

// -------------------------------------------------------------------------------- the merge

/// What becomes of one contact of the blob.
enum ContactTo {
    /// Not here: inserted.
    Insert,
    /// Here and in the base: the row follows the blob, but for the fields that changed here.
    Update { name: Option<String>, nick: Option<Option<String>>, verified: Option<bool> },
    /// The user added it since: its row stays; only a newer address key set is taken.
    Keep,
}

struct InviteTo<'a> {
    row: &'a InviteRow,
    /// The row here, or `None` for a new one.
    here: Option<i64>,
    label: Option<String>,
}

/// A prekey to store: id, `created_s`, public key, sealed seed, `superseded_ms`, `delete_after_ms`.
type Prekey = (u32, u64, Vec<u8>, Vec<u8>, Option<u64>, Option<u64>);

struct InviteSeals {
    id: i64,
    new: bool,
    label: Option<String>,
    seed: Vec<u8>,
    access: Option<Vec<u8>>,
    key_secret: Option<Vec<u8>>,
    prekeys: Vec<Prekey>,
}

/// What goes with a block that a backup brings, as with an own device's (M1a §8.5): every session,
/// what is stored of the account, its requests too, a join under way (M5a §2.5), the mailbox duty
/// (§5.6), the claims to be it and what waits for it in the outbox (§5.3). Its bucket goes after the
/// commit.
fn cut_off_in(tx: &Transaction<'_>, a: &Id) -> Result<()> {
    tx.execute("DELETE FROM session WHERE peer_account_id = ?1", [&a[..]])?;
    tx.execute("DELETE FROM session_number WHERE account_id = ?1", [&a[..]])?;
    syncstore::drop_contact_state(tx, a)?;
    account::end_join(tx, a)?;
    // now that no join under way needs it (M5a §7.7)
    account::drop_pending(tx, a)?;
    mailbox_store::end_duty(tx, a)?;
    account::drop_waiting_rows(tx, a)?;
    account::drop_claims(tx, a)
}

fn to_i64(v: u64, what: &'static str) -> Result<i64> {
    i64::try_from(v).map_err(|_| IdentityError::Corrupt(what))
}

/// Applies `n` over the store in one transaction (module docs). `keys` is needed only when
/// [`needs_manifest`] says so; without it, `NeedsUnlock` and nothing changes.
pub(crate) fn apply(store: &mut Store, account: &Account, keys: Option<&AccountKeys>, n: &AccountBackupV2, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<RestoredV2> {
    let me = account.account_id;
    if keys.is_some_and(|k| k.account_id != me) {
        return Err(IdentityError::WrongAccountId);
    }
    if n.seq == 0 || n.seq >= SYNC_COUNTER_MAX {
        return Err(IdentityError::Corrupt("backup: order"));
    }
    if !aks::check_own(&n.own_aks) {
        return Err(IdentityError::Corrupt("backup: own address key set"));
    }
    let st = state(store)?;
    let searching = st.is_some();
    // a still newer one that waits for the unlock goes on waiting
    let waits = st.as_ref().and_then(|s| s.newer.as_ref()).is_some_and(|x| order(x) > order(n));
    let (mut v1, base) = match st {
        Some(s) => {
            if s.chosen.is_some_and(|(q, d, _)| (q, d) >= order(n)) {
                return Err(IdentityError::InvalidInput("not newer than the restore"));
            }
            (s.v1, s.base)
        }
        None => (BTreeMap::new(), None),
    };
    let now = now_of(store.conn())?;
    // the slots before anything is re-encoded, so a bad one is named as such
    let mut slots = [false; 5];
    for m in &n.mailboxes {
        // no device ever wrote a released row (state 3) into a backup (orch, 2026-12-16)
        if !matches!(m.state, 1 | 2) {
            return Err(IdentityError::Corrupt("backup: mailbox state"));
        }
        let s = slots.get_mut(usize::from(m.slot)).ok_or(IdentityError::Corrupt("backup: mailbox slot"))?;
        if core::mem::replace(s, true) {
            return Err(IdentityError::Corrupt("backup: mailbox slot twice"));
        }
    }
    // the blob as the next base; the user's decisions are taken out of it on the way
    let mut nb = AccountBackupV2::decode(&n.encode()?)?;
    nb.ops.clear();
    let mut b_contacts: HashMap<Id, BackupContact> = HashMap::new();
    let mut b_blocks: BTreeSet<Id> = BTreeSet::new();
    let mut b_keys: BTreeSet<BlockKey> = BTreeSet::new();
    let mut b_settings: Vec<Setting> = Vec::new();
    let mut b_invites: HashMap<[u8; 8], InviteRow> = HashMap::new();
    if let Some(b) = base {
        b_contacts = b.contacts.into_iter().map(|c| (c.account_id, c)).collect();
        b_blocks = b.blocks.iter().map(|x| x.account_id).collect();
        b_keys = b.blocks.iter().map(BackupBlock::order).collect();
        b_settings = b.settings;
        b_invites = b.invites.into_iter().map(|i| (i.invite_tag, i)).collect();
    }

    // -- blocks: the user's own decision first, then the blob's. A contact made since decides
    // nothing: the app could not show that the account was blocked (orch)
    let mut n_blocks: HashMap<Id, Vec<&BackupBlock>> = HashMap::new();
    for b in &n.blocks {
        n_blocks.entry(b.account_id).or_default().push(b);
    }
    let mut all: BTreeSet<Id> = now.blocks.iter().chain(n_blocks.keys()).chain(&b_blocks).chain(v1.keys()).copied().collect();
    all.remove(&me);
    let (mut block, mut unblock) = (Vec::new(), Vec::new());
    // the ops of this blob's blocks to put in, and those of the base's to take out
    let (mut put, mut take): (Vec<&BackupBlock>, Vec<BlockKey>) = (Vec::new(), Vec::new());
    let mut blocked: BTreeSet<Id> = BTreeSet::new();
    for a in all {
        let here = now.blocks.contains(&a);
        let based = b_blocks.contains(&a) || v1.contains_key(&a);
        let theirs = n_blocks.get(&a);
        let user = match decided_by_op(store.conn(), &a, &b_keys)? {
            Some(d) => Some(d),
            None if here && !based => Some(true),
            None if !here && based => Some(false),
            None => None,
        };
        let stays = match user {
            // the user blocked it here: the blob's blocks stand beside, with what Tom was told by them
            Some(true) => {
                nb.blocks.retain(|x| x.account_id != a);
                v1.remove(&a);
                put.extend(theirs.into_iter().flatten());
                true
            }
            // a base with a block that isn't here says that the user undid it
            Some(false) => {
                v1.remove(&a);
                if theirs.is_none() {
                    let id = OpId { counter: 1, device_id: account.device.device_id };
                    nb.blocks.push(BackupBlock { id, account_id: a, blocked_ms: 0, source: 1, again: false, secret: SecretKey32::from_bytes([1; 32]) });
                }
                false
            }
            None => match (theirs, v1.get(&a)) {
                (Some(xs), _) => {
                    v1.remove(&a);
                    if !here {
                        block.push(a);
                    }
                    put.extend(xs);
                    let keys: BTreeSet<BlockKey> = xs.iter().map(|x| x.order()).collect();
                    take.extend(b_keys.iter().filter(|k| k.starts_with(&a) && !keys.contains(*k)));
                    true
                }
                // only a version 1 copy of a later week than this blob keeps its blocks (§6.1)
                (None, Some(w)) if v1_adds_blocks(*w, Some(n.made_week)) => true,
                (None, _) => {
                    v1.remove(&a);
                    if here {
                        unblock.push(a);
                    }
                    take.extend(b_keys.iter().filter(|k| k.starts_with(&a)));
                    false
                }
            },
        };
        if stays {
            blocked.insert(a);
        }
    }
    nb.blocks.sort_by_key(BackupBlock::order);
    for b in &put {
        to_i64(b.blocked_ms, "backup: block time")?;
    }

    // -- contacts
    let mut seen: BTreeSet<Id> = BTreeSet::new();
    let mut gone: BTreeSet<Id> = BTreeSet::new();
    let mut contacts = Vec::with_capacity(n.contacts.len());
    for c in &n.contacts {
        let a = c.account_id;
        if a == me {
            return Err(IdentityError::Corrupt("backup: own account as a contact"));
        }
        if !seen.insert(a) {
            return Err(IdentityError::Corrupt("backup: contact twice"));
        }
        let to = match (now.contacts.get(&a), b_contacts.get(&a)) {
            _ if blocked.contains(&a) => None,
            (None, Some(_)) => None,
            (None, None) if now.removed.contains(&a) => None,
            (None, None) => Some(ContactTo::Insert),
            (Some(_), None) => {
                nb.contacts.retain(|x| x.account_id != a);
                Some(ContactTo::Keep)
            }
            (Some(s), Some(b)) => {
                let (user_nick, user_verified) = (s.nick != nick_of(b), s.verified != b.verified);
                if user_nick || user_verified {
                    for x in nb.contacts.iter_mut().filter(|x| x.account_id == a) {
                        if user_nick {
                            x.nickname = b.nickname.clone();
                        }
                        if user_verified {
                            x.verified = b.verified;
                        }
                    }
                }
                Some(ContactTo::Update {
                    name: (s.name == normalize_name(&b.name.0)).then(|| normalize_name(&c.name.0)),
                    nick: (!user_nick).then(|| nick_of(c)),
                    verified: (!user_verified).then_some(c.verified),
                })
            }
        };
        match to {
            Some(to) => contacts.push((c, to)),
            None => {
                gone.insert(a);
            }
        }
    }
    let dropped: Vec<Id> = now.contacts.keys().filter(|a| blocked.contains(*a) || (!seen.contains(*a) && b_contacts.contains_key(*a))).copied().collect();
    gone.extend(&dropped);
    // a contact the user removed that this blob no longer holds: a third one may hold it again.
    // It goes to the front, since the size limit below cuts from the back
    for (a, b) in b_contacts.drain() {
        if !now.contacts.contains_key(&a) && !seen.contains(&a) {
            nb.contacts.insert(0, b);
        }
    }

    // -- settings
    let mut settings: Vec<(&'static str, Option<Vec<u8>>)> = Vec::new();
    for k in SETTINGS {
        if now.settings.get(k) == setting_in(&b_settings, k)?.as_ref() {
            settings.push((k, setting_in(&n.settings, k)?));
            continue;
        }
        let is = |x: &Setting| setting_row(x).is_ok_and(|(key, _)| key == k);
        nb.settings.retain(|x| !is(x));
        nb.settings.extend(b_settings.iter().find(|x| is(x)).cloned());
    }

    // -- reusable invites
    let mut invites: Vec<InviteTo<'_>> = Vec::new();
    let mut in_n: BTreeSet<[u8; 8]> = BTreeSet::new();
    for row in n.invites.iter().filter(|r| r.kind == 2) {
        if !in_n.insert(row.invite_tag) {
            return Err(IdentityError::Corrupt("backup: invite twice"));
        }
        let theirs = label_of(row)?;
        match (now.invites.get(&row.invite_tag), b_invites.get(&row.invite_tag)) {
            (None, Some(_)) => {}
            (None, None) => invites.push(InviteTo { row, here: None, label: theirs }),
            // revoked or expired here
            (Some(s), _) if !s.open => {}
            (Some(s), None) => invites.push(InviteTo { row, here: Some(s.id), label: s.label.clone() }),
            (Some(s), Some(b)) => {
                let label = if s.label == label_of(b)? {
                    theirs
                } else {
                    for x in nb.invites.iter_mut().filter(|x| x.invite_tag == row.invite_tag) {
                        x.label = b.label.clone();
                    }
                    s.label.clone()
                };
                invites.push(InviteTo { row, here: Some(s.id), label });
            }
        }
    }
    let revoke: Vec<i64> = now.invites.iter().filter(|(t, i)| i.open && b_invites.contains_key(*t) && !in_n.contains(*t)).map(|(_, i)| i.id).collect();

    // -- the manifest, above the floor
    let (cur_m, cur_bytes) = load_manifest(store, &me)?.ok_or(IdentityError::Corrupt("own manifest missing"))?;
    let new_manifest = if floor_of(n) >= cur_m.version {
        let k = keys.ok_or(IdentityError::NeedsUnlock)?;
        to_i64(floor_of(n).saturating_add(1), "backup: manifest floor")?;
        Some(build_manifest(&k.aik, cur_m.devices.clone(), cur_m.revoked.clone(), floor_of(n), secs(now_ms), rng)?)
    } else {
        None
    };
    let manifest = new_manifest.clone().unwrap_or(cur_bytes);
    let version = Manifest::decode(&manifest)?.version;

    // -- own sets: the blob's is listened on (§6.3 step 3); a new one ranks above every set held
    let old_v = n.own_aks.set.aks_version;
    let old_i = to_i64(old_v, "backup: address key set version")?;
    to_i64(n.own_aks.set.manifest_version, "backup: address key set version")?;
    let cur = own_aks(store, account)?;
    let mut next_v = aks::next_version_after(cur.aks_version, cur.manifest_version, version, now_ms).ok_or(IdentityError::Corrupt("address key set version"))?;
    while next_v == old_v || account::load_own_aks(store, &me, next_v)?.is_some() {
        next_v = next_v.checked_add(1).ok_or(IdentityError::Corrupt("address key set version"))?;
    }
    let next_i = to_i64(next_v, "address key set version")?;
    // nobody has this device's own first set yet: it goes. Otherwise it is superseded as by a
    // rotation, and listened on for as long
    let unsent: bool = store.conn().query_row(
        "SELECT (SELECT count(*) FROM contact) + (SELECT count(*) FROM joining) + (SELECT count(*) FROM outgoing_request) + (SELECT count(*) FROM mailbox_own) = 0 \
         AND (SELECT count(*) FROM address_key_set WHERE account_id = ?1) = 1",
        [&me[..]],
        |r| r.get(0),
    )?;
    let epoch = aks::tag_epoch(now_ms);
    let old_until = aks::tag_epoch(now_ms.saturating_add(RESTORE_BEACON_HOLD.as_millis() as u64));

    // -- mailboxes: the blob's, with new keys, but no account that is blocked, removed or gone
    let rows: Vec<(u8, Id, u8)> = n.mailboxes.iter().filter(|m| !blocked.contains(&m.account_id) && !gone.contains(&m.account_id)).map(|m| (m.slot, m.account_id, m.state)).collect();
    let mut new = aks::generate(next_v, version, epoch, n.own_aks.set.intro_key.is_some(), 0, rng);
    let (seals, mailbox_asks) = account::new_mailbox_keys(store, &rows, &mut new, rng)?;
    let mut held_id = account::next_held_id(store)?;
    let mut released = Vec::new();
    let mut mailbox_releases = Vec::new();
    for (slot, acc, key) in account::own_mailbox_keys(store)? {
        if rows.iter().any(|(_, a, _)| *a == acc) || gone.contains(&acc) || blocked.contains(&acc) {
            continue;
        }
        released.push(account::seal_held(store, &mut held_id, key.expose_secret(), rng)?);
        mailbox_releases.push((slot, acc));
    }
    let known = account::load_own_aks(store, &me, old_v)?.is_some_and(|k| bool::from(k.set.tag_key.expose_secret().ct_eq(n.own_aks.set.tag_key.expose_secret())));
    let held_old = if known { Vec::new() } else { account::seal_old_set_keys(store, &n.own_aks.set, &mut held_id, rng)? };
    let held_cur = if unsent { Vec::new() } else { account::seal_old_set_keys(store, &cur, &mut held_id, rng)? };
    let seal_own = |store: &Store, s: &OwnAddressKeySet, rng: &mut dyn CryptoRng| -> Result<Vec<u8>> {
        let mut enc = s.encode()?;
        let v = store.sealer().seal(rng, "address_key_set", "keys_sealed", &aks_row_key(&me, s.set.aks_version), &enc)?;
        enc.zeroize();
        Ok(v)
    };
    let old_sealed = seal_own(store, &n.own_aks, rng)?;
    let new_sealed = seal_own(store, &new, rng)?;

    // -- the contacts' and invites' secrets, sealed for this store
    let mut contact_seals = Vec::with_capacity(contacts.len());
    for (c, _) in &contacts {
        to_i64(c.aks.aks_version, "backup: contact's address key set version")?;
        to_i64(c.aks.manifest_version, "backup: contact's address key set version")?;
        let mut e = c.aks.encode()?;
        let set = store.sealer().seal(rng, "address_key_set", "keys_sealed", &aks_row_key(&c.account_id, c.aks.aks_version), &e)?;
        e.zeroize();
        let reintro = match &c.reintro_secret {
            Some(k) => Some(store.sealer().seal(rng, "contact", "reintro_secret_sealed", &c.account_id, k.expose_secret())?),
            None => None,
        };
        contact_seals.push((set, reintro));
    }
    let mut next_id: i64 = store.conn().query_row("SELECT coalesce(max(invite_id), 0) + 1 FROM invite", [], |r| r.get(0))?;
    let mut invite_seals = Vec::with_capacity(invites.len());
    for i in &invites {
        let id = i.here.unwrap_or(next_id);
        if i.here.is_none() {
            next_id += 1;
        }
        invite_seals.push(seal_invite(store, n, i, id, rng)?);
    }

    // a contact cut off here knows the released mailbox keys, as after any block (§5.2)
    let pending: bool = store.conn().query_row("SELECT pending_since_ms IS NOT NULL FROM rotation_state WHERE id = 1", [], |r| r.get(0))?;
    let cut_off = pending || !dropped.is_empty();
    let base_sealed = if searching {
        // what the user's decisions added may pass the size limit: the least active contacts,
        // which no decision hangs on, make room
        crate::backup::fit_v2(&mut nb)?;
        Some(seal_blob(store, "base_sealed", &nb, rng)?)
    } else {
        None
    };
    let out_contacts = contacts.iter().map(|(c, _)| (c.account_id, c.device_ids.clone())).collect();

    txn(store, |tx, sealer| {
        let ids = n.blocks.iter().map(|b| b.id).chain(n.ops.iter().map(|o| o.id));
        syncstore::raise_clock(tx, ids.map(|id| id.counter).fold(n.seq.max(clock_start(now_ms)), u64::max))?;
        if let Some(m) = &new_manifest {
            tx.execute(
                "UPDATE manifest SET version = ?1, bytes = ?2, hash = ?3, received_ms = ?4 WHERE account_id = ?5",
                params![version as i64, m, &hash(m)[..], now_ms as i64, &me[..]],
            )?;
        }
        tx.execute(
            "INSERT INTO manifest_publish_pending (id, version) VALUES (1, ?1) ON CONFLICT (id) DO UPDATE SET version = excluded.version",
            [version as i64],
        )?;
        // by what those came who are blocked with this, and whoever claims to be them
        let ways = blocked.iter().map(|a| Ok((*a, blockstore::ways_at_block(tx, a)?))).collect::<Result<Vec<_>>>()?;
        // the accounts that go, before anything new is written
        for a in &dropped {
            if blocked.contains(a) {
                cut_off_in(tx, a)?;
                continue;
            }
            // as a removal: a join under way with it keeps its session
            account::drop_contact_sessions(tx, a)?;
            syncstore::drop_contact_state(tx, a)?;
            // nor is a contact that went served any more (§5.6); its bucket goes after the commit
            mailbox_store::end_duty(tx, a)?;
        }
        for key in &take {
            tx.execute("DELETE FROM sync_lww WHERE kind = ?1 AND key = ?2", params![sync_kind::BLOCK, &key[..]])?;
        }
        for a in &unblock {
            tx.execute("DELETE FROM blocklist WHERE account_id = ?1", [&a[..]])?;
        }
        for b in &put {
            if !syncstore::has_row(tx, sync_kind::BLOCK, &b.order())? {
                blockstore::put_whole_in(tx, &mut syncstore::Sealing { sealer, rng: &mut *rng }, &block_op(b), now_ms)?;
                // what the user wrote before it is never sent again
                account::give_up(tx, &b.account_id, Some(b.blocked_ms))?;
            }
        }
        for a in &blocked {
            syncstore::list_block_in(tx, a)?;
        }
        for a in &block {
            cut_off_in(tx, a)?;
        }
        // own sets
        if unsent {
            tx.execute("DELETE FROM address_key_set WHERE account_id = ?1", [&me[..]])?;
        } else {
            account::supersede_own_set(tx, &me, &cur, &held_cur, epoch)?;
        }
        // every old contact holds the blob's version: should this device have used the same number
        // for a set of its own, that one is superseded already and goes
        tx.execute("DELETE FROM address_key_set WHERE account_id = ?1 AND aks_version = ?2", params![&me[..], old_i])?;
        let put_own = |s: &OwnAddressKeySet, v: i64, until: Option<i64>, sealed: &[u8]| -> Result<()> {
            tx.execute(
                "INSERT INTO address_key_set (account_id, aks_version, manifest_version, effective_epoch, listen_until_epoch, intro_permitted, keys_sealed, received_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![&me[..], v, s.set.manifest_version as i64, to_i64(s.set.effective_epoch, "backup: epoch")?, until, i64::from(s.set.intro_key.is_some()), sealed, now_ms as i64],
            )?;
            Ok(())
        };
        put_own(&n.own_aks, old_i, Some(old_until as i64), &old_sealed)?;
        for h in &held_old {
            account::insert_held(tx, h, account::HELD_RECOGNISE, None, aks::hold_until(old_until), epoch)?;
        }
        for h in &released {
            let until = aks::release_until(epoch);
            account::insert_held(tx, h, account::HELD_LISTEN, Some(until), until, epoch)?;
        }
        if cut_off {
            account::shorten_listening(tx, epoch)?;
        }
        account::prune_held(tx, epoch)?;
        put_own(&new, next_i, None, &new_sealed)?;
        // §6.3 step 3: contacts who hold only the blob's set look for the beacon under that one
        crate::beacon_store::restored_in(tx, old_i, old_until as i64, &cur.beacon_pub, &new.set.beacon_pub)?;
        tx.execute("UPDATE rotation_state SET last_rotation_ms = ?1, pending_since_ms = NULL WHERE id = 1", [now_ms as i64])?;
        if !unsent {
            // contacts with a session get it by the rotation's path, the others as theirs forms
            account::mark_unsent(tx, "aks_version", next_i)?;
        }
        tx.execute("DELETE FROM mailbox_own", [])?;
        for ((slot, acc, state), (_, sealed)) in rows.iter().zip(&seals) {
            tx.execute(
                "INSERT INTO mailbox_own (slot, account_id, key_sealed, state, asked_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![slot, &acc[..], sealed, state, now_ms as i64],
            )?;
            account::asked_anew(tx, *slot)?;
        }
        if !rows.is_empty() {
            // each got a new key: it is asked again with it, also after a stop (M5a §5.2)
            account::mark_unsent(tx, "mailbox_asks", next_i)?;
        }
        for ((c, to), (set, reintro)) in contacts.iter().zip(&contact_seals) {
            put_contact(tx, c, to, reintro.as_deref(), now_ms)?;
            tx.execute(
                "INSERT OR IGNORE INTO address_key_set (account_id, aks_version, manifest_version, effective_epoch, intro_permitted, keys_sealed, received_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![&c.account_id[..], c.aks.aks_version as i64, c.aks.manifest_version as i64, to_i64(c.aks.effective_epoch, "backup: epoch")?, i64::from(c.aks.intro_key.is_some()), set, now_ms as i64],
            )?;
            if !matches!(to, ContactTo::Insert) {
                // the highest pair stays the current one, whichever side it came from
                account::prune_contact_sets(tx, sealer, &c.account_id)?;
            }
        }
        mailbox_store::restored_in(tx, now_ms)?;
        // §6.3 step 3: the new set is due to every contact without a manifest here, in whichever session
        // comes first. One that a join is with has its device by the invite
        tx.execute(
            "INSERT OR IGNORE INTO identity_due (to_account, to_device, what) SELECT account_id, ?1, ?2 FROM contact c WHERE provisional = 0 \
             AND NOT EXISTS (SELECT 1 FROM manifest m WHERE m.account_id = c.account_id) AND NOT EXISTS (SELECT 1 FROM joining j WHERE j.inviter_account = c.account_id)",
            params![&account::DEVICES_UNKNOWN[..], hp_wire::session::ctype::ADDRESS_KEY_SET],
        )?;
        // §6.3 step 6: the devices of the contacts this blob brings, in place of the last one's
        tx.execute("DELETE FROM restored_device", [])?;
        for (c, _) in contacts.iter().filter(|(_, to)| !matches!(to, ContactTo::Keep)) {
            for d in &c.device_ids {
                tx.execute("INSERT OR IGNORE INTO restored_device (account_id, device_id, until_epoch) VALUES (?1, ?2, ?3)", params![&c.account_id[..], &d[..], old_until as i64])?;
            }
        }
        for id in &revoke {
            account::close_invite_in(tx, *id)?;
        }
        for (i, s) in invites.iter().zip(&invite_seals) {
            put_invite(tx, i.row, s, now_ms)?;
        }
        for op in &n.ops {
            blockstore::merge_whole_in(tx, &mut syncstore::Sealing { sealer, rng: &mut *rng }, &me, op, now_ms)?;
        }
        let own = syncstore::OwnDevices::load_conn(tx, account)?;
        for (a, ways) in &ways {
            blockstore::say_blocked_ways(tx, sealer, rng, &own, a, ways, now_ms)?;
        }
        blockstore::tidy_in(tx)?;
        // each personal link's bundle is sealed for this device, with the newest prekey and the list
        account::reseal_links_in(tx, sealer, account, now_ms, rng)?;
        for (k, v) in &settings {
            match v {
                Some(v) => tx.execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)", params![k, v])?,
                None => tx.execute("DELETE FROM settings WHERE key = ?1", [k])?,
            };
        }
        if let Some(b) = &base_sealed {
            tx.execute(
                "UPDATE restore_state SET seq = ?1, seq_device = ?2, made_week = ?3, base_sealed = ?4, v1_blocks = ?5, newer_sealed = CASE WHEN ?6 THEN newer_sealed END WHERE id = 1",
                params![n.seq as i64, &n.seq_device[..], n.made_week, b, v1_bytes(&v1), waits],
            )?;
        }
        Ok(())
    })?;
    for a in block.iter().chain(&dropped) {
        mailbox_store::drop_owner_bucket(store, a);
    }
    store.checkpoint_or_owe(now_ms);
    Ok(RestoredV2 {
        manifest,
        old_aks_version: old_v,
        old_listen_until_epoch: old_until,
        aks: new.set,
        contacts: out_contacts,
        mailbox_asks,
        mailbox_releases,
        dropped,
        left_out: n.left_out,
    })
}

fn put_contact(tx: &Transaction<'_>, c: &BackupContact, to: &ContactTo, reintro: Option<&[u8]>, now_ms: u64) -> Result<()> {
    let id = &c.account_id[..];
    match to {
        ContactTo::Insert => {
            let (name, nick) = (normalize_name(&c.name.0), nick_of(c));
            tx.execute(
                "INSERT INTO contact (account_id, display_name, name_skeleton, nickname, nickname_skeleton, verified, added_ms, reintro_secret_sealed, unanswered) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![id, name, skeleton(&name), nick, nick.as_deref().map(skeleton), i64::from(c.verified), now_ms as i64, reintro, c.unanswered],
            )?;
        }
        ContactTo::Update { name, nick, verified } => {
            if let Some(x) = name {
                tx.execute("UPDATE contact SET display_name = ?1, name_skeleton = ?2 WHERE account_id = ?3", params![x, skeleton(x), id])?;
            }
            if let Some(x) = nick {
                tx.execute("UPDATE contact SET nickname = ?1, nickname_skeleton = ?2 WHERE account_id = ?3", params![x, x.as_deref().map(skeleton), id])?;
            }
            if let Some(x) = verified {
                tx.execute("UPDATE contact SET verified = ?1 WHERE account_id = ?2", params![i64::from(*x), id])?;
            }
            // "not answered yet" only ever ends
            tx.execute("UPDATE contact SET reintro_secret_sealed = ?1, unanswered = min(unanswered, ?2) WHERE account_id = ?3", params![reintro, c.unanswered, id])?;
        }
        ContactTo::Keep => {}
    }
    Ok(())
}

/// The secrets of one invite sealed for this store: the blob's prekeys go beside any made here since
/// under another id.
fn seal_invite(store: &Store, n: &AccountBackupV2, i: &InviteTo<'_>, id: i64, rng: &mut dyn CryptoRng) -> Result<InviteSeals> {
    let row = i.row;
    let rk = (id as u64).to_be_bytes();
    let seed = SecretBytes::<32>::from_array(*row.seed.expose_secret());
    let sec = InviteSecrets::derive(&seed);
    if sec.invite_tag != row.invite_tag {
        return Err(IdentityError::Corrupt("backup: invite tag"));
    }
    let mut prekeys: Vec<Prekey> = Vec::new();
    for pk in n.invite_prekeys.iter().filter(|p| p.invite_tag == row.invite_tag) {
        let pseed = SecretBytes::<32>::from_array(*pk.seed.expose_secret());
        let pubk = XwhSecretKey::from_seed(copy32(&pseed)).public_key().as_bytes().to_vec();
        let mut prk = rk.to_vec();
        prk.extend_from_slice(&pk.prekey_id.to_be_bytes());
        let sealed = store.sealer().seal(rng, "invite_prekey", "seed_sealed", &prk, pseed.expose_secret())?;
        prekeys.push((pk.prekey_id, pk.created_s, pubk, sealed, pk.superseded_ms, pk.delete_after_ms));
    }
    let access = match &row.access_key {
        Some(k) => Some(store.sealer().seal(rng, "invite", "access_key_sealed", &rk, k.expose_secret())?),
        None => None,
    };
    let key_secret = match &row.key_secret {
        Some(k) => Some(store.sealer().seal(rng, "invite", "key_secret_sealed", &rk, k.expose_secret())?),
        None => return Err(IdentityError::Corrupt("backup: personal link without its secret")),
    };
    let seed = store.sealer().seal(rng, "invite", "seed_sealed", &rk, seed.expose_secret())?;
    Ok(InviteSeals { id, new: i.here.is_none(), label: i.label.clone(), seed, access, key_secret, prekeys })
}

fn put_invite(tx: &Transaction<'_>, row: &InviteRow, s: &InviteSeals, now_ms: u64) -> Result<()> {
    if s.new {
        tx.execute(
            "INSERT INTO invite (invite_id, kind, seed_sealed, invite_tag, access_key_sealed, label, created_ms, expiry_min, state, min_work, bundle_sealed, key_secret_sealed) \
             VALUES (?1, 2, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, x'', ?10)",
            params![s.id, s.seed, &row.invite_tag[..], s.access, s.label, to_i64(row.created_ms, "backup: invite time")?, row.expiry_min, row.state, row.min_work, s.key_secret],
        )?;
        if row.state == 1 {
            tx.execute(
                "INSERT INTO flood_state (invite_id, ring, ring_hour, protected, quiet_hours, min_work_prev, min_work_changed_ms) VALUES (?1, ?2, ?3, 0, 0, ?4, 0)",
                params![s.id, FloodState::new(now_ms).ring_bytes(), (now_ms / 3_600_000) as i64, row.min_work],
            )?;
        }
    } else {
        tx.execute("UPDATE invite SET label = ?1, state = ?2, min_work = ?3, bundle_sealed = x'' WHERE invite_id = ?4", params![s.label, row.state, row.min_work, s.id])?;
    }
    for (pid, created, pubk, sealed, sup, del) in &s.prekeys {
        tx.execute(
            "INSERT OR REPLACE INTO invite_prekey (invite_id, prekey_id, created_s, pub, seed_sealed, superseded_ms, delete_after_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![s.id, pid, *created as i64, pubk, sealed, sup.map(|x| x as i64), del.map(|x| x as i64)],
        )?;
    }
    Ok(())
}

// ----------------------------------------------------------------------- the version 1 copy

/// The blocks of a version 1 copy found under week `week`'s tag (§6.1, §6.3; orch): only with no
/// version 2 blob, or one made in an earlier week. They are only added, never one the user undid;
/// each is kept recognisable (`v1_blocks`), so that a version 2 blob from the same or a later week
/// can take it out again. A contact that is blocked goes, whoever made it, as by any block, and
/// the keys rotate. Returns the accounts blocked now.
pub fn add_v1_blocks(store: &mut Store, account: &Account, blocks: &[Id], week: u32, now_ms: u64) -> Result<Vec<Id>> {
    let st = state(store)?.ok_or(IdentityError::InvalidInput("no restore under way"))?;
    if week > week_of(now_ms) || !v1_adds_blocks(week, st.chosen.map(|c| c.2)) {
        return Ok(Vec::new());
    }
    let now = now_of(store.conn())?;
    let base_blocks: BTreeSet<Id> = st.base.iter().flat_map(|b| b.blocks.iter().map(|c| c.account_id)).collect();
    let base_keys: BTreeSet<BlockKey> = st.base.iter().flat_map(|b| b.blocks.iter().map(BackupBlock::order)).collect();
    let mut v1 = st.v1;
    let mut add: Vec<Id> = Vec::new();
    for a in blocks {
        if *a == account.account_id || add.contains(a) {
            continue;
        }
        if now.blocks.contains(a) {
            // another copy of it: the later week counts
            if let Some(w) = v1.get_mut(a) {
                *w = (*w).max(week);
            }
            continue;
        }
        let undone = base_blocks.contains(a) || v1.contains_key(a) || decided_by_op(store.conn(), a, &base_keys)? == Some(false);
        if undone {
            continue;
        }
        v1.insert(*a, week);
        add.push(*a);
    }
    txn(store, |tx, _| {
        for a in &add {
            if now.contacts.contains_key(a) {
                account::block_rows(tx, a, 1, now_ms)?;
            } else {
                tx.execute("INSERT OR IGNORE INTO blocklist (account_id, blocked_ms, source) VALUES (?1, ?2, 1)", params![&a[..], now_ms as i64])?;
                cut_off_in(tx, a)?;
                account::give_up(tx, a, None)?;
            }
        }
        tx.execute("UPDATE restore_state SET v1_blocks = ?1 WHERE id = 1", [v1_bytes(&v1)])?;
        Ok(())
    })?;
    for a in &add {
        mailbox_store::drop_owner_bucket(store, a);
    }
    store.note_key_deletion();
    Ok(add)
}

// ------------------------------------------------------------------- the contacts' devices

/// The devices of contact `account_id` as the restore's blob names them (`restored_device`), for
/// the push of §6.3 step 6: none once the contact went, its push ended
/// ([`forget_restored_devices`]) or `RESTORE_BEACON_HOLD` passed.
pub fn restored_devices(store: &Store, account_id: &Id) -> Result<Vec<[u8; DEVICE_ID_LEN]>> {
    let mut st = store.conn().prepare_cached("SELECT device_id FROM restored_device WHERE account_id = ?1 ORDER BY device_id")?;
    let rows = st.query_map([&account_id[..]], |r| r.get::<_, Vec<u8>>(0))?.collect::<core::result::Result<Vec<_>, _>>()?;
    rows.iter().map(|d| arr(d, "restored_device.device_id")).collect()
}

/// The push to `account_id` has ended: its devices are not needed any more.
pub fn forget_restored_devices(store: &mut Store, account_id: &Id) -> Result<()> {
    txn(store, |tx, _| {
        tx.execute("DELETE FROM restored_device WHERE account_id = ?1", [&account_id[..]])?;
        Ok(())
    })
}

/// The contacts whose push has not ended (§6.3 step 6), the most active first: in the order in which
/// the backup had them.
pub fn restored_accounts(store: &Store) -> Result<Vec<Id>> {
    let mut st = store.conn().prepare_cached("SELECT c.account_id FROM contact c WHERE c.provisional = 0 AND EXISTS (SELECT 1 FROM restored_device r WHERE r.account_id = c.account_id) ORDER BY c.rowid")?;
    let rows = st.query_map([], |r| r.get::<_, Vec<u8>>(0))?.collect::<core::result::Result<Vec<_>, _>>()?;
    rows.iter().map(|a| arr(a, "contact.account_id")).collect()
}

/// The push to each of `accounts` has ended ([`forget_restored_devices`]), in one transaction.
pub fn end_push(store: &mut Store, accounts: &[Id]) -> Result<()> {
    txn(store, |tx, _| {
        for a in accounts {
            tx.execute("DELETE FROM restored_device WHERE account_id = ?1", [&a[..]])?;
        }
        Ok(())
    })
}
