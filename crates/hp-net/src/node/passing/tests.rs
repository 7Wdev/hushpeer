//! At the anchor: link 1 is client B, a mailbox behind a NAT; 2 and 3 ask. At the client: link 1 is
//! its anchor.

use super::super::register_again_tests::{actor, Keep, Quiet};
use super::*;

const FIRST: [u8; 8] = [1; 8];
const SECOND: [u8; 8] = [2; 8];
const THIRD: [u8; 8] = [3; 8];
const OTHER: [u8; 8] = [9; 8];

fn relay() -> (Actor<Quiet>, Keep) {
    let (mut a, keep) = actor(Quiet::default());
    a.relay = Some(RelayIdentity::new([7; 32], 2_918, 1));
    (a, keep)
}

fn add_link(a: &mut Actor<Quiet>, l: LinkId) {
    a.netlinks.insert(l, NetLink { peer: [l as u8; 32], reasm: NetReassembly::default(), seq: 0 });
}

fn register(a: &mut Actor<Quiet>, l: LinkId, tags: &[[u8; 8]]) {
    a.on_net_msg(l, NetMsg::Register(tags.iter().map(|t| RegisterItem { tag: *t, hold_until_min: 0, flags: 0 }).collect()));
    a.said.clear();
}

fn fetch(a: &mut Actor<Quiet>, l: LinkId, tag: [u8; 8]) {
    a.on_net_msg(l, NetMsg::FetchBundle { invite_tag: tag });
}

fn down(a: &mut Actor<Quiet>, l: LinkId) {
    let p = a.netlinks.remove(&l).unwrap().peer;
    a.passing_link_down(l, &p);
}

fn said(a: &mut Actor<Quiet>) -> Vec<(LinkId, NetMsg)> {
    std::mem::take(&mut a.said)
}

/// The one question that went to a client: to whom, the asker's number, and the tag.
fn passed(a: &mut Actor<Quiet>) -> (LinkId, u32, [u8; 8]) {
    match said(a)[..] {
        [(l, NetMsg::AskClient { ask, tag })] => (l, ask, tag),
        ref o => panic!("{o:?}"),
    }
}

fn reply(ask: u32, tag: [u8; 8], piece: Option<u8>) -> NetMsg {
    NetMsg::ClientReply { ask, tag, bundle: piece.map(|p| vec![p; 5]) }
}

fn answer(tag: [u8; 8], piece: Option<u8>) -> NetMsg {
    NetMsg::BundleReply { invite_tag: tag, bundle: piece.map(|p| vec![p; 5]) }
}

/// Link `l` asks for `tag`; whoever is asked says what `has` gives for it, until `l` has its answer.
/// Who was asked, and the answer.
fn ask_all(a: &mut Actor<Quiet>, l: LinkId, tag: [u8; 8], has: &dyn Fn(LinkId) -> Option<u8>) -> (Vec<LinkId>, Option<u8>) {
    ask_with(a, l, NetMsg::FetchBundle { invite_tag: tag }, tag, has)
}

/// The same for a further piece of what `l` was given under [`FIRST`].
fn ask_piece(a: &mut Actor<Quiet>, l: LinkId, tag: [u8; 8], has: &dyn Fn(LinkId) -> Option<u8>) -> (Vec<LinkId>, Option<u8>) {
    ask_with(a, l, NetMsg::FetchPiece { first: FIRST, tag }, tag, has)
}

fn ask_with(a: &mut Actor<Quiet>, l: LinkId, m: NetMsg, tag: [u8; 8], has: &dyn Fn(LinkId) -> Option<u8>) -> (Vec<LinkId>, Option<u8>) {
    said(a);
    a.on_net_msg(l, m);
    let mut who = Vec::new();
    loop {
        match said(a)[..] {
            [(to, NetMsg::AskClient { ask, tag: t })] if t == tag => {
                who.push(to);
                a.on_net_msg(to, reply(ask, tag, has(to)));
            }
            [(to, NetMsg::BundleReply { invite_tag, ref bundle })] if (to, invite_tag) == (l, tag) => return (who, bundle.as_ref().map(|b| b[0])),
            ref o => panic!("{o:?}"),
        }
    }
}

