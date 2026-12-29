//! The manager of these tests runs on the test's own thread, so nothing leaves a queue until the
//! test waits: as with a peer that reads nothing.

use super::super::register_again_tests::{actor, Keep, Quiet};
use super::*;

const TAG: [u8; 8] = [1; 8];

fn waiting(a: &Actor<Quiet>, link: LinkId) -> usize {
    a.links.urgent_waiting(link)
}

/// Until what waits has gone (the test's links are none of the manager's, which drops it).
async fn read_all(a: &Actor<Quiet>, link: LinkId) {
    for _ in 0..1_000 {
        if waiting(a, link) == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    panic!("{} frames wait", waiting(a, link));
}

fn pieces_asked(keep: &mut Keep) -> usize {
    std::iter::from_fn(|| keep.0.try_recv().ok()).filter(|e| matches!(e, NetEvent::PieceAsked { .. })).count()
}

/// A stranger that knows one tag asks without end and reads nothing.
#[tokio::test]
async fn questions_without_end_leave_a_bounded_queue() {
    let (mut a, _keep) = actor(Quiet::default());
    a.cached.insert(TAG, ([2; 32], u64::MAX, vec![7; 7_200]));
    a.on_net_msg(2, NetMsg::FetchBundle { invite_tag: TAG });
    assert_eq!(waiting(&a, 2), PIECE_FRAMES, "the largest answer");
    for _ in 0..5_000 {
        a.on_net_msg(2, NetMsg::FetchBundle { invite_tag: TAG });
    }
    assert!((ANSWERS_WAIT_MAX..ANSWERS_WAIT_MAX + PIECE_FRAMES).contains(&waiting(&a, 2)), "{} frames wait", waiting(&a, 2));
    // another link's questions are answered
    a.on_net_msg(3, NetMsg::FetchBundle { invite_tag: TAG });
    assert_eq!(waiting(&a, 3), PIECE_FRAMES);
    // and this one's, once it reads
    read_all(&a, 2).await;
    a.on_net_msg(2, NetMsg::FetchBundle { invite_tag: TAG });
    assert_eq!(waiting(&a, 2), PIECE_FRAMES);
}

/// A restorer that asks for all at once gets all: 28 pieces and 16 tags from one holder.
#[tokio::test]
async fn a_restorers_questions_are_all_answered() {
    let (mut a, mut keep) = actor(Quiet::default());
    a.set_kept(vec![TAG], vec![TAG]);
    for _ in 0..44 {
        a.on_net_msg(2, NetMsg::FetchBundle { invite_tag: TAG });
    }
    assert_eq!(pieces_asked(&mut keep), 44);
    for _ in 0..44 {
        a.send_piece(2, None, TAG, Some(vec![7; 7_200]));
    }
    assert_eq!(waiting(&a, 2), 44 * PIECE_FRAMES);
}

/// The pieces that the engine reads from its store count before they wait for the link.
#[tokio::test]
async fn the_engine_is_asked_for_a_bounded_number_of_pieces() {
    let (mut a, mut keep) = actor(Quiet::default());
    a.set_kept(vec![TAG], vec![TAG]);
    for _ in 0..5_000 {
        a.on_net_msg(2, NetMsg::FetchBundle { invite_tag: TAG });
    }
    assert_eq!(pieces_asked(&mut keep), ANSWERS_WAIT_MAX / PIECE_FRAMES);
    // answered, they wait for the link instead: no more questions go to the engine
    for _ in 0..ANSWERS_WAIT_MAX / PIECE_FRAMES {
        a.send_piece(2, None, TAG, Some(vec![7; 7_200]));
    }
    a.on_net_msg(2, NetMsg::FetchBundle { invite_tag: TAG });
    assert_eq!((pieces_asked(&mut keep), waiting(&a, 2)), (0, ANSWERS_WAIT_MAX));
    read_all(&a, 2).await;
    a.on_net_msg(2, NetMsg::FetchBundle { invite_tag: TAG });
    assert_eq!(pieces_asked(&mut keep), 1);
    a.send_piece(2, None, TAG, None);
    assert!(a.pieces_out.is_empty());
}

/// The other messages that a node answers, or passes on to a third one's link.
#[tokio::test]
async fn other_answers_are_bounded_too() {
    let flood = |a: &mut Actor<Quiet>, m: &dyn Fn(u64) -> NetMsg| {
        for i in 0..5_000 {
            a.on_net_msg(2, m(i));
        }
    };
    let register = |i: u64| NetMsg::Register(vec![RegisterItem { tag: (i + 1).to_be_bytes(), hold_until_min: 0, flags: 0 }]);
    let cache = |_: u64| NetMsg::CacheBundle { invite_tag: TAG, bundle: vec![7; 100] };
    // to a peer that isn't here: refused at once
    let nobody = |i: u64| NetMsg::RelayOpen { circuit_id: i as u32, target: [9; 32] };
    for (what, m) in [("register", &register as &dyn Fn(u64) -> NetMsg), ("cache", &cache), ("circuits to nobody", &nobody)] {
        let (mut a, _keep) = actor(Quiet::default());
        a.relay = Some(RelayIdentity::new([7; 32], 2_918, 1));
        flood(&mut a, m);
        assert!((1..=CONTROL_WAIT_MAX).contains(&waiting(&a, 2)), "{what}: {} frames wait", waiting(&a, 2));
    }
    // what goes to a third peer's link
    let open = |i: u64| NetMsg::RelayOpen { circuit_id: i as u32, target: [3; 32] };
    let punch = |_: u64| NetMsg::PunchRequest { target: [3; 32], sealed: Box::new([7; 151]) };
    for (what, m) in [("circuits", &open as &dyn Fn(u64) -> NetMsg), ("punches", &punch)] {
        let (mut a, _keep) = actor(Quiet::default());
        a.relay = Some(RelayIdentity::new([7; 32], 2_918, 1));
        a.remote_of.insert([2; 32], "192.0.2.2:2".parse().unwrap());
        flood(&mut a, m);
        assert!((1..=CONTROL_WAIT_MAX).contains(&waiting(&a, 3)), "{what}: {} frames wait for the target", waiting(&a, 3));
        assert!(waiting(&a, 2) <= CONTROL_WAIT_MAX, "{what}: {} frames wait", waiting(&a, 2));
    }
}
