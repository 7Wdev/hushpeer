//! What being found costs: lookups and announces in a Kademlia network, by the rules of the library
//! that `hp-net` uses (`n0-mainline` 0.8.0, `core/iterative_query.rs`): ask the 20 nearest nodes that
//! haven't been asked, all at once, and again whenever an answer names nearer ones, until the 20
//! nearest that answer have been asked. An announce is a lookup and one `announce_peer` to each of
//! these 20.
//!
//! [`Net`] counts questions and bytes. `spikes/dht-cost` counts the same with the real library, on
//! networks of 200 to 2 000 nodes on one machine; `tests/groups.rs` holds the two together. There the
//! model lies between answers that come at once and answers that come late, so for the real DHT it's
//! rather too low. How long an operation takes isn't worked out here: [`Timing`] draws from what was
//! measured on the real DHT.

use crate::model::Rng;

/// IP and UDP headers included. From the spike: a question and its answer (with 20 nodes) are 790 B,
/// an announce and its answer 326 B; the split and the size with fewer nodes follow from the format.
pub const QUESTION_B: u64 = 134;
/// An answer without its nodes, 26 B each.
pub const ANSWER_B: u64 = 136;
pub const NODE_B: u64 = 26;
pub const ANNOUNCE_B: u64 = 200;
pub const ANNOUNCED_B: u64 = 126;
/// `MAX_BUCKET_SIZE_K` of the library.
const ASK: usize = 20;

/// What one operation sent and got.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cost {
    pub questions: u64,
    pub answers: u64,
    /// `announce_peer`s, and those answered.
    pub announces: u64,
    pub announced: u64,
    /// Bytes, both ways, with headers.
    pub bytes: u64,
    /// The most questions that were open at one moment.
    pub open: u64,
    /// Until the last answer, in ms. The round trips are chosen so that it comes out near the
    /// 2.5 s that lookups take on the real DHT, with a fifth of the nodes silent.
    pub took_ms: u64,
}

impl Cost {
    pub fn datagrams(&self) -> u64 {
        self.questions + self.answers + self.announces + self.announced
    }
}

/// A network of nodes with ids drawn from a seed. Each knows, of every half of the ids that lies
/// further away than its own, `bucket` nodes, as Kademlia's tables do; they are drawn from the node's
/// id, so a node says the same each time.
pub struct Net {
    ids: Vec<u64>,
    /// Nodes in a bucket of everybody's table, and in an answer: 8 by BEP-5, 20 between nodes of the
    /// library.
    bucket: usize,
    answer: usize,
    /// The share of nodes that don't answer (gone, or behind a NAT).
    dead: f64,
    /// The shortest round trip and what comes on top at most, ms; and when a silent node is given up.
    rtt: (u64, f64, u64),
    seed: u64,
}

