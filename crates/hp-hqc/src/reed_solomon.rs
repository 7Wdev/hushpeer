//! Reed-Solomon code over GF(2^8), ported from the official HQC v5.1.0 reference
//! (`src/ref/reed_solomon.c`, public domain; <https://gitlab.com/pqc-hqc/hqc> tag v5.1.0).
//!
//! Codeword layout (as the reference): parity bytes at positions 0..n1-k, message bytes at
//! n1-k..n1. Decoding computes syndromes, the error-locator polynomial (Berlekamp-Massey,
//! fixed iteration count, masked updates), then evaluates it only at the k message
//! positions and corrects them (Forney, with one batched inverse). All loops have
//! public bounds; secret-dependent choices are masks.
use crate::gf256::{gf_inverse, gf_mul};
use crate::params::{HqcParameters, MAX_DELTA, MAX_N1};
use zeroize::Zeroize;

pub(crate) const MAX_K: usize = 32;

/// Encode `msg` (k bytes) into `cdw` (n1 bytes); systematic, LFSR division by the
/// generator polynomial (v5.1.0 `reed_solomon_encode`).
pub(crate) fn reed_solomon_encode(cdw: &mut [u8], msg: &[u8], p: &HqcParameters) {
    let n1 = p.n1;
    let k = p.k;
    cdw[..n1].fill(0);
    for i in 0..k {
        let gate_value = msg[k - 1 - i] ^ cdw[n1 - k - 1];
        for kk in (1..(n1 - k)).rev() {
            cdw[kk] = cdw[kk - 1] ^ (gf_mul(gate_value as u16, p.rs_poly[kk] as u16) as u8);
        }
        cdw[0] = gf_mul(gate_value as u16, p.rs_poly[0] as u16) as u8;
    }
    cdw[n1 - k..n1].copy_from_slice(&msg[..k]);
}

/// 0xFFFF if x != 0, else 0.
#[inline]
fn nonzero_mask(x: u16) -> u16 {
    0u16.wrapping_sub(((x as u32 | (x as u32).wrapping_neg()) >> 31) as u16)
}

/// 1 if x == 0, else 0.
#[inline]
fn is_zero(x: u8) -> u8 {
    let t = x as u16;
    let t = t | t.wrapping_neg();
    (((t >> 8) ^ 1) & 1) as u8
}

fn compute_syndromes(syndromes: &mut [u16], cdw: &[u8], p: &HqcParameters) {
    let two_t = 2 * p.delta;
    let row = p.n1 - 1;
    for i in 0..two_t {
        let mut s = 0u16;
        for j in 1..p.n1 {
            s ^= gf_mul(cdw[j] as u16, p.alpha_ij_pow[i * row + j - 1] as u16);
        }
        syndromes[i] = s ^ cdw[0] as u16;
    }
}

/// Berlekamp-Massey (v5.1.0 `compute_error_locator_polynomial`).
fn compute_error_locator_polynomial(sigma: &mut [u16], syndrome: &[u16], p: &HqcParameters) {
    let t = p.delta;
    let mut deg_sigma: u16 = 0;
    let mut sigma_mu = [0u16; MAX_DELTA + 1];
    let mut x_sigma_rho = [0u16; MAX_DELTA + 1];
    x_sigma_rho[1] = 1;
    let mut deg_sigma_rho: u16 = 0;
    let mut rho: u16 = u16::MAX;
    let mut d_rho: u16 = 1;
    let mut d_mu: u16 = syndrome[0];

    sigma[..=t].fill(0);
    sigma[0] = 1;
    for mu in 0..(2 * t) {
        let mu16 = mu as u16;
        let d_nonzero_mask = nonzero_mask(d_mu);
        sigma_mu[..=t].copy_from_slice(&sigma[..=t]);
        let deg_sigma_mu = deg_sigma;
        let d_mu_over_d_rho = gf_mul(d_mu, gf_inverse(d_rho));
        let upto = (mu + 1).min(t);
        for i in 1..=upto {
            sigma[i] ^= gf_mul(d_mu_over_d_rho, x_sigma_rho[i]);
        }
        let deg_x_sigma_rho = mu16.wrapping_sub(rho).wrapping_add(deg_sigma_rho);
        let deg_would_grow_mask = 0u16.wrapping_sub(deg_sigma_mu.wrapping_sub(deg_x_sigma_rho) >> 15);
        let promote_mask = core::hint::black_box(d_nonzero_mask & deg_would_grow_mask);
        deg_sigma ^= promote_mask & (deg_x_sigma_rho ^ deg_sigma);
        for i in (1..=t).rev() {
            x_sigma_rho[i] = (promote_mask & sigma_mu[i - 1]) ^ (!promote_mask & x_sigma_rho[i - 1]);
        }
        deg_sigma_rho ^= promote_mask & (deg_sigma_mu ^ deg_sigma_rho);
        rho ^= promote_mask & (mu16 ^ rho);
        d_rho ^= promote_mask & (d_mu ^ d_rho);
        if mu + 1 < 2 * t {
            d_mu = syndrome[mu + 1];
            for i in 1..=upto {
                d_mu ^= gf_mul(sigma[i], syndrome[mu + 1 - i]);
            }
        }
    }
    sigma_mu.zeroize();
    x_sigma_rho.zeroize();
}

