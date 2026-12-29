//! The QUIC backend (M3 spec §2.4–§2.6): one endpoint per node identity, links carrying sealed
//! M frames back to back on one bidirectional stream (V4).

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use hp_crypto::{CounterAead, SecretBytes};
use hp_wire::consts::{FRAME_M, FRAME_M_PLAIN, LINK_CONNECT_TIMEOUT, LINK_IDLE_TIMEOUT, LINK_KEEPALIVE, QUIC_MTU};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use quinn::{Connection, Endpoint, EndpointConfig, RecvStream, SendStream, TokioRuntime};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::CertificateDer;

use crate::identity::{node_id_from_spki, NodeId, NodeIdentity};
use crate::socket::{EnvelopeSocket, MaskTable};
use crate::tls;

/// TLS exporter labels (M3 spec §2.5).
pub const EXPORT_MASK: &[u8] = b"hushpeer/v1/link/len-mask";
pub const EXPORT_FRAME: &[u8] = b"hushpeer/v1/link/frame";
pub const EXPORT_SECRET: &[u8] = b"hushpeer/v1/link/secret";

/// QUIC application close codes (M3 spec §2.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    Done = 0,
    Duplicate = 1,
    NameMismatch = 2,
    FrameError = 3,
    Rotated = 4,
    Shutdown = 5,
}

impl CloseReason {
    pub fn from_code(c: u64) -> Option<Self> {
        Some(match c {
            0 => Self::Done,
            1 => Self::Duplicate,
            2 => Self::NameMismatch,
            3 => Self::FrameError,
            4 => Self::Rotated,
            5 => Self::Shutdown,
            _ => return None,
        })
    }
}

#[derive(Debug)]
pub enum LinkError {
    Io(String),
    Tls(String),
    Timeout,
    Closed(Option<CloseReason>),
    Frame,
    PeerKey,
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

/// `QuicLink::fit_send_window`: unacknowledged data allowed beyond the congestion window, and the
/// least window (implementation constants, not HLD §17).
const SEND_WINDOW_MARGIN: u64 = 8 * 1024;
const SEND_WINDOW_MIN: u64 = 16 * 1024;

/// M4 §15.18, §15.22 (Decision 14, amended by orch 2026-12-09): QUIC's congestion window on a
/// new connection, 20 packets instead of quinn's 10 (an implementation constant, not HLD §17). A
/// first contact sends each side's identity as one burst of about 41 bundle frames (about 44 KB),
/// and the other side can use none of it before the end has arrived; from 12 KB, slow start took
/// two to three round trips for it. 40 packets (one flight) was fastest behind a 64 KiB bottleneck
/// queue but missed the p95 target behind a 16 KiB one (its burst overfilled the queue); 20 met
/// the p95 behind both and kept most of the gain (§15.22). quinn still paces the window over the
/// round trip and shrinks it on loss. RFC 9002 §7.2 recommends ten packets; this is a deliberate
/// departure from that recommendation.
const INITIAL_WINDOW: u64 = 20 * QUIC_MTU as u64;

/// Bidirectional streams a peer may open on an internet link: the frame stream and up to 16
/// relayed circuits (M4 §4.6). LAN links allow only the frame stream (M3).
const INTERNET_BIDI_STREAMS: u32 = 17;

fn transport() -> Arc<quinn::TransportConfig> {
    transport_with(1)
}

fn transport_with(bidi: u32) -> Arc<quinn::TransportConfig> {
    let mut t = quinn::TransportConfig::default();
    t.initial_mtu(QUIC_MTU as u16);
    t.min_mtu(QUIC_MTU as u16);
    t.mtu_discovery_config(None);
    t.pad_to_mtu(false);
    t.keep_alive_interval(Some(LINK_KEEPALIVE));
    if let Ok(idle) = LINK_IDLE_TIMEOUT.try_into() {
        t.max_idle_timeout(Some(idle));
    }
    t.max_concurrent_bidi_streams(bidi.into());
    t.max_concurrent_uni_streams(0u32.into());
    t.datagram_receive_buffer_size(None);
    let mut cubic = quinn::congestion::CubicConfig::default();
    cubic.initial_window(INITIAL_WINDOW);
    t.congestion_controller_factory(Arc::new(cubic));
    Arc::new(t)
}

/// One node identity's endpoint.
pub struct QuicNode {
    pub identity: Arc<NodeIdentity>,
    endpoint: Endpoint,
    table: Arc<MaskTable>,
    provider: Arc<CryptoProvider>,
    transport: Arc<quinn::TransportConfig>,
}

impl QuicNode {
    /// Binds a new UDP socket (`bind`, port 0 for a random port) for `identity`.
    pub fn bind(identity: NodeIdentity, bind: SocketAddr) -> Result<Self, LinkError> {
        Self::bind_with_provider(identity, bind, tls::provider())
    }

