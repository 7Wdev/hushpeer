use super::super::register_again_tests::{actor, Keep, Quiet};
use super::*;
use ThereStatus::{Brought, Nobody, NotNow};

/// The client is on link 1, and link 2 is another one's, link 3 nobody's.
fn anchor() -> (Actor<Quiet>, Keep) {
    let (mut a, keep) = actor(Quiet::default());
    a.cfg.pow_bits = 1;
    a.relay = Some(RelayIdentity::new([9; 32], relay_id::week_of(now_ms() / 1000), 1));
    for l in [1, 2] {
        a.on_net_msg(l, NetMsg::Register(vec![RegisterItem { tag: [100 + l as u8; 8], hold_until_min: 0, flags: 0 }]));
    }
    a.said.clear();
    (a, keep)
}

fn at(ip: u8) -> Endpoint {
    Endpoint::ipv4([198, 51, 100, ip], 4_433)
}

fn take(a: &mut Actor<Quiet>, link: LinkId, tags: &[[u8; 8]]) {
    a.on_net_msg(link, NetMsg::TakeThere { answer: true, tags: tags.to_vec() });
}

/// The words that go out at a tick `later` ms from now.
fn words(a: &mut Actor<Quiet>, later: u64) -> Vec<(LinkId, [u8; 8], ThereStatus)> {
    a.said.clear();
    a.tick_there(now_ms() + later);
    a.said.iter().flat_map(|(l, m)| if let NetMsg::There(v) = m { v.iter().map(|(t, s)| (*l, *t, *s)).collect() } else { Vec::new() }).collect()
}

/// Both lookups of `t` end, and the first of them had found `found`.
fn end(a: &mut Actor<Quiet>, t: [u8; 8], found: &[SocketAddrV4]) {
    let ls = [tagdir::tag_infohash(&t), tagdir::held_infohash(&t)].map(|ih| (For::Taken, ih));
    if !found.is_empty() {
        a.on_taken(&ls[0], found.to_vec());
    }
    for l in &ls {
        a.looked_up(l);
    }
}

fn hello(link: u8) -> NetMsg {
    let id = RelayIdentity::new([9; 32], relay_id::week_of(now_ms() / 1000), 1);
    NetMsg::RelayHello(Box::new(id.hello(&[link; 32], CAP_DATA_RELAY, 256)))
}

/// The three answers, each to whoever wants word, and to nobody else.
#[tokio::test]
async fn a_client_hears_what_came_of_each_tag() {
    let (mut a, _k) = anchor();
    let (gone, off, there) = ([1; 8], [2; 8], [3; 8]);
    take(&mut a, 1, &[gone, off, there]);
    a.on_net_msg(2, NetMsg::TakeThere { answer: false, tags: vec![gone] });
    assert_eq!(words(&mut a, 0), [], "the lookups run");
    let ended = now_ms();
    end(&mut a, gone, &[]);
    end(&mut a, off, &[SocketAddrV4::new(Ipv4Addr::new(198, 51, 100, 7), 1)]);
    end(&mut a, there, &[SocketAddrV4::new(Ipv4Addr::new(198, 51, 100, 8), 1)]);
    assert_eq!(words(&mut a, 0), [(1, gone, Nobody)]);
    // handed to somebody who has shown no hello: that is no way to anywhere
    a.handed_over(3, &[there]);
    assert_eq!(words(&mut a, 0), []);
    a.on_net_msg(3, hello(3));
    a.handed_over(3, &[[8; 8], there]);
    assert_eq!(words(&mut a, 0), [(1, there, Brought)]);
    // (from when the lookups ended: checking a hello takes its time on a busy machine)
    a.said.clear();
    a.tick_there(ended + BROUGHT_WAIT_MS - 1);
    assert!(a.said.is_empty(), "it isn't given up before its time");
    assert_eq!(words(&mut a, BROUGHT_WAIT_MS), [(1, off, NotNow)]);
    // asked again while the tag isn't looked up again yet: what is known of it
    take(&mut a, 1, &[gone, there]);
    a.handed_over(3, &[there]);
    let mut w = words(&mut a, 0);
    w.sort_unstable_by_key(|(_, t, _)| *t);
    assert_eq!(w, [(1, gone, Nobody), (1, there, Brought)]);
}

/// A tag that another client registered here: the bundle has come to its anchor. The own registration, or an
/// invite's, says nothing.
#[tokio::test]
async fn the_recipients_anchor_may_be_this_one() {
    let (mut a, _k) = anchor();
    take(&mut a, 1, &[[101; 8], [102; 8]]);
    assert_eq!(words(&mut a, 0), [(1, [102; 8], Brought)]);
    a.on_net_msg(2, NetMsg::Register(vec![RegisterItem { tag: [50; 8], hold_until_min: 0, flags: REG_RESERVED_INVITE_TAG }]));
    take(&mut a, 1, &[[50; 8]]);
    assert_eq!(words(&mut a, 0), []);
    // and a hand-over to that client counts, though it is no relay
    a.on_net_msg(2, NetMsg::Register(vec![RegisterItem { tag: [51; 8], hold_until_min: 0, flags: 0 }]));
    a.there.trips.entry([51; 8]).or_default().clients.push(([1; 32], u64::MAX));
    a.taking.pays([1; 32], 0);
    a.handed_over(2, &[[51; 8]]);
    assert!(a.there.say[&[1; 32]].contains(&([51; 8], Brought)));
}

