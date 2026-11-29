//! M1a benchmarks (docs/spec/M1a-store-and-identity.md §13). Printed, not gated. Lower is better
//! for every row.

use std::path::{Path, PathBuf};
use std::time::Instant;

use hp_crypto::test_rng::TestRng;
use hp_crypto::{argon2id, Argon2Profile, SecretBytes};
use hp_identity::invite::{puzzle_challenge, puzzle_eval};
use hp_platform::{FixedAuth, InMemoryVault, KeyVault, NoAuth, PassphraseVault, VaultSlot};
use hp_store::sql::params;
use hp_store::{BucketKind, PutPolicy, Store};

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn fresh(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
}

/// Runs the M1a rows; `base` is a scratch directory.
pub fn run(base: &Path) {
    println!();
    println!("M1a  identity and storage, lower is better (not gated; HLD figures where the HLD gives one)");
    println!("{:<52} {:>12}  note", "operation", "measured");
    let mut rng = TestRng::seeded(42);

    // Argon2id RequestWork: one verify = one evaluation
    let mut v = Vec::new();
    for i in 0..9u8 {
        let t = Instant::now();
        let _ = argon2id(Argon2Profile::RequestWork, &[i; 40], &[i; 16]);
        v.push(ms(t));
    }
    let eval = median(v);
    println!("{:<52} {:>9.1} ms  one request-work verify (64 MiB, t=1, p=1)", "Argon2id RequestWork evaluation", eval);

    // mint at w = 5: mean over 20 cores
    let runs = 20u32;
    let mut total_ms = 0.0;
    let mut total_evals = 0u64;
    for r in 0..runs {
        let core = format!("hp-bench mint core {r}");
        let c = puzzle_challenge(core.as_bytes());
        let t = Instant::now();
        let mut n = 0u64;
        while puzzle_eval(&c, n).unwrap_or(0) < 5 {
            n += 1;
        }
        total_ms += ms(t);
        total_evals += n + 1;
    }
    println!(
        "{:<52} {:>9.2} s   mean of {runs}, {:.1} evaluations each (expected 32); HLD §5.3: about 3 s on a phone",
        "request work mint, w = 5",
        total_ms / 1e3 / f64::from(runs),
        total_evals as f64 / f64::from(runs)
    );

    // passphrase vault unwrap (Argon2id Password profile)
    let mut pv = PassphraseVault;
    let mut auth = FixedAuth::new("benchmark passphrase");
    let key = SecretBytes::<32>::random(&mut rng);
    let blob = pv.wrap(VaultSlot::Device, &key, &mut auth, &mut rng).unwrap_or_default();
    let mut v = Vec::new();
    for _ in 0..5 {
        let t = Instant::now();
        let _ = pv.unwrap(VaultSlot::Device, &blob, &mut auth);
        v.push(ms(t));
    }
    println!("{:<52} {:>9.1} ms  Argon2id 64 MiB, t=3, p=4", "PassphraseVault unwrap", median(v));

    // database open, vault unwrap excluded (in-memory vault)
    let dir: PathBuf = base.join("hp-bench-m1a-store");
    fresh(&dir);
    let mut vault = InMemoryVault::new(&mut rng);
    let created = Store::create(&dir, &mut vault, &mut NoAuth, &mut rng).and_then(|p| p.finalize());
    let Ok(store) = created else {
        println!("store: could not create {} — skipping the store rows", dir.display());
        return;
    };
    drop(store);
    let mut v = Vec::new();
    for _ in 0..20 {
        let t = Instant::now();
        let s = Store::open(&dir, &mut vault, &mut NoAuth);
        v.push(ms(t));
        drop(s);
    }
    println!("{:<52} {:>9.2} ms  both databases, pragmas, schema check", "Store::open (in-memory vault)", median(v));

    let Ok(mut s) = Store::open(&dir, &mut vault, &mut NoAuth) else { return };
    // sealed-column write: one transaction per row (synchronous = FULL), and read + open
    let mut w = Vec::new();
    for i in 0..300u32 {
        let t = Instant::now();
        let sealed = s.sealer().seal(&mut rng, "own_spk", "seed_sealed", &i.to_be_bytes(), &[7u8; 32]).unwrap_or_default();
        let _ = s.transaction(|tx, _| {
            tx.execute("INSERT INTO own_spk (spk_id, created_s, record, seed_sealed) VALUES (?1, 0, x'00', ?2)", params![i, sealed])?;
            Ok(())
        });
        w.push(t.elapsed().as_secs_f64() * 1e6);
    }
    let mut r = Vec::new();
    for i in 0..3000u32 {
        let k = i % 300;
        let t = Instant::now();
        let sealed: Vec<u8> = s.conn().query_row("SELECT seed_sealed FROM own_spk WHERE spk_id = ?1", [k], |row| row.get(0)).unwrap_or_default();
        let _ = s.sealer().open("own_spk", "seed_sealed", &k.to_be_bytes(), &sealed);
        r.push(t.elapsed().as_secs_f64() * 1e6);
    }
    // the same writes with SQLCipher's memory wiping off, for the 20 % rule (M1a §2.4 statement 3)
    let _ = s.conn().execute_batch("PRAGMA cipher_memory_security = OFF;");
    let mut w_off = Vec::new();
    for i in 300..600u32 {
        let t = Instant::now();
        let sealed = s.sealer().seal(&mut rng, "own_spk", "seed_sealed", &i.to_be_bytes(), &[7u8; 32]).unwrap_or_default();
        let _ = s.transaction(|tx, _| {
            tx.execute("INSERT INTO own_spk (spk_id, created_s, record, seed_sealed) VALUES (?1, 0, x'00', ?2)", params![i, sealed])?;
            Ok(())
        });
        w_off.push(t.elapsed().as_secs_f64() * 1e6);
    }
    let _ = s.conn().execute_batch("PRAGMA cipher_memory_security = ON;");
    let (on, off) = (median(w), median(w_off));
    println!("{:<52} {:>9.1} µs  seal + one committed transaction (FULL)", "sealed column write", on);
    println!("{:<52} {:>9.1} µs  cipher_memory_security cost {:+.1} % (rule: report if > 20 %)", "  same, cipher_memory_security OFF", off, (on / off - 1.0) * 100.0);
    println!("{:<52} {:>9.1} µs  point read + open", "sealed column read", median(r));

    // relay put into a full bucket: every put evicts one item
    let relay = s.relay();
    let Ok(b) = relay.ensure_bucket(BucketKind::InviteTag, b"bench", 128 * 1024) else { return };
    let item = vec![0x5Au8; 480];
    let mut i: u64 = 0;
    while relay.used(b).unwrap_or(u64::MAX) + 544 <= 128 * 1024 {
        let mut id = [0u8; 16];
        id[..8].copy_from_slice(&i.to_be_bytes());
        let _ = relay.put(b, &id, 1, i, u64::MAX >> 2, &item, PutPolicy::EvictLowest);
        i += 1;
    }
    let mut v = Vec::new();
    for _ in 0..500 {
        let mut id = [0u8; 16];
        id[..8].copy_from_slice(&i.to_be_bytes());
        let t = Instant::now();
        let _ = relay.put(b, &id, 2 + i as i64, i, u64::MAX >> 2, &item, PutPolicy::EvictLowest);
        v.push(t.elapsed().as_secs_f64() * 1e6);
        i += 1;
    }
    println!("{:<52} {:>9.1} µs  480 B item, 128 KiB bucket (NORMAL)", "relay put with one eviction", median(v));
    drop(s);
    fresh(&dir);
}
