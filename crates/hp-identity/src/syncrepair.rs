//! Lost sync ops (M5a §4.4), pure: the keyed `key_hash`, one kind's entries and digest, the
//! `SyncList` pages, which ops to re-send when two own devices compare, and how often a device may
//! send a digest or a list. Reading the entries from `sync_lww` and `sync_gone`, rebuilding the ops
//! and sending them is the node's (step 6).
//!
//! The design (issue #1, orch's rulings of 2026-12-16):
//! - each own device sends each other own device a `SyncDigest` when a session with it comes up,
//!   once a day, and after being offline longer than `BUNDLE_MAX_LIFETIME` or after a restore, at
//!   most once per `SYNC_DIGEST_GAP` per peer whatever triggered it;
//! - for each kind whose digest differs, the receiver answers with its `SyncList` of that kind,
//!   at most one round per kind per peer per `SYNC_DIGEST_GAP`;
//! - the side that holds a greater entry for a key hash, or one the other lacks, re-sends that op,
//!   rebuilt from the state at its key **with its original id** (never minted again), at most
//!   `SYNC_RESEND_MAX` per round; when two keys of one kind share a key hash on either side, the
//!   side that notices sends all of its ops under that hash;
//! - kind 7 (`AksUpdate`) compares by `(manifest_version, aks_version)` as `aks_order` does, not
//!   by the counter; equal pairs from different makers count as greater on both sides, since only
//!   the sets' bytes decide between them (`aks_wins`).
//!
//! Nothing here decides what a device applies: a re-sent op goes through the normal receive rules
//! (sender, clock, last writer wins), so a re-sent op that is no longer newest changes nothing.

use std::collections::{BTreeMap, BTreeSet};

use hp_crypto::labels::{SYNC_DIGEST, SYNC_KEY_HASH};
use hp_crypto::{derive_key, keyed_hash, SecretBytes};
use hp_wire::consts::{ACCOUNT_ID_LEN, DEVICE_ID_LEN, MAILBOXES_MAX, SYNC_DIGEST_GAP, SYNC_DIGEST_LEN, SYNC_KEY_HASH_LEN, SYNC_LIST_MAILBOX_AFTER, SYNC_RESEND_MAX};
use hp_wire::devrecord::MailboxOwn;
use hp_wire::sync::{in_digest, list_entries_max, sync_kind, ListEntry, ListStamp, OpId, SyncDigest, SyncList, DIGEST_KINDS};
use hp_wire::SecretKey32;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::error::{IdentityError, Result};
use crate::sync::{AksOrder, SyncClock};

/// The account's key for `key_hash` (§4.4): `derive_key(SYNC_KEY_HASH, root_seed)`, the same on
/// every own device. Made when `root_seed` is at hand (creation, linking, restore) and stored
/// sealed in `account.sync_hash_key_sealed`. It keeps a copied disk or a locked device from
/// showing which keys (a removed contact, a revoked link) a hash stands for; someone who opens
/// the vault can still test a known key, as the running device must.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct SyncHashKey(SecretBytes<32>);

impl SyncHashKey {
    pub fn derive(root_seed: &SecretBytes<32>) -> Self {
        Self(derive_key(&SYNC_KEY_HASH, root_seed.expose_secret()))
    }

    /// From the unsealed column.
    pub fn from_secret(key: SecretBytes<32>) -> Self {
        Self(key)
    }

    /// The bytes to seal.
    pub fn expose_secret(&self) -> &[u8; 32] {
        self.0.expose_secret()
    }

    /// `BLAKE3-keyed(sync_hash_key, kind ‖ key)[..8]`. With the kind inside, one key has
    /// unrelated hashes in different kinds.
    pub fn key_hash(&self, kind: u8, key: &[u8]) -> [u8; SYNC_KEY_HASH_LEN] {
        let mut m = Vec::with_capacity(1 + key.len());
        m.push(kind);
        m.extend_from_slice(key);
        let h = keyed_hash(&self.0, &m);
        let mut out = [0u8; SYNC_KEY_HASH_LEN];
        out.copy_from_slice(&h[..SYNC_KEY_HASH_LEN]);
        out
    }
}

