//! What announcing costs: `n0-mainline` announces `n` random infohashes, `width` at once, in the made-up
//! network of `net.py`, which counts. With EVERY_MS, one starts each so many ms.
//! Usage: dht-load PORT WIDTH N EVERY_MS
use std::sync::{atomic::{AtomicUsize, Ordering}, Arc};
use std::time::{Duration, Instant};

#[tokio::main]
async fn main() {
    let a: Vec<usize> = std::env::args().skip(1).map(|x| x.parse().unwrap()).collect();
    let (port, width, n, every) = (a[0], a[1], a[2], a[3] as u32);
    let dht = n0_mainline::Dht::builder().bootstrap(&[format!("198.51.100.1:{port}")]).build().unwrap();
    assert!(dht.bootstrapped().await.unwrap());
    // a relay's routing table is that of a node that has been on for a while
    for _ in 0..20 {
        let _ = dht.get_closest_nodes(n0_mainline::Id::from_bytes(rand::random::<[u8; 20]>()).unwrap()).await;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    let mark = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    mark.send_to(b"begin", ("198.51.100.1", port as u16)).unwrap();
    let (next, start) = (Arc::new(AtomicUsize::new(0)), Instant::now());
    let tasks: Vec<_> = (0..width).map(|_| {
        let (dht, next) = (dht.clone(), next.clone());
        tokio::spawn(async move {
            let mut took = Vec::new();
            loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= n {
                    break;
                }
                tokio::time::sleep_until((start + Duration::from_millis(u64::from(every)) * i as u32).into()).await;
                let t = Instant::now();
                let ok = dht.announce_peer(n0_mainline::Id::from_bytes(rand::random::<[u8; 20]>()).unwrap(), None).await.is_ok();
                took.push((t.elapsed().as_secs_f64(), ok));
            }
            took
        })
    }).collect();
    let mut took = Vec::new();
    for t in tasks {
        took.extend(t.await.unwrap());
    }
    let all = start.elapsed().as_secs_f64();
    took.sort_by(|a, b| a.0.total_cmp(&b.0));
    println!("width {width}, one each {every} ms: {n} announced in {all:.1} s, {} failed; one takes {:.1} s (median), {:.1} s (p95)", took.iter().filter(|x| !x.1).count(), took[n / 2].0, took[n * 95 / 100].0);
    mark.send_to(b"end", ("198.51.100.1", port as u16)).unwrap();
}
