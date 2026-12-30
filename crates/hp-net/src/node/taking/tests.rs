use super::super::register_again_tests::{Quiet, actor};
use super::*;

const T: u64 = 1_800_000_000_000;
const MIN: u64 = 60_000;

fn at(ip: u8, port: u16) -> SocketAddrV4 {
    SocketAddrV4::new(Ipv4Addr::new(198, 51, 100, ip), port)
}

/// A device without an anchor waits a minute from its first sight of a relay. Being offline, when a
/// search finds nobody, doesn't count.
#[test]
fn a_device_is_alone_only_after_a_minute_among_relays() {
    let mut t = Taking::default();
    assert!(!t.alone(T));
    t.searched(false, T);
    assert!(!t.alone(T + 60 * MIN), "offline for an hour");
    t.searched(true, T + 60 * MIN);
    t.searched(true, T + 60 * MIN + 30_000);
    assert!(!t.alone(T + 61 * MIN - 1));
    assert!(t.alone(T + 61 * MIN));
    t.searched(false, T + 62 * MIN);
    assert!(!t.alone(T + 70 * MIN), "offline again");
    t.searched(true, T + 70 * MIN);
    t.anchored();
    assert!(!t.alone(T + 80 * MIN), "it has one");
}

/// Of the addresses found, those of known relays are all gone to, at once. A stranger's gets one try in
/// ten minutes, its IP two, all strangers together 120 in an hour.
#[test]
fn strangers_are_tried_seldom_and_known_relays_always() {
    let rng = &mut hp_link::rng::OsRng;
    // a whole lookup, whose answers come one by one
    fn look(t: &mut Taking, found: &[SocketAddrV4], now: u64) -> Vec<SocketAddrV4> {
        let rng = &mut hp_link::rng::OsRng;
        let mut go: Vec<_> = found.iter().flat_map(|a| t.choose([1; 20], vec![*a], now, rng)).collect();
        go.extend(t.ended(&[1; 20], now, rng));
        assert!(t.found.is_empty());
        go
    }
    let mut t = Taking::default();
    assert_eq!(look(&mut t, &[at(1, 1)], T), [at(1, 1)]);
    assert_eq!(look(&mut t, &[at(1, 1)], T + 10 * MIN - 1), []);
    // it answered as a relay: no stranger any more
    t.peers.insert([1; 32], (at(1, 1), Some(T + 10_000), T));
    t.checked(&[1; 32], true, T);
    for s in 0..100 {
        assert_eq!(t.choose([1; 20], vec![at(1, 1)], T + s, rng), [at(1, 1)]);
    }
    t.found.clear();
    // one IP with many ports
    let many: Vec<SocketAddrV4> = (1..=50).map(|p| at(2, p)).collect();
    let tries: usize = (0..60).map(|m| look(&mut t, &many, T + m * MIN).len()).sum();
    assert_eq!(tries, 2 * 6, "two in ten minutes");
    // many IPs: two for each lookup, 120 in an hour, and the known one still among them
    let mut t2 = Taking { known: t.known.clone(), ..Default::default() };
    let mut all: Vec<SocketAddrV4> = (10..=250).map(|n| at(n, 1)).collect();
    all.push(at(1, 1));
    let mut strangers = 0;
    for s in 0..59 * 6 {
        let go = look(&mut t2, &all, T + s * 10_000);
        assert!(go.contains(&at(1, 1)) && go.len() <= 1 + STRANGERS_EARLY + STRANGERS_LATER);
        strangers += go.len() - 1;
    }
    assert_eq!(strangers, STRANGERS_HOUR);
}

/// Whoever answers a lookup first, with many addresses, takes the first place and no more: the others
/// have theirs drawn at the end.
#[test]
fn who_answers_first_does_not_take_every_place() {
    let rng = &mut hp_link::rng::OsRng;
    let mut honest = 0;
    for n in 0..400 {
        let mut t = Taking::default();
        let first = t.choose([1; 20], vec![at(3, 1)], T, rng);
        assert_eq!(first, [at(3, 1)]);
        assert_eq!(t.choose([1; 20], vec![at(4, 1), at(5, 1), at(6, 1)], T, rng), []);
        honest += usize::from(t.choose([1; 20], vec![at(7, 1)], T, rng).contains(&at(7, 1)) || t.ended(&[1; 20], T + n, rng).contains(&at(7, 1)));
    }
    assert!((60..=140).contains(&honest), "one in four: {honest} of 400");
}

/// One client can't have the anchor ask the DHT without end, and takes nobody else's room. A tag is
/// looked up more and more rarely, whoever asks.
#[test]
fn a_client_has_its_own_room_for_lookups() {
    let mut t = Taking::default();
    let tags = |c: u8, n: u16| -> Vec<[u8; 8]> { (0..n).map(|i| [c, (i >> 8) as u8, i as u8, 0, 0, 0, 0, 0]).collect() };
    let mut asked = |c: u8, tags: &[[u8; 8]], now: u64| t.asked([c; 32], tags, 512, now);
    assert_eq!(asked(1, &tags(1, 1_000), T).len() as u64, CLIENT_TAGS_BURST);
    assert_eq!(asked(2, &tags(2, 3), T).len(), 3);
    // the same tag from both: one lookup in five seconds, and no new one any more
    assert!(asked(3, &tags(2, 3), T + LOOKUP_AGAIN_MS - 1).is_empty());
    assert_eq!(asked(3, &tags(2, 3), T + LOOKUP_AGAIN_MS), tags(2, 3).into_iter().map(|t| (t, true)).collect::<Vec<_>>());
    assert_eq!(asked(1, &tags(4, 1_000), T + 10_000).len(), 10, "one a second");
    // somebody who asks every five seconds for an hour
    let n = (2..720).filter(|i| !asked(3, &tags(2, 1), T + i * 5_000).is_empty()).count();
    assert!((14..=18).contains(&n), "{n} in an hour");
    assert!(t.asked([5; 32], &tags(5, 9), 2, T).len() == 2, "no more than there is room for");
}

