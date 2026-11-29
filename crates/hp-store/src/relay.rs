//! Relay store with hard quotas (HLD §13; M1a spec §3.3). Contents come in M2; this is the
//! bucket and quota mechanism.

use hp_wire::consts::RELAY_ITEM_OVERHEAD;
use rusqlite::{params, Connection, OptionalExtension};

use crate::error::StoreError;
use crate::Result;

/// What a bucket holds (M1a spec §3.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BucketKind {
    /// General hold per client at an anchor.
    Hold = 1,
    /// A reserved invite tag.
    InviteTag = 2,
    /// One mailbox owner.
    Mailbox = 3,
    /// Bundles carried for strangers (M2).
    Carried = 4,
}

/// What `put` does when a quota would be exceeded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PutPolicy {
    /// Refuse the new item.
    Reject,
    /// Delete the bucket's items with a lower `rank` (then older first) until the new item fits.
    EvictLowest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PutOutcome {
    Stored { evicted: u32 },
    Rejected,
    /// An item with this id is already in the bucket; nothing changed.
    Duplicate,
}

/// The relay store. Owns its connection (`relay.db`, `synchronous = NORMAL`).
pub struct RelayStore {
    pub(crate) conn: Connection,
}

fn charge(len: usize) -> i64 {
    len as i64 + RELAY_ITEM_OVERHEAD as i64
}

impl RelayStore {
    pub(crate) fn new(conn: Connection, cap: u64) -> Result<Self> {
        conn.execute("INSERT OR IGNORE INTO totals (id, used, cap) VALUES (1, 0, ?1)", [cap as i64])?;
        conn.execute("UPDATE totals SET cap = ?1 WHERE id = 1", [cap as i64])?;
        Ok(Self { conn })
    }

