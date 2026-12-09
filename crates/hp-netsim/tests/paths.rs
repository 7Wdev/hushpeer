//! The path model of the virtual internet (M4 latency pass, spec §15.14): per-pair delay in its
//! range, jitter, loss near its rate, a path kept in order, and the same draws for the same seed.

use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;

use hp_netsim::{Access, PathModel, Radio, World};
use quinn::AsyncUdpSocket;
use tokio::time::Instant;

/// Sends `n` numbered datagrams from host A to B under `m`; returns (arrival delay ms, number)
/// for each one that arrived, in arrival order.
async fn run(m: PathModel, n: u32) -> Vec<(f64, u32)> {
    let w = World::new();
    w.set_paths(Some(m));
    let a = w.add_host(Ipv4Addr::new(203, 0, 113, 1), None);
    let b = w.add_host(Ipv4Addr::new(203, 0, 113, 2), None);
    let sb = w.bind(b, 9000);
    let to = SocketAddrV4::new(Ipv4Addr::new(203, 0, 113, 2), 9000);
    let t0 = Instant::now();
    for i in 0..n {
        w.send(a, 9000, to, i.to_be_bytes().to_vec());
    }
    let mut got = Vec::new();
    let mut buf = [0u8; 64];
    let deadline = t0 + Duration::from_secs(5);
    while Instant::now() < deadline && got.len() < n as usize {
        let r = tokio::time::timeout_at(deadline, std::future::poll_fn(|cx| {
            let mut bufs = [std::io::IoSliceMut::new(&mut buf)];
            let mut meta = [quinn::udp::RecvMeta::default()];
            sb.poll_recv(cx, &mut bufs, &mut meta).map(|r| r.map(|k| (k, meta[0].len)))
        }))
        .await;
        let Ok(Ok((1, len))) = r else { break };
        let k = u32::from_be_bytes(buf[..len].try_into().unwrap());
        got.push((t0.elapsed().as_secs_f64() * 1000.0, k));
    }
    got
}

#[tokio::test(start_paused = true)]
async fn delay_jitter_loss_and_order_follow_the_model() {
    let m = PathModel { seed: 7, delay_ms: (30, 150), jitter_ms: 10, loss_pct: 3.0, rate_kbps: None, queue_kb: 64 };
    let got = run(m, 4000).await;
    let lost = 4000 - got.len();
    // 3 % of 4000 = 120; binomial sd ≈ 11
    assert!((70..=170).contains(&lost), "lost {lost}");
    let base = got.iter().map(|g| g.0).fold(f64::MAX, f64::min);
    assert!((30.0..=150.0).contains(&base), "one-way delay {base} ms");
    assert!(got.iter().all(|g| g.0 <= base + 10.0 + 1.0), "jitter within 10 ms");
    assert!(got.windows(2).all(|w| w[0].1 < w[1].1), "in order on the path");
    // the same seed: the same delay and the same packets lost
    let again = run(m, 4000).await;
    assert_eq!(got.iter().map(|g| g.1).collect::<Vec<_>>(), again.iter().map(|g| g.1).collect::<Vec<_>>());
    // another seed: other draws
    let other = run(PathModel { seed: 8, ..m }, 4000).await;
    assert_ne!(got.iter().map(|g| g.1).collect::<Vec<_>>(), other.iter().map(|g| g.1).collect::<Vec<_>>());
}

#[tokio::test(start_paused = true)]
async fn a_lossless_model_delivers_everything_and_none_clears_it() {
    let got = run(PathModel { seed: 1, delay_ms: (0, 0), jitter_ms: 0, loss_pct: 0.0, rate_kbps: None, queue_kb: 64 }, 10).await;
    assert_eq!(got.len(), 10);
    let w = World::new();
    w.set_paths(None);
    assert_eq!(w.paths(), None);
    assert_eq!(w.lost(), 0);
}

/// M4 §15.22: a bottleneck of 80 kbit/s (10 KB/s) with a 4 KiB tail-drop queue and no random loss.
/// 100 packets of 1000 B sent at once: the first four fit the queue (0, 1000, 2000 and 3000 B
/// ahead of them), every later one would overfill it and is dropped.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_bottleneck_queues_at_its_rate_and_tail_drops() {
    let w = World::new();
    w.set_paths(Some(PathModel { seed: 3, delay_ms: (10, 10), jitter_ms: 0, loss_pct: 0.0, rate_kbps: Some(80), queue_kb: 4 }));
    let a = w.add_host(Ipv4Addr::new(203, 0, 113, 1), None);
    let b = w.add_host(Ipv4Addr::new(203, 0, 113, 2), None);
    let _sb = w.bind(b, 9000);
    let to = SocketAddrV4::new(Ipv4Addr::new(203, 0, 113, 2), 9000);
    let lost0 = w.lost();
    for _ in 0..100 {
        w.send(a, 9000, to, vec![0u8; 1000]);
    }
    assert_eq!(w.lost() - lost0, 96, "four fit the queue, the rest are tail-dropped");
    // once the queue has drained (4 × 0.1 s), it takes packets again
    tokio::time::sleep(Duration::from_millis(500)).await;
    let lost1 = w.lost();
    w.send(a, 9000, to, vec![0u8; 1000]);
    assert_eq!(w.lost(), lost1, "a drained queue takes the next packet");
}

// ---- access links (M4 spec §15.29) ----

