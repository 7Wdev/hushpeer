//! M4 C1 on the live Mainline DHT (needs the internet; run by hand):
//! `cargo test -p hp-net --release --test live -- --ignored --nocapture --test-threads 1`

use std::time::{Duration, Instant};

use hp_crypto::test_rng::TestRng;
use hp_crypto::{HybridSigningKey, SecretBytes};
use hp_net::{nat, presence};
use hp_wire::presence::{NatClass, PresencePlain};
use n0_mainline::{Dht, Id};

fn stats(name: &str, v: &mut [f64]) {
    v.sort_by(|a, b| a.total_cmp(b));
    if v.is_empty() {
        eprintln!("{name}: no samples");
        return;
    }
    let p = |q: f64| v[((v.len() as f64 * q) as usize).min(v.len() - 1)];
    eprintln!("{name}: n={} median {:.0} ms p95 {:.0} ms max {:.0} ms", v.len(), p(0.5), p(0.95), v[v.len() - 1]);
}

/// Presence publish and lookup with the real record (sealed 554 B, blinded key from a real DSK),
/// from two nodes; warm lookups target ≤ 1 s (spec §3.2).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn presence_on_the_live_dht() {
    let t = Instant::now();
    let a = Dht::client().unwrap();
    let b = Dht::client().unwrap();
    assert!(a.bootstrapped().await.unwrap() && b.bootstrapped().await.unwrap(), "bootstrap");
    eprintln!("bootstrap both: {:?}", t.elapsed());
    let mut rng = TestRng::seeded(77);
    let dsk = HybridSigningKey::generate(&mut rng);
    let addr_key = SecretBytes::from_array([0x5a; 32]);
    let dev = [3u8; 16];
    let (mut pubs, mut looks, mut found) = (Vec::new(), Vec::new(), 0);
    for i in 0..20u64 {
        // a distinct epoch per run, so each lookup is for a new key
        let epoch = 1_000_000 + i;
        let plain = PresencePlain { timestamp: 1_765_000_000 + i, nat_class: NatClass::PortRestricted, ipv4: Some(([147, 235, 220, 220], 55118)), mapped_port: None, ipv6: Vec::new(), node_key: [i as u8; 32], anchors: Vec::new(), onion: None };
        let t = Instant::now();
        let r = presence::publish(&a, &dsk, &addr_key, &dev, epoch, &plain, &mut rng).await;
        pubs.push(t.elapsed().as_secs_f64() * 1000.0);
        let t = Instant::now();
        let got = tokio::time::timeout(Duration::from_secs(10), presence::lookup(&b, &dsk.verifying_key().ed25519(), &addr_key, &dev, epoch)).await.ok().flatten();
        let d = t.elapsed().as_secs_f64() * 1000.0;
        let ok = got.as_ref() == Some(&plain);
        if ok {
            found += 1;
            looks.push(d);
        }
        eprintln!("run {i}: publish {:?} {:.0} ms; lookup from the other node {:.0} ms found {ok}", r.as_ref().map(|_| "ok"), pubs[pubs.len() - 1], d);
    }
    stats("presence publish", &mut pubs);
    stats("presence lookup (found)", &mut looks);
    eprintln!("found {found}/20");
    assert!(found >= 18, "found {found}/20");
}

/// NAT classification from routing-table nodes (spec §3.3).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn nat_classification_live() {
    let d = Dht::client().unwrap();
    assert!(d.bootstrapped().await.unwrap());
    let mut nodes = Vec::new();
    for _ in 0..4 {
        if let Ok(ns) = d.find_node(Id::random()).await {
            nodes.extend(ns.iter().map(|n| n.address()));
        }
    }
    let local_ip = std::net::UdpSocket::bind("0.0.0.0:0").and_then(|s| {
        s.connect("1.1.1.1:53")?;
        s.local_addr()
    });
    let ip = match local_ip.map(|a| a.ip()) {
        Ok(std::net::IpAddr::V4(v)) => v,
        _ => std::net::Ipv4Addr::UNSPECIFIED,
    };
    let t = Instant::now();
    let (class, reports) = tokio::task::spawn_blocking(move || nat::sweep(&nodes, ip)).await.unwrap();
    let distinct: std::collections::BTreeSet<_> = reports.iter().collect();
    eprintln!("NAT class {class:?} from {} reports ({} distinct) in {:?}", reports.len(), distinct.len(), t.elapsed());
    assert_ne!(class, NatClass::Unknown, "enough reports");
}

/// ⚑Q5: one Argon2id evaluation of the REQUEST profile (64 MiB, t 1, p 1) on this machine, and the
/// expected relay proof-of-work time at `RELAY_POW_BITS` = 11 (2^11 evaluations on average).
#[test]
#[ignore]
fn relay_pow_time() {
    let mut v = Vec::new();
    for i in 0..10u8 {
        let t = Instant::now();
        let _ = hp_crypto::argon2id(hp_crypto::Argon2Profile::RequestWork, &[i; 48], &[7; 16]).unwrap();
        v.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let med = v[v.len() / 2];
    eprintln!("Argon2id REQUEST profile: median {med:.1} ms per evaluation; expected relay PoW at 11 bits: {:.0} s (2^11 evaluations); at 10 bits {:.0} s", med * 2048.0 / 1000.0, med * 1024.0 / 1000.0);
}
