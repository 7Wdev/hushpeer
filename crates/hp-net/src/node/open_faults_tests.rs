//! Faults that the audit of the specs found and nobody has cured yet (`docs/reports/spec-audit.md`).
//! Each test fails today: take `ignore` away with the cure.
use super::register_again_tests::{actor, Quiet};
use super::*;

fn own_key() -> SecretBytes<32> {
    SecretBytes::from_array([5; 32])
}

/// A tier 3 punch forward that comes from a link that is no anchor's, with an address of the sender's choice.
#[tokio::test]
#[ignore = "an open fault: docs/reports/spec-audit.md, 2"]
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

/// M4 §15.4: an invite's bundle, and its tag, are held for 7 days.
#[tokio::test]
#[ignore = "an open fault: docs/reports/spec-audit.md, 7"]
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
}
