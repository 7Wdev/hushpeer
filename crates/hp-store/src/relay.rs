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

/// What [`RelayStore::store_piece`] did with one backup piece (M5a §6.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PieceOutcome {
    /// Stored; `dropped` pieces of the owner went with it: every piece of an older week, and the
    /// same piece of the same week stored before (a new full post replaces the old one).
    Stored { dropped: u32 },
    /// The owner's held pieces are of a later week: a piece of an older post is ignored.
    Stale,
    /// Over the owner's recovery quota or the total cap: nothing changed.
    Rejected,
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

    /// Files one piece of an owner's sealed backup (M5a §6.1) in the owner's recovery bucket
    /// (kind 5, created with `quota` bytes if new; an existing bucket's quota is set to `quota`),
    /// under `tag` (`piece_tag(week, index)`), until `expires_ms`. The bucket keeps the newest
    /// week's pieces only: a piece of a later week drops every held piece of older weeks, one of
    /// the held week replaces the same piece (a new full post), and one of an older week is
    /// [`PieceOutcome::Stale`]. Pieces of an earlier post of the same week with an index at or
    /// past the new post's count stay until their expiry; the restorer reads the count from
    /// piece 0 and never asks for them. The bytes are opaque here. One transaction.
    #[allow(clippy::too_many_arguments)]
    pub fn store_piece(&mut self, owner: &[u8], quota: u64, week: u32, index: u8, tag: &[u8; 8], bytes: &[u8], now_ms: u64, expires_ms: u64) -> Result<PieceOutcome> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO bucket (kind, owner, quota, used) VALUES (?1, ?2, ?3, 0) \
             ON CONFLICT (kind, owner) DO UPDATE SET quota = excluded.quota",
            params![BucketKind::Recovery as i64, owner, quota as i64],
        )?;
        let bucket: i64 = tx.query_row("SELECT bucket_id FROM bucket WHERE kind = ?1 AND owner = ?2", params![BucketKind::Recovery as i64, owner], |r| r.get(0))?;
        let newest: Option<i64> = tx.query_row("SELECT max(rank) FROM item WHERE bucket_id = ?1", [bucket], |r| r.get(0))?;
        if newest.is_some_and(|w| w > i64::from(week)) {
            return Ok(PieceOutcome::Stale);
        }
        let id = piece_id(week, index);
        // every piece of an older week, and this piece of this week stored before
        let (n, freed): (i64, i64) = tx.query_row(
            "SELECT count(*), coalesce(sum(length(bytes) + ?1), 0) FROM item WHERE bucket_id = ?2 AND (rank < ?3 OR item_id = ?4)",
            params![RELAY_ITEM_OVERHEAD as i64, bucket, i64::from(week), &id[..]],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let (bquota, used): (i64, i64) = tx.query_row("SELECT quota, used FROM bucket WHERE bucket_id = ?1", [bucket], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let (cap, total): (i64, i64) = tx.query_row("SELECT cap, used FROM totals WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let need = charge(bytes.len());
        if used - freed + need > bquota || total - freed + need > cap {
            // dropped: the bucket's creation is rolled back with it
            return Ok(PieceOutcome::Rejected);
        }
        tx.execute("DELETE FROM item WHERE bucket_id = ?1 AND (rank < ?2 OR item_id = ?3)", params![bucket, i64::from(week), &id[..]])?;
        tx.execute(
            "INSERT INTO item (bucket_id, item_id, rank, arrival_ms, expires_ms, bytes, tag) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![bucket, &id[..], i64::from(week), now_ms as i64, expires_ms as i64, bytes, &tag[..]],
        )?;
        tx.execute("UPDATE bucket SET used = ?1 WHERE bucket_id = ?2", params![used - freed + need, bucket])?;
        tx.execute("UPDATE totals SET used = ?1 WHERE id = 1", [total - freed + need])?;
        tx.commit()?;
        self.debug_check(bucket);
        Ok(PieceOutcome::Stored { dropped: n as u32 })
    }

    /// The weekly retag of an unchanged backup (`MailboxBackupRetag`, M5a §6.1): moves the owner's
    /// pieces of `from_week` to `to_week`, piece `i` under `tags[i]`, and renews their hold to
    /// `expires_ms`. Only when the owner's recovery bucket holds exactly the pieces `0..tags.len()`,
    /// all of `from_week`, and `to_week > from_week`; otherwise nothing changes (a mailbox that lost
    /// its store waits for the next full post). Returns whether the pieces moved. One transaction.
    pub fn retag_pieces(&mut self, owner: &[u8], from_week: u32, to_week: u32, tags: &[[u8; 8]], expires_ms: u64) -> Result<bool> {
        if to_week <= from_week || tags.is_empty() || tags.len() > usize::from(u8::MAX) + 1 {
            return Ok(false);
        }
        let tx = self.conn.transaction()?;
        let bucket: Option<i64> = tx
            .query_row("SELECT bucket_id FROM bucket WHERE kind = ?1 AND owner = ?2", params![BucketKind::Recovery as i64, owner], |r| r.get(0))
            .optional()?;
        let Some(bucket) = bucket else { return Ok(false) };
        let held: Vec<(Vec<u8>, i64)> = {
            let mut st = tx.prepare("SELECT item_id, rank FROM item WHERE bucket_id = ?1 ORDER BY item_id")?;
            let it = st.query_map([bucket], |r| Ok((r.get(0)?, r.get(1)?)))?;
            it.collect::<core::result::Result<_, _>>()?
        };
        // exactly the pieces 0..n of `from_week` (item ids sort by week, then index)
        let exact = held.len() == tags.len()
            && held.iter().enumerate().all(|(i, (id, rank))| *rank == i64::from(from_week) && id.as_slice() == piece_id(from_week, i as u8).as_slice());
        if !exact {
            return Ok(false);
        }
        for (i, t) in tags.iter().enumerate() {
            tx.execute(
                "UPDATE item SET item_id = ?1, rank = ?2, tag = ?3, expires_ms = ?4 WHERE bucket_id = ?5 AND item_id = ?6",
                params![&piece_id(to_week, i as u8)[..], i64::from(to_week), &t[..], expires_ms as i64, bucket, &piece_id(from_week, i as u8)[..]],
            )?;
        }
        tx.commit()?;
        Ok(true)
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

#[cfg(test)]
mod piece_tests {
    use super::*;

    const A: &[u8] = &[0xA; 32];
    const B: &[u8] = &[0xB; 32];
    const Q: u64 = 1 << 20;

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

    fn put(r: &mut RelayStore, owner: &[u8], week: u32, i: u8, b: u8) -> PieceOutcome {
        r.store_piece(owner, Q, week, i, &tag(owner, week, i), &[b; 100], 10, 1_000).unwrap()
    }

    fn held(r: &RelayStore, owner: &[u8], week: u32, n: u8) -> Vec<Option<Vec<u8>>> {
        (0..n).map(|i| r.piece_by_tag(&tag(owner, week, i), 20).unwrap()).collect()
    }

    #[test]
    fn pieces_are_found_by_tag_in_the_owners_recovery_bucket() {
        let mut r = store(Q * 4);
        for i in 0..3 {
            assert_eq!(put(&mut r, A, 7, i, i), PieceOutcome::Stored { dropped: 0 });
        }
        assert_eq!(put(&mut r, B, 7, 0, 9), PieceOutcome::Stored { dropped: 0 });
        assert_eq!(held(&r, A, 7, 3), vec![Some(vec![0; 100]), Some(vec![1; 100]), Some(vec![2; 100])]);
        assert_eq!(r.piece_by_tag(&tag(B, 7, 0), 20).unwrap(), Some(vec![9; 100]));
        assert_eq!(r.piece_by_tag(&tag(A, 7, 3), 20).unwrap(), None);
        // expired: not served
        assert_eq!(r.piece_by_tag(&tag(A, 7, 0), 1_000).unwrap(), None);
        // a mailbox-owner bucket's bundles are never served as pieces
        let m = r.ensure_bucket(BucketKind::Mailbox, A, Q).unwrap();
        r.put(m, &[1; 16], 0, 10, 1_000, &[5; 50], PutPolicy::Reject).unwrap();
        r.conn.execute("UPDATE item SET tag = ?1 WHERE bucket_id = ?2", params![&tag(A, 7, 9)[..], m]).unwrap();
        assert_eq!(r.piece_by_tag(&tag(A, 7, 9), 20).unwrap(), None);
        r.check_invariant().unwrap();
    }

    #[test]
    fn only_the_newest_week_is_kept_and_a_new_post_replaces_the_old_one() {
        let mut r = store(Q * 4);
        put(&mut r, A, 7, 0, 1);
        put(&mut r, A, 7, 1, 1);
        // the same week again (a new full post): the same piece is replaced
        assert_eq!(put(&mut r, A, 7, 0, 2), PieceOutcome::Stored { dropped: 1 });
        assert_eq!(held(&r, A, 7, 2), vec![Some(vec![2; 100]), Some(vec![1; 100])]);
        // a later week drops every piece of the older one
        assert_eq!(put(&mut r, A, 8, 0, 3), PieceOutcome::Stored { dropped: 2 });
        assert_eq!(held(&r, A, 7, 2), vec![None, None]);
        // an older post is ignored
        assert_eq!(put(&mut r, A, 7, 1, 4), PieceOutcome::Stale);
        assert_eq!(held(&r, A, 8, 1), vec![Some(vec![3; 100])]);
        // another owner is untouched
        put(&mut r, B, 5, 0, 6);
        assert_eq!(put(&mut r, A, 9, 0, 7), PieceOutcome::Stored { dropped: 1 });
        assert_eq!(r.piece_by_tag(&tag(B, 5, 0), 20).unwrap(), Some(vec![6; 100]));
        r.check_invariant().unwrap();
    }

    #[test]
    fn a_piece_over_the_quota_changes_nothing() {
        let one = 100 + RELAY_ITEM_OVERHEAD;
        let mut r = store(Q);
        assert!(matches!(r.store_piece(A, 2 * one, 7, 0, &tag(A, 7, 0), &[1; 100], 10, 1_000).unwrap(), PieceOutcome::Stored { .. }));
        assert!(matches!(r.store_piece(A, 2 * one, 7, 1, &tag(A, 7, 1), &[1; 100], 10, 1_000).unwrap(), PieceOutcome::Stored { .. }));
        assert_eq!(r.store_piece(A, 2 * one, 7, 2, &tag(A, 7, 2), &[1; 100], 10, 1_000).unwrap(), PieceOutcome::Rejected);
        // a later week that does not fit keeps the old week
        assert_eq!(r.store_piece(A, 2 * one, 8, 0, &tag(A, 8, 0), &[1; 3 * 100], 10, 1_000).unwrap(), PieceOutcome::Rejected);
        assert_eq!(held(&r, A, 7, 2), vec![Some(vec![1; 100]), Some(vec![1; 100])]);
        // the total cap holds too
        let mut r = store(one);
        put(&mut r, A, 7, 0, 1);
        assert_eq!(put(&mut r, B, 7, 0, 1), PieceOutcome::Rejected);
        r.check_invariant().unwrap();
    }

    #[test]
    fn a_retag_moves_exactly_the_held_pieces_and_renews_their_hold() {
        let mut r = store(Q * 4);
        for i in 0..3 {
            put(&mut r, A, 7, i, i);
        }
        let to: Vec<[u8; 8]> = (0..3).map(|i| tag(A, 8, i)).collect();
        // not exactly the held pieces: ignored
        assert!(!r.retag_pieces(A, 7, 8, &to[..2], 5_000).unwrap());
        assert!(!r.retag_pieces(A, 6, 8, &to, 5_000).unwrap());
        assert!(!r.retag_pieces(A, 7, 7, &to, 5_000).unwrap());
        assert!(!r.retag_pieces(B, 7, 8, &to, 5_000).unwrap());
        assert_eq!(held(&r, A, 8, 3), vec![None, None, None]);
        // exactly: moved, under the new tags, held longer
        assert!(r.retag_pieces(A, 7, 8, &to, 5_000).unwrap());
        assert_eq!(held(&r, A, 7, 3), vec![None, None, None]);
        assert_eq!(r.piece_by_tag(&tag(A, 8, 2), 4_000).unwrap(), Some(vec![2; 100]));
        // the moved pieces are week 8's now: a week-7 piece is stale, a week-8 one replaces
        assert_eq!(put(&mut r, A, 7, 0, 9), PieceOutcome::Stale);
        assert_eq!(put(&mut r, A, 8, 0, 9), PieceOutcome::Stored { dropped: 1 });
        // a gap in the indices: ignored
        let mut r = store(Q * 4);
        put(&mut r, A, 7, 0, 0);
        put(&mut r, A, 7, 2, 0);
        assert!(!r.retag_pieces(A, 7, 8, &to[..2], 5_000).unwrap());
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
        put(&mut r, A, 7, 0, 1);
        let before = r.totals().unwrap().0;
        assert_eq!(r.kind_used(BucketKind::Mailbox).unwrap(), 3 * (100 + RELAY_ITEM_OVERHEAD) + 50 + RELAY_ITEM_OVERHEAD);
        assert_eq!(r.drop_bucket(BucketKind::Mailbox, A).unwrap(), 3);
        assert_eq!(r.totals().unwrap().0, before - 3 * (100 + RELAY_ITEM_OVERHEAD));
        assert_eq!(r.kind_used(BucketKind::Mailbox).unwrap(), 50 + RELAY_ITEM_OVERHEAD);
        assert_eq!(r.get(a, &[0; 16]).unwrap(), None);
        assert_eq!(r.get(b, &[9; 16]).unwrap(), Some(vec![9; 50]));
        assert_eq!(r.piece_by_tag(&tag(A, 7, 0), 20).unwrap(), Some(vec![1; 100]), "the recovery bucket is another kind");
        let n: i64 = r.conn.query_row("SELECT count(*) FROM bucket WHERE kind = ?1 AND owner = ?2", params![BucketKind::Mailbox as i64, A], |x| x.get(0)).unwrap();
        assert_eq!(n, 0, "the bucket row is gone too");
        // a missing bucket: nothing to drop
        assert_eq!(r.drop_bucket(BucketKind::Mailbox, A).unwrap(), 0);
        assert_eq!(r.kind_used(BucketKind::Hold).unwrap(), 0);
        r.check_invariant().unwrap();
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
        assert!(matches!(put(&mut r, A, 1, 0, 3), PieceOutcome::Stored { .. }));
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
