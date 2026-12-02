//! The race (M4 spec §4.1), tiers 1 and 2: a pure planner. `step(input, now) -> outputs`; the
//! I/O shell dials what it says and reports back. Tiers 3–5 join in later C2 steps.
//!
//! - Tier 1: last known endpoints (P3: at most 3, at most 24 h old; the caller filters).
//! - Tier 2: presence addresses: global IPv6 and the mapped IPv4 port. N9: a mapped port is
//!   "unverified" in M4, so it is dialed only after every tier-1, IPv6 and knock dial of the
//!   round has failed (or at once if the round has none of those).
//! - Tier 4: the knock toward the reflexive IPv4 address, started with tiers 1 and IPv6. The
//!   shell runs it (announce, then Initials for 35 s) and reports it like a dial.
//! - A round dials every candidate once. A round that ends without a link is retried after
//!   `LEG_REPROBE`, doubling to `LEG_REPROBE_MAX`. A new candidate set starts a new round at once.
//! - The first handshake with the expected `node_key` wins (the shell checks the key). While a
//!   link is up the race is idle; when it goes down a round starts at once and the backoff resets.

use std::collections::BTreeSet;
use std::net::SocketAddr;

use hp_wire::consts::{LEG_REPROBE, LEG_REPROBE_MAX};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    /// Last known endpoint.
    LastKnown,
    /// Presence: a global IPv6 address (tier 2).
    Ipv6,
    /// Presence: the mapped IPv4 port, unverified (tier 2, N9).
    MappedUnverified,
    /// Tier 4: the knock toward the presence's reflexive IPv4 address.
    Knock,
    /// An address found on a single-use invite's `invite_knock` (M4 §6.2; not raced).
    Invite,
    /// Tier 5: an end-to-end connection relayed through the contact's anchor (not raced).
    Relay,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Candidates {
    pub last_known: Vec<SocketAddr>,
    pub ipv6: Vec<SocketAddr>,
    pub mapped: Vec<SocketAddr>,
    /// Tier 4 (the knock): the reflexive IPv4 address from presence.
    pub reflexive: Vec<SocketAddr>,
}

#[derive(Debug)]
pub enum Input {
    /// The candidate set changed (a presence lookup, or the last-known list).
    Candidates(Candidates),
    /// A dial finished; `ok` = handshake done with the expected key and attached.
    DialDone { addr: SocketAddr, ok: bool },
    /// The link to the target went down.
    LinkDown,
    Tick,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    Dial { addr: SocketAddr, tier: Tier },
}

#[derive(Debug, PartialEq, Eq)]
enum Phase {
    /// Dials of the current round are out (`pending`); unverified ones wait in `later`.
    Racing,
    /// A link is up.
    Linked,
    /// The round failed; the next starts at `at`.
    Waiting { at: u64 },
}

#[derive(Debug)]
pub struct Race {
    cands: Candidates,
    phase: Phase,
    /// Tier-1 and IPv6 dials (and, once released, the mapped ports) of the current round.
    pending: BTreeSet<SocketAddr>,
    /// Unverified mapped ports, released when `pending` is empty (N9).
    later: Vec<SocketAddr>,
    /// Knocks of the current round; they run beside the rest and hold nothing back.
    knocks: BTreeSet<SocketAddr>,
    backoff_ms: u64,
}

impl Default for Race {
    fn default() -> Self {
        Self::new()
    }
}

impl Race {
    pub fn new() -> Self {
        Self { cands: Candidates::default(), phase: Phase::Waiting { at: 0 }, pending: BTreeSet::new(), later: Vec::new(), knocks: BTreeSet::new(), backoff_ms: LEG_REPROBE.as_millis() as u64 }
    }

    pub fn linked(&self) -> bool {
        self.phase == Phase::Linked
    }

    /// A link to the target exists (an inbound one, or a dial this race did not track).
    pub fn mark_linked(&mut self) {
        self.phase = Phase::Linked;
        self.pending.clear();
        self.later.clear();
        self.knocks.clear();
        self.backoff_ms = LEG_REPROBE.as_millis() as u64;
    }

