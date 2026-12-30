//! Relay store with hard quotas (HLD §13; M1a spec §3.3). Contents come in M2; this is the
//! bucket and quota mechanism.

use std::collections::BTreeMap;

use hp_wire::consts::{BACKUP_PIECES_MAX, BACKUP_PIECE_MAX, RELAY_ITEM_OVERHEAD};
use rusqlite::{params, Connection, OptionalExtension};

use crate::db;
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

/// The backup set a mailbox holds for an owner (M5a §6.1): the name of its post, the week whose
/// tags it is under, and how many pieces it has. Sets are ordered by (`week`, `post_ms`,
/// `device`); the greatest one is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct HeldSet {
    pub week: u32,
    pub post_ms: u64,
    /// The device that made the post.
    pub device: [u8; 16],
    pub count: u8,
}

/// The backup week of a time, as `hp_identity::backup::week_of` counts it.
fn week_of(now_ms: u64) -> u64 {
    (now_ms / 86_400_000 + 3) / 7
}

/// The owner's recovery bucket and the set in it at `now_ms`, if there is one. An expired set is
/// none.
fn held_in(c: &Connection, owner: &[u8], now_ms: u64) -> Result<Option<HeldSet>> {
    type Row = (Option<i64>, Option<Vec<u8>>, Option<i64>, i64);
    let r: Option<Row> = c
        .query_row(
            "SELECT b.post_ms, b.post_device, max(i.rank), count(*) FROM bucket b JOIN item i ON i.bucket_id = b.bucket_id \
             WHERE b.kind = ?1 AND b.owner = ?2 AND i.expires_ms > ?3 GROUP BY b.bucket_id",
            params![BucketKind::Recovery as i64, owner, now_ms as i64],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((Some(post), Some(dev), Some(week), count)) = r else { return Ok(None) };
    let bad = || StoreError::Corrupt("recovery bucket");
    Ok(Some(HeldSet {
        week: u32::try_from(week).map_err(|_| bad())?,
        post_ms: u64::try_from(post).map_err(|_| bad())?,
        device: dev.as_slice().try_into().map_err(|_| bad())?,
        count: u8::try_from(count).map_err(|_| bad())?,
    }))
}

/// A backup piece's item id: `week (4, BE) ‖ index (1) ‖ 11 zero bytes`, unique per owner bucket.
fn piece_id(week: u32, index: u8) -> [u8; 16] {
    let mut id = [0u8; 16];
    id[..4].copy_from_slice(&week.to_be_bytes());
    id[4] = index;
    id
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

/// SQLCipher 4's page (M1a §2.4).
const PAGE: u64 = 4096;

/// Free pages that go in one step of [`RelayStore::shrink`], at first and at most. Each step moves as
/// many pages at most, and needs so much room in the log.
const SHRINK_PAGES: (i64, i64) = (256, 4096);

/// Rows of `item` that one transaction of [`RelayStore::empty`] goes through: at least, at first and at
/// most. The first ones need some 2 MiB for the log, most of it for the indexes.
const EMPTY_ROWS: (usize, usize, usize) = (32, 512, 24 * 1024);

/// So many bundles lie on a page of `item`.
const ROWS_PER_PAGE: usize = 8;

/// The page cache meanwhile (KiB). It holds all that the largest of them changes: a page that is
/// thrown out of it goes to the log, also one that the file will not have any more.
const EMPTY_CACHE_KIB: i64 = 32 * 1024;

/// The relay store. Owns its connection (`relay.db`, `synchronous = NORMAL`).
pub struct RelayStore {
    pub(crate) conn: Connection,
}

fn charge(len: usize) -> i64 {
    len as i64 + RELAY_ITEM_OVERHEAD as i64
}

/// At most `pages` free pages go from the end of the file, 0: all; what lies there moves first.
fn cut(c: &Connection, pages: i64) -> Result<()> {
    let mut st = c.prepare(&format!("PRAGMA incremental_vacuum({pages})"))?;
    // each row that it returns is a page
    let mut rows = st.query([])?;
    while rows.next()?.is_some() {}
    Ok(())
}

fn write_low_cap(c: &Connection, low: Option<(u64, u64)>) -> Result<()> {
    let sql = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
    c.execute("UPDATE totals SET low_cap = ?1, low_ms = ?2 WHERE id = 1", params![low.map(|l| sql(l.0)), low.map(|l| sql(l.1))])?;
    Ok(())
}

impl RelayStore {
    pub(crate) fn new(conn: Connection, cap: u64) -> Result<Self> {
        conn.execute("INSERT OR IGNORE INTO totals (id, used, cap) VALUES (1, 0, ?1)", [cap as i64])?;
        conn.execute("UPDATE totals SET cap = ?1 WHERE id = 1", [cap as i64])?;
        if !db::can_shrink(&conn)? {
            // A file from before §2.9 is written anew, once. Without room for that it stays as it is,
            // and the next start tries again
            if let Err(e) = conn.execute_batch("PRAGMA auto_vacuum = INCREMENTAL; VACUUM;") {
                let e = StoreError::from(e);
                if !e.is_storage() {
                    return Err(e);
                }
            }
            let _ = db::checkpoint(&conn);
        }
        Ok(Self { conn })
    }

    /// The total cap now.
    pub fn cap(&self) -> Result<u64> {
        let c: i64 = self.conn.query_row("SELECT cap FROM totals WHERE id = 1", [], |r| r.get(0))?;
        Ok(c.max(0) as u64)
    }

    /// Sets the total cap. Nothing is deleted: a cap below what is stored only refuses new items.
    pub fn set_cap(&mut self, cap: u64) -> Result<()> {
        self.conn.execute("UPDATE totals SET cap = ?1 WHERE id = 1", [i64::try_from(cap).unwrap_or(i64::MAX)])?;
        Ok(())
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

    /// Bytes charged to the carried bundles, and the bytes of the file's free pages: what the
    /// strangers' part takes of the disk. No free pages in a file that can't give them back.
    pub fn strangers_part(&self) -> Result<(u64, u64)> {
        let carried = self.kind_used(BucketKind::Carried)?;
        let spare = if db::can_shrink(&self.conn)? { self.pragma("freelist_count")?.saturating_mul(PAGE) } else { 0 };
        Ok((carried, spare))
    }

    fn pragma(&self, name: &str) -> Result<u64> {
        let n: i64 = self.conn.query_row(&format!("PRAGMA {name}"), [], |r| r.get(0))?;
        Ok(n.max(0) as u64)
    }

    /// The lower cap of the carried bundles after a full disk and when it was set (M1a §2.9); `None`:
    /// the platform's holds.
    pub fn low_cap(&self) -> Result<Option<(u64, u64)>> {
        let (c, at): (Option<i64>, Option<i64>) = self.conn.query_row("SELECT low_cap, low_ms FROM totals WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(c.map(|c| (c.max(0) as u64, at.unwrap_or(0).max(0) as u64)))
    }

    pub fn set_low_cap(&mut self, low: Option<(u64, u64)>) -> Result<()> {
        write_low_cap(&self.conn, low)
    }

    /// The size of the file as SQLite has it, in bytes.
    pub fn file_len(&self) -> Result<u64> {
        Ok(self.pragma("page_count")? * PAGE)
    }

    /// As [`Self::apply`], for a full disk (M1a §2.9): `ops` removes most of what is carried, `low` is
    /// stored with it, and the file gives the room back as it goes. In parts, each a transaction and
    /// a checkpoint: a stop between two leaves a whole store. The `Remove`s come first, then the rest
    /// in one. An error leaves what was done; the same `ops` can be given again.
    ///
    /// One part deletes its rows and cuts the file, so that the log gets only the pages that the file
    /// still has afterwards. The rows that lie last in it go first: then few pages have to move. A
    /// part that finds no room is tried with fewer rows. `part` is called after each: whoever waits for
    /// this to end sees that it goes on.
    pub fn empty(&mut self, ops: &[RelayOp<'_>], low: (u64, u64), part: &dyn Fn()) -> Result<u32> {
        let rest: Vec<RelayOp<'_>> = ops.iter().filter(|op| !matches!(op, RelayOp::Remove { .. })).copied().collect();
        self.shrink(part);
        let cache: i64 = self.conn.query_row("PRAGMA cache_size", [], |r| r.get(0))?;
        self.conn.execute_batch(&format!("PRAGMA cache_size = -{EMPTY_CACHE_KIB};"))?;
        let r = self.rows_of(ops).and_then(|rows| {
            part();
            self.empty_rows(&rows, low, part)
        });
        self.conn.execute_batch(&format!("PRAGMA cache_size = {cache};"))?;
        r?;
        self.apply(&rest)
    }

    /// All items' rows in the order of the file, and whether `ops` removes them.
    #[doc(hidden)]
    pub fn rows_of(&self, ops: &[RelayOp<'_>]) -> Result<Vec<(i64, bool)>> {
        let mut gone: BTreeMap<i64, bool> = self.conn.prepare("SELECT rowid FROM item")?.query_map([], |r| Ok((r.get(0)?, false)))?.collect::<core::result::Result<_, _>>()?;
        let mut find = self.conn.prepare("SELECT rowid FROM item WHERE bucket_id = ?1 AND item_id = ?2")?;
        for op in ops {
            if let RelayOp::Remove { bucket, item_id } = op
                && let Some(row) = find.query_row(params![bucket, &item_id[..]], |r| r.get(0)).optional()?
            {
                gone.insert(row, true);
            }
        }
        Ok(gone.into_iter().collect())
    }

    fn empty_rows(&mut self, mut rows: &[(i64, bool)], low: (u64, u64), part: &dyn Fn()) -> Result<()> {
        let (least, mut n, most) = EMPTY_ROWS;
        loop {
            let (before, last) = rows.split_at(rows.len().saturating_sub(n));
            let r = self.empty_part(last, low);
            part();
            match r {
                Ok(()) => {
                    rows = before;
                    n = (2 * n).min(most);
                }
                Err(e) if e.is_full() && n > least => n /= 2,
                Err(e) => return Err(e),
            }
            if rows.is_empty() {
                return Ok(());
            }
        }
    }

    /// One transaction of [`Self::empty`], and its checkpoint. What stays of a part moves together, to
    /// new pages: SQLite joins two pages only once they are two thirds empty, so between the rows of
    /// a mailbox, say, those that go would leave no page free.
    #[doc(hidden)]
    pub fn empty_part(&mut self, rows: &[(i64, bool)], low: (u64, u64)) -> Result<()> {
        let going = rows.iter().filter(|r| r.1).count();
        let tx = self.conn.transaction()?;
        {
            // not `RETURNING`, which makes it ten times slower
            let mut find = tx.prepare("SELECT bucket_id, length(bytes) FROM item WHERE rowid = ?1")?;
            let mut del = tx.prepare("DELETE FROM item WHERE rowid = ?1")?;
            let mut gone: BTreeMap<i64, i64> = BTreeMap::new();
            for (row, _) in rows.iter().filter(|r| r.1) {
                let (bucket, len): (i64, i64) = find.query_row([row], |r| Ok((r.get(0)?, r.get(1)?)))?;
                del.execute([row])?;
                *gone.entry(bucket).or_default() += len + RELAY_ITEM_OVERHEAD as i64;
            }
            for (bucket, bytes) in gone {
                tx.execute("UPDATE bucket SET used = used - ?1 WHERE bucket_id = ?2", params![bytes, bucket])?;
                tx.execute("UPDATE totals SET used = used - ?1 WHERE id = 1", [bytes])?;
            }
            // not for less than a row of each page
            if going * ROWS_PER_PAGE >= rows.len() {
                let last: i64 = tx.query_row("SELECT coalesce(max(rowid), 0) FROM item", [], |r| r.get(0))?;
                let mut to_end = tx.prepare("UPDATE item SET rowid = ?1 WHERE rowid = ?2")?;
                for ((row, _), end) in rows.iter().filter(|r| !r.1).zip(last + 1..) {
                    to_end.execute([end, *row])?;
                }
            }
        }
        write_low_cap(&tx, Some(low))?;
        cut(&tx, 0)?;
        tx.commit()?;
        db::checkpoint(&self.conn)
    }

    /// Gives the file's free pages back to the disk, and returns how many bytes that were. In steps,
    /// each a transaction and a checkpoint that cuts the file: a stop between two leaves a whole
    /// store. One that fails (it needs a little room itself) ends it.
    pub fn shrink(&mut self, part: &dyn Fn()) -> u64 {
        let mut given = 0;
        let mut n = SHRINK_PAGES.0;
        while let Ok(Some(more)) = self.shrink_step(n) {
            part();
            given += more;
            n = (2 * n).min(SHRINK_PAGES.1);
        }
        given
    }

    /// One step of [`Self::shrink`]: at most `pages` go. `None`: there was none left.
    #[doc(hidden)]
    pub fn shrink_step(&mut self, pages: i64) -> Result<Option<u64>> {
        // what the last transactions wrote is in the log yet
        db::checkpoint(&self.conn)?;
        let before = self.pragma("page_count")?;
        if !db::can_shrink(&self.conn)? || self.pragma("freelist_count")? == 0 {
            return Ok(None);
        }
        cut(&self.conn, pages)?;
        db::checkpoint(&self.conn)?;
        let gone = before.saturating_sub(self.pragma("page_count")?);
        Ok((gone > 0).then_some(gone * PAGE))
    }

    /// Tests only: the disk is full (`on`), as far as this file sees it: it can't grow.
    #[cfg(feature = "insecure-plain-for-tests")]
    pub fn fill_for_test(&self, on: bool) -> Result<()> {
        let most = if on { self.pragma("page_count")? } else { u64::from(u32::MAX / 2) };
        Ok(self.conn.query_row(&format!("PRAGMA max_page_count = {most}"), [], |_| Ok(()))?)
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

    /// Stores one whole post of an owner's sealed backup (M5a §6.1) in the owner's recovery bucket
    /// (kind 5, its quota set to `quota`), piece `i` under its tag, until `expires_ms`, in place of
    /// the set held before. One transaction: a mailbox never holds a part of a post. Returns
    /// whether it was stored, and what is held now.
    ///
    /// Only a set greater than the held one is stored. Refused, and nothing changes: a week more
    /// than one ahead of this device's own (stored, it would keep every later post out), a
    /// `post_ms` of a later week than `week`, no piece or too many, a piece too large, and more
    /// than the quota or the total cap has room for. A held set that is itself more than one week
    /// ahead was stored under a clock that ran fast: any set replaces it. The bytes are opaque.
    #[allow(clippy::too_many_arguments)]
    pub fn store_set(&mut self, owner: &[u8], quota: u64, week: u32, post_ms: u64, device: &[u8; 16], pieces: &[([u8; 8], Vec<u8>)], now_ms: u64, expires_ms: u64) -> Result<(bool, Option<HeldSet>)> {
        let tx = self.conn.transaction()?;
        let held = held_in(&tx, owner, now_ms)?;
        let last = week_of(now_ms) + 1;
        let count = u8::try_from(pieces.len()).ok().filter(|n| (1..=BACKUP_PIECES_MAX).contains(&usize::from(*n)));
        let (Some(count), Ok(post)) = (count, i64::try_from(post_ms)) else { return Ok((false, held)) };
        let set = HeldSet { week, post_ms, device: *device, count };
        if u64::from(week) > last || week_of(post_ms) > u64::from(week) || pieces.iter().any(|(_, b)| b.is_empty() || b.len() > BACKUP_PIECE_MAX) {
            return Ok((false, held));
        }
        let name = |s: &HeldSet| (s.week, s.post_ms, s.device);
        if held.as_ref().is_some_and(|h| u64::from(h.week) <= last && name(h) >= name(&set)) {
            return Ok((false, held));
        }
        tx.execute(
            "INSERT INTO bucket (kind, owner, quota, used) VALUES (?1, ?2, ?3, 0) \
             ON CONFLICT (kind, owner) DO UPDATE SET quota = excluded.quota",
            params![BucketKind::Recovery as i64, owner, quota as i64],
        )?;
        let (bucket, room, freed): (i64, i64, i64) =
            tx.query_row("SELECT bucket_id, quota, used FROM bucket WHERE kind = ?1 AND owner = ?2", params![BucketKind::Recovery as i64, owner], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        let (cap, total): (i64, i64) = tx.query_row("SELECT cap, used FROM totals WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let need: i64 = pieces.iter().map(|(_, b)| charge(b.len())).sum();
        if need > room || total - freed + need > cap {
            // rolled back: also the bucket, if it is new
            return Ok((false, held));
        }
        tx.execute("DELETE FROM item WHERE bucket_id = ?1", [bucket])?;
        for (i, (tag, bytes)) in pieces.iter().enumerate() {
            tx.execute(
                "INSERT INTO item (bucket_id, item_id, rank, arrival_ms, expires_ms, bytes, tag) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![bucket, &piece_id(week, i as u8)[..], i64::from(week), now_ms as i64, expires_ms as i64, bytes, &tag[..]],
            )?;
        }
        tx.execute("UPDATE bucket SET used = ?1, post_ms = ?2, post_device = ?3 WHERE bucket_id = ?4", params![need, post, &device[..], bucket])?;
        tx.execute("UPDATE totals SET used = ?1 WHERE id = 1", [total - freed + need])?;
        tx.commit()?;
        self.debug_check(bucket);
        Ok((true, Some(set)))
    }

    /// The weekly retag of an unchanged backup (`MailboxBackupRetag`, M5a §6.1): moves the pieces
    /// of the post made at `post_ms` from `from_week` to `to_week`, piece `i` under `tags[i]`, and
    /// renews their hold to `expires_ms`. Only when exactly that post is held under `from_week`,
    /// with as many pieces as there are tags, and `to_week` is later, but not more than one ahead
    /// of this device's own; otherwise nothing changes. Which device retags does not matter.
    /// Returns what is held now. One transaction.
    #[allow(clippy::too_many_arguments)]
    pub fn retag_set(&mut self, owner: &[u8], post_ms: u64, from_week: u32, to_week: u32, tags: &[[u8; 8]], now_ms: u64, expires_ms: u64) -> Result<Option<HeldSet>> {
        let tx = self.conn.transaction()?;
        let held = held_in(&tx, owner, now_ms)?;
        let Some(h) = held.filter(|h| (h.post_ms, h.week, usize::from(h.count)) == (post_ms, from_week, tags.len())) else { return Ok(held) };
        if to_week <= from_week || u64::from(to_week) > week_of(now_ms) + 1 {
            return Ok(held);
        }
        let bucket: i64 = tx.query_row("SELECT bucket_id FROM bucket WHERE kind = ?1 AND owner = ?2", params![BucketKind::Recovery as i64, owner], |r| r.get(0))?;
        for (i, t) in tags.iter().enumerate() {
            let n = tx.execute(
                "UPDATE item SET item_id = ?1, rank = ?2, tag = ?3, expires_ms = ?4 WHERE bucket_id = ?5 AND item_id = ?6",
                params![&piece_id(to_week, i as u8)[..], i64::from(to_week), &t[..], expires_ms as i64, bucket, &piece_id(from_week, i as u8)[..]],
            )?;
            if n != 1 {
                return Err(StoreError::Corrupt("recovery bucket"));
            }
        }
        tx.commit()?;
        Ok(Some(HeldSet { week: to_week, ..h }))
    }

    /// The backup set held for `owner` at `now_ms`, or `None`.
    pub fn held_set(&self, owner: &[u8], now_ms: u64) -> Result<Option<HeldSet>> {
        held_in(&self.conn, owner, now_ms)
    }

    /// The backup piece filed under `tag` in any owner's recovery bucket and not expired at
    /// `now_ms` (a restorer's `FetchBundle` by tag, M5a §6.3), or `None`.
    pub fn piece_by_tag(&self, tag: &[u8; 8], now_ms: u64) -> Result<Option<Vec<u8>>> {
        Ok(self
            .conn
            .query_row(
                "SELECT i.bytes FROM bucket b JOIN item i ON i.bucket_id = b.bucket_id WHERE b.kind = ?1 AND i.tag = ?2 AND i.expires_ms > ?3 ORDER BY i.arrival_ms LIMIT 1",
                params![BucketKind::Recovery as i64, &tag[..], now_ms as i64],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Every piece filed under `tag` in a recovery bucket and not expired at `now_ms`, as its
    /// owner's number and its place in that owner's set, the newest owner first. Nobody checks
    /// whose tags an owner files under, so there may be several (M5a §6.3), and
    /// [`Self::piece_by_tag`] shows the oldest only.
    pub fn filed_under(&self, tag: &[u8; 8], now_ms: u64) -> Result<Vec<(i64, u8)>> {
        let mut st = self.conn.prepare_cached(
            "SELECT b.bucket_id, i.item_id FROM bucket b JOIN item i ON i.bucket_id = b.bucket_id WHERE b.kind = ?1 AND i.tag = ?2 AND i.expires_ms > ?3 ORDER BY b.bucket_id DESC, i.item_id",
        )?;
        let it = st.query_map(params![BucketKind::Recovery as i64, &tag[..], now_ms as i64], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))?;
        let mut v = Vec::new();
        for row in it {
            let (owner, id) = row?;
            v.push((owner, *id.get(4).ok_or(StoreError::Corrupt("recovery bucket"))?));
        }
        Ok(v)
    }

    /// One piece that [`Self::filed_under`] named for `tag`.
    pub fn filed_piece(&self, tag: &[u8; 8], (owner, index): (i64, u8), now_ms: u64) -> Result<Option<Vec<u8>>> {
        Ok(self
            .conn
            .query_row(
                "SELECT i.bytes FROM bucket b JOIN item i ON i.bucket_id = b.bucket_id WHERE b.kind = ?1 AND b.bucket_id = ?2 AND i.tag = ?3 AND i.expires_ms > ?4 AND substr(i.item_id, 5, 1) = ?5",
                params![BucketKind::Recovery as i64, owner, &tag[..], now_ms as i64, &[index][..]],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The tags of every backup piece held and not expired at `now_ms`, whoever the owner, and
    /// whether it is the first of its set (M5a §6.3: a restorer finds the holder by that one). What
    /// [`Self::piece_by_tag`] answers with a piece.
    pub fn recovery_tags(&self, now_ms: u64) -> Result<Vec<([u8; 8], bool)>> {
        let mut st = self.conn.prepare_cached("SELECT i.tag, i.item_id FROM item i CROSS JOIN bucket b ON b.bucket_id = i.bucket_id WHERE b.kind = ?1 AND i.tag IS NOT NULL AND i.expires_ms > ?2 ORDER BY i.tag")?;
        let it = st.query_map(params![BucketKind::Recovery as i64, now_ms as i64], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)))?;
        let mut v = Vec::new();
        for row in it {
            let (tag, id) = row?;
            let (Ok(tag), Some(index)) = (<[u8; 8]>::try_from(tag.as_slice()), id.get(4)) else { return Err(StoreError::Corrupt("recovery bucket")) };
            v.push((tag, *index == 0));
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

    /// The owners that have a bucket of `kind`, ascending.
    pub fn owners(&self, kind: BucketKind) -> Result<Vec<Vec<u8>>> {
        let mut st = self.conn.prepare("SELECT owner FROM bucket WHERE kind = ?1 ORDER BY owner")?;
        let it = st.query_map([kind as i64], |r| r.get(0))?;
        Ok(it.collect::<core::result::Result<_, _>>()?)
    }

    /// Deletes the bucket of `(kind, owner)` with every item it holds, and takes their bytes off
    /// the total (M5a §5.6: a blocked owner's mailbox bucket). Returns how many items went; a
    /// missing bucket changes nothing. One transaction.
    pub fn drop_bucket(&mut self, kind: BucketKind, owner: &[u8]) -> Result<u32> {
        let tx = self.conn.transaction()?;
        let row: Option<(i64, i64)> = tx
            .query_row("SELECT bucket_id, used FROM bucket WHERE kind = ?1 AND owner = ?2", params![kind as i64, owner], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let Some((bucket, used)) = row else { return Ok(0) };
        let n = tx.execute("DELETE FROM item WHERE bucket_id = ?1", [bucket])?;
        tx.execute("DELETE FROM bucket WHERE bucket_id = ?1", [bucket])?;
        tx.execute("UPDATE totals SET used = used - ?1 WHERE id = 1", [used])?;
        tx.commit()?;
        Ok(n as u32)
    }

    /// Deletes every bucket, every item and what is noted of the own bundles (M5a §3.4: this device
    /// left its account). The cap stays.
    pub fn clear(&mut self) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM own", [])?;
        tx.execute("DELETE FROM item", [])?;
        tx.execute("DELETE FROM bucket", [])?;
        tx.execute("UPDATE totals SET used = 0 WHERE id = 1", [])?;
        tx.commit()?;
        Ok(())
    }

    /// Bytes charged to all buckets of `kind` (M5a §5.4: the mailbox storage against its total
    /// cap).
    pub fn kind_used(&self, kind: BucketKind) -> Result<u64> {
        let u: i64 = self.conn.query_row("SELECT coalesce(sum(used), 0) FROM bucket WHERE kind = ?1", [kind as i64], |r| r.get(0))?;
        Ok(u.max(0) as u64)
    }

    /// Whether the bucket of `(kind, owner)` holds no item unexpired at `now_ms` (true for a
    /// missing bucket).
    pub fn bucket_empty(&self, kind: BucketKind, owner: &[u8], now_ms: u64) -> Result<bool> {
        let n: i64 = self.conn.query_row(
            "SELECT count(*) FROM item i JOIN bucket b ON b.bucket_id = i.bucket_id WHERE b.kind = ?1 AND b.owner = ?2 AND i.expires_ms > ?3",
            params![kind as i64, owner, now_ms as i64],
            |r| r.get(0),
        )?;
        Ok(n == 0)
    }

    /// Deletes every item whose `expires_ms` has passed; returns the count. No product code calls
    /// it: the router drops what it holds itself, and [`Self::expire_sets`] the backups.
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

    /// Deletes what is held of backups whose time is over (M5a §6.1: 90 days after their week), and says
    /// how many pieces. The items of the other buckets are the router's to drop, which counts them too.
    pub fn expire_sets(&mut self, now_ms: u64) -> Result<u32> {
        let rows: Vec<(i64, Vec<u8>)> = {
            let mut st = self.conn.prepare_cached("SELECT i.bucket_id, i.item_id FROM item i CROSS JOIN bucket b ON b.bucket_id = i.bucket_id WHERE b.kind = ?1 AND i.expires_ms <= ?2")?;
            let it = st.query_map(params![BucketKind::Recovery as i64, now_ms as i64], |r| Ok((r.get(0)?, r.get(1)?)))?;
            it.collect::<core::result::Result<_, _>>()?
        };
        let ids: Vec<(i64, [u8; 16])> = rows.iter().filter_map(|(b, id)| Some((*b, id.as_slice().try_into().ok()?))).collect();
        if ids.is_empty() {
            return Ok(0);
        }
        let ops: Vec<RelayOp<'_>> = ids.iter().map(|(bucket, item_id)| RelayOp::Remove { bucket: *bucket, item_id }).collect();
        self.apply(&ops)?;
        Ok(ids.len() as u32)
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

    /// Tests only: every deletion of a bucket fails, or works again.
    #[doc(hidden)]
    pub fn fail_drops_for_test(&mut self, fail: bool) -> Result<()> {
        self.conn.execute_batch(if fail { "CREATE TEMP TRIGGER no_drop BEFORE DELETE ON main.bucket BEGIN SELECT RAISE(ABORT, 'injected'); END" } else { "DROP TRIGGER no_drop" })?;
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

    /// A file from before M1a §2.9 can't give a page back: the next start writes it anew, once, with
    /// all that is in it, and from then on it gets smaller.
    #[test]
    fn an_older_file_is_written_anew_once_and_gets_smaller_then() {
        let path = std::env::temp_dir().join(format!("hp-store-older-{}.db", std::process::id()));
        let tidy = || ["", "-wal", "-shm"].map(|end| drop(std::fs::remove_file(format!("{}{end}", path.display()))));
        tidy();
        let key = hp_crypto::SecretBytes::from_array([3; 32]);
        let open = || {
            let mut c = db::open(&path, Some(&key), db::Sync::Normal, 2048).unwrap();
            crate::schema::migrate(&mut c, crate::schema::Db::Relay).unwrap();
            c
        };
        let old = open();
        old.execute_batch("PRAGMA auto_vacuum = NONE; VACUUM;").unwrap();
        assert!(!db::can_shrink(&old).unwrap());
        drop(old);
        let ids: Vec<[u8; 16]> = (0..8_000u64).map(|i| hp_crypto::hash(&i.to_be_bytes())[..16].try_into().unwrap()).collect();
        {
            // as an older version filled it
            let c = open();
            assert!(!db::can_shrink(&c).unwrap(), "opening alone changes no file that is there");
            c.execute("INSERT INTO totals (id, used, cap) VALUES (1, 0, ?1)", [64 << 20]).unwrap();
            let mut r = RelayStore { conn: c };
            let b = r.ensure_bucket(BucketKind::Carried, b"", 64 << 20).unwrap();
            let puts: Vec<_> = ids.iter().map(|id| RelayOp::Put { bucket: b, item_id: id, rank: 0, arrival_ms: 1, expires_ms: 9, bytes: &[7; 487] }).collect();
            assert_eq!(r.apply(&puts).unwrap(), 0);
        }
        let mut r = RelayStore::new(open(), 64 << 20).unwrap();
        assert!(db::can_shrink(&r.conn).unwrap());
        assert_eq!(r.items(BucketKind::Carried).unwrap().len(), ids.len());
        let (len, b) = (std::fs::metadata(&path).unwrap().len(), r.ensure_bucket(BucketKind::Carried, b"", 64 << 20).unwrap());
        let gone: Vec<_> = ids[1_000..].iter().map(|id| RelayOp::Remove { bucket: b, item_id: id }).collect();
        r.empty(&gone, (1, 1), &|| ()).unwrap();
        let after = std::fs::metadata(&path).unwrap().len();
        assert!(after < len / 4, "{len} B, then {after} B");
        assert_eq!(r.items(BucketKind::Carried).unwrap().len(), 1_000);
        r.check_invariant().unwrap();
        drop(r);
        tidy();
    }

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

#[cfg(test)]
mod set_tests {
    use super::*;

    const A: &[u8] = &[0xA; 32];
    const B: &[u8] = &[0xB; 32];
    const Q: u64 = 1 << 20;
    const D1: [u8; 16] = [1; 16];
    const D2: [u8; 16] = [2; 16];
    const DAY: u64 = 86_400_000;
    /// This device's own week, and a time in it.
    const W: u32 = 2_900;
    const NOW: u64 = at(W);
    const HOLD: u64 = 90 * DAY;

    /// A Wednesday of `week`.
    const fn at(week: u32) -> u64 {
        (week as u64 * 7 - 1) * DAY
    }

    fn store(cap: u64) -> RelayStore {
        let mut c = Connection::open_in_memory().unwrap();
        crate::schema::migrate(&mut c, crate::schema::Db::Relay).unwrap();
        RelayStore::new(c, cap).unwrap()
    }

    fn tag(owner: &[u8], week: u32, i: u8) -> [u8; 8] {
        let mut t = [0u8; 8];
        t[0] = owner[0];
        t[1..5].copy_from_slice(&week.to_be_bytes());
        t[5] = i;
        t
    }

    fn tags(owner: &[u8], week: u32, n: u8) -> Vec<[u8; 8]> {
        (0..n).map(|i| tag(owner, week, i)).collect()
    }

    fn pieces(owner: &[u8], week: u32, n: u8, b: u8) -> Vec<([u8; 8], Vec<u8>)> {
        tags(owner, week, n).into_iter().map(|t| (t, vec![b; 100])).collect()
    }

    fn set(week: u32, post_ms: u64, device: [u8; 16], count: u8) -> HeldSet {
        HeldSet { week, post_ms, device, count }
    }

    /// Stores `n` pieces of byte `b`; whether they were stored. What is held is checked against
    /// `held_set` and against the pieces found by their tags.
    fn put(r: &mut RelayStore, owner: &[u8], (week, post_ms, dev): (u32, u64, [u8; 16]), n: u8, b: u8) -> bool {
        let before = r.held_set(owner, NOW).unwrap();
        let (stored, held) = r.store_set(owner, Q, week, post_ms, &dev, &pieces(owner, week, n, b), NOW, NOW + HOLD).unwrap();
        assert_eq!(held, r.held_set(owner, NOW).unwrap());
        assert_eq!(held, if stored { Some(set(week, post_ms, dev, n)) } else { before });
        r.check_invariant().unwrap();
        stored
    }

    fn found(r: &RelayStore, owner: &[u8], week: u32, n: u8) -> Vec<Option<u8>> {
        tags(owner, week, n).iter().map(|t| r.piece_by_tag(t, NOW).unwrap().map(|b| b[0])).collect()
    }

    #[test]
    fn a_whole_set_is_held_and_found_by_its_tags() {
        let mut r = store(Q * 4);
        assert_eq!(r.held_set(A, NOW).unwrap(), None);
        assert!(put(&mut r, A, (W, NOW, D1), 3, 7));
        assert!(put(&mut r, B, (W, NOW - 5, D2), 1, 9));
        assert_eq!(found(&r, A, W, 4), vec![Some(7), Some(7), Some(7), None]);
        assert_eq!(found(&r, B, W, 1), vec![Some(9)]);
        // what the internet node serves and announces
        let mut want: Vec<([u8; 8], bool)> = tags(A, W, 3).iter().chain(&tags(B, W, 1)).map(|t| (*t, *t == tag(A, W, 0) || *t == tag(B, W, 0))).collect();
        want.sort_unstable();
        assert_eq!(r.recovery_tags(NOW).unwrap(), want);
        assert_eq!(r.recovery_tags(NOW + HOLD).unwrap(), vec![]);
        // expired: neither served nor held, and any set takes its place
        let end = NOW + HOLD;
        assert_eq!((r.piece_by_tag(&tag(A, W, 0), end).unwrap(), r.held_set(A, end).unwrap()), (None, None));
        assert!(r.held_set(A, end - 1).unwrap().is_some());
        let (stored, held) = r.store_set(A, Q, W - 3, at(W - 3), &D1, &pieces(A, W - 3, 1, 1), end, end + HOLD).unwrap();
        assert_eq!((stored, held), (true, Some(set(W - 3, at(W - 3), D1, 1))));
        // a mailbox-owner bucket's bundles are never served as pieces
        let m = r.ensure_bucket(BucketKind::Mailbox, A, Q).unwrap();
        r.put(m, &[1; 16], 0, NOW, NOW + HOLD, &[5; 50], PutPolicy::Reject).unwrap();
        r.conn.execute("UPDATE item SET tag = ?1 WHERE bucket_id = ?2", params![&tag(A, W, 9)[..], m]).unwrap();
        assert_eq!(r.piece_by_tag(&tag(A, W, 9), NOW).unwrap(), None);
        assert!(!r.recovery_tags(NOW).unwrap().iter().any(|(t, _)| *t == tag(A, W, 9)));
        r.check_invariant().unwrap();
    }

    /// A stranger's question and the list of tags are answered from the index: neither reads the
    /// pieces that lie before a row's tag.
    #[test]
    fn pieces_are_found_through_the_index() {
        let mut r = store(Q * 4);
        for o in 0..40u8 {
            put(&mut r, &[o; 32], (W, NOW, D1), 8, o);
        }
        let plan = |sql: &str| -> String {
            let mut st = r.conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            st.query_map(params![5i64, &[0u8; 8][..], 0i64], |x| x.get::<_, String>(3)).unwrap().map(|x| x.unwrap()).collect::<Vec<_>>().join("; ")
        };
        let one = plan("SELECT i.bytes FROM bucket b JOIN item i ON i.bucket_id = b.bucket_id WHERE b.kind = ?1 AND i.tag = ?2 AND i.expires_ms > ?3 ORDER BY i.arrival_ms LIMIT 1");
        let all = plan("SELECT i.tag, i.item_id FROM item i CROSS JOIN bucket b ON b.bucket_id = i.bucket_id WHERE b.kind = ?1 AND i.tag IS NOT NULL AND ?2 IS NOT NULL AND i.expires_ms > ?3 ORDER BY i.tag");
        assert!(one.contains("INDEX item_tag (tag=?"), "{one}");
        assert!(all.contains("COVERING INDEX item_tag"), "{all}");
    }

    /// The order is the week, then the time, then the device; an equal or lower one changes
    /// nothing, and what is held is the answer to both.
    #[test]
    fn only_a_greater_set_replaces_the_held_one_and_replaces_it_whole() {
        let mut r = store(Q * 4);
        assert!(put(&mut r, A, (W - 1, at(W - 1) + 9, D2), 4, 1));
        for lower in [(W - 1, at(W - 1) + 9, D2), (W - 1, at(W - 1) + 9, D1), (W - 1, at(W - 1) + 8, [9; 16]), (W - 2, at(W - 2) + DAY, [9; 16])] {
            assert!(!put(&mut r, A, lower, 5, 2), "{lower:?}");
            assert_eq!(found(&r, A, W - 1, 5), vec![Some(1), Some(1), Some(1), Some(1), None]);
        }
        // each part of the name alone; fewer pieces than before leave none of the old ones
        assert!(put(&mut r, A, (W - 1, at(W - 1) + 9, [3; 16]), 3, 3));
        assert_eq!(found(&r, A, W - 1, 4), vec![Some(3), Some(3), Some(3), None]);
        assert!(put(&mut r, A, (W - 1, at(W - 1) + 10, D1), 2, 4));
        assert_eq!(found(&r, A, W - 1, 3), vec![Some(4), Some(4), None]);
        // a later week wins with an earlier time (a post that reaches this mailbox late)
        assert!(put(&mut r, A, (W, at(W - 2), D1), 1, 5));
        assert_eq!((found(&r, A, W - 1, 2), found(&r, A, W, 2)), (vec![None, None], vec![Some(5), None]));
        // another owner is untouched by all of it
        assert!(put(&mut r, B, (W - 5, at(W - 5), D1), 1, 6));
        assert!(put(&mut r, A, (W + 1, NOW, D1), 1, 7));
        assert_eq!(found(&r, B, W - 5, 1), vec![Some(6)]);
    }

    /// A post dated far ahead would keep every later one out.
    #[test]
    fn a_set_from_a_clock_that_runs_fast_is_refused_and_one_held_is_replaced() {
        let mut r = store(Q * 4);
        assert!(!put(&mut r, A, (W + 2, NOW, D1), 1, 1));
        assert!(!put(&mut r, A, (W, at(W + 1), D1), 1, 1), "made in a later week than its tags are for");
        assert!(!put(&mut r, A, (W, u64::MAX, D1), 1, 1));
        assert!(!put(&mut r, A, (u32::MAX, NOW, D1), 1, 1));
        assert!(put(&mut r, A, (W + 1, at(W + 1), D1), 1, 1), "one ahead: another time zone's Monday");
        // this device's clock ran fast when it stored it, and is right now
        let fast = at(W + 50);
        let (stored, _) = r.store_set(B, Q, W + 50, fast, &D2, &pieces(B, W + 50, 2, 8), fast, fast + HOLD).unwrap();
        assert!(stored);
        assert!(put(&mut r, B, (W, NOW, D1), 1, 2));
        assert_eq!(found(&r, B, W, 2), vec![Some(2), None]);
    }

    #[test]
    fn a_set_that_does_not_fit_changes_nothing() {
        let one = 100 + RELAY_ITEM_OVERHEAD;
        let mut r = store(3 * one);
        let mut add = |quota: u64, owner: &[u8], post_ms: u64, p: Vec<([u8; 8], Vec<u8>)>| {
            let before = r.held_set(owner, NOW).unwrap();
            let (stored, held) = r.store_set(owner, quota, W, post_ms, &D1, &p, NOW, NOW + HOLD).unwrap();
            assert!(stored || held == before);
            r.check_invariant().unwrap();
            stored
        };
        assert!(!add(2 * one - 1, A, NOW, pieces(A, W, 2, 1)), "over the quota");
        assert!(add(2 * one, A, NOW, pieces(A, W, 2, 1)), "exactly the quota");
        assert!(!add(2 * one, A, NOW + 1, pieces(A, W, 3, 2)), "a newer one over the quota: the old one stays");
        assert!(add(2 * one, A, NOW + 1, pieces(A, W, 2, 2)), "its own bytes make room");
        assert!(!add(2 * one, B, NOW, pieces(B, W, 2, 3)), "over the total");
        assert!(add(2 * one, B, NOW, pieces(B, W, 1, 3)));
        // no piece, too many, an empty one, one too large
        let mut r = store(1 << 40);
        let mut add = |p: Vec<([u8; 8], Vec<u8>)>| r.store_set(A, 1 << 40, W, NOW, &D1, &p, NOW, NOW + HOLD).unwrap() == (false, None);
        let many = |n: usize, len: usize| -> Vec<([u8; 8], Vec<u8>)> { (0..n).map(|i| (tag(A, W, i as u8), vec![1; len])).collect() };
        assert!(add(vec![]) && add(many(BACKUP_PIECES_MAX + 1, 9)) && add(many(300, 9)) && add(many(2, 0)) && add(many(1, BACKUP_PIECE_MAX + 1)));
        assert!(!add(many(BACKUP_PIECES_MAX, BACKUP_PIECE_MAX)), "control: the largest post");
        assert_eq!(r.held_set(A, NOW).unwrap().unwrap().count as usize, BACKUP_PIECES_MAX);
    }

    #[test]
    fn a_retag_moves_only_the_post_it_names_and_renews_its_hold() {
        let mut r = store(Q * 4);
        let post = at(W - 1);
        assert!(put(&mut r, A, (W - 1, post, D1), 3, 7));
        let was = r.held_set(A, NOW).unwrap();
        let mut retag = |owner: &[u8], post_ms: u64, from: u32, to: u32, n: u8| r.retag_set(owner, post_ms, from, to, &tags(owner, to, n), NOW, NOW + 2 * HOLD).unwrap();
        // another post, another week, another count, no later week, a week too far, another owner
        for (p, from, to, n) in [(post + 1, W - 1, W, 3), (post - 1, W - 1, W, 3), (post, W - 2, W, 3), (post, W - 1, W, 2), (post, W - 1, W, 4), (post, W - 1, W, 0), (post, W - 1, W - 1, 3), (post, W - 1, W - 2, 3), (post, W - 1, W + 2, 3)] {
            assert_eq!(retag(A, p, from, to, n), was, "{p} {from} {to} {n}");
        }
        assert_eq!(retag(B, post, W - 1, W, 3), None);
        assert_eq!(retag(A, post, W - 1, W, 3), Some(set(W, post, D1, 3)), "moved: the post keeps its name");
        assert_eq!(retag(A, post, W - 1, W, 3), Some(set(W, post, D1, 3)), "told twice: what is held is the answer");
        assert_eq!((found(&r, A, W - 1, 3), found(&r, A, W, 3)), (vec![None; 3], vec![Some(7); 3]));
        assert!(r.piece_by_tag(&tag(A, W, 2), NOW + 2 * HOLD - 1).unwrap().is_some(), "held longer");
        // a newer post under the old week comes too late, one under the new week does not
        assert!(!put(&mut r, A, (W - 1, post + 5, D2), 1, 8));
        assert!(put(&mut r, A, (W, post + 5, D2), 1, 8));
        // an expired set is not moved
        let end = NOW + HOLD;
        assert_eq!(r.retag_set(A, post + 5, W, W + 1, &tags(A, W + 1, 1), end, end + HOLD).unwrap(), None);
        r.check_invariant().unwrap();
    }

    /// The owner's bucket is dropped with a block (M5a §5.6), and expiry leaves no set behind.
    #[test]
    fn a_dropped_or_expired_set_leaves_nothing() {
        let mut r = store(Q * 4);
        put(&mut r, A, (W, NOW, D1), 3, 1);
        put(&mut r, B, (W, NOW, D1), 2, 2);
        let m = r.ensure_bucket(BucketKind::Mailbox, A, Q).unwrap();
        r.put(m, &[1; 16], 0, NOW, NOW + HOLD, &[5; 50], PutPolicy::Reject).unwrap();
        assert_eq!(r.drop_bucket(BucketKind::Recovery, A).unwrap(), 3);
        assert_eq!((r.held_set(A, NOW).unwrap(), found(&r, A, W, 3)), (None, vec![None; 3]));
        assert_eq!(r.get(m, &[1; 16]).unwrap(), Some(vec![5; 50]), "the mailbox bucket is another kind");
        assert_eq!(found(&r, B, W, 2), vec![Some(2); 2]);
        assert_eq!(r.drop_bucket(BucketKind::Recovery, A).unwrap(), 0);
        r.check_invariant().unwrap();
        // a new post is taken, however old: nothing is held
        assert!(put(&mut r, A, (W - 9, at(W - 9), D1), 1, 1));
        assert_eq!(r.expire_sets(NOW + HOLD - 1).unwrap(), 0);
        let old = r.used(m).unwrap();
        assert_eq!(r.expire_sets(NOW + HOLD).unwrap(), 3);
        assert_eq!((r.recovery_tags(0).unwrap(), r.used(m).unwrap()), (vec![], old), "the mailbox is the router's");
        assert_eq!(r.expire(NOW + HOLD).unwrap(), 1);
        assert_eq!(r.held_set(B, NOW).unwrap(), None);
        r.check_invariant().unwrap();
    }

    /// M5a §5.6: blocking an owner deletes its mailbox bucket, with what it held, and the totals
    /// follow; another owner's bucket and an owner's recovery bucket stay.
    #[test]
    fn dropping_an_owners_bucket_deletes_its_items_and_frees_the_total() {
        let mut r = store(Q * 4);
        let a = r.ensure_bucket(BucketKind::Mailbox, A, Q).unwrap();
        let b = r.ensure_bucket(BucketKind::Mailbox, B, Q).unwrap();
        for i in 0..3u8 {
            r.put(a, &[i; 16], 0, 10, 1_000, &[i; 100], PutPolicy::Reject).unwrap();
        }
        r.put(b, &[9; 16], 0, 10, 1_000, &[9; 50], PutPolicy::Reject).unwrap();
        put(&mut r, A, (W, NOW, D1), 1, 1);
        let before = r.totals().unwrap().0;
        assert_eq!(r.kind_used(BucketKind::Mailbox).unwrap(), 3 * (100 + RELAY_ITEM_OVERHEAD) + 50 + RELAY_ITEM_OVERHEAD);
        assert_eq!(r.drop_bucket(BucketKind::Mailbox, A).unwrap(), 3);
        assert_eq!(r.totals().unwrap().0, before - 3 * (100 + RELAY_ITEM_OVERHEAD));
        assert_eq!(r.kind_used(BucketKind::Mailbox).unwrap(), 50 + RELAY_ITEM_OVERHEAD);
        assert_eq!(r.get(a, &[0; 16]).unwrap(), None);
        assert_eq!(r.get(b, &[9; 16]).unwrap(), Some(vec![9; 50]));
        assert_eq!(found(&r, A, W, 1), vec![Some(1)], "the recovery bucket is another kind");
        let n: i64 = r.conn.query_row("SELECT count(*) FROM bucket WHERE kind = ?1 AND owner = ?2", params![BucketKind::Mailbox as i64, A], |x| x.get(0)).unwrap();
        assert_eq!(n, 0, "the bucket row is gone too");
        // a missing bucket: nothing to drop
        assert_eq!(r.drop_bucket(BucketKind::Mailbox, A).unwrap(), 0);
        assert_eq!(r.kind_used(BucketKind::Hold).unwrap(), 0);
        r.check_invariant().unwrap();
    }

    /// M5a §6.3: a bad mailbox of the account files a set of its own at another one, and moves it to
    /// the account's tags of the week. Its set is the older one there, and both are found.
    #[test]
    fn another_owners_set_under_the_same_tags_does_not_hide_a_backup() {
        let mut r = store(Q * 4);
        assert!(put(&mut r, B, (W - 1, 5, [1; 16]), 3, 0xBB));
        assert!(put(&mut r, A, (W, at(W), [2; 16]), 2, 0xAA));
        let first = tag(A, W, 0);
        assert_eq!(r.filed_under(&first, NOW).unwrap().len(), 1);
        let under = [first, tag(A, W, 1), tag(A, W, 2)];
        assert_eq!(r.retag_set(B, 5, W - 1, W, &under, NOW, NOW + HOLD).unwrap().map(|h| h.week), Some(W));
        for (i, t) in (0u8..).zip(&under[..2]) {
            let filed = r.filed_under(t, NOW).unwrap();
            assert!(filed.len() == 2 && filed[0].0 > filed[1].0 && filed.iter().all(|f| f.1 == i), "the newest owner first");
            let bytes: Vec<u8> = filed.iter().map(|f| r.filed_piece(t, *f, NOW).unwrap().unwrap()[0]).collect();
            assert_eq!(bytes, [0xAA, 0xBB]);
        }
        let last = r.filed_under(&under[2], NOW).unwrap();
        assert_eq!(last.len(), 1);
        assert_eq!(r.filed_piece(&first, last[0], NOW).unwrap(), None, "another piece's tag");
        assert_eq!(r.filed_piece(&under[2], last[0], NOW).unwrap().unwrap()[0], 0xBB);
        // expired, gone, and nobody's
        assert!(r.filed_under(&first, NOW + HOLD).unwrap().is_empty());
        assert_eq!(r.filed_piece(&under[2], last[0], NOW + HOLD).unwrap(), None);
        assert!(r.filed_under(&[0; 8], NOW).unwrap().is_empty());
    }

    /// M5a §5.6: whether an owner's mailbox bucket holds anything unexpired (a released duty is
    /// forgotten once it holds nothing).
    #[test]
    fn an_owners_bucket_is_empty_once_its_items_expire() {
        let mut r = store(Q * 4);
        assert!(r.bucket_empty(BucketKind::Mailbox, A, 0).unwrap(), "no bucket");
        let a = r.ensure_bucket(BucketKind::Mailbox, A, Q).unwrap();
        assert!(r.bucket_empty(BucketKind::Mailbox, A, 0).unwrap());
        r.put(a, &[1; 16], 0, 10, 1_000, &[1; 100], PutPolicy::Reject).unwrap();
        assert!(!r.bucket_empty(BucketKind::Mailbox, A, 999).unwrap());
        assert!(r.bucket_empty(BucketKind::Mailbox, A, 1_000).unwrap(), "expired at its expiry");
    }

    /// M5a §3.4: a leave deletes every bucket, of every kind, what is noted of the own bundles, and
    /// the total; the cap and
    /// the invariant stand, and the store still takes items.
    #[test]
    fn clear_deletes_every_bucket() {
        let mut r = store(100_000);
        for (kind, owner) in [(BucketKind::Mailbox, A), (BucketKind::Carried, &b""[..]), (BucketKind::Hold, &[7; 8][..])] {
            let b = r.ensure_bucket(kind, owner, 10_000).unwrap();
            assert!(matches!(r.put(b, &[1; 16], 0, 1, 2, &[9; 50], PutPolicy::Reject).unwrap(), PutOutcome::Stored { .. }));
        }
        assert!(put(&mut r, A, (W, NOW, D1), 3, 0), "a backup kept for an owner");
        r.apply(&[RelayOp::PutOwn(OwnRow { item_id: [1; 16], written_ms: 1, given_ms: 5, copies: 1, handed_on: false, place: 0 })]).unwrap();
        r.clear().unwrap();
        let rows: i64 = r.conn.query_row("SELECT (SELECT count(*) FROM item) + (SELECT count(*) FROM bucket) + (SELECT count(*) FROM own)", [], |x| x.get(0)).unwrap();
        assert_eq!((rows, r.totals().unwrap()), (0, (0, 100_000)));
        r.check_invariant().unwrap();
        r.clear().unwrap();
        let b = r.ensure_bucket(BucketKind::Carried, b"", 10_000).unwrap();
        assert!(matches!(r.put(b, &[1; 16], 0, 1, 2, &[9; 50], PutPolicy::Reject).unwrap(), PutOutcome::Stored { .. }));
        r.check_invariant().unwrap();
    }

    /// A cap set later: a larger one lets more in, one below what is stored deletes nothing and
    /// only refuses.
    #[test]
    fn a_cap_set_later_deletes_nothing() {
        let mut r = store(1000);
        let b = r.ensure_bucket(BucketKind::Mailbox, A, 1 << 20).unwrap();
        let put = |r: &mut RelayStore, i: u8| r.apply(&[RelayOp::Put { bucket: b, item_id: &[i; 16], rank: 0, arrival_ms: 1, expires_ms: 9, bytes: &[0; 436] }]).unwrap();
        assert_eq!((put(&mut r, 1), put(&mut r, 2), put(&mut r, 3)), (0, 0, 1), "two of 500 B fit");
        r.set_cap(1500).unwrap();
        assert_eq!((put(&mut r, 3), put(&mut r, 4)), (0, 1));
        r.set_cap(100).unwrap();
        assert_eq!((r.cap().unwrap(), r.kind_used(BucketKind::Mailbox).unwrap()), (100, 1500));
        assert_eq!(put(&mut r, 4), 1);
        r.set_cap(1500).unwrap();
        r.check_invariant().unwrap();
    }
}
