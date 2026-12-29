//! M4 acceptance (brief step 3; spec §9.2) items 3, 4 and 6 with full `hp-node` engines on the
//! simulated internet. Each engine has its own runtime and real time; only its internet node is
//! simulated (`SimNetFactory`). The harness is a copy of `app.rs`'s (test files cannot share code
//! without a common module), without the phone models.
//!
//! What these tests do not cover, and why (see `docs/reviews/M4-acceptance-gaps.md`):
//! - item 3, "B sends a request and a message": a joiner has no conversation until the inviter
//!   replies, and first messages carried with a request are not built;
//! - item 3, "A returns through a different relay" is read as HLD §7.4 states it: A returns
//!   anchored at another relay (R2) and collects from the holder (R1), its anchor of before. The test
//!   blocks A from R1 until A has anchored at R2 (`World::block`), then lets the collection reach R1;
//! - item 6, "presence lookups fail": the internet node's clock is real time and the simulated DHT
//!   never expires items, so the lapse of the old record cannot be shown here yet.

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
    world: World,
    store: SimDhtStore,
    host: HostId,
    relay: bool,
    seed: u64,
    name: String,
    keep: bool,
}

/// What `App::stop` returns, for `App::reopen`.
struct Stopped {
    name: String,
    world: World,
    store: SimDhtStore,
    host: HostId,
    relay: bool,
    seed: u64,
    dir: PathBuf,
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
    fn start(name: &str, world: &World, store: &SimDhtStore, host: HostId, relay: bool, seed: u64) -> Self {
        let dir = std::env::temp_dir().join(format!("hp-acc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self::open(name, world, store, host, relay, seed, dir)
    }

    /// Stops the engine, keeping its store (the device goes offline).
    fn stop(mut self) -> Stopped {
        self.keep = true;
        self.tx.send(Command::Shutdown);
        self.wait(30, "stopped", |e| matches!(e, Event::Stopped).then_some(()));
        Stopped { name: self.name.clone(), world: self.world.clone(), store: self.store.clone(), host: self.host, relay: self.relay, seed: self.seed, dir: self.dir.clone() }
    }

    /// Starts a stopped engine again on its store (the device comes back).
    fn reopen(s: Stopped) -> Self {
        Self::open(&s.name, &s.world, &s.store, s.host, s.relay, s.seed, s.dir)
    }

    fn open(name: &str, world: &World, store: &SimDhtStore, host: HostId, relay: bool, seed: u64, dir: PathBuf) -> Self {
        Self::open_with(name, world, store, host, relay, seed, dir, None)
    }

    /// As `start`, for a relay whose router takes bundles with `floor` postage bits (feature
    /// `sim`; the acceptance-5 junk is minted cheaply at that floor).
    fn start_with_floor(name: &str, world: &World, store: &SimDhtStore, host: HostId, seed: u64, floor: u8) -> Self {
        let dir = std::env::temp_dir().join(format!("hp-acc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self::open_with(name, world, store, host, true, seed, dir, Some(floor))
    }

    #[allow(clippy::too_many_arguments)]
    fn open_with(name: &str, world: &World, store: &SimDhtStore, host: HostId, relay: bool, seed: u64, dir: PathBuf, floor: Option<u8>) -> Self {
        let mut cfg = Config::new(dir.clone());
        cfg.sim_min_postage = floor;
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
        Self { tx, rx, log: Vec::new(), dir, world: world.clone(), store: store.clone(), host, relay, seed, name: name.to_string(), keep: false }
    }

    /// The first event (logged or new) that `f` accepts within `secs`; panics with the node's
    /// recent network stages otherwise.
    fn wait<T>(&mut self, secs: u64, what: &str, mut f: impl FnMut(&Event) -> Option<T>) -> T {
        match self.try_wait(secs, &mut f) {
            Some(t) => t,
            None => {
                for e in self.log.iter().rev().take(120).collect::<Vec<_>>().into_iter().rev() {
                    match e {
                        Event::NetStage { stage } if !stage.starts_with("Alive") && !stage.starts_with("KnockPolled") => eprintln!("  [{}] {stage}", self.name),
                        Event::LinkStateChanged { lan_links } => eprintln!("  [{}] links {lan_links}", self.name),
                        _ => {}
                    }
                }
                panic!("[{}] timeout waiting for {what}", self.name);
            }
        }
    }

    /// As `wait`, but `None` on timeout (for "this must not happen" checks).
    fn try_wait<T>(&mut self, secs: u64, f: &mut impl FnMut(&Event) -> Option<T>) -> Option<T> {
        for e in &self.log {
            if let Some(t) = f(e) {
                return Some(t);
            }
        }
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if let Some(e) = self.rx.recv_timeout(Duration::from_millis(100)) {
                let hit = f(&e);
                self.log.push(e);
                if hit.is_some() {
                    return hit;
                }
            }
        }
        None
    }

    /// Takes every event that arrived so far into the log.
    fn drain(&mut self) {
        while let Some(e) = self.rx.recv_timeout(Duration::from_millis(10)) {
            self.log.push(e);
        }
    }

    fn count(&mut self, f: impl Fn(&Event) -> bool) -> usize {
        self.drain();
        self.log.iter().filter(|e| f(e)).count()
    }

    fn account(&mut self, display_name: &str) {
        self.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
        self.tx.send(Command::CreateAccount { display_name: display_name.into() });
        self.wait(60, "account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }
}

/// Every test here that starts engines runs one at a time, even under the default test threads:
/// each starts several engines in real time, and run together on a loaded machine the offline
/// first contacts missed their waits (M4 spec §15.26, 2026-12-09; locking only those, and
/// acceptance 5, still failed one run in two while the others ran beside them). A failed test
/// poisons the lock; the next one takes it anyway.
static HEAVY: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn heavy() -> std::sync::MutexGuard<'static, ()> {
    HEAVY.lock().unwrap_or_else(|p| p.into_inner())
}

fn behind(world: &World, public: Ipv4Addr) -> HostId {
    let nat = world.add_nat(NatCfg::new(Mapping::EndpointIndependent, Filtering::AddressPortDependent), public, None);
    world.add_host(Ipv4Addr::new(10, 0, 0, 2), Some(nat))
}

/// A contact request's fragments (M4c D7: 24; 13 before M4c).
const REQUEST_FRAGMENTS: u32 = hp_wire::consts::CONTACT_REQUEST_LEN.div_ceil(hp_wire::consts::FRAGMENT_DATA_LEN) as u32;

/// B's contact request is built (its 24 fragments in the outbox), whichever way the invite bundle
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

/// Everything in the outbox of `b` has been stamped and is with its router. Panics after `secs`.
fn all_built(b: &mut App, secs: u64) {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        b.log.retain(|e| !matches!(e, Event::Stats { .. }));
        b.tx.send(Command::Stats);
        let (rows, built) = b.wait(10, "stats", |e| if let Event::Stats { outbox, built, .. } = e { Some((u64::from(*outbox), *built)) } else { None });
        if rows > u64::from(REQUEST_FRAGMENTS) && built >= rows {
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    panic!("timeout: not all of the outbox was built");
}

fn is_contact(e: &Event) -> bool {
    matches!(e, Event::ContactAdded { .. })
}

/// Creates an invite and returns this one's id and link (earlier `InviteCreated` events in the
/// log are dropped first, since `wait` also matches logged events).
fn invite(a: &mut App, reusable: bool) -> (i64, String) {
    a.drain();
    a.log.retain(|e| !matches!(e, Event::InviteCreated { .. }));
    a.tx.send(Command::CreateInvite { reusable });
    a.wait(30, "invite", |e| if let Event::InviteCreated { id, link } = e { Some((*id, link.clone())) } else { None })
}

fn registered(e: &Event) -> Option<()> {
    matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:")).then_some(())
}

// ------------------------------------------------------------------------------------- item 3

/// Item 3 (§7.5). A creates an invite, caches it at its anchor R1 and goes offline. B opens the
/// link; its request is held at R1, and B goes offline. A second relay R2 starts meanwhile. A
/// returns and receives the held request; B returns and receives A's reply. The end state: the
/// contact is final on both sides and messages go both ways.
///
/// `reusable`: A's receipt shows as a `ContactRequest`, which A accepts (the acceptance is the
/// reply). Single use: A accepts at once, and its contact stays provisional (no `ContactAdded`)
/// until B's identity arrives, after B's return (orch, 2026-12-08: the end state is what counts).
///
/// `different_relay`: A comes back unable to reach R1, so it anchors at R2 only; then R1 becomes
/// reachable and A collects the request from it, as HLD §7.4 describes: it remembers its anchors of
/// before (M4 §6.1), over the restart too.
///
/// "B sends a request and a message": right after opening the link, before the bundle is in hand,
/// B writes a first message into the inviter's conversation (`JoinStarted`). It is queued, then sent
/// in the new session right after the request (M4 §15.21), held with the request, and shown at A
/// once A has accepted.
fn offline_first_contact(tag: &str, reusable: bool, different_relay: bool) {
    let _heavy = heavy();
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let h1 = world.add_host(Ipv4Addr::new(203, 0, 113, 201), None);
    let h2 = world.add_host(Ipv4Addr::new(203, 0, 113, 202), None);
    let ha = behind(&world, Ipv4Addr::new(192, 0, 2, 21));
    let hb = behind(&world, Ipv4Addr::new(192, 0, 2, 22));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut r1 = App::start(&format!("r1-{tag}"), &world, &store, h1, true, 31);
    let mut a = App::start(&format!("a-{tag}"), &world, &store, ha, false, 32);
    let mut b = App::start(&format!("b-{tag}"), &world, &store, hb, false, 33);
    r1.account("R1");
    a.account("A");
    b.account("B");
    a.wait(120, "A registered at R1", registered);
    b.wait(120, "B registered at R1", registered);
    let (_, link) = invite(&mut a, reusable);
    a.wait(60, "the anchor cached A's bundle", |e| matches!(e, Event::NetStage { stage } if stage == "InviteCached").then_some(()));
    std::thread::sleep(Duration::from_secs(3));
    let a_saved = a.stop();
    // B opens the link while A is away, sends its request, and leaves
    let t = Instant::now();
    b.tx.send(Command::OpenInvite { link });
    let conv_a: ConvId = b.wait(30, "JoinStarted", |e| if let Event::JoinStarted { conv } = e { Some(*conv) } else { None });
    // written at once, or, as people do, once the request has gone: A must be able to show it in
    // either case, so B's manifest goes ahead of it in either case (M1a §6.9)
    let first = Command::SendText { conv: conv_a, text: "a first message from B".into(), reply_to: None, preview: None };
    if different_relay {
        request_built(&mut b, 90, "B's request (A's bundle in hand)");
        b.tx.send(first);
    } else {
        b.tx.send(first);
        request_built(&mut b, 90, "B's request (A's bundle in hand)");
    }
    eprintln!("[item3 {tag}] B fetched A's bundle {:?} after opening the link", t.elapsed());
    // B leaves once all of it is stamped and has had time to go: the request, its manifest and the
    // message are 71 bundles, and on a busy computer 10 s were not enough for them
    all_built(&mut b, 120);
    std::thread::sleep(Duration::from_secs(5));
    let b_saved = b.stop();
    // a second relay appears while both are away
    let mut r2 = App::start(&format!("r2-{tag}"), &world, &store, h2, true, 34);
    r2.account("R2");
    std::thread::sleep(Duration::from_secs(5));
    // A returns
    if different_relay {
        world.block(ha, h1);
    }
    let mut a = App::reopen(a_saved);
    let t = Instant::now();
    if different_relay {
        a.wait(120, "A anchored at R2 (R1 unreachable)", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Anchored {")).then_some(()));
        eprintln!("[item3 {tag}] A anchored at R2 {:?} after coming back; R1 reachable again", t.elapsed());
        world.unblock(ha, h1);
    }
    if reusable {
        let req = a.wait(180, "B's held request at A", |e| if let Event::ContactRequest { id, .. } = e { Some(*id) } else { None });
        eprintln!("[item3 {tag}] A had B's held request {:?} after coming back", t.elapsed());
        a.tx.send(Command::AnswerRequest { id: req, accept: true });
    }
    // HLD §16 M4: "A returns ... and receives both": B's first message, while B is still away
    a.wait(120, "B's first message at A, B still away", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == "a first message from B").then_some(()));
    eprintln!("[item3 {tag}] A shows B's first message while B is away");
    std::thread::sleep(Duration::from_secs(if different_relay { 80 } else { 20 }));
    // B returns and receives the reply: the contact forms on both sides, then a message each way
    let mut b = App::reopen(b_saved);
    let t = Instant::now();
    let cb: ConvId = b.wait(150, "A's reply at B (contact)", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    let ca: ConvId = a.wait(120, "contact at A", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    eprintln!("[item3 {tag}] B had A's reply {:?} after coming back; contact at both", t.elapsed());
    a.tx.send(Command::SendText { conv: ca, text: "welcome".into(), reply_to: None, preview: None });
    b.wait(60, "A's message", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == "welcome").then_some(()));
    b.tx.send(Command::SendText { conv: cb, text: "thanks".into(), reply_to: None, preview: None });
    a.wait(60, "B's message", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == "thanks").then_some(()));
    assert_eq!(a.count(is_contact), 1);
    a.keep = false;
    b.keep = false;
    drop((r1, r2));
}

#[test]
fn offline_first_contact_reusable() {
    offline_first_contact("ofr", true, false);
}

#[test]
fn offline_first_contact_single_use() {
    offline_first_contact("ofs", false, false);
}

#[test]
fn offline_first_contact_inviter_returns_through_a_different_relay() {
    offline_first_contact("ofd", true, true);
}

/// Item 3, second part: no relay anywhere and both online. The single-use invite's knock (tier 4)
/// links them; contact both ways and a message each way.
#[test]
fn first_contact_with_no_relays_and_both_online_goes_through_the_knock() {
    let _heavy = heavy();
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let ha = behind(&world, Ipv4Addr::new(192, 0, 2, 31));
    let hb = behind(&world, Ipv4Addr::new(192, 0, 2, 32));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut a = App::start("a-knock", &world, &store, ha, false, 41);
    let mut b = App::start("b-knock", &world, &store, hb, false, 42);
    a.account("A");
    b.account("B");
    let (_, link) = invite(&mut a, false);
    let t = Instant::now();
    b.tx.send(Command::OpenInvite { link });
    let cb: ConvId = b.wait(120, "contact at B", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    let ca: ConvId = a.wait(60, "contact at A", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    eprintln!("[item3] contact through the knock {:?} after opening", t.elapsed());
    let via_knock = b.count(|e| matches!(e, Event::NetStage { stage } if stage.starts_with("Dialed { tier: Invite, ok: true") || stage.starts_with("Dialed { tier: Knock, ok: true")));
    assert!(via_knock > 0, "B linked through the invite knock (tier 4)");
    let relayed = b.count(|e| matches!(e, Event::NetStage { stage } if stage.starts_with("Dialed { tier: Relay, ok: true")));
    assert_eq!(relayed, 0, "no relay exists, so nothing was relayed");
    a.tx.send(Command::SendText { conv: ca, text: "hello B".into(), reply_to: None, preview: None });
    b.wait(60, "A's message", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == "hello B").then_some(()));
    b.tx.send(Command::SendText { conv: cb, text: "hello A".into(), reply_to: None, preview: None });
    a.wait(60, "B's message", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == "hello A").then_some(()));
}

// ------------------------------------------------------------------------------------- item 4

/// Item 4, single use: B and C open the same single-use link at the same moment, so both fetch
/// the bundle and both send a request. The first valid request wins; the other is rejected. A
/// ends with exactly one contact, exactly one of B and C gets a contact, and the other gets none.
#[test]
fn a_second_request_on_a_single_use_link_is_rejected() {
    let _heavy = heavy();
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 211), None);
    let ha = behind(&world, Ipv4Addr::new(192, 0, 2, 41));
    let hb = behind(&world, Ipv4Addr::new(192, 0, 2, 42));
    let hc = behind(&world, Ipv4Addr::new(192, 0, 2, 43));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut r = App::start("r-single", &world, &store, hr, true, 51);
    let mut a = App::start("a-single", &world, &store, ha, false, 52);
    let mut b = App::start("b-single", &world, &store, hb, false, 53);
    let mut c = App::start("c-single", &world, &store, hc, false, 54);
    for (n, name) in [(&mut r, "R"), (&mut a, "A"), (&mut b, "B"), (&mut c, "C")] {
        n.account(name);
    }
    a.wait(120, "A registered at R", registered);
    let (_, link) = invite(&mut a, false);
    b.tx.send(Command::OpenInvite { link: link.clone() });
    c.tx.send(Command::OpenInvite { link });
    a.wait(120, "the first contact at A", |e| is_contact(e).then_some(()));
    // both joiners had the bundle, so both could send a request
    for (n, who) in [(&mut b, "B"), (&mut c, "C")] {
        let got = n.try_wait(60, &mut |e: &Event| matches!(e, Event::NetStage { stage } if stage.starts_with("InviteBundle(")).then_some(()));
        eprintln!("[item4] {who} fetched the bundle: {}", got.is_some());
    }
    // give the loser every chance to be (wrongly) accepted
    let b_contact = b.try_wait(60, &mut |e: &Event| is_contact(e).then_some(())).is_some();
    let c_contact = c.try_wait(20, &mut |e: &Event| is_contact(e).then_some(())).is_some();
    let a_contacts = a.count(is_contact);
    eprintln!("[item4] single use: contacts at A {a_contacts}, B {b_contact}, C {c_contact}");
    assert_eq!(a_contacts, 1, "the inviter ends with exactly one contact");
    assert!(b_contact ^ c_contact, "exactly one of the two joiners became a contact");
}

/// Item 4, reusable: B, C and D join through one reusable link, each only after A confirms it
/// (no contact before `AnswerRequest`). A then revokes the link, and a fourth account E opening
/// it gets nowhere: A sees no request and E gets no contact.
#[test]
fn three_accounts_join_through_one_reusable_link_and_a_fourth_fails_after_revocation() {
    let _heavy = heavy();
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 221), None);
    let ha = behind(&world, Ipv4Addr::new(192, 0, 2, 51));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut r = App::start("r-reuse", &world, &store, hr, true, 61);
    let mut a = App::start("a-reuse", &world, &store, ha, false, 62);
    r.account("R");
    a.account("A");
    a.wait(120, "A registered at R", registered);
    let (iid, link) = invite(&mut a, true);
    a.wait(60, "the anchor cached A's bundle", |e| matches!(e, Event::NetStage { stage } if stage == "InviteCached").then_some(()));
    let mut joined = Vec::new();
    for (k, name) in ["B", "C", "D"].iter().enumerate() {
        let h = behind(&world, Ipv4Addr::new(192, 0, 2, 52 + k as u8));
        let mut j = App::start(&format!("{}-reuse", name.to_lowercase()), &world, &store, h, false, 63 + k as u64);
        j.account(name);
        j.tx.send(Command::OpenInvite { link: link.clone() });
        let t = Instant::now();
        let req = a.wait(150, &format!("{name}'s request"), |e| if let Event::ContactRequest { id, display_name, .. } = e { (display_name == name).then_some(*id) } else { None });
        // no contact before the inviter confirms
        assert!(j.try_wait(5, &mut |e: &Event| is_contact(e).then_some(())).is_none(), "{name} became a contact before A confirmed");
        a.tx.send(Command::AnswerRequest { id: req, accept: true });
        j.wait(150, &format!("contact at {name}"), |e| is_contact(e).then_some(()));
        eprintln!("[item4] {name} joined through the reusable link in {:?} (confirmed)", t.elapsed());
        joined.push(j);
    }
    assert_eq!(a.count(is_contact), 3, "three contacts through one reusable link");
    // revocation: the anchor drops the bundle, the tag's held requests go
    a.tx.send(Command::RevokeInvite { id: iid });
    std::thread::sleep(Duration::from_secs(10));
    let he = behind(&world, Ipv4Addr::new(192, 0, 2, 59));
    let mut e = App::start("e-reuse", &world, &store, he, false, 69);
    e.account("E");
    e.tx.send(Command::OpenInvite { link });
    let requests_before = a.count(|ev| matches!(ev, Event::ContactRequest { .. }));
    let got_bundle = e.try_wait(60, &mut |ev: &Event| matches!(ev, Event::NetStage { stage } if stage.starts_with("InviteBundle(")).then_some(())).is_some();
    let e_contact = e.try_wait(30, &mut |ev: &Event| is_contact(ev).then_some(())).is_some();
    let requests_after = a.count(|ev| matches!(ev, Event::ContactRequest { .. }));
    eprintln!("[item4] after revocation: E fetched the bundle {got_bundle}, E contact {e_contact}, new requests at A {}", requests_after - requests_before);
    assert!(!e_contact, "a fourth account joined after revocation");
    assert_eq!(requests_after, requests_before, "A saw a request after revocation");
    assert_eq!(a.count(is_contact), 3);
}

/// `World::block` (test-only, for item 3's "a different relay"): datagrams between two blocked
/// hosts are lost both ways; other pairs and `unblock` restore delivery.
#[tokio::test]
async fn world_block_drops_datagrams_between_two_hosts_only() {
    let world = World::new();
    let a = world.add_host(Ipv4Addr::new(203, 0, 113, 1), None);
    let b = world.add_host(Ipv4Addr::new(203, 0, 113, 2), None);
    let c = world.add_host(Ipv4Addr::new(203, 0, 113, 3), None);
    let (_sa, _sb, _sc) = (world.bind(a, 1000), world.bind(b, 1000), world.bind(c, 1000));
    let to = |h: HostId| std::net::SocketAddrV4::new(world.host_ip(h), 1000);
    let lost0 = world.lost();
    world.send(a, 1000, to(b), vec![1]);
    assert_eq!(world.lost(), lost0, "delivered before the block");
    world.block(a, b);
    world.send(a, 1000, to(b), vec![2]);
    world.send(b, 1000, to(a), vec![3]);
    assert_eq!(world.lost(), lost0 + 2, "both ways lost while blocked");
    world.send(a, 1000, to(c), vec![4]);
    assert_eq!(world.lost(), lost0 + 2, "another pair is unaffected");
    world.unblock(a, b);
    world.send(a, 1000, to(b), vec![5]);
    assert_eq!(world.lost(), lost0 + 2, "delivered again after unblock");
}

// ------------------------------------------------------------------------------------- item 6

/// Item 6: after a block and the key rotation, the blocked account's presence lookups fail while
/// a remaining contact's succeed. A has contacts B and C. The test marks the DHT, A blocks B,
/// rotates its address keys (the new set goes to C in their session) and republishes presence
/// under the new `addr_key`. Then every item put before the mark lapses, as BEP-44 items do about
/// 2 h after their last put (`SimDhtStore::lapse_items_put_before`), which takes A's old-key
/// record. B and C restart, so both look A up afresh: B (old key) finds nothing; C (new key) does.
#[test]
fn after_a_block_the_blocked_accounts_presence_lookups_fail() {
    let _heavy = heavy();
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 231), None);
    let ha = behind(&world, Ipv4Addr::new(192, 0, 2, 71));
    let hb = behind(&world, Ipv4Addr::new(192, 0, 2, 72));
    let hc = behind(&world, Ipv4Addr::new(192, 0, 2, 73));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    // a relay, so that first contact does not depend on the knock alone
    let mut r = App::start("r-block", &world, &store, hr, true, 80);
    r.account("R");
    let mut a = App::start("a-block", &world, &store, ha, false, 81);
    let mut b = App::start("b-block", &world, &store, hb, false, 82);
    let mut c = App::start("c-block", &world, &store, hc, false, 83);
    a.account("A");
    b.account("B");
    c.account("C");
    let mut conv_b = None;
    for (j, name) in [(&mut b, "B"), (&mut c, "C")] {
        let (_, link) = invite(&mut a, false);
        j.tx.send(Command::OpenInvite { link });
        j.wait(120, &format!("contact at {name}"), |e| is_contact(e).then_some(()));
        let conv = a.wait(60, &format!("{name} at A"), |e| if let Event::ContactAdded { conv, display_name, .. } = e { (display_name == name).then_some(*conv) } else { None });
        if name == "B" {
            conv_b = Some(conv);
        }
    }
    let Some(conv_b) = conv_b else { panic!("no conversation with B") };
    // the presence records and address key sets settle
    std::thread::sleep(Duration::from_secs(10));
    let mark = store.mark();
    let published = a.count(|e| matches!(e, Event::NetStage { stage } if stage.starts_with("Published { ok: true")));
    a.tx.send(Command::Block { conv: conv_b });
    a.wait(30, "Blocked", |e| matches!(e, Event::Blocked { blocked: true, .. }).then_some(()));
    // A republishes under the new addr_key
    let mut n = 0;
    a.wait(120, "A's presence under the new key", |e| {
        if matches!(e, Event::NetStage { stage } if stage.starts_with("Published { ok: true")) {
            n += 1;
        }
        (n > published).then_some(())
    });
    // C stores A's new address key set (in their session)
    std::thread::sleep(Duration::from_secs(10));
    let lapsed = store.lapse_items_put_before(mark);
    eprintln!("[item6] {lapsed} DHT items lapsed (all put before the block)");
    // B and C look A up afresh
    let b_saved = b.stop();
    let c_saved = c.stop();
    let mut b = App::reopen(b_saved);
    let mut c = App::reopen(c_saved);
    let looked = |found: bool| move |e: &Event| matches!(e, Event::NetStage { stage } if stage.starts_with(&format!("Looked {{ found: {found}"))).then_some(());
    let c_found = c.try_wait(120, &mut looked(true)).is_some();
    let b_missed = b.try_wait(120, &mut looked(false)).is_some();
    let b_found = b.count(|e| looked(true)(e).is_some());
    eprintln!("[item6] C (new key) found A: {c_found}; B (old key): a failed lookup {b_missed}, successful lookups {b_found}");
    assert!(c_found, "a remaining contact finds A under the new key");
    assert!(b_missed, "the blocked account looked A up");
    assert_eq!(b_found, 0, "the blocked account found A");
    b.keep = false;
    c.keep = false;
    drop(r);
}

