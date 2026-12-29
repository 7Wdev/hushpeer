//! M1a §5.4: this device's manifest, prekey record and address key set go to a contact's devices
//! until each says that it has them.
//!
//! A manifest and a prekey record go as a pointer and dozens of chunks, which nobody acknowledges:
//! one lost bundle loses the object, and nobody notices. So a contact's device that has read one
//! sends its id back in a `DELIVERED` receipt, and `identity_sent` keeps, per contact device and
//! type, the newest object that no receipt came for. It goes again, to that device only and
//! unchanged (as rule B's re-sends do, M5a §4.5), once nothing of it is on its way any more: once by
//! itself, and after that only when the device has shown since that it is there.
//!
//! Nothing here logs: ids and devices stay out of every trace.

use std::collections::BTreeSet;

use hp_session::store::OutRow;
use hp_store::sql::{params, Transaction};
use hp_store::{Store, StoreError};
use hp_wire::consts::BUNDLE_MAX_LIFETIME_MAILBOX;
use hp_wire::session::ctype;

use crate::forward::KIND_RESEND;

/// A contact's device, as (account, device).
type DevKey = ([u8; 32], [u8; 16]);

/// Whether an object of this type goes again until its receipt comes.
pub(crate) fn needs_receipt(ct: u8) -> bool {
    matches!(ct, ctype::MANIFEST | ctype::PREKEY | ctype::ADDRESS_KEY_SET)
}

/// In the commit that writes `out`: an object of these types that goes to a contact's device waits
/// for that device's receipt from now on, instead of an older one of its type. The first sending
/// and a re-send alike, with the devices as the rows name them.
pub(crate) fn sent(tx: &Transaction<'_>, own: &[u8; 32], out: &[OutRow]) -> Result<(), StoreError> {
    let mut seen = BTreeSet::new();
    for r in out {
        let (Some(acc), Some(dev), Some(conv), Some(id)) = (&r.to_account, &r.to_device, &r.conv_id, &r.message_id) else { continue };
        if acc == own || !seen.insert((*acc, *dev, *id)) {
            continue;
        }
        let n = tx.execute(
            "INSERT INTO identity_sent (account_id, device_id, ctype, message_id) \
             SELECT ?1, ?2, content_type, message_id FROM message WHERE conv_id = ?3 AND message_id = ?4 AND content_type IN (?5, ?6, ?7) \
             ON CONFLICT (account_id, device_id, ctype) DO UPDATE SET sends = CASE WHEN message_id = excluded.message_id THEN 2 ELSE 1 END, shown = 0, message_id = excluded.message_id",
            params![&acc[..], &dev[..], &conv[..], &id[..], ctype::MANIFEST, ctype::PREKEY, ctype::ADDRESS_KEY_SET],
        )?;
        if n > 0 {
            // an older one still waiting to go again to this device doesn't any more
            tx.execute(
                "DELETE FROM forward_out WHERE kind = ?1 AND to_account = ?2 AND to_device = ?3 AND message_id != ?4 AND message_id IN \
                 (SELECT message_id FROM message WHERE conv_id = ?5 AND content_type = (SELECT content_type FROM message WHERE conv_id = ?5 AND message_id = ?4))",
                params![KIND_RESEND, &acc[..], &dev[..], &id[..], &conv[..]],
            )?;
        }
    }
    Ok(())
}

/// In the commit: contact devices have these objects (their `DELIVERED`, or the routing ack of one
/// that went in a single bundle). A copy that waits to go again doesn't go.
pub(crate) fn received(tx: &Transaction<'_>, got: &[(DevKey, [u8; 8])]) -> Result<(), StoreError> {
    for ((acc, dev), id) in got {
        let n = tx.execute("DELETE FROM identity_sent WHERE account_id = ?1 AND device_id = ?2 AND message_id = ?3", params![&acc[..], &dev[..], &id[..]])?;
        if n > 0 {
            tx.execute("DELETE FROM forward_out WHERE kind = ?1 AND to_account = ?2 AND to_device = ?3 AND message_id = ?4", params![KIND_RESEND, &acc[..], &dev[..], &id[..]])?;
        }
    }
    Ok(())
}

/// In the commit, at the routing ack of a bundle that named the object `id` to a contact's device,
/// before its rows go: the device has it, if it went in that one bundle.
pub(crate) fn acked(tx: &Transaction<'_>, acc: &[u8], dev: &[u8], id: &[u8], bundle_id: &[u8; 16]) -> Result<(), StoreError> {
    tx.execute(
        "DELETE FROM identity_sent WHERE account_id = ?1 AND device_id = ?2 AND message_id = ?3 \
         AND NOT EXISTS (SELECT 1 FROM outbox WHERE to_account = ?1 AND message_id = ?3 AND (to_device IS NULL OR to_device = ?2) AND bundle_id IS NOT ?4)",
        params![acc, dev, id, &bundle_id[..]],
    )?;
    Ok(())
}

/// In the commit: these contact devices are there (a message of theirs opened, or a link with them
/// was bound), so what they lack may go again.
pub(crate) fn shown(tx: &Transaction<'_>, devices: &BTreeSet<DevKey>) -> Result<(), StoreError> {
    for (acc, dev) in devices {
        tx.execute("UPDATE identity_sent SET shown = 1 WHERE account_id = ?1 AND device_id = ?2 AND shown = 0", params![&acc[..], &dev[..]])?;
    }
    Ok(())
}

/// The upkeep: what is due goes to `forward_out` as a re-send, which leaves as soon as there is a
/// session. Due is an object with no receipt and nothing of it left in the outbox (a row stays there
/// until its ack or its expiry, `BUNDLE_MAX_LIFETIME`, and chunks get no ack), if it went only once
/// or the device has shown since that it is there. So an object goes at most once in that time, and
/// to a device that is gone for good twice. Returns how many.
pub(crate) fn due(store: &mut Store, now: u64) -> Result<usize, StoreError> {
    let any = store.conn().query_row("SELECT EXISTS (SELECT 1 FROM identity_sent WHERE sends = 1 OR shown = 1)", [], |r| r.get::<_, bool>(0))?;
    if !any {
        return Ok(0);
    }
    store.transaction(|tx, _| {
        Ok(tx.execute(
            "INSERT OR IGNORE INTO forward_out (kind, to_account, to_device, conv_account, message_id, until_ms) \
             SELECT ?1, s.account_id, s.device_id, s.account_id, s.message_id, ?2 FROM identity_sent s WHERE (s.sends = 1 OR s.shown = 1) \
             AND NOT EXISTS (SELECT 1 FROM outbox o WHERE o.message_id = s.message_id AND o.to_account = s.account_id AND (o.to_device IS NULL OR o.to_device = s.device_id))",
            params![KIND_RESEND, now.saturating_add(BUNDLE_MAX_LIFETIME_MAILBOX.as_millis() as u64) as i64],
        )?)
    })
}
