//! Postage proof of work (HLD §8.4; spec §2.13): leading zero bits of
//! `BLAKE3(bundle_id ‖ nonce)`, most significant bit of byte 0 first.

use crate::error::CryptoError;
use crate::params::POSTAGE_MAX_BITS;

pub fn postage_bits(bundle_id: &[u8; 16], nonce: &[u8; 8]) -> u32 {
    let mut h = blake3::Hasher::new();
    h.update(bundle_id);
    h.update(nonce);
    let d = h.finalize();
    let mut first = [0u8; 8];
    first.copy_from_slice(&d.as_bytes()[..8]);
    // 64 bits are more than POSTAGE_MAX_BITS; counting beyond them is not needed.
    u64::from_be_bytes(first).leading_zeros()
}

pub fn postage_verify(bundle_id: &[u8; 16], nonce: &[u8; 8], min_bits: u8) -> bool {
    postage_bits(bundle_id, nonce) >= u32::from(min_bits)
}

/// Tries `u64_be(0), u64_be(1), …` and returns the first nonce that reaches `bits`.
/// Deterministic; no RNG. `bits > 32` is refused.
///
/// The tries run in the lane search (`lanes`, several nonces per pass); the nonce it finds is
/// checked with `postage_bits` (the `blake3` crate) before it is returned. If the two ever
/// disagreed, the crate's own sequential search would decide.
pub fn postage_mint(bundle_id: &[u8; 16], bits: u8) -> Result<[u8; 8], CryptoError> {
    if bits > POSTAGE_MAX_BITS {
        return Err(CryptoError::PostageBitsOutOfRange);
    }
    let id = lanes::prepare(bundle_id);
    let mut from: u64 = 0;
    loop {
        if let Some(n) = lanes::first_hit(&id, from, from.saturating_add(MINT_BLOCK), u32::from(bits)) {
            let nonce = n.to_be_bytes();
            if postage_bits(bundle_id, &nonce) >= u32::from(bits) {
                return Ok(nonce);
            }
            return Ok(mint_reference(bundle_id, bits));
        }
        // 2^64 attempts cannot be exhausted for bits ≤ 32 in practice; wrap defensively.
        from = from.wrapping_add(MINT_BLOCK);
    }
}

/// The sequential search with the `blake3` crate alone: the definition `postage_mint` follows.
fn mint_reference(bundle_id: &[u8; 16], bits: u8) -> [u8; 8] {
    let mut n: u64 = 0;
    loop {
        let nonce = n.to_be_bytes();
        if postage_bits(bundle_id, &nonce) >= u32::from(bits) {
            return nonce;
        }
        n = n.wrapping_add(1);
    }
}

/// Nonces per block handed to one thread by `postage_mint_parallel` (about 0.25 ms of hashing).
const MINT_BLOCK: u64 = 1 << 12;

/// `postage_mint` on up to `threads` threads, with the same result: the first qualifying nonce of
/// the same sequence (M4 latency pass, stand-in 2026-12-03; provisional for orch).
///
/// The search cost of one bundle is random (geometric, mean `2^bits` tries), so a burst minted
/// one bundle per core waits for its unluckiest bundle; all cores on one bundle at a time finish
/// the burst in about the total work divided by the cores. Blocks of `MINT_BLOCK` nonces are
/// handed out in increasing order; a thread stops at its first hit, and once a hit is known no
/// block above it is started. Every block below the smallest hit is searched to its end or to
/// an earlier hit, so the smallest hit is the sequential result. Below 16 bits the threads cost
/// more than they save and the search is sequential.
pub fn postage_mint_parallel(bundle_id: &[u8; 16], bits: u8, threads: usize) -> Result<[u8; 8], CryptoError> {
    use core::sync::atomic::{AtomicU64, Ordering};
    if bits > POSTAGE_MAX_BITS {
        return Err(CryptoError::PostageBitsOutOfRange);
    }
    if threads <= 1 || bits < 16 {
        return postage_mint(bundle_id, bits);
    }
    let next = AtomicU64::new(0);
    let best = AtomicU64::new(u64::MAX);
    let id = lanes::prepare(bundle_id);
    let search = || {
        loop {
            let start = next.fetch_add(1, Ordering::Relaxed).saturating_mul(MINT_BLOCK);
            if start >= best.load(Ordering::Relaxed) {
                return;
            }
            if let Some(n) = lanes::first_hit(&id, start, start.saturating_add(MINT_BLOCK), u32::from(bits)) {
                best.fetch_min(n, Ordering::Relaxed);
                return;
            }
        }
    };
    std::thread::scope(|s| {
        for _ in 1..threads {
            s.spawn(search);
        }
        search();
    });
    // checked with the crate, as in `postage_mint`
    let nonce = best.load(Ordering::Relaxed).to_be_bytes();
    if postage_bits(bundle_id, &nonce) >= u32::from(bits) { Ok(nonce) } else { Ok(mint_reference(bundle_id, bits)) }
}

