//! M5a §6.1 (step 6e, B), the mailbox's side of the backup: the pieces of a post put together
//! until all of them are here, what then becomes of them, and the answer (`MailboxBackupHeld`).
//!
//! **A post comes over one live link** (`backup_send`), whole: when the link goes down, the owner's
//! device starts again on the next one. So an unfinished post is kept in memory only, one per
//! link, and goes with its link. What the mailbox holds is never a mixture of two posts: a whole
//! set takes the place of the held one in one step ([`Sets::store_set`]).
//!
//! **Every whole post and every retag gets an answer,** a refused one too: it names the set the
//! mailbox holds after it. Without it, a refused post would come again on every link. So the
//! pieces of a post that will be refused are counted too, but not kept. Refused are:
//! - a post of an account this device does not serve (any more);
//! - one not newer than the held set by (week, the post's time, the posting device);
//! - one more than a week ahead of this device's clock, by its week or its time: a device whose
//!   clock runs fast must not shut out the owner's others;
//! - one whose hold has ended already, or that is over the owner's quota or the store's cap;
//! - one that comes while [`UNFINISHED_MAX`] others are being put together (offered again later).
//!
//! **No owner keeps the others out** (orch, 8023138057): at most [`UNFINISHED_PER_OWNER`] posts of
//! one owner are kept, its newest in the place of its oldest, on however many links they come. And
//! when all places are taken, a post that had no new piece for [`UNFINISHED_QUIET_MS`] gives its
//! place up. What gives its place up is counted on and answered like any refused post.
//!
//! A piece is taken from any link of the session, not from a bound one alone: the owner may know
//! that a link is bound before the mailbox does. Its answer to the mailbox's offer goes as a
//! message with postage, and the pieces overtake it.
//!
//! A retag moves the held set only if it names that very post (by its time; another own device may
//! have made it): an older set moved to a newer week would shut out a newer post that comes late.
//!
//! Nothing here logs.

use std::collections::BTreeMap;

use hp_identity::backup::week_of;
use hp_store::{PieceOutcome, Store, StoreError};
use hp_wire::backup::BackupPiece;
use hp_wire::consts::RECOVERY_BACKUP_HOLD;
use hp_wire::sync::{MailboxBackup, MailboxBackupHeld, MailboxBackupRetag};

type Acc = [u8; 32];
type Dev = [u8; 16];
/// A piece as the mailbox files it: its tag, and the encoded `BackupPiece`.
type Piece = ([u8; 8], Vec<u8>);

/// Posts put together at once on this device, at most about 4 MiB (node-local; orch, 7969634348).
pub(crate) const UNFINISHED_MAX: usize = 8;
/// Of these, posts of one owner (node-local; orch, 8023138057).
pub(crate) const UNFINISHED_PER_OWNER: usize = 2;
/// After this long without a new piece a post gives its place to another one, once all are taken
/// (node-local; orch, 8023138057).
pub(crate) const UNFINISHED_QUIET_MS: u64 = 60_000;

const WEEK_MS: u64 = 7 * 86_400_000;

/// Until when a set under `week`'s tags is held: `RECOVERY_BACKUP_HOLD` after the week ends
/// (`week_of`: weeks start on Mondays, the epoch was a Thursday).
fn hold_until(week: u32) -> u64 {
    ((u64::from(week) + 1) * WEEK_MS).saturating_sub(3 * 86_400_000).saturating_add(RECOVERY_BACKUP_HOLD.as_millis() as u64)
}

/// Whether `week` is at most one ahead of this device's clock.
fn week_ok(week: u32, now: u64) -> bool {
    week <= week_of(now).saturating_add(1)
}

/// A post's place in the order of posts: a greater one replaces the held one.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Order {
    week: u32,
    post_ms: u64,
    device: Dev,
}

/// A set that a mailbox holds (orch, 7969974518; the relay store's own type once it is there).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct HeldSet {
    pub week: u32,
    pub post_ms: u64,
    pub device: Dev,
    pub count: u8,
}

