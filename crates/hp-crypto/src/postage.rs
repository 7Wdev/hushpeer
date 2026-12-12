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
/// that search (its range is searched on the CPU). A false hit is caught; a missed hit is not: a
/// helper that answers "no hit" for a range that has one can move the result to a later nonce.
/// That nonce is still checked and valid, just not the lowest, so it costs work, not security.
pub trait MintHelper: Send + Sync {
    /// Nonces per `search` call: a power of two, at least 2^12.
    fn span(&self) -> u64;
    /// The smallest `n` in `start..start + span()` whose nonce `u64_be(n)` gives at least `bits`
    /// leading zero bits (`start` is a multiple of 2^12); `Err` if the helper cannot say.
    fn search(&self, bundle_id: &[u8; 16], start: u64, bits: u32) -> Result<Option<u64>, MintHelperFailed>;
    /// Takes calls from `src` and answers each, in the order taken, until `src` ends or refuses an
    /// answer (M4c speed-up g+j, the stand-in's conditions of 2026-12-11). The default takes one
    /// call at a time through `search`. A helper may take the next call before it has answered
    /// the last (a GPU that queues one call while another runs, so it does not idle between
    /// them); it answers every call it took, or stops.
    ///
    /// The calls of one search share `MintCall::search`, and a helper may carry what it learns
    /// between them: a call may be answered with a hit found in an earlier call of the same
    /// search, below its own range (a range above a known hit needs no search).
    fn stream(&self, src: &dyn MintSource) {
        while let MintNext::Call(c) = src.next(true) {
            let r = self.search(&c.bundle_id, c.start, c.bits);
            if !src.answer(c, r) {
                return;
            }
        }
    }
}

/// One call of a streaming helper (`MintHelper::stream`): the range `start..start + span()`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MintCall {
    /// The same for every call of one search (one bundle's stamp), and never the same for two
    /// searches in a process.
    pub search: u64,
    pub bundle_id: [u8; 16],
    pub start: u64,
    pub bits: u32,
}

/// What `MintSource::next` gives a streaming helper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MintNext {
    Call(MintCall),
    /// Nothing now (only when not waiting).
    Empty,
    /// The searches are over: answer the calls taken, then stop.
    End,
}

/// The searches' side of `MintHelper::stream`.
pub trait MintSource: Sync {
    /// The next call. `wait`: block until there is one or the end (never `Empty`).
    fn next(&self, wait: bool) -> MintNext;
    /// The answer to a call taken from `next`: the smallest hit in its range, or a hit of the same
    /// search below its range, or none. Every hit is checked with the `blake3` crate here.
    /// `false`: take no more calls (a wrong or failed answer; the ranges not answered are
    /// searched on the CPU).
    fn answer(&self, call: MintCall, r: Result<Option<u64>, MintHelperFailed>) -> bool;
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

/// Keys for `MintCall::search`: one per search in the process.
static SEARCH_KEYS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(1);

/// One search (one bundle's stamp), shared with the helper's thread, which may outlive it.
struct Search {
    key: u64,
    bundle_id: [u8; 16],
    /// The next block of `MINT_BLOCK` nonces to hand out.
    next: core::sync::atomic::AtomicU64,
    /// The smallest hit known.
    best: core::sync::atomic::AtomicU64,
    lent: std::sync::Mutex<Lent>,
}

struct Lent {
    /// The ranges the helper holds now (taken and not yet answered).
    ranges: Vec<(u64, u64)>,
    /// The search has ended: the helper takes no more ranges, and an answer of its is discarded.
    over: bool,
}

impl Search {
    fn new(bundle_id: &[u8; 16]) -> Self {
        use core::sync::atomic::{AtomicU64, Ordering};
        Search {
            key: SEARCH_KEYS.fetch_add(1, Ordering::Relaxed),
            bundle_id: *bundle_id,
            next: AtomicU64::new(0),
            best: AtomicU64::new(u64::MAX),
            lent: std::sync::Mutex::new(Lent { ranges: Vec::new(), over: false }),
        }
    }