/// B holds a backup and registered its first tag. Whoever asks for that is given B's answer, and
/// then the further pieces, whose tags the anchor has never heard of.
#[tokio::test]
async fn a_question_goes_to_the_client_and_the_answer_back() {
    let (mut a, _keep) = relay();
    register(&mut a, 1, &[FIRST]);
    fetch(&mut a, 2, FIRST);
    let (to, ask, tag) = passed(&mut a);
    assert_eq!((to, tag), (1, FIRST));
    // the same again meanwhile is one question
    fetch(&mut a, 2, FIRST);
    assert!(said(&mut a).is_empty());
    // nobody else's answer, and none to another question
    a.on_net_msg(3, reply(ask, FIRST, Some(66)));
    a.on_net_msg(1, reply(ask.wrapping_add(1), FIRST, Some(66)));
    a.on_net_msg(1, reply(ask, SECOND, Some(66)));
    assert!(said(&mut a).is_empty());
    a.on_net_msg(1, reply(ask, FIRST, Some(1)));
    assert_eq!(said(&mut a), vec![(2, answer(FIRST, Some(1)))]);
    a.on_net_msg(1, reply(ask, FIRST, Some(66)));
    assert!(said(&mut a).is_empty(), "once");
    // the further ones, with the same number
    for (tag, piece) in [(SECOND, Some(2)), (THIRD, None)] {
        a.on_net_msg(2, NetMsg::FetchPiece { first: FIRST, tag });
        assert_eq!(passed(&mut a), (1, ask, tag));
        a.on_net_msg(1, reply(ask, tag, piece));
        assert_eq!(said(&mut a), vec![(2, answer(tag, piece))]);
    }
    // whatever else that link asks for is nothing to do with it, and the client hears none of it
    a.cached.insert(OTHER, ([9; 32], u64::MAX, vec![77; 5]));
    for (tag, piece) in [(OTHER, Some(77)), (SECOND, None)] {
        fetch(&mut a, 2, tag);
        assert_eq!(said(&mut a), vec![(2, answer(tag, piece))]);
    }
    // only for a relay's clients
    a.relay = None;
    fetch(&mut a, 3, FIRST);
    assert_eq!(said(&mut a), vec![(3, answer(FIRST, None))]);
}

