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

/// One-way delay of every delivered packet.
pub const LATENCY: Duration = Duration::from_millis(20);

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
    pub fn new() -> Self {
        Self::default()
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
                let tx = {
                    let mut w = self.lock();
                    let host = w.hosts.iter().position(|x| x.realm == realm && x.ip == *dst.ip());
                    if let (Some(hh), Some((t, v))) = (host, w.tap.as_mut())
                        && t.0 == hh
                    {
                        v.push(seen);
                    }
                    w.sockets.get(&(realm, dst)).cloned()
                };
                if let Some(tx) = tx {
                    tokio::spawn(async move {
                        tokio::time::sleep(LATENCY).await;
                        let _ = tx.send((data, SocketAddr::V4(seen)));
                    });
                }
                Some(seen)
            }
        }
    }
}

impl Inner {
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
