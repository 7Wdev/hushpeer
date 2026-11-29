//! Spike S5: rusqlite + bundled SQLCipher.
//!
//! Usage: sqlcipher-check [work_dir]
//!
//! 1. Functional: create a keyed database (raw 256-bit key, WAL, secure_delete), write, close,
//!    reopen with the right key (read back), with a wrong key and with no key (both must fail),
//!    and scan the database and WAL files for a plaintext marker (must be absent).
//! 2. Timings: 1 KiB row insert, autocommit (one transaction per row) and 100 rows per
//!    transaction; point read by primary key. synchronous=FULL (SQLite's default) is the
//!    reported figure; NORMAL is printed for comparison.

use std::path::{Path, PathBuf};
use std::time::Instant;

use rusqlite::{Connection, params};

const KEY: &str = "x'2DD29CA851E7B56E4697B0E1F08507293D761A05CE4D1B628663F411A8086D99'";
const WRONG_KEY: &str = "x'2DD29CA851E7B56E4697B0E1F08507293D761A05CE4D1B628663F411A8086D9A'";
const MARKER: &[u8] = b"HUSHPEER-PLAINTEXT-MARKER-7f3a";

fn open(path: &Path, key: Option<&str>) -> rusqlite::Result<Connection> {
    let c = Connection::open(path)?;
    if let Some(k) = key {
        // Raw key: 32 bytes given directly, no PBKDF2 (the key comes from the KeyVault).
        c.execute_batch(&format!("PRAGMA key = \"{k}\";"))?;
    }
    Ok(c)
}

fn configure(c: &Connection, sync: &str) -> rusqlite::Result<()> {
    let mode: String = c.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
    assert_eq!(mode, "wal");
    c.execute_batch(&format!("PRAGMA secure_delete = ON; PRAGMA synchronous = {sync};"))?;
    Ok(())
}

fn pragma(c: &Connection, p: &str) -> String {
    c.query_row(&format!("PRAGMA {p}"), [], |r| r.get::<_, rusqlite::types::Value>(0))
        .map(|v| match v {
            rusqlite::types::Value::Text(s) => s,
            rusqlite::types::Value::Integer(i) => i.to_string(),
            other => format!("{other:?}"),
        })
        .unwrap_or_else(|e| format!("<error: {e}>"))
}

fn remove_db(path: &Path) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn functional(dir: &Path) -> bool {
    let path = dir.join("s5-functional.db");
    remove_db(&path);
    let mut ok = true;
    {
        let c = open(&path, Some(KEY)).expect("open");
        configure(&c, "FULL").expect("configure");
        println!("cipher_version          = {}", pragma(&c, "cipher_version"));
        println!("cipher_provider         = {}", pragma(&c, "cipher_provider"));
        println!("cipher_provider_version = {}", pragma(&c, "cipher_provider_version"));
        println!("cipher (default)        = {}", pragma(&c, "cipher"));
        println!("cipher_page_size        = {}", pragma(&c, "cipher_page_size"));
        println!("kdf_iter                = {}", pragma(&c, "kdf_iter"));
        println!("cipher_hmac_algorithm   = {}", pragma(&c, "cipher_hmac_algorithm"));
        println!("sqlite_version          = {}", rusqlite::version());
        println!("journal_mode            = {}", pragma(&c, "journal_mode"));
        println!("secure_delete           = {}", pragma(&c, "secure_delete"));
        println!("synchronous             = {}", pragma(&c, "synchronous"));
        c.execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY, body BLOB NOT NULL);").expect("create");
        let mut body = vec![0x41u8; 1024];
        body[..MARKER.len()].copy_from_slice(MARKER);
        c.execute("INSERT INTO t (id, body) VALUES (1, ?1)", params![body]).expect("insert");
        // Keep the WAL (no checkpoint) so the scan covers it too.
        let db = std::fs::read(&path).unwrap_or_default();
        let wal = std::fs::read(format!("{}-wal", path.display())).unwrap_or_default();
        let leak = contains(&db, MARKER) || contains(&wal, MARKER);
        println!("plaintext marker in db ({} B) or wal ({} B): {}", db.len(), wal.len(), if leak { "FOUND (FAIL)" } else { "absent (ok)" });
        ok &= !leak && !wal.is_empty();
        let header_plain = db.starts_with(b"SQLite format 3\0");
        println!("db header is plain SQLite magic: {}", if header_plain { "yes (FAIL)" } else { "no (ok)" });
        ok &= !header_plain;
    }
    {
        let c = open(&path, Some(KEY)).expect("reopen");
        let body: Vec<u8> = c.query_row("SELECT body FROM t WHERE id = 1", [], |r| r.get(0)).expect("read back");
        let good = body.len() == 1024 && body.starts_with(MARKER);
        println!("reopen, right key: {}", if good { "read back ok" } else { "WRONG DATA (FAIL)" });
        ok &= good;
    }
    for (name, key) in [("wrong key", Some(WRONG_KEY)), ("no key", None)] {
        let res = open(&path, key).and_then(|c| c.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)));
        match res {
            Err(e) => println!("reopen, {name}: rejected ({e}) (ok)"),
            Ok(n) => {
                println!("reopen, {name}: OPENED, {n} schema rows (FAIL)");
                ok = false;
            }
        }
    }
    remove_db(&path);
    ok
}

