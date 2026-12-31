//! A device that leaves its account: `RevokeDevice` of itself (M5a §3.4).
//!
//! The order, and what a stop between two steps leaves:
//!
//! 1. [`commit`]: the manifest without this device is stored here, marked as not yet published.
//!    Nothing is deleted. From here on the device is leaving ([`leaving`]: its own manifest no
//!    longer lists it), also after a restart.
//! 2. It waits until what only it holds has left ([`waiting`]), then sends the manifest to its own
//!    devices, and to nobody else.
//! 3. A remaining own device stores the manifest and, in the same transaction, takes over what a
//!    revoker does ([`take`]): it publishes the manifest, rotates the address key set, and stores
//!    the receipts for the leaving device, which go one by one on their days ([`release`]).
//! 4. A receipt is recorded here ([`confirm`]). Only then [`Store::erase_vault`] destroys the
//!    keys, and [`delete_rows`] deletes the sealed rows.
//!
//! Nothing here logs.

use hp_crypto::hash;
use hp_store::sql::{params, Connection, OptionalExtension, Transaction};
use hp_store::Store;
use hp_wire::consts::{BUNDLE_LEN, BUNDLE_MAX_LIFETIME, DEVICE_ID_LEN, ENVELOPE_LEN};
use hp_wire::session::ctype;
use hp_wire::sync::sync_kind;
use hp_wire::Manifest;
use rand_core::CryptoRng;

use crate::account::{accept_manifest_with, check_revocation, load_manifest, txn, Account, IdentityEvent, InApply};
use crate::error::{IdentityError, Result};
use crate::manifest::ManifestDecision;
use crate::syncrepair::SyncHashKey;
use crate::syncstore::{self, OwnDevices};

/// `settings` key: a remaining own device holds the manifest by which this device leaves.
const CONFIRMED: &str = "leave_confirmed";
/// `settings` key: the own manifest that stood before the leave ([`shown_manifest`]).
const BEFORE: &str = "leave_manifest_before";
/// `settings` key: the own devices that have shown since the leave began which ops they hold
/// ([`heard`]), their ids in a row.
const HEARD: &str = "leave_heard";
/// `settings` key, on a device that stays: the devices that left by themselves, as this device
/// heard from each itself ([`take`]), and to which device each one's reusable links passed.
/// Pairs of ids in a row.
const LEFT: &str = "left_by_themselves";
/// `settings` key, on a device that stays: the reusable links made here get new prekeys, whatever
/// the age of theirs ([`account::invite_tick`](crate::account::invite_tick)).
const NEW_PREKEYS: &str = "invite_new_prekeys";
/// `settings` key: what the others lacked when it went out ([`note_lacked`]).
const LACKED: &str = "leave_lacked";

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
    let version = check_revocation(store, account, &account.device.device_id, base, manifest)?.version;
    let mhash = hash(manifest);
    let (_, before) = own_manifest(store, account)?;
    txn(store, |tx, _| {
        tx.execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)", params![BEFORE, before])?;
        tx.execute(
            "UPDATE manifest SET version = ?1, bytes = ?2, hash = ?3, received_ms = ?4 WHERE account_id = ?5",
            params![version as i64, manifest, &mhash[..], now_ms as i64, &account.account_id[..]],
        )?;
        tx.execute(
            "INSERT INTO manifest_publish_pending (id, version) VALUES (1, ?1) ON CONFLICT (id) DO UPDATE SET version = excluded.version",
            [version as i64],
        )?;
        tx.execute("DELETE FROM settings WHERE key IN (?1, ?2, ?3)", [CONFIRMED, LACKED, HEARD])?;
        Ok(())
    })
}

/// The messages with a row that has not gone or is not acknowledged (?1: the own account).
const ON_THEIR_WAY: &str = "SELECT conv_id, message_id FROM outbox WHERE message_id IS NOT NULL \
     UNION SELECT v.conv_id, f.message_id FROM forward_out f JOIN conversation v ON v.peer_account_id = f.conv_account WHERE f.to_account != ?1";

/// What of this device's others do not have yet ([`waiting`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Waiting {
    /// The own devices that stay and for which something waits.
    pub devices: Vec<[u8; DEVICE_ID_LEN]>,
    /// The messages written here that no device of their contact has acknowledged: those still on
    /// their way, and once the manifest may go also those whose bundles expired since a bundle's
    /// life before [`commit`].
    pub messages: u32,
    /// The manifest may go: nothing waits, or it waited long enough.
    pub may_go: bool,
}

