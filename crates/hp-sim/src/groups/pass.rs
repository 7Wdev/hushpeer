//! One message on its way through a group (spec §1.5), event by event: stamps, the user's own anchor,
//! the DHT, the receiver's relays, their holds, acks, arcs, and direct links between contacts.
//!
//! *Taken from the product:* the holds (`MIX_DELAY_*`), the bundle bucket of a link (`TOKEN_*`), a
//! device's place on the ring (layouts §2.2). *Measured before:* the DHT's times and misses, stamps.
//! *Drawn:* paths and access links as `hp-netsim`'s `internet`, `wifi` and `lte`. *Not here:* the router
//! and the engine themselves. "Take it there" doesn't exist yet, so an anchor does here what §1.5 says.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, VecDeque};

use hp_wire::consts::{ANCHORS_MAX, ANCHORS_MIN, LINK_IDLE_TIMEOUT, MIX_DELAY_MAX, MIX_DELAY_MIN, QUIC_DATAGRAM_LEN, TOKEN_BURST, TOKEN_RATE_M};

use super::dht::Timing;
use crate::model::Rng;

/// `GROUP_HAND_WAIT`, `GROUP_SHARE_WAIT`, `GROUP_SERVED_WAIT`, the 60 s of an arc, and the time from
/// which on an arc is shared (§1.5), in seconds. No constants of the product yet.
pub const HAND_WAIT: f64 = 4.5;
pub const SHARE_WAIT: f64 = 1.0;
pub const SERVED_WAIT: f64 = 15.0;
pub const ARC_LIFE: f64 = 60.0;
pub const SHARE_FROM: f64 = 0.3;
/// `GROUP_PAIRWISE_MAX`: up to so many devices the writer serves everybody (way f).
pub const PAIRWISE_MAX: usize = 24;
/// A datagram with its IP and UDP headers.
pub const DATAGRAM_B: u64 = QUIC_DATAGRAM_LEN as u64 + 28;
/// Datagrams for a new link between two relays, both ways, counted with `hp-link` on one machine: 10
/// for the handshake with its post-quantum part, 2 for the close. The hellos and what two routers tell
/// each other first come on top and aren't counted.
pub const DIAL_DATAGRAMS: u64 = 12;

/// Seconds for a stamp, on average (spec, "What the numbers are").
pub const S24: f64 = 0.07;
pub const SLOW_2018: f64 = 0.385;

/// Whom a device believes to be on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Belief {
    /// It's right but for this share, and each device is wrong about others.
    Wrong(f64),
    /// By the rule (§1.5, "acknowledged something in the last hour"): so many messages came in the
    /// group's last hour, and a device believes those on of whom it had a sign itself in it. That is
    /// an ack, a copy, a message or a link.
    Signs(usize),
}

/// What the own anchor does when a lookup finds nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Again {
    /// It gives up.
    Never,
    /// It asks again when the lookup has ended, twice at most.
    AtEnd,
    /// It asks again after so many seconds without an answer, twice at most. The spec's
    /// `GROUP_LOOK_AGAIN` is 5 s (§1.5, rule 7).
    After(f64),
}

#[derive(Clone, Debug)]
pub struct Config {
    pub members: usize,
    pub per_member: usize,
    pub relays: usize,
    /// The share of devices that are on. The writer is.
    pub on: f64,
    pub belief: Belief,
    /// Contacts that a member has in the group on average: 0, or from 2 on (whoever joined was the
    /// contact of somebody who was in).
    pub contacts: f64,
    /// Pairs of contacts who are both on and have a direct link.
    pub linked: f64,
    /// Seconds for a stamp, on average; one is drawn as mining is, exponentially.
    pub stamp: f64,
    pub dht: Timing,
    pub again: Again,
    /// The share of receivers whose anchors the sender knows from the group's messages: its own anchor
    /// goes there without a lookup. *A proposal (spec §3.2, "for later").*
    pub known: f64,
    /// The receiver's relay says at once that its client is away. *A proposal, not in the spec.*
    pub away: bool,
    /// With fewer believed on than there are parts: cut by devices and not by those believed on, and
    /// hand an arc with nobody believed on to a device drawn from it, not serve it whole. *A proposal;
    /// the spec doesn't say what happens then.* Without it the arc is cut into as many parts as there
    /// are devices believed on, and served whole if there are none.
    pub guess: bool,
    /// `guess` asks how many a device believes on in the whole group, not in the arc that it cuts.
    pub guess_in_group: bool,
    /// "Served" is said once those believed to be on are through, and not after the second round.
    /// *A proposal; the spec says "when it's through".*
    pub served_early: bool,
    /// Devices that take an arc and serve nobody: they don't say that they took it (`lazy`); they say
    /// it, over links too (`idle`); they say "served" as well (`liar`).
    pub lazy: f64,
    pub idle: f64,
    pub liar: bool,
    /// How long an arc is good for (rule 5), in seconds.
    pub arc_life: f64,
    /// A device sends the same message to nobody twice, nor to whom it has it from (as `hp-group` does).
    pub once: bool,
    /// Who shares an arc over links keeps `GROUP_PARTS` devices of it at most for itself, and gives all
    /// the rest away: each of those has a stamp of its own and needs no helper. *A proposal.*
    pub own_little: bool,
    /// "Served" is said for each part of an arc as it is done, those of others too, and only the rest
    /// is shared out again.
    pub by_part: bool,
    /// Stamps that a device makes for one message that isn't its own. Then it stops, and says nothing.
    pub cap_message: u32,
    /// Stamps in a minute for all messages of others in this group. What is above waits as long as the
    /// arc is good.
    pub cap_minute: usize,
    /// So many stamps in a minute more for each message of the group that came in it.
    pub cap_minute_more: usize,
    /// One member sends each message on to every device that is on, each time with nearly the whole ring.
    pub cheat: bool,
    /// `World::measure`: anybody who is on writes, drawn. Else it's device 0, the first member. With few
    /// contacts that one has more of them than others: whoever joined was brought in by somebody.
    pub any_writer: bool,
    /// An anchor remembers where a tag led. Tags change daily, so that's for a day at most.
    pub remember: bool,
    /// Hours until one of a device's anchors is another one, on average.
    pub anchor_life_h: f64,
    /// One device that is linked to the writer is idle and is given every arc that the writer shares.
    pub bad_contact: bool,
}

