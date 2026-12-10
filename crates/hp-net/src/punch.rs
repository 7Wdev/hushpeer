//! Punch signalling (M4 spec §4.5, tier 3): the sealed part of `PunchRequest`/`PunchForward`.
//!
//! Plaintext, fixed `PUNCH_PLAIN_LEN` (111 B): `n` u8 (0..=3) ‖ 3 × candidate `Endpoint`
//! (unused ones zero) ‖ the initiator's `node_key` 32 ‖ nonce 16 ‖ timestamp u64 (Unix s).
//! Sealed with XChaCha20-Poly1305 (random nonce) under
//! `derive_key(LABEL_PUNCH, addr_key_B ‖ u64_be(e))`, `e` the presence epoch: only holders of
//! B's address key (its contacts) can make a request B accepts, and the anchor learns nothing.

use std::net::{Ipv4Addr, SocketAddrV4};

use hp_crypto::{derive_key, labels, RandomNonceAead, SecretBytes};
use hp_wire::consts::{ENDPOINT_LEN, PUNCH_PLAIN_LEN, PUNCH_SEALED_LEN};
use rand_core::CryptoRng;

/// A request older or newer than this (seconds) is ignored (§4.5).
pub const PUNCH_CLOCK_SKEW_S: u64 = 60;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PunchPlain {
    /// The initiator's candidate addresses (at most 3).
    pub candidates: Vec<SocketAddrV4>,
    pub node_key: [u8; 32],
    pub nonce: [u8; 16],
    pub timestamp: u64,
}

fn key(addr_key: &SecretBytes<32>, epoch: u64) -> SecretBytes<32> {
    let mut m = [0u8; 40];
    m[..32].copy_from_slice(addr_key.expose_secret());
    m[32..].copy_from_slice(&epoch.to_be_bytes());
    let k = derive_key::<32>(&labels::NET_PUNCH, &m);
    zeroize::Zeroize::zeroize(&mut m);
    k
}

fn encode(p: &PunchPlain) -> Option<[u8; PUNCH_PLAIN_LEN]> {
    if p.candidates.len() > 3 {
        return None;
    }
    let mut b = [0u8; PUNCH_PLAIN_LEN];
    b[0] = p.candidates.len() as u8;
    for (i, c) in p.candidates.iter().enumerate() {
        let e = hp_wire::Endpoint::ipv4(c.ip().octets(), c.port());
        let at = 1 + i * ENDPOINT_LEN;
        b[at..at + 16].copy_from_slice(&e.addr);
        b[at + 16..at + 18].copy_from_slice(&e.port.to_be_bytes());
    }
    let o = 1 + 3 * ENDPOINT_LEN;
    b[o..o + 32].copy_from_slice(&p.node_key);
    b[o + 32..o + 48].copy_from_slice(&p.nonce);
    b[o + 48..o + 56].copy_from_slice(&p.timestamp.to_be_bytes());
    Some(b)
}

fn decode(b: &[u8; PUNCH_PLAIN_LEN]) -> Option<PunchPlain> {
    let n = usize::from(b[0]);
    if n > 3 {
        return None;
    }
    let mut candidates = Vec::with_capacity(n);
    for i in 0..3 {
        let at = 1 + i * ENDPOINT_LEN;
        let addr = &b[at..at + 16];
        let port = u16::from_be_bytes([b[at + 16], b[at + 17]]);
        if i < n {
            // IPv4-mapped only (the DHT socket is IPv4)
            if addr[..10] != [0; 10] || addr[10..12] != [0xff, 0xff] || port == 0 {
                return None;
            }
            candidates.push(SocketAddrV4::new(Ipv4Addr::new(addr[12], addr[13], addr[14], addr[15]), port));
        } else if addr.iter().any(|x| *x != 0) || port != 0 {
            return None;
        }
    }
    let o = 1 + 3 * ENDPOINT_LEN;
    let mut node_key = [0u8; 32];
    node_key.copy_from_slice(&b[o..o + 32]);
    let mut nonce = [0u8; 16];
    nonce.copy_from_slice(&b[o + 32..o + 48]);
    let mut ts = [0u8; 8];
    ts.copy_from_slice(&b[o + 48..o + 56]);
    Some(PunchPlain { candidates, node_key, nonce, timestamp: u64::from_be_bytes(ts) })
}

/// Seals a request for the device whose address key is `addr_key`.
pub fn seal(p: &PunchPlain, addr_key: &SecretBytes<32>, epoch: u64, rng: &mut dyn CryptoRng) -> Option<[u8; PUNCH_SEALED_LEN]> {
    let plain = encode(p)?;
    let mut out = [0u8; PUNCH_SEALED_LEN];
    RandomNonceAead::new(key(addr_key, epoch)).seal(rng, &[], &plain, &mut out).ok()?;
    Some(out)
}

