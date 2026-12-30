//! The account-state stream of a device link (M5a §2.5 step 3, §7.3), pure: E's [`StateWriter`]
//! and N's [`StateReader`]. Reading the items out of E's store and writing them into N's new
//! store is the next layer; this one fixes the order, the padding and the `End` check.
//!
//! - **Order** (§7.3): kinds in the order of the table, except that a contact's records
//!   (`Contact`, then at most one `ContactManifest`, then its `ContactPrekey`s, then at most two
//!   `ContactAks`, all for that contact's `account_id`) and an invite's (`Invite`, then its
//!   `InvitePrekey`s) come together, the row first. `RootSeed`, `OwnManifest` and `SyncClock`
//!   come once; `RootSeed` and `OwnManifest` and at least one `OwnPrekey` and `OwnAks` must be
//!   there. No contact or invite comes twice. `LinkedBy` (kind 23, E's own device) comes exactly
//!   once, the very next record after `OwnManifest`, and names a device of that manifest (orch,
//!   issue #1, 7925413089); that it is not N is N's check ([`crate::transfer`]).
//! - **Padding** comes just before `End`, so the stream's length (the encodings `kind ‖ ver ‖ len
//!   ‖ body` of every record, `End` included) is a multiple of `DEVLINK_STATE_PAD_STEP`. A LAN
//!   observer sees the size in 64 KiB steps, not the contact count. Padding is cut into records
//!   of at most [`PAD_RECORD_MAX`] so each fits in one `Sealed`. *Provisional, for orch:* the
//!   length counted is the records', not the sealed messages'.
//! - **`End { count, hash }`** is last: the number of records before it and the BLAKE3 hash of
//!   their encodings, padding included. Nothing may follow it.
//!
//! Any record out of order or not matching makes the reader fail with `BadRecord` (the session
//! aborts, §2.6), and it stays failed.

use std::collections::HashSet;

use hp_crypto::StreamHash;
use hp_wire::consts::{DEVLINK_RECORD_HEADER_LEN, DEVLINK_SEALED_PLAIN_MAX, DEVLINK_STATE_PAD_STEP, DEVLINK_VERSION};
use hp_wire::devlink::{state_kind as k, AbortReason, Record, SealedInner};
use hp_wire::devrecord::StateItem;

use crate::error::{IdentityError, Result};

/// The largest padding body in one record.
pub const PAD_RECORD_MAX: usize = 32 * 1024;

/// What one `StateRecords` message holds: `inner_type (1) ‖ count (2) ‖ records`.
const MSG_HEAD: usize = 1 + 2;

fn bad() -> IdentityError {
    IdentityError::LinkAborted(AbortReason::BadRecord)
}

/// The count, length and running BLAKE3 hash of the record encodings so far.
struct Tally {
    h: StreamHash,
    count: u32,
    len: usize,
}

impl Tally {
    fn new() -> Self {
        Self { h: StreamHash::new(), count: 0, len: 0 }
    }

    fn add(&mut self, rec: &Record) -> Result<()> {
        let len = u32::try_from(rec.body.len()).map_err(|_| bad())?;
        self.h.update(&[rec.kind, DEVLINK_VERSION]);
        self.h.update(&len.to_be_bytes());
        self.h.update(&rec.body);
        self.count = self.count.checked_add(1).ok_or_else(bad)?;
        self.len = self.len.checked_add(DEVLINK_RECORD_HEADER_LEN + rec.body.len()).ok_or_else(bad)?;
        Ok(())
    }

    fn hash(&self) -> [u8; 32] {
        self.h.finish()
    }
}

// ------------------------------------------------------------------------------------- order

/// The order check shared by writer and reader, so E never sends what N refuses.
#[derive(Default)]
struct Order {
    /// The last record's kind.
    last: u8,
    /// The last kind that is not inside a contact's or an invite's group: the table order is
    /// checked against it.
    top: u8,
    seen_root: bool,
    seen_manifest: bool,
    /// The devices of `OwnManifest`, which `LinkedBy` must name one of.
    manifest_devices: Vec<[u8; 16]>,
    seen_linked_by: bool,
    own_prekeys: u32,
    own_aks: u32,
    seen_clock: bool,
    /// The contact whose records may follow, and how many manifests and AKS it had.
    contact: Option<([u8; 32], u8, u8)>,
    invite: Option<[u8; 8]>,
    contacts: HashSet<[u8; 32]>,
    invites: HashSet<[u8; 8]>,
    padding: bool,
    ended: bool,
}

