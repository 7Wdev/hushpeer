//! The small driver: a group whose devices each run a [`Pass`], with the times of the spec's model
//! (`docs/reports/group-models/speed.py`). It isn't `hp-sim`: relays, stamps and lookups are drawn
//! times here, and nothing is sealed.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

use hp_crypto::test_rng::TestRng;
use rand_core::Rng;

use super::super::*;

/// What a device with a changed app does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bad {
    No,
    /// Takes nothing over a link, and acks nothing.
    Silent,
    /// Takes every arc, acks it, and serves nobody.
    Idle,
    /// The same, and says "served".
    Liar,
}

#[derive(Clone, Debug)]
pub struct Net {
    pub members: usize,
    pub stamp_ms: u64,
    /// So many in 1 000 are believed to be on and aren't, or the other way round.
    pub wrong: u64,
    /// Contacts that a member has in the group, on average. From 2 on; 0 for none.
    pub contacts: u64,
    /// So many in 1 000 pairs of contacts who are both on have a direct link.
    pub linked: u64,
    /// So many in 1 000 of the devices that are on are `bad`.
    pub bads: u64,
    pub bad: Bad,
    /// So many in 1 000 lookups find nobody. The anchor looks again, 3 times in all.
    pub miss: u64,
    /// So many in 1 000 `Flow` frames are lost.
    pub lost: u64,
    /// If set, a device has a session with these first devices alone, so it learns only of them who
    /// is on, and only they learn it of all.
    pub writers: Option<usize>,
    /// The writer's clock is behind by so much.
    pub behind_ms: u64,
    /// The first link of the writer goes to somebody who is `bad`.
    pub bad_contact: bool,
    /// Two seconds later a member sends the message to everybody once more, each time with an arc
    /// that is all of the ring but one place.
    pub wide_arcs: bool,
}

