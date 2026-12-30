//! hp-store acceptance parts of M1a (spec §2.4–§2.7, §3.3; brief item 9).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use hp_crypto::test_rng::TestRng;
use hp_platform::{FixedAuth, InMemoryVault, NoAuth, PassphraseVault};
use hp_store::sql::{params, Value};
use hp_store::{BucketKind, PutOutcome, PutPolicy, Store, StoreError, MAIN_DB, RELAY_DB, VAULT_FILE};

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hp-store-it-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    d
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// Every file of an installation directory, concatenated.
fn all_files(dir: &Path) -> Vec<u8> {
    let mut v = Vec::new();
    for e in fs::read_dir(dir).unwrap().flatten() {
        if e.path().is_file() {
            v.extend(fs::read(e.path()).unwrap());
        }
    }
    v
}

fn make(dir: &Path, vault: &mut InMemoryVault, rng: &mut TestRng) -> Store {
    Store::create(dir, vault, &mut NoAuth, rng).unwrap().finalize().unwrap()
}

#[test]
fn wrong_key_is_refused() {
    let mut rng = TestRng::seeded(1);
    let (a, b) = (tmpdir("wk-a"), tmpdir("wk-b"));
    let mut va = InMemoryVault::new(&mut rng);
    let mut vb = InMemoryVault::new(&mut rng);
    drop(make(&a, &mut va, &mut rng));
    drop(make(&b, &mut vb, &mut rng));
    // B's key on A's database file
    fs::copy(a.join(MAIN_DB), b.join(MAIN_DB)).unwrap();
    let _ = fs::remove_file(b.join(format!("{MAIN_DB}-wal")));
    let _ = fs::remove_file(b.join(format!("{MAIN_DB}-shm")));
    assert!(matches!(Store::open(&b, &mut vb, &mut NoAuth), Err(StoreError::WrongKey)));
    // A's vault does not open B's vault file
    assert!(matches!(Store::open(&b, &mut va, &mut NoAuth), Err(StoreError::Vault(_))));
    // the refused open deleted nothing
    assert!(b.join(MAIN_DB).is_file() && b.join(VAULT_FILE).is_file());
    let _ = fs::remove_dir_all(&a);
    let _ = fs::remove_dir_all(&b);
}

/// Child half of `wrong_key_writes_no_log`: runs only when the parent sets the variable.
#[test]
fn child_wrong_key_open() {
    if std::env::var_os("HP_STORE_LOG_CHILD").is_none() {
        return;
    }
    let mut rng = TestRng::seeded(2);
    let (a, b) = (tmpdir("log-a"), tmpdir("log-b"));
    let mut va = InMemoryVault::new(&mut rng);
    let mut vb = InMemoryVault::new(&mut rng);
    drop(make(&a, &mut va, &mut rng));
    drop(make(&b, &mut vb, &mut rng));
    fs::copy(a.join(MAIN_DB), b.join(MAIN_DB)).unwrap();
    let _ = fs::remove_file(b.join(format!("{MAIN_DB}-wal")));
    let _ = fs::remove_file(b.join(format!("{MAIN_DB}-shm")));
    assert!(matches!(Store::open(&b, &mut vb, &mut NoAuth), Err(StoreError::WrongKey)));
    let _ = fs::remove_dir_all(&a);
    let _ = fs::remove_dir_all(&b);
}

/// M1a spec §2.5: a wrong key produces no SQLCipher output (it logged three lines in spike S5).
#[test]
fn wrong_key_writes_no_log() {
    let exe = std::env::current_exe().unwrap();
    let out = Command::new(exe)
        .args(["--exact", "child_wrong_key_open", "--nocapture", "--test-threads=1"])
        .env("HP_STORE_LOG_CHILD", "1")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "child failed: {stdout}\n{stderr}");
    assert!(stdout.contains("1 passed"), "child did not run: {stdout}");
    for needle in ["sqlcipher", "ERROR", "CORE", "hmac"] {
        assert!(!stderr.contains(needle) && !stdout.contains(needle), "SQLCipher wrote output: {stderr}");
    }
    assert!(stderr.trim().is_empty(), "unexpected stderr: {stderr}");
}

