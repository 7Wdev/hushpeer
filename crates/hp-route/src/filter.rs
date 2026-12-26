//! Positions, bit filters, the interest filter and the heard sketch (spec §3; ALGORITHMS §1–§2),
//! and the link-salted Bloom filters of ack offers and summary vectors (spec §3.6).

use hp_crypto::labels::{ROUTE_LINK_SALT, ROUTE_SALT};
use hp_crypto::{derive_key, keyed_hash, SecretBytes};
use hp_wire::consts::{BLOOM_BITS_PER_ITEM, BLOOM_FILL_PERMILLE, BLOOM_FILL_SIGMAS, BLOOM_HASHES, FILTER_HASHES};
use hp_wire::route::{Bloom, PositionSet, PART_HEADER_LEN};
use hp_wire::FrameSize;

/// `salt_key(period) = DERIVE(ROUTE_SALT, u64_be(period), 32)`.
pub fn salt_key(period: u64) -> SecretBytes<32> {
    derive_key(&ROUTE_SALT, &period.to_be_bytes())
}

/// The four 15-bit positions of `tag` in `period` (spec §3.2).
pub fn positions_with(salt: &SecretBytes<32>, tag: &[u8; 8]) -> [u16; 4] {
    let h = keyed_hash(salt, tag);
    let mut p = [0u16; FILTER_HASHES as usize];
    for (i, x) in p.iter_mut().enumerate() {
        *x = u16::from_be_bytes([h[2 * i], h[2 * i + 1]]) & 0x7FFF;
    }
    p
}

pub fn positions(tag: &[u8; 8], period: u64) -> [u16; 4] {
    positions_with(&salt_key(period), tag)
}

/// A bitset of `2^b` bits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BitFilter {
    b: u8,
    words: Vec<u64>,
}

impl BitFilter {
    pub fn new(b: u8) -> Self {
        Self { b, words: vec![0; ((1usize << b) / 64).max(1)] }
    }
    pub fn log2_bits(&self) -> u8 {
        self.b
    }
    fn mask(&self) -> u16 {
        ((1u32 << self.b) - 1) as u16
    }
    pub fn set(&mut self, p: u16) {
        let p = usize::from(p & self.mask());
        self.words[p / 64] |= 1 << (p % 64);
    }
    pub fn get(&self, p: u16) -> bool {
        let p = usize::from(p & self.mask());
        self.words[p / 64] >> (p % 64) & 1 == 1
    }
    /// All four positions set (folded to this filter's size).
    pub fn contains(&self, pos: &[u16; 4]) -> bool {
        pos.iter().all(|&p| self.get(p))
    }
    pub fn or(&mut self, other: &BitFilter) {
        debug_assert_eq!(self.b, other.b);
        for (a, b) in self.words.iter_mut().zip(&other.words) {
            *a |= *b;
        }
    }
    pub fn clear(&mut self) {
        self.words.iter_mut().for_each(|w| *w = 0);
    }
    pub fn count(&self) -> u32 {
        self.words.iter().map(|w| w.count_ones()).sum()
    }
    /// Fill in percent (rounded down) after folding to `2^b` bits (no fold if `b` ≥ own size).
    pub fn fill_pct_at(&self, b: u8) -> u32 {
        if b >= self.b || b < 6 {
            return self.fill_pct();
        }
        let chunk = (1usize << b) / 64;
        let mut acc = vec![0u64; chunk];
        for (i, w) in self.words.iter().enumerate() {
            acc[i % chunk] |= *w;
        }
        let ones: u64 = acc.iter().map(|w| u64::from(w.count_ones())).sum();
        (ones * 100 / (1u64 << b)) as u32
    }
    /// Fill in percent (rounded down).
    pub fn fill_pct(&self) -> u32 {
        (u64::from(self.count()) * 100 / (1u64 << self.b)) as u32
    }
    pub fn is_empty(&self) -> bool {
        self.words.iter().all(|&w| w == 0)
    }
    /// Folded to `2^b` bits.
    pub fn fold(&self, b: u8) -> BitFilter {
        let mut f = BitFilter::new(b);
        for p in self.iter() {
            f.set(p);
        }
        f
    }
    pub fn iter(&self) -> impl Iterator<Item = u16> + '_ {
        self.words.iter().enumerate().flat_map(|(i, &w)| (0..64).filter(move |k| w >> k & 1 == 1).map(move |k| (i * 64 + k) as u16))
    }
    pub fn to_set(&self) -> PositionSet {
        // positions are below 2^b by construction
        PositionSet::new(self.b, self.iter().collect()).unwrap_or_else(|_| PositionSet::new(15, vec![]).expect("empty set"))
    }
    pub fn from_set(s: &PositionSet) -> BitFilter {
        let mut f = BitFilter::new(s.log2_bits());
        for &p in s.positions() {
            f.set(p);
        }
        f
    }
}

