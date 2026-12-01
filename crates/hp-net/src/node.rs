//! The internet node (M4 spec §2–§4, C2 tiers 1–2): one async actor owning the DHT, the shared
//! socket (`HookSocket`) and the internet QUIC endpoint.
//!
//! - Publishes this device's presence (§3.2) every `PRESENCE_REPUBLISH`, at each epoch start and
//!   when its addresses change: the reflexive IPv4, the mapped port (N9: "mapped, unverified")
//!   and the internet `node_key`.
//! - For each contact device the node gives it, looks up presence (epochs e and e−1) while no
//!   internet link to that device is up, and races its candidates (`race`). A dial must reach
//!   the `node_key` named in presence; the link is then attached to the link manager as
//!   `Internet`. Inbound connections are attached too.
//! - The node reports links to the actor (`LinkUp`, `LinkDown`) so a race restarts when its link
//!   drops.
//!
//! Not in this step: tiers 3–5, anchors, the knock, IPv6 sockets, the 24 h identity rotation,
//! last-known endpoints (P3), NAT classification in presence (sent as `Unknown`).

use std::collections::{BTreeMap, HashMap};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hp_crypto::{Ed25519PublicKey, HybridSigningKey, SecretBytes};
use hp_link::identity::instance_name;
use hp_link::{CloseReason, LinkId, LinkKind, ManagerHandle, NodeId, NodeIdentity, QuicNode};
use hp_wire::consts::{LEG_REPROBE, LINK_DIAL_BACKOFF, PRESENCE_EPOCH, PRESENCE_LOOKUP_RETRY, PRESENCE_REPUBLISH};
use hp_wire::presence::{NatClass, PresencePlain};
use n0_mainline::Dht;
use tokio::sync::mpsc;

use crate::race::{self, Candidates, Race};
use crate::{portmap, presence, HookSocket};

/// A contact device the node keeps reachable.
pub struct ContactDevice {
    pub account: [u8; 32],
    pub device_id: [u8; 16],
    /// The Ed25519 part of the device's DSK (presence is blinded from it).
    pub a: Ed25519PublicKey,
    pub addr_key: SecretBytes<32>,
}

/// This device's presence material.
pub struct Own {
    pub dsk_seed: SecretBytes<64>,
    pub addr_key: SecretBytes<32>,
    pub device_id: [u8; 16],
}

pub struct NetConfig {
    /// Try a UPnP port mapping (N9).
    pub portmap: bool,
    /// DHT bootstrap nodes; `None` = the public ones (tests use a local DHT).
    pub bootstrap: Option<Vec<String>>,
    /// Bind the DHT socket to this port (0 = random).
    pub port: u16,
    /// Tests only: publish this address as the reflexive IPv4 and its port as the mapped port,
    /// instead of learning them (a localhost DHT has no reflexive address; no UPnP).
    pub advertise: Option<SocketAddrV4>,
}

pub enum NetCmd {
    SetContacts(Vec<ContactDevice>),
    SetOwn(Own),
    LinkUp { id: LinkId, peer: NodeId },
    LinkDown { id: LinkId },
    /// Stops the node: the port mapping is removed and the endpoint closed, then `done` (if any)
    /// is signalled.
    Shutdown(Option<std::sync::mpsc::Sender<Option<bool>>>),
}

