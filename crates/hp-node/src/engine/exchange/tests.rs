//! Two contacts' engines (`backup_tests::pair`: A is its E, B its M) and links between them, or to
//! somebody who only claims to be one of them. Every frame of either engine goes through here.

use super::super::backup_tests::{pair, Node, Pair};
use super::*;
use hp_crypto::test_rng::TestRng;
use hp_link::LinkKind;
use hp_route::{RouteParams, TagSource};
use std::sync::atomic::Ordering;

const A: usize = 0;
const B: usize = 1;
const TICK: u64 = 250;
const MIN: u64 = 60_000;
const HOUR: u64 = 60 * MIN;

/// Who is at the other end of an engine's link.
enum Far {
    /// The other engine.
    Peer,
    /// Somebody whose filter has the tags of the device given, who says these frames at these times
    /// after the link came up.
    Other(Box<Router>, Vec<(u64, Vec<u8>)>),
    /// The same, who passes each `Flow` frame on to the other engine on that engine's link given.
    Between(Box<Router>, u64),
}

/// Frames that wait for an engine, each with its link.
type Waiting = Vec<(u64, Vec<u8>)>;
/// A `Flow` frame that an engine sent: link, time since the link came up, envelope.
type Sent = (u64, u64, Vec<u8>);

struct Net {
    /// Engines whose app is paused: no step of theirs runs, and what comes for them waits here.
    paused: [Option<Waiting>; 2],
    /// Nothing gets through between the engines.
    lost: bool,
    /// Nor on these links, though both ends still have them up.
    dead: BTreeSet<u64>,
    p: Pair,
    far: BTreeMap<(usize, u64), Far>,
    up_ms: BTreeMap<u64, u64>,
    rng: TestRng,
    /// By sender.
    sent: [Vec<Sent>; 2],
}

fn flow(body: &[u8]) -> Vec<u8> {
    Frame::Flow(body.to_vec()).encode(FrameSize::M).unwrap()
}

/// What a frame shows: its size and its envelope's type byte.
fn form(s: &Sent) -> (u64, usize, u8) {
    (s.1, s.2.len(), s.2[0])
}

impl Net {
    fn new(name: &str, seed: u64) -> Net {
        let mut p = pair(name, seed);
        for n in [&mut p.e, &mut p.m] {
            n.e.commit_and_release();
            n.live().tap.clear();
        }
        p.clock.0.fetch_add(10_000, Ordering::Relaxed);
        Net { paused: [None, None], lost: false, dead: BTreeSet::new(), p, far: BTreeMap::new(), up_ms: BTreeMap::new(), rng: TestRng::seeded(seed + 9), sent: [Vec::new(), Vec::new()] }
    }
    fn now(&self) -> u64 {
        self.p.clock.now_ms()
    }
    fn side(&mut self, i: usize) -> &mut Node {
        if i == A { &mut self.p.e } else { &mut self.p.m }
    }
    fn live(&mut self, i: usize) -> &mut Live {
        self.side(i).live()
    }
    fn key(&mut self, i: usize) -> DevKey {
        self.side(i).key()
    }
    fn bound(&mut self, i: usize) -> Vec<(u64, DevKey)> {
        self.live(i).bound.iter().map(|(l, k)| (*l, *k)).collect()
    }
    /// Whom engine `i`'s value of link `id` went to.
    fn told(&mut self, i: usize, id: u64) -> Option<DevKey> {
        self.live(i).exchange.links.get(&id).and_then(|l| l.ours)
    }
    fn frames(&self, i: usize, id: u64) -> Vec<(u64, usize, u8)> {
        self.sent[i].iter().filter(|s| s.0 == id).map(form).collect()
    }

    /// A router whose filter has the tags of engine `i`'s device, or of nobody.
    fn claims(&mut self, i: Option<usize>, id: u64) -> Box<Router> {
        let now = self.now();
        let (tag_key, device_id) = match i {
            Some(i) => {
                let l = self.live(i);
                let set = account::own_aks(&l.store, &l.account).unwrap();
                (SecretBytes::from_array(*set.tag_key.expose_secret()), l.account.device.device_id)
            }
            None => (SecretBytes::from_array([0x51; 32]), [0x52; 16]),
        };
        let mut r = Router::new(RouteParams::production(), now);
        r.step(RIn::SetSources { own: TagSource { tag_key, device_id }, duties: vec![] }, now, &mut self.rng);
        r.step(RIn::LinkUp { link: id, frame: FrameSize::M, link_secret: [id as u8; 32], uplink: false, metered: false }, now, &mut self.rng);
        Box::new(r)
    }

    /// Link `id` between the engines, or from engine `i` to `far`.
    fn up(&mut self, id: u64, kind: LinkKind) {
        let (a, b) = (self.p.e.node, self.p.m.node);
        self.far.insert((A, id), Far::Peer);
        self.far.insert((B, id), Far::Peer);
        self.up_ms.insert(id, self.now());
        self.p.e.up(id, b, kind);
        self.p.m.up(id, a, kind);
        self.carry();
    }
    /// An internet link that A dialed: its event names `whose` at A, and nobody at B.
    fn up_named(&mut self, id: u64, whose: Vec<DevKey>) {
        let (a, b) = (self.p.e.node, self.p.m.node);
        self.far.insert((A, id), Far::Peer);
        self.far.insert((B, id), Far::Peer);
        self.up_ms.insert(id, self.now());
        self.p.e.up_of(id, b, LinkKind::Internet, whose);
        self.p.m.up(id, a, LinkKind::Internet);
        self.carry();
    }
    fn up_to(&mut self, i: usize, id: u64, peer: [u8; 32], kind: LinkKind, far: Far) {
        self.far.insert((i, id), far);
        self.up_ms.insert(id, self.now());
        self.side(i).up(id, peer, kind);
        self.carry();
    }
    fn down(&mut self, id: u64) {
        for i in [A, B] {
            if self.far.remove(&(i, id)).is_some() {
                self.side(i).down(id);
                self.side(i).e.commit_and_release();
            }
        }
        self.carry();
    }

    /// The internet node of engine `i` has found the other one's device at `node`.
    fn found(&mut self, i: usize, node: [u8; 32]) {
        let (account, device_id) = self.key(1 - i);
        let c = hp_net::node::ContactEndpoint { account, device_id, node_key: node, addr: "192.0.2.9:4000".parse().unwrap() };
        self.side(i).e.input(EngineInput::Net(hp_net::node::NetEvent::ContactEndpoint(c)));
    }

    fn give(&mut self, i: usize, id: u64, pt: Vec<u8>) {
        let now = self.now();
        if let Some(waits) = &mut self.paused[i] {
            return waits.push((id, pt));
        }
        let n = self.side(i);
        n.e.link(LinkEvent::Frame { id, plain: Box::new(pt.try_into().unwrap()) }, now);
        n.e.commit_and_release();
    }

    /// Whatever waits goes to its other end, until nothing does.
    fn carry(&mut self) {
        let now = self.now();
        loop {
            let mut to: Vec<(usize, u64, Vec<u8>)> = Vec::new();
            let mut any = false;
            for i in [A, B].into_iter().filter(|i| self.paused[*i].is_none()).collect::<Vec<_>>() {
                self.side(i).e.commit_and_release();
                for (id, pt) in std::mem::take(&mut self.live(i).tap) {
                    let Some(far) = self.far.get_mut(&(i, id)) else { continue };
                    any = true;
                    let frame = Frame::decode(FrameSize::M, &pt).unwrap();
                    if let Frame::Flow(b) = &frame {
                        assert_eq!(pt, flow(&b[..ENVELOPE_LEN]), "nothing beside the envelope");
                        self.sent[i].push((id, now - self.up_ms[&id], b[..ENVELOPE_LEN].to_vec()));
                    }
                    match (far, frame) {
                        (Far::Peer, _) if self.lost || self.dead.contains(&id) => {}
                        (Far::Peer, _) => to.push((1 - i, id, pt)),
                        (Far::Between(_, on), Frame::Flow(_)) => to.push((1 - i, *on, pt)),
                        (_, Frame::Flow(_)) => {}
                        (_, Frame::Control(c)) if c.first() != Some(&hp_wire::route::CHANNEL_ROUTE) => {}
                        (Far::Other(r, _) | Far::Between(r, _), _) => {
                            r.step(RIn::Frame { link: id, plaintext: pt }, now, &mut self.rng);
                        }
                    }
                }
            }
            for ((i, id), far) in &mut self.far {
                if let Far::Other(r, _) | Far::Between(r, _) = far {
                    for o in r.step(RIn::Pull { link: *id, max_frames: 1000 }, now, &mut self.rng) {
                        if let ROut::Frame { plaintext, .. } = o {
                            to.push((*i, *id, plaintext));
                        }
                    }
                }
            }
            if to.is_empty() && !any {
                return;
            }
            for (i, id, pt) in to {
                self.give(i, id, pt);
            }
        }
    }

    /// `ms` pass, with a tick at both ends every `TICK`.
    fn run(&mut self, ms: u64) {
        for _ in 0..ms / TICK {
            self.p.clock.0.fetch_add(TICK, Ordering::Relaxed);
            let now = self.now();
            let mut say = Vec::new();
            for ((i, id), far) in &mut self.far {
                if let Far::Other(_, says) = far {
                    let at = now - self.up_ms[id];
                    let (go, wait): (Vec<_>, Vec<_>) = std::mem::take(says).into_iter().partition(|(t, _)| *t <= at);
                    *says = wait;
                    say.extend(go.into_iter().map(|(_, b)| (*i, *id, flow(&b))));
                }
            }
            for i in [A, B].into_iter().filter(|i| self.paused[*i].is_none()).collect::<Vec<_>>() {
                self.side(i).e.tick(now);
                self.side(i).e.commit_and_release();
            }
            for (i, id, pt) in say {
                self.give(i, id, pt);
            }
            self.carry();
        }
    }

    /// No tick for `ms`.
    fn sleep(&mut self, ms: u64) {
        self.p.clock.0.fetch_add(ms, Ordering::Relaxed);
    }