/// The entry of one `sync_lww` row of a kind other than `AksUpdate`: its key's hash and its op id.
pub fn lww_entry(hk: &SyncHashKey, kind: u8, key: &[u8], id: OpId) -> Result<ListEntry> {
    if !in_digest(kind) || kind == sync_kind::AKS_UPDATE {
        return Err(IdentityError::InvalidInput("sync digest kind"));
    }
    if key.is_empty() {
        return Err(IdentityError::InvalidInput("sync key"));
    }
    entry(hk.key_hash(kind, key), ListStamp::Counter(id.counter), id.device_id, kind)
}

/// The `AksUpdate` entry: the own account's key hash, the stored set's
/// `(manifest_version, aks_version)` and the device that made it (orch's ruling 2).
pub fn aks_entry(hk: &SyncHashKey, own_account: &[u8; ACCOUNT_ID_LEN], manifest_version: u64, aks_version: u64, maker: [u8; DEVICE_ID_LEN]) -> Result<ListEntry> {
    let kind = sync_kind::AKS_UPDATE;
    entry(hk.key_hash(kind, own_account), ListStamp::Aks { manifest_version, aks_version }, maker, kind)
}

/// The kinds a `sync_gone` row may hold: the deletions `ContactRemoved` and `InviteRevoked`, and a
/// `Block` with its `Unblock`, or a lone `Unblock` (§4.3; orch, 7808670964).
pub const GONE_KINDS: [u8; 4] = [sync_kind::CONTACT_REMOVED, sync_kind::BLOCK, sync_kind::UNBLOCK, sync_kind::INVITE_REVOKED];

/// The entry of one `sync_gone` row: a shrunk row, as it was before it shrank.
pub fn gone_entry(kind: u8, key_hash: [u8; SYNC_KEY_HASH_LEN], id: OpId) -> Result<ListEntry> {
    if !GONE_KINDS.contains(&kind) {
        return Err(IdentityError::InvalidInput("sync gone kind"));
    }
    entry(key_hash, ListStamp::Counter(id.counter), id.device_id, kind)
}

fn entry(key_hash: [u8; SYNC_KEY_HASH_LEN], stamp: ListStamp, device_id: [u8; DEVICE_ID_LEN], kind: u8) -> Result<ListEntry> {
    let e = ListEntry { key_hash, stamp, device_id };
    check_entry(kind, &e)?;
    Ok(e)
}

/// The wire's rules for one entry of `kind`, checked by encoding a one-entry list.
fn check_entry(kind: u8, e: &ListEntry) -> Result<()> {
    SyncList { kind, page: 0, pages: 1, entries: vec![*e] }.encode()?;
    Ok(())
}

/// One kind's entries in the order of the digest and the list: ascending bytes, an exact repeat
/// kept once. Every entry must fit the kind (the stamp, the ranges).
pub fn kind_entries(kind: u8, mut entries: Vec<ListEntry>) -> Result<Vec<ListEntry>> {
    if !in_digest(kind) {
        return Err(IdentityError::InvalidInput("sync digest kind"));
    }
    for e in &entries {
        check_entry(kind, e)?;
    }
    entries.sort_by_key(ListEntry::to_bytes);
    entries.dedup();
    // one key (the own account): two different entries would be a corrupt store
    if kind == sync_kind::AKS_UPDATE && entries.len() > 1 {
        return Err(IdentityError::Corrupt("more than one address key set entry"));
    }
    Ok(entries)
}

/// `derive_key(SYNC_DIGEST, kind ‖ entries)[..16]` over entries in [`kind_entries`] order.
pub fn kind_digest(kind: u8, sorted: &[ListEntry]) -> [u8; SYNC_DIGEST_LEN] {
    let mut m = Vec::with_capacity(1 + sorted.len() * 40);
    m.push(kind);
    for e in sorted {
        e.put(&mut m);
    }
    let d = derive_key::<SYNC_DIGEST_LEN>(&SYNC_DIGEST, &m);
    *d.expose_secret()
}

/// The digest of every kind of `DIGEST_KINDS`, from each kind's entries as `entries_of` gives
/// them (any order).
pub fn build_digest(mut entries_of: impl FnMut(u8) -> Result<Vec<ListEntry>>) -> Result<SyncDigest> {
    let mut digests = [[0u8; SYNC_DIGEST_LEN]; DIGEST_KINDS.len()];
    for (k, d) in DIGEST_KINDS.iter().zip(digests.iter_mut()) {
        *d = kind_digest(*k, &kind_entries(*k, entries_of(*k)?)?);
    }
    Ok(SyncDigest { digests })
}

