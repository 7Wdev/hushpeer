//! The contribution level (HLD §7.4, M3 spec §10.5) of one node in a process of its own, as the app has
//! it. Beside the other tests of `two_nodes`, with more than ten nodes in one process, the engine's
//! tick came up to 3 s late now and then, and never here (issue #1, 2026-12-24).

use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hp_crypto::test_rng::TestRng;
use hp_node::api::{Command, Event};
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

/// A node with an account and no link.
fn node(power: SimulatedPower) -> Node {
    let dir = std::env::temp_dir().join(format!("hp-node-pw-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cfg = Config::new(dir.clone());
    cfg.discovery = false;
    cfg.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
    cfg.port = 47141;
    cfg.label = "pw".into();
    cfg.lan = Some(Vec::new());
    let mut r = TestRng::seeded(31);
    let plat = Platform {
        vault: Box::new(InMemoryVault::new(&mut r)),
        auth: Box::new(NoAuth),
        power: Arc::new(power),
        lan_interfaces: Box::new(DefaultLanInterfaces),
        clock: Arc::new(SystemClock),
        rng: Box::new(hp_link::rng::OsRng),
        net: Arc::new(hp_node::preview::OsNet),
        internet: Arc::new(hp_node::ProductionNet),
    };
    let (tx, rx) = start(cfg, plat).unwrap();
    let mut n = Node { tx, rx, log: Vec::new(), dir };
    n.tx.send(Command::CreateAccount { display_name: "B".into() });
    n.wait(30, "ready", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    n
}

impl Node {
    fn wait<T>(&mut self, secs: u64, what: &str, mut f: impl FnMut(&Event) -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(secs);
        if let Some(t) = self.log.iter().find_map(&mut f) {
            return t;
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
        panic!("timeout waiting for {what}");
    }
}

/// HLD §7.4 rows and the 19/20 and 49/50 % boundaries: the level and the reason arrive within
/// 1 s of the state change (M3 spec §10.5).
#[test]
fn contribution_follows_power_within_a_second() {
    use hp_node::api::Contribution as C;
    use hp_node::power::PowerSnapshot as P;
    let power = SimulatedPower::full();
    let mut b = node(power.clone());
    b.wait(10, "initial level", |e| matches!(e, Event::ContributionChanged { level: C::Full, .. }).then_some(()));
    let bat = |pct, charging| P { battery_pct: pct, charging, ..P::full() };
    let rows = [
        (bat(50, false), C::Full),
        (bat(49, false), C::SignalAndHold),
        (bat(20, false), C::SignalAndHold),
        (bat(19, false), C::Paused),
        (bat(19, true), C::Full),
        (P { battery_saver: true, ..P::full() }, C::Paused),
        (P { thermal_throttled: true, ..P::full() }, C::Paused),
        (P { metered: true, ..P::full() }, C::FullMetered),
        (P { roaming: true, ..P::full() }, C::RadioOnly),
        (P { os_suspended: true, ..P::full() }, C::Suspended),
        (P::full(), C::Full),
    ];
    let mut prev = C::Full;
    for (snap, want) in rows {
        b.log.clear();
        power.set(snap);
        if want == prev {
            continue;
        }
        let t = Instant::now();
        let (lvl, reason) = b.wait(5, "level change", |e| if let Event::ContributionChanged { level, reason } = e { Some((*level, reason.clone())) } else { None });
        let dt = t.elapsed();
        eprintln!("{snap:?} -> {lvl:?} ({reason}) in {dt:?}");
        assert_eq!(lvl, want, "{snap:?}");
        assert!(!reason.is_empty());
        assert!(dt <= Duration::from_secs(1), "{snap:?}: {dt:?}");
        prev = want;
    }
}
