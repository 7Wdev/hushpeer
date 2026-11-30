//! Spike S6 (docs/briefs/M3-link-node-api.md, step 0): quinn + rustls/aws-lc-rs between the PC
//! and the phone over the LAN.
//!
//! - TLS 1.3, key exchange X25519MLKEM768 only, RFC 7250 raw Ed25519 public keys on both ends.
//! - A tap on the UDP socket records every datagram's size, direction and time.
//! - Fixed-size modes: `plain` (quinn defaults), `pad` (quinn `pad_to_mtu`, fixed MTU, no GSO),
//!   `env` (every UDP payload wrapped as `len u16 ‖ packet ‖ zeros` to one size, handshake included).
//! - mDNS-SD announce and browse.
//!
//! Throw-away code: unwraps are fine here.

use std::fmt;
use std::io::{self, IoSliceMut};
use std::net::{SocketAddr, UdpSocket as StdUdp};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, Endpoint, EndpointConfig, TokioRuntime, UdpPoller};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, SupportedKxGroup};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, SubjectPublicKeyInfoDer, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::sign::CertifiedKey;
use rustls::{DigitallySignedStruct, DistinguishedName, NamedGroup, SignatureScheme};

// ------------------------------------------------------------------------------------ tap

#[derive(Clone, Copy)]
struct Rec {
    t_us: u64,
    out: bool,
    size: u32,
}

static T0: OnceLock<Instant> = OnceLock::new();
static TAP: Mutex<Vec<Rec>> = Mutex::new(Vec::new());
/// Records before this index belong to the handshake phase (set when the connection is up).
static HS_MARK: AtomicU64 = AtomicU64::new(u64::MAX);
/// Test aid: drop this many per mille of outgoing datagrams after the handshake (provokes loss
/// probes and retransmissions).
static DROP_PM: AtomicU64 = AtomicU64::new(0);
fn dropping() -> bool {
    let pm = DROP_PM.load(Ordering::Relaxed);
    pm > 0 && HS_MARK.load(Ordering::Relaxed) != u64::MAX && rand::random::<u64>() % 1000 < pm
}

fn now_us() -> u64 {
    T0.get_or_init(Instant::now).elapsed().as_micros() as u64
}
fn tap(out: bool, size: usize) {
    TAP.lock().unwrap().push(Rec { t_us: now_us(), out, size: size as u32 });
}
fn mark_handshake_done() {
    let n = TAP.lock().unwrap().len() as u64;
    HS_MARK.store(n, Ordering::SeqCst);
}
fn tap_summary(label: &str) {
    let v = TAP.lock().unwrap().clone();
    let mark = HS_MARK.load(Ordering::SeqCst).min(v.len() as u64) as usize;
    for (phase, recs) in [("handshake", &v[..mark]), ("after handshake", &v[mark..])] {
        for out in [true, false] {
            let mut hist: std::collections::BTreeMap<u32, u64> = Default::default();
            for r in recs.iter().filter(|r| r.out == out) {
                *hist.entry(r.size).or_default() += 1;
            }
            let n: u64 = hist.values().sum();
            let top: Vec<String> = hist.iter().rev().take(12).map(|(s, c)| format!("{s}B×{c}")).collect();
            println!(
                "TAP {label} {phase} {}: {} datagrams, {} distinct sizes [{}{}]",
                if out { "sent" } else { "recv" },
                n,
                hist.len(),
                top.join(" "),
                if hist.len() > 12 { " …" } else { "" }
            );
        }
    }
    let _ = v.last().map(|r| r.t_us);
}

// ------------------------------------------------------------------------------------ sockets

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Plain,
    Pad,
    Env,
    /// `pad` without `pad_to_mtu` (isolates the padding flag).
    FixedMtu,
}

/// Envelope size for `env`: every UDP payload, handshake included.
const ENV: usize = 1252;
/// QUIC MTU (max UDP payload quinn uses) in `pad` and `env` modes.
const MTU_PAD: u16 = 1252;
const MTU_ENV: u16 = (ENV - 2) as u16;

