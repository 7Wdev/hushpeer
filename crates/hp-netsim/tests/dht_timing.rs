//! The simulated DHT's timing (M4 spec §15.26): instant by default; `DhtTiming::REAL` draws
//! each operation's duration from the real DHT's measurements.

use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hp_net::dht::DhtApi;
use hp_netsim::dht::{DhtTiming, OpTime, SimDht, SimDhtStore};
use hp_netsim::net::World;
use tokio::time::Instant;

fn quantile(v: &mut [f64], q: f64) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    v[((v.len() as f64 * q) as usize).min(v.len() - 1)]
}

fn draws(op: OpTime, n: usize) -> Vec<f64> {
    let mut x = 42u64;
    (0..n).map(|_| op.draw(&mut x).as_secs_f64() * 1000.0).collect()
}

/// The draws have the median and p95 they were fitted to, and the tail its share.
#[test]
fn draws_match_the_measured_median_and_p95() {
    for (name, op) in [("first", DhtTiming::REAL.first), ("end_found", DhtTiming::REAL.end_found), ("put", DhtTiming::REAL.put)] {
        let mut v = draws(op, 20_000);
        let (m, p) = (quantile(&mut v, 0.5), quantile(&mut v, 0.95));
        eprintln!("{name}: median {m:.0} ms (fitted {}), p95 {p:.0} ms (fitted {})", op.median_ms, op.p95_ms);
        assert!((m / op.median_ms - 1.0).abs() < 0.05, "{name} median {m}");
        assert!((p / op.p95_ms - 1.0).abs() < 0.08, "{name} p95 {p}");
    }
    let a = DhtTiming::REAL.announce;
    let tail = draws(a, 20_000).iter().filter(|d| (**d - a.tail_ms).abs() < 0.5).count() as f64 / 200.0;
    eprintln!("announce: {tail:.2} % at {} ms (fitted {} %)", a.tail_ms, a.tail_pct);
    assert!((tail - a.tail_pct).abs() < 0.5, "announce tail {tail} %");
}

fn timing_without_misses() -> DhtTiming {
    DhtTiming { miss_pct: 0.0, ..DhtTiming::REAL }
}

/// With timing, an announce is visible only once it completes, a lookup gives its first answer
/// after `first` and ends later, and `get_peers` returns only at the end.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn timed_operations_take_time_and_answers_come_as_they_are_found() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let ha = world.add_host(Ipv4Addr::new(203, 0, 113, 10), None);
    let hb = world.add_host(Ipv4Addr::new(203, 0, 113, 20), None);
    let t = timing_without_misses();
    let a = SimDht::new(&world, ha, 6000, &store).with_timing(t, 1);
    let b = SimDht::new(&world, hb, 6000, &store).with_timing(t, 2);
    let ih = [7u8; 20];

    let t0 = Instant::now();
    assert!(a.bootstrapped().await);
    let boot = t0.elapsed();
    assert!(boot > Duration::from_secs(1), "bootstrap {boot:?}");

    // a lookup started during the announce finds nothing at its first answer
    let early = {
        let b = b.clone();
        tokio::spawn(async move {
            let got = Arc::new(Mutex::new(Vec::new()));
            let g = got.clone();
            let t = Instant::now();
            b.get_peers_each(ih, move |v| g.lock().unwrap().push((t.elapsed(), v))).await;
            (t.elapsed(), got.lock().unwrap().clone())
        })
    };
    let t1 = Instant::now();
    a.announce(ih, None).await.unwrap();
    let announce = t1.elapsed();
    assert!(announce > Duration::from_millis(500), "announce {announce:?}");
    let (early_end, early_got) = early.await.unwrap();
    eprintln!("bootstrap {boot:?}, announce {announce:?}; a lookup during it: end {early_end:?}, answers {early_got:?}");
    if early_end < announce {
        assert!(early_got.is_empty(), "nothing before the announce completes");
    }

    // now the address is there: the first answer comes after `first`, the end later
    let got = Arc::new(Mutex::new(Vec::new()));
    let g = got.clone();
    let t2 = Instant::now();
    b.get_peers_each(ih, move |v| g.lock().unwrap().push((t2.elapsed(), v))).await;
    let end = t2.elapsed();
    let got = got.lock().unwrap().clone();
    eprintln!("lookup after the announce: answers {got:?}, end {end:?}");
    assert_eq!(got.len(), 1, "one batch: {got:?}");
    assert_eq!(got[0].1.len(), 1);
    assert!(got[0].0 < Duration::from_secs(2), "first answer at {:?}", got[0].0);
    assert!(end >= got[0].0);

    // get_peers waits for the end of its lookup
    let t3 = Instant::now();
    let all = b.get_peers(ih).await;
    assert_eq!(all.len(), 1);
    assert!(t3.elapsed() >= Duration::from_millis(100), "get_peers {:?}", t3.elapsed());
}

