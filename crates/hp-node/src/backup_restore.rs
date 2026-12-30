//! M5a §6.3 step 1 (step 6e): a restored device's search for its backups. Which tags it looks for,
//! which pieces it asks of which holder, and what it makes of the answers. Pure: the engine sends
//! the asks, applies what is found (`hp_identity::restore`) and ends the search.
//!
//! **What is looked for.** For each week of `RECOVERY_LOOKBACK_WEEKS`: the version 1 copy's tag,
//! and the version 2 blob's piece 0. Piece 0 names the count, and so the tags of the others, which
//! are asked of the same holder only. The engine asks for these first tags again and again while
//! the search lasts, so whatever is dropped here comes back.
//!
//! **A holder may lie.** A piece alone proves nothing; only the whole blob is authenticated. So:
//! - at most [`SETS_MAX`] sets are collected at once, one per holder, and [`QUEUE_MAX`] first
//!   pieces wait, which bounds the memory; [`PIECES_IN_MAX`] bounds the traffic, and is given out
//!   over the search's time ([`SHARES`]): who burns it burns the present minute's only, and an
//!   honest holder that comes on later has its turn at the next;
//! - **who is next:** the holder that lied least, then the one that had the fewest places, counting
//!   those it waits for already. So one that offers many weeks stands behind one that offers its
//!   first, in the line and when the line is full;
//! - **a slow set keeps its place only as long as nobody needs it** ([`Search::late`]). A holder
//!   that drips costs the next one [`GRACE_MS`]; an honest holder on a slow link loses nothing when
//!   it is alone, and has more time at each try when it is not. Being slow is no lie: an attacker
//!   can make a link slow;
//! - **a lie** is a piece that the holder of the first one hasn't got. The holder then waits, twice
//!   as long each time ([`BACKOFF_MS`]). It is never shut out: a newer post may have taken the
//!   place of the one being fetched;
//! - **a set that does not open** says little about its holder: an honest mailbox gives what another
//!   of its owners filed under the account's tags. So it is no lie. What waits twice as long each
//!   time is that very set (its first piece) at this holder, and the holder itself only a little,
//!   and longer after every [`BAD_STEP`] of them ([`Search::bad`]). *Never for all holders at
//!   once:* a liar can give the true first piece and forge the rest, and no other holder may lose
//!   the account's own set by that;
//! - a first piece that is none says nothing about its holder: an anchor caches what a stranger
//!   gives it under any tag.
//!
//! **A holder may have several sets under one tag**, and gives them in turn, the next one at each
//! question for the first piece; the further pieces are of the set whose first piece was asked for
//! last (`engine/serving.rs`). So:
//! - while a set is fetched, its holder is asked for no first piece ([`Search::busy`]);
//! - when one is done, opened or not, or a first piece is of no use, the holder is asked again for
//!   the first piece ([`Lap`]), until there is one to try or all have had their turn. `k` sets of
//!   others cost `k` tries, not the backup;
//! - what waits for its place is asked for again before it is fetched, unless it is the last that
//!   its holder gave.
//!
//! A blob that opened is not fetched again from another holder: the same piece 0 is the same post.
//! While it has not opened, two holders at most are asked for the same one.
//!
//! *Residual:* a holder is a link, so one that comes back on a new link starts anew. Many links of
//! one attacker that knows the tags (a mailbox does) can keep an honest holder waiting for
//! [`GRACE_MS`] per place, or until the next minute's share when they spent this one's, and past
//! [`QUEUE_MAX`] out of the line until the next round.
//!
//! Nothing here logs.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use hp_crypto::hash;
use hp_identity::backup::{week_of, Backup, PieceCollector, RecoveryKeys, V2Restore};
use hp_identity::restore::RESTORE_SEARCH_MS;
use hp_wire::backup::BackupPiece;
use hp_wire::consts::{BACKUP_PIECES_MAX, BACKUP_PIECE_DATA_MAX, BACKUP_V2_STEP, RECOVERY_LOOKBACK_WEEKS};

