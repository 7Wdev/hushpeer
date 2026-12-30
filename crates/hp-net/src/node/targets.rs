//! Whom a DHT node, a contact or an anchor can make this device send to (HLD §7.3: "Forged entries cost
//! a few probe packets and fail the handshake").
//!
//! Whoever is asked on the way of a lookup answers with addresses of its choice, and each that this
//! device believes costs it a punch ([`PUNCH_AT`]) or a series of dials. So:
//! - **A lookup gives a few addresses,** however many are named ([`Answers`]). At first some of every
//!   answer, drawn, so that nobody waits for the end of the lookup and one answer can't fill the room.
//!   At the end those that most answers named: an honest announcement lies with some twenty nodes.
//! - **What goes out has a [`Budget`],** for each IPv4 address and in all. A lookup's end may use all of
//!   it, a first answer only the upper half, so whoever answers first can't use it up.
//! - Addresses that aren't public never come out of the real DHT (`crate::dht`).

use super::*;

/// Addresses taken from one answer at once, and from all of a lookup's before it ends.
const EACH_MAX: usize = 2;
const EARLY_MAX: usize = 4;
/// Addresses that a lookup gives in all (orch, 2026-12-30).
const LOOKUP_MAX: usize = 8;
/// Of these, with the same IPv4 address: a household, or a contact that started anew.
const IP_MAX: usize = 4;

fn drawn(v: Vec<SocketAddrV4>) -> Vec<SocketAddrV4> {
    let mut v: Vec<(u64, SocketAddrV4)> = v.into_iter().map(|a| (rand_core::Rng::next_u64(&mut hp_link::rng::OsRng), a)).collect();
    v.sort_unstable();
    v.into_iter().map(|(_, a)| a).collect()
}

/// At most `max` of `v`, the first first, and [`IP_MAX`] with one IPv4 address.
fn few(v: impl IntoIterator<Item = SocketAddrV4>, max: usize) -> Vec<SocketAddrV4> {
    let mut ips: HashMap<Ipv4Addr, usize> = HashMap::new();
    v.into_iter()
        .filter(|a| {
            let n = ips.entry(*a.ip()).or_default();
            *n += 1;
            *n <= IP_MAX
        })
        .take(max)
        .collect()
}

/// The answers of one lookup.
#[derive(Default)]
pub(super) struct Answers {
    /// How many answers named each address.
    named: HashMap<SocketAddrV4, u32>,
    early: BTreeSet<SocketAddrV4>,
    /// Those with a link: they take no room.
    linked: Arc<HashSet<SocketAddr>>,
}

impl Answers {
    pub(super) fn new(linked: Arc<HashSet<SocketAddr>>) -> Self {
        Self { linked, ..Self::default() }
    }

    /// An answer: what of it is worth going to at once.
    pub(super) fn answer(&mut self, v: Vec<SocketAddrV4>) -> Vec<SocketAddrV4> {
        let v: BTreeSet<SocketAddrV4> = v.into_iter().filter(|a| a.port() != 0 && !self.linked.contains(&SocketAddr::V4(*a))).collect();
        let new: Vec<SocketAddrV4> = v.iter().filter(|a| !self.named.contains_key(a)).copied().collect();
        for a in v {
            *self.named.entry(a).or_default() += 1;
        }
        let out = few(drawn(new), EACH_MAX.min(EARLY_MAX - self.early.len()));
        self.early.extend(&out);
        out
    }

    /// The lookup is over: those that most answers named, also the ones given before (they may have
    /// found no room).
    pub(super) fn end(&self) -> Vec<SocketAddrV4> {
        let mut v = drawn(self.named.keys().copied().collect());
        v.sort_by_key(|a| std::cmp::Reverse(self.named.get(a)));
        let these = few(self.early.iter().chain(v.iter().filter(|a| !self.early.contains(a))).copied(), LOOKUP_MAX);
        v.retain(|a| these.contains(a));
        v
    }
}

/// How often this device goes to addresses that others name: (burst, one more every so many ms).
pub(super) struct Budget {
    all: (f64, u64),
    ip: (f64, u64),
    left: (f64, u64),
    ips: HashMap<Ipv4Addr, (f64, u64)>,
}

/// When the datagrams of one punch go out, in ms. The first opens this device's NAT toward the other, whose
/// Initials (two a second for 35 s) then get in; the other two are for one that got lost. 3.8 KB in all.
/// Until 2026-12-30 it was 25, one every 200 ms for `PUNCH_WINDOW`: nothing needed them, since a NAT keeps
/// the way open for 30 s or more, and an address that somebody else had named got 31 KB.
pub(super) const PUNCH_AT: [u64; 3] = [0, 400, 1_200];

/// An announcer without a link is punched again after this, in ms: before the way that the last punch opened
/// closes. It was 5 s, and an address that nobody is at any more would use up what its household has.
pub(super) const PUNCH_AGAIN: u64 = 15_000;

/// Punches. A device that comes back has many contacts who want to reach it.
pub(super) const PUNCHES: ((f64, u64), (f64, u64)) = ((64.0, 2_000), (16.0, 10_000));
/// Addresses found for an open single-use link, each some 70 connections: one person is to come.
pub(super) const INVITE_DIALS: ((f64, u64), (f64, u64)) = ((16.0, 30_000), (3.0, 120_000));

/// Addresses found as anchors or holders of a tag, one connection each. A restore, or many messages after a
/// time away, lead to hundreds of them, most at different addresses.
pub(super) const HOLDER_DIALS: ((f64, u64), (f64, u64)) = ((64.0, 250), (8.0, 10_000));

impl Budget {
    pub(super) fn new((all, ip): ((f64, u64), (f64, u64))) -> Self {
        Self { all, ip, left: (all.0, 0), ips: HashMap::new() }
    }

    /// Whether this device goes to `ip` once more. `sure`: this isn't a lookup's first answer.
    pub(super) fn take(&mut self, ip: Ipv4Addr, sure: bool, now: u64) -> bool {
        let filled = |(n, at): (f64, u64), (burst, every): (f64, u64)| (n + now.saturating_sub(at) as f64 / every as f64).min(burst);
        self.left = (filled(self.left, self.all), now);
        if self.ips.len() > 1024 {
            let ip = self.ip;
            self.ips.retain(|_, b| filled(*b, ip) < ip.0);
        }
        let here = filled(self.ips.get(&ip).copied().unwrap_or((self.ip.0, now)), self.ip);
        if here < 1.0 || self.left.0 < 1.0 + if sure { 0.0 } else { self.all.0 / 2.0 } {
            return false;
        }
        self.left.0 -= 1.0;
        self.ips.insert(ip, (here - 1.0, now));
        true
    }
}

#[cfg(test)]
mod tests;
