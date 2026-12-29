//! M5a §9.1 acceptance, own-device sync and revocation (step 8): S1, the `hp-netsim` half of S2,
//! and R3 with full `hp-node` engines on the simulated internet (R1 and R2 are in `revoke.rs`, the
//! property half of S2 in `hp-identity`'s `sync_s2.rs`). Each engine has its own runtime and real
//! time; only its internet node is simulated (`SimNetFactory`). The harness is a copy of
//! `revoke.rs`'s (test files cannot share code without a common module), with a LAN link between
//! own devices for the LAN profile.
//!
//! **No device-link driver here.** 6c's driver is not on `main` yet, so a second own device N is
//! made offline by [`link_offline`], as `revoke.rs` does.
//!
//! The LAN profile: own devices share one NAT on the simulated internet and are LAN peers of each
//! other (`Config::peers`, links on this machine's loopback, as `hp-node`'s `two_nodes`). Contacts
//! reach them over the simulated internet through a relay R.
//!
//! Run with `cargo test -p hp-netsim --test devices -- --test-threads 1 --nocapture`.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hp_crypto::test_rng::TestRng;
use hp_crypto::{SecretBytes, XWingPublicKey, XWingSecretKey, XwhPublicKey};
use hp_identity::keys::DeviceKeys;
use hp_identity::{account, Account};
use hp_node::api::{Command, ConvId, Delivery, DeviceId, Event, MessageId, Secret, Setting};
use hp_node::power::{Clock, SimulatedPower, SystemClock};
use hp_node::{start, CommandSender, Config, EventReceiver, InternetConfig, Platform, SimCpu};
use hp_netsim::{Filtering, HostId, Mapping, NatCfg, SimDhtStore, SimNetFactory, World};
use hp_platform::{DefaultLanInterfaces, InMemoryVault, NoAuth};
use hp_session::{Device, Known};
use hp_store::sql::params;
use hp_store::Store;

struct App {
    tx: CommandSender,
    rx: Events,
    log: Vec<Event>,
    /// When each event of `log` arrived (`stamped_events`; the S1 gaps compare arrivals, not when
    /// a test looked).
    at: Vec<Instant>,
    dir: PathBuf,
    world: World,
    store: SimDhtStore,
    host: HostId,
    relay: bool,
    seed: u64,
    name: String,
    keep: bool,
    lan: Option<Lan>,
}

/// An engine's events, each with the time it arrived.
type Events = std::sync::mpsc::Receiver<(Event, Instant)>;

/// Takes `rx`'s events on a thread of their own, so that each has its own arrival time even while
/// the test waits on another engine. The thread ends with the engine or with the receiver.
fn stamped_events(mut rx: EventReceiver) -> Events {
    let (tx, out) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        loop {
            let Some(e) = rx.recv_timeout(Duration::from_millis(200)) else { continue };
            let last = matches!(e, Event::Stopped);
            if tx.send((e, Instant::now())).is_err() || last {
                return;
            }
        }
    });
    out
}

/// A LAN peer setup: this engine's fixed loopback port and its peers' ports.
#[derive(Clone)]
struct Lan {
    port: u16,
    peers: Vec<u16>,
}

