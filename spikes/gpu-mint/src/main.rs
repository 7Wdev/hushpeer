//! usage: gpu-mint [BUNDLES=41] [BITS=22] [CPU_THREADS=0 (all)] [ROUNDS=3]
//! Mints BUNDLES stamps on the CPU alone, with the GPU helper beside one CPU thread, with the GPU
//! helper beside all CPU threads (one search at a time), and as one burst with the GPU helper
//! beside all CPU threads (`PostageBurst`, each bundle's successor as `next`, options g+j);
//! checks that the nonces are equal; prints the times.
//!
//! usage: gpu-mint sweep [CALLS=20]
//! Times the GPU's calls at spans 2^16 … 2^22 (calls that cannot hit) and fits time = fixed +
//! nonces / rate: `fixed` is the time per call the GPU spends outside the shader (submit, wait,
//! read back, the next call's setup), the case for keeping two calls in flight (option g).
use std::sync::Arc;
use std::time::Instant;

use hp_crypto::{postage_bits, postage_mint_with, MintHelper, PostageBurst};

fn main() {
    if std::env::args().nth(1).as_deref() == Some("sweep") {
        return sweep(std::env::args().nth(2).and_then(|a| a.parse().ok()).unwrap_or(20));
    }
    let arg = |k: usize, d: u32| std::env::args().nth(k).and_then(|a| a.parse().ok()).unwrap_or(d);
    let (bundles, bits, threads, rounds) = (arg(1, 41), arg(2, 22), arg(3, 0) as usize, arg(4, 3));
    let threads = if threads == 0 { std::thread::available_parallelism().map_or(1, |n| n.get()) } else { threads };
    let t = Instant::now();
    let gpu = hp_mint_gpu::probe();
    let probe_s = t.elapsed().as_secs_f64();
    match &gpu {
        Some(g) => println!("gpu: {}; probe {probe_s:.3} s; {:.1} M tries/s in calls of 2^{}", g.name(), g.rate() / 1e6, g.span().trailing_zeros()),
        None => println!("gpu: none usable (probe {probe_s:.3} s)"),
    }
    let helper = gpu.clone().map(|g| g as Arc<dyn MintHelper>);
    for round in 0..rounds {
        let ids: Vec<[u8; 16]> = (0..bundles).map(|k| core::array::from_fn(|i| (k as u8).wrapping_mul(37) ^ (i as u8).wrapping_mul(101) ^ (round as u8).wrapping_mul(89) ^ 0x5a)).collect();
        let run = |threads: usize, h: Option<Arc<dyn MintHelper>>| {
            let t = Instant::now();
            let n: Vec<[u8; 8]> = ids.iter().map(|id| postage_mint_with(id, bits as u8, threads, h.clone()).unwrap()).collect();
            (t.elapsed().as_secs_f64(), n)
        };
        let (cpu_s, cpu) = run(threads, None);
        let tries: u64 = cpu.iter().map(|n| u64::from_be_bytes(*n) + 1).sum();
        print!("round {round}: {bundles} stamps at {bits} bits, {:.1} M tries: cpu x{threads} {cpu_s:.3} s ({:.0} M/s)", tries as f64 / 1e6, tries as f64 / cpu_s / 1e6);
        if helper.is_some() {
            let (g1_s, g1) = run(1, helper.clone());
            let (h_s, h) = run(threads, helper.clone());
            let t = Instant::now();
            let mut burst = PostageBurst::with(bits as u8, threads, helper.clone()).unwrap();
            let b: Vec<[u8; 8]> = ids.iter().enumerate().map(|(k, id)| burst.mint(id, ids.get(k + 1))).collect();
            drop(burst);
            let b_s = t.elapsed().as_secs_f64();
            let ok = g1 == cpu && h == cpu && b == cpu && ids.iter().zip(&b).all(|(id, n)| postage_bits(id, n) >= bits);
            print!(
                "; gpu + 1 thread {g1_s:.3} s ({:.0} M/s); gpu + {threads} threads {h_s:.3} s ({:.0} M/s); gpu burst + {threads} threads {b_s:.3} s ({:.0} M/s); same nonces: {ok}",
                tries as f64 / g1_s / 1e6,
                tries as f64 / h_s / 1e6,
                tries as f64 / b_s / 1e6
            );
        }
        println!();
    }
}

fn sweep(calls: u32) {
    let Some(g) = hp_mint_gpu::probe() else {
        println!("gpu: none usable");
        return;
    };
    println!("gpu: {}; {calls} calls per span", g.name());
    let mut pts = Vec::new();
    for log2 in 16..=22 {
        g.time_calls(log2, 2); // warm-up
        let Some(t) = g.time_calls(log2, calls) else {
            println!("2^{log2}: the GPU did not answer");
            return;
        };
        let n = f64::from(1u32 << log2);
        println!("2^{log2}: {:.3} ms per call, {:.0} M tries/s", t * 1e3, n / t / 1e6);
        pts.push((n, t));
    }
    // least squares: t = a + n / r
    let k = pts.len() as f64;
    let (sn, st) = pts.iter().fold((0.0, 0.0), |(a, b), (n, t)| (a + n, b + t));
    let (mn, mt) = (sn / k, st / k);
    let (sxy, sxx) = pts.iter().fold((0.0, 0.0), |(a, b), (n, t)| (a + (n - mn) * (t - mt), b + (n - mn) * (n - mn)));
    let slope = sxy / sxx;
    let fixed = mt - slope * mn;
    println!("fit: fixed {:.3} ms per call, shader rate {:.0} M tries/s", fixed * 1e3, 1.0 / slope / 1e6);
    if let Some(t) = pts.iter().find(|(n, _)| *n == f64::from(1u32 << g.span().trailing_zeros())).map(|p| p.1) {
        println!("at the probe's span 2^{}: {:.0} % of each call is outside the shader", g.span().trailing_zeros(), 100.0 * fixed / t);
    }
}
