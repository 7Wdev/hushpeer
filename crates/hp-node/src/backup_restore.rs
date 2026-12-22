//! M5a §6.3 step 1 (step 6e): a restored device's search for its backups. Which tags it looks for,
//! which pieces it asks of which holder, and what it makes of the answers. Pure: the engine sends
//! the asks, applies what is found (`hp_identity::restore`) and ends the search.
//!
//! **What is looked for.** For each week of `RECOVERY_LOOKBACK_WEEKS`: the version 1 copy's tag,
//! and the version 2 blob's piece 0. Piece 0 names the count, and so the tags of the others, which
//! are asked of the same holder only.
//!
//! **A holder may lie.** A piece alone proves nothing; only the whole blob is authenticated. So:
//! - at most [`SETS_MAX`] sets are collected at once, one per holder, and [`QUEUE_MAX`] first
//!   pieces wait, which bounds the memory;
//! - a set that gets no piece for [`SET_IDLE_MS`], or is not whole after [`SET_WHOLE_MS`], is
//!   dropped, so no holder keeps a place;
//! - a set that does not open, a piece that does not fit, or a set dropped for time is a strike;
//!   after [`STRIKES_MAX`] nothing more is asked of that holder;
//! - the next set is that of the holder that failed least and was asked least, so one that offers
//!   many weeks goes behind one that offers its first;
//! - at most [`TRIES_MAX`] sets are begun in one search, which bounds the traffic.
//!
//! A blob that opened is not fetched again from another holder: the same piece 0 is the same post.
//! While it has not opened, two holders at most are asked for the same one.
//!
//! Nothing here logs.
//!
//! **Unfinished (6e step 4, paused 2026-12-22):** not in `lib.rs` yet, no tests, not used by the
//! engine. What is left is in `docs/HANDOFF.md`.

use std::collections::{BTreeMap, BTreeSet};

use hp_crypto::hash;
use hp_identity::backup::{week_of, Backup, PieceCollector, RecoveryKeys, V2Offer, V2Restore};
use hp_wire::backup::BackupPiece;
use hp_wire::consts::RECOVERY_LOOKBACK_WEEKS;

/// Sets collected at once, of at most 525 KB each (node-local, as all below).
const SETS_MAX: usize = 4;
/// First pieces that wait for a place, of at most 7.2 KB each.
const QUEUE_MAX: usize = 32;
/// Pieces asked of one holder and not answered yet.
const ASK_WINDOW: usize = 16;
/// A set without a new piece for this long is dropped.
const SET_IDLE_MS: u64 = 15_000;
/// A set not whole after this long is dropped: 512 KiB at 70 kbit/s.
const SET_WHOLE_MS: u64 = 60_000;
/// Failed sets after which a holder is not asked any more.
const STRIKES_MAX: u32 = 2;
/// Sets begun in one search.
const TRIES_MAX: u32 = 128;
/// Holders whose failures are remembered.
const HOLDERS_MAX: usize = 256;

/// Whoever answered: the link it came on.
pub(crate) type Holder = u64;
type Tag = [u8; 8];

/// What an answer gave.
pub(crate) enum Found {
    /// The version 1 copy of `week`: the accounts it blocks.
    V1 { week: u32, blocked: Vec<[u8; 32]> },
    /// A whole version 2 blob that opened: in `V2Restore::best`.
    V2(Box<V2Restore>),
}

/// A set under way.
struct Set {
    holder: Holder,
    week: u32,
    first: [u8; 32],
    collector: PieceCollector,
    /// Not asked yet, the next one last.
    to_ask: Vec<Tag>,
    asked: BTreeSet<Tag>,
    begun_ms: u64,
    last_ms: u64,
}

/// A first piece that waits for a place.
struct Waiting {
    holder: Holder,
    week: u32,
    first: [u8; 32],
    piece0: BackupPiece,
    order: u64,
}

#[derive(Clone, Copy, Default)]
struct Record {
    strikes: u32,
    sets: u32,
}

