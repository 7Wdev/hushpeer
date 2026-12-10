//! M4 §15.28 (lever 1) in the simulator: the invite punch through the inviter's anchor.
//!
//! A (inviter) and B (joiner) sit behind port-restricted NATs and are anchored at a public relay
//! R, where A cached its invite bundle. B finds A's address on the invite knock at once (A
//! announced when it made the invite) and dials it, but A's NAT drops B's Initials until A
//! punches toward B, and A polls the knock only every `KNOCK_POLL` (30 s). With the invite punch,
//! R forwards B's sealed punch to A, which punches and dials B at once.
//!
//! The inviter's checks (forged, stale, replayed, foreign-IP candidates) and the anchor's rate
//! limits are unit tests in `hp-net` (`node.rs`, `invite_punch_tests`); here, the real flows.

use std::net::Ipv4Addr;
use std::time::Duration;

use hp_crypto::SecretBytes;
use hp_link::{LinkEvent, LinkKind};
use hp_net::node::{NetCmd, NetConfig, NetEvent, Own};
use hp_net::tagdir::Sealed;
use hp_netsim::{Filtering, HostId, Mapping, NatCfg, SimDhtStore, SimNode, World};
use tokio::sync::mpsc::UnboundedReceiver;

const TAG: [u8; 8] = [0x17; 8];
const KNOCK: [u8; 20] = [0x29; 20];

fn punch_key() -> SecretBytes<32> {
    SecretBytes::from_array([0x42; 32])
}

fn own(seed: u8) -> Own {
    Own { dsk_seed: SecretBytes::from_array([seed; 64]), addr_key: SecretBytes::from_array([seed ^ 0x55; 32]), device_id: [seed; 16] }
}

/// A host behind its own port-restricted NAT (endpoint-independent mapping, address-and-port
/// dependent filtering), the usual home router.
fn behind_nat(world: &World, i: u8) -> HostId {
    let nat = world.add_nat(NatCfg::new(Mapping::EndpointIndependent, Filtering::AddressPortDependent), Ipv4Addr::new(192, 0, 2, 10 + i), None);
    world.add_host(Ipv4Addr::new(10, 0, 0, 2), Some(nat))
}

async fn ev(rx: &mut UnboundedReceiver<NetEvent>, secs: u64, f: impl Fn(&NetEvent) -> bool) -> bool {
    let end = tokio::time::Instant::now() + Duration::from_secs(secs);
    loop {
        match tokio::time::timeout_at(end, rx.recv()).await {
            Ok(Some(e)) if f(&e) => return true,
            Ok(Some(_)) => continue,
            _ => return false,
        }
    }
}

async fn internet_up(rx: &mut UnboundedReceiver<LinkEvent>, secs: u64) -> bool {
    let end = tokio::time::Instant::now() + Duration::from_secs(secs);
    loop {
        match tokio::time::timeout_at(end, rx.recv()).await {
            Ok(Some(LinkEvent::Up { kind: LinkKind::Internet, .. })) => return true,
            Ok(Some(_)) => continue,
            _ => return false,
        }
    }
}

struct Net {
    _world: World,
    r: SimNode,
    a: SimNode,
    b: SimNode,
}

