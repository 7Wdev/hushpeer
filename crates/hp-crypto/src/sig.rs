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
    AIK_PUBLIC_KEY_LEN, AIK_SIGNATURE_LEN, ED25519_PUBLIC_KEY_LEN, ED25519_SIGNATURE_LEN, HYBRID_PUBLIC_KEY_LEN,
    HYBRID_SIGNATURE_LEN, MLDSA65_PUBLIC_KEY_LEN, MLDSA65_SECRET_KEY_LEN, MLDSA65_SIGNATURE_LEN, SLHDSA_ADDRND_LEN,
    SLHDSA_SEED_LEN,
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

    /// The account beacon's blinding value (M5a §6.3): `h_raw = BLAKE3_derive(
    /// "hushpeer/v1/identity/beacon-blind", addr_key ‖ BK_pub ‖ u64_be(epoch))`. It takes no
    /// device id, because the beacon is one item per account.
    pub fn derive_beacon(addr_key: &SecretBytes<32>, bk_pub: &Ed25519PublicKey, epoch: u64) -> Self {
        let mut m = [0u8; 32 + 32 + 8];
        m[..32].copy_from_slice(addr_key.expose_secret());
        m[32..64].copy_from_slice(bk_pub.as_bytes());
        m[64..].copy_from_slice(&epoch.to_be_bytes());
        let h = crate::kdf::derive_key::<32>(&labels::IDENTITY_BEACON_BLIND, &m);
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

    /// The blinded key `(a', RH')` (spec §4.3), as presence blinds a device key: the account
    /// beacon's per-epoch BEP-44 key (M5a §6.3). Its public key equals
    /// `self.public_key().blind(h)`.
    pub fn blind(&self, h: &BlindingFactor) -> BlindedSigningKey {
        let mut seed = self.0.to_bytes();
        let b = BlindedSigningKey::new(&seed, h);
        seed.zeroize();
        b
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

/// `M' = u8(len(label)) ‖ label ‖ vk ‖ msg` (spec §4.1; the AIK's `vk` is its 2 016 B key, M4c).
pub(crate) fn bound_message(label: &Label, vk: &[u8], msg: &[u8]) -> Vec<u8> {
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
        let m = bound_message(label, &self.vk.0[..], msg);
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
        let m = bound_message(label, &self.0[..], msg);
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

// ------------------------------------------------------------------- AIK triple signature (M4c)

type Slh = slh_dsa::Sha2_128s;

/// The AIK's key, `ed (32) ‖ mldsa (1952) ‖ slh (32)` (M4c spec D5).
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct AikPublicKey(Box<[u8; AIK_PUBLIC_KEY_LEN]>);

/// The AIK triple signature, `ed (64) ‖ mldsa (3309) ‖ slh (7856)` (M4c spec D2).
#[derive(Clone, PartialEq, Eq)]
pub struct AikSignature(Box<[u8; AIK_SIGNATURE_LEN]>);

/// The AIK signing key: Ed25519, ML-DSA-65 and SLH-DSA-SHA2-128s. Secret. The `slh-dsa` key is
/// `Clone` and `Debug` in its crate; this wrapper is neither, never serializes it, and the
/// crate's `zeroize` feature wipes its seeds on drop.
pub struct AikSigningKey {
    ed: SigningKey,
    mldsa_sk: Box<[u8; MLDSA65_SECRET_KEY_LEN]>,
    slh: slh_dsa::SigningKey<Slh>,
    pk: AikPublicKey,
}

impl Drop for AikSigningKey {
    fn drop(&mut self) {
        // `SigningKey` (ed25519-dalek) and `slh_dsa::SigningKey` zeroize themselves.
        self.mldsa_sk.zeroize();
    }
}
impl ZeroizeOnDrop for AikSigningKey {}

impl core::fmt::Debug for AikSigningKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("AikSigningKey(<redacted>)")
    }
}
impl core::fmt::Debug for AikPublicKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "AikPublicKey({:02x?}..)", &self.0[..4])
    }
}
impl core::fmt::Debug for AikSignature {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "AikSignature({:02x?}..)", &self.0[..4])
    }
}

