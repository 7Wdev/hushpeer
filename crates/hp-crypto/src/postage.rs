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

/// A mint helper could not answer (see `MintHelper::search`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MintHelperFailed;

/// A second searcher that `postage_mint_parallel` runs beside its threads (M4 §15.16, owner
/// decision of 2026-12-04; provisional for orch): a GPU, in `hp-mint-gpu`. It computes the same
/// function over a range of nonces. It only filters: a nonce it reports is checked with the
/// `blake3` crate at once, and a helper that reports a wrong one, or fails, is not asked again in
/// that search (its range is searched on the CPU).
pub trait MintHelper: Send + Sync {
    /// Nonces per `search` call: a power of two, at least 2^12.
    fn span(&self) -> u64;
    /// The smallest `n` in `start..start + span()` whose nonce `u64_be(n)` gives at least `bits`
    /// leading zero bits (`start` is a multiple of 2^12); `Err` if the helper cannot say.
    fn search(&self, bundle_id: &[u8; 16], start: u64, bits: u32) -> Result<Option<u64>, MintHelperFailed>;
}

static HELPER: std::sync::RwLock<Option<std::sync::Arc<dyn MintHelper>>> = std::sync::RwLock::new(None);

/// Installs (or, with `None`, removes) the process's mint helper. `postage_mint_parallel` uses it
/// from its next call on.
pub fn set_mint_helper(h: Option<std::sync::Arc<dyn MintHelper>>) {
    if let Ok(mut g) = HELPER.write() {
        *g = h;
    }
}

fn mint_helper() -> Option<std::sync::Arc<dyn MintHelper>> {
    HELPER.read().ok().and_then(|g| g.clone())
}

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
///
/// With a mint helper installed (`set_mint_helper`), one more thread hands it ranges of the same
/// sequence, `MintHelper::span` nonces at a time, taken from the same counter as the blocks. So
/// the CPU threads and the helper share one search, each doing as much of it as it is fast, and
/// the result is still the smallest hit.
///
/// M4 §15.19 (orch's review, finding 2): the search does not wait for the helper. The helper's
/// thread is not joined. When the CPU threads are done, a range the helper still holds below the
/// best hit is searched on the CPU, block by block, until the helper answers for it or the CPU
/// has covered it; then the search ends, and a later answer of the helper's is discarded. A
/// helper that hangs (a GPU driver) costs a search the CPU time of its one range at most.
pub fn postage_mint_parallel(bundle_id: &[u8; 16], bits: u8, threads: usize) -> Result<[u8; 8], CryptoError> {
    postage_mint_with(bundle_id, bits, threads, mint_helper())
}

/// One search's state shared with the helper's thread, which may outlive the search.
struct Shared {
    /// The next block of `MINT_BLOCK` nonces to hand out.
    next: core::sync::atomic::AtomicU64,
    /// The smallest hit known.
    best: core::sync::atomic::AtomicU64,
    lent: std::sync::Mutex<Lent>,
}

struct Lent {
    /// The range the helper is searching now.
    range: Option<(u64, u64)>,
    /// The search has ended: the helper takes no more ranges, and an answer of its is discarded.
    over: bool,
}

