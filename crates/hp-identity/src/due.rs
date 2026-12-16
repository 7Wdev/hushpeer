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

/// Whether a stored deadline `until_ms`, set `period_ms` after some time, has passed, or lies
/// further ahead than the period itself allows (it was set under a clock that ran fast).
pub fn deadline_passed(until_ms: u64, period_ms: u64, now_ms: u64) -> bool {
    until_ms <= now_ms || ahead(until_ms, now_ms.saturating_add(period_ms))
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
        assert!(!deadline_passed(now + h, h, now) && deadline_passed(now, h, now));
        assert!(!deadline_passed(now + h + skew, h, now) && deadline_passed(now + h + skew + 1, h, now));
    }
}
