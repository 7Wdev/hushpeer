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
        let cfg = NetConfig { portmap: false, bootstrap: None, port: 5000, advertise: None };
        let n = node::start_with(dht, 5000, sock, cfg, m.clone(), etx, 0).expect("start");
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
