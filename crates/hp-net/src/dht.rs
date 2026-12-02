//! The DHT seen by the internet node (M4 spec §2.1): production uses `n0-mainline`; the
//! simulator (`hp-netsim`, N1) uses an in-memory DHT over its virtual network.

use std::future::Future;
use std::net::SocketAddrV4;

use n0_mainline::{Dht, Id, MutableItem};

use crate::NetError;

pub trait DhtApi: Clone + Send + Sync + 'static {
    /// Waits until the routing table is usable; false if bootstrapping failed.
    fn bootstrapped(&self) -> impl Future<Output = bool> + Send;
    /// The reflexive IPv4 address of the DHT socket, once peers have reported it.
    fn public_v4(&self) -> impl Future<Output = Option<SocketAddrV4>> + Send;
    /// The local port of the DHT socket.
    fn local_port(&self) -> impl Future<Output = Option<u16>> + Send;
    /// BEP-5 announce on `ih`: `port` explicit, or `None` for the implied port (the storing
    /// nodes record the announcer's observed address).
    fn announce(&self, ih: [u8; 20], port: Option<u16>) -> impl Future<Output = Result<(), NetError>> + Send;
    /// BEP-5 `get_peers` on `ih`: every address returned.
    fn get_peers(&self, ih: [u8; 20]) -> impl Future<Output = Vec<SocketAddrV4>> + Send;
    /// BEP-44 put of a signed mutable item.
    fn put_mutable(&self, item: MutableItem) -> impl Future<Output = Result<(), NetError>> + Send;
    /// BEP-44 get (no salt): the first valid item that `accept` takes, as items arrive (a
    /// presence lookup returns at the first record that opens: about 250 ms, S1).
    fn get_mutable_first<F: FnMut(&MutableItem) -> bool + Send + 'static>(&self, key: [u8; 32], accept: F) -> impl Future<Output = Option<MutableItem>> + Send;
    /// BEP-44 get with a salt: the first valid item (the invite bundle's DHT items, §6.2).
    fn get_mutable_salted(&self, key: [u8; 32], salt: Vec<u8>) -> impl Future<Output = Option<MutableItem>> + Send;
    /// A raw datagram from the DHT socket (punch datagrams).
    fn send_datagram(&self, d: Vec<u8>, to: SocketAddrV4) -> impl Future<Output = ()> + Send;
}

impl DhtApi for Dht {
    async fn bootstrapped(&self) -> bool {
        Dht::bootstrapped(self).await.unwrap_or(false)
    }

    async fn public_v4(&self) -> Option<SocketAddrV4> {
        self.info().await.ok().and_then(|i| i.public_address())
    }

    async fn local_port(&self) -> Option<u16> {
        self.info().await.ok().map(|i| i.local_addr().port())
    }

    async fn announce(&self, ih: [u8; 20], port: Option<u16>) -> Result<(), NetError> {
        let id = Id::from_bytes(ih).map_err(|e| NetError::Dht(format!("{e:?}")))?;
        self.announce_peer(id, port).await.map(|_| ()).map_err(|e| NetError::Dht(format!("{e:?}")))
    }

    async fn get_peers(&self, ih: [u8; 20]) -> Vec<SocketAddrV4> {
        use futures_lite::StreamExt;
        let Ok(id) = Id::from_bytes(ih) else { return Vec::new() };
        let mut out = Vec::new();
        if let Ok(mut st) = Dht::get_peers(self, id).await {
            while let Some(v) = st.next().await {
                out.extend(v);
            }
        }
        out.sort();
        out.dedup();
        out
    }

    async fn put_mutable(&self, item: MutableItem) -> Result<(), NetError> {
        Dht::put_mutable(self, item, None).await.map(|_| ()).map_err(|e| NetError::Dht(format!("{e:?}")))
    }

    async fn get_mutable_first<F: FnMut(&MutableItem) -> bool + Send + 'static>(&self, key: [u8; 32], mut accept: F) -> Option<MutableItem> {
        use futures_lite::StreamExt;
        let mut s = Dht::get_mutable(self, &key, None, None).await.ok()?;
        while let Some(item) = s.next().await {
            if accept(&item) {
                return Some(item);
            }
        }
        None
    }

    async fn get_mutable_salted(&self, key: [u8; 32], salt: Vec<u8>) -> Option<MutableItem> {
        use futures_lite::StreamExt;
        let mut s = Dht::get_mutable(self, &key, Some(&salt), None).await.ok()?;
        s.next().await
    }

    async fn send_datagram(&self, d: Vec<u8>, to: SocketAddrV4) {
        let _ = Dht::send_datagram(self, d, to).await;
    }
}
