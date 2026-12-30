//! M4 §4.2–§4.3 in the simulator: a relay takes the role (identity, proof of work, swarm
//! announce, `RelayHello` on its links); a client behind a symmetric NAT finds it in the swarm,
//! dials it, verifies the hello and anchors; the anchor appears in the client's presence.

use std::net::Ipv4Addr;
use std::time::Duration;

use hp_crypto::{HybridSigningKey, SecretBytes};
use hp_net::node::{NetCmd, NetConfig, NetEvent, Own};
use hp_net::tagdir::Tags;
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

const TAGS: [[u8; 8]; 3] = [[0x31; 8], [0x32; 8], [0x33; 8]];

/// A relay R and a client behind a symmetric NAT, on their hosts.
fn relay_and_client(world: &World, store: &SimDhtStore) -> (SimNode, hp_netsim::HostId, hp_netsim::HostId) {
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 100), None);
    let nat = world.add_nat(NatCfg::new(Mapping::AddressPortDependent, Filtering::AddressPortDependent), Ipv4Addr::new(192, 0, 2, 1), None);
    let hc = world.add_host(Ipv4Addr::new(10, 0, 0, 2), Some(nat));
    let mut cfg = NetConfig::new(false);
    cfg.relay = true;
    cfg.pow_bits = 4;
    let r = SimNode::start(world, store, hr, cfg, 9);
    r.net.send(NetCmd::SetOwn(own(9)));
    (r, hr, hc)
}

fn client(world: &World, store: &SimDhtStore, h: hp_netsim::HostId, seed: u8, tags: &[[u8; 8]]) -> SimNode {
    let mut cfg = NetConfig::new(false);
    cfg.pow_bits = 4;
    let c = SimNode::start(world, store, h, cfg, u64::from(seed));
    c.net.send(NetCmd::SetOwn(own(seed)));
    c.net.send(NetCmd::SetMyTags { tags: Tags(tags.to_vec()), held: Default::default() });
    c
}

/// A client whose tags are its invites': an anchor serves such a tag for one client only.
fn inviter(world: &World, store: &SimDhtStore, h: hp_netsim::HostId, seed: u8, tags: &[[u8; 8]]) -> SimNode {
    let mut cfg = NetConfig::new(false);
    cfg.pow_bits = 4;
    let c = SimNode::start(world, store, h, cfg, u64::from(seed));
    c.net.send(NetCmd::SetOwn(own(seed)));
    c.net.send(NetCmd::SetInviteCache(tags.iter().map(|t| (*t, hp_net::tagdir::Sealed(vec![seed; 300]), true)).collect()));
    c.net.send(NetCmd::SetMyTags { tags: Tags(tags.to_vec()), held: Default::default() });
    c
}

fn registered(e: &NetEvent) -> bool {
    matches!(e, NetEvent::Registered { ok: 3, refused: 0 })
}

/// A device that stopped without closing its links comes back at once, with a new node key (§15.20,
/// point 1). Its anchor sees the old link until the idle timeout (30 s) and refuses the tags of its invites, which it serves for one client only. The
/// client asks again and has them soon after; it once asked only that one time, so the anchor kept
/// everything for the key the device had before.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_client_back_before_its_old_links_timeout_gets_its_tags_again() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let (mut r, hr, hc) = relay_and_client(&world, &store);
    assert!(wait_for(&mut r.events, 60, |e| matches!(e, NetEvent::RelayReady { .. })).await.is_some());
    let mut c = inviter(&world, &store, hc, 1, &TAGS);
    assert!(wait_for(&mut c.events, 120, registered).await.is_some(), "registered");
    // R never hears that it stops
    world.block(hr, hc);
    c.shutdown();
    tokio::time::sleep(Duration::from_secs(2)).await;
    world.unblock(hr, hc);
    let mut c = inviter(&world, &store, hc, 1, &TAGS);
    assert!(wait_for(&mut c.events, 20, |e| matches!(e, NetEvent::Registered { ok: 0, refused: 3 })).await.is_some(), "control: refused at first");
    // it asks 5, 15, 35 and 75 s after the refusal; the old link goes about 35 s after it
    let secs = wait_for(&mut c.events, 80, registered).await;
    eprintln!("a client back at once: its tags taken {secs:?} s after the refusal");
    assert!(secs.is_some(), "the anchor serves the new key");
    c.shutdown();
    r.shutdown();
}