/// What `App::stop` returns, for `App::reopen` (and the offline link).
struct Stopped {
    name: String,
    world: World,
    store: SimDhtStore,
    host: HostId,
    relay: bool,
    seed: u64,
    dir: PathBuf,
    lan: Option<Lan>,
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

fn dir_of(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hp-dev-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

impl App {
    fn start(name: &str, world: &World, store: &SimDhtStore, host: HostId, relay: bool, seed: u64, lan: Option<Lan>) -> Self {
        Self::open(name, world, store, host, relay, seed, dir_of(name), lan)
    }

    /// As `start`, on a phone modelled by `cpu` (never reopened: `reopen` has no phone).
    fn start_on(name: &str, world: &World, store: &SimDhtStore, host: HostId, seed: u64, cpu: SimCpu) -> Self {
        Self::open_on(name, world, store, host, false, seed, dir_of(name), None, Some(cpu))
    }

    /// Stops the engine, keeping its store (the device goes offline).
    fn stop(mut self) -> Stopped {
        self.keep = true;
        self.tx.send(Command::Shutdown);
        self.wait(30, "stopped", |e| matches!(e, Event::Stopped).then_some(()));
        Stopped { name: self.name.clone(), world: self.world.clone(), store: self.store.clone(), host: self.host, relay: self.relay, seed: self.seed, dir: self.dir.clone(), lan: self.lan.clone() }
    }

    /// Starts a stopped engine again on its store (the device comes back).
    fn reopen(s: Stopped) -> Self {
        let mut a = Self::open(&s.name, &s.world, &s.store, s.host, s.relay, s.seed, s.dir.clone(), s.lan.clone());
        a.wait(30, "started again", |e| matches!(e, Event::Started { has_account: true, .. }).then_some(()));
        a
    }

    #[allow(clippy::too_many_arguments)]
    fn open(name: &str, world: &World, store: &SimDhtStore, host: HostId, relay: bool, seed: u64, dir: PathBuf, lan: Option<Lan>) -> Self {
        Self::open_on(name, world, store, host, relay, seed, dir, lan, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn open_on(name: &str, world: &World, store: &SimDhtStore, host: HostId, relay: bool, seed: u64, dir: PathBuf, lan: Option<Lan>, cpu: Option<SimCpu>) -> Self {
        let mut cfg = Config::new(dir.clone());
        cfg.discovery = false;
        cfg.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
        cfg.label = name.to_string();
        cfg.lan = Some(Vec::new());
        cfg.rotation = Duration::from_secs(3600);
        cfg.internet = Some(InternetConfig { relay, pow_bits: Some(4), ..Default::default() });
        if let Some(c) = cpu {
            cfg.mobile = true;
            cfg.sim_cpu = Some(c);
        }
        if let Some(l) = &lan {
            cfg.port = l.port;
            for p in &l.peers {
                cfg.peers.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), *p));
            }
        }
        let plat = Platform {
            vault: Box::new(vault(seed)),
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
        Self { tx, rx: stamped_events(rx), log: Vec::new(), at: Vec::new(), dir, world: world.clone(), store: store.clone(), host, relay, seed, name: name.to_string(), keep: false, lan }
    }

    /// The first event (logged or new) that `f` accepts within `secs`; panics otherwise.
    fn wait<T>(&mut self, secs: u64, what: &str, mut f: impl FnMut(&Event) -> Option<T>) -> T {
        match self.try_wait(secs, &mut f) {
            Some(t) => t,
            None => {
                for e in self.log.iter().rev().take(80).collect::<Vec<_>>().into_iter().rev() {
                    match e {
                        Event::NetStage { stage } if !stage.starts_with("Alive") && !stage.starts_with("KnockPolled") => eprintln!("  [{}] {stage}", self.name),
                        Event::LinkStateChanged { lan_links } => eprintln!("  [{}] links {lan_links}", self.name),
                        Event::Error { .. } => eprintln!("  [{}] {e:?}", self.name),
                        _ => {}
                    }
                }
                panic!("[{}] timeout waiting for {what}", self.name);
            }
        }
    }

    /// As `wait`, but `None` on timeout (for "this must not happen" checks).
    fn try_wait<T>(&mut self, secs: u64, f: &mut impl FnMut(&Event) -> Option<T>) -> Option<T> {
        self.try_wait_at(secs, f).map(|(t, _)| t)
    }

    /// As `try_wait`, with the time the event arrived.
    fn try_wait_at<T>(&mut self, secs: u64, f: &mut impl FnMut(&Event) -> Option<T>) -> Option<(T, Instant)> {
        for (e, at) in self.log.iter().zip(&self.at) {
            if let Some(t) = f(e) {
                return Some((t, *at));
            }
        }
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if let Ok((e, at)) = self.rx.recv_timeout(Duration::from_millis(20)) {
                let hit = f(&e);
                self.log.push(e);
                self.at.push(at);
                if let Some(t) = hit {
                    return Some((t, at));
                }
            }
        }
        None
    }

    /// Forgets the events so far that `f` accepts.
    fn forget(&mut self, f: impl Fn(&Event) -> bool) {
        self.drain();
        let keep: Vec<bool> = self.log.iter().map(|e| !f(e)).collect();
        let mut k = keep.iter();
        self.log.retain(|_| *k.next().unwrap_or(&true));
        let mut k = keep.iter();
        self.at.retain(|_| *k.next().unwrap_or(&true));
    }

    /// Takes every event that arrived so far into the log.
    fn drain(&mut self) {
        while let Ok((e, at)) = self.rx.try_recv() {
            self.log.push(e);
            self.at.push(at);
        }
    }

    fn account(&mut self, display_name: &str) {
        self.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
        self.tx.send(Command::CreateAccount { display_name: display_name.into() });
        self.wait(60, "account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }

    /// Opens this engine's store beside the running engine (WAL mode; the test only reads) and
    /// runs `f` on it; the store is closed again at once.
    fn peek<T>(&self, f: impl FnOnce(&mut Store) -> T) -> T {
        peek_dir(&self.dir, self.seed, f)
    }

    /// Polls [`peek`](Self::peek) every 100 ms until `f` gives a value, keeping the event log
    /// moving; `None` after `secs`.
    fn until_store<T>(&mut self, secs: u64, mut f: impl FnMut(&mut Store) -> Option<T>) -> Option<T> {
        let end = Instant::now() + Duration::from_secs(secs);
        loop {
            if let Some(t) = self.peek(&mut f) {
                return Some(t);
            }
            if Instant::now() >= end {
                return None;
            }
            self.drain();
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// The display name's conversation at this engine, from `ContactAdded`.
    fn conv_named(&mut self, secs: u64, name: &str) -> ConvId {
        self.wait(secs, &format!("contact {name}"), |e| match e {
            Event::ContactAdded { conv, display_name } if display_name == name => Some(*conv),
            _ => None,
        })
    }

    fn account_id(&self) -> [u8; 32] {
        self.peek(|s| Account::load(s).expect("account").account_id)
    }

    fn device_id(&self) -> [u8; 16] {
        self.peek(|s| Account::load(s).expect("account").device.device_id)
    }
}

/// The vault an engine of `seed` is started with (`open` makes it the same way, so the store
/// opens again beside it or after it).
fn vault(seed: u64) -> InMemoryVault {
    InMemoryVault::new(&mut TestRng::seeded(seed))
}

fn peek_dir<T>(dir: &Path, seed: u64, f: impl FnOnce(&mut Store) -> T) -> T {
    let mut s = Store::open(dir, &mut vault(seed), &mut NoAuth).expect("peek: open the store");
    f(&mut s)
}

fn behind(world: &World, public: Ipv4Addr) -> HostId {
    let nat = world.add_nat(NatCfg::new(Mapping::EndpointIndependent, Filtering::AddressPortDependent), public, None);
    world.add_host(Ipv4Addr::new(10, 0, 0, 2), Some(nat))
}

/// Two hosts behind one NAT (one home network): the own devices of the LAN profile.
fn home(world: &World, public: Ipv4Addr) -> (HostId, HostId) {
    let nat = world.add_nat(NatCfg::new(Mapping::EndpointIndependent, Filtering::AddressPortDependent), public, None);
    (world.add_host(Ipv4Addr::new(10, 0, 0, 2), Some(nat)), world.add_host(Ipv4Addr::new(10, 0, 0, 3), Some(nat)))
}

/// `a` and `b` become contacts through a single-use invite from `a`; the conversations at `a`
/// and at `b`.
fn befriend(a: &mut App, a_name: &str, b: &mut App, b_name: &str) -> (ConvId, ConvId) {
    a.forget(|e| matches!(e, Event::InviteCreated { .. }));
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link });
    let at_b = b.conv_named(120, a_name);
    let at_a = a.conv_named(60, b_name);
    (at_a, at_b)
}

fn now_ms() -> u64 {
    SystemClock.now_ms()
}

// ------------------------------------------------------------------------------------------------
// The offline link (test-only; replaces 6c's device-link driver, see the module docs)

/// The device keys of the N made from `seed` (the same keys at every call).
fn n_keys(seed: u64) -> DeviceKeys {
    DeviceKeys::generate(&mut TestRng::seeded(seed ^ 0x6e6e), &[])
}

/// What the engine loads as `known` (`hp-node`'s `known_devices`, final contacts only): every
/// device of each contact's stored manifest and of the own manifest, with its prekey record.
fn known_of(store: &Store) -> Vec<Known> {
    let mut accs: Vec<Vec<u8>> = store.conn().prepare("SELECT account_id FROM contact").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
    accs.push(Account::load(store).unwrap().account_id.to_vec());
    let mut out = Vec::new();
    for a in accs {
        let acc = <[u8; 32]>::try_from(a.as_slice()).unwrap();
        let Some((m, _)) = account::load_manifest(store, &acc).unwrap() else { continue };
        for d in &m.devices {
            let rec: Option<Vec<u8>> = store.conn().query_row("SELECT record FROM prekey WHERE account_id = ?1 AND device_id = ?2", params![&acc[..], &d.device_id[..]], |r| r.get(0)).ok();
            let Some(rec) = rec.and_then(|r| hp_wire::PrekeyRecord::decode(&r).ok()) else { continue };
            out.push(Known {
                account: acc,
                device_id: d.device_id,
                dik_pub: XWingPublicKey::from_bytes(&d.dik_pub).unwrap(),
                spk_id: rec.spk_id,
                spk_pub: XwhPublicKey::from_bytes(&rec.spk_pub).unwrap(),
            });
        }
    }
    out
}

/// The session layer of a store, as the engine loads it (`Engine::load`), with `known` set.
fn device_of(store: &Store) -> Device {
    let acc = Account::load(store).unwrap();
    let ids: Vec<u32> = store.conn().prepare("SELECT spk_id FROM own_spk ORDER BY spk_id DESC").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
    let spk = |id: u32| account::own_spk_secret(store, id).unwrap().expect("own spk");
    let dik = || XWingSecretKey::from_seed(SecretBytes::from_array(*acc.device.dik.expose_seed()));
    let mut d = match hp_session::store::load(store, dik(), ids[0], spk(ids[0])).unwrap() {
        Some(d) => d,
        None => Device::new(acc.account_id, acc.device.device_id, dik(), ids[0], spk(ids[0])),
    };
    let held = ids.iter().skip(1).filter_map(|id| account::own_spk_secret(store, *id).ok().flatten().map(|k| (*id, k))).collect();
    d.set_prekeys((ids[0], spk(ids[0])), held);
    d.known = known_of(store);
    d
}

fn emitted(evs: Vec<hp_session::Event>) -> Vec<Vec<u8>> {
    evs.into_iter().filter_map(|e| if let hp_session::Event::Emit { envelope, .. } = e { Some(envelope.to_vec()) } else { None }).collect()
}

/// `x` sets up a session to `to` (a device of `n`); the envelopes go back and forth directly until
/// both are quiet.
fn handshake(x: &mut Device, to: &Known, n: &mut Device, now: u64, rng: &mut TestRng, tag: &mut u64) {
    let mut to_n = emitted(x.setup(to, None, now, rng).expect("setup"));
    assert!(!to_n.is_empty(), "the setup emits an envelope");
    for _ in 0..8 {
        let mut back = Vec::new();
        for env in to_n.drain(..) {
            *tag += 1;
            back.extend(emitted(n.deliver(*tag, &env, now, rng)));
        }
        if back.is_empty() {
            break;
        }
        for env in back {
            *tag += 1;
            to_n.extend(emitted(x.deliver(*tag, &env, now, rng)));
        }
        if to_n.is_empty() {
            break;
        }
    }
    assert!(n.active_session(&x.account, &x.device_id).is_some(), "N holds a session with the setting-up device");
}

/// Links a new own device N to E's account with E and every contact in `contacts` stopped (see
/// the module docs); returns N's store directory, for [`App::open`] with `n_seed`.
fn link_offline(e: &Stopped, n_name: &str, n_seed: u64, contacts: &[&Stopped]) -> PathBuf {
    let now = now_ms();
    let mut rng = TestRng::seeded(n_seed.wrapping_mul(7919));
    let mut ve = vault(e.seed);
    let mut se = Store::open(&e.dir, &mut ve, &mut NoAuth).expect("E's store");
    let ea = Account::load(&se).unwrap();
    let own = ea.account_id;
    let keys = ea.aik(&se, &mut ve, &mut NoAuth).expect("E's AIK");
    let root = ea.root_seed(&se, &mut ve, &mut NoAuth).unwrap();
    let nk = n_keys(n_seed);
    let (n_rec, n_spk_seed) = hp_identity::prekey::create_spk(&nk.dsk, nk.device_id, 1, now / 1000, &mut rng).unwrap();
    let (cur, _) = account::load_manifest(&se, &own).unwrap().unwrap();
    let mut devs = cur.devices.clone();
    devs.push(Account { account_id: own, aik_pub: keys.aik_pub.clone(), device: nk, display_name: String::new() }.device_entry(now / 1000));
    let manifest = hp_identity::manifest::build_manifest(&keys.aik, devs, cur.revoked.clone(), cur.version, now / 1000, &mut rng).unwrap();
    let items = hp_identity::transfer::export_state(&se, &ea, &root, &manifest, &n_rec).unwrap();
    let n_dir = dir_of(n_name);
    let (mut sn, _n) = Account::create_from_link(&n_dir, &mut vault(n_seed), &mut NoAuth, &mut rng, now, n_keys(n_seed), &n_rec, &n_spk_seed, items).expect("N made from E's state");
    // E's side of the commit point (6c): the manifest and N's prekey record. No publish mark: the
    // contacts take both below, as a finished publish leaves them. With the mark, E's next start
    // queued the manifest and both prekey records to B and to the own account (356 bundles, the
    // own account's about 190 each with postage, as own devices share no bound link), and every
    // own copy after them waited minutes behind that minting (reported to orch, step 8).
    account::accept_manifest(&mut se, &manifest, Some(&own), now).unwrap();
    account::accept_prekey(&mut se, &own, &n_rec, now).unwrap();
    // each contact takes the manifest and N's record, as E's publish would bring them
    let mut cs: Vec<Store> = contacts.iter().map(|c| Store::open(&c.dir, &mut vault(c.seed), &mut NoAuth).expect("contact's store")).collect();
    for s in &mut cs {
        account::accept_manifest(s, &manifest, Some(&own), now).unwrap();
        account::accept_prekey(s, &own, &n_rec, now).unwrap();
    }
    // sessions to N: from E, then from each contact
    let mut dn = device_of(&sn);
    let to_n = dn.known.iter().find(|k| k.account == own && k.device_id == dn.device_id).cloned();
    let to_n = to_n.unwrap_or_else(|| known_of(&se).into_iter().find(|k| k.account == own && k.device_id == dn.device_id).expect("N in E's known"));
    let mut tag = 0;
    let mut de = device_of(&se);
    handshake(&mut de, &to_n, &mut dn, now, &mut rng, &mut tag);
    hp_session::store::commit(&mut se, &mut de, &[], now, &mut rng).unwrap();
    for s in &mut cs {
        let mut dc = device_of(s);
        handshake(&mut dc, &to_n, &mut dn, now, &mut rng, &mut tag);
        hp_session::store::commit(s, &mut dc, &[], now, &mut rng).unwrap();
    }
    hp_session::store::commit(&mut sn, &mut dn, &[], now, &mut rng).unwrap();
    n_dir
}

/// Every test here runs one at a time, even under the default test threads (as `acceptance.rs`).
static HEAVY: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn heavy() -> std::sync::MutexGuard<'static, ()> {
    HEAVY.lock().unwrap_or_else(|p| p.into_inner())
}

/// A failing check, kept until the end of the test so that one run reports every miss.
#[derive(Default)]
struct Misses(Vec<String>);

impl Misses {
    fn check(&mut self, ok: bool, what: impl Into<String>) {
        if !ok {
            let w = what.into();
            eprintln!("MISS: {w}");
            self.0.push(w);
        }
    }

    fn assert_none(self, test: &str) {
        assert!(self.0.is_empty(), "{test}: {} check(s) failed:\n  - {}", self.0.len(), self.0.join("\n  - "));
    }
}

fn secs(d: Duration) -> f64 {
    d.as_secs_f64()
}

// ------------------------------------------------------------------------------------------------
// S1

/// The own message `id` stored at `n` as sent (`MessageChanged`, `from_me`).
fn sent_copy(e: &Event, id: MessageId) -> Option<()> {
    matches!(e, Event::MessageChanged { item, .. } if item.id == id && item.from_me).then_some(())
}

fn state_at_least(e: &Event, id: MessageId, s: Delivery) -> Option<()> {
    matches!(e, Event::MessageStateChanged { id: i, state, .. } if *i == id && *state >= s).then_some(())
}

/// HLD §16 M5 / M5a §9.1 **S1**: own devices E and N (LAN profile) and contact B (over the
/// simulated internet, through relay R). A message sent on E appears on N as sent; B's delivery
/// and read receipts reach both; a message from B read on N shows read on E; all within 2 s ⚑
/// while both are online. Then N goes offline, E sends, N returns: the message is on N as sent
/// within 60 s of its return (§9.2 M1's ⚑).
#[test]
fn s1_a_sent_message_its_state_and_read_reach_both_own_devices() {
    const TARGET: f64 = 2.0;
    let _h = heavy();
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 220), None);
    let (he, hn) = home(&world, Ipv4Addr::new(192, 0, 2, 61));
    let hb = behind(&world, Ipv4Addr::new(192, 0, 2, 62));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let (pe, pn) = (38_411, 38_412);
    let mut r = App::start("s1-r", &world, &store, hr, true, 70, None);
    let mut e = App::start("s1-e", &world, &store, he, false, 71, Some(Lan { port: pe, peers: vec![pn] }));
    let mut b = App::start("s1-b", &world, &store, hb, false, 72, None);
    r.account("R");
    e.account("A");
    b.account("B");
    let (eb, ba) = befriend(&mut e, "A", &mut b, "B");
    // N is linked with E and B offline
    let (se, sb) = (e.stop(), b.stop());
    let n_seed = 73;
    let n_dir = link_offline(&se, "s1-n", n_seed, &[&sb]);
    let mut e = App::reopen(se);
    let mut b = App::reopen(sb);
    let mut n = App::open("s1-n", &world, &store, hn, false, n_seed, n_dir, Some(Lan { port: pn, peers: vec![pe] }));
    n.wait(30, "N started", |e| matches!(e, Event::Started { has_account: true, .. }).then_some(()));
    let nb = eb; // a conversation's id is the contact's account, the same on every own device
    // let the links come up: a first message each way through both own devices
    e.tx.send(Command::SendText { conv: eb, text: "warm-up".into(), reply_to: None, preview: None });
    b.wait(120, "the warm-up at B", |ev| matches!(ev, Event::MessageReceived { item, .. } if item.text == "warm-up").then_some(()));
    b.tx.send(Command::SendText { conv: ba, text: "warm-up back".into(), reply_to: None, preview: None });
    e.wait(120, "the warm-up back at E", |ev| matches!(ev, Event::MessageReceived { item, .. } if item.text == "warm-up back").then_some(()));
    let n_hears_b = n.try_wait(60, &mut |ev: &Event| matches!(ev, Event::MessageReceived { item, .. } if item.text == "warm-up back").then_some(())).is_some();

