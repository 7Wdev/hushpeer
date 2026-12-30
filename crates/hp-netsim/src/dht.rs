//! An in-memory DHT for the simulator. Every operation first sends a small packet from the
//! node's socket to the DHT's public address, so the NAT mapping it opens and the source
//! address it records are what a real DHT node would see (BEP-5 stores the observed address;
//! the reflexive address is the observed address). Values: BEP-5 peers per infohash, BEP-44
//! mutable items per key (the highest `seq` wins; signatures were checked by the real crate's
//! constructor on the putting side, so they are not checked again here).
//!
//! Timing: every operation is instant by default. With `HP_NETSIM_DHT=real`, each takes as long
//! as on the real DHT (`DhtTiming::REAL`, M4 spec §15.26), in real time. A test can have its setup
//! at once all the same (`SimDhtStore::at_once`).

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hp_net::dht::DhtApi;
use hp_net::NetError;
use n0_mainline::MutableItem;
use tokio::time::Instant;

use crate::net::{splitmix, unit, HostId, World};

/// The DHT's public address on the virtual internet.
pub const DHT_ADDR: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(198, 51, 100, 1), 6881);

/// One answer recorded by the tap: (infohash, address).
pub type TapEntry = ([u8; 20], SocketAddrV4);

/// The shared store of one simulated DHT.
#[derive(Clone, Default)]
pub struct SimDhtStore {
    inner: Arc<Mutex<Store>>,
}

#[derive(Default)]
struct Store {
    peers: HashMap<[u8; 20], Vec<SocketAddrV4>>,
    /// The tap: a host whose `get_peers` answers are recorded, with their infohashes.
    tap: Option<(HostId, Vec<TapEntry>)>,
    /// Items by (public key, salt); "no salt" is the empty salt. With each, the number of the put
    /// that stored it (for `lapse_items_put_before`).
    mutable: HashMap<([u8; 32], Vec<u8>), (MutableItem, u64)>,
    /// Puts so far.
    puts: u64,
    /// See `SimDhtStore::at_once`.
    at_once: bool,
    /// See `SimDhtStore::timed`.
    timing: Option<DhtTiming>,
}

impl SimDhtStore {
    pub fn new(world: &World) -> Self {
        world.add_sink(DHT_ADDR);
        Self::default()
    }

    /// Starts recording every address the DHT returns to host `h` (§9.2 item 4).
    pub fn tap(&self, h: HostId) {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).tap = Some((h, Vec::new()));
    }

    /// The (infohash, address) answers recorded by the tap so far.
    pub fn tapped(&self) -> Vec<TapEntry> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).tap.as_ref().map(|(_, v)| v.clone()).unwrap_or_default()
    }

    /// Drops every BEP-44 item, as if their publishers had been away longer than an item lives
    /// in the DHT (about 2 h): presence records and invite items lapse. Nodes still running put
    /// theirs again on their own schedule; announced peers (BEP-5) are kept.
    pub fn lapse_items(&self) {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).mutable.clear();
    }

    /// Whether an item (BEP-44) without a salt is stored under `key`.
    pub fn has_item(&self, key: &[u8; 32]) -> bool {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).mutable.contains_key(&(*key, Vec::new()))
    }

    /// How many peers are announced (BEP-5) on `ih` now: what any `get_peers` on it would answer
    /// (M5a §9.2 M2, V10: none on a mailbox tag's `IH_held` or `IH_tag`).
    pub fn announced(&self, ih: &[u8; 20]) -> usize {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).peers.get(ih).map_or(0, Vec::len)
    }

    /// Stores `item` as a node's put does: contacts that are data only have no node (M5a §9.2 M10).
    pub fn put(&self, item: MutableItem) {
        let mut s = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let at = s.puts;
        s.puts += 1;
        s.mutable.insert((*item.key(), item.salt().unwrap_or_default().to_vec()), (item, at));
    }

    /// While `on`, every node's operations are instant, also those of nodes that have a timing. For a
    /// setup whose own time is not what a test measures.
    pub fn at_once(&self, on: bool) {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).at_once = on;
    }

    /// The nodes made from now on have `timing`, whatever `HP_NETSIM_DHT` says: for a test that always runs
    /// with the real DHT's times.
    pub fn timed(&self, timing: DhtTiming) {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).timing = Some(timing);
    }

    /// A point in the order of puts, for `lapse_items_put_before`.
    pub fn mark(&self) -> u64 {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).puts
    }

    /// BEP-44 expiry, selectively (M4 acceptance item 6): drops the items last put before `mark`,
    /// as if more than an item's lifetime (about 2 h) had passed since then without a republish,
    /// and keeps the items put since. Returns how many lapsed.
    pub fn lapse_items_put_before(&self, mark: u64) -> usize {
        let mut s = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let before = s.mutable.len();
        s.mutable.retain(|_, (_, at)| *at >= mark);
        before - s.mutable.len()
    }
}

