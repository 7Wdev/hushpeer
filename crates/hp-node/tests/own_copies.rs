//! The Stand-in's review tests for 6c (2026-12-22), found on two real devices and repeated here
//! over loopback: what a newly linked device has of the messages sent after the link, and two
//! groups of devices on one network.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hp_crypto::test_rng::TestRng;
use hp_node::api::{Command, ConvId, Event, MessageId};
use hp_node::power::{SimulatedPower, SystemClock};
use hp_node::{start, CommandSender, Config, EventReceiver, Platform};
use hp_platform::{DefaultLanInterfaces, InMemoryVault, NoAuth};
use hp_store::Store;
use hp_wire::session::{ctype, ContentObject};

struct Node {
    tx: CommandSender,
    rx: EventReceiver,
    log: Vec<Event>,
    dir: PathBuf,
    seed: u64,
}

fn vault(seed: u64) -> InMemoryVault {
    InMemoryVault::new(&mut TestRng::seeded(seed))
}

fn node(name: &str, port: u16, all: &[u16]) -> Node {
    let dir = std::env::temp_dir().join(format!("hp-node-own-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cfg = Config::new(dir.clone());
    cfg.discovery = false;
    cfg.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
    cfg.port = port;
    cfg.label = name.to_string();
    cfg.lan = Some(Vec::new());
    cfg.rotation = Duration::from_secs(3600);
    cfg.peers = all.iter().filter(|p| **p != port).map(|p| SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), *p)).collect();
    let plat = Platform {
        vault: Box::new(vault(port as u64)),
        auth: Box::new(NoAuth),
        power: Arc::new(SimulatedPower::full()),
        lan_interfaces: Box::new(DefaultLanInterfaces),
        clock: Arc::new(SystemClock),
        rng: Box::new(hp_link::rng::OsRng),
        net: Arc::new(hp_node::preview::OsNet),
        internet: Arc::new(hp_node::ProductionNet),
    };
    let (tx, rx) = start(cfg, plat).unwrap();
    tx.send(Command::Foreground(true));
    Node { tx, rx, log: Vec::new(), dir, seed: port as u64 }
}

impl Node {
    fn pump(&mut self) {
        while let Some(e) = self.rx.recv_timeout(Duration::from_millis(1)) {
            self.log.push(e);
        }
    }

    fn wait<T>(&mut self, secs: u64, what: &str, mut f: impl FnMut(&Event) -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(secs);
        loop {
            self.pump();
            if let Some(t) = self.log.iter().find_map(&mut f) {
                return t;
            }
            assert!(Instant::now() < end, "timeout waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn account(&mut self, name: &str) {
        self.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
        self.tx.send(Command::CreateAccount { display_name: name.into() });
        self.wait(60, "account", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }

    fn text(&self, conv: ConvId, t: String) {
        self.tx.send(Command::SendText { conv, text: t, reply_to: None, preview: None });
    }

    /// Which of `prefix 0..n` arrived from a contact, by the events.
    fn missing(&mut self, prefix: &str, n: usize) -> Vec<usize> {
        self.pump();
        (0..n).filter(|k| !self.log.iter().any(|e| matches!(e, Event::MessageReceived { item, .. } if item.text == format!("{prefix} {k}")))).collect()
    }

    /// Stops the engine; the texts its store holds, each with whether it has an expiry.
    fn stored(mut self) -> Vec<(String, bool)> {
        self.tx.send(Command::Shutdown);
        self.wait(30, "stopped", |e| matches!(e, Event::Stopped).then_some(()));
        let s = Store::open(&self.dir, &mut vault(self.seed), &mut NoAuth).unwrap();
        let v = {
            let mut st = s.conn().prepare("SELECT body, expires_ms IS NOT NULL FROM message").unwrap();
            let rows = st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, bool>(1)?))).unwrap();
            rows.map(Result::unwrap).filter_map(|(b, x)| ContentObject::decode(&b).ok().filter(|o| o.ctype == ctype::TEXT).map(|o| (String::from_utf8_lossy(&o.payload).into_owned(), x))).collect()
        };
        drop(s);
        let _ = std::fs::remove_dir_all(&self.dir);
        v
    }
}

fn contacts(a: &mut Node, b: &mut Node) -> (ConvId, ConvId) {
    a.account("Alice");
    b.account("Bob");
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link });
    let added = |e: &Event| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None };
    (a.wait(90, "contact at Alice", added), b.wait(90, "contact at Bob", added))
}

fn link(e: &mut Node, n: &mut Node) {
    n.wait(30, "N started", |e| matches!(e, Event::Started { .. }).then_some(()));
    e.tx.send(Command::LinkDevice);
    let code = e.wait(30, "code", |e| if let Event::LinkCode { code } = e { Some(code.clone()) } else { None });
    n.tx.send(Command::JoinWithCode { code, label: "phone".into() });
    let digits = n.wait(60, "digits", |e| if let Event::LinkDigits { digits } = e { Some(*digits) } else { None });
    e.tx.send(Command::ConfirmLink { digits, copy_history: true });
    n.wait(60, "account", |e| matches!(e, Event::LinkAccount { .. }).then_some(()));
    n.tx.send(Command::ConfirmJoin { accept: true });
    n.wait(60, "linked", |e| matches!(e, Event::LinkDone { .. }).then_some(()));
}

