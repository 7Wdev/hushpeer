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
    a.tx.send(Command::ConfirmLink { digits, copy_history: true });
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
#[ignore = "needs 6b rule A and the set-up hold"]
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
    a.tx.send(Command::ConfirmLink { digits, copy_history: true });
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
    a.tx.send(Command::ConfirmLink { digits, copy_history: false });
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