/// Only a relay takes anything anywhere, and only for its clients.
#[tokio::test]
async fn an_anchor_works_for_its_clients_only() {
    let (mut a, _keep) = actor(Quiet::default());
    let ask = NetMsg::TakeThere { answer: false, tags: vec![[7; 8]] };
    a.on_net_msg(1, ask.clone());
    assert!(a.taking.tags.is_empty(), "no relay");
    a.cfg.pow_bits = 1;
    a.relay = Some(RelayIdentity::new([9; 32], relay_id::week_of(now_ms() / 1000), 1));
    a.on_net_msg(1, ask.clone());
    assert!(a.taking.tags.is_empty(), "no client");
    a.on_net_msg(1, NetMsg::Register(vec![RegisterItem { tag: [1; 8], hold_until_min: 0, flags: 0 }]));
    a.on_net_msg(2, ask.clone());
    assert!(a.taking.tags.is_empty(), "another one's client");
    a.on_net_msg(1, ask);
    assert_eq!((a.taking.tags.len(), a.lookups.waits(For::Taken)), (1, 0), "looked up at once");
    a.tick_taking(now_ms() + LOOKUP_AGAIN_MS + ASKED_KEEP_MS + 1);
    assert!(a.taking.tags.is_empty());
}

/// Sender: with an anchor it asks that one and looks nothing up. Without, it goes itself to contacts'
/// anchors after a while, and never to anybody else's. A relay goes itself.
#[tokio::test]
async fn a_sender_asks_its_anchor_and_goes_itself_only_when_it_has_none() {
    let looked = |a: &Actor<Quiet>| a.sought.len();
    let (c, o) = (vec![[1; 8]], vec![[2; 8]]);
    let (mut a, _k) = actor(Quiet::default());
    a.cfg.anchors = true;
    a.seek(c.clone(), o.clone());
    assert_eq!(looked(&a), 0, "it waits for an anchor");
    a.taking.alone_since = Some(now_ms() - ALONE_MS);
    a.seek(c.clone(), o.clone());
    assert_eq!(a.sought.keys().copied().collect::<Vec<_>>(), c, "to its contact's");
    a.anchors.push(AnchorLink { link: 1, relay_node_key: [1; 32], addr: at(1, 1), full: false, kept: Vec::new() });
    let before = a.netlinks[&1].seq;
    a.sought.clear();
    a.seek(c.clone(), o.clone());
    assert_eq!((looked(&a), a.netlinks[&1].seq), (2, before + 1), "one message with both");
    a.seek(c.clone(), o.clone());
    assert_eq!(a.netlinks[&1].seq, before + 1, "and again only after a while");
    a.anchors.clear();
    a.sought.clear();
    a.relay = Some(RelayIdentity::new([9; 32], 1, 1));
    a.taking.anchored();
    a.seek(c, o);
    assert_eq!(looked(&a), 2, "a relay's address is public");
}

/// Whoever answered and shows no valid hello is left again: its link ends, and its address stays a
/// stranger's.
#[tokio::test]
async fn whoever_is_no_relay_is_left() {
    let (mut a, _k) = actor(Quiet::default());
    a.cfg.pow_bits = 1;
    let id = RelayIdentity::new([9; 32], relay_id::week_of(now_ms() / 1000), 1);
    let hello = |peer: u8| NetMsg::RelayHello(Box::new(id.hello(&[peer; 32], CAP_DATA_RELAY, 256)));
    a.relay = Some(RelayIdentity::new([8; 32], 1, 1));
    for n in 1..=3 {
        a.taking.dialing.insert(at(n, 1));
    }
    // its own hello, there before the dial's end was heard of
    a.on_net_msg(1, hello(1));
    a.taken_dialed(at(1, 1), Some([1; 32]));
    // somebody else's
    a.taken_dialed(at(2, 1), Some([2; 32]));
    a.on_net_msg(2, hello(7));
    // none at all
    a.taken_dialed(at(3, 1), Some([3; 32]));
    assert_eq!(a.taking.known.keys().copied().collect::<Vec<_>>(), vec![at(1, 1)]);
    assert_eq!(a.taking.peers.len(), 2);
    a.tick_taking(now_ms() + HELLO_WAIT.as_millis() as u64 + 1);
    assert_eq!(a.taking.peers.keys().copied().collect::<Vec<_>>(), vec![[1; 32]]);
    // and the relay's link once nothing leads there any more
    a.tick_taking(now_ms() + LINK_KEEP_MS + 1);
    assert!(a.taking.peers.is_empty());
}