/// The kinds whose digests differ: the receiver of `theirs` answers with its list of each.
pub fn kinds_to_list(ours: &SyncDigest, theirs: &SyncDigest) -> Vec<u8> {
    DIGEST_KINDS.iter().zip(ours.digests.iter().zip(theirs.digests.iter())).filter(|(_, (a, b))| a != b).map(|(k, _)| *k).collect()
}

/// One kind's entries cut into `SyncList` pages: every page full but the last, one empty page
/// for no entries. More than 255 pages is refused.
pub fn build_lists(kind: u8, entries: Vec<ListEntry>) -> Result<Vec<SyncList>> {
    let entries = kind_entries(kind, entries)?;
    let per = list_entries_max(kind);
    let chunks: Vec<Vec<ListEntry>> = if entries.is_empty() { vec![Vec::new()] } else { entries.chunks(per).map(<[ListEntry]>::to_vec).collect() };
    let pages = u8::try_from(chunks.len()).map_err(|_| IdentityError::InvalidInput("sync list pages"))?;
    let lists: Vec<SyncList> = chunks.into_iter().enumerate().map(|(i, entries)| SyncList { kind, page: i as u8, pages, entries }).collect();
    for l in &lists {
        l.encode()?;
    }
    Ok(lists)
}

/// The peer's whole list of one kind from its pages, which may arrive in any order: every page
/// exactly once, all of `kind` and of one `pages`, and the entries strictly ascending across the
/// pages too. Each page was already checked by the parser.
pub fn join_pages(kind: u8, pages: &[SyncList]) -> Result<Vec<ListEntry>> {
    let n = pages.first().map(|p| p.pages).ok_or(IdentityError::InvalidInput("sync list pages"))?;
    if pages.len() != usize::from(n) || pages.iter().any(|p| p.kind != kind || p.pages != n) {
        return Err(IdentityError::InvalidInput("sync list pages"));
    }
    let mut by_page: BTreeMap<u8, &SyncList> = BTreeMap::new();
    for p in pages {
        if by_page.insert(p.page, p).is_some() {
            return Err(IdentityError::InvalidInput("sync list pages"));
        }
    }
    let mut out: Vec<ListEntry> = Vec::new();
    for p in by_page.values() {
        for e in &p.entries {
            if out.last().is_some_and(|l| l.to_bytes() >= e.to_bytes()) {
                return Err(IdentityError::InvalidInput("sync list order"));
            }
            check_entry(kind, e)?;
            out.push(*e);
        }
    }
    Ok(out)
}

/// What a comparison of one kind's lists found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListCompare {
    /// Our entries whose ops to re-send, rebuilt with their stored ids, ascending, at most
    /// `SYNC_RESEND_MAX`.
    pub resend: Vec<ListEntry>,
    /// More were due than `SYNC_RESEND_MAX`; the rest wait for a later round.
    pub more: bool,
    /// The peer holds an entry greater than ours, or one we lack: send it our list of this kind
    /// (within the pace) so that it re-sends.
    pub they_hold_newer: bool,
}

/// Whether entry `a` is greater than `b` of the same key hash. For every kind but `AksUpdate` the
/// op order, `(counter, device_id)`. For `AksUpdate` the rule of `sync::aks_order` on the version
/// pair (§4.3; orch's ruling 1): a set made by a device not in the current own manifest is never
/// greater, and loses to any set from a current device; otherwise the greater
/// `(manifest_version, aks_version)`. On equal pairs the sets' bytes decide (the lower BLAKE3,
/// `sync::aks_wins`; orch's tie rule), and a list carries no set bytes: entries of different
/// makers may stand for different sets, so each counts as greater than the other and both sides
/// re-send their op, which the receiver ranks by the bytes (one extra op per round, once: then
/// both hold the winner's op). One maker's entries stand for one op: neither is greater.
pub fn entry_greater(kind: u8, a: &ListEntry, b: &ListEntry, own_devices: &[[u8; DEVICE_ID_LEN]]) -> bool {
    match (kind == sync_kind::AKS_UPDATE, a.stamp, b.stamp) {
        (true, ListStamp::Aks { manifest_version: am, aks_version: av }, ListStamp::Aks { manifest_version: bm, aks_version: bv }) => {
            match crate::sync::aks_order(((bm, bv), b.device_id), ((am, av), a.device_id), own_devices) {
                AksOrder::Wins => true,
                AksOrder::Loses => false,
                AksOrder::Tie => a.device_id != b.device_id,
            }
        }
        (false, ListStamp::Counter(ac), ListStamp::Counter(bc)) => (ac, a.device_id) > (bc, b.device_id),
        // a stamp that does not fit the kind is never greater (the parser refuses one anyway)
        _ => false,
    }
}