impl Config {
    pub fn new(members: usize, contacts: f64, stamp: f64) -> Self {
        Self { members, per_member: 2, relays: 2_000, on: 1.0 / 3.0, belief: Belief::Wrong(0.1), contacts, linked: 0.7, stamp, dht: Timing::REAL, again: Again::Never, known: 0.0, away: false, guess: false, guess_in_group: false, served_early: false, lazy: 0.0, idle: 0.0, liar: false, bad_contact: false, arc_life: ARC_LIFE, once: false, own_little: false, by_part: false, cap_message: u32::MAX, cap_minute: usize::MAX, cap_minute_more: 0, cheat: false, any_writer: true, remember: false, anchor_life_h: f64::INFINITY }
    }
    /// The rules as orch decided them on 2026-12-30 (issue #1, 8217466793), without the caps.
    pub fn decided(members: usize, contacts: f64, stamp: f64) -> Self {
        Self { again: Again::After(5.0), served_early: true, guess: true, guess_in_group: true, by_part: true, once: true, arc_life: 300.0, ..Self::new(members, contacts, stamp) }
    }
    fn parts(&self) -> usize {
        if self.stamp < 0.1 { 24 } else { 8 }
    }
}

/// An arc of the ring, `from` up to but without `to`; `from == to` is the empty one (layouts §2.2).
pub type Arc = (u16, u16);

pub fn in_arc(a: Arc, p: u16) -> bool {
    p.wrapping_sub(a.0) < a.1.wrapping_sub(a.0)
}

/// Cuts `arc` (`None`: the whole ring) into at most `n` arcs that hold the same number of `marks`,
/// places in the order of the arc. Together they are the arc again. The whole ring is cut in any case,
/// in two halves if there is one place only: as one arc it would be `from == to`, the empty one, and
/// nobody would serve anybody.
pub fn cut(arc: Option<Arc>, marks: &[u16], n: usize) -> Vec<Arc> {
    let n = n.min(marks.len()).max(1);
    let (start, end) = arc.unwrap_or_else(|| (marks.first().copied().unwrap_or(0), marks.first().copied().unwrap_or(0)));
    let mut at: Vec<u16> = vec![start];
    for i in 1..n {
        let p = marks[i * marks.len() / n];
        if at.last() != Some(&p) && p != end {
            at.push(p);
        }
    }
    if arc.is_none() && at.len() == 1 {
        at.push(start.wrapping_add(1 << 15));
    }
    at.push(end);
    at.windows(2).map(|w| (w[0], w[1])).collect()
}

/// What is left of an arc without these parts of it.
pub fn without(arc: Arc, parts: &[Arc]) -> Vec<Arc> {
    let mut left = vec![arc];
    for p in parts.iter().filter(|p| p.0 != p.1) {
        left = left
            .into_iter()
            .flat_map(|a| {
                // as places from the start of `a`
                let (len, from) = (u32::from(a.1.wrapping_sub(a.0)), u32::from(p.0.wrapping_sub(a.0)));
                let to = from + u32::from(p.1.wrapping_sub(p.0));
                let mut v = vec![];
                // `p` may begin before `a` does and end in it
                let back = to.saturating_sub(1 << 16);
                if from > back && back < len {
                    v.push((back, from.min(len)));
                }
                if to < len {
                    v.push((to, len));
                }
                v.into_iter().filter(|(x, y)| x < y).map(move |(x, y)| (a.0.wrapping_add(x as u16), a.0.wrapping_add(y as u16)))
            })
            .collect();
    }
    left
}

/// One thing that a relay saw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seen {
    /// A client's bundle for a tag, to be taken there.
    Out { client: usize, tag: usize },
    /// A bundle for a tag that it serves.
    In { tag: usize },
    /// It looked a tag up in the DHT.
    Lookup { tag: usize },
}

/// What came of one message.
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    /// Seconds until each device had it; `None`: never by this way. The writer has 0.
    pub got: Vec<Option<f64>>,
    pub on: Vec<bool>,
    pub writer: usize,
    pub stamps: Vec<u32>,
    /// When a device made a stamp for a message that isn't its own.
    pub made: Vec<(usize, f64)>,
    /// Bytes on each device's line for this message, up.
    pub up: Vec<u64>,
    /// Bytes at each relay, in and out, without the DHT's; and the lookups that it made.
    pub relay_bytes: BTreeMap<usize, u64>,
    pub lookups: BTreeMap<usize, u32>,
    pub seen: Vec<(f64, usize, Seen)>,
    /// How many devices the writer believed to be on.
    pub believed: usize,
}

impl Outcome {
    /// Seconds until the share `q` of those who are on (without the writer) have it; infinite if fewer
    /// ever get it this way.
    pub fn until(&self, q: f64) -> f64 {
        let live = self.on.iter().enumerate().filter(|(i, o)| **o && *i != self.writer).count();
        let mut t: Vec<f64> = self.got.iter().enumerate().filter(|(i, _)| *i != self.writer && self.on[*i]).filter_map(|(_, t)| *t).collect();
        t.sort_by(f64::total_cmp);
        let k = (q * live as f64 - 1e-9).ceil().max(1.0) as usize;
        if live == 0 { 0.0 } else { t.get(k - 1).copied().unwrap_or(f64::INFINITY) }
    }
    /// Devices that are on and don't have it.
    pub fn missed(&self) -> usize {
        self.got.iter().zip(&self.on).filter(|(g, o)| **o && g.is_none()).count()
    }
    pub fn live(&self) -> usize {
        self.on.iter().filter(|o| **o).count().saturating_sub(1)
    }
}

