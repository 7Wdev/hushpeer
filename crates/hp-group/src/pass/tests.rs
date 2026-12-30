//! The rules one by one, and the whole group in the driver.

mod net;

use super::*;
use hp_crypto::test_rng::TestRng;
use net::{device, many, run, Bad, Net};

const E: EnvelopeId = EnvelopeId([7; 16]);
const T: u64 = 5_000_000_000;
const STAMP: u64 = 70;

/// To whom, with which arc, and whether that one seems to be on.
type Made = (usize, Arc, bool);

/// Device 0 of `n`, with a clock and dice of its own.
struct One {
    p: Pass,
    now: u64,
    rng: TestRng,
    n: usize,
}

impl One {
    /// All are believed to be on but those in `off`, and it has links to those in `links`.
    fn new(n: usize, links: &[usize], off: &[usize]) -> Self {
        let mut o = One { p: Pass::new(device(0), STAMP), now: T, rng: TestRng::seeded(1), n };
        o.step(Input::Members((0..n).map(device).collect()));
        for i in (1..n).filter(|i| !off.contains(i)) {
            o.step(Input::Acked { device: device(i), e: None });
        }
        for l in links {
            o.step(Input::LinkUp(device(*l)));
        }
        o
    }
    fn step(&mut self, i: Input) -> Vec<Output> {
        self.p.step(i, self.now, &mut self.rng)
    }
    fn write(&mut self) -> Vec<Output> {
        let sent_ms = self.now;
        self.step(Input::Write { e: E, seq: 1, sent_ms })
    }
    /// An envelope of device `writer`, written now.
    fn comes(&mut self, writer: usize, arc: Arc, came: Came) -> Vec<Output> {
        let sent_ms = self.now;
        self.step(Input::Envelope { e: E, arc, came, opened: Some(Opened { writer: device(writer), seq: 1, sent_ms }), old_secret: false, new: true })
    }
    /// Makes all copies that are due, without an ack, and says which.
    fn copies(&mut self, mut out: Vec<Output>) -> (Vec<Made>, Vec<Output>) {
        let (mut copies, mut other) = (Vec::new(), Vec::new());
        while !out.is_empty() {
            let mut next = Vec::new();
            for o in out {
                if let Output::Copy { copy, to, arc, seems_on, .. } = o {
                    copies.push((which(&to), arc, seems_on));
                    self.now += STAMP;
                    next.extend(self.step(Input::Left { copy }));
                } else {
                    other.push(o);
                }
            }
            out = next;
        }
        (copies, other)
    }
    /// Lets time pass up to `ms` from now, tick by tick.
    fn wait(&mut self, ms: u64) -> Vec<Output> {
        let end = self.now + ms;
        let mut out = Vec::new();
        while let Some(t) = self.p.next_at().filter(|t| *t <= end) {
            self.now = t.max(self.now);
            out.extend(self.step(Input::Tick));
        }
        self.now = end;
        out
    }
    fn places(&self) -> Vec<u16> {
        (0..self.n).map(|i| place(&E, &device(i))).collect()
    }
}

fn which(d: &MemberDevice) -> usize {
    u64::from_be_bytes(*d.device.first_chunk().unwrap()) as usize - 1
}

fn flows(out: &[Output]) -> Vec<(usize, Arc)> {
    out.iter().filter_map(|o| if let Output::Flow { to, arc, .. } = o { Some((which(to), *arc)) } else { None }).collect()
}

fn acks(out: &[Output]) -> Vec<u64> {
    out.iter().filter_map(|o| if let Output::Ack { came } = o { Some(*came) } else { None }).collect()
}

fn took(out: &[Output]) -> Vec<bool> {
    out.iter().filter_map(|o| if let Output::Took { yes, .. } = o { Some(*yes) } else { None }).collect()
}

fn served(out: &[Output]) -> Vec<(usize, Arc, u16)> {
    out.iter().filter_map(|o| if let Output::Served { to, arc, acks, .. } = o { Some((which(to), *arc, *acks)) } else { None }).collect()
}

const HALF: Arc = Arc { from: 0, to: 0x8000 };

// --- rule 1 -------------------------------------------------------------------------------------

#[test]
fn a_new_message_goes_to_every_link_once() {
    let mut o = One::new(6, &[1, 2, 3], &[]);
    let out = o.comes(5, Arc::EMPTY, Came::Link(device(2)));
    let mut f = flows(&out);
    f.sort_unstable();
    assert_eq!(f, [(1, Arc::EMPTY), (3, Arc::EMPTY)], "not to the one it came from");
    assert_eq!(out.len(), 2, "no arc, so nothing else to do: {out:?}");
    assert!(o.comes(5, Arc::EMPTY, Came::Link(device(1))).is_empty());
    assert_eq!(o.comes(5, Arc::EMPTY, Came::Relay(9)), [Output::Ack { came: 9 }]);
}