/// For the tests and the fuzz target: output word 0 of `BLAKE3(bundle_id ‖ u64_be(n))` from the lane
/// search, for `n = first, first + 1, …` (`lanes::LANES` of them).
#[doc(hidden)]
pub fn postage_search_words(bundle_id: &[u8; 16], first: u64) -> [u32; lanes::LANES] {
    let id = lanes::prepare(bundle_id);
    let mut m4 = [0u32; lanes::LANES];
    let mut m5 = [0u32; lanes::LANES];
    for (i, (a, b)) in m4.iter_mut().zip(m5.iter_mut()).enumerate() {
        let k = first.wrapping_add(i as u64).to_be_bytes();
        *a = u32::from_le_bytes([k[0], k[1], k[2], k[3]]);
        *b = u32::from_le_bytes([k[4], k[5], k[6], k[7]]);
    }
    lanes::word0(&id, &m4, &m5)
}

/// A search-only BLAKE3 for postage (M4 latency pass, owner direction of 2026-12-03, spec §15.15;
/// provisional for orch): the first output word of `BLAKE3(bundle_id ‖ nonce)` for `LANES` nonces at
/// once, written so the compiler vectorizes it (SSE2 on x86-64, NEON on aarch64). The `blake3`
/// crate uses SIMD across several inputs only in its multi-chunk path; a 24-byte input gets one
/// compression at a time, which is what the search spends its time on.
///
/// It only filters: every nonce it finds is checked again with the `blake3` crate before use
/// (`postage_bits`), so a fault here could cost time, never a wrong stamp. Tests compare it with
/// the crate on millions of inputs (and a fuzz target does the same), and the minted nonces must
/// equal the sequential search's (the golden vectors of M0 §2.13).
mod lanes {
    /// Nonces per pass.
    pub const LANES: usize = 4;
    type V = [u32; LANES];

    const IV: [u32; 8] = [0x6A09_E667, 0xBB67_AE85, 0x3C6E_F372, 0xA54F_F53A, 0x510E_527F, 0x9B05_688C, 0x1F83_D9AB, 0x5BE0_CD19];
    /// The message word each G input uses, per round (the BLAKE3 permutation applied r times).
    const SCHEDULE: [[usize; 16]; 7] = {
        const PERM: [usize; 16] = [2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8];
        let mut s = [[0usize; 16]; 7];
        let mut i = 0;
        while i < 16 {
            s[0][i] = i;
            i += 1;
        }
        let mut r = 1;
        while r < 7 {
            let mut i = 0;
            while i < 16 {
                s[r][i] = s[r - 1][PERM[i]];
                i += 1;
            }
            r += 1;
        }
        s
    };
    /// One 24-byte block that is the whole input: CHUNK_START | CHUNK_END | ROOT.
    const FLAGS: u32 = 1 | 2 | 8;
    const BLOCK_LEN: u32 = 24;

    /// One state word in every lane. Its operations are loops over the lanes, which the compiler
    /// turns into single vector instructions.
    #[derive(Clone, Copy)]
    struct W(V);

    impl W {
        #[inline(always)]
        fn splat(x: u32) -> Self {
            W([x; LANES])
        }
        #[inline(always)]
        fn add(self, o: W) -> Self {
            let mut r = self.0;
            for (a, b) in r.iter_mut().zip(o.0) {
                *a = a.wrapping_add(b);
            }
            W(r)
        }
        #[inline(always)]
        fn xor_rotr(self, o: W, n: u32) -> Self {
            let mut r = self.0;
            for (a, b) in r.iter_mut().zip(o.0) {
                *a = (*a ^ b).rotate_right(n);
            }
            W(r)
        }
    }

    #[inline(always)]
    fn g(a: &mut W, b: &mut W, c: &mut W, d: &mut W, x: W, y: W) {
        *a = a.add(*b).add(x);
        *d = d.xor_rotr(*a, 16);
        *c = c.add(*d);
        *b = b.xor_rotr(*c, 12);
        *a = a.add(*b).add(y);
        *d = d.xor_rotr(*a, 8);
        *c = c.add(*d);
        *b = b.xor_rotr(*c, 7);
    }

