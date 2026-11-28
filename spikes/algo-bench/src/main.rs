// Micro-benchmarks of the routing decision algorithms (real BLAKE3, real data-structure sizes).
use std::collections::{BTreeMap, HashMap};
use std::hint::black_box;
use std::time::Instant;

const M_I: usize = 1 << 15; // interest filter bits
const M_H: usize = 1 << 14; // heard filter bits
const K: usize = 4;

fn tag(key: &[u8; 32], epoch: u64) -> u64 {
    u64::from_le_bytes(blake3::keyed_hash(key, &epoch.to_le_bytes()).as_bytes()[..8].try_into().unwrap())
}
fn positions(tag: u64, salt_key: &[u8; 32]) -> [u16; K] {
    let h = blake3::keyed_hash(salt_key, &tag.to_le_bytes());
    let b = h.as_bytes();
    let mut o = [0u16; K];
    for i in 0..K {
        o[i] = u16::from_le_bytes([b[2 * i], b[2 * i + 1]]) & (M_I as u16 - 1);
    }
    o
}
#[inline]
fn test(f: &[u64], p: &[u16; K], mask: u16) -> bool {
    p.iter().all(|&q| {
        let q = (q & mask) as usize;
        f[q >> 6] >> (q & 63) & 1 == 1
    })
}
#[inline]
fn set(f: &mut [u64], p: &[u16; K], mask: u16) {
    for &q in p {
        let q = (q & mask) as usize;
        f[q >> 6] |= 1 << (q & 63);
    }
}

struct BitW { out: Vec<u8>, acc: u64, nb: u32 }
impl BitW {
    fn put(&mut self, v: u64, bits: u32) {
        self.acc |= v << self.nb;
        self.nb += bits;
        while self.nb >= 8 { self.out.push(self.acc as u8); self.acc >>= 8; self.nb -= 8; }
    }
}
// Golomb-Rice coding of a sorted position list
fn gr_encode(pos: &[u32], universe: u32) -> (Vec<u8>, u32) {
    let n = pos.len().max(1) as f64;
    let mean = universe as f64 / n;
    let r = (mean * 0.69).log2().floor().max(0.0) as u32;
    let mut w = BitW { out: Vec::new(), acc: 0, nb: 0 };
    let mut last = 0u32;
    for (i, &p) in pos.iter().enumerate() {
        let gap = if i == 0 { p } else { p - last - 1 };
        last = p;
        for _ in 0..(gap >> r) { w.put(1, 1); }
        w.put(0, 1);
        if r > 0 { w.put((gap & ((1 << r) - 1)) as u64, r); }
    }
    w.put(0, 7);
    (w.out, r)
}
fn gr_decode(data: &[u8], r: u32, n: usize) -> Vec<u32> {
    let mut out = Vec::with_capacity(n);
    let mut bit = 0usize;
    let mut last = 0u32;
    for i in 0..n {
        let mut q = 0u32;
        loop {
            let b = (data[bit >> 3] >> (bit & 7)) & 1;
            bit += 1;
            if b == 0 { break; }
            q += 1;
        }
        let mut rem = 0u32;
        for j in 0..r {
            rem |= (((data[bit >> 3] >> (bit & 7)) & 1) as u32) << j;
            bit += 1;
        }
        let gap = (q << r) | rem;
        let p = if i == 0 { gap } else { last + 1 + gap };
        last = p;
        out.push(p);
    }
    out
}
fn bench<F: FnMut()>(name: &str, iters: u32, mut f: F) -> f64 {
    for _ in 0..(iters / 10).max(1) { f(); }
    let t = Instant::now();
    for _ in 0..iters { f(); }
    let us = t.elapsed().as_secs_f64() * 1e6 / iters as f64;
    println!("{name:<62} {us:>12.2} us");
    us
}
struct Xs(u64);
impl Xs {
    fn next(&mut self) -> u64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; self.0 }
}
fn set_positions(f: &[u64], m: usize) -> Vec<u32> {
    (0..m as u32).filter(|&q| f[(q >> 6) as usize] >> (q & 63) & 1 == 1).collect()
}