/// The `LIBSQLITE3_FLAGS` of `.cargo/config.toml` reached the C build: `SECURE_DELETE` is a
/// compile option (it travels in the same variable as `SQLCIPHER_OMIT_DEFAULT_LOGGING`), and the
/// pragmas read back as required.
#[test]
fn compile_options_and_pragmas() {
    let mut rng = TestRng::seeded(8);
    let dir = tmpdir("opts");
    let mut vault = InMemoryVault::new(&mut rng);
    let s = make(&dir, &mut vault, &mut rng);
    let opts: Vec<String> = {
        let mut st = s.conn().prepare("PRAGMA compile_options").unwrap();
        st.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
    };
    assert!(opts.iter().any(|o| o == "SECURE_DELETE"), "compile options: {opts:?}");
    assert!(opts.iter().any(|o| o == "HAS_CODEC"), "SQLCipher codec: {opts:?}");
    let q = |sql: &str| -> String {
        match s.conn().query_row(sql, [], |r| r.get::<_, Value>(0)).unwrap() {
            Value::Text(t) => t,
            Value::Integer(i) => i.to_string(),
            other => format!("{other:?}"),
        }
    };
    assert_eq!(q("PRAGMA journal_mode"), "wal");
    assert_eq!(q("PRAGMA synchronous"), "2");
    assert_eq!(q("PRAGMA secure_delete"), "1");
    assert_eq!(q("PRAGMA cipher_provider"), "openssl");
    assert_eq!(q("PRAGMA cipher_version"), "4.20.0 community");
    println!("cipher_provider_version = {}", q("PRAGMA cipher_provider_version"));
    drop(s);
    let _ = fs::remove_dir_all(&dir);
}

/// Brief item 9: no plaintext marker in any file of the installation, sealed or not.
#[test]
fn no_plaintext_in_files() {
    let mut rng = TestRng::seeded(3);
    let dir = tmpdir("markers");
    let mut vault = InMemoryVault::new(&mut rng);
    let mut s = make(&dir, &mut vault, &mut rng);
    let name = "DISPLAYNAME-MARKER-Ω-42";
    let text = b"MESSAGE-TEXT-MARKER-the-quick-brown-fox".to_vec();
    let key = [0xC3u8; 32];
    let mut r2 = TestRng::seeded(4);
    s.transaction(|tx, seal| {
        let sealed = seal.seal(&mut r2, "own_spk", "seed_sealed", &1u32.to_be_bytes(), &key)?;
        tx.execute(
            "INSERT INTO own_spk (spk_id, created_s, record, seed_sealed) VALUES (1, 0, ?1, ?2)",
            params![vec![0u8; 4619], sealed],
        )?;
        tx.execute(
            "INSERT INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, ?2, ?2, 0)",
            params![[9u8; 32], name],
        )?;
        tx.execute("INSERT INTO conversation (conv_id, kind) VALUES (?1, 1)", params![[5u8; 16]])?;
        tx.execute(
            "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state) VALUES (?1, ?2, ?3, ?4, 0, 0, 1, ?5, 1)",
            params![[5u8; 16], [6u8; 8], [9u8; 32], [8u8; 16], text],
        )?;
        Ok(())
    })
    .unwrap();
    // scan with the WAL still holding the data, then after a checkpoint and close
    let live = all_files(&dir);
    s.close().unwrap();
    let closed = all_files(&dir);
    for bytes in [&live, &closed] {
        assert!(!contains(bytes, name.as_bytes()), "display name in a file");
        assert!(!contains(bytes, &text), "message text in a file");
        assert!(!contains(bytes, &key), "key bytes in a file");
        assert!(!contains(bytes, b"SQLite format 3"), "an unencrypted database header");
    }
    // the values are really there when opened with the key
    let s = Store::open(&dir, &mut vault, &mut NoAuth).unwrap();
    let got: String = s.conn().query_row("SELECT display_name FROM contact", [], |r| r.get(0)).unwrap();
    assert_eq!(got, name);
    let sealed: Vec<u8> = s.conn().query_row("SELECT seed_sealed FROM own_spk", [], |r| r.get(0)).unwrap();
    assert_eq!(s.sealer().open("own_spk", "seed_sealed", &1u32.to_be_bytes(), &sealed).unwrap().expose_secret(), &key);
    drop(s);
    let _ = fs::remove_dir_all(&dir);
}