/// Sets collected at once, of at most 525 KB each (node-local, as all below).
const SETS_MAX: usize = 4;
/// First pieces that wait for a place, of at most 7.2 KB each.
const QUEUE_MAX: usize = 32;
/// Pieces asked of one holder and not answered yet.
const ASK_WINDOW: usize = 16;
/// Holders asked for the same post at once.
const SAME_MAX: usize = 2;
/// A set is late once it is older than this and [`PIECE_MS`] for each piece it has.
const GRACE_MS: u64 = 15_000;
/// One piece at 72 kbit/s.
const PIECE_MS: u64 = 800;
/// How long a holder waits after its first lie, and at most.
const BACKOFF_MS: u64 = 5_000;
const BACKOFF_MAX_MS: u64 = 320_000;
/// Sets of one holder that did not open until it waits twice as long: 8 of them cost a minute,
/// and one link alone cannot burn a share.
const BAD_STEP: u32 = 4;
/// Sets that did not open and are remembered, of all holders.
const BADS_MAX: usize = 512;
/// First pieces that one holder is asked for on end under one tag.
const LAP_MAX: usize = 64;
/// Pieces taken in one search (67 MB): 128 of the largest blobs.
const PIECES_IN_MAX: usize = 128 * BACKUP_PIECES_MAX;
/// Into how many equal shares that is cut: one at the start and one after each tenth of the search.
/// What a share leaves goes to the next.
const SHARES: u64 = 10;
const SHARE_MS: u64 = RESTORE_SEARCH_MS / SHARES;
/// The pieces of the smallest blob (§6.2, padding).
const PIECES_MIN: usize = BACKUP_V2_STEP.div_ceil(BACKUP_PIECE_DATA_MAX);
/// Holders whose record is kept.
const HOLDERS_MAX: usize = 256;

/// Whoever answered: the link it came on.
pub(crate) type Holder = u64;
type Tag = [u8; 8];

/// What an answer gave.
pub(crate) enum Found {
    /// The version 1 copy of `week`: the accounts it blocks.
    V1 { week: u32, blocked: Vec<[u8; 32]> },
    /// A whole version 2 blob that opened: in `V2Restore::best`. Whether it is newer than the one
    /// the restore stands on is the caller's to see.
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
    got: u64,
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
    /// The last first piece its holder gave: what it has further is of this set.
    last: bool,
}

#[derive(Clone, Copy, Default)]
struct Record {
    lies: u32,
    /// Sets that did not open.
    bad: u32,
    /// Places it had.
    sets: u32,
    /// No new place before this.
    wait_until_ms: u64,
}

/// A set that did not open, at one holder.
struct Bad {
    tries: u32,
    /// Not tried again before this.
    until_ms: u64,
}

/// One holder's first pieces under one tag, asked for one after the other.
struct Lap {
    /// Those that came, and from when each may be tried.
    seen: Vec<([u8; 32], u64)>,
    asks: usize,
    /// One is asked for.
    open: bool,
    last_ms: u64,
}

/// The search's memory. A restart begins it anew; what was applied is in the store.
pub(crate) struct Search {
    week: u32,
    v1: BTreeMap<Tag, u32>,
    v2: BTreeMap<Tag, u32>,
    sets: Vec<Set>,
    queue: Vec<Waiting>,
    holders: BTreeMap<Holder, Record>,
    bads: BTreeMap<(Holder, [u8; 32]), Bad>,
    laps: BTreeMap<(Holder, u32), Lap>,
    /// First pieces to ask for now.
    ask_first: Vec<(Holder, u32)>,
    /// First pieces of the blobs that opened, and the version 1 copies read.
    opened: BTreeSet<[u8; 32]>,
    pieces_in: usize,
    /// Shares of [`PIECES_IN_MAX`] given out, and when the last one was.
    shares: u64,
    share_ms: u64,
    order: u64,
    /// See [`Search::heard`]; `None`: the time itself.
    heard_ms: Option<u64>,
}

impl Search {
    pub fn new(keys: &RecoveryKeys, now: u64) -> Self {
        let mut s = Self {
            week: week_of(now),
            v1: BTreeMap::new(),
            v2: BTreeMap::new(),
            sets: Vec::new(),
            queue: Vec::new(),
            holders: BTreeMap::new(),
            bads: BTreeMap::new(),
            laps: BTreeMap::new(),
            ask_first: Vec::new(),
            opened: BTreeSet::new(),
            pieces_in: 0,
            shares: 1,
            share_ms: now,
            order: 0,
            heard_ms: None,
        };
        for w in s.week.saturating_sub(RECOVERY_LOOKBACK_WEEKS - 1)..=s.week {
            s.look_in(keys, w);
        }
        s
    }

    /// Whatever came before `heard` has been told here (`Engine::heard`).
    pub fn heard(&mut self, heard: u64) {
        self.heard_ms = Some(heard);
    }

