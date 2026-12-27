//! The three bundle stores (spec §10), an anchor's holds for its clients (M4 §6.1, §6.3), and
//! the ack table (spec §4.3).

use std::collections::{BTreeMap, BTreeSet};

use hp_wire::consts::{ANCHOR_HOLD_QUOTA, BUNDLE_LEN, INVITE_TAG_QUOTA, MAILBOX_UNCHECKED_QUOTA, STORE_ITEM_OVERHEAD};
use hp_wire::{Bundle, BundleKind};

/// A device of a mailbox owner: (the owner's account id, the device's id). Never its place in the
/// owner's manifest, which moves when the owner adds or revokes a device.
pub type OwnerDevice = ([u8; 32], [u8; 16]);

/// Where a bundle is charged (spec §10.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StoreKind {
    Own,
    /// Mailbox duty for the owner account `o` (M5a §5.4: its bucket, kind 3 in `relay.db`). A
    /// bundle can be in the buckets of several owners (`Stores::mailbox_owners`); `o` is one.
    Mailbox([u8; 32]),
    Relay,
    /// M4 §6.1, §6.3 (orch's review, finding 3): held by an anchor on a tag that clients of it
    /// registered, and charged to one of them, `c`, within `ANCHOR_HOLD_QUOTA` per client, outside
    /// the relay quota. It goes to each client of its tags (M5a). Forwarded by case D only, so relay
    /// pressure cannot evict it and no carry case gives it away.
    Anchor(u64),
    /// M4 §6.3: held by an anchor on the reserved invite tag `t` (a request for a cached invite),
    /// within `INVITE_TAG_QUOTA` per tag with N7's eviction, separate from the client's quota (HLD
    /// §7.4: "contact requests can never displace held messages"). Case D only, as `Anchor`.
    Reserved([u8; 8]),
}

/// An anchor's quotas for its clients (M4 §6.1, §6.3), in bytes.
#[derive(Clone, Copy, Debug)]
pub struct AnchorQuotas {
    /// Per client, over its served tags without a reserved hold (`ANCHOR_HOLD_QUOTA`).
    pub client: u64,
    /// Per reserved invite tag (`INVITE_TAG_QUOTA`).
    pub tag: u64,
}

impl Default for AnchorQuotas {
    fn default() -> Self {
        Self { client: ANCHOR_HOLD_QUOTA, tag: INVITE_TAG_QUOTA }
    }
}

/// Where a held bundle came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum From {
    Own,
    Link(u64),
    /// An anchor's hold whose sender has no link now: the sender's key (`Input::SetLinkClient`).
    Gone(u64),
    Internet,
}

/// Who has had an anchor's hold (`Held::had`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Who {
    /// A client, by its key (`Served::client`).
    Client(u64),
    /// The device at the other end of a link whose key is not known (radio, LAN).
    Link(u64),
}

/// Eviction key, lowest evicted first (spec §10.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct EvictKey {
    /// M5a: whether the holder still has a copy to give. A bundle without one (handed over whole,
    /// kept for its recipient alone) goes before every other, and so does an anchor's hold that a
    /// client has had.
    pub has_copies: bool,
    pub rank: u8,
    pub postage_bits: u8,
    /// `floor(stored_expiry_min / 60)`: the remaining-lifetime hour, as an absolute hour, so the
    /// key does not change with time; its order equals the order of the remaining hours.
    pub expiry_hour: u32,
    pub arrival_seq: u64,
}

pub fn rank(b: &Bundle) -> u8 {
    match b.kind() {
        BundleKind::Symbol => 7 - b.priority(),
        _ => 15 - b.priority(),
    }
}

/// What a bundle's row in `relay.db` says of its copies and its time, as last written (M5a §5.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Written {
    copies: u8,
    /// Bytes, so that the mark takes 6 bytes of each held bundle and not 12.
    expiry_min: [u8; 4],
}

impl Written {
    pub fn new(copies: u8, expiry_min: u32) -> Self {
        Self { copies, expiry_min: expiry_min.to_be_bytes() }
    }
    pub fn copies(&self) -> u8 {
        self.copies
    }
    pub fn expiry_min(&self) -> u32 {
        u32::from_be_bytes(self.expiry_min)
    }
}

/// A bundle's rows, one for each mailbox owner whose bucket has it, or a single one (`None`), sorted.
pub type Rows = Vec<(Option<[u8; 32]>, Written)>;

/// A held bundle (spec §7.1).
#[derive(Clone, Debug)]
pub struct Held {
    pub bundle: Bundle,
    pub copies: u8,
    pub store: StoreKind,
    /// When this copy goes, in Unix minutes: the header expiry; for a mailbox copy, arrival + 30 d
    /// (C3); for a relay copy, and for an own bundle once given to a stranger, `relay_until_min`.
    pub stored_expiry_min: u32,
    /// A relay copy's time (M5a §5.3): the header expiry, at most arrival + `BUNDLE_MAX_LIFETIME`
    /// (72 h). Set once, at the arrival, so a copy that becomes a hold and a relay copy again is
    /// not kept longer. For an own bundle: the header expiry, at most 72 h after it first went to a
    /// stranger; then it is kept aside (`Stores::aside`).
    pub relay_until_min: u32,
    pub from: From,
    pub arrival_seq: u64,
    pub eligible_at_ms: u64,
    pub uplinked: bool,
    pub postage_bits: u8,
    /// Owner devices a non-acked bundle was handed to by D' (C2), each on a link proven to be
    /// that device's (`Input::SetLinkDevices`): never by a neighbour's claim of its tags.
    pub handed: BTreeSet<OwnerDevice>,
    /// E2: received from a radio neighbour while this device is online; terminal on radio
    /// (oracle exchange and case D to its own recipient only).
    pub via_gateway: bool,
    /// M4: not yet sent on any link since this router has it. No peer can hold such an own
    /// bundle, so a summary Bloom hit for it is a false positive; for another's bundle (M5a) it is
    /// one unless the peer got it elsewhere. False after a restart, but for an own bundle.
    pub unsent: bool,
    /// M5a: an own bundle that hasn't gone out on any link in this run, and of which nothing was
    /// written about a stranger that had it before. No `AckRequest` names it (M2 §4.4).
    pub not_out: bool,
    /// M5a: an own bundle whose last copies went over by L or F. From then on nothing tells it
    /// from a relayed one (`acts_own`): it is decided, queued, listed and evicted as one, though it
    /// stays charged to the own store.
    pub handed_on: bool,
    /// M5a: when this own bundle first went to a stranger (any case but D and D′). From then on
    /// `relay.db` keeps what it would keep of it at a relay (`Router::persist_changes`).
    pub given_ms: Option<u64>,
    /// M5a, M4 §6.1: an anchor's hold: the clients that have it (their summary listed it). It stays
    /// for the others until its ack or its expiry, and makes room first.
    pub had: BTreeSet<Who>,
    /// Its rows in `relay.db`. Only `Stores` sets it and reads it, and it counts only while the bundle
    /// is held and not in `Stores::changed`.
    pub written: Option<Written>,
    /// M5a §5.4: a bucket's copy of a bundle that also goes on as any relay's (`Stores::beside`).
    pub beside: bool,
}

