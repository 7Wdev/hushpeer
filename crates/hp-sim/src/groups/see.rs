//! What relays and nodes of the DHT learn of a group (spec §1.6, G2): by the tags, by the time, and by
//! the lookups.

use std::collections::{BTreeMap, BTreeSet};

use super::pass::{Config, Outcome, Seen, World};
use crate::model::Rng;

/// The hours of a day in which people write.
pub const DAY_S: f64 = 16.0 * 3600.0;

/// A day in one group: `n` messages at random times by random members who are on.
pub fn day(cfg: &Config, seed: u64, n: usize) -> (World, Vec<(f64, Outcome)>) {
    let mut w = World::new(cfg.clone(), seed);
    let mut g = Rng(seed ^ 0xDA1);
    let live: Vec<usize> = (0..w.on.len()).filter(|&i| w.on[i]).collect();
    let mut at: Vec<f64> = (0..n).map(|_| g.f() * DAY_S).collect();
    at.sort_by(f64::total_cmp);
    let out = at.into_iter().map(|t| (t, w.message_at(t, live[g.below(live.len())]))).collect();
    (w, out)
}

/// By the tags: what one relay sees of one message.
#[derive(Clone, Copy, Debug, Default)]
pub struct ByTag {
    /// The most devices of the group whose tags one relay was brought something for, as their relay.
    pub served: usize,
    /// The most tags that one client of a relay sent to (the relay is its own anchor for the group).
    pub sent: usize,
}

pub fn by_tag(o: &Outcome) -> ByTag {
    let mut served: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    let mut sent: BTreeMap<(usize, usize), BTreeSet<usize>> = BTreeMap::new();
    for (_, y, s) in &o.seen {
        match *s {
            Seen::In { tag } => {
                served.entry(*y).or_default().insert(tag);
            }
            Seen::Out { client, tag } => {
                sent.entry((*y, client)).or_default().insert(tag);
            }
            Seen::Lookup { .. } => {}
        }
    }
    ByTag { served: served.values().map(BTreeSet::len).max().unwrap_or(0), sent: sent.values().map(BTreeSet::len).max().unwrap_or(0) }
}

/// The share of the group's tags that the own anchor of an average device has been sent something for
/// after all these messages.
pub fn own_anchor_knows(w: &World, day: &[(f64, Outcome)]) -> f64 {
    let n = w.on.len();
    let mut sent: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); n];
    for (_, o) in day {
        for (_, _, s) in &o.seen {
            if let Seen::Out { client, tag } = *s {
                sent[client].insert(tag);
            }
        }
    }
    let live = w.on.iter().filter(|o| **o).count();
    sent.iter().map(BTreeSet::len).sum::<usize>() as f64 / live as f64 / (n - 1) as f64
}

/// The chance of `k` or more with `mean` expected (Poisson).
fn tail(k: usize, mean: f64) -> f64 {
    if k == 0 {
        return 1.0;
    }
    let mut p = (-mean).exp();
    for i in 1..=k {
        p *= mean / i as f64;
    }
    let (mut sum, mut i) = (p, k + 1);
    while i < k + 200 {
        p *= mean / i as f64;
        sum += p;
        i += 1;
    }
    sum
}

/// By the time: of the pairs of tags of one group at one relay, how many stand out from strangers after
/// that day, and how many pairs of strangers do. A pair stands out if so many of its bundles came within
/// 15 s of each other that chance does it at less than one relay in a hundred, among all pairs of 2 000
/// tags.
#[derive(Clone, Copy, Debug, Default)]
pub struct ByTime {
    pub pairs: usize,
    pub found: usize,
    pub strangers: usize,
    pub wrong: usize,
}