    fn pause(&mut self, i: usize) {
        self.paused[i] = Some(Vec::new());
    }
    /// The app of engine `i` runs again and reads what came meanwhile.
    fn resume(&mut self, i: usize) {
        for (id, pt) in self.paused[i].take().unwrap() {
            self.give(i, id, pt);
        }
        self.carry();
    }

    fn types(&mut self, i: usize, on: bool) {
        let to = conv_of(&self.key(1 - i).0);
        self.side(i).e.input(EngineInput::Command(1, Command::SetTyping { conv: ConvId(to), on }));
        self.carry();
    }

    /// An envelope of the other engine's to engine `i`, in their session: typing.
    fn sealed_for(&mut self, i: usize) -> Vec<u8> {
        let ((acc, dev), now) = (self.key(i), self.now());
        let c = ContentObject { ctype: ctype::TYPING, sent_ms: now, parents: vec![], payload: vec![1] };
        let evs = self.live(1 - i).dev.send_ephemeral_to(&acc, &dev, &c, now, &mut TestRng::seeded(now)).unwrap();
        let pt = flow_frames(evs).0.pop().unwrap();
        let Frame::Flow(b) = Frame::decode(FrameSize::M, &pt).unwrap() else { panic!() };
        b[..ENVELOPE_LEN].to_vec()
    }
}

fn junk(rng: &mut TestRng) -> Vec<u8> {
    let Frame::Flow(b) = Frame::decode(FrameSize::M, &crate::cover::made_up_frame(rng)).unwrap() else { panic!() };
    b[..ENVELOPE_LEN].to_vec()
}

const NODE_X: [u8; 32] = [0x99; 32];

/// Orch's first test (8028724370): whoever is at the other end, a link gets one offer and one
/// answer, at the same times and of the same form.
#[test]
fn every_link_gets_the_same_frames_at_the_same_times() {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Who {
        Contact,
        Stranger,
        Claims,
        Silent,
        ClaimsSilent,
    }
    let mut seen = Vec::new();
    for (k, (who, kind)) in [
        (Who::Contact, LinkKind::Lan),
        (Who::Stranger, LinkKind::Lan),
        (Who::Claims, LinkKind::Lan),
        (Who::Contact, LinkKind::Internet),
        (Who::Stranger, LinkKind::Internet),
        // an anchor that serves B: its filter has B's tags
        (Who::Claims, LinkKind::Internet),
        (Who::Silent, LinkKind::Lan),
        (Who::ClaimsSilent, LinkKind::Lan),
        (Who::ClaimsSilent, LinkKind::Internet),
    ]
    .into_iter()
    .enumerate()
    {
        let mut n = Net::new(&format!("ex-same-{k}"), 500 + 10 * k as u64);
        let b = n.key(B);
        let bn = n.p.m.node;
        n.found(A, bn);
        if who == Who::Contact {
            n.up(7, kind);
        } else {
            let r = n.claims(matches!(who, Who::Claims | Who::ClaimsSilent).then_some(B), 7);
            let says = if matches!(who, Who::Stranger | Who::Claims) { vec![(1_000, junk(&mut n.rng)), (2_000, junk(&mut n.rng))] } else { vec![] };
            n.up_to(A, 7, NODE_X, kind, Far::Other(r, says));
        }
        n.run(20_000);
        // it is the real one where it should be
        let real = who == Who::Contact || (kind == LinkKind::Lan && matches!(who, Who::Claims | Who::ClaimsSilent));
        assert_eq!(n.told(A, 7), real.then_some(b), "{who:?} {kind:?}");
        assert_eq!(n.bound(A), if who == Who::Contact { vec![(7, b)] } else { vec![] }, "{who:?} {kind:?}");
        assert_eq!(n.bound(B).len(), usize::from(who == Who::Contact));
        let answer = if matches!(who, Who::Silent | Who::ClaimsSilent) { ms(EXCHANGE_ANSWER_LATEST) } else { 2_000 };
        assert_eq!(n.frames(A, 7), vec![(1_000, ENVELOPE_LEN, 0x11), (answer, ENVELOPE_LEN, 0x11)], "{who:?} {kind:?}");
        if who == Who::Contact {
            assert_eq!(n.frames(B, 7), n.frames(A, 7), "both ends alike");
        }
        // nothing else about it is the same twice, so no part of it is a mark
        let bytes: Vec<Vec<u8>> = n.sent[A].iter().map(|s| s.2.clone()).collect();
        assert_ne!(bytes[0][1..9], bytes[1][1..9]);
        seen.push(bytes);
    }
    assert_eq!(seen.len(), 9);
}

/// Only one end knows whom it could offer the link to (the other's offers to that device wait, or its
/// node key isn't known there): the other answers with its own value, and both have it bound.
#[test]
fn an_answer_binds_as_well_as_an_offer() {
    let mut n = Net::new("ex-one", 601);
    let (a, b, bn) = (n.key(A), n.key(B), n.p.m.node);
    // a link to B's node that A does not know yet
    n.up(6, LinkKind::Internet);
    n.run(5_000);
    assert_eq!((n.told(A, 6), n.told(B, 6), n.bound(A)), (None, None, vec![]), "neither knows the other's node");
    n.down(6);
    n.found(A, bn);
    n.up(7, LinkKind::Internet);
    n.run(1_000);
    assert_eq!((n.told(A, 7), n.told(B, 7)), (Some(b), None));
    assert!(n.bound(B).is_empty(), "not before its own value has gone");
    n.run(750);
    assert!(n.bound(A).is_empty() && n.bound(B).is_empty());
    n.run(250);
    assert_eq!((n.bound(A), n.bound(B)), (vec![(7, b)], vec![(7, a)]));
    assert_eq!(n.frames(A, 7), n.frames(B, 7));
    assert_eq!(n.frames(A, 7), n.frames(A, 6));
    // no bundle says the same again
    for i in [A, B] {
        assert!(n.live(i).hinted.is_empty());
    }
}

/// Orch's second test: X claims B's tags to A and passes A's frames on to the real B, on another
/// link. B opens them, but they name the link A-X: nothing is bound, and X gets from B what it would
/// have got for random bytes, at the same time. So also if X claims A's tags to B and passes B's back.
#[test]
fn a_frame_passed_on_binds_nothing_and_is_answered_as_ever() {
    for (k, both) in [false, true].into_iter().enumerate() {
        let mut n = Net::new(&format!("ex-between-{k}"), 620 + 10 * k as u64);
        let (a, b) = (n.key(A), n.key(B));
        let to_a = n.claims(Some(B), 21);
        let to_b = n.claims(both.then_some(A), 22);
        n.up_to(A, 21, NODE_X, LinkKind::Lan, Far::Between(to_a, 22));
        n.up_to(B, 22, NODE_X, LinkKind::Lan, Far::Between(to_b, 21));
        n.run(20_000);
        assert_eq!(n.told(A, 21), Some(b), "control: A's offer was real");
        assert_eq!(n.told(B, 22), both.then_some(a), "B's own offer, never an answer");
        assert!(n.bound(A).is_empty() && n.bound(B).is_empty());
        let since = n.up_ms[&22];
        assert!(n.live(B).dev.sessions.iter().any(|s| s.peer_account == a.0 && s.last_recv_ms >= since), "control: B opened it");
        // the control: B's link to somebody who has nothing to pass on
        let r = n.claims(both.then_some(A), 23);
        let says = vec![(1_000, junk(&mut n.rng)), (2_000, junk(&mut n.rng))];
        n.up_to(B, 23, NODE_X, LinkKind::Lan, Far::Other(r, says));
        n.run(20_000);
        assert_eq!(n.frames(B, 22), n.frames(B, 23));
        assert_eq!(n.frames(A, 21), n.frames(B, 23));
    }
}

/// Orch's third test: typing reaches a bound link and no other, on a LAN and on the internet, and
/// nothing at all before a link is bound.
#[test]
fn typing_goes_to_bound_links_alone() {
    for (k, kind) in [LinkKind::Lan, LinkKind::Internet].into_iter().enumerate() {
        let mut n = Net::new(&format!("ex-typing-{k}"), 640 + 10 * k as u64);
        let bn = n.p.m.node;
        n.found(A, bn);
        // two others whose filters have B's tags: a neighbour, and an anchor that serves B
        for (id, kind) in [(31, LinkKind::Lan), (32, LinkKind::Internet)] {
            let r = n.claims(Some(B), id);
            n.up_to(A, id, [id as u8; 32], kind, Far::Other(r, vec![]));
        }
        n.up(7, kind);
        n.types(A, true);
        n.types(A, false);
        assert_eq!(n.sent[A], Vec::<Sent>::new(), "no link is proven yet");
        // the neighbour used up the offer that B's own LAN link would get, so B's side binds it
        n.run(6_000);
        assert_eq!(n.bound(A).iter().map(|x| x.0).collect::<Vec<_>>(), vec![7], "{kind:?}");
        let before = n.sent[A].len();
        n.types(A, true);
        let got: Vec<u64> = n.sent[A][before..].iter().map(|s| s.0).collect();
        assert_eq!(got, vec![7], "{kind:?}");
        let a = n.key(A);
        assert!(n.live(B).typing_rx.contains_key(&a.0), "B shows it");
        n.down(7);
        let before = n.sent[A].len();
        n.types(A, false);
        assert_eq!(n.sent[A].len(), before);
    }
}