/// A stranger that names tags learns nothing about who has what, and no client hears of it: not for
/// tags at random, not for a further piece before a first one, not for a client that is away.
#[tokio::test]
async fn a_stranger_learns_nothing_from_tags_at_random() {
    let (mut a, _keep) = relay();
    add_link(&mut a, 4);
    register(&mut a, 1, &[FIRST]);
    register(&mut a, 4, &[OTHER]);
    // somebody else fetches that backup at the time
    assert_eq!(ask_all(&mut a, 2, FIRST, &|_| Some(1)), (vec![1], Some(1)));
    for i in 100..1_100u64 {
        let tag = i.wrapping_mul(0x9E37_79B9_7F4A_7C15).to_be_bytes();
        fetch(&mut a, 3, tag);
        assert_eq!(said(&mut a), vec![(3, answer(tag, None))]);
        tokio::task::yield_now().await;
        if a.links.urgent_waiting(3) > 100 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    // it may even know the further pieces' tags, or one that a client registered for something else
    assert_eq!(ask_piece(&mut a, 3, SECOND, &|_| Some(2)), (vec![], None), "it was given no first piece");
    assert_eq!(ask_all(&mut a, 3, OTHER, &|_| None), (vec![4], None));
    a.on_net_msg(3, NetMsg::FetchPiece { first: OTHER, tag: SECOND });
    assert_eq!(said(&mut a), vec![(3, answer(SECOND, None))], "that opened nothing");
    // away, or with nothing, it's the same answer
    down(&mut a, 4);
    assert_eq!(ask_all(&mut a, 3, OTHER, &|_| None), (vec![], None));
    // an invite's tag has its bundle here, or nothing: its inviter isn't asked
    a.on_net_msg(1, NetMsg::Register(vec![RegisterItem { tag: THIRD, hold_until_min: 0, flags: REG_RESERVED_INVITE_TAG }]));
    assert_eq!(ask_all(&mut a, 3, THIRD, &|_| Some(1)), (vec![], None));
}

/// Whoever registers a backup's tag as well, or files something under it here, doesn't hide the
/// others': they take turns, and the further pieces are of the one that gave the first.
#[tokio::test]
async fn clients_with_one_tag_take_turns() {
    let (mut a, _keep) = relay();
    for l in [4, 5] {
        add_link(&mut a, l);
    }
    let mine = |l: LinkId| Some(l as u8);
    for l in [1, 4, 5] {
        register(&mut a, l, &[FIRST]);
        // in the order in which they came, which a second registration doesn't change
        tokio::time::sleep(Duration::from_millis(3)).await;
        register(&mut a, 1, &[FIRST]);
    }
    for l in [1, 4, 5, 1] {
        assert_eq!(ask_all(&mut a, 2, FIRST, &mine), (vec![l], mine(l)));
        assert_eq!(ask_piece(&mut a, 2, SECOND, &mine), (vec![l], mine(l)));
    }
    assert_eq!(ask_all(&mut a, 3, FIRST, &mine), (vec![1], mine(1)), "another link's turns are its own");
    // whoever has nothing is passed over, and nobody has anything
    assert_eq!(ask_all(&mut a, 2, FIRST, &|l| mine(l).filter(|_| l == 1)), (vec![4, 5, 1], mine(1)));
    assert_eq!(ask_all(&mut a, 2, FIRST, &|_| None), (vec![4, 5, 1], None));
    // something here under the tag has its turn too, as the first
    a.cached.insert(FIRST, ([9; 32], u64::MAX, vec![77; 5]));
    assert_eq!(ask_all(&mut a, 3, FIRST, &mine), (vec![4], mine(4)));
    let got: Vec<_> = (0..5).map(|_| ask_all(&mut a, 3, FIRST, &mine).1).collect();
    assert_eq!(got, vec![mine(5), Some(77), mine(1), mine(4), mine(5)]);
    // and nobody can put a further piece under what another one's set needs
    register(&mut a, 5, &[SECOND]);
    a.cached.insert(THIRD, ([9; 32], u64::MAX, vec![77; 5]));
    assert_eq!(ask_all(&mut a, 3, FIRST, &mine).1, Some(77));
    assert_eq!(ask_all(&mut a, 3, FIRST, &mine), (vec![1], mine(1)));
    for t in [SECOND, THIRD] {
        assert_eq!(ask_piece(&mut a, 3, t, &mine), (vec![1], mine(1)));
    }
    // if this node gave the first piece, it gives the others
    let got: Vec<_> = (0..3).map(|_| ask_all(&mut a, 3, FIRST, &mine).1).collect();
    assert_eq!(got, vec![mine(4), mine(5), Some(77)]);
    assert_eq!(ask_piece(&mut a, 3, THIRD, &mine), (vec![], Some(77)));
    // the clients gave the tag up
    for l in [1, 4, 5] {
        a.on_net_msg(l, NetMsg::Unregister(vec![FIRST]));
    }
    for _ in 0..2 {
        assert_eq!(ask_all(&mut a, 2, FIRST, &mine), (vec![], Some(77)));
        assert_eq!(ask_piece(&mut a, 2, THIRD, &mine), (vec![], Some(77)));
    }
}

/// A few links have a place at a client at once, each with a number of its own, and whoever was given
/// something has one. The others wait without an answer, since a "nothing" would send them away, and
/// have a place when one had its time.
#[tokio::test]
async fn a_few_links_ask_one_client_at_once() {
    let (mut a, _keep) = relay();
    register(&mut a, 1, &[FIRST]);
    let askers: Vec<LinkId> = (10..=10 + ASKERS_MAX as u64).collect();
    let mut numbers = BTreeSet::new();
    for l in &askers {
        add_link(&mut a, *l);
        fetch(&mut a, *l, FIRST);
        if numbers.len() == ASKERS_MAX {
            assert!(said(&mut a).is_empty());
        } else {
            let (_, ask, _) = passed(&mut a);
            assert!(numbers.insert(ask));
            a.on_net_msg(1, reply(ask, FIRST, Some(1)));
            said(&mut a);
        }
    }
    let waits = askers[ASKERS_MAX];
    let now = now_ms();
    let may = |a: &mut Actor<Quiet>, l: LinkId, now: u64| a.passing.number(l, [1; 32], now).is_some();
    let places = |a: &Actor<Quiet>, now: u64| -> BTreeSet<LinkId> { a.passing.placed([1; 32], now).into_iter().map(|(_, l)| l).collect() };
    // those that go on asking keep their places for a time, then the longest there makes way
    for t in [now + 10_000, now + 20_000, now + 30_000, now + 40_000, now + 50_000] {
        assert!(askers[..ASKERS_MAX].iter().all(|l| may(&mut a, *l, t)));
        assert!(!may(&mut a, waits, t));
    }
    let t = now + PLACE_MS + 1_000;
    assert!(askers.iter().all(|l| may(&mut a, *l, t)));
    // not for a question alone
    assert_eq!(places(&a, t), askers[..ASKERS_MAX].iter().copied().collect());
    a.passing.given(waits, [1; 32], t);
    assert!(places(&a, t).contains(&waits));
    assert_eq!(places(&a, t).len(), ASKERS_MAX);
    // all have had their time, so each goes in its turn, and one stays out
    let out = *askers.iter().find(|l| !places(&a, t).contains(l)).unwrap();
    a.passing.given(out, [1; 32], t);
    assert!(places(&a, t).contains(&out) && places(&a, t).contains(&waits));
    assert_eq!(places(&a, t).len(), ASKERS_MAX);
    // a place that nobody uses is gone after a while
    assert!(places(&a, t + PLACE_IDLE_MS).is_empty());
    // another client is another matter
    register(&mut a, 2, &[OTHER]);
    fetch(&mut a, 3, OTHER);
    assert_eq!(passed(&mut a).0, 2);
}

/// Answers that come at the same time make no more places than there are, and a link without one has
/// few questions out.
#[tokio::test]
async fn first_questions_at_once_make_no_more_places() {
    let (mut a, _keep) = relay();
    let own: Vec<[u8; 8]> = (20..40).map(|i| [i; 8]).collect();
    register(&mut a, 1, &[&[FIRST][..], &own].concat());
    let mut asked = Vec::new();
    for l in 10..20 {
        add_link(&mut a, l);
        fetch(&mut a, l, FIRST);
        asked.push(passed(&mut a).1);
        for t in &own {
            fetch(&mut a, l, *t);
        }
        assert_eq!((said(&mut a).len(), a.passing.open(l)), (FIRSTS_OPEN_MAX - 1, FIRSTS_OPEN_MAX));
    }
    for ask in asked {
        a.on_net_msg(1, reply(ask, FIRST, Some(1)));
    }
    assert_eq!(said(&mut a).len(), 10, "what came is passed on");
    assert_eq!(a.passing.placed([1; 32], now_ms()).len(), ASKERS_MAX);
}

/// Whoever only hears "nothing" of a client keeps nobody from it (orch, issue #1, 8201444963). A
/// contact of B's knows tags that B registered for itself, and can ask for them on many links, over
/// and over. R is asked for at once all the same, and hears the same as without them.
#[tokio::test]
async fn whoever_is_given_nothing_keeps_nobody_out() {
    let (mut a, _keep) = relay();
    // OTHER is B's own: it says nothing about it
    register(&mut a, 1, &[FIRST, OTHER]);
    let bad: Vec<LinkId> = (10..15).collect();
    for l in &bad {
        add_link(&mut a, *l);
    }
    let mut at_b: Vec<u32> = Vec::new();
    for (i, tag) in [FIRST, SECOND, THIRD].into_iter().cycle().take(30).enumerate() {
        // each has a question at B at any time, the next one as soon as the last is answered
        for l in &bad {
            fetch(&mut a, *l, OTHER);
        }
        at_b.extend(said(&mut a).iter().filter_map(|(_, m)| if let NetMsg::AskClient { ask, .. } = m { Some(*ask) } else { None }));
        a.on_net_msg(2, if tag == FIRST { NetMsg::FetchBundle { invite_tag: tag } } else { NetMsg::FetchPiece { first: FIRST, tag } });
        let (to, ask, t) = passed(&mut a);
        assert_eq!((to, t), (1, tag), "question {i}");
        a.on_net_msg(1, reply(ask, tag, Some(5)));
        assert_eq!(said(&mut a), vec![(2, answer(tag, Some(5)))]);
        for ask in at_b.split_off(at_b.len() / 2) {
            a.on_net_msg(1, reply(ask, OTHER, None));
        }
        assert!(said(&mut a).iter().all(|(_, m)| *m == answer(OTHER, None)));
    }
    let places = |a: &Actor<Quiet>| -> Vec<LinkId> { a.passing.placed([1; 32], now_ms()).into_iter().map(|(_, l)| l).collect() };
    assert_eq!(places(&a), vec![2]);
    // it isn't lost by a "nothing" either
    ask_all(&mut a, 2, OTHER, &|_| None);
    assert_eq!(places(&a), vec![2]);
}

/// A client that goes, or doesn't answer, is followed by the next one.
#[tokio::test]
async fn a_client_that_goes_or_is_silent_is_passed_over() {
    let (mut a, _keep) = relay();
    add_link(&mut a, 4);
    register(&mut a, 1, &[FIRST]);
    tokio::time::sleep(Duration::from_millis(3)).await;
    register(&mut a, 4, &[FIRST]);
    fetch(&mut a, 2, FIRST);
    let (to, ask, _) = passed(&mut a);
    assert_eq!(to, 1);
    a.tick_passing(now_ms() + NEXT_MS - 1_000);
    assert!(said(&mut a).is_empty());
    a.tick_passing(now_ms() + NEXT_MS);
    assert_eq!(passed(&mut a).0, 4);
    a.on_net_msg(1, reply(ask, FIRST, Some(1)));
    assert!(said(&mut a).is_empty(), "too late");
    // the last one has longer, and then there is no answer: it may only be slow
    a.tick_passing(now_ms() + NEXT_MS);
    assert_eq!(a.passing.open(2), 1);
    a.tick_passing(now_ms() + ANSWER_MS);
    assert_eq!((said(&mut a), a.passing.open(2)), (vec![], 0));
    // one that goes has nothing
    fetch(&mut a, 2, FIRST);
    assert_eq!(passed(&mut a).0, 1);
    down(&mut a, 1);
    assert_eq!(passed(&mut a).0, 4);
    down(&mut a, 4);
    assert_eq!(said(&mut a), vec![(2, answer(FIRST, None))]);
    // nothing is left of an asker that goes
    add_link(&mut a, 1);
    fetch(&mut a, 2, FIRST);
    assert_eq!(passed(&mut a).0, 1);
    down(&mut a, 2);
    assert!(a.passing.0.is_empty());
}

/// A question that got lost with a client's link, or its answer, goes again: at once over the link that
/// took its place, and when it is asked again after a while.
#[tokio::test]
async fn a_lost_question_goes_again() {
    let (mut a, _keep) = relay();
    register(&mut a, 1, &[FIRST]);
    ask_all(&mut a, 2, FIRST, &|_| Some(1));
    let piece = NetMsg::FetchPiece { first: FIRST, tag: SECOND };
    a.on_net_msg(2, piece.clone());
    let (_, ask, _) = passed(&mut a);
    // client B has a second link, and the first one goes
    a.netlinks.insert(7, NetLink { peer: [1; 32], reasm: NetReassembly::default(), seq: 0 });
    down(&mut a, 1);
    assert_eq!(passed(&mut a), (7, ask, SECOND));
    a.on_net_msg(2, piece.clone());
    assert!(said(&mut a).is_empty(), "too soon");
    a.passing.0.get_mut(&2).unwrap().open.get_mut(&SECOND).unwrap().sent_ms -= LOST_MS;
    a.on_net_msg(2, piece);
    assert_eq!(passed(&mut a), (7, ask, SECOND));
    // both are answered; one answer goes back
    a.on_net_msg(7, reply(ask, SECOND, Some(2)));
    a.on_net_msg(7, reply(ask, SECOND, Some(2)));
    assert_eq!(said(&mut a), vec![(2, answer(SECOND, Some(2)))]);
}

/// Whoever asks without end and reads nothing has as much under way as an anchor's own answers may
/// wait for it, and the client is asked for no more.
#[tokio::test]
async fn questions_without_end_are_bounded() {
    let (mut a, _keep) = relay();
    register(&mut a, 1, &[FIRST]);
    ask_all(&mut a, 2, FIRST, &|_| Some(1));
    for i in 0..5_000u64 {
        a.on_net_msg(2, NetMsg::FetchPiece { first: FIRST, tag: (i << 32 | 7).to_be_bytes() });
    }
    let n = said(&mut a).len();
    assert_eq!((n, a.passing.open(2)), (n, n));
    assert!((60..=bound::ANSWERS_WAIT_MAX / bound::PIECE_FRAMES).contains(&n), "{n}");
}

fn client(kept: &[[u8; 8]]) -> (Actor<Quiet>, Keep) {
    let (mut a, keep) = actor(Quiet::default());
    for l in [1, 2] {
        a.anchors.push(AnchorLink { link: l, relay_node_key: [l as u8; 32], addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, l as u16), full: false, kept: Vec::new() });
    }
    a.set_kept(kept.to_vec(), kept.to_vec());
    (a, keep)
}

