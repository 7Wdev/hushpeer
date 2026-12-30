//! How long somebody lacks a message in a group where nobody writes any more (spec §5.5): each device
//! sends its heads to 2 random members when it comes on, and every 6 h.

use crate::model::Rng;

/// When devices are on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pattern {
    /// The same third all day.
    Always,
    /// On for so many hours, off for twice as many, on average.
    Hours(f64),
}

#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub devices: usize,
    pub pattern: Pattern,
    /// The share of those who are on at the start that lack the message.
    pub lack: f64,
    /// Changed apps that name nothing they know.
    pub bad: f64,
    /// Whoever gets heads that lack something says so, and not only whoever lacks something named in
    /// them. The spec leaves it open.
    pub both: bool,
    pub every_h: f64,
    /// The share of heads that go to a device that is on, by choice and not by chance: to somebody of
    /// whom the sender had a sign lately. The spec says "2 random members" (0). *A proposal.*
    pub aim: f64,
}

/// For each device that lacked it: the hours that it was on without it. Runs for 48 h.
pub fn run(c: Config, seed: u64) -> Vec<f64> {
    const END: f64 = 48.0;
    let mut g = Rng(seed.wrapping_mul(77_377) ^ 0x51);
    let n = c.devices;
    // times on, for each device
    let on: Vec<Vec<(f64, f64)>> = (0..n)
        .map(|_| {
            let mut now_on = g.f() < 1.0 / 3.0;
            match c.pattern {
                Pattern::Always => if now_on { vec![(0.0, END)] } else { vec![] },
                Pattern::Hours(h) => {
                    let (mut t, mut v) = (0.0, vec![]);
                    while t < END {
                        let d = g.exp(if now_on { h } else { 2.0 * h });
                        if now_on {
                            v.push((t, (t + d).min(END)));
                        }
                        t += d;
                        now_on = !now_on;
                    }
                    v
                }
            }
        })
        .collect();
    let is_on = |d: usize, t: f64| on[d].iter().any(|&(a, b)| a <= t && t < b);
    // the hours that a device has been on, up to t
    let up = |d: usize, t: f64| on[d].iter().map(|&(a, b)| (b.min(t) - a).max(0.0)).sum::<f64>();
    let bad: Vec<bool> = (0..n).map(|_| g.f() < c.bad).collect();
    // those who are off get it from their anchors when they come on
    let mut has: Vec<bool> = (0..n).map(|d| !is_on(d, 0.0) || g.f() >= c.lack).collect();
    let lacked: Vec<usize> = (0..n).filter(|&d| !has[d]).collect();
    // the heads: when they're sent, and when the receiver has them
    let mut ev: Vec<(f64, usize, usize)> = vec![];
    for d in 0..n {
        for &(a, b) in &on[d] {
            let mut t = if a == 0.0 { g.f() * c.every_h } else { a };
            while t < b {
                for _ in 0..2 {
                    let mut to = (d + 1 + g.below(n - 1)) % n;
                    if g.f() < c.aim {
                        for _ in 0..50 {
                            if is_on(to, t) {
                                break;
                            }
                            to = (d + 1 + g.below(n - 1)) % n;
                        }
                    }
                    // held for it until it's on
                    if let Some(&(x, _)) = on[to].iter().find(|&&(_, y)| y > t) {
                        ev.push((t.max(x), d, to));
                    }
                }
                t += c.every_h;
            }
        }
    }
    ev.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: std::collections::BTreeMap<usize, f64> = lacked.iter().map(|&d| (d, up(d, END))).collect();
    for (t, from, to) in ev {
        let (gives, lacks) = if has[from] && !has[to] { (from, to) } else if c.both && has[to] && !has[from] { (to, from) } else { continue };
        if !bad[gives] && is_on(gives, t) && is_on(lacks, t) {
            has[lacks] = true;
            out.insert(lacks, up(lacks, t));
        }
    }
    out.into_values().collect()
}
