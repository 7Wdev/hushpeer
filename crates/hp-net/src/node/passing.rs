//! M5a §6.3 step 1: what a relay does in a client's name. It passes a question on to the client that
//! can answer it, and the answer back, so that nobody learns the client's address.
//!
//! A mailbox behind a NAT holds a backup, and strangers can't reach it. So it registers the tag of
//! the backup's first piece at its anchors, as it registers its own tags ([`Actor::register_kept`]),
//! and they announce it. A restored device finds the anchor by that tag and asks it (`FetchBundle`).
//!
//! **At the anchor.** Of whom a question is asked:
//! - *`FetchBundle`, of the linked clients that registered the tag* (not as an invite's, which has its
//!   bundle here) and of this node itself, if it has something under it. **They take turns on each
//!   link:** each question goes to the one after the last that gave something. Any client may
//!   register any tag, so a bad one must not hide a good one, nor what is here. This node is the
//!   first, then the client that registered first. Whoever has nothing, or is gone, is followed by
//!   the next.
//! - *`FetchPiece`, of the client that gave the first piece* on that link: nobody registers the tags of
//!   the further pieces. The asker says that it wants such a piece. If the anchor just passed on
//!   whatever comes next on the link, a mailbox would hear what else the restored device asks its
//!   anchor for, such as the pieces of its contacts' manifest objects, and so whom both know.
//! - Whoever names a tag that nobody registered hears at once that nothing is here, and no client hears
//!   of it.
//!
//! **An asker has a number at the client** (`AskClient::ask`), and that is all the client learns of
//! it. A mailbox gives its owners' sets in turn on each link (`hp-node`, `engine/serving.rs`), and
//! all who come by one anchor come on one link: without the number they would take each other's turns,
//! and one of them could mix the pieces of its own set into another one's.
//!
//! **Bounds.** At most [`ASKERS_MAX`] links have a place at one client, and the others wait. **Only an
//! answer with something in it gives a place** (orch, issue #1, 8201444963): a client's own tags are
//! registered as well, and its contacts know them. Whoever asks for those again and again is told
//! "nothing" each time and keeps nobody out, not even while its question is on its way. Without a
//! place a link has at most [`FIRSTS_OPEN_MAX`] questions open at a client. A place that was earned
//! isn't lost by a "nothing": or a few links that know a held tag could hand the places round, and the
//! client, which remembers only so many askers' turns, would forget an honest one's.
//!
//! What a link has asked for and not
//! been given counts as an answer that waits for it (`takes`), so it is never more than
//! `ANSWERS_WAIT_MAX / PIECE_FRAMES` (64) pieces. Nothing is kept here.

use super::*;

/// Links that have a place at one client at once.
pub(super) const ASKERS_MAX: usize = 4;
/// A link that asked nothing of a client for this long has no place there any more.
const PLACE_IDLE_MS: u64 = 15_000;
/// While others wait, a link has its place for this long.
const PLACE_MS: u64 = 60_000;
/// Questions that a link without a place may have open at a client. A mailbox holds an
/// account's set under one week's tags.
const FIRSTS_OPEN_MAX: usize = 4;
/// How long a client has for its answer while another one could be asked, and in all. What comes
/// later is nobody's.
const NEXT_MS: u64 = 10_000;
const ANSWER_MS: u64 = 60_000;
/// Asked again after this long, a question goes to the client once more: it may have been lost with a
/// link. A restorer asks again after 5 s at the earliest.
const LOST_MS: u64 = 4_000;
/// Tags whose turns are remembered on a link: a restorer asks for one a week of
/// `RECOVERY_LOOKBACK_WEEKS`, and for the next when the week turns.
const TURNS_MAX: usize = 2 * hp_wire::consts::RECOVERY_LOOKBACK_WEEKS as usize;
/// Tags of its own that a client may come to have before it registers again: the room for the
/// backups' tags at an anchor ends this far before `ANCHOR_CLIENT_TAGS_MAX`, and before the pieces of
/// its manifest object and its version 1 backup.
const OWN_TAGS_AHEAD: usize = 4;

