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

#[derive(Clone, Default)]
struct History {
    came: Vec<Came>,
    blocked: Vec<Blocked>,
    opened: Vec<Opened>,
}

impl History {
    fn door(&self, now: u64) -> Door {
        Door::work_out(&self.came, &self.blocked, &self.opened, now)
    }
    fn answer(&self, way: Way, now: u64) -> Answer {
        self.door(now).answer(way)
    }
    /// The next op of a device that has heard of all before it.
    fn next(&self) -> OpId {
        let used = self.came.iter().map(|c| c.id).chain(self.blocked.iter().map(|b| b.id)).chain(self.opened.iter().map(|o| o.id));
        op(1 + used.map(|i| i.counter).max().unwrap_or(0), 0)
    }
    fn comes(&mut self, at_ms: u64, who: u64, way: Way) {
        self.came.push(Came { id: self.next(), at_ms, who: id(who), way });
    }
    fn block(&mut self, at_ms: u64, who: u64, again: bool) {
        self.blocked.push(Blocked { id: self.next(), at_ms, who: id(who), again });
    }
    fn open(&mut self, group: Option<[u8; 32]>) {
        self.opened.push(Opened { id: self.next(), group });
    }
}

fn op(counter: u64, device: u8) -> OpId {
    OpId { counter, device_id: [device + 1; 16] }
}

const PUB: Way = Way::Public(1);
const GIVEN: Way = Way::Given(1);

/// The reference's cases, with the clocks and counters of several devices, and what this door answers
/// (`tests/vectors/door-answers.kat`; the reference keeps its own answers until it has these). With
/// `HP_WRITE_VECTORS=1` they are written anew.
#[test]
fn the_door_answers_the_cases_of_the_reference() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(root.join("../../reference/vectors/m5c-door-ridc-inputs.kat")).unwrap().replace("\r\n", "\n");
    let account = |name: &str| *hp_crypto::hash(name.as_bytes()).first_chunk::<32>().unwrap();
    let mut out = String::from("# What crates/hp-identity/src/door.rs answers to reference/vectors/m5c-door-ridc-inputs.kat, in its format.\n# The ways of a case stand in the order of their names.\n");
    let (mut cases, mut asked, mut seen) = (0, 0, BTreeMap::<&str, u32>::new());
    for record in text.split("\n\n").filter(|r| r.starts_with("case ")) {
        let mut h = History::default();
        let mut ways: BTreeMap<String, Way> = BTreeMap::new();
        let mut numbers: Vec<String> = Vec::new();
        out.push_str(&format!("\n{}\n", record.lines().next().unwrap()));
        for l in record.lines().skip(1) {
            let f: BTreeMap<&str, &str> = l.split(' ').filter_map(|w| w.split_once('=')).collect();
            let w: Vec<&str> = l.split(' ').collect();
            let ms = |k: &str| f[k].parse::<u64>().unwrap();
            if w[0] == "ask" {
                let door = h.door(ms("now"));
                out.push_str(&format!("ask now={} remembers={}", ms("now"), u8::from(door.remembers())));
                for (name, way) in &ways {
                    let rests = door.rests.get(way).copied().filter(|_| !door.closed.contains(way));
                    let (kind, a) = match (door.answer(*way), rests) {
                        (Answer::In, _) => ("in", "in".to_string()),
                        (Answer::Wait, _) => ("wait", format!("wait:{}", door.opens_at().unwrap())),
                        (Answer::NewKey, Some(t)) => ("plain", format!("plain:{t}")),
                        (Answer::NewKey, None) => ("new", "new".to_string()),
                    };
                    *seen.entry(kind).or_default() += 1;
                    out.push_str(&format!(" {name}={a}"));
                }
                out.push('\n');
                asked += 1;
                continue;
            }
            let (c, d) = w[1].split_once('.').unwrap();
            let id = op(c.parse().unwrap(), d.parse().unwrap());
            let mut way = |name: &str| {
                let (kind, n) = name.split_once(':').unwrap();
                let number = numbers.iter().position(|x| x == name).unwrap_or_else(|| {
                    numbers.push(name.to_string());
                    numbers.len() - 1
                }) as u32;
                let way = match kind {
                    "given" => Way::Given(number),
                    "public" => Way::Public(number),
                    "group" => Way::Group(account(n)),
                    "friend" => Way::Friend(account(n)),
                    _ => panic!("{name}"),
                };
                ways.insert(name.to_string(), way);
                way
            };
            match w[2] {
                "came" => {
                    let way = way(f["way"]);
                    h.came.push(Came { id, at_ms: ms("at"), who: account(f["who"]), way });
                }
                "block" => {
                    way(&format!("friend:{}", f["who"]));
                    h.blocked.push(Blocked { id, at_ms: ms("at"), who: account(f["who"]), again: f["again"] == "1" });
                }
                "open" => h.opened.push(Opened { id, group: None }),
                "let" => {
                    way(&format!("group:{}", f["group"]));
                    h.opened.push(Opened { id, group: Some(account(f["group"])) });
                }
                x => panic!("{x}"),
            }
        }
        cases += 1;
    }
    assert_eq!((cases, asked), (317, 5_736));
    assert!(seen.len() == 4 && seen.values().all(|n| *n > 300), "{seen:?}");
    let path = root.join("tests/vectors/door-answers.kat");
    if std::env::var_os("HP_WRITE_VECTORS").is_some() {
        std::fs::write(&path, &out).unwrap();
    }
    let want = std::fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
    for (n, (a, b)) in out.lines().zip(want.lines()).enumerate() {
        assert_eq!(a, b, "line {}", n + 1);
    }
    assert_eq!(out.len(), want.len());
}

