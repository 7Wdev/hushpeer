//! M4 §6.1, a client's own anchors of before: what waits for it is there, so it goes back to them.
//!
//! A device could ask the DHT who holds something under its tags (`IH_held`), and it does for the
//! tags that only its contacts and own devices know. For any other tag it must not: an open invite's
//! is known to everybody who has the link, a join's reply tag to the inviter, an old set's to whoever
//! was blocked. Any of them could announce an address there, and the device would come to it and show
//! its own (the stand-in and orch, 2026-12-29).
//!
//! A bundle for a tag is brought to the anchors where the tag is registered. For its own tags these
//! are the anchors that the device itself had. It remembers them, over a restart too
//! ([`NetEvent::AnchorsHad`], `NetConfig::past_anchors`).

use super::*;
use hp_wire::net::RelayHello;

/// An anchor keeps an invite's tag this long after its client left, so nothing waits for longer.
const KEEP: Duration = hp_wire::consts::ANCHOR_HOLD_MAX_RESERVED;
/// At most this many are remembered, the newest (an implementation constant, not HLD §17).
pub const PAST_ANCHORS_MAX: usize = 16;
/// The first way back is at once, the next after a minute, then after twice the time before, up to
/// this. Senders bring what is new to the present anchors as well.
const FIRST_AGAIN_MS: u64 = 60_000;
const AGAIN_MAX_MS: u64 = 600_000;
/// How often the engine is told while nothing changes, so that a device that stops without a word
/// knows roughly when it was last there.
const TELL_EVERY: Duration = RELAY_ANNOUNCE;

/// Where this device had anchors, and when each last was one (ms). `Debug` names none.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct AnchorsHad(pub Vec<(SocketAddrV4, u64)>);

impl std::fmt::Debug for AnchorsHad {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AnchorsHad({})", self.0.len())
    }
}

struct Had {
    last_ms: u64,
    next_ms: u64,
    gap_ms: u64,
}

#[derive(Default)]
pub(super) struct Past {
    at: HashMap<SocketAddrV4, Had>,
    /// Who answered at those addresses and has shown since that it is a relay: a link to one of them
    /// is a link to an anchor. An address moves on: after a few days whoever has it now may be
    /// anybody, and the private tags aren't for them (orch, 8197076264).
    peers: std::collections::HashSet<NodeId>,
    /// Who answered there and hasn't shown it yet.
    unproven: std::collections::HashSet<NodeId>,
    /// Hellos that came before it was known whether they matter: a link's first frame and the end
    /// of its dial reach the actor by two channels, in either order.
    early: HashMap<LinkId, RelayHello>,
    told_ms: u64,
}

impl Past {
    pub(super) fn new(had: AnchorsHad, now: u64) -> Self {
        let mut p = Self::default();
        for (a, last_ms) in had.0 {
            // a time ahead of the clock is no reason to remember it for longer
            p.at.insert(a, Had { last_ms: last_ms.min(now), next_ms: 0, gap_ms: 0 });
        }
        p.forget(now);
        p
    }

    fn forget(&mut self, now: u64) {
        self.at.retain(|_, h| now.saturating_sub(h.last_ms) < KEEP.as_millis() as u64);
        while self.at.len() > PAST_ANCHORS_MAX {
            let Some(a) = self.at.iter().min_by_key(|(a, h)| (h.last_ms, **a)).map(|(a, _)| *a) else { break };
            self.at.remove(&a);
        }
    }

    /// `anchors` are the present ones. The addresses to go back to now, and what the engine is to
    /// keep if that changed.
    pub(super) fn tick(&mut self, anchors: &[SocketAddrV4], now: u64) -> (Vec<SocketAddrV4>, Option<AnchorsHad>) {
        let before: BTreeSet<SocketAddrV4> = self.at.keys().copied().collect();
        // a clock set back: nothing is newer than now
        for h in self.at.values_mut() {
            h.last_ms = h.last_ms.min(now);
            h.next_ms = h.next_ms.min(now + AGAIN_MAX_MS);
        }
        for a in anchors {
            self.at.insert(*a, Had { last_ms: now, next_ms: 0, gap_ms: 0 });
        }
        self.forget(now);
        let mut due = Vec::new();
        for (a, h) in self.at.iter_mut().filter(|(a, h)| !anchors.contains(a) && h.next_ms <= now) {
            h.gap_ms = if h.gap_ms == 0 { FIRST_AGAIN_MS } else { (h.gap_ms * 2).min(AGAIN_MAX_MS) };
            h.next_ms = now + h.gap_ms;
            due.push(*a);
        }
        due.sort_unstable();
        self.told_ms = self.told_ms.min(now);
        let news = !before.iter().eq(self.at.keys().copied().collect::<BTreeSet<_>>().iter());
        let tell = news || (!anchors.is_empty() && now >= self.told_ms + TELL_EVERY.as_millis() as u64);
        if tell {
            self.told_ms = now;
        }
        (due, tell.then(|| self.had()))
    }