    let mut m = Misses::default();
    m.check(n_hears_b, "N gets B's messages (B's fan-out reaches N)");
    // 1. sent on E, on N as sent
    e.forget(|_| true);
    let t0 = Instant::now();
    e.tx.send(Command::SendText { conv: eb, text: "from E".into(), reply_to: None, preview: None });
    let id = e.wait(10, "E's own message stored", |ev| match ev {
        Event::MessageChanged { item, .. } if item.text == "from E" && item.from_me => Some(item.id),
        _ => None,
    });
    let on_n = n.try_wait_at(30, &mut |ev: &Event| sent_copy(ev, id)).map(|(_, t)| secs(t - t0));
    eprintln!("[s1] sent on E, on N as sent after {on_n:?} s (target {TARGET} s)");
    m.check(on_n.is_some_and(|t| t <= TARGET), format!("S1: E's message on N as sent within {TARGET} s: {on_n:?} s"));
    if on_n.is_some() {
        let item = n.log.iter().find_map(|ev| if let Event::MessageChanged { item, .. } = ev && item.id == id { Some(item.clone()) } else { None }).unwrap();
        m.check(item.text == "from E" && item.state.is_some(), "S1: N shows E's text as an own message with a delivery state");
    }
    // 2. delivered: B's receipt reaches both
    b.wait(60, "E's message at B", |ev| matches!(ev, Event::MessageReceived { item, .. } if item.text == "from E").then_some(()));
    let de = e.try_wait_at(30, &mut |ev: &Event| state_at_least(ev, id, Delivery::Delivered)).map(|(_, t)| t);
    let dn = n.try_wait_at(30, &mut |ev: &Event| state_at_least(ev, id, Delivery::Delivered)).map(|(_, t)| t);
    let gap = |a: Option<Instant>, b: Option<Instant>| match (a, b) {
        (Some(a), Some(b)) => Some(if b > a { secs(b - a) } else { -secs(a - b) }),
        _ => None,
    };
    let dgap = gap(de, dn);
    eprintln!("[s1] delivered: at E {:?} s, at N {:?} s after the send; N after E by {dgap:?} s", de.map(|t| secs(t - t0)), dn.map(|t| secs(t - t0)));
    m.check(de.is_some(), "S1: E's message shows delivered on E");
    // the state counts on N only with E's message there to carry it (N's engine emits a state
    // change for a receipt naming any id)
    m.check(on_n.is_some() && dgap.is_some_and(|g| g <= TARGET), format!("S1: the delivery state reaches N's copy within {TARGET} s of E: {dgap:?} s, copy on N: {}", on_n.is_some()));
    // 3. read at B: the read receipt reaches both
    b.tx.send(Command::MarkRead { conv: ba, up_to: id });
    let re = e.try_wait_at(30, &mut |ev: &Event| state_at_least(ev, id, Delivery::Read)).map(|(_, t)| t);
    let rn = n.try_wait_at(30, &mut |ev: &Event| state_at_least(ev, id, Delivery::Read)).map(|(_, t)| t);
    let rgap = gap(re, rn);
    eprintln!("[s1] read by B: at E {:?}, N after E by {rgap:?} s", re.map(|_| "yes"));
    m.check(re.is_some(), "S1: B's read shows on E");
    m.check(on_n.is_some() && rgap.is_some_and(|g| g <= TARGET), format!("S1: B's read reaches N's copy within {TARGET} s of E: {rgap:?} s, copy on N: {}", on_n.is_some()));
    // 4. B writes; N reads it; E shows it read
    b.tx.send(Command::SendText { conv: ba, text: "from B".into(), reply_to: None, preview: None });
    let bid = e.wait(60, "B's message at E", |ev| match ev {
        Event::MessageReceived { item, .. } if item.text == "from B" => Some(item.id),
        _ => None,
    });
    let at_n = n.try_wait(30, &mut |ev: &Event| matches!(ev, Event::MessageReceived { item, .. } if item.id == bid).then_some(())).is_some();
    m.check(at_n, "S1: B's message reaches N");
    let read_on_e = |s: &mut Store| -> Option<()> {
        let r: Option<i64> = s.conn().query_row("SELECT read_ms FROM message WHERE message_id = ?1", [&bid.0[..]], |r| r.get(0)).ok().flatten();
        r.map(|_| ())
    };
    if at_n {
        let t1 = Instant::now();
        n.tx.send(Command::MarkRead { conv: nb, up_to: bid });
        let shown = e.until_store(30, read_on_e).map(|_| secs(t1.elapsed()));
        eprintln!("[s1] read on N, shown read on E after {shown:?} s");
        m.check(shown.is_some_and(|t| t <= TARGET), format!("S1: read on N shows read on E within {TARGET} s: {shown:?} s"));
    }
    // 5. N offline; E sends; N returns: on N as sent on its return (§9.2 M1: 60 s)
    let sn = n.stop();
    e.forget(|_| true);
    e.tx.send(Command::SendText { conv: eb, text: "while N was away".into(), reply_to: None, preview: None });
    let away = e.wait(10, "E's second message stored", |ev| match ev {
        Event::MessageChanged { item, .. } if item.text == "while N was away" && item.from_me => Some(item.id),
        _ => None,
    });
    b.wait(60, "E's second message at B", |ev| matches!(ev, Event::MessageReceived { item, .. } if item.text == "while N was away").then_some(()));
    std::thread::sleep(Duration::from_secs(5));
    let t2 = Instant::now();
    let mut n = App::reopen(sn);
    let back = n.try_wait_at(90, &mut |ev: &Event| sent_copy(ev, away)).map(|(_, t)| secs(t - t2));
    eprintln!("[s1] N back: E's message on N as sent after {back:?} s (target 60 s)");
    m.check(back.is_some_and(|t| t <= 60.0), format!("S1: on N's return, E's message on N as sent within 60 s: {back:?} s"));
    drop((r, b));
    m.assert_none("S1");
}

