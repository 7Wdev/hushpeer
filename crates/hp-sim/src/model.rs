//! The mobility and contact model of `spikes/route-sim` (A1), ported exactly (M2 brief,
//! decision 2). Every random draw, every floating-point operation and their order are the spike's;
//! [`trace_hash`] proves it against the spike's `trace-hash` mode.
//!
//! The only change is the container used to find nearby pairs (an ordered map instead of the
//! spike's `HashMap`): the pairs are sorted afterwards in both, so the result does not depend on it.

use std::collections::BTreeMap;

/// Devices.
pub const N: usize = 200;
/// Communities.
pub const K: usize = 8;
/// Side of the square area, metres.
pub const AREA: f64 = 2000.0;
/// Contact range, metres.
pub const RANGE: f64 = 30.0;
/// Simulation step, seconds.
pub const STEP_S: u64 = 10;
/// Steps (12 h).
pub const STEPS: usize = 4320;

/// The spike's generator: SplitMix64.
#[derive(Clone, Debug)]
pub struct Rng(pub u64);

impl Rng {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in `[0, 1)` with 53 bits.
    pub fn f(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
    /// Uniform in `0..n` (modulo, as the spike).
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }
    /// Standard normal (Box-Muller, one value per two draws).
    pub fn normal(&mut self) -> f64 {
        let u = self.f().max(1e-12);
        (-2.0 * u.ln()).sqrt() * (2.0 * std::f64::consts::PI * self.f()).cos()
    }
    /// Exponential with the given mean.
    pub fn exp(&mut self, mean: f64) -> f64 {
        -self.f().max(1e-12).ln() * mean
    }
}

/// A contact trace: for every step the sorted pairs `(a, b)`, `a < b`, within range; and each
/// device's home community.
pub struct Trace {
    pub steps: Vec<Vec<(u16, u16)>>,
    pub home: Vec<usize>,
}

/// The spike's `trace(seed, roam)`, with `n` devices in an area of side `area` (the spike: 200,
/// 2000 m). `roam` is the probability that a new destination lies anywhere in the area instead of
/// around the home community.
pub fn trace_sized(seed: u64, roam: f64, n: usize, area: f64, steps: usize) -> Trace {
    let mut r = Rng(seed.wrapping_mul(7919));
    let centers: Vec<[f64; 2]> = (0..K).map(|_| [300.0 + r.f() * (area - 600.0), 300.0 + r.f() * (area - 600.0)]).collect();
    let home: Vec<usize> = (0..n).map(|_| r.below(K)).collect();
    let mut pos: Vec<[f64; 2]> = home.iter().map(|&h| [centers[h][0] + r.normal() * 120.0, centers[h][1] + r.normal() * 120.0]).collect();
    let mut dest = pos.clone();
    let speed: Vec<f64> = (0..n).map(|_| 0.5 + r.f()).collect();
    let mut pause = vec![0.0f64; n];
    let mut out = Vec::with_capacity(steps);
    let step = STEP_S as f64;
    for _ in 0..steps {
        for i in 0..n {
            let d = [dest[i][0] - pos[i][0], dest[i][1] - pos[i][1]];
            let dist = (d[0] * d[0] + d[1] * d[1]).sqrt();
            let arrived = dist < speed[i] * step;
            if !arrived && pause[i] <= 0.0 {
                pos[i][0] += d[0] / dist * speed[i] * step;
                pos[i][1] += d[1] / dist * speed[i] * step;
            }
            pause[i] -= step;
            if arrived && pause[i] <= 0.0 {
                pos[i] = dest[i];
                pause[i] = r.exp(600.0);
                dest[i] = if r.f() < 1.0 - roam {
                    [centers[home[i]][0] + r.normal() * 120.0, centers[home[i]][1] + r.normal() * 120.0]
                } else {
                    [r.f() * area, r.f() * area]
                };
            }
        }
        let mut buckets: BTreeMap<(i32, i32), Vec<usize>> = BTreeMap::new();
        for (i, p) in pos.iter().enumerate() {
            buckets.entry(((p[0] / RANGE).floor() as i32, (p[1] / RANGE).floor() as i32)).or_default().push(i);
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
                                    if ex * ex + ey * ey <= RANGE * RANGE {
                                        pairs.push((a as u16, b as u16));
                                    }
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
    Trace { steps: out, home }
}

/// The spike's trace: 200 devices, 2000 m, 12 h.
pub fn trace(seed: u64, roam: f64) -> Trace {
    trace_sized(seed, roam, N, AREA, STEPS)
}

/// BLAKE3 of a trace, encoded as the spike's `trace-hash` mode does: for each step
/// `u32_be(pair count)` then `u16_be(a) ‖ u16_be(b)` per pair; then `u8(home)` per device.
pub fn trace_hash(t: &Trace) -> [u8; 32] {
    let mut v = Vec::with_capacity(t.steps.iter().map(|s| 4 + 4 * s.len()).sum::<usize>() + t.home.len());
    for s in &t.steps {
        v.extend_from_slice(&(s.len() as u32).to_be_bytes());
        for &(a, b) in s {
            v.extend_from_slice(&a.to_be_bytes());
            v.extend_from_slice(&b.to_be_bytes());
        }
    }
    for &h in &t.home {
        v.push(h as u8);
    }
    hp_crypto::hash(&v)
}
