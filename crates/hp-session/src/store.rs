//! Committing the session layer to `hp-store` (M1 persistence; M1-review D8, D9, D10). Feature
//! `store`.
//!
//! - **Rows** (D9): graph messages go to `conversation`, `message` and `message_parent`;
//!   `seen_envelope` entries to `seen_envelope`. They are written from [`Device::take_rows`], so a
//!   commit writes only what changed.
//! - **Blob**: the bounded rest (sessions with their skipped keys, held envelopes, fragments,
//!   chunks, pointers, the blocklist) is one sealed `engine_state` row, rewritten per commit.
//! - Both, and the step's outgoing envelopes (`outbox`), are one transaction; envelopes are released
//!   only after the commit (M1a §2.8).
//! - **Checkpoint** (D8, D10): replacing `engine_state` deletes key material, so every commit
//!   records a key deletion and runs the store's checkpoint policy (M1a §2.7, at most once per
//!   second). A deletion held back by that limit is checkpointed by the next [`tick`] at least
//!   1 s later; [`background`] and `Store::close` checkpoint at once.

use hp_crypto::{hash, XWingSecretKey};
use hp_store::sql::params;
use hp_store::{Store, StoreError};
use hp_wire::consts::ENVELOPE_LEN;
use hp_wire::session::ContentObject;
use rand_core::CryptoRng;

use crate::device::{Device, RowChange};
use crate::graph::Node;

const TABLE: &str = "engine_state";
const COLUMN: &str = "blob_sealed";
const ROW: [u8; 1] = [1];
/// `message.state` for a message held in the graph (M1; the delivery states come with `hp-node`).
const STATE_IN_GRAPH: i64 = 1;

/// `conv_id` of the one-to-one conversation with `peer`: `BLAKE3(peer)[0..16]` (local only).
pub fn conv_id(peer: &[u8; 32]) -> [u8; 16] {
    let h = hash(peer);
    let mut c = [0u8; 16];
    c.copy_from_slice(&h[..16]);
    c
}

/// Commits the device's state, its row changes and `out` in one transaction, then checkpoints
/// per M1a §2.7. Returns the size of the unsealed `engine_state`. On an error the device must be
/// reloaded from the store (its row changes were taken).
pub fn commit(store: &mut Store, dev: &mut Device, out: &[[u8; ENVELOPE_LEN]], now_ms: u64, rng: &mut dyn CryptoRng) -> Result<usize, StoreError> {
    let blob = dev.save();
    let rows = dev.take_rows();
    let sealed = store.sealer().seal(rng, TABLE, COLUMN, &ROW, &blob)?;
    store.transaction(|tx, _| {
        tx.execute("INSERT OR REPLACE INTO engine_state (id, blob_sealed, saved_ms) VALUES (1, ?1, ?2)", params![sealed, now_ms as i64])?;
        for r in &rows {
            match r {
                RowChange::Message { conv, id, node } => {
                    let cid = conv_id(conv);
                    tx.execute("INSERT OR IGNORE INTO conversation (conv_id, kind, peer_account_id) VALUES (?1, 1, ?2)", params![&cid[..], &conv[..]])?;
                    let ctype = node.content.get(1).copied().unwrap_or(0);
                    let n = tx.execute(
                        "INSERT OR IGNORE INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                        params![&cid[..], &id[..], &node.sender_account[..], &node.sender_device[..], node.sent_ms as i64, now_ms as i64, i64::from(ctype), &node.content, STATE_IN_GRAPH],
                    )?;
                    if n > 0 {
                        for p in &node.parents {
                            tx.execute("INSERT OR IGNORE INTO message_parent (conv_id, message_id, parent_id) VALUES (?1, ?2, ?3)", params![&cid[..], &id[..], &p[..]])?;
                        }
                    }
                }
                RowChange::Seen { hash, at_ms } => {
                    tx.execute("INSERT OR IGNORE INTO seen_envelope (hash, seen_ms) VALUES (?1, ?2)", params![&hash[..], *at_ms as i64])?;
                }
                RowChange::SeenGone { hash } => {
                    tx.execute("DELETE FROM seen_envelope WHERE hash = ?1", params![&hash[..]])?;
                }
            }
        }
        for e in out {
            tx.execute("INSERT INTO outbox (envelope, created_ms) VALUES (?1, ?2)", params![&e[..], now_ms as i64])?;
        }
        Ok(())
    })?;
    store.note_key_deletion();
    store.maybe_checkpoint(now_ms)?;
    Ok(blob.len())
}

