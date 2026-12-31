//! M4 §6.1, *Senders*: a sender's own anchor takes its bundles to the recipients' anchors.
//!
//! All contacts of a recipient know its tags, and each of them can announce an address of its own
//! under one. A sender that looked up `IH_tag` and went there itself showed that contact its address,
//! and when it is on (orch, issue #1, 8198191634). So it tells its anchor the tags (`TakeThere`). The
//! anchor, which has the bundles already or gets them (`hp-route`, case T), looks up who is announced,
//! goes there, and its router hands over by case D. Its own address is public.
//!
//! Whoever is announced may take a bundle and say nothing. So the anchor goes to several. Its router
//! keeps the last copy at each hand-over by case D, until the ack.
//!
//! Without an anchor a device waits for one, and then goes itself, but only to its contacts' anchors.

use super::*;
use std::collections::{HashSet, VecDeque};

/// A device that wants anchors and has found none for this long goes itself (orch, 8199861527).
const ALONE_MS: u64 = 60_000;
/// An anchor asks the DHT for a tag again after this time (`SEEK_FIRST_RETRY`), then after twice the time
/// before, whoever wants it. Its links to where the tag led stay (`LINK_KEEP_MS`), so what comes
/// meanwhile goes there at once.
const LOOKUP_AGAIN_MS: u64 = 5_000;
const LOOKUP_AGAIN_MAX_MS: u64 = 300_000;
/// How many lookups wait for a place ([`lookups::TAKEN`]).
const LOOKUPS_WAIT_MAX: usize = 1_024;
/// A tag that nobody has asked for in so long, when it may be looked up again, is forgotten.
const ASKED_KEEP_MS: u64 = 120_000;
/// What one client can have looked up: so many tags at once, and one a second after that.
const CLIENT_TAGS_BURST: u64 = 64;
const CLIENT_TAG_MS: u64 = 1_000;
/// Tags remembered, at most.
const TAKEN_MAX: usize = 4_096;
/// An address without a valid `RelayHello` so far: one try in this time, two for an IP,
/// `STRANGERS_HOUR` in an hour, and of those that one lookup finds (a tag has two) at most
/// `STRANGERS_EARLY` as they come and `STRANGERS_LATER` drawn from all the others at its end. So
/// whoever answers first, or announces many, doesn't take every place.
const STRANGER_AGAIN_MS: u64 = 600_000;
const STRANGERS_PER_IP: usize = 2;
const STRANGERS_EARLY: usize = 1;
const STRANGERS_LATER: usize = 1;
const STRANGERS_HOUR: usize = 120;
/// An address where a relay has shown itself is no stranger for this long.
const KNOWN_KEEP_MS: u64 = 86_400_000;
const KNOWN_MAX: usize = 4_096;
/// A link made for this is closed when no tag has led to it for so long.
const LINK_KEEP_MS: u64 = 900_000;

#[derive(Default)]
pub(super) struct Taking {
    /// Sender: since when it has looked for an anchor and found relays, but got none.
    alone_since: Option<u64>,
    /// Anchor: the tags looked up, with when each may be again, and the time to that.
    tags: BTreeMap<[u8; 8], (u64, u64)>,
    /// The strangers that a lookup under way has found: how many were gone to, and the others.
    found: HashMap<[u8; 20], (usize, Vec<SocketAddrV4>)>,
    /// Each client's room for lookups: how much is used, and when that was so.
    used: HashMap<NodeId, (u64, u64)>,
    known: HashMap<SocketAddrV4, u64>,
    /// The strangers tried, the oldest first.
    tried: VecDeque<(SocketAddrV4, u64)>,
    dialing: HashSet<SocketAddrV4>,
    /// Who answered: its address, and until when its hello may come (`None`: it has).
    peers: HashMap<NodeId, (SocketAddrV4, Option<u64>, u64)>,
}

impl Taking {
    /// Sender: a search for anchors has ended. One that finds no relay at all counts for nothing: this
    /// device may just be offline, and must not go anywhere itself the moment it is back.
    pub(super) fn searched(&mut self, found: bool, now: u64) {
        if !found {
            self.alone_since = None;
        } else if self.alone_since.is_none() {
            self.alone_since = Some(now);
        }
    }

