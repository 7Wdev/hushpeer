//! M4 §4.1 tier 1, §15.27 lever (d): after a restart, a device dials its contacts' last known
//! endpoints before any DHT step, and the link holds only if the contact proves the node key it
//! had there. A is reachable (no NAT), B is behind a port-restricted NAT; once they are contacts,
//! B keeps A's endpoint; B restarts and links to A through it (`Dialed { tier: LastKnown, ok:
//! true }`) within a few seconds.
//!
//! The harness is a copy of `first_message.rs`'s, with a restart on the same store.

use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hp_crypto::test_rng::TestRng;
use hp_node::api::{Command, Event};
use hp_node::power::{SimulatedPower, SystemClock};
use hp_node::{start, CommandSender, Config, EventReceiver, InternetConfig, Platform};
use hp_netsim::{Filtering, HostId, Mapping, NatCfg, SimDhtStore, SimNetFactory, World};
use hp_platform::{DefaultLanInterfaces, InMemoryVault, NoAuth};

struct App {
    tx: CommandSender,
    rx: EventReceiver,
    log: Vec<Event>,
    name: String,
}

fn open(name: &str, world: &World, store: &SimDhtStore, host: HostId, relay: bool, seed: u64, dir: &Path) -> App {
    let mut cfg = Config::new(dir.to_path_buf());
    cfg.discovery = false;
    cfg.bind = std::net::IpAddr::V4(Ipv4Addr::LOCALHOST);
    cfg.label = name.to_string();
    cfg.lan = Some(Vec::new());
    cfg.rotation = Duration::from_secs(3600);
    cfg.internet = Some(InternetConfig { relay, pow_bits: Some(4), ..Default::default() });
    // the same vault key at every start, so the store opens again
    let mut r = TestRng::seeded(seed);
    let plat = Platform {
        vault: Box::new(InMemoryVault::new(&mut r)),
        auth: Box::new(NoAuth),
        power: Arc::new(SimulatedPower::full()),
        lan_interfaces: Box::new(DefaultLanInterfaces),
        clock: Arc::new(SystemClock),
        rng: Box::new(hp_link::rng::OsRng),
        net: Arc::new(hp_node::preview::OsNet),
        internet: Arc::new(SimNetFactory { world: world.clone(), store: store.clone(), host, v6: None }),
    };
    let (tx, rx) = start(cfg, plat).expect("engine");
    tx.send(Command::Foreground(true));
    App { tx, rx, log: Vec::new(), name: name.to_string() }
}

impl App {
    fn wait<T>(&mut self, secs: u64, what: &str, mut f: impl FnMut(&Event) -> Option<T>) -> T {
        for e in &self.log {
            if let Some(t) = f(e) {
                return t;
            }
        }
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if let Some(e) = self.rx.recv_timeout(Duration::from_millis(50)) {
                let hit = f(&e);
                self.log.push(e);
                if let Some(t) = hit {
                    return t;
                }
            }
        }
        for e in &self.log {
            if let Event::NetStage { stage } = e
                && !stage.starts_with("Alive")
                && !stage.starts_with("KnockPolled")
            {
                eprintln!("  [{}] {stage}", self.name);
            }
        }
        panic!("[{}] timeout waiting for {what}", self.name);
    }

    fn account(&mut self, display_name: &str) {
        self.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
        self.tx.send(Command::CreateAccount { display_name: display_name.into() });
        self.wait(60, "account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }

    fn stop(mut self) {
        self.tx.send(Command::Shutdown);
        self.wait(30, "stopped", |e| matches!(e, Event::Stopped).then_some(()));
    }
}

fn stage(e: &Event, p: &str) -> bool {
    matches!(e, Event::NetStage { stage } if stage.starts_with(p))
}

#[test]
fn a_restarted_device_links_to_its_contact_through_the_last_known_endpoint_first() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let h1 = world.add_host(Ipv4Addr::new(203, 0, 113, 221), None);
    let ha = world.add_host(Ipv4Addr::new(203, 0, 113, 222), None);
    let nat = world.add_nat(NatCfg::new(Mapping::EndpointIndependent, Filtering::AddressPortDependent), Ipv4Addr::new(192, 0, 2, 41), None);
    let hb = world.add_host(Ipv4Addr::new(10, 0, 0, 2), Some(nat));
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let _g = rt.enter();
    let dir = |n: &str| std::env::temp_dir().join(format!("hp-relink-{n}-{}", std::process::id()));
    for n in ["r1", "a", "b"] {
        let _ = std::fs::remove_dir_all(dir(n));
    }
    let mut r1 = open("r1-rl", &world, &store, h1, true, 51, &dir("r1"));
    let mut a = open("a-rl", &world, &store, ha, false, 52, &dir("a"));
    let mut b = open("b-rl", &world, &store, hb, false, 53, &dir("b"));
    r1.account("R1");
    a.account("A");
    b.account("B");
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link });
    b.wait(120, "contact at B", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    a.wait(120, "contact at A", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    // each side has the other as a linked network contact; B's link to A is direct, so B keeps
    // A's endpoint
    b.wait(120, "B: A reachable", |e| stage(e, "ContactLinked").then_some(()));
    b.wait(60, "B kept A's endpoint", |e| stage(e, "ContactEndpoint").then_some(()));
    b.stop();
    // B comes back: tier 1 first
    let mut b = open("b-rl", &world, &store, hb, false, 53, &dir("b"));
    let t = Instant::now();
    b.wait(60, "B linked through A's last known endpoint", |e| stage(e, "Dialed { tier: LastKnown, ok: true").then_some(()));
    eprintln!("[relink] B linked through the last known endpoint {:?} after its restart", t.elapsed());
    // the simulator's DHT answers at once, so the order against the presence lookup says little
    // here; the time does (the live measurement is in the M4 report)
    assert!(t.elapsed() < Duration::from_secs(5), "tier 1 linked within 5 s of the restart");
    b.wait(30, "B: A reachable again", |e| stage(e, "ContactLinked").then_some(()));
    b.stop();
    drop((a, r1));
    for n in ["r1", "a", "b"] {
        let _ = std::fs::remove_dir_all(dir(n));
    }
}
