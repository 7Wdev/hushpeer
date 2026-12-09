//! The virtual network: realms, hosts, NAT boxes, packet delivery.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::{self, IoSliceMut};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};
use tokio::sync::mpsc;
use tokio::time::Instant;

/// One-way delay of every delivered packet when no `PathModel` is set.
pub const LATENCY: Duration = Duration::from_millis(20);

/// Conditions of the paths across the virtual internet (M4 latency pass, stand-in 2026-12-03):
/// each pair of hosts gets a one-way delay drawn once in `delay_ms`, the same both ways; each
/// packet adds a jitter in `0..=jitter_ms` and is lost with probability `loss_pct` %. A path
/// keeps its packets in order (a packet never arrives before one sent earlier on that path).
/// Every draw comes from `seed`, so runs with the same seed see the same paths and the same
/// sequence of draws (packet timing between tasks still varies with the machine).
///
/// `rate_kbps` (M4 §15.22, orch's condition on Decision 14): each directed path also has a
/// bottleneck of that rate with a tail-drop queue of `queue_kb`. A packet waits for the packets
/// ahead of it to be serialised, and one that would overfill the queue is lost. `None`: no
/// bottleneck (only delay, jitter and random loss).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PathModel {
    pub seed: u64,
    pub delay_ms: (u32, u32),
    pub jitter_ms: u32,
    pub loss_pct: f64,
    pub rate_kbps: Option<u32>,
    pub queue_kb: u32,
}

impl PathModel {
    /// Wide-area paths between home networks: 30–150 ms one way, 10 ms jitter, 1 % loss.
    pub fn internet(seed: u64) -> Self {
        Self { seed, delay_ms: (30, 150), jitter_ms: 10, loss_pct: 1.0, rate_kbps: None, queue_kb: 64 }
    }

    /// `HP_NETSIM_PATHS`: `internet`, or `MIN-MAX,JITTER,LOSS[,RATE_KBPS[,QUEUE_KB]]` (ms, ms, %,
    /// kbit/s, KiB; queue 64 KiB if not given), e.g. `30-150,10,3` or `30-150,10,3,2000,64`;
    /// `HP_NETSIM_SEED` (default 1) is the base seed. Unset: no model (the fixed `LATENCY`).
    /// Each world created in the process takes the next seed after the base, so the runs of one
    /// test draw different paths, and the same runs again draw the same ones.
    pub fn from_env() -> Option<Self> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static WORLDS: AtomicU64 = AtomicU64::new(0);
        let v = std::env::var("HP_NETSIM_PATHS").ok()?;
        let base: u64 = std::env::var("HP_NETSIM_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(1);
        let seed = base.wrapping_mul(1_000_003).wrapping_add(WORLDS.fetch_add(1, Ordering::Relaxed));
        if v == "internet" {
            return Some(Self::internet(seed));
        }
        let mut it = v.split(',');
        let (lo, hi) = it.next()?.split_once('-')?;
        let delay_ms = (lo.trim().parse().ok()?, hi.trim().parse().ok()?);
        let jitter_ms = it.next()?.trim().parse().ok()?;
        let loss_pct = it.next()?.trim().parse().ok()?;
        let rate_kbps = match it.next() {
            Some(r) => Some(r.trim().parse().ok()?),
            None => None,
        };
        let queue_kb = match it.next() {
            Some(q) => q.trim().parse().ok()?,
            None => 64,
        };
        Some(Self { seed, delay_ms, jitter_ms, loss_pct, rate_kbps, queue_kb })
    }
}