/// What was registered (with its flags) and given up at an anchor.
type Told = (Vec<([u8; 8], u8)>, Vec<[u8; 8]>);

fn told(a: &mut Actor<Quiet>, link: LinkId) -> Told {
    let (mut on, mut off) = (Vec::new(), Vec::new());
    for (_, m) in a.said.iter().filter(|(l, _)| *l == link) {
        match m {
            NetMsg::Register(v) => on.extend(v.iter().map(|i| (i.tag, i.flags))),
            NetMsg::Unregister(v) => off.extend(v.iter().copied()),
            o => panic!("{o:?}"),
        }
    }
    (on, off)
}

/// A mailbox registers the backups' first tags at its anchors, apart from its own tags: they aren't
/// among what it listens for or asks holders for, and what an owner files under one of its own tags
/// neither changes nor ends that one's registration.
#[tokio::test]
async fn a_mailbox_registers_the_backups_beside_its_own_tags() {
    let (mut a, _keep) = client(&[FIRST]);
    assert_eq!((told(&mut a, 1), told(&mut a, 2)), ((vec![(FIRST, 0)], vec![]), (vec![(FIRST, 0)], vec![])));
    assert!(a.my_tags.is_empty() && a.asked_tags.is_empty());
    a.said.clear();
    // the own ones first, and the backups' again, so that they don't run out
    a.my_tags = vec![OTHER, THIRD];
    a.invite_cache = vec![(THIRD, vec![1], true)];
    a.register(1);
    assert_eq!(told(&mut a, 1), (vec![(OTHER, 0), (THIRD, REG_RESERVED_INVITE_TAG), (FIRST, 0)], vec![]));
    a.said.clear();
    // the week turns, and an owner files under this device's tags
    a.set_kept(vec![SECOND, OTHER, THIRD], vec![SECOND, OTHER, THIRD]);
    assert_eq!(told(&mut a, 1), (vec![(SECOND, 0)], vec![FIRST]));
    a.said.clear();
    a.set_kept(vec![SECOND], vec![SECOND]);
    assert_eq!(told(&mut a, 1), (vec![], vec![]), "its own stay");
    // no room for a backup's tag is no reason to look for another anchor
    let full = |tag| NetMsg::Registered(vec![RegisteredItem { tag, status: RegStatus::QuotaFull, hold_until_min: 0 }]);
    a.on_net_msg(1, full(SECOND));
    assert!(!a.anchors[0].full);
    a.on_net_msg(1, full(OTHER));
    assert!(a.anchors[0].full);
    // a relay announces them itself
    a.said.clear();
    a.relay = Some(RelayIdentity::new([7; 32], 2_918, 1));
    a.set_kept(vec![FIRST], vec![FIRST]);
    assert_eq!(told(&mut a, 2), (vec![], vec![SECOND]));
}

