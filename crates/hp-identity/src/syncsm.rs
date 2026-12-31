//! One own device's sync state and its part in the lost-op repair (M5a §4.2 to §4.4), as a pure
//! state machine over in-memory tables: the model the node's SQL follows, and the one the tests
//! replay against the Python reference (`reference/vectors/m5a-sync.kat`) and fuzz.
//!
//! The tables mirror the store: `lww` is `sync_lww` (with `undoes` for kind 6 as [`Val::Undoes`]),
//! `gone` is `sync_gone`, `pending` is `sync_pending`, `marks` is `sync_mark`, `clock` is
//! `sync_clock`. The repair's memory is [`RepairMemory`].
//!
//! `Block` and `Unblock` (§4.3; orch's ruling on the Block keys, 7808384432 and 7808670964): each
//! `Block` is a row of its own, keyed by `block_key(account, its id)`, and each `Unblock` a row
//! keyed by the `Block` it names. An account is blocked while some `Block` has no `Unblock`
//! naming it. An `Unblock` row (with its `Block`, if that came) shrinks to `sync_gone` after
//! `SYNC_TOMBSTONE` once every own other device has shown, by an equal kind 6 digest, that it
//! holds it (the marks); a `Block` or `Unblock` that arrives for a gone pair is dropped, and for
//! a `Block` the `Unblock` is sent back (Q-S18) and the `Block` kept as gone (Q-S20). An op's body is not modelled beyond what the rules read: an opaque value,
//! the id an `Unblock` names, an own address key set's version pair and 318 B public encoding, or
//! that a link is a personal one.
//!
//! What M5c's kinds need, guard and are kept by is [`crate::blockstore`]'s, and stands here as
//! [`SyncDevice::kept`] and `sweep`.
//!
//! Driving it (links, time, the triggers) is the caller's; every call returns what to send, as
//! `(peer, item)`, in order.
//!
//! What the node adds on top: building and applying the real bodies, the 7-day mailbox path for
//! lists (here lists go only over a live link), and sending the digest only once the peer's
//! `sync_pending` rows are gone or an hour after the link came up (here `link_up` sends the
//! waiting ops first, so they are gone).

use std::collections::{BTreeMap, BTreeSet};

use hp_crypto::{hash, SecretBytes};
use hp_wire::consts::{ACCOUNT_ID_LEN, CAME_KEPT_MAX, DEVICE_ID_LEN, SYNC_KEY_HASH_LEN, SYNC_TOMBSTONE};
use hp_wire::sync::{block_key, split_block_key, sync_kind, ListEntry, OpId, SyncBody, SyncDigest, SyncOp, DIGEST_KINDS};
use subtle::{Choice, ConstantTimeEq, ConstantTimeLess};

use crate::error::{IdentityError, Result};
use crate::sync::{aks_order, op_sender_ok, sender_ok, AksOrder, BlockState, SyncClock};
use crate::syncrepair::{
    aks_entry, build_digest, build_lists, compare, gone_entry, guarded_by, kind_digest, kind_entries, lww_entry, needs, owner_key, removal_deletes,
    repair_op_id, ListGate, RepairMemory, SyncHashKey,
};

type Dev = [u8; DEVICE_ID_LEN];

/// What an op carries, as far as the rules read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Val {
    /// Any body the rules do not read (a removal sent back against `sync_gone` carries none).
    Opaque(Vec<u8>),
    /// An `Unblock`: the id of the `Block` it undoes (`sync_lww.undoes`).
    Undoes(OpId),
    /// An `AksUpdate`: the set's `(manifest_version, aks_version)` and its 318 B public encoding.
    Aks { manifest_version: u64, aks_version: u64, set: Vec<u8> },
    /// An `InviteCreated` of a personal link (M5c layouts §4).
    Personal,
}

/// What a `Came` or a `Mark` is kept by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    /// Something is known of its account.
    Account,
    /// The key by which the account came, alone.
    Key,
}

/// Where a `Came`'s key has the way, and a `BlockedBy`'s the state.
const WAY_AT: usize = ACCOUNT_ID_LEN + 8;

/// An op of any kind but `SyncDigest` and `SyncList`: kind, key, id and value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Op {
    pub kind: u8,
    pub key: Vec<u8>,
    pub id: OpId,
    pub val: Val,
}

/// Each entry's bytes, with the key of its `sync_lww` row (`None` for a `sync_gone` row).
pub type EntrySources = BTreeMap<Vec<u8>, Option<Vec<u8>>>;

/// What goes between own devices: an [`Op`], or the bytes of a `SyncDigest` or
/// `SyncList` `SyncOp`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Op(Op),
    Bytes(Vec<u8>),
}

