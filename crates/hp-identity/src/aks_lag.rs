//! M5a §4.3, §4.4 (step 8, cause C of issue #1, 7972878992; orch's ruling 7972913017): the own
//! other devices that have not shown yet that they hold the own address key set that stands here,
//! each with the tag key it last confirmed.
//!
//! A device listens under the set it knows, however old that is. So after a change of the own tag
//! key (a block's rotation, a revocation, another own device's set) nothing under the new tags
//! reaches it, the `AksUpdate` op included. Until it confirms the new set, that one op goes under
//! the tag key kept here, and everything else for it waits. After a revocation the new manifest goes
//! with it: a set that names a manifest the device doesn't hold can't stand there, so it could
//! never confirm. **No row: the device is up to date.**
//!
//! **Rows built before (`own_rebuild`).** What was built for an own device while it held another
//! set may name tags it stopped listening on long ago (a device away for longer than
//! `AKS_OLD_LISTEN` wrote messages under the set it knew). So once a device is known to hold the
//! set that stands, what it has not acknowledged is built again under that set (orch, 7973979922).
//!
//! A row is written in the transaction that replaces the set, and goes with the confirmation, or
//! in the transaction that revokes the device. So an old key is stored here only while a listed own
//! device needs it, whatever becomes of the old set's own row, and never addresses anyone else.

use hp_store::sql::{params, OptionalExtension, Transaction};
use hp_store::{ColumnSealer, Store};
use hp_wire::consts::{ACCOUNT_ID_LEN, DEVICE_ID_LEN};
use hp_wire::{AddressKeySet, SecretKey32};
use rand_core::CryptoRng;

use crate::account::txn;
use crate::error::{IdentityError, Result};

type Dev = [u8; DEVICE_ID_LEN];

/// An own device behind the set that stands here.
pub struct Lag {
    pub device: Dev,
    /// The tag key of the set it last confirmed.
    pub tag_key: SecretKey32,
    /// The own manifest version that set names.
    pub manifest_version: u64,
    /// When the newest `AksUpdate` last went to it, `None` if it has not yet.
    pub sent_ms: Option<u64>,
}

fn same(a: &SecretKey32, b: &SecretKey32) -> bool {
    bool::from(subtle::ConstantTimeEq::ct_eq(&a.expose_secret()[..], &b.expose_secret()[..]))
}

/// The own set `old` gives way to `new`: each device of `others` that was up to date is behind now,
/// with `old`'s tag key as what it knows. One that was behind already keeps the older key it confirmed.
/// The new set has gone to none of them. Nothing for a set with the same tag key (a mailbox
/// update): its tags are the ones they know.
pub(crate) fn replaced(tx: &Transaction<'_>, sealer: &ColumnSealer, rng: &mut dyn CryptoRng, others: &[Dev], old: &AddressKeySet, new: &AddressKeySet) -> Result<()> {
    if !same(&old.tag_key, &new.tag_key) {
        for d in others {
            let sealed = sealer.seal(rng, "own_aks_lag", "tag_key_sealed", d, old.tag_key.expose_secret())?;
            tx.execute("INSERT OR IGNORE INTO own_aks_lag (device_id, tag_key_sealed, manifest_version) VALUES (?1, ?2, ?3)", params![&d[..], sealed, old.manifest_version as i64])?;
        }
    }
    tx.execute("UPDATE own_aks_lag SET sent_ms = NULL", [])?;
    Ok(())
}

/// `device` holds the set that stands here: its row goes, and what was built for it before is
/// built again. Returns whether it had one.
pub(crate) fn confirmed(tx: &Transaction<'_>, device: &Dev) -> Result<bool> {
    let had = tx.execute("DELETE FROM own_aks_lag WHERE device_id = ?1", [&device[..]])? > 0;
    if had {
        mark_rebuild(tx, device)?;
    }
    Ok(had)
}

/// The set `old` that stood here gives way to `new`, sent by `device`: it holds `new`, maybe for
/// long. What was built for it under `old` is built again.
pub(crate) fn moved(tx: &Transaction<'_>, device: &Dev, old: &AddressKeySet, new: &AddressKeySet) -> Result<()> {
    if !same(&old.tag_key, &new.tag_key) {
        mark_rebuild(tx, device)?;
    }
    Ok(())
}

fn mark_rebuild(tx: &Transaction<'_>, device: &Dev) -> Result<()> {
    tx.execute("INSERT OR IGNORE INTO own_rebuild (device_id) VALUES (?1)", [&device[..]])?;
    Ok(())
}

