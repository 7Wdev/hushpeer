//! M5a step 8, the device link in the simulator (spec §9.1 L1–L8, §9.3 D1–D2): timing tables,
//! ignored by default, run with `--ignored --nocapture`.
//!
//! **What the profiles touch.** The device link is LAN-only by design (§2.2: N dials E's local
//! hints; §2.7: history never goes through a relay, an anchor or the internet), so it runs on the
//! link managers' loopback sockets, outside hp-netsim's `World`. The network profiles shape the
//! contact's path: wide-area paths (`PathModel::internet`), with Alice's phones (E and N) on
//! `wifi`, `lte` or `lte-weak` access and Bob on Wi-Fi.
//! The link and the history copy are shaped by the CPU profile: the budget phone of
//! `latency_table.py` and `app.rs` (`SimCpu 4, 6.4, 10.1, 32`: each engine iteration is stretched
//! by its slowdown). Orch approved this reading on 2026-12-17.
//!
//! **History.** E's store is filled between two starts of its engine (the same seeded vault
//! opens it again), so a large history needs no traffic.
//!
//! Environment: `DL_RUNS` (runs per cell, default 3), `DL_MSGS` (default 10 000), `DL_BODY`
//! (bytes of text per message, default 2 000).

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hp_crypto::test_rng::TestRng;
use hp_netsim::{Access, HostId, PathModel, SimDhtStore, SimNetFactory, World};
use hp_node::api::{Command, ConvId, Event};
use hp_node::power::{SimulatedPower, SystemClock};
use hp_node::{start, CommandSender, Config, EventReceiver, InternetConfig, Platform, SimCpu};
use hp_platform::{DefaultLanInterfaces, InMemoryVault, NoAuth};
use hp_store::sql::params;
use hp_store::Store;
use hp_wire::session::{ctype, ContentObject};

/// The budget phone of `latency_table.py` (`HP_SIM_OLD_PHONE=4,6.4,10.1,32`).
const BUDGET: SimCpu = SimCpu { mint_threads: 4, slowdown: 6.4, mint_slowdown: 10.1, gpu_mint_rate: 32e6 };

fn env(k: &str, d: usize) -> usize {
    std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d)
}

/// No LAN identity changes within a test.
const SLOW_ROTATION: Duration = Duration::from_secs(3600);

struct App {
    tx: CommandSender,
    rx: EventReceiver,
    log: Vec<Event>,
    name: String,
    dir: PathBuf,
    seed: u64,
}

/// The vault every start of `seed`'s engine uses, so its store opens again (relink's trick).
fn vault(seed: u64) -> InMemoryVault {
    InMemoryVault::new(&mut TestRng::seeded(seed))
}

