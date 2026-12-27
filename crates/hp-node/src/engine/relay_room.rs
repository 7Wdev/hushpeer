//! What strangers left here makes room first when the disk is full (M1a §2.9; the stand-in, issue
//! #1, 8116574800, point 3).
//!
//! The router drops the bundles that it carries for others, lowest first as in every full store,
//! down to a lower cap, and `relay.db` gives their room back. Only the state of this disk starts
//! that, nothing that a neighbour says. The cap comes up again by itself.

use super::*;
use hp_wire::consts::{RELAY_CAP_RISE_EVERY, STORE_RESERVE, STORE_RESERVE_EVERY};

/// The cap never goes below this. With nothing of others here, whoever is offered a bundle by this
/// device would know that it wrote it (HLD §9). It is as much as the reserve takes, some 7,700
/// bundles.
const LEAST: u64 = STORE_RESERVE;

/// So much goes in one step of the engine (node-local): half a second on a PC. The next ones follow
/// at its ticks.
const PER_STEP: u64 = 16 << 20;

/// The cap of what is carried for others.
pub(super) struct RelayRoom {
    /// The platform's cap (`duty::relay_quota`).
    pub(super) platform: u64,
    /// The lower one after a full disk, and when it was set; also in `relay.db`.
    pub(super) low: Option<(u64, u64)>,
    /// More than that is held yet, and goes with the next ticks.
    over: bool,
    /// Bytes that the router has dropped and `relay.db` still has: it couldn't be written.
    pub(super) owed: u64,
    /// The last try failed: not again before.
    again_ms: u64,
}

/// The cap when the strangers' part takes `part` bytes of a disk that has `free` left: the share that
/// the mailboxes get of a disk, of all the room there would be without the part. So what the part
/// itself takes changes nothing about it.
fn cap_for(platform: u64, free: u64, part: u64) -> u64 {
    hp_identity::mailbox_store::total_cap(platform, free.saturating_add(part)).max(LEAST).min(platform)
}

impl RelayRoom {
    pub(super) fn new(platform: u64, low: Option<(u64, u64)>) -> Self {
        Self { platform, low: low.filter(|l| l.0 < platform), over: false, owed: 0, again_ms: 0 }
    }

    pub(super) fn cap(&self) -> u64 {
        self.low.map_or(self.platform, |l| l.0)
    }
}

impl Engine {
    /// The disk is full, says `e`. Whether it has room again, because the strangers' part gave some
    /// back. The emptying takes the reserve's room if it finds none, and the reserve is made again
    /// afterwards. If that fails, the storage is blocked as after any use of the reserve.
    pub(super) fn strangers_give(&mut self, e: &hp_store::StoreError) -> bool {
        let now = self.plat.clock.now_ms();
        let Some(live) = self.live.as_mut().filter(|l| now >= l.relay_room.again_ms) else { return false };
        let Some(cap) = live.worth_emptying() else { return false };
        let (mut given, mut r) = live.empty_relay(cap, now);
        let mut freed = false;
        if r.as_ref().is_err_and(hp_store::StoreError::is_full) && live.store.free_reserve() {
            freed = true;
            live.reserve_ms = now;
            let (more, again) = live.empty_relay(cap, now);
            (given, r) = (given + more, again);
        }
        trace(format_args!("full disk: relay.db gave {} KiB back", given >> 10));
        if let Err(e) = r {
            trace(format_args!("full disk, relay.db: {e:?}"));
            live.relay_room.again_ms = now + STORE_RESERVE_EVERY.as_millis() as u64;
        }
        if given > 0 && !live.store.has_reserve() {
            live.reserve_ms = now;
            let _ = live.store.make_reserve(&mut *self.plat.rng);
        }
        let blocks = !live.store.has_reserve();
        if (given > 0 || freed) && blocks {
            self.block("the disk is full", e);
        }
        given > 0 || freed
    }
}

impl Live {
    /// The cap to go down to, if that gives enough back: at least a reserve's worth.
    fn worth_emptying(&mut self) -> Option<u64> {
        let (carried, spare) = self.store.relay().strangers_part().ok()?;
        let room = &self.relay_room;
        // nothing is free, whatever the platform says; an emptying that is on its way keeps its cap
        let cap = if room.over { room.cap() } else { cap_for(room.cap(), 0, carried.saturating_add(spare)) };
        let over = self.router.stores().relay_bytes().saturating_sub(cap);
        (over.saturating_add(room.owed).saturating_add(spare) >= STORE_RESERVE).then_some(cap)
    }

    /// Drops what is over `cap`, at most `PER_STEP` of it, in the router and in `relay.db`. How many
    /// bytes the disk got back; an error leaves the rest to the next relay transaction.
    fn empty_relay(&mut self, cap: u64, now: u64) -> (u64, Result<(), hp_store::StoreError>) {
        let held = self.router.stores().relay_bytes();
        self.router.set_relay_cap(cap);
        self.router.trim_relay(cap.max(held.saturating_sub(PER_STEP)));
        let since = self.relay_room.low.filter(|l| l.0 == cap).map_or(now, |l| l.1);
        self.relay_room.low = Some((cap, since));
        let stays = self.router.stores().relay_bytes();
        self.relay_room.over = stays > cap;
        // until it is written (`Live::persist_relay_and`)
        self.relay_room.owed += held - stays;
        self.relay_given = 0;
        let r = self.persist_relay_and(now, self.relay_room.low);
        (std::mem::take(&mut self.relay_given), r)
    }

    /// At a tick that isn't blocked: the rest of an emptying, a part at each.
    pub(super) fn empty_on(&mut self, now: u64) {
        if self.relay_room.over && now >= self.relay_room.again_ms && self.empty_relay(self.relay_room.cap(), now).1.is_err() {
            self.relay_room.again_ms = now + STORE_RESERVE_EVERY.as_millis() as u64;
        }
    }

    /// The lower cap comes up again: to twice as much at most, once in `RELAY_CAP_RISE_EVERY`, and
    /// not over its share of the free disk where the platform tells it.
    pub(super) fn raise_relay_cap(&mut self, free_disk: impl FnOnce() -> Option<u64>, now: u64) {
        let Some((cap, since)) = self.relay_room.low.as_mut().map(|l| {
            // set by a clock that ran ahead
            l.1 = l.1.min(now);
            *l
        }) else {
            return;
        };
        if self.relay_room.over || now < since.saturating_add(RELAY_CAP_RISE_EVERY.as_millis() as u64) {
            return;
        }
        let platform = self.relay_room.platform;
        let share = match (free_disk(), self.store.relay().strangers_part()) {
            (Some(free), Ok((carried, spare))) => cap_for(platform, free, carried.saturating_add(spare)),
            _ => platform,
        };
        let new = cap.saturating_mul(2).min(share).max(cap);
        let low = (new < platform).then_some((new, now));
        // one that isn't stored is tried again
        if self.store.relay().set_low_cap(low).is_ok() {
            self.relay_room.low = low;
            self.router.set_relay_cap(new);
        }
    }
}
