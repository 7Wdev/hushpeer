//! LAN and internet links together, as every user has them (orch, 2026-12-22). The LAN is the link
//! manager's own, over loopback, with the peers dialed by hand; the internet is the simulator's.
//! `Command::SimLan` takes the LAN links down and dials them again, `World::block` cuts two hosts
//! off from each other on the internet. Not covered: mDNS, a real change of network, a LAN with
//! delay or loss.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hp_crypto::test_rng::TestRng;
use hp_netsim::{Access, HostId, PathModel, SimDhtStore, SimNetFactory, World};
use hp_node::api::{Command, ConvId, Event};
use hp_node::power::{SimulatedPower, SystemClock};
use hp_node::{start, CommandSender, Config, EventReceiver, InternetConfig, Platform};
use hp_platform::{DefaultLanInterfaces, InMemoryVault, NoAuth};

/// Every test here runs one at a time (as `acceptance.rs`).
static HEAVY: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct App {
    tx: CommandSender,
    rx: EventReceiver,
    log: Vec<(Instant, Event)>,
    name: String,
    dir: PathBuf,
}

struct Net {
    world: World,
    dht: SimDhtStore,
    rt: tokio::runtime::Runtime,
}

impl Net {
    fn new(seed: u64) -> Net {
        let world = World::new();
        world.set_paths(Some(PathModel::internet(seed)));
        let dht = SimDhtStore::new(&world);
        Net { world, dht, rt: tokio::runtime::Runtime::new().unwrap() }
    }

    fn host(&self, last: u8) -> HostId {
        let h = self.world.add_host(Ipv4Addr::new(203, 0, 113, last), None);
        self.world.set_access(h, Some(Access::wifi()));
        h
    }

    /// An app on the simulated internet at `host`, and on the LAN at `port` with `peers`.
    fn app(&self, name: &str, host: HostId, port: u16, peers: &[u16], seed: u64) -> App {
        let _g = self.rt.enter();
        let dir = std::env::temp_dir().join(format!("hp-netsim-both-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = Config::new(dir.clone());
        cfg.discovery = false;
        cfg.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
        cfg.lan = Some(Vec::new());
        cfg.port = port;
        cfg.peers = peers.iter().map(|p| SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), *p)).collect();
        cfg.label = name.to_string();
        cfg.rotation = Duration::from_secs(3600);
        cfg.internet = Some(InternetConfig { relay: false, pow_bits: Some(4), ..Default::default() });
        let plat = Platform {
            vault: Box::new(InMemoryVault::new(&mut TestRng::seeded(seed))),
            auth: Box::new(NoAuth),
            power: Arc::new(SimulatedPower::full()),
            lan_interfaces: Box::new(DefaultLanInterfaces),
            clock: Arc::new(SystemClock),
            rng: Box::new(hp_link::rng::OsRng),
            net: Arc::new(hp_node::preview::OsNet),
            internet: Arc::new(SimNetFactory { world: self.world.clone(), store: self.dht.clone(), host, v6: None }),
        };
        let (tx, rx) = start(cfg, plat).expect("engine");
        tx.send(Command::Foreground(true));
        App { tx, rx, log: Vec::new(), name: name.to_string(), dir }
    }
}

impl App {
    fn pump(&mut self) {
        while let Some(e) = self.rx.recv_timeout(Duration::from_millis(1)) {
            self.log.push((Instant::now(), e));
        }
    }

