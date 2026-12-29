//! M5a (orch, issue #1): on a new link, what was there before the link waits for the peer's first
//! summary. Before, a router whose link was replaced sent the peer everything it had for it again,
//! which took the peer's tokens from the bundles it lacked.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use hp_crypto::test_rng::TestRng;
use hp_crypto::{postage_mint, tag, SecretBytes, TagKind};
use hp_route::{Case, Input, LinkId, Output, RouteEvent, RouteParams, Router, TagSource};
use hp_wire::consts::FIRST_SUMMARY_WAIT;
use hp_wire::{Bundle, BundleFields, BundleKind, FrameSize, Payload};

const T0: u64 = 1_764_000_000_000;
/// The device everything here is for.
const TO: u8 = 2;
const WAIT: u64 = FIRST_SUMMARY_WAIT.as_millis() as u64;

fn key(i: u8) -> SecretBytes<32> {
    SecretBytes::from_array([i; 32])
}

fn node(i: u8, now: u64) -> Router {
    let mut r = Router::new(RouteParams::production().with_min_postage(4, 4), now);
    r.step(Input::SetSources { own: TagSource { tag_key: key(i), device_id: [i; 16] }, duties: vec![] }, now, &mut TestRng::seeded(u64::from(i)));
    r
}

/// Bundle number `n` for device `TO`.
fn bundle(n: u16, copies: u8, now: u64) -> Bundle {
    let [x, y] = n.to_be_bytes();
    let t = |k: u8| [k, x, y, k, k, k, k, k];
    let to = tag(&key(TO), TagKind::Device(&[TO; 16]), now / 86_400_000);
    let mut payload = Box::new([0u8; 408]);
    payload[..2].copy_from_slice(&[x, y]);
    let mut b = Bundle::new(
        BundleKind::Msg,
        BundleFields { priority: 2, hops_left: 31, copies, expiry: (now / 60_000) as u32 + 72 * 60, postage_nonce: [0; 8], tags: [to, t(1), t(2), t(3), t(4)], payload: Payload::Sealed(payload) },
    )
    .unwrap();
    b.set_postage_nonce(postage_mint(b.bundle_id(), 4).unwrap());
    b
}

/// A frame on its way: when it arrives, the end it goes to, its link and the plaintext.
type Flying = (u64, usize, LinkId, Vec<u8>);

