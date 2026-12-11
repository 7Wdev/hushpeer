//! Reproduces HLD T1 (primitive costs), T3 (multi-carrier delivery) and T4 (RaptorQ)
//! (`docs/spec/M0-wire-and-crypto.md` §8). `--check` exits 1 if a gated primitive is slower than
//! 3× its reference (HLD §4; M0 approval Q5). `--no-gate` prints the T1 table without pass/fail
//! (for runs on cores the references were not measured on, such as the phone's cores 0–1).
//! `--quick` skips T3 and T4. `--m1a-only` runs only the M1a rows (identity and storage,
//! `src/m1a.rs`), `--m1b-only` only the M1b rows (sessions, `src/m1b.rs`), `--m2-only` the M2 rows,
//! `--m4-only` the M4 rows (internet, on the simulated internet: `src/m4.rs`); `--dir <path>` sets
//! the M1 rows' scratch directory (default: the OS temp directory).

#![forbid(unsafe_code)]

mod m1a;
mod m1b;
mod m2;
mod m4;

use std::hint::black_box;
use std::time::Instant;

use hp_crypto::bench_api::{self, Ed, MlDsa, MlKem, X25519};
use hp_crypto::labels;
use hp_crypto::test_rng::TestRng;
use hp_crypto::{hqc, kdf, AikSigningKey, HybridSigningKey, SecretBytes, XWingKeyPair, XwhSecretKey};

use rand_core::Rng;

// ------------------------------------------------------------------------------- timing

/// Median over `rounds` batches of `iters` calls, µs per call.
fn median_us(iters: u32, rounds: usize, mut f: impl FnMut()) -> f64 {
    for _ in 0..iters.min(50) {
        f();
    }
    let mut v: Vec<f64> = (0..rounds)
        .map(|_| {
            let t = Instant::now();
            for _ in 0..iters {
                f();
            }
            t.elapsed().as_secs_f64() * 1e6 / f64::from(iters)
        })
        .collect();
    v.sort_by(f64::total_cmp);
    v[rounds / 2]
}

fn arr<const N: usize>(rng: &mut TestRng) -> [u8; N] {
    let mut a = [0u8; N];
    rng.fill_bytes(&mut a);
    a
}

// ---------------------------------------------------------------------- reference figures

/// (row, desktop x86-64 reference µs, phone aarch64 reference µs, source). `None` = not gated.
struct Ref {
    x86: f64,
    arm: f64,
    src: &'static str,
}

fn reference(row: &str) -> Option<Ref> {
    let r = |x86, arm, src| Some(Ref { x86, arm, src });
    match row {
        // Spike S4 (docs/spikes/libcrux-check.md): desktop AVX2 column; phone cpu7 portable, slower of two runs.
        "ML-KEM-768 keygen" => r(9.8, 11.7, "S4"),
        "ML-KEM-768 encaps" => r(10.3, 13.5, "S4"),
        "ML-KEM-768 decaps" => r(10.8, 15.3, "S4"),
        "ML-DSA-65 sign (mean of 2000)" => r(90.9, 191.9, "S4"),
        "ML-DSA-65 verify" => r(38.2, 53.0, "S4"),
        // HLD T1: desktop column; phone big-core column.
        "X25519 DH" => r(28.0, 26.0, "T1"),
        "Ed25519 sign" => r(11.0, 9.0, "T1"),
        "Ed25519 verify" => r(21.0, 21.0, "T1"),
        "ChaCha20-Poly1305 seal 1200 B" => r(1.9, 1.5, "T1"),
        "Full handshake, both sides" => r(310.0, 250.0, "T1"),
        _ => None,
    }
}

struct Row {
    name: &'static str,
    us: f64,
}

// ------------------------------------------------------------------------------------- T1

