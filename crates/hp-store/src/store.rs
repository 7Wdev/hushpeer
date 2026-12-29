//! An installation: `vault.bin`, `hushpeer.db`, `relay.db` in one directory (M1a spec §2).

use std::fs;
use std::path::{Path, PathBuf};

use hp_crypto::labels::{STORE_COLUMN_KEY, STORE_DB_KEY, STORE_RELAY_DB_KEY};
use hp_crypto::{derive_key, SecretBytes};
use hp_platform::{KeyVault, UserAuth, VaultSlot};
use hp_wire::consts::RELAY_STORE_DEFAULT;
use hp_wire::VaultFile;
use rand_core::CryptoRng;
use rusqlite::{Connection, Transaction};

use crate::db::{self, Sync, MAIN_CACHE_KIB, RELAY_CACHE_KIB};
use crate::error::StoreError;
use crate::files::{sync_dir, write_atomic};
use crate::relay::RelayStore;
use crate::reserve;
use crate::schema::{migrate, Db};
use crate::seal::ColumnSealer;
use crate::Result;

pub const MAIN_DB: &str = "hushpeer.db";
pub const RELAY_DB: &str = "relay.db";
pub const VAULT_FILE: &str = "vault.bin";

/// The blob of a slot that holds no key (M5a §3.4). No vault makes one this short, and `vault.bin`
/// allows no empty blob, so the file's format stays as it is.
const NO_KEY: [u8; 1] = [0];

/// Minimum spacing of the checkpoints that follow deletions of key material (M1a spec §2.7).
const CHECKPOINT_SPACING_MS: u64 = 1000;

/// An open installation.
pub struct Store {
    dir: PathBuf,
    main: Connection,
    relay: RelayStore,
    sealer: ColumnSealer,
    vault_file: VaultFile,
    owed: Checkpoint,
    #[cfg(feature = "insecure-plain-for-tests")]
    pub(crate) full_for_test: bool,
}

/// The checkpoint owed after a deletion of key material (M1a spec §2.7).
struct Checkpoint {
    /// Key material may lie in the WAL: something was deleted since the last checkpoint that
    /// worked.
    owed: bool,
    /// When the last one was tried.
    last_ms: u64,
    /// Why the last one failed.
    error: Option<StoreError>,
    #[cfg(feature = "insecure-plain-for-tests")]
    fail: bool,
}

impl Checkpoint {
    /// As an installation is opened: the WAL may hold what a checkpoint that failed left there, so
    /// the first one is always owed.
    fn owed() -> Self {
        Checkpoint {
            owed: true,
            last_ms: 0,
            error: None,
            #[cfg(feature = "insecure-plain-for-tests")]
            fail: false,
        }
    }
}

/// A newly created installation in its temporary directory (C4). Fill it, then [`finalize`].
///
/// [`finalize`]: PendingStore::finalize
pub struct PendingStore {
    store: Store,
    final_dir: PathBuf,
    dmk: SecretBytes<32>,
    auk: SecretBytes<32>,
}

fn copy(k: &SecretBytes<32>) -> SecretBytes<32> {
    SecretBytes::from_array(*k.expose_secret())
}

fn temp_prefix(dir: &Path) -> Result<(PathBuf, String)> {
    let parent = dir.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")).to_path_buf();
    let name = dir.file_name().and_then(|n| n.to_str()).ok_or(StoreError::NotFound)?;
    Ok((parent, format!("{name}.creating-")))
}

/// Deletes a temporary installation directory, its vault file first: if the deletion stops
/// halfway, no vault is left next to a database (the stand-in's review of `3f48b51`).
fn remove_temp(tmp: &Path) -> Result<()> {
    match fs::remove_file(tmp.join(VAULT_FILE)) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    fs::remove_dir_all(tmp)?;
    Ok(())
}

/// Removes leftover `<dir>.creating-*` directories. They were never renamed into place, so the
/// installation never started from them; since M5a one may hold a committed account that a device
/// link left before E confirmed it (§2.5 step 4), and it is deleted all the same.
fn remove_leftovers(dir: &Path) -> Result<()> {
    let (parent, prefix) = temp_prefix(dir)?;
    let Ok(rd) = fs::read_dir(&parent) else { return Ok(()) };
    for e in rd.flatten() {
        if e.file_name().to_str().is_some_and(|n| n.starts_with(&prefix)) && e.path().is_dir() {
            remove_temp(&e.path())?;
        }
    }
    Ok(())
}