/// Compares our entries of one kind with the peer's (both in [`kind_entries`] order) and says
/// which of our ops to re-send.
///
/// Per key hash: if either side holds more than one entry under it (two keys share the hash),
/// we re-send all of ours under it that the peer does not hold, and mark that the peer holds
/// newer if it holds one we do not. Otherwise we re-send ours if the peer has none or ours is
/// greater ([`entry_greater`]), and mark that the peer holds newer if we have none or theirs is
/// greater.
pub fn compare(kind: u8, ours: &[ListEntry], theirs: &[ListEntry], own_devices: &[[u8; DEVICE_ID_LEN]]) -> ListCompare {
    let group = |l: &[ListEntry]| {
        let mut m: BTreeMap<[u8; SYNC_KEY_HASH_LEN], Vec<ListEntry>> = BTreeMap::new();
        for e in l {
            m.entry(e.key_hash).or_default().push(*e);
        }
        m
    };
    let (o, t) = (group(ours), group(theirs));
    let hashes: BTreeSet<[u8; SYNC_KEY_HASH_LEN]> = o.keys().chain(t.keys()).copied().collect();
    let mut resend: Vec<ListEntry> = Vec::new();
    let mut they_hold_newer = false;
    let none: Vec<ListEntry> = Vec::new();
    for h in hashes {
        let mine = o.get(&h).unwrap_or(&none);
        let peer = t.get(&h).unwrap_or(&none);
        match (mine.as_slice(), peer.as_slice()) {
            ([a], [b]) => {
                if entry_greater(kind, a, b, own_devices) {
                    resend.push(*a);
                } else if entry_greater(kind, b, a, own_devices) {
                    they_hold_newer = true;
                }
            }
            ([a], []) => resend.push(*a),
            ([], [_]) => they_hold_newer = true,
            _ => {
                // a key hash shared by two keys: whoever notices sends all of its ops in full
                resend.extend(mine.iter().filter(|e| !peer.contains(e)));
                they_hold_newer |= peer.iter().any(|e| !mine.contains(e));
            }
        }
    }
    resend.sort_by_key(ListEntry::to_bytes);
    let more = resend.len() > SYNC_RESEND_MAX;
    resend.truncate(SYNC_RESEND_MAX);
    ListCompare { resend, more, they_hold_newer }
}

/// The id in a `SyncDigest` or `SyncList` header: this device's id and its clock as it stands, not
/// advanced. `None` while the clock is 0: such a device has made and seen no op, so it has
/// nothing to repair, and a counter of 0 is refused by every parser.
pub fn repair_op_id(clock: &SyncClock, device_id: [u8; DEVICE_ID_LEN]) -> Option<OpId> {
    (clock.counter() >= 1).then_some(OpId { counter: clock.counter(), device_id })
}

/// When this device last sent a digest to each own peer device, and a list of each kind; kept in
/// memory. At most one digest per peer per `SYNC_DIGEST_GAP`, whatever triggered it, and at most
/// one list round per kind per peer per `SYNC_DIGEST_GAP` (§4.4). A clock that went back by no
/// more than `PREKEY_FUTURE_SKEW` counts as no time passed; a time kept more than that ahead of
/// the clock (it ran fast) counts as due now ([`crate::due::due`], Stand-in's review of 6b,
/// point 2).
#[derive(Clone, Debug, Default)]
pub struct RepairPace {
    digest: BTreeMap<[u8; DEVICE_ID_LEN], u64>,
    list: BTreeMap<([u8; DEVICE_ID_LEN], u8), u64>,
}

