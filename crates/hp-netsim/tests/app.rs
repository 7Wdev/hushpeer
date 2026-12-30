//! Full `hp-node` engines on the simulated internet (C3's test vehicle). Each engine has its own
//! runtime and real time; only its internet node is simulated (`SimNetFactory`). No LAN
//! discovery, no peers: every link is an internet link.

use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hp_crypto::test_rng::TestRng;
use hp_node::api::{Command, ConvId, Event};
use hp_node::power::{Clock, SimulatedPower, SystemClock};
use hp_node::{start, CommandSender, Config, EventReceiver, InternetConfig, Platform, SimCpu};
use hp_netsim::dht::{DhtTiming, OpTime};
use hp_netsim::{Access, Filtering, HostId, Mapping, NatCfg, PathModel, SimDht, SimDhtStore, SimNetFactory, SimNode, World};
use hp_platform::{DefaultLanInterfaces, InMemoryVault, NoAuth};
use hp_identity::backup::RecoveryKeys;
use hp_store::Store;
use hp_wire::backup::BackupPiece;

#[path = "app/restore_speed.rs"]
mod restore_speed;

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
    clock: Arc<dyn Clock>,
    /// The old-phone model, if any (`old_phone`, or `start_on`).
    cpu: Option<SimCpu>,
}

/// The system clock plus an offset the test can move forward (the engine's injected clock; the
/// simulated network and the runtime keep real time).
pub struct OffsetClock(pub std::sync::atomic::AtomicU64);

impl Clock for OffsetClock {
    fn now_ms(&self) -> u64 {
        SystemClock.now_ms() + self.0.load(std::sync::atomic::Ordering::Relaxed)
    }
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
    clock: Arc<dyn Clock>,
    cpu: Option<SimCpu>,
}

/// An empty place for the store of a new app, its own also when two tests that run side by side give
/// their apps the same name. (Two did: each deleted the other's store, and one of them failed.)
fn fresh_dir(name: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("hp-netsim-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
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
        let dir = fresh_dir(name);
        Self::open(name, world, store, host, relay, false, seed, dir, Arc::new(SystemClock), old_phone(name))
    }

    /// As `start`, on a phone modelled by `cpu` (whatever `HP_SIM_OLD_PHONE` says).
    pub fn start_on(name: &str, world: &World, store: &SimDhtStore, host: HostId, seed: u64, cpu: SimCpu) -> Self {
        let dir = fresh_dir(name);
        Self::open(name, world, store, host, false, false, seed, dir, Arc::new(SystemClock), Some(cpu))
    }

    /// As `start`, with the engine's clock given (M4 §6.3: a clock the test moves forward).
    pub fn start_with_clock(name: &str, world: &World, store: &SimDhtStore, host: HostId, seed: u64, clock: Arc<dyn Clock>) -> Self {
        let dir = fresh_dir(name);
        Self::open(name, world, store, host, false, false, seed, dir, clock, old_phone(name))
    }

    /// As `start_with_clock`, relay or not (M5a §9.2 M1, M2: one clock that every engine shares
    /// and the test moves forward).
    pub fn start_clocked(name: &str, world: &World, store: &SimDhtStore, host: HostId, relay: bool, seed: u64, clock: Arc<dyn Clock>) -> Self {
        let dir = fresh_dir(name);
        Self::open(name, world, store, host, relay, false, seed, dir, clock, old_phone(name))
    }

    /// As `start`, for a node that looks for no anchors (tests of the tag directory).
    pub fn start_unanchored(name: &str, world: &World, store: &SimDhtStore, host: HostId, seed: u64) -> Self {
        let dir = fresh_dir(name);
        Self::open(name, world, store, host, false, true, seed, dir, Arc::new(SystemClock), old_phone(name))
    }

    /// Stops the engine, keeping its store for `reopen` (the device goes offline).
    pub fn stop(mut self) -> Stopped {
        self.keep = true;
        self.tx.send(Command::Shutdown);
        self.wait(30, "stopped", |e| matches!(e, Event::Stopped).then_some(()));
        Stopped { name: self.name.clone(), world: self.world.clone(), store: self.store.clone(), host: self.host, relay: self.relay, seed: self.seed, dir: self.dir.clone(), no_anchors: self.no_anchors, clock: self.clock.clone(), cpu: self.cpu }
    }

    /// Starts a stopped engine again on its store (the device comes back).
    pub fn reopen(s: Stopped) -> Self {
        Self::open(&s.name, &s.world, &s.store, s.host, s.relay, s.no_anchors, s.seed, s.dir, s.clock, s.cpu)
    }

    #[allow(clippy::too_many_arguments)]
    fn open(name: &str, world: &World, store: &SimDhtStore, host: HostId, relay: bool, no_anchors: bool, seed: u64, dir: PathBuf, clock: Arc<dyn Clock>, cpu: Option<SimCpu>) -> Self {
        let mut cfg = Config::new(dir.clone());
        cfg.discovery = false;
        cfg.bind = std::net::IpAddr::V4(Ipv4Addr::LOCALHOST);
        cfg.label = name.to_string();
        cfg.lan = Some(Vec::new());
        cfg.rotation = Duration::from_secs(3600);
        cfg.internet = Some(InternetConfig { relay, pow_bits: Some(4), no_anchors, ..Default::default() });
        if let Some(c) = cpu {
            cfg.mobile = true;
            cfg.sim_cpu = Some(c);
        }
        let mut r = TestRng::seeded(seed);
        let plat = Platform {
            vault: Box::new(InMemoryVault::new(&mut r)),
            auth: Box::new(NoAuth),
            power: Arc::new(SimulatedPower::full()),
            lan_interfaces: Box::new(DefaultLanInterfaces),
            clock: clock.clone(),
            rng: Box::new(hp_link::rng::OsRng),
            net: Arc::new(hp_node::preview::OsNet),
            internet: Arc::new(SimNetFactory { world: world.clone(), store: store.clone(), host, v6: None }),
        };
        let (tx, rx) = start(cfg, plat).expect("engine");
        tx.send(Command::Foreground(true));
        Self { tx, rx, log: Vec::new(), dir, world: world.clone(), store: store.clone(), host, relay, seed, name: name.to_string(), keep: false, no_anchors, clock, cpu }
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

/// A contact request's fragments: 25 (M1b §6.4).
const REQUEST_FRAGMENTS: u32 = hp_wire::consts::fragment_count(hp_wire::consts::CONTACT_REQUEST_LEN).unwrap() as u32;

/// B's contact request is built (its fragments in the outbox), whichever way the invite bundle
/// came: fetched from the anchor (`InviteBundle`) or delivered by the router from fragments this
/// device already carried (M4 §15.19, the held-bundle fix). Panics after `secs`.
fn request_built(b: &mut App, secs: u64, what: &str) {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        b.log.retain(|e| !matches!(e, Event::Stats { .. }));
        b.tx.send(Command::Stats);
        let n = b.wait(10, "stats", |e| if let Event::Stats { outbox, .. } = e { Some(*outbox) } else { None });
        if n >= REQUEST_FRAGMENTS {
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    panic!("timeout waiting for {what}");
}

pub fn behind(world: &World, m: Mapping, f: Filtering, public: Ipv4Addr) -> HostId {
    let nat = world.add_nat(NatCfg::new(m, f), public, None);
    world.add_host(Ipv4Addr::new(10, 0, 0, 2), Some(nat))
}

/// The NAT of a latency test's side (M4 spec §15.26, §15.29): side `a` is the inviter, or the
/// contact that stays; side `b` the joiner, or the one that restarts. `HP_SIM_INVITER_NAT` (side
/// `a`) and `HP_SIM_JOINER_NAT` (side `b`): `open` (a full cone, as through a port mapping),
/// `symmetric` (address-and-port-dependent mapping and filtering, as many carriers' NATs), or
/// unset: a port-restricted cone.
fn nat_of(side: &str) -> (Mapping, Filtering) {
    let var = if side == "a" { "HP_SIM_INVITER_NAT" } else { "HP_SIM_JOINER_NAT" };
    match std::env::var(var).as_deref() {
        Ok("open") => (Mapping::EndpointIndependent, Filtering::EndpointIndependent),
        Ok("symmetric") => (Mapping::AddressPortDependent, Filtering::AddressPortDependent),
        _ => (Mapping::EndpointIndependent, Filtering::AddressPortDependent),
    }
}

/// `HP_SIM_ACCESS` (M4 spec §15.29): the access links of a latency test's sides, `PROFILE` for
/// both or `a=PROFILE,b=PROFILE` (`wifi`, `lte`, `lte-weak`); a side not named has none. Relays
/// never have one (a server in a data centre).
fn access_of(side: &str) -> Option<Access> {
    let v = std::env::var("HP_SIM_ACCESS").ok()?;
    if !v.contains('=') {
        return Access::named(v.trim());
    }
    v.split(',').find_map(|kv| {
        let (k, p) = kv.split_once('=')?;
        if k.trim() == side { Access::named(p.trim()) } else { None }
    })
}

/// A latency test's side `side` behind its NAT (`nat_of`) with its access link (`access_of`).
fn side_host(world: &World, side: &str, public: Ipv4Addr) -> HostId {
    let (m, f) = nat_of(side);
    let h = behind(world, m, f, public);
    world.set_access(h, access_of(side));
    h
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
    // M5a §6.3: both have made the same secret of that request, for a restore's push
    let secret = |n: &mut App| n.until_store(60, "the shared secret", |s| hp_identity::beacon_store::reintro_secrets(s).ok()?.first().map(|(_, k)| *k.expose_secret()));
    assert_eq!(secret(&mut a), secret(&mut b));
}

/// Two engines become contacts over the internet; B anchors at a relay R, then goes offline.
/// A sends a message, which R holds; B comes back, re-anchors at R, and R delivers it.
/// `seek` false: A is anchored at R too, so A's router hands the bundle to R directly by case D
/// (R's interest holds B's served tags). `seek` true: A looks for no anchors, knows no way to B
/// or R when it sends, and finds R through the tag directory (`IH_tag`/`IH_held`). A link going
/// down starts A's race for B at once, and its tier 5 reaches R through the anchor list of B's
/// presence record, so R would take the bundle by case D without the directory: B is away long
/// enough for its presence record to lapse, and A restarts after that (it keeps no address or
/// anchor of B; M4 latency pass, stand-in 2026-12-03, provisional for orch: before the pass, A
/// never noticed the first contact's link going down, so it never re-dialed B and the directory
/// was its only way).
///
/// `dht`: the DHT's times once A sends; before, the answers come at once. Returns how long it took from
/// sending until A knew B's anchor (`seek`).
fn offline_delivery(seek: bool, tag: &str, dht: Option<DhtTiming>) -> Option<Duration> {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    if let Some(t) = dht {
        store.timed(t);
        store.at_once(true);
    }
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
    if seek {
        // hours pass: B's presence record lapses; A restarts
        let sa = a.stop();
        store.lapse_items();
        a = App::reopen(sa);
        a.wait(60, "A's account after the restart", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }
    store.at_once(false);
    let sent = Instant::now();
    a.tx.send(Command::SendText { conv: ca, text: "while you were away".into(), reply_to: None, preview: None });
    let found = seek.then(|| {
        a.wait(90, "A found B's anchor in the tag directory", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("TagPeers { found: 1") || stage.starts_with("TagPeers { found: 2")).then_some(()));
        sent.elapsed()
    });
    eprintln!("[{tag}] A knew B's anchor {found:?} after it sent");
    std::thread::sleep(Duration::from_secs(8));
    let mut b = App::reopen(saved);
    let t = Instant::now();
    b.wait(150, "the held message", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == "while you were away").then_some(()));
    eprintln!("[{tag}] the held message reached B {:?} after it came back", t.elapsed());
    b.keep = false;
    found
}

#[test]
fn an_anchor_holds_a_message_for_an_offline_client() {
    offline_delivery(false, "direct", None);
}

#[test]
fn a_sender_finds_the_anchor_through_the_tag_directory() {
    offline_delivery(true, "seek", None);
}

/// As above on a DHT whose lookups end late (always as late as 5 % of the real ones do). The anchor is dialed at
/// the lookup's first answer: within 5 s of sending, of which up to 2 s are the engine's round of questions. Until
/// 2026-12-30 it was dialed only when both lookups had ended, here 18.5 s later at the earliest.
#[test]
fn a_sender_dials_the_anchor_at_the_first_answer() {
    let end = |ms| OpTime { median_ms: ms, p95_ms: ms, tail_pct: 0.0, tail_ms: 0.0 };
    let slow = DhtTiming { end_found: end(DhtTiming::REAL.end_found.p95_ms), end_empty: end(DhtTiming::REAL.end_empty.p95_ms), miss_pct: 0.0, ..DhtTiming::REAL };
    let took = offline_delivery(true, "seekslow", Some(slow)).expect("sought");
    assert!(took <= Duration::from_secs(5), "after {took:?}");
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
    request_built(&mut b, 90, "B's request (the bundle from the anchor, or carried)");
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

/// §6.2, single-use: no relay anywhere. A creates an invite, publishes its bundle on the DHT and
/// goes offline. B opens the link and fetches the bundle from the DHT items; A comes back, the
/// invite knock links them, and they become contacts.
#[test]
fn a_single_use_bundle_is_fetched_from_the_dht_while_the_inviter_is_offline() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let ha = behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, 11));
    let hb = behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, 12));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut a = App::start("adht", &world, &store, ha, false, 1);
    let mut b = App::start("bdht", &world, &store, hb, false, 2);
    for (n, name) in [(&mut a, "A"), (&mut b, "B")] {
        n.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
        n.tx.send(Command::CreateAccount { display_name: name.into() });
        n.wait(60, "account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    std::thread::sleep(Duration::from_secs(5));
    let saved = a.stop();
    let t = Instant::now();
    b.tx.send(Command::OpenInvite { link });
    b.wait(60, "the bundle from the DHT", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("InviteBundle(")).then_some(()));
    eprintln!("[dht] B fetched the bundle from the DHT after {:?}", t.elapsed());
    let mut a = App::reopen(saved);
    let t = Instant::now();
    b.wait(120, "contact at B", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    a.wait(60, "contact at A", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    eprintln!("[dht] contact {:?} after A came back", t.elapsed());
    a.keep = false;
}

/// §9.2 item 4, the tap: A is publicly reachable (a relay) and creates a reusable invite. By the
/// address-privacy rule it caches the bundle on another relay R2, registers the invite tag there,
/// and shows the tag in its interest filter only to R2. B, behind a NAT, opens the link.
/// B also uses A as one of its two anchors (A is a public relay, found in the relay swarm before
/// the link was opened): that link's datagrams are allowed. Until A accepts:
/// - no datagram from A's address reaches B other than on that anchor link (same source address);
/// - no DHT answer B gets, other than the relay swarm's, contains A's address;
/// - B gets no punch request;
/// - B's request reaches A, and no bundle for A arrives over A's link to B: all come through A's
///   anchor R2 (`own_off_anchor` = 0; the router side is `private_tags_are_shown_only_on_their_links`).
#[test]
fn a_reusable_link_requester_never_sees_the_inviters_address_before_acceptance() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let a_ip = Ipv4Addr::new(203, 0, 113, 11);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 200), None);
    let ha = world.add_host(a_ip, None);
    let hb = behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, 12));
    world.tap(hb);
    store.tap(hb);
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut r = App::start("relaytap", &world, &store, hr, true, 9);
    let mut a = App::start("atap", &world, &store, ha, true, 1);
    let mut b = App::start("btap", &world, &store, hb, false, 2);
    for (n, name) in [(&mut r, "R2"), (&mut a, "A"), (&mut b, "B")] {
        n.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
        n.tx.send(Command::CreateAccount { display_name: name.into() });
        n.wait(60, "account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }
    a.tx.send(Command::CreateInvite { reusable: true });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    a.wait(120, "the relay inviter cached its bundle on another relay", |e| matches!(e, Event::NetStage { stage } if stage == "InviteCached").then_some(()));
    b.wait(120, "B anchored", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:")).then_some(()));
    std::thread::sleep(Duration::from_secs(3));
    let before: std::collections::BTreeSet<std::net::SocketAddrV4> = world.tapped().into_iter().filter(|s| *s.ip() == a_ip).collect();
    let (n_dg, n_dht) = (world.tapped().len(), store.tapped().len());
    let t = Instant::now();
    b.tx.send(Command::OpenInvite { link });
    request_built(&mut b, 90, "B's request (the bundle in hand)");
    let req = a.wait(120, "B's request", |e| if let Event::ContactRequest { id, .. } = e { Some(*id) } else { None });
    eprintln!("[tap] B's request reached A after {:?}", t.elapsed());
    let dg: Vec<_> = world.tapped().into_iter().skip(n_dg).collect();
    let dh: Vec<_> = store.tapped().into_iter().skip(n_dht).collect();
    let day = hp_net::relay::day_of(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0));
    let swarm = [hp_net::relay::swarm_infohash(day), hp_net::relay::swarm_infohash(day.saturating_sub(1))];
    let from_a: Vec<_> = dg.iter().filter(|s| *s.ip() == a_ip).collect();
    let dht_a: Vec<_> = dh.iter().filter(|(ih, s)| *s.ip() == a_ip && !swarm.contains(ih)).collect();
    let punched = b.log.iter().any(|e| matches!(e, Event::NetStage { stage } if stage.starts_with("PunchedOnRequest")));
    eprintln!("[tap] after opening: {} datagrams ({} from A, on B's anchor link to it: {}), {} DHT answers ({} of A outside the relay swarm)", dg.len(), from_a.len(), from_a.iter().all(|s| before.contains(s)), dh.len(), dht_a.len());
    assert!(!dg.is_empty(), "the tap recorded traffic");
    assert!(from_a.iter().all(|s| before.contains(s)), "a datagram from a new address of A reached B before acceptance");
    assert!(dht_a.is_empty(), "the DHT gave B A's address under an invite lookup");
    assert!(!punched, "B was asked to punch before acceptance");
    a.tx.send(Command::Stats);
    let off = a.wait(10, "A's stats", |e| if let Event::Stats { own_off_anchor, .. } = e { Some(*own_off_anchor) } else { None });
    eprintln!("[tap] bundles for A that arrived outside its anchor link before acceptance: {off}");
    assert_eq!(off, 0, "B's request reached A over B's direct link to A");
    a.tx.send(Command::AnswerRequest { id: req, accept: true });
    b.wait(120, "contact at B", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    eprintln!("[tap] contact {:?} after B opened the link", t.elapsed());
}

/// §9.2 item 4 from the other side: X has A's reusable link and opens nothing. The link's tag gives
/// `IH_held`, the key under which a device looks every minute for whoever holds something for it.
/// X announces itself there. A must not come to X, or everybody with a public link learns A's
/// address, and when A is on, without a request that A could see.
#[test]
fn whoever_has_a_reusable_link_cannot_make_the_inviter_come() {
    use hp_net::dht::DhtApi;
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 200), None);
    let hx = world.add_host(Ipv4Addr::new(203, 0, 113, 66), None);
    let a_ip = Ipv4Addr::new(192, 0, 2, 31);
    let ha = behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, a_ip);
    world.tap(hx);
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    // the tap sees only what a socket gets: control
    let at_x = std::net::SocketAddrV4::new(Ipv4Addr::new(203, 0, 113, 66), 4_433);
    let _x = world.bind(hx, at_x.port());
    world.send(hr, 9, at_x, vec![0]);
    assert_eq!(world.tapped().len(), 1, "control: the tap sees what comes to X");
    let mut r = App::start("callr", &world, &store, hr, true, 9);
    let mut a = App::start("calla", &world, &store, ha, false, 1);
    for (n, name) in [(&mut r, "R"), (&mut a, "A")] {
        n.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
        n.tx.send(Command::CreateAccount { display_name: name.into() });
        n.wait(60, "account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }
    a.tx.send(Command::CreateInvite { reusable: true });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    a.wait(120, "the bundle cached at R", |e| matches!(e, Event::NetStage { stage } if stage == "InviteCached").then_some(()));
    let seed = *hp_wire::invite::Invite::from_link(&link).unwrap().seed.expose_secret();
    let tag = hp_crypto::invite_tag(&hp_crypto::SecretBytes::from_array(seed));
    let x = hp_netsim::SimDht::new(&world, hx, at_x.port(), &store);
    rt.block_on(x.announce(hp_net::tagdir::held_infohash(&tag), Some(at_x.port()))).unwrap();
    let t = Instant::now();
    let came = || world.tapped().iter().any(|s| *s.ip() == a_ip);
    // the device looks once a minute (`COLLECT_EVERY`)
    while t.elapsed() < Duration::from_secs(70) && !came() {
        std::thread::sleep(Duration::from_millis(200));
    }
    eprintln!("[call] A came to X: {} after {:?}", came(), t.elapsed());
    assert!(!came(), "whoever has the link made the inviter come to it, and so learned its address");
}

/// M4 §6.4: A has two contacts, B and C, and blocks B. A reports the block, its address key set
/// rotates and goes to C; A and C keep talking both ways; a message B sends to A afterwards is
/// never shown at A.
/// Not covered here (real time): the end of the old set's listening period (`AKS_OLD_LISTEN`
/// epochs) and the lapse of A's presence under the old `addr_key`.
#[test]
fn a_block_rotates_the_keys_and_cuts_the_blocked_account_off() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let ha = behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, 21));
    let hb = behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, 22));
    let hc = behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, 23));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut a = App::start("blk-a", &world, &store, ha, false, 1);
    let mut b = App::start("blk-b", &world, &store, hb, false, 2);
    let mut c = App::start("blk-c", &world, &store, hc, false, 3);
    for (n, name) in [(&mut a, "A"), (&mut b, "B"), (&mut c, "C")] {
        n.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
        n.tx.send(Command::CreateAccount { display_name: name.into() });
        n.wait(60, "account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }
    let mut convs = Vec::new();
    for (peer, name) in [(&mut b, "B"), (&mut c, "C")] {
        a.tx.send(Command::CreateInvite { reusable: false });
        let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
        a.log.clear();
        peer.tx.send(Command::OpenInvite { link });
        let at_peer: ConvId = peer.wait(120, "contact at the peer", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
        let at_a: ConvId = a.wait(60, "contact at A", |e| if let Event::ContactAdded { conv, display_name } = e { (display_name == name).then_some(*conv) } else { None });
        convs.push((at_a, at_peer));
    }
    let ((ab, ba), (ac, ca)) = (convs[0], convs[1]);
    a.tx.send(Command::SendText { conv: ac, text: "before".into(), reply_to: None, preview: None });
    c.wait(60, "A's first message", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == "before").then_some(()));
    let t = Instant::now();
    a.tx.send(Command::Block { conv: ab });
    a.wait(10, "the block", |e| matches!(e, Event::Blocked { conv, blocked: true } if *conv == ab).then_some(()));
    eprintln!("[block] blocked after {:?}", t.elapsed());
    // the remaining contact gets the new set and keeps talking both ways
    a.tx.send(Command::SendText { conv: ac, text: "after".into(), reply_to: None, preview: None });
    c.wait(60, "A's message after the block", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == "after").then_some(()));
    c.tx.send(Command::SendText { conv: ca, text: "from C".into(), reply_to: None, preview: None });
    b.tx.send(Command::SendText { conv: ba, text: "from B".into(), reply_to: None, preview: None });
    a.wait(60, "C's message after the block", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == "from C").then_some(()));
    std::thread::sleep(Duration::from_secs(20));
    let shown = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| a.wait(1, "B's message", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == "from B").then_some(()))));
    assert!(shown.is_err(), "a message from the blocked account was shown");
    eprintln!("[block] C still talks to A after {:?}; B's message was not shown", t.elapsed());
}

