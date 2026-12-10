//! SHAKE256-based seed expander and domain-separated hash functions, on `libcrux-sha3` (the
//! workspace's SHA-3; the port's `sha3`/`shake` crates are not used, so `hp-hqc` adds no crate).
//!
//! Tracks the official reference at commit 161cd4f (2026-02-10): XOF reads
//! are plain sequential squeezes with no 8-byte alignment padding.
//!
//! Domain bytes:
//! - 0x00: G function (SHA3-512), KAT PRNG
//! - 0x01: H function (SHA3-256), XOF seed expander
//! - 0x02: I function (SHA3-512, PKE keygen)
//! - 0x03: J function (SHA3-256, rejection key)

use alloc::vec::Vec;

use libcrux_sha3::portable::incremental::{Shake256Xof, Xof};
use zeroize::Zeroize;

/// Domain separation bytes.
pub(crate) const DOMAIN_G: u8 = 0x00;
pub(crate) const DOMAIN_H: u8 = 0x01;
pub(crate) const DOMAIN_I: u8 = 0x02;
pub(crate) const DOMAIN_J: u8 = 0x03;

/// SHAKE256-based seed expander (plain sequential squeezing: `libcrux`'s squeeze keeps the
/// unread rest of a block for the next call).
pub(crate) struct SeedExpander {
    xof: Shake256Xof,
}

impl SeedExpander {
    /// HQC v5.1.0 `xof_init`: SHAKE256(seed), no domain byte (PKE seeds, theta).
    pub(crate) fn new(seed: &[u8]) -> Self {
        let mut xof = Shake256Xof::new();
        xof.absorb_final(seed);
        Self { xof }
    }

    /// HQC v5.1.0 `xof_init_dom_sep`: SHAKE256(seed || dom), used for the KEM seed with
    /// `dom = k` (PARAM_K, 16 for HQC-1), binding the parameter set.
    pub(crate) fn new_dom_sep(seed: &[u8], dom: u8) -> Self {
        let mut xof = Shake256Xof::new();
        xof.absorb(seed);
        xof.absorb_final(&[dom]);
        Self { xof }
    }

    pub(crate) fn get_bytes(&mut self, output: &mut [u8]) {
        self.xof.squeeze(output);
    }
}

/// `parts ‖ dom` in one buffer, for `libcrux`'s one-shot SHA3. The buffer may hold secrets
/// (`m'`, `sigma`): the callers zeroize it.
fn concat(parts: &[&[u8]], dom: u8) -> Vec<u8> {
    let mut v = Vec::with_capacity(parts.iter().map(|p| p.len()).sum::<usize>() + 1);
    for p in parts {
        v.extend_from_slice(p);
    }
    v.push(dom);
    v
}

/// G function: `SHA3-512(parts[0] || ... || 0x00)`. Returns 64 bytes.
pub(crate) fn hash_g(parts: &[&[u8]]) -> [u8; 64] {
    let mut v = concat(parts, DOMAIN_G);
    let out = libcrux_sha3::sha512(&v);
    v.zeroize();
    out
}

/// H function: SHA3-256(data || 0x01). Returns 32 bytes.
pub(crate) fn hash_h(data: &[u8]) -> [u8; 32] {
    let mut v = concat(&[data], DOMAIN_H);
    let out = libcrux_sha3::sha256(&v);
    v.zeroize();
    out
}

/// I function: SHA3-512(data || 0x02). Returns 64 bytes.
pub(crate) fn hash_i(data: &[u8]) -> [u8; 64] {
    let mut v = concat(&[data], DOMAIN_I);
    let out = libcrux_sha3::sha512(&v);
    v.zeroize();
    out
}

/// J function: `SHA3-256(parts[0] || parts[1] || ... || 0x03)`. Returns 32 bytes.
pub(crate) fn hash_j(parts: &[&[u8]]) -> [u8; 32] {
    let mut v = concat(parts, DOMAIN_J);
    let out = libcrux_sha3::sha256(&v);
    v.zeroize();
    out
}