/// Links often go round in a circle. The driver once had three devices give each other an old
/// message for ever, since each had forgotten it by the time that it came round.
#[test]
fn a_message_that_was_here_once_is_never_told_again() {
    let mut o = One::new(6, &[1, 2, 3], &[]);
    o.now += 3 * 86_400_000;
    let mut comes = |ms, new| {
        o.now += ms;
        let opened = Some(Opened { writer: device(5), seq: 1, sent_ms: T });
        flows(&o.step(Input::Envelope { e: E, arc: Arc::EMPTY, came: Came::Link(device(2)), opened, old_secret: false, new })).len()
    };
    assert_eq!(comes(0, true), 2, "one from a mailbox, 3 days old");
    assert_eq!(comes(100_000, true), 0, "not in the engine's list yet");
    assert_eq!(comes(500_000, false), 0, "forgotten here");
}

#[test]
fn it_never_goes_back_to_its_writer() {
    let mut o = One::new(6, &[1, 2], &[]);
    assert_eq!(flows(&o.comes(1, Arc::EMPTY, Came::Relay(1))), [(2, Arc::EMPTY)]);
}

// --- rule 2, by way of relays -------------------------------------------------------------------

#[test]
fn a_writer_cuts_the_whole_ring_among_those_who_are_on() {
    let off: Vec<usize> = (1..500).filter(|i| i % 3 != 0).collect();
    let mut o = One::new(500, &[], &off);
    let out = o.write();
    let (copies, other) = o.copies(out);
    assert!(other.is_empty());
    let places = o.places();
    let arcs: Vec<_> = copies.iter().filter(|c| !c.1.is_empty()).collect();
    assert_eq!(arcs.len(), 24);
    for p in 0..=65_535u16 {
        assert_eq!(arcs.iter().filter(|(_, a, _)| a.contains(p)).count(), usize::from(p != places[0]));
    }
    for (to, a, seems_on) in &arcs {
        assert!(a.contains(places[*to]) && *seems_on && to % 3 == 0, "an arc goes to somebody in it who is on");
        let on = (1..500).filter(|i| i % 3 == 0 && a.contains(places[*i])).count();
        assert!((5..=9).contains(&on), "166 among 24: {on}");
    }
    // whoever stands at the writer's own place is in no arc, and gets a copy
    let beside = (1..500).filter(|i| places[*i] == places[0]).count();
    assert_eq!(copies.len(), 24 + beside);
}

/// Piece S's trap: with one device believed to be on, "one part" of the ring would be `from == to`,
/// the empty arc, and nobody would get the message.
#[test]
fn with_one_device_on_its_arc_is_all_the_rest() {
    for only in [1, 7, 199] {
        let off: Vec<usize> = (1..200).filter(|i| *i != only).collect();
        let mut o = One::new(200, &[], &off);
        let out = o.write();
        let (copies, _) = o.copies(out);
        let places = o.places();
        assert_eq!((copies[0].0, copies.len()), (only, 1));
        assert!((1..200).filter(|i| places[*i] != places[0]).all(|i| copies[0].1.contains(places[i])));
    }
    // and with none at all everybody gets a copy
    let mut o = One::new(200, &[], &(1..200).collect::<Vec<_>>());
    let out = o.write();
    assert_eq!(o.copies(out).0.len(), 199);
}

#[test]
fn a_slow_device_cuts_it_in_eight() {
    let mut o = One::new(500, &[], &[]);
    o.step(Input::StampTime(385));
    let out = o.write();
    assert_eq!(o.copies(out).0.iter().filter(|c| !c.1.is_empty()).count(), 8);
}

#[test]
fn few_get_a_copy_each_and_those_who_seem_off_come_last() {
    let mut o = One::new(20, &[], &[3, 4, 5]);
    let out = o.write();
    let (copies, _) = o.copies(out);
    assert!(copies.iter().all(|c| c.1.is_empty()));
    let on: Vec<bool> = copies.iter().map(|c| c.2).collect();
    assert_eq!(on, [vec![true; 16], vec![false; 3]].concat());
    let mut to: Vec<usize> = copies.iter().map(|c| c.0).collect();
    to.sort_unstable();
    assert_eq!(to, (1..20).collect::<Vec<_>>());
}

