use super::super::register_again_tests::{actor, Keep, Quiet};
use super::*;
use n0_mainline::MutableItem;

const DAY: u64 = 86_400_000;

fn events(keep: &mut Keep) -> Vec<NetEvent> {
    std::iter::from_fn(|| keep.0.try_recv().ok()).collect()
}

fn sent(a: &Actor<Quiet>, link: LinkId) -> u16 {
    a.netlinks[&link].seq
}

fn pieces(n: u8, from: u8) -> Vec<([u8; 8], Vec<u8>)> {
    (from..from + n).map(|i| ([i; 8], vec![i; 100])).collect()
}

fn anchor(a: &mut Actor<Quiet>, link: u64) {
    a.anchors.push(AnchorLink { link, relay_node_key: [link as u8; 32], addr: SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, link as u8), 7), full: false, kept: Vec::new() });
}

/// The object goes to every anchor and to each new one, is renewed while the device runs, and is
/// given on any link. A new one takes only its own place.
#[tokio::test]
async fn the_object_is_at_every_anchor_and_given_to_whoever_asks() {
    let (mut a, mut keep) = actor(Quiet::default());
    anchor(&mut a, 1);
    a.set_object(pieces(3, 10));
    assert_eq!((sent(&a, 1), sent(&a, 2)), (4, 0), "one registration and three pieces");
    a.set_object(pieces(3, 10));
    assert_eq!(sent(&a, 1), 4, "nothing new");
    anchor(&mut a, 2);
    a.post_own_object(2);
    assert_eq!(sent(&a, 2), 4);
    let start = now_ms();
    a.tick_object(start);
    assert!(events(&mut keep).iter().any(|e| matches!(e, NetEvent::Anchors(v) if v.0.len() == 2)));
    a.tick_object(start + 7 * DAY - 1);
    assert_eq!(sent(&a, 1), 4);
    assert!(events(&mut keep).is_empty(), "the same anchors");
    a.tick_object(start + 7 * DAY);
    assert_eq!((sent(&a, 1), sent(&a, 2)), (8, 8), "renewed");
    // a contact on link 3 asks for a piece, and for one that is none
    let before = sent(&a, 3);
    a.on_net_msg(3, NetMsg::FetchBundle { invite_tag: [11; 8] });
    a.on_net_msg(3, NetMsg::FetchBundle { invite_tag: [99; 8] });
    assert_eq!(sent(&a, 3) - before, 2, "both are answered");
    assert_eq!(a.objects.piece(&[11; 8]), Some(vec![11; 100]));
    // two pieces stay, one goes, one is new
    a.set_object(pieces(3, 11));
    assert_eq!(sent(&a, 1), 8 + 4, "a drop, an unregistration, a registration and one piece");
}

/// A piece counts only from whom it was asked of, and once.
#[tokio::test]
async fn an_answer_counts_from_whom_it_was_asked_of() {
    let (mut a, mut keep) = actor(Quiet::default());
    let reply = |t: u8, n: Option<usize>| NetMsg::BundleReply { invite_tag: [t; 8], bundle: n.map(|n| vec![0; n]) };
    let got = |keep: &mut Keep| -> Vec<(u8, u8, Option<usize>)> {
        events(keep).into_iter().filter_map(|e| if let NetEvent::ObjectPiece { by, tag, piece } = e { Some((by.0[0], tag.0[0], piece.map(|p| p.0.len()))) } else { None }).collect()
    };
    a.ask_object(Holder::Link(1), vec![[5; 8], [6; 8]]);
    // the anchor is linked already, as link 2
    a.ask_object(Holder::Anchor(Anchor { endpoint: Endpoint::ipv4([192, 0, 2, 9], 9), node_key: [2; 32] }), vec![[7; 8]]);
    a.ask_object(Holder::Link(9), vec![[8; 8]]);
    assert_eq!((sent(&a, 1), sent(&a, 2), sent(&a, 3)), (2, 1, 0));
    a.on_net_msg(3, reply(5, Some(1)));
    a.on_net_msg(2, reply(5, Some(2)));
    a.on_net_msg(1, reply(5, Some(3)));
    a.on_net_msg(1, reply(5, Some(4)));
    a.on_net_msg(1, reply(6, None));
    a.on_net_msg(2, reply(7, Some(5)));
    assert_eq!(got(&mut keep), vec![(0, 8, None), (1, 5, Some(3)), (1, 6, None), (2, 7, Some(5))], "no link 9: the next holder's turn at once");
    // this device is the anchor itself
    a.cached.insert([8; 8], ([3; 32], u64::MAX, vec![1; 7]));
    let me = Anchor { endpoint: Endpoint::ipv4([192, 0, 2, 1], 1), node_key: a.node_key };
    a.ask_object(Holder::Anchor(me), vec![[8; 8], [9; 8]]);
    assert_eq!(got(&mut keep).iter().map(|g| (g.1, g.2)).collect::<Vec<_>>(), vec![(8, Some(7)), (9, None)]);
}