impl AikSigningKey {
    /// `hybrid = ed_seed (32) ‖ ξ (32)` = `derive_key::<64>(ACCOUNT_AIK, root_seed)` as before, and
    /// `slh = SK.seed (16) ‖ SK.prf (16) ‖ PK.seed (16)` = `derive_key::<48>(ACCOUNT_AIK_SLH,
    /// root_seed)` into FIPS 205 `slh_keygen_internal` (M4c spec §2.3; S7 §9.5).
    pub fn from_seeds(hybrid: SecretBytes<64>, slh: SecretBytes<SLHDSA_SEED_LEN>) -> Self {
        let s = hybrid.expose_secret();
        let mut ed_seed = [0u8; 32];
        ed_seed.copy_from_slice(&s[..32]);
        let mut mldsa_seed = [0u8; 32];
        mldsa_seed.copy_from_slice(&s[32..]);
        let ed = SigningKey::from_bytes(&ed_seed);
        ed_seed.zeroize();
        let kp = mldsa::generate_key_pair(mldsa_seed);
        mldsa_seed.zeroize();
        let mut mldsa_sk = Box::new([0u8; MLDSA65_SECRET_KEY_LEN]);
        mldsa_sk.copy_from_slice(kp.signing_key.as_slice());
        let mut ml_sk = kp.signing_key;
        ml_sk.as_mut_slice().zeroize();
        let t = slh.expose_secret();
        let slh = slh_dsa::SigningKey::<Slh>::slh_keygen_internal(&t[..16], &t[16..32], &t[32..48]);
        let mut pk = Box::new([0u8; AIK_PUBLIC_KEY_LEN]);
        pk[..32].copy_from_slice(ed.verifying_key().as_bytes());
        pk[32..HYBRID_PUBLIC_KEY_LEN].copy_from_slice(kp.verification_key.as_slice());
        let slh_vk: &slh_dsa::VerifyingKey<Slh> = slh.as_ref();
        pk[HYBRID_PUBLIC_KEY_LEN..].copy_from_slice(&slh_vk.to_bytes());
        Self { ed, mldsa_sk, slh, pk: AikPublicKey(pk) }
    }

    pub fn public_key(&self) -> AikPublicKey {
        self.pk.clone()
    }

    /// All three signatures over `M'`. Draws 32 B `rnd` for ML-DSA-65, then 16 B `addrnd` for
    /// SLH-DSA (hedged, FIPS 205 Algorithm 22 with `ctx = label`). Errors only if ML-DSA's
    /// rejection sampling gives up, or for a label over 255 bytes (none is).
    pub fn sign<R: CryptoRng + ?Sized>(&self, label: &Label, msg: &[u8], rng: &mut R) -> Result<AikSignature, CryptoError> {
        let m = bound_message(label, &self.pk.0[..], msg);
        let ed_sig = self.ed.sign(&m).to_bytes();
        let mut rnd = [0u8; 32];
        rng.fill_bytes(&mut rnd);
        let mut addrnd = [0u8; SLHDSA_ADDRND_LEN];
        rng.fill_bytes(&mut addrnd);
        let mut sk = MLDSA65SigningKey::new(*self.mldsa_sk);
        let ml = mldsa::sign(&sk, &m, label.as_bytes(), rnd);
        // libcrux's key type has no `Drop` and no zeroize (M1a spec §0.2): wipe the temporary.
        sk.as_mut_slice().zeroize();
        rnd.zeroize();
        let slh = self.slh.try_sign_with_context(&m, label.as_bytes(), Some(&addrnd));
        addrnd.zeroize();
        let ml = ml.map_err(|_| CryptoError::SigningFailed)?;
        let slh = slh.map_err(|_| CryptoError::SigningFailed)?;
        let mut out = Box::new([0u8; AIK_SIGNATURE_LEN]);
        out[..ED25519_SIGNATURE_LEN].copy_from_slice(&ed_sig);
        out[ED25519_SIGNATURE_LEN..HYBRID_SIGNATURE_LEN].copy_from_slice(ml.as_slice());
        out[HYBRID_SIGNATURE_LEN..].copy_from_slice(&slh.to_bytes());
        Ok(AikSignature(out))
    }
}

