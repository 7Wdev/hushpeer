//! hp-link integration tests on loopback (M3 spec §10.1, §10.3): links, the tap, the TLS rules.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::Duration;

use hp_crypto::test_rng::TestRng;
use hp_link::envelope::{mask, public_key, unmask};
use hp_link::{tap, CloseReason, LinkEvent, LinkManager, ManagerConfig, NodeIdentity, QuicNode};
use hp_wire::consts::{FRAME_M_PLAIN, QUIC_DATAGRAM_LEN};
use tokio::sync::mpsc::UnboundedReceiver;

// The tap is process-global: tests that read it run one at a time.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn cfg() -> ManagerConfig {
    let mut c = ManagerConfig::lan(Vec::new());
    c.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
    c.discovery = false;
    c.rotation = Duration::from_secs(3600);
    c
}

fn frame(i: u32, side: u8) -> Box<[u8; FRAME_M_PLAIN]> {
    // a Flow frame whose body carries (side, i); any valid frame plaintext would do
    let mut body = vec![side];
    body.extend_from_slice(&i.to_be_bytes());
    let pt = hp_wire::Frame::Flow(body).encode(hp_wire::FrameSize::M).unwrap();
    Box::new(pt.try_into().unwrap())
}

fn decode(p: &[u8]) -> Option<(u8, u32)> {
    match hp_wire::Frame::decode(hp_wire::FrameSize::M, p).ok()? {
        hp_wire::Frame::Flow(b) if b.len() >= 5 => Some((b[0], u32::from_be_bytes([b[1], b[2], b[3], b[4]]))),
        _ => None,
    }
}

async fn next_up(rx: &mut UnboundedReceiver<LinkEvent>) -> u64 {
    loop {
        match tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.expect("timeout waiting for Up").expect("closed") {
            LinkEvent::Up { id, .. } => return id,
            _ => continue,
        }
    }
}

/// The two ends of a link agree on which of them opened it (M4 §15.15: their roles in a binding).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_end_of_a_link_dialed_it_and_the_other_did_not() {
    let _g = SERIAL.lock().await;
    let (a, mut ae) = LinkManager::start(cfg(), Box::new(TestRng::seeded(21)), 0).unwrap();
    let (b, mut be) = LinkManager::start(cfg(), Box::new(TestRng::seeded(22)), 0).unwrap();
    a.add_peer(b.local_addrs()[0]);
    let mut ends = Vec::new();
    for rx in [&mut ae, &mut be] {
        while let Some(e) = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.expect("timeout waiting for Up") {
            if let LinkEvent::Up { link_secret, dialed, .. } = e {
                ends.push((link_secret, dialed));
                break;
            }
        }
    }
    assert_eq!(ends.len(), 2);
    assert_eq!(ends[0].0, ends[1].0, "one link");
    assert_eq!((ends[0].1, ends[1].1), (true, false), "A dialed, B accepted");
    a.shutdown();
    b.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn link_up_frames_in_order_and_one_size() {
    let _g = SERIAL.lock().await;
    tap::clear();
    let (a, mut ae) = LinkManager::start(cfg(), Box::new(TestRng::seeded(1)), 0).unwrap();
    let (b, mut be) = LinkManager::start(cfg(), Box::new(TestRng::seeded(2)), 0).unwrap();
    a.add_peer(b.local_addrs()[0]);
    let ida = next_up(&mut ae).await;
    let idb = next_up(&mut be).await;
    const N: u32 = 300;
    for i in 0..N {
        a.send(ida, frame(i, 1));
        b.send(idb, frame(i, 2));
    }
    for (rx, side) in [(&mut be, 1u8), (&mut ae, 2u8)] {
        let mut next = 0;
        while next < N {
            match tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.unwrap().unwrap() {
                LinkEvent::Frame { plain, .. } => {
                    if let Some((s, i)) = decode(&plain[..]) {
                        assert_eq!((s, i), (side, next), "in order");
                        next += 1;
                    }
                }
                LinkEvent::Down { .. } => panic!("link went down"),
                _ => {}
            }
        }
    }
    a.shutdown();
    b.shutdown();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let recs = tap::take();
    assert!(recs.len() > 2 * N as usize, "{} datagrams", recs.len());
    let other: Vec<usize> = recs.iter().map(|r| r.size).filter(|s| *s != QUIC_DATAGRAM_LEN).collect();
    assert!(other.is_empty(), "sizes other than 1252: {other:?}");
}

/// M5a §6.1: frames sent low arrive whole and in their own order, and never hold up the others: a
/// frame sent after hundreds of them arrives before most. The sender hears once they are gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn low_frames_go_behind_the_others_and_the_sender_hears_when_they_are_gone() {
    let _g = SERIAL.lock().await;
    let (a, mut ae) = LinkManager::start(cfg(), Box::new(TestRng::seeded(3)), 0).unwrap();
    let (b, mut be) = LinkManager::start(cfg(), Box::new(TestRng::seeded(4)), 0).unwrap();
    a.add_peer(b.local_addrs()[0]);
    let id = next_up(&mut ae).await;
    next_up(&mut be).await;
    const N: u32 = 2_000;
    a.send_low(id, (0..N).map(|i| *frame(i, 9)).collect());
    for i in 0..5 {
        a.send(id, frame(i, 1));
    }
    let (mut low, mut others, mut before) = (0, 0, 0);
    while low < N || others < 5 {
        match tokio::time::timeout(Duration::from_secs(10), be.recv()).await.expect("timeout").expect("closed") {
            LinkEvent::Frame { plain, .. } => match decode(&plain[..]) {
                Some((9, i)) => {
                    assert_eq!(i, low, "in order");
                    low += 1;
                }
                Some((1, i)) => {
                    assert_eq!(i, others);
                    others += 1;
                    before = low;
                }
                _ => {}
            },
            LinkEvent::Down { .. } => panic!("link went down"),
            _ => {}
        }
    }
    eprintln!("{before} of {N} low frames came before the last of the others");
    assert!(before < N / 2, "the others did not wait for the low ones: {before} of {N} came first");
    let mut heard = 0;
    while let Ok(Some(e)) = tokio::time::timeout(Duration::from_millis(500), ae.recv()).await {
        if let LinkEvent::LowSent { id: l } = e {
            assert_eq!(l, id);
            heard += 1;
        }
    }
    assert_eq!(heard, 1, "once");
    a.shutdown();
    b.shutdown();
}