// ------------------------------------------------------------------------------------------------
// The family of S2 and R3: relay R, own devices E and N, contacts of E

/// Relay R, own devices E and N behind one home NAT (not LAN peers: S2 cuts them apart on the
/// simulated internet), and E's contacts, each behind its own NAT, N linked offline with every
/// contact stopped. `at_e[i]` is contact `i`'s conversation on E (and on N), `at_c[i]` E's on it.
struct Family {
    world: World,
    dht: SimDhtStore,
    r: App,
    e: App,
    n: App,
    cs: Vec<App>,
    at_e: Vec<ConvId>,
    at_c: Vec<ConvId>,
    /// R, E, N, then the contacts.
    hosts: Vec<HostId>,
}

fn family(tag: &str, seed: u64, names: &[&str]) -> Family {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 220), None);
    let (he, hn) = home(&world, Ipv4Addr::new(192, 0, 2, 61));
    let mut r = App::start(&format!("{tag}-r"), &world, &store, hr, true, seed, None);
    let mut e = App::start(&format!("{tag}-e"), &world, &store, he, false, seed + 1, None);
    r.account("R");
    e.account("A");
    let mut hosts = vec![hr, he, hn];
    let (mut at_e, mut at_c, mut stopped) = (Vec::new(), Vec::new(), Vec::new());
    for (i, name) in names.iter().enumerate() {
        let h = behind(&world, Ipv4Addr::new(192, 0, 2, 62 + i as u8));
        let mut c = App::start(&format!("{tag}-c{i}"), &world, &store, h, false, seed + 2 + i as u64, None);
        c.account(name);
        let (a, b) = befriend(&mut e, "A", &mut c, name);
        // `ContactAdded` comes before the other side's manifest and prekey record. The offline link
        // copies E's store, so both ends must hold them before the contact stops; without them N
        // refuses the contact's set-up (`UnknownInitiator`). They come within a second, or never: a
        // prekey record that overtakes its manifest is refused and lost (open, see HANDOFF).
        let (ea, ca) = (e.account_id(), c.account_id());
        assert!(e.until_store(10, |s| known_of(s).iter().any(|k| k.account == ca).then_some(())).is_some(), "E holds {name}'s manifest and prekey record");
        assert!(c.until_store(10, |s| known_of(s).iter().any(|k| k.account == ea).then_some(())).is_some(), "{name} holds E's manifest and prekey record");
        at_e.push(a);
        at_c.push(b);
        hosts.push(h);
        stopped.push(c.stop());
    }
    let se = e.stop();
    let n_seed = seed + 9;
    let n_dir = link_offline(&se, &format!("{tag}-n"), n_seed, &stopped.iter().collect::<Vec<_>>());
    let e = App::reopen(se);
    let cs = stopped.into_iter().map(App::reopen).collect();
    let mut n = App::open(&format!("{tag}-n"), &world, &store, hn, false, n_seed, n_dir, None);
    n.wait(30, "N started", |e| matches!(e, Event::Started { has_account: true, .. }).then_some(()));
    Family { world, dht: store, r, e, n, cs, at_e, at_c, hosts }
}

/// The text `text` received at `a` within `secs`.
fn got(a: &mut App, secs: u64, text: &str) -> bool {
    a.try_wait(secs, &mut |ev: &Event| matches!(ev, Event::MessageReceived { item, .. } if item.text == text).then_some(())).is_some()
}

/// Each contact writes `"{word} {i}"`; whether every one reached E (within 120 s) and N (within
/// `n_secs` more each; a quiet N waits that long only once).
fn contacts_write(f: &mut Family, word: &str, n_secs: u64) -> (bool, bool) {
    let (mut at_e, mut at_n) = (true, true);
    for i in 0..f.cs.len() {
        let t = format!("{word} {i}");
        f.cs[i].tx.send(Command::SendText { conv: f.at_c[i], text: t.clone(), reply_to: None, preview: None });
        at_e &= got(&mut f.e, 120, &t);
    }
    for i in 0..f.cs.len() {
        // after a miss N is quiet (or missed one, which fails the check anyway): no long wait again
        at_n &= got(&mut f.n, if at_n { n_secs } else { 5 }, &format!("{word} {i}"));
    }
    (at_e, at_n)
}

/// Live (not retired) sessions in `s` with device `dev` of account `acc`.
fn live_sessions(s: &Store, acc: &[u8; 32], dev: &[u8; 16]) -> i64 {
    s.conn().query_row("SELECT COUNT(*) FROM session WHERE peer_account_id = ?1 AND peer_device_id = ?2 AND status != 3", params![&acc[..], &dev[..]], |r| r.get(0)).unwrap()
}

/// The state of the invite with this tag. (Each device numbers its invites itself; the tag is the
/// same on every device.)
fn invite_state(s: &Store, tag: &[u8]) -> Option<i64> {
    s.conn().query_row("SELECT state FROM invite WHERE invite_tag = ?1", [tag], |r| r.get(0)).ok()
}

fn invite(a: &mut App, reusable: bool) -> i64 {
    invite_link(a, reusable).0
}

fn invite_link(a: &mut App, reusable: bool) -> (i64, String) {
    a.forget(|e| matches!(e, Event::InviteCreated { .. }));
    a.tx.send(Command::CreateInvite { reusable });
    a.wait(30, "invite", |e| if let Event::InviteCreated { id, link, .. } = e { Some((*id, link.clone())) } else { None })
}

/// `RevokeDevice` of `dev` at `a`: `Ok` on `DeviceRevoked`, the error's text otherwise.
fn revoke(a: &mut App, dev: [u8; 16]) -> Result<(), String> {
    a.forget(|e| matches!(e, Event::DeviceRevoked { .. } | Event::Error { .. }));
    a.tx.send(Command::RevokeDevice { device: DeviceId(dev), auth: Secret::new("test passphrase".into()) });
    // the answer may take long (step 8: E's engine was busy ~72 s in the command at a load of
    // about 30); R1's 60 s target is still counted from the command
    a.try_wait(180, &mut |e: &Event| match e {
        Event::DeviceRevoked { device, .. } if device.0 == dev => Some(Ok(())),
        Event::Error { kind, detail, .. } => Some(Err(format!("{kind:?}: {detail}"))),
        _ => None,
    })
    .unwrap_or_else(|| Err("no answer within 180 s".into()))
}

// ------------------------------------------------------------------------------------------------
// R3

