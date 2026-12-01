//! Spike S7: sizes and timings of HQC and SLH-DSA against libcrux ML-KEM-768 / ML-DSA-65.
//! Usage: pq-diversity [--quick]

use std::hint::black_box;
use std::time::{Duration, Instant};

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

/// Runs `f` until `budget` has passed and at least `min` samples exist; returns the median.
fn time<T>(name: &str, budget: Duration, min: usize, mut f: impl FnMut() -> T) -> Duration {
    for _ in 0..2 {
        black_box(f());
    }
    let mut s = Vec::new();
    let start = Instant::now();
    while s.len() < min || (start.elapsed() < budget && s.len() < 2000) {
        let t = Instant::now();
        black_box(f());
        s.push(t.elapsed());
    }
    let n = s.len();
    let m = median(s);
    println!("{name:44} {:>12.1} us   (n={n})", m.as_secs_f64() * 1e6);
    m
}

fn frames(b: usize) -> f64 {
    b as f64 / 1024.0
}

fn size(name: &str, b: usize) {
    println!("{name:44} {b:>7} B  {:>6.2} M frames", frames(b));
}

macro_rules! hqc {
    ($label:literal, $ty:ty, $budget:expr) => {{
        let mut rng = rand::rng();
        let (ek, dk) = <$ty>::generate_key(&mut rng);
        let (ct, ss) = ek.encapsulate(&mut rng);
        assert!(dk.decapsulate(&ct) == ss);
        size(concat!($label, " public key"), ek.as_ref().len());
        size(concat!($label, " secret key (as stored by crate)"), dk.as_ref().len());
        size(concat!($label, " ciphertext"), ct.as_ref().len());
        size(concat!($label, " shared secret"), ss.as_ref().len());
        time(concat!($label, " keygen"), $budget, 10, || <$ty>::generate_key(&mut rng));
        time(concat!($label, " encaps"), $budget, 10, || ek.encapsulate(&mut rng));
        time(concat!($label, " decaps"), $budget, 10, || dk.decapsulate(&ct));
    }};
}

macro_rules! fips205_set {
    ($label:literal, $m:ident, $budget:expr, $min:expr) => {{
        use fips205::traits::{SerDes, Signer, Verifier};
        let (pk, sk) = fips205::$m::try_keygen().unwrap();
        let msg = [7u8; 64];
        let sig = sk.try_sign(&msg, b"", true).unwrap();
        assert!(pk.verify(&msg, &sig, b""));
        size(concat!($label, " public key"), pk.clone().into_bytes().len());
        size(concat!($label, " signature"), sig.len());
        time(concat!($label, " keygen (fips205)"), $budget, $min, || fips205::$m::try_keygen().unwrap());
        time(concat!($label, " sign (fips205, hedged)"), $budget, $min, || sk.try_sign(&msg, b"", true).unwrap());
        time(concat!($label, " verify (fips205)"), $budget, 10, || pk.verify(&msg, &sig, b""));
    }};
}

macro_rules! rc_set {
    ($label:literal, $p:ty, $budget:expr, $min:expr) => {{
        let mut rng = rand::rng();
        let sk = slh_dsa::SigningKey::<$p>::new(&mut rng);
        let vk = slh_dsa::signature::Keypair::verifying_key(&sk);
        let msg = [7u8; 64];
        let r = [9u8; 32];
        let n = 16; // n of every 128-bit set
        let sig = sk.try_sign_with_context(&msg, b"", Some(&r[..n])).unwrap();
        assert!(vk.try_verify_with_context(&msg, b"", &sig).is_ok());
        time(concat!($label, " sign (RustCrypto slh-dsa)"), $budget, $min, || {
            sk.try_sign_with_context(&msg, b"", Some(&r[..n])).unwrap()
        });
        time(concat!($label, " verify (RustCrypto slh-dsa)"), $budget, 10, || vk.try_verify_with_context(&msg, b"", &sig).is_ok());
    }};
}

fn main() {
    let quick = std::env::args().any(|a| a == "--quick");
    let b = Duration::from_millis(if quick { 300 } else { 2000 });
    let slow_min = if quick { 3 } else { 11 };

    let hqc_only = std::env::args().any(|a| a == "--hqc");
    if hqc_only {
        println!("== HQC only (hqc-kem as linked)");
        hqc!("HQC-128", hqc_kem::Hqc128, b);
        hqc!("HQC-192", hqc_kem::Hqc192, b);
        hqc!("HQC-256", hqc_kem::Hqc256, b);
        return;
    }
    println!("== baseline: libcrux 0.0.12 (portable/auto as built)");
    {
        use libcrux_ml_kem::mlkem768;
        let kp = mlkem768::generate_key_pair([1u8; 64]);
        let (ct, _ss) = mlkem768::encapsulate(kp.public_key(), [2u8; 32]);
        size("ML-KEM-768 public key", kp.public_key().as_slice().len());
        size("ML-KEM-768 ciphertext", ct.as_slice().len());
        time("ML-KEM-768 keygen", b, 10, || mlkem768::generate_key_pair([1u8; 64]));
        time("ML-KEM-768 encaps", b, 10, || mlkem768::encapsulate(kp.public_key(), [2u8; 32]));
        time("ML-KEM-768 decaps", b, 10, || mlkem768::decapsulate(kp.private_key(), &ct));
    }
    {
        use libcrux_ml_dsa::ml_dsa_65;
        let kp = ml_dsa_65::generate_key_pair([3u8; 32]);
        let msg = [7u8; 64];
        let sig = ml_dsa_65::sign(&kp.signing_key, &msg, b"", [4u8; 32]).unwrap();
        size("ML-DSA-65 public key", kp.verification_key.as_slice().len());
        size("ML-DSA-65 signature", sig.as_slice().len());
        time("ML-DSA-65 sign", b, 10, || ml_dsa_65::sign(&kp.signing_key, &msg, b"", [4u8; 32]));
        time("ML-DSA-65 verify", b, 10, || ml_dsa_65::verify(&kp.verification_key, &msg, b"", &sig));
    }

    println!("== HQC (hqc-kem 0.1.0-rc.0, RustCrypto)");
    hqc!("HQC-128", hqc_kem::Hqc128, b);
    hqc!("HQC-192", hqc_kem::Hqc192, b);
    hqc!("HQC-256", hqc_kem::Hqc256, b);

    println!("== SLH-DSA (fips205 0.5.0; RustCrypto slh-dsa 0.2.0-rc.5)");
    fips205_set!("SLH-DSA-SHA2-128s", slh_dsa_sha2_128s, b, slow_min);
    rc_set!("SLH-DSA-SHA2-128s", slh_dsa::Sha2_128s, b, slow_min);
    fips205_set!("SLH-DSA-SHA2-128f", slh_dsa_sha2_128f, b, slow_min);
    rc_set!("SLH-DSA-SHA2-128f", slh_dsa::Sha2_128f, b, slow_min);
    fips205_set!("SLH-DSA-SHAKE-128s", slh_dsa_shake_128s, b, slow_min);
    rc_set!("SLH-DSA-SHAKE-128s", slh_dsa::Shake128s, b, slow_min);
    fips205_set!("SLH-DSA-SHAKE-128f", slh_dsa_shake_128f, b, slow_min);
    rc_set!("SLH-DSA-SHAKE-128f", slh_dsa::Shake128f, b, slow_min);
}
