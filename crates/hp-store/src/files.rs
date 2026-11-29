//! Atomic file writes and directory syncs (M1a spec §2.3, C4).

use std::fs::{self, File};
use std::io::Write as _;
use std::path::Path;

use crate::Result;

/// Flushes a directory entry to disk where the OS allows it (Unix). On Windows directory handles
/// cannot be synced through `std`; NTFS journals the rename itself.
pub(crate) fn sync_dir(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        File::open(dir)?.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
    Ok(())
}

/// Writes `bytes` to `path` atomically: temporary file, `fsync`, rename, `fsync` of the directory.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let tmp = path.with_extension("tmp");
    {
        let mut f = File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    sync_dir(dir)
}
