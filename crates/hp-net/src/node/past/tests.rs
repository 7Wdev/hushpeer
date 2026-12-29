use super::super::register_again_tests::{actor, Quiet};
use super::*;

const T: u64 = 1_800_000_000_000;
const MIN: u64 = 60_000;
const DAY: u64 = 24 * 60 * MIN;

fn at(n: u8) -> SocketAddrV4 {
    SocketAddrV4::new(Ipv4Addr::new(198, 51, 100, n), 4_000)
}

#[test]
fn an_anchor_that_was_lost_is_visited_at_once_then_ever_less_often() {
    let mut p = Past::default();
    assert_eq!(p.tick(&[at(1), at(2)], T).0, vec![], "no visit to a present anchor");
    let mut visits = Vec::new();
    for s in 1..=3_600 {
        let due = p.tick(&[at(2)], T + s * 1_000).0;
        assert!(due.iter().all(|a| *a == at(1)));
        visits.extend(due.iter().map(|_| s));
    }
    assert_eq!(visits, vec![1, 61, 181, 421, 901, 1_501, 2_101, 2_701, 3_301]);
}

#[test]
fn a_past_anchor_is_forgotten_when_it_no_longer_holds_anything() {
    let mut p = Past::new(AnchorsHad(vec![(at(1), T - 7 * DAY + 1), (at(2), T - 7 * DAY)]), T);
    assert_eq!(p.tick(&[], T).0, vec![at(1)]);
    let (due, tell) = p.tick(&[], T + 10 * MIN);
    assert_eq!((due, tell), (vec![], Some(AnchorsHad(vec![]))), "and the engine forgets it, too");
}

#[test]
fn the_newest_are_remembered() {
    let had: Vec<(SocketAddrV4, u64)> = (1..=20).map(|n| (at(n), T - u64::from(n) * MIN)).collect();
    let mut p = Past::new(AnchorsHad(had.clone()), T);
    let due = p.tick(&[], T).0;
    assert_eq!(due, had[..PAST_ANCHORS_MAX].iter().map(|(a, _)| *a).collect::<Vec<_>>());
}

/// The engine hears of a new anchor at once, and otherwise now and then.
#[test]
fn the_engine_is_told_what_to_keep() {
    let mut p = Past::default();
    assert_eq!(p.tick(&[at(1)], T).1, Some(AnchorsHad(vec![(at(1), T)])));
    let mut told = 0;
    for m in 1..=180 {
        told += usize::from(p.tick(&[at(1)], T + m * MIN).1.is_some());
    }
    assert_eq!(told as u64, 180 * MIN / TELL_EVERY.as_millis() as u64);
    // the clock is set back by a day: the times go with it, and nothing is kept for longer
    let had = p.tick(&[at(1), at(2)], T - DAY).1.unwrap();
    assert!(had.0.iter().all(|(_, t)| *t == T - DAY));
    assert_eq!(p.tick(&[], T - DAY + 1).0, vec![at(1), at(2)], "and the way back isn't put off");
    assert_eq!(format!("{had:?}"), "AnchorsHad(2)", "Debug names none");
}

/// The private tags are shown on links to anchors of before as well: else a relay that gives links
/// away never got what waits for them there (§6.2).
#[tokio::test]
async fn a_link_to_an_anchor_of_before_counts_as_an_anchors_link() {
    let (mut a, (mut events, _i, _l)) = actor(Quiet::default());
    a.past = Past::new(AnchorsHad(vec![(at(2), T)]), T);
    a.anchors.push(AnchorLink { link: 1, relay_node_key: [1; 32], addr: at(1), full: false });
    assert!(!a.past.answered(at(9), [3; 32]), "a stranger's address");
    assert!(a.past.answered(at(2), [2; 32]));
    a.tell_anchor_links();
    let links = std::iter::from_fn(|| events.try_recv().ok()).find_map(|e| if let NetEvent::AnchorLinks(v) = e { Some(v) } else { None });
    assert_eq!(links, Some(vec![1, 2]), "of the links 1 to 3");
}