fn gap_ms() -> u64 {
    SYNC_DIGEST_GAP.as_millis() as u64
}

fn may(last: Option<&u64>, now_ms: u64) -> bool {
    last.is_none_or(|&l| crate::due::due(l, gap_ms(), now_ms))
}

impl RepairPace {
    /// Whether a digest may go to `peer` now; if so, it counts as sent.
    pub fn take_digest(&mut self, peer: [u8; DEVICE_ID_LEN], now_ms: u64) -> bool {
        if !may(self.digest.get(&peer), now_ms) {
            return false;
        }
        self.digest.insert(peer, now_ms);
        true
    }

    /// Whether a list round of `kind` may go to `peer` now; if so, it counts as sent.
    pub fn take_list(&mut self, peer: [u8; DEVICE_ID_LEN], kind: u8, now_ms: u64) -> bool {
        if !in_digest(kind) || !may(self.list.get(&(peer, kind)), now_ms) {
            return false;
        }
        self.list.insert((peer, kind), now_ms);
        true
    }

    /// Forgets a revoked device.
    pub fn forget(&mut self, peer: &[u8; DEVICE_ID_LEN]) {
        self.digest.remove(peer);
        self.list.retain(|(p, _), _| p != peer);
    }
}

// --------------------------------------------------------------------- applying ops (§4.4)

/// The contact's `account_id` or the `invite_tag` that a key of `kind` belongs to: the first 32 B
/// of a key of kinds 1 to 4 and 25, the first 8 B of kinds 8 to 11; `None` for other kinds or a key
/// too short.
pub fn owner_key(kind: u8, key: &[u8]) -> Option<&[u8]> {
    use sync_kind::*;
    match kind {
        CONTACT_ADDED | CONTACT_PREKEY | CONTACT_UPDATE | CONTACT_REMOVED | ANSWERED => key.get(..ACCOUNT_ID_LEN),
        INVITE_CREATED | INVITE_CHANGED | INVITE_PREKEY | INVITE_REVOKED => key.get(..hp_wire::consts::TAG_LEN),
        _ => None,
    }
}

/// The kind whose row an op of `kind` needs for its owner key (§4.4, "What an op needs"):
/// `ContactAdded` for kinds 2, 3 and 25, `InviteCreated` for kinds 9 and 10. An op dropped for a
/// missing row leaves **no** `sync_lww` row, so the digests differ and the repair brings it again.
/// Kinds 5 and 6 need none: a block can name a requester who is not a contact. What `Came`
/// and `Mark` need isn't one row ([`crate::blockstore`]).
pub fn needs(kind: u8) -> Option<u8> {
    use sync_kind::*;
    match kind {
        CONTACT_PREKEY | CONTACT_UPDATE | ANSWERED => Some(CONTACT_ADDED),
        INVITE_CHANGED | INVITE_PREKEY => Some(INVITE_CREATED),
        _ => None,
    }
}

/// The removal that guards an op of `kind` (§4.4, "A removal guards its key"): `ContactRemoved`
/// for kinds 1 to 3 and 25, `InviteRevoked` for kinds 8 to 10. Such an op is dropped when that key's
/// newest removal, in `sync_lww` or `sync_gone`, has a greater op id. A `Came` and a `Mark` have none:
/// the key by which somebody came has to die with a block, also if they were removed before it.
pub fn guarded_by(kind: u8) -> Option<u8> {
    use sync_kind::*;
    match kind {
        CONTACT_ADDED | CONTACT_PREKEY | CONTACT_UPDATE | ANSWERED => Some(CONTACT_REMOVED),
        INVITE_CREATED | INVITE_CHANGED | INVITE_PREKEY => Some(INVITE_REVOKED),
        _ => None,
    }
}

/// The kinds a removal covers, the head first (Q-S1 and the orphan rule): an applied
/// `ContactRemoved` deletes that account's rows of kinds 1 to 3 and 25 with a lower op id, and then, if
/// no kind 1 row is left, its other ones whatever their ids; `InviteRevoked` likewise with
/// 8 checked and 9 and 10 deleted. Empty for other kinds.
pub fn covered(removal: u8) -> &'static [u8] {
    use sync_kind::*;
    match removal {
        CONTACT_REMOVED => &[CONTACT_ADDED, CONTACT_PREKEY, CONTACT_UPDATE, ANSWERED],
        INVITE_REVOKED => &[INVITE_CREATED, INVITE_CHANGED, INVITE_PREKEY],
        _ => &[],
    }
}

