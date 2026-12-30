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
    /// If set, no belief is wrong, but a device knows only of so many in 1 000 of those who are on
    /// that they are. A group in which nobody has written for an hour has 0: links alone tell.
    pub knows: Option<u64>,
    /// So many messages, one after the other so far apart, by anybody who is on (and one of `writers`).
    pub messages: usize,
    pub every_ms: u64,
    /// With `writers`: each device also has sessions with so many others, drawn.
    pub friends: usize,
    /// `GROUP_HELP_COPIES`, `GROUP_HELP_RATE` and `GROUP_HELP_MORE`.
    pub help: (usize, usize, usize),
    /// Two seconds after each message a member sends the message to everybody once more, each time with an arc
    /// that is all of the ring but one place.
    pub wide_arcs: bool,
    /// It does so with every second message alone, and only the others are looked at.
    pub spares: bool,
}

impl Net {
    pub fn new(members: usize, stamp_ms: u64, contacts: u64) -> Self {
        Self { members, stamp_ms, wrong: 100, contacts, linked: 700, bads: 0, bad: Bad::No, miss: 0, lost: 0, writers: None, behind_ms: 0, bad_contact: false, knows: None, messages: 1, every_ms: 0, friends: 0, help: (GROUP_HELP_COPIES, GROUP_HELP_RATE, GROUP_HELP_MORE), wide_arcs: false, spares: false }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Run {
    /// When 95 % of those who are on had it, in ms, for each message. `None`: never.
    pub most: Vec<Option<u64>>,
    /// Those who are on, for each message.
    pub on: usize,
    /// How many of those who are on didn't get it.
    pub missed: usize,
    pub stamps: Vec<u32>,
    pub writer: usize,
    /// The most that a device made for others in one minute.
    pub in_a_minute: Vec<u32>,
    pub links: usize,
    /// "Served" frames.
    pub served: usize,
}

#[derive(Clone, PartialEq, Eq)]
enum What {
    In(Input),
    /// A bundle with this message and arc from this device.
    Bundle(usize, usize, Arc),
    /// A frame with this message and arc from this device.
    Frame(usize, usize, Arc),
    Write(usize),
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

/// One message or more to the whole group.
pub fn run(net: &Net, seed: u64) -> Run {
    let g = &mut Dice::new(seed);
    let name = |k: usize| EnvelopeId(*hp_crypto::hash(&[seed.to_be_bytes(), (k as u64).to_be_bytes()].concat()).first_chunk().unwrap());
    let n = 2 * net.members;
    let mut on: Vec<bool> = (0..n).map(|_| g.of_1000(333)).collect();
    let believed: Vec<bool> = on.iter().map(|o| o ^ g.of_1000(net.wrong)).collect();
    // Anybody writes. Not always the first member, who has the most contacts, since whoever joins is
    // the contact of somebody who is in (piece S, 8219553674). Device 1 is the cheat's.
    let may_write = |i: &usize| *i != 1 && net.writers.is_none_or(|w| *i < w);
    if !(0..n).any(|i| on[i] && may_write(&i)) {
        on[0] = true;
    }
    let live: Vec<usize> = (0..n).filter(|i| on[*i] && may_write(i)).collect();
    let writer: Vec<usize> = (0..net.messages).map(|_| live[g.ms(0, live.len() as u64) as usize]).collect();
    let mut friends: Vec<Vec<usize>> = vec![Vec::new(); n];
    for i in (0..n).filter(|_| net.friends > 0) {
        for _ in 0..net.friends {
            let j = g.ms(0, n as u64) as usize;
            friends[i].push(j);
            friends[j].push(i);
        }
    }
    let session = |i: usize, j: usize| i != j && (net.writers.is_none_or(|w| i < w || j < w) || friends[i].contains(&j));
    let named: HashMap<EnvelopeId, usize> = (0..net.messages).map(|k| (name(k), k)).collect();
    let mut bad: Vec<bool> = (0..n).map(|i| i != writer[0] && g.of_1000(net.bads)).collect();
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
    if let Some(b) = links[writer[0]].first().filter(|_| net.bad_contact) {
        bad[*b] = true;
    }
    let all: Vec<MemberDevice> = (0..n).map(device).collect();
    let index: HashMap<MemberDevice, usize> = all.iter().enumerate().map(|(i, d)| (*d, i)).collect();
    let mut now = START;
    let mut dev: Vec<Pass> = (0..n).map(|i| Pass::new(device(i), net.stamp_ms)).collect();
    for i in (0..n).filter(|i| on[*i]) {
        dev[i].step(Input::Members(all.clone()), now, &mut g.0);
        dev[i].help_copies = net.help.0;
        dev[i].rates.set_help(net.help.1, net.help.2);
        dev[i].step(Input::Sessions((0..n).filter(|j| session(i, *j)).map(device).collect()), now, &mut g.0);
        let now = now - if i == writer[0] { net.behind_ms } else { 0 };
        for j in &links[i] {
            dev[i].step(Input::LinkUp(device(*j)), now, &mut g.0);
        }
        for j in (0..n).filter(|j| *j != i) {
            if !net.knows.map_or(believed[j], |k| on[j] && g.of_1000(k)) {
                continue;
            }
            if session(i, j) {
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
    let mut for_others: Vec<Vec<u64>> = vec![Vec::new(); n];
    let mut got: Vec<Vec<Option<u64>>> = vec![vec![None; n]; net.messages];
    let mut served = 0;
    let written = |k: usize| START + k as u64 * net.every_ms;
    let mut tick: Vec<u64> = vec![u64::MAX; n];
    for (k, w) in writer.iter().enumerate() {
        push(&mut events, &mut what, written(k), *w, What::Write(k));
        for i in (0..n).filter(|i| net.wide_arcs && *i != 1 && !(net.spares && k % 2 == 1)) {
            push(&mut events, &mut what, written(k) + 2_000, i, What::Bundle(k, 1, Arc::all_but(i as u16)));
        }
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
        let behind = if i == writer[0] { net.behind_ms } else { 0 };
        let sent_ms = |k: usize| written(k) - if writer[k] == writer[0] { net.behind_ms } else { 0 };
        let comes = |k: usize, arc, came, got: &mut Vec<Vec<Option<u64>>>| {
            let new = got[k][i].is_none();
            got[k][i].get_or_insert(now - written(k));
            Input::Envelope { e: name(k), arc, came, opened: Some(Opened { writer: device(writer[k]), seq: k as u64 + 1, sent_ms: sent_ms(k) }), old_secret: false, new }
        };
        let input = match w {
            What::Bundle(k, from, arc) => comes(k, arc, Came::Relay((k * n + from) as u64), &mut got),
            What::Frame(k, from, arc) => comes(k, arc, Came::Link(device(from)), &mut got),
            What::Write(k) => {
                got[k][i] = Some(0);
                Input::Write { e: name(k), seq: k as u64 + 1, sent_ms: sent_ms(k) }
            }
            What::In(x) => x,
        };
        if bad[i] {
            let (e, arc, came) = if let Input::Envelope { e, arc, came, .. } = &input { (*e, *arc, *came) } else { (EnvelopeId([0; 16]), Arc::EMPTY, Came::Relay(0)) };
            if !arc.is_empty() && net.bad != Bad::Silent {
                let to = |d: usize| now + if d == 0 { 80 } else { 500 };
                match came {
                    Came::Relay(from) => push(&mut events, &mut what, to(1), from as usize % n, What::In(Input::Acked { device: device(i), e: Some(e) })),
                    Came::Link(d) => {
                        push(&mut events, &mut what, to(0), index[&d], What::In(Input::Took { device: device(i), e, arc, answer: Answer::Took }));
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
                        push(&mut events, &mut what, t, index[&to], What::Frame(named[&e], i, arc));
                    }
                }
                Output::Copy { copy, to, e, arc, .. } => {
                    stamps[i] += 1;
                    if writer[named[&e]] != i {
                        for_others[i].push(now);
                    }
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
                        push(&mut events, &mut what, t + relay, index[&to], What::Bundle(named[&e], i, arc));
                    }
                }
                Output::Ack { came } => {
                    // without a session there is no ack
                    let (k, from) = (came as usize / n, came as usize % n);
                    if session(i, from) {
                        push(&mut events, &mut what, now + g.ms(300, 800), from, What::In(Input::Acked { device: device(i), e: Some(name(k)) }));
                    }
                }
                Output::Took { to, e, arc, answer } => push(&mut events, &mut what, now + g.ms(20, 100), index[&to], What::In(Input::Took { device: device(i), e, arc, answer })),
                Output::Served { to, e, arc, acks } => {
                    served += 1;
                    push(&mut events, &mut what, now + g.ms(20, 100), index[&to], What::In(Input::Served { device: device(i), e, arc, acks }));
                }
            }
        }
        if let Some(t) = dev[i].next_at().map(|t| (t + behind).max(now + 1)).filter(|t| *t < tick[i]) {
            tick[i] = t;
            push(&mut events, &mut what, t, i, What::In(Input::Tick));
        }
    }
    let live = on.iter().filter(|o| **o).count() - 1;
    let mut r = Run { on: live * if net.spares { net.messages / 2 } else { net.messages }, links: links.iter().map(Vec::len).sum::<usize>() / 2, stamps, served, writer: writer[0], ..Run::default() };
    for (k, got) in got.iter().enumerate().filter(|(k, _)| !net.spares || k % 2 == 1) {
        let mut t: Vec<u64> = (0..n).filter(|i| *i != writer[k]).filter_map(|i| got[i]).collect();
        t.sort_unstable();
        r.most.push(t.get((live * 95).div_ceil(100).max(1) - 1).copied());
        r.missed += live - t.len();
    }
    let minute = |v: &Vec<u64>| (0..v.len()).map(|a| v[a..].iter().take_while(|t| **t < v[a] + 60_000).count()).max().unwrap_or(0) as u32;
    r.in_a_minute = for_others.iter().map(minute).collect();
    r
}

/// Many runs. Times are in seconds, stamps for each message.
#[derive(Clone, Debug)]
pub struct Many {
    /// When 95 % have it, in the middle one of all messages, and in the worst of 20.
    pub most: f64,
    pub most_20: f64,
    /// The share of those who are on that didn't get it.
    pub missed: f64,
    /// Stamps of each device, of the first writer (all messages together), and of the busiest.
    pub each: f64,
    pub writer: u32,
    pub busiest: u32,
    /// Stamps of a device for others in its worst minute: the busiest in the middle run and in all,
    /// and the share of devices above 60, 120 and 240.
    pub minute: (u32, u32),
    pub over: [f64; 3],
    /// "Served" frames for each message.
    pub served: f64,
}

impl std::fmt::Display for Many {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Many { most, most_20, missed, each, writer, busiest, minute, over, served } = self;
        write!(f, "95 % {most:6.1} s ({most_20:6.1}), left out {:.2} %, stamps {each:5.2}, writer {writer:3}, busiest {busiest:3}, a minute {:3}/{:3} {over:.4?}, served {served:.0}", missed * 100.0, minute.0, minute.1)
    }
}

pub fn many(net: &Net, runs: u64) -> Many {
    let r: Vec<Run> = std::thread::scope(|s| {
        let t: Vec<_> = (0..4).map(|k| s.spawn(move || (0..runs).filter(|i| i % 4 == k).map(|i| run(net, i)).collect::<Vec<_>>())).collect();
        t.into_iter().flat_map(|t| t.join().unwrap()).collect()
    });
    let at = |mut v: Vec<u64>, of_100: usize| {
        v.sort_unstable();
        v[(v.len() * of_100 / 100).min(v.len() - 1)]
    };
    let most: Vec<u64> = r.iter().flat_map(|x| x.most.iter().map(|t| t.unwrap_or(9_999_000))).collect();
    let share = |a: usize, b: usize| a as f64 / b as f64;
    let max = |v: &Vec<u32>| u64::from(*v.iter().max().unwrap());
    let devices: Vec<u32> = r.iter().flat_map(|x| x.in_a_minute.iter().copied().filter(|m| *m > 0)).collect();
    Many {
        most: at(most.clone(), 50) as f64 / 1e3,
        most_20: at(most, 95) as f64 / 1e3,
        missed: share(r.iter().map(|x| x.missed).sum(), r.iter().map(|x| x.on).sum()),
        each: r.iter().map(|x| x.stamps.iter().sum::<u32>() as f64 / (x.stamps.len() * net.messages) as f64).sum::<f64>() / r.len() as f64,
        writer: at(r.iter().map(|x| u64::from(x.stamps[x.writer])).collect(), 50) as u32,
        busiest: at(r.iter().map(|x| max(&x.stamps)).collect(), 50) as u32,
        minute: (at(r.iter().map(|x| max(&x.in_a_minute)).collect(), 50) as u32, at(r.iter().map(|x| max(&x.in_a_minute)).collect(), 100) as u32),
        over: [60, 120, 240].map(|m| share(devices.iter().filter(|d| **d > m).count(), devices.len().max(1))),
        served: share(r.iter().map(|x| x.served).sum(), r.len() * net.messages),
    }
}
