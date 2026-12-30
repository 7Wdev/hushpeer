//! A simulated node: a link manager and an `hp-net` node on a virtual host, with the event
//! routing the engine does in production (`hp-node`): internet links' `Up`/`Down` and
//! net-channel frames go to the internet node; everything else goes to the test.

use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use hp_link::{LinkEvent, LinkKind, LinkManager, ManagerConfig, ManagerHandle};
use hp_net::node::{self, NetCmd, NetConfig, NetEvent, NetHandle};
use hp_wire::net::CHANNEL_NET;
use hp_wire::{Frame, FrameSize};
use tokio::sync::mpsc::{self, UnboundedReceiver};

use crate::dht::{DhtTiming, SimDht, SimDhtStore};
use crate::net::{HostId, World};
use crate::net6::World6;

/// The port every simulated node's DHT and QUIC socket uses.
pub const NODE_PORT: u16 = 5000;

pub struct SimNode {
    pub net: NetHandle,
    pub links: ManagerHandle,
    /// The node's `NetEvent`s.
    pub events: UnboundedReceiver<NetEvent>,
    /// Link events not consumed by the internet node (all `Up`/`Down` are copied here too).
    pub link_events: UnboundedReceiver<LinkEvent>,
}

impl SimNode {
    /// Starts a node on host `h` (a link manager on loopback with mDNS off, and the internet
    /// node on the simulated socket and DHT). `cfg.port` is set to `NODE_PORT`.
    pub fn start(world: &World, store: &SimDhtStore, h: HostId, cfg: NetConfig, seed: u64) -> Self {
        Self::start_v6(world, store, h, None, cfg, seed)
    }

    /// As `start`, with an IPv6 address on `world6` too (its socket on `NODE_PORT`).
    pub fn start_v6(world: &World, store: &SimDhtStore, h: HostId, v6: Option<(&World6, std::net::Ipv6Addr)>, cfg: NetConfig, _seed: u64) -> Self {
        Self::start_dht(world, SimDht::new(world, h, NODE_PORT, store), h, v6, cfg)
    }

    /// As `start`, on a DHT that takes `timing`, drawn from `seed`, whatever `HP_NETSIM_DHT` says.
    pub fn start_timed(world: &World, store: &SimDhtStore, h: HostId, cfg: NetConfig, timing: DhtTiming, seed: u64) -> Self {
        Self::start_dht(world, SimDht::new(world, h, NODE_PORT, store).with_timing(timing, seed), h, None, cfg)
    }

    fn start_dht(world: &World, dht: SimDht, h: HostId, v6: Option<(&World6, std::net::Ipv6Addr)>, mut cfg: NetConfig) -> Self {
        let mut mc = ManagerConfig::lan(Vec::new());
        mc.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
        mc.discovery = false;
        mc.rotation = Duration::from_secs(3600);
        let (links, lrx) = LinkManager::start(mc, Box::new(hp_link::rng::OsRng), 0).expect("link manager");
        let sock = world.bind(h, NODE_PORT);
        let (etx, events) = mpsc::unbounded_channel::<NetEvent>();
        cfg.port = NODE_PORT;
        let v6 = v6.map(|(w6, ip)| {
            let s = w6.bind(ip, NODE_PORT);
            let addr = s.addr();
            node::Ipv6Socket { socket: s, addrs: vec![addr] }
        });
        let net = node::start_with(dht, NODE_PORT, sock, v6, cfg, links.clone(), etx, 0).expect("internet node");
        let link_events = pump(lrx, net.clone());
        Self { net, links, events, link_events }
    }

    pub fn shutdown(&self) {
        self.net.send(NetCmd::Shutdown(None));
        self.links.shutdown();
    }
}

/// The `node_key` of the node at `at`, as host `from` sees it when it connects.
pub async fn node_key_at(world: &World, from: HostId, at: std::net::SocketAddrV4) -> Option<hp_link::NodeId> {
    let id = hp_link::NodeIdentity::generate(0, 0, &hp_link::tls::provider(), &mut hp_link::rng::OsRng).ok()?;
    let quic = hp_link::QuicNode::with_socket(id, world.bind(from, NODE_PORT), hp_link::tls::provider()).ok()?;
    let link = quic.connect(std::net::SocketAddr::V4(at)).await.ok()?;
    Some(*link.peer())
}

/// The engine's routing of link events, for the simulator.
pub fn pump(mut rx: UnboundedReceiver<LinkEvent>, net: NetHandle) -> UnboundedReceiver<LinkEvent> {
    let (tx, out) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(e) = rx.recv().await {
            let e = match e {
                LinkEvent::Stream { id, send, recv } => {
                    net.send(NetCmd::Stream { link: id, send, recv });
                    continue;
                }
                e => e,
            };
            match &e {
                LinkEvent::Up { id, peer, kind: LinkKind::Internet | LinkKind::PeerRelay, .. } => net.send(NetCmd::LinkUp { id: *id, peer: *peer }),
                LinkEvent::Down { id, .. } => net.send(NetCmd::LinkDown { id: *id }),
                LinkEvent::Frame { id, plain } => {
                    if let Ok(Frame::Control(body)) = Frame::decode(FrameSize::M, &plain[..])
                        && body.first() == Some(&CHANNEL_NET)
                    {
                        net.send(NetCmd::NetFrame { link: *id, body });
                        continue;
                    }
                }
                _ => {}
            }
            if tx.send(e).is_err() {
                break;
            }
        }
    });
    out
}
