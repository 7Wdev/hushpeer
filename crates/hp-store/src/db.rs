//! Opening a database with the settings of M1a spec §2.4–§2.5.

use std::fmt::Write as _;
use std::path::Path;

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

/// Opens `path` with `key` (`None` only in tests: an unencrypted database with the same
/// settings, M1a spec Q7). Every pragma that reports a value is read back.
pub(crate) fn open(path: &Path, key: Option<&SecretBytes<32>>, sync: Sync, cache_kib: i64) -> Result<Connection> {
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

/// `PRAGMA wal_checkpoint(TRUNCATE)`: moves every WAL frame into the database file and truncates
/// the WAL, so `secure_delete`'s overwrites reach the file and old page images leave the WAL.
pub(crate) fn checkpoint(c: &Connection) -> Result<()> {
    let busy: i64 = c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
    if busy != 0 {
        return Err(StoreError::Config("wal_checkpoint busy"));
    }
    Ok(())
}
