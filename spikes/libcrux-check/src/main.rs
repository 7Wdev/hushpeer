//! Spike S4: libcrux-ml-kem / libcrux-ml-dsa round trips, cross-check against RustCrypto,
//! and timings next to HLD T1. Throw-away code.

use std::hint::black_box;
use std::time::Instant;

use libcrux_ml_dsa::ml_dsa_65 as lc_dsa;
use libcrux_ml_kem::mlkem768 as lc_kem;

fn rnd<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    rand::fill(&mut b[..]);
    b
}

/// Median of `rounds` batches, each `iters` calls; result in microseconds per call.
fn time_us<F: FnMut()>(iters: u32, rounds: usize, mut f: F) -> f64 {
    for _ in 0..iters {
        f();
    }
    let mut v: Vec<f64> = (0..rounds)
        .map(|_| {
            let t = Instant::now();
            for _ in 0..iters {
                f();
            }
            t.elapsed().as_secs_f64() * 1e6 / iters as f64
        })
        .collect();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[rounds / 2]
}

fn check(name: &str, ok: bool, failures: &mut u32) {
    println!("  [{}] {name}", if ok { "ok" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn round_trips(failures: &mut u32) {
    println!("Round trips and cross-checks");

    // ---- ML-KEM-768 ----
    let seed: [u8; 64] = rnd();
    let kp = lc_kem::generate_key_pair(seed);
    let m: [u8; 32] = rnd();
    let (ct, ss_enc) = lc_kem::encapsulate(kp.public_key(), m);
    let ss_dec = lc_kem::decapsulate(kp.private_key(), &ct);
    check("ML-KEM-768 encaps/decaps agree", ss_enc == ss_dec, failures);
    check(
        "ML-KEM-768 sizes 1184/1088/32",
        kp.public_key().as_slice().len() == 1184 && ct.as_slice().len() == 1088 && ss_enc.len() == 32,
        failures,
    );
    check("ML-KEM-768 public key validates", lc_kem::validate_public_key(kp.public_key()), failures);
    let mut bad = ct.as_slice().to_owned();
    bad[17] ^= 1;
    let bad_ct = lc_kem::MlKem768Ciphertext::from(<[u8; 1088]>::try_from(&bad[..]).unwrap());
    check(
        "ML-KEM-768 altered ciphertext -> different secret (implicit rejection)",
        lc_kem::decapsulate(kp.private_key(), &bad_ct) != ss_enc,
        failures,
    );

    // Cross-implementation: RustCrypto ml-kem, same 64-byte seed d||z and same m.
    {
        use ml_kem::{Decapsulate, KeyExport, ml_kem_768};
        let rc_dk = ml_kem_768::DecapsulationKey::from_seed(seed.into());
        let rc_ek = rc_dk.encapsulation_key();
        check(
            "ML-KEM-768 public key identical to RustCrypto from the same seed",
            rc_ek.to_bytes().as_slice() == kp.public_key().as_slice(),
            failures,
        );
        let (rc_ct, rc_ss) = rc_ek.encapsulate_deterministic(&m.into());
        check(
            "ML-KEM-768 ciphertext and secret identical to RustCrypto for the same m",
            rc_ct.as_slice() == ct.as_slice() && rc_ss.as_slice() == ss_enc.as_slice(),
            failures,
        );
        check(
            "ML-KEM-768 RustCrypto decapsulates libcrux ciphertext",
            rc_dk.decapsulate(&rc_ct).as_slice() == ss_enc.as_slice(),
            failures,
        );
    }

    // ---- ML-DSA-65 ----
    let xi: [u8; 32] = rnd();
    let skp = lc_dsa::generate_key_pair(xi);
    let msg = b"hushpeer spike S4";
    let ctx = b"hushpeer/v1/test";
    let sig = lc_dsa::sign(&skp.signing_key, msg, ctx, rnd()).expect("sign");
    check(
        "ML-DSA-65 sign/verify",
        lc_dsa::verify(&skp.verification_key, msg, ctx, &sig).is_ok(),
        failures,
    );
    check(
        "ML-DSA-65 sizes 1952/3309",
        skp.verification_key.as_slice().len() == 1952 && sig.as_slice().len() == 3309,
        failures,
    );
    check(
        "ML-DSA-65 wrong message rejected",
        lc_dsa::verify(&skp.verification_key, b"other", ctx, &sig).is_err(),
        failures,
    );
    check(
        "ML-DSA-65 wrong context rejected",
        lc_dsa::verify(&skp.verification_key, msg, b"other", &sig).is_err(),
        failures,
    );
    let mut bsig = *sig.as_ref();
    bsig[100] ^= 1;
    let bsig = lc_dsa::MLDSA65Signature::new(bsig);
    check(
        "ML-DSA-65 altered signature rejected",
        lc_dsa::verify(&skp.verification_key, msg, ctx, &bsig).is_err(),
        failures,
    );

    // Cross-implementation: RustCrypto ml-dsa from the same xi; deterministic signing (rnd = 0).
    {
        use ml_dsa::{MlDsa65, Signature, SigningKey, VerifyingKey};
        let rc_sk = SigningKey::<MlDsa65>::from_seed(&xi.into());
        let rc_vk = rc_sk.expanded_key().verifying_key();
        check(
            "ML-DSA-65 verification key identical to RustCrypto from the same seed",
            rc_vk.encode().as_slice() == skp.verification_key.as_slice(),
            failures,
        );
        let lc_det = lc_dsa::sign(&skp.signing_key, msg, ctx, [0u8; 32]).expect("sign");
        let rc_det = rc_sk.expanded_key().sign_deterministic(msg, ctx).expect("rc sign");
        check(
            "ML-DSA-65 deterministic signature identical to RustCrypto",
            rc_det.encode().as_slice() == lc_det.as_slice(),
            failures,
        );
        let rc_sig = Signature::<MlDsa65>::decode(sig.as_ref().into()).expect("decode");
        let rc_vk2 = VerifyingKey::<MlDsa65>::decode(skp.verification_key.as_ref().into());
        check(
            "ML-DSA-65 RustCrypto verifies libcrux hedged signature",
            rc_vk2.verify_with_context(msg, ctx, &rc_sig),
            failures,
        );
    }
}

/// Mean µs per call over `n` calls, each with a fresh input from `mk` (built outside the timer).
fn mean_us<T, F: FnMut(&T)>(inputs: &[T], mut f: F) -> f64 {
    let t = Instant::now();
    for x in inputs {
        f(x);
    }
    t.elapsed().as_secs_f64() * 1e6 / inputs.len() as f64
}

fn timings() {
    println!();
    println!(
        "libcrux runtime dispatch: simd256 (AVX2) = {}, simd128 (NEON) = {}",
        libcrux_platform::simd256_support(),
        libcrux_platform::simd128_support()
    );
    println!("Timings, µs per call. KEM, keygen, verify: median of 15 batches.");
    println!("ML-DSA sign: mean over 2000 signatures with distinct keys/randomness (rejection loop varies).");
    println!("{:<30} {:>10} {:>12} {:>12}", "operation", "libcrux", "lc portable", "RustCrypto");
    let row = |name: &str, a: f64, b: f64, c: f64| println!("{name:<30} {a:>10.1} {b:>12.1} {c:>12.1}");

    let s64: [u8; 64] = rnd();
    let m32: [u8; 32] = rnd();
    let kp = lc_kem::generate_key_pair(s64);
    let (ct, _) = lc_kem::encapsulate(kp.public_key(), m32);

    use ml_kem::{Decapsulate, ml_kem_768};
    let rc_dk = ml_kem_768::DecapsulationKey::from_seed(s64.into());
    let rc_ek = rc_dk.encapsulation_key().clone();
    let (rc_ct, _) = rc_ek.encapsulate_deterministic(&m32.into());

    row(
        "ML-KEM-768 keygen",
        time_us(400, 15, || { black_box(lc_kem::generate_key_pair(black_box(s64))); }),
        time_us(400, 15, || { black_box(lc_kem::portable::generate_key_pair(black_box(s64))); }),
        time_us(400, 15, || { black_box(ml_kem_768::DecapsulationKey::from_seed(black_box(s64).into())); }),
    );
    row(
        "ML-KEM-768 encaps",
        time_us(400, 15, || { black_box(lc_kem::encapsulate(kp.public_key(), black_box(m32))); }),
        time_us(400, 15, || { black_box(lc_kem::portable::encapsulate(kp.public_key(), black_box(m32))); }),
        time_us(400, 15, || { black_box(rc_ek.encapsulate_deterministic(&black_box(m32).into())); }),
    );
    row(
        "ML-KEM-768 decaps",
        time_us(400, 15, || { black_box(lc_kem::decapsulate(kp.private_key(), black_box(&ct))); }),
        time_us(400, 15, || { black_box(lc_kem::portable::decapsulate(kp.private_key(), black_box(&ct))); }),
        time_us(400, 15, || { black_box(rc_dk.decapsulate(black_box(&rc_ct))); }),
    );

    use ml_dsa::{MlDsa65, SigningKey};
    let xi: [u8; 32] = rnd();
    let msg = [7u8; 64];
    row(
        "ML-DSA-65 keygen",
        time_us(100, 15, || { black_box(lc_dsa::generate_key_pair(black_box(xi))); }),
        time_us(100, 15, || { black_box(lc_dsa::portable::generate_key_pair(black_box(xi))); }),
        time_us(100, 15, || { black_box(SigningKey::<MlDsa65>::from_seed(&black_box(xi).into())); }),
    );

    // Sign: 20 keys x 100 (message, randomness) pairs, identical inputs for every implementation.
    let keys: Vec<[u8; 32]> = (0..20).map(|_| rnd()).collect();
    let lc_keys: Vec<_> = keys.iter().map(|k| lc_dsa::generate_key_pair(*k)).collect();
    let rc_keys: Vec<_> = keys.iter().map(|k| SigningKey::<MlDsa65>::from_seed(&(*k).into())).collect();
    let jobs: Vec<(usize, [u8; 64], [u8; 32])> =
        (0..2000).map(|i| (i % 20, rnd(), rnd())).collect();
    // warm-up
    for j in jobs.iter().take(50) {
        black_box(lc_dsa::sign(&lc_keys[j.0].signing_key, &j.1, b"", j.2).ok());
    }
    let lc_sign = mean_us(&jobs, |j| { black_box(lc_dsa::sign(&lc_keys[j.0].signing_key, &j.1, b"", j.2).ok()); });
    let lp_sign = mean_us(&jobs, |j| { black_box(lc_dsa::portable::sign(&lc_keys[j.0].signing_key, &j.1, b"", j.2).ok()); });
    // RustCrypto deterministic signing (rnd = 0) is what its API offers without an RNG; the message
    // varies, so the rejection-loop count varies just as much.
    let rc_sign = mean_us(&jobs, |j| { black_box(rc_keys[j.0].expanded_key().sign_deterministic(&j.1, b"").ok()); });
    row("ML-DSA-65 sign (64 B msg)", lc_sign, lp_sign, rc_sign);

    let skp = &lc_keys[0];
    let sig = lc_dsa::sign(&skp.signing_key, &msg, b"", rnd()).unwrap();
    let rc_vk = rc_keys[0].expanded_key().verifying_key();
    let rc_sig = rc_keys[0].expanded_key().sign_deterministic(&msg, b"").unwrap();
    row(
        "ML-DSA-65 verify (64 B msg)",
        time_us(200, 15, || { black_box(lc_dsa::verify(&skp.verification_key, black_box(&msg), b"", &sig).is_ok()); }),
        time_us(200, 15, || { black_box(lc_dsa::portable::verify(&skp.verification_key, black_box(&msg), b"", &sig).is_ok()); }),
        time_us(200, 15, || { black_box(rc_vk.verify_with_context(black_box(&msg), b"", &rc_sig)); }),
    );
}

fn main() {
    println!("libcrux-check: target {} / {}", std::env::consts::ARCH, std::env::consts::OS);
    #[cfg(target_arch = "x86_64")]
    println!(
        "  cpu avx2: {}",
        std::arch::is_x86_feature_detected!("avx2")
    );
    let mut failures = 0;
    round_trips(&mut failures);
    if std::env::args().any(|a| a == "--no-bench") {
    } else {
        timings();
    }
    println!();
    if failures == 0 {
        println!("RESULT: all checks passed");
    } else {
        println!("RESULT: {failures} check(s) FAILED");
        std::process::exit(1);
    }
}