/// `LinkEvent::Up` says which side dialed (M5a: N's `Hello` goes only on a link N dialed).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn up_says_which_side_dialed() {
    let _g = SERIAL.lock().await;
    let (a, mut ae) = LinkManager::start(cfg(), Box::new(TestRng::seeded(21)), 0).unwrap();
    let (b, mut be) = LinkManager::start(cfg(), Box::new(TestRng::seeded(22)), 0).unwrap();
    a.add_peer(b.local_addrs()[0]);
    for (rx, want) in [(&mut ae, true), (&mut be, false)] {
        loop {
            if let LinkEvent::Up { dialed, .. } = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.expect("timeout waiting for Up").expect("closed") {
                assert_eq!(dialed, want);
                break;
            }
        }
    }
    a.shutdown();
    b.shutdown();
}

/// H1 (§10.3): the masked length bytes and the pad-region bytes are uniform; chi-square per byte
/// position over 256 bins, p > 0.001 (critical value 330.5 for 255 degrees of freedom).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn masked_bytes_are_uniform() {
    let _g = SERIAL.lock().await;
    tap::clear();
    let (a, mut ae) = LinkManager::start(cfg(), Box::new(TestRng::seeded(3)), 0).unwrap();
    let (b, mut be) = LinkManager::start(cfg(), Box::new(TestRng::seeded(4)), 0).unwrap();
    a.add_peer(b.local_addrs()[0]);
    let ida = next_up(&mut ae).await;
    let _ = next_up(&mut be).await;
    // a mix: bursts (data + ACK-only packets) and single frames (short ACKs), 120 of them, and more on
    // a machine that makes fewer datagrams of them: the test below needs 10 000
    let end = tokio::time::Instant::now() + Duration::from_secs(60);
    for round in 0u32.. {
        if round >= 120 && (tap::sent() >= 10_100 || tokio::time::Instant::now() > end) {
            break;
        }
        for i in 0..(if round % 2 == 0 { 400 } else { 3 }) {
            a.send(ida, frame(i, 1));
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    a.shutdown();
    b.shutdown();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let recs: Vec<_> = tap::take().into_iter().filter(|r| r.out).collect();
    // skip each side's first 8 sent datagrams (handshake, public mask)
    let marks = tap::marks();
    assert!(!marks.is_empty());
    let post: Vec<_> = recs.iter().skip(16).collect();
    assert!(post.len() >= 10_000, "only {} datagrams", post.len());
    let chi = |vals: &mut dyn Iterator<Item = u8>| {
        let mut bins = [0u64; 256];
        let mut n = 0u64;
        for v in vals {
            bins[v as usize] += 1;
            n += 1;
        }
        let e = n as f64 / 256.0;
        bins.iter().map(|&o| (o as f64 - e).powi(2) / e).sum::<f64>()
    };
    let mut worst = 0f64;
    for pos in 0..2 {
        let x = chi(&mut post.iter().map(|r| r.mlen[pos]));
        worst = worst.max(x);
        assert!(x < 330.5, "mlen byte {pos}: chi2 {x:.1}");
    }
    for pos in 0..16 {
        let x = chi(&mut post.iter().map(|r| r.tail[pos]));
        worst = worst.max(x);
        assert!(x < 330.5, "tail byte {pos}: chi2 {x:.1}");
    }
    eprintln!("uniformity: {} datagrams, worst chi2 {worst:.1} (critical 330.5)", post.len());
    // independence of the masked length from the true length: contingency of the length class
    // (< 64 B, e.g. ACK-only; 64..200; ≥ 200) against the top 4 bits of mlen; 30 degrees of
    // freedom, critical value 59.7 at p = 0.001
    let mut table = [[0f64; 16]; 3];
    for r in &post {
        let l = r.inner.unwrap();
        let class = if l < 64 { 0 } else if l < 200 { 1 } else { 2 };
        table[class][(r.mlen[0] >> 4) as usize] += 1.0;
    }
    let n: f64 = table.iter().flatten().sum();
    let rows: Vec<f64> = table.iter().map(|r| r.iter().sum()).collect();
    let cols: Vec<f64> = (0..16).map(|c| table.iter().map(|r| r[c]).sum()).collect();
    let mut x2 = 0.0;
    let mut df_rows = 0;
    for (i, r) in table.iter().enumerate() {
        if rows[i] == 0.0 {
            continue;
        }
        df_rows += 1;
        for c in 0..16 {
            let e = rows[i] * cols[c] / n;
            if e > 0.0 {
                x2 += (r[c] - e).powi(2) / e;
            }
        }
    }
    eprintln!("independence: length classes {:?}, chi2 {x2:.1} with {} df", rows, (df_rows - 1) * 15);
    assert!(df_rows >= 2, "need at least two length classes");
    assert!(x2 < 59.7, "masked length depends on the true length: chi2 {x2:.1}");
}

/// H1 / V3: no datagram is lost at the key switch in 200 fresh loss-free connections.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_loss_at_the_switch() {
    let _g = SERIAL.lock().await;
    let mut rng = TestRng::seeded(5);
    let server = Arc::new(QuicNode::bind(NodeIdentity::generate(0, 0, &hp_link::tls::provider(), &mut rng).unwrap(), "127.0.0.1:0".parse().unwrap()).unwrap());
    let addr = server.local_addr().unwrap();
    let s2 = server.clone();
    tokio::spawn(async move {
        while let Some(inc) = s2.incoming().await {
            let table = s2.table();
            tokio::spawn(async move {
                if let Ok(l) = QuicNode::complete(table, inc).await {
                    while let Ok(p) = l.recv_plain().await {
                        if l.send_plain(&p[..]).await.is_err() {
                            break;
                        }
                    }
                }
            });
        }
    });
    let mut dropped = 0;
    let mut held = 0;
    let mut released = 0;
    for i in 0..200u32 {
        let client = QuicNode::bind(NodeIdentity::generate(i + 1, 0, &hp_link::tls::provider(), &mut rng).unwrap(), "127.0.0.1:0".parse().unwrap()).unwrap();
        let link = client.connect(addr).await.unwrap();
        for k in 0..5 {
            link.send_plain(&frame(k, 1)[..]).await.unwrap();
        }
        // the keep-alive frame plus 5 echoes
        let mut got = 0;
        while got < 5 {
            let p = tokio::time::timeout(Duration::from_secs(5), link.recv_plain()).await.unwrap().unwrap();
            if decode(&p[..]).is_some() {
                got += 1;
            }
        }
        link.close(CloseReason::Done);
        let st = client.mask_table().stats();
        dropped += st.dropped_unopened + st.public_after_grace;
        held += st.held;
        released += st.released_from_hold;
        client.wait_idle().await;
    }
    let st = server.mask_table().stats();
    dropped += st.dropped_unopened + st.public_after_grace;
    held += st.held;
    released += st.released_from_hold;
    eprintln!("200 connections: held {held}, released from hold {released}, dropped {dropped} (unopened {}, public after grace {})", st.dropped_unopened, st.public_after_grace);
    assert_eq!(dropped, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn classical_only_peer_is_refused() {
    let _g = SERIAL.lock().await;
    let mut rng = TestRng::seeded(6);
    let server = QuicNode::bind(NodeIdentity::generate(0, 0, &hp_link::tls::provider(), &mut rng).unwrap(), "127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = server.local_addr().unwrap();
    let mut classical = rustls::crypto::aws_lc_rs::default_provider();
    classical.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519];
    classical.cipher_suites.retain(|s| s.version() == &rustls::version::TLS13);
    let classical = Arc::new(classical);
    let client = QuicNode::bind_with_provider(NodeIdentity::generate(1, 0, &classical, &mut rng).unwrap(), "127.0.0.1:0".parse().unwrap(), classical).unwrap();
    let acc = tokio::spawn(async move { server.accept().await.map(|r| r.is_ok()) });
    let r = client.connect(addr).await;
    assert!(r.is_err(), "a classical-only client must be refused");
    let e = format!("{:?}", r.err().unwrap());
    assert!(e.contains("NoKxGroupsInCommon") || e.contains("incompatible") || e.contains("handshake"), "{e}");
    assert_ne!(tokio::time::timeout(Duration::from_secs(5), acc).await.ok().and_then(|j| j.ok()).flatten(), Some(true));
}

/// K1: the ClientHello carries no `server_name` extension (type 0).
#[test]
fn client_hello_has_no_sni() {
    let mut rng = TestRng::seeded(7);
    let p = hp_link::tls::provider();
    let id = NodeIdentity::generate(0, 0, &p, &mut rng).unwrap();
    let cfg = Arc::new(hp_link::tls::client_crypto(&p, &id).unwrap());
    let name = rustls::pki_types::ServerName::IpAddress(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 22)).into());
    let mut conn = rustls::ClientConnection::new(cfg, name).unwrap();
    let mut out = Vec::new();
    conn.write_tls(&mut out).unwrap();
    // record (5) | handshake type 1, len (4) | version (2) | random (32) | session id | suites | compression | extensions
    assert_eq!(out[5], 1, "ClientHello");
    let mut i = 5 + 4 + 2 + 32;
    i += 1 + out[i] as usize;
    i += 2 + u16::from_be_bytes([out[i], out[i + 1]]) as usize;
    i += 1 + out[i] as usize;
    let end = i + 2 + u16::from_be_bytes([out[i], out[i + 1]]) as usize;
    i += 2;
    let mut types = Vec::new();
    while i + 4 <= end {
        let t = u16::from_be_bytes([out[i], out[i + 1]]);
        let l = u16::from_be_bytes([out[i + 2], out[i + 3]]) as usize;
        types.push(t);
        i += 4 + l;
    }
    assert!(!types.is_empty());
    assert!(!types.contains(&0), "server_name extension present: {types:?}");
    assert!(types.contains(&16), "ALPN present");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn simultaneous_dials_leave_one_link() {
    let _g = SERIAL.lock().await;
    let (a, mut ae) = LinkManager::start(cfg(), Box::new(TestRng::seeded(8)), 0).unwrap();
    let (b, mut be) = LinkManager::start(cfg(), Box::new(TestRng::seeded(9)), 0).unwrap();
    a.add_peer(b.local_addrs()[0]);
    b.add_peer(a.local_addrs()[0]);
    // the losing link may come up first; it is then retired like a rotated one and stays up for
    // the rotation overlap (5 s, `831dee1`), so the count is taken once that has passed
    tokio::time::sleep(Duration::from_secs(7)).await;
    let live = |rx: &mut UnboundedReceiver<LinkEvent>| {
        let mut live = std::collections::BTreeMap::new();
        while let Ok(e) = rx.try_recv() {
            match e {
                LinkEvent::Up { id, link_secret, .. } => {
                    live.insert(id, link_secret);
                }
                LinkEvent::Down { id, .. } => {
                    live.remove(&id);
                }
                _ => {}
            }
        }
        live.into_values().collect::<Vec<_>>()
    };
    let (la, lb) = (live(&mut ae), live(&mut be));
    assert_eq!(la.len(), 1, "one link left on A");
    assert_eq!(lb.len(), 1, "one link left on B");
    assert_eq!(la[0], lb[0], "both ends kept the same link");
    a.shutdown();
    b.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rotation_keeps_frames_flowing() {
    let _g = SERIAL.lock().await;
    let (a, mut ae) = LinkManager::start(cfg(), Box::new(TestRng::seeded(10)), 0).unwrap();
    let (b, mut be) = LinkManager::start(cfg(), Box::new(TestRng::seeded(11)), 0).unwrap();
    a.add_peer(b.local_addrs()[0]);
    let old = next_up(&mut ae).await;
    let _ = next_up(&mut be).await;
    a.rotate_now();
    // A: the new link comes up, then the old one goes down with ROTATED
    let mut new = None;
    let mut old_down = None;
    while new.is_none() || old_down.is_none() {
        match tokio::time::timeout(Duration::from_secs(10), ae.recv()).await.unwrap().unwrap() {
            LinkEvent::Up { id, .. } => {
                assert!(old_down.is_none(), "the old link must close only after the new one is up");
                new = Some(id);
            }
            LinkEvent::Down { id, reason } if id == old => old_down = Some(reason),
            _ => {}
        }
    }
    assert_eq!(old_down, Some(Some(CloseReason::Rotated)));
    let new = new.unwrap();
    for i in 0..50 {
        a.send(new, frame(i, 1));
    }
    let mut next = 0;
    while next < 50 {
        if let LinkEvent::Frame { plain, .. } = tokio::time::timeout(Duration::from_secs(10), be.recv()).await.unwrap().unwrap()
            && let Some((1, i)) = decode(&plain[..])
        {
            assert_eq!(i, next);
            next += 1;
        }
    }
    a.shutdown();
    b.shutdown();
}

/// Both sides rotate at the same moment: the link survives on new identities (no `Down` other than
/// ROTATED / DUPLICATE, frames keep flowing), and after the overlap exactly one link remains.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn simultaneous_rotation() {
    let _g = SERIAL.lock().await;
    let (a, mut ae) = LinkManager::start(cfg(), Box::new(TestRng::seeded(12)), 0).unwrap();
    let (b, mut be) = LinkManager::start(cfg(), Box::new(TestRng::seeded(13)), 0).unwrap();
    a.add_peer(b.local_addrs()[0]);
    let mut cur_a = next_up(&mut ae).await;
    let _ = next_up(&mut be).await;
    a.rotate_now();
    b.rotate_now();
    let mut live_a = std::collections::BTreeSet::from([cur_a]);
    let mut live_b = std::collections::BTreeSet::new();
    let mut next = 0u32;
    let mut sent = 0u32;
    let mut bad = Vec::new();
    let t0 = tokio::time::Instant::now();
    while t0.elapsed() < Duration::from_secs(12) {
        if sent < 400 && t0.elapsed() > Duration::from_millis(u64::from(sent) * 20) {
            a.send(cur_a, frame(sent, 1));
            sent += 1;
        }
        tokio::select! {
            Some(e) = ae.recv() => match e {
                LinkEvent::Up { id, .. } => { live_a.insert(id); cur_a = id; }
                LinkEvent::Down { id, reason } => {
                    live_a.remove(&id);
                    if !matches!(reason, Some(CloseReason::Rotated | CloseReason::Duplicate)) { bad.push(("a", reason)); }
                    if id == cur_a && let Some(&x) = live_a.iter().next_back() { cur_a = x; }
                }
                _ => {}
            },
            Some(e) = be.recv() => match e {
                LinkEvent::Up { id, .. } => { live_b.insert(id); }
                LinkEvent::Down { id, reason } => {
                    live_b.remove(&id);
                    if !matches!(reason, Some(CloseReason::Rotated | CloseReason::Duplicate)) { bad.push(("b", reason)); }
                }
                LinkEvent::Frame { plain, .. } => {
                    if let Some((1, i)) = decode(&plain[..]) && i >= next { next = i + 1; }
                }
                _ => {}
            },
            _ = tokio::time::sleep(Duration::from_millis(5)) => {}
        }
    }
    eprintln!("simultaneous rotation: received up to {next}/{sent}; live links a {} b {}; unexpected downs {bad:?}", live_a.len(), live_b.len());
    assert!(bad.is_empty(), "{bad:?}");
    assert_eq!(next, sent, "frames kept flowing");
    assert_eq!((live_a.len(), live_b.len()), (1, 1));
    a.shutdown();
    b.shutdown();
}

#[test]
fn envelope_vectors() {
    // golden vectors: three packet lengths under the public key and a fixed key
    let k = hp_crypto::SecretBytes::from_array([0x42; 32]);
    let mut out = [0u8; QUIC_DATAGRAM_LEN];
    let mut lines = Vec::new();
    for (name, key) in [("public", public_key()), ("fixed42", k)] {
        for l in [21usize, 600, 1250] {
            let p: Vec<u8> = (0..l).map(|i| (i * 7 + 3) as u8).collect();
            mask(&key, &p, &mut out).unwrap();
            assert_eq!(unmask(&key, &out), Some(l));
            let h = hp_crypto::hash(&out);
            lines.push(format!("{name} {l} {}", h.iter().map(|b| format!("{b:02x}")).collect::<String>()));
        }
    }
    let text = lines.join("\n");
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors/envelope.txt");
    if std::env::var_os("HP_WIRE_REGEN_VECTORS").is_some() {
        std::fs::create_dir_all(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors")).unwrap();
        std::fs::write(path, format!("{text}\n")).unwrap();
    }
    let stored = std::fs::read_to_string(path).expect("missing vectors; run with HP_WIRE_REGEN_VECTORS=1");
    assert_eq!(stored.trim_end(), text);
}

async fn up_kind(rx: &mut UnboundedReceiver<LinkEvent>) -> (u64, hp_link::LinkKind) {
    loop {
        match tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.expect("Up").expect("closed") {
            LinkEvent::Up { id, kind, .. } => return (id, kind),
            _ => continue,
        }
    }
}

/// M4 §15.15: the event of an internet link names the devices whose node key is at its other end, as
/// far as they were named before it came up; only those that are kept; and not on the end that knows
/// none.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_internet_links_event_says_whose_node_it_is() {
    async fn whose(rx: &mut UnboundedReceiver<LinkEvent>) -> Vec<hp_link::DeviceKey> {
        loop {
            if let LinkEvent::Up { whose, .. } = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.expect("Up").expect("closed") {
                return whose;
            }
        }
    }
    let _g = SERIAL.lock().await;
    let (a, mut ae) = LinkManager::start(cfg(), Box::new(TestRng::seeded(31)), 0).unwrap();
    let mut rng = TestRng::seeded(33);
    let dev = |i: u8| ([i; 32], [i; 16]);
    let mut seen = Vec::new();
    for round in 0..3 {
        let (b, mut be) = LinkManager::start(cfg(), Box::new(TestRng::seeded(40 + round)), 0).unwrap();
        // A has the lower key, so no hold for a crossing dial is in the way
        let (ia, ib) = loop {
            let mut id = || NodeIdentity::generate(0, 0, &hp_link::tls::provider(), &mut rng).unwrap();
            let (x, y) = (id(), id());
            if x.instance() < y.instance() {
                break (x, y);
            }
        };
        let na = QuicNode::bind(ia, "127.0.0.1:0".parse().unwrap()).unwrap();
        let nb = Arc::new(QuicNode::bind(ib, "127.0.0.1:0".parse().unwrap()).unwrap());
        let (addr_b, ka, kb) = (nb.local_addr().unwrap(), *na.identity.node_id(), *nb.identity.node_id());
        // two claim that node, a third has another one, and the first moved there from elsewhere
        a.name_node(dev(1), [9; 32]);
        for (d, node) in [(1, kb), (2, kb), (3, [8; 32])] {
            a.name_node(dev(d), node);
        }
        match round {
            0 => {}
            1 => a.keep_names(vec![dev(2), dev(3)]),
            _ => a.name_node(dev(1), [7; 32]),
        }
        let acc = {
            let nb = nb.clone();
            tokio::spawn(async move { nb.accept().await.expect("incoming").expect("handshake") })
        };
        let la = na.connect(addr_b).await.unwrap();
        a.attach(la, hp_link::LinkKind::Internet, ka);
        b.attach(acc.await.unwrap(), hp_link::LinkKind::Internet, kb);
        seen.push(whose(&mut ae).await);
        assert_eq!(whose(&mut be).await, vec![], "nobody was named there");
        b.shutdown();
    }
    assert_eq!(seen, vec![vec![dev(1), dev(2)], vec![dev(2)], vec![dev(2)]]);
    a.shutdown();
}

/// M4 §2.3: a connection made outside the manager (an internet endpoint) is attached; both
/// managers report it as `Internet`, frames flow both ways, and a LAN rotation leaves it alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn attached_internet_link_carries_frames_and_survives_rotation() {
    let _g = SERIAL.lock().await;
    let (a, mut ae) = LinkManager::start(cfg(), Box::new(TestRng::seeded(11)), 0).unwrap();
    let (b, mut be) = LinkManager::start(cfg(), Box::new(TestRng::seeded(12)), 0).unwrap();
    let mut rng = TestRng::seeded(13);
    let ia = NodeIdentity::generate(0, 0, &hp_link::tls::provider(), &mut rng).unwrap();
    let ib = NodeIdentity::generate(0, 0, &hp_link::tls::provider(), &mut rng).unwrap();
    let na = QuicNode::bind(ia, "127.0.0.1:0".parse().unwrap()).unwrap();
    let nb = Arc::new(QuicNode::bind(ib, "127.0.0.1:0".parse().unwrap()).unwrap());
    let addr_b = nb.local_addr().unwrap();
    let acc = {
        let nb = nb.clone();
        tokio::spawn(async move { nb.accept().await.expect("incoming").expect("handshake") })
    };
    let (ka, kb) = (*na.identity.node_id(), *nb.identity.node_id());
    let la = na.connect(addr_b).await.unwrap();
    let lb = acc.await.unwrap();
    a.attach(la, hp_link::LinkKind::Internet, ka);
    b.attach(lb, hp_link::LinkKind::Internet, kb);
    let (ida, ka) = up_kind(&mut ae).await;
    let (idb, kb) = up_kind(&mut be).await;
    assert_eq!((ka, kb), (hp_link::LinkKind::Internet, hp_link::LinkKind::Internet));
    // a LAN rotation on A must not re-home or retire the attached link
    a.rotate_now();
    const N: u32 = 200;
    for i in 0..N {
        a.send(ida, frame(i, 1));
        b.send(idb, frame(i, 2));
    }
    for (rx, side) in [(&mut be, 1u8), (&mut ae, 2u8)] {
        let mut next = 0;
        while next < N {
            match tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.unwrap().unwrap() {
                LinkEvent::Frame { plain, .. } => {
                    if let Some((s, i)) = decode(&plain[..]) {
                        assert_eq!((s, i), (side, next), "in order");
                        next += 1;
                    }
                }
                LinkEvent::Down { .. } => panic!("the attached link went down"),
                _ => {}
            }
        }
    }
    // still up well past the rotation overlap (5 s)
    tokio::time::sleep(Duration::from_secs(6)).await;
    a.send(ida, frame(N, 1));
    loop {
        match tokio::time::timeout(Duration::from_secs(10), be.recv()).await.unwrap().unwrap() {
            LinkEvent::Frame { plain, .. } if decode(&plain[..]) == Some((1, N)) => break,
            LinkEvent::Down { .. } => panic!("the attached link went down after the rotation"),
            _ => {}
        }
    }
    a.shutdown();
    b.shutdown();
}

