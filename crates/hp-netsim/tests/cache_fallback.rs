//! M4 spec §15.35: a fresh node cache of at least 16 nodes is used alone at bootstrap (no DNS on
//! the start path). If those nodes are all dead (the routing table is still empty after
//! `NODE_CACHE_FALLBACK`), the node reports `CacheStale`, and the engine ages the cache and
//! restarts the internet node once with the public hosts.
//!
//! The wrapped DHT reports 16 nodes for the cache but never fills a routing table, as a cache of
//! dead nodes would; the factory records how each start was configured.

use std::future::Future;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hp_crypto::test_rng::TestRng;
use hp_link::ManagerHandle;
use hp_net::dht::{DhtApi, NodeCache};
use hp_net::node::{self, NetConfig, NetEvent, NetFactory, NetHandle};
use hp_net::NetError;
use hp_netsim::{HostId, SimDht, SimDhtStore, World, NODE_PORT};
use hp_node::api::{Command, Event};
use hp_node::power::{SimulatedPower, SystemClock};
use hp_node::{start, Config, EventReceiver, InternetConfig, Platform};
use hp_platform::{DefaultLanInterfaces, InMemoryVault, NoAuth};
use n0_mainline::MutableItem;
use tokio::sync::mpsc;

/// The 16 nodes the wrapped DHT reports (documentation addresses).
fn table() -> NodeCache {
    NodeCache((1..=16u8).map(|i| SocketAddrV4::new(Ipv4Addr::new(198, 51, 100, i), 6881)).collect())
}

/// The simulator's DHT, reporting 16 nodes for the cache, with a routing table that never fills.
#[derive(Clone)]
struct TableDht(SimDht);

impl DhtApi for TableDht {
    async fn nodes(&self) -> NodeCache {
        table()
    }
    async fn table_size(&self) -> usize {
        0
    }
    async fn bootstrapped(&self) -> bool {
        self.0.bootstrapped().await
    }
    async fn public_v4(&self) -> Option<SocketAddrV4> {
        self.0.public_v4().await
    }
    async fn local_port(&self) -> Option<u16> {
        self.0.local_port().await
    }
    async fn announce(&self, ih: [u8; 20], port: Option<u16>) -> Result<(), NetError> {
        self.0.announce(ih, port).await
    }
    async fn get_peers(&self, ih: [u8; 20]) -> Vec<SocketAddrV4> {
        self.0.get_peers(ih).await
    }
    async fn put_mutable(&self, item: MutableItem) -> Result<(), NetError> {
        self.0.put_mutable(item).await
    }
    async fn get_mutable_first<F: FnMut(&MutableItem) -> bool + Send + 'static>(&self, key: [u8; 32], accept: F) -> Option<MutableItem> {
        self.0.get_mutable_first(key, accept).await
    }
    async fn get_mutable_salted(&self, key: [u8; 32], salt: Vec<u8>) -> Option<MutableItem> {
        self.0.get_mutable_salted(key, salt).await
    }
    async fn send_datagram(&self, d: Vec<u8>, to: SocketAddrV4) {
        self.0.send_datagram(d, to).await
    }
}

/// As `SimNetFactory`, on `TableDht`, recording the node cache each start was given.
struct RecordingFactory {
    world: World,
    store: SimDhtStore,
    host: HostId,
    seen: Arc<Mutex<Vec<(usize, bool)>>>,
}

impl NetFactory for RecordingFactory {
    fn start(&self, mut cfg: NetConfig, links: ManagerHandle, events: mpsc::UnboundedSender<NetEvent>) -> Pin<Box<dyn Future<Output = Result<NetHandle, NetError>> + Send>> {
        if let Ok(mut s) = self.seen.lock() {
            s.push((cfg.cached_nodes.0.len(), cfg.cached_only));
        }
        let sock = self.world.bind(self.host, NODE_PORT);
        let dht = TableDht(SimDht::new(&self.world, self.host, NODE_PORT, &self.store));
        cfg.port = NODE_PORT;
        cfg.portmap = false;
        let r = node::start_with(dht, NODE_PORT, sock, None, cfg, links, events, 0);
        Box::pin(async move { r })
    }
}

fn engine(dir: &Path, f: Arc<RecordingFactory>) -> (hp_node::CommandSender, EventReceiver) {
    let mut cfg = Config::new(dir.to_path_buf());
    cfg.discovery = false;
    cfg.bind = std::net::IpAddr::V4(Ipv4Addr::LOCALHOST);
    cfg.label = "fallback".into();
    cfg.lan = Some(Vec::new());
    cfg.internet = Some(InternetConfig { pow_bits: Some(4), ..Default::default() });
    // the same vault key at every start, so the store opens again
    let mut r = TestRng::seeded(7);
    let plat = Platform {
        vault: Box::new(InMemoryVault::new(&mut r)),
        auth: Box::new(NoAuth),
        power: Arc::new(SimulatedPower::full()),
        lan_interfaces: Box::new(DefaultLanInterfaces),
        clock: Arc::new(SystemClock),
        rng: Box::new(hp_link::rng::OsRng),
        net: Arc::new(hp_node::preview::OsNet),
        internet: f,
    };
    start(cfg, plat).expect("engine")
}

fn wait<T>(rx: &mut EventReceiver, secs: u64, what: &str, mut f: impl FnMut(&Event) -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if let Some(e) = rx.recv_timeout(Duration::from_millis(100))
            && let Some(t) = f(&e)
        {
            return t;
        }
    }
    panic!("timeout waiting for {what}");
}

fn stage(e: &Event, p: &str) -> bool {
    matches!(e, Event::NetStage { stage } if stage.starts_with(p))
}

#[test]
fn a_stale_node_cache_falls_back_to_the_public_hosts_once() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let host = world.add_host(Ipv4Addr::new(203, 0, 113, 31), None);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let f = Arc::new(RecordingFactory { world: world.clone(), store: store.clone(), host, seen: seen.clone() });
    let dir = std::env::temp_dir().join(format!("hp-netsim-fallback-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let _g = rt.enter();

    // first start: no cache yet; the 16 nodes are saved
    let (tx, mut rx) = engine(&dir, f.clone());
    wait(&mut rx, 30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
    tx.send(Command::CreateAccount { display_name: "F".into() });
    wait(&mut rx, 60, "the node cache saved", |e| stage(e, "NodesCached(NodeCache(16))").then_some(()));
    tx.send(Command::Shutdown);
    wait(&mut rx, 30, "stopped", |e| matches!(e, Event::Stopped).then_some(()));
    drop((tx, rx));

    // the next start uses the fresh cache alone; the table stays empty, so after the fallback
    // time the cache is stale and the node restarts once with the public hosts
    let (tx, mut rx) = engine(&dir, f.clone());
    wait(&mut rx, 60, "the cache reported stale", |e| stage(e, "CacheStale").then_some(()));
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end && seen.lock().map(|s| s.len()).unwrap_or(0) < 3 {
        std::thread::sleep(Duration::from_millis(100));
    }
    // and no second restart
    std::thread::sleep(Duration::from_secs(1));
    let starts = seen.lock().map(|s| s.clone()).unwrap_or_default();
    assert_eq!(starts, vec![(0, false), (16, true), (16, false)], "first start, the start from the cache alone, the one restart with the hosts");
    tx.send(Command::Shutdown);
    wait(&mut rx, 30, "stopped", |e| matches!(e, Event::Stopped).then_some(()));
    let _ = std::fs::remove_dir_all(&dir);
}