impl Held {
    pub fn key(&self) -> EvictKey {
        EvictKey { has_copies: self.copies > 0 && self.had.is_empty(), rank: rank(&self.bundle), postage_bits: self.postage_bits, expiry_hour: self.stored_expiry_min / 60, arrival_seq: self.arrival_seq }
    }
    pub fn commit(&self) -> [u8; 8] {
        self.bundle.tags()[4]
    }
    /// A hash over the tags and the payload: what of a bundle no carrier can change.
    fn content(&self) -> Option<[u8; 16]> {
        let hp_wire::Payload::Sealed(p) = self.bundle.payload() else { return None };
        let mut m = self.bundle.tags().concat();
        m.extend_from_slice(&p[..]);
        let mut c = [0u8; 16];
        c.copy_from_slice(&hp_crypto::hash(&m)[..16]);
        Some(c)
    }
    /// When a mailbox's copy ends by its header, at most the mailbox's own bound.
    fn ends(&self) -> u32 {
        self.bundle.expiry().min(self.stored_expiry_min)
    }
    /// Whether an `AckRequest` may name this bundle at `now_ms` (M2 §4.4): not before it could have
    /// left this device, or a peer would hear of it before its mix delay is over, and of an own one
    /// before anybody has it.
    pub fn askable(&self, now_ms: u64) -> bool {
        !self.not_out && now_ms >= self.eligible_at_ms
    }
    /// Whether this is an own bundle that has not been handed over whole yet (M5a: after that its
    /// author treats it as any relay would).
    pub fn acts_own(&self) -> bool {
        self.from == From::Own && !self.handed_on
    }

    /// Puts the copy in `store`, with that store's time (M5a §5.3): a relay copy's, or for an
    /// anchor's hold the header expiry. A mailbox copy's time is set where it arrives.
    pub fn place(&mut self, store: StoreKind) {
        self.store = store;
        match store {
            StoreKind::Relay => self.stored_expiry_min = self.relay_until_min,
            StoreKind::Anchor(_) | StoreKind::Reserved(_) | StoreKind::Own => self.stored_expiry_min = self.bundle.expiry(),
            StoreKind::Mailbox(_) => {}
        }
    }
}

/// `store_free_kib` of a device whose relay store has room; 0 says that it has none, or is paused.
/// The receiver asks nothing else, and the real number would be a mark to know a device by after
/// its link identity has changed (M5a, issue #1, 2026-12-23).
pub const STORE_ROOM: u32 = 1;

pub const ITEM_SIZE: u64 = BUNDLE_LEN as u64 + STORE_ITEM_OVERHEAD;

/// N7 eviction key on a reserved invite tag (M4 §6.3), lowest evicted first: fewest postage bits,
/// then the oldest arrival. An anchor cannot see request work (the bundles are sealed), only
/// postage. Before all of them, those that the client has had (M5a).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TagKey {
    pub fresh: bool,
    pub postage_bits: u8,
    pub arrival_seq: u64,
}

impl Held {
    pub fn tag_key(&self) -> TagKey {
        TagKey { fresh: self.had.is_empty(), postage_bits: self.postage_bits, arrival_seq: self.arrival_seq }
    }
}

/// Quotas (bytes).
#[derive(Clone, Copy, Debug)]
pub struct Quotas {
    pub own: u64,
    pub relay: u64,
    pub mailbox_owner: u64,
    pub mailbox_total: u64,
}

/// `Admit::Refused`: the bucket has the same tags and payload under a header as good (M5a §5.4). The
/// bundle goes on as a stranger's.
pub const SAME_CONTENT: &str = "same content";