/// When real offers go to a device that never answers: X claims B's tags and comes back every five
/// minutes, on a new link with a new identity each time.
#[test]
fn an_unanswered_offer_makes_the_next_one_wait_longer_and_hearing_from_the_device_ends_that() {
    let mut n = Net::new("ex-wait", 660);
    let (b, start) = (n.key(B), n.now());
    let (mut id, mut real) = (100, Vec::new());
    let come = |n: &mut Net, id: &mut u64| {
        *id += 1;
        let r = n.claims(Some(B), *id % 200 + 20);
        let l = *id % 200 + 20;
        n.up_to(A, l, [*id as u8; 32], LinkKind::Lan, Far::Other(r, vec![]));
        n.run(ms(EXCHANGE_ANSWER_LATEST) + 1_000);
        assert_eq!(n.frames(A, l).iter().map(|f| f.0).collect::<Vec<_>>(), vec![1_000, ms(EXCHANGE_ANSWER_LATEST)], "the same frames, waiting or not");
        let told = n.told(A, l);
        n.down(l);
        n.sent[A].clear();
        assert!(told.is_none_or(|k| k == b));
        told.is_some()
    };
    let hours = 14;
    for k in 0..hours * 12 {
        if come(&mut n, &mut id) {
            real.push((n.now() - start) / MIN);
        }
        let next = start + (k + 1) * 5 * MIN;
        let now = n.now();
        n.sleep(next - now);
    }
    assert_eq!(real, vec![0, 10, 30, 70, 150, 310, 630], "10 minutes, then twice as long each time");
    // a message comes from B, by another way: 10 minutes again
    let heard = |n: &mut Net| {
        let (acc, now) = (n.key(A).0, n.now());
        let l = n.live(B);
        l.send_quiet(&acc, ctype::MAILBOX_RELEASE, vec![4], now, &mut TestRng::seeded(now));
        n.p.settle();
        n.live(A).tap.clear();
        n.live(B).tap.clear();
    };
    let start = n.now();
    heard(&mut n);
    let mut real = Vec::new();
    for k in 0..12 {
        if come(&mut n, &mut id) {
            real.push((n.now() - start) / MIN);
        }
        let now = n.now();
        n.sleep(start + (k + 1) * 5 * MIN - now);
    }
    assert_eq!(real, vec![0, 10, 30]);
    // the longest wait is a day
    let l = n.live(A);
    let key = (b, true);
    for _ in 0..20 {
        let w = l.exchange.waits.get(&key).unwrap();
        let at = w.at_ms + w.now;
        assert!(!l.exchange.may_offer(&b, true, &[1; 32], at - 1) && l.exchange.may_offer(&b, true, &[1; 32], at));
        l.exchange.offered(b, true, [1; 32], at);
    }
    assert_eq!(l.exchange.waits[&key].now, 24 * HOUR);
    // and it is another matter on the internet
    assert!(l.exchange.may_offer(&b, false, &[1; 32], l.exchange.waits[&key].at_ms));
}

/// A device that answers gets a real offer on its next link too, however soon that comes; and one that
/// crossed another gets one on both, since one of the two is closed at once.
#[test]
fn an_answered_offer_waits_for_nothing_and_crossing_links_are_both_proven() {
    let mut n = Net::new("ex-again", 680);
    let (a, b) = (n.key(A), n.key(B));
    for id in 7..10 {
        n.up(id, LinkKind::Lan);
        n.run(3_000);
        assert_eq!((n.bound(A), n.bound(B)), (vec![(id, b)], vec![(id, a)]));
        n.down(id);
    }
    // two at once: the second one's offer is made before the first one's answer is here
    n.up(11, LinkKind::Lan);
    n.run(250);
    n.up(12, LinkKind::Lan);
    n.run(3_000);
    assert_eq!((n.bound(A), n.bound(B)), (vec![(11, b), (12, b)], vec![(11, a), (12, a)]));
    n.down(11);
    n.down(12);
    // whoever claims the tag gets two that way, not one for each link
    n.sleep(HOUR);
    let mut told = 0;
    for id in 41..46 {
        let r = n.claims(Some(B), id);
        n.up_to(A, id, NODE_X, LinkKind::Lan, Far::Other(r, vec![]));
        n.run(250);
    }
    n.run(3_000);
    for id in 41..46 {
        told += usize::from(n.told(A, id).is_some());
    }
    assert_eq!(told, 2);
}

/// The storage of engine `i` takes nothing, or does again.
fn storage(n: &mut Net, i: usize, works: bool) {
    n.live(i).store.conn().execute_batch(&format!("PRAGMA query_only = {}", u8::from(!works))).unwrap();
}

/// Orch's addition (8028724370, 1): a real offer goes only once what it was sealed from is written. A
/// step whose commit fails waits whole (M3 §5.2): written before the offer's time, it goes at it.
#[test]
fn an_offer_goes_only_once_its_step_is_written() {
    let mut n = Net::new("ex-commit", 700);
    let b = n.key(B);
    n.up(7, LinkKind::Lan);
    // B's own offer must not bind it: it waits
    let (a, now) = (n.key(A), n.now());
    n.live(B).exchange.offered(a, true, NODE_X, now);
    n.run(250);
    storage(&mut n, A, false);
    n.run(250);
    assert!(n.live(A).unwritten.is_some() && n.live(A).exchange.waits.contains_key(&(b, true)), "control: a real one was sealed, and its commit failed");
    storage(&mut n, A, true);
    n.run(10_000);
    assert_eq!((n.told(A, 7), n.told(B, 7)), (Some(b), Some(a)));
    assert_eq!((n.bound(A), n.bound(B)), (vec![(7, b)], vec![(7, a)]));
    assert_eq!(n.frames(A, 7), vec![(1_000, ENVELOPE_LEN, 0x11), (2_000, ENVELOPE_LEN, 0x11)]);
    // and one whose commit has neither failed nor gone through at its time
    n.sleep(HOUR);
    let r = n.claims(Some(B), 8);
    n.up_to(A, 8, NODE_X, LinkKind::Lan, Far::Other(r, vec![]));
    n.run(250);
    let mut left = Vec::new();
    for _ in 0..3 {
        n.sleep(TICK);
        let now = n.now();
        n.side(A).e.tick(now);
        left.push(n.live(A).tap.iter().filter(|(l, pt)| *l == 8 && matches!(Frame::decode(FrameSize::M, pt), Ok(Frame::Flow(_)))).count());
    }
    let up = n.up_ms[&8];
    assert!(n.live(A).exchange.waits.get(&(b, true)).is_some_and(|w| w.at_ms > up), "control: a real one was sealed");
    assert_eq!((left, n.told(A, 8)), (vec![0, 0, 1], None));
}

/// The same for an answer.
#[test]
fn an_answer_goes_only_once_its_step_is_written() {
    let mut n = Net::new("ex-commit-2", 710);
    let (a, b) = (n.key(A), n.key(B));
    let now = n.now();
    n.live(B).exchange.offered(a, true, NODE_X, now);
    n.up(7, LinkKind::Lan);
    n.run(1_250);
    assert_eq!((n.told(A, 7), n.told(B, 7)), (Some(b), None));
    storage(&mut n, B, false);
    n.run(250);
    assert!(n.live(B).unwritten.is_some(), "control: its commit failed");
    storage(&mut n, B, true);
    n.run(10_000);
    assert_eq!(n.told(B, 7), Some(a));
    assert_eq!((n.bound(A), n.bound(B)), (vec![(7, b)], vec![(7, a)]));
    assert_eq!(n.frames(B, 7), vec![(1_000, ENVELOPE_LEN, 0x11), (2_000, ENVELOPE_LEN, 0x11)]);
}

/// If the storage takes nothing until after the frames' times, no frame leaves whose step isn't
/// written, and then the real ones are as late as the made-up ones: a neighbour sees the same of both.
/// (One whose step was written before goes at its time, as long as no commit has failed since.)
#[test]
fn a_real_frame_is_no_later_than_a_made_up_one_when_the_storage_was_blocked() {
    // from when on nothing is written: before the offer is made, once it is made, and once it has gone
    for from in [250, 500, 1_000] {
        let mut seen = Vec::new();
        for real in [true, false] {
            let mut n = Net::new(&format!("ex-blocked-{from}-{real}"), 720);
            let b = n.key(B);
            let r = n.claims(real.then_some(B), 8);
            n.up_to(A, 8, NODE_X, LinkKind::Lan, Far::Other(r, vec![]));
            n.run(250);
            if from > 250 {
                n.run(from - 250);
            }
            storage(&mut n, A, false);
            n.run(5_000);
            let meanwhile = n.frames(A, 8);
            assert!(from > 250 || meanwhile.is_empty(), "sealed and not written: {meanwhile:?}");
            assert!(meanwhile.len() < 2, "the second frame's step is never written meanwhile");
            storage(&mut n, A, true);
            n.run(10_000);
            assert_eq!(n.live(A).exchange.waits.contains_key(&(b, true)), real, "control");
            assert_eq!(n.told(A, 8), real.then_some(b));
            seen.push((meanwhile, n.frames(A, 8)));
        }
        assert_eq!(seen[0], seen[1], "blocked from {from} ms on");
        assert_eq!(seen[0].1.len(), 2, "both frames went");
    }
}

/// The reference implementor's numbers for a link's two values, by who dialed (its case
/// `dialer_started` in `reference/vectors/m4-link-exchange-inputs.kat`; `hp-session` `link_exchange`).
#[test]
fn the_values_are_the_references() {
    let hex = |s: &str| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect::<Vec<u8>>();
    let secret: [u8; 32] = hex("a989ca100611a5be079d38682a6839b45579d06760a56c7fdce1f989e32dce39").try_into().unwrap();
    let (dialer, acceptor) = (([0xa1; 32], [0x11; 16]), ([0xb2; 32], [0x13; 16]));
    let (d, a) = (BindValues::of(&secret, true), BindValues::of(&secret, false));
    assert_eq!(d.payload(&dialer), [&[0][..], &hex("75713e55a0f97843890bca5b4d515eb1")].concat());
    assert_eq!(a.payload(&acceptor), [&[1][..], &hex("aae4c4a02cb4ee577a9d2995a0f53ac2")].concat());
    // and each end knows the other's
    let v = |p: Vec<u8>| <[u8; 16]>::try_from(&p[1..]).unwrap();
    assert!(d.fits(true, &v(a.payload(&acceptor)), &acceptor) && a.fits(false, &v(d.payload(&dialer)), &dialer));
    assert!(!d.fits(false, &v(d.payload(&dialer)), &dialer), "not its own, sent back");
}

/// A link that closes between the sealing and the time takes its frame with it, and the offer counts
/// for the wait: whoever closes links early gets no more keys out of a session than others.
#[test]
fn a_link_that_closes_early_takes_its_offer_with_it() {
    let mut n = Net::new("ex-early", 717);
    let b = n.key(B);
    for (id, real) in [(85, true), (86, false), (87, false)] {
        let r = n.claims(Some(B), id);
        n.up_to(A, id, [id as u8; 32], LinkKind::Lan, Far::Other(r, vec![]));
        n.run(750);
        assert_eq!(n.live(A).exchange.links[&id].offer.made.as_ref().unwrap().real.is_some(), real);
        n.down(id);
        n.run(5_000);
        assert!(n.sent[A].is_empty() && n.live(A).exchange.links.is_empty() && n.live(A).exchange.out.is_empty());
    }
    assert!(n.live(A).exchange.waits.contains_key(&(b, true)));
}

