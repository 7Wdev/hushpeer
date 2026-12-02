//! Full `hp-node` engines on the simulated internet (C3's test vehicle). Each engine has its own
//! runtime and real time; only its internet node is simulated (`SimNetFactory`). No LAN
//! discovery, no peers: every link is an internet link.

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

pub struct App {
    pub tx: CommandSender,
    pub rx: EventReceiver,
    pub log: Vec<Event>,
    dir: PathBuf,
    /// Kept for a reopen: the same store, host and vault key (seed).
    world: World,
    store: SimDhtStore,
    host: HostId,
    relay: bool,
    seed: u64,
    name: String,
    keep: bool,
    no_anchors: bool,
}

/// What `App::stop` returns, to `App::reopen` later.
pub struct Stopped {
    name: String,
    world: World,
    store: SimDhtStore,
    host: HostId,
    relay: bool,
    seed: u64,
    dir: PathBuf,
    no_anchors: bool,
}

impl Drop for App {
    fn drop(&mut self) {
        self.tx.send(Command::Shutdown);
        std::thread::sleep(Duration::from_millis(200));
        if !self.keep {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

impl App {
    pub fn start(name: &str, world: &World, store: &SimDhtStore, host: HostId, relay: bool, seed: u64) -> Self {
        let dir = std::env::temp_dir().join(format!("hp-netsim-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self::open(name, world, store, host, relay, false, seed, dir)
    }

    /// As `start`, for a node that looks for no anchors (tests of the tag directory).
    pub fn start_unanchored(name: &str, world: &World, store: &SimDhtStore, host: HostId, seed: u64) -> Self {
        let dir = std::env::temp_dir().join(format!("hp-netsim-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self::open(name, world, store, host, false, true, seed, dir)
    }

    /// Stops the engine, keeping its store for `reopen` (the device goes offline).
    pub fn stop(mut self) -> Stopped {
        self.keep = true;
        self.tx.send(Command::Shutdown);
        self.wait(30, "stopped", |e| matches!(e, Event::Stopped).then_some(()));
        Stopped { name: self.name.clone(), world: self.world.clone(), store: self.store.clone(), host: self.host, relay: self.relay, seed: self.seed, dir: self.dir.clone(), no_anchors: self.no_anchors }
    }

    /// Starts a stopped engine again on its store (the device comes back).
    pub fn reopen(s: Stopped) -> Self {
        Self::open(&s.name, &s.world, &s.store, s.host, s.relay, s.no_anchors, s.seed, s.dir)
    }

    #[allow(clippy::too_many_arguments)]
    fn open(name: &str, world: &World, store: &SimDhtStore, host: HostId, relay: bool, no_anchors: bool, seed: u64, dir: PathBuf) -> Self {
        let mut cfg = Config::new(dir.clone());
        cfg.discovery = false;
        cfg.bind = std::net::IpAddr::V4(Ipv4Addr::LOCALHOST);
        cfg.label = name.to_string();
        cfg.lan = Some(Vec::new());
        cfg.rotation = Duration::from_secs(3600);
        cfg.internet = Some(InternetConfig { relay, pow_bits: Some(4), no_anchors, ..Default::default() });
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
        Self { tx, rx, log: Vec::new(), dir, world: world.clone(), store: store.clone(), host, relay, seed, name: name.to_string(), keep: false, no_anchors }
    }

    pub fn wait<T>(&mut self, secs: u64, what: &str, mut f: impl FnMut(&Event) -> Option<T>) -> T {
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
        // the node's recent network stages, to see where it stopped
        for e in self.log.iter().rev().take(40).collect::<Vec<_>>().into_iter().rev() {
            match e {
                Event::NetStage { stage } if !stage.starts_with("Alive") && !stage.starts_with("KnockPolled") => eprintln!("  [{}] {stage}", self.name),
                Event::LinkStateChanged { lan_links } => eprintln!("  [{}] links {lan_links}", self.name),
                _ => {}
            }
        }
        panic!("timeout waiting for {what}");
    }
}

pub fn behind(world: &World, m: Mapping, f: Filtering, public: Ipv4Addr) -> HostId {
    let nat = world.add_nat(NatCfg::new(m, f), public, None);
    world.add_host(Ipv4Addr::new(10, 0, 0, 2), Some(nat))
}

/// The harness itself: two engines behind port-restricted NATs become contacts through a
/// single-use invite over the simulated internet (its invite knock), then exchange messages.
#[test]
fn invite_and_chat_over_the_simulated_internet() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let ha = behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, 11));
    let hb = behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, 12));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut a = App::start("a", &world, &store, ha, false, 1);
    let mut b = App::start("b", &world, &store, hb, false, 2);
    for (n, name) in [(&mut a, "A"), (&mut b, "B")] {
        n.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
        n.tx.send(Command::CreateAccount { display_name: name.into() });
        n.wait(60, "account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    let t = Instant::now();
    b.tx.send(Command::OpenInvite { link });
    let cb: ConvId = b.wait(120, "contact at B", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    let ca: ConvId = a.wait(60, "contact at A", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    eprintln!("contact over the simulated internet after {:?}", t.elapsed());
    a.tx.send(Command::SendText { conv: ca, text: "hello B".into(), reply_to: None, preview: None });
    b.wait(60, "A's message", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == "hello B").then_some(()));
    b.tx.send(Command::SendText { conv: cb, text: "hello A".into(), reply_to: None, preview: None });
    a.wait(60, "B's message", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == "hello A").then_some(()));
}

/// Two engines become contacts over the internet; B anchors at a relay R, then goes offline.
/// A sends a message, which R holds; B comes back, re-anchors at R, and R delivers it.
/// `seek` false: A is anchored at R too, so A's router hands the bundle to R directly by case D
/// (R's interest holds B's served tags). `seek` true: A looks for no anchors, has no link to R,
/// and finds it through the tag directory (`IH_tag`/`IH_held`).
fn offline_delivery(seek: bool, tag: &str) {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 200), None);
    let ha = behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, 11));
    let hb = behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, 12));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut r = App::start(&format!("relay{tag}"), &world, &store, hr, true, 9);
    let mut a = if seek { App::start_unanchored(&format!("a{tag}"), &world, &store, ha, 1) } else { App::start(&format!("a{tag}"), &world, &store, ha, false, 1) };
    let mut b = App::start(&format!("b{tag}"), &world, &store, hb, false, 2);
    for (n, name) in [(&mut r, "R"), (&mut a, "A"), (&mut b, "B")] {
        n.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
        n.tx.send(Command::CreateAccount { display_name: name.into() });
        n.wait(60, "account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link });
    b.wait(120, "contact at B", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    let ca: ConvId = a.wait(60, "contact at A", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    // B anchored at R, with its tags registered
    b.wait(120, "B registered at an anchor", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:")).then_some(()));
    // the address key sets and manifests settle, then B goes offline
    std::thread::sleep(Duration::from_secs(10));
    let saved = b.stop();
    std::thread::sleep(Duration::from_secs(2));
    a.tx.send(Command::SendText { conv: ca, text: "while you were away".into(), reply_to: None, preview: None });
    if seek {
        a.wait(90, "A found B's anchor in the tag directory", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("TagPeers { found: 1") || stage.starts_with("TagPeers { found: 2")).then_some(()));
    }
    std::thread::sleep(Duration::from_secs(8));
    let mut b = App::reopen(saved);
    let t = Instant::now();
    b.wait(150, "the held message", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == "while you were away").then_some(()));
    eprintln!("[{tag}] the held message reached B {:?} after it came back", t.elapsed());
    b.keep = false;
}

#[test]
fn an_anchor_holds_a_message_for_an_offline_client() {
    offline_delivery(false, "direct");
}

#[test]
fn a_sender_finds_the_anchor_through_the_tag_directory() {
    offline_delivery(true, "seek");
}

/// Three engines: a relay R, and A and B behind port-restricted NATs, all started with accounts.
fn trio(tag: &str) -> (World, App, App, App) {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 200), None);
    let ha = behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, 11));
    let hb = behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, 12));
    let mut r = App::start(&format!("relay{tag}"), &world, &store, hr, true, 9);
    let mut a = App::start(&format!("a{tag}"), &world, &store, ha, false, 1);
    let mut b = App::start(&format!("b{tag}"), &world, &store, hb, false, 2);
    for (n, name) in [(&mut r, "R"), (&mut a, "A"), (&mut b, "B")] {
        n.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
        n.tx.send(Command::CreateAccount { display_name: name.into() });
        n.wait(60, "account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }
    (world, r, a, b)
}

/// §6.2: A creates a reusable invite (no knock), caches its bundle at its anchor R, and goes
/// offline. B opens the link: it fetches the bundle from R and its request is held there for A.
/// A comes back, accepts, and they become contacts and chat.
#[test]
fn a_reusable_invite_works_while_the_inviter_is_offline() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let (_w, _r, mut a, mut b) = trio("reuse");
    a.wait(120, "A registered at an anchor", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:")).then_some(()));
    a.tx.send(Command::CreateInvite { reusable: true });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    a.wait(60, "the anchor cached the bundle", |e| matches!(e, Event::NetStage { stage } if stage == "InviteCached").then_some(()));
    std::thread::sleep(Duration::from_secs(3));
    let saved = a.stop();
    let t = Instant::now();
    b.tx.send(Command::OpenInvite { link });
    b.wait(90, "the bundle from the anchor", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("InviteBundle(")).then_some(()));
    eprintln!("[reuse] B fetched the bundle from A's anchor after {:?}", t.elapsed());
    std::thread::sleep(Duration::from_secs(10));
    let mut a = App::reopen(saved);
    let t = Instant::now();
    let req = a.wait(150, "the held request", |e| if let Event::ContactRequest { id, .. } = e { Some(*id) } else { None });
    eprintln!("[reuse] the held request reached A {:?} after it came back", t.elapsed());
    a.tx.send(Command::AnswerRequest { id: req, accept: true });
    let cb: ConvId = b.wait(120, "contact at B", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    let ca: ConvId = a.wait(60, "contact at A", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    eprintln!("[reuse] contact {:?} after A came back", t.elapsed());
    b.tx.send(Command::SendText { conv: cb, text: "hi via a reusable invite".into(), reply_to: None, preview: None });
    a.wait(60, "B's message", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == "hi via a reusable invite").then_some(()));
    let _ = ca;
    a.keep = false;
}

/// §6.2 revocation: once A revokes the invite, its anchor drops the bundle and B cannot fetch it.
#[test]
fn a_revoked_invite_is_dropped_at_the_anchor() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let (_w, _r, mut a, mut b) = trio("revoke");
    a.wait(120, "A registered at an anchor", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:")).then_some(()));
    a.tx.send(Command::CreateInvite { reusable: true });
    let (id, link) = a.wait(30, "invite", |e| if let Event::InviteCreated { id, link } = e { Some((*id, link.clone())) } else { None });
    a.wait(60, "the anchor cached the bundle", |e| matches!(e, Event::NetStage { stage } if stage == "InviteCached").then_some(()));
    a.tx.send(Command::RevokeInvite { id });
    std::thread::sleep(Duration::from_secs(5));
    let _saved = a.stop();
    b.tx.send(Command::OpenInvite { link });
    let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| b.wait(40, "a bundle", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("InviteBundle(")).then_some(()))));
    assert!(got.is_err(), "B fetched the bundle of a revoked invite");
}
