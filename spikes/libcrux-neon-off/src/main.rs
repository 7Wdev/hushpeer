//! Equivalence of incremental and one-shot ML-KEM-768, and timings of the incremental calls.
use std::hint::black_box;
use std::time::Instant;

use libcrux_ml_kem::mlkem768 as k;
use libcrux_ml_kem::mlkem768::incremental as inc;

fn xorshift(s: &mut u64) -> u8 {
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    (*s >> 24) as u8
}

fn fill<const N: usize>(s: &mut u64) -> [u8; N] {
    let mut a = [0u8; N];
    for b in a.iter_mut() {
        *b = xorshift(s);
    }
    a
}

fn time<F: FnMut()>(label: &str, iters: usize, mut f: F) {
    for _ in 0..iters / 10 {
        f();
    }
    let mut v = Vec::with_capacity(9);
    for _ in 0..9 {
        let t = Instant::now();
        for _ in 0..iters {
            f();
        }
        v.push(t.elapsed().as_secs_f64() * 1e6 / iters as f64);
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!("{label:<44} {:>8.2} µs (median of 9 runs of {iters})", v[4]);
}

fn main() {
    println!("build: LIBCRUX_DISABLE_SIMD128 = {:?}", option_env!("S_DISABLE"));
    println!("cpu: simd128_support() = {}", libcrux_platform::simd128_support());
    // Equivalence: incremental (from_seed, encapsulate1, encapsulate2, decapsulate_incremental_key)
    // against one-shot (generate_key_pair, encapsulate, decapsulate), same seeds.
    let mut s: u64 = 0x2545F4914F6CDD1D;
    let n = 1000;
    let mut bad = 0;
    for _ in 0..n {
        let seed: [u8; 64] = fill(&mut s);
        let m: [u8; 32] = fill(&mut s);
        let one = k::generate_key_pair(seed);
        let (ct, ss) = k::encapsulate(one.public_key(), m);
        let kp = inc::KeyPairBytes::from_seed(seed);
        let pk1 = kp.pk1();
        let pk2 = kp.pk2();
        // Standard encapsulation key = t (1152 B) ‖ rho (32 B); pk2 = t, pk1 = rho ‖ H(ek).
        let pk = one.public_key().as_slice();
        let ok_pk = pk[..1152] == pk2[..] && pk[1152..] == pk1[..32];
        let ok_valid = inc::validate_pk_bytes(pk1, pk2).is_ok();
        let mut st = [0u8; inc::encaps_state_len()];
        let mut ss1 = [0u8; inc::shared_secret_size()];
        let ct1 = inc::encapsulate1(pk1, m, &mut st, &mut ss1).expect("encaps1");
        let ct2 = inc::encapsulate2(&st, pk2);
        let ok_ct = ct.as_slice()[..960] == ct1.value[..] && ct.as_slice()[960..] == ct2.value[..];
        let ok_ss = ss1 == ss;
        let dss = inc::decapsulate_incremental_key(kp.as_ref(), &ct1, &ct2).expect("decaps");
        let ok_dec = dss == ss && k::decapsulate(one.private_key(), &ct) == ss;
        if !(ok_pk && ok_valid && ok_ct && ok_ss && ok_dec) {
            bad += 1;
        }
    }
    println!("equivalence over {n} random seeds: {} mismatches", bad);
    // Timings.
    let seed: [u8; 64] = fill(&mut s);
    let m: [u8; 32] = fill(&mut s);
    let kp = inc::KeyPairBytes::from_seed(seed);
    let mut st = [0u8; inc::encaps_state_len()];
    let mut ss1 = [0u8; inc::shared_secret_size()];
    let ct1 = inc::encapsulate1(kp.pk1(), m, &mut st, &mut ss1).unwrap();
    let ct2 = inc::encapsulate2(&st, kp.pk2());
    let one = k::generate_key_pair(seed);
    time("incremental KeyPairBytes::from_seed", 2000, || {
        black_box(inc::KeyPairBytes::from_seed(black_box(seed)));
    });
    time("incremental encapsulate1", 2000, || {
        let mut st = [0u8; inc::encaps_state_len()];
        let mut ss = [0u8; 32];
        black_box(inc::encapsulate1(black_box(kp.pk1()), black_box(m), &mut st, &mut ss).unwrap());
    });
    time("incremental encapsulate2", 2000, || {
        black_box(inc::encapsulate2(black_box(&st), black_box(kp.pk2())));
    });
    time("incremental decapsulate_incremental_key", 2000, || {
        black_box(inc::decapsulate_incremental_key(black_box(kp.as_ref()), &ct1, &ct2).unwrap());
    });
    time("validate_pk_bytes", 2000, || {
        black_box(inc::validate_pk_bytes(black_box(kp.pk1()), black_box(kp.pk2())).is_ok());
    });
    time("one-shot portable encapsulate (M0 path)", 2000, || {
        black_box(k::portable::encapsulate(black_box(one.public_key()), black_box(m)));
    });
    if bad != 0 {
        std::process::exit(1);
    }
}
