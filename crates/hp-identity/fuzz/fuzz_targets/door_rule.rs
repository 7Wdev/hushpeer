#![no_main]
// M5c §3.6: any history of comings, blocks and openings, 8 bytes each, with any op ids. No panic at any
// time, any order gives the same door, and neither a newcomer nor one more block ever opens anything.

use hp_identity::door::{Answer, Blocked, Came, Door, Opened, Way};
use hp_wire::sync::OpId;

const HOUR: u64 = 3_600_000;

fn way(b: u8) -> Way {
    match b % 7 {
        0 | 1 => Way::Given(u32::from(b % 7)),
        2 | 3 => Way::Public(u32::from(b % 7)),
        4 | 5 => Way::Friend([b % 7; 32]),
        _ => Way::Group([7; 32]),
    }
}

fn rank(a: Answer) -> u8 {
    match a {
        Answer::In => 2,
        Answer::Wait => 1,
        Answer::NewKey => 0,
    }
}

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let (mut came, mut blocked, mut opened, mut times) = (vec![], vec![], vec![], vec![0, u64::MAX]);
    for op in data.chunks_exact(8).take(32) {
        // the last hours stand for times that no clock has
        let hour = u64::from(u32::from_be_bytes([0, op[3], op[4], op[5]]));
        let at_ms = if hour > 0xff_ff00 { u64::MAX - (hour & 0xff) } else { hour * HOUR };
        let who = [op[1] % 16; 32];
        let id = OpId { counter: 1 + u64::from(op[6]), device_id: [1 + op[7] % 3; 16] };
        match op[0] % 7 {
            0..=2 => came.push(Came { id, at_ms, who, way: way(op[2]) }),
            3 => blocked.push(Blocked { id, at_ms, who, again: true }),
            4 => blocked.push(Blocked { id, at_ms, who, again: false }),
            5 => opened.push(Opened { id, group: None }),
            _ => opened.push(Opened { id, group: Some([7; 32]) }),
        }
        times.extend([at_ms, at_ms.saturating_add(2 * HOUR), at_ms.saturating_add(700 * HOUR)]);
    }
    let doors = |came: &[Came], blocked: &[Blocked]| -> Vec<Door> { times.iter().map(|t| Door::work_out(came, blocked, &opened, *t)).collect() };
    let all = doors(&came, &blocked);
    for (t, door) in times.iter().zip(&all) {
        assert!(door.opens_at().is_none_or(|o| o > *t));
        assert!(!door.remembers() || blocked.iter().any(|b| b.again));
    }
    let no_more_open = |others: &[Door], what: &str| {
        for ((t, door), other) in times.iter().zip(&all).zip(others) {
            assert!(other.remembers() >= door.remembers(), "{what}");
            for w in (0..7).map(way) {
                assert!(rank(other.answer(w)) <= rank(door.answer(w)), "{what}: {w:?} at {t}");
            }
        }
    };
    if let Some(c) = came.pop() {
        came.insert(0, c);
        assert_eq!(doors(&came, &blocked), all);
        came.push(Came { way: way(data[2].wrapping_add(1)), ..c });
        no_more_open(&doors(&came, &blocked), "one who comes");
        came.pop();
    }
    if let Some(b) = blocked.last().copied() {
        blocked.reverse();
        assert_eq!(doors(&came, &blocked), all);
        blocked.push(Blocked { id: OpId { counter: b.id.counter + 1, ..b.id }, at_ms: b.at_ms.saturating_add(HOUR), ..b });
        no_more_open(&doors(&came, &blocked), "one more block");
    }
});
