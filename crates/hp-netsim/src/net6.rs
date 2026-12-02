//! IPv6 in the simulator: global addresses, no NAT, and per host an optional **stateful
//! firewall** (as home routers ship IPv6): outbound traffic from a socket opens a pinhole for
//! replies from that exact remote address and port; unsolicited inbound traffic is dropped. An
//! "open" host accepts any inbound traffic.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::{self, IoSliceMut};
use std::net::{Ipv6Addr, SocketAddr, SocketAddrV6};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};
use tokio::sync::mpsc;

use crate::net::LATENCY;

type Inbox = mpsc::UnboundedSender<(Vec<u8>, SocketAddr)>;

#[derive(Default)]
struct Inner6 {
    /// Host address → firewalled (stateful) or open.
    hosts: HashMap<Ipv6Addr, bool>,
    sockets: HashMap<SocketAddrV6, Inbox>,
    /// Pinholes: local socket → remotes it has sent to.
    pinholes: HashMap<SocketAddrV6, HashSet<SocketAddrV6>>,
}

/// The IPv6 internet of a simulation. Cheap to clone.
#[derive(Clone, Default)]
pub struct World6(Arc<Mutex<Inner6>>);

impl fmt::Debug for World6 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("World6")
    }
}

impl World6 {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner6> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A host with a global address; `firewalled`: a stateful firewall in front of it.
    pub fn add_host(&self, ip: Ipv6Addr, firewalled: bool) {
        self.lock().hosts.insert(ip, firewalled);
    }

    pub fn bind(&self, ip: Ipv6Addr, port: u16) -> Arc<SimSocket6> {
        let (tx, rx) = mpsc::unbounded_channel();
        let local = SocketAddrV6::new(ip, port, 0, 0);
        self.lock().sockets.insert(local, tx);
        Arc::new(SimSocket6 { world: self.clone(), local, inbox: Mutex::new(rx) })
    }

    /// Delivers after `LATENCY` unless the destination's firewall drops it.
    pub fn send(&self, from: SocketAddrV6, to: SocketAddrV6, data: Vec<u8>) {
        let tx = {
            let mut w = self.lock();
            w.pinholes.entry(from).or_default().insert(to);
            let firewalled = w.hosts.get(to.ip()).copied().unwrap_or(true);
            let allowed = !firewalled || w.pinholes.get(&to).is_some_and(|p| p.contains(&from));
            if !allowed {
                return;
            }
            w.sockets.get(&to).cloned()
        };
        if let Some(tx) = tx {
            tokio::spawn(async move {
                tokio::time::sleep(LATENCY).await;
                let _ = tx.send((data, SocketAddr::V6(from)));
            });
        }
    }
}

/// A UDP socket on an IPv6 host.
pub struct SimSocket6 {
    world: World6,
    local: SocketAddrV6,
    inbox: Mutex<mpsc::UnboundedReceiver<(Vec<u8>, SocketAddr)>>,
}

impl fmt::Debug for SimSocket6 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SimSocket6({})", self.local)
    }
}

impl SimSocket6 {
    pub fn addr(&self) -> SocketAddrV6 {
        self.local
    }
}

#[derive(Debug)]
struct Always;

impl UdpPoller for Always {
    fn poll_writable(self: Pin<&mut Self>, _cx: &mut Context) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

impl AsyncUdpSocket for SimSocket6 {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(Always)
    }

    fn try_send(&self, t: &Transmit) -> io::Result<()> {
        let to = match t.destination {
            SocketAddr::V6(a) => a,
            SocketAddr::V4(_) => return Err(io::Error::new(io::ErrorKind::Unsupported, "IPv6 only")),
        };
        let seg = t.segment_size.unwrap_or(t.contents.len()).max(1);
        for chunk in t.contents.chunks(seg) {
            self.world.send(self.local, to, chunk.to_vec());
        }
        Ok(())
    }

    fn poll_recv(&self, cx: &mut Context, bufs: &mut [IoSliceMut<'_>], meta: &mut [RecvMeta]) -> Poll<io::Result<usize>> {
        let mut rx = self.inbox.lock().unwrap_or_else(|p| p.into_inner());
        let mut n = 0;
        let slots = bufs.len().min(meta.len());
        while n < slots {
            let item = if n == 0 {
                match rx.poll_recv(cx) {
                    Poll::Ready(Some(x)) => x,
                    Poll::Ready(None) => return Poll::Ready(Err(io::Error::other("closed"))),
                    Poll::Pending => return Poll::Pending,
                }
            } else {
                match rx.try_recv() {
                    Ok(x) => x,
                    Err(_) => break,
                }
            };
            let (b, from) = item;
            if bufs[n].len() < b.len() {
                continue;
            }
            bufs[n][..b.len()].copy_from_slice(&b);
            meta[n] = RecvMeta { addr: from, len: b.len(), stride: b.len(), ecn: None, dst_ip: None };
            n += 1;
        }
        Poll::Ready(Ok(n))
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(SocketAddr::V6(self.local))
    }

    fn max_transmit_segments(&self) -> usize {
        1
    }

    fn max_receive_segments(&self) -> usize {
        1
    }

    fn may_fragment(&self) -> bool {
        false
    }
}