/// A `sync_lww` row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: OpId,
    pub val: Val,
    /// `tombstone_until_ms`: kinds 4, 6 and 11 only.
    pub until: Option<u64>,
}

/// One own device.
pub struct SyncDevice {
    pub device_id: Dev,
    pub account_id: [u8; 32],
    hk: SyncHashKey,
    pub clock: SyncClock,
    /// The current own manifest's devices, and its `revoked` list.
    pub manifest: BTreeSet<Dev>,
    pub revoked: BTreeSet<Dev>,
    pub lww: BTreeMap<(u8, Vec<u8>), Row>,
    /// The accounts that are contacts here: the effect of kinds 1, 4, 5 and 6, which the rows alone
    /// don't show (a `ContactAdded` that comes during a block has a row and no effect).
    pub contacts: BTreeSet<Vec<u8>>,
    /// `sync_gone`: `(kind, key_hash, id)`.
    pub gone: BTreeSet<(u8, [u8; SYNC_KEY_HASH_LEN], OpId)>,
    pub pending: BTreeMap<Dev, BTreeSet<(u8, Vec<u8>)>>,
    /// `sync_mark`: per own other device, the keys of the `Unblock` rows it has not yet shown it
    /// holds (Q-S19). Such a row does not shrink.
    pub marks: BTreeMap<Dev, BTreeSet<Vec<u8>>>,
    /// Peers a link is up to, with the time it came up.
    pub links: BTreeMap<Dev, u64>,
    pub mem: RepairMemory,
    /// `CAME_KEPT_MAX`, or less in a test.
    pub came_kept_max: usize,
    /// What happened, for a failing test's message.
    pub events: Vec<(u64, String)>,
}

fn tombstone_ms() -> u64 {
    SYNC_TOMBSTONE.as_millis() as u64
}

/// The key of the end of the block that a `BlockedBy`'s key is about.
fn ended_key(key: &[u8]) -> Vec<u8> {
    [key.get(..WAY_AT).unwrap_or_default(), &[2]].concat()
}

/// `a < b` as big-endian numbers, without a branch on their bytes.
fn ct_less(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut less = Choice::from(0);
    let mut equal = Choice::from(1);
    for (x, y) in a.iter().zip(b.iter()) {
        less |= equal & x.ct_lt(y);
        equal &= x.ct_eq(y);
    }
    less.into()
}

impl SyncDevice {
    pub fn new(device_id: Dev, account_id: [u8; 32], root_seed: [u8; 32], manifest: &[Dev], revoked: &[Dev]) -> Self {
        Self {
            device_id,
            account_id,
            hk: SyncHashKey::derive(&SecretBytes::from_array(root_seed)),
            clock: SyncClock::default(),
            manifest: manifest.iter().copied().collect(),
            revoked: revoked.iter().copied().collect(),
            lww: BTreeMap::new(),
            contacts: BTreeSet::new(),
            gone: BTreeSet::new(),
            pending: BTreeMap::new(),
            marks: BTreeMap::new(),
            links: BTreeMap::new(),
            mem: RepairMemory::default(),
            came_kept_max: CAME_KEPT_MAX,
            events: Vec::new(),
        }
    }

    fn ev(&mut self, now: u64, what: impl Into<String>) {
        self.events.push((now, what.into()));
    }

    fn manifest_list(&self) -> Vec<Dev> {
        self.manifest.iter().copied().collect()
    }

    // ---------------------------------------------------------------------------- making ops

    /// Makes an op here: a new id, applied locally, and a `sync_pending` row for each own other
    /// device of the current manifest (a newer op for the same key keeps the one row). For a
    /// `Block` or an `Unblock`, `key` is the account: the op's key is the `block_key` of the new
    /// `Block`'s id, or of the `Block` the `Unblock` names ([`Self::block`], [`Self::unblock`]).
    pub fn make(&mut self, kind: u8, key: &[u8], val: Val, now: u64) -> Result<Op> {
        let account = || -> Result<[u8; ACCOUNT_ID_LEN]> { key.try_into().map_err(|_| IdentityError::InvalidInput("sync block account")) };
        let named = match (kind, &val) {
            (sync_kind::BLOCK, _) => Some((account()?, None)),
            (sync_kind::UNBLOCK, Val::Undoes(b)) => Some((account()?, Some(*b))),
            (sync_kind::UNBLOCK, _) => return Err(IdentityError::InvalidInput("sync unblock")),
            _ => None,
        };
        let id = self.clock.next(self.device_id)?;
        let key = match named {
            Some((acc, b)) => block_key(&acc, &b.unwrap_or(id)).to_vec(),
            None => key.to_vec(),
        };
        let op = Op { kind, key, id, val };
        let out = self.apply(None, &op, now);
        debug_assert!(out.is_empty());
        for d in self.manifest.clone() {
            if d != self.device_id {
                self.pending.entry(d).or_default().insert((kind, op.key.clone()));
            }
        }
        Ok(op)
    }

