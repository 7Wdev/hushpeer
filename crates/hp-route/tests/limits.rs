//! M5a, ALGORITHMS §1 and §2: an interest filter or a heard sketch that is nearly full counts as
//! none, and a router's own filter never comes near it. The forged messages come from a peer
//! that is played by the test.

use hp_crypto::test_rng::TestRng;
use hp_crypto::{postage_mint, tag, SecretBytes, TagKind};
use hp_route::filter::{bloom_build, link_salt, positions, BitFilter};
use hp_route::{Case, Input, LinkId, MailboxDuty, Output, RouteEvent, RouteParams, Router, Served, TagSource};
use hp_wire::consts::{ANSWERS_AT_ONCE, ANSWERS_WAIT_MAX, ANSWER_EVERY, FIRST_SUMMARY_WAIT, HEARD_SATURATION, INTEREST_BITS_MAX, INTEREST_BITS_PERIOD_MAX, LISTEN_TAGS_MAX, SKETCH_ANSWER_EVERY};
use hp_wire::route::{split, Hello, PositionSet, Reassembly, RouteMsg, RoutePart};
use hp_wire::{Bundle, BundleFields, BundleKind, FrameSize, Payload};

const T0: u64 = 1_785_542_400_000;
const HOUR: u64 = 3_600_000;

fn node() -> Router {
    node_with(params())
}

fn params() -> RouteParams {
    RouteParams::production().with_min_postage(4, 4)
}

fn node_with(p: RouteParams) -> Router {
    let mut r = Router::new(p, T0);
    let own = TagSource { tag_key: SecretBytes::from_array([1; 32]), device_id: [1; 16] };
    r.step(Input::SetSources { own, duties: vec![] }, T0, &mut TestRng::seeded(1));
    r
}

fn bundle(t: [u8; 8], seed: u8, copies: u8) -> Bundle {
    let tags = [t, [seed ^ 0x81; 8], [seed ^ 0x42; 8], [seed ^ 0x23; 8], [seed ^ 0x14; 8]];
    let fields = BundleFields { priority: 2, hops_left: 32, copies, expiry: (T0 / 60_000) as u32 + 72 * 60, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new([seed; 408])) };
    let mut b = Bundle::new(BundleKind::Msg, fields).unwrap();
    b.set_postage_nonce(postage_mint(b.bundle_id(), 4).unwrap());
    b
}

/// The first `n` positions from `from` on, and those of `tags`.
fn set(from: u16, n: u32, tags: &[[u8; 8]], now: u64) -> PositionSet {
    let mut f = BitFilter::new(15);
    for t in tags {
        for p in positions(t, now / HOUR) {
            f.set(p);
        }
    }
    let mut p = from;
    while f.count() < n {
        f.set(p);
        p += 1;
    }
    f.to_set()
}

/// A peer that says what the test wants.
struct Peer {
    link: LinkId,
    seq: u16,
    re: Reassembly,
}

/// What the router gave the peer.
#[derive(Default)]
struct Got {
    given: Vec<([u8; 16], Case)>,
    reach: Option<PositionSet>,
}

impl Peer {
    fn new(r: &mut Router, link: LinkId, uplink: bool, now: u64, rng: &mut TestRng) -> Self {
        r.step(Input::LinkUp { link, frame: FrameSize::S, link_secret: [link as u8; 32], uplink: false, metered: false }, now, rng);
        let mut p = Self { link, seq: 0, re: Reassembly::default() };
        p.say(r, RouteMsg::Hello(Hello { period: now / HOUR, frame_m: false, uplink, metered: false, battery: 3, store_free_kib: 1 << 20 }), now, rng);
        p
    }

    fn say(&mut self, r: &mut Router, m: RouteMsg, now: u64, rng: &mut TestRng) -> Vec<u32> {
        let mut ignored = Vec::new();
        for part in split(&m, self.seq, FrameSize::S.cap()).unwrap() {
            let plaintext = hp_wire::Frame::Control(part.encode().unwrap()).encode(FrameSize::S).unwrap();
            for o in r.step(Input::Frame { link: self.link, plaintext }, now, rng) {
                if let Output::Event(RouteEvent::InterestIgnored { bits, .. }) = o {
                    ignored.push(bits);
                }
            }
        }
        self.seq += 1;
        ignored
    }