/// Two routers and one link at a time, each frame `way_ms` on its way. Router 1 is device `TO`; its
/// session opens every bundle and acknowledges none (content chunks, request fragments).
struct Pair {
    r: [Router; 2],
    rng: TestRng,
    now: u64,
    way_ms: u64,
    link: Option<LinkId>,
    air: VecDeque<Flying>,
    /// Whether nothing router 0 sends arrives: router 1 shows its interest filter and, for the
    /// first 30 s, no summary.
    deaf: bool,
    /// What router 0 handed over, by link, and how long after that link came up.
    given: Vec<(LinkId, [u8; 16], u64)>,
    up_at: u64,
    /// When router 1 first got each bundle.
    got: BTreeMap<[u8; 16], u64>,
    /// What router 1 refused, and why.
    refused: Vec<(LinkId, &'static str)>,
}

impl Pair {
    fn new(way_ms: u64) -> Self {
        Self { r: [node(1, T0), node(TO, T0)], rng: TestRng::seeded(5), now: T0, way_ms, link: None, air: VecDeque::new(), deaf: false, given: vec![], up_at: T0, got: BTreeMap::new(), refused: vec![] }
    }
    /// Router 0 gets bundle `n` as its author, or as a relay over the internet.
    fn give(&mut self, author: bool, n: u16) -> [u8; 16] {
        let bundle = bundle(n, 8, self.now);
        let id = *bundle.bundle_id();
        let i = if author { Input::Own { bundle, ack_secret: None } } else { Input::OracleBundle { bundle } };
        self.r[0].step(i, self.now, &mut self.rng);
        id
    }
    fn up(&mut self, link: LinkId) {
        for r in &mut self.r {
            r.step(Input::LinkUp { link, frame: FrameSize::M, link_secret: [link as u8; 32], uplink: false, metered: false }, self.now, &mut self.rng);
        }
        self.link = Some(link);
        self.up_at = self.now;
    }
    fn down(&mut self) {
        let link = self.link.take().unwrap();
        for r in &mut self.r {
            r.step(Input::LinkDown { link }, self.now, &mut self.rng);
        }
        self.air.clear();
    }
    /// Runs for `ms`, 5 ms at a time.
    fn run(&mut self, ms: u64) {
        for _ in 0..ms / 5 {
            self.now += 5;
            if self.now.is_multiple_of(250) {
                for r in &mut self.r {
                    r.step(Input::Tick, self.now, &mut self.rng);
                }
            }
            while self.air.front().is_some_and(|f| f.0 <= self.now) {
                let (_, to, link, plaintext) = self.air.pop_front().unwrap();
                for o in self.r[to].step(Input::Frame { link, plaintext }, self.now, &mut self.rng) {
                    match o {
                        Output::ToSession { bundle_id, .. } => {
                            self.got.entry(bundle_id).or_insert(self.now);
                            self.r[to].step(Input::AckProduced { bundle_id, ack_secret: None }, self.now, &mut self.rng);
                        }
                        Output::Event(RouteEvent::Refused { reason, .. }) if to == 1 => self.refused.push((link, reason)),
                        _ => {}
                    }
                }
            }
            let Some(link) = self.link else { continue };
            for from in 0..2 {
                for o in self.r[from].step(Input::Pull { link, max_frames: 64 }, self.now, &mut self.rng) {
                    match o {
                        Output::Frame { .. } if from == 0 && self.deaf => {}
                        Output::Frame { plaintext, .. } => self.air.push_back((self.now + self.way_ms, 1 - from, link, plaintext)),
                        Output::Event(RouteEvent::Transfer { bundle_id, .. }) if from == 0 => self.given.push((link, bundle_id, self.now - self.up_at)),
                        _ => {}
                    }
                }
            }
        }
    }
    /// What router 0 handed over on `link`, and how long after the link came up.
    fn gave(&self, link: LinkId) -> Vec<([u8; 16], u64)> {
        self.given.iter().filter(|g| g.0 == link).map(|g| (g.1, g.2)).collect()
    }
}

/// The router-level form of what `hp-netsim`'s `revoke` test met (issue #1): a relay has 80 bundles
/// for its peer, which has taken them all, and a crossing dial replaces the link. 60 new ones for
/// the peer reach the relay meanwhile. They have to be the only ones it sends, and arrive at once:
/// sent again, the 80 took the 64 tokens of the peer's bucket, and at 8 a second the new ones came
/// seconds later. The peer's summary seems to list about one in 120 of the new ones; none of them may
/// wait 30 s for its next one, since this router never sent it to anybody.
#[test]
fn a_new_link_does_not_bring_back_what_the_peer_holds() {
    for (author, way_ms) in [(false, 5), (false, 100), (true, 5), (true, 100)] {
        let mut t = Pair::new(way_ms);
        let old: BTreeSet<[u8; 16]> = (0..80).map(|n| t.give(author, n)).collect();
        t.run(2_500);
        t.up(1);
        t.run(20_000);
        assert_eq!(t.got.keys().copied().collect::<BTreeSet<_>>(), old, "the peer has them all");
        assert_eq!(t.refused, vec![]);
        t.down();
        let new: BTreeSet<[u8; 16]> = (100..160).map(|n| t.give(author, n)).collect();
        t.run(2_500);
        let up = t.now;
        t.up(2);
        t.run(20_000);
        let again = t.gave(2).iter().filter(|(id, _)| old.contains(id)).count();
        let last = new.iter().map(|id| t.got.get(id).map_or(u64::MAX, |at| at - up)).max().unwrap();
        assert_eq!((again, t.refused.len()), (0, 0), "author {author}, {way_ms} ms: sent again, refused; the last new one after {last} ms");
        assert!(last <= 1_000, "author {author}, {way_ms} ms: the last new one after {last} ms");
    }
}

/// A peer that never sends a summary costs the limit and no more: then it gets everything, once.
#[test]
fn a_peer_without_a_summary_gets_what_waited_when_the_limit_is_over() {
    for author in [false, true] {
        let mut t = Pair::new(5);
        let ids: BTreeSet<[u8; 16]> = (0..5).map(|n| t.give(author, n)).collect();
        t.run(2_500);
        t.deaf = true;
        t.up(1);
        t.run(20_000);
        let gave = t.gave(1);
        assert_eq!(gave.iter().map(|g| g.0).collect::<BTreeSet<_>>(), ids);
        assert_eq!(gave.len(), 5, "each once");
        assert!(gave.iter().all(|g| g.1 == WAIT), "author {author}: {gave:?}");
    }
}

/// What becomes sendable while the first summary is awaited cannot have gone to this peer before: a new
/// own message goes at once, and another's bundle when its mix delay ends, whether the peer ever
/// sends a summary or not.
#[test]
fn a_new_bundle_does_not_wait_for_the_first_summary() {
    let mut t = Pair::new(5);
    let old = t.give(true, 0);
    t.run(2_500);
    t.deaf = true;
    t.up(1);
    t.run(500);
    let new = t.give(true, 1);
    let relayed: BTreeSet<[u8; 16]> = (2..12).map(|n| t.give(false, n)).collect();
    t.run(10_000);
    let at = |id: &[u8; 16]| t.gave(1).iter().find(|g| g.0 == *id).unwrap().1;
    assert_eq!(at(&new), 505, "in the next pull");
    assert_eq!(at(&old), WAIT);
    // the ticks that end a mix delay are 250 ms apart
    let ends: Vec<u64> = relayed.iter().map(at).collect();
    assert!(ends.iter().all(|e| *e >= 700 && *e <= 500 + 2_000 + 250), "{ends:?}");
    assert!(ends.iter().filter(|e| **e < WAIT).count() >= 3, "their mix delay is all they wait: {ends:?}");
}

/// The price: a message from before the link goes when the peer's summary is there, not its interest
/// filter. With both ends up at the same time that is once more the way of a frame.
#[test]
fn a_message_from_before_the_link_waits_one_way_more() {
    let mut t = Pair::new(100);
    let id = t.give(true, 0);
    t.run(2_500);
    t.up(1);
    t.run(5_000);
    let took = t.got[&id] - t.up_at;
    assert!(took <= 3 * 100 + 25, "{took} ms, of it 100 ms for the interest filter and 100 ms for the bundle");
}

/// Links that keep ending before a summary came do not hold a bundle for ever: their time counts
/// together.
#[test]
fn links_that_end_early_do_not_hold_a_bundle_for_ever() {
    for author in [false, true] {
        let mut t = Pair::new(5);
        let id = t.give(author, 0);
        t.run(2_500);
        t.deaf = true;
        for l in 1..=20 {
            t.up(l);
            t.run(300);
            t.down();
            t.run(100);
        }
        let first = t.given.first().copied();
        assert_eq!(first, Some((7, id, WAIT - 6 * 300)), "author {author}: on the 7th link of 300 ms");
        // it counts as sent then, and a next link's wait is a whole one again
        assert_eq!(t.given.iter().map(|g| g.0).collect::<Vec<_>>(), vec![7, 14], "author {author}");
    }
}

/// A peer that keeps its summary back must not learn from the wait what this router did with a
/// bundle, or whose it is: every bundle that was there before the link comes at the same time.
#[test]
fn the_wait_tells_a_peer_nothing() {
    let mut told = Vec::new();
    for (author, sent) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut t = Pair::new(5);
        let id = t.give(author, 0);
        t.run(2_500);
        if sent {
            t.up(1);
            t.run(1_000);
            t.down();
            assert!(t.got.contains_key(&id));
        }
        t.run(1_000);
        t.deaf = true;
        t.up(2);
        t.run(20_000);
        told.push(t.gave(2));
        assert_eq!(told[0], vec![(id, WAIT)]);
    }
    assert!(told.iter().all(|x| *x == told[0]), "{told:?}");
}

