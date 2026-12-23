//! Stand-in's review of `claude/m1b-long-silence` 66c37f1 (issue #1, 7988511452).
//! Every test here says what should hold; those that fail on 66c37f1 are findings.

use std::collections::{BTreeMap, BTreeSet};

use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_session::testkit::Drbg;
use hp_session::{Device, Event, Known};
use hp_wire::session::{ctype, ContentObject, Envelope, Fragment};
use rand_core::Rng;

const T0: u64 = 1_764_000_000_000;
const SEC: u64 = 1000;
const MIN: u64 = 60 * SEC;
const HOUR: u64 = 60 * MIN;
const DAY: u64 = 24 * HOUR;
type Env = [u8; 408];

/// Two devices and a link with a fixed delay per direction that can lose setups' fragments.
struct Two {
    dev: [Device; 2],
    rng: [Drbg; 2],
    now: u64,
    delay: [u64; 2],
    /// Lost, in percent.
    loss: [u32; 2],
    dice: Drbg,
    /// Device 1 answers each message it opens, as `hp-node` does with `DELIVERED` (`RECEIPT_BATCH`).
    receipts: bool,
    way: BTreeMap<(u64, u64), (usize, Env)>,
    n: u64,
    sent: [BTreeSet<String>; 2],
    opened: [BTreeSet<String>; 2],
}