    /// As [`QuicNode::bind`] with another crypto provider. Production always uses
    /// [`tls::provider`]; tests use this to show a classical-only peer is refused.
    pub fn bind_with_provider(identity: NodeIdentity, bind: SocketAddr, provider: Arc<CryptoProvider>) -> Result<Self, LinkError> {
        let std = std::net::UdpSocket::bind(bind).map_err(|e| LinkError::Io(e.to_string()))?;
        std.set_nonblocking(true).map_err(|e| LinkError::Io(e.to_string()))?;
        let inner = quinn::Runtime::wrap_udp_socket(&TokioRuntime, std).map_err(|e| LinkError::Io(e.to_string()))?;
        Self::make(Arc::new(identity), inner, provider, transport())
    }

    /// A node on a socket supplied by the caller (M4: the DHT's shared socket, `hp-net`
    /// `HookSocket`). The masked envelope wraps it as on a bound socket.
    pub fn with_socket(identity: NodeIdentity, inner: Arc<dyn quinn::AsyncUdpSocket>, provider: Arc<CryptoProvider>) -> Result<Self, LinkError> {
        Self::with_socket_shared(Arc::new(identity), inner, provider)
    }

    /// As [`QuicNode::with_socket`] with an identity another node also uses (M4 tier 5: the
    /// end-to-end connection through a relay runs on a second endpoint, over the relayed
    /// stream, with the device's internet identity, so the peer checks the same `node_key`).
    pub fn with_socket_shared(identity: Arc<NodeIdentity>, inner: Arc<dyn quinn::AsyncUdpSocket>, provider: Arc<CryptoProvider>) -> Result<Self, LinkError> {
        // an internet endpoint: room for relayed circuits' streams
        Self::make(identity, inner, provider, transport_with(INTERNET_BIDI_STREAMS))
    }

    fn make(identity: Arc<NodeIdentity>, inner: Arc<dyn quinn::AsyncUdpSocket>, provider: Arc<CryptoProvider>, transport: Arc<quinn::TransportConfig>) -> Result<Self, LinkError> {
        let table = Arc::new(MaskTable::default());
        let sock = Arc::new(EnvelopeSocket::new(inner, table.clone()));
        let server_tls = tls::server_crypto(&provider, &identity).map_err(|e| LinkError::Tls(e.0))?;
        let qsc = QuicServerConfig::try_from(server_tls).map_err(|e| LinkError::Tls(e.to_string()))?;
        let mut sc = quinn::ServerConfig::with_crypto(Arc::new(qsc));
        sc.transport_config(transport.clone());
        let endpoint = Endpoint::new_with_abstract_socket(EndpointConfig::default(), Some(sc), sock, Arc::new(TokioRuntime)).map_err(|e| LinkError::Io(e.to_string()))?;
        Ok(Self { identity, endpoint, table, provider, transport })
    }

    pub fn local_addr(&self) -> Result<SocketAddr, LinkError> {
        self.endpoint.local_addr().map_err(|e| LinkError::Io(e.to_string()))
    }

    pub fn mask_table(&self) -> &Arc<MaskTable> {
        &self.table
    }

