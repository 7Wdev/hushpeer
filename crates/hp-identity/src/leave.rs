//! A device that leaves its account: `RevokeDevice` of itself (M5a §3.4).
//!
//! The order, and what a stop between two steps leaves:
//!
//! 1. [`commit`]: the manifest without this device is stored here, marked as not yet published.
//!    Nothing is deleted. From here on the device is leaving ([`leaving`]: its own manifest no
//!    longer lists it), also after a restart.
//! 2. It waits until what only it holds has left ([`drained`]), then publishes the manifest.
//! 3. A remaining own device stores the manifest and, in the same transaction, takes over what a
//!    revoker does ([`take`]): it publishes the manifest too, rotates the address key set, and
//!    writes the receipt for the leaving device.
//! 4. The receipt is recorded here ([`confirm`]). Only then [`Store::erase_vault`] destroys the
//!    keys, and [`delete_rows`] deletes the sealed rows.
//!
//! Nothing here logs.

use hp_crypto::hash;
use hp_store::sql::{params, OptionalExtension, Transaction};
use hp_store::Store;
use hp_wire::consts::{BUNDLE_MAX_LIFETIME, DEVICE_ID_LEN, ENVELOPE_LEN};
use hp_wire::session::ctype;
use hp_wire::Manifest;
use rand_core::CryptoRng;

use crate::account::{accept_manifest_in, check_revocation, load_manifest, txn, Account, Cause, IdentityEvent};
use crate::error::{IdentityError, Result};
use crate::manifest::ManifestDecision;

/// `settings` key: a remaining own device holds the manifest by which this device leaves.
const CONFIRMED: &str = "leave_confirmed";

fn own_manifest(store: &Store, account: &Account) -> Result<(Manifest, Vec<u8>)> {
    load_manifest(store, &account.account_id)?.ok_or(IdentityError::Corrupt("own manifest missing"))
}

fn lists(m: &Manifest, d: &[u8; DEVICE_ID_LEN]) -> bool {
    m.devices.iter().any(|x| &x.device_id == d)
}

// ------------------------------------------------------------------------- the leaving device

/// Whether this device is leaving: the own manifest stored here does not list it. Only [`commit`]
/// stores such a manifest (one received from another own device is never applied, `hp-node`'s
/// `own_manifest_ok`).
pub fn leaving(store: &Store, account: &Account) -> Result<bool> {
    Ok(!lists(&own_manifest(store, account)?.0, &account.device.device_id))
}

/// As [`crate::account::revocation_base`], for this device itself. Refused for the account's last
/// device, and while it is leaving already.
pub fn base(store: &Store, account: &Account) -> Result<(Manifest, [u8; 32])> {
    let (cur, bytes) = own_manifest(store, account)?;
    let me = &account.device.device_id;
    if !lists(&cur, me) {
        return Err(IdentityError::Leaving);
    }
    if cur.devices.iter().all(|d| &d.device_id == me) {
        return Err(IdentityError::LastDevice);
    }
    Ok((cur, hash(&bytes)))
}

/// Step 1: stores `manifest`, this device's revocation of itself signed from the own manifest of
/// hash `base` ([`base`]), with its `manifest_publish_pending` mark. Checked as any revocation
/// ([`crate::account::commit_revocation`]); `StaleVersion` and nothing changed if the own manifest
/// changed meanwhile. No key, session or row goes, and no address key set is made: one made by a
/// device outside the manifest never wins (§4.3), so a remaining device rotates ([`take`]).
pub fn commit(store: &mut Store, account: &Account, base: &[u8; 32], manifest: &[u8], now_ms: u64) -> Result<()> {
    let version = check_revocation(store, account, &account.device.device_id, base, manifest)?;
    let mhash = hash(manifest);
    txn(store, |tx, _| {
        tx.execute(
            "UPDATE manifest SET version = ?1, bytes = ?2, hash = ?3, received_ms = ?4 WHERE account_id = ?5",
            params![version as i64, manifest, &mhash[..], now_ms as i64, &account.account_id[..]],
        )?;
        tx.execute(
            "INSERT INTO manifest_publish_pending (id, version) VALUES (1, ?1) ON CONFLICT (id) DO UPDATE SET version = excluded.version",
            [version as i64],
        )?;
        tx.execute("DELETE FROM settings WHERE key = ?1", [CONFIRMED])?;
        Ok(())
    })
}

