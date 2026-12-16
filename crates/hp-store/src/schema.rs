//! Schema versions and forward-only migrations (M1a spec §3.1). The SQL is generated from the
//! spec's §3.2 and §3.3 blocks into `src/sql/`.

use rusqlite::{Connection, OptionalExtension};

use crate::error::StoreError;
use crate::Result;

/// Migrations of the main database, in order; migration `i + 1` is `MAIN[i]`.
const MAIN: &[&str] = &[include_str!("sql/main_v1.sql"), include_str!("sql/main_v2.sql"), include_str!("sql/main_v3.sql"), include_str!("sql/main_v4.sql"), include_str!("sql/main_v5.sql"), include_str!("sql/main_v6.sql"), include_str!("sql/main_v7.sql")];
/// Migrations of the relay store.
const RELAY: &[&str] = &[include_str!("sql/relay_v1.sql")];

pub const MAIN_SCHEMA_VERSION: u32 = MAIN.len() as u32;
pub const RELAY_SCHEMA_VERSION: u32 = RELAY.len() as u32;

#[derive(Clone, Copy)]
pub(crate) enum Db {
    Main,
    Relay,
}

fn version(c: &Connection) -> Result<u32> {
    let has: Option<String> = c
        .query_row("SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'schema_version'", [], |r| r.get(0))
        .optional()?;
    if has.is_none() {
        return Ok(0);
    }
    let v: i64 = c.query_row("SELECT version FROM schema_version", [], |r| r.get(0))?;
    u32::try_from(v).map_err(|_| StoreError::Corrupt("schema_version"))
}

/// Runs every migration above the stored version, each in its own transaction that also updates
/// `schema_version`. A newer file is refused (`TooNew`); there are no down-migrations.
pub(crate) fn migrate(c: &mut Connection, db: Db) -> Result<u32> {
    if matches!(db, Db::Main) {
        refuse_retired_suite(c)?;
    }
    run(c, match db {
        Db::Main => MAIN,
        Db::Relay => RELAY,
    })
}

/// The first main-database version written by a suite-`0x02` build (migration 7, M4c).
const SUITE_V2_FROM: u32 = 7;

/// M4c (owner Q1): a main database from before migration 7 that holds an account or invite
/// prekeys holds suite-`0x01` keys, which this build cannot use. Migration 7 would fail on them
/// with a bare constraint error; this says so plainly first (`RetiredSuite`), and the store is
/// left exactly as it was.
fn refuse_retired_suite(c: &Connection) -> Result<()> {
    let found = version(c)?;
    if found == 0 || found >= SUITE_V2_FROM {
        return Ok(());
    }
    let rows: i64 = c.query_row("SELECT (SELECT count(*) FROM account) + (SELECT count(*) FROM invite_prekey)", [], |r| r.get(0))?;
    if rows > 0 {
        return Err(StoreError::RetiredSuite);
    }
    Ok(())
}

