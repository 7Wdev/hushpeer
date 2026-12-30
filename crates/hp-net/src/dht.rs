//! The DHT seen by the internet node (M4 spec §2.1): production uses `n0-mainline`; the
//! simulator (`hp-netsim`, N1) uses an in-memory DHT over its virtual network.

use std::future::Future;
use std::net::SocketAddrV4;

use n0_mainline::{Dht, Id, MutableItem};

use crate::NetError;

/// Spec §3.1: the node cache keeps at most this many nodes of the routing table.
pub const NODE_CACHE_MAX: usize = 64;
/// Spec §3.1: the cache is refreshed this often while online (and once at start-up, as soon as
/// the bootstrap is done, so that a short session also leaves a warm cache).
pub const NODE_CACHE_REFRESH: std::time::Duration = std::time::Duration::from_secs(3600);

/// §15.35: the node cache replaces the public hosts at bootstrap (no DNS on the start path) only
/// if it holds at least this many nodes ...
pub const NODE_CACHE_ONLY_MIN: usize = 16;
/// ... and was saved less than this long ago (ms).
pub const NODE_CACHE_FRESH_MS: u64 = 24 * 3600 * 1000;
/// §15.35: if the routing table is still empty this long after a start from the cache alone, the
/// cache is reported stale (`NetEvent::CacheStale`) and the node restarts once with the hosts.
pub const NODE_CACHE_FALLBACK: std::time::Duration = std::time::Duration::from_secs(20);

/// DHT nodes for the node cache (spec §3.1): public DHT nodes, never contacts. Their `Debug`
/// shows only the count, so traces and stage events never carry an address.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct NodeCache(pub Vec<SocketAddrV4>);

impl std::fmt::Debug for NodeCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "NodeCache({})", self.0.len())
    }
}

impl NodeCache {
    /// A row of the `net_nodes` table: the IPv4 address and the port, big-endian (6 bytes).
    pub fn encode(a: &SocketAddrV4) -> [u8; 6] {
        let mut b = [0u8; 6];
        b[..4].copy_from_slice(&a.ip().octets());
        b[4..].copy_from_slice(&a.port().to_be_bytes());
        b
    }

    /// The inverse of [`Self::encode`]; `None` for any other length or port 0.
    pub fn decode(b: &[u8]) -> Option<SocketAddrV4> {
        let b: [u8; 6] = b.try_into().ok()?;
        let port = u16::from_be_bytes([b[4], b[5]]);
        (port != 0).then(|| SocketAddrV4::new(std::net::Ipv4Addr::new(b[0], b[1], b[2], b[3]), port))
    }

    /// The nodes of a routing table as `n0-mainline` lists them (`"a.b.c.d:port"`): IPv4 only,
    /// without duplicates, at most [`NODE_CACHE_MAX`].
    pub fn from_strings<S: AsRef<str>>(v: &[S]) -> Self {
        let mut out: Vec<SocketAddrV4> = Vec::new();
        for s in v {
            if let Ok(a) = s.as_ref().parse::<SocketAddrV4>()
                && a.port() != 0
                && !out.contains(&a)
            {
                out.push(a);
                if out.len() == NODE_CACHE_MAX {
                    break;
                }
            }
        }
        Self(out)
    }
}

/// Whether an address is one of the public network's. Whoever answers a lookup writes what it likes: a
/// device must not be sent into its own network, or to everybody at once.
pub fn is_public(v: &std::net::Ipv4Addr) -> bool {
    let o = v.octets();
    !(o[0] == 0
        || o[0] == 10
        || (o[0] == 100 && (64..128).contains(&o[1]))
        || o[0] == 127
        || (o[0] == 169 && o[1] == 254)
        || (o[0] == 172 && (16..32).contains(&o[1]))
        || (o[0] == 192 && o[1] == 0 && (o[2] == 0 || o[2] == 2))
        || (o[0] == 192 && o[1] == 88 && o[2] == 99)
        || (o[0] == 192 && o[1] == 168)
        || (o[0] == 198 && (18..20).contains(&o[1]))
        || (o[0] == 198 && o[1] == 51 && o[2] == 100)
        || (o[0] == 203 && o[1] == 0 && o[2] == 113)
        || o[0] >= 224)
}

/// What of an answer of the real DHT can be a peer at all.
fn peers(v: impl IntoIterator<Item = SocketAddrV4>) -> Vec<SocketAddrV4> {
    v.into_iter().filter(|a| a.port() != 0 && is_public(a.ip())).collect()
}

