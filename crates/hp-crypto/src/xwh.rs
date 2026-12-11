//! XWH = X-Wing + HQC-1 (M4c spec §2.2, §3.1–§3.2; S7 §9.2): the KEM of signed prekeys and
//! invite prekeys in suite `0x02`.
//!
//! - Secret key: a 32 B seed `s`; `xw_seed ‖ hqc_seed = derive_key::<64>(XWH_SEED, s)`.
//! - Public key, 3 457 B: `pk_xw (1216) ‖ pk_hqc (2241)`. X-Wing first, so the X25519 half stays
//!   at bytes `1184..1216` and every offset of M1b into a prekey stays valid.
//! - Ciphertext, 5 553 B: `ct_xw (1120) ‖ ct_hqc (4433)`.
//! - `Encaps` draws `eseed` 64, then `m` 16, then `salt` 16. `Decaps` always runs both components
//!   (no early exit); both reject implicitly, so it is infallible.
//! - Combiner: `SHA3-256(ss_xw ‖ ss_hqc ‖ ct_xw ‖ ct_hqc ‖ SHA3-256(pk_xw ‖ pk_hqc) ‖ XWH_LABEL)`.
//!   It binds both ciphertexts and both keys, whatever HQC's own binding properties (audit list).

use rand_core::CryptoRng;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::error::CryptoError;
use crate::hqc;
use crate::kdf::derive_key;
use crate::labels::{XWH_LABEL, XWH_SEED};
use crate::params::{
    HQC_CIPHERTEXT_LEN, HQC_M_LEN, HQC_PUBLIC_KEY_LEN, HQC_SALT_LEN, XWH_CIPHERTEXT_LEN, XWH_PUBLIC_KEY_LEN,
    XWH_SECRET_KEY_LEN, XWING_CIPHERTEXT_LEN, XWING_PUBLIC_KEY_LEN,
};
use crate::secret::SecretBytes;
use crate::xwing::{SharedSecret, XWingCiphertext, XWingPublicKey, XWingSecretKey};

/// XWH public key, `pk_xw (1216) ‖ pk_hqc (2241)`.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct XwhPublicKey(Box<[u8; XWH_PUBLIC_KEY_LEN]>);

/// XWH ciphertext, `ct_xw (1120) ‖ ct_hqc (4433)`.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct XwhCiphertext(Box<[u8; XWH_CIPHERTEXT_LEN]>);

/// XWH secret key: the seed, the X-Wing key from `xw_seed`, and `hqc_seed` (HQC's secret key is
/// its seed; the expanded key is re-derived in each decapsulation and not kept, M4c spec §3.7).
/// Secret.
#[derive(ZeroizeOnDrop)]
pub struct XwhSecretKey {
    seed: [u8; XWH_SECRET_KEY_LEN],
    hqc_seed: [u8; 32],
    #[zeroize(skip)] // zeroizes itself on drop
    xw: XWingSecretKey,
    #[zeroize(skip)]
    pk: XwhPublicKey,
}

impl Zeroize for XwhSecretKey {
    fn zeroize(&mut self) {
        self.seed.zeroize();
        self.hqc_seed.zeroize();
    }
}

impl core::fmt::Debug for XwhPublicKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "XwhPublicKey({:02x?}..)", &self.0[..4])
    }
}
impl core::fmt::Debug for XwhCiphertext {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "XwhCiphertext({:02x?}..)", &self.0[..4])
    }
}
impl core::fmt::Debug for XwhSecretKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("XwhSecretKey(<redacted>)")
    }
}

fn halves<const A: usize, const B: usize>(s: &[u8]) -> (Box<[u8; A]>, Box<[u8; B]>) {
    let mut a = Box::new([0u8; A]);
    let mut b = Box::new([0u8; B]);
    a.copy_from_slice(&s[..A]);
    b.copy_from_slice(&s[A..A + B]);
    (a, b)
}