/// The same with three restarts within the idle timeout: each old link holds the tags only for the
/// key that had them, and the last client gets them.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_client_that_restarts_three_times_within_the_timeout_gets_its_tags_again() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let (mut r, hr, hc) = relay_and_client(&world, &store);
    assert!(wait_for(&mut r.events, 60, |e| matches!(e, NetEvent::RelayReady { .. })).await.is_some());
    let mut c = inviter(&world, &store, hc, 1, &TAGS);
    assert!(wait_for(&mut c.events, 120, registered).await.is_some(), "registered");
    let t = tokio::time::Instant::now();
    for i in 0..3 {
        world.block(hr, hc);
        c.shutdown();
        tokio::time::sleep(Duration::from_secs(1)).await;
        world.unblock(hr, hc);
        c = inviter(&world, &store, hc, 1, &TAGS);
        assert!(wait_for(&mut c.events, 20, |e| matches!(e, NetEvent::Registered { ok: 0, refused: 3 })).await.is_some(), "control: restart {i} is refused at first");
    }
    let within = t.elapsed().as_secs_f64();
    assert!(within < 30.0, "control: three restarts within the idle timeout, {within} s");
    // it asks 5, 15, 35 and 75 s after the refusal; the old link goes about 35 s after it
    let secs = wait_for(&mut c.events, 80, registered).await;
    eprintln!("three restarts in {within:.1} s: the tags taken {secs:?} s after the last refusal");
    assert!(secs.is_some(), "the anchor serves the last key");
    c.shutdown();
    r.shutdown();
}

/// Two devices ask for the same invite tags at one anchor, and it serves them for the first only. The
/// second one asks again more and more rarely, and has them within the longest wait once the first is gone.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_client_refused_for_good_asks_rarely_and_takes_over_later() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let (mut r, _, hc) = relay_and_client(&world, &store);
    let hd = world.add_host(Ipv4Addr::new(192, 0, 2, 20), None);
    assert!(wait_for(&mut r.events, 60, |e| matches!(e, NetEvent::RelayReady { .. })).await.is_some());
    let mut c = inviter(&world, &store, hc, 1, &TAGS);
    assert!(wait_for(&mut c.events, 120, registered).await.is_some(), "registered");
    let mut d = inviter(&world, &store, hd, 2, &TAGS);
    let refused = |e: &NetEvent| matches!(e, NetEvent::Registered { ok: 0, refused: 3 });
    assert!(wait_for(&mut d.events, 120, refused).await.is_some(), "the first one keeps them");
    let end = tokio::time::Instant::now() + Duration::from_secs(3600);
    let mut asked = 0;
    while wait_for(&mut d.events, end.saturating_duration_since(tokio::time::Instant::now()).as_secs(), refused).await.is_some() {
        asked += 1;
    }
    eprintln!("refused for good: asked {asked} more times in an hour");
    assert!((7..=14).contains(&asked), "{asked} more registrations in an hour");
    c.shutdown();
    assert!(wait_for(&mut d.events, 660, registered).await.is_some(), "taken over once the first is gone");
    d.shutdown();
    r.shutdown();
}

/// The router's view of who is served: the clients of `TAGS[0]`.
fn clients_of_first(e: &NetEvent) -> Option<usize> {
    if let NetEvent::ServedTags(s) = e { Some(s.0.iter().filter(|(t, _)| *t == TAGS[0]).count()) } else { None }
}