/// Heard sketch (spec §3.5): four buckets, newest first, each with its salt period.
#[derive(Clone, Debug)]
pub struct HeardSketch {
    pub buckets: Vec<(u64, BitFilter)>,
    /// Bucket number (`now_s / bucket_s`) of `buckets[0]`.
    pub current: u64,
    b: u8,
    bucket_s: u64,
}

impl HeardSketch {
    pub fn new(now_s: u64, n: usize, b: u8, bucket_s: u64) -> Self {
        let cur = now_s / bucket_s;
        let buckets = (0..n as u64).map(|k| ((cur.saturating_sub(k) * bucket_s) / 3600, BitFilter::new(b))).collect();
        Self { buckets, current: cur, b, bucket_s }
    }
    /// Rotation at a new bucket (several if buckets were missed).
    pub fn rotate_to(&mut self, now_s: u64) {
        let cur = now_s / self.bucket_s;
        while self.current < cur {
            self.current += 1;
            self.buckets.pop();
            self.buckets.insert(0, ((self.current * self.bucket_s) / 3600, BitFilter::new(self.b)));
        }
    }
    /// OR a neighbour's interest filter (announced for `period`) into `H[0]` if the periods agree.
    pub fn learn(&mut self, period: u64, interest: &BitFilter) {
        if let Some((p, f)) = self.buckets.first_mut()
            && *p == period
        {
            for q in interest.iter() {
                f.set(q);
            }
        }
    }
    /// The smallest bucket index whose filter holds one of `tags`, or the bucket count if none
    /// (the minimum over the tags of each tag's recency).
    pub fn recency(&self, tags: &[[u8; 8]]) -> usize {
        recency(&self.buckets, tags)
    }
    /// The wire form: each bucket folded to `2^b` bits.
    pub fn export(&self, b: u8) -> [(u64, PositionSet); 4] {
        let mut out: Vec<(u64, PositionSet)> = self.buckets.iter().map(|(p, f)| (*p, f.fold(b).to_set())).collect();
        while out.len() < 4 {
            out.push((0, PositionSet::new(b, vec![]).expect("empty")));
        }
        [out[0].clone(), out[1].clone(), out[2].clone(), out[3].clone()]
    }
}

/// Recency over `(period, filter)` buckets, newest first: the first bucket that holds any of
/// `tags`. One salt derivation per bucket.
pub fn recency(buckets: &[(u64, BitFilter)], tags: &[[u8; 8]]) -> usize {
    recency_guarded(buckets, tags, None)
}

/// `recency`, with a bucket whose fill exceeds `guard.0` percent, measured folded to `2^guard.1`
/// bits (the size sent on the link), treated as unknown (G2 (h); production `HEARD_SATURATION`): a
/// bucket with every bit set would claim that its owner has just met everybody.
pub fn recency_guarded(buckets: &[(u64, BitFilter)], tags: &[[u8; 8]], guard: Option<(u32, u8)>) -> usize {
    for (k, (period, f)) in buckets.iter().enumerate() {
        let salt = salt_key(*period);
        // the fill is counted only for a bucket that would decide
        if tags.iter().any(|t| f.contains(&positions_with(&salt, t))) && guard.is_none_or(|(g, b)| f.fill_pct_at(b) <= g) {
            return k;
        }
    }
    buckets.len()
}

/// `link_salt = DERIVE(ROUTE_LINK_SALT, link_secret, 32)` (spec §3.6).
pub fn link_salt(link_secret: &[u8; 32]) -> SecretBytes<32> {
    derive_key(&ROUTE_LINK_SALT, link_secret)
}

