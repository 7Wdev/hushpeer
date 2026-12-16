//! M4 §4.2–§4.3 in the simulator: a relay takes the role (identity, proof of work, swarm
//! announce, `RelayHello` on its links); a client behind a symmetric NAT finds it in the swarm,
//! dials it, verifies the hello and anchors; the anchor appears in the client's presence.

use std::net::Ipv4Addr;
use std::time::Duration;

use hp_crypto::{HybridSigningKey, SecretBytes};
use hp_net::node::{NetCmd, NetConfig, NetEvent, Own};
use hp_netsim::{Filtering, Mapping, NatCfg, SimDht, SimDhtStore, SimNode, World};
use tokio::sync::mpsc::UnboundedReceiver;

fn own(seed: u8) -> Own {
    Own { dsk_seed: SecretBytes::from_array([seed; 64]), addr_key: SecretBytes::from_array([seed ^ 0x55; 32]), device_id: [seed; 16] }
}

async fn wait_for(rx: &mut UnboundedReceiver<NetEvent>, secs: u64, f: impl Fn(&NetEvent) -> bool) -> Option<f64> {
    let t = tokio::time::Instant::now();
    let end = t + Duration::from_secs(secs);
    loop {
        match tokio::time::timeout_at(end, rx.recv()).await {
            Ok(Some(e)) if f(&e) => return Some(t.elapsed().as_secs_f64()),
            Ok(Some(_)) => continue,
            _ => return None,
        }
    }
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_client_behind_a_symmetric_nat_anchors_to_a_relay() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 50), None);
    let nat = world.add_nat(NatCfg::new(Mapping::AddressPortDependent, Filtering::AddressPortDependent), Ipv4Addr::new(192, 0, 2, 60), None);
    let hc = world.add_host(Ipv4Addr::new(10, 0, 0, 2), Some(nat));
    let mut rcfg = NetConfig::new(false);
    rcfg.relay = true;
    rcfg.pow_bits = 4;
    let mut ccfg = NetConfig::new(false);
    ccfg.pow_bits = 4;
    let mut r = SimNode::start(&world, &store, hr, rcfg, 1);
    let mut c = SimNode::start(&world, &store, hc, ccfg, 2);
    r.net.send(NetCmd::SetOwn(own(1)));
    c.net.send(NetCmd::SetOwn(own(2)));
    let ready = wait_for(&mut r.events, 60, |e| matches!(e, NetEvent::RelayReady { .. })).await;
    assert!(ready.is_some(), "relay identity");
    let anchored = wait_for(&mut c.events, 120, |e| matches!(e, NetEvent::Anchored { .. })).await;
    eprintln!("anchored after {anchored:?} s (simulated, from the relay being ready)");
    assert!(anchored.is_some(), "the client anchors to the relay");
    // the client's presence now names the anchor (its republish follows the anchor change)
    let _ = wait_for(&mut c.events, 10, |e| matches!(e, NetEvent::Published { ok: true, .. })).await;
    let dsk = HybridSigningKey::from_seed(SecretBytes::from_array([2; 64]));
    let looker = world.add_host(Ipv4Addr::new(203, 0, 113, 99), None);
    let dht = SimDht::new(&world, looker, 6000, &store);
    let now_s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let mut found = None;
    for e in [hp_net::presence::epoch_of(now_s), hp_net::presence::epoch_of(now_s).saturating_sub(1)] {
        if let Some(p) = hp_net::presence::lookup(&dht, &dsk.verifying_key().ed25519(), &SecretBytes::from_array([2 ^ 0x55; 32]), &[2; 16], e).await {
            found = Some(p);
            break;
        }
    }
    let p = found.expect("the client's presence");
    assert_eq!(p.anchors.len(), 1, "one anchor in presence");
    assert_eq!(p.anchors[0].endpoint.port, hp_netsim::NODE_PORT);
    r.shutdown();
    c.shutdown();
}

