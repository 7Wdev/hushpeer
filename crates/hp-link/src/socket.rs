//! The envelope socket (M3 spec §2.4.3–§2.4.5): wraps quinn's own UDP socket, sends every QUIC
//! packet as a masked 1 252 B envelope (batched through GSO where the OS offers it), and unmasks
//! incoming envelopes with the candidate keys of the source address, holding the ones no key opens
//! yet (V3).

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::io::{self, IoSliceMut};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};
use std::time::Instant;

use hp_wire::consts::{MASK_HOLD, MASK_HOLD_MAX, MASK_PUBLIC_GRACE, QUIC_DATAGRAM_LEN};
use quinn::udp::{EcnCodepoint, RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};

use crate::envelope::{mask, public_key, unmask, MaskKey};

fn canon(a: SocketAddr) -> SocketAddr {
    SocketAddr::new(a.ip().to_canonical(), a.port())
}

/// A QUIC long-header packet (Initial, 0-RTT, Handshake, Retry): the handshake phase, which the
/// public mask covers (M3 decision 5). The form bit is not under QUIC header protection, and the
/// envelope leaves the QUIC bytes as they are.
///
/// M4 latency pass (stand-in 2026-12-03, provisional for orch; spec §15.13): handshake packets
/// use the public mask in both directions at any time, and are accepted under it at any time. A
/// device that comes back from an address that still has a link here (a restart behind the same
/// NAT mapping, or a device that died without closing) could otherwise not connect again until
/// the old link's keys were gone: its Initials were refused once `MASK_PUBLIC_GRACE` had passed,
/// and this side answered under the old link's key. Short-header (link) packets keep the M3 rule.
fn is_long_header(packet: &[u8]) -> bool {
    packet.first().is_some_and(|b| b & 0x80 != 0)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

struct Entry {
    handle: u64,
    tx: MaskKey,
    rx: MaskKey,
}

/// A datagram no key opened yet: arrival time, bytes, ECN and destination address.
type Held = (Instant, Box<[u8; QUIC_DATAGRAM_LEN]>, Option<EcnCodepoint>, Option<std::net::IpAddr>);

#[derive(Default)]
struct Peer {
    entries: Vec<Entry>,
    /// When the first datagram under a registered key arrived (the public mask's grace starts).
    first_keyed: Option<Instant>,
    /// The entry whose `tx_key` masks datagrams to this address: the link the manager reported up
    /// (`MaskTable::prefer`); the newest entry when unset or gone.
    preferred: Option<u64>,
    held: VecDeque<Held>,
}

/// Counters of the envelope socket (reported by tests and the tap).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SocketStats {
    pub sent: u64,
    pub received: u64,
    pub wrong_size: u64,
    pub held: u64,
    pub released_from_hold: u64,
    pub dropped_unopened: u64,
    pub public_after_grace: u64,
}

/// Peer address → mask keys, shared by the socket and the link layer.
#[derive(Default)]
pub struct MaskTable {
    peers: Mutex<HashMap<SocketAddr, Peer>>,
    /// Datagrams unmasked from the hold on registration, waiting for the next `poll_recv`.
    released: Mutex<VecDeque<Ready>>,
    next_handle: Mutex<u64>,
    stats: Mutex<SocketStats>,
    waker: Mutex<Option<std::task::Waker>>,
}

struct Ready {
    from: SocketAddr,
    packet: Vec<u8>,
    ecn: Option<EcnCodepoint>,
    dst_ip: Option<std::net::IpAddr>,
}

impl MaskTable {
    /// Registers a connection's keys for `peer`; retries held datagrams. Returns a handle for
    /// [`MaskTable::unregister`].
    pub fn register(&self, peer: SocketAddr, tx: MaskKey, rx: MaskKey) -> u64 {
        let peer = canon(peer);
        let handle = {
            let mut h = lock(&self.next_handle);
            *h += 1;
            *h
        };
        let mut ready = Vec::new();
        {
            let mut peers = lock(&self.peers);
            let p = peers.entry(peer).or_default();
            p.entries.push(Entry { handle, tx, rx });
            if p.entries.len() > 4 {
                // the oldest entry goes, but never the preferred one
                if let Some(i) = p.entries.iter().position(|e| Some(e.handle) != p.preferred) {
                    p.entries.remove(i);
                }
            }
            p.first_keyed = None; // re-open the public grace
            let held: Vec<_> = p.held.drain(..).collect();
            for (at, d, ecn, dst) in held {
                match Self::open(p, &d) {
                    Some(l) => ready.push(Ready { from: peer, packet: d[2..2 + l].to_vec(), ecn, dst_ip: dst }),
                    None => p.held.push_back((at, d, ecn, dst)),
                }
            }
        }
        if !ready.is_empty() {
            lock(&self.stats).released_from_hold += ready.len() as u64;
            lock(&self.released).extend(ready);
            if let Some(w) = lock(&self.waker).take() {
                w.wake();
            }
        }
        handle
    }