fn t1() -> Vec<Row> {
    let mut rng = TestRng::seeded(0x7431);
    let mut rows = Vec::new();
    let mut push = |name, us| rows.push(Row { name, us });

    let seed64: [u8; 64] = arr(&mut rng);
    let m32: [u8; 32] = arr(&mut rng);
    let kem = MlKem::new(seed64, m32);
    push("ML-KEM-768 keygen", median_us(400, 15, || MlKem::keygen(seed64)));
    push("ML-KEM-768 encaps", median_us(400, 15, || kem.encaps(m32)));
    push("ML-KEM-768 decaps", median_us(400, 15, || kem.decaps()));

    let xw = XWingKeyPair::generate(&mut rng);
    let (ct, _) = xw.public.encapsulate(&mut rng);
    let mut r2 = TestRng::seeded(1);
    push("X-Wing keygen", median_us(300, 15, || {
        black_box(XWingKeyPair::generate(&mut r2));
    }));
    push("X-Wing encaps", median_us(300, 15, || {
        black_box(xw.public.encapsulate(&mut r2));
    }));
    push("X-Wing decaps", median_us(300, 15, || {
        black_box(xw.secret.decapsulate(&ct));
    }));

    let xi: [u8; 32] = arr(&mut rng);
    push("ML-DSA-65 keygen", median_us(100, 15, || MlDsa::keygen(xi)));
    let keys: Vec<MlDsa> = (0..20).map(|_| MlDsa::new(arr(&mut rng))).collect();
    let jobs: Vec<(usize, [u8; 64], [u8; 32])> = (0..2000).map(|i| (i % 20, arr(&mut rng), arr(&mut rng))).collect();
    for j in jobs.iter().take(50) {
        keys[j.0].sign(&j.1, j.2);
    }
    let t = Instant::now();
    for j in &jobs {
        keys[j.0].sign(&j.1, j.2);
    }
    push("ML-DSA-65 sign (mean of 2000)", t.elapsed().as_secs_f64() * 1e6 / jobs.len() as f64);
    assert!(keys[0].verify(), "ML-DSA verify of a fresh signature failed");
    push("ML-DSA-65 verify", median_us(200, 15, || {
        black_box(keys[0].verify());
    }));

    let x = X25519::new(arr(&mut rng));
    let peer = X25519::new(arr(&mut rng)).public();
    push("X25519 DH", median_us(400, 15, || x.dh(peer)));
    let ed = Ed::new(arr(&mut rng));
    let msg = [7u8; 64];
    push("Ed25519 sign", median_us(1000, 15, || ed.sign(&msg)));
    assert!(ed.verify());
    push("Ed25519 verify", median_us(1000, 15, || {
        black_box(ed.verify());
    }));

    let hk = HybridSigningKey::generate(&mut rng);
    let hvk = hk.verifying_key();
    let mut r3 = TestRng::seeded(2);
    push("Hybrid sign", median_us(100, 15, || {
        black_box(hk.sign(&labels::SIG_MANIFEST, &msg, &mut r3).ok());
    }));
    let hs = hk.sign(&labels::SIG_MANIFEST, &msg, &mut rng).unwrap_or_else(|_| std::process::exit(2));
    push("Hybrid verify", median_us(200, 15, || {
        black_box(hvk.verify(&labels::SIG_MANIFEST, &msg, &hs).is_ok());
    }));

    // M4c (A8; printed, not gated, spec §5.2): XWH, HQC-1 alone (the Braid rekey's KEM, via
    // hp-crypto's seam), and the AIK triple signature (Ed25519 + ML-DSA-65 + SLH-DSA-SHA2-128s).
    let mut r5 = TestRng::seeded(4);
    let xs: [u8; 32] = arr(&mut rng);
    push("XWH keygen", median_us(100, 15, || {
        black_box(XwhSecretKey::from_seed(SecretBytes::from_array(xs)).public_key());
    }));
    let xwh = XwhSecretKey::from_seed(SecretBytes::from_array(xs));
    let xwh_pk = xwh.public_key();
    let (xwh_ct, _) = xwh_pk.encapsulate(&mut rng).unwrap_or_else(|_| std::process::exit(2));
    push("XWH encaps", median_us(100, 15, || {
        black_box(xwh_pk.encapsulate(&mut r5).ok());
    }));
    push("XWH decaps", median_us(100, 15, || {
        black_box(xwh.decapsulate(&xwh_ct));
    }));
    let hs_seed = SecretBytes::<{ hp_crypto::params::HQC_SEED_LEN }>::from_array(arr(&mut rng));
    push("HQC-1 keygen", median_us(100, 15, || {
        black_box(hqc::rekey_public_key(&hs_seed));
    }));
    let hpk = hqc::rekey_public_key(&hs_seed);
    let (hct, _) = hqc::rekey_encapsulate(&hpk, &mut rng).unwrap_or_else(|_| std::process::exit(2));
    push("HQC-1 encaps", median_us(100, 15, || {
        black_box(hqc::rekey_encapsulate(&hpk, &mut r5).ok());
    }));
    push("HQC-1 decaps", median_us(100, 15, || {
        black_box(hqc::rekey_decapsulate(&hs_seed, &hct));
    }));
    let aik = AikSigningKey::from_seeds(SecretBytes::from_array(arr(&mut rng)), SecretBytes::from_array(arr(&mut rng)));
    let aik_pk = aik.public_key();
    // SLH-DSA-128s signs in hundreds of ms: one call per batch
    push("AIK triple sign", median_us(1, 7, || {
        black_box(aik.sign(&labels::SIG_MANIFEST, &msg, &mut r5).ok());
    }));
    let aik_sig = aik.sign(&labels::SIG_MANIFEST, &msg, &mut rng).unwrap_or_else(|_| std::process::exit(2));
    assert!(aik_pk.verify(&labels::SIG_MANIFEST, &msg, &aik_sig).is_ok(), "AIK verify of a fresh signature failed");
    push("AIK triple verify", median_us(20, 15, || {
        black_box(aik_pk.verify(&labels::SIG_MANIFEST, &msg, &aik_sig).is_ok());
    }));

    let key: [u8; 32] = arr(&mut rng);
    let mut buf = [0u8; 1200];
    let mut n = 0u64;
    push("ChaCha20-Poly1305 seal 1200 B", median_us(5000, 15, || {
        n += 1;
        bench_api::chacha_seal(&key, n, &mut buf);
    }));
    let mut cell = [0u8; 1008];
    push("ChaCha20-Poly1305 seal 1024 B cell", median_us(5000, 15, || {
        n += 1;
        bench_api::chacha_seal(&key, n, &mut cell);
    }));
    let b480 = [3u8; 480];
    push("BLAKE3 480 B", median_us(10000, 15, || {
        black_box(hp_crypto::hash(black_box(&b480)));
    }));
    let sk_seed = SecretBytes::<32>::random(&mut rng);
    push("HKDF-SHA-256 32 B", median_us(5000, 15, || {
        black_box(kdf::<32>(&labels::SESSION_SETUP, sk_seed.expose_secret(), b""));
    }));
    let mut r4 = TestRng::seeded(3);
    push("Full handshake, both sides", median_us(100, 15, || bench_api::hlink_handshake(&mut r4)));
    rows
}