#[derive(Debug)]
pub enum Admit {
    Stored,
    Refused(&'static str),
}

/// The stores.
///
/// What is held, kept aside or dropped changes only by the methods here: they note each bundle that they
/// touch, so that nobody has to go through everything to find what changed (M5a §5.4).
#[derive(Debug, Default)]
pub struct Stores {
    pub held: BTreeMap<[u8; 16], Held>,
    /// M5a §5.3: own bundles more than 72 h after they first went to a stranger. They count as
    /// gone wherever `held` does (summary, free store, duplicates, acks) and are kept for case D
    /// alone, until the ack or the header expiry. Charged to the own store.
    pub aside: BTreeMap<[u8; 16], Held>,
    /// M5a: own bundles that went to a stranger and that a full store dropped: their commitment,
    /// when they were given and when their header ends. A restart does not bring them back.
    pub dropped: BTreeMap<[u8; 16], ([u8; 8], u64, u32)>,
    /// M5a §5.4: what the buckets have of bundles that aren't their owners' as far as this mailbox can
    /// tell. Such a bundle goes on as any relay's, by an entry of its own in `held` that is there, and
    /// ends, as at a device that serves nobody. This one shows nowhere (summary, duplicates, ack
    /// requests, acks): it is in its owners' buckets, within their quotas, for D′ alone. No bundle is
    /// here and in `held` as a mailbox's.
    pub beside: BTreeMap<[u8; 16], Held>,
    beside_by_commit: BTreeMap<[u8; 8], BTreeSet<[u8; 16]>>,
    by_commit: BTreeMap<[u8; 8], BTreeSet<[u8; 16]>>,
    /// The relay store in eviction order, with the own bundles handed on (`Held::handed_on`).
    relay_keys: BTreeSet<(EvictKey, [u8; 16])>,
    /// M4 §6.3: `Reserved` holds by their tag, ordered for N7's eviction (postage bits, then
    /// arrival), so an anchor keeps each reserved invite tag within `INVITE_TAG_QUOTA`.
    reserved_by_tag: BTreeMap<[u8; 8], BTreeSet<(TagKey, [u8; 16])>>,
    /// M4 §6.1: `Anchor` holds by client, in eviction order (spec §10.2, as the relay store).
    anchor_keys: BTreeMap<u64, BTreeSet<(EvictKey, [u8; 16])>>,
    mailbox_keys: BTreeMap<[u8; 32], BTreeSet<(EvictKey, [u8; 16])>>,
    /// M5a §5.4: for a bundle in the buckets of several owners, the owners besides the one in its
    /// `StoreKind::Mailbox`. No entry for a bundle in one bucket.
    mailbox_shared: BTreeMap<[u8; 16], BTreeSet<[u8; 32]>>,
    /// M5a §5.4: what is in an owner's bucket and under a first tag that the mailbox doesn't know, so
    /// that its cover can't be checked. It takes `MAILBOX_UNCHECKED_QUOTA` of the bucket at most.
    mailbox_unchecked: BTreeMap<[u8; 32], BTreeSet<(EvictKey, [u8; 16])>>,
    /// Mailbox bundles by a hash over their tags and payload: whoever carries one can put both under a
    /// new header.
    by_content: BTreeMap<[u8; 16], BTreeSet<[u8; 16]>>,
    pub used_own: u64,
    pub used_relay: u64,
    /// M5a: bytes of the own bundles handed on (also in `used_own`). They press on the relay store
    /// as a relay's copies would, so that a full store drops them at the same time.
    used_handed_on: u64,
    /// M5a: bytes in `relay_keys` of bundles without a copy: the first to go, so room for others.
    used_bare: u64,
    /// Bytes per mailbox owner (M5a §5.4); an owner holding nothing has no entry.
    pub used_mailbox: BTreeMap<[u8; 32], u64>,
    /// Bytes of all mailbox bundles: one in several owners' buckets is held, and counted, once.
    pub used_mailbox_total: u64,
    /// M5a §5.4: each served owner's quota, `min(asked, Quotas::mailbox_owner)` (the router sets
    /// them from its duties). An owner without one has `Quotas::mailbox_owner`.
    pub mailbox_quotas: BTreeMap<[u8; 32], u64>,
    /// M4 §6.1: bytes of `Anchor` holds per client.
    pub used_anchor: BTreeMap<u64, u64>,
    /// M4 §6.1, §6.3: the anchor's quotas (the router sets them from its parameters).
    pub anchor_quotas: AnchorQuotas,
    /// The bundles whose rows in `relay.db` are not what they should be, with the rows that are there
    /// (none for one that was never written).
    pub changed: BTreeMap<[u8; 16], Rows>,
    /// Those that something was done to since the router last looked (`Router::settle`).
    touched: BTreeSet<[u8; 16]>,
    /// The own bundles that still act as such (`Held::acts_own`).
    own_ids: BTreeSet<[u8; 16]>,
    /// Nothing here ends before this minute: until then a tick need not look. It may be too early.
    pub ends_from: u32,
    /// Whether something left `held`, `aside` or `beside` since the last tick: only then can what is kept beside
    /// the bundles (`Router::unseen` and the like) name one that is gone.
    pub left: bool,
    next_seq: u64,
}

impl Stores {
    pub fn next_seq(&mut self) -> u64 {
        self.next_seq += 1;
        self.next_seq
    }
    pub fn contains(&self, id: &[u8; 16]) -> bool {
        self.held.contains_key(id)
    }
    pub fn ids_with_commit(&self, c: &[u8; 8]) -> Vec<[u8; 16]> {
        self.by_commit.get(c).map(|s| s.iter().copied().collect()).unwrap_or_default()
    }

    /// Something is done to `id`: its rows are looked at again (`Router::settle`). To be called before
    /// its place changes, since the rows that it has are noted here.
    pub fn touch(&mut self, id: &[u8; 16]) {
        if !self.changed.contains_key(id) {
            let w = |h: Option<&Held>| h.and_then(|h| h.written);
            let rows = self.rows(id, w(self.held.get(id)), w(self.beside.get(id)));
            self.changed.insert(*id, rows);
        }
        self.touched.insert(*id);
    }

    pub fn take_touched(&mut self) -> BTreeSet<[u8; 16]> {
        std::mem::take(&mut self.touched)
    }

    /// The rows of `id` if the held copy's say `held`, and those of the copy `beside` it `beside`: none for
    /// one that isn't here or is an own one, one (`None`) for a relay copy or a hold, and one for each owner
    /// whose bucket has a mailbox copy, so that the end of one owner's duty deletes no other owner's row
    /// (M5a §5.4). A bundle that a mailbox carries on has both kinds.
    fn rows(&self, id: &[u8; 16], held: Option<Written>, beside: Option<Written>) -> Rows {
        let relay = self.held.get(id).is_some_and(|h| matches!(h.store, StoreKind::Relay | StoreKind::Anchor(_) | StoreKind::Reserved(_)));
        let mut v: Rows = held.filter(|_| relay).map(|w| (None, w)).into_iter().collect();
        if let Some(w) = if self.beside.contains_key(id) { beside } else { held } {
            v.extend(self.mailbox_owners(id).map(|o| (Some(o), w)));
        }
        v.sort_unstable_by_key(|r| r.0);
        v
    }

    /// The rows that `id` should have now. `copies`: those that a stop would leave of a copy of it.
    pub fn rows_now(&self, id: &[u8; 16], copies: impl Fn(&Held) -> u8) -> Rows {
        let w = |h: Option<&Held>| h.map(|h| Written::new(copies(h), h.stored_expiry_min));
        self.rows(id, w(self.held.get(id)), w(self.beside.get(id)))
    }

    /// The rows of `id` are those now.
    pub fn set_written(&mut self, id: &[u8; 16], rows: &Rows) {
        self.changed.remove(id);
        let of = |bucket: bool| rows.iter().find(|r| r.0.is_some() == bucket).map(|r| r.1);
        if let Some(h) = self.held.get_mut(id) {
            h.written = of(matches!(h.store, StoreKind::Mailbox(_)));
        }
        if let Some(h) = self.beside.get_mut(id) {
            h.written = of(true);
        }
    }

    /// The relay store has this row of `id`, which was put back from it (at a start).
    pub fn has_row(&mut self, id: &[u8; 16], mailbox: Option<[u8; 32]>, w: Written) {
        self.touch(id);
        let rows = self.changed.entry(*id).or_default();
        rows.retain(|r| r.0 != mailbox);
        rows.push((mailbox, w));
        rows.sort_unstable_by_key(|r| r.0);
    }

    /// The rows of `id` are still these: a transaction that would have changed them failed.
    pub fn still_has_rows(&mut self, id: [u8; 16], rows: Rows) {
        self.changed.insert(id, rows);
        self.touched.insert(id);
    }

    /// A held bundle, to change what no index here depends on: not its place, its time, its postage or
    /// whether it acts as an own one (`change`).
    pub fn held_mut(&mut self, id: &[u8; 16]) -> Option<&mut Held> {
        self.touch(id);
        self.held.get_mut(id)
    }

    fn hold(&mut self, id: [u8; 16], h: Held) {
        self.touch(&id);
        self.ends_from = self.ends_from.min(h.stored_expiry_min);
        if h.beside { self.beside.insert(id, h) } else { self.held.insert(id, h) };
    }