/// Step 2: whether what only this device holds has left, so that the manifest may go. Once a peer
/// takes the manifest it opens nothing more from this device, and the manifest can overtake what
/// was sent before it.
///
/// - For at least one remaining own device, nothing waits: no sync op (`sync_pending`), no forward
///   (`forward_out`), and no bundle it has not acknowledged. The other own devices get the ops from
///   that one (§4.4).
/// - No message written here is still unacknowledged by every device of its contact, or
///   `BUNDLE_MAX_LIFETIME` has passed since [`commit`].
///
/// *Provisional, for orch:* both parts; the spec names no wait.
pub fn drained(store: &Store, account: &Account, now_ms: u64) -> Result<bool> {
    let (m, _) = own_manifest(store, account)?;
    let (own, me) = (&account.account_id, &account.device.device_id);
    let c = store.conn();
    let mut told = false;
    for d in m.devices.iter().filter(|d| &d.device_id != me) {
        let waits: i64 = c.query_row(
            "SELECT (SELECT count(*) FROM sync_pending WHERE to_device = ?2) \
             + (SELECT count(*) FROM forward_out WHERE to_account = ?1 AND to_device = ?2) \
             + (SELECT count(*) FROM outbox WHERE to_account = ?1 AND to_device = ?2)",
            params![&own[..], &d.device_id[..]],
            |r| r.get(0),
        )?;
        told |= waits == 0;
    }
    if !told {
        return Ok(false);
    }
    let since: i64 = c.query_row("SELECT received_ms FROM manifest WHERE account_id = ?1", [&own[..]], |r| r.get(0))?;
    if crate::due::due(since.max(0) as u64, BUNDLE_MAX_LIFETIME.as_millis() as u64, now_ms) {
        return Ok(true);
    }
    let written = [ctype::TEXT, ctype::REPLY, ctype::REACTION, ctype::EDIT, ctype::DELETE, ctype::DISAPPEARING, ctype::TEXT_PREVIEW].map(|t| t.to_string()).join(", ");
    let unread: i64 = c.query_row(
        &format!(
            "SELECT count(*) FROM message m WHERE m.sender_account_id = ?1 AND m.sender_device_id = ?2 AND m.acked = 0 AND m.delivery < 2 AND m.content_type IN ({written}) \
             AND EXISTS (SELECT 1 FROM outbox o WHERE o.conv_id = m.conv_id AND o.message_id = m.message_id)"
        ),
        params![&own[..], &me[..]],
        |r| r.get(0),
    )?;
    Ok(unread == 0)
}

/// The payload of the receipt (a `DELIVERED` in the own conversation) for the leaving device's
/// manifest `bytes`: one id, the first 8 bytes of the BLAKE3 of the manifest.
pub fn receipt_payload(bytes: &[u8]) -> Vec<u8> {
    let mut p = vec![1u8];
    p.extend_from_slice(&hash(bytes)[..8]);
    p
}

/// Whether `payload`, from the session of own device `from`, is the receipt this device waits for:
/// it is leaving, `from` stays in the account, and the id is that of the stored manifest.
pub fn is_receipt(store: &Store, account: &Account, from: &[u8; DEVICE_ID_LEN], payload: &[u8]) -> bool {
    own_manifest(store, account).is_ok_and(|(m, bytes)| !lists(&m, &account.device.device_id) && lists(&m, from) && payload == receipt_payload(&bytes))
}

/// Step 4, in the commit that takes the receipt: from here the device may erase itself.
pub fn confirm(tx: &Transaction<'_>) -> core::result::Result<(), hp_store::sql::Error> {
    tx.execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?1, x'01')", [CONFIRMED])?;
    Ok(())
}

/// Whether a remaining own device holds the manifest ([`confirm`]).
pub fn confirmed(store: &Store) -> Result<bool> {
    Ok(store.conn().query_row("SELECT 1 FROM settings WHERE key = ?1", [CONFIRMED], |_| Ok(())).optional()?.is_some())
}

/// The tables a leave empties (§3.4 step 3): the account's and the device's own keys, the address
/// key sets, the sessions with everything held for them, what still waited to be sent, and the
/// mailboxes (this account's and the ones it serves). Children before their parents.
const EMPTIED: [&str; 28] = [
    "account", "device_self", "own_spk", "address_key_set", "invite_prekey", "invite_used", "request", "flood_state", "invite", "outgoing_request", "joining", "skipped_key", "session", "engine_state", "outbox", "held_envelope",
    "fragment", "held_chunk", "pending_content", "held_setup", "prekey_waiting", "mailbox_own", "mailbox_key_held", "mailbox_duty", "sync_pending", "forward_out", "rotation_unsent", "manifest_publish_pending",
];

/// Step 5, after [`Store::erase_vault`]: deletes the sealed rows in one transaction, overwritten by
/// `secure_delete`, then every relay bucket, then checkpoints both databases (`TRUNCATE`).
/// Messages, contacts and the other public or unsealed rows stay where they are; like everything
/// else in the two databases, nobody can read them any more once this `Store` is dropped.
pub fn delete_rows(store: &mut Store, now_ms: u64) -> Result<()> {
    txn(store, |tx, _| {
        for t in EMPTIED {
            tx.execute(&format!("DELETE FROM {t}"), [])?;
        }
        tx.execute("UPDATE contact SET reintro_secret_sealed = NULL", [])?;
        Ok(())
    })?;
    store.note_key_deletion();
    store.relay().clear()?;
    store.checkpoint(now_ms)?;
    Ok(())
}

