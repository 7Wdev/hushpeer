//! M4 §6.1, *Senders*: what an anchor says of a client's errands, and the pieces it fetches for one.
//!
//! Groups (M5b layouts §5.5) need three answers apart, since a member goes on differently after each:
//! *brought*, *nobody there* and *not now* ([`ThereStatus`]). And a device that follows a reference
//! to a piece at somebody else's anchor would show its address to whoever wrote the reference (orch,
//! issue #1, 8198191634), so its own anchor goes there (`FetchThere`).
//!
//! - **"Brought" says where the anchor got to, never that anything arrived.** Whoever is announced under
//!   a tag may take a bundle and say nothing. It is said for a hand-over by case D to somebody who has
//!   shown itself to be a relay, or to a client that registered the tag here. It goes to all who
//!   wait for word of the tag, also to one whose own bundle is still in its mixing delay.
//! - **"Nobody"** is said when both lookups of a tag are over and brought no address at all.
//! - **Everything else is "not now":** somebody is announced but wasn't reached in time, or there is no
//!   room. The client asks again when the tag may be looked up again.
//! - **A piece is asked only of a relay** whose hello was checked on that link. Otherwise a client
//!   could name another client's node key, and would learn that it is here and what it has.

use super::*;
use std::collections::VecDeque;

/// Somebody was announced under the tag: so long after the lookups' end a hand-over is waited for. The dial
/// may take 10 s and the bundle's mixing delay 2 s.
const BROUGHT_WAIT_MS: u64 = 15_000;
/// And so long in all, while the lookups wait for their places or run.
const WORD_MAX_MS: u64 = 60_000;
/// So long for a named relay's answer, its dial included.
const FETCH_WAIT_MS: u64 = 30_000;
/// Pieces that are being fetched, for one client and in all.
const FETCHES_CLIENT_MAX: usize = 64;
const FETCHES_MAX: usize = 1_024;
/// Words that wait for one client's link.
const SAY_MAX: usize = 256;
/// Addresses that clients named and where no relay is known: each once in this time, two of an IP, so
/// many in an hour for one client and for all. Apart from `Taking`'s, or a client that names many would
/// take the lookups' tries.
const NAMED_AGAIN_MS: u64 = 600_000;
const NAMED_PER_IP: usize = 2;
const NAMED_CLIENT_HOUR: usize = 30;
const NAMED_HOUR: usize = 120;

/// What an anchor knows of a tag that it looked up, for as long as [`taking::Taking`] remembers the tag.
#[derive(Default)]
struct Trip {
    /// Lookups that haven't ended.
    open: usize,
    found: bool,
    /// Who waits for word, and until when.
    clients: Vec<(NodeId, u64)>,
}

struct Fetch {
    addr: SocketAddrV4,
    clients: Vec<NodeId>,
    asked: bool,
    until_ms: u64,
}

#[derive(Default)]
pub(super) struct There {
    trips: BTreeMap<[u8; 8], Trip>,
    looks: HashMap<[u8; 20], [u8; 8]>,
    say: HashMap<NodeId, Vec<([u8; 8], ThereStatus)>>,
    /// The pieces that are fetched: of which relay, and under which tag.
    fetches: HashMap<(NodeId, [u8; 8]), Fetch>,
    named: VecDeque<(SocketAddrV4, u64, NodeId)>,
}

impl There {
    /// Tag `t` is looked up now, under both infohashes.
    pub(super) fn looks(&mut self, t: [u8; 8], ih: [[u8; 20]; 2]) {
        let trip = self.trips.entry(t).or_default();
        trip.found = false;
        for i in ih {
            if self.looks.insert(i, t).is_none() {
                trip.open += 1;
            }
        }
    }

    /// Client `c` wants word of `t`. A tag that was given no lookup for want of room has no trip.
    fn wants(&mut self, c: NodeId, t: [u8; 8], now: u64) {
        let Some(trip) = self.trips.get_mut(&t) else { return self.word(c, t, ThereStatus::NotNow) };
        if trip.open == 0 && !trip.found {
            return self.word(c, t, ThereStatus::Nobody);
        }
        let until = now + if trip.open == 0 { BROUGHT_WAIT_MS } else { WORD_MAX_MS };
        trip.clients.retain(|(k, _)| *k != c);
        trip.clients.push((c, until));
    }