// ------------------------------------------------------------------------------------- T3

fn t3() {
    println!();
    println!("T3  multi-carrier delivery (10 000 trials per cell, median carriers / bytes received ÷ object size; spec §8.2)");
    println!("{:<12} {:>22} {:>22} {:>22}", "K, C", "uncoded, random", "uncoded, round-robin", "fountain-coded");
    let mut rng = TestRng::seeded(0x7433);
    for (k, c) in [(512usize, 32usize), (2048, 64)] {
        let trials = 10_000;
        let mut random = Vec::with_capacity(trials);
        let mut rr = Vec::with_capacity(trials);
        let mut idx: Vec<usize> = (0..k).collect();
        let mut have = vec![false; k];
        for _ in 0..trials {
            // Random: each carrier holds C distinct pieces, uniform.
            have.iter_mut().for_each(|h| *h = false);
            let (mut covered, mut carriers) = (0, 0);
            while covered < k {
                carriers += 1;
                for i in 0..c {
                    let j = i + (rng.next_u64() as usize) % (k - i);
                    idx.swap(i, j);
                    if !have[idx[i]] {
                        have[idx[i]] = true;
                        covered += 1;
                    }
                }
            }
            random.push(carriers);
            // Round-robin: K/C distinct assignments, drawn uniformly with replacement.
            let classes = k / c;
            let mut seen = vec![false; classes];
            let (mut got, mut carriers) = (0, 0);
            while got < classes {
                carriers += 1;
                let cl = (rng.next_u64() as usize) % classes;
                if !seen[cl] {
                    seen[cl] = true;
                    got += 1;
                }
            }
            rr.push(carriers);
        }
        random.sort_unstable();
        rr.sort_unstable();
        let med = |v: &Vec<usize>| v[v.len() / 2];
        let fountain = (k + 2).div_ceil(c);
        let cell = |n: usize| format!("{n} ({:.2}×)", (n * c) as f64 / k as f64);
        println!("{:<12} {:>22} {:>22} {:>22}", format!("{k}, {c}"), cell(med(&random)), cell(med(&rr)), cell(fountain));
    }
    println!("HLD T3:      512, 32 → 104 (6.5×) / 48 (3.0×) / 17 (1.06×);  2048, 64 → 254 (7.9×) / 106 (3.3×) / 33 (1.03×)");
}

