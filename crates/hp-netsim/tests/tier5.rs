//! M4 §4.6, tier 5 in the simulator: A and B both behind symmetric NATs (no punch can join
//! them); B is anchored at a public relay R; only A knows B. Tiers 3/4 fail, tier 5 starts
//! after PUNCH_WINDOW + 1 s: R joins two streams, the end-to-end QUIC connection runs through
//! them with each side's internet identity, and both sides get a `PeerRelay` link that carries
//! frames in order.

use std::net::Ipv4Addr;
use std::time::Duration;

use hp_crypto::{HybridSigningKey, SecretBytes};
use hp_link::{LinkEvent, LinkKind};
use hp_net::node::{ContactDevice, NetCmd, NetConfig, NetEvent, Own};
use hp_netsim::{Filtering, Mapping, NatCfg, SimDhtStore, SimNode, World};
use hp_wire::consts::FRAME_M_PLAIN;
use tokio::sync::mpsc::UnboundedReceiver;

fn own(seed: u8) -> Own {
    Own { dsk_seed: SecretBytes::from_array([seed; 64]), addr_key: SecretBytes::from_array([seed ^ 0x55; 32]), device_id: [seed; 16] }
}

fn contact(seed: u8) -> ContactDevice {
    let dsk = HybridSigningKey::from_seed(SecretBytes::from_array([seed; 64]));
    ContactDevice { account: [seed; 32], device_id: [seed; 16], a: dsk.verifying_key().ed25519(), addr_key: SecretBytes::from_array([seed ^ 0x55; 32]) }
}

fn frame(i: u32) -> Box<[u8; FRAME_M_PLAIN]> {
    let pt = hp_wire::Frame::Flow(i.to_be_bytes().to_vec()).encode(hp_wire::FrameSize::M).unwrap();
    Box::new(pt.try_into().unwrap())
}

fn decode(p: &[u8]) -> Option<u32> {
    match hp_wire::Frame::decode(hp_wire::FrameSize::M, p).ok()? {
        hp_wire::Frame::Flow(b) if b.len() == 4 => Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]])),
        _ => None,
    }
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

async fn relayed_up(rx: &mut UnboundedReceiver<LinkEvent>, secs: u64) -> Option<u64> {
    let end = tokio::time::Instant::now() + Duration::from_secs(secs);
    loop {
        match tokio::time::timeout_at(end, rx.recv()).await {
            Ok(Some(LinkEvent::Up { id, kind: LinkKind::PeerRelay, .. })) => return Some(id),
            Ok(Some(_)) => continue,
            _ => return None,
        }
    }
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn symmetric_to_symmetric_connects_through_the_relay() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 200), None);
    let sym = |pubip| world.add_nat(NatCfg::new(Mapping::AddressPortDependent, Filtering::AddressPortDependent), pubip, None);
    let ha = world.add_host(Ipv4Addr::new(10, 0, 0, 2), Some(sym(Ipv4Addr::new(192, 0, 2, 11))));
    let hb = world.add_host(Ipv4Addr::new(10, 0, 0, 2), Some(sym(Ipv4Addr::new(192, 0, 2, 12))));
    let cfg = |relay| {
        let mut c = NetConfig::new(false);
        c.relay = relay;
        c.pow_bits = 4;
        c
    };
    let mut r = SimNode::start(&world, &store, hr, cfg(true), 9);
    let mut na = SimNode::start(&world, &store, ha, cfg(false), 1);
    let mut nb = SimNode::start(&world, &store, hb, cfg(false), 2);
    for (n, s) in [(&r, 9), (&na, 1), (&nb, 2)] {
        n.net.send(NetCmd::SetOwn(own(s)));
    }
    assert!(ev(&mut r.events, 60, |e| matches!(e, NetEvent::RelayReady { .. })).await);
    assert!(ev(&mut nb.events, 120, |e| matches!(e, NetEvent::Anchored { .. })).await, "B anchored");
    assert!(ev(&mut nb.events, 10, |e| matches!(e, NetEvent::Published { ok: true, .. })).await);
    let t0 = tokio::time::Instant::now();
    na.net.send(NetCmd::SetContacts(vec![contact(2)]));
    let ida = relayed_up(&mut na.link_events, 40).await;
    let idb = relayed_up(&mut nb.link_events, 10).await;
    let secs = t0.elapsed().as_secs_f64();
    eprintln!("relayed leg after {secs:.1} s (simulated)");
    if ida.is_none() || idb.is_none() {
        for (name, n) in [("R", &mut r), ("A", &mut na), ("B", &mut nb)] {
            while let Ok(e) = n.events.try_recv() {
                if !matches!(e, NetEvent::Alive { .. } | NetEvent::KnockPolled { .. } | NetEvent::Looked { .. }) {
                    eprintln!("{name}: {e:?}");
                }
            }
        }
    }
    let (Some(ida), Some(_idb)) = (ida, idb) else { panic!("no relayed link (A {ida:?}, B {idb:?})") };
    let mut joined = false;
    while let Ok(e) = r.events.try_recv() {
        joined |= matches!(e, NetEvent::CircuitJoined);
    }
    assert!(joined, "the relay joined the circuit");
    // frames in order over the relayed leg
    for i in 0..100 {
        na.links.send(ida, frame(i));
    }
    let mut next = 0;
    let end = tokio::time::Instant::now() + Duration::from_secs(30);
    while next < 100 {
        match tokio::time::timeout_at(end, nb.link_events.recv()).await {
            Ok(Some(LinkEvent::Frame { plain, .. })) => {
                if let Some(i) = decode(&plain[..]) {
                    assert_eq!(i, next, "in order");
                    next += 1;
                }
            }
            Ok(Some(_)) => {}
            _ => panic!("frames stopped at {next}"),
        }
    }
    for n in [&r, &na, &nb] {
        n.shutdown();
    }
}

