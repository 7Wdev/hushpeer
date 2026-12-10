//! `SimNetFactory`: starts an engine's internet node on a simulated host (HLD §15 injection,
//! `hp_node::Platform::internet`), so full `hp-node` engines (router, sessions, identity) run on
//! the simulated internet. The engine does the link-event routing itself.

use std::future::Future;
use std::net::Ipv6Addr;
use std::pin::Pin;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hp_link::ManagerHandle;
use hp_net::node::{self, Ipv6Socket, NetConfig, NetEvent, NetFactory, NetHandle};
use hp_net::NetError;
use tokio::sync::mpsc;

use crate::dht::{SimDht, SimDhtStore};
use crate::harness::NODE_PORT;
use crate::net::{HostId, World};
use crate::net6::World6;

pub struct SimNetFactory {
    pub world: World,
    pub store: SimDhtStore,
    pub host: HostId,
    pub v6: Option<(World6, Ipv6Addr)>,
}

/// The bootstrap hosts production resolves at start: `n0-mainline` 0.8.0's
/// `DEFAULT_BOOTSTRAP_NODES`.
const DNS_HOSTS: u32 = 4;

/// Production's start (`hp_net::node::start`) builds the DHT first. `n0-mainline` 0.8.0's
/// `Actor::new` resolves the bootstrap hosts there with blocking DNS, one after another, so the
/// node does not run (tier 1 included) until that ends. Friend test Phase 3 run 3 (2026-12-10)
/// re-linked in 1.93 s, against 0.80–0.87 s in runs 1–2, for that reason.
///
/// Since §15.35, a start from a fresh node cache alone (`NetConfig::cached_only`) resolves no
/// hostname, so it waits nothing. Only a start with the public hosts pays: a first start, a stale
/// or small cache, or the fallback after `CacheStale`.
///
/// `HP_SIM_DNS_MS` is that time in ms, as measured from a PC on broadband (default 0: none).
/// A host with an access link adds its radio promotion and one round trip per host
/// (`World::dht_access`, as for the DHT's own timing, §15.29).
///
/// Measured on a PC (2026-12-10, stand-in), for the four hosts:
/// - 0.46–0.84 s through the resolver, without the local cache;
/// - 0.6 s through `getaddrinfo` with a warm cache. The two hosts with only an A record cost
///   about 270 ms each while their negative AAAA answer is not cached.
fn dns_delay(world: &World, host: HostId, cached_only: bool) -> Duration {
    let ms: u64 = std::env::var("HP_SIM_DNS_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0);
    if ms == 0 || cached_only {
        return Duration::ZERO;
    }
    let base = Duration::from_millis(ms);
    let (promo, rtt) = world.dht_access(host, base);
    base + promo + rtt * DNS_HOSTS
}

impl NetFactory for SimNetFactory {
    fn start(&self, mut cfg: NetConfig, links: ManagerHandle, events: mpsc::UnboundedSender<NetEvent>) -> Pin<Box<dyn Future<Output = Result<NetHandle, NetError>> + Send>> {
        // as in production, the socket is bound and the DHT's clock starts before the DNS wait:
        // the DHT timing (`DhtTiming::REAL`) was measured from before `Dht::client()`, DNS included
        let t0 = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        let sock = self.world.bind(self.host, NODE_PORT);
        let dht = SimDht::new(&self.world, self.host, NODE_PORT, &self.store);
        let v6 = self.v6.as_ref().map(|(w6, ip)| {
            let s = w6.bind(*ip, NODE_PORT);
            let addr = s.addr();
            Ipv6Socket { socket: s, addrs: vec![addr] }
        });
        cfg.port = NODE_PORT;
        cfg.portmap = false;
        let dns = dns_delay(&self.world, self.host, cfg.cached_only);
        let dht = dht.after_dns(dns);
        if dns.is_zero() {
            let r = node::start_with(dht, NODE_PORT, sock, v6, cfg, links, events, 0);
            return Box::pin(async move { r });
        }
        Box::pin(async move {
            tokio::time::sleep(dns).await;
            node::start_with(dht, NODE_PORT, sock, v6, cfg, links, events, t0)
        })
    }
}