fn run(c: &mut Connection, steps: &[&str]) -> Result<u32> {
    let known = steps.len() as u32;
    let found = version(c)?;
    if found > known {
        return Err(StoreError::TooNew { found, known });
    }
    for (i, sql) in steps.iter().enumerate().skip(found as usize) {
        let v = i as u32 + 1;
        let tx = c.transaction()?;
        tx.execute_batch(sql)?;
        if v == 1 {
            tx.execute("INSERT INTO schema_version (version) VALUES (1)", [])?;
        } else {
            tx.execute("UPDATE schema_version SET version = ?1", [v])?;
        }
        tx.commit()?;
    }
    Ok(known)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_forward_and_refuses_newer() {
        let mut c = Connection::open_in_memory().unwrap();
        assert_eq!(migrate(&mut c, Db::Main).unwrap(), MAIN_SCHEMA_VERSION);
        // idempotent
        assert_eq!(migrate(&mut c, Db::Main).unwrap(), MAIN_SCHEMA_VERSION);
        c.execute("UPDATE schema_version SET version = 99", []).unwrap();
        assert!(matches!(migrate(&mut c, Db::Main), Err(StoreError::TooNew { found: 99, known }) if known == MAIN_SCHEMA_VERSION));
        let mut r = Connection::open_in_memory().unwrap();
        assert_eq!(migrate(&mut r, Db::Relay).unwrap(), RELAY_SCHEMA_VERSION);
    }

    #[test]
    fn later_migrations_run_in_order() {
        let mut c = Connection::open_in_memory().unwrap();
        let steps = ["CREATE TABLE schema_version (version INTEGER NOT NULL); CREATE TABLE a (x);", "CREATE TABLE b (y);"];
        assert_eq!(run(&mut c, &steps[..1]).unwrap(), 1);
        assert_eq!(run(&mut c, &steps).unwrap(), 2);
        assert_eq!(version(&c).unwrap(), 2);
    }

    /// Migration 7 (M4c): a suite-0x02 account and invite prekey are kept; a store holding a
    /// suite-0x01 account (1 984 B `aik_pub`) is refused and left at version 6.
    #[test]
    fn migration_7_keeps_suite_2_and_refuses_suite_1() {
        let account = |len: usize| {
            let mut c = Connection::open_in_memory().unwrap();
            run(&mut c, &MAIN[..6]).unwrap();
            c.execute(
                "INSERT INTO account (id, account_id, aik_pub, root_seed_sealed, display_name, created_ms) VALUES (1, ?1, ?2, x'00', 'a', 5)",
                rusqlite::params![&[7u8; 32][..], &vec![9u8; len]],
            )
            .unwrap_or_else(|e| panic!("{len}: {e}"));
            c
        };
        // v6 still has the old CHECK, so only a 1 984 B key can be stored there
        let mut old = account(1984);
        assert!(run(&mut old, MAIN).is_err());
        assert_eq!(version(&old).unwrap(), 6);
        // a fresh store at v7: 2 016 B and 3 457 B fit, the old sizes do not
        let mut c = Connection::open_in_memory().unwrap();
        assert_eq!(migrate(&mut c, Db::Main).unwrap(), 7);
        let ins = |len: usize| {
            c.execute(
                "INSERT INTO account (id, account_id, aik_pub, root_seed_sealed, display_name, created_ms) VALUES (1, ?1, ?2, x'00', 'a', 5)",
                rusqlite::params![&[7u8; 32][..], &vec![9u8; len]],
            )
        };
        assert!(ins(1984).is_err());
        ins(2016).unwrap();
        let n: i64 = c.query_row("SELECT length(aik_pub) FROM account", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 2016);
        let sql: String = c.query_row("SELECT sql FROM sqlite_master WHERE name = 'invite_prekey'", [], |r| r.get(0)).unwrap();
        assert!(sql.contains("length(pub) = 3457") && sql.contains("REFERENCES invite(invite_id) ON DELETE CASCADE"), "{sql}");
    }

    /// M4c: a store from before migration 7 that holds a suite-0x01 account is refused by
    /// `migrate` with `RetiredSuite` and a plain message, and is left exactly as it was; one
    /// with no account and no invite prekeys migrates as before.
    #[test]
    fn an_old_suite_store_is_refused_plainly_and_left_untouched() {
        let mut old = Connection::open_in_memory().unwrap();
        run(&mut old, &MAIN[..(SUITE_V2_FROM - 1) as usize]).unwrap();
        old.execute(
            "INSERT INTO account (id, account_id, aik_pub, root_seed_sealed, display_name, created_ms) VALUES (1, ?1, ?2, x'00', 'a', 5)",
            rusqlite::params![&[7u8; 32][..], &vec![9u8; 1984]],
        )
        .unwrap();
        let e = migrate(&mut old, Db::Main).unwrap_err();
        assert!(matches!(e, StoreError::RetiredSuite), "{e:?}");
        assert!(e.to_string().contains("create the account again"), "{e}");
        assert_eq!(version(&old).unwrap(), SUITE_V2_FROM - 1);
        let n: i64 = old.query_row("SELECT count(*) FROM account", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
        // no account and no invite prekeys: migrates to the current version
        let mut empty = Connection::open_in_memory().unwrap();
        run(&mut empty, &MAIN[..(SUITE_V2_FROM - 1) as usize]).unwrap();
        assert_eq!(migrate(&mut empty, Db::Main).unwrap(), MAIN_SCHEMA_VERSION);
    }
}