    #[inline(always)]
    fn columns(s: &mut [W; 16], m: &[W; 16], w: &[usize; 16]) {
        let [v0, v1, v2, v3, v4, v5, v6, v7, v8, v9, v10, v11, v12, v13, v14, v15] = s;
        g(v0, v4, v8, v12, m[w[0]], m[w[1]]);
        g(v1, v5, v9, v13, m[w[2]], m[w[3]]);
        g(v2, v6, v10, v14, m[w[4]], m[w[5]]);
        g(v3, v7, v11, v15, m[w[6]], m[w[7]]);
    }

    #[inline(always)]
    fn diagonals(s: &mut [W; 16], m: &[W; 16], w: &[usize; 16]) {
        let [v0, v1, v2, v3, v4, v5, v6, v7, v8, v9, v10, v11, v12, v13, v14, v15] = s;
        g(v0, v5, v10, v15, m[w[8]], m[w[9]]);
        g(v1, v6, v11, v12, m[w[10]], m[w[11]]);
        g(v2, v7, v8, v13, m[w[12]], m[w[13]]);
        g(v3, v4, v9, v14, m[w[14]], m[w[15]]);
    }

    fn g1(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize, x: u32, y: u32) {
        s[a] = s[a].wrapping_add(s[b]).wrapping_add(x);
        s[d] = (s[d] ^ s[a]).rotate_right(16);
        s[c] = s[c].wrapping_add(s[d]);
        s[b] = (s[b] ^ s[c]).rotate_right(12);
        s[a] = s[a].wrapping_add(s[b]).wrapping_add(y);
        s[d] = (s[d] ^ s[a]).rotate_right(8);
        s[c] = s[c].wrapping_add(s[d]);
        s[b] = (s[b] ^ s[c]).rotate_right(7);
    }

    /// The part of a bundle's search that does not depend on the nonce: the bundle id as the
    /// block's first four words, and the state after round 1's three column steps that read only
    /// them and zero words (columns 0, 1 and 3; column 2 reads the nonce).
    pub struct Prepared {
        id: [u32; 4],
        s: [u32; 16],
    }

    pub fn prepare(bundle_id: &[u8; 16]) -> Prepared {
        let id: [u32; 4] = core::array::from_fn(|i| u32::from_le_bytes([bundle_id[4 * i], bundle_id[4 * i + 1], bundle_id[4 * i + 2], bundle_id[4 * i + 3]]));
        let mut s = [IV[0], IV[1], IV[2], IV[3], IV[4], IV[5], IV[6], IV[7], IV[0], IV[1], IV[2], IV[3], 0, 0, BLOCK_LEN, FLAGS];
        g1(&mut s, 0, 4, 8, 12, id[0], id[1]);
        g1(&mut s, 1, 5, 9, 13, id[2], id[3]);
        g1(&mut s, 3, 7, 11, 15, 0, 0);
        Prepared { id, s }
    }

    /// Output word 0 of `BLAKE3(id ‖ nonce)` for each lane's nonce (`m4`, `m5`: the 8 nonce bytes
    /// as the block's two little-endian words). The 7 rounds of the compression, starting from
    /// `prepare`'s state; the last round's diagonal step only computes the two G steps that write
    /// words 0 and 8, the only ones word 0 of the output (word 0 xor word 8) reads.
    #[inline(always)]
    pub fn word0(p: &Prepared, m4: &V, m5: &V) -> V {
        let z = W::splat(0);
        let id = &p.id;
        let m = [W::splat(id[0]), W::splat(id[1]), W::splat(id[2]), W::splat(id[3]), W(*m4), W(*m5), z, z, z, z, z, z, z, z, z, z];
        let mut s: [W; 16] = core::array::from_fn(|k| W::splat(p.s[k]));
        {
            let [_, _, v2, _, _, _, v6, _, _, _, v10, _, _, _, v14, _] = &mut s;
            g(v2, v6, v10, v14, m[4], m[5]);
        }
        diagonals(&mut s, &m, &SCHEDULE[0]);
        columns(&mut s, &m, &SCHEDULE[1]);
        diagonals(&mut s, &m, &SCHEDULE[1]);
        columns(&mut s, &m, &SCHEDULE[2]);
        diagonals(&mut s, &m, &SCHEDULE[2]);
        columns(&mut s, &m, &SCHEDULE[3]);
        diagonals(&mut s, &m, &SCHEDULE[3]);
        columns(&mut s, &m, &SCHEDULE[4]);
        diagonals(&mut s, &m, &SCHEDULE[4]);
        columns(&mut s, &m, &SCHEDULE[5]);
        diagonals(&mut s, &m, &SCHEDULE[5]);
        let w = &SCHEDULE[6];
        columns(&mut s, &m, w);
        let [v0, _, v2, _, _, v5, _, v7, v8, _, v10, _, _, v13, _, v15] = &mut s;
        g(v0, v5, v10, v15, m[w[8]], m[w[9]]);
        g(v2, v7, v8, v13, m[w[12]], m[w[13]]);
        v0.xor_rotr(*v8, 0).0
    }