/// The XWH combiner (M4c spec §3.2).
fn combiner(ss_xw: &SharedSecret, ss_hqc: &[u8; 32], ct: &[u8; XWH_CIPHERTEXT_LEN], pk: &[u8; XWH_PUBLIC_KEY_LEN]) -> SharedSecret {
    let pk_hash = libcrux_sha3::sha256(pk);
    let label = XWH_LABEL.as_bytes();
    let mut input = Vec::with_capacity(64 + XWH_CIPHERTEXT_LEN + 32 + label.len());
    input.extend_from_slice(ss_xw.expose_secret());
    input.extend_from_slice(ss_hqc);
    input.extend_from_slice(ct);
    input.extend_from_slice(&pk_hash);
    input.extend_from_slice(label);
    let out = SharedSecret::from_array(libcrux_sha3::sha256(&input));
    input.zeroize();
    out
}

impl XwhSecretKey {
    /// Deterministic key generation from the 32 B seed.
    pub fn from_seed(seed: SecretBytes<XWH_SECRET_KEY_LEN>) -> Self {
        let split = derive_key::<64>(&XWH_SEED, seed.expose_secret());
        let s = split.expose_secret();
        let mut xw_seed = [0u8; 32];
        xw_seed.copy_from_slice(&s[..32]);
        let mut hqc_seed = [0u8; 32];
        hqc_seed.copy_from_slice(&s[32..]);
        let xw = XWingSecretKey::from_seed(SecretBytes::from_array(xw_seed));
        let pk_hqc = hqc::keygen(&hqc_seed);
        let mut pk = Box::new([0u8; XWH_PUBLIC_KEY_LEN]);
        pk[..XWING_PUBLIC_KEY_LEN].copy_from_slice(xw.public_key().as_bytes());
        pk[XWING_PUBLIC_KEY_LEN..].copy_from_slice(&pk_hqc[..]);
        Self { seed: *seed.expose_secret(), hqc_seed, xw, pk: XwhPublicKey(pk) }
    }

    pub fn generate<R: CryptoRng + ?Sized>(rng: &mut R) -> Self {
        Self::from_seed(SecretBytes::random(rng))
    }

    /// The 32 B seed, which is the XWH secret key encoding.
    pub fn expose_seed(&self) -> &[u8; XWH_SECRET_KEY_LEN] {
        &self.seed
    }

    pub fn public_key(&self) -> XwhPublicKey {
        self.pk.clone()
    }

    /// The X-Wing component: its X25519 half is the setup's `dh1` key and Bob's first ratchet key
    /// (M1b §3.2, unchanged by M4c).
    pub fn xwing(&self) -> &XWingSecretKey {
        &self.xw
    }

    /// Infallible: both components reject implicitly, and both always run.
    pub fn decapsulate(&self, ct: &XwhCiphertext) -> SharedSecret {
        let (ct_xw, ct_hqc) = halves::<XWING_CIPHERTEXT_LEN, HQC_CIPHERTEXT_LEN>(&ct.0[..]);
        let ss_xw = self.xw.decapsulate(&XWingCiphertext::from_bytes(&ct_xw));
        let mut ss_hqc = hqc::decaps(&self.hqc_seed, &ct_hqc);
        let ss = combiner(&ss_xw, &ss_hqc, &ct.0, &self.pk.0);
        ss_hqc.zeroize();
        ss
    }
}

impl XwhPublicKey {
    /// `pk_xw` passes the ML-KEM modulus check (M0 §2.4); `pk_hqc` Hushpeer's padding-bit check
    /// ([`crate::hqc::check_public_key`]).
    pub fn from_bytes(b: &[u8; XWH_PUBLIC_KEY_LEN]) -> Result<Self, CryptoError> {
        let (xw, h) = halves::<XWING_PUBLIC_KEY_LEN, HQC_PUBLIC_KEY_LEN>(&b[..]);
        XWingPublicKey::from_bytes(&xw)?;
        hqc::check_public_key(&h)?;
        Ok(Self(Box::new(*b)))
    }

    pub fn as_bytes(&self) -> &[u8; XWH_PUBLIC_KEY_LEN] {
        &self.0
    }

    /// The X-Wing component.
    pub fn xwing(&self) -> Result<XWingPublicKey, CryptoError> {
        let (xw, _) = halves::<XWING_PUBLIC_KEY_LEN, HQC_PUBLIC_KEY_LEN>(&self.0[..]);
        XWingPublicKey::from_bytes(&xw)
    }