/// Q7 (b): on the encrypted database, a deletion followed by the store's checkpoint leaves the row
/// gone and the WAL truncated.
#[test]
fn encrypted_delete_then_checkpoint() {
    let mut rng = TestRng::seeded(5);
    let dir = tmpdir("enc-del");
    let mut vault = InMemoryVault::new(&mut rng);
    let mut s = make(&dir, &mut vault, &mut rng);
    s.transaction(|tx, _| {
        tx.execute(
            "INSERT INTO session (session_id, setup_id, peer_account_id, peer_device_id, status, state_version, state_sealed, updated_ms) VALUES (?1, ?1, ?2, ?3, 2, 1, ?4, 0)",
            params![[1u8; 16], [2u8; 32], [3u8; 16], vec![7u8; 500]],
        )?;
        Ok(())
    })
    .unwrap();
    s.transaction(|tx, _| Ok(tx.execute("DELETE FROM session", [])?)).unwrap();
    s.note_key_deletion();
    assert!(s.maybe_checkpoint(10_000));
    assert!(!s.maybe_checkpoint(10_500), "nothing new deleted");
    s.note_key_deletion();
    assert!(!s.maybe_checkpoint(10_900), "rate limit: under one second");
    assert!(s.maybe_checkpoint(11_000));
    assert_eq!(fs::metadata(dir.join(format!("{MAIN_DB}-wal"))).map(|m| m.len()).unwrap_or(0), 0);
    let n: i64 = s.conn().query_row("SELECT count(*) FROM session", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 0);
    drop(s);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn passphrase_vault_installation() {
    let mut rng = TestRng::seeded(6);
    let dir = tmpdir("pass");
    let mut vault = PassphraseVault;
    let mut auth = FixedAuth::new("a long passphrase");
    let p = Store::create(&dir, &mut vault, &mut auth, &mut rng).unwrap();
    let s = p.finalize().unwrap();
    let auk = s.unlock_account(&mut vault, &mut auth).unwrap();
    drop(s);
    assert!(matches!(Store::open(&dir, &mut vault, &mut FixedAuth::new("wrong passphrase!")), Err(StoreError::Vault(_))));
    let s = Store::open(&dir, &mut vault, &mut auth).unwrap();
    assert_eq!(s.unlock_account(&mut vault, &mut auth).unwrap().expose_secret(), auk.expose_secret());
    drop(s);
    let _ = fs::remove_dir_all(&dir);
}

fn xorshift(x: &mut u64) -> u64 {
    *x ^= *x << 13;
    *x ^= *x >> 7;
    *x ^= *x << 17;
    *x
}

/// M1a spec §3.3: random puts over 50 buckets never break the quota invariant; the file stays
/// within the cap after VACUUM.
#[test]
fn relay_quota_property() {
    let mut rng = TestRng::seeded(7);
    let dir = tmpdir("relay");
    let mut vault = InMemoryVault::new(&mut rng);
    drop(make(&dir, &mut vault, &mut rng));
    let cap = 2 * 1024 * 1024;
    let mut s = Store::open_with_cap(&dir, &mut vault, &mut NoAuth, cap).unwrap();
    let relay = s.relay();
    let buckets: Vec<i64> = (0..50u8)
        .map(|i| relay.ensure_bucket(if i % 2 == 0 { BucketKind::Hold } else { BucketKind::InviteTag }, &[i; 8], 64 * 1024).unwrap())
        .collect();
    let mut x = 0x1234_5678_9ABC_DEF1u64;
    let (mut stored, mut rejected, mut evicted) = (0u32, 0u32, 0u32);
    let n: u64 = std::env::var("HP_RELAY_PUTS").ok().and_then(|v| v.parse().ok()).unwrap_or(100_000);
    for i in 0..n {
        let b = buckets[(xorshift(&mut x) % 50) as usize];
        let len = 100 + (xorshift(&mut x) % 900) as usize;
        let mut id = [0u8; 16];
        id[..8].copy_from_slice(&i.to_be_bytes());
        let rank = (xorshift(&mut x) % 8) as i64;
        let policy = if xorshift(&mut x).is_multiple_of(4) { PutPolicy::Reject } else { PutPolicy::EvictLowest };
        match relay.put(b, &id, rank, i, i + 50_000, &vec![0xABu8; len], policy).unwrap() {
            PutOutcome::Stored { evicted: e } => {
                stored += 1;
                evicted += e;
            }
            PutOutcome::Rejected => rejected += 1,
            PutOutcome::Duplicate => unreachable!(),
        }
        if i % 10_000 == 0 {
            relay.check_invariant().unwrap();
            relay.expire(i).unwrap();
        }
    }
    relay.check_invariant().unwrap();
    let (used, c) = relay.totals().unwrap();
    assert!(used <= c);
    assert!(rejected > 0 && evicted > 0 && stored > 0);
    // a duplicate id changes nothing
    let fresh = relay.ensure_bucket(BucketKind::Mailbox, b"dup", 4096).unwrap();
    assert!(matches!(relay.put(fresh, &[0xFF; 16], 9, 0, u64::MAX >> 2, b"x", PutPolicy::Reject).unwrap(), PutOutcome::Stored { .. }));
    assert_eq!(relay.put(fresh, &[0xFF; 16], 9, 0, u64::MAX >> 2, b"x", PutPolicy::Reject).unwrap(), PutOutcome::Duplicate);
    relay.check_invariant().unwrap();
    s.relay().vacuum().unwrap();
    s.checkpoint(0).unwrap();
    s.close().unwrap();
    let size = fs::metadata(dir.join(RELAY_DB)).unwrap().len();
    println!("relay puts {n}: stored {stored}, rejected {rejected}, evicted {evicted}; charged {used} B of cap {cap}; file {size} B");
    assert!(size <= cap + 1024 * 1024, "relay file {size} B exceeds cap + 1 MiB");
    let _ = fs::remove_dir_all(&dir);
}

/// M1a §2.9: the room kept for a full disk is random bytes, there once it is whole, and given back
/// at once.
#[test]
fn the_reserve_takes_its_room_and_gives_it_back() {
    let mut rng = TestRng::seeded(41);
    let dir = tmpdir("reserve");
    let mut vault = InMemoryVault::new(&mut rng);
    let mut s = make(&dir, &mut vault, &mut rng);
    let path = dir.join(hp_store::RESERVE_FILE);
    let len = hp_wire::consts::STORE_RESERVE;
    assert!(!s.has_reserve() && !s.free_reserve(), "none yet");
    s.make_reserve(&mut rng).unwrap();
    assert!(s.has_reserve());
    let bytes = fs::read(&path).unwrap();
    assert_eq!(bytes.len() as u64, len);
    let kinds = bytes.chunks(4096).collect::<std::collections::HashSet<_>>().len() as u64;
    assert_eq!(kinds, len / 4096, "no page twice: nothing to compress");
    assert!(s.free_reserve());
    assert!(!path.exists() && !s.has_reserve());
    // one that a stop cut off is none, and is made again
    fs::write(&path, [1u8; 100]).unwrap();
    assert!(!s.has_reserve() && !s.free_reserve());
    assert!(!path.exists());
    // no room: nothing is left of the attempt
    #[cfg(feature = "insecure-plain-for-tests")]
    {
        s.fill_disk_for_test(true);
        assert!(s.make_reserve(&mut rng).is_err_and(|e| e.is_full()));
        assert!(!path.exists());
        s.fill_disk_for_test(false);
    }
    s.make_reserve(&mut rng).unwrap();
    drop(s);
    assert!(Store::open(&dir, &mut vault, &mut NoAuth).unwrap().has_reserve(), "over a restart");
    let _ = fs::remove_dir_all(&dir);
}

/// A store whose `relay.db` holds `mib` MiB of strangers' bundles, as they come over days: between
/// them those of a mailbox, a held backup and rows of own bundles. Returns the carried bucket and the
/// ids in it.
fn with_strangers(s: &mut Store, mib: u64, mailbox_every: usize) -> (i64, Vec<[u8; 16]>) {
    use hp_store::{OwnRow, RelayOp};
    s.relay().set_cap(1 << 30).unwrap();
    let r = s.relay();
    let b = r.ensure_bucket(BucketKind::Carried, b"", 512 << 20).unwrap();
    let m = r.ensure_bucket(BucketKind::Mailbox, &[7; 32], 512 << 20).unwrap();
    let mut x = 0x1234_5678_9ABC_DEF1u64;
    let mut id = || {
        let mut v = [0u8; 16];
        v[..8].copy_from_slice(&xorshift(&mut x).to_be_bytes());
        v
    };
    let ids: Vec<[u8; 16]> = (0..(mib << 20) / 551).map(|_| id()).collect();
    let (day, blob) = (86_400_000u64, [9u8; 487]);
    for (k, part) in ids.chunks(5000).enumerate() {
        let others: Vec<[u8; 16]> = part.iter().step_by(mailbox_every).map(|_| id()).collect();
        let mut ops = Vec::new();
        for (i, item_id) in part.iter().enumerate() {
            let at = (k * 5000 + i) as u64;
            ops.push(RelayOp::Put { bucket: b, item_id, rank: 0, arrival_ms: at, expires_ms: 3 * day - at * 7919 % day, bytes: &blob });
            if i % mailbox_every == 0 {
                ops.push(RelayOp::Put { bucket: m, item_id: &others[i / mailbox_every], rank: 0, arrival_ms: at, expires_ms: 30 * day + at, bytes: &blob });
            }
        }
        assert_eq!(r.apply(&ops).unwrap(), 0);
    }
    r.apply(&[RelayOp::PutOwn(OwnRow { item_id: [3; 16], written_ms: 1, given_ms: 1, copies: 0, handed_on: true, place: 0 })]).unwrap();
    assert!(r.store_set(&[8; 32], 1 << 20, 1, day, &[1; 16], &[([4; 8], vec![5; 5000])], day, 90 * day).unwrap().0);
    s.checkpoint(0).unwrap();
    (b, ids)
}

fn len_of(dir: &Path, name: &str) -> u64 {
    fs::metadata(dir.join(name)).map_or(0, |m| m.len())
}

/// M1a §2.9: on a full disk most of what is carried for strangers goes, in one transaction with a
/// small log, and the file gives its room back. The rest of it stays: mailbox buckets, pieces of
/// backups, the rows of own bundles.
#[test]
fn what_strangers_left_goes_and_the_file_gets_smaller() {
    use hp_store::RelayOp;
    // `HP_RELAY_MIB` sets another size
    let mib: u64 = std::env::var("HP_RELAY_MIB").ok().and_then(|v| v.parse().ok()).unwrap_or(16);
    let mut rng = TestRng::seeded(43);
    let dir = tmpdir("empty");
    let mut vault = InMemoryVault::new(&mut rng);
    let mut s = make(&dir, &mut vault, &mut rng);
    // `HP_MAILBOX_EVERY`: one row of a mailbox after so many of strangers'
    let every: usize = std::env::var("HP_MAILBOX_EVERY").ok().and_then(|v| v.parse().ok()).unwrap_or(2);
    let (b, ids) = with_strangers(&mut s, mib, every);
    let before = len_of(&dir, "relay.db");
    let mailbox = s.relay().items(BucketKind::Mailbox).unwrap();
    // one of ten stays, all over the file: the pages between them must become free all the same
    let (stay, gone): (Vec<_>, Vec<_>) = ids.iter().enumerate().partition(|(i, _)| i % 10 == 9);
    let ops: Vec<RelayOp> = gone.iter().map(|(_, item_id)| RelayOp::Remove { bucket: b, item_id }).collect();
    let t = std::time::Instant::now();
    let parts = std::cell::Cell::new(0);
    let (given, r) = s.empty_relay(&ops, (4 << 20, 77), &|| parts.set(parts.get() + 1));
    assert_eq!(r.unwrap(), 0);
    assert!(parts.get() > 5, "whoever waits hears of each part: {}", parts.get());
    let after = len_of(&dir, "relay.db");
    println!("{mib} MiB: file {before} -> {after}, given {given}, {:?}", t.elapsed());
    assert_eq!((before - after, len_of(&dir, "relay.db-wal")), (given, 0), "the file itself is smaller");
    assert!(given > gone.len() as u64 * 520, "a row and its indexes: {given}");
    assert_eq!(s.relay().strangers_part().unwrap(), (stay.len() as u64 * 551, 0));
    let mut left: Vec<[u8; 16]> = s.relay().carried().unwrap().into_iter().map(|c| c.1).collect();
    left.sort_unstable();
    let mut want: Vec<[u8; 16]> = stay.iter().map(|(_, id)| **id).collect();
    want.sort_unstable();
    assert_eq!(left, want);
    assert_eq!(s.relay().items(BucketKind::Mailbox).unwrap(), mailbox);
    assert!(s.relay().piece_by_tag(&[4; 8], 1).unwrap().is_some() && s.relay().own_rows().unwrap().len() == 1);
    s.relay().check_invariant().unwrap();
    // a delete overwrites again, and the cap is there after a restart
    assert_eq!(s.relay().low_cap().unwrap(), Some((4 << 20, 77)));
    drop(s);
    let mut s = Store::open(&dir, &mut vault, &mut NoAuth).unwrap();
    assert_eq!(s.relay().low_cap().unwrap(), Some((4 << 20, 77)));
    s.relay().set_low_cap(None).unwrap();
    assert_eq!(s.relay().low_cap().unwrap(), None);
    let _ = fs::remove_dir_all(&dir);
}

/// Every step of the emptying is a commit of its own (M1a §2.9). A stop after any of them: the store
/// is whole, nothing went but what was to go, and the same removals again finish it.
#[test]
fn a_stop_between_two_parts_of_the_emptying_loses_nothing() {
    use hp_store::RelayOp;
    let mut rng = TestRng::seeded(44);
    let (dir, copy) = (tmpdir("empty-stop"), tmpdir("empty-stop-copy"));
    let mut vault = InMemoryVault::new(&mut rng);
    let mut s = make(&dir, &mut vault, &mut rng);
    let (b, ids) = with_strangers(&mut s, 4, 10);
    let mailbox = s.relay().items(BucketKind::Mailbox).unwrap();
    // the engine drops by its own order, here every second one
    let gone: std::collections::HashSet<[u8; 16]> = ids.iter().step_by(2).copied().collect();
    let ops: Vec<RelayOp> = gone.iter().map(|item_id| RelayOp::Remove { bucket: b, item_id }).chain([RelayOp::RemoveOwn { item_id: &[3; 16] }]).collect();
    let rows = s.relay().rows_of(&ops).unwrap();
    assert_eq!((rows.iter().filter(|r| r.1).count(), rows.len()), (gone.len(), ids.len() + mailbox.len() + 1));
    let mut left = ids.len();
    for part in rows.rchunks(rows.len() / 4 + 1) {
        s.relay().empty_part(part, (4 << 20, 5)).unwrap();
        left -= part.iter().filter(|r| r.1).count();
        let _ = fs::remove_dir_all(&copy);
        fs::create_dir_all(&copy).unwrap();
        for f in fs::read_dir(&dir).unwrap() {
            let f = f.unwrap();
            fs::copy(f.path(), copy.join(f.file_name())).unwrap();
        }
        let mut c = Store::open(&copy, &mut vault, &mut NoAuth).unwrap();
        c.relay().set_cap(1 << 30).unwrap();
        let r = c.relay();
        r.check_invariant().unwrap();
        assert_eq!((r.carried().unwrap().len(), r.own_rows().unwrap().len()), (left, 1));
        assert_eq!(r.low_cap().unwrap(), Some((4 << 20, 5)), "with the first part");
        assert!(r.empty(&ops, (4 << 20, 6), &|| ()).is_ok());
        r.check_invariant().unwrap();
        let held = r.carried().unwrap();
        assert!(held.len() == ids.len() - gone.len() && held.iter().all(|x| !gone.contains(&x.1)));
        assert!(r.items(BucketKind::Mailbox).unwrap() == mailbox && r.piece_by_tag(&[4; 8], 1).unwrap().is_some());
        assert_eq!((r.own_rows().unwrap().len(), r.strangers_part().unwrap().1), (0, 0));
    }
    assert_eq!(left, ids.len() - gone.len());
    let _ = (fs::remove_dir_all(&dir), fs::remove_dir_all(&copy));
}

/// The same on a disk that is really full, which `HP_SMALL_DISK` names: an empty file system of some
/// 80 MiB that the test may fill. The emptying itself finds no room; the reserve's is enough.
#[test]
#[ignore = "needs a small file system of its own (HP_SMALL_DISK)"]
fn the_reserve_has_room_to_empty_a_large_store() {
    use hp_store::RelayOp;
    let disk = PathBuf::from(std::env::var_os("HP_SMALL_DISK").expect("HP_SMALL_DISK"));
    let mib: u64 = std::env::var("HP_RELAY_MIB").ok().and_then(|v| v.parse().ok()).unwrap_or(16);
    let mut rng = TestRng::seeded(45);
    let dir = disk.join("room");
    let _ = fs::remove_dir_all(&dir);
    let mut vault = InMemoryVault::new(&mut rng);
    let mut s = make(&dir, &mut vault, &mut rng);
    let (b, ids) = with_strangers(&mut s, mib, 20);
    s.make_reserve(&mut rng).unwrap();
    let mut f = fs::File::create(disk.join("filler")).unwrap();
    for size in [1 << 20, 4096, 1] {
        while std::io::Write::write(&mut f, &vec![7u8; size]).is_ok_and(|n| n > 0) {}
    }
    let gone = ids.len() * 9 / 10;
    let ops: Vec<RelayOp> = ids[..gone].iter().map(|item_id| RelayOp::Remove { bucket: b, item_id }).collect();
    let (given, r) = s.empty_relay(&ops, (4 << 20, 77), &|| ());
    assert!(given == 0 && r.is_err_and(|e| e.is_full()), "nothing fits");
    assert_eq!(s.relay().carried().unwrap().len(), ids.len(), "and nothing is lost");
    assert!(s.free_reserve());
    let t = std::time::Instant::now();
    let (given, r) = s.empty_relay(&ops, (4 << 20, 77), &|| ());
    println!("{mib} MiB on a full disk: {given} back, {:?}", t.elapsed());
    assert_eq!(r.unwrap(), 0);
    assert!(given > gone as u64 * 487);
    s.make_reserve(&mut rng).unwrap();
    s.relay().check_invariant().unwrap();
    assert_eq!(s.relay().carried().unwrap().len(), ids.len() - gone);
    drop(f);
    let _ = (fs::remove_dir_all(&dir), fs::remove_file(disk.join("filler")));
}
