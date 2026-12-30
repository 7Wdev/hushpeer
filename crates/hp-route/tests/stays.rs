//! M5a (orch, issue #1): a bundle handed over whole (cases L and F) stays with its holder, and the
//! author of a bundle does nothing a relay in its place would not do (HLD §9, origin ambiguity).

use std::collections::BTreeMap;

use hp_crypto::test_rng::TestRng;
use hp_crypto::{postage_mint, tag, SecretBytes, TagKind};
use hp_route::filter::{bloom_test, link_salt};
use hp_route::store::ITEM_SIZE;
use hp_route::{commit_of, Case, Contribution, CopyBack, Input, LinkId, Output, OwnKept, OwnPlace, PersistChange, RouteEvent, RouteParams, Router, TagSource};
use hp_wire::route::{split, Hello, Reassembly, RouteMsg, RoutePart};
use hp_wire::{Bundle, BundleFields, BundleKind, Frame, FrameSize, Payload};
use rand_core::Rng;

const T0: u64 = 1_764_000_000_000;
const MIN: u64 = 60_000;
/// The ack secret of the bundle `x` under test.
const SECRET: [u8; 16] = [9; 16];
/// The device `x` is for.
const TO: u8 = 4;

fn key(i: u8) -> SecretBytes<32> {
    SecretBytes::from_array([i; 32])
}

/// The production rule: one copy back after L only. The rest of the enum is for the simulator.
fn params() -> RouteParams {
    RouteParams::production().with_min_postage(4, 4)
}

fn with(back: CopyBack) -> RouteParams {
    RouteParams::production().with_min_postage(4, 4).with_stays(true, back)
}

fn node(p: RouteParams, i: u8, now: u64) -> Router {
    let mut r = Router::new(p, now);
    r.step(Input::SetSources { own: TagSource { tag_key: key(i), device_id: [i; 16] }, duties: vec![] }, now, &mut TestRng::seeded(u64::from(i)));
    if i == TO {
        // a device listens on its tags of 4 days, its mailboxes for 31: this one for as long as it takes
        r.step(Input::SetExtraTags(vec![tag_of(TO)]), now, &mut TestRng::seeded(u64::from(i)));
    }
    r
}

fn tag_of(i: u8) -> [u8; 8] {
    tag(&key(i), TagKind::Device(&[i; 16]), T0 / 86_400_000)
}

fn bundle(to: [u8; 8], seed: u8, copies: u8, now: u64) -> Bundle {
    urgent(to, seed, copies, 2, now)
}

/// `bundle` with a priority; seed 1 is `x`.
fn urgent(to: [u8; 8], seed: u8, copies: u8, priority: u8, now: u64) -> Bundle {
    lasting(to, seed, copies, priority, 3, now)
}

/// `urgent` with a header that expires `days` after `now` (30 for a bundle with mailbox tags).
fn lasting(to: [u8; 8], seed: u8, copies: u8, priority: u8, days: u32, now: u64) -> Bundle {
    let mut rng = TestRng::seeded(1_000 + u64::from(seed));
    let mut tags = [to; 5];
    for t in &mut tags[1..4] {
        rng.fill_bytes(t);
    }
    tags[4] = if seed == 1 { commit_of(&SECRET) } else { [seed; 8] };
    let mut b = Bundle::new(
        BundleKind::Msg,
        BundleFields { priority, hops_left: 31, copies, expiry: (now / MIN) as u32 + days * 24 * 60, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new([seed; 408])) },
    )
    .unwrap();
    b.set_postage_nonce(postage_mint(b.bundle_id(), 4).unwrap());
    b
}

/// A bundle for nobody here.
fn stranger(seed: u8, now: u64) -> Bundle {
    bundle([0x80 | seed; 8], seed, 8, now)
}

/// Gives `r` the bundle as its author or as a relay that got it over the internet.
fn give(r: &mut Router, author: bool, b: Bundle, now: u64, rng: &mut TestRng) {
    if author {
        r.step(Input::Own { bundle: b, ack_secret: Some(SECRET) }, now, rng);
    } else {
        r.step(Input::OracleBundle { bundle: b }, now, rng);
    }
}

/// How a link carries frames.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    Alive,
    /// Both ends think it is up, and nothing arrives (an internet that went away without a word).
    Dead,
    /// The first frame of end `a` that carries a bundle is lost, and all after it.
    LosesBundles,
}

/// A persisted row: when it was written, the mailbox owner whose bucket it is in, if any, and its blob.
type Row = (u64, Option<[u8; 32]>, Vec<u8>);

/// What the relay store holds: when each row was written, a relay's (mailbox, blob) or what is kept of
/// an own bundle.
#[derive(Clone, Default)]
struct Disk {
    rows: BTreeMap<[u8; 16], Row>,
    own: BTreeMap<[u8; 16], (u64, OwnKept)>,
}

/// Where in a pull a device stops dead.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Stop {
    /// Before the changes are written.
    Before,
    /// After that, before the frames leave.
    Written,
    /// After the frames left.
    After,
}

struct Net {
    r: Vec<Router>,
    rng: Vec<TestRng>,
    /// link: (a, b, way).
    links: BTreeMap<LinkId, (usize, usize, Way)>,
    now: u64,
    /// Every frame router 0 sent: (time, link, plaintext).
    seen: Vec<(u64, LinkId, Vec<u8>)>,
    given: Vec<(usize, LinkId, [u8; 16], Case)>,
    to_session: Vec<(usize, [u8; 16])>,
    /// The relay store of router 0, and as it was before its last transaction. Written before the
    /// frames of a pull leave, as the driver does.
    disk: [Disk; 2],
    /// Router 0 stops at its n-th pull that gives frames.
    stop: Option<(usize, Stop)>,
    pulls: usize,
    /// Whether a device that gets `x` acknowledges it.
    acks: bool,
}