/// SplitMix64: the path model's generator (no dependency, reproducible).
pub(crate) fn splitmix(x: &mut u64) -> u64 {
    *x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// A uniform draw in `[0, 1)`.
pub(crate) fn unit(x: &mut u64) -> f64 {
    (splitmix(x) >> 11) as f64 / (1u64 << 53) as f64
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HostId(pub usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NatId(pub usize);

/// RFC 4787 mapping behaviour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mapping {
    EndpointIndependent,
    AddressDependent,
    /// "Symmetric".
    AddressPortDependent,
}

/// RFC 4787 filtering behaviour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filtering {
    /// "Full cone".
    EndpointIndependent,
    /// "Address-restricted".
    AddressDependent,
    /// "Port-restricted".
    AddressPortDependent,
}

#[derive(Clone, Copy, Debug)]
pub struct NatCfg {
    pub mapping: Mapping,
    pub filtering: Filtering,
    pub hairpin: bool,
    pub lifetime: Duration,
}

impl NatCfg {
    pub fn new(mapping: Mapping, filtering: Filtering) -> Self {
        Self { mapping, filtering, hairpin: false, lifetime: Duration::from_secs(120) }
    }
}

/// A socket's receive queue: (datagram, observed source).
type Inbox = mpsc::UnboundedSender<(Vec<u8>, SocketAddr)>;

/// A packet waiting on its path: (arrival time, datagram, observed source, receiver).
type Job = (Instant, Vec<u8>, SocketAddr, Inbox);

/// A path's delivery queue: one task delivers its packets in order, each at its arrival time.
fn path_queue() -> mpsc::UnboundedSender<Job> {
    let (q, mut rx) = mpsc::unbounded_channel::<Job>();
    tokio::spawn(async move {
        while let Some((at, data, from, tx)) = rx.recv().await {
            tokio::time::sleep_until(at).await;
            let _ = tx.send((data, from));
        }
    });
    q
}

/// A realm: `None` is the public internet; `Some(n)` is the inside of NAT `n`.
type Realm = Option<NatId>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum MapKey {
    Eim(SocketAddrV4),
    Adm(SocketAddrV4, Ipv4Addr),
    Apdm(SocketAddrV4, SocketAddrV4),
}

struct MapEntry {
    inner: SocketAddrV4,
    /// Remote endpoints this mapping has sent to (filtering).
    sent_to: HashSet<SocketAddrV4>,
    last: Instant,
}

struct Nat {
    cfg: NatCfg,
    /// The NAT's own realm (where its public address lives).
    outer: Realm,
    public: Ipv4Addr,
    by_key: HashMap<MapKey, u16>,
    by_port: HashMap<u16, MapEntry>,
    next_port: u16,
}

struct Host {
    realm: Realm,
    ip: Ipv4Addr,
}

#[derive(Default)]
struct Inner {
    hosts: Vec<Host>,
    nats: Vec<Nat>,
    /// Bound sockets: (realm, address) → receiver.
    sockets: HashMap<(Realm, SocketAddrV4), Inbox>,
    /// Observers (the DHT): a public address whose packets are only recorded, never delivered.
    sinks: HashSet<SocketAddrV4>,
    delivered: u64,
    dropped: u64,
    /// The tap (§9.2 item 4): a host whose received datagrams' source addresses are recorded.
    tap: Option<(HostId, Vec<SocketAddrV4>)>,
    /// Host pairs whose datagrams are dropped, both ways (`World::block`; acceptance tests).
    blocked: std::collections::HashSet<(usize, usize)>,
    /// Path conditions (`None`: every packet takes `LATENCY`), the generator's state, and per
    /// directed host pair the arrival time of its last packet (to keep a path in order).
    paths: Option<PathModel>,
    draws: u64,
    path_last: HashMap<(usize, usize), Instant>,
    /// Per directed host pair under a bottleneck, when its bottleneck is free again.
    path_busy: HashMap<(usize, usize), Instant>,
    /// Per directed host pair under a path model, its delivery queue.
    queues: HashMap<(usize, usize), mpsc::UnboundedSender<Job>>,
    /// Packets the path model lost.
    lost: u64,
}

/// The whole network. Cheap to clone.
#[derive(Clone, Default)]
pub struct World(Arc<Mutex<Inner>>);

impl fmt::Debug for World {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("World")
    }
}

/// Where a packet ends up after crossing the NATs on its way.
enum Arrival {
    Socket(Realm, SocketAddrV4, SocketAddrV4),
    /// The source address the observer saw.
    Sink(SocketAddrV4),
    Dropped,
}

impl World {
    /// A network; with `HP_NETSIM_PATHS` set, under that `PathModel` (see `PathModel::from_env`).
    pub fn new() -> Self {
        let w = Self::default();
        w.set_paths(PathModel::from_env());
        w
    }

    /// Path conditions for every packet from now on; `None` restores the fixed `LATENCY`.
    pub fn set_paths(&self, m: Option<PathModel>) {
        let mut w = self.lock();
        w.draws = m.map_or(0, |m| m.seed);
        w.paths = m;
        w.path_last.clear();
        w.queues.clear();
    }

    /// The path model in force, if any.
    pub fn paths(&self) -> Option<PathModel> {
        self.lock().paths
    }