    /// The user blocks `account` here: one new `Block` (§4.3).
    pub fn block(&mut self, account: &[u8], val: Val, now: u64) -> Result<Op> {
        self.make(sync_kind::BLOCK, account, val, now)
    }

    /// The user unblocks `account` here: one `Unblock` for each `Block` that stands on this device
    /// (orch, 7808489675 point 2), oldest first. None if none stands.
    pub fn unblock(&mut self, account: &[u8], now: u64) -> Result<Vec<Op>> {
        let live: Vec<OpId> = self.block_state(account).live().copied().collect();
        live.into_iter().map(|b| self.make(sync_kind::UNBLOCK, account, Val::Undoes(b), now)).collect()
    }

    /// Own device `dev` is linked (§2.5): it is in the manifest, and it is marked for every
    /// `Unblock` row here, which it must show it holds before the row may shrink (Q-S19).
    pub fn link_device(&mut self, dev: Dev) {
        self.manifest.insert(dev);
        if dev == self.device_id {
            return;
        }
        let keys: Vec<Vec<u8>> = self.lww.keys().filter(|(k, _)| *k == sync_kind::UNBLOCK).map(|(_, key)| key.clone()).collect();
        self.marks.entry(dev).or_default().extend(keys);
    }

    /// Own device `dev` is linked by this device (E, at the commit point, §2.5): it is in the
    /// manifest, and it gets **no** mark, since it holds exactly this device's kind 6 rows then
    /// (orch, 2026-12-17). Rows stored later mark it as any other own device.
    pub fn link_device_here(&mut self, dev: Dev) {
        self.manifest.insert(dev);
    }

    /// This device (N) at the link's commit point: the `sync_lww` and `sync_gone` rows of the
    /// state transfer from `from` (E). Each `Unblock` row is marked for every other device of the
    /// manifest except E, whose kind 6 rows N now holds exactly (orch, 2026-12-17). The clock
    /// reaches the highest counter among the rows.
    pub fn load_transfer(&mut self, rows: BTreeMap<(u8, Vec<u8>), Row>, gone: BTreeSet<(u8, [u8; SYNC_KEY_HASH_LEN], OpId)>, from: Dev) -> Result<()> {
        let others: Vec<Dev> = self.manifest.iter().copied().filter(|d| *d != self.device_id && *d != from).collect();
        let mut top = self.clock.counter();
        for ((kind, key), row) in rows {
            top = top.max(row.id.counter);
            if kind == sync_kind::UNBLOCK {
                for d in &others {
                    self.marks.entry(*d).or_default().insert(key.clone());
                }
            }
            self.lww.insert((kind, key), row);
        }
        let added: Vec<Vec<u8>> = self.lww.keys().filter(|(k, _)| *k == sync_kind::CONTACT_ADDED).map(|(_, key)| key.clone()).collect();
        self.contacts = added.into_iter().filter(|a| !self.blocked(a)).collect();
        self.clock = SyncClock::new(top)?;
        self.gone.extend(gone);
        self.sweep(0);
        Ok(())
    }

    /// Own device `dev` is revoked: it leaves the manifest for the `revoked` list, and its
    /// `sync_pending` rows, its marks and the repair's memory of it go.
    pub fn revoke_device(&mut self, dev: &Dev) {
        self.manifest.remove(dev);
        self.revoked.insert(*dev);
        self.pending.remove(dev);
        self.marks.remove(dev);
        self.mem.forget(dev);
    }

    // --------------------------------------------------------------------------- applying ops

    /// The newest removal guarding `(kind, key)`, or for a contact's kinds the newest `Block`, if
    /// that is newer (§4.3): its id, and the `sync_gone` row if that is it.
    fn removal_id(&self, kind: u8, key: &[u8]) -> (Option<OpId>, Option<(u8, OpId)>) {
        let (Some(rk), Some(ok)) = (guarded_by(kind), owner_key(kind, key)) else { return (None, None) };
        let mut best = self.lww.get(&(rk, ok.to_vec())).map(|r| r.id);
        if rk == sync_kind::CONTACT_REMOVED {
            best = best.max(self.block_state(ok).cut());
        }
        let mut hit = None;
        let kh = self.hk.key_hash(rk, ok);
        for &(gk, gh, gid) in &self.gone {
            if gk == rk && gh == kh && best.is_none_or(|b| gid > b) {
                best = Some(gid);
                hit = Some((gk, gid));
            }
        }
        (best, hit)
    }