#[derive(Clone, Copy)]
struct Access {
    delay: f64,
    jitter: f64,
    loss: f64,
    up: f64,
}

/// A group and the relays that its devices use.
pub struct World {
    cfg: Config,
    g: Rng,
    seed: u64,
    pub on: Vec<bool>,
    /// Each device's anchors; the first one is its anchor for this group (rule 7).
    pub anchors: Vec<Vec<usize>>,
    pub links: Vec<Vec<usize>>,
    ids: Vec<[u8; 16]>,
    access: Vec<Access>,
    lazy: Vec<bool>,
    idle: Vec<bool>,
    /// `Belief::Signs`: when a device last had a sign of another one, in seconds.
    sign: Vec<Vec<f64>>,
    clock: f64,
    messages: u64,
    cheat: Option<usize>,
    /// When a device made stamps for messages of others, in seconds of `clock`.
    spent: Vec<VecDeque<f64>>,
    /// When all messages come, in seconds of `clock`: for `Config::cap_minute_more`.
    pub plan: Vec<f64>,
    /// `Config::remember`: the relays that an anchor has found for a device's tag.
    led: BTreeMap<(usize, usize), Vec<usize>>,
}

enum Ev {
    /// The device's stamp is done.
    Stamped(usize),
    /// A copy at its receiver, by relays: from `who`, with an arc, and the copy's number.
    Copy { who: usize, to: usize, arc: Option<Arc>, n: usize },
    /// The message over a direct link.
    Link { from: usize, to: usize },
    /// An arc over a direct link, with the giver's share.
    Share { from: usize, to: usize, arc: Arc, share: usize },
    Took { share: usize },
    Served { share: usize },
    /// `Config::by_part`: this much of the arc is served.
    Part { share: usize, arc: Arc },
    ShareLate { share: usize },
    ServedLate { share: usize },
    Ack { n: usize },
    /// The own anchor says that the receiver is away, or that it found nobody.
    Not { n: usize },
    Late { n: usize },
    /// `HAND_WAIT` after a copy without an arc was sent: it's counted as done.
    Through { n: usize },
}

/// A copy that goes by way of relays.
struct Sent {
    who: usize,
    to: usize,
    arc: Option<Arc>,
    /// Who was tried for this arc before.
    tried: Vec<usize>,
    task: usize,
    done: bool,
    /// It counts for its task (`open`) until its ack, or until `HAND_WAIT` is over.
    counts: bool,
}

/// An arc given over a direct link.
struct Shared {
    who: usize,
    to: usize,
    arc: Arc,
    task: usize,
    took: bool,
    done: bool,
    parts: Vec<Arc>,
}

/// What a device has to do for one arc, and whom it tells when it's through.
struct Task {
    who: usize,
    open: usize,
    tell: Option<usize>,
    told: bool,
    /// The part of another task's arc that its device serves itself.
    part: Option<(usize, Arc)>,
}

#[derive(Default)]
struct Queue {
    first: VecDeque<usize>,
    then: VecDeque<usize>,
    busy: bool,
}

struct Run {
    ev: BinaryHeap<Reverse<(u64, u64)>>,
    what: BTreeMap<u64, Ev>,
    seq: u64,
    now: f64,
    sent: Vec<Sent>,
    shared: Vec<Shared>,
    tasks: Vec<Task>,
    queue: Vec<Queue>,
    /// Contacts that didn't do what they took, for this message.
    slow: Vec<Vec<usize>>,
    bucket: Vec<(f64, f64)>,
    line: Vec<f64>,
    /// Links between relays: from when on they are up, and when they were last used.
    relay_links: BTreeMap<(usize, usize), (f64, f64)>,
    place: Vec<u16>,
    /// Devices in the order of the ring.
    ring: Vec<usize>,
    /// `Config::once`: whom a device has sent it to, or knows to have it.
    has: Vec<Vec<bool>>,
    out: Outcome,
}

impl Run {
    fn at(&mut self, t: f64, e: Ev) {
        self.seq += 1;
        self.ev.push(Reverse(((t.max(self.now) * 1e6) as u64, self.seq)));
        self.what.insert(self.seq, e);
    }
    /// The devices in an arc (`None`: the whole ring), in its order.
    fn within(&self, arc: Option<Arc>) -> Vec<usize> {
        let Some(a) = arc else { return self.ring.clone() };
        let start = self.ring.partition_point(|&d| self.place[d] < a.0);
        let n = self.ring.len();
        (0..n).map(|i| self.ring[(start + i) % n]).take_while(|&d| in_arc(a, self.place[d])).collect()
    }
}

fn between(g: &mut Rng, lo: f64, hi: f64) -> f64 {
    lo + (hi - lo) * g.f()
}