/// A DHT whose lookup gives items of several numbers.
#[derive(Clone)]
struct Answers(Vec<MutableItem>);

impl DhtApi for Answers {
    async fn bootstrapped(&self) -> bool {
        true
    }
    async fn public_v4(&self) -> Option<SocketAddrV4> {
        None
    }
    async fn local_port(&self) -> Option<u16> {
        None
    }
    async fn announce(&self, _: [u8; 20], _: Option<u16>) -> Result<(), crate::NetError> {
        Ok(())
    }
    async fn get_peers(&self, _: [u8; 20]) -> Vec<SocketAddrV4> {
        Vec::new()
    }
    async fn put_mutable(&self, _: MutableItem) -> Result<(), crate::NetError> {
        Ok(())
    }
    async fn get_mutable_first<F: FnMut(&MutableItem) -> bool + Send + 'static>(&self, key: [u8; 32], mut accept: F) -> Option<MutableItem> {
        self.0.iter().filter(|i| i.key() == &key).find(|i| accept(i)).cloned()
    }
    async fn get_mutable_salted(&self, _: [u8; 32], _: Vec<u8>) -> Option<MutableItem> {
        None
    }
    async fn send_datagram(&self, _: Vec<u8>, _: SocketAddrV4) {}
}

/// A read gives the first answer at once and each with a higher number after it, by the key it was
/// found under, and says when it is over.
#[tokio::test]
async fn a_read_gives_each_item_with_a_higher_number_and_its_end() {
    let item = |k: u8, seq: i64| MutableItem::new_signed_unchecked([k; 32], [0; 64], &[seq as u8; 9], seq, None);
    let dht = Answers(vec![item(1, 4), item(1, 3), item(2, 9), item(1, 4), item(1, 6)]);
    let (tx, mut rx) = mpsc::unbounded_channel();
    read(dht, tx, 77, vec![[1; 32], [2; 32], [3; 32]]);
    let mut got = Vec::new();
    loop {
        match rx.recv().await.unwrap() {
            NetEvent::BeaconItem { ask: 77, at, seq, value } => got.push((at, seq, value.0.len())),
            NetEvent::BeaconEnd { ask: 77 } => break,
            e => panic!("{e:?}"),
        }
    }
    got.sort_unstable();
    assert_eq!(got, vec![(0, 4, 9), (0, 6, 9), (1, 9, 9)]);
}

/// What the engine is told shows no key, tag or address.
#[test]
fn nothing_is_shown() {
    let a = Anchor { endpoint: Endpoint::ipv4([192, 0, 2, 1], 1), node_key: [0xAB; 32] };
    assert_eq!(format!("{:?} {:?} {:?}", Holder::Anchor(a), Holder::Link(3), Anchors(vec![a])), "Anchor(..) Link(3) Anchors(1)");
    let e = NetEvent::ObjectPiece { by: By([0xAB; 32]), tag: Tag([1; 8]), piece: None };
    assert_eq!(format!("{e:?}"), "ObjectPiece { by: By(..), tag: Tag(..), piece: None }");
}

fn relay() -> (Actor<Quiet>, Keep) {
    let (mut a, keep) = actor(Quiet::default());
    a.relay = Some(RelayIdentity::new([7; 32], 2_918, 1));
    (a, keep)
}

fn contact(n: u8) -> ContactDevice {
    ContactDevice { account: [n; 32], device_id: [n; 16], a: hp_crypto::Ed25519PublicKey::from_bytes([n; 32]), addr_key: hp_crypto::SecretBytes::from_array([n; 32]) }
}

/// What the node answers on `link` to whoever asks for `[t; 8]`.
fn answer(a: &mut Actor<Quiet>, link: u64, t: u8) -> Option<Vec<u8>> {
    match a.fetch_answer(link, [t; 8]) {
        Some(NetMsg::BundleReply { invite_tag, bundle }) if invite_tag == [t; 8] => bundle,
        _ => panic!("no answer, or another one"),
    }
}

/// A relay takes anchors while it has an object, and they get it as a client's do.
#[tokio::test]
async fn a_relay_has_anchors_for_its_object() {
    let (mut a, mut keep) = relay();
    assert!(!a.wants_anchors(), "control: a relay with nothing of its own");
    a.set_object(pieces(2, 10));
    assert!(a.wants_anchors());
    anchor(&mut a, 1);
    a.post_own_object(1);
    assert_eq!(sent(&a, 1), 3, "one registration and two pieces");
    a.tick_object(now_ms());
    let told = events(&mut keep).into_iter().find_map(|e| if let NetEvent::Anchors(v) = e { Some(v) } else { None }).unwrap();
    assert_eq!(told.0.iter().map(|x| x.node_key).collect::<Vec<_>>(), [[1; 32]], "its beacon can name that one");
    a.set_object(Vec::new());
    assert!(!a.wants_anchors());
}