/// M4 latency pass: two internet endpoints dial each other at the same moment and attach every
/// connection they get, both directions. Each manager reports exactly one link (no replacement),
/// both report the same connection (the same link secret), and it carries frames. Repeated with
/// fresh identities, so both instance orders occur.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn crossing_internet_dials_leave_the_same_single_link_on_both_ends() {
    let _g = SERIAL.lock().await;
    for round in 0..6u64 {
        let (a, mut ae) = LinkManager::start(cfg(), Box::new(TestRng::seeded(100 + round)), 0).unwrap();
        let (b, mut be) = LinkManager::start(cfg(), Box::new(TestRng::seeded(200 + round)), 0).unwrap();
        let mut rng = TestRng::seeded(300 + round);
        let ia = NodeIdentity::generate(0, 0, &hp_link::tls::provider(), &mut rng).unwrap();
        let ib = NodeIdentity::generate(0, 0, &hp_link::tls::provider(), &mut rng).unwrap();
        let na = Arc::new(QuicNode::bind(ia, "127.0.0.1:0".parse().unwrap()).unwrap());
        let nb = Arc::new(QuicNode::bind(ib, "127.0.0.1:0".parse().unwrap()).unwrap());
        let (addr_a, addr_b) = (na.local_addr().unwrap(), nb.local_addr().unwrap());
        let (ka, kb) = (*na.identity.node_id(), *nb.identity.node_id());
        let acc_a = { let na = na.clone(); tokio::spawn(async move { na.accept().await.expect("incoming").expect("handshake") }) };
        let acc_b = { let nb = nb.clone(); tokio::spawn(async move { nb.accept().await.expect("incoming").expect("handshake") }) };
        let (out_a, out_b) = tokio::join!(na.connect(addr_b), nb.connect(addr_a));
        let (in_a, in_b) = (acc_a.await.unwrap(), acc_b.await.unwrap());
        // each side attaches its outbound and its inbound connection, in either order
        if round % 2 == 0 {
            a.attach(out_a.unwrap(), hp_link::LinkKind::Internet, ka);
            b.attach(in_b, hp_link::LinkKind::Internet, kb);
            a.attach(in_a, hp_link::LinkKind::Internet, ka);
            b.attach(out_b.unwrap(), hp_link::LinkKind::Internet, kb);
        } else {
            b.attach(out_b.unwrap(), hp_link::LinkKind::Internet, kb);
            a.attach(in_a, hp_link::LinkKind::Internet, ka);
            b.attach(in_b, hp_link::LinkKind::Internet, kb);
            a.attach(out_a.unwrap(), hp_link::LinkKind::Internet, ka);
        }
        let mut ups = [Vec::new(), Vec::new()];
        let end = tokio::time::Instant::now() + Duration::from_secs(3);
        for (i, rx) in [&mut ae, &mut be].into_iter().enumerate() {
            while let Ok(Some(e)) = tokio::time::timeout_at(end, rx.recv()).await {
                if let LinkEvent::Up { id, link_secret, .. } = e {
                    ups[i].push((id, link_secret));
                }
            }
        }
        assert_eq!(ups[0].len(), 1, "round {round}: one link reported by A, got {:?}", ups[0].len());
        assert_eq!(ups[1].len(), 1, "round {round}: one link reported by B, got {:?}", ups[1].len());
        assert_eq!(ups[0][0].1, ups[1][0].1, "round {round}: both ends kept the same connection");
        a.send(ups[0][0].0, frame(1, 1));
        let got = loop {
            match tokio::time::timeout(Duration::from_secs(5), be.recv()).await.expect("frame").expect("open") {
                LinkEvent::Frame { plain, .. } => break decode(&plain[..]),
                _ => continue,
            }
        };
        assert_eq!(got, Some((1, 1)), "round {round}: the kept link carries frames");
        a.shutdown();
        b.shutdown();
    }
}

