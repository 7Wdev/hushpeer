//! M3 §6.7: the limit on `Flow` frames that no session opens.
//!
//! A `Flow` frame brings no postage and passes no router, and any node with a link can send one.
//! `Device::deliver_flow` keeps nothing of a frame that no session opens, but finding that out
//! costs a try with every session's header keys: 3.4 µs a session, so 6.7 ms with 2 000 of them
//! (Linux, release). A link that sent nothing else kept the engine busy all the time.
//!
//! **The limit** (node-local). Each link may bring [`LINK`] such frames at once and
//! [`LINK_PER_S`] a second after that. The links that are not proven to go to a contact or to an
//! own device may bring [`REST`] and [`REST_PER_S`] together, since a node can come back on a new
//! link as often as it likes. Past either, a link's `Flow` frames are dropped unread until there
//! is room again. The link itself, and what it carries for the router, stay.
//!
//! **Why these numbers.** They were made for typing that went to every link claiming one of a chat's
//! tags: 7 envelopes for other devices for one "on" or "off" with `MANIFEST_MAX_DEVICES` (8), so 14
//! in 5 s (`TYPING_RESEND`), 2.8 a second. 4 a second is above that, and 32 at once are two "on" and
//! "off". With 2 000 sessions, 8 a second for all unproven links are 5 % of one core. Typing now goes
//! to a bound link alone, and on a link that is not proven only two frames are tried at all, the
//! exchange's (M4 §15.15), so an honest device stays far below.
//!
//! **What an attacker still gets:** while it keeps using up the shared part with ever new links, a
//! frame on another new link is not read if its hint names no session here. One whose hint does is
//! read by that session alone and never comes here (`Device::hint_opens`), so the exchange with a
//! contact goes on. A link that is proven already isn't affected.
//!
//! Nothing here logs.

use std::collections::HashMap;

const LINK: f64 = 32.0;
const LINK_PER_S: f64 = 4.0;
const REST: f64 = 128.0;
const REST_PER_S: f64 = 8.0;

/// How many more frames may miss, and when that was.
type Left = (f64, u64);

fn left(l: Option<&mut Left>, (max, per_s): (f64, f64), now: u64) -> f64 {
    l.map_or(max, |(n, at)| {
        // a clock that was set back: the time from now on counts, not first the time up to `at`
        *at = now.min(*at);
        (*n + (now - *at) as f64 * per_s / 1000.0).min(max)
    })
}

#[derive(Default)]
pub(crate) struct FlowLimit {
    links: HashMap<u64, Left>,
    /// The links that are not proven, together.
    rest: Option<Left>,
}

impl FlowLimit {
    /// Whether a `Flow` frame of `link` is read now. `proven`: the link is bound to a contact's
    /// device, or goes to an own one.
    pub fn open(&mut self, link: u64, proven: bool, now: u64) -> bool {
        left(self.links.get_mut(&link), (LINK, LINK_PER_S), now) >= 1.0 && (proven || left(self.rest.as_mut(), (REST, REST_PER_S), now) >= 1.0)
    }

    /// A frame of `link` was tried, and no session opened it.
    pub fn missed(&mut self, link: u64, proven: bool, now: u64) {
        let n = left(self.links.get_mut(&link), (LINK, LINK_PER_S), now) - 1.0;
        self.links.insert(link, (n, now));
        if !proven {
            self.rest = Some((left(self.rest.as_mut(), (REST, REST_PER_S), now) - 1.0, now));
        }
    }

    pub fn link_down(&mut self, link: u64) {
        self.links.remove(&link);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hp_wire::consts::{MANIFEST_MAX_DEVICES, TYPING_RESEND};

    /// How many frames of `link` are read at `now`, all of them missed.
    fn misses(f: &mut FlowLimit, link: u64, proven: bool, now: u64) -> u32 {
        let mut n = 0;
        while f.open(link, proven, now) {
            f.missed(link, proven, now);
            n += 1;
        }
        n
    }

    #[test]
    fn a_link_is_read_again_as_it_earns_it_and_others_never_notice() {
        let mut f = FlowLimit::default();
        assert_eq!(misses(&mut f, 7, true, 1_000), 32);
        assert!(f.open(8, true, 1_000) && f.open(9, false, 1_000));
        assert!(!f.open(7, true, 1_249) && f.open(7, true, 1_250), "one more after a quarter of a second");
        assert_eq!(misses(&mut f, 7, true, 2_000), 4);
        // a clock that is set back gives nothing at once, and does not hold the next try back
        assert!(!f.open(7, true, 500));
        assert!(!f.open(7, true, 749) && f.open(7, true, 750));
        f.missed(7, true, 750);
        // an hour earns no more than the first moment
        assert_eq!(misses(&mut f, 7, true, 3_600_000), 32);
        f.link_down(7);
        assert!(f.links.is_empty());
    }

    /// Coming back on a new link each time buys no more, and proven links are not touched by it.
    #[test]
    fn new_links_share_what_is_left() {
        let mut f = FlowLimit::default();
        let mut n = 0;
        for l in 0..100 {
            n += misses(&mut f, l, false, 1_000);
            f.link_down(l);
        }
        assert_eq!(n, 128);
        assert!(!f.open(200, false, 1_000) && f.open(201, true, 1_000));
        assert_eq!((0..60).map(|s| misses(&mut f, 300 + s, false, 1_000 + 1_000 * s)).sum::<u32>(), 8 * 59);
    }

    /// Someone types all day in a chat with an account that has the most devices.
    #[test]
    fn an_honest_neighbour_who_types_all_day_is_always_read() {
        let mut f = FlowLimit::default();
        for t in (0..86_400_000).step_by(TYPING_RESEND.as_millis() as usize) {
            for _ in 0..2 * (MANIFEST_MAX_DEVICES - 1) {
                assert!(f.open(7, false, t));
                f.missed(7, false, t);
            }
        }
    }
}