    /// Applies an op that arrived over a session with `session` (`None`: made here). Returns what
    /// to send at once (a removal sent back against `sync_gone`).
    fn apply(&mut self, session: Option<Dev>, op: &Op, now: u64) -> Vec<(Dev, Item)> {
        let mut out = Vec::new();
        let kind = op.kind;
        if let Some(s) = session {
            let man = self.manifest_list();
            let rev: Vec<Dev> = self.revoked.iter().copied().collect();
            if !op_sender_ok(&op.id, &s, &man, &rev) {
                self.ev(now, format!("op kind {kind} dropped: sender"));
                return out;
            }
            if self.clock.observe(op.id.counter).is_err() {
                self.ev(now, format!("op kind {kind} dropped: counter"));
                return out;
            }
        }
        // a Block's key names its own id, an Unblock's the Block it undoes (§4.4)
        if kind == sync_kind::BLOCK || kind == sync_kind::UNBLOCK {
            let fits = match (split_block_key(&op.key), &op.val) {
                (Some((_, named)), Val::Undoes(u)) => kind == sync_kind::UNBLOCK && *u == named,
                (Some((_, named)), _) => kind == sync_kind::BLOCK && named == op.id,
                (None, _) => false,
            };
            if !fits {
                self.ev(now, format!("op kind {kind} dropped: key"));
                return out;
            }
            // a Block or Unblock made here is new: it cannot be gone (orch 7808489675 point 6)
            if let Some(s) = session
                && let Some(o) = self.block_gone(s, op, now)
            {
                return o;
            }
        }
        // a removal guards its key; one held only as sync_gone is sent back (Q-S2, Q-S3, Q-S8)
        if let (Some(rid), hit) = self.removal_id(kind, &op.key)
            && rid > op.id
        {
            self.ev(now, format!("op kind {kind} dropped: removed by a newer op"));
            if let (Some((rk, gid)), Some(s), Some(ok)) = (hit, session, owner_key(kind, &op.key))
                && self.mem.send_back_once(s, rk, ok)
            {
                out.push((s, Item::Op(Op { kind: rk, key: ok.to_vec(), id: gid, val: Val::Opaque(Vec::new()) })));
                self.ev(now, format!("sync_gone hit: removal (kind {rk}) sent back under its stored id"));
            }
            return out;
        }
        // what an op needs: no row if it is missing
        if let (Some(head), Some(ok)) = (needs(kind), owner_key(kind, &op.key))
            && !self.lww.contains_key(&(head, ok.to_vec()))
        {
            self.ev(now, format!("op kind {kind} dropped: no contact or invite (no row)"));
            return out;
        }
        // "it stands" never comes after "it's over" (M5c layouts §4)
        if kind == sync_kind::BLOCKED_BY && op.key.get(WAY_AT) == Some(&1) && self.lww.contains_key(&(kind, ended_key(&op.key))) {
            self.ev(now, "BlockedBy (it stands) dropped: its end is held");
            return out;
        }
        if matches!(kind, sync_kind::CAME | sync_kind::MARK) && self.kept(kind, &op.key).is_none() {
            self.ev(now, format!("op kind {kind} dropped: nothing keeps its account (no row)"));
            return out;
        }
        if kind == sync_kind::AKS_UPDATE {
            self.apply_aks(op, now);
            return out;
        }
        if self.lww.get(&(kind, op.key.clone())).is_some_and(|r| r.id >= op.id) {
            return out;
        }
        let cov = crate::syncrepair::covered(kind);
        let account = split_block_key(&op.key).map(|(a, _)| a.to_vec()).filter(|_| matches!(kind, sync_kind::BLOCK | sync_kind::UNBLOCK));
        let before = account.as_ref().map(|a| self.block_state(a));
        let until = (!cov.is_empty() || kind == sync_kind::UNBLOCK).then(|| now.saturating_add(tombstone_ms()));
        self.lww.insert((kind, op.key.clone()), Row { id: op.id, val: op.val.clone(), until });
        if kind == sync_kind::UNBLOCK {
            // Q-S19: every own other device must show it holds this row before it shrinks
            for d in self.manifest_list() {
                if d != self.device_id {
                    self.marks.entry(d).or_default().insert(op.key.clone());
                }
            }
        }
        // a removal deletes what was before it, and so does the first word of a newer Block (§4.3)
        let after = account.as_ref().map(|a| self.block_state(a));
        let (was, is) = (before.as_ref().is_some_and(BlockState::blocked), after.as_ref().is_some_and(BlockState::blocked));
        let cut = after.and_then(|s| s.cut()).filter(|c| Some(*c) > before.and_then(|s| s.cut()));
        let removal = match &account {
            Some(a) => cut.map(|c| (sync_kind::CONTACT_REMOVED, c, a.clone())),
            None => owner_key(kind, &op.key).filter(|_| !cov.is_empty()).map(|ok| (kind, op.id, ok.to_vec())),
        };
        if let Some((kind, id, ok)) = removal {
            let cov = crate::syncrepair::covered(kind);
            let keys: Vec<(u8, Vec<u8>, OpId)> =
                self.lww.iter().filter(|((k, key), _)| cov.contains(k) && owner_key(*k, key) == Some(&ok[..])).map(|((k, key), r)| (*k, key.clone(), r.id)).collect();
            let rows: Vec<(u8, &[u8], OpId)> = keys.iter().map(|(k, key, id)| (*k, &key[..], *id)).collect();
            let del = removal_deletes(kind, id, &rows);
            for i in del {
                if let Some((k, key, _)) = keys.get(i) {
                    self.lww.remove(&(*k, key.clone()));
                }
            }
            if kind == sync_kind::CONTACT_REMOVED && !self.lww.contains_key(&(sync_kind::CONTACT_ADDED, ok.clone())) {
                self.contacts.remove(&ok);
            }
        }
        match &account {
            Some(a) if is => drop(self.contacts.remove(a)),
            // the block is over: what came during it had no effect, so its rows go, and the repair
            // brings it once more
            Some(a) if was => self.lww.retain(|(k, key), _| !crate::syncrepair::covered(sync_kind::CONTACT_REMOVED).contains(k) || owner_key(*k, key) != Some(&a[..])),
            None if kind == sync_kind::CONTACT_ADDED && !self.blocked(&op.key) => drop(self.contacts.insert(op.key.clone())),
            _ => {}
        }
        if kind == sync_kind::BLOCKED_BY && op.key.get(WAY_AT) == Some(&2) {
            let mut stands = op.key.clone();
            stands[WAY_AT] = 1;
            if self.lww.remove(&(kind, stands)).is_some() {
                self.ev(now, "BlockedBy (it stands) deleted by its end");
            }
        }
        self.sweep(now);
        out
    }