/// A device that starts publishes a record without anchors, and one with them once it has some. Its contact,
/// which found the first, goes by the anchor as soon as it finds the second: not only when its race begins its next
/// round, a minute after the last one failed.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_record_that_names_an_anchor_at_last_is_used_at_once() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 200), None);
    let sym = |pubip| world.add_nat(NatCfg::new(Mapping::AddressPortDependent, Filtering::AddressPortDependent), pubip, None);
    let ha = world.add_host(Ipv4Addr::new(10, 0, 0, 2), Some(sym(Ipv4Addr::new(192, 0, 2, 11))));
    let hb = world.add_host(Ipv4Addr::new(10, 0, 0, 2), Some(sym(Ipv4Addr::new(192, 0, 2, 12))));
    let cfg = |relay| {
        let mut c = NetConfig::new(false);
        c.relay = relay;
        c.pow_bits = 4;
        c
    };
    world.block(hb, hr);
    let mut r = SimNode::start(&world, &store, hr, cfg(true), 9);
    let mut na = SimNode::start(&world, &store, ha, cfg(false), 1);
    let mut nb = SimNode::start(&world, &store, hb, cfg(false), 2);
    for (n, s) in [(&r, 9), (&na, 1), (&nb, 2)] {
        n.net.send(NetCmd::SetOwn(own(s)));
    }
    assert!(ev(&mut r.events, 60, |e| matches!(e, NetEvent::RelayReady { .. })).await);
    assert!(ev(&mut na.events, 120, |e| matches!(e, NetEvent::Anchored { .. })).await, "A anchored");
    assert!(ev(&mut nb.events, 60, |e| matches!(e, NetEvent::Published { ok: true, .. })).await);
    let t0 = tokio::time::Instant::now();
    na.net.send(NetCmd::SetContacts(vec![contact(2)]));
    assert!(ev(&mut na.events, 10, |e| matches!(e, NetEvent::Looked { found: true, .. })).await, "the record without anchors");
    world.unblock(hb, hr);
    assert!(ev(&mut nb.events, 40, |e| matches!(e, NetEvent::Anchored { .. })).await, "B anchored");
    let anchored = t0.elapsed().as_secs_f64();
    let up = relayed_up(&mut na.link_events, 200).await;
    eprintln!("B anchored after {anchored:.1} s, the relayed leg after {:.1} s (simulated)", t0.elapsed().as_secs_f64());
    assert!(up.is_some() && t0.elapsed() < Duration::from_secs(45));
    for n in [&r, &na, &nb] {
        n.shutdown();
    }
}
