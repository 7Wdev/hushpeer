//! The members of a group who aren't contacts, as far as an account's identity goes (M5b spec §3.1,
//! §5.1; layouts §1, §4.3): by which tags their devices are found and which cover those have, under
//! which secret each is addressed, and whether a member's manifest is the one that the log names.
//!
//! Pure: the store has none of it yet.

use hp_crypto::group::{device_tag, door_sub, door_tag, inbox_key, secret_id};
use hp_crypto::{hash, CoverKey, CoverKind, SecretBytes};
use hp_wire::beacon::ObjectRef;
use hp_wire::group_op::{Devices, OpBody, OpCore};
use hp_wire::Manifest;

use crate::beacon::{check_object, CheckedObject};
use crate::error::{IdentityError, Result};

/// A tag of a group with the keys of its cover.
pub struct GroupTag {
    pub tag: [u8; 8],
    /// `Group` or `Door`.
    pub kind: CoverKind,
    pub epoch: u64,
    pub key: CoverKey,
}

/// A member device's tag on one day under one of the group's secrets: to send to it, and for a device
/// itself to listen on.
pub fn device(group_secret: &SecretBytes<32>, account: &[u8; 32], device: &[u8; 16], epoch: u64) -> GroupTag {
    let inbox = inbox_key(group_secret, account);
    GroupTag { tag: device_tag(&inbox, device, epoch), kind: CoverKind::Group, epoch, key: CoverKey::group(&inbox, device, epoch) }
}

/// The tag of one of a group's doors (0, 1, 2) on one day.
pub fn door(door_key: &SecretBytes<32>, which: u8, epoch: u64) -> GroupTag {
    let sub = door_sub(door_key, which);
    GroupTag { tag: door_tag(&sub, epoch), kind: CoverKind::Door, epoch, key: CoverKey::door(&sub, epoch) }
}

/// Under which of its secrets a group addresses a device: the newest that it has confirmed (spec §3.1).
/// Each part and each `Hello` of the device names one by its `secret_id`.
///
/// `secrets`: those of the group that are here, the oldest first. `before`: what the device was
/// addressed under so far. A message that comes late names an older one and changes nothing; one that
/// names a secret that isn't here neither. `None`: it has confirmed none that is still here. *Under
/// which one it is addressed then, the spec doesn't say.*
pub fn confirmed(secrets: &[SecretBytes<32>], before: Option<[u8; 4]>, named: [u8; 4]) -> Option<[u8; 4]> {
    let place = |id: &[u8; 4]| secrets.iter().rposition(|s| secret_id(s) == *id);
    match (before.filter(|b| place(b).is_some()), place(&named)) {
        (Some(b), Some(n)) if place(&b) > Some(n) => Some(b),
        (_, Some(_)) => Some(named),
        (b, None) => b,
    }
}

/// What a `Devices` calls the hash of a manifest: BLAKE3 of what its account key has signed, so without the
/// signature. *A manifest that is signed again has other signature bytes and says the same* (M1a §5.3).
/// Provisional: the layouts don't say which bytes.
pub fn manifest_hash(m: &Manifest, bytes: &[u8]) -> Option<[u8; 32]> {
    bytes.get(..m.signed_len()).map(hash)
}

/// Whether a verified manifest is the one that this `Devices` names: its account, version and hash, the same
/// devices, and the same revoked ones (orch, 8221547670, sentence 4). Until such a manifest is here the
/// operation has no effect.
pub fn is_named_by(m: &Manifest, bytes: &[u8], op: &OpCore) -> bool {
    let OpBody::Devices(d) = &op.body else { return false };
    m.account_id == op.account && m.version == op.manifest_version && manifest_hash(m, bytes) == Some(d.manifest_hash) && same_devices(m, d)
}

fn same_devices(m: &Manifest, d: &Devices) -> bool {
    let sorted = |mut l: Vec<[u8; 16]>| {
        l.sort_unstable();
        l
    };
    sorted(m.devices.iter().map(|e| e.device_id).collect()) == sorted(d.devices.iter().map(|(id, _)| *id).collect()) && sorted(m.revoked.clone()) == sorted(d.revoked.clone())
}

/// Checks a member's manifest object that was fetched by the reference in its `Devices`, as a contact's
/// (M5a §6.3), and that the manifest in it is the one that the operation names. The prekeys in it are what
/// a session with the member's devices is made with.
pub fn check_member(sealed: &[u8], op: &OpCore, stored: Option<(u64, &[u8])>, now_s: u64) -> Result<CheckedObject> {
    let OpBody::Devices(d) = &op.body else { return Err(IdentityError::InvalidInput("not a Devices")) };
    let r: &ObjectRef = &d.manifest.object;
    let c = check_object(sealed, r, &op.account, stored, now_s)?;
    if !is_named_by(&c.manifest, &c.manifest_bytes, op) {
        return Err(IdentityError::InvalidInput("not the manifest that the operation names"));
    }
    Ok(c)
}