// ----------------------------------------------------------------------- the remaining devices

/// Whether `bytes` read as a manifest by which own device `sender` leaves: revoked by itself. Not
/// verified here ([`take`] does).
pub fn is_leave(bytes: &[u8], sender: &[u8; DEVICE_ID_LEN]) -> bool {
    Manifest::decode(bytes).is_ok_and(|m| !lists(&m, sender) && m.revoked.contains(sender))
}

/// The receipt for the leaving device, sealed in the session with it: its envelope, its routing ack
/// secret, and the tag that device listens on now.
pub struct Receipt {
    pub envelope: [u8; ENVELOPE_LEN],
    pub ack_secret: [u8; 16],
    pub tag: [u8; 8],
}

impl Drop for Receipt {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.ack_secret);
    }
}

/// [`Receipt`] as its outbox row holds it.
pub(crate) struct SealedReceipt {
    envelope: [u8; ENVELOPE_LEN],
    ack_sealed: Vec<u8>,
    tag: [u8; 8],
}

/// Accepts the own manifest by which own device `leaver` leaves, taken from that device's session,
/// as [`crate::account::accept_manifest`] does. If it is stored, this device does in the same
/// transaction what a revoker owes (§3.2), since the leaving one cannot:
///
/// - the manifest is marked as unpublished, so it goes to every contact and own device from here;
/// - a rotation of the address key set is due at once, outside the batch window (V4), with new keys
///   for every mailbox;
/// - the open single-use links the leaver made are revoked: only it could answer them (§4.2);
/// - `receipt` becomes an outbox row, which goes although the leaver's session is deleted here. So
///   the leaver destroys its keys only when this device holds the manifest for good.
///
/// Reusable links stay open: *provisional, for orch.*
pub fn take(store: &mut Store, account: &Account, bytes: &[u8], leaver: &[u8; DEVICE_ID_LEN], receipt: &Receipt, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<(ManifestDecision, Option<IdentityEvent>)> {
    if !is_leave(bytes, leaver) || leaver == &account.device.device_id {
        return Err(IdentityError::InvalidInput("not a manifest by which this device leaves"));
    }
    let row_key = &hash(&receipt.envelope)[..16];
    let ack_sealed = store.sealer().seal(rng, "outbox", "ack_secret_sealed", row_key, &receipt.ack_secret)?;
    let sealed = SealedReceipt { envelope: receipt.envelope, ack_sealed, tag: receipt.tag };
    accept_manifest_in(store, bytes, Some(&account.account_id), Cause::Leave(leaver, &sealed), now_ms)
}

/// The rest of [`take`], in the transaction that stores the manifest (`version`).
pub(crate) fn take_over(tx: &Transaction<'_>, version: u64, leaver: &[u8; DEVICE_ID_LEN], receipt: &SealedReceipt, now_ms: u64) -> Result<()> {
    tx.execute(
        "INSERT INTO manifest_publish_pending (id, version) VALUES (1, ?1) ON CONFLICT (id) DO UPDATE SET version = excluded.version",
        [version as i64],
    )?;
    tx.execute("UPDATE rotation_state SET last_rotation_ms = NULL, pending_since_ms = coalesce(pending_since_ms, ?1) WHERE id = 1", [now_ms as i64])?;
    let links = "SELECT invite_id FROM invite WHERE state = 1 AND kind = 1 AND creator_device_id = ?1";
    tx.execute(&format!("DELETE FROM invite_prekey WHERE invite_id IN ({links})"), [&leaver[..]])?;
    tx.execute(&format!("DELETE FROM request WHERE invite_id IN ({links})"), [&leaver[..]])?;
    tx.execute("UPDATE invite SET state = 4, seed_sealed = x'', bundle_sealed = x'', access_key_sealed = NULL WHERE state = 1 AND kind = 1 AND creator_device_id = ?1", [&leaver[..]])?;
    // no destination: the leaver is no device of the account any more, so its rows are deleted
    // (`delete_device_state`), and nothing addresses it but this tag
    tx.execute(
        "INSERT INTO outbox (envelope, created_ms, kind, ack_secret_sealed, tag0, expiry_ms) VALUES (?1, ?2, 0, ?3, ?4, 0)",
        params![&receipt.envelope[..], now_ms as i64, receipt.ack_sealed, &receipt.tag[..]],
    )?;
    Ok(())
}