/// The search's memory. A restart begins it anew; what was applied is in the store.
pub(crate) struct Search {
    v1: BTreeMap<Tag, u32>,
    v2: BTreeMap<Tag, u32>,
    sets: Vec<Set>,
    queue: Vec<Waiting>,
    holders: BTreeMap<Holder, Record>,
    /// First pieces of the blobs that opened, and the version 1 copies read.
    opened: BTreeSet<[u8; 32]>,
    tries: u32,
    order: u64,
}

impl Search {
    pub fn new(keys: &RecoveryKeys, now: u64) -> Self {
        let weeks = (0..RECOVERY_LOOKBACK_WEEKS).filter_map(|k| week_of(now).checked_sub(k));
        Self {
            v1: weeks.clone().map(|w| (keys.tag(w), w)).collect(),
            v2: weeks.map(|w| (keys.piece_tag(w, 0), w)).collect(),
            sets: Vec::new(),
            queue: Vec::new(),
            holders: BTreeMap::new(),
            opened: BTreeSet::new(),
            tries: 0,
            order: 0,
        }
    }

    /// The tags whose holders are sought: every week's version 1 copy and piece 0.
    pub fn tags(&self) -> Vec<Tag> {
        self.v1.keys().chain(self.v2.keys()).copied().collect()
    }

    /// `holder` answered `tag` with `bytes`. Anything not looked for is ignored.
    pub fn answer(&mut self, keys: &RecoveryKeys, account_id: &[u8; 32], holder: Holder, tag: &Tag, bytes: &[u8], now: u64) -> Option<Found> {
        if let Some(&week) = self.v1.get(tag) {
            return self.v1_copy(keys, tag, week, bytes);
        }
        if let Some(&week) = self.v2.get(tag) {
            self.first_piece(keys, holder, week, bytes, now);
            return None;
        }
        self.piece(keys, account_id, holder, tag, bytes, now)
    }

    /// `holder`'s link went down: what it was asked is not coming. Not a strike: a link can fail.
    pub fn gone(&mut self, holder: Holder) {
        self.sets.retain(|s| s.holder != holder);
        self.queue.retain(|w| w.holder != holder);
    }

    /// Drops what took too long, gives free places away, and returns the pieces to ask now, each
    /// holder's together.
    pub fn asks(&mut self, keys: &RecoveryKeys, now: u64) -> Vec<(Holder, Vec<Tag>)> {
        let late = |s: &Set| {
            // a clock set back must not keep a set for good
            let since = |t: u64| if t > now { u64::MAX } else { now - t };
            since(s.last_ms) >= SET_IDLE_MS || since(s.begun_ms) >= SET_WHOLE_MS
        };
        for h in self.sets.iter().filter(|s| late(s)).map(|s| s.holder).collect::<Vec<_>>() {
            self.fail(h);
        }
        self.fill(keys, now);
        let mut out = Vec::new();
        for s in &mut self.sets {
            let mut ask = Vec::new();
            while s.asked.len() < ASK_WINDOW
                && let Some(t) = s.to_ask.pop()
            {
                s.asked.insert(t);
                ask.push(t);
            }
            if !ask.is_empty() {
                out.push((s.holder, ask));
            }
        }
        out
    }

    fn v1_copy(&mut self, keys: &RecoveryKeys, tag: &Tag, week: u32, bytes: &[u8]) -> Option<Found> {
        let h = hash(bytes);
        if self.opened.contains(&h) {
            return None;
        }
        // it is sealed for its tag: nothing but the account's own copy opens
        let plain = zeroize::Zeroizing::new(keys.open(tag, bytes)?);
        let b = Backup::decode(&plain).ok()?;
        self.opened.insert(h);
        Some(Found::V1 { week, blocked: b.blocked.clone() })
    }

    fn first_piece(&mut self, keys: &RecoveryKeys, holder: Holder, week: u32, bytes: &[u8], now: u64) {
        let Ok(piece0) = BackupPiece::decode(bytes) else { return self.strike(holder) };
        if piece0.index != 0 {
            return self.strike(holder);
        }
        let first = hash(bytes);
        let same = |h: Holder, w: u32| (h, w) == (holder, week);
        if self.opened.contains(&first) || self.record(holder).strikes >= STRIKES_MAX || self.sets.iter().any(|s| same(s.holder, s.week)) || self.queue.iter().any(|q| same(q.holder, q.week)) {
            return;
        }
        self.order += 1;
        self.queue.push(Waiting { holder, week, first, piece0, order: self.order });
        self.fill(keys, now);
        // over the limit the last in line goes, never the one that is next
        if self.queue.len() > QUEUE_MAX
            && let Some(i) = (0..self.queue.len()).max_by_key(|&i| self.place(i))
        {
            self.queue.swap_remove(i);
        }
    }