/// A commit takes milliseconds, and whoever has a second link here, or asks for something meanwhile,
/// sees that. So a made-up frame takes one as well, and so does a frame that nothing opens.
#[test]
fn a_commit_shows_nothing() {
    let mut n = Net::new("ex-dirty", 715);
    let good = n.sealed_for(A);
    let mut made = Vec::new();
    for (id, who) in [(81, Some(B)), (82, None)] {
        let r = n.claims(who, id);
        n.up_to(A, id, NODE_X, LinkKind::Lan, Far::Other(r, vec![]));
        n.run(250);
        let mut dirty = Vec::new();
        for _ in 0..2 {
            // the exchange's part of a tick alone: other parts have commits of their own
            n.sleep(TICK);
            let now = n.now();
            assert!(!n.live(A).dirty);
            n.live(A).exchange_tick(now, &mut TestRng::seeded(now));
            dirty.push(n.live(A).dirty);
            n.carry();
        }
        assert_eq!(n.live(A).exchange.links[&id].offer.made.as_ref().unwrap().real.is_some(), who.is_some(), "control");
        made.push(dirty);
        n.run(3_000);
    }
    assert_eq!(made, vec![vec![true, false]; 2], "the tick that makes the offer, and the next one");
    let mut came = Vec::new();
    for (id, env) in [(83, good), (84, junk(&mut n.rng))] {
        let r = n.claims(None, id);
        n.up_to(A, id, NODE_X, LinkKind::Lan, Far::Other(r, vec![]));
        let now = n.now();
        for _ in 0..3 {
            n.p.e.e.link(LinkEvent::Frame { id, plain: Box::new(flow(&env).try_into().unwrap()) }, now);
            came.push(n.live(A).dirty);
            n.carry();
        }
    }
    assert_eq!(came, [[true, true, false]; 2].concat(), "the two that are tried, and no other");
}

/// Nothing of the exchange leaves in the step that sealed it, or before a tick has passed.
#[test]
fn a_real_offer_is_committed_a_tick_before_it_goes() {
    let mut n = Net::new("ex-before", 720);
    n.up(7, LinkKind::Lan);
    n.run(500);
    let made = |n: &mut Net| n.live(A).exchange.links[&7].offer.made.as_ref().map(|m| (m.at_ms, m.real.as_ref().map(|r| r.2)));
    let at = n.now();
    assert_eq!(made(&mut n), Some((at, Some(true))), "sealed and committed");
    assert!(n.frames(A, 7).is_empty());
    n.run(250);
    assert!(n.frames(A, 7).is_empty());
    n.run(250);
    assert_eq!(n.frames(A, 7).len(), 1);
    // an engine that was held up makes it late, and it still waits for its commit
    let r = n.claims(Some(B), 8);
    n.up_to(A, 8, NODE_X, LinkKind::Lan, Far::Other(r, vec![]));
    n.sleep(1_750);
    n.run(250);
    assert!(n.frames(A, 8).is_empty());
    n.run(ms(EXCHANGE_ANSWER_LATEST));
    assert_eq!(n.frames(A, 8).iter().map(|f| f.0).collect::<Vec<_>>(), vec![2_250, ms(EXCHANGE_ANSWER_LATEST)]);
}

/// The first two `Flow` frames on a link that isn't bound are tried, and no other: a third that a
/// session would open is not read, so a neighbour gets two tries out of a link.
#[test]
fn a_third_frame_is_not_tried() {
    let mut n = Net::new("ex-third", 730);
    let r = n.claims(None, 51);
    n.up_to(A, 51, NODE_X, LinkKind::Lan, Far::Other(r, vec![]));
    let good = n.sealed_for(A);
    let b = n.key(B);
    for k in 0..2 {
        assert!(!n.live(A).typing_rx.contains_key(&b.0), "{k}");
        let j = junk(&mut n.rng);
        n.give(A, 51, flow(&j));
    }
    let before = n.live(A).dev.save();
    n.give(A, 51, flow(&good));
    assert_eq!(n.live(A).dev.save(), before, "not read");
    // control: it was good, and is a first frame elsewhere
    let r = n.claims(None, 52);
    n.up_to(A, 52, NODE_X, LinkKind::Lan, Far::Other(r, vec![]));
    n.give(A, 52, flow(&good));
    assert_ne!(n.live(A).dev.save(), before);
    assert!(n.live(A).typing_rx.contains_key(&b.0));
}

/// On the internet the filter counts for nothing: an anchor's has the tags of all it serves. Before
/// B's node key is known, and on every link that isn't to it, the offer is made up, and it costs B
/// no wait.
#[test]
fn on_the_internet_an_offer_goes_to_the_node_key_that_the_device_has_published() {
    let mut n = Net::new("ex-node", 740);
    let (b, bn) = (n.key(B), n.p.m.node);
    let r = n.claims(Some(B), 61);
    n.up_to(A, 61, NODE_X, LinkKind::Internet, Far::Other(r, vec![]));
    n.run(4_000);
    n.found(A, bn);
    let r = n.claims(Some(B), 62);
    n.up_to(A, 62, NODE_X, LinkKind::Internet, Far::Other(r, vec![]));
    n.run(4_000);
    assert_eq!((n.told(A, 61), n.told(A, 62)), (None, None));
    assert!(n.live(A).exchange.waits.is_empty());
    // a neighbour that claims B's tags holds B's own node back in nothing
    let r = n.claims(Some(B), 63);
    n.up_to(A, 63, NODE_X, LinkKind::Lan, Far::Other(r, vec![]));
    n.run(4_000);
    assert_eq!(n.told(A, 63), Some(b));
    n.up(7, LinkKind::Internet);
    n.run(1_000);
    assert_eq!(n.told(A, 7), Some(b));
    n.run(2_000);
    assert_eq!(n.bound(A), vec![(7, b)]);
    // B is blocked: nothing more goes to it
    n.down(7);
    n.live(A).dev.block(b.0);
    n.up(8, LinkKind::Internet);
    n.run(4_000);
    assert_eq!(n.told(A, 8), None);
}

/// The internet node says whose a link is in an event of its own too (`ContactEndpoint`), and a busy
/// device may read that only after its one offer was made. So the link's own event names the contact
/// (`LinkEvent::Up`). Found by M6 under load (`docs/reports/M5a.md`): A had links to its three mailboxes
/// and one was bound, so the other two got no backup for as long as the links were up.
#[test]
fn a_link_is_proven_also_if_its_contact_is_found_after_the_offer() {
    let mut n = Net::new("ex-late", 741);
    let (a, b, bn) = (n.key(A), n.key(B), n.p.m.node);
    n.up_named(7, vec![b]);
    n.run(1_500);
    n.found(A, bn);
    n.run(2_500);
    assert_eq!((n.bound(A), n.bound(B)), (vec![(7, b)], vec![(7, a)]));
    n.down(7);
    // the name holds for that link alone, and only for a contact's device: not for this device, nor
    // for one that is no contact, and not for one that is blocked
    n.live(A).contact_node.clear();
    for (id, whose) in [(8, vec![]), (9, vec![a, ([0x77; 32], [7; 16])])] {
        n.up_named(id, whose);
        n.run(5_000);
        assert_eq!((n.told(A, id), n.bound(A)), (None, vec![]));
        n.down(id);
    }
    n.p.clock.0.fetch_add(ms(OFFER_WAIT_MIN), Ordering::Relaxed);
    n.live(A).dev.block(b.0);
    n.up_named(10, vec![b]);
    n.run(5_000);
    assert_eq!((n.told(A, 10), n.bound(A)), (None, vec![]), "blocked");
}

/// Orch's condition (8199126055): the same with an engine that is held up for 5 s, before it reads that
/// the link is up or after, at the end that dialed or at the other one.
#[test]
fn a_link_is_proven_also_if_an_engine_is_held_up() {
    for (k, (who, first)) in [(A, true), (A, false), (B, true), (B, false)].into_iter().enumerate() {
        let mut n = Net::new(&format!("ex-held-{k}"), 760 + 10 * k as u64);
        let (a, b) = (n.key(A), n.key(B));
        let (an, bn) = (n.p.e.node, n.p.m.node);
        for i in [A, B] {
            n.far.insert((i, 7), Far::Peer);
        }
        n.up_ms.insert(7, n.now());
        let up = |n: &mut Net, i: usize| if i == A { n.p.e.up_of(7, bn, LinkKind::Internet, vec![b]) } else { n.p.m.up(7, an, LinkKind::Internet) };
        up(&mut n, 1 - who);
        if !first {
            up(&mut n, who);
        }
        n.pause(who);
        n.carry();
        n.run(5_000);
        if first {
            up(&mut n, who);
        }
        n.resume(who);
        n.run(5_000);
        assert_eq!((n.bound(A), n.bound(B)), (vec![(7, b)], vec![(7, a)]), "engine {who}, before the link {first}");
    }
}

/// A clock that is set back holds no frame back.
#[test]
fn a_clock_set_back_holds_nothing_back() {
    let mut n = Net::new("ex-clock", 750);
    let r = n.claims(Some(B), 71);
    n.up_to(A, 71, NODE_X, LinkKind::Lan, Far::Other(r, vec![]));
    n.run(500);
    n.p.clock.0.fetch_sub(2 * HOUR, Ordering::Relaxed);
    n.up_ms.insert(71, n.up_ms[&71] - 2 * HOUR);
    n.run(ms(EXCHANGE_ANSWER_LATEST) + 1_000);
    let at: Vec<u64> = n.frames(A, 71).iter().map(|f| f.0).collect();
    // the tick that sees the new time counts as none
    assert_eq!(at, vec![1_250, ms(EXCHANGE_ANSWER_LATEST) + 250]);
    let now = n.now();
    let b = n.key(B);
    let w = &n.live(A).exchange.waits[&(b, true)];
    assert!(w.at_ms <= now);
}