/// Wraps quinn's own socket and records sizes (modes plain and pad).
#[derive(Debug)]
struct TapSocket(Arc<dyn AsyncUdpSocket>);

impl AsyncUdpSocket for TapSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.0.clone().create_io_poller()
    }
    fn try_send(&self, t: &Transmit) -> io::Result<()> {
        if dropping() {
            return Ok(());
        }
        let r = self.0.try_send(t);
        if r.is_ok() {
            match t.segment_size {
                Some(s) => {
                    let mut left = t.contents.len();
                    while left > 0 {
                        let k = left.min(s);
                        tap(true, k);
                        left -= k;
                    }
                }
                None => tap(true, t.contents.len()),
            }
        }
        r
    }
    fn poll_recv(&self, cx: &mut Context, bufs: &mut [IoSliceMut<'_>], meta: &mut [RecvMeta]) -> Poll<io::Result<usize>> {
        let r = self.0.poll_recv(cx, bufs, meta);
        if let Poll::Ready(Ok(n)) = &r {
            for m in &meta[..*n] {
                let mut left = m.len;
                while left > 0 {
                    let k = left.min(m.stride);
                    tap(false, k);
                    left -= k;
                }
            }
        }
        r
    }
    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.local_addr()
    }
    fn max_transmit_segments(&self) -> usize {
        self.0.max_transmit_segments()
    }
    fn max_receive_segments(&self) -> usize {
        self.0.max_receive_segments()
    }
    fn may_fragment(&self) -> bool {
        self.0.may_fragment()
    }
}

/// Mode env: a plain tokio socket, one datagram per call, every payload padded to `ENV`.
struct EnvSocket(tokio::net::UdpSocket);

impl fmt::Debug for EnvSocket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EnvSocket")
    }
}

struct EnvPoller(Arc<EnvSocket>);
impl fmt::Debug for EnvPoller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EnvPoller")
    }
}
impl UdpPoller for EnvPoller {
    fn poll_writable(self: Pin<&mut Self>, cx: &mut Context) -> Poll<io::Result<()>> {
        self.0 .0.poll_send_ready(cx)
    }
}

