//! Checks against the official HQC v5.1.0 vectors other than the KEM KATs, for HQC-1
//! (https://gitlab.com/pqc-hqc/hqc tag v5.1.0; `./fetch_vectors.sh` puts them in `kat/` and
//! checks `kat/SHA256SUMS`; they are not committed, so these two tests are `#[ignore]`d: run
//! them with `cargo test -p hp-hqc -- --ignored`):
//!
//! - `kats/rs/hqc-1/rs.tv`: 8 scenarios x 100 samples (clean, errors in the
//!   message or parity part, exactly t errors, more than t, full corruption). Each sample is
//!   checked for the encoding and, after corruption, the syndromes, the error-locator
//!   polynomial, the error positions and the decoded message: the decoder must reproduce the
//!   reference also beyond its correction capacity.
//! - `kats/ref/hqc-1/intermediates_values`: one keygen, encapsulation and decapsulation,
//!   every intermediate value printed there that this crate computes.
#![cfg(test)]
#![allow(clippy::panic)]

extern crate std;
use std::string::String;
use std::vec::Vec;
use std::{format, vec};

use crate::params::{Buffer, HqcParams};
use crate::reed_solomon::{MAX_K, decode_internals, reed_solomon_encode};
use crate::shake::{self, SeedExpander};
use crate::{code, pke, poly, sampling};

fn hex(s: &str) -> Vec<u8> {
    let s: String = s.split_whitespace().collect();
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).expect("hex"))
        .collect()
}

fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// ---------------------------------------------------------------------------
// Reed-Solomon vectors
// ---------------------------------------------------------------------------

fn rs_vectors<P: HqcParams>(tv: &str) -> usize {
    let p = P::params();
    let mut n = 0;
    for block in tv.split("\n---") {
        let get = |name: &str| -> Option<Vec<u8>> {
            block
                .lines()
                .find_map(|l| l.trim().strip_prefix(&format!("{name} = ")).map(hex))
        };
        let (Some(message), Some(codeword), Some(corrupted), Some(syn), Some(sig), Some(pos), Some(dec)) = (
            get("message"),
            get("codeword"),
            get("corrupted"),
            get("syndromes"),
            get("sigma"),
            get("error_positions"),
            get("decoded"),
        ) else {
            continue;
        };
        let mut cdw = vec![0u8; p.n1];
        reed_solomon_encode(&mut cdw, &message, p);
        assert_eq!(cdw, codeword, "encode, sample {n}");

        let mut msg = vec![0u8; p.k];
        let mut s = [0u16; 2 * crate::params::MAX_DELTA];
        let mut g = [0u16; crate::params::MAX_DELTA + 1];
        let mut e = [0u8; MAX_K];
        decode_internals(&mut msg, &corrupted, p, &mut s, &mut g, &mut e);
        let s8: Vec<u8> = s[..2 * p.delta].iter().map(|&x| x as u8).collect();
        let g8: Vec<u8> = g[..=p.delta].iter().map(|&x| x as u8).collect();
        assert_eq!(s8, syn, "syndromes, sample {n}");
        assert_eq!(g8, sig, "sigma, sample {n}");
        assert_eq!(&e[..p.k], pos.as_slice(), "error positions, sample {n}");
        assert_eq!(msg, dec, "decoded, sample {n}");
        n += 1;
    }
    n
}

/// An official vector file from `kat/`.
fn vector_file(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("kat").join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("kat/{name}: {e} (run ./fetch_vectors.sh)"))
}

#[test]
#[ignore = "needs the official vectors in kat/ (./fetch_vectors.sh)"]
fn rs_vectors_v5_1_0() {
    assert_eq!(rs_vectors::<crate::Hqc128Params>(&vector_file("rs-1.tv")), 800);
}

// ---------------------------------------------------------------------------
// Intermediate values
// ---------------------------------------------------------------------------

