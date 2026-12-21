//! `Event::Stopped` means the node is closed: its databases are too, so a caller may copy, move or
//! open the directory again at once (the crash test copies it; a copy taken while SQLite was
//! still removing its `-wal` and `-shm` files failed).

use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hp_node::api::{Command, Event};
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