/// Also those of a second arc that comes while the first one's are being made.
#[test]
fn those_who_seem_off_come_after_everybody_else() {
    let off: Vec<usize> = (1..40).filter(|i| i % 2 == 0).collect();
    let mut o = One::new(40, &[], &off);
    let mut out = o.comes(1, HALF, Came::Relay(1));
    out.extend(o.comes(1, Arc { from: 0x8000, to: 0 }, Came::Relay(2)));
    let on: Vec<bool> = o.copies(out).0.iter().map(|c| c.2).collect();
    assert!(on.is_sorted_by_key(|on| !on), "{on:?}");
    assert!(on.contains(&true) && on.contains(&false));
}

#[test]
fn a_helper_serves_its_arc_and_nobody_else() {
    let mut o = One::new(40, &[], &[]);
    let places = o.places();
    let out = o.comes(1, HALF, Came::Relay(4));
    assert_eq!(acks(&out), [4], "it takes the arc, so the giver needn't wait");
    let mut to: Vec<usize> = o.copies(out).0.iter().map(|c| c.0).collect();
    to.sort_unstable();
    assert_eq!(to, (2..40).filter(|i| HALF.contains(places[*i])).collect::<Vec<_>>());
}

/// An arc and not a list: whom only the helper knows is served by it.
#[test]
fn two_views_of_the_members_leave_nobody_out() {
    let mut writer = One::new(100, &[], &[]);
    let out = writer.write();
    let (copies, _) = writer.copies(out);
    let mut newcomer = false;
    for (to, arc, _) in copies.iter().filter(|c| !c.1.is_empty()) {
        let mut h = Pass::new(device(*to), STAMP);
        let mut rng = TestRng::seeded(2);
        h.step(Input::Members((0..101).map(device).collect()), T, &mut rng);
        let opened = Some(Opened { writer: device(0), seq: 1, sent_ms: T });
        let mut out = h.step(Input::Envelope { e: E, arc: *arc, came: Came::Relay(0), opened, old_secret: false, new: true }, T, &mut rng);
        while let Some(Output::Copy { copy, to, .. }) = out.iter().find(|o| matches!(o, Output::Copy { .. })).cloned() {
            newcomer |= which(&to) == 100;
            out = h.step(Input::Left { copy }, T, &mut rng);
        }
    }
    assert!(newcomer);
}

#[test]
fn without_an_ack_in_time_the_arc_goes_to_another_one_in_it() {
    let mut o = One::new(200, &[], &[]);
    let out = o.write();
    let (copies, _) = o.copies(out);
    let (first, arc, _) = copies[0];
    let places = o.places();
    let left = T + STAMP;
    // all others answer
    for (to, a, _) in &copies {
        if *to != first && !a.is_empty() {
            o.step(Input::Acked { device: device(*to), e: Some(E) });
        }
    }
    assert_eq!(o.p.next_at(), Some(left + GROUP_HAND_WAIT_MS), "counted from when it left");
    let mut asked = vec![first];
    for _ in 0..4 {
        let wait = o.p.next_at().unwrap() - o.now;
        let out = o.wait(wait);
        let (again, _) = o.copies(out);
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].1, arc, "the same arc");
        assert!(arc.contains(places[again[0].0]) && !asked.contains(&again[0].0));
        asked.push(again[0].0);
    }
    o.step(Input::Acked { device: device(asked[4]), e: Some(E) });
    assert_eq!(o.p.next_at(), None);
}

#[test]
fn when_nobody_takes_it_the_giver_serves_the_arc() {
    let mut o = One::new(200, &[], &[]);
    let out = o.write();
    let mut to: Vec<usize> = o.copies(out).0.iter().map(|c| c.0).collect();
    loop {
        let out = o.wait(1_000);
        let (more, _) = o.copies(out);
        to.extend(more.iter().map(|c| c.0));
        if o.p.next_at().is_none() {
            break;
        }
    }
    to.sort_unstable();
    assert_eq!(to, (1..200).collect::<Vec<_>>(), "everybody has had one stamp, and nobody two");
    assert!(o.now < T + 90_000);
}

#[test]
fn an_anchor_that_finds_nobody_saves_the_wait() {
    let mut o = One::new(200, &[], &[]);
    let out = o.write();
    let copy = out.iter().find_map(|o| if let Output::Copy { copy, .. } = o { Some(*copy) } else { None }).unwrap();
    let Output::Copy { to, arc, .. } = out[0].clone() else { panic!() };
    o.copies(out);
    let out = o.step(Input::Nobody { copy });
    let (again, _) = o.copies(out);
    assert_eq!((again.len(), again[0].1), (1, arc));
    assert_ne!(again[0].0, which(&to));
}

// --- rule 2, over the links ---------------------------------------------------------------------