/// `label: value` lines of one section (`### KEYGEN ###`, `### ENCAPS ###`, `### DECAPS ###`).
fn section<'a>(text: &'a str, name: &str) -> Vec<(&'a str, &'a str)> {
    let start = text.find(&format!("### {name} ###")).expect("section");
    let rest = &text[start + name.len() + 8..];
    let end = rest.find("### ").unwrap_or(rest.len());
    rest[..end]
        .lines()
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            Some((k.trim(), v.trim()))
        })
        .collect()
}

fn first<'a>(sec: &[(&'a str, &'a str)], label: &str) -> Vec<u8> {
    hex(sec.iter().find(|(k, _)| *k == label).unwrap_or_else(|| panic!("no {label}")).1)
}

fn vec_bytes(v: &[u64], len: usize) -> Vec<u8> {
    let mut out = vec![0u8; len];
    poly::store8_arr(&mut out, v);
    out
}

fn intermediates<P: HqcParams>(text: &str) -> usize {
    let p = P::params();
    let mut checked = 0;
    let mut eq = |what: &str, got: &[u8], want: &[u8]| {
        assert_eq!(to_hex(got), to_hex(want), "{what}");
        checked += 1;
    };

    // KEYGEN
    let kg = section(text, "KEYGEN");
    let seed_kem = first(&kg, "seed_kem");
    let mut x = SeedExpander::new_dom_sep(&seed_kem, p.k as u8);
    let mut seed_pke = [0u8; 32];
    x.get_bytes(&mut seed_pke);
    eq("seed_pke", &seed_pke, &first(&kg, "seed_pke"));
    let i_res = shake::hash_i(&seed_pke);
    eq("seed_dk", &i_res[..32], &first(&kg, "seed_dk"));
    eq("seed_ek", &i_res[32..], &first(&kg, "seed_ek"));
    let mut ctx_dk = SeedExpander::new(&i_res[..32]);
    let mut y = P::VecN::zeroed();
    let mut xv = P::VecN::zeroed();
    sampling::sample_fixed_wt_rej(&mut ctx_dk, y.as_mut(), p.w, p);
    sampling::sample_fixed_wt_rej(&mut ctx_dk, xv.as_mut(), p.w, p);
    eq("y", &vec_bytes(y.as_ref(), p.n_bytes), &first(&kg, "y"));
    eq("x", &vec_bytes(xv.as_ref(), p.n_bytes), &first(&kg, "x"));
    let mut ctx_ek = SeedExpander::new(&i_res[32..]);
    let mut h = P::VecN::zeroed();
    let mut rb = P::NBytesBuf::zeroed();
    sampling::sample_vect(&mut ctx_ek, h.as_mut(), rb.as_mut(), p);
    eq("h", &vec_bytes(h.as_ref(), p.n_bytes), &first(&kg, "h"));
    let (ek_pke, dk_pke) = pke::pke_keygen::<P>(&seed_pke);
    eq("s", &ek_pke.as_ref()[32..], &first(&kg, "s"));
    eq("ek_pke", ek_pke.as_ref(), &first(&kg, "ek_pke"));
    eq("dk_pke", &dk_pke, &first(&kg, "dk_pke"));

    // ENCAPS
    let en = section(text, "ENCAPS");
    let m = first(&en, "m");
    let salt = first(&en, "salt");
    let ek_kem = first(&en, "ek_kem");
    eq("ek_kem = ek_pke", &ek_kem, ek_pke.as_ref());
    let h_ek = shake::hash_h(&ek_kem);
    eq("H(ek_kem)", &h_ek, &first(&en, "H(ek_kem)"));
    let g = shake::hash_g(&[&h_ek, &m, &salt]);
    eq("theta", &g[32..64], &first(&en, "theta"));
    let mut cw = P::VecN1N2::zeroed();
    code::code_encode(cw.as_mut(), &m, p);
    eq("concatenated code word", &vec_bytes(cw.as_ref(), p.n1n2_bytes), &first(&en, "Concatenated code word"));
    let mut ctx_th = SeedExpander::new(&g[32..64]);
    let (mut r2, mut e, mut r1) = (P::VecN::zeroed(), P::VecN::zeroed(), P::VecN::zeroed());
    sampling::sample_fixed_wt_mod(&mut ctx_th, r2.as_mut(), p.w_r, p);
    sampling::sample_fixed_wt_mod(&mut ctx_th, e.as_mut(), p.w_e, p);
    sampling::sample_fixed_wt_mod(&mut ctx_th, r1.as_mut(), p.w_r, p);
    eq("r1", &vec_bytes(r1.as_ref(), p.n_bytes), &first(&en, "r1"));
    eq("r2", &vec_bytes(r2.as_ref(), p.n_bytes), &first(&en, "r2"));
    eq("e", &vec_bytes(e.as_ref(), p.n_bytes), &first(&en, "e"));
    let c_pke = pke::pke_encrypt::<P>(&ek_kem, &m, &g[32..64]);
    eq("u", &c_pke.as_ref()[..p.n_bytes], &first(&en, "u"));
    eq("v", &c_pke.as_ref()[p.n_bytes..], &first(&en, "v"));
    let c_kem = first(&en, "c_kem");
    eq("c_kem", &[c_pke.as_ref(), &salt].concat(), &c_kem);
    eq("K", &g[..32], &first(&en, "K"));

    // DECAPS
    let de = section(text, "DECAPS");
    let mut x = SeedExpander::new_dom_sep(&first(&de, "seed_kem"), p.k as u8);
    let mut sp = [0u8; 32];
    x.get_bytes(&mut sp);
    let mut sigma = vec![0u8; p.k];
    x.get_bytes(&mut sigma);
    eq("decaps seed_pke", &sp, &first(&de, "seed_pke"));
    eq("sigma", &sigma, &first(&de, "sigma"));
    let m_prime = pke::pke_decrypt::<P>(&dk_pke, &c_kem[..p.n_bytes + p.n1n2_bytes]);
    eq("m_prime", m_prime.as_ref(), &first(&de, "m_prime"));
    let h_ek_pke = shake::hash_h(ek_pke.as_ref());
    eq("H(ek_pke)", &h_ek_pke, &first(&de, "H(ek_pke)"));
    let g2 = shake::hash_g(&[&h_ek_pke, m_prime.as_ref(), &salt]);
    eq("theta_prime", &g2[32..64], &first(&de, "theta_prime"));
    eq("K_prime_candidate", &g2[..32], &first(&de, "K_prime_candidate"));
    let k_bar = shake::hash_j(&[&h_ek_pke, &sigma, &c_kem]);
    eq("K_bar", &k_bar, &first(&de, "K_bar"));
    let ss = crate::kem::decaps::<P>(&first(&de, "seed_kem"), &c_kem);
    eq("K_prime", &ss, &first(&de, "K_prime"));
    checked
}

#[test]
#[ignore = "needs the official vectors in kat/ (./fetch_vectors.sh)"]
fn intermediates_v5_1_0() {
    assert_eq!(intermediates::<crate::Hqc128Params>(&vector_file("intermediates-1.txt")), 28);
}

/// Constant-time invariant of `poly::vect_mul` (S7 review §8): the BGTZ
/// multiply indexes its table with bits of the *second* operand, so the secret polynomial must
/// always be the *first* one. This test pins every call site: the first operand must be one of
/// the secret vectors and the second one of the public ones.
#[test]
fn vect_mul_secret_operand_first() {
    let src = include_str!("pke.rs");
    let secret = ["y.as_ref()", "r2.as_ref()"];
    let public = ["h.as_ref()", "s.as_ref()", "u.as_ref()"];
    let mut calls = 0;
    for (i, _) in src.match_indices("poly::vect_mul::<P>(") {
        let args: Vec<&str> = src[i..].split_once('(').expect("(").1.split(',').map(str::trim).collect();
        assert!(secret.contains(&args[1]), "first operand {} must be secret", args[1]);
        assert!(public.contains(&args[2]), "second operand {} must be public", args[2]);
        calls += 1;
    }
    assert_eq!(calls, 4);
}