/// M5a §9.1 **R3**, the move to a new phone: N is linked, then E leaves (`RevokeDevice` of
/// itself, §3.4). Contacts then reach N only, and E's sealed columns are gone: E reports `Left`,
/// and its store has no key to open any more. If E's leave fails, the move is finished from N
/// (`RevokeDevice { E }`, §3.4's other way) to check the rest. B hears of it from N, which takes the
/// manifest first; E's end comes with N's receipt, a bundle that is stamped like any other, so the
/// test waits for it. E's reusable link outlives E (the owner, issue #1, 8116808955): a new person
/// who opens it then reaches N, and N alone. Its single-use link does not.
#[test]
fn r3_move_to_a_new_phone_e_leaves_and_contacts_reach_n_only() {
    const TARGET: f64 = 60.0;
    const LEFT_WITHIN_S: u64 = 180;
    let _h = heavy();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut f = family("r3", 90, &["B"]);
    let own = f.e.account_id();
    let e_dev = f.e.device_id();
    let mut m = Misses::default();
    let (at_e, at_n) = contacts_write(&mut f, "before", 120);
    assert!(at_e, "R3 setup: B reaches E");
    m.check(at_n, "R3 baseline: N reads B's messages");
    let links = [true, false].map(|reusable| invite_link(&mut f.e, reusable));
    let tags = links.each_ref().map(|(id, _)| f.e.peek(|s| s.conn().query_row("SELECT invite_tag FROM invite WHERE invite_id = ?1", [id], |r| r.get::<_, Vec<u8>>(0)).unwrap()));
    let left = revoke(&mut f.e, e_dev);
    eprintln!("[r3] E leaves: {left:?}");
    m.check(left.is_ok(), format!("R3: E leaves (RevokeDevice of itself): {left:?}"));
    let t0 = Instant::now();
    if left.is_err() {
        let r = revoke(&mut f.n, e_dev);
        m.check(r.is_ok(), format!("R3: N revokes E: {r:?}"));
    }
    let dropped = f.cs[0].until_store(TARGET as u64 + 30, |s| (live_sessions(s, &own, &e_dev) == 0).then_some(())).map(|_| secs(t0.elapsed()));
    eprintln!("[r3] E's sessions dropped at B after {dropped:?} s");
    m.check(dropped.is_some_and(|t| t <= TARGET), format!("R3: B drops E's sessions within {TARGET} s: {dropped:?} s"));
    f.e.forget(|_| true);
    f.n.forget(|_| true);
    f.cs[0].tx.send(Command::SendText { conv: f.at_c[0], text: "after the move".into(), reply_to: None, preview: None });
    let to_n = got(&mut f.n, 120, "after the move");
    let to_e = got(&mut f.e, 10, "after the move");
    m.check(to_n, "R3: B reaches N after the move");
    m.check(!to_e, "R3: B no longer reaches E");
    // §3.4 steps 2 to 4: the leaving device destroys its keys and deletes its sealed columns, then
    // reports it. (`f.e.forget` above may have dropped the event: the store tells as well)
    let gone = |f: &Family| matches!(Store::open(&f.e.dir, &mut vault(f.e.seed), &mut NoAuth), Err(hp_store::StoreError::Left));
    let mut left_now = gone(&f);
    while !left_now && left.is_ok() && t0.elapsed() < Duration::from_secs(LEFT_WITHIN_S) {
        std::thread::sleep(Duration::from_secs(1));
        left_now = gone(&f);
    }
    eprintln!("[r3] E's vault holds no key: {left_now}, seen {:.1} s after the command's answer", secs(t0.elapsed()));
    m.check(left.is_ok() && left_now, "R3: E's keys and sealed columns are gone after it left");
    if left_now {
        let at_n = |f: &Family| tags.each_ref().map(|t| f.n.peek(|s| invite_state(s, t)));
        m.check(at_n(&f) == [Some(1), Some(4)], format!("R3: N keeps E's reusable link and closes the single-use one: {:?}", at_n(&f)));
        let h = behind(&f.world, Ipv4Addr::new(192, 0, 2, 75));
        let mut x = App::start("r3-x", &f.world, &f.dht, h, false, 97, None);
        x.account("X");
        x.tx.send(Command::OpenInvite { link: links[1].1.clone() });
        f.n.forget(|_| true);
        f.e.forget(|_| true);
        let t = Instant::now();
        x.tx.send(Command::OpenInvite { link: links[0].1.clone() });
        let req = f.n.try_wait(180, &mut |e: &Event| if let Event::ContactRequest { id, .. } = e { Some(*id) } else { None });
        eprintln!("[r3] a new person's request by E's old link at N after {:.1} s: {}", secs(t.elapsed()), req.is_some());
        m.check(req.is_some(), "R3: a new person reaches N by E's reusable link after the move");
        if let Some(id) = req {
            f.n.tx.send(Command::AnswerRequest { id, accept: true });
            let met = x.until_store(120, |s| (live_sessions(s, &own, &f.n.device_id()) > 0).then_some(())).is_some();
            m.check(met, "R3: and has a session with N");
        }
        m.check(x.peek(|s| live_sessions(s, &own, &e_dev)) == 0, "R3: and none with E");
        let contacts: i64 = f.n.peek(|s| s.conn().query_row("SELECT count(*) FROM contact", [], |r| r.get(0)).unwrap());
        m.check(contacts <= 2 && at_n(&f)[1] == Some(4), format!("R3: nobody came by the single-use link, which stays closed: {contacts} contacts at N"));
    }
    drop((f.r, f.cs));
    m.assert_none("R3");
}

// ------------------------------------------------------------------------------------------------
// S2

/// Why an op did not arrive, for the log: does it wait on this device, wait in its outbox, or was
/// it sent under a key set the other device does not have?
fn sync_state(a: &App) -> String {
    let own = a.account_id();
    a.peek(|s| {
        let me = Account::load(s).unwrap();
        let kinds: Vec<i64> = s.conn().prepare("SELECT kind FROM sync_lww ORDER BY kind").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
        let waiting: i64 = s.conn().query_row("SELECT COUNT(*) FROM sync_pending", [], |r| r.get(0)).unwrap();
        format!("own key set v{}, op kinds held {kinds:?}, {waiting} op(s) waiting, {} bundle(s) to own devices in the outbox", account::own_aks(s, &me).unwrap().aks_version, built_to(s, &own).len())
    })
}

/// The outbox rows by kind, whether they go to a device, and whether their bundle is built.
fn outbox(s: &mut Store) -> Vec<(i64, bool, bool, i64)> {
    let mut st = s.conn().prepare("SELECT kind, to_device IS NOT NULL, bundle IS NOT NULL, COUNT(*) FROM outbox GROUP BY 1, 2, 3").unwrap();
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().map(|r| r.unwrap()).collect()
}

/// The own keys and the own other devices: a block on E rotates E's address key set (M4 §6.4). N
/// listens on the tags of the set it holds, so what E sent it under the new set's tags never
/// arrived, 6d's `AksUpdate` with that set included, and E reached N no more. Now the newest
/// `AksUpdate` goes under the key N knows, and the rest once N has shown that it holds the new set
/// (M5a §4.3, step 8).
#[test]
fn a_block_and_the_new_keys_reach_the_other_own_device() {
    let _h = heavy();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut f = family("bk", 140, &["B", "C"]);
    let b = f.cs[0].account_id();
    // E and N hear each other before the block
    let (at_e, at_n) = contacts_write(&mut f, "before", 120);
    assert!(at_e && at_n, "both own devices hear the contacts");
    let keys = |a: &App| a.peek(|s| account::own_aks(s, &Account::load(s).unwrap()).unwrap().aks_version);
    assert_eq!(keys(&f.e), keys(&f.n), "one key set before the block");
    let t = Instant::now();
    f.e.tx.send(Command::Block { conv: f.at_e[0] });
    f.e.wait(30, "B blocked on E", |e| matches!(e, Event::Blocked { blocked: true, .. }).then_some(()));
    let on_n = f.n.until_store(60, |s| blocked_at(s, &b).then_some(())).map(|_| secs(t.elapsed()));
    let new = keys(&f.e);
    let set_on_n = f.n.until_store(if on_n.is_some() { 60 } else { 1 }, |s| (account::own_aks(s, &Account::load(s).unwrap()).unwrap().aks_version == new).then_some(())).map(|_| secs(t.elapsed()));
    eprintln!("[bk] on N after E's block: the block {on_n:?} s, the new key set {set_on_n:?} s");
    if on_n.is_none() || set_on_n.is_none() {
        eprintln!("[bk] E: {}; N: {}", sync_state(&f.e), sync_state(&f.n));
    }
    let mut m = Misses::default();
    m.check(on_n.is_some(), "E's block reaches N");
    m.check(set_on_n.is_some(), "E's new address key set reaches N");
    drop((f.r, f.n, f.cs));
    m.assert_none("a block and the new keys");
}