    fn word(&mut self, c: NodeId, t: [u8; 8], what: ThereStatus) {
        let v = self.say.entry(c).or_default();
        v.retain(|(u, _)| *u != t);
        if v.len() < SAY_MAX {
            v.push((t, what));
        }
    }

    pub(super) fn found(&mut self, ih: &[u8; 20]) {
        if let Some(trip) = self.looks.get(ih).and_then(|t| self.trips.get_mut(t)) {
            trip.found = true;
        }
    }

    pub(super) fn ended(&mut self, ih: &[u8; 20], now: u64) {
        let Some(t) = self.looks.remove(ih) else { return };
        let Some(trip) = self.trips.get_mut(&t) else { return };
        trip.open -= 1;
        if trip.open > 0 {
            return;
        }
        if trip.found {
            for (_, until) in &mut trip.clients {
                *until = (*until).min(now + BROUGHT_WAIT_MS);
            }
        } else {
            for (c, _) in std::mem::take(&mut trip.clients) {
                self.word(c, t, ThereStatus::Nobody);
            }
        }
    }

    fn brought(&mut self, t: &[u8; 8]) {
        let Some(trip) = self.trips.get_mut(t) else { return };
        for (c, _) in std::mem::take(&mut trip.clients) {
            self.word(c, *t, ThereStatus::Brought);
        }
    }

    /// The fetches of `which` end without the relay's answer.
    fn give_up(&mut self, which: impl Fn(&NodeId, &Fetch) -> bool) {
        let over: Vec<(NodeId, [u8; 8])> = self.fetches.iter().filter(|((k, _), f)| which(k, f)).map(|(k, _)| *k).collect();
        for k in over {
            for c in self.fetches.remove(&k).into_iter().flat_map(|f| f.clients) {
                self.word(c, k.1, ThereStatus::NotNow);
            }
        }
    }

    /// Whether client `c` may have the anchor go to `addr`, where no relay is known.
    fn may_name(&mut self, c: NodeId, addr: SocketAddrV4, now: u64) -> bool {
        while self.named.front().is_some_and(|(_, at, _)| now >= at + 3_600_000) {
            self.named.pop_front();
        }
        let recent = || self.named.iter().filter(|(_, at, _)| now < at + NAMED_AGAIN_MS);
        let ok = self.named.len() < NAMED_HOUR && self.named.iter().filter(|(_, _, k)| *k == c).count() < NAMED_CLIENT_HOUR && !recent().any(|(a, _, _)| *a == addr) && recent().filter(|(a, _, _)| a.ip() == addr.ip()).count() < NAMED_PER_IP;
        if ok {
            self.named.push_back((addr, now, c));
        }
        ok
    }

    /// Pieces that client `c` waits for.
    pub(super) fn open(&self, c: &NodeId) -> usize {
        self.fetches.values().filter(|f| f.clients.contains(c)).count()
    }

    /// The last link to `peer` is gone, as a client's and as a named relay's.
    pub(super) fn gone(&mut self, peer: &NodeId) {
        self.say.remove(peer);
        for t in self.trips.values_mut() {
            t.clients.retain(|(c, _)| c != peer);
        }
        self.fetches.retain(|_, f| {
            f.clients.retain(|c| c != peer);
            !f.clients.is_empty()
        });
        self.give_up(|k, f| k == peer && f.asked);
    }
}

fn v4(e: &Endpoint) -> Option<SocketAddrV4> {
    let a = &e.addr;
    (a[..10] == [0; 10] && a[10..12] == [0xff, 0xff]).then(|| SocketAddrV4::new(Ipv4Addr::new(a[12], a[13], a[14], a[15]), e.port))
}

impl<D: DhtApi> Actor<D> {
    /// Client: anchor `by` alone takes bundles to these tags' anchors, and says what came of it
    /// (`NetEvent::There`). When to ask again is the caller's to say.
    pub(super) fn take_by(&mut self, by: LinkId, tags: Vec<[u8; 8]>) {
        if !self.anchors.iter().any(|a| a.link == by) {
            return self.tell_there(tags.into_iter().map(|t| (t, ThereStatus::NotNow)));
        }
        for part in tags.chunks(hp_wire::consts::REGISTER_MAX as usize) {
            self.send_net(by, NetMsg::TakeThere { answer: true, tags: part.to_vec() });
        }
    }

