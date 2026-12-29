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
//! set that stands, what it has not acknowledged goes again under that set (orch, 7973979922),
//! never as the same envelopes but sealed anew ([`crate::own_again`]; orch, 7976020374).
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
use crate::own_again::Dropped;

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
    /// It went on a live link alone then: no row of it is in the outbox.
    pub on_link: bool,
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

/// The outbox rows for the own devices marked in `own_rebuild`, and the marks go. Where any of them
/// is built, that is under a set the device may have left: all its rows are dropped, and what they
/// carried goes again, sealed anew ([`crate::own_again::reseal`]; the rows of one send show that
/// they belong together, so none of them may go on under the new set). Where none is built,
/// nobody has seen any, and they stay to be built (returned in `rows` too: one may be building).
/// Not for a device that is behind again, nor while a set waits for its manifest: then the set
/// that stands is still the old one. `keep`: the kind of the rows of an `AksUpdate`. `unanswered`:
/// whether the device hasn't answered in the session that is used with it now (it may have
/// confirmed the set in another one). Its setup is dropped with the rest and may not go again as it
/// is, so what goes again needs a new one.
pub fn rebuild(store: &mut Store, own: &[u8; ACCOUNT_ID_LEN], keep: u8, unanswered: &dyn Fn(&Dev) -> bool, now_ms: u64) -> Result<Dropped> {
    let mut out = Dropped::default();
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
            tx.execute("DELETE FROM own_rebuild WHERE device_id = ?1", [d])?;
            let Ok(d) = Dev::try_from(d.as_slice()) else { continue };
            let built = tx.query_row("SELECT 1 FROM outbox WHERE to_account = ?1 AND to_device = ?2 AND kind != ?3 AND bundle IS NOT NULL LIMIT 1", params![&own[..], &d[..], keep], |_| Ok(())).optional()?.is_some();
            if built {
                let x = crate::own_again::reseal(tx, own, &d, keep, unanswered(&d), now_ms)?;
                out.rows.extend(x.rows);
                out.bundles.extend(x.bundles);
            } else {
                let mut st = tx.prepare("SELECT out_id FROM outbox WHERE to_account = ?1 AND to_device = ?2 AND kind != ?3")?;
                out.rows.extend(st.query_map(params![&own[..], &d[..], keep], |r| r.get::<_, i64>(0))?.collect::<core::result::Result<Vec<_>, _>>()?);
            }
        }
        Ok(())
    })?;
    Ok(out)
}

/// The newest `AksUpdate` goes to `device` as if it never had: its session is replaced.
pub fn send_anew(tx: &Transaction<'_>, device: &Dev) -> Result<()> {
    tx.execute("UPDATE own_aks_lag SET sent_ms = NULL WHERE device_id = ?1", [&device[..]])?;
    Ok(())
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
    type Row = (Vec<u8>, Vec<u8>, i64, Option<i64>, bool);
    let rows: Vec<Row> = {
        let mut st = store.conn().prepare_cached("SELECT device_id, tag_key_sealed, manifest_version, sent_ms, on_link FROM own_aks_lag ORDER BY device_id")?;
        let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    rows.into_iter()
        .map(|(d, sealed, mv, sent, on_link)| {
            let device: Dev = d.as_slice().try_into().map_err(|_| IdentityError::Corrupt("own_aks_lag.device_id"))?;
            let tag_key = SecretKey32::from_bytes(*store.sealer().open_array::<32>("own_aks_lag", "tag_key_sealed", &device, &sealed)?.expose_secret());
            Ok(Lag { device, tag_key, manifest_version: mv.max(0) as u64, sent_ms: sent.map(|s| s.max(0) as u64), on_link })
        })
        .collect()
}

/// The newest `AksUpdate` goes to `device` at `now_ms`, in the transaction of its outbox rows, or
/// on a live link alone (`on_link`).
pub fn mark_sent(tx: &Transaction<'_>, device: &Dev, now_ms: u64, on_link: bool) -> core::result::Result<(), hp_store::sql::Error> {
    tx.execute("UPDATE own_aks_lag SET sent_ms = ?1, on_link = ?3 WHERE device_id = ?2", params![now_ms.min(i64::MAX as u64) as i64, &device[..], on_link])?;
    Ok(())
}