#[test]
fn an_arc_that_costs_little_isnt_shared() {
    // 4 stamps of 70 ms are 280 ms, 5 are 350
    for (n, shared) in [(7, false), (8, true)] {
        let mut o = One::new(n, &[1, 2], &[]);
        let f = flows(&o.write());
        assert_eq!(f.iter().any(|f| !f.1.is_empty()), shared, "{n}");
        assert_eq!(f.len(), 2, "both have the message in any case");
    }
}

#[test]
fn a_shared_ring_is_cut_among_the_links_and_oneself() {
    let mut o = One::new(200, &[1, 2, 3], &[]);
    let out = o.write();
    let f = flows(&out);
    assert_eq!(f.len(), 3, "each link gets one frame, with its arc: {f:?}");
    let places = o.places();
    let mine = Arc::all_but(places[0]);
    for p in (0..=65_535u16).filter(|p| mine.contains(*p)) {
        assert!(f.iter().filter(|x| x.1.contains(p)).count() <= 1);
    }
    for (_, a) in &f {
        let k = (4..200).filter(|i| a.contains(places[*i])).count();
        assert!((47..=51).contains(&k), "196 among four: {k}");
    }
    for (d, a) in &f {
        o.step(Input::Took { device: device(*d), e: E, arc: *a, yes: true });
    }
    // the rest goes by way of relays, and nobody who is linked gets a bundle
    let (copies, _) = o.copies(out);
    assert!(copies.iter().all(|c| c.0 > 3));
    assert!(copies.iter().all(|c| f.iter().all(|x| !x.1.contains(places[c.0]))));
}

#[test]
fn no_more_links_share_than_it_takes() {
    // 8 left are 560 ms: two times 0.3 s
    let mut o = One::new(15, &[1, 2, 3, 4, 5, 6], &[]);
    assert_eq!(flows(&o.write()).iter().filter(|f| !f.1.is_empty()).count(), 2);
}

/// Sets up a share: device 0 has written, 1 and 2 have an arc each. Says which.
fn shared() -> (One, Vec<(usize, Arc)>, Vec<Made>) {
    let mut o = One::new(60, &[1, 2, 3], &[]);
    let out = o.write();
    let f = flows(&out);
    let (copies, _) = o.copies(out);
    (o, f, copies)
}

#[test]
fn whoever_doesnt_take_it_within_a_second_loses_it() {
    let (mut o, f, _) = shared();
    let (silent, arc) = f[0];
    for (d, a) in &f[1..] {
        o.step(Input::Took { device: device(*d), e: E, arc: *a, yes: true });
    }
    // (`copies` has let some time pass)
    let at = o.p.next_at().unwrap();
    assert_eq!(at, T + GROUP_SHARE_WAIT_MS);
    let out = o.wait(at.saturating_sub(o.now));
    let again: Vec<(usize, Arc)> = flows(&out);
    assert!(!again.is_empty() && again.iter().all(|(d, _)| *d != silent), "among the others: {again:?}");
    let places = o.places();
    let (copies, _) = o.copies(out);
    let cover = |p: u16| again.iter().any(|(_, a)| a.contains(p)) || copies.iter().any(|(d, a, _)| a.contains(p) || places[*d] == p);
    assert!((4..60).filter(|i| arc.contains(places[*i])).all(|i| cover(places[i])), "all of its arc");
}

#[test]
fn a_no_gives_it_to_others_at_once_and_the_one_who_said_it_gets_a_bundle() {
    let (mut o, f, copies) = shared();
    let (d, arc) = f[0];
    let now = o.now;
    let out = o.step(Input::Took { device: device(d), e: E, arc, yes: false });
    assert!(!flows(&out).is_empty());
    assert_eq!(o.now, now);
    // it may not have been able to open the message (layouts §2.2), so it's served like others
    let mut to: Vec<usize> = o.copies(out).0.iter().map(|c| c.0).collect();
    to.extend(copies.iter().map(|c| c.0));
    let places = o.places();
    let shared: Vec<Arc> = f.iter().map(|x| x.1).collect();
    assert!(to.contains(&d) || shared.iter().any(|a| a.contains(places[d])), "{to:?}");
}

#[test]
fn without_served_after_fifteen_seconds_it_goes_to_the_others() {
    let (mut o, f, _) = shared();
    for (d, a) in &f {
        o.step(Input::Took { device: device(*d), e: E, arc: *a, yes: true });
    }
    let (idle, arc) = f[0];
    for (d, a) in &f[1..] {
        o.step(Input::Served { device: device(*d), e: E, arc: *a, acks: 12 });
    }
    o.wait(T + GROUP_SERVED_WAIT_MS - 1 - o.now);
    assert!(o.p.pieces.values().any(|p| p.arc == arc), "still waiting");
    let out = o.wait(1);
    let again = flows(&out);
    assert!(!again.is_empty() && again.iter().all(|(d, _)| *d != idle));
}