/// M4 §6.3: a cached invite's tag is a reserved tag at the anchor (the router keeps it within
/// `INVITE_TAG_QUOTA`), and a re-sealed bundle (protected mode's `min_work + 3`) replaces the
/// cached one: a joiner then fetches the new bytes. Dropping the invite releases the tag.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_changed_invite_bundle_is_cached_again_and_its_tag_is_reserved() {
    use hp_net::tagdir::{Sealed, Tags};
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 50), None);
    let na = world.add_nat(NatCfg::new(Mapping::EndpointIndependent, Filtering::AddressPortDependent), Ipv4Addr::new(192, 0, 2, 61), None);
    let ha = world.add_host(Ipv4Addr::new(10, 0, 0, 2), Some(na));
    let nb = world.add_nat(NatCfg::new(Mapping::EndpointIndependent, Filtering::AddressPortDependent), Ipv4Addr::new(192, 0, 2, 62), None);
    let hb = world.add_host(Ipv4Addr::new(10, 0, 0, 3), Some(nb));
    let mut rcfg = NetConfig::new(false);
    rcfg.relay = true;
    rcfg.pow_bits = 4;
    let mut acfg = NetConfig::new(false);
    acfg.pow_bits = 4;
    let mut bcfg = NetConfig::new(false);
    bcfg.pow_bits = 4;
    let mut r = SimNode::start(&world, &store, hr, rcfg, 1);
    let mut a = SimNode::start(&world, &store, ha, acfg, 2);
    let mut b = SimNode::start(&world, &store, hb, bcfg, 3);
    r.net.send(NetCmd::SetOwn(own(1)));
    a.net.send(NetCmd::SetOwn(own(2)));
    b.net.send(NetCmd::SetOwn(own(3)));
    assert!(wait_for(&mut r.events, 60, |e| matches!(e, NetEvent::RelayReady { .. })).await.is_some(), "relay identity");
    assert!(wait_for(&mut a.events, 120, |e| matches!(e, NetEvent::Anchored { .. })).await.is_some(), "A anchors");
    assert!(wait_for(&mut b.events, 120, |e| matches!(e, NetEvent::Anchored { .. })).await.is_some(), "B anchors");
    let t = [0x5a; 8];
    let first = vec![1u8; 300];
    let second = vec![2u8; 300];
    a.net.send(NetCmd::SetInviteCache(vec![(t, Sealed(first.clone()), true)]));
    assert!(wait_for(&mut a.events, 30, |e| matches!(e, NetEvent::InviteCached)).await.is_some(), "the anchor cached the first bundle");
    assert!(wait_for(&mut r.events, 5, |e| matches!(e, NetEvent::ReservedTags(Tags(v)) if v == &vec![t])).await.is_some(), "the cached tag is reserved at the anchor");
    // the bundle changes for the same tag (protected mode re-seals it)
    a.net.send(NetCmd::SetInviteCache(vec![(t, Sealed(second.clone()), true)]));
    assert!(wait_for(&mut a.events, 30, |e| matches!(e, NetEvent::InviteCached)).await.is_some(), "the changed bundle is cached again");
    b.net.send(NetCmd::FetchInvites(Tags(vec![t])));
    let got = wait_for(&mut b.events, 30, |e| matches!(e, NetEvent::InviteBundle(Sealed(x)) if x == &second)).await;
    assert!(got.is_some(), "the joiner gets the new bundle");
    // revoked: the anchor drops it and the tag is no longer reserved
    a.net.send(NetCmd::SetInviteCache(vec![]));
    assert!(wait_for(&mut r.events, 30, |e| matches!(e, NetEvent::ReservedTags(Tags(v)) if v.is_empty())).await.is_some(), "the tag is released");
    r.shutdown();
    a.shutdown();
    b.shutdown();
}

/// Upkeep B3 (reviewer): an expired link still drained is an empty entry. The anchor gets no
/// `DropBundle` for it, so what it holds on the tag (a joiner's identity) is not purged; the
/// `DropBundle` goes when the entry leaves the list.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_drained_invite_tag_is_dropped_at_the_anchor_only_when_it_leaves_the_list() {
    use hp_net::tagdir::{Sealed, Tags};
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 51), None);
    let na = world.add_nat(NatCfg::new(Mapping::EndpointIndependent, Filtering::AddressPortDependent), Ipv4Addr::new(192, 0, 2, 63), None);
    let ha = world.add_host(Ipv4Addr::new(10, 0, 0, 2), Some(na));
    let mut rcfg = NetConfig::new(false);
    rcfg.relay = true;
    rcfg.pow_bits = 4;
    let mut acfg = NetConfig::new(false);
    acfg.pow_bits = 4;
    let mut r = SimNode::start(&world, &store, hr, rcfg, 1);
    let mut a = SimNode::start(&world, &store, ha, acfg, 2);
    r.net.send(NetCmd::SetOwn(own(1)));
    a.net.send(NetCmd::SetOwn(own(2)));
    assert!(wait_for(&mut r.events, 60, |e| matches!(e, NetEvent::RelayReady { .. })).await.is_some(), "relay identity");
    assert!(wait_for(&mut a.events, 120, |e| matches!(e, NetEvent::Anchored { .. })).await.is_some(), "A anchors");
    let t = [0x5b; 8];
    a.net.send(NetCmd::SetInviteCache(vec![(t, Sealed(vec![3u8; 300]), true)]));
    assert!(wait_for(&mut a.events, 30, |e| matches!(e, NetEvent::InviteCached)).await.is_some(), "the anchor cached the bundle");
    // the link expired, a join through it is under way
    a.net.send(NetCmd::SetInviteCache(vec![(t, Sealed(Vec::new()), true)]));
    assert!(wait_for(&mut r.events, 30, |e| matches!(e, NetEvent::DroppedTags(_))).await.is_none(), "the anchor purged the tag while the join drains");
    // the drain ended
    a.net.send(NetCmd::SetInviteCache(vec![]));
    assert!(wait_for(&mut r.events, 30, |e| matches!(e, NetEvent::DroppedTags(Tags(v)) if v == &vec![t])).await.is_some(), "dropped when the entry goes");
    r.shutdown();
    a.shutdown();
}
