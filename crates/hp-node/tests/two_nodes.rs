//! Two in-process nodes on loopback (M3 spec §10.1): account, single-use invite over the LAN path
//! (V8), the request, the manifest / prekey / address-key-set exchange, then messages both ways.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hp_crypto::test_rng::TestRng;
use hp_node::api::{Command, ConvId, Event};
use hp_node::power::{Clock, SimulatedPower, SystemClock};
use hp_node::{start, CommandSender, Config, EventReceiver, Platform, SimCpu};
use hp_platform::{DefaultLanInterfaces, InMemoryVault, NoAuth};

pub struct Node {
    pub tx: CommandSender,
    pub rx: EventReceiver,
    pub log: Vec<Event>,
    pub dir: PathBuf,
}

impl Drop for Node {
    fn drop(&mut self) {
        self.tx.send(Command::Shutdown);
        std::thread::sleep(Duration::from_millis(200));
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn node(name: &str, port: u16, peer: Option<u16>, seed: u64) -> Node {
    node_net(name, port, peer, seed, Arc::new(hp_node::preview::OsNet))
}

pub fn node_net(name: &str, port: u16, peer: Option<u16>, seed: u64, net: Arc<dyn hp_node::preview::Net>) -> Node {
    node_full(name, port, peer.as_slice(), seed, net, SimulatedPower::full())
}

pub fn node_full(name: &str, port: u16, peers: &[u16], seed: u64, net: Arc<dyn hp_node::preview::Net>, power: SimulatedPower) -> Node {
    node_at(name, port, peers, seed, net, power, Arc::new(SystemClock))
}

pub fn node_at(name: &str, port: u16, peers: &[u16], seed: u64, net: Arc<dyn hp_node::preview::Net>, power: SimulatedPower, clock: Arc<dyn Clock>) -> Node {
    let dir = std::env::temp_dir().join(format!("hp-node-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    let mut cfg = Config::new(dir.clone());
    cfg.discovery = false;
    cfg.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
    cfg.port = port;
    cfg.label = name.to_string();
    cfg.lan = Some(Vec::new());
    cfg.rotation = Duration::from_secs(3600);
    for p in peers {
        cfg.peers.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), *p));
    }
    let mut r = TestRng::seeded(seed);
    let plat = Platform {
        vault: Box::new(InMemoryVault::new(&mut r)),
        auth: Box::new(NoAuth),
        power: Arc::new(power),
        lan_interfaces: Box::new(DefaultLanInterfaces),
        clock,
        rng: Box::new(hp_link::rng::OsRng),
        net,
        internet: Arc::new(hp_node::ProductionNet),
    };
    let (tx, rx) = start(cfg, plat).unwrap();
    Node { tx, rx, log: Vec::new(), dir }
}

/// How long an account may take to be made. The tests here run about 28 engines at once in one
/// process, and they share one lock inside SQLite: on Linux under load some waited 30 s for it
/// (traced 2026-12-25: 22 of 25 engine threads on that lock). An app has one engine.
const READY_S: u64 = 120;
/// For the same reason the test that measures how fast an engine answers runs alone.
static ALONE: std::sync::RwLock<()> = std::sync::RwLock::new(());

impl Node {
    /// Waits for an event matching `f` (keeps every event in `log`).
    pub fn wait<T>(&mut self, secs: u64, what: &str, mut f: impl FnMut(&Event) -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(secs);
        for e in &self.log {
            if let Some(t) = f(e) {
                return t;
            }
        }
        while Instant::now() < end {
            if let Some(e) = self.rx.recv_timeout(Duration::from_millis(100)) {
                if let Event::Error { .. } = &e {
                    eprintln!("[event] {e:?}");
                }
                let hit = f(&e);
                self.log.push(e);
                if let Some(t) = hit {
                    return t;
                }
            }
        }
        panic!("timeout waiting for {what}; log: {:#?}", self.log.iter().rev().take(15).collect::<Vec<_>>());
    }
}

#[test]
fn invite_contact_and_chat() {
    let _beside = ALONE.read().unwrap_or_else(|e| e.into_inner());
    let mut a = node("a", 47101, None, 1);
    let mut b = node("b", 47102, Some(47101), 2);
    a.tx.send(Command::CreateAccount { display_name: "Alice".into() });
    b.tx.send(Command::CreateAccount { display_name: "Bob".into() });
    a.wait(READY_S, "Alice ready", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    b.wait(READY_S, "Bob ready", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    let t0 = Instant::now();
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link });
    let conv_b = b.wait(400, "contact on Bob's side", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    let conv_a = a.wait(400, "contact on Alice's side", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    eprintln!("contact made in {:.1} s", t0.elapsed().as_secs_f64());
    let _ = conv_a;
    // messages both ways
    b.tx.send(Command::SendText { conv: conv_b, text: "hello Alice".into(), reply_to: None, preview: None });
    let got = a.wait(60, "Alice receives", |e| if let Event::MessageReceived { item, .. } = e { Some(item.text.clone()) } else { None });
    assert_eq!(got, "hello Alice");
    a.tx.send(Command::SendText { conv: conv_a, text: "hi Bob".into(), reply_to: None, preview: None });
    let got = b.wait(60, "Bob receives", |e| if let Event::MessageReceived { item, .. } = e { Some(item.text.clone()) } else { None });
    assert_eq!(got, "hi Bob");
    let _: ConvId = conv_b;
}

/// Two nodes that are contacts: (alice, bob, alice's conv with bob, bob's conv with alice).
fn contacts(pa: u16, pb: u16, seed: u64) -> (Node, Node, ConvId, ConvId) {
    let mut a = node(&format!("fa{pa}"), pa, None, seed);
    let mut b = node(&format!("fb{pb}"), pb, Some(pa), seed + 1);
    a.tx.send(Command::CreateAccount { display_name: "Alice".into() });
    b.tx.send(Command::CreateAccount { display_name: "Bob".into() });
    a.wait(READY_S, "Alice ready", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    b.wait(READY_S, "Bob ready", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link });
    let cb = b.wait(120, "contact (Bob)", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    let ca = a.wait(120, "contact (Alice)", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    (a, b, ca, cb)
}

fn stats(n: &mut Node) -> (u32, u64, u64) {
    n.log.clear();
    n.tx.send(Command::Stats);
    n.wait(10, "stats", |e| if let Event::Stats { outbox, built, flow_sent, .. } = e { Some((*outbox, *built, *flow_sent)) } else { None })
}

#[test]
fn message_features_end_to_end() {
    let _beside = ALONE.read().unwrap_or_else(|e| e.into_inner());
    use hp_node::api::{Delivery, MessageId, Setting};
    let (mut a, mut b, ca, cb) = contacts(47111, 47112, 11);
    // text + delivered receipt
    a.log.clear();
    b.log.clear();
    a.tx.send(Command::SendText { conv: ca, text: "first".into(), reply_to: None, preview: None });
    let m1: MessageId = b.wait(60, "Bob receives first", |e| if let Event::MessageReceived { item, .. } = e { (item.text == "first").then_some(item.id) } else { None });
    a.wait(60, "delivered receipt", |e| matches!(e, Event::MessageStateChanged { id, state: Delivery::Delivered, .. } if *id == m1).then_some(()));
    // a reply renders with a quote of the reader's own copy
    b.tx.send(Command::SendText { conv: cb, text: "answer".into(), reply_to: Some(m1), preview: None });
    let r = a.wait(60, "reply", |e| if let Event::MessageReceived { item, .. } = e { item.reply_to.clone() } else { None });
    assert_eq!(r, hp_node::api::ReplyTo { id: m1, quote: hp_node::api::Quote::Text { from_me: true, text: "first".into(), edited: false } });
    // reaction
    b.tx.send(Command::React { conv: cb, target: m1, emoji: "+1".into(), add: true });
    a.wait(60, "reaction", |e| matches!(e, Event::MessageChanged { item, .. } if item.id == m1 && item.reactions.iter().any(|r| r.0 == "+1")).then_some(()));
    // edit by the sender
    a.tx.send(Command::Edit { conv: ca, target: m1, text: "first (edited)".into() });
    b.wait(60, "edit", |e| matches!(e, Event::MessageChanged { item, .. } if item.id == m1 && item.edited && item.text == "first (edited)").then_some(()));
    // delete by a non-sender is refused at the sender's own node
    b.log.clear();
    let cmd = b.tx.send(Command::Delete { conv: cb, target: m1 });
    b.wait(10, "delete refused", |e| matches!(e, Event::Error { command: Some(c), kind: hp_node::api::ErrorKind::NotAllowed, .. } if *c == cmd).then_some(()));
    // delete by the sender
    a.tx.send(Command::Delete { conv: ca, target: m1 });
    b.wait(60, "deleted", |e| matches!(e, Event::MessageChanged { item, .. } if item.id == m1 && item.deleted).then_some(()));
    // forward: a new message with no reference to the original
    a.tx.send(Command::SendText { conv: ca, text: "forward me".into(), reply_to: None, preview: None });
    let orig = b.wait(60, "original", |e| if let Event::MessageReceived { item, .. } = e { (item.text == "forward me").then_some(item.id) } else { None });
    b.tx.send(Command::Forward { from_conv: cb, message: orig, to_conv: cb });
    let fwd = a.wait(60, "forwarded", |e| if let Event::MessageReceived { item, .. } = e { (item.text == "forward me" && !item.from_me).then_some(item.clone()) } else { None });
    assert_ne!(fwd.id, orig, "a forward has its own id");
    assert!(fwd.reply_to.is_none());
    // read receipts reciprocal: Bob turns his off; Alice's message is never shown as read
    b.tx.send(Command::SetSetting(Setting::ReadReceipts(false)));
    a.log.clear();
    a.tx.send(Command::SendText { conv: ca, text: "read me".into(), reply_to: None, preview: None });
    let m2 = b.wait(60, "read me", |e| if let Event::MessageReceived { item, .. } = e { (item.text == "read me").then_some(item.id) } else { None });
    b.tx.send(Command::MarkRead { conv: cb, up_to: m2 });
    a.wait(60, "delivered", |e| matches!(e, Event::MessageStateChanged { id, state: Delivery::Delivered, .. } if *id == m2).then_some(()));
    std::thread::sleep(Duration::from_secs(3));
    while let Some(e) = a.rx.recv_timeout(Duration::from_millis(50)) {
        assert!(!matches!(e, Event::MessageStateChanged { state: Delivery::Read, .. }), "no read state with Bob's receipts off");
    }
    // with Bob's on, a read receipt arrives
    b.tx.send(Command::SetSetting(Setting::ReadReceipts(true)));
    a.tx.send(Command::SendText { conv: ca, text: "read me too".into(), reply_to: None, preview: None });
    let m3 = b.wait(60, "read me too", |e| if let Event::MessageReceived { item, .. } = e { (item.text == "read me too").then_some(item.id) } else { None });
    b.tx.send(Command::MarkRead { conv: cb, up_to: m3 });
    a.wait(60, "read", |e| matches!(e, Event::MessageStateChanged { id, state: Delivery::Read, .. } if *id == m3).then_some(()));
    // typing: shown at Bob, never a bundle at Alice
    std::thread::sleep(Duration::from_secs(2));
    let (out0, built0, flow0) = stats(&mut a);
    for i in 0..20 {
        a.tx.send(Command::SetTyping { conv: ca, on: i % 2 == 0 });
        std::thread::sleep(Duration::from_millis(30));
    }
    b.wait(30, "typing", |e| matches!(e, Event::Typing { on: true, .. }).then_some(()));
    std::thread::sleep(Duration::from_secs(2));
    let (out1, built1, flow1) = stats(&mut a);
    assert!(flow1 > flow0, "typing went out on the link");
    assert_eq!(built1, built0, "typing built no bundle");
    assert!(out1 <= out0, "typing added no outbox row ({out0} -> {out1})");
    // disappearing timer reaches the peer
    a.tx.send(Command::SetDisappearing { conv: ca, seconds: 3600 });
    let end = Instant::now() + Duration::from_secs(30);
    let mut ds = 0;
    while Instant::now() < end && ds != 3600 {
        std::thread::sleep(Duration::from_millis(500));
        b.log.clear();
        b.tx.send(Command::ListConversations);
        ds = b.wait(10, "conversations", |e| if let Event::Conversations(v) = e { Some(v.first().map(|c| c.disappear_s).unwrap_or(0)) } else { None });
    }
    assert_eq!(ds, 3600, "the timer reached the peer");
}

/// Records every call; the receiving node must make none because of a message (HLD §6.5, §14).
struct GuardNet(Arc<std::sync::atomic::AtomicUsize>);

impl hp_node::preview::Net for GuardNet {
    fn resolve(&self, _h: &str, _p: hp_node::preview::Purpose) -> std::io::Result<Vec<IpAddr>> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err(std::io::Error::other("guard"))
    }
    fn open(&self, _ip: IpAddr, _port: u16, _h: &str, _p: hp_node::preview::Purpose, _t: Duration) -> std::io::Result<Box<dyn hp_node::preview::Stream>> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err(std::io::Error::other("guard"))
    }
}

#[test]
fn receiver_makes_no_request_for_a_link_preview() {
    let _beside = ALONE.read().unwrap_or_else(|e| e.into_inner());
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut a = node("ga", 47121, None, 21);
    let mut b = node_net("gb", 47122, Some(47121), 22, Arc::new(GuardNet(calls.clone())));
    a.tx.send(Command::CreateAccount { display_name: "Alice".into() });
    b.tx.send(Command::CreateAccount { display_name: "Bob".into() });
    a.wait(READY_S, "ready", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    b.wait(READY_S, "ready", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link });
    b.wait(120, "contact", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    let ca = a.wait(120, "contact", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    let p = hp_node::api::Preview { url: "https://pub.example/article".into(), title: "An article".into(), description: "About things".into() };
    a.tx.send(Command::SendText { conv: ca, text: "look https://pub.example/article".into(), reply_to: None, preview: Some(p.clone()) });
    let got = b.wait(60, "message with preview", |e| if let Event::MessageReceived { item, .. } = e { item.preview.clone() } else { None });
    assert_eq!(got, p, "the preview is rendered from what the message carries");
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0, "the receiving node made a network request because of a message");
}

fn ready(n: &mut Node, name: &str) {
    n.tx.send(Command::CreateAccount { display_name: name.into() });
    n.wait(READY_S, "ready", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
}

/// A chain A - B - C (A and C have no link). A paused B still sends its own messages but carries
/// nothing for others; at Full it carries (M3 spec §10.5).
#[test]
fn a_paused_relay_carries_only_its_own_traffic() {
    let _beside = ALONE.read().unwrap_or_else(|e| e.into_inner());
    use hp_node::power::PowerSnapshot as P;
    let power = SimulatedPower::full();
    let mut a = node("ra", 47151, None, 41);
    let mut b = node_full("rb", 47152, &[47151], 42, Arc::new(hp_node::preview::OsNet), power.clone());
    let mut c = node("rc", 47153, Some(47152), 43);
    ready(&mut a, "A");
    ready(&mut b, "B");
    ready(&mut c, "C");
    // B and A become contacts (B at Full)
    a.tx.send(Command::CreateInvite { reusable: true });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link: link.clone() });
    // a reusable invite's requests wait for the inviter's answer
    let rq = a.wait(60, "B's request", |e| if let Event::ContactRequest { id, .. } = e { Some(*id) } else { None });
    a.tx.send(Command::AnswerRequest { id: rq, accept: true });
    let cb = b.wait(120, "contact B", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    a.wait(120, "contact A", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    // B paused: its own message still reaches A
    power.set(P { battery_saver: true, ..P::full() });
    b.wait(5, "paused", |e| matches!(e, Event::ContributionChanged { level: hp_node::api::Contribution::Paused, .. }).then_some(()));
    a.log.clear();
    b.tx.send(Command::SendText { conv: cb, text: "own traffic while paused".into(), reply_to: None, preview: None });
    a.wait(60, "B's own message", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == "own traffic while paused").then_some(()));
    // C opens A's invite through paused B: nothing is carried, so A sees no request
    let _ = link;
    a.log.clear();
    a.tx.send(Command::CreateInvite { reusable: true });
    let link_c = a.wait(30, "invite for C", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    c.tx.send(Command::OpenInvite { link: link_c });
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(25) {
        if let Some(e) = a.rx.recv_timeout(Duration::from_millis(200)) {
            assert!(!matches!(e, Event::ContactRequest { .. }), "a paused relay carried a foreign bundle");
            a.log.push(e);
        }
    }
    // B back at Full: the request and the contact go through it
    power.set(P::full());
    let t = Instant::now();
    let rq = a.wait(120, "C's request through B", |e| if let Event::ContactRequest { id, .. } = e { Some(*id) } else { None });
    eprintln!("C's request through B {:?} after B resumed", t.elapsed());
    a.tx.send(Command::AnswerRequest { id: rq, accept: true });
    c.wait(120, "contact through B", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    eprintln!("contact through B {:?} after B resumed", t.elapsed());
}

/// A reusable invite opened by two devices, both linked directly to the inviter.
#[test]
fn a_reusable_invite_serves_a_second_opener() {
    let _beside = ALONE.read().unwrap_or_else(|e| e.into_inner());
    let mut a = node("ua", 47161, None, 51);
    let mut b = node("ub", 47162, Some(47161), 52);
    ready(&mut a, "A");
    ready(&mut b, "B");
    a.tx.send(Command::CreateInvite { reusable: true });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link: link.clone() });
    let rq = a.wait(60, "B's request", |e| if let Event::ContactRequest { id, .. } = e { Some(*id) } else { None });
    a.tx.send(Command::AnswerRequest { id: rq, accept: true });
    b.wait(120, "contact B", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    // a second device joins later and opens the same invite
    let mut c = node("uc", 47163, Some(47161), 53);
    ready(&mut c, "C");
    a.log.clear();
    let t = Instant::now();
    c.tx.send(Command::OpenInvite { link });
    let rq = a.wait(120, "C's request", |e| if let Event::ContactRequest { id, .. } = e { Some(*id) } else { None });
    eprintln!("second opener's request after {:?}", t.elapsed());
    a.tx.send(Command::AnswerRequest { id: rq, accept: true });
    c.wait(120, "contact C", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
}

/// (g): chain A - B - C. B opens A's reusable invite first; C opens the same invite later and
/// succeeds through B, which carries the invite bundle it consumed itself.
#[test]
fn a_relay_that_opened_an_invite_carries_it_on() {
    let _beside = ALONE.read().unwrap_or_else(|e| e.into_inner());
    let mut a = node("ga1", 47181, None, 61);
    let mut b = node("gb1", 47182, Some(47181), 62);
    let mut c = node("gc1", 47183, Some(47182), 63);
    ready(&mut a, "A");
    ready(&mut b, "B");
    ready(&mut c, "C");
    a.tx.send(Command::CreateInvite { reusable: true });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link: link.clone() });
    let rq = a.wait(60, "B's request", |e| if let Event::ContactRequest { id, .. } = e { Some(*id) } else { None });
    a.tx.send(Command::AnswerRequest { id: rq, accept: true });
    b.wait(120, "contact B", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    a.log.clear();
    let t = Instant::now();
    c.tx.send(Command::OpenInvite { link });
    let rq = a.wait(120, "C's request through B", |e| if let Event::ContactRequest { id, .. } = e { Some(*id) } else { None });
    let t_req = t.elapsed();
    a.tx.send(Command::AnswerRequest { id: rq, accept: true });
    c.wait(120, "contact C through B", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    eprintln!("through B: C's request after {t_req:?}, contact after {:?}", t.elapsed());
}

/// M4 §6.3: a reusable invite's request (its Argon2id work and postage) is built off the engine
/// thread, so the joining engine answers commands while it is built. B models a slow phone's
/// minting (one thread, 4 times slower), so that the build takes seconds even on a fast machine;
/// every `Stats` asked of B from the tap until A has the request is answered within 1 s. On the
/// engine thread (before), B's slowest answer took 1.3 to 7.2 s; off it, 5 ms.
#[test]
fn the_engine_answers_while_a_request_is_built() {
    let _alone = ALONE.write().unwrap_or_else(|e| e.into_inner());
    let mut a = node("sa", 47191, None, 71);
    let mut b = {
        let dir = std::env::temp_dir().join(format!("hp-node-sb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = Config::new(dir.clone());
        cfg.discovery = false;
        cfg.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
        cfg.port = 47192;
        cfg.label = "sb".into();
        cfg.lan = Some(Vec::new());
        cfg.rotation = Duration::from_secs(3600);
        cfg.peers.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 47191));
        cfg.sim_cpu = Some(SimCpu { mint_threads: 1, slowdown: 1.0, mint_slowdown: 4.0, gpu_mint_rate: 0.0 });
        let mut r = TestRng::seeded(72);
        let plat = Platform {
            vault: Box::new(InMemoryVault::new(&mut r)),
            auth: Box::new(NoAuth),
            power: Arc::new(SimulatedPower::full()),
            lan_interfaces: Box::new(DefaultLanInterfaces),
            clock: Arc::new(SystemClock),
            rng: Box::new(hp_link::rng::OsRng),
            net: Arc::new(hp_node::preview::OsNet),
            internet: Arc::new(hp_node::ProductionNet),
        };
        let (tx, rx) = start(cfg, plat).unwrap();
        Node { tx, rx, log: Vec::new(), dir }
    };
    ready(&mut a, "A");
    ready(&mut b, "B");
    a.tx.send(Command::CreateInvite { reusable: true });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    let t0 = Instant::now();
    b.tx.send(Command::OpenInvite { link });
    let (mut asked, mut slowest) = (0u32, Duration::ZERO);
    loop {
        if a.rx.recv_timeout(Duration::from_millis(100)).is_some_and(|e| matches!(e, Event::ContactRequest { .. })) {
            break;
        }
        assert!(t0.elapsed() < Duration::from_secs(120), "no request after 120 s");
        b.tx.send(Command::Stats);
        let t = Instant::now();
        loop {
            match b.rx.recv_timeout(Duration::from_secs(5)) {
                Some(Event::Stats { .. }) => break,
                Some(_) => {}
                None => panic!("B did not answer Stats within 5 s"),
            }
        }
        asked += 1;
        slowest = slowest.max(t.elapsed());
        assert!(t.elapsed() < Duration::from_secs(1), "B answered Stats after {:?} while its request was built ({:?} after the tap)", t.elapsed(), t0.elapsed());
    }
    eprintln!("request at A after {:.1} s; {asked} Stats asked of B meanwhile, the slowest answered in {:?}", t0.elapsed().as_secs_f64(), slowest);
}

// z1 (Stand-in, 2026-12-16): an own object that `Content::parse` refuses was stored, and the next
// start could not load the account
fn reopens_after(port: u16, seed: u64, send: impl Fn(&mut Node, ConvId, hp_node::api::MessageId)) -> Result<(), String> {
    let (mut a, mut b, ca, _) = contacts(port, port + 1, seed);
    a.tx.send(Command::SendText { conv: ca, text: "first".into(), reply_to: None, preview: None });
    let m1 = b.wait(60, "Bob receives first", |e| if let Event::MessageReceived { item, .. } = e { (item.text == "first").then_some(item.id) } else { None });
    send(&mut a, ca, m1);
    std::thread::sleep(Duration::from_secs(3));
    a.tx.send(Command::Shutdown);
    std::thread::sleep(Duration::from_secs(3));
    // the same installation, started again
    let mut cfg = Config::new(a.dir.clone());
    cfg.discovery = false;
    cfg.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
    cfg.port = port + 2;
    cfg.lan = Some(Vec::new());
    let mut r = TestRng::seeded(seed);
    let plat = Platform {
        vault: Box::new(InMemoryVault::new(&mut r)),
        auth: Box::new(NoAuth),
        power: Arc::new(SimulatedPower::full()),
        lan_interfaces: Box::new(DefaultLanInterfaces),
        clock: Arc::new(SystemClock),
        rng: Box::new(hp_link::rng::OsRng),
        net: Arc::new(hp_node::preview::OsNet),
        internet: Arc::new(hp_node::ProductionNet),
    };
    let (tx, mut rx) = start(cfg, plat).map_err(|e| format!("start: {e:?}"))?;
    let end = Instant::now() + Duration::from_secs(20);
    let mut seen = vec![];
    let mut ok = false;
    while Instant::now() < end && !ok {
        if let Some(e) = rx.recv_timeout(Duration::from_millis(100)) {
            ok = matches!(e, Event::Started { has_account: true, .. });
            if let Event::Error { .. } = &e {
                seen.push(format!("{e:?}"));
            }
        }
    }
    tx.send(Command::Shutdown);
    std::thread::sleep(Duration::from_millis(300));
    if ok { Ok(()) } else { Err(format!("the account does not open: {seen:?}")) }
}

#[test]
fn z1_control_a_normal_edit() {
    let _beside = ALONE.read().unwrap_or_else(|e| e.into_inner());
    assert_eq!(reopens_after(47901, 61, |a, conv, target| { a.tx.send(Command::Edit { conv, target, text: "second".into() }); }), Ok(()));
}

#[test]
fn z1_an_edit_to_empty_text() {
    let _beside = ALONE.read().unwrap_or_else(|e| e.into_inner());
    assert_eq!(reopens_after(47911, 63, |a, conv, target| { a.tx.send(Command::Edit { conv, target, text: String::new() }); }), Ok(()));
}

#[test]
fn z1_a_preview_with_an_http_address() {
    let _beside = ALONE.read().unwrap_or_else(|e| e.into_inner());
    let p = hp_node::api::Preview { url: "http://example.com".into(), title: "t".into(), description: String::new() };
    assert_eq!(reopens_after(47921, 65, move |a, conv, _| { a.tx.send(Command::SendText { conv, text: "x".into(), reply_to: None, preview: Some(p.clone()) }); }), Ok(()));
}

/// z1 part 2: an edit to empty text is answered `Invalid`, as `SendText` is, and nothing is sent.
#[test]
fn z1_an_empty_edit_is_invalid() {
    let _beside = ALONE.read().unwrap_or_else(|e| e.into_inner());
    use hp_node::api::ErrorKind;
    let (mut a, mut b, ca, _) = contacts(47931, 47932, 67);
    a.tx.send(Command::SendText { conv: ca, text: "first".into(), reply_to: None, preview: None });
    let m1 = b.wait(60, "Bob receives first", |e| if let Event::MessageReceived { item, .. } = e { (item.text == "first").then_some(item.id) } else { None });
    let id = a.tx.send(Command::Edit { conv: ca, target: m1, text: String::new() });
    let (kind, detail) = a.wait(10, "the edit's answer", |e| if let Event::Error { command: Some(c), kind, detail } = e { (*c == id).then(|| (*kind, detail.clone())) } else { None });
    assert_eq!((kind, detail.as_str()), (ErrorKind::Invalid, "empty text"));
    // a normal edit after it still arrives, and nothing else changed the message before it
    a.tx.send(Command::Edit { conv: ca, target: m1, text: "second".into() });
    b.wait(60, "Bob sees the edit", |e| if let Event::MessageChanged { item, .. } = e { (item.id == m1 && item.text == "second").then_some(()) } else { None });
    assert!(!b.log.iter().any(|e| matches!(e, Event::MessageChanged { item, .. } if item.id == m1 && item.text.is_empty())), "no empty edit reached Bob");
}

/// z1 part 2: a link preview `Content::parse` would refuse (an `http://` address) is dropped and
/// the text goes alone; a valid one still goes with its text.
#[test]
fn z1_an_invalid_preview_sends_the_text_only() {
    let _beside = ALONE.read().unwrap_or_else(|e| e.into_inner());
    use hp_node::api::Preview;
    let (mut a, mut b, ca, _) = contacts(47941, 47942, 69);
    let bad = Preview { url: "http://example.com".into(), title: "t".into(), description: String::new() };
    let id = a.tx.send(Command::SendText { conv: ca, text: "x".into(), reply_to: None, preview: Some(bad) });
    let got = b.wait(60, "Bob receives x", |e| if let Event::MessageReceived { item, .. } = e { (item.text == "x").then(|| item.preview.clone()) } else { None });
    assert_eq!(got, None, "sent without the preview");
    let good = Preview { url: "https://example.com".into(), title: "t".into(), description: String::new() };
    a.tx.send(Command::SendText { conv: ca, text: "y".into(), reply_to: None, preview: Some(good.clone()) });
    let got = b.wait(60, "Bob receives y", |e| if let Event::MessageReceived { item, .. } = e { (item.text == "y").then(|| item.preview.clone()) } else { None });
    assert_eq!(got, Some(good));
    a.wait(10, "A stored y", |e| matches!(e, Event::MessageChanged { item, .. } if item.text == "y").then_some(()));
    assert!(!a.log.iter().any(|e| matches!(e, Event::Error { command: Some(c), .. } if *c == id)), "the text went: no error");
}

/// z1 part 3: an account that already holds an unreadable own message (stored before part 1)
/// opens again; the row is counted in `Stats`.
#[test]
fn z1_an_affected_account_opens_and_counts_the_row() {
    let _beside = ALONE.read().unwrap_or_else(|e| e.into_inner());
    use hp_wire::session::{ctype, ContentObject};
    let seed = 71;
    let (a, mut b, ca, _) = contacts(47951, 47952, seed);
    a.tx.send(Command::SendText { conv: ca, text: "first".into(), reply_to: None, preview: None });
    b.wait(60, "Bob receives first", |e| if let Event::MessageReceived { item, .. } = e { (item.text == "first").then_some(()) } else { None });
    a.tx.send(Command::Shutdown);
    std::thread::sleep(Duration::from_secs(3));
    // what an empty edit left before part 1: a stored own object that does not decode
    {
        let mut vault = InMemoryVault::new(&mut TestRng::seeded(seed));
        let store = hp_store::Store::open(&a.dir, &mut vault, &mut NoAuth).unwrap();
        let rows: Vec<(Vec<u8>, Vec<u8>)> = store.conn().prepare("SELECT message_id, body FROM message").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect();
        let (id, orig) = rows.iter().find_map(|(id, body)| ContentObject::decode(body).ok().filter(|o| o.ctype == ctype::TEXT && o.payload == b"first").map(|o| (id.clone(), o))).unwrap();
        let bad = ContentObject { ctype: ctype::EDIT, sent_ms: orig.sent_ms, parents: orig.parents.clone(), payload: vec![0; 8] }.encode().unwrap();
        assert!(ContentObject::decode(&bad).is_err());
        assert_eq!(store.conn().execute("UPDATE message SET body = ?1 WHERE message_id = ?2", hp_store::sql::params![&bad, &id]).unwrap(), 1);
    }
    let mut cfg = Config::new(a.dir.clone());
    cfg.discovery = false;
    cfg.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
    cfg.port = 47953;
    cfg.lan = Some(Vec::new());
    let plat = Platform {
        vault: Box::new(InMemoryVault::new(&mut TestRng::seeded(seed))),
        auth: Box::new(NoAuth),
        power: Arc::new(SimulatedPower::full()),
        lan_interfaces: Box::new(DefaultLanInterfaces),
        clock: Arc::new(SystemClock),
        rng: Box::new(hp_link::rng::OsRng),
        net: Arc::new(hp_node::preview::OsNet),
        internet: Arc::new(hp_node::ProductionNet),
    };
    let (tx, rx) = start(cfg, plat).unwrap();
    let mut r = Node { tx, rx, log: Vec::new(), dir: std::env::temp_dir().join(format!("hp-node-z1-unused-{}", std::process::id())) };
    r.wait(20, "the account opens", |e| matches!(e, Event::Started { has_account: true, .. }).then_some(()));
    r.tx.send(Command::Stats);
    let n = r.wait(10, "stats", |e| if let Event::Stats { unreadable_rows, .. } = e { Some(*unreadable_rows) } else { None });
    assert_eq!(n, 1);
    assert!(!r.log.iter().any(|e| matches!(e, Event::Error { .. })), "{:?}", r.log);
}

/// M6 §7.4, on a LAN without internet. B has A's link for many people, made more than 10 minutes ago
/// and not on A's screen: it gets nothing of the bundle from A, and sees nobody. Once A's app shows the
/// link B's request comes, and they are contacts.
#[test]
fn a_neighbour_with_a_link_gets_an_answer_only_while_the_app_shows_it() {
    struct Ahead(std::sync::atomic::AtomicU64);
    impl Clock for Ahead {
        fn now_ms(&self) -> u64 {
            SystemClock.now_ms() + self.0.load(std::sync::atomic::Ordering::Relaxed)
        }
    }
    let _beside = ALONE.read().unwrap_or_else(|e| e.into_inner());
    let clock = Arc::new(Ahead(Default::default()));
    let at = |name: &str, port, peers: &[u16], seed| node_at(name, port, peers, seed, Arc::new(hp_node::preview::OsNet), SimulatedPower::full(), clock.clone());
    let mut a = at("wa", 47171, &[], 61);
    ready(&mut a, "A");
    a.tx.send(Command::CreateInvite { reusable: true });
    let (id, link) = a.wait(30, "invite", |e| if let Event::InviteCreated { id, link } = e { Some((*id, link.clone())) } else { None });
    // its pieces are stamped and in the router before the clock goes on
    std::thread::sleep(Duration::from_secs(5));
    clock.0.store(11 * 60_000, std::sync::atomic::Ordering::Relaxed);
    std::thread::sleep(Duration::from_secs(1));
    let mut b = at("wb", 47172, &[47171], 62);
    ready(&mut b, "B");
    b.tx.send(Command::OpenInvite { link });
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(20) {
        if let Some(e) = a.rx.recv_timeout(Duration::from_millis(200)) {
            assert!(!matches!(e, Event::ContactRequest { .. }), "A answered by a link that isn't shown");
            a.log.push(e);
        }
    }
    a.tx.send(Command::ShowInvite { id, on: true });
    let t = Instant::now();
    let rq = a.wait(60, "B's request", |e| if let Event::ContactRequest { id, .. } = e { Some(*id) } else { None });
    eprintln!("B's request {:?} after the link was shown", t.elapsed());
    a.tx.send(Command::AnswerRequest { id: rq, accept: true });
    b.wait(120, "contact", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
}