fn open_dbs(dir: &Path, dmk: &SecretBytes<32>, relay_cap: u64) -> Result<(Connection, RelayStore, ColumnSealer)> {
    let db_key: SecretBytes<32> = derive_key(&STORE_DB_KEY, dmk.expose_secret());
    let relay_key: SecretBytes<32> = derive_key(&STORE_RELAY_DB_KEY, dmk.expose_secret());
    let col_key: SecretBytes<32> = derive_key(&STORE_COLUMN_KEY, dmk.expose_secret());
    let mut main = db::open(&dir.join(MAIN_DB), Some(&db_key), Sync::Full, MAIN_CACHE_KIB)?;
    migrate(&mut main, Db::Main)?;
    let mut relay = db::open(&dir.join(RELAY_DB), Some(&relay_key), Sync::Normal, RELAY_CACHE_KIB)?;
    migrate(&mut relay, Db::Relay)?;
    Ok((main, RelayStore::new(relay, relay_cap)?, ColumnSealer::new(col_key)))
}

impl Store {
    /// Creates an installation for `dir` (which must not exist) in a temporary sibling
    /// directory, with a fresh device master key and account unlock key wrapped by `vault`.
    pub fn create(dir: &Path, vault: &mut dyn KeyVault, auth: &mut dyn UserAuth, rng: &mut dyn CryptoRng) -> Result<PendingStore> {
        if dir.exists() {
            return Err(StoreError::AlreadyExists);
        }
        remove_leftovers(dir)?;
        let (parent, prefix) = temp_prefix(dir)?;
        let mut r = [0u8; 8];
        rng.fill_bytes(&mut r);
        let mut name = prefix;
        for b in r {
            name.push_str(&format!("{b:02x}"));
        }
        let tmp = parent.join(name);
        fs::create_dir_all(&tmp)?;
        let dmk = SecretBytes::<32>::random(rng);
        let auk = SecretBytes::<32>::random(rng);
        let vault_file = VaultFile {
            device_blob: vault.wrap(VaultSlot::Device, &dmk, auth, rng)?,
            account_blob: vault.wrap(VaultSlot::Account, &auk, auth, rng)?,
        };
        write_atomic(&tmp.join(VAULT_FILE), &vault_file.encode().map_err(|_| StoreError::Corrupt("vault blob size"))?)?;
        let (main, relay, sealer) = open_dbs(&tmp, &dmk, RELAY_STORE_DEFAULT)?;
        let store = Store { dir: tmp, main, relay, sealer, vault_file, owed: Checkpoint::owed(), #[cfg(feature = "insecure-plain-for-tests")] full_for_test: false };
        Ok(PendingStore { store, final_dir: dir.to_path_buf(), dmk, auk })
    }

    /// Removes leftover `<dir>.creating-*` directories (vault file first), without creating or
    /// opening anything: for a node that starts with no account (M5a: a device link that ended
    /// between N's commit and its rename leaves one, which may hold a committed account).
    pub fn remove_leftovers_at(dir: &Path) -> Result<()> {
        remove_leftovers(dir)
    }

    /// Opens an existing installation. A failed open deletes nothing (C4).
    pub fn open(dir: &Path, vault: &mut dyn KeyVault, auth: &mut dyn UserAuth) -> Result<Store> {
        Self::open_with_cap(dir, vault, auth, RELAY_STORE_DEFAULT)
    }

    /// As [`Store::open`], with a relay-store cap other than `RELAY_STORE_DEFAULT`.
    pub fn open_with_cap(dir: &Path, vault: &mut dyn KeyVault, auth: &mut dyn UserAuth, relay_cap: u64) -> Result<Store> {
        remove_leftovers(dir)?;
        let vf_path = dir.join(VAULT_FILE);
        if !vf_path.is_file() {
            return Err(StoreError::NotFound);
        }
        let vault_file = VaultFile::decode(&fs::read(&vf_path)?).map_err(|_| StoreError::Corrupt("vault.bin"))?;
        if vault_file.device_blob == NO_KEY && vault_file.account_blob == NO_KEY {
            return Err(StoreError::Left);
        }
        let dmk = vault.unwrap(VaultSlot::Device, &vault_file.device_blob, auth)?;
        // even opening takes some room (the WAL's index): on a full disk the reserve's (§2.9)
        let (main, relay, sealer) = match open_dbs(dir, &dmk, relay_cap) {
            Err(e) if e.is_full() && reserve::give_up(dir) => open_dbs(dir, &dmk, relay_cap)?,
            r => r?,
        };
        Ok(Store { dir: dir.to_path_buf(), main, relay, sealer, vault_file, owed: Checkpoint::owed(), #[cfg(feature = "insecure-plain-for-tests")] full_for_test: false })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Read access to the main database.
    pub fn conn(&self) -> &Connection {
        &self.main
    }

    pub fn sealer(&self) -> &ColumnSealer {
        &self.sealer
    }

    pub fn relay(&mut self) -> &mut RelayStore {
        &mut self.relay
    }

    /// Runs `f` in one transaction of the main database and commits if it returns `Ok`.
    pub fn transaction<T>(&mut self, f: impl FnOnce(&Transaction<'_>, &ColumnSealer) -> Result<T>) -> Result<T> {
        self.transaction_with(f)
    }

    /// As [`Store::transaction`], for callers with their own error type.
    pub fn transaction_with<T, E: From<StoreError>>(&mut self, f: impl FnOnce(&Transaction<'_>, &ColumnSealer) -> core::result::Result<T, E>) -> core::result::Result<T, E> {
        let tx = self.main.transaction().map_err(|e| E::from(StoreError::from(e)))?;
        let out = f(&tx, &self.sealer)?;
        tx.commit().map_err(|e| E::from(StoreError::from(e)))?;
        Ok(out)
    }

    /// Unwraps the account unlock key (authentication on every use, HLD §5.2).
    pub fn unlock_account(&self, vault: &mut dyn KeyVault, auth: &mut dyn UserAuth) -> Result<SecretBytes<32>> {
        Ok(vault.unwrap(VaultSlot::Account, &self.vault_file.account_blob, auth)?)
    }

    /// The first step of a leave (M5a §3.4): replaces `vault.bin` atomically with one whose two
    /// slots hold no key. The wrapped device master key and account unlock key are gone from the
    /// file, so once this `Store` is dropped nothing of either database can be read again, the
    /// messages included. A stop before the replacement leaves the installation as it was, one
    /// after it leaves it erased; [`Store::open`] then answers `StoreError::Left`. Called again, it
    /// does the same again.
    pub fn erase_vault(&mut self) -> Result<()> {
        let empty = VaultFile { device_blob: NO_KEY.to_vec(), account_blob: NO_KEY.to_vec() };
        write_atomic(&self.dir.join(VAULT_FILE), &empty.encode().map_err(|_| StoreError::Corrupt("vault blob size"))?)?;
        self.vault_file = empty;
        Ok(())
    }

    /// Records that a committed transaction deleted key material; the next
    /// [`Store::maybe_checkpoint`] then checkpoints.
    pub fn note_key_deletion(&mut self) {
        self.owed.owed = true;
    }

    /// Checkpoints if key material was deleted and the last checkpoint is at least one second
    /// old (M1a spec §2.7). Returns whether it ran. One that fails stays owed
    /// ([`Store::checkpoint_error`]) and is no error here: what was committed before it counts.
    pub fn maybe_checkpoint(&mut self, now_ms: u64) -> bool {
        self.owed.owed && now_ms >= self.owed.last_ms.saturating_add(CHECKPOINT_SPACING_MS) && self.checkpoint_or_owe(now_ms)
    }

    /// Checkpoints now, after a committed transaction that deleted key material. Returns whether
    /// it worked; if not, it stays owed, also over a restart.
    pub fn checkpoint_or_owe(&mut self, now_ms: u64) -> bool {
        self.owed.owed = true;
        match self.checkpoint(now_ms) {
            Ok(()) => true,
            Err(e) => {
                self.owed.last_ms = now_ms;
                self.owed.error = Some(e);
                false
            }
        }
    }

    /// Why the last checkpoint failed; `None` once one worked.
    pub fn checkpoint_error(&self) -> Option<&StoreError> {
        self.owed.error.as_ref()
    }

    /// Checkpoints both databases now.
    pub fn checkpoint(&mut self, now_ms: u64) -> Result<()> {
        #[cfg(feature = "insecure-plain-for-tests")]
        if self.owed.fail {
            return Err(StoreError::Config("wal_checkpoint busy"));
        }
        db::checkpoint(&self.main)?;
        db::checkpoint(&self.relay.conn)?;
        self.owed.owed = false;
        self.owed.last_ms = now_ms;
        self.owed.error = None;
        Ok(())
    }

    /// Tests only: every checkpoint fails while `on`.
    #[cfg(feature = "insecure-plain-for-tests")]
    pub fn fail_checkpoints_for_test(&mut self, on: bool) {
        self.owed.fail = on;
    }

    /// Checkpoints and closes (M1a spec §2.7: "and on close").
    pub fn close(mut self) -> Result<()> {
        let now = self.owed.last_ms;
        self.checkpoint(now)?;
        let Store { main, relay, .. } = self;
        main.close().map_err(|(_, e)| StoreError::Sql(e))?;
        relay.conn.close().map_err(|(_, e)| StoreError::Sql(e))?;
        Ok(())
    }

    /// Test-only: an unencrypted installation (main and relay databases without a key, every other
    /// setting identical, M1a spec Q7), for the deletion tests of other crates. Exists only with the
    /// feature `insecure-plain-for-tests`, which only dev-dependencies may enable (M1a approval Q7:
    /// "must not exist in non-test builds"). Sealed columns are still sealed, with a random key.
    #[cfg(feature = "insecure-plain-for-tests")]
    pub fn create_plain_for_test(dir: &Path, rng: &mut dyn CryptoRng) -> Result<Store> {
        fs::create_dir_all(dir)?;
        let mut main = db::open(&dir.join(MAIN_DB), None, Sync::Full, MAIN_CACHE_KIB)?;
        migrate(&mut main, Db::Main)?;
        let mut relay = db::open(&dir.join(RELAY_DB), None, Sync::Normal, RELAY_CACHE_KIB)?;
        migrate(&mut relay, Db::Relay)?;
        let col_key = SecretBytes::<32>::random(rng);
        let vault_file = VaultFile { device_blob: vec![0], account_blob: vec![0] };
        Ok(Store { dir: dir.to_path_buf(), main, relay: RelayStore::new(relay, RELAY_STORE_DEFAULT)?, sealer: ColumnSealer::new(col_key), vault_file, owed: Checkpoint::owed(), #[cfg(feature = "insecure-plain-for-tests")] full_for_test: false })
    }

    /// Test-only: an unencrypted main database with every other setting identical (M1a spec Q7).
    /// Does not exist outside `cfg(test)`.
    #[cfg(test)]
    pub(crate) fn open_plain_for_test(dir: &Path) -> Result<(Connection, Connection)> {
        fs::create_dir_all(dir)?;
        let mut main = db::open(&dir.join(MAIN_DB), None, Sync::Full, MAIN_CACHE_KIB)?;
        migrate(&mut main, Db::Main)?;
        let mut relay = db::open(&dir.join(RELAY_DB), None, Sync::Normal, RELAY_CACHE_KIB)?;
        migrate(&mut relay, Db::Relay)?;
        Ok((main, relay))
    }
}

impl PendingStore {
    pub fn store(&mut self) -> &mut Store {
        &mut self.store
    }

    /// The account unlock key, available without authentication only during creation.
    pub fn auk(&self) -> &SecretBytes<32> {
        &self.auk
    }

    /// Closes the databases and deletes the temporary directory, vault file included: nothing of
    /// this installation remains (C4). For a creation that must not happen after all (M5a §2.5
    /// step 4: an `Abort` before N's rename).
    pub fn abandon(self) -> Result<()> {
        let PendingStore { store, final_dir, dmk: _, auk: _ } = self;
        let tmp = store.dir.clone();
        store.close()?;
        remove_temp(&tmp)?;
        let parent = final_dir.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        sync_dir(parent)?;
        Ok(())
    }

    /// Closes the databases, renames the temporary directory to the final one and reopens (C4).
    pub fn finalize(self) -> Result<Store> {
        let PendingStore { store, final_dir, dmk, auk: _ } = self;
        let tmp = store.dir.clone();
        let vault_file = store.vault_file.clone();
        store.close()?;
        sync_dir(&tmp)?;
        if final_dir.exists() {
            return Err(StoreError::AlreadyExists);
        }
        fs::rename(&tmp, &final_dir)?;
        let parent = final_dir.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        sync_dir(parent)?;
        let (main, relay, sealer) = open_dbs(&final_dir, &copy(&dmk), RELAY_STORE_DEFAULT)?;
        Ok(Store { dir: final_dir, main, relay, sealer, vault_file, owed: Checkpoint::owed(), #[cfg(feature = "insecure-plain-for-tests")] full_for_test: false })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hp_crypto::test_rng::TestRng;
    use hp_platform::{InMemoryVault, NoAuth};
    use rusqlite::params;

    pub(crate) fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hp-store-unit-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    fn contains(hay: &[u8], needle: &[u8]) -> bool {
        hay.windows(needle.len()).any(|w| w == needle)
    }

    fn file(dir: &Path, n: &str) -> Vec<u8> {
        fs::read(dir.join(n)).unwrap_or_default()
    }

    /// M1a spec Q7 (a): deleted key bytes are gone from the raw files after a checkpoint, and
    /// the control run with `secure_delete = OFF` finds them (so the scan can see them).
    #[test]
    fn secure_delete_removes_bytes_after_checkpoint() {
        for secure in [true, false] {
            let dir = tmpdir(if secure { "sd-on" } else { "sd-off" });
            let (main, _relay) = Store::open_plain_for_test(&dir).unwrap();
            if !secure {
                main.execute_batch("PRAGMA secure_delete = OFF;").unwrap();
            }
            let marker_key = b"SKIPPED-KEY-MARKER-0123456789abc".to_vec();
            let marker_state = b"SESSION-STATE-MARKER-0123456789".to_vec();
            main.execute(
                "INSERT INTO session (session_id, setup_id, peer_account_id, peer_device_id, status, state_version, state_sealed, updated_ms) VALUES (?1, ?1, ?2, ?3, 2, 1, ?4, 0)",
                params![[1u8; 16], [2u8; 32], [3u8; 16], marker_state],
            )
            .unwrap();
            for n in 0..50 {
                let mut k = marker_key.clone();
                k.extend_from_slice(&[n as u8; 64]);
                main.execute(
                    "INSERT INTO skipped_key (session_id, chain, epoch, n, key_sealed, expires_ms) VALUES (?1, 1, 0, ?2, ?3, 0)",
                    params![[1u8; 16], n, k],
                )
                .unwrap();
            }
            db::checkpoint(&main).unwrap();
            let before = [file(&dir, MAIN_DB), file(&dir, &format!("{MAIN_DB}-wal"))].concat();
            assert!(contains(&before, &marker_key) && contains(&before, &marker_state), "markers written");
            main.execute("DELETE FROM session WHERE session_id = ?1", params![[1u8; 16]]).unwrap(); // cascades to skipped_key
            db::checkpoint(&main).unwrap();
            let after = [file(&dir, MAIN_DB), file(&dir, &format!("{MAIN_DB}-wal"))].concat();
            assert_eq!(file(&dir, &format!("{MAIN_DB}-wal")).len(), 0, "WAL truncated");
            let found = contains(&after, &marker_key) || contains(&after, &marker_state);
            if secure {
                assert!(!found, "secure_delete on: deleted bytes still in the file");
            } else {
                assert!(found, "control run: with secure_delete off the bytes must remain visible");
            }
            drop(main);
            let _ = fs::remove_dir_all(&dir);
        }
    }

    /// M5a §3.4 step 2: once the vault is erased the open store still works (its rows are deleted
    /// next), but the account slot opens no more and no later open finds a key; what is on disk
    /// stays, and creating over it is refused as before. A second call changes nothing.
    #[test]
    fn an_erased_vault_opens_nothing_and_deletes_no_file() {
        let mut rng = TestRng::seeded(10);
        let mut vault = InMemoryVault::new(&mut rng);
        let dir = tmpdir("erase");
        let mut s = Store::create(&dir, &mut vault, &mut NoAuth, &mut rng).unwrap().finalize().unwrap();
        let before = file(&dir, VAULT_FILE);
        assert!(s.unlock_account(&mut vault, &mut NoAuth).is_ok());
        s.erase_vault().unwrap();
        let after = file(&dir, VAULT_FILE);
        let (old, new) = (VaultFile::decode(&before).unwrap(), VaultFile::decode(&after).unwrap());
        for blob in [&old.device_blob, &old.account_blob] {
            assert!(!contains(&after, &blob[blob.len() - 48..]), "no wrapped key is left in vault.bin");
        }
        assert!(!dir.join("vault.tmp").exists());
        assert!(vault.unwrap(VaultSlot::Device, &new.device_blob, &mut NoAuth).is_err() && vault.unwrap(VaultSlot::Account, &new.account_blob, &mut NoAuth).is_err());
        assert!(s.unlock_account(&mut vault, &mut NoAuth).is_err(), "nor does the open store keep the account slot");
        s.transaction(|tx, _| Ok(tx.execute("INSERT INTO blocklist (account_id, blocked_ms, source) VALUES (?1, 1, 1)", params![[7u8; 32]])?)).unwrap();
        s.erase_vault().unwrap();
        assert_eq!(file(&dir, VAULT_FILE), after);
        drop(s);
        assert!(matches!(Store::open(&dir, &mut vault, &mut NoAuth), Err(StoreError::Left)));
        assert!(dir.join(MAIN_DB).is_file() && dir.join(RELAY_DB).is_file(), "no file is deleted (C4)");
        assert!(matches!(Store::create(&dir, &mut vault, &mut NoAuth, &mut rng), Err(StoreError::AlreadyExists)));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_finalize_open_and_leftovers() {
        let mut rng = TestRng::seeded(9);
        let mut vault = InMemoryVault::new(&mut rng);
        let dir = tmpdir("create");
        let mut p = Store::create(&dir, &mut vault, &mut NoAuth, &mut rng).unwrap();
        assert!(!dir.exists(), "only the temporary directory exists before finalize");
        p.store().transaction(|tx, _| Ok(tx.execute("INSERT INTO blocklist (account_id, blocked_ms, source) VALUES (?1, 1, 1)", params![[7u8; 32]])?)).unwrap();
        let s = p.finalize().unwrap();
        assert!(dir.join(VAULT_FILE).is_file());
        drop(s);
        // a leftover temporary directory is removed on open; the installation is untouched
        let leftover = dir.with_file_name(format!("{}.creating-deadbeef", dir.file_name().unwrap().to_str().unwrap()));
        fs::create_dir_all(&leftover).unwrap();
        let s = Store::open(&dir, &mut vault, &mut NoAuth).unwrap();
        assert!(!leftover.exists());
        let n: i64 = s.conn().query_row("SELECT count(*) FROM blocklist", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
        drop(s);
        // a failed open (wrong vault) deletes nothing
        let mut other = InMemoryVault::new(&mut rng);
        assert!(Store::open(&dir, &mut other, &mut NoAuth).is_err());
        assert!(dir.join(MAIN_DB).is_file() && dir.join(VAULT_FILE).is_file());
        assert!(matches!(Store::create(&dir, &mut vault, &mut NoAuth, &mut rng), Err(StoreError::AlreadyExists)));
        let _ = fs::remove_dir_all(&dir);
    }

    /// M5a §2.5 step 4: an abandoned creation leaves nothing (no final directory, no temporary
    /// one, so no vault file either); and a start with no account sweeps leftovers without
    /// creating anything.
    #[test]
    fn an_abandoned_creation_leaves_nothing_and_leftovers_are_swept_at_start() {
        let mut rng = TestRng::seeded(10);
        let mut vault = InMemoryVault::new(&mut rng);
        let dir = tmpdir("abandon");
        let temps = |d: &Path| -> usize {
            let (parent, prefix) = temp_prefix(d).unwrap();
            fs::read_dir(parent).unwrap().flatten().filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with(&prefix))).count()
        };
        let mut p = Store::create(&dir, &mut vault, &mut NoAuth, &mut rng).unwrap();
        p.store().transaction(|tx, _| Ok(tx.execute("INSERT INTO blocklist (account_id, blocked_ms, source) VALUES (?1, 1, 1)", params![[7u8; 32]])?)).unwrap();
        assert_eq!(temps(&dir), 1);
        p.abandon().unwrap();
        assert!(!dir.exists());
        assert_eq!(temps(&dir), 0, "the temporary directory is gone");
        // a leftover from a crash between creation and rename is swept by a start with no account
        let leftover = dir.with_file_name(format!("{}.creating-0123456789abcdef", dir.file_name().unwrap().to_str().unwrap()));
        fs::create_dir_all(&leftover).unwrap();
        fs::write(leftover.join(VAULT_FILE), b"x").unwrap();
        Store::remove_leftovers_at(&dir).unwrap();
        assert!(!leftover.exists());
        assert!(!dir.exists(), "nothing is created");
        // and a creation after it works
        let p = Store::create(&dir, &mut vault, &mut NoAuth, &mut rng).unwrap();
        drop(p.finalize().unwrap());
        assert!(dir.join(VAULT_FILE).is_file());
        let _ = fs::remove_dir_all(&dir);
    }
}