#[test]
fn took_and_served_count_only_from_the_one_who_has_the_arc() {
    let (mut o, f, _) = shared();
    let (d, arc) = f[0];
    let other = f[1].0;
    let wrong = Arc { from: arc.from, to: arc.to.wrapping_add(1) };
    for (x, a) in [(other, arc), (d, wrong), (50, arc)] {
        for i in [Input::Took { device: device(x), e: E, arc: a, yes: true }, Input::Served { device: device(x), e: E, arc: a, acks: 9 }] {
            assert!(o.step(i).is_empty());
        }
    }
    assert!(o.p.pieces.values().any(|p| p.arc == arc && matches!(p.way, Way::Taking { .. })));
}

#[test]
fn a_link_that_goes_gives_its_arc_back_at_once() {
    let (mut o, f, _) = shared();
    let (d, arc) = f[0];
    o.step(Input::Took { device: device(d), e: E, arc, yes: true });
    let out = o.step(Input::LinkDown(device(d)));
    let again = flows(&out);
    assert!(!again.is_empty() && again.iter().all(|x| x.0 != d));
}

#[test]
fn a_helper_says_took_at_once_and_served_when_all_is_done() {
    let mut o = One::new(60, &[1, 2], &[]);
    let out = o.comes(5, HALF, Came::Link(device(1)));
    assert_eq!(took(&out), [true]);
    let f = flows(&out);
    assert_eq!(f.len(), 1, "it shares with 2, and not with the giver");
    assert_eq!(f[0].0, 2);
    let (copies, other) = o.copies(out);
    assert!(served(&other).is_empty());
    // its own copies are acked, but for one that never is
    let mut late = Vec::new();
    for (d, _, _) in &copies[1..] {
        late.extend(o.step(Input::Acked { device: device(*d), e: Some(E) }));
    }
    assert!(served(&late).is_empty());
    o.step(Input::Took { device: device(2), e: E, arc: f[0].1, yes: true });
    let out = o.wait(GROUP_HAND_WAIT_MS);
    assert!(served(&out).is_empty(), "2 hasn't said it yet");
    let out = o.step(Input::Served { device: device(2), e: E, arc: f[0].1, acks: 7 });
    assert_eq!(served(&out), [(1, HALF, copies.len() as u16 - 1 + 7)]);
}

/// A gives an arc to B, B a part of it to C, C a part of that to A. The first draft of this code
/// took that part for served, since A had had the whole ring once: 0.5 % of a group went without.
#[test]
fn a_part_that_comes_back_is_served() {
    let (mut o, f, copies) = shared();
    let (giver, arc) = f[0];
    let from = f[1].0;
    let places = o.places();
    let out = o.comes(0, arc, Came::Link(device(from)));
    assert_eq!(took(&out), [true]);
    let again = flows(&out);
    assert!(again.iter().all(|x| x.0 != from));
    let (more, _) = o.copies(out);
    for i in (4..60).filter(|i| arc.contains(places[*i])) {
        assert!(more.iter().any(|c| c.0 == i || c.1.contains(places[i])) || again.iter().any(|x| x.1.contains(places[i])), "{i}");
    }
    assert!(more.iter().all(|c| copies.iter().all(|x| x.0 != c.0)), "nobody gets a second bundle ({giver})");
}

// --- rule 4 and 5, the limits, a pause ----------------------------------------------------------

#[test]
fn an_arc_is_good_for_a_minute() {
    for (age, serves) in [(60_000, true), (60_001, false)] {
        let mut o = One::new(40, &[], &[]);
        o.now += age;
        let opened = Some(Opened { writer: device(1), seq: 1, sent_ms: T });
        let out = o.step(Input::Envelope { e: E, arc: HALF, came: Came::Relay(3), opened, old_secret: false, new: true });
        assert_eq!(!o.copies(out.clone()).0.is_empty(), serves);
        assert_eq!(acks(&out).len(), usize::from(serves), "an ack says that the arc is served");
        assert_eq!(acks(&o.wait(20_000)).len(), usize::from(!serves), "but the message came");
    }
}

#[test]
fn a_clock_that_is_ahead_makes_no_arc_good_for_longer() {
    let mut o = One::new(40, &[], &[]);
    let opened = Some(Opened { writer: device(1), seq: 1, sent_ms: T + 3_600_000 });
    o.step(Input::Envelope { e: E, arc: Arc::EMPTY, came: Came::Relay(1), opened, old_secret: false, new: true });
    o.now += 60_001;
    let out = o.step(Input::Envelope { e: E, arc: HALF, came: Came::Relay(2), opened, old_secret: false, new: true });
    assert!(out.is_empty(), "{out:?}");
}