/// Who can answer.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Who {
    Here,
    Client(NodeId),
}

/// A link at a client.
struct Place {
    /// `AskClient::ask`. It stays the same whether the link has a place or not.
    number: u32,
    since_ms: u64,
    /// 0: it has no place.
    used_ms: u64,
}

impl Place {
    fn held(&self, now: u64) -> bool {
        now.saturating_sub(self.used_ms) < PLACE_IDLE_MS
    }
}

struct Question {
    of: NodeId,
    sent_ms: u64,
    until_ms: u64,
    /// Who is asked after that one.
    next: Vec<Who>,
    /// Somebody couldn't be asked.
    put_off: bool,
}

/// What one link asked for.
#[derive(Default)]
struct Asker {
    /// Who gave something last under each registered tag, the newest at the end.
    turns: Vec<([u8; 8], Who)>,
    places: HashMap<NodeId, Place>,
    open: HashMap<[u8; 8], Question>,
}

/// The askers whose questions go to clients.
#[derive(Default)]
pub(super) struct Passing(HashMap<LinkId, Asker>);

impl Passing {
    /// Answers that `link` still waits for.
    pub(super) fn open(&self, link: LinkId) -> usize {
        self.0.get(&link).map_or(0, |a| a.open.len())
    }

    fn waits(&self, link: LinkId, tag: &[u8; 8]) -> bool {
        self.0.get(&link).is_some_and(|a| a.open.contains_key(tag))
    }

    /// Who gave `link` something last under the registered tag `tag`.
    fn last(&self, link: LinkId, tag: &[u8; 8]) -> Option<Who> {
        self.0.get(&link).and_then(|a| a.turns.iter().find(|(t, _)| t == tag)).map(|(_, w)| *w)
    }

    fn gave(&mut self, link: LinkId, tag: [u8; 8], w: Who) {
        let a = self.0.entry(link).or_default();
        a.turns.retain(|(t, _)| *t != tag);
        if a.turns.len() >= TURNS_MAX {
            a.turns.remove(0);
        }
        a.turns.push((tag, w));
    }

    /// The links with a place at client `k`, and since when.
    fn placed(&self, k: NodeId, now: u64) -> Vec<(u64, LinkId)> {
        self.0.iter().filter_map(|(l, a)| a.places.get(&k).filter(|p| p.held(now)).map(|p| (p.since_ms, *l))).collect()
    }

    /// The number of `link` at client `k`, if it may ask there now: if it has a place there, or could
    /// have one.
    fn number(&mut self, link: LinkId, k: NodeId, now: u64) -> Option<u32> {
        if let Some(p) = self.0.get_mut(&link).and_then(|a| a.places.get_mut(&k)).filter(|p| p.held(now)) {
            p.used_ms = now;
            return Some(p.number);
        }
        let there = self.placed(k, now);
        if there.len() >= ASKERS_MAX && !there.iter().any(|(since, _)| now.saturating_sub(*since) >= PLACE_MS) {
            return None;
        }
        if self.0.get(&link).is_some_and(|a| a.open.values().filter(|q| q.of == k).count() >= FIRSTS_OPEN_MAX) {
            return None;
        }
        let taken: Vec<u32> = self.0.values().filter_map(|a| a.places.get(&k).map(|p| p.number)).collect();
        let p = self.0.entry(link).or_default().places.entry(k).or_insert_with(|| {
            let mut number = [0u8; 4];
            // it says nothing of how many ask elsewhere
            loop {
                rand_core::Rng::fill_bytes(&mut hp_link::rng::OsRng, &mut number);
                if !taken.contains(&u32::from_be_bytes(number)) {
                    break;
                }
            }
            Place { number: u32::from_be_bytes(number), since_ms: 0, used_ms: 0 }
        });
        Some(p.number)
    }