pub trait DhtApi: Clone + Send + Sync + 'static {
    /// Spec §3.1: the routing table's nodes, for the node cache. The default is none: a DHT
    /// without a routing table (the simulator's) leaves the cache as it is.
    fn nodes(&self) -> impl Future<Output = NodeCache> + Send {
        async { NodeCache::default() }
    }
    /// Waits until the full bootstrap query is done (`n0-mainline`: a complete lookup of the
    /// node's own id); false if bootstrapping failed.
    fn bootstrapped(&self) -> impl Future<Output = bool> + Send;
    /// Spec §3.1 (§15.27 lever (c)): the routing table's size now; the bootstrap is done when it is
    /// non-empty. The default, for a DHT without a routing table (the simulator's), waits for
    /// `bootstrapped`.
    fn table_size(&self) -> impl Future<Output = usize> + Send {
        async { usize::from(self.bootstrapped().await) }
    }
    /// The reflexive IPv4 address of the DHT socket, once peers have reported it.
    fn public_v4(&self) -> impl Future<Output = Option<SocketAddrV4>> + Send;
    /// The local port of the DHT socket.
    fn local_port(&self) -> impl Future<Output = Option<u16>> + Send;
    /// BEP-5 announce on `ih`: `port` explicit, or `None` for the implied port (the storing
    /// nodes record the announcer's observed address).
    fn announce(&self, ih: [u8; 20], port: Option<u16>) -> impl Future<Output = Result<(), NetError>> + Send;
    /// BEP-5 `get_peers` on `ih`: every address returned.
    fn get_peers(&self, ih: [u8; 20]) -> impl Future<Output = Vec<SocketAddrV4>> + Send;
    /// BEP-5 `get_peers` on `ih`, as the lookup runs (M4 spec §15.26): `each` gets every
    /// non-empty batch of addresses as it arrives, and the call returns when the lookup ends.
    /// On the real DHT the first batch comes after about 0.23 s and the end after about 2.5 s
    /// (p95 10.7 s), so a knock acts on the first answer instead of waiting for the end.
    /// The default gives everything at once, at the end of `get_peers`.
    fn get_peers_each<F: FnMut(Vec<SocketAddrV4>) + Send + 'static>(&self, ih: [u8; 20], mut each: F) -> impl Future<Output = ()> + Send {
        async move {
            let v = self.get_peers(ih).await;
            if !v.is_empty() {
                each(v);
            }
        }
    }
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
    async fn nodes(&self) -> NodeCache {
        NodeCache::from_strings(&self.to_bootstrap().await.unwrap_or_default())
    }

    async fn bootstrapped(&self) -> bool {
        Dht::bootstrapped(self).await.unwrap_or(false)
    }

    async fn table_size(&self) -> usize {
        self.info().await.map(|i| i.routing_table_size()).unwrap_or(0)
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
                out.extend(peers(v));
            }
        }
        out.sort();
        out.dedup();
        out
    }

    async fn get_peers_each<F: FnMut(Vec<SocketAddrV4>) + Send + 'static>(&self, ih: [u8; 20], mut each: F) {
        use futures_lite::StreamExt;
        let Ok(id) = Id::from_bytes(ih) else { return };
        if let Ok(mut st) = Dht::get_peers(self, id).await {
            while let Some(v) = st.next().await {
                let v = peers(v);
                if !v.is_empty() {
                    each(v);
                }
            }
        }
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

#[cfg(test)]
mod tests {
    use super::{peers, NodeCache, NODE_CACHE_MAX};
    use std::net::{Ipv4Addr, SocketAddrV4};

    #[test]
    fn an_answer_cannot_name_this_network_nor_everybody() {
        let bad = ["0.0.0.1", "10.0.0.1", "100.64.0.1", "127.0.0.1", "169.254.1.1", "172.16.0.1", "172.31.255.1", "192.168.1.1", "198.18.0.1", "224.0.0.251", "239.255.255.250", "255.255.255.255"];
        let v: Vec<SocketAddrV4> = bad.iter().map(|a| SocketAddrV4::new(a.parse().unwrap(), 1900)).collect();
        assert_eq!(peers(v), vec![]);
        let good: Vec<SocketAddrV4> = ["1.1.1.1", "100.63.0.1", "100.128.0.1", "172.32.0.1", "192.0.1.1", "223.255.255.1"].iter().map(|a| SocketAddrV4::new(a.parse().unwrap(), 1900)).collect(); // privacy-check: allow (test values, not real hosts)
        assert_eq!(peers(good.clone()), good);
        assert_eq!(peers([SocketAddrV4::new(Ipv4Addr::new(1, 1, 1, 1), 0)]), vec![]); // privacy-check: allow (test values, not real hosts)
    }

    #[test]
    fn node_cache_rows_round_trip_and_reject_bad_lengths() {
        let a = SocketAddrV4::new(Ipv4Addr::new(203, 0, 113, 9), 6881);
        assert_eq!(NodeCache::decode(&NodeCache::encode(&a)), Some(a));
        assert_eq!(NodeCache::decode(&[1, 2, 3, 4, 5]), None);
        assert_eq!(NodeCache::decode(&[1, 2, 3, 4, 5, 6, 7]), None);
        assert_eq!(NodeCache::decode(&[203, 0, 113, 9, 0, 0]), None, "port 0");
        // the count only, never an address
        assert_eq!(format!("{:?}", NodeCache(vec![a])), "NodeCache(1)");
    }

    #[test]
    fn node_cache_takes_ipv4_nodes_without_duplicates_up_to_the_limit() {
        let mut v: Vec<String> = (0..100u16).map(|i| format!("198.51.100.{}:{}", i % 250, 1000 + i)).collect();
        v.insert(0, "[2001:db8::1]:6881".into());
        v.insert(1, "198.51.100.0:1000".into());
        v.insert(2, "not an address".into());
        let c = NodeCache::from_strings(&v);
        assert_eq!(c.0.len(), NODE_CACHE_MAX);
        assert_eq!(c.0[0], SocketAddrV4::new(Ipv4Addr::new(198, 51, 100, 0), 1000));
        assert_eq!(c.0.iter().filter(|a| a.port() == 1000).count(), 1, "no duplicates");
    }
}
