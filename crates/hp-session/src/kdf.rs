//! The Triple Ratchet's KDFs (M1b §5.1, §5.5, §5.6, §5.7; step-0 answer A2). Info strings are
//! raw (no length prefix).

use hp_crypto::labels::ratchet::*;
use hp_crypto::{hkdf_sha256, hmac_sha256, SecretBytes};

fn split3(o: &SecretBytes<96>) -> (SecretBytes<32>, SecretBytes<32>, SecretBytes<32>) {
    let b = o.expose_secret();
    let mut x = [0u8; 32];
    let mut y = [0u8; 32];
    let mut z = [0u8; 32];
    x.copy_from_slice(&b[..32]);
    y.copy_from_slice(&b[32..64]);
    z.copy_from_slice(&b[64..]);
    (SecretBytes::from_array(x), SecretBytes::from_array(y), SecretBytes::from_array(z))
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

/// `KDF_RK_HE(rk, dh_out)` → (root key, chain key, next header key).
pub fn kdf_rk_he(rk: &SecretBytes<32>, dh: &SecretBytes<32>) -> (SecretBytes<32>, SecretBytes<32>, SecretBytes<32>) {
    split3(&hkdf_sha256::<96>(rk.expose_secret(), dh.expose_secret(), RK_HE_INFO))
}

/// `KDF_CK(ck)` → (next chain key, message key): `mk = HMAC(ck, 0x01)`, `ck' = HMAC(ck, 0x02)`.
pub fn kdf_ck(ck: &SecretBytes<32>) -> (SecretBytes<32>, SecretBytes<32>) {
    (hmac_sha256(ck, &[0x02]), hmac_sha256(ck, &[0x01]))
}

/// `KDF_SCKA_INIT(sk)` → (root key, c1, c2).
pub fn kdf_scka_init(sk: &SecretBytes<32>) -> (SecretBytes<32>, SecretBytes<32>, SecretBytes<32>) {
    split3(&hkdf_sha256::<96>(&[0u8; 32], sk.expose_secret(), &cat(&[SPQR_PROTOCOL_INFO, CHAIN_START])))
}

/// `KDF_SCKA_RK(rk, key)` → (root key, c1, c2).
pub fn kdf_scka_rk(rk: &SecretBytes<32>, key: &SecretBytes<32>) -> (SecretBytes<32>, SecretBytes<32>, SecretBytes<32>) {
    split3(&hkdf_sha256::<96>(rk.expose_secret(), key.expose_secret(), &cat(&[SPQR_PROTOCOL_INFO, CHAIN_ADD_EPOCH])))
}

/// `KDF_SCKA_CK(ck, ctr)` → (next chain key, message key).
pub fn kdf_scka_ck(ck: &SecretBytes<32>, ctr: u32) -> (SecretBytes<32>, SecretBytes<32>) {
    let o = hkdf_sha256::<64>(&[0u8; 32], ck.expose_secret(), &cat(&[SPQR_PROTOCOL_INFO, CHAIN_NEXT, &ctr.to_be_bytes()]));
    let b = o.expose_secret();
    let mut c = [0u8; 32];
    let mut m = [0u8; 32];
    c.copy_from_slice(&b[..32]);
    m.copy_from_slice(&b[32..]);
    (SecretBytes::from_array(c), SecretBytes::from_array(m))
}

/// Braid `KDF_OK(ss, epoch)`.
pub fn kdf_ok(ss: &SecretBytes<32>, epoch: u64) -> SecretBytes<32> {
    hkdf_sha256(&[0u8; 32], ss.expose_secret(), &cat(&[BRAID_PROTOCOL_INFO, SCKA_KEY, &epoch.to_be_bytes()]))
}

/// `KDF_HYBRID(ec_mk, pq_mk)`.
pub fn kdf_hybrid(ec_mk: &SecretBytes<32>, pq_mk: &SecretBytes<32>) -> SecretBytes<32> {
    hkdf_sha256(pq_mk.expose_secret(), ec_mk.expose_secret(), TR_PROTOCOL_INFO)
}

/// Copies a secret (state snapshots).
pub fn dup(k: &SecretBytes<32>) -> SecretBytes<32> {
    SecretBytes::from_array(*k.expose_secret())
}
