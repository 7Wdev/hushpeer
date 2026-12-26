//! How many incoming LAN links are taken (M3 §2.7; the Stand-in, issue #1, 8105373358; orch, 2026-12-27).
//!
//! Anybody on the same network can open a link: it takes a node key, which costs nothing to make. Each
//! link costs this device a handshake, and gives whoever opened it a few frames that are tried before it
//! has proven anything (M4 §15.15). So what one address can have is limited, and so is what all have under
//! way together. The limits are node-local. Links that this device dials itself aren't counted: a peer whose
//! own dial finds no place is still reached that way.

use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::oneshot;

/// Links from one address that are up or under way at once. More than one device can have the same address
/// here: another router in between, or several accounts on one machine.
const LIVE_PER_ADDR: u32 = 16;
/// New links from one address: so many at once, then one a second.
const BURST_PER_ADDR: f64 = 32.0;
const PER_SECOND: f64 = 1.0;
/// Handshakes under way at once, from all addresses.
const UNDER_WAY: u32 = 64;
/// With so many under way, a peer first shows that it is at the address it writes (QUIC's Retry).
const PROVE_FROM: u32 = 16;
/// With all of them taken, a newcomer gets the place of the oldest one that has taken longer than this. An
/// honest handshake on a LAN is over in some tens of milliseconds.
const SLOW: Duration = Duration::from_secs(1);
/// Addresses remembered. Beyond that, new ones share the bucket of [`Gate::rest`].
const ADDRS: usize = 1_024;

#[derive(Clone, Copy)]
struct Source {
    tokens: f64,
    at: Instant,
    live: u32,
}

impl Source {
    fn new(now: Instant) -> Self {
        Self { tokens: BURST_PER_ADDR, at: now, live: 0 }
    }

    fn refill(&mut self, now: Instant) {
        self.tokens = (self.tokens + now.saturating_duration_since(self.at).as_secs_f64() * PER_SECOND).min(BURST_PER_ADDR);
        self.at = now;
    }
}

pub(crate) struct Gate {
    by_addr: HashMap<IpAddr, Source>,
    rest: Source,
    under_way: u32,
    /// Those under way, oldest first: since when, and how to end one.
    open: BTreeMap<u64, (Instant, oneshot::Sender<()>)>,
    next: u64,
}

impl Gate {
    pub fn new(now: Instant) -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self { by_addr: HashMap::new(), rest: Source::new(now), under_way: 0, open: BTreeMap::new(), next: 0 }))
    }

    /// A place for a link from `addr`, or `None`: it is refused. The place is free again when it is dropped.
    pub fn enter(gate: &Arc<Mutex<Self>>, addr: IpAddr, now: Instant) -> Option<Place> {
        let mut g = gate.lock().unwrap_or_else(PoisonError::into_inner);
        // the same host by either family of addresses in one socket
        let addr = addr.to_canonical();
        let full = g.under_way >= UNDER_WAY;
        if full && !g.open.first_key_value().is_some_and(|(_, (since, _))| now.saturating_duration_since(*since) > SLOW) {
            return None;
        }
        if g.by_addr.len() >= ADDRS && !g.by_addr.contains_key(&addr) {
            // what is as new says nothing any more
            g.by_addr.retain(|_, s| {
                s.refill(now);
                s.live > 0 || s.tokens < BURST_PER_ADDR
            });
        }
        let known = g.by_addr.len() < ADDRS || g.by_addr.contains_key(&addr);
        let s = if known { g.by_addr.entry(addr).or_insert_with(|| Source::new(now)) } else { &mut g.rest };
        s.refill(now);
        if s.live >= LIVE_PER_ADDR || s.tokens < 1.0 {
            return None;
        }
        s.tokens -= 1.0;
        s.live += 1;
        if full && let Some((_, (_, end))) = g.open.pop_first() {
            let _ = end.send(());
            g.under_way -= 1;
        }
        let (tx, ended) = oneshot::channel();
        let id = g.next;
        g.next += 1;
        g.open.insert(id, (now, tx));
        g.under_way += 1;
        Some(Place { gate: gate.clone(), addr: known.then_some(addr), id, ended })
    }

    /// Whether a peer has to show that it is at its address first.
    pub fn busy(gate: &Mutex<Self>) -> bool {
        gate.lock().unwrap_or_else(PoisonError::into_inner).under_way >= PROVE_FROM
    }
}