fn nth(i: u64) -> EnvelopeId {
    EnvelopeId([i as u8 + 1; 16])
}

#[test]
fn others_pass_on_sixty_messages_of_one_device_in_ten_minutes() {
    let mut o = One::new(40, &[2], &[]);
    let opened = |writer: usize, seq| Some(Opened { writer: device(writer), seq, sent_ms: T });
    for i in 0..60 {
        let out = o.step(Input::Envelope { e: nth(i), arc: HALF, came: Came::Relay(i), opened: opened(1, i + 1), old_secret: false, new: true });
        assert_eq!(acks(&out), [i]);
    }
    let out = o.step(Input::Envelope { e: nth(60), arc: HALF, came: Came::Relay(60), opened: opened(1, 61), old_secret: false, new: true });
    assert!(acks(&out).is_empty(), "the giver goes elsewhere");
    assert_eq!(flows(&out), [(2, Arc::EMPTY)], "the message itself is as good as any");
    let out = o.step(Input::Envelope { e: nth(61), arc: HALF, came: Came::Link(device(2)), opened: opened(1, 62), old_secret: false, new: true });
    assert_eq!(took(&out), [false]);
    let out = o.step(Input::Envelope { e: nth(62), arc: HALF, came: Came::Relay(62), opened: opened(3, 1), old_secret: false, new: true });
    assert_eq!(acks(&out), [62], "somebody else's");
}

#[test]
fn a_writer_over_the_rate_serves_all_by_itself() {
    let mut o = One::new(100, &[1], &[]);
    for i in 0..60 {
        let sent_ms = o.now;
        o.step(Input::Write { e: nth(i), seq: i + 1, sent_ms });
    }
    let before = o.p.first.len();
    let sent_ms = o.now;
    let out = o.step(Input::Write { e: nth(60), seq: 61, sent_ms });
    assert_eq!(flows(&out), [(1, Arc::EMPTY)]);
    assert_eq!(o.p.first.len() - before, 98);
    let e = nth(60);
    assert!(o.p.pieces.values().filter(|p| p.e == e).all(|p| p.arc.is_empty()));
}

#[test]
fn what_doesnt_open_is_passed_on_ten_times_in_ten_minutes() {
    let mut o = One::new(40, &[2], &[]);
    let blind = |i, old_secret| Input::Envelope { e: nth(i), arc: HALF, came: Came::Relay(i), opened: None, old_secret, new: true };
    assert!(acks(&o.step(blind(100, true))).is_empty(), "never under a secret that has been replaced");
    for i in 0..10 {
        let out = o.step(blind(i, false));
        assert_eq!(acks(&out), [i]);
        assert_eq!(flows(&out).iter().map(|f| f.0).collect::<Vec<_>>(), [2], "a link may be able to open it");
    }
    let out = o.step(blind(10, false));
    assert!(acks(&out).is_empty() && flows(&out).is_empty());
    let out = o.step(Input::Envelope { e: nth(0), arc: HALF, came: Came::Relay(99), opened: None, old_secret: true, new: true });
    assert!(acks(&out).is_empty(), "nor one that came under the present one before");
    // with nothing to serve it is kept for later, and goes to the links once it opens
    let out = o.step(Input::Envelope { e: nth(50), arc: Arc::EMPTY, came: Came::Relay(50), opened: None, old_secret: false, new: true });
    assert_eq!(out, [Output::Ack { came: 50 }]);
    let out = o.step(Input::OpensNow { e: nth(50), opened: Opened { writer: device(1), seq: 4, sent_ms: T } });
    assert_eq!(flows(&out), [(2, Arc::EMPTY)]);
}

#[test]
fn over_a_link_only_what_opens_is_taken() {
    let mut o = One::new(40, &[2, 3], &[]);
    let out = o.step(Input::Envelope { e: E, arc: HALF, came: Came::Link(device(2)), opened: None, old_secret: false, new: true });
    assert_eq!(out, [Output::Took { to: device(2), e: E, arc: HALF, yes: false }]);
    assert!(o.p.messages.is_empty());
    let out = o.step(Input::Envelope { e: E, arc: HALF, came: Came::Link(device(77)), opened: None, old_secret: false, new: true });
    assert!(out.is_empty(), "nothing for somebody who is no member");
}

/// A plain message that a link didn't take: it gets a bundle if it stands in what we serve.
#[test]
fn a_link_that_couldnt_open_it_is_served_like_others() {
    let mut o = One::new(6, &[1], &[]);
    let out = o.write();
    assert!(o.copies(out).0.iter().all(|c| c.0 != 1));
    let no = Input::Took { device: device(1), e: E, arc: Arc::EMPTY, yes: false };
    let out = o.step(no.clone());
    assert_eq!(o.copies(out).0, [(1, Arc::EMPTY, true)]);
    assert!(o.step(no).is_empty(), "once");
}