impl Shared {
    fn lent(&self) -> std::sync::MutexGuard<'_, Lent> {
        // nothing panics while holding it; a poisoned lock still holds the right state
        self.lent.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// The helper's thread: ranges from the shared counter until a hit, a failure, or the search's
/// end. A range it fails on, or answers wrongly for, stays lent: the search covers it on the CPU.
fn helped(h: &dyn MintHelper, s: &Shared, bundle_id: &[u8; 16], bits: u32) {
    use core::sync::atomic::Ordering;
    let span = h.span();
    loop {
        let (start, end) = {
            let mut l = s.lent();
            if l.over {
                return;
            }
            let start = s.next.fetch_add(span / MINT_BLOCK, Ordering::Relaxed).saturating_mul(MINT_BLOCK);
            if start >= s.best.load(Ordering::Relaxed) {
                return;
            }
            let end = start.saturating_add(span);
            l.range = Some((start, end));
            (start, end)
        };
        let r = h.search(bundle_id, start, bits);
        let mut l = s.lent();
        if l.over || l.range != Some((start, end)) {
            // the search went on without this answer
            return;
        }
        match r {
            Ok(None) => l.range = None,
            Ok(Some(n)) if n >= start && n < end && postage_bits(bundle_id, &n.to_be_bytes()) >= bits => {
                s.best.fetch_min(n, Ordering::Relaxed);
                l.range = None;
                return;
            }
            // wrong or broken: not asked again in this search
            _ => return,
        }
    }
}

/// `postage_mint_parallel` with this helper (or none) instead of the installed one.
pub fn postage_mint_with(bundle_id: &[u8; 16], bits: u8, threads: usize, helper: Option<std::sync::Arc<dyn MintHelper>>) -> Result<[u8; 8], CryptoError> {
    use core::sync::atomic::{AtomicU64, Ordering};
    if bits > POSTAGE_MAX_BITS {
        return Err(CryptoError::PostageBitsOutOfRange);
    }
    let helper = helper.filter(|h| bits >= 16 && h.span().is_power_of_two() && h.span() >= MINT_BLOCK);
    if (threads <= 1 && helper.is_none()) || bits < 16 {
        return postage_mint(bundle_id, bits);
    }
    let shared = std::sync::Arc::new(Shared { next: AtomicU64::new(0), best: AtomicU64::new(u64::MAX), lent: std::sync::Mutex::new(Lent { range: None, over: false }) });
    if let Some(h) = helper {
        let (s, bid) = (shared.clone(), *bundle_id);
        // not joined (see above); if it cannot be started, the CPU searches alone
        let _ = std::thread::Builder::new().name("hp-mint-helper".into()).spawn(move || helped(&*h, &s, &bid, u32::from(bits)));
    }
    let (next, best) = (&shared.next, &shared.best);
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
        for _ in 1..threads.max(1) {
            s.spawn(search);
        }
        search();
    });
    // the helper's range in flight, if it lies below the best hit: on the CPU, unless the helper
    // answers for it first
    loop {
        let (start, end) = {
            let mut l = shared.lent();
            match l.range {
                Some((a, b)) if a < best.load(Ordering::Relaxed) => (a, b),
                _ => {
                    l.over = true;
                    break;
                }
            }
        };
        let steal = AtomicU64::new(start / MINT_BLOCK);
        let take = || {
            loop {
                let b = steal.fetch_add(1, Ordering::Relaxed).saturating_mul(MINT_BLOCK);
                if b >= end || b >= best.load(Ordering::Relaxed) || shared.lent().range != Some((start, end)) {
                    return;
                }
                if let Some(n) = lanes::first_hit(&id, b, b.saturating_add(MINT_BLOCK).min(end), u32::from(bits)) {
                    best.fetch_min(n, Ordering::Relaxed);
                    return;
                }
            }
        };
        std::thread::scope(|s| {
            for _ in 1..threads.max(1) {
                s.spawn(take);
            }
            take();
        });
        // covered here, or answered by the helper: either way no longer the helper's
        let mut l = shared.lent();
        if l.range == Some((start, end)) {
            l.range = None;
        }
    }
    // checked with the crate, as in `postage_mint`
    let nonce = best.load(Ordering::Relaxed).to_be_bytes();
    if postage_bits(bundle_id, &nonce) >= u32::from(bits) { Ok(nonce) } else { Ok(mint_reference(bundle_id, bits)) }
}

/// For the tests and the fuzz target: output word 0 of `BLAKE3(bundle_id ‖ u64_be(n))` from the lane
/// search, for `n = first, first + 1, …` (`lanes::BATCH` of them, wrapping at 2^64).
#[doc(hidden)]
pub fn postage_search_words(bundle_id: &[u8; 16], first: u64) -> [u32; lanes::BATCH] {
    lanes::words(&lanes::prepare(bundle_id), first)
}

/// A search-only BLAKE3 for postage (M4 latency pass, owner direction of 2026-12-03, spec §15.15;
/// provisional for orch): the first output word of `BLAKE3(bundle_id ‖ nonce)` for `BATCH`
/// nonces per call. The `blake3` crate uses SIMD across several inputs only in its multi-chunk
/// path; a 24-byte input gets one compression at a time, which is what the search spends its
/// time on.
///
/// The compression is written once, as straight-line scalar code for one nonce, inside a loop
/// over the nonces of a batch. The compiler vectorizes that loop (NEON on aarch64, SSE2 on
/// x86-64: four nonces per instruction, two independent groups per pass), and hoists out of it
/// everything that does not depend on the nonce: with the bundle id and the nonce's high word
/// fixed for the batch, most of round 1. The dead parts of the last round (the output reads only
/// words 0 and 8) are dropped. `unsafe` is forbidden in this crate, so the vector code comes from
/// the compiler, not from intrinsics; the spike `docs/spikes/mint-calib.md` checks the generated
/// code on aarch64 and measures it on a phone.
///
/// It only filters: every nonce it finds is checked again with the `blake3` crate before use
/// (`postage_bits`), so a fault here could cost time, never a wrong stamp. Tests compare it with
/// the crate on millions of inputs (and a fuzz target does the same), and the minted nonces must
/// equal the sequential search's (the golden vectors of M0 §2.13).
mod lanes {
    /// Nonces per call of `batch`.
    pub const BATCH: usize = 32;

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