/// M4 §15.28: seals an invite punch (`InvitePunch`) under an invite's `punch_key`
/// (`InviteSecrets::punch_key`, derived from the link's seed under its own label). Only holders
/// of the invite link can make one.
pub fn seal_invite(p: &PunchPlain, punch_key: &SecretBytes<32>, rng: &mut dyn CryptoRng) -> Option<[u8; PUNCH_SEALED_LEN]> {
    let plain = encode(p)?;
    let mut out = [0u8; PUNCH_SEALED_LEN];
    RandomNonceAead::new(SecretBytes::from_array(*punch_key.expose_secret())).seal(rng, &[], &plain, &mut out).ok()?;
    Some(out)
}

/// Opens an invite punch under `punch_key` and checks its timestamp (± `PUNCH_CLOCK_SKEW_S`
/// around `now_s`). The caller keeps a nonce cache for that window (replays).
pub fn open_invite(sealed: &[u8; PUNCH_SEALED_LEN], punch_key: &SecretBytes<32>, now_s: u64) -> Option<PunchPlain> {
    let mut plain = [0u8; PUNCH_PLAIN_LEN];
    RandomNonceAead::new(SecretBytes::from_array(*punch_key.expose_secret())).open(&[], sealed, &mut plain).ok()?;
    let p = decode(&plain);
    zeroize::Zeroize::zeroize(&mut plain);
    let p = p?;
    (p.timestamp.abs_diff(now_s) <= PUNCH_CLOCK_SKEW_S).then_some(p)
}

/// Opens a request with this device's address key, for the current or the previous epoch, and
/// checks its timestamp (± `PUNCH_CLOCK_SKEW_S` around `now_s`).
pub fn open(sealed: &[u8; PUNCH_SEALED_LEN], addr_key: &SecretBytes<32>, epoch: u64, now_s: u64) -> Option<PunchPlain> {
    for e in [epoch, epoch.saturating_sub(1)] {
        let mut plain = [0u8; PUNCH_PLAIN_LEN];
        if RandomNonceAead::new(key(addr_key, e)).open(&[], sealed, &mut plain).is_ok() {
            let p = decode(&plain)?;
            return (p.timestamp.abs_diff(now_s) <= PUNCH_CLOCK_SKEW_S).then_some(p);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use hp_crypto::test_rng::TestRng;

    #[test]
    fn seal_open_and_rejections() {
        let mut rng = TestRng::seeded(5);
        let k = SecretBytes::from_array([4; 32]);
        let p = PunchPlain { candidates: vec!["192.0.2.1:5000".parse().unwrap(), "192.0.2.1:6000".parse().unwrap()], node_key: [7; 32], nonce: [8; 16], timestamp: 1_765_000_000 };
        let s = seal(&p, &k, 100, &mut rng).unwrap();
        assert_eq!(open(&s, &k, 100, 1_765_000_010), Some(p.clone()));
        assert_eq!(open(&s, &k, 101, 1_765_000_010), Some(p.clone()), "previous epoch");
        assert_eq!(open(&s, &k, 102, 1_765_000_010), None, "two epochs on");
        assert_eq!(open(&s, &SecretBytes::from_array([5; 32]), 100, 1_765_000_010), None, "another device");
        assert_eq!(open(&s, &k, 100, 1_765_000_100), None, "stale");
        let four = PunchPlain { candidates: vec!["192.0.2.1:1".parse().unwrap(); 4], ..p };
        assert!(seal(&four, &k, 100, &mut rng).is_none());
    }

    #[test]
    fn invite_punch_seal_open_and_rejections() {
        let mut rng = TestRng::seeded(6);
        let k = SecretBytes::from_array([9; 32]);
        let p = PunchPlain { candidates: vec!["192.0.2.7:5000".parse().unwrap()], node_key: [3; 32], nonce: [1; 16], timestamp: 1_765_000_000 };
        let s = seal_invite(&p, &k, &mut rng).unwrap();
        assert_eq!(open_invite(&s, &k, 1_765_000_059), Some(p.clone()));
        assert_eq!(open_invite(&s, &SecretBytes::from_array([8; 32]), 1_765_000_000), None, "another invite");
        assert_eq!(open_invite(&s, &k, 1_765_000_061), None, "stale");
        assert_eq!(open_invite(&s, &k, 1_764_999_939), None, "from the future");
        let mut bad = s;
        bad[40] ^= 1;
        assert_eq!(open_invite(&bad, &k, 1_765_000_000), None, "tampered");
        // the two kinds never open under each other's keys (tier 3 derives its key from the address key)
        assert_eq!(open(&s, &k, 100, 1_765_000_000), None);
        let t = seal(&p, &k, 100, &mut rng).unwrap();
        assert_eq!(open_invite(&t, &k, 1_765_000_000), None);
    }
}
