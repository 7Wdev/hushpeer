//! Timers that a clock which once ran fast must not stop (Stand-in's review of step 5).
//!
//! A time stored under a clock that ran fast lies ahead of the clock once it is right again. Read
//! plainly, "period since the stored time" then waits until real time catches up: a rotation, a
//! prekey or a backup post could wait a year. A stored time more than `PREKEY_FUTURE_SKEW` (the
//! clock skew the protocol allows anywhere, M1a §5.4) ahead of the clock therefore counts as due
//! now. The same rule recovers from a clock that ran slow once the time is right again, because
//! then the period has passed.

use hp_wire::consts::PREKEY_FUTURE_SKEW;

/// Whether `at_ms` lies more than `PREKEY_FUTURE_SKEW` ahead of `now_ms`.
pub fn ahead(at_ms: u64, now_ms: u64) -> bool {
    at_ms > now_ms.saturating_add(PREKEY_FUTURE_SKEW.as_millis() as u64)
}

/// Whether `period_ms` has passed since `since_ms`, or `since_ms` is [`ahead`] of the clock.
pub fn due(since_ms: u64, period_ms: u64, now_ms: u64) -> bool {
    now_ms >= since_ms.saturating_add(period_ms) || ahead(since_ms, now_ms)
}

/// Whether a time `at_ms`, set to at most `period_ms` after the moment it was set, has come: the
/// clock reached it, or it lies more than `period_ms` plus `PREKEY_FUTURE_SKEW` ahead of the clock
/// (set under a clock that ran fast). For a stored "next due" time (Stand-in's review of 6b,
/// point 2), where [`due`] takes the time something last happened.
pub fn reached(at_ms: u64, period_ms: u64, now_ms: u64) -> bool {
    now_ms >= at_ms || ahead(at_ms, now_ms.saturating_add(period_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_ahead_of_the_clock_is_due_now() {
        let (h, skew) = (3_600_000, PREKEY_FUTURE_SKEW.as_millis() as u64);
        let now = 1_000 * h;
        assert!(!due(now, h, now) && due(now - h, h, now), "the period");
        assert!(!due(now + skew, h, now), "within the skew it waits");
        assert!(due(now + skew + 1, h, now), "past the skew it is due now");
        assert!(due(u64::MAX, h, now));
    }

    #[test]
    fn a_next_time_more_than_its_period_ahead_has_come() {
        let (h, skew) = (3_600_000, PREKEY_FUTURE_SKEW.as_millis() as u64);
        let now = 1_000 * h;
        assert!(reached(now, h, now) && !reached(now + 1, h, now), "the clock reached it");
        assert!(!reached(now + h + skew, h, now), "within the period plus the skew it waits");
        assert!(reached(now + h + skew + 1, h, now), "past them it has come");
        assert!(reached(u64::MAX, h, now));
    }
}