/// M4 §15.16: one side dials the other twice and both connections complete (a knock dial starts
/// one every 500 ms). The two ends attach them in opposite orders, or in the same order; both
/// must end with the same one, the one the dialer kept, and it must carry frames (`DUP_HOLD`). Before, each end kept
/// the first it saw and closed the other, so with opposite orders neither end had a link.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_dials_from_one_side_leave_the_same_link_on_both_ends_whatever_the_order() {
    let _g = SERIAL.lock().await;
    for round in 0..6u64 {
        let (a, mut ae) = LinkManager::start(cfg(), Box::new(TestRng::seeded(500 + round)), 0).unwrap();
        let (b, mut be) = LinkManager::start(cfg(), Box::new(TestRng::seeded(600 + round)), 0).unwrap();
        let mut rng = TestRng::seeded(700 + round);
        let ia = NodeIdentity::generate(0, 0, &hp_link::tls::provider(), &mut rng).unwrap();
        let ib = NodeIdentity::generate(0, 0, &hp_link::tls::provider(), &mut rng).unwrap();
        let na = Arc::new(QuicNode::bind(ia, "127.0.0.1:0".parse().unwrap()).unwrap());
        let nb = Arc::new(QuicNode::bind(ib, "127.0.0.1:0".parse().unwrap()).unwrap());
        let addr_b = nb.local_addr().unwrap();
        let (ka, kb) = (*na.identity.node_id(), *nb.identity.node_id());
        let acc = {
            let nb = nb.clone();
            tokio::spawn(async move {
                let x = nb.accept().await.expect("incoming").expect("handshake");
                let y = nb.accept().await.expect("incoming").expect("handshake");
                (x, y)
            })
        };
        let (o1, o2) = tokio::join!(na.connect(addr_b), na.connect(addr_b));
        let (o1, o2) = (o1.unwrap(), o2.unwrap());
        let (x, y) = acc.await.unwrap();
        // B's side of each of A's connections, by the link secret both ends share
        let (i1, i2) = if x.link_secret() == o1.link_secret() { (x, y) } else { (y, x) };
        assert_eq!(i2.link_secret(), o2.link_secret());
        a.attach(o1, hp_link::LinkKind::Internet, ka);
        a.attach(o2, hp_link::LinkKind::Internet, ka);
        if round % 2 == 0 {
            b.attach(i2, hp_link::LinkKind::Internet, kb);
            b.attach(i1, hp_link::LinkKind::Internet, kb);
        } else {
            b.attach(i1, hp_link::LinkKind::Internet, kb);
            b.attach(i2, hp_link::LinkKind::Internet, kb);
        }
        // past the hold and the retirement overlap of a replaced link
        let end = tokio::time::Instant::now() + Duration::from_secs(7);
        let mut live = [Vec::new(), Vec::new()];
        for (i, rx) in [&mut ae, &mut be].into_iter().enumerate() {
            while let Ok(Some(e)) = tokio::time::timeout_at(end, rx.recv()).await {
                match e {
                    LinkEvent::Up { id, link_secret, .. } => live[i].push((id, link_secret)),
                    LinkEvent::Down { id, .. } => live[i].retain(|(x, _)| *x != id),
                    _ => {}
                }
            }
        }
        assert_eq!(live[0].len(), 1, "round {round}: one live link at A");
        assert_eq!(live[1].len(), 1, "round {round}: one live link at B");
        assert_eq!(live[0][0].1, live[1][0].1, "round {round}: both ends kept the same connection");
        a.send(live[0][0].0, frame(1, 1));
        let got = loop {
            match tokio::time::timeout(Duration::from_secs(5), be.recv()).await.expect("frame").expect("open") {
                LinkEvent::Frame { plain, .. } => break decode(&plain[..]),
                _ => continue,
            }
        };
        assert_eq!(got, Some((1, 1)), "round {round}: the kept link carries frames");
        a.shutdown();
        b.shutdown();
    }
}

