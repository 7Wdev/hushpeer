// Routing simulator with the REAL sketch mechanism (no identities visible to routing).
// Compares: snw, epidemic, hush-ideal (exact timers + identities), hush-real (filters + TBF).
use std::collections::{HashMap, HashSet};

const N: usize = 200;
const K: usize = 8;
const AREA: f64 = 2000.0;
const RANGE: f64 = 30.0;
const STEP_S: u64 = 10;
const STEPS: usize = 4320;
const MSGS: usize = 400;
const GEN_UNTIL: usize = 2160;
const FRIENDS: usize = 8;
const T0: u64 = 300 * 86400 + 5 * 3600 + 1234; // absolute start, so epoch/hour boundaries fall inside the run

#[derive(Clone)]
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }
    fn f(&mut self) -> f64 { (self.next() >> 11) as f64 / (1u64 << 53) as f64 }
    fn below(&mut self, n: usize) -> usize { (self.next() % n as u64) as usize }
    fn normal(&mut self) -> f64 {
        let u = self.f().max(1e-12);
        (-2.0 * u.ln()).sqrt() * (2.0 * std::f64::consts::PI * self.f()).cos()
    }
    fn exp(&mut self, mean: f64) -> f64 { -self.f().max(1e-12).ln() * mean }
}
fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^ (z >> 31)
}

fn trace(seed: u64, roam: f64) -> (Vec<Vec<(u16, u16)>>, Vec<usize>) {
    let mut r = Rng(seed.wrapping_mul(7919));
    let centers: Vec<[f64; 2]> = (0..K).map(|_| [300.0 + r.f() * (AREA - 600.0), 300.0 + r.f() * (AREA - 600.0)]).collect();
    let home: Vec<usize> = (0..N).map(|_| r.below(K)).collect();
    let mut pos: Vec<[f64; 2]> = home.iter().map(|&h| [centers[h][0] + r.normal() * 120.0, centers[h][1] + r.normal() * 120.0]).collect();
    let mut dest = pos.clone();
    let speed: Vec<f64> = (0..N).map(|_| 0.5 + r.f()).collect();
    let mut pause = vec![0.0f64; N];
    let mut out = Vec::with_capacity(STEPS);
    for _ in 0..STEPS {
        for i in 0..N {
            let d = [dest[i][0] - pos[i][0], dest[i][1] - pos[i][1]];
            let dist = (d[0] * d[0] + d[1] * d[1]).sqrt();
            let arrived = dist < speed[i] * STEP_S as f64;
            if !arrived && pause[i] <= 0.0 {
                pos[i][0] += d[0] / dist * speed[i] * STEP_S as f64;
                pos[i][1] += d[1] / dist * speed[i] * STEP_S as f64;
            }
            pause[i] -= STEP_S as f64;
            if arrived && pause[i] <= 0.0 {
                pos[i] = dest[i];
                pause[i] = r.exp(600.0);
                dest[i] = if r.f() < 1.0 - roam {
                    [centers[home[i]][0] + r.normal() * 120.0, centers[home[i]][1] + r.normal() * 120.0]
                } else {
                    [r.f() * AREA, r.f() * AREA]
                };
            }
        }
        let mut buckets: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        for i in 0..N {
            buckets.entry(((pos[i][0] / RANGE).floor() as i32, (pos[i][1] / RANGE).floor() as i32)).or_default().push(i);
        }
        let mut pairs = Vec::new();
        for (&(cx, cy), mem) in &buckets {
            for dx in -1..=1 {
                for dy in -1..=1 {
                    if let Some(o) = buckets.get(&(cx + dx, cy + dy)) {
                        for &a in mem {
                            for &b in o {
                                if a < b {
                                    let (ex, ey) = (pos[a][0] - pos[b][0], pos[a][1] - pos[b][1]);
                                    if ex * ex + ey * ey <= RANGE * RANGE { pairs.push((a as u16, b as u16)); }
                                }
                            }
                        }
                    }
                }
            }
        }
        pairs.sort();
        out.push(pairs);
    }
    (out, home)
}

#[derive(Clone, Copy, PartialEq)]
enum Proto { Snw, Epidemic, HushIdeal, HushReal }