/// The same with N off for longer than E listens on its old set (M4 §6.4): N comes back, knows only
/// that set and writes to a contact before it has heard anything. The block and the new set still
/// reach N, and N's messages reach E, although N built them for E under tags E has left.
#[test]
fn a_device_that_was_away_gets_the_new_keys_and_what_it_wrote_arrives() {
    let _h = heavy();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut f = family("aw", 160, &["B", "C"]);
    let b = f.cs[0].account_id();
    let own = f.e.account_id();
    let (at_e, at_n) = contacts_write(&mut f, "before", 120);
    assert!(at_e && at_n, "both own devices hear the contacts");
    let Family { r, mut e, n, mut cs, at_e, .. } = f;
    let n = n.stop();
    e.tx.send(Command::Block { conv: at_e[0] });
    e.wait(30, "B blocked on E", |e| matches!(e, Event::Blocked { blocked: true, .. }).then_some(()));
    let version = |s: &mut Store| account::own_aks(s, &Account::load(s).unwrap()).unwrap().aks_version;
    let old = peek_dir(&n.dir, n.seed, version);
    let new = e.until_store(10, |s| Some(version(s)).filter(|v| *v != old)).expect("the block rotates E's keys");
    // C has E's new keys, or it could not carry anything for E
    if cs[1].until_store(60, |s| account::current_aks(s, &own).unwrap().is_some_and(|a| a.aks_version == new).then_some(())).is_none() {
        let held = |s: &mut Store| -> (Vec<(i64, i64)>, u64) {
            let v = s.conn().prepare("SELECT manifest_version, aks_version FROM address_key_set WHERE account_id = ?1").unwrap().query_map([&own[..]], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect();
            (v, account::load_manifest(s, &own).unwrap().unwrap().0.version)
        };
        panic!("C has E's new set v{new}: E's sets and manifest at C {:?}, at E {:?}; E's outbox {:?}", cs[1].peek(held), e.peek(held), e.peek(outbox));
    }
    // four epochs later, as far as E is concerned: it listens on the new set only
    let e = e.stop();
    let gone = peek_dir(&e.dir, e.seed, |s| s.conn().execute("UPDATE address_key_set SET listen_until_epoch = 0 WHERE account_id = ?1 AND aks_version < ?2", params![&own[..], new as i64]).unwrap());
    assert!(gone > 0, "E had kept its old set for the listening period");
    // N alone: it writes to C, and builds the copies for E under the set it knows
    let mut n = App::reopen(n);
    let texts = ["from away 1", "from away 2"];
    for t in texts {
        n.tx.send(Command::SendText { conv: at_e[1], text: t.into(), reply_to: None, preview: None });
        if !got(&mut cs[1], 60, t) {
            let mut errs = Vec::new();
            n.try_wait(1, &mut |e: &Event| -> Option<()> {
                if matches!(e, Event::Error { .. }) {
                    errs.push(format!("{e:?}"));
                }
                None
            });
            panic!("C hears N: N's errors {errs:?}, its outbox {:?}; {}", n.peek(outbox), sync_state(&n));
        }
    }
    let built = n.until_store(60, |s| Some(built_to(s, &own).len()).filter(|k| *k >= texts.len()));
    assert!(built.is_some(), "N built its copies for E");
    assert_eq!(n.peek(version), old, "N has heard nothing yet");
    let mut e = App::reopen(e);
    let t = Instant::now();
    let on_n = n.until_store(90, |s| (blocked_at(s, &b) && version(s) == new).then_some(())).map(|_| secs(t.elapsed()));
    let held = |s: &mut Store| -> i64 { texts.iter().map(|t| s.conn().query_row("SELECT COUNT(*) FROM message WHERE INSTR(body, ?1) > 0", [t.as_bytes()], |r| r.get::<_, i64>(0)).unwrap()).sum() };
    let at_e = e.until_store(90, |s| (held(s) == texts.len() as i64).then_some(())).map(|_| secs(t.elapsed()));
    eprintln!("[aw] after E's return: the block and the set on N {on_n:?} s, N's messages on E {at_e:?} s");
    if on_n.is_none() || at_e.is_none() {
        eprintln!("[aw] E: {}, {} of the messages; N: {}", sync_state(&e), e.peek(held), sync_state(&n));
    }
    let mut m = Misses::default();
    m.check(on_n.is_some(), "E's block and new address key set reach N");
    m.check(at_e.is_some(), "what N wrote while it was away reaches E");
    drop((r, e, n, cs));
    m.assert_none("a device that was away");
}

/// A content object longer than one bundle goes to the own other devices as a pointer to each and
/// its pieces (M5a §4.1). The pieces went on the own account tag. E listens on that tag too, so E's
/// router took its own pieces for bundles addressed to E and offered them to nobody: N got the
/// pointer and never a piece. Now they go under N's device tag, like the pointer. A long message E
/// sent, a manifest and 6d's `AksUpdate` all go this way.
#[test]
fn a_long_message_reaches_the_other_own_device() {
    let _h = heavy();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut f = family("lm", 150, &["B"]);
    let (at_e, at_n) = contacts_write(&mut f, "before", 120);
    assert!(at_e && at_n, "both own devices hear the contact");
    let text = "a long message ".repeat(300);
    let t = Instant::now();
    f.e.tx.send(Command::SendText { conv: f.at_e[0], text: text.clone(), reply_to: None, preview: None });
    let at_b = got(&mut f.cs[0], 60, &text);
    // whole at N: the message's row, with its content (a pointer without its pieces makes none)
    let len = text.len() as i64;
    let whole = f.n.until_store(30, |s| (s.conn().query_row("SELECT COUNT(*) FROM message WHERE LENGTH(body) >= ?1", [len], |r| r.get::<_, i64>(0)).unwrap() > 0).then_some(())).map(|_| secs(t.elapsed()));
    let open: i64 = f.n.peek(|s| s.conn().query_row("SELECT COUNT(*) FROM pending_content", [], |r| r.get(0)).unwrap());
    eprintln!("[lm] a message of {len} bytes: at the contact {at_b}; whole at N after {whole:?} s, {open} pointer(s) still waiting there; E: {}", sync_state(&f.e));
    assert!(at_b, "the contact has the message");
    assert!(whole.is_some(), "E's message never reaches N whole ({open} pointer(s) waiting)");
    assert_eq!(open, 0, "N waits for no more pieces");
    drop((f.r, f.n, f.cs));
}

/// The block state of `acc` here.
fn blocked_at(s: &Store, acc: &[u8; 32]) -> bool {
    account::blocked(s, acc).unwrap()
}

fn setting_at(s: &Store, key: &str) -> Option<Vec<u8>> {
    s.conn().query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).ok()
}

/// M5a §9.1 **S2** (the `hp-netsim` part; the property test is `hp-identity`'s `sync_s2.rs`):
/// own devices E and N, cut off from everything, change the same things, then come back. Contact
/// B was blocked on both before; offline E unblocks it, and nothing speaks against that. E blocks
/// C and unblocks it, while N blocks C: N's block is concurrent with both, so it wins. E revokes
/// an invite; each changes a setting. Every device must end in the same state within 60 s of their
/// return. (An engine refuses to block a contact that is blocked already, so B's half of the old
/// plan, N blocking it a second time, is left to the property test, as is a contact's nickname.)
#[test]
#[ignore = "needs 6d, the op kinds and the own-device gap above (after a key rotation)"]
fn s2_concurrent_changes_on_two_offline_devices_converge_and_a_concurrent_block_wins() {
    const TARGET: f64 = 60.0;
    let _h = heavy();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut f = family("s2", 100, &["B", "C"]);
    let (b, c) = (f.cs[0].account_id(), f.cs[1].account_id());
    let mut m = Misses::default();
    let inv = invite(&mut f.e, false);
    let tag: Vec<u8> = f.e.peek(|s| s.conn().query_row("SELECT invite_tag FROM invite WHERE invite_id = ?1", [inv], |r| r.get(0)).unwrap());
    // the shared start: B blocked on E, and N learns it
    let t = Instant::now();
    f.e.tx.send(Command::Block { conv: f.at_e[0] });
    f.e.wait(30, "B blocked on E", |e| matches!(e, Event::Blocked { blocked: true, .. }).then_some(()));
    let synced = f.n.until_store(60, |s| blocked_at(s, &b).then_some(())).map(|_| secs(t.elapsed()));
    eprintln!("[s2] E's block of B on N after {synced:?} s");
    if synced.is_none() {
        eprintln!("[s2] E: {}; N: {}", sync_state(&f.e), sync_state(&f.n));
    }
    assert!(synced.is_some(), "S2 setup: E's block of B reaches N (6b's sync)");
    let n_has_invite = f.n.peek(|s| invite_state(s, &tag));
    eprintln!("[s2] E's invite on N before the split: {n_has_invite:?}");

    // the split: E and N reach no one, not even each other
    let (he, hn) = (f.hosts[1], f.hosts[2]);
    for &h in &f.hosts {
        for x in [he, hn] {
            if h != x {
                f.world.block(x, h);
            }
        }
    }
    let at = f.at_e.clone();
    f.e.forget(|_| true);
    f.n.forget(|_| true);
    f.e.tx.send(Command::Unblock { conv: at[0] });
    f.e.wait(30, "B unblocked on E", |e| matches!(e, Event::Blocked { blocked: false, .. }).then_some(()));
    f.e.tx.send(Command::Block { conv: at[1] });
    f.e.wait(30, "C blocked on E", |e| matches!(e, Event::Blocked { blocked: true, .. }).then_some(()));
    f.e.forget(|e| matches!(e, Event::Blocked { .. }));
    f.e.tx.send(Command::Unblock { conv: at[1] });
    f.e.wait(30, "C unblocked on E", |e| matches!(e, Event::Blocked { blocked: false, .. }).then_some(()));
    f.e.tx.send(Command::RevokeInvite { id: inv });
    f.e.tx.send(Command::SetSetting(Setting::ReadReceipts(false)));
    f.n.tx.send(Command::Block { conv: at[1] });
    f.n.wait(30, "C blocked on N", |e| matches!(e, Event::Blocked { blocked: true, .. }).then_some(()));
    f.n.tx.send(Command::SetSetting(Setting::DisappearDefault(3_600)));
    std::thread::sleep(Duration::from_secs(5));

    // both come back
    for &h in &f.hosts {
        for x in [he, hn] {
            if h != x {
                f.world.unblock(x, h);
            }
        }
    }
    let t1 = Instant::now();
    let want = |s: &mut Store| (!blocked_at(s, &b) && blocked_at(s, &c)).then_some(());
    let on_e = f.e.until_store(TARGET as u64, want).map(|_| secs(t1.elapsed()));
    let on_n = f.n.until_store(TARGET as u64, want).map(|_| secs(t1.elapsed()));
    eprintln!("[s2] B unblocked and C blocked: on E after {on_e:?} s, on N after {on_n:?} s (target {TARGET} s)");
    let state = |a: &App| a.peek(|s| (blocked_at(s, &b), blocked_at(s, &c), invite_state(s, &tag), setting_at(s, "read_receipts"), setting_at(s, "disappear_default")));
    // the invite and the settings are other ops, so they may land a moment later: the same limit
    let (mut se, mut sn) = (state(&f.e), state(&f.n));
    while (se != sn || se.2.is_none() || se.3.is_none() || se.4.is_none()) && secs(t1.elapsed()) < TARGET {
        std::thread::sleep(Duration::from_millis(100));
        (se, sn) = (state(&f.e), state(&f.n));
    }
    let all = secs(t1.elapsed());
    // and they stay so
    std::thread::sleep(Duration::from_secs(5));
    (se, sn) = (state(&f.e), state(&f.n));
    eprintln!("[s2] the last change seen after {all} s (target {TARGET} s)");
    eprintln!("[s2] E: B blocked {}, C blocked {}, invite {:?}, read receipts {:?}, disappear {:?}", se.0, se.1, se.2, se.3, se.4);
    eprintln!("[s2] N: B blocked {}, C blocked {}, invite {:?}, read receipts {:?}, disappear {:?}", sn.0, sn.1, sn.2, sn.3, sn.4);
    m.check(on_e.is_some_and(|t| t <= TARGET), format!("S2: on E, B stays unblocked and N's concurrent block of C wins within {TARGET} s: {on_e:?} s (B {}, C {})", se.0, se.1));
    m.check(on_n.is_some_and(|t| t <= TARGET), format!("S2: on N, E's unblock of B arrives and its own block of C stands within {TARGET} s: {on_n:?} s (B {}, C {})", sn.0, sn.1));
    m.check((se.0, se.1) == (false, true) && (sn.0, sn.1) == (false, true), format!("S2: B unblocked and C blocked at the end: E {}/{}, N {}/{}", se.0, se.1, sn.0, sn.1));
    m.check(se.2.is_some() && se.2 == sn.2, format!("S2: E's invite revocation reaches N: E {:?}, N {:?}", se.2, sn.2));
    m.check(se.3.is_some() && se.4.is_some() && se.3 == sn.3 && se.4 == sn.4, format!("S2: both settings are set and the same on both devices: E {:?}/{:?}, N {:?}/{:?}", se.3, se.4, sn.3, sn.4));
    drop((f.r, f.cs));
    m.assert_none("S2");
}

