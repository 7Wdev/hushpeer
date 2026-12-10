/// Fixed-weight vector sampling, ported from the official HQC v5.1.0 reference
/// (`src/ref/vector.c`, public domain; https://gitlab.com/pqc-hqc/hqc tag v5.1.0).
///
/// - `sample_fixed_wt_rej` = `vect_sample_fixed_weight1` (rejection sampling; keygen: y, x)
/// - `sample_fixed_wt_mod` = `vect_sample_fixed_weight2` (modular mapping; encrypt: r2, e, r1)
/// - `sample_vect`         = `vect_set_random`
///
/// Constant-time (S7 review, §8 of docs/spikes/pq-diversity.md; A5 note in `CONSTANT-TIME.md`):
/// no memory address and no branch depends on a secret position. Vectors are written by
/// `write_support`, which scans every word for every position, as v5.1.0's
/// `vect_write_support_to_vector` does. v5.1.0 writes the rejection sampler's support list at the
/// secret count, `support[i]`; here an accepted candidate is shifted in at slot 0 under a mask
/// hidden from the optimiser, so no address or branch depends on `i` or on the accept bit. The
/// set of positions, and so every output, is the reference's.
///
/// The functions that touch secret positions are kept out of line under `--cfg hp_hqc_ct_asm`,
/// so `ct_asm_check.py` can list their conditional branches in the compiled code.
use core::hint::black_box;

use crate::params::{HqcParameters, MAX_W};
use crate::shake::SeedExpander;
use zeroize::Zeroize;

/// 1 if `a == b`, else 0, without a branch (valid for all u32 values).
#[inline]
fn ct_eq_u32(a: u32, b: u32) -> u32 {
    let d = (a ^ b) as u64;
    1u32.wrapping_sub(((d | d.wrapping_neg()) >> 63) as u32)
}

/// 1 if `a < b`, else 0, for a, b < 2^31 (v5.1.0 `is_less`).
#[inline]
fn ct_lt_u32(a: u32, b: u32) -> u32 {
    a.wrapping_sub(b) >> 31
}

/// Sample a random binary vector of n bits via XOF (v5.1.0 `vect_set_random`).
pub(crate) fn sample_vect(
    xof: &mut SeedExpander,
    v: &mut [u64],
    rand_bytes: &mut [u8],
    p: &HqcParameters,
) {
    let rand_bytes = &mut rand_bytes[..p.n_bytes];
    xof.get_bytes(rand_bytes);
    crate::poly::load8_arr(v, rand_bytes);
    if p.vec_n_size_64 > 0 {
        v[p.vec_n_size_64 - 1] &= p.red_mask;
    }
}

/// v5.1.0 `vect_write_support_to_vector`: OR the bits of `support` into `v` by scanning
/// every word of `v` for every position; no secret-dependent address.
#[cfg_attr(hp_hqc_ct_asm, inline(never))]
fn write_support(v: &mut [u64], support: &[u32], p: &HqcParameters) {
    let len = p.vec_n_size_64.min(v.len());
    for (i, word) in v.iter_mut().take(len).enumerate() {
        let mut val = 0u64;
        for &pos in support {
            let idx = pos >> 6;
            let bit = 1u64 << (pos & 0x3f);
            let mask = 0u64.wrapping_sub(ct_eq_u32(i as u32, idx) as u64);
            val |= bit & mask;
        }
        *word |= val;
    }
}

/// Barrett reduction mod n (v5.1.0 `barrett_reduce`, mu = floor(2^32 / n)).
#[inline]
fn barrett_reduce(x: u32, n: u32, mu: u32) -> u32 {
    let q = ((x as u64 * mu as u64) >> 32) as u32;
    let mut r = x.wrapping_sub(q.wrapping_mul(n));
    let reduce_flag = (r.wrapping_sub(n) >> 31) ^ 1; // 1 iff r >= n
    r = r.wrapping_sub(0u32.wrapping_sub(reduce_flag) & n);
    r
}

