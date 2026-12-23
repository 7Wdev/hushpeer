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
    /// A recovery backup held for one owner (M5a spec §6.1, §7.7; relay migration 2).
    Recovery = 5,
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

/// A stored item: (bucket owner, item id, bytes).
pub type RelayItem = (Vec<u8>, [u8; 16], Vec<u8>);

/// A carried bundle: (when it was written, item id, bytes).
pub type CarriedItem = (u64, [u8; 16], Vec<u8>);

/// One change of [`RelayStore::apply`].
#[derive(Clone, Copy, Debug)]
pub enum RelayOp<'a> {
    Put { bucket: i64, item_id: &'a [u8; 16], rank: i64, arrival_ms: u64, expires_ms: u64, bytes: &'a [u8] },
    Remove { bucket: i64, item_id: &'a [u8; 16] },
    PutOwn(OwnRow),
    RemoveOwn { item_id: &'a [u8; 16] },
}

/// What is kept of an own bundle that a stranger had (relay migration 2, table `own`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwnRow {
    pub item_id: [u8; 16],
    pub written_ms: u64,
    pub given_ms: u64,
    pub copies: u8,
    pub handed_on: bool,
    /// 0 held, 1 for its recipient alone, 2 dropped by a full store.
    pub place: u8,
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

    /// Applies a batch of changes in ONE transaction (M3 spec §5.2: one relay transaction per
    /// engine iteration). A put over quota is skipped (counted in the result; the router enforces
    /// the quotas, this is the hard backstop); a put of an existing id and a remove of a missing
    /// one change nothing.
    pub fn apply(&mut self, ops: &[RelayOp<'_>]) -> Result<u32> {
        let tx = self.conn.transaction()?;
        let mut rejected = 0;
        for op in ops {
            match *op {
                RelayOp::Put { bucket, item_id, rank, arrival_ms, expires_ms, bytes } => {
                    let exists: Option<i64> = tx
                        .query_row("SELECT 1 FROM item WHERE bucket_id = ?1 AND item_id = ?2", params![bucket, &item_id[..]], |r| r.get(0))
                        .optional()?;
                    if exists.is_some() {
                        continue;
                    }
                    let (quota, used): (i64, i64) = tx.query_row("SELECT quota, used FROM bucket WHERE bucket_id = ?1", [bucket], |r| Ok((r.get(0)?, r.get(1)?)))?;
                    let (cap, total): (i64, i64) = tx.query_row("SELECT cap, used FROM totals WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
                    let need = charge(bytes.len());
                    if used + need > quota || total + need > cap {
                        rejected += 1;
                        continue;
                    }
                    tx.execute(
                        "INSERT INTO item (bucket_id, item_id, rank, arrival_ms, expires_ms, bytes) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![bucket, &item_id[..], rank, arrival_ms as i64, expires_ms as i64, bytes],
                    )?;
                    tx.execute("UPDATE bucket SET used = used + ?1 WHERE bucket_id = ?2", params![need, bucket])?;
                    tx.execute("UPDATE totals SET used = used + ?1 WHERE id = 1", [need])?;
                }
                RelayOp::Remove { bucket, item_id } => {
                    let len: Option<i64> = tx
                        .query_row("SELECT length(bytes) FROM item WHERE bucket_id = ?1 AND item_id = ?2", params![bucket, &item_id[..]], |r| r.get(0))
                        .optional()?;
                    let Some(len) = len else { continue };
                    tx.execute("DELETE FROM item WHERE bucket_id = ?1 AND item_id = ?2", params![bucket, &item_id[..]])?;
                    let c = len + RELAY_ITEM_OVERHEAD as i64;
                    tx.execute("UPDATE bucket SET used = used - ?1 WHERE bucket_id = ?2", params![c, bucket])?;
                    tx.execute("UPDATE totals SET used = used - ?1 WHERE id = 1", [c])?;
                }
                RelayOp::PutOwn(r) => {
                    tx.execute(
                        "INSERT OR REPLACE INTO own (item_id, written_ms, given_ms, copies, handed_on, place) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![&r.item_id[..], r.written_ms as i64, r.given_ms as i64, r.copies, r.handed_on, r.place],
                    )?;
                }
                RelayOp::RemoveOwn { item_id } => {
                    tx.execute("DELETE FROM own WHERE item_id = ?1", [&item_id[..]])?;
                }
            }
        }
        tx.commit()?;
        Ok(rejected)
    }

    /// Tests only: every write fails while `on`, as with a full disk.
    #[cfg(feature = "insecure-plain-for-tests")]
    pub fn fail_writes_for_test(&self, on: bool) -> Result<()> {
        Ok(self.conn.pragma_update(None, "query_only", on)?)
    }

    /// The rows of `own`, oldest first (restore).
    pub fn own_rows(&self) -> Result<Vec<OwnRow>> {
        let mut st = self.conn.prepare("SELECT item_id, written_ms, given_ms, copies, handed_on, place FROM own ORDER BY written_ms, item_id")?;
        let it = st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?;
        let mut v = Vec::new();
        for row in it {
            let (id, written_ms, given_ms, copies, handed_on, place) = row?;
            let Ok(item_id) = <[u8; 16]>::try_from(id.as_slice()) else { return Err(StoreError::Corrupt("own bundle id")) };
            v.push(OwnRow { item_id, written_ms: written_ms as u64, given_ms: given_ms as u64, copies, handed_on, place });
        }
        Ok(v)
    }

    /// The carried bundles with the time each was written, oldest first (restore).
    pub fn carried(&self) -> Result<Vec<CarriedItem>> {
        let mut st = self.conn.prepare("SELECT i.arrival_ms, i.item_id, i.bytes FROM item i JOIN bucket b ON b.bucket_id = i.bucket_id WHERE b.kind = ?1 ORDER BY i.arrival_ms, i.item_id")?;
        let it = st.query_map([BucketKind::Carried as i64], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?, r.get(2)?)))?;
        let mut v = Vec::new();
        for row in it {
            let (at, id, b) = row?;
            let Ok(id) = <[u8; 16]>::try_from(id.as_slice()) else { return Err(StoreError::Corrupt("relay item id")) };
            v.push((at as u64, id, b));
        }
        Ok(v)
    }

    /// Every item of the buckets of `kind`, oldest first (restore).
    pub fn items(&self, kind: BucketKind) -> Result<Vec<RelayItem>> {
        let mut st = self.conn.prepare(
            "SELECT b.owner, i.item_id, i.bytes FROM item i JOIN bucket b ON b.bucket_id = i.bucket_id WHERE b.kind = ?1 ORDER BY i.arrival_ms, i.item_id",
        )?;
        let it = st.query_map([kind as i64], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, Vec<u8>>(2)?)))?;
        let mut v = Vec::new();
        for row in it {
            let (o, id, b) = row?;
            let Ok(id) = <[u8; 16]>::try_from(id.as_slice()) else { return Err(StoreError::Corrupt("relay item id")) };
            v.push((o, id, b));
        }
        Ok(v)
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