// ------------------------------------------------------------------------------------- item 5

/// A junk sender (acceptance 5): an `hp-net` node with a bare `hp-route` router and no account. It
/// anchors at the relay like any client, and its router hands the relay `n` junk bundles on the
/// invite tag `tag` by case D (the relay's interest holds the tag, served for the inviter). Each
/// junk bundle is a malformed request (random sealed payload), stamped at `floor` postage bits.
/// Returns how many hand-overs it made: the relay refuses some at its token bucket and they are
/// offered again, so this counts more than the relay took (§15.24 counts the relay's side).
async fn junk_sender(world: World, store: SimDhtStore, host: HostId, seed: u64, tag: [u8; 8], n: usize, floor: u8) -> usize {
    use hp_route::{Input as RIn, Output as ROut, RouteParams, Router};
    use hp_wire::{Bundle, BundleFields, BundleKind, FrameSize, Payload};
    let mut cfg = hp_net::node::NetConfig::new(false);
    cfg.pow_bits = 4;
    let mut node = hp_netsim::SimNode::start(&world, &store, host, cfg, seed);
    let own = hp_net::node::Own { dsk_seed: hp_crypto::SecretBytes::from_array([seed as u8; 64]), addr_key: hp_crypto::SecretBytes::from_array([seed as u8 ^ 0x55; 32]), device_id: [seed as u8; 16] };
    node.net.send(hp_net::node::NetCmd::SetOwn(own));
    let unix_ms = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let mut router = Router::new(RouteParams::production(), unix_ms());
    let mut rng = TestRng::seeded(seed);
    let mut links: Vec<u64> = Vec::new();
    let (mut made, mut sent) = (0usize, 0usize);
    let start = tokio::time::Instant::now();
    let end = start + Duration::from_secs(900);
    // paced to the relay's token bucket for one link (`TOKEN_BURST`, then `TOKEN_RATE_M` per second),
    // so the relay takes the junk instead of refusing most of it at the bucket
    let paced = |at: tokio::time::Instant| hp_wire::consts::TOKEN_BURST as usize + (at.duration_since(start).as_millis() as usize) * hp_wire::consts::TOKEN_RATE_M as usize / 1000;
    // the relay takes at most TOKEN_RATE_M bundles a second from this link, so `n` take at least
    // n / TOKEN_RATE_M seconds; the sender keeps going (re-offering what the bucket refused) until
    // then, plus a margin
    let least = Duration::from_millis(n as u64 * 1000 / u64::from(hp_wire::consts::TOKEN_RATE_M) + 20_000);
    while tokio::time::Instant::now() < end && !(made >= n && start.elapsed() >= least) {
        let now = unix_ms();
        // new junk bundles up to the pace; the router queues them for the relay
        while made < n && made < paced(tokio::time::Instant::now()) {
            let mut tags = [[0u8; 8]; 5];
            tags[0] = tag;
            for t in tags.iter_mut().skip(1) {
                rand_core::Rng::fill_bytes(&mut rng, t);
            }
            let mut body = [0u8; 408];
            rand_core::Rng::fill_bytes(&mut rng, &mut body);
            let fields = BundleFields { priority: 2, hops_left: 32, copies: 1, expiry: (now / 60_000) as u32 + 72 * 60, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new(body)) };
            let Ok(mut b) = Bundle::new(BundleKind::Msg, fields) else { break };
            let Ok(nonce) = hp_crypto::postage_mint(b.bundle_id(), floor) else { break };
            b.set_postage_nonce(nonce);
            router.step(RIn::Own { bundle: b, ack_secret: None }, now, &mut rng);
            made += 1;
        }
        // link events in
        while let Ok(e) = node.link_events.try_recv() {
            match e {
                hp_link::LinkEvent::Up { id, link_secret, .. } => {
                    links.push(id);
                    router.step(RIn::LinkUp { link: id, frame: FrameSize::M, link_secret, uplink: false, metered: false }, now, &mut rng);
                }
                hp_link::LinkEvent::Frame { id, plain } => {
                    router.step(RIn::Frame { link: id, plaintext: plain.to_vec() }, now, &mut rng);
                }
                hp_link::LinkEvent::Down { id, .. } => {
                    links.retain(|l| *l != id);
                    router.step(RIn::LinkDown { link: id }, now, &mut rng);
                }
                _ => {}
            }
        }
        // frames out
        router.step(RIn::Tick, now, &mut rng);
        for l in links.clone() {
            for o in router.step(RIn::Pull { link: l, max_frames: 64 }, now, &mut rng) {
                match o {
                    ROut::Frame { link, plaintext } => {
                        if let Ok(f) = <Box<[u8; hp_wire::consts::FRAME_M_PLAIN]>>::try_from(plaintext.into_boxed_slice()) {
                            node.links.send(link, f);
                        }
                    }
                    ROut::Event(hp_route::RouteEvent::Transfer { .. }) => sent += 1,
                    _ => {}
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    node.shutdown();
    sent
}

/// Acceptance item 5 (HLD §16 M4; spec §15.24). While the inviter A is offline, 10 000 junk
/// requests (malformed single bundles at a low postage floor, from 10 junk senders) are injected on
/// A's reusable invite tag at its anchor R, together with 22 requests with valid work from real
/// requesters, a request with a mutual-contact proof (C shares contact M with A), a stranger's
/// request (S) and an ordinary message from A's contact B. A returns:
/// - B's held message is delivered (an anchor's holds for A apart from the reserved tag's quota);
/// - the mutual-contact request is delivered;
/// - the stranger's request is delivered: within 24 h of entering protected mode the work floor
///   is still the old one, so its first send, at base work, is within its escalation schedule;
/// - protected mode triggers (`Event::InviteFlood`).
///
/// The requesters stay online: the anchor holds at most `INVITE_TAG_QUOTA` on the tag (about 18
/// requests), so the others reach A after its return, as a requester's device keeps its request.
#[test]
#[ignore = "acceptance 5: about 35 engines and nodes, several minutes; run with --ignored"]
fn ten_thousand_junk_requests_while_the_inviter_is_offline() {
    let _heavy = heavy();
    const JUNK: usize = 10_000;
    const SENDERS: usize = 10;
    const VALID: usize = 22;
    const FLOOR: u8 = 8;
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 240), None);
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut r = App::start_with_floor("r-flood", &world, &store, hr, 90, FLOOR);
    r.account("R");
    let mut next_ip = 100u8;
    let mut host = || {
        next_ip += 1;
        behind(&world, Ipv4Addr::new(192, 0, 2, next_ip))
    };
    let mut a = App::start("a-flood", &world, &store, host(), false, 91);
    let mut b = App::start("b-flood", &world, &store, host(), false, 92);
    let mut m = App::start("m-flood", &world, &store, host(), false, 93);
    let mut c = App::start("c-flood", &world, &store, host(), false, 94);
    let mut s = App::start("s-flood", &world, &store, host(), false, 95);
    for (n, name) in [(&mut a, "A"), (&mut b, "B"), (&mut m, "M"), (&mut c, "C"), (&mut s, "S")] {
        n.account(name);
    }
    a.wait(120, "A registered at R", registered);
    // contacts: A–B, A–M and M–C (C's mutual-contact proof is M)
    let befriend = |x: &mut App, y: &mut App, yname: &str| -> ConvId {
        let (_, link) = invite(x, false);
        y.tx.send(Command::OpenInvite { link });
        let at_y: ConvId = y.wait(120, &format!("contact at {yname}"), |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
        x.wait(120, "contact at the inviter", |e| matches!(e, Event::ContactAdded { display_name, .. } if display_name == yname).then_some(()));
        at_y
    };
    let a_at_b = befriend(&mut a, &mut b, "B");
    befriend(&mut a, &mut m, "M");
    befriend(&mut m, &mut c, "C");
    std::thread::sleep(Duration::from_secs(10));
    // A's reusable link, cached at R; A goes offline
    let (_, link) = invite(&mut a, true);
    a.wait(60, "the bundle cached at R", |e| matches!(e, Event::NetStage { stage } if stage == "InviteCached").then_some(()));
    std::thread::sleep(Duration::from_secs(3));
    let a_saved = a.stop();
    // B's ordinary message, held at R
    b.tx.send(Command::SendText { conv: a_at_b, text: "held while A is away".into(), reply_to: None, preview: None });
    std::thread::sleep(Duration::from_secs(5));
    // the junk: 10 000 malformed requests on A's invite tag
    let inv = hp_wire::Invite::from_link(&link).expect("link");
    let tag = hp_crypto::invite_tag(&hp_crypto::SecretBytes::from_array(*inv.seed.expose_secret()));
    let t = Instant::now();
    let jobs: Vec<_> = (0..SENDERS)
        .map(|k| {
            let (w, st, h) = (world.clone(), store.clone(), host());
            rt.spawn(junk_sender(w, st, h, 200 + k as u64, tag, JUNK / SENDERS, FLOOR))
        })
        .collect();
    let mut injected = 0;
    for j in jobs {
        injected += rt.block_on(j).unwrap_or(0);
    }
    eprintln!("[item5] {injected} junk requests handed to R in {:?}", t.elapsed());
    assert!(injected >= JUNK, "the junk was injected: {injected}");
    // the real requesters open the link: valid work, then C (mutual contact) and S (stranger)
    let mut valid = Vec::new();
    for k in 0..VALID {
        let mut v = App::start(&format!("v{k}-flood"), &world, &store, host(), false, 300 + k as u64);
        v.account(&format!("V{k}"));
        v.tx.send(Command::OpenInvite { link: link.clone() });
        valid.push(v);
    }
    for (n, who) in [(&mut c, "C"), (&mut s, "S")] {
        n.tx.send(Command::OpenInvite { link: link.clone() });
        request_built(n, 180, &format!("{who}'s request"));
    }
    for v in valid.iter_mut() {
        request_built(v, 180, "a valid request");
    }
    std::thread::sleep(Duration::from_secs(10));
    // A returns
    let mut a = App::reopen(a_saved);
    let t = Instant::now();
    a.wait(180, "B's held message", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == "held while A is away").then_some(()));
    eprintln!("[item5] B's held message at A {:?} after its return", t.elapsed());
    a.wait(300, "the mutual-contact request (C)", |e| matches!(e, Event::ContactRequest { display_name, .. } if display_name == "C").then_some(()));
    eprintln!("[item5] C's request at A {:?} after its return", t.elapsed());
    a.wait(300, "the stranger's request (S)", |e| matches!(e, Event::ContactRequest { display_name, .. } if display_name == "S").then_some(()));
    eprintln!("[item5] S's request at A {:?} after its return", t.elapsed());
    a.wait(300, "protected mode", |e| matches!(e, Event::InviteFlood { .. }).then_some(()));
    // what triggered it: requests stored at A in the Others lane (valid work), counted before the
    // InviteFlood event. Junk never reaches the count: a malformed bundle never opens into a request.
    let flood_at = a.log.iter().position(|e| matches!(e, Event::InviteFlood { .. })).unwrap_or(a.log.len());
    let before = a.log[..flood_at].iter().filter(|e| matches!(e, Event::ContactRequest { .. })).count();
    let requests = a.count(|e| matches!(e, Event::ContactRequest { .. }));
    eprintln!("[item5] protected mode {:?} after A's return, triggered at A by {before} stored requests (valid work; trigger max(20, 5 x mean) = 20 on a new invite); {requests} requests stored in all", t.elapsed());
    assert!(before > 20, "the trigger needs more than 20 stored requests in 24 h: {before}");
    a.keep = false;
    drop((r, b, m, c, s, valid));
}
