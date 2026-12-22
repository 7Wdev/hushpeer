//! M5a §9.1 acceptance **R1** (and R2, in the same world) with full `hp-node` engines on the
//! simulated internet: own devices E and N, contacts of E, and a relay. Taken from the step 8
//! tests (`devices.rs` on the step 8 branch: S1, S2, R1, R2, R3) with only what R1 needs; the
//! harness is a copy of `app.rs`'s (test files cannot share code without a common module). Each
//! engine has its own runtime and real time; only its internet node is simulated
//! (`SimNetFactory`).
//!
//! **No device-link driver here.** 6c's driver (and the L tests) belong to another team. A second
//! own device N is made offline by [`link_offline`], the way the 6b tests in `hp-identity`
//! (`syncstore.rs`, `linked_with`) and `hp-node` (`engine::repair_tests::linked`) make one: E's
//! state is exported (`export_state`) into N's new store (`Account::create_from_link`), E stores
//! the new manifest and N's prekey record (6c's commit point), each contact stores them too (what
//! E's publish brings, so no publish mark is left), and E and each contact set up a session to N,
//! in memory, envelopes handed over directly, then committed to each store. Every engine is
//! stopped while it runs. What follows runs on the engines alone.
//!
//! Run with `cargo test -p hp-netsim --test revoke -- --test-threads 1 --nocapture`.

use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hp_crypto::test_rng::TestRng;
use hp_crypto::{SecretBytes, XWingPublicKey, XWingSecretKey, XwhPublicKey};
use hp_identity::keys::DeviceKeys;
use hp_identity::{account, Account};
use hp_node::api::{Command, ConvId, DeviceId, Event, Secret};
use hp_node::power::{Clock, SimulatedPower, SystemClock};
use hp_node::{start, CommandSender, Config, EventReceiver, InternetConfig, Platform};
use hp_netsim::{Filtering, HostId, Mapping, NatCfg, SimDhtStore, SimNetFactory, World};
use hp_platform::{DefaultLanInterfaces, InMemoryVault, NoAuth};
use hp_session::{Device, Known};
use hp_store::sql::params;
use hp_store::Store;

struct App {
    tx: CommandSender,
    rx: EventReceiver,
    log: Vec<Event>,
    /// When each event of `log` arrived (the S1 gaps compare arrivals, not when a test looked).
    at: Vec<Instant>,
    dir: PathBuf,
    world: World,
    store: SimDhtStore,
    host: HostId,
    relay: bool,
    seed: u64,
    name: String,
    keep: bool,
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
    fn start(name: &str, world: &World, store: &SimDhtStore, host: HostId, relay: bool, seed: u64) -> Self {
        Self::open(name, world, store, host, relay, seed, dir_of(name))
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
        let mut a = Self::open(&s.name, &s.world, &s.store, s.host, s.relay, s.seed, s.dir.clone());
        a.wait(30, "started again", |e| matches!(e, Event::Started { has_account: true, .. }).then_some(()));
        a
    }