    /// Client `k` gave `link` something: that is what a link has a place for.
    fn given(&mut self, link: LinkId, k: NodeId, now: u64) {
        let there = self.placed(k, now);
        let had = there.iter().any(|(_, l)| *l == link);
        if !had && there.len() >= ASKERS_MAX {
            // the one that has been there longest makes way, if it had its time
            let Some((_, longest)) = there.into_iter().min().filter(|(since, _)| now.saturating_sub(*since) >= PLACE_MS) else { return };
            if let Some(p) = self.0.get_mut(&longest).and_then(|a| a.places.get_mut(&k)) {
                p.used_ms = 0;
            }
        }
        if let Some(p) = self.0.get_mut(&link).and_then(|a| a.places.get_mut(&k)) {
            if !had {
                p.since_ms = now;
            }
            p.used_ms = now;
        }
    }
}

impl<D: DhtApi> Actor<D> {
    /// `FetchBundle` for `tag` on `link` at a relay: whether somebody else is to answer it, or this
    /// node only in its turn. If not, it is answered here as ever.
    pub(super) fn pass_on(&mut self, link: LinkId, tag: [u8; 8]) -> bool {
        if self.relay.is_none() {
            return false;
        }
        if self.passing.waits(link, &tag) {
            self.ask_again(link, tag, now_ms(), LOST_MS);
            return true;
        }
        let asker = self.netlinks.get(&link).map(|n| n.peer);
        let linked: std::collections::HashSet<NodeId> = self.netlinks.values().map(|n| n.peer).collect();
        let mut clients: Vec<(u64, NodeId)> = self.served.get(&tag).map(|c| c.0.iter().filter(|c| !c.reserved && Some(c.key) != asker && linked.contains(&c.key)).map(|c| (c.since, c.key)).collect()).unwrap_or_default();
        if clients.is_empty() {
            // what this node gives now is its own, and so are the further pieces
            if let Some(a) = self.passing.0.get_mut(&link) {
                a.turns.retain(|(t, _)| *t != tag);
            }
            return false;
        }
        clients.sort_unstable();
        let here = self.has_here(link, &tag);
        let mut who: Vec<Who> = here.then_some(Who::Here).into_iter().chain(clients.into_iter().map(|(_, k)| Who::Client(k))).collect();
        if let Some(i) = self.passing.last(link, &tag).and_then(|w| who.iter().position(|x| *x == w)) {
            let n = who.len();
            who.rotate_left((i + 1) % n);
        }
        self.ask_next(link, tag, who, false);
        true
    }

    /// `FetchPiece` for `tag` on `link`: whether the client that gave `first` there is to answer it.
    pub(super) fn pass_on_piece(&mut self, link: LinkId, first: [u8; 8], tag: [u8; 8]) -> bool {
        let Some(Who::Client(k)) = self.passing.last(link, &first) else { return false };
        if self.passing.waits(link, &tag) {
            self.ask_again(link, tag, now_ms(), LOST_MS);
        } else {
            self.ask_next(link, tag, vec![Who::Client(k)], false);
        }
        true
    }

    /// The question that waits for `tag` on `link` goes to its client again, if it went `after` ago.
    fn ask_again(&mut self, link: LinkId, tag: [u8; 8], now: u64, after: u64) {
        let Some(a) = self.passing.0.get_mut(&link) else { return };
        let Some(q) = a.open.get_mut(&tag).filter(|q| now.saturating_sub(q.sent_ms) >= after) else { return };
        q.sent_ms = now;
        let (Some(ask), Some(to)) = (a.places.get(&q.of).map(|p| p.number), self.netlinks.iter().find(|(_, n)| n.peer == q.of).map(|(l, _)| *l)) else { return };
        self.send_net(to, NetMsg::AskClient { ask, tag });
    }

