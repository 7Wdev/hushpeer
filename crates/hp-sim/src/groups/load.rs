//! What relays carry when their clients are in groups (spec §3.2, G18): places, announces, bytes, and
//! how long a new tag takes until it can be found.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use hp_wire::consts::{ANCHORS_MAX, LISTEN_TAGS_MAX, RELAY_ANNOUNCE};

use super::dht::Timing;
use crate::model::Rng;

/// Tags of a device without groups (spec §3.2: 13 or 14), and those of them that change at midnight.
pub const OWN_TAGS: usize = 14;
pub const OWN_NEW: usize = 3;

#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub devices: usize,
    /// One in so many devices can be a relay.
    pub relay_of: usize,
    /// Groups with strangers of each device.
    pub groups: usize,
    /// An anchor keeps room for the two hours in which a group has two tags. *A proposal.*
    pub room: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Places {
    pub relays: usize,
    /// Devices with 0, 1, 2 and 3 anchors.
    pub anchors: [usize; 4],
    /// Clients and tags of a relay: mean and most.
    pub clients: (f64, usize),
    pub tags: (f64, usize),
    /// At midnight: the share of the new tags for which there's no place until the old ones go.
    pub no_place: f64,
    /// Devices that have no anchor for some new tag.
    pub unfound: usize,
}

/// Everybody looks for 3 anchors, one after another in random order. An anchor takes a client while all
/// of its tags fit; a client that is turned away asks the next one.
pub fn places(c: Config, seed: u64) -> Places {
    let mut g = Rng(seed.wrapping_mul(9_176) ^ 0x18);
    let relays = c.devices / c.relay_of;
    let max = LISTEN_TAGS_MAX as usize;
    let tags = OWN_TAGS + c.groups;
    let need = tags + if c.room { c.groups + OWN_NEW } else { 0 };
    let mut used = vec![OWN_TAGS + c.groups; relays];
    let mut of: Vec<Vec<usize>> = vec![vec![]; relays];
    let clients = c.devices - relays;
    let mut have: Vec<Vec<usize>> = vec![vec![]; clients];
    let mut p = Places { relays, ..Default::default() };
    // the first one for everybody, then the second, then the third
    for round in 0..usize::from(ANCHORS_MAX) {
        let mut order: Vec<usize> = (0..clients).collect();
        for i in (1..order.len()).rev() {
            order.swap(i, g.below(i + 1));
        }
        for d in order {
            let mut tried = 0;
            // it finds the relays in random order, and gives up after 60 that are full
            while tried < 60 && have[d].len() <= round {
                let r = g.below(relays);
                if have[d].contains(&r) {
                    tried += 1;
                    continue;
                }
                if used[r] + need <= max {
                    used[r] += need;
                    of[r].push(d);
                    have[d].push(r);
                } else {
                    tried += 1;
                }
            }
        }
    }
    for h in &have {
        p.anchors[h.len()] += 1;
    }
    p.clients = (of.iter().map(Vec::len).sum::<usize>() as f64 / relays as f64, of.iter().map(Vec::len).max().unwrap_or(0));
    let held: Vec<usize> = of.iter().map(|v| OWN_TAGS + c.groups + v.len() * tags).collect();
    p.tags = (held.iter().sum::<usize>() as f64 / relays as f64, held.iter().copied().max().unwrap_or(0));
    // midnight: each client brings its new tags, in random order, one after another
    let new = c.groups + OWN_NEW;
    let (mut asked, mut none) = (0usize, 0usize);
    let mut found: Vec<Vec<bool>> = vec![vec![false; new]; clients];
    for (r, v) in of.iter().enumerate() {
        let mut room = max.saturating_sub(held[r] + new);
        for &d in v {
            for f in found[d].iter_mut() {
                asked += 1;
                if room > 0 {
                    room -= 1;
                    *f = true;
                } else {
                    none += 1;
                }
            }
        }
    }
    p.no_place = none as f64 / asked.max(1) as f64;
    p.unfound = found.iter().zip(&have).filter(|(f, h)| !h.is_empty() && f.iter().any(|x| !x)).count();
    p
}

/// How a relay announces its tags.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Queue {
    /// `tick_tags` until train 5: one task announces the whole list, one after another. A new round
    /// starts beside one that is still running, and so does what a registration brings.
    OneByOne,
    /// Train 5 (issue #1, 8204710261): so many at once, new tags before repeats.
    AtOnce(usize),
}

/// Seconds until the last of `new` tags that come at once can be found, at a relay that has `tags`
/// already; and the most announces under way at one moment.
pub fn until_found(q: Queue, tags: usize, new: usize, spread_s: f64, dht: &Timing, seed: u64) -> (f64, usize) {
    let mut g = Rng(seed.wrapping_mul(31_337) ^ 0xA0);
    let round = RELAY_ANNOUNCE.as_secs_f64();
    match q {
        Queue::OneByOne => {
            // the new ones have a task of their own
            let mut last = 0f64;
            if spread_s > 0.0 {
                let mut t = 0f64;
                let mut at: Vec<f64> = (0..new).map(|_| g.f() * spread_s).collect();
                at.sort_by(f64::total_cmp);
                for a in at {
                    t = t.max(a) + dht.announce.draw(&mut g);
                    last = last.max(t - a);
                }
            } else {
                for _ in 0..new {
                    last += dht.announce.draw(&mut g);
                }
            }
            let one: f64 = (0..tags).map(|_| dht.announce.draw(&mut g)).sum();
            (last, (one / round).ceil() as usize + 1)
        }
        Queue::AtOnce(n) => {
            // the repeats of this round came at time 0 as well
            let mut at: Vec<f64> = (0..new).map(|_| g.f() * spread_s).collect();
            at.sort_by(f64::total_cmp);
            let mut free: BinaryHeap<Reverse<u64>> = (0..n).map(|_| Reverse(0)).collect();
            let (mut i, mut repeats, mut last) = (0, tags, 0f64);
            while i < new {
                let Some(Reverse(t)) = free.pop() else { break };
                let t = t as f64 / 1e6;
                let d = dht.announce.draw(&mut g);
                if at[i] <= t {
                    last = last.max(t + d - at[i]);
                    i += 1;
                    free.push(Reverse(((t + d) * 1e6) as u64));
                } else if repeats > 0 {
                    repeats -= 1;
                    free.push(Reverse(((t + d) * 1e6) as u64));
                } else {
                    free.push(Reverse((at[i] * 1e6) as u64 + 1));
                }
            }
            (last, n)
        }
    }
}

/// Announces of a relay in a day.
pub fn announces_a_day(tags: f64) -> f64 {
    tags * 86_400.0 / RELAY_ANNOUNCE.as_secs_f64()
}