    pub(super) fn anchored(&mut self) {
        self.alone_since = None;
    }

    fn alone(&self, now: u64) -> bool {
        self.alone_since.is_some_and(|t| now >= t + ALONE_MS)
    }

    /// Anchor: `peer` wants these tags looked up, and there is `room` for so many. The ones to look up
    /// now, and whether each was asked for lately.
    fn asked(&mut self, peer: NodeId, tags: &[[u8; 8]], room: usize, now: u64) -> Vec<([u8; 8], bool)> {
        let mut due = Vec::new();
        let mut used = self.used_by(&peer, now);
        for t in tags {
            if used >= CLIENT_TAGS_BURST || (!self.tags.contains_key(t) && self.tags.len() >= TAKEN_MAX) {
                break;
            }
            let (next, gap) = self.tags.get(t).copied().unwrap_or_default();
            if next > now || due.len() >= room {
                continue;
            }
            used += 1;
            let wait = if gap == 0 { LOOKUP_AGAIN_MS } else { (gap * 2).min(LOOKUP_AGAIN_MAX_MS) };
            self.tags.insert(*t, (now + wait, wait));
            due.push((*t, gap != 0));
        }
        self.used.insert(peer, (used, now));
        due
    }

    /// How much of its room `peer` uses now.
    fn used_by(&self, peer: &NodeId, now: u64) -> u64 {
        let (used, at) = self.used.get(peer).copied().unwrap_or((0, now));
        used.saturating_sub(now.saturating_sub(at) / CLIENT_TAG_MS)
    }

    /// Anchor: `peer` has a piece fetched, which costs it as much as one tag, if it has the room.
    pub(super) fn pays(&mut self, peer: NodeId, now: u64) -> bool {
        let used = self.used_by(&peer, now);
        let ok = used < CLIENT_TAGS_BURST;
        self.used.insert(peer, (used + u64::from(ok), now));
        ok
    }

    pub(super) fn knows(&self, addr: &SocketAddrV4) -> bool {
        self.known.contains_key(addr)
    }

    pub(super) fn remembers(&self, tag: &[u8; 8]) -> bool {
        self.tags.contains_key(tag)
    }

    /// The link to `peer` is of use.
    pub(super) fn used(&mut self, peer: &NodeId, now: u64) {
        if let Some((_, _, used)) = self.peers.get_mut(peer) {
            *used = now;
        }
    }

    /// Anchor: where to go of the addresses that lookup `ih` has found just now: those where a relay is
    /// known, and one of the others. The rest waits for the lookup's end.
    fn choose(&mut self, ih: [u8; 20], found: Vec<SocketAddrV4>, now: u64, rng: &mut impl rand_core::Rng) -> Vec<SocketAddrV4> {
        self.known.retain(|_, until| *until > now);
        let (mut go, others): (Vec<_>, Vec<_>) = found.into_iter().partition(|a| self.known.contains_key(a));
        let (gone, mut rest) = self.found.remove(&ih).unwrap_or_default();
        rest.extend(others);
        let early = self.strangers(&mut rest, STRANGERS_EARLY.saturating_sub(gone), now, rng);
        self.found.insert(ih, (gone + early.len(), rest));
        go.extend(early);
        go
    }

    /// Anchor: lookup `ih` has ended.
    fn ended(&mut self, ih: &[u8; 20], now: u64, rng: &mut impl rand_core::Rng) -> Vec<SocketAddrV4> {
        let (_, mut rest) = self.found.remove(ih).unwrap_or_default();
        rest.retain(|a| !self.known.contains_key(a));
        self.strangers(&mut rest, STRANGERS_LATER, now, rng)
    }