    /// The own bundles that still act as such.
    pub fn own_acting(&self) -> impl Iterator<Item = &Held> {
        self.own_ids.iter().filter_map(|id| self.held.get(id)).filter(|h| h.acts_own())
    }

    /// When the first of what is here ends, in Unix minutes.
    pub fn first_end(&self) -> u32 {
        self.held.values().chain(self.aside.values()).chain(self.beside.values()).map(|h| h.stored_expiry_min).chain(self.dropped.values().map(|d| d.2)).min().unwrap_or(u32::MAX)
    }

    /// Notes that a full store dropped an own bundle that a stranger has seen.
    pub fn set_dropped(&mut self, id: [u8; 16], commit: [u8; 8], given_ms: u64, expiry: u32) {
        self.touch(&id);
        self.ends_from = self.ends_from.min(expiry);
        self.dropped.insert(id, (commit, given_ms, expiry));
    }

    pub fn remove_dropped(&mut self, id: &[u8; 16]) -> bool {
        self.touch(id);
        self.dropped.remove(id).is_some()
    }

    pub fn remove_aside(&mut self, id: &[u8; 16]) -> Option<Held> {
        self.touch(id);
        self.left = true;
        self.aside.remove(id)
    }

    /// Puts an own bundle aside: without a copy, no longer acting as an own one, to its header expiry.
    pub fn set_aside(&mut self, id: [u8; 16], mut h: Held) {
        h.copies = 0;
        h.handed_on = true;
        h.stored_expiry_min = h.bundle.expiry();
        self.touch(&id);
        self.ends_from = self.ends_from.min(h.stored_expiry_min);
        self.aside.insert(id, h);
    }

    /// What this node has of `id` to send: the held copy, else the one kept aside, else what only a
    /// bucket has (`beside`).
    pub fn kept(&self, id: &[u8; 16]) -> Option<&Held> {
        self.held.get(id).or_else(|| self.aside.get(id)).or_else(|| self.beside.get(id))
    }

    /// All of them.
    pub fn kept_all(&self) -> impl Iterator<Item = (&[u8; 16], &Held)> {
        let aside = self.aside.iter().filter(|(id, _)| !self.held.contains_key(*id));
        self.held.iter().chain(aside).chain(self.beside.iter().filter(|(id, _)| !self.held.contains_key(*id) && !self.aside.contains_key(*id)))
    }

    /// The copy of `id` that is in the owners' buckets, whether it is held as a mailbox's or `beside`.
    pub fn in_buckets(&self, id: &[u8; 16]) -> Option<&Held> {
        self.beside.get(id).or_else(|| self.held.get(id).filter(|h| matches!(h.store, StoreKind::Mailbox(_))))
    }

    /// That copy, to change what no index depends on (`held_mut`).
    pub fn in_buckets_mut(&mut self, id: &[u8; 16]) -> Option<&mut Held> {
        self.touch(id);
        match self.beside.get_mut(id) {
            Some(h) => Some(h),
            None => self.held.get_mut(id).filter(|h| matches!(h.store, StoreKind::Mailbox(_))),
        }
    }

    /// The ack of what is `beside` came: it goes, and nothing shows that it was here.
    pub fn drop_beside_with_commit(&mut self, c: &[u8; 8]) {
        for id in self.beside_by_commit.get(c).cloned().unwrap_or_default() {
            self.remove_beside(&id);
        }
    }

    pub fn aside_with_commit(&self, c: &[u8; 8]) -> Vec<[u8; 16]> {
        self.aside.iter().filter(|(_, h)| h.commit() == *c).map(|(id, _)| *id).collect()
    }

    fn own_bytes(&self) -> u64 {
        self.used_own + self.aside.len() as u64 * ITEM_SIZE
    }

    /// Whether the relay store takes another bundle without dropping one that has copies: a bundle
    /// without a copy leaves its room to any other (M5a), and an own one handed on fills it as a
    /// relay's does. How much room there is stays here ([`STORE_ROOM`]).
    pub fn relay_has_room(&self, quota: u64) -> bool {
        (quota + self.used_bare).saturating_sub(self.used_relay + self.used_handed_on) >= ITEM_SIZE
    }

    /// What the relay quota counts: the bundles carried for others, and the own ones handed on.
    pub fn relay_bytes(&self) -> u64 {
        self.used_relay + self.used_handed_on
    }

    /// M1a §2.9: drops what is over `quota` of the relay store, in the order of every full store. So
    /// an own bundle that was handed over whole goes when a relay's would, and nobody can tell
    /// them apart. Nothing else is touched: no own bundle with copies, hold or mailbox bucket.
    pub fn trim_relay(&mut self, quota: u64) {
        while self.relay_bytes() > quota {
            let Some(&(_, id)) = self.relay_keys.iter().next() else { return };
            let gone = self.remove(&id);
            self.note_dropped(&id, gone);
        }
    }

    /// Changes a held bundle (its copies, `handed_on`) and keeps the indexes with it.
    pub fn change(&mut self, id: &[u8; 16], f: impl FnOnce(&mut Held)) {
        // the buckets it is in, and what is unchecked; not those of a copy that is `beside` it
        let owners: Vec<[u8; 32]> = if self.beside.contains_key(id) { Vec::new() } else { self.mailbox_owners(id).collect() };
        let unchecked: Vec<[u8; 32]> = owners.iter().copied().filter(|o| self.is_unchecked(o, id)).collect();
        if let Some(mut h) = self.remove(id) {
            f(&mut h);
            self.index(*id, &h);
            // besides the one in its `StoreKind`
            for o in owners.into_iter().skip(1) {
                self.charge_owner(&o, h.key(), *id);
                self.mailbox_shared.entry(*id).or_default().insert(o);
            }
            for o in unchecked {
                self.mailbox_unchecked.entry(o).or_default().insert((h.key(), *id));
            }
            self.hold(*id, h);
        }
    }

