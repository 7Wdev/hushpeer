//! X-Wing KEM, draft-connolly-cfrg-xwing-kem-11 (spec §3), on libcrux ML-KEM-768,
//! x25519-dalek and libcrux SHA-3.

use rand_core::CryptoRng;
use x25519_dalek::{PublicKey as X25519Public, StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::backend::{mlkem, MlKem768Ciphertext, MlKem768PrivateKey, MlKem768PublicKey};
use crate::error::CryptoError;
use crate::labels::external::XWING_LABEL;
use crate::params::{
    MLKEM768_CIPHERTEXT_LEN, MLKEM768_PUBLIC_KEY_LEN, MLKEM768_SECRET_KEY_LEN, XWING_CIPHERTEXT_LEN,
    XWING_PUBLIC_KEY_LEN, XWING_SECRET_KEY_LEN,
};
use crate::secret::SecretBytes;

/// 32-byte shared secret.
pub type SharedSecret = SecretBytes<32>;

/// X-Wing public key, `pk_M (1184) ‖ pk_X (32)`.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct XWingPublicKey(Box<[u8; XWING_PUBLIC_KEY_LEN]>);

/// X-Wing ciphertext, `ct_M (1088) ‖ ct_X (32)`.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct XWingCiphertext(Box<[u8; XWING_CIPHERTEXT_LEN]>);

/// X-Wing secret key: the 32-byte seed and its expansion. Secret.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct XWingSecretKey {
    seed: [u8; XWING_SECRET_KEY_LEN],
    sk_m: Box<[u8; MLKEM768_SECRET_KEY_LEN]>,
    sk_x: [u8; 32],
    #[zeroize(skip)]
    pk: XWingPublicKey,
}

/// A key pair.
pub struct XWingKeyPair {
    pub secret: XWingSecretKey,
    pub public: XWingPublicKey,
}

impl core::fmt::Debug for XWingPublicKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "XWingPublicKey({:02x?}..)", &self.0[..4])
    }
}
impl core::fmt::Debug for XWingCiphertext {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "XWingCiphertext({:02x?}..)", &self.0[..4])
    }
}
impl core::fmt::Debug for XWingSecretKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("XWingSecretKey(<redacted>)")
    }
}

fn split<const A: usize, const B: usize>(s: &[u8]) -> ([u8; A], [u8; B]) {
    let mut a = [0u8; A];
    let mut b = [0u8; B];
    a.copy_from_slice(&s[..A]);
    b.copy_from_slice(&s[A..A + B]);
    (a, b)
}

/// `SHA3-256(ss_M ‖ ss_X ‖ ct_X ‖ pk_X ‖ XWingLabel)` (draft §5.3).
fn combiner(ss_m: &[u8; 32], ss_x: &[u8; 32], ct_x: &[u8; 32], pk_x: &[u8; 32]) -> SharedSecret {
    let mut input = [0u8; 32 * 4 + 6];
    input[..32].copy_from_slice(ss_m);
    input[32..64].copy_from_slice(ss_x);
    input[64..96].copy_from_slice(ct_x);
    input[96..128].copy_from_slice(pk_x);
    input[128..].copy_from_slice(XWING_LABEL);
    let out = SharedSecret::from_array(libcrux_sha3::sha256(&input));
    input.zeroize();
    out
}

impl XWingSecretKey {
    /// Deterministic key generation from a 32-byte seed (draft §5.2, `expandDecapsulationKey`).
    pub fn from_seed(seed: SecretBytes<XWING_SECRET_KEY_LEN>) -> Self {
        let mut expanded: [u8; 96] = libcrux_sha3::shake256::<96>(seed.expose_secret());
        let mut d_z = [0u8; 64];
        d_z.copy_from_slice(&expanded[..64]);
        // libcrux's 64-byte key-generation input is d ‖ z (checked against RustCrypto in spike S4).
        let kp = mlkem::generate_key_pair(d_z);
        d_z.zeroize();
        let mut sk_x = [0u8; 32];
        sk_x.copy_from_slice(&expanded[64..96]);
        expanded.zeroize();
        let pk_x = X25519Public::from(&StaticSecret::from(sk_x));
        let mut pk = Box::new([0u8; XWING_PUBLIC_KEY_LEN]);
        pk[..MLKEM768_PUBLIC_KEY_LEN].copy_from_slice(kp.public_key().as_slice());
        pk[MLKEM768_PUBLIC_KEY_LEN..].copy_from_slice(pk_x.as_bytes());
        let mut sk_m = Box::new([0u8; MLKEM768_SECRET_KEY_LEN]);
        sk_m.copy_from_slice(kp.private_key().as_slice());
        Self { seed: *seed.expose_secret(), sk_m, sk_x, pk: XWingPublicKey(pk) }
    }

    /// The 32-byte seed, which is the X-Wing secret key encoding.
    pub fn expose_seed(&self) -> &[u8; XWING_SECRET_KEY_LEN] {
        &self.seed
    }

    pub fn public_key(&self) -> XWingPublicKey {
        self.pk.clone()
    }

    /// The X25519 scalar `sk_X`; reached only through the narrow functions of `ratchet.rs`.
    pub(crate) fn x25519_secret(&self) -> &[u8; 32] {
        &self.sk_x
    }