    /// At most `most` of `others`, drawn at random and taken out, of those that may be tried again.
    fn strangers(&mut self, others: &mut Vec<SocketAddrV4>, most: usize, now: u64, rng: &mut impl rand_core::Rng) -> Vec<SocketAddrV4> {
        while self.tried.front().is_some_and(|(_, at)| now >= at + 3_600_000) {
            self.tried.pop_front();
        }
        others.sort_unstable();
        others.dedup();
        let mut go = Vec::new();
        while go.len() < most && !others.is_empty() && self.tried.len() < STRANGERS_HOUR {
            let a = others.swap_remove(rng.next_u32() as usize % others.len());
            let recent = |b: &&(SocketAddrV4, u64)| now < b.1 + STRANGER_AGAIN_MS;
            if self.tried.iter().filter(recent).any(|(b, _)| *b == a) || self.tried.iter().filter(recent).filter(|(b, _)| b.ip() == a.ip()).count() >= STRANGERS_PER_IP {
                continue;
            }
            self.tried.push_back((a, now));
            go.push(a);
        }
        go
    }

    pub(super) fn awaits_hello(&self, peer: &NodeId) -> bool {
        self.peers.get(peer).is_some_and(|(_, wait, _)| wait.is_some())
    }

    /// The hello of `peer` was checked. Its address is a relay's from now on, and no stranger.
    fn checked(&mut self, peer: &NodeId, valid: bool, now: u64) {
        let Some((addr, wait, _)) = self.peers.get_mut(peer) else { return };
        if !valid {
            self.peers.remove(peer);
            return;
        }
        *wait = None;
        if self.known.len() < KNOWN_MAX || self.known.contains_key(addr) {
            self.known.insert(*addr, now + KNOWN_KEEP_MS);
        }
        self.tried.retain(|(a, _)| a != addr);
    }

    pub(super) fn gone(&mut self, peer: &NodeId) {
        self.peers.remove(peer);
    }
}

impl<D: DhtApi> Actor<D> {
    /// Sender: own bundles for these tags have no link that takes them. `contacts`: tags that belong
    /// to a contact or to this account.
    pub(super) fn seek(&mut self, contacts: Vec<[u8; 8]>, others: Vec<[u8; 8]>) {
        let now = now_ms();
        let all: Vec<[u8; 8]> = contacts.iter().chain(&others).copied().collect();
        // a relay is reachable for everybody: its address is no secret
        let itself = self.relay.is_some();
        if !itself && !self.anchors.is_empty() {
            // what still waits to be looked up here is the anchor's now
            self.lookups.only(For::Seek, &[]);
            let due = due_tags(&mut self.sought, &all, now);
            for chunk in due.chunks(hp_wire::consts::REGISTER_MAX as usize) {
                self.tell_anchors(|| NetMsg::TakeThere { answer: false, tags: chunk.to_vec() });
            }
            return;
        }
        let go = if itself {
            all
        } else if !self.cfg.anchors || self.taking.alone(now) {
            contacts
        } else {
            Vec::new()
        };
        let due = due_tags(&mut self.sought, &go, now);
        self.look_up(For::Seek, &go, &due);
    }

    /// Anchor: a client's `TakeThere`. Nobody else is served. `answer`: see `node/there.rs`.
    pub(super) fn take_there(&mut self, peer: NodeId, answer: bool, tags: Vec<[u8; 8]>) {
        if self.relay.is_none() || !self.served.values().any(|c| c.get(&peer).is_some()) {
            return;
        }
        let room = LOOKUPS_WAIT_MAX.saturating_sub(self.lookups.waits(For::Taken)) / 2;
        let now = now_ms();
        for (t, again) in self.taking.asked(peer, &tags, room, now) {
            let ih = [tagdir::tag_infohash(&t), tagdir::held_infohash(&t)];
            self.there.looks(t, ih);
            for i in ih {
                // a recipient that is on is waited for by its sender
                self.lookups.add(For::Taken, t, i, again);
            }
        }
        if answer {
            self.wants_word(peer, &tags, now);
        }
        self.start_lookups();
    }

