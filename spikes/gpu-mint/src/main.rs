//! usage: gpu-mint [BUNDLES=41] [BITS=22] [CPU_THREADS=0 (all)] [ROUNDS=3]
//! Mints BUNDLES stamps on the CPU alone, with the GPU helper beside one CPU thread, and with the
//! GPU helper beside all CPU threads; checks that the nonces are equal; prints the times.
use std::sync::Arc;
use std::time::Instant;

use hp_crypto::{postage_bits, postage_mint_with, MintHelper};

fn main() {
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
            let ok = g1 == cpu && h == cpu && ids.iter().zip(&h).all(|(id, n)| postage_bits(id, n) >= bits);
            print!("; gpu + 1 thread {g1_s:.3} s ({:.0} M/s); gpu + {threads} threads {h_s:.3} s ({:.0} M/s); same nonces: {ok}", tries as f64 / g1_s / 1e6, tries as f64 / h_s / 1e6);
        }
        println!();
    }
}