/// Orch's condition: a contact that keeps asking for more than the bucket gives loses the binding,
/// for as long as the link is up, on a LAN and on the internet. The next link after the device's bar
/// (`TOKEN_FLOOD_BAR`; orch, 8105419355) is proven as ever.
#[test]
fn a_contact_that_floods_a_link_loses_its_binding() {
    for (k, kind) in [LinkKind::Lan, LinkKind::Internet].into_iter().enumerate() {
        let mut n = Net::new(&format!("ex-flood-{k}"), 760 + 10 * k as u64);
        let (a, b, bn) = (n.key(A), n.key(B), n.p.m.node);
        n.found(A, bn);
        n.up(7, kind);
        n.run(3_000);
        assert_eq!((n.bound(A), n.live(A).router.is_bound(7)), (vec![(7, b)], true));
        let l = n.live(A);
        l.handle_router(vec![ROut::Event(RouteEvent::Flooded { link: 7 })], 0, &mut TestRng::seeded(1));
        n.carry();
        assert_eq!((n.bound(A), n.live(A).router.is_bound(7)), (vec![], false));
        // B's value again, in a bundle: it binds nothing now
        let me = n.live(B).link_bind[&7].payload(&b);
        let mut v = [0u8; 16];
        v.copy_from_slice(&me[1..]);
        n.live(A).bindings_in.push((b.0, b.1, me[0] == 1, v, Some(7)));
        n.live(A).dirty = true;
        n.run(1_000);
        assert!(n.bound(A).is_empty());
        assert_eq!(n.live(A).hinted.len(), 0, "and is not answered");
        let sent = n.sent[A].len();
        n.types(A, true);
        assert_eq!(n.sent[A].len(), sent);
        n.down(7);
        n.sleep(10 * MIN);
        n.run(TICK);
        n.up(8, kind);
        n.run(4_000);
        assert_eq!((n.bound(A), n.bound(B)), (vec![(8, b)], vec![(8, a)]), "{kind:?}");
    }
}

/// A contact's bound LAN link keeps the token bucket, as an own device's does; its internet link has
/// none.
#[test]
fn a_bound_lan_link_keeps_its_token_bucket() {
    let mut n = Net::new("ex-bucket", 780);
    let bn = n.p.m.node;
    n.found(A, bn);
    n.up(7, LinkKind::Lan);
    n.up(8, LinkKind::Internet);
    n.run(4_000);
    assert_eq!(n.bound(A).len(), 2);
    let r = &n.live(A).router;
    assert_eq!((r.has_bucket(7), r.has_bucket(8)), (true, false));
}

/// What the engines do off their threads (bundles built, postage found) comes back to them here.
struct Work([mpsc::UnboundedReceiver<EngineInput>; 2]);

impl Work {
    fn new(n: &mut Net) -> Work {
        let w = [A, B].map(|i| {
            let (me, r) = mpsc::unbounded_channel();
            n.side(i).e.me = me;
            let l = n.live(i);
            l.building.clear();
            l.building_env.clear();
            l.building_direct.clear();
            l.stamping.clear();
            // a new worker, which answers here
            l.stamps = Arc::default();
            r
        });
        let mut w = Work(w);
        w.done(n);
        w
    }
    /// Nothing is being built any more, and what was built has gone.
    fn done(&mut self, n: &mut Net) {
        loop {
            let mut any = false;
            for i in [A, B].into_iter().filter(|i| n.paused[*i].is_none()).collect::<Vec<_>>() {
                n.side(i).e.commit_and_release();
                let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
                while !(n.live(i).building.is_empty() && n.live(i).stamping.is_empty()) && std::time::Instant::now() < end {
                    match self.0[i].try_recv() {
                        Ok(EngineInput::Tick) => {}
                        Ok(x) => {
                            n.side(i).e.input(x);
                            n.side(i).e.commit_and_release();
                            any = true;
                        }
                        Err(_) => std::thread::sleep(std::time::Duration::from_millis(1)),
                    }
                }
            }
            n.carry();
            if !any {
                return;
            }
        }
    }
}

impl Net {
    fn messages(&mut self, i: usize) -> i64 {
        self.live(i).store.conn().query_row("SELECT count(*) FROM message WHERE content_type = 1", [], |r| r.get(0)).unwrap()
    }
    fn says(&mut self, w: &mut Work, i: usize, text: &str) {
        let to = conv_of(&self.key(1 - i).0);
        self.side(i).e.input(EngineInput::Command(1, Command::SendText { conv: ConvId(to), text: text.into(), reply_to: None, preview: None }));
        w.done(self);
    }
    /// How long a text of engine `i`'s takes to the other one, up to two minutes.
    fn text_takes(&mut self, w: &mut Work, i: usize, text: &str) -> u64 {
        let (had, from) = (self.messages(1 - i), self.now());
        self.says(w, i, text);
        loop {
            w.done(self);
            let took = self.now() - from;
            if self.messages(1 - i) > had || took >= 120_000 {
                return took;
            }
            self.run(TICK);
        }
    }
}

/// Two contacts on one LAN, and a stranger there who comes on new links to B alone, with two junk
/// frames on each. He uses up what B's unproven links may bring together, so B doesn't read A's
/// offer. A has B's offer, and its own has gone: is the link bound at one end only, and what does
/// that cost A's messages?
#[test]
fn a_stranger_who_uses_up_the_tries_leaves_no_link_bound_at_one_end() {
    for stranger in [false, true] {
        let mut n = Net::new(&format!("rb-one-end-{stranger}"), 900 + u64::from(stranger));
        let mut w = Work::new(&mut n);
        n.up(7, LinkKind::Lan);
        if stranger {
            // 64 links at once, then two new ones a second for 4 s
            for k in 0..80u64 {
                let at = if k < 64 { TICK } else { 2 * TICK + (k - 64) * TICK };
                let says = vec![(at, junk(&mut n.rng)), (at, junk(&mut n.rng))];
                let far = Far::Other(n.claims(None, 100 + k), says);
                n.up_to(B, 100 + k, [100 + k as u8; 32], LinkKind::Lan, far);
            }
        }
        n.run(5_000);
        w.done(&mut n);
        let (at_a, at_b) = (n.bound(A).len(), n.bound(B).len());
        for k in 0..80u64 {
            if stranger {
                n.down(100 + k);
            }
        }
        let took: Vec<u64> = (0..3).map(|k| n.text_takes(&mut w, A, &format!("text {k}"))).collect();
        eprintln!("REVIEW stranger {stranger}: bound at A {at_a}, at B {at_b}; three texts of A's took {took:?} ms");
        assert_eq!(at_a, at_b, "stranger {stranger}: bound at both ends or at none");
        assert!(took.iter().all(|t| *t < 5_000), "stranger {stranger}: {took:?}");
    }
}

/// B takes the binding away since A asks for too much, and A isn't told. What do A's next messages
/// cost, long after?
#[test]
fn a_sender_whose_link_lost_its_binding_does_not_wait_with_every_message() {
    let mut n = Net::new("rb-flood", 920);
    let mut w = Work::new(&mut n);
    let (an, bn) = (n.p.e.node, n.p.m.node);
    n.found(A, bn);
    n.found(B, an);
    n.up(7, LinkKind::Internet);
    n.run(4_000);
    assert_eq!((n.bound(A).len(), n.bound(B).len()), (1, 1));
    let before = n.text_takes(&mut w, A, "before");
    n.live(B).handle_router(vec![ROut::Event(RouteEvent::Flooded { link: 7 })], 0, &mut TestRng::seeded(1));
    n.carry();
    n.run(60_000);
    let took: Vec<u64> = (0..5).map(|k| n.text_takes(&mut w, A, &format!("after {k}"))).collect();
    eprintln!("REVIEW flood: bound at A {}, at B {}; a text took {before} ms before, {took:?} ms after", n.bound(A).len(), n.bound(B).len());
    assert!(took.iter().skip(1).all(|t| *t < 5_000), "{took:?}");
    // B reads no typing there either: each frame would cost a message key of the session for nothing
    let before = n.sent[A].len();
    n.types(A, true);
    n.types(A, false);
    assert_eq!(n.sent[A].len(), before, "no typing on a link that B hasn't bound");
}

impl Net {
    /// A new link of engine `i`'s to a stranger who says nothing by himself.
    fn stranger(&mut self, i: usize, id: u64) {
        let r = self.claims(None, id);
        self.up_to(i, id, NODE_X, LinkKind::Lan, Far::Other(r, vec![]));
    }
    /// What the unproven links of engine `i` may bring together is used up.
    fn use_up(&mut self, i: usize) {
        let now = self.now();
        let f = &mut self.live(i).flow_limit;
        let mut l = 10_000;
        while f.open(l, false, now) {
            f.missed(l, false, now);
            l += 1;
        }
    }
}

/// An envelope with the hint of `of`'s and nothing else of it.
fn same_hint(of: &[u8], rng: &mut TestRng) -> Vec<u8> {
    let mut j = junk(rng);
    j[..9].copy_from_slice(&of[..9]);
    j
}

/// Orch's answer to the review (8105419355, 1): on a link that isn't proven, a frame whose hint names
/// a session is read whatever strangers have used up, by that one session. If that one doesn't open
/// it, nothing else is tried, and it takes nothing from what strangers get either.
#[test]
fn a_frame_whose_hint_names_a_session_is_read_past_the_limit_by_that_one_alone() {
    let mut n = Net::new("ex-hint", 930);
    let (b, now) = (n.key(B), n.now());
    n.use_up(A);
    let good = n.sealed_for(A);
    n.stranger(A, 91);
    n.give(A, 91, flow(&good));
    assert!(n.live(A).typing_rx.contains_key(&b.0), "read");
    // still two frames a link at most, whatever their hint says
    let again = n.sealed_for(A);
    n.stranger(A, 92);
    for _ in 0..2 {
        let j = same_hint(&again, &mut n.rng);
        n.give(A, 92, flow(&j));
    }
    let before = n.live(A).dev.save();
    n.give(A, 92, flow(&again));
    assert_eq!(n.live(A).dev.save(), before, "a third one isn't");
    // a contact's junk with good hints, on more links than strangers have tries
    let mut n = Net::new("ex-hint-2", 940);
    let good = n.sealed_for(A);
    for id in 20..100 {
        n.stranger(A, id);
        for _ in 0..2 {
            let j = same_hint(&good, &mut n.rng);
            n.give(A, id, flow(&j));
        }
    }
    assert!(n.live(A).flow_limit.open(1, false, now), "no try with the other sessions");
    // on a proven link the limit is the link's, hint or not
    let mut n = Net::new("ex-hint-3", 950);
    n.up(7, LinkKind::Lan);
    n.run(3_000);
    assert_eq!(n.bound(A).len(), 1);
    let (good, now) = (n.sealed_for(A), n.now());
    let j = same_hint(&good, &mut n.rng);
    for _ in 0..40 {
        n.give(A, 7, flow(&j));
    }
    assert!(!n.live(A).flow_limit.open(7, true, now));
    n.give(A, 7, flow(&good));
    assert!(!n.live(A).typing_rx.contains_key(&b.0), "not read now");
}

