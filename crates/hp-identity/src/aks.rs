//! Address key sets and their rotation (HLD §5.1, §5.6; M1a spec §8.1–§8.4).

use hp_crypto::{derive_key, labels, Ed25519PublicKey, SecretBytes};
use hp_wire::consts::{AKS_OLD_LISTEN, KEY_ROTATION_BATCH, MAILBOX_HOLD_EPOCHS};
use hp_wire::{AddressKeySet, OwnAddressKeySet, SecretKey32};
use rand_core::CryptoRng;
use subtle::ConstantTimeEq;

/// A fresh own address key set: random `tag_key`, `addr_key`, `intro_key` (when permitted),
/// `mbox_count` mailbox keys and `beacon_seed`, with `beacon_pub` made from that seed (M5a §6.3).
/// `manifest_version` is the own manifest's version when the set is made (M5a §7.4).
pub fn generate(aks_version: u64, manifest_version: u64, effective_epoch: u64, intro_permitted: bool, mbox_count: usize, rng: &mut dyn CryptoRng) -> OwnAddressKeySet {
    let mut k = || {
        let mut b = [0u8; 32];
        rng.fill_bytes(&mut b);
        SecretKey32::from_bytes(b)
    };
    let tag_key = k();
    let addr_key = k();
    let intro_key = if intro_permitted { Some(k()) } else { None };
    let mbox_keys = (0..mbox_count).map(|_| k()).collect();
    let beacon_seed = k();
    let beacon_pub = beacon_pub(&beacon_seed);
    OwnAddressKeySet { set: AddressKeySet { aks_version, manifest_version, effective_epoch, tag_key, addr_key, intro_key, mbox_keys, beacon_pub }, beacon_seed }
}

/// The seed of the account beacon key `BK`: `derive_key(IDENTITY_BEACON, beacon_seed)` (M5a §6.3).
pub fn beacon_key_seed(beacon_seed: &SecretKey32) -> SecretBytes<32> {
    derive_key(&labels::IDENTITY_BEACON, beacon_seed.expose_secret())
}

/// `BK_pub`, the public key of the beacon key made from `beacon_seed` (M5a §6.3).
pub fn beacon_pub(beacon_seed: &SecretKey32) -> [u8; 32] {
    *Ed25519PublicKey::from_seed(&beacon_key_seed(beacon_seed)).as_bytes()
}

/// True when the own set's `beacon_pub` is the key made from its `beacon_seed` (M5a §7.4: a
/// decoder that has both checks it). Compared in constant time.
pub fn check_own(own: &OwnAddressKeySet) -> bool {
    bool::from(beacon_pub(&own.beacon_seed).ct_eq(&own.set.beacon_pub))
}

/// The version of the next own address key set after `prev`: `max(prev + 1, now_s)`, the
/// manifest's rule (M1a A2). A device restored from an older backup, or one whose set lost a race,
/// still makes a version above any that a contact already holds, as long as its clock is right.
/// `None` only at `u64::MAX`.
pub fn next_version(prev: u64, now_ms: u64) -> Option<u64> {
    Some(prev.checked_add(1)?.max(now_ms / 1000))
}

/// The version of a new own set made under own manifest `new_manifest_version`, after the current
/// set `(cur_manifest_version, cur_version)` (step 6a, orch's ruling 1). Under the same manifest
/// it is [`next_version`]. When the manifest has moved since the current set (a revocation, a
/// device added), sets already rank above every earlier one by the manifest version, so the
/// version starts again from `now_s`: a version planted far ahead (a clock that once ran fast, or
/// a stolen device's maximum) cannot make it overflow and block the rotation. It never repeats
/// `cur_version`. `None` only where [`next_version`] gives `None`.
pub fn next_version_after(cur_version: u64, cur_manifest_version: u64, new_manifest_version: u64, now_ms: u64) -> Option<u64> {
    if new_manifest_version > cur_manifest_version {
        let v = (now_ms / 1000).max(1);
        return Some(if v == cur_version { v + 1 } else { v });
    }
    next_version(cur_version, now_ms)
}