/// v5.1.0 `vect_sample_fixed_weight1` (rejection sampling, keygen y and x).
///
/// Each candidate is 3 XOF bytes, little-endian; it is accepted if below the rejection
/// threshold `floor(2^24 / n) * n` and not already in the support.
///
/// Residual (as the reference): the number of iterations is `weight` plus the number of
/// rejected candidates. Rejections (a draw at or above the threshold, about 0.03%, or a draw
/// equal to an accepted position) say nothing about the positions' values.
#[cfg_attr(hp_hqc_ct_asm, inline(never))]
pub(crate) fn sample_fixed_wt_rej(
    xof: &mut SeedExpander,
    v: &mut [u64],
    weight: usize,
    p: &HqcParameters,
) {
    debug_assert!(weight <= MAX_W);
    let n = p.n as u32;
    let threshold = ((1u32 << 24) / n) * n; // UTILS_REJECTION_THRESHOLD

    for w in v.iter_mut().take(p.vec_n_size_64) {
        *w = 0;
    }

    let mut support = [u32::MAX; MAX_W];
    let support = &mut support[..weight];
    let mut rand_bytes = [0u8; 3];
    let mut i = 0usize;
    // The reference loops until `weight` positions are accepted. The bound only guards a
    // degenerate XOF; expected iterations are about weight * (1 + 2^-10).
    let max_iters = 16 * weight + 64;
    let mut iters = 0usize;
    while i < weight && iters < max_iters {
        iters += 1;
        xof.get_bytes(&mut rand_bytes);
        let mut candidate =
            (rand_bytes[0] as u32) | ((rand_bytes[1] as u32) << 8) | ((rand_bytes[2] as u32) << 16);
        let mut accept = ct_lt_u32(candidate, threshold);
        candidate = barrett_reduce(candidate, n, p.barrett_recip);
        let mut found = 0u32;
        for &s in support.iter() {
            found |= ct_eq_u32(s, candidate);
        }
        accept &= found ^ 1;
        // Shift the candidate in at slot 0 if accepted. The count `i` is never used as an
        // address, and `black_box` hides that the mask is 0 or all ones, so the compiler can
        // neither branch on the accept bit nor skip the shift (it did both with a masked write
        // at slot `i`: CONSTANT-TIME.md). At most `weight` candidates are accepted, so none is
        // shifted out; unused slots keep the sentinel `u32::MAX`, which is never a position.
        let keep = black_box(!0u32.wrapping_sub(accept));
        let mut carry = candidate;
        for slot in support.iter_mut() {
            let old = *slot;
            *slot = (old & keep) | (carry & !keep);
            carry = old;
        }
        i += accept as usize;
    }

    write_support(v, support, p);
    support.zeroize();
    rand_bytes.zeroize();
}

/// v5.1.0 `vect_sample_fixed_weight2` (modular mapping, encrypt r2, e, r1).
///
/// Reads 4 * weight XOF bytes; position i = i + ((u_i * (n - i)) >> 32); duplicates are
/// replaced by i (keep-last), scanning from the end, as `vect_generate_random_support2`.
#[cfg_attr(hp_hqc_ct_asm, inline(never))]
pub(crate) fn sample_fixed_wt_mod(
    xof: &mut SeedExpander,
    v: &mut [u64],
    weight: usize,
    p: &HqcParameters,
) {
    debug_assert!(weight <= MAX_W);
    let mut rand_bytes = [0u8; 4 * MAX_W];
    let rand_bytes = &mut rand_bytes[..4 * weight];
    xof.get_bytes(rand_bytes);

    let mut support = [0u32; MAX_W];
    let support = &mut support[..weight];
    for i in 0..weight {
        let u = u32::from_le_bytes([
            rand_bytes[4 * i],
            rand_bytes[4 * i + 1],
            rand_bytes[4 * i + 2],
            rand_bytes[4 * i + 3],
        ]) as u64;
        support[i] = (i as u64 + ((u * (p.n - i) as u64) >> 32)) as u32;
    }
    for i in (0..weight.saturating_sub(1)).rev() {
        let mut found = 0u32;
        for j in (i + 1)..weight {
            found |= ct_eq_u32(support[j], support[i]);
        }
        // `black_box`: the replacement must stay a mask, never a branch on `found`.
        let mask = black_box(0u32.wrapping_sub(found));
        support[i] = (mask & i as u32) ^ (!mask & support[i]);
    }

    for w in v.iter_mut().take(p.vec_n_size_64) {
        *w = 0;
    }
    write_support(v, support, p);
    rand_bytes.zeroize();
    support.zeroize();
}
