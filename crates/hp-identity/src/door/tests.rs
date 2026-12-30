use super::*;
use hp_crypto::test_rng::TestRng;
use rand_core::Rng;

const H: u64 = 3_600_000;
const D: u64 = DAY_MS;

fn id(n: u64) -> [u8; 32] {
    let mut a = [0u8; 32];
    a[24..].copy_from_slice(&n.to_be_bytes());
    a
}

fn way(kind: &str, n: u64) -> Way {
    match kind {
        "given" => Way::Given(n as u32),
        "public" => Way::Public(n as u32),
        "group" => Way::Group(id(n)),
        "friend" => Way::Friend(id(100 + n)),
        _ => panic!("{kind}"),
    }
}

#[derive(Clone, Default)]
struct History {
    came: Vec<Came>,
    blocked: Vec<Blocked>,
    opened: Vec<Opened>,
}

impl History {
    fn door(&self) -> Door {
        Door::work_out(&self.came, &self.blocked, &self.opened)
    }
    fn comes(&mut self, at_ms: u64, who: u64, way: Way) {
        self.came.push(Came { at_ms, who: id(who), way });
    }
    fn block(&mut self, at_ms: u64, who: u64, again: bool) {
        self.blocked.push(Blocked { at_ms, who: id(who), again });
    }
}

const PUB: Way = Way::Public(1);
const GIVEN: Way = Way::Given(1);

/// The answers of `rule.py`, to the millisecond (M5c §3.6). An unblock names the block it undoes, so
/// here it takes the undone blocks out beforehand.
#[test]
fn the_door_is_the_one_of_the_reference_program() {
    let text = include_str!("../../tests/vectors/door.kat");
    let keys: Vec<Way> = text
        .lines()
        .find_map(|l| l.split_once("answers for "))
        .unwrap()
        .1
        .split(' ')
        .map(|k| k.split_once(':').unwrap())
        .map(|(k, n)| way(k, n.parse().unwrap()))
        .collect();
    assert_eq!(keys.len(), 7);
    let (mut histories, mut remembered, mut seen) = (0, 0, BTreeMap::new());
    for record in text.replace("\r\n", "\n").split("\n\n").skip(1) {
        let mut h = History::default();
        let mut undone: BTreeMap<u64, u64> = BTreeMap::new();
        let mut asked = Vec::new();
        for l in record.lines() {
            let f: Vec<&str> = l.split(' ').collect();
            let n = |i: usize| f[i].parse::<u64>().unwrap();
            let named = |s: &str| s.split_once(':').map(|(k, n)| way(k, n.parse().unwrap()));
            match f[0] {
                "in" => h.comes(n(1), n(2), named(f[3]).unwrap()),
                "block" | "word" => h.block(n(1), n(2), f[0] == "word"),
                "undo" => {
                    let t = undone.entry(n(2)).or_default();
                    *t = n(1).max(*t);
                }
                "open" => h.opened.push(Opened { at_ms: n(1), group: named(f[2]).map(|w| if let Way::Group(g) = w { g } else { panic!() }) }),
                "at" => asked.push((n(1), n(2), f[3].to_string())),
                x => panic!("{x}"),
            }
        }
        for (who, t) in undone {
            h.blocked.retain(|b| b.who != id(who) || b.at_ms > t);
        }
        let door = h.door();
        for (now, remembers, want) in asked {
            assert_eq!(u64::from(door.remembers(now)), remembers, "at {now} of\n{record}");
            remembered += u32::from(door.remembers(now));
            let got: String = keys.iter().map(|k| match door.answer(*k, now) { Answer::In => 'i', Answer::Wait => 'w', Answer::NewKey => 'n' }).collect();
            assert_eq!(got, want, "at {now} of\n{record}");
            for c in got.chars() {
                *seen.entry(c).or_insert(0u32) += 1;
            }
        }
        histories += 1;
    }
    assert_eq!(histories, 300);
    assert!(remembered > 300, "{remembered}");
    assert!(seen.values().all(|n| *n > 300) && seen.len() == 3, "{seen:?}");
}