    /// Anchor: a lookup for a client's tag has found these, and may find more.
    pub(super) fn on_taken(&mut self, l: &lookups::Lookup, found: Vec<SocketAddrV4>) {
        let _ = self.events.send(NetEvent::TakenPeers { found: found.len() });
        let now = now_ms();
        if found.iter().any(|a| !self.is_self(*a)) {
            self.there.found(&l.1);
        }
        // the links that a tag leads to are still of use
        for (a, _, used) in self.taking.peers.values_mut() {
            if found.contains(a) {
                *used = now;
            }
        }
        let free = self.not_linked(found);
        let go = self.taking.choose(l.1, free, now, &mut hp_link::rng::OsRng);
        self.go_there(go);
    }

    /// Anchor: that lookup has ended.
    pub(super) fn taken_ended(&mut self, l: &lookups::Lookup) {
        let now = now_ms();
        self.there.ended(&l.1, now);
        let go = self.taking.ended(&l.1, now, &mut hp_link::rng::OsRng);
        let go = self.not_linked(go);
        self.go_there(go);
    }

    fn not_linked(&self, found: Vec<SocketAddrV4>) -> Vec<SocketAddrV4> {
        let linked: HashSet<SocketAddr> = self.netlinks.values().filter_map(|n| self.remote_of.get(&n.peer)).copied().collect();
        found.into_iter().filter(|a| !linked.contains(&SocketAddr::V4(*a)) && !self.is_self(*a) && !self.holder_dialing.contains_key(a)).collect()
    }

    pub(super) fn go_there(&mut self, go: Vec<SocketAddrV4>) {
        self.taking.dialing.extend(&go);
        self.dial_holders(go, None);
    }

    /// Anchor: the dial to `addr` has ended.
    pub(super) fn taken_dialed(&mut self, addr: SocketAddrV4, peer: Option<NodeId>) {
        if !self.taking.dialing.remove(&addr) {
            return;
        }
        self.named_dialed(addr, peer);
        let Some(peer) = peer else {
            self.taking.known.remove(&addr);
            return;
        };
        let now = now_ms();
        self.taking.peers.insert(peer, (addr, Some(now + HELLO_WAIT.as_millis() as u64), now));
        if let Some(h) = self.early_hello(&peer) {
            let valid = relay_id::verify_hello(&h, &peer, relay_id::week_of(now / 1000), self.cfg.pow_bits);
            self.taken_hello(peer, valid);
        }
    }

    /// Anchor: the hello of somebody it went to. A link to whoever is no relay ends: nobody else has
    /// a tag's bundles to take.
    pub(super) fn taken_hello(&mut self, peer: NodeId, valid: bool) {
        self.taking.checked(&peer, valid, now_ms());
        if valid {
            self.relay_peers.extend(self.netlinks.iter().filter(|(_, n)| n.peer == peer).map(|(l, _)| *l));
            self.ask_named(peer);
        }
        if !valid {
            self.close_taken(peer);
            self.named_no_relay(peer);
        }
    }

    /// Closes the links to `peer`, unless it is a client or an anchor of this device too.
    fn close_taken(&mut self, peer: NodeId) {
        if self.served.values().any(|c| c.get(&peer).is_some()) || self.anchors.iter().any(|a| a.relay_node_key == peer) {
            return;
        }
        let links: Vec<LinkId> = self.netlinks.iter().filter(|(id, n)| n.peer == peer && !self.by_link.contains_key(id)).map(|(id, _)| *id).collect();
        for l in links {
            self.links.close(l);
        }
    }

    pub(super) fn tick_taking(&mut self, now: u64) {
        if !self.anchors.is_empty() {
            self.taking.anchored();
        }
        if self.relay.is_none() {
            return;
        }
        self.taking.tags.retain(|_, (next, _)| *next + ASKED_KEEP_MS > now);
        self.taking.used.retain(|_, (used, at)| now.saturating_sub(*at) / CLIENT_TAG_MS < *used);
        let over: Vec<NodeId> = self.taking.peers.iter().filter(|(_, (_, wait, used))| wait.is_some_and(|w| now >= w) || now >= used + LINK_KEEP_MS).map(|(k, _)| *k).collect();
        for p in over {
            self.taking.peers.remove(&p);
            self.close_taken(p);
        }
    }
}

#[cfg(test)]
mod tests;