    pub fn unregister(&self, handle: u64) {
        let mut peers = lock(&self.peers);
        for p in peers.values_mut() {
            p.entries.retain(|e| e.handle != handle);
            if p.preferred == Some(handle) {
                p.preferred = None;
            }
        }
        peers.retain(|_, p| !p.entries.is_empty() || !p.held.is_empty());
    }

    /// Datagrams to this entry's address are masked with its `tx_key` from now on (M4 latency
    /// pass, stand-in 2026-12-03, provisional for orch; spec §15.13). The link manager calls it
    /// for the link it reports up. With the newest entry instead, every extra connection to the
    /// same address (knock attempts that lost, crossing dials, held links) took over the masking
    /// of the working link's datagrams for as long as it was registered, and the peer, which had
    /// not registered (or had already dropped) that connection, could not open them.
    pub fn prefer(&self, handle: u64) {
        let mut peers = lock(&self.peers);
        for p in peers.values_mut() {
            if p.entries.iter().any(|e| e.handle == handle) {
                p.preferred = Some(handle);
            }
        }
    }

    pub fn stats(&self) -> SocketStats {
        *lock(&self.stats)
    }

    /// Tries the registered rx keys, newest first; the public key is tried by the caller's policy.
    fn open(p: &Peer, d: &[u8; QUIC_DATAGRAM_LEN]) -> Option<usize> {
        p.entries.iter().rev().find_map(|e| unmask(&e.rx, d))
    }

    fn tx_key(&self, peer: SocketAddr) -> Option<MaskKey> {
        let peers = lock(&self.peers);
        let p = peers.get(&canon(peer))?;
        let e = p.preferred.and_then(|h| p.entries.iter().find(|e| e.handle == h)).or(p.entries.last())?;
        Some(MaskKey::from_array(*e.tx.expose_secret()))
    }
}

/// The socket quinn sees.
pub struct EnvelopeSocket {
    inner: Arc<dyn AsyncUdpSocket>,
    table: Arc<MaskTable>,
    public: MaskKey,
    scratch: Mutex<Vec<Vec<u8>>>,
}

impl fmt::Debug for EnvelopeSocket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EnvelopeSocket")
    }
}

impl EnvelopeSocket {
    pub fn new(inner: Arc<dyn AsyncUdpSocket>, table: Arc<MaskTable>) -> Self {
        Self { inner, table, public: public_key(), scratch: Mutex::new(Vec::new()) }
    }

    /// Opens one received envelope (registered keys, then the public key within its grace), or
    /// holds it. Both under one lock: a registration between the check and the hold would
    /// otherwise retry an empty hold and leave this datagram to expire.
    fn accept_or_hold(&self, from: SocketAddr, d: &[u8; QUIC_DATAGRAM_LEN], ecn: Option<EcnCodepoint>, dst: Option<std::net::IpAddr>) -> Option<usize> {
        let now = Instant::now();
        let mut peers = lock(&self.table.peers);
        let p = peers.entry(canon(from)).or_default();
        if let Some(l) = MaskTable::open(p, d) {
            if p.first_keyed.is_none() {
                p.first_keyed = Some(now);
            }
            return Some(l);
        }
        if let Some(l) = unmask(&self.public, d) {
            if d.get(2..2 + l).is_some_and(is_long_header) || p.first_keyed.is_none_or(|t| now.duration_since(t) < MASK_PUBLIC_GRACE) {
                return Some(l);
            }
            lock(&self.table.stats).public_after_grace += 1;
            return None;
        }
        let mut dropped = 0;
        while p.held.front().is_some_and(|(t, ..)| now.duration_since(*t) > MASK_HOLD) {
            p.held.pop_front();
            dropped += 1;
        }
        if p.held.len() >= MASK_HOLD_MAX {
            p.held.pop_front();
            dropped += 1;
        }
        p.held.push_back((now, Box::new(*d), ecn, dst));
        let mut st = lock(&self.table.stats);
        st.held += 1;
        st.dropped_unopened += dropped;
        None
    }

    /// Drops held datagrams older than the hold (called on every receive).
    fn expire_held(&self) {
        let now = Instant::now();
        let mut n = 0;
        for p in lock(&self.table.peers).values_mut() {
            while p.held.front().is_some_and(|(t, ..)| now.duration_since(*t) > MASK_HOLD) {
                p.held.pop_front();
                n += 1;
            }
        }
        if n > 0 {
            lock(&self.table.stats).dropped_unopened += n;
        }
    }
}

