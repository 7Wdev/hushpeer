//! An in-memory DHT for the simulator. Every operation first sends a small packet from the
//! node's socket to the DHT's public address, so the NAT mapping it opens and the source
//! address it records are what a real DHT node would see (BEP-5 stores the observed address;
//! the reflexive address is the observed address). Values: BEP-5 peers per infohash, BEP-44
//! mutable items per key (the highest `seq` wins; signatures were checked by the real crate's
//! constructor on the putting side, so they are not checked again here).

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::{Arc, Mutex};

use hp_net::dht::DhtApi;
use hp_net::NetError;
use n0_mainline::MutableItem;

use crate::net::{HostId, World};

/// The DHT's public address on the virtual internet.
pub const DHT_ADDR: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(198, 51, 100, 1), 6881);

/// The shared store of one simulated DHT.
#[derive(Clone, Default)]
pub struct SimDhtStore {
    inner: Arc<Mutex<Store>>,
}

#[derive(Default)]
struct Store {
    peers: HashMap<[u8; 20], Vec<SocketAddrV4>>,
    mutable: HashMap<[u8; 32], MutableItem>,
}

impl SimDhtStore {
    pub fn new(world: &World) -> Self {
        world.add_sink(DHT_ADDR);
        Self::default()
    }
}

/// One node's view of the DHT: its host and socket port, and the shared store.
#[derive(Clone)]
pub struct SimDht {
    world: World,
    host: HostId,
    port: u16,
    store: SimDhtStore,
}

impl SimDht {
    pub fn new(world: &World, host: HostId, port: u16, store: &SimDhtStore) -> Self {
        Self { world: world.clone(), host, port, store: store.clone() }
    }

    /// The address the DHT observes for this node now (opens or refreshes the NAT mapping).
    fn observed(&self) -> Option<SocketAddrV4> {
        self.world.send(self.host, self.port, DHT_ADDR, vec![b'd'])
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Store> {
        self.store.inner.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl DhtApi for SimDht {
    async fn bootstrapped(&self) -> bool {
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
        let mut s = self.lock();
        let v = s.peers.entry(ih).or_default();
        if !v.contains(&a) {
            v.push(a);
        }
        Ok(())
    }

    async fn get_peers(&self, ih: [u8; 20]) -> Vec<SocketAddrV4> {
        if self.observed().is_none() {
            return Vec::new();
        }
        self.lock().peers.get(&ih).cloned().unwrap_or_default()
    }

    async fn put_mutable(&self, item: MutableItem) -> Result<(), NetError> {
        if self.observed().is_none() {
            return Err(NetError::Dht("unreachable".into()));
        }
        let mut s = self.lock();
        let key = *item.key();
        let newer = s.mutable.get(&key).is_none_or(|old| item.seq() >= old.seq());
        if newer {
            s.mutable.insert(key, item);
        }
        Ok(())
    }

    async fn get_mutable_first<F: FnMut(&MutableItem) -> bool + Send + 'static>(&self, key: [u8; 32], mut accept: F) -> Option<MutableItem> {
        self.observed()?;
        let item = self.lock().mutable.get(&key).cloned()?;
        accept(&item).then_some(item)
    }

    async fn send_datagram(&self, d: Vec<u8>, to: SocketAddrV4) {
        self.world.send(self.host, self.port, to, d);
    }
}
