//! Own-device sync rules (M5a §4.2, §4.3), pure: the sync clock, who may send an op, last writer
//! wins, block against unblock, the address key set winner and the contact tombstone. Storing
//! ops (`sync_lww`, `sync_clock`) and applying their bodies is `hp-session` (step 5).
//!
//! Every rule here only refuses or orders; none can make a device accept what M1a/M1b would
//! refuse from the contact itself.

use std::collections::{BTreeMap, BTreeSet};

use hp_crypto::hash;
use hp_wire::consts::{DEVICE_ID_LEN, SYNC_COUNTER_JUMP, SYNC_COUNTER_MAX, SYNC_TOMBSTONE};
use hp_wire::sync::OpId;
use hp_wire::AddressKeySet;
use subtle::{Choice, ConstantTimeEq, ConstantTimeLess};
use zeroize::Zeroize;

use crate::error::{IdentityError, Result};

/// This device's sync clock: the highest counter it has made or accepted (0 on a new account).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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

/// The sender rule for an op of kinds 1 to 20 from step 6b on, re-sent ops included (§4.4,
/// "Re-sending"; orch, 7768363794): the session's device must be in the current own manifest, as
/// for any op; the op's `device_id` is that device, or, for an op re-sent with its original id, a
/// device of the current own manifest or of its `revoked` list. Anything else is dropped. A
/// `SyncDigest` or `SyncList` header keeps the stricter [`sender_ok`].
pub fn op_sender_ok(op: &OpId, session_device: &[u8; DEVICE_ID_LEN], own_devices: &[[u8; DEVICE_ID_LEN]], revoked: &[[u8; DEVICE_ID_LEN]]) -> bool {
    own_devices.contains(session_device) && (op.device_id == *session_device || own_devices.contains(&op.device_id) || revoked.contains(&op.device_id))
}

impl SyncClock {
    /// [`Self::accept`] with the sender rule of [`op_sender_ok`], for ops of kinds 1 to 20.
    pub fn accept_op(&mut self, op: &OpId, session_device: &[u8; DEVICE_ID_LEN], own_devices: &[[u8; DEVICE_ID_LEN]], revoked: &[[u8; DEVICE_ID_LEN]]) -> Result<()> {
        if !op_sender_ok(op, session_device, own_devices, revoked) {
            return Err(IdentityError::SyncRefused);
        }
        self.observe(op.counter)
    }
}

/// Last writer wins per key: the op applies only if its id is above the one stored for the key.
/// An op seen twice does not apply twice.
pub fn lww_wins(stored: Option<OpId>, op: OpId) -> bool {
    stored.is_none_or(|s| op > s)
}

/// Whether one account is blocked, from its stored `Block` and `Unblock` rows (§4.3, block state;
/// orch's ruling on the Block keys, 7808384432, after the S2 property test of step 8).
///
/// Each `Block` is a row of its own, keyed by its op id (`sync::block_key`), and each `Unblock`
/// a row keyed by the `Block` it names (two `Unblock`s naming one `Block` keep the newer, by last
/// writer wins). The account is blocked when some `Block` has no `Unblock` naming it. So a `Block`
/// that no `Unblock` names stands, in any order of arrival: an unblock made without knowledge of
/// a concurrent block never undoes it, and an `Unblock` that arrives before the `Block` it names
/// is kept and takes effect when that `Block` arrives. A user's unblock names every `Block` that
/// stands on that device (§4.3), so it undoes them all.
///
/// This replaces the earlier rule (one row per kind and account, the newest `Unblock` deciding),
/// under which a concurrent block could be lost (orch, 7808489675 point 5). Blocks 5 and 7, op 9
/// undoing 7 and op 10 undoing 5: both are undone, so the account is unblocked (intended).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BlockState {
    /// Every stored `Block`'s op id.
    pub blocks: BTreeSet<OpId>,
    /// Every stored `Unblock`, by the `Block` it names: its own op id (the newest naming that one).
    pub unblocks: BTreeMap<OpId, OpId>,
}

impl BlockState {
    /// A `Block` op: a row of its own.
    pub fn on_block(&mut self, id: OpId) {
        self.blocks.insert(id);
    }

    /// An `Unblock` op with id `id` naming the `Block` `undoes`: stored if its id is above that of
    /// the `Unblock` stored for the same `Block`.
    pub fn on_unblock(&mut self, id: OpId, undoes: OpId) {
        let e = self.unblocks.entry(undoes).or_insert(id);
        if lww_wins(Some(*e), id) {
            *e = id;
        }
    }

    /// The `Block`s no `Unblock` names, ascending.
    pub fn live(&self) -> impl DoubleEndedIterator<Item = &OpId> {
        self.blocks.iter().filter(|b| !self.unblocks.contains_key(b))
    }