/// R up, A and B anchored at it, A's invite open: its bundle cached at R, its knock announced,
/// and (if `punch`) its punch key set. All events and link events so far are drained.
async fn setup(punch: bool) -> Net {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 200), None);
    let (ha, hb) = (behind_nat(&world, 1), behind_nat(&world, 2));
    let cfg = |relay| {
        let mut c = NetConfig::new(false);
        c.relay = relay;
        c.pow_bits = 4;
        c
    };
    let mut r = SimNode::start(&world, &store, hr, cfg(true), 9);
    let mut a = SimNode::start(&world, &store, ha, cfg(false), 1);
    let mut b = SimNode::start(&world, &store, hb, cfg(false), 2);
    r.net.send(NetCmd::SetOwn(own(9)));
    a.net.send(NetCmd::SetOwn(own(1)));
    b.net.send(NetCmd::SetOwn(own(2)));
    assert!(ev(&mut r.events, 60, |e| matches!(e, NetEvent::RelayReady { .. })).await);
    assert!(ev(&mut a.events, 120, |e| matches!(e, NetEvent::Anchored { .. })).await, "A anchored");
    assert!(ev(&mut b.events, 120, |e| matches!(e, NetEvent::Anchored { .. })).await, "B anchored");
    a.net.send(NetCmd::SetInviteCache(vec![(TAG, Sealed(vec![0xab; 300]), false)]));
    a.net.send(NetCmd::SetInviteKnocks(vec![KNOCK]));
    if punch {
        a.net.send(NetCmd::SetInvitePunch { own: vec![(TAG, punch_key())], joins: vec![] });
    }
    assert!(ev(&mut r.events, 10, |e| matches!(e, NetEvent::ServedTags(_))).await, "R holds A's bundle");
    // A's first knock poll (made when the knock was set) is over before B announces
    assert!(ev(&mut a.events, 10, |e| matches!(e, NetEvent::InvitePolled { .. })).await, "A polled");
    for n in [&mut r, &mut a, &mut b] {
        while n.events.try_recv().is_ok() {}
        while n.link_events.try_recv().is_ok() {}
    }
    Net { _world: world, r, a, b }
}

/// B starts joining: its knock, and (if `tag`) an invite punch for that tag.
fn join(n: &Net, tag: Option<[u8; 8]>) {
    n.b.net.send(NetCmd::SetInviteKnocks(vec![KNOCK]));
    if let Some(t) = tag {
        n.b.net.send(NetCmd::SetInvitePunch { own: vec![], joins: vec![(t, punch_key())] });
    }
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn the_invite_punch_links_inviter_and_joiner_through_the_inviters_anchor() {
    let mut n = setup(true).await;
    let t0 = tokio::time::Instant::now();
    join(&n, Some(TAG));
    assert!(ev(&mut n.b.events, 5, |e| matches!(e, NetEvent::InvitePunchSent)).await, "B sent");
    assert!(ev(&mut n.r.events, 5, |e| matches!(e, NetEvent::InvitePunchForwarded { ok: true })).await, "R forwarded");
    assert!(ev(&mut n.a.events, 5, |e| matches!(e, NetEvent::InvitePunched { targets: 1.. })).await, "A punched");
    assert!(internet_up(&mut n.b.link_events, 10).await, "linked");
    let secs = t0.elapsed().as_secs_f64();
    eprintln!("invite punch: linked {secs:.2} s after the join started");
    assert!(secs < 3.0, "{secs:.2} s");
    for x in [&n.r, &n.a, &n.b] {
        x.shutdown();
    }
}

/// The control: without the invite punch, A's NAT drops B's Initials until A's next knock poll
/// finds B (`KNOCK_POLL`, 30 s): no link within 5 s.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn without_the_invite_punch_the_inviter_waits_for_its_next_poll() {
    let mut n = setup(false).await;
    join(&n, None);
    assert!(!internet_up(&mut n.b.link_events, 5).await, "no link before A's next poll");
    assert!(internet_up(&mut n.b.link_events, 40).await, "linked after A's next poll");
    for x in [&n.r, &n.a, &n.b] {
        x.shutdown();
    }
}

/// An invite tag R does not hold is dropped there (no answer), and A never acts; a key A does
/// not hold (a closed or reusable invite) is forwarded but not acted on.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn an_unknown_tag_or_key_is_not_acted_on() {
    let mut n = setup(true).await;
    join(&n, Some([0x99; 8]));
    assert!(ev(&mut n.r.events, 5, |e| matches!(e, NetEvent::InvitePunchForwarded { ok: false })).await, "R dropped it");
    assert!(!ev(&mut n.a.events, 3, |e| matches!(e, NetEvent::InvitePunched { .. })).await, "A never acted");
    // A's invite closes: its key is gone, the bundle is still held at R
    n.a.net.send(NetCmd::SetInvitePunch { own: vec![], joins: vec![] });
    join(&n, Some(TAG));
    assert!(ev(&mut n.r.events, 5, |e| matches!(e, NetEvent::InvitePunchForwarded { ok: true })).await, "R forwarded");
    assert!(!ev(&mut n.a.events, 3, |e| matches!(e, NetEvent::InvitePunched { .. })).await, "A never acted");
    for x in [&n.r, &n.a, &n.b] {
        x.shutdown();
    }
}
