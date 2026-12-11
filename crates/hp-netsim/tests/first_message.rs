//! M4 §15.21, first messages written during a join, and the race found by the friend's AI (issue
//! #1, 2026-12-09): the invite bundle can open through the router about 0.1 s after `OpenInvite`
//! (the joiner already carries its fragments), so `SendText` can come before or after the join's
//! state advanced. Either way, every first message must reach the inviter: none may wait forever
//! in `join_queue` or be dropped.
//!
//! The harness is a copy of `acceptance.rs`'s (test files cannot share code without a common
//! module).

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
    fn start(name: &str, world: &World, store: &SimDhtStore, host: HostId, relay: bool, seed: u64) -> Self {
        let dir = std::env::temp_dir().join(format!("hp-first-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = Config::new(dir.clone());
        cfg.discovery = false;
        cfg.bind = std::net::IpAddr::V4(Ipv4Addr::LOCALHOST);
        cfg.label = name.to_string();
        cfg.lan = Some(Vec::new());
        cfg.rotation = Duration::from_secs(3600);
        cfg.internet = Some(InternetConfig { relay, pow_bits: Some(4), ..Default::default() });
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

/// A contact request's fragments (M4c D7: 24; 13 before M4c).
const REQUEST_FRAGMENTS: u32 = hp_wire::consts::CONTACT_REQUEST_LEN.div_ceil(hp_wire::consts::FRAGMENT_DATA_LEN) as u32;

/// B's request is built: its 24 fragments are in the outbox, so the bundle has opened and the
/// join's state has advanced past "waiting for the bundle".
fn request_built(b: &mut App, secs: u64) {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        b.log.retain(|e| !matches!(e, Event::Stats { .. }));
        b.tx.send(Command::Stats);
        let n = b.wait(10, "stats", |e| if let Event::Stats { outbox, .. } = e { Some(*outbox) } else { None });
        if n >= REQUEST_FRAGMENTS {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("timeout waiting for B's request");
}

fn got(text: &'static str) -> impl FnMut(&Event) -> Option<()> {
    move |e| matches!(e, Event::MessageReceived { item, .. } if item.text == text).then_some(())
}

/// One message written as soon as the join starts (the bundle may or may not have opened yet),
/// one written only after the request is built (the bundle has opened through whichever path, and
/// the join's state has advanced). Both arrive at the inviter, and nothing errs at the joiner.
fn first_messages(tag: &str, reusable: bool) {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let h1 = world.add_host(Ipv4Addr::new(203, 0, 113, 211), None);
    let ha = behind(&world, Ipv4Addr::new(192, 0, 2, 31));
    let hb = behind(&world, Ipv4Addr::new(192, 0, 2, 32));
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let _g = rt.enter();
    let mut r1 = App::start(&format!("r1-{tag}"), &world, &store, h1, true, 41);
    let mut a = App::start(&format!("a-{tag}"), &world, &store, ha, false, 42);
    let mut b = App::start(&format!("b-{tag}"), &world, &store, hb, false, 43);
    r1.account("R1");
    a.account("A");
    b.account("B");
    let registered = |e: &Event| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:")).then_some(());
    a.wait(120, "A registered at R1", registered);
    b.wait(120, "B registered at R1", registered);
    a.tx.send(Command::CreateInvite { reusable });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    a.wait(60, "the anchor cached A's bundle", |e| matches!(e, Event::NetStage { stage } if stage == "InviteCached").then_some(()));
    b.tx.send(Command::OpenInvite { link });
    let conv: ConvId = b.wait(30, "JoinStarted", |e| if let Event::JoinStarted { conv } = e { Some(*conv) } else { None });
    b.tx.send(Command::SendText { conv, text: "early first message".into(), reply_to: None, preview: None });
    request_built(&mut b, 90);
    // the join has advanced: a message written now must not be dropped or left queued
    b.tx.send(Command::SendText { conv, text: "late first message".into(), reply_to: None, preview: None });
    if reusable {
        let req = a.wait(120, "B's request at A", |e| if let Event::ContactRequest { id, .. } = e { Some(*id) } else { None });
        a.tx.send(Command::AnswerRequest { id: req, accept: true });
    }
    a.wait(120, "the early first message at A", got("early first message"));
    a.wait(120, "the late first message at A", got("late first message"));
    let errors: Vec<String> = b.log.iter().filter_map(|e| if let Event::Error { detail, .. } = e { Some(detail.clone()) } else { None }).collect();
    assert!(errors.is_empty(), "B reported errors: {errors:?}");
    drop(r1);
}

#[test]
fn first_messages_before_and_after_the_bundle_opens_reach_the_inviter_reusable() {
    first_messages("fmr", true);
}

#[test]
fn first_messages_before_and_after_the_bundle_opens_reach_the_inviter_single_use() {
    first_messages("fms", false);
}