/// More backups than an anchor has room for beside this device's own tags: each anchor has others,
/// and what has to go for new own tags goes before these come.
#[tokio::test]
async fn an_anchor_has_no_more_backups_than_it_has_room_for() {
    let tags: Vec<[u8; 8]> = (0..60u8).map(|i| [100 + i; 8]).collect();
    let (mut a, _keep) = client(&tags);
    let most = hp_wire::consts::ANCHOR_CLIENT_TAGS_MAX as usize;
    let (one, two) = (told(&mut a, 1).0, told(&mut a, 2).0);
    let room = one.len();
    assert!(room >= 40 && room + 1 + hp_wire::consts::MANIFEST_OBJECT_PIECES_MAX < most, "{room}");
    assert_eq!(two.len(), room);
    let both: BTreeSet<_> = one.iter().chain(&two).collect();
    assert!(both.len() > 50, "{}", both.len());
    a.said.clear();
    a.my_tags = (0..30u8).map(|i| [i + 1; 8]).collect();
    a.register(1);
    let v = said(&mut a);
    let gone: usize = v.iter().take_while(|(_, m)| matches!(m, NetMsg::Unregister(_))).map(|(_, m)| if let NetMsg::Unregister(t) = m { t.len() } else { 0 }).sum();
    assert_eq!(gone, 30, "before anything is registered");
    let on: usize = v.iter().map(|(_, m)| if let NetMsg::Register(t) = m { t.len() } else { 0 }).sum();
    assert_eq!(on, 30 + room - 30);
    a.my_tags = (0..64u8).map(|i| [i + 1; 8]).collect();
    a.register(1);
    assert!(a.anchors[0].kept.is_empty(), "its own come first");
}

