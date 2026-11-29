//! Incremental ML-KEM-768 for the ML-KEM Braid (M1b §1, §2.2; step-0 answer O2): one module
//! around libcrux 0.0.12's `incremental` API so it can be replaced. NEON is compiled out of the
//! whole build (`.cargo/config.toml`), so on ARM this is libcrux's portable code.
//!
//! - `ek = ek_vector (1152) ‖ ek_seed (32)`, `hek = H(ek) = SHA3-256(ek)` (FIPS 203; reading R1).
//! - `Encaps1(ek_seed, hek, m)` gives `ct1` (960 B, the compressed `u`) and `K`; `Encaps2` gives
//!   `ct2` (128 B); `ct1 ‖ ct2` and `K` equal one-shot `ML-KEM.Encaps_internal(ek, m)`.
//!
//! Residual (M1a §0.4): libcrux's `KeyPairBytes` has no mutable accessor and cannot be wiped.
//! The decapsulation key is therefore kept as its 64-byte seed (zeroizing) and expanded only for
//! the one `decaps` call.

use libcrux_ml_kem::mlkem768::incremental as inc;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::error::CryptoError;
use crate::ratchet::sha3_256;
use crate::secret::SecretBytes;

pub const EK_SEED_LEN: usize = 32;
pub const HEK_LEN: usize = 32;
pub const EK_VECTOR_LEN: usize = 1152;
pub const CT1_LEN: usize = 960;
pub const CT2_LEN: usize = 128;
/// Length of the encapsulation state kept between `encaps1` and `encaps2`.
pub const ENCAPS_STATE_LEN: usize = inc::encaps_state_len();

const _: () = assert!(inc::pk1_len() == EK_SEED_LEN + HEK_LEN && inc::pk2_len() == EK_VECTOR_LEN);

/// A Braid decapsulation key, held as its key-generation seed `d ‖ z`. Secret.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct DecapsKey([u8; 64]);

impl core::fmt::Debug for DecapsKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("DecapsKey(<redacted>)")
    }
}

impl DecapsKey {
    pub fn from_seed(seed: SecretBytes<64>) -> Self {
        Self(*seed.expose_secret())
    }
    /// The seed, for sealed state storage only.
    pub fn expose_seed(&self) -> &[u8; 64] {
        &self.0
    }
    /// An explicit copy, for transactional state updates in `hp-session` (not `Clone`).
    pub fn snapshot(&self) -> Self {
        Self(self.0)
    }
}

/// The encapsulation state between `encaps1` and `encaps2`. Secret.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct EncapsState(Box<[u8; ENCAPS_STATE_LEN]>);

impl core::fmt::Debug for EncapsState {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("EncapsState(<redacted>)")
    }
}

impl EncapsState {
    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        let mut s = Box::new([0u8; ENCAPS_STATE_LEN]);
        if b.len() != ENCAPS_STATE_LEN {
            return None;
        }
        s.copy_from_slice(b);
        Some(Self(s))
    }
    pub fn expose(&self) -> &[u8; ENCAPS_STATE_LEN] {
        &self.0
    }
    /// An explicit copy, for transactional state updates in `hp-session` (not `Clone`).
    pub fn snapshot(&self) -> Self {
        Self(self.0.clone())
    }
}

/// `KeyGen(d ‖ z)` → `(dk, ek_seed, hek, ek_vector)`.
pub fn keygen(seed: SecretBytes<64>) -> (DecapsKey, [u8; EK_SEED_LEN], [u8; HEK_LEN], Box<[u8; EK_VECTOR_LEN]>) {
    let kp = inc::KeyPairBytes::from_seed(*seed.expose_secret());
    let pk1 = kp.pk1();
    let mut ek_seed = [0u8; EK_SEED_LEN];
    ek_seed.copy_from_slice(&pk1[..EK_SEED_LEN]);
    let mut hek = [0u8; HEK_LEN];
    hek.copy_from_slice(&pk1[EK_SEED_LEN..]);
    let mut ek_vector = Box::new([0u8; EK_VECTOR_LEN]);
    ek_vector.copy_from_slice(kp.pk2());
    (DecapsKey::from_seed(seed), ek_seed, hek, ek_vector)
}

