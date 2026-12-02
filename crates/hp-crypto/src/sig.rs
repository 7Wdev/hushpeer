//! Ed25519, hybrid Ed25519 + ML-DSA-65 signatures (spec §4.1) and Ed25519 key blinding
//! (spec §4.3, Tor rend-spec-v3 Appendix A.2).

use curve25519_dalek::edwards::{CompressedEdwardsY, EdwardsPoint};
use curve25519_dalek::scalar::Scalar;
use ed25519_dalek::hazmat::{self, ExpandedSecretKey};
use ed25519_dalek::{Signer as _, SigningKey, VerifyingKey};
use rand_core::CryptoRng;
use sha2::{Digest as _, Sha512};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::backend::{mldsa, MLDSA65Signature, MLDSA65SigningKey, MLDSA65VerificationKey};
use crate::error::CryptoError;
use crate::labels::{self, external::TOR_BLIND_PREFIX, Label};
use crate::params::{
    ED25519_PUBLIC_KEY_LEN, ED25519_SIGNATURE_LEN, HYBRID_PUBLIC_KEY_LEN, HYBRID_SIGNATURE_LEN,
    MLDSA65_PUBLIC_KEY_LEN, MLDSA65_SECRET_KEY_LEN, MLDSA65_SIGNATURE_LEN,
};
use crate::secret::SecretBytes;

// ------------------------------------------------------------------------------------- Ed25519

/// Ed25519 public key (32 B).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ed25519PublicKey([u8; ED25519_PUBLIC_KEY_LEN]);

/// Ed25519 signature (64 B).
#[derive(Clone, PartialEq, Eq)]
pub struct Ed25519Signature([u8; ED25519_SIGNATURE_LEN]);

impl core::fmt::Debug for Ed25519PublicKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Ed25519PublicKey({:02x?}..)", &self.0[..4])
    }
}
impl core::fmt::Debug for Ed25519Signature {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Ed25519Signature({:02x?}..)", &self.0[..4])
    }
}

impl Ed25519PublicKey {
    /// Any 32 bytes; validity is checked by [`Self::verify_strict`] and [`Self::blind`].
    pub fn from_bytes(b: [u8; ED25519_PUBLIC_KEY_LEN]) -> Self {
        Self(b)
    }
    pub fn as_bytes(&self) -> &[u8; ED25519_PUBLIC_KEY_LEN] {
        &self.0
    }

    /// The public key of the Ed25519 signing key with this 32-byte seed (RFC 8032 §5.1.5). Used
    /// for keys derived from seeds: the recovery DHT key, the invite DHT and onion keys (M1a §4,
    /// §6.1). Signing with them is M4.
    pub fn from_seed(seed: &SecretBytes<32>) -> Self {
        Self(SigningKey::from_bytes(seed.expose_secret()).verifying_key().to_bytes())
    }

    /// RFC 8032 verification, strict variant (rejects small-order keys and `R`, non-canonical `S`).
    pub fn verify_strict(&self, msg: &[u8], sig: &Ed25519Signature) -> Result<(), CryptoError> {
        let vk = VerifyingKey::from_bytes(&self.0).map_err(|_| CryptoError::InvalidSignature)?;
        vk.verify_strict(msg, &ed25519_dalek::Signature::from_bytes(&sig.0))
            .map_err(|_| CryptoError::InvalidSignature)
    }

    fn point(&self) -> Result<EdwardsPoint, CryptoError> {
        let p = CompressedEdwardsY(self.0).decompress().ok_or(CryptoError::InvalidPublicKey)?;
        if p.is_small_order() || !p.is_torsion_free() {
            return Err(CryptoError::InvalidPublicKey);
        }
        Ok(p)
    }

    /// `A' = s_h · A` (spec §4.3). Rejects a key that does not decompress, is of small order or
    /// is not torsion-free.
    pub fn blind(&self, h: &BlindingFactor) -> Result<Ed25519PublicKey, CryptoError> {
        let a = self.point()?;
        let mut s = h.scalar();
        let out = (s * a).compress().to_bytes();
        s.zeroize();
        Ok(Self(out))
    }
}

