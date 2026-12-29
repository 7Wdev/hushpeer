//! Presence on the DHT (HLD §7.2; M4 spec §3.2). The layout is M0 §6.7 (`PresencePlain`,
//! `PresenceSealed`); the blinding is M0 §4.3 (`BlindingFactor`, `blind_ed25519`, `blind`).

use hp_crypto::{derive_key, labels, BlindedSigningKey, BlindingFactor, Ed25519PublicKey, HybridSigningKey, RandomNonceAead, SecretBytes};
use hp_wire::consts::{PRESENCE_PLAIN_LEN, PRESENCE_SEALED_LEN};
use hp_wire::presence::{PresencePlain, PresenceSealed};
use n0_mainline::MutableItem;

use crate::dht::DhtApi;
use rand_core::CryptoRng;

use crate::NetError;

/// The presence epoch of `unix_s` (`PRESENCE_EPOCH`, 6 h).
pub fn epoch_of(unix_s: u64) -> u64 {
    unix_s / hp_wire::consts::PRESENCE_EPOCH.as_secs()
}

fn seal_key(addr_key: &SecretBytes<32>, epoch: u64) -> SecretBytes<32> {
    let mut m = [0u8; 40];
    m[..32].copy_from_slice(addr_key.expose_secret());
    m[32..].copy_from_slice(&epoch.to_be_bytes());
    let k = derive_key::<32>(&labels::PRESENCE_SEAL, &m);
    zeroize::Zeroize::zeroize(&mut m);
    k
}

/// `PresenceSealed` bytes: `AAD ‖ nonce ‖ ciphertext ‖ tag`, under the epoch's seal key.
pub fn seal(plain: &PresencePlain, addr_key: &SecretBytes<32>, epoch: u64, rng: &mut dyn CryptoRng) -> Result<[u8; PRESENCE_SEALED_LEN], NetError> {
    let p = plain.encode().map_err(|_| NetError::Encode)?;
    let mut out = [0u8; PRESENCE_SEALED_LEN];
    out[..2].copy_from_slice(&PresenceSealed::AAD);
    RandomNonceAead::new(seal_key(addr_key, epoch)).seal(rng, &PresenceSealed::AAD, &p, &mut out[2..]).map_err(|_| NetError::Encode)?;
    Ok(out)
}

/// Opens a sealed record; `None` if it is not for this key and epoch, or malformed.
pub fn open(bytes: &[u8], addr_key: &SecretBytes<32>, epoch: u64) -> Option<PresencePlain> {
    PresenceSealed::decode(bytes).ok()?;
    let mut p = [0u8; PRESENCE_PLAIN_LEN];
    RandomNonceAead::new(seal_key(addr_key, epoch)).open(&PresenceSealed::AAD, &bytes[2..], &mut p).ok()?;
    PresencePlain::decode(&p).ok()
}

/// BEP-44 signable bytes, no salt: `3:seqi<seq>e1:v<len>:<value>` (the crate's encoder is private).
pub fn signable(seq: i64, value: &[u8]) -> Vec<u8> {
    let mut v = format!("3:seqi{seq}e1:v{}:", value.len()).into_bytes();
    v.extend_from_slice(value);
    v
}

/// The device's blinded key for `epoch`: `(A', BEP-44 item)` for a sealed value.
pub fn signed_item(dsk: &HybridSigningKey, addr_key: &SecretBytes<32>, device_id: &[u8; 16], epoch: u64, seq: i64, value: &[u8]) -> MutableItem {
    let a = dsk.verifying_key().ed25519();
    let h = BlindingFactor::derive(addr_key, device_id, &a, epoch);
    let bsk = dsk.blind_ed25519(&h);
    blinded_item(&bsk, seq, value)
}

/// The item of a blinded key: a device's presence, or the account beacon (M5a §6.3).
pub fn blinded_item(bsk: &BlindedSigningKey, seq: i64, value: &[u8]) -> MutableItem {
    let sig = bsk.sign(&signable(seq, value));
    MutableItem::new_signed_unchecked(*bsk.public_key().as_bytes(), *sig.as_bytes(), value, seq, None)
}

/// Publishes `plain` for `epoch` (`seq` = the record's timestamp).
pub async fn publish<D: DhtApi>(dht: &D, dsk: &HybridSigningKey, addr_key: &SecretBytes<32>, device_id: &[u8; 16], epoch: u64, plain: &PresencePlain, rng: &mut dyn CryptoRng) -> Result<(), NetError> {
    let value = seal(plain, addr_key, epoch, rng)?;
    let item = signed_item(dsk, addr_key, device_id, epoch, plain.timestamp as i64, &value);
    dht.put_mutable(item).await
}

/// Looks up a contact device's record for `epoch`: the first valid item that opens.
pub async fn lookup<D: DhtApi>(dht: &D, a: &Ed25519PublicKey, addr_key: &SecretBytes<32>, device_id: &[u8; 16], epoch: u64) -> Option<PresencePlain> {
    let h = BlindingFactor::derive(addr_key, device_id, a, epoch);
    let ap = a.blind(&h).ok()?;
    let key = SecretBytes::from_array(*addr_key.expose_secret());
    let item = dht.get_mutable_first(*ap.as_bytes(), move |i| open(i.value(), &key, epoch).is_some()).await?;
    open(item.value(), addr_key, epoch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hp_crypto::test_rng::TestRng;

    fn plain() -> PresencePlain {
        PresencePlain { timestamp: 1_765_000_000, nat_class: hp_wire::presence::NatClass::PortRestricted, ipv4: Some(([147, 235, 220, 220], 55118)), mapped_port: None, ipv6: Vec::new(), node_key: [7; 32], anchors: Vec::new(), onion: None }
    }

    #[test]
    fn seal_open_round_trip_and_wrong_key_or_epoch() {
        let mut rng = TestRng::seeded(1);
        let k = SecretBytes::from_array([3; 32]);
        let s = seal(&plain(), &k, 100, &mut rng).unwrap();
        assert_eq!(open(&s, &k, 100), Some(plain()));
        assert_eq!(open(&s, &k, 101), None, "another epoch's key");
        assert_eq!(open(&s, &SecretBytes::from_array([4; 32]), 100), None, "another addr_key");
        let s2 = seal(&plain(), &k, 100, &mut rng).unwrap();
        assert_ne!(s[..], s2[..], "a fresh nonce per publication");
    }

    #[test]
    fn blinded_item_verifies_under_the_contacts_derived_key() {
        let mut rng = TestRng::seeded(2);
        let dsk = HybridSigningKey::generate(&mut rng);
        let k = SecretBytes::from_array([5; 32]);
        let dev = [9u8; 16];
        let value = seal(&plain(), &k, 7, &mut rng).unwrap();
        let item = signed_item(&dsk, &k, &dev, 7, 1, &value);
        // a contact derives A' from A, addr_key, device_id and the epoch
        let a = dsk.verifying_key().ed25519();
        let ap = a.blind(&BlindingFactor::derive(&k, &dev, &a, 7)).unwrap();
        assert_eq!(item.key(), ap.as_bytes());
        // the signature verifies under A' over the BEP-44 signable bytes
        let vk = ed25519_dalek::VerifyingKey::from_bytes(ap.as_bytes()).unwrap();
        let sig = ed25519_dalek::Signature::from_bytes(item.signature());
        assert!(vk.verify_strict(&signable(1, &value), &sig).is_ok());
        // another epoch gives an unrelated key
        let ap8 = a.blind(&BlindingFactor::derive(&k, &dev, &a, 8)).unwrap();
        assert_ne!(ap8.as_bytes(), ap.as_bytes());
    }
}