/// M5a: own devices share their account's tags, so an anchor serves a tag for every client that
/// registers it. Nobody is refused: not the second device, nor one that is back with a new node key
/// before its old link has timed out. A client that unregisters goes from the list, the others stay.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn an_anchor_serves_a_tag_for_every_client_that_registers_it() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let (mut r, hr, hc) = relay_and_client(&world, &store);
    let hd = world.add_host(Ipv4Addr::new(192, 0, 2, 20), None);
    assert!(wait_for(&mut r.events, 60, |e| matches!(e, NetEvent::RelayReady { .. })).await.is_some());
    let mut c = client(&world, &store, hc, 1, &TAGS);
    assert!(wait_for(&mut c.events, 120, |e| matches!(e, NetEvent::Registered { .. })).await.is_some());
    let mut d = client(&world, &store, hd, 2, &TAGS);
    assert!(wait_for(&mut d.events, 120, |e| matches!(e, NetEvent::Registered { .. })).await.is_some());
    assert!(wait_for(&mut r.events, 5, |e| clients_of_first(e) == Some(2)).await.is_some(), "both are its clients");
    // the first stops without a word and is back at once
    world.block(hr, hc);
    c.shutdown();
    tokio::time::sleep(Duration::from_secs(2)).await;
    world.unblock(hr, hc);
    let mut c = client(&world, &store, hc, 1, &TAGS);
    let first = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(e @ NetEvent::Registered { .. }) = c.events.recv().await {
                return e;
            }
        }
    });
    assert!(first.await.is_ok_and(|e| registered(&e)), "the new key is served at its first asking");
    assert!(wait_for(&mut r.events, 5, |e| clients_of_first(e) == Some(3)).await.is_some(), "the old one stays for a while");
    // an invite's tag in the same place: only one gets it
    let t = [0x44; 8];
    c.net.send(NetCmd::SetInviteCache(vec![(t, hp_net::tagdir::Sealed(vec![1; 300]), true)]));
    assert!(wait_for(&mut c.events, 30, |e| matches!(e, NetEvent::InviteCached)).await.is_some());
    d.net.send(NetCmd::SetMyTags { tags: Tags(vec![TAGS[0], t]), held: Default::default() });
    assert!(wait_for(&mut d.events, 30, |e| matches!(e, NetEvent::Registered { ok: 1, refused: 1 })).await.is_some(), "a cached invite's requests go to its inviter alone");
    // and a bundle cannot be cached on a tag that somebody else uses, linked or not
    d.net.send(NetCmd::SetInviteCache(vec![(TAGS[1], hp_net::tagdir::Sealed(vec![2; 300]), true)]));
    assert!(wait_for(&mut d.events, 30, |e| matches!(e, NetEvent::InviteCached)).await.is_none(), "TAGS[1] is a device's");
    c.shutdown();
    tokio::time::sleep(Duration::from_secs(60)).await;
    d.net.send(NetCmd::SetInviteCache(vec![(TAGS[2], hp_net::tagdir::Sealed(vec![3; 300]), true)]));
    assert!(wait_for(&mut d.events, 30, |e| matches!(e, NetEvent::InviteCached)).await.is_none(), "nor when that device is away");
    d.shutdown();
    r.shutdown();
}

/// M5a: an anchor takes no more tags than fit into an interest filter that counts (2 000 with its own),
/// and says so. The client keeps it for what it did take, looks for another one at once, and has all
/// its tags there. An anchor that listens for more tags itself later lets clients' tags go, and tells
/// them.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_client_of_a_full_anchor_finds_another_one() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let (mut r, _, hc) = relay_and_client(&world, &store);
    assert!(wait_for(&mut r.events, 60, |e| matches!(e, NetEvent::RelayReady { .. })).await.is_some());
    let own_tags = |n: u32| Tags((0..n).map(|i| (u64::from(i) << 8 | 0x99).to_be_bytes()).collect());
    r.net.send(NetCmd::SetMyTags { tags: own_tags(1_998), held: Default::default() });
    let mut c = client(&world, &store, hc, 1, &TAGS);
    assert!(wait_for(&mut c.events, 120, |e| matches!(e, NetEvent::Registered { ok: 2, refused: 1 })).await.is_some(), "room for two");
    assert!(wait_for(&mut c.events, 120, |e| matches!(e, NetEvent::Anchored { .. })).await.is_none(), "there is no other relay yet");
    // a second relay comes
    let h2 = world.add_host(Ipv4Addr::new(203, 0, 113, 120), None);
    let mut cfg = NetConfig::new(false);
    cfg.relay = true;
    cfg.pow_bits = 4;
    let mut r2 = SimNode::start(&world, &store, h2, cfg, 10);
    r2.net.send(NetCmd::SetOwn(own(10)));
    assert!(wait_for(&mut r2.events, 60, |e| matches!(e, NetEvent::RelayReady { .. })).await.is_some());
    assert!(wait_for(&mut c.events, 90, |e| matches!(e, NetEvent::Anchored { anchors: 2, .. })).await.is_some(), "it takes the second one too");
    assert!(wait_for(&mut c.events, 5, registered).await.is_some(), "which has room for all");
    // the first one needs the room for itself
    r.net.send(NetCmd::SetMyTags { tags: own_tags(2_000), held: Default::default() });
    assert!(wait_for(&mut r.events, 5, |e| matches!(e, NetEvent::ServedTags(s) if s.0.is_empty())).await.is_some());
    assert!(wait_for(&mut c.events, 5, |e| matches!(e, NetEvent::Registered { ok: 0, refused: 1 })).await.is_some(), "told");
    c.shutdown();
    r.shutdown();
    r2.shutdown();
}