/// What has no room is said at once, and nothing is kept for whoever has left.
#[tokio::test]
async fn a_client_hears_that_there_is_no_room() {
    let (mut a, _k) = anchor();
    for c in 0..5u8 {
        take(&mut a, 1, &(0..20).map(|i| [c, i, 1, 1, 1, 1, 1, 1]).collect::<Vec<_>>());
    }
    let w = words(&mut a, 0);
    assert_eq!(w.len(), 100 - 64);
    assert!(w.iter().all(|(l, _, s)| (*l, *s) == (1, NotNow)));
    take(&mut a, 2, &[[0, 0, 1, 1, 1, 1, 1, 1]]);
    a.there.gone(&[1; 32]);
    assert_eq!(a.there.trips.values().map(|t| t.clients.len()).sum::<usize>(), 1);
    // the tags are forgotten in the end, and with them all that was kept beside
    let later = now_ms() + 3_600_000;
    a.tick_taking(later);
    a.tick_there(later);
    assert!(a.there.trips.is_empty() && a.there.looks.is_empty() && a.there.say.is_empty());
}

fn fetch(a: &mut Actor<Quiet>, link: LinkId, ip: u8, key: u8, tag: u8) {
    a.on_net_msg(link, NetMsg::FetchThere { relay: at(ip), node_key: [key; 32], tag: [tag; 8] });
}

/// A piece comes from the relay that the client names, over the anchor, to all who wait for it.
#[tokio::test]
async fn an_anchor_fetches_a_piece_from_the_relay_named() {
    let (mut a, _k) = anchor();
    a.on_net_msg(3, hello(3));
    fetch(&mut a, 1, 3, 3, 40);
    fetch(&mut a, 2, 3, 3, 40);
    fetch(&mut a, 1, 3, 3, 41);
    let asked = |a: &Actor<Quiet>| a.said.iter().filter(|(_, m)| matches!(m, NetMsg::FetchBundle { .. })).map(|(l, _)| *l).collect::<Vec<_>>();
    assert_eq!(asked(&a), [3, 3], "each piece once");
    // an answer from somebody else, and one that nobody asked for
    a.on_net_msg(2, NetMsg::BundleReply { invite_tag: [40; 8], bundle: Some(vec![1]) });
    a.on_net_msg(3, NetMsg::BundleReply { invite_tag: [42; 8], bundle: Some(vec![2]) });
    a.said.clear();
    a.on_net_msg(3, NetMsg::BundleReply { invite_tag: [40; 8], bundle: Some(vec![7; 900]) });
    a.on_net_msg(3, NetMsg::BundleReply { invite_tag: [41; 8], bundle: None });
    let mut got: Vec<(LinkId, u8, usize)> = a.said.iter().filter_map(|(l, m)| if let NetMsg::BundleReply { invite_tag, bundle } = m { Some((*l, invite_tag[0], bundle.as_ref().map_or(0, Vec::len))) } else { None }).collect();
    got.sort_unstable();
    assert_eq!(got, [(1, 40, 900), (1, 41, 0), (2, 40, 900)], "none there is an answer, too");
    assert!(a.there.fetches.is_empty());
}

/// Whoever is no client is not served. A client can't have another client asked, nor hear that it is here,
/// and it can send the anchor to few strangers, to none on a private network.
#[tokio::test]
async fn a_client_cannot_point_the_anchor_at_anybody() {
    let (mut a, _k) = anchor();
    fetch(&mut a, 3, 9, 9, 40);
    assert!(a.there.fetches.is_empty(), "no client");
    // client 2 is linked, and no relay
    fetch(&mut a, 1, 2, 2, 40);
    assert!(!a.said.iter().any(|(_, m)| matches!(m, NetMsg::FetchBundle { .. })));
    assert_eq!(words(&mut a, FETCH_WAIT_MS), [(1, [40; 8], NotNow)], "as if nobody had answered");
    for ip in [[192, 168, 1, 1], [127, 0, 0, 1], [10, 0, 0, 1]] {
        a.on_net_msg(1, NetMsg::FetchThere { relay: Endpoint::ipv4(ip, 4_433), node_key: [9; 32], tag: [41; 8] });
        assert!(a.there.fetches.is_empty(), "{ip:?}");
        assert_eq!(words(&mut a, 0), [(1, [41; 8], NotNow)]);
    }
    a.there.named.clear();
    let now = now_ms();
    let v = |n: u8, port: u16| SocketAddrV4::new(Ipv4Addr::new(203, 0, 113, n), port);
    let mut t = There::default();
    assert_eq!((1..=9).filter(|p| t.may_name([1; 32], v(1, *p), now)).count(), NAMED_PER_IP);
    assert_eq!((2..=200).filter(|n| t.may_name([1; 32], v(*n, 1), now)).count(), NAMED_CLIENT_HOUR - NAMED_PER_IP);
    assert!(!t.may_name([2; 32], v(1, 1), now), "whoever asks");
    let all = (2..=9u8).flat_map(|c| (0..60).map(move |i| (c, i))).filter(|(c, i)| t.may_name([*c; 32], SocketAddrV4::new(Ipv4Addr::new(203, 0, *c, *i), 1), now)).count();
    assert_eq!(all, NAMED_HOUR - NAMED_CLIENT_HOUR);
    assert!(t.may_name([1; 32], v(1, 1), now + 3_600_000));
}