    /// Draft §5.5. Infallible: ML-KEM rejects implicitly.
    pub fn decapsulate(&self, ct: &XWingCiphertext) -> SharedSecret {
        let (ct_m, ct_x) = split::<MLKEM768_CIPHERTEXT_LEN, 32>(&ct.0[..]);
        let mut sk = MlKem768PrivateKey::from(*self.sk_m);
        let mut ss_m = mlkem::decapsulate(&sk, &MlKem768Ciphertext::from(ct_m));
        // libcrux's key type has no `Drop` and no zeroize (M1a spec §0.2): wipe the temporary.
        wipe_mlkem_sk(&mut sk);
        let mut ss_x = StaticSecret::from(self.sk_x).diffie_hellman(&X25519Public::from(ct_x)).to_bytes();
        let pk_x = self.pk.x25519();
        let ss = combiner(&ss_m, &ss_x, &ct_x, &pk_x);
        ss_m.zeroize();
        ss_x.zeroize();
        ss
    }
}

impl XWingKeyPair {
    pub fn generate<R: CryptoRng + ?Sized>(rng: &mut R) -> Self {
        let secret = XWingSecretKey::from_seed(SecretBytes::random(rng));
        let public = secret.public_key();
        Self { secret, public }
    }
}

impl XWingPublicKey {
    /// Runs the FIPS 203 §7.2 modulus check on `pk_M`; `pk_X` may be any 32 bytes.
    pub fn from_bytes(b: &[u8; XWING_PUBLIC_KEY_LEN]) -> Result<Self, CryptoError> {
        let (pk_m, _) = split::<MLKEM768_PUBLIC_KEY_LEN, 32>(b);
        if !mlkem::validate_public_key(&MlKem768PublicKey::from(pk_m)) {
            return Err(CryptoError::InvalidPublicKey);
        }
        Ok(Self(Box::new(*b)))
    }

    pub fn as_bytes(&self) -> &[u8; XWING_PUBLIC_KEY_LEN] {
        &self.0
    }

    fn x25519(&self) -> [u8; 32] {
        let (_, x) = split::<MLKEM768_PUBLIC_KEY_LEN, 32>(&self.0[..]);
        x
    }

    /// The X25519 half `pk_X` (bytes 1184..1216), for session setup and the first ratchet key
    /// (HLD §6.1; M1b §2.2).
    pub fn x25519_public(&self) -> [u8; 32] {
        self.x25519()
    }

    pub fn encapsulate<R: CryptoRng + ?Sized>(&self, rng: &mut R) -> (XWingCiphertext, SharedSecret) {
        let mut eseed = SecretBytes::<64>::zero();
        rng.fill_bytes(eseed.as_mut());
        self.encapsulate_derand(&eseed)
    }

    /// Draft §5.4.1: `m = eseed[0..32]`, `ek_X = eseed[32..64]`.
    pub(crate) fn encapsulate_derand(&self, eseed: &SecretBytes<64>) -> (XWingCiphertext, SharedSecret) {
        let (mut m, mut ek_x) = split::<32, 32>(eseed.expose_secret());
        let (pk_m, pk_x) = split::<MLKEM768_PUBLIC_KEY_LEN, 32>(&self.0[..]);
        let ek = StaticSecret::from(ek_x);
        let ct_x = X25519Public::from(&ek).to_bytes();
        let mut ss_x = ek.diffie_hellman(&X25519Public::from(pk_x)).to_bytes();
        let (ct_m, mut ss_m) = mlkem::encapsulate(&MlKem768PublicKey::from(pk_m), m);
        let ss = combiner(&ss_m, &ss_x, &ct_x, &pk_x);
        let mut ct = Box::new([0u8; XWING_CIPHERTEXT_LEN]);
        ct[..MLKEM768_CIPHERTEXT_LEN].copy_from_slice(ct_m.as_slice());
        ct[MLKEM768_CIPHERTEXT_LEN..].copy_from_slice(&ct_x);
        m.zeroize();
        ek_x.zeroize();
        ss_x.zeroize();
        ss_m.zeroize();
        (XWingCiphertext(ct), ss)
    }
}

impl XWingCiphertext {
    pub fn from_bytes(b: &[u8; XWING_CIPHERTEXT_LEN]) -> Self {
        Self(Box::new(*b))
    }
    pub fn as_bytes(&self) -> &[u8; XWING_CIPHERTEXT_LEN] {
        &self.0
    }
}

/// Overwrites a libcrux ML-KEM private key value in place. libcrux 0.0.12 does not wipe it.
pub(crate) fn wipe_mlkem_sk(sk: &mut MlKem768PrivateKey) {
    sk[0..].zeroize();
}

#[cfg(test)]
mod wipe_tests {
    use super::*;

    #[test]
    fn mlkem_temporary_is_wiped() {
        let mut sk = MlKem768PrivateKey::from([0xA5u8; MLKEM768_SECRET_KEY_LEN]);
        wipe_mlkem_sk(&mut sk);
        assert!(sk.as_slice().iter().all(|&b| b == 0));
    }

    #[test]
    fn mldsa_temporary_is_wiped() {
        use crate::backend::MLDSA65SigningKey;
        let mut sk = MLDSA65SigningKey::new([0x5Au8; crate::params::MLDSA65_SECRET_KEY_LEN]);
        sk.as_mut_slice().zeroize();
        assert!(sk.as_slice().iter().all(|&b| b == 0));
    }
}
