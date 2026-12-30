//! Schema versions and forward-only migrations (M1a spec §3.1). The SQL is generated from the
//! spec's §3.2 and §3.3 blocks into `src/sql/`.

use rusqlite::{Connection, OptionalExtension};

use crate::error::StoreError;
use crate::Result;

/// Migrations of the main database, in order; migration `i + 1` is `MAIN[i]`.
const MAIN: &[&str] = &[include_str!("sql/main_v1.sql"), include_str!("sql/main_v2.sql"), include_str!("sql/main_v3.sql"), include_str!("sql/main_v4.sql"), include_str!("sql/main_v5.sql"), include_str!("sql/main_v6.sql"), include_str!("sql/main_v7.sql"), include_str!("sql/main_v8.sql"), include_str!("sql/main_v9.sql")];
/// Migrations of the relay store.
const RELAY: &[&str] = &[include_str!("sql/relay_v1.sql"), include_str!("sql/relay_v2.sql")];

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

/// The first main-database version whose sync rows hold what M5c's blocking needs (migration 9).
const BLOCKING_FROM: u32 = 9;

/// M4c (owner Q1): a main database from before migration 7 that holds an account or invite
/// prekeys holds suite-`0x01` keys, which this build cannot use. Migration 7 would fail on them
/// with a bare constraint error; this says so plainly first (`RetiredSuite`), and the store is
/// left exactly as it was.
///
/// M5c: one from before migration 9 that holds an account has blocks without their secret and links
/// without the secret for their copies. Nothing could make them up for all own devices alike, so it's
/// refused too (`RetiredStore`).
fn refuse_retired_suite(c: &Connection) -> Result<()> {
    let found = version(c)?;
    if found == 0 || found >= BLOCKING_FROM {
        return Ok(());
    }
    let rows: i64 = c.query_row("SELECT (SELECT count(*) FROM account) + (SELECT count(*) FROM invite_prekey)", [], |r| r.get(0))?;
    match rows {
        0 => Ok(()),
        _ if found < SUITE_V2_FROM => Err(StoreError::RetiredSuite),
        _ => Err(StoreError::RetiredStore),
    }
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
        assert_eq!(migrate(&mut c, Db::Main).unwrap(), MAIN_SCHEMA_VERSION);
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

    /// Migration 8 (M5a): a store at 7 with an own device and a contact migrates, keeps both rows
    /// as they were (the new columns NULL), and every new table holds its CHECKs.
    #[test]
    fn migration_8_is_additive_and_checks_its_tables() {
        let mut c = Connection::open_in_memory().unwrap();
        assert_eq!(run(&mut c, &MAIN[..7]).unwrap(), 7);
        c.execute("INSERT INTO device_self (id, device_id, dsk_seed_sealed, dik_seed_sealed, created_ms) VALUES (1, ?1, x'01', x'02', 3)", [&[5u8; 16][..]])
            .unwrap();
        c.execute("INSERT INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, 'b', 'b', 4)", [&[6u8; 32][..]]).unwrap();
        c.execute(
            "INSERT INTO address_key_set (account_id, aks_version, effective_epoch, intro_permitted, keys_sealed, received_ms) VALUES (?1, 3, 1, 1, x'01', 4)",
            [&[6u8; 32][..]],
        )
        .unwrap();
        c.execute("INSERT INTO account (id, account_id, aik_pub, root_seed_sealed, display_name, created_ms) VALUES (1, ?1, zeroblob(2016), x'03', 'a', 5)", [&[7u8; 32][..]])
            .unwrap();
        assert_eq!(run(&mut c, &MAIN[..8]).unwrap(), 8);
        // step 6a: a set stored before ranks with manifest version 0 and no sending device
        let (mv, from): (i64, Option<Vec<u8>>) = c.query_row("SELECT manifest_version, from_device FROM address_key_set", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((mv, from), (0, None));
        let kept: (Vec<u8>, i64, i64, Vec<u8>, i64) =
            c.query_row("SELECT account_id, aks_version, effective_epoch, keys_sealed, received_ms FROM address_key_set", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).unwrap();
        assert_eq!(kept, (vec![6u8; 32], 3, 1, vec![1u8], 4), "the rebuilt table keeps its rows");
        assert!(c
            .execute("UPDATE address_key_set SET from_device = zeroblob(15)", [])
            .is_err());
        c.execute("UPDATE address_key_set SET from_device = zeroblob(16)", []).unwrap();
        // A2: a contact's sets are keyed by (account, version, sending device); a row without a
        // sender by (account, version)
        let set = |v: i64, from: &str| c.execute(&format!("INSERT INTO address_key_set (account_id, aks_version, effective_epoch, intro_permitted, keys_sealed, received_ms, from_device) VALUES (zeroblob(32), {v}, 1, 1, x'01', 4, {from})"), []);
        set(9, "NULL").unwrap();
        assert!(set(9, "NULL").is_err(), "a row without a sender, keyed by version");
        set(9, "zeroblob(16)").unwrap();
        set(9, "x'01010101010101010101010101010101'").unwrap();
        assert!(set(9, "zeroblob(16)").is_err(), "the same version from the same device");
        set(10, "zeroblob(16)").unwrap();
        c.execute("DELETE FROM address_key_set WHERE account_id = zeroblob(32)", []).unwrap();
        assert_eq!(version(&c).unwrap(), 8);
        let (dev, label): (Vec<u8>, Option<String>) = c.query_row("SELECT device_id, label FROM device_self", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((dev, label), (vec![5u8; 16], None));
        let (name, sealed): (String, Option<Vec<u8>>) =
            c.query_row("SELECT display_name, reintro_secret_sealed FROM contact", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((name.as_str(), sealed), ("b", None));
        // §4.4: an account made before migration 8 has no sync_hash_key yet
        let (acc, hk): (Vec<u8>, Option<Vec<u8>>) = c.query_row("SELECT account_id, sync_hash_key_sealed FROM account", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((acc, hk), (vec![7u8; 32], None));
        let ok = |sql: &str| c.execute(sql, []).map(|_| ()).map_err(|e| format!("{sql}: {e}"));
        // the CHECKs of the new tables
        ok("INSERT INTO own_device (device_id, label) VALUES (zeroblob(16), 'phone')").unwrap();
        assert!(ok("INSERT INTO own_device (device_id) VALUES (zeroblob(15))").is_err());
        ok("INSERT INTO sync_clock (id, counter) VALUES (1, 0)").unwrap();
        assert!(ok("INSERT INTO sync_clock (id, counter) VALUES (2, 0)").is_err());
        ok("INSERT INTO sync_lww (kind, key, counter, device_id) VALUES (1, x'aa', 1, zeroblob(16))").unwrap();
        assert!(ok("INSERT INTO sync_lww (kind, key, counter, device_id) VALUES (1, x'aa', 2, zeroblob(16))").is_err());
        assert!(ok("INSERT INTO sync_lww (kind, key, counter, device_id) VALUES (1, x'bb', 1, zeroblob(8))").is_err());
        // §4.4: an Unblock row keeps the id of the Block it names (24 B), kind 6 only and always
        ok("INSERT INTO sync_lww (kind, key, counter, device_id, undoes) VALUES (6, zeroblob(56), 3, zeroblob(16), zeroblob(24))").unwrap();
        let undoes: Vec<u8> = c.query_row("SELECT undoes FROM sync_lww WHERE kind = 6", [], |r| r.get(0)).unwrap();
        assert_eq!(undoes, vec![0u8; 24]);
        // §4.3 (orch 7808384432): one row per Block, keyed by its op id after the account, with
        // its blocked_ms and source; an Unblock keyed by the Block it names
        ok("INSERT INTO sync_lww (kind, key, counter, device_id, blocked_ms, source) VALUES (5, zeroblob(56), 3, zeroblob(16), 7, 3)").unwrap();
        for bad in [
            "INSERT INTO sync_lww (kind, key, counter, device_id) VALUES (6, x'bb', 1, zeroblob(16))",
            "INSERT INTO sync_lww (kind, key, counter, device_id, undoes) VALUES (6, x'cc', 1, zeroblob(16), zeroblob(23))",
            "INSERT INTO sync_lww (kind, key, counter, device_id, undoes) VALUES (6, x'dd', 1, zeroblob(16), zeroblob(25))",
            "INSERT INTO sync_lww (kind, key, counter, device_id, undoes) VALUES (5, x'ee', 1, zeroblob(16), zeroblob(24))",
            "INSERT INTO sync_lww (kind, key, counter, device_id, undoes) VALUES (1, x'ff', 1, zeroblob(16), zeroblob(24))",
            "INSERT INTO sync_lww (kind, key, counter, device_id, undoes) VALUES (6, zeroblob(32), 4, zeroblob(16), zeroblob(24))",
            "INSERT INTO sync_lww (kind, key, counter, device_id, blocked_ms, source) VALUES (5, zeroblob(32), 4, zeroblob(16), 7, 3)",
            "INSERT INTO sync_lww (kind, key, counter, device_id) VALUES (5, x'01', 4, zeroblob(16))",
            "INSERT INTO sync_lww (kind, key, counter, device_id, blocked_ms) VALUES (5, x'02', 4, zeroblob(16), 7)",
            "INSERT INTO sync_lww (kind, key, counter, device_id, blocked_ms, source) VALUES (5, x'03', 4, zeroblob(16), 7, 4)",
            "INSERT INTO sync_lww (kind, key, counter, device_id, blocked_ms, source) VALUES (1, x'04', 4, zeroblob(16), 7, 3)",
        ] {
            assert!(ok(bad).is_err(), "{bad}");
        }
        // §4.4: an op still to leave for an own device, one row per (device, kind, key), no op
        // bytes; kinds 21 and 22 are never stored
        ok("INSERT INTO sync_pending (to_device, kind, key) VALUES (zeroblob(16), 20, x'aa')").unwrap();
        ok("INSERT INTO sync_pending (to_device, kind, key) VALUES (zeroblob(16), 1, x'aa')").unwrap();
        assert!(ok("INSERT INTO sync_pending (to_device, kind, key) VALUES (zeroblob(16), 1, x'aa')").is_err());
        for bad in [
            "INSERT INTO sync_pending (to_device, kind, key) VALUES (zeroblob(15), 2, x'aa')",
            "INSERT INTO sync_pending (to_device, kind, key) VALUES (zeroblob(16), 0, x'aa')",
            "INSERT INTO sync_pending (to_device, kind, key) VALUES (zeroblob(16), 21, x'aa')",
            "INSERT INTO sync_pending (to_device, kind, key) VALUES (zeroblob(16), 22, x'aa')",
            "INSERT INTO sync_pending (to_device, kind, key) VALUES (zeroblob(16), 2, x'')",
            "INSERT INTO sync_pending (to_device, kind, key) VALUES (zeroblob(16), 2, NULL)",
        ] {
            assert!(ok(bad).is_err(), "{bad}");
        }
        // §4.4: a shrunk deletion (ContactRemoved or InviteRevoked) kept for good; two keys that
        // share a key_hash keep two rows
        ok("INSERT INTO sync_gone (kind, key_hash, counter, device_id) VALUES (4, x'0102030405060708', 9, zeroblob(16))").unwrap();
        ok("INSERT INTO sync_gone (kind, key_hash, counter, device_id) VALUES (4, x'0102030405060708', 10, zeroblob(16))").unwrap();
        ok("INSERT INTO sync_gone (kind, key_hash, counter, device_id) VALUES (11, x'0102030405060708', 9, zeroblob(16))").unwrap();
        assert!(ok("INSERT INTO sync_gone (kind, key_hash, counter, device_id) VALUES (4, x'0102030405060708', 9, zeroblob(16))").is_err());
        for bad in [
            "INSERT INTO sync_gone (kind, key_hash, counter, device_id) VALUES (1, x'0102030405060708', 1, zeroblob(16))",
            "INSERT INTO sync_gone (kind, key_hash, counter, device_id) VALUES (7, x'0102030405060708', 1, zeroblob(16))",
            "INSERT INTO sync_gone (kind, key_hash, counter, device_id) VALUES (4, x'01020304050607', 1, zeroblob(16))",
            "INSERT INTO sync_gone (kind, key_hash, counter, device_id) VALUES (4, zeroblob(32), 1, zeroblob(16))",
            "INSERT INTO sync_gone (kind, key_hash, counter, device_id) VALUES (4, x'0102030405060708', 0, zeroblob(16))",
            "INSERT INTO sync_gone (kind, key_hash, counter, device_id) VALUES (4, x'0102030405060708', -1, zeroblob(16))",
            "INSERT INTO sync_gone (kind, key_hash, counter, device_id) VALUES (4, x'0102030405060708', 1, zeroblob(15))",
        ] {
            assert!(ok(bad).is_err(), "{bad}");
        }
        let n: i64 = c.query_row("SELECT count(*) FROM sync_gone WHERE key_hash = x'0102030405060708'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 3);
        // §4.3 (orch 7808670964): a Block and its Unblock, or a lone Unblock, shrink too
        ok("INSERT INTO sync_gone (kind, key_hash, counter, device_id) VALUES (5, x'0102030405060708', 9, zeroblob(16))").unwrap();
        ok("INSERT INTO sync_gone (kind, key_hash, counter, device_id) VALUES (6, x'0102030405060708', 9, zeroblob(16))").unwrap();
        // Q-S19: an Unblock row an own device has not yet shown it holds
        ok("INSERT INTO sync_mark (to_device, key) VALUES (zeroblob(16), zeroblob(56))").unwrap();
        assert!(ok("INSERT INTO sync_mark (to_device, key) VALUES (zeroblob(16), zeroblob(56))").is_err());
        assert!(ok("INSERT INTO sync_mark (to_device, key) VALUES (zeroblob(15), x'01')").is_err());
        assert!(ok("INSERT INTO sync_mark (to_device, key) VALUES (zeroblob(16), zeroblob(32))").is_err());
        ok("INSERT INTO mailbox_own (slot, account_id, key_sealed, state, asked_ms) VALUES (4, zeroblob(32), x'01', 1, 0)").unwrap();
        assert!(ok("INSERT INTO mailbox_own (slot, account_id, key_sealed, state, asked_ms) VALUES (5, zeroblob(32), x'01', 1, 0)").is_err());
        assert!(ok("INSERT INTO mailbox_own (slot, account_id, key_sealed, state, asked_ms) VALUES (3, zeroblob(32), x'01', 3, 0)").is_err(), "no released row");
        ok("INSERT INTO mailbox_duty (owner, key_sealed, slot, accepted_ms, last_owner_seen_ms, state) VALUES (zeroblob(32), x'01', 0, 0, 0, 1)").unwrap();
        ok("INSERT INTO contact_presence (account_id, hours, meets, unmetered, ring_hour) VALUES (zeroblob(32), zeroblob(42), zeroblob(14), zeroblob(42), 0)").unwrap();
        assert!(ok("INSERT INTO contact_presence (account_id, hours, meets, unmetered, ring_hour) VALUES (zeroblob(32), zeroblob(41), zeroblob(14), zeroblob(42), 0)").is_err());
        // the upkeep's mark of a rotated key not yet sent: one row, both parts optional
        ok("INSERT INTO rotation_unsent (id, spk_id) VALUES (1, 2)").unwrap();
        assert!(ok("INSERT INTO rotation_unsent (id, aks_version) VALUES (2, 3)").is_err());
        ok("UPDATE rotation_unsent SET spk_id = NULL, aks_version = 3 WHERE id = 1").unwrap();
        // step 6d: what the set still owes (its sync ops, its mailbox asks), nothing by default
        let owed: i64 = c.query_row("SELECT count(*) FROM rotation_unsent WHERE aks_op IS NULL AND mailbox_ops IS NULL AND mailbox_asks IS NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(owed, 1);
        ok("UPDATE rotation_unsent SET aks_op = 3, mailbox_ops = 3, mailbox_asks = 3 WHERE id = 1").unwrap();
        // a received identity object that waits between the main commit and its op: one of the
        // three types, a 32 B peer, a 16 B sender or none
        ok("INSERT INTO identity_pending (id, peer, ctype, from_device, payload_sealed) VALUES (1, zeroblob(32), 16, NULL, x'01')").unwrap();
        ok("INSERT INTO identity_pending (id, peer, ctype, from_device, payload_sealed) VALUES (2, zeroblob(32), 18, zeroblob(16), x'01')").unwrap();
        for bad in [
            "INSERT INTO identity_pending (id, peer, ctype, payload_sealed) VALUES (3, zeroblob(32), 21, x'01')",
            "INSERT INTO identity_pending (id, peer, ctype, payload_sealed) VALUES (3, zeroblob(31), 17, x'01')",
            "INSERT INTO identity_pending (id, peer, ctype, from_device, payload_sealed) VALUES (3, zeroblob(32), 17, zeroblob(15), x'01')",
            "INSERT INTO identity_pending (id, peer, ctype) VALUES (3, zeroblob(32), 17)",
            "INSERT INTO identity_pending (id, peer, ctype, payload_sealed) VALUES (0, zeroblob(32), 17, x'01')",
            "INSERT INTO identity_pending (id, peer, ctype, payload_sealed) VALUES (1, zeroblob(32), 17, x'01')",
        ] {
            assert!(ok(bad).is_err(), "{bad}");
        }
        // a contact request and a peer's acknowledgement (op 1, 2) carry no type and no sender; an
        // applied row names the sends that wait for the main commit
        ok("INSERT INTO identity_pending (id, op, peer, ctype, payload_sealed) VALUES (3, 1, zeroblob(32), 0, x'01')").unwrap();
        ok("INSERT INTO identity_pending (id, op, peer, ctype, payload_sealed, sends) VALUES (4, 2, zeroblob(32), 0, x'', 3)").unwrap();
        ok("UPDATE identity_pending SET sends = 4 WHERE id = 3").unwrap();
        // a request on a reusable link that the user accepted
        ok("INSERT INTO identity_pending (id, op, peer, ctype, payload_sealed, sends) VALUES (6, 3, zeroblob(32), 0, x'01', 4)").unwrap();
        // a contact's mailbox object, and one that applying it made this account send
        ok("INSERT INTO identity_pending (id, op, peer, ctype, payload_sealed) VALUES (7, 4, zeroblob(32), 22, x'01')").unwrap();
        ok("INSERT INTO identity_pending (id, op, peer, ctype, payload_sealed, sends) VALUES (8, 5, zeroblob(32), 24, x'01', 8)").unwrap();
        for bad in [
            "INSERT INTO identity_pending (id, op, peer, ctype, payload_sealed) VALUES (5, 6, zeroblob(32), 22, x'01')",
            "INSERT INTO identity_pending (id, op, peer, ctype, payload_sealed) VALUES (5, 4, zeroblob(32), 0, x'01')",
            "INSERT INTO identity_pending (id, op, peer, ctype, payload_sealed) VALUES (5, 4, zeroblob(32), 25, x'01')",
            "INSERT INTO identity_pending (id, op, peer, ctype, payload_sealed) VALUES (5, 0, zeroblob(32), 22, x'01')",
            "INSERT INTO identity_pending (id, op, peer, ctype, payload_sealed, sends) VALUES (5, 4, zeroblob(32), 22, x'01', 8)",
            "INSERT INTO identity_pending (id, op, peer, ctype, payload_sealed) VALUES (5, 3, zeroblob(32), 16, x'01')",
            "INSERT INTO identity_pending (id, op, peer, ctype, payload_sealed) VALUES (5, 1, zeroblob(32), 16, x'01')",
            "INSERT INTO identity_pending (id, op, peer, ctype, payload_sealed) VALUES (5, 0, zeroblob(32), 0, x'01')",
            "INSERT INTO identity_pending (id, op, peer, ctype, from_device, payload_sealed) VALUES (5, 2, zeroblob(32), 0, zeroblob(16), x'01')",
            "INSERT INTO identity_pending (id, op, peer, ctype, payload_sealed, sends) VALUES (5, 1, zeroblob(32), 0, x'01', 8)",
        ] {
            assert!(ok(bad).is_err(), "{bad}");
        }
        // the starts that ran an op and did not end it
        let tries: i64 = c.query_row("SELECT sum(tries) FROM identity_pending", [], |r| r.get(0)).unwrap();
        assert_eq!(tries, 0);
        ok("UPDATE identity_pending SET tries = 2 WHERE id = 1").unwrap();
        assert!(ok("UPDATE identity_pending SET tries = -1 WHERE id = 1").is_err());
        // §6.1: a mailbox that said "none", once
        let none = |a: &str, refused: u8| ok(&format!("INSERT INTO backup_none (account_id, week, post_ms, refused) VALUES (zeroblob({a}), 2900, 5, {refused})"));
        none("32", 1).unwrap();
        for (a, refused) in [("32", 0), ("31", 0), ("33", 0), ("30 + 2", 2)] {
            assert!(none(a, refused).is_err(), "{a} {refused}");
        }
        // §6.3: one restore under way; its blob's order, week and bytes come together
        ok("INSERT INTO restore_state (id, deadline_ms) VALUES (1, 5)").unwrap();
        assert!(ok("INSERT INTO restore_state (id, deadline_ms) VALUES (2, 5)").is_err());
        assert!(ok("UPDATE restore_state SET seq = 3").is_err());
        assert!(ok("UPDATE restore_state SET v1_blocks = zeroblob(35)").is_err());
        ok("UPDATE restore_state SET seq = 3, seq_device = zeroblob(16), made_week = 9, base_sealed = x'01', v1_blocks = zeroblob(72)").unwrap();
        // §6.3 step 6: a device once for each contact, with the last day it is kept
        let dev = |a: &str, d: &str, until: &str| ok(&format!("INSERT INTO restored_device (account_id, device_id, until_epoch) VALUES ({a}, {d}, {until})"));
        dev("zeroblob(32)", "zeroblob(16)", "9").unwrap();
        for (a, d, until) in [("zeroblob(32)", "zeroblob(16)", "10"), ("zeroblob(31)", "zeroblob(16)", "9"), ("zeroblob(32)", "zeroblob(15)", "9"), ("x'01'", "zeroblob(16)", "9"), ("zeroblob(32)", "x'01010101010101010101010101010101'", "NULL")] {
            assert!(dev(a, d, until).is_err(), "{a} {d} {until}");
        }
        // §6.3: one own object, a contact's read once, the old set with the key it goes with; §3.6
        let object = |id: u8, h: u8| ok(&format!("INSERT INTO beacon_object (id, manifest_version, content_hash, key_sealed, object) VALUES ({id}, 3, zeroblob({h}), x'01', x'02')"));
        let read = |a: u8, h: &str| ok(&format!("INSERT INTO beacon_read (account_id, read_ms, object_hash) VALUES (zeroblob({a}), 5, {h})"));
        let old = |v: u8, p: u8| ok(&format!("INSERT INTO beacon_old (aks_version, until_epoch, with_pub) VALUES ({v}, 9, zeroblob({p}))"));
        for r in [object(2, 32), object(1, 31), read(31, "NULL"), read(32, "zeroblob(16)"), old(1, 31)] {
            assert!(r.is_err());
        }
        for r in [object(1, 32), read(32, "NULL"), ok("UPDATE beacon_read SET object_hash = zeroblob(32)"), old(1, 32), old(2, 32), ok("INSERT INTO beacon_alert (id, manifest) VALUES (1, x'01')")] {
            r.unwrap();
        }
        for r in [object(1, 32), read(32, "NULL"), old(1, 32), ok("INSERT INTO beacon_alert (id, manifest) VALUES (2, x'01')")] {
            assert!(r.is_err());
        }
        // §2.5 step 6: a held setup, sealed, keyed by its setup id
        ok("INSERT INTO held_setup (setup_id, setup_sealed, arrived_ms) VALUES (zeroblob(16), x'01', 5)").unwrap();
        assert!(ok("INSERT INTO held_setup (setup_id, setup_sealed, arrived_ms) VALUES (zeroblob(16), x'02', 6)").is_err());
        assert!(ok("INSERT INTO held_setup (setup_id, setup_sealed, arrived_ms) VALUES (zeroblob(15), x'01', 5)").is_err());
        assert!(ok("INSERT INTO held_setup (setup_id, arrived_ms) VALUES (x'01010101010101010101010101010101', 5)").is_err());
        // M1a §5.4: a prekey record waiting for its manifest, sealed, one per (account, device)
        ok("INSERT INTO prekey_waiting (account_id, device_id, created_s, record_sealed, received_ms) VALUES (zeroblob(32), zeroblob(16), 1, x'01', 5)").unwrap();
        assert!(ok("INSERT INTO prekey_waiting (account_id, device_id, created_s, record_sealed, received_ms) VALUES (zeroblob(32), zeroblob(16), 2, x'02', 6)").is_err());
        assert!(ok("INSERT INTO prekey_waiting (account_id, device_id, created_s, record_sealed, received_ms) VALUES (zeroblob(32), zeroblob(15), 1, x'01', 5)").is_err());
        assert!(ok("INSERT INTO prekey_waiting (account_id, device_id, created_s, received_ms) VALUES (zeroblob(32), x'01010101010101010101010101010101', 1, 5)").is_err());
        for t in ["mailbox_exclude", "sync_tombstone_contact", "manifest_publish_pending", "link_setup_pending", "backup_state", "backup_heard", "backup_post", "backup_out", "backup_retag", "backup_mailbox", "restore_state", "restored_device", "rotation_unsent", "held_setup", "prekey_waiting", "identity_pending", "backup_none", "beacon_object", "beacon_read", "beacon_old", "beacon_alert"] {
            let n: i64 = c.query_row("SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1", [t], |r| r.get(0)).unwrap();
            assert_eq!(n, 1, "{t}");
        }
        // §4.6: a pair key with an own other device, sealed, one per (device, made_ms)
        ok("INSERT INTO own_pair_key (device_id, made_ms, key_sealed, confirmed) VALUES (zeroblob(16), 5, x'01', 0)").unwrap();
        ok("INSERT INTO own_pair_key (device_id, made_ms, key_sealed, confirmed) VALUES (zeroblob(16), 6, x'01', 1)").unwrap();
        for bad in [
            "INSERT INTO own_pair_key (device_id, made_ms, key_sealed, confirmed) VALUES (zeroblob(16), 5, x'02', 0)",
            "INSERT INTO own_pair_key (device_id, made_ms, key_sealed, confirmed) VALUES (zeroblob(15), 7, x'01', 0)",
            "INSERT INTO own_pair_key (device_id, made_ms, key_sealed, confirmed) VALUES (zeroblob(16), 7, x'01', 2)",
            "INSERT INTO own_pair_key (device_id, made_ms, confirmed) VALUES (zeroblob(16), 7, 0)",
            "INSERT INTO own_pair_key (device_id, made_ms, key_sealed) VALUES (zeroblob(16), 7, x'01')",
            "INSERT INTO own_pair_key (made_ms, key_sealed, confirmed) VALUES (7, x'01', 0)",
        ] {
            assert!(ok(bad).is_err(), "{bad}");
        }
        // §2.7: one copy per device at E, one in all at N
        ok("INSERT INTO history_out (device_id, th_hs, port, what, last_ms) VALUES (zeroblob(16), zeroblob(32), 1, 2, 1)").unwrap();
        ok("INSERT INTO history_out_conv (device_id, rank, conv_id) VALUES (zeroblob(16), 0, zeroblob(16))").unwrap();
        ok("INSERT INTO history_in (id, th_hs, from_device, e_node, e_node_again, hints, last_ms) VALUES (1, zeroblob(32), zeroblob(16), zeroblob(32), zeroblob(32), x'', 1)").unwrap();
        for bad in [
            "INSERT INTO history_out (device_id, th_hs, port, what, last_ms) VALUES (zeroblob(16), zeroblob(32), 1, 2, 1)",
            "UPDATE history_out SET what = 4",
            "UPDATE history_out SET seen = zeroblob(15)",
            "INSERT INTO history_in (id, th_hs, from_device, e_node, e_node_again, hints, last_ms) VALUES (2, zeroblob(32), zeroblob(16), zeroblob(32), zeroblob(32), x'', 1)",
        ] {
            assert!(ok(bad).is_err(), "{bad}");
        }
        // §4.5 (step 6b): the forwarding tables' keys and checks, and a message's ack mark
        ok("INSERT INTO forward_watch (new_device, account_id, device_id, since_ms) VALUES (zeroblob(16), zeroblob(32), zeroblob(16), 1)").unwrap();
        assert!(ok("INSERT INTO forward_watch (new_device, account_id, device_id, since_ms) VALUES (zeroblob(16), zeroblob(32), zeroblob(16), 2)").is_err());
        ok("UPDATE forward_watch SET manifest_msg = zeroblob(8), acked_ms = 3").unwrap();
        assert!(ok("UPDATE forward_watch SET manifest_msg = zeroblob(7)").is_err());
        ok("INSERT INTO forward_out (kind, to_account, to_device, conv_account, message_id, until_ms) VALUES (1, zeroblob(32), zeroblob(16), zeroblob(32), zeroblob(8), 9)").unwrap();
        for bad in [
            "INSERT INTO forward_out (kind, to_account, to_device, conv_account, message_id, until_ms) VALUES (4, zeroblob(32), zeroblob(16), zeroblob(32), zeroblob(8), 9)",
            "INSERT INTO identity_due (to_account, to_device, what) VALUES (zeroblob(32), zeroblob(16), 19)",
            "INSERT INTO identity_due (to_account, to_device, what) VALUES (zeroblob(32), zeroblob(15), 16)",
            "INSERT INTO pending_receipt (conv_id, target, kind, at_ms) VALUES (zeroblob(16), zeroblob(8), 1, 5)",
            "INSERT INTO pending_receipt (conv_id, target, kind, at_ms) VALUES (zeroblob(16), zeroblob(7), 2, 5)",
            "INSERT INTO forward_out (kind, to_account, to_device, conv_account, message_id, until_ms) VALUES (1, zeroblob(32), zeroblob(16), zeroblob(32), zeroblob(8), 10)",
            "INSERT INTO forward_out (kind, to_account, to_device, conv_account, message_id, until_ms) VALUES (2, zeroblob(32), zeroblob(15), zeroblob(32), zeroblob(8), 9)",
            "INSERT INTO forward_offer (new_device, account_id, message_id, received_ms) VALUES (zeroblob(16), zeroblob(32), zeroblob(9), 1)",
            "INSERT INTO forward_device (device_id, since_ms) VALUES (zeroblob(15), 1)",
            "INSERT INTO forward_day (id, last_ms) VALUES (2, 1)",
            "INSERT INTO link_contact_device (account_id, device_id, until_ms) VALUES (zeroblob(31), zeroblob(16), 1)",
        ] {
            assert!(ok(bad).is_err(), "{bad}");
        }
        let acked: i64 = c.query_row("SELECT count(*) FROM pragma_table_info('message') WHERE name = 'acked' AND dflt_value = '0'", [], |r| r.get(0)).unwrap();
        assert_eq!(acked, 1, "a message starts as not acked");
        let si: i64 = c.query_row("SELECT count(*) FROM pragma_table_info('message') WHERE name = 'stand_in_for' AND dflt_value IS NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(si, 1, "a message stands in for none");
        // §4.3 (step 8): an own device behind the own address key set, one row each, with a key
        ok("INSERT INTO own_aks_lag (device_id, tag_key_sealed, manifest_version) VALUES (zeroblob(16), x'01', 1)").unwrap();
        assert!(ok("INSERT INTO own_aks_lag (device_id, tag_key_sealed, manifest_version) VALUES (zeroblob(16), x'02', 1)").is_err());
        assert!(ok("INSERT INTO own_aks_lag (device_id, tag_key_sealed, manifest_version) VALUES (zeroblob(15), x'01', 1)").is_err());
        assert!(ok("INSERT INTO own_aks_lag (device_id, manifest_version) VALUES (x'01010101010101010101010101010101', 1)").is_err());
        // and one with rows to build again, one mark each
        ok("INSERT INTO own_rebuild (device_id) VALUES (zeroblob(16))").unwrap();
        assert!(ok("INSERT INTO own_rebuild (device_id) VALUES (zeroblob(16))").is_err());
        assert!(ok("INSERT INTO own_rebuild (device_id) VALUES (zeroblob(15))").is_err());
        // and what goes to it again, each thing once
        ok("INSERT INTO own_again (to_device, own_ref, until_ms) VALUES (zeroblob(16), x'01', 9)").unwrap();
        assert!(ok("INSERT INTO own_again (to_device, own_ref, until_ms) VALUES (zeroblob(16), x'01', 9)").is_err());
        assert!(ok("INSERT INTO own_again (to_device, own_ref, until_ms) VALUES (zeroblob(15), x'01', 9)").is_err());
        // M1b §3.7 rule 2: the days counted on a session, none at first, and the tick that counted
        ok("INSERT INTO session (session_id, setup_id, peer_account_id, peer_device_id, status, state_version, state_sealed, updated_ms) VALUES (zeroblob(16), zeroblob(16), zeroblob(32), zeroblob(16), 2, 2, x'01', 1)").unwrap();
        let q: Option<i64> = c.query_row("SELECT quiet_days FROM session", [], |r| r.get(0)).unwrap();
        assert_eq!(q, None);
        ok("UPDATE session SET quiet_days = 0").unwrap();
        assert!(ok("UPDATE session SET quiet_days = -1").is_err());
        // rules 1 and 7: the highest number with a peer device, and no new session owed at first
        ok("INSERT INTO session_number (account_id, device_id, highest) VALUES (zeroblob(32), zeroblob(16), 7)").unwrap();
        assert_eq!(c.query_row("SELECT renew FROM session_number", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        for bad in ["UPDATE session_number SET renew = 2", "UPDATE session_number SET highest = -1", "UPDATE session_number SET device_id = zeroblob(15)", "UPDATE session_number SET account_id = zeroblob(31)"] {
            assert!(ok(bad).is_err(), "{bad}");
        }
        // M1a §5.4: an identity object that no receipt came for, one per contact device and type
        ok("INSERT INTO identity_sent (account_id, device_id, ctype, message_id) VALUES (zeroblob(32), zeroblob(16), 17, zeroblob(8))").unwrap();
        assert_eq!(c.query_row("SELECT sends, shown FROM identity_sent", [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).unwrap(), (1, 0));
        for bad in [
            "INSERT INTO identity_sent (account_id, device_id, ctype, message_id) VALUES (zeroblob(32), zeroblob(16), 17, x'0101010101010101')",
            "INSERT INTO identity_sent (account_id, device_id, ctype, message_id) VALUES (zeroblob(32), zeroblob(16), 1, zeroblob(8))",
            "UPDATE identity_sent SET sends = 3",
            "UPDATE identity_sent SET shown = 2",
            "UPDATE identity_sent SET message_id = zeroblob(7)",
        ] {
            assert!(ok(bad).is_err(), "{bad}");
        }
        ok("INSERT INTO session_day (id, last_ms) VALUES (1, 1)").unwrap();
        assert!(ok("INSERT INTO session_day (id, last_ms) VALUES (2, 1)").is_err());
        // every new table carries `ver` (§7.1)
        for t in ["own_device", "sync_clock", "sync_lww", "sync_pending", "sync_gone", "sync_mark", "manifest_publish_pending", "link_setup_pending", "mailbox_own", "own_aks_lag", "own_rebuild", "own_again", "own_pair_key", "mailbox_exclude", "mailbox_duty", "contact_presence", "backup_state", "backup_heard", "backup_post", "backup_out", "backup_retag", "backup_mailbox", "restore_state", "restored_device", "sync_tombstone_contact", "rotation_unsent", "forward_device", "forward_watch", "forward_day", "forward_offer", "forward_out", "identity_due", "pending_receipt", "link_contact_device", "held_setup", "prekey_waiting", "session_day", "session_number", "identity_sent", "history_out", "history_out_conv", "history_in", "identity_pending", "backup_none", "beacon_object", "beacon_read", "beacon_old", "beacon_alert"] {
            let n: i64 = c.query_row(&format!("SELECT count(*) FROM pragma_table_info('{t}') WHERE name = 'ver'"), [], |r| r.get(0)).unwrap();
            assert_eq!(n, 1, "{t}");
        }
    }

    /// Migration 9 (M5c): an account from before it is refused plainly and its store left as it was;
    /// one without an account migrates.
    #[test]
    fn a_store_from_before_blocking_is_refused_plainly_and_left_untouched() {
        for v in SUITE_V2_FROM..BLOCKING_FROM {
            let mut old = Connection::open_in_memory().unwrap();
            run(&mut old, &MAIN[..v as usize]).unwrap();
            old.execute("INSERT INTO account (id, account_id, aik_pub, root_seed_sealed, display_name, created_ms) VALUES (1, zeroblob(32), zeroblob(2016), x'00', 'a', 5)", []).unwrap();
            let e = migrate(&mut old, Db::Main).unwrap_err();
            assert!(matches!(e, StoreError::RetiredStore), "{v}: {e:?}");
            assert!(e.to_string().contains("create the account again") && !e.to_string().contains("  "), "{e}");
            assert_eq!(version(&old).unwrap(), v);
            assert_eq!(old.query_row("SELECT count(*) FROM account", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
            old.execute("DELETE FROM account", []).unwrap();
            assert_eq!(migrate(&mut old, Db::Main).unwrap(), MAIN_SCHEMA_VERSION);
        }
    }

    /// Migration 9: the sync rows of the kinds whose body stands nowhere else hold it, sealed, and no
    /// other row does; the wire's kinds and no others wait for a device; a personal link alone has a
    /// secret for its copies.
    #[test]
    fn migration_9_checks_its_tables() {
        let mut c = Connection::open_in_memory().unwrap();
        run(&mut c, &MAIN[..8]).unwrap();
        c.execute("INSERT INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (zeroblob(32), 'b', 'b', 4)", []).unwrap();
        assert_eq!(run(&mut c, &MAIN[..9]).unwrap(), 9);
        let ok = |sql: &str| c.execute(sql, []).map(|_| ()).map_err(|e| format!("{sql}: {e}"));
        let lww = |kind: u8, key: &str, rest: &str, vals: &str| ok(&format!("INSERT OR REPLACE INTO sync_lww (kind, key, counter, device_id{rest}) VALUES ({kind}, {key}, 1, zeroblob(16){vals})"));
        let whole = [5u8, 23, 24, 26, 27, 28, 29, 31];
        for kind in 0..=45u8 {
            let known = matches!(kind, 1..=20 | 23..=39);
            let (rest, vals, key) = match kind {
                5 => (", blocked_ms, source", ", 7, 3", "zeroblob(56)"),
                6 => (", undoes", ", zeroblob(24)", "zeroblob(56)"),
                24 => (", stored_ms", ", 9", "x'aa'"),
                _ => ("", "", "x'aa'"),
            };
            assert_eq!(lww(kind, key, rest, vals).is_ok(), known && !whole.contains(&kind), "kind {kind} without its body");
            assert_eq!(lww(kind, key, &format!("{rest}, body_sealed"), &format!("{vals}, x'01'")).is_ok(), whole.contains(&kind), "kind {kind} with one");
            assert_eq!(ok(&format!("INSERT INTO sync_pending (to_device, kind, key) VALUES (zeroblob(16), {kind}, x'aa')")).is_ok(), known, "kind {kind} waits");
        }
        for (kind, rest, vals) in [(5, ", blocked_ms, source, body_sealed", ", 7, 4, x'01'"), (5, ", body_sealed", ", x'01'"), (24, ", body_sealed", ", x'01'"), (23, ", stored_ms, body_sealed", ", 1, x'01'")] {
            assert!(lww(kind, "zeroblob(56)", rest, vals).is_err(), "kind {kind}{rest}");
        }
        // a contact held before was invited by the user, so it counts as answered
        assert_eq!(c.query_row("SELECT unanswered FROM contact", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert!(ok("UPDATE contact SET unanswered = 2").is_err());
        let invite = |kind: u8, tag: &str, secret: &str| {
            ok(&format!("INSERT INTO invite (kind, seed_sealed, invite_tag, created_ms, expiry_min, state, min_work, bundle_sealed, key_secret_sealed) VALUES ({kind}, x'01', {tag}, 1, 0, 1, 0, x'01', {secret})"))
        };
        invite(1, "zeroblob(8)", "NULL").unwrap();
        invite(2, "x'0101010101010101'", "x'02'").unwrap();
        assert!(invite(1, "x'0202020202020202'", "x'02'").is_err(), "a one-time link has no copies");
        ok("INSERT INTO clock_latest (id, latest_ms) VALUES (1, 5)").unwrap();
        assert!(ok("INSERT INTO clock_latest (id, latest_ms) VALUES (2, 5)").is_err());
        ok("INSERT INTO clock_word (account_id, agreed_ms) VALUES (zeroblob(32), 5)").unwrap();
        assert!(ok("INSERT INTO clock_word (account_id) VALUES (zeroblob(32))").is_err());
        for t in ["sync_lww", "sync_pending", "clock_latest", "clock_word"] {
            let n: i64 = c.query_row(&format!("SELECT count(*) FROM pragma_table_info('{t}') WHERE name = 'ver'"), [], |r| r.get(0)).unwrap();
            assert_eq!(n, 1, "{t}");
        }
    }

    /// Migration 8 fills `edit_of` for the edits already stored, and only for them.
    #[test]
    fn migration_8_finds_what_stored_edits_edit() {
        let mut c = Connection::open_in_memory().unwrap();
        run(&mut c, &MAIN[..7]).unwrap();
        c.execute("INSERT INTO conversation (conv_id, kind, peer_account_id) VALUES (zeroblob(16), 1, zeroblob(32))", []).unwrap();
        // ver, ctype, sent_ms, the parents, the payload's length, the payload
        let body = |ctype: u8, parents: usize, payload: &[u8]| -> Vec<u8> {
            let mut v = vec![1, ctype, 0, 0, 0, 0, 0, 0, 0, 9, parents as u8];
            v.extend((0..parents).flat_map(|p| [0xF0 + p as u8; 8]));
            v.extend_from_slice(&(payload.len() as u16).to_be_bytes());
            v.extend_from_slice(payload);
            v
        };
        let mut rows: Vec<(u8, Vec<u8>, Option<Vec<u8>>)> = (0..5u8).map(|n| (n, body(4, usize::from(n), &[&[0xA0 + n; 8][..], b"new text"].concat()), Some(vec![0xA0 + n; 8]))).collect();
        rows.push((5, body(1, 1, b"a plain message, long enough"), None));
        rows.push((6, body(5, 1, &[6; 8]), None));
        rows.push((7, vec![1, 4], None));
        for (id, b, _) in &rows {
            c.execute(
                "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state) VALUES (zeroblob(16), ?1, zeroblob(32), zeroblob(16), 9, 9, ?2, ?3, 1)",
                rusqlite::params![&[*id; 8][..], i64::from(b[1]), b],
            )
            .unwrap();
        }
        migrate(&mut c, Db::Main).unwrap();
        for (id, _, want) in &rows {
            let got: Option<Vec<u8>> = c.query_row("SELECT edit_of FROM message WHERE message_id = ?1", [&[*id; 8][..]], |r| r.get(0)).unwrap();
            assert_eq!(&got, want, "message {id}");
        }
    }

    /// Migration 8 rebuilds the outbox for envelopes of 400 B and so that no row number is given twice:
    /// every column, check and index of the table that migrations 1 to 7 made is still there, its rows
    /// are gone (nobody reads their layout any more, M1b §6), and a deleted highest row's number
    /// doesn't come back.
    #[test]
    fn migration_8_rebuilds_the_outbox_and_gives_no_row_number_twice() {
        type Col = (String, String, bool, Option<String>, i64);
        let cols = |c: &Connection| -> Vec<Col> {
            let mut st = c.prepare("SELECT name, type, \"notnull\", dflt_value, pk FROM pragma_table_info('outbox') ORDER BY cid").unwrap();
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).unwrap().map(|r| r.unwrap()).collect()
        };
        // name and columns of each index
        let indexes = |c: &Connection| -> Vec<(String, bool, String)> {
            let mut st = c.prepare("SELECT l.name, l.\"unique\", (SELECT group_concat(name) FROM pragma_index_info(l.name)) FROM pragma_index_list('outbox') l ORDER BY l.name").unwrap();
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|r| r.unwrap()).collect()
        };
        let checks = |c: &Connection| -> usize {
            let sql: String = c.query_row("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'outbox'", [], |r| r.get(0)).unwrap();
            sql.matches("CHECK").count()
        };
        let rows = |c: &Connection, names: &[String]| -> Vec<Vec<rusqlite::types::Value>> {
            let mut st = c.prepare(&format!("SELECT {} FROM outbox ORDER BY out_id", names.join(", "))).unwrap();
            let n = names.len();
            st.query_map([], |r| (0..n).map(|i| r.get(i)).collect()).unwrap().map(|r| r.unwrap()).collect()
        };
        let insert = |c: &Connection, len: i64| c.execute("INSERT INTO outbox (envelope, created_ms) VALUES (zeroblob(?1), 5)", [len]).map(|_| c.last_insert_rowid());

        let mut c = Connection::open_in_memory().unwrap();
        run(&mut c, &MAIN[..7]).unwrap();
        let (old_cols, old_indexes, old_checks) = (cols(&c), indexes(&c), checks(&c));
        assert_eq!((old_cols.len(), old_indexes.len()), (13, 1));
        // a row with every column set, one with only what must be set, and a gap before the last
        c.execute(
            "INSERT INTO outbox (out_id, envelope, to_account, to_device, created_ms, bundle, bundle_id, ack_secret_sealed, expiry_ms, conv_id, message_id, kind, tag0) \
             VALUES (3, randomblob(408), randomblob(32), randomblob(16), 7, randomblob(480), randomblob(16), randomblob(60), 8, randomblob(16), randomblob(8), 2, randomblob(8))",
            [],
        )
        .unwrap();
        assert_eq!(insert(&c, 408).unwrap(), 4);
        c.execute("INSERT INTO outbox (out_id, envelope, created_ms) VALUES (9, zeroblob(408), 5)", []).unwrap();
        // the old table gives a deleted highest row's number again
        assert_eq!(insert(&c, 408).unwrap(), 10);
        c.execute("DELETE FROM outbox WHERE out_id = 10", []).unwrap();
        assert_eq!(insert(&c, 408).unwrap(), 10);
        let names: Vec<String> = old_cols.iter().map(|x| x.0.clone()).collect();
        assert_eq!(rows(&c, &names).len(), 4, "control");

        assert_eq!(migrate(&mut c, Db::Main).unwrap(), MAIN_SCHEMA_VERSION);
        let new_cols = cols(&c);
        assert!(old_cols.iter().all(|x| new_cols.contains(x)), "{old_cols:?} {new_cols:?}");
        assert!(indexes(&c).iter().filter(|x| old_indexes.contains(x)).count() == old_indexes.len());
        assert!(checks(&c) >= old_checks);
        assert!(rows(&c, &names).is_empty());
        assert!(c.execute("INSERT INTO outbox (envelope, created_ms) VALUES (zeroblob(408), 5)", []).is_err());
        assert!(c.execute("INSERT INTO outbox (envelope, created_ms, bundle) VALUES (zeroblob(400), 5, zeroblob(479))", []).is_err());

        assert_eq!((insert(&c, 400).unwrap(), insert(&c, 400).unwrap()), (1, 2));
        c.execute("DELETE FROM outbox WHERE out_id = 2", []).unwrap();
        assert_eq!(insert(&c, 400).unwrap(), 3);
    }

    /// Migration 8 takes the copied text out of the replies already stored (up to 64 B of the message
    /// they answer, which may be deleted), and notes what they answer. Every length of the copy, 0 to
    /// 4 parents, and a text long enough to need both bytes of the length.
    #[test]
    fn migration_8_takes_the_copied_text_out_of_stored_replies() {
        let mut c = Connection::open_in_memory().unwrap();
        run(&mut c, &MAIN[..7]).unwrap();
        c.execute("INSERT INTO conversation (conv_id, kind, peer_account_id) VALUES (zeroblob(16), 1, zeroblob(32))", []).unwrap();
        let body = |ctype: u8, parents: usize, payload: &[u8]| -> Vec<u8> {
            let mut v = vec![1, ctype, 0, 0, 0, 0, 0, 0, 0, 9, parents as u8];
            v.extend((0..parents).flat_map(|p| [0xF0 + p as u8; 8]));
            v.extend_from_slice(&(payload.len() as u16).to_be_bytes());
            v.extend_from_slice(payload);
            v
        };
        // the body before, the body after, what it answers
        type Row = (Vec<u8>, Vec<u8>, Option<Vec<u8>>);
        let mut rows: Vec<Row> = Vec::new();
        for k in 0..=64usize {
            let (target, parents) = ([k as u8; 8], k % 5);
            let text = "é\0\u{1}".repeat(1 + k * 5).into_bytes();
            let old = [&target[..], &[k as u8], &vec![b'S'; k], &text].concat();
            rows.push((body(2, parents, &old), body(2, parents, &[&target[..], &text].concat()), Some(target.to_vec())));
        }
        // no reply, a marker of a deleted one, and bodies that are not a whole reply: left as they are
        for b in [body(1, 1, b"plain, and long enough to be read"), body(5, 1, &[6; 8]), vec![1, 2], body(2, 1, &[7; 8]), body(2, 0, &[&[7u8; 8][..], &[60], b"cut"].concat())] {
            rows.push((b.clone(), b, None));
        }
        for (k, (old, ..)) in rows.iter().enumerate() {
            c.execute(
                "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state) VALUES (zeroblob(16), ?1, zeroblob(32), zeroblob(16), 9, 9, ?2, ?3, 1)",
                rusqlite::params![&(k as u64).to_be_bytes()[..], i64::from(old[1]), old],
            )
            .unwrap();
        }
        migrate(&mut c, Db::Main).unwrap();
        for (k, (_, want, target)) in rows.iter().enumerate() {
            let got: (Vec<u8>, Option<Vec<u8>>) = c.query_row("SELECT body, reply_to FROM message WHERE message_id = ?1", [&(k as u64).to_be_bytes()[..]], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            assert_eq!((&got.0, &got.1), (want, target), "row {k}");
        }
    }

    /// Relay migration 2 (M5a): an item stored at 1 is kept, with no tag; buckets gain `ver`.
    #[test]
    fn relay_migration_2_keeps_items() {
        let mut r = Connection::open_in_memory().unwrap();
        assert_eq!(run(&mut r, &RELAY[..1]).unwrap(), 1);
        r.execute("INSERT INTO bucket (bucket_id, kind, owner, quota, used) VALUES (1, 3, x'aa', 100, 0)", []).unwrap();
        r.execute("INSERT INTO item (bucket_id, item_id, rank, arrival_ms, expires_ms, bytes) VALUES (1, zeroblob(16), 0, 1, 2, x'0102')", []).unwrap();
        assert_eq!(migrate(&mut r, Db::Relay).unwrap(), 2);
        let (bytes, tag): (Vec<u8>, Option<Vec<u8>>) = r.query_row("SELECT bytes, tag FROM item", [], |x| Ok((x.get(0)?, x.get(1)?))).unwrap();
        assert_eq!((bytes, tag), (vec![1, 2], None));
        let ver: i64 = r.query_row("SELECT ver FROM bucket", [], |x| x.get(0)).unwrap();
        assert_eq!(ver, 1);
    }
}
