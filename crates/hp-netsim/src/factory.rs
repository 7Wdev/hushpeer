//! `SimNetFactory`: starts an engine's internet node on a simulated host (HLD §15 injection,
//! `hp_node::Platform::internet`), so full `hp-node` engines (router, sessions, identity) run on
//! the simulated internet. The engine does the link-event routing itself.

use std::future::Future;
use std::net::Ipv6Addr;
use std::pin::Pin;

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

impl NetFactory for SimNetFactory {
    fn start(&self, mut cfg: NetConfig, links: ManagerHandle, events: mpsc::UnboundedSender<NetEvent>) -> Pin<Box<dyn Future<Output = Result<NetHandle, NetError>> + Send>> {
        let sock = self.world.bind(self.host, NODE_PORT);
        let dht = SimDht::new(&self.world, self.host, NODE_PORT, &self.store);
        let v6 = self.v6.as_ref().map(|(w6, ip)| {
            let s = w6.bind(*ip, NODE_PORT);
            let addr = s.addr();
            Ipv6Socket { socket: s, addrs: vec![addr] }
        });
        cfg.port = NODE_PORT;
        cfg.portmap = false;
        let r = node::start_with(dht, NODE_PORT, sock, v6, cfg, links, events, 0);
        Box::pin(async move { r })
    }
}