/// Tag epoch of a Unix time in milliseconds (HLD §8.1, 24 h).
pub fn tag_epoch(now_ms: u64) -> u64 {
    now_ms / 1000 / 86_400
}

/// Last epoch on which a device keeps listening on its previous own set (§8.3).
pub fn listen_until(new_effective_epoch: u64) -> u64 {
    new_effective_epoch + u64::from(AKS_OLD_LISTEN) - 1
}

/// Last epoch on which an old own set's mailbox keys are kept to recognise bundles, after the set's
/// listening ends at `listen_until_epoch`: mailboxes hold what arrived under those keys for
/// `MAILBOX_HOLD_EPOCHS` (M5a §5.2). The set itself goes when its listening ends (M1a §8.3).
pub fn hold_until(listen_until_epoch: u64) -> u64 {
    listen_until_epoch + u64::from(MAILBOX_HOLD_EPOCHS)
}

/// Last epoch a released mailbox's key is listened on, when released at `epoch` (§5.2): the old
/// mailbox keeps what it holds for `MAILBOX_HOLD_EPOCHS`.
pub fn release_until(epoch: u64) -> u64 {
    epoch + u64::from(MAILBOX_HOLD_EPOCHS) - 1
}

/// Rotation batching state (§8.2), pure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RotationState {
    pub last_rotation_ms: Option<u64>,
    pub pending_since_ms: Option<u64>,
}

impl RotationState {
    /// A block, revocation or intro-permission change asks for a rotation.
    pub fn request(&mut self, now_ms: u64) {
        if self.pending_since_ms.is_none() {
            self.pending_since_ms = Some(now_ms);
        }
    }

    /// True when a rotation runs now; the state is updated as if it did.
    pub fn tick(&mut self, now_ms: u64) -> bool {
        if self.pending_since_ms.is_none() {
            return false;
        }
        // a last rotation dated ahead of the clock (a clock that ran fast) is no reason to wait
        let due = self.last_rotation_ms.is_none_or(|last| crate::due::due(last, KEY_ROTATION_BATCH.as_secs() * 1000, now_ms));
        if due {
            self.last_rotation_ms = Some(now_ms);
            self.pending_since_ms = None;
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn at_most_one_rotation_per_hour() {
        let h = 3_600_000;
        let mut s = RotationState::default();
        assert!(!s.tick(0));
        s.request(0);
        assert!(s.tick(0), "first rotation runs at once");
        s.request(10 * 60_000);
        assert!(!s.tick(10 * 60_000), "a block 10 min later waits");
        s.request(20 * 60_000);
        assert!(!s.tick(59 * 60_000));
        assert!(s.tick(h), "batched into one rotation at +1 h");
        assert!(!s.tick(h + 1));
        s.request(h + 61 * 60_000);
        assert!(s.tick(h + 61 * 60_000), "61 min after the last rotation runs at once");
    }

    #[test]
    fn the_beacon_key_comes_from_the_seed() {
        let mut rng = hp_crypto::test_rng::TestRng::seeded(9);
        let own = generate(1, 1, 1, true, 0, &mut rng);
        assert!(check_own(&own));
        assert_ne!(own.set.beacon_pub, [0; 32]);
        assert_eq!(own.set.beacon_pub, beacon_pub(&own.beacon_seed), "deterministic");
        let other = generate(1, 1, 1, true, 0, &mut rng);
        assert_ne!(other.set.beacon_pub, own.set.beacon_pub, "a fresh seed per set");
        // a beacon_pub that is not the seed's key is caught
        let wrong = OwnAddressKeySet { set: AddressKeySet { beacon_pub: other.set.beacon_pub, ..own.set }, beacon_seed: own.beacon_seed };
        assert!(!check_own(&wrong));
    }
}