#[test]
fn a_paused_device_passes_nothing_on_until_the_pause_ends() {
    let mut o = One::new(40, &[2], &[]);
    o.step(Input::Paused(true));
    assert!(o.comes(1, HALF, Came::Relay(5)).is_empty(), "no copy, no frame, no ack");
    assert_eq!(took(&o.comes(1, HALF, Came::Link(device(2)))), [false]);
    o.now += 10_000;
    let out = o.step(Input::Paused(false));
    assert_eq!(acks(&out), [5]);
    assert!(!o.copies(out).0.is_empty());

    let mut o = One::new(40, &[2], &[]);
    o.step(Input::Paused(true));
    o.comes(1, HALF, Came::Relay(5));
    assert!(acks(&o.wait(60_000)).is_empty());
    assert_eq!(acks(&o.wait(10)), [5], "too late to serve anybody");
    assert!(o.step(Input::Paused(false)).is_empty());
}

#[test]
fn a_paused_device_still_serves_its_own_messages() {
    let mut o = One::new(100, &[1], &[]);
    o.step(Input::Paused(true));
    let out = o.write();
    assert_eq!(flows(&out).len(), 1);
    assert!(!o.copies(out).0.is_empty());
}

// --- who is a member ----------------------------------------------------------------------------

#[test]
fn whoever_is_no_member_any_more_gets_nothing() {
    let mut o = One::new(20, &[1, 2], &[]);
    let mut out = o.write();
    let gone = [2, 7, 9, 11];
    let copy = out.iter().find_map(|o| if let Output::Copy { copy, to, .. } = o { Some((*copy, which(to))) } else { None }).unwrap();
    out = o.step(Input::Members((0..20).filter(|i| !gone.contains(i)).map(device).collect()));
    out.extend(o.step(Input::Left { copy: copy.0 }));
    let (copies, other) = o.copies(out);
    assert!(copies.iter().all(|c| !gone.contains(&c.0)), "{copies:?}");
    assert!(flows(&other).iter().all(|f| !gone.contains(&f.0)));
    o.now += 1;
    let e = nth(3);
    let sent_ms = o.now;
    let out = o.step(Input::Write { e, seq: 2, sent_ms });
    assert_eq!(flows(&out).iter().map(|f| f.0).collect::<Vec<_>>(), [1]);
}

/// A device chooses its own id, so a cheat can link one that has another member's.
#[test]
fn a_device_with_somebody_elses_id_takes_nothing_from_them() {
    let mut o = One::new(10, &[], &[]);
    let copy_of_3 = MemberDevice { account: [0xee; 32], ..device(3) };
    o.step(Input::Members((0..10).map(device).chain([copy_of_3]).collect()));
    let out = o.write();
    let mut to = Vec::new();
    let mut left = out;
    while let Some(Output::Copy { copy, to: t, .. }) = left.iter().find(|x| matches!(x, Output::Copy { .. })).cloned() {
        to.push(t);
        left = o.step(Input::Left { copy });
    }
    assert!(to.contains(&device(3)) && to.contains(&copy_of_3) && to.len() == 10);
}

/// However often the same message comes with an arc, a device makes at most one copy for each other.
#[test]
fn one_message_costs_a_device_one_stamp_for_each_other_at_most() {
    let mut o = One::new(120, &[], &[]);
    let mut n = 0;
    for i in 0..50u16 {
        let out = o.comes(1, Arc::all_but(i.wrapping_mul(977)), Came::Relay(u64::from(i)));
        n += o.copies(out).0.len();
        let out = o.wait(500);
        n += o.copies(out).0.len();
    }
    assert!(n <= 118, "{n}");
}

/// orch, issue #1, 8205998903: a wait must not count the engine's own delay. The engine hands in
/// what came in the order and with the time in which it came, however late it is itself.
#[test]
fn an_answer_that_came_in_time_counts_however_late_it_is_read() {
    let (mut o, f, _) = shared();
    o.now = T + 900;
    for (d, a) in &f {
        o.step(Input::Took { device: device(*d), e: E, arc: *a, yes: true });
    }
    assert!(o.p.next_at().is_some_and(|t| t > T + GROUP_SHARE_WAIT_MS));
    // no arc on its way: nothing to wake up for
    let quiet = One::new(60, &[1, 2, 3], &[]);
    assert_eq!(quiet.p.next_at(), None);
}