/// Tom comes back whenever the door is open: 2 hours, a day, 12 days, 60 days.
#[test]
fn each_comeback_shuts_the_door_twelve_times_as_long() {
    let mut h = History::default();
    let (mut now, mut shut, mut times) = (0, Vec::new(), 0);
    while now <= 365 * D {
        times += 1;
        assert_eq!(h.door().answer(PUB, now), Answer::In);
        h.comes(now, times, PUB);
        h.block(now, times, true);
        let door = h.door();
        assert_eq!(door.answer(PUB, now), Answer::Wait);
        assert_eq!(door.answer(Way::Public(2), now), Answer::In, "a public copy that he hasn't used");
        assert_eq!(door.answer(GIVEN, now), Answer::In);
        let end = door.opens_at(now).unwrap();
        assert_eq!((door.answer(PUB, end - 1), door.answer(PUB, end)), (Answer::Wait, Answer::In));
        shut.push(end - now);
        now = end;
    }
    assert_eq!(times, 9, "9 times in a year, as the owner was told");
    assert_eq!(shut[0], 2 * H);
    assert!((23 * H..=24 * H).contains(&shut[1]) && (11 * D..=12 * D).contains(&shut[2]), "{shut:?}");
    assert!(shut[3..].iter().all(|w| *w == 60 * D), "{shut:?}");
}

/// orch's attacks on version 17 (8203037604), and one on version 18 (8203274609).
#[test]
fn a_silent_second_account_keeps_no_key_alive() {
    let mut h = History::default();
    h.comes(0, 1, GIVEN);
    h.comes(1, 2, GIVEN);
    h.block(D, 1, false);
    let door = h.door();
    assert!((0..60).all(|d| door.answer(GIVEN, D * d) == Answer::NewKey));
    assert_eq!(door.answer(Way::Given(2), D), Answer::In, "the copy that he got by another app is good once more");
    // a second device let account 3 in before it heard of the block
    h.comes(D + 5, 3, GIVEN);
    assert_eq!(h.door(), door);
    // a plain block does nothing to the other kinds
    let mut h = History::default();
    for (who, w) in [(1, PUB), (2, Way::Group(id(7))), (3, Way::Friend(id(8)))] {
        h.comes(0, who, w);
        h.block(D, who, false);
        assert_eq!(h.door().answer(w, D), Answer::In);
    }
}

#[test]
fn every_way_of_a_blocked_account_is_closed() {
    let mut h = History::default();
    let ways = [GIVEN, Way::Given(2), Way::Group(id(7)), Way::Friend(id(8))];
    for (i, w) in ways.into_iter().enumerate() {
        h.comes(i as u64, 1, w);
    }
    h.block(D, 1, true);
    assert!(ways.iter().all(|w| h.door().answer(*w, D) == Answer::NewKey));
    h.opened.push(Opened { at_ms: 2 * D, group: Some(id(7)) });
    assert_eq!(h.door().answer(Way::Group(id(7)), 2 * D), Answer::In);
    h.blocked.clear();
    assert!(ways.iter().all(|w| h.door().answer(*w, D) == Answer::In), "an unblock leaves nothing of it");
}

#[test]
fn a_friend_who_was_fooled_once_rests_90_days_and_after_that_a_year() {
    let clara = Way::Friend(id(8));
    let mut h = History::default();
    // two of his accounts, let in beforehand and swept out in one go, count as once
    h.comes(0, 1, clara);
    h.comes(1, 2, clara);
    h.block(D, 1, true);
    h.block(D + 9, 2, true);
    assert_eq!(h.door().answer(clara, 91 * D + 8), Answer::NewKey);
    assert_eq!(h.door().answer(clara, 91 * D + 9), Answer::In);
    h.comes(100 * D, 3, clara);
    h.block(101 * D, 3, true);
    assert_eq!(h.door().answer(clara, 466 * D - 1), Answer::NewKey);
    assert_eq!(h.door().answer(clara, 466 * D), Answer::In);
    assert_eq!(h.door().answer(Way::Friend(id(9)), 101 * D), Answer::In, "another friend's count");
    // a friend who is blocked introduces nobody, though they came by no way that anybody knows
    h.block(500 * D, 9, false);
    assert_eq!(h.door().answer(Way::Friend(id(9)), 501 * D), Answer::NewKey);
    h.blocked.pop();
    assert_eq!(h.door().answer(Way::Friend(id(9)), 501 * D), Answer::In);
}

