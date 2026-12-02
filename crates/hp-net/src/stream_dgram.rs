//! `StreamDatagrams` (M4 spec §4.6, N6): a `quinn` socket over one QUIC stream of an anchor
//! link. The end-to-end connection of a relayed leg runs on it: its masked datagrams are all
//! `QUIC_DATAGRAM_LEN` (1 252 B), so they are written back to back with no length prefix, and
//! the reader cuts the stream into 1 252 B pieces. The relay in between sees only these bytes.
//!
//! Addresses are placeholders: the "peer" is `CIRCUIT_PEER` on both sides (the stream is the
//! path); the local address is `CIRCUIT_LOCAL`.

use std::fmt;
use std::io::{self, IoSliceMut};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::pin::Pin;
use std::sync::Mutex;
use std::task::{Context, Poll};

use hp_wire::consts::QUIC_DATAGRAM_LEN;
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, RecvStream, SendStream, UdpPoller};
use tokio::sync::mpsc;

/// The placeholder address of the other end of a circuit (dial it to reach the peer).
pub const CIRCUIT_PEER: SocketAddr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(127, 77, 0, 1), 1));
const CIRCUIT_LOCAL: SocketAddr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(127, 77, 0, 2), 1));
/// Datagrams waiting to be written; more are dropped, as a full kernel buffer would.
const OUTBOX: usize = 512;

pub struct StreamDatagrams {
    inbox: Mutex<mpsc::Receiver<Vec<u8>>>,
    outbox: mpsc::Sender<Vec<u8>>,
}

impl fmt::Debug for StreamDatagrams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StreamDatagrams")
    }
}

impl StreamDatagrams {
    /// Wraps a stream whose circuit header was already exchanged.
    pub fn new(mut send: SendStream, mut recv: RecvStream) -> Self {
        let (out_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(OUTBOX);
        tokio::spawn(async move {
            while let Some(d) = out_rx.recv().await {
                if send.write_all(&d).await.is_err() {
                    break;
                }
            }
            let _ = send.finish();
        });
        let (in_tx, in_rx) = mpsc::channel::<Vec<u8>>(OUTBOX);
        tokio::spawn(async move {
            loop {
                let mut d = vec![0u8; QUIC_DATAGRAM_LEN];
                if recv.read_exact(&mut d).await.is_err() {
                    break;
                }
                if in_tx.try_send(d).is_err() && in_tx.is_closed() {
                    break;
                }
            }
        });
        Self { inbox: Mutex::new(in_rx), outbox: out_tx }
    }
}

#[derive(Debug)]
struct Always;

impl UdpPoller for Always {
    fn poll_writable(self: Pin<&mut Self>, _cx: &mut Context) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

impl AsyncUdpSocket for StreamDatagrams {
    fn create_io_poller(self: std::sync::Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(Always)
    }

    fn try_send(&self, t: &Transmit) -> io::Result<()> {
        let seg = t.segment_size.unwrap_or(t.contents.len()).max(1);
        for chunk in t.contents.chunks(seg) {
            // the masked envelope makes every datagram 1 252 B; anything else would break the
            // back-to-back framing, so it is dropped (as a lost datagram)
            if chunk.len() == QUIC_DATAGRAM_LEN {
                let _ = self.outbox.try_send(chunk.to_vec());
            }
        }
        Ok(())
    }

    fn poll_recv(&self, cx: &mut Context, bufs: &mut [IoSliceMut<'_>], meta: &mut [RecvMeta]) -> Poll<io::Result<usize>> {
        let mut rx = self.inbox.lock().unwrap_or_else(|p| p.into_inner());
        let mut n = 0;
        let slots = bufs.len().min(meta.len());
        while n < slots {
            let d = if n == 0 {
                match rx.poll_recv(cx) {
                    Poll::Ready(Some(d)) => d,
                    Poll::Ready(None) => return Poll::Ready(Err(io::Error::other("circuit closed"))),
                    Poll::Pending => return Poll::Pending,
                }
            } else {
                match rx.try_recv() {
                    Ok(d) => d,
                    Err(_) => break,
                }
            };
            if bufs[n].len() < d.len() {
                continue;
            }
            bufs[n][..d.len()].copy_from_slice(&d);
            meta[n] = RecvMeta { addr: CIRCUIT_PEER, len: d.len(), stride: d.len(), ecn: None, dst_ip: None };
            n += 1;
        }
        Poll::Ready(Ok(n))
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(CIRCUIT_LOCAL)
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