    /// Asks the first of `who` that can be asked. `put_off`: one that couldn't was left out, so a
    /// "nothing" at the end would say too much, and there is no answer, as if the question had been
    /// lost.
    fn ask_next(&mut self, link: LinkId, tag: [u8; 8], who: Vec<Who>, mut put_off: bool) {
        let now = now_ms();
        let mut who = who.into_iter();
        while let Some(w) = who.next() {
            let k = match w {
                Who::Here => {
                    self.passing.gave(link, tag, Who::Here);
                    if let Some(m) = self.fetch_answer(link, tag) {
                        self.send_net(link, m);
                    }
                    return;
                }
                Who::Client(k) => k,
            };
            let Some(to) = self.netlinks.iter().find(|(_, n)| n.peer == k).map(|(l, _)| *l) else { continue };
            let number = if self.link_has_room(to) { self.passing.number(link, k, now) } else { None };
            let Some(ask) = number else {
                put_off = true;
                continue;
            };
            let next: Vec<Who> = who.collect();
            let until_ms = now + if next.is_empty() { ANSWER_MS } else { NEXT_MS };
            self.passing.0.entry(link).or_default().open.insert(tag, Question { of: k, sent_ms: now, until_ms, next, put_off });
            self.send_net(to, NetMsg::AskClient { ask, tag });
            return;
        }
        if !put_off {
            self.send_net(link, NetMsg::BundleReply { invite_tag: tag, bundle: None });
        }
    }

    /// `ClientReply` from client `peer`. One that nobody waits for is dropped.
    pub(super) fn client_reply(&mut self, peer: NodeId, ask: u32, tag: [u8; 8], bundle: Option<Vec<u8>>) {
        let waits = |a: &Asker| a.places.get(&peer).is_some_and(|p| p.number == ask) && a.open.get(&tag).is_some_and(|q| q.of == peer);
        let Some((link, a)) = self.passing.0.iter_mut().find(|(_, a)| waits(a)).map(|(l, a)| (*l, a)) else { return };
        let Some(q) = a.open.remove(&tag) else { return };
        match bundle {
            Some(b) => {
                self.passing.given(link, peer, now_ms());
                if self.served.get(&tag).and_then(|c| c.get(&peer)).is_some() {
                    self.passing.gave(link, tag, Who::Client(peer));
                }
                self.send_net(link, NetMsg::BundleReply { invite_tag: tag, bundle: Some(b) });
            }
            None => self.ask_next(link, tag, q.next, q.put_off),
        }
    }

    /// Link `link`, whose peer is `peer`, is gone, as an asker's and as a client's.
    pub(super) fn passing_link_down(&mut self, link: LinkId, peer: &NodeId) {
        self.passing.0.remove(&link);
        // replaced by another link: what went on this one, or its answer, may be lost
        if self.netlinks.values().any(|n| n.peer == *peer) {
            let of: Vec<(LinkId, [u8; 8])> = self.passing.0.iter().flat_map(|(l, a)| a.open.iter().filter(|(_, q)| q.of == *peer).map(|(t, _)| (*l, *t))).collect();
            for (l, t) in of {
                self.ask_again(l, t, now_ms(), 0);
            }
            return;
        }
        let mut again = Vec::new();
        for (l, a) in &mut self.passing.0 {
            a.places.remove(peer);
            let gone: Vec<[u8; 8]> = a.open.iter().filter(|(_, q)| q.of == *peer).map(|(t, _)| *t).collect();
            again.extend(gone.into_iter().filter_map(|t| a.open.remove(&t).map(|q| (*l, t, q))));
        }
        for (l, t, q) in again {
            self.ask_next(l, t, q.next, q.put_off);
        }
    }

    /// Questions that a client left without an answer: the next one is asked.
    pub(super) fn tick_passing(&mut self, now: u64) {
        let mut late = Vec::new();
        for (l, a) in &mut self.passing.0 {
            let gone: Vec<[u8; 8]> = a.open.iter().filter(|(_, q)| q.until_ms <= now).map(|(t, _)| *t).collect();
            late.extend(gone.into_iter().filter_map(|t| a.open.remove(&t).map(|q| (*l, t, q.next))));
        }
        for (l, t, next) in late {
            self.ask_next(l, t, next, true);
        }
    }