impl World {
    pub fn new(cfg: Config, seed: u64) -> Self {
        let mut g = Rng(seed.wrapping_mul(1_000_003) ^ 0x6702);
        let n = cfg.members * cfg.per_member;
        let member = |d: usize| d / cfg.per_member;
        let on: Vec<bool> = (0..n).map(|i| i == 0 || g.f() < cfg.on).collect();
        let anchors: Vec<Vec<usize>> = (0..n)
            .map(|_| {
                let k = usize::from(ANCHORS_MIN) + g.below(usize::from(ANCHORS_MAX - ANCHORS_MIN) + 1);
                let mut v: Vec<usize> = Vec::new();
                while v.len() < k.min(cfg.relays) {
                    let r = g.below(cfg.relays);
                    if !v.contains(&r) {
                        v.push(r);
                    }
                }
                v
            })
            .collect();
        // contacts: a tree of those who brought each other in, and the rest by chance
        let m = cfg.members;
        let mut contact = vec![vec![false; m]; m];
        if cfg.contacts > 0.0 {
            let p = (cfg.contacts - 2.0).max(0.0) / (m - 1) as f64;
            for a in 1..m {
                let by = g.below(a);
                for b in 0..a {
                    if b == by || g.f() < p {
                        contact[a][b] = true;
                        contact[b][a] = true;
                    }
                }
            }
        }
        let mut links = vec![Vec::new(); n];
        for i in 0..n {
            for j in 0..i {
                let own = member(i) == member(j);
                if cfg.contacts > 0.0 && on[i] && on[j] && (own || contact[member(i)][member(j)] && g.f() < cfg.linked) {
                    links[i].push(j);
                    links[j].push(i);
                }
            }
        }
        let ids = (0..n)
            .map(|_| {
                let mut b = [0u8; 16];
                b[..8].copy_from_slice(&g.next_u64().to_be_bytes());
                b[8..].copy_from_slice(&g.next_u64().to_be_bytes());
                b
            })
            .collect();
        // half on Wi-Fi, half on LTE; the keep-alive of the anchor's link keeps the radio awake
        let access = (0..n)
            .map(|_| if g.f() < 0.5 { Access { delay: between(&mut g, 0.002, 0.008), jitter: 0.004, loss: 0.002, up: 20e6 } } else { Access { delay: between(&mut g, 0.015, 0.035), jitter: 0.012, loss: 0.005, up: 5e6 } })
            .collect();
        let lazy = (0..n).map(|i| i > 0 && g.f() < cfg.lazy).collect();
        let mut idle: Vec<bool> = (0..n).map(|i| i > 0 && g.f() < cfg.idle).collect();
        if cfg.bad_contact
            && let Some(&b) = links[0].first()
        {
            idle[b] = true;
        }
        let cheat = if cfg.cheat { (1..n).find(|&d| on[d]) } else { None };
        Self { g, seed, on, anchors, links, ids, access, lazy, idle, sign: vec![vec![f64::MIN; n]; n], clock: 0.0, messages: 0, cheat, spent: vec![VecDeque::new(); n], plan: vec![], led: BTreeMap::new(), cfg }
    }

    /// Runs the hour before it (`Belief::Signs`) and then one message of device 0.
    pub fn measure(mut self) -> Outcome {
        if let Belief::Signs(n) = self.cfg.belief {
            let live: Vec<usize> = (0..self.on.len()).filter(|&i| self.on[i]).collect();
            for i in 0..n {
                let w = live[self.g.below(live.len())];
                self.clock = 3600.0 * i as f64 / n as f64;
                self.message(w);
            }
        }
        self.clock = 3600.0;
        let live: Vec<usize> = (0..self.on.len()).filter(|&i| self.on[i] && Some(i) != self.cheat).collect();
        let writer = if self.cfg.any_writer { live[self.g.below(live.len())] } else { 0 };
        if self.cfg.bad_contact
            && writer != 0
            && let Some(&b) = self.links[writer].first()
        {
            self.idle[b] = true;
        }
        self.message(writer)
    }

    /// One message of device `writer` at `at` seconds. Messages come in the order of time.
    pub fn message_at(&mut self, at: f64, writer: usize) -> Outcome {
        if self.cfg.anchor_life_h.is_finite() {
            let p = 1.0 - (-(at - self.clock) / 3600.0 / self.cfg.anchor_life_h).exp();
            for d in 0..self.anchors.len() {
                for i in 0..self.anchors[d].len() {
                    if self.g.f() < p {
                        let y = self.g.below(self.cfg.relays);
                        if !self.anchors[d].contains(&y) {
                            self.anchors[d][i] = y;
                        }
                    }
                }
            }
        }
        self.clock = at;
        self.message(writer)
    }
    /// The member who sends everything on with nearly the whole ring.
    pub fn cheat(&self) -> Option<usize> {
        self.cheat
    }
    /// How many stamps for others' messages a device has made in the minute before `at`.
    fn in_minute(&mut self, d: usize, at: f64) -> (usize, f64) {
        let v = &mut self.spent[d];
        while v.front().is_some_and(|t| *t <= self.clock - 60.0) {
            v.pop_front();
        }
        let first = v.iter().copied().filter(|t| *t > at - 60.0 && *t <= at).fold(f64::INFINITY, f64::min);
        (v.iter().filter(|t| **t > at - 60.0 && **t <= at).count(), first)
    }