    fn lent(&self) -> std::sync::MutexGuard<'_, Lent> {
        // nothing panics while holding it; a poisoned lock still holds the right state
        self.lent.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// A burst's searches, as the helper's thread sees them.
struct Stream {
    bits: u32,
    span: u64,
    q: std::sync::Mutex<Queue>,
    cv: std::sync::Condvar,
}

struct Queue {
    /// The search being minted first, then the next one if it is known (`PostageBurst::mint`'s
    /// `next`).
    searches: std::collections::VecDeque<std::sync::Arc<Search>>,
    /// The burst is over.
    end: bool,
    /// The helper answered wrongly or failed: it is not asked again in this burst.
    refused: bool,
}

impl Stream {
    fn q(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.q.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl MintSource for Stream {
    /// The search being minted while no hit of it is known (two calls in flight on one search: the
    /// second is the one that keeps the helper busy while the first is answered), then the next
    /// search of the burst (its first ranges while the CPU finishes the one before).
    fn next(&self, wait: bool) -> MintNext {
        use core::sync::atomic::Ordering;
        let mut q = self.q();
        loop {
            if q.end || q.refused {
                return MintNext::End;
            }
            for s in &q.searches {
                let mut l = s.lent();
                if l.over || s.best.load(Ordering::Relaxed) != u64::MAX {
                    continue;
                }
                let start = s.next.fetch_add(self.span / MINT_BLOCK, Ordering::Relaxed).saturating_mul(MINT_BLOCK);
                let end = start.saturating_add(self.span);
                l.ranges.push((start, end));
                return MintNext::Call(MintCall { search: s.key, bundle_id: s.bundle_id, start, bits: self.bits });
            }
            if !wait {
                return MintNext::Empty;
            }
            q = self.cv.wait_timeout(q, std::time::Duration::from_millis(50)).map_or_else(|e| e.into_inner().0, |r| r.0);
        }
    }

    fn answer(&self, call: MintCall, r: Result<Option<u64>, MintHelperFailed>) -> bool {
        use core::sync::atomic::Ordering;
        let range = (call.start, call.start.saturating_add(self.span));
        // a hit in the range, or one of this search below it (found by an earlier call): every
        // range below the call's was handed out before it, so the smallest hit is still the
        // search's, and a range above a known hit needs no search. Anything else is wrong or
        // broken, whether or not the answer is still wanted: the helper is not asked again in this
        // burst, and its ranges are searched on the CPU.
        let hit = match r {
            Ok(None) => None,
            Ok(Some(n)) if n < range.1 && postage_bits(&call.bundle_id, &n.to_be_bytes()) >= self.bits => Some(n),
            _ => {
                self.q().refused = true;
                return false;
            }
        };
        let q = self.q();
        if q.refused {
            return false;
        }
        // a search that is over has gone from the queue, and a range covered on the CPU from its
        // search: the answer is discarded
        if let Some(s) = q.searches.iter().find(|s| s.key == call.search && s.bundle_id == call.bundle_id) {
            let mut l = s.lent();
            if let Some(at) = l.ranges.iter().position(|x| *x == range).filter(|_| !l.over) {
                if let Some(n) = hit {
                    s.best.fetch_min(n, Ordering::Relaxed);
                }
                l.ranges.swap_remove(at);
            }
        }
        !q.end
    }
}

/// Mints a burst of bundles one at a time, in order, on up to `threads` threads and the installed
/// mint helper, each with the result of `postage_mint` (M4c speed-up g+j, the stand-in's
/// conditions of 2026-12-11; provisional for orch).
///
/// The burst keeps one thread for the helper (`MintHelper::stream`) across its bundles. With the
/// next bundle's id given to `mint` (`next`), the helper starts on the next bundle's first range
/// as soon as a hit of the current one is known, while the CPU finishes the current one; and a
/// helper that queues calls is never left without one between bundles. Each search is as
/// `postage_mint_parallel` describes: ranges come from the same counter as the CPU's blocks, a
/// range the helper still holds below the best hit when the CPU is done is searched on the CPU
/// (§15.19: the search does not wait for the helper), every hit is checked with the `blake3`
/// crate, and the result is the smallest hit, which is the sequential search's when the helper
/// misses no hit (a helper that misses one can only move it to a later, still valid nonce).
pub struct PostageBurst {
    bits: u8,
    threads: usize,
    helper: Option<std::sync::Arc<dyn MintHelper>>,
    stream: Option<std::sync::Arc<Stream>>,
}

impl PostageBurst {
    /// A burst with the installed helper (`set_mint_helper`). `bits > 32` is refused.
    pub fn new(bits: u8, threads: usize) -> Result<Self, CryptoError> {
        Self::with(bits, threads, mint_helper())
    }

    /// A burst with this helper (or none) instead of the installed one.
    pub fn with(bits: u8, threads: usize, helper: Option<std::sync::Arc<dyn MintHelper>>) -> Result<Self, CryptoError> {
        if bits > POSTAGE_MAX_BITS {
            return Err(CryptoError::PostageBitsOutOfRange);
        }
        // below 16 bits the threads and the helper cost more than they save
        let helper = helper.filter(|h| bits >= 16 && h.span().is_power_of_two() && h.span() >= MINT_BLOCK);
        Ok(PostageBurst { bits, threads: threads.max(1), helper, stream: None })
    }

    /// The nonce for `bundle_id`, as `postage_mint` finds it. `next`: the bundle this burst mints
    /// next, if known, so the helper can start on it.
    pub fn mint(&mut self, bundle_id: &[u8; 16], next: Option<&[u8; 16]>) -> [u8; 8] {
        use core::sync::atomic::{AtomicU64, Ordering};
        let bits = self.bits;
        if (self.threads <= 1 && self.helper.is_none()) || bits < 16 {
            return postage_mint(bundle_id, bits).unwrap_or_else(|_| mint_reference(bundle_id, bits));
        }
        let s = self.start(bundle_id, next);
        let (next, best) = (&s.next, &s.best);
        let id = lanes::prepare(bundle_id);
        let threads = self.threads;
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
        std::thread::scope(|sc| {
            for _ in 1..threads {
                sc.spawn(search);
            }
            search();
        });
        // the helper's ranges in flight that lie below the best hit: on the CPU, each until the
        // helper answers for it or the CPU has covered it; then the search ends, and a later
        // answer of the helper's is discarded
        loop {
            let (start, end) = {
                let mut l = s.lent();
                let b = best.load(Ordering::Relaxed);
                match l.ranges.iter().filter(|r| r.0 < b).min().copied() {
                    Some(r) => r,
                    None => {
                        l.over = true;
                        break;
                    }
                }
            };
            let steal = AtomicU64::new(start / MINT_BLOCK);
            let lent = |s: &Search| s.lent().ranges.contains(&(start, end));
            let take = || {
                loop {
                    let b = steal.fetch_add(1, Ordering::Relaxed).saturating_mul(MINT_BLOCK);
                    if b >= end || b >= best.load(Ordering::Relaxed) || !lent(&s) {
                        return;
                    }
                    if let Some(n) = lanes::first_hit(&id, b, b.saturating_add(MINT_BLOCK).min(end), u32::from(bits)) {
                        best.fetch_min(n, Ordering::Relaxed);
                        return;
                    }
                }
            };
            std::thread::scope(|sc| {
                for _ in 1..threads {
                    sc.spawn(take);
                }
                take();
            });
            // covered here, or answered by the helper: either way no longer the helper's
            s.lent().ranges.retain(|r| *r != (start, end));
        }
        if let Some(st) = &self.stream {
            let mut q = st.q();
            q.searches.retain(|x| x.key != s.key);
            st.cv.notify_all();
        }
        // checked with the crate, as in `postage_mint`
        let nonce = best.load(Ordering::Relaxed).to_be_bytes();
        if postage_bits(bundle_id, &nonce) >= u32::from(bits) { nonce } else { mint_reference(bundle_id, bits) }
    }

    /// The search for `bundle_id`: the one the helper may already have started (the last `next`),
    /// or a new one; `next` is queued behind it. Starts the helper's thread at the first call.
    fn start(&mut self, bundle_id: &[u8; 16], next: Option<&[u8; 16]>) -> std::sync::Arc<Search> {
        let Some(h) = self.helper.clone() else { return std::sync::Arc::new(Search::new(bundle_id)) };
        let st = match &self.stream {
            Some(st) => st.clone(),
            None => {
                let st = std::sync::Arc::new(Stream { bits: u32::from(self.bits), span: h.span(), q: std::sync::Mutex::new(Queue { searches: Default::default(), end: false, refused: false }), cv: Default::default() });
                let src = st.clone();
                // not joined (§15.19); if it cannot be started, the CPU searches alone
                let _ = std::thread::Builder::new().name("hp-mint-helper".into()).spawn(move || h.stream(&*src));
                self.stream = Some(st.clone());
                st
            }
        };
        let mut q = st.q();
        // a search queued for another bundle (a `next` that did not come) is dropped
        while q.searches.front().is_some_and(|s| s.bundle_id != *bundle_id) {
            if let Some(s) = q.searches.pop_front() {
                s.lent().over = true;
            }
        }
        if q.searches.is_empty() {
            q.searches.push_back(std::sync::Arc::new(Search::new(bundle_id)));
        }
        q.searches.truncate(1);
        if let Some(n) = next {
            q.searches.push_back(std::sync::Arc::new(Search::new(n)));
        }
        st.cv.notify_all();
        q.searches.front().cloned().unwrap_or_else(|| std::sync::Arc::new(Search::new(bundle_id)))
    }
}

impl Drop for PostageBurst {
    fn drop(&mut self) {
        if let Some(st) = &self.stream {
            let mut q = st.q();
            q.end = true;
            for s in q.searches.drain(..) {
                s.lent().over = true;
            }
            st.cv.notify_all();
        }
    }
}

/// `postage_mint_parallel` with this helper (or none) instead of the installed one.
pub fn postage_mint_with(bundle_id: &[u8; 16], bits: u8, threads: usize, helper: Option<std::sync::Arc<dyn MintHelper>>) -> Result<[u8; 8], CryptoError> {
    Ok(PostageBurst::with(bits, threads, helper)?.mint(bundle_id, None))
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

    /// With a helper that is honest, fails or reports false hits, the minted nonce is the
    /// sequential search's. (A helper that misses hits can move it to a later, still valid nonce:
    /// `a_helper_that_misses_hits_still_gives_a_valid_stamp`.)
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

    /// A helper that misses hits (answers "no hit" for a range that has one) cannot make the
    /// minter return a bad stamp: every nonce is checked, so the stamp still verifies, at a nonce
    /// no lower than the sequential search's. Only false hits are caught; a missed hit costs work.
    #[test]
    fn a_helper_that_misses_hits_still_gives_a_valid_stamp() {
        struct Blind {
            span: u64,
        }
        impl MintHelper for Blind {
            fn span(&self) -> u64 {
                self.span
            }
            fn search(&self, _: &[u8; 16], _: u64, _: u32) -> Result<Option<u64>, MintHelperFailed> {
                Ok(None)
            }
        }
        for k in 0u8..6 {
            let id: [u8; 16] = core::array::from_fn(|i| k.wrapping_mul(41) ^ (i as u8).wrapping_mul(23));
            let want = u64::from_be_bytes(postage_mint(&id, 17).unwrap());
            for (threads, span) in [(1, 1u64 << 12), (2, 1 << 14), (4, 1 << 16)] {
                let n = postage_mint_with(&id, 17, threads, Some(std::sync::Arc::new(Blind { span }))).unwrap();
                assert!(postage_verify(&id, &n, 17), "id {k} threads {threads} span {span}");
                assert!(u64::from_be_bytes(n) >= want, "id {k}: no nonce below the lowest");
            }
            let mut b = PostageBurst::with(17, 2, Some(std::sync::Arc::new(Blind { span: 1 << 13 }))).unwrap();
            let n = b.mint(&id, None);
            assert!(postage_verify(&id, &n, 17) && u64::from_be_bytes(n) >= want, "id {k}: burst");
        }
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

    /// A helper that streams (speed-up g+j): it takes a second call before answering the first,
    /// as a GPU that queues one, and carries a hit between the calls of one search. `mode`: 0
    /// honest, 1 fails, 2 reports a wrong nonce, 3 hangs, each from its `bad_at`-th call on.
    struct Streamer {
        span: u64,
        mode: u8,
        bad_at: u64,
        calls: std::sync::Mutex<Vec<([u8; 16], u64)>>,
    }

    impl MintHelper for Streamer {
        fn span(&self) -> u64 {
            self.span
        }
        fn search(&self, _: &[u8; 16], _: u64, _: u32) -> Result<Option<u64>, MintHelperFailed> {
            Err(MintHelperFailed)
        }
        fn stream(&self, src: &dyn MintSource) {
            let mut queued: std::collections::VecDeque<MintCall> = Default::default();
            let mut known: Option<(u64, u64)> = None;
            let mut ended = false;
            loop {
                while queued.len() < 2 && !ended {
                    match src.next(queued.is_empty()) {
                        MintNext::Call(c) => queued.push_back(c),
                        MintNext::Empty => break,
                        MintNext::End => ended = true,
                    }
                }
                let Some(c) = queued.pop_front() else { return };
                let k = {
                    let mut v = self.calls.lock().unwrap();
                    v.push((c.bundle_id, c.start));
                    v.len() as u64
                };
                std::thread::sleep(std::time::Duration::from_micros(300));
                let r = if k < self.bad_at || self.mode == 0 {
                    match known {
                        // a hit of this search found earlier: the range above it is not searched
                        Some((key, n)) if key == c.search && n < c.start => Ok(Some(n)),
                        _ => Ok(lanes::first_hit(&lanes::prepare(&c.bundle_id), c.start, c.start + self.span, c.bits)),
                    }
                } else {
                    match self.mode {
                        1 => Err(MintHelperFailed),
                        2 => Ok(Some(c.start + 1)),
                        _ => {
                            std::thread::sleep(std::time::Duration::from_secs(30));
                            Ok(None)
                        }
                    }
                };
                if let Ok(Some(n)) = r {
                    known = Some((c.search, n));
                }
                if !src.answer(c, r) {
                    return;
                }
            }
        }
    }

    fn burst_ids(seed: u8, n: usize) -> Vec<[u8; 16]> {
        (0..n).map(|k| core::array::from_fn(|i| seed.wrapping_mul(31) ^ (k as u8).wrapping_mul(97) ^ (i as u8).wrapping_mul(59))).collect()
    }

    /// Speed-up g+j: a burst minted with a streaming helper that is honest, fails or reports false
    /// hits gives every bundle the sequential search's nonce, and a helper that fails, lies or hangs in the middle of the
    /// stream does not hold the burst up. An honest helper is handed the next bundle (`next`)
    /// before that bundle's `mint` is called.
    ///
    /// That last check used to count the next bundle's calls already taken when its `mint` began.
    /// That races the fake helper's call in flight (a 300 µs sleep, about 1 ms or more on Windows)
    /// against the CPU's last blocks of the current bundle: the stand-in's Windows PC lost it every
    /// time, and a loaded Linux machine about two runs in three (Cloud helper, 2026-12-12). It now
    /// waits, between two `mint` calls, for the helper to take a call on the next bundle: only
    /// `next` can have given the helper that bundle's id, since its `mint` has not been called. How
    /// much the early start saves is a matter of timing, measured on real GPUs (the spike).
    #[test]
    fn a_burst_with_a_streaming_helper_mints_each_bundle_as_postage_mint() {
        let ids = burst_ids(7, 8);
        let want: Vec<[u8; 8]> = ids.iter().map(|id| postage_mint(id, 17).unwrap()).collect();
        for mode in 0..4u8 {
            for (threads, span, bad_at) in [(1, 1u64 << 12, 3u64), (3, 1 << 14, 5), (2, 1 << 16, 2)] {
                let h = std::sync::Arc::new(Streamer { span, mode, bad_at, calls: Default::default() });
                let t = std::time::Instant::now();
                let mut b = PostageBurst::with(17, threads, Some(h.clone())).unwrap();
                let mut waited = std::time::Duration::ZERO;
                for (k, id) in ids.iter().enumerate() {
                    assert_eq!(b.mint(id, ids.get(k + 1)), want[k], "mode {mode} threads {threads} span {span} bundle {k}");
                    if let Some(n) = ids.get(k + 1).filter(|_| mode == 0) {
                        let w = std::time::Instant::now();
                        while !h.calls.lock().unwrap().iter().any(|(c, _)| c == n) {
                            assert!(w.elapsed() < std::time::Duration::from_secs(5), "threads {threads} span {span}: the helper was not handed bundle {} before its mint", k + 1);
                            std::thread::sleep(std::time::Duration::from_millis(1));
                        }
                        waited += w.elapsed();
                    }
                }
                let t = t.elapsed().saturating_sub(waited);
                drop(b);
                assert!(t < std::time::Duration::from_secs(15), "mode {mode}: the burst did not wait for the helper ({t:?})");
                if mode != 0 {
                    assert!(h.calls.lock().unwrap().len() as u64 <= bad_at + 1, "mode {mode}: a helper that went wrong is not asked again");
                }
            }
        }
    }

    /// Bundles whose hit lies in the helper's first range, in a later range, and far out: the
    /// burst's nonces are the sequential search's, with the default (one call at a time) helper
    /// and with a streaming one, and without a `next`.
    #[test]
    fn a_burst_finds_hits_in_the_first_and_in_later_ranges() {
        let span = 1u64 << 13;
        let mut first = Vec::new();
        let mut later = Vec::new();
        for id in burst_ids(11, 64) {
            let n = u64::from_be_bytes(postage_mint(&id, 16).unwrap());
            if n < span && first.len() < 3 {
                first.push(id);
            } else if n >= 4 * span && later.len() < 3 {
                later.push(id);
            }
        }
        assert!(first.len() == 3 && later.len() == 3, "found {} and {}", first.len(), later.len());
        let ids: Vec<[u8; 16]> = first.iter().zip(&later).flat_map(|(a, b)| [*a, *b]).collect();
        let fake: std::sync::Arc<dyn MintHelper> = std::sync::Arc::new(Fake { span, lie: 0, calls: Default::default() });
        let streamer: std::sync::Arc<dyn MintHelper> = std::sync::Arc::new(Streamer { span, mode: 0, bad_at: u64::MAX, calls: Default::default() });
        for h in [fake, streamer] {
            for with_next in [true, false] {
                let mut b = PostageBurst::with(16, 2, Some(h.clone())).unwrap();
                for (k, id) in ids.iter().enumerate() {
                    let next = if with_next { ids.get(k + 1) } else { None };
                    assert_eq!(b.mint(id, next), postage_mint(id, 16).unwrap(), "bundle {k} next {with_next}");
                }
            }
        }
        // a `next` that is not minted next is dropped, and the bundle minted instead is right
        let mut b = PostageBurst::with(16, 2, Some(std::sync::Arc::new(Streamer { span, mode: 0, bad_at: u64::MAX, calls: Default::default() }))).unwrap();
        assert_eq!(b.mint(&ids[0], Some(&ids[1])), postage_mint(&ids[0], 16).unwrap());
        assert_eq!(b.mint(&ids[2], None), postage_mint(&ids[2], 16).unwrap());
        assert_eq!(b.mint(&ids[1], None), postage_mint(&ids[1], 16).unwrap());
        assert_eq!(PostageBurst::with(33, 2, None).err(), Some(CryptoError::PostageBitsOutOfRange));
    }

    /// Dropping a burst ends its helper's stream (the stand-in's review of g+j): the helper's
    /// thread, waiting in `next` or holding a queued `next` search, returns soon after.
    #[test]
    fn dropping_a_burst_ends_the_helpers_stream() {
        struct Ends {
            span: u64,
            done: std::sync::Arc<core::sync::atomic::AtomicBool>,
        }
        impl MintHelper for Ends {
            fn span(&self) -> u64 {
                self.span
            }
            fn search(&self, id: &[u8; 16], start: u64, bits: u32) -> Result<Option<u64>, MintHelperFailed> {
                // Honest: an `Ok(None)` here, without searching, would claim "no hit in this span"
                // falsely and, when the helper claims the low ranges first (a debug build), move
                // the result past the lowest nonce (the stand-in's finding, 2026-12-12).
                std::thread::sleep(std::time::Duration::from_millis(2));
                Ok(lanes::first_hit(&lanes::prepare(id), start, start + self.span, bits))
            }
            fn stream(&self, src: &dyn MintSource) {
                while let MintNext::Call(c) = src.next(true) {
                    let r = self.search(&c.bundle_id, c.start, c.bits);
                    if !src.answer(c, r) {
                        break;
                    }
                }
                self.done.store(true, core::sync::atomic::Ordering::SeqCst);
            }
        }
        let ids = burst_ids(5, 3);
        for with_next in [false, true] {
            let done = std::sync::Arc::new(core::sync::atomic::AtomicBool::new(false));
            let mut b = PostageBurst::with(16, 2, Some(std::sync::Arc::new(Ends { span: 1 << 13, done: done.clone() }))).unwrap();
            for (k, id) in ids.iter().enumerate() {
                let next = if with_next { ids.get(k + 1).or(Some(&ids[0])) } else { None };
                assert_eq!(b.mint(id, next), postage_mint(id, 16).unwrap(), "bundle {k} next {with_next}");
            }
            std::thread::sleep(std::time::Duration::from_millis(120));
            assert!(!done.load(core::sync::atomic::Ordering::SeqCst), "next {with_next}: the stream waits while the burst lives");
            drop(b);
            let t = std::time::Instant::now();
            while !done.load(core::sync::atomic::Ordering::SeqCst) && t.elapsed() < std::time::Duration::from_secs(2) {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(done.load(core::sync::atomic::Ordering::SeqCst), "next {with_next}: the helper's stream ended after the drop");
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
