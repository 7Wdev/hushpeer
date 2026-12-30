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
        o.step(Input::Sessions((1..n).map(device).collect()));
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

fn took(out: &[Output]) -> Vec<Answer> {
    out.iter().filter_map(|o| if let Output::Took { answer, .. } = o { Some(*answer) } else { None }).collect()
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
        o.step(Input::StampTime(385));
        o.step(Input::Sessions(Vec::new()));
        let out = o.write();
        let (copies, _) = o.copies(out);
        let places = o.places();
        assert_eq!((copies[0].0, copies.len()), (only, 1));
        assert!((1..200).filter(|i| places[*i] != places[0]).all(|i| copies[0].1.contains(places[i])));
    }
    // and with none at all everybody gets a copy
    let mut o = One::new(200, &[], &(1..200).collect::<Vec<_>>());
    o.step(Input::Sessions(Vec::new()));
    let out = o.write();
    assert_eq!(o.copies(out).0.len(), 199);
}

#[test]
fn a_slow_device_cuts_it_in_eight() {
    let mut o = One::new(500, &[], &[]);
    o.step(Input::StampTime(385));
    let out = o.write();
    assert_eq!(o.copies(out).0.iter().filter(|c| !c.1.is_empty()).count(), 21, "24 devices in an arc at most");
    let mut o = One::new(150, &[], &[]);
    o.step(Input::StampTime(385));
    let out = o.write();
    assert_eq!(o.copies(out).0.iter().filter(|c| !c.1.is_empty()).count(), 8);
}

/// Piece S's change 3: a group in which nobody has written for an hour.
#[test]
fn if_few_seem_on_the_arcs_go_by_all_who_can_ack() {
    let on = [3, 40, 77];
    let off: Vec<usize> = (1..240).filter(|i| !on.contains(i)).collect();
    let mut o = One::new(240, &[], &off);
    let out = o.write();
    let (copies, _) = o.copies(out);
    let places = o.places();
    let arcs: Vec<_> = copies.iter().filter(|c| !c.1.is_empty()).collect();
    assert_eq!(arcs.len(), 24);
    for (to, a, seems_on) in &arcs {
        assert!(a.contains(places[*to]));
        // whoever seems to be on is asked before others; a guess gets mailbox tags at once
        assert_eq!(*seems_on, on.iter().any(|i| a.contains(places[*i])));
        assert_eq!(*seems_on, on.contains(to));
    }
    // a guess that doesn't ack gets nothing more from us, and the arc goes on
    let (first, arc, _) = **arcs.iter().find(|c| !c.2).unwrap();
    let out = o.wait(GROUP_HAND_WAIT_MS);
    let (again, _) = o.copies(out);
    assert!(again.iter().any(|c| c.1 == arc && c.0 != first));
    assert!(again.iter().all(|c| c.0 != first));
}

/// The acks of a quiet group come in while its first message is passed on. Counted anew each time,
/// some 8 of them made the rest look off, and a slow writer sent 250 copies itself (88 s, not 47).
#[test]
fn whether_a_group_is_quiet_is_settled_once_for_a_message() {
    let mut o = One::new(240, &[], &(1..240).collect::<Vec<_>>());
    o.step(Input::StampTime(385));
    let out = o.write();
    let (copies, _) = o.copies(out);
    let arcs = copies.iter().filter(|c| !c.1.is_empty()).count();
    for c in copies.iter().filter(|c| !c.1.is_empty()).skip(1) {
        o.step(Input::Acked { device: device(c.0), e: Some(E) });
    }
    assert!(arcs > GROUP_PARTS_SLOW);
    let out = o.wait(GROUP_HAND_WAIT_MS);
    let (again, _) = o.copies(out);
    assert_eq!((again.len(), again[0].1), (1, copies[0].1), "a guess again");
    // the next message sees them
    let e = nth(1);
    let sent_ms = o.now;
    let out = o.step(Input::Write { e, seq: 2, sent_ms });
    assert!(o.copies(out).0[0].2);
}