/// What [`rebuild`] took back.
#[derive(Default)]
pub struct Rebuilt {
    /// The outbox rows to build again, those not built yet included (one may be building now).
    pub rows: Vec<i64>,
    /// The bundles dropped.
    pub bundles: Vec<[u8; 16]>,
}

/// The outbox rows for the own devices marked in `own_rebuild` lose their bundles, and the marks
/// go. Not for a device that is behind again, nor while a set waits for its manifest: then the
/// set that stands is still the old one. A row under a stored tag (`tag0`) stays as it is.
pub fn rebuild(store: &mut Store, own: &[u8; ACCOUNT_ID_LEN]) -> Result<Rebuilt> {
    let mut out = Rebuilt::default();
    let due: Vec<Vec<u8>> = {
        let mut st = store.conn().prepare_cached("SELECT device_id FROM own_rebuild WHERE device_id NOT IN (SELECT device_id FROM own_aks_lag)")?;
        let it = st.query_map([], |r| r.get(0))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    if due.is_empty() || crate::syncstore::aks_waits(store.conn(), own)? {
        return Ok(out);
    }
    txn(store, |tx, _| {
        for d in &due {
            let mut st = tx.prepare("SELECT out_id, bundle_id FROM outbox WHERE to_account = ?1 AND to_device = ?2 AND tag0 IS NULL ORDER BY out_id")?;
            let rows: Vec<(i64, Option<Vec<u8>>)> = st.query_map(params![&own[..], d], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<core::result::Result<_, _>>()?;
            for (row, b) in rows {
                out.rows.push(row);
                out.bundles.extend(b.and_then(|b| <[u8; 16]>::try_from(b.as_slice()).ok()));
            }
            tx.execute("UPDATE outbox SET bundle = NULL, bundle_id = NULL WHERE to_account = ?1 AND to_device = ?2 AND tag0 IS NULL AND bundle IS NOT NULL", params![&own[..], d])?;
            tx.execute("DELETE FROM own_rebuild WHERE device_id = ?1", [d])?;
        }
        Ok(())
    })?;
    Ok(out)
}

/// `device`, still behind, sent an own set that did not win here: it knows that one, which is newer
/// than what it last confirmed, or was made at the same time as the one that stands. Nothing if it
/// is up to date: then this is an old copy, on its way since before the confirmation.
pub(crate) fn knows(tx: &Transaction<'_>, sealer: &ColumnSealer, rng: &mut dyn CryptoRng, device: &Dev, set: &AddressKeySet) -> Result<()> {
    let row: Option<Vec<u8>> = tx.query_row("SELECT tag_key_sealed FROM own_aks_lag WHERE device_id = ?1", [&device[..]], |r| r.get(0)).optional()?;
    let Some(row) = row else { return Ok(()) };
    let had = SecretKey32::from_bytes(*sealer.open_array::<32>("own_aks_lag", "tag_key_sealed", device, &row)?.expose_secret());
    if !same(&had, &set.tag_key) {
        let sealed = sealer.seal(rng, "own_aks_lag", "tag_key_sealed", device, set.tag_key.expose_secret())?;
        tx.execute("UPDATE own_aks_lag SET tag_key_sealed = ?1, sent_ms = NULL WHERE device_id = ?2", params![sealed, &device[..]])?;
    }
    Ok(())
}

/// The devices that are behind, ascending.
pub fn lagging(store: &Store) -> Result<Vec<Lag>> {
    let rows: Vec<(Vec<u8>, Vec<u8>, i64, Option<i64>)> = {
        let mut st = store.conn().prepare_cached("SELECT device_id, tag_key_sealed, manifest_version, sent_ms FROM own_aks_lag ORDER BY device_id")?;
        let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    rows.into_iter()
        .map(|(d, sealed, mv, sent)| {
            let device: Dev = d.as_slice().try_into().map_err(|_| IdentityError::Corrupt("own_aks_lag.device_id"))?;
            let tag_key = SecretKey32::from_bytes(*store.sealer().open_array::<32>("own_aks_lag", "tag_key_sealed", &device, &sealed)?.expose_secret());
            Ok(Lag { device, tag_key, manifest_version: mv.max(0) as u64, sent_ms: sent.map(|s| s.max(0) as u64) })
        })
        .collect()
}

/// The newest `AksUpdate` goes to `device` at `now_ms`, in the transaction of its outbox rows.
pub fn mark_sent(tx: &Transaction<'_>, device: &Dev, now_ms: u64) -> core::result::Result<(), hp_store::sql::Error> {
    tx.execute("UPDATE own_aks_lag SET sent_ms = ?1 WHERE device_id = ?2", params![now_ms.min(i64::MAX as u64) as i64, &device[..]])?;
    Ok(())
}
