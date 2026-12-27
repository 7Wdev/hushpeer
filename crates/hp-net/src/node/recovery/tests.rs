use super::super::register_again_tests::{actor, Keep, Quiet};
use super::*;
use std::sync::atomic::Ordering;

const FIRST: [u8; 8] = [1; 8];
const SECOND: [u8; 8] = [2; 8];
const OTHER: [u8; 8] = [3; 8];

fn events(keep: &mut Keep) -> Vec<NetEvent> {
    std::iter::from_fn(|| keep.0.try_recv().ok()).collect()
}

fn sent(a: &Actor<Quiet>, link: LinkId) -> u16 {
    a.netlinks[&link].seq.into()
}

/// A held piece is the engine's to answer; for any other tag this node says at once that it has
/// nothing, and the engine hears nothing of it.
#[tokio::test]
async fn a_held_piece_is_asked_of_the_engine_and_no_other_tag() {
    let (mut a, mut keep) = actor(Quiet::default());
    a.set_kept(vec![FIRST, SECOND], vec![FIRST]);
    for (tag, asked) in [(FIRST, true), (SECOND, true), (OTHER, false)] {
        let before = sent(&a, 2);
        a.on_net_msg(2, NetMsg::FetchBundle { invite_tag: tag });
        let told = events(&mut keep).iter().any(|e| matches!(e, NetEvent::PieceAsked { link: 2, tag: t } if t.0 == tag));
        assert_eq!((told, sent(&a, 2) - before), (asked, u16::from(!asked)));
    }
    // a backup that went, with its owner or by its time
    a.set_kept(vec![], vec![]);
    a.on_net_msg(2, NetMsg::FetchBundle { invite_tag: FIRST });
    assert!(events(&mut keep).is_empty());
}

/// Only a relay announces what it holds, only the first pieces, and only what is new until the next
/// round.
#[tokio::test]
async fn a_relay_announces_the_first_pieces_only() {
    let dht = Quiet::default();
    let (mut a, _keep) = actor(dht.clone());
    let mut round = async |a: &mut Actor<Quiet>, now: u64| {
        let before = dht.0.load(Ordering::Relaxed);
        a.tick_tags(now);
        tokio::time::sleep(Duration::from_millis(30)).await;
        dht.0.load(Ordering::Relaxed) - before
    };
    a.set_kept(vec![FIRST, SECOND], vec![FIRST]);
    assert_eq!(round(&mut a, now_ms()).await, 0, "a device behind a NAT");
    a.relay = Some(RelayIdentity::new([7; 32], 2_918, 1));
    assert_eq!(round(&mut a, now_ms()).await, 1);
    assert!(a.announced.contains(&tagdir::held_infohash(&FIRST)) && a.announced.len() == 1);
    a.set_kept(vec![FIRST, SECOND, OTHER], vec![FIRST]);
    assert_eq!(round(&mut a, now_ms()).await, 0);
    a.set_kept(vec![FIRST, SECOND, OTHER], vec![FIRST, OTHER]);
    assert_eq!(round(&mut a, now_ms()).await, 1, "another owner's");
    assert_eq!(round(&mut a, now_ms() + RELAY_ANNOUNCE.as_millis() as u64).await, 2, "all in a round");
    a.set_kept(vec![], vec![]);
    round(&mut a, now_ms()).await;
    assert!(a.announced.is_empty());
}

/// What the engine says of a link or its state shows no tag (they are identifiers).
#[test]
fn no_tag_is_shown() {
    let e = NetEvent::PieceAsked { link: 1, tag: Tag([0xAB; 8]) };
    assert_eq!(format!("{e:?}"), "PieceAsked { link: 1, tag: Tag(..) }");
}

fn answers(keep: &mut Keep) -> Vec<(LinkId, u8, Option<usize>)> {
    events(keep)
        .into_iter()
        .filter_map(|e| match e {
            NetEvent::Recovery { link, tag, bundle } => Some((link, tag.0[0], bundle.map(|b| b.0.len()))),
            NetEvent::InviteBundle(_) => panic!("not an invite's"),
            _ => None,
        })
        .collect()
}

/// A restored device: what a relay says of the tags it was asked for goes to the engine with its
/// link, a "nothing" too; nothing that a link wasn't asked for does.
#[tokio::test]
async fn answers_of_the_search_come_with_their_link() {
    let (mut a, mut keep) = actor(Quiet::default());
    let reply = |t: [u8; 8], n: Option<usize>| NetMsg::BundleReply { invite_tag: t, bundle: n.map(|n| vec![0; n]) };
    a.fetch_recovery(vec![FIRST]);
    a.relay_peers.insert(1);
    a.anchors.push(AnchorLink { link: 2, relay_node_key: [2; 32], addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1), full: false });
    events(&mut keep);
    for l in 1..=3 {
        a.on_net_msg(l, reply(FIRST, Some(5)));
        a.on_net_msg(l, reply(SECOND, Some(6)));
    }
    a.on_net_msg(1, reply(FIRST, None));
    assert_eq!(answers(&mut keep), vec![(1, 1, Some(5)), (2, 1, Some(5)), (1, 1, None)], "link 3 showed no relay's hello; nobody was asked for the second piece");
    // the further pieces, of one holder; each answer once
    let before = [sent(&a, 1), sent(&a, 2)];
    a.ask_pieces(1, vec![SECOND, OTHER]);
    a.ask_pieces(9, vec![SECOND]);
    assert!(!a.pieces_asked.iter().any(|(l, _)| *l == 9), "there is no such link");
    assert_eq!([sent(&a, 1) - before[0], sent(&a, 2) - before[1]], [2, 0]);
    a.on_net_msg(2, reply(SECOND, Some(7)));
    a.on_net_msg(1, reply(SECOND, Some(8)));
    a.on_net_msg(1, reply(SECOND, Some(9)));
    a.on_net_msg(1, reply(OTHER, None));
    assert_eq!(answers(&mut keep), vec![(1, 2, Some(8)), (1, 3, None)]);
    // the search is over
    a.ask_pieces(1, vec![SECOND]);
    a.fetch_recovery(vec![]);
    a.on_net_msg(1, reply(SECOND, Some(8)));
    a.on_net_msg(1, reply(FIRST, Some(5)));
    a.ask_pieces(1, vec![OTHER]);
    a.on_net_msg(1, reply(OTHER, Some(5)));
    assert_eq!(answers(&mut keep), vec![]);
}