// ------------------------------------------------------------------------------------- T4

fn t4() {
    use raptorq::{Decoder, Encoder};
    println!();
    println!("T4  RaptorQ (raptorq 2.0.2), decoding from repair symbols only (median of 15 timings; overhead over 100 seeds)");
    println!("{:<22} {:>6} {:>12} {:>12} {:>22}", "object, symbol", "K", "encode ms", "decode ms", "symbols needed − K");
    for (size, sym) in [(256 * 1024usize, 480u16), (1024 * 1024, 1152), (256 * 1024, 320)] {
        let mut rng = TestRng::seeded(size as u64 ^ u64::from(sym));
        let mut data = vec![0u8; size];
        rng.fill_bytes(&mut data);
        let k = size.div_ceil(usize::from(sym));
        let mut enc_t = Vec::new();
        let mut dec_t = Vec::new();
        let mut overheads = Vec::new();
        for seed in 0..100u32 {
            if seed > 0 {
                rng.fill_bytes(&mut data);
            }
            let t = Instant::now();
            let enc = Encoder::with_defaults(&data, sym);
            let blocks = enc.get_block_encoders();
            let packets: Vec<_> = blocks.iter().flat_map(|b| b.repair_packets(seed * 7919, (k + 20) as u32)).collect();
            let te = t.elapsed().as_secs_f64() * 1e3;
            let t = Instant::now();
            let mut dec = Decoder::new(enc.get_config());
            let mut used = 0usize;
            let mut out = None;
            for p in packets {
                used += 1;
                if let Some(o) = dec.decode(p) {
                    out = Some(o);
                    break;
                }
            }
            let td = t.elapsed().as_secs_f64() * 1e3;
            assert_eq!(out.as_deref(), Some(&data[..]), "RaptorQ decode failed");
            if seed < 15 {
                enc_t.push(te);
                dec_t.push(td);
            }
            overheads.push(used as i64 - (k as i64) * blocks.len() as i64);
        }
        enc_t.sort_by(f64::total_cmp);
        dec_t.sort_by(f64::total_cmp);
        overheads.sort_unstable();
        let (lo, hi) = (overheads[0], overheads[overheads.len() - 1]);
        let zero = overheads.iter().filter(|&&o| o == 0).count();
        println!(
            "{:<22} {:>6} {:>12.2} {:>12.2} {:>22}",
            format!("{} KiB, {} B", size / 1024, sym),
            k,
            enc_t[7],
            dec_t[7],
            format!("{lo}..{hi} ({zero}/100 at 0)")
        );
    }
    println!("HLD T4:      256 KiB / 480 B decodes in 1.0 ms (desktop), 6.0 ms (phone); 1 MiB / 1152 B in 9.8 ms (phone); K to K+1 symbols");
}