// ------------------------------------------------------------------------------------------------
// A second single-use join (issue #1, 7808314509, 7808337845 point 6)

/// Relay R, and A, B and C, each behind its own NAT, with accounts. B is the phone `b_cpu`, or this
/// machine.
fn three(tag: &str, seed: u64, b_cpu: Option<SimCpu>) -> (App, App, App, App) {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 99), None);
    let mut r = App::start(&format!("{tag}-r"), &world, &store, hr, true, seed, None);
    r.account("R");
    let dev = |i: u8, name: &str| {
        let h = behind(&world, Ipv4Addr::new(192, 0, 2, 90 + i));
        let (tag, seed) = (format!("{tag}-{}", name.to_lowercase()), seed + u64::from(i));
        let mut a = match b_cpu {
            Some(cpu) if name == "B" => App::start_on(&tag, &world, &store, h, seed, cpu),
            _ => App::start(&tag, &world, &store, h, false, seed, None),
        };
        a.account(name);
        a
    };
    let (a, b, c) = (dev(1, "A"), dev(2, "B"), dev(3, "C"));
    (r, a, b, c)
}

/// B joins A through A's single-use link, then at once C through C's: both contacts form. (On a
/// machine under load in a debug build the second once took over 400 s, and was reported as never
/// completing; the next test shows why it was slow.)
#[test]
fn a_second_single_use_join_completes() {
    let _h = heavy();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let (r, mut a, mut b, mut c) = three("sj", 110, None);
    let t = Instant::now();
    befriend(&mut a, "A", &mut b, "B");
    eprintln!("[sj] first contact after {:.1} s", secs(t.elapsed()));
    let t = Instant::now();
    befriend(&mut c, "C", &mut b, "B");
    eprintln!("[sj] second contact after {:.1} s", secs(t.elapsed()));
    drop((r, a, b, c));
}

/// M1b §6.7: a first contact with two devices on either side. A setup goes under no invite's tag and no
/// answer's, since one device alone listens on those: it waits for the contact's address key set. In
/// the end every device has a session with each of the other account's, and no row waits for a tag.
#[test]
fn a_first_contact_with_two_devices_on_either_side_leaves_nobody_out() {
    let _h = heavy();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let mut r = App::start("two2-r", &world, &store, world.add_host(Ipv4Addr::new(203, 0, 113, 98), None), true, 330, None);
    r.account("R");
    // an account with two devices behind one home NAT, no contacts yet
    let two = |name: &str, seed: u64, ip: u8| {
        let (h1, h2) = home(&world, Ipv4Addr::new(192, 0, 2, ip));
        let mut e = App::start(&format!("two2-{name}1"), &world, &store, h1, false, seed, None);
        e.account(name);
        let s = e.stop();
        let n_dir = link_offline(&s, &format!("two2-{name}2"), seed + 5, &[]);
        let e = App::reopen(s);
        let mut n = App::open(&format!("two2-{name}2"), &world, &store, h2, false, seed + 5, n_dir, None);
        n.wait(30, "the second device started", |e| matches!(e, Event::Started { has_account: true, .. }).then_some(()));
        (e, n)
    };
    let (mut a1, mut a2) = two("A", 331, 71);
    let (mut b1, mut b2) = two("B", 341, 72);
    let t = Instant::now();
    let (_, at_b) = befriend(&mut a1, "A", &mut b1, "B");
    eprintln!("[two2] contact after {:.1} s", secs(t.elapsed()));
    b1.tx.send(Command::SendText { conv: at_b, text: "to both".into(), reply_to: None, preview: None });
    assert!(got(&mut a1, 120, "to both") && got(&mut a2, 120, "to both"), "both devices of A get it");
    let (aa, ba) = (a1.account_id(), b1.account_id());
    let (ad, bd) = ([a1.device_id(), a2.device_id()], [b1.device_id(), b2.device_id()]);
    let mut m = Misses::default();
    for (who, app, peer, devs) in [("A1", &mut a1, ba, bd), ("A2", &mut a2, ba, bd), ("B1", &mut b1, aa, ad), ("B2", &mut b2, aa, ad)] {
        let all = app.until_store(180, |s| devs.iter().all(|d| live_sessions(s, &peer, d) > 0).then_some(()));
        m.check(all.is_some(), format!("{who} has a session with both devices of the other account"));
        // setups that waited for the set went once it was here
        let none = app.until_store(60, |s| {
            let n: i64 = s.conn().query_row("SELECT count(*) FROM outbox WHERE to_account = ?1 AND bundle IS NULL", [&peer[..]], |r| r.get(0)).unwrap();
            (n == 0).then_some(())
        });
        m.check(none.is_some(), format!("{who} has no row left waiting"));
    }
    eprintln!("[two2] all sessions after {:.1} s", secs(t.elapsed()));
    drop((r, a1, a2, b1, b2));
    m.assert_none("two2");
}