/// The driver's tick (D10): runs `Device::tick`, commits what it purged, and so also runs a
/// checkpoint that the 1 s limit held back, now that at least 1 s has passed.
pub fn tick(store: &mut Store, dev: &mut Device, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<(), StoreError> {
    dev.tick(now_ms);
    commit(store, dev, &[], now_ms, rng)?;
    Ok(())
}

/// The app goes to the background (D10): checkpoint at once, whatever the limit.
pub fn background(store: &mut Store, now_ms: u64) -> Result<(), StoreError> {
    store.checkpoint(now_ms)
}

/// Takes every committed outgoing envelope, oldest first, and deletes them from the outbox.
pub fn release(store: &mut Store) -> Result<Vec<[u8; ENVELOPE_LEN]>, StoreError> {
    let rows: Vec<Vec<u8>> = {
        let mut st = store.conn().prepare("SELECT envelope FROM outbox ORDER BY out_id")?;
        st.query_map([], |r| r.get(0))?.collect::<Result<Vec<Vec<u8>>, _>>()?
    };
    if rows.is_empty() {
        // nothing to release: no transaction, so no extra commit on the receive path
        return Ok(Vec::new());
    }
    store.transaction(|tx, _| Ok(tx.execute("DELETE FROM outbox", [])?))?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        out.push(<[u8; ENVELOPE_LEN]>::try_from(r.as_slice()).map_err(|_| StoreError::Corrupt("outbox envelope"))?);
    }
    Ok(out)
}

fn arr<const N: usize>(v: &[u8], what: &'static str) -> Result<[u8; N], StoreError> {
    <[u8; N]>::try_from(v).map_err(|_| StoreError::Corrupt(what))
}

/// Loads the committed state with its rows, or `None` if nothing was committed yet.
pub fn load(store: &Store, dik: XWingSecretKey, spk_id: u32, spk: XWingSecretKey) -> Result<Option<Device>, StoreError> {
    let sealed: Vec<u8> = match store.conn().query_row("SELECT blob_sealed FROM engine_state WHERE id = 1", [], |r| r.get(0)) {
        Ok(v) => v,
        Err(hp_store::sql::Error::QueryReturnedNoRows) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let blob = store.sealer().open(TABLE, COLUMN, &ROW, &sealed)?;
    let mut d = Device::load(blob.expose_secret(), dik, spk_id, spk).map_err(|_| StoreError::Corrupt("engine_state"))?;
    {
        let mut st = store.conn().prepare("SELECT hash, seen_ms FROM seen_envelope")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?)))?;
        for row in rows {
            let (h, at) = row?;
            d.restore_seen(arr::<16>(&h, "seen_envelope hash")?, at as u64);
        }
    }
    {
        let mut st = store.conn().prepare(
            "SELECT c.peer_account_id, m.message_id, m.sender_account_id, m.sender_device_id, m.body FROM message m JOIN conversation c ON c.conv_id = m.conv_id",
        )?;
        let rows = st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, Vec<u8>>(2)?, r.get::<_, Vec<u8>>(3)?, r.get::<_, Vec<u8>>(4)?)))?;
        for row in rows {
            let (peer, id, sa, sd, body) = row?;
            let obj = ContentObject::decode(&body).map_err(|_| StoreError::Corrupt("message body"))?;
            let node = Node { sent_ms: obj.sent_ms, parents: obj.parents, sender_account: arr(&sa, "sender_account_id")?, sender_device: arr(&sd, "sender_device_id")?, content: body };
            d.restore_message(arr(&peer, "peer_account_id")?, arr(&id, "message_id")?, node);
        }
    }
    Ok(Some(d))
}