#[test]
fn open_now_ends_it_and_the_door_still_remembers() {
    let mut h = History::default();
    for (n, t) in [(1, 0), (2, 3 * H)] {
        h.comes(t, n, PUB);
        h.block(t, n, true);
    }
    // 24 h fade to 2 h after 30 days * log2(12), 107.5 days
    assert!(h.door().remembers(100 * D) && !h.door().remembers(110 * D));
    h.opened.push(Opened { at_ms: 4 * H, group: None });
    let door = h.door();
    assert!(door.remembers(4 * H) && door.remembers(100 * D));
    assert_eq!((door.answer(PUB, 4 * H - 1), door.answer(PUB, 4 * H)), (Answer::Wait, Answer::In));
    assert_eq!(door.opens_at(4 * H), None);
    h.comes(4 * H, 3, PUB);
    h.block(4 * H, 3, true);
    let end = h.door().opens_at(4 * H).unwrap();
    assert!((11 * D..=13 * D).contains(&(end - 4 * H)), "{end}");
    assert!(!Door::default().remembers(5));
}

/// Two of the user's devices, or a clock that stands still: what happens in one and the same millisecond.
#[test]
fn ties_go_against_the_one_who_comes_back() {
    let mut h = History::default();
    h.comes(0, 1, PUB);
    h.block(D, 1, true);
    h.comes(D, 2, PUB);
    h.block(D, 2, true);
    assert_eq!(h.door().opens_at(D), Some(2 * D), "who came in at the moment of a word came after it");
    let team = Way::Group(id(7));
    h.comes(0, 1, team);
    h.opened.push(Opened { at_ms: D, group: Some(id(7)) });
    h.opened.push(Opened { at_ms: D, group: None });
    assert_eq!((h.door().answer(team, D), h.door().answer(PUB, D)), (Answer::NewKey, Answer::Wait), "opened at the moment of a word is opened before it");
    h.opened.iter_mut().for_each(|o| o.at_ms += 1);
    assert_eq!((h.door().answer(team, D + 1), h.door().answer(PUB, D + 1)), (Answer::In, Answer::In));
}

#[test]
fn words_that_overlap_shut_until_the_last_one_ends() {
    let mut h = History::default();
    h.comes(0, 1, PUB);
    h.comes(1, 2, PUB);
    h.block(2, 1, true);
    h.block(H, 2, true); // was there already: no comeback
    let door = h.door();
    assert_eq!(door.opens_at(2), Some(3 * H));
    assert_eq!((door.answer(PUB, 3 * H - 1), door.answer(PUB, 3 * H)), (Answer::Wait, Answer::In));
    assert_eq!(door.opens_at(1), None);
}

#[test]
fn no_id_and_no_number_in_a_trace() {
    let (g, n) = ([0xabu8; 32], 123_456_789);
    let mut h = History::default();
    for w in [Way::Group(g), Way::Friend(g), Way::Given(n), Way::Public(n)] {
        h.came.push(Came { at_ms: 1, who: g, way: w });
    }
    h.blocked.push(Blocked { at_ms: 2, who: g, again: true });
    h.opened.push(Opened { at_ms: 3, group: Some(g) });
    let s = format!("{:?} {:?} {:?} {:?}", h.came, h.blocked, h.opened, h.door());
    assert!(!s.contains("171") && !s.contains("123456789"), "{s}");
}