    /// The newest first.
    fn had(&self) -> AnchorsHad {
        let mut v: Vec<(SocketAddrV4, u64)> = self.at.iter().map(|(a, h)| (*a, h.last_ms)).collect();
        v.sort_unstable_by_key(|(a, t)| (std::cmp::Reverse(*t), *a));
        AnchorsHad(v)
    }

    /// Whether an anchor was at `addr` before.
    pub(super) fn had_at(&self, addr: &SocketAddrV4) -> bool {
        self.at.contains_key(addr)
    }

    /// `peer` answered at `addr`. Whether an anchor was there before, so that its hello matters.
    pub(super) fn answered(&mut self, addr: SocketAddrV4, peer: NodeId) -> bool {
        self.at.contains_key(&addr) && !self.peers.contains(&peer) && self.unproven.insert(peer)
    }

    /// Whether `peer`'s hello is worth checking (the proof of work costs an Argon2id evaluation).
    pub(super) fn awaits_hello(&self, peer: &NodeId) -> bool {
        self.unproven.contains(peer)
    }

    /// The hello of `peer` was checked, once for each time it answered. Whether it is new among the
    /// anchors of before.
    pub(super) fn checked(&mut self, peer: &NodeId, valid: bool) -> bool {
        self.unproven.remove(peer) && valid && self.peers.insert(*peer)
    }

    pub(super) fn keep_hello(&mut self, link: LinkId, h: RelayHello) {
        self.early.insert(link, h);
    }

    pub(super) fn link_down(&mut self, link: LinkId) {
        self.early.remove(&link);
    }

    pub(super) fn is_one(&self, peer: &NodeId) -> bool {
        self.peers.contains(peer)
    }

    pub(super) fn gone(&mut self, peer: &NodeId) -> bool {
        self.unproven.remove(peer);
        self.peers.remove(peer)
    }
}

impl<D: DhtApi> Actor<D> {
    /// Back to the anchors of before that are due, while there is a tag to come for.
    pub(super) fn visit_past(&mut self, now: u64) {
        let anchors: Vec<SocketAddrV4> = self.anchors.iter().map(|a| a.addr).collect();
        if self.my_tags.is_empty() && anchors.is_empty() {
            return;
        }
        let (due, tell) = self.past.tick(&anchors, now);
        if let Some(had) = tell {
            let _ = self.events.send(NetEvent::AnchorsHad(had));
        }
        self.dial_holders(due, None);
    }

    /// The hello of `peer` that came before it was known whether it matters.
    pub(super) fn early_hello(&mut self, peer: &NodeId) -> Option<RelayHello> {
        let links: Vec<LinkId> = self.netlinks.iter().filter(|(_, n)| n.peer == *peer).map(|(id, _)| *id).collect();
        links.iter().find_map(|l| self.past.early.remove(l))
    }

    /// `peer` answered where an anchor was before: its hello, if it is here already, is checked now.
    pub(super) fn past_answered(&mut self, peer: NodeId) {
        if let Some(h) = self.early_hello(&peer) {
            let valid = relay_id::verify_hello(&h, &peer, relay_id::week_of(now_ms() / 1000), self.cfg.pow_bits);
            if self.past.checked(&peer, valid) {
                self.back_at(&peer);
            }
        }
    }

    /// `peer`, an anchor of before, is on a link and has shown that it is a relay. What waits there is for
    /// the clients of its tags, and since its last start this device has another node key. So it
    /// registers there at once, and doesn't wait until its search for anchors is over.
    pub(super) fn back_at(&mut self, peer: &NodeId) {
        self.tell_anchor_links();
        let links: Vec<LinkId> = self.netlinks.iter().filter(|(id, n)| n.peer == *peer && !self.anchors.iter().any(|a| a.link == **id)).map(|(id, _)| *id).collect();
        // (one link to it is enough: the anchor knows its clients by their node key)
        if self.wants_anchors()
            && !self.anchors.iter().any(|a| a.relay_node_key == *peer)
            && let Some(l) = links.first()
        {
            self.register(*l);
        }
    }

    /// The links to this device's anchors, those of before included: only there are its private
    /// tags shown (§6.2).
    pub(super) fn tell_anchor_links(&self) {
        let mut v: Vec<LinkId> = self.anchors.iter().map(|a| a.link).collect();
        v.extend(self.netlinks.iter().filter(|(id, n)| !v.contains(id) && self.past.is_one(&n.peer)).map(|(id, _)| *id).collect::<Vec<_>>());
        let _ = self.events.send(NetEvent::AnchorLinks(v));
    }
}

#[cfg(test)]
mod tests;