impl Ed25519Signature {
    pub fn from_bytes(b: [u8; ED25519_SIGNATURE_LEN]) -> Self {
        Self(b)
    }
    pub fn as_bytes(&self) -> &[u8; ED25519_SIGNATURE_LEN] {
        &self.0
    }
}

// ------------------------------------------------------------------------------- key blinding

/// The 32-byte blinding value `h_raw` before clamping (spec §4.3). Secret.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct BlindingFactor(SecretBytes<32>);

impl core::fmt::Debug for BlindingFactor {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("BlindingFactor(<redacted>)")
    }
}

impl BlindingFactor {
    /// `h_raw = BLAKE3_derive("hushpeer/v1/net/presence-blind", addr_key ‖ device_id ‖ A ‖
    /// u64_be(presence_epoch))`.
    pub fn derive(addr_key: &SecretBytes<32>, device_id: &[u8; 16], a: &Ed25519PublicKey, presence_epoch: u64) -> Self {
        let mut m = [0u8; 32 + 16 + 32 + 8];
        m[..32].copy_from_slice(addr_key.expose_secret());
        m[32..48].copy_from_slice(device_id);
        m[48..80].copy_from_slice(a.as_bytes());
        m[80..].copy_from_slice(&presence_epoch.to_be_bytes());
        let h = crate::kdf::derive_key::<32>(&labels::PRESENCE_BLIND, &m);
        m.zeroize();
        Self(h)
    }

    /// A raw parameter, for test vectors only.
    #[cfg(any(test, feature = "test-vectors"))]
    pub fn from_raw(h: SecretBytes<32>) -> Self {
        Self(h)
    }

    /// Tor's clamping, then reduction mod ℓ.
    fn scalar(&self) -> Scalar {
        let mut c = *self.0.expose_secret();
        c[0] &= 248;
        c[31] &= 63;
        c[31] |= 64;
        let s = Scalar::from_bytes_mod_order(c);
        c.zeroize();
        s
    }
}

/// A blinded Ed25519 signing key `(a', RH')` and its public key `A'`. Secret.
pub struct BlindedSigningKey {
    esk: ExpandedSecretKey,
    public: VerifyingKey,
}

impl Drop for BlindedSigningKey {
    fn drop(&mut self) {
        self.esk.scalar.zeroize();
        self.esk.hash_prefix.zeroize();
    }
}
impl ZeroizeOnDrop for BlindedSigningKey {}

impl core::fmt::Debug for BlindedSigningKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("BlindedSigningKey(<redacted>)")
    }
}

impl BlindedSigningKey {
    fn new(seed: &[u8; 32], h: &BlindingFactor) -> Self {
        let base = ExpandedSecretKey::from(seed);
        let mut s = h.scalar();
        let scalar = s * base.scalar;
        s.zeroize();
        let mut hasher = Sha512::new();
        hasher.update(TOR_BLIND_PREFIX);
        hasher.update(base.hash_prefix);
        let digest = hasher.finalize();
        let mut hash_prefix = [0u8; 32];
        hash_prefix.copy_from_slice(&digest[..32]);
        drop(base);
        let esk = ExpandedSecretKey { scalar, hash_prefix };
        let public = VerifyingKey::from(&esk);
        Self { esk, public }
    }

    pub fn public_key(&self) -> Ed25519PublicKey {
        Ed25519PublicKey(self.public.to_bytes())
    }

    /// RFC 8032 signing with the expanded key `(a', RH')`.
    pub fn sign(&self, msg: &[u8]) -> Ed25519Signature {
        Ed25519Signature(hazmat::raw_sign::<Sha512>(&self.esk, msg, &self.public).to_bytes())
    }
}

// ------------------------------------------------------------------------------- plain Ed25519

/// A plain Ed25519 signing key from a 32-byte seed (RFC 8032): the invite DHT key, which signs
/// the cached invite bundle's BEP-44 items (HLD §5.3; M4 §6.2). Secret: zeroized on drop by
/// ed25519-dalek's `zeroize` feature; neither `Clone` nor `Debug`-revealing.
pub struct Ed25519SigningKey(SigningKey);

