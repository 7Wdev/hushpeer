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
    a.cfg.pow_bits = 1;
    a.past = Past::new(AnchorsHad(vec![(at(2), T)]), T);
    a.anchors.push(AnchorLink { link: 1, relay_node_key: [1; 32], addr: at(1), full: false, kept: Vec::new() });
    assert!(!a.past.answered(at(9), [3; 32]), "a stranger's address");
    assert!(a.past.answered(at(2), [2; 32]));
    a.past_answered([2; 32]);
    a.on_net_msg(2, hello(&a, 2));
    assert_eq!(told(&mut events), Some(vec![1, 2]), "of the links 1 to 3");
}

fn hello(a: &Actor<Quiet>, peer: u8) -> NetMsg {
    let id = RelayIdentity::new([9; 32], relay_id::week_of(now_ms() / 1000), a.cfg.pow_bits);
    NetMsg::RelayHello(Box::new(id.hello(&[peer; 32], CAP_DATA_RELAY, 256)))
}

fn told(events: &mut mpsc::UnboundedReceiver<NetEvent>) -> Option<Vec<LinkId>> {
    std::iter::from_fn(|| events.try_recv().ok()).filter_map(|e| if let NetEvent::AnchorLinks(v) = e { Some(v) } else { None }).last()
}

/// An address moves on: whoever has an anchor's now gets the private tags only as a relay that has
/// shown itself, and not for a hello that isn't its own. The hello counts in whichever order it and
/// the end of the dial are heard of.
#[tokio::test]
async fn whoever_has_an_anchors_address_now_is_no_anchor_until_its_hello() {
    let (mut a, (mut events, _i, _l)) = actor(Quiet::default());
    a.cfg.pow_bits = 1;
    a.past = Past::new(AnchorsHad(vec![(at(1), T), (at(2), T), (at(3), T)]), T);
    assert!(a.past.answered(at(1), [1; 32]));
    a.past_answered([1; 32]);
    a.tell_anchor_links();
    assert_eq!(told(&mut events), Some(vec![]), "a passer-by");
    // somebody else's hello, passed on: one check, and that was it
    let other = hello(&a, 7);
    a.on_net_msg(1, other);
    assert!(!a.past.awaits_hello(&[1; 32]));
    let own = hello(&a, 1);
    a.on_net_msg(1, own);
    a.tell_anchor_links();
    assert_eq!(told(&mut events), Some(vec![]), "nor on a second try on this link");
    // a relay whose hello was there first
    let early = hello(&a, 2);
    a.on_net_msg(2, early);
    assert_eq!(told(&mut events), None);
    assert!(a.past.answered(at(2), [2; 32]));
    a.past_answered([2; 32]);
    assert_eq!(told(&mut events), Some(vec![2]));
    // and one whose link went down in between keeps nothing
    let early = hello(&a, 3);
    a.on_net_msg(3, early);
    a.past.link_down(3);
    assert!(a.past.answered(at(3), [3; 32]));
    a.past_answered([3; 32]);
    assert_eq!(told(&mut events), None);
}

/// What waits at an anchor of before is for the clients of its tags, and a device that has started again
/// has another node key. So it registers there as soon as the hello is checked, and nowhere before.
#[tokio::test]
async fn a_device_registers_at_its_anchor_of_before_at_once() {
    let (mut a, (_events, _i, _l)) = actor(Quiet::default());
    a.cfg.pow_bits = 1;
    a.my_tags = vec![[1; 8], [2; 8]];
    a.past = Past::new(AnchorsHad(vec![(at(2), T), (at(3), T)]), T);
    let registered = |a: &mut Actor<Quiet>| -> Vec<(LinkId, usize)> { std::mem::take(&mut a.said).into_iter().filter_map(|(l, m)| if let NetMsg::Register(v) = m { Some((l, v.len())) } else { None }).collect() };
    assert!(a.past.answered(at(2), [2; 32]) && a.past.answered(at(3), [3; 32]));
    a.past_answered([2; 32]);
    assert_eq!(registered(&mut a), [], "it may be anybody");
    a.on_net_msg(2, hello(&a, 2));
    assert_eq!(registered(&mut a), [(2, 2)]);
    a.on_net_msg(3, hello(&a, 7));
    assert_eq!(registered(&mut a), [], "somebody else's hello");
    // one that is an anchor again has the tags already
    a.anchors.push(AnchorLink { link: 2, relay_node_key: [2; 32], addr: at(2), full: false, kept: Vec::new() });
    a.back_at(&[2; 32]);
    assert_eq!(registered(&mut a), []);
}
