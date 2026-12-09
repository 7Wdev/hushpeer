//! Spike S1 (M4): the Mainline DHT, NAT classification, port mapping and hole-punching on the
//! owner's real networks. Throw-away code; results in `docs/spikes/dht-punch.md`.
//!
//! dht-punch dht [--runs N]        bootstrap, BEP-44 publish/lookup with a blinded key, BEP-5
//! dht-punch nat                   reflexive ports from many DHT nodes, one socket
//! dht-punch lookups [--runs N]    time to the end of each lookup hp-net awaits (M4 spec §15.26)
//! dht-punch portmap               UPnP IGD, NAT-PMP, PCP on the default gateway; removes all

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

use curve25519_dalek::{EdwardsPoint, Scalar};
use ed25519_dalek::hazmat::{raw_sign, ExpandedSecretKey};
use ed25519_dalek::{SigningKey, VerifyingKey};
use sha2::{Digest, Sha512};

mod knock;
mod lookups;
mod portmap;

pub const BOOTSTRAP: [&str; 4] = ["router.bittorrent.com:6881", "dht.transmissionbt.com:6881", "router.utorrent.com:6881", "dht.libtorrent.org:25401"];

fn arg<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(|s| s.as_str())
}

pub fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

pub fn stats(name: &str, v: &mut [f64]) {
    if v.is_empty() {
        println!("{name}: no samples");
        return;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let p = |q: f64| v[((v.len() as f64 * q) as usize).min(v.len() - 1)];
    println!("{name}: n={} median {:.0} ms p95 {:.0} ms min {:.0} max {:.0}", v.len(), p(0.5), p(0.95), v[0], v[v.len() - 1]);
}

/// A Tor-style blinded key (rend-spec-v3 A.2): a' = h·a, A' = h·A, nonce prefix from H(prefix ‖ h).
pub struct Blinded {
    esk: ExpandedSecretKey,
    pub vk: VerifyingKey,
}

impl Blinded {
    pub fn new(seed: [u8; 32], epoch: u64) -> Self {
        let sk = SigningKey::from_bytes(&seed);
        let esk = ExpandedSecretKey::from(&seed);
        let a_pub = sk.verifying_key();
        let mut hh = Sha512::new();
        hh.update(b"hushpeer/spike/presence-blind");
        hh.update(a_pub.as_bytes());
        hh.update(epoch.to_be_bytes());
        let h = Scalar::from_bytes_mod_order_wide(&hh.finalize().into());
        let scalar = h * esk.scalar;
        let point: EdwardsPoint = EdwardsPoint::mul_base(&scalar);
        let mut pp = Sha512::new();
        pp.update(b"hushpeer/spike/blind-prefix");
        pp.update(esk.hash_prefix);
        pp.update(h.as_bytes());
        let mut hash_prefix = [0u8; 32];
        hash_prefix.copy_from_slice(&pp.finalize()[..32]);
        Self { esk: ExpandedSecretKey { scalar, hash_prefix }, vk: VerifyingKey::from(point) }
    }
    pub fn sign(&self, msg: &[u8]) -> [u8; 64] {
        raw_sign::<Sha512>(&self.esk, msg, &self.vk).to_bytes()
    }
}

async fn dht_bench(runs: usize) {
    use n0_mainline::{Dht, Id, MutableItem};
    let t = Instant::now();
    let a = Dht::client().expect("dht a");
    let ok = a.bootstrapped().await.unwrap_or(false);
    let boot_a = t.elapsed();
    let t = Instant::now();
    let b = Dht::client().expect("dht b");
    let _ = b.bootstrapped().await;
    let boot_b = t.elapsed();
    let info = a.info().await.expect("info");
    println!("bootstrap: a {:.0} ms (ok {ok}), b {:.0} ms", ms(boot_a), ms(boot_b));
    println!("info a: {info:?}");
    let mut pubs = Vec::new();
    let mut gets = Vec::new();
    let mut announces = Vec::new();
    let mut peers = Vec::new();
    let seed: [u8; 32] = rand::random();
    for i in 0..runs {
        // presence-like: a 512 B opaque value under a fresh blinded key each run
        let bk = Blinded::new(seed, 1000 + i as u64);
        let value: Vec<u8> = (0..512).map(|_| rand::random::<u8>()).collect();
        let seq = 1i64;
        // BEP-44 signable bytes (no salt): "3:seqi<seq>e1:v<len>:<value>"
        let mut signable = format!("3:seqi{seq}e1:v{}:", value.len()).into_bytes();
        signable.extend_from_slice(&value);
        let sig = bk.sign(&signable);
        let item = MutableItem::new_signed_unchecked(*bk.vk.as_bytes(), sig, &value, seq, None);
        let t = Instant::now();
        let r = a.put_mutable(item.clone(), None).await;
        let dp = t.elapsed();
        // lookup from the other node (its own socket and routing table)
        let target = MutableItem::target_from_key(bk.vk.as_bytes(), None);
        let t = Instant::now();
        // time to the first valid result (as HLD T5 measures it)
        let mut found = false;
        if let Ok(mut s) = b.get_mutable(bk.vk.as_bytes(), None, None).await {
            use futures_lite::StreamExt;
            while let Some(m) = s.next().await {
                if m.value() == &value[..] {
                    found = true;
                    break;
                }
            }
        }
        let dg = t.elapsed();
        println!("run {i}: put {:?} {:.0} ms; get from b {:.0} ms found {found}; target {target:?}", r.as_ref().map(|_| "ok").map_err(|e| format!("{e:?}")), ms(dp), ms(dg));
        if r.is_ok() {
            pubs.push(ms(dp));
        }
        if found {
            gets.push(ms(dg));
        }
        // BEP-5 on a random infohash: a announces, b looks it up
        let ih = Id::random();
        let t = Instant::now();
        let ar = a.announce_peer(ih, None).await;
        announces.push(ms(t.elapsed()));
        let t = Instant::now();
        let mut first = None;
        if let Ok(mut s) = b.get_peers(ih).await {
            use futures_lite::StreamExt;
            while let Some(v) = s.next().await {
                if !v.is_empty() {
                    first = Some((t.elapsed(), v.len()));
                    break;
                }
            }
        }
        match first {
            Some((d, n)) => {
                peers.push(ms(d));
                println!("  announce {:?} {:.0} ms; get_peers first {:.0} ms ({n} peers)", ar.as_ref().map(|_| "ok").map_err(|e| format!("{e:?}")), announces[announces.len() - 1], ms(d));
            }
            None => println!("  announce {:?}; get_peers found nothing", ar.as_ref().map(|_| "ok").map_err(|e| format!("{e:?}"))),
        }
    }
    stats("BEP-44 publish (512 B, blinded key)", &mut pubs);
    stats("BEP-44 lookup from another node, first valid result", &mut gets);
    stats("BEP-5 announce_peer", &mut announces);
    stats("BEP-5 get_peers to first result", &mut peers);
}

/// KRPC by hand: `ping` and `find_node`, reading the `ip` field each node reports (BEP-42).
fn krpc(sock: &UdpSocket, to: SocketAddr, q: &str, id: &[u8; 20], target: Option<&[u8; 20]>) -> Option<(Option<SocketAddrV4>, Vec<SocketAddrV4>)> {
    let mut m = Vec::new();
    m.extend_from_slice(b"d1:ad2:id20:");
    m.extend_from_slice(id);
    if let Some(t) = target {
        m.extend_from_slice(b"6:target20:");
        m.extend_from_slice(t);
    }
    m.extend_from_slice(format!("e1:q{}:{q}1:t2:hp1:y1:qe", q.len()).as_bytes());
    sock.send_to(&m, to).ok()?;
    let mut buf = [0u8; 2048];
    let deadline = Instant::now() + Duration::from_millis(800);
    while Instant::now() < deadline {
        let Ok((n, from)) = sock.recv_from(&mut buf) else { continue };
        if from != to {
            continue;
        }
        let r = &buf[..n];
        let ip = find(r, b"2:ip6:").map(|i| {
            let b = &r[i + 6..i + 12];
            SocketAddrV4::new(Ipv4Addr::new(b[0], b[1], b[2], b[3]), u16::from_be_bytes([b[4], b[5]]))
        });
        let mut nodes = Vec::new();
        if let Some(i) = find(r, b"5:nodes") {
            let rest = &r[i + 7..];
            if let Some(c) = rest.iter().position(|&x| x == b':') {
                let len: usize = std::str::from_utf8(&rest[..c]).ok().and_then(|s| s.parse().ok()).unwrap_or(0);
                let data = &rest[c + 1..(c + 1 + len).min(rest.len())];
                for e in data.chunks_exact(26) {
                    let a = &e[20..26];
                    nodes.push(SocketAddrV4::new(Ipv4Addr::new(a[0], a[1], a[2], a[3]), u16::from_be_bytes([a[4], a[5]])));
                }
            }
        }
        return Some((ip, nodes));
    }
    None
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

fn nat() {
    use std::net::ToSocketAddrs;
    let sock = UdpSocket::bind("0.0.0.0:0").expect("bind");
    sock.set_read_timeout(Some(Duration::from_millis(300))).ok();
    println!("local socket {}", sock.local_addr().unwrap());
    let id: [u8; 20] = rand::random();
    let mut targets: Vec<SocketAddr> = BOOTSTRAP.iter().filter_map(|h| h.to_socket_addrs().ok()?.find(|a| a.is_ipv4())).collect();
    let mut seen: BTreeMap<String, Option<SocketAddrV4>> = BTreeMap::new();
    let mut i = 0;
    while i < targets.len() && seen.len() < 40 && i < 120 {
        let to = targets[i];
        i += 1;
        let t: [u8; 20] = rand::random();
        if let Some((ip, nodes)) = krpc(&sock, to, "find_node", &id, Some(&t)) {
            seen.insert(to.to_string(), ip);
            for n in nodes.into_iter().take(8) {
                let a = SocketAddr::V4(n);
                if !targets.contains(&a) {
                    targets.push(a);
                }
            }
        }
    }
    let mut ports: BTreeMap<String, usize> = BTreeMap::new();
    for (node, ip) in &seen {
        println!("  {node:<24} reports {}", ip.map(|a| a.to_string()).unwrap_or("-".into()));
        if let Some(a) = ip {
            *ports.entry(a.to_string()).or_default() += 1;
        }
    }
    let reporting: usize = ports.values().sum();
    println!("answers {} of which {reporting} carry `ip`; distinct reflexive addresses: {ports:?}", seen.len());
    let class = match ports.len() {
        0 => "unknown (no reports)",
        1 if ports.keys().next().is_some_and(|a| a.starts_with(&format!("{}:", local_ip()))) => "no NAT (reflexive = local)",
        1 => "endpoint-independent mapping (cone; filtering not tested here)",
        _ => "endpoint-dependent mapping (symmetric)",
    };
    println!("NAT mapping class: {class}");
}

/// KRPC `ping` to each host, 5 tries 1 s apart: which DHT endpoints answer from this network.
fn ping(hosts: &str) {
    use std::net::ToSocketAddrs;
    let sock = UdpSocket::bind("0.0.0.0:0").expect("bind");
    sock.set_read_timeout(Some(Duration::from_millis(300))).ok();
    let id: [u8; 20] = rand::random();
    let list: Vec<String> = if hosts.is_empty() { BOOTSTRAP.iter().map(|s| s.to_string()).collect() } else { hosts.split(',').map(|s| s.to_string()).collect() };
    for h in list {
        let Some(to) = h.to_socket_addrs().ok().and_then(|mut a| a.find(|x| x.is_ipv4())) else {
            println!("{h}: no address");
            continue;
        };
        let mut ok = 0;
        let mut ip = None;
        for _ in 0..5 {
            if let Some((r, _)) = krpc(&sock, to, "ping", &id, None) {
                ok += 1;
                ip = r.or(ip);
            }
        }
        println!("{h} ({to}): {ok}/5 answered; reports {ip:?}");
    }
}

pub fn local_ip() -> String {
    UdpSocket::bind("0.0.0.0:0").and_then(|s| {
        s.connect("1.1.1.1:53")?;
        s.local_addr()
    })
    .map(|a| a.ip().to_string())
    .unwrap_or_default()
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(|s| s.as_str()) {
        Some("dht") => dht_bench(arg(&args, "--runs").and_then(|s| s.parse().ok()).unwrap_or(10)).await,
        Some("nat") => nat(),
        Some("portmap") => portmap::run().await,
        Some("ping") => ping(arg(&args, "--hosts").unwrap_or("")),
        Some("knock") => knock::run(&args).await,
        Some("lookups") => lookups::run(arg(&args, "--runs").and_then(|s| s.parse().ok()).unwrap_or(20)).await,
        _ => eprintln!("usage: dht-punch dht|nat|portmap|knock|lookups …"),
    }
}