/// A client asks an anchor for no more tags than one client gets there, its own first.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_client_registers_its_first_64_tags() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let (mut r, _, hc) = relay_and_client(&world, &store);
    assert!(wait_for(&mut r.events, 60, |e| matches!(e, NetEvent::RelayReady { .. })).await.is_some());
    let tags: Vec<[u8; 8]> = (0..90u64).map(|i| (i << 8 | 0x77).to_be_bytes()).collect();
    let mut c = client(&world, &store, hc, 1, &tags);
    let first = tags[..64].to_vec();
    let all = move |e: &NetEvent| matches!(e, NetEvent::ServedTags(s) if s.0.len() == 64 && first.iter().all(|t| s.0.iter().any(|(x, _)| x == t)));
    assert!(wait_for(&mut r.events, 120, all).await.is_some(), "the first 64, and no others");
    assert!(wait_for(&mut c.events, 60, |e| matches!(e, NetEvent::Registered { refused, .. } if *refused > 0)).await.is_none(), "it is refused nothing");
    // it drops them all for others: more than one message holds
    let tags: Vec<[u8; 8]> = (0..30u64).map(|i| (i << 8 | 0x78).to_be_bytes()).collect();
    c.net.send(NetCmd::SetMyTags { tags: Tags(tags), held: Default::default() });
    assert!(wait_for(&mut r.events, 30, |e| matches!(e, NetEvent::ServedTags(s) if s.0.len() == 30)).await.is_some(), "the old ones are gone");
    c.shutdown();
    r.shutdown();
}

/// M4 §6.1: a client registers the tags of its invites, its joins and its old sets, but it never asks
/// who holds something under them: others know them too, could announce an address there, and would
/// learn the client's when it comes. It goes to who is announced under the tags that only its
/// contacts know, and to its own anchors.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_client_goes_to_nobody_who_announces_a_tag_that_others_know() {
    use hp_net::dht::DhtApi;
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let (mut r, _, hc) = relay_and_client(&world, &store);
    let hx = world.add_host(Ipv4Addr::new(203, 0, 113, 66), None);
    let _x = world.bind(hx, hp_netsim::NODE_PORT);
    world.tap(hx);
    let x = SimDht::new(&world, hx, hp_netsim::NODE_PORT, &store);
    for t in TAGS {
        x.announce(hp_net::tagdir::held_infohash(&t), Some(hp_netsim::NODE_PORT)).await.unwrap();
    }
    assert!(wait_for(&mut r.events, 60, |e| matches!(e, NetEvent::RelayReady { .. })).await.is_some());
    let mut c = inviter(&world, &store, hc, 1, &TAGS);
    assert!(wait_for(&mut c.events, 120, registered).await.is_some(), "registered");
    // what a client tells its engine to keep for the next start
    let had = |e: &NetEvent| matches!(e, NetEvent::AnchorsHad(h) if h.0.len() == 1);
    assert!(wait_for(&mut c.events, 10, had).await.is_some(), "it remembers its anchor");
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert_eq!(world.tapped().len(), 0, "the client came to somebody who only said to hold something for it");
    // control: under a tag that only its contacts know it does ask, once a minute
    c.net.send(NetCmd::AskHoldersOf(Tags(vec![TAGS[0]])));
    tokio::time::sleep(Duration::from_secs(65)).await;
    assert!(!world.tapped().is_empty(), "control: X is found under a tag that the client asks for");
    c.shutdown();
    r.shutdown();
}