impl Net {
    fn new(r: Vec<Router>, now: u64) -> Self {
        let rng = (0..r.len()).map(|i| TestRng::seeded(500 + i as u64)).collect();
        Self { r, rng, links: BTreeMap::new(), now, seen: vec![], given: vec![], to_session: vec![], disk: Default::default(), stop: None, pulls: 0, acks: false }
    }
    fn up(&mut self, l: LinkId, a: usize, b: usize, way: Way) {
        for i in [a, b] {
            self.r[i].step(Input::LinkUp { link: l, frame: FrameSize::M, link_secret: [l as u8; 32], uplink: false, metered: false }, self.now, &mut self.rng[i]);
        }
        self.links.insert(l, (a, b, way));
    }
    fn down(&mut self, l: LinkId) {
        let (a, b, _) = self.links.remove(&l).unwrap();
        for i in [a, b] {
            self.r[i].step(Input::LinkDown { link: l }, self.now, &mut self.rng[i]);
        }
    }
    /// Runs for `secs`, a second at a time.
    fn run(&mut self, secs: u64) {
        self.steps(secs, 1);
    }
    /// Runs for `n` steps of `secs`.
    fn steps(&mut self, n: u64, secs: u64) {
        for _ in 0..n {
            self.now += secs * 1_000;
            for i in 0..self.r.len() {
                self.r[i].step(Input::Tick, self.now, &mut self.rng[i]);
            }
            self.write();
            let links: Vec<(LinkId, usize, usize)> = self.links.iter().map(|(l, (a, b, _))| (*l, *a, *b)).collect();
            loop {
                let mut any = false;
                for &(l, a, b) in &links {
                    any |= self.pull(l, a, b);
                    any |= self.pull(l, b, a);
                }
                if !any {
                    break;
                }
            }
        }
    }
    /// The driver's transaction on router 0's relay store.
    fn write(&mut self) {
        let changes = self.r[0].persist_changes();
        if changes.is_empty() {
            return;
        }
        self.disk[1] = self.disk[0].clone();
        let d = &mut self.disk[0];
        for c in changes {
            match c {
                PersistChange::Put { id, mailbox, blob, .. } => drop(d.rows.insert(id, (self.now, mailbox, blob))),
                PersistChange::Remove { id, .. } => drop(d.rows.remove(&id)),
                PersistChange::Own { id, kept: Some(k) } => drop(d.own.insert(id, (self.now, k))),
                PersistChange::Own { id, kept: None } => drop(d.own.remove(&id)),
            }
        }
    }
    /// Router 0 stops dead: its links end.
    fn die(&mut self) {
        self.stop = None;
        let links: Vec<(LinkId, usize)> = self.links.iter().filter(|(_, l)| l.0 == 0).map(|(l, x)| (*l, x.1)).collect();
        for (l, to) in links {
            self.links.remove(&l);
            self.r[to].step(Input::LinkDown { link: l }, self.now, &mut self.rng[to]);
        }
    }
    /// Router 0 starts again with `p`, on `disk`, as the driver does: the rows of the relay store and
    /// the own bundles in the order they were written, then the own bundles it knows nothing of.
    fn start_again(&mut self, p: RouteParams, disk: Disk, own: &[Bundle]) {
        let now = self.now;
        let mut r = node(p, 1, now);
        let mut rng = TestRng::seeded(6);
        enum Row {
            Relayed(Option<[u8; 32]>, Vec<u8>),
            Own(Bundle, OwnKept),
        }
        let mut rows: Vec<(u64, [u8; 16], Row)> = disk.rows.iter().map(|(id, (at, m, b))| (*at, *id, Row::Relayed(*m, b.clone()))).collect();
        let mut new = Vec::new();
        for b in own {
            match disk.own.get(b.bundle_id()) {
                Some((at, k)) => rows.push((*at, *b.bundle_id(), Row::Own(b.clone(), *k))),
                None => new.push(b.clone()),
            }
        }
        rows.sort_by_key(|r| (r.0, r.1));
        for (_, _, row) in rows {
            match row {
                Row::Relayed(mailbox, blob) => r.step(Input::Restore { blob, mailbox }, now, &mut rng),
                Row::Own(bundle, k) => r.step(Input::OwnAgain { bundle, ack_secret: Some(SECRET), kept: Some(k) }, now, &mut rng),
            };
        }
        for bundle in new {
            r.step(Input::OwnAgain { bundle, ack_secret: Some(SECRET), kept: None }, now, &mut rng);
        }
        self.disk = [disk.clone(), disk];
        self.r[0] = r;
    }
    fn pull(&mut self, l: LinkId, from: usize, to: usize) -> bool {
        if !self.links.contains_key(&l) {
            return false;
        }
        let mut any = false;
        let outs = self.r[from].step(Input::Pull { link: l, max_frames: 1_000 }, self.now, &mut self.rng[from]);
        let mut stop = None;
        if from == 0 {
            if outs.iter().any(|o| matches!(o, Output::Frame { .. })) {
                self.pulls += 1;
                stop = self.stop.filter(|(n, _)| *n == self.pulls).map(|(_, s)| s);
            }
            if stop == Some(Stop::Before) {
                self.die();
                return false;
            }
            self.write();
            if stop == Some(Stop::Written) {
                self.die();
                return false;
            }
        }
        for o in outs {
            match o {
                Output::Frame { plaintext, .. } => {
                    any = true;
                    if from == 0 {
                        self.seen.push((self.now, l, plaintext.clone()));
                    }
                    let way = self.links[&l].2;
                    let carries = matches!(Frame::decode(FrameSize::M, &plaintext), Ok(Frame::Bundles(..)));
                    if way == Way::LosesBundles && carries && from == self.links[&l].0 {
                        self.links.get_mut(&l).unwrap().2 = Way::Dead;
                        continue;
                    }
                    if way == Way::Dead {
                        continue;
                    }
                    for b in self.r[to].step(Input::Frame { link: l, plaintext }, self.now, &mut self.rng[to]) {
                        if let Output::ToSession { bundle_id, .. } = b {
                            self.to_session.push((to, bundle_id));
                            if self.acks {
                                self.r[to].step(Input::AckProduced { bundle_id, ack_secret: Some(SECRET) }, self.now, &mut self.rng[to]);
                            }
                        }
                    }
                }
                Output::Event(RouteEvent::Transfer { bundle_id, case, .. }) => self.given.push((from, l, bundle_id, case)),
                _ => {}
            }
        }
        if stop.is_some() {
            self.die();
        }
        any
    }
    /// What router 0 gave on link `l`.
    fn gave(&self, l: LinkId) -> Vec<([u8; 16], Case)> {
        self.given.iter().filter(|g| g.0 == 0 && g.1 == l).map(|g| (g.2, g.3)).collect()
    }
    /// Whether each summary router 0 sent on `l` lists `id`.
    fn listed(&self, l: LinkId, id: &[u8; 16]) -> Vec<bool> {
        let mut re = Reassembly::default();
        let salt = link_salt(&[l as u8; 32]);
        let mut v = Vec::new();
        for (_, k, pt) in &self.seen {
            if *k == l
                && let Ok(Frame::Control(body)) = Frame::decode(FrameSize::M, pt)
                && let Ok(Some(RouteMsg::Summary(b))) = re.push(RoutePart::decode(&body).unwrap())
            {
                v.push(bloom_test(&salt, &b, id));
            }
        }
        v
    }
    fn restart(&mut self, i: usize, r: Router) {
        self.r[i] = r;
    }
}

/// The loss of 2026-12-22 (docs/HANDOFF.md, "Messages lost on a LAN"): E gives a message for N to
/// Bob, N's neighbour, by case L. N's internet has died without a word, so Bob spends copies on a
/// dead link, and can give none back: E's summary lists what it gave away. When E and N meet on
/// their LAN, E still has the message.
#[test]
fn a_bundle_a_neighbour_spends_on_a_dead_link_still_reaches_its_recipient() {
    let before = RouteParams::production().with_min_postage(4, 4).with_stays(false, CopyBack::Never);
    let rules = [(before, false), (with(CopyBack::Never), true), (with(CopyBack::L), true), (with(CopyBack::Both), true)];
    for (author, (p, arrives)) in [true, false].into_iter().flat_map(|a| rules.clone().map(|r| (a, r))) {
        let mut t = Net::new(vec![node(p.clone(), 1, T0), node(p.clone(), 2, T0), node(p, TO, T0)], T0);
        t.up(1, 0, 1, Way::Alive);
        t.up(2, 1, 2, Way::Alive);
        t.run(25);
        t.links.get_mut(&2).unwrap().2 = Way::Dead;
        let x = bundle(tag_of(TO), 1, 8, t.now);
        let id = *x.bundle_id();
        let now = t.now;
        give(&mut t.r[0], author, x, now, &mut TestRng::seeded(3));
        // Bob's next summary confirms the hand-over
        t.run(70);
        assert_eq!(t.gave(1), vec![(id, Case::L)], "E gives every copy to Bob, once");
        assert!(t.given.iter().any(|g| g.0 == 1 && g.1 == 2 && g.2 == id), "Bob sends it into the dead link");
        assert!(t.to_session.is_empty());
        t.up(3, 0, 2, Way::Alive);
        t.run(5);
        if !arrives {
            assert!(t.to_session.is_empty() && t.gave(3).is_empty(), "before: E deleted it, and it is lost");
            continue;
        }
        assert_eq!(t.to_session, vec![(2, id)], "author {author}: E gives it to N itself");
        assert_eq!(t.gave(3), vec![(id, Case::D)]);
    }
}

/// What the neighbours of router 0 see of it, and what it did with `x`, from its first hand-over.
struct Told {
    /// When the frames compared begin.
    since: usize,
    seen: Vec<(u64, LinkId, Vec<u8>)>,
    given: Vec<(usize, LinkId, [u8; 16], Case)>,
    held: Vec<bool>,
}

impl Told {
    /// Each hand-over as link, first byte of the id, case.
    fn brief(&self) -> Vec<(LinkId, u8, Case)> {
        self.given.iter().map(|g| (g.1, g.2[0], g.3)).collect()
    }
}