#[derive(Clone, Copy)]
struct P {
    proto: Proto,
    l: u32,            // spray copies
    m_bits: u32,       // log2 interest filter size
    ms_bits: u32,      // log2 sketch (TBF) size
    k: u32,            // hash functions
    bucket_s: u64,     // TBF time bucket
    salt_s: u64,       // filter salt period
    epoch_s: u64,      // tag epoch
    listen: u64,       // epochs listened
    transitive: u16,   // 0 = off, else penalty in buckets for 2nd-hand knowledge
    margin: u16,       // buckets
    window: u16,       // buckets a heard tag stays useful
    ideal_acks: bool,
    mbox_tags: usize,  // mailbox tags per bundle
}

struct Stats { delivered: f64, median_min: f64, tx: f64, fp_gives: f64, fill: f64, sketch_bytes: f64, i_bits: f64 }

fn positions(tag: u64, salt: u64, k: u32, mask: u64, out: &mut [u32; 8]) {
    let h1 = mix(tag ^ salt.wrapping_mul(0xA24BAED4963EE407));
    let h2 = mix(h1 ^ 0x9FB21C651E98DF25) | 1;
    for i in 0..k as usize { out[i] = (h1.wrapping_add(h2.wrapping_mul(i as u64)) & mask) as u32; }
}