/// The outbox rows of `s` to account `acc` whose bundle is built: `out_id`, and whether it
/// carries postage (a bundle sent without has the nonce 0).
fn built_to(s: &Store, acc: &[u8; 32]) -> Vec<(i64, bool)> {
    let mut st = s.conn().prepare("SELECT out_id, bundle FROM outbox WHERE to_account = ?1 AND bundle IS NOT NULL").unwrap();
    let rows: Vec<(i64, Vec<u8>)> = st.query_map([&acc[..]], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect();
    rows.into_iter().map(|(i, b)| (i, *hp_wire::Bundle::decode(&b).expect("a stored bundle").postage_nonce() != [0; 8])).collect()
}

/// How many messages wait for pieces in this store.
fn waits(s: &mut Store) -> i64 {
    s.conn().query_row("SELECT COUNT(*) FROM pending_content", [], |r| r.get::<_, i64>(0)).unwrap()
}

/// A contact's long message, whose pieces travel once for all devices under the account tag, with
/// both own devices at one anchor: whether each has it whole.
fn contacts_long_message(tag: &str, seed: u64) -> (bool, bool) {
    let mut f = family(tag, seed, &["B"]);
    let (at_e, at_n) = contacts_write(&mut f, "before", 120);
    assert!(at_e && at_n, "both own devices hear the contact");
    let text = "a long message ".repeat(300);
    let t = Instant::now();
    f.cs[0].tx.send(Command::SendText { conv: f.at_c[0], text: text.clone(), reply_to: None, preview: None });
    let e = got(&mut f.e, 90, &text);
    let te = secs(t.elapsed());
    let n = got(&mut f.n, 90, &text);
    let (we, wn) = (f.e.peek(waits), f.n.peek(waits));
    eprintln!("[{tag}] a contact's {} bytes: whole at E {e} after {te:.1} s, at N {n} after {:.1} s; waiting for pieces: E {we}, N {wn}", text.len(), secs(t.elapsed()));
    (e, n)
}

/// Everybody is online.
#[test]
fn a_contacts_long_message_reaches_both_own_devices_at_one_anchor() {
    let _h = heavy();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    assert_eq!(contacts_long_message("cl", 180), (true, true));
}

/// One own device (`e`: the first, E) is off while the contact writes, and the contact is off when it
/// comes back: only the anchor and the other own device have the pieces then. The anchor serves the
/// account's tags for both and holds the pieces for each (M4 §6.1; before, for one of them only).
fn contacts_long_message_while_one_is_away(tag: &str, seed: u64, e_away: bool) {
    let mut f = family(tag, seed, &["B"]);
    // whether an anchor serves this device its tags. The fixture copies E's store, so N has the invite
    // that B joined by too, and an invite's tag has one client: one of them is refused that one
    let served = |a: &App| {
        a.log.iter().any(|e| {
            let Event::NetStage { stage } = e else { return false };
            let n: Vec<u32> = stage.strip_prefix("Registered {").map(|s| s.split(|c: char| !c.is_ascii_digit()).filter_map(|x| x.parse().ok()).collect()).unwrap_or_default();
            matches!(n[..], [ok, refused] if ok > 1 && refused <= 1)
        })
    };
    let (at_e, at_n) = contacts_write(&mut f, "before", 120);
    assert!(at_e && at_n, "both own devices hear the contact");
    let end = Instant::now() + Duration::from_secs(90);
    while !(served(&f.e) && served(&f.n)) && Instant::now() < end {
        for a in [&mut f.e, &mut f.n] {
            a.try_wait(1, &mut |_: &Event| None::<()>);
        }
    }
    assert!(served(&f.e) && served(&f.n), "control: both are clients of the anchor");
    let Family { r, e, n, mut cs, at_c, .. } = f;
    let (away, mut here) = if e_away { (e, n) } else { (n, e) };
    let name = away.name.clone();
    let away = away.stop();
    let text = "a long message ".repeat(300);
    cs[0].tx.send(Command::SendText { conv: at_c[0], text: text.clone(), reply_to: None, preview: None });
    assert!(got(&mut here, 60, &text), "the other one has it whole");
    std::thread::sleep(Duration::from_secs(10));
    let b = cs.remove(0).stop();
    let t = Instant::now();
    let mut back = App::reopen(away);
    let whole = got(&mut back, 150, &text);
    eprintln!("[{tag}] {name} is back: the contact's {} bytes whole {whole} after {:.1} s; waiting for pieces: {}", text.len(), secs(t.elapsed()), back.peek(waits));
    drop((r, here, b));
    assert!(whole, "the device that was away gets the pieces too");
    // its first search finds the relay, which it is dialing already for a message to the contact's
    // anchor: that link is its anchor's too, not only the one of the next search 30 s later (M4 §15.15)
    let searches = back.log.iter().map_while(|e| match e {
        Event::NetStage { stage } if stage.starts_with("Anchored") => None,
        Event::NetStage { stage } => Some(usize::from(stage.starts_with("RelaysFound { n: 1 }"))),
        _ => Some(0),
    });
    assert_eq!(searches.sum::<usize>(), 1, "it has its anchor from the first search");
}

#[test]
fn a_contacts_long_message_waits_at_the_anchor_for_one_own_device() {
    let _h = heavy();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    contacts_long_message_while_one_is_away("cs", 190, true);
}

#[test]
fn a_contacts_long_message_waits_at_the_anchor_for_the_other_own_device_too() {
    let _h = heavy();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    contacts_long_message_while_one_is_away("co", 200, false);
}

/// Why a second join was slow. B's identity goes to A as pieces without postage on their bound
/// link (M4 §15.15, decision 2). Nobody acknowledges a piece, so 20 s later B mints the postage of
/// all of them, although A has them all. That ran beside the minting of whatever B sent next, on
/// the same cores: a contact request to C started then shared them until the 65 or so late stamps
/// were done (second contact after 15 to 17 s).
///
/// Now nothing already sent once is stamped while a bundle that has not gone at all still waits for
/// its postage (`hp-node`'s `late`; for at most 60 s).
#[test]
fn late_stamps_do_not_slow_the_next_contact_request() {
    let _h = heavy();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    // B is the budget phone of `app.rs`: a fast PC mints the whole request within 0.2 s, between two
    // looks at the store, and then the test can't tell
    let budget = SimCpu { mint_threads: 4, slowdown: 6.4, mint_slowdown: 10.1, gpu_mint_rate: 32e6 };
    let (r, mut a, mut b, mut c) = three("ls", 120, Some(budget));
    let t = Instant::now();
    befriend(&mut a, "A", &mut b, "B");
    let first = secs(t.elapsed());
    let (a_id, b_id) = (a.account_id(), b.account_id());
    // A holds all of B's identity: none of the pieces is needed again
    assert!(a.until_store(60, |s| known_of(s).iter().any(|k| k.account == b_id).then_some(())).is_some(), "A holds B's manifest and prekey record");
    let sent: Vec<i64> = b.until_store(60, |s| Some(built_to(s, &a_id).into_iter().filter(|(_, p)| !p).map(|(i, _)| i).collect::<Vec<_>>()).filter(|v| !v.is_empty())).expect("B's identity went without postage");
    c.tx.send(Command::CreateInvite { reusable: false });
    let link = c.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    // the late stamps have begun: B opens C's link
    assert!(b.until_store(60, |s| built_to(s, &a_id).iter().any(|(i, p)| *p && sent.contains(i)).then_some(())).is_some(), "B stamps the pieces it already sent");
    // stamped since, whether its row is still there or gone (A's answer to the routed copy)
    let stamped = |s: &Store| sent.len() - built_to(s, &a_id).iter().filter(|(i, p)| !*p && sent.contains(i)).count();
    let (before, last): (usize, i64) = b.peek(|s| (stamped(s), s.conn().query_row("SELECT MAX(out_id) FROM outbox", [], |r| r.get(0)).unwrap()));
    let t = Instant::now();
    b.tx.send(Command::OpenInvite { link });
    // the request's fragments (kind 2): from the first one queued until each has its postage
    let request = |s: &Store| -> (i64, i64) { s.conn().query_row("SELECT COUNT(*), COUNT(bundle) FROM outbox WHERE kind = 2 AND out_id > ?1", [last], |r| Ok((r.get(0)?, r.get(1)?))).unwrap() };
    let queued = b.until_store(120, |s| (request(s).0 > 0).then(|| stamped(s))).expect("B's request to C is queued");
    let t_req = Instant::now();
    // how many late stamps the store had each time a fragment was still missing. (Not when the last
    // one is seen: that look comes 50 to 150 ms after it, and by then the late stamps go on as they
    // should, one in 20 ms on a PC.) Both numbers are read in one transaction
    let mut looks = Vec::new();
    b.until_store(600, |s| {
        s.conn().execute_batch("BEGIN").unwrap();
        let (all, built) = request(s);
        let late = stamped(s);
        s.conn().execute_batch("COMMIT").unwrap();
        if built < all {
            looks.push(late);
        }
        (built == all).then_some(())
    })
    .expect("B's request to C is minted");
    let built = looks.last().copied().unwrap_or(queued);
    let mint = secs(t_req.elapsed());
    b.conv_named(600, "C");
    c.conv_named(120, "B");
    eprintln!(
        "[ls] first contact {first:.1} s; second {:.1} s; its request's postage {mint:.1} s; {} pieces sent before, stamped late: {before} when C's link was opened, {queued} when the request was queued, {built} at the last of {} looks before it was minted",
        secs(t.elapsed()),
        sent.len(),
        looks.len()
    );
    drop((r, a, c));
    assert!(queued < sent.len(), "inconclusive: every late stamp was done before the request was queued");
    assert!(looks.len() > 1, "inconclusive: the request was minted between two looks");
    // at most two that began before: minted, but not in the store yet when the request was seen
    // queued (without the wait: 21 and 41 here)
    assert!(built <= queued + 2, "{} late stamps of pieces A already has were minted while the request to C waited for its postage", built - queued);
}

/// Why a contact could take minutes on a slow or busy device. M4 §15.16, the stall fix: a bundle
/// that waits for its postage goes without it as soon as its contact has a bound link. When links
/// came to be bound per device (`6137974`), that covered only the rows to one device, not the pieces
/// to the account tag, and nearly all of an identity is pieces. So when B's identity was queued
/// before the link was bound, B minted every piece, one after the other, although the link was bound
/// meanwhile. Now a piece goes without postage once every listed device of A has a bound link.
///
/// That happens when the request reached A through a relay: A then offers to bind the relay's link,
/// which B doesn't know, and the direct link is bound only by a second offer and its answer. Here
/// A and B can't reach each other until A has the request. B is the old low-end phone of
/// `latency_table.py` (`old-b`).
#[test]
fn an_identitys_pieces_go_without_postage_once_the_link_is_bound() {
    let _h = heavy();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let old = SimCpu { mint_threads: 5, slowdown: 11.1, mint_slowdown: 18.8, gpu_mint_rate: 10e6 };
    let mut worst = 0;
    for i in 0..3u8 {
        let world = World::new();
        let store = SimDhtStore::new(&world);
        let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 99), None);
        let (ha, hb) = (behind(&world, Ipv4Addr::new(192, 0, 2, 81)), behind(&world, Ipv4Addr::new(192, 0, 2, 82)));
        let mut r = App::start(&format!("ip-r{i}"), &world, &store, hr, true, 129, None);
        r.account("R");
        let mut a = App::start(&format!("ip-a{i}"), &world, &store, ha, false, 130, None);
        let mut b = App::start_on(&format!("ip-b{i}"), &world, &store, hb, 131, old);
        a.account("A");
        b.account("B");
        let a_id = a.account_id();
        a.tx.send(Command::CreateInvite { reusable: false });
        let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
        world.block(ha, hb);
        let t = Instant::now();
        b.tx.send(Command::OpenInvite { link });
        let b_id = b.account_id();
        // A has the request, through the relay: now the two can link
        assert!(a.until_store(120, |s| account::contact_state(s, &b_id).unwrap().map(|_| ())).is_some(), "B's request reaches A");
        world.unblock(ha, hb);
        let asked = secs(t.elapsed());
        assert!(a.until_store(300, |s| known_of(s).iter().any(|k| k.account == b_id).then_some(())).is_some(), "A holds B's manifest and prekey record");
        let done = secs(t.elapsed());
        let rows = b.peek(|s| built_to(s, &a_id));
        let minted = rows.iter().filter(|(_, p)| *p).count();
        eprintln!("[ip] run {i}: A has B's request {asked:.1} s and B's identity {done:.1} s after B opened the link; of B's {} bundles to A, {minted} with postage", rows.len());
        worst = worst.max(minted);
        drop((r, a, b));
    }
    assert!(worst <= 20, "{worst} bundles were minted, nearly all of them after the link was bound");
}