/// `bloom_positions(salt, item, m, k)` (spec §3.6).
pub fn bloom_positions(salt: &SecretBytes<32>, item: &[u8], m: usize) -> [usize; BLOOM_HASHES as usize] {
    let h = keyed_hash(salt, item);
    let u1 = u64::from(u32::from_be_bytes([h[0], h[1], h[2], h[3]]));
    let u2 = u64::from(u32::from_be_bytes([h[4], h[5], h[6], h[7]]) | 1);
    let mut p = [0usize; BLOOM_HASHES as usize];
    for (j, x) in p.iter_mut().enumerate() {
        *x = ((u1 + j as u64 * u2) % m as u64) as usize;
    }
    p
}

/// Builds a link-salted Bloom filter of `items`.
pub fn bloom_build<'a>(salt: &SecretBytes<32>, items: impl ExactSizeIterator<Item = &'a [u8]>) -> Bloom {
    let n = items.len();
    let m = Bloom::bits_for(n);
    let mut bits = vec![0u8; m / 8];
    for it in items {
        for p in bloom_positions(salt, it, m) {
            bits[p / 8] |= 0x80 >> (p % 8);
        }
    }
    Bloom { n: n as u16, bits }
}

/// Whether `b` has no more bits set than a filter made of its `n` items has: 7 for each, and in a
/// larger one the average and `BLOOM_FILL_SIGMAS` standard deviations. The variance of the number set
/// is at most 0.0775 of the size.
pub fn bloom_honest(b: &Bloom) -> bool {
    let m = b.bits.len() as u64 * 8;
    let set: u64 = b.bits.iter().map(|x| u64::from(x.count_ones())).sum();
    let sigmas = u64::from(BLOOM_FILL_SIGMAS);
    let spread = (sigmas * sigmas * m * 775 / 10_000).isqrt() + 1;
    let most = (m * u64::from(BLOOM_FILL_PERMILLE)).div_ceil(1000) + spread;
    set <= most.min(u64::from(b.n) * u64::from(BLOOM_HASHES))
}

/// M5a: as [`bloom_build`], but the filter is as large as the frames it takes anyway, and padded
/// with items that are nothing, made of `pad`: up to a quarter, half, three quarters or all of what fits.
/// - Every frame has one size, so the room costs nothing. In an M frame 791 items fit; with up to
///   198 in it, an item that is not there seems to be there once in about 50 000 times. (A filter of
///   10 bits for each item: once in 120. Seven independent positions would give once in 370 000;
///   `bloom_positions` makes them of two numbers, so two items can have most of them in common.)
/// - The peer sees that quarter, not how many items there are: a count that changes slowly is a mark to
///   know a device by after its link identity has changed.
///
/// `max`: the most items the message may name. `less`: makes the filter that many items smaller,
/// so that every position changes from one to the next. The wire is that of a filter for as many items.
pub fn bloom_filled<'a>(salt: &SecretBytes<32>, items: impl ExactSizeIterator<Item = &'a [u8]>, frame: FrameSize, max: usize, less: usize, pad: &[u8; 16]) -> Bloom {
    let n = items.len();
    // the message: count (2 B), size (4 B), bits; cut into parts of this many bytes
    let part = frame.cap() - PART_HEADER_LEN;
    let bytes = (6 + Bloom::bits_for(n + less) / 8).div_ceil(part) * part - 6;
    let fit = (bytes * 8 / BLOOM_BITS_PER_ITEM as usize).min(max).max(n);
    let size = fit.saturating_sub(less).max(n);
    let quarter = fit.div_ceil(4).max(1);
    let all = (n.div_ceil(quarter).max(1) * quarter).min(size);
    let m = Bloom::bits_for(size);
    let mut bits = vec![0u8; m / 8];
    let mut set = |it: &[u8]| {
        for p in bloom_positions(salt, it, m) {
            bits[p / 8] |= 0x80 >> (p % 8);
        }
    };
    items.for_each(&mut set);
    for i in n..all {
        let mut no = [0u8; 18];
        no[..16].copy_from_slice(pad);
        no[16..].copy_from_slice(&(i as u16).to_be_bytes());
        set(&no);
    }
    Bloom { n: size as u16, bits }
}

pub fn bloom_test(salt: &SecretBytes<32>, b: &Bloom, item: &[u8]) -> bool {
    let m = b.bits.len() * 8;
    if m == 0 || b.n == 0 {
        return false;
    }
    bloom_positions(salt, item, m).iter().all(|&p| b.bits[p / 8] & (0x80 >> (p % 8)) != 0)
}