/// How long one kind of operation takes: a lognormal through `median_ms` and `p95_ms`, and in
/// `tail_pct` % of draws `tail_ms` instead (a rare slow operation).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpTime {
    pub median_ms: f64,
    pub p95_ms: f64,
    pub tail_pct: f64,
    pub tail_ms: f64,
}

impl OpTime {
    const fn of(median_ms: f64, p95_ms: f64) -> Self {
        Self { median_ms, p95_ms, tail_pct: 0.0, tail_ms: 0.0 }
    }

    /// One draw from the generator `x`.
    pub fn draw(&self, x: &mut u64) -> Duration {
        if unit(x) * 100.0 < self.tail_pct {
            return Duration::from_secs_f64(self.tail_ms / 1000.0);
        }
        // Box-Muller; 1.645 is the standard normal's 95th percentile
        let sigma = (self.p95_ms / self.median_ms).ln() / 1.645;
        let (u1, u2) = (unit(x).max(1e-12), unit(x));
        let z = (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos();
        Duration::from_secs_f64(self.median_ms * (sigma * z).exp() / 1000.0)
    }
}

/// Round trips a timed DHT operation makes, for a host with an access link (M4 spec §15.29,
/// assumed from the iterative lookup, not measured): the first answer after about 2 (a cached
/// close node, then a closer one), a lookup's end after about 6, a store after its lookup and one
/// more. Each round costs the host's own extra round trip.
const ROUNDS_FIRST: u32 = 2;
const ROUNDS_END: u32 = 6;
const ROUNDS_STORE: u32 = 7;

/// The DHT's timing (M4 spec §15.26).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DhtTiming {
    /// From the node's start until its routing table is usable.
    pub bootstrap: OpTime,
    /// A BEP-44 put; the item is visible to lookups when it completes.
    pub put: OpTime,
    /// A BEP-5 announce; the address is visible to lookups when it completes.
    pub announce: OpTime,
    /// A lookup, to its first answer, when the value is there.
    pub first: OpTime,
    /// A lookup, to its end, when it found something.
    pub end_found: OpTime,
    /// A lookup, to its end, when it found nothing.
    pub end_empty: OpTime,
    /// The share of lookups (%) that find nothing although the value is there.
    pub miss_pct: f64,
}

impl DhtTiming {
    /// The real Mainline DHT as measured from home broadband in spike S1 (`n0-mainline 0.8.0`;
    /// `docs/spikes/dht-punch.md`, section 1 on the owner's PC and "Lookups to their end" on the
    /// friend's PC), the two sets pooled.
    pub const REAL: Self = Self {
        // S1: 3.0-3.2 s, T5 3.3-3.9 s; friend's PC: 3.2 and 1.9 s
        bootstrap: OpTime::of(3000.0, 3900.0),
        // S1: medians 3.3 and 3.8 s, p95 4.1 and 5.4 s; friend's PC: 3.68 s, p95 5.85 s
        put: OpTime::of(3600.0, 5600.0),
        // S1: 3.7 s, p95 4.4 s, and one of 20 at 15.7 s; friend's PC: 3.00 s, p95 6.55 s
        announce: OpTime { median_ms: 3300.0, p95_ms: 6000.0, tail_pct: 2.5, tail_ms: 15_700.0 },
        // S1: 250 ms (p95 283) and 234-239 ms (p95 299-363); friend's PC: 235 ms and 234 ms,
        // p95 1.32 s and 0.33 s
        first: OpTime::of(235.0, 400.0),
        // friend's PC: 2.60 s, p95 7.51 s (BEP-44) and 2.53 s, p95 10.66 s (BEP-5)
        end_found: OpTime::of(2550.0, 8500.0),
        // friend's PC: 3.00 s, p95 11.99 s (BEP-44) and 3.00 s, p95 9.01 s (BEP-5)
        end_empty: OpTime::of(3000.0, 10_000.0),
        // friend's PC: 1 of 20 (BEP-44) and 2 of 20 (BEP-5) lookups found nothing
        miss_pct: 7.5,
    };