/// For the friend test (orch, issue #1, 8219585102): the event of a new anchor says whether this device
/// had one there before, so a trace tells a change of anchor from a link that came back.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn an_anchor_that_comes_back_is_told_from_a_new_one() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let (mut r, hr, hc) = relay_and_client(&world, &store);
    assert!(wait_for(&mut r.events, 60, |e| matches!(e, NetEvent::RelayReady { .. })).await.is_some());
    let mut c = client(&world, &store, hc, 1, &TAGS);
    let last = std::cell::Cell::new(None);
    let anchored = |e: &NetEvent| if let NetEvent::Anchored { anchors, had } = e { last.set(Some((*anchors, *had))); true } else { false };
    assert!(wait_for(&mut c.events, 120, anchored).await.is_some());
    assert_eq!(last.get(), Some((1, false)), "a new one");
    assert!(wait_for(&mut c.events, 10, |e| matches!(e, NetEvent::AnchorsHad(_))).await.is_some());
    world.block(hr, hc);
    assert!(wait_for(&mut c.events, 120, |e| matches!(e, NetEvent::AnchorLost { .. })).await.is_some());
    world.unblock(hr, hc);
    assert!(wait_for(&mut c.events, 900, anchored).await.is_some());
    assert_eq!(last.get(), Some((1, true)), "the one that it had");
    c.shutdown();
    r.shutdown();
}

/// M4 §6.1, *Held*: whoever knows a tag can ask the DHT whether its client is on, since an anchor
/// announces a tag of a client that is away differently. For a tag with the mark "held" it looks the
/// same all the time, in the DHT and to somebody else who registers it at the same anchor.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn nobody_sees_by_a_held_tag_whether_its_client_is_on() {
    use std::cell::Cell;
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let (mut r, hr, hv) = relay_and_client(&world, &store);
    assert!(wait_for(&mut r.events, 60, |e| matches!(e, NetEvent::RelayReady { .. })).await.is_some());
    let (own_set, old, later) = ([0x61; 8], [0x62; 8], [0x63; 8]);
    let mut v = client(&world, &store, hv, 1, &[]);
    v.net.send(NetCmd::SetMyTags { tags: Tags(vec![own_set, old, later]), held: Tags(vec![old]) });
    assert!(wait_for(&mut v.events, 120, registered).await.is_some(), "registered");
    // (an announcement takes seconds with a real DHT's times, and goes one after another)
    tokio::time::sleep(Duration::from_secs(60)).await;
    let here = |t: &[u8; 8]| store.announced(&hp_net::tagdir::tag_infohash(t));
    let away = |t: &[u8; 8]| store.announced(&hp_net::tagdir::held_infohash(t));
    assert_eq!((here(&own_set), away(&own_set)), (1, 0), "control: a tag without the mark says that it is on");
    assert_eq!((here(&old), away(&old)), (0, 1), "with it, V is on");
    // a tag gets the mark later, when V blocks somebody
    assert_eq!((here(&later), away(&later)), (1, 0));
    v.net.send(NetCmd::SetMyTags { tags: Tags(vec![own_set, old, later]), held: Tags(vec![old, later]) });
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(away(&later), 1, "the anchor hears of the mark at once");
    // Tom, who knows the tag, registers it at the same anchor, once with V on and once without
    let mut told = Vec::new();
    for (i, on) in [true, false].into_iter().enumerate() {
        if !on {
            world.block(hr, hv);
            assert!(wait_for(&mut v.events, 120, |e| matches!(e, NetEvent::AnchorLost { .. })).await.is_some());
            tokio::time::sleep(hp_wire::consts::RELAY_ANNOUNCE + Duration::from_secs(120)).await;
            assert_eq!(away(&own_set), 1, "control: a tag without the mark says that it is away");
            assert_eq!(away(&old), 1, "with it, V is away");
        }
        let ht = world.add_host(Ipv4Addr::new(192, 0, 2, 20 + i as u8), None);
        let mut tom = client(&world, &store, ht, 2 + i as u8, &[]);
        tom.net.send(NetCmd::SetMyTags { tags: Tags(vec![old]), held: Tags(vec![old]) });
        // it gets the tag, as any client does
        let got = Cell::new(None);
        let answer = |e: &NetEvent| matches!(e, NetEvent::Registered { ok, refused } if got.replace(Some((*ok, *refused))).is_none());
        assert!(wait_for(&mut tom.events, 120, answer).await.is_some(), "Tom is told");
        told.push(got.get());
        tom.shutdown();
    }
    assert_eq!(told, [Some((1, 0)); 2], "Tom is told the same");
    assert_eq!(here(&old), 0, "and it is never announced as one that is on");
    v.shutdown();
    r.shutdown();
}