impl Net {
    pub fn new(members: usize, stamp_ms: u64, contacts: u64) -> Self {
        Self { members, stamp_ms, wrong: 100, contacts, linked: 700, bads: 0, bad: Bad::No, miss: 0, lost: 0, writers: None, behind_ms: 0, bad_contact: false, wide_arcs: false }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Run {
    /// When 95 % of those who are on had it, in ms. `None`: never.
    pub most: Option<u64>,
    pub on: usize,
    /// How many of those who are on didn't get it.
    pub missed: usize,
    pub stamps: Vec<u32>,
    pub links: usize,
}

#[derive(Clone, PartialEq, Eq)]
enum What {
    In(Input),
    /// A bundle with this arc from this device.
    Bundle(usize, Arc),
}

const START: u64 = 1_000_000_000;

pub fn device(i: usize) -> MemberDevice {
    let mut d = [0u8; 16];
    d[..8].copy_from_slice(&(i as u64 + 1).to_be_bytes());
    MemberDevice { account: *hp_crypto::hash(&(i as u64 / 2).to_be_bytes()).first_chunk().unwrap(), device: d }
}

pub struct Dice(TestRng);

impl Dice {
    pub fn new(seed: u64) -> Self {
        Self(TestRng::seeded(seed))
    }
    fn ms(&mut self, a: u64, b: u64) -> u64 {
        a + self.0.next_u64() % (b - a)
    }
    fn of_1000(&mut self, n: u64) -> bool {
        self.0.next_u64() % 1_000 < n
    }
}

/// One message to the whole group.
pub fn run(net: &Net, seed: u64) -> Run {
    let g = &mut Dice::new(seed);
    let e = EnvelopeId(*hp_crypto::hash(&seed.to_be_bytes()).first_chunk().unwrap());
    let n = 2 * net.members;
    let on: Vec<bool> = (0..n).map(|i| i == 0 || g.of_1000(333)).collect();
    let believed: Vec<bool> = on.iter().map(|o| o ^ g.of_1000(net.wrong)).collect();
    let mut bad: Vec<bool> = (0..n).map(|i| i > 0 && g.of_1000(net.bads)).collect();
    let mut links: Vec<Vec<usize>> = vec![Vec::new(); n];
    if net.contacts > 0 {
        let m = net.members;
        let mut contact: Vec<Vec<bool>> = (0..m).map(|a| (0..a).map(|_| g.0.next_u64() % (m as u64 - 1) < net.contacts.saturating_sub(2)).collect()).collect();
        // whoever joined was the contact of somebody who was in
        for row in contact.iter_mut().skip(1) {
            let b = (g.0.next_u64() % row.len() as u64) as usize;
            row[b] = true;
        }
        for i in 0..n {
            for j in 0..i {
                let (a, b) = (i / 2, j / 2);
                if on[i] && on[j] && (a == b || contact[a.max(b)][a.min(b)] && g.of_1000(net.linked)) {
                    links[i].push(j);
                    links[j].push(i);
                }
            }
        }
    }
    if let Some(b) = links[0].first().filter(|_| net.bad_contact) {
        bad[*b] = true;
    }
    let all: Vec<MemberDevice> = (0..n).map(device).collect();
    let index: HashMap<MemberDevice, usize> = all.iter().enumerate().map(|(i, d)| (*d, i)).collect();
    let mut now = START;
    let mut dev: Vec<Pass> = (0..n).map(|i| Pass::new(device(i), net.stamp_ms)).collect();
    for i in (0..n).filter(|i| on[*i]) {
        dev[i].step(Input::Members(all.clone()), now, &mut g.0);
        let now = now - if i == 0 { net.behind_ms } else { 0 };
        for j in &links[i] {
            dev[i].step(Input::LinkUp(device(*j)), now, &mut g.0);
        }
        for j in (0..n).filter(|j| *j != i && believed[*j]) {
            if net.writers.is_none_or(|w| i < w || j < w) {
                dev[i].step(Input::Acked { device: device(j), e: None }, now, &mut g.0);
            }
        }
    }
    let mut events: BinaryHeap<Reverse<(u64, u64)>> = BinaryHeap::new();
    let mut what: HashMap<u64, (usize, What)> = HashMap::new();
    let mut count = 0u64;
    let mut push = |events: &mut BinaryHeap<Reverse<(u64, u64)>>, what: &mut HashMap<u64, (usize, What)>, at: u64, to: usize, w: What| {
        count += 1;
        events.push(Reverse((at, count)));
        what.insert(count, (to, w));
    };
    let mut stamps = vec![0u32; n];
    let mut got: Vec<Option<u64>> = vec![None; n];
    let sent_ms = START - net.behind_ms;
    let mut tick: Vec<u64> = vec![u64::MAX; n];
    push(&mut events, &mut what, now, 0, What::In(Input::Write { e, seq: 1, sent_ms }));
    for i in (2..n).filter(|_| net.wide_arcs) {
        push(&mut events, &mut what, START + 2_000, i, What::Bundle(1, Arc::all_but(i as u16)));
    }
    while let Some(Reverse((at, id))) = events.pop() {
        now = at;
        let Some((i, w)) = what.remove(&id) else { continue };
        if !on[i] {
            continue;
        }
        if matches!(w, What::In(Input::Tick)) {
            if tick[i] != at {
                continue;
            }
            tick[i] = u64::MAX;
        }
        // what the writer's own clock says
        let behind = if i == 0 { net.behind_ms } else { 0 };
        let opened = Some(Opened { writer: device(0), seq: 1, sent_ms });
        let input = match w {
            What::Bundle(from, arc) => Input::Envelope { e, arc, came: Came::Relay(from as u64), opened, old_secret: false, new: true },
            What::In(x) => x,
        };
        let input = if let Input::Envelope { e, arc, came, opened, old_secret, .. } = input { Input::Envelope { e, arc, came, opened, old_secret, new: got[i].is_none() } } else { input };
        if matches!(input, Input::Envelope { .. } | Input::Write { .. }) {
            got[i].get_or_insert(now - START);
        }
        if bad[i] {
            let (arc, came) = if let Input::Envelope { arc, came, .. } = &input { (*arc, *came) } else { (Arc::EMPTY, Came::Relay(0)) };
            if !arc.is_empty() && net.bad != Bad::Silent {
                let to = |d: usize| now + if d == 0 { 80 } else { 500 };
                match came {
                    Came::Relay(from) => push(&mut events, &mut what, to(1), from as usize, What::In(Input::Acked { device: device(i), e: Some(e) })),
                    Came::Link(d) => {
                        push(&mut events, &mut what, to(0), index[&d], What::In(Input::Took { device: device(i), e, arc, yes: true }));
                        if net.bad == Bad::Liar {
                            push(&mut events, &mut what, to(1), index[&d], What::In(Input::Served { device: device(i), e, arc, acks: 40 }));
                        }
                    }
                }
            }
            // what comes for itself it uses, and passes nothing on
            continue;
        }
        for o in dev[i].step(input, now - behind, &mut g.0) {
            match o {
                Output::Flow { to, e, arc } => {
                    let t = now + g.ms(50, 200);
                    if !g.of_1000(net.lost) {
                        push(&mut events, &mut what, t, index[&to], What::In(Input::Envelope { e, arc, came: Came::Link(device(i)), opened, old_secret: false, new: true }));
                    }
                }
                Output::Copy { copy, to, arc, .. } => {
                    stamps[i] += 1;
                    let left = now + net.stamp_ms;
                    push(&mut events, &mut what, left, i, What::In(Input::Left { copy }));
                    // the own anchor holds it, looks for the tag, and gives it to all of its relays
                    let mut t = left + g.ms(200, 2_000) + g.ms(200, 400);
                    let mut found = false;
                    for _ in 0..3 {
                        found = !g.of_1000(net.miss);
                        if found {
                            break;
                        }
                        t += g.ms(1_000, 3_000) + 5_000;
                    }
                    let relays = 2 + g.0.next_u64() % 2;
                    let relay = (0..relays).map(|_| g.ms(100, 500) + g.ms(200, 2_000) + g.ms(50, 150)).min().unwrap();
                    if found {
                        push(&mut events, &mut what, t + relay, index[&to], What::Bundle(i, arc));
                    }
                }
                Output::Ack { came } => {
                    // without a session there is no ack
                    if net.writers.is_none_or(|w| i < w || (came as usize) < w) {
                        push(&mut events, &mut what, now + g.ms(300, 800), came as usize, What::In(Input::Acked { device: device(i), e: Some(e) }));
                    }
                }
                Output::Took { to, e, arc, yes } => push(&mut events, &mut what, now + g.ms(20, 100), index[&to], What::In(Input::Took { device: device(i), e, arc, yes })),
                Output::Served { to, e, arc, acks } => push(&mut events, &mut what, now + g.ms(20, 100), index[&to], What::In(Input::Served { device: device(i), e, arc, acks })),
            }
        }
        if let Some(t) = dev[i].next_at().map(|t| (t + behind).max(now + 1)).filter(|t| *t < tick[i]) {
            tick[i] = t;
            push(&mut events, &mut what, t, i, What::In(Input::Tick));
        }
    }
    let live = on.iter().filter(|o| **o).count() - 1;
    let mut t: Vec<u64> = (1..n).filter_map(|i| got[i]).collect();
    t.sort_unstable();
    let most = t.get((live * 95).div_ceil(100).max(1) - 1).copied();
    Run { most, on: live, missed: live - t.len(), stamps, links: links.iter().map(Vec::len).sum::<usize>() / 2 }
}

/// The middle of many runs: 95 % in seconds, how many of those on missed it, stamps for each
/// device, of the writer, and of the busiest.
pub fn many(net: &Net, runs: u64) -> (f64, f64, f64, u32, u32) {
    let r: Vec<Run> = std::thread::scope(|s| {
        let t: Vec<_> = (0..4).map(|k| s.spawn(move || (0..runs).filter(|i| i % 4 == k).map(|i| run(net, i)).collect::<Vec<_>>())).collect();
        t.into_iter().flat_map(|t| t.join().unwrap()).collect()
    });
    let mid = |mut v: Vec<u64>| {
        v.sort_unstable();
        v[v.len() / 2]
    };
    let most = mid(r.iter().map(|x| x.most.unwrap_or(9_999_000)).collect()) as f64 / 1e3;
    let missed = r.iter().map(|x| x.missed).sum::<usize>() as f64 / r.iter().map(|x| x.on).sum::<usize>() as f64;
    let each = r.iter().map(|x| x.stamps.iter().sum::<u32>() as f64 / x.stamps.len() as f64).sum::<f64>() / r.len() as f64;
    let writer = mid(r.iter().map(|x| u64::from(x.stamps[0])).collect()) as u32;
    let busiest = mid(r.iter().map(|x| u64::from(*x.stamps.iter().max().unwrap())).collect()) as u32;
    (most, missed, each, writer, busiest)
}