fn main() {
    let key = [7u8; 32];
    let salt = *blake3::hash(b"hour-salt-123").as_bytes();
    let mut rng = Xs(0x1234_5678_9abc_def0);

    bench("derive one tag (BLAKE3 keyed)", 200_000, || { black_box(tag(black_box(&key), 42)); });
    bench("derive 4 filter positions for a tag", 200_000, || { black_box(positions(black_box(99), &salt)); });

    // interest filter of a typical device: 24 keys x 4 epochs = 96 tags
    let keys: Vec<[u8; 32]> = (0..24).map(|i| *blake3::hash(&[i as u8]).as_bytes()).collect();
    let mut ifilt = vec![0u64; M_I / 64];
    bench("build interest filter, 96 tags (hourly, per device)", 5_000, || {
        ifilt.iter_mut().for_each(|w| *w = 0);
        for k in &keys { for e in 0..4 { set(&mut ifilt, &positions(tag(k, e), &salt), M_I as u16 - 1); } }
    });
    let ipos = set_positions(&ifilt, M_I);
    let (enc, r) = gr_encode(&ipos, M_I as u32);
    println!("  interest filter: {} set bits of {}, Golomb-Rice coded = {} bytes (dense = {} bytes)", ipos.len(), M_I, enc.len(), M_I / 8);
    bench("  encode interest filter", 20_000, || { black_box(gr_encode(black_box(&ipos), M_I as u32)); });
    bench("  decode interest filter", 20_000, || { black_box(gr_decode(black_box(&enc), r, ipos.len())); });
    assert_eq!(gr_decode(&enc, r, ipos.len()), ipos);

    // heard sketch: 4 half-hour filters of 2^14 bits; busy node met 40, 32, 24, 16 devices in the buckets
    let mut heard = vec![vec![0u64; M_H / 64]; 4];
    for b in 0..4 {
        for _ in 0..(40 - b * 8) * 96 {
            let p = positions(rng.next(), &salt);
            set(&mut heard[b], &p, M_H as u16 - 1);
        }
    }
    let mut tot = 0;
    for h in &heard {
        let pos = set_positions(h, M_H);
        let (e, _) = gr_encode(&pos, M_H as u32);
        tot += e.len().min(M_H / 8);
    }
    println!("  heard sketch (4 filters, busy node, 40..16 devices per half-hour): {} bytes on the wire (dense = {})", tot, 4 * M_H / 8);
    bench("merge a neighbour's interest filter into heard sketch", 200_000, || {
        for &q in &ipos { let q = (q as usize) & (M_H - 1); heard[0][q >> 6] |= 1 << (q & 63); }
    });

    // tag table: D distinct tags held by this carrier, positions cached for the current salt
    for d in [2_000usize, 20_000, 100_000] {
        let tags: Vec<u64> = (0..d).map(|_| rng.next()).collect();
        let t = Instant::now();
        let cache: Vec<[u16; K]> = tags.iter().map(|&t| positions(t, &salt)).collect();
        let rebuild_ms = t.elapsed().as_secs_f64() * 1e3;
        let mut hits = 0u32;
        let us = bench(&format!("contact scan: {d} distinct tags vs I + 4+4 heard filters"), if d > 50_000 { 200 } else { 2_000 }, || {
            for p in &cache {
                if test(&ifilt, p, M_I as u16 - 1) { hits += 1; continue; }
                let mut mine = 4u8;
                let mut theirs = 4u8;
                for b in 0..4 {
                    if mine == 4 && test(&heard[b], p, M_H as u16 - 1) { mine = b as u8; }
                    if theirs == 4 && test(&heard[3 - b], p, M_H as u16 - 1) { theirs = b as u8; }
                }
                if theirs < mine { hits += 1; }
            }
        });
        println!("  -> {:.1} ns per tag; hourly position rebuild {:.1} ms; cache {} KB", us * 1e3 / d as f64, rebuild_ms, d * 8 / 1024);
        black_box(hits);
    }

    // summary vector: Bloom of held bundle ids so the peer does not re-send what we have
    for n in [2_000usize, 50_000] {
        let ids: Vec<u64> = (0..n).map(|_| rng.next()).collect();
        let bits = (n * 10).next_power_of_two();
        let mut f = vec![0u64; bits / 64];
        bench(&format!("summary vector build, {n} bundle ids ({} KB)", bits / 8 / 1024), 200, || {
            f.iter_mut().for_each(|w| *w = 0);
            for &id in &ids {
                let h2 = id.rotate_left(32) | 1;
                for i in 0..7u64 { let q = (id.wrapping_add(h2.wrapping_mul(i)) as usize) & (bits - 1); f[q >> 6] |= 1 << (q & 63); }
            }
        });
    }

    // relay store index: eviction order (priority, expiry, postage) over 400k bundles (200 MB / 480 B)
    let mut idx: BTreeMap<(u8, u32, u8, u64), ()> = BTreeMap::new();
    let t = Instant::now();
    for _ in 0..400_000 { let x = rng.next(); idx.insert(((x & 7) as u8, (x >> 8) as u32 & 0xFFFFF, (x >> 40) as u8 & 31, x), ()); }
    println!("{:<62} {:>12.1} ms   ({} entries)", "relay store index: insert 400k (BTreeMap)", t.elapsed().as_secs_f64() * 1e3, idx.len());
    bench("relay store: evict-lowest + insert (steady state)", 200_000, || {
        let k = *idx.keys().next().unwrap();
        idx.remove(&k);
        let x = rng.next();
        idx.insert(((x & 7) as u8, (x >> 8) as u32 & 0xFFFFF, (x >> 40) as u8 & 31, x), ());
    });
    let mut dedup: HashMap<u128, u32> = HashMap::with_capacity(400_000);
    for i in 0..400_000u32 { dedup.insert((rng.next() as u128) << 64 | rng.next() as u128, i); }
    let probe: Vec<u128> = (0..1000).map(|_| (rng.next() as u128) << 64 | rng.next() as u128).collect();
    bench("dedup lookup by bundle_id among 400k (x1000)", 2_000, || { for p in &probe { black_box(dedup.get(p)); } });

    let mut hints: HashMap<u64, u32> = HashMap::new();
    for i in 0..2000u32 { hints.insert(rng.next(), i); }
    let h = *hints.keys().next().unwrap();
    bench("session lookup by rotating hint (2000 sessions)", 1_000_000, || { black_box(hints.get(black_box(&h))); });
    bench("postage verify (one BLAKE3 of 24 bytes)", 500_000, || { black_box(blake3::hash(black_box(&[1u8; 24]))); });
    let t = Instant::now();
    let mut n = 0u64;
    let mut found = 0;
    while found < 20 {
        n += 1;
        let hsh = blake3::hash(&n.to_le_bytes());
        if u32::from_be_bytes(hsh.as_bytes()[..4].try_into().unwrap()).leading_zeros() >= 18 { found += 1; }
    }
    println!("{:<62} {:>12.1} ms   (18-bit, average of 20)", "postage mint, message bundle", t.elapsed().as_secs_f64() * 1e3 / 20.0);
}