    /// What keeps a `Came` or a `Mark` with this key (M5c layouts §4): its account is a contact, its
    /// removal isn't in `sync_gone` yet, or a `Block` of it is known, by itself or by the `Unblock` that
    /// names it; a `Came` by a key of the link also while a personal link stands.
    pub fn kept(&self, kind: u8, key: &[u8]) -> Option<Kept> {
        let account = key.get(..ACCOUNT_ID_LEN)?;
        let row = |k: u8| self.lww.contains_key(&(k, account.to_vec()));
        if row(sync_kind::CONTACT_ADDED) || row(sync_kind::CONTACT_REMOVED) || self.block_state(account).cut().is_some() {
            return Some(Kept::Account);
        }
        let by_key = kind == sync_kind::CAME && matches!(key.get(WAY_AT), Some(1 | 2));
        (by_key && self.lww.iter().any(|((k, _), r)| *k == sync_kind::INVITE_CREATED && r.val == Val::Personal)).then_some(Kept::Key)
    }

    /// Deletes the `Came` and `Mark` rows that nothing keeps any more, and of those that only their key
    /// keeps all but the newest `came_kept_max`, by time and then by key. None leaves a `sync_gone` row.
    fn sweep(&mut self, now: u64) {
        let rows: Vec<(u8, Vec<u8>)> = self.lww.range((sync_kind::CAME, Vec::new())..(sync_kind::ANSWERED, Vec::new())).map(|(k, _)| k.clone()).collect();
        let mut only_key: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        for (kind, key) in rows {
            match self.kept(kind, &key) {
                Some(Kept::Account) => {}
                Some(Kept::Key) => only_key.push((key.get(ACCOUNT_ID_LEN..WAY_AT).unwrap_or_default().to_vec(), key)),
                None => {
                    self.ev(now, format!("kind {kind} row: nothing keeps its account any more, deleted"));
                    self.lww.remove(&(kind, key));
                }
            }
        }
        only_key.sort_unstable();
        only_key.truncate(only_key.len().saturating_sub(self.came_kept_max));
        for (_, key) in only_key {
            self.lww.remove(&(sync_kind::CAME, key));
        }
    }