/// The frames `r` sends on `link` now, and what it hands over.
fn pulled(r: &mut Router, link: LinkId, now: u64, rng: &mut TestRng) -> (Vec<Vec<u8>>, Vec<Case>) {
    let (mut f, mut c) = (vec![], vec![]);
    for o in r.step(Input::Pull { link, max_frames: 1_000 }, now, rng) {
        match o {
            Output::Frame { plaintext, .. } => f.push(plaintext),
            Output::Event(RouteEvent::Transfer { case, .. }) => c.push(case),
            _ => {}
        }
    }
    (f, c)
}

fn take(r: &mut Router, link: LinkId, frames: Vec<Vec<u8>>, now: u64, rng: &mut TestRng) {
    for plaintext in frames {
        r.step(Input::Frame { link, plaintext }, now, rng);
    }
}

/// The copy that comes back when a link ends (M5a, after L) is decided on the other links too, and
/// one of them may be the same peer's new link, whose first summary is still on its way. The
/// peer has the bundle; it is not offered there before that summary, by any case.
#[test]
fn a_copy_that_comes_back_waits_for_the_first_summary_of_the_new_link() {
    for (on, again) in [(false, vec![Case::L]), (true, vec![])] {
        let mut rng = TestRng::seeded(6);
        let params = RouteParams::production().with_min_postage(4, 4).with_first_summary(on);
        let mut r: Vec<Router> = [1, 3, TO]
            .into_iter()
            .map(|i| {
                let mut r = Router::new(params.clone(), T0);
                r.step(Input::SetSources { own: TagSource { tag_key: key(i), device_id: [i; 16] }, duties: vec![] }, T0, &mut rng);
                r
            })
            .collect();
        let up = |r: &mut Router, link: LinkId, now: u64, rng: &mut TestRng| {
            r.step(Input::LinkUp { link, frame: FrameSize::M, link_secret: [link as u8; 32], uplink: false, metered: false }, now, rng);
        };
        let mut now = T0;
        // router 1 (C) is a neighbour of the recipient (link 9) and of router 0 (link 1)
        for (l, a, b) in [(9, 1, 2), (1, 0, 1)] {
            up(&mut r[a], l, now, &mut rng);
            up(&mut r[b], l, now, &mut rng);
        }
        let mut given = vec![];
        for k in 0..60 {
            now += 500;
            if k == 50 {
                r[0].step(Input::Own { bundle: bundle(0, 8, now), ack_secret: None }, now, &mut rng);
            }
            for x in &mut r {
                x.step(Input::Tick, now, &mut rng);
            }
            for (l, a, b) in [(9, 1, 2), (9, 2, 1), (1, 0, 1), (1, 1, 0)] {
                // the recipient's internet is dead by then: C keeps the bundle
                if l == 9 && k >= 50 {
                    continue;
                }
                let (f, c) = pulled(&mut r[a], l, now, &mut rng);
                if a == 0 {
                    given.extend(c);
                }
                take(&mut r[b], l, f, now, &mut rng);
            }
            if !given.is_empty() {
                break;
            }
        }
        assert_eq!(given, vec![Case::L], "C has every copy");
        // a crossing dial: link 2 comes up, C's first frames are there, its summary is not yet
        up(&mut r[0], 2, now, &mut rng);
        up(&mut r[1], 2, now, &mut rng);
        let first = pulled(&mut r[1], 2, now, &mut rng).0;
        take(&mut r[0], 2, first, now, &mut rng);
        for x in &mut r[..2] {
            x.step(Input::LinkDown { link: 1 }, now, &mut rng);
        }
        let (f, c) = pulled(&mut r[0], 2, now, &mut rng);
        assert_eq!(c, again, "with the rule: {on}");
        // C's summary lists it
        take(&mut r[1], 2, f, now, &mut rng);
        let f = pulled(&mut r[1], 2, now, &mut rng).0;
        take(&mut r[0], 2, f, now, &mut rng);
        assert!(pulled(&mut r[0], 2, now, &mut rng).1.is_empty());
    }
}