/// Step 2: what only this device holds and has not left yet. Once a peer takes the manifest it opens
/// nothing more from this device, and the manifest can overtake what was sent before it. So it goes
/// only when
///
/// - every own device that stays has shown since [`commit`] which ops it holds ([`heard`]; an op
///   that expired on its way before the leave waits nowhere), and nothing waits for it: no sync op,
///   no forward or copy, no own set it has not confirmed, nothing to be sealed anew, no history
///   copy, and no bundle it could acknowledge and has not. (A chunk is never acknowledged, so it
///   does not count.)
/// - every message written here is acknowledged by a device of its contact, or its rows expired.
///
/// `BUNDLE_MAX_LIFETIME` after [`commit`] it goes anyway, if at least one own device has everything
/// (orch, issue #1, 8005355588). *Provisional, for orch:* that condition. Without it a `Block` made
/// here could be lost to all of them, and a device that could not take the ops could not take the
/// manifest either, so there would be no receipt.
pub fn waiting(store: &Store, account: &Account, now_ms: u64) -> Result<Waiting> {
    let (m, _) = own_manifest(store, account)?;
    let (own, me) = (&account.account_id, &account.device.device_id);
    let c = store.conn();
    let mut out = Waiting::default();
    let mut complete = false;
    let heard_of = heard_from(c)?;
    for d in m.devices.iter().filter(|d| &d.device_id != me) {
        if !heard_of.contains(&d.device_id) || waits_for(c, own, &d.device_id)? {
            out.devices.push(d.device_id);
        } else {
            complete = true;
        }
    }
    let written = [ctype::TEXT, ctype::REPLY, ctype::REACTION, ctype::EDIT, ctype::DELETE, ctype::DISAPPEARING, ctype::TEXT_PREVIEW].map(|t| t.to_string()).join(", ");
    out.messages = c.query_row(
        &format!(
            "SELECT count(*) FROM message WHERE (conv_id, message_id) IN ({ON_THEIR_WAY}) \
             AND sender_account_id = ?1 AND sender_device_id = ?2 AND acked = 0 AND delivery < 2 AND content_type IN ({written})"
        ),
        params![&own[..], &me[..]],
        |r| r.get(0),
    )?;
    let (since, life) = (since(c, own)?, BUNDLE_MAX_LIFETIME.as_millis() as u64);
    let long = late(store, account, now_ms)?;
    out.may_go = complete && (long || (out.devices.is_empty() && out.messages == 0));
    if out.may_go {
        // it reads every message, so not while it waits
        out.messages = c.query_row(
            &format!(
                "SELECT count(*) FROM message WHERE sender_account_id = ?1 AND sender_device_id = ?2 AND acked = 0 AND delivery < 2 AND content_type IN ({written}) \
                 AND (sent_ms >= ?3 OR (conv_id, message_id) IN ({ON_THEIR_WAY}))"
            ),
            params![&own[..], &me[..], since.saturating_sub(life as i64)],
            |r| r.get(0),
        )?;
    }
    Ok(out)
}

/// Whether anything waits here for own device `d` ([`waiting`]).
fn waits_for(c: &Connection, own: &[u8; 32], d: &[u8; DEVICE_ID_LEN]) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS (SELECT 1 FROM sync_pending WHERE to_device = ?2) \
         OR EXISTS (SELECT 1 FROM forward_out WHERE to_account = ?1 AND to_device = ?2) \
         OR EXISTS (SELECT 1 FROM own_aks_lag WHERE device_id = ?2) \
         OR EXISTS (SELECT 1 FROM own_again WHERE to_device = ?2) \
         OR EXISTS (SELECT 1 FROM own_rebuild WHERE device_id = ?2) \
         OR EXISTS (SELECT 1 FROM history_out WHERE device_id = ?2 AND secret_sealed IS NOT NULL) \
         OR EXISTS (SELECT 1 FROM outbox WHERE to_account = ?1 AND to_device = ?2 AND ack_secret_sealed IS NOT NULL)",
        params![&own[..], &d[..]],
        |r| r.get(0),
    )?)
}