    /// The newest `Block` that stands: the blocklist row shows its `blocked_ms` and `source`.
    pub fn newest_live(&self) -> Option<OpId> {
        self.live().next_back().copied()
    }

    pub fn blocked(&self) -> bool {
        self.live().next().is_some()
    }

    /// The newest `Block` of the account that is known here, standing or undone, itself or only by
    /// the `Unblock` that names it: what the user made of the contact before it counts no more
    /// (§4.3, "A block closes what was before it"). An `Unblock` comes after its `Block`, so one
    /// that names an id above its own says nothing here.
    pub fn cut(&self) -> Option<OpId> {
        let named = self.unblocks.iter().filter(|(b, u)| b < u).map(|(b, _)| *b).next_back();
        self.blocks.last().copied().max(named)
    }
}

/// How a new own address key set compares with the stored one before their bytes are looked at
/// (§4.3; step 6a).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AksOrder {
    /// The new set wins.
    Wins,
    /// The stored set stays.
    Loses,
    /// Both makers are current and the pairs are equal: the sets decide ([`aks_tie_wins`]).
    Tie,
}

/// The address key set across devices (§4.3; step 6a), on what a `SyncList` entry shows: the
/// higher `(manifest_version, aks_version)` pair wins (orch's ruling 1, 2026-12-16); equal pairs
/// are a [`AksOrder::Tie`], which the sets' bytes decide. The sync counter is not used.
///
/// `own_devices` is the current own manifest's device list. A set made by a device no longer in
/// it never wins, and a stored set made by such a device loses to any set from a current device,
/// whatever the versions: the revoked device knows its own set and could make one that wins a
/// tie (Stand-in's review of step 3).
pub fn aks_order(stored: ((u64, u64), [u8; DEVICE_ID_LEN]), new: ((u64, u64), [u8; DEVICE_ID_LEN]), own_devices: &[[u8; DEVICE_ID_LEN]]) -> AksOrder {
    if !own_devices.contains(&new.1) {
        return AksOrder::Loses;
    }
    if !own_devices.contains(&stored.1) {
        return AksOrder::Wins;
    }
    match new.0.cmp(&stored.0) {
        core::cmp::Ordering::Greater => AksOrder::Wins,
        core::cmp::Ordering::Less => AksOrder::Loses,
        core::cmp::Ordering::Equal => AksOrder::Tie,
    }
}

/// Whether own set `new` (made by device `new.1`) replaces the stored one ([`aks_order`]); on
/// equal pairs, whether it has the lower BLAKE3 of its 318 B encoding ([`aks_tie_wins`]), the
/// rule a contact uses too (orch, 7778263408). The same set twice does not. Pass the public
/// [`AddressKeySet`], never the own form with its `beacon_seed`, so that contacts and own
/// devices hash the same bytes (7778289952).
pub fn aks_wins(stored: (&AddressKeySet, [u8; DEVICE_ID_LEN]), new: (&AddressKeySet, [u8; DEVICE_ID_LEN]), own_devices: &[[u8; DEVICE_ID_LEN]]) -> Result<bool> {
    let pair = |s: &AddressKeySet| (s.manifest_version, s.aks_version);
    Ok(match aks_order((pair(stored.0), stored.1), (pair(new.0), new.1), own_devices) {
        AksOrder::Wins => true,
        AksOrder::Loses => false,
        AksOrder::Tie => aks_tie_wins(stored.0, new.0)?,
    })
}

/// Two sets with the same `(manifest_version, aks_version)` from current devices of one account
/// (orch's tie rule, 7778263408 and 7778322560): whether `new` has the lower BLAKE3 of its 318 B
/// `AddressKeySet` encoding than `stored`, so that every own device and every contact picks the
/// same one without knowing which device made which. Equal bytes: false. The hashes are made
/// from secret keys: they are compared here in constant time, and never logged, stored or sent.
pub fn aks_tie_wins(stored: &AddressKeySet, new: &AddressKeySet) -> Result<bool> {
    let mut hs = hash(&stored.encode()?);
    let mut hn = hash(&new.encode()?);
    let lower = ct_less(&hn, &hs);
    hs.zeroize();
    hn.zeroize();
    Ok(lower)
}

/// `a < b` as big-endian numbers, without a branch on their bytes.
fn ct_less(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut less = Choice::from(0);
    let mut equal = Choice::from(1);
    for (x, y) in a.iter().zip(b.iter()) {
        less |= equal & x.ct_lt(y);
        equal &= x.ct_eq(y);
    }
    less.into()
}

/// Until when a removed contact's tombstone keeps older ops from bringing it back.
pub fn tombstone_until_ms(removed_ms: u64) -> u64 {
    removed_ms.saturating_add(SYNC_TOMBSTONE.as_millis() as u64)
}