/// The anchor dials whoever isn't linked, and asks once a valid hello has come. Another key there, or no
/// hello, and the client hears it.
#[tokio::test]
async fn the_relay_named_is_asked_after_its_hello() {
    let (mut a, _k) = anchor();
    let addr = |ip: u8| SocketAddrV4::new(Ipv4Addr::new(198, 51, 100, ip), 4_433);
    a.netlinks.remove(&3);
    for (ip, key) in [(20, 3), (21, 4), (22, 5)] {
        fetch(&mut a, 1, ip, key, ip);
        assert!(a.holder_dialing.contains_key(&addr(ip)));
    }
    // 21: somebody else. 22: nobody
    a.taken_dialed(addr(21), Some([66; 32]));
    a.taken_dialed(addr(22), None);
    let mut w = words(&mut a, 0);
    w.sort_unstable_by_key(|(_, t, _)| *t);
    assert_eq!(w, [(1, [21; 8], NotNow), (1, [22; 8], NotNow)]);
    a.taken_dialed(addr(20), Some([3; 32]));
    a.netlinks.insert(3, NetLink { peer: [3; 32], reasm: NetReassembly::default(), seq: 0 });
    let asked = |a: &Actor<Quiet>| a.said.iter().any(|(l, m)| *l == 3 && matches!(m, NetMsg::FetchBundle { invite_tag } if *invite_tag == [20; 8]));
    assert!(!asked(&a), "before its hello");
    a.on_net_msg(3, hello(3));
    assert!(asked(&a));
    // its link ends before the answer
    a.there.gone(&[3; 32]);
    assert_eq!(words(&mut a, 0), [(1, [20; 8], NotNow)]);
}

/// The client's side: one anchor alone is asked, only its words count, and a piece is said to be of
/// the relay that has it.
#[tokio::test]
async fn a_device_asks_one_anchor_and_hears_only_it() {
    let (mut a, mut keep) = actor(Quiet::default());
    let mut heard = |a: &mut Actor<Quiet>| -> Vec<NetEvent> {
        let _ = a;
        std::iter::from_fn(|| keep.0.try_recv().ok()).filter(|e| matches!(e, NetEvent::There(_) | NetEvent::ObjectPiece { .. })).collect()
    };
    let far = Anchor { endpoint: at(9), node_key: [9; 32] };
    a.take_by(1, vec![[1; 8]]);
    a.ask_through(1, far, vec![[2; 8]]);
    assert!(a.said.is_empty(), "link 1 is no anchor's");
    let e = heard(&mut a);
    assert!(matches!(&e[..], [NetEvent::There(x), NetEvent::There(y)] if x[..] == [(Tag([1; 8]), NotNow)] && y[..] == [(Tag([2; 8]), NotNow)]));
    for l in [1u8, 2] {
        a.anchors.push(AnchorLink { link: l.into(), relay_node_key: [l; 32], addr: SocketAddrV4::new(Ipv4Addr::new(198, 51, 100, l), 1), full: false, kept: Vec::new() });
    }
    a.take_by(1, (0..25).map(|i| [i; 8]).collect());
    a.ask_through(1, far, vec![[2; 8], [3; 8]]);
    assert_eq!(a.said.iter().map(|(l, _)| *l).collect::<Vec<_>>(), [1; 4], "two for the tags, one for each piece");
    a.on_net_msg(3, NetMsg::There(vec![([1; 8], Nobody)]));
    a.on_net_msg(2, NetMsg::BundleReply { invite_tag: [2; 8], bundle: Some(vec![1]) });
    assert!(heard(&mut a).is_empty());
    a.on_net_msg(1, NetMsg::There(vec![([1; 8], Nobody), ([3; 8], NotNow)]));
    a.on_net_msg(1, NetMsg::BundleReply { invite_tag: [2; 8], bundle: Some(vec![1]) });
    a.on_net_msg(1, NetMsg::BundleReply { invite_tag: [3; 8], bundle: Some(vec![1]) });
    let e = heard(&mut a);
    assert!(matches!(&e[..], [NetEvent::There(w), NetEvent::ObjectPiece { by, tag, piece: Some(_) }] if w.len() == 2 && by.0 == [9; 32] && tag.0 == [2; 8]), "{}", e.len());
}