impl ZeroizeOnDrop for Ed25519SigningKey {}

impl core::fmt::Debug for Ed25519SigningKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Ed25519SigningKey(<redacted>)")
    }
}

impl Ed25519SigningKey {
    pub fn from_seed(seed: &SecretBytes<32>) -> Self {
        Self(SigningKey::from_bytes(seed.expose_secret()))
    }

    pub fn public_key(&self) -> Ed25519PublicKey {
        Ed25519PublicKey(self.0.verifying_key().to_bytes())
    }

    pub fn sign(&self, msg: &[u8]) -> Ed25519Signature {
        Ed25519Signature(self.0.sign(msg).to_bytes())
    }
}

// ------------------------------------------------------------------------------------ hybrid

/// Hybrid verifying key, `ed (32) ‖ mldsa (1952)`.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct HybridVerifyingKey(Box<[u8; HYBRID_PUBLIC_KEY_LEN]>);

/// Hybrid signature, `ed_sig (64) ‖ mldsa_sig (3309)`.
#[derive(Clone, PartialEq, Eq)]
pub struct HybridSignature(Box<[u8; HYBRID_SIGNATURE_LEN]>);

/// Hybrid signing key. Secret.
pub struct HybridSigningKey {
    ed: SigningKey,
    mldsa_seed: [u8; 32],
    mldsa_sk: Box<[u8; MLDSA65_SECRET_KEY_LEN]>,
    vk: HybridVerifyingKey,
}

impl Drop for HybridSigningKey {
    fn drop(&mut self) {
        // `SigningKey` zeroizes itself (ed25519-dalek `zeroize` feature).
        self.mldsa_seed.zeroize();
        self.mldsa_sk.zeroize();
    }
}
impl ZeroizeOnDrop for HybridSigningKey {}

impl core::fmt::Debug for HybridSigningKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("HybridSigningKey(<redacted>)")
    }
}
impl core::fmt::Debug for HybridVerifyingKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "HybridVerifyingKey({:02x?}..)", &self.0[..4])
    }
}
impl core::fmt::Debug for HybridSignature {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "HybridSignature({:02x?}..)", &self.0[..4])
    }
}

/// `M' = u8(len(label)) ‖ label ‖ vk ‖ msg` (spec §4.1).
fn bound_message(label: &Label, vk: &[u8; HYBRID_PUBLIC_KEY_LEN], msg: &[u8]) -> Vec<u8> {
    let l = label.as_bytes();
    let mut m = Vec::with_capacity(1 + l.len() + vk.len() + msg.len());
    m.push(l.len() as u8);
    m.extend_from_slice(l);
    m.extend_from_slice(vk);
    m.extend_from_slice(msg);
    m
}

impl HybridSigningKey {
    /// `seed = ed_seed (32) ‖ ξ (32)`.
    pub fn from_seed(seed: SecretBytes<64>) -> Self {
        let s = seed.expose_secret();
        let mut ed_seed = [0u8; 32];
        ed_seed.copy_from_slice(&s[..32]);
        let mut mldsa_seed = [0u8; 32];
        mldsa_seed.copy_from_slice(&s[32..]);
        let ed = SigningKey::from_bytes(&ed_seed);
        ed_seed.zeroize();
        let kp = mldsa::generate_key_pair(mldsa_seed);
        let mut mldsa_sk = Box::new([0u8; MLDSA65_SECRET_KEY_LEN]);
        mldsa_sk.copy_from_slice(kp.signing_key.as_slice());
        let mut vk = Box::new([0u8; HYBRID_PUBLIC_KEY_LEN]);
        vk[..32].copy_from_slice(ed.verifying_key().as_bytes());
        vk[32..].copy_from_slice(kp.verification_key.as_slice());
        Self { ed, mldsa_seed, mldsa_sk, vk: HybridVerifyingKey(vk) }
    }

    pub fn generate<R: CryptoRng + ?Sized>(rng: &mut R) -> Self {
        Self::from_seed(SecretBytes::random(rng))
    }

    pub fn verifying_key(&self) -> HybridVerifyingKey {
        self.vk.clone()
    }

