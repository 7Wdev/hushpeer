//! M5a §6.3 step 1 (step 6e), a mailbox's side: the internet node learns the tags of the backup
//! pieces held for the owners, announces the first ones, and gets a piece from the store when a
//! restorer asks for it by its tag. Whoever knows a piece's tag gets it, as with an anchor's
//! cached bundle; the piece alone opens to nothing.
//!
//! A mailbox that strangers can't reach is asked through its anchors (`hp-net`, `node/passing.rs`).
//! Several restorers come on one link then, and each has a number there.

use super::*;
use hp_net::node::NetCmd;
use hp_net::tagdir::{Sealed, Tag, Tags};

/// How often the tags are read again without a cause known here: a set that expired, or went with
/// its owner. The piece itself is refused at once.
const AGAIN_MS: u64 = ROTATION_CHECK_MS;

/// All tags, and the first pieces'.
type Held = (Vec<[u8; 8]>, Vec<[u8; 8]>);

/// What the internet node knows of the pieces held here.
#[derive(Default)]
pub(super) struct Pieces {
    /// `None`: this internet node was told nothing yet.
    told: Option<Held>,
    next_ms: u64,
}

impl Pieces {
    /// A set was stored or moved to other tags.
    pub(super) fn changed(&mut self) {
        self.next_ms = 0;
    }
    /// An internet node started: it knows nothing.
    pub(super) fn new_node(&mut self) {
        *self = Self::default();
    }
}

impl Live {
    /// What the internet node is to be told of the pieces held here now, if that is new to it.
    pub(super) fn kept_pieces(&mut self, now: u64) -> Option<NetCmd> {
        // also after a clock set back
        if now < self.pieces.next_ms && self.pieces.next_ms <= now.saturating_add(AGAIN_MS) {
            return None;
        }
        self.pieces.next_ms = now.saturating_add(AGAIN_MS);
        // what is refused by now goes for good, so nobody's old backup stays here
        if let Err(e) = self.store.relay().expire_sets(now) {
            trace(format_args!("backups whose time is over: {e:?}"));
        }
        let held = match self.store.relay().recovery_tags(now) {
            Ok(v) => v,
            Err(e) => {
                trace(format_args!("the backups held: {e:?}"));
                return None;
            }
        };
        let first = held.iter().filter(|(_, first)| *first).map(|(t, _)| *t).collect();
        let new: Held = (held.iter().map(|(t, _)| *t).collect(), first);
        if self.pieces.told.as_ref().map_or(new.0.is_empty(), |t| *t == new) {
            return None;
        }
        self.pieces.told = Some(new.clone());
        Some(NetCmd::SetKept { tags: Tags(new.0), first: Tags(new.1) })
    }

    /// The answer to the question of restorer `who`.
    pub(super) fn piece_for(&mut self, who: Asker, tag: Tag, now: u64) -> NetCmd {
        let (link, ask) = who;
        let relay = self.store.relay();
        // a link that went down meanwhile leaves nothing behind
        let known = self.link_node.contains_key(&link);
        let turns = &mut self.turns;
        let piece = relay.filed_under(&tag.0, now).and_then(|filed| match turns.pick(who, known, &tag.0, &filed) {
            Some(p) => relay.filed_piece(&tag.0, p, now),
            None => Ok(None),
        });
        let piece = piece.unwrap_or_else(|e| {
            trace(format_args!("a backup piece: {e:?}"));
            None
        });
        NetCmd::SendPiece { link, ask, tag, piece: piece.map(Sealed) }
    }
}

/// A restorer: the link it is asked on, and its number there if an anchor passes its questions on.
pub(super) type Asker = (u64, Option<u32>);

/// Restorers whose turns are remembered on one anchor's link; the one that asked longest ago makes
/// room. An anchor gives four a place at once (`hp-net`, `ASKERS_MAX`), but as long as one is free any
/// number may ask for a first piece at the same moment.
const ASKERS_KEPT: usize = 64;

/// First pieces' tags whose turn is remembered on one link: a restorer asks for one per week of
/// `RECOVERY_LOOKBACK_WEEKS`, and for the next when the week turns.
const FIRSTS_MAX: usize = 2 * hp_wire::consts::RECOVERY_LOOKBACK_WEEKS as usize;