    fn index(&mut self, id: [u8; 16], h: &Held) {
        let by_commit = if h.beside { &mut self.beside_by_commit } else { &mut self.by_commit };
        by_commit.entry(h.commit()).or_default().insert(id);
        if h.acts_own() {
            self.own_ids.insert(id);
        }
        if h.copies == 0 && (h.store == StoreKind::Relay || h.handed_on) {
            self.used_bare += ITEM_SIZE;
        }
        match h.store {
            StoreKind::Own => {
                self.used_own += ITEM_SIZE;
                if h.handed_on {
                    self.used_handed_on += ITEM_SIZE;
                    self.relay_keys.insert((h.key(), id));
                }
            }
            StoreKind::Relay => {
                self.used_relay += ITEM_SIZE;
                self.relay_keys.insert((h.key(), id));
            }
            StoreKind::Mailbox(o) => {
                self.used_mailbox_total += ITEM_SIZE;
                if let Some(c) = h.content() {
                    self.by_content.entry(c).or_default().insert(id);
                }
                self.charge_owner(&o, h.key(), id);
            }
            StoreKind::Anchor(c) => {
                *self.used_anchor.entry(c).or_default() += ITEM_SIZE;
                self.anchor_keys.entry(c).or_default().insert((h.key(), id));
            }
            StoreKind::Reserved(t) => {
                self.reserved_by_tag.entry(t).or_default().insert((h.tag_key(), id));
            }
        }
    }

    /// Puts bundle `id` in the bucket of mailbox owner `o` (not the total).
    fn charge_owner(&mut self, o: &[u8; 32], key: EvictKey, id: [u8; 16]) {
        *self.used_mailbox.entry(*o).or_default() += ITEM_SIZE;
        self.mailbox_keys.entry(*o).or_default().insert((key, id));
    }

    /// Takes bundle `id` out of the bucket of mailbox owner `o` (not the total).
    fn uncharge_owner(&mut self, o: &[u8; 32], key: EvictKey, id: &[u8; 16]) {
        if let Some(u) = self.used_mailbox.get_mut(o) {
            *u -= ITEM_SIZE;
            if *u == 0 {
                self.used_mailbox.remove(o);
            }
        }
        for keys in [&mut self.mailbox_keys, &mut self.mailbox_unchecked] {
            if let Some(k) = keys.get_mut(o) {
                k.remove(&(key, *id));
                if k.is_empty() {
                    keys.remove(o);
                }
            }
        }
    }

    /// Removes a bundle from the store: from every bucket that holds it, but for a copy `beside` it.
    pub fn remove(&mut self, id: &[u8; 16]) -> Option<Held> {
        if !self.held.contains_key(id) {
            return None;
        }
        self.touch(id);
        self.left = true;
        let h = self.held.remove(id)?;
        self.own_ids.remove(id);
        self.unindex(id, &h);
        Some(h)
    }

    /// Removes what the buckets have `beside` the held copy, if there is one.
    pub fn remove_beside(&mut self, id: &[u8; 16]) -> Option<Held> {
        if !self.beside.contains_key(id) {
            return None;
        }
        self.touch(id);
        self.left = true;
        let h = self.beside.remove(id)?;
        self.unindex(id, &h);
        Some(h)
    }

    fn unindex(&mut self, id: &[u8; 16], h: &Held) {
        let by_commit = if h.beside { &mut self.beside_by_commit } else { &mut self.by_commit };
        if let Some(s) = by_commit.get_mut(&h.commit()) {
            s.remove(id);
            if s.is_empty() {
                by_commit.remove(&h.commit());
            }
        }
        if h.copies == 0 && (h.store == StoreKind::Relay || h.handed_on) {
            self.used_bare -= ITEM_SIZE;
        }
        match h.store {
            StoreKind::Own => {
                self.used_own -= ITEM_SIZE;
                if h.handed_on {
                    self.used_handed_on -= ITEM_SIZE;
                    self.relay_keys.remove(&(h.key(), *id));
                }
            }
            StoreKind::Relay => {
                self.used_relay -= ITEM_SIZE;
                self.relay_keys.remove(&(h.key(), *id));
            }
            StoreKind::Mailbox(o) => {
                self.used_mailbox_total -= ITEM_SIZE;
                if let Some(c) = h.content()
                    && let Some(s) = self.by_content.get_mut(&c)
                {
                    s.remove(id);
                    if s.is_empty() {
                        self.by_content.remove(&c);
                    }
                }
                self.uncharge_owner(&o, h.key(), id);
                for x in self.mailbox_shared.remove(id).unwrap_or_default() {
                    self.uncharge_owner(&x, h.key(), id);
                }
            }
            StoreKind::Anchor(c) => {
                if let Some(u) = self.used_anchor.get_mut(&c) {
                    *u -= ITEM_SIZE;
                    if *u == 0 {
                        self.used_anchor.remove(&c);
                    }
                }
                if let Some(k) = self.anchor_keys.get_mut(&c) {
                    k.remove(&(h.key(), *id));
                    if k.is_empty() {
                        self.anchor_keys.remove(&c);
                    }
                }
            }
            StoreKind::Reserved(t) => {
                if let Some(s) = self.reserved_by_tag.get_mut(&t) {
                    s.remove(&(h.tag_key(), *id));
                    if s.is_empty() {
                        self.reserved_by_tag.remove(&t);
                    }
                }
            }
        }
    }

    /// A full store dropped `h`: remembered if it is an own bundle that a stranger has seen.
    fn note_dropped(&mut self, id: &[u8; 16], h: Option<Held>) {
        if let Some(h) = h.filter(|h| h.from == From::Own)
            && let Some(t) = h.given_ms
        {
            self.set_dropped(*id, h.commit(), t, h.bundle.expiry());
        }
    }

