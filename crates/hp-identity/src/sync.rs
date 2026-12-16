//! Own-device sync rules (M5a §4.2, §4.3), pure: the sync clock, who may send an op, last writer
//! wins, block against unblock, the address key set winner and the contact tombstone. Storing
//! ops (`sync_lww`, `sync_clock`) and applying their bodies is `hp-session` (step 5).
//!
//! Every rule here only refuses or orders; none can make a device accept what M1a/M1b would
//! refuse from the contact itself.

use hp_wire::consts::{DEVICE_ID_LEN, SYNC_COUNTER_JUMP, SYNC_COUNTER_MAX, SYNC_TOMBSTONE};
use hp_wire::sync::OpId;

use crate::error::{IdentityError, Result};

/// This device's sync clock: the highest counter it has made or accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SyncClock {
    highest: u64,
}

impl SyncClock {
    /// From `sync_clock.counter` (0 on a new account). A stored value at or past
    /// `SYNC_COUNTER_MAX` is corrupt.
    pub fn new(stored: u64) -> Result<Self> {
        if stored >= SYNC_COUNTER_MAX {
            return Err(IdentityError::Corrupt("sync clock"));
        }
        Ok(Self { highest: stored })
    }

    /// The value to store.
    pub fn counter(&self) -> u64 {
        self.highest
    }

    /// The id of a new op made by this device: `max(own, seen) + 1`. Never reaches
    /// `SYNC_COUNTER_MAX`.
    pub fn next(&mut self, device_id: [u8; DEVICE_ID_LEN]) -> Result<OpId> {
        let c = self.highest + 1;
        if c >= SYNC_COUNTER_MAX {
            return Err(IdentityError::SyncRefused);
        }
        self.highest = c;
        Ok(OpId { counter: c, device_id })
    }

    /// Checks a received op's counter and moves the clock to it. A counter of 0, at or past
    /// `SYNC_COUNTER_MAX`, or more than `SYNC_COUNTER_JUMP` above the highest seen is refused,
    /// and the clock does not move.
    pub fn observe(&mut self, counter: u64) -> Result<()> {
        if counter == 0 || counter >= SYNC_COUNTER_MAX || counter - self.highest.min(counter) > SYNC_COUNTER_JUMP {
            return Err(IdentityError::SyncRefused);
        }
        self.highest = self.highest.max(counter);
        Ok(())
    }

    /// The whole receive check, in order: the sender ([`sender_ok`]), then the counter. On a
    /// refusal the op is dropped and nothing changes.
    pub fn accept(&mut self, op: &OpId, session_device: &[u8; DEVICE_ID_LEN], own_devices: &[[u8; DEVICE_ID_LEN]]) -> Result<()> {
        if !sender_ok(op, session_device, own_devices) {
            return Err(IdentityError::SyncRefused);
        }
        self.observe(op.counter)
    }
}

/// An op is taken only from a session with a device of the **current** own manifest, and only if
/// the op says it was made by that device. Ops from a revoked device, late ones included, fail.
pub fn sender_ok(op: &OpId, session_device: &[u8; DEVICE_ID_LEN], own_devices: &[[u8; DEVICE_ID_LEN]]) -> bool {
    op.device_id == *session_device && own_devices.contains(session_device)
}

/// Last writer wins per key: the op applies only if its id is above the one stored for the key.
/// An op seen twice does not apply twice.
pub fn lww_wins(stored: Option<OpId>, op: OpId) -> bool {
    stored.is_none_or(|s| op > s)
}

/// Whether one account is blocked, from the `Block` and `Unblock` ops seen (§4.2, block wins).
///
/// The account is blocked when a `Block` is known and no `Unblock` named exactly the newest one.
/// A block made without knowledge of an unblock, or after it, therefore stands; an unblock made
/// without knowledge of a newer block does nothing. *Provisional, for orch:* an `Unblock` that
/// arrives before the `Block` it names is kept (as the highest op id any unblock named) rather
/// than dropped, so ops in any order give the same state; it can only ever undo that exact block.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BlockState {
    /// The newest `Block` op.
    pub newest_block: Option<OpId>,
    /// The highest block op id any `Unblock` named.
    pub undone: Option<OpId>,
}

impl BlockState {
    pub fn on_block(&mut self, id: OpId) {
        self.newest_block = self.newest_block.max(Some(id));
    }

    pub fn on_unblock(&mut self, undoes: OpId) {
        self.undone = self.undone.max(Some(undoes));
    }

    pub fn blocked(&self) -> bool {
        self.newest_block.is_some() && self.newest_block != self.undone
    }
}

/// The address key set across devices (§4.3; step 6a): the higher `(manifest_version,
/// aks_version)` pair wins (orch's ruling 1, 2026-12-16); on equal pairs the set made by the lower
/// `device_id` wins. Whether `new` replaces `stored`; the same set twice does not. The sync counter
/// is not used.
///
/// `own_devices` is the current own manifest's device list. A set made by a device no longer in
/// it never wins, and a stored set made by such a device loses to any set from a current device,
/// whatever the versions: the revoked device knows its own set, so on a tie its lower
/// `device_id` must not beat the revoker's (Stand-in's review of step 3).
pub fn aks_wins(stored: ((u64, u64), [u8; DEVICE_ID_LEN]), new: ((u64, u64), [u8; DEVICE_ID_LEN]), own_devices: &[[u8; DEVICE_ID_LEN]]) -> bool {
    if !own_devices.contains(&new.1) {
        return false;
    }
    if !own_devices.contains(&stored.1) {
        return true;
    }
    new.0 > stored.0 || (new.0 == stored.0 && new.1 < stored.1)
}

/// Until when a removed contact's tombstone keeps older ops from bringing it back.
pub fn tombstone_until_ms(removed_ms: u64) -> u64 {
    removed_ms.saturating_add(SYNC_TOMBSTONE.as_millis() as u64)
}
