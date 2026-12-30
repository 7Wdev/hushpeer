//! Faults that the audit of the specs found (`docs/reports/spec-audit.md`, 2 and 7).
use super::register_again_tests::{actor, Quiet};
use super::*;

fn own_key() -> SecretBytes<32> {
    SecretBytes::from_array([5; 32])
}

/// A tier 3 punch forward that comes from a link that is no anchor's, with an address of the sender's choice.
#[tokio::test]
async fn a_punch_forward_counts_only_from_an_anchor() {
    let (mut a, (mut ev, ..)) = actor(Quiet::default());
    a.own = Some(Own { dsk_seed: SecretBytes::from_array([1; 64]), addr_key: own_key(), device_id: [2; 16] });
    assert!(a.anchors.is_empty(), "no anchor at all");
    let now = now_ms() / 1000;
    let mut n = 0;
    for i in 0..200u8 {
        let victim = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 77), 53);
        let p = PunchPlain { candidates: vec![SocketAddrV4::new(*victim.ip(), 80), SocketAddrV4::new(*victim.ip(), 443)], node_key: [9; 32], nonce: [i; 16], timestamp: now };
        let sealed = punch::seal(&p, &own_key(), presence::epoch_of(now), &mut hp_link::rng::OsRng).unwrap();
        a.on_net_msg(2, NetMsg::PunchForward { observed: Endpoint::ipv4(victim.ip().octets(), victim.port()), sealed: Box::new(sealed) });
    }
    while let Ok(e) = ev.try_recv() {
        n += usize::from(matches!(e, NetEvent::PunchedOnRequest));
    }
    assert_eq!(n, 0, "acted on, of 200 from a link that is no anchor's");
}

/// The same from an anchor of this device counts: on its link, on the one that took that one's place, and
/// from an anchor of before.
#[tokio::test]
async fn a_punch_forward_of_an_anchor_counts() {
    let (mut a, (mut ev, ..)) = actor(Quiet::default());
    a.own = Some(Own { dsk_seed: SecretBytes::from_array([1; 64]), addr_key: own_key(), device_id: [2; 16] });
    let now = now_ms() / 1000;
    let mut nonce = 0;
    let mut forward = |a: &mut Actor<Quiet>, link: LinkId| {
        nonce += 1;
        let peer = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 77), 5_000);
        let p = PunchPlain { candidates: vec![peer], node_key: [9; 32], nonce: [nonce; 16], timestamp: now };
        let sealed = punch::seal(&p, &own_key(), presence::epoch_of(now), &mut hp_link::rng::OsRng).unwrap();
        a.on_net_msg(link, NetMsg::PunchForward { observed: Endpoint::ipv4(peer.ip().octets(), peer.port()), sealed: Box::new(sealed) });
        std::iter::from_fn(|| ev.try_recv().ok()).any(|e| matches!(e, NetEvent::PunchedOnRequest))
    };
    let at = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1);
    a.anchors.push(AnchorLink { link: 1, relay_node_key: a.netlinks[&1].peer, addr: at, full: false, kept: Vec::new() });
    assert!(forward(&mut a, 1));
    let peer = a.netlinks[&1].peer;
    a.netlinks.insert(9, NetLink { peer, reasm: NetReassembly::default(), seq: 0 });
    assert!(forward(&mut a, 9), "a second link to it");
    assert!(!forward(&mut a, 2), "somebody else");
    a.anchors.clear();
    assert!(!forward(&mut a, 1));
    a.past.tick(&[at], now_ms());
    assert!(a.past.answered(at, peer) && a.past.checked(&peer, true));
    assert!(forward(&mut a, 1), "an anchor of before");
}

/// M4 §15.4: an invite's bundle, and its tag, are held for 7 days.
#[tokio::test]
async fn an_invites_place_at_an_anchor_lasts_seven_days() {
    let (mut a, _keep) = actor(Quiet::default());
    a.relay = Some(RelayIdentity::new([7; 32], 2_918, 1));
    let t = [1u8; 8];
    let days = |a: &Actor<Quiet>| a.served.get(&t).and_then(|c| c.0.first()).map_or(0.0, |c| (c.until - now_ms()) as f64 / 86_400_000.0);
    a.on_net_msg(1, NetMsg::CacheBundle { invite_tag: t, bundle: vec![0; 100] });
    let first = days(&a);
    // the client's next registration of all its tags, as `register` sends an invite's
    a.on_net_msg(1, NetMsg::Register(vec![RegisterItem { tag: t, hold_until_min: 0, flags: REG_RESERVED_INVITE_TAG }]));
    let then = days(&a);
    assert!(first > 6.9 && then > 6.9, "{first:.2} days, and {then:.2} after the next registration");
    // and so is the bundle, from then on
    let held = a.cached.get(&t).map(|(_, until, _)| *until);
    assert_eq!(held, a.served.get(&t).and_then(|c| c.0.first()).map(|c| c.until));
}