#[cfg(test)]
mod apply_tests {
    use super::*;

    #[test]
    fn apply_is_one_transaction_with_quotas() {
        let conn = Connection::open_in_memory().unwrap();
        let mut c = conn;
        crate::schema::migrate(&mut c, crate::schema::Db::Relay).unwrap();
        let mut r = RelayStore::new(c, 10_000).unwrap();
        let b = r.ensure_bucket(BucketKind::Carried, b"", 3 * (480 + RELAY_ITEM_OVERHEAD)).unwrap();
        let ids: Vec<[u8; 16]> = (0..4u8).map(|i| [i; 16]).collect();
        let blob = [7u8; 480];
        let ops: Vec<RelayOp<'_>> = ids.iter().map(|id| RelayOp::Put { bucket: b, item_id: id, rank: 0, arrival_ms: 1, expires_ms: 9, bytes: &blob }).collect();
        // the fourth is over quota: skipped
        assert_eq!(r.apply(&ops).unwrap(), 1);
        assert_eq!(r.items(BucketKind::Carried).unwrap().len(), 3);
        r.check_invariant().unwrap();
        // a repeated put changes nothing; a remove frees its charge
        assert_eq!(r.apply(&[ops[0], RelayOp::Remove { bucket: b, item_id: &ids[1] }, RelayOp::Remove { bucket: b, item_id: &ids[3] }]).unwrap(), 0);
        let left: Vec<[u8; 16]> = r.items(BucketKind::Carried).unwrap().into_iter().map(|x| x.1).collect();
        assert_eq!(left, vec![ids[0], ids[2]]);
        r.check_invariant().unwrap();
        // an own bundle's row (M5a): no quota, the newest wins, oldest first
        let own = |k: u8, written_ms| OwnRow { item_id: [k; 16], written_ms, given_ms: 5, copies: k, handed_on: k == 1, place: k };
        let put = |k, at| RelayOp::PutOwn(own(k, at));
        r.apply(&[put(1, 9), put(2, 8), put(0, 7), put(2, 10)]).unwrap();
        assert_eq!(r.own_rows().unwrap(), vec![own(0, 7), own(1, 9), own(2, 10)]);
        r.apply(&[RelayOp::RemoveOwn { item_id: &[1; 16] }, RelayOp::RemoveOwn { item_id: &[8; 16] }]).unwrap();
        assert_eq!(r.own_rows().unwrap(), vec![own(0, 7), own(2, 10)]);
        assert_eq!(r.carried().unwrap(), vec![(1, ids[0], blob.to_vec()), (1, ids[2], blob.to_vec())]);
        r.check_invariant().unwrap();
    }
}