fn stats(label: &str, mut v: Vec<f64>) {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let q = |p: f64| v[((v.len() - 1) as f64 * p).round() as usize];
    println!("{label:<46} median {:>9.1} µs   p10 {:>9.1}   p90 {:>9.1}   (n={})", q(0.5), q(0.1), q(0.9), v.len());
}

fn timings(dir: &Path, sync: &str, singles: usize, batches: usize, reads: usize) {
    let path = dir.join(format!("s5-timing-{sync}.db"));
    remove_db(&path);
    let c = open(&path, Some(KEY)).expect("open");
    configure(&c, sync).expect("configure");
    c.execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY, body BLOB NOT NULL);").expect("create");
    let mut body = [0u8; 1024];
    let mut id: i64 = 0;
    let fill = |id: i64, body: &mut [u8; 1024]| {
        for (i, b) in body.iter_mut().enumerate() {
            *b = (id as u8).wrapping_mul(31).wrapping_add(i as u8);
        }
    };
    // Warm-up: grow the file a little so the first measured inserts are not file creation.
    for _ in 0..20 {
        id += 1;
        fill(id, &mut body);
        c.execute("INSERT INTO t (id, body) VALUES (?1, ?2)", params![id, &body[..]]).unwrap();
    }
    let mut single = Vec::with_capacity(singles);
    {
        let mut st = c.prepare_cached("INSERT INTO t (id, body) VALUES (?1, ?2)").unwrap();
        for _ in 0..singles {
            id += 1;
            fill(id, &mut body);
            let t = Instant::now();
            st.execute(params![id, &body[..]]).unwrap();
            single.push(t.elapsed().as_secs_f64() * 1e6);
        }
    }
    let mut batch = Vec::with_capacity(batches);
    for _ in 0..batches {
        let t = Instant::now();
        c.execute_batch("BEGIN").unwrap();
        {
            let mut st = c.prepare_cached("INSERT INTO t (id, body) VALUES (?1, ?2)").unwrap();
            for _ in 0..100 {
                id += 1;
                fill(id, &mut body);
                st.execute(params![id, &body[..]]).unwrap();
            }
        }
        c.execute_batch("COMMIT").unwrap();
        batch.push(t.elapsed().as_secs_f64() * 1e6);
    }
    let n = id;
    let mut read = Vec::with_capacity(reads);
    {
        let mut st = c.prepare_cached("SELECT body FROM t WHERE id = ?1").unwrap();
        let mut x: u64 = 0x9E3779B97F4A7C15;
        for _ in 0..reads {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let k = (x % n as u64) as i64 + 1;
            let t = Instant::now();
            let b: Vec<u8> = st.query_row(params![k], |r| r.get(0)).unwrap();
            read.push(t.elapsed().as_secs_f64() * 1e6);
            assert_eq!(b.len(), 1024);
        }
    }
    println!("-- synchronous={sync}, {n} rows of 1 KiB at the end");
    stats("insert 1 KiB, autocommit (1 row / txn)", single);
    let per_row: Vec<f64> = batch.iter().map(|b| b / 100.0).collect();
    stats("insert 100 x 1 KiB in one txn (whole txn)", batch);
    stats("  same, per row", per_row);
    stats("point read by primary key (1 KiB row)", read);
    drop(c);
    remove_db(&path);
}

fn main() {
    let dir: PathBuf = std::env::args().nth(1).map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("sqlcipher-check"));
    std::fs::create_dir_all(&dir).expect("work dir");
    println!("work dir: {}", dir.display());
    println!("== functional");
    let ok = functional(&dir);
    println!("functional result: {}", if ok { "PASS" } else { "FAIL" });
    println!("== timings");
    timings(&dir, "FULL", 500, 30, 20_000);
    timings(&dir, "NORMAL", 500, 30, 20_000);
    let _ = std::fs::remove_dir(&dir);
    if !ok {
        std::process::exit(1);
    }
}