/// The Stand-in's condition (8105451789): M uses up what B's unproven links may bring, and passes A's
/// offer on to B. If B made a commit for that one only, M would see that A and B are contacts.
#[test]
fn a_commit_shows_nothing_either_when_the_limit_is_used_up() {
    let mut n = Net::new("ex-dirty-2", 960);
    let good = n.sealed_for(A);
    n.use_up(A);
    let mut came = Vec::new();
    for (id, env) in [(83, good.clone()), (84, junk(&mut n.rng)), (85, same_hint(&good, &mut n.rng)), (86, vec![0xEE; ENVELOPE_LEN])] {
        n.stranger(A, id);
        let now = n.now();
        for _ in 0..3 {
            assert!(!n.live(A).dirty);
            n.p.e.e.link(LinkEvent::Frame { id, plain: Box::new(flow(&env).try_into().unwrap()) }, now);
            came.push(n.live(A).dirty);
            n.carry();
        }
    }
    assert_eq!(came, [[true, true, false]; 4].concat(), "a commit for each of the two, and nothing else to tell them apart");
}

impl Net {
    /// The texts of the other one's that engine `i` has.
    fn got(&mut self, i: usize) -> i64 {
        let from = self.key(1 - i).0;
        self.live(i).store.conn().query_row("SELECT count(*) FROM message WHERE content_type = 1 AND sender_account_id = ?1", [&from[..]], |r| r.get(0)).unwrap()
    }
    /// What engine `i`'s app is told from now on.
    fn listen(&mut self, i: usize) -> mpsc::UnboundedReceiver<Event> {
        let (ev, r) = mpsc::unbounded_channel();
        self.side(i).e.ev = ev;
        r
    }
    /// `ms` pass, and something comes to engine `i` on link `id` every second that says nothing about
    /// the binding: the link talks.
    fn run_talking(&mut self, i: usize, id: u64, ms: u64) {
        for _ in 0..ms / 1_000 {
            let j = flow(&junk(&mut self.rng));
            self.give(i, id, j);
            self.run(1_000);
        }
        self.run(ms % 1_000);
    }
    /// How many bundles of engine `i`'s to one device still have no postage.
    fn unstamped(&mut self, i: usize) -> usize {
        let l = self.live(i);
        let ids: Vec<Vec<u8>> = l.store.conn().prepare("SELECT bundle_id FROM outbox WHERE bundle_id IS NOT NULL AND to_device IS NOT NULL").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect();
        ids.into_iter().filter(|id| l.router.is_direct(&id[..].try_into().unwrap())).count()
    }
}

/// How often the app was told of a new message.
fn told_new(r: &mut mpsc::UnboundedReceiver<Event>) -> usize {
    std::iter::from_fn(|| r.try_recv().ok()).filter(|e| matches!(e, Event::MessageReceived { .. })).count()
}

/// Two contacts whose link 7 is bound at both ends, and their work.
fn bound_pair(name: &str, seed: u64, kind: LinkKind) -> (Net, Work) {
    let mut n = Net::new(name, seed);
    // these were handed over by `Pair::settle`: their bundles would be got twice, and never acked
    for i in [A, B] {
        n.live(i).store.conn().execute("DELETE FROM outbox", []).unwrap();
    }
    let w = Work::new(&mut n);
    let (an, bn) = (n.p.e.node, n.p.m.node);
    n.found(A, bn);
    n.found(B, an);
    n.up(7, kind);
    n.run(4_000);
    assert_eq!((n.bound(A).len(), n.bound(B).len()), (1, 1));
    (n, w)
}

/// B took the binding away and goes on writing to A, with postage. A's messages wait all the same,
/// so what B says that way must not count for the link: only the first of A's waits. The link talks all
/// the while, or it would be quiet between B's messages, and A's would have its postage after 2 s.
#[test]
fn a_contact_that_writes_with_postage_does_not_keep_a_lost_binding_up() {
    let (mut n, mut w) = bound_pair("ex-silent-talk", 970, LinkKind::Internet);
    n.live(B).handle_router(vec![ROut::Event(RouteEvent::Flooded { link: 7 })], 0, &mut TestRng::seeded(1));
    n.carry();
    n.says(&mut w, A, "first");
    let (had, heard) = (n.got(B), n.got(A));
    for k in 0..4 {
        n.run_talking(A, 7, 4_500);
        n.says(&mut w, B, &format!("with postage {k}"));
    }
    assert_eq!((n.got(B), n.got(A)), (had, heard + 4), "B's come, and A's waits");
    n.run(2_000);
    w.done(&mut n);
    assert_eq!((n.got(B), n.live(A).exchange.postage(7)), (had + 1, true));
    assert_eq!(n.text_takes(&mut w, A, "second"), 0);
}

/// The same when the link may be quiet between B's messages. A message of A's that meets a quiet link
/// has its postage after a few seconds. One that meets a talking link waits the 20 s, and then none
/// does any more.
#[test]
fn a_contact_that_lost_the_binding_and_seldom_writes_costs_one_message_the_long_wait_at_most() {
    let (mut n, mut w) = bound_pair("ex-silent-seldom", 970, LinkKind::Internet);
    n.live(B).handle_router(vec![ROut::Event(RouteEvent::Flooded { link: 7 })], 0, &mut TestRng::seeded(1));
    n.carry();
    n.says(&mut w, A, "first");
    let had = n.messages(B);
    let mut took = 0;
    for k in 0..4 {
        for _ in 0..18 {
            n.run(TICK);
            w.done(&mut n);
            took += if n.messages(B) == had { TICK } else { 0 };
        }
        n.says(&mut w, B, &format!("with postage {k}"));
    }
    let mut all = vec![took];
    for k in 0..4 {
        all.push(n.text_takes(&mut w, A, &format!("text {k}")));
        n.run(4_500);
        n.says(&mut w, B, &format!("again {k}"));
        w.done(&mut n);
    }
    eprintln!("each of A's messages took {all:?} ms");
    let long = all.iter().position(|t| *t >= STAMP_LATER_MS).unwrap_or(all.len());
    assert!(all.iter().all(|t| *t <= STAMP_LATER_MS + 2 * TICK) && all.iter().skip(long + 1).all(|t| *t == 0), "{all:?}");
}

/// Orch's condition (8105419355, 1): the other end is only slow, or its app is paused. Every message
/// arrives, later, and none is shown twice. Nothing comes on the link after a message without postage,
/// so what waits there gets its postage, one after the other, and later ones have it at once; but both
/// ends keep the link bound, and once the peer is back nothing waits, in either direction.
#[test]
fn a_peer_whose_app_is_paused_gets_everything_once() {
    for (k, kind) in [LinkKind::Lan, LinkKind::Internet].into_iter().enumerate() {
        let (mut n, mut w) = bound_pair(&format!("ex-paused-{k}"), 980 + 10 * k as u64, kind);
        // the first message brings more with it, both ways
        n.text_takes(&mut w, A, "before");
        n.run(2_000);
        w.done(&mut n);
        n.run(2_000);
        assert_eq!((n.unstamped(A), n.unstamped(B)), (0, 0), "all is acked");
        let (a, b, had) = (n.key(A), n.key(B), n.got(B));
        let mut told = n.listen(B);
        // for less than the wait: nothing changes
        n.pause(B);
        n.says(&mut w, A, "one");
        n.run(1_750);
        assert_eq!(n.unstamped(A), 1, "{kind:?}: not before the wait is over");
        n.resume(B);
        n.run(TICK);
        assert_eq!((n.got(B), n.bound(A)), (had + 1, vec![(7, b)]), "{kind:?}");
        // for more
        n.pause(B);
        // rows whose bundles are acked are still in the list, and take none of the time
        let now = n.now();
        n.live(A).direct_rows.extend((-9..0).map(|r| (r, (vec![7], now))));
        n.says(&mut w, A, "two");
        n.says(&mut w, A, "three");
        n.run(1_750);
        w.done(&mut n);
        assert_eq!(n.unstamped(A), 2, "{kind:?}: not before the wait is over");
        n.run(TICK);
        w.done(&mut n);
        assert_eq!(n.unstamped(A), 1, "{kind:?}: one after the other");
        n.run(TICK);
        w.done(&mut n);
        n.says(&mut w, A, "four");
        assert_eq!(n.unstamped(A), 0, "{kind:?}: and later ones at once");
        n.run(30_000);
        w.done(&mut n);
        assert_eq!(n.got(B), had + 1);
        n.resume(B);
        n.run(TICK);
        w.done(&mut n);
        assert_eq!((n.text_takes(&mut w, B, "back"), n.text_takes(&mut w, A, "five")), (0, 0), "{kind:?}: at once");
        n.run(60_000);
        w.done(&mut n);
        assert_eq!(n.got(B), had + 5, "{kind:?}: all are there");
        assert_eq!(told_new(&mut told), 5, "{kind:?}: and each was shown once");
        // what was built meanwhile went just now
        n.run(TICK);
        assert_eq!(n.unstamped(A), 0, "{kind:?}");
        assert_eq!((n.bound(A), n.bound(B)), (vec![(7, b)], vec![(7, a)]), "{kind:?}");
    }
}