    /// The time that the waits for a holder go by. An answer that lies in the queue of a slow device is not
    /// the holder's fault: taken for one that drips, the only mailbox would lose its place, and its set would
    /// begin anew.
    fn told(&self, now: u64) -> u64 {
        self.heard_ms.map_or(now, |h| h.min(now))
    }

    fn look_in(&mut self, keys: &RecoveryKeys, week: u32) {
        self.v1.insert(keys.tag(week), week);
        self.v2.insert(keys.piece_tag(week, 0), week);
    }

    /// The tags whose holders are sought: every week's version 1 copy and piece 0. When the week
    /// turns during the search the new one's come in: another own device's retag moves the blob. The
    /// newest week comes first, and in it the blob: most accounts were in use until the restore.
    pub fn tags(&mut self, keys: &RecoveryKeys, now: u64) -> Vec<Tag> {
        if week_of(now) == self.week.saturating_add(1) {
            self.week = week_of(now);
            self.look_in(keys, self.week);
        }
        let mut v: Vec<(std::cmp::Reverse<u32>, bool, Tag)> = self.v2.iter().map(|(t, w)| (std::cmp::Reverse(*w), false, *t)).chain(self.v1.iter().map(|(t, w)| (std::cmp::Reverse(*w), true, *t))).collect();
        v.sort_unstable();
        v.into_iter().map(|(_, _, t)| t).collect()
    }

    /// The first pieces' among them.
    pub fn firsts(&self) -> Vec<Tag> {
        self.v2.keys().copied().collect()
    }

    /// The holders that must not be asked for first pieces beside what [`Self::asks`] says, or the
    /// further ones would be another set's: a set is being fetched, or will be when its holder has
    /// waited, or its first piece is asked for.
    pub fn busy(&self, now: u64) -> Vec<Holder> {
        let told = self.told(now);
        let sets = self.sets.iter().filter(|s| !stuck(s, told)).map(|s| s.holder);
        let next = self.queue.iter().filter(|q| q.last && self.record(q.holder).wait_until_ms > now && self.bad_until(q.holder, &q.first) <= now).map(|q| q.holder);
        let laps = self.laps.iter().filter(|(_, l)| l.runs(told)).map(|((h, _), _)| *h);
        sets.chain(next).chain(laps).collect::<BTreeSet<_>>().into_iter().collect()
    }

    /// `holder` answered `tag` with `bytes`, or that it holds nothing under it. Anything not
    /// looked for is ignored.
    pub fn answer(&mut self, keys: &RecoveryKeys, account_id: &[u8; 32], holder: Holder, tag: &Tag, bytes: Option<&[u8]>, now: u64) -> Option<Found> {
        match (self.v1.get(tag), self.v2.get(tag)) {
            (Some(&week), _) => self.v1_copy(keys, tag, week, bytes?),
            (_, Some(&week)) => {
                self.first_piece(holder, week, bytes, now);
                None
            }
            _ => self.piece(keys, account_id, holder, tag, bytes, now),
        }
    }

    /// `holder`'s link went down: what it was asked is not coming, and it does not come back under
    /// this number.
    pub fn gone(&mut self, holder: Holder) {
        self.sets.retain(|s| s.holder != holder);
        self.queue.retain(|w| w.holder != holder);
        self.holders.remove(&holder);
        self.bads.retain(|(h, _), _| *h != holder);
        self.laps.retain(|(h, _), _| *h != holder);
        self.ask_first.retain(|(h, _)| *h != holder);
    }