/// A peer that comes back from the same address while this side still holds the old link's keys
/// (a restarted device behind the same NAT mapping, or one that died without closing) links again
/// at once (M4 latency pass, spec §15.13). Before, once the public mask's grace had passed, its
/// Initials were refused and this side answered under the old link's key, until the old link's
/// keys were unregistered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_peer_back_from_the_same_address_links_while_the_old_link_is_registered() {
    let _g = SERIAL.lock().await;
    let mut rng = TestRng::seeded(41);
    let ident = |rng: &mut TestRng| NodeIdentity::generate(0, 0, &hp_link::tls::provider(), rng).unwrap();
    let server = Arc::new(QuicNode::bind(ident(&mut rng), "127.0.0.1:0".parse().unwrap()).unwrap());
    let saddr = server.local_addr().unwrap();
    let (ltx, mut lrx) = tokio::sync::mpsc::unbounded_channel();
    {
        let s = server.clone();
        tokio::spawn(async move {
            while let Some(r) = s.accept().await {
                if let Ok(l) = r {
                    let _ = ltx.send(l);
                }
            }
        });
    }
    let first = QuicNode::bind(ident(&mut rng), "127.0.0.1:0".parse().unwrap()).unwrap();
    let caddr = first.local_addr().unwrap();
    let c1 = first.connect(saddr).await.expect("first link");
    let s1 = tokio::time::timeout(Duration::from_secs(5), lrx.recv()).await.expect("accepted").expect("open");
    // past the public mask's grace for this address (keyed datagrams flowed: the keep-alive frame)
    tokio::time::sleep(hp_wire::consts::MASK_PUBLIC_GRACE + Duration::from_secs(1)).await;
    // the first client goes away; the server keeps its link (and its keys) for now
    drop(c1);
    first.close(CloseReason::Done);
    first.wait_idle().await;
    drop(first);
    let second = {
        let end = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            match QuicNode::bind(ident(&mut rng), caddr) {
                Ok(n) => break n,
                Err(e) if tokio::time::Instant::now() < end => {
                    let _ = e;
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(e) => panic!("rebind the first client's port: {e:?}"),
            }
        }
    };
    assert_eq!(second.local_addr().unwrap(), caddr);
    let c2 = tokio::time::timeout(Duration::from_secs(3), second.connect(saddr)).await.expect("the second client links within 3 s").expect("second link");
    let s2 = tokio::time::timeout(Duration::from_secs(3), lrx.recv()).await.expect("the server accepts within 3 s").expect("open");
    assert_eq!(s2.peer(), second.identity.node_id());
    assert_eq!(c2.link_secret(), s2.link_secret(), "one connection");
    drop(s1);
}

