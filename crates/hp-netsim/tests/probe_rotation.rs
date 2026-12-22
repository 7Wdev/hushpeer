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

fn open(name: &str, world: &World, store: &SimDhtStore, host: HostId, seed: u64, dir: &Path, cpu: Option<SimCpu>) -> App {
    let mut cfg = Config::new(dir.to_path_buf());
    cfg.discovery = false;
    cfg.bind = std::net::IpAddr::V4(Ipv4Addr::LOCALHOST);
    cfg.label = name.to_string();
    cfg.lan = Some(Vec::new());
    let rot = if name.ends_with("-a") { "DL_ROT_E" } else if name.ends_with("-n") { "DL_ROT_N" } else { "DL_ROT_B" };
    cfg.rotation = Duration::from_secs(env(rot, 3600) as u64);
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
}

fn setup(tag: &str, access: Option<Access>, cpu_e: Option<SimCpu>, seed: u64) -> Setup {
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
    let mut a = open(&format!("{tag}-a"), &world, &dht, ha, seed, &d("a"), cpu_e);
    let mut b = open(&format!("{tag}-b"), &world, &dht, hb, seed + 1, &d("b"), None);
    a.account("Alice");
    b.account("Bob");
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link });
    let conv_b = b.wait(180, "contact at Bob", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    a.wait(180, "contact at Alice", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    drop(_g);
    Setup { world, dht, _rt: rt, a: Some(a), ha, access, expected: Vec::new(), b, conv_b, tag: tag.to_string() }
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
        let mut a = open(&format!("{}-a", self.tag), &self.world, &self.dht, self.ha, seed, &dir, cpu_e);
        a.wait(30, "E again", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
        self.a = Some(a);
        bytes
    }

    /// The new device joins by code. Returns N, the time from both confirmations to N's
    /// `LinkDone`, and that to its `HistoryCopied` (or `None` when `drop_mid` cuts the link
    /// first and the copy resumes; then the time to the end of the resumed copy).
    fn join(&mut self, cpu_n: Option<SimCpu>, history: bool, drop_mid: bool) -> (App, Duration, Duration) {
        let _g = self._rt.enter();
        let host = self.world.add_host(Ipv4Addr::new(203, 0, 113, 33), None);
        self.world.set_access(host, self.access);
        let seed_n = self.a().seed + 7;
        let mut n = open(&format!("{}-n", self.tag), &self.world, &self.dht, host, seed_n, &self.dir("n"), cpu_n);
        n.wait(30, "N started", |e| matches!(e, Event::Started { has_account: false, .. }).then_some(()));
        self.a().tx.send(Command::LinkDevice);
        let code = self.a().wait(30, "code", |e| if let Event::LinkCode { code } = e { Some(code.clone()) } else { None });
        n.tx.send(Command::JoinWithCode { code, label: "phone".into() });
        let digits = n.wait(60, "digits", |e| if let Event::LinkDigits { digits } = e { Some(*digits) } else { None });
        self.a().tx.send(Command::ConfirmLink { digits, copy_history: history });
        n.wait(60, "account offered", |e| matches!(e, Event::LinkAccount { .. }).then_some(()));
        let t = Instant::now();
        n.tx.send(Command::ConfirmJoin { accept: true });
        n.wait(300, "N linked", |e| matches!(e, Event::LinkDone { device: None }).then_some(()));
        let linked = t.elapsed();
        if drop_mid {
            n.tx.send(Command::DropDevlinkLink);
        }
        n.wait(500, "history copied", |e| matches!(e, Event::HistoryCopied { .. }).then_some(()));
        let copied = t.elapsed();
        assert!(!n.log.iter().any(|e| matches!(e, Event::LinkFailed { .. } | Event::HistoryCopied { complete: false, .. })), "{:?}", n.log.iter().filter(|e| !matches!(e, Event::NetStage { .. })).collect::<Vec<_>>());
        (n, linked, copied)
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

fn texts(n: &mut App, conv: ConvId) -> Vec<String> {
    n.log.retain(|e| !matches!(e, Event::Messages { .. }));
    n.tx.send(Command::LoadMessages { conv, limit: 50 });
    n.wait(30, "messages", |e| if let Event::Messages { items, .. } = e { Some(items.iter().map(|m| m.text.clone()).collect()) } else { None })
}

/// Probe: the user writes on E right after E's commit point, before N's set-up reached E.
#[test]
#[ignore]
fn probe_own_message_in_the_window() {
    for (k, history) in [(0u64, false), (1, true)] {
        let cpu = Some(BUDGET);
        let mut s = setup(&format!("pw{k}"), Access::named("lte"), cpu, 8_000 + k * 100);
        let conv_a = s.a().wait(30, "conv", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
        let h = s._rt.handle().clone();
        let _g = h.enter();
        let host = s.world.add_host(Ipv4Addr::new(203, 0, 113, 33), None);
        s.world.set_access(host, s.access);
        let mut n = open(&format!("{}-n", s.tag), &s.world, &s.dht, host, 9_000 + k, &s.dir("n"), cpu);
        n.wait(30, "N started", |e| matches!(e, Event::Started { .. }).then_some(()));
        s.a().tx.send(Command::LinkDevice);
        let code = s.a().wait(30, "code", |e| if let Event::LinkCode { code } = e { Some(code.clone()) } else { None });
        n.tx.send(Command::JoinWithCode { code, label: "phone".into() });
        let digits = n.wait(60, "digits", |e| if let Event::LinkDigits { digits } = e { Some(*digits) } else { None });
        s.a().tx.send(Command::ConfirmLink { digits, copy_history: history });
        n.wait(60, "account offered", |e| matches!(e, Event::LinkAccount { .. }).then_some(()));
        n.tx.send(Command::ConfirmJoin { accept: true });
        s.a().wait(60, "device added", |e| matches!(e, Event::DeviceAdded { .. }).then_some(()));
        for i in 0..30 {
            s.a().tx.send(Command::SendText { conv: conv_a, text: format!("w{i}"), reply_to: None, preview: None });
            std::thread::sleep(Duration::from_millis(200));
        }
        n.wait(300, "N linked", |e| matches!(e, Event::LinkDone { device: None }).then_some(()));
        std::thread::sleep(Duration::from_secs(45));
        s.a().tx.send(Command::SendText { conv: conv_a, text: "control".into(), reply_to: None, preview: None });
        std::thread::sleep(Duration::from_secs(20));
        let on_n = texts(&mut n, conv_a);
        let on_e = texts(s.a(), conv_a);
        let lost: Vec<&String> = on_e.iter().filter(|t| !on_n.contains(t)).collect();
        println!("history {history}: E has {}, N has {}, control on N {}, missing on N: {lost:?}", on_e.len(), on_n.len(), on_n.iter().any(|t| t == "control"));
        drop(_g);
        let _ = n.stop();
        s.done();
    }
}

/// Probe: E's LAN identity changes while its code is shown (`code`), or while the user types the
/// digits (`digits`). No history.
#[test]
#[ignore]
fn probe_rotation_before_the_commit() {
    for (k, at) in ["none", "code", "digits"].iter().enumerate() {
        let mut s = setup(&format!("pr{k}"), Access::named("lte"), None, 8_500 + k as u64 * 100);
        // E starts again, so its identity's age is known
        s.fill_e(1, 10, 100, None);
        let t0 = Instant::now();
        let h = s._rt.handle().clone();
        let _g = h.enter();
        let host = s.world.add_host(Ipv4Addr::new(203, 0, 113, 33), None);
        s.world.set_access(host, s.access);
        let mut n = open(&format!("{}-n", s.tag), &s.world, &s.dht, host, 9_500 + k as u64, &s.dir("n"), None);
        n.wait(30, "N started", |e| matches!(e, Event::Started { .. }).then_some(()));
        let rot = Duration::from_secs(env("DL_ROT_E", 3600) as u64);
        let over = |what: &str| {
            if *at == what {
                std::thread::sleep((rot + Duration::from_secs(8)).saturating_sub(t0.elapsed()));
            }
        };
        s.a().tx.send(Command::LinkDevice);
        let code = s.a().wait(30, "code", |e| if let Event::LinkCode { code } = e { Some(code.clone()) } else { None });
        over("code");
        n.tx.send(Command::JoinWithCode { code, label: "phone".into() });
        let end = Instant::now() + Duration::from_secs(60);
        let mut res = "nothing in 60 s".to_string();
        while Instant::now() < end {
            let Some(e) = n.rx.recv_timeout(Duration::from_millis(50)) else { continue };
            match e {
                Event::LinkDigits { digits } => {
                    over("digits");
                    s.a().tx.send(Command::ConfirmLink { digits, copy_history: false });
                }
                Event::LinkAccount { .. } => {
                    n.tx.send(Command::ConfirmJoin { accept: true });
                }
                Event::LinkDone { .. } | Event::LinkFailed { .. } => {
                    res = format!("{e:?}");
                    break;
                }
                _ => {}
            }
        }
        println!("E's identity changes at: {at}: N ends with {res} after {:.1} s", t0.elapsed().as_secs_f64());
        drop(_g);
        let _ = n.stop();
        s.done();
    }
}
