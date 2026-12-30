//! M5a step 6c through the engine: a node without an account joins an account by its code, over
//! loopback (§2), with the history copied; the contact's next message then reaches the new device
//! too (L1, one contact).

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hp_crypto::test_rng::TestRng;
use hp_node::api::{Command, ConvId, Event, Secret};
use hp_node::power::{SimulatedPower, SystemClock};
use hp_node::{start, CommandSender, Config, EventReceiver, Platform};
use hp_platform::{DefaultLanInterfaces, InMemoryVault, NoAuth};

struct Node {
    tx: CommandSender,
    rx: EventReceiver,
    log: Vec<Event>,
    dir: PathBuf,
}

impl Drop for Node {
    fn drop(&mut self) {
        self.tx.send(Command::Shutdown);
        std::thread::sleep(Duration::from_millis(200));
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn node(name: &str, port: u16, peers: &[u16], seed: u64) -> Node {
    node_rotating(name, port, peers, seed, Duration::from_secs(3600))
}

/// A node whose LAN identity changes every `rotation`.
fn node_rotating(name: &str, port: u16, peers: &[u16], seed: u64, rotation: Duration) -> Node {
    let dir = std::env::temp_dir().join(format!("hp-node-link-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cfg = Config::new(dir.clone());
    cfg.discovery = false;
    cfg.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
    cfg.port = port;
    cfg.label = name.to_string();
    cfg.lan = Some(Vec::new());
    cfg.rotation = rotation;
    for p in peers {
        cfg.peers.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), *p));
    }
    started(cfg, seed)
}

/// Starts a node with `cfg`, its vault in memory.
fn started(cfg: Config, seed: u64) -> Node {
    let dir = cfg.dir.clone();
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
    let (tx, rx) = start(cfg, plat).unwrap();
    Node { tx, rx, log: Vec::new(), dir }
}

impl Node {
    fn wait<T>(&mut self, secs: u64, what: &str, mut f: impl FnMut(&Event) -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(secs);
        for e in &self.log {
            if let Some(t) = f(e) {
                return t;
            }
        }
        while Instant::now() < end {
            if let Some(e) = self.rx.recv_timeout(Duration::from_millis(100)) {
                let hit = f(&e);
                self.log.push(e);
                if let Some(t) = hit {
                    return t;
                }
            }
        }
        panic!("timeout waiting for {what}; log: {:#?}", self.log.iter().rev().take(20).collect::<Vec<_>>());
    }
}

/// Alice and Bob are contacts with one message between them; Alice's account gets a second
/// device, N, by code, with the history. With `l1`, Bob then writes, and N must receive it too.
fn join(l1: bool, ports: u16, seed: u64) {
    let mut a = node(&format!("a{ports}"), ports, &[], seed);
    let mut b = node(&format!("b{ports}"), ports + 1, &[ports], seed + 1);
    a.tx.send(Command::CreateAccount { display_name: "Alice".into() });
    b.tx.send(Command::CreateAccount { display_name: "Bob".into() });
    a.wait(30, "Alice ready", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    b.wait(30, "Bob ready", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link });
    let conv_b: ConvId = b.wait(400, "contact on Bob's side", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    a.wait(400, "contact on Alice's side", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    b.tx.send(Command::SendText { conv: conv_b, text: "before the link".into(), reply_to: None, preview: None });
    a.wait(60, "Alice receives", |e| if let Event::MessageReceived { item, .. } = e { (item.text == "before the link").then_some(()) } else { None });

    // the new device: no account, joins by code
    // N knows Bob's address as a peer (a LAN neighbour); it dials it only once its account is open
    let mut n = node(&format!("n{ports}"), ports + 2, &[ports + 1], seed + 2);
    n.wait(30, "N started", |e| matches!(e, Event::Started { has_account: false, .. }).then_some(()));
    let t0 = Instant::now();
    a.tx.send(Command::LinkDevice);
    let code: Secret = a.wait(30, "the code", |e| if let Event::LinkCode { code } = e { Some(code.clone()) } else { None });
    n.tx.send(Command::JoinWithCode { code: code.clone(), label: "phone".into() });
    // the stand-in's point 2: while the link is under way, no account is made another way
    n.tx.send(Command::CreateAccount { display_name: "Mallory".into() });
    n.tx.send(Command::JoinWithCode { code, label: "again".into() });
    for what in ["CreateAccount", "a second JoinWithCode"] {
        n.wait(30, what, |e| matches!(e, Event::Error { kind: hp_node::api::ErrorKind::Busy, .. }).then_some(()));
        let i = n.log.iter().position(|e| matches!(e, Event::Error { kind: hp_node::api::ErrorKind::Busy, .. })).unwrap();
        n.log.remove(i);
    }
    let digits = n.wait(60, "digits on N", |e| if let Event::LinkDigits { digits } = e { Some(*digits) } else { None });
    a.tx.send(Command::ConfirmLink { digits, copy_history: true, auth: hp_node::api::Secret::new("any".into()) });
    let name = n.wait(60, "the account on N", |e| if let Event::LinkAccount { account_name, .. } = e { Some(account_name.clone()) } else { None });
    assert_eq!(name, "Alice");
    n.tx.send(Command::ConfirmJoin { accept: true });
    a.wait(60, "device added on E", |e| matches!(e, Event::DeviceAdded { .. }).then_some(()));
    n.wait(60, "N's account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    n.wait(60, "history on N", |e| matches!(e, Event::HistoryCopied { complete: true, .. }).then_some(()));
    a.wait(60, "N confirmed on E", |e| matches!(e, Event::LinkDone { device: Some(_) }).then_some(()));
    eprintln!("linked with history in {:.1} s", t0.elapsed().as_secs_f64());
    // the copied conversation is on N
    n.tx.send(Command::ListConversations);
    let convs = n.wait(30, "N's conversations", |e| if let Event::Conversations(v) = e { Some(v.clone()) } else { None });
    assert_eq!(convs.len(), 1, "{convs:?}");
    n.tx.send(Command::LoadMessages { conv: convs[0].conv, limit: 10 });
    let msgs = n.wait(30, "N's messages", |e| if let Event::Messages { items, .. } = e { Some(items.clone()) } else { None });
    assert!(msgs.iter().any(|m| m.text == "before the link"), "{msgs:?}");
    assert!(!a.log.iter().any(|e| matches!(e, Event::LinkFailed { .. })));
    if !l1 {
        return;
    }
    // L1: Bob's next message reaches both of Alice's devices (he has the published manifest and
    // N's prekey record; N's only link is to E, which carries for it)
    let t1 = Instant::now();
    b.tx.send(Command::SendText { conv: conv_b, text: "after the link".into(), reply_to: None, preview: None });
    a.wait(60, "E receives", |e| if let Event::MessageReceived { item, .. } = e { (item.text == "after the link").then_some(()) } else { None });
    n.wait(90, "N receives", |e| if let Event::MessageReceived { item, .. } = e { (item.text == "after the link").then_some(()) } else { None });
    eprintln!("Bob's message on N after {:.1} s", t1.elapsed().as_secs_f64());
}

#[test]
fn a_new_device_joins_by_code_with_history() {
    join(false, 47301, 31);
}

/// L1, one contact: Bob's next message reaches N. Needs 6b's rule A (E forwards to N what a
/// contact sends between N's commit point and that device's ack of the new manifest) and the
/// helper's set-up hold in `hp-session` (N's set-up can reach Bob before the manifest listing N,
/// and is refused there as `UnknownInitiator`). Enabled when both land (orch, 2026-12-17).
#[test]
fn l1_the_contacts_next_message_reaches_the_new_device() {
    join(true, 47311, 41);
}

/// The stand-in's point 1: a join stopped after `Stored` leaves `<dir>.creating-<hex>`; the next
/// start without an account removes it, and the node starts with no account.
#[test]
fn a_leftover_temporary_directory_is_removed_at_the_next_start() {
    let dir = std::env::temp_dir().join(format!("hp-node-link-left-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let leftover = PathBuf::from(format!("{}.creating-00112233445566ff", dir.display()));
    std::fs::create_dir_all(leftover.join("inner")).unwrap();
    std::fs::write(leftover.join("main.db"), b"half written").unwrap();
    let mut n = node("left", 47321, &[], 51);
    assert_eq!(n.dir, dir);
    n.wait(30, "started", |e| matches!(e, Event::Started { has_account: false, .. }).then_some(()));
    assert!(!leftover.exists(), "removed at start");
    assert!(!dir.join(hp_store::MAIN_DB).exists());
}

/// The stand-in's table (issue #1, 7945506131): both devices' LAN identities would change every
/// two seconds. A change closes the link the session runs on five seconds later, and the code's
/// hints name an endpoint that is then gone: E and N hold theirs while the link is under way. The
/// user takes `pause` at one step, long enough for a change and the end of the old link.
fn link_with_a_pause(at: &str, pause: Duration, ports: u16, seed: u64) {
    let every = Duration::from_secs(2);
    let pause = |step: &str| {
        if step == at {
            std::thread::sleep(pause);
        }
    };
    let mut a = node_rotating(&format!("ra{ports}"), ports, &[], seed, every);
    a.tx.send(Command::CreateAccount { display_name: "Alice".into() });
    a.wait(30, "Alice ready", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    let mut n = node_rotating(&format!("rn{ports}"), ports + 1, &[], seed + 1, every);
    n.wait(30, "N started", |e| matches!(e, Event::Started { has_account: false, .. }).then_some(()));
    a.tx.send(Command::LinkDevice);
    let code: Secret = a.wait(30, "the code", |e| if let Event::LinkCode { code } = e { Some(code.clone()) } else { None });
    pause("the code is shown");
    n.tx.send(Command::JoinWithCode { code, label: "phone".into() });
    let digits = n.wait(60, "digits on N", |e| if let Event::LinkDigits { digits } = e { Some(*digits) } else { None });
    pause("the digits are typed");
    a.tx.send(Command::ConfirmLink { digits, copy_history: true, auth: hp_node::api::Secret::new("any".into()) });
    n.wait(60, "the account on N", |e| matches!(e, Event::LinkAccount { .. }).then_some(()));
    pause("the account is confirmed");
    n.tx.send(Command::ConfirmJoin { accept: true });
    n.wait(60, "history on N", |e| matches!(e, Event::HistoryCopied { complete: true, .. }).then_some(()));
    a.wait(60, "N confirmed on E", |e| matches!(e, Event::LinkDone { device: Some(_) }).then_some(()));
    for (who, log) in [("E", &a.log), ("N", &n.log)] {
        assert!(!log.iter().any(|e| matches!(e, Event::LinkFailed { .. })), "{who}, a pause while {at}: {log:?}");
    }
}

#[test]
fn a_link_outlasts_the_lan_identity_while_the_code_is_shown() {
    link_with_a_pause("the code is shown", Duration::from_secs(4), 47331, 61);
}

#[test]
fn a_link_outlasts_the_lan_identity_while_the_digits_are_typed() {
    link_with_a_pause("the digits are typed", Duration::from_secs(9), 47341, 63);
}

#[test]
fn a_link_outlasts_the_lan_identity_while_the_account_is_confirmed() {
    link_with_a_pause("the account is confirmed", Duration::from_secs(9), 47351, 65);
}

/// For the delivery on a LAN (issue #1, 7952089202, point 3): how much of the manifest that a
/// link publishes a contact has some time later (`DL_SECS`, 27 by default), and what its sender
/// still holds for it. Three nodes over loopback, each linked to the others; E and the contact write
/// all the time. Prints a table and checks nothing. With `HP_NODE_TRACE=1` each node also prints
/// the bundles it refuses ("token bucket").
#[test]
#[ignore = "a measurement, run with --ignored --nocapture"]
fn how_much_of_the_manifest_the_contact_has() {
    use hp_wire::session::Envelope;
    use std::collections::BTreeMap;
    let p = [47361u16, 47362, 47363];
    let mut a = node("lda", p[0], &[p[1], p[2]], 71);
    let mut b = node("ldb", p[1], &[p[0], p[2]], 72);
    for (x, name) in [(&mut a, "Alice"), (&mut b, "Bob")] {
        x.tx.send(Command::CreateAccount { display_name: name.into() });
        x.wait(30, "ready", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link });
    let added = |e: &Event| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None };
    let (ca, cb) = (a.wait(120, "contact at Alice", added), b.wait(120, "contact at Bob", added));
    let mut n = node("ldn", p[2], &[p[0], p[1]], 73);
    n.wait(30, "N started", |e| matches!(e, Event::Started { .. }).then_some(()));
    a.tx.send(Command::LinkDevice);
    let code: Secret = a.wait(30, "the code", |e| if let Event::LinkCode { code } = e { Some(code.clone()) } else { None });
    n.tx.send(Command::JoinWithCode { code, label: "phone".into() });
    let digits = n.wait(60, "digits", |e| if let Event::LinkDigits { digits } = e { Some(*digits) } else { None });
    a.tx.send(Command::ConfirmLink { digits, copy_history: false, auth: hp_node::api::Secret::new("any".into()) });
    n.wait(60, "the account", |e| matches!(e, Event::LinkAccount { .. }).then_some(()));
    n.tx.send(Command::ConfirmJoin { accept: true });
    a.wait(60, "device added", |e| matches!(e, Event::DeviceAdded { .. }).then_some(()));
    let end = Instant::now() + Duration::from_secs(std::env::var("DL_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(27));
    let mut k = 0;
    while Instant::now() < end {
        for (x, c) in [(&a, ca), (&b, cb)] {
            x.tx.send(Command::SendText { conv: c, text: format!("m{k}"), reply_to: None, preview: None });
        }
        k += 1;
        std::thread::sleep(Duration::from_millis(500));
    }
    for x in [&mut a, &mut b] {
        x.tx.send(Command::Shutdown);
        x.wait(30, "stopped", |e| matches!(e, Event::Stopped).then_some(()));
    }
    let open = |x: &Node, seed| hp_store::Store::open(&x.dir, &mut InMemoryVault::new(&mut TestRng::seeded(seed)), &mut NoAuth).unwrap();
    let (sa, sb) = (open(&a, 71), open(&b, 72));
    let own: Vec<u8> = sa.conn().query_row("SELECT account_id FROM account", [], |r| r.get(0)).unwrap();
    let version = |s: &hp_store::Store| -> i64 { s.conn().query_row("SELECT version FROM manifest WHERE account_id = ?1", [&own], |r| r.get(0)).unwrap() };
    println!("the contact has the new manifest: {}", version(&sa) == version(&sb));
    // by object (its content id): its pieces, those E still holds for the contact, those it has
    let mut objects: BTreeMap<[u8; 16], (u16, usize, i64)> = BTreeMap::new();
    let mut st = sa.conn().prepare("SELECT envelope FROM outbox WHERE to_account != ?1").unwrap();
    let rows: Vec<Vec<u8>> = st.query_map([&own], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect();
    let mut others = 0;
    for e in &rows {
        match Envelope::decode(e) {
            Ok(Envelope::Chunk(c)) => {
                let o = objects.entry(c.content_id).or_insert((c.count, 0, 0));
                o.1 += 1;
                o.2 = sb.conn().query_row("SELECT count(*) FROM held_chunk WHERE content_id = ?1", [&c.content_id[..]], |r| r.get(0)).unwrap();
            }
            _ => others += 1,
        }
    }
    // (a piece has no ack, so E keeps its row until it expires, delivered or not)
    println!("| object of | E still holds for the contact | the contact has of an unfinished one |");
    println!("|---|---|---|");
    for (count, held, has) in objects.values() {
        println!("| {count} pieces | {held} | {has} |");
    }
    println!("and {others} other envelopes of E's for the contact");
}

/// `code` with other addresses in it (a code names up to four; the user's PC may list a VPN's or a
/// virtual adapter's first).
fn with_hints(code: &Secret, hints: &[SocketAddr]) -> Secret {
    let mut c = code.with_secret(|t| hp_wire::devlink::LinkCode::from_text(t).unwrap());
    c.hints = hints
        .iter()
        .map(|a| match a.ip() {
            IpAddr::V4(ip) => hp_wire::devlink::LinkHint::V4 { addr: ip.octets(), port: a.port() },
            IpAddr::V6(ip) => hp_wire::devlink::LinkHint::V6 { addr: ip.octets(), port: a.port() },
        })
        .collect();
    Secret::new(c.to_text().unwrap().to_string())
}

fn local(port: u16) -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)
}

/// E with an account and its code.
fn e_with_code(name: &str, port: u16, seed: u64) -> (Node, Secret) {
    let mut a = node(name, port, &[], seed);
    a.tx.send(Command::CreateAccount { display_name: "Alice".into() });
    a.wait(30, "Alice ready", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    a.tx.send(Command::LinkDevice);
    let code = a.wait(30, "the code", |e| if let Event::LinkCode { code } = e { Some(code.clone()) } else { None });
    (a, code)
}

/// N joins by `code`: the time until it shows the digits. Then the link is finished.
fn join_by(a: &mut Node, n: &mut Node, code: Secret) -> Duration {
    n.wait(30, "N started", |e| matches!(e, Event::Started { has_account: false, .. }).then_some(()));
    let t = Instant::now();
    n.tx.send(Command::JoinWithCode { code, label: "phone".into() });
    let digits = n.wait(60, "digits on N", |e| if let Event::LinkDigits { digits } = e { Some(*digits) } else { None });
    let took = t.elapsed();
    a.tx.send(Command::ConfirmLink { digits, copy_history: true, auth: hp_node::api::Secret::new(PASSPHRASE.into()) });
    n.wait(60, "the account on N", |e| matches!(e, Event::LinkAccount { .. }).then_some(()));
    n.tx.send(Command::ConfirmJoin { accept: true });
    n.wait(60, "history on N", |e| matches!(e, Event::HistoryCopied { complete: true, .. }).then_some(()));
    a.wait(60, "N confirmed on E", |e| matches!(e, Event::LinkDone { device: Some(_) }).then_some(()));
    for (who, log) in [("E", &a.log), ("N", &n.log)] {
        assert!(!log.iter().any(|e| matches!(e, Event::LinkFailed { .. } | Event::LinkCodeAttacked)), "{who}: {log:?}");
    }
    took
}

/// Two addresses that nobody answers at stand before E's in the code: N does not wait for them.
#[test]
fn dead_addresses_before_the_real_one_cost_no_wait() {
    let (mut a, code) = e_with_code("hda", 47371, 81);
    // bound, so that nothing answers at all, not even with an error
    let dead: Vec<std::net::UdpSocket> = (0..2).map(|_| std::net::UdpSocket::bind("127.0.0.1:0").unwrap()).collect();
    let mut hints: Vec<SocketAddr> = dead.iter().map(|s| s.local_addr().unwrap()).collect();
    hints.push(local(47371));
    let mut n = node("hdn", 47372, &[], 82);
    let took = join_by(&mut a, &mut n, with_hints(&code, &hints));
    eprintln!("digits after {took:?}, the third address being E's");
    assert!(took < Duration::from_secs(3), "{took:?}");
}

/// E is reached at two of its addresses at once: one session, and the code is not taken for one
/// that two devices know (`CodeSeenTwice`).
#[test]
fn two_addresses_of_one_device_make_one_session() {
    let mut a = {
        let dir = std::env::temp_dir().join(format!("hp-node-link-hta-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = Config::new(dir.clone());
        cfg.discovery = false;
        cfg.port = 47381;
        cfg.lan = Some(["127.0.0.1", "127.0.0.2"].map(|x| hp_platform::LanIf { name: "test".into(), addr: x.parse().unwrap(), default_route: false }).to_vec());
        cfg.rotation = Duration::from_secs(3600);
        started(cfg, 83)
    };
    a.tx.send(Command::CreateAccount { display_name: "Alice".into() });
    a.wait(30, "Alice ready", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    a.tx.send(Command::LinkDevice);
    let code = a.wait(30, "the code", |e| if let Event::LinkCode { code } = e { Some(code.clone()) } else { None });
    assert_eq!(code.with_secret(|t| hp_wire::devlink::LinkCode::from_text(t).unwrap()).hints.len(), 2, "control: both are in the code");
    let mut n = node("htn", 47382, &[], 84);
    join_by(&mut a, &mut n, code);
}

/// The first address belongs to another device of the network that runs the app too: it answers
/// the link and not the code. N goes on with E's.
#[test]
fn another_device_at_the_first_address_does_not_end_the_link() {
    let (mut a, code) = e_with_code("hwa", 47391, 85);
    let mut c = node("hwc", 47392, &[], 86);
    c.tx.send(Command::CreateAccount { display_name: "Carol".into() });
    c.wait(30, "Carol ready", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    let mut n = node("hwn", 47393, &[], 87);
    let took = join_by(&mut a, &mut n, with_hints(&code, &[local(47392), local(47391)]));
    eprintln!("digits after {took:?}, the first address being another device's");
    assert!(took < Duration::from_secs(13), "{took:?}");
}

/// The passphrase of the devices of [`as_the_app`], whose vault asks for it: also for a link
/// (`ConfirmLink`, M5a §3.5).
const PASSPHRASE: &str = "a passphrase";

/// A node as the app starts it (`hp_api::start`): `Config::new`'s own settings, so it listens on
/// every address, uses the interfaces the PC has, finds others by mDNS and changes its LAN identity on
/// time; and the passphrase vault. Only the port, the peers and the internet stay unset, as there.
fn as_the_app(name: &str) -> Node {
    let dir = std::env::temp_dir().join(format!("hp-node-link-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let plat = Platform {
        vault: Box::new(hp_platform::PassphraseVault),
        auth: Box::new(hp_platform::FixedAuth::new(PASSPHRASE)),
        power: Arc::new(SimulatedPower::full()),
        lan_interfaces: Box::new(DefaultLanInterfaces),
        clock: Arc::new(SystemClock),
        rng: Box::new(hp_link::rng::OsRng),
        net: Arc::new(hp_node::preview::OsNet),
        internet: Arc::new(hp_node::ProductionNet),
    };
    let (tx, rx) = start(Config::new(dir.clone()), plat).unwrap();
    Node { tx, rx, log: Vec::new(), dir }
}

/// Whether this machine has a LAN to test on. Says so when it has none; prints no address.
fn has_lan(test: &str) -> bool {
    use hp_platform::LanInterfaces;
    let ok = DefaultLanInterfaces.list().iter().any(|i| match i.addr {
        IpAddr::V4(a) => a.is_private(),
        IpAddr::V6(_) => false,
    });
    if !ok {
        println!("SKIPPED {test}: this machine has no LAN interface");
    }
    ok
}

/// With the app's own settings, over this PC's own LAN address: Alice and Bob become contacts,
/// Alice links N with the history, and then N and Bob find each other without a restart of N.
#[test]
fn a_link_with_the_apps_own_settings_over_the_real_lan() {
    if !has_lan("a_link_with_the_apps_own_settings_over_the_real_lan") {
        return;
    }
    let (mut a, mut b) = (as_the_app("rla"), as_the_app("rlb"));
    for (x, name) in [(&mut a, "Alice"), (&mut b, "Bob")] {
        x.wait(60, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
        x.tx.send(Command::CreateAccount { display_name: name.into() });
        x.wait(120, "ready", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link });
    let added = |e: &Event| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None };
    let conv_b = b.wait(180, "contact at Bob", added);
    a.wait(180, "contact at Alice", added);
    for k in 0..20 {
        b.tx.send(Command::SendText { conv: conv_b, text: format!("before {k}"), reply_to: None, preview: None });
    }
    // all of them: one can come later than the last
    let mut came = std::collections::BTreeSet::new();
    a.wait(120, "all 20 messages", |e| {
        if let Event::MessageReceived { item, .. } = e {
            came.insert(item.text.clone());
        }
        (came.len() == 20).then_some(())
    });

    a.tx.send(Command::LinkDevice);
    let code = a.wait(30, "the code", |e| match e {
        Event::LinkCode { code } => Some(Ok(code.clone())),
        Event::Error { detail, .. } => Some(Err(detail.clone())),
        _ => None,
    });
    let code = code.unwrap_or_else(|e| panic!("no code: {e}"));
    let mut n = as_the_app("rln");
    let took = join_by(&mut a, &mut n, code);
    println!("digits after {:.2} s over the real LAN", took.as_secs_f64());
    n.tx.send(Command::ListConversations);
    let conv_n = n.wait(30, "N's conversations", |e| if let Event::Conversations(v) = e { Some(v[0].conv) } else { None });
    n.tx.send(Command::LoadMessages { conv: conv_n, limit: 50 });
    let items = n.wait(30, "N's messages", |e| if let Event::Messages { items, .. } = e { Some(items.clone()) } else { None });
    for k in 0..20 {
        assert_eq!(items.iter().filter(|i| i.text == format!("before {k}")).count(), 1, "message {k} of the history");
    }
    // E goes. The links N and Bob have after that (E's old ones end within 5 s of its identity
    // change) are to each other: they found each other by mDNS
    a.tx.send(Command::Shutdown);
    a.wait(30, "E stopped", |e| matches!(e, Event::Stopped).then_some(()));
    let links = |x: &mut Node| {
        while let Some(e) = x.rx.recv_timeout(Duration::from_millis(1)) {
            x.log.push(e);
        }
        x.log.iter().rev().find_map(|e| if let Event::LinkStateChanged { lan_links } = e { Some(*lan_links) } else { None }).unwrap_or(0)
    };
    std::thread::sleep(Duration::from_secs(12));
    let end = Instant::now() + Duration::from_secs(40);
    while (links(&mut n) == 0 || links(&mut b) == 0) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(500));
    }
    assert!(links(&mut n) > 0 && links(&mut b) > 0, "N and Bob have not found each other: N has {} links, Bob {}", links(&mut n), links(&mut b));
}