/// Which `sync_lww` rows an applied removal deletes (Q-S1 and the orphan rule, §4.4). `rows` are
/// the stored rows `(kind, key, id)` whose owner key is the removal's; the answer is the indexes
/// of `rows` to delete: first those of a covered kind with a lower id than `removal_id`, then, if
/// no row of the head kind (1 or 8) is left, the rest of the covered kinds whatever their ids.
pub fn removal_deletes(removal: u8, removal_id: OpId, rows: &[(u8, &[u8], OpId)]) -> Vec<usize> {
    let cov = covered(removal);
    let Some((&head, tail)) = cov.split_first() else { return Vec::new() };
    let mut del: Vec<usize> = rows.iter().enumerate().filter(|(_, (k, _, id))| cov.contains(k) && *id < removal_id).map(|(i, _)| i).collect();
    let head_left = rows.iter().enumerate().any(|(i, (k, _, _))| *k == head && !del.contains(&i));
    if !head_left {
        let more: Vec<usize> = rows.iter().enumerate().filter(|(i, (k, _, _))| tail.contains(k) && !del.contains(i)).map(|(i, _)| i).collect();
        del.extend(more);
        del.sort_unstable();
    }
    del
}

/// The `MailboxChoice` body rebuilt for a released slot (orch 7788362695, 7788431187): a kind 15
/// `sync_lww` row whose slot has no `mailbox_own` row was released. State 3, the account and the
/// key all zeros (the held key has no slot, so it cannot be named; the receiver moves the key of
/// its own row for that slot), `asked_ms` and `listen_until_epoch` zero.
pub fn released_mailbox_choice(slot: u8) -> Result<MailboxOwn> {
    if u32::from(slot) >= MAILBOXES_MAX {
        return Err(IdentityError::InvalidInput("mailbox slot"));
    }
    Ok(MailboxOwn { slot, account_id: [0; ACCOUNT_ID_LEN], key: SecretKey32::from_bytes([0; 32]), state: 3, asked_ms: 0, listen_until_epoch: None })
}

// ------------------------------------------------------------------- the rounds (§4.4)

/// Whether the digest to a peer may go, as far as the waiting ops go (orch 7788362695): once no
/// `sync_pending` row is left for that peer, or `SYNC_DIGEST_GAP` after the link to it came up,
/// whichever is first, so an op that cannot drain never blocks the repair. The pace
/// ([`RepairMemory::start_digest`]) is checked on top.
pub fn digest_after_pending(pending_rows: usize, link_up_ms: u64, now_ms: u64) -> bool {
    pending_rows == 0 || crate::due::due(link_up_ms, gap_ms(), now_ms)
}

/// How a `SyncList` may reach an own device (§4.4): over a live link to it, never through a
/// mailbox, so no mailbox counts the owner's contacts by a list's size; through a mailbox only
/// once there has been no live link to it for `SYNC_LIST_MAILBOX_AFTER` (`no_link_since_ms`: when
/// the last link to it went down, or when it was linked). The digest has one fixed size and may
/// always go through a mailbox. A `no_link_since_ms` more than `PREKEY_FUTURE_SKEW` ahead of the
/// clock (set under a clock that ran fast) is the caller's to move to now, so the seven days
/// start again rather than end early (Stand-in's review of 6b, point 2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListRoute {
    Link,
    Mailbox,
}

pub fn list_route(live_link: bool, no_link_since_ms: u64, now_ms: u64) -> Option<ListRoute> {
    if live_link {
        Some(ListRoute::Link)
    } else if now_ms.saturating_sub(no_link_since_ms) >= SYNC_LIST_MAILBOX_AFTER.as_millis() as u64 {
        Some(ListRoute::Mailbox)
    } else {
        None
    }
}