/// M5a §2.2 (the owners, 2026-12-22): while a device link is under way the LAN identity is held,
/// whatever its age; the release changes it at once, and `current_addrs`, asked after the
/// release, answers with the new endpoint. After that it changes on time again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_held_identity_does_not_rotate_until_its_release() {
    let _g = SERIAL.lock().await;
    let mut c = cfg();
    c.rotation = Duration::from_millis(500);
    let (a, _ae) = LinkManager::start(c, Box::new(TestRng::seeded(71)), 0).unwrap();
    let ask = |h: &hp_link::ManagerHandle| {
        let h = h.clone();
        tokio::task::spawn_blocking(move || h.current_addrs().expect("the manager answers"))
    };
    a.hold_rotation();
    let held = ask(&a).await.unwrap();
    assert_eq!(held.len(), 1);
    tokio::time::sleep(Duration::from_millis(1_800)).await;
    assert_eq!(a.local_addrs(), held, "it rotated while held");
    // released and held again at once: one change, and the answer is the new endpoint
    a.release_rotation();
    a.hold_rotation();
    let next = ask(&a).await.unwrap();
    assert_ne!(next, held, "the release did not change it");
    tokio::time::sleep(Duration::from_millis(1_800)).await;
    assert_eq!(a.local_addrs(), next, "it rotated while held again");
    a.release_rotation();
    let third = ask(&a).await.unwrap();
    assert_ne!(third, next);
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert_ne!(a.local_addrs(), third, "released: it changes on time again");
    a.shutdown();
}

