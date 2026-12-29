//! The bounds of relayed circuits (M4 §4.6, §15.15; orch, 2026-12-28).
//!
//! **At the relay** a circuit is an entry between two links. Any client can ask for one with any
//! number, so:
//! - a link takes part in at most [`CIRCUITS_PER_LINK`], as many as its streams, and asks for at
//!   most [`CIRCUITS_PER_PAIR`] to one target;
//! - a number that is in use is not given away: whoever asks for it is refused;
//! - only the circuit's own two links accept and close it;
//! - it goes when either link goes, when its streams end, and when they were not both there within
//!   [`CIRCUIT_JOIN_WAIT`].
//!
//! **At the called device** each `RelayIncoming` starts an end-to-end endpoint. At most
//! [`CIRCUITS_PER_LINK`] are under way on a link, and an endpoint is given up once nothing uses it.
//! Before, each one was kept until the node stopped.

use super::*;

/// An internet link's streams beside its frame stream (`hp-link`: 17 in all).
pub(super) const CIRCUITS_PER_LINK: usize = 16;
/// An initiator tries three times in 9 s (`CIRCUIT_TRIES`), and a device has a circuit or two more
/// while a link is replaced.
pub(super) const CIRCUITS_PER_PAIR: usize = 4;
/// Longer than the target waits for the handshake (20 s, `circuit_end`).
pub(super) const CIRCUIT_JOIN_WAIT: Duration = Duration::from_secs(30);

/// Relay side of a circuit: the initiator's and the target's anchor links, and their streams.
pub(super) struct RelayCircuit {
    pub(super) a: LinkId,
    pub(super) b: LinkId,
    pub(super) a_stream: Option<(quinn::SendStream, quinn::RecvStream)>,
    pub(super) b_stream: Option<(quinn::SendStream, quinn::RecvStream)>,
    /// This one, whatever circuit has the number later.
    pub(super) serial: u64,
    /// When it is given up unless both streams are here. `None`: they were.
    pub(super) join_by_ms: Option<u64>,
}

impl RelayCircuit {
    fn on(&self, link: LinkId) -> bool {
        self.a == link || self.b == link
    }
}

impl<D: DhtApi> Actor<D> {
    /// Relay: `link` asks for circuit `circuit_id` to `target`.
    pub(super) fn circuit_asked(&mut self, link: LinkId, circuit_id: u32, target: NodeId) {
        if let Some(c) = self.circuits.get(&circuit_id) {
            // the same question again is under way; anybody else's gets another number
            if c.a != link {
                self.refuse_circuit(link, circuit_id);
            }
            return;
        }
        let to = self.netlinks.iter().find(|(l, n)| **l != link && n.peer == target).map(|(l, _)| *l).filter(|l| self.link_has_room(*l));
        let with = |f: &dyn Fn(&RelayCircuit) -> bool| self.circuits.values().filter(|c| f(c)).count();
        let to = to.filter(|b| with(&|c| c.on(link)) < CIRCUITS_PER_LINK && with(&|c| c.on(*b)) < CIRCUITS_PER_LINK && with(&|c| c.a == link && c.b == *b) < CIRCUITS_PER_PAIR);
        let Some(b) = to else { return self.refuse_circuit(link, circuit_id) };
        // the initiator's stream may have come first (§15.15)
        let a_stream = match self.early_streams.remove(&circuit_id) {
            Some(e) if e.link == link => Some(e.stream),
            Some(e) => {
                self.early_streams.insert(circuit_id, e);
                None
            }
            None => None,
        };
        self.circuit_serial += 1;
        let c = RelayCircuit { a: link, b, a_stream, b_stream: None, serial: self.circuit_serial, join_by_ms: Some(now_ms() + CIRCUIT_JOIN_WAIT.as_millis() as u64) };
        self.circuits.insert(circuit_id, c);
        self.send_net(b, NetMsg::RelayIncoming { circuit_id });
    }

    fn refuse_circuit(&mut self, link: LinkId, circuit_id: u32) {
        self.drop_early_stream(circuit_id, link);
        self.send_net(link, NetMsg::RelayClose { circuit_id, reason: RelayCloseReason::Gone });
    }

    /// Relay: `link` closes circuit `circuit_id`, if it is one of its ends.
    pub(super) fn circuit_closed_by(&mut self, link: LinkId, circuit_id: u32) {
        if self.circuits.get(&circuit_id).is_some_and(|c| c.on(link)) {
            self.end_circuit(circuit_id, Some(link));
        }
    }

    /// Relay: the circuit goes, and its ends hear of it, but for `not`.
    fn end_circuit(&mut self, circuit_id: u32, not: Option<LinkId>) {
        let Some(c) = self.circuits.remove(&circuit_id) else { return };
        for l in [c.a, c.b].into_iter().filter(|l| Some(*l) != not) {
            if self.netlinks.contains_key(&l) && self.link_has_room(l) {
                self.send_net(l, NetMsg::RelayClose { circuit_id, reason: RelayCloseReason::Gone });
            }
        }
    }

    /// Link `link` is gone, and with it its circuits and what it was called for.
    pub(super) fn circuits_link_down(&mut self, link: LinkId) {
        self.called.remove(&link);
        let gone: Vec<u32> = self.circuits.iter().filter(|(_, c)| c.on(link)).map(|(id, _)| *id).collect();
        for id in gone {
            self.end_circuit(id, Some(link));
        }
    }

    /// Relay: the streams of the circuit with this number and serial have ended. No word to its ends:
    /// they see that themselves.
    pub(super) fn circuit_over(&mut self, circuit_id: u32, serial: u64) {
        if self.circuits.get(&circuit_id).is_some_and(|c| c.serial == serial) {
            self.circuits.remove(&circuit_id);
        }
    }

    /// Relay: circuits whose streams never came. Called device: endpoints that nothing uses.
    pub(super) fn tick_circuits(&mut self, now: u64) {
        let late: Vec<u32> = self.circuits.iter().filter(|(_, c)| c.join_by_ms.is_some_and(|t| now >= t)).map(|(id, _)| *id).collect();
        for id in late {
            self.end_circuit(id, None);
        }
        // its task holds it while it dials or waits, a link by its connection
        self.circuit_nodes.retain(|n| Arc::strong_count(n) > 1 || !n.idle());
    }

    /// Called device: whether one more `RelayIncoming` on `link` is taken; it counts until
    /// [`Self::call_over`].
    pub(super) fn takes_call(&mut self, link: LinkId) -> bool {
        let n = self.called.entry(link).or_default();
        let room = *n < CIRCUITS_PER_LINK;
        *n += usize::from(room);
        room
    }

    pub(super) fn call_over(&mut self, link: LinkId) {
        if let Some(n) = self.called.get_mut(&link) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                self.called.remove(&link);
            }
        }
    }
}

#[cfg(test)]
mod tests;