    fn piece(&mut self, keys: &RecoveryKeys, account_id: &[u8; 32], holder: Holder, tag: &Tag, bytes: &[u8], now: u64) -> Option<Found> {
        let i = self.sets.iter().position(|s| s.holder == holder && s.asked.contains(tag))?;
        let whole = {
            let s = self.sets.get_mut(i)?;
            s.asked.remove(tag);
            s.last_ms = now;
            BackupPiece::decode(bytes).ok().and_then(|p| s.collector.add(tag, p).ok())
        };
        match whole {
            Some(false) => None,
            Some(true) => {
                let s = self.sets.swap_remove(i);
                let mut got = V2Restore::default();
                match s.collector.finish(keys, account_id, &mut got) {
                    V2Offer::Kept | V2Offer::Replaced => {
                        self.opened.insert(s.first);
                        // the same post from others is not needed any more
                        self.queue.retain(|q| q.first != s.first);
                        self.sets.retain(|q| q.first != s.first);
                        Some(Found::V2(Box::new(got)))
                    }
                    _ => {
                        self.strike(holder);
                        None
                    }
                }
            }
            None => {
                self.fail(holder);
                None
            }
        }
    }

    fn record(&self, h: Holder) -> Record {
        self.holders.get(&h).copied().unwrap_or_default()
    }

    /// A set of `holder` failed: it is dropped, and counts against the holder.
    fn fail(&mut self, holder: Holder) {
        self.sets.retain(|s| s.holder != holder);
        self.strike(holder);
    }

    fn strike(&mut self, holder: Holder) {
        // a holder forgotten here starts anew; the tries of the search still end
        if self.holders.len() >= HOLDERS_MAX && !self.holders.contains_key(&holder) {
            self.holders.pop_first();
        }
        let r = self.holders.entry(holder).or_default();
        r.strikes += 1;
        if r.strikes >= STRIKES_MAX {
            self.queue.retain(|q| q.holder != holder);
        }
    }

    /// Where waiting piece `i` stands in line: the holder that failed least first, then the one
    /// asked least, then in the order of arrival.
    fn place(&self, i: usize) -> (u32, u32, u64) {
        let Some(q) = self.queue.get(i) else { return (u32::MAX, u32::MAX, u64::MAX) };
        let r = self.record(q.holder);
        (r.strikes, r.sets, q.order)
    }

    /// Gives the free places to the first in line: one set per holder, and at most two holders
    /// for the same post.
    fn fill(&mut self, keys: &RecoveryKeys, now: u64) {
        while self.sets.len() < SETS_MAX && self.tries < TRIES_MAX {
            let fits = |q: &Waiting| self.sets.iter().all(|s| s.holder != q.holder) && self.sets.iter().filter(|s| s.first == q.first).count() < 2;
            let Some(i) = (0..self.queue.len()).filter(|&i| self.queue.get(i).is_some_and(fits)).min_by_key(|&i| self.place(i)) else { return };
            let q = self.queue.swap_remove(i);
            self.tries += 1;
            if self.holders.len() >= HOLDERS_MAX && !self.holders.contains_key(&q.holder) {
                self.holders.pop_first();
            }
            self.holders.entry(q.holder).or_default().sets += 1;
            match PieceCollector::start(keys, q.week, q.piece0) {
                Ok((collector, mut rest)) => {
                    // asked from the end, so in the pieces' order
                    rest.reverse();
                    self.sets.push(Set { holder: q.holder, week: q.week, first: q.first, collector, to_ask: rest, asked: BTreeSet::new(), begun_ms: now, last_ms: now });
                }
                Err(_) => self.strike(q.holder),
            }
        }
    }
}