/// The `built` count of `n`'s stats (bundles built so far).
fn built(n: &mut App) -> u64 {
    n.log.retain(|e| !matches!(e, Event::Stats { .. }));
    n.tx.send(Command::Stats);
    n.wait(10, "stats", |e| if let Event::Stats { built, .. } = e { Some(*built) } else { None })
}

/// M4 §6.3, the requester's re-send schedule (HLD §5.3 item 4): A caches a reusable invite at its
/// anchor R and goes offline. B opens the link and sends its request, which R holds for A; no
/// fragment is acknowledged. Nothing is re-sent before `REQUEST_RETRY_ESCALATE`; once B's clock
/// has passed it, B rebuilds the request with `w + 1` and sends its fragments again. A comes back
/// and gets one request.
#[test]
fn an_unacknowledged_request_is_sent_again_with_more_work_after_6_hours() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 201), None);
    let ha = behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, 31));
    let hb = behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, 32));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let clock = Arc::new(OffsetClock(std::sync::atomic::AtomicU64::new(0)));
    let mut r = App::start("rs-relay", &world, &store, hr, true, 9);
    let mut a = App::start("rs-a", &world, &store, ha, false, 1);
    let mut b = App::start_with_clock("rs-b", &world, &store, hb, 2, clock.clone());
    for (n, name) in [(&mut r, "R"), (&mut a, "A"), (&mut b, "B")] {
        n.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
        n.tx.send(Command::CreateAccount { display_name: name.into() });
        n.wait(60, "account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }
    a.wait(120, "A registered at an anchor", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:")).then_some(()));
    a.tx.send(Command::CreateInvite { reusable: true });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    a.wait(60, "the anchor cached the bundle", |e| matches!(e, Event::NetStage { stage } if stage == "InviteCached").then_some(()));
    let saved = a.stop();
    let before = built(&mut b);
    b.tx.send(Command::OpenInvite { link });
    b.wait(60, "the bundle from the anchor", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("InviteBundle(")).then_some(()));
    // the first send: its fragments are built
    let t = Instant::now();
    let mut first = before;
    let rf = u64::from(REQUEST_FRAGMENTS);
    while t.elapsed() < Duration::from_secs(60) && first < before + rf {
        std::thread::sleep(Duration::from_secs(1));
        first = built(&mut b);
    }
    // all of them, so that none that is still on its way looks like one sent again
    assert_eq!(first, before + rf, "the request was built, and nothing else: {before} -> {first}");
    // within 6 h nothing is re-sent (the check runs every minute)
    std::thread::sleep(Duration::from_secs(70));
    let still = built(&mut b);
    assert_eq!(still, first, "nothing re-sent before REQUEST_RETRY_ESCALATE");
    // B's clock passes 6 h: the request is rebuilt with w + 1 and sent again
    clock.0.store(hp_wire::consts::REQUEST_RETRY_ESCALATE.as_millis() as u64 + 120_000, std::sync::atomic::Ordering::Relaxed);
    let t = Instant::now();
    let mut again = still;
    while t.elapsed() < Duration::from_secs(120) && again < still + rf {
        std::thread::sleep(Duration::from_secs(1));
        again = built(&mut b);
    }
    eprintln!("[resend] re-sent after the clock jump in {:?}: built {still} -> {again}", t.elapsed());
    assert!(again >= still + rf, "the request was sent again: {still} -> {again}");
    // A comes back and gets the request (once)
    let mut a = App::reopen(saved);
    a.wait(120, "the request at A", |e| matches!(e, Event::ContactRequest { .. }).then_some(()));
    std::thread::sleep(Duration::from_secs(10));
    let n = a.log.iter().filter(|e| matches!(e, Event::ContactRequest { .. })).count();
    assert_eq!(n, 1, "one request at A, the re-sent one replacing the first");
}

/// M4 §6.6 and HLD §16 M4 "the block survives phrase recovery": A (anchored at R) and B are
/// contacts; A blocks B, and its account-state backup, sealed on this week's recovery tag, is
/// parked at R with the long hold. A's device is lost. The account is restored from its 24 words
/// on a new device A2, which looks up the recent weeks' recovery tags, fetches the backup from R
/// and blocks B again.
#[test]
fn a_block_survives_phrase_recovery_through_the_backup_at_the_anchor() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 202), None);
    let ha = behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, 41));
    let hb = behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, 42));
    let ha2 = behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, 43));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut r = App::start("bk-relay", &world, &store, hr, true, 9);
    let mut a = App::start("bk-a", &world, &store, ha, false, 1);
    let mut b = App::start("bk-b", &world, &store, hb, false, 2);
    for (n, name) in [(&mut r, "R"), (&mut a, "A"), (&mut b, "B")] {
        n.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
        n.tx.send(Command::CreateAccount { display_name: name.into() });
        n.wait(60, "account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }
    a.wait(120, "A registered at an anchor", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:")).then_some(()));
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link });
    b.wait(120, "contact at B", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    let ab: ConvId = a.wait(60, "contact at A", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    a.tx.send(Command::ShowPhrase { auth: hp_node::api::Secret::new("any".into()) });
    let words = a.wait(10, "the phrase", |e| if let Event::Phrase(p) = e { Some(p.clone()) } else { None });
    assert_eq!(words.word_count(), 24);
    assert_eq!(format!("{words:?}"), "Phrase(24 words)", "Debug never shows the words"); // word for word: "word" is a word of the list, too
    a.tx.send(Command::Block { conv: ab });
    a.wait(10, "the block", |e| matches!(e, Event::Blocked { blocked: true, .. }).then_some(()));
    a.log.clear();
    a.wait(60, "the backup with the block parked at the anchor", |e| matches!(e, Event::NetStage { stage } if stage == "BackupCached").then_some(()));
    // the device is lost: its data goes with it
    drop(a);
    let t = Instant::now();
    let mut a2 = App::start("bk-a2", &world, &store, ha2, false, 4);
    a2.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
    a2.tx.send(Command::RestoreAccount { words, display_name: "A".into() });
    a2.wait(60, "account restored", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    let n = a2.wait(180, "the backup restored", |e| if let Event::BackupRestored { blocked } = e { Some(*blocked) } else { None });
    eprintln!("[backup] restored on the new device after {:?}: {n} blocked", t.elapsed());
    assert_eq!(n, 1, "B is blocked again on the restored device");
}

// ------------------------------------------------------------------------------------------------
// M4 latency pass (HANDOFF "LATENCY PASS"): measurements on the simulated internet, which has no
// delay or loss model, so they show protocol round trips, timers and sequencing only. Run with
//   cargo test -p hp-netsim --release --test app latency -- --ignored --nocapture --test-threads 1

fn percentile(v: &[f64], q: f64) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    s[((s.len() as f64 - 1.0) * q).round() as usize]
}

fn report(what: &str, v: &[f64], target: &str) {
    // the conditions of the run (spec §15.14): path model, old phone and its side
    let env = |k: &str| std::env::var(k).unwrap_or_else(|_| "-".into());
    let cond = format!(
        "paths {} seed {}; old phone {} side {}; dht {}; inviter nat {}; joiner nat {}; access {}; relay {}; open after {}; dns {}; fill {}; joiner cold {}",
        env("HP_NETSIM_PATHS"),
        env("HP_NETSIM_SEED"),
        env("HP_SIM_OLD_PHONE"),
        env("HP_SIM_OLD_SIDE"),
        env("HP_NETSIM_DHT"),
        env("HP_SIM_INVITER_NAT"),
        env("HP_SIM_JOINER_NAT"),
        env("HP_SIM_ACCESS"),
        env("HP_SIM_RELAY"),
        env("HP_SIM_OPEN_AFTER_S"),
        env("HP_SIM_DNS_MS"),
        env("HP_SIM_FILL_MS"),
        env("HP_SIM_JOINER_COLD")
    );
    eprintln!("[latency] {what}: n={} p50 {:.2} s p95 {:.2} s min {:.2} max {:.2} (target {target}) [{cond}]; all: {:?}", v.len(), percentile(v, 0.5), percentile(v, 0.95), percentile(v, 0.0), percentile(v, 1.0), v.iter().map(|x| (x * 100.0).round() / 100.0).collect::<Vec<_>>());
}

/// A link to a peer came up: a successful dial or an accepted connection, with its tier.
fn linked(e: &Event) -> Option<String> {
    match e {
        Event::NetStage { stage } if (stage.starts_with("Dialed {") && stage.contains("ok: true")) || stage == "Accepted" => Some(stage.clone()),
        _ => None,
    }
}

/// The old-phone model for app `name` (M4 latency pass; spec §15.14, §15.16). `HP_SIM_OLD_PHONE` =
/// `THREADS,SLOWDOWN[,MINT_SLOWDOWN[,GPU]]` (postage threads, per-core slowdown against this
/// machine, the minting's own slowdown, `SLOWDOWN` if absent, and the tries its GPU adds to the
/// search, in millions per second, none if absent);
/// `HP_SIM_OLD_SIDE` = `a`, `b` or `both` (default `both`): the latency tests' apps named
/// `…-a…` / `…-b…`. Relays are never old phones. Such an app also takes the mobile runtime
/// (2 workers).
fn old_phone(name: &str) -> Option<SimCpu> {
    let v = std::env::var("HP_SIM_OLD_PHONE").ok()?;
    let mut it = v.split(',').map(str::trim);
    let (t, s) = (it.next()?, it.next()?);
    let slowdown: f64 = s.parse().ok()?;
    let mint_slowdown = match it.next() {
        Some(m) => m.parse().ok()?,
        None => slowdown,
    };
    // the device's GPU helper, in million tries per second (absent: none)
    let gpu_mint_rate = match it.next() {
        Some(g) => g.parse::<f64>().ok()? * 1e6,
        None => 0.0,
    };
    let c = SimCpu { mint_threads: t.parse().ok()?, slowdown, mint_slowdown, gpu_mint_rate };
    let side = std::env::var("HP_SIM_OLD_SIDE").unwrap_or_else(|_| "both".into());
    let is = |x: &str| name.contains(&format!("-{x}"));
    let hit = match side.as_str() {
        "a" => is("a"),
        "b" => is("b"),
        _ => is("a") || is("b"),
    };
    (hit && !name.contains("relay")).then_some(c)
}

/// The engine's `Up` for a link to a contact device (after any crossing hold), not just a dial.
fn contact_linked(e: &Event) -> Option<String> {
    match e {
        Event::NetStage { stage } if stage == "ContactLinked" => Some(stage.clone()),
        _ => None,
    }
}

/// Waits until each side has the other as a network contact with a link (`ContactLinked`): the
/// contact's manifest and address keys have arrived, so a side that restarts can look it up.
/// `ContactAdded` comes earlier, at the peer's acknowledgement and before the identity bundles;
/// a side restarted in between has no device of its contact to look up and waits until the
/// contact reaches it (spec §15.14). The re-link tests start from a pair past this point.
fn reachable(a: &mut App, b: &mut App) {
    a.wait(120, "A: its contact reachable", contact_linked);
    b.wait(120, "B: its contact reachable", contact_linked);
}

fn accounts(apps: &mut [&mut App], names: &[&str]) {
    for (n, name) in apps.iter_mut().zip(names) {
        n.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
        n.tx.send(Command::CreateAccount { display_name: (*name).into() });
        n.wait(60, "account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }
}

/// When the first-contact latency tests open an invite, after its creation (M4 §15.16;
/// provisional, for orch). A link is passed on by hand, so it is opened at no particular moment
/// of the inviter's knock polls, which come every `KNOCK_POLL_FAST` while the invite is open. Run
/// `i` opens it one poll period plus a fraction of a period after creation; the fractions step by
/// the golden ratio, so a few runs cover the whole period evenly. Opening it at the instant of
/// creation (before §15.16) put a slow joiner's knock just after the inviter's creation-time polls
/// in every run, and a fast joiner's before them.
/// `HP_SIM_OPEN_AFTER_S` (M4 spec §15.26) sets the base instead of one period: with the real
/// DHT's timing (`HP_NETSIM_DHT=real`), the inviter's announce and its bundle's put take 3–6 s,
/// and a link passed by hand is opened later than that.
fn invite_open_delay(i: usize) -> Duration {
    let period = hp_wire::consts::KNOCK_POLL_FAST.as_secs_f64();
    let phase = (0.5 + i as f64 * 0.618_034).fract();
    let base = std::env::var("HP_SIM_OPEN_AFTER_S").ok().and_then(|v| v.parse().ok()).unwrap_or(period);
    Duration::from_secs_f64(base + period * phase)
}

/// Target: first contact through an invite p50 ≤ 5 s, p95 ≤ 8 s; the knock p50 ≤ 3 s. A fresh
/// pair per run, both behind port-restricted cone NATs, no relay: the single-use invite's knock.
/// Times run from opening the link, which happens `invite_open_delay` after its creation.
/// `HP_SIM_INVITER_NAT=open` puts the inviter behind a full-cone NAT instead, reachable from
/// anywhere as through a router's port mapping (friend run 2, §15.26); see `nat_of` and
/// `access_of` for the other sides' NATs and access links (§15.29). `HP_SIM_RELAY=1` adds a
/// public relay, at which both anchor before the invite is created (lever 1 of §15.26: what the
/// anchors' paths do for a first contact today).
#[test]
#[ignore]
fn latency_first_contact_through_a_single_use_invite() {
    // `HP_LATENCY_RUNS`: more runs than six, for a p95 that is more than the worst run
    let runs = std::env::var("HP_LATENCY_RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(6);
    let (mut at_b, mut at_a, mut knock) = (Vec::new(), Vec::new(), Vec::new());
    let (mut reach_b, mut reach_a) = (Vec::new(), Vec::new());
    for i in 0..runs {
        let world = World::new();
        let store = SimDhtStore::new(&world);
        let ha = side_host(&world, "a", Ipv4Addr::new(192, 0, 2, 51));
        let hb = side_host(&world, "b", Ipv4Addr::new(192, 0, 2, 52));
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _g = rt.enter();
        let relay = std::env::var("HP_SIM_RELAY").is_ok_and(|v| v == "1");
        let mut r = relay.then(|| App::start(&format!("lfc-relay{i}"), &world, &store, world.add_host(Ipv4Addr::new(203, 0, 113, 211), None), true, 9));
        // `HP_SIM_JOINER_COLD=1`: the joiner starts only when the link is opened, makes its
        // account and opens the link at once, as the real friend test does (`hp-cli friend`), so
        // its DHT start-up is part of the first contact; otherwise it started with the inviter
        let cold = std::env::var("HP_SIM_JOINER_COLD").is_ok_and(|v| v == "1");
        let mut a = App::start(&format!("lfc-a{i}"), &world, &store, ha, false, 1);
        let mut b = (!cold).then(|| App::start(&format!("lfc-b{i}"), &world, &store, hb, false, 2));
        match (r.as_mut(), b.as_mut()) {
            (Some(r), Some(b)) => accounts(&mut [r, &mut a, b], &["R", "A", "B"]),
            (Some(r), None) => accounts(&mut [r, &mut a], &["R", "A"]),
            (None, Some(b)) => accounts(&mut [&mut a, b], &["A", "B"]),
            (None, None) => accounts(&mut [&mut a], &["A"]),
        }
        if relay {
            for n in std::iter::once(&mut a).chain(b.as_mut()) {
                n.wait(120, "anchored", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok: ") && !stage.starts_with("Registered { ok: 0")).then_some(()));
            }
        }
        a.tx.send(Command::CreateInvite { reusable: false });
        let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
        let opened = Instant::now() + invite_open_delay(i);
        while Instant::now() < opened {
            while a.rx.recv_timeout(Duration::from_millis(5)).is_some() {}
            if let Some(b) = b.as_mut() {
                while b.rx.recv_timeout(Duration::from_millis(5)).is_some() {}
            }
            if let Some(r) = r.as_mut() {
                while r.rx.recv_timeout(Duration::from_millis(1)).is_some() {}
            }
        }
        let mut b = b.unwrap_or_else(|| {
            let mut b = App::start(&format!("lfc-b{i}"), &world, &store, hb, false, 2);
            accounts(&mut [&mut b], &["B"]);
            b
        });
        b.log.clear();
        let t = Instant::now();
        b.tx.send(Command::OpenInvite { link });
        // both sides are read together, so each time is when that side's event arrived (waiting
        // for B first made A's time at least B's)
        let (mut k, mut cb, mut ca, mut l) = (None, None, None, String::new());
        // and when each side has the other as a network contact (`reachable`)
        let (mut rb, mut ra) = (None, None);
        let end = Instant::now() + Duration::from_secs(120);
        while Instant::now() < end && (k.is_none() || cb.is_none() || ca.is_none() || rb.is_none() || ra.is_none()) {
            while let Some(e) = b.rx.recv_timeout(Duration::from_millis(5)) {
                let now = t.elapsed().as_secs_f64();
                if k.is_none() && let Some(s) = linked(&e) {
                    (k, l) = (Some(now), s);
                }
                if cb.is_none() && matches!(e, Event::ContactAdded { .. }) {
                    cb = Some(now);
                }
                if rb.is_none() && contact_linked(&e).is_some() {
                    rb = Some(now);
                }
                b.log.push(e);
            }
            if let Some(r) = r.as_mut() {
                while r.rx.recv_timeout(Duration::from_millis(1)).is_some() {}
            }
            while let Some(e) = a.rx.recv_timeout(Duration::from_millis(5)) {
                if ca.is_none() && matches!(e, Event::ContactAdded { .. }) {
                    ca = Some(t.elapsed().as_secs_f64());
                }
                if ra.is_none() && contact_linked(&e).is_some() {
                    ra = Some(t.elapsed().as_secs_f64());
                }
                a.log.push(e);
            }
        }
        let (Some(k), Some(cb), Some(ca), Some(rb), Some(ra)) = (k, cb, ca, rb, ra) else { panic!("first contact not done in 120 s: knock {k:?}, B {cb:?}, A {ca:?}, reachable at B {rb:?}, at A {ra:?}") };
        knock.push(k);
        at_b.push(cb);
        at_a.push(ca);
        reach_b.push(rb);
        reach_a.push(ra);
        eprintln!("[latency] run {i}: link {:.2} s ({l}), contact at B {:.2} s, at A {:.2} s; reachable at B {rb:.2} s, at A {ra:.2} s", knock[i], at_b[i], at_a[i]);
    }
    report("first contact, single-use invite: first link (the knock)", &knock, "knock p50 ≤ 3 s");
    report("first contact, single-use invite: contact at the joiner", &at_b, "p50 ≤ 5 s, p95 ≤ 8 s");
    report("first contact, single-use invite: contact at the inviter", &at_a, "p50 ≤ 5 s, p95 ≤ 8 s");
    report("first contact, single-use invite: contact reachable at the joiner", &reach_b, "none; information");
    report("first contact, single-use invite: contact reachable at the inviter", &reach_a, "none; information");
}

/// M4c A6 (stand-in, 2026-12-11; the owner's decision while orch is away): a budget phone joins
/// through a single-use invite at suite 0x02, and the first contact takes the network's time, not
/// the 20 s after which a bundle without postage that has no answer is stamped and sent again
/// (`STAMP_LATER_MS`). Before, the joiner's identity (69 bundles) went ahead of its link-binding
/// answer, more than the inviter lets wait on a link it has not bound (`PARK_MAX`, `PARK_MS`), and
/// those that could not wait were dropped without a word: 25-29 s in 6 of 8 such contacts. The
/// joiner is `latency_table.py`'s budget phone (`bud-b`: `HP_SIM_OLD_PHONE=4,6.4,10.1,32`), on
/// seeded wide-area paths, both sides behind port-restricted cone NATs. Each run must finish well
/// under the 20 s (15 s, for slow test machines); the target itself (p50 5 s, p95 8 s) is the
/// latency test's.
#[test]
fn a_budget_joiner_makes_first_contact_without_the_late_stamp() {
    let budget = SimCpu { mint_threads: 4, slowdown: 6.4, mint_slowdown: 10.1, gpu_mint_rate: 32e6 };
    for i in 0..4u64 {
        let world = World::new();
        world.set_paths(Some(PathModel::internet(1_000_003 + i)));
        let store = SimDhtStore::new(&world);
        let pr = (Mapping::EndpointIndependent, Filtering::AddressPortDependent);
        let ha = behind(&world, pr.0, pr.1, Ipv4Addr::new(192, 0, 2, 51));
        let hb = behind(&world, pr.0, pr.1, Ipv4Addr::new(192, 0, 2, 52));
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _g = rt.enter();
        let mut a = App::start(&format!("a6a{i}"), &world, &store, ha, false, 1);
        let mut b = App::start_on(&format!("a6b{i}"), &world, &store, hb, 2, budget);
        accounts(&mut [&mut a, &mut b], &["A", "B"]);
        a.tx.send(Command::CreateInvite { reusable: false });
        let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
        let opened = Instant::now() + invite_open_delay(i as usize);
        while Instant::now() < opened {
            while a.rx.recv_timeout(Duration::from_millis(5)).is_some() {}
            while b.rx.recv_timeout(Duration::from_millis(5)).is_some() {}
        }
        let t = Instant::now();
        b.tx.send(Command::OpenInvite { link });
        let (mut cb, mut ca) = (None, None);
        while t.elapsed() < Duration::from_secs(60) && (cb.is_none() || ca.is_none()) {
            while let Some(e) = b.rx.recv_timeout(Duration::from_millis(5)) {
                if cb.is_none() && matches!(e, Event::ContactAdded { .. }) {
                    cb = Some(t.elapsed().as_secs_f64());
                }
            }
            while let Some(e) = a.rx.recv_timeout(Duration::from_millis(5)) {
                if ca.is_none() && matches!(e, Event::ContactAdded { .. }) {
                    ca = Some(t.elapsed().as_secs_f64());
                }
            }
        }
        let (Some(cb), Some(ca)) = (cb, ca) else { panic!("run {i}: first contact not done in 60 s: B {cb:?}, A {ca:?}") };
        eprintln!("[a6] run {i}: contact at the budget joiner {cb:.2} s, at the inviter {ca:.2} s");
        assert!(cb < 15.0 && ca < 15.0, "run {i}: contact at B {cb:.2} s, at A {ca:.2} s: waited for the late stamp");
    }
}

/// Diagnostic for the latency pass: first contacts through a single-use invite, opened as in
/// `latency_first_contact_through_a_single_use_invite`, with the timeline of both sides' events
/// printed for each run slower than 4.5 s at the joiner, or for every run with
/// `HP_SIM_TIMELINE_ALL`. `HP_SIM_INVITER_NAT=open` as in that test.
#[test]
#[ignore]
fn latency_first_contact_timeline() {
    for i in 0..8 {
        let world = World::new();
        let store = SimDhtStore::new(&world);
        let ha = side_host(&world, "a", Ipv4Addr::new(192, 0, 2, 63));
        let hb = side_host(&world, "b", Ipv4Addr::new(192, 0, 2, 64));
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _g = rt.enter();
        let mut a = App::start(&format!("lft-a{i}"), &world, &store, ha, false, 1);
        let mut b = App::start(&format!("lft-b{i}"), &world, &store, hb, false, 2);
        accounts(&mut [&mut a, &mut b], &["A", "B"]);
        a.tx.send(Command::CreateInvite { reusable: false });
        let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
        let opened = Instant::now() + invite_open_delay(i);
        while Instant::now() < opened {
            while a.rx.recv_timeout(Duration::from_millis(5)).is_some() {}
            while b.rx.recv_timeout(Duration::from_millis(5)).is_some() {}
        }
        let t = Instant::now();
        b.tx.send(Command::OpenInvite { link });
        let mut tl: Vec<(f64, char, String)> = Vec::new();
        let (mut at_a, mut at_b) = (None, None);
        let end = Instant::now() + Duration::from_secs(40);
        while Instant::now() < end && (at_a.is_none() || at_b.is_none()) {
            for (who, n) in [('B', &mut b), ('A', &mut a)] {
                while let Some(e) = n.rx.recv_timeout(Duration::from_millis(5)) {
                    let now = t.elapsed().as_secs_f64();
                    if matches!(e, Event::ContactAdded { .. }) {
                        if who == 'A' { at_a = Some(now) } else { at_b = Some(now) }
                    }
                    let s = match &e {
                        Event::NetStage { stage } => stage.chars().take(100).collect::<String>(),
                        other => format!("{other:?}").chars().take(70).collect(),
                    };
                    tl.push((now, who, s));
                }
            }
        }
        eprintln!("[fct] run {i}: contact at B {at_b:?} s, at A {at_a:?} s");
        if std::env::var("HP_SIM_TIMELINE_ALL").is_ok() || at_b.is_none_or(|x| x > 4.5) {
            for (at, who, s) in tl.iter().filter(|(_, _, s)| !s.starts_with("TagPeers") && !s.starts_with("Stats") && !s.starts_with("Alive") && !s.starts_with("KnockPolled") && !s.starts_with("InvitePolled")) {
                eprintln!("[fct]   {at:6.2} s {who} {s}");
            }
        }
    }
}

/// Restarts `b` `runs` times and measures, from the restart, the first link to a peer.
fn relink_runs(a: &mut App, mut b: App, runs: usize, what: &str, target: &str) {
    let mut from_start = Vec::new();
    for i in 0..runs {
        let saved = b.stop();
        std::thread::sleep(Duration::from_secs(2));
        a.log.clear();
        let t = Instant::now();
        b = App::reopen(saved);
        let l = b.wait(90, "a link after the restart", contact_linked);
        from_start.push(t.elapsed().as_secs_f64());
        eprintln!("[latency] {what} run {i}: {:.2} s ({l})", from_start[i]);
    }
    report(what, &from_start, target);
}

/// Target: re-link to a known contact p50 ≤ 1 s, p95 ≤ 3 s. A and B are contacts behind
/// port-restricted cone NATs, no relay; B restarts and the time to its first link is measured
/// (from the restart, so engine start-up is included).
#[test]
#[ignore]
fn latency_relink_to_a_known_contact() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let ha = side_host(&world, "a", Ipv4Addr::new(192, 0, 2, 53));
    let hb = side_host(&world, "b", Ipv4Addr::new(192, 0, 2, 54));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut a = App::start("lrl-a", &world, &store, ha, false, 1);
    let mut b = App::start("lrl-b", &world, &store, hb, false, 2);
    accounts(&mut [&mut a, &mut b], &["A", "B"]);
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link });
    b.wait(120, "contact at B", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    a.wait(60, "contact at A", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    reachable(&mut a, &mut b);
    std::thread::sleep(Duration::from_secs(5));
    relink_runs(&mut a, b, 8, "re-link to a known contact (cone NATs, no relay)", "p50 ≤ 1 s, p95 ≤ 3 s");
}

/// Target: a pair that needs tier 5 links in ≤ 2 s. A and B are contacts behind symmetric NATs
/// (address-and-port-dependent mapping) with a relay R; B restarts and the time to its first link
/// to A (not to R) is measured.
#[test]
#[ignore]
fn latency_relink_through_a_relay_behind_symmetric_nats() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 210), None);
    let ha = behind(&world, Mapping::AddressPortDependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, 55));
    let hb = behind(&world, Mapping::AddressPortDependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, 56));
    world.set_access(ha, access_of("a"));
    world.set_access(hb, access_of("b"));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut r = App::start("lt5-relay", &world, &store, hr, true, 9);
    let mut a = App::start("lt5-a", &world, &store, ha, false, 1);
    let mut b = App::start("lt5-b", &world, &store, hb, false, 2);
    accounts(&mut [&mut r, &mut a, &mut b], &["R", "A", "B"]);
    a.wait(120, "A anchored", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:")).then_some(()));
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    let t = Instant::now();
    b.tx.send(Command::OpenInvite { link });
    b.wait(180, "contact at B", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    a.wait(60, "contact at A", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    eprintln!("[latency] symmetric pair: first contact after {:.2} s", t.elapsed().as_secs_f64());
    reachable(&mut a, &mut b);
    eprintln!("[latency] symmetric pair: both reachable after {:.2} s", t.elapsed().as_secs_f64());
    std::thread::sleep(Duration::from_secs(5));
    // the relayed leg to A, not B's link to its anchor
    let mut from_start = Vec::new();
    for i in 0..6 {
        let saved = b.stop();
        std::thread::sleep(Duration::from_secs(2));
        let t = Instant::now();
        b = App::reopen(saved);
        let l = b.wait(90, "a relayed link to A", |e| match e {
            // B behind a symmetric NAT takes no inbound connection except over the relayed leg
            Event::NetStage { stage } if stage == "ContactLinked" => Some(stage.clone()),
            _ => None,
        });
        from_start.push(t.elapsed().as_secs_f64());
        eprintln!("[latency] tier-5 re-link run {i}: {:.2} s ({l})", from_start[i]);
    }
    report("re-link of a pair that needs tier 5", &from_start, "≤ 2 s");
}

/// Diagnostic for the latency pass: the timeline of B's events after a restart, until its first
/// link (cone NATs, no relay), for a few restarts.
#[test]
#[ignore]
fn latency_relink_timeline() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let ha = side_host(&world, "a", Ipv4Addr::new(192, 0, 2, 57));
    let hb = side_host(&world, "b", Ipv4Addr::new(192, 0, 2, 58));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut a = App::start("ltl-a", &world, &store, ha, false, 1);
    let mut b = App::start("ltl-b", &world, &store, hb, false, 2);
    accounts(&mut [&mut a, &mut b], &["A", "B"]);
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link });
    b.wait(120, "contact at B", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    a.wait(60, "contact at A", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    reachable(&mut a, &mut b);
    std::thread::sleep(Duration::from_secs(5));
    // `HP_LATENCY_RUNS`: more restarts than four, to catch a slow tail
    let restarts = std::env::var("HP_LATENCY_RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(4);
    timeline(&mut a, b, None, restarts);
}

/// Prints the timeline of B's and A's events (and the relay R's, if given) after each of
/// `restarts` restarts of B, until B's first link to A (the engine's `Up`), for at most 60 s each.
fn timeline(a: &mut App, mut b: App, mut r: Option<&mut App>, restarts: usize) {
    for i in 0..restarts {
        let saved = b.stop();
        std::thread::sleep(Duration::from_secs(2));
        // A's side too: what it sees of B coming back
        while a.rx.recv_timeout(Duration::from_millis(10)).is_some() {}
        if let Some(r) = r.as_deref_mut() {
            while r.rx.recv_timeout(Duration::from_millis(10)).is_some() {}
        }
        let t = Instant::now();
        b = App::reopen(saved);
        let mut tl: Vec<(f64, char, String)> = Vec::new();
        let end = Instant::now() + Duration::from_secs(60);
        let mut done = false;
        while Instant::now() < end && !done {
            let mut nodes: Vec<(char, &mut App)> = vec![('B', &mut b), ('A', &mut *a)];
            if let Some(r) = r.as_deref_mut() {
                nodes.push(('R', r));
            }
            for (who, n) in nodes {
                while let Some(e) = n.rx.recv_timeout(Duration::from_millis(5)) {
                    let s = match &e {
                        Event::NetStage { stage } => stage.chars().take(90).collect::<String>(),
                        other => format!("{other:?}").chars().take(60).collect(),
                    };
                    if who == 'B' && contact_linked(&e).is_some() {
                        done = true;
                    }
                    tl.push((t.elapsed().as_secs_f64(), who, s));
                }
            }
        }
        eprintln!("[timeline] restart {i}:");
        for (at, who, s) in tl.iter().filter(|(_, _, s)| !s.starts_with("TagPeers") && !s.starts_with("Stats")) {
            eprintln!("[timeline]   {at:6.2} s {who} {s}");
        }
    }
}

/// Diagnostic: the timeline after a restart in the anchored setup of `latency_relink_with_anchors`
/// (cone NATs, both anchored at a relay R), where tier 3 should make the contact punch at once.
#[test]
#[ignore]
fn latency_relink_timeline_with_anchors() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 212), None);
    let ha = side_host(&world, "a", Ipv4Addr::new(192, 0, 2, 61));
    let hb = side_host(&world, "b", Ipv4Addr::new(192, 0, 2, 62));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut r = App::start("lta-relay", &world, &store, hr, true, 9);
    let mut a = App::start("lta-a", &world, &store, ha, false, 1);
    let mut b = App::start("lta-b", &world, &store, hb, false, 2);
    accounts(&mut [&mut r, &mut a, &mut b], &["R", "A", "B"]);
    a.wait(120, "A anchored", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:")).then_some(()));
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link });
    b.wait(120, "contact at B", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    a.wait(60, "contact at A", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    reachable(&mut a, &mut b);
    std::thread::sleep(Duration::from_secs(5));
    timeline(&mut a, b, None, 3);
    drop(r);
}

/// Diagnostic: the timeline after a restart in the setup of
/// `latency_relink_through_a_relay_behind_symmetric_nats` (tier 5), the relay's events included;
/// with `HP_NETSIM_PATHS` set, under that path model (spec §15.14).
#[test]
#[ignore]
fn latency_relink_timeline_tier5() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 213), None);
    let ha = behind(&world, Mapping::AddressPortDependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, 63));
    let hb = behind(&world, Mapping::AddressPortDependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, 64));
    world.set_access(ha, access_of("a"));
    world.set_access(hb, access_of("b"));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut r = App::start("ltt-relay", &world, &store, hr, true, 9);
    let mut a = App::start("ltt-a", &world, &store, ha, false, 1);
    let mut b = App::start("ltt-b", &world, &store, hb, false, 2);
    accounts(&mut [&mut r, &mut a, &mut b], &["R", "A", "B"]);
    a.wait(120, "A anchored", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:")).then_some(()));
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link });
    b.wait(180, "contact at B", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    a.wait(60, "contact at A", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    reachable(&mut a, &mut b);
    std::thread::sleep(Duration::from_secs(5));
    timeline(&mut a, b, Some(&mut r), 3);
}

/// Target: re-link to a known contact p50 ≤ 1 s, p95 ≤ 3 s, in the usual setup: both behind
/// port-restricted cone NATs and anchored at a relay R, so a restarted device's knock also sends a
/// tier-3 punch request through the contact's anchor (the contact punches at once instead of at
/// its next knock poll).
#[test]
#[ignore]
fn latency_relink_with_anchors() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 211), None);
    let ha = side_host(&world, "a", Ipv4Addr::new(192, 0, 2, 59));
    let hb = side_host(&world, "b", Ipv4Addr::new(192, 0, 2, 60));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut r = App::start("lra-relay", &world, &store, hr, true, 9);
    let mut a = App::start("lra-a", &world, &store, ha, false, 1);
    let mut b = App::start("lra-b", &world, &store, hb, false, 2);
    accounts(&mut [&mut r, &mut a, &mut b], &["R", "A", "B"]);
    a.wait(120, "A anchored", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:")).then_some(()));
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link });
    b.wait(120, "contact at B", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    a.wait(60, "contact at A", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    reachable(&mut a, &mut b);
    std::thread::sleep(Duration::from_secs(5));
    // B's first link after a restart that is not its anchor link: to A, dialed or accepted
    let mut from_start = Vec::new();
    for i in 0..8 {
        let saved = b.stop();
        std::thread::sleep(Duration::from_secs(2));
        let t = Instant::now();
        b = App::reopen(saved);
        // measured to the engine's Up for A's link (after any crossing hold), as the others
        let l = b.wait(90, "a link to A after the restart", contact_linked);
        from_start.push(t.elapsed().as_secs_f64());
        eprintln!("[latency] re-link with anchors run {i}: {:.2} s ({l})", from_start[i]);
    }
    report("re-link to a known contact (cone NATs, anchored at a relay)", &from_start, "p50 ≤ 1 s, p95 ≤ 3 s");
}

// ------------------------------------------------------------------------------------------------
// M5a §9.2 M6, recovery from the mailboxes. Written before 6d (mailbox duty) and 6e (backup
// posting and the restore lookup) against their agreed seam (issue #1, comment 7797045695; spec
// §6.4): `hp_identity::account::current_mailboxes`, the relay store's `store_set`, `retag_set`
// and `piece_by_tag`, and the restore of a version 2 blob. Run with
//   cargo test --release -p hp-netsim --test app m6_ -- --ignored --nocapture --test-threads 1

impl App {
    /// The vault this engine was started with (`open` draws it from the same seed).
    fn vault(seed: u64) -> InMemoryVault {
        InMemoryVault::new(&mut TestRng::seeded(seed))
    }

    /// Opens this engine's store beside the running engine (the databases are in WAL mode, and
    /// the test only reads) and runs `f` on it; the store is closed again at once.
    fn peek<T>(&self, f: impl FnOnce(&mut Store) -> T) -> T {
        let mut s = Store::open(&self.dir, &mut Self::vault(self.seed), &mut NoAuth).expect("peek: open the store");
        f(&mut s)
    }

    /// Polls [`peek`](Self::peek) every 2 s until `f` gives a value.
    fn until_store<T>(&mut self, secs: u64, what: &str, mut f: impl FnMut(&mut Store) -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(secs);
        loop {
            if let Some(t) = self.peek(&mut f) {
                return t;
            }
            assert!(Instant::now() < end, "timeout waiting for {what}");
            // keep the event log moving, so `wait` later sees what came meanwhile
            while let Some(e) = self.rx.recv_timeout(Duration::from_millis(100)) {
                self.log.push(e);
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    }

    /// The display name's conversation at this engine, from `ContactAdded`.
    fn conv_named(&mut self, secs: u64, name: &str) -> ConvId {
        self.wait(secs, &format!("contact {name}"), |e| match e {
            Event::ContactAdded { conv, display_name } if display_name == name => Some(*conv),
            _ => None,
        })
    }
}

impl Stopped {
    /// As [`App::peek`], on a stopped engine's store.
    fn peek<T>(&self, f: impl FnOnce(&mut Store) -> T) -> T {
        let mut s = Store::open(&self.dir, &mut App::vault(self.seed), &mut NoAuth).expect("peek: open the store");
        f(&mut s)
    }
}

/// The pieces of the account's backup a mailbox holds under `week`'s piece tags, joined in order,
/// if it holds all of them (piece 0 gives the count, M5a §6.3).
fn held_backup(s: &mut Store, keys: &RecoveryKeys, week: u32, now_ms: u64) -> Option<(u8, Vec<u8>)> {
    let p0 = s.relay().piece_by_tag(&keys.piece_tag(week, 0), now_ms).ok()??;
    let count = BackupPiece::decode(&p0).ok()?.count;
    let mut sealed = Vec::new();
    for i in 0..count {
        let p = s.relay().piece_by_tag(&keys.piece_tag(week, i), now_ms).ok()??;
        let p = BackupPiece::decode(&p).ok()?;
        if p.index != i || p.count != count {
            return None;
        }
        sealed.extend_from_slice(&p.data);
    }
    Some((count, sealed))
}

/// M5a §6.3 step 1 over the simulated internet: R, which strangers can reach, is A's contact and
/// mailbox. A's device is lost, and A2, restored from the 24 words, finds R by the first piece's tag
/// in the DHT, is given every piece by its tag, and has A's contact, block and settings back. While
/// it searches it links no device.
#[test]
fn a_restored_device_is_given_the_backup_by_a_mailbox() {
    backup_from_a_mailbox("mb", None);
}

/// As above, with the real DHT's times for A2. It asks for 56 infohashes (14 weeks, two tags each, two
/// infohashes each) and one of them names R: R is dialed when it is found, not when all 56 are through (217 s at the
/// median, one after another, as until 2026-12-30).
#[test]
fn a_restored_device_has_the_backup_soon_on_a_real_dht() {
    let took = backup_from_a_mailbox("mbr", Some(DhtTiming::REAL));
    assert!(took <= Duration::from_secs(30), "the backup after {took:?}");
}

/// `dht`: the DHT's times once A2 starts; the setup has its answers at once. Returns how long A2 took.
fn backup_from_a_mailbox(tag: &str, dht: Option<DhtTiming>) -> Duration {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    if let Some(t) = dht {
        store.timed(t);
        store.at_once(true);
    }
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 220), None);
    let nat = |last: u8| behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, last));
    let (ha, hx, ha2) = (nat(61), nat(62), nat(63));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut r = App::start(&format!("{tag}-r"), &world, &store, hr, true, 9);
    let mut a = App::start(&format!("{tag}-a"), &world, &store, ha, false, 1);
    let mut x = App::start(&format!("{tag}-x"), &world, &store, hx, false, 2);
    for (n, name) in [(&mut r, "R"), (&mut a, "A"), (&mut x, "X")] {
        n.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
        n.tx.send(Command::CreateAccount { display_name: name.into() });
        n.wait(60, "account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }
    a.wait(120, "A registered at an anchor", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:")).then_some(()));
    for (peer, name) in [(&mut r, "R"), (&mut x, "X")] {
        a.log.clear();
        a.tx.send(Command::CreateInvite { reusable: false });
        let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
        peer.tx.send(Command::OpenInvite { link });
        let conv = a.conv_named(120, name);
        peer.conv_named(60, "A");
        if name == "X" {
            a.tx.send(Command::Block { conv });
            a.wait(10, "the block", |e| matches!(e, Event::Blocked { blocked: true, .. }).then_some(()));
        }
    }
    drop(x);
    a.tx.send(Command::SetSetting(hp_node::api::Setting::ReadReceipts(false)));
    a.tx.send(Command::ShowPhrase { auth: hp_node::api::Secret::new("any".into()) });
    let words = a.wait(10, "the phrase", |e| if let Event::Phrase(p) = e { Some(p.clone()) } else { None });
    let keys = RecoveryKeys::derive(&words.with_words(hp_crypto::bip39::seed_from_mnemonic).expect("the phrase"));
    let r_id = r.peek(|s| hp_identity::Account::load(s).unwrap().account_id);
    // the first choice ran before there was a contact, and the next comes a day later: as if that
    // day were over
    let saved = a.stop();
    saved.peek(|s| s.conn().execute("DELETE FROM settings WHERE key = 'mailbox_choice_ms'", []).unwrap());
    let mut a = App::reopen(saved);
    a.wait(30, "A started again", |e| matches!(e, Event::Started { .. }).then_some(()));
    a.until_store(300, "R as A's mailbox", |s| hp_identity::account::current_mailboxes(s).ok()?.iter().any(|m| m.active && m.account_id == r_id).then_some(()));
    let week = || hp_identity::backup::week_of(SystemClock.now_ms());
    let (pieces, _) = r.until_store(300, "A's backup at R", |s| {
        let w = week();
        held_backup(s, &keys, w, SystemClock.now_ms()).or_else(|| held_backup(s, &keys, w.saturating_sub(1), SystemClock.now_ms()))
    });
    let saved = a.stop();
    let _ = std::fs::remove_dir_all(&saved.dir);
    drop(saved);

    store.at_once(false);
    // R is the one relay here, so it would be A2's anchor and be asked as such: with `dht`, A2 has none and
    // finds R by the tag alone, as in a world with many relays
    let start = if dht.is_some() { App::start_unanchored } else { |n: &str, w: &World, s: &SimDhtStore, h, seed| App::start(n, w, s, h, false, seed) };
    let mut a2 = start(&format!("{tag}-a2"), &world, &store, ha2, 4);
    a2.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
    let t = Instant::now();
    a2.tx.send(Command::RestoreAccount { words, display_name: "A".into() });
    a2.wait(60, "account restored", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    let got = a2.wait(400, "the backup from the mailbox", |e| if let Event::RestoreApplied { contacts, left_out, newer } = e { Some((*contacts, *left_out, *newer)) } else { None });
    let took = t.elapsed();
    eprintln!("[backup] {pieces} pieces from the mailbox, restored after {took:?}");
    assert_eq!(got, (1, 0, false));
    let blocked = a2.wait(10, "the block", |e| if let Event::BackupRestored { blocked } = e { Some(*blocked) } else { None });
    assert_eq!(blocked, 1);
    let (contacts, receipts) = a2.peek(|s| {
        let ids: Vec<u8> = s.conn().query_row("SELECT account_id FROM contact", [], |r| r.get(0)).unwrap();
        let v: Vec<u8> = s.conn().query_row("SELECT value FROM settings WHERE key = 'read_receipts'", [], |r| r.get(0)).unwrap();
        (ids, v)
    });
    assert_eq!((contacts, receipts), (r_id.to_vec(), vec![0]));
    a2.tx.send(Command::LinkDevice);
    a2.wait(10, "no link while it searches", |e| matches!(e, Event::Error { kind: hp_node::api::ErrorKind::Restoring, .. }).then_some(()));
    took
}

/// HLD §16 M5 / M5a §9.2 **M6**: A has 3 mailboxes and posts its backup; every anchor restarts
/// (losing its cache); A's device is deleted; A restores from its 24 words. Pass: the backup is
/// found at a mailbox (p50 ≤ 30 s ⚑ in the sim; one run here, `docs/reports/M5a.md` has the p50 of
/// several); blocklist, contacts and own address key set restored; by the beacon and the push
/// (§6.3), a conversation with each contact works again.
///
/// One of the three mailboxes, B, is a device that strangers can reach (a relay), which announces the
/// first piece's tag itself. C and D are behind NATs, and found through their anchors.
#[test]
#[ignore = "heavy: about 4 min in a release build; run as the comment above says"]
fn m6_recovery_from_the_mailboxes() {
    recovery("m6", Case { reachable: true, ..Case::default() });
}

/// M6 with every mailbox behind a NAT: none can announce the first piece, and the restored device
/// doesn't know who they were (§6.3). Their anchors announce it, and pass its questions on to them.
#[test]
#[ignore = "heavy, as M6"]
fn m6_recovery_from_mailboxes_behind_nats() {
    recovery("m6n", Case::default());
}

/// The same with two of the three mailboxes switched off.
#[test]
#[ignore = "heavy, as M6"]
fn m6_recovery_from_the_one_mailbox_left() {
    recovery("m6o", Case { one_left: true, ..Case::default() });
}

/// The same with one mailbox left, and three who know the tags and claim to have the backup: a relay
/// that has the first piece only, one that forged the others, and a client that registered the tag at
/// the honest anchors beside the mailbox and has the first piece only.
#[test]
#[ignore = "heavy, as M6"]
fn m6_recovery_beside_relays_and_a_client_that_lie() {
    recovery("m6l", Case { one_left: true, liars: true, ..Case::default() });
}

/// Who holds A's backup when it is restored.
#[derive(Clone, Copy, Default)]
struct Case {
    /// B is a relay.
    reachable: bool,
    /// C and D are switched off before.
    one_left: bool,
    /// Others claim to have it.
    liars: bool,
}

/// A node that says it holds the backup in `set` (tag and piece, the first one first), and gives for
/// each piece what `gives` makes of it.
fn liar(world: &World, store: &SimDhtStore, host: HostId, relay: bool, set: Vec<([u8; 8], Vec<u8>)>, gives: fn(usize, &[u8]) -> Option<Vec<u8>>) -> SimNode {
    use hp_net::node::{NetCmd, NetConfig, NetEvent};
    use hp_net::tagdir::{Sealed, Tags};
    let mut cfg = NetConfig::new(false);
    (cfg.relay, cfg.pow_bits) = (relay, 4);
    let mut n = SimNode::start(world, store, host, cfg, 0);
    n.net.send(NetCmd::SetKept { tags: Tags(set.iter().map(|(t, _)| *t).collect()), first: Tags(vec![set[0].0]) });
    let (net, (_, none)) = (n.net.clone(), tokio::sync::mpsc::unbounded_channel());
    let mut events = std::mem::replace(&mut n.events, none);
    tokio::spawn(async move {
        let mut asked = 0;
        while let Some(e) = events.recv().await {
            if let NetEvent::PieceAsked { link, ask, tag } = e {
                asked += 1;
                if asked == 1 {
                    eprintln!("[liar] asked, a relay: {relay}");
                }
                let piece = set.iter().position(|(t, _)| *t == tag.0).and_then(|i| gives(i, &set[i].1)).map(Sealed);
                net.send(NetCmd::SendPiece { link, ask, tag, piece });
            }
        }
    });
    n
}

fn recovery(tag: &str, Case { reachable, one_left, liars }: Case) {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr1 = world.add_host(Ipv4Addr::new(203, 0, 113, 210), None);
    let hr2 = world.add_host(Ipv4Addr::new(203, 0, 113, 211), None);
    let nat = |last: u8| behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, last));
    let (ha, hc, hd, he, ha2) = (nat(51), nat(53), nat(54), nat(55), nat(56));
    let hb = if reachable { world.add_host(Ipv4Addr::new(203, 0, 113, 212), None) } else { nat(52) };
    let name = |n: &str| format!("{tag}-{n}");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    // two public relays: the anchors of every device here
    let mut r1 = App::start(&name("r1"), &world, &store, hr1, true, 9);
    let mut r2 = App::start(&name("r2"), &world, &store, hr2, true, 10);
    let mut a = App::start(&name("a"), &world, &store, ha, false, 1);
    let mut b = App::start(&name("b"), &world, &store, hb, reachable, 2);
    let mut c = App::start(&name("c"), &world, &store, hc, false, 3);
    let mut d = App::start(&name("d"), &world, &store, hd, false, 5);
    let mut e = App::start(&name("e"), &world, &store, he, false, 6);
    for (n, name) in [(&mut r1, "R1"), (&mut r2, "R2"), (&mut a, "A"), (&mut b, "B"), (&mut c, "C"), (&mut d, "D"), (&mut e, "E")] {
        n.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
        n.tx.send(Command::CreateAccount { display_name: name.into() });
        n.wait(60, "account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }
    a.wait(120, "A registered at an anchor", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:")).then_some(()));

    // 1. A makes contacts B, C and D (its mailboxes to be) and E, and blocks E: the blocklist the
    //    restore must bring back. The conversations at B, C and D are kept for step 8.
    let mut at_peer = Vec::new();
    for (peer, name) in [(&mut b, "B"), (&mut c, "C"), (&mut d, "D"), (&mut e, "E")] {
        a.log.clear();
        a.tx.send(Command::CreateInvite { reusable: false });
        let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
        peer.tx.send(Command::OpenInvite { link });
        let conv_at_peer = peer.conv_named(120, "A");
        let conv_at_a = a.conv_named(60, name);
        at_peer.push((name, conv_at_peer, conv_at_a));
    }
    let ae = at_peer.iter().find(|(n, _, _)| *n == "E").map(|(_, _, c)| *c).unwrap();
    a.tx.send(Command::Block { conv: ae });
    a.wait(10, "the block", |e| matches!(e, Event::Blocked { blocked: true, .. }).then_some(()));
    drop(e);
    a.tx.send(Command::ShowPhrase { auth: hp_node::api::Secret::new("any".into()) });
    let words = a.wait(10, "the phrase", |e| if let Event::Phrase(p) = e { Some(p.clone()) } else { None });
    let keys = RecoveryKeys::derive(&words.with_words(hp_crypto::bip39::seed_from_mnemonic).expect("the phrase"));
    let a_id = a.peek(|s| hp_identity::Account::load(s).expect("A's account").account_id);
    let contact_ids = |s: &mut Store| -> Vec<[u8; 32]> {
        let mut st = s.conn().prepare("SELECT account_id FROM contact ORDER BY account_id").unwrap();
        st.query_map([], |r| r.get::<_, Vec<u8>>(0)).unwrap().map(|v| <[u8; 32]>::try_from(v.unwrap().as_slice()).unwrap()).collect()
    };
    let b_id = b.peek(|s| hp_identity::Account::load(s).unwrap().account_id);
    let c_id = c.peek(|s| hp_identity::Account::load(s).unwrap().account_id);
    let d_id = d.peek(|s| hp_identity::Account::load(s).unwrap().account_id);
    let mut bcd = vec![b_id, c_id, d_id];
    bcd.sort();

    // 2. A chooses its mailboxes (6d, §5.2). The first choice ran before there was a contact, and
    //    the next comes a day later, so A is started again as if that day were over; of its three
    //    candidates (E is blocked) it picks all three, asks each (`MailboxAsk`), and each accepts
    //    (`MailboxAnswer`): three active rows, one per contact.
    let saved = a.stop();
    saved.peek(|s| s.conn().execute("DELETE FROM settings WHERE key = 'mailbox_choice_ms'", []).unwrap());
    let mut a = App::reopen(saved);
    a.wait(30, "A started again", |e| matches!(e, Event::Started { .. }).then_some(()));
    let chosen = a.until_store(300, "A's three mailboxes, accepted", |s| {
        let m = hp_identity::account::current_mailboxes(s).ok()?;
        (m.len() == 3 && m.iter().all(|x| x.active)).then_some(m)
    });
    let mut chosen_ids: Vec<[u8; 32]> = chosen.iter().map(|m| m.account_id).collect();
    chosen_ids.sort();
    assert_eq!(chosen_ids, bcd, "B, C and D are A's mailboxes, never the blocked E");

    // 3. A posts its backup (6e, §6.1): the change of mailboxes marks it (`on_mailboxes_changed`),
    //    and one full post goes to each mailbox as `MailboxBackup` pieces (`send_to_mailbox`). Each
    //    mailbox files them in A's recovery bucket (`store_set`, kind 5) under this week's piece
    //    tags. *If the week turns during the run, the post is under the new week's tags.*
    let week = || hp_identity::backup::week_of(SystemClock.now_ms());
    let mut held = Vec::new();
    for (m, name) in [(&mut b, "B"), (&mut c, "C"), (&mut d, "D")] {
        let (count, sealed) = m.until_store(300, &format!("A's backup at mailbox {name}"), |s| {
            let w = week();
            held_backup(s, &keys, w, SystemClock.now_ms()).or_else(|| held_backup(s, &keys, w.saturating_sub(1), SystemClock.now_ms()))
        });
        // the pieces join to a version 2 blob that opens with A's backup key, at any mailbox
        let plain = keys.open_v2(&a_id, &sealed).unwrap_or_else(|| panic!("the blob at {name} opens"));
        let blob = hp_wire::backup::AccountBackupV2::decode(&plain).expect("a version 2 backup");
        assert_eq!(blob.blocks.len(), 1, "E's block is in it");
        assert_eq!(blob.mailboxes.len(), 3);
        eprintln!("[{tag}] mailbox {name} holds A's backup: {count} pieces, {} contacts", blob.contacts.len());
        held.push(count);
    }
    let left = if one_left { &["B"][..] } else { &["B", "C", "D"] };
    let mut off = Vec::new();
    let (mut c, mut d) = if one_left {
        off.extend([c.stop(), d.stop()]);
        (None, None)
    } else {
        (Some(c), Some(d))
    };

    // 4. A's device is lost: its own address key set version is noted for step 7, then its data
    //    goes. (A goes before the anchors restart, so that it cannot park its version 1 copy and
    //    its manifest object at them again: only the mailboxes hold a backup from here on.)
    let saved = a.stop();
    let old_aks = saved.peek(|s| {
        let acc = hp_identity::Account::load(s).unwrap();
        hp_identity::account::own_aks(s, &acc).unwrap().aks_version
    });
    let _ = std::fs::remove_dir_all(&saved.dir);
    drop(saved);

    // 5. Every anchor restarts and loses its cache: a fresh relay on the same host (its anchor
    //    holds are in memory, and its store goes with its data directory). B, C and D anchor at
    //    them again; their relay stores, which hold the pieces, stay. B, which is a relay too, may
    //    be somebody's anchor, so it is stopped and started again on its store.
    let mut b = App::reopen(b.stop());
    b.wait(30, "B started again", |e| matches!(e, Event::Started { .. }).then_some(()));
    drop(r1);
    drop(r2);
    for n in [Some(&mut b), c.as_mut(), d.as_mut()].into_iter().flatten() {
        while n.rx.recv_timeout(Duration::ZERO).is_some() {}
        n.log.clear();
    }
    let mut r1 = App::start(&name("r1"), &world, &store, hr1, true, 19);
    let mut r2 = App::start(&name("r2"), &world, &store, hr2, true, 20);
    for n in [&mut r1, &mut r2] {
        n.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
        n.tx.send(Command::CreateAccount { display_name: "R".into() });
        n.wait(60, "account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }
    // a mailbox behind a NAT is found once it has an anchor again. One that looked while both were
    // away looks again after `ANCHOR_SEARCH`, 30 s
    for n in [(!reachable).then_some(&mut b), c.as_mut(), d.as_mut()].into_iter().flatten() {
        n.wait(90, "registered at an anchor again", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:")).then_some(()));
    }
    let w = week();
    let mut liars = if liars {
        let set: Vec<([u8; 8], Vec<u8>)> = b.peek(|s| {
            let n = held[0];
            let mut at = |w: u32| (0..n).map(|i| Some((keys.piece_tag(w, i), s.relay().piece_by_tag(&keys.piece_tag(w, i), SystemClock.now_ms()).ok()??))).collect::<Option<Vec<_>>>();
            at(w).or_else(|| at(w - 1)).expect("the pieces at B")
        });
        let half = |i: usize, p: &[u8]| (i == 0).then(|| p.to_vec());
        // the header is right, so it goes into the set, and spoils it
        let forged = |i: usize, p: &[u8]| Some(if i == 0 { p.to_vec() } else { p.iter().enumerate().map(|(at, b)| if at < 3 { *b } else { !*b }).collect() });
        let hosts = [world.add_host(Ipv4Addr::new(203, 0, 113, 213), None), world.add_host(Ipv4Addr::new(203, 0, 113, 214), None), nat(57)];
        vec![liar(&world, &store, hosts[0], true, set.clone(), half), liar(&world, &store, hosts[1], true, set.clone(), forged), liar(&world, &store, hosts[2], false, set, half)]
    } else {
        Vec::new()
    };
    // whoever can be found by the first piece's tag is a relay: nobody learns a mailbox's address
    {
        use hp_net::tagdir::{held_infohash, tag_infohash};
        let looker = world.add_host(Ipv4Addr::new(203, 0, 113, 230), None);
        let dht = SimDht::new(&world, looker, 6000, &store);
        let relays: Vec<Ipv4Addr> = (210..=214).map(|i| Ipv4Addr::new(203, 0, 113, i)).collect();
        let end = Instant::now() + Duration::from_secs(120);
        loop {
            let t = keys.piece_tag(week(), 0);
            let at = |ih: [u8; 20]| rt.block_on(hp_net::dht::DhtApi::get_peers(&dht, ih));
            let (tag, held) = (at(tag_infohash(&t)), at(held_infohash(&t)));
            assert!(tag.iter().chain(&held).all(|a| relays.contains(a.ip())), "a relay's address");
            // with liars, all of them are there before the search begins
            let ready = if reachable { !held.is_empty() } else { !tag.is_empty() };
            if ready && held.len() >= liars.iter().take(2).count() {
                break;
            }
            assert!(Instant::now() < end, "nobody announces the backup");
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    // 6. A restores from its 24 words on a new device A2 (6e, §6.3 step 1): it looks up 14 weeks
    //    of piece-0 tags (`IH_tag` and `IH_held` at the DHT, `FetchBundle` on links to relays), a
    //    mailbox serves each piece, itself or through its anchor, and the first blob that opens is restored at once
    //    (`begin_restore_v2`). The clock starts at the end of the phrase entry.
    let mut a2 = App::start(&name("a2"), &world, &store, ha2, false, 4);
    a2.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
    let t = Instant::now();
    a2.tx.send(Command::RestoreAccount { words, display_name: "A".into() });
    a2.wait(60, "account restored", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    let blocked = a2.wait(180, "the backup found at a mailbox and restored", |e| if let Event::BackupRestored { blocked } = e { Some(*blocked) } else { None });
    let found = t.elapsed().as_secs_f64();
    report("M6: the backup found at a mailbox, from the end of the phrase entry", &[found], "p50 ≤ 30 s");
    assert!(percentile(&[found], 0.5) <= 30.0, "M6: the backup found within 30 s (p50)");

    // 7. What the version 2 blob restores: the blocklist (E), the contacts (B, C and D; E is
    //    blocked), and the own address key set with the mailbox assignments: a new set above
    //    the lost device's, and the same three mailboxes in their slots.
    assert_eq!(blocked, 1, "E is blocked again on the restored device");
    a2.log.clear();
    a2.tx.send(Command::ListConversations);
    let mut names = a2.wait(30, "the conversations", |e| if let Event::Conversations(v) = e { Some(v.iter().map(|c| c.display_name.clone()).collect::<Vec<_>>()) } else { None });
    names.sort();
    assert_eq!(names, vec!["B", "C", "D"], "the contacts are back");
    let (new_aks, mboxes, contacts) = a2.peek(|s| {
        let acc = hp_identity::Account::load(s).unwrap();
        (hp_identity::account::own_aks(s, &acc).unwrap().aks_version, hp_identity::account::current_mailboxes(s).unwrap(), contact_ids(s))
    });
    assert!(new_aks > old_aks, "a new own set above the restored one (§6.3 step 3)");
    assert_eq!(contacts, bcd);
    let mut slots: Vec<(u8, [u8; 32])> = mboxes.iter().map(|m| (m.slot, m.account_id)).collect();
    slots.sort();
    let mut before: Vec<(u8, [u8; 32])> = chosen.iter().map(|m| (m.slot, m.account_id)).collect();
    before.sort();
    assert_eq!(slots, before, "the mailbox assignments are back, each in its slot");

    // 8. A conversation with each contact works again (§6.3 steps 4 to 6): A2 publishes its
    //    beacon and manifest object, pulls each contact's, and pushes to the devices it reaches;
    //    each contact accepts A2's new manifest, so a message goes both ways.
    for (peer, name) in [(Some(&mut b), "B"), (c.as_mut(), "C"), (d.as_mut(), "D")].into_iter().filter(|(_, n)| left.contains(n)) {
        let peer = peer.unwrap();
        let (_, conv_at_peer, conv_at_a) = *at_peer.iter().find(|(n, _, _)| *n == name).unwrap();
        // a conversation's id is the contact's account (`conv_of`), so A2's is A's
        let to_peer = format!("restored A to {name}");
        a2.tx.send(Command::SendText { conv: conv_at_a, text: to_peer.clone(), reply_to: None, preview: None });
        peer.wait(300, &format!("A2's message at {name}"), |e| matches!(e, Event::MessageReceived { item, .. } if item.text == to_peer).then_some(()));
        let to_a = format!("{name} to restored A");
        peer.tx.send(Command::SendText { conv: conv_at_peer, text: to_a.clone(), reply_to: None, preview: None });
        a2.wait(300, &format!("{name}'s message at A2"), |e| matches!(e, Event::MessageReceived { conv, item } if *conv == conv_at_a && item.text == to_a).then_some(()));
    }
    for l in liars.drain(..) {
        l.shutdown();
    }
    eprintln!("[{tag}] held at the mailboxes: {held:?} pieces; restore {found:.2} s");
}

// ------------------------------------------------------------------------------------------------
// M5a §9.2 M1 and M2: delivery from a mailbox after the owner was away 48 h. Every engine shares
// one clock (`OffsetClock`), which the test moves forward by a day twice while the owner is away;
// the simulated network and the runtimes keep real time. Run with
//   cargo test --release -p hp-netsim --test app mailbox_ -- --ignored --nocapture --test-threads 1

const DAY_MS: u64 = 86_400_000;

/// `inviter` makes one reusable link; every joiner opens it at once, and `inviter` accepts each
/// request; returns when every joiner has `inviter` (named `name`) as a contact.
fn join_reusable(inviter: &mut App, joiners: &mut [&mut App], name: &str) {
    inviter.log.clear();
    inviter.tx.send(Command::CreateInvite { reusable: true });
    let link = inviter.wait(30, "a reusable invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    inviter.wait(60, "the invite cached at the anchor", |e| matches!(e, Event::NetStage { stage } if stage == "InviteCached").then_some(()));
    for j in joiners.iter_mut() {
        j.tx.send(Command::OpenInvite { link: link.clone() });
    }
    for _ in 0..joiners.len() {
        let req = inviter.wait(900, "a request at the inviter", |e| if let Event::ContactRequest { id, .. } = e { Some(*id) } else { None });
        inviter.log.retain(|e| !matches!(e, Event::ContactRequest { id, .. } if *id == req));
        inviter.tx.send(Command::AnswerRequest { id: req, accept: true });
    }
    for j in joiners.iter_mut() {
        j.conv_named(1200, name);
    }
}

/// Polls `app`'s store every 2 s for `secs` until `f` gives a value (as `until_store`, without
/// the panic).
fn poll_store<T>(app: &mut App, secs: u64, mut f: impl FnMut(&mut Store) -> Option<T>) -> Option<T> {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(t) = app.peek(&mut f) {
            return Some(t);
        }
        if Instant::now() >= end {
            return None;
        }
        while let Some(e) = app.rx.recv_timeout(Duration::from_millis(100)) {
            app.log.push(e);
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// The bundles a mailbox holds in `owner`'s bucket (relay store, kind 3).
fn held_for(s: &mut Store, owner: &[u8; 32]) -> usize {
    s.relay().items(hp_store::BucketKind::Mailbox).map(|v| v.iter().filter(|(o, _, _)| o.as_slice() == owner).count()).unwrap_or(0)
}

/// What each store holds now, for the log: bundles in `owner`'s mailbox bucket at M, in the hold
/// buckets (kind 1) at the anchors, and carried for strangers (kind 4) at M and the anchors.
fn holdings(m: &App, anchors: &[&App], owner: &[u8; 32]) -> String {
    let n = |a: &App, k: hp_store::BucketKind| a.peek(|st| st.relay().items(k).map(|v| v.len()).unwrap_or(0));
    let mut out = format!("M mailbox {} carried {}", m.peek(|st| held_for(st, owner)), n(m, hp_store::BucketKind::Carried));
    for (i, a) in anchors.iter().enumerate() {
        out += &format!("; R{} hold {} carried {}", i + 1, n(a, hp_store::BucketKind::Hold), n(a, hp_store::BucketKind::Carried));
    }
    out
}

/// Of `kind`'s items at `a`, how many carry one of `tags` in slots 1 to 3 (for the log).
fn tagged(a: &App, kind: hp_store::BucketKind, tags: &[[u8; 8]]) -> usize {
    a.peek(|st| {
        let v = st.relay().items(kind).unwrap_or_default();
        v.iter().filter(|(_, _, b)| b.len() > 7 && hp_wire::Bundle::decode(&b[7..]).is_ok_and(|x| x.tags()[1..4].iter().any(|t| tags.contains(t)))).count()
    })
}

/// Who is up when the owner returns.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Back {
    /// The mailbox and the relay of before.
    Relays,
    /// The mailbox and the relays, the first of which the owner can't reach.
    OtherAnchor,
    /// The mailbox alone: no relay, no sender.
    Alone,
}

/// M5a §9.2 **M1** (`Back::Relays`, and `Back::Alone`) and **M2** (`Back::OtherAnchor`). The owner O has one mailbox, M
/// (its contact; O's only contact when it chooses, so M is the one chosen). Three contacts S1-S3
/// write to O; they are M's contacts too, since over the internet a sender reaches a mailbox only
/// on a link, and links join contacts (and anchors). O goes away; the senders send 100 messages,
/// the clock moves a day, they send 100 more, and they leave once M holds them all (asserted
/// below); the clock moves another day; O returns. Only M and the relays are up then (or M alone): the relays
/// (strangers) hold carried copies too, so a message may come from either; the log says how many
/// of O's bundles each relay carries as O returns, and what M still holds afterwards.
/// Pass: ≥ 99 % of the messages within 60 s ⚑ of the return, the rest later; none lost or shown
/// twice. M2: O returns unable to reach R1 (`World::block`) and anchors at R2, which started
/// while O was away: the messages come from M, over the M4 contact race, and from any copies R2 took
/// to carry; and no `IH_held` or `IH_tag` in the DHT is announced for a mailbox tag of O (V10).
fn mailbox_delivery(tag: &str, back: Back) {
    let different_anchor = back == Back::OtherAnchor;
    const MSGS: usize = 200;
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let clock = Arc::new(OffsetClock(std::sync::atomic::AtomicU64::new(0)));
    let shared: Arc<dyn Clock> = clock.clone();
    let base: u8 = match back {
        Back::Relays => 70,
        Back::OtherAnchor => 80,
        Back::Alone => 90,
    };
    let hr1 = world.add_host(Ipv4Addr::new(203, 0, 113, base), None);
    let hr2 = world.add_host(Ipv4Addr::new(203, 0, 113, base + 1), None);
    let nat = |last: u8| behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, last));
    let (ho, hm) = (nat(base), nat(base + 1));
    let hs = [nat(base + 2), nat(base + 3), nat(base + 4)];
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let start = |name: &str, h: HostId, relay: bool, seed: u64| App::start_clocked(&format!("{tag}-{name}"), &world, &store, h, relay, seed, shared.clone());
    let mut r1 = start("r1", hr1, true, 9);
    let mut o = start("o", ho, false, 1);
    let mut m = start("m", hm, false, 2);
    let mut s: Vec<App> = hs.iter().enumerate().map(|(i, h)| start(&format!("s{}", i + 1), *h, false, 3 + i as u64)).collect();
    accounts(&mut [&mut r1, &mut o, &mut m], &["R1", "O", "M"]);
    for (i, x) in s.iter_mut().enumerate() {
        accounts(&mut [x], &[["S1", "S2", "S3"][i]]);
    }
    o.wait(120, "O registered at R1", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:")).then_some(()));
    let acc = |a: &App| a.peek(|st| hp_identity::Account::load(st).expect("account").account_id);
    let (o_id, m_id) = (acc(&o), acc(&m));

    // 1. Every contact is made first, before the clock moves: the internet nodes keep the system
    //    clock (`hp_net::node`), so an invite made after a move mixes two clocks a day apart (a
    //    sender's contact with O then did not form). O, M and the senders are contacts, and so
    //    are M and the senders.
    //    Each inviter makes one reusable link that its joiners open at once (O's: M and the
    //    senders; M's: the senders), so the joins run at once, and answers each request.
    let t_setup = Instant::now();
    let s_ids: Vec<[u8; 32]> = s.iter().map(acc).collect();
    {
        let mut joiners: Vec<&mut App> = vec![&mut m];
        joiners.extend(s.iter_mut());
        join_reusable(&mut o, &mut joiners, "O");
    }
    eprintln!("[{tag}] O's four contacts made in {:.1} s", t_setup.elapsed().as_secs_f64());
    {
        let mut joiners: Vec<&mut App> = s.iter_mut().collect();
        join_reusable(&mut m, &mut joiners, "M");
    }
    let conv_o: Vec<ConvId> = s.iter_mut().map(|x| x.conv_named(10, "O")).collect();
    eprintln!("[{tag}] every contact made in {:.1} s", t_setup.elapsed().as_secs_f64());

    // 2. O excludes the senders from being its mailboxes (§5.1), so that M is its only one. The
    //    engine has no command for it yet (`ExcludeMailbox`, spec §5.1 and §8): while O is
    //    stopped, the test makes the change as that command would (`set_excluded`, the kind 16
    //    op, on O's single device).
    let o_saved = o.stop();
    o_saved.peek(|st| {
        let a = hp_identity::Account::load(st).expect("O's account");
        let hk = hp_identity::syncstore::hash_key(st).expect("hash key").expect("O's sync hash key");
        let own = hp_identity::syncstore::OwnDevices::load(st, &a).expect("O's devices");
        let mut r = TestRng::seeded(77);
        for x in &s_ids {
            hp_identity::mailbox_store::set_excluded(st, &hk, &own, x, true, clock.now_ms(), &mut r).expect("exclude a sender");
        }
    });
    let mut o = App::reopen(o_saved);
    o.wait(30, "O started again", |e| matches!(e, Event::Started { .. }).then_some(()));

    // 3. O's choice ran when its account was new (no contacts) and runs again a day after that
    //    (`MAILBOX_CHOICE_EVERY`, kept across restarts), so the clock moves a day: at the engine's
    //    next minute check M is the only candidate, and accepts.
    clock.0.fetch_add(DAY_MS + 60_000, std::sync::atomic::Ordering::Relaxed);
    let t_choice = Instant::now();
    o.until_store(300, "M accepted as O's mailbox", |st| {
        let v = hp_identity::account::current_mailboxes(st).ok()?;
        (v.len() == 1 && v[0].active && v[0].account_id == m_id).then_some(())
    });
    eprintln!("[{tag}] M accepted as O's mailbox {:.1} s after the day passed", t_choice.elapsed().as_secs_f64());

    // 4. O's address key set takes M's key (a mailbox update, batched with rotations: at most one
    //    per `KEY_ROTATION_BATCH`, 1 h; the clock moves past it if needed), and the senders get it.
    let mbox_key = |st: &mut Store| -> Option<[u8; 32]> {
        let a = hp_identity::Account::load(st).ok()?;
        hp_identity::account::own_aks(st, &a).ok()?.mbox_keys.first().map(|k| *k.expose_secret())
    };
    let key = match poll_store(&mut o, 90, mbox_key) {
        Some(k) => k,
        None => {
            eprintln!("[{tag}] no mailbox update within 90 s: the clock moves past the 1 h batch");
            clock.0.fetch_add(61 * 60_000, std::sync::atomic::Ordering::Relaxed);
            o.until_store(180, "M's key in O's address key set", mbox_key)
        }
    };
    eprintln!("[{tag}] M's key is in O's address key set");
    for x in s.iter_mut() {
        x.until_store(600, "O's set with its mailbox key at a sender", |st| (hp_identity::account::current_aks(st, &o_id).ok()??.mbox_keys.len() == 1).then_some(()));
    }
    eprintln!("[{tag}] the senders have O's set with M's key");

    // 5. O goes away. In M2 a second relay starts meanwhile.
    let o_saved = o.stop();
    let r2 = different_anchor.then(|| {
        let mut r = start("r2", hr2, true, 10);
        accounts(&mut [&mut r], &["R2"]);
        r
    });

    // 6. 200 messages in two halves, a day apart; each half has 300 s to reach M before the next
    //    step. If it does not, the log says what M, the senders and the relays hold.
    let text = |k: usize| format!("{tag} message {k}");
    let half = MSGS / 2;
    let t_send = Instant::now();
    let mut m_all = true;
    for k in 0..MSGS {
        if k == half {
            let got = poll_store(&mut m, 300, |st| (held_for(st, &o_id) >= half).then_some(()));
            m_all &= got.is_some();
            let anchors: Vec<&App> = std::iter::once(&r1).chain(r2.as_ref()).collect();
            eprintln!("[{tag}] first half sent, {:.1} s after the first send (M has all of it: {}): {}", t_send.elapsed().as_secs_f64(), got.is_some(), holdings(&m, &anchors, &o_id));
            if got.is_none() {
                // why not: M's duty for O, and the key it serves under
                let why = m.peek(|st| {
                    let d: Vec<(bool, bool, bool)> = hp_identity::mailbox_store::duties(st).map(|v| v.iter().map(|d| (d.owner == o_id, d.serving, *d.key.expose_secret() == key)).collect()).unwrap_or_default();
                    let aks = hp_identity::account::current_aks(st, &o_id).ok().flatten().map(|a| a.mbox_keys.iter().any(|k| *k.expose_secret() == key));
                    format!("duties (for O, serving, O's key) {d:?}; O's set at M has the key: {aks:?}")
                });
                eprintln!("[{tag}] at M: {why}");
                let e = clock.now_ms() / DAY_MS;
                let k = hp_crypto::SecretBytes::from_array(key);
                let mt: Vec<[u8; 8]> = (e.saturating_sub(3)..=e + 3).map(|ep| hp_crypto::tag(&k, hp_crypto::TagKind::Mailbox, ep)).collect();
                let out = s[0].peek(|st| {
                    let mut q = st.conn().prepare("SELECT bundle FROM outbox WHERE to_account = ?1").unwrap();
                    let rows: Vec<Option<Vec<u8>>> = q.query_map([&o_id[..]], |r| r.get(0)).unwrap().flatten().collect();
                    let built: Vec<Vec<u8>> = rows.iter().flatten().cloned().collect();
                    let with = built.iter().filter(|b| hp_wire::Bundle::decode(b).is_ok_and(|x| x.tags()[1..4].iter().any(|t| mt.contains(t)))).count();
                    (rows.len(), built.len(), with)
                });
                eprintln!("[{tag}] S1's outbox to O (rows, built, with a mailbox tag of O): {out:?}; carried with a mailbox tag of O: M {}, R1 {}", tagged(&m, hp_store::BucketKind::Carried, &mt), tagged(&r1, hp_store::BucketKind::Carried, &mt));
            }
            clock.0.fetch_add(DAY_MS, std::sync::atomic::Ordering::Relaxed);
        }
        let i = k % 3;
        s[i].tx.send(Command::SendText { conv: conv_o[i], text: text(k), reply_to: None, preview: None });
    }
    // The senders leave once M holds every message, or after 300 s (the anchors may hold them
    // instead: then the log says so, and the asserts below decide).
    let got = poll_store(&mut m, 300, |st| (held_for(st, &o_id) >= MSGS).then_some(()));
    m_all &= got.is_some();
    let anchors: Vec<&App> = std::iter::once(&r1).chain(r2.as_ref()).collect();
    eprintln!("[{tag}] all sent, {:.1} s after the first send (M has all: {}): {}", t_send.elapsed().as_secs_f64(), got.is_some(), holdings(&m, &anchors, &o_id));
    std::thread::sleep(Duration::from_secs(5));
    if back == Back::Alone {
        // M's bucket has some bundles that are no messages, so its number doesn't say enough here:
        // each message's own bundle has to be there
        let mut sent: Vec<Vec<u8>> = Vec::new();
        for x in &s {
            sent.extend(x.peek(|st| {
                let mut q = st.conn().prepare("SELECT o.bundle_id FROM outbox o JOIN message m ON m.conv_id = o.conv_id AND m.message_id = o.message_id WHERE o.to_account = ?1 AND m.content_type = 1 AND o.bundle_id IS NOT NULL").unwrap();
                q.query_map([&o_id[..]], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect::<Vec<Vec<u8>>>()
            }));
        }
        assert_eq!(sent.len(), MSGS, "a bundle for each message");
        let all = poll_store(&mut m, 60, |st| {
            let held = st.relay().items(hp_store::BucketKind::Mailbox).ok()?;
            sent.iter().all(|b| held.iter().any(|(o, id, _)| o.as_slice() == o_id && id[..] == b[..])).then_some(())
        });
        if all.is_none() {
            let ids = |x: &App, k| x.peek(|st| st.relay().items(k).map(|v| v.iter().map(|(_, id, _)| id.to_vec()).collect::<std::collections::BTreeSet<Vec<u8>>>()).unwrap_or_default());
            let (at_m, m_carried, r_carried) = (ids(&m, hp_store::BucketKind::Mailbox), ids(&m, hp_store::BucketKind::Carried), ids(&r1, hp_store::BucketKind::Carried));
            for (i, x) in s.iter().enumerate() {
                let rows: Vec<(Vec<u8>, i64, Option<i64>)> = x.peek(|st| {
                    let mut q = st.conn().prepare("SELECT o.bundle_id, o.created_ms, m.sent_ms FROM outbox o JOIN message m ON m.conv_id = o.conv_id AND m.message_id = o.message_id WHERE o.to_account = ?1 AND m.content_type = 1 AND o.bundle_id IS NOT NULL").unwrap();
                    q.query_map([&o_id[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|r| r.unwrap()).collect()
                });
                for (id, created, sent_ms) in rows.iter().filter(|r| !at_m.contains(&r.0)) {
                    eprintln!("[{tag}] missing at M: S{} row made {} s ago, message written {:?} s ago; carried by M {}, by R1 {}", i + 1, (clock.now_ms() as i64 - created) / 1000, sent_ms.map(|t| (clock.now_ms() as i64 - t) / 1000), m_carried.contains(id), r_carried.contains(id));
                }
            }
        }
        assert!(all.is_some(), "M has every message before everyone else goes");
    }
    let senders: Vec<Stopped> = s.into_iter().map(App::stop).collect();
    clock.0.fetch_add(DAY_MS, std::sync::atomic::Ordering::Relaxed);
    {
        let (e, k) = (clock.now_ms() / DAY_MS, hp_crypto::SecretBytes::from_array(key));
        let mt: Vec<[u8; 8]> = (e.saturating_sub(4)..=e + 3).map(|ep| hp_crypto::tag(&k, hp_crypto::TagKind::Mailbox, ep)).collect();
        let n: Vec<usize> = anchors.iter().map(|a| tagged(a, hp_store::BucketKind::Carried, &mt)).collect();
        eprintln!("[{tag}] as O returns, bundles with a mailbox tag of O carried by the relays (R1, then R2): {n:?}");
    }

    // With the mailbox alone, the relay stops too, and takes its copies along (orch, 8004985413).
    let (mut r1, mut r2, mut gone) = (Some(r1), r2, senders);
    if back == Back::Alone {
        gone.extend(r1.take().map(App::stop));
    }

    // 7. O returns, 48 h after it left.
    if different_anchor {
        world.block(ho, hr1);
    }
    let t = Instant::now();
    let mut o = App::reopen(o_saved);
    let mut at: std::collections::BTreeMap<String, f64> = std::collections::BTreeMap::new();
    let mut shown = 0usize;
    let end = Instant::now() + Duration::from_secs(300);
    while at.len() < MSGS && Instant::now() < end {
        if let Some(e) = o.rx.recv_timeout(Duration::from_millis(100)) {
            if let Event::MessageReceived { item, .. } = &e
                && item.text.starts_with(&format!("{tag} message "))
            {
                shown += 1;
                at.entry(item.text.clone()).or_insert(t.elapsed().as_secs_f64());
            }
            o.log.push(e);
        }
    }
    let times: Vec<f64> = at.values().copied().collect();
    let within = times.iter().filter(|&&x| x <= 60.0).count();
    let what = match back {
        Back::Relays => "M1: from the mailbox",
        Back::OtherAnchor => "M2: from the mailbox, through another anchor",
        Back::Alone => "M1: from the mailbox alone",
    };
    if !times.is_empty() {
        report(&format!("{what}, after the return"), &times, "≥ 99 % within 60 s");
    }
    let anchors: Vec<&App> = r1.iter().chain(r2.as_ref()).collect();
    eprintln!("[{tag}] {} of {MSGS} received ({within} within 60 s), {shown} shown, in {:.1} s; left: {}", at.len(), t.elapsed().as_secs_f64(), holdings(&m, &anchors, &o_id));

    let missing: Vec<usize> = (0..MSGS).filter(|k| !at.contains_key(&text(*k))).collect();
    if !missing.is_empty() {
        eprintln!("[{tag}] not received: {} (first {:?}, last {:?})", missing.len(), missing.first(), missing.last());
    }

    // V10: no anchor or mailbox announced a mailbox tag of O, for any epoch of the run
    if different_anchor {
        let now_e = clock.now_ms() / DAY_MS;
        let k = hp_crypto::SecretBytes::from_array(key);
        for ep in now_e.saturating_sub(4)..=now_e + 4 {
            let t = hp_crypto::tag(&k, hp_crypto::TagKind::Mailbox, ep);
            assert_eq!(store.announced(&hp_net::tagdir::held_infohash(&t)), 0, "V10: an IH_held for a mailbox tag of O is announced");
            assert_eq!(store.announced(&hp_net::tagdir::tag_infohash(&t)), 0, "V10: an IH_tag for a mailbox tag of O is announced");
        }
    }
    assert!(m_all, "the mailbox M held every message before O returned");
    assert_eq!(at.len(), MSGS, "none lost: every message reaches O");
    assert_eq!(shown, MSGS, "no message shown twice");
    assert!(within * 100 >= MSGS * 99, "≥ 99 % within 60 s of the return: {within} of {MSGS}");
    for x in gone {
        let _ = std::fs::remove_dir_all(&x.dir);
    }
    drop((r1.take(), r2.take(), m));
}

#[test]
#[ignore = "heavy: about 5 min in a release build; run as the comment above says"]
fn mailbox_m1_the_owner_collects_from_its_mailbox_after_48_hours() {
    mailbox_delivery("m1", Back::Relays);
}

#[test]
#[ignore = "heavy: about 5 min in a release build; run as the comment above says"]
fn mailbox_m2_the_owner_returns_through_another_anchor_and_collects_from_its_mailbox() {
    mailbox_delivery("m2", Back::OtherAnchor);
}

/// M1 again, but at the return the mailbox is the only device up that ever held a message, and the
/// only one at all besides the owner: no relay and no sender. Both are behind NATs and find each other
/// by the DHT alone.
#[test]
#[ignore = "heavy: about 5 min in a release build; run as the comment above says"]
fn mailbox_m1_the_owner_collects_from_its_mailbox_alone() {
    mailbox_delivery("m1a", Back::Alone);
}

// ------------------------------------------------------------------------------------------------
// M5a §9.2 M10: the restore's speed, and the push (§6.3 step 6).

/// The devices of account `id` as `s` has them.
fn devices_of(s: &mut Store, id: &[u8; 32]) -> Vec<[u8; 16]> {
    hp_identity::account::load_manifest(s, id).ok().flatten().map(|(m, _)| m.devices.iter().map(|d| d.device_id).collect()).unwrap_or_default()
}

/// M10's fourth run in small: A's old device goes on running, with its links to every contact, so no
/// contact has a reason to look for another one, and none writes. A2, restored from the words, tells
/// them: every contact has A2 alone in its manifest of A, also Y, which is off meanwhile and hears it
/// from its anchor when it comes back. Then the contacts write, and A2 gets it, from R too, which is a
/// relay: its beacon names the other relay R2, where its object is (§6.3).
#[test]
fn m10_every_contact_drops_the_old_device_that_still_runs() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 230), None);
    let hr2 = world.add_host(Ipv4Addr::new(203, 0, 113, 229), None);
    let nat = |last: u8| behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, last));
    let (ha, hx, hy, hz, ha2) = (nat(71), nat(72), nat(73), nat(74), nat(75));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut r = App::start("m10-r", &world, &store, hr, true, 9);
    let mut r2 = App::start("m10-r2", &world, &store, hr2, true, 8);
    let mut a = App::start("m10-a", &world, &store, ha, false, 1);
    let mut x = App::start("m10-x", &world, &store, hx, false, 2);
    let mut y = App::start("m10-y", &world, &store, hy, false, 3);
    let mut z = App::start("m10-z", &world, &store, hz, false, 5);
    accounts(&mut [&mut r, &mut r2, &mut a, &mut x, &mut y, &mut z], &["R", "R2", "A", "X", "Y", "Z"]);
    a.wait(120, "A registered at an anchor", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:")).then_some(()));
    let mut convs = Vec::new();
    for (peer, name) in [(&mut r, "R"), (&mut x, "X"), (&mut y, "Y"), (&mut z, "Z")] {
        a.log.clear();
        a.tx.send(Command::CreateInvite { reusable: false });
        let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
        peer.tx.send(Command::OpenInvite { link });
        a.conv_named(120, name);
        convs.push(peer.conv_named(60, "A"));
    }
    a.tx.send(Command::ShowPhrase { auth: hp_node::api::Secret::new("any".into()) });
    let words = a.wait(10, "the phrase", |e| if let Event::Phrase(p) = e { Some(p.clone()) } else { None });
    let keys = RecoveryKeys::derive(&words.with_words(hp_crypto::bip39::seed_from_mnemonic).expect("the phrase"));
    let id = |n: &App| n.peek(|s| hp_identity::Account::load(s).unwrap().account_id);
    let (a_id, r_id) = (id(&a), id(&r));
    // as if the day to the next choice of mailboxes were over
    let saved = a.stop();
    saved.peek(|s| s.conn().execute("DELETE FROM settings WHERE key = 'mailbox_choice_ms'", []).unwrap());
    let mut a = App::reopen(saved);
    a.wait(30, "A started again", |e| matches!(e, Event::Started { .. }).then_some(()));
    a.until_store(300, "R as A's mailbox", |s| hp_identity::account::current_mailboxes(s).ok()?.iter().any(|m| m.active && m.account_id == r_id).then_some(()));
    let week = || hp_identity::backup::week_of(SystemClock.now_ms());
    r.until_store(300, "a backup with all four at R", |s| {
        let w = week();
        let (_, sealed) = held_backup(s, &keys, w, SystemClock.now_ms()).or_else(|| held_backup(s, &keys, w.saturating_sub(1), SystemClock.now_ms()))?;
        let blob = hp_wire::backup::AccountBackupV2::decode(&keys.open_v2(&a_id, &sealed)?).ok()?;
        (blob.contacts.len() == 4).then_some(())
    });
    let old = a.peek(|s| devices_of(s, &a_id));
    // Y is off from here on; its anchor keeps what comes
    let y = y.stop();

    let mut a2 = App::start("m10-b", &world, &store, ha2, false, 4);
    a2.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
    let t = Instant::now();
    a2.tx.send(Command::RestoreAccount { words, display_name: "A".into() });
    a2.wait(60, "account restored", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    a2.wait(180, "the backup", |e| matches!(e, Event::RestoreApplied { contacts: 4, .. }).then_some(()));
    eprintln!("[m10] the backup is in after {:.1} s", t.elapsed().as_secs_f64());
    let new = a2.peek(|s| devices_of(s, &a_id));
    assert!(new.len() == 1 && new != old);
    for (n, name) in [(&mut r, "R"), (&mut x, "X"), (&mut z, "Z")] {
        n.until_store(180, &format!("A2 alone at {name}"), |s| (devices_of(s, &a_id) == new).then_some(()));
        eprintln!("[m10] {name} knows A2 after {:.1} s", t.elapsed().as_secs_f64());
    }
    a2.until_store(180, "the push's end", |s| hp_identity::restore::restored_accounts(s).ok()?.is_empty().then_some(()));
    let notices: i64 = a2.peek(|s| s.conn().query_row("SELECT count(*) FROM outbox WHERE kind = 5", [], |r| r.get(0)).unwrap());
    eprintln!("[m10] the push ended after {:.1} s, {notices} of its notices in the outbox", t.elapsed().as_secs_f64());
    assert!(notices >= 1, "Y was reached by none");
    let back = Instant::now();
    let mut y = App::reopen(y);
    y.until_store(180, "A2 alone at Y", |s| (devices_of(s, &a_id) == new).then_some(()));
    eprintln!("[m10] Y knows A2 {:.1} s after it came back", back.elapsed().as_secs_f64());
    // §6.3 step 3: they have A2's new address key set too, before anybody has written. The one of the
    // backup is listened on for a while only
    let own = a2.peek(|s| hp_identity::account::current_aks_version(s, &a_id).unwrap().unwrap());
    for (n, name) in [(&mut r, "R"), (&mut x, "X"), (&mut y, "Y"), (&mut z, "Z")] {
        n.until_store(180, &format!("A2's set at {name}"), |s| (hp_identity::account::current_aks_version(s, &a_id).unwrap() == Some(own)).then_some(()));
        eprintln!("[m10] {name} has A2's set after {:.1} s", t.elapsed().as_secs_f64());
    }
    // the old device ran all the time, and has nothing of what comes now
    for ((n, name), conv) in [(&mut r, "R"), (&mut x, "X"), (&mut y, "Y"), (&mut z, "Z")].into_iter().zip(convs) {
        let text = format!("{name} to A's new phone");
        n.tx.send(Command::SendText { conv, text: text.clone(), reply_to: None, preview: None });
        a2.wait(180, &format!("{name}'s message"), |e| matches!(e, Event::MessageReceived { item, .. } if item.text == text).then_some(()));
    }
    std::thread::sleep(Duration::from_secs(5));
    while let Some(e) = a.rx.recv_timeout(Duration::from_millis(10)) {
        a.log.push(e);
    }
    assert!(!a.log.iter().any(|e| matches!(e, Event::MessageReceived { .. })), "the old phone gets nothing");
}

/// M5a §6.3: both ends of a join hold the same `reintro_secret`, by a reusable link and by a single-use
/// one, and also when the joiner opens the link again after its request went out: the join goes on
/// (M1a §6.6). It used to begin anew, and with a single-use link it then never ended: the inviter
/// answers the first request only, under a tag that nobody listened on any more.
#[test]
fn both_ends_of_a_join_hold_the_same_secret() {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 231), None);
    let nat = |last: u8| behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, last));
    let hosts = [nat(81), nat(82), nat(83), nat(84), nat(85)];
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut r = App::start("rs-relay", &world, &store, hr, true, 9);
    let mut a = App::start("rs-a", &world, &store, hosts[0], false, 1);
    let mut js: Vec<App> = (1..5u64).map(|i| App::start(&format!("rs-j{i}"), &world, &store, hosts[i as usize], false, 1 + i)).collect();
    accounts(&mut [&mut r, &mut a], &["R", "A"]);
    accounts(&mut js.iter_mut().collect::<Vec<_>>(), &["J1", "J2", "J3", "J4"]);
    a.wait(120, "A registered at an anchor", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:")).then_some(()));
    let a_id = a.peek(|s| hp_identity::Account::load(s).unwrap().account_id);
    let secret = |n: &App, of: &[u8; 32]| n.peek(|s| hp_identity::beacon_store::reintro_secrets(s).unwrap().into_iter().find(|(x, _)| x == of).map(|(_, k)| *k.expose_secret()));
    let mut seen = std::collections::BTreeSet::new();
    for (i, j) in js.iter_mut().enumerate() {
        let (reusable, twice) = (i < 2, i % 2 == 1);
        let j_id = j.peek(|s| hp_identity::Account::load(s).unwrap().account_id);
        a.log.clear();
        a.tx.send(Command::CreateInvite { reusable });
        let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
        j.tx.send(Command::OpenInvite { link: link.clone() });
        if twice {
            j.until_store(120, "the request is out", |s| s.conn().query_row("SELECT 1 FROM joining WHERE state >= 2", [], |_| Ok(())).ok());
            j.tx.send(Command::OpenInvite { link });
        }
        let end = Instant::now() + Duration::from_secs(300);
        let both = loop {
            while let Some(e) = a.rx.recv_timeout(Duration::from_millis(200)) {
                if let Event::ContactRequest { id, .. } = &e {
                    a.tx.send(Command::AnswerRequest { id: *id, accept: true });
                }
                a.log.push(e);
            }
            let both = (secret(&a, &j_id), secret(j, &a_id));
            if both.0.is_some() && both.1.is_some() {
                break both;
            }
            assert!(Instant::now() < end, "reusable {reusable}, twice {twice}: {:?}", (both.0.is_some(), both.1.is_some()));
            std::thread::sleep(Duration::from_secs(1));
        };
        // a second request can be answered after the first: what stands in the end counts
        let mut both = both;
        for _ in 0..if twice { 30 } else { 5 } {
            while let Some(e) = a.rx.recv_timeout(Duration::from_millis(200)) {
                if let Event::ContactRequest { id, .. } = &e {
                    a.tx.send(Command::AnswerRequest { id: *id, accept: true });
                }
            }
            std::thread::sleep(Duration::from_secs(1));
            both = (secret(&a, &j_id), secret(j, &a_id));
        }
        assert!(both.0 == both.1, "reusable {reusable}, twice {twice}: not the same");
        assert!(seen.insert(both.0), "each contact has one of its own");
    }
}

// ------------------------------------------------------------------------------------------------
// M4 §6.1, *Senders*: a sender's anchor takes its messages to the recipient's (orch, issue #1,
// 8199861527).

/// Two contacts who can't reach each other, each at relays of its own.
struct Apart {
    world: World,
    store: SimDhtStore,
    relays: Vec<App>,
    a: App,
    b: App,
    /// The conversation at A and at B.
    conv: (ConvId, ConvId),
}

const A_IP: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 11);

/// `split`: there are two relays, and each of A and B reaches one of them only. Else there are six,
/// which both can reach.
fn apart(tag: &str, split: bool) -> Apart {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let ha = behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, A_IP);
    let hb = behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, 12));
    let hr: Vec<HostId> = (0..if split { 2 } else { 6 }).map(|i| world.add_host(Ipv4Addr::new(203, 0, 113 + i, 20), None)).collect();
    if split {
        world.block(ha, hr[1]);
        world.block(hb, hr[0]);
    }
    let mut relays: Vec<App> = hr.iter().enumerate().map(|(i, h)| App::start(&format!("{tag}-r{i}"), &world, &store, *h, true, 20 + i as u64)).collect();
    for r in &mut relays {
        accounts(&mut [r], &["R"]);
        r.wait(60, "relay", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("RelayReady")).then_some(()));
    }
    let mut a = App::start(&format!("{tag}-a"), &world, &store, ha, false, 1);
    let mut b = App::start(&format!("{tag}-b"), &world, &store, hb, false, 2);
    accounts(&mut [&mut a, &mut b], &["A", "B"]);
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link });
    let added = |e: &Event| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None };
    let cb = b.wait(120, "contact at B", added);
    let ca = a.wait(60, "contact at A", added);
    reachable(&mut a, &mut b);
    for n in [&mut a, &mut b] {
        n.wait(120, "registered at an anchor", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:") && !stage.starts_with("Registered { ok: 0")).then_some(()));
    }
    // the sets and manifests settle, then there is no way between the two any more
    std::thread::sleep(Duration::from_secs(10));
    world.block(ha, hb);
    let (sa, sb) = (a.stop(), b.stop());
    Apart { a: App::reopen(sa), b: App::reopen(sb), world, store, relays, conv: (ca, cb) }
}

/// Somebody who knows B's tags, X, says that it is B's anchor, takes what comes and says nothing.
/// B's message is at B's anchor all the same within 30 s, and B has it soon after it comes back. A's
/// address never comes to X.
#[test]
fn a_message_is_taken_to_the_recipients_anchor_past_one_who_only_says_so() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut p = apart("past", true);
    p.a.wait(60, "A's account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    p.b.wait(60, "B's account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    let tags: Vec<[u8; 8]> = p.b.peek(|s| {
        let me = hp_identity::account::Account::load(s).unwrap();
        let k = hp_crypto::SecretBytes::from_array(*hp_identity::account::own_aks(s, &me).unwrap().tag_key.expose_secret());
        let now = SystemClock.now_ms() / hp_wire::consts::TAG_EPOCH.as_millis() as u64;
        [now, now + 1].iter().map(|e| hp_crypto::tag(&k, hp_crypto::TagKind::Device(&me.device.device_id), *e)).collect()
    });
    p.b.wait(120, "B at its anchor", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:") && !stage.starts_with("Registered { ok: 0")).then_some(()));
    // X, a relay with a client of its own that registers B's tags. Neither A nor B anchors there
    let hx = p.world.add_host(Ipv4Addr::new(203, 0, 119, 20), None);
    p.world.block(p.a.host, hx);
    p.world.block(p.b.host, hx);
    let mut x = App::start("past-x", &p.world, &p.store, hx, true, 9);
    accounts(&mut [&mut x], &["X"]);
    x.wait(60, "relay", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("RelayReady")).then_some(()));
    let hy = p.world.add_host(Ipv4Addr::new(192, 0, 2, 66), None);
    for r in &p.relays {
        p.world.block(r.host, hy);
    }
    let mut cfg = hp_net::node::NetConfig::new(false);
    cfg.pow_bits = 4;
    let mut y = hp_netsim::SimNode::start(&p.world, &p.store, hy, cfg, 77);
    y.net.send(hp_net::node::NetCmd::SetMyTags { tags: hp_net::tagdir::Tags(tags), held: Default::default() });
    let end = Instant::now() + Duration::from_secs(120);
    while !std::iter::from_fn(|| y.events.try_recv().ok()).any(|e| matches!(e, hp_net::node::NetEvent::Registered { ok: 2.., .. })) {
        assert!(Instant::now() < end, "X never said that it is B's anchor");
        std::thread::sleep(Duration::from_millis(100));
    }
    p.world.tap(hx);
    let saved = p.b.stop();
    std::thread::sleep(Duration::from_secs(5));
    let bundles = |s: &mut Store| -> Vec<Vec<u8>> { s.conn().prepare("SELECT bundle_id FROM outbox WHERE bundle_id IS NOT NULL").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect() };
    let before = p.a.peek(bundles);
    let t = Instant::now();
    p.a.tx.send(Command::SendText { conv: p.conv.0, text: "past X".into(), reply_to: None, preview: None });
    let ids = p.a.until_store(20, "the message's bundle", |s| Some(bundles(s).into_iter().filter(|i| !before.contains(i)).collect::<Vec<_>>()).filter(|v| !v.is_empty()));
    let has = |s: &mut Store| s.relay().carried().unwrap().iter().any(|c| ids.iter().any(|i| i[..] == c.1[..])).then_some(());
    p.relays[1].until_store(30, "it at B's anchor", has);
    eprintln!("[past] at B's anchor after {:?}", t.elapsed());
    x.until_store(10, "X took it too", has);
    let t = Instant::now();
    p.b = App::reopen(saved);
    p.b.wait(60, "the message", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == "past X").then_some(()));
    eprintln!("[past] B has it {:?} after it came back", t.elapsed());
    assert!(!p.world.tapped().is_empty(), "control: somebody came to X");
    assert!(p.world.tapped().iter().all(|s| *s.ip() != A_IP), "X saw A's address");
    y.shutdown();
}

