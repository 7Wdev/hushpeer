//! Room kept for a full disk (M1a spec §2.9): `reserve.bin`, given up when a commit finds none, so
//! that what removes something can still be written.

use std::fs::{self, File};
use std::io::Write as _;
use std::path::Path;

use hp_wire::consts::STORE_RESERVE;
use rand_core::CryptoRng;

use crate::files::sync_dir;
use crate::relay::RelayOp;
use crate::store::Store;
use crate::Result;

pub const RESERVE_FILE: &str = "reserve.bin";

/// Whether it is there, whole.
fn is_there(dir: &Path) -> bool {
    fs::metadata(dir.join(RESERVE_FILE)).is_ok_and(|m| m.len() == STORE_RESERVE)
}

/// Deletes it. Whether there was a whole one.
pub(crate) fn give_up(dir: &Path) -> bool {
    let there = is_there(dir);
    fs::remove_file(dir.join(RESERVE_FILE)).is_ok() && {
        // the room is free without it; only a stop could bring the file back
        let _ = sync_dir(dir);
        there
    }
}

/// Random bytes, not zeros: a file system that compresses, or keeps empty blocks as holes, would
/// give a file of zeros no room. As much again is written first and cut off, so that the disk is not
/// full again at the next commit.
fn write(path: &Path, rng: &mut dyn CryptoRng) -> std::io::Result<()> {
    let mut f = File::create(path)?;
    let mut buf = [0u8; 16 * 1024];
    let mut left = 2 * STORE_RESERVE;
    while left > 0 {
        let n = left.min(buf.len() as u64) as usize;
        rng.fill_bytes(&mut buf[..n]);
        f.write_all(&buf[..n])?;
        left -= n as u64;
    }
    f.set_len(STORE_RESERVE)?;
    f.sync_all()
}

impl Store {
    pub fn has_reserve(&self) -> bool {
        is_there(self.dir())
    }

    /// Writes the reserve, if the disk has room for two. One that can't be written leaves nothing.
    pub fn make_reserve(&mut self, rng: &mut dyn CryptoRng) -> Result<()> {
        #[cfg(feature = "insecure-plain-for-tests")]
        if self.full_for_test {
            return Err(std::io::Error::from(std::io::ErrorKind::StorageFull).into());
        }
        let path = self.dir().join(RESERVE_FILE);
        if let Err(e) = write(&path, rng) {
            let _ = fs::remove_file(&path);
            return Err(e.into());
        }
        sync_dir(self.dir())
    }

    /// Gives its room back to the disk. `false` if there was none.
    pub fn free_reserve(&mut self) -> bool {
        let there = give_up(self.dir());
        #[cfg(feature = "insecure-plain-for-tests")]
        if there && self.full_for_test {
            self.pages_for_test(STORE_RESERVE / 4096);
        }
        there
    }

    /// Empties `relay.db` of what `ops` removes ([`crate::RelayStore::empty`]), and says how many
    /// bytes the disk got back, also when it failed on the way. `part` is called after each part.
    pub fn empty_relay(&mut self, ops: &[RelayOp<'_>], low: (u64, u64), part: &dyn Fn()) -> (u64, Result<u32>) {
        let len = |s: &mut Store| s.relay().file_len().unwrap_or(0);
        let before = len(self);
        let r = self.relay().empty(ops, low, part);
        let given = before.saturating_sub(len(self));
        #[cfg(feature = "insecure-plain-for-tests")]
        if given > 0 && self.full_for_test {
            self.pages_for_test(given / 4096);
        }
        (given, r)
    }

    /// Tests only: the disk is full (`on`), as far as the main database and the reserve see it:
    /// the database can't grow, and grows by the reserve's size once that is given up.
    #[cfg(feature = "insecure-plain-for-tests")]
    pub fn fill_disk_for_test(&mut self, on: bool) {
        self.full_for_test = on;
        self.pages_for_test(if on { 0 } else { u64::from(u32::MAX / 2) });
    }

    /// The main database may grow by `more` pages.
    #[cfg(feature = "insecure-plain-for-tests")]
    fn pages_for_test(&self, more: u64) {
        let now: i64 = self.conn().query_row("PRAGMA page_count", [], |r| r.get(0)).unwrap_or(0);
        let _ = self.conn().query_row(&format!("PRAGMA max_page_count = {}", (now as u64).saturating_add(more)), [], |r| r.get::<_, i64>(0));
    }
}