/// The relay never becomes its own anchor, whatever address it was found under.
#[tokio::test]
async fn a_relay_is_not_its_own_anchor() {
    let (mut a, _keep) = relay();
    a.set_object(pieces(2, 10));
    a.cfg.pow_bits = 1;
    let id = RelayIdentity::new([8; 32], relay_id::week_of(now_ms() / 1000), 1);
    let (me, at) = (a.node_key, |n: u8| SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, n), 7));
    for (link, key) in [(1, me), (2, [2; 32])] {
        a.netlinks.get_mut(&link).unwrap().peer = key;
        a.anchor_pending.insert(key, (at(link as u8), u64::MAX));
        a.on_net_msg(link, NetMsg::RelayHello(Box::new(id.hello(&key, CAP_DATA_RELAY, 256))));
    }
    assert_eq!(a.anchors.iter().map(|x| x.relay_node_key).collect::<Vec<_>>(), [[2; 32]], "the other one only");
}

/// A relay gives its own object only to those who know that it is this account's: on the link of a
/// contact's device while it is one, and where the engine offered it. Anybody else hears for each piece
/// what is said of a tag that nobody has ever used, down to the byte.
#[tokio::test]
async fn a_relay_does_not_show_that_an_object_is_its_own() {
    // control: a client gives it to anybody, being in no swarm
    let (mut c, _k) = actor(Quiet::default());
    c.set_object(pieces(3, 10));
    assert_eq!(answer(&mut c, 3, 11), Some(vec![11; 100]));

    let (mut a, _keep) = relay();
    a.set_object(pieces(3, 10));
    // link 1: a device that published its link's node key; link 2: one whose binding was proven
    a.set_contacts(vec![contact(1), contact(2)]);
    a.peers.get_mut(&([1; 32], [1; 16])).unwrap().node_key = Some([1; 32]);
    a.by_link.insert(1, ([1; 32], [1; 16]));
    a.link_bound(([2; 32], [2; 16]), 2);
    for t in 10..13 {
        assert_eq!((answer(&mut a, 1, t), answer(&mut a, 2, t)), (Some(vec![t; 100]), Some(vec![t; 100])));
        assert_eq!(answer(&mut a, 3, t), None);
        let said = |a: &mut Actor<Quiet>, t: u8| {
            let mut b = a.fetch_answer(3, [t; 8]).unwrap().encode().unwrap();
            // but for the tag, which the asker gave
            let at = b.windows(8).position(|w| w == [t; 8]).unwrap();
            b[at..at + 8].fill(0);
            b
        };
        assert_eq!(said(&mut a, t), said(&mut a, 99), "piece {t}");
    }
    // a binding that is for no contact's device counts for nothing
    a.bound_links.insert(3, ([9; 32], [9; 16]));
    a.link_bound(([9; 32], [9; 16]), 3);
    assert_eq!(answer(&mut a, 3, 10), None);
    // the engine offers it there, until the link is gone
    a.show_object(3);
    assert_eq!((10..13).map(|t| answer(&mut a, 3, t).is_some()).collect::<Vec<_>>(), [true; 3]);
    a.objects.link_down(3);
    assert_eq!(answer(&mut a, 3, 10), None);
    a.show_object(77);
    assert!(a.objects.shown.is_empty(), "no such link");
    // a contact that is removed or blocked is anybody
    a.set_contacts(vec![contact(2)]);
    assert_eq!((answer(&mut a, 1, 10), answer(&mut a, 2, 10)), (None, Some(vec![10; 100])));
}

/// Nothing else tells of it: a relay's own object is not among what it serves for clients, and is
/// announced nowhere. The same object from a client is served and announced as any other.
#[tokio::test]
async fn a_relays_own_object_leaves_no_other_trace() {
    let (mut a, mut keep) = relay();
    anchor(&mut a, 1);
    a.set_object(pieces(3, 10));
    let start = now_ms();
    a.tick_tags(start);
    a.tick_object(start);
    tokio::time::sleep(Duration::from_millis(50)).await;
    let served = |keep: &mut Keep| events(keep).into_iter().filter(|e| matches!(e, NetEvent::ServedTags(_) | NetEvent::ReservedTags(_))).count();
    assert!(a.served.is_empty() && a.cached.is_empty() && a.announced.is_empty());
    assert_eq!((served(&mut keep), a.dht.0.load(std::sync::atomic::Ordering::Relaxed)), (0, 0));
    // another device of the account has this relay for its anchor, and its beacon says so
    a.on_net_msg(2, NetMsg::Register(vec![RegisterItem { tag: [10; 8], hold_until_min: ((start + DAY) / 60_000) as u32, flags: REG_RESERVED_INVITE_TAG | REG_INVITE_BUNDLE_FOLLOWS }]));
    a.on_net_msg(2, NetMsg::CacheBundle { invite_tag: [10; 8], bundle: vec![10; 100] });
    assert_eq!((answer(&mut a, 3, 10), answer(&mut a, 3, 11)), (Some(vec![10; 100]), None), "what was posted here, and no more");
    a.tick_tags(start + 1);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(a.announced.iter().copied().collect::<Vec<_>>(), [tagdir::tag_infohash(&[10; 8])]);
    assert!(served(&mut keep) > 0);
}
