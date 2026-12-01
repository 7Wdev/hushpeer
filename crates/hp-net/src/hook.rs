//! `HookSocket` (M4 spec §2.2, N4): a `quinn` socket over the DHT's own UDP socket.
//!
//! `n0-mainline` owns the socket. Its datagram hook hands this socket every datagram of exactly
//! `QUIC_DATAGRAM_LEN` (a masked envelope, M3); `send_datagram` sends from the same socket. So the
//! NAT mapping the DHT learns is the one QUIC uses. The M3 `EnvelopeSocket` wraps this socket
//! unchanged (masking, hold, keys).

use std::fmt;
use std::io::{self, IoSliceMut};
use std::net::{SocketAddr, SocketAddrV4};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use hp_wire::consts::QUIC_DATAGRAM_LEN;
use n0_mainline::{DatagramHook, Dht};
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};
use tokio::sync::mpsc;

/// Incoming datagrams waiting for QUIC; more are dropped, as a full kernel buffer would.
const INBOX: usize = 1024;

pub struct HookSocket {
    inbox: Mutex<mpsc::Receiver<(Vec<u8>, SocketAddr)>>,
    outbox: mpsc::UnboundedSender<(Vec<u8>, SocketAddrV4)>,
    local: SocketAddr,
}

impl fmt::Debug for HookSocket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HookSocket").field("local", &self.local).finish()
    }
}

impl HookSocket {
    /// Installs the hook on `dht` and returns the socket. `local` is the DHT socket's address.
    /// `extra` sees every other non-KRPC datagram first (probes, M4 §3.4); returning true
    /// consumes it.
    pub async fn install(dht: &Dht, local: SocketAddr, mut extra: impl FnMut(&[u8], SocketAddrV4) -> bool + Send + 'static) -> io::Result<Arc<Self>> {
        let (in_tx, in_rx) = mpsc::channel::<(Vec<u8>, SocketAddr)>(INBOX);
        dht.set_datagram_hook(Some(DatagramHook::new(move |b, from| {
            if extra(b, from) {
                return true;
            }
            if b.len() != QUIC_DATAGRAM_LEN {
                return false;
            }
            let _ = in_tx.try_send((b.to_vec(), SocketAddr::V4(from)));
            true
        })))
        .await
        .map_err(|_| io::Error::other("dht actor gone"))?;
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<(Vec<u8>, SocketAddrV4)>();
        let d = dht.clone();
        tokio::spawn(async move {
            while let Some((b, to)) = out_rx.recv().await {
                if d.send_datagram(b, to).await.is_err() {
                    break;
                }
            }
        });
        Ok(Arc::new(Self { inbox: Mutex::new(in_rx), outbox: out_tx, local }))
    }
}

#[derive(Debug)]
struct Always;

impl UdpPoller for Always {
    fn poll_writable(self: Pin<&mut Self>, _cx: &mut Context) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

impl AsyncUdpSocket for HookSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(Always)
    }

    fn try_send(&self, t: &Transmit) -> io::Result<()> {
        let SocketAddr::V4(to) = t.destination else {
            // IPv6 uses its own socket (N4, ⚑Q1)
            return Err(io::Error::new(io::ErrorKind::Unsupported, "the DHT socket is IPv4"));
        };
        let seg = t.segment_size.unwrap_or(t.contents.len()).max(1);
        for chunk in t.contents.chunks(seg) {
            self.outbox.send((chunk.to_vec(), to)).map_err(|_| io::Error::other("dht actor gone"))?;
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
                    Poll::Ready(None) => return Poll::Ready(Err(io::Error::other("dht hook closed"))),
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
        Ok(self.local)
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