/// A path model with a fixed 50 ms one way and nothing else, so only the access links vary.
fn plain() -> PathModel {
    PathModel { seed: 3, delay_ms: (50, 50), jitter_ms: 0, loss_pct: 0.0, rate_kbps: None, queue_kb: 64 }
}

/// An access link with nothing but what the test sets.
fn bare() -> Access {
    Access { delay_ms: (0, 0), jitter_ms: 0, loss_pct: 0.0, up_kbps: 0, down_kbps: 0, queue_kb: 64, radio: None }
}

/// Sends datagrams of `len` bytes from A to B at the given offsets (ms from the start), with
/// access links `a` and `b`; returns each arrival (ms from the start) by datagram number.
async fn timed(a_acc: Option<Access>, b_acc: Option<Access>, len: usize, at_ms: &[u64]) -> Vec<Option<f64>> {
    let w = World::new();
    w.set_paths(Some(plain()));
    let a = w.add_host(Ipv4Addr::new(203, 0, 113, 1), None);
    let b = w.add_host(Ipv4Addr::new(203, 0, 113, 2), None);
    w.set_access(a, a_acc);
    w.set_access(b, b_acc);
    let sb = w.bind(b, 9000);
    let to = SocketAddrV4::new(Ipv4Addr::new(203, 0, 113, 2), 9000);
    let t0 = Instant::now();
    let (n, sends) = (at_ms.len(), at_ms.to_vec());
    let w2 = w.clone();
    tokio::spawn(async move {
        for (i, ms) in sends.into_iter().enumerate() {
            tokio::time::sleep_until(t0 + Duration::from_millis(ms)).await;
            let mut d = vec![0u8; len.max(4)];
            d[..4].copy_from_slice(&(i as u32).to_be_bytes());
            w2.send(a, 9000, to, d);
        }
    });
    let mut got = vec![None; n];
    let mut buf = vec![0u8; len.max(4)];
    let deadline = t0 + Duration::from_millis(at_ms.iter().max().copied().unwrap_or(0) + 10_000);
    while Instant::now() < deadline && got.iter().any(Option::is_none) {
        let r = tokio::time::timeout_at(deadline, std::future::poll_fn(|cx| {
            let mut bufs = [std::io::IoSliceMut::new(&mut buf)];
            let mut meta = [quinn::udp::RecvMeta::default()];
            sb.poll_recv(cx, &mut bufs, &mut meta).map(|r| r.map(|k| (k, meta[0].len)))
        }))
        .await;
        let Ok(Ok((1, _))) = r else { break };
        let k = u32::from_be_bytes(buf[..4].try_into().unwrap()) as usize;
        got[k] = Some(t0.elapsed().as_secs_f64() * 1000.0);
    }
    got
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn an_uplink_serialises_at_its_rate_and_adds_its_delay() {
    // 1000 B at 1000 kbit/s: 8 ms each; 10 ms of access delay; 50 ms of path
    let up = Access { delay_ms: (10, 10), up_kbps: 1000, ..bare() };
    let got = timed(Some(up), None, 1000, &[0; 10]).await;
    for (i, g) in got.iter().enumerate() {
        let want = 8.0 * (i + 1) as f64 + 10.0 + 50.0;
        let g = g.expect("delivered");
        assert!((g - want).abs() < 1.5, "packet {i}: {g} ms, want {want}");
    }
    // a 2 KiB queue holds two packets behind the one on the wire: the rest are tail-dropped
    let small = Access { up_kbps: 100, queue_kb: 2, ..bare() };
    let got = timed(Some(small), None, 1000, &[0; 10]).await;
    let n = got.iter().flatten().count();
    assert!((2..=3).contains(&n), "{n} of 10 through a 2 KiB queue");
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn an_idle_radio_promotes_before_it_sends_and_stays_up_while_busy() {
    let radio = Radio { idle_after_ms: 1000, promote_ms: (300, 300), paging_ms: 0 };
    let acc = Access { radio: Some(radio), ..bare() };
    // the first packet waits for the promotion; one 500 ms later does not; one after 2 s idle does
    let got = timed(Some(acc), None, 100, &[0, 500, 2600]).await;
    let g: Vec<f64> = got.iter().map(|g| g.expect("delivered")).collect();
    assert!((g[0] - 350.0).abs() < 1.5, "first: {} ms", g[0]);
    assert!((g[1] - 550.0).abs() < 1.5, "while up: {} ms", g[1]);
    assert!((g[2] - 2950.0).abs() < 1.5, "after idling: {} ms", g[2]);
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_packet_to_an_idle_radio_waits_for_paging_and_promotion() {
    let radio = Radio { idle_after_ms: 1000, promote_ms: (300, 300), paging_ms: 1280 };
    let acc = Access { radio: Some(radio), ..bare() };
    let got = timed(None, Some(acc), 100, &[0, 10]).await;
    let g: Vec<f64> = got.iter().map(|g| g.expect("delivered")).collect();
    // 50 ms of path, up to 1280 ms to the paging occasion, 300 ms of promotion
    assert!((350.0..=1631.0).contains(&g[0]), "first: {} ms", g[0]);
    // the second waits for the same promotion, not a new one
    assert!(g[1] >= g[0] && g[1] - g[0] < 12.0, "second: {} ms after the first", g[1] - g[0]);
    // the named profiles exist and parse
    for n in ["wifi", "lte", "lte-weak"] {
        assert!(Access::named(n).is_some(), "{n}");
    }
    assert!(Access::named("5g").is_none());
}