fn mix(a: u64, b: u64) -> Rng {
    let mut r = Rng(a ^ b.rotate_left(32).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    r.next_u64();
    r
}

impl Net {
    pub fn new(seed: u64, nodes: usize, bucket: usize, answer: usize, dead: f64) -> Self {
        let mut r = Rng(seed ^ 0xD417);
        let mut ids: Vec<u64> = (0..nodes).map(|_| r.next_u64()).collect();
        ids.sort_unstable();
        ids.dedup();
        Self { ids, bucket, answer, dead, rtt: (50, 1_200.0, 1_500), seed }
    }

    /// Nodes of the library, as in the spike: 20 in a bucket and an answer, and all of them answer.
    pub fn library(seed: u64, nodes: usize) -> Self {
        Self::new(seed, nodes, 20, 20, 0.0)
    }

    /// The public DHT: BEP-5's 8 nodes in a bucket and an answer. 3.7 million nodes by the estimate of
    /// spike S1; how many don't answer nobody has measured.
    pub fn public(seed: u64, dead: f64) -> Self {
        Self::new(seed, 3_700_000, 8, 8, dead)
    }

    fn is_dead(&self, id: u64) -> bool {
        mix(self.seed ^ 0xDEAD, id).f() < self.dead
    }

    /// The nodes whose first `len` bits are those of `x`, as a range of `ids`.
    fn half(&self, x: u64, len: u32) -> std::ops::Range<usize> {
        if len == 0 {
            return 0..self.ids.len();
        }
        let lo = x & (u64::MAX << (64 - len));
        let hi = lo | (u64::MAX.checked_shr(len).unwrap_or(0));
        self.ids.partition_point(|&i| i < lo)..self.ids.partition_point(|&i| i <= hi)
    }

    /// Bucket `b` of node `x`: nodes that share its first `b` bits and not the next one.
    fn bucket(&self, x: u64, b: u32, out: &mut Vec<u64>) {
        let r = self.half(x ^ (1 << (63 - b)), b + 1);
        let n = r.len();
        if n <= self.bucket {
            out.extend(self.ids[r].iter().filter(|&&i| i != x));
            return;
        }
        let mut g = mix(x ^ self.seed, u64::from(b) + 1);
        let mut taken: Vec<usize> = Vec::with_capacity(self.bucket);
        while taken.len() < self.bucket {
            let i = g.below(n);
            if !taken.contains(&i) {
                taken.push(i);
                out.push(self.ids[r.start + i]);
            }
        }
    }

    /// The `k` nodes nearest to `t` in the table of node `x`.
    fn nearest(&self, x: u64, t: u64, k: usize) -> Vec<u64> {
        let mut out = Vec::new();
        let same = (x ^ t).leading_zeros().min(63);
        // the bucket on the target's side first, then those nearer to x itself, then the wider ones
        self.bucket(x, same, &mut out);
        if out.len() < k {
            for b in same + 1..64 {
                self.bucket(x, b, &mut out);
                if self.half(x, b + 1).len() <= 1 {
                    break;
                }
            }
        }
        for b in (0..same).rev() {
            if out.len() >= k {
                break;
            }
            self.bucket(x, b, &mut out);
        }
        out.sort_unstable_by_key(|i| i ^ t);
        out.dedup();
        out.truncate(k);
        out
    }

    /// One lookup of `target` from a client whose own id is `me` (its table: 20 in a bucket), and an
    /// announce after it if `announce`. Answers come in the order of drawn round trips.
    pub fn lookup(&self, me: u64, target: u64, announce: bool, g: &mut Rng) -> Cost {
        self.run(me, target, announce, false, g)
    }

    /// The nodes nearest to `t` that answer.
    fn closest(&self, t: u64, k: usize) -> Vec<u64> {
        // more than enough on both sides: the nearest by XOR lie in the smallest halves around it
        let mut len = 0;
        while len < 63 && self.half(t, len + 1).len() >= 4 * k {
            len += 1;
        }
        let r = self.half(t, len);
        let mut v: Vec<u64> = self.ids[r].iter().copied().filter(|&i| !self.is_dead(i)).collect();
        v.sort_unstable_by_key(|i| i ^ t);
        v.truncate(k);
        v
    }

    /// `again`: the lookup starts with the 20 nodes that took the last announce. *The library doesn't do
    /// it once their tokens are old (`get_cached_closest_nodes`); a proposal.*
    pub fn run(&self, me: u64, target: u64, announce: bool, again: bool, g: &mut Rng) -> Cost {
        #[derive(Clone, Copy, PartialEq)]
        enum S {
            Known,
            Asked,
            Answered,
            Silent,
        }
        let own = Net { ids: vec![], bucket: ASK, answer: ASK, dead: 0.0, rtt: self.rtt, seed: self.seed };
        // the client's table has 20 in a bucket: its nearest to the target, from the network's ids
        let mut start = Vec::new();
        if again {
            start = self.closest(target, ASK);
        }
        let same = (me ^ target).leading_zeros().min(63);
        for b in (0..=same).rev().chain(same + 1..64) {
            if start.len() >= ASK {
                break;
            }
            let r = self.half(me ^ (1 << (63 - b)), b + 1);
            let mut h = mix(me ^ own.seed, u64::from(b) + 77);
            for _ in 0..own.bucket.min(r.len()) {
                start.push(self.ids[r.start + h.below(r.len())]);
            }
        }
        start.sort_unstable_by_key(|i| i ^ target);
        start.dedup();
        start.truncate(ASK);
        let mut near: Vec<(u64, u64, S)> = start.into_iter().map(|i| (i ^ target, i, S::Known)).collect();
        let mut flight: std::collections::BinaryHeap<std::cmp::Reverse<(u64, u64, bool)>> = Default::default();
        let (mut now, mut c) = (0u64, Cost::default());
        loop {
            let ask: Vec<usize> = near.iter().enumerate().filter(|(_, n)| n.2 != S::Silent).take(ASK).filter(|(_, n)| n.2 == S::Known).map(|(i, _)| i).collect();
            // like the library, all answers that are there are read before it asks on
            let ask = if flight.peek().is_some_and(|f| f.0.0 == now) { vec![] } else { ask };
            for i in ask {
                near[i].2 = S::Asked;
                c.questions += 1;
                c.bytes += QUESTION_B;
                let dead = self.is_dead(near[i].1);
                // round trips with which a lookup takes the 2.5 s that were measured; what a lookup costs
                // hardly depends on them (3 % less than with a quarter of them)
                let t = if dead { self.rtt.2 } else { self.rtt.0 + (self.rtt.1 * g.f() * g.f()) as u64 };
                flight.push(std::cmp::Reverse((now + t, near[i].1, dead)));
            }
            c.open = c.open.max(flight.len() as u64);
            let Some(std::cmp::Reverse((t, id, dead))) = flight.pop() else { break };
            now = t;
            c.took_ms = now;
            if let Some(n) = near.iter_mut().find(|n| n.1 == id) {
                n.2 = if dead { S::Silent } else { S::Answered };
            }
            if dead {
                continue;
            }
            let nodes = self.nearest(id, target, self.answer);
            c.answers += 1;
            c.bytes += ANSWER_B + NODE_B * nodes.len() as u64;
            for i in nodes {
                let d = i ^ target;
                if let Err(at) = near.binary_search_by_key(&d, |n| n.0) {
                    near.insert(at, (d, i, S::Known));
                }
            }
        }
        if announce {
            let k = near.iter().filter(|n| n.2 == S::Answered).take(ASK).count() as u64;
            c.announces = k;
            c.announced = k;
            c.bytes += k * (ANNOUNCE_B + ANNOUNCED_B);
        }
        c
    }

    /// The mean of `runs` operations: datagrams, bytes, questions, the most open at one moment, ms.
    pub fn mean(&self, announce: bool, again: bool, runs: usize, seed: u64) -> [f64; 5] {
        let mut g = Rng(seed);
        let me = g.next_u64();
        let mut s = [0u64; 5];
        for _ in 0..runs {
            let c = self.run(me, g.next_u64(), announce, again, &mut g);
            for (s, x) in s.iter_mut().zip([c.datagrams(), c.bytes, c.questions, c.open, c.took_ms]) {
                *s += x;
            }
        }
        s.map(|x| x as f64 / runs as f64)
    }
}

/// A duration: a lognormal through a median and a 95th percentile, and now and then one that is far
/// longer. In seconds.
#[derive(Clone, Copy, Debug)]
pub struct Op {
    pub p50: f64,
    pub p95: f64,
    pub tail: f64,
    pub tail_s: f64,
}

impl Op {
    pub fn draw(&self, g: &mut Rng) -> f64 {
        if self.tail > 0.0 && g.f() < self.tail {
            return self.tail_s;
        }
        self.p50 * ((self.p95 / self.p50).ln() / 1.645 * g.normal()).exp()
    }
}

/// How long the real DHT takes: `DhtTiming::REAL` of `hp-netsim` (`docs/spikes/dht-punch.md`, both
/// PCs), in seconds. `hp-sim` doesn't depend on `hp-netsim`, so the numbers stand here again.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    pub announce: Op,
    pub first: Op,
    pub end_empty: Op,
    /// The share of lookups that find nothing although it's there: 3 of 40 (issue #1, 8204928714).
    pub miss: f64,
}

impl Timing {
    pub const REAL: Self = Self {
        announce: Op { p50: 3.3, p95: 6.0, tail: 0.025, tail_s: 15.7 },
        first: Op { p50: 0.235, p95: 0.4, tail: 0.0, tail_s: 0.0 },
        end_empty: Op { p50: 3.0, p95: 10.0, tail: 0.0, tail_s: 0.0 },
        miss: 0.075,
    };
}