fn run(p: P, contacts: &[Vec<(u16, u16)>], home: &[usize], online_frac: f64, seed: u64) -> Stats {
    let mut r = Rng(seed.wrapping_mul(104729) + 17);
    let mut online = vec![false; N];
    { let mut idx: Vec<usize> = (0..N).collect(); for i in 0..N { let j = i + r.below(N - i); idx.swap(i, j); }
      for &i in idx.iter().take((N as f64 * online_frac) as usize) { online[i] = true; } }
    let mut friends: Vec<Vec<usize>> = vec![vec![]; N];
    for i in 0..N {
        let same: Vec<usize> = (0..N).filter(|&j| j != i && home[j] == home[i]).collect();
        let mut guard = 0;
        while friends[i].len() < FRIENDS && guard < 1000 {
            guard += 1;
            let j = if r.f() < 0.7 && !same.is_empty() { same[r.below(same.len())] } else { r.below(N) };
            if j != i && !friends[i].contains(&j) { friends[i].push(j); friends[j].push(i); }
        }
    }
    // mailboxes: up to 5 friends
    let mboxes: Vec<Vec<usize>> = (0..N).map(|i| { let mut f = friends[i].clone(); for a in 0..f.len() { let b = a + r.below(f.len() - a); f.swap(a, b); } f.truncate(5); f }).collect();
    let mut duties: Vec<Vec<(usize, usize)>> = vec![vec![]; N]; // node -> (owner, idx)
    for o in 0..N { for (i, &m) in mboxes[o].iter().enumerate() { duties[m].push((o, i)); } }
    // messages
    struct Msg { t: usize, src: usize, dst: usize, mb: Vec<usize>, tags: Vec<u64> }
    let mut msgs: Vec<Msg> = (0..MSGS).map(|_| {
        let s = r.below(N);
        let cands: Vec<usize> = (0..N).filter(|&j| home[j] != home[s]).collect();
        let d = cands[r.below(cands.len())];
        let t = r.below(GEN_UNTIL);
        let mut mb = mboxes[d].clone(); for a in 0..mb.len() { let b = a + r.below(mb.len() - a); mb.swap(a, b); } mb.truncate(p.mbox_tags);
        Msg { t, src: s, dst: d, mb, tags: vec![] }
    }).collect();
    msgs.sort_by_key(|m| m.t);
    let dev_key = |n: usize| mix(0xD0 ^ ((n as u64) << 8));
    let mb_key = |o: usize, i: usize| mix(0xB0 ^ ((o as u64) << 8) ^ ((i as u64) << 32));
    let tag_of = |key: u64, epoch: u64| mix(key ^ epoch.wrapping_mul(0xC2B2AE3D27D4EB4F));
    for m in msgs.iter_mut() {
        let e = (T0 + m.t as u64 * STEP_S) / p.epoch_s;
        m.tags.push(tag_of(dev_key(m.dst), e));
        let mbd = &mboxes[m.dst];
        for &b in &m.mb { let i = mbd.iter().position(|&x| x == b).unwrap(); m.tags.push(tag_of(mb_key(m.dst, i), e)); }
    }
    let m_mask = (1u64 << p.m_bits) - 1;
    let ms = 1usize << p.ms_bits;
    let ms_mask = (ms - 1) as u32;
    let real = p.proto == Proto::HushReal;
    let mut ibits: Vec<Vec<u64>> = vec![vec![0u64; (1usize << p.m_bits) / 64]; if real { N } else { 0 }];
    let mut ipos: Vec<Vec<u32>> = vec![vec![]; if real { N } else { 0 }];
    let mut cur: Vec<Vec<u16>> = vec![vec![0u16; ms]; if real { N } else { 0 }];
    let mut prev: Vec<Vec<u16>> = vec![vec![0u16; ms]; if real { N } else { 0 }];
    let mut last_seen = vec![0u32; if p.proto == Proto::HushIdeal { N * N } else { 0 }];
    let mut buf: Vec<HashMap<u32, u32>> = vec![HashMap::new(); N];
    let mut acks: Vec<HashSet<u32>> = vec![HashSet::new(); N];
    let mut delivered: Vec<Option<usize>> = vec![None; MSGS];
    let (mut tx, mut fp_gives) = (0u64, 0u64);
    let (mut fill_acc, mut fill_n, mut sk_bytes, mut sk_n, mut ibit_acc) = (0f64, 0u64, 0f64, 0u64, 0f64);
    let mut nxt = 0usize;
    let mut salt = u64::MAX;
    let mut prev_pairs: HashSet<(u16, u16)> = HashSet::new();
    let mut pp = [0u32; 8];

    for t in 0..STEPS {
        let now = T0 + t as u64 * STEP_S;
        let bkt = (now / p.bucket_s) as u16 + 1;
        if real && now / p.salt_s != salt {
            salt = now / p.salt_s;
            let e_now = now / p.epoch_s;
            for n in 0..N {
                for w in ibits[n].iter_mut() { *w = 0; }
                ipos[n].clear();
                let mut keys = vec![dev_key(n)];
                for &(o, i) in &duties[n] { keys.push(mb_key(o, i)); }
                for key in keys { for de in 0..p.listen { let e = e_now.saturating_sub(de);
                    positions(tag_of(key, e), salt, p.k, m_mask, &mut pp);
                    for i in 0..p.k as usize { let q = pp[i]; if ibits[n][(q / 64) as usize] >> (q % 64) & 1 == 0 { ibits[n][(q / 64) as usize] |= 1 << (q % 64); ipos[n].push(q); } }
                } }
                ibit_acc += ipos[n].len() as f64;
                std::mem::swap(&mut cur[n], &mut prev[n]);
                for v in cur[n].iter_mut() { *v = 0; }
            }
        }
        while nxt < MSGS && msgs[nxt].t <= t {
            buf[msgs[nxt].src].insert(nxt as u32, if matches!(p.proto, Proto::Epidemic) { 1 } else { p.l });
            nxt += 1;
        }
        let imatch = |n: usize, m: &Msg, ibits: &Vec<Vec<u64>>, pp: &mut [u32; 8]| -> bool {
            for &tg in &m.tags { positions(tg, salt, p.k, m_mask, pp);
                if (0..p.k as usize).all(|i| ibits[n][(pp[i] / 64) as usize] >> (pp[i] % 64) & 1 == 1) { return true; } }
            false
        };
        let heard = |n: usize, m: &Msg, cur: &Vec<Vec<u16>>, prev: &Vec<Vec<u16>>, pp: &mut [u32; 8]| -> u16 {
            let mut best = 0u16;
            for &tg in &m.tags {
                positions(tg, salt, p.k, m_mask, pp);
                let a = (0..p.k as usize).map(|i| cur[n][(pp[i] & ms_mask) as usize]).min().unwrap();
                positions(tg, salt.wrapping_sub(1), p.k, m_mask, pp);
                let b = (0..p.k as usize).map(|i| prev[n][(pp[i] & ms_mask) as usize]).min().unwrap();
                best = best.max(a).max(b);
            }
            if best + p.window >= bkt { best } else { 0 }
        };
        let mut now_pairs: HashSet<(u16, u16)> = HashSet::with_capacity(contacts[t].len());
        for &(a16, b16) in &contacts[t] {
            let (a, b) = (a16 as usize, b16 as usize);
            let fresh = !prev_pairs.contains(&(a16, b16));
            now_pairs.insert((a16, b16));
            if real {
                // learn each other's interest filter into the time-stamped sketch
                for (x, y) in [(a, b), (b, a)] { for &q in &ipos[y] { cur[x][(q & ms_mask) as usize] = bkt; } }
                if fresh {
                    let nz = cur[a].iter().filter(|&&v| v != 0).count() + prev[a].iter().filter(|&&v| v != 0).count();
                    fill_acc += nz as f64 / (2 * ms) as f64; fill_n += 1;
                    for arr in [&cur[a], &prev[a], &cur[b], &prev[b]] {
                        let nnz = arr.iter().filter(|&&v| v != 0).count().max(1) as f64;
                        let sparse = nnz * ((ms as f64 / nnz).log2().max(0.0) + 2.0 + 4.0) / 8.0;
                        let dense = ms as f64 * 4.0 / 8.0;
                        sk_bytes += sparse.min(dense);
                    }
                    sk_n += 2;
                    if p.transitive > 0 {
                        let (ca, cb) = (cur[a].clone(), cur[b].clone());
                        for j in 0..ms { if cb[j] > p.transitive && cb[j] - p.transitive > cur[a][j] { cur[a][j] = cb[j] - p.transitive; }
                                         if ca[j] > p.transitive && ca[j] - p.transitive > cur[b][j] { cur[b][j] = ca[j] - p.transitive; } }
                        let (pa, pb) = (prev[a].clone(), prev[b].clone());
                        for j in 0..ms { if pb[j] > p.transitive && pb[j] - p.transitive > prev[a][j] { prev[a][j] = pb[j] - p.transitive; }
                                         if pa[j] > p.transitive && pa[j] - p.transitive > prev[b][j] { prev[b][j] = pa[j] - p.transitive; } }
                    }
                }
            }
            if p.proto == Proto::HushIdeal { last_seen[a * N + b] = t as u32 + 1; last_seen[b * N + a] = t as u32 + 1; }
            if !p.ideal_acks && (acks[a].len() != acks[b].len() || !acks[a].is_empty()) {
                let ua: Vec<u32> = acks[a].difference(&acks[b]).cloned().collect();
                let ub: Vec<u32> = acks[b].difference(&acks[a]).cloned().collect();
                for x in ua { acks[b].insert(x); buf[b].remove(&x); }
                for x in ub { acks[a].insert(x); buf[a].remove(&x); }
            }
            for (a, b) in [(a, b), (b, a)] {
                let ids: Vec<(u32, u32)> = buf[a].iter().map(|(&k, &v)| (k, v)).collect();
                for (id, tok) in ids {
                    let m = &msgs[id as usize];
                    if p.ideal_acks && delivered[id as usize].is_some() { buf[a].remove(&id); continue; }
                    if b == m.dst {
                        tx += 1; if delivered[id as usize].is_none() { delivered[id as usize] = Some(t); }
                        buf[a].remove(&id); acks[a].insert(id); acks[b].insert(id); continue;
                    }
                    if buf[b].contains_key(&id) { continue; }
                    match p.proto {
                        Proto::Epidemic => { tx += 1; buf[b].insert(id, 1); }
                        Proto::Snw => if tok > 1 { buf[a].insert(id, tok - tok / 2); buf[b].insert(id, tok / 2); tx += 1; },
                        Proto::HushIdeal => {
                            let a_mb = m.mb.contains(&a); let b_mb = m.mb.contains(&b);
                            if b_mb && !a_mb {
                                tx += 1; buf[b].insert(id, 1);
                                if tok > 1 { buf[a].insert(id, tok - 1); } else { buf[a].remove(&id); }
                            } else if tok > 1 { buf[a].insert(id, tok - tok / 2); buf[b].insert(id, tok / 2); tx += 1; }
                            else if !a_mb {
                                let sc = |n: usize| { let mut best = last_seen[n * N + m.dst]; for &f in &m.mb { best = best.max(last_seen[n * N + f]); }
                                    if best as usize + 360 >= t + 1 { best } else { 0 } };
                                if sc(b) > sc(a) + 6 { tx += 1; buf[b].insert(id, 1); buf[a].remove(&id); }
                            }
                        }
                        Proto::HushReal => {
                            let a_m = imatch(a, m, &ibits, &mut pp);
                            let b_m = imatch(b, m, &ibits, &mut pp);
                            if b_m && !a_m {
                                if !m.mb.contains(&b) { fp_gives += 1; }
                                tx += 1; buf[b].insert(id, 1);
                                if tok > 1 { buf[a].insert(id, tok - 1); } else { buf[a].remove(&id); }
                            } else if tok > 1 { buf[a].insert(id, tok - tok / 2); buf[b].insert(id, tok / 2); tx += 1; }
                            else if !a_m {
                                let (sa, sb) = (heard(a, m, &cur, &prev, &mut pp), heard(b, m, &cur, &prev, &mut pp));
                                if sb > sa + p.margin { tx += 1; buf[b].insert(id, 1); buf[a].remove(&id); }
                            }
                        }
                    }
                }
            }
        }
        prev_pairs = now_pairs;
        if online_frac > 0.0 {
            for a in 0..N { if !online[a] || buf[a].is_empty() { continue; }
                let ids: Vec<(u32, u32)> = buf[a].iter().map(|(&k, &v)| (k, v)).collect();
                for (id, tok) in ids {
                    let m = &msgs[id as usize];
                    if delivered[id as usize].is_some() && (p.ideal_acks || acks[a].contains(&id)) { buf[a].remove(&id); continue; }
                    if online[m.dst] { tx += 1; if delivered[id as usize].is_none() { delivered[id as usize] = Some(t); } buf[a].remove(&id); acks[a].insert(id); acks[m.dst].insert(id); }
                    else if matches!(p.proto, Proto::HushIdeal | Proto::HushReal) && !m.mb.contains(&a) {
                        let mut tk = tok;
                        for &f in &m.mb { if online[f] && !buf[f].contains_key(&id) && tk > 1 { tk -= 1; buf[f].insert(id, 1); tx += 1; } }
                        buf[a].insert(id, tk);
                    } else if p.proto == Proto::Epidemic {
                        for f in 0..N { if online[f] && !buf[f].contains_key(&id) { buf[f].insert(id, 1); tx += 1; } }
                    }
                }
            }
        }
    }
    let mut lat: Vec<f64> = delivered.iter().enumerate().filter_map(|(i, d)| d.map(|t| (t - msgs[i].t) as f64 * STEP_S as f64 / 60.0)).collect();
    lat.sort_by(|a, b| a.partial_cmp(b).unwrap());
    Stats {
        delivered: lat.len() as f64 / MSGS as f64,
        median_min: if lat.is_empty() { f64::NAN } else { lat[lat.len() / 2] },
        tx: tx as f64 / MSGS as f64,
        fp_gives: fp_gives as f64 / MSGS as f64,
        fill: if fill_n > 0 { fill_acc / fill_n as f64 } else { 0.0 },
        sketch_bytes: if sk_n > 0 { sk_bytes / sk_n as f64 } else { 0.0 },
        i_bits: if real { ibit_acc / (N as f64 * ((STEPS as u64 * STEP_S) / p.salt_s + 1) as f64) } else { 0.0 },
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(|s| s.as_str()).unwrap_or("main");
    if mode == "setup-hash" {
        // M2 step 2: BLAKE3 of run()'s setup (online set, friends, mailboxes, messages), copied
        // verbatim from run() so hp-sim's port can be checked. Encoding: online u8 per device;
        // per device u8(friend count) then u16 per friend; the same for mailboxes; then per message
        // in sorted order u32(t) u16(src) u16(dst) u8(mb count) u16 per mailbox.
        for (seed, roam, frac) in [(1u64, 0.05, 0.0), (2, 0.05, 0.0), (3, 0.05, 0.0), (1, 0.05, 0.1), (1, 0.05, 0.3), (101, 0.15, 0.0)] {
            let (_, home) = trace(seed, roam);
            let mut r = Rng(seed.wrapping_mul(104729) + 17);
            let mut online = vec![false; N];
            { let mut idx: Vec<usize> = (0..N).collect(); for i in 0..N { let j = i + r.below(N - i); idx.swap(i, j); }
              for &i in idx.iter().take((N as f64 * frac) as usize) { online[i] = true; } }
            let mut friends: Vec<Vec<usize>> = vec![vec![]; N];
            for i in 0..N {
                let same: Vec<usize> = (0..N).filter(|&j| j != i && home[j] == home[i]).collect();
                let mut guard = 0;
                while friends[i].len() < FRIENDS && guard < 1000 {
                    guard += 1;
                    let j = if r.f() < 0.7 && !same.is_empty() { same[r.below(same.len())] } else { r.below(N) };
                    if j != i && !friends[i].contains(&j) { friends[i].push(j); friends[j].push(i); }
                }
            }
            let mboxes: Vec<Vec<usize>> = (0..N).map(|i| { let mut f = friends[i].clone(); for a in 0..f.len() { let b = a + r.below(f.len() - a); f.swap(a, b); } f.truncate(5); f }).collect();
            struct Msg { t: usize, src: usize, dst: usize, mb: Vec<usize> }
            let mut msgs: Vec<Msg> = (0..MSGS).map(|_| {
                let s = r.below(N);
                let cands: Vec<usize> = (0..N).filter(|&j| home[j] != home[s]).collect();
                let d = cands[r.below(cands.len())];
                let t = r.below(GEN_UNTIL);
                let mut mb = mboxes[d].clone(); for a in 0..mb.len() { let b = a + r.below(mb.len() - a); mb.swap(a, b); } mb.truncate(3);
                Msg { t, src: s, dst: d, mb }
            }).collect();
            msgs.sort_by_key(|m| m.t);
            let mut h = blake3::Hasher::new();
            for &o in &online { h.update(&[o as u8]); }
            for list in friends.iter().chain(mboxes.iter()) {
                h.update(&[list.len() as u8]);
                for &x in list { h.update(&(x as u16).to_be_bytes()); }
            }
            for m in &msgs {
                h.update(&(m.t as u32).to_be_bytes());
                h.update(&(m.src as u16).to_be_bytes());
                h.update(&(m.dst as u16).to_be_bytes());
                h.update(&[m.mb.len() as u8]);
                for &x in &m.mb { h.update(&(x as u16).to_be_bytes()); }
            }
            println!("seed {seed} roam {roam} online {frac}: setup {}", h.finalize().to_hex());
        }
        return;
    }
    if mode == "trace-hash" {
        // M2 step 0: BLAKE3 of the contact trace of every A1 seed, so that hp-sim's port can be
        // checked. Encoding: for each step u32_be(pair count) then u16_be(a) u16_be(b) per pair;
        // then u8(home) per device.
        for (seed, roam) in [(1u64, 0.05), (2, 0.05), (3, 0.05), (101, 0.15), (102, 0.15), (103, 0.15)] {
            let (tr, home) = trace(seed, roam);
            let mut h = blake3::Hasher::new();
            let mut pairs = 0usize;
            for step in &tr {
                h.update(&(step.len() as u32).to_be_bytes());
                for &(a, b) in step {
                    h.update(&a.to_be_bytes());
                    h.update(&b.to_be_bytes());
                }
                pairs += step.len();
            }
            for &x in &home {
                h.update(&[x as u8]);
            }
            println!("seed {seed} roam {roam}: {} steps, {pairs} contact pairs, trace {}", tr.len(), h.finalize().to_hex());
        }
        return;
    }
    let seeds = [1u64, 2, 3];
    let traces: Vec<_> = seeds.iter().map(|&s| trace(s, 0.05)).collect();
    let base = P { proto: Proto::HushReal, l: 8, m_bits: 15, ms_bits: 14, k: 4, bucket_s: 900, salt_s: 3600, epoch_s: 6 * 3600, listen: 13,
                   transitive: 0, margin: 0, window: 4, ideal_acks: false, mbox_tags: 3 };
    let show = |name: &str, p: P, frac: f64| {
        let rs: Vec<Stats> = traces.iter().zip(seeds).map(|(tr, s)| run(p, &tr.0, &tr.1, frac, s)).collect();
        let avg = |f: fn(&Stats) -> f64| rs.iter().map(f).sum::<f64>() / rs.len() as f64;
        println!("{:<44} {:>4.0}% {:>7.1}% {:>8.1} {:>7.1} {:>7.2} {:>6.1}% {:>8.0} {:>6.0}", name, frac * 100.0, avg(|s| s.delivered) * 100.0,
                 avg(|s| s.median_min), avg(|s| s.tx), avg(|s| s.fp_gives), avg(|s| s.fill) * 100.0, avg(|s| s.sketch_bytes), avg(|s| s.i_bits));
    };
    println!("{:<44} {:>5} {:>8} {:>8} {:>7} {:>7} {:>7} {:>8} {:>6}", "variant", "onl", "deliv", "med min", "tx/msg", "fp/msg", "fill", "sketchB", "Ibits");
    if mode == "main" {
        for frac in [0.0, 0.3] {
            show("snw L=8 (ideal acks)", P { proto: Proto::Snw, ideal_acks: true, ..base }, frac);
            show("epidemic (ideal acks)", P { proto: Proto::Epidemic, ideal_acks: true, ..base }, frac);
            show("hush-ideal, 3 mailbox tags (ideal acks)", P { proto: Proto::HushIdeal, ideal_acks: true, ..base }, frac);
            show("hush-ideal, 3 mailbox tags (gossip acks)", P { proto: Proto::HushIdeal, ..base }, frac);
            show("hush-real base (15min bkt, direct)", base, frac);
            show("hush-real transitive pen=1", P { transitive: 0, ..base }, frac);
            show("hush-real transitive pen=2", P { transitive: 2, ..base }, frac);
        }
    } else if mode == "sweep" {
        for ms in [11u32, 12, 13, 14, 15] { show(&format!("sketch 2^{ms} bits-positions"), P { ms_bits: ms, transitive: 0, ..base }, 0.0); }
        for (b, w, name) in [(300u64, 12u16, "5 min buckets"), (900, 4, "15 min buckets"), (1800, 2, "30 min buckets"), (3600, 1, "60 min buckets")] {
            show(name, P { bucket_s: b, window: w, transitive: 0, ..base }, 0.0); }
        for w in [2u16, 4, 8] { show(&format!("window {w} buckets (15 min)"), P { window: w, transitive: 0, ..base }, 0.0); }
        for mg in [0u16, 1, 2] { show(&format!("margin {mg}"), P { margin: mg, transitive: 0, ..base }, 0.0); }
        for l in [4u32, 8, 16] { show(&format!("spray L={l}"), P { l, transitive: 0, ..base }, 0.0); }
        for mt in [1usize, 3, 5] { show(&format!("mailbox tags per bundle = {mt}"), P { mbox_tags: mt, transitive: 0, ..base }, 0.0); }
        for (e, li, name) in [(6 * 3600u64, 13u64, "epoch 6h x13"), (12 * 3600, 7, "epoch 12h x7"), (24 * 3600, 4, "epoch 24h x4")] {
            show(name, P { epoch_s: e, listen: li, transitive: 0, ..base }, 0.0); }
        for (mb, k) in [(13u32, 4u32), (14, 4), (15, 4), (15, 7), (16, 4)] { show(&format!("interest filter 2^{mb}, k={k}"), P { m_bits: mb, k, transitive: 0, ..base }, 0.0); }
        for s in [1800u64, 3600, 7200] { show(&format!("salt period {} min", s / 60), P { salt_s: s, transitive: 0, ..base }, 0.0); }
    } else if mode == "final" {
        let fin = P { epoch_s: 24 * 3600, listen: 4, bucket_s: 1800, window: 2, margin: 0, ms_bits: 14, ..base };
        for frac in [0.0, 0.1, 0.3] {
            show("snw L=8", P { proto: Proto::Snw, ideal_acks: true, ..base }, frac);
            show("epidemic", P { proto: Proto::Epidemic, ideal_acks: true, ..base }, frac);
            show("hush-ideal", P { proto: Proto::HushIdeal, ideal_acks: true, ..base }, frac);
            show("FINAL: 24h x4, 30min bkt x2, 2^14 sketch", fin, frac);
        }
        show("final, sketch 2^13", P { ms_bits: 13, ..fin }, 0.0);
        show("final, margin 1", P { margin: 1, ..fin }, 0.0);
        show("final, window 4 (2h)", P { window: 4, ..fin }, 0.0);
        show("final, L=12", P { l: 12, ..fin }, 0.0);
        show("final, L=16", P { l: 16, ..fin }, 0.0);
        let easy: Vec<_> = seeds.iter().map(|&s| trace(s + 100, 0.15)).collect();
        for (name, p) in [("EASY roam 15%: snw", P { proto: Proto::Snw, ideal_acks: true, ..base }), ("EASY roam 15%: epidemic", P { proto: Proto::Epidemic, ideal_acks: true, ..base }), ("EASY roam 15%: FINAL", fin)] {
            let rs: Vec<Stats> = easy.iter().zip(seeds).map(|(tr, s)| run(p, &tr.0, &tr.1, 0.0, s)).collect();
            let n = rs.len() as f64;
            println!("{:<44} {:>4.0}% {:>7.1}% {:>8.1} {:>7.1}", name, 0.0, rs.iter().map(|s| s.delivered).sum::<f64>() / n * 100.0, rs.iter().map(|s| s.median_min).sum::<f64>() / n, rs.iter().map(|s| s.tx).sum::<f64>() / n);
        }
    }
}
