//! A process that ends while a node runs in it. The engine has a thread of its own, and at the end of a
//! process the libraries it uses clean up under it (SQLCipher's crypto library frees what a page read
//! needs). So nobody may end the process with that thread at work: dropping the [`EventReceiver`]
//! stops the node and waits for it, as `Command::Shutdown` with `Event::Stopped` does.

use std::net::{IpAddr, Ipv4Addr};
use std::process::{Command as Process, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hp_node::api::{Command, Event};
use hp_node::power::{Clock, SimulatedPower, SystemClock};
use hp_node::{start, CommandSender, Config, EventReceiver, Platform};
use hp_platform::{DefaultLanInterfaces, FixedAuth, PassphraseVault};

const HOW: &str = "HP_NODE_TEST_EXIT";
const DIR: &str = "HP_NODE_TEST_EXIT_DIR";

fn node(dir: &std::path::Path) -> (CommandSender, EventReceiver) {
    node_with(dir, Arc::new(SystemClock))
}

fn node_with(dir: &std::path::Path, clock: Arc<dyn Clock>) -> (CommandSender, EventReceiver) {
    let mut cfg = Config::new(dir.to_path_buf());
    cfg.discovery = false;
    cfg.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
    cfg.port = 0;
    cfg.lan = Some(Vec::new());
    let plat = Platform {
        vault: Box::new(PassphraseVault),
        auth: Box::new(FixedAuth::new("exit test passphrase")),
        power: Arc::new(SimulatedPower::full()),
        lan_interfaces: Box::new(DefaultLanInterfaces),
        clock,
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

/// Not a test by itself: what each process of the tests below does. It gives the engine work for
/// a while, and ends after the first of it is done.
#[test]
fn child() {
    let (Ok(how), Ok(dir)) = (std::env::var(HOW), std::env::var(DIR)) else { return };
    let (tx, mut rx) = node(std::path::Path::new(&dir));
    wait(&mut rx, "Started", |e| matches!(e, Event::Started { .. }));
    tx.send(Command::CreateAccount { display_name: "A".into() });
    wait(&mut rx, "AccountReady", |e| matches!(e, Event::AccountReady { .. }));
    for _ in 0..150 {
        tx.send(Command::CreateInvite { reusable: false });
    }
    wait(&mut rx, "an invite", |e| matches!(e, Event::InviteCreated { .. }));
    if how == "shutdown" {
        tx.send(Command::Shutdown);
        wait(&mut rx, "Stopped", |e| matches!(e, Event::Stopped));
    }
}

/// How `n` processes that end as `how` says did not end well.
fn processes(how: &str, n: usize) -> Vec<String> {
    let exe = std::env::current_exe().unwrap();
    let one = |k: usize| {
        let dir = std::env::temp_dir().join(format!("hp-node-exit-{how}-{}-{k}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let s = Process::new(&exe).args(["--exact", "child"]).env(HOW, how).env(DIR, &dir).stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        (!s.success()).then(|| format!("{k}: {s}"))
    };
    std::thread::scope(|s| {
        let all: Vec<_> = (0..4).map(|t| s.spawn(move || (0..n).skip(t).step_by(4).filter_map(one).collect::<Vec<_>>())).collect();
        all.into_iter().flat_map(|h| h.join().unwrap()).collect()
    })
}

#[test]
fn a_process_ends_well_after_a_shutdown() {
    assert_eq!(processes("shutdown", 50), Vec::<String>::new());
}

#[test]
fn a_process_ends_well_without_one() {
    assert_eq!(processes("drop", 50), Vec::<String>::new());
}

/// A clock that makes the next few who ask it wait: an engine on a machine that is very busy.
struct SlowClock(AtomicI32);

impl Clock for SlowClock {
    fn now_ms(&self) -> u64 {
        if self.0.fetch_sub(1, Ordering::SeqCst) > 0 {
            std::thread::sleep(Duration::from_secs(2));
        }
        SystemClock.now_ms()
    }
}

/// The crash itself comes seldom, since the engine has to touch a page in the few milliseconds in which
/// the process ends. So this looks at what leads to it: once the receiver is dropped, the engine's
/// thread must have ended, also when it had 8 s of work left. The engine holds the clock as long as it lives.
#[test]
fn dropping_waits_for_an_engine_that_is_still_at_work() {
    let dir = std::env::temp_dir().join(format!("hp-node-exit-slow-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let clock = Arc::new(SlowClock(AtomicI32::new(0)));
    let (tx, mut rx) = node_with(&dir, clock.clone());
    tx.send(Command::CreateAccount { display_name: "A".into() });
    wait(&mut rx, "AccountReady", |e| matches!(e, Event::AccountReady { .. }));
    clock.0.store(4, Ordering::SeqCst);
    for _ in 0..20 {
        tx.send(Command::CreateInvite { reusable: false });
    }
    drop(rx);
    let at_work = Arc::strong_count(&clock) - 1;
    // let one that is still there end, so that this process doesn't crash
    let end = Instant::now() + Duration::from_secs(30);
    while Arc::strong_count(&clock) > 1 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(clock.0.load(Ordering::SeqCst) <= 0, "the engine wasn't slowed down");
    assert_eq!(at_work, 0, "the engine's thread was still at work");
}