/// Whoever wants word of a tag hears "brought" once a message for it is at the recipient's anchor, and
/// "nobody" for one that nobody announces. And a piece that lies at somebody else's anchor comes over the
/// own one, so that relay never sees the address of who wants it (M5b layouts §5.5).
#[test]
fn an_anchor_says_what_came_of_an_errand_and_fetches_a_piece() {
    use hp_net::node::{NetCmd, NetEvent};
    use hp_net::tagdir::{Sealed, Tags};
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut p = apart("errand", true);
    p.a.wait(60, "A's account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    p.b.wait(60, "B's account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    for (n, who) in [(&mut p.a, "A at its anchor"), (&mut p.b, "B at its anchor")] {
        n.wait(120, who, |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:") && !stage.starts_with("Registered { ok: 0")).then_some(()));
    }
    let to_b = p.b.peek(|s| {
        let me = hp_identity::account::Account::load(s).unwrap();
        let k = hp_crypto::SecretBytes::from_array(*hp_identity::account::own_aks(s, &me).unwrap().tag_key.expose_secret());
        hp_crypto::tag(&k, hp_crypto::TagKind::Device(&me.device.device_id), SystemClock.now_ms() / hp_wire::consts::TAG_EPOCH.as_millis() as u64)
    });
    // Z is at A's relay and can't reach B's; W is at B's, with a piece of its own there
    const Z_IP: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 77);
    let (hz, hw) = (p.world.add_host(Z_IP, None), p.world.add_host(Ipv4Addr::new(192, 0, 2, 78), None));
    p.world.block(hz, p.relays[1].host);
    p.world.block(hw, p.relays[0].host);
    p.world.block(hz, hw);
    p.world.tap(p.relays[1].host);
    let node = |h, seed| {
        let mut cfg = hp_net::node::NetConfig::new(false);
        cfg.pow_bits = 4;
        hp_netsim::SimNode::start(&p.world, &p.store, h, cfg, seed)
    };
    let (mut z, mut w) = (node(hz, 77), node(hw, 78));
    fn wait<T>(n: &mut hp_netsim::SimNode, what: &str, mut f: impl FnMut(NetEvent) -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(120);
        loop {
            match n.events.try_recv() {
                Ok(e) => {
                    if let Some(t) = f(e) {
                        return t;
                    }
                }
                Err(_) => {
                    assert!(Instant::now() < end, "{what}");
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    }
    let (piece, none, nowhere) = ([0xA1; 8], [0xA2; 8], [0xA3; 8]);
    w.net.send(NetCmd::SetObject(vec![(piece, Sealed(vec![7; 5_000]))]));
    // an anchor serves whoever has a tag there
    for (n, t) in [(&z, [0xB1; 8]), (&w, [0xB2; 8])] {
        n.net.send(NetCmd::SetMyTags { tags: Tags(vec![t]), held: Default::default() });
    }
    let at = wait(&mut w, "W has an anchor", |e| if let NetEvent::Anchors(a) = e { a.0.first().copied() } else { None });
    let (mut by, mut on) = (None, false);
    wait(&mut z, "Z has an anchor", |e| {
        match e {
            NetEvent::AnchorLinks(v) => by = v.first().copied(),
            NetEvent::Registered { ok: 1.., .. } => on = true,
            _ => {}
        }
        by.filter(|_| on)
    });
    let by = by.unwrap();
    std::thread::sleep(Duration::from_secs(5));

    let t = Instant::now();
    z.net.send(NetCmd::TakeThere { by, tags: Tags(vec![to_b, nowhere]) });
    p.a.tx.send(Command::SendText { conv: p.conv.0, text: "an errand".into(), reply_to: None, preview: None });
    let mut heard = std::collections::BTreeMap::new();
    wait(&mut z, "word of both tags", |e| {
        if let NetEvent::There(v) = e {
            for (tag, what) in v {
                eprintln!("[errand] {what:?} after {:?}", t.elapsed());
                heard.insert(tag.0, what);
            }
        }
        (heard.len() == 2).then_some(())
    });
    use hp_wire::net::ThereStatus::{Brought, Nobody};
    assert_eq!((heard[&to_b], heard[&nowhere]), (Brought, Nobody));
    p.b.wait(60, "the message", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == "an errand").then_some(()));

    let t = Instant::now();
    z.net.send(NetCmd::AskThrough { by, at, tags: Tags(vec![piece, none]) });
    let mut got = std::collections::BTreeMap::new();
    wait(&mut z, "both answers", |e| {
        match e {
            NetEvent::ObjectPiece { by, tag, piece } => {
                assert!(by.0 == at.node_key);
                got.insert(tag.0, piece.map(|p| p.0.len()));
            }
            NetEvent::There(v) => panic!("{v:?}"),
            _ => {}
        }
        (got.len() == 2).then_some(())
    });
    eprintln!("[errand] the piece after {:?}", t.elapsed());
    assert_eq!((got[&piece], got[&none]), (Some(5_000), None));
    assert!(!p.world.tapped().is_empty(), "control: somebody came to B's anchor");
    assert!(p.world.tapped().iter().all(|s| *s.ip() != Z_IP), "B's anchor saw Z's address");
    z.shutdown();
    w.shutdown();
}

/// What a message takes between two contacts whose punch fails, both on, 30 each way: over what the
/// two have found for it (`HP_SIM_SPLIT` unset: a relayed link, or a link to the other one's anchor),
/// or from anchor to anchor alone (`HP_SIM_SPLIT=1`: neither reaches the other's relay).
#[test]
#[ignore]
fn latency_chat_without_a_direct_link() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let split = std::env::var("HP_SIM_SPLIT").is_ok_and(|v| v == "1");
    let mut p = apart("chat", split);
    for (n, who) in [(&mut p.a, "A"), (&mut p.b, "B")] {
        n.wait(60, who, |e| matches!(e, Event::AccountReady { .. }).then_some(()));
        n.wait(120, "at its anchor", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:") && !stage.starts_with("Registered { ok: 0")).then_some(()));
    }
    let (mut first, mut rest) = (Vec::new(), Vec::new());
    for i in 0..60 {
        let (from, to, conv) = if i % 2 == 0 { (&mut p.a, &mut p.b, p.conv.0) } else { (&mut p.b, &mut p.a, p.conv.1) };
        to.log.clear();
        let text = format!("message {i}");
        let t = Instant::now();
        from.tx.send(Command::SendText { conv, text: text.clone(), reply_to: None, preview: None });
        to.wait(120, "the message", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == text).then_some(()));
        if i < 2 { &mut first } else { &mut rest }.push(t.elapsed().as_secs_f64());
        std::thread::sleep(Duration::from_millis(500));
    }
    eprintln!("[latency] the first each way: {first:.2?}");
    report(if split { "chat from anchor to anchor" } else { "chat, punch fails, six relays" }, &rest, "none; information");
}