/// What the node reports (counts and stages only; never keys or addresses).
#[derive(Debug)]
pub enum NetEvent {
    Ready { bootstrap_ms: u64 },
    Mapped { ok: bool, reason: &'static str },
    Published { ok: bool, ms: u64 },
    Dialed { tier: race::Tier, ok: bool, ms: u64 },
    Accepted,
    Unmapped { ok: bool },
    /// A presence lookup for a contact device finished.
    Looked { found: bool, ms: u64 },
    /// The DHT learned this device's reflexive address (after `ms` since start).
    Reflexive { ms: u64 },
    /// A step of the actor timed out (it carries on).
    TimedOut { what: &'static str },
    /// The reflexive address changed (a network change).
    NetworkChanged,
    /// Every 10 s: the actor runs; counts of contact devices and links; own data and the
    /// reflexive address known.
    Alive { peers: usize, linked: usize, own: bool, reflexive: bool },
}

#[derive(Clone)]
pub struct NetHandle {
    tx: mpsc::UnboundedSender<NetCmd>,
}

impl NetHandle {
    pub fn send(&self, c: NetCmd) {
        let _ = self.tx.send(c);
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

struct Peer {
    dev: ContactDevice,
    race: Race,
    node_key: Option<NodeId>,
    next_lookup_ms: u64,
    /// Lookups in a row that found nothing fresh (PRESENCE_LOOKUP_RETRY).
    misses: usize,
}

enum Internal {
    Looked { key: ([u8; 32], [u8; 16]), found: Option<PresencePlain> },
    DialDone { key: ([u8; 32], [u8; 16]), addr: SocketAddr, ok: bool },
    /// A dial held back by the dial rule is due (it is skipped if a link came up meanwhile).
    Due { key: ([u8; 32], [u8; 16]), addr: SocketAddr, tier: race::Tier },
    Published,
}

/// Starts the internet node on the current tokio runtime. Links it makes or accepts go to `links`.
pub async fn start(cfg: NetConfig, links: ManagerHandle, events: mpsc::UnboundedSender<NetEvent>) -> Result<NetHandle, crate::NetError> {
    let t0 = now_ms();
    let mut b = Dht::builder();
    if let Some(bs) = &cfg.bootstrap {
        if bs.is_empty() {
            b.no_bootstrap();
        } else {
            b.bootstrap(bs);
        }
    }
    b.port(cfg.port);
    let dht = b.build().map_err(|e| crate::NetError::Io(e.to_string()))?;
    let port = dht.info().await.map_err(|e| crate::NetError::Dht(format!("{e:?}")))?.local_addr().port();
    let local = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port));
    let sock = HookSocket::install(&dht, local, |_, _| false).await.map_err(|e| crate::NetError::Io(e.to_string()))?;
    let mut rng = hp_link::rng::OsRng;
    let id = NodeIdentity::generate(0, now_ms(), &hp_link::tls::provider(), &mut rng).map_err(|_| crate::NetError::Io("identity".into()))?;
    let node_key = *id.node_id();
    let quic = Arc::new(QuicNode::with_socket(id, sock, hp_link::tls::provider()).map_err(|e| crate::NetError::Io(format!("{e:?}")))?);
    let (tx, rx) = mpsc::unbounded_channel();
    let (itx, irx) = mpsc::unbounded_channel();
    // inbound connections: attached as they come (any peer, as on the LAN)
    {
        let quic = quic.clone();
        let links = links.clone();
        let events = events.clone();
        tokio::spawn(async move {
            while let Some(r) = quic.accept().await {
                if let Ok(l) = r {
                    let _ = events.send(NetEvent::Accepted);
                    links.attach(l, LinkKind::Internet, node_key);
                }
            }
        });
    }
    let actor = Actor { cfg, dht, quic, node_key, links, events, port, peers: BTreeMap::new(), by_link: HashMap::new(), own: None, mapping: None, mapped: None, reflexive: None, published_ms: 0, published_epoch: u64::MAX, published_mapped: None, itx, t0 };
    tokio::spawn(actor.run(rx, irx));
    Ok(NetHandle { tx })
}

struct Actor {
    cfg: NetConfig,
    dht: Dht,
    quic: Arc<QuicNode>,
    node_key: NodeId,
    links: ManagerHandle,
    events: mpsc::UnboundedSender<NetEvent>,
    port: u16,
    peers: BTreeMap<([u8; 32], [u8; 16]), Peer>,
    by_link: HashMap<LinkId, ([u8; 32], [u8; 16])>,
    own: Option<Own>,
    mapping: Option<portmap::Mapping>,
    mapped: Option<u16>,
    reflexive: Option<SocketAddrV4>,
    published_ms: u64,
    published_epoch: u64,
    published_mapped: Option<u16>,
    itx: mpsc::UnboundedSender<Internal>,
    t0: u64,
}

impl Actor {
    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<NetCmd>, mut irx: mpsc::UnboundedReceiver<Internal>) {
        let _ = self.dht.bootstrapped().await;
        let _ = self.events.send(NetEvent::Ready { bootstrap_ms: now_ms().saturating_sub(self.t0) });
        if let Some(a) = self.cfg.advertise {
            self.reflexive = Some(a);
            self.mapped = Some(a.port());
        } else {
            self.learn_reflexive().await;
        }
        let mut tick = tokio::time::interval(Duration::from_millis(500));
        let mut alive = tokio::time::interval(Duration::from_secs(10));
        let mut renew = tokio::time::interval(Duration::from_secs(u64::from(portmap::LEASE_S) / 2));
        renew.tick().await;
        let mut done = None;
        loop {
            tokio::select! {
                c = rx.recv() => match c {
                    None => break,
                    Some(NetCmd::Shutdown(d)) => {
                        done = d;
                        break;
                    }
                    Some(NetCmd::SetOwn(o)) => {
                        self.own = Some(o);
                        self.published_ms = 0;
                    }
                    Some(NetCmd::SetContacts(v)) => self.set_contacts(v),
                    Some(NetCmd::LinkUp { id, peer }) => {
                        if let Some(k) = self.peers.iter().find(|(_, p)| p.node_key == Some(peer)).map(|(k, _)| *k) {
                            self.by_link.insert(id, k);
                            // a link to that device (dialed, or inbound): its race is done
                            if let Some(p) = self.peers.get_mut(&k) {
                                p.race.mark_linked();
                            }
                        }
                    }
                    Some(NetCmd::LinkDown { id }) => {
                        if let Some(k) = self.by_link.remove(&id)
                            && let Some(p) = self.peers.get_mut(&k)
                        {
                            let out = p.race.step(race::Input::LinkDown, now_ms());
                            p.next_lookup_ms = 0;
                            p.misses = 0;
                            self.dial_all(k, out);
                        }
                    }
                },
                Some(m) = irx.recv() => match m {
                    Internal::Looked { key, found } => {
                        let Some(p) = self.peers.get_mut(&key) else { continue };
                        let now = now_ms();
                        let fresh = found.as_ref().is_some_and(|pl| pl.timestamp.saturating_mul(1000) + PRESENCE_REPUBLISH.as_millis() as u64 >= now);
                        if fresh {
                            p.misses = 0;
                        } else if let Some(d) = PRESENCE_LOOKUP_RETRY.get(p.misses) {
                            // nothing (fresh) yet: the contact may be publishing right now
                            p.next_lookup_ms = now + d.as_millis() as u64;
                            p.misses += 1;
                        }
                        if let Some(pl) = found {
                            p.node_key = Some(pl.node_key);
                            let mut c = Candidates::default();
                            if let (Some((ip, _)), Some(mp)) = (pl.ipv4, pl.mapped_port) {
                                c.mapped.push(SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::from(ip), mp)));
                            }
                            for e in &pl.ipv6 {
                                c.ipv6.push(SocketAddr::new(std::net::IpAddr::V6(e.addr.into()), e.port));
                            }
                            let out = p.race.step(race::Input::Candidates(c), now_ms());
                            self.dial_all(key, out);
                        }
                    }
                    Internal::DialDone { key, addr, ok } => {
                        if let Some(p) = self.peers.get_mut(&key) {
                            let out = p.race.step(race::Input::DialDone { addr, ok }, now_ms());
                            self.dial_all(key, out);
                        }
                    }
                    Internal::Due { key, addr, tier } => {
                        if self.peers.get(&key).is_some_and(|p| !p.race.linked()) {
                            self.dial_now(key, addr, tier);
                        }
                    }
                    Internal::Published => {}
                },
                _ = alive.tick() => {
                    // a network change shows as a new reflexive address: re-map and republish
                    if self.reflexive.is_some() && self.cfg.advertise.is_none() {
                        self.refresh_reflexive().await;
                    }
                    let _ = self.events.send(NetEvent::Alive { peers: self.peers.len(), linked: self.peers.values().filter(|p| p.race.linked()).count(), own: self.own.is_some(), reflexive: self.reflexive.is_some() });
                }
                _ = tick.tick() => {
                    // the DHT learns the reflexive address from its peers' answers, sometimes
                    // only after start-up (seen on the phone): keep asking until it is known
                    if self.reflexive.is_none() && self.cfg.advertise.is_none() {
                        self.learn_reflexive().await;
                    }
                    self.tick();
                }
                _ = renew.tick() => {
                    if let Some(m) = &self.mapping && !tokio::time::timeout(Duration::from_secs(15), m.renew()).await.unwrap_or(false) {
                        let _ = self.events.send(NetEvent::Mapped { ok: false, reason: "renewal refused" });
                    }
                }
            }
        }
        // the removal's outcome goes back with the acknowledgement: the node's event stream is no
        // longer read at shutdown. None = there was no mapping.
        let mut unmapped = None;
        if let Some(m) = self.mapping.take() {
            let ok = tokio::time::timeout(Duration::from_secs(4), m.remove()).await.unwrap_or(false);
            unmapped = Some(ok);
            let _ = self.events.send(NetEvent::Unmapped { ok });
        }
        self.quic.close(CloseReason::Shutdown);
        if let Some(d) = done {
            let _ = d.send(unmapped);
        }
    }

    /// Re-reads the reflexive address; if it changed (a network change), the old mapping is
    /// removed, a new one tried, and presence republished at the next tick.
    async fn refresh_reflexive(&mut self) {
        let now = match tokio::time::timeout(Duration::from_secs(2), self.dht.info()).await {
            Ok(Ok(i)) => i.public_address(),
            _ => return,
        };
        if now.is_none() || now == self.reflexive {
            return;
        }
        let _ = self.events.send(NetEvent::NetworkChanged);
        if let Some(m) = self.mapping.take() {
            let ok = tokio::time::timeout(Duration::from_secs(4), m.remove()).await.unwrap_or(false);
            let _ = self.events.send(NetEvent::Unmapped { ok });
        }
        self.mapped = None;
        self.reflexive = None;
        self.published_ms = 0;
        self.learn_reflexive().await;
        for p in self.peers.values_mut() {
            p.misses = 0;
        }
    }

    /// Reads the reflexive address from the DHT; once known, tries the port mapping (N9).
    async fn learn_reflexive(&mut self) {
        let info = match tokio::time::timeout(Duration::from_secs(2), self.dht.info()).await {
            Ok(i) => i.ok(),
            Err(_) => {
                let _ = self.events.send(NetEvent::TimedOut { what: "dht info" });
                None
            }
        };
        let Some(r) = info.and_then(|i| i.public_address()) else { return };
        self.reflexive = Some(r);
        let _ = self.events.send(NetEvent::Reflexive { ms: now_ms().saturating_sub(self.t0) });
        if !self.cfg.portmap {
            return;
        }
        // igd-next's HTTP calls to the gateway have no timeout of their own
        let mapped = match tokio::time::timeout(Duration::from_secs(15), portmap::map(self.port, *r.ip())).await {
            Ok(x) => x,
            Err(_) => {
                let _ = self.events.send(NetEvent::TimedOut { what: "port mapping" });
                return;
            }
        };
        match mapped {
            Ok(m) => {
                let _ = self.events.send(NetEvent::Mapped { ok: true, reason: "mapped" });
                self.mapped = Some(m.external.port());
                self.mapping = Some(m);
            }
            Err(e) => {
                let _ = self.events.send(NetEvent::Mapped { ok: false, reason: match e {
                    portmap::MapError::NoGateway => "no gateway",
                    portmap::MapError::NotPublic => "external address not public or not reflexive",
                    portmap::MapError::Refused => "refused",
                } });
            }
        }
    }

    fn set_contacts(&mut self, v: Vec<ContactDevice>) {
        let keys: Vec<([u8; 32], [u8; 16])> = v.iter().map(|d| (d.account, d.device_id)).collect();
        self.peers.retain(|k, _| keys.contains(k));
        for d in v {
            let k = (d.account, d.device_id);
            self.peers.entry(k).or_insert(Peer { dev: d, race: Race::new(), node_key: None, next_lookup_ms: 0, misses: 0 });
        }
    }

    fn tick(&mut self) {
        let now = now_ms();
        // presence: republish period, epoch start, or a new mapped port
        let epoch = presence::epoch_of(now / 1000);
        let mapped = self.mapped;
        if let (Some(own), Some(refl)) = (&self.own, self.reflexive)
            && (self.published_ms == 0 || now >= self.published_ms + PRESENCE_REPUBLISH.as_millis() as u64 || epoch != self.published_epoch || mapped != self.published_mapped)
        {
            self.published_ms = now;
            self.published_epoch = epoch;
            self.published_mapped = mapped;
            let plain = PresencePlain { timestamp: now / 1000, nat_class: NatClass::Unknown, ipv4: Some((refl.ip().octets(), refl.port())), mapped_port: mapped, ipv6: Vec::new(), node_key: self.node_key, anchors: Vec::new(), onion: None };
            // sealed and signed here; only the DHT put runs in the task
            let dsk = HybridSigningKey::from_seed(SecretBytes::from_array(*own.dsk_seed.expose_secret()));
            let mut rng = hp_link::rng::OsRng;
            let Ok(value) = presence::seal(&plain, &own.addr_key, epoch, &mut rng) else { return };
            let item = presence::signed_item(&dsk, &own.addr_key, &own.device_id, epoch, plain.timestamp as i64, &value);
            let dht = self.dht.clone();
            let ev = self.events.clone();
            let itx = self.itx.clone();
            tokio::spawn(async move {
                let t = now_ms();
                let r = dht.put_mutable(item, None).await;
                let _ = ev.send(NetEvent::Published { ok: r.is_ok(), ms: now_ms().saturating_sub(t) });
                let _ = itx.send(Internal::Published);
            });
        }
        // lookups for unlinked contacts, and the races' timers
        let keys: Vec<([u8; 32], [u8; 16])> = self.peers.keys().copied().collect();
        for k in keys {
            let Some(p) = self.peers.get_mut(&k) else { continue };
            let out = p.race.step(race::Input::Tick, now);
            if !p.race.linked() && now >= p.next_lookup_ms {
                p.next_lookup_ms = now + LEG_REPROBE.as_millis() as u64;
                let dht = self.dht.clone();
                let a = p.dev.a;
                let addr_key = SecretBytes::from_array(*p.dev.addr_key.expose_secret());
                let dev = p.dev.device_id;
                let itx = self.itx.clone();
                let ev = self.events.clone();
                tokio::spawn(async move {
                    let t = now_ms();
                    let e = presence::epoch_of(now_ms() / 1000);
                    let (x, y) = tokio::join!(presence::lookup(&dht, &a, &addr_key, &dev, e), presence::lookup(&dht, &a, &addr_key, &dev, e.saturating_sub(1)));
                    // the newer record wins
                    let found = match (x, y) {
                        (Some(a), Some(b)) => Some(if a.timestamp >= b.timestamp { a } else { b }),
                        (a, b) => a.or(b),
                    };
                    let _ = ev.send(NetEvent::Looked { found: found.is_some(), ms: now_ms().saturating_sub(t) });
                    let _ = itx.send(Internal::Looked { key: k, found });
                });
            }
            self.dial_all(k, out);
        }
        let _ = PRESENCE_EPOCH;
    }

    fn dial_all(&mut self, key: ([u8; 32], [u8; 16]), out: Vec<race::Output>) {
        let Some(expect) = self.peers.get(&key).and_then(|p| p.node_key) else { return };
        // the M3 dial rule (spec §2.7), by instance name as on the LAN: the lower instance dials
        // at once, the higher one after LINK_DIAL_BACKOFF unless a link came up meanwhile. A
        // duplicate then always has the higher client, and the manager closes it.
        let first = instance_name(&self.node_key) < instance_name(&expect);
        for race::Output::Dial { addr, tier } in out {
            if first {
                self.dial_now(key, addr, tier);
            } else {
                let itx = self.itx.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(LINK_DIAL_BACKOFF).await;
                    let _ = itx.send(Internal::Due { key, addr, tier });
                });
            }
        }
    }

    fn dial_now(&mut self, key: ([u8; 32], [u8; 16]), addr: SocketAddr, tier: race::Tier) {
        let Some(expect) = self.peers.get(&key).and_then(|p| p.node_key) else { return };
        let own = self.node_key;
        let quic = self.quic.clone();
        let links = self.links.clone();
        let itx = self.itx.clone();
        let ev = self.events.clone();
        tokio::spawn(async move {
            let t = now_ms();
            let ok = match tokio::time::timeout(Duration::from_secs(10), quic.connect(addr)).await {
                Ok(Ok(l)) if *l.peer() == expect => {
                    links.attach(l, LinkKind::Internet, own);
                    true
                }
                Ok(Ok(l)) => {
                    l.close(CloseReason::NameMismatch);
                    false
                }
                _ => false,
            };
            let _ = ev.send(NetEvent::Dialed { tier, ok, ms: now_ms().saturating_sub(t) });
            let _ = itx.send(Internal::DialDone { key, addr, ok });
        });
    }

}