/// The once-marks of one round with one peer (Q-S16): cleared when a `SyncDigest` is sent to it or
/// received from it.
#[derive(Clone, Debug, Default)]
struct Round {
    /// The own kind 7 set was re-sent (Q-S11).
    aks: bool,
    /// `(removal kind, owner key)` sent back against `sync_gone` (Q-S8).
    backs: BTreeSet<(u8, Vec<u8>)>,
}

/// `(own digest, peer digest)` of one kind.
type DigestPair = ([u8; SYNC_DIGEST_LEN], [u8; SYNC_DIGEST_LEN]);

/// What a device keeps in memory, per own peer device, for the repair (§4.4), beside the pace:
/// the stop (Q-S4), the digest due at the end of the hour, the round's once-marks (Q-S8, Q-S11,
/// Q-S16) and the list pages received so far. It starts empty at every start; a revoked device is
/// forgotten. Nothing here is stored.
#[derive(Clone, Debug, Default)]
pub struct RepairMemory {
    pace: RepairPace,
    /// `(peer, kind)` → `(own digest, peer digest)` when a list of that kind last went to it.
    stop: BTreeMap<([u8; DEVICE_ID_LEN], u8), DigestPair>,
    /// A digest held back by the pace, or due after a cut, goes at this time.
    due: BTreeMap<[u8; DEVICE_ID_LEN], u64>,
    rounds: BTreeMap<[u8; DEVICE_ID_LEN], Round>,
    /// The two kind 7 digests that the own set last went out for ([`Self::aks_differs`]).
    aks_stop: BTreeMap<[u8; DEVICE_ID_LEN], ([u8; SYNC_DIGEST_LEN], [u8; SYNC_DIGEST_LEN])>,
    pages: BTreeMap<([u8; DEVICE_ID_LEN], u8), Vec<SyncList>>,
}

/// What [`RepairMemory::take_list`] decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListGate {
    /// Send it; it is recorded for the pace and the stop.
    Send,
    /// One went to that peer within the hour.
    Paced,
    /// The last list of that kind to that peer was sent with the same pair of digests (Q-S4).
    Stopped,
}

impl RepairMemory {
    /// A trigger wants a digest to `peer` now (a link came up, the daily trigger, offline past
    /// `BUNDLE_MAX_LIFETIME`, a restore, the end of the hour). If the pace allows, it counts as
    /// sent, a round starts (the once-marks clear) and `true` comes back. Otherwise the trigger is
    /// not lost: one digest is due when the hour ends, and no round starts.
    pub fn start_digest(&mut self, peer: [u8; DEVICE_ID_LEN], now_ms: u64) -> bool {
        if let Some(&last) = self.pace.digest.get(&peer)
            && !crate::due::due(last, gap_ms(), now_ms)
        {
            self.due.insert(peer, last.saturating_add(gap_ms()));
            return false;
        }
        self.pace.digest.insert(peer, now_ms);
        self.rounds.insert(peer, Round::default());
        true
    }

    /// A digest from `peer` was accepted: a round starts.
    pub fn digest_received(&mut self, peer: [u8; DEVICE_ID_LEN]) {
        self.rounds.insert(peer, Round::default());
    }

    /// Whether a list of `kind` may go to `peer` now, given the two digests of that kind. The
    /// caller checks the route first ([`list_route`]). On [`ListGate::Send`] it counts as sent.
    pub fn take_list(&mut self, peer: [u8; DEVICE_ID_LEN], kind: u8, own: [u8; SYNC_DIGEST_LEN], theirs: [u8; SYNC_DIGEST_LEN], now_ms: u64) -> ListGate {
        if !in_digest(kind) || !may(self.pace.list.get(&(peer, kind)), now_ms) {
            return ListGate::Paced;
        }
        if self.stop.get(&(peer, kind)) == Some(&(own, theirs)) {
            return ListGate::Stopped;
        }
        self.pace.list.insert((peer, kind), now_ms);
        self.stop.insert((peer, kind), (own, theirs));
        ListGate::Send
    }

    /// Whether the own kind 7 set may be re-sent to `peer` after a digest of its that differs: not
    /// twice for the same two digests until [`Self::clear_stops`], as [`Self::take_list`]. A
    /// device answers an `AksUpdate` with a digest outside the pace (`aks_lag`), so one that will
    /// never hold the set would otherwise be sent it again at each answer.
    pub fn aks_differs(&mut self, peer: [u8; DEVICE_ID_LEN], own: [u8; SYNC_DIGEST_LEN], theirs: [u8; SYNC_DIGEST_LEN]) -> bool {
        self.aks_stop.insert(peer, (own, theirs)) != Some((own, theirs)) && self.aks_once(peer)
    }