impl HeldSet {
    fn order(&self) -> Order {
        Order { week: self.week, post_ms: self.post_ms, device: self.device }
    }
}

/// The sets a mailbox holds for its owners: C of orch's 7938602668, with the signatures of
/// 7969974518. Whole sets only; an expired one counts as none. Until the relay store has them
/// itself, [`PieceSets`].
pub(crate) trait Sets {
    /// Files the whole set of one post, `pieces` in order, in the place of the held one, if
    /// (`week`, `post_ms`, `device`) is greater than the held set's and it fits the quota and the
    /// cap. Returns whether it did, and what is held now.
    #[allow(clippy::too_many_arguments)]
    fn store_set(&mut self, owner: &Acc, quota: u64, week: u32, post_ms: u64, device: &Dev, pieces: &[Piece], now: u64, expires: u64) -> Result<(bool, Option<HeldSet>), StoreError>;
    /// Moves the held set to `to_week`'s tags and renews its hold, if it is `tags.len()` pieces of
    /// the post made at `post_ms`, under `from_week`. Returns what is held now.
    #[allow(clippy::too_many_arguments)]
    fn retag_set(&mut self, owner: &Acc, post_ms: u64, from_week: u32, to_week: u32, tags: &[[u8; 8]], now: u64, expires: u64) -> Result<Option<HeldSet>, StoreError>;
    fn held_set(&mut self, owner: &Acc, now: u64) -> Result<Option<HeldSet>, StoreError>;
}

fn answer(h: Option<HeldSet>) -> MailboxBackupHeld {
    h.map_or(MailboxBackupHeld::NONE, |h| MailboxBackupHeld { week: h.week, post_ms: h.post_ms, count: h.count })
}

/// One post being put together.
struct Unfinished {
    owner: Acc,
    order: Order,
    /// Which pieces have come.
    seen: Vec<bool>,
    /// The pieces, by index; `None`: this post will be refused, so nothing of it is kept.
    pieces: Option<Vec<Piece>>,
    /// The how many-th post it is.
    nth: u64,
    /// When its last new piece came.
    last_ms: u64,
}

/// The posts being put together, by the link they come on.
#[derive(Default)]
pub(crate) struct Keeper {
    posts: BTreeMap<u64, Unfinished>,
    begun: u64,
}

impl Keeper {
    /// Link `link` went down: the post that came on it starts again on another one.
    pub fn link_down(&mut self, link: u64) {
        self.posts.remove(&link);
    }

    /// A piece of the post that device `from` made at `post_ms`, on link `link`. `quota`: the
    /// bucket's, if this device serves the owner now. The answer, once the post is whole.
    #[allow(clippy::too_many_arguments)]
    pub fn piece(&mut self, sets: &mut dyn Sets, link: u64, from: (&Acc, &Dev), post_ms: u64, p: MailboxBackup, quota: Option<u64>, now: u64) -> Result<Option<MailboxBackupHeld>, StoreError> {
        let order = Order { week: p.week, post_ms, device: *from.1 };
        let BackupPiece { index, count, .. } = p.piece;
        let same = |u: &Unfinished| u.owner == *from.0 && u.order == order && u.seen.len() == usize::from(count);
        if !self.posts.get(&link).is_some_and(same) {
            // a new post: what came of another one on this link is given up
            self.posts.remove(&link);
            let keep = quota.is_some() && may_come(sets, from.0, &order, now)? && self.room(from.0, now);
            self.begun += 1;
            let pieces = keep.then(|| vec![Piece::default(); usize::from(count)]);
            self.posts.insert(link, Unfinished { owner: *from.0, order, seen: vec![false; usize::from(count)], pieces, nth: self.begun, last_ms: now });
        }
        let Some(u) = self.posts.get_mut(&link) else { return Ok(None) };
        let i = usize::from(index);
        // `BackupPiece` holds index < count; a piece that comes twice counts once
        let Some(seen) = u.seen.get_mut(i).filter(|s| !**s) else { return Ok(None) };
        *seen = true;
        u.last_ms = now;
        if let Some(slot) = u.pieces.as_mut().and_then(|v| v.get_mut(i))
            && let Ok(bytes) = p.piece.encode()
        {
            *slot = (p.piece_tag, bytes);
        }
        if !u.seen.iter().all(|s| *s) {
            return Ok(None);
        }
        let Some(u) = self.posts.remove(&link) else { return Ok(None) };
        match (u.pieces, quota) {
            (Some(pieces), Some(quota)) => Ok(Some(answer(sets.store_set(from.0, quota, order.week, post_ms, from.1, &pieces, now, hold_until(order.week))?.1))),
            _ => Ok(Some(answer(sets.held_set(from.0, now)?))),
        }
    }

