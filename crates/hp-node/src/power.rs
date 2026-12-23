//! The clock and the contribution policy (ALGORITHMS §8; M3 spec §5.8). The policy is a pure
//! function of the power and network state; `SimulatedPower` sets that state in tests and in
//! `hp-cli --sim-power`. Nothing here can disable contribution (D17).

use std::sync::{Arc, Mutex};

use crate::api::Contribution;

/// Wall-clock time in unix milliseconds (HLD §15: injected).
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> u64;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
    }
}

/// The device's power and network state (HLD §7.4 table columns).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PowerSnapshot {
    pub battery_pct: u8,
    pub charging: bool,
    pub battery_saver: bool,
    pub thermal_throttled: bool,
    pub metered: bool,
    pub roaming: bool,
    pub os_suspended: bool,
}

impl PowerSnapshot {
    /// Mains power, unmetered network.
    pub const fn full() -> Self {
        Self { battery_pct: 100, charging: true, battery_saver: false, thermal_throttled: false, metered: false, roaming: false, os_suspended: false }
    }
}

/// `hp-platform::PowerState` in the spec; here because the node owns the policy.
pub trait PowerState: Send + Sync {
    fn snapshot(&self) -> PowerSnapshot;
    /// The free disk space of the data folder's volume, in bytes, if the platform can tell it
    /// (M5a §5.4: the mailbox storage takes at most 10 % of it). `None`: the platform cap alone.
    fn free_disk_bytes(&self) -> Option<u64> {
        None
    }
}

/// A settable state (tests, `--sim-power`, desktops without battery information).
#[derive(Clone)]
pub struct SimulatedPower(Arc<Mutex<PowerSnapshot>>);

impl SimulatedPower {
    pub fn new(s: PowerSnapshot) -> Self {
        Self(Arc::new(Mutex::new(s)))
    }
    pub fn full() -> Self {
        Self::new(PowerSnapshot::full())
    }
    pub fn set(&self, s: PowerSnapshot) {
        if let Ok(mut g) = self.0.lock() {
            *g = s;
        }
    }
}

impl PowerState for SimulatedPower {
    fn snapshot(&self) -> PowerSnapshot {
        self.0.lock().map(|g| *g).unwrap_or_else(|_| PowerSnapshot::full())
    }
}

/// ALGORITHMS §8, exactly, plus the two HLD §7.4 rows it does not list (roaming handled there;
/// OS-suspended first). Returns the level and the reason shown read-only in settings.
pub fn contribution(s: &PowerSnapshot) -> (Contribution, &'static str) {
    if s.os_suspended {
        return (Contribution::Suspended, "the operating system has suspended the app");
    }
    if s.roaming {
        return (Contribution::RadioOnly, "roaming: radio and local links only");
    }
    if (s.battery_pct < 20 && !s.charging) || s.battery_saver || s.thermal_throttled {
        return (Contribution::Paused, if s.battery_saver { "battery saver" } else if s.thermal_throttled { "thermal throttling" } else { "battery below 20%" });
    }
    if s.battery_pct < 50 && !s.charging {
        return (Contribution::SignalAndHold, "battery 20-50%, not charging");
    }
    if s.metered {
        (Contribution::FullMetered, "metered network: full duties under the metered caps")
    } else {
        (Contribution::Full, "charging or battery at least 50%, unmetered")
    }
}

/// What the router does at each level (M3 spec §5.8).
pub fn router_level(c: Contribution) -> hp_route::Contribution {
    match c {
        Contribution::Paused | Contribution::Suspended => hp_route::Contribution::Paused,
        _ => hp_route::Contribution::Full,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(b: u8, ch: bool) -> PowerSnapshot {
        PowerSnapshot { battery_pct: b, charging: ch, ..PowerSnapshot::full() }
    }

    #[test]
    fn hld_table_rows_and_boundaries() {
        assert_eq!(contribution(&PowerSnapshot::full()).0, Contribution::Full);
        assert_eq!(contribution(&s(50, false)).0, Contribution::Full);
        assert_eq!(contribution(&s(49, false)).0, Contribution::SignalAndHold);
        assert_eq!(contribution(&s(20, false)).0, Contribution::SignalAndHold);
        assert_eq!(contribution(&s(19, false)).0, Contribution::Paused);
        assert_eq!(contribution(&s(19, true)).0, Contribution::Full);
        assert_eq!(contribution(&PowerSnapshot { battery_saver: true, ..PowerSnapshot::full() }).0, Contribution::Paused);
        assert_eq!(contribution(&PowerSnapshot { thermal_throttled: true, ..PowerSnapshot::full() }).0, Contribution::Paused);
        assert_eq!(contribution(&PowerSnapshot { metered: true, ..PowerSnapshot::full() }).0, Contribution::FullMetered);
        assert_eq!(contribution(&PowerSnapshot { roaming: true, ..PowerSnapshot::full() }).0, Contribution::RadioOnly);
        assert_eq!(contribution(&PowerSnapshot { os_suspended: true, ..PowerSnapshot::full() }).0, Contribution::Suspended);
        assert_eq!(router_level(Contribution::Paused), hp_route::Contribution::Paused);
        assert_eq!(router_level(Contribution::RadioOnly), hp_route::Contribution::Full);
    }
}
