//! Signed prekeys and invite prekeys: creation, rotation and acceptance (HLD §5.1; M1a §5.4, §6.2).

use hp_crypto::labels::SIG_PREKEY;
use hp_crypto::{HybridSignature, HybridSigningKey, HybridVerifyingKey, SecretBytes, XwhPublicKey, XwhSecretKey};
use hp_wire::consts::{DEVICE_ID_LEN, HYBRID_SIGNATURE_LEN, PREKEY_FUTURE_SKEW};
use hp_wire::{Manifest, PrekeyRecord};
use rand_core::CryptoRng;

use crate::error::{IdentityError, Result};

/// A new XWH prekey and its signed record (M0 §6.6; M4c D1). The secret kept is the 32 B seed.
pub fn create_spk(dsk: &HybridSigningKey, device_id: [u8; DEVICE_ID_LEN], spk_id: u32, created_s: u64, rng: &mut dyn CryptoRng) -> Result<(Vec<u8>, SecretBytes<32>)> {
    let seed = SecretBytes::<32>::random(rng);
    let pk = XwhSecretKey::from_seed(SecretBytes::from_array(*seed.expose_secret())).public_key();
    let mut rec = PrekeyRecord { device_id, spk_id, created_at: created_s, spk_pub: Box::new(*pk.as_bytes()), sig_dsk: Box::new([0u8; HYBRID_SIGNATURE_LEN]) };
    let unsigned = rec.encode();
    let sig = dsk.sign(&SIG_PREKEY, &unsigned[..PrekeyRecord::SIGNED_LEN], rng).map_err(|_| IdentityError::SigningFailed)?;
    *rec.sig_dsk = *sig.as_bytes();
    Ok((rec.encode().to_vec(), seed))
}

/// Rotation schedule of one key series (own SPKs, or one reusable invite's prekeys), pure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RotationPlan {
    /// Create a new key now.
    pub rotate: bool,
}

/// `rotate` when the newest key's age reaches `period` (M1a §5.4).
pub fn rotation_due(newest_created_s: u64, now_s: u64, period_s: u64) -> RotationPlan {
    // a newest prekey dated ahead of the clock (a clock that ran fast) is replaced now
    RotationPlan { rotate: crate::due::due(newest_created_s.saturating_mul(1000), period_s.saturating_mul(1000), now_s.saturating_mul(1000)) }
}

/// What happened to a received prekey record.
#[derive(Debug, PartialEq, Eq)]
pub enum PrekeyOutcome {
    /// Newer than the stored one: store it.
    Store,
    /// Not newer, or equal: keep the stored one.
    Ignore,
    /// Its account's manifest is not here yet, or does not list its device yet: kept unchecked
    /// until a manifest that lists the device is stored (`account::receive_prekey`).
    Waiting,
}

/// Verifies a peer's prekey record against its stored manifest (M1a §5.4, steps 1–5) and decides
/// whether it replaces `stored_created_s`.
pub fn verify_prekey(bytes: &[u8], manifest: &Manifest, stored_created_s: Option<u64>, now_s: u64) -> Result<(PrekeyRecord, PrekeyOutcome)> {
    let rec = PrekeyRecord::decode(bytes)?;
    let dev = manifest.devices.iter().find(|d| d.device_id == rec.device_id).ok_or(IdentityError::UnknownDevice)?;
    let vk = HybridVerifyingKey::from_bytes(&dev.dsk_pub).map_err(|_| IdentityError::BadKey)?;
    let signed = bytes.get(..PrekeyRecord::SIGNED_LEN).ok_or(IdentityError::Corrupt("prekey length"))?;
    vk.verify(&SIG_PREKEY, signed, &HybridSignature::from_bytes(&rec.sig_dsk)).map_err(|_| IdentityError::BadSignature)?;
    // the ML-KEM modulus check and Hushpeer's HQC padding rule (M4c §2 item 1)
    XwhPublicKey::from_bytes(&rec.spk_pub).map_err(|_| IdentityError::BadKey)?;
    if rec.created_at > now_s.saturating_add(PREKEY_FUTURE_SKEW.as_secs()) {
        return Err(IdentityError::FromFuture);
    }
    let out = match stored_created_s {
        Some(s) if rec.created_at <= s => PrekeyOutcome::Ignore,
        _ => PrekeyOutcome::Store,
    };
    Ok((rec, out))
}