    /// The weekly retag of the post made at `post_ms`. Always answered.
    pub fn retag(&mut self, sets: &mut dyn Sets, owner: &Acc, post_ms: u64, r: &MailboxBackupRetag, serving: bool, now: u64) -> Result<MailboxBackupHeld, StoreError> {
        let expires = hold_until(r.to_week);
        if serving && week_ok(r.to_week, now) && expires > now {
            return Ok(answer(sets.retag_set(owner, post_ms, r.from_week, r.to_week, &r.piece_tags, now, expires)?));
        }
        Ok(answer(sets.held_set(owner, now)?))
    }

    /// Whether no post is being put together.
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.posts.is_empty()
    }

    /// Makes room for one more post of `owner`, if there is any to be had.
    fn room(&mut self, owner: &Acc, now: u64) -> bool {
        let kept = || self.posts.iter().filter(|(_, u)| u.pieces.is_some());
        let goes = if kept().filter(|(_, u)| u.owner == *owner).count() >= UNFINISHED_PER_OWNER {
            kept().filter(|(_, u)| u.owner == *owner).min_by_key(|(_, u)| u.nth)
        } else if self.kept() < UNFINISHED_MAX {
            return true;
        } else {
            // a clock set back counts as time gone by, or such a post would stay for that long
            kept().filter(|(_, u)| now.abs_diff(u.last_ms) >= UNFINISHED_QUIET_MS).max_by_key(|(_, u)| now.abs_diff(u.last_ms))
        };
        let Some(link) = goes.map(|(l, _)| *l) else { return false };
        if let Some(u) = self.posts.get_mut(&link) {
            u.pieces = None;
        }
        true
    }

    /// How many posts have their pieces kept.
    fn kept(&self) -> usize {
        self.posts.values().filter(|u| u.pieces.is_some()).count()
    }
}

/// Whether a post at `order` could take the held set's place, by what its first piece shows.
fn may_come(sets: &mut dyn Sets, owner: &Acc, order: &Order, now: u64) -> Result<bool, StoreError> {
    Ok(order.post_ms != 0 && week_ok(order.week, now) && week_ok(week_of(order.post_ms), now) && hold_until(order.week) > now && sets.held_set(owner, now)?.is_none_or(|h| *order > h.order()))
}

/// [`Sets`] over the relay store's single pieces, **until its whole sets are there** (orch's C).
/// Which post the pieces are is a `settings` row of the main store, `week (4) ‖ post_ms (8) ‖
/// device (16) ‖ count (1)`. It goes before the pieces change and is written after them, so a stop
/// in between leaves "none held", and the owner posts again: never a mixture taken for a set.
pub(crate) struct PieceSets<'a>(pub &'a mut Store);

fn row_key(owner: &Acc) -> String {
    let mut k = "mailbox_backup:".to_string();
    for b in owner {
        k.push_str(&format!("{b:02x}"));
    }
    k
}