    /// One-way seconds between a device and a relay, or two relays (`d` = `None`).
    fn hop(&mut self, d: Option<usize>, a: usize, b: usize) -> f64 {
        // 30 to 150 ms, the same for a pair each time; 10 ms of jitter; 1 % lost and sent again
        let key = match d {
            Some(d) => (1u64 << 40) + ((d as u64) << 20) + a as u64,
            None => ((a.min(b) as u64) << 20) + a.max(b) as u64,
        };
        let mut h = Rng(self.seed ^ key.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        h.next_u64();
        let base = 0.03 + 0.12 * h.f();
        let ac = d.map(|d| self.access[d]).unwrap_or(Access { delay: 0.005, jitter: 0.004, loss: 0.002, up: 0.0 });
        let g = &mut self.g;
        let mut t = base + ac.delay + 0.005 + g.f() * 0.01 + g.f() * ac.jitter;
        if g.f() < 0.01 + ac.loss {
            t += 3.0 * base;
        }
        // the node's own loop and its frames
        t + between(g, 0.01, 0.06)
    }

    /// Over a direct link between two devices.
    fn direct(&mut self, a: usize, b: usize) -> f64 {
        let (x, y) = (self.access[a], self.access[b]);
        let g = &mut self.g;
        between(g, 0.03, 0.15) + x.delay + y.delay + g.f() * (x.jitter + y.jitter) + between(g, 0.01, 0.06)
    }

    fn believes(&self, who: usize, of: usize) -> bool {
        match self.cfg.belief {
            Belief::Wrong(p) => {
                let mut h = Rng(self.seed ^ ((who as u64) << 32 | of as u64).wrapping_mul(0xA24B_AED4_963E_E407));
                h.next_u64();
                (h.f() < p) != self.on[of]
            }
            Belief::Signs(_) => self.sign[who][of] > self.clock - 3600.0 || self.links[who].contains(&of),
        }
    }

    fn stamp(&mut self) -> f64 {
        self.g.exp(self.cfg.stamp)
    }

    /// Sends one message of device `writer`, and follows it to its end.
    pub fn message(&mut self, writer: usize) -> Outcome {
        let n = self.on.len();
        self.messages += 1;
        let e = hp_crypto::hash(&[&self.seed.to_be_bytes()[..], &self.messages.to_be_bytes()].concat());
        let place: Vec<u16> = self
            .ids
            .iter()
            .map(|id| {
                let h = hp_crypto::hash(&[&e[..16], &id[..]].concat());
                u16::from_be_bytes([h[0], h[1]])
            })
            .collect();
        let mut ring: Vec<usize> = (0..n).collect();
        ring.sort_by_key(|&d| (place[d], d));
        let believed = (0..n).filter(|&d| d != writer && self.believes(writer, d)).count();
        let mut r = Run {
            ev: BinaryHeap::new(),
            what: BTreeMap::new(),
            seq: 0,
            now: 0.0,
            sent: vec![],
            shared: vec![],
            tasks: vec![],
            queue: (0..n).map(|_| Queue::default()).collect(),
            slow: vec![vec![]; n],
            bucket: vec![(f64::from(TOKEN_BURST), 0.0); n],
            line: vec![0.0; n],
            relay_links: BTreeMap::new(),
            place,
            ring,
            has: vec![vec![false; if self.cfg.once { n } else { 0 }]; n],
            out: Outcome { got: vec![None; n], on: self.on.clone(), writer, stamps: vec![0; n], up: vec![0; n], believed, ..Default::default() },
        };
        r.out.got[writer] = Some(0.0);
        self.links_first(&mut r, writer, None);
        let t = r.tasks.len();
        r.tasks.push(Task { who: writer, open: 0, tell: None, told: false, part: None });
        self.hand(&mut r, writer, None, None, t);
        while let Some(Reverse((at, k))) = r.ev.pop() {
            r.now = at as f64 / 1e6;
            if let Some(e) = r.what.remove(&k) {
                self.on_event(&mut r, e);
            }
        }
        r.out.seen.sort_by(|a, b| a.0.total_cmp(&b.0));
        r.out
    }

    /// Rule 1: to everybody with a direct link, at once.
    fn links_first(&mut self, r: &mut Run, who: usize, from: Option<usize>) {
        for j in self.links[who].clone() {
            if Some(j) != from {
                let t = r.now + self.direct(who, j);
                r.out.up[who] += DATAGRAM_B;
                r.at(t, Ev::Link { from: who, to: j });
            }
        }
    }

    /// Rule 2: device `who` serves an arc (`None`: the whole ring).
    fn hand(&mut self, r: &mut Run, who: usize, arc: Option<Arc>, from: Option<usize>, task: usize) {
        if r.now > self.cfg.arc_life {
            return self.through(r, task);
        }
        let writer = r.out.writer;
        let linked = self.links[who].clone();
        let has = if self.cfg.once { r.has[who].clone() } else { vec![] };
        let mine = |v: Vec<usize>| -> Vec<usize> { v.into_iter().filter(|&d| d != who && d != writer && !linked.contains(&d) && has.get(d) != Some(&true)).collect() };
        let all = r.within(arc);
        let mut rest = mine(all);
        let mut own = arc;
        let mut own_task = task;
        // shared over the links first
        let mut q: Vec<usize> = linked.iter().copied().filter(|j| Some(*j) != from && !r.slow[who].contains(j)).collect();
        if !q.is_empty() && rest.len() as f64 * self.cfg.stamp > SHARE_FROM {
            for i in (1..q.len()).rev() {
                let j = self.g.below(i + 1);
                q.swap(i, j);
            }
            q.truncate(rest.len().saturating_sub(1).max(1));
            let marks: Vec<u16> = rest.iter().map(|&d| r.place[d]).collect();
            let few = self.cfg.parts().min(marks.len() / (q.len() + 1));
            let at = marks[marks.len() - few.max(1)];
            let start = arc.map_or(marks[0], |a| a.0);
            let arcs = if self.cfg.own_little && at != start {
                let rest: Vec<u16> = marks.iter().copied().take_while(|m| *m != at).collect();
                own = Some((at, arc.map_or(start, |a| a.1)));
                cut(Some((start, at)), &rest, q.len())
            } else {
                let mut arcs = cut(arc, &marks, q.len() + 1);
                own = arcs.pop();
                arcs
            };
            rest = mine(r.within(own));
            let bad = linked.first().copied().filter(|b| self.cfg.bad_contact && who == writer && !r.slow[who].contains(b));
            if let Some(o) = own.filter(|_| self.cfg.by_part) {
                own_task = r.tasks.len();
                r.tasks[task].open += 1;
                r.tasks.push(Task { who, open: 0, tell: None, told: false, part: Some((task, o)) });
            }
            for (i, a) in arcs.into_iter().enumerate() {
                self.share(r, who, bad.unwrap_or(q[i]), a, task);
            }
        }
        self.relay_part(r, who, own, rest, own_task);
        self.through(r, own_task);
        self.through(r, task);
    }

    fn share(&mut self, r: &mut Run, who: usize, to: usize, arc: Arc, task: usize) {
        let s = r.shared.len();
        r.shared.push(Shared { who, to, arc, task, took: false, done: false, parts: vec![] });
        r.tasks[task].open += 1;
        r.out.up[who] += DATAGRAM_B;
        let t = r.now + self.direct(who, to);
        r.at(t, Ev::Share { from: who, to, arc, share: s });
        r.at(r.now + SHARE_WAIT, Ev::ShareLate { share: s });
        r.at(r.now + SERVED_WAIT, Ev::ServedLate { share: s });
    }

    /// What is left goes by way of relays.
    fn relay_part(&mut self, r: &mut Run, who: usize, arc: Option<Arc>, rest: Vec<usize>, task: usize) {
        if rest.is_empty() {
            return;
        }
        let (on, off): (Vec<usize>, Vec<usize>) = rest.iter().partition(|&&d| self.believes(who, d));
        let parts = if self.on.len() <= PAIRWISE_MAX { usize::MAX } else { self.cfg.parts() };
        let marks: &[usize] = if self.guesses(who, on.len()) { &rest } else { &on };
        if rest.len() <= parts || marks.is_empty() {
            for d in on {
                self.send(r, who, d, (None, vec![]), task, true);
            }
            for d in off {
                self.send(r, who, d, (None, vec![]), task, false);
            }
            return;
        }
        let marks: Vec<u16> = marks.iter().map(|&d| r.place[d]).collect();
        for a in cut(arc, &marks, parts) {
            self.give(r, who, a, vec![], task);
        }
    }

    /// Whether a device with so many believed on in an arc cuts it by all devices, and draws helpers.
    fn guesses(&self, who: usize, in_arc: usize) -> bool {
        let few = |n: usize| n < self.cfg.parts();
        self.cfg.guess && few(in_arc) && (!self.cfg.guess_in_group || few((0..self.on.len()).filter(|&d| d != who && self.believes(who, d)).count()))
    }

    /// Gives an arc to a device in it that is believed on and wasn't tried; without one serves it.
    fn give(&mut self, r: &mut Run, who: usize, arc: Arc, tried: Vec<usize>, task: usize) {
        let linked = &self.links[who];
        let rest: Vec<usize> = r.within(Some(arc)).into_iter().filter(|&d| d != who && d != r.out.writer && !linked.contains(&d) && r.has[who].get(d) != Some(&true)).collect();
        let mut c: Vec<usize> = rest.iter().copied().filter(|&d| !tried.contains(&d) && self.believes(who, d)).collect();
        if c.is_empty() && self.guesses(who, 0) {
            c = rest.iter().copied().filter(|d| !tried.contains(d)).collect();
        }
        if c.is_empty() || rest.len() == 1 || r.now > self.cfg.arc_life {
            for d in rest {
                if !tried.contains(&d) {
                    let on = self.believes(who, d);
                    self.send(r, who, d, (None, vec![]), task, on);
                }
            }
            return;
        }
        let to = c[self.g.below(c.len())];
        self.send(r, who, to, (Some(arc), tried), task, true);
    }

    fn send(&mut self, r: &mut Run, who: usize, to: usize, (arc, tried): (Option<Arc>, Vec<usize>), task: usize, first: bool) {
        if self.capped(r, who) {
            // open for good, so that nobody hears "served"
            r.tasks[task].open += 1;
            return;
        }
        if let Some(h) = r.has[who].get_mut(to) {
            *h = true;
        }
        let n = r.sent.len();
        let counts = first || !self.cfg.served_early;
        r.sent.push(Sent { who, to, arc, tried, task, done: false, counts });
        r.tasks[task].open += usize::from(counts);
        if first {
            r.queue[who].first.push_back(n);
        } else {
            r.queue[who].then.push_back(n);
        }
        if !r.queue[who].busy {
            r.queue[who].busy = true;
            let t = r.now + self.stamp();
            r.at(t, Ev::Stamped(who));
        }
    }

    /// It has made as many stamps for this message as it does for others.
    fn capped(&self, r: &Run, who: usize) -> bool {
        who != r.out.writer && r.out.stamps[who] >= self.cfg.cap_message
    }

    /// The copy `n` has its stamp: from the device to its anchor, from there to the receiver.
    fn leave(&mut self, r: &mut Run, n: usize) {
        let (who, to, arc) = (r.sent[n].who, r.sent[n].to, r.sent[n].arc);
        r.out.stamps[who] += 1;
        if who != r.out.writer {
            r.out.made.push((who, r.now));
            if self.cfg.cap_minute < usize::MAX {
                self.spent[who].push_back(self.clock + r.now);
            }
        }
        r.out.up[who] += DATAGRAM_B;
        if arc.is_some() {
            r.at(r.now + HAND_WAIT, Ev::Late { n });
        }
        // the device's line, and the bucket of its link at the anchor
        r.line[who] = r.line[who].max(r.now) + DATAGRAM_B as f64 * 8.0 / self.access[who].up;
        let x = self.anchors[who][0];
        let mut t = r.line[who] + self.hop(Some(who), x, 0);
        let b = &mut r.bucket[who];
        let have = (b.0 + (t - b.1).max(0.0) * f64::from(TOKEN_RATE_M)).min(f64::from(TOKEN_BURST));
        let wait = (1.0 - have).max(0.0) / f64::from(TOKEN_RATE_M);
        t = t.max(b.1) + wait;
        *b = (have + wait * f64::from(TOKEN_RATE_M) - 1.0, t);
        *r.out.relay_bytes.entry(x).or_default() += DATAGRAM_B;
        r.out.seen.push((t, x, Seen::Out { client: who, tag: to }));
        t += self.hold();
        if self.anchors[to].contains(&x) {
            // it serves the receiver itself
            return self.arrive(r, n, x, x, t);
        }
        // the DHT
        let miss = self.cfg.dht.miss;
        let (mut found, mut asked) = (None, 0);
        let known = self.led.get(&(x, to)).filter(|v| self.cfg.remember && v.iter().any(|y| self.anchors[to].contains(y))).cloned();
        let tries = if self.cfg.again == Again::Never { 1 } else { 3 };
        if self.cfg.known > 0.0 && self.g.f() < self.cfg.known {
            found = Some(t);
        }
        if known.is_some() {
            found = Some(t);
        }
        while found.is_none() && asked < tries {
            asked += 1;
            *r.out.lookups.entry(x).or_default() += 1;
            r.out.seen.push((t, x, Seen::Lookup { tag: to }));
            if self.g.f() >= miss {
                found = Some(t + self.cfg.dht.first.draw(&mut self.g));
                break;
            }
            t += if let Again::After(s) = self.cfg.again { s } else { self.cfg.dht.end_empty.draw(&mut self.g) };
        }
        let Some(t) = found else {
            let back = t + self.hop(Some(who), x, 0);
            return r.at(back, Ev::Not { n });
        };
        let mut relays = self.anchors[to].clone();
        match known {
            // it goes to those that it found then, and one that has gone since isn't there
            Some(v) => relays.retain(|y| v.contains(y)),
            None if self.cfg.remember => {
                self.led.insert((x, to), relays.clone());
            }
            None => {}
        }
        for y in relays {
            // a link that is there, one that is being made, or a new one: the handshake, the hello
            let k = (x.min(y), x.max(y));
            let idle = LINK_IDLE_TIMEOUT.as_secs_f64();
            let up = match r.relay_links.get(&k) {
                Some(&(up, used)) if used.max(up) + idle > t => up.max(t),
                _ => {
                    for z in [x, y] {
                        *r.out.relay_bytes.entry(z).or_default() += DIAL_DATAGRAMS * DATAGRAM_B;
                    }
                    let d = self.hop(None, x, y) + self.hop(None, x, y) + self.hop(None, x, y);
                    t + d + between(&mut self.g, 0.05, 0.1)
                }
            };
            r.relay_links.insert(k, (up, t));
            let at = up + self.hop(None, x, y);
            for z in [x, y] {
                *r.out.relay_bytes.entry(z).or_default() += DATAGRAM_B;
            }
            self.arrive(r, n, x, y, at);
        }
    }

    fn hold(&mut self) -> f64 {
        between(&mut self.g, MIX_DELAY_MIN.as_secs_f64(), MIX_DELAY_MAX.as_secs_f64())
    }

    /// Copy `n` is at relay `y`, which serves the receiver; `x` is the writer's anchor.
    fn arrive(&mut self, r: &mut Run, n: usize, x: usize, y: usize, t: f64) {
        let (who, to, arc) = (r.sent[n].who, r.sent[n].to, r.sent[n].arc);
        r.out.seen.push((t, y, Seen::In { tag: to }));
        if self.on[to] {
            let held = if x == y { 0.0 } else { self.hold() };
            let at = t + held + self.hop(Some(to), y, 0);
            *r.out.relay_bytes.entry(y).or_default() += DATAGRAM_B;
            r.at(at, Ev::Copy { who, to, arc, n });
        } else if self.cfg.away {
            let back = t + if x == y { 0.0 } else { self.hop(None, x, y) } + self.hop(Some(who), x, 0);
            r.at(back, Ev::Not { n });
        }
    }

    fn got(&mut self, r: &mut Run, d: usize, from: Option<usize>) {
        if let Some(h) = from.and_then(|f| r.has[d].get_mut(f)) {
            *h = true;
        }
        if r.out.got[d].is_none() {
            r.out.got[d] = Some(r.now);
            self.links_first(r, d, from);
            if self.cheat == Some(d) && d != r.out.writer {
                self.send_to_all(r, d);
            }
        }
        // the message itself is a sign of its writer
        self.sign[d][r.out.writer] = self.clock;
    }

    /// The cheat: a copy for everybody who is on, each with the whole ring but its own place. It makes
    /// 100 stamps a second, and its relays don't hold it up.
    fn send_to_all(&mut self, r: &mut Run, d: usize) {
        let p = r.place[d];
        let task = r.tasks.len();
        r.tasks.push(Task { who: d, open: 0, tell: None, told: true, part: None });
        let to: Vec<usize> = (0..self.on.len()).filter(|&i| i != d && i != r.out.writer && self.on[i]).collect();
        for (i, to) in to.into_iter().enumerate() {
            let n = r.sent.len();
            let arc = Some((p.wrapping_add(1), p));
            r.sent.push(Sent { who: d, to, arc, tried: vec![], task, done: false, counts: false });
            let t = r.now + 0.01 * (i + 1) as f64 + self.hold() + 0.3;
            r.at(t, Ev::Copy { who: d, to, arc, n });
        }
    }

    /// A task with nothing open is through: whoever shared the arc hears "served".
    fn through(&mut self, r: &mut Run, task: usize) {
        let t = &mut r.tasks[task];
        if t.open == 0 && !t.told {
            t.told = true;
            if let Some((up, arc)) = t.part {
                self.part_done(r, up, arc);
                return self.close(r, up);
            }
            if let Some(share) = t.tell {
                let (who, to) = (t.who, r.shared[share].who);
                let at = r.now + self.direct(who, to);
                r.at(at, Ev::Served { share });
            }
        }
    }

    /// This much of a task's arc is served: whoever gave the arc hears it.
    fn part_done(&mut self, r: &mut Run, task: usize, arc: Arc) {
        if let Some(share) = r.tasks[task].tell.filter(|_| self.cfg.by_part) {
            let at = r.now + self.direct(r.tasks[task].who, r.shared[share].who);
            r.at(at, Ev::Part { share, arc });
        }
    }

    fn close(&mut self, r: &mut Run, task: usize) {
        r.tasks[task].open = r.tasks[task].open.saturating_sub(1);
        self.through(r, task);
    }

    fn on_event(&mut self, r: &mut Run, e: Ev) {
        match e {
            Ev::Stamped(d) => {
                if d != r.out.writer {
                    let at = self.clock + r.now;
                    let (made, first) = if self.cfg.cap_minute < usize::MAX { self.in_minute(d, at) } else { (0, 0.0) };
                    let wait = made >= self.cfg.cap_minute.saturating_add(self.cfg.cap_minute_more * self.plan.iter().filter(|t| **t > at - 60.0 && **t <= at).count());
                    if self.capped(r, d) || wait && r.now + first + 60.0 - at > self.cfg.arc_life {
                        // for good: nobody hears of it
                        r.queue[d] = Queue::default();
                        return;
                    }
                    if wait {
                        return r.at(r.now + first + 60.001 - at, Ev::Stamped(d));
                    }
                }
                let q = &mut r.queue[d];
                if let Some(n) = q.first.pop_front().or_else(|| q.then.pop_front()) {
                    let more = !q.first.is_empty() || !q.then.is_empty();
                    q.busy = more;
                    self.leave(r, n);
                    if r.sent[n].arc.is_none() {
                        r.at(r.now + HAND_WAIT, Ev::Through { n });
                    }
                    if more {
                        let t = r.now + self.stamp();
                        r.at(t, Ev::Stamped(d));
                    }
                } else {
                    q.busy = false;
                }
            }
            Ev::Link { from, to } => {
                self.got(r, to, Some(from));
            }
            Ev::Copy { who, to, arc, n } => {
                self.got(r, to, None);
                self.sign[to][who] = self.clock;
                if self.lazy[to] && arc.is_some() {
                    return;
                }
                // the ack goes back the way the copy came, and isn't held
                let (x, y) = (self.anchors[who][0], self.anchors[to][0]);
                let t = r.now + self.hop(Some(to), y, 0) + self.hop(None, x, y) + self.hop(Some(who), x, 0);
                r.at(t, Ev::Ack { n });
                // the same copy by a second relay is one message
                if r.sent[n].done {
                    return;
                }
                r.sent[n].done = true;
                if let Some(a) = arc
                    && !self.idle[to]
                {
                    let t = r.tasks.len();
                    r.tasks.push(Task { who: to, open: 0, tell: None, told: false, part: None });
                    self.hand(r, to, Some(a), None, t);
                }
            }
            Ev::Ack { n } => {
                let (who, to) = (r.sent[n].who, r.sent[n].to);
                self.sign[who][to] = self.clock;
                r.sent[n].arc = None;
                self.close_copy(r, n);
            }
            Ev::Not { n } => self.next(r, n),
            Ev::Late { n } => self.next(r, n),
            Ev::Through { n } => self.close_copy(r, n),
            Ev::Share { from, to, arc, share } => {
                self.got(r, to, Some(from));
                if self.lazy[to] {
                    return;
                }
                let t = r.now + self.direct(to, from);
                r.at(t, Ev::Took { share });
                if self.idle[to] {
                    if self.cfg.liar {
                        r.at(t + 2.0, Ev::Served { share });
                    }
                    return;
                }
                let k = r.tasks.len();
                r.tasks.push(Task { who: to, open: 0, tell: Some(share), told: false, part: None });
                self.hand(r, to, Some(arc), Some(from), k);
            }
            Ev::Took { share } => r.shared[share].took = true,
            Ev::Served { share } => {
                if !r.shared[share].done {
                    r.shared[share].done = true;
                    let (task, arc) = (r.shared[share].task, r.shared[share].arc);
                    self.part_done(r, task, arc);
                    self.close(r, task);
                }
            }
            Ev::Part { share, arc } => {
                if !r.shared[share].done {
                    r.shared[share].parts.push(arc);
                    let task = r.shared[share].task;
                    self.part_done(r, task, arc);
                }
            }
            Ev::ShareLate { share } => {
                if !r.shared[share].took {
                    self.reshare(r, share);
                }
            }
            Ev::ServedLate { share } => self.reshare(r, share),
        }
    }

    /// No ack in time, or the anchor said that it's no use: the arc goes to another device in it.
    fn next(&mut self, r: &mut Run, n: usize) {
        let Some(arc) = r.sent[n].arc.take() else { return };
        let (who, to, task) = (r.sent[n].who, r.sent[n].to, r.sent[n].task);
        let mut tried = r.sent[n].tried.clone();
        tried.push(to);
        self.give(r, who, arc, tried, task);
        self.close_copy(r, n);
    }

    fn close_copy(&mut self, r: &mut Run, n: usize) {
        if std::mem::take(&mut r.sent[n].counts) {
            let task = r.sent[n].task;
            self.close(r, task);
        }
    }

    /// The arc comes back and is shared out again without that one.
    fn reshare(&mut self, r: &mut Run, share: usize) {
        if r.shared[share].done {
            return;
        }
        r.shared[share].done = true;
        let (who, to, arc, task) = (r.shared[share].who, r.shared[share].to, r.shared[share].arc, r.shared[share].task);
        r.slow[who].push(to);
        for a in without(arc, &r.shared[share].parts.clone()) {
            self.hand(r, who, Some(a), None, task);
        }
        self.close(r, task);
    }
}