/// A kind's place in the table; `Padding` sits between `DeviceLabel` and `End`, `SyncGone`
/// (kind 22) just after `SyncLww`, `Op` (kind 24) just after that, and `LinkedBy` (kind 23) just after
/// `OwnManifest`.
fn rank(kind: u8) -> u16 {
    match kind {
        k::PADDING => u16::from(k::DEVICE_LABEL) * 3 + 1,
        k::SYNC_GONE => u16::from(k::SYNC_LWW) * 3 + 1,
        k::OP => u16::from(k::SYNC_LWW) * 3 + 2,
        k::LINKED_BY => u16::from(k::OWN_MANIFEST) * 3 + 1,
        _ => u16::from(kind) * 3,
    }
}

impl Order {
    fn check(&mut self, item: &StateItem) -> Result<()> {
        let kind = item.kind();
        if self.ended || (self.padding && kind != k::PADDING && kind != k::END) {
            return Err(bad());
        }
        // A contact's and an invite's records follow their row; everything else is in table order.
        let in_group = match item {
            StateItem::ContactManifest(m) => {
                let Some((id, man, aks)) = self.contact.as_mut() else { return Err(bad()) };
                if m.account_id != *id || *man > 0 || *aks > 0 || self.last > k::CONTACT_MANIFEST {
                    return Err(bad());
                }
                *man += 1;
                true
            }
            StateItem::ContactPrekey { account_id, .. } => {
                let Some((id, _, aks)) = self.contact.as_ref() else { return Err(bad()) };
                if account_id != id || *aks > 0 {
                    return Err(bad());
                }
                true
            }
            StateItem::ContactAks { account_id, .. } => {
                let Some((id, _, aks)) = self.contact.as_mut() else { return Err(bad()) };
                if account_id != id || *aks >= 2 {
                    return Err(bad());
                }
                *aks += 1;
                true
            }
            StateItem::InvitePrekey { invite_tag, .. } => {
                if self.invite.as_ref() != Some(invite_tag) {
                    return Err(bad());
                }
                true
            }
            _ => false,
        };
        if !in_group {
            if rank(kind) < rank(self.top) {
                return Err(bad());
            }
            self.top = kind;
            self.contact = None;
            self.invite = None;
        }
        match item {
            StateItem::RootSeed(_) => {
                if self.seen_root || self.last != 0 {
                    return Err(bad());
                }
                self.seen_root = true;
            }
            StateItem::OwnManifest(m) => {
                if !self.seen_root || self.seen_manifest {
                    return Err(bad());
                }
                self.seen_manifest = true;
                self.manifest_devices = m.devices.iter().map(|d| d.device_id).collect();
            }
            StateItem::LinkedBy(d) => {
                if self.last != k::OWN_MANIFEST || self.seen_linked_by || !self.manifest_devices.contains(d) {
                    return Err(bad());
                }
                self.seen_linked_by = true;
            }
            StateItem::OwnPrekey(_) | StateItem::OwnAks(_) if !self.seen_manifest => return Err(bad()),
            StateItem::OwnPrekey(_) => self.own_prekeys += 1,
            StateItem::OwnAks(_) => self.own_aks += 1,
            StateItem::Contact(c) => {
                if !self.contacts.insert(c.account_id) {
                    return Err(bad());
                }
                self.contact = Some((c.account_id, 0, 0));
            }
            StateItem::Invite(i) => {
                if !self.invites.insert(i.invite_tag) {
                    return Err(bad());
                }
                self.invite = Some(i.invite_tag);
            }
            StateItem::SyncClock(_) => {
                if self.seen_clock {
                    return Err(bad());
                }
                self.seen_clock = true;
            }
            StateItem::Padding(_) => self.padding = true,
            StateItem::End { .. } => {
                if !(self.seen_root && self.seen_manifest && self.seen_linked_by && self.own_prekeys > 0 && self.own_aks > 0) {
                    return Err(bad());
                }
                self.ended = true;
            }
            _ => {}
        }
        // `LinkedBy` is the very next record after `OwnManifest`.
        if self.last == k::OWN_MANIFEST && kind != k::LINKED_BY {
            return Err(bad());
        }
        // The account's own part comes before anything else.
        if kind > k::OWN_AKS && kind != k::PADDING && kind != k::LINKED_BY && !(self.seen_root && self.seen_manifest && self.own_prekeys > 0 && self.own_aks > 0) {
            return Err(bad());
        }
        self.last = kind;
        Ok(())
    }
}

// -------------------------------------------------------------------------------- E: writing

/// E's side: items in, records out, then padding and `End`.
pub struct StateWriter {
    order: Order,
    tally: Tally,
}

impl core::fmt::Debug for StateWriter {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "StateWriter({} records)", self.tally.count)
    }
}

impl Default for StateWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl StateWriter {
    pub fn new() -> Self {
        Self { order: Order::default(), tally: Tally::new() }
    }

    /// One item, in stream order. `Padding` and `End` are refused here: [`Self::finish`] adds them.
    pub fn push(&mut self, item: &StateItem) -> Result<Record> {
        if matches!(item, StateItem::Padding(_) | StateItem::End { .. }) {
            return Err(IdentityError::InvalidInput("padding and End are added by finish"));
        }
        self.order.check(item)?;
        let rec = item.to_record()?;
        self.tally.add(&rec)?;
        Ok(rec)
    }