    /// Packets lost by the path model so far.
    pub fn lost(&self) -> u64 {
        self.lock().lost
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A NAT with public address `public` in realm `outer` (`None` = the internet).
    pub fn add_nat(&self, cfg: NatCfg, public: Ipv4Addr, outer: Option<NatId>) -> NatId {
        let mut w = self.lock();
        w.nats.push(Nat { cfg, outer, public, by_key: HashMap::new(), by_port: HashMap::new(), next_port: 40_000 });
        NatId(w.nats.len() - 1)
    }

    /// A host with address `ip` in realm `behind` (`None` = a public host).
    pub fn add_host(&self, ip: Ipv4Addr, behind: Option<NatId>) -> HostId {
        let mut w = self.lock();
        w.hosts.push(Host { realm: behind, ip });
        HostId(w.hosts.len() - 1)
    }

    /// A public address whose packets are observed, not delivered (the DHT).
    pub fn add_sink(&self, a: SocketAddrV4) {
        self.lock().sinks.insert(a);
    }

    pub fn host_ip(&self, h: HostId) -> Ipv4Addr {
        self.lock().hosts[h.0].ip
    }

    /// Starts recording the source address of every datagram host `h` receives.
    pub fn tap(&self, h: HostId) {
        self.lock().tap = Some((h, Vec::new()));
    }

    /// Drops every datagram between hosts `a` and `b`, both ways, until `unblock` (tests: a device
    /// that cannot reach a given relay). The NATs on the way still see the packets.
    pub fn block(&self, a: HostId, b: HostId) {
        let mut w = self.lock();
        w.blocked.insert((a.0, b.0));
        w.blocked.insert((b.0, a.0));
    }

    /// Undoes `block`.
    pub fn unblock(&self, a: HostId, b: HostId) {
        let mut w = self.lock();
        w.blocked.remove(&(a.0, b.0));
        w.blocked.remove(&(b.0, a.0));
    }

    /// The source addresses recorded by the tap so far.
    pub fn tapped(&self) -> Vec<SocketAddrV4> {
        self.lock().tap.as_ref().map(|(_, v)| v.clone()).unwrap_or_default()
    }

    /// (delivered, dropped) packets so far.
    pub fn counts(&self) -> (u64, u64) {
        let w = self.lock();
        (w.delivered, w.dropped)
    }

    /// Binds a socket on host `h`, port `port`.
    pub fn bind(&self, h: HostId, port: u16) -> Arc<SimSocket> {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut w = self.lock();
        let host = &w.hosts[h.0];
        let local = SocketAddrV4::new(host.ip, port);
        let realm = host.realm;
        w.sockets.insert((realm, local), tx);
        Arc::new(SimSocket { world: self.clone(), host: h, local, inbox: Mutex::new(rx) })
    }

    /// Sends a packet and returns the source address the destination observes (`None` if the
    /// packet was dropped on the way). Delivery to a socket happens after `LATENCY`.
    pub fn send(&self, h: HostId, from_port: u16, to: SocketAddrV4, data: Vec<u8>) -> Option<SocketAddrV4> {
        let arrival = {
            let mut w = self.lock();
            let host = &w.hosts[h.0];
            let (realm, src) = (host.realm, SocketAddrV4::new(host.ip, from_port));
            let a = w.route(realm, src, to);
            match a {
                Arrival::Dropped => w.dropped += 1,
                _ => w.delivered += 1,
            }
            a
        };
        match arrival {
            Arrival::Dropped => None,
            Arrival::Sink(seen) => Some(seen),
            Arrival::Socket(realm, dst, seen) => {
                let (tx, at, queue) = {
                    let mut w = self.lock();
                    let host = w.hosts.iter().position(|x| x.realm == realm && x.ip == *dst.ip());
                    if host.is_some_and(|hh| w.blocked.contains(&(h.0, hh))) {
                        w.lost += 1;
                        return Some(seen);
                    }
                    let Some(at) = w.arrival(h.0, host, data.len()) else {
                        // lost on the way: the NATs saw it (their state is updated), the receiver not
                        w.lost += 1;
                        return Some(seen);
                    };
                    if let (Some(hh), Some((t, v))) = (host, w.tap.as_mut())
                        && t.0 == hh
                    {
                        v.push(seen);
                    }
                    // under a path model a path's packets go through its queue, in order; a queue
                    // whose task has ended (its runtime stopped: a node restarted) is replaced
                    let queue = match (w.paths, host) {
                        (Some(_), Some(hh)) => {
                            let q = w.queues.entry((h.0, hh)).or_insert_with(path_queue);
                            if q.is_closed() {
                                *q = path_queue();
                            }
                            Some(q.clone())
                        }
                        _ => None,
                    };
                    (w.sockets.get(&(realm, dst)).cloned(), at, queue)
                };
                match (tx, queue) {
                    (Some(tx), Some(q)) => {
                        let _ = q.send((at, data, SocketAddr::V4(seen), tx));
                    }
                    (Some(tx), None) => {
                        tokio::spawn(async move {
                            tokio::time::sleep_until(at).await;
                            let _ = tx.send((data, SocketAddr::V4(seen)));
                        });
                    }
                    (None, _) => {}
                }
                Some(seen)
            }
        }
    }
}

impl Inner {
    /// When a packet from host `from` to host `to` arrives, or `None` if the path model loses it.
    fn arrival(&mut self, from: usize, to: Option<usize>, len: usize) -> Option<Instant> {
        let now = Instant::now();
        let (Some(m), Some(to)) = (self.paths, to) else { return Some(now + LATENCY) };
        if unit(&mut self.draws) * 100.0 < m.loss_pct {
            return None;
        }
        // the bottleneck: the packet leaves once those ahead of it are serialised; one that would
        // overfill the queue is dropped (tail drop)
        let mut depart = now;
        if let Some(r) = m.rate_kbps.filter(|r| *r > 0) {
            let bytes_per_s = f64::from(r) * 1000.0 / 8.0;
            let busy = self.path_busy.get(&(from, to)).copied().unwrap_or(now).max(now);
            let backlog = busy.saturating_duration_since(now).as_secs_f64() * bytes_per_s;
            if backlog + len as f64 > f64::from(m.queue_kb) * 1024.0 {
                return None;
            }
            depart = busy + Duration::from_secs_f64(len as f64 / bytes_per_s);
            self.path_busy.insert((from, to), depart);
        }
        // the pair's delay: a draw of its own, the same both ways and in every run with this seed
        let (a, b) = (from.min(to) as u64, from.max(to) as u64);
        let mut k = m.seed ^ (a << 32 | b).wrapping_mul(0xA24B_AED4_963E_E407);
        let span = f64::from(m.delay_ms.1.saturating_sub(m.delay_ms.0));
        let base = f64::from(m.delay_ms.0) + unit(&mut k) * span;
        let jitter = unit(&mut self.draws) * f64::from(m.jitter_ms);
        let at = depart + Duration::from_secs_f64((base + jitter) / 1000.0);
        // in order on the path
        let last = self.path_last.entry((from, to)).or_insert(at);
        let at = at.max(*last);
        *last = at;
        Some(at)
    }