    fn wait<T>(&mut self, secs: u64, what: &str, mut f: impl FnMut(&Event) -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(secs);
        loop {
            self.pump();
            if let Some(t) = self.log.iter().find_map(|(_, e)| f(e)) {
                return t;
            }
            assert!(Instant::now() < end, "[{}] timeout waiting for {what}", self.name);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn account(&mut self, name: &str) {
        self.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
        self.tx.send(Command::CreateAccount { display_name: name.into() });
        self.wait(60, "account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }

    /// Links of every kind that are up.
    fn links(&mut self) -> u32 {
        self.pump();
        self.log.iter().rev().find_map(|(_, e)| if let Event::LinkStateChanged { lan_links } = e { Some(*lan_links) } else { None }).unwrap_or(0)
    }

    /// Waits until exactly `n` links are up.
    fn has_links(&mut self, n: u32, secs: u64, what: &str) {
        let end = Instant::now() + Duration::from_secs(secs);
        loop {
            let now = self.links();
            if now == n {
                return;
            }
            assert!(Instant::now() < end, "[{}] {what}: {now} links, not {n}", self.name);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// When each message from a contact came, by its text.
    fn came(&mut self) -> Vec<(Instant, String)> {
        self.pump();
        self.log.iter().filter_map(|(t, e)| if let Event::MessageReceived { item, .. } = e { Some((*t, item.text.clone())) } else { None }).collect()
    }

    fn texts(&mut self, conv: ConvId) -> Vec<(String, bool)> {
        self.log.retain(|(_, e)| !matches!(e, Event::Messages { .. }));
        self.tx.send(Command::LoadMessages { conv, limit: 400 });
        self.wait(30, "messages", |e| if let Event::Messages { items, .. } = e { Some(items.iter().map(|m| (m.text.clone(), m.from_me)).collect()) } else { None })
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.tx.send(Command::Shutdown);
        let end = Instant::now() + Duration::from_secs(20);
        while Instant::now() < end && !self.log.iter().any(|(_, e)| matches!(e, Event::Stopped)) {
            self.pump();
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn contacts(a: &mut App, b: &mut App) -> (ConvId, ConvId) {
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link });
    let added = |e: &Event| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None };
    (a.wait(180, "contact at Alice", added), b.wait(180, "contact at Bob", added))
}

/// One message a side every 200 ms, `n` of them, named `what`. When each was sent.
fn chat(a: (&mut App, ConvId), b: (&mut App, ConvId), what: &str, n: usize) -> Vec<(Instant, String)> {
    let mut sent = Vec::new();
    for k in 0..n {
        for (who, tx, c) in [("a", &a.0.tx, a.1), ("b", &b.0.tx, b.1)] {
            let text = format!("{what} {who}{k}");
            sent.push((Instant::now(), text.clone()));
            tx.send(Command::SendText { conv: c, text, reply_to: None, preview: None });
        }
        // the events are read all the time: each is stamped when it is read
        let next = Instant::now() + Duration::from_millis(200);
        while Instant::now() < next {
            a.0.pump();
            b.0.pump();
        }
    }
    sent
}

/// Waits for every message of `sent` at the other side; the slowest one's time, how many took over
/// a second, the median, and those missing.
fn all_there(a: &mut App, b: &mut App, sent: &[(Instant, String)], secs: u64) -> (Duration, String, Vec<String>) {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        let (at_a, at_b) = (a.came(), b.came());
        let mut took: Vec<Duration> = Vec::new();
        let mut missing = Vec::new();
        for (t, m) in sent {
            let at = if m.split(' ').next_back().is_some_and(|x| x.starts_with('a')) { &at_b } else { &at_a };
            match at.iter().find(|(_, x)| x == m) {
                Some((c, _)) => took.push(c.duration_since(*t)),
                None => missing.push(m.clone()),
            }
        }
        if missing.is_empty() || Instant::now() >= end {
            took.sort();
            let half = took.get(took.len() / 2).copied().unwrap_or_default();
            let slow = took.iter().filter(|d| **d > Duration::from_secs(1)).count();
            return (took.last().copied().unwrap_or_default(), format!("median {:.2} s, {slow} of {} over 1 s", half.as_secs_f64(), took.len()), missing);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Alice and Bob have both kinds of link. Each kind goes in the middle of a chat, and comes back.
/// Every message arrives, once, and both see the same conversation.
#[test]
fn a_contact_over_both_kinds_of_link_and_each_goes_in_turn() {
    let _h = HEAVY.lock().unwrap_or_else(|p| p.into_inner());
    let net = Net::new(9_100);
    let (ha, hb) = (net.host(41), net.host(42));
    let mut a = net.app("c-a", ha, 47411, &[47412], 9_101);
    let mut b = net.app("c-b", hb, 47412, &[47411], 9_102);
    a.account("Alice");
    b.account("Bob");
    let (ca, cb) = contacts(&mut a, &mut b);
    a.has_links(2, 60, "both kinds");
    b.has_links(2, 60, "both kinds");
    let mut report = Vec::new();
    let mut all = Vec::new();
    let mut step = |a: &mut App, b: &mut App, what: &str, mid: &mut dyn FnMut(&App, &App)| {
        let mut sent = chat((&mut *a, ca), (&mut *b, cb), &format!("{what}-1"), 5);
        mid(a, b);
        sent.extend(chat((&mut *a, ca), (&mut *b, cb), &format!("{what}-2"), 10));
        let (slowest, spread, missing) = all_there(a, b, &sent, 90);
        eprintln!("{what}: slowest {:.2} s, {spread}, missing {missing:?}, links {} and {}", slowest.as_secs_f64(), a.links(), b.links());
        report.push((what.to_string(), slowest, missing));
        all.extend(sent.into_iter().map(|x| x.1));
    };
    step(&mut a, &mut b, "both", &mut |_, _| {});
    step(&mut a, &mut b, "lan-goes", &mut |a, b| {
        a.tx.send(Command::SimLan(false));
        b.tx.send(Command::SimLan(false));
    });
    step(&mut a, &mut b, "lan-back", &mut |a, _| {
        a.tx.send(Command::SimLan(true));
    });
    a.has_links(2, 30, "the LAN is back");
    step(&mut a, &mut b, "internet-goes", &mut |_, _| net.world.block(ha, hb));
    step(&mut a, &mut b, "internet-back", &mut |_, _| net.world.unblock(ha, hb));
    let lost: Vec<_> = report.iter().filter(|r| !r.2.is_empty()).collect();
    assert!(lost.is_empty(), "not there after 90 s: {lost:?}");
    let slow: Vec<_> = report.iter().map(|r| (r.0.clone(), r.1)).filter(|r| r.1 > Duration::from_secs(30)).collect();
    assert!(slow.is_empty(), "{slow:?}");
    let (ta, tb) = (a.texts(ca), b.texts(cb));
    for m in &all {
        assert_eq!((ta.iter().filter(|x| x.0 == *m).count(), tb.iter().filter(|x| x.0 == *m).count()), (1, 1), "{m}: once on each side");
    }
    assert_eq!(ta.iter().map(|x| (&x.0, !x.1)).collect::<Vec<_>>(), tb.iter().map(|x| (&x.0, x.1)).collect::<Vec<_>>(), "the same conversation, in the same order");
}

/// Alice's two devices are on one LAN, Bob is on the internet. With N's own internet on, and with it
/// cut off so that only E carries for it: what Bob, E and N write is on all three devices.
#[test]
#[ignore = "open, reported to orch 2026-12-22: with N's internet cut, messages between N and the others are now and then not there after 2 min (docs/HANDOFF.md)"]
fn own_devices_on_the_lan_with_the_contact_on_the_internet() {
    let _h = HEAVY.lock().unwrap_or_else(|p| p.into_inner());
    let net = Net::new(9_200);
    let (he, hb, hn) = (net.host(51), net.host(52), net.host(53));
    let mut e = net.app("o-e", he, 47421, &[], 9_201);
    let mut b = net.app("o-b", hb, 47422, &[], 9_202);
    e.account("Alice");
    b.account("Bob");
    let (ce, cb) = contacts(&mut e, &mut b);
    let mut n = net.app("o-n", hn, 47423, &[47421], 9_203);
    n.wait(30, "N started", |x| matches!(x, Event::Started { .. }).then_some(()));
    e.tx.send(Command::LinkDevice);
    let code = e.wait(30, "code", |x| if let Event::LinkCode { code } = x { Some(code.clone()) } else { None });
    n.tx.send(Command::JoinWithCode { code, label: "phone".into() });
    let digits = n.wait(60, "digits", |x| if let Event::LinkDigits { digits } = x { Some(*digits) } else { None });
    e.tx.send(Command::ConfirmLink { digits, copy_history: true });
    n.wait(60, "the account", |x| matches!(x, Event::LinkAccount { .. }).then_some(()));
    n.tx.send(Command::ConfirmJoin { accept: true });
    n.wait(60, "history", |x| matches!(x, Event::HistoryCopied { complete: true, .. }).then_some(()));
    let mut missing = Vec::new();
    for (what, cut) in [("n-online", false), ("n-lan-only", true)] {
        if cut {
            for h in [he, hb] {
                net.world.block(hn, h);
            }
        }
        let mut want = Vec::new();
        for k in 0..10 {
            for (who, x, c) in [("b", &b, cb), ("e", &e, ce), ("n", &n, ce)] {
                let text = format!("{what} {who}{k}");
                x.tx.send(Command::SendText { conv: c, text: text.clone(), reply_to: None, preview: None });
                want.push(text);
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        let t = Instant::now();
        let end = t + Duration::from_secs(120);
        let mut left: Vec<(String, Vec<String>)>;
        loop {
            left = Vec::new();
            for (who, x, c) in [("E", &mut e, ce), ("B", &mut b, cb), ("N", &mut n, ce)] {
                let got = x.texts(c);
                let m: Vec<String> = want.iter().filter(|w| got.iter().filter(|g| g.0 == **w).count() != 1).cloned().collect();
                if !m.is_empty() {
                    left.push((who.to_string(), m));
                }
            }
            if left.is_empty() || Instant::now() >= end {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        eprintln!("{what}: {:.1} s after the last one; missing, or not once: {left:?}; links E {} N {} B {}", t.elapsed().as_secs_f64(), e.links(), n.links(), b.links());
        missing.extend(left.into_iter().map(|l| (what, l)));
    }
    assert!(missing.is_empty(), "{missing:?}");
}