pub fn by_time(day: &[(f64, Outcome)], seed: u64) -> ByTime {
    const WITHIN: f64 = 15.0;
    const PAIRS: f64 = 2_000.0 * 2_000.0 / 2.0;
    let mut at: BTreeMap<usize, BTreeMap<usize, Vec<f64>>> = BTreeMap::new();
    for (t, o) in day {
        for (x, y, s) in &o.seen {
            if let Seen::In { tag } = *s {
                at.entry(*y).or_default().entry(tag).or_default().push(t + x);
            }
        }
    }
    let together = |a: &[f64], b: &[f64]| a.iter().filter(|x| b.iter().any(|y| (*x - y).abs() <= WITHIN)).count();
    let stands_out = |a: &[f64], b: &[f64]| {
        let k = together(a, b).min(together(b, a));
        tail(k, a.len() as f64 * b.len() as f64 * 2.0 * WITHIN / DAY_S) * PAIRS < 0.01
    };
    let mut r = ByTime::default();
    let mut g = Rng(seed ^ 0x71);
    for tags in at.values() {
        let v: Vec<&Vec<f64>> = tags.values().collect();
        for i in 0..v.len() {
            for j in 0..i {
                // two devices of one member are together anyway, and count the same here
                r.pairs += 1;
                r.found += usize::from(stands_out(v[i], v[j]));
            }
        }
        // the same relay's tag of another group, as lively
        let other: Vec<f64> = (0..day.len()).map(|_| g.f() * DAY_S).collect();
        for a in v {
            r.strangers += 1;
            r.wrong += usize::from(stands_out(a, &other));
        }
    }
    r
}

/// By the lookups: somebody who runs a share of the DHT's nodes sees each lookup that asks one of them,
/// with the address of the relay that asks. A relay that looks up many tags within seconds does it for
/// one message. The answer: the share of the group's tags that end up in one heap, if tags that were
/// asked for by the same relay within 5 s, twice, belong together.
pub fn by_lookup(w: &World, day: &[(f64, Outcome)], nodes: f64, questions: f64, others_per_s: f64, seed: u64) -> (f64, usize) {
    let sees = 1.0 - (1.0 - nodes).powf(questions);
    let mut g = Rng(seed ^ 0x100C);
    let n = w.on.len();
    // the relay's other clients: tags that nobody asks for twice, numbered from n on
    let mut next = n;
    let mut pairs: BTreeMap<(usize, usize), u32> = BTreeMap::new();
    for (_, o) in day {
        let mut by: BTreeMap<usize, Vec<(f64, usize)>> = BTreeMap::new();
        for (t, x, s) in &o.seen {
            if let Seen::Lookup { tag } = *s
                && g.f() < sees
            {
                by.entry(*x).or_default().push((*t, tag));
            }
        }
        for v in by.values_mut() {
            let span = v.last().map_or(0.0, |l| l.0) - v[0].0 + 5.0;
            for _ in 0..(span * others_per_s * sees + g.f()) as usize {
                v.push((v[0].0 + g.f() * span, next));
                next += 1;
            }
            for i in 0..v.len() {
                for j in 0..i {
                    if (v[i].0 - v[j].0).abs() <= 5.0 && v[i].1 != v[j].1 {
                        *pairs.entry((v[i].1.min(v[j].1), v[i].1.max(v[j].1))).or_default() += 1;
                    }
                }
            }
        }
    }
    let mut heap: Vec<usize> = (0..next).collect();
    fn top(h: &mut [usize], mut i: usize) -> usize {
        while h[i] != i {
            h[i] = h[h[i]];
            i = h[i];
        }
        i
    }
    for (&(a, b), &k) in &pairs {
        if k >= 2 {
            let (a, b) = (top(&mut heap, a), top(&mut heap, b));
            heap[a] = b;
        }
    }
    let mut size: BTreeMap<usize, (usize, usize)> = BTreeMap::new();
    for i in 0..next {
        let t = top(&mut heap, i);
        let e = size.entry(t).or_default();
        if i < n { e.0 += 1 } else { e.1 += 1 }
    }
    let best = size.values().max_by_key(|x| x.0).copied().unwrap_or_default();
    (best.0 as f64 / n as f64, best.1)
}