    /// The padding records and `End`, so the whole stream is a multiple of
    /// `DEVLINK_STATE_PAD_STEP`.
    pub fn finish(mut self) -> Result<Vec<Record>> {
        let mut out = Vec::new();
        for body in pad_bodies(self.tally.len + END_RECORD_LEN) {
            let item = StateItem::Padding(body);
            self.order.check(&item)?;
            let rec = item.to_record()?;
            self.tally.add(&rec)?;
            out.push(rec);
        }
        let end = StateItem::End { count: self.tally.count, hash: self.tally.hash() };
        self.order.check(&end)?;
        let rec = end.to_record()?;
        self.tally.add(&rec)?;
        debug_assert_eq!(self.tally.len % DEVLINK_STATE_PAD_STEP, 0);
        out.push(rec);
        Ok(out)
    }
}

/// The `End` record's encoding: header, `count (4)`, `hash (32)`.
const END_RECORD_LEN: usize = DEVLINK_RECORD_HEADER_LEN + 4 + 32;

/// The padding bodies that bring a stream of `used` bytes (`End` included) to the next multiple
/// of `DEVLINK_STATE_PAD_STEP`. Each record costs its header too, so a gap smaller than one header
/// is carried on to the step after; no body exceeds [`PAD_RECORD_MAX`].
pub fn pad_bodies(used: usize) -> Vec<usize> {
    const H: usize = DEVLINK_RECORD_HEADER_LEN;
    let mut gap = (DEVLINK_STATE_PAD_STEP - used % DEVLINK_STATE_PAD_STEP) % DEVLINK_STATE_PAD_STEP;
    if gap > 0 && gap < H {
        gap += DEVLINK_STATE_PAD_STEP;
    }
    let mut out = Vec::new();
    while gap > 0 {
        let mut body = (gap - H).min(PAD_RECORD_MAX);
        // Never leave a remainder too small for its own header.
        let rest = gap - H - body;
        if rest > 0 && rest < H {
            body -= H;
        }
        gap -= H + body;
        out.push(body);
    }
    out
}

/// Packs records into `StateRecords` messages in order, each as full as one `Sealed` allows.
pub fn pack(records: Vec<Record>) -> Result<Vec<SealedInner>> {
    let mut out = Vec::new();
    let mut cur: Vec<Record> = Vec::new();
    let mut size = MSG_HEAD;
    for rec in records {
        let need = DEVLINK_RECORD_HEADER_LEN + rec.body.len();
        if MSG_HEAD + need > DEVLINK_SEALED_PLAIN_MAX {
            return Err(bad());
        }
        if size + need > DEVLINK_SEALED_PLAIN_MAX || cur.len() == usize::from(u16::MAX) {
            out.push(SealedInner::StateRecords(core::mem::take(&mut cur)));
            size = MSG_HEAD;
        }
        size += need;
        cur.push(rec);
    }
    if !cur.is_empty() {
        out.push(SealedInner::StateRecords(cur));
    }
    Ok(out)
}

// -------------------------------------------------------------------------------- N: reading

/// What one record did on N.
pub enum Read {
    /// An item to store.
    Item(Box<StateItem>),
    /// Padding: nothing to store.
    Padding,
    /// `End` matched: the stream is complete; send `Stored { hash }`.
    End { hash: [u8; 32] },
}

/// N's side: checks every record's body, the order, the count and the hash.
pub struct StateReader {
    order: Order,
    tally: Tally,
    failed: bool,
}

impl core::fmt::Debug for StateReader {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "StateReader({} records)", self.tally.count)
    }
}

impl Default for StateReader {
    fn default() -> Self {
        Self::new()
    }
}

impl StateReader {
    pub fn new() -> Self {
        Self { order: Order::default(), tally: Tally::new(), failed: false }
    }

    pub fn push(&mut self, rec: &Record) -> Result<Read> {
        if self.failed {
            return Err(bad());
        }
        self.failed = true;
        let item = StateItem::from_record(rec).map_err(|_| bad())?;
        self.order.check(&item)?;
        let read = match item {
            StateItem::End { count, hash: h } => {
                let want = self.tally.hash();
                let ok = count == self.tally.count && subtle::ConstantTimeEq::ct_eq(&want[..], &h[..]).into();
                if !ok {
                    return Err(bad());
                }
                Read::End { hash: want }
            }
            StateItem::Padding(_) => Read::Padding,
            other => Read::Item(Box::new(other)),
        };
        self.tally.add(rec)?;
        self.failed = false;
        Ok(read)
    }

    /// Whether `End` has been read.
    pub fn done(&self) -> bool {
        self.order.ended
    }
}
