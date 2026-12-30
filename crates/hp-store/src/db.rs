//! Opening a database with the settings of M1a spec §2.4–§2.5.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::Once;

use hp_crypto::SecretBytes;
use rusqlite::{Connection, ErrorCode};
use zeroize::Zeroizing;

use crate::error::StoreError;
use crate::Result;

/// Durability of commits (answer 9): `Full` on the main database, `Normal` on the relay store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sync {
    Full,
    Normal,
}

/// Page cache size, KiB (negative `cache_size`).
pub(crate) const MAIN_CACHE_KIB: i64 = 8192;
pub(crate) const RELAY_CACHE_KIB: i64 = 2048;

fn pragma_text(c: &Connection, sql: &str) -> Result<String> {
    Ok(c.query_row(sql, [], |r| {
        let v: rusqlite::types::Value = r.get(0)?;
        Ok(match v {
            rusqlite::types::Value::Text(s) => s,
            rusqlite::types::Value::Integer(i) => i.to_string(),
            _ => String::new(),
        })
    })?)
}

fn is_not_a_db(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(f, _) if f.code == ErrorCode::NotADatabase)
}

/// Runs SQLite's one-time start-up to its end on one thread; the others wait here. SQLite sets
/// its "is initialised" flag before SQLCipher's part of the start-up has run, so a second thread
/// could reach `PRAGMA key` in between and be refused. A failed start-up is not hidden: the key
/// is then refused by every open, as before.
fn start_sqlcipher() {
    static START: Once = Once::new();
    START.call_once(|| drop(Connection::open_in_memory()));
}

/// Opens `path` with `key` (`None` only in tests: an unencrypted database with the same
/// settings, M1a spec Q7). Every pragma that reports a value is read back.
pub(crate) fn open(path: &Path, key: Option<&SecretBytes<32>>, sync: Sync, cache_kib: i64) -> Result<Connection> {
    start_sqlcipher();
    let c = Connection::open(path)?;
    if let Some(k) = key {
        // Raw 256-bit key, no PBKDF2 (M1a spec §2.4 statement 1). The SQL text lives in a
        // zeroizing buffer; SQLite's internal copy of the statement is a listed residual.
        let mut sql = Zeroizing::new(String::with_capacity(80));
        sql.push_str("PRAGMA key = \"x'");
        for b in k.expose_secret() {
            let _ = write!(sql, "{b:02X}");
        }
        sql.push_str("'\";");
        c.execute_batch(&sql)?;
    }
    // SQLCipher's log level is process-wide; with SQLCIPHER_OMIT_DEFAULT_LOGGING it is already
    // NONE, this is the run-time guard (§2.5).
    c.execute_batch("PRAGMA cipher_log_level = NONE;")?;
    if key.is_some() {
        c.execute_batch("PRAGMA cipher_compatibility = 4; PRAGMA cipher_memory_security = ON;")?;
    }
    match c.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)) {
        Ok(_) => {}
        Err(e) if is_not_a_db(&e) => return Err(StoreError::WrongKey),
        Err(e) => return Err(e.into()),
    }
    if sync == Sync::Normal {
        // the relay store gives its room back on a full disk (§2.9): settled when the file is made
        c.execute_batch("PRAGMA auto_vacuum = INCREMENTAL;")?;
    }
    if pragma_text(&c, "PRAGMA journal_mode = WAL")? != "wal" {
        return Err(StoreError::Config("journal_mode"));
    }
    let (set, want) = match sync {
        Sync::Full => ("FULL", "2"),
        Sync::Normal => ("NORMAL", "1"),
    };
    c.execute_batch(&format!(
        "PRAGMA synchronous = {set}; PRAGMA secure_delete = ON; PRAGMA foreign_keys = ON; \
         PRAGMA temp_store = MEMORY; PRAGMA cache_size = -{cache_kib}; PRAGMA busy_timeout = 5000;"
    ))?;
    if pragma_text(&c, "PRAGMA synchronous")? != want {
        return Err(StoreError::Config("synchronous"));
    }
    if pragma_text(&c, "PRAGMA secure_delete")? != "1" {
        return Err(StoreError::Config("secure_delete"));
    }
    if pragma_text(&c, "PRAGMA foreign_keys")? != "1" {
        return Err(StoreError::Config("foreign_keys"));
    }
    if pragma_text(&c, "PRAGMA temp_store")? != "2" {
        return Err(StoreError::Config("temp_store"));
    }
    Ok(c)
}

