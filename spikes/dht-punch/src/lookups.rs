//! `dht-punch lookups [--runs N]`: how long the DHT operations that `hp-net` awaits take to
//! *finish*, for the realistic DHT model of `hp-netsim` (M4 spec §15.26).
//!
//! S1's `dht` mode timed a lookup to its first valid result. `hp-net` waits longer:
//! - `DhtApi::get_peers` collects the whole stream, so it ends when the lookup ends;
//! - `get_mutable_first` ends at the first accepted item, or at the stream's end;
//! - the invite knock announces and then looks up the same infohash on the same node.
//!
//! This mode times each of those, and lookups of keys that hold nothing. It prints durations
//! only: no addresses, no keys.

use std::time::{Duration, Instant};

use futures_lite::StreamExt;
use n0_mainline::{Dht, Id, MutableItem};

use crate::{Blinded, ms, stats};

/// A lookup that does not end within this is cut and counted at this value.
const GUARD: Duration = Duration::from_secs(60);

/// BEP-44 lookup: (time to the first item equal to `want`, or to any item when `want` is None;
/// time to the end of the stream).
async fn mutable(d: &Dht, key: &[u8; 32], want: Option<&[u8]>) -> (Option<f64>, f64) {
    let t = Instant::now();
    let mut first = None;
    let run = async {
        if let Ok(mut s) = d.get_mutable(key, None, None).await {
            while let Some(m) = s.next().await {
                if first.is_none() && want.is_none_or(|w| m.value() == w) {
                    first = Some(ms(t.elapsed()));
                }
            }
        }
    };
    let _ = tokio::time::timeout(GUARD, run).await;
    (first, ms(t.elapsed()))
}

/// BEP-5 lookup: (time to the first non-empty batch; time to the end of the stream).
async fn peers(d: &Dht, ih: Id) -> (Option<f64>, f64) {
    let t = Instant::now();
    let mut first = None;
    let run = async {
        if let Ok(mut s) = d.get_peers(ih).await {
            while let Some(v) = s.next().await {
                if first.is_none() && !v.is_empty() {
                    first = Some(ms(t.elapsed()));
                }
            }
        }
    };
    let _ = tokio::time::timeout(GUARD, run).await;
    (first, ms(t.elapsed()))
}

pub async fn run(runs: usize) {
    let t = Instant::now();
    let a = Dht::client().expect("dht a");
    let ok_a = a.bootstrapped().await.unwrap_or(false);
    let boot_a = ms(t.elapsed());
    let t = Instant::now();
    let b = Dht::client().expect("dht b");
    let ok_b = b.bootstrapped().await.unwrap_or(false);
    let boot_b = ms(t.elapsed());
    println!("bootstrap: a {boot_a:.0} ms (ok {ok_a}), b {boot_b:.0} ms (ok {ok_b})");

    let names = [
        "BEP-44 put_mutable (512 B)",
        "BEP-44 get from the other node, first valid item",
        "BEP-44 get from the other node, end of lookup",
        "BEP-44 get of an empty key, end of lookup",
        "BEP-5 announce_peer",
        "BEP-5 get_peers from the other node, first result",
        "BEP-5 get_peers from the other node, end of lookup",
        "BEP-5 get_peers by the announcing node right after, end of lookup",
        "BEP-5 get_peers of an empty infohash, end of lookup",
    ];
    let mut v: Vec<Vec<f64>> = vec![Vec::new(); names.len()];
    let mut misses = [0usize; 3];
    let seed: [u8; 32] = rand::random();
    for i in 0..runs {
        let bk = Blinded::new(seed, 2000 + i as u64);
        let value: Vec<u8> = (0..512).map(|_| rand::random::<u8>()).collect();
        let mut signable = format!("3:seqi1e1:v{}:", value.len()).into_bytes();
        signable.extend_from_slice(&value);
        let item = MutableItem::new_signed_unchecked(*bk.vk.as_bytes(), bk.sign(&signable), &value, 1, None);
        let t = Instant::now();
        let put_ok = a.put_mutable(item, None).await.is_ok();
        let put = ms(t.elapsed());
        let (g_first, g_full) = mutable(&b, bk.vk.as_bytes(), Some(&value)).await;
        let empty_key = Blinded::new(seed, 9000 + i as u64);
        let (_, g_empty) = mutable(&b, empty_key.vk.as_bytes(), None).await;

        let ih = Id::random();
        let t = Instant::now();
        let ann_ok = a.announce_peer(ih, None).await.is_ok();
        let ann = ms(t.elapsed());
        let (p_first, p_full) = peers(&b, ih).await;
        let (_, p_self) = peers(&a, ih).await;
        let (_, p_empty) = peers(&b, Id::random()).await;

        println!(
            "run {i}: put {} {put:.0} ms; get first {} full {g_full:.0} empty {g_empty:.0}; announce {} {ann:.0} ms; get_peers first {} full {p_full:.0} self {p_self:.0} empty {p_empty:.0}",
            if put_ok { "ok" } else { "FAILED" },
            g_first.map_or("none".into(), |x| format!("{x:.0}")),
            if ann_ok { "ok" } else { "FAILED" },
            p_first.map_or("none".into(), |x| format!("{x:.0}")),
        );
        if put_ok {
            v[0].push(put);
        }
        match g_first {
            Some(x) => v[1].push(x),
            None => misses[0] += 1,
        }
        v[2].push(g_full);
        v[3].push(g_empty);
        if ann_ok {
            v[4].push(ann);
        }
        match p_first {
            Some(x) => v[5].push(x),
            None => misses[1] += 1,
        }
        v[6].push(p_full);
        v[7].push(p_self);
        v[8].push(p_empty);
        if !put_ok || !ann_ok {
            misses[2] += 1;
        }
    }
    println!();
    for (n, x) in names.iter().zip(v.iter_mut()) {
        stats(n, x);
    }
    println!("not found by the other node: BEP-44 {} of {runs}, BEP-5 {} of {runs}; runs with a failed put or announce: {}", misses[0], misses[1], misses[2]);
}