/// One holder of `x`, its author or a relay, under a neighbour that tries everything to tell:
/// - C takes `x` whole, by L (it is a neighbour of the recipient) or by F (it met the recipient a
///   moment ago), on a link that ends early (`first`), then on one that lasts;
/// - then a stranger looks at what is offered and listed;
/// - a spy claims the recipient's tags on a link, drops what it gets and comes back, also while the
///   holder is paused;
/// - all again after 7 h, more than `SUMMARY_RELEASED_S`;
/// - with `fill`, the relay store (6 bundles) then overflows, one bundle at a time;
/// - last, the recipient acknowledges `x`.
fn told(author: bool, case: Case, back: CopyBack, first: Way, fill: bool) -> Told {
    let quota = if fill { 6 * ITEM_SIZE } else { 200 << 20 };
    let p = with(back).with_quotas(50 << 20, quota, 100 << 20, 1 << 30);
    let fresh = |i: u8, now: u64| node(params(), i, now);
    let mut t = Net::new(vec![node(p, 1, T0), fresh(2, T0), fresh(TO, T0), fresh(5, T0)], T0);
    // F takes a bundle's last copy, L all of them
    let x = bundle(tag_of(TO), 1, if case == Case::F { 1 } else { 8 }, T0);
    let id = *x.bundle_id();
    give(&mut t.r[0], author, x, T0, &mut TestRng::seeded(3));
    // others' bundles beside it. Until its hand-over an own bundle may go ahead of them (ALGORITHMS
    // §4.3, the own queue; M4-net §14.1 "Not closed"): by L it goes first in any case (its class),
    // by F last, so there they come once `x` has gone
    let others = |t: &mut Net| {
        for s in 2..4u8 {
            let now = t.now;
            t.r[0].step(Input::OracleBundle { bundle: stranger(s, T0) }, now, &mut TestRng::seeded(4));
        }
    };
    if case != Case::F {
        others(&mut t);
    }
    t.up(9, 1, 2, Way::Alive);
    t.run(30);
    if case == Case::F {
        t.down(9);
    }
    let mut held = Vec::new();
    // the link that ends early
    t.up(10, 0, 1, first);
    t.run(3);
    t.down(10);
    assert_eq!(t.gave(10).iter().filter(|g| g.0 == id).map(|g| g.1).collect::<Vec<_>>(), vec![case], "{:?}", t.gave(10));
    if case == Case::F {
        others(&mut t);
    }
    held.push(t.r[0].holds(&id));
    // an author no longer looks for the recipient
    held.push(t.r[0].own_unlinked_tags().is_empty());
    // more to carry, some of it for the same device and more urgent: the order `x` goes in counts
    for (s, prio) in [(5u8, 0), (6, 2), (7, 3)] {
        let now = t.now;
        t.r[0].step(Input::OracleBundle { bundle: urgent(tag_of(TO), s, 8, prio, now) }, now, &mut TestRng::seeded(4));
    }
    // the next one lasts long enough for C's summary
    t.run(20);
    t.up(11, 0, 1, Way::Alive);
    t.run(70);
    held.push(t.r[0].holds(&id));
    t.down(11);
    for (round, wait) in [(0u64, 1), (1, 7 * 60)] {
        t.steps(wait, 60);
        let l = 20 + round * 10;
        t.up(l, 0, 3, Way::Alive);
        t.run(65);
        t.down(l);
        // the spy, three times, forgetting in between; the first time the holder is paused
        for k in 1..4 {
            let now = t.now;
            let c = if k == 1 { Contribution::Paused } else { Contribution::Full };
            t.r[0].step(Input::SetContribution(c), now, &mut TestRng::seeded(4));
            t.restart(2, fresh(TO, now));
            t.up(l + k, 0, 2, Way::Alive);
            t.run(35);
            t.down(l + k);
        }
        held.push(t.r[0].holds(&id));
    }
    if fill {
        for s in 10..20u8 {
            let now = t.now;
            t.r[0].step(Input::OracleBundle { bundle: stranger(s, now) }, now, &mut TestRng::seeded(5));
            held.push(t.r[0].holds(&id));
            let l = 100 + 2 * u64::from(s);
            for (l, i) in [(l, 3), (l + 1, 2)] {
                let now = t.now;
                t.restart(i, fresh(if i == 2 { TO } else { 5 }, now));
                t.up(l, 0, i, Way::Alive);
                t.run(3);
                t.down(l);
            }
        }
    }
    // C hands the ack on (it takes one only for a bundle it holds, and F's may have been lost)
    let copy = bundle(tag_of(TO), 1, 1, T0);
    t.r[1].step(Input::OracleBundle { bundle: copy }, t.now, &mut TestRng::seeded(6));
    t.r[1].step(Input::OracleAck { ack_secret: SECRET }, t.now, &mut TestRng::seeded(6));
    t.up(90, 0, 1, Way::Alive);
    t.run(35);
    t.down(90);
    held.push(t.r[0].holds(&id));
    t.up(91, 0, 3, Way::Alive);
    t.run(35);
    Told { since: 0, seen: t.seen, given: t.given.into_iter().filter(|g| g.0 == 0).collect(), held }
}

fn what(pt: &[u8]) -> String {
    match Frame::decode(FrameSize::M, pt) {
        Ok(Frame::Control(b)) => RoutePart::decode(&b).map_or("a bad part".into(), |p| format!("message type {} (part {} of {}, {} B)", p.msg_type, p.part, p.parts, p.data.len())),
        Ok(Frame::Bundles(..)) => "bundles".into(),
        _ => "another frame".into(),
    }
}

/// Compares, frame for frame, what the neighbours of an author and of a relay see.
fn alike(name: &str, a: &Told, r: &Told) {
    assert_eq!(a.held, r.held, "{name}");
    assert!(a.given == r.given, "{name}: {:?} against {:?}", a.brief(), r.brief());
    for (x, y) in a.seen.iter().skip(a.since).zip(r.seen.iter().skip(r.since)) {
        assert!(x == y, "{name}: at {} s on link {}: {} against {} s on link {}: {}", (x.0 - T0) / 1000, x.1, what(&x.2), (y.0 - T0) / 1000, y.1, what(&y.2));
    }
    assert_eq!(a.seen.len() - a.since, r.seen.len() - r.since, "{name}");
}

/// Frame for frame, the same: every hello, summary, offer and bundle, at the same time. By L and
/// by F, with the production rule (one copy back after L only) and with the simulator's others.
#[test]
fn an_author_does_nothing_a_relay_in_its_place_would_not_do() {
    std::thread::scope(|sc| {
        for case in [Case::L, Case::F] {
            for first in [Way::Alive, Way::LosesBundles] {
                for (back, fill) in [(CopyBack::L, false), (CopyBack::L, true), (CopyBack::Both, true), (CopyBack::Never, true)] {
                    sc.spawn(move || {
                        let name = format!("{case:?}, copy back {back:?}, fill {fill}");
                        let (a, r) = (told(true, case, back, first, fill), told(false, case, back, first, fill));
                        alike(&name, &a, &r);
                        // and it does stay, for the recipient alone, until the store needs its place or its ack
                        assert!(a.held[..5].iter().all(|h| *h), "{name}: {:?}", a.held);
                        assert_eq!(a.held.last(), Some(&false), "its ack ends it");
                        // F's copy is not given back in production: C had it, or it is lost
                        let again = a.given.iter().filter(|g| g.1 == 11 && g.2 == *bundle(tag_of(TO), 1, 1, T0).bundle_id()).count();
                        let lost = first == Way::LosesBundles;
                        let back = back == CopyBack::Both || (back == CopyBack::L && case == Case::L);
                        assert_eq!(again, usize::from(lost && back), "{name}");
                    });
                }
            }
        }
    });
}

/// The parts of the rule: kept with 0 copies and listed for longer than 6 h, straight to the
/// recipient only, one copy back when the link ends before the hand-over was confirmed.
#[test]
fn a_bundle_handed_over_whole_stays_for_its_recipient() {
    for author in [true, false] {
        for first in [Way::Alive, Way::LosesBundles] {
            let mut t = Net::new(vec![node(params(), 1, T0), node(params(), 2, T0), node(params(), TO, T0), node(params(), 5, T0)], T0);
            let x = bundle(tag_of(TO), 1, 8, T0);
            let id = *x.bundle_id();
            give(&mut t.r[0], author, x, T0, &mut TestRng::seeded(3));
            t.up(9, 1, 2, Way::Alive);
            t.run(25);
            let copies = |t: &Net| t.r[0].stores().held.get(&id).map(|h| h.copies);
            t.up(10, 0, 1, first);
            t.run(3);
            assert_eq!((t.gave(10), copies(&t)), (vec![(id, Case::L)], Some(0)));
            t.down(10);
            assert_eq!(copies(&t), Some(1), "not confirmed: one copy is back");
            // confirmed: C had it already, or takes this one
            t.up(11, 0, 1, Way::Alive);
            t.run(70);
            assert_eq!(t.gave(11).len(), usize::from(first == Way::LosesBundles));
            if first == Way::LosesBundles {
                t.down(11);
                assert_eq!(copies(&t), Some(0), "confirmed: nothing comes back");
                t.steps(7 * 60, 60);
                t.up(12, 0, 3, Way::Alive);
                t.run(40);
                assert!(t.gave(12).is_empty(), "no carrier gets it: {:?}", t.gave(12));
                assert!(t.listed(12, &id).iter().all(|l| *l) && !t.listed(12, &id).is_empty(), "listed as long as it is held");
            }
            // C never saw N's ack; N gets it from the holder
            t.to_session.clear();
            let now = t.now;
            t.restart(2, node(params(), TO, now));
            t.acks = true;
            t.up(13, 0, 2, Way::Alive);
            t.run(40);
            assert_eq!(t.gave(13), vec![(id, Case::D)]);
            assert_eq!(t.to_session, vec![(2, id)]);
        }
    }
}

/// A peer that names the bundle as refused does not have it: every copy is back at once, and goes
/// again as before.
#[test]
fn copies_a_peer_refused_come_back_whole() {
    for author in [true, false] {
        let mut t = Net::new(vec![node(params(), 1, T0), node(params(), 2, T0), node(params(), TO, T0)], T0);
        let x = bundle(tag_of(TO), 1, 8, T0);
        let id = *x.bundle_id();
        give(&mut t.r[0], author, x, T0, &mut TestRng::seeded(3));
        t.up(9, 1, 2, Way::Alive);
        t.run(25);
        t.up(10, 0, 1, Way::Alive);
        while t.gave(10).is_empty() {
            t.run(1);
        }
        assert_eq!(t.r[0].stores().held[&id].copies, 0);
        refuse(&mut t, 10, id);
        assert_eq!(t.r[0].stores().held[&id].copies, 8, "author {author}");
    }
}