impl AikPublicKey {
    /// The Ed25519 part must decompress and not be of small order (as the hybrid key); the
    /// ML-DSA and SLH-DSA parts are any bytes of their length.
    pub fn from_bytes(b: &[u8; AIK_PUBLIC_KEY_LEN]) -> Result<Self, CryptoError> {
        let mut ed = [0u8; 32];
        ed.copy_from_slice(&b[..32]);
        let vk = VerifyingKey::from_bytes(&ed).map_err(|_| CryptoError::InvalidPublicKey)?;
        if vk.is_weak() {
            return Err(CryptoError::InvalidPublicKey);
        }
        Ok(Self(Box::new(*b)))
    }

    pub fn as_bytes(&self) -> &[u8; AIK_PUBLIC_KEY_LEN] {
        &self.0
    }

    pub fn ed25519(&self) -> Ed25519PublicKey {
        let mut e = [0u8; 32];
        e.copy_from_slice(&self.0[..32]);
        Ed25519PublicKey(e)
    }

    /// **All three must verify** (M4c spec D2): Ed25519 `verify_strict`, ML-DSA-65 and SLH-DSA
    /// with `ctx = label`. All three are always computed, so the time says nothing about which
    /// failed; there is no mode that accepts a subset. The length is exact by type.
    pub fn verify(&self, label: &Label, msg: &[u8], sig: &AikSignature) -> Result<(), CryptoError> {
        let m = bound_message(label, &self.0[..], msg);
        let mut ed_sig = [0u8; ED25519_SIGNATURE_LEN];
        ed_sig.copy_from_slice(&sig.0[..ED25519_SIGNATURE_LEN]);
        let ed_ok = self.ed25519().verify_strict(&m, &Ed25519Signature(ed_sig)).is_ok();
        let mut ml_vk = [0u8; MLDSA65_PUBLIC_KEY_LEN];
        ml_vk.copy_from_slice(&self.0[32..HYBRID_PUBLIC_KEY_LEN]);
        let mut ml_sig = [0u8; MLDSA65_SIGNATURE_LEN];
        ml_sig.copy_from_slice(&sig.0[ED25519_SIGNATURE_LEN..HYBRID_SIGNATURE_LEN]);
        let ml_ok = mldsa::verify(&MLDSA65VerificationKey::new(ml_vk), &m, label.as_bytes(), &MLDSA65Signature::new(ml_sig)).is_ok();
        let slh_ok = match (
            slh_dsa::VerifyingKey::<Slh>::try_from(&self.0[HYBRID_PUBLIC_KEY_LEN..]),
            slh_dsa::Signature::<Slh>::try_from(&sig.0[HYBRID_SIGNATURE_LEN..]),
        ) {
            (Ok(vk), Ok(s)) => vk.try_verify_with_context(&m, label.as_bytes(), &s).is_ok(),
            _ => false,
        };
        if ed_ok & ml_ok & slh_ok { Ok(()) } else { Err(CryptoError::InvalidSignature) }
    }
}

impl AikSignature {
    pub fn from_bytes(b: &[u8; AIK_SIGNATURE_LEN]) -> Self {
        Self(Box::new(*b))
    }
    pub fn as_bytes(&self) -> &[u8; AIK_SIGNATURE_LEN] {
        &self.0
    }
}