/// This device itself sleeps while the peer's answer is under way: that time says nothing about the
/// link, and costs no postage.
#[test]
fn an_own_pause_makes_no_link_quiet() {
    let (mut n, mut w) = bound_pair("ex-own-pause", 995, LinkKind::Internet);
    n.pause(B);
    n.says(&mut w, A, "one");
    n.pause(A);
    n.resume(B);
    n.run(10_000);
    // the first thing that A does is a tick; then it reads what came
    let waits = n.paused[A].take().unwrap();
    assert!(!waits.is_empty(), "control: B has answered");
    let now = n.now();
    n.side(A).e.tick(now);
    n.side(A).e.commit_and_release();
    assert!(n.live(A).stamping.is_empty() && !n.live(A).exchange.quiet(7));
    for (id, pt) in waits {
        n.give(A, id, pt);
    }
    n.carry();
    assert_eq!(n.unstamped(A), 0, "it is acked");
}

/// One message got lost, but the link shows since then that the other end has it bound: a message
/// without postage was acked, or came, or the device typed. Then the binding stays.
#[test]
fn a_link_that_shows_that_it_is_bound_stays_so() {
    for how in 0..3 {
        let (mut n, mut w) = bound_pair(&format!("ex-shown-{how}"), 1_000 + 10 * how, LinkKind::Internet);
        // the first message brings more with it, both ways
        n.text_takes(&mut w, A, "before");
        n.run(2_000);
        w.done(&mut n);
        n.run(2_000);
        assert_eq!((n.unstamped(A), n.unstamped(B)), (0, 0), "all is acked");
        let (b, had) = (n.key(B), n.got(B));
        n.lost = true;
        n.says(&mut w, A, "lost");
        n.lost = false;
        n.run(5_000);
        assert_eq!(n.got(B), had, "control: it is lost");
        match how {
            0 => assert_eq!(n.text_takes(&mut w, A, "acked"), 0),
            1 => assert_eq!(n.text_takes(&mut w, B, "without postage"), 0),
            _ => n.types(B, true),
        }
        n.run(16_000);
        w.done(&mut n);
        assert_eq!(n.got(B), had + 1 + i64::from(how == 0), "{how}: it came with its postage");
        assert_eq!(n.bound(A), vec![(7, b)], "{how}");
        let at_b = n.bound(B).len();
        assert_eq!((n.text_takes(&mut w, A, "after"), at_b), (0, 1), "{how}");
    }
}

/// A bundle that was moved to this link from one that went down is no sign against it: it had not
/// gone here for the whole wait.
#[test]
fn a_message_that_moved_to_a_new_link_does_not_end_its_binding() {
    let (mut n, mut w) = bound_pair("ex-moved", 1_030, LinkKind::Internet);
    let b = n.key(B);
    n.lost = true;
    n.says(&mut w, A, "moved");
    // the link talks: on a quiet one it would have its postage by now
    n.run_talking(A, 7, 15_000);
    n.lost = false;
    n.up(8, LinkKind::Internet);
    n.run_talking(A, 7, 4_000);
    assert_eq!(n.bound(A).len(), 2);
    n.lost = true;
    n.down(7);
    assert!(n.live(A).direct_rows.values().all(|(l, _)| l == &[8]) && !n.live(A).direct_rows.is_empty(), "control: it moved");
    n.run_talking(A, 8, 1_500);
    w.done(&mut n);
    assert!(n.live(A).direct_rows.is_empty(), "control: its time is over");
    assert_eq!((n.bound(A), n.live(A).exchange.postage(8)), (vec![(8, b)], false));
}

/// Orch's condition (8105419355, 1): after `Flooded` no link of that device is bound for 10 minutes,
/// so that a new link doesn't bring it another 10 s of flood; and none that it had already keeps its
/// binding. The clock's step back doesn't make the bar longer.
#[test]
fn a_device_that_floods_is_barred_on_every_link_for_ten_minutes() {
    let mut n = Net::new("ex-bar", 1_040);
    let (a, b, an, bn) = (n.key(A), n.key(B), n.p.e.node, n.p.m.node);
    n.found(A, bn);
    n.found(B, an);
    n.up(7, LinkKind::Internet);
    n.up(8, LinkKind::Lan);
    n.run(4_000);
    assert_eq!((n.bound(A).len(), n.bound(B).len()), (2, 2));
    let start = n.now();
    n.live(B).handle_router(vec![ROut::Event(RouteEvent::Flooded { link: 7 })], start, &mut TestRng::seeded(1));
    n.carry();
    assert!(n.bound(B).is_empty(), "on no link of it");
    n.down(7);
    n.down(8);
    // B's frames stay as they are for everybody, and no value of its goes
    let try_one = |n: &mut Net, id: u64, kind| {
        n.up(id, kind);
        n.run(4_000);
        assert_eq!(n.frames(B, id), vec![(1_000, ENVELOPE_LEN, 0x11), (2_000, ENVELOPE_LEN, 0x11)]);
        let got = (n.told(B, id), n.bound(A).len(), n.bound(B).len());
        n.down(id);
        got
    };
    assert_eq!(try_one(&mut n, 9, LinkKind::Internet), (None, 0, 0));
    assert_eq!(try_one(&mut n, 10, LinkKind::Lan), (None, 0, 0));
    // nor does a stamped value of A's bind one
    n.up(11, LinkKind::Lan);
    let p = n.live(A).link_bind[&11].payload(&a);
    let mut v = [0u8; 16];
    v.copy_from_slice(&p[1..]);
    n.live(B).bindings_in.push((a.0, a.1, p[0] == 1, v, Some(11)));
    n.live(B).dirty = true;
    n.run(1_000);
    assert!(n.bound(B).is_empty() && n.live(B).hinted.is_empty());
    n.down(11);
    // until its end, to the tick
    let now = n.now();
    n.sleep(start + 10 * MIN - 2 * TICK - now);
    n.run(TICK);
    assert!(n.live(B).exchange.flooder(&a));
    n.run(TICK);
    assert!(!n.live(B).exchange.flooder(&a));
    // A's offers had no answer in that time, so B's binds the next one
    assert_eq!(try_one(&mut n, 12, LinkKind::Lan), (Some(a), 1, 1));
    let _ = b;
    // a clock set back takes the bar with it
    let now = n.now();
    n.live(B).exchange.flooders.insert(a, now);
    n.p.clock.0.fetch_sub(2 * HOUR, Ordering::Relaxed);
    n.run(TICK);
    assert!(n.live(B).exchange.flooder(&a));
    n.sleep(10 * MIN);
    n.run(TICK);
    assert!(!n.live(B).exchange.flooder(&a));
}

impl Net {
    /// As `resume`, but all that waited is read in one step of the engine, as `Engine::run` takes up
    /// to 256 inputs for one commit.
    fn resume_at_once(&mut self, i: usize) {
        let now = self.now();
        for (id, pt) in self.paused[i].take().unwrap() {
            let n = if i == A { &mut self.p.e } else { &mut self.p.m };
            n.e.link(LinkEvent::Frame { id, plain: Box::new(pt.try_into().unwrap()) }, now);
        }
        self.carry();
    }
    /// The clocks of both are set back by `ms`.
    fn set_back(&mut self, ms: u64) {
        self.p.clock.0.fetch_sub(ms, Ordering::Relaxed);
        self.up_ms.values_mut().for_each(|t| *t -= ms);
    }
}

/// B's value and what B sends right behind it on the link come to A in one step, before the commit
/// that binds the link at A. Whoever proved the link is read there, past the two frames of a link that
/// isn't proven.
#[test]
fn what_comes_in_one_step_with_the_peers_value_is_read() {
    let mut n = Net::new("ex-behind", 1_060);
    let (a, b) = (n.key(A), n.key(B));
    // B's offer is made up, so its answer brings its value
    let now = n.now();
    n.live(B).exchange.offered(a, true, NODE_X, now);
    n.up(7, LinkKind::Lan);
    n.run(1_000);
    assert_eq!((n.told(A, 7), n.told(B, 7)), (Some(b), None));
    n.pause(A);
    n.run(1_000);
    assert_eq!(n.bound(B), vec![(7, a)], "control: B may use it");
    n.types(B, true);
    n.types(B, false);
    n.types(B, true);
    n.resume_at_once(A);
    assert_eq!(n.bound(A), vec![(7, b)]);
    assert!(n.live(A).typing_rx.contains_key(&b.0), "all three are read");
    // but not once the link has lost its binding
    n.types(B, false);
    assert!(!n.live(A).typing_rx.contains_key(&b.0));
    n.live(A).handle_router(vec![ROut::Event(RouteEvent::Flooded { link: 7 })], 0, &mut TestRng::seeded(1));
    n.carry();
    n.types(B, true);
    assert!(n.bound(A).is_empty() && !n.live(A).typing_rx.contains_key(&b.0));
}

/// A message without postage waits for its ack by the clock, and a lost link for its replacement: not
/// longer when the clock is set back.
#[test]
fn a_clock_set_back_does_not_hold_a_message_without_postage() {
    let (mut n, mut w) = bound_pair("ex-clock-2", 1_070, LinkKind::Internet);
    let b = n.key(B);
    n.lost = true;
    n.says(&mut w, A, "lost");
    n.lost = false;
    assert!(n.unstamped(A) > 0);
    let now = n.now();
    n.live(A).lost_bound.insert(99, (b, now));
    n.set_back(2 * HOUR);
    n.run_talking(A, 7, REBIND_MS + 2 * TICK);
    let now = n.now();
    assert!(n.live(A).lost_bound.values().all(|(_, t)| *t <= now));
    assert!(n.unstamped(A) > 0, "control: the link talks, so it waits for the whole time");
    n.run_talking(A, 7, STAMP_LATER_MS);
    w.done(&mut n);
    assert_eq!(n.unstamped(A), 0, "it has its postage");
    assert!(n.live(A).lost_bound.is_empty());
}

