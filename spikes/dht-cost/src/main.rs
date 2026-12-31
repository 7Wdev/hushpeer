//! What one `announce_peer` and one `get_peers` cost, counted at the kernel: a network of real `n0-mainline` nodes on
//! the loopback, and a client that announces and looks up random infohashes. `hp-sim groups dht` works the same
//! numbers out with its own model of a lookup, and `crates/hp-sim/tests/groups.rs` holds the two together.
//!
//! ```text
//! cargo run --release -- 200 500 1000 2000
//! ```
//!
//! On the loopback every answer comes at once, and on the internet none does. For answers that come late, a copy of
//! the library's source with `late.patch` (each datagram goes out 25 to 625 ms later):
//!
//! ```text
//! patch -d <copy of n0-mainline 0.8.0> -p1 < late.patch
//! cargo run --release --features late --config 'patch.crates-io.n0-mainline.path="<copy>"' -- 200 500 1000 2000
//! ```
//!
//! Linux only (`/proc/net`). Nothing leaves the machine: the nodes know each other only.
//!
//! Counted on 2026-12-30 in two or three networks each, 100 operations in each, bytes with IP and UDP headers:
//!
//! | Nodes | Announce | Lookup | Announce, late | Lookup, late |
//! |---|---|---|---|---|
//! | 200 | 103 to 109 datagrams, 30 to 33 KB | 63 to 69, 25 to 27 KB | 119 to 148, 37 to 46 KB | 84 to 91, 33 to 36 KB |
//! | 500 | 118 to 132, 36 to 42 KB | 82 to 96, 32 to 38 KB | 144 to 178, 47 to 56 KB | 100 to 128, 40 to 50 KB |
//! | 1 000 | 132 to 146, 42 to 47 KB | 92 to 106, 36 to 42 KB | 159 to 197, 53 to 62 KB | 121 to 149, 48 to 59 KB |
//! | 2 000 | 147 to 151, 48 to 49 KB | 112 to 123, 44 to 49 KB | 190 to 221, 65 to 72 KB | 150 to 151, 59 to 60 KB |

use std::time::{Duration, Instant};

use n0_mainline::{Dht, Id, Testnet};

/// Datagrams and bytes (with IP and UDP headers) sent on this machine so far.
fn sent() -> (u64, u64) {
    let field = |file: &str, table: &str, name: &str| -> u64 {
        let s = std::fs::read_to_string(file).unwrap_or_default();
        let mut l = s.lines().filter(|l| l.starts_with(table));
        let (Some(h), Some(v)) = (l.next(), l.next()) else { return 0 };
        h.split_whitespace().position(|x| x == name).and_then(|i| v.split_whitespace().nth(i)).and_then(|x| x.parse().ok()).unwrap_or(0)
    };
    (field("/proc/net/snmp", "Udp:", "OutDatagrams"), field("/proc/net/netstat", "IpExt:", "OutOctets"))
}

#[cfg(feature = "late")]
fn late(ms: u64) {
    n0_mainline::LAG.store(ms, std::sync::atomic::Ordering::Relaxed);
}
#[cfg(not(feature = "late"))]
fn late(_: u64) {}

async fn next<S: futures_core::Stream + Unpin>(s: &mut S) -> Option<S::Item> {
    std::future::poll_fn(|cx| std::pin::Pin::new(&mut *s).poll_next(cx)).await
}

/// One operation on an infohash of its own; how long it took.
async fn one(c: Dht, announce: bool) -> f64 {
    let (t, id) = (Instant::now(), Id::random());
    if announce {
        let _ = c.announce_peer(id, Some(1)).await;
    } else if let Ok(mut s) = c.get_peers(id).await {
        while next(&mut s).await.is_some() {}
    }
    t.elapsed().as_secs_f64()
}

#[tokio::main]
async fn main() {
    let sizes: Vec<usize> = std::env::args().skip(1).filter_map(|a| a.parse().ok()).collect();
    for n in if sizes.is_empty() { vec![500] } else { sizes } {
        late(0);
        let net = Testnet::new(n).await.expect("testnet");
        let c = Dht::builder().bootstrap(&net.bootstrap).build().expect("client");
        c.bootstrapped().await.expect("bootstrap");
        // fill the client's table as that of a node that has been on for a while
        for _ in 0..50 {
            let _ = c.find_node(Id::random()).await;
        }
        late(600);
        // what the network does by itself, to be taken off
        tokio::time::sleep(Duration::from_secs(6)).await;
        let (a, _) = (sent(), tokio::time::sleep(Duration::from_secs(4)).await);
        let b = sent();
        let idle = ((b.0 - a.0) as f64 / 4.0, (b.1 - a.1) as f64 / 4.0);
        for (what, announce) in [("announce_peer", true), ("get_peers", false)] {
            const RUNS: u32 = 100;
            const AT_ONCE: u32 = if cfg!(feature = "late") { 20 } else { 1 };
            let (a, t, mut took) = (sent(), Instant::now(), 0.0);
            for _ in 0..RUNS / AT_ONCE {
                let h: Vec<_> = (0..AT_ONCE).map(|_| tokio::spawn(one(c.clone(), announce))).collect();
                for h in h {
                    took += h.await.unwrap_or(0.0);
                }
            }
            let (b, s) = (sent(), t.elapsed().as_secs_f64());
            let per = |x: u64, y: u64, idle: f64| ((y - x) as f64 - idle * s) / f64::from(RUNS);
            println!("{n} nodes, {what}: {:.1} datagrams, {:.0} B, {:.3} s (idle: {:.0} datagrams a second)", per(a.0, b.0, idle.0), per(a.1, b.1, idle.1), took / f64::from(RUNS), idle.0);
        }
    }
}