/// The devices of [`heard`].
fn heard_from(c: &Connection) -> Result<Vec<[u8; DEVICE_ID_LEN]>> {
    let v: Vec<u8> = c.query_row("SELECT value FROM settings WHERE key = ?1", [HEARD], |r| r.get(0)).optional()?.unwrap_or_default();
    let (ids, rest) = v.as_chunks::<DEVICE_ID_LEN>();
    if !rest.is_empty() {
        return Err(IdentityError::Corrupt("leave_heard"));
    }
    Ok(ids.to_vec())
}

/// Whether this leaving device has not heard yet which ops own device `d` holds ([`heard`]).
pub(crate) fn unheard(c: &Connection, d: &[u8; DEVICE_ID_LEN]) -> Result<bool> {
    Ok(!heard_from(c)?.contains(d))
}

/// Own device `d` showed by its digest (§4.4) which ops it holds, the first time since the leave
/// began: for each kind of `differs`, where its entries are not the ones here, everything this device
/// has waits for it, once. So `d` has all of it once nothing waits any more, whatever `d` made
/// itself meanwhile: the digests need not become equal.
pub fn heard(tx: &Transaction<'_>, d: &[u8; DEVICE_ID_LEN], differs: &[u8]) -> Result<()> {
    let mut ids = heard_from(tx)?;
    if ids.contains(d) {
        return Ok(());
    }
    for kind in differs {
        tx.execute("INSERT OR IGNORE INTO sync_pending (to_device, kind, key) SELECT ?1, kind, key FROM sync_lww WHERE kind = ?2", params![&d[..], kind])?;
    }
    ids.push(*d);
    tx.execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)", params![HEARD, ids.concat()])?;
    Ok(())
}

/// Asks the own devices that stay and that it has not [`heard`] of since the leave began which ops
/// they hold, each once nothing else waits for it. The question is the own set (`AksUpdate`): a
/// device that holds it answers with its digest at once (§4.3), so nothing new goes over the wire.
/// `lately`: those asked a short while ago, whose answer may be on its way. Gives those asked now.
pub fn ask(store: &mut Store, account: &Account, hk: &SyncHashKey, lately: &dyn Fn(&[u8; DEVICE_ID_LEN]) -> bool, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<[u8; DEVICE_ID_LEN]>> {
    let own = OwnDevices::load(store, account)?;
    let mut who = Vec::new();
    for d in own.others() {
        if !lately(&d) && unheard(store.conn(), &d)? && !waits_for(store.conn(), &own.account, &d)? {
            who.push(d);
        }
    }
    if who.is_empty() {
        return Ok(who);
    }
    // an account whose set never changed has no op of it yet. This device makes it as one of the
    // account, which it still is for the others: a revoked device's would be refused, here too
    if syncstore::rebuild(store, sync_kind::AKS_UPDATE, &own.account)?.is_none() {
        let set = syncstore::body_now(store, sync_kind::AKS_UPDATE, &own.account)?.ok_or(IdentityError::Corrupt("own address key set"))?;
        let mut before = own.clone();
        before.revoked.retain(|d| d != &own.device);
        before.current.push(own.device);
        syncstore::make_op(store, hk, &before, set, now_ms, rng)?;
    }
    txn(store, |tx, _| {
        for d in &who {
            tx.execute("INSERT OR IGNORE INTO sync_pending (to_device, kind, key) VALUES (?1, ?2, ?3)", params![&d[..], sync_kind::AKS_UPDATE, &own.account[..]])?;
        }
        Ok(())
    })?;
    Ok(who)
}

/// When the leave began: the own manifest that stands was stored by [`commit`].
fn since(c: &Connection, own: &[u8; 32]) -> Result<i64> {
    Ok(c.query_row("SELECT received_ms FROM manifest WHERE account_id = ?1", [&own[..]], |r| r.get(0))?)
}

/// Whether a leave that began ([`leaving`]) has waited `BUNDLE_MAX_LIFETIME`: from then on this
/// device takes nothing new from contacts, so that what it has to hand on comes to an end.
pub fn late(store: &Store, account: &Account, now_ms: u64) -> Result<bool> {
    let since = since(store.conn(), &account.account_id)?;
    Ok(crate::due::due(since.max(0) as u64, BUNDLE_MAX_LIFETIME.as_millis() as u64, now_ms))
}

/// Keeps what the others lacked when the manifest went to them (`w`), for the app, also after a
/// restart ([`lacked`]): from then on the rows of the manifest itself wait too.
pub fn note_lacked(store: &mut Store, w: &Waiting) -> Result<()> {
    let mut v = w.messages.to_be_bytes().to_vec();
    v.extend(w.devices.iter().flatten());
    txn(store, |tx, _| {
        tx.execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)", params![LACKED, v])?;
        Ok(())
    })
}