    /// Gives the places away, and returns the pieces to ask now, each holder's together.
    pub fn asks(&mut self, keys: &RecoveryKeys, now: u64) -> Vec<(Holder, Vec<Tag>)> {
        let told = self.told(now);
        // a clock set back must not keep a place, or a holder waiting, for good
        for s in &mut self.sets {
            s.begun_ms = s.begun_ms.min(now);
            s.last_ms = s.last_ms.min(now);
        }
        for r in self.holders.values_mut() {
            r.wait_until_ms = r.wait_until_ms.min(now.saturating_add(BACKOFF_MAX_MS));
        }
        for b in self.bads.values_mut() {
            b.until_ms = b.until_ms.min(now.saturating_add(BACKOFF_MAX_MS));
        }
        for l in self.laps.values_mut() {
            l.last_ms = l.last_ms.min(now);
        }
        self.laps.retain(|_, l| l.runs(told) || now.saturating_sub(l.last_ms) < BACKOFF_MS);
        // counted, not taken from the clock's distance to the start: no share is lost or given twice
        self.share_ms = self.share_ms.min(now);
        while self.shares < SHARES && now.saturating_sub(self.share_ms) >= SHARE_MS {
            self.shares += 1;
            self.share_ms += SHARE_MS;
        }
        let most = PIECES_IN_MAX * self.shares as usize / SHARES as usize;
        while self.pieces_in < most && self.fill(keys, now) {}
        // before any further piece, which is then of that set
        let mut out: Vec<(Holder, Vec<Tag>)> = std::mem::take(&mut self.ask_first).into_iter().map(|(h, w)| (h, vec![keys.piece_tag(w, 0)])).collect();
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

    /// The first tag of the set that `holder` is asked for `tags` of. `None`: they are first ones.
    pub fn first_of(&self, keys: &RecoveryKeys, holder: Holder, tags: &[Tag]) -> Option<Tag> {
        self.sets.iter().find(|s| s.holder == holder && tags.iter().all(|t| s.asked.contains(t))).map(|s| keys.piece_tag(s.week, 0))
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

    fn first_piece(&mut self, holder: Holder, week: u32, bytes: Option<&[u8]>, now: u64) {
        let told = self.told(now);
        let same = |h: Holder, w: u32| (h, w) == (holder, week);
        let Some(bytes) = bytes else {
            self.queue.retain(|q| !same(q.holder, q.week));
            self.laps.remove(&(holder, week));
            return;
        };
        for q in self.queue.iter_mut().filter(|q| q.holder == holder) {
            q.last = false;
        }
        if self.sets.iter().any(|s| same(s.holder, s.week) && !stuck(s, told)) {
            return;
        }
        let first = hash(bytes);
        let piece0 = BackupPiece::decode(bytes).ok().filter(|p| p.index == 0 && usize::from(p.count) >= PIECES_MIN && !self.opened.contains(&first));
        let Some(piece0) = piece0 else {
            // of no use, and what it gave before is not the last any more
            self.queue.retain(|q| !same(q.holder, q.week));
            return self.next_first(holder, week, first, u64::MAX, now);
        };
        if let Some(q) = self.queue.iter_mut().find(|q| same(q.holder, q.week)) {
            // the holder's further pieces are this one's now; it keeps its place in the line
            (q.first, q.piece0, q.last) = (first, piece0, true);
        } else {
            self.order += 1;
            self.queue.push(Waiting { holder, week, first, piece0, order: self.order, last: true });
        }
        // over the limit the last in line goes
        if self.queue.len() > QUEUE_MAX
            && let Some(i) = (0..self.queue.len()).max_by_key(|&i| self.place(i))
        {
            self.queue.swap_remove(i);
        }
        // one never tried goes before every one that didn't open, also when that may be tried again
        if self.bads.contains_key(&(holder, first)) {
            self.next_first(holder, week, first, self.bad_until(holder, &first), now);
        } else if let Some(l) = self.laps.get_mut(&(holder, week)) {
            (l.open, l.last_ms) = (false, now);
        }
    }

    /// `holder` gave a first piece that is of no use, or that didn't open and may be tried again at
    /// `until`: it is asked for the next one, until all have had their turn. Then for as long
    /// again, if it isn't at the one that may be tried first.
    fn next_first(&mut self, holder: Holder, week: u32, first: [u8; 32], until: u64, now: u64) {
        let told = self.told(now);
        // no question between the pieces of a set
        if self.sets.iter().any(|s| s.holder == holder && !stuck(s, told)) {
            return;
        }
        let new = Lap { seen: Vec::new(), asks: 0, open: true, last_ms: now };
        let l = match self.laps.entry((holder, week)) {
            Entry::Vacant(e) => e.insert(new),
            Entry::Occupied(e) => {
                let l = e.into_mut();
                if !l.runs(told) {
                    // an answer that nobody asked for begins none so soon
                    if now.saturating_sub(l.last_ms) < BACKOFF_MS {
                        return;
                    }
                    *l = new;
                }
                l
            }
        };
        l.last_ms = now;
        if l.seen.iter().any(|(f, _)| *f == first) {
            let best = l.seen.iter().map(|(_, u)| *u).min();
            l.open = best.is_some_and(|b| b < until) && l.asks < 2 * l.seen.len();
        } else {
            l.seen.push((first, until));
            l.open = l.seen.len() < LAP_MAX;
        }
        if l.open {
            l.asks += 1;
            self.ask_first.push((holder, week));
        }
    }

    /// Asks `holder` for its first piece of `week`; `done` is the one that was just tried.
    fn ask_anew(&mut self, holder: Holder, week: u32, done: Option<[u8; 32]>, now: u64) {
        let seen = done.map(|f| (f, if self.opened.contains(&f) { u64::MAX } else { self.bad_until(holder, &f) }));
        self.laps.insert((holder, week), Lap { seen: seen.into_iter().collect(), asks: 1, open: true, last_ms: now });
        self.ask_first.push((holder, week));
    }

    fn asked_first(&self, holder: Holder, now: u64) -> bool {
        let told = self.told(now);
        self.laps.range((holder, 0)..=(holder, u32::MAX)).any(|(_, l)| l.runs(told))
    }

    fn piece(&mut self, keys: &RecoveryKeys, account_id: &[u8; 32], holder: Holder, tag: &Tag, bytes: Option<&[u8]>, now: u64) -> Option<Found> {
        let i = self.sets.iter().position(|s| s.holder == holder && s.asked.contains(tag))?;
        let s = self.sets.get_mut(i)?;
        s.asked.remove(tag);
        s.got += 1;
        s.last_ms = now;
        self.pieces_in += usize::from(bytes.is_some());
        let whole = bytes.and_then(|b| BackupPiece::decode(b).ok()).and_then(|p| s.collector.add(tag, p).ok());
        if whole == Some(false) {
            return None;
        }
        let s = self.sets.swap_remove(i);
        if whole == Some(true) {
            return self.whole(keys, account_id, s, now);
        }
        if bytes.is_some() {
            self.bad(holder, s.first, now);
        } else {
            self.lied(holder, now);
        }
        self.ask_anew(holder, s.week, Some(s.first), now);
        None
    }

    fn whole(&mut self, keys: &RecoveryKeys, account_id: &[u8; 32], s: Set, now: u64) -> Option<Found> {
        let mut got = V2Restore::default();
        s.collector.finish(keys, account_id, &mut got);
        if got.best().is_none() {
            self.bad(s.holder, s.first, now);
            self.ask_anew(s.holder, s.week, Some(s.first), now);
            return None;
        }
        self.opened.insert(s.first);
        // the same post from others is not needed any more
        self.queue.retain(|q| q.first != s.first);
        self.sets.retain(|q| q.first != s.first);
        // an older one of the account's may have been filed there too, before the newest
        self.ask_anew(s.holder, s.week, Some(s.first), now);
        Some(Found::V2(Box::new(got)))
    }

    fn record(&self, h: Holder) -> Record {
        self.holders.get(&h).copied().unwrap_or_default()
    }

    fn record_mut(&mut self, h: Holder) -> &mut Record {
        // one forgotten here starts anew, so the one with the fewest lies goes, the oldest link of
        // these; `PIECES_IN_MAX` still ends the search's traffic
        if self.holders.len() >= HOLDERS_MAX
            && !self.holders.contains_key(&h)
            && let Some(&k) = self.holders.iter().min_by_key(|(_, r)| (r.lies, r.bad)).map(|(k, _)| k)
        {
            self.holders.remove(&k);
        }
        self.holders.entry(h).or_default()
    }

    fn lied(&mut self, holder: Holder, now: u64) {
        let r = self.record_mut(holder);
        let wait = BACKOFF_MS.saturating_mul(1 << r.lies.min(16)).min(BACKOFF_MAX_MS);
        r.wait_until_ms = now.saturating_add(wait);
        r.lies = r.lies.saturating_add(1);
    }

    /// The set of `first` that `holder` gave does not open. Whose fault that is nobody knows.
    fn bad(&mut self, holder: Holder, first: [u8; 32], now: u64) {
        let r = self.record_mut(holder);
        let wait = BACKOFF_MS.saturating_mul(1 << (r.bad / BAD_STEP).min(16)).min(BACKOFF_MAX_MS);
        r.wait_until_ms = now.saturating_add(wait);
        r.bad = r.bad.saturating_add(1);
        if self.bads.len() >= BADS_MAX && !self.bads.contains_key(&(holder, first)) {
            // one forgotten here is tried again, so it is one of the holder with the most
            let mut of: BTreeMap<Holder, usize> = BTreeMap::new();
            for (h, _) in self.bads.keys() {
                *of.entry(*h).or_default() += 1;
            }
            let most = of.into_iter().max_by_key(|(_, n)| *n).map(|(h, _)| h);
            if let Some(k) = self.bads.iter().filter(|((h, _), _)| Some(*h) == most).min_by_key(|(_, b)| b.until_ms).map(|(k, _)| *k) {
                self.bads.remove(&k);
            }
        }
        let b = self.bads.entry((holder, first)).or_insert(Bad { tries: 0, until_ms: 0 });
        b.until_ms = now.saturating_add(BACKOFF_MS.saturating_mul(1 << b.tries.min(16)).min(BACKOFF_MAX_MS));
        b.tries = b.tries.saturating_add(1);
    }

    fn bad_until(&self, holder: Holder, first: &[u8; 32]) -> u64 {
        self.bads.get(&(holder, *first)).map_or(0, |b| b.until_ms)
    }

    /// Where waiting piece `i` stands in line, the first is the least.
    fn place(&self, i: usize) -> (u32, u32, u64) {
        let Some(q) = self.queue.get(i) else { return (u32::MAX, u32::MAX, u64::MAX) };
        let r = self.record(q.holder);
        let before = self.queue.iter().filter(|o| o.holder == q.holder && o.order < q.order).count() as u32;
        (r.lies, r.sets.saturating_add(before), q.order)
    }

    /// Whether `s` may lose its place: it is behind the pace. Its holder has more time at every
    /// further try after one that was only too slow, so that one on a slow link comes through beside others at last.
    fn late(&self, s: &Set, now: u64) -> bool {
        let pace = GRACE_MS.saturating_add(s.got.saturating_mul(PIECE_MS));
        let r = self.record(s.holder);
        self.told(now).saturating_sub(s.begun_ms) >= pace.saturating_mul(u64::from(r.sets.saturating_sub(r.lies).saturating_sub(r.bad).max(1)))
    }

    /// Gives one place to the first in line that can have one: free, or that of a late set whose
    /// holder lied no less. `false` if nobody can.
    fn fill(&mut self, keys: &RecoveryKeys, now: u64) -> bool {
        let told = self.told(now);
        let mut line: Vec<usize> = (0..self.queue.len()).collect();
        line.sort_by_key(|&i| self.place(i));
        for i in line {
            let Some(q) = self.queue.get(i) else { continue };
            let r = self.record(q.holder);
            if r.wait_until_ms > now || self.bad_until(q.holder, &q.first) > now || self.asked_first(q.holder, now) {
                continue;
            }
            let same = self.sets.iter().filter(|s| s.first == q.first).count() >= SAME_MAX;
            let mut goes = None;
            if let Some(k) = self.sets.iter().position(|s| s.holder == q.holder) {
                if !self.sets.get(k).is_some_and(|s| stuck(s, told)) {
                    continue;
                }
                goes = Some(k);
            } else if same || self.sets.len() >= SETS_MAX {
                let gives = |s: &Set| (!same || s.first == q.first) && r.lies <= self.record(s.holder).lies && self.late(s, now);
                let Some(k) = self.sets.iter().position(gives) else { continue };
                goes = Some(k);
            }
            if !q.last {
                // it gave another one since: the place is taken when it is back at this tag
                let (h, w) = (q.holder, q.week);
                self.ask_anew(h, w, None, now);
                continue;
            }
            if let Some(k) = goes {
                self.sets.swap_remove(k);
            }
            let q = self.queue.swap_remove(i);
            self.record_mut(q.holder).sets += 1;
            // piece 0 was checked when it came
            if let Ok((collector, mut rest)) = PieceCollector::start(keys, q.week, q.piece0) {
                // asked from the end, so in the pieces' order
                rest.reverse();
                self.sets.push(Set { holder: q.holder, week: q.week, first: q.first, collector, to_ask: rest, asked: BTreeSet::new(), got: 0, begun_ms: now, last_ms: now });
            }
            return true;
        }
        false
    }
}

impl Lap {
    /// Whether the holder's answer may still come.
    fn runs(&self, now: u64) -> bool {
        self.open && now.saturating_sub(self.last_ms) < GRACE_MS
    }
}

/// Its holder sends other first pieces, but none of what it was asked: an ask or an answer got
/// lost, so the holder may have its own place for something new.
fn stuck(s: &Set, now: u64) -> bool {
    now.saturating_sub(s.last_ms) >= GRACE_MS
}

#[cfg(test)]
mod tests;