impl AsyncUdpSocket for EnvSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(EnvPoller(self))
    }
    fn try_send(&self, t: &Transmit) -> io::Result<()> {
        let seg = t.segment_size.unwrap_or(t.contents.len());
        for chunk in t.contents.chunks(seg.max(1)) {
            assert!(chunk.len() <= ENV - 2, "QUIC packet {} > envelope", chunk.len());
            if dropping() {
                continue;
            }
            let mut b = [0u8; ENV];
            b[..2].copy_from_slice(&(chunk.len() as u16).to_be_bytes());
            b[2..2 + chunk.len()].copy_from_slice(chunk);
            self.0.try_send_to(&b, t.destination)?;
            tap(true, ENV);
        }
        Ok(())
    }
    fn poll_recv(&self, cx: &mut Context, bufs: &mut [IoSliceMut<'_>], meta: &mut [RecvMeta]) -> Poll<io::Result<usize>> {
        loop {
            let mut raw = [0u8; 2048];
            let mut rb = tokio::io::ReadBuf::new(&mut raw);
            let from = match self.0.poll_recv_from(cx, &mut rb) {
                Poll::Ready(Ok(a)) => a,
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Pending => return Poll::Pending,
            };
            let got = rb.filled();
            tap(false, got.len());
            if got.len() != ENV {
                continue; // not ours: drop
            }
            let n = u16::from_be_bytes([got[0], got[1]]) as usize;
            if n == 0 || n > ENV - 2 || bufs[0].len() < n {
                continue;
            }
            bufs[0][..n].copy_from_slice(&got[2..2 + n]);
            let mut m = RecvMeta::default();
            m.addr = from;
            m.len = n;
            m.stride = n;
            m.ecn = None;
            m.dst_ip = None;
            meta[0] = m;
            return Poll::Ready(Ok(1));
        }
    }
    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.local_addr()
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

fn make_endpoint(mode: Mode, bind: SocketAddr, server: Option<quinn::ServerConfig>) -> Endpoint {
    let std = StdUdp::bind(bind).unwrap();
    std.set_nonblocking(true).unwrap();
    let sock: Arc<dyn AsyncUdpSocket> = match mode {
        Mode::Env => Arc::new(EnvSocket(tokio::net::UdpSocket::from_std(std).unwrap())),
        _ => {
            let inner = quinn::Runtime::wrap_udp_socket(&TokioRuntime, std).unwrap();
            Arc::new(TapSocket(inner))
        }
    };
    Endpoint::new_with_abstract_socket(EndpointConfig::default(), server, sock, Arc::new(TokioRuntime)).unwrap()
}

fn transport(mode: Mode) -> Arc<quinn::TransportConfig> {
    let mut t = quinn::TransportConfig::default();
    t.max_idle_timeout(Some(Duration::from_secs(30).try_into().unwrap()));
    t.keep_alive_interval(Some(Duration::from_secs(5)));
    t.datagram_receive_buffer_size(Some(8 << 20));
    t.datagram_send_buffer_size(8 << 20);
    match mode {
        Mode::Plain => {}
        Mode::Pad => {
            t.initial_mtu(MTU_PAD);
            t.min_mtu(MTU_PAD);
            t.mtu_discovery_config(None);
            t.pad_to_mtu(true);
            t.enable_segmentation_offload(false);
        }
        Mode::FixedMtu => {
            t.initial_mtu(MTU_PAD);
            t.min_mtu(MTU_PAD);
            t.mtu_discovery_config(None);
            t.enable_segmentation_offload(false);
        }
        Mode::Env => {
            t.initial_mtu(MTU_ENV);
            t.min_mtu(MTU_ENV);
            t.mtu_discovery_config(None);
            t.enable_segmentation_offload(false);
        }
    }
    Arc::new(t)
}

// ------------------------------------------------------------------------------------ TLS

/// Records which key-exchange group is actually used.
#[derive(Debug)]
struct LoggedKx(&'static dyn SupportedKxGroup);
static KX_USED: Mutex<Vec<String>> = Mutex::new(Vec::new());

impl SupportedKxGroup for LoggedKx {
    fn start(&self) -> Result<Box<dyn rustls::crypto::ActiveKeyExchange>, rustls::Error> {
        KX_USED.lock().unwrap().push(format!("{:?} (client share)", self.0.name()));
        self.0.start()
    }
    fn start_and_complete(&self, peer: &[u8]) -> Result<rustls::crypto::CompletedKeyExchange, rustls::Error> {
        KX_USED.lock().unwrap().push(format!("{:?} (server, peer share {} B)", self.0.name(), peer.len()));
        self.0.start_and_complete(peer)
    }
    fn name(&self) -> NamedGroup {
        self.0.name()
    }
    fn fips(&self) -> bool {
        self.0.fips()
    }
}

static PQ: LoggedKx = LoggedKx(rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768);
static CLASSIC: LoggedKx = LoggedKx(rustls::crypto::aws_lc_rs::kx_group::X25519);

fn provider(classical_only: bool) -> Arc<CryptoProvider> {
    let mut p = rustls::crypto::aws_lc_rs::default_provider();
    p.kx_groups = vec![if classical_only { &CLASSIC } else { &PQ }];
    p.cipher_suites.retain(|s| s.version() == &rustls::version::TLS13);
    Arc::new(p)
}

/// A fresh Ed25519 key, as PKCS#8 v1 (RFC 8410) from a 32-byte seed, and its SPKI.
fn identity(p: &CryptoProvider) -> (Arc<CertifiedKey>, Vec<u8>) {
    let seed: [u8; 32] = rand::random();
    let mut der = vec![0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20];
    der.extend_from_slice(&seed);
    let key = p.key_provider.load_private_key(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(der))).unwrap();
    let spki = key.public_key().unwrap().to_vec();
    (Arc::new(CertifiedKey::new(vec![CertificateDer::from(spki.clone())], key)), spki)
}

static PEER_KEY: Mutex<Option<Vec<u8>>> = Mutex::new(None);

#[derive(Debug)]
struct RawVerifier(Arc<CryptoProvider>);

impl RawVerifier {
    fn check(&self, msg: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        *PEER_KEY.lock().unwrap() = Some(cert.to_vec());
        rustls::crypto::verify_tls13_signature_with_raw_key(msg, &SubjectPublicKeyInfoDer::from(cert.as_ref()), dss, &self.0.signature_verification_algorithms)
    }
}

impl ServerCertVerifier for RawVerifier {
    fn verify_server_cert(&self, _e: &CertificateDer<'_>, _i: &[CertificateDer<'_>], _n: &ServerName<'_>, _o: &[u8], _t: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        // Hushpeer authenticates the node key above TLS; the spike accepts any key and prints it.
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, _m: &[u8], _c: &CertificateDer<'_>, _d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.2".into()))
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.check(m, c, d)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }
    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

impl ClientCertVerifier for RawVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }
    fn verify_client_cert(&self, _e: &CertificateDer<'_>, _i: &[CertificateDer<'_>], _t: UnixTime) -> Result<ClientCertVerified, rustls::Error> {
        Ok(ClientCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, _m: &[u8], _c: &CertificateDer<'_>, _d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.2".into()))
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.check(m, c, d)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }
    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

const ALPN: &[u8] = b"hushpeer-s6";

fn server_config(mode: Mode) -> (quinn::ServerConfig, Vec<u8>) {
    let p = provider(false);
    let (ck, spki) = identity(&p);
    let mut tls = rustls::ServerConfig::builder_with_provider(p.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_client_cert_verifier(Arc::new(RawVerifier(p.clone())))
        .with_cert_resolver(Arc::new(rustls::server::AlwaysResolvesServerRawPublicKeys::new(ck)));
    tls.alpn_protocols = vec![ALPN.to_vec()];
    tls.max_early_data_size = 0;
    let q = quinn::crypto::rustls::QuicServerConfig::try_from(tls).unwrap();
    let mut sc = quinn::ServerConfig::with_crypto(Arc::new(q));
    sc.transport_config(transport(mode));
    (sc, spki)
}

fn client_config(mode: Mode, classical_only: bool) -> (quinn::ClientConfig, Vec<u8>) {
    let p = provider(classical_only);
    let (ck, spki) = identity(&p);
    let mut tls = rustls::ClientConfig::builder_with_provider(p.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(RawVerifier(p.clone())))
        .with_client_cert_resolver(Arc::new(rustls::client::AlwaysResolvesClientRawPublicKeys::new(ck)));
    tls.alpn_protocols = vec![ALPN.to_vec()];
    let q = quinn::crypto::rustls::QuicClientConfig::try_from(tls).unwrap();
    let mut cc = quinn::ClientConfig::new(Arc::new(q));
    cc.transport_config(transport(mode));
    (cc, spki)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// ------------------------------------------------------------------------------------ app
//
// One M frame = 1024 B, carried in one QUIC DATAGRAM frame. Byte 0 of a frame: 1 = ping (echo it),
// 2 = bulk (count it), 3 = report request (reply with the count in bytes 1..9).

const FRAME: usize = 1024;

async fn serve(mode: Mode, port: u16) {
    let (sc, spki) = server_config(mode);
    let ep = make_endpoint(mode, SocketAddr::from(([0, 0, 0, 0], port)), Some(sc));
    println!("SERVER mode {mode:?} listening on {} key {}", ep.local_addr().unwrap(), hex(&spki));
    while let Some(inc) = ep.accept().await {
        tokio::spawn(async move {
            let Ok(conn) = inc.await else {
                println!("SERVER handshake failed");
                return;
            };
            mark_handshake_done();
            println!(
                "SERVER connection from {} kx {:?} peer key {}",
                conn.remote_address(),
                KX_USED.lock().unwrap(),
                PEER_KEY.lock().unwrap().as_deref().map(hex).unwrap_or_default()
            );
            let bulk = Arc::new(AtomicU64::new(0));
            // streams: echo
            let c2 = conn.clone();
            tokio::spawn(async move {
                while let Ok((mut s, mut r)) = c2.accept_bi().await {
                    tokio::spawn(async move {
                        let mut buf = vec![0u8; FRAME];
                        while r.read_exact(&mut buf).await.is_ok() {
                            if buf[0] == 2 {
                                continue;
                            }
                            if s.write_all(&buf).await.is_err() {
                                break;
                            }
                        }
                    });
                }
            });
            loop {
                match conn.read_datagram().await {
                    Ok(d) => match d.first() {
                        Some(1) => {
                            let _ = conn.send_datagram(d);
                        }
                        Some(2) => {
                            bulk.fetch_add(1, Ordering::Relaxed);
                        }
                        Some(3) => {
                            let mut f = vec![0u8; FRAME];
                            f[0] = 3;
                            f[1..9].copy_from_slice(&bulk.swap(0, Ordering::Relaxed).to_be_bytes());
                            let _ = conn.send_datagram(f.into());
                        }
                        _ => {}
                    },
                    Err(e) => {
                        println!("SERVER connection closed: {e}");
                        break;
                    }
                }
            }
            tap_summary("server");
            TAP.lock().unwrap().clear();
            KX_USED.lock().unwrap().clear();
            HS_MARK.store(u64::MAX, Ordering::SeqCst);
        });
    }
}

fn pct(v: &mut [f64], q: f64) -> f64 {
    v.sort_by(f64::total_cmp);
    v[((v.len() as f64 * q) as usize).min(v.len() - 1)]
}

async fn client(mode: Mode, addr: SocketAddr, classical: bool, handshakes: usize, secs: u64) {
    let bind = if addr.is_ipv4() { SocketAddr::from(([0, 0, 0, 0], 0)) } else { "[::]:0".parse().unwrap() };
    // 1. handshake timing over fresh endpoints
    let mut hs = Vec::new();
    for _ in 0..handshakes {
        let ep = make_endpoint(mode, bind, None);
        let (cc, _) = client_config(mode, classical);
        let t = Instant::now();
        let r = ep.connect_with(cc, addr, "hushpeer").unwrap().await;
        match r {
            Ok(c) => {
                hs.push(t.elapsed().as_secs_f64() * 1e3);
                c.close(0u32.into(), b"");
                ep.wait_idle().await;
            }
            Err(e) => {
                println!("CLIENT handshake failed: {e}  kx tried {:?}", KX_USED.lock().unwrap());
                return;
            }
        }
    }
    if !hs.is_empty() {
        let n = hs.len();
        println!("CLIENT handshake ({n} fresh connections): median {:.2} ms, p95 {:.2} ms, min {:.2} ms", pct(&mut hs, 0.5), pct(&mut hs, 0.95), pct(&mut hs, 0.0));
    }
    // 2. the measured connection, with the tap from its first packet
    TAP.lock().unwrap().clear();
    KX_USED.lock().unwrap().clear();
    let ep = make_endpoint(mode, bind, None);
    let (cc, spki) = client_config(mode, classical);
    let conn = ep.connect_with(cc, addr, "hushpeer").unwrap().await.unwrap();
    mark_handshake_done();
    println!("CLIENT mode {mode:?} connected to {addr} kx {:?} own key {} server key {}", KX_USED.lock().unwrap(), hex(&spki), PEER_KEY.lock().unwrap().as_deref().map(hex).unwrap_or_default());
    println!("CLIENT max datagram size {:?}", conn.max_datagram_size());
    // RTT with 1024-B datagram pings
    let mut rtts = Vec::new();
    for i in 0..200u32 {
        let mut f = vec![0u8; FRAME];
        f[0] = 1;
        f[1..5].copy_from_slice(&i.to_be_bytes());
        let t = Instant::now();
        conn.send_datagram(f.into()).unwrap();
        loop {
            match tokio::time::timeout(Duration::from_secs(2), conn.read_datagram()).await {
                Ok(Ok(d)) if d[0] == 1 && d[1..5] == i.to_be_bytes() => {
                    rtts.push(t.elapsed().as_secs_f64() * 1e3);
                    break;
                }
                Ok(Ok(_)) => continue,
                _ => break,
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let lost = 200 - rtts.len();
    println!("CLIENT RTT (1024-B datagram echo, 200 pings, {lost} lost): median {:.2} ms, p95 {:.2} ms; quinn rtt estimate {:.2} ms", pct(&mut rtts, 0.5), pct(&mut rtts, 0.95), conn.rtt().as_secs_f64() * 1e3);
    // stream RTT
    let (mut s, mut r) = conn.open_bi().await.unwrap();
    let mut srt = Vec::new();
    for _ in 0..100 {
        let mut f = vec![0u8; FRAME];
        f[0] = 1;
        let t = Instant::now();
        s.write_all(&f).await.unwrap();
        r.read_exact(&mut f).await.unwrap();
        srt.push(t.elapsed().as_secs_f64() * 1e3);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    println!("CLIENT RTT (1024-B stream echo, 100): median {:.2} ms, p95 {:.2} ms", pct(&mut srt, 0.5), pct(&mut srt, 0.95));
    // 3. datagram throughput: as fast as the send buffer allows, for `secs`
    let t = Instant::now();
    let mut sent = 0u64;
    let mut f = vec![0u8; FRAME];
    f[0] = 2;
    let f: bytes::Bytes = f.into();
    while t.elapsed() < Duration::from_secs(secs) {
        match conn.send_datagram_wait(f.clone()).await {
            Ok(()) => sent += 1,
            Err(e) => {
                println!("send error {e}");
                break;
            }
        }
    }
    let el = t.elapsed().as_secs_f64();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut q = vec![0u8; FRAME];
    q[0] = 3;
    conn.send_datagram(q.into()).unwrap();
    let mut got = 0u64;
    while let Ok(Ok(d)) = tokio::time::timeout(Duration::from_secs(3), conn.read_datagram()).await {
        if d[0] == 3 {
            got = u64::from_be_bytes(d[1..9].try_into().unwrap());
            break;
        }
    }
    println!(
        "CLIENT datagram throughput: sent {sent} frames in {el:.1} s ({:.1} Mbit/s offered), received {got} ({:.1} Mbit/s goodput, {:.1}% loss)",
        sent as f64 * FRAME as f64 * 8.0 / el / 1e6,
        got as f64 * FRAME as f64 * 8.0 / el / 1e6,
        100.0 * (sent.saturating_sub(got)) as f64 / sent.max(1) as f64
    );
    // stream throughput: 1024-B frames on one stream, server discards (type 2)
    let (mut s2, _r2) = conn.open_bi().await.unwrap();
    let mut f = vec![0u8; FRAME];
    f[0] = 2;
    let t = Instant::now();
    let mut n = 0u64;
    while t.elapsed() < Duration::from_secs(secs) {
        s2.write_all(&f).await.unwrap();
        n += 1;
    }
    s2.finish().unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(5), s2.stopped()).await;
    let el = t.elapsed().as_secs_f64();
    println!("CLIENT stream throughput: {n} frames in {el:.1} s = {:.1} Mbit/s", n as f64 * FRAME as f64 * 8.0 / el / 1e6);
    let _ = (&mut s, &mut r);
    conn.close(0u32.into(), b"done");
    ep.wait_idle().await;
    tap_summary("client");
}

// ------------------------------------------------------------------------------------ mDNS

const SERVICE: &str = "_hushpeer-s6._udp.local.";

fn mdns_announce(port: u16, secs: u64) {
    let d = mdns_sd::ServiceDaemon::new().unwrap();
    let inst = format!("n{}", hex(&rand::random::<[u8; 8]>()));
    let host = format!("{inst}.local.");
    let info = mdns_sd::ServiceInfo::new(SERVICE, &inst, &host, "", port, None::<std::collections::HashMap<String, String>>).unwrap().enable_addr_auto();
    d.register(info).unwrap();
    println!("MDNS announced {inst}.{SERVICE} port {port} (addresses auto) for {secs} s");
    std::thread::sleep(Duration::from_secs(secs));
    let _ = d.shutdown();
}

fn mdns_browse(secs: u64) {
    let d = mdns_sd::ServiceDaemon::new().unwrap();
    let rx = d.browse(SERVICE).unwrap();
    let t = Instant::now();
    let mut found = 0;
    println!("MDNS browsing {SERVICE} for {secs} s");
    while t.elapsed() < Duration::from_secs(secs) {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(mdns_sd::ServiceEvent::ServiceResolved(i)) => {
                found += 1;
                println!("MDNS resolved {} at {:?} port {} after {:.2} s", i.get_fullname(), i.get_addresses(), i.get_port(), t.elapsed().as_secs_f64());
            }
            Ok(mdns_sd::ServiceEvent::ServiceFound(_, n)) => println!("MDNS found {n} after {:.2} s", t.elapsed().as_secs_f64()),
            Ok(_) | Err(_) => {}
        }
    }
    println!("MDNS browse done: {found} resolved");
    let _ = d.shutdown();
}

// ------------------------------------------------------------------------------------ main

fn arg(a: &[String], k: &str) -> Option<String> {
    a.iter().position(|x| x == k).and_then(|i| a.get(i + 1)).cloned()
}

fn main() {
    let _ = T0.set(Instant::now());
    if let Some(d) = arg(&std::env::args().collect::<Vec<_>>(), "--drop-permille") {
        DROP_PM.store(d.parse().unwrap(), Ordering::Relaxed);
    }
    let a: Vec<String> = std::env::args().collect();
    let mode = match arg(&a, "--mode").as_deref() {
        Some("pad") => Mode::Pad,
        Some("env") => Mode::Env,
        Some("fixed") => Mode::FixedMtu,
        _ => Mode::Plain,
    };
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    match a.get(1).map(String::as_str) {
        Some("server") => rt.block_on(serve(mode, arg(&a, "--port").and_then(|p| p.parse().ok()).unwrap_or(4433))),
        Some("client") => rt.block_on(client(
            mode,
            arg(&a, "--connect").unwrap().parse().unwrap(),
            a.iter().any(|x| x == "--classical-only"),
            arg(&a, "--handshakes").and_then(|p| p.parse().ok()).unwrap_or(20),
            arg(&a, "--secs").and_then(|p| p.parse().ok()).unwrap_or(5),
        )),
        Some("announce") => mdns_announce(arg(&a, "--port").and_then(|p| p.parse().ok()).unwrap_or(4433), arg(&a, "--secs").and_then(|p| p.parse().ok()).unwrap_or(30)),
        Some("browse") => mdns_browse(arg(&a, "--secs").and_then(|p| p.parse().ok()).unwrap_or(15)),
        _ => eprintln!("usage: quic-lan server|client|announce|browse [--mode plain|pad|env] [--port P] [--connect ip:port] [--classical-only] [--handshakes N] [--secs S]"),
    }
}
