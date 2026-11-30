//! `hp-api` headless (M3 spec §14 item 10): two nodes started with `hp_api::start` (the passphrase
//! vault, as in production) and driven through commands and events only.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hp_api::{Command, CommandSender, Delivery, Event, EventReceiver, NodeOptions};

struct N {
    tx: CommandSender,
    rx: EventReceiver,
}

fn opts(dir: &Path, port: u16, peer: Option<u16>) -> NodeOptions {
    NodeOptions {
        dir: dir.to_path_buf(),
        passphrase: "headless test passphrase".into(),
        mobile: false,
        power: None,
        peers: peer.map(|p| SocketAddr::from(([127, 0, 0, 1], p))).into_iter().collect(),
        discovery: false,
        port,
        label: format!("api{port}"),
    }
}

fn start(dir: &Path, port: u16, peer: Option<u16>) -> N {
    let (tx, rx) = hp_api::start(opts(dir, port, peer)).expect("start");
    N { tx, rx }
}

impl N {
    fn wait<T>(&mut self, secs: u64, what: &str, mut f: impl FnMut(&Event) -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if let Some(e) = self.rx.recv_timeout(Duration::from_millis(100)) {
                if matches!(e, Event::Error { .. } | Event::LinkStateChanged { .. }) {
                    eprintln!("[{what}] {e:?}");
                }
                if let Some(t) = f(&e) {
                    return t;
                }
            }
        }
        panic!("timeout waiting for {what}");
    }

    fn stop(mut self) {
        self.tx.send(Command::Shutdown);
        self.wait(30, "Stopped", |e| matches!(e, Event::Stopped).then_some(()));
    }
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hp-api-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn two_nodes_through_the_api_only() {
    let (da, db) = (tmp("a"), tmp("b"));
    let mut a = start(&da, 47171, None);
    let mut b = start(&db, 47172, Some(47171));
    assert!(!a.wait(30, "Started", |e| if let Event::Started { has_account, api_version, .. } = e { Some((*has_account, *api_version)) } else { None }).0);
    b.wait(30, "Started", |e| matches!(e, Event::Started { .. }).then_some(()));
    a.tx.send(Command::CreateAccount { display_name: "Alice".into() });
    b.tx.send(Command::CreateAccount { display_name: "Bob".into() });
    a.wait(60, "AccountReady", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    b.wait(60, "AccountReady", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "InviteCreated", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    b.tx.send(Command::OpenInvite { link });
    let cb = b.wait(120, "ContactAdded (Bob)", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    let ca = a.wait(120, "ContactAdded (Alice)", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    // a message each way, with the sender's delivery state
    a.tx.send(Command::SendText { conv: ca, text: "hi Bob".into(), reply_to: None, preview: None });
    let m1 = b.wait(60, "Bob receives", |e| if let Event::MessageReceived { item, .. } = e { (item.text == "hi Bob").then_some(item.id) } else { None });
    a.wait(60, "delivered at Alice", |e| matches!(e, Event::MessageStateChanged { id, state: Delivery::Delivered, .. } if *id == m1).then_some(()));
    b.tx.send(Command::SendText { conv: cb, text: "hi Alice".into(), reply_to: None, preview: None });
    a.wait(60, "Alice receives", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == "hi Alice").then_some(()));
    // restart Alice: the account reopens under the same passphrase, the history is kept
    a.stop();
    // Bob's engine keeps answering while its only peer is gone
    let t = Instant::now();
    b.tx.send(Command::Stats);
    b.wait(10, "Stats from Bob with Alice down", |e| matches!(e, Event::Stats { .. }).then_some(()));
    eprintln!("Bob answered in {:?}", t.elapsed());
    // without mDNS in the test, the restarted node dials Bob itself (a clean shutdown is not
    // redialed; in production mDNS announces the restarted node)
    let mut a = start(&da, 47171, Some(47172));
    assert!(a.wait(30, "Started", |e| if let Event::Started { has_account, .. } = e { Some(*has_account) } else { None }));
    a.tx.send(Command::LoadMessages { conv: ca, limit: 10 });
    let texts = a.wait(30, "Messages", |e| if let Event::Messages { items, .. } = e { Some(items.iter().map(|i| i.text.clone()).collect::<Vec<_>>()) } else { None });
    assert!(texts.contains(&"hi Bob".to_string()) && texts.contains(&"hi Alice".to_string()), "{texts:?}");
    // and still talks to Bob
    b.tx.send(Command::SendText { conv: cb, text: "after restart".into(), reply_to: None, preview: None });
    a.wait(120, "message after restart", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == "after restart").then_some(()));
    a.stop();
    b.stop();
    let _ = std::fs::remove_dir_all(&da);
    let _ = std::fs::remove_dir_all(&db);
}

#[test]
fn a_wrong_passphrase_does_not_open_the_account() {
    let d = tmp("pw");
    let mut a = start(&d, 47173, None);
    a.wait(30, "Started", |e| matches!(e, Event::Started { .. }).then_some(()));
    a.tx.send(Command::CreateAccount { display_name: "Alice".into() });
    a.wait(60, "AccountReady", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    a.stop();
    let mut o = opts(&d, 47173, None);
    o.passphrase = "a different passphrase".into();
    match hp_api::start(o) {
        Err(_) => {}
        Ok((tx, rx)) => {
            let mut n = N { tx, rx };
            n.wait(30, "an error, never AccountReady", |e| match e {
                Event::AccountReady { .. } => panic!("opened with the wrong passphrase"),
                Event::Error { .. } => Some(()),
                _ => None,
            });
            n.stop();
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

fn start_peers(dir: &Path, port: u16, peers: &[u16]) -> N {
    let mut o = opts(dir, port, None);
    o.peers = peers.iter().map(|p| SocketAddr::from(([127, 0, 0, 1], *p))).collect();
    let (tx, rx) = hp_api::start(o).expect("start");
    N { tx, rx }
}

/// M3 spec §5.2: a relay's carried bundles are persisted (`relay.db`) and restored at start.
/// A and C are contacts; C goes away; A's message for C reaches only B; A goes away; B restarts;
/// C comes back linked only to B and receives the message from B's restored copy.
#[test]
fn a_carried_bundle_survives_the_relays_restart() {
    let (da, db, dc) = (tmp("ra"), tmp("rb"), tmp("rc"));
    let mut a = start_peers(&da, 47191, &[]);
    let mut c = start_peers(&dc, 47193, &[47191]);
    for (n, name) in [(&mut a, "A"), (&mut c, "C")] {
        n.wait(30, "Started", |e| matches!(e, Event::Started { .. }).then_some(()));
        n.tx.send(Command::CreateAccount { display_name: name.into() });
        n.wait(60, "AccountReady", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.wait(30, "InviteCreated", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    c.tx.send(Command::OpenInvite { link });
    c.wait(120, "contact C", |e| matches!(e, Event::ContactAdded { .. }).then_some(()));
    let ca = a.wait(120, "contact A", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    c.stop();
    // B links to A only; A's message for C can go nowhere but to B
    let mut b = start_peers(&db, 47192, &[47191]);
    b.wait(30, "Started", |e| matches!(e, Event::Started { .. }).then_some(()));
    b.tx.send(Command::CreateAccount { display_name: "B".into() });
    b.wait(60, "AccountReady", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    b.wait(60, "link to A", |e| matches!(e, Event::LinkStateChanged { lan_links: 1 }).then_some(()));
    a.tx.send(Command::SendText { conv: ca, text: "carried across a restart".into(), reply_to: None, preview: None });
    a.wait(120, "carried by B", |e| matches!(e, Event::MessageStateChanged { state: Delivery::Carried, .. }).then_some(()));
    std::thread::sleep(Duration::from_secs(2));
    a.stop();
    b.stop();
    // B restarts (no peers of its own), then C comes back linked to B only
    let mut b = start_peers(&db, 47192, &[]);
    assert!(b.wait(30, "Started", |e| if let Event::Started { has_account, .. } = e { Some(*has_account) } else { None }));
    let mut c = start_peers(&dc, 47193, &[47192]);
    c.wait(30, "Started", |e| matches!(e, Event::Started { .. }).then_some(()));
    c.wait(120, "the message from B's restored copy", |e| matches!(e, Event::MessageReceived { item, .. } if item.text == "carried across a restart").then_some(()));
    b.stop();
    c.stop();
    for d in [&da, &db, &dc] {
        let _ = std::fs::remove_dir_all(d);
    }
}