    /// Routes a packet sent from `src` in `realm` to `to`.
    fn route(&mut self, realm: Realm, src: SocketAddrV4, to: SocketAddrV4) -> Arrival {
        let now = Instant::now();
        let mut realm = realm;
        let mut src = src;
        loop {
            // a host or socket in this realm with that address: delivered inside the realm
            if self.sockets.contains_key(&(realm, to)) {
                return Arrival::Socket(realm, to, src);
            }
            let Some(n) = realm else { break };
            // hairpin: the destination is this NAT's own public address
            let public = self.nats[n.0].public;
            let outer = self.nats[n.0].outer;
            let out = self.map_out(n, src, to, now);
            if *to.ip() == public {
                if !self.nats[n.0].cfg.hairpin {
                    return Arrival::Dropped;
                }
                return self.inbound(n, out, to, now);
            }
            src = out;
            realm = outer;
        }
        // the public internet
        if self.sinks.contains(&to) {
            return Arrival::Sink(src);
        }
        // a NAT whose public address is `to`
        if let Some(n) = self.nats.iter().position(|x| x.outer.is_none() && x.public == *to.ip()) {
            return self.inbound(NatId(n), src, to, now);
        }
        Arrival::Dropped
    }

    /// Outbound translation at NAT `n`: the mapping for (`src`, `to`), created if needed.
    fn map_out(&mut self, n: NatId, src: SocketAddrV4, to: SocketAddrV4, now: Instant) -> SocketAddrV4 {
        let nat = &mut self.nats[n.0];
        let key = match nat.cfg.mapping {
            Mapping::EndpointIndependent => MapKey::Eim(src),
            Mapping::AddressDependent => MapKey::Adm(src, *to.ip()),
            Mapping::AddressPortDependent => MapKey::Apdm(src, to),
        };
        let lifetime = nat.cfg.lifetime;
        let live = nat.by_key.get(&key).copied().filter(|p| nat.by_port.get(p).is_some_and(|e| now.duration_since(e.last) < lifetime));
        let port = match live {
            Some(p) => p,
            None => {
                let p = nat.next_port;
                nat.next_port = nat.next_port.wrapping_add(1).max(1024);
                nat.by_key.insert(key, p);
                nat.by_port.insert(p, MapEntry { inner: src, sent_to: HashSet::new(), last: now });
                p
            }
        };
        if let Some(e) = nat.by_port.get_mut(&port) {
            e.sent_to.insert(to);
            e.last = now;
        }
        SocketAddrV4::new(nat.public, port)
    }