    /// Kind 7: the set that wins by §4.3 (makers in the manifest, the version pair, then the lower
    /// BLAKE3 of the public encoding); the counter is not used. A set whose maker the current own
    /// manifest lists as revoked is refused, with or without a stored row (Q-6d-3). Whatever is
    /// refused here, the clock has already moved (§4.2).
    fn apply_aks(&mut self, op: &Op, now: u64) {
        let Val::Aks { manifest_version, aks_version, set } = &op.val else { return };
        if op.key != self.account_id {
            return;
        }
        // orch's ruling on Q-6d-3: a revoked maker's set is refused, whether a row is stored or not
        if self.revoked.contains(&op.id.device_id) {
            self.ev(now, "AksUpdate refused: its maker is revoked");
            return;
        }
        let key = (sync_kind::AKS_UPDATE, op.key.clone());
        if let Some(cur) = self.lww.get(&key) {
            let Val::Aks { manifest_version: cm, aks_version: ca, set: cs } = &cur.val else { return };
            let wins = match aks_order(((*cm, *ca), cur.id.device_id), ((*manifest_version, *aks_version), op.id.device_id), &self.manifest_list()) {
                AksOrder::Wins => true,
                AksOrder::Loses => false,
                AksOrder::Tie => cur.id.device_id != op.id.device_id && ct_less(&hash(set), &hash(cs)),
            };
            if !wins {
                return;
            }
            self.ev(now, format!("own address key set replaced: ({manifest_version}, {aks_version})"));
        }
        self.lww.insert(key, Row { id: op.id, val: op.val.clone(), until: None });
    }

    /// A `Block` or `Unblock` from `session` whose pair is in `sync_gone` (§4.3; Q-S17, Q-S18,
    /// Q-S20): `None` if it is not. Otherwise the op is dropped, whatever its id. For a `Block`
    /// whose `Unblock` is gone, that `Unblock` is sent back under its stored id once per round, and
    /// the `Block` is kept as a gone kind 5 row if there is none (a lone `Unblock` left none).
    fn block_gone(&mut self, session: Dev, op: &Op, now: u64) -> Option<Vec<(Dev, Item)>> {
        let named = split_block_key(&op.key)?.1;
        let gone = |k: u8| {
            let h = self.hk.key_hash(k, &op.key);
            self.gone.iter().filter(|(gk, gh, _)| *gk == k && *gh == h).map(|g| g.2).min()
        };
        let g6 = gone(sync_kind::UNBLOCK);
        let g5 = gone(sync_kind::BLOCK);
        if g6.is_none() && (if op.kind == sync_kind::BLOCK { g5 } else { None }).is_none() {
            return None;
        }
        self.ev(now, format!("op kind {} dropped: its pair is in sync_gone", op.kind));
        if op.kind == sync_kind::BLOCK && g6.is_some() && g5.is_none() {
            // Q-S20 as changed (orch, 2026-12-17): kept as a gone kind 5 row, so the kind 5
            // digests agree with a device that held the pair
            self.gone.insert((sync_kind::BLOCK, self.hk.key_hash(sync_kind::BLOCK, &op.key), op.id));
            self.ev(now, "Block for a gone Unblock stored as a gone kind 5 row");
        }
        let mut out = Vec::new();
        if let Some(gid) = g6.filter(|_| op.kind == sync_kind::BLOCK) {
            if self.mem.send_back_once(session, sync_kind::UNBLOCK, &op.key) {
                out.push((session, Item::Op(Op { kind: sync_kind::UNBLOCK, key: op.key.clone(), id: gid, val: Val::Undoes(named) })));
                self.ev(now, "sync_gone hit: Unblock sent back under its stored id");
            } else {
                self.ev(now, "sync_gone hit: Unblock already sent back this round");
            }
        }
        Some(out)
    }

    /// The stored `Block` and `Unblock` rows of `account` (§4.3, block state).
    pub fn block_state(&self, account: &[u8]) -> BlockState {
        let mut st = BlockState::default();
        for ((k, key), r) in self.lww.range((sync_kind::BLOCK, Vec::new())..(sync_kind::AKS_UPDATE, Vec::new())) {
            let Some(named) = split_block_key(key).filter(|(a, _)| a[..] == *account).map(|(_, n)| n) else { continue };
            match (*k, &r.val) {
                (sync_kind::BLOCK, _) => st.on_block(r.id),
                (sync_kind::UNBLOCK, Val::Undoes(_)) => st.on_unblock(r.id, named),
                _ => {}
            }
        }
        st
    }

    /// Whether `account` is blocked here (§4.3, block state).
    pub fn blocked(&self, account: &[u8]) -> bool {
        self.block_state(account).blocked()
    }

    // ------------------------------------------------------------------------------ shrinking