/// What [`note_lacked`] kept.
pub fn lacked(store: &Store) -> Result<Waiting> {
    let v: Vec<u8> = store.conn().query_row("SELECT value FROM settings WHERE key = ?1", [LACKED], |r| r.get(0)).optional()?.unwrap_or_default();
    let Some((n, ids)) = v.split_first_chunk::<4>() else { return Ok(Waiting { may_go: true, ..Waiting::default() }) };
    let (devices, rest) = ids.as_chunks::<DEVICE_ID_LEN>();
    if !rest.is_empty() {
        return Err(IdentityError::Corrupt("leave_lacked"));
    }
    Ok(Waiting { devices: devices.to_vec(), messages: u32::from_be_bytes(*n), may_go: true })
}

/// The own manifest this device tells others of besides the leave itself (to an own device that is
/// behind, to a contact's device that had no session before): while it is leaving, the one from
/// before. The new one would end the sessions with this device before what waits has gone, and a
/// contact gets it only from a device that stays (orch, issue #1, 8005355588).
pub fn shown_manifest(store: &Store, account: &Account) -> Result<Vec<u8>> {
    let before: Option<Vec<u8>> = store.conn().query_row("SELECT value FROM settings WHERE key = ?1", [BEFORE], |r| r.get(0)).optional()?;
    let (m, bytes) = own_manifest(store, account)?;
    match before {
        Some(b) if !lists(&m, &account.device.device_id) => Ok(b),
        _ => Ok(bytes),
    }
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
/// key sets with the tags and covers kept of them, the routes to others, the sessions with everything
/// held for them, a history copy, what still waited to be sent or applied, the mailboxes (this
/// account's and the ones it serves), its backup, its restore, its beacon and
/// the relays it used. Children before their parents.
pub const EMPTIED: [&str; 61] = [
    "account", "device_self", "own_spk", "address_key_set", "invite_prekey", "invite_used", "request", "flood_state", "invite", "outgoing_request", "joining", "join_secret", "skipped_key", "session", "engine_state", "outbox", "held_envelope",
    "fragment", "held_chunk", "pending_content", "held_setup", "prekey_waiting", "mailbox_own", "mailbox_key_held", "mailbox_duty", "sync_pending", "forward_out", "rotation_unsent", "manifest_publish_pending",
    "contact_route", "held_content", "history_in", "history_out", "history_out_conv", "identity_due", "join_queue", "leave_receipt", "link_setup_pending", "own_again", "own_aks_lag", "own_old_tag", "own_pair_key", "own_rebuild", "pending_receipt",
    "seen_envelope", "session_number", "identity_sent", "identity_pending", "backup_heard", "backup_mailbox", "backup_none", "backup_out", "backup_post", "backup_retag", "beacon_alert", "beacon_object", "beacon_old", "beacon_read",
    "restore_state", "restored_device", "past_anchor",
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
        // the ops kept whole hold the blocks' secrets and by which link somebody came
        tx.execute("DELETE FROM sync_lww WHERE body_sealed IS NOT NULL", [])?;
        tx.execute("DELETE FROM settings WHERE key IN (?1, ?2, ?3)", [BEFORE, LACKED, HEARD])?;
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

/// One receipt for the leaving device, sealed in the session with it and covered under the tag it
/// listens on at `due_ms`: a finished bundle but for its postage. No key of it is kept.
#[derive(Clone)]
pub struct Receipt {
    pub envelope: [u8; ENVELOPE_LEN],
    pub bundle: [u8; BUNDLE_LEN],
    /// The bundle's slot 0.
    pub tag: [u8; 8],
    pub due_ms: u64,
    /// The bundle's expiry.
    pub expires_ms: u64,
}

/// Accepts the own manifest by which own device `leaver` leaves, taken from that device's session,
/// as [`crate::account::accept_manifest`] does. If it is stored, this device does in the same
/// transaction what a revoker owes (§3.2), since the leaving one cannot:
///
/// - the manifest is marked as unpublished, so it goes to every contact and own device from here:
///   the leaver sent it to its own devices only;
/// - a rotation of the address key set is due at once, outside the batch window (V4), with new keys
///   for every mailbox;
/// - the open single-use links the leaver made, and this device's own, are closed, as for any own
///   manifest that removes a device. The reusable ones stay open ([`links_stay`]);
/// - `receipts` are stored, each for its day ([`release`]), although the leaver's session is deleted
///   here. So the leaver destroys its keys only when this device holds the manifest for good.
///
/// `then` runs in that transaction, as in [`crate::account::accept_manifest_in`].
pub fn take(store: &mut Store, account: &Account, bytes: &[u8], leaver: &[u8; DEVICE_ID_LEN], receipts: &[Receipt], now_ms: u64, then: InApply<'_>) -> Result<(ManifestDecision, Option<IdentityEvent>)> {
    if !is_leave(bytes, leaver) || leaver == &account.device.device_id || receipts.is_empty() {
        return Err(IdentityError::InvalidInput("not a manifest by which this device leaves"));
    }
    let m = Manifest::decode(bytes)?;
    accept_manifest_with(store, bytes, Some(&account.account_id), None, now_ms, then, |tx| take_over(tx, &m, leaver, receipts, now_ms))
}

/// The rest of [`take`], in the transaction that stores the manifest `m`.
fn take_over(tx: &Transaction<'_>, m: &Manifest, leaver: &[u8; DEVICE_ID_LEN], receipts: &[Receipt], now_ms: u64) -> Result<()> {
    tx.execute(
        "INSERT INTO manifest_publish_pending (id, version) VALUES (1, ?1) ON CONFLICT (id) DO UPDATE SET version = excluded.version",
        [m.version as i64],
    )?;
    // every device that stays finds the same one
    let heir = m.devices.iter().map(|d| d.device_id).min().ok_or(IdentityError::LastDevice)?;
    let mut left = left_by_themselves(tx)?;
    left.push((*leaver, heir));
    put_left(tx, &left)?;
    tx.execute("UPDATE rotation_state SET last_rotation_ms = NULL, pending_since_ms = coalesce(pending_since_ms, ?1) WHERE id = 1", [now_ms as i64])?;
    for r in receipts {
        tx.execute(
            "INSERT INTO leave_receipt (tag, leaver, envelope, bundle, due_ms, expires_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![&r.tag[..], &leaver[..], &r.envelope[..], &r.bundle[..], r.due_ms as i64, r.expires_ms as i64],
        )?;
    }
    Ok(())
}

type Dev = [u8; DEVICE_ID_LEN];

fn left_by_themselves(c: &Connection) -> Result<Vec<(Dev, Dev)>> {
    let v: Vec<u8> = c.query_row("SELECT value FROM settings WHERE key = ?1", [LEFT], |r| r.get(0)).optional()?.unwrap_or_default();
    let (ids, rest) = v.as_chunks::<DEVICE_ID_LEN>();
    let (pairs, odd) = ids.as_chunks::<2>();
    if !rest.is_empty() || !odd.is_empty() {
        return Err(IdentityError::Corrupt("left_by_themselves"));
    }
    Ok(pairs.iter().map(|[d, heir]| (*d, *heir)).collect())
}

fn put_left(tx: &Transaction<'_>, left: &[(Dev, Dev)]) -> Result<()> {
    let v: Vec<u8> = left.iter().flat_map(|(d, heir)| [*d, *heir]).flatten().collect();
    tx.execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)", params![LEFT, v])?;
    Ok(())
}

/// The device that a reusable link made by `maker` belongs to now: `maker`, or, if it left by
/// itself, the one its links passed to ([`links_stay`]), which may have left since too.
pub(crate) fn maker_now(c: &Connection, maker: &Dev) -> Result<Dev> {
    let left = left_by_themselves(c)?;
    let mut d = *maker;
    // each device leaves once, so this ends
    for _ in 0..=left.len() {
        match left.iter().find(|(l, _)| *l == d) {
            Some((_, heir)) => d = *heir,
            None => break,
        }
    }
    Ok(d)
}

/// Whether the reusable links stay open under an own manifest that removes `removed`, applied in this
/// transaction: only if it is the leave of that one device, which this device heard from the leaver
/// itself ([`take`]; the owner's decision, issue #1, 8116808955). Then the leaver's pass to one of
/// the devices that stay (`own` is this one), and those made here get new prekeys at the next
/// [`account::invite_tick`](crate::account::invite_tick): the leaver had the old ones.
pub(crate) fn links_stay(tx: &Transaction<'_>, own: &OwnDevices, removed: &[Dev]) -> Result<bool> {
    let mut left = left_by_themselves(tx)?;
    let heir = match removed {
        [d] => left.iter().find(|(l, _)| l == d).map(|(_, heir)| (*d, *heir)),
        _ => None,
    };
    let Some((leaver, heir)) = heir else {
        // with a revocation this device had not heard of: the leaver counts as revoked too
        let n = left.len();
        left.retain(|(l, _)| !removed.contains(l));
        if left.len() != n {
            put_left(tx, &left)?;
        }
        return Ok(false);
    };
    let heir = (heir != own.device).then_some(&heir[..]);
    tx.execute("UPDATE invite SET creator_device_id = ?1 WHERE kind = 2 AND creator_device_id = ?2", params![heir, &leaver[..]])?;
    tx.execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?1, x'01')", [NEW_PREKEYS])?;
    Ok(true)
}