/// The client's side of a question: the engine is asked for a held piece, with the asker's number.
/// Nothing else is given that way.
#[tokio::test]
async fn a_mailbox_answers_what_its_anchor_passes_on() {
    let (mut a, mut keep) = client(&[FIRST]);
    a.invite_cache = vec![(OTHER, vec![1], false)];
    a.said.clear();
    let mut asked = |a: &mut Actor<Quiet>, l: LinkId, tag: [u8; 8]| {
        a.on_net_msg(l, NetMsg::AskClient { ask: 7, tag });
        std::iter::from_fn(|| keep.0.try_recv().ok()).filter(|e| matches!(e, NetEvent::PieceAsked { link, ask: Some(7), tag: t } if *link == l && t.0 == tag)).count()
    };
    assert_eq!(asked(&mut a, 1, FIRST), 1);
    assert!(a.said.is_empty() && a.pieces_out[&1] == 1);
    a.send_piece(1, Some(7), FIRST, Some(vec![5; 5]));
    assert_eq!(said(&mut a), vec![(1, reply(7, FIRST, Some(5)))]);
    assert_eq!(asked(&mut a, 1, OTHER), 0);
    assert_eq!(said(&mut a), vec![(1, reply(7, OTHER, None))]);
    // an anchor that asks without end
    for _ in 0..5_000 {
        asked(&mut a, 1, FIRST);
    }
    assert!(a.pieces_out[&1] <= bound::ANSWERS_WAIT_MAX / bound::PIECE_FRAMES);
}