    /// Inbound at NAT `n` from `src` to its public `to`: the filtering check, then the inner
    /// destination (which may be behind a further NAT).
    fn inbound(&mut self, n: NatId, src: SocketAddrV4, to: SocketAddrV4, now: Instant) -> Arrival {
        let nat = &mut self.nats[n.0];
        let Some(e) = nat.by_port.get_mut(&to.port()) else { return Arrival::Dropped };
        if now.duration_since(e.last) >= nat.cfg.lifetime {
            return Arrival::Dropped;
        }
        let allowed = match nat.cfg.filtering {
            Filtering::EndpointIndependent => true,
            Filtering::AddressDependent => e.sent_to.iter().any(|a| a.ip() == src.ip()),
            Filtering::AddressPortDependent => e.sent_to.contains(&src),
        };
        if !allowed {
            return Arrival::Dropped;
        }
        e.last = now;
        let inner = e.inner;
        let realm = Some(n);
        if self.sockets.contains_key(&(realm, inner)) {
            return Arrival::Socket(realm, inner, src);
        }
        // a nested NAT inside this one (carrier NAT → home NAT)
        if let Some(m) = self.nats.iter().position(|x| x.outer == realm && x.public == *inner.ip()) {
            return self.inbound(NatId(m), src, inner, now);
        }
        Arrival::Dropped
    }
}

/// A UDP socket on a virtual host.
pub struct SimSocket {
    world: World,
    host: HostId,
    local: SocketAddrV4,
    inbox: Mutex<mpsc::UnboundedReceiver<(Vec<u8>, SocketAddr)>>,
}

impl fmt::Debug for SimSocket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SimSocket({})", self.local)
    }
}

impl SimSocket {
    pub fn host(&self) -> HostId {
        self.host
    }
    pub fn port(&self) -> u16 {
        self.local.port()
    }
    pub fn world(&self) -> &World {
        &self.world
    }
}

#[derive(Debug)]
struct Always;

impl UdpPoller for Always {
    fn poll_writable(self: Pin<&mut Self>, _cx: &mut Context) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

impl AsyncUdpSocket for SimSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(Always)
    }

    fn try_send(&self, t: &Transmit) -> io::Result<()> {
        let SocketAddr::V4(to) = t.destination else { return Err(io::Error::new(io::ErrorKind::Unsupported, "IPv4 only")) };
        let seg = t.segment_size.unwrap_or(t.contents.len()).max(1);
        for chunk in t.contents.chunks(seg) {
            self.world.send(self.host, self.local.port(), to, chunk.to_vec());
        }
        Ok(())
    }

    fn poll_recv(&self, cx: &mut Context, bufs: &mut [IoSliceMut<'_>], meta: &mut [RecvMeta]) -> Poll<io::Result<usize>> {
        let mut rx = self.inbox.lock().unwrap_or_else(|p| p.into_inner());
        let mut n = 0;
        let slots = bufs.len().min(meta.len());
        while n < slots {
            let item = if n == 0 {
                match rx.poll_recv(cx) {
                    Poll::Ready(Some(x)) => x,
                    Poll::Ready(None) => return Poll::Ready(Err(io::Error::other("closed"))),
                    Poll::Pending => return Poll::Pending,
                }
            } else {
                match rx.try_recv() {
                    Ok(x) => x,
                    Err(_) => break,
                }
            };
            let (b, from) = item;
            if bufs[n].len() < b.len() {
                continue;
            }
            bufs[n][..b.len()].copy_from_slice(&b);
            meta[n] = RecvMeta { addr: from, len: b.len(), stride: b.len(), ecn: None, dst_ip: None };
            n += 1;
        }
        Poll::Ready(Ok(n))
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(SocketAddr::V4(self.local))
    }

    fn max_transmit_segments(&self) -> usize {
        1
    }

    fn max_receive_segments(&self) -> usize {
        1
    }

    fn may_fragment(&self) -> bool {
        false
    }
}