    /// The clock moves on: removals older than `SYNC_TOMBSTONE` shrink to `sync_gone`, and the
    /// digests due at the end of the hour go to the peers a link is up to.
    pub fn tick(&mut self, now: u64) -> Result<Vec<(Dev, Item)>> {
        let old: Vec<(u8, Vec<u8>, OpId)> = self.lww.iter().filter(|(_, r)| r.until.is_some_and(|u| now >= u)).map(|((k, key), r)| (*k, key.clone(), r.id)).collect();
        for (k, key, id) in old {
            if k == sync_kind::UNBLOCK {
                // Q-S19: not while a current own device is still marked for it; the Block it
                // names goes with it, if it came (Q-S20)
                if self.marks.iter().any(|(d, m)| self.manifest.contains(d) && m.contains(&key)) {
                    continue;
                }
                if let Some(b) = self.lww.remove(&(sync_kind::BLOCK, key.clone())) {
                    self.gone.insert((sync_kind::BLOCK, self.hk.key_hash(sync_kind::BLOCK, &key), b.id));
                }
            }
            self.gone.insert((k, self.hk.key_hash(k, &key), id));
            self.lww.remove(&(k, key));
            self.ev(now, format!("kind {k} row older than SYNC_TOMBSTONE shrunk to sync_gone"));
        }
        self.sweep(now);
        let links = self.links.clone();
        let mut out = Vec::new();
        for peer in self.mem.take_due(now, |p| links.contains_key(p)) {
            out.extend(self.try_digest(peer, now)?);
        }
        Ok(out)
    }

    // ------------------------------------------------------------------- entries and digests

    /// One kind's entries in order, each with its key (`None` for a `sync_gone` row).
    pub fn entries(&self, kind: u8) -> Result<(Vec<ListEntry>, EntrySources)> {
        let mut src = EntrySources::new();
        let mut list = Vec::new();
        for ((k, key), r) in self.lww.range((kind, Vec::new())..) {
            if *k != kind {
                break;
            }
            let e = if kind == sync_kind::AKS_UPDATE {
                let Val::Aks { manifest_version, aks_version, .. } = r.val else { return Err(IdentityError::Corrupt("kind 7 row")) };
                aks_entry(&self.hk, &self.account_id, manifest_version, aks_version, r.id.device_id)?
            } else {
                lww_entry(&self.hk, kind, key, r.id)?
            };
            src.insert(e.to_bytes(), Some(key.clone()));
            list.push(e);
        }
        for &(k, kh, id) in &self.gone {
            if k == kind {
                let e = gone_entry(k, kh, id)?;
                src.entry(e.to_bytes()).or_insert(None);
                list.push(e);
            }
        }
        Ok((kind_entries(kind, list)?, src))
    }

    pub fn digests(&self) -> Result<SyncDigest> {
        build_digest(|k| Ok(self.entries(k)?.0))
    }

    // -------------------------------------------------------------------------------- sending

    fn rebuild(&self, kind: u8, key: &[u8]) -> Option<Item> {
        self.lww.get(&(kind, key.to_vec())).map(|r| Item::Op(Op { kind, key: key.to_vec(), id: r.id, val: r.val.clone() }))
    }

    fn header_op(&self, body: SyncBody) -> Result<Option<Item>> {
        let Some(id) = repair_op_id(&self.clock, self.device_id) else { return Ok(None) };
        Ok(Some(Item::Bytes(SyncOp { id, body }.encode()?.to_vec())))
    }

    /// A link to `peer` comes up: the waiting ops leave, in ascending kind order then by key (a
    /// row whose key has no `sync_lww` row any more is dropped without a send), then the digest.
    pub fn link_up(&mut self, peer: Dev, now: u64) -> Result<Vec<(Dev, Item)>> {
        self.links.insert(peer, now);
        let mut out = Vec::new();
        for (kind, key) in self.pending.remove(&peer).unwrap_or_default() {
            if let Some(it) = self.rebuild(kind, &key) {
                out.push((peer, it));
            }
        }
        out.extend(self.try_digest(peer, now)?);
        Ok(out)
    }

    pub fn link_down(&mut self, peer: &Dev) {
        self.links.remove(peer);
    }

    /// The daily trigger, offline past `BUNDLE_MAX_LIFETIME` or a restore: the stops clear (Q-S4),
    /// and a digest goes to every peer a link is up to, within the pace.
    pub fn trigger(&mut self, now: u64) -> Result<Vec<(Dev, Item)>> {
        self.mem.clear_stops();
        let mut out = Vec::new();
        for peer in self.links.keys().copied().collect::<Vec<_>>() {
            out.extend(self.try_digest(peer, now)?);
        }
        Ok(out)
    }

    fn try_digest(&mut self, peer: Dev, now: u64) -> Result<Vec<(Dev, Item)>> {
        if self.clock.counter() == 0 {
            return Ok(Vec::new());
        }
        if !self.mem.start_digest(peer, now) {
            self.ev(now, "digest suppressed; one goes at the end of the hour");
            return Ok(Vec::new());
        }
        let d = self.digests()?;
        Ok(self.header_op(SyncBody::SyncDigest(d))?.map(|it| (peer, it)).into_iter().collect())
    }