    /// `HP_NETSIM_DHT`: `real` for `REAL`; unset or `instant` for none (every operation instant).
    pub fn from_env() -> Option<Self> {
        match std::env::var("HP_NETSIM_DHT").ok()?.as_str() {
            "real" => Some(Self::REAL),
            _ => None,
        }
    }
}

/// The timing of one node's DHT, and its draws.
struct Clocked {
    timing: DhtTiming,
    started: Instant,
    boot: Duration,
    /// `HP_SIM_FILL_MS`: from the end of the start's DNS wait until the routing table has its
    /// first nodes; `None`: the table is reported only when the bootstrap (`boot`) ends.
    fill: Option<Duration>,
    /// The start's DNS wait (`HP_SIM_DNS_MS`), which comes before the table can fill.
    dns: Duration,
    rng: Mutex<u64>,
}

/// `HP_SIM_FILL_MS=MEDIAN,P95` (ms): the routing table has its first nodes this long after the
/// start's DNS wait, one round to the bootstrap (or cached) nodes, and `table_size` reports them
/// from then on, so `hp-net` is `Ready` as on the live DHT (M4 §15.27 lever (c)); the full
/// bootstrap (`DhtTiming::bootstrap`) still ends later. Calibrated on Phase 3's real starts
/// (2026-12-10): 79 ms from 64 cached nodes, no DNS; 725-819 ms cold, DNS (about 0.46-0.84 s on
/// that PC) included. Unset: the table is reported only when the full bootstrap ends.
fn fill_from_env() -> Option<OpTime> {
    let v = std::env::var("HP_SIM_FILL_MS").ok()?;
    let (m, p) = v.split_once(',')?;
    Some(OpTime::of(m.trim().parse().ok()?, p.trim().parse().ok()?))
}

/// One node's view of the DHT: its host and socket port, and the shared store.
#[derive(Clone)]
pub struct SimDht {
    world: World,
    host: HostId,
    port: u16,
    store: SimDhtStore,
    clock: Option<Arc<Clocked>>,
}

impl SimDht {
    /// Timing from `SimDhtStore::timed` or `HP_NETSIM_DHT`; the draws are seeded from `HP_NETSIM_SEED` (default 1) and the
    /// order in which the process creates nodes, so the same runs draw the same durations.
    pub fn new(world: &World, host: HostId, port: u16, store: &SimDhtStore) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NODES: AtomicU64 = AtomicU64::new(0);
        let d = Self { world: world.clone(), host, port, store: store.clone(), clock: None };
        let timing = d.lock().timing;
        match timing.or_else(DhtTiming::from_env) {
            Some(t) => {
                let base: u64 = std::env::var("HP_NETSIM_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(1);
                d.with_timing(t, base.wrapping_mul(7_000_003).wrapping_add(NODES.fetch_add(1, Ordering::Relaxed)))
            }
            None => d,
        }
    }

    /// This node's operations take `timing`, drawn from `seed`; its bootstrap starts now. A host
    /// with an access link adds its own round trips and radio (`World::dht_access`, §15.29).
    pub fn with_timing(mut self, timing: DhtTiming, seed: u64) -> Self {
        let mut x = seed ^ 0x5DEE_CE66_D1CE_4E5B;
        splitmix(&mut x);
        let boot = timing.bootstrap.draw(&mut x);
        let (promo, rtt) = self.world.dht_access(self.host, boot);
        let boot = boot + promo + rtt * ROUNDS_END;
        // drawn from a stream of its own, so turning the knob on leaves every other draw as it was
        let fill = fill_from_env().map(|f| {
            let mut y = x ^ 0xF111_F111_F111_F111;
            splitmix(&mut y);
            f.draw(&mut y) + promo + rtt
        });
        self.clock = Some(Arc::new(Clocked { timing, started: Instant::now(), boot, fill, dns: Duration::ZERO, rng: Mutex::new(x) }));
        self
    }

    /// The start waits `dns` for DNS before the DHT can fill its table (`HP_SIM_DNS_MS`). The
    /// bootstrap's own timing already includes DNS (it was measured from before
    /// `Dht::client()`), so only the table fill (`HP_SIM_FILL_MS`) moves.
    pub fn after_dns(mut self, dns: Duration) -> Self {
        if let Some(c) = self.clock.as_mut().and_then(Arc::get_mut) {
            c.dns = dns;
        }
        self
    }

    /// This node's timing, unless the DHT answers at once now (`SimDhtStore::at_once`).
    fn clock(&self) -> Option<&Clocked> {
        self.clock.as_deref().filter(|_| !self.lock().at_once)
    }

