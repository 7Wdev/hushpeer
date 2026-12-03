//! M4 spec §9.2 item 1, the NAT matrix (sim), tiers available without a relay: in the simulator
//! there are no port mappings and no IPv6, so a pair connects only by the knock (tier 4).
//! Two real `hp-net` nodes (real quinn, the M3 masked envelope) publish presence on the
//! simulated DHT, look each other up and race; the test reports, per pair, whether an internet
//! link came up, the simulated time, and the tier, and checks the outcome against RFC 4787
//! reasoning (see `expect`).

use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use hp_crypto::test_rng::TestRng;
use hp_crypto::{HybridSigningKey, SecretBytes};
use hp_link::{LinkEvent, LinkKind, LinkManager, ManagerConfig};
use hp_net::node::{self, ContactDevice, NetCmd, NetConfig, NetEvent, Own};
use hp_netsim::{Filtering, Mapping, NatCfg, SimDht, SimDhtStore, World};
use tokio::sync::mpsc::UnboundedReceiver;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    NoNat,
    FullCone,
    AddressRestricted,
    PortRestricted,
    Symmetric,
    /// A port-restricted home NAT behind a port-restricted carrier NAT, no hairpin.
    Cgnat,
}

const KINDS: [Kind; 6] = [Kind::NoNat, Kind::FullCone, Kind::AddressRestricted, Kind::PortRestricted, Kind::Symmetric, Kind::Cgnat];

/// Whether a knock from `x` reaches `y` (RFC 4787 reasoning). The target `y` punches toward the
/// address `x` announced (its mapping toward the DHT); `x` sends Initials to `y`'s reflexive
/// address (`y`'s mapping toward the DHT).
fn reaches(x: Kind, y: Kind) -> bool {
    use Kind::*;
    // y's reflexive address must be valid toward x: no NAT, or endpoint-independent mapping
    let y_eim = !matches!(y, Symmetric);
    // x's packets come from the address it announced only with endpoint-independent mapping
    let x_same = !matches!(x, Symmetric);
    let filter_ok = match y {
        NoNat | FullCone => true,
        AddressRestricted => true, // y punched x's IP
        PortRestricted | Cgnat => x_same,
        Symmetric => false,
    };
    y_eim && filter_ok
}

fn expect(a: Kind, b: Kind) -> bool {
    reaches(a, b) || reaches(b, a)
}

fn mcfg() -> ManagerConfig {
    let mut c = ManagerConfig::lan(Vec::new());
    c.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
    c.discovery = false;
    c.rotation = Duration::from_secs(3600);
    c
}

struct Dev {
    seed: u8,
}

impl Dev {
    fn own(&self) -> Own {
        Own { dsk_seed: SecretBytes::from_array([self.seed; 64]), addr_key: SecretBytes::from_array([self.seed ^ 0x55; 32]), device_id: [self.seed; 16] }
    }
    fn contact(&self) -> ContactDevice {
        let dsk = HybridSigningKey::from_seed(SecretBytes::from_array([self.seed; 64]));
        ContactDevice { account: [self.seed; 32], device_id: [self.seed; 16], a: dsk.verifying_key().ed25519(), addr_key: SecretBytes::from_array([self.seed ^ 0x55; 32]) }
    }
}