    /// Admission with eviction (spec §10.3, the store part). Returns the evicted ids.
    pub fn admit(&mut self, id: [u8; 16], h: Held, q: &Quotas, evicted: &mut Vec<[u8; 16]>) -> Admit {
        let key = h.key();
        match h.store {
            StoreKind::Own => {
                while self.own_bytes() + ITEM_SIZE > q.own {
                    // M5a §5.3: one past its 72 h first, the oldest
                    if let Some(old) = self.aside.iter().min_by_key(|(_, h)| h.arrival_seq).map(|(id, _)| *id) {
                        let h = self.remove_aside(&old);
                        self.note_dropped(&old, h);
                        evicted.push(old);
                        continue;
                    }
                    // M5a: before, a bundle handed over whole was gone; now it makes room
                    let bare = self.relay_keys.iter().take_while(|(k, _)| !k.has_copies).map(|(_, x)| *x).find(|x| self.held.get(x).is_some_and(|b| b.store == StoreKind::Own));
                    let Some(lid) = bare else { return Admit::Refused("own store full") };
                    let gone = self.remove(&lid);
                    self.note_dropped(&lid, gone);
                    evicted.push(lid);
                }
            }
            StoreKind::Relay => {
                // M1a §2.9: a cap that is below what is held drops none of it here. A new bundle takes
                // one place, and the total does not grow
                let room = q.relay.max(self.relay_bytes());
                while self.relay_bytes() + ITEM_SIZE > room {
                    let Some(&(lk, lid)) = self.relay_keys.iter().next() else { return Admit::Refused("relay quota") };
                    if key < lk {
                        return Admit::Refused("lower than every stored bundle");
                    }
                    let gone = self.remove(&lid);
                    self.note_dropped(&lid, gone);
                    evicted.push(lid);
                }
            }
            StoreKind::Mailbox(o) => {
                let quota = self.mailbox_quota(&o, q);
                // M5a §5.4: a cap that has shrunk below what is held drops none of it. A new bundle
                // takes one place, and the total does not grow
                let total = q.mailbox_total.max(self.used_mailbox_total);
                loop {
                    let over_owner = self.used_mailbox.get(&o).copied().unwrap_or(0) + ITEM_SIZE > quota;
                    let over_total = self.used_mailbox_total + ITEM_SIZE > total;
                    if !over_owner && !over_total {
                        break;
                    }
                    // over the total cap the fullest bucket gives one up, so nobody who fills the
                    // mailbox pushes out what waits for an owner that has less (the Stand-in, issue #1,
                    // 8106368005). One that is in another owner's bucket too stays there, and frees no place:
                    // then the next one goes
                    let from = if over_owner { Some(o) } else { self.used_mailbox.iter().max_by_key(|(x, u)| (**u, **x == o)).map(|(x, _)| *x) };
                    let victim = from.and_then(|x| self.mailbox_keys.get(&x)).and_then(|k| k.iter().next().copied());
                    let Some((x, (lk, lid))) = from.zip(victim) else { return Admit::Refused("mailbox quota") };
                    if key < lk && x == o {
                        return Admit::Refused("lower than every stored bundle");
                    }
                    if self.remove_from_mailbox(&lid, &x) {
                        evicted.push(lid);
                    }
                }
            }
            StoreKind::Anchor(c) => {
                while self.used_anchor.get(&c).copied().unwrap_or(0) + ITEM_SIZE > self.anchor_quotas.client {
                    let Some(&(lk, lid)) = self.anchor_keys.get(&c).and_then(|k| k.iter().next()) else { return Admit::Refused("anchor hold quota") };
                    if key < lk {
                        return Admit::Refused("lower than every stored bundle");
                    }
                    let gone = self.remove(&lid);
                    self.note_dropped(&lid, gone);
                    evicted.push(lid);
                }
            }
            StoreKind::Reserved(t) => {
                if let Err(r) = self.make_room_on_tag(&t, h.tag_key(), self.anchor_quotas.tag, evicted) {
                    return Admit::Refused(r);
                }
            }
        }
        if h.store == StoreKind::Own {
            self.remove_dropped(&id);
        }
        self.index(id, &h);
        self.hold(id, h);
        Admit::Stored
    }

    /// M5a §5.4: admits a bundle that matches the mailbox tags of `owners`: into the bucket of each
    /// that takes it under its own quota, as if the others were not served. It is held once, and
    /// refused only if every one of them refuses it (the first reason is returned; `SAME_CONTENT` if
    /// what is there is as good). `unchecked`: those of the owners for whom its cover couldn't be
    /// checked.
    pub fn admit_mailbox(&mut self, id: [u8; 16], mut h: Held, owners: &BTreeSet<[u8; 32]>, unchecked: &BTreeSet<[u8; 32]>, q: &Quotas, evicted: &mut Vec<[u8; 16]>) -> Admit {
        let mut why = None;
        for o in owners {
            h.store = StoreKind::Mailbox(*o);
            let part = unchecked.contains(o);
            if !self.better_than_its_like(o, &h) {
                why.get_or_insert(SAME_CONTENT);
                continue;
            }
            if part && !self.unchecked_takes(o, h.key()) {
                why.get_or_insert("unchecked quota");
                continue;
            }
            if self.in_buckets(&id).is_some() {
                if !self.join_mailbox(&id, o, q, evicted) {
                    continue;
                }
            } else if let Admit::Refused(r) = self.admit(id, h.clone(), q, evicted) {
                why.get_or_insert(r);
                continue;
            }
            if part {
                self.set_unchecked(&id, o);
                evicted.extend(self.trim_unchecked(o));
            }
            evicted.extend(self.drop_its_like(o, &h));
        }
        if self.in_buckets(&id).is_some() { Admit::Stored } else { Admit::Refused(why.unwrap_or("mailbox quota")) }
    }

    /// Whether bundle `id` is in the part of `o`'s bucket for what can't be checked.
    pub fn is_unchecked(&self, o: &[u8; 32], id: &[u8; 16]) -> bool {
        self.in_buckets(id).is_some_and(|h| self.mailbox_unchecked.get(o).is_some_and(|k| k.contains(&(h.key(), *id))))
    }

    /// The bundles in that part.
    pub fn unchecked_ids(&self, o: &[u8; 32]) -> Vec<[u8; 16]> {
        self.mailbox_unchecked.get(o).map(|k| k.iter().map(|(_, id)| *id).collect()).unwrap_or_default()
    }

    /// Counts `id`, which is in the bucket of `o`, towards that part.
    pub fn set_unchecked(&mut self, id: &[u8; 16], o: &[u8; 32]) {
        if let Some(key) = self.in_buckets(id).map(Held::key).filter(|_| self.in_mailbox(id, o)) {
            self.mailbox_unchecked.entry(*o).or_default().insert((key, *id));
        }
    }

    /// Its cover fits a tag that the mailbox knows by now.
    pub fn set_checked(&mut self, id: &[u8; 16], o: &[u8; 32]) {
        if let Some(key) = self.in_buckets(id).map(Held::key)
            && let Some(k) = self.mailbox_unchecked.get_mut(o)
        {
            k.remove(&(key, *id));
            if k.is_empty() {
                self.mailbox_unchecked.remove(o);
            }
        }
    }

    /// Whether one more with this key finds a place in that part: a free one, or a lower one's.
    fn unchecked_takes(&self, o: &[u8; 32], key: EvictKey) -> bool {
        let Some(k) = self.mailbox_unchecked.get(o) else { return MAILBOX_UNCHECKED_QUOTA >= ITEM_SIZE };
        (k.len() as u64 + 1) * ITEM_SIZE <= MAILBOX_UNCHECKED_QUOTA || k.first().is_some_and(|(low, _)| key > *low)
    }

    fn trim_unchecked(&mut self, o: &[u8; 32]) -> Vec<[u8; 16]> {
        let mut gone = Vec::new();
        while let Some(k) = self.mailbox_unchecked.get(o).filter(|k| k.len() as u64 * ITEM_SIZE > MAILBOX_UNCHECKED_QUOTA) {
            let Some(&(_, low)) = k.first() else { break };
            if self.remove_from_mailbox(&low, o) {
                gone.push(low);
            }
        }
        gone
    }