/// B is blocked, unblocked and joins again, while its link to A stays up all the time: the link was
/// proven before, and is bound again at both ends, not at one.
#[test]
fn a_contact_that_joins_again_on_the_same_link_is_bound_at_both_ends() {
    for (k, inviter) in [A, B].into_iter().enumerate() {
        let (mut n, mut w) = bound_pair(&format!("ex-rejoin-{k}"), 1_080 + 10 * k as u64, LinkKind::Lan);
        let (a, b) = (n.key(A), n.key(B));
        // what the pair still had to say is said
        for _ in 0..4 {
            n.run(2_000);
            w.done(&mut n);
        }
        let mut told = [n.listen(A), n.listen(B)];
        let conv = ConvId(conv_of(&b.0));
        n.side(A).e.input(EngineInput::Command(1, Command::Block { conv }));
        n.carry();
        assert!(n.bound(A).is_empty() && n.far.contains_key(&(A, 7)), "control: a stranger's, and up");
        n.side(A).e.input(EngineInput::Command(2, Command::Unblock { conv }));
        n.carry();
        n.side(inviter).e.input(EngineInput::Command(3, Command::CreateInvite { reusable: false }));
        n.carry();
        let link = std::iter::from_fn(|| told[inviter].try_recv().ok()).find_map(|e| if let Event::InviteCreated { link, .. } = e { Some(link) } else { None }).unwrap();
        n.side(1 - inviter).e.input(EngineInput::Command(4, Command::OpenInvite { link }));
        // no tick while postage is sought: that takes no time here
        let busy = |n: &mut Net, i| {
            let l = n.live(i);
            !(l.building.is_empty() && l.stamping.is_empty() && l.pending_requests.is_empty())
        };
        let (from, end) = (n.now(), std::time::Instant::now() + std::time::Duration::from_secs(120));
        while n.now() < from + 15_000 && std::time::Instant::now() < end {
            for i in [A, B] {
                while let Ok(x) = w.0[i].try_recv() {
                    n.side(i).e.input(x);
                    n.side(i).e.commit_and_release();
                }
            }
            if busy(&mut n, A) || busy(&mut n, B) {
                n.carry();
                std::thread::sleep(std::time::Duration::from_millis(1));
            } else {
                n.run(TICK);
            }
        }
        assert_eq!((n.bound(A), n.bound(B)), (vec![(7, b)], vec![(7, a)]), "inviter {inviter}");
        for (i, k) in [(A, b), (B, a)] {
            assert!(n.live(i).contacts.contains_key(&k.0), "{inviter} invited, and each has the other's identity");
        }
    }
}

/// B walks out of the Wi-Fi: the LAN link stays up at both ends for up to `LINK_IDLE_TIMEOUT` (30 s),
/// but nothing gets through on it. With the exchange that link is bound, so A's message goes there
/// without postage. How long until it has its postage, and so can go to an anchor; and how long until it
/// arrives if there is a second bound link, over the internet, newer or older than the dead one?
#[test]
fn a_message_to_a_device_that_has_just_left_does_not_wait_on_the_dead_link() {
    let mut bad = Vec::new();
    // alone: until the message has its postage
    let (mut n, mut w) = bound_pair("rb-left", 1_100, LinkKind::Lan);
    n.run(5_000);
    n.dead.insert(7);
    n.run(1_000);
    let from = n.now();
    n.says(&mut w, A, "are you there?");
    while n.unstamped(A) > 0 && n.now() - from < 60_000 {
        n.run(TICK);
        w.done(&mut n);
    }
    let first = n.now() - from;
    let from = n.now();
    n.says(&mut w, A, "hello?");
    while n.unstamped(A) > 0 && n.now() - from < 60_000 {
        n.run(TICK);
        w.done(&mut n);
    }
    eprintln!("REVIEW left: postage after {first} ms, the next one's after {} ms", n.now() - from);
    if first > 3_000 {
        bad.push(format!("alone {first} ms"));
    }
    // with a second bound link
    for (k, (old, new)) in [(LinkKind::Lan, LinkKind::Internet), (LinkKind::Internet, LinkKind::Lan)].into_iter().enumerate() {
        let (mut n, mut w) = bound_pair(&format!("rb-left-{k}"), 1_110 + 10 * k as u64, old);
        n.up(8, new);
        n.run(5_000);
        assert_eq!((n.bound(A).len(), n.bound(B).len()), (2, 2));
        n.dead.insert(if old == LinkKind::Lan { 7 } else { 8 });
        n.run(1_000);
        let took: Vec<u64> = (0..3).map(|k| n.text_takes(&mut w, A, &format!("text {k}"))).collect();
        eprintln!("REVIEW left, {old:?} link older: the LAN link is dead, three texts took {took:?} ms");
        if took.iter().any(|t| *t > 3_000) {
            bad.push(format!("{old:?} older {took:?}"));
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// A long message has many pieces. On a dead link each needs its postage, and the sender may be gone
/// a few seconds later: they don't wait for one another. A link that speaks again after the first
/// one's costs no more than that.
#[test]
fn a_long_message_on_a_dead_link_has_all_its_postage_soon() {
    // the message's own pieces alone: now and then an address key set goes beside them
    let direct = |n: &mut Net| {
        let l = n.live(A);
        let sql = "SELECT o.bundle_id FROM outbox o JOIN message m ON m.conv_id = o.conv_id AND m.message_id = o.message_id WHERE o.bundle_id IS NOT NULL AND m.content_type = ?1";
        let ids: Vec<Vec<u8>> = l.store.conn().prepare(sql).unwrap().query_map([ctype::TEXT], |r| r.get(0)).unwrap().flatten().collect();
        ids.into_iter().filter(|id| l.router.is_direct(&id[..].try_into().unwrap())).count()
    };
    for speaks in [false, true] {
        let (mut n, mut w) = bound_pair(&format!("ex-long-{speaks}"), 1_300 + u64::from(speaks), LinkKind::Lan);
        n.run(5_000);
        n.pause(B);
        let (from, before) = (n.now(), direct(&mut n));
        n.says(&mut w, A, &"a long message ".repeat(900));
        let all = direct(&mut n);
        assert!(before == 0 && all > 30, "control: {all} pieces without postage, {before} before");
        if speaks {
            // the link was only slow: it takes one postage to find out
            n.run(2_000);
            w.done(&mut n);
            assert_eq!(direct(&mut n) + 1, all, "of {all}");
            n.resume(B);
            assert!(n.live(A).exchange.quiet_batches().is_empty(), "and no more once it speaks");
            continue;
        }
        while direct(&mut n) > 0 && n.now() - from < 60_000 {
            n.run(TICK);
            w.done(&mut n);
        }
        let took = n.now() - from;
        eprintln!("REVIEW long: {all} pieces have their postage after {took} ms");
        assert!(took < 5_000, "{took} ms for {all} pieces");
    }
}

/// The same with an identity object of many pieces that went just before: what the user wrote gets its
/// postage first.
#[test]
fn on_a_dead_link_a_message_has_its_postage_before_an_identity() {
    let (mut n, mut w) = bound_pair("ex-long-id", 1_320, LinkKind::Lan);
    n.run(5_000);
    n.pause(B);
    let (b, now) = (n.key(B), n.now());
    assert!(n.live(A).identity_to_device(&b.0, &b.1, ctype::PREKEY, vec![7; 12_000], now, &mut TestRng::seeded(5)));
    w.done(&mut n);
    n.says(&mut w, A, &"a long message ".repeat(300));
    let direct = |n: &mut Net, shown: bool| {
        let l = n.live(A);
        let sql = "SELECT bundle_id FROM outbox o WHERE bundle_id IS NOT NULL AND ?1 = EXISTS (SELECT 1 FROM message m WHERE m.conv_id = o.conv_id AND m.message_id = o.message_id AND m.content_type < ?2)";
        let ids: Vec<Vec<u8>> = l.store.conn().prepare(sql).unwrap().query_map(params![shown, ctype::MANIFEST], |r| r.get(0)).unwrap().flatten().collect();
        ids.into_iter().filter(|id| l.router.is_direct(&id[..].try_into().unwrap())).count()
    };
    let (text, id) = (direct(&mut n, true), direct(&mut n, false));
    assert!(text > 10 && id > 20, "control: {text} pieces of the text, {id} of the identity");
    let from = n.now();
    while direct(&mut n, true) > 0 && n.now() - from < 60_000 {
        n.run(TICK);
        w.done(&mut n);
    }
    let left = direct(&mut n, false);
    eprintln!("REVIEW long: {text} pieces of the text have their postage after {} ms, {left} of {id} others have none yet", n.now() - from);
    assert!(left > id / 2, "{left} of {id}");
}

/// Review: the same promise with postage after `LINK_QUIET_MS` already. The peer's app is paused for 3 s,
/// or for a minute, while three messages are written: each comes, and is shown, once.
#[test]
fn a_paused_peer_gets_each_message_once_also_when_postage_comes_early() {
    for (k, (pause, then)) in [(3_000, 30_000), (60_000, 30_000), (60_000, 60_000)].into_iter().enumerate() {
        for (j, kind) in [LinkKind::Lan, LinkKind::Internet].into_iter().enumerate() {
            let (mut n, mut w) = bound_pair(&format!("ex-early-{k}-{j}"), 1_200 + 10 * k as u64 + 5 * j as u64, kind);
            let had = n.got(B);
            let mut told = n.listen(B);
            n.pause(B);
            for t in ["one", "two", "three"] {
                n.says(&mut w, A, t);
            }
            n.run(pause);
            w.done(&mut n);
            let left = n.unstamped(A);
            n.resume(B);
            n.run(TICK);
            w.done(&mut n);
            let first = n.text_takes(&mut w, B, "first");
            assert_eq!(first, 0, "{pause} {kind:?}: B's goes at once, right after its pause");
            n.run(then);
            w.done(&mut n);
            let bound = (n.bound(A).len(), n.bound(B).len());
            assert_eq!((n.got(B), told_new(&mut told)), (had + 3, 3), "{pause} {kind:?}: each once");
            // what went a moment ago is not acked yet
            let now = n.now();
            assert!(n.live(A).direct_rows.values().all(|(_, at)| now - at <= TICK), "{pause} {kind:?}");
            let next = (n.text_takes(&mut w, A, "after"), n.text_takes(&mut w, B, "back"));
            println!("REVIEW paused {pause} ms, {kind:?}: {left} of 3 still without postage; {then} ms later bound {bound:?}, the next texts of A and B took {next:?} ms");
            assert_eq!((bound, next), ((1, 1), (0, 0)), "{pause} {kind:?}: nothing waits, in either direction");
        }
    }
}