    /// What this host's access link adds (§15.29): (promotion, round trip per round); zero
    /// without timing or without an access link.
    fn phone(&self, busy_for: Duration) -> (Duration, Duration) {
        if self.clock().is_none() {
            return (Duration::ZERO, Duration::ZERO);
        }
        self.world.dht_access(self.host, busy_for)
    }

    /// A duration of kind `op`, or zero without timing.
    fn draw(&self, op: impl Fn(&DhtTiming) -> OpTime) -> Duration {
        match self.clock() {
            Some(c) => op(&c.timing).draw(&mut c.rng.lock().unwrap_or_else(|p| p.into_inner())),
            None => Duration::ZERO,
        }
    }

    /// Whether this lookup misses (finds nothing although the value is there).
    fn misses(&self) -> bool {
        match self.clock() {
            Some(c) => unit(&mut c.rng.lock().unwrap_or_else(|p| p.into_inner())) * 100.0 < c.timing.miss_pct,
            None => false,
        }
    }

    async fn wait(&self, d: Duration) {
        if !d.is_zero() {
            tokio::time::sleep(d).await;
        }
    }

    /// The peers stored on `ih` now.
    fn peers_now(&self, ih: [u8; 20]) -> Vec<SocketAddrV4> {
        self.lock().peers.get(&ih).cloned().unwrap_or_default()
    }

    /// Records answers given to this host, if it is tapped.
    fn record(&self, ih: [u8; 20], v: &[SocketAddrV4]) {
        let mut s = self.lock();
        let host = self.host;
        if let Some((t, rec)) = s.tap.as_mut()
            && *t == host
        {
            rec.extend(v.iter().map(|a| (ih, *a)));
        }
    }

    /// A `get_peers` lookup: `each` gets the answers as they come. Without timing, all at once.
    /// With it: the peers stored by the first answer at `first`, any stored since then at the end
    /// of the lookup (`end_found`, or `end_empty` if nothing was there at the first answer).
    async fn lookup_peers(&self, ih: [u8; 20], mut each: impl FnMut(Vec<SocketAddrV4>)) {
        if self.observed().is_none() {
            return;
        }
        if self.clock().is_none() {
            let v = self.peers_now(ih);
            self.record(ih, &v);
            if !v.is_empty() {
                each(v);
            }
            return;
        }
        let start = Instant::now();
        let miss = self.misses();
        let first = self.draw(|t| t.first);
        let (promo, rtt) = self.phone(first);
        let first = first + promo + rtt * ROUNDS_FIRST;
        self.wait(first).await;
        let v = if miss { Vec::new() } else { self.peers_now(ih) };
        let end = (if v.is_empty() { self.draw(|t| t.end_empty) } else { self.draw(|t| t.end_found) } + promo + rtt * ROUNDS_END).max(first);
        self.record(ih, &v);
        let given = v.clone();
        if !v.is_empty() {
            each(v);
        }
        tokio::time::sleep_until(start + end).await;
        if miss {
            return;
        }
        let later: Vec<SocketAddrV4> = self.peers_now(ih).into_iter().filter(|a| !given.contains(a)).collect();
        self.record(ih, &later);
        if !later.is_empty() {
            each(later);
        }
    }

    /// A BEP-44 lookup of (`key`, `salt`): the first item `accept` takes. With timing: the item
    /// stored at the first answer, else the one stored at the end of the lookup (`end_empty`).
    async fn lookup_item(&self, key: [u8; 32], salt: Vec<u8>, mut accept: impl FnMut(&MutableItem) -> bool) -> Option<MutableItem> {
        self.observed()?;
        let get = |d: &Self| d.lock().mutable.get(&(key, salt.clone())).map(|(i, _)| i.clone());
        if self.clock().is_none() {
            return get(self).filter(|i| accept(i));
        }
        let start = Instant::now();
        let miss = self.misses();
        let first = self.draw(|t| t.first);
        let (promo, rtt) = self.phone(first);
        let first = first + promo + rtt * ROUNDS_FIRST;
        self.wait(first).await;
        if !miss && let Some(i) = get(self).filter(|i| accept(i)) {
            return Some(i);
        }
        let end = (self.draw(|t| t.end_empty) + promo + rtt * ROUNDS_END).max(first);
        tokio::time::sleep_until(start + end).await;
        if miss {
            return None;
        }
        get(self).filter(|i| accept(i))
    }