    /// Dials `addr`. The server name is the peer's IP literal, so rustls sends no SNI (K1).
    pub async fn connect(&self, addr: SocketAddr) -> Result<QuicLink, LinkError> {
        let tls = tls::client_crypto(&self.provider, &self.identity).map_err(|e| LinkError::Tls(e.0))?;
        let qcc = QuicClientConfig::try_from(tls).map_err(|e| LinkError::Tls(e.to_string()))?;
        let mut cc = quinn::ClientConfig::new(Arc::new(qcc));
        cc.transport_config(self.transport.clone());
        let name = addr.ip().to_canonical().to_string();
        let connecting = self.endpoint.connect_with(cc, addr, &name).map_err(|e| LinkError::Io(e.to_string()))?;
        let conn = match tokio::time::timeout(LINK_CONNECT_TIMEOUT, connecting).await {
            Err(_) => return Err(LinkError::Timeout),
            Ok(Err(e)) => return Err(LinkError::Tls(e.to_string())),
            Ok(Ok(c)) => c,
        };
        let mut link = QuicLink::establish(conn, true, self.table.clone())?;
        let (send, recv) = link.conn.open_bi().await.map_err(|e| LinkError::Io(e.to_string()))?;
        link.streams = Some((tokio::sync::Mutex::new(send), tokio::sync::Mutex::new(recv)));
        // the stream exists for the peer only once data flows: send a keep-alive frame first
        let ka = hp_wire::Frame::KeepAlive.encode(hp_wire::FrameSize::M).map_err(|_| LinkError::Frame)?;
        link.send_plain(&ka).await?;
        Ok(link)
    }

    /// The next incoming connection attempt (`None` when the endpoint is closed). Complete it with
    /// [`QuicNode::complete`] in its own task, so one slow handshake never delays the key
    /// registration of the next (V3's hold is 200 ms).
    pub async fn incoming(&self) -> Option<quinn::Incoming> {
        self.endpoint.accept().await
    }

    /// Accepts the next incoming link (`None` when the endpoint is closed). Serial; tests only.
    pub async fn accept(&self) -> Option<Result<QuicLink, LinkError>> {
        let inc = self.endpoint.accept().await?;
        Some(Self::complete(self.table.clone(), inc).await)
    }

    pub fn table(&self) -> Arc<MaskTable> {
        self.table.clone()
    }

    /// Completes an incoming connection: handshake, key registration, the frame stream.
    pub async fn complete(table: Arc<MaskTable>, inc: quinn::Incoming) -> Result<QuicLink, LinkError> {
        async {
            let conn = match tokio::time::timeout(LINK_CONNECT_TIMEOUT, inc).await {
                Err(_) => return Err(LinkError::Timeout),
                Ok(Err(e)) => return Err(LinkError::Tls(e.to_string())),
                Ok(Ok(c)) => c,
            };
            let mut link = QuicLink::establish(conn, false, table)?;
            let (send, recv) = match tokio::time::timeout(LINK_CONNECT_TIMEOUT, link.conn.accept_bi()).await {
                Err(_) => return Err(LinkError::Timeout),
                Ok(Err(e)) => return Err(LinkError::Io(e.to_string())),
                Ok(Ok(s)) => s,
            };
            link.streams = Some((tokio::sync::Mutex::new(send), tokio::sync::Mutex::new(recv)));
            Ok(link)
        }
        .await
    }

    /// Closes the endpoint and every connection on it.
    pub fn close(&self, reason: CloseReason) {
        self.endpoint.close((reason as u32).into(), b"");
    }

    /// Whether no connection is open or closing on it.
    pub fn idle(&self) -> bool {
        self.endpoint.open_connections() == 0
    }