    #[inline(always)]
    fn g(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize, x: u32, y: u32) {
        s[a] = s[a].wrapping_add(s[b]).wrapping_add(x);
        s[d] = (s[d] ^ s[a]).rotate_right(16);
        s[c] = s[c].wrapping_add(s[d]);
        s[b] = (s[b] ^ s[c]).rotate_right(12);
        s[a] = s[a].wrapping_add(s[b]).wrapping_add(y);
        s[d] = (s[d] ^ s[a]).rotate_right(8);
        s[c] = s[c].wrapping_add(s[d]);
        s[b] = (s[b] ^ s[c]).rotate_right(7);
    }

    #[inline(always)]
    fn round(s: &mut [u32; 16], m: &[u32; 16], w: &[usize; 16]) {
        g(s, 0, 4, 8, 12, m[w[0]], m[w[1]]);
        g(s, 1, 5, 9, 13, m[w[2]], m[w[3]]);
        g(s, 2, 6, 10, 14, m[w[4]], m[w[5]]);
        g(s, 3, 7, 11, 15, m[w[6]], m[w[7]]);
        g(s, 0, 5, 10, 15, m[w[8]], m[w[9]]);
        g(s, 1, 6, 11, 12, m[w[10]], m[w[11]]);
        g(s, 2, 7, 8, 13, m[w[12]], m[w[13]]);
        g(s, 3, 4, 9, 14, m[w[14]], m[w[15]]);
    }