/// Whether the reusable links made here owe new prekeys ([`links_stay`]).
pub(crate) fn new_prekeys_due(c: &Connection) -> Result<bool> {
    Ok(c.query_row("SELECT 1 FROM settings WHERE key = ?1", [NEW_PREKEYS], |_| Ok(())).optional()?.is_some())
}

/// Each of them has one.
pub(crate) fn new_prekeys_made(tx: &Transaction<'_>) -> Result<()> {
    tx.execute("DELETE FROM settings WHERE key = ?1", [NEW_PREKEYS])?;
    Ok(())
}

/// The receipts whose day has come go into the outbox, at every tick of a device that stays. Of
/// several for one leaver (this device was off) only the newest: the leaver listens on its tag the
/// longest. The outbox row has no destination, since the leaver is no device of the account any
/// more: nothing addresses it but the tag. Whether any went.
pub fn release(store: &mut Store, now_ms: u64) -> Result<bool> {
    let now = now_ms as i64;
    let due = store.conn().query_row("SELECT 1 FROM leave_receipt WHERE expires_ms <= ?1 OR (released = 0 AND due_ms <= ?1) LIMIT 1", [now], |_| Ok(())).optional()?;
    if due.is_none() {
        return Ok(false);
    }
    txn(store, |tx, _| {
        tx.execute("DELETE FROM leave_receipt WHERE expires_ms <= ?1", [now])?;
        tx.execute(
            "DELETE FROM leave_receipt WHERE released = 0 AND due_ms <= ?1 \
             AND EXISTS (SELECT 1 FROM leave_receipt n WHERE n.leaver = leave_receipt.leaver AND n.due_ms <= ?1 AND n.due_ms > leave_receipt.due_ms)",
            [now],
        )?;
        let went = tx.execute(
            "INSERT INTO outbox (envelope, created_ms, kind, tag0, expiry_ms) SELECT envelope, ?1, 0, tag, expires_ms FROM leave_receipt WHERE released = 0 AND due_ms <= ?1",
            [now],
        )?;
        tx.execute("UPDATE leave_receipt SET released = 1 WHERE due_ms <= ?1", [now])?;
        Ok(went > 0)
    })
}

/// The finished bundle (without postage) of the outbox row with this slot 0 and envelope, if it is a
/// receipt's ([`release`]). It goes as it is: its cover cannot be made again.
pub fn made_bundle(c: &Connection, tag0: &[u8; 8], envelope: &[u8; ENVELOPE_LEN]) -> Option<[u8; BUNDLE_LEN]> {
    let b: Vec<u8> = c.query_row("SELECT bundle FROM leave_receipt WHERE tag = ?1 AND envelope = ?2", params![&tag0[..], &envelope[..]], |r| r.get(0)).ok()?;
    b.try_into().ok()
}