    pub fn step(&mut self, input: Input, now_ms: u64) -> Vec<Output> {
        let mut out = Vec::new();
        match input {
            Input::Candidates(c) => {
                let changed = c != self.cands;
                self.cands = c;
                if changed && self.phase != Phase::Linked {
                    self.start_round(&mut out);
                }
            }
            Input::DialDone { addr, ok } => {
                self.pending.remove(&addr);
                self.knocks.remove(&addr);
                if ok {
                    self.mark_linked();
                } else if self.phase == Phase::Racing && self.pending.is_empty() {
                    // N9: the unverified mapped ports, once tier 1 and IPv6 failed
                    self.release_later(&mut out);
                    if self.pending.is_empty() && self.knocks.is_empty() {
                        self.phase = Phase::Waiting { at: now_ms + self.backoff_ms };
                        self.backoff_ms = (self.backoff_ms * 2).min(LEG_REPROBE_MAX.as_millis() as u64);
                    }
                }
            }
            Input::LinkDown => {
                if self.phase == Phase::Linked {
                    self.backoff_ms = LEG_REPROBE.as_millis() as u64;
                    self.start_round(&mut out);
                }
            }
            Input::Tick => {
                if let Phase::Waiting { at } = self.phase
                    && now_ms >= at
                {
                    self.start_round(&mut out);
                }
            }
        }
        out
    }

    fn release_later(&mut self, out: &mut Vec<Output>) {
        for a in std::mem::take(&mut self.later) {
            self.pending.insert(a);
            out.push(Output::Dial { addr: a, tier: Tier::MappedUnverified });
        }
    }