    #[allow(clippy::too_many_arguments)]
    fn open(name: &str, world: &World, store: &SimDhtStore, host: HostId, relay: bool, seed: u64, dir: PathBuf) -> Self {
        let mut cfg = Config::new(dir.clone());
        cfg.discovery = false;
        cfg.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
        cfg.label = name.to_string();
        cfg.lan = Some(Vec::new());
        cfg.rotation = Duration::from_secs(3600);
        cfg.internet = Some(InternetConfig { relay, pow_bits: Some(4), ..Default::default() });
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
        Self { tx, rx, log: Vec::new(), at: Vec::new(), dir, world: world.clone(), store: store.clone(), host, relay, seed, name: name.to_string(), keep: false }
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
            if let Some(e) = self.rx.recv_timeout(Duration::from_millis(20)) {
                let now = Instant::now();
                let hit = f(&e);
                self.log.push(e);
                self.at.push(now);
                if let Some(t) = hit {
                    return Some((t, now));
                }
            }
        }
        None
    }

    /// Forgets the logged events that `f` accepts.
    fn forget(&mut self, f: impl Fn(&Event) -> bool) {
        let keep: Vec<bool> = self.log.iter().map(|e| !f(e)).collect();
        let mut k = keep.iter();
        self.log.retain(|_| *k.next().unwrap_or(&true));
        let mut k = keep.iter();
        self.at.retain(|_| *k.next().unwrap_or(&true));
    }

    /// Takes every event that arrived so far into the log.
    fn drain(&mut self) {
        while let Some(e) = self.rx.recv_timeout(Duration::from_millis(10)) {
            self.log.push(e);
            self.at.push(Instant::now());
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

/// Two hosts behind one NAT (one home network): the own devices.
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
// Relay R, own devices E and N, contacts of E

/// Relay R, own devices E and N behind one home NAT (not LAN peers), and E's contacts, each behind its own NAT, N linked offline with every
/// contact stopped. `at_e[i]` is contact `i`'s conversation on E (and on N), `at_c[i]` E's on it.
struct Family {
    r: App,
    e: App,
    n: App,
    cs: Vec<App>,
    at_e: Vec<ConvId>,
    at_c: Vec<ConvId>,
}

fn family(tag: &str, seed: u64, names: &[&str]) -> Family {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 220), None);
    let (he, hn) = home(&world, Ipv4Addr::new(192, 0, 2, 61));
    let mut r = App::start(&format!("{tag}-r"), &world, &store, hr, true, seed);
    let mut e = App::start(&format!("{tag}-e"), &world, &store, he, false, seed + 1);
    r.account("R");
    e.account("A");
    let (mut at_e, mut at_c, mut stopped) = (Vec::new(), Vec::new(), Vec::new());
    for (i, name) in names.iter().enumerate() {
        let h = behind(&world, Ipv4Addr::new(192, 0, 2, 62 + i as u8));
        let mut c = App::start(&format!("{tag}-c{i}"), &world, &store, h, false, seed + 2 + i as u64);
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
        stopped.push(c.stop());
    }
    let se = e.stop();
    let n_seed = seed + 9;
    let n_dir = link_offline(&se, &format!("{tag}-n"), n_seed, &stopped.iter().collect::<Vec<_>>());
    let e = App::reopen(se);
    let cs = stopped.into_iter().map(App::reopen).collect();
    let mut n = App::open(&format!("{tag}-n"), &world, &store, hn, false, n_seed, n_dir);
    n.wait(30, "N started", |e| matches!(e, Event::Started { has_account: true, .. }).then_some(()));
    Family { r, e, n, cs, at_e, at_c }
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

/// What tells two address key sets apart (never printed): the versions, then the keys.
fn aks_print(set: &hp_wire::identity::AddressKeySet) -> (u64, u64, Vec<u8>) {
    let mut k = set.tag_key.expose_secret().to_vec();
    k.extend_from_slice(set.addr_key.expose_secret());
    for m in &set.mbox_keys {
        k.extend_from_slice(m.expose_secret());
    }
    (set.manifest_version, set.aks_version, k)
}

fn own_aks_print(s: &Store) -> (u64, u64, Vec<u8>) {
    let a = Account::load(s).unwrap();
    aks_print(&account::own_aks(s, &a).unwrap())
}

/// The invite `id`'s state and its prekey count.
fn invite_state(s: &Store, id: i64) -> Option<(i64, i64)> {
    let st = s.conn().query_row("SELECT state FROM invite WHERE invite_id = ?1", [id], |r| r.get(0)).ok()?;
    let pk = s.conn().query_row("SELECT COUNT(*) FROM invite_prekey WHERE invite_id = ?1", [id], |r| r.get(0)).unwrap_or(0);
    Some((st, pk))
}

fn invite(a: &mut App, reusable: bool) -> i64 {
    a.forget(|e| matches!(e, Event::InviteCreated { .. }));
    a.tx.send(Command::CreateInvite { reusable });
    a.wait(30, "invite", |e| if let Event::InviteCreated { id, .. } = e { Some(*id) } else { None })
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
// R1, R2

/// M5a §9.1 **R1** and **R2** in one world: revoke N from E. Every online contact drops N's
/// sessions within 60 s ⚑ and N reads nothing the contacts send after that (its trial decryption
/// finds nothing new). Then (R2) E's address key set and mailbox keys are new and reach the
/// contacts, and every invite open before is revoked with its prekeys gone (Q4: the app makes new
/// links, `replaced_links`; the `hp-identity` part is `tests/revoke.rs`).
#[test]
fn r1_r2_revoking_n_from_e_cuts_n_off_and_renews_the_keys() {
    const TARGET: f64 = 60.0;
    let _h = heavy();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let mut f = family("r1", 80, &["B", "C"]);
    let single = invite(&mut f.e, false);
    let reusable = invite(&mut f.e, true);
    let own = f.e.account_id();
    let n_dev = f.n.device_id();
    let mut m = Misses::default();
    let (at_e, at_n) = contacts_write(&mut f, "before", 120);
    assert!(at_e, "R1 setup: the contacts reach E");
    m.check(at_n, "R1 baseline: N reads the contacts' messages before the revocation");
    let before = f.e.peek(|s| own_aks_print(s));
    let live0: Vec<i64> = f.cs.iter().map(|c| c.peek(|s| live_sessions(s, &own, &n_dev))).collect();
    eprintln!("[r1] live sessions with N at the contacts before: {live0:?}");

    // R1: revoke N from E
    let t0 = Instant::now();
    let r = revoke(&mut f.e, n_dev);
    eprintln!("[r1] E revokes N: {r:?} after {} s", secs(t0.elapsed()));
    if r.is_err() {
        m.check(false, format!("R1: E revokes N: {r:?}"));
        drop((f.r, f.n, f.cs));
        m.assert_none("R1/R2");
        return;
    }
    let mut dropped = Vec::new();
    for c in &mut f.cs {
        dropped.push(c.until_store(TARGET as u64 + 30, |s| (live_sessions(s, &own, &n_dev) == 0).then_some(())).map(|_| secs(t0.elapsed())));
    }
    eprintln!("[r1] N's sessions dropped at the contacts after {dropped:?} s (target {TARGET} s)");
    for (i, d) in dropped.iter().enumerate() {
        m.check(d.is_some_and(|t| t <= TARGET), format!("R1: contact {i} drops N's sessions within {TARGET} s: {d:?} s"));
    }
    f.n.forget(|_| true);
    let (at_e, at_n) = contacts_write(&mut f, "after", 30);
    m.check(at_e, "R1: the contacts still reach E after the revocation");
    m.check(!at_n, "R1: N reads nothing the contacts send after the revocation");
    let n_any = f.n.log.iter().filter(|e| matches!(e, Event::MessageReceived { .. })).count();
    m.check(n_any == 0, format!("R1: N's trial decryption finds nothing new: {n_any} message(s)"));
    f.e.tx.send(Command::SendText { conv: f.at_e[0], text: "E after".into(), reply_to: None, preview: None });
    m.check(got(&mut f.cs[0], 120, "E after"), "R1: E still reaches its contacts on the new keys");

    // R2
    let after = f.e.peek(|s| own_aks_print(s));
    m.check(after.0 > before.0, format!("R2: the own address key set names the revoking manifest: {} -> {}", before.0, after.0));
    m.check(after.2 != before.2, "R2: the address keys (tag, address, mailbox) are new");
    let mbox = f.e.peek(|s| account::own_aks(s, &Account::load(s).unwrap()).unwrap().mbox_keys.len());
    eprintln!("[r2] own set: manifest version {} -> {}, aks version {} -> {}, {mbox} mailbox key(s)", before.0, after.0, before.1, after.1);
    for (i, c) in f.cs.iter_mut().enumerate() {
        let want = after.clone();
        let seen = c.until_store(TARGET as u64, |s| account::current_aks(s, &own).ok().flatten().filter(|set| aks_print(set) == want).map(|_| ())).is_some();
        m.check(seen, format!("R2: contact {i} holds E's new address key set"));
    }
    let (s1, s2) = f.e.peek(|s| (invite_state(s, single), invite_state(s, reusable)));
    eprintln!("[r2] invites after (state, prekeys): single-use {s1:?}, reusable {s2:?}");
    m.check(s1.is_some_and(|(st, _)| st == 4), format!("R2: the single-use invite is revoked: {s1:?}"));
    m.check(s2.is_some_and(|(st, pk)| st == 4 && pk == 0), format!("R2: the reusable invite's prekeys are gone (revoked; the app makes a new link): {s2:?}"));
    drop((f.r, f.n, f.cs));
    m.assert_none("R1/R2");
}
