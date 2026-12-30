//! An open fault (`docs/reports/spec-audit.md`, 1): one made-up DHT node, on the loopback, answers every lookup with
//! addresses of its choice. The product's own start, no simulator.
use std::net::UdpSocket;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;

use hp_crypto::SecretBytes;
use hp_net::node::{start, NetCmd, NetConfig, Own};

fn find<'a>(b: &'a [u8], k: &[u8]) -> Option<&'a [u8]> {
    b.windows(k.len()).position(|w| w == k).map(|i| &b[i + k.len()..])
}

/// `values`: the ports of 127.0.0.1 it names.
fn liar(ports: Vec<u16>, asked: Arc<AtomicUsize>) -> u16 {
    let s = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = s.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut b = [0u8; 2048];
        while let Ok((n, from)) = s.recv_from(&mut b) {
            let m = &b[..n];
            // the transaction id: 1:t<len>:<id>
            let Some(t) = find(m, b"1:t") else { continue };
            let Some(c) = t.iter().position(|x| *x == b':') else { continue };
            let Some(l) = std::str::from_utf8(&t[..c]).ok().and_then(|x| x.parse::<usize>().ok()) else { continue };
            let Some(tid) = t.get(..c + 1 + l) else { continue };
            if find(m, b"1:y1:q").is_none() {
                continue;
            }
            let mut r = b"d1:rd2:id20:".to_vec();
            r.extend_from_slice(&[0x77; 20]);
            if find(m, b"9:get_peers").is_some() {
                asked.fetch_add(1, Relaxed);
                r.extend_from_slice(b"5:token4:abcd6:valuesl");
                for p in &ports {
                    r.extend_from_slice(b"6:");
                    r.extend_from_slice(&[127, 0, 0, 1]);
                    r.extend_from_slice(&p.to_be_bytes());
                }
                r.extend_from_slice(b"e");
            } else if find(m, b"9:find_node").is_some() {
                r.extend_from_slice(b"5:nodes0:");
            }
            r.extend_from_slice(b"e1:t");
            r.extend_from_slice(tid);
            r.extend_from_slice(b"1:y1:re");
            let _ = s.send_to(&r, from);
        }
    });
    port
}

async fn run(invite: bool) -> (usize, usize, usize) {
    // the victims: 100 sockets of somebody who has nothing to do with it
    let (bytes, hit) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let mut ports = Vec::new();
    for _ in 0..100 {
        let v = UdpSocket::bind("127.0.0.1:0").unwrap();
        ports.push(v.local_addr().unwrap().port());
        let (bytes, hit) = (bytes.clone(), hit.clone());
        std::thread::spawn(move || {
            let mut b = [0u8; 2048];
            let mut first = true;
            while let Ok((n, _)) = v.recv_from(&mut b) {
                bytes.fetch_add(n, Relaxed);
                if std::mem::take(&mut first) {
                    hit.fetch_add(1, Relaxed);
                }
            }
        });
    }
    let asked = Arc::new(AtomicUsize::new(0));
    let dht = liar(ports, asked.clone());
    let mut mc = hp_link::ManagerConfig::lan(Vec::new());
    mc.bind = "127.0.0.1".parse().unwrap();
    mc.discovery = false;
    let (links, _lrx) = hp_link::LinkManager::start(mc, Box::new(hp_link::rng::OsRng), 1).unwrap();
    let (ev, _erx) = tokio::sync::mpsc::unbounded_channel();
    let mut cfg = NetConfig::new(false);
    cfg.bootstrap = Some(vec![format!("127.0.0.1:{dht}")]);
    cfg.anchors = false;
    let h = start(cfg, links, ev).await.unwrap();
    if invite {
        h.send(NetCmd::SetInviteKnocks(vec![[3; 20]]));
    } else {
        h.send(NetCmd::SetOwn(Own { dsk_seed: SecretBytes::from_array([1; 64]), addr_key: SecretBytes::from_array([5; 32]), device_id: [2; 16] }));
    }
    h.send(NetCmd::SetPollFast(true));
    tokio::time::sleep(Duration::from_secs(20)).await;
    (asked.load(Relaxed), hit.load(Relaxed), bytes.load(Relaxed))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "an open fault: docs/reports/spec-audit.md, 1"]
async fn one_dht_node_points_the_knock_at_others() {
    let (asked, hit, bytes) = run(false).await;
    assert!(asked > 0, "control: it was asked");
    assert_eq!(hit, 0, "{asked} answers sent {bytes} bytes to {hit} of 100 strangers in 20 s");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "an open fault: docs/reports/spec-audit.md, 1"]
async fn one_dht_node_points_the_invite_knock_at_others() {
    let (asked, hit, bytes) = run(true).await;
    assert!(asked > 0, "control: it was asked");
    assert_eq!(hit, 0, "{asked} answers sent {bytes} bytes to {hit} of 100 strangers in 20 s");
}