#[cfg(test)]
mod aik_tests {
    use super::*;
    use crate::labels::SIG_MANIFEST;
    use crate::params::SLHDSA_SIGNATURE_LEN;
    use crate::test_rng::TestRng;

    fn key(h: u8, s: u8) -> AikSigningKey {
        AikSigningKey::from_seeds(SecretBytes::from_array([h; 64]), SecretBytes::from_array([s; 48]))
    }

    /// M4c spec §6 step 2 (S7 §9.5): a valid signature verifies; a bit flip in any of the three
    /// signature parts, or in any third of `aik_pub`, fails; so does another label or message.
    #[test]
    fn all_three_must_verify() {
        let k = key(1, 2);
        let pk = k.public_key();
        let mut rng = TestRng::seeded(3);
        let sig = k.sign(&SIG_MANIFEST, b"manifest", &mut rng).expect("sign");
        pk.verify(&SIG_MANIFEST, b"manifest", &sig).expect("valid");
        assert!(pk.verify(&SIG_MANIFEST, b"manifesT", &sig).is_err());
        assert!(pk.verify(&crate::labels::SIG_PREKEY, b"manifest", &sig).is_err());
        for at in [10, ED25519_SIGNATURE_LEN + 10, HYBRID_SIGNATURE_LEN + 10, AIK_SIGNATURE_LEN - 1] {
            let mut b = *sig.as_bytes();
            b[at] ^= 1;
            assert!(pk.verify(&SIG_MANIFEST, b"manifest", &AikSignature::from_bytes(&b)).is_err(), "signature byte {at}");
        }
        for at in [5, 32 + 10, HYBRID_PUBLIC_KEY_LEN + 3] {
            let mut b = *pk.as_bytes();
            b[at] ^= 1;
            if let Ok(p) = AikPublicKey::from_bytes(&b) {
                assert!(p.verify(&SIG_MANIFEST, b"manifest", &sig).is_err(), "key byte {at}");
            }
        }
    }

    /// The SLH-DSA part of a valid signature by another AIK (same Ed25519 and ML-DSA keys, its own
    /// SLH-DSA key) cannot replace this one's: `aik_pub`, and so `M'`, differ. (S7 §9.5 asks this
    /// for "another valid signature over the same `M'`": with the same key and hedging, that part
    /// is itself valid; reported to orch, 2026-12-10.)
    #[test]
    fn a_substituted_slh_part_fails() {
        let (a, b) = (key(1, 2), key(1, 9));
        let mut rng = TestRng::seeded(4);
        let sa = a.sign(&SIG_MANIFEST, b"m", &mut rng).expect("sign");
        let sb = b.sign(&SIG_MANIFEST, b"m", &mut rng).expect("sign");
        b.public_key().verify(&SIG_MANIFEST, b"m", &sb).expect("valid");
        let mut mixed = *sa.as_bytes();
        mixed[HYBRID_SIGNATURE_LEN..].copy_from_slice(&sb.as_bytes()[HYBRID_SIGNATURE_LEN..]);
        assert!(a.public_key().verify(&SIG_MANIFEST, b"m", &AikSignature::from_bytes(&mixed)).is_err());
        assert_eq!(SLHDSA_SIGNATURE_LEN, AIK_SIGNATURE_LEN - HYBRID_SIGNATURE_LEN);
    }

    /// Key generation is deterministic from the two seeds, and the SLH-DSA key is inside `aik_pub`.
    #[test]
    fn keys_are_deterministic_and_bind_the_slh_key() {
        assert_eq!(key(1, 2).public_key(), key(1, 2).public_key());
        let (x, y) = (key(1, 2).public_key(), key(1, 3).public_key());
        assert_eq!(x.as_bytes()[..HYBRID_PUBLIC_KEY_LEN], y.as_bytes()[..HYBRID_PUBLIC_KEY_LEN]);
        assert_ne!(x, y);
    }
}
