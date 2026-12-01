//! The relay role's identity (M4 spec §4.2): a weekly Ed25519 relay key with a proof of work,
//! the relay swarm infohash, and `RelayHello`, which binds the relay key to the link's
//! `node_key` (so a client knows the anchor it reached is the relay it chose).
//!
//! - Week: `unix_s / 604 800` (weeks since the epoch). A hello of the current or the previous
//!   week is accepted.
//! - Proof of work: `Argon2id(relay_key ‖ week_be4 ‖ nonce_be8, salt = BLAKE3(LABEL)[..16],
//!   REQUEST profile)` has `bits` leading zero bits (`RELAY_POW_BITS` in production; tests may
//!   use fewer, because each evaluation costs about 20 ms).
//! - Swarm: `IH_relay(day) = BLAKE3(LABEL_RELAY_SWARM ‖ day_be4)[..20]`, `day = unix_s / 86 400`.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use hp_crypto::labels::{NET_RELAY_HELLO, NET_RELAY_POW, NET_RELAY_SWARM};
use hp_crypto::{argon2id, hash, Argon2Profile};
use hp_wire::net::RelayHello;

pub const WEEK_S: u64 = 7 * 86_400;

pub fn week_of(unix_s: u64) -> u32 {
    (unix_s / WEEK_S) as u32
}

pub fn day_of(unix_s: u64) -> u32 {
    (unix_s / 86_400) as u32
}

/// `IH_relay(day)`.
pub fn swarm_infohash(day: u32) -> [u8; 20] {
    let mut m = NET_RELAY_SWARM.as_str().as_bytes().to_vec();
    m.extend_from_slice(&day.to_be_bytes());
    let h = hash(&m);
    let mut ih = [0u8; 20];
    ih.copy_from_slice(&h[..20]);
    ih
}

fn pow_salt() -> [u8; 16] {
    let h = hash(NET_RELAY_POW.as_str().as_bytes());
    let mut s = [0u8; 16];
    s.copy_from_slice(&h[..16]);
    s
}

fn leading_zero_bits(b: &[u8]) -> u32 {
    let mut n = 0;
    for x in b {
        if *x == 0 {
            n += 8;
        } else {
            return n + x.leading_zeros();
        }
    }
    n
}

/// Whether `nonce` is a valid proof of work for `relay_key` in `week`.
pub fn pow_ok(relay_key: &[u8; 32], week: u32, nonce: u64, bits: u32) -> bool {
    let mut m = relay_key.to_vec();
    m.extend_from_slice(&week.to_be_bytes());
    m.extend_from_slice(&nonce.to_be_bytes());
    match argon2id(Argon2Profile::RequestWork, &m, &pow_salt()) {
        Ok(h) => leading_zero_bits(h.expose_secret()) >= bits,
        Err(_) => false,
    }
}

/// Finds a proof of work (blocking: run it on a blocking thread). About 2^bits evaluations.
pub fn mine(relay_key: &[u8; 32], week: u32, bits: u32, start: u64) -> u64 {
    let mut nonce = start;
    while !pow_ok(relay_key, week, nonce, bits) {
        nonce = nonce.wrapping_add(1);
    }
    nonce
}

fn hello_signable(node_key: &[u8; 32], week: u32) -> Vec<u8> {
    let mut m = NET_RELAY_HELLO.as_str().as_bytes().to_vec();
    m.extend_from_slice(node_key);
    m.extend_from_slice(&week.to_be_bytes());
    m
}

/// A relay's weekly identity. The key is secret (zeroized on drop by `ed25519-dalek`).
pub struct RelayIdentity {
    sk: SigningKey,
    pub week: u32,
    pub nonce: u64,
}

impl RelayIdentity {
    /// A new key for `week` with its proof of work (blocking).
    pub fn new(seed: [u8; 32], week: u32, bits: u32) -> Self {
        let sk = SigningKey::from_bytes(&seed);
        let nonce = mine(sk.verifying_key().as_bytes(), week, bits, 0);
        Self { sk, week, nonce }
    }

    pub fn relay_key(&self) -> [u8; 32] {
        *self.sk.verifying_key().as_bytes()
    }

    /// The hello for a link whose local `node_key` is `node_key`.
    pub fn hello(&self, node_key: &[u8; 32], caps: u8, rate_cap_kbit: u32) -> RelayHello {
        let sig = self.sk.sign(&hello_signable(node_key, self.week));
        RelayHello { relay_key: self.relay_key(), week: self.week, pow_nonce: self.nonce, caps, rate_cap_kbit, sig: sig.to_bytes() }
    }
}

/// A client's check of a hello received on a link to `node_key` (the relay's QUIC key): the
/// week is current or previous, the proof of work holds, and the signature binds the relay key
/// to this link.
pub fn verify_hello(h: &RelayHello, node_key: &[u8; 32], now_week: u32, bits: u32) -> bool {
    if h.week != now_week && h.week.wrapping_add(1) != now_week {
        return false;
    }
    let Ok(vk) = VerifyingKey::from_bytes(&h.relay_key) else { return false };
    if vk.verify_strict(&hello_signable(node_key, h.week), &Signature::from_bytes(&h.sig)).is_err() {
        return false;
    }
    pow_ok(&h.relay_key, h.week, h.pow_nonce, bits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_binds_the_relay_key_to_the_link_and_needs_the_pow() {
        let id = RelayIdentity::new([7; 32], 2_918, 4);
        let nk = [9u8; 32];
        let h = id.hello(&nk, 2, 256);
        assert!(verify_hello(&h, &nk, 2_918, 4));
        assert!(verify_hello(&h, &nk, 2_919, 4), "previous week");
        assert!(!verify_hello(&h, &nk, 2_920, 4), "two weeks old");
        assert!(!verify_hello(&h, &[8; 32], 2_918, 4), "another link");
        let mut bad = h.clone();
        bad.pow_nonce = bad.pow_nonce.wrapping_add(1);
        // a neighbouring nonce almost never also has 4 zero bits: check it is rejected or valid
        assert_eq!(verify_hello(&bad, &nk, 2_918, 4), pow_ok(&bad.relay_key, 2_918, bad.pow_nonce, 4));
        let mut forged = h.clone();
        forged.sig[0] ^= 1;
        assert!(!verify_hello(&forged, &nk, 2_918, 4));
        assert_ne!(swarm_infohash(20_000), swarm_infohash(20_001));
    }
}
