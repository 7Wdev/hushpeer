//! How long a new contact's first message takes to show (M1a §6.9, M4 §15.21): a measurement, not a
//! gate. `HP_ROUNDS` contacts, one after another, through a relay or as on one LAN.
//!
//! The harness is a copy of `first_message.rs`'s.

use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hp_crypto::test_rng::TestRng;
use hp_node::api::{Command, ConvId, Event};
use hp_node::power::{SimulatedPower, SystemClock};
use hp_node::{start, CommandSender, Config, EventReceiver, InternetConfig, Platform};
use hp_netsim::{Filtering, HostId, Mapping, NatCfg, SimDhtStore, SimNetFactory, World};
use hp_platform::{DefaultLanInterfaces, InMemoryVault, NoAuth};

struct App {
    tx: CommandSender,
    rx: EventReceiver,
    log: Vec<Event>,
    dir: PathBuf,
    name: String,
}

impl Drop for App {
    fn drop(&mut self) {
        self.tx.send(Command::Shutdown);
        std::thread::sleep(Duration::from_millis(200));
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl App {
    fn start(name: &str, world: &World, store: &SimDhtStore, host: HostId, relay: bool, seed: u64, lan: Option<(u16, Option<u16>)>) -> Self {
        let dir = std::env::temp_dir().join(format!("hp-first-time-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = Config::new(dir.clone());
        cfg.discovery = false;
        cfg.bind = std::net::IpAddr::V4(Ipv4Addr::LOCALHOST);
        cfg.label = name.to_string();
        cfg.lan = Some(Vec::new());
        cfg.rotation = Duration::from_secs(3600);
        match lan {
            // as on one LAN: a port, or the other's
            Some((port, peer)) => {
                cfg.port = port;
                cfg.peers.extend(peer.map(|p| std::net::SocketAddr::from((Ipv4Addr::LOCALHOST, p))));
            }
            None => cfg.internet = Some(InternetConfig { relay, pow_bits: Some(4), ..Default::default() }),
        }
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
        Self { tx, rx, log: Vec::new(), dir, name: name.to_string() }
    }

    fn wait<T>(&mut self, secs: u64, what: &str, mut f: impl FnMut(&Event) -> Option<T>) -> T {
        for e in &self.log {
            if let Some(t) = f(e) {
                return t;
            }
        }
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if let Some(e) = self.rx.recv_timeout(Duration::from_millis(100)) {
                let hit = f(&e);
                self.log.push(e);
                if let Some(t) = hit {
                    return t;
                }
            }
        }
        for e in &self.log {
            if let Event::Error { detail, .. } = e {
                eprintln!("  [{}] error: {detail}", self.name);
            }
        }
        panic!("[{}] timeout waiting for {what}", self.name);
    }

    fn account(&mut self, display_name: &str) {
        self.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
        self.tx.send(Command::CreateAccount { display_name: display_name.into() });
        self.wait(60, "account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }
}

fn behind(world: &World, public: Ipv4Addr) -> HostId {
    let nat = world.add_nat(NatCfg::new(Mapping::EndpointIndependent, Filtering::AddressPortDependent), public, None);
    world.add_host(Ipv4Addr::new(10, 0, 0, 2), Some(nat))
}

/// p50, p95, maximum in ms.
fn show(what: &str, mut v: Vec<u128>) {
    v.sort();
    let at = |p: usize| v[(v.len() * p).div_ceil(100).max(1) - 1];
    println!("TIME {what}: n {} p50 {} p95 {} max {} ms", v.len(), at(50), at(95), v[v.len() - 1]);
}

fn rounds(lan: bool, reusable: bool) {
    let n: u8 = std::env::var("HP_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(20);
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let _g = rt.enter();
    let registered = |e: &Event| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:")).then_some(());
    let mut r = App::start("t-r", &world, &store, world.add_host(Ipv4Addr::new(203, 0, 113, 211), None), true, 41, None);
    r.account("R");
    let (opened, asked, contact): (&mut Vec<u128>, &mut Vec<u128>, &mut Vec<u128>) = (&mut vec![], &mut vec![], &mut vec![]);
    for k in 0..n {
        let port = 48_200 + u16::from(k) + if reusable { 100 } else { 0 };
        let ha = behind(&world, Ipv4Addr::new(192, 0, 2, 100 + k));
        let mut a = App::start(&format!("t-a{k}"), &world, &store, ha, false, 42, lan.then_some((port, None)));
        a.account("A");
        let hb = behind(&world, Ipv4Addr::new(192, 0, 2, 150 + k));
        let mut b = App::start(&format!("t-b{k}"), &world, &store, hb, false, 43, lan.then_some((0, Some(port))));
        b.account("B");
        if !lan {
            a.wait(120, "A registered", registered);
            b.wait(120, "B registered", registered);
        }
        a.tx.send(Command::CreateInvite { reusable });
        let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
        if !lan {
            a.wait(60, "InviteCached", |e| matches!(e, Event::NetStage { stage } if stage == "InviteCached").then_some(()));
        }
        std::thread::sleep(Duration::from_millis(1500));
        let t = Instant::now();
        b.tx.send(Command::OpenInvite { link });
        let conv: ConvId = b.wait(30, "JoinStarted", |e| if let Event::JoinStarted { conv } = e { Some(*conv) } else { None });
        b.tx.send(Command::SendText { conv, text: "first".into(), reply_to: None, preview: None });
        let mut t2 = t;
        if reusable {
            let req = a.wait(120, "request", |e| if let Event::ContactRequest { id, .. } = e { Some(*id) } else { None });
            // the user reads the name first
            std::thread::sleep(Duration::from_millis(1500));
            t2 = Instant::now();
            a.tx.send(Command::AnswerRequest { id: req, accept: true });
        }
        a.wait(120, "the first message", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == "first").then_some(()));
        if reusable {
            asked.push(t2.elapsed().as_millis());
        } else {
            opened.push(t.elapsed().as_millis());
        }
        b.wait(120, "contact at B", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
        a.wait(120, "contact at A", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
        contact.push(t2.elapsed().as_millis());
    }
    let way = if lan { "LAN" } else { "relay" };
    if reusable {
        show(&format!("{way}, reusable: accepted -> first message shown"), std::mem::take(asked));
        show(&format!("{way}, reusable: accepted -> contact at both"), std::mem::take(contact));
    } else {
        show(&format!("{way}, single use: link opened -> first message shown"), std::mem::take(opened));
        show(&format!("{way}, single use: link opened -> contact at both"), std::mem::take(contact));
    }
}

#[test]
#[ignore = "a measurement"]
fn relay_reusable() {
    rounds(false, true);
}

#[test]
#[ignore = "a measurement"]
fn relay_single_use() {
    rounds(false, false);
}

#[test]
#[ignore = "a measurement"]
fn lan_reusable() {
    rounds(true, true);
}

#[test]
#[ignore = "a measurement"]
fn lan_single_use() {
    rounds(true, false);
}