    /// The bucket for `(kind, owner)`, created with `quota` bytes if new. An existing bucket's
    /// quota is updated to `quota`.
    pub fn ensure_bucket(&mut self, kind: BucketKind, owner: &[u8], quota: u64) -> Result<i64> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO bucket (kind, owner, quota, used) VALUES (?1, ?2, ?3, 0) \
             ON CONFLICT (kind, owner) DO UPDATE SET quota = excluded.quota",
            params![kind as i64, owner, quota as i64],
        )?;
        let id: i64 = tx.query_row("SELECT bucket_id FROM bucket WHERE kind = ?1 AND owner = ?2", params![kind as i64, owner], |r| r.get(0))?;
        tx.commit()?;
        Ok(id)
    }

    /// Stores one item, charging `len + RELAY_ITEM_OVERHEAD` to the bucket and the total, in one
    /// transaction with any evictions.
    #[allow(clippy::too_many_arguments)]
    pub fn put(&mut self, bucket: i64, item_id: &[u8; 16], rank: i64, arrival_ms: u64, expires_ms: u64, bytes: &[u8], policy: PutPolicy) -> Result<PutOutcome> {
        let tx = self.conn.transaction()?;
        let exists: Option<i64> = tx
            .query_row("SELECT 1 FROM item WHERE bucket_id = ?1 AND item_id = ?2", params![bucket, &item_id[..]], |r| r.get(0))
            .optional()?;
        if exists.is_some() {
            return Ok(PutOutcome::Duplicate);
        }
        let (quota, mut used): (i64, i64) = tx.query_row("SELECT quota, used FROM bucket WHERE bucket_id = ?1", [bucket], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let (cap, mut total): (i64, i64) = tx.query_row("SELECT cap, used FROM totals WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let need = charge(bytes.len());
        if need > quota || need > cap {
            return Ok(PutOutcome::Rejected);
        }
        let mut evicted = 0u32;
        while used + need > quota || total + need > cap {
            if policy == PutPolicy::Reject {
                return Ok(PutOutcome::Rejected);
            }
            let victim: Option<(Vec<u8>, i64, i64)> = tx
                .query_row(
                    "SELECT item_id, rank, length(bytes) FROM item WHERE bucket_id = ?1 ORDER BY rank, arrival_ms LIMIT 1",
                    [bucket],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            match victim {
                Some((id, vrank, vlen)) if vrank < rank => {
                    tx.execute("DELETE FROM item WHERE bucket_id = ?1 AND item_id = ?2", params![bucket, id])?;
                    let c = vlen + RELAY_ITEM_OVERHEAD as i64;
                    used -= c;
                    total -= c;
                    evicted += 1;
                }
                // Nothing lower to evict (or the total cap is held by other buckets): the
                // transaction is dropped, so earlier deletions are rolled back.
                _ => return Ok(PutOutcome::Rejected),
            }
        }
        tx.execute(
            "INSERT INTO item (bucket_id, item_id, rank, arrival_ms, expires_ms, bytes) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![bucket, &item_id[..], rank, arrival_ms as i64, expires_ms as i64, bytes],
        )?;
        tx.execute("UPDATE bucket SET used = ?1 WHERE bucket_id = ?2", params![used + need, bucket])?;
        tx.execute("UPDATE totals SET used = ?1 WHERE id = 1", [total + need])?;
        tx.commit()?;
        self.debug_check(bucket);
        Ok(PutOutcome::Stored { evicted })
    }

    pub fn get(&self, bucket: i64, item_id: &[u8; 16]) -> Result<Option<Vec<u8>>> {
        Ok(self
            .conn
            .query_row("SELECT bytes FROM item WHERE bucket_id = ?1 AND item_id = ?2", params![bucket, &item_id[..]], |r| r.get(0))
            .optional()?)
    }

    /// Removes one item; returns whether it existed.
    pub fn remove(&mut self, bucket: i64, item_id: &[u8; 16]) -> Result<bool> {
        let tx = self.conn.transaction()?;
        let len: Option<i64> = tx
            .query_row("SELECT length(bytes) FROM item WHERE bucket_id = ?1 AND item_id = ?2", params![bucket, &item_id[..]], |r| r.get(0))
            .optional()?;
        let Some(len) = len else { return Ok(false) };
        tx.execute("DELETE FROM item WHERE bucket_id = ?1 AND item_id = ?2", params![bucket, &item_id[..]])?;
        let c = len + RELAY_ITEM_OVERHEAD as i64;
        tx.execute("UPDATE bucket SET used = used - ?1 WHERE bucket_id = ?2", params![c, bucket])?;
        tx.execute("UPDATE totals SET used = used - ?1 WHERE id = 1", [c])?;
        tx.commit()?;
        Ok(true)
    }

    /// Deletes every item whose `expires_ms` has passed; returns the count.
    pub fn expire(&mut self, now_ms: u64) -> Result<u32> {
        let tx = self.conn.transaction()?;
        let rows: Vec<(i64, i64)> = {
            let mut st = tx.prepare("SELECT bucket_id, length(bytes) FROM item WHERE expires_ms <= ?1")?;
            let it = st.query_map([now_ms as i64], |r| Ok((r.get(0)?, r.get(1)?)))?;
            it.collect::<core::result::Result<_, _>>()?
        };
        for (b, len) in &rows {
            let c = len + RELAY_ITEM_OVERHEAD as i64;
            tx.execute("UPDATE bucket SET used = used - ?1 WHERE bucket_id = ?2", params![c, b])?;
            tx.execute("UPDATE totals SET used = used - ?1 WHERE id = 1", [c])?;
        }
        tx.execute("DELETE FROM item WHERE expires_ms <= ?1", [now_ms as i64])?;
        tx.commit()?;
        Ok(rows.len() as u32)
    }

    /// Bytes charged to a bucket.
    pub fn used(&self, bucket: i64) -> Result<u64> {
        let u: i64 = self.conn.query_row("SELECT used FROM bucket WHERE bucket_id = ?1", [bucket], |r| r.get(0))?;
        Ok(u as u64)
    }

    /// Bytes charged in total, and the cap.
    pub fn totals(&self) -> Result<(u64, u64)> {
        let (u, c): (i64, i64) = self.conn.query_row("SELECT used, cap FROM totals WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok((u as u64, c as u64))
    }

    /// The invariant of M1a spec §3.3: `used` equals the charged sizes per bucket, `totals.used`
    /// their sum, and neither exceeds its limit.
    pub fn check_invariant(&self) -> Result<()> {
        let bad: i64 = self.conn.query_row(
            "SELECT count(*) FROM bucket b WHERE b.used != (SELECT coalesce(sum(length(bytes) + ?1), 0) FROM item i WHERE i.bucket_id = b.bucket_id) OR b.used > b.quota OR b.used < 0",
            [RELAY_ITEM_OVERHEAD as i64],
            |r| r.get(0),
        )?;
        if bad != 0 {
            return Err(StoreError::Quota("bucket accounting"));
        }
        let (used, cap): (i64, i64) = self.conn.query_row("SELECT used, cap FROM totals WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let sum: i64 = self.conn.query_row("SELECT coalesce(sum(used), 0) FROM bucket", [], |r| r.get(0))?;
        if used != sum || used > cap {
            return Err(StoreError::Quota("total accounting"));
        }
        Ok(())
    }

    /// Rebuilds the file so freed pages are returned to the file system.
    pub fn vacuum(&mut self) -> Result<()> {
        self.conn.execute_batch("VACUUM;")?;
        Ok(())
    }

    /// The invariant for one bucket and the totals, after every put in debug builds.
    fn debug_check(&self, bucket: i64) {
        #[cfg(debug_assertions)]
        {
            let ok = (|| -> Result<bool> {
                let (used, quota): (i64, i64) = self.conn.query_row("SELECT used, quota FROM bucket WHERE bucket_id = ?1", [bucket], |r| Ok((r.get(0)?, r.get(1)?)))?;
                let sum: i64 = self.conn.query_row(
                    "SELECT coalesce(sum(length(bytes) + ?1), 0) FROM item WHERE bucket_id = ?2",
                    params![RELAY_ITEM_OVERHEAD as i64, bucket],
                    |r| r.get(0),
                )?;
                let (total, cap): (i64, i64) = self.conn.query_row("SELECT used, cap FROM totals WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
                let all: i64 = self.conn.query_row("SELECT coalesce(sum(used), 0) FROM bucket", [], |r| r.get(0))?;
                Ok(used == sum && used <= quota && total == all && total <= cap)
            })();
            // An accounting bug is a programming error; surface it loudly in debug builds.
            debug_assert!(matches!(ok, Ok(true)), "relay invariant broken for bucket {bucket}");
        }
        #[cfg(not(debug_assertions))]
        let _ = bucket;
    }
}