/// A dropped own bundle does not come back with a refusal of its last copies.
#[test]
fn a_dropped_own_bundle_does_not_come_back_when_refused() {
    for stays in [false, true] {
        let p = RouteParams::production().with_min_postage(4, 4).with_stays(stays, CopyBack::Both);
        let mut t = Net::new(vec![node(p.clone(), 1, T0), node(p.clone(), 2, T0), node(p, TO, T0)], T0);
        let x = bundle(tag_of(TO), 1, 8, T0);
        let id = *x.bundle_id();
        give(&mut t.r[0], true, x, T0, &mut TestRng::seeded(3));
        t.up(9, 1, 2, Way::Alive);
        t.run(25);
        t.up(10, 0, 1, Way::Alive);
        while t.gave(10).is_empty() {
            t.run(1);
        }
        let now = t.now;
        t.r[0].step(Input::DropOwn(vec![id]), now, &mut TestRng::seeded(7));
        refuse(&mut t, 10, id);
        assert!(!t.r[0].holds(&id), "stays {stays}");
    }
}

/// Router 1 names `id` to router 0 as refused.
fn refuse(t: &mut Net, l: LinkId, id: [u8; 16]) {
    for p in split(&RouteMsg::Refused(vec![id]), seq_of(t, l), FrameSize::M.cap()).unwrap() {
        let plaintext = Frame::Control(p.encode().unwrap()).encode(FrameSize::M).unwrap();
        let now = t.now;
        t.r[0].step(Input::Frame { link: l, plaintext }, now, &mut TestRng::seeded(7));
    }
}

/// The next route message number of router 1 on `l`.
fn seq_of(t: &mut Net, l: LinkId) -> u16 {
    // a message of its own, thrown away, tells it
    let now = t.now + 30_000;
    t.r[1].step(Input::Tick, now, &mut TestRng::seeded(8));
    for o in t.r[1].step(Input::Pull { link: l, max_frames: 100 }, now, &mut TestRng::seeded(8)) {
        if let Output::Frame { plaintext, .. } = o
            && let Ok(Frame::Control(body)) = Frame::decode(FrameSize::M, &plaintext)
        {
            return RoutePart::decode(&body).unwrap().msg_seq;
        }
    }
    panic!("router 1 has nothing to say");
}

/// A holder with `x` (all copies handed over and confirmed) among bundles it still has copies of.
fn holder(p: RouteParams, author: bool, others: &[Bundle]) -> (Net, [u8; 16]) {
    let mut t = Net::new(vec![node(p, 1, T0), node(params(), 2, T0), node(params(), TO, T0)], T0);
    let x = bundle(tag_of(TO), 1, 8, T0);
    let id = *x.bundle_id();
    give(&mut t.r[0], author, x, T0, &mut TestRng::seeded(3));
    t.up(9, 1, 2, Way::Alive);
    t.run(25);
    t.up(10, 0, 1, Way::Alive);
    t.run(70);
    t.down(10);
    assert_eq!(t.r[0].stores().held[&id].copies, 0);
    for b in others {
        let now = t.now;
        t.r[0].step(Input::OracleBundle { bundle: b.clone() }, now, &mut TestRng::seeded(5));
    }
    (t, id)
}

/// A bundle without a copy is the first a full store drops, whatever its priority and postage,
/// and it counts as free store in `Hello`.
#[test]
fn a_bundle_without_a_copy_is_evicted_before_any_with_copies() {
    let p = params().with_quotas(50 << 20, 4 * ITEM_SIZE, 100 << 20, 1 << 30);
    for author in [true, false] {
        // symbol bundles are the lowest of all otherwise
        let others: Vec<Bundle> = (10..13u8).map(|s| symbol(s, T0)).collect();
        let (mut t, id) = holder(p.clone(), author, &others);
        assert!(t.r[0].holds(&id) && others.iter().all(|b| t.r[0].holds(b.bundle_id())));
        let more = symbol(13, T0);
        let now = t.now;
        let out = t.r[0].step(Input::OracleBundle { bundle: more.clone() }, now, &mut TestRng::seeded(5));
        assert!(!t.r[0].holds(&id), "author {author}: it goes first");
        assert!(out.iter().any(|o| matches!(o, Output::Event(RouteEvent::Evicted { bundle_id }) if *bundle_id == id)));
        assert!(others.iter().chain([&more]).all(|b| t.r[0].holds(b.bundle_id())));
        // still listed, as a bundle given away was before: nobody brings it back at once
        t.up(12, 0, 1, Way::Alive);
        t.run(2);
        assert_eq!(t.listed(12, &id), vec![true]);
    }
}

fn symbol(seed: u8, now: u64) -> Bundle {
    let p = hp_wire::SymbolPayload { object_id: [seed; 16], symbol_index: 0, symbol: [seed; 320], mac: [seed; 12] };
    let mut b = Bundle::new(
        BundleKind::Symbol,
        BundleFields { priority: 7, hops_left: 31, copies: 1, expiry: (now / MIN) as u32 + 72 * 60, postage_nonce: [0; 8], tags: [[seed; 8]; 5], payload: Payload::Symbol(Box::new(p)) },
    )
    .unwrap();
    b.set_postage_nonce(postage_mint(b.bundle_id(), 4).unwrap());
    b
}