    /// The address the DHT observes for this node now (opens or refreshes the NAT mapping).
    fn observed(&self) -> Option<SocketAddrV4> {
        self.world.send(self.host, self.port, DHT_ADDR, vec![b'd'])
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Store> {
        self.store.inner.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Spec §3.1, §15.35: the routing table's nodes as `nodes()` reports them once bootstrapped,
/// `NODE_CACHE_MAX` addresses from the benchmarking range 198.18.0.0/15. The simulator has no
/// routing table and never dials them. A real device restarts with a fresh cache (the friend's PC
/// with 64 nodes, Phase 3), so the engine starts the restarted node from the cache alone
/// (`cached_only`), with no DNS on the start path. Without this, every simulated restart took
/// the first-start path with the public hosts.
fn sim_table() -> hp_net::dht::NodeCache {
    hp_net::dht::NodeCache((0..hp_net::dht::NODE_CACHE_MAX).map(|i| SocketAddrV4::new(std::net::Ipv4Addr::new(198, 18, (i / 250) as u8, (i % 250 + 1) as u8), 6881)).collect())
}

impl DhtApi for SimDht {
    async fn nodes(&self) -> hp_net::dht::NodeCache {
        let booted = self.clock().is_none_or(|c| Instant::now() >= c.started + c.boot);
        if booted && self.observed().is_some() { sim_table() } else { hp_net::dht::NodeCache::default() }
    }

    async fn table_size(&self) -> usize {
        // `HP_SIM_FILL_MS`: non-empty once the first nodes answered, before the full bootstrap
        if let Some(c) = self.clock()
            && let Some(f) = c.fill
        {
            let at = (c.started + c.dns + f).min(c.started + c.boot);
            return usize::from(Instant::now() >= at && self.observed().is_some());
        }
        usize::from(self.bootstrapped().await)
    }

    async fn bootstrapped(&self) -> bool {
        if let Some(c) = self.clock() {
            tokio::time::sleep_until(c.started + c.boot).await;
        }
        self.observed().is_some()
    }

    async fn public_v4(&self) -> Option<SocketAddrV4> {
        self.observed()
    }

    async fn local_port(&self) -> Option<u16> {
        Some(self.port)
    }

    async fn announce(&self, ih: [u8; 20], port: Option<u16>) -> Result<(), NetError> {
        let seen = self.observed().ok_or_else(|| NetError::Dht("unreachable".into()))?;
        let a = match port {
            Some(p) => SocketAddrV4::new(*seen.ip(), p),
            None => seen,
        };
        let d = self.draw(|t| t.announce);
        let (promo, rtt) = self.phone(d);
        self.wait(d + promo + rtt * ROUNDS_STORE).await;
        let mut s = self.lock();
        let v = s.peers.entry(ih).or_default();
        if !v.contains(&a) {
            v.push(a);
        }
        Ok(())
    }

    async fn get_peers(&self, ih: [u8; 20]) -> Vec<SocketAddrV4> {
        let mut out = Vec::new();
        self.lookup_peers(ih, |v| out.extend(v)).await;
        out
    }

    async fn get_peers_each<F: FnMut(Vec<SocketAddrV4>) + Send + 'static>(&self, ih: [u8; 20], each: F) {
        self.lookup_peers(ih, each).await;
    }

    async fn put_mutable(&self, item: MutableItem) -> Result<(), NetError> {
        if self.observed().is_none() {
            return Err(NetError::Dht("unreachable".into()));
        }
        let d = self.draw(|t| t.put);
        let (promo, rtt) = self.phone(d);
        self.wait(d + promo + rtt * ROUNDS_STORE).await;
        let mut s = self.lock();
        let key = (*item.key(), item.salt().unwrap_or_default().to_vec());
        let newer = s.mutable.get(&key).is_none_or(|(old, _)| item.seq() >= old.seq());
        if newer {
            let at = s.puts;
            s.puts += 1;
            s.mutable.insert(key, (item, at));
        }
        Ok(())
    }

    async fn get_mutable_first<F: FnMut(&MutableItem) -> bool + Send + 'static>(&self, key: [u8; 32], accept: F) -> Option<MutableItem> {
        self.lookup_item(key, Vec::new(), accept).await
    }

    async fn get_mutable_salted(&self, key: [u8; 32], salt: Vec<u8>) -> Option<MutableItem> {
        self.lookup_item(key, salt, |_| true).await
    }

    async fn send_datagram(&self, d: Vec<u8>, to: SocketAddrV4) {
        self.world.send(self.host, self.port, to, d);
    }
}
