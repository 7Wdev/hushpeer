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