    /// Output word 0 of the compression of the one block `id ‖ m4 ‖ m5` (the 8 nonce bytes as
    /// the block's two little-endian words): word 0 xor word 8 of the final state.
    #[inline(always)]
    fn word0(id: &[u32; 4], m4: u32, m5: u32) -> u32 {
        let m = [id[0], id[1], id[2], id[3], m4, m5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let mut s = [IV[0], IV[1], IV[2], IV[3], IV[4], IV[5], IV[6], IV[7], IV[0], IV[1], IV[2], IV[3], 0, 0, BLOCK_LEN, FLAGS];
        // written out, so that every message index is a constant (a loop here is not unrolled,
        // and the batch loop around it is then not vectorized)
        round(&mut s, &m, &SCHEDULE[0]);
        round(&mut s, &m, &SCHEDULE[1]);
        round(&mut s, &m, &SCHEDULE[2]);
        round(&mut s, &m, &SCHEDULE[3]);
        round(&mut s, &m, &SCHEDULE[4]);
        round(&mut s, &m, &SCHEDULE[5]);
        round(&mut s, &m, &SCHEDULE[6]);
        s[0] ^ s[8]
    }

    /// The bundle id as the block's first four words.
    pub struct Prepared {
        id: [u32; 4],
    }

    pub fn prepare(bundle_id: &[u8; 16]) -> Prepared {
        Prepared { id: core::array::from_fn(|i| u32::from_le_bytes([bundle_id[4 * i], bundle_id[4 * i + 1], bundle_id[4 * i + 2], bundle_id[4 * i + 3]])) }
    }

    /// Two nonces per pass, `lo + i` and `lo + i + BATCH / 2`: two independent vector groups
    /// keep more of the core busy than one (measured on the phone's three core types; four
    /// groups run out of vector registers).
    #[inline(always)]
    fn batch_with(id: &[u32; 4], m4: u32, lo: u32, out: &mut [u32; BATCH]) {
        let (a, b) = out.split_at_mut(BATCH / 2);
        for (i, (x, y)) in a.iter_mut().zip(b.iter_mut()).enumerate() {
            *x = word0(id, m4, lo.wrapping_add(i as u32).swap_bytes());
            *y = word0(id, m4, lo.wrapping_add((i + BATCH / 2) as u32).swap_bytes());
        }
    }

    /// Word 0 for the nonces `u64_be(hi << 32 | lo.wrapping_add(i))`, `i < BATCH`. A search
    /// below 2^32 tries (every search at `POSTAGE_MAX_BITS` or fewer bits, in practice) has the
    /// high word 0, which gets its own copy of the loop with that word known.
    #[inline(never)]
    fn batch(p: &Prepared, hi: u32, lo: u32, out: &mut [u32; BATCH]) {
        if hi == 0 { batch_with(&p.id, 0, lo, out) } else { batch_with(&p.id, hi.swap_bytes(), lo, out) }
    }

    /// Word 0 for the nonces `first.wrapping_add(i)`, `i < BATCH`: one batch, or two where the
    /// nonces cross a multiple of 2^32 (the high word changes there).
    pub fn words(p: &Prepared, first: u64) -> [u32; BATCH] {
        let (hi, lo) = ((first >> 32) as u32, first as u32);
        let mut out = [0u32; BATCH];
        batch(p, hi, lo, &mut out);
        // the first index whose low word has wrapped
        let wrap = u64::from(u32::MAX - lo) + 1;
        if wrap < BATCH as u64 {
            let wrap = wrap as usize;
            let mut next = [0u32; BATCH];
            batch(p, hi.wrapping_add(1), lo, &mut next);
            out[wrap..].copy_from_slice(&next[wrap..]);
        }
        out
    }

    /// The smallest `n` in `start..end` whose nonce `u64_be(n)` gives at least `bits` (≤ 32)
    /// leading zero bits, as `postage_bits` counts them (most significant bit of byte 0 first).
    pub fn first_hit(p: &Prepared, start: u64, end: u64, bits: u32) -> Option<u64> {
        // bytes 0..4 of the digest are word 0 in little-endian order: the leading bits of byte 0
        // first is word 0 with its bytes swapped, so the mask is applied to the word as it is
        let mask = if bits == 0 { 0 } else { (u32::MAX << (32 - bits.min(32))).swap_bytes() };
        let mut n = start;
        while n < end {
            let w = words(p, n);
            let left = end - n;
            if w.iter().fold(false, |any, x| any | (x & mask == 0)) {
                for (i, x) in w.iter().enumerate() {
                    if (i as u64) < left && x & mask == 0 {
                        return Some(n + i as u64);
                    }
                }
            }
            n = n.saturating_add(BATCH as u64);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A helper that searches on the CPU; `lie`: 0 honest, 1 fails, 2 reports a wrong nonce.
    struct Fake {
        span: u64,
        lie: u8,
        calls: core::sync::atomic::AtomicU64,
    }

    impl MintHelper for Fake {
        fn span(&self) -> u64 {
            self.span
        }
        fn search(&self, bundle_id: &[u8; 16], start: u64, bits: u32) -> Result<Option<u64>, MintHelperFailed> {
            self.calls.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
            match self.lie {
                0 => Ok(lanes::first_hit(&lanes::prepare(bundle_id), start, start + self.span, bits)),
                1 => Err(MintHelperFailed),
                _ => Ok(Some(start + 1)),
            }
        }
    }

    /// With a helper, honest or not, the minted nonce is the sequential search's.
    #[test]
    fn a_mint_helper_shares_the_search_and_cannot_change_its_result() {
        // calls to honest helpers in all: a search can end on the CPU before the helper's thread
        // has taken its first range, so a single search does not have to call it
        let mut used = 0;
        for k in 0u8..6 {
            let id: [u8; 16] = core::array::from_fn(|i| k.wrapping_mul(29) ^ (i as u8).wrapping_mul(53));
            let want = postage_mint(&id, 17).unwrap();
            for lie in 0..3 {
                for (threads, span) in [(1, 1u64 << 12), (1, 1 << 15), (3, 1 << 14), (4, 1 << 18)] {
                    let h = std::sync::Arc::new(Fake { span, lie, calls: Default::default() });
                    assert_eq!(postage_mint_with(&id, 17, threads, Some(h.clone())).unwrap(), want, "id {k} lie {lie} threads {threads} span {span}");
                    let calls = h.calls.load(core::sync::atomic::Ordering::Relaxed);
                    if lie == 0 {
                        used += calls;
                    } else {
                        assert!(calls <= 1, "a failed helper is not asked again");
                    }
                }
            }
            // below 16 bits, and with a span that is not a power of two, the helper is not used
            let h = std::sync::Arc::new(Fake { span: 1 << 12, lie: 2, calls: Default::default() });
            assert_eq!(postage_mint_with(&id, 12, 4, Some(h.clone())).unwrap(), postage_mint(&id, 12).unwrap());
            let h = std::sync::Arc::new(Fake { span: 5000, lie: 2, calls: Default::default() });
            assert_eq!(postage_mint_with(&id, 17, 2, Some(h.clone())).unwrap(), want);
            assert_eq!(h.calls.load(core::sync::atomic::Ordering::Relaxed), 0);
        }
        assert!(used > 0, "the helper took part in the search");
    }

    /// M4 §15.19 (orch's review, finding 2): a helper that does not answer (a hung GPU driver) does
    /// not hold up the search, and the result is still the sequential search's: the range it holds
    /// is searched on the CPU.
    #[test]
    fn a_helper_that_hangs_does_not_hold_up_the_search() {
        struct Hung {
            asked: core::sync::atomic::AtomicU64,
        }
        impl MintHelper for Hung {
            fn span(&self) -> u64 {
                1 << 14
            }
            fn search(&self, _: &[u8; 16], _: u64, _: u32) -> Result<Option<u64>, MintHelperFailed> {
                self.asked.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
                std::thread::sleep(std::time::Duration::from_secs(30));
                Ok(None)
            }
        }
        for k in 0u8..4 {
            let id: [u8; 16] = core::array::from_fn(|i| k.wrapping_mul(71) ^ (i as u8).wrapping_mul(13) ^ 0x3c);
            let want = postage_mint(&id, 17).unwrap();
            let h = std::sync::Arc::new(Hung { asked: Default::default() });
            let t = std::time::Instant::now();
            assert_eq!(postage_mint_with(&id, 17, 2, Some(h.clone())).unwrap(), want, "id {k}");
            let took = t.elapsed();
            assert!(took < std::time::Duration::from_secs(15), "id {k}: the search did not wait for the helper ({took:?})");
            assert!(h.asked.load(core::sync::atomic::Ordering::Relaxed) <= 1, "one range, then no more");
        }
    }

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
        check(&[0x11; 16], u64::MAX - 40);
        check(&[0x22; 16], (1 << 32) - 1);
    }

    /// M4 §15.19 (orch's condition on Decisions 1 and 10): the lane search's first hit is what a
    /// plain scan with the `blake3` crate finds, on random bundle ids and random ranges. The
    /// ranges start anywhere, on a batch's first and last nonce, and inside one; they are empty,
    /// one nonce, one batch and a nonce either side of it, or up to 20 batches long; some cross a
    /// multiple of 2^32 (where the nonce's high word changes) and some end at the top of the
    /// nonce space. The bit counts go from 0 to 32, so that some ranges hold a hit and some none.
    #[test]
    fn the_lane_search_finds_what_a_scan_with_the_crate_finds() {
        let scan = |id: &[u8; 16], start: u64, end: u64, bits: u32| (start..end).find(|n| postage_bits(id, &n.to_be_bytes()) >= bits);
        let batch = lanes::BATCH as u64;
        let mut x = 0xD1B5_4A32_D192_ED03u64;
        let runs = if cfg!(debug_assertions) { 1 << 11 } else { 1 << 16 };
        let (mut hits, mut none) = (0u32, 0u32);
        for k in 0..runs {
            let mut id = [0u8; 16];
            id[..8].copy_from_slice(&xorshift(&mut x).to_le_bytes());
            id[8..].copy_from_slice(&xorshift(&mut x).to_le_bytes());
            let r = xorshift(&mut x);
            let aligned = r - r % batch;
            let start = match k % 6 {
                0 => r,
                1 => aligned,
                2 => aligned + batch - 1,
                3 => aligned + 1 + (r >> 58) % (batch - 2),
                // a few nonces below a multiple of 2^32
                4 => ((r % 64) << 32) | (0xFFFF_FFFF - (r >> 57) % 48),
                // near the top of the nonce space
                _ => u64::MAX - (r >> 56),
            };
            let q = xorshift(&mut x);
            let len = match q % 5 {
                0 => (q >> 8) & 1,
                1 => batch - 1 + (q >> 8) % 3,
                2 => (q >> 8) % (4 * batch),
                3 => (q >> 8) % (20 * batch),
                _ => batch * (1 + (q >> 8) % 4),
            };
            let end = start.saturating_add(len);
            // mostly bit counts that a range of this length may or may not hold, sometimes any
            let bits = if (q >> 40) & 7 == 0 { ((q >> 44) % 33) as u32 } else { ((q >> 44) % 11) as u32 };
            let want = scan(&id, start, end, bits);
            assert_eq!(lanes::first_hit(&lanes::prepare(&id), start, end, bits), want, "id {id:02x?} range {start}..{end} bits {bits}");
            if want.is_some() { hits += 1 } else { none += 1 }
        }
        // both outcomes were tested, many times
        assert!(hits > runs / 8 && none > runs / 8, "{hits} ranges with a hit, {none} without");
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
        assert_eq!(lanes::first_hit(&idw, u64::MAX - 1, u64::MAX, 0), Some(u64::MAX - 1));
        assert_eq!(lanes::first_hit(&idw, u64::MAX, u64::MAX, 0), None);
    }
}