/// A release without a hold changes nothing, and a manager that has stopped gives no answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_release_without_a_hold_does_nothing() {
    let _g = SERIAL.lock().await;
    let (a, mut ae) = LinkManager::start(cfg(), Box::new(TestRng::seeded(72)), 0).unwrap();
    let before = a.local_addrs();
    a.release_rotation();
    let h = a.clone();
    assert_eq!(tokio::task::spawn_blocking(move || h.current_addrs()).await.unwrap(), Some(before));
    a.shutdown();
    while ae.recv().await.is_some() {}
    assert_eq!(tokio::task::spawn_blocking(move || a.current_addrs()).await.unwrap(), None);
}

/// The Stand-in, issue #1, 8105373358: a stranger on the same network opened links as fast as it liked, and
/// each brought a few frames that cost this device a try. One address has 16 links at once now. The links
/// that are here stay, this device's own dials go through, and a place is free again when a link ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stranger_gets_no_more_than_its_places() {
    let _g = SERIAL.lock().await;
    let (a, mut rx) = LinkManager::start(cfg(), Box::new(TestRng::seeded(51)), 0).unwrap();
    let saddr = a.local_addrs()[0];
    let mut rng = TestRng::seeded(52);
    let mut strangers = Vec::new();
    let mut up = 0;
    for _ in 0..40 {
        let ident = NodeIdentity::generate(0, 0, &hp_link::tls::provider(), &mut rng).unwrap();
        let n = QuicNode::bind(ident, "127.0.0.1:0".parse().unwrap()).unwrap();
        let l = tokio::time::timeout(Duration::from_secs(5), n.connect(saddr)).await;
        up += usize::from(matches!(l, Ok(Ok(_))));
        strangers.push((n, l));
    }
    assert_eq!(up, 16, "links of one address");
    for _ in 0..16 {
        next_up(&mut rx).await;
    }
    // they all go, and a peer that was refused gets in when it comes back
    strangers.clear();
    let end = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let ident = NodeIdentity::generate(0, 0, &hp_link::tls::provider(), &mut rng).unwrap();
        let n = QuicNode::bind(ident, "127.0.0.1:0".parse().unwrap()).unwrap();
        if matches!(tokio::time::timeout(Duration::from_secs(5), n.connect(saddr)).await, Ok(Ok(_))) {
            break;
        }
        assert!(tokio::time::Instant::now() < end, "no place came free");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// From the Stand-in's review of `gate.rs` (issue #1, 8106368005): the opening packets of 64 handshakes, from four addresses of 127/8, and never
/// another packet (whoever writes made-up sender addresses needs not even have them). How long does a
/// device with its own address wait for a link then?
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn handshakes_that_never_go_on_keep_nobody_out() {
    half_open(0).await;
}

/// The same from a host that has the addresses, so it can answer a Retry: it gets A's first packet.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nor_do_those_of_a_host_that_has_the_addresses() {
    half_open(1).await;
}

