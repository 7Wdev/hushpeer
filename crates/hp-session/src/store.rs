//! Committing the session layer to `hp-store` (M1 persistence; M1-review D8). Feature `store`.
//!
//! One sealed `engine_state` row per device, written in one transaction with the step's outgoing
//! envelopes (`outbox`); the envelopes are released only after the commit (M1a §2.8). Replacing
//! `engine_state` deletes key material (the chain and message keys of the previous state), so
//! every commit records a key deletion and runs the store's checkpoint policy (M1a §2.7: at most
//! once per second; the next commit or `close` catches up).

use hp_crypto::XWingSecretKey;
use hp_store::sql::params;
use hp_store::{Store, StoreError};
use hp_wire::consts::ENVELOPE_LEN;
use rand_core::CryptoRng;

use crate::device::Device;

const TABLE: &str = "engine_state";
const COLUMN: &str = "blob_sealed";
const ROW: [u8; 1] = [1];

/// Commits the device's state and `out` in one transaction, then checkpoints per M1a §2.7.
/// Returns the size of the unsealed state.
pub fn commit(store: &mut Store, dev: &Device, out: &[[u8; ENVELOPE_LEN]], now_ms: u64, rng: &mut dyn CryptoRng) -> Result<usize, StoreError> {
    let blob = dev.save();
    let sealed = store.sealer().seal(rng, TABLE, COLUMN, &ROW, &blob)?;
    store.transaction(|tx, _| {
        tx.execute("INSERT OR REPLACE INTO engine_state (id, blob_sealed, saved_ms) VALUES (1, ?1, ?2)", params![sealed, now_ms as i64])?;
        for e in out {
            tx.execute("INSERT INTO outbox (envelope, created_ms) VALUES (?1, ?2)", params![&e[..], now_ms as i64])?;
        }
        Ok(())
    })?;
    store.note_key_deletion();
    store.maybe_checkpoint(now_ms)?;
    Ok(blob.len())
}

/// Takes every committed outgoing envelope, oldest first, and deletes them from the outbox.
pub fn release(store: &mut Store) -> Result<Vec<[u8; ENVELOPE_LEN]>, StoreError> {
    let rows: Vec<Vec<u8>> = {
        let mut st = store.conn().prepare("SELECT envelope FROM outbox ORDER BY out_id")?;
        st.query_map([], |r| r.get(0))?.collect::<Result<Vec<Vec<u8>>, _>>()?
    };
    store.transaction(|tx, _| Ok(tx.execute("DELETE FROM outbox", [])?))?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        out.push(<[u8; ENVELOPE_LEN]>::try_from(r.as_slice()).map_err(|_| StoreError::Corrupt("outbox envelope"))?);
    }
    Ok(out)
}

/// Loads the committed state, or `None` if nothing was committed yet.
pub fn load(store: &Store, dik: XWingSecretKey, spk_id: u32, spk: XWingSecretKey) -> Result<Option<Device>, StoreError> {
    let sealed: Option<Vec<u8>> = match store.conn().query_row("SELECT blob_sealed FROM engine_state WHERE id = 1", [], |r| r.get(0)) {
        Ok(v) => Some(v),
        Err(hp_store::sql::Error::QueryReturnedNoRows) => None,
        Err(e) => return Err(e.into()),
    };
    let Some(sealed) = sealed else { return Ok(None) };
    let blob = store.sealer().open(TABLE, COLUMN, &ROW, &sealed)?;
    Device::load(blob.expose_secret(), dik, spk_id, spk).map(Some).map_err(|_| StoreError::Corrupt("engine_state"))
}