#[test]
fn halving_never_grows_and_forgets_after_fourteen() {
    for w in [0, 1, 1000, FIRST_MS, D + 7, MAX_MS - 1, MAX_MS] {
        let mut last = u64::MAX;
        for gap in (0..500 * D).step_by(7 * H as usize - 13).chain([600 * D, 5_000 * D, u64::MAX]) {
            let x = halved(w, gap);
            assert!(x <= w && x <= last && (w == 0 || halved(w - 1, gap) <= x));
            last = x;
            // never below the true curve, by more than the rounding
            let real = w as f64 * 0.5f64.powf(gap as f64 / HALF_MS as f64);
            assert!(x as f64 >= real * (1.0 - 1e-8) - 2.0 && x as f64 <= real * 1.0001 + 1.0, "{w} {gap}: {x} {real}");
        }
        assert_eq!(halved(w, 0), w);
        assert_eq!(halved(w, HALF_MS), w / 2);
    }
    assert!(DOOR_FACTOR * halved(MAX_MS, FORGOTTEN_HALVES * HALF_MS) < FIRST_MS);
}

/// The laws, on random histories: some with times that no clock has.
#[test]
fn nothing_but_the_user_opens_anything() {
    let mut rng = TestRng::seeded(30_12);
    let ways = [GIVEN, Way::Given(2), PUB, PUB, Way::Public(2), Way::Friend(id(8)), Way::Group(id(7))];
    let open = |a: Answer| match a { Answer::In => 2, Answer::Wait => 1, Answer::NewKey => 0 };
    let mut shut = 0;
    for round in 0..6_000u32 {
        let span = [D, 20 * D, 90 * D, 500 * D, u64::MAX / 2][(rng.next_u32() % 5) as usize];
        let at = |rng: &mut TestRng| rng.next_u64() % span;
        let mut h = History::default();
        for who in 1..=1 + u64::from(rng.next_u32() % 7) {
            let t = at(&mut rng);
            for _ in 0..1 + rng.next_u32() % 2 {
                h.comes(t, who, ways[rng.next_u32() as usize % ways.len()]);
            }
            for _ in 0..rng.next_u32() % 3 {
                h.block(t.saturating_add(rng.next_u64() % D), who, !rng.next_u32().is_multiple_of(3));
            }
        }
        if rng.next_u32().is_multiple_of(4) {
            h.opened.push(Opened { at_ms: at(&mut rng), group: [None, Some(id(7))][(rng.next_u32() % 2) as usize] });
        }
        let door = h.door();
        let mut times: Vec<u64> = (0..12).map(|_| at(&mut rng)).collect();
        times.extend(h.blocked.iter().flat_map(|b| [b.at_ms, b.at_ms.saturating_add(3 * H), b.at_ms.saturating_add(D), b.at_ms.saturating_add(59 * D)]));
        // any order, and twice
        let mut twice = h.clone();
        twice.came.extend(h.came.iter().rev().copied());
        twice.blocked.extend(h.blocked.iter().rev().copied());
        twice.opened.extend(h.opened.iter().rev().copied());
        twice.came.rotate_left(round as usize % h.came.len());
        assert_eq!(twice.door(), door);
        for w in ways {
            let theirs = h.blocked.iter().any(|b| w == Way::Friend(b.who) || h.came.iter().any(|c| c.who == b.who && c.way == w));
            for t in &times {
                let a = door.answer(w, *t);
                shut += u32::from(a == Answer::Wait);
                assert!(theirs || a == Answer::In, "a way that nobody blocked has used is open");
                assert!(a != Answer::Wait || matches!(w, Way::Public(_)), "only a public copy makes anybody wait");
            }
        }
        // a newcomer, or somebody who is in, comes by any way at any time
        let mut more = h.clone();
        more.comes(times[rng.next_u32() as usize % times.len()], u64::from(1 + rng.next_u32() % 8), ways[rng.next_u32() as usize % ways.len()]);
        // or the user blocks somebody: once more, or somebody new, from any of their devices
        let mut word = h.clone();
        word.block(times[rng.next_u32() as usize % times.len()], u64::from(1 + rng.next_u32() % 8), !rng.next_u32().is_multiple_of(3));
        for (what, other) in [("a newcomer", more.door()), ("one more block", word.door())] {
            assert!(times.iter().all(|t| other.remembers(*t) >= door.remembers(*t)), "{what} made the door forget");
            for w in ways {
                for t in &times {
                    assert!(open(other.answer(w, *t)) <= open(door.answer(w, *t)), "{what} opened {w:?} at {t}");
                }
            }
        }
    }
    assert!(shut > 3_000, "the door was shut {shut} times: too few to mean anything");
}