/// Rule 4: without a session there is no ack, so an arc for them would be given again and again.
#[test]
fn nobody_without_a_session_is_asked() {
    let mut o = One::new(240, &[], &(1..240).collect::<Vec<_>>());
    o.step(Input::Sessions((1..=31).map(device).collect()));
    let out = o.write();
    let (copies, _) = o.copies(out);
    assert!(copies.iter().filter(|c| !c.1.is_empty()).all(|c| c.0 <= 31));
    assert!(copies.iter().any(|c| !c.1.is_empty()));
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
    let mut all = o.copies(out).0;
    loop {
        let out = o.wait(1_000);
        all.extend(o.copies(out).0);
        if o.p.next_at().is_none() {
            break;
        }
    }
    // all seemed to be on, and none acked: so each gets a second one, for its mailboxes
    for tags in [false, true] {
        let mut to: Vec<usize> = all.iter().filter(|c| c.2 != tags).map(|c| c.0).collect();
        to.sort_unstable();
        assert_eq!(to, (1..200).collect::<Vec<_>>(), "one stamp each");
    }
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
        o.step(Input::Took { device: device(*d), e: E, arc: *a, answer: Answer::Took });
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
        o.step(Input::Took { device: device(*d), e: E, arc: *a, answer: Answer::Took });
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
    let out = o.step(Input::Took { device: device(d), e: E, arc, answer: Answer::CantOpen });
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
        o.step(Input::Took { device: device(*d), e: E, arc: *a, answer: Answer::Took });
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
        for i in [Input::Took { device: device(x), e: E, arc: a, answer: Answer::Took }, Input::Served { device: device(x), e: E, arc: a, acks: 9 }] {
            assert!(o.step(i).is_empty());
        }
    }
    assert!(o.p.pieces.values().any(|p| p.arc == arc && matches!(p.way, Way::Taking { .. })));
}

#[test]
fn a_link_that_goes_gives_its_arc_back_at_once() {
    let (mut o, f, _) = shared();
    let (d, arc) = f[0];
    o.step(Input::Took { device: device(d), e: E, arc, answer: Answer::Took });
    let out = o.step(Input::LinkDown(device(d)));
    let again = flows(&out);
    assert!(!again.is_empty() && again.iter().all(|x| x.0 != d));
}

#[test]
fn a_helper_says_took_at_once_and_served_for_each_part_and_for_all() {
    let mut o = One::new(60, &[1, 2], &[]);
    let out = o.comes(5, HALF, Came::Link(device(1)));
    assert_eq!(took(&out), [Answer::Took]);
    let f = flows(&out);
    assert_eq!(f.len(), 1, "it shares with 2, and not with the giver");
    assert_eq!(f[0].0, 2);
    let (copies, other) = o.copies(out);
    assert!(served(&other).is_empty());
    // its own copies are acked, but for one that never is
    let mut said = Vec::new();
    for (d, _, _) in &copies[1..] {
        said.extend(served(&o.step(Input::Acked { device: device(*d), e: Some(E) })));
    }
    let places = o.places();
    assert!(!said.is_empty() && said.iter().all(|(to, a, _)| *to == 1 && HALF.holds(a) && *a != HALF));
    assert!(said.iter().all(|(_, a, _)| !a.contains(places[copies[0].0])), "not the part that is open");
    // 2 says the same for its own parts, and that is told on
    o.step(Input::Took { device: device(2), e: E, arc: f[0].1, answer: Answer::Took });
    let some = Arc { from: f[0].1.from, to: f[0].1.from.wrapping_add(f[0].1.to.wrapping_sub(f[0].1.from) / 2) };
    let out = o.step(Input::Served { device: device(2), e: E, arc: some, acks: 3 });
    assert_eq!(served(&out), [(1, some, 3)]);
    assert!(o.step(Input::Served { device: device(2), e: E, arc: some, acks: 3 }).is_empty(), "nothing new");
    let out = o.step(Input::Served { device: device(2), e: E, arc: f[0].1, acks: 7 });
    assert_eq!(served(&out), [(1, f[0].1, 7)]);
    let out = o.wait(GROUP_HAND_WAIT_MS);
    assert_eq!(served(&out).last(), Some(&(1, HALF, copies.len() as u16 - 1 + 7)), "all of it, when the last one's time is up");
}

/// One link with a changed app could else fill the memory, and every device's line above it.
#[test]
fn a_flood_of_small_parts_is_told_on_once_for_each_device_at_most() {
    let mut o = One::new(60, &[1, 2], &[]);
    let f = flows(&o.comes(5, HALF, Came::Link(device(1))));
    let arc = f[0].1;
    let mut told = 0;
    for i in 0..arc.to.wrapping_sub(arc.from) - 1 {
        let part = Arc { from: arc.from.wrapping_add(i), to: arc.from.wrapping_add(i + 1) };
        told += o.step(Input::Served { device: device(2), e: E, arc: part, acks: 1 }).len();
    }
    let places = o.places();
    assert!(told > 0 && told <= places.iter().filter(|p| arc.contains(**p)).count());
}

