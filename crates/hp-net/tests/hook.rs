//! M4 spec §9.3: QUIC (M3 masked envelope, PQ TLS) on the DHT's own socket through `HookSocket`:
//! a handshake and 10 000 frames in order, while the same sockets keep serving the DHT.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hp_crypto::test_rng::TestRng;
use hp_link::{NodeIdentity, QuicNode};
use hp_net::HookSocket;
use hp_wire::consts::FRAME_M_PLAIN;
use n0_mainline::Dht;

async fn node(i: u64) -> (Dht, Arc<QuicNode>, SocketAddr) {
    // server mode so the node answers KRPC queries (checked at the end)
    let dht = Dht::builder().no_bootstrap().port(0).mode(n0_mainline::Mode::Server).build().expect("dht");
    let port = dht.info().await.expect("info").local_addr().port();
    let local = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port));
    let sock = HookSocket::install(&dht, local, |_, _| false).await.expect("hook");
    let mut rng = TestRng::seeded(i);
    let id = NodeIdentity::generate(i as u32, 0, &hp_link::tls::provider(), &mut rng).expect("identity");
    let q = Arc::new(QuicNode::with_socket(id, sock, hp_link::tls::provider()).expect("quic"));
    (dht, q, local)
}

/// A valid Flow frame carrying `i` (as the `hp-link` tests do).
fn frame(i: u32) -> [u8; FRAME_M_PLAIN] {
    let pt = hp_wire::Frame::Flow(i.to_be_bytes().to_vec()).encode(hp_wire::FrameSize::M).unwrap();
    pt.try_into().unwrap()
}

fn decode(p: &[u8]) -> Option<u32> {
    match hp_wire::Frame::decode(hp_wire::FrameSize::M, p).ok()? {
        hp_wire::Frame::Flow(b) if b.len() == 4 => Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]])),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn quic_runs_on_the_dht_socket() {
    let (da, qa, _) = node(1).await;
    let (db, qb, addr_b) = node(2).await;
    let n = 10_000u32;
    let server = {
        let qb = qb.clone();
        tokio::spawn(async move {
            let link = qb.accept().await.expect("incoming").expect("handshake");
            let mut next = 0u32;
            while next < n {
                let p = link.recv_plain().await.expect("frame");
                let Some(i) = decode(&p[..]) else { continue };
                assert_eq!(i, next, "in order");
                next += 1;
            }
            next
        })
    };
    let t = Instant::now();
    let link = qa.connect(addr_b).await.expect("connect over the DHT socket");
    let hs = t.elapsed();
    for i in 0..n {
        link.send_plain(&frame(i)).await.expect("send");
    }
    let got = tokio::time::timeout(Duration::from_secs(120), server).await.expect("in time").expect("server");
    eprintln!("handshake {hs:?}; {got} frames in {:?}", t.elapsed());
    assert_eq!(got, n);
    // the DHT on the same socket still answers KRPC: a raw `ping` gets a response
    let a_port = da.info().await.unwrap().local_addr().port();
    let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut m = b"d1:ad2:id20:".to_vec();
    m.extend_from_slice(&[0x41; 20]);
    m.extend_from_slice(b"e1:q4:ping1:t2:hp1:y1:qe");
    s.send_to(&m, SocketAddrV4::new(Ipv4Addr::LOCALHOST, a_port)).unwrap();
    let mut buf = [0u8; 1500];
    let (len, _) = s.recv_from(&mut buf).expect("KRPC answer on the shared socket");
    assert!(buf[..len].windows(3).any(|w| w == b"1:r"), "a KRPC response");
    drop(db);
}