    pub async fn wait_idle(&self) {
        self.endpoint.wait_idle().await;
    }
}

/// One QUIC link.
pub struct QuicLink {
    conn: Connection,
    streams: Option<(tokio::sync::Mutex<SendStream>, tokio::sync::Mutex<RecvStream>)>,
    tx: Mutex<CounterAead>,
    rx: Mutex<(CounterAead, u64)>,
    peer: NodeId,
    pub is_client: bool,
    link_secret: SecretBytes<32>,
    mask_handle: u64,
    table: Arc<MaskTable>,
    /// The reason this side closed with (`u8::MAX`: not closed locally).
    local_close: std::sync::atomic::AtomicU8,
    /// An incoming LAN link's place (`gate`), free again when the link goes.
    _place: Option<crate::gate::Place>,
}

/// Keys stay registered this long after a link is dropped, so the peer's closing packets during
/// QUIC's draining period are still opened, not held and dropped.
const UNREGISTER_DELAY: std::time::Duration = std::time::Duration::from_secs(5);

fn export(conn: &Connection, label: &[u8], ctx: &[u8]) -> Result<SecretBytes<32>, LinkError> {
    let mut out = [0u8; 32];
    conn.export_keying_material(&mut out, label, ctx).map_err(|_| LinkError::Tls("exporter".into()))?;
    Ok(SecretBytes::from_array(out))
}

impl QuicLink {
    pub(crate) fn keep(&mut self, place: crate::gate::Place) {
        self._place = Some(place);
    }