/// A host of `kind` in `world`: (host, its private or public IP). `i` keeps addresses apart.
fn place(world: &World, kind: Kind, i: u8) -> hp_netsim::HostId {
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

async fn up(rx: &mut UnboundedReceiver<LinkEvent>, secs: u64) -> Option<u64> {
    let end = tokio::time::Instant::now() + Duration::from_secs(secs);
    loop {
        match tokio::time::timeout_at(end, rx.recv()).await {
            Ok(Some(LinkEvent::Up { id, kind: LinkKind::Internet, .. })) => return Some(id),
            Ok(Some(_)) => continue,
            _ => return None,
        }
    }
}

/// Runs one pair; returns (linked, simulated seconds, the tiers that dialed successfully).
async fn pair(a: Kind, b: Kind, mutual: bool) -> (bool, f64, Vec<String>) {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let (ha, hb) = (place(&world, a, 1), place(&world, b, 2));
    let (da, db) = (Dev { seed: 1 }, Dev { seed: 2 });
    let mut nodes = Vec::new();
    let mut ev_rx = Vec::new();
    let mut link_rx = Vec::new();
    for (h, d) in [(ha, &da), (hb, &db)] {
        let (m, le) = LinkManager::start(mcfg(), Box::new(TestRng::seeded(u64::from(d.seed))), 0).expect("links");
        let sock = world.bind(h, 5000);
        let dht = SimDht::new(&world, h, 5000, &store);
        let (etx, erx) = tokio::sync::mpsc::unbounded_channel::<NetEvent>();
        let cfg = NetConfig { port: 5000, ..NetConfig::new(false) };
        let n = node::start_with(dht, 5000, sock, None, cfg, m.clone(), etx, 0).expect("start");
        n.send(NetCmd::SetOwn(d.own()));
        n.send(NetCmd::SetPollFast(true));
        nodes.push((n, m));
        ev_rx.push(erx);
        link_rx.push(le);
    }
    // both published before the lookups start
    for e in ev_rx.iter_mut() {
        let _ = tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(x) = e.recv().await {
                if matches!(x, NetEvent::Published { .. }) {
                    break;
                }
            }
        })
        .await;
    }
    let t0 = tokio::time::Instant::now();
    nodes[0].0.send(NetCmd::SetContacts(vec![db.contact()]));
    if mutual {
        nodes[1].0.send(NetCmd::SetContacts(vec![da.contact()]));
    }
    let (first, second) = link_rx.split_at_mut(1);
    let linked = tokio::select! {
        x = up(&mut first[0], 60) => x.is_some(),
        x = up(&mut second[0], 60) => x.is_some(),
    };
    let secs = t0.elapsed().as_secs_f64();
    let mut tiers = Vec::new();
    for e in ev_rx.iter_mut() {
        while let Ok(x) = e.try_recv() {
            match x {
                NetEvent::Dialed { tier, ok: true, .. } => tiers.push(format!("{tier:?}")),
                NetEvent::Accepted => tiers.push("accepted".into()),
                _ => {}
            }
        }
    }
    for (n, m) in nodes {
        n.send(NetCmd::Shutdown(None));
        m.shutdown();
    }
    (linked, secs, tiers)
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn nat_matrix_without_a_relay() {
    let mut rows = Vec::new();
    let mut wrong = Vec::new();
    for (i, a) in KINDS.iter().enumerate() {
        for b in &KINDS[i..] {
            let (linked, secs, tiers) = pair(*a, *b, true).await;
            let exp = expect(*a, *b);
            rows.push(format!("{:<18} {:<18} {:<6} {:>6.1} s  expected {:<5} {}", format!("{a:?}"), format!("{b:?}"), linked, secs, exp, tiers.join(",")));
            if linked != exp {
                wrong.push(format!("{a:?} - {b:?}: linked {linked}, expected {exp}"));
            }
            if linked {
                assert!(secs <= 40.0, "{a:?} - {b:?}: tier 4 must connect in at most 40 s (took {secs:.1} s)");
            }
        }
    }
    eprintln!("A                  B                  linked     time  tiers");
    for r in &rows {
        eprintln!("{r}");
    }
    assert!(wrong.is_empty(), "outcomes differ from RFC 4787 reasoning: {wrong:#?}");
}

/// One-sided: only A knows B (B does not race back), so B must learn A from its knock infohash
/// and punch. A knock from A reaches B exactly when `reaches(A, B)`.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn one_sided_knock_needs_the_targets_punch() {
    let mut wrong = Vec::new();
    for a in KINDS {
        for b in KINDS {
            let (linked, secs, _) = pair(a, b, false).await;
            let exp = reaches(a, b);
            eprintln!("{:<18} -> {:<18} {:<6} {:>6.1} s  expected {exp}", format!("{a:?}"), format!("{b:?}"), linked, secs);
            if linked != exp {
                wrong.push(format!("{a:?} -> {b:?}: linked {linked}, expected {exp}"));
            }
        }
    }
    assert!(wrong.is_empty(), "outcomes differ: {wrong:#?}");
}