impl AsyncUdpSocket for EnvelopeSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.inner.clone().create_io_poller()
    }

    fn try_send(&self, t: &Transmit) -> io::Result<()> {
        let link_key = self.table.tx_key(t.destination);
        let seg = t.segment_size.unwrap_or(t.contents.len()).max(1);
        let n = t.contents.len().div_ceil(seg);
        let mut buf = vec![0u8; n * QUIC_DATAGRAM_LEN];
        for (i, chunk) in t.contents.chunks(seg).enumerate() {
            let out: &mut [u8; QUIC_DATAGRAM_LEN] = (&mut buf[i * QUIC_DATAGRAM_LEN..(i + 1) * QUIC_DATAGRAM_LEN])
                .try_into()
                .map_err(|_| io::Error::other("envelope slice"))?;
            let key = match &link_key {
                Some(k) if !is_long_header(chunk) => k,
                _ => &self.public,
            };
            mask(key, chunk, out).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, format!("{e:?}")))?;
            #[cfg(feature = "tap")]
            crate::tap::record(true, t.destination, out, Some(chunk.len()));
        }
        let outer = Transmit { destination: t.destination, ecn: t.ecn, contents: &buf, segment_size: (n > 1).then_some(QUIC_DATAGRAM_LEN), src_ip: t.src_ip };
        self.inner.try_send(&outer)?;
        lock(&self.table.stats).sent += n as u64;
        Ok(())
    }

    fn poll_recv(&self, cx: &mut Context, bufs: &mut [IoSliceMut<'_>], meta: &mut [RecvMeta]) -> Poll<io::Result<usize>> {
        *lock(&self.table.waker) = Some(cx.waker().clone());
        loop {
            // 1. hand out what is ready (released from the hold, or left over from a batch)
            {
                let mut rel = lock(&self.table.released);
                if !rel.is_empty() {
                    let mut n = 0;
                    while n < bufs.len().min(meta.len()) {
                        let Some(r) = rel.pop_front() else { break };
                        let l = r.packet.len();
                        if bufs[n].len() < l {
                            continue;
                        }
                        bufs[n][..l].copy_from_slice(&r.packet);
                        meta[n] = RecvMeta { addr: r.from, len: l, stride: l, ecn: r.ecn, dst_ip: r.dst_ip };
                        n += 1;
                    }
                    if n > 0 {
                        return Poll::Ready(Ok(n));
                    }
                }
            }
            // 2. receive a batch from the OS into scratch buffers
            let slots = bufs.len().min(meta.len()).max(1);
            let seg_cap = self.inner.max_receive_segments().max(1) * QUIC_DATAGRAM_LEN;
            let mut scratch = lock(&self.scratch);
            if scratch.len() < slots || scratch.first().is_some_and(|b| b.len() < seg_cap) {
                *scratch = (0..slots).map(|_| vec![0u8; seg_cap]).collect();
            }
            let mut inner_meta = vec![RecvMeta::default(); slots];
            let r = {
                let mut ios: Vec<IoSliceMut<'_>> = scratch.iter_mut().take(slots).map(|b| IoSliceMut::new(b)).collect();
                self.inner.poll_recv(cx, &mut ios, &mut inner_meta)
            };
            let n = match r {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Ready(Ok(n)) => n,
            };
            self.expire_held();
            let mut ready = Vec::new();
            for (i, m) in inner_meta.iter().take(n).enumerate() {
                let stride = m.stride.max(1);
                let data = &scratch[i][..m.len.min(scratch[i].len())];
                for d in data.chunks(stride) {
                    let Ok(d) = <&[u8; QUIC_DATAGRAM_LEN]>::try_from(d) else {
                        lock(&self.table.stats).wrong_size += 1;
                        continue;
                    };
                    #[cfg(feature = "tap")]
                    crate::tap::record(false, m.addr, d, None);
                    lock(&self.table.stats).received += 1;
                    if let Some(l) = self.accept_or_hold(m.addr, d, m.ecn, m.dst_ip) {
                        ready.push(Ready { from: m.addr, packet: d[2..2 + l].to_vec(), ecn: m.ecn, dst_ip: m.dst_ip });
                    }
                }
            }
            drop(scratch);
            lock(&self.table.released).extend(ready);
            // loop: hand out, or poll the OS again if everything was held
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    fn max_transmit_segments(&self) -> usize {
        self.inner.max_transmit_segments()
    }

    fn max_receive_segments(&self) -> usize {
        // each envelope becomes its own RecvMeta (inner lengths differ)
        1
    }

    fn may_fragment(&self) -> bool {
        false
    }
}