async fn half_open(answers: usize) {
    let _g = SERIAL.lock().await;
    let (a, _rx) = LinkManager::start(cfg(), Box::new(TestRng::seeded(61)), 0).unwrap();
    let saddr = a.local_addrs()[0];
    let mut rng = TestRng::seeded(62);
    let honest = async |rng: &mut TestRng| {
        let t = tokio::time::Instant::now();
        let mut tries = 0;
        loop {
            tries += 1;
            let ident = NodeIdentity::generate(0, 0, &hp_link::tls::provider(), rng).unwrap();
            let n = QuicNode::bind(ident, "127.0.0.99:0".parse().unwrap()).unwrap();
            if matches!(tokio::time::timeout(Duration::from_secs(5), n.connect(saddr)).await, Ok(Ok(_))) || t.elapsed() > Duration::from_secs(30) {
                return (t.elapsed(), tries);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    };
    assert!(honest(&mut rng).await.0 < Duration::from_secs(2), "control");
    let mut keep = Vec::new();
    for i in 0..64u8 {
        let out = tokio::net::UdpSocket::bind((Ipv4Addr::new(127, 0, 0, 10 + i / 16), 0)).await.unwrap();
        let inn = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let at = inn.local_addr().unwrap();
        // from the stranger to A; of what A answers, the first `answers` packets go back
        keep.push(tokio::spawn(async move {
            let (mut b, mut c, mut left, mut from) = ([0u8; 2048], [0u8; 2048], answers, None);
            loop {
                tokio::select! {
                    Ok((n, f)) = inn.recv_from(&mut b) => {
                        from = Some(f);
                        let _ = out.send_to(&b[..n], saddr).await;
                    }
                    Ok((n, _)) = out.recv_from(&mut c), if left > 0 => {
                        left -= 1;
                        if let Some(f) = from {
                            let _ = inn.send_to(&c[..n], f).await;
                        }
                    }
                    else => break,
                }
            }
        }));
        let ident = NodeIdentity::generate(0, 0, &hp_link::tls::provider(), &mut rng).unwrap();
        let n = QuicNode::bind(ident, "127.0.0.1:0".parse().unwrap()).unwrap();
        keep.push(tokio::spawn(async move {
            let _ = n.connect(at).await;
        }));
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let busy = honest(&mut rng).await;
    keep.iter().for_each(|k| k.abort());
    a.shutdown();
    assert!(busy.0 < Duration::from_secs(2), "shut out for {:?}", busy.0);
}

/// The Stand-in, issue #1, 8106368005: whoever announces many instances is dialed once for each. The links
/// that come of it are no more for one address than those that it could open itself, and a real peer is still
/// found among a thousand made-up announcements.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn who_announces_many_devices_gets_no_more_links_than_its_places() {
    let _g = SERIAL.lock().await;
    let mut rng = TestRng::seeded(72);
    let (a, mut rx) = LinkManager::start(cfg(), Box::new(TestRng::seeded(71)), 0).unwrap();
    // real nodes of one stranger, each announced
    let mut nodes = Vec::new();
    for _ in 0..40 {
        let ident = NodeIdentity::generate(0, 0, &hp_link::tls::provider(), &mut rng).unwrap();
        let name = hp_link::identity::instance_name(ident.node_id());
        let n = Arc::new(QuicNode::bind(ident, "127.0.0.1:0".parse().unwrap()).unwrap());
        a.announced(name, n.local_addr().unwrap());
        let n2 = n.clone();
        nodes.push(tokio::spawn(async move {
            let mut links = Vec::new();
            while let Some(l) = n2.accept().await {
                links.push(l);
            }
        }));
    }
    let mut up = 0;
    let end = tokio::time::Instant::now() + Duration::from_secs(12);
    while let Ok(Some(e)) = tokio::time::timeout_at(end, rx.recv()).await {
        up += usize::from(matches!(e, LinkEvent::Up { .. }));
    }
    assert_eq!(up, 16, "links to one address");
    // a thousand made-up ones at other addresses, then a real one at its own
    for i in 0..1_000u32 {
        let mut id = [0u8; 32];
        id[..4].copy_from_slice(&i.to_be_bytes());
        a.announced(hp_link::identity::instance_name(&id), format!("127.1.{}.{}:9", i / 250, i % 250 + 1).parse().unwrap());
    }
    let ident = NodeIdentity::generate(0, 0, &hp_link::tls::provider(), &mut rng).unwrap();
    let name = hp_link::identity::instance_name(ident.node_id());
    let real = QuicNode::bind(ident, "127.0.0.77:0".parse().unwrap()).unwrap();
    let addr = real.local_addr().unwrap();
    let found = tokio::spawn(async move { real.accept().await.is_some_and(|l| l.is_ok()) });
    let end = tokio::time::Instant::now() + Duration::from_secs(60);
    while !found.is_finished() {
        assert!(tokio::time::Instant::now() < end, "the real one is not found");
        // it is announced again and again, as mDNS does
        a.announced(name.clone(), addr);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert!(found.await.unwrap());
    nodes.iter().for_each(|n| n.abort());
    a.shutdown();
}

/// The Stand-in's finding on issue #1 (8129323754): what waits for a link is counted, so that whoever
/// answers a peer can stop. The peer here reads nothing at first. Each frame counts until it is
/// written; what goes to a link that is gone doesn't count.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn waiting_frames_count_until_they_are_written() {
    let _g = SERIAL.lock().await;
    for urgent in [true, false] {
        count(urgent).await;
    }
}

async fn count(urgent: bool) {
    let (a, mut ae) = LinkManager::start(cfg(), Box::new(TestRng::seeded(31)), 0).unwrap();
    let mut rng = TestRng::seeded(32);
    let ia = NodeIdentity::generate(0, 0, &hp_link::tls::provider(), &mut rng).unwrap();
    let ib = NodeIdentity::generate(0, 0, &hp_link::tls::provider(), &mut rng).unwrap();
    let na = QuicNode::bind(ia, "127.0.0.1:0".parse().unwrap()).unwrap();
    let nb = Arc::new(QuicNode::bind(ib, "127.0.0.1:0".parse().unwrap()).unwrap());
    let addr_b = nb.local_addr().unwrap();
    let acc = {
        let nb = nb.clone();
        tokio::spawn(async move { nb.accept().await.expect("incoming").expect("handshake") })
    };
    let ka = *na.identity.node_id();
    let la = na.connect(addr_b).await.unwrap();
    let peer = acc.await.unwrap();
    a.attach(la, hp_link::LinkKind::Internet, ka);
    let (id, _) = up_kind(&mut ae).await;
    let send = |id, f| if urgent { a.send_urgent(id, f) } else { a.send(id, f) };
    let waits = |id| {
        let (this, other) = if urgent { (a.urgent_waiting(id), a.waiting(id)) } else { (a.waiting(id), a.urgent_waiting(id)) };
        assert_eq!(other, 0);
        this
    };
    // more than the windows of a link take
    const N: u32 = 6_000;
    for i in 0..N {
        send(id, frame(i, 1));
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    let waiting = waits(id);
    assert!(waiting > 0 && waiting < N as usize, "{waiting}");
    let mut next = 0;
    while next < N {
        let p = tokio::time::timeout(Duration::from_secs(10), peer.recv_plain()).await.unwrap().unwrap();
        // (the manager's own frames, too)
        if let Some(f) = decode(&p[..]) {
            assert_eq!(f, (1, next));
            next += 1;
        }
    }
    let none = async |id: u64| {
        for _ in 0..200 {
            if waits(id) == 0 {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    };
    assert!(none(id).await, "all are written");
    // the link goes while frames wait, and more are sent after
    for i in 0..N {
        send(id, frame(i, 1));
    }
    a.close(id);
    for i in 0..100 {
        send(id, frame(i, 1));
        send(id + 1, frame(i, 1));
    }
    assert!(none(id).await && none(id + 1).await, "nothing waits for a link that is gone");
    a.shutdown();
}

/// §2.6, §3.2: an announcement is anybody's word. If another node than the one that was announced
/// answers at the address, there's no link, and it's told why.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_node_that_answers_in_anothers_name_gets_no_link() {
    let _g = SERIAL.lock().await;
    let mut rng = TestRng::seeded(82);
    let (a, mut rx) = LinkManager::start(cfg(), Box::new(TestRng::seeded(81)), 0).unwrap();
    let mut node = || {
        let ident = NodeIdentity::generate(0, 0, &hp_link::tls::provider(), &mut rng).unwrap();
        let name = hp_link::identity::instance_name(ident.node_id());
        (name, QuicNode::bind(ident, "127.0.0.1:0".parse().unwrap()).unwrap())
    };
    let ((victim, _off), (own, n)) = (node(), node());
    let addr = n.local_addr().unwrap();
    let wait = Duration::from_secs(20);
    a.announced(victim, addr);
    // the refusal can come before this end has the link
    match tokio::time::timeout(wait, n.accept()).await.expect("dialed").unwrap() {
        Ok(l) => assert_eq!(tokio::time::timeout(wait, l.closed_reason()).await.expect("closed"), Some(CloseReason::NameMismatch)),
        Err(e) => assert!(format!("{e:?}").contains(&format!("closed by peer: {}", CloseReason::NameMismatch as u32)), "{e:?}"),
    }
    let end = tokio::time::Instant::now() + Duration::from_millis(500);
    while let Ok(Some(e)) = tokio::time::timeout_at(end, rx.recv()).await {
        assert!(!matches!(e, LinkEvent::Up { .. }), "it is reported");
    }
    // control: under its own name it is linked
    a.announced(own, addr);
    let up = async {
        loop {
            tokio::select! {
                l = n.accept() => drop(l),
                e = rx.recv() => if matches!(e, Some(LinkEvent::Up { .. })) { return },
            }
        }
    };
    tokio::time::timeout(wait, up).await.expect("control: a link");
    a.shutdown();
}