/// The C2 matrix with a relay (§9.2 item 1, as corrected): both sides know each other and are
/// anchored at a public relay. Every pair connects: through tiers 3/4 exactly where RFC 4787
/// reasoning allows (`expect`), through tier 5 (the relay) otherwise.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn nat_matrix_with_a_relay() {
    use hp_netsim::SimNode;
    let mut rows = Vec::new();
    let mut wrong = Vec::new();
    for (i, a) in KINDS.iter().enumerate() {
        for b in &KINDS[i..] {
            let world = World::new();
            let store = SimDhtStore::new(&world);
            let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 200), None);
            let (ha, hb) = (place(&world, *a, 1), place(&world, *b, 2));
            let cfg = |relay| {
                let mut c = NetConfig::new(false);
                c.relay = relay;
                c.pow_bits = 4;
                c
            };
            let mut r = SimNode::start(&world, &store, hr, cfg(true), 9);
            let mut na = SimNode::start(&world, &store, ha, cfg(false), 1);
            let mut nb = SimNode::start(&world, &store, hb, cfg(false), 2);
            let (da, db) = (Dev { seed: 1 }, Dev { seed: 2 });
            r.net.send(NetCmd::SetOwn(Dev { seed: 9 }.own()));
            na.net.send(NetCmd::SetOwn(da.own()));
            nb.net.send(NetCmd::SetOwn(db.own()));
            for (n, what) in [(&mut r.events, "relay"), (&mut na.events, "A"), (&mut nb.events, "B")] {
                let f: fn(&NetEvent) -> bool = if what == "relay" { |e| matches!(e, NetEvent::RelayReady { .. }) } else { |e| matches!(e, NetEvent::Anchored { .. }) };
                let ok = tokio::time::timeout(Duration::from_secs(120), async {
                    while let Some(e) = n.recv().await {
                        if f(&e) {
                            return true;
                        }
                    }
                    false
                })
                .await
                .unwrap_or(false);
                assert!(ok, "{a:?}-{b:?}: {what} ready/anchored");
            }
            // presences carry the anchors
            tokio::time::sleep(Duration::from_secs(5)).await;
            while na.link_events.try_recv().is_ok() {}
            while nb.link_events.try_recv().is_ok() {}
            let t0 = tokio::time::Instant::now();
            na.net.send(NetCmd::SetContacts(vec![db.contact()]));
            nb.net.send(NetCmd::SetContacts(vec![da.contact()]));
            // the link between A and B: an Up on B's side that is not B's anchor link (already up)
            let end = t0 + Duration::from_secs(60);
            let mut linked = false;
            loop {
                match tokio::time::timeout_at(end, nb.link_events.recv()).await {
                    Ok(Some(LinkEvent::Up { kind: LinkKind::Internet | LinkKind::PeerRelay, .. })) => {
                        linked = true;
                        break;
                    }
                    Ok(Some(_)) => {}
                    _ => break,
                }
            }
            let secs = t0.elapsed().as_secs_f64();
            tokio::time::sleep(Duration::from_secs(2)).await;
            let mut tiers = Vec::new();
            for e in [&mut na.events, &mut nb.events] {
                while let Ok(x) = e.try_recv() {
                    if let NetEvent::Dialed { tier, ok: true, .. } = x {
                        tiers.push(format!("{tier:?}"));
                    }
                }
            }
            let relayed = tiers.iter().any(|t| t == "Relay");
            let punched = tiers.iter().any(|t| t == "Knock");
            let exp_direct = expect(*a, *b);
            rows.push(format!("{:<18} {:<18} {:<6} {:>5.1} s  {}", format!("{a:?}"), format!("{b:?}"), linked, secs, tiers.join(",")));
            if !linked {
                wrong.push(format!("{a:?} - {b:?}: no link"));
            } else if exp_direct && !punched {
                wrong.push(format!("{a:?} - {b:?}: tiers 3/4 should have linked (tiers {tiers:?})"));
            } else if !exp_direct && !relayed {
                wrong.push(format!("{a:?} - {b:?}: only tier 5 can link this pair (tiers {tiers:?})"));
            }
            for n in [&r, &na, &nb] {
                n.shutdown();
            }
        }
    }
    eprintln!("A                  B                  linked  time   tiers that dialed successfully");
    for r in &rows {
        eprintln!("{r}");
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A new contact is looked up at once, not at the node's next tick (500 ms): after a restart the
/// node gets its contacts just after its first tick, which delayed every re-link (M4 latency pass,
/// spec §15.14).
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_new_contact_is_looked_up_at_once() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let h = place(&world, Kind::NoNat, 1);
    let (m, _links) = LinkManager::start(mcfg(), Box::new(TestRng::seeded(1)), 0).expect("links");
    let sock = world.bind(h, 5000);
    let dht = SimDht::new(&world, h, 5000, &store);
    let (etx, mut erx) = tokio::sync::mpsc::unbounded_channel::<NetEvent>();
    let n = node::start_with(dht, 5000, sock, None, NetConfig { port: 5000, ..NetConfig::new(false) }, m.clone(), etx, 0).expect("start");
    n.send(NetCmd::SetOwn(Dev { seed: 1 }.own()));
    // presence is published at a tick, so the next tick is about 500 ms away
    let published = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(x) = erx.recv().await {
            if matches!(x, NetEvent::Published { .. }) {
                return;
            }
        }
    })
    .await;
    assert!(published.is_ok(), "the node did not publish");
    tokio::time::sleep(Duration::from_millis(100)).await;
    n.send(NetCmd::SetContacts(vec![Dev { seed: 2 }.contact()]));
    let looked = tokio::time::timeout(Duration::from_millis(100), async {
        while let Some(x) = erx.recv().await {
            if matches!(x, NetEvent::Looked { .. }) {
                return;
            }
        }
    })
    .await;
    assert!(looked.is_ok(), "the new contact was not looked up within 100 ms");
    n.send(NetCmd::Shutdown(None));
    m.shutdown();
}