impl Two {
    fn new(seed: u64) -> Two {
        let mk = |i: u8| Device::new([i + 1; 32], [i + 1; 16], XWingSecretKey::from_seed(SecretBytes::from_array([i + 1; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([!i; 32])));
        let mut dev = [mk(0), mk(1)];
        let k: Vec<Known> = dev
            .iter()
            .map(|d| {
                let (spk_id, spk_pub) = d.spk_public();
                Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
            })
            .collect();
        dev[0].known = vec![k[1].clone()];
        dev[1].known = vec![k[0].clone()];
        let none = || [BTreeSet::new(), BTreeSet::new()];
        Two { dev, rng: [Drbg::new(seed, "a"), Drbg::new(seed, "b")], now: T0, delay: [SEC; 2], loss: [0; 2], dice: Drbg::new(seed, "link"), receipts: true, way: BTreeMap::new(), n: 0, sent: none(), opened: none() }
    }
    fn post(&mut self, from: usize, ev: Vec<Event>) {
        for e in ev {
            let Event::Emit { envelope, .. } = e else { continue };
            if self.dice.next_u32() % 100 < self.loss[from] {
                continue;
            }
            self.n += 1;
            self.way.insert((self.now + self.delay[from], self.n), (1 - from, envelope));
        }
    }
    fn setup(&mut self, from: usize) {
        let to = self.dev[from].known[0].clone();
        let ev = self.dev[from].setup(&to, None, self.now, &mut self.rng[from]).unwrap();
        self.post(from, ev);
    }
    fn say(&mut self, from: usize) {
        self.n += 1;
        let text = format!("{} {from}", self.n);
        let c = ContentObject { ctype: ctype::TEXT, sent_ms: self.now, parents: vec![], payload: text.clone().into_bytes() };
        let to = self.dev[1 - from].account;
        let ev = self.dev[from].send_content(&to, &c, self.now, &mut self.rng[from]).unwrap();
        self.sent[1 - from].insert(text);
        self.post(from, ev);
    }
    fn receipt(&mut self) {
        let c = ContentObject { ctype: ctype::DELIVERED, sent_ms: self.now, parents: vec![], payload: vec![0; 10] };
        let to = self.dev[0].account;
        let ev = self.dev[1].send_content_unparsed(&to, &c, self.now, &mut self.rng[1]).unwrap();
        self.post(1, ev);
    }
    fn deliver(&mut self, to: usize, env: &Env) {
        self.n += 1;
        for e in self.dev[to].deliver(self.n, env, self.now, &mut self.rng[to]) {
            if let Event::Msg { content, .. } = e {
                let c = ContentObject::decode(&content).unwrap();
                if c.ctype == ctype::TEXT {
                    self.opened[to].insert(String::from_utf8(c.payload.clone()).unwrap());
                }
            }
        }
    }
    fn wait(&mut self, ms: u64) {
        let end = self.now + ms;
        while let Some((&(t, n), _)) = self.way.first_key_value() {
            if t > end {
                break;
            }
            let Some((to, env)) = self.way.remove(&(t, n)) else { break };
            self.now = t;
            let before = self.opened[to].len();
            self.deliver(to, &env);
            if self.receipts && to == 1 && self.opened[1].len() > before {
                self.receipt();
            }
        }
        self.now = end;
    }
    fn tick(&mut self) {
        for i in 0..2 {
            let copies = self.dev[i].tick(self.now);
            self.post(i, copies);
        }
    }
    fn lost(&self, to: usize) -> usize {
        self.sent[to].difference(&self.opened[to]).count()
    }
    fn state(&self, i: usize) -> String {
        self.dev[i].sessions.iter().map(|s| format!("[{:02x}{:02x} {:?} leaving {:?} forgotten {}]", s.id[0], s.id[1], s.status, s.leaving, s.forgotten)).collect::<Vec<_>>().join(" ")
    }
    /// Both start at once; A's setup takes six hours, and both go on in B's session meanwhile.
    fn a_late_first_setup(seed: u64) -> Two {
        let mut s = Two::new(seed);
        s.delay[0] = 6 * HOUR;
        s.setup(0);
        s.delay[0] = SEC;
        s.wait(2 * SEC);
        s.setup(1);
        s.wait(MIN);
        for from in [1, 0, 1, 0] {
            s.say(from);
            s.wait(MIN);
        }
        assert_eq!((s.lost(0), s.lost(1)), (0, 0));
        s
    }
    /// A writes four times a day for `days`, B not at all; what B couldn't open, by day.
    fn only_a_writes(&mut self, days: u32) -> Vec<usize> {
        (0..days)
            .map(|_| {
                let before = self.lost(1);
                for _ in 0..4 {
                    self.wait(6 * HOUR);
                    self.say(0);
                    self.wait(MIN);
                }
                self.tick();
                self.lost(1) - before
            })
            .collect()
    }
}

/// After a late setup, B only reads. Its receipts take the new session's setup along.
#[test]
fn a_reader_whose_receipts_arrive_loses_nothing() {
    let mut s = Two::a_late_first_setup(1);
    let by_day = s.only_a_writes(12);
    eprintln!("receipts arrive: not opened by day {by_day:?}; B holds {}", s.state(1));
    assert_eq!(s.lost(1), 0);
}

/// The same, and nothing of B gets to A for some days: A goes on in the session that B leaves.
#[test]
fn a_reader_whose_receipts_are_lost_loses_nothing() {
    let mut s = Two::a_late_first_setup(2);
    s.loss[1] = 100;
    let by_day = s.only_a_writes(12);
    eprintln!("receipts lost: not opened by day {by_day:?}; B holds {}", s.state(1));
    s.loss[1] = 0;
    s.only_a_writes(5);
    eprintln!("B's way open again: {} of {} lost", s.lost(1), s.sent[1].len());
    assert_eq!(s.lost(1), 0);
}

/// How often it happens when B's way loses only a share: A writes four times a day.
#[test]
fn a_reader_with_losses_on_its_way_loses_nothing() {
    let mut all = Vec::new();
    for loss in [10, 30, 50, 70] {
        let runs: Vec<usize> = (0..20)
            .map(|seed| {
                let mut s = Two::a_late_first_setup(10 + seed);
                s.loss[1] = loss;
                s.only_a_writes(12);
                s.lost(1)
            })
            .collect();
        eprintln!("{loss} % of B's bundles lost: runs with a loss {} of 20, messages {}", runs.iter().filter(|n| **n > 0).count(), runs.iter().sum::<usize>());
        all.extend(runs);
    }
    assert!(all.iter().all(|n| *n == 0));
}

/// B holds parts of 64 objects that never complete, when the setup of A's new session arrives. Its
/// fragments are dropped, but count as seen: every later copy has the same bytes.
#[test]
fn a_setup_that_found_no_room_completes_with_a_later_copy() {
    let mut s = Two::new(3);
    for i in 0..64u8 {
        let f = Fragment { obj: 0x01, object_id: [i; 8], index: 0, count: 19, total_len: 7_400, data: Box::new([i; 393]) };
        let e = Envelope::Fragment(f).encode().unwrap();
        s.deliver(1, &e);
    }
    s.setup(0);
    s.wait(MIN);
    s.say(0);
    s.wait(MIN);
    // the parts go after 72 h, and copies of the setup come with A's messages
    for _ in 0..30 {
        s.wait(DAY / 2);
        s.tick();
        s.say(0);
        s.wait(MIN);
    }
    eprintln!("after 15 days: {} of {} not opened", s.lost(1), s.sent[1].len());
    // what was held longer than 72 h is gone; the last message must open
    assert!(s.lost(1) <= 10, "{} of {} lost", s.lost(1), s.sent[1].len());
}
