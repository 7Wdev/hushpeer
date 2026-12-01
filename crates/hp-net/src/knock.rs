//! The knock (M4 spec §4.4, tier 4). The initiator announces on the target device's knock
//! infohash, which only holders of its address key can compute, and sends QUIC Initials to the
//! target's presence candidates. The target polls its own infohash and, for each new announcer,
//! sends punch datagrams there for `PUNCH_WINDOW`, which opens its NAT toward the initiator; the
//! initiator's Initials then get through and the target accepts the connection.

use hp_crypto::labels::NET_KNOCK;
use hp_crypto::SecretBytes;
use hp_wire::consts::{KNOCK_SLOT, QUIC_DATAGRAM_LEN};

/// The knock slot of a unix time (seconds).
pub fn slot_of(unix_s: u64) -> u64 {
    unix_s / KNOCK_SLOT.as_secs()
}

/// `IH_knock(dev, slot) = BLAKE3(LABEL_KNOCK ‖ addr_key ‖ device_id ‖ slot_be8)[..20]`.
pub fn infohash(addr_key: &SecretBytes<32>, device_id: &[u8; 16], slot: u64) -> [u8; 20] {
    let mut m = Vec::with_capacity(NET_KNOCK.as_str().len() + 32 + 16 + 8);
    m.extend_from_slice(NET_KNOCK.as_str().as_bytes());
    m.extend_from_slice(addr_key.expose_secret());
    m.extend_from_slice(device_id);
    m.extend_from_slice(&slot.to_be_bytes());
    let h = hp_crypto::hash(&m);
    let mut ih = [0u8; 20];
    ih.copy_from_slice(&h[..20]);
    ih
}

/// The slots to announce on at `unix_s`: the current one, and the next in the slot's last minute
/// (so a target that polls just after the boundary still finds the announcement).
pub fn announce_slots(unix_s: u64) -> Vec<u64> {
    let s = slot_of(unix_s);
    let into = unix_s % KNOCK_SLOT.as_secs();
    if into + 60 >= KNOCK_SLOT.as_secs() { vec![s, s + 1] } else { vec![s] }
}

/// The slots a target polls at `unix_s`: the current one and the previous (an initiator may
/// have announced just before the boundary).
pub fn poll_slots(unix_s: u64) -> [u64; 2] {
    let s = slot_of(unix_s);
    [s, s.saturating_sub(1)]
}

/// A punch datagram: random bytes of the masked-envelope length, indistinguishable from QUIC
/// traffic on the wire (N5); the receiver's QUIC endpoint drops it.
pub fn punch_datagram(rng: &mut dyn rand_core::CryptoRng) -> Vec<u8> {
    let mut d = vec![0u8; QUIC_DATAGRAM_LEN];
    rng.fill_bytes(&mut d);
    // never start with 'd' (0x64): the DHT hook would take it for KRPC
    if d[0] == b'd' {
        d[0] = 0;
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infohash_depends_on_every_input_and_slots_overlap_at_the_boundary() {
        let k = SecretBytes::from_array([1; 32]);
        let base = infohash(&k, &[2; 16], 7);
        assert_ne!(base, infohash(&SecretBytes::from_array([3; 32]), &[2; 16], 7));
        assert_ne!(base, infohash(&k, &[4; 16], 7));
        assert_ne!(base, infohash(&k, &[2; 16], 8));
        let slot = KNOCK_SLOT.as_secs();
        assert_eq!(announce_slots(10 * slot + 5), vec![10]);
        assert_eq!(announce_slots(11 * slot - 30), vec![10, 11]);
        assert_eq!(poll_slots(11 * slot + 5), [11, 10]);
    }
}
