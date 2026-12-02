//! IPv6 in the simulator (orchestrator, C2): hosts with a global IPv6 address, open or behind a
//! stateful firewall. IPv4 is made useless (symmetric NAT on both sides, no relay), so a link
//! can only come from tier 2 (IPv6, dialed at once).
//!
//! - both open: links through IPv6;
//! - both firewalled, both know each other: their simultaneous dials open each other's
//!   pinholes, so they link through IPv6;
//! - firewalled target, one-sided (only A knows B): nothing opens B's firewall, no link (this
//!   pair needs the relay, tier 5).

use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use hp_crypto::{HybridSigningKey, SecretBytes};
use hp_link::{LinkEvent, LinkKind};
use hp_net::node::{ContactDevice, NetCmd, NetConfig, NetEvent, Own};
use hp_netsim::{Filtering, Mapping, NatCfg, SimDhtStore, SimNode, World, World6};
use tokio::sync::mpsc::UnboundedReceiver;

fn own(seed: u8) -> Own {
    Own { dsk_seed: SecretBytes::from_array([seed; 64]), addr_key: SecretBytes::from_array([seed ^ 0x55; 32]), device_id: [seed; 16] }
}

fn contact(seed: u8) -> ContactDevice {
    let dsk = HybridSigningKey::from_seed(SecretBytes::from_array([seed; 64]));
    ContactDevice { account: [seed; 32], device_id: [seed; 16], a: dsk.verifying_key().ed25519(), addr_key: SecretBytes::from_array([seed ^ 0x55; 32]) }
}

async fn published(rx: &mut UnboundedReceiver<NetEvent>) {
    let _ = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(e) = rx.recv().await {
            if matches!(e, NetEvent::Published { ok: true, .. }) {
                break;
            }
        }
    })
    .await;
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

/// Returns (linked, an IPv6 dial succeeded).
async fn run(a_fw: bool, b_fw: bool, mutual: bool) -> (bool, bool) {
    let world = World::new();
    let w6 = World6::new();
    let store = SimDhtStore::new(&world);
    let sym = |pubip| world.add_nat(NatCfg::new(Mapping::AddressPortDependent, Filtering::AddressPortDependent), pubip, None);
    let ha = world.add_host(Ipv4Addr::new(10, 0, 0, 2), Some(sym(Ipv4Addr::new(192, 0, 2, 11))));
    let hb = world.add_host(Ipv4Addr::new(10, 0, 0, 2), Some(sym(Ipv4Addr::new(192, 0, 2, 12))));
    let (a6, b6): (Ipv6Addr, Ipv6Addr) = ("2001:db8:a::2".parse().unwrap(), "2001:db8:b::2".parse().unwrap());
    w6.add_host(a6, a_fw);
    w6.add_host(b6, b_fw);
    let mut na = SimNode::start_v6(&world, &store, ha, Some((&w6, a6)), NetConfig::new(false), 1);
    let mut nb = SimNode::start_v6(&world, &store, hb, Some((&w6, b6)), NetConfig::new(false), 2);
    na.net.send(NetCmd::SetOwn(own(1)));
    nb.net.send(NetCmd::SetOwn(own(2)));
    published(&mut na.events).await;
    published(&mut nb.events).await;
    na.net.send(NetCmd::SetContacts(vec![contact(2)]));
    if mutual {
        nb.net.send(NetCmd::SetContacts(vec![contact(1)]));
    }
    let linked = internet_up(&mut nb.link_events, 30).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let mut v6 = false;
    for e in [&mut na.events, &mut nb.events] {
        while let Ok(x) = e.try_recv() {
            v6 |= matches!(x, NetEvent::Dialed { tier: hp_net::race::Tier::Ipv6, ok: true, .. });
        }
    }
    na.shutdown();
    nb.shutdown();
    (linked, v6)
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn ipv6_open_and_firewalled() {
    let open = run(false, false, false).await;
    eprintln!("both open, one-sided: linked {} via IPv6 {}", open.0, open.1);
    assert_eq!(open, (true, true), "an open IPv6 host is reachable directly");
    let fw_mutual = run(true, true, true).await;
    eprintln!("both firewalled, mutual: linked {} via IPv6 {}", fw_mutual.0, fw_mutual.1);
    assert_eq!(fw_mutual, (true, true), "simultaneous dials open both stateful firewalls");
    let fw_one = run(false, true, false).await;
    eprintln!("target firewalled, one-sided: linked {} via IPv6 {}", fw_one.0, fw_one.1);
    assert_eq!(fw_one, (false, false), "nothing opens a firewalled target (tier 5's case)");
}