impl PieceSets<'_> {
    fn write_row(&mut self, owner: &Acc, row: Option<HeldSet>) -> Result<(), StoreError> {
        self.0.transaction(|tx, _| {
            match row {
                None => tx.execute("DELETE FROM settings WHERE key = ?1", [row_key(owner)])?,
                Some(h) => {
                    let v = [&h.week.to_be_bytes()[..], &h.post_ms.to_be_bytes(), &h.device, &[h.count]].concat();
                    tx.execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)", hp_store::sql::params![row_key(owner), v])?
                }
            };
            Ok(())
        })
    }
}

impl Sets for PieceSets<'_> {
    fn store_set(&mut self, owner: &Acc, quota: u64, week: u32, post_ms: u64, device: &Dev, pieces: &[Piece], now: u64, expires: u64) -> Result<(bool, Option<HeldSet>), StoreError> {
        let was = self.held_set(owner, now)?;
        let new = HeldSet { week, post_ms, device: *device, count: pieces.len() as u8 };
        // the set fits beside everything else, or it is refused before anything is dropped
        let need: u64 = pieces.iter().map(|(_, b)| b.len() as u64 + hp_wire::consts::RELAY_ITEM_OVERHEAD).sum();
        let (used, cap) = self.0.relay().totals()?;
        if was.is_some_and(|h| new.order() <= h.order()) || need > quota || used.saturating_add(need) > cap {
            return Ok((false, was));
        }
        self.write_row(owner, None)?;
        self.0.relay().drop_bucket(hp_store::BucketKind::Recovery, owner)?;
        for (i, (tag, bytes)) in pieces.iter().enumerate() {
            if !matches!(self.0.relay().store_piece(owner, quota, week, i as u8, tag, bytes, now, expires)?, PieceOutcome::Stored { .. }) {
                self.0.relay().drop_bucket(hp_store::BucketKind::Recovery, owner)?;
                return Ok((false, None));
            }
        }
        self.write_row(owner, Some(new))?;
        Ok((true, Some(new)))
    }

    fn retag_set(&mut self, owner: &Acc, post_ms: u64, from: u32, to: u32, tags: &[[u8; 8]], now: u64, expires: u64) -> Result<Option<HeldSet>, StoreError> {
        let was = self.held_set(owner, now)?;
        let Some(h) = was.filter(|h| h.post_ms == post_ms && h.week == from && to > from && usize::from(h.count) == tags.len()) else { return Ok(was) };
        // moved already, if a stop came between the pieces and the row
        if !self.0.relay().retag_pieces(owner, from, to, tags, expires)? && !matches!(tags.first(), Some(t) if self.0.relay().piece_by_tag(t, now)?.is_some()) {
            return Ok(was);
        }
        let new = Some(HeldSet { week: to, ..h });
        self.write_row(owner, new)?;
        Ok(new)
    }

    fn held_set(&mut self, owner: &Acc, now: u64) -> Result<Option<HeldSet>, StoreError> {
        use hp_store::sql::OptionalExtension;
        let v: Option<Vec<u8>> = self.0.conn().query_row("SELECT value FROM settings WHERE key = ?1", [row_key(owner)], |r| r.get(0)).optional()?;
        let Some(v) = v else { return Ok(None) };
        // the pieces ran out, or went with a block: nothing is held
        if self.0.relay().bucket_empty(hp_store::BucketKind::Recovery, owner, now)? {
            self.write_row(owner, None)?;
            return Ok(None);
        }
        let parse = || -> Option<HeldSet> {
            let (week, rest) = v.split_first_chunk::<4>()?;
            let (post, rest) = rest.split_first_chunk::<8>()?;
            let (device, rest) = rest.split_first_chunk::<16>()?;
            let [count] = rest else { return None };
            Some(HeldSet { week: u32::from_be_bytes(*week), post_ms: u64::from_be_bytes(*post), device: *device, count: *count })
        };
        Ok(parse())
    }
}

#[cfg(test)]
mod tests;