/// One incoming link's place. It goes with the link.
pub(crate) struct Place {
    gate: Arc<Mutex<Gate>>,
    addr: Option<IpAddr>,
    id: u64,
    ended: oneshot::Receiver<()>,
}

impl Place {
    /// The handshake is over.
    pub fn up(&mut self) {
        let mut g = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        if g.open.remove(&self.id).is_some() {
            g.under_way = g.under_way.saturating_sub(1);
        }
    }

    /// Returns when a newcomer has got this place.
    pub async fn ended(&mut self) {
        if (&mut self.ended).await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.up();
        let mut g = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        let s = match self.addr {
            Some(a) => g.by_addr.get_mut(&a),
            None => Some(&mut g.rest),
        };
        if let Some(s) = s {
            s.live = s.live.saturating_sub(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn ip(n: u32) -> IpAddr {
        std::net::Ipv4Addr::from(0xC000_0200 + n).into()
    }

    #[test]
    fn one_address_has_its_places_and_its_pace_and_others_theirs() {
        let t = Instant::now();
        let gate = Gate::new(t);
        let mut held: Vec<Place> = Vec::new();
        for _ in 0..LIVE_PER_ADDR {
            let mut p = Gate::enter(&gate, ip(1), t).unwrap();
            p.up();
            held.push(p);
        }
        assert!(Gate::enter(&gate, ip(1), t).is_none(), "all its places are taken");
        assert!(Gate::enter(&gate, "::ffff:192.0.2.1".parse().unwrap(), t).is_none(), "nor by its other name");
        assert!(Gate::enter(&gate, ip(2), t).is_some(), "another one has its own");
        // links that end at once make room, but not a faster pace
        held.clear();
        let more = (0..1_000).filter(|_| Gate::enter(&gate, ip(1), t).is_some()).count();
        assert_eq!(more, (BURST_PER_ADDR as usize) - LIVE_PER_ADDR as usize);
        let later = t + Duration::from_secs(10);
        assert_eq!((0..1_000).filter(|_| Gate::enter(&gate, ip(1), later).is_some()).count(), 10, "one a second");
        assert!(Gate::enter(&gate, ip(1), t).is_none(), "a clock that goes back gives nothing");
    }

    #[test]
    fn handshakes_under_way_are_limited_over_all_addresses_and_end_with_their_place() {
        let t = Instant::now();
        let gate = Gate::new(t);
        let mut held: Vec<Place> = (0..UNDER_WAY).map(|i| Gate::enter(&gate, ip(i), t).unwrap()).collect();
        assert!(Gate::enter(&gate, ip(200), t).is_none());
        held[0].up();
        held[0].up();
        let one = Gate::enter(&gate, ip(200), t).unwrap();
        assert!(Gate::enter(&gate, ip(201), t).is_none(), "one place, not two");
        drop((held, one));
        assert_eq!(gate.lock().unwrap().under_way, 0);
        assert!(gate.lock().unwrap().by_addr.values().all(|s| s.live == 0));
    }

    /// Made-up addresses fill no memory, and take nothing from the ones that are known.
    #[test]
    fn the_addresses_that_are_remembered_are_limited() {
        let t = Instant::now();
        let gate = Gate::new(t);
        for i in 0..5_000 {
            drop(Gate::enter(&gate, ip(i), t));
        }
        assert!(gate.lock().unwrap().by_addr.len() <= ADDRS);
        assert!(Gate::enter(&gate, ip(7), t).is_some(), "one that is remembered");
        assert!(Gate::enter(&gate, ip(9_999), t).is_none(), "the others share one bucket");
        assert!(Gate::enter(&gate, ip(9_999), t + Duration::from_secs(60)).is_some());
        assert!(gate.lock().unwrap().by_addr.len() <= ADDRS);
    }
}