    /// Client: an anchor passes on a question for `tag`. Only for the backups held here, whose tags
    /// were registered there; what else this node has, it has given its anchors itself. Anybody may
    /// ask so, as anybody may ask for a held piece who is linked: the two ends of a link that was
    /// just made anew needn't agree yet which one is the anchor's.
    pub(super) fn asked_by_anchor(&mut self, link: LinkId, ask: u32, tag: [u8; 8]) {
        if self.kept.has(&tag) {
            self.piece_asked(link, Some(ask), tag);
        } else {
            self.send_net(link, NetMsg::ClientReply { ask, tag, bundle: None });
        }
    }

    /// The backups' first tags that this device registers at anchor `a`: none that is its own, since
    /// an owner may file under any tag, and no more than there is room for beside its own. If there
    /// are more, each anchor has others.
    fn kept_for(&self, a: &AnchorLink) -> Vec<[u8; 8]> {
        // a relay announces them itself
        if self.relay.is_some() {
            return Vec::new();
        }
        let mut v: Vec<[u8; 8]> = self.kept.firsts().iter().filter(|t| !self.is_own(t)).copied().collect();
        let own = self.my_tags.len() + 1 + hp_wire::consts::MANIFEST_OBJECT_PIECES_MAX + OWN_TAGS_AHEAD;
        let room = (hp_wire::consts::ANCHOR_CLIENT_TAGS_MAX as usize).saturating_sub(own);
        if v.len() > room {
            v.sort_by_cached_key(|t| hp_crypto::hash(&[&a.relay_node_key[..], &t[..]].concat()));
            v.truncate(room);
        }
        v
    }

    fn is_own(&self, tag: &[u8; 8]) -> bool {
        self.my_tags.contains(tag) || self.invite_cache.iter().any(|(t, _, _)| t == tag) || self.backup.as_ref().is_some_and(|(t, _)| t == tag) || self.objects.has(tag)
    }

    /// Client: the backups held here at the anchor on `link`. What went is given up there first, so
    /// that `between` finds the room; then what is new is registered, or everything if `all` (which
    /// keeps the registrations from running out).
    pub(super) fn register_kept(&mut self, link: LinkId, all: bool, between: impl FnOnce(&mut Self)) {
        let Some(a) = self.anchors.iter().find(|a| a.link == link) else { return between(self) };
        let (had, now) = (a.kept.clone(), self.kept_for(a));
        let gone: Vec<[u8; 8]> = had.iter().filter(|t| !now.contains(t) && !self.is_own(t)).copied().collect();
        for part in gone.chunks(hp_wire::consts::REGISTER_MAX as usize) {
            self.send_net(link, NetMsg::Unregister(part.to_vec()));
        }
        between(self);
        let new: Vec<[u8; 8]> = now.iter().filter(|t| all || !had.contains(t)).copied().collect();
        for part in new.chunks(hp_wire::consts::REGISTER_MAX as usize) {
            self.send_net(link, NetMsg::Register(part.iter().map(|t| RegisterItem { tag: *t, hold_until_min: 0, flags: 0 }).collect()));
        }
        if let Some(a) = self.anchors.iter_mut().find(|a| a.link == link) {
            a.kept = now;
        }
    }

    /// Whether the anchor on `link` said that it has no room for a tag of this device's own. For a
    /// backup's it is another anchor's turn.
    pub(super) fn no_room_for_own(&self, link: LinkId, items: &[RegisteredItem]) -> bool {
        let kept = self.anchors.iter().find(|a| a.link == link).map(|a| &a.kept[..]).unwrap_or_default();
        items.iter().any(|i| i.status == RegStatus::QuotaFull && !kept.contains(&i.tag))
    }
}

#[cfg(test)]
mod tests;