/// Orch's answer to piece 3's point 4: A gave an arc to B, B a part to C, and C does nothing. A must
/// not give away what B has done.
#[test]
fn after_fifteen_seconds_only_what_isnt_served_goes_to_others() {
    let (mut o, f, _) = shared();
    let places = o.places();
    for (d, a) in &f {
        o.step(Input::Took { device: device(*d), e: E, arc: *a, answer: Answer::Took });
    }
    let (b, arc) = f[0];
    for (d, a) in &f[1..] {
        o.step(Input::Served { device: device(*d), e: E, arc: *a, acks: 12 });
    }
    let at: Vec<u16> = (4..60).map(|i| places[i]).filter(|p| arc.contains(*p)).collect();
    let parts = arc.cut(&at, 4);
    for a in [parts[0], parts[2]] {
        o.step(Input::Served { device: device(b), e: E, arc: a, acks: 3 });
    }
    let out = o.wait(T + GROUP_SERVED_WAIT_MS - o.now);
    let again: Vec<Arc> = flows(&out).iter().map(|x| x.1).collect();
    let (copies, _) = o.copies(out);
    for i in (4..60).filter(|i| arc.contains(places[*i])) {
        let open = [parts[1], parts[3]].iter().any(|a| a.contains(places[i]));
        assert_eq!(again.iter().any(|a| a.contains(places[i])) || copies.iter().any(|c| c.0 == i), open, "{i}");
    }
}

/// Piece S's change 2. The second round of a slow device takes longer than the giver waits.
#[test]
fn served_doesnt_wait_for_those_who_seem_off() {
    let off: Vec<usize> = (1..60).filter(|i| i % 3 != 0).collect();
    let mut o = One::new(60, &[1], &off);
    let out = o.comes(5, HALF, Came::Link(device(1)));
    let mut said = served(&out);
    let (mut out, mut on_left) = (out, None);
    // all who seem to be on ack at once
    while let Some(Output::Copy { copy, to, seems_on, .. }) = out.iter().find(|x| matches!(x, Output::Copy { .. })).cloned() {
        out = o.step(Input::Left { copy });
        said.extend(served(&out));
        if seems_on {
            let more = o.step(Input::Acked { device: to, e: Some(E) });
            said.extend(served(&more));
        } else if on_left.is_none() {
            on_left = Some(said.iter().any(|x| x.1 == HALF));
        }
    }
    assert_eq!(on_left, Some(true), "before the first of the second round has left");

    // whether somebody without a session is on can't be told, so that copy counts
    let mut o = One::new(60, &[1], &(2..60).collect::<Vec<_>>());
    o.step(Input::Sessions(Vec::new()));
    let out = o.comes(5, HALF, Came::Link(device(1)));
    assert!(served(&out).is_empty());
    let mine = out.iter().find_map(|x| if let Output::Took { arc, .. } = x { Some(*arc) } else { None });
    assert_eq!(served(&o.copies(out).1).last().map(|x| x.1), mine);
}

/// In a group where few write, a reader has sessions with these alone. If it asked them for each
/// arc, they'd carry the whole group: 433 stamps a minute, and 45 s for a message (orch, 8219585102).
#[test]
fn whoever_knows_few_takes_a_small_part_and_asks_nobody() {
    let mut o = One::new(240, &[1], &[]);
    o.p.acked_ms.clear();
    o.step(Input::Sessions((2..12).map(device).collect()));
    for i in 2..12 {
        o.step(Input::Acked { device: device(i), e: None });
    }
    let out = o.comes(5, HALF, Came::Link(device(1)));
    let Some(Output::Took { arc, answer: Answer::Took, .. }) = out.iter().find(|x| matches!(x, Output::Took { .. })).cloned() else { panic!() };
    assert!(HALF.holds(&arc) && arc.from == HALF.from && arc != HALF);
    let (copies, _) = o.copies(out);
    let places = o.places();
    assert_eq!(copies.len(), GROUP_ARC_DEVICES);
    assert!(copies.iter().all(|c| c.1.is_empty() && arc.contains(places[c.0])));
    // with a second link it can share, and takes as much again
    let mut o = One::new(240, &[1, 3], &[]);
    o.p.acked_ms.clear();
    o.step(Input::Sessions(Vec::new()));
    let out = o.comes(5, HALF, Came::Link(device(1)));
    let Some(Output::Took { arc, .. }) = out.iter().find(|x| matches!(x, Output::Took { .. })).cloned() else { panic!() };
    let n = (2..240).filter(|i| ![3, 5].contains(i) && arc.contains(places[*i])).count();
    assert_eq!(n, 2 * GROUP_ARC_DEVICES);
    // the whole arc if it has sessions
    let mut o = One::new(240, &[1], &[]);
    let out = o.comes(5, HALF, Came::Link(device(1)));
    assert!(out.contains(&Output::Took { to: device(1), e: E, arc: HALF, answer: Answer::Took }));
}