    /// Both component signatures over `M'`; ML-DSA-65 hedged with 32 bytes from `rng` and
    /// `ctx = label`. Errors only if libcrux's rejection sampling gives up (FIPS 204 allows it).
    pub fn sign<R: CryptoRng + ?Sized>(&self, label: &Label, msg: &[u8], rng: &mut R) -> Result<HybridSignature, CryptoError> {
        let m = bound_message(label, &self.vk.0, msg);
        let ed_sig = self.ed.sign(&m).to_bytes();
        let mut rnd = [0u8; 32];
        rng.fill_bytes(&mut rnd);
        let mut sk = MLDSA65SigningKey::new(*self.mldsa_sk);
        let ml = mldsa::sign(&sk, &m, label.as_bytes(), rnd);
        // libcrux's key type has no `Drop` and no zeroize (M1a spec §0.2): wipe the temporary.
        sk.as_mut_slice().zeroize();
        rnd.zeroize();
        let ml = ml.map_err(|_| CryptoError::SigningFailed)?;
        let mut out = Box::new([0u8; HYBRID_SIGNATURE_LEN]);
        out[..ED25519_SIGNATURE_LEN].copy_from_slice(&ed_sig);
        out[ED25519_SIGNATURE_LEN..].copy_from_slice(ml.as_slice());
        Ok(HybridSignature(out))
    }

    /// The blinded Ed25519 half (spec §4.3).
    pub fn blind_ed25519(&self, h: &BlindingFactor) -> BlindedSigningKey {
        BlindedSigningKey::new(self.ed.as_bytes(), h)
    }
}

impl HybridVerifyingKey {
    /// The Ed25519 half must decompress and not be of small order; the ML-DSA half is any
    /// 1952 bytes.
    pub fn from_bytes(b: &[u8; HYBRID_PUBLIC_KEY_LEN]) -> Result<Self, CryptoError> {
        let mut ed = [0u8; 32];
        ed.copy_from_slice(&b[..32]);
        let vk = VerifyingKey::from_bytes(&ed).map_err(|_| CryptoError::InvalidPublicKey)?;
        if vk.is_weak() {
            return Err(CryptoError::InvalidPublicKey);
        }
        Ok(Self(Box::new(*b)))
    }

    pub fn as_bytes(&self) -> &[u8; HYBRID_PUBLIC_KEY_LEN] {
        &self.0
    }

    pub fn ed25519(&self) -> Ed25519PublicKey {
        let mut e = [0u8; 32];
        e.copy_from_slice(&self.0[..32]);
        Ed25519PublicKey(e)
    }

    /// Both must verify; there is no mode that accepts one component.
    pub fn verify(&self, label: &Label, msg: &[u8], sig: &HybridSignature) -> Result<(), CryptoError> {
        let m = bound_message(label, &self.0, msg);
        let mut ed_sig = [0u8; ED25519_SIGNATURE_LEN];
        ed_sig.copy_from_slice(&sig.0[..ED25519_SIGNATURE_LEN]);
        let ed_ok = self.ed25519().verify_strict(&m, &Ed25519Signature(ed_sig)).is_ok();
        let mut ml_vk = [0u8; MLDSA65_PUBLIC_KEY_LEN];
        ml_vk.copy_from_slice(&self.0[32..]);
        let mut ml_sig = [0u8; MLDSA65_SIGNATURE_LEN];
        ml_sig.copy_from_slice(&sig.0[ED25519_SIGNATURE_LEN..]);
        let ml_ok = mldsa::verify(
            &MLDSA65VerificationKey::new(ml_vk),
            &m,
            label.as_bytes(),
            &MLDSA65Signature::new(ml_sig),
        )
        .is_ok();
        if ed_ok && ml_ok { Ok(()) } else { Err(CryptoError::InvalidSignature) }
    }
}

impl HybridSignature {
    pub fn from_bytes(b: &[u8; HYBRID_SIGNATURE_LEN]) -> Self {
        Self(Box::new(*b))
    }
    pub fn as_bytes(&self) -> &[u8; HYBRID_SIGNATURE_LEN] {
        &self.0
    }
}