    /// Whether the own kind 7 set may be re-sent to `peer` in this round (Q-S11): once.
    pub fn aks_once(&mut self, peer: [u8; DEVICE_ID_LEN]) -> bool {
        let r = self.rounds.entry(peer).or_default();
        !core::mem::replace(&mut r.aks, true)
    }

    /// Whether the removal of `owner_key` (kind 4 or 11) may be sent back to `peer` against
    /// `sync_gone` in this round (Q-S8): once per key per round.
    pub fn send_back_once(&mut self, peer: [u8; DEVICE_ID_LEN], removal: u8, owner_key: &[u8]) -> bool {
        self.rounds.entry(peer).or_default().backs.insert((removal, owner_key.to_vec()))
    }

    /// A comparison cut its re-sends at `SYNC_RESEND_MAX`: one digest is due when the hour ends,
    /// at `max(now, last digest + SYNC_DIGEST_GAP)` (Q-S9), with `now` for the last digest if
    /// none was sent.
    pub fn cut(&mut self, peer: [u8; DEVICE_ID_LEN], now_ms: u64) {
        let last = self.pace.digest.get(&peer).copied().unwrap_or(now_ms);
        self.due.insert(peer, now_ms.max(last.saturating_add(gap_ms())));
    }

    /// The peers whose due digest has come, among those `linked` says a link is up to, ascending;
    /// each is taken off the due list (start it with [`Self::start_digest`]).
    pub fn take_due(&mut self, now_ms: u64, mut linked: impl FnMut(&[u8; DEVICE_ID_LEN]) -> bool) -> Vec<[u8; DEVICE_ID_LEN]> {
        // a due time is at most an hour after the moment it was set; one past that and the skew
        // ahead of the clock was set under a clock that ran fast and is due now
        let ready: Vec<[u8; DEVICE_ID_LEN]> = self.due.iter().filter(|&(p, &t)| crate::due::reached(t, gap_ms(), now_ms) && linked(p)).map(|(p, _)| *p).collect();
        for p in &ready {
            self.due.remove(p);
        }
        ready
    }

    /// A list of `kind` that [`Self::take_list`] let go to `peer` never left: it was for a live
    /// link that went down before it was sent (§4.4: a list on a live link is never sent another
    /// way). Its stop is lifted, so the next round sends it again; the pace stays.
    pub fn list_not_sent(&mut self, peer: [u8; DEVICE_ID_LEN], kind: u8) {
        self.stop.remove(&(peer, kind));
    }

    /// The daily trigger, being offline past `BUNDLE_MAX_LIFETIME` or a restore: the stops clear
    /// (Q-S4). A link coming up does not.
    pub fn clear_stops(&mut self) {
        self.stop.clear();
        self.aks_stop.clear();
    }

    /// One page of a peer's list arrived (already parsed). When as many pages as it says have come
    /// for that kind, they are joined ([`join_pages`]) and the whole list comes back, or the join's
    /// refusal; the buffer is emptied either way.
    pub fn add_page(&mut self, peer: [u8; DEVICE_ID_LEN], page: SyncList) -> Option<Result<(u8, Vec<ListEntry>)>> {
        let kind = page.kind;
        let want = usize::from(page.pages);
        let buf = self.pages.entry((peer, kind)).or_default();
        buf.push(page);
        if buf.len() < want {
            return None;
        }
        let buf = self.pages.remove(&(peer, kind)).unwrap_or_default();
        Some(join_pages(kind, &buf).map(|e| (kind, e)))
    }

    /// Forgets a revoked device.
    pub fn forget(&mut self, peer: &[u8; DEVICE_ID_LEN]) {
        self.pace.forget(peer);
        self.stop.retain(|(p, _), _| p != peer);
        self.due.remove(peer);
        self.rounds.remove(peer);
        self.aks_stop.remove(peer);
        self.pages.retain(|(p, _), _| p != peer);
    }
}