    /// Client: anchor `by` fetches the pieces under `tags` from the relay `at`.
    pub(super) fn ask_through(&mut self, by: LinkId, at: Anchor, tags: Vec<[u8; 8]>) {
        let anchor = self.anchors.iter().find(|a| a.link == by).map(|a| a.relay_node_key);
        let mut not = Vec::new();
        for t in tags {
            if anchor.is_some_and(|k| self.expect_piece(k, t, at.node_key)) {
                self.send_net(by, NetMsg::FetchThere { relay: at.endpoint, node_key: at.node_key, tag: t });
            } else {
                not.push((t, ThereStatus::NotNow));
            }
        }
        self.tell_there(not);
    }

    fn tell_there(&self, items: impl IntoIterator<Item = ([u8; 8], ThereStatus)>) {
        let v: Vec<(Tag, ThereStatus)> = items.into_iter().map(|(t, s)| (Tag(t), s)).collect();
        if !v.is_empty() {
            let _ = self.events.send(NetEvent::There(v));
        }
    }

    /// Client: `There` from `peer`. Only an own anchor has errands to speak of.
    pub(super) fn heard_there(&mut self, peer: NodeId, items: Vec<([u8; 8], ThereStatus)>) {
        if self.anchors.iter().any(|a| a.relay_node_key == peer) {
            for (t, _) in &items {
                self.no_piece(peer, *t);
            }
            self.tell_there(items);
        }
    }

    /// Anchor: `peer` wants word of `tags`.
    pub(super) fn wants_word(&mut self, peer: NodeId, tags: &[[u8; 8]], now: u64) {
        for t in tags {
            // the recipient's anchor is this one: the bundle is there
            if self.served.get(t).is_some_and(|c| c.others(&peer).any(|c| !c.reserved)) {
                self.there.word(peer, *t, ThereStatus::Brought);
            } else {
                self.there.wants(peer, *t, now);
            }
        }
    }

    /// Anchor: the router has handed a bundle with `tags` over on `link`, by case D.
    pub(super) fn handed_over(&mut self, link: LinkId, tags: &[[u8; 8]]) {
        let Some(peer) = self.netlinks.get(&link).map(|n| n.peer) else { return };
        if !tags.iter().any(|t| self.there.trips.get(t).is_some_and(|p| !p.clients.is_empty())) {
            return;
        }
        let relay = self.is_relay(link, peer);
        for t in tags {
            if relay || self.served.get(t).is_some_and(|c| c.get(&peer).is_some()) {
                self.there.brought(t);
            }
        }
    }

    /// Whether `peer` has shown a valid hello on `link`. One that came before anybody asked is checked now.
    fn is_relay(&mut self, link: LinkId, peer: NodeId) -> bool {
        if !self.relay_peers.contains(&link)
            && let Some(h) = self.early_hello(&peer)
            && relay_id::verify_hello(&h, &peer, relay_id::week_of(now_ms() / 1000), self.cfg.pow_bits)
        {
            self.relay_peers.insert(link);
        }
        self.relay_peers.contains(&link)
    }