/// Whether the file of `c` can give free pages back (`PRAGMA auto_vacuum = INCREMENTAL`).
pub(crate) fn can_shrink(c: &Connection) -> Result<bool> {
    Ok(pragma_text(c, "PRAGMA auto_vacuum")? == "2")
}

/// `PRAGMA wal_checkpoint(TRUNCATE)`: moves every WAL frame into the database file and truncates
/// the WAL, so `secure_delete`'s overwrites reach the file and old page images leave the WAL.
pub(crate) fn checkpoint(c: &Connection) -> Result<()> {
    let busy: i64 = c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
    if busy != 0 {
        return Err(StoreError::Config("wal_checkpoint busy"));
    }
    Ok(())
}

#[cfg(test)]
mod first_open_tests {
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use super::*;

    const CHILD: &str = "HP_STORE_FIRST_OPEN_CHILD";
    const THREADS: usize = 16;
    /// Processes to start; `HP_FIRST_OPEN_RUNS` sets another number.
    const RUNS: u32 = 320;
    const LANES: u32 = 32;

    /// Child half: only a new process has a first open, so the parent starts this test again.
    #[test]
    fn child_first_opens_at_once() {
        if std::env::var_os(CHILD).is_none() {
            return;
        }
        let ready = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..THREADS)
            .map(|i| {
                let ready = ready.clone();
                std::thread::spawn(move || {
                    let path = std::env::temp_dir().join(format!("hp-store-first-{}-{i}.db", std::process::id()));
                    let key = SecretBytes::from_array([i as u8 + 1; 32]);
                    // all threads leave this loop within the same microsecond or so
                    ready.fetch_add(1, Ordering::SeqCst);
                    while ready.load(Ordering::SeqCst) < THREADS {
                        std::hint::spin_loop();
                    }
                    let failed = open(&path, Some(&key), Sync::Normal, RELAY_CACHE_KIB).err().map(|e| e.to_string());
                    for end in ["", "-wal", "-shm"] {
                        let _ = std::fs::remove_file(format!("{}{end}", path.display()));
                    }
                    failed
                })
            })
            .collect();
        let failed: Vec<String> = threads.into_iter().filter_map(|t| t.join().unwrap()).collect();
        assert!(failed.is_empty(), "{} of {THREADS} first opens failed: {}", failed.len(), failed[0]);
    }

    /// SQLite sets its "is initialised" flag before SQLCipher's part of the start-up has run, so
    /// without `start_sqlcipher` a second thread could reach `PRAGMA key` too early.
    #[test]
    fn first_opens_from_many_threads_succeed() {
        let me = std::env::current_exe().unwrap();
        let runs = std::env::var("HP_FIRST_OPEN_RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(RUNS);
        // the window is short, so keep every core busy: the starting thread is then often
        // interrupted inside it
        let workers: Vec<_> = (0..LANES)
            .map(|_| {
                let me = me.clone();
                std::thread::spawn(move || {
                    let mut bad = Vec::new();
                    for _ in 0..runs / LANES {
                        let out = Command::new(&me)
                            .args(["--exact", "db::first_open_tests::child_first_opens_at_once", "--nocapture", "--test-threads=1"])
                            .env(CHILD, "1")
                            .output()
                            .unwrap();
                        assert!(String::from_utf8_lossy(&out.stdout).contains("running 1 test"));
                        if !out.status.success() {
                            bad.push(format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)));
                        }
                    }
                    bad
                })
            })
            .collect();
        let bad: Vec<String> = workers.into_iter().flat_map(|w| w.join().unwrap()).collect();
        assert!(bad.is_empty(), "{} of {runs} processes failed; the first:\n{}", bad.len(), bad[0]);
    }
}