    fn start_round(&mut self, out: &mut Vec<Output>) {
        self.pending.clear();
        self.later.clear();
        self.knocks.clear();
        let mut seen = BTreeSet::new();
        // every applicable tier at once (spec 4.1); the unverified mapped ports after tier 1
        // and IPv6 (N9, an ordering within tier 2); the knock beside them. An address that is
        // also a mapped port is dialed as the mapped port.
        for (tier, list) in [(Tier::LastKnown, &self.cands.last_known), (Tier::Ipv6, &self.cands.ipv6)] {
            for a in list {
                if seen.insert(*a) {
                    self.pending.insert(*a);
                    out.push(Output::Dial { addr: *a, tier });
                }
            }
        }
        for a in &self.cands.mapped {
            if seen.insert(*a) {
                self.later.push(*a);
            }
        }
        for a in &self.cands.reflexive {
            if seen.insert(*a) {
                self.knocks.insert(*a);
                out.push(Output::Dial { addr: *a, tier: Tier::Knock });
            }
        }
        if self.pending.is_empty() {
            self.release_later(out);
        }
        // nothing to dial: wait for candidates (a new set starts a round)
        self.phase = if self.pending.is_empty() && self.knocks.is_empty() { Phase::Waiting { at: u64::MAX } } else { Phase::Racing };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(s: &str) -> SocketAddr {
        s.parse().unwrap()
    }

    fn dials(o: &[Output]) -> Vec<(SocketAddr, Tier)> {
        o.iter().map(|Output::Dial { addr, tier }| (*addr, *tier)).collect()
    }

    #[test]
    fn verified_first_then_unverified_then_backoff() {
        let mut r = Race::new();
        let c = Candidates { last_known: vec![a("1.2.3.4:5")], ipv6: vec![a("[2001:db8::1]:5")], mapped: vec![a("9.9.9.9:7")], reflexive: Vec::new() };
        let o = r.step(Input::Candidates(c.clone()), 0);
        assert_eq!(dials(&o), vec![(a("1.2.3.4:5"), Tier::LastKnown), (a("[2001:db8::1]:5"), Tier::Ipv6)]);
        assert!(r.step(Input::DialDone { addr: a("1.2.3.4:5"), ok: false }, 100).is_empty(), "the mapped port waits for the IPv6 dial");
        let o = r.step(Input::DialDone { addr: a("[2001:db8::1]:5"), ok: false }, 200);
        assert_eq!(dials(&o), vec![(a("9.9.9.9:7"), Tier::MappedUnverified)]);
        assert!(r.step(Input::DialDone { addr: a("9.9.9.9:7"), ok: false }, 300).is_empty());
        // the round failed: nothing until LEG_REPROBE, then the next round (backoff doubles)
        assert!(r.step(Input::Tick, 300 + 29_000).is_empty());
        assert_eq!(r.step(Input::Tick, 300 + 30_000).len(), 2);
        for x in ["1.2.3.4:5", "[2001:db8::1]:5"] {
            r.step(Input::DialDone { addr: a(x), ok: false }, 31_000);
        }
        r.step(Input::DialDone { addr: a("9.9.9.9:7"), ok: false }, 31_000);
        assert!(r.step(Input::Tick, 31_000 + 59_000).is_empty());
        assert_eq!(r.step(Input::Tick, 31_000 + 60_000).len(), 2);
    }

    #[test]
    fn only_a_mapped_port_is_dialed_at_once_and_a_link_stops_the_race() {
        let mut r = Race::new();
        let o = r.step(Input::Candidates(Candidates { mapped: vec![a("9.9.9.9:7")], ..Default::default() }), 0);
        assert_eq!(dials(&o), vec![(a("9.9.9.9:7"), Tier::MappedUnverified)]);
        r.step(Input::DialDone { addr: a("9.9.9.9:7"), ok: true }, 50);
        assert!(r.linked());
        assert!(r.step(Input::Tick, 1_000_000).is_empty(), "idle while linked");
        assert!(r.step(Input::Candidates(Candidates { mapped: vec![a("9.9.9.9:8")], ..Default::default() }), 1_000_000).is_empty(), "idle while linked");
        // the link drops: a round at once
        assert_eq!(dials(&r.step(Input::LinkDown, 2_000_000)), vec![(a("9.9.9.9:8"), Tier::MappedUnverified)]);
    }

    #[test]
    fn the_knock_runs_beside_and_holds_nothing_back() {
        let mut r = Race::new();
        let c = Candidates { last_known: vec![a("1.2.3.4:5")], mapped: vec![a("9.9.9.9:7")], reflexive: vec![a("9.9.9.9:6")], ..Default::default() };
        let o = r.step(Input::Candidates(c), 0);
        assert_eq!(dials(&o), vec![(a("1.2.3.4:5"), Tier::LastKnown), (a("9.9.9.9:6"), Tier::Knock)]);
        // tier 1 failed: the mapped port goes now, while the knock still runs
        assert_eq!(dials(&r.step(Input::DialDone { addr: a("1.2.3.4:5"), ok: false }, 10)), vec![(a("9.9.9.9:7"), Tier::MappedUnverified)]);
        assert!(r.step(Input::DialDone { addr: a("9.9.9.9:7"), ok: false }, 20).is_empty());
        // the round fails only when the knock is done too
        assert!(r.step(Input::Tick, 30_000).is_empty());
        r.step(Input::DialDone { addr: a("9.9.9.9:6"), ok: false }, 35_000);
        assert!(r.step(Input::Tick, 35_000 + 29_000).is_empty());
        assert_eq!(r.step(Input::Tick, 35_000 + 30_000).len(), 2);
    }

    #[test]
    fn a_knock_alone_is_a_round() {
        let mut r = Race::new();
        let o = r.step(Input::Candidates(Candidates { reflexive: vec![a("9.9.9.9:6")], ..Default::default() }), 0);
        assert_eq!(dials(&o), vec![(a("9.9.9.9:6"), Tier::Knock)]);
        r.step(Input::DialDone { addr: a("9.9.9.9:6"), ok: true }, 5_000);
        assert!(r.linked());
    }

    #[test]
    fn no_candidates_no_dials_until_some_arrive() {
        let mut r = Race::new();
        assert!(r.step(Input::Tick, 0).is_empty());
        assert!(r.step(Input::Candidates(Candidates::default()), 0).is_empty());
        assert!(r.step(Input::Tick, 10_000_000).is_empty());
        assert_eq!(r.step(Input::Candidates(Candidates { last_known: vec![a("1.2.3.4:5")], ..Default::default() }), 10_000_001).len(), 1);
    }
}
