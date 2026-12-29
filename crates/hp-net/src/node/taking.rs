//! M4 §6.1, *Senders*: a sender's own anchor takes its bundles to the recipients' anchors.
//!
//! All contacts of a recipient know its tags, and each of them can announce an address of its own
//! under one. A sender that looked up `IH_tag` and went there itself showed that contact its address,
//! and when it is on (orch, issue #1, 8198191634). So it tells its anchor the tags (`TakeThere`). The
//! anchor, which has the bundles already or gets them (`hp-route`, case T), looks up who is announced,
//! goes there, and its router hands over by case D. Its own address is public.
//!
//! Whoever is announced may take a bundle and say nothing. So the anchor goes to several, and keeps
//! the bundle until its ack ([`NetEvent::TakenTags`]).
//!
//! Without an anchor a device waits for one, and then goes itself, but only to its contacts' anchors.

use super::*;
use std::collections::{HashSet, VecDeque};

/// A device that wants anchors and has found none for this long goes itself (orch, 8199861527).
const ALONE_MS: u64 = 60_000;
/// An anchor asks the DHT for a tag at most this often, whoever wants it (`SEEK_FIRST_RETRY`).
const LOOKUP_AGAIN_MS: u64 = 5_000;
/// Tags looked up at the same time, and how many more wait.
const LOOKUPS_MAX: usize = 16;
const LOOKUPS_WAIT_MAX: usize = 512;
/// What one client can have looked up: so many tags at once, and one a second after that.
const CLIENT_TAGS_BURST: u64 = 256;
const CLIENT_TAG_MS: u64 = 1_000;
/// A bundle on a tag is kept for the recipient this long after the tag was last asked for.
const TAKEN_KEEP_MS: u64 = 3_600_000;
const TAKEN_MAX: usize = 4_096;
/// An address without a valid `RelayHello` so far: one try in this time, two for an IP, at most
/// `STRANGERS_AT_ONCE` of those found under a tag, and `STRANGERS_HOUR` in an hour.
const STRANGER_AGAIN_MS: u64 = 600_000;
const STRANGERS_PER_IP: usize = 2;
const STRANGERS_AT_ONCE: usize = 4;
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
    /// Anchor: the tags asked for, with when each goes, and when it may be looked up again.
    tags: BTreeMap<[u8; 8], (u64, u64)>,
    told: BTreeSet<[u8; 8]>,
    wait: VecDeque<[u8; 8]>,
    running: usize,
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

    /// Anchor: `peer` wants these tags looked up. Whether there is anything to tell the router.
    fn asked(&mut self, peer: NodeId, tags: &[[u8; 8]], now: u64) {
        let (used, at) = self.used.get(&peer).copied().unwrap_or((0, now));
        let mut used = used.saturating_sub(now.saturating_sub(at) / CLIENT_TAG_MS);
        for t in tags {
            if used >= CLIENT_TAGS_BURST || (!self.tags.contains_key(t) && self.tags.len() >= TAKEN_MAX) {
                break;
            }
            used += 1;
            let e = self.tags.entry(*t).or_insert((0, 0));
            e.0 = now + TAKEN_KEEP_MS;
            if e.1 <= now && self.wait.len() < LOOKUPS_WAIT_MAX && !self.wait.contains(t) {
                e.1 = now + LOOKUP_AGAIN_MS;
                self.wait.push_back(*t);
            }
        }
        self.used.insert(peer, (used, now));
    }

    /// Anchor: which of the addresses found under a tag to go to now: those where a relay is known,
    /// and a few of the others, drawn at random: whoever announces many addresses would come first in
    /// any order.
    fn choose(&mut self, found: Vec<SocketAddrV4>, now: u64, rng: &mut impl rand_core::Rng) -> Vec<SocketAddrV4> {
        self.known.retain(|_, until| *until > now);
        while self.tried.front().is_some_and(|(_, at)| now >= at + 3_600_000) {
            self.tried.pop_front();
        }
        let (mut go, mut others): (Vec<_>, Vec<_>) = found.into_iter().partition(|a| self.known.contains_key(a));
        let mut n = 0;
        while n < STRANGERS_AT_ONCE && !others.is_empty() && self.tried.len() < STRANGERS_HOUR {
            let a = others.swap_remove(rng.next_u32() as usize % others.len());
            let recent = |b: &&(SocketAddrV4, u64)| now < b.1 + STRANGER_AGAIN_MS;
            if self.tried.iter().filter(recent).any(|(b, _)| *b == a) || self.tried.iter().filter(recent).filter(|(b, _)| b.ip() == a.ip()).count() >= STRANGERS_PER_IP {
                continue;
            }
            self.tried.push_back((a, now));
            go.push(a);
            n += 1;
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
            let due = due_tags(&mut self.sought, &all, now);
            for chunk in due.chunks(hp_wire::consts::REGISTER_MAX as usize) {
                self.tell_anchors(|| NetMsg::TakeThere(chunk.to_vec()));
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
        let ihs: Vec<[u8; 20]> = due.iter().flat_map(|t| [tagdir::tag_infohash(t), tagdir::held_infohash(t)]).collect();
        if !ihs.is_empty() {
            self.lookup_dial(ihs);
        }
    }

    /// Anchor: a client's `TakeThere`. Nobody else is served, and nobody gets an answer.
    pub(super) fn take_there(&mut self, peer: NodeId, tags: Vec<[u8; 8]>) {
        if self.relay.is_none() || !self.served.values().any(|c| c.get(&peer).is_some()) {
            return;
        }
        self.taking.asked(peer, &tags, now_ms());
        self.tell_taken();
        self.look_up_taken();
    }

    fn tell_taken(&mut self) {
        if !self.taking.tags.keys().eq(self.taking.told.iter()) {
            self.taking.told = self.taking.tags.keys().copied().collect();
            let _ = self.events.send(NetEvent::TakenTags(Tags(self.taking.told.iter().copied().collect())));
        }
    }

    fn look_up_taken(&mut self) {
        while self.taking.running < LOOKUPS_MAX
            && let Some(t) = self.taking.wait.pop_front()
        {
            self.taking.running += 1;
            let dht = self.dht.clone();
            let itx = self.itx.clone();
            tokio::spawn(async move {
                // both at once: a recipient that is on is waited for by its sender
                let (tag, held) = (tagdir::tag_infohash(&t), tagdir::held_infohash(&t));
                let (mut v, w) = tokio::join!(dht.get_peers(tag), dht.get_peers(held));
                v.extend(w);
                v.sort_unstable();
                v.dedup();
                let _ = itx.send(Internal::Taken(v));
            });
        }
    }

    /// Anchor: what a lookup for a client's tag found.
    pub(super) fn on_taken(&mut self, found: Vec<SocketAddrV4>) {
        self.taking.running = self.taking.running.saturating_sub(1);
        self.look_up_taken();
        let _ = self.events.send(NetEvent::TakenPeers { found: found.len() });
        let now = now_ms();
        // the links that a tag leads to are still of use
        for (a, _, used) in self.taking.peers.values_mut() {
            if found.contains(a) {
                *used = now;
            }
        }
        let linked: HashSet<SocketAddr> = self.netlinks.values().filter_map(|n| self.remote_of.get(&n.peer)).copied().collect();
        let free: Vec<SocketAddrV4> = found.into_iter().filter(|a| !linked.contains(&SocketAddr::V4(*a)) && !self.is_self(*a) && !self.holder_dialing.contains_key(a)).collect();
        let go = self.taking.choose(free, now, &mut hp_link::rng::OsRng);
        self.taking.dialing.extend(&go);
        self.dial_holders(go);
    }

    /// Anchor: the dial to `addr` has ended.
    pub(super) fn taken_dialed(&mut self, addr: SocketAddrV4, peer: Option<NodeId>) {
        if !self.taking.dialing.remove(&addr) {
            return;
        }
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
        if !valid {
            self.close_taken(peer);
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
        self.taking.tags.retain(|_, (until, _)| *until > now);
        self.taking.used.retain(|_, (used, at)| now.saturating_sub(*at) / CLIENT_TAG_MS < *used);
        self.tell_taken();
        let over: Vec<NodeId> = self.taking.peers.iter().filter(|(_, (_, wait, used))| wait.is_some_and(|w| now >= w) || now >= used + LINK_KEEP_MS).map(|(k, _)| *k).collect();
        for p in over {
            self.taking.peers.remove(&p);
            self.close_taken(p);
        }
    }
}

#[cfg(test)]
mod tests;