/// Tom comes back whenever the door is open: 2 hours, a day, 12 days, 60 days.
#[test]
fn each_comeback_shuts_the_door_twelve_times_as_long() {
    let mut h = History::default();
    let (mut now, mut shut, mut times) = (0, Vec::new(), 0);
    while now <= 365 * D {
        times += 1;
        assert_eq!(h.answer(PUB, now), Answer::In);
        h.comes(now, times, PUB);
        h.block(now, times, true);
        let door = h.door(now);
        assert_eq!(door.answer(PUB), Answer::Wait);
        assert_eq!(door.answer(Way::Public(2)), Answer::In, "a public copy that he hasn't used");
        assert_eq!(door.answer(GIVEN), Answer::In);
        let end = door.opens_at().unwrap();
        assert_eq!((h.answer(PUB, end - 1), h.answer(PUB, end)), (Answer::Wait, Answer::In));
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
    assert!((0..60).all(|d| h.answer(GIVEN, D * d) == Answer::NewKey));
    let door = h.door(2 * D);
    assert_eq!(door.answer(Way::Given(2)), Answer::In, "the copy that he got by another app is good once more");
    // a second device let account 3 in before it heard of the block
    h.comes(D + 5, 3, GIVEN);
    assert_eq!(h.door(2 * D), door);
    // a plain block does nothing to the other kinds
    let mut h = History::default();
    for (who, w) in [(1, PUB), (2, Way::Group(id(7))), (3, Way::Friend(id(8)))] {
        h.comes(0, who, w);
        h.block(D, who, false);
        assert_eq!(h.answer(w, D), Answer::In);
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
    assert!(ways.iter().all(|w| h.answer(*w, D) == Answer::NewKey));
    h.open(Some(id(7)));
    assert_eq!(h.answer(Way::Group(id(7)), 2 * D), Answer::In);
    h.blocked.clear();
    assert!(ways.iter().all(|w| h.answer(*w, D) == Answer::In), "an unblock leaves nothing of it");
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
    assert_eq!(h.answer(clara, 91 * D + 8), Answer::NewKey);
    assert_eq!(h.answer(clara, 91 * D + 9), Answer::In);
    h.comes(100 * D, 3, clara);
    h.block(101 * D, 3, true);
    assert_eq!(h.answer(clara, 466 * D - 1), Answer::NewKey);
    assert_eq!(h.answer(clara, 466 * D), Answer::In);
    assert_eq!(h.answer(Way::Friend(id(9)), 101 * D), Answer::In, "another friend's count");
    // a friend who is blocked introduces nobody, though they came by no way that anybody knows
    h.block(500 * D, 9, false);
    assert_eq!(h.answer(Way::Friend(id(9)), 501 * D), Answer::NewKey);
    h.blocked.pop();
    assert_eq!(h.answer(Way::Friend(id(9)), 501 * D), Answer::In);
}

#[test]
fn open_now_ends_it_and_the_door_still_remembers() {
    let mut h = History::default();
    for (n, t) in [(1, 0), (2, 3 * H)] {
        h.comes(t, n, PUB);
        h.block(t, n, true);
    }
    // 24 h fade to 2 h after 30 days * log2(12), 107.5 days
    assert!(h.door(100 * D).remembers() && !h.door(110 * D).remembers());
    assert_eq!(h.answer(PUB, 4 * H), Answer::Wait);
    h.open(None);
    assert!(h.door(4 * H).remembers() && h.door(100 * D).remembers());
    assert_eq!((h.answer(PUB, 4 * H), h.door(4 * H).opens_at()), (Answer::In, None));
    h.comes(4 * H, 3, PUB);
    h.block(4 * H, 3, true);
    let end = h.door(4 * H).opens_at().unwrap();
    assert!((11 * D..=13 * D).contains(&(end - 4 * H)), "{end}");
    assert!(!Door::default().remembers());
}

/// Two of the user's devices, or a clock that stands still: what happens in one and the same millisecond.
#[test]
fn ties_go_against_the_one_who_comes_back() {
    let mut h = History::default();
    h.comes(0, 1, PUB);
    h.block(D, 1, true);
    h.came.push(Came { id: op(1, 1), at_ms: D, who: id(2), way: PUB });
    h.block(D, 2, true);
    assert_eq!(h.door(D).opens_at(), Some(2 * D), "who came in at the moment of a word came after it");
    // two ops with the same counter can't have heard of each other: such an "Open now" ends the word of
    // the device with the lower id, and not the other way round
    let team = Way::Group(id(7));
    h.comes(0, 3, team);
    h.blocked.push(Blocked { id: op(9, 1), at_ms: D, who: id(3), again: true });
    for (device, want) in [(0, Answer::NewKey), (2, Answer::In)] {
        h.opened = vec![Opened { id: op(9, device), group: Some(id(7)) }];
        assert_eq!(h.answer(team, D), want);
    }
}

#[test]
fn words_that_overlap_shut_until_the_last_one_ends() {
    let mut h = History::default();
    h.comes(0, 1, PUB);
    h.comes(1, 2, PUB);
    h.block(2, 1, true);
    assert_eq!(h.door(2).opens_at(), Some(2 + 2 * H));
    h.block(H, 2, true); // was there already: no comeback
    assert_eq!(h.door(H).opens_at(), Some(3 * H));
    assert_eq!((h.answer(PUB, 3 * H - 1), h.answer(PUB, 3 * H)), (Answer::Wait, Answer::In));
}

/// orch's holes in the rules before (8229139964, 8230980270): a device whose clock was four years ahead.
#[test]
fn a_clock_that_is_ahead_opens_nothing_and_open_now_still_opens() {
    let clara = Way::Friend(id(8));
    let far = 4 * 365 * D;
    let mut h = History::default();
    for (n, t) in [(1, 0), (2, D), (3, 3 * D)] {
        h.comes(t, n, PUB);
        h.block(t + H, n, true);
    }
    h.comes(2 * D, 4, clara);
    h.block(2 * D + H, 4, true);
    let before = h.door(5 * D);
    assert_eq!((before.answer(PUB), before.answer(clara)), (Answer::Wait, Answer::NewKey));
    // a seller is blocked, plainly, by the device that is ahead: nothing else changes
    let mut seller = h.clone();
    seller.comes(far, 5, GIVEN);
    seller.block(far + H, 5, false);
    for t in [5 * D, 14 * D, 15 * D, 91 * D, 93 * D] {
        assert_eq!((seller.answer(PUB, t), seller.answer(clara, t)), (h.answer(PUB, t), h.answer(clara, t)), "{t}");
    }
    // a word from the future shuts at once and for its whole time, and moves on with the clock
    let mut word = h.clone();
    word.comes(far, 6, PUB);
    word.block(far, 6, true);
    let long = |t: u64| word.door(t).opens_at().unwrap() - t;
    assert!((59 * D..=60 * D).contains(&long(5 * D)) && long(100 * D) >= D, "{} {}", long(5 * D), long(100 * D));
    // one tap ends it, whatever the clock of that device shows
    word.open(None);
    assert_eq!((word.answer(PUB, 5 * D), word.answer(PUB, far + H)), (Answer::In, Answer::In));
    // an "Open now" ends nothing that is said later
    word.comes(6 * D, 7, PUB);
    word.block(6 * D, 7, true);
    assert_eq!(word.answer(PUB, 6 * D), Answer::Wait);
}

/// Two devices let him in, the later one with a lower counter: no further way in takes the factor away
/// (orch, 8231174653). And a comeback on a device that hadn't heard of the word counts as one.
#[test]
fn one_way_in_after_the_word_is_enough() {
    let mut h = History::default();
    h.came.push(Came { id: op(1, 0), at_ms: 0, who: id(1), way: PUB });
    h.blocked.push(Blocked { id: op(40, 1), at_ms: 3 * D, who: id(1), again: true });
    h.came.push(Came { id: op(50, 0), at_ms: 2 * D, who: id(2), way: PUB });
    h.blocked.push(Blocked { id: op(60, 0), at_ms: 4 * D, who: id(2), again: true });
    let long = |h: &History| h.door(4 * D).opens_at().unwrap() - 4 * D;
    assert!(long(&h) > 23 * H, "by its counter it came after the word, though its clock was behind");
    let before = long(&h);
    h.came.push(Came { id: op(10, 2), at_ms: 2 * D + 5, who: id(2), way: PUB });
    assert_eq!(long(&h), before);
    h.came.remove(1);
    assert_eq!(long(&h), 2 * H, "with that one alone he was there already");
}

/// orch's hole (8236584877): he comes on a device that is a day ahead, and is blocked on another one that
/// hasn't heard of it. Or he comes once more, on a device that hasn't heard of the block. In both orders of
/// the counters the word is one at the door, and it closes the group and rests the friend by which he came.
#[test]
fn a_way_in_that_is_later_than_the_block_counts() {
    let clara = Way::Friend(id(8));
    for (came, block) in [(5, 9), (9, 5)] {
        for way in [PUB, clara, GIVEN, Way::Group(id(7))] {
            let mut h = History::default();
            h.blocked.push(Blocked { id: op(block, 1), at_ms: H, who: id(1), again: true });
            assert_eq!(h.answer(way, 2 * H), Answer::In);
            h.came.push(Came { id: op(came, 0), at_ms: D, who: id(1), way });
            for now in [H, 2 * H, 3 * H - 1] {
                assert_eq!(h.answer(way, now), if way == PUB { Answer::Wait } else { Answer::NewKey }, "{way:?} {now}");
            }
            // it's the first word about anybody: it lasts no longer for that
            assert_eq!(h.answer(PUB, 3 * H), Answer::In);
            assert_eq!(h.answer(clara, H + 90 * D), Answer::In);
        }
    }
    // it comes after an earlier word by the time or by the counter: the factor holds
    let mut h = History::default();
    h.blocked.push(Blocked { id: op(3, 1), at_ms: 0, who: id(1), again: true });
    h.came.push(Came { id: op(1, 1), at_ms: 0, who: id(1), way: PUB });
    h.blocked.push(Blocked { id: op(9, 1), at_ms: H, who: id(2), again: true });
    h.came.push(Came { id: op(2, 0), at_ms: 2 * D, who: id(2), way: PUB });
    assert!(h.door(H).opens_at().unwrap() > H + 23 * H);
}

#[test]
fn no_id_and_no_number_in_a_trace() {
    let (g, n) = ([0xabu8; 32], 123_456_789);
    let mut h = History::default();
    for w in [Way::Group(g), Way::Friend(g), Way::Given(n), Way::Public(n)] {
        h.came.push(Came { id: op(1, 0), at_ms: 1, who: g, way: w });
    }
    h.blocked.push(Blocked { id: op(2, 0), at_ms: 2, who: g, again: true });
    h.opened.push(Opened { id: op(1, 0), group: Some(g) });
    let s = format!("{:?} {:?} {:?} {:?}", h.came, h.blocked, h.opened, h.door(3));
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

/// The laws, on random histories: with clocks that are wrong, times that no clock has, and counters that
/// say nothing about the time.
#[test]
fn nothing_but_the_user_opens_anything() {
    let mut rng = TestRng::seeded(30_12);
    let ways = [GIVEN, Way::Given(2), PUB, PUB, Way::Public(2), Way::Friend(id(8)), Way::Group(id(7))];
    let open = |a: Answer| match a { Answer::In => 2, Answer::Wait => 1, Answer::NewKey => 0 };
    let (mut shut, mut remembered) = (0, 0);
    for round in 0..6_000u32 {
        let span = [D, 20 * D, 90 * D, 500 * D, u64::MAX / 2][(rng.next_u32() % 5) as usize];
        let at = |rng: &mut TestRng| rng.next_u64() % span;
        // an op's counter follows the time, up to 40 off, or nothing at all
        let ordered = !rng.next_u32().is_multiple_of(4);
        let oid = |rng: &mut TestRng, t: u64| {
            let c = if ordered { (u128::from(t.min(span)) * 60 / u128::from(span)) as u64 + rng.next_u64() % 40 } else { rng.next_u64() % 100 };
            op(1 + c, (rng.next_u32() % 3) as u8)
        };
        let mut h = History::default();
        for who in 1..=1 + u64::from(rng.next_u32() % 7) {
            let t = at(&mut rng);
            for _ in 0..1 + rng.next_u32() % 2 {
                let way = ways[rng.next_u32() as usize % ways.len()];
                h.came.push(Came { id: oid(&mut rng, t), at_ms: t, who: id(who), way });
            }
            for _ in 0..rng.next_u32() % 3 {
                // one in five is dated before he came, by a device whose clock is behind
                let t = if rng.next_u32().is_multiple_of(5) { t.saturating_sub(rng.next_u64() % D) } else { t.saturating_add(rng.next_u64() % D) };
                h.blocked.push(Blocked { id: oid(&mut rng, t), at_ms: t, who: id(who), again: !rng.next_u32().is_multiple_of(3) });
            }
        }
        if rng.next_u32().is_multiple_of(4) {
            let t = at(&mut rng);
            h.opened.push(Opened { id: oid(&mut rng, t), group: [None, Some(id(7))][(rng.next_u32() % 2) as usize] });
        }
        let mut times: Vec<u64> = (0..5).map(|_| at(&mut rng)).collect();
        times.extend(h.blocked.iter().flat_map(|b| [b.at_ms, b.at_ms.saturating_add(3 * H), b.at_ms.saturating_add(59 * D)]));
        let doors: Vec<Door> = times.iter().map(|t| h.door(*t)).collect();
        // any order, and twice
        let mut twice = h.clone();
        twice.came.extend(h.came.iter().rev().copied());
        twice.blocked.extend(h.blocked.iter().rev().copied());
        twice.opened.extend(h.opened.iter().rev().copied());
        twice.came.rotate_left(round as usize % h.came.len());
        // a newcomer, or somebody who is in, comes by any way at any time
        let mut more = h.clone();
        let t = times[rng.next_u32() as usize % times.len()];
        more.came.push(Came { id: oid(&mut rng, t), at_ms: t, who: id(u64::from(1 + rng.next_u32() % 8)), way: ways[rng.next_u32() as usize % ways.len()] });
        // or the user blocks somebody: once more, or somebody new, from any of their devices
        let mut word = h.clone();
        let t = times[rng.next_u32() as usize % times.len()];
        word.blocked.push(Blocked { id: oid(&mut rng, t), at_ms: t, who: id(u64::from(1 + rng.next_u32() % 8)), again: !rng.next_u32().is_multiple_of(3) });
        // or taps "Open now" on a device that has heard everything
        let mut tapped = h.clone();
        tapped.open(None);
        for (t, door) in times.iter().zip(&doors) {
            assert_eq!(twice.door(*t), *door);
            remembered += u32::from(door.remembers());
            let (more, word, tapped) = (more.door(*t), word.door(*t), tapped.door(*t));
            assert_eq!((tapped.opens_at(), tapped.remembers()), (None, door.remembers()));
            for w in ways {
                let theirs = h.blocked.iter().any(|b| w == Way::Friend(b.who) || h.came.iter().any(|c| c.who == b.who && c.way == w));
                let a = door.answer(w);
                shut += u32::from(a == Answer::Wait);
                assert!(theirs || a == Answer::In, "a way that nobody blocked has used is open");
                assert!(a != Answer::Wait || matches!(w, Way::Public(_)), "only a public copy makes anybody wait");
                assert!(open(tapped.answer(w)) >= open(a), "\"Open now\" shut something");
                for (what, other) in [("a newcomer", &more), ("one more block", &word)] {
                    assert!(open(other.answer(w)) <= open(a), "{what} opened {w:?} at {t}");
                    assert!(other.remembers() >= door.remembers(), "{what} made the door forget");
                }
            }
        }
    }
    assert!(shut > 3_000 && remembered > 3_000, "shut {shut} times, remembered {remembered}: too few to mean anything");
}