#[allow(clippy::too_many_arguments)]
fn open(name: &str, world: &World, store: &SimDhtStore, host: HostId, seed: u64, dir: &Path, cpu: Option<SimCpu>, rotation: Duration) -> App {
    let mut cfg = Config::new(dir.to_path_buf());
    cfg.discovery = false;
    cfg.bind = std::net::IpAddr::V4(Ipv4Addr::LOCALHOST);
    cfg.label = name.to_string();
    cfg.lan = Some(Vec::new());
    cfg.rotation = rotation;
    cfg.internet = Some(InternetConfig { relay: false, pow_bits: Some(4), ..Default::default() });
    if let Some(c) = cpu {
        cfg.mobile = true;
        cfg.sim_cpu = Some(c);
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
    App { tx, rx, log: Vec::new(), name: name.to_string(), dir: dir.to_path_buf(), seed }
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
            if let Some(e) = self.rx.recv_timeout(Duration::from_millis(20)) {
                let hit = f(&e);
                self.log.push(e);
                if let Some(t) = hit {
                    return t;
                }
            }
        }
        let tail: Vec<String> = self.log.iter().rev().filter(|e| !matches!(e, Event::NetStage { .. })).take(12).map(|e| format!("{e:?}")).collect();
        panic!("[{}] timeout waiting for {what}; last events: {tail:#?}", self.name);
    }

    fn account(&mut self, display_name: &str) {
        self.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
        self.tx.send(Command::CreateAccount { display_name: display_name.into() });
        self.wait(60, "account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }

    /// Stops the engine and keeps the store.
    fn stop(mut self) -> (PathBuf, u64) {
        self.tx.send(Command::Shutdown);
        self.wait(30, "stopped", |e| matches!(e, Event::Stopped).then_some(()));
        (self.dir.clone(), self.seed)
    }
}

fn store_of(dir: &Path, seed: u64) -> Store {
    Store::open(dir, &mut vault(seed), &mut NoAuth).expect("the store opens again")
}

fn conv_id(peer: &[u8; 32]) -> [u8; 16] {
    let h = hp_crypto::hash(peer);
    let mut c = [0u8; 16];
    c.copy_from_slice(&h[..16]);
    c
}

/// Fills E's store: `convs` conversations (the first with its real contact, the others with
/// made-up contacts), `msgs` messages in all, round-robin, newest last, each a text of `body`
/// bytes whose parent is the conversation's previous message. Returns the bytes of the bodies.
fn fill(dir: &Path, seed: u64, convs: usize, msgs: usize, body: usize) -> usize {
    let mut s = store_of(dir, seed);
    let real: Vec<u8> = s.conn().query_row("SELECT account_id FROM contact LIMIT 1", [], |r| r.get(0)).expect("E has its contact");
    let mut peers: Vec<[u8; 32]> = vec![real.as_slice().try_into().unwrap()];
    for i in 1..convs {
        let mut p = [0u8; 32];
        p[0] = 0xF0;
        p[1] = i as u8;
        peers.push(p);
    }
    let t0: i64 = 1_700_000_000_000;
    let mut total = 0;
    s.transaction(|tx, _| {
        for (i, p) in peers.iter().enumerate() {
            if i > 0 {
                tx.execute("INSERT INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, ?2, ?2, 1)", params![&p[..], format!("Contact {i}")])?;
            }
            tx.execute("INSERT OR IGNORE INTO conversation (conv_id, kind, peer_account_id) VALUES (?1, 1, ?2)", params![&conv_id(p)[..], &p[..]])?;
        }
        let mut last: Vec<Option<[u8; 8]>> = vec![None; peers.len()];
        for k in 0..msgs {
            let c = k % peers.len();
            let id = (k as u64 + 1).to_be_bytes();
            let mut text = format!("message {k} ").into_bytes();
            text.resize(body.max(16), b'.');
            let sent = t0 + k as i64 * 10;
            let parents: Vec<[u8; 8]> = last[c].into_iter().collect();
            let b = ContentObject { ctype: ctype::TEXT, sent_ms: sent as u64, parents: parents.clone(), payload: text }.encode().unwrap();
            total += b.len();
            tx.execute(
                "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state, delivery, graph_pos) VALUES (?1, ?2, ?3, ?4, ?5, ?5, 1, ?6, 1, 2, ?7)",
                params![&conv_id(&peers[c])[..], &id[..], &peers[c][..], &[7u8; 16][..], sent, b, (k / peers.len()) as i64],
            )?;
            for q in parents {
                tx.execute("INSERT INTO message_parent (conv_id, message_id, parent_id) VALUES (?1, ?2, ?3)", params![&conv_id(&peers[c])[..], &id[..], &q[..]])?;
            }
            last[c] = Some(id);
        }
        Ok(())
    })
    .unwrap();
    total
}

/// The rows of every conversation with a contact (what the history copy takes; the own
/// conversation, with the own devices' sync traffic, is not history): (conversation, id, body),
/// sorted.
fn history(dir: &Path, seed: u64) -> Vec<(Vec<u8>, Vec<u8>, Vec<u8>)> {
    let s = store_of(dir, seed);
    let mut st = s
        .conn()
        .prepare("SELECT conv_id, message_id, body FROM message WHERE conv_id IN (SELECT conv_id FROM conversation WHERE peer_account_id IN (SELECT account_id FROM contact)) ORDER BY conv_id, message_id")
        .unwrap();
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|x| x.unwrap()).collect()
}

/// One world: Alice (E) and Bob on the simulated internet under `paths`, contacts.
struct Setup {
    world: World,
    dht: SimDhtStore,
    _rt: tokio::runtime::Runtime,
    /// E, and its host (it starts again on it after a fill).
    a: Option<App>,
    ha: HostId,
    access: Option<Access>,
    /// E's history right after the fill, before any link: what the copy exports (its snapshot
    /// is taken at the commit point, and nothing else happens before it).
    expected: Vec<(Vec<u8>, Vec<u8>, Vec<u8>)>,
    b: App,
    conv_b: ConvId,
    tag: String,
    /// Of Alice's devices.
    rotation: Duration,
}

