//! Two in-process nodes on loopback (M3 spec §10.1): account, single-use invite over the LAN path
//! (V8), the request, the manifest / prekey / address-key-set exchange, then messages both ways.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hp_crypto::test_rng::TestRng;
use hp_node::api::{Command, ConvId, Event};
use hp_node::power::{SimulatedPower, SystemClock};
use hp_node::{start, CommandSender, Config, EventReceiver, Platform};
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
    let dir = std::env::temp_dir().join(format!("hp-node-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    let mut cfg = Config::new(dir.clone());
    cfg.discovery = false;
    cfg.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
    cfg.port = port;
    cfg.label = name.to_string();
    cfg.lan = Some(Vec::new());
    cfg.rotation = Duration::from_secs(3600);
    if let Some(p) = peer {
        cfg.peers.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), p));
    }
    let mut r = TestRng::seeded(seed);
    let plat = Platform {
        vault: Box::new(InMemoryVault::new(&mut r)),
        auth: Box::new(NoAuth),
        power: Arc::new(SimulatedPower::full()),
        lan_interfaces: Box::new(DefaultLanInterfaces),
        clock: Arc::new(SystemClock),
        rng: Box::new(hp_link::rng::OsRng),
    };
    let (tx, rx) = start(cfg, plat).unwrap();
    Node { tx, rx, log: Vec::new(), dir }
}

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
    let mut a = node("a", 47101, None, 1);
    let mut b = node("b", 47102, Some(47101), 2);
    a.tx.send(Command::CreateAccount { display_name: "Alice".into() });
    b.tx.send(Command::CreateAccount { display_name: "Bob".into() });
    a.wait(30, "Alice ready", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    b.wait(30, "Bob ready", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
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
    a.wait(30, "Alice ready", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    b.wait(30, "Bob ready", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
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
    n.wait(10, "stats", |e| if let Event::Stats { outbox, built, flow_sent } = e { Some((*outbox, *built, *flow_sent)) } else { None })
}

#[test]
fn message_features_end_to_end() {
    use hp_node::api::{Delivery, MessageId, Setting};
    let (mut a, mut b, ca, cb) = contacts(47111, 47112, 11);
    // text + delivered receipt
    a.log.clear();
    b.log.clear();
    a.tx.send(Command::SendText { conv: ca, text: "first".into(), reply_to: None, preview: None });
    let m1: MessageId = b.wait(60, "Bob receives first", |e| if let Event::MessageReceived { item, .. } = e { (item.text == "first").then_some(item.id) } else { None });
    a.wait(60, "delivered receipt", |e| matches!(e, Event::MessageStateChanged { id, state: Delivery::Delivered, .. } if *id == m1).then_some(()));
    // reply renders with its excerpt
    b.tx.send(Command::SendText { conv: cb, text: "answer".into(), reply_to: Some(m1), preview: None });
    let (rt, ex) = a.wait(60, "reply", |e| if let Event::MessageReceived { item, .. } = e { item.reply_to.clone() } else { None });
    assert_eq!((rt, ex.as_str()), (m1, "first"));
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