#[test]
fn what_a_link_leaves_of_an_arc_goes_to_others_at_once() {
    let (mut o, f, copies) = shared();
    let places = o.places();
    let (d, arc) = f[0];
    let part = Arc { from: arc.from, to: arc.from.wrapping_add(arc.to.wrapping_sub(arc.from) / 3) };
    // not one that begins elsewhere
    let odd = Arc { from: arc.from.wrapping_add(1), to: arc.to };
    assert!(o.step(Input::Took { device: device(d), e: E, arc: odd, answer: Answer::Took }).is_empty());
    let now = o.now;
    let out = o.step(Input::Took { device: device(d), e: E, arc: part, answer: Answer::Took });
    assert_eq!(o.now, now);
    let again = flows(&out);
    assert!(again.iter().all(|x| x.0 != d));
    let (more, _) = o.copies(out);
    for i in (4..60).filter(|i| arc.contains(places[*i])) {
        let given = again.iter().any(|x| x.1.contains(places[i])) || more.iter().any(|c| c.0 == i);
        assert_eq!(given, !part.contains(places[i]), "{i}");
    }
    assert!(more.iter().all(|c| copies.iter().all(|x| x.0 != c.0)));
    // and it says "served" for the part
    o.step(Input::Served { device: device(d), e: E, arc: part, acks: 4 });
    assert!(o.p.pieces.values().all(|p| p.to != device(d)));
}