/// Whose piece a link gets when several owners filed under one tag (M5a §6.3). Nobody checks whose
/// tags an owner files under, and each mailbox of an account knows its tags: a bad one could put a
/// set of its own before the account's here, and hide it.
///
/// So **at every question for a first piece it is the next owner's turn** on that link, and the
/// further pieces come from the set whose first piece was asked for last. A restorer asks for no
/// first piece while it fetches a set, and begins again with a first piece.
///
/// Those who come by one anchor are told apart by their numbers, or one of them could turn another
/// one's set away under it, and put in pieces of its own.
///
/// In memory only, a few hundred bytes a link, and gone with it. No link learns from it what
/// another one asked.
#[derive(Default)]
pub(super) struct Turns {
    links: BTreeMap<Asker, OnLink>,
    /// Counts the questions, for who asked last.
    clock: u64,
}

#[derive(Default)]
struct OnLink {
    /// The owner whose turn it was last under each first tag, the one asked for last at the end.
    firsts: Vec<([u8; 8], i64)>,
    /// What was given of that last one's set.
    given: BTreeSet<[u8; 8]>,
    /// `Turns::clock` at its last question.
    last: u64,
}

impl Turns {
    pub(super) fn link_down(&mut self, link: u64) {
        self.links.retain(|(l, _), _| *l != link);
    }

    /// How many links have any.
    #[cfg(test)]
    pub(super) fn links(&self) -> usize {
        self.links.len()
    }