/// Evaluate `poly` (degree <= t) at beta given as its powers beta^1..beta^t.
#[inline]
fn evaluate_poly_at_powers(poly: &[u16], beta_pows: &[u8], t: usize) -> u16 {
    let mut out = poly[0];
    for j in 1..=t {
        out ^= gf_mul(poly[j], beta_pows[j - 1] as u16);
    }
    out
}

/// inv[i] = a[i]^-1 (0 for a[i] = 0), one field inversion (v5.1.0 `batch_inverse`).
fn batch_inverse(inv: &mut [u8], a: &[u8], k: usize) {
    let mut prefix = [0u8; MAX_K];
    let mut acc: u8 = 1;
    for i in 0..k {
        let safe_a = a[i] | is_zero(a[i]);
        prefix[i] = acc;
        acc = gf_mul(acc as u16, safe_a as u16) as u8;
    }
    let inv_all = gf_inverse(acc as u16) as u8;
    let mut suffix: u8 = 1;
    for i in (0..k).rev() {
        let safe_a = a[i] | is_zero(a[i]);
        let prod_except_i = gf_mul(prefix[i] as u16, suffix as u16) as u8;
        inv[i] = gf_mul(prod_except_i as u16, inv_all as u16) as u8;
        suffix = gf_mul(suffix as u16, safe_a as u16) as u8;
    }
    prefix.zeroize();
}

/// Decode `cdw` (n1 bytes) into `msg` (k bytes), correcting up to t errors.
pub(crate) fn reed_solomon_decode(msg: &mut [u8], cdw: &mut [u8], p: &HqcParameters) {
    let mut syndromes = [0u16; 2 * MAX_DELTA];
    let mut sigma = [0u16; MAX_DELTA + 1];
    let mut error_positions = [0u8; MAX_K];
    decode_internals(msg, cdw, p, &mut syndromes, &mut sigma, &mut error_positions);
    syndromes.zeroize();
    sigma.zeroize();
    error_positions.zeroize();
}

/// The decoder with its intermediate values exposed (for the official `rs.tv` vectors).
pub(crate) fn decode_internals(
    msg: &mut [u8],
    cdw: &[u8],
    p: &HqcParameters,
    syndromes: &mut [u16; 2 * MAX_DELTA],
    sigma: &mut [u16; MAX_DELTA + 1],
    error_positions: &mut [u8; MAX_K],
) {
    let t = p.delta;
    let k = p.k;
    let n1 = p.n1;
    compute_syndromes(syndromes, cdw, p);
    compute_error_locator_polynomial(sigma, syndromes, p);

    // Error positions among the k message positions (v5.1.0 `compute_error_positions`).
    for i in 0..k {
        let pows = &p.eval_alpha_pow[i * t..(i + 1) * t];
        let val = evaluate_poly_at_powers(&sigma[..], pows, t);
        error_positions[i] = is_zero((val & 0xFF) as u8);
    }

    // Error values (v5.1.0 `correct_errors`): z(x) = 1 + sum (S_i + sum sigma S + sigma_{i+1}) x^{i+1}.
    let mut z = [0u16; MAX_DELTA + 1];
    z[0] = 1;
    for i in 0..t {
        let mut zi = syndromes[i];
        for j in 0..i {
            zi ^= gf_mul(sigma[j + 1], syndromes[i - 1 - j]);
        }
        z[i + 1] = zi ^ sigma[i + 1];
    }
    let mut sigma_odd = [0u16; MAX_DELTA + 1];
    let mut i = 1;
    while i <= t {
        sigma_odd[i] = sigma[i];
        i += 2;
    }
    let mut numerator = [0u8; MAX_K];
    let mut denominator = [0u8; MAX_K];
    for i in 0..k {
        let pows = &p.eval_alpha_pow[i * t..(i + 1) * t];
        numerator[i] = evaluate_poly_at_powers(&z, pows, t) as u8;
        denominator[i] = evaluate_poly_at_powers(&sigma_odd, pows, t) as u8;
    }
    let mut inv_den = [0u8; MAX_K];
    batch_inverse(&mut inv_den, &denominator, k);
    for i in 0..k {
        let has_error = nonzero_mask(error_positions[i] as u16);
        let den_nonzero = nonzero_mask(denominator[i] as u16);
        let valid = has_error & den_nonzero;
        let mag = gf_mul(numerator[i] as u16, inv_den[i] as u16) as u8;
        let corr = (valid & mag as u16) as u8;
        msg[i] = cdw[i + (n1 - k)] ^ corr;
    }

    let _ = MAX_N1;
    z.zeroize();
    sigma_odd.zeroize();
    numerator.zeroize();
    denominator.zeroize();
    inv_den.zeroize();
}