/// Rule 3: the copy of whoever seems to be on has no mailbox tags, so it's lost if they aren't.
#[test]
fn whoever_doesnt_ack_in_time_gets_a_copy_for_its_mailboxes() {
    for nobody in [false, true] {
        let mut o = One::new(20, &[], &[]);
        let out = o.write();
        let Some(Output::Copy { copy, to, .. }) = out.first().cloned() else { panic!() };
        let (copies, _) = o.copies(out);
        for (d, _, _) in copies.iter().filter(|c| c.0 != which(&to)) {
            o.step(Input::Acked { device: device(*d), e: Some(E) });
        }
        let out = if nobody { o.step(Input::Nobody { copy }) } else { o.wait(GROUP_HAND_WAIT_MS) };
        assert_eq!(o.copies(out).0, [(which(&to), Arc::EMPTY, false)]);
        assert!(o.wait(60_000).is_empty(), "and no third one");
        // it counts as off until it acks something
        let e = nth(1);
        let sent_ms = o.now;
        let out = o.step(Input::Write { e, seq: 2, sent_ms });
        assert_eq!(o.copies(out).0.last(), Some(&(which(&to), Arc::EMPTY, false)));
    }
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
    assert_eq!(took(&out), [Answer::Took]);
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
fn an_arc_is_good_for_five_minutes() {
    for (age, serves) in [(300_000 - GROUP_HAND_WAIT_MS, true), (300_000, true), (300_001, false)] {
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
    o.now += 300_001;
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
    assert_eq!(took(&out), [Answer::ServesNobody]);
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
    let before = o.p.own.len();
    let sent_ms = o.now;
    let out = o.step(Input::Write { e: nth(60), seq: 61, sent_ms });
    assert_eq!(flows(&out), [(1, Arc::EMPTY)]);
    assert_eq!(o.p.own.len() - before, 98);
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
    assert_eq!(out, [Output::Took { to: device(2), e: E, arc: HALF, answer: Answer::CantOpen }]);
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
    let no = Input::Took { device: device(1), e: E, arc: Arc::EMPTY, answer: Answer::CantOpen };
    let out = o.step(no.clone());
    assert_eq!(o.copies(out).0, [(1, Arc::EMPTY, true)]);
    assert!(o.step(no).is_empty(), "once");
}

#[test]
fn a_paused_device_passes_nothing_on_until_the_pause_ends() {
    let mut o = One::new(40, &[2], &[]);
    o.step(Input::Paused(true));
    assert!(o.comes(1, HALF, Came::Relay(5)).is_empty(), "no copy, no frame, no ack");
    assert_eq!(took(&o.comes(1, HALF, Came::Link(device(2)))), [Answer::ServesNobody]);
    o.now += 10_000;
    let out = o.step(Input::Paused(false));
    assert_eq!(acks(&out), [5]);
    assert!(!o.copies(out).0.is_empty());

    let mut o = One::new(40, &[2], &[]);
    o.step(Input::Paused(true));
    o.comes(1, HALF, Came::Relay(5));
    assert!(acks(&o.wait(300_000)).is_empty());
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

/// Nobody signs an arc, so somebody can send any message to all, each time with a big arc.
#[test]
fn a_device_makes_so_many_copies_for_somebody_elses_message_and_says_nothing() {
    let mut o = One::new(240, &[], &[]);
    let mut n = 0;
    for i in 0..50u16 {
        let out = o.comes(1, Arc::all_but(i.wrapping_mul(977)), Came::Relay(u64::from(i)));
        n += o.copies(out).0.len();
        let out = o.wait(500);
        n += o.copies(out).0.len();
    }
    assert_eq!(n, GROUP_HELP_COPIES);
    let out = o.comes(1, HALF, Came::Relay(99));
    assert!(out.is_empty(), "no ack, so an honest giver finds another one: {out:?}");
    assert!(o.p.duties.is_empty() && o.p.pieces.is_empty());

    // over a link: the last parts are never "served"
    let mut o = One::new(120, &[1], &[]);
    o.step(Input::Sessions(Vec::new()));
    o.p.help_copies = 15;
    for i in 2..120 {
        o.p.acked_ms.remove(&device(i));
    }
    let out = o.comes(3, HALF, Came::Link(device(1)));
    let (copies, other) = o.copies(out);
    let said = served(&other);
    let places = o.places();
    assert_eq!((copies.len(), said.len()), (15, 1), "8 devices in a part");
    for i in (2..120).filter(|i| said.iter().any(|x| x.1.contains(places[*i]))) {
        assert!(i == 3 || copies.iter().any(|c| c.0 == i), "said to be served and isn't: {i}");
    }
}

/// An own message is no help for others, whatever its number of copies.
#[test]
fn neither_limit_counts_for_an_own_message() {
    let mut o = One::new(400, &[], &(1..400).collect::<Vec<_>>());
    o.step(Input::Sessions(Vec::new()));
    let out = o.write();
    let (copies, _) = o.copies(out);
    assert_eq!(copies.len(), 399);
    assert!(o.now < T + GROUP_HELP_RATE_MS, "all in one minute");
}

#[test]
fn a_device_makes_so_many_stamps_a_minute_for_others() {
    let mut o = One::new(60, &[2], &[]);
    o.p.rates.set_help(100, 0);
    let opened = |i| Some(Opened { writer: device(1 + i as usize % 5 * 3), seq: i + 1, sent_ms: T });
    let mut made = 0;
    let mut i = 0;
    let mut pending = Vec::new();
    while o.p.rates.may_help(o.now) {
        let out = o.step(Input::Envelope { e: nth(i), arc: HALF, came: Came::Relay(i), opened: opened(i), old_secret: false, new: true });
        assert_eq!(acks(&out), [i]);
        for x in out {
            // stamps that cost no time
            let mut next = Some(x);
            while let Some(Output::Copy { copy, .. }) = next {
                made += 1;
                pending = o.step(Input::Left { copy });
                next = pending.pop();
            }
        }
        i += 1;
    }
    assert_eq!(made, 100);
    assert!(pending.is_empty() && !o.p.others.is_empty(), "what is taken already waits");
    // no more arcs: a link hears so, by way of relays there is no ack. The message itself goes on
    let out = o.step(Input::Envelope { e: nth(i), arc: HALF, came: Came::Relay(i), opened: opened(i), old_secret: false, new: true });
    assert_eq!((acks(&out).len(), flows(&out)), (0, vec![(2, Arc::EMPTY)]));
    let out = o.step(Input::Envelope { e: nth(i + 1), arc: HALF, came: Came::Link(device(2)), opened: opened(i + 1), old_secret: false, new: true });
    assert_eq!(took(&out), [Answer::ServesNobody]);
    // an own one goes out at once
    let sent_ms = o.now;
    let out = o.step(Input::Write { e: nth(200), seq: 1, sent_ms });
    assert!(out.iter().any(|x| matches!(x, Output::Copy { .. })));
    o.copies(out);
    // and the rest a minute after the first, by itself
    let for_others = |o: &One| o.p.messages.values().filter(|m| m.writer != Some(device(0))).map(|m| m.made).sum::<usize>();
    while o.now < T + GROUP_HELP_RATE_MS {
        assert_eq!(for_others(&o), 100);
        assert!(o.p.next_at().is_some_and(|t| t <= T + GROUP_HELP_RATE_MS));
        let out = o.wait((T + GROUP_HELP_RATE_MS - o.now).min(1_000));
        o.copies(out);
    }
    assert_eq!(for_others(&o), 200);
}

/// Else an attack on some messages holds up all: 120 s in place of 20 at the slow end of 2018.
#[test]
fn the_message_with_the_fewest_copies_comes_first() {
    let mut o = One::new(120, &[], &[]);
    let first = o.comes(1, Arc::all_but(9), Came::Relay(1));
    let Some(Output::Copy { mut copy, .. }) = first.iter().find(|x| matches!(x, Output::Copy { .. })).cloned() else { panic!() };
    for _ in 0..10 {
        let out = o.step(Input::Left { copy });
        let Some(Output::Copy { copy: next, .. }) = out.first().cloned() else { panic!() };
        copy = next;
    }
    let opened = Some(Opened { writer: device(5), seq: 1, sent_ms: T });
    let small = Arc { from: 0, to: 0x1000 };
    o.step(Input::Envelope { e: nth(1), arc: small, came: Came::Relay(2), opened, old_secret: false, new: true });
    let places: Vec<u16> = (0..120).map(|i| place(&nth(1), &device(i))).collect();
    let n = (1..120).filter(|i| *i != 5 && small.contains(places[*i])).count();
    assert!(n > 2);
    for _ in 0..n {
        let out = o.step(Input::Left { copy });
        let Some(Output::Copy { copy: next, e, .. }) = out.first().cloned() else { panic!() };
        assert_eq!(e, nth(1));
        copy = next;
    }
}

/// orch, issue #1, 8205998903: a wait must not count the engine's own delay. The engine hands in
/// what came in the order and with the time in which it came, however late it is itself.
#[test]
fn an_answer_that_came_in_time_counts_however_late_it_is_read() {
    let (mut o, f, _) = shared();
    o.now = T + 900;
    for (d, a) in &f {
        o.step(Input::Took { device: device(*d), e: E, arc: *a, answer: Answer::Took });
    }
    assert!(o.p.next_at().is_some_and(|t| t > T + GROUP_SHARE_WAIT_MS));
    // no arc on its way: nothing to wake up for
    let quiet = One::new(60, &[1, 2, 3], &[]);
    assert_eq!(quiet.p.next_at(), None);
}

#[test]
fn nothing_is_kept_of_a_message_some_minutes_later() {
    let (mut o, _, _) = shared();
    for _ in 0..(2 * GROUP_ARC_LIFE_MS / 1_000) {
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
        assert!(r.links > 0 && r.most[0].is_some_and(|t| t < 30_000), "seed {seed}: {:?}", r.most);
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

/// Piece S: after an hour without messages a writer knows of its links alone that they are on.
#[test]
fn a_quiet_group_gets_it_as_well() {
    for seed in 0..6 {
        let mut n = Net::new(100, 70, 2 * (seed % 3));
        n.knows = Some(0);
        let r = run(&n, seed);
        assert_eq!(r.missed, 0, "seed {seed}");
        assert!(r.most[0].is_some_and(|t| t < 60_000), "{:?}", r.most);
    }
}

/// Piece 3's first point: it was 19 to 109 stamps for each device.
#[test]
fn arcs_are_a_blunt_weapon() {
    let mut n = Net::new(100, 70, 2);
    n.wide_arcs = true;
    let r = run(&n, 1);
    let most = r.in_a_minute.iter().max().unwrap();
    assert_eq!(*most as usize, GROUP_HELP_COPIES);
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
                    println!("{name:16} {members:4} members, {contacts} contacts, stamp {stamp:3} ms: {}", many(&n, 200));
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
    // all of them take two minutes; ONLY=clock does the rows with that in their name
    let only = std::env::var("ONLY").unwrap_or_default();
    for (name, f) in faults.into_iter().filter(|x| x.0.contains(&only)) {
        for contacts in [0, 4] {
            for stamp in [70, 385] {
                let mut n = Net::new(250, stamp, contacts);
                f(&mut n);
                println!("{name:22} {contacts} contacts, stamp {stamp:3} ms: {}", many(&n, if n.wide_arcs { 6 } else { 200 }));
            }
        }
    }
}

#[test]
#[ignore = "the report's table: cargo test --release -p hp-group -- --ignored --nocapture"]
fn table_of_quiet_and_busy() {
    type Case = (&'static str, u64, fn(&mut Net));
    let cases: [Case; 6] = [
        ("no message for an hour", 200, |n| n.knows = Some(0)),
        ("8 in the hour before", 200, |n| n.knows = Some(130)),
        ("10 a minute", 4, |n| (n.messages, n.every_ms) = (30, 6_000)),
        ("20 a minute", 4, |n| (n.messages, n.every_ms) = (60, 3_000)),
        ("20 a minute, no limits", 4, |n| (n.messages, n.every_ms, n.help) = (60, 3_000, (9_999, 99_999, 0))),
        ("10 a minute, 10 write", 4, |n| (n.messages, n.every_ms, n.writers) = (30, 6_000, Some(10))),
    ];
    for (name, runs, f) in cases {
        for contacts in [0, 2, 4] {
            for stamp in [70, 385] {
                let mut n = Net::new(250, stamp, contacts);
                f(&mut n);
                println!("{name:22} {contacts} contacts, stamp {stamp:3} ms: {}", many(&n, runs));
            }
        }
    }
}

/// Every second message goes to all with big arcs. The times are those of the others.
#[test]
#[ignore = "the report's table: cargo test --release -p hp-group -- --ignored --nocapture"]
fn table_of_an_attack() {
    let limits = [("both limits", (GROUP_HELP_COPIES, GROUP_HELP_RATE, GROUP_HELP_MORE)), ("48 for a message", (48, GROUP_HELP_RATE, GROUP_HELP_MORE)), ("none for a minute", (GROUP_HELP_COPIES, 99_999, 0))];
    for (name, help) in limits {
        for (members, contacts, stamp) in [(250, 0, 70), (250, 0, 385), (100, 4, 70), (100, 4, 385)] {
            let mut n = Net::new(members, stamp, contacts);
            (n.messages, n.every_ms, n.wide_arcs, n.spares, n.help) = (16, 4_000, true, true, help);
            println!("{name:17} {members:3} members, {contacts} contacts, stamp {stamp:3} ms: {}", many(&n, 4));
        }
    }
}

/// `N=60 EVERY=1000 C=2 S=385 cargo test --release -p hp-group row_by_hand -- --ignored --nocapture`
#[test]
#[ignore = "one row, by the environment"]
fn row_by_hand() {
    let v = |k: &str, d: u64| std::env::var(k).ok().and_then(|x| x.parse().ok()).unwrap_or(d);
    let u = |k: &str, d: usize| v(k, d as u64) as usize;
    let mut n = Net::new(u("M", 250), v("S", 70), v("C", 0));
    (n.wrong, n.miss, n.messages, n.every_ms) = (v("WRONG", 100), v("MISS", 0), u("N", 1), v("EVERY", 0));
    n.knows = std::env::var("KNOWS").ok().and_then(|x| x.parse().ok());
    (n.writers, n.friends) = (std::env::var("WRITERS").ok().and_then(|x| x.parse().ok()), u("FRIENDS", 0));
    n.help = (u("COPIES", GROUP_HELP_COPIES), u("RATE", GROUP_HELP_RATE), u("MORE", GROUP_HELP_MORE));
    (n.wide_arcs, n.spares) = (v("CHEAT", 0) > 0, v("CHEAT", 0) == 2);
    if v("IDLE", 0) > 0 {
        (n.bads, n.bad) = (v("IDLE", 0), Bad::Idle);
    }
    println!("ROW {}", many(&n, v("RUNS", 200)));
}
