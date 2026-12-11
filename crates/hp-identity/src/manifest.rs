//! Device manifests: build, verify, accept (HLD §5.1; M1a spec §5.1–§5.3).

use hp_crypto::labels::SIG_MANIFEST;
use hp_crypto::{hash, AikPublicKey, AikSignature, AikSigningKey, HybridVerifyingKey, XWingPublicKey};
use hp_wire::consts::{AIK_SIGNATURE_LEN, DEVICE_ID_LEN, MANIFEST_MAX_DEVICES, MANIFEST_MAX_REVOKED};
use hp_wire::{DeviceEntry, Manifest};
use rand_core::CryptoRng;

use crate::error::{IdentityError, Result};
use crate::keys::account_id_of;

/// Builds and signs a manifest. `version = max(floor + 1, now_s)` (A2, C5). Devices and revoked
/// ids are sorted here; 9 devices or 33 revocations are refused.
#[allow(clippy::too_many_arguments)]
pub fn build_manifest(
    aik: &AikSigningKey,
    mut devices: Vec<DeviceEntry>,
    mut revoked: Vec<[u8; DEVICE_ID_LEN]>,
    floor: u64,
    now_s: u64,
    rng: &mut dyn CryptoRng,
) -> Result<Vec<u8>> {
    if devices.is_empty() || devices.len() > usize::from(MANIFEST_MAX_DEVICES) {
        return Err(IdentityError::TooManyDevices);
    }
    if revoked.len() > usize::from(MANIFEST_MAX_REVOKED) {
        return Err(IdentityError::TooManyRevoked);
    }
    devices.sort_by_key(|d| d.device_id);
    revoked.sort();
    let aik_pub = aik.public_key();
    let mut m = Manifest {
        account_id: account_id_of(aik_pub.as_bytes()),
        aik_pub: Box::new(*aik_pub.as_bytes()),
        version: floor.saturating_add(1).max(now_s),
        devices,
        revoked,
        sig_aik: Box::new([0u8; AIK_SIGNATURE_LEN]),
    };
    let unsigned = m.encode()?;
    let signed_len = m.signed_len();
    let sig = aik.sign(&SIG_MANIFEST, &unsigned[..signed_len], rng).map_err(|_| IdentityError::SigningFailed)?;
    *m.sig_aik = *sig.as_bytes();
    Ok(m.encode()?)
}

/// Verifies a received manifest (M1a spec §5.2), in the order of the spec.
pub fn verify_manifest(bytes: &[u8], expected_account_id: Option<&[u8; 32]>) -> Result<Manifest> {
    let m = Manifest::decode(bytes)?;
    if account_id_of(&m.aik_pub) != m.account_id {
        return Err(IdentityError::WrongAccountId);
    }
    if expected_account_id.is_some_and(|e| e != &m.account_id) {
        return Err(IdentityError::WrongAccountId);
    }
    // the triple signature: all three parts must verify (M4c D2)
    let vk = AikPublicKey::from_bytes(&m.aik_pub).map_err(|_| IdentityError::BadSignature)?;
    let signed = bytes.get(..m.signed_len()).ok_or(IdentityError::Corrupt("manifest length"))?;
    vk.verify(&SIG_MANIFEST, signed, &AikSignature::from_bytes(&m.sig_aik)).map_err(|_| IdentityError::BadSignature)?;
    for d in &m.devices {
        HybridVerifyingKey::from_bytes(&d.dsk_pub).map_err(|_| IdentityError::BadKey)?;
        XWingPublicKey::from_bytes(&d.dik_pub).map_err(|_| IdentityError::BadKey)?;
    }
    Ok(m)
}

/// What to do with a verified manifest given the stored one (M1a spec §5.3).
#[derive(Debug, PartialEq, Eq)]
pub enum ManifestDecision {
    /// Store it; these devices disappeared and lose their prekeys and sessions.
    Store { removed: Vec<[u8; DEVICE_ID_LEN]> },
    /// Same bytes as stored.
    Duplicate,
    /// Same version, other bytes: keep the stored one and record this as evidence (Q8).
    Conflict,
}

/// Pure decision of §5.3.
pub fn decide(stored: Option<(&Manifest, &[u8])>, new: &Manifest, new_bytes: &[u8]) -> Result<ManifestDecision> {
    let Some((old, old_bytes)) = stored else {
        return Ok(ManifestDecision::Store { removed: vec![] });
    };
    if new.version < old.version {
        return Err(IdentityError::StaleVersion { stored: old.version });
    }
    if new.version == old.version {
        // The signed content decides, not the whole encoding: hedged signing (ML-DSA, and SLH-DSA
        // in M4c) gives a re-signed manifest other signature bytes for the same content. The AIK
        // signature is EUF-CMA, not strongly unforgeable (M4c spec, note on signature bytes).
        let signed = |m: &Manifest, b: &[u8]| b.get(..m.signed_len()).map(hash);
        let (n, o) = (signed(new, new_bytes), signed(old, old_bytes));
        return Ok(if n.is_some() && n == o { ManifestDecision::Duplicate } else { ManifestDecision::Conflict });
    }
    if old.revoked.iter().any(|r| new.devices.iter().any(|d| &d.device_id == r)) {
        return Err(IdentityError::RevivedDevice);
    }
    let removed = old.devices.iter().map(|d| d.device_id).filter(|id| !new.devices.iter().any(|d| &d.device_id == id)).collect();
    Ok(ManifestDecision::Store { removed })
}

/// Revokes `device_id`: removed from `devices`, added to `revoked`, version bumped (M1a §5.1).
pub fn revoke_device(aik: &AikSigningKey, current: &Manifest, device_id: &[u8; DEVICE_ID_LEN], now_s: u64, rng: &mut dyn CryptoRng) -> Result<Vec<u8>> {
    let devices: Vec<DeviceEntry> = current.devices.iter().filter(|d| &d.device_id != device_id).cloned().collect();
    let mut revoked = current.revoked.clone();
    if !revoked.contains(device_id) {
        revoked.push(*device_id);
    }
    build_manifest(aik, devices, revoked, current.version, now_s, rng)
}