    /// The X25519 half, bytes `1184..1216` (as for an X-Wing key).
    pub fn x25519_public(&self) -> [u8; 32] {
        let mut x = [0u8; 32];
        x.copy_from_slice(&self.0[XWING_PUBLIC_KEY_LEN - 32..XWING_PUBLIC_KEY_LEN]);
        x
    }

    /// Draws `eseed` 64, `m` 16, `salt` 16, in that order (M1b §2.4's new row).
    pub fn encapsulate<R: CryptoRng + ?Sized>(&self, rng: &mut R) -> Result<(XwhCiphertext, SharedSecret), CryptoError> {
        let mut eseed = SecretBytes::<64>::zero();
        rng.fill_bytes(eseed.as_mut());
        let mut m = SecretBytes::<HQC_M_LEN>::zero();
        rng.fill_bytes(m.as_mut());
        let mut salt = [0u8; HQC_SALT_LEN];
        rng.fill_bytes(&mut salt);
        self.encapsulate_derand(&eseed, &m, &salt)
    }

    /// `Encaps` with its three draws given (vectors).
    pub(crate) fn encapsulate_derand(&self, eseed: &SecretBytes<64>, m: &SecretBytes<HQC_M_LEN>, salt: &[u8; HQC_SALT_LEN]) -> Result<(XwhCiphertext, SharedSecret), CryptoError> {
        let (xw, h) = halves::<XWING_PUBLIC_KEY_LEN, HQC_PUBLIC_KEY_LEN>(&self.0[..]);
        let (ct_xw, ss_xw) = XWingPublicKey::from_bytes(&xw)?.encapsulate_derand(eseed);
        let (ct_hqc, mut ss_hqc) = hqc::encaps(&h, m.expose_secret(), salt)?;
        let mut ct = Box::new([0u8; XWH_CIPHERTEXT_LEN]);
        ct[..XWING_CIPHERTEXT_LEN].copy_from_slice(ct_xw.as_bytes());
        ct[XWING_CIPHERTEXT_LEN..].copy_from_slice(&ct_hqc[..]);
        let ss = combiner(&ss_xw, &ss_hqc, &ct, &self.0);
        ss_hqc.zeroize();
        Ok((XwhCiphertext(ct), ss))
    }
}

impl XwhCiphertext {
    pub fn from_bytes(b: &[u8; XWH_CIPHERTEXT_LEN]) -> Self {
        Self(Box::new(*b))
    }
    pub fn as_bytes(&self) -> &[u8; XWH_CIPHERTEXT_LEN] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_rng::TestRng;

    fn key(i: u8) -> XwhSecretKey {
        XwhSecretKey::from_seed(SecretBytes::from_array([i; 32]))
    }