    /// Q-S11: a side that sees kind 7 differ re-sends its own set once in that round.
    fn resend_aks(&mut self, peer: Dev, now: u64) -> Vec<(Dev, Item)> {
        let key = self.account_id.to_vec();
        if !self.lww.contains_key(&(sync_kind::AKS_UPDATE, key.clone())) || !self.mem.aks_once(peer) {
            return Vec::new();
        }
        self.ev(now, "kind 7 differs: own set re-sent once this round");
        self.rebuild(sync_kind::AKS_UPDATE, &key).map(|it| (peer, it)).into_iter().collect()
    }

    fn send_list(&mut self, peer: Dev, kind: u8, own: [u8; 16], theirs: [u8; 16], now: u64) -> Result<Vec<(Dev, Item)>> {
        if !self.links.contains_key(&peer) {
            return Ok(Vec::new());
        }
        match self.mem.take_list(peer, kind, own, theirs, now) {
            ListGate::Send => {}
            ListGate::Paced => {
                self.ev(now, format!("list kind {kind} not sent: one went within the hour"));
                return Ok(Vec::new());
            }
            ListGate::Stopped => {
                self.ev(now, format!("list kind {kind} not sent: the last exchange changed nothing"));
                return Ok(Vec::new());
            }
        }
        let mut out = Vec::new();
        for l in build_lists(kind, self.entries(kind)?.0)? {
            if let Some(it) = self.header_op(SyncBody::SyncList(l))? {
                out.push((peer, it));
            }
        }
        Ok(out)
    }

    // ------------------------------------------------------------------------------ receiving

    /// Something arrived from `peer`, over a session with that own device.
    pub fn recv(&mut self, peer: Dev, item: &Item, now: u64) -> Result<Vec<(Dev, Item)>> {
        let bytes = match item {
            Item::Op(op) => return Ok(self.apply(Some(peer), op, now)),
            Item::Bytes(b) => b,
        };
        let Ok(op) = SyncOp::decode(bytes) else {
            self.ev(now, "message dropped: parse");
            return Ok(Vec::new());
        };
        if !sender_ok(&op.id, &peer, &self.manifest_list()) {
            self.ev(now, "header dropped: session device or header device");
            return Ok(Vec::new());
        }
        if self.clock.observe(op.id.counter).is_err() {
            self.ev(now, "header dropped: counter");
            return Ok(Vec::new());
        }
        match op.body {
            SyncBody::SyncDigest(theirs) => {
                self.mem.digest_received(peer);
                let own = self.digests()?;
                // Q-S19: the peer holds every Unblock row this device holds
                if own.get(sync_kind::UNBLOCK).is_some() && own.get(sync_kind::UNBLOCK) == theirs.get(sync_kind::UNBLOCK) {
                    self.marks.remove(&peer);
                }
                let mut out = Vec::new();
                for ((k, a), b) in DIGEST_KINDS.iter().zip(own.digests.iter()).zip(theirs.digests.iter()) {
                    if a != b {
                        if *k == sync_kind::AKS_UPDATE {
                            out.extend(self.resend_aks(peer, now));
                        }
                        out.extend(self.send_list(peer, *k, *a, *b, now)?);
                    }
                }
                Ok(out)
            }
            SyncBody::SyncList(l) => match self.mem.add_page(peer, l) {
                None => Ok(Vec::new()),
                Some(Err(e)) => {
                    self.ev(now, format!("list dropped: {e:?}"));
                    Ok(Vec::new())
                }
                Some(Ok((kind, theirs))) => self.compare_list(peer, kind, &theirs, now),
            },
            _ => Ok(Vec::new()),
        }
    }

    fn compare_list(&mut self, peer: Dev, kind: u8, theirs: &[ListEntry], now: u64) -> Result<Vec<(Dev, Item)>> {
        let (own, src) = self.entries(kind)?;
        let c = compare(kind, &own, theirs, &self.manifest_list());
        let mut out = Vec::new();
        for e in &c.resend {
            match src.get(&e.to_bytes()) {
                Some(Some(_)) if kind == sync_kind::AKS_UPDATE => out.extend(self.resend_aks(peer, now)),
                Some(Some(key)) => {
                    if let Some(it) = self.rebuild(kind, key) {
                        out.push((peer, it));
                    }
                }
                _ => self.ev(now, format!("kind {kind}: a sync_gone entry cannot be rebuilt, skipped")),
            }
        }
        if c.more {
            self.mem.cut(peer, now);
            self.ev(now, format!("kind {kind}: re-sends cut; a digest goes at the end of the hour"));
        }
        if c.they_hold_newer {
            out.extend(self.send_list(peer, kind, kind_digest(kind, &own), kind_digest(kind, theirs), now)?);
        }
        Ok(out)
    }
}
