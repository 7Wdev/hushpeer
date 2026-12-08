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
        let mut s = self.lock();
        let v = s.peers.get(&ih).cloned().unwrap_or_default();
        let host = self.host;
        if let Some((t, rec)) = s.tap.as_mut()
            && *t == host
        {
            rec.extend(v.iter().map(|a| (ih, *a)));
        }
        v
    }

    async fn put_mutable(&self, item: MutableItem) -> Result<(), NetError> {
        if self.observed().is_none() {
            return Err(NetError::Dht("unreachable".into()));
        }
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

    async fn get_mutable_first<F: FnMut(&MutableItem) -> bool + Send + 'static>(&self, key: [u8; 32], mut accept: F) -> Option<MutableItem> {
        self.observed()?;
        let item = self.lock().mutable.get(&(key, Vec::new())).map(|(i, _)| i.clone())?;
        accept(&item).then_some(item)
    }

    async fn get_mutable_salted(&self, key: [u8; 32], salt: Vec<u8>) -> Option<MutableItem> {
        self.observed()?;
        self.lock().mutable.get(&(key, salt)).map(|(i, _)| i.clone())
    }

    async fn send_datagram(&self, d: Vec<u8>, to: SocketAddrV4) {
        self.world.send(self.host, self.port, to, d);
    }
}