    /// The bundles in `o`'s bucket with the tags and the payload of `h`.
    fn its_like(&self, o: &[u8; 32], h: &Held) -> Vec<([u8; 16], &Held)> {
        let ids = h.content().and_then(|c| self.by_content.get(&c));
        ids.into_iter().flatten().filter(|id| self.in_mailbox(id, o)).filter_map(|id| Some((*id, self.in_buckets(id)?))).collect()
    }

    /// M5a §5.4: whoever carries a bundle can put its tags and payload under new headers, each with a
    /// postage of its own, and every such copy passes the cover. A bucket keeps the one that expires
    /// last and the one with the most postage. Whether `h` is better than what is there in one of the
    /// two; with a tie the older one stays.
    fn better_than_its_like(&self, o: &[u8; 32], h: &Held) -> bool {
        let there = self.its_like(o, h);
        there.iter().all(|(_, x)| h.ends() > x.ends()) || there.iter().all(|(_, x)| h.postage_bits > x.postage_bits)
    }

    /// Takes the others out of the bucket.
    fn drop_its_like(&mut self, o: &[u8; 32], h: &Held) -> Vec<[u8; 16]> {
        let there = self.its_like(o, h);
        let last = there.iter().max_by_key(|(_, x)| (x.ends(), core::cmp::Reverse(x.arrival_seq))).map(|(id, _)| *id);
        let most = there.iter().max_by_key(|(_, x)| (x.postage_bits, core::cmp::Reverse(x.arrival_seq))).map(|(id, _)| *id);
        let out: Vec<[u8; 16]> = there.iter().map(|(id, _)| *id).filter(|id| Some(*id) != last && Some(*id) != most).collect();
        out.into_iter().filter(|id| self.remove_from_mailbox(id, o)).collect()
    }

    /// M5a §5.4: puts mailbox bundle `id`, already held, in the bucket of `o` too, if it fits there
    /// (the owner's quota with its eviction; the total already counts the bundle). Returns whether
    /// it is in that bucket.
    pub fn join_mailbox(&mut self, id: &[u8; 16], o: &[u8; 32], q: &Quotas, evicted: &mut Vec<[u8; 16]>) -> bool {
        if self.in_mailbox(id, o) {
            return true;
        }
        let Some(h) = self.in_buckets(id) else { return false };
        let key = h.key();
        let quota = self.mailbox_quota(o, q);
        while self.used_mailbox.get(o).copied().unwrap_or(0) + ITEM_SIZE > quota {
            let Some((lk, lid)) = self.mailbox_keys.get(o).and_then(|k| k.iter().next().copied()) else { return false };
            if key < lk {
                return false;
            }
            if self.remove_from_mailbox(&lid, o) {
                evicted.push(lid);
            }
        }
        self.touch(id);
        self.charge_owner(o, key, *id);
        self.mailbox_shared.entry(*id).or_default().insert(*o);
        true
    }

    /// M5a §5.4: takes bundle `id` out of the bucket of `o`. It stays held while another owner's
    /// bucket has it, or while it goes on as a relay's (`beside`); returns whether it is gone.
    pub fn remove_from_mailbox(&mut self, id: &[u8; 16], o: &[u8; 32]) -> bool {
        if !self.in_mailbox(id, o) {
            return false;
        }
        self.touch(id);
        let Some(others) = self.mailbox_shared.get_mut(id) else {
            return if self.remove_beside(id).is_some() { !self.held.contains_key(id) } else { self.remove(id).is_some() };
        };
        let Some(h) = self.beside.get_mut(id).or(self.held.get_mut(id)) else { return false };
        if !others.remove(o)
            && let Some(next) = others.pop_first()
        {
            h.store = StoreKind::Mailbox(next);
        }
        let key = h.key();
        if others.is_empty() {
            self.mailbox_shared.remove(id);
        }
        self.uncharge_owner(o, key, id);
        false
    }

    /// The mailbox owners in whose buckets bundle `id` is (empty if it is no mailbox bundle).
    pub fn mailbox_owners(&self, id: &[u8; 16]) -> impl Iterator<Item = [u8; 32]> + '_ {
        let first = self.in_buckets(id).and_then(|h| if let StoreKind::Mailbox(o) = h.store { Some(o) } else { None });
        first.into_iter().chain(self.mailbox_shared.get(id).into_iter().flatten().copied())
    }

    /// Whether bundle `id` is in the bucket of mailbox owner `o`.
    pub fn in_mailbox(&self, id: &[u8; 16], o: &[u8; 32]) -> bool {
        self.mailbox_owners(id).any(|x| x == *o)
    }

    /// M5a §5.4: the quota of the mailbox owner `o`, never above `q.mailbox_owner`.
    pub fn mailbox_quota(&self, o: &[u8; 32], q: &Quotas) -> u64 {
        self.mailbox_quotas.get(o).map_or(q.mailbox_owner, |x| (*x).min(q.mailbox_owner))
    }

    /// M5a §5.4: evicts the owner's lowest bundles until its bucket is within its quota (after the
    /// quota was lowered). Returns the evicted ids: those no other owner's bucket has.
    pub fn trim_mailbox(&mut self, o: &[u8; 32], q: &Quotas) -> Vec<[u8; 16]> {
        let quota = self.mailbox_quota(o, q);
        let mut ev = Vec::new();
        while self.used_mailbox.get(o).copied().unwrap_or(0) > quota {
            let Some(&(_, lid)) = self.mailbox_keys.get(o).and_then(|k| k.iter().next()) else { break };
            if self.remove_from_mailbox(&lid, o) {
                ev.push(lid);
            }
        }
        ev
    }

    /// The ids held for the mailbox owner `o`.
    pub fn mailbox_ids(&self, o: &[u8; 32]) -> Vec<[u8; 16]> {
        self.mailbox_keys.get(o).map(|k| k.iter().map(|(_, id)| *id).collect()).unwrap_or_default()
    }

    /// Bytes held on the reserved invite tag `tag` (M4 §6.3).
    pub fn reserved_bytes_on_tag(&self, tag: &[u8; 8]) -> u64 {
        self.reserved_by_tag.get(tag).map_or(0, |s| s.len() as u64 * ITEM_SIZE)
    }

    /// Bytes held for the anchor client `client` outside its reserved tags (M4 §6.1).
    pub fn anchor_bytes(&self, client: u64) -> u64 {
        self.used_anchor.get(&client).copied().unwrap_or(0)
    }

