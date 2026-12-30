//! `Event::Stopped` means the node is closed: its databases are too, so a caller may copy, move or
//! open the directory again at once (the crash test copies it; a copy taken while SQLite was
//! still removing its `-wal` and `-shm` files failed).

use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hp_node::api::{Command, Event, Secret};
use hp_node::power::{SimulatedPower, SystemClock};
use hp_node::{start, CommandSender, Config, EventReceiver, Platform};
use hp_platform::{DefaultLanInterfaces, FixedAuth, PassphraseVault};

fn node(dir: &Path) -> (CommandSender, EventReceiver) {
    let mut cfg = Config::new(dir.to_path_buf());
    cfg.discovery = false;
    cfg.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
    cfg.port = 0;
    cfg.lan = Some(Vec::new());
    let plat = Platform {
        vault: Box::new(PassphraseVault),
        auth: Box::new(FixedAuth::new("stop test passphrase")),
        power: Arc::new(SimulatedPower::full()),
        lan_interfaces: Box::new(DefaultLanInterfaces),
        clock: Arc::new(SystemClock),
        rng: Box::new(hp_link::rng::OsRng),
        net: Arc::new(hp_node::preview::OsNet),
        internet: Arc::new(hp_node::ProductionNet),
    };
    start(cfg, plat).expect("start")
}

fn wait(rx: &mut EventReceiver, what: &str, mut f: impl FnMut(&Event) -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while Instant::now() < end {
        if rx.recv_timeout(Duration::from_millis(100)).is_some_and(|e| f(&e)) {
            return;
        }
    }
    panic!("timeout waiting for {what}");
}

/// SQLite removes a database's `-wal` and `-shm` when its last connection closes, so none is left
/// once the store is closed.
#[test]
fn the_store_is_closed_when_the_node_reports_stopped() {
    let dir = std::env::temp_dir().join(format!("hp-node-stop-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut open = Vec::new();
    for round in 0..8 {
        let (tx, mut rx) = node(&dir);
        wait(&mut rx, "Started", |e| matches!(e, Event::Started { .. }));
        if round == 0 {
            tx.send(Command::CreateAccount { display_name: "A".into() });
            wait(&mut rx, "AccountReady", |e| matches!(e, Event::AccountReady { .. }));
        }
        tx.send(Command::Shutdown);
        wait(&mut rx, "Stopped", |e| matches!(e, Event::Stopped));
        let left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with("-wal") || n.ends_with("-shm")).collect();
        if !left.is_empty() {
            open.push((round, left));
        }
        // let the engine thread end before the next round opens the directory
        std::thread::sleep(Duration::from_millis(300));
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(open.is_empty(), "still open at Stopped: {open:?}");
}

/// What a stopped node may not leave open or behind: `-wal` and `-shm` files in `dir`, and the
/// temporary directories (`<dir>.creating-…`) of a store being made.
fn left(dir: &Path) -> Vec<String> {
    let in_dir = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with("-wal") || n.ends_with("-shm"));
    in_dir.chain(creating(dir)).collect()
}

fn creating(dir: &Path) -> Vec<String> {
    let name = format!("{}.creating-", dir.file_name().unwrap().to_string_lossy());
    std::fs::read_dir(dir.parent().unwrap()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with(&name)).collect()
}

/// A device link up to the join accepted on N: E's and N's nodes.
fn linking(e_dir: &Path, n_dir: &Path) -> ((CommandSender, EventReceiver), (CommandSender, EventReceiver)) {
    let (etx, mut erx) = node(e_dir);
    etx.send(Command::CreateAccount { display_name: "A".into() });
    wait(&mut erx, "AccountReady", |e| matches!(e, Event::AccountReady { .. }));
    let (ntx, mut nrx) = node(n_dir);
    etx.send(Command::LinkDevice);
    let mut code: Option<Secret> = None;
    wait(&mut erx, "the code", |e| {
        if let Event::LinkCode { code: c } = e {
            code = Some(c.clone());
        }
        code.is_some()
    });
    ntx.send(Command::JoinWithCode { code: code.unwrap(), label: "phone".into() });
    let mut digits = 0;
    wait(&mut nrx, "the digits", |e| {
        if let Event::LinkDigits { digits: d } = e {
            digits = *d;
        }
        digits != 0
    });
    etx.send(Command::ConfirmLink { digits, copy_history: true, auth: hp_node::api::Secret::new("stop test passphrase".into()) });
    wait(&mut nrx, "the account", |e| matches!(e, Event::LinkAccount { .. }));
    ntx.send(Command::ConfirmJoin { accept: true });
    ((etx, erx), (ntx, nrx))
}

/// M5a 6c: a node that stops in the middle of a link holds a second store, the one being made for
/// the new device, not yet renamed into place. `Stopped` means that one is closed too, and since a
/// link does not go on after a restart, it is deleted: it holds the account's keys.
#[test]
fn a_link_under_way_is_closed_when_the_node_reports_stopped() {
    let base = std::env::temp_dir().join(format!("hp-node-stop-link-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let (e_dir, n_dir) = (base.join("e"), base.join("n"));
    let ((etx, mut erx), (ntx, mut nrx)) = linking(&e_dir, &n_dir);
    // N has the whole state and is writing its store; E goes before N's `Stored` reaches it, so N
    // keeps the store and waits to resume
    let end = Instant::now() + Duration::from_secs(60);
    while creating(&n_dir).is_empty() {
        assert!(Instant::now() < end, "N never made its store");
        std::thread::sleep(Duration::from_millis(1));
    }
    etx.send(Command::Shutdown);
    wait(&mut erx, "E stopped", |e| matches!(e, Event::Stopped));
    assert_eq!(left(&e_dir), Vec::<String>::new(), "E");
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(creating(&n_dir).len(), 1, "control: N holds the store it made");
    ntx.send(Command::Shutdown);
    wait(&mut nrx, "N stopped", |e| {
        assert!(!matches!(e, Event::LinkDone { .. }), "control: E did not confirm");
        matches!(e, Event::Stopped)
    });
    let l = left(&n_dir);
    std::thread::sleep(Duration::from_millis(300));
    let _ = std::fs::remove_dir_all(&base);
    assert_eq!(l, Vec::<String>::new(), "N, at Stopped");
}