    /// Anchor: a client's `FetchThere`. Nobody else is served.
    pub(super) fn fetch_there(&mut self, link: LinkId, peer: NodeId, relay: &Endpoint, key: NodeId, tag: [u8; 8]) {
        if self.relay.is_none() || !self.served.values().any(|c| c.get(&peer).is_some()) {
            return;
        }
        if key == self.node_key {
            return self.on_net_msg(link, NetMsg::FetchBundle { invite_tag: tag });
        }
        let now = now_ms();
        if let Some(f) = self.there.fetches.get_mut(&(key, tag)) {
            if !f.clients.contains(&peer) {
                f.clients.push(peer);
            }
            return;
        }
        let addr = v4(relay).filter(|a| a.port() != 0 && crate::portmap::is_public(*a.ip()) && !self.is_self(*a));
        let room = self.there.fetches.len() < FETCHES_MAX && self.there.open(&peer) < FETCHES_CLIENT_MAX && self.taking.pays(peer, now);
        let Some(addr) = addr.filter(|_| room) else { return self.there.word(peer, tag, ThereStatus::NotNow) };
        let first = !self.there.fetches.iter().any(|((k, _), f)| *k == key && !f.asked);
        self.there.fetches.insert((key, tag), Fetch { addr, clients: vec![peer], asked: false, until_ms: now + FETCH_WAIT_MS });
        // the others go when the first one's link is there
        if self.ask_named(key) || !first {
            return;
        }
        if self.taking.knows(&addr) || self.there.may_name(peer, addr, now) {
            self.go_there(vec![addr]);
        } else {
            self.there.give_up(|k, f| *k == key && !f.asked);
        }
    }

    /// Anchor: what waits for the relay `key` is asked of it, if it is linked and has shown its hello.
    pub(super) fn ask_named(&mut self, key: NodeId) -> bool {
        let Some(link) = self.netlinks.iter().find(|(_, n)| n.peer == key).map(|(l, _)| *l) else { return false };
        if !self.is_relay(link, key) {
            return false;
        }
        self.taking.used(&key, now_ms());
        let mut ask = Vec::new();
        for ((k, t), f) in &mut self.there.fetches {
            if *k == key && !f.asked {
                f.asked = true;
                ask.push(*t);
            }
        }
        for t in ask {
            self.send_net(link, NetMsg::FetchBundle { invite_tag: t });
        }
        true
    }

    /// Anchor: the dial to `addr` has ended, with whoever answered.
    pub(super) fn named_dialed(&mut self, addr: SocketAddrV4, peer: Option<NodeId>) {
        self.there.give_up(|k, f| f.addr == addr && !f.asked && Some(*k) != peer);
    }

    /// Anchor: `peer`, to whom a client had it go, has shown no valid hello.
    pub(super) fn named_no_relay(&mut self, peer: NodeId) {
        self.there.give_up(|k, f| *k == peer && !f.asked);
    }

    /// Anchor: `peer`'s answer for `tag` goes to the clients that wait for it. Whether there are any.
    pub(super) fn fetched_there(&mut self, peer: NodeId, tag: [u8; 8], bundle: &Option<Vec<u8>>) -> bool {
        if self.there.fetches.get(&(peer, tag)).is_none_or(|f| !f.asked) {
            return false;
        }
        for c in self.there.fetches.remove(&(peer, tag)).into_iter().flat_map(|f| f.clients) {
            if let Some(l) = self.netlinks.iter().find(|(_, n)| n.peer == c).map(|(l, _)| *l) {
                self.send_net(l, NetMsg::BundleReply { invite_tag: tag, bundle: bundle.clone() });
            }
        }
        true
    }

    /// Anchor: what has waited too long ends, and the words go out, many in one message.
    pub(super) fn tick_there(&mut self, now: u64) {
        let taking = &self.taking;
        let mut late = Vec::new();
        for (t, trip) in &mut self.there.trips {
            let keep = taking.remembers(t);
            late.extend(trip.clients.iter().filter(|(_, until)| !keep || now >= *until).map(|(c, _)| (*c, *t)));
            trip.clients.retain(|(_, until)| keep && now < *until);
        }
        self.there.trips.retain(|t, _| taking.remembers(t));
        let trips = &self.there.trips;
        self.there.looks.retain(|_, t| trips.contains_key(t));
        for (c, t) in late {
            self.there.word(c, t, ThereStatus::NotNow);
        }
        self.there.give_up(|_, f| now >= f.until_ms);
        for (c, items) in std::mem::take(&mut self.there.say) {
            let Some(l) = self.netlinks.iter().find(|(_, n)| n.peer == c).map(|(l, _)| *l).filter(|l| self.link_has_room(*l)) else { continue };
            for part in items.chunks(hp_wire::consts::REGISTER_MAX as usize) {
                self.send_net(l, NetMsg::There(part.to_vec()));
            }
        }
    }
}

#[cfg(test)]
mod tests;