/// Without timing (the default), every operation is instant, as before.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn untimed_operations_are_instant() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let ha = world.add_host(Ipv4Addr::new(203, 0, 113, 10), None);
    let hb = world.add_host(Ipv4Addr::new(203, 0, 113, 20), None);
    let a = SimDht::new(&world, ha, 6000, &store);
    let b = SimDht::new(&world, hb, 6000, &store);
    let t0 = Instant::now();
    assert!(a.bootstrapped().await);
    a.announce([9; 20], None).await.unwrap();
    let n = Arc::new(Mutex::new(0));
    let m = n.clone();
    b.get_peers_each([9; 20], move |v| *m.lock().unwrap() += v.len()).await;
    assert_eq!(*n.lock().unwrap(), 1);
    assert_eq!(b.get_peers([9; 20]).await.len(), 1);
    assert_eq!(t0.elapsed(), Duration::ZERO);
}

/// A host with an access link (M4 spec §15.29) adds its round trip per round of an operation,
/// and an idle radio its promotion first; a host without one keeps the measured timing.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn an_access_link_adds_its_round_trips_and_its_radio_to_the_dht() {
    use hp_netsim::{Access, PathModel, Radio};
    let fixed = |ms: f64| OpTime { median_ms: ms, p95_ms: ms, tail_pct: 0.0, tail_ms: 0.0 };
    let t = DhtTiming { bootstrap: fixed(1.0), put: fixed(1000.0), announce: fixed(1000.0), first: fixed(200.0), end_found: fixed(2000.0), end_empty: fixed(2000.0), miss_pct: 0.0 };
    let world = World::new();
    world.set_paths(Some(PathModel { seed: 5, delay_ms: (50, 50), jitter_ms: 0, loss_pct: 0.0, rate_kbps: None, queue_kb: 64 }));
    let store = SimDhtStore::new(&world);
    let (hp, hq) = (world.add_host(Ipv4Addr::new(203, 0, 113, 7), None), world.add_host(Ipv4Addr::new(203, 0, 113, 8), None));
    // a 50 ms access delay: 100 ms more per round; the radio idles after 1 s and promotes in 300 ms
    let radio = Radio { idle_after_ms: 1000, promote_ms: (300, 300), paging_ms: 0 };
    world.set_access(hp, Some(Access { delay_ms: (50, 50), jitter_ms: 0, loss_pct: 0.0, up_kbps: 0, down_kbps: 0, queue_kb: 64, radio: Some(radio) }));
    // the bootstrap promotes the radio (300 ms) and takes 6 rounds (600 ms) on top of its 1 ms
    let phone = SimDht::new(&world, hp, 6881, &store).with_timing(t, 1);
    let pc = SimDht::new(&world, hq, 6881, &store).with_timing(t, 2);
    let t0 = Instant::now();
    assert!(phone.bootstrapped().await);
    let boot = t0.elapsed().as_secs_f64() * 1000.0;
    assert!((boot - 901.0).abs() < 2.0, "bootstrap {boot} ms");
    // right after: the radio is up, so an announce is 1000 ms plus 7 rounds
    let t1 = Instant::now();
    phone.announce([1; 20], Some(1)).await.unwrap();
    let ann = t1.elapsed().as_secs_f64() * 1000.0;
    assert!((ann - 1700.0).abs() < 2.0, "announce {ann} ms");
    // after 2 s idle: a lookup's first answer waits for the promotion and 2 rounds
    tokio::time::sleep(Duration::from_secs(2)).await;
    let t2 = Instant::now();
    let first = Arc::new(Mutex::new(None));
    let f = first.clone();
    phone.get_peers_each([1; 20], move |_| {
        f.lock().unwrap().get_or_insert(t2.elapsed().as_secs_f64() * 1000.0);
    }).await;
    let got = first.lock().unwrap().expect("found");
    assert!((got - 700.0).abs() < 2.0, "first answer {got} ms");
    // the host without an access link keeps the measured timing
    let t3 = Instant::now();
    pc.announce([2; 20], Some(1)).await.unwrap();
    let ann = t3.elapsed().as_secs_f64() * 1000.0;
    assert!((ann - 1000.0).abs() < 2.0, "announce without access {ann} ms");
}

/// `SimDhtStore::at_once`: a node with a timing takes no time and misses nothing while it is on, and has its
/// timing again afterwards.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_setup_can_have_its_answers_at_once() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let h = world.add_host(Ipv4Addr::new(203, 0, 113, 10), None);
    let a = SimDht::new(&world, h, 6000, &store).with_timing(DhtTiming { miss_pct: 100.0, ..DhtTiming::REAL }, 1);
    store.at_once(true);
    let t0 = Instant::now();
    assert!(a.bootstrapped().await);
    a.announce([9; 20], None).await.unwrap();
    assert_eq!(a.get_peers([9; 20]).await.len(), 1);
    assert_eq!(t0.elapsed(), Duration::ZERO);
    store.at_once(false);
    assert!(a.get_peers([9; 20]).await.is_empty(), "it misses all again");
    assert!(t0.elapsed() > Duration::from_millis(100), "in {:?}", t0.elapsed());
}