    /// M4c spec §6 step 2: a round trip, and a tampered `ct_xw`, `ct_hqc` or `pk_hqc` each
    /// changes `ss` (the combiner binds all of them).
    #[test]
    fn round_trip_and_every_part_is_bound() {
        let sk = key(1);
        let pk = sk.public_key();
        let mut rng = TestRng::seeded(7);
        let (ct, ss) = pk.encapsulate(&mut rng).expect("encaps");
        assert_eq!(sk.decapsulate(&ct).expose_secret(), ss.expose_secret());
        for at in [5, XWING_CIPHERTEXT_LEN + 5] {
            let mut b = *ct.as_bytes();
            b[at] ^= 1;
            assert_ne!(sk.decapsulate(&XwhCiphertext::from_bytes(&b)).expose_secret(), ss.expose_secret(), "ciphertext byte {at}");
        }
        // the same draws to another HQC key: the shared secret differs
        let other = key(2).public_key();
        let mut b = *pk.as_bytes();
        b[XWING_PUBLIC_KEY_LEN..].copy_from_slice(&other.as_bytes()[XWING_PUBLIC_KEY_LEN..]);
        let mixed = XwhPublicKey::from_bytes(&b).expect("valid key");
        let mut rng = TestRng::seeded(7);
        let (_, ss2) = mixed.encapsulate(&mut rng).expect("encaps");
        assert_ne!(ss2.expose_secret(), ss.expose_secret());
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    fn sha256(b: &[u8]) -> String {
        use sha2::Digest;
        hex(&sha2::Sha256::digest(b))
    }

    fn bytes<const N: usize>(from: u8) -> [u8; N] {
        core::array::from_fn(|i| from.wrapping_add(i as u8))
    }

    /// M4c A2 (Rust ≡ Python): the Python reference's XWH vectors (`reference/vectors/m4c.kat`,
    /// generated by `reference/session/m4c_vectors.py`), its inputs and outputs copied here; the
    /// long keys and ciphertexts as SHA-256 of their bytes. The file itself is not read.
    #[test]
    fn xwh_equals_the_python_reference() {
        let sk = XwhSecretKey::from_seed(SecretBytes::from_array(bytes::<32>(0x00)));
        let pk = sk.public_key();
        assert_eq!(sha256(pk.as_bytes()), "0f4eb15137e2cce2d30f76b3259e01c89280605ae04263a5f9975b176aa0c89e");
        let (eseed, m, salt) = (SecretBytes::from_array(bytes::<64>(0x40)), SecretBytes::from_array(bytes::<16>(0x80)), bytes::<16>(0x90));
        let (ct, ss) = pk.encapsulate_derand(&eseed, &m, &salt).expect("encaps");
        assert_eq!(sha256(ct.as_bytes()), "85c1ff717b5a1ace0994e030a08043bba8a207ee22a00e33d4412816295d79e7");
        assert_eq!(hex(ss.expose_secret()), "847536ddb88429b08c827bd2f95c48c617e2d09312637aa4d9833d7eabdb47d6");
        assert_eq!(hex(sk.decapsulate(&ct).expose_secret()), "847536ddb88429b08c827bd2f95c48c617e2d09312637aa4d9833d7eabdb47d6");
        // one bit of ct_xw (byte 7), then one bit of ct_hqc (byte 1127), flipped
        for (at, want_ct, want_ss) in [
            (7, "d311b3824c83e328d8101d3213004ecea4a86df7432c9fabd8d97625d8392b84", "386f42bcf8975e49b4b1ac27cf5c6d7649bba658c42edfa83270d18df4976d67"),
            (1127, "b41c0afdca308cf2b7539b82f35942fb78aa335ff94667f0e0c110900056e41a", "f291fe5f60e77acba9ca9c4f3bbaeb1b75bbaf60d5561ff0e517c106f3dea707"),
        ] {
            let mut b = *ct.as_bytes();
            b[at] ^= 1;
            assert_eq!(sha256(&b), want_ct);
            assert_eq!(hex(sk.decapsulate(&XwhCiphertext::from_bytes(&b)).expose_secret()), want_ss, "ct byte {at}");
        }
        // one bit of pk_hqc (byte 1316 of pk) flipped: the same draws give another ciphertext and secret
        let mut b = *pk.as_bytes();
        b[1316] ^= 1;
        assert_eq!(sha256(&b), "47f5d50acfc8bd8fa896f451c3379106a505657bd571a01c6edf64499c8b98bc");
        let (ct2, ss2) = XwhPublicKey::from_bytes(&b).expect("valid key").encapsulate_derand(&eseed, &m, &salt).expect("encaps");
        assert_eq!(sha256(ct2.as_bytes()), "69ef46100d6eae342964b843cfe38e9fc3d1783be6f974fa69941f3f716c0e57");
        assert_eq!(hex(ss2.expose_secret()), "151f5bcde21a53f9cf5e698e6759c2249778cf2c7446ad53bd787b2fe3068251");
        // the HQC key with a padding bit set (byte 2240, bit 7): rejected, as a key and in Encaps
        let mut h = [0u8; HQC_PUBLIC_KEY_LEN];
        h.copy_from_slice(&pk.as_bytes()[XWING_PUBLIC_KEY_LEN..]);
        h[HQC_PUBLIC_KEY_LEN - 1] |= 0x80;
        assert_eq!(sha256(&h), "4af3d8d95a63db1d81868e36465cb460309de5ed09efdc2545ce90a077583e2b");
        let mut b = *pk.as_bytes();
        b[XWING_PUBLIC_KEY_LEN..].copy_from_slice(&h);
        assert_eq!(XwhPublicKey::from_bytes(&b).err(), Some(CryptoError::InvalidPublicKey));
        assert_eq!(hqc::encaps(&h, &[0; HQC_M_LEN], &[0; HQC_SALT_LEN]).err(), Some(CryptoError::InvalidPublicKey));
    }
}