/// M4 §6.1, *Senders* (orch, issue #1, 8198191634): Rita's contacts all know her tags. One of them, X,
/// announces an address of its own as her anchor. Somebody else who writes to her must not come
/// there: X would learn that one's address, and when they are on. The sender's anchor comes instead.
/// Without one the sender waits a minute, and goes only for a contact.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_sender_goes_to_nobody_who_announces_the_tag_it_writes_to() {
    use hp_net::dht::DhtApi;
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let (mut r, hr, hs) = relay_and_client(&world, &store);
    let hx = world.add_host(Ipv4Addr::new(203, 0, 113, 66), None);
    let _x = world.bind(hx, hp_netsim::NODE_PORT);
    world.tap(hx);
    let x = SimDht::new(&world, hx, hp_netsim::NODE_PORT, &store);
    let (rita, group) = ([0x52; 8], [0x53; 8]);
    for t in [rita, group] {
        x.announce(hp_net::tagdir::tag_infohash(&t), Some(hp_netsim::NODE_PORT)).await.unwrap();
    }
    assert!(wait_for(&mut r.events, 60, |e| matches!(e, NetEvent::RelayReady { .. })).await.is_some());
    let relay = Ipv4Addr::new(203, 0, 113, 100);
    let sender = |w: &World| w.tapped().iter().filter(|a| *a.ip() != relay).count();
    // the sender has an anchor of its own
    let mut s = client(&world, &store, hs, 1, &TAGS);
    assert!(wait_for(&mut s.events, 120, registered).await.is_some(), "registered");
    assert_eq!(world.tapped().len(), 0, "control: nobody comes to X before");
    let seek = |contacts: &[[u8; 8]], others: &[[u8; 8]]| NetCmd::SeekTags { contacts: Tags(contacts.to_vec()), others: Tags(others.to_vec()) };
    // (as the engine does, again and again: a lookup can find nothing)
    for _ in 0..30 {
        s.net.send(seek(&[rita], &[group]));
        tokio::time::sleep(Duration::from_secs(4)).await;
    }
    assert_eq!(sender(&world), 0, "the sender came to somebody who only said to be her anchor");
    let came = world.tapped().len();
    assert!(came > 0, "control: its anchor did");
    // X shows no relay's hello: the anchor doesn't try it again at every asking
    for _ in 0..8 {
        s.net.send(seek(&[rita], &[group]));
        tokio::time::sleep(Duration::from_secs(60)).await;
    }
    assert_eq!(world.tapped().len(), came, "one try in ten minutes");
    // its anchor goes away. For a minute it waits for another one
    world.block(hr, hs);
    assert!(wait_for(&mut s.events, 120, |e| matches!(e, NetEvent::AnchorLost { .. })).await.is_some());
    for _ in 0..50 {
        s.net.send(seek(&[rita], &[group]));
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert_eq!(sender(&world), 0, "it waits");
    for _ in 0..90 {
        s.net.send(seek(&[], &[rita, group]));
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert_eq!(sender(&world), 0, "to nobody who is no contact, however long");
    // (a lookup takes seconds with a real DHT's times and can find nothing; a search for anchors that
    // finds no relay starts the minute again)
    for _ in 0..20 {
        s.net.send(seek(&[rita], &[group]));
        tokio::time::sleep(Duration::from_secs(30)).await;
        if sender(&world) > 0 {
            break;
        }
    }
    assert!(sender(&world) > 0, "for a contact it goes itself then");
    s.shutdown();
    r.shutdown();
}

/// M5a §6.3: a mailbox behind a NAT holds a backup of three pieces, and a restored device R asks for it
/// by the mailbox's anchor. How long R takes, from its first question, while `others` links ask that
/// anchor for four of the mailbox's own tags, 50 times a second.
async fn a_backup_fetched_beside(others: u8) -> Duration {
    use hp_net::tagdir::Sealed;
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 50), None);
    let behind = |last: u8| {
        let n = world.add_nat(NatCfg::new(Mapping::EndpointIndependent, Filtering::AddressPortDependent), Ipv4Addr::new(192, 0, 2, last), None);
        world.add_host(Ipv4Addr::new(10, 0, 0, last), Some(n))
    };
    let (own_tags, pieces) = ([[0x74u8; 8], [0x75; 8], [0x76; 8], [0x77; 8]], [[1u8; 8], [2; 8], [3; 8]]);
    let mut rcfg = NetConfig::new(false);
    (rcfg.relay, rcfg.pow_bits) = (true, 4);
    let mut relay = SimNode::start(&world, &store, hr, rcfg, 1);
    relay.net.send(NetCmd::SetOwn(own(1)));
    assert!(wait_for(&mut relay.events, 60, |e| matches!(e, NetEvent::RelayReady { .. })).await.is_some(), "relay identity");
    let mut b = client(&world, &store, behind(2), 2, &own_tags);
    b.net.send(NetCmd::SetKept { tags: Tags(pieces.to_vec()), first: Tags(vec![pieces[0]]) });
    // its own tags and the first piece's
    for n in [own_tags.len(), 1] {
        assert!(wait_for(&mut b.events, 120, |e| matches!(e, NetEvent::Registered { ok, refused: 0 } if *ok == n)).await.is_some(), "the mailbox's tags");
    }
    let net = b.net.clone();
    let mailbox = tokio::spawn(async move {
        while let Some(e) = b.events.recv().await {
            if let NetEvent::PieceAsked { link, ask, tag } = e {
                assert!(pieces.contains(&tag.0), "it is asked for its backups only");
                net.send(NetCmd::SendPiece { link, ask, tag, piece: Some(Sealed(vec![tag.0[0]; 7_000])) });
            }
        }
    });
    let answers = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut tasks = Vec::new();
    for i in 0..others {
        let mut o = client(&world, &store, behind(10 + i), 10 + i, &[]);
        assert!(wait_for(&mut o.events, 120, |e| matches!(e, NetEvent::Anchored { .. })).await.is_some(), "one of the others at the anchor");
        o.net.send(NetCmd::FetchRecovery { tags: Tags(own_tags.to_vec()), first: Tags(own_tags.to_vec()), busy: Vec::new() });
        let answers = answers.clone();
        tasks.push(tokio::spawn(async move {
            let (mut at, mut again) = (None, tokio::time::interval(Duration::from_millis(20)));
            loop {
                tokio::select! {
                    e = o.events.recv() => match e {
                        Some(NetEvent::Recovery { link, bundle, .. }) => {
                            assert!(bundle.is_none());
                            answers.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            at = Some(link);
                        }
                        Some(_) => {}
                        None => break,
                    },
                    _ = again.tick() => if let Some(link) = at {
                        o.net.send(NetCmd::AskPieces { link, first: None, tags: Tags(own_tags.to_vec()) });
                    },
                }
            }
        }));
    }
    let mut r = client(&world, &store, behind(3), 3, &[]);
    assert!(wait_for(&mut r.events, 120, |e| matches!(e, NetEvent::Anchored { .. })).await.is_some(), "R at the anchor");
    tokio::time::sleep(Duration::from_secs(5)).await;
    let before = answers.load(std::sync::atomic::Ordering::Relaxed);
    assert!(before >= 50 * usize::from(others), "the others ask on and on: {before}");
    let t = tokio::time::Instant::now();
    r.net.send(NetCmd::FetchRecovery { tags: Tags(vec![pieces[0]]), first: Tags(vec![pieces[0]]), busy: Vec::new() });
    let mut got = std::collections::BTreeSet::new();
    while got.len() < pieces.len() {
        let e = tokio::time::timeout_at(t + Duration::from_secs(60), r.events.recv()).await.expect("the backup within a minute").unwrap();
        if let NetEvent::Recovery { link, tag, bundle: Some(_) } = e {
            if tag.0 == pieces[0] {
                r.net.send(NetCmd::AskPieces { link, first: Some(tag), tags: Tags(pieces[1..].to_vec()) });
            }
            got.insert(tag.0);
        }
    }
    let took = t.elapsed();
    tasks.iter().chain([&mailbox]).for_each(|t| t.abort());
    r.shutdown();
    relay.shutdown();
    took
}

/// Whoever knows tags that the mailbox registered for itself, as each of its contacts does, can't
/// keep a restored device from the backup with them (orch, issue #1, 8201444963).
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn five_links_that_ask_for_a_mailboxs_own_tags_do_not_delay_a_restore() {
    let (alone, beside) = (a_backup_fetched_beside(0).await, a_backup_fetched_beside(5).await);
    eprintln!("the backup after {alone:?} alone, {beside:?} beside five that ask on and on");
    assert!(beside <= alone + Duration::from_millis(50), "{alone:?}, {beside:?}");
}