/// `Encaps1(ek_seed, hek, m)` → `(state, ct1, K)`.
pub fn encaps1(ek_seed: &[u8; EK_SEED_LEN], hek: &[u8; HEK_LEN], m: SecretBytes<32>) -> Result<(EncapsState, [u8; CT1_LEN], SecretBytes<32>), CryptoError> {
    let mut pk1 = [0u8; EK_SEED_LEN + HEK_LEN];
    pk1[..EK_SEED_LEN].copy_from_slice(ek_seed);
    pk1[EK_SEED_LEN..].copy_from_slice(hek);
    let mut state = Box::new([0u8; ENCAPS_STATE_LEN]);
    let mut ss = [0u8; 32];
    let ct1 = inc::encapsulate1(&pk1, *m.expose_secret(), &mut state[..], &mut ss).map_err(|_| CryptoError::InvalidLength)?;
    let out = (EncapsState(state), ct1.value, SecretBytes::from_array(ss));
    ss.zeroize();
    Ok(out)
}

/// `Encaps2(state, ek_vector)` → `ct2`.
pub fn encaps2(state: &EncapsState, ek_vector: &[u8; EK_VECTOR_LEN]) -> [u8; CT2_LEN] {
    inc::encapsulate2(&state.0, ek_vector).value
}

/// `Decaps(dk, ct1, ct2)` = `ML-KEM.Decaps_internal(dk, ct1 ‖ ct2)` (implicit rejection).
pub fn decaps(dk: &DecapsKey, ct1: &[u8; CT1_LEN], ct2: &[u8; CT2_LEN]) -> Result<SecretBytes<32>, CryptoError> {
    let kp = inc::KeyPairBytes::from_seed(dk.0);
    let c1 = inc::Ciphertext1 { value: *ct1 };
    let c2 = inc::Ciphertext2 { value: *ct2 };
    let ss = inc::decapsulate_incremental_key(kp.as_ref(), &c1, &c2).map_err(|_| CryptoError::InvalidLength)?;
    Ok(SecretBytes::from_array(ss))
}

/// The receiver's checks on a completed `ek_vector` (M1b §5.5): `SHA3-256(ek_vector ‖ ek_seed)
/// = hek`, and the FIPS 203 §7.2 modulus check.
pub fn validate(ek_seed: &[u8; EK_SEED_LEN], hek: &[u8; HEK_LEN], ek_vector: &[u8; EK_VECTOR_LEN]) -> bool {
    let mut ek = [0u8; EK_VECTOR_LEN + EK_SEED_LEN];
    ek[..EK_VECTOR_LEN].copy_from_slice(ek_vector);
    ek[EK_VECTOR_LEN..].copy_from_slice(ek_seed);
    if &sha3_256(&ek) != hek {
        return false;
    }
    let mut pk1 = [0u8; EK_SEED_LEN + HEK_LEN];
    pk1[..EK_SEED_LEN].copy_from_slice(ek_seed);
    pk1[EK_SEED_LEN..].copy_from_slice(hek);
    inc::validate_pk_bytes(&pk1, ek_vector).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{mlkem, MlKem768PublicKey};
    use crate::test_rng::TestRng;
    use rand_core::Rng;

    /// O2: the incremental functions against one-shot ML-KEM, for random seeds.
    #[test]
    fn incremental_equals_one_shot() {
        let mut rng = TestRng::seeded(77);
        for _ in 0..200 {
            let mut seed = [0u8; 64];
            rng.fill_bytes(&mut seed);
            let mut m = [0u8; 32];
            rng.fill_bytes(&mut m);
            let (dk, ek_seed, hek, ek_vector) = keygen(SecretBytes::from_array(seed));
            assert!(validate(&ek_seed, &hek, &ek_vector));
            let mut ek = [0u8; 1184];
            ek[..1152].copy_from_slice(&ek_vector[..]);
            ek[1152..].copy_from_slice(&ek_seed);
            assert_eq!(sha3_256(&ek), hek, "R1: hek = H(ek), FIPS order");
            let one = mlkem::generate_key_pair(seed);
            assert_eq!(one.public_key().as_slice(), &ek);
            let (ct, ss) = mlkem::encapsulate(&MlKem768PublicKey::from(ek), m);
            let (st, ct1, ss1) = encaps1(&ek_seed, &hek, SecretBytes::from_array(m)).unwrap();
            let ct2 = encaps2(&st, &ek_vector);
            assert_eq!(&ct.as_slice()[..960], &ct1[..]);
            assert_eq!(&ct.as_slice()[960..], &ct2[..]);
            assert_eq!(&ss[..], ss1.expose_secret());
            assert_eq!(decaps(&dk, &ct1, &ct2).unwrap().expose_secret(), &ss[..]);
        }
    }

    #[test]
    fn tampered_ek_vector_is_rejected() {
        let (_, ek_seed, hek, mut ek_vector) = keygen(SecretBytes::from_array([3u8; 64]));
        ek_vector[0] ^= 1;
        assert!(!validate(&ek_seed, &hek, &ek_vector));
    }
}
