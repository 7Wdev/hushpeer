//! Links 1 to 3 of these tests are none of the manager's: what is sent on them is counted
//! (`urgent_waiting`) until the manager runs and drops it.

use super::super::register_again_tests::{actor, Quiet};
use super::*;

fn relay() -> (Actor<Quiet>, super::super::register_again_tests::Keep) {
    let (mut a, keep) = actor(Quiet::default());
    a.relay = Some(RelayIdentity::new([7; 32], 2_918, 1));
    (a, keep)
}

fn open(circuit_id: u32, target: u8) -> NetMsg {
    NetMsg::RelayOpen { circuit_id, target: [target; 32] }
}

fn close(circuit_id: u32) -> NetMsg {
    NetMsg::RelayClose { circuit_id, reason: RelayCloseReason::Gone }
}

/// Before: an entry for each number, for good.
#[tokio::test]
async fn a_client_that_asks_without_end_leaves_a_few_entries() {
    let (mut a, _keep) = relay();
    for i in 0..500 {
        a.on_net_msg(2, open(i, 3));
    }
    assert_eq!(a.circuits.len(), CIRCUITS_PER_PAIR);
    assert!(a.circuits.values().all(|c| (c.a, c.b) == (2, 3)));
    // another client still gets through to that target
    a.on_net_msg(1, open(900, 3));
    assert!(a.circuits.contains_key(&900));
    // and nobody has more than a link's streams
    for t in 4..40u8 {
        a.netlinks.insert(u64::from(t), NetLink { peer: [t; 32], reasm: NetReassembly::default(), seq: 0 });
        a.on_net_msg(2, open(1_000 + u32::from(t), t));
    }
    assert_eq!(a.circuits.values().filter(|c| c.a == 2 || c.b == 2).count(), CIRCUITS_PER_LINK);
    // nor does a device get a circuit to itself
    a.on_net_msg(1, open(901, 1));
    assert!(!a.circuits.contains_key(&901));
}

/// Before: whoever asked for a number in use got the circuit, and any link could close any.
#[tokio::test]
async fn a_circuit_belongs_to_its_two_ends() {
    let (mut a, _keep) = relay();
    a.on_net_msg(2, open(7, 3));
    let serial = a.circuits[&7].serial;
    a.on_net_msg(1, open(7, 3));
    a.on_net_msg(1, close(7));
    a.on_net_msg(1, NetMsg::RelayAccept { circuit_id: 7 });
    a.on_net_msg(2, open(7, 1));
    let c = a.circuits.get(&7).expect("still there");
    assert_eq!((c.a, c.b, c.serial), (2, 3, serial));
    for end in [2, 3] {
        a.on_net_msg(2, open(8, 3));
        assert!(a.circuits.contains_key(&8));
        a.on_net_msg(end, close(8));
        assert!(!a.circuits.contains_key(&8), "either end closes it");
    }
    // the end of an older circuit's streams doesn't take the newer one with that number
    a.on_net_msg(3, close(7));
    a.on_net_msg(1, open(7, 3));
    a.circuit_over(7, serial);
    assert_eq!(a.circuits[&7].a, 1);
    let serial = a.circuits[&7].serial;
    a.circuit_over(7, serial);
    assert!(a.circuits.is_empty());
}

/// Before: an entry outlived its links, and one whose streams never came stayed.
#[tokio::test]
async fn a_circuit_goes_with_its_link_and_when_nobody_comes() {
    let (mut a, _keep) = relay();
    for gone in [2, 3] {
        a.on_net_msg(2, open(1, 3));
        a.on_net_msg(1, open(2, 3));
        a.circuits_link_down(gone);
        assert_eq!(a.circuits.keys().copied().collect::<Vec<_>>(), if gone == 2 { vec![2] } else { vec![] });
        a.circuits_link_down(1);
        assert!(a.circuits.is_empty());
    }
    a.on_net_msg(2, open(1, 3));
    a.on_net_msg(2, open(2, 3));
    a.circuits.get_mut(&2).unwrap().join_by_ms = None;
    let wait = CIRCUIT_JOIN_WAIT.as_millis() as u64;
    a.tick_circuits(now_ms());
    assert_eq!(a.circuits.len(), 2);
    a.tick_circuits(now_ms() + wait);
    assert_eq!(a.circuits.keys().copied().collect::<Vec<_>>(), [2], "the joined one stays");
}

/// The called device: each call was an endpoint for good.
#[tokio::test]
async fn calls_without_end_are_a_few_at_a_time() {
    let (mut a, _keep) = actor(Quiet::default());
    for i in 0..500 {
        a.on_net_msg(2, NetMsg::RelayIncoming { circuit_id: i });
    }
    assert_eq!(a.called.get(&2), Some(&CIRCUITS_PER_LINK));
    a.on_net_msg(3, NetMsg::RelayIncoming { circuit_id: 1 });
    assert_eq!(a.called.get(&3), Some(&1), "another link's are its own");
    a.call_over(2);
    a.on_net_msg(2, NetMsg::RelayIncoming { circuit_id: 600 });
    a.on_net_msg(2, NetMsg::RelayIncoming { circuit_id: 601 });
    assert_eq!(a.called.get(&2), Some(&CIRCUITS_PER_LINK));
    a.circuits_link_down(2);
    a.call_over(2);
    assert!(!a.called.contains_key(&2));
}

/// Its task says that a call is over, also when it fails.
#[tokio::test]
async fn a_call_that_fails_is_over() {
    let (mut a, _keep) = actor(Quiet::default());
    let (itx, mut irx) = mpsc::unbounded_channel();
    a.itx = itx;
    // the manager has no link 2, so no stream opens
    a.on_net_msg(2, NetMsg::RelayIncoming { circuit_id: 1 });
    let m = tokio::time::timeout(Duration::from_secs(20), irx.recv()).await.unwrap();
    assert!(matches!(m, Some(Internal::CallOver(2))));
}

/// An endpoint is kept while its task or a connection uses it, and no longer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_endpoint_goes_once_nothing_uses_it() {
    let (mut a, _keep) = actor(Quiet::default());
    let node = || {
        let id = NodeIdentity::generate(0, now_ms(), &hp_link::tls::provider(), &mut hp_link::rng::OsRng).unwrap();
        Arc::new(QuicNode::bind(id, "127.0.0.1:0".parse().unwrap()).unwrap())
    };
    let (n, m) = (node(), node());
    a.circuit_nodes.push(n.clone());
    a.tick_circuits(now_ms());
    assert_eq!(a.circuit_nodes.len(), 1, "its task runs");
    let to = n.local_addr().unwrap();
    let (l, k) = tokio::join!(n.accept(), m.connect(to));
    let (l, k) = (l.unwrap().unwrap(), k.unwrap());
    drop(n);
    a.tick_circuits(now_ms());
    assert_eq!(a.circuit_nodes.len(), 1, "a link is on it");
    // the link works with the endpoint kept by the actor alone
    k.send_plain(&[5; hp_wire::consts::FRAME_M_PLAIN]).await.unwrap();
    // (the link's own first frame comes before it)
    while l.recv_plain().await.unwrap()[0] != 5 {}
    l.close(CloseReason::Rotated);
    drop((l, k));
    for _ in 0..500 {
        a.tick_circuits(now_ms());
        if a.circuit_nodes.is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("an endpoint that nothing uses is kept");
}