    /// Which of the pieces `filed` under `tag` (owner and place in its set, the newest owner first)
    /// `who` gets. Only a `known` link's turns are remembered.
    fn pick(&mut self, who: Asker, known: bool, tag: &[u8; 8], filed: &[(i64, u8)]) -> Option<(i64, u8)> {
        if filed.is_empty() {
            return None;
        }
        let mut unknown = OnLink::default();
        if known && who.1.is_some() && !self.links.contains_key(&who) {
            let there = self.links.range((who.0, Some(0))..=(who.0, Some(u32::MAX)));
            let oldest = there.clone().min_by_key(|(_, l)| l.last).map(|(k, _)| *k);
            if there.count() >= ASKERS_KEPT
                && let Some(k) = oldest
            {
                self.links.remove(&k);
            }
        }
        self.clock += 1;
        let l = if known { self.links.entry(who).or_default() } else { &mut unknown };
        l.last = self.clock;
        let further = |owner: i64| filed.iter().find(|(o, i)| *o == owner && *i > 0).copied();
        // each only once: an owner may have filed its further pieces under others' first tags
        if let Some((first, owner)) = l.firsts.last()
            && first != tag
            && let Some(p) = further(*owner)
            && l.given.insert(*tag)
        {
            return Some(p);
        }
        // down the owners' numbers: one that leaves and comes again gets a new number, the highest,
        // and must not have its turn before those that wait for theirs
        let mut owners = filed.iter().filter(|(_, i)| *i == 0).map(|(o, _)| *o);
        if let Some(newest) = owners.clone().next() {
            let last = l.firsts.iter().position(|(t, _)| t == tag).map(|i| l.firsts.remove(i).1);
            let next = owners.find(|o| last.is_some_and(|l| *o < l)).unwrap_or(newest);
            if l.firsts.len() >= FIRSTS_MAX {
                l.firsts.remove(0);
            }
            l.firsts.push((*tag, next));
            l.given.clear();
            return Some((next, 0));
        }
        // a restorer asks for all weeks' first pieces, and then for the further ones of any
        l.firsts.iter().rev().find_map(|(_, o)| further(*o)).or(filed.first().copied())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: [u8; 8] = [1; 8];
    const T1: [u8; 8] = [2; 8];
    const NEXT_WEEK: [u8; 8] = [3; 8];

    #[test]
    fn each_owner_has_its_turn_and_its_own_further_pieces() {
        let mut t = Turns::default();
        let (first, further) = ([(9, 0), (5, 0), (2, 0)], [(9, 1), (5, 1), (2, 1)]);
        for owner in [9, 5, 2, 9] {
            assert_eq!(t.pick((1, None), true, &T0, &first), Some((owner, 0)));
            assert_eq!(t.pick((1, None), true, &T1, &further), Some((owner, 1)));
            assert_eq!(t.pick((1, None), true, &T1, &further), Some((owner, 1)), "asked again");
        }
        // another link has its own turns
        assert_eq!(t.pick((2, None), true, &T0, &first), Some((9, 0)));
        assert_eq!(t.pick((1, None), true, &T0, &first), Some((5, 0)));
        // whose turn it was is gone; one that left and came again has a new number
        assert_eq!(t.pick((1, None), true, &T0, &[(10, 0), (2, 0)]), Some((2, 0)));
        assert_eq!(t.pick((1, None), true, &T0, &[(10, 0), (2, 0)]), Some((10, 0)));
        assert_eq!(t.pick((1, None), true, &T0, &[(11, 0), (2, 0)]), Some((2, 0)), "it does not jump the turn");
        assert_eq!(t.pick((1, None), true, &T0, &[]), None);
    }

    /// Somebody who knows several weeks' tags mixes them in its set.
    #[test]
    fn a_set_filed_across_two_weeks_does_not_mix_with_the_one_asked_for_last() {
        let mut t = Turns::default();
        // owner 9's first piece is under the next week's tag, its further ones under this week's
        assert_eq!(t.pick((1, None), true, &T0, &[(9, 1), (5, 0)]), Some((5, 0)));
        assert_eq!(t.pick((1, None), true, &NEXT_WEEK, &[(9, 0)]), Some((9, 0)));
        // asked for again it is this week's owner's turn, also with a further piece in the way
        assert_eq!(t.pick((1, None), true, &T0, &[(9, 1), (5, 0)]), Some((9, 1)));
        assert_eq!(t.pick((1, None), true, &T0, &[(9, 1), (5, 0)]), Some((5, 0)));
        assert_eq!(t.pick((1, None), true, &T1, &[(9, 2), (5, 1)]), Some((5, 1)));
        // and with a first piece in the way of a further one
        assert_eq!(t.pick((1, None), true, &[7; 8], &[(9, 0), (5, 2)]), Some((5, 2)));
        // all weeks' first pieces were asked for, then the further ones of the first
        assert_eq!(t.pick((1, None), true, &NEXT_WEEK, &[(9, 0)]), Some((9, 0)));
        assert_eq!(t.pick((1, None), true, &[8; 8], &[(5, 3)]), Some((5, 3)));
    }

    /// Owner 9 files a set of its own under this week's further tags, and comes by the same anchor as
    /// owner 5's new device while that one fetches.
    #[test]
    fn those_who_come_by_one_anchor_do_not_take_each_others_turns() {
        let mut t = Turns::default();
        let (honest, bad) = ((1, Some(70)), (1, Some(71)));
        assert_eq!(t.pick(honest, true, &T0, &[(5, 0)]), Some((5, 0)));
        for i in 1..=3u8 {
            assert_eq!(t.pick(bad, true, &NEXT_WEEK, &[(9, 0)]), Some((9, 0)));
            assert_eq!(t.pick(honest, true, &[10 + i; 8], &[(9, i), (5, i)]), Some((5, i)));
            assert_eq!(t.pick(bad, true, &[10 + i; 8], &[(9, i), (5, i)]), Some((9, i)));
        }
        // no more of them than a few, and those who asked longest ago go
        for ask in 0..100 {
            assert_eq!(t.pick((1, Some(ask)), true, &T0, &[(5, 0)]), Some((5, 0)));
            assert!(t.pick(honest, true, &T0, &[(9, 0), (5, 0)]).is_some());
        }
        assert_eq!(t.links(), ASKERS_KEPT);
        assert!(t.links.contains_key(&honest));
        assert_eq!(t.pick((1, None), true, &T0, &[(5, 0)]), Some((5, 0)));
        assert_eq!(t.links(), ASKERS_KEPT + 1, "the anchor itself is another matter");
        t.link_down(1);
        assert!(t.links.is_empty());
    }

    #[test]
    fn what_a_link_leaves_in_memory_is_bounded_and_goes_with_it() {
        let mut t = Turns::default();
        for i in 0..3 * FIRSTS_MAX as u64 {
            t.pick((1, None), true, &i.to_be_bytes(), &[(1, 0)]);
        }
        assert_eq!(t.links[&(1, None)].firsts.len(), FIRSTS_MAX);
        for i in 0..1000u64 {
            t.pick((1, None), true, &(1 << 32 | i).to_be_bytes(), &[(1, 1)]);
        }
        assert_eq!(t.links[&(1, None)].given.len(), 1000, "no more than the owner's pieces");
        t.pick((1, None), true, &T0, &[(1, 0)]);
        assert!(t.links[&(1, None)].given.is_empty());
        t.link_down(1);
        assert_eq!(t.pick((2, None), false, &T0, &[(1, 0)]), Some((1, 0)));
        assert_eq!(t.pick((3, None), true, &T0, &[]), None);
        assert!(t.links.is_empty(), "nor does a link that is gone, or a tag nobody filed under");
    }
}