    /// M4 §6.3, N7: makes room for one more bundle on the reserved tag `tag` within `quota`
    /// bytes, evicting the lowest `TagKey`s first. A bundle that ranks below every one it would
    /// have to displace is refused, and then nothing is evicted.
    fn make_room_on_tag(&mut self, tag: &[u8; 8], new: TagKey, quota: u64, evicted: &mut Vec<[u8; 16]>) -> Result<(), &'static str> {
        let held = self.reserved_by_tag.get(tag).map_or(0, |s| s.len() as u64);
        let fit = quota / ITEM_SIZE;
        if held < fit {
            return Ok(());
        }
        if fit == 0 {
            return Err("invite tag quota");
        }
        let need = (held + 1 - fit) as usize;
        let victims: Vec<(TagKey, [u8; 16])> = self.reserved_by_tag.get(tag).map(|s| s.iter().take(need).copied().collect()).unwrap_or_default();
        if victims.last().is_some_and(|(k, _)| new < *k) {
            return Err("invite tag quota");
        }
        for (_, id) in victims {
            self.remove(&id);
            evicted.push(id);
        }
        Ok(())
    }

    /// `used ≤ quota` for every store (check 7), and for an anchor's holds (M4 §6.1, §6.3). Not for
    /// the relay store and the mailboxes' total while a cap that has shrunk is below it
    /// (`Router::set_relay_cap`, `Input::SetMailboxCap`).
    pub fn within(&self, q: &Quotas) -> bool {
        self.own_bytes() <= q.own
            && self.used_relay <= q.relay
            && self.used_mailbox_total <= q.mailbox_total
            && self.used_mailbox.iter().all(|(o, &u)| u <= self.mailbox_quota(o, q))
            && self.used_anchor.values().all(|&u| u <= self.anchor_quotas.client)
            && self.reserved_by_tag.values().all(|s| s.len() as u64 * ITEM_SIZE <= self.anchor_quotas.tag)
    }
}

/// The ack table (spec §4.3): only verified acks, or own ones.
#[derive(Debug, Default)]
pub struct AckTable {
    by_commit: BTreeMap<[u8; 8], ([u8; 16], u32, u64)>,
    by_expiry: BTreeSet<(u32, [u8; 8])>,
    by_age: BTreeMap<u64, [u8; 8]>,
    seq: u64,
    /// Incremented whenever an entry is added (contact step 2 is re-sent when it changes).
    pub version: u64,
}

impl AckTable {
    pub fn len(&self) -> usize {
        self.by_commit.len()
    }
    pub fn is_empty(&self) -> bool {
        self.by_commit.is_empty()
    }
    pub fn contains(&self, c: &[u8; 8]) -> bool {
        self.by_commit.contains_key(c)
    }
    pub fn secret(&self, c: &[u8; 8]) -> Option<[u8; 16]> {
        self.by_commit.get(c).map(|e| e.0)
    }
    /// Inserts or extends an entry; drops the soonest expiry when over `max`.
    pub fn insert(&mut self, commit: [u8; 8], secret: [u8; 16], expiry_min: u32, max: usize) {
        if let Some(e) = self.by_commit.get_mut(&commit) {
            if expiry_min > e.1 {
                self.by_expiry.remove(&(e.1, commit));
                e.1 = expiry_min;
                self.by_expiry.insert((expiry_min, commit));
            }
            return;
        }
        self.seq += 1;
        self.version += 1;
        self.by_commit.insert(commit, (secret, expiry_min, self.seq));
        self.by_expiry.insert((expiry_min, commit));
        self.by_age.insert(self.seq, commit);
        while self.by_commit.len() > max {
            let Some(&(_, c)) = self.by_expiry.iter().next() else { break };
            self.remove(&c);
        }
    }
    fn remove(&mut self, c: &[u8; 8]) {
        if let Some((_, exp, seq)) = self.by_commit.remove(c) {
            self.by_expiry.remove(&(exp, *c));
            self.by_age.remove(&seq);
        }
    }
    /// Drops entries whose expiry has passed.
    pub fn expire(&mut self, now_min: u32) {
        while let Some(&(e, c)) = self.by_expiry.iter().next() {
            if e > now_min {
                break;
            }
            self.remove(&c);
        }
    }
    /// The newest `n` commits (offer order, spec §4.4).
    pub fn newest(&self, n: usize) -> Vec<[u8; 8]> {
        self.by_age.values().rev().take(n).copied().collect()
    }
    /// Every entry (simulator's gossip comparison only).
    pub fn entries(&self) -> Vec<([u8; 16], u32)> {
        self.by_commit.values().map(|e| (e.0, e.1)).collect()
    }
}

/// The gossip ack table (run-1 answer E1): pushed secrets that matched nothing held yet.
/// `commit → (secret, arrival_ms)`; the oldest arrival is dropped first; an entry with no match
/// expires after `BUNDLE_MAX_LIFETIME`.
#[derive(Debug, Default)]
pub struct GossipTable {
    by_commit: BTreeMap<[u8; 8], ([u8; 16], u64, u64)>,
    by_seq: BTreeMap<u64, [u8; 8]>,
    seq: u64,
}

impl GossipTable {
    pub fn len(&self) -> usize {
        self.by_commit.len()
    }
    pub fn is_empty(&self) -> bool {
        self.by_commit.is_empty()
    }
    pub fn contains(&self, c: &[u8; 8]) -> bool {
        self.by_commit.contains_key(c)
    }
    pub fn secret(&self, c: &[u8; 8]) -> Option<[u8; 16]> {
        self.by_commit.get(c).map(|e| e.0)
    }
    pub fn insert(&mut self, c: [u8; 8], s: [u8; 16], now_ms: u64, max: usize) {
        if self.by_commit.contains_key(&c) {
            return;
        }
        self.seq += 1;
        self.by_commit.insert(c, (s, now_ms, self.seq));
        self.by_seq.insert(self.seq, c);
        while self.by_commit.len() > max {
            let Some((&q, &oc)) = self.by_seq.iter().next() else { break };
            self.by_seq.remove(&q);
            self.by_commit.remove(&oc);
        }
    }
    pub fn remove(&mut self, c: &[u8; 8]) {
        if let Some((_, _, q)) = self.by_commit.remove(c) {
            self.by_seq.remove(&q);
        }
    }
    pub fn expire(&mut self, now_ms: u64, life_ms: u64) {
        while let Some((&q, &c)) = self.by_seq.iter().next() {
            let Some(&(_, at, _)) = self.by_commit.get(&c) else {
                self.by_seq.remove(&q);
                continue;
            };
            if now_ms.saturating_sub(at) <= life_ms {
                break;
            }
            self.by_seq.remove(&q);
            self.by_commit.remove(&c);
        }
    }
    /// Newest first: `(commit, secret)`.
    pub fn newest(&self, n: usize) -> Vec<([u8; 8], [u8; 16])> {
        self.by_seq.values().rev().take(n).filter_map(|c| self.by_commit.get(c).map(|e| (*c, e.0))).collect()
    }
}
