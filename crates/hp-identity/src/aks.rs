//! Address key sets and their rotation (HLD §5.1, §5.6; M1a spec §8.1–§8.4).

use hp_wire::consts::{AKS_OLD_LISTEN, KEY_ROTATION_BATCH};
use hp_wire::{AddressKeySet, SecretKey32};
use rand_core::CryptoRng;

/// A fresh address key set: random `tag_key`, `addr_key`, `intro_key` (when permitted) and
/// `mbox_count` mailbox keys.
pub fn generate(aks_version: u64, effective_epoch: u64, intro_permitted: bool, mbox_count: usize, rng: &mut dyn CryptoRng) -> AddressKeySet {
    let mut k = || {
        let mut b = [0u8; 32];
        rng.fill_bytes(&mut b);
        SecretKey32::from_bytes(b)
    };
    let tag_key = k();
    let addr_key = k();
    let intro_key = if intro_permitted { Some(k()) } else { None };
    let mbox_keys = (0..mbox_count).map(|_| k()).collect();
    AddressKeySet { aks_version, effective_epoch, tag_key, addr_key, intro_key, mbox_keys }
}

/// Tag epoch of a Unix time in milliseconds (HLD §8.1, 24 h).
pub fn tag_epoch(now_ms: u64) -> u64 {
    now_ms / 1000 / 86_400
}

/// Last epoch on which a device keeps listening on its previous own set (§8.3).
pub fn listen_until(new_effective_epoch: u64) -> u64 {
    new_effective_epoch + u64::from(AKS_OLD_LISTEN) - 1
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
        let due = self.last_rotation_ms.is_none_or(|last| now_ms >= last.saturating_add(KEY_ROTATION_BATCH.as_secs() * 1000));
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
}