fn setup(tag: &str, access: Option<Access>, cpu_e: Option<SimCpu>, seed: u64) -> Setup {
    setup_rotating(tag, access, cpu_e, seed, SLOW_ROTATION)
}

/// Alice's devices change their LAN identity every `rotation`.
fn setup_rotating(tag: &str, access: Option<Access>, cpu_e: Option<SimCpu>, seed: u64, rotation: Duration) -> Setup {
    let world = World::new();
    world.set_paths(Some(PathModel::internet(seed)));
    let dht = SimDhtStore::new(&world);
    let ha = world.add_host(Ipv4Addr::new(203, 0, 113, 31), None);
    let hb = world.add_host(Ipv4Addr::new(203, 0, 113, 32), None);
    world.set_access(ha, access);
    world.set_access(hb, Some(Access::wifi()));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let d = |n: &str| std::env::temp_dir().join(format!("hp-netsim-dl-{tag}-{n}-{}", std::process::id()));
    for n in ["a", "b", "n"] {
        let _ = std::fs::remove_dir_all(d(n));
    }
    let mut a = open(&format!("{tag}-a"), &world, &dht, ha, seed, &d("a"), cpu_e, rotation);
    let mut b = open(&format!("{tag}-b"), &world, &dht, hb, seed + 1, &d("b"), None, SLOW_ROTATION);
    a.account("Alice");
    b.account("Bob");
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link });
    let conv_b = b.wait(180, "contact at Bob", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    a.wait(180, "contact at Alice", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    drop(_g);
    Setup { world, dht, _rt: rt, a: Some(a), ha, access, expected: Vec::new(), b, conv_b, tag: tag.to_string(), rotation }
}

impl Setup {
    fn dir(&self, n: &str) -> PathBuf {
        std::env::temp_dir().join(format!("hp-netsim-dl-{}-{n}-{}", self.tag, std::process::id()))
    }

    fn a(&mut self) -> &mut App {
        self.a.as_mut().expect("E runs")
    }

    /// E's history, filled between two starts of its engine.
    fn fill_e(&mut self, convs: usize, msgs: usize, body: usize, cpu_e: Option<SimCpu>) -> usize {
        let _g = self._rt.enter();
        let (dir, seed) = self.a.take().expect("E runs").stop();
        let bytes = fill(&dir, seed, convs, msgs, body);
        self.expected = history(&dir, seed);
        let mut a = open(&format!("{}-a", self.tag), &self.world, &self.dht, self.ha, seed, &dir, cpu_e, self.rotation);
        a.wait(30, "E again", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
        self.a = Some(a);
        bytes
    }

    /// The new device joins by code. Returns N, the time from both confirmations to N's
    /// `LinkDone`, and that to its `HistoryCopied` (or `None` when `drop_mid` cuts the link
    /// first and the copy resumes; then the time to the end of the resumed copy).
    fn join(&mut self, cpu_n: Option<SimCpu>, history: bool, drop_mid: bool) -> (App, Duration, Duration) {
        let (mut n, _, t) = self.join_to_the_answer(cpu_n, history);
        n.wait(300, "N linked", |e| matches!(e, Event::LinkDone { device: None }).then_some(()));
        let linked = t.elapsed();
        if drop_mid {
            n.tx.send(Command::DropDevlinkLink);
        }
        n.wait(1_200, "history copied", |e| matches!(e, Event::HistoryCopied { complete: true, .. }).then_some(()));
        let copied = t.elapsed();
        assert!(!n.log.iter().any(|e| matches!(e, Event::LinkFailed { .. } | Event::HistoryCopied { complete: false, .. })), "{:?}", n.log.iter().filter(|e| !matches!(e, Event::NetStage { .. })).collect::<Vec<_>>());
        (n, linked, copied)
    }

    /// The new device up to its user's yes: E reaches its commit point next. Returns N, its host
    /// and the time of the yes.
    fn join_to_the_answer(&mut self, cpu_n: Option<SimCpu>, history: bool) -> (App, HostId, Instant) {
        let _g = self._rt.enter();
        let host = self.world.add_host(Ipv4Addr::new(203, 0, 113, 33), None);
        self.world.set_access(host, self.access);
        let seed_n = self.a().seed + 7;
        let mut n = open(&format!("{}-n", self.tag), &self.world, &self.dht, host, seed_n, &self.dir("n"), cpu_n, self.rotation);
        n.wait(30, "N started", |e| matches!(e, Event::Started { has_account: false, .. }).then_some(()));
        self.a().tx.send(Command::LinkDevice);
        let code = self.a().wait(30, "code", |e| if let Event::LinkCode { code } = e { Some(code.clone()) } else { None });
        n.tx.send(Command::JoinWithCode { code, label: "phone".into() });
        let digits = n.wait(60, "digits", |e| if let Event::LinkDigits { digits } = e { Some(*digits) } else { None });
        self.a().tx.send(Command::ConfirmLink { digits, copy_history: history, auth: hp_node::api::Secret::new("any".into()) });
        n.wait(60, "account offered", |e| matches!(e, Event::LinkAccount { .. }).then_some(()));
        let t = Instant::now();
        n.tx.send(Command::ConfirmJoin { accept: true });
        (n, host, t)
    }

    /// An app of this setup started again on its store.
    fn again(&self, name: &str, host: HostId, (dir, seed): (PathBuf, u64), cpu: Option<SimCpu>) -> App {
        let _g = self._rt.enter();
        let mut a = open(&format!("{}-{name}", self.tag), &self.world, &self.dht, host, seed, &dir, cpu, self.rotation);
        a.wait(30, "the account again", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
        a
    }

    fn done(self) {
        let dirs: Vec<PathBuf> = ["a", "b", "n", "tmp"].iter().map(|n| self.dir(n)).collect();
        if let Some(a) = self.a {
            let _ = a.stop();
        }
        let _ = self.b.stop();
        for d in dirs {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

fn pct(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(f64::total_cmp);
    v[((v.len() as f64 - 1.0) * p).round() as usize]
}

/// D1 in the simulator: from both confirmations to `LinkDone` on N, no history, one contact.
#[test]
#[ignore]
fn link_time_table() {
    let runs = env("DL_RUNS", 3);
    println!("| contact path | CPU (E and N) | runs | link p50 | link max |");
    println!("|---|---|---|---|---|");
    for pname in ["wifi", "lte", "lte-weak"] {
        let access = Access::named(pname);
        for (cname, cpu) in [("desktop", None), ("budget phone", Some(BUDGET))] {
            let mut t = Vec::new();
            for r in 0..runs {
                let mut s = setup(&format!("lt{}{}{r}", pname.len(), cname.len()), access, cpu, 3_000 + r as u64 * 10);
                let (n, linked, _) = s.join(cpu, false, false);
                t.push(linked.as_secs_f64());
                let _ = n.stop();
                s.done();
            }
            let max = t.iter().copied().fold(0.0, f64::max);
            println!("| {pname} | {cname} | {runs} | {:.2} s | {max:.2} s |", pct(&mut t, 0.5));
        }
    }
}

/// D2 in the simulator: the history copy's throughput, `DL_MSGS` messages of `DL_BODY` bytes in
/// 20 conversations, at both CPU profiles.
#[test]
#[ignore]
fn history_throughput_table() {
    let (msgs, body) = (env("DL_MSGS", 10_000), env("DL_BODY", 2_000));
    println!("| CPU (E and N) | messages | MB of bodies | until linked | until copied | MB/s | messages/s |");
    println!("|---|---|---|---|---|---|---|");
    for (cname, cpu) in [("desktop", None), ("budget phone", Some(BUDGET))] {
        let mut s = setup(&format!("ht{}", cname.len()), Access::named("lte"), cpu, 4_000);
        let bytes = s.fill_e(20, msgs, body, cpu);
        let (n, linked, copied) = s.join(cpu, true, false);
        let mb = bytes as f64 / 1e6;
        let secs = copied.as_secs_f64();
        println!("| {cname} | {msgs} | {mb:.1} | {:.2} s | {secs:.2} s | {:.1} | {:.0} |", linked.as_secs_f64(), mb / secs, msgs as f64 / secs);
        let _ = n.stop();
        s.done();
    }
}

/// L2: 20 conversations, 10 000 messages; N ends with the same messages, bodies and edges as E,
/// row for row.
#[test]
#[ignore]
fn l2_the_new_device_holds_the_same_history() {
    let mut s = setup("l2", Access::named("lte"), None, 5_000);
    s.fill_e(20, 10_000, 200, None);
    let (n, _, copied) = s.join(None, true, false);
    let (ndir, nseed) = n.stop();
    // E's history as the copy exported it (at the commit point; E's own identity objects to its
    // contacts at that point, the manifest and prekey records of the publish, come after it)
    let e = std::mem::take(&mut s.expected);
    let got = history(&ndir, nseed);
    println!("L2: E exported {} rows in its 20 conversations, N holds {}; copied in {:.2} s", e.len(), got.len(), copied.as_secs_f64());
    assert!(e.len() >= 10_000, "E's rows: {}", e.len());
    // every row of E's is on N, identical; N may hold live rows of its own besides
    let on_n: std::collections::BTreeSet<&(Vec<u8>, Vec<u8>, Vec<u8>)> = got.iter().collect();
    let missing: Vec<_> = e.iter().filter(|r| !on_n.contains(r)).collect();
    let mut kinds: std::collections::BTreeMap<String, usize> = Default::default();
    for (_, _, b) in &missing {
        let k = match ContentObject::decode(b) {
            Ok(o) => format!("ctype {:#04x}", o.ctype),
            Err(_) => "does not decode".into(),
        };
        *kinds.entry(k).or_default() += 1;
    }
    assert!(missing.is_empty(), "{} of E's rows are not on N as they are on E: {kinds:?}", missing.len());
    s.done();
    let _ = std::fs::remove_dir_all(ndir);
}

/// L5 in the simulator: the link drops right after N is linked; N re-dials, resumes, and the copy
/// is complete with each message once.
#[test]
#[ignore]
fn resume_after_a_drop_table() {
    let (msgs, body) = (env("DL_MSGS", 10_000), env("DL_BODY", 2_000));
    println!("| CPU (E and N) | messages | until copied, with a drop | each message once |");
    println!("|---|---|---|---|");
    for (cname, cpu) in [("desktop", None), ("budget phone", Some(BUDGET))] {
        let mut s = setup(&format!("rs{}", cname.len()), Access::named("lte"), cpu, 6_000);
        s.fill_e(20, msgs, body, cpu);
        let (n, _, copied) = s.join(cpu, true, true);
        let (ndir, nseed) = n.stop();
        let got = history(&ndir, nseed);
        let mut ids: Vec<&Vec<u8>> = got.iter().map(|r| &r.1).collect();
        ids.dedup();
        let once = got.len() >= msgs && ids.len() == got.len();
        println!("| {cname} | {msgs} | {:.2} s | {} ({} rows) |", copied.as_secs_f64(), if once { "yes" } else { "NO" }, got.len());
        assert!(once);
        s.done();
        let _ = std::fs::remove_dir_all(ndir);
    }
}

/// L5 over a restart (the Stand-in's phone, issue #1, 8005764887; orch, 8005789664): an app is ended
/// in the middle of the copy, on either device or on both, and started again. The new device finds
/// the old one again, with no discovery on, and the copy ends whole, each message once.
#[test]
fn a_copy_goes_on_after_the_app_was_ended() {
    let cpu = Some(BUDGET);
    let msgs = 10_000;
    for (tag, end_a, end_n) in [("ka", true, false), ("kn", false, true), ("kb", true, true)] {
        let mut s = setup(tag, Access::named("lte"), cpu, 7_700);
        s.fill_e(20, msgs, 2_000, cpu);
        let (mut n, hn, _) = s.join_to_the_answer(cpu, true);
        n.wait(300, "N linked", |e| matches!(e, Event::LinkDone { device: None }).then_some(()));
        std::thread::sleep(Duration::from_secs(3));
        let gone_a = end_a.then(|| s.a.take().expect("E runs").stop());
        let gone_n = end_n.then(|| {
            let o = std::mem::replace(&mut n, open("none", &s.world, &s.dht, hn, 1, &s.dir("tmp"), None, SLOW_ROTATION)).stop();
            let had = history(&o.0, o.1).len();
            assert!(had > 0 && had < msgs, "{tag}: control: in the middle of the copy ({had})");
            o
        });
        if let Some(o) = gone_a {
            let a = s.again("a", s.ha, o, cpu);
            s.a = Some(a);
        }
        if let Some(o) = gone_n {
            let _ = std::mem::replace(&mut n, s.again("n", hn, o, cpu)).stop();
        }
        let t = Instant::now();
        n.wait(300, "history copied", |e| matches!(e, Event::HistoryCopied { complete: true, .. }).then_some(()));
        println!("{tag}: copied {:.1} s after the start", t.elapsed().as_secs_f64());
        assert!(!n.log.iter().any(|e| matches!(e, Event::HistoryCopied { complete: false, .. })));
        let (ndir, nseed) = n.stop();
        let got = history(&ndir, nseed);
        assert!(s.expected.iter().all(|m| got.binary_search(m).is_ok()), "{tag}: every message as E has it ({} of {})", got.len(), s.expected.len());
        let left: i64 = store_of(&ndir, nseed).conn().query_row("SELECT count(*) FROM history_in", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0, "{tag}");
        s.done();
        let _ = std::fs::remove_dir_all(ndir);
    }
}

/// L1 over internet paths (one contact, `lte` phones): after the link, Bob's next message reaches
/// both of Alice's devices (6b's rule A, and the hold of N's early set-up).
#[test]
fn l1_the_contacts_next_message_reaches_the_new_device() {
    let mut s = setup("l1", Access::named("lte"), None, 7_000);
    let (mut n, _, _) = s.join(None, false, false);
    let t = Instant::now();
    s.b.tx.send(Command::SendText { conv: s.conv_b, text: "after the link".into(), reply_to: None, preview: None });
    s.a().wait(120, "E receives", |e| if let Event::MessageReceived { item, .. } = e { (item.text == "after the link").then_some(()) } else { None });
    n.wait(180, "N receives", |e| if let Event::MessageReceived { item, .. } = e { (item.text == "after the link").then_some(()) } else { None });
    println!("L1: Bob's message on N after {:.2} s", t.elapsed().as_secs_f64());
    let _ = n.stop();
    s.done();
}

/// A long history copy while the LAN identities of both devices would change every two seconds:
/// a change closes the copy's link after 5 s, and the code's hints then name an endpoint that is
/// gone, so the copy could not resume. Both hold theirs until the copy ends.
#[test]
fn a_long_copy_outlasts_the_lan_identities() {
    let cpu = Some(BUDGET);
    let msgs = 10_000;
    let mut s = setup_rotating("rot", Access::named("lte"), cpu, 7_500, Duration::from_secs(2));
    s.fill_e(20, msgs, 2_000, cpu);
    let (n, linked, copied) = s.join(cpu, true, false);
    let took = copied - linked;
    println!("copied in {:.1} s", took.as_secs_f64());
    assert!(took > Duration::from_secs(8), "control: longer than a change and the old link's 5 s: {took:?}");
    let (ndir, nseed) = n.stop();
    assert!(history(&ndir, nseed).len() >= msgs);
    s.done();
    let _ = std::fs::remove_dir_all(ndir);
}

/// The texts an app shows in `conv`, in its order.
fn texts(a: &mut App, conv: ConvId) -> Vec<String> {
    a.log.retain(|e| !matches!(e, Event::Messages { .. }));
    a.tx.send(Command::LoadMessages { conv, limit: 200 });
    a.wait(60, "messages", |e| if let Event::Messages { items, .. } = e { Some(items.iter().map(|m| m.text.clone()).collect()) } else { None })
}

fn say(a: &App, conv: ConvId, text: String) {
    a.tx.send(Command::SendText { conv, text, reply_to: None, preview: None });
}

/// Waits until `a` shows every text of `want` in `conv`.
fn shows(a: &mut App, conv: ConvId, want: &[String], secs: u64, what: &str) -> Vec<String> {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        let got = texts(a, conv);
        let missing: Vec<&String> = want.iter().filter(|t| !got.contains(t)).collect();
        if missing.is_empty() {
            return got;
        }
        assert!(Instant::now() < end, "{what}: {} of {} never came: {missing:?}", missing.len(), want.len());
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// The stand-in's probe (issue #1, 7945506131): both users write from the moment E lists the new
/// device, 30 messages each, one every 200 ms. E has no session with N yet, nor has Bob; those
/// sends were dropped for N (`NoSession`), 12 of E's 30. They wait for the session now.
#[test]
fn what_is_written_right_after_the_commit_point_reaches_the_new_device() {
    for (k, history) in [(0u64, false), (1, true)] {
        let cpu = Some(BUDGET);
        let mut s = setup(&format!("aw{k}"), Access::named("lte"), cpu, 8_000 + k * 100);
        let conv_a = s.a().wait(30, "conv", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
        let (mut n, _, _) = s.join_to_the_answer(cpu, history);
        s.a().wait(60, "device added", |e| matches!(e, Event::DeviceAdded { .. }).then_some(()));
        for i in 0..30 {
            say(s.a(), conv_a, format!("e{i}"));
            say(&s.b, s.conv_b, format!("b{i}"));
            std::thread::sleep(Duration::from_millis(200));
        }
        n.wait(300, "N linked", |e| matches!(e, Event::LinkDone { device: None }).then_some(()));
        let want: Vec<String> = (0..30).flat_map(|i| [format!("e{i}"), format!("b{i}")]).collect();
        let t = Instant::now();
        let got = shows(&mut n, conv_a, &want, 180, &format!("history {history}"));
        println!("history {history}: all {} on N {:.1} s after it was linked and they were written", want.len(), t.elapsed().as_secs_f64());
        for w in &want {
            assert_eq!(got.iter().filter(|t| *t == w).count(), 1, "history {history}: {w} once");
        }
        let _ = n.stop();
        s.done();
    }
}

/// N stops as soon as its account is there, before its session set-ups have reached E, and E's
/// user writes while it is off. After N's next start everything comes.
#[test]
fn what_is_written_while_the_new_device_is_off_right_after_its_link_reaches_it() {
    let mut s = setup("ao", Access::named("lte"), None, 8_300);
    let conv_a = s.a().wait(30, "conv", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    let (mut n, host, _) = s.join_to_the_answer(None, false);
    s.a().wait(60, "device added", |e| matches!(e, Event::DeviceAdded { .. }).then_some(()));
    say(s.a(), conv_a, "at once".into());
    n.wait(60, "N's account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    let at = n.stop();
    for i in 0..5 {
        say(s.a(), conv_a, format!("off{i}"));
    }
    std::thread::sleep(Duration::from_secs(5));
    let mut n = s.again("n", host, at, None);
    let want: Vec<String> = std::iter::once("at once".to_string()).chain((0..5).map(|i| format!("off{i}"))).collect();
    shows(&mut n, conv_a, &want, 180, "N after its restart");
    let _ = n.stop();
    s.done();
}

/// E stops while its messages still wait for a session with N: they are in its store, and go
/// after its next start. A message edited or deleted meanwhile does not go: N shows its edit in
/// its place, and nothing of the deleted one.
#[test]
fn what_waits_for_the_new_device_outlasts_a_restart_of_the_old_one() {
    let mut s = setup("ae", Access::named("lte"), Some(BUDGET), 8_400);
    let conv_a = s.a().wait(30, "conv", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    let (mut n, _, _) = s.join_to_the_answer(Some(BUDGET), false);
    s.a().wait(60, "device added", |e| matches!(e, Event::DeviceAdded { .. }).then_some(()));
    for t in ["one", "two", "to edit", "to delete"] {
        say(s.a(), conv_a, t.into());
    }
    let id = |a: &mut App, t: &str| a.wait(30, "the own message", |e| if let Event::MessageChanged { item, .. } = e { (item.text == t).then_some(item.id) } else { None });
    let (edit, delete) = (id(s.a(), "to edit"), id(s.a(), "to delete"));
    s.a().tx.send(Command::Edit { conv: conv_a, target: edit, text: "edited".into() });
    s.a().tx.send(Command::Delete { conv: conv_a, target: delete });
    let want: Vec<String> = ["one", "two", "edited"].map(String::from).to_vec();
    let at = s.a.take().unwrap().stop();
    let (ha, cpu) = (s.ha, Some(BUDGET));
    s.a = Some(s.again("a", ha, at, cpu));
    n.wait(60, "N's account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    shows(&mut n, conv_a, &want, 180, "N after E's restart");
    std::thread::sleep(Duration::from_secs(5));
    let got = texts(&mut n, conv_a);
    assert!(!got.iter().any(|t| t == "to edit" || t == "to delete"), "{got:?}");
    let _ = n.stop();
    s.done();
}