    fn interest(&mut self, r: &mut Router, set: PositionSet, now: u64, rng: &mut TestRng) -> Vec<u32> {
        self.say(r, RouteMsg::Interest { period: now / HOUR, set }, now, rng)
    }

    /// An empty summary, then `sketch` when the router asks for one, and all that it sends.
    fn takes(&mut self, r: &mut Router, sketch: Option<[(u64, PositionSet); 4]>, now: u64, rng: &mut TestRng) -> Got {
        let nothing: Vec<&[u8]> = Vec::new();
        let b = bloom_build(&link_salt(&[self.link as u8; 32]), nothing.into_iter());
        self.say(r, RouteMsg::Summary(b), now, rng);
        let mut got = Got::default();
        loop {
            let mut any = false;
            for o in r.step(Input::Pull { link: self.link, max_frames: 1000 }, now, rng) {
                match o {
                    Output::Event(RouteEvent::Transfer { bundle_id, case, .. }) => got.given.push((bundle_id, case)),
                    Output::Frame { plaintext, .. } => {
                        any = true;
                        let hp_wire::Frame::Control(body) = hp_wire::Frame::decode(FrameSize::S, &plaintext).unwrap() else { continue };
                        match self.re.push(RoutePart::decode(&body).unwrap()).unwrap() {
                            Some(RouteMsg::SketchRequest) => {
                                let empty = || PositionSet::new(15, vec![]).unwrap();
                                let s = sketch.clone().unwrap_or_else(|| [0, 1, 2, 3].map(|k| (now / HOUR - k / 2, empty())));
                                self.say(r, RouteMsg::SketchReply(Box::new(s)), now, rng);
                            }
                            Some(RouteMsg::Reach { set, .. }) => got.reach = Some(set),
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
            if !any {
                return got;
            }
        }
    }
}

/// 25 % is the limit, to the bit. A filter above it is as none, and the good one before it goes too:
/// the peer gets nothing by D any more, and the search for the recipient's anchor goes on.
#[test]
fn a_filter_above_the_limit_counts_as_none() {
    let mut rng = TestRng::seeded(2);
    let t = [0x77; 8];
    for (bits, takes) in [(INTEREST_BITS_MAX, true), (INTEREST_BITS_MAX + 1, false), (1 << 15, false)] {
        for before in [false, true] {
            let mut r = node();
            let mut p = Peer::new(&mut r, 5, false, T0, &mut rng);
            if before {
                assert_eq!(p.interest(&mut r, set(0, 0, &[t], T0), T0, &mut rng), Vec::<u32>::new());
                assert_eq!(r.links_for_tags(&[t]), vec![5]);
            }
            let ignored = p.interest(&mut r, set(0, bits, &[t], T0), T0, &mut rng);
            assert_eq!(ignored, if takes { vec![] } else { vec![bits] });
            assert_eq!(r.links_for_tags(&[t]), if takes { vec![5] } else { vec![] }, "{bits} bits, a good one before: {before}");
            let x = bundle(t, 9, 8);
            let id = *x.bundle_id();
            r.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
            assert_eq!(r.own_unlinked_tags(), if takes { vec![] } else { vec![t] }, "the recipient's anchor is looked for");
            let given = p.takes(&mut r, None, T0 + 1_000, &mut rng).given;
            assert_eq!(given.iter().any(|(i, c)| *i == id && *c == Case::D), takes, "{given:?}");
            // the link stays, and a good filter is taken again
            assert!(p.interest(&mut r, set(0, 0, &[t], T0), T0 + 2_000, &mut rng).is_empty());
            assert_eq!(r.links_for_tags(&[t]), vec![5]);
        }
    }
}

/// Beside a forged filter another peer's uplink still gets the bundle (case G, only for a bundle whose
/// recipient is not near), and this router's own `Reach` stays small, so that neighbours use it.
#[test]
fn a_forged_filter_stops_neither_the_uplink_nor_the_reach() {
    let mut rng = TestRng::seeded(3);
    for (bits, limits) in [(100, true), (1 << 15, true), (1 << 15, false)] {
        let mut r = node_with(params().with_interest_limits(limits));
        let mut forged = Peer::new(&mut r, 5, false, T0, &mut rng);
        forged.interest(&mut r, set(0, bits, &[], T0), T0, &mut rng);
        let mut up = Peer::new(&mut r, 6, true, T0, &mut rng);
        up.interest(&mut r, set(0, 0, &[[0x55; 8]], T0), T0, &mut rng);
        let x = bundle([0x77; 8], 9, 8);
        let id = *x.bundle_id();
        r.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
        r.step(Input::Tick, T0 + 21_000, &mut rng);
        let got = up.takes(&mut r, None, T0 + 21_000, &mut rng);
        assert_eq!(got.given.contains(&(id, Case::G)), limits, "{bits} bits, limits {limits}: {:?}", got.given);
        let reach = got.reach.map(|s| BitFilter::from_set(&s).fill_pct());
        assert!(reach.is_some_and(|f| if limits { f <= 1 } else { f == 100 }), "{bits} bits, limits {limits}: a Reach of {reach:?} %");
    }
}

/// The filters that one link sends within a salt period count together: a new one every second would
/// otherwise come to a full one. A later one is ignored; the last good one stays. The next hour starts
/// again.
#[test]
fn the_filters_of_one_link_are_limited_together() {
    let mut rng = TestRng::seeded(4);
    let mut r = node();
    let mut p = Peer::new(&mut r, 5, false, T0, &mut rng);
    let half = INTEREST_BITS_MAX as u16;
    let none = Vec::<u32>::new();
    assert_eq!(2 * INTEREST_BITS_MAX, INTEREST_BITS_PERIOD_MAX);
    assert_eq!(p.interest(&mut r, set(0, INTEREST_BITS_MAX, &[], T0), T0, &mut rng), none);
    assert_eq!(p.interest(&mut r, set(half, INTEREST_BITS_MAX, &[], T0), T0 + 1_000, &mut rng), none);
    let last = r.links_for_tags(&[[0x77; 8]]);
    // one bit more; the same bits again may come as often as they like
    assert_eq!(p.interest(&mut r, set(2 * half, 1, &[], T0), T0 + 2_000, &mut rng), vec![1]);
    assert_eq!(p.interest(&mut r, set(100, INTEREST_BITS_MAX, &[], T0), T0 + 3_000, &mut rng), none);
    assert_eq!(r.links_for_tags(&[[0x77; 8]]), last);
    // another link has its own, and the next hour too
    let mut q = Peer::new(&mut r, 6, false, T0 + 4_000, &mut rng);
    assert_eq!(q.interest(&mut r, set(2 * half, 1, &[], T0), T0 + 4_000, &mut rng), none);
    let next = T0 + HOUR;
    r.step(Input::Tick, next, &mut rng);
    assert_eq!(p.interest(&mut r, set(2 * half, INTEREST_BITS_MAX, &[], next), next, &mut rng), none);
    // and no neighbouring hour gives a second allowance for this one
    assert_eq!(p.say(&mut r, RouteMsg::Interest { period: T0 / HOUR, set: set(3 * half, 1, &[], T0) }, next, &mut rng), vec![1]);
}

/// A router puts at most `LISTEN_TAGS_MAX` tags into its own filter, its own first, then those of the
/// owners it serves, then its anchor clients'; so a neighbour takes it.
#[test]
fn an_anchor_with_too_many_tags_still_sends_a_filter_that_counts() {
    let mut rng = TestRng::seeded(5);
    let mut r = Router::new(RouteParams::production().with_min_postage(4, 4), T0);
    let own = TagSource { tag_key: SecretBytes::from_array([1; 32]), device_id: [1; 16] };
    let duty = MailboxDuty { owner: [9; 32], quota: hp_wire::consts::MAILBOX_QUOTA_PER_OWNER, prev_tag_keys: vec![], serving: true, owner_tag_key: SecretBytes::from_array([4; 32]), mbox_key: SecretBytes::from_array([3; 32]), owner_devices: vec![] };
    r.step(Input::SetSources { own, duties: vec![duty] }, T0, &mut rng);
    r.step(Input::SetExtraTags(vec![[0x61; 8]]), T0, &mut rng);
    let day = T0 / 86_400_000;
    let mine = [
        tag(&SecretBytes::from_array([1; 32]), TagKind::Device(&[1; 16]), day),
        tag(&SecretBytes::from_array([1; 32]), TagKind::Account, day),
        [0x61; 8],
        tag(&SecretBytes::from_array([3; 32]), TagKind::Mailbox, day),
    ];
    let clients = |n: u32| (0..n).map(|i| Served { tag: (u64::from(i) << 20 | 0xabc).to_be_bytes(), client: u64::from(i) }).collect::<Vec<_>>();
    r.step(Input::SetServedTags(clients(LISTEN_TAGS_MAX + 6_000)), T0, &mut rng);
    let bits = r.interest().count();
    assert!((INTEREST_BITS_MAX * 8 / 10..=INTEREST_BITS_MAX).contains(&bits), "{bits} bits");
    let has = |t: &[u8; 8]| r.interest().contains(&positions(t, T0 / HOUR));
    assert!(mine.iter().all(has), "its own and its owner's are in it");
    let held = clients(LISTEN_TAGS_MAX + 6_000).iter().filter(|s| has(&s.tag)).count();
    let room = LISTEN_TAGS_MAX as usize - r.listen_tags().len();
    assert!((room..room + 200).contains(&held), "{held} of the clients' tags match, {room} are in it");
}

/// A heard sketch with every bit set would claim that its sender has just met everybody, and draw a
/// bundle's last copy (case F). A bucket above 35 % says nothing.
#[test]
fn a_sketch_that_is_nearly_full_draws_no_last_copy() {
    let mut rng = TestRng::seeded(6);
    let t = [0x77; 8];
    let most = (1u32 << 15) * u32::from(HEARD_SATURATION) / 100;
    for (bits, drawn) in [(10, true), (most, true), (most + 400, false), (1 << 15, false)] {
        for guard in [true, false] {
            let mut r = node_with(if guard { params() } else { params().with_sketch_diag(None) });
            let x = bundle(t, 9, 1);
            let id = *x.bundle_id();
            r.step(Input::OracleBundle { bundle: x }, T0, &mut rng);
            let now = T0 + 5_000;
            r.step(Input::Tick, now, &mut rng);
            let mut p = Peer::new(&mut r, 5, false, now, &mut rng);
            p.interest(&mut r, set(0, 0, &[[0x55; 8]], T0), now, &mut rng);
            let sketch = [0, 0, 1, 1].map(|k| (now / HOUR - k, set(0, bits, &[t], now)));
            let got = p.takes(&mut r, Some(sketch), now, &mut rng);
            assert_eq!(got.given.contains(&(id, Case::F)), drawn || !guard, "{bits} bits, guard {guard}: {:?}", got.given);
        }
    }
}

/// The filters taken from a few forgers fill the current bucket of the own sketch, which then claims that
/// this router has just met everybody, so nobody else could ever be nearer. It says nothing then.
#[test]
fn forged_filters_do_not_stop_the_focus() {
    let t = [0x77; 8];
    for (forgers, guard, drawn) in [(0, false, true), (4, false, false), (4, true, true)] {
        let mut rng = TestRng::seeded(7);
        let mut r = node_with(if guard { params() } else { params().with_sketch_diag(None) });
        for i in 0..forgers {
            let mut f = Peer::new(&mut r, 10 + i, false, T0, &mut rng);
            let from = INTEREST_BITS_MAX as u16 * i as u16;
            assert!(f.interest(&mut r, set(from, INTEREST_BITS_MAX, &[], T0), T0, &mut rng).is_empty(), "control: taken");
            r.step(Input::LinkDown { link: 10 + i }, T0, &mut rng);
        }
        let x = bundle(t, 9, 1);
        let id = *x.bundle_id();
        r.step(Input::OracleBundle { bundle: x }, T0, &mut rng);
        let now = T0 + 5_000;
        r.step(Input::Tick, now, &mut rng);
        let mut p = Peer::new(&mut r, 5, false, now, &mut rng);
        p.interest(&mut r, set(0, 0, &[[0x55; 8]], T0), now, &mut rng);
        // it met somebody who listens for the tag in this half hour
        let sketch = [0, 0, 1, 1].map(|k| (now / HOUR - k, set(0, 10, &[t], now)));
        let got = p.takes(&mut r, Some(sketch), now, &mut rng);
        assert_eq!(got.given.contains(&(id, Case::F)), drawn, "{forgers} forgers, guard {guard}: {:?}", got.given);
    }
}

/// What was planned for a peer under a good filter goes no more once a full one has come.
#[test]
fn a_full_filter_ends_what_was_planned_under_the_good_one() {
    let mut rng = TestRng::seeded(8);
    let t = [0x77; 8];
    for full in [false, true] {
        let mut r = node();
        let ids: Vec<[u8; 16]> = (0..6)
            .map(|i| {
                let x = bundle(t, 20 + i, 1);
                let id = *x.bundle_id();
                r.step(Input::OracleBundle { bundle: x }, T0, &mut rng);
                id
            })
            .collect();
        let now = T0 + 5_000;
        r.step(Input::Tick, now, &mut rng);
        let mut p = Peer::new(&mut r, 5, false, now, &mut rng);
        p.interest(&mut r, set(0, 0, &[t], now), now, &mut rng);
        if full {
            p.interest(&mut r, set(0, 1 << 15, &[], now), now, &mut rng);
        }
        let given = p.takes(&mut r, None, now, &mut rng).given;
        let by_d = ids.iter().filter(|id| given.contains(&(**id, Case::D))).count();
        assert_eq!(by_d, if full { 0 } else { 6 }, "{given:?}");
    }
}

/// The route messages that the router has for the peer, and how many frames they took.
fn sent(r: &mut Router, p: &mut Peer, now: u64, rng: &mut TestRng) -> (usize, Vec<RouteMsg>) {
    let (mut frames, mut msgs) = (0, Vec::new());
    loop {
        let n = frames;
        for o in r.step(Input::Pull { link: p.link, max_frames: 64 }, now, rng) {
            let Output::Frame { plaintext, .. } = o else { continue };
            frames += 1;
            let hp_wire::Frame::Control(body) = hp_wire::Frame::decode(FrameSize::S, &plaintext).unwrap() else { continue };
            msgs.extend(p.re.push(RoutePart::decode(&body).unwrap()).unwrap());
        }
        if n == frames {
            return (frames, msgs);
        }
    }
}

/// A peer that asks again and again while nothing leaves (the relay store or the storage takes
/// nothing) makes the router keep little, and each kind of question is answered once when it has
/// gone: the newest offer's, with what the peer lacks by it.
#[test]
fn what_a_peer_asks_for_without_end_waits_in_bounded_memory() {
    let mut rng = TestRng::seeded(9);
    let mut r = node();
    let mut p = Peer::new(&mut r, 5, false, T0, &mut rng);
    // acks that the peer lacks: E1, secrets that prove themselves
    let secrets: Vec<[u8; 16]> = (1..=3).map(|i| [i; 16]).collect();
    let mut q = Peer::new(&mut r, 6, false, T0, &mut rng);
    q.say(&mut r, RouteMsg::AckPush(secrets.clone()), T0, &mut rng);
    sent(&mut r, &mut p, T0, &mut rng);
    let none: Vec<&[u8]> = Vec::new();
    let offer = bloom_build(&link_salt(&[5; 32]), none.into_iter());
    let kinds = |m: &[RouteMsg]| (m.iter().filter(|x| matches!(x, RouteMsg::SketchReply(_))).count(), m.iter().filter(|x| matches!(x, RouteMsg::AckPush(_))).count());
    // asked now and then, it is answered each time
    let every = SKETCH_ANSWER_EVERY.as_millis() as u64;
    for i in 0..3 {
        let now = T0 + i * every;
        p.say(&mut r, RouteMsg::SketchRequest, now, &mut rng);
        p.say(&mut r, RouteMsg::AckOffer(offer.clone()), now, &mut rng);
        assert_eq!(kinds(&sent(&mut r, &mut p, now, &mut rng).1), (1, 1));
    }
    // some minutes of it, since each is answered at a pace too (`SKETCH_ANSWER_EVERY`, `ANSWER_EVERY`)
    let from = T0 + 3 * every;
    for i in 0..3_000 {
        let now = from + 100 * i;
        p.say(&mut r, RouteMsg::SketchRequest, now, &mut rng);
        p.say(&mut r, RouteMsg::AckOffer(offer.clone()), now, &mut rng);
        if i % 3 == 0 {
            r.step(Input::Tick, now, &mut rng);
        }
    }
    let now = from + 300_000 + every;
    let (frames, _) = sent(&mut r, &mut p, now, &mut rng);
    // 35 frames is the largest answer
    assert!((ANSWERS_WAIT_MAX..ANSWERS_WAIT_MAX + 40).contains(&frames), "{frames}");
    assert_eq!(sent(&mut r, &mut p, now, &mut rng).0, 0, "control: not before the tick");
    // the first tick may bring the device's own summary, which goes out before the answers
    let mut msgs = Vec::new();
    for i in 0..5 {
        r.step(Input::Tick, now + 1_000 * i, &mut rng);
        msgs.extend(sent(&mut r, &mut p, now + 1_000 * i, &mut rng).1);
    }
    assert_eq!(kinds(&msgs), (1, 1), "each is answered once");
    let mut pushed: Vec<[u8; 16]> = msgs.into_iter().filter_map(|m| if let RouteMsg::AckPush(s) = m { Some(s) } else { None }).flatten().collect();
    pushed.sort_unstable();
    assert_eq!(pushed, secrets);
    r.step(Input::Tick, now + 250, &mut rng);
    assert_eq!(sent(&mut r, &mut p, now + 250, &mut rng).0, 0, "and nothing is owed any more");
}

/// The same peer on a link that takes everything: nothing waits, so that holds nothing back. A question
/// of one frame, asked ten times a second, costs this device little to send all the same
/// (`SKETCH_ANSWER_EVERY`). An honest peer asks once in 30 s (`CONTACT_REEVALUATE`) and after an `Interest`.
#[test]
fn a_peer_that_asks_without_end_does_not_make_this_device_send_without_end() {
    let mut rng = TestRng::seeded(10);
    let mut r = node();
    // what a device on the move has heard in a day: some neighbours' filters
    for l in 20..24 {
        let mut n = Peer::new(&mut r, l, false, T0, &mut rng);
        n.interest(&mut r, set(l as u16 * 1_000, 1_500, &[], T0), T0, &mut rng);
    }
    let mut p = Peer::new(&mut r, 5, false, T0, &mut rng);
    sent(&mut r, &mut p, T0, &mut rng);
    let mut frames = 0;
    // a minute of it is enough to see the rate
    for i in 0..600 {
        let now = T0 + 100 * i;
        p.say(&mut r, RouteMsg::SketchRequest, now, &mut rng);
        if i % 3 == 0 {
            r.step(Input::Tick, now, &mut rng);
        }
        frames += sent(&mut r, &mut p, now, &mut rng).0;
    }
    assert!(frames < 100, "{frames} frames in a minute for one peer");
}

/// A question that comes too soon isn't lost: it is answered once, when the time is over. Each link has
/// a time of its own, and a clock that was set back holds nothing up.
#[test]
fn a_sketch_asked_for_too_soon_comes_once_when_the_time_is_over() {
    let mut rng = TestRng::seeded(11);
    let mut r = node();
    let mut p = [5, 6].map(|l| Peer::new(&mut r, l, false, T0, &mut rng));
    let sketches = |r: &mut Router, p: &mut Peer, now: u64, rng: &mut TestRng| {
        r.step(Input::Tick, now, rng);
        sent(r, p, now, rng).1.iter().filter(|m| matches!(m, RouteMsg::SketchReply(_))).count()
    };
    let every = SKETCH_ANSWER_EVERY.as_millis() as u64;
    p[0].say(&mut r, RouteMsg::SketchRequest, T0, &mut rng);
    assert_eq!(sketches(&mut r, &mut p[0], T0, &mut rng), 1, "the first at once");
    for i in 1..5 {
        p[0].say(&mut r, RouteMsg::SketchRequest, T0 + i, &mut rng);
        assert_eq!(sketches(&mut r, &mut p[0], T0 + i, &mut rng), 0);
    }
    p[1].say(&mut r, RouteMsg::SketchRequest, T0 + 5, &mut rng);
    assert_eq!(sketches(&mut r, &mut p[1], T0 + 5, &mut rng), 1, "another link has nothing to do with it");
    assert_eq!(sketches(&mut r, &mut p[0], T0 + every - 1, &mut rng), 0);
    assert_eq!(sketches(&mut r, &mut p[0], T0 + every, &mut rng), 1, "it wasn't forgotten");
    assert_eq!(sketches(&mut r, &mut p[0], T0 + 3 * every, &mut rng), 0, "and is answered once");
    p[0].say(&mut r, RouteMsg::SketchRequest, T0 + 3 * every, &mut rng);
    assert_eq!(sketches(&mut r, &mut p[0], T0 + 3 * every, &mut rng), 1);
    p[0].say(&mut r, RouteMsg::SketchRequest, T0 - every, &mut rng);
    assert_eq!(sketches(&mut r, &mut p[0], T0 - every, &mut rng), 1, "the clock was set back");
}

/// The same with an offer and with an interest filter, on a link that takes everything: each is held
/// against all that is here, so it is answered at its own pace however often it comes.
#[test]
fn a_peer_that_offers_or_filters_without_end_is_answered_at_a_pace() {
    let none: Vec<&[u8]> = Vec::new();
    let offer = bloom_build(&link_salt(&[5; 32]), none.into_iter());
    for (kind, question) in [("offer", RouteMsg::AckOffer(offer)), ("interest", RouteMsg::Interest { period: T0 / HOUR, set: set(0, 20, &[], T0) })] {
        let mut rng = TestRng::seeded(13);
        let mut r = node();
        let mut n = Peer::new(&mut r, 20, false, T0, &mut rng);
        n.say(&mut r, RouteMsg::AckPush((0..64).map(|i| [i ^ 0x40; 16]).collect()), T0, &mut rng);
        let mut p = Peer::new(&mut r, 5, false, T0, &mut rng);
        sent(&mut r, &mut p, T0, &mut rng);
        let mut frames = 0;
        for i in 0..600 {
            let now = T0 + 100 * i;
            p.say(&mut r, question.clone(), now, &mut rng);
            if i % 3 == 0 {
                r.step(Input::Tick, now, &mut rng);
            }
            frames += sent(&mut r, &mut p, now, &mut rng).0;
        }
        println!("{kind}: said 600 times in a minute, {frames} frames sent");
        assert!(frames < 250, "{kind}: {frames} frames in a minute for one peer");
    }
}

/// An interest filter that comes again and again while nothing leaves adds little to what waits, and
/// once it has gone the newest filter is answered.
#[test]
fn a_filter_said_without_end_waits_in_bounded_memory() {
    let mut rng = TestRng::seeded(11);
    let t = [0x77; 8];
    let mut r = node();
    let x = bundle(t, 9, 1);
    let id = *x.bundle_id();
    r.step(Input::OracleBundle { bundle: x }, T0, &mut rng);
    r.step(Input::Tick, T0 + 5_000, &mut rng);
    let mut p = Peer::new(&mut r, 5, false, T0 + 5_000, &mut rng);
    sent(&mut r, &mut p, T0 + 5_000, &mut rng);
    let mut now = T0 + 5_000;
    for i in 0..3_000 {
        now += 100;
        p.interest(&mut r, set(0, 20, &[], now), now, &mut rng);
        if i % 3 == 0 {
            r.step(Input::Tick, now, &mut rng);
        }
    }
    p.interest(&mut r, set(0, 0, &[t], now), now, &mut rng);
    let mut frames = 0;
    let mut given = Vec::new();
    let mut takes = |r: &mut Router, now: u64, rng: &mut TestRng| {
        let mut n = 0;
        for o in r.step(Input::Pull { link: 5, max_frames: 1_000 }, now, rng) {
            match o {
                Output::Event(RouteEvent::Transfer { bundle_id, case, .. }) => given.push((bundle_id, case)),
                Output::Frame { .. } => n += 1,
                _ => {}
            }
        }
        n
    };
    frames += takes(&mut r, now, &mut rng);
    assert!(frames < ANSWERS_WAIT_MAX + 40, "{frames} frames waited");
    r.step(Input::Tick, now, &mut rng);
    takes(&mut r, now, &mut rng);
    assert!(given.contains(&(id, Case::D)), "the newest filter's bundle: {given:?}");
}

/// The first questions are answered at once; what comes too soon after them, once and with the newest
/// filter, at the first tick a second later.
#[test]
fn a_changed_filter_is_answered_within_a_second() {
    let mut rng = TestRng::seeded(12);
    let tags: Vec<[u8; 8]> = (0..6).map(|i| [0x70 + i; 8]).collect();
    let mut r = node();
    let ids: Vec<[u8; 16]> = tags
        .iter()
        .zip(30..)
        .map(|(t, seed)| {
            let x = bundle(*t, seed, 1);
            let id = *x.bundle_id();
            r.step(Input::OracleBundle { bundle: x }, T0, &mut rng);
            id
        })
        .collect();
    // two hours on, so that the clock can be set back by one below, with the bundles still there
    let now = T0 + 2 * HOUR;
    // what was here before the link waits for the peer's first summary (`FIRST_SUMMARY_WAIT`)
    let up = now - FIRST_SUMMARY_WAIT.as_millis() as u64;
    r.step(Input::Tick, up, &mut rng);
    let mut p = Peer::new(&mut r, 5, false, up, &mut rng);
    r.step(Input::Tick, now, &mut rng);
    sent(&mut r, &mut p, now, &mut rng);
    let by_d = |r: &mut Router, now: u64, rng: &mut TestRng| -> Vec<[u8; 16]> {
        let outs = r.step(Input::Pull { link: 5, max_frames: 1_000 }, now, rng);
        outs.into_iter().filter_map(|o| if let Output::Event(RouteEvent::Transfer { bundle_id, case: Case::D, .. }) = o { Some(bundle_id) } else { None }).collect()
    };
    for (i, id) in ids.iter().enumerate() {
        p.interest(&mut r, set(0, 0, &tags[i..=i], now), now, &mut rng);
        r.step(Input::Tick, now, &mut rng);
        let got = by_d(&mut r, now, &mut rng);
        assert_eq!(got.contains(id), i < ANSWERS_AT_ONCE as usize, "filter {i}: {got:?}");
    }
    let later = now + ANSWER_EVERY.as_millis() as u64;
    r.step(Input::Tick, later - 1, &mut rng);
    assert_eq!(by_d(&mut r, later - 1, &mut rng), Vec::<[u8; 16]>::new(), "not sooner");
    r.step(Input::Tick, later, &mut rng);
    assert_eq!(by_d(&mut r, later, &mut rng), vec![ids[5]], "the newest one's");
    // a clock that is set back doesn't hold the answers back (after the peer's first summary, whose
    // own wait counts by the same clock)
    let nothing: Vec<&[u8]> = Vec::new();
    p.say(&mut r, RouteMsg::Summary(bloom_build(&link_salt(&[5; 32]), nothing.into_iter())), later, &mut rng);
    sent(&mut r, &mut p, later, &mut rng);
    let back = now - HOUR;
    p.interest(&mut r, set(0, 0, &tags[4..=4], back), back, &mut rng);
    // (the device's own summary may go out first)
    let mut got = Vec::new();
    for i in 1..=3 {
        let at = back + i * ANSWER_EVERY.as_millis() as u64;
        r.step(Input::Tick, at, &mut rng);
        got.extend(by_d(&mut r, at, &mut rng));
    }
    assert_eq!(got, vec![ids[4]]);
}