#[test]
fn nothing_is_kept_of_a_message_two_minutes_later() {
    let (mut o, _, _) = shared();
    for _ in 0..200 {
        let out = o.wait(1_000);
        o.copies(out);
    }
    o.step(Input::Tick);
    assert!(o.p.messages.is_empty() && o.p.pieces.is_empty() && o.p.duties.is_empty() && o.p.held.is_empty());
}

// --- the whole group ----------------------------------------------------------------------------

#[test]
fn everybody_who_is_on_gets_it() {
    for (members, contacts, stamp) in [(13, 0, 70), (30, 2, 385), (100, 0, 385), (100, 3, 70)] {
        for seed in 0..6 {
            let mut n = Net::new(members, stamp, contacts);
            n.wrong = 300;
            let r = run(&n, seed);
            assert_eq!(r.missed, 0, "{members} members, seed {seed}");
        }
    }
}

/// `GROUP_PAIRWISE_MAX` is the engine's matter; here a small group works as well.
#[test]
fn also_if_some_say_nothing() {
    for seed in 0..12 {
        let mut n = Net::new(60, 70, seed % 4);
        (n.bads, n.bad) = (150, Bad::Silent);
        assert_eq!(run(&n, seed).missed, 0, "seed {seed}");
    }
}

/// G3's second case: a contact of the writer takes every arc and serves nobody.
#[test]
fn a_contact_who_takes_everything_and_serves_nobody_costs_seconds() {
    for seed in 0..6 {
        let mut n = Net::new(250, 70, 4);
        (n.bad_contact, n.bad) = (true, Bad::Idle);
        let r = run(&n, seed);
        assert!(r.links > 0 && r.most.is_some_and(|t| t < 30_000), "seed {seed}: {:?}", r.most);
    }
}

/// Else only those would have it whom the writer serves first (the driver's first run: 15 of 100).
#[test]
fn a_writer_whose_clock_is_behind_reaches_everybody() {
    for seed in 0..3 {
        let mut n = Net::new(60, 70, 0);
        n.behind_ms = 90_000;
        assert_eq!(run(&n, seed).missed, 0, "seed {seed}");
    }
}

#[test]
#[ignore = "the report's table: cargo test --release -p hp-group -- --ignored --nocapture"]
fn table() {
    for (name, f) in [("plain", (|_: &mut Net| {}) as fn(&mut Net)), ("3 in 10 wrong", |n| n.wrong = 300)] {
        for contacts in [0, 2, 4, 7] {
            for stamp in [70, 385] {
                for members in [30, 250] {
                    let mut n = Net::new(members, stamp, contacts);
                    f(&mut n);
                    let (s, missed, each, writer, busiest) = many(&n, 200);
                    println!("{name:16} {members:4} members, {contacts} contacts, stamp {stamp:3} ms: 95 % {s:5.1} s, missed {:.2} %, stamps each {each:.2} writer {writer} busiest {busiest}", missed * 100.0);
                }
            }
        }
    }
}

#[test]
#[ignore = "the report's table: cargo test --release -p hp-group -- --ignored --nocapture"]
fn table_of_faults() {
    type Fault = (&'static str, fn(&mut Net));
    let faults: [Fault; 12] = [
        ("as planned", |_| {}),
        ("1 in 10 silent", |n| (n.bads, n.bad) = (100, Bad::Silent)),
        ("1 in 20 idle", |n| (n.bads, n.bad) = (50, Bad::Idle)),
        ("1 in 5 idle", |n| (n.bads, n.bad) = (200, Bad::Idle)),
        ("1 in 20 liars", |n| (n.bads, n.bad) = (50, Bad::Liar)),
        ("a bad contact", |n| (n.bad_contact, n.bad) = (true, Bad::Idle)),
        ("3 of 40 lookups miss", |n| n.miss = 75),
        ("2 % of Flow lost", |n| n.lost = 20),
        ("sessions with 10 only", |n| n.writers = Some(10)),
        ("clock 50 s behind", |n| n.behind_ms = 50_000),
        ("clock 70 s behind", |n| n.behind_ms = 70_000),
        ("wide arcs by a cheat", |n| n.wide_arcs = true),
    ];
    for (name, f) in faults {
        for contacts in [0, 4] {
            for stamp in [70, 385] {
                let mut n = Net::new(250, stamp, contacts);
                f(&mut n);
                let (s, missed, each, writer, busiest) = many(&n, if n.wide_arcs { 20 } else { 200 });
                println!("{name:22} {contacts} contacts, stamp {stamp:3} ms: 95 % {s:6.1} s, missed {:.2} %, stamps each {each:.2} writer {writer} busiest {busiest}", missed * 100.0);
            }
        }
    }
}