    fn establish(conn: Connection, is_client: bool, table: Arc<MaskTable>) -> Result<Self, LinkError> {
        let peer = conn
            .peer_identity()
            .and_then(|a| a.downcast::<Vec<CertificateDer<'static>>>().ok())
            .and_then(|v| v.first().and_then(|c| node_id_from_spki(c.as_ref())))
            .ok_or(LinkError::PeerKey)?;
        let (mine, theirs) = if is_client { (&b"c2s"[..], &b"s2c"[..]) } else { (&b"s2c"[..], &b"c2s"[..]) };
        let mask_tx = export(&conn, EXPORT_MASK, mine)?;
        let mask_rx = export(&conn, EXPORT_MASK, theirs)?;
        let frame_tx = export(&conn, EXPORT_FRAME, mine)?;
        let frame_rx = export(&conn, EXPORT_FRAME, theirs)?;
        let link_secret = export(&conn, EXPORT_SECRET, b"")?;
        let mask_handle = table.register(conn.remote_address(), mask_tx, mask_rx);
        #[cfg(feature = "tap")]
        crate::tap::mark_established(conn.remote_address());
        Ok(Self {
            conn,
            streams: None,
            tx: Mutex::new(CounterAead::new(frame_tx)),
            rx: Mutex::new((CounterAead::new(frame_rx), 0)),
            peer,
            is_client,
            link_secret,
            mask_handle,
            table,
            local_close: std::sync::atomic::AtomicU8::new(u8::MAX),
            _place: None,
        })
    }

    /// M4 tier 5: opens an extra bidirectional stream (beside the frame stream). Its bytes are
    /// the caller's (a relayed circuit's datagrams); the link's frame encryption does not apply.
    pub async fn open_extra(&self) -> Result<(SendStream, RecvStream), LinkError> {
        self.conn.open_bi().await.map_err(|e| LinkError::Io(e.to_string()))
    }

    /// M4 tier 5: the next extra stream the peer opened (`None` when the connection is gone).
    pub async fn accept_extra(&self) -> Option<(SendStream, RecvStream)> {
        self.conn.accept_bi().await.ok()
    }

    pub fn peer(&self) -> &NodeId {
        &self.peer
    }

    pub fn remote(&self) -> SocketAddr {
        self.conn.remote_address()
    }

    /// The router's `link_secret` (M2 §3.6). Exposed only to the node, never logged.
    /// Datagrams to this link's peer address are masked with this link's key from now on (see
    /// `MaskTable::prefer`); the link manager calls it when it reports the link up.
    pub fn prefer_mask(&self) {
        self.table.prefer(self.mask_handle);
    }

    pub fn link_secret(&self) -> [u8; 32] {
        *self.link_secret.expose_secret()
    }

    /// Keeps QUIC's buffer of unacknowledged data near the congestion window (M4 latency pass,
    /// stand-in 2026-12-03; provisional for orch). Without it every frame handed to the link went
    /// straight into QUIC's buffer, so a control message queued behind whatever was written before
    /// it: after a link came up its first burst of bundles (about 50 KB) took up to 1.5 s to drain
    /// at a 280 ms round trip, and a relayed circuit's set-up waited behind it. With the window
    /// fitted the backlog waits in the link writer, where urgent frames go first. The window stays
    /// above the congestion window, so the path is still kept full.
    pub fn fit_send_window(&self) {
        let cwnd = self.conn.stats().path.cwnd;
        self.conn.set_send_window(cwnd.saturating_add(SEND_WINDOW_MARGIN).max(SEND_WINDOW_MIN));
    }

    pub fn rtt_ms(&self) -> u32 {
        self.conn.rtt().as_millis() as u32
    }

    /// Seals and sends one M-frame plaintext (`FRAME_M_PLAIN` bytes).
    pub async fn send_plain(&self, plain: &[u8]) -> Result<(), LinkError> {
        if plain.len() != FRAME_M_PLAIN {
            return Err(LinkError::Frame);
        }
        let buf = {
            let mut tx = self.tx.lock().unwrap_or_else(|p| p.into_inner());
            crate::frames::seal_frame(&mut tx, plain).ok_or(LinkError::Frame)?
        };
        let Some((s, _)) = &self.streams else { return Err(LinkError::Frame) };
        s.lock().await.write_all(&buf).await.map_err(|_| self.closed())
    }

    /// Receives and opens the next frame; returns its plaintext.
    pub async fn recv_plain(&self) -> Result<Box<[u8; FRAME_M_PLAIN]>, LinkError> {
        let Some((_, r)) = &self.streams else { return Err(LinkError::Frame) };
        let mut buf = [0u8; FRAME_M];
        if r.lock().await.read_exact(&mut buf).await.is_err() {
            // the peer finished the stream (graceful retire) or the connection ended: report the
            // connection's close reason once it is known
            let e = tokio::time::timeout(std::time::Duration::from_secs(3), self.conn.closed()).await.ok();
            return Err(LinkError::Closed(self.reason_of(e).or_else(|| self.reason_of(self.conn.close_reason()))));
        }
        let mut rx = self.rx.lock().unwrap_or_else(|p| p.into_inner());
        let (aead, n) = &mut *rx;
        match crate::frames::open_frame(aead, n, &buf) {
            Some(plain) => Ok(plain),
            None => {
                drop(rx);
                self.close(CloseReason::FrameError);
                Err(LinkError::Frame)
            }
        }
    }

    fn reason_of(&self, e: Option<quinn::ConnectionError>) -> Option<CloseReason> {
        match e {
            Some(quinn::ConnectionError::ApplicationClosed(a)) => CloseReason::from_code(a.error_code.into_inner()),
            Some(quinn::ConnectionError::LocallyClosed) => CloseReason::from_code(u64::from(self.local_close.load(std::sync::atomic::Ordering::SeqCst))),
            _ => None,
        }
    }

    fn closed(&self) -> LinkError {
        LinkError::Closed(self.reason_of(self.conn.close_reason()))
    }

    /// Flushes and finishes the frame stream, waits (at most 2 s) for the peer to read it, then
    /// closes with `reason`.
    pub async fn finish_and_close(&self, reason: CloseReason) {
        if let Some((s, _)) = &self.streams {
            let mut s = s.lock().await;
            if s.finish().is_ok() {
                let _ = tokio::time::timeout(std::time::Duration::from_secs(2), s.stopped()).await;
            }
        }
        self.close(reason);
    }

    pub fn close(&self, reason: CloseReason) {
        let _ = self.local_close.compare_exchange(u8::MAX, reason as u8, std::sync::atomic::Ordering::SeqCst, std::sync::atomic::Ordering::SeqCst);
        self.conn.close((reason as u32).into(), b"");
    }

    /// Resolves when the connection is closed, with the reason.
    pub async fn closed_reason(&self) -> Option<CloseReason> {
        let e = self.conn.closed().await;
        self.reason_of(Some(e))
    }
}

impl Drop for QuicLink {
    fn drop(&mut self) {
        let (table, handle) = (self.table.clone(), self.mask_handle);
        match tokio::runtime::Handle::try_current() {
            Ok(h) => {
                h.spawn(async move {
                    tokio::time::sleep(UNREGISTER_DELAY).await;
                    table.unregister(handle);
                });
            }
            Err(_) => table.unregister(handle),
        }
    }
}