/// Three nodes on `ports`: Alice's E, Bob, and N, linked.
fn linked(tag: &str, p: [u16; 3]) -> (Node, Node, Node, ConvId, ConvId) {
    let (mut e, mut b, mut n) = (node(&format!("{tag}-e"), p[0], &p), node(&format!("{tag}-b"), p[1], &p), node(&format!("{tag}-n"), p[2], &p));
    let (ca, cb) = contacts(&mut e, &mut b);
    link(&mut e, &mut n);
    (e, b, n, ca, cb)
}

/// What E sends is announced on N, a message deleted for everyone goes from N too, and a
/// disappearing message has its expiry there.
#[test]
fn an_own_message_is_shown_deleted_and_expires_on_the_other_device() {
    let (mut e, _b, mut n, ca, _) = linked("view", [47311, 47312, 47313]);
    // N's session with E is up well before this
    std::thread::sleep(Duration::from_secs(8));
    e.text(ca, "plain".into());
    e.text(ca, "to delete".into());
    let id: MessageId = e.wait(10, "own message", |e| if let Event::MessageChanged { item, .. } = e { (item.text == "to delete").then_some(item.id) } else { None });
    std::thread::sleep(Duration::from_secs(2));
    e.tx.send(Command::Delete { conv: ca, target: id });
    e.tx.send(Command::SetDisappearing { conv: ca, seconds: 3600 });
    std::thread::sleep(Duration::from_secs(1));
    e.text(ca, "to expire".into());
    std::thread::sleep(Duration::from_secs(5));
    n.pump();
    let shown = n.log.iter().any(|e| matches!(e, Event::MessageChanged { item, .. } if item.from_me && item.text == "plain"));
    let s = n.stored();
    let has = |t: &str| s.iter().find(|x| x.0 == t);
    let got = (has("plain").is_some(), shown, has("to delete").is_none(), has("to expire").map(|x| x.1));
    assert_eq!(got, (true, true, true, Some(true)), "on N: (stored, announced, the deleted text is gone, the timed one has its expiry)");
}

/// What E and the contact send in the first seconds after the link reaches N.
#[test]
#[ignore = "must pass before 6c goes to main; waits for the delivery on a LAN, with the Cloud helper: the contact gets the manifest of 54 pieces late or not at all (docs/HANDOFF.md)"]
fn messages_sent_right_after_the_link_reach_the_new_device() {
    let (e, b, mut n, ca, cb) = linked("early", [47321, 47322, 47323]);
    for k in 0..24 {
        e.text(ca, format!("own {k}"));
        b.text(cb, format!("bob {k}"));
        std::thread::sleep(Duration::from_millis(500));
    }
    std::thread::sleep(Duration::from_secs(15));
    let bob = n.missing("bob", 24);
    let s = n.stored();
    let own: Vec<usize> = (0..24).filter(|k| !s.iter().any(|x| x.0 == format!("own {k}"))).collect();
    assert_eq!((own, bob), (vec![], vec![]), "missing on N: (E's messages, the contact's)");
}

/// Two groups on one network, all six devices linked to each other: messages between contacts
/// arrive. Each group's third device is Alice's new one (`join`), or a neighbour of its own.
fn two_groups(join: bool, all: [u16; 6]) {
    let run = |tag: &'static str, p: [u16; 3]| {
        std::thread::spawn(move || {
            let (mut e, mut b, mut n) = (node(&format!("{tag}-e"), p[0], &all), node(&format!("{tag}-b"), p[1], &all), node(&format!("{tag}-n"), p[2], &all));
            let (ca, cb) = contacts(&mut e, &mut b);
            if join {
                link(&mut e, &mut n);
            } else {
                n.account("Carol");
            }
            for k in 0..12 {
                e.text(ca, format!("own {k}"));
                b.text(cb, format!("bob {k}"));
                std::thread::sleep(Duration::from_millis(500));
            }
            std::thread::sleep(Duration::from_secs(25));
            let r = (e.missing("bob", 12), b.missing("own", 12));
            for x in [e, b, n] {
                let _ = x.stored();
            }
            r
        })
    };
    let (g1, g2) = (run(if join { "l1" } else { "g1" }, [all[0], all[1], all[2]]), run(if join { "l2" } else { "g2" }, [all[3], all[4], all[5]]));
    let r = (g1.join().expect("group 1"), g2.join().expect("group 2"));
    assert_eq!(r, ((vec![], vec![]), (vec![], vec![])), "missing 25 s after the last one: per group (at Alice, at Bob)");
}

#[test]
#[ignore = "a separate problem, with the Cloud helper: messages between contacts are held up now and then when two groups share one network, also without a link (docs/HANDOFF.md; issue #1, 7952089202, point 3)"]
fn two_groups_on_one_network_do_not_hold_up_each_other() {
    two_groups(false, [47331, 47332, 47333, 47334, 47335, 47336]);
}

#[test]
#[ignore = "a separate problem, with the Cloud helper: messages between contacts are held up when two groups on one network each link a device (issue #1, 7952089202, point 3)"]
fn two_groups_that_each_linked_a_device_do_not_hold_up_each_other() {
    two_groups(true, [47341, 47342, 47343, 47344, 47345, 47346]);
}
