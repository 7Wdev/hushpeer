//! M4 spec §3.1, the DHT node cache, end to end through a full `hp-node` engine: the routing
//! table's nodes are saved in `net_nodes` once the node has bootstrapped, and the next start
//! hands them to the internet node, which tries them at bootstrap (`Ready { cached }`).
//!
//! The simulator's DHT has no routing table (it answers at once), so this test wraps it in a DHT
//! that reports two nodes, and a factory that records the cache each start was given. Whether a
//! warm cache makes the real bootstrap faster is measured on the live DHT (`docs/reports/M4.md`).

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

/// The two nodes the wrapped DHT reports (documentation addresses).
fn table() -> NodeCache {
    NodeCache(vec![SocketAddrV4::new(Ipv4Addr::new(198, 51, 100, 21), 6881), SocketAddrV4::new(Ipv4Addr::new(203, 0, 113, 22), 51413)])
}

/// The simulator's DHT, with a routing table of two nodes.
#[derive(Clone)]
struct TableDht(SimDht);

impl DhtApi for TableDht {
    async fn nodes(&self) -> NodeCache {
        table()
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
    seen: Arc<Mutex<Vec<NodeCache>>>,
}

impl NetFactory for RecordingFactory {
    fn start(&self, mut cfg: NetConfig, links: ManagerHandle, events: mpsc::UnboundedSender<NetEvent>) -> Pin<Box<dyn Future<Output = Result<NetHandle, NetError>> + Send>> {
        if let Ok(mut s) = self.seen.lock() {
            s.push(cfg.cached_nodes.clone());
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
    cfg.label = "cache".into();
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

/// The `cached` count of the node's `Ready` stage. Its `bootstrap_ms` must be a duration since the
/// start, not a Unix time (the simulator's start passed `t0` = 0, and it showed about 1.8e12).
fn ready_cached(e: &Event) -> Option<usize> {
    let Event::NetStage { stage } = e else { return None };
    let rest = stage.strip_prefix("Ready {")?;
    let ms: u64 = rest.split("bootstrap_ms: ").nth(1)?.split(',').next()?.trim().parse().ok()?;
    assert!(ms < 60_000, "bootstrap_ms is a duration, got {ms}");
    rest.split("cached: ").nth(1)?.trim_end_matches('}').trim().parse().ok()
}

#[test]
fn a_warm_start_bootstraps_from_the_node_cache_the_last_session_saved() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let host = world.add_host(Ipv4Addr::new(203, 0, 113, 30), None);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let f = Arc::new(RecordingFactory { world: world.clone(), store: store.clone(), host, seen: seen.clone() });
    let dir = std::env::temp_dir().join(format!("hp-netsim-nodecache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let _g = rt.enter();

    // first start: no cache; once bootstrapped, the routing table's nodes are saved
    let (tx, mut rx) = engine(&dir, f.clone());
    wait(&mut rx, 30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
    tx.send(Command::CreateAccount { display_name: "C".into() });
    // `Ready` and the first save may come in either order. The save follows the full bootstrap,
    // which on the live DHT ends about 2 s after `Ready`, but in the simulator ends at once; then
    // `hp-net`'s loop may take the save first. Waiting for one and then the other dropped the
    // save when it came first (the test failed about 1 run in 10).
    let (mut cached, mut saved) = (None, false);
    wait(&mut rx, 60, "ready and the node cache saved", |e| {
        if let Some(c) = ready_cached(e) {
            cached = Some(c);
        }
        saved |= matches!(e, Event::NetStage { stage } if stage == "NodesCached(NodeCache(2))");
        (cached.is_some() && saved).then_some(())
    });
    assert_eq!(cached, Some(0), "a first start has no cache");
    tx.send(Command::Shutdown);
    wait(&mut rx, 30, "stopped", |e| matches!(e, Event::Stopped).then_some(()));
    drop((tx, rx));

    // the next start is given the saved nodes and tries them at bootstrap
    let (tx, mut rx) = engine(&dir, f.clone());
    let cached = wait(&mut rx, 60, "ready again", ready_cached);
    assert_eq!(cached, 2, "the warm start bootstraps with the cached nodes");
    let starts = seen.lock().map(|s| s.clone()).unwrap_or_default();
    assert_eq!(starts.len(), 2);
    assert!(starts[0].0.is_empty());
    let mut got = starts[1].0.clone();
    got.sort();
    let mut want = table().0;
    want.sort();
    assert_eq!(got, want, "the nodes saved are the nodes given");
    tx.send(Command::Shutdown);
    wait(&mut rx, 30, "stopped", |e| matches!(e, Event::Stopped).then_some(()));
    let _ = std::fs::remove_dir_all(&dir);
}