// ----------------------------------------------------------------------------------- main

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let check = args.iter().any(|a| a == "--check");
    let quick = args.iter().any(|a| a == "--quick");
    let no_gate = args.iter().any(|a| a == "--no-gate");
    if check && no_gate {
        eprintln!("--check and --no-gate cannot be combined");
        std::process::exit(2);
    }
    let arm = cfg!(target_arch = "aarch64");
    println!("hp-bench  target {}-{}  lattice backend: {}", std::env::consts::ARCH, std::env::consts::OS, hp_crypto::lattice_backend());
    let dir = args.iter().position(|a| a == "--dir").and_then(|i| args.get(i + 1)).map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    if args.iter().any(|a| a == "--m1a-only") {
        m1a::run(&dir);
        return;
    }
    if args.iter().any(|a| a == "--m1b-only") {
        m1b::run(&dir);
        return;
    }
    if args.iter().any(|a| a == "--m2-only") {
        m2::run();
        return;
    }
    if args.iter().any(|a| a == "--m4-only") {
        m4::run(quick);
        return;
    }
    println!();
    println!("T1  primitive costs, µs per call (single thread; median of 15 batches unless stated)");
    let rows = t1();
    let mut failed = Vec::new();
    if no_gate {
        println!("{:<36} {:>10}", "operation", "measured");
        for r in &rows {
            println!("{:<36} {:>10.2}", r.name, r.us);
        }
    } else {
        println!("{:<36} {:>10} {:>11} {:>7} {:>8}", "operation", "measured", "reference", "ratio", "gate");
    }
    for r in rows.iter().filter(|_| !no_gate) {
        match reference(r.name) {
            Some(rf) => {
                let refv = if arm { rf.arm } else { rf.x86 };
                let ratio = r.us / refv;
                let ok = ratio <= 3.0;
                if !ok {
                    failed.push(r.name);
                }
                println!("{:<36} {:>10.2} {:>7.1} {:<3} {:>6.2}× {:>8}", r.name, r.us, refv, rf.src, ratio, if ok { "ok" } else { "FAIL" });
            }
            None => println!("{:<36} {:>10.2} {:>11} {:>7} {:>8}", r.name, r.us, "—", "", "not gated"),
        }
    }
    let us = |n: &str| rows.iter().find(|r| r.name == n).map_or(f64::NAN, |r| r.us);
    println!();
    println!("Derived per-hop costs (HLD T1 conclusions b, c):");
    println!("  stateless PQ onion layer: X-Wing ciphertext 1120 B per hop, 3360 B for 3 hops, against a 512 B S frame (491 B body)");
    println!("  = {} S frames per hop just for the KEM; hybrid signature 3373 B = {} S frames", 1120usize.div_ceil(491), 3373usize.div_ceil(491));
    println!("  symmetric per cell and hop (ChaCha20-Poly1305 over a 1024 B cell): {:.2} µs", us("ChaCha20-Poly1305 seal 1024 B cell"));
    m1a::run(&dir);
    m1b::run(&dir);
    m2::run();
    m4::run(quick);
    if !quick {
        t3();
        t4();
    }
    println!();
    if no_gate {
        println!("check: not evaluated (--no-gate)");
    } else if failed.is_empty() {
        println!("check: all gated rows within 3× of their reference");
    } else {
        println!("check: FAILED rows (> 3× reference): {}", failed.join(", "));
    }
    if check && !failed.is_empty() {
        std::process::exit(1);
    }
}
