//! M4 §4.5, tier 3 in the simulator: B is anchored at a relay R and polls its knock infohash
//! only every `KNOCK_POLL` (30 s); A knows B (one-sided, so B does not race back) and sends a
//! sealed punch request through B's anchor. B punches at once on the forwarded request, so A
//! links in seconds wherever the knock's reachability allows (RFC 4787 reasoning, as in
//! `matrix.rs`), instead of waiting for B's next poll.

use std::net::Ipv4Addr;
use std::time::Duration;

use hp_crypto::{HybridSigningKey, SecretBytes};
use hp_link::{LinkEvent, LinkKind};
use hp_net::node::{ContactDevice, NetCmd, NetConfig, NetEvent, Own};
use hp_netsim::{Filtering, HostId, Mapping, NatCfg, SimDhtStore, SimNode, World};
use tokio::sync::mpsc::UnboundedReceiver;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    NoNat,
    FullCone,
    AddressRestricted,
    PortRestricted,
    Symmetric,
    Cgnat,
}

const KINDS: [Kind; 6] = [Kind::NoNat, Kind::FullCone, Kind::AddressRestricted, Kind::PortRestricted, Kind::Symmetric, Kind::Cgnat];

/// As in `matrix.rs`: a punch from y toward x's observed address, with x's Initials to y's
/// reflexive address.
fn reaches(x: Kind, y: Kind) -> bool {
    use Kind::*;
    let y_eim = !matches!(y, Symmetric);
    let x_same = !matches!(x, Symmetric);
    let filter_ok = match y {
        NoNat | FullCone | AddressRestricted => true,
        PortRestricted | Cgnat => x_same,
        Symmetric => false,
    };
    y_eim && filter_ok
}

fn place(world: &World, kind: Kind, i: u8) -> HostId {
    let public = Ipv4Addr::new(192, 0, 2, 10 + i);
    let private = Ipv4Addr::new(10, 0, 0, 2);
    let nat = |m, f| world.add_nat(NatCfg::new(m, f), public, None);
    match kind {
        Kind::NoNat => world.add_host(Ipv4Addr::new(203, 0, 113, 10 + i), None),
        Kind::FullCone => world.add_host(private, Some(nat(Mapping::EndpointIndependent, Filtering::EndpointIndependent))),
        Kind::AddressRestricted => world.add_host(private, Some(nat(Mapping::EndpointIndependent, Filtering::AddressDependent))),
        Kind::PortRestricted => world.add_host(private, Some(nat(Mapping::EndpointIndependent, Filtering::AddressPortDependent))),
        Kind::Symmetric => world.add_host(private, Some(nat(Mapping::AddressPortDependent, Filtering::AddressPortDependent))),
        Kind::Cgnat => {
            let carrier = world.add_nat(NatCfg::new(Mapping::EndpointIndependent, Filtering::AddressPortDependent), public, None);
            let home = world.add_nat(NatCfg::new(Mapping::EndpointIndependent, Filtering::AddressPortDependent), Ipv4Addr::new(100, 64, 0, 10 + i), Some(carrier));
            world.add_host(private, Some(home))
        }
    }
}

fn own(seed: u8) -> Own {
    Own { dsk_seed: SecretBytes::from_array([seed; 64]), addr_key: SecretBytes::from_array([seed ^ 0x55; 32]), device_id: [seed; 16] }
}

fn contact(seed: u8) -> ContactDevice {
    let dsk = HybridSigningKey::from_seed(SecretBytes::from_array([seed; 64]));
    ContactDevice { account: [seed; 32], device_id: [seed; 16], a: dsk.verifying_key().ed25519(), addr_key: SecretBytes::from_array([seed ^ 0x55; 32]) }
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

/// One direction A → B with B anchored at a public relay. Returns (linked, seconds, B acted on a
/// forwarded punch request).
async fn run(a: Kind, b: Kind) -> (bool, f64, bool) {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 200), None);
    let (ha, hb) = (place(&world, a, 1), place(&world, b, 2));
    let cfg = |relay| {
        let mut c = NetConfig::new(false);
        c.relay = relay;
        c.pow_bits = 4;
        c
    };
    let mut r = SimNode::start(&world, &store, hr, cfg(true), 9);
    let mut na = SimNode::start(&world, &store, ha, cfg(false), 1);
    let mut nb = SimNode::start(&world, &store, hb, cfg(false), 2);
    r.net.send(NetCmd::SetOwn(own(9)));
    na.net.send(NetCmd::SetOwn(own(1)));
    nb.net.send(NetCmd::SetOwn(own(2)));
    // B anchored and its presence (with the anchor) published; A too has an anchor, but
    // A's anchor plays no part
    assert!(ev(&mut r.events, 60, |e| matches!(e, NetEvent::RelayReady { .. })).await);
    assert!(ev(&mut nb.events, 120, |e| matches!(e, NetEvent::Anchored { .. })).await, "B anchored");
    assert!(ev(&mut nb.events, 10, |e| matches!(e, NetEvent::Published { ok: true, .. })).await, "B published");
    let _ = ev(&mut na.events, 120, |e| matches!(e, NetEvent::Anchored { .. })).await;
    while nb.events.try_recv().is_ok() {}
    while nb.link_events.try_recv().is_ok() {}
    while na.link_events.try_recv().is_ok() {}
    let t0 = tokio::time::Instant::now();
    na.net.send(NetCmd::SetContacts(vec![contact(2)]));
    // A's link to its anchor and to B's anchor may come up first: wait for the link to B by
    // looking at B's side, which links only to its anchor (already up) and to A
    let linked = internet_up(&mut nb.link_events, 25).await;
    let secs = t0.elapsed().as_secs_f64();
    let mut acted = false;
    while let Ok(e) = nb.events.try_recv() {
        acted |= matches!(e, NetEvent::PunchedOnRequest);
    }
    for n in [&r, &na, &nb] {
        n.shutdown();
    }
    (linked, secs, acted)
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn tier_3_punch_through_the_targets_anchor() {
    let mut wrong = Vec::new();
    for a in KINDS {
        for b in KINDS {
            let (linked, secs, acted) = run(a, b).await;
            let exp = reaches(a, b);
            eprintln!("{:<18} -> {:<18} {:<6} {:>5.1} s  punch on request {acted:<5} expected {exp}", format!("{a:?}"), format!("{b:?}"), linked, secs);
            if linked != exp {
                wrong.push(format!("{a:?} -> {b:?}: linked {linked}, expected {exp}"));
            }
            if linked && secs > 10.0 {
                wrong.push(format!("{a:?} -> {b:?}: {secs:.1} s, but tier 3 should not wait for B's 30 s knock poll"));
            }
            if !acted {
                wrong.push(format!("{a:?} -> {b:?}: B never acted on a forwarded punch request"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