/// The `Hello`s router 0 sent on `l`.
fn hellos(t: &Net, l: LinkId) -> Vec<Hello> {
    let mut re = Reassembly::default();
    t.seen
        .iter()
        .filter(|s| s.1 == l)
        .filter_map(|(_, _, pt)| match Frame::decode(FrameSize::M, pt) {
            Ok(Frame::Control(body)) => match re.push(RoutePart::decode(&body).unwrap()) {
                Ok(Some(RouteMsg::Hello(h))) => Some(h),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// `Hello` is the same for every device whose relay store has room, whatever it holds: a number
/// that follows the store would tell a neighbour which device it meets again under a new link
/// identity. Only a full store and a paused device say something else, and both say the same.
#[test]
fn hello_does_not_tell_one_device_from_another() {
    let p = params().with_quotas(50 << 20, 100 * ITEM_SIZE, 100 << 20, 1 << 30);
    let say = |own: u8, relayed: u8, paused: bool| {
        let mut t = Net::new(vec![node(p.clone(), 1, T0), node(params(), 2, T0)], T0);
        let mut rng = TestRng::seeded(3);
        for (n, author) in [(own, true), (relayed, false)] {
            for s in 0..n {
                give(&mut t.r[0], author, stranger(s + if author { 0 } else { 20 }, T0), T0, &mut rng);
            }
        }
        if paused {
            t.r[0].step(Input::SetContribution(Contribution::Paused), T0, &mut rng);
        }
        t.up(9, 0, 1, Way::Alive);
        t.run(1);
        let h = hellos(&t, 9);
        assert_eq!(h.len(), 1);
        h[0].clone()
    };
    let empty = say(0, 0, false);
    for (own, relayed) in [(1, 0), (0, 1), (15, 0), (0, 15), (7, 60), (0, 99)] {
        assert_eq!(say(own, relayed, false), empty, "{own} own and {relayed} relayed bundles");
    }
    let full = say(0, 100, false);
    assert_ne!(full, empty);
    assert_eq!(say(0, 0, true), full);
    assert_eq!(say(15, 3, true), full);
}

/// A full store of bundles without copies still has room, and says so: a peer that reads "no free
/// store" offers it nothing to carry.
#[test]
fn a_store_full_of_bundles_without_copies_announces_room() {
    let p = params().with_quotas(50 << 20, ITEM_SIZE, 100 << 20, 1 << 30);
    for author in [true, false] {
        let (mut t, id) = holder(p.clone(), author, &[]);
        assert!(t.r[0].holds(&id));
        t.up(12, 0, 1, Way::Alive);
        t.run(1);
        let hello = hellos(&t, 12).pop().unwrap();
        assert_ne!(hello.store_free_kib, 0, "author {author}");
    }
}

/// A disk that is full (M1a §2.9): what is carried makes room in the order of any full store, so a
/// bundle handed over whole goes whether it is an own one or a relay's, and an own one with copies
/// stays. With the lower cap the store says that it is full, and takes a bundle only for a lower one.
#[test]
fn what_makes_room_on_a_full_disk_tells_no_author_from_a_relay() {
    for author in [true, false] {
        let others: Vec<Bundle> = (10..13u8).map(|s| stranger(s, T0)).chain([symbol(13, T0)]).collect();
        let (mut t, id) = holder(params(), author, &others);
        let (now, mut rng) = (t.now, TestRng::seeded(5));
        let own = stranger(20, now);
        t.r[0].step(Input::Own { bundle: own.clone(), ack_secret: None }, now, &mut rng);
        t.r[0].set_relay_cap(3 * ITEM_SIZE);
        assert!(t.r[0].holds(&id) && others.iter().all(|b| t.r[0].holds(b.bundle_id())), "the cap alone drops nothing");
        t.r[0].trim_relay(3 * ITEM_SIZE);
        let held = |t: &Net| others.iter().map(|b| t.r[0].holds(b.bundle_id())).collect::<Vec<_>>();
        assert!(!t.r[0].holds(&id), "author {author}: without a copy it goes first");
        assert_eq!(held(&t), [true, true, true, false], "then the symbol");
        assert!(t.r[0].holds(own.bundle_id()));
        // the store is full, one below another cap too: nothing lower comes in, and one for one
        for cap in [3, 1] {
            t.r[0].set_relay_cap(cap * ITEM_SIZE);
            let before = held(&t);
            t.r[0].step(Input::OracleBundle { bundle: symbol(30 + cap as u8, now) }, now, &mut rng);
            assert_eq!(held(&t), before);
            assert_eq!(t.r[0].stores().relay_bytes(), 3 * ITEM_SIZE);
            t.r[0].step(Input::OracleBundle { bundle: urgent([7; 8], 40 + cap as u8, 8, 0, now) }, now, &mut rng);
            assert_eq!(t.r[0].stores().relay_bytes(), 3 * ITEM_SIZE, "one for one");
        }
        assert_eq!(held(&t).iter().filter(|h| **h).count(), 1);
        t.up(12, 0, 1, Way::Alive);
        t.run(1);
        assert_eq!(hellos(&t, 12).pop().unwrap().store_free_kib, 0);
    }
}

/// An own store full of bundles handed over takes a new own bundle, and the oldest of them goes.
#[test]
fn an_own_bundle_without_a_copy_makes_room_for_a_new_one() {
    let p = params().with_quotas(2 * ITEM_SIZE, 200 << 20, 100 << 20, 1 << 30);
    let (mut t, id) = holder(p, true, &[]);
    let now = t.now;
    let new: Vec<Bundle> = (20..23u8).map(|s| stranger(s, now)).collect();
    for b in &new {
        t.r[0].step(Input::Own { bundle: b.clone(), ack_secret: None }, now, &mut TestRng::seeded(5));
    }
    let held: Vec<bool> = new.iter().map(|b| t.r[0].holds(b.bundle_id())).collect();
    assert!(!t.r[0].holds(&id));
    assert_eq!(held, vec![true, true, false], "one with copies is never dropped");
}

/// The relay store on disk: a relay's bundle without a copy comes back as it was; a hand-over the
/// peer had not confirmed counts as one whose link ended, as it did. An own bundle is never there
/// (the outbox has it).
#[test]
fn bundles_without_copies_survive_a_restart_as_they_were() {
    for confirmed in [true, false] {
        for author in [true, false] {
            let mut t = Net::new(vec![node(params(), 1, T0), node(params(), 2, T0), node(params(), TO, T0), node(params(), 5, T0)], T0);
            let x = bundle(tag_of(TO), 1, 8, T0);
            let id = *x.bundle_id();
            give(&mut t.r[0], author, x.clone(), T0, &mut TestRng::seeded(3));
            t.up(9, 1, 2, Way::Alive);
            t.run(25);
            t.up(10, 0, 1, Way::Alive);
            t.run(if confirmed { 70 } else { 3 });
            assert_eq!(t.r[0].stores().held[&id].copies, 0);
            assert!(!t.r[0].persist_pending());
            let disk = t.disk[0].clone();
            assert_eq!((disk.rows.len(), disk.own.len()), if author { (0, 1) } else { (1, 0) });
            let now = t.now;
            t.start_again(params(), disk, if author { std::slice::from_ref(&x) } else { &[] });
            let r = t.r.remove(0);
            assert!(!r.persist_pending(), "nothing to write again");
            assert_eq!(r.stores().held[&id].copies, u8::from(!confirmed));
            let mut t = Net::new(vec![r, node(params(), 5, now), node(params(), TO, now)], now);
            t.up(11, 0, 1, Way::Alive);
            t.run(5);
            assert!(t.gave(11).is_empty() && t.listed(11, &id) == vec![true]);
            t.up(12, 0, 2, Way::Alive);
            t.run(5);
            assert_eq!(t.gave(12), vec![(id, Case::D)]);
        }
    }
}

/// A holder of `x` that stops dead at one step of its hand-over and starts again, then once more an
/// hour later: what its neighbours see. `behind`: the relay store has lost its last transaction, as
/// it may in a power cut. The second value: how many steps there are.
fn told_over_a_stop(author: bool, case: Case, stop: Option<(usize, Stop)>, behind: bool, fill: bool) -> (Told, usize) {
    let p = || params().with_quotas(50 << 20, if fill { 6 * ITEM_SIZE } else { 200 << 20 }, 100 << 20, 1 << 30);
    let fresh = |i: u8, now: u64| node(params(), i, now);
    let mut t = Net::new(vec![node(p(), 1, T0), fresh(2, T0), fresh(TO, T0), fresh(5, T0)], T0);
    let x = bundle(tag_of(TO), 1, if case == Case::F { 1 } else { 8 }, T0);
    let id = *x.bundle_id();
    let own = if author { vec![x.clone()] } else { vec![] };
    give(&mut t.r[0], author, x, T0, &mut TestRng::seeded(3));
    // until its hand-over an own bundle goes ahead of others' of its class (ALGORITHMS §4.3), so
    // there are others beside it only by L, whose class is its own. With a transaction lost,
    // both have forgotten the hand-over, and an author's bundle goes ahead of relayed ones until its
    // hand-over (M4 §14.1, "Not closed by it")
    if case == Case::L && !behind {
        for s in 2..4u8 {
            t.r[0].step(Input::OracleBundle { bundle: stranger(s, T0) }, T0, &mut TestRng::seeded(4));
        }
    }
    if case != Case::R {
        t.up(9, 1, 2, Way::Alive);
    }
    t.run(30);
    if case == Case::F {
        t.down(9);
    }
    // the hand-over; what was written before it is safe
    t.disk[1] = t.disk[0].clone();
    t.pulls = 0;
    t.stop = stop;
    t.up(10, 0, 1, Way::Alive);
    t.run(40);
    t.stop = None;
    let steps = t.pulls;
    if t.links.contains_key(&10) {
        t.down(10);
    }
    let mut held = Vec::new();
    for round in 0..2u64 {
        let disk = t.disk[usize::from(behind && round == 0)].clone();
        t.start_again(p(), disk, &own);
        t.run(3);
        held.push(t.r[0].holds(&id));
        // C again, a stranger, a neighbour of the recipient, the recipient itself
        let now = t.now;
        t.restart(3, fresh(5, now));
        let l = 20 + round * 10;
        for (k, i) in [(0, 1), (1, 3), (2, 2)] {
            t.up(l + k, 0, i, Way::Alive);
            t.run(40);
            t.down(l + k);
        }
        let now = t.now;
        t.restart(1, fresh(2, now));
        t.restart(2, fresh(TO, now));
        t.up(l + 4, 1, 2, Way::Alive);
        t.run(25);
        t.up(l + 5, 0, 1, Way::Alive);
        t.run(40);
        t.down(l + 5);
        t.links.remove(&(l + 4));
        if fill {
            for s in 10..18u8 {
                let now = t.now;
                t.r[0].step(Input::OracleBundle { bundle: stranger(s + 10 * round as u8, now) }, now, &mut TestRng::seeded(5));
                t.run(3);
            }
            held.push(t.r[0].holds(&id));
        }
        t.steps(60, 60);
    }
    t.up(90, 0, 3, Way::Alive);
    t.run(35);
    (Told { since: 0, seen: t.seen, given: t.given.into_iter().filter(|g| g.0 == 0).collect(), held }, steps)
}

/// HLD §9 over a restart (orch, 2026-12-23): stopped at any step of a hand-over, before its rows are
/// written, after that or after the frames left, and started again, an author does what a relay does
/// that stopped there. Also when the relay store lost its last transaction.
#[test]
fn an_author_that_stops_at_any_step_comes_back_as_a_relay_does() {
    std::thread::scope(|sc| {
        for case in [Case::L, Case::R, Case::F] {
            for fill in [false, true] {
                sc.spawn(move || {
                    let (_, steps) = told_over_a_stop(false, case, None, false, fill);
                    assert!(steps >= 3, "{steps}");
                    let mut gave = 0;
                    for n in 1..=steps + 1 {
                        for stop in [Stop::Before, Stop::Written, Stop::After] {
                            for behind in [false, true] {
                                let name = format!("{case:?}, fill {fill}, stop {stop:?} at step {n} of {steps}, behind {behind}");
                                let tell = |author| told_over_a_stop(author, case, Some((n, stop)), behind, fill).0;
                                let (a, r) = (tell(true), tell(false));
                                gave += a.given.iter().filter(|g| g.1 == 10).count();
                                alike(&name, &a, &r);
                            }
                        }
                    }
                    assert!(gave > 0);
                });
            }
        }
    });
}

// ---------------------------------------------------------------------------------------------
// An author's own 72 h (orch, 2026-12-23; M5a §5.3): a relay drops its copy 72 h after it arrived,
// so 72 h after its author first gave a bundle to a stranger the author shows no more of it than
// that relay would, and still gives it to its recipient or a mailbox of it.

const H: u64 = 60 * MIN;

/// `x` with a header of 30 days.
fn long_x(copies: u8) -> Bundle {
    lasting(tag_of(TO), 1, copies, 2, 30, T0)
}

/// One holder of a 30-day `x`, its author or a relay, that gave it on by `case` half a minute in, up
/// to and past its 72 h. From `Told::since` on, `x` is the only thing that can differ, and:
/// - strangers look in the last hour and right after;
/// - at `at_end`, a link that is up when the 72 h end, to a stranger or to a neighbour of the
///   recipient, goes on for minutes;
/// - `back`: a relay that got `x` later gives it to the holder, which carries it as anyone would
///   (it lists it, hands it on, keeps it over 6 h) for 72 h more;
/// - `ack`: its ack goes round.
fn told_past_72_h(author: bool, case: Case, back: bool, ack: bool) -> Told {
    // 8 relayed bundles at most, so that the free store in `Hello` tells what is dropped
    let p = params().with_quotas(50 << 20, 8 * ITEM_SIZE, 100 << 20, 1 << 30);
    let fresh = |i: u8, now: u64| node(params(), i, now);
    let mut t = Net::new(vec![node(p, 1, T0), fresh(2, T0), fresh(TO, T0), fresh(5, T0)], T0);
    let x = long_x(if case == Case::F { 1 } else { 8 });
    let id = *x.bundle_id();
    give(&mut t.r[0], author, x, T0, &mut TestRng::seeded(3));
    if case != Case::R {
        t.up(9, 1, 2, Way::Alive);
        t.run(30);
    } else {
        t.run(30);
    }
    if case == Case::F {
        t.down(9);
    }
    t.up(10, 0, 1, Way::Alive);
    t.run(20);
    assert_eq!(t.gave(10), vec![(id, case)]);
    t.run(50);
    t.down(10);
    if case != Case::F {
        t.links.remove(&9);
    }
    let mut held = vec![t.r[0].holds(&id)];
    t.steps(71 * 6, 10 * 60);
    let since = t.seen.len();
    // C's own copy went with its 72 h; it forgets what it listed
    let look = |t: &mut Net, l: LinkId, i: usize, who: u8, secs: u64| {
        let now = t.now;
        t.restart(i, fresh(who, now));
        t.up(l, 0, i, Way::Alive);
        t.run(secs);
        t.down(l);
    };
    look(&mut t, 30, 3, 5, 35);
    held.push(t.listed(30, &id)[0]);
    // the 72 h end with a stranger here, and a neighbour of the recipient
    t.steps((T0 + 72 * H - t.now) / MIN - 3, 60);
    let now = t.now;
    t.restart(3, fresh(5, now));
    t.restart(1, fresh(2, now));
    t.restart(2, fresh(TO, now));
    t.up(31, 0, 3, Way::Alive);
    t.up(32, 0, 1, Way::Alive);
    t.up(33, 1, 2, Way::Alive);
    t.run(5 * 60);
    held.push(t.r[0].holds(&id));
    held.push(*t.listed(31, &id).last().unwrap());
    for l in [31, 32, 33] {
        t.down(l);
    }
    look(&mut t, 34, 3, 5, 35);
    held.push(t.listed(34, &id).iter().any(|l| *l));
    if back {
        t.steps(7 * 6, 10 * 60);
        // a relay that got `x` on the third day sprays it to the holder
        let now = t.now;
        let mut b = long_x(4);
        b.set_hops_left(20);
        t.restart(3, fresh(5, now));
        t.r[3].step(Input::OracleBundle { bundle: b }, now, &mut TestRng::seeded(4));
        t.run(3);
        t.up(35, 0, 3, Way::Alive);
        t.run(65);
        t.down(35);
        held.push(t.r[0].holds(&id));
        look(&mut t, 36, 1, 2, 65);
        t.steps(7 * 6, 10 * 60);
        look(&mut t, 37, 3, 5, 65);
        // the recipient too: it gets it from any holder now
        look(&mut t, 38, 2, TO, 35);
        t.steps(72 * 6, 10 * 60);
        held.push(t.r[0].holds(&id));
        look(&mut t, 39, 3, 5, 35);
    }
    if ack {
        let now = t.now;
        t.restart(1, fresh(2, now));
        t.r[1].step(Input::OracleBundle { bundle: long_x(1) }, now, &mut TestRng::seeded(6));
        t.r[1].step(Input::OracleAck { ack_secret: SECRET }, now, &mut TestRng::seeded(6));
        t.up(40, 0, 1, Way::Alive);
        t.run(35);
        t.down(40);
        look(&mut t, 41, 3, 5, 35);
    }
    Told { since, seen: t.seen, given: t.given.into_iter().filter(|g| g.0 == 0).collect(), held }
}

/// Past the 72 h too, frame for frame the same, with a header of 30 days: handed over by L, by F, or
/// half of it by R; given back by another relay, and acknowledged.
#[test]
fn past_72_h_an_author_shows_no_more_than_a_relay_whose_72_h_ended() {
    std::thread::scope(|sc| {
        for case in [Case::L, Case::F, Case::R] {
            for (back, ack) in [(false, true), (true, false), (true, true)] {
                sc.spawn(move || {
                    let name = format!("{case:?}, back {back}, ack {ack}");
                    let (a, r) = (told_past_72_h(true, case, back, ack), told_past_72_h(false, case, back, ack));
                    alike(&name, &a, &r);
                    // R's last copies went to C, by L, minutes before the end: a relay lists a bundle for
                    // 6 h after it gave it away, and so does the author
                    let late = case == Case::R;
                    assert_eq!(a.held[..5], [true, true, false, late, late], "{name}: listed for 72 h, and no longer");
                    if back {
                        assert_eq!(a.held[5..], [true, false], "{name}: carried again, for 72 h");
                    }
                });
            }
        }
    });
}

/// What the author still does after its 72 h: it gives the bundle to its recipient, on a link that
/// was there or a new one, until the ack or the header's end. Nobody else gets it or hears of it,
/// and a paused author gives it to nobody.
#[test]
fn past_72_h_the_author_still_gives_it_to_its_recipient() {
    for case in [Case::L, Case::R] {
        let mut t = Net::new(vec![node(params(), 1, T0), node(params(), 2, T0), node(params(), TO, T0)], T0);
        let x = long_x(8);
        let id = *x.bundle_id();
        t.r[0].step(Input::Own { bundle: x, ack_secret: Some(SECRET) }, T0, &mut TestRng::seeded(3));
        if case == Case::L {
            t.up(9, 1, 2, Way::Alive);
        }
        t.run(25);
        t.up(10, 0, 1, Way::Alive);
        t.run(70);
        t.down(10);
        assert_eq!(t.gave(10), vec![(id, case)]);
        if case == Case::L {
            t.down(9);
        }
        t.steps(20 * 24, 60 * 60);
        assert!(!t.r[0].holds(&id) && t.r[0].keeps_for_recipient(&id));
        assert!(t.r[0].own_unlinked_tags().is_empty(), "nor does it look for the recipient");
        let visit = |t: &mut Net, l: LinkId, i: usize, who: u8| {
            let now = t.now;
            t.restart(i, node(params(), who, now));
            t.up(l, 0, i, Way::Alive);
            t.run(40);
        };
        visit(&mut t, 11, 1, 5);
        assert!(t.gave(11).is_empty() && t.listed(11, &id) == vec![false; 2], "{:?} {:?}", t.gave(11), t.listed(11, &id));
        t.to_session.clear();
        for (l, c, n) in [(12, Contribution::Paused, 0), (13, Contribution::Full, 1)] {
            let now = t.now;
            t.r[0].step(Input::SetContribution(c), now, &mut TestRng::seeded(4));
            t.acks = l == 13;
            visit(&mut t, l, 2, TO);
            assert_eq!(t.gave(l), vec![(id, Case::D); n]);
            assert_eq!(t.to_session, vec![(2, id); n]);
            assert!(t.listed(l, &id).iter().all(|x| !x));
            if l == 12 {
                t.down(l);
            }
        }
        assert!(!t.r[0].keeps_for_recipient(&id), "its ack ends it");
    }
}

/// The author learns of the ack or the header's end of a bundle past its 72 h, as `Purged`, and can
/// drop it; an own store that is full drops the oldest such bundle first.
#[test]
fn a_bundle_past_its_72_h_ends_with_its_ack_its_header_or_a_full_store() {
    let aside = |p: RouteParams| {
        let mut t = Net::new(vec![node(p, 1, T0), node(params(), 2, T0)], T0);
        let x = long_x(8);
        let id = *x.bundle_id();
        t.r[0].step(Input::Own { bundle: x, ack_secret: Some(SECRET) }, T0, &mut TestRng::seeded(3));
        t.up(10, 0, 1, Way::Alive);
        t.run(70);
        t.down(10);
        t.steps(73, 60 * 60);
        assert!(t.r[0].keeps_for_recipient(&id));
        (t, id)
    };
    let purged = |out: &[Output], id: [u8; 16]| out.iter().any(|o| matches!(o, Output::Event(RouteEvent::Purged { bundle_id }) if *bundle_id == id));
    let (mut t, id) = aside(params());
    let now = t.now;
    let out = t.r[0].step(Input::OracleAck { ack_secret: SECRET }, now, &mut TestRng::seeded(4));
    assert!(purged(&out, id) && !t.r[0].keeps_for_recipient(&id), "its ack");
    let (mut t, id) = aside(params());
    let out = t.r[0].step(Input::Tick, T0 + 30 * 24 * H - 1, &mut TestRng::seeded(4));
    assert!(!purged(&out, id) && t.r[0].keeps_for_recipient(&id));
    let out = t.r[0].step(Input::Tick, T0 + 30 * 24 * H, &mut TestRng::seeded(4));
    assert!(purged(&out, id) && !t.r[0].keeps_for_recipient(&id), "its header");
    let (mut t, id) = aside(params());
    let now = t.now;
    let out = t.r[0].step(Input::DropOwn(vec![id]), now, &mut TestRng::seeded(4));
    assert!(purged(&out, id) && !t.r[0].keeps_for_recipient(&id), "dropped");
    let (mut t, id) = aside(params().with_quotas(2 * ITEM_SIZE, 200 << 20, 100 << 20, 1 << 30));
    let now = t.now;
    for (s, kept) in [(20u8, true), (21, false)] {
        let b = stranger(s, now);
        t.r[0].step(Input::Own { bundle: b.clone(), ack_secret: None }, now, &mut TestRng::seeded(5));
        assert!(t.r[0].holds(b.bundle_id()));
        assert_eq!(t.r[0].keeps_for_recipient(&id), kept);
    }
}

/// When the 72 h begin: at the first hand-over that is not to the recipient or a mailbox (D), not at
/// the build, and a later one does not move them. The router says so once (`Given`), so that the
/// time outlives a restart; a header that ends within 72 h needs none.
#[test]
fn an_authors_72_h_begin_when_it_first_gives_the_bundle_to_a_stranger() {
    let mut t = Net::new(vec![node(params(), 1, T0), node(params(), 2, T0), node(params(), TO, T0)], T0);
    let x = long_x(8);
    let id = *x.bundle_id();
    t.r[0].step(Input::Own { bundle: x, ack_secret: Some(SECRET) }, T0, &mut TestRng::seeded(3));
    // four days without anyone, then a mailbox or the recipient (D)
    t.steps(4 * 24, 60 * 60);
    t.up(10, 0, 2, Way::Alive);
    t.run(35);
    t.down(10);
    t.steps(4 * 24, 60 * 60);
    assert_eq!((t.gave(10), t.r[0].holds(&id), t.disk[0].own[&id].1.place), (vec![(id, Case::D)], true, OwnPlace::Shown), "only shown: they have not begun");
    // then a stranger, and another two days on
    let short = stranger(2, t.now);
    let now = t.now;
    t.r[0].step(Input::Own { bundle: short, ack_secret: None }, now, &mut TestRng::seeded(4));
    t.up(11, 0, 1, Way::Alive);
    t.run(35);
    t.down(11);
    let first = t.disk[0].own[&id].1.given_ms;
    assert!(t.disk[0].own.len() == 2 && first > now && first <= t.now);
    t.steps(48, 60 * 60);
    let now = t.now;
    t.restart(1, node(params(), 5, now));
    t.up(12, 0, 1, Way::Alive);
    t.run(35);
    t.down(12);
    assert_eq!(t.gave(12).iter().filter(|g| g.0 == id).count(), 1, "{:?}", t.gave(12));
    assert_eq!(t.disk[0].own[&id].1.given_ms, first);
    let mut rng = TestRng::seeded(4);
    let end = (first + 72 * H) / MIN * MIN;
    t.r[0].step(Input::Tick, end - 1, &mut rng);
    assert!(t.r[0].holds(&id));
    t.r[0].step(Input::Tick, end, &mut rng);
    assert!(!t.r[0].holds(&id) && t.r[0].keeps_for_recipient(&id));
}

/// After a restart the 72 h go on: the driver gives the bundle with the time of its first
/// hand-over. Within them it is an own bundle again, with all its copies (as before); past them it is
/// for its recipient alone from the first moment. A relayed copy of it that the relay store brought
/// back stays what it is.
#[test]
fn a_restart_does_not_begin_an_authors_72_h_again() {
    let x = long_x(8);
    let id = *x.bundle_id();
    let given_ms = T0 + 5 * H;
    let kept = OwnKept { given_ms, copies: 4, handed_on: false, place: OwnPlace::Held };
    for (hours, held) in [(76, true), (77, false), (10 * 24, false)] {
        let now = T0 + hours * H;
        let mut t = Net::new(vec![node(params(), 1, now), node(params(), 5, now), node(params(), TO, now)], now);
        t.r[0].step(Input::OwnAgain { bundle: x.clone(), ack_secret: Some(SECRET), kept: Some(kept) }, now, &mut TestRng::seeded(3));
        assert_eq!((t.r[0].holds(&id), t.r[0].keeps_for_recipient(&id)), (held, !held), "hour {hours}");
        t.up(11, 0, 1, Way::Alive);
        t.run(35);
        assert_eq!(t.gave(11).len(), usize::from(held));
        assert_eq!(t.listed(11, &id)[0], held);
        assert!(t.disk[0].own.get(&id).is_none_or(|k| k.1.given_ms == given_ms), "the time is known");
        t.down(11);
        t.steps(60, 60);
        assert!(!t.r[0].holds(&id));
        t.up(12, 0, 2, Way::Alive);
        t.run(5);
        assert_eq!(t.gave(12), vec![(id, Case::D)], "hour {hours}");
    }
    // over: the end of the header, as for any own bundle
    let now = T0 + 30 * 24 * H;
    let mut r = node(params(), 1, now);
    r.step(Input::OwnAgain { bundle: x.clone(), ack_secret: None, kept: Some(kept) }, now, &mut TestRng::seeded(3));
    let out = r.step(Input::Tick, now, &mut TestRng::seeded(3));
    assert!(out.iter().any(|o| matches!(o, Output::Event(RouteEvent::Purged { bundle_id }) if *bundle_id == id)));

    // the relay store had a copy that came back from a neighbour
    let mut r = node(params(), 5, T0 + 70 * H);
    r.step(Input::OracleBundle { bundle: x.clone() }, T0 + 70 * H, &mut TestRng::seeded(3));
    let Some(PersistChange::Put { blob, .. }) = r.persist_changes().into_iter().next() else { panic!("written") };
    for (hours, relayed) in [(71, false), (80, true)] {
        let now = T0 + hours * H;
        let mut r = node(params(), 1, now);
        r.step(Input::Restore { blob: blob.clone(), mailbox: None }, now, &mut TestRng::seeded(3));
        r.step(Input::OwnAgain { bundle: x.clone(), ack_secret: None, kept: Some(kept) }, now, &mut TestRng::seeded(3));
        let s = r.stores();
        assert_eq!(s.used_relay, if relayed { ITEM_SIZE } else { 0 }, "hour {hours}: held once");
        assert_eq!(s.used_own, if relayed { 0 } else { ITEM_SIZE });
        assert_eq!(r.keeps_for_recipient(&id), relayed);
    }
}

/// An anchor's hold goes to its client by case D. The
/// client's link had died without a word, so nothing arrived, and it ends before any summary of the
/// client's. On its next link the client must still get the bundle.
fn an_anchors_hold(way: Way, stops: bool) -> (Vec<Case>, usize) {
    let mut t = Net::new(vec![node(with(CopyBack::L), 1, T0), node(with(CopyBack::L), TO, T0)], T0);
    t.r[0].step(Input::SetServedTags(vec![hp_route::Served { tag: tag_of(TO), client: 7 }]), T0, &mut t.rng[0]);
    let b = bundle(tag_of(TO), 1, 8, T0);
    let id = *b.bundle_id();
    t.r[0].step(Input::OracleBundle { bundle: b }, T0, &mut t.rng[0]);
    t.up(1, 0, 1, way);
    t.r[0].step(Input::SetLinkClient { link: 1, client: Some(7) }, T0, &mut t.rng[0]);
    // until the hand-over
    for _ in 0..40 {
        t.run(1);
        if !t.gave(1).is_empty() {
            break;
        }
    }
    let gave = t.gave(1).into_iter().filter(|g| g.0 == id).map(|g| g.1).collect();
    if stops {
        // the anchor itself stops then
        t.die();
        let disk = t.disk[0].clone();
        t.start_again(with(CopyBack::L), disk, &[]);
        t.r[0].step(Input::SetServedTags(vec![hp_route::Served { tag: tag_of(TO), client: 7 }]), t.now, &mut t.rng[0]);
    } else {
        t.down(1);
    }
    t.up(2, 0, 1, Way::Alive);
    t.r[0].step(Input::SetLinkClient { link: 2, client: Some(7) }, t.now, &mut t.rng[0]);
    t.run(120);
    // the client has confirmed it: held on, for its other devices, and after a start not to be spread
    assert_eq!(t.disk[0].rows[&id].2[1], 0, "no copy");
    t.up(3, 0, 1, Way::Alive);
    t.r[0].step(Input::SetLinkClient { link: 3, client: Some(7) }, t.now, &mut t.rng[0]);
    t.run(120);
    assert!(t.gave(3).is_empty(), "and it goes to the same client once");
    (gave, t.to_session.iter().filter(|s| **s == (1, id)).count())
}

#[test]
fn an_anchors_hold_is_not_lost_with_the_link_of_its_client() {
    assert_eq!(an_anchors_hold(Way::Alive, false), (vec![Case::D], 1), "control");
    assert_eq!(an_anchors_hold(Way::LosesBundles, false), (vec![Case::D], 1));
    // nor with the anchor: the row has its copy until the client has confirmed it
    assert_eq!(an_anchors_hold(Way::LosesBundles, true), (vec![Case::D], 1));
}

/// a relay has held X for a device since before their link came up. The
/// device's summary seems to list X (a Bloom false positive, about 0.8 % for each bundle) and says the
/// same every time while nothing else reaches it.
#[test]
fn a_bundle_for_the_peer_is_not_held_back_for_good_by_a_false_positive() {
    let mut t = Net::new(vec![node(with(CopyBack::L), 1, T0), node(with(CopyBack::L), TO, T0)], T0);
    let ys: Vec<Bundle> = (60..67).map(|s| bundle(tag_of(TO), s, 8, T0)).collect();
    let ids: Vec<[u8; 16]> = ys.iter().map(|y| *y.bundle_id()).collect();
    for y in ys {
        t.r[1].step(Input::OracleBundle { bundle: y }, T0, &mut t.rng[1]);
    }
    let salt = link_salt(&[1; 32]);
    let s = hp_route::filter::bloom_build(&salt, ids.iter().map(|i| &i[..]));
    let mut rng = TestRng::seeded(77);
    let x = (0..20_000u32)
        .map(|_| {
            let mut tags = [tag_of(TO); 5];
            for t in &mut tags[1..] {
                rng.fill_bytes(t);
            }
            let f = BundleFields { priority: 2, hops_left: 31, copies: 8, expiry: (T0 / MIN) as u32 + 72 * 60, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new([1; 408])) };
            Bundle::new(BundleKind::Msg, f).unwrap()
        })
        .find(|x| bloom_test(&salt, &s, x.bundle_id()));
    let mut x = x.expect("a false positive");
    x.set_postage_nonce(postage_mint(x.bundle_id(), 4).unwrap());
    let id = *x.bundle_id();
    t.r[0].step(Input::OracleBundle { bundle: x }, T0, &mut t.rng[0]);
    t.run(60);
    t.up(1, 0, 1, Way::Alive);
    let up = t.now;
    while t.now < up + 3_600_000 && !t.to_session.contains(&(1, id)) {
        t.run(1);
    }
    assert!(t.to_session.contains(&(1, id)), "not delivered in an hour on a standing link");
    assert!(t.now - up < 120_000, "{} s", (t.now - up) / 1000);
}

/// The clock was ahead at the hand-over and is right again at the start: the 72 h go from the start,
/// as a relay's do, and only once.
#[test]
fn a_hand_over_in_the_future_ends_as_a_relays_copy() {
    let x = long_x(8);
    let id = *x.bundle_id();
    let now = T0 + H;
    let mut kept = OwnKept { given_ms: now + 20 * 24 * H, copies: 4, handed_on: false, place: OwnPlace::Held };
    for (start, held) in [(now, true), (now + 71 * H, true), (now + 73 * H, false)] {
        let mut r = node(params(), 1, start);
        r.step(Input::OwnAgain { bundle: x.clone(), ack_secret: None, kept: Some(kept) }, start, &mut TestRng::seeded(3));
        assert_eq!(r.holds(&id), held, "{} h after the first start", (start - now) / H);
        for c in r.persist_changes() {
            if let PersistChange::Own { kept: Some(k), .. } = c {
                kept = k;
            }
        }
        r.step(Input::Tick, now + 73 * H, &mut TestRng::seeded(3));
        assert!(!r.holds(&id));
    }
}

// ------------------------------------------------------- built again when nobody has seen it (§5.3)

/// An own bundle can be taken back until a frame has shown it: here a summary that lists it, on a
/// link that ended right after, so that nobody knows whether it arrived. From then on its row says
/// so, and a restart does not forget it; the bundle is as new in everything else.
#[test]
fn an_own_bundle_is_taken_back_only_while_nobody_can_have_seen_it() {
    // a last copy, which no stranger gets at once
    let x = bundle(tag_of(TO), 1, 1, T0);
    let id = *x.bundle_id();
    let met = |n: usize| {
        let mut t = Net::new(vec![node(params(), 1, T0), node(params(), 5, T0), node(params(), TO, T0)], T0);
        give(&mut t.r[0], true, x.clone(), T0, &mut TestRng::seeded(1));
        t.steps(3, 60);
        assert_eq!(t.r[0].unseen_own(), vec![id]);
        assert!(t.disk[0].own.is_empty(), "nothing to know of it");
        // the link ends after this device's n-th frames
        t.stop = Some((n, Stop::After));
        t.up(11, 0, 1, Way::Alive);
        t.run(1);
        t
    };
    // one that ended before any summary has shown nothing
    let mut t = met(1);
    assert!(t.listed(11, &id).is_empty() && !t.seen.is_empty(), "control: a link, without a summary");
    assert!(t.disk[0].own.is_empty() && t.r[0].take_back(&id) && !t.r[0].holds(&id));

    let mut t = (2..9).map(met).find(|t| t.listed(11, &id).contains(&true)).expect("a summary goes");
    assert!(t.gave(11).is_empty(), "control: only the summary");
    assert!(t.r[0].unseen_own().is_empty() && !t.r[0].take_back(&id) && t.r[0].holds(&id));
    // over a restart
    let disk = t.disk[0].clone();
    assert_eq!(disk.own[&id].1.place, OwnPlace::Shown);
    t.start_again(params(), disk, std::slice::from_ref(&x));
    assert!(t.r[0].unseen_own().is_empty() && !t.r[0].take_back(&id));
    let h = &t.r[0].stores().held[&id];
    assert_eq!((h.copies, h.given_ms), (1, None), "no copy is gone, and its 72 h have not begun");
    assert!(!t.r[0].persist_pending(), "the same row");
    // and it reaches its recipient as any does
    t.up(12, 0, 2, Way::Alive);
    t.run(5);
    assert_eq!(t.gave(12), vec![(id, Case::D)]);
}

/// A stop at any step: whatever a frame has shown is written down before that frame leaves. So a
/// bundle that comes back as unseen was in none.
#[test]
fn a_stop_at_any_step_never_makes_a_shown_bundle_unseen() {
    let (mut unseen, mut shown) = (0, 0);
    for n in 1..=12 {
        for s in [Stop::Before, Stop::Written, Stop::After] {
            let x = bundle(tag_of(TO), 1, 8, T0);
            let id = *x.bundle_id();
            let mut t = Net::new(vec![node(params(), 1, T0), node(params(), 5, T0), node(params(), TO, T0)], T0);
            give(&mut t.r[0], true, x.clone(), T0, &mut TestRng::seeded(1));
            t.stop = Some((n, s));
            t.up(11, 0, 1, Way::Alive);
            t.run(3);
            if t.links.contains_key(&11) {
                t.up(12, 0, 2, Way::Alive);
                t.run(3);
            }
            let out = [11, 12].iter().any(|l| t.listed(*l, &id).contains(&true)) || t.given.iter().any(|g| g.0 == 0 && t.seen.iter().any(|f| f.1 == g.1 && matches!(Frame::decode(FrameSize::M, &f.2), Ok(Frame::Bundles(a, b)) if *a.bundle_id() == id || b.as_ref().is_some_and(|b| *b.bundle_id() == id))));
            let disk = t.disk[0].clone();
            t.start_again(params(), disk, &[x]);
            let free = t.r[0].take_back(&id);
            assert!(!(free && out), "pull {n}, {s:?}");
            unseen += usize::from(free);
            shown += usize::from(out);
        }
    }
    assert!(unseen > 0 && shown > 0, "both happen: {unseen}, {shown}");
}

/// Only an own bundle, with postage: not a relayed one, and not one that waits for its bound link.
#[test]
fn nothing_else_is_taken_back() {
    let mut rng = TestRng::seeded(1);
    let mut r = node(params(), 1, T0);
    let relayed = bundle(tag_of(TO), 1, 8, T0);
    give(&mut r, false, relayed.clone(), T0, &mut rng);
    let mut direct = bundle(tag_of(TO), 2, 8, T0);
    direct.set_postage_nonce((0u64..).map(u64::to_be_bytes).find(|n| hp_crypto::postage_bits(direct.bundle_id(), n) == 0).unwrap());
    let own = bundle(tag_of(TO), 3, 8, T0);
    r.step(Input::OwnDirect { bundle: direct.clone(), ack_secret: None, link: 5 }, T0, &mut rng);
    give(&mut r, true, own.clone(), T0, &mut rng);
    assert!(r.is_direct(direct.bundle_id()), "control: without postage");
    assert_eq!(r.unseen_own(), vec![*own.bundle_id()]);
    for b in [&relayed, &direct] {
        assert!(!r.take_back(b.bundle_id()) && r.holds(b.bundle_id()));
    }
    assert!(r.take_back(own.bundle_id()) && !r.holds(own.bundle_id()));
    assert!(!r.take_back(own.bundle_id()), "once");
    assert!(r.unseen_own().is_empty());
}