    /// The smallest `n` in `start..end` whose nonce `u64_be(n)` gives at least `bits` (≤ 32)
    /// leading zero bits, as `postage_bits` counts them (most significant bit of byte 0 first).
    pub fn first_hit(id: &Prepared, start: u64, end: u64, bits: u32) -> Option<u64> {
        // bytes 0..4 of the digest are word 0 in little-endian order; read big-endian, they are
        // the word with its bytes swapped
        let mask = if bits == 0 { 0 } else { u32::MAX << (32 - bits.min(32)) };
        let mut n = start;
        while n < end {
            let mut m4 = [0u32; LANES];
            let mut m5 = [0u32; LANES];
            for (i, (a, b)) in m4.iter_mut().zip(m5.iter_mut()).enumerate() {
                let k = n.wrapping_add(i as u64).to_be_bytes();
                *a = u32::from_le_bytes([k[0], k[1], k[2], k[3]]);
                *b = u32::from_le_bytes([k[4], k[5], k[6], k[7]]);
            }
            let w = word0(id, &m4, &m5);
            for (i, x) in w.iter().enumerate() {
                let k = n.wrapping_add(i as u64);
                if k < end && x.swap_bytes() & mask == 0 {
                    return Some(k);
                }
            }
            n = n.saturating_add(LANES as u64);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn xorshift(x: &mut u64) -> u64 {
        *x ^= *x << 13;
        *x ^= *x >> 7;
        *x ^= *x << 17;
        *x
    }

    /// The lane search's word 0 equals the `blake3` crate's first four digest bytes, on random
    /// bundle ids and nonces, near the 2^32 carry, and at the ends of the nonce range.
    #[test]
    fn the_lane_search_computes_the_crates_digest() {
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let check = |id: &[u8; 16], first: u64| {
            let w = postage_search_words(id, first);
            for (i, got) in w.iter().enumerate() {
                let mut buf = [0u8; 24];
                buf[..16].copy_from_slice(id);
                buf[16..].copy_from_slice(&first.wrapping_add(i as u64).to_be_bytes());
                let d = blake3::hash(&buf);
                let want = u32::from_le_bytes([d.as_bytes()[0], d.as_bytes()[1], d.as_bytes()[2], d.as_bytes()[3]]);
                assert_eq!(*got, want, "id {id:02x?} nonce {}", first.wrapping_add(i as u64));
            }
        };
        let runs = if cfg!(debug_assertions) { 1 << 12 } else { 1 << 17 };
        for _ in 0..runs {
            let mut id = [0u8; 16];
            id[..8].copy_from_slice(&xorshift(&mut x).to_le_bytes());
            id[8..].copy_from_slice(&xorshift(&mut x).to_le_bytes());
            check(&id, xorshift(&mut x));
            check(&id, (xorshift(&mut x) % 64) << 32 | 0xFFFF_FFFC);
        }
        check(&[0; 16], 0);
        check(&[0xFF; 16], u64::MAX - 3);
    }

    /// The minted nonce is the crate's sequential search's, at every bit count up to 18, for many
    /// bundle ids, sequentially and on several threads.
    #[test]
    fn minting_finds_the_reference_nonce() {
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        let n = if cfg!(debug_assertions) { 6 } else { 60 };
        for k in 0..n {
            let mut id = [0u8; 16];
            id[..8].copy_from_slice(&xorshift(&mut x).to_le_bytes());
            id[8..].copy_from_slice(&xorshift(&mut x).to_le_bytes());
            let bits = (k % 19) as u8;
            let want = mint_reference(&id, bits);
            assert_eq!(postage_mint(&id, bits).unwrap(), want, "bits {bits}");
            assert_eq!(postage_mint_parallel(&id, bits.max(16), 3).unwrap(), mint_reference(&id, bits.max(16)), "bits {}", bits.max(16));
        }
    }

    /// A hit in the last lanes of a pass, and a range that ends inside a pass, are found exactly.
    #[test]
    fn the_first_hit_respects_the_range() {
        let id = [7u8; 16];
        let want = u64::from_be_bytes(mint_reference(&id, 10));
        let idw = lanes::prepare(&id);
        assert_eq!(lanes::first_hit(&idw, 0, u64::MAX, 10), Some(want));
        assert_eq!(lanes::first_hit(&idw, want, want + 1, 10), Some(want));
        assert_eq!(lanes::first_hit(&idw, 0, want, 10), None);
        assert_eq!(lanes::first_hit(&idw, 5, 5 + 3, 0), Some(5));
    }
}
