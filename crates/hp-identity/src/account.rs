//! The identity layer over `hp-store` (M1a spec §4–§8): account creation and restore, manifests,
//! prekeys, invites, requests and lanes, provisional contacts, blocking and rotation.

use std::path::Path;

use hp_crypto::{hash, mnemonic_from_seed, seed_from_mnemonic, AikPublicKey, CoverKey, CoverKind, Mnemonic, SecretBytes, XwhSecretKey};
use hp_platform::{KeyVault, UserAuth};
use hp_store::sql::{params, Connection, OptionalExtension, Transaction};
use hp_store::{open_value, seal_value, ColumnSealer, Store};
use hp_wire::consts::{
    AKS_HELD_KEYS_MAX, DEVICE_ID_LEN, KEY_ROTATION_BATCH, MAILBOXES_MAX, INVITE_LIFETIME, MAILBOX_QUOTA_PER_OWNER, OWN_ADDRESS_KEY_SET_LEN, REQUEST_INBOX_BYTES, REQUEST_INBOX_MAX, REQUEST_KNOWN_MAX, REQUEST_WORK_BASE, REUSABLE_PREKEY_GRACE,
    REUSABLE_PREKEY_ROTATION, SPK_GRACE, SPK_ROTATION, UNPROVEN_PER_ACCOUNT_MAX, XWH_PUBLIC_KEY_LEN, XWING_PUBLIC_KEY_LEN,
};
use hp_wire::{AddressKeySet, ContactRequest, OwnAddressKeySet, DeviceEntry, Invite, InviteBundle, InviteKind, InviteSeed, Manifest, RequestBody, SecretKey32};
use hp_wire::devrecord::StateItem;
use rand_core::CryptoRng;
use zeroize::Zeroize;

use crate::aks::{self, RotationState};
pub use crate::blockstore::LinkCopy;
use crate::error::{IdentityError, Result};
use crate::invite::{check_postage, open_bundle, puzzle_verify, seal_bundle, InviteSecrets};
use crate::keys::{AccountKeys, DeviceKeys};
use crate::lanes::{self, classify, FloodEvent, FloodState, Lane, TokenMatcher};
use crate::manifest::{build_manifest, decide, verify_manifest, ManifestDecision};
use crate::names::{normalize_name, skeleton};
use crate::own_again::Dropped;
use crate::prekey::{create_spk, rotation_due, verify_prekey, PrekeyOutcome};

/// One transaction with the identity error type.
pub(crate) fn txn<T>(store: &mut Store, f: impl FnOnce(&Transaction<'_>, &ColumnSealer) -> Result<T>) -> Result<T> {
    store.transaction_with(f)
}

pub(crate) fn secs(ms: u64) -> u64 {
    ms / 1000
}
fn ms_of(d: core::time::Duration) -> u64 {
    d.as_millis() as u64
}
pub(crate) fn copy32(k: &SecretBytes<32>) -> SecretBytes<32> {
    SecretBytes::from_array(*k.expose_secret())
}
fn dik_hash(dik_pub: &[u8]) -> [u8; 16] {
    hash16(dik_pub)
}

/// The first 16 bytes of `BLAKE3(b)`.
fn hash16(b: &[u8]) -> [u8; 16] {
    let h = hash(b);
    let mut o = [0u8; 16];
    o.copy_from_slice(&h[..16]);
    o
}
pub(crate) fn arr<const N: usize>(v: &[u8], what: &'static str) -> Result<[u8; N]> {
    v.try_into().map_err(|_| IdentityError::Corrupt(what))
}

/// The loaded account of one device.
pub struct Account {
    pub account_id: [u8; 32],
    pub aik_pub: AikPublicKey,
    pub device: DeviceKeys,
    pub display_name: String,
}

/// Events the identity layer raises (surfaced by `hp-api` in M3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IdentityEvent {
    ManifestConflict { account_id: [u8; 32] },
    RequestIdentityMismatch { claimed: [u8; 32] },
    InviteFlood { invite_id: i64 },
    /// An own manifest that removes a device was applied here, and it closed these open links
    /// (M5a §3.2 step 4): the single-use ones, and the reusable ones for the user to replace, as
    /// [`Revocation`] reports them on the revoker. `late_prekeys`: the own devices whose waiting
    /// prekey records the same manifest let in, as [`IdentityEvent::PrekeysAcceptedLate`] says.
    LinksClosed { revoked_invites: Vec<i64>, replaced_links: Vec<ReplacedLink>, late_prekeys: Vec<[u8; DEVICE_ID_LEN]> },
    /// A manifest just stored lists these devices of `account_id`, whose prekey records waited for
    /// it and passed its checks: their records are stored now ([`receive_prekey`]).
    PrekeysAcceptedLate { account_id: [u8; 32], devices: Vec<[u8; DEVICE_ID_LEN]> },
}

impl Account {
    /// The device entry of this device for a manifest.
    pub fn device_entry(&self, added_at: u64) -> DeviceEntry {
        DeviceEntry {
            device_id: self.device.device_id,
            dsk_pub: Box::new(*self.device.dsk.verifying_key().as_bytes()),
            dik_pub: Box::new(*self.device.dik.public_key().as_bytes()),
            added_at,
        }
    }

    /// Creates an account (M1a §4): fresh `root_seed`, device keys, manifest, SPK 1, address key
    /// set 1, all inside the temporary directory, renamed into place on success (C4).
    pub fn create(dir: &Path, vault: &mut dyn KeyVault, auth: &mut dyn UserAuth, rng: &mut dyn CryptoRng, now_ms: u64, display_name: &str) -> Result<(Store, Account)> {
        let root = SecretBytes::<32>::random(rng);
        Self::create_from_seed(dir, vault, auth, rng, now_ms, display_name, root, false)
    }

    /// Restores from the 24 words (M1a §4): same `account_id` and AIK, new device keys. Its first
    /// address key set has version `now_s`, not 1: contacts of the lost device may hold a set of
    /// this account and take only a higher one (M1a A2). The search for its backups starts here, in
    /// the same transaction (`restore_state`, M5a §6.3), so no stop loses it.
    pub fn restore(dir: &Path, words: &str, vault: &mut dyn KeyVault, auth: &mut dyn UserAuth, rng: &mut dyn CryptoRng, now_ms: u64, display_name: &str) -> Result<(Store, Account)> {
        let root = seed_from_mnemonic(words).map_err(|_| IdentityError::InvalidInput("recovery phrase"))?;
        Self::create_from_seed(dir, vault, auth, rng, now_ms, display_name, root, true)
    }

    #[allow(clippy::too_many_arguments)]
    fn create_from_seed(dir: &Path, vault: &mut dyn KeyVault, auth: &mut dyn UserAuth, rng: &mut dyn CryptoRng, now_ms: u64, display_name: &str, root: SecretBytes<32>, restored: bool) -> Result<(Store, Account)> {
        let name = normalize_name(display_name.as_bytes());
        let mut pending = Store::create(dir, vault, auth, rng)?;
        let keys = AccountKeys::derive(&root);
        let device = DeviceKeys::generate(rng, &[]);
        let account = Account { account_id: keys.account_id, aik_pub: keys.aik_pub.clone(), device, display_name: name.clone() };
        let manifest = build_manifest(&keys.aik, vec![account.device_entry(secs(now_ms))], vec![], 0, secs(now_ms), rng)?;
        let (spk_record, spk_seed) = create_spk(&account.device.dsk, account.device.device_id, 1, secs(now_ms), rng)?;
        let first = if restored { aks::next_version(0, now_ms).ok_or(IdentityError::Corrupt("address key set version"))? } else { 1 };
        let aks1 = aks::generate(first, Manifest::decode(&manifest)?.version, aks::tag_epoch(now_ms), true, 0, rng);
        let auk = copy32(pending.auk());
        let root_sealed = seal_value(&auk, rng, "account", "root_seed_sealed", &account.account_id, root.expose_secret())?;
        let store = pending.store();
        let mut seals = Vec::new();
        {
            let s = store.sealer();
            seals.push(s.seal(rng, "device_self", "dsk_seed_sealed", &account.device.device_id, account.device.dsk_seed.expose_secret())?);
            seals.push(s.seal(rng, "device_self", "dik_seed_sealed", &account.device.device_id, account.device.dik.expose_seed())?);
            seals.push(s.seal(rng, "own_spk", "seed_sealed", &1u32.to_be_bytes(), spk_seed.expose_secret())?);
            // An own row seals the own set with its `beacon_seed` (M5a §7.4); a contact's row holds
            // the 318-byte set.
            let mut a = aks1.encode()?;
            seals.push(s.seal(rng, "address_key_set", "keys_sealed", &aks_row_key(&account.account_id, first), &a)?);
            a.zeroize();
            // M5a §4.4: the key of the sync key hashes, made where root_seed is at hand
            seals.push(crate::syncstore::seal_hash_key(s, rng, &account.account_id, &root)?);
        }
        let mhash = hash(&manifest);
        txn(store, |tx, _| {
            tx.execute(
                "INSERT INTO account (id, account_id, aik_pub, root_seed_sealed, display_name, created_ms, sync_hash_key_sealed) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)",
                params![&account.account_id[..], &account.aik_pub.as_bytes()[..], root_sealed, name, now_ms as i64, seals[4]],
            )?;
            tx.execute(
                "INSERT INTO device_self (id, device_id, dsk_seed_sealed, dik_seed_sealed, created_ms) VALUES (1, ?1, ?2, ?3, ?4)",
                params![&account.device.device_id[..], seals[0], seals[1], now_ms as i64],
            )?;
            tx.execute(
                "INSERT INTO manifest (account_id, version, bytes, hash, received_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![&account.account_id[..], Manifest::decode(&manifest)?.version as i64, manifest, &mhash[..], now_ms as i64],
            )?;
            tx.execute("INSERT INTO own_spk (spk_id, created_s, record, seed_sealed) VALUES (1, ?1, ?2, ?3)", params![secs(now_ms) as i64, &spk_record[..], seals[2]])?;
            tx.execute(
                "INSERT INTO address_key_set (account_id, aks_version, manifest_version, effective_epoch, intro_permitted, keys_sealed, received_ms) VALUES (?1, ?6, ?2, ?3, 1, ?4, ?5)",
                params![&account.account_id[..], aks1.set.manifest_version as i64, aks1.set.effective_epoch as i64, seals[3], now_ms as i64, first as i64],
            )?;
            tx.execute("INSERT INTO rotation_state (id) VALUES (1)", [])?;
            if restored {
                crate::restore::begin_search(tx, now_ms)?;
            }
            Ok(())
        })?;
        let store = pending.finalize()?;
        Ok((store, account))
    }

    /// Loads the account of an open store.
    pub fn load(store: &Store) -> Result<Account> {
        let c = store.conn();
        let (account_id, aik_pub, display_name): (Vec<u8>, Vec<u8>, String) = c
            .query_row("SELECT account_id, aik_pub, display_name FROM account WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()?
            .ok_or(IdentityError::NoAccount)?;
        let (device_id, dsk_s, dik_s): (Vec<u8>, Vec<u8>, Vec<u8>) =
            c.query_row("SELECT device_id, dsk_seed_sealed, dik_seed_sealed FROM device_self WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        let device_id: [u8; 16] = arr(&device_id, "device_id")?;
        let s = store.sealer();
        let dsk_seed = s.open_array::<64>("device_self", "dsk_seed_sealed", &device_id, &dsk_s)?;
        let dik_seed = s.open_array::<32>("device_self", "dik_seed_sealed", &device_id, &dik_s)?;
        let aik_pub = AikPublicKey::from_bytes(&arr(&aik_pub, "aik_pub")?).map_err(|_| IdentityError::Corrupt("aik_pub"))?;
        Ok(Account { account_id: arr(&account_id, "account_id")?, aik_pub, device: DeviceKeys::from_parts(device_id, dsk_seed, dik_seed), display_name })
    }

    /// `root_seed`, unsealed with the account unlock key (user authentication, HLD §5.2).
    pub fn root_seed(&self, store: &Store, vault: &mut dyn KeyVault, auth: &mut dyn UserAuth) -> Result<SecretBytes<32>> {
        let auk = store.unlock_account(vault, auth)?;
        let sealed: Vec<u8> = store.conn().query_row("SELECT root_seed_sealed FROM account WHERE id = 1", [], |r| r.get(0))?;
        let v = open_value(&auk, "account", "root_seed_sealed", &self.account_id, &sealed)?;
        SecretBytes::from_slice(v.expose_secret()).ok_or(IdentityError::Corrupt("root_seed"))
    }

    /// The 24 words (needs authentication).
    pub fn phrase(&self, store: &Store, vault: &mut dyn KeyVault, auth: &mut dyn UserAuth) -> Result<Mnemonic> {
        Ok(mnemonic_from_seed(&self.root_seed(store, vault, auth)?))
    }

    /// The AIK (needs authentication; used only to change the manifest).
    pub fn aik(&self, store: &Store, vault: &mut dyn KeyVault, auth: &mut dyn UserAuth) -> Result<AccountKeys> {
        let keys = AccountKeys::derive(&self.root_seed(store, vault, auth)?);
        if keys.account_id != self.account_id {
            return Err(IdentityError::Corrupt("root_seed does not match the account"));
        }
        Ok(keys)
    }
}

pub(crate) fn aks_row_key(account_id: &[u8; 32], version: u64) -> Vec<u8> {
    aks_row_key_from(account_id, version, None)
}

/// The row key of an `address_key_set` row: `account_id ‖ u64_be(aks_version)`, then the sending
/// device of a contact's set stored with one (step 6a, A2: such sets are keyed by sending device
/// too, so two rows can share a version and each must open only in its own row).
pub(crate) fn aks_row_key_from(account_id: &[u8; 32], version: u64, from: Option<&[u8; DEVICE_ID_LEN]>) -> Vec<u8> {
    let mut k = account_id.to_vec();
    k.extend_from_slice(&version.to_be_bytes());
    if let Some(d) = from {
        k.extend_from_slice(d);
    }
    k
}

// ------------------------------------------------------------------------------------ manifests

/// The stored manifest of `account_id`.
pub fn load_manifest(store: &Store, account_id: &[u8; 32]) -> Result<Option<(Manifest, Vec<u8>)>> {
    load_manifest_in(store.conn(), account_id)
}

pub(crate) fn load_manifest_in(conn: &Connection, account_id: &[u8; 32]) -> Result<Option<(Manifest, Vec<u8>)>> {
    let b: Option<Vec<u8>> = conn.query_row("SELECT bytes FROM manifest WHERE account_id = ?1", [&account_id[..]], |r| r.get(0)).optional()?;
    match b {
        None => Ok(None),
        Some(b) => Ok(Some((Manifest::decode(&b)?, b))),
    }
}

fn delete_device_state(tx: &Transaction<'_>, account_id: &[u8; 32], device_id: &[u8; DEVICE_ID_LEN]) -> Result<()> {
    tx.execute("DELETE FROM prekey WHERE account_id = ?1 AND device_id = ?2", params![&account_id[..], &device_id[..]])?;
    tx.execute("DELETE FROM prekey_waiting WHERE account_id = ?1 AND device_id = ?2", params![&account_id[..], &device_id[..]])?;
    tx.execute("DELETE FROM session WHERE peer_account_id = ?1 AND peer_device_id = ?2", params![&account_id[..], &device_id[..]])?;
    tx.execute("DELETE FROM session_number WHERE account_id = ?1 AND device_id = ?2", params![&account_id[..], &device_id[..]])?;
    tx.execute("DELETE FROM identity_sent WHERE account_id = ?1 AND device_id = ?2", params![&account_id[..], &device_id[..]])?;
    // nothing more is sent to it: what is still queued goes too (for a stolen device, the messages
    // written just before the theft was known; Stand-in's review of step 5, finding 2)
    tx.execute("DELETE FROM outbox WHERE to_account = ?1 AND to_device = ?2", params![&account_id[..], &device_id[..]])?;
    // an own device's label and last sight go with it (M5a §3.2), and only the own account's: a
    // contact knows our device ids from our manifest and could list and drop one of them
    tx.execute("DELETE FROM own_device WHERE device_id = ?1 AND EXISTS (SELECT 1 FROM account WHERE account_id = ?2)", params![&device_id[..], &account_id[..]])?;
    // and the old key kept for it, if it was behind the own address key set (`aks_lag`)
    tx.execute("DELETE FROM own_aks_lag WHERE device_id = ?1 AND EXISTS (SELECT 1 FROM account WHERE account_id = ?2)", params![&device_id[..], &account_id[..]])?;
    tx.execute("DELETE FROM own_rebuild WHERE device_id = ?1 AND EXISTS (SELECT 1 FROM account WHERE account_id = ?2)", params![&device_id[..], &account_id[..]])?;
    tx.execute("DELETE FROM own_again WHERE to_device = ?1 AND EXISTS (SELECT 1 FROM account WHERE account_id = ?2)", params![&device_id[..], &account_id[..]])?;
    // so do the sync ops still waiting for it (M5a §4.4; Stand-in's review of 6b, point 4), also
    // only the own account's
    tx.execute("DELETE FROM sync_pending WHERE to_device = ?1 AND EXISTS (SELECT 1 FROM account WHERE account_id = ?2)", params![&device_id[..], &account_id[..]])?;
    // and the history copy with it (M5a §2.7), whichever end it was
    crate::devlink::drop_copies(tx, account_id, device_id)?;
    // and its last backup post (M5a §6.1; orch): it must not stay the highest one known
    tx.execute("DELETE FROM backup_post WHERE device_id = ?1 AND EXISTS (SELECT 1 FROM account WHERE account_id = ?2)", params![&device_id[..], &account_id[..]])?;
    // and its marks on the Unblock rows, which no longer wait for it (M5a §4.3, Q-S19)
    tx.execute("DELETE FROM sync_mark WHERE to_device = ?1 AND EXISTS (SELECT 1 FROM account WHERE account_id = ?2)", params![&device_id[..], &account_id[..]])?;
    Ok(())
}

/// A statement that the caller adds to the transaction that applies a received object: the
/// identity op's own transaction (M5a §7.7, `identity_pending`, the main commit and the identity
/// ops). It runs inside the transaction that stores what the object changes, so it is committed
/// with that change or not at all. When the object changes nothing (a duplicate, a record not
/// newer, a refused object) it does not run, and the caller ends the op in a transaction of its
/// own.
pub type InApply<'a> = Option<&'a dyn Fn(&Transaction<'_>) -> core::result::Result<(), hp_store::sql::Error>>;

fn in_apply(tx: &Transaction<'_>, then: InApply<'_>) -> Result<()> {
    if let Some(f) = then {
        f(tx)?;
    }
    Ok(())
}

/// What waits of an account that is blocked or removed goes, in that transaction (M5a §7.7,
/// `identity_pending`): applied at a later start, an address key set would make it a contact again.
/// While a join under way goes on (a removal by a contact that opened a new invite of it), what the
/// join waits for stays; the mailbox objects go in any case. The rows of contact requests name no
/// account; their sessions are gone with the contact.
pub(crate) fn drop_pending(tx: &Transaction<'_>, account_id: &[u8; 32]) -> Result<()> {
    tx.execute(
        "DELETE FROM identity_pending WHERE peer = ?1 AND (op IN (4, 5) OR NOT EXISTS (SELECT 1 FROM joining WHERE inviter_account = ?1))",
        [&account_id[..]],
    )?;
    Ok(())
}

/// `slot`'s mailbox is asked with a new key: an answer of it that still waits (M5a §7.7) answers an
/// ask before this one, and goes.
pub(crate) fn asked_anew(tx: &Transaction<'_>, slot: u8) -> Result<()> {
    tx.execute(
        "DELETE FROM identity_pending WHERE op = 4 AND ctype = ?2 AND peer = (SELECT account_id FROM mailbox_own WHERE slot = ?1)",
        params![slot, i64::from(hp_wire::session::ctype::MAILBOX_ANSWER)],
    )?;
    Ok(())
}

/// Stores manifest `m` (`bytes`, already verified) over `old`, as `Store { removed }` decided
/// (M1a §5.3), with what follows for any account: the state of each removed device goes, and the
/// prekey records that waited for a manifest listing their device are checked (M1a §5.4). For a
/// contact (`contact`), its sets that waited on a newer manifest than the one held until now go
/// when this one does not list their sender, also those its version reaches: the version only
/// makes a set usable once its sender is still listed (step 6a); the rest of the waiting sets that
/// it reaches become usable. Returns the devices whose records were stored.
#[allow(clippy::too_many_arguments)]
fn store_manifest_in(tx: &Transaction<'_>, sealer: &ColumnSealer, m: &Manifest, bytes: &[u8], old: Option<&Manifest>, removed: &[[u8; DEVICE_ID_LEN]], contact: bool, now_ms: u64) -> Result<Vec<[u8; DEVICE_ID_LEN]>> {
    tx.execute(
        "INSERT INTO manifest (account_id, version, bytes, hash, received_ms) VALUES (?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT (account_id) DO UPDATE SET version = excluded.version, bytes = excluded.bytes, hash = excluded.hash, received_ms = excluded.received_ms",
        params![&m.account_id[..], m.version as i64, bytes, &hash(bytes)[..], now_ms as i64],
    )?;
    for dev in removed {
        delete_device_state(tx, &m.account_id, dev)?;
    }
    let late = check_waiting_prekeys(tx, sealer, m, now_ms)?;
    if contact {
        name_owed_devices(tx, &m.account_id, m.devices.iter().map(|d| &d.device_id))?;
        if let Some(old) = old {
            drop_unlisted_waiting(tx, &m.account_id, old.version, &m.devices)?;
        }
        prune_contact_sets(tx, sealer, &m.account_id)?;
    }
    Ok(late)
}

/// Another manifest of the same version (Q8): the stored one stays, this one is kept as evidence.
fn note_conflict_in(tx: &Transaction<'_>, m: &Manifest, bytes: &[u8], now_ms: u64) -> Result<()> {
    tx.execute(
        "INSERT OR IGNORE INTO manifest_conflict (account_id, version, bytes, received_ms) VALUES (?1, ?2, ?3, ?4)",
        params![&m.account_id[..], m.version as i64, bytes, now_ms as i64],
    )?;
    Ok(())
}

/// What a contact's `ContactAdded` from an own device took from what this device had of that
/// contact (M5a §4.2, opkinds; the lead's review, 8005459154), for the node, which holds the same
/// in memory: sessions, rows not yet in the outbox, bundles in the router.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContactNews {
    pub account: [u8; 32],
    /// The contact's devices that the manifest dropped.
    pub removed: Vec<[u8; DEVICE_ID_LEN]>,
    /// The bundles built for the devices that went, whose outbox rows are deleted.
    pub bundles: Vec<[u8; 16]>,
}

/// The bundles built for `devices` of `account_id`.
fn bundles_for(tx: &Transaction<'_>, account_id: &[u8; 32], devices: &[[u8; DEVICE_ID_LEN]]) -> Result<Vec<[u8; 16]>> {
    let mut st = tx.prepare("SELECT to_device, bundle_id FROM outbox WHERE to_account = ?1 AND bundle_id IS NOT NULL")?;
    let rows: Vec<(Option<Vec<u8>>, Vec<u8>)> = st.query_map([&account_id[..]], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<core::result::Result<_, _>>()?;
    let named = |d: &Option<Vec<u8>>| devices.iter().any(|x| d.as_deref() == Some(&x[..]));
    rows.iter().filter(|(d, _)| named(d)).map(|(_, b)| arr(b, "outbox.bundle_id")).collect()
}

/// The manifest inside a `ContactAdded` (M5a §4.2), in the op's transaction: it goes through the
/// same steps as one from the contact itself ([`accept_manifest`]), since the contact's own copy
/// is only a duplicate afterwards. An older one, or one that revives a revoked device, changes
/// nothing: the one here stands. The caller stores the contact's row, and the driver then checks
/// the claims to be this account against what stands ([`settle_claims`]).
pub(crate) fn take_added_manifest_in(tx: &Transaction<'_>, sealer: &ColumnSealer, m: &Manifest, bytes: &[u8], now_ms: u64) -> Result<(ContactNews, Vec<[u8; DEVICE_ID_LEN]>)> {
    let acc = m.account_id;
    let mut news = ContactNews { account: acc, ..Default::default() };
    let stored = load_manifest_in(tx, &acc)?;
    let decision = match decide(stored.as_ref().map(|(m, b)| (m, b.as_slice())), m, bytes) {
        Ok(d) => Some(d),
        Err(IdentityError::StaleVersion { .. } | IdentityError::RevivedDevice) => None,
        Err(e) => return Err(e),
    };
    let mut late = Vec::new();
    match &decision {
        Some(ManifestDecision::Store { removed }) => {
            news.bundles = bundles_for(tx, &acc, removed)?;
            late = store_manifest_in(tx, sealer, m, bytes, stored.as_ref().map(|(m, _)| m), removed, true, now_ms)?;
            news.removed.clone_from(removed);
        }
        Some(ManifestDecision::Conflict) => note_conflict_in(tx, m, bytes, now_ms)?,
        Some(ManifestDecision::Duplicate) | None => {}
    }
    Ok((news, late))
}

/// Verifies and accepts a received (or own) manifest (M1a §5.2, §5.3).
pub fn accept_manifest(store: &mut Store, bytes: &[u8], expected: Option<&[u8; 32]>, now_ms: u64) -> Result<(ManifestDecision, Option<IdentityEvent>)> {
    accept_manifest_with(store, bytes, expected, None, now_ms, None, |_| Ok(()))
}

/// As [`accept_manifest`], with `then` in the transaction that stores the manifest (or records
/// the conflict).
pub fn accept_manifest_in(store: &mut Store, bytes: &[u8], expected: Option<&[u8; 32]>, now_ms: u64, then: InApply<'_>) -> Result<(ManifestDecision, Option<IdentityEvent>)> {
    accept_manifest_with(store, bytes, expected, None, now_ms, then, |_| Ok(()))
}

/// E at a link's commit point (M5a §2.5 step 5): accepts the new own manifest, which adds
/// `linked` (N), as [`accept_manifest`], except that N is marked only on the `Unblock` rows it did
/// not get in `sent`, the state stream E sent it (orch, 2026-12-17: N holds exactly E's kind 6
/// rows then, so E adds no mark for N on them; a row stored or replaced here since the export is
/// marked). Refused if the manifest is not the own account's or does not list N.
pub fn accept_linked_manifest(store: &mut Store, bytes: &[u8], linked: &[u8; DEVICE_ID_LEN], sent: &[StateItem], now_ms: u64) -> Result<(ManifestDecision, Option<IdentityEvent>)> {
    accept_linked_manifest_with(store, bytes, linked, sent, now_ms, |_| Ok(()))
}

/// [`accept_linked_manifest`], with `also` in the same transaction: what else E's commit point
/// writes (the publish mark, N's prekey record and label), so a stop never leaves one without the
/// other. `also` runs only when the manifest is stored ([`ManifestDecision::Store`]); its error
/// undoes everything.
pub fn accept_linked_manifest_with(
    store: &mut Store,
    bytes: &[u8],
    linked: &[u8; DEVICE_ID_LEN],
    sent: &[StateItem],
    now_ms: u64,
    also: impl FnOnce(&Transaction<'_>) -> Result<()>,
) -> Result<(ManifestDecision, Option<IdentityEvent>)> {
    let own: Vec<u8> = store.conn().query_row("SELECT account_id FROM account WHERE id = 1", [], |r| r.get(0))?;
    let own: [u8; 32] = arr(&own, "account_id")?;
    if !verify_manifest(bytes, Some(&own))?.devices.iter().any(|d| d.device_id == *linked) {
        return Err(IdentityError::InvalidInput("the manifest does not list the linked device"));
    }
    accept_manifest_with(store, bytes, Some(&own), Some((linked, sent)), now_ms, None, also)
}

pub(crate) fn accept_manifest_with(
    store: &mut Store,
    bytes: &[u8],
    expected: Option<&[u8; 32]>,
    linked: Option<(&[u8; DEVICE_ID_LEN], &[StateItem])>,
    now_ms: u64,
    then: InApply<'_>,
    also: impl FnOnce(&Transaction<'_>) -> Result<()>,
) -> Result<(ManifestDecision, Option<IdentityEvent>)> {
    let m = verify_manifest(bytes, expected)?;
    let stored = load_manifest(store, &m.account_id)?;
    let d = decide(stored.as_ref().map(|(m, b)| (m, b.as_slice())), &m, bytes)?;
    let mut event = None;
    match &d {
        ManifestDecision::Store { removed } => {
            let (late, closed) = txn(store, |tx, sealer| {
                let own: Option<Vec<u8>> = tx.query_row("SELECT account_id FROM account WHERE id = 1", [], |r| r.get(0)).optional()?;
                let contact = own.as_deref() != Some(&m.account_id[..]);
                let late = store_manifest_in(tx, sealer, &m, bytes, stored.as_ref().map(|(m, _)| m), removed, contact, now_ms)?;
                if contact {
                    also(tx)?;
                    // M5a §4.1 (opkinds): a contact complete now goes to the own other devices, and
                    // so do the records that waited, as records accepted at once would have
                    crate::syncstore::contact_changed_in(tx, sealer, &m.account_id, &late, now_ms)?;
                    in_apply(tx, then)?;
                    return Ok((late, None));
                } else if let Some((old, _)) = &stored {
                    // an own device linked since: it must show it holds every Unblock row here
                    // before one shrinks (M5a §4.3, Q-S19)
                    let me: Option<Vec<u8>> = tx.query_row("SELECT device_id FROM device_self WHERE id = 1", [], |r| r.get(0)).optional()?;
                    for d in m.devices.iter().filter(|d| !old.devices.iter().any(|o| o.device_id == d.device_id)) {
                        match linked {
                            _ if me.as_deref() == Some(&d.device_id[..]) => {}
                            // E, linking N: N holds the rows it got (orch, 2026-12-17)
                            Some((n, sent)) if *n == d.device_id => crate::syncstore::mark_linked_here(tx, n, sent)?,
                            _ => crate::syncstore::mark_linked(tx, &d.device_id)?,
                        }
                    }
                }
                // the pair keys of an own device that is gone, all of them if it is this one (M5a §4.6)
                if own.as_deref() == Some(&m.account_id[..]) {
                    crate::pair::drop_unlisted(tx, &m)?;
                }
                also(tx)?;
                in_apply(tx, then)?;
                // an own manifest that removes a device (§3.2 step 4; orch 7812318125 and
                // 7812439098): the removed device's open links and this device's own are closed
                if own.is_some() && !removed.is_empty() {
                    let closed = crate::syncstore::links_closed_by_removal_in(tx, removed, now_ms)?;
                    return Ok((late, closed));
                }
                Ok((late, None))
            })?;
            if !removed.is_empty() {
                store.note_key_deletion();
            }
            event = match closed {
                Some((revoked_invites, replaced_links)) => Some(IdentityEvent::LinksClosed { revoked_invites, replaced_links, late_prekeys: late }),
                None if !late.is_empty() => Some(IdentityEvent::PrekeysAcceptedLate { account_id: m.account_id, devices: late }),
                None => None,
            };
        }
        ManifestDecision::Duplicate => {}
        ManifestDecision::Conflict => {
            txn(store, |tx, _| {
                note_conflict_in(tx, &m, bytes, now_ms)?;
                in_apply(tx, then)
            })?;
            event = Some(IdentityEvent::ManifestConflict { account_id: m.account_id });
        }
    }
    Ok((d, event))
}

// ------------------------------------------------------------------------------------- prekeys

/// Own SPK rotation (M1a §5.4): rotates when due and deletes seeds past their grace. Returns the
/// new record to distribute, if one was made. The rotation's transaction marks the new prekey as
/// unsent (`rotation_unsent`): the caller sends [`unsent_prekey`] until the commit that writes its
/// outbox rows clears the mark ([`clear_unsent`]), so a stop in between loses nothing.
pub fn spk_tick(store: &mut Store, account: &Account, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Option<Vec<u8>>> {
    let newest: Option<(u32, u64)> =
        store.conn().query_row("SELECT spk_id, created_s FROM own_spk ORDER BY spk_id DESC LIMIT 1", [], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64))).optional()?;
    let mut out = None;
    if let Some((id, created)) = newest
        && rotation_due(created, secs(now_ms), SPK_ROTATION.as_secs()).rotate
    {
        {
            let new_id = id.checked_add(1).ok_or(IdentityError::Corrupt("spk_id"))?;
            let (rec, seed) = create_spk(&account.device.dsk, account.device.device_id, new_id, secs(now_ms), rng)?;
            let sealed = store.sealer().seal(rng, "own_spk", "seed_sealed", &new_id.to_be_bytes(), seed.expose_secret())?;
            txn(store, |tx, _| {
                tx.execute(
                    "UPDATE own_spk SET superseded_ms = ?1, delete_after_ms = ?2 WHERE spk_id = ?3",
                    params![now_ms as i64, (now_ms + ms_of(SPK_GRACE)) as i64, id],
                )?;
                let used: Option<u32> = tx
                    .query_row("SELECT spk_id FROM own_spk WHERE created_s <= ?1 ORDER BY created_s DESC, spk_id DESC LIMIT 1", [latest_not_ahead_s(now_ms)], |r| r.get(0))
                    .optional()?;
                if let Some(used) = used {
                    tx.execute(
                        "UPDATE own_spk SET superseded_ms = coalesce(superseded_ms, ?1), delete_after_ms = ?2 WHERE spk_id = ?3",
                        params![now_ms as i64, (now_ms + ms_of(SPK_GRACE)) as i64, used],
                    )?;
                    // Stand-in's review of 6a, point 1: an older prekey that peers still use (the
                    // clock ran slow) opens setups for its full grace from now, so the rows of
                    // the setups that may name it last as long, plus the skew. A row does not
                    // say which prekey its setup named, so every row with a deadline is kept so
                    // long; none is kept shorter.
                    if used != id {
                        tx.execute(
                            "UPDATE seen_setup SET until_ms = max(until_ms, ?1) WHERE until_ms > 0",
                            [(now_ms + ms_of(SPK_GRACE) + hp_wire::consts::PREKEY_FUTURE_SKEW.as_millis() as u64) as i64],
                        )?;
                    }
                }
                tx.execute("INSERT INTO own_spk (spk_id, created_s, record, seed_sealed) VALUES (?1, ?2, ?3, ?4)", params![new_id, secs(now_ms) as i64, &rec[..], sealed])?;
                mark_unsent(tx, "spk_id", i64::from(new_id))?;
                // M1b C3: a setup accepted until now named the prekey just superseded or the one
                // before it (the session layer opens no other), so its `seen_setup` row may go
                // once this prekey is deleted, plus the skew. A row written later (`until_ms` 0)
                // may name the new prekey and waits for the next rotation. Every error here
                // keeps a row longer, never shorter.
                tx.execute(
                    "UPDATE seen_setup SET until_ms = ?1 WHERE until_ms = 0",
                    [(now_ms + ms_of(SPK_GRACE) + hp_wire::consts::PREKEY_FUTURE_SKEW.as_millis() as u64) as i64],
                )?;
                Ok(())
            })?;
            out = Some(rec.to_vec());
        }
    }
    let n = txn(store, |tx, _| {
        clamp_deadlines(tx, "own_spk", now_ms, ms_of(SPK_GRACE))?;
        // peers' records that waited for their manifest for SPK_ROTATION (M1a §5.4)
        expire_waiting_prekeys(tx, now_ms)?;
        tx.execute("DELETE FROM seen_setup WHERE until_ms > 0 AND until_ms <= ?1", [now_ms as i64])?;
        Ok(tx.execute("DELETE FROM own_spk WHERE delete_after_ms IS NOT NULL AND delete_after_ms <= ?1", [now_ms as i64])?)
    })?;
    if n > 0 {
        store.note_key_deletion();
    }
    Ok(out)
}

/// The latest `created_s` that peers accept as not from the future (M1a §5.4, step 6: at most
/// `PREKEY_FUTURE_SKEW` ahead, as `due::ahead`).
///
/// On every rotation, the held prekey that peers use gets its full grace from now, whatever
/// deadline it had (Stand-in's review of the upkeep, B2). Peers keep the record with the latest
/// `created_s` and ignore an older one, so that is the held prekey with the latest `created_s`
/// not past this bound, the new one left out. Normally it is the prekey just replaced. After a
/// clock that ran slow it is an older one: the record made under the slow clock is dated before
/// it, so peers ignored that record and still use the older prekey.
fn latest_not_ahead_s(now_ms: u64) -> i64 {
    secs(now_ms.saturating_add(hp_wire::consts::PREKEY_FUTURE_SKEW.as_millis() as u64)) as i64
}

/// Marks own key `col` (`spk_id` or `aks_version`) of `rotation_unsent` as rotated and not yet sent
/// (or one of the set's owed parts, [`mark_set_unsent`]).
pub(crate) fn mark_unsent(tx: &Transaction<'_>, col: &str, v: i64) -> Result<()> {
    tx.execute(&format!("INSERT INTO rotation_unsent (id, {col}) VALUES (1, ?1) ON CONFLICT (id) DO UPDATE SET {col} = excluded.{col}"), [v])?;
    Ok(())
}

/// Marks the own set `v`, made here, as not yet sent, with what it owes besides (M5a §3.2, §5.2;
/// [`SetOwed`]): its `AksUpdate` op, and with `new_keys` (every asked or active mailbox got a new
/// key) the mailboxes' `MailboxChoice` ops and `MailboxAsk`s. An older set's part that is still
/// owed stays owed when `v` does not owe it.
fn mark_set_unsent(tx: &Transaction<'_>, v: i64, new_keys: bool) -> Result<()> {
    mark_unsent(tx, "aks_version", v)?;
    mark_unsent(tx, "aks_op", v)?;
    if new_keys {
        mark_unsent(tx, "mailbox_ops", v)?;
        mark_unsent(tx, "mailbox_asks", v)?;
    }
    Ok(())
}

/// What an own set made here still owes after its transaction (`rotation_unsent`, step 6d): each
/// part names the set version it is owed for, `None` when it is not owed. The parts are built from
/// the rows that stand when they are made, never kept as bodies, so a stop or a failed commit at
/// any point loses none of them, and a part made twice says the same.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SetOwed {
    /// The `AksUpdate` op (kind 7) is not made yet.
    pub aks_op: Option<i64>,
    /// The `MailboxChoice` ops (kind 15) of the new mailbox keys are not made yet.
    pub mailbox_ops: Option<i64>,
    /// The `MailboxAsk`s with the new mailbox keys ([`mailbox_asks_now`]) are not in the outbox yet.
    pub mailbox_asks: Option<i64>,
}

/// What an own set made here still owes ([`SetOwed`]).
pub fn set_owed(store: &Store) -> Result<SetOwed> {
    Ok(store
        .conn()
        .query_row("SELECT aks_op, mailbox_ops, mailbox_asks FROM rotation_unsent WHERE id = 1", [], |r| Ok(SetOwed { aks_op: r.get(0)?, mailbox_ops: r.get(1)?, mailbox_asks: r.get(2)? }))
        .optional()?
        .unwrap_or_default())
}

/// Clears exactly the parts `done` (their versions), in the transaction that makes them durable or
/// right after it. A part that a newer set owes meanwhile stays.
pub fn clear_owed(tx: &Transaction<'_>, done: &SetOwed) -> core::result::Result<(), hp_store::sql::Error> {
    for (col, v) in [("aks_op", done.aks_op), ("mailbox_ops", done.mailbox_ops), ("mailbox_asks", done.mailbox_asks)] {
        if let Some(v) = v {
            tx.execute(&format!("UPDATE rotation_unsent SET {col} = NULL WHERE id = 1 AND {col} = ?1"), [v])?;
        }
    }
    Ok(())
}

/// The `MailboxAsk` for every asked or active mailbox (slot order, blocked accounts left out) with
/// the key its row holds now: what a set with new mailbox keys owes the mailboxes ([`SetOwed`]).
/// None for a key that a newer own set dropped (another own device's set won meanwhile).
pub fn mailbox_asks_now(store: &Store) -> Result<Vec<([u8; 32], hp_wire::sync::MailboxAsk)>> {
    let mut out = Vec::new();
    for (slot, acc, _) in mailbox_rows(store)? {
        if mailbox_dropped(store.conn(), slot)? {
            continue;
        }
        let sealed: Vec<u8> = store.conn().query_row("SELECT key_sealed FROM mailbox_own WHERE slot = ?1", [slot], |r| r.get(0))?;
        let key = store.sealer().open_array::<32>("mailbox_own", "key_sealed", &[slot], &sealed)?;
        out.push((acc, hp_wire::sync::MailboxAsk { slot, key: hp_wire::SecretKey32::from_bytes(*key.expose_secret()), quota: MAILBOX_QUOTA_PER_OWNER }));
    }
    Ok(out)
}

/// The id and record of the own prekey that a rotation marked as not yet sent, if it is still the
/// newest one. A mark for an older prekey is never sent (a newer record supersedes it); it is
/// cleared here.
pub fn unsent_prekey(store: &mut Store) -> Result<Option<(u32, Vec<u8>)>> {
    let mark: Option<i64> = store.conn().query_row("SELECT spk_id FROM rotation_unsent WHERE id = 1", [], |r| r.get(0)).optional()?.flatten();
    let Some(mark) = mark else { return Ok(None) };
    let newest: Option<(u32, Vec<u8>)> = store.conn().query_row("SELECT spk_id, record FROM own_spk ORDER BY spk_id DESC LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    match newest {
        Some((id, rec)) if i64::from(id) == mark => Ok(Some((id, rec))),
        _ => {
            txn(store, |tx, _| Ok(clear_unsent(tx, u32::try_from(mark).ok(), None)?))?;
            Ok(None)
        }
    }
}

/// The own address key set that a rotation marked as not yet sent, if it is still the current one.
/// A mark for an older set (a revocation or a restore made a newer one since) is never sent; it is
/// cleared here.
pub fn unsent_aks(store: &mut Store, account: &Account) -> Result<Option<AddressKeySet>> {
    let mark: Option<i64> = store.conn().query_row("SELECT aks_version FROM rotation_unsent WHERE id = 1", [], |r| r.get(0)).optional()?.flatten();
    let Some(mark) = mark else { return Ok(None) };
    let cur = own_aks(store, account)?;
    if i64::try_from(cur.aks_version).ok() == Some(mark) {
        return Ok(Some(cur));
    }
    txn(store, |tx, _| Ok(clear_unsent(tx, None, u64::try_from(mark).ok())?))?;
    Ok(None)
}

/// Clears the marks of exactly the prekey `spk_id` and the set `aks_version` that were sent, in
/// the transaction that writes their outbox rows. A mark that a newer rotation set meanwhile stays.
pub fn clear_unsent(tx: &Transaction<'_>, spk_id: Option<u32>, aks_version: Option<u64>) -> core::result::Result<(), hp_store::sql::Error> {
    if let Some(id) = spk_id {
        tx.execute("UPDATE rotation_unsent SET spk_id = NULL WHERE id = 1 AND spk_id = ?1", [i64::from(id)])?;
    }
    if let Some(v) = aks_version.and_then(|v| i64::try_from(v).ok()) {
        tx.execute("UPDATE rotation_unsent SET aks_version = NULL WHERE id = 1 AND aks_version = ?1", [v])?;
    }
    Ok(())
}

/// The own manifest that a link, a revocation or a restore stored and marked as not yet published
/// (`manifest_publish_pending`, M5a §2.6, §3.2), with its version, if it is still the current one.
/// A mark naming another version (a newer manifest replaced it, which is published by its own
/// mark) is never sent; it is cleared here.
pub fn unpublished_manifest(store: &mut Store, account: &Account) -> Result<Option<(u64, Vec<u8>)>> {
    let mark: Option<i64> = store.conn().query_row("SELECT version FROM manifest_publish_pending WHERE id = 1", [], |r| r.get(0)).optional()?;
    let Some(mark) = mark else { return Ok(None) };
    let (cur, bytes) = load_manifest(store, &account.account_id)?.ok_or(IdentityError::Corrupt("own manifest missing"))?;
    if i64::try_from(cur.version).ok() == Some(mark) {
        return Ok(Some((cur.version, bytes)));
    }
    txn(store, |tx, _| Ok(tx.execute("DELETE FROM manifest_publish_pending WHERE id = 1 AND version = ?1", [mark])?))?;
    Ok(None)
}

/// Whether this device was linked and its session set-ups (M5a §2.5 step 6) are not written yet.
pub fn link_setup_pending(store: &Store) -> Result<bool> {
    Ok(store.conn().query_row("SELECT count(*) FROM link_setup_pending", [], |r| r.get::<_, i64>(0))? > 0)
}

/// Clears the `link_setup_pending` mark, in the transaction that writes the set-ups' outbox rows.
/// `written` false: nothing.
pub fn clear_link_setup(tx: &Transaction<'_>, written: bool) -> core::result::Result<(), hp_store::sql::Error> {
    if written {
        tx.execute("DELETE FROM link_setup_pending", [])?;
    }
    Ok(())
}

/// Clears the `manifest_publish_pending` mark of exactly the manifest `version` that was sent, in
/// the transaction that writes its outbox rows. A mark that a newer manifest set meanwhile stays.
pub fn clear_published(tx: &Transaction<'_>, version: Option<u64>) -> core::result::Result<(), hp_store::sql::Error> {
    if let Some(v) = version.and_then(|v| i64::try_from(v).ok()) {
        tx.execute("DELETE FROM manifest_publish_pending WHERE id = 1 AND version = ?1", [v])?;
    }
    Ok(())
}

/// A grace deadline set under a clock that ran fast lies further ahead than the grace allows
/// (`due::ahead`). It moves to `now + grace`: the superseded key gets its full grace from the
/// moment the clock is right again (M1a §5.4), because contacts that refused its successor as
/// from the future still use it. Deleting it at once would lose setups on their way; keeping it
/// until real time reaches the deadline would keep it for as long as the clock was ahead.
fn clamp_deadlines(tx: &Transaction<'_>, table: &str, now_ms: u64, grace_ms: u64) -> Result<()> {
    let late = now_ms.saturating_add(grace_ms);
    let far = late.saturating_add(hp_wire::consts::PREKEY_FUTURE_SKEW.as_millis() as u64);
    tx.execute(&format!("UPDATE {table} SET delete_after_ms = ?1 WHERE delete_after_ms IS NOT NULL AND delete_after_ms > ?2"), params![late as i64, far as i64])?;
    Ok(())
}

/// The secret of own SPK `spk_id`, if it is still held (current or in grace).
pub fn own_spk_secret(store: &Store, spk_id: u32) -> Result<Option<XwhSecretKey>> {
    let s: Option<Vec<u8>> = store.conn().query_row("SELECT seed_sealed FROM own_spk WHERE spk_id = ?1", [spk_id], |r| r.get(0)).optional()?;
    let Some(s) = s else { return Ok(None) };
    Ok(Some(XwhSecretKey::from_seed(store.sealer().open_array::<32>("own_spk", "seed_sealed", &spk_id.to_be_bytes(), &s)?)))
}

/// The newest own prekey record.
pub fn own_prekey_record(store: &Store) -> Result<Vec<u8>> {
    Ok(store.conn().query_row("SELECT record FROM own_spk ORDER BY spk_id DESC LIMIT 1", [], |r| r.get(0))?)
}

/// Accepts a peer's prekey record (M1a §5.4) against the stored manifest: a record whose account
/// has no stored manifest, or whose device it does not list, is refused (`UnknownDevice`). A
/// record received in a session goes through [`receive_prekey`], which keeps such a record waiting.
pub fn accept_prekey(store: &mut Store, account_id: &[u8; 32], bytes: &[u8], now_ms: u64) -> Result<PrekeyOutcome> {
    accept_prekey_in(store, account_id, bytes, now_ms, None)
}

/// As [`accept_prekey`], with `then` in the transaction that stores the record.
pub fn accept_prekey_in(store: &mut Store, account_id: &[u8; 32], bytes: &[u8], now_ms: u64, then: InApply<'_>) -> Result<PrekeyOutcome> {
    let (m, _) = load_manifest(store, account_id)?.ok_or(IdentityError::UnknownDevice)?;
    let dev = hp_wire::PrekeyRecord::decode(bytes)?.device_id;
    let stored = stored_prekey_created(store.conn(), account_id, &dev)?;
    let (rec, out) = verify_prekey(bytes, &m, stored, secs(now_ms))?;
    if out == PrekeyOutcome::Store {
        txn(store, |tx, sealer| {
            store_prekey_row(tx, account_id, &rec, bytes)?;
            // M5a §4.1 (opkinds): a contact's record follows it to the own other devices
            crate::syncstore::contact_changed_in(tx, sealer, account_id, &[rec.device_id], now_ms)?;
            in_apply(tx, then)
        })?;
    }
    Ok(out)
}

/// `created_s` of the stored prekey record of `(account_id, device_id)`, if any.
fn stored_prekey_created(conn: &Connection, account_id: &[u8; 32], device_id: &[u8; DEVICE_ID_LEN]) -> Result<Option<u64>> {
    let s: Option<i64> =
        conn.query_row("SELECT created_s FROM prekey WHERE account_id = ?1 AND device_id = ?2", params![&account_id[..], &device_id[..]], |r| r.get(0)).optional()?;
    Ok(s.map(|s| s as u64))
}

/// Writes a checked prekey record as `account_id`'s record of its device.
fn store_prekey_row(tx: &Transaction<'_>, account_id: &[u8; 32], rec: &hp_wire::PrekeyRecord, bytes: &[u8]) -> Result<()> {
    tx.execute(
        "INSERT INTO prekey (account_id, device_id, spk_id, created_s, record) VALUES (?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT (account_id, device_id) DO UPDATE SET spk_id = excluded.spk_id, created_s = excluded.created_s, record = excluded.record",
        params![&account_id[..], &rec.device_id[..], rec.spk_id, rec.created_at as i64, bytes],
    )?;
    Ok(())
}

/// A peer's prekey record received in a session with a device of its account (M1a §5.4; Stand-in
/// 7949612496, orch 7949644726 and 7949743550). As [`accept_prekey`], except that a record refused
/// only because the account's manifest is not here yet, or does not list the record's device yet,
/// waits for it ([`PrekeyOutcome::Waiting`]): kept as received, sealed and unchecked in
/// `prekey_waiting`, where nothing reads it until [`accept_manifest`] stores a manifest that lists
/// the device and checks it then, with every check of §5.4 ([`IdentityEvent::PrekeysAcceptedLate`]).
///
/// - A record of a device in the held manifest's `revoked` list, or of a blocked account, never
///   waits (`UnknownDevice`); nor does one dated more than `PREKEY_FUTURE_SKEW` ahead (`FromFuture`).
/// - Per (account, device) only the newest record by `created_at` waits; at most
///   `MANIFEST_MAX_DEVICES` devices of one account wait, and a further device's record is refused
///   (`UnknownDevice`) and pushes nothing out.
/// - A waiting record goes after `SPK_ROTATION`, with its contact, on a block and when its device
///   is revoked.
pub fn receive_prekey(store: &mut Store, account_id: &[u8; 32], bytes: &[u8], now_ms: u64, rng: &mut dyn CryptoRng) -> Result<PrekeyOutcome> {
    receive_prekey_in(store, account_id, bytes, now_ms, rng, None)
}

/// As [`receive_prekey`], with `then` in the transaction that stores the record, or that keeps it
/// waiting for its manifest.
pub fn receive_prekey_in(store: &mut Store, account_id: &[u8; 32], bytes: &[u8], now_ms: u64, rng: &mut dyn CryptoRng, then: InApply<'_>) -> Result<PrekeyOutcome> {
    let rec = hp_wire::PrekeyRecord::decode(bytes)?;
    let held = load_manifest(store, account_id)?.map(|(m, _)| m);
    if held.as_ref().is_some_and(|m| m.devices.iter().any(|d| d.device_id == rec.device_id)) {
        return accept_prekey_in(store, account_id, bytes, now_ms, then);
    }
    if held.as_ref().is_some_and(|m| m.revoked.contains(&rec.device_id)) || is_blocked(store, account_id)? {
        return Err(IdentityError::UnknownDevice);
    }
    if rec.created_at > secs(now_ms).saturating_add(hp_wire::consts::PREKEY_FUTURE_SKEW.as_secs()) {
        return Err(IdentityError::FromFuture);
    }
    let created = rec.created_at as i64;
    let sealed = store.sealer().seal(rng, "prekey_waiting", "record_sealed", &waiting_row_key(account_id, &rec.device_id), bytes)?;
    txn(store, |tx, _| {
        expire_waiting_prekeys(tx, now_ms)?;
        let have: Option<i64> = tx
            .query_row("SELECT created_s FROM prekey_waiting WHERE account_id = ?1 AND device_id = ?2", params![&account_id[..], &rec.device_id[..]], |r| r.get(0))
            .optional()?;
        match have {
            Some(s) if created <= s => return Ok(PrekeyOutcome::Ignore),
            Some(_) => {}
            None => {
                let n: i64 = tx.query_row("SELECT count(*) FROM prekey_waiting WHERE account_id = ?1", [&account_id[..]], |r| r.get(0))?;
                if n >= i64::from(hp_wire::consts::MANIFEST_MAX_DEVICES) {
                    return Err(IdentityError::UnknownDevice);
                }
            }
        }
        tx.execute(
            "INSERT INTO prekey_waiting (account_id, device_id, created_s, record_sealed, received_ms) VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT (account_id, device_id) DO UPDATE SET created_s = excluded.created_s, record_sealed = excluded.record_sealed, received_ms = excluded.received_ms",
            params![&account_id[..], &rec.device_id[..], created, sealed, now_ms as i64],
        )?;
        in_apply(tx, then)?;
        Ok(PrekeyOutcome::Waiting)
    })
}

/// The row key of a `prekey_waiting` row: `account_id ‖ device_id`.
fn waiting_row_key(account_id: &[u8; 32], device_id: &[u8; DEVICE_ID_LEN]) -> Vec<u8> {
    let mut k = account_id.to_vec();
    k.extend_from_slice(device_id);
    k
}

/// Deletes waiting prekey records received `SPK_ROTATION` ago or more, or dated ahead of the clock
/// by more than the skew (`due::due`: a clock that ran fast keeps nothing longer).
fn expire_waiting_prekeys(tx: &Transaction<'_>, now_ms: u64) -> Result<()> {
    let skew = hp_wire::consts::PREKEY_FUTURE_SKEW.as_millis() as u64;
    tx.execute(
        "DELETE FROM prekey_waiting WHERE received_ms + ?1 <= ?2 OR received_ms > ?3",
        params![ms_of(SPK_ROTATION) as i64, now_ms as i64, now_ms.saturating_add(skew) as i64],
    )?;
    Ok(())
}

/// Deletes every waiting prekey record of `account_id` (its contact removed, or blocked).
pub(crate) fn drop_waiting_prekeys(tx: &Transaction<'_>, account_id: &[u8]) -> core::result::Result<(), hp_store::sql::Error> {
    tx.execute("DELETE FROM prekey_waiting WHERE account_id = ?1", [account_id])?;
    Ok(())
}

/// In the transaction that stores manifest `m`: checks each waiting prekey record of its account
/// whose device `m` lists, with every check of M1a §5.4 against `m` and the stored record; one that
/// passes and is newer is stored, and every checked one leaves `prekey_waiting`. A record of a
/// device that `m` revokes goes; one of a device `m` neither lists nor revokes keeps waiting.
/// Returns the devices whose records were stored.
fn check_waiting_prekeys(tx: &Transaction<'_>, sealer: &ColumnSealer, m: &Manifest, now_ms: u64) -> Result<Vec<[u8; DEVICE_ID_LEN]>> {
    expire_waiting_prekeys(tx, now_ms)?;
    let rows: Vec<(Vec<u8>, Vec<u8>)> = {
        let mut st = tx.prepare("SELECT device_id, record_sealed FROM prekey_waiting WHERE account_id = ?1 ORDER BY device_id")?;
        let it = st.query_map([&m.account_id[..]], |r| Ok((r.get(0)?, r.get(1)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    let mut late = Vec::new();
    for (dev, sealed) in rows {
        let dev: [u8; DEVICE_ID_LEN] = arr(&dev, "prekey_waiting.device_id")?;
        let listed = m.devices.iter().any(|d| d.device_id == dev);
        if !listed && !m.revoked.contains(&dev) {
            continue;
        }
        tx.execute("DELETE FROM prekey_waiting WHERE account_id = ?1 AND device_id = ?2", params![&m.account_id[..], &dev[..]])?;
        if !listed {
            continue;
        }
        // a row that does not open counts as a record that fails its check: it goes
        let Ok(bytes) = sealer.open("prekey_waiting", "record_sealed", &waiting_row_key(&m.account_id, &dev), &sealed) else { continue };
        let stored = stored_prekey_created(tx, &m.account_id, &dev)?;
        if let Ok((rec, PrekeyOutcome::Store)) = verify_prekey(bytes.expose_secret(), m, stored, secs(now_ms))
            && rec.device_id == dev
        {
            store_prekey_row(tx, &m.account_id, &rec, bytes.expose_secret())?;
            late.push(dev);
        }
    }
    Ok(late)
}

// ------------------------------------------------------------------------------------- invites

/// Options of a new invite.
#[derive(Default)]
pub struct InviteOptions<'a> {
    /// Reusable only: expiry in Unix minutes; 0 = none.
    pub expiry_min: u32,
    /// Reusable only.
    pub access_word: Option<&'a str>,
    pub label: Option<&'a str>,
}

fn load_seed(store: &Store, invite_id: i64) -> Result<SecretBytes<32>> {
    let s: Vec<u8> = store.conn().query_row("SELECT seed_sealed FROM invite WHERE invite_id = ?1", [invite_id], |r| r.get(0))?;
    Ok(store.sealer().open_array::<32>("invite", "seed_sealed", &(invite_id as u64).to_be_bytes(), &s)?)
}

fn build_bundle(account: &Account, kind: InviteKind, prekey_id: u32, prekey_created_s: u64, prekey_pub: &[u8; XWH_PUBLIC_KEY_LEN], min_work: u8, marks: Option<hp_wire::MarkList>) -> InviteBundle {
    InviteBundle {
        kind,
        account_id: account.account_id,
        aik_pub: Box::new(*account.aik_pub.as_bytes()),
        device_id: account.device.device_id,
        dik_pub: Box::new(*account.device.dik.public_key().as_bytes()),
        prekey_id,
        prekey_created_at: prekey_created_s,
        prekey_pub: Box::new(*prekey_pub),
        min_work,
        name: account.display_name.as_bytes().to_vec(),
        mbox_count: 0,
        mbox_first_epoch: 0,
        mbox_tags: Box::new([[[0u8; 8]; 5]; 8]),
        marks,
    }
}

/// Creates an invite (M1a §6.1). Returns its local id and the link payload. A reusable one is the
/// user's personal link (M5c §3.1): the secret behind its copies is drawn with it, never from its
/// seed, and what is returned is its first copy, for somebody. [`share_link`] makes the others.
pub fn create_invite(store: &mut Store, account: &Account, kind: InviteKind, opts: InviteOptions<'_>, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<(i64, Invite)> {
    // M5a §7.3: a label longer than `INVITE_LABEL_MAX` bytes is refused here, never cut later.
    if opts.label.is_some_and(|l| l.len() > hp_wire::consts::INVITE_LABEL_MAX) {
        return Err(IdentityError::InvalidInput("invite label longer than 64 bytes"));
    }
    let seed = SecretBytes::<32>::random(rng);
    let sec = InviteSecrets::derive(&seed);
    let expiry_min = match kind {
        InviteKind::SingleUse => u32::try_from((now_ms + ms_of(INVITE_LIFETIME)) / 60_000).map_err(|_| IdentityError::InvalidInput("time"))?,
        InviteKind::Reusable => opts.expiry_min,
    };
    let min_work = if kind == InviteKind::Reusable { REQUEST_WORK_BASE } else { 0 };
    let pk_seed = SecretBytes::<32>::random(rng);
    let pk_pub = *XwhSecretKey::from_seed(copy32(&pk_seed)).public_key().as_bytes();
    let key_secret = (kind == InviteKind::Reusable).then(|| SecretBytes::<32>::random(rng));
    let access_key = match (kind, opts.access_word) {
        (InviteKind::Reusable, Some(w)) => Some(lanes::access_key(&seed, w)?),
        (InviteKind::SingleUse, Some(_)) => return Err(IdentityError::InvalidInput("access word on a single-use invite")),
        _ => None,
    };
    let invite_id: i64 = {
        let next: i64 = store.conn().query_row("SELECT coalesce(max(invite_id), 0) + 1 FROM invite", [], |r| r.get(0))?;
        next
    };
    let rk = (invite_id as u64).to_be_bytes();
    let s = store.sealer();
    let seed_sealed = s.seal(rng, "invite", "seed_sealed", &rk, seed.expose_secret())?;
    let ak_sealed = match &access_key {
        Some(k) => Some(s.seal(rng, "invite", "access_key_sealed", &rk, k.expose_secret())?),
        None => None,
    };
    let mut pk_rk = rk.to_vec();
    pk_rk.extend_from_slice(&1u32.to_be_bytes());
    let pk_sealed = s.seal(rng, "invite_prekey", "seed_sealed", &pk_rk, pk_seed.expose_secret())?;
    let ks_sealed = match &key_secret {
        Some(k) => Some(s.seal(rng, "invite", "key_secret_sealed", &rk, k.expose_secret())?),
        None => None,
    };
    let word = txn(store, |tx, sealer| {
        tx.execute(
            "INSERT INTO invite (invite_id, kind, seed_sealed, invite_tag, access_key_sealed, label, created_ms, expiry_min, state, min_work, bundle_sealed, key_secret_sealed) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9, x'', ?10)",
            params![invite_id, kind as i64, seed_sealed, &sec.invite_tag[..], ak_sealed, opts.label, now_ms as i64, expiry_min, min_work, ks_sealed],
        )?;
        tx.execute(
            "INSERT INTO invite_prekey (invite_id, prekey_id, created_s, pub, seed_sealed) VALUES (?1, 1, ?2, ?3, ?4)",
            params![invite_id, secs(now_ms) as i64, &pk_pub[..], pk_sealed],
        )?;
        if kind == InviteKind::Reusable {
            tx.execute(
                "INSERT INTO flood_state (invite_id, ring, ring_hour, protected, quiet_hours, min_work_prev, min_work_changed_ms) VALUES (?1, ?2, ?3, 0, 0, ?4, 0)",
                params![invite_id, FloodState::new(now_ms).ring_bytes(), (now_ms / 3_600_000) as i64, min_work],
            )?;
        }
        reseal_bundle_in(tx, sealer, account, invite_id, now_ms, rng)?;
        // M5a §4.1: the other own devices get the link (opkinds)
        crate::syncstore::invite_made_in(tx, sealer, invite_id, now_ms)?;
        match &key_secret {
            Some(k) => crate::blockstore::copy_in(tx, sealer, rng, &sec.invite_tag, k, &LinkCopy::default(), now_ms).map(Some),
            None => Ok(None),
        }
    })?;
    let link = Invite { kind, account_id: account.account_id, seed: InviteSeed::from_bytes(*seed.expose_secret()), expiry: expiry_min, word, nodes: vec![], hints: Default::default() };
    Ok((invite_id, link))
}

/// A further copy of the personal link `invite_id` (M5c §3.1), with a key of its own. The own devices
/// note what the user says of it, so that they can name the copy by which somebody came.
pub fn share_link(store: &mut Store, account: &Account, invite_id: i64, copy: &LinkCopy, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Invite> {
    let row: Option<(Vec<u8>, u32)> = store
        .conn()
        .query_row("SELECT invite_tag, expiry_min FROM invite WHERE invite_id = ?1 AND kind = 2 AND state = 1 AND length(seed_sealed) > 0", [invite_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let Some((tag, expiry)) = row else { return Err(IdentityError::InviteNotOpen) };
    let (seed, secret) = (load_seed(store, invite_id)?, key_secret(store, invite_id)?.ok_or(IdentityError::Corrupt("personal link without its secret"))?);
    let tag: [u8; 8] = arr(&tag, "invite_tag")?;
    let word = txn(store, |tx, sealer| crate::blockstore::copy_in(tx, sealer, rng, &tag, &secret, copy, now_ms))?;
    Ok(Invite {
        kind: InviteKind::Reusable,
        account_id: account.account_id,
        seed: InviteSeed::from_bytes(*seed.expose_secret()),
        expiry,
        word: Some(word),
        nodes: vec![],
        hints: Default::default(),
    })
}

/// The secret behind the copies of a personal link; `None` for a one-time link, and for a link that
/// is over.
pub fn key_secret(store: &Store, invite_id: i64) -> Result<Option<SecretBytes<32>>> {
    let s: Option<Vec<u8>> = store.conn().query_row("SELECT key_secret_sealed FROM invite WHERE invite_id = ?1", [invite_id], |r| r.get(0)).optional()?.flatten();
    Ok(match s {
        Some(s) => Some(store.sealer().open_array::<32>("invite", "key_secret_sealed", &(invite_id as u64).to_be_bytes(), &s)?),
        None => None,
    })
}

/// The stored sealed bundle of an invite (cached in M4; handed over directly in tests).
pub fn invite_bundle_sealed(store: &Store, invite_id: i64) -> Result<Vec<u8>> {
    Ok(store.conn().query_row("SELECT bundle_sealed FROM invite WHERE invite_id = ?1", [invite_id], |r| r.get(0))?)
}

/// Re-seals an invite's bundle with a new prekey, `min_work` or list of marks.
fn reseal_bundle(store: &mut Store, account: &Account, invite_id: i64, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<()> {
    txn(store, |tx, sealer| reseal_bundle_in(tx, sealer, account, invite_id, now_ms, rng))
}

/// [`reseal_bundle`] inside a transaction, from the invite's row, its newest prekey and, for a personal
/// link, the list of marks that the own devices share. A device that made the link makes up a list if
/// there is none yet; another one waits for it and takes one that nobody else sees meanwhile.
pub(crate) fn reseal_bundle_in(tx: &Transaction<'_>, sealer: &ColumnSealer, account: &Account, invite_id: i64, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<()> {
    let (kind, min_work, seed, made_here): (i64, u8, Vec<u8>, bool) =
        tx.query_row("SELECT kind, min_work, seed_sealed, creator_device_id IS NULL FROM invite WHERE invite_id = ?1", [invite_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
    let seed = sealer.open_array::<32>("invite", "seed_sealed", &(invite_id as u64).to_be_bytes(), &seed)?;
    let sec = InviteSecrets::derive(&seed);
    let (kind, marks) = if kind == 1 {
        (InviteKind::SingleUse, None)
    } else {
        let own = if made_here { crate::syncstore::OwnDevices::load_here(tx)? } else { None };
        (InviteKind::Reusable, Some(crate::blockstore::mark_list_in(tx, sealer, rng, own.as_ref(), now_ms)?))
    };
    let (pid, created, pubk): (u32, i64, Vec<u8>) = tx.query_row(
        "SELECT prekey_id, created_s, pub FROM invite_prekey WHERE invite_id = ?1 ORDER BY prekey_id DESC LIMIT 1",
        [invite_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let b = build_bundle(account, kind, pid, created as u64, &arr(&pubk, "prekey pub")?, min_work, marks);
    let sealed = seal_bundle(&b, &sec.bundle_key, rng)?;
    tx.execute("UPDATE invite SET bundle_sealed = ?1 WHERE invite_id = ?2", params![sealed, invite_id])?;
    Ok(())
}

/// Every open personal link that this device answers.
const ANSWERED_LINKS: &str = "SELECT invite_id FROM invite WHERE kind = 2 AND state = 1 AND length(seed_sealed) > 0 AND EXISTS (SELECT 1 FROM invite_prekey p WHERE p.invite_id = invite.invite_id)";

/// The list of marks changed, by an own device's op ([`crate::syncstore::Effect::DoorList`]): the
/// bundles of the personal links are sealed again with it. How many.
pub fn reseal_links(store: &mut Store, account: &Account, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<usize> {
    txn(store, |tx, sealer| reseal_links_in(tx, sealer, account, now_ms, rng))
}

/// [`reseal_links`], inside a transaction.
pub(crate) fn reseal_links_in(tx: &Transaction<'_>, sealer: &ColumnSealer, account: &Account, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<usize> {
    let ids: Vec<i64> = {
        let mut st = tx.prepare(ANSWERED_LINKS)?;
        st.query_map([], |r| r.get(0))?.collect::<core::result::Result<_, _>>()?
    };
    for id in &ids {
        reseal_bundle_in(tx, sealer, account, *id, now_ms, rng)?;
    }
    Ok(ids.len())
}

/// Seals a reusable invite's bundle again with this account (M5a §4.2, opkinds): one another own
/// device made reaches this device without a bundle, and its prekeys come by their own ops. True
/// if a bundle was sealed: an open reusable invite with a seed and a prekey held here.
pub fn reseal_invite(store: &mut Store, account: &Account, invite_tag: &[u8; 8], now_ms: u64, rng: &mut dyn CryptoRng) -> Result<bool> {
    let id: Option<i64> = store
        .conn()
        .query_row(
            "SELECT invite_id FROM invite WHERE invite_tag = ?1 AND kind = 2 AND state = 1 AND length(seed_sealed) > 0 AND EXISTS (SELECT 1 FROM invite_prekey p WHERE p.invite_id = invite.invite_id)",
            [&invite_tag[..]],
            |r| r.get(0),
        )
        .optional()?;
    let Some(id) = id else { return Ok(false) };
    reseal_bundle(store, account, id, now_ms, rng)?;
    Ok(true)
}

/// SQL condition on an `invite` row: something that came through the link is still under way, so
/// the inviter keeps listening on its tag after the link expired (reviewer, upkeep B3): a stored
/// request, or a contact from it whose identity is not complete yet. The joiner sends its
/// manifest, prekey and address key set to the invite tag as separate objects that arrive in any
/// order, and keeps using that tag until it has the inviter's address key set, so a final
/// contact (its manifest arrived) is not enough: its prekey and address key set must be here too
/// (as a done join waits for the inviter's, `listened_joins` in hp-node; provisional, for orch).
/// A contact held already that came through it with a new device (`claimed_device_id`, proven,
/// §6.9) has those of its other devices: the new device's own count.
const UNDER_WAY: &str = "(EXISTS (SELECT 1 FROM request q WHERE q.invite_id = invite.invite_id) OR EXISTS (SELECT 1 FROM contact c WHERE c.origin_invite = invite.invite_id AND (\
     c.provisional = 1 OR NOT EXISTS (SELECT 1 FROM address_key_set a WHERE a.account_id = c.account_id) OR NOT EXISTS (SELECT 1 FROM prekey p WHERE p.account_id = c.account_id) OR \
     (c.claimed_device_id IS NOT NULL AND (NOT EXISTS (SELECT 1 FROM address_key_set a WHERE a.account_id = c.account_id AND a.from_device = c.claimed_device_id) OR \
     NOT EXISTS (SELECT 1 FROM prekey p WHERE p.account_id = c.account_id AND p.device_id = c.claimed_device_id))))))";

/// Periodic invite work (M1a §6.2, §6.7): expiry of single-use invites and of reusable links,
/// the end of an expired link's drain, rotation and grace of reusable invites' prekeys, deletion
/// of old `invite_used` rows. True if an invite expired, a drain ended or a bundle was resealed:
/// the driver refreshes its invite tags and cached bundles.
///
/// A reusable link past its expiry (state 3) takes no new request, and its seed, bundle, access
/// key and prekeys go at once. Its tag (the `invite_tag` column) is still listened on while
/// something from it is under way (`UNDER_WAY`), for at most `INVITE_LIFETIME` after the expiry
/// (M1a §6.8, "Expiry"; reviewer, upkeep B3). Then it is closed (state 4, as a revoked link)
/// and its stored requests go. A link the user revokes is closed at once ([`revoke_invite`]).
pub fn invite_tick(store: &mut Store, account: &Account, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<bool> {
    let now_min = now_ms / 60_000;
    let (expired, drained) = txn(store, |tx, _| {
        let n = tx.execute(
            "UPDATE invite SET state = 3, seed_sealed = x'', bundle_sealed = x'' WHERE kind = 1 AND state = 1 AND expiry_min <= ?1",
            [now_min as i64],
        )?;
        let r = tx.execute(
            "UPDATE invite SET state = 3, seed_sealed = x'', bundle_sealed = x'', access_key_sealed = NULL WHERE kind = 2 AND state = 1 AND expiry_min != 0 AND expiry_min <= ?1",
            [now_min as i64],
        )?;
        tx.execute("DELETE FROM invite_prekey WHERE invite_id IN (SELECT invite_id FROM invite WHERE state IN (3, 4))", [])?;
        // the end of the drain: nothing from the link under way, or INVITE_LIFETIME past its expiry
        let ended: Vec<i64> = {
            let mut st = tx.prepare(&format!("SELECT invite_id FROM invite WHERE kind = 2 AND state = 3 AND (expiry_min * 60000 + ?1 <= ?2 OR NOT {UNDER_WAY})"))?;
            let it = st.query_map(params![ms_of(INVITE_LIFETIME) as i64, now_ms as i64], |r| r.get(0))?;
            it.collect::<core::result::Result<_, _>>()?
        };
        for id in &ended {
            tx.execute("DELETE FROM request WHERE invite_id = ?1", [id])?;
            tx.execute("UPDATE invite SET state = 4 WHERE invite_id = ?1", [id])?;
        }
        tx.execute("DELETE FROM invite_used WHERE used_ms + ?1 <= ?2", params![ms_of(INVITE_LIFETIME) as i64, now_ms as i64])?;
        Ok((n + r, ended.len()))
    })?;
    let expired = expired + drained;
    let reusable: Vec<(i64, u32, i64)> = {
        let mut st = store.conn().prepare(
            "SELECT i.invite_id, p.prekey_id, p.created_s FROM invite i JOIN invite_prekey p ON p.invite_id = i.invite_id \
             WHERE i.kind = 2 AND i.state = 1 AND i.creator_device_id IS NULL AND p.prekey_id = (SELECT max(prekey_id) FROM invite_prekey q WHERE q.invite_id = i.invite_id)",
        )?;
        let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    let mut rotated = false;
    // M5a §3.4: an own device left, and it had the prekeys that stand
    let anew = crate::leave::new_prekeys_due(store.conn())?;
    for (invite_id, pid, created) in reusable {
        if anew || rotation_due(created as u64, secs(now_ms), REUSABLE_PREKEY_ROTATION.as_secs()).rotate {
            let new_id = pid + 1;
            let seed = SecretBytes::<32>::random(rng);
            let pubk = *XwhSecretKey::from_seed(copy32(&seed)).public_key().as_bytes();
            let mut rk = (invite_id as u64).to_be_bytes().to_vec();
            rk.extend_from_slice(&new_id.to_be_bytes());
            let sealed = store.sealer().seal(rng, "invite_prekey", "seed_sealed", &rk, seed.expose_secret())?;
            txn(store, |tx, sealer| {
                tx.execute(
                    "UPDATE invite_prekey SET superseded_ms = ?1, delete_after_ms = ?2 WHERE invite_id = ?3 AND prekey_id = ?4",
                    params![now_ms as i64, (now_ms + ms_of(REUSABLE_PREKEY_GRACE)) as i64, invite_id, pid],
                )?;
                tx.execute(
                    "UPDATE invite_prekey SET superseded_ms = coalesce(superseded_ms, ?1), delete_after_ms = ?2 WHERE invite_id = ?3 AND prekey_id = \
                     (SELECT prekey_id FROM invite_prekey WHERE invite_id = ?3 AND created_s <= ?4 ORDER BY created_s DESC, prekey_id DESC LIMIT 1)",
                    params![now_ms as i64, (now_ms + ms_of(REUSABLE_PREKEY_GRACE)) as i64, invite_id, latest_not_ahead_s(now_ms)],
                )?;
                tx.execute(
                    "INSERT INTO invite_prekey (invite_id, prekey_id, created_s, pub, seed_sealed) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![invite_id, new_id, secs(now_ms) as i64, &pubk[..], sealed],
                )?;
                // M5a §4.1: the new prekey and those it superseded (opkinds)
                crate::syncstore::invite_rotated_in(tx, sealer, invite_id, now_ms + ms_of(REUSABLE_PREKEY_GRACE), now_ms)?;
                Ok(())
            })?;
            reseal_bundle(store, account, invite_id, now_ms, rng)?;
            rotated = true;
        }
    }
    if anew {
        // (a stop before this makes them once more)
        txn(store, |tx, _| crate::leave::new_prekeys_made(tx))?;
    }
    let graced = txn(store, |tx, _| {
        clamp_deadlines(tx, "invite_prekey", now_ms, ms_of(REUSABLE_PREKEY_GRACE))?;
        // M5a §4.4: their ops' rows go at the times the ops carry, on every own device alike
        crate::syncstore::invite_rows_due_in(tx, now_ms)?;
        Ok(tx.execute("DELETE FROM invite_prekey WHERE delete_after_ms IS NOT NULL AND delete_after_ms <= ?1", [now_ms as i64])?)
    })?;
    if expired + graced > 0 {
        store.note_key_deletion();
    }
    Ok(expired > 0 || rotated)
}

/// Revokes a reusable invite (M1a §6.8): prekeys, seed, bundle and stored requests deleted.
pub fn revoke_invite(store: &mut Store, invite_id: i64, now_ms: u64) -> Result<()> {
    txn(store, |tx, _| {
        close_invite_in(tx, invite_id)?;
        // M5a §4.1: revoked on every own device (opkinds)
        crate::syncstore::invite_revoked_in(tx, invite_id, now_ms)?;
        Ok(())
    })?;
    store.checkpoint_or_owe(now_ms);
    Ok(())
}

/// The rows of a revoked invite (M1a §6.8): its prekeys, seed, bundle, access key and stored
/// requests go, and it is state 4.
pub(crate) fn close_invite_in(tx: &Transaction<'_>, invite_id: i64) -> Result<()> {
    tx.execute("DELETE FROM invite_prekey WHERE invite_id = ?1", [invite_id])?;
    tx.execute("DELETE FROM request WHERE invite_id = ?1", [invite_id])?;
    tx.execute("UPDATE invite SET state = 4, seed_sealed = x'', bundle_sealed = x'', access_key_sealed = NULL WHERE invite_id = ?1", [invite_id])?;
    Ok(())
}

// ------------------------------------------------------------------------------------ requests

/// Keys the session layer needs to open a request's setup message (M1b defines the opening).
pub struct SetupKeys<'a> {
    /// Invite prekeys still held, by `prekey_id` (current and in grace). XWH (M4c D1).
    pub prekeys: &'a [(u32, XwhSecretKey)],
    /// The inviting device's DIK.
    pub dik: &'a hp_crypto::XWingSecretKey,
    /// `invite_psk`.
    pub psk: &'a SecretBytes<32>,
}

/// What a successfully opened setup yields (authenticated by the setup, Q4).
pub struct OpenedSetup {
    pub device_id: [u8; DEVICE_ID_LEN],
    pub dik_pub: Box<[u8; XWING_PUBLIC_KEY_LEN]>,
    /// The request body (912 B).
    pub body: Vec<u8>,
    /// Serialised session state (M1b), sealed before storage.
    pub session_state: Vec<u8>,
    /// The session's first message to the requester (the acknowledgement, M1a §6.7).
    pub ack: Vec<u8>,
    /// `session_id` and `setup_id` derived from the setup (M1b §3.6, §12).
    pub session_id: [u8; 16],
    pub setup_id: [u8; 16],
    /// `reintro_secret` of the setup (M5a §6.3, [`crate::beacon::reintro_secret`]): the requester has
    /// the same one.
    pub reintro_secret: SecretKey32,
}

/// The session layer's half of request processing (implemented by `hp-session` in M1b).
pub trait SetupOpener {
    fn open(&mut self, setup: &[u8], keys: &SetupKeys<'_>) -> Option<OpenedSetup>;
}

/// The result of processing a request (M1a §6.5).
#[derive(Debug, PartialEq, Eq)]
pub enum RequestOutcome {
    /// Dropped silently (unknown tag, bad postage, duplicate, undecryptable, malformed, own id…).
    Dropped(&'static str),
    /// The claimed account is blocked (*Blocked* lane: counted, dropped).
    Blocked,
    /// Single-use, same request again: re-send this stored acknowledgement.
    ResendAck(Vec<u8>),
    /// Single-use, first valid request: provisional contact and session created; send `ack`.
    /// `requester_id` is a claim: the contact and the session stand under an id of their own
    /// ([`unproven_contact`]) until a manifest proves it.
    AcceptedProvisional { requester_id: [u8; 32], session_id: [u8; 16], ack: Vec<u8>, claim: RequestClaim },
    /// Reusable: stored in a lane (waits for the user).
    Stored { lane: Lane, request_id: [u8; 16], evicted: bool, replaced: bool, matched: Vec<[u8; 32]>, claim: RequestClaim },
    /// Reusable *Others*: below the work floor, failed verification, or lower than everything
    /// stored in a full lane.
    NotStored(&'static str),
}

/// What this device knows of the account a request claims to be from (M1a §6.9). For the user only:
/// nothing that goes out may depend on it, or whoever holds an invite could find out who is a
/// contact here (orch, 8005696475).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestClaim {
    /// No contact here.
    New,
    /// The account of a contact. It isn't proven that the request is from them.
    Contact,
    /// The account's manifest here says that the claim is false: it lists the claimed device with
    /// another key, or revokes it.
    Contradicted,
}

/// `(invite_id, kind, state, made here)`: `made here` is false for an invite another own device
/// made (§4.2).
fn invite_by_tag(store: &Store, tag: &[u8; 8]) -> Result<Option<(i64, i64, i64, bool)>> {
    Ok(store
        .conn()
        .query_row("SELECT invite_id, kind, state, creator_device_id IS NULL FROM invite WHERE invite_tag = ?1", [&tag[..]], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .optional()?)
}

fn held_prekeys(store: &Store, invite_id: i64) -> Result<Vec<(u32, XwhSecretKey)>> {
    let rows: Vec<(u32, Vec<u8>)> = {
        let mut st = store.conn().prepare("SELECT prekey_id, seed_sealed FROM invite_prekey WHERE invite_id = ?1")?;
        let it = st.query_map([invite_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    let mut out = Vec::with_capacity(rows.len());
    for (id, s) in rows {
        let mut rk = (invite_id as u64).to_be_bytes().to_vec();
        rk.extend_from_slice(&id.to_be_bytes());
        out.push((id, XwhSecretKey::from_seed(store.sealer().open_array::<32>("invite_prekey", "seed_sealed", &rk, &s)?)));
    }
    Ok(out)
}

fn is_blocked(store: &Store, account_id: &[u8; 32]) -> Result<bool> {
    let n: i64 = store.conn().query_row("SELECT count(*) FROM blocklist WHERE account_id = ?1", [&account_id[..]], |r| r.get(0))?;
    Ok(n > 0)
}

/// Stored request material: `u16 len ‖ body ‖ device_id ‖ dik_pub ‖ session_id ‖ setup_id ‖ u32 len ‖ session_state ‖
/// reintro_secret`.
fn pack_request(o: &OpenedSetup) -> Vec<u8> {
    let mut v = Vec::with_capacity(2 + o.body.len() + 48 + XWING_PUBLIC_KEY_LEN + 4 + o.session_state.len() + 32);
    v.extend_from_slice(&(o.body.len() as u16).to_be_bytes());
    v.extend_from_slice(&o.body);
    v.extend_from_slice(&o.device_id);
    v.extend_from_slice(&o.dik_pub[..]);
    v.extend_from_slice(&o.session_id);
    v.extend_from_slice(&o.setup_id);
    v.extend_from_slice(&(o.session_state.len() as u32).to_be_bytes());
    v.extend_from_slice(&o.session_state);
    v.extend_from_slice(o.reintro_secret.expose_secret());
    v
}

struct Unpacked {
    device_id: [u8; 16],
    dik_pub: Vec<u8>,
    ids: ([u8; 16], [u8; 16]),
    session_state: Vec<u8>,
    reintro_secret: SecretKey32,
}

fn unpack_request(v: &[u8]) -> Result<Unpacked> {
    let bad = || IdentityError::Corrupt("stored request");
    let bl = usize::from(u16::from_be_bytes(arr(v.get(..2).ok_or_else(bad)?, "len")?));
    let mut p = 2 + bl;
    let device_id = arr(v.get(p..p + 16).ok_or_else(bad)?, "device_id")?;
    p += 16;
    let dik_pub = v.get(p..p + XWING_PUBLIC_KEY_LEN).ok_or_else(bad)?.to_vec();
    p += XWING_PUBLIC_KEY_LEN;
    let sid = arr(v.get(p..p + 16).ok_or_else(bad)?, "session_id")?;
    let setup = arr(v.get(p + 16..p + 32).ok_or_else(bad)?, "setup_id")?;
    p += 32;
    let sl = u32::from_be_bytes(arr(v.get(p..p + 4).ok_or_else(bad)?, "len")?) as usize;
    p += 4;
    let session_state = v.get(p..p + sl).ok_or_else(bad)?.to_vec();
    let reintro_secret = SecretKey32::from_bytes(arr(v.get(p + sl..).ok_or_else(bad)?, "reintro_secret")?);
    Ok(Unpacked { device_id, dik_pub, ids: (sid, setup), session_state, reintro_secret })
}

/// Creates a provisional contact and its session in `tx` (M1a §6.9), under a random account id of
/// their own: `requester_id` is a claim, so nothing of the request may stand under it, where a
/// contact may be (orch, 8005696475). [`settle_claims`] puts them there once a manifest proves the
/// claim. At most `UNPROVEN_PER_ACCOUNT_MAX` for one claimed account: the oldest goes.
#[allow(clippy::too_many_arguments)]
fn create_provisional(tx: &Transaction<'_>, seal: &ColumnSealer, rng: &mut dyn CryptoRng, requester_id: &[u8; 32], reply_key: &[u8; 32], name: &str, invite_id: i64, device_id: &[u8; 16], dik_pub: &[u8], ids: ([u8; 16], [u8; 16]), session_state: &[u8], reintro_secret: &SecretKey32, now_ms: u64) -> Result<[u8; 16]> {
    let (sid, setup_id) = ids;
    let claims = claims_of(tx, requester_id)?;
    for old in claims.iter().take((claims.len() + 1).saturating_sub(UNPROVEN_PER_ACCOUNT_MAX as usize)) {
        drop_contact_in(tx, &old.contact)?;
    }
    let contact = *SecretBytes::<32>::random(rng).expose_secret();
    // sealed for the claimed account already: nothing uses it before the claim is proven, and
    // `prove_in` moves it there as it is
    let reintro = seal.seal(rng, "contact", REINTRO, requester_id, reintro_secret.expose_secret())?;
    tx.execute(
        "INSERT INTO contact (account_id, display_name, name_skeleton, verified, provisional, provisional_until_ms, claimed_device_id, claimed_dik_hash, origin_invite, added_ms, claimed_account_id, reintro_secret_sealed) \
         VALUES (?1, ?2, ?3, 0, 1, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![&contact[..], name, skeleton(name), (now_ms + ms_of(INVITE_LIFETIME)) as i64, &device_id[..], &dik_hash(dik_pub)[..], invite_id, now_ms as i64, &requester_id[..], reintro],
    )?;
    let sealed = seal.seal(rng, "session", "state_sealed", &sid, session_state)?;
    tx.execute(
        "INSERT INTO session (session_id, setup_id, peer_account_id, peer_device_id, status, state_version, state_sealed, updated_ms) VALUES (?1, ?2, ?3, ?4, 2, 1, ?5, ?6)",
        params![&sid[..], &setup_id[..], &contact[..], &device_id[..], sealed, now_ms as i64],
    )?;
    // where the answer goes, in the same step: the key for it is nowhere else
    let key = SecretBytes::from_array(*reply_key);
    put_route_in(tx, seal, rng, &contact, &hp_crypto::reply_tag(&key), &CoverKey::undated(CoverKind::Reply, &key), now_ms + ROUTE_MS)?;
    Ok(sid)
}

/// The column of `contact` that holds `reintro_secret` (M5a §6.3).
const REINTRO: &str = "reintro_secret_sealed";

/// The joiner's `reintro_secret` of the request with setup `setup_id`, which goes out now. It waits in
/// `join_secret`, sealed as it will stand in the inviter's `contact` row, until that request is answered
/// ([`take_join_secret`]).
///
/// One for each request, since another invite of the same account makes another one, and so does a link
/// that is opened again after its join was over (M1a §6.6): the inviter may have accepted the one
/// before, and only the one that it answered counts.
pub fn keep_join_secret(store: &mut Store, inviter: &[u8; 32], setup_id: &[u8; 16], secret: &SecretKey32, rng: &mut dyn CryptoRng) -> Result<()> {
    let sealed = store.sealer().seal(rng, "contact", REINTRO, inviter, secret.expose_secret())?;
    txn(store, |tx, _| {
        tx.execute("INSERT INTO join_secret (inviter_account, setup_id, secret_sealed) VALUES (?1, ?2, ?3)", params![&inviter[..], &setup_id[..], sealed])?;
        // however many joins with one account are begun, no more than these stay
        tx.execute(
            "DELETE FROM join_secret WHERE inviter_account = ?1 AND id NOT IN (SELECT id FROM join_secret WHERE inviter_account = ?1 ORDER BY id DESC LIMIT 4)",
            [&inviter[..]],
        )?;
        Ok(())
    })
}

/// Contact `account` gets the secret of the newest request to it that was answered: the one whose
/// session is not `initiated` any more. The inviter has that one from the same request. The older ones
/// go; one that is still unanswered stays, since its answer may come.
///
/// Called when the contact is made and at every answer of the inviter with its key set. Without a
/// contact or an answered request it changes nothing.
pub fn take_join_secret(tx: &Transaction<'_>, account: &[u8; 32]) -> core::result::Result<(), hp_store::sql::Error> {
    let newest: Option<i64> = tx.query_row(
        "SELECT max(j.id) FROM join_secret j JOIN session s ON s.setup_id = j.setup_id WHERE j.inviter_account = ?1 AND s.status <> 1",
        [&account[..]],
        |r| r.get(0),
    )?;
    let Some(id) = newest else { return Ok(()) };
    if tx.execute("UPDATE contact SET reintro_secret_sealed = (SELECT secret_sealed FROM join_secret WHERE id = ?1) WHERE account_id = ?2", params![id, &account[..]])? > 0 {
        tx.execute("DELETE FROM join_secret WHERE inviter_account = ?1 AND id <= ?2", params![&account[..], id])?;
    }
    Ok(())
}

/// How long an interim route is used at most (M3 §5.6).
const ROUTE_MS: u64 = 7 * 86_400_000;

/// The interim route to a contact whose address key set isn't here yet (M3 §5.6): the tag of an invite
/// or of an answer, and the keys of the cover for that tag (M1b §6.7).
pub struct Route {
    pub tag: [u8; 8],
    pub cover: CoverKey,
}

/// Writes the interim route to `account`, in place of an older one.
pub fn put_route_in(tx: &Transaction<'_>, seal: &ColumnSealer, rng: &mut dyn CryptoRng, account: &[u8; 32], tag: &[u8; 8], cover: &CoverKey, until_ms: u64) -> Result<()> {
    let sealed = seal.seal(rng, "contact_route", "cover_sealed", tag, cover.to_bytes().expose_secret())?;
    tx.execute("INSERT OR REPLACE INTO contact_route (account_id, tag, until_ms, cover_sealed) VALUES (?1, ?2, ?3, ?4)", params![&account[..], &tag[..], until_ms as i64, sealed])?;
    Ok(())
}

/// As [`put_route_in`], for a joiner that sent its request: the inviter listens on the invite's tag.
pub fn put_invite_route_in(tx: &Transaction<'_>, seal: &ColumnSealer, rng: &mut dyn CryptoRng, inviter: &[u8; 32], seed: &SecretBytes<32>, now_ms: u64) -> Result<()> {
    put_route_in(tx, seal, rng, inviter, &hp_crypto::invite_tag(seed), &CoverKey::undated(CoverKind::Invite, seed), now_ms + ROUTE_MS)
}

fn open_route(store: &Store, tag: &[u8], sealed: Option<Vec<u8>>) -> Result<Option<Route>> {
    let tag: [u8; 8] = arr(tag, "contact_route tag")?;
    let Some(sealed) = sealed else { return Ok(None) };
    let cover = CoverKey::from_bytes(&store.sealer().open_array::<64>("contact_route", "cover_sealed", &tag, &sealed)?);
    Ok(Some(Route { tag, cover }))
}

/// The interim route to `account`, if there is one.
pub fn route(store: &Store, account: &[u8; 32]) -> Result<Option<Route>> {
    let row: Option<(Vec<u8>, Option<Vec<u8>>)> = store.conn().query_row("SELECT tag, cover_sealed FROM contact_route WHERE account_id = ?1", [&account[..]], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    row.map_or(Ok(None), |(t, k)| open_route(store, &t, k))
}

/// The keys of the cover for `tag`, if that is an interim route's.
pub fn route_cover(store: &Store, tag: &[u8; 8]) -> Result<Option<CoverKey>> {
    let row: Option<Option<Vec<u8>>> = store.conn().query_row("SELECT cover_sealed FROM contact_route WHERE tag = ?1", [&tag[..]], |r| r.get(0)).optional()?;
    Ok(row.map_or(Ok(None), |k| open_route(store, tag, k))?.map(|r| r.cover))
}

/// What this device knows of a claim, for the user ([`RequestClaim`]).
fn claim_seen(conn: &Connection, account_id: &[u8; 32], device: &[u8; DEVICE_ID_LEN], dik: &[u8; 16]) -> Result<RequestClaim> {
    if let Some((m, _)) = load_manifest_in(conn, account_id)?
        && claim_verdict(&m, device, dik) == Some(false)
    {
        return Ok(RequestClaim::Contradicted);
    }
    let contact: bool = conn.query_row("SELECT EXISTS (SELECT 1 FROM contact WHERE account_id = ?1 AND provisional = 0)", [&account_id[..]], |r| r.get(0))?;
    Ok(if contact { RequestClaim::Contact } else { RequestClaim::New })
}

/// Inviter side of M1a §6.5–§6.8 and §7.
pub fn process_request(store: &mut Store, account: &Account, request: &[u8], opener: &mut dyn SetupOpener, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<(RequestOutcome, Option<IdentityEvent>)> {
    process_request_in(store, account, request, opener, now_ms, rng, None)
}

/// As [`process_request`], with `then` in the transaction that accepts a single-use request (the
/// provisional contact, its session and the used invite; M5a §7.7). It runs for nothing else: a
/// single-use request seen again changes nothing, and a reusable one is stored in a transaction
/// of its own and is a duplicate when it comes again.
pub fn process_request_in(store: &mut Store, account: &Account, request: &[u8], opener: &mut dyn SetupOpener, now_ms: u64, rng: &mut dyn CryptoRng, then: InApply<'_>) -> Result<(RequestOutcome, Option<IdentityEvent>)> {
    use RequestOutcome::*;
    // 1. outer object and invite
    let Ok(req) = ContactRequest::decode(request) else { return Ok((Dropped("malformed"), None)) };
    let Some((invite_id, kind, state, made_here)) = invite_by_tag(store, &req.invite_tag)? else { return Ok((Dropped("unknown invite tag"), None)) };
    // a single-use invite is answered only by the device that made it (M5a §4.2)
    if kind == 1 && !made_here {
        return Ok((Dropped("single-use invite of another own device"), None));
    }
    let kind_ok = (kind == 1 && req.kind == InviteKind::SingleUse) || (kind == 2 && req.kind == InviteKind::Reusable);
    if !kind_ok {
        return Ok((Dropped("kind"), None));
    }
    // an open invite past its expiry is refused here, whether or not `invite_tick` has run yet:
    // the requester's own check of the date is not one the inviter can rely on (M1a §6.2, §6.7)
    let expiry_min: i64 = store.conn().query_row("SELECT expiry_min FROM invite WHERE invite_id = ?1", [invite_id], |r| r.get(0))?;
    let expired = (kind == 1 || expiry_min != 0) && expiry_min as u64 <= now_ms / 60_000;
    if state == 1 && expired {
        return Ok((Dropped("invite expired"), None));
    }
    // 2. postage, every request
    if !check_postage(&req)? {
        return Ok((Dropped("postage"), None));
    }
    let request_id = req.request_id()?;
    // 3. duplicates
    if req.kind == InviteKind::SingleUse {
        let used: Option<(Vec<u8>, Vec<u8>)> = store
            .conn()
            .query_row("SELECT request_id, reply FROM invite_used WHERE invite_id = ?1", [invite_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        if let Some((rid, reply)) = used {
            return Ok((if rid == request_id { ResendAck(reply) } else { Dropped("single-use invite already used") }, None));
        }
        if state != 1 {
            return Ok((Dropped("invite not open"), None));
        }
    } else {
        if state != 1 {
            return Ok((Dropped("invite not open"), None));
        }
        let dup: i64 = store.conn().query_row("SELECT count(*) FROM request WHERE request_id = ?1", [&request_id[..]], |r| r.get(0))?;
        // one already answered on an own device (M5a §4.2, `RequestDone`) is not stored again
        if dup > 0 || crate::syncstore::request_done(store.conn(), &request_id)? {
            return Ok((Dropped("duplicate request"), None));
        }
    }
    // 4. open the setup (authenticates device_id and dik_pub)
    let seed = load_seed(store, invite_id)?;
    let sec = InviteSecrets::derive(&seed);
    let prekeys = held_prekeys(store, invite_id)?;
    let keys = SetupKeys { prekeys: &prekeys, dik: &account.device.dik, psk: &sec.psk };
    let Some(opened) = opener.open(&req.setup, &keys) else { return Ok((Dropped("setup does not open"), None)) };
    // 5. body; the requester id is a claim (C1)
    let Ok(body) = RequestBody::decode(&opened.body, req.kind) else { return Ok((Dropped("malformed body"), None)) };
    if body.requester_id == account.account_id {
        return Ok((Dropped("own account"), None));
    }
    // 6. blocklist on the claim
    if is_blocked(store, &body.requester_id)? {
        return Ok((Blocked, None));
    }
    let name = normalize_name(&body.name);
    let dh = dik_hash(&opened.dik_pub[..]);
    let claim = claim_seen(store.conn(), &body.requester_id, &opened.device_id, &dh)?;
    // 7. single-use: first valid wins
    if req.kind == InviteKind::SingleUse {
        let sid = txn(store, |tx, seal| {
            let sid = create_provisional(tx, seal, rng, &body.requester_id, &body.reply_key, &name, invite_id, &opened.device_id, &opened.dik_pub[..], (opened.session_id, opened.setup_id), &opened.session_state, &opened.reintro_secret, now_ms)?;
            tx.execute(
                "INSERT INTO invite_used (invite_id, requester_id, dik_hash, request_id, reply, used_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![invite_id, &body.requester_id[..], &dh[..], &request_id[..], &opened.ack, now_ms as i64],
            )?;
            tx.execute("UPDATE invite SET state = 2 WHERE invite_id = ?1", [invite_id])?;
            // M5a §4.1: the other own devices show it used (opkinds)
            crate::syncstore::invite_changed_in(tx, seal, invite_id, now_ms)?;
            in_apply(tx, then)?;
            Ok(sid)
        })?;
        // after the commit: the prekey goes
        txn(store, |tx, _| Ok(tx.execute("DELETE FROM invite_prekey WHERE invite_id = ?1", [invite_id])?))?;
        store.note_key_deletion();
        return Ok((AcceptedProvisional { requester_id: body.requester_id, session_id: sid, ack: opened.ack, claim }, None));
    }
    // reusable: lanes (§7)
    let access_key = {
        let s: Option<Vec<u8>> = store.conn().query_row("SELECT access_key_sealed FROM invite WHERE invite_id = ?1", [invite_id], |r| r.get(0))?;
        match s {
            Some(s) => Some(store.sealer().open_array::<32>("invite", "access_key_sealed", &(invite_id as u64).to_be_bytes(), &s)?),
            None => None,
        }
    };
    let intro = contact_intro_keys(store, now_ms)?;
    let refs: Vec<([u8; 32], &SecretBytes<32>)> = intro.iter().map(|(c, k)| (*c, k)).collect();
    let matcher = TokenMatcher::new(&refs, &body.requester_id, &account.account_id);
    let (mut lane, matched) = classify(&body, access_key.as_ref(), &matcher);
    if lane == Lane::Known {
        let n: i64 = store.conn().query_row("SELECT count(*) FROM request WHERE invite_id = ?1 AND lane = 1", [invite_id], |r| r.get(0))?;
        if n >= i64::from(REQUEST_KNOWN_MAX) {
            lane = Lane::Others;
        }
    }
    let mut event = None;
    let mut flood_ev = FloodEvent::None;
    if lane == Lane::Others {
        let (min_work, prev, changed): (u8, u8, i64) = store.conn().query_row(
            "SELECT i.min_work, f.min_work_prev, f.min_work_changed_ms FROM invite i JOIN flood_state f ON f.invite_id = i.invite_id WHERE i.invite_id = ?1",
            [invite_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if req.work_level < lanes::work_floor(min_work, prev, changed as u64, now_ms) {
            return Ok((NotStored("below the work floor"), None));
        }
        if !puzzle_verify(&req.puzzle_core()?, req.work_level, req.work_nonce)? {
            return Ok((NotStored("work does not verify"), None));
        }
    }
    let packed = pack_request(&opened);
    let size = packed.len() as i64 + 40;
    // replacement: same claim and same authenticated device (C2)
    let replaced_row: Option<(Vec<u8>, i64)> = store
        .conn()
        .query_row(
            "SELECT request_id, work_level FROM request WHERE invite_id = ?1 AND requester_id = ?2 AND dik_hash = ?3",
            params![invite_id, &body.requester_id[..], &dh[..]],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let work_level = i64::from(req.work_level).max(replaced_row.as_ref().map(|r| r.1).unwrap_or(0));
    // eviction in Others
    let mut evict: Option<Vec<u8>> = None;
    if lane == Lane::Others && replaced_row.is_none() {
        let (count, bytes): (i64, i64) =
            store.conn().query_row("SELECT count(*), coalesce(sum(size), 0) FROM request WHERE invite_id = ?1 AND lane = 2", [invite_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        if count >= i64::from(REQUEST_INBOX_MAX) || bytes + size > REQUEST_INBOX_BYTES as i64 {
            let lowest: Option<(Vec<u8>, i64, i64)> = store
                .conn()
                .query_row(
                    "SELECT request_id, work_level, arrival_ms FROM request WHERE invite_id = ?1 AND lane = 2 ORDER BY work_level, arrival_ms LIMIT 1",
                    [invite_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            match lowest {
                Some((rid, w, a)) if lanes::displaces((work_level as u8, now_ms), (w as u8, a as u64)) => evict = Some(rid),
                _ => return Ok((NotStored("lane full of higher work"), None)),
            }
        }
        // flood counting on admission to Others
        let (ring, hour, prot, quiet): (Vec<u8>, i64, i64, i64) = store.conn().query_row(
            "SELECT ring, ring_hour, protected, quiet_hours FROM flood_state WHERE invite_id = ?1",
            [invite_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        let mut f = FloodState::from_parts(&ring, hour as u64, prot != 0, quiet as u32).ok_or(IdentityError::Corrupt("flood ring"))?;
        flood_ev = f.admit(now_ms);
        txn(store, |tx, _| {
            tx.execute(
                "UPDATE flood_state SET ring = ?1, ring_hour = ?2, protected = ?3, quiet_hours = ?4 WHERE invite_id = ?5",
                params![f.ring_bytes(), f.ring_hour as i64, i64::from(f.protected), f.quiet_hours, invite_id],
            )?;
            Ok(())
        })?;
    }
    let body_sealed = store.sealer().seal(rng, "request", "body_sealed", &request_id, &packed)?;
    let matched_blob: Vec<u8> = matched.iter().flatten().copied().collect();
    txn(store, |tx, _| {
        if let Some((old, _)) = &replaced_row {
            tx.execute("DELETE FROM request WHERE request_id = ?1", [&old[..]])?;
        }
        if let Some(rid) = &evict {
            tx.execute("DELETE FROM request WHERE request_id = ?1", [&rid[..]])?;
        }
        tx.execute(
            "INSERT INTO request (request_id, invite_id, requester_id, dik_hash, lane, work_level, arrival_ms, size, display_name, name_skeleton, matched, body_sealed) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![&request_id[..], invite_id, &body.requester_id[..], &dh[..], lane as i64, work_level, now_ms as i64, size, name, skeleton(&name), matched_blob, body_sealed],
        )?;
        Ok(())
    })?;
    if flood_ev == FloodEvent::EnterProtected {
        set_min_work(store, account, invite_id, lanes::FloodState::protected_min_work(), now_ms, rng)?;
        event = Some(IdentityEvent::InviteFlood { invite_id });
    }
    Ok((Stored { lane, request_id, evicted: evict.is_some(), replaced: replaced_row.is_some(), matched, claim }, event))
}

fn set_min_work(store: &mut Store, account: &Account, invite_id: i64, w: u8, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<()> {
    txn(store, |tx, _| {
        tx.execute(
            "UPDATE flood_state SET min_work_prev = (SELECT min_work FROM invite WHERE invite_id = ?1), min_work_changed_ms = ?2 WHERE invite_id = ?1",
            params![invite_id, now_ms as i64],
        )?;
        tx.execute("UPDATE invite SET min_work = ?1 WHERE invite_id = ?2", params![w, invite_id])?;
        Ok(())
    })?;
    reseal_bundle(store, account, invite_id, now_ms, rng)
}

/// Time passing for the flood detectors (§7.6): leaves protected mode after 72 quiet hours.
pub fn flood_tick(store: &mut Store, account: &Account, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<IdentityEvent>> {
    let rows: Vec<(i64, Vec<u8>, i64, i64, i64)> = {
        let mut st = store.conn().prepare("SELECT f.invite_id, ring, ring_hour, protected, quiet_hours FROM flood_state f JOIN invite i ON i.invite_id = f.invite_id WHERE i.state = 1")?;
        let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    let mut events = Vec::new();
    for (id, ring, hour, prot, quiet) in rows {
        let mut f = FloodState::from_parts(&ring, hour as u64, prot != 0, quiet as u32).ok_or(IdentityError::Corrupt("flood ring"))?;
        let ev = f.tick(now_ms);
        txn(store, |tx, _| {
            tx.execute(
                "UPDATE flood_state SET ring = ?1, ring_hour = ?2, protected = ?3, quiet_hours = ?4 WHERE invite_id = ?5",
                params![f.ring_bytes(), f.ring_hour as i64, i64::from(f.protected), f.quiet_hours, id],
            )?;
            Ok(())
        })?;
        match ev {
            FloodEvent::EnterProtected => {
                set_min_work(store, account, id, FloodState::protected_min_work(), now_ms, rng)?;
                events.push(IdentityEvent::InviteFlood { invite_id: id });
            }
            FloodEvent::LeaveProtected => set_min_work(store, account, id, REQUEST_WORK_BASE, now_ms, rng)?,
            FloodEvent::None => {}
        }
    }
    Ok(events)
}

/// Whether an invite is in protected mode, and its advertised `min_work`.
pub fn invite_protection(store: &Store, invite_id: i64) -> Result<(bool, u8)> {
    Ok(store.conn().query_row(
        "SELECT f.protected, i.min_work FROM invite i JOIN flood_state f ON f.invite_id = i.invite_id WHERE i.invite_id = ?1",
        [invite_id],
        |r| Ok((r.get::<_, i64>(0)? != 0, r.get(1)?)),
    )?)
}

/// The user accepts a stored request on a reusable link (§6.8): provisional contact and session.
/// Returns the session id and the session state for the session layer to send the acknowledgement.
pub fn accept_request(store: &mut Store, request_id: &[u8; 16], now_ms: u64, rng: &mut dyn CryptoRng) -> Result<([u8; 32], [u8; 16], Vec<u8>)> {
    accept_request_in(store, request_id, now_ms, rng, None)
}

/// As [`accept_request`], with `then` in the transaction that accepts the request (M5a §7.7).
pub fn accept_request_in(store: &mut Store, request_id: &[u8; 16], now_ms: u64, rng: &mut dyn CryptoRng, then: InApply<'_>) -> Result<([u8; 32], [u8; 16], Vec<u8>)> {
    let (invite_id, requester, name, sealed): (i64, Vec<u8>, String, Vec<u8>) = store.conn().query_row(
        "SELECT invite_id, requester_id, display_name, body_sealed FROM request WHERE request_id = ?1",
        [&request_id[..]],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let packed = store.sealer().open("request", "body_sealed", request_id, &sealed)?;
    let u = unpack_request(packed.expose_secret())?;
    let requester: [u8; 32] = arr(&requester, "requester_id")?;
    // only requests on reusable links are stored
    let v = packed.expose_secret();
    let bad = || IdentityError::Corrupt("stored request");
    let bl = usize::from(u16::from_be_bytes(arr(v.get(..2).ok_or_else(bad)?, "len")?));
    let reply_key = RequestBody::decode(v.get(2..2 + bl).ok_or_else(bad)?, InviteKind::Reusable)?.reply_key;
    let sid = txn(store, |tx, seal| {
        let sid = create_provisional(tx, seal, rng, &requester, &reply_key, &name, invite_id, &u.device_id, &u.dik_pub, u.ids, &u.session_state, &u.reintro_secret, now_ms)?;
        tx.execute("DELETE FROM request WHERE request_id = ?1", [&request_id[..]])?;
        // M5a §4.2: it leaves the other own devices' lanes (opkinds)
        crate::syncstore::request_done_in(tx, request_id, now_ms)?;
        in_apply(tx, then)?;
        Ok(sid)
    })?;
    Ok((requester, sid, u.session_state))
}

/// The id of the session that accepting a stored request makes.
pub fn request_session(store: &Store, request_id: &[u8; 16]) -> Result<[u8; 16]> {
    let sealed: Vec<u8> = store.conn().query_row("SELECT body_sealed FROM request WHERE request_id = ?1", [&request_id[..]], |r| r.get(0))?;
    let packed = store.sealer().open("request", "body_sealed", request_id, &sealed)?;
    Ok(unpack_request(packed.expose_secret())?.ids.0)
}

/// The user declines a stored request. It leaves the other own devices' lanes too (M5a §4.2).
pub fn decline_request(store: &mut Store, request_id: &[u8; 16], now_ms: u64) -> Result<()> {
    txn(store, |tx, _| {
        if tx.execute("DELETE FROM request WHERE request_id = ?1", [&request_id[..]])? > 0 {
            crate::syncstore::request_done_in(tx, request_id, now_ms)?;
        }
        Ok(())
    })?;
    store.note_key_deletion();
    Ok(())
}

// --------------------------------------------------------------------- provisional contacts (C1)

/// An unproven contact: an accepted request whose claim no manifest has proven yet (M1a §6.9).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claim {
    /// The account id it stands under here until then: random, of this device only, never sent.
    pub contact: [u8; 32],
    /// The account it claims to be. The same as `contact` in a row written before
    /// `claimed_account_id` was.
    pub account: [u8; 32],
    /// The device and the `dik_hash` its setup proved.
    device: Option<([u8; DEVICE_ID_LEN], [u8; 16])>,
}

/// The unproven contacts, or those that claim `account` (oldest first).
fn load_claims(conn: &Connection, account: Option<&[u8; 32]>) -> Result<Vec<Claim>> {
    type Row = (Vec<u8>, Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>);
    let mut st = conn.prepare(
        "SELECT account_id, coalesce(claimed_account_id, account_id), claimed_device_id, claimed_dik_hash FROM contact \
         WHERE provisional = 1 AND (?1 IS NULL OR coalesce(claimed_account_id, account_id) = ?1) ORDER BY added_ms, rowid",
    )?;
    let rows: Vec<Row> = st.query_map([account.map(|a| &a[..])], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<core::result::Result<_, _>>()?;
    let mut out = Vec::with_capacity(rows.len());
    for (contact, account, dev, dik) in rows {
        let device = match (dev, dik) {
            (Some(d), Some(k)) => Some((arr(&d, "claimed_device_id")?, arr(&k, "claimed_dik_hash")?)),
            _ => None,
        };
        out.push(Claim { contact: arr(&contact, "account_id")?, account: arr(&account, "claimed_account_id")?, device });
    }
    Ok(out)
}

/// Every unproven contact here.
pub fn unproven(store: &Store) -> Result<Vec<Claim>> {
    load_claims(store.conn(), None)
}

fn claims_of(conn: &Connection, account: &[u8; 32]) -> Result<Vec<Claim>> {
    load_claims(conn, Some(account))
}

/// The unproven contact that session `sid` stands under, or `None` if it isn't one's.
pub fn unproven_contact(store: &Store, sid: &[u8; 16]) -> Result<Option<[u8; 32]>> {
    let c: Option<Vec<u8>> = store
        .conn()
        .query_row("SELECT c.account_id FROM session s JOIN contact c ON c.account_id = s.peer_account_id WHERE s.session_id = ?1 AND c.provisional = 1", [&sid[..]], |r| r.get(0))
        .optional()?;
    c.map(|c| arr(&c, "account_id")).transpose()
}

/// What manifest `m` says of a claim: proven, false (the device has another DIK, or is revoked), or
/// nothing, since the device may be newer than `m`.
fn claim_verdict(m: &Manifest, device: &[u8; DEVICE_ID_LEN], dik: &[u8; 16]) -> Option<bool> {
    if m.revoked.contains(device) {
        return Some(false);
    }
    m.devices.iter().find(|d| d.device_id == *device).map(|d| dik_hash(&d.dik_pub[..]) == *dik)
}

/// A proven claim: what stood under `from` here stands under `to` now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proven {
    pub from: [u8; 32],
    pub to: [u8; 32],
    pub device: [u8; DEVICE_ID_LEN],
    /// `to` was a contact already, whose new device this is.
    pub held: bool,
}

/// What [`settle_claims`] did, for the driver, whose session layer follows the store.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settled {
    pub proven: Vec<Proven>,
    /// What [`accept_manifest`] reported for the manifest that a session brought ([`confirm_claim`]),
    /// so a prekey record that waited for it is told as for any contact
    /// ([`IdentityEvent::PrekeysAcceptedLate`]; orch, 7966065250).
    pub event: Option<IdentityEvent>,
}

/// Checks the claims to be `account` (all of them: `None`) against the manifest held for it, from
/// whatever source it came (M1a §6.9; orch, 8005696475). The driver calls it after a manifest was
/// accepted, and once at its start: a stop in between leaves a claim unproven, never more.
///
/// One that the manifest contradicts stays as it is: if it ended here, whoever made it would see
/// its messages no longer acknowledged, and so that the account is a contact here. It ends with the
/// manifest its own session brings ([`confirm_claim`]), or with its time (orch, 8005889815, point 6).
pub fn settle_claims(store: &mut Store, account: Option<&[u8; 32]>, now_ms: u64) -> Result<Settled> {
    settle_claims_in(store, account, None, now_ms)
}

/// As [`settle_claims`]; `of`: a claim, and a statement for this transaction if it proves that claim.
fn settle_claims_in(store: &mut Store, account: Option<&[u8; 32]>, of: Option<(&[u8; 32], InApply<'_>)>, now_ms: u64) -> Result<Settled> {
    let claims = load_claims(store.conn(), account)?;
    if claims.is_empty() {
        return Ok(Settled::default());
    }
    txn(store, |tx, sealer| {
        let mut out = Settled::default();
        for c in &claims {
            let Some((dev, dik)) = &c.device else { continue };
            let Some((m, _)) = load_manifest_in(tx, &c.account)? else { continue };
            if claim_verdict(&m, dev, dik) == Some(true) {
                out.proven.push(prove_in(tx, c, dev)?);
                // the own other devices hear of the contact once it is whole (M5a §4.1)
                crate::syncstore::contact_changed_in(tx, sealer, &c.account, &[], now_ms)?;
            }
        }
        if let Some((contact, then)) = of
            && out.proven.iter().any(|p| p.from == *contact)
        {
            in_apply(tx, then)?;
        }
        Ok(out)
    })
}

/// Unproven contact `c` becomes the account it claims: a new final contact, or, if that account is
/// one already, a device more of it. Its session, its rows not yet sent and what is known of its
/// device go with it. What stood in the conversation here under the old id (the link bindings)
/// goes: the session layer gives it the new one. The `reintro_secret` of the request takes the place
/// of a held contact's: the requester has made the contact anew, and has no other one.
fn prove_in(tx: &Transaction<'_>, c: &Claim, device: &[u8; DEVICE_ID_LEN]) -> Result<Proven> {
    let (from, to) = (&c.contact[..], &c.account[..]);
    let done = |held| Proven { from: c.contact, to: c.account, device: *device, held };
    if from == to {
        tx.execute("UPDATE contact SET provisional = 0, provisional_until_ms = NULL, claimed_device_id = NULL, claimed_dik_hash = NULL WHERE account_id = ?1", [to])?;
        identity_due(tx, &c.account, device)?;
        return Ok(done(false));
    }
    let held: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM contact WHERE account_id = ?1 AND provisional = 0)", [to], |r| r.get(0))?;
    // a contact held already keeps its name; the new device's identity is still under way through
    // the link (`UNDER_WAY`)
    tx.execute(
        "INSERT INTO contact (account_id, display_name, name_skeleton, verified, provisional, origin_invite, added_ms, reintro_secret_sealed, came) \
         SELECT ?2, display_name, name_skeleton, 0, 0, origin_invite, added_ms, reintro_secret_sealed, came FROM contact WHERE account_id = ?1 \
         ON CONFLICT (account_id) DO UPDATE SET provisional = 0, provisional_until_ms = NULL, claimed_device_id = ?3, claimed_dik_hash = NULL, \
         claimed_account_id = NULL, origin_invite = excluded.origin_invite, reintro_secret_sealed = coalesce(excluded.reintro_secret_sealed, reintro_secret_sealed), \
         came = CASE WHEN excluded.came IS NULL THEN contact.came ELSE CAST(coalesce(contact.came, x'') || excluded.came AS BLOB) END",
        params![from, to, &device[..]],
    )?;
    tx.execute("UPDATE session SET peer_account_id = ?2 WHERE peer_account_id = ?1", params![from, to])?;
    tx.execute("UPDATE outbox SET to_account = ?2 WHERE to_account = ?1", params![from, to])?;
    tx.execute("UPDATE pending_content SET conv_id = ?2, sender_account = ?2 WHERE conv_id = ?1", params![from, to])?;
    // the session brings its number along when it is loaded or added under `to` (M1b §3.7)
    tx.execute("DELETE FROM session_number WHERE account_id = ?1", [from])?;
    tx.execute("UPDATE OR REPLACE contact_endpoint SET account_id = ?2 WHERE account_id = ?1", params![from, to])?;
    // nothing that waits for a receipt goes to it before (§5.4); what is there goes along all the same
    tx.execute("UPDATE OR REPLACE identity_sent SET account_id = ?2 WHERE account_id = ?1", params![from, to])?;
    // the way to the invite's tag while this account's own invite is being joined stays
    let joining: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM joining WHERE inviter_account = ?1 AND state < 4)", [to], |r| r.get(0))?;
    if joining {
        tx.execute("DELETE FROM contact_route WHERE account_id = ?1", [from])?;
    } else {
        tx.execute("UPDATE OR REPLACE contact_route SET account_id = ?2 WHERE account_id = ?1", params![from, to])?;
    }
    drop_conversation(tx, &c.contact)?;
    tx.execute("DELETE FROM contact WHERE account_id = ?1", [from])?;
    identity_due(tx, &c.account, device)?;
    Ok(done(held))
}

/// Marks this account's manifest, prekey records and address key set as due to `device` (M5a §4.5,
/// `identity_due`): the driver sends them in its next step, or after a stop (M1a §6.9, step 3).
fn identity_due(tx: &Transaction<'_>, account_id: &[u8; 32], device: &[u8; DEVICE_ID_LEN]) -> Result<()> {
    use hp_wire::session::ctype;
    for what in [ctype::MANIFEST, ctype::PREKEY, ctype::ADDRESS_KEY_SET] {
        tx.execute("INSERT OR IGNORE INTO identity_due (to_account, to_device, what) VALUES (?1, ?2, ?3)", params![&account_id[..], &device[..], what])?;
    }
    Ok(())
}

/// The `to_device` of an `identity_due` row for every device of a contact whose manifest is not here
/// yet: a restore brings contacts without their devices (M5a §6.3 step 3).
pub const DEVICES_UNKNOWN: [u8; DEVICE_ID_LEN] = [0; DEVICE_ID_LEN];

/// Marks what this account sends of type `what` as due to every device of contact `account_id`: to
/// those of its manifest, or, without one here, to whichever its first manifest names.
pub fn owe_contact_in(tx: &Transaction<'_>, account_id: &[u8; 32], what: u8) -> core::result::Result<(), hp_store::sql::Error> {
    tx.execute("INSERT OR IGNORE INTO identity_due (to_account, to_device, what) VALUES (?1, ?2, ?3)", params![&account_id[..], &DEVICES_UNKNOWN[..], what])?;
    let bytes: Option<Vec<u8>> = tx.query_row("SELECT bytes FROM manifest WHERE account_id = ?1", [&account_id[..]], |r| r.get(0)).optional()?;
    match bytes.map(|b| Manifest::decode(&b)) {
        Some(Ok(m)) => name_owed_devices(tx, account_id, m.devices.iter().map(|d| &d.device_id)),
        _ => Ok(()),
    }
}

/// The devices of contact `account_id` are known: what was due to all of them is due to each.
fn name_owed_devices<'a>(tx: &Transaction<'_>, account_id: &[u8; 32], devices: impl Iterator<Item = &'a [u8; DEVICE_ID_LEN]>) -> core::result::Result<(), hp_store::sql::Error> {
    for d in devices {
        tx.execute(
            "INSERT OR IGNORE INTO identity_due (to_account, to_device, what) SELECT to_account, ?2, what FROM identity_due WHERE to_account = ?1 AND to_device = ?3",
            params![&account_id[..], &d[..], &DEVICES_UNKNOWN[..]],
        )?;
    }
    tx.execute("DELETE FROM identity_due WHERE to_account = ?1 AND to_device = ?2", params![&account_id[..], &DEVICES_UNKNOWN[..]])?;
    Ok(())
}

/// Deletes the conversation with `account_id`, its messages and all.
fn drop_conversation(tx: &Transaction<'_>, account_id: &[u8; 32]) -> Result<()> {
    let conv = hash(account_id);
    tx.execute("DELETE FROM message_parent WHERE conv_id = ?1", [&conv[..16]])?;
    tx.execute("DELETE FROM conversation WHERE conv_id = ?1", [&conv[..16]])?;
    Ok(())
}

/// Checks the manifest an unproven contact sent against its claim (M1a §6.9). Proven, it is stored
/// and the contact stands under its account; else the unproven contact goes with all it had. The
/// manifest may prove other claims to be that account too.
pub fn confirm_claim(store: &mut Store, contact: &[u8; 32], manifest_bytes: &[u8], now_ms: u64) -> Result<core::result::Result<Settled, IdentityEvent>> {
    confirm_claim_in(store, contact, manifest_bytes, now_ms, None)
}

/// As [`confirm_claim`], with `then` in the transaction that ends the claim (M5a §7.7): the one
/// that proves it, or the one that deletes the unproven contact. A stop before it leaves the claim
/// as it was, and the manifest stored in between only as one that came from anywhere.
pub fn confirm_claim_in(store: &mut Store, contact: &[u8; 32], manifest_bytes: &[u8], now_ms: u64, then: InApply<'_>) -> Result<core::result::Result<Settled, IdentityEvent>> {
    let Some(c) = unproven(store)?.into_iter().find(|c| c.contact == *contact) else { return Err(IdentityError::Corrupt("no provisional contact")) };
    let listed = match (verify_manifest(manifest_bytes, Some(&c.account)), &c.device) {
        (Ok(m), Some((dev, dik))) => claim_verdict(&m, dev, dik) == Some(true),
        _ => false,
    };
    if listed {
        let event = match accept_manifest(store, manifest_bytes, Some(&c.account), now_ms) {
            Ok((_, event)) => event,
            // the one here is newer and stands: it decides below
            Err(IdentityError::StaleVersion { .. } | IdentityError::RevivedDevice) => None,
            Err(e) => return Err(e),
        };
        let mut settled = settle_claims_in(store, Some(&c.account), Some((contact, then)), now_ms)?;
        settled.event = event;
        if settled.proven.iter().any(|p| p.from == c.contact) {
            return Ok(Ok(settled));
        }
        if !settled.proven.is_empty() {
            // the manifest here is newer: it has revoked this device, and proves another claim
            drop_contact(store, contact, then)?;
            return Ok(Ok(settled));
        }
    }
    drop_contact(store, contact, then)?;
    Ok(Err(IdentityEvent::RequestIdentityMismatch { claimed: c.account }))
}

/// [`confirm_claim`] for the oldest claim to be `claimed`. `Ok(Ok(event))`: [`Settled::event`].
pub fn confirm_provisional(store: &mut Store, claimed: &[u8; 32], manifest_bytes: &[u8], now_ms: u64) -> Result<core::result::Result<Option<IdentityEvent>, IdentityEvent>> {
    let Some(c) = claims_of(store.conn(), claimed)?.into_iter().next() else { return Err(IdentityError::Corrupt("no provisional contact")) };
    Ok(confirm_claim(store, &c.contact, manifest_bytes, now_ms)?.map(|s| s.event))
}

/// Deletes an unproven contact with all it had here (M1a §6.9). The caller deletes its mailbox
/// bucket after the commit.
fn drop_contact_in(tx: &Transaction<'_>, account_id: &[u8; 32]) -> Result<()> {
    let own_id: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM contact WHERE account_id = ?1 AND claimed_account_id IS NOT NULL)", [&account_id[..]], |r| r.get(0))?;
    drop_contact_sessions(tx, account_id)?;
    drop_finished_join(tx, account_id)?;
    tx.execute("DELETE FROM contact WHERE account_id = ?1", [&account_id[..]])?;
    drop_waiting_prekeys(tx, &account_id[..])?;
    tx.execute("DELETE FROM mailbox_own WHERE account_id = ?1", [&account_id[..]])?;
    tx.execute("DELETE FROM message WHERE sender_account_id = ?1", [&account_id[..]])?;
    crate::mailbox_store::end_duty(tx, account_id)?;
    drop_forwards(tx, account_id)?;
    drop_pending(tx, account_id)?;
    if own_id {
        // nothing else can stand under an id of its own
        drop_conversation(tx, account_id)?;
        tx.execute("DELETE FROM outbox WHERE to_account = ?1", [&account_id[..]])?;
        tx.execute("DELETE FROM contact_route WHERE account_id = ?1", [&account_id[..]])?;
    }
    Ok(())
}

/// The unproven contacts that claim to be `account_id`, which is blocked now: all go, in the
/// block's transaction.
pub(crate) fn drop_claims(tx: &Transaction<'_>, account_id: &[u8; 32]) -> Result<()> {
    for c in claims_of(tx, account_id)? {
        if c.contact != *account_id {
            drop_contact_in(tx, &c.contact)?;
        }
    }
    Ok(())
}

fn drop_contact(store: &mut Store, account_id: &[u8; 32], then: InApply<'_>) -> Result<()> {
    txn(store, |tx, _| {
        drop_contact_in(tx, account_id)?;
        in_apply(tx, then)
    })?;
    crate::mailbox_store::drop_owner_bucket(store, account_id);
    store.note_key_deletion();
    Ok(())
}

/// Deletes provisional contacts past `INVITE_LIFETIME` (M1a §6.9). Returns their accounts: the
/// driver forgets their sessions too.
pub fn provisional_tick(store: &mut Store, now_ms: u64) -> Result<Vec<[u8; 32]>> {
    let ids: Vec<Vec<u8>> = {
        let mut st = store.conn().prepare("SELECT account_id FROM contact WHERE provisional = 1 AND provisional_until_ms <= ?1")?;
        let it = st.query_map([now_ms as i64], |r| r.get(0))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    let mut out = Vec::with_capacity(ids.len());
    for id in &ids {
        let id = arr(id, "account_id")?;
        drop_contact(store, &id, None)?;
        out.push(id);
    }
    Ok(out)
}

/// Whether `account_id` is a contact, and whether provisional (an accepted request claims to be it,
/// and nothing has proven that yet).
pub fn contact_state(store: &Store, account_id: &[u8; 32]) -> Result<Option<bool>> {
    Ok(store
        .conn()
        .query_row("SELECT min(provisional) FROM contact WHERE account_id = ?1 OR claimed_account_id = ?1", [&account_id[..]], |r| Ok(r.get::<_, Option<i64>>(0)?.map(|p| p != 0)))
        .optional()?
        .flatten())
}

// ------------------------------------------------------------- contacts, address key sets, blocking

/// How a contact's address key set was taken (step 6a).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AksOutcome {
    /// Stored and usable: it names a manifest no newer than the one held for the contact.
    Stored,
    /// Stored, waiting for the manifest it names; used once that manifest arrives, deleted if a
    /// manifest arrives that no longer lists the device that sent it.
    Waiting,
    /// Not stored: its version repeats one stored from the same sending device, or it ranks below
    /// the sets kept.
    Ignored,
    /// Not stored: it names a newer manifest, and its sending device is not known.
    Dropped,
}

/// Which stored sets count for an account: those that name a manifest no newer than the one held
/// for it, or all of them while none is held (step 6a). The SQL condition on `a`, an
/// `address_key_set` row.
const USABLE: &str = "a.manifest_version <= coalesce((SELECT m.version FROM manifest m WHERE m.account_id = a.account_id), 9223372036854775807)";

/// Adds a final contact with its address key set (M1 harness and tests; in the product this follows
/// the manifest exchange of §6.9 inside the session). No sending device is known, so a set that
/// names a newer manifest than the one held is dropped ([`accept_contact_aks`]).
pub fn add_contact(store: &mut Store, account_id: &[u8; 32], name: &str, set: &AddressKeySet, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<()> {
    accept_contact_aks(store, account_id, name, set, None, now_ms, rng).map(|_| ())
}

/// Takes a contact's address key set, sent by its device `from_device` (`None` when not known:
/// only content that came from the session's own peer device, inline or by a pointer, names it),
/// and adds the contact if it is new (step 6a; the gap in Cloud helper's 7778160678 on orch's
/// ruling 1; Stand-in's A1 and A2 in 7778249499).
///
/// - Sets rank by `(manifest_version, aks_version)`. The set is not signed, so its
///   `manifest_version` is its sender's claim: a set that names a newer manifest than the one
///   held waits, kept with its sender, and only while a known device sent it. When a manifest
///   arrives, waiting sets whose sender it does not list are deleted ([`accept_manifest`]), so a
///   revoked device's set never becomes usable later. Any current device may deliver the
///   account's set, not only the one that made it.
/// - Sets are stored per `(sending device, aks_version)`: a set that repeats a version stored
///   from the same sending device is ignored, never written over it, but one from another device
///   is kept beside it, so a guess sent ahead by a device that is later dropped cannot hide the
///   real set with the same pair (A2).
/// - At most one waiting set per sending device (the higher pair), so no device can push out
///   another's; the two highest usable pairs are kept (§8.3), one set for each.
/// - Versions above `i64::MAX` are refused: the store could not rank them.
pub fn accept_contact_aks(store: &mut Store, account_id: &[u8; 32], name: &str, set: &AddressKeySet, from_device: Option<[u8; DEVICE_ID_LEN]>, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<AksOutcome> {
    let (Ok(v), Ok(mv)) = (i64::try_from(set.aks_version), i64::try_from(set.manifest_version)) else {
        return Err(IdentityError::InvalidInput("address key set version past the store's range"));
    };
    let held: Option<i64> = store.conn().query_row("SELECT version FROM manifest WHERE account_id = ?1", [&account_id[..]], |r| r.get(0)).optional()?;
    let waits = held.is_some_and(|h| mv > h);
    if waits && from_device.is_none() {
        return Ok(AksOutcome::Dropped);
    }
    let from = from_device.as_ref().map(|d| &d[..]);
    let repeated: Option<i64> = store
        .conn()
        .query_row("SELECT 1 FROM address_key_set WHERE account_id = ?1 AND aks_version = ?2 AND from_device IS ?3", params![&account_id[..], v, from], |r| r.get(0))
        .optional()?;
    if repeated.is_some() {
        return Ok(AksOutcome::Ignored);
    }
    let n = normalize_name(name.as_bytes());
    let mut enc = set.encode()?;
    let sealed = store.sealer().seal(rng, "address_key_set", "keys_sealed", &aks_row_key_from(account_id, set.aks_version, from_device.as_ref()), &enc)?;
    enc.zeroize();
    let kept = txn(store, |tx, sealer| {
        tx.execute(
            "INSERT INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, ?2, ?3, ?4) ON CONFLICT (account_id) DO NOTHING",
            params![&account_id[..], n, skeleton(&n), now_ms as i64],
        )?;
        // before the own other devices are told of the contact
        take_join_secret(tx, account_id)?;
        tx.execute(
            "INSERT INTO address_key_set (account_id, aks_version, manifest_version, from_device, effective_epoch, intro_permitted, keys_sealed, received_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![&account_id[..], v, mv, from, set.effective_epoch as i64, i64::from(set.intro_key.is_some()), sealed, now_ms as i64],
        )?;
        prune_contact_sets(tx, sealer, account_id)?;
        crate::syncstore::contact_changed_in(tx, sealer, account_id, &[], now_ms)?;
        let kept: Option<i64> =
            tx.query_row("SELECT 1 FROM address_key_set WHERE account_id = ?1 AND aks_version = ?2 AND from_device IS ?3", params![&account_id[..], v, from], |r| r.get(0)).optional()?;
        Ok(kept.is_some())
    })?;
    Ok(match (kept, waits) {
        (false, _) => AksOutcome::Ignored,
        (true, true) => AksOutcome::Waiting,
        (true, false) => AksOutcome::Stored,
    })
}

/// Deletes `account_id`'s sets that waited on a manifest newer than `held` (the version held until
/// now) and whose sending device `devices` (the new manifest's) does not list (step 6a). A waiting
/// row always has a sender; one without is deleted too.
fn drop_unlisted_waiting(tx: &Transaction<'_>, account_id: &[u8; 32], held: u64, devices: &[DeviceEntry]) -> Result<()> {
    let Ok(held) = i64::try_from(held) else { return Ok(()) };
    let rows: Vec<(i64, Option<Vec<u8>>)> = {
        let mut st = tx.prepare("SELECT rowid, from_device FROM address_key_set WHERE account_id = ?1 AND manifest_version > ?2")?;
        let it = st.query_map(params![&account_id[..], held], |r| Ok((r.get(0)?, r.get(1)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    for (row, from) in rows {
        let listed = from.is_some_and(|d| devices.iter().any(|x| x.device_id[..] == d[..]));
        if !listed {
            tx.execute("DELETE FROM address_key_set WHERE rowid = ?1", [row])?;
        }
    }
    Ok(())
}

/// Keeps a contact's two highest usable pairs, one set for each ([`usable_rows`]), and, per
/// sending device still in the held manifest, its highest waiting set; deletes the rest (step 6a,
/// [`accept_contact_aks`]).
pub(crate) fn prune_contact_sets(tx: &Transaction<'_>, sealer: &ColumnSealer, account_id: &[u8; 32]) -> Result<()> {
    let manifest: Option<Vec<u8>> = tx.query_row("SELECT bytes FROM manifest WHERE account_id = ?1", [&account_id[..]], |r| r.get(0)).optional()?;
    let (held, devices): (Option<u64>, Vec<[u8; DEVICE_ID_LEN]>) = match manifest {
        Some(b) => {
            let m = Manifest::decode(&b)?;
            (Some(m.version), m.devices.iter().map(|d| d.device_id).collect())
        }
        None => (None, Vec::new()),
    };
    let keep_usable = usable_rows(tx, sealer, account_id, 2)?;
    let rows: Vec<(i64, i64, Option<Vec<u8>>)> = {
        let mut st = tx.prepare("SELECT rowid, manifest_version, from_device FROM address_key_set WHERE account_id = ?1 ORDER BY manifest_version DESC, aks_version DESC, rowid")?;
        let it = st.query_map([&account_id[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    let mut waiting_from: Vec<Vec<u8>> = Vec::new();
    for (row, mv, from) in rows {
        let waits = held.is_some_and(|h| mv as u64 > h);
        let keep = if !waits {
            keep_usable.iter().any(|u| u.rowid == row)
        } else {
            match from {
                Some(d) if devices.iter().any(|x| x[..] == d[..]) && !waiting_from.contains(&d) => {
                    waiting_from.push(d);
                    true
                }
                _ => false,
            }
        };
        if !keep {
            tx.execute("DELETE FROM address_key_set WHERE rowid = ?1", [row])?;
        }
    }
    Ok(())
}

/// One stored set: its row, version, `(manifest_version, aks_version)` pair and sending device.
struct AksRow {
    rowid: i64,
    pair: (u64, u64),
    from: Option<[u8; DEVICE_ID_LEN]>,
}

impl AksRow {
    fn version(&self) -> u64 {
        self.pair.1
    }
}

/// `account_id`'s `n` highest usable pairs, highest first, one row for each (step 6a). Sets of a
/// contact are keyed by sending device too (A2), so two rows can share a pair; then the set with
/// the lower BLAKE3 of its 318 B encoding stands for it, as on own devices (orch's tie rule,
/// `sync::aks_tie_wins`), and of two equal sets the one stored first.
fn usable_rows(conn: &Connection, sealer: &ColumnSealer, account_id: &[u8; 32], n: usize) -> Result<Vec<AksRow>> {
    let rows: Vec<(i64, i64, i64, Option<Vec<u8>>)> = {
        let mut st = conn.prepare(&format!(
            "SELECT a.rowid, a.manifest_version, a.aks_version, a.from_device FROM address_key_set a WHERE a.account_id = ?1 AND {USABLE} ORDER BY a.manifest_version DESC, a.aks_version DESC, a.rowid"
        ))?;
        let it = st.query_map([&account_id[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    let mut out: Vec<AksRow> = Vec::new();
    // the set of the last row in `out`, opened only once its pair is held twice
    let mut best: Option<AddressKeySet> = None;
    for (rowid, mv, v, from) in rows {
        let pair = (mv as u64, v as u64);
        let from = match from {
            Some(d) => Some(arr(&d, "address_key_set.from_device")?),
            None => None,
        };
        let row = AksRow { rowid, pair, from };
        if let Some(last) = out.last_mut()
            && last.pair == pair
        {
            let held = match best.take() {
                Some(b) => b,
                None => open_aks_row(conn, sealer, account_id, last)?,
            };
            let set = open_aks_row(conn, sealer, account_id, &row)?;
            if crate::sync::aks_tie_wins(&held, &set)? {
                *last = row;
                best = Some(set);
            } else {
                best = Some(held);
            }
            continue;
        }
        if out.len() == n {
            break;
        }
        best = None;
        out.push(row);
    }
    Ok(out)
}

/// The public set of one `address_key_set` row (an own row gives its public part).
fn open_aks_row(conn: &Connection, sealer: &ColumnSealer, account_id: &[u8; 32], row: &AksRow) -> Result<AddressKeySet> {
    let s: Vec<u8> = conn.query_row("SELECT keys_sealed FROM address_key_set WHERE rowid = ?1", [row.rowid], |r| r.get(0))?;
    let v = sealer.open("address_key_set", "keys_sealed", &aks_row_key_from(account_id, row.version(), row.from.as_ref()), &s)?;
    if v.expose_secret().len() == OWN_ADDRESS_KEY_SET_LEN {
        return Ok(OwnAddressKeySet::decode(v.expose_secret())?.set);
    }
    let set = AddressKeySet::decode(v.expose_secret())?;
    if (set.manifest_version, set.aks_version) != row.pair {
        return Err(IdentityError::Corrupt("address key set: versions"));
    }
    Ok(set)
}

/// The version of `account_id`'s current address key set: the highest `(manifest_version,
/// aks_version)` pair among its usable sets (step 6a: a contact's set that waits for its manifest
/// is not used yet). `None` if it has none.
pub fn current_aks_version(store: &Store, account_id: &[u8; 32]) -> Result<Option<u64>> {
    Ok(usable_rows(store.conn(), store.sealer(), account_id, 1)?.first().map(AksRow::version))
}

/// `account_id`'s sets of its `n` highest usable pairs, highest first, one for each (step 6a).
pub fn usable_aks(store: &Store, account_id: &[u8; 32], n: usize) -> Result<Vec<AddressKeySet>> {
    usable_rows(store.conn(), store.sealer(), account_id, n)?.iter().map(|r| open_aks_row(store.conn(), store.sealer(), account_id, r)).collect()
}

/// [`usable_aks`] on a connection (inside a transaction).
pub(crate) fn usable_aks_conn(conn: &Connection, sealer: &ColumnSealer, account_id: &[u8; 32], n: usize) -> Result<Vec<AddressKeySet>> {
    usable_rows(conn, sealer, account_id, n)?.iter().map(|r| open_aks_row(conn, sealer, account_id, r)).collect()
}

/// `account_id`'s current address key set (the highest usable pair), public part.
pub fn current_aks(store: &Store, account_id: &[u8; 32]) -> Result<Option<AddressKeySet>> {
    Ok(usable_aks(store, account_id, 1)?.pop())
}

/// The sealed row of address key set `version` of `account_id` stored without a sending device.
fn aks_sealed(store: &Store, account_id: &[u8; 32], version: u64) -> Result<Option<Vec<u8>>> {
    Ok(store
        .conn()
        .query_row("SELECT keys_sealed FROM address_key_set WHERE account_id = ?1 AND aks_version = ?2 AND from_device IS NULL", params![&account_id[..], version as i64], |r| r.get(0))
        .optional()?)
}

/// Address key set `version` of `account_id`, as stored without a sending device: an own set
/// (M5a §7.4: the set with its `beacon_seed`; only the public set is given), or a contact's set
/// from a link, a backup or [`add_contact`]. A contact's set stored with its sending device is
/// read through [`current_aks`] and [`usable_aks`].
pub fn load_aks(store: &Store, account_id: &[u8; 32], version: u64) -> Result<Option<AddressKeySet>> {
    let Some(s) = aks_sealed(store, account_id, version)? else { return Ok(None) };
    let v = store.sealer().open("address_key_set", "keys_sealed", &aks_row_key(account_id, version), &s)?;
    if v.expose_secret().len() == OWN_ADDRESS_KEY_SET_LEN {
        return Ok(Some(OwnAddressKeySet::decode(v.expose_secret())?.set));
    }
    Ok(Some(AddressKeySet::decode(v.expose_secret())?))
}

/// M4 §6.1: whether somebody who was blocked, removed or revoked still knows the own set that stands,
/// because the next one isn't here yet: the rotation waits for its hour (`KEY_ROTATION_BATCH`), or
/// another own device blocked, and its set is on its way. Until then this device follows nobody's
/// word that something is held under its tags.
///
/// A block that another own device made is dated by that one's clock. If it runs ahead, this says yes
/// for as much longer; nothing is lost by that, since the device goes back to its own anchors.
pub fn own_set_is_known_outside(store: &Store, account_id: &[u8; 32]) -> Result<bool> {
    Ok(store.conn().query_row(
        "SELECT EXISTS (SELECT 1 FROM rotation_state WHERE pending_since_ms IS NOT NULL) \
         OR EXISTS (SELECT 1 FROM blocklist WHERE blocked_ms > (SELECT received_ms FROM address_key_set WHERE account_id = ?1 AND from_device IS NULL ORDER BY aks_version DESC LIMIT 1))",
        [&account_id[..]],
        |r| r.get(0),
    )?)
}

/// The newest own address key set.
pub fn own_aks(store: &Store, account: &Account) -> Result<AddressKeySet> {
    Ok(own_aks_full(store, account)?.set)
}

/// The current own address key set with its `beacon_seed` (M5a §7.4).
pub fn own_aks_full(store: &Store, account: &Account) -> Result<OwnAddressKeySet> {
    let v = current_aks_version(store, &account.account_id)?.ok_or(IdentityError::Corrupt("own address key set"))?;
    load_own_aks(store, &account.account_id, v)?.ok_or(IdentityError::Corrupt("own address key set"))
}

/// An own address key set version with its `beacon_seed`, `None` if that version is gone.
pub fn load_own_aks(store: &Store, account_id: &[u8; 32], version: u64) -> Result<Option<OwnAddressKeySet>> {
    let Some(s) = aks_sealed(store, account_id, version)? else { return Ok(None) };
    let v = store.sealer().open("address_key_set", "keys_sealed", &aks_row_key(account_id, version), &s)?;
    if v.expose_secret().len() != OWN_ADDRESS_KEY_SET_LEN {
        return Err(IdentityError::Corrupt("own address key set"));
    }
    let own = OwnAddressKeySet::decode(v.expose_secret())?;
    if !aks::check_own(&own) {
        return Err(IdentityError::Corrupt("own address key set: beacon key"));
    }
    Ok(Some(own))
}

/// Intro keys of every final contact that permits mutual-contact proofs (its two highest usable
/// pairs, [`usable_aks`]).
fn contact_intro_keys(store: &Store, _now_ms: u64) -> Result<Vec<([u8; 32], SecretBytes<32>)>> {
    let ids: Vec<Vec<u8>> = {
        let mut st = store.conn().prepare(&format!(
            "SELECT DISTINCT a.account_id FROM address_key_set a JOIN contact c ON c.account_id = a.account_id WHERE c.provisional = 0 AND a.intro_permitted = 1 AND {USABLE} ORDER BY a.account_id"
        ))?;
        let it = st.query_map([], |r| r.get(0))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    let mut out = Vec::new();
    for id in ids {
        let id: [u8; 32] = arr(&id, "account_id")?;
        for set in usable_aks(store, &id, 2)? {
            if let Some(k) = &set.intro_key {
                out.push((id, SecretBytes::from_array(*k.expose_secret())));
            }
        }
    }
    Ok(out)
}

/// The requester side: intro keys of own contacts that permit it, for `make_tokens`.
pub fn eligible_intro_keys(store: &Store) -> Result<Vec<SecretBytes<32>>> {
    Ok(contact_intro_keys(store, 0)?.into_iter().map(|(_, k)| k).collect())
}

/// M5a §4.5 (B9, 7801677280): what rules A and B keep for a contact that is removed or blocked
/// (watches, ids to offer, forwards and re-sends waiting, its devices a link's forward may name)
/// goes with it, in the same transaction, so nothing of it goes out if it is added again.
pub(crate) fn drop_forwards(tx: &Transaction<'_>, account_id: &[u8; 32]) -> Result<()> {
    for t in [
        "DELETE FROM forward_watch WHERE account_id = ?1",
        "DELETE FROM forward_offer WHERE account_id = ?1",
        "DELETE FROM forward_out WHERE conv_account = ?1",
        "DELETE FROM identity_due WHERE to_account = ?1",
        "DELETE FROM link_contact_device WHERE account_id = ?1",
        // and what waits for its receipts (M1a §5.4)
        "DELETE FROM identity_sent WHERE account_id = ?1",
        // and the devices a restore knows it by (§6.3 step 6)
        "DELETE FROM restored_device WHERE account_id = ?1",
    ] {
        tx.execute(t, [&account_id[..]])?;
    }
    // §4.1: receipts kept for messages that are not here yet (a conversation's id is the first
    // 16 bytes of its account's hash)
    tx.execute("DELETE FROM pending_receipt WHERE conv_id = ?1", [&hash(account_id)[..16]])?;
    Ok(())
}

/// The finished join (`joining` state 4) by an invite of an account that is removed or blocked
/// goes with it, in the same transaction: the row keeps the inviter's bundle, which names a device
/// this device would still take setups from, and the sealed link. A join under way (a new invite
/// opened meanwhile) stays at a removal; a block ends it ([`end_join`]).
pub(crate) fn drop_finished_join(tx: &Transaction<'_>, account_id: &[u8; 32]) -> Result<()> {
    tx.execute("DELETE FROM joining WHERE inviter_account = ?1 AND state = 4", [&account_id[..]])?;
    Ok(())
}

/// What a join under way with an account has on its way out, for the driver to drop with it
/// ([`block`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JoinOut {
    /// The invite's tag, to which the request's fragments and the first messages go; `None` before
    /// the request.
    pub tag: Option<[u8; 8]>,
    /// The bundles built of its outbox rows.
    pub bundles: Vec<[u8; 16]>,
}

/// The outbox rows of a join under way with account `?1`: its request's fragments (kind 2, to the
/// invite's tag; they name no account) and everything addressed to the inviter.
const JOIN_ROWS: &str = "(to_account = ?1 OR (kind = 2 AND tag0 = (SELECT tag FROM contact_route WHERE account_id = ?1)))";

/// Every join under way (states 1 to 3), by its inviter, with what it has on its way out. Read
/// before a step that may block an inviter: the block deletes the rows.
pub fn joins_under_way(conn: &Connection) -> Result<Vec<([u8; 32], JoinOut)>> {
    let mut st = conn.prepare("SELECT j.inviter_account, r.tag FROM joining j LEFT JOIN contact_route r ON r.account_id = j.inviter_account WHERE j.state < 4")?;
    let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<core::result::Result<Vec<(Vec<u8>, Option<Vec<u8>>)>, _>>()?;
    let mut out = Vec::with_capacity(rows.len());
    for (acc, tag) in rows {
        let acc = arr(&acc, "inviter_account")?;
        let tag = tag.map(|t| arr(&t, "tag")).transpose()?;
        let mut st = conn.prepare(&format!("SELECT bundle_id FROM outbox WHERE bundle_id IS NOT NULL AND {JOIN_ROWS}"))?;
        let ids = st.query_map([&acc[..]], |r| r.get(0))?.collect::<core::result::Result<Vec<Vec<u8>>, _>>()?;
        let bundles = ids.iter().map(|b| arr(b, "bundle_id")).collect::<Result<_>>()?;
        out.push((acc, JoinOut { tag, bundles }));
    }
    Ok(out)
}

/// A block ends a join under way by an invite of the account (orch's ruling, 2026-12-23), in the
/// block's own transaction: its row, the outbox rows of its request and to the inviter, the first
/// messages waiting (M4 §15.21) and the route to the invite's tag. Joining later takes a new invite.
pub(crate) fn end_join(tx: &Transaction<'_>, account_id: &[u8; 32]) -> Result<()> {
    tx.execute("DELETE FROM join_secret WHERE inviter_account = ?1", [&account_id[..]])?;
    if tx.execute("DELETE FROM joining WHERE inviter_account = ?1 AND state < 4", [&account_id[..]])? == 0 {
        return Ok(());
    }
    tx.execute(&format!("DELETE FROM outbox WHERE {JOIN_ROWS}"), [&account_id[..]])?;
    tx.execute("DELETE FROM join_queue WHERE inviter_account = ?1", [&account_id[..]])?;
    tx.execute("DELETE FROM contact_route WHERE account_id = ?1", [&account_id[..]])?;
    Ok(())
}

/// The `setup_id` (M1b §3.6) of the session that the request of a join under way with
/// `account_id` made: the inviter answers in it, so a contact's removal leaves it.
pub fn join_setup_id(conn: &Connection, account_id: &[u8; 32]) -> Result<Option<[u8; 16]>> {
    let setup: Option<Vec<u8>> =
        conn.query_row("SELECT setup FROM joining WHERE inviter_account = ?1 AND state IN (2, 3) AND setup IS NOT NULL", [&account_id[..]], |r| r.get(0)).optional()?;
    Ok(setup.map(|s| hash16(&s)))
}

/// Deletes the sessions with a removed contact, but not that of a join under way, and the numbers
/// kept for its devices (M1b §3.7 rule 1), but not that of the device such a join is with.
pub(crate) fn drop_contact_sessions(tx: &Transaction<'_>, account_id: &[u8; 32]) -> Result<()> {
    let keep = join_setup_id(tx, account_id)?;
    tx.execute("DELETE FROM session WHERE peer_account_id = ?1 AND setup_id IS NOT ?2", params![&account_id[..], keep.as_ref().map(|k| &k[..])])?;
    tx.execute("DELETE FROM session_number WHERE account_id = ?1 AND device_id NOT IN (SELECT peer_device_id FROM session WHERE peer_account_id = ?1)", [&account_id[..]])?;
    Ok(())
}

/// Blocks an account (M1a §8.5). A blocked owner's mailbox duty ends and its bucket, with what it
/// held, is deleted (M5a §5.6).
pub fn block(store: &mut Store, account_id: &[u8; 32], source: u8, now_ms: u64) -> Result<()> {
    txn(store, |tx, _| block_rows(tx, account_id, source, now_ms))?;
    crate::mailbox_store::drop_owner_bucket(store, account_id);
    store.note_key_deletion();
    Ok(())
}

/// The outbox rows that wait for `account_id`, with the bundles already built of them: messages,
/// receipts and identity objects, an address key set among them.
pub fn waiting_rows(conn: &Connection, account_id: &[u8; 32]) -> Result<Dropped> {
    let mut st = conn.prepare("SELECT out_id, bundle_id FROM outbox WHERE to_account = ?1 ORDER BY out_id")?;
    let rows = st.query_map([&account_id[..]], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<core::result::Result<Vec<(i64, Option<Vec<u8>>)>, _>>()?;
    let bundles = rows.iter().filter_map(|(_, b)| b.as_deref()).map(|b| arr(b, "outbox.bundle_id")).collect::<Result<_>>()?;
    Ok(Dropped { rows: rows.iter().map(|(r, _)| *r).collect(), bundles })
}

/// [`waiting_rows`] of every account but the own one. Read before a restore's step, which may block
/// any of them.
pub fn all_waiting_rows(conn: &Connection) -> Result<std::collections::BTreeMap<[u8; 32], Dropped>> {
    let mut st = conn.prepare("SELECT DISTINCT to_account FROM outbox WHERE to_account IS NOT NULL AND to_account NOT IN (SELECT account_id FROM account)")?;
    let accounts = st.query_map([], |r| r.get(0))?.collect::<core::result::Result<Vec<Vec<u8>>, _>>()?;
    accounts
        .iter()
        .map(|a| {
            let a = arr(a, "outbox.to_account")?;
            Ok((a, waiting_rows(conn, &a)?))
        })
        .collect()
}

/// M5a §5.3: a row of the outbox ends with a block, in the block's own transaction. Returns what
/// went, for the driver to drop it from the router too.
pub(crate) fn drop_waiting_rows(tx: &Transaction<'_>, account_id: &[u8; 32]) -> Result<Dropped> {
    let gone = waiting_rows(tx, account_id)?;
    tx.execute("DELETE FROM outbox WHERE to_account = ?1", [&account_id[..]])?;
    Ok(gone)
}

/// What the user wrote to `account_id`, up to `until_ms` if there is one, and nobody has acknowledged is
/// never sent again, on no way (orch's implementor, issue #1): `message.acked` is 2. So nothing from before a
/// block goes out once the account is unblocked and a contact again. It stays in the chat as it was, not
/// delivered.
pub(crate) fn give_up(tx: &Transaction<'_>, account_id: &[u8; 32], until_ms: Option<u64>) -> Result<()> {
    let until = until_ms.map_or(i64::MAX, |t| i64::try_from(t).unwrap_or(i64::MAX));
    // a conversation's id is the first 16 bytes of its account's hash
    tx.execute(
        "UPDATE message SET acked = 2 WHERE conv_id = ?1 AND acked = 0 AND delivery < 2 AND received_ms <= ?2 AND sender_account_id IN (SELECT account_id FROM account)",
        params![&hash(account_id)[..16], until],
    )?;
    Ok(())
}

/// [`block`]'s rows, in the caller's transaction (with its sync op: `syncstore::block_with_op`).
/// The caller deletes the blocked owner's mailbox bucket after the commit (M5a §5.6), and takes
/// what waited for the account ([`waiting_rows`], read before) out of what it holds in memory.
pub(crate) fn block_rows(tx: &Transaction<'_>, account_id: &[u8; 32], source: u8, now_ms: u64) -> Result<()> {
    tx.execute("INSERT OR IGNORE INTO blocklist (account_id, blocked_ms, source) VALUES (?1, ?2, ?3)", params![&account_id[..], now_ms as i64, source])?;
    tx.execute("DELETE FROM session WHERE peer_account_id = ?1", [&account_id[..]])?;
    tx.execute("DELETE FROM session_number WHERE account_id = ?1", [&account_id[..]])?;
    tx.execute("DELETE FROM prekey WHERE account_id = ?1", [&account_id[..]])?;
    drop_waiting_prekeys(tx, &account_id[..])?;
    tx.execute("DELETE FROM request WHERE requester_id = ?1", [&account_id[..]])?;
    tx.execute("DELETE FROM address_key_set WHERE account_id = ?1", [&account_id[..]])?;
    tx.execute("DELETE FROM contact WHERE account_id = ?1", [&account_id[..]])?;
    // a blocked account is no mailbox: its slot is freed and it is never asked again (§5.2)
    tx.execute("DELETE FROM mailbox_own WHERE account_id = ?1", [&account_id[..]])?;
    crate::mailbox_store::end_duty(tx, account_id)?;
    drop_forwards(tx, account_id)?;
    drop_finished_join(tx, account_id)?;
    end_join(tx, account_id)?;
    drop_pending(tx, account_id)?;
    drop_claims(tx, account_id)?;
    drop_waiting_rows(tx, account_id)?;
    give_up(tx, account_id, None)?;
    tx.execute("UPDATE rotation_state SET pending_since_ms = coalesce(pending_since_ms, ?1) WHERE id = 1", [now_ms as i64])?;
    Ok(())
}

pub fn unblock(store: &mut Store, account_id: &[u8; 32]) -> Result<()> {
    txn(store, |tx, _| unblock_rows(tx, account_id))
}

/// [`unblock`]'s rows, in the caller's transaction (with its sync op: `syncstore::unblock_with_op`).
pub(crate) fn unblock_rows(tx: &Transaction<'_>, account_id: &[u8; 32]) -> Result<()> {
    tx.execute("DELETE FROM blocklist WHERE account_id = ?1", [&account_id[..]])?;
    Ok(())
}

pub fn blocked(store: &Store, account_id: &[u8; 32]) -> Result<bool> {
    is_blocked(store, account_id)
}

// ------------------------------------------------------------------------ held mailbox keys

/// How a held own mailbox key is used (M5a §5.2, `mailbox_key_held.mode`).
pub(crate) const HELD_LISTEN: i64 = 1;
pub(crate) const HELD_RECOGNISE: i64 = 2;

/// A sealed held key with its row id, made before the transaction that stores it.
pub(crate) struct HeldSeal {
    id: i64,
    sealed: Vec<u8>,
}

/// The next free `mailbox_key_held` row id: ids grow, so at a cap the oldest row goes first even
/// among rows held from the same epoch.
pub(crate) fn next_held_id(store: &Store) -> Result<i64> {
    Ok(store.conn().query_row("SELECT coalesce(max(id), 0) + 1 FROM mailbox_key_held", [], |r| r.get(0))?)
}

/// Seals `key` for a new `mailbox_key_held` row with id `*next`, and moves `next` on.
pub(crate) fn seal_held(store: &Store, next: &mut i64, key: &[u8; 32], rng: &mut dyn CryptoRng) -> Result<HeldSeal> {
    let id = *next;
    *next += 1;
    let sealed = store.sealer().seal(rng, "mailbox_key_held", "key_sealed", &(id as u64).to_be_bytes(), key)?;
    Ok(HeldSeal { id, sealed })
}

pub(crate) fn insert_held(tx: &Transaction<'_>, h: &HeldSeal, mode: i64, listen_until: Option<u64>, hold_until: u64, since: u64) -> Result<()> {
    tx.execute(
        "INSERT INTO mailbox_key_held (id, key_sealed, mode, listen_until_epoch, hold_until_epoch, since_epoch) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![h.id, h.sealed, mode, listen_until.map(|e| e as i64), hold_until as i64, since as i64],
    )?;
    Ok(())
}

/// Held keys at `epoch` (§5.2): a listen row whose listening ended becomes recognise only from the
/// epoch after; rows past their hold go; beyond `MAILBOXES_MAX` listen rows and `AKS_HELD_KEYS_MAX`
/// recognise-only rows, the oldest go. Returns how many rows went.
pub(crate) fn prune_held(tx: &Transaction<'_>, epoch: u64) -> Result<usize> {
    let e = epoch as i64;
    tx.execute(
        "UPDATE mailbox_key_held SET mode = ?1, since_epoch = listen_until_epoch + 1 WHERE mode = ?2 AND listen_until_epoch < ?3",
        params![HELD_RECOGNISE, HELD_LISTEN, e],
    )?;
    let mut n = tx.execute("DELETE FROM mailbox_key_held WHERE hold_until_epoch < ?1", [e])?;
    for (mode, cap) in [(HELD_LISTEN, i64::from(MAILBOXES_MAX)), (HELD_RECOGNISE, AKS_HELD_KEYS_MAX as i64)] {
        n += tx.execute(
            "DELETE FROM mailbox_key_held WHERE mode = ?1 AND id NOT IN (SELECT id FROM mailbox_key_held WHERE mode = ?1 ORDER BY since_epoch DESC, id DESC LIMIT ?2)",
            params![mode, cap],
        )?;
    }
    Ok(n)
}

/// A rotation caused by a block or a revocation at `epoch` (orch, 2026-12-16): the blocked contact
/// or revoked device knows the released keys too, so no released key stays in the interest filter
/// longer than the old set does (`AKS_OLD_LISTEN`); after that it is recognise only until its end.
pub(crate) fn shorten_listening(tx: &Transaction<'_>, epoch: u64) -> Result<()> {
    tx.execute(
        "UPDATE mailbox_key_held SET listen_until_epoch = min(listen_until_epoch, ?1) WHERE mode = ?2",
        params![aks::listen_until(epoch) as i64, HELD_LISTEN],
    )?;
    Ok(())
}

/// Seals the mailbox keys of the own set being superseded, to be held recognise only.
pub(crate) fn seal_old_set_keys(store: &Store, cur: &AddressKeySet, next: &mut i64, rng: &mut dyn CryptoRng) -> Result<Vec<HeldSeal>> {
    cur.mbox_keys.iter().map(|k| seal_held(store, next, k.expose_secret(), rng)).collect()
}

/// The own other devices that manifest `m` lists.
fn other_devices(m: &Manifest, account: &Account) -> Vec<[u8; DEVICE_ID_LEN]> {
    m.devices.iter().map(|d| d.device_id).filter(|d| *d != account.device.device_id).collect()
}

/// Marks the own set `cur` as superseded at `epoch`: listened on through `listen_until` and then
/// deleted (M1a §8.3). Its mailbox keys (`held`, from [`seal_old_set_keys`]) are held recognise
/// only, never listened on, until `hold_until`: mailboxes keep what arrived under them for
/// `MAILBOX_HOLD_EPOCHS` (M5a §5.2).
pub(crate) fn supersede_own_set(tx: &Transaction<'_>, account_id: &[u8; 32], cur: &AddressKeySet, held: &[HeldSeal], epoch: u64) -> Result<()> {
    let until = aks::listen_until(epoch);
    tx.execute(
        "UPDATE address_key_set SET listen_until_epoch = ?1 WHERE account_id = ?2 AND aks_version = ?3",
        params![until as i64, &account_id[..], cur.aks_version as i64],
    )?;
    for h in held {
        insert_held(tx, h, HELD_RECOGNISE, None, aks::hold_until(until), epoch)?;
    }
    prune_held(tx, epoch)?;
    Ok(())
}

/// Deletes old own sets past their listening (M1a §8.3), held mailbox keys past their hold or
/// over a cap (M5a §5.2), and the devices a restore's blob named, after `RESTORE_BEACON_HOLD`
/// (§6.3 step 6). Returns how many keys and sets went.
fn delete_old_own_sets(store: &mut Store, account_id: &[u8; 32], epoch: u64) -> Result<usize> {
    txn(store, |tx, _| {
        let n = tx.execute(
            "DELETE FROM address_key_set WHERE account_id = ?1 AND listen_until_epoch IS NOT NULL AND listen_until_epoch < ?2",
            params![&account_id[..], epoch as i64],
        )?;
        tx.execute("DELETE FROM restored_device WHERE until_epoch < ?1", [epoch as i64])?;
        Ok(n + prune_held(tx, epoch)?)
    })
}

/// Own mailbox keys held after a release or a rotation (M5a §5.2).
pub struct HeldMailboxKeys {
    /// Released mailboxes' keys whose tags go in the interest filter today.
    pub listen: Vec<hp_wire::SecretKey32>,
    /// Every held key, listened on or not: a bundle a mailbox still holds under one is recognised
    /// and accepted.
    pub recognise: Vec<hp_wire::SecretKey32>,
}

/// The held own mailbox keys at `epoch`.
pub fn held_mailbox_keys(store: &Store, epoch: u64) -> Result<HeldMailboxKeys> {
    let rows: Vec<(i64, Vec<u8>, i64, Option<i64>)> = {
        let mut st = store.conn().prepare("SELECT id, key_sealed, mode, listen_until_epoch FROM mailbox_key_held WHERE hold_until_epoch >= ?1 ORDER BY id")?;
        let it = st.query_map([epoch as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    let mut out = HeldMailboxKeys { listen: Vec::new(), recognise: Vec::new() };
    for (id, sealed, mode, until) in rows {
        let k = store.sealer().open_array::<32>("mailbox_key_held", "key_sealed", &(id as u64).to_be_bytes(), &sealed)?;
        if mode == HELD_LISTEN && until.is_some_and(|u| u >= epoch as i64) {
            out.listen.push(hp_wire::SecretKey32::from_bytes(*k.expose_secret()));
        }
        out.recognise.push(hp_wire::SecretKey32::from_bytes(*k.expose_secret()));
    }
    Ok(out)
}

/// Applies a [`crate::mailbox::plan`] (M5a §5.2) in one transaction: each released slot's key moves
/// to the held keys, listened on for `MAILBOX_HOLD_EPOCHS`, and the slot is free at once; each new
/// mailbox gets a fresh key in its slot, asked from now. A blocked account is never asked. Returns
/// the `MailboxAsk`s to send (to every device of that contact); the caller also sends each released
/// mailbox its `MailboxRelease`.
pub fn apply_mailbox_plan(store: &mut Store, plan: &crate::mailbox::SlotPlan, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<([u8; 32], hp_wire::sync::MailboxAsk)>> {
    txn(store, |tx, sealer| apply_mailbox_plan_tx(tx, sealer, plan, now_ms, rng))
}

/// [`apply_mailbox_plan`] in the caller's transaction, with the ops that tell the own other devices.
pub(crate) fn apply_mailbox_plan_tx(tx: &Transaction<'_>, sealer: &ColumnSealer, plan: &crate::mailbox::SlotPlan, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<([u8; 32], hp_wire::sync::MailboxAsk)>> {
    let epoch = aks::tag_epoch(now_ms);
    let until = aks::release_until(epoch);
    let mut next = next_held_id_tx(tx)?;
    for (slot, acc) in &plan.release {
        let row: Option<Vec<u8>> = tx.query_row("SELECT key_sealed FROM mailbox_own WHERE slot = ?1 AND account_id = ?2", params![slot, &acc[..]], |r| r.get(0)).optional()?;
        let Some(sealed) = row else { return Err(IdentityError::InvalidInput("released mailbox not in its slot")) };
        let key = sealer.open_array::<32>("mailbox_own", "key_sealed", &[*slot], &sealed)?;
        hold_tx(tx, sealer, rng, &mut next, key.expose_secret(), HELD_LISTEN, Some(until), until, epoch)?;
        tx.execute("DELETE FROM mailbox_own WHERE slot = ?1", [slot])?;
    }
    let mut asks = Vec::with_capacity(plan.ask.len());
    for (slot, acc) in &plan.ask {
        if u32::from(*slot) >= MAILBOXES_MAX {
            return Err(IdentityError::InvalidInput("mailbox slot"));
        }
        if tx.query_row("SELECT 1 FROM blocklist WHERE account_id = ?1", [&acc[..]], |_| Ok(())).optional()?.is_some() {
            continue;
        }
        let key = new_key32(rng);
        let sealed = sealer.seal(rng, "mailbox_own", "key_sealed", &[*slot], key.expose_secret())?;
        tx.execute("INSERT INTO mailbox_own (slot, account_id, key_sealed, state, asked_ms) VALUES (?1, ?2, ?3, 1, ?4)", params![slot, &acc[..], sealed, now_ms as i64])?;
        asked_anew(tx, *slot)?;
        asks.push((*acc, hp_wire::sync::MailboxAsk { slot: *slot, key, quota: MAILBOX_QUOTA_PER_OWNER }));
    }
    prune_held(tx, epoch)?;
    Ok(asks)
}

/// Moves the key of `slot`'s own mailbox row to a held listen row and deletes the row, in `tx`, as
/// [`apply_mailbox_plan`] does for a release made here (M5a §5.2): for a release, or a row another
/// own device's `MailboxChoice` displaced. Returns the row's account, `None` for an empty slot.
pub(crate) fn release_slot(tx: &Transaction<'_>, sealer: &ColumnSealer, rng: &mut dyn CryptoRng, slot: u8, epoch: u64) -> Result<Option<[u8; 32]>> {
    let row: Option<(Vec<u8>, Vec<u8>)> =
        tx.query_row("SELECT account_id, key_sealed FROM mailbox_own WHERE slot = ?1", [slot], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    let Some((acc, sealed)) = row else { return Ok(None) };
    let key = sealer.open_array::<32>("mailbox_own", "key_sealed", &[slot], &sealed)?;
    let until = aks::release_until(epoch);
    hold_tx(tx, sealer, rng, &mut next_held_id_tx(tx)?, key.expose_secret(), HELD_LISTEN, Some(until), until, epoch)?;
    tx.execute("DELETE FROM mailbox_own WHERE slot = ?1", [slot])?;
    prune_held(tx, epoch)?;
    Ok(Some(arr(&acc, "account_id")?))
}

/// Whether `slot`'s own mailbox row holds a key that a newer own set dropped (`mailbox_own.dropped`).
pub(crate) fn mailbox_dropped(conn: &Connection, slot: u8) -> Result<bool> {
    Ok(conn.query_row("SELECT dropped FROM mailbox_own WHERE slot = ?1", [slot], |r| r.get::<_, i64>(0)).optional()? == Some(1))
}

/// Whether an `accept` has come since the newest ask to `slot`'s mailbox (`mailbox_own.accepted`,
/// M5a §5.2): the first device of the contact to answer has settled that ask, so a `full` changes
/// nothing. An active mailbox that is asked again, with a new key, has not answered yet.
pub(crate) fn mailbox_accepted(conn: &Connection, slot: u8) -> Result<bool> {
    Ok(conn.query_row("SELECT accepted FROM mailbox_own WHERE slot = ?1", [slot], |r| r.get::<_, i64>(0)).optional()? == Some(1))
}

/// When the mailbox of `slot` was last asked by this device with a new key, 0 if not since its row was
/// written (`mailbox_own.rekeyed_ms`).
pub(crate) fn mailbox_rekeyed_ms(conn: &Connection, slot: u8) -> Result<u64> {
    Ok(conn.query_row("SELECT rekeyed_ms FROM mailbox_own WHERE slot = ?1", [slot], |r| r.get::<_, i64>(0)).optional()?.unwrap_or(0).max(0) as u64)
}

/// The asked and active mailboxes' slots whose key may leave this device: what a set with new
/// mailbox keys owes a `MailboxChoice` op for ([`SetOwed`]).
pub fn mailbox_op_slots(store: &Store) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for (slot, _, _) in mailbox_rows(store)? {
        if !mailbox_dropped(store.conn(), slot)? {
            out.push(slot);
        }
    }
    Ok(out)
}

fn same_key(a: &[u8; 32], b: &[u8; 32]) -> bool {
    bool::from(subtle::ConstantTimeEq::ct_eq(&a[..], &b[..]))
}

/// Every held own mailbox key (`mailbox_key_held`), with its row id and mode: a key that an own set
/// had and a newer one dropped is among them for `MAILBOX_HOLD_EPOCHS` and more, and so is one
/// released here.
fn held_rows(conn: &Connection, sealer: &ColumnSealer) -> Result<Vec<(i64, i64, SecretBytes<32>)>> {
    let rows: Vec<(i64, i64, Vec<u8>)> = {
        let mut st = conn.prepare("SELECT id, mode, key_sealed FROM mailbox_key_held ORDER BY id")?;
        let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    rows.into_iter().map(|(id, mode, sealed)| Ok((id, mode, sealer.open_array::<32>("mailbox_key_held", "key_sealed", &(id as u64).to_be_bytes(), &sealed)?))).collect()
}

/// Whether `key` is a held own mailbox key.
pub(crate) fn is_held(conn: &Connection, sealer: &ColumnSealer, key: &[u8; 32]) -> Result<bool> {
    Ok(held_rows(conn, sealer)?.iter().any(|(_, _, k)| same_key(k.expose_secret(), key)))
}

/// Marks the own mailbox rows whose key a newer own set dropped (M5a §4.3): the key is not in the
/// own set that stands, and it is held, so an own set had it or it was released here. A mark stays
/// after the held key is gone, until the row gets another key; it goes when the standing set has the
/// key. With `all` (a device just linked, which holds no old keys) every key that is not in the set
/// counts as dropped.
pub(crate) fn mark_dropped_tx(tx: &Transaction<'_>, sealer: &ColumnSealer, account_id: &[u8; 32], all: bool) -> Result<()> {
    for (slot, dropped) in dropped_changes(tx, sealer, account_id, all)? {
        tx.execute("UPDATE mailbox_own SET dropped = ?1 WHERE slot = ?2", params![i64::from(dropped), slot])?;
    }
    Ok(())
}

/// The marks [`mark_dropped_tx`] sets and clears: (slot, dropped).
fn dropped_changes(conn: &Connection, sealer: &ColumnSealer, account_id: &[u8; 32], all: bool) -> Result<Vec<(u8, bool)>> {
    let mut changes = Vec::new();
    let rows: Vec<(u8, Vec<u8>, i64)> = {
        let mut st = conn.prepare("SELECT slot, key_sealed, dropped FROM mailbox_own ORDER BY slot")?;
        let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    if rows.is_empty() {
        return Ok(changes);
    }
    let Some(set) = current_aks_tx(conn, sealer, account_id)? else { return Ok(changes) };
    let held = held_rows(conn, sealer)?;
    for (slot, sealed, was) in rows {
        let key = sealer.open_array::<32>("mailbox_own", "key_sealed", &[slot], &sealed)?;
        let in_set = set.mbox_keys.iter().any(|k| same_key(k.expose_secret(), key.expose_secret()));
        let dropped = !in_set && (was == 1 || all || held.iter().any(|(_, _, k)| same_key(k.expose_secret(), key.expose_secret())));
        if dropped != (was == 1) {
            changes.push((slot, dropped));
        }
    }
    Ok(changes)
}

/// [`mailbox_update`] on the device that runs the choice (an account's only device always does).
pub fn mailbox_update_tick(store: &mut Store, account: &Account, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Option<Rotation>> {
    mailbox_update(store, account, true, now_ms, rng)
}

/// A mailbox update (M5a V6, §5.2): once the keys of the active mailboxes are no
/// longer the current own set's `mbox_keys` (a mailbox accepted, or one released), a new own set
/// version that keeps `tag_key`, `addr_key`, `intro_key` and the beacon key and changes only the
/// mailbox keys. Contacts get it like a rotation's set and cannot tell the two apart. Batched with
/// rotations: at most one per `KEY_ROTATION_BATCH` (`rotation_state.last_rotation_ms`), and none
/// while a rotation is pending, which folds the update in. The old set is listened on for
/// `AKS_OLD_LISTEN` epochs as after a rotation; a mailbox key that the new set drops is held. Its
/// transaction marks the new set unsent, as [`rotation_tick`] does.
///
/// **Rows and set disagree** (§4.3): the set that stands, or a row, may come from another own
/// device, whose other op is not here yet.
/// - A row's key that a newer set dropped ([`mark_dropped_tx`]) never goes into a set again: the
///   other device replaced it because of a block or a revocation, or its mailbox update won.
/// - A key of the set with no row here, and not released here, stays: its op is on its way.
/// - A mailbox accepted here goes in at once. One that another own device's op brought is that
///   device's to publish. If such a row stands where the set has a key without a row, a rotation's
///   ops came before its set: no set is made here, since it would undo that rotation.
/// - What is still open `KEY_ROTATION_BATCH` after the set or the op came is settled by the device
///   that runs the choice (`chooser`): the rows count. A row with a dropped key gets a new one,
///   asked for and published as after a rotation, and a key of the set without a row goes.
///
/// Returns the new set and who gets the notice, as a [`Rotation`]; with a `MailboxAsk` only for
/// each mailbox that got a new key.
pub fn mailbox_update(store: &mut Store, account: &Account, chooser: bool, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Option<Rotation>> {
    if !dropped_changes(store.conn(), store.sealer(), &account.account_id, false)?.is_empty() {
        txn(store, |tx, sealer| mark_dropped_tx(tx, sealer, &account.account_id, false))?;
    }
    let (last, pending): (Option<i64>, Option<i64>) =
        store.conn().query_row("SELECT last_rotation_ms, pending_since_ms FROM rotation_state WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
    if pending.is_some() {
        return Ok(None);
    }
    let batch = KEY_ROTATION_BATCH.as_millis() as u64;
    let cur = own_aks_full(store, account)?;
    let came: i64 = store.conn().query_row(
        "SELECT received_ms FROM address_key_set WHERE account_id = ?1 AND aks_version = ?2 AND from_device IS NULL",
        params![&account.account_id[..], cur.set.aks_version as i64],
        |r| r.get(0),
    )?;
    let mut settle = chooser && crate::due::due(came.max(0) as u64, batch, now_ms);
    let copy = |k: &hp_wire::SecretKey32| hp_wire::SecretKey32::from_bytes(*k.expose_secret());
    let in_set = |k: &hp_wire::SecretKey32| cur.set.mbox_keys.iter().any(|c| same_key(c.expose_secret(), k.expose_secret()));
    let held = held_rows(store.conn(), store.sealer())?;
    let is_held = |k: &hp_wire::SecretKey32| held.iter().any(|(_, _, h)| same_key(h.expose_secret(), k.expose_secret()));

    struct Row {
        slot: u8,
        acc: [u8; 32],
        key: hp_wire::SecretKey32,
        active: bool,
        dropped: bool,
        /// Brought by another own device's op, and not in the set.
        awaits_set: bool,
    }
    let mut rows = Vec::new();
    for (slot, acc, state) in mailbox_rows(store)? {
        let (sealed, dropped, op_ms): (Vec<u8>, i64, Option<i64>) =
            store.conn().query_row("SELECT key_sealed, dropped, op_ms FROM mailbox_own WHERE slot = ?1", [slot], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        let key = hp_wire::SecretKey32::from_bytes(*store.sealer().open_array::<32>("mailbox_own", "key_sealed", &[slot], &sealed)?.expose_secret());
        let awaits_set = state == 2 && dropped == 0 && op_ms.is_some() && !in_set(&key);
        settle &= !awaits_set || op_ms.is_some_and(|t| crate::due::due(t.max(0) as u64, batch, now_ms));
        rows.push(Row { slot, acc, key, active: state == 2, dropped: dropped == 1, awaits_set });
    }
    // a block that came from another own device: that one rotates, and its set is on its way (a
    // block made here has its rotation pending)
    let blocked: Option<i64> = store.conn().query_row("SELECT max(blocked_ms) FROM blocklist", [], |r| r.get(0))?;
    settle &= blocked.is_none_or(|t| crate::due::due(t.max(0) as u64, batch, now_ms));
    // the set's keys without a row, in a set made here only while their ops may still come
    let no_row = |k: &&hp_wire::SecretKey32| !is_held(k) && !rows.iter().any(|r| same_key(r.key.expose_secret(), k.expose_secret()));
    let kept: Vec<hp_wire::SecretKey32> = if settle { Vec::new() } else { cur.set.mbox_keys.iter().filter(no_row).map(copy).collect() };
    let awaited = !settle && rows.iter().any(|r| r.awaits_set);
    if awaited && !kept.is_empty() {
        return Ok(None);
    }
    // the rows' keys in slot order, then those
    let mut keys: Vec<hp_wire::SecretKey32> = Vec::new();
    let mut seals: Vec<(u8, Vec<u8>)> = Vec::new();
    let mut asks = Vec::new();
    // whether a key goes in that this device is to publish
    let mut news = false;
    for r in &rows {
        if in_set(&r.key) || (r.active && !r.dropped) {
            news |= !in_set(&r.key) && (settle || !r.awaits_set);
            keys.push(copy(&r.key));
        } else if r.active && settle {
            let fresh = new_key32(rng);
            seals.push((r.slot, store.sealer().seal(rng, "mailbox_own", "key_sealed", &[r.slot], fresh.expose_secret())?));
            keys.push(copy(&fresh));
            asks.push((r.acc, hp_wire::sync::MailboxAsk { slot: r.slot, key: fresh, quota: MAILBOX_QUOTA_PER_OWNER }));
            news = true;
        }
    }
    keys.extend(kept);
    // more keys than a set holds only while ops are missing: the newly accepted wait for them
    while keys.len() > MAILBOXES_MAX as usize {
        let Some(i) = keys.iter().rposition(|k| !in_set(k)) else { break };
        keys.remove(i);
    }
    let all_stay = cur.set.mbox_keys.iter().all(|c| keys.iter().any(|k| same_key(k.expose_secret(), c.expose_secret())));
    if all_stay && !news {
        return Ok(None);
    }
    if last.is_some_and(|l| !crate::due::due(l.max(0) as u64, batch, now_ms)) {
        return Ok(None);
    }
    // what this set drops is held, so that it is recognised and never published again
    let mut next_held = next_held_id(store)?;
    let gone = cur.set.mbox_keys.iter().filter(|c| !is_held(c) && !keys.iter().any(|k| same_key(k.expose_secret(), c.expose_secret())));
    let gone = gone.map(|c| seal_held(store, &mut next_held, c.expose_secret(), rng)).collect::<Result<Vec<_>>>()?;
    let epoch = aks::tag_epoch(now_ms);
    let (manifest, _) = load_manifest(store, &account.account_id)?.ok_or(IdentityError::Corrupt("own manifest missing"))?;
    let next = aks::next_version_after(cur.set.aks_version, cur.set.manifest_version, manifest.version, now_ms).ok_or(IdentityError::Corrupt("address key set version"))?;
    let new = OwnAddressKeySet {
        set: AddressKeySet {
            aks_version: next,
            manifest_version: manifest.version,
            effective_epoch: epoch,
            tag_key: copy(&cur.set.tag_key),
            addr_key: copy(&cur.set.addr_key),
            intro_key: cur.set.intro_key.as_ref().map(copy),
            mbox_keys: keys,
            beacon_pub: cur.set.beacon_pub,
        },
        beacon_seed: copy(&cur.beacon_seed),
    };
    let mut enc = new.encode()?;
    let sealed = store.sealer().seal(rng, "address_key_set", "keys_sealed", &aks_row_key(&account.account_id, new.set.aks_version), &enc)?;
    enc.zeroize();
    let notify: Vec<[u8; 32]> = {
        let mut s = store.conn().prepare("SELECT account_id FROM contact WHERE provisional = 0 AND account_id NOT IN (SELECT account_id FROM blocklist) ORDER BY account_id")?;
        let it = s.query_map([], |r| r.get::<_, Vec<u8>>(0))?;
        let v: Vec<Vec<u8>> = it.collect::<core::result::Result<_, _>>()?;
        v.iter().map(|b| arr(b, "account_id")).collect::<Result<_>>()?
    };
    txn(store, |tx, _| {
        for (slot, sealed) in &seals {
            tx.execute("UPDATE mailbox_own SET key_sealed = ?1, dropped = 0, op_ms = NULL, accepted = 0, rekeyed_ms = ?3 WHERE slot = ?2", params![sealed, slot, now_ms as i64])?;
            asked_anew(tx, *slot)?;
        }
        supersede_own_set(tx, &account.account_id, &cur.set, &gone, epoch)?;
        tx.execute(
            "INSERT INTO address_key_set (account_id, aks_version, manifest_version, effective_epoch, intro_permitted, keys_sealed, received_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![&account.account_id[..], new.set.aks_version as i64, new.set.manifest_version as i64, epoch as i64, i64::from(new.set.intro_key.is_some()), sealed, now_ms as i64],
        )?;
        tx.execute("UPDATE rotation_state SET last_rotation_ms = ?1 WHERE id = 1", [now_ms as i64])?;
        mark_set_unsent(tx, new.set.aks_version as i64, !seals.is_empty())?;
        Ok(())
    })?;
    Ok(Some(Rotation { aks: new.set, notify, mailbox_asks: asks }))
}

/// One of this account's own mailboxes (`mailbox_own`, M5a §5.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwnMailbox {
    pub slot: u8,
    /// The contact account that is (or is asked to be) the mailbox.
    pub account_id: [u8; 32],
    /// Accepted (state 2); `false` while it is only asked (state 1).
    pub active: bool,
    /// The row's `asked_ms`: when it was asked, or asked again with a new key (rotation,
    /// revocation, restore). *For 6d:* the `accept` that makes a row active sets it to the time
    /// of the accept.
    pub since_ms: u64,
}

/// This account's mailboxes now, asked and active, in slot order; a blocked account's row is
/// never listed (its row is deleted by the block). A read, for the backup posting (6e) and the
/// sender's choice of mailbox tags (6d).
pub fn current_mailboxes(store: &Store) -> Result<Vec<OwnMailbox>> {
    let rows: Vec<(u8, Vec<u8>, u8, i64)> = {
        let mut st = store.conn().prepare(
            "SELECT slot, account_id, state, asked_ms FROM mailbox_own WHERE state IN (1, 2) AND account_id NOT IN (SELECT account_id FROM blocklist) ORDER BY slot",
        )?;
        let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    rows.into_iter()
        .map(|(slot, acc, state, since)| Ok(OwnMailbox { slot, account_id: arr(&acc, "account_id")?, active: state == 2, since_ms: u64::try_from(since).unwrap_or(0) }))
        .collect()
}

/// The active mailboxes with the key under which each serves this account (M1b §6.7: which tags its
/// bundles have).
pub fn active_mailbox_keys(store: &Store) -> Result<Vec<([u8; 32], SecretBytes<32>)>> {
    let mut out = Vec::new();
    for m in current_mailboxes(store)?.into_iter().filter(|m| m.active) {
        let sealed: Vec<u8> = store.conn().query_row("SELECT key_sealed FROM mailbox_own WHERE slot = ?1", [m.slot], |r| r.get(0))?;
        out.push((m.account_id, store.sealer().open_array::<32>("mailbox_own", "key_sealed", &[m.slot], &sealed)?));
    }
    Ok(out)
}

// ------------------------------------------------- own-device sync bodies, kind 7 (M5a step 6d)

/// The next free `mailbox_key_held` row id, inside a transaction (as [`next_held_id`]).
fn next_held_id_tx(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row("SELECT coalesce(max(id), 0) + 1 FROM mailbox_key_held", [], |r| r.get(0))?)
}

/// Holds `key` in a new `mailbox_key_held` row with id `*next` (sealed here), and moves `next` on.
#[allow(clippy::too_many_arguments)]
fn hold_tx(tx: &Transaction<'_>, sealer: &ColumnSealer, rng: &mut dyn CryptoRng, next: &mut i64, key: &[u8; 32], mode: i64, listen_until: Option<u64>, hold_until: u64, since: u64) -> Result<()> {
    let id = *next;
    *next += 1;
    let h = HeldSeal { id, sealed: sealer.seal(rng, "mailbox_key_held", "key_sealed", &(id as u64).to_be_bytes(), key)? };
    insert_held(tx, &h, mode, listen_until, hold_until, since)
}

/// `account_id`'s current address key set (the highest usable pair), inside a transaction.
pub(crate) fn current_aks_tx(conn: &Connection, sealer: &ColumnSealer, account_id: &[u8; 32]) -> Result<Option<AddressKeySet>> {
    match usable_rows(conn, sealer, account_id, 1)?.first() {
        Some(r) => Ok(Some(open_aks_row(conn, sealer, account_id, r)?)),
        None => Ok(None),
    }
}

/// The public set of a sealed own row.
fn open_own_row(sealer: &ColumnSealer, account_id: &[u8; 32], version: u64, sealed: &[u8]) -> Result<AddressKeySet> {
    let v = sealer.open("address_key_set", "keys_sealed", &aks_row_key(account_id, version), sealed)?;
    if v.expose_secret().len() == OWN_ADDRESS_KEY_SET_LEN {
        return Ok(OwnAddressKeySet::decode(v.expose_secret())?.set);
    }
    Ok(AddressKeySet::decode(v.expose_secret())?)
}

/// A stored own set: rowid, manifest_version, aks_version, listen_until_epoch, keys_sealed.
type OwnRow = (i64, i64, i64, Option<i64>, Vec<u8>);

/// Makes own set `new` the standing one, on another own device's `AksUpdate` that won (M5a §4.3,
/// §4.4; step 6d). As at a rotation made here: the set that stood is superseded (listened on
/// until `AKS_OLD_LISTEN` ends, its mailbox keys held recognise only), and nothing more is sent
/// to contacts for a set that lost (its `rotation_unsent` mark goes). Two cases a rotation here
/// never meets:
/// - another own set at `new`'s version (a tie that set lost): the store keeps one own set per
///   version, so it goes; its mailbox keys are held as after a rotation (Q-6d-4): listened on
///   until `AKS_OLD_LISTEN` ends (or its own listening, if it was already superseded), then
///   recognise only for `MAILBOX_HOLD_EPOCHS` more.
/// - an own set with a higher `(manifest_version, aks_version)` pair (made by a device no longer
///   in the manifest, or here without an op): it goes, so that `new` is the current set.
///
/// A mailbox key that `new` drops is held, and an own mailbox row that still has it is marked
/// ([`mark_dropped_tx`]). A key that `new` still has is not held. If `new` was made without
/// knowledge of a rotation known here ([`undoes_rotation`]), this device rotates again.
///
/// Returns whether anything changed (`false`: `new` already stood).
pub(crate) fn put_own_set_tx(tx: &Transaction<'_>, sealer: &ColumnSealer, rng: &mut dyn CryptoRng, account_id: &[u8; 32], new: &OwnAddressKeySet, now_ms: u64) -> Result<bool> {
    let pair = (new.set.manifest_version, new.set.aks_version);
    let (Ok(mv), Ok(v)) = (i64::try_from(pair.0), i64::try_from(pair.1)) else { return Err(IdentityError::InvalidInput("own address key set: version")) };
    if !aks::check_own(new) {
        return Err(IdentityError::InvalidInput("own address key set: beacon key"));
    }
    let epoch = aks::tag_epoch(now_ms);
    let rows: Vec<OwnRow> = {
        let mut st = tx.prepare("SELECT rowid, manifest_version, aks_version, listen_until_epoch, keys_sealed FROM address_key_set WHERE account_id = ?1 AND from_device IS NULL")?;
        let it = st.query_map([&account_id[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    let new_pub = new.set.encode()?;
    let undone = undoes_rotation(tx, sealer, account_id, new, &rows)?;
    let still = |k: &hp_wire::SecretKey32| new.set.mbox_keys.iter().any(|n| same_key(n.expose_secret(), k.expose_secret()));
    let mut next = next_held_id_tx(tx)?;
    let (mut present, mut changed) = (false, false);
    let until = aks::listen_until(epoch);
    for (rowid, rmv, rv, listen, sealed) in rows {
        let old = open_own_row(sealer, account_id, rv as u64, &sealed)?;
        if rv == v && bool::from(subtle::ConstantTimeEq::ct_eq(&old.encode()?[..], &new_pub[..])) {
            // it stands again: no longer on its way out
            if listen.is_some() {
                tx.execute("UPDATE address_key_set SET listen_until_epoch = NULL WHERE rowid = ?1", [rowid])?;
                changed = true;
            }
            present = true;
            continue;
        }
        let gone = rv == v || (rmv, rv) > (mv, v);
        if rv == v && (rmv, rv) <= (mv, v) {
            // a set that lost at new's version (Q-6d-4): its mailbox keys are listened on as the
            // set would have been, then recognised
            let lu = listen.map_or(until, |l| (l.max(0) as u64).min(until));
            for k in old.mbox_keys.iter().filter(|k| !still(k)) {
                hold_tx(tx, sealer, rng, &mut next, k.expose_secret(), HELD_LISTEN, Some(lu), aks::hold_until(lu), epoch)?;
            }
        } else if gone || listen.is_none() {
            for k in old.mbox_keys.iter().filter(|k| !still(k)) {
                hold_tx(tx, sealer, rng, &mut next, k.expose_secret(), HELD_RECOGNISE, None, aks::hold_until(until), epoch)?;
            }
        }
        if gone {
            tx.execute("DELETE FROM address_key_set WHERE rowid = ?1", [rowid])?;
            changed = true;
        } else if listen.is_none() {
            tx.execute("UPDATE address_key_set SET listen_until_epoch = ?1 WHERE rowid = ?2", params![until as i64, rowid])?;
            changed = true;
        }
    }
    if !present {
        let mut enc = new.encode()?;
        let sealed = sealer.seal(rng, "address_key_set", "keys_sealed", &aks_row_key(account_id, pair.1), &enc)?;
        enc.zeroize();
        tx.execute(
            "INSERT INTO address_key_set (account_id, aks_version, manifest_version, effective_epoch, intro_permitted, keys_sealed, received_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![&account_id[..], v, mv, new.set.effective_epoch.min(i64::MAX as u64) as i64, i64::from(new.set.intro_key.is_some()), sealed, now_ms.min(i64::MAX as u64) as i64],
        )?;
        changed = true;
    }
    if changed {
        prune_held(tx, epoch)?;
        // a set that stands again: its keys are no longer old ones
        for (id, mode, k) in held_rows(tx, sealer)? {
            if mode == HELD_RECOGNISE && still(&hp_wire::SecretKey32::from_bytes(*k.expose_secret())) {
                tx.execute("DELETE FROM mailbox_key_held WHERE id = ?1", [id])?;
            }
        }
        mark_dropped_tx(tx, sealer, account_id, false)?;
        if undone {
            request_rotation_tx(tx, now_ms)?;
        }
        // the set that stands came with its own op; the asks and ops of new mailbox keys made
        // here stay owed, less the keys that the new set dropped ([`mailbox_op_slots`])
        tx.execute("UPDATE rotation_unsent SET aks_version = NULL, aks_op = NULL WHERE id = 1", [])?;
    }
    Ok(changed)
}

/// An own set of another own device that lost to the one that stands (M5a §4.3): contacts may have
/// got it, so a mailbox key that only it has is held as one that a newer set dropped, recognised and
/// never published. A set of another tag key that shares a mailbox key with the one that stands
/// tells that a rotation here did not reach its maker in time, and that the key outlived it: this
/// device rotates again.
pub(crate) fn hold_lost_set_tx(tx: &Transaction<'_>, sealer: &ColumnSealer, rng: &mut dyn CryptoRng, account_id: &[u8; 32], lost: &OwnAddressKeySet, now_ms: u64) -> Result<()> {
    let Some(cur) = current_aks_tx(tx, sealer, account_id)? else { return Ok(()) };
    let epoch = aks::tag_epoch(now_ms);
    let mut next = next_held_id_tx(tx)?;
    let mut shared = false;
    for k in &lost.set.mbox_keys {
        if cur.mbox_keys.iter().any(|c| same_key(c.expose_secret(), k.expose_secret())) {
            shared = true;
        } else if !is_held(tx, sealer, k.expose_secret())? {
            hold_tx(tx, sealer, rng, &mut next, k.expose_secret(), HELD_RECOGNISE, None, aks::hold_until(aks::listen_until(epoch)), epoch)?;
        }
    }
    prune_held(tx, epoch)?;
    mark_dropped_tx(tx, sealer, account_id, false)?;
    if shared && !same_key(lost.set.tag_key.expose_secret(), cur.tag_key.expose_secret()) {
        request_rotation_tx(tx, now_ms)?;
    }
    Ok(())
}

/// Asks for a rotation, as a block does (§8.2 of M1a: batched).
fn request_rotation_tx(tx: &Transaction<'_>, now_ms: u64) -> Result<()> {
    tx.execute("UPDATE rotation_state SET pending_since_ms = coalesce(pending_since_ms, ?1) WHERE id = 1", [now_ms as i64])?;
    Ok(())
}

/// Whether own set `new`, about to replace the one that stands, was made without knowledge of a
/// rotation known here (M5a §4.3): another tag key than the standing set's, and it is one that an
/// earlier own set here had, or a mailbox key is one that was dropped here or that the standing set
/// has. A rotation replaces every key, so its own set never looks like that. Without a further
/// rotation, `new` would give a contact blocked by the lost one the account's tags again.
/// `rows` are the stored own sets.
fn undoes_rotation(tx: &Transaction<'_>, sealer: &ColumnSealer, account_id: &[u8; 32], new: &OwnAddressKeySet, rows: &[OwnRow]) -> Result<bool> {
    let Some(cur) = current_aks_tx(tx, sealer, account_id)? else { return Ok(false) };
    if same_key(cur.tag_key.expose_secret(), new.set.tag_key.expose_secret()) {
        return Ok(false);
    }
    for (_, _, v, _, sealed) in rows {
        if *v as u64 != new.set.aks_version && same_key(open_own_row(sealer, account_id, *v as u64, sealed)?.tag_key.expose_secret(), new.set.tag_key.expose_secret()) {
            return Ok(true);
        }
    }
    let held = held_rows(tx, sealer)?;
    Ok(new.set.mbox_keys.iter().any(|k| {
        cur.mbox_keys.iter().any(|c| same_key(c.expose_secret(), k.expose_secret())) || held.iter().any(|(_, _, h)| same_key(h.expose_secret(), k.expose_secret()))
    }))
}

/// Every own mailbox row's slot, account and key, in slot order.
pub(crate) fn own_mailbox_keys(store: &Store) -> Result<Vec<(u8, [u8; 32], SecretBytes<32>)>> {
    let rows: Vec<(u8, Vec<u8>, Vec<u8>)> = {
        let mut st = store.conn().prepare("SELECT slot, account_id, key_sealed FROM mailbox_own ORDER BY slot")?;
        let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    rows.into_iter().map(|(slot, acc, k)| Ok((slot, arr(&acc, "account_id")?, store.sealer().open_array::<32>("mailbox_own", "key_sealed", &[slot], &k)?))).collect()
}

/// The asked (1) and active (2) mailboxes, in slot order, of accounts not blocked.
fn mailbox_rows(store: &Store) -> Result<Vec<(u8, [u8; 32], u8)>> {
    let rows: Vec<(u8, Vec<u8>, u8)> = {
        let mut st = store
            .conn()
            .prepare("SELECT slot, account_id, state FROM mailbox_own WHERE state IN (1, 2) AND account_id NOT IN (SELECT account_id FROM blocklist) ORDER BY slot")?;
        let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    rows.into_iter().map(|(slot, acc, state)| Ok((slot, arr(&acc, "account_id")?, state))).collect()
}

/// New mailbox keys for a new own address key set (M5a §3.2 step 3, §5.2), the one rule used by
/// rotation, revocation and restore. Every asked or active mailbox in `rows` (slot order, blocked
/// accounts already left out) gets a fresh key: the active ones become `mbox_keys` of `set`, in
/// slot order; asked ones go into a set only after `accept`. Returns each slot's sealed key and
/// the `MailboxAsk` to send to that mailbox.
#[allow(clippy::type_complexity)]
pub(crate) fn new_mailbox_keys(
    store: &Store,
    rows: &[(u8, [u8; 32], u8)],
    set: &mut OwnAddressKeySet,
    rng: &mut dyn CryptoRng,
) -> Result<(Vec<(u8, Vec<u8>)>, Vec<([u8; 32], hp_wire::sync::MailboxAsk)>)> {
    let mut seals = Vec::with_capacity(rows.len());
    let mut asks = Vec::with_capacity(rows.len());
    let mut active = Vec::new();
    for (slot, acc, state) in rows {
        let key = new_key32(rng);
        if *state == 2 {
            active.push(hp_wire::SecretKey32::from_bytes(*key.expose_secret()));
        }
        seals.push((*slot, store.sealer().seal(rng, "mailbox_own", "key_sealed", &[*slot], key.expose_secret())?));
        asks.push((*acc, hp_wire::sync::MailboxAsk { slot: *slot, key, quota: MAILBOX_QUOTA_PER_OWNER }));
    }
    set.set.mbox_keys = active;
    Ok((seals, asks))
}

/// Writes the keys [`new_mailbox_keys`] drew; asked mailboxes are asked again from now.
fn store_mailbox_keys(tx: &Transaction<'_>, seals: &[(u8, Vec<u8>)], now_ms: u64) -> Result<()> {
    for (slot, sealed) in seals {
        tx.execute("UPDATE mailbox_own SET key_sealed = ?1, dropped = 0, op_ms = NULL, accepted = 0, rekeyed_ms = ?3 WHERE slot = ?2", params![sealed, slot, now_ms as i64])?;
        asked_anew(tx, *slot)?;
    }
    tx.execute("UPDATE mailbox_own SET asked_ms = ?1 WHERE state = 1", [now_ms as i64])?;
    Ok(())
}

/// A rotation that ran: the new public set (the `beacon_seed` stays in the own row), who gets the
/// notice (one per remaining contact account), and a `MailboxAsk` with its new key for each asked
/// or active mailbox (every device of that contact gets it).
pub struct Rotation {
    pub aks: AddressKeySet,
    pub notify: Vec<[u8; 32]>,
    pub mailbox_asks: Vec<([u8; 32], hp_wire::sync::MailboxAsk)>,
}

/// Address-key-set rotation with batching (M1a §8.2–§8.3). Its transaction marks the new set as
/// unsent, as [`spk_tick`] does for a prekey: the caller sends [`unsent_aks`] until the commit
/// that writes its outbox rows clears the mark.
pub fn rotation_tick(store: &mut Store, account: &Account, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Option<Rotation>> {
    let (last, pending): (Option<i64>, Option<i64>) =
        store.conn().query_row("SELECT last_rotation_ms, pending_since_ms FROM rotation_state WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let mut st = RotationState { last_rotation_ms: last.map(|v| v as u64), pending_since_ms: pending.map(|v| v as u64) };
    let epoch = aks::tag_epoch(now_ms);
    // M1b §6.7: the rows for an old set's tags are written before the set goes, also when a stop came
    // right after its replacement and the device was off for longer than its listening
    crate::covers::keep_old(store, account, now_ms, rng)?;
    let old = delete_old_own_sets(store, &account.account_id, epoch)?;
    if old > 0 {
        store.note_key_deletion();
    }
    if !st.tick(now_ms) {
        return Ok(None);
    }
    let cur = own_aks(store, account)?;
    let rows = mailbox_rows(store)?;
    let (manifest, _) = load_manifest(store, &account.account_id)?.ok_or(IdentityError::Corrupt("own manifest missing"))?;
    let next = aks::next_version_after(cur.aks_version, cur.manifest_version, manifest.version, now_ms).ok_or(IdentityError::Corrupt("address key set version"))?;
    let mut new = aks::generate(next, manifest.version, epoch, cur.intro_key.is_some(), 0, rng);
    let (mbox_seals, mailbox_asks) = new_mailbox_keys(store, &rows, &mut new, rng)?;
    let held = seal_old_set_keys(store, &cur, &mut next_held_id(store)?, rng)?;
    let mut enc = new.encode()?;
    let sealed = store.sealer().seal(rng, "address_key_set", "keys_sealed", &aks_row_key(&account.account_id, new.set.aks_version), &enc)?;
    enc.zeroize();
    let notify: Vec<[u8; 32]> = {
        let mut s = store.conn().prepare("SELECT account_id FROM contact WHERE provisional = 0 AND account_id NOT IN (SELECT account_id FROM blocklist) ORDER BY account_id")?;
        let it = s.query_map([], |r| r.get::<_, Vec<u8>>(0))?;
        let v: Vec<Vec<u8>> = it.collect::<core::result::Result<_, _>>()?;
        v.iter().map(|b| arr(b, "account_id")).collect::<Result<_>>()?
    };
    txn(store, |tx, sealer| {
        // only a block asks for a rotation through the store (`block`), so this one shortens the
        // listening on released keys (§5.2)
        shorten_listening(tx, epoch)?;
        supersede_own_set(tx, &account.account_id, &cur, &held, epoch)?;
        crate::aks_lag::replaced(tx, sealer, rng, &other_devices(&manifest, account), &cur, &new.set)?;
        tx.execute(
            "INSERT INTO address_key_set (account_id, aks_version, manifest_version, effective_epoch, intro_permitted, keys_sealed, received_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![&account.account_id[..], new.set.aks_version as i64, new.set.manifest_version as i64, epoch as i64, i64::from(new.set.intro_key.is_some()), sealed, now_ms as i64],
        )?;
        tx.execute(
            "UPDATE rotation_state SET last_rotation_ms = ?1, pending_since_ms = NULL WHERE id = 1",
            params![st.last_rotation_ms.map(|v| v as i64)],
        )?;
        store_mailbox_keys(tx, &mbox_seals, now_ms)?;
        // sent from `unsent_aks` until the commit of its outbox rows clears the mark
        mark_set_unsent(tx, new.set.aks_version as i64, !mbox_seals.is_empty())?;
        Ok(())
    })?;
    Ok(Some(Rotation { aks: new.set, notify, mailbox_asks }))
}

// ------------------------------------------------------------------------------------ revocation

/// A reusable link that a revocation revoked (M5a §3.2 step 4, Q4 "Replace them"): the user
/// re-shares a new one, made with [`create_invite`] (an access word has to be given again, since
/// only the key derived from it is stored).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplacedLink {
    pub invite_id: i64,
    pub label: Option<String>,
    pub expiry_min: u32,
    pub had_access_word: bool,
}

/// What a revocation leaves to send (M5a §3.2 step 6), after its one transaction committed.
pub struct Revocation {
    /// The new manifest: to every contact and every remaining own device.
    pub manifest: Vec<u8>,
    /// The new public address key set: the notice (M1a §8.4) goes to each of `notify`.
    pub aks: AddressKeySet,
    /// Contacts that get the notice (not provisional, not blocked), by `account_id`.
    pub notify: Vec<[u8; 32]>,
    /// For each mailbox (asked or active), its contact account and the `MailboxAsk` with the new
    /// key, for every device of that contact.
    pub mailbox_asks: Vec<([u8; 32], hp_wire::sync::MailboxAsk)>,
    /// Single-use links revoked.
    pub revoked_invites: Vec<i64>,
    /// Reusable links revoked, to be replaced by the user.
    pub replaced_links: Vec<ReplacedLink>,
}

/// Revokes another own device (M5a §3.2) in one transaction: the manifest without it, an address
/// key set rotated at once with new keys for every mailbox, every open invite revoked (each with
/// its `InviteRevoked` for the own devices left), and the
/// device's sessions, skipped keys and prekey record deleted. The caller sends what it returns.
/// The manifest carries its `manifest_publish_pending` mark and the set its `rotation_unsent`
/// mark, so both still go out after a stop before the commit of their sends (step 6a).
///
/// `keys` is the AIK, unlocked with the command's own passphrase (§3.2 step 1, §3.5). Revoking
/// this device itself is the "leave" path of §3.4 (crypto-erase), not this function.
///
/// This is [`revocation_base`], the signature ([`crate::manifest::revoke_device`]) and
/// [`commit_revocation`] in a row. `hp-node` runs the signature off its engine thread (§3.2: the
/// AIK's SLH-DSA signature is most of a revocation's time) and the other two on it.
pub fn revoke_device(store: &mut Store, account: &Account, keys: &AccountKeys, device_id: &[u8; DEVICE_ID_LEN], now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Revocation> {
    if keys.account_id != account.account_id {
        return Err(IdentityError::WrongAccountId);
    }
    let (cur, base) = revocation_base(store, account, device_id)?;
    // step 2: the manifest (TooManyRevoked at the 33rd)
    let manifest = crate::manifest::revoke_device(&keys.aik, &cur, device_id, secs(now_ms), rng)?;
    commit_revocation(store, account, device_id, &base, &manifest, now_ms, rng)
}

/// The first part of a revocation (M5a §3.2), before its signature: the current own manifest
/// that the revoking one is made from, and the hash of its stored bytes, which
/// [`commit_revocation`] checks again. Refuses this device itself (the "leave" path of §3.4) and a
/// device that is neither in the manifest nor in one the user was told of (§3.6, `beacon_store::alert`).
pub fn revocation_base(store: &Store, account: &Account, device_id: &[u8; DEVICE_ID_LEN]) -> Result<(Manifest, [u8; 32])> {
    if device_id == &account.device.device_id {
        return Err(IdentityError::InvalidInput("revoking this device is the leave path"));
    }
    let (mut cur, bytes) = load_manifest(store, &account.account_id)?.ok_or(IdentityError::Corrupt("own manifest missing"))?;
    if !cur.devices.iter().any(|d| &d.device_id == device_id) {
        // §3.6: a device that only the account's beacon showed. This device's own list stays; the
        // new manifest has to rank above the one that has the other
        match crate::beacon_store::alert(store)? {
            Some(m) if m.devices.iter().any(|d| &d.device_id == device_id) => cur.version = cur.version.max(m.version),
            _ => return Err(IdentityError::InvalidInput("not a device of this account")),
        }
    }
    Ok((cur, hash(&bytes)))
}

/// The rest of a revocation (M5a §3.2 steps 2 to 5) in one transaction, with `manifest` the
/// revoking manifest signed from the own manifest whose stored bytes hash to `base`
/// ([`revocation_base`]). `manifest` must verify as this account's, be newer than the stored one,
/// drop `device_id` and list it as revoked, and keep every other device; if the stored manifest
/// changed meanwhile (an own device's newer one arrived) nothing is changed and the error is
/// `StaleVersion` (the revocation has to be made again from the new manifest).
///
/// *Provisional, for orch:* the new set's `mbox_keys` are the keys of the active (`state` 2)
/// mailboxes in slot order; asked mailboxes (`state` 1) get a new key too and are asked again,
/// their key going into the set only after `accept` (§5.2).
pub fn commit_revocation(store: &mut Store, account: &Account, device_id: &[u8; DEVICE_ID_LEN], base: &[u8; 32], manifest: &[u8], now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Revocation> {
    let new = check_revocation(store, account, device_id, base, manifest)?;
    let manifest = manifest.to_vec();
    let version = new.version;
    let staying = other_devices(&new, account);
    let mhash = hash(&manifest);

    // step 3: the address key set, rotated at once, with new keys for every mailbox
    let rows = mailbox_rows(store)?;
    let epoch = aks::tag_epoch(now_ms);
    let old = own_aks(store, account)?;
    // the manifest moved, so the version starts again from now_s (step 6a): a version planted far
    // ahead by the revoked device cannot hold it up
    let next = aks::next_version_after(old.aks_version, old.manifest_version, version, now_ms).ok_or(IdentityError::Corrupt("address key set version"))?;
    let mut new = aks::generate(next, version, epoch, old.intro_key.is_some(), 0, rng);
    let (mbox_seals, mailbox_asks) = new_mailbox_keys(store, &rows, &mut new, rng)?;
    let held = seal_old_set_keys(store, &old, &mut next_held_id(store)?, rng)?;
    let mut enc = new.encode()?;
    let aks_sealed = store.sealer().seal(rng, "address_key_set", "keys_sealed", &aks_row_key(&account.account_id, new.set.aks_version), &enc)?;
    enc.zeroize();
    let notify: Vec<[u8; 32]> = {
        let mut s = store.conn().prepare("SELECT account_id FROM contact WHERE provisional = 0 AND account_id NOT IN (SELECT account_id FROM blocklist) ORDER BY account_id")?;
        let it = s.query_map([], |r| r.get::<_, Vec<u8>>(0))?;
        let v: Vec<Vec<u8>> = it.collect::<core::result::Result<_, _>>()?;
        v.iter().map(|b| arr(b, "account_id")).collect::<Result<_>>()?
    };

    // step 4: invites (Q4: reusable links are replaced, so every open link is revoked; each
    // with its `InviteRevoked`, ruling D)
    let open: Vec<(i64, i64, Option<String>, i64, bool)> = {
        let mut st = store.conn().prepare("SELECT invite_id, kind, label, expiry_min, access_key_sealed IS NOT NULL FROM invite WHERE state = 1 ORDER BY invite_id")?;
        let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    let mut revoked_invites = Vec::new();
    let mut replaced_links = Vec::new();
    for (id, kind, label, expiry, word) in &open {
        if *kind == 1 {
            revoked_invites.push(*id);
        } else {
            let expiry_min = u32::try_from(*expiry).map_err(|_| IdentityError::Corrupt("invite expiry"))?;
            replaced_links.push(ReplacedLink { invite_id: *id, label: label.clone(), expiry_min, had_access_word: *word });
        }
    }

    // steps 2 to 5 in one transaction
    txn(store, |tx, sealer| {
        tx.execute(
            "UPDATE manifest SET version = ?1, bytes = ?2, hash = ?3, received_ms = ?4 WHERE account_id = ?5",
            params![version as i64, manifest, &mhash[..], now_ms as i64, &account.account_id[..]],
        )?;
        tx.execute(
            "INSERT INTO manifest_publish_pending (id, version) VALUES (1, ?1) ON CONFLICT (id) DO UPDATE SET version = excluded.version",
            [version as i64],
        )?;
        // its pair key goes, and with it every proof (§4.6)
        crate::pair::drop_unlisted(tx, &Manifest::decode(&manifest)?)?;
        // the revoked device knows the released keys: their listening is shortened (§5.2)
        shorten_listening(tx, epoch)?;
        supersede_own_set(tx, &account.account_id, &old, &held, epoch)?;
        // the devices that stay; the revoked one's row, if it had one, goes with its state below
        crate::aks_lag::replaced(tx, sealer, rng, &staying, &old, &new.set)?;
        tx.execute(
            "INSERT INTO address_key_set (account_id, aks_version, manifest_version, effective_epoch, intro_permitted, keys_sealed, received_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![&account.account_id[..], new.set.aks_version as i64, new.set.manifest_version as i64, epoch as i64, i64::from(new.set.intro_key.is_some()), aks_sealed, now_ms as i64],
        )?;
        // the rotation of a pending block is folded in
        tx.execute("UPDATE rotation_state SET last_rotation_ms = ?1, pending_since_ms = NULL WHERE id = 1", [now_ms as i64])?;
        // the new set is sent by the B4 path (`unsent_aks`), as a rotation's: a stop before the
        // commit of its sends must not leave the contacts on the set the revoked device knows
        mark_set_unsent(tx, new.set.aks_version as i64, !mbox_seals.is_empty())?;
        store_mailbox_keys(tx, &mbox_seals, now_ms)?;
        // ruling D (orch 7812439098): each link closed here goes as an `InviteRevoked` to the own
        // devices of the new manifest, so the maker of a single-use one stops answering it too
        for (id, ..) in &open {
            close_invite_in(tx, *id)?;
            crate::syncstore::invite_revoked_in(tx, *id, now_ms)?;
        }
        delete_device_state(tx, &account.account_id, device_id)?;
        Ok(())
    })?;
    store.checkpoint_or_owe(now_ms);
    Ok(Revocation { manifest, aks: new.set, notify, mailbox_asks, revoked_invites, replaced_links })
}

/// That `manifest` is the revocation of `device_id` made from the own manifest whose stored bytes
/// hash to `base`, and that this one still stands ([`commit_revocation`], and the leave of §3.4).
/// Returns it.
pub(crate) fn check_revocation(store: &Store, account: &Account, device_id: &[u8; DEVICE_ID_LEN], base: &[u8; 32], manifest: &[u8]) -> Result<Manifest> {
    let (cur, bytes) = load_manifest(store, &account.account_id)?.ok_or(IdentityError::Corrupt("own manifest missing"))?;
    if hash(&bytes) != *base {
        return Err(IdentityError::StaleVersion { stored: cur.version });
    }
    let new = verify_manifest(manifest, Some(&account.account_id))?;
    let kept = |m: &Manifest| m.devices.iter().map(|d| d.device_id).filter(|d| d != device_id).collect::<Vec<_>>();
    if new.version <= cur.version || new.devices.iter().any(|d| &d.device_id == device_id) || !new.revoked.contains(device_id) || kept(&new) != kept(&cur) {
        return Err(IdentityError::InvalidInput("not a revocation of this device"));
    }
    Ok(new)
}

// ------------------------------------------------------------------------------ restore, v2

/// What a version 2 restore leaves to do (M5a §6.3 steps 3 to 6), after its one transaction.
pub struct RestoredV2 {
    /// The new manifest, its version above `manifest_floor`: it goes in the manifest object.
    pub manifest: Vec<u8>,
    /// The backup's own set version `v`: listened on, and its beacon published, through
    /// `old_listen_until_epoch` (`RESTORE_BEACON_HOLD`). No presence is published under it.
    pub old_aks_version: u64,
    pub old_listen_until_epoch: u64,
    /// The new own set, version `max(v + 1, now_s)`, with a new `beacon_seed`: sent in each session as it forms.
    pub aks: AddressKeySet,
    /// Each contact with its device ids, in backup order (most active first), for the pull and
    /// the race. *Provisional, for orch:* the ids are not stored; the pull brings the manifests.
    pub contacts: Vec<([u8; 32], Vec<[u8; DEVICE_ID_LEN]>)>,
    /// A `MailboxAsk` with a new key for each asked or active mailbox (as §3.2 step 3).
    pub mailbox_asks: Vec<([u8; 32], hp_wire::sync::MailboxAsk)>,
    /// Mailboxes the store had that the backup does not: slot and account, for a
    /// `MailboxRelease` each. Their keys are held and listened on (§5.2).
    pub mailbox_releases: Vec<(u8, [u8; 32])>,
    /// Contacts that went from the store, for the app to name them: blocked by the backup (then
    /// [`blocked`] says so), or no longer in it. Their sessions are deleted.
    pub dropped: Vec<[u8; 32]>,
    /// Contacts the backup left out because they did not fit.
    pub left_out: u32,
}

pub(crate) fn user_text(t: &hp_wire::devrecord::UserText, what: &'static str) -> Result<String> {
    String::from_utf8(t.0.clone()).map_err(|_| IdentityError::Corrupt(what))
}

fn new_key32(rng: &mut dyn CryptoRng) -> hp_wire::SecretKey32 {
    let mut b = [0u8; 32];
    rng.fill_bytes(&mut b);
    let k = hp_wire::SecretKey32::from_bytes(b);
    b.zeroize();
    k
}

/// Applies the first version 2 backup blob that opened (M5a §6.3) to a store just made by
/// [`Account::restore`]: blocklist, own address key set `v` (kept for listening) and a new set,
/// mailbox assignments with new keys, contacts with their address key sets and `reintro_secret`,
/// reusable invites with their prekeys (bundles re-sealed for this device), settings, and a
/// manifest above `manifest_floor`. All in one transaction after the sealing, with the sync clock
/// at `max(seq, now_s)`, so that this device's own posts rank above the blob (§6.1; orch).
///
/// Only a fresh store is accepted (no contact, no mailbox, only its first own set); a store the
/// user has already changed goes through [`replace_restore_v2`]. The rules are
/// [`crate::restore`]'s.
pub fn restore_v2(store: &mut Store, account: &Account, keys: &AccountKeys, backup: &hp_wire::backup::AccountBackupV2, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<RestoredV2> {
    if keys.account_id != account.account_id {
        return Err(IdentityError::WrongAccountId);
    }
    if !restore_is_fresh(store, account)? {
        return Err(IdentityError::InvalidInput("restore into a fresh store only"));
    }
    crate::restore::apply(store, account, Some(keys), backup, now_ms, rng)
}

/// Whether nothing was added to a store since [`Account::restore`] made it.
fn restore_is_fresh(store: &Store, account: &Account) -> Result<bool> {
    let n: (i64, i64, i64) = store.conn().query_row(
        "SELECT (SELECT count(*) FROM contact), (SELECT count(*) FROM mailbox_own), (SELECT count(*) FROM address_key_set WHERE account_id = ?1)",
        [&account.account_id[..]],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    Ok(n == (0, 0, 1))
}

/// M5a §6.3 step 1, the first version 2 blob that opened: the restore starts from it at once.
/// A thin wrapper of [`restore_v2`] (a fresh store only), so that 6e's restore calls one name for
/// the start and [`replace_restore_v2`] for a later, newer blob.
pub fn begin_restore_v2(store: &mut Store, account: &Account, keys: &AccountKeys, backup: &hp_wire::backup::AccountBackupV2, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<RestoredV2> {
    restore_v2(store, account, keys, backup, now_ms, rng)
}

/// M5a §6.1, §6.3 step 1, while the search of a restore is under way (`restore_state`): a blob
/// with a greater `(seq, seq_device)` replaces the one the restore stands on, whole, not entry by
/// entry (removals and unblocks in it win too); the user's own changes since stay on top. Also
/// the first blob, when the user has already changed the store: then there is no base, and all
/// that is here is the user's. The rules are [`crate::restore`]'s.
///
/// `keys` is needed only when [`crate::restore::needs_manifest`] says so: `NeedsUnlock` without
/// it, and nothing changes.
pub fn replace_restore_v2(store: &mut Store, account: &Account, keys: Option<&AccountKeys>, backup: &hp_wire::backup::AccountBackupV2, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<RestoredV2> {
    if crate::restore::state(store)?.is_none() {
        return Err(IdentityError::InvalidInput("no restore under way"));
    }
    crate::restore::apply(store, account, keys, backup, now_ms, rng)
}

/// Same-name check of M1a §9.3: the contact (or own account) whose name or nickname has the same
/// skeleton as `name`.
pub fn same_name_as(store: &Store, own_name: &str, name: &str) -> Result<Option<SameName>> {
    let sk = skeleton(&normalize_name(name.as_bytes()));
    if sk.is_empty() {
        return Ok(None);
    }
    if skeleton(own_name) == sk {
        return Ok(Some(SameName::Own));
    }
    let hit: Option<Vec<u8>> = store
        .conn()
        .query_row("SELECT account_id FROM contact WHERE provisional = 0 AND (name_skeleton = ?1 OR nickname_skeleton = ?1) LIMIT 1", [&sk], |r| r.get(0))
        .optional()?;
    Ok(hit.map(|h| arr(&h, "account_id")).transpose()?.map(SameName::Contact))
}

#[derive(Debug, PartialEq, Eq)]
pub enum SameName {
    Own,
    Contact([u8; 32]),
}

/// Requester side (M1a §6.3, §7.5): opens the bundle of a link.
pub fn open_link_bundle(link: &Invite, sealed: &[u8], now_ms: u64) -> Result<crate::invite::OpenedBundle> {
    let seed = SecretBytes::from_array(*link.seed.expose_secret());
    let sec = InviteSecrets::derive(&seed);
    open_bundle(sealed, link.kind, &link.account_id, link.expiry, &sec.bundle_key, now_ms)
}

// ------------------------------------------------------------------- node accessors (M3 §5.6)

/// The tags of own invite `invite_id`: `(invite_tag, lan_bundle_tag)`. The LAN tag addresses the
/// invite bundle carried on the LAN (M3 V8).
pub fn invite_tags(store: &Store, invite_id: i64) -> Result<([u8; 8], [u8; 8])> {
    let seed = load_seed(store, invite_id)?;
    Ok((hp_crypto::invite_tag(&seed), lan_bundle_tag(&seed)))
}

/// Where whoever comes by a copy of the personal link `invite_id` writes to (M5c layouts §1); `None`
/// for a one-time link.
pub fn copy_tags(store: &Store, invite_id: i64) -> Result<Option<[[u8; 8]; hp_wire::consts::KEY_TAGS as usize]>> {
    Ok(key_secret(store, invite_id)?.map(|s| crate::invitekey::listen_tags(&s)))
}

/// The keys of the cover for each of the two tags of [`invite_tags`] (M1b §6.7).
pub fn invite_covers(store: &Store, invite_id: i64) -> Result<(CoverKey, CoverKey)> {
    let seed = load_seed(store, invite_id)?;
    Ok((CoverKey::undated(CoverKind::Invite, &seed), CoverKey::undated(CoverKind::Lan, &seed)))
}

/// The `invite_dht_key` signer of an own invite (HLD §5.3; M4 §6.2): signs the bundle's DHT items.
pub fn invite_dht_signer(store: &Store, invite_id: i64) -> Result<hp_crypto::Ed25519SigningKey> {
    let seed = load_seed(store, invite_id)?;
    Ok(crate::invite::dht_signer(&seed))
}

/// The `invite_knock` infohash of an own invite (HLD §5.3; M4 §6.2).
pub fn invite_knock(store: &Store, invite_id: i64) -> Result<[u8; 20]> {
    let seed = load_seed(store, invite_id)?;
    Ok(crate::invite::InviteSecrets::derive(&seed).knock)
}

/// M4 §15.28: the invite tag and punch key of an own invite (its invite punches open under the
/// key; only single-use invites are passed on, §6.2).
pub fn invite_punch(store: &Store, invite_id: i64) -> Result<([u8; 8], SecretBytes<32>)> {
    let seed = load_seed(store, invite_id)?;
    let s = crate::invite::InviteSecrets::derive(&seed);
    Ok((s.invite_tag, SecretBytes::from_array(*s.punch_key.expose_secret())))
}

/// The LAN invite-bundle tag of an invite seed (M3 V8).
pub fn lan_bundle_tag(seed: &SecretBytes<32>) -> [u8; 8] {
    let k = hp_crypto::derive_key::<32>(&hp_crypto::labels::INVITE_LAN_BUNDLE, seed.expose_secret());
    let mut t = [0u8; 8];
    t.copy_from_slice(&k.expose_secret()[..8]);
    t
}

/// Invites whose tag the inviter listens on: open ones, used single-use ones (their requester
/// addresses the inviter by the invite tag until the contact is final; M3 §5.6), and expired
/// reusable links while something from them is under way (see [`invite_tick`]).
/// `(invite_id, invite_tag, lan_bundle_tag, expiry_min)`: an expired link has no seed and no
/// bundle left, so no LAN bundle tag (`None`).
pub type OpenInvite = (i64, [u8; 8], Option<[u8; 8]>, u32);

/// The invites this device listens for (see [`OpenInvite`]): a single-use link another own
/// device made is left out (M5a §4.2), so this device neither listens for it nor publishes it.
pub fn open_invites(store: &Store) -> Result<Vec<OpenInvite>> {
    let ids: Vec<(i64, Vec<u8>, u32, i64)> = {
        // not a single-use link another own device made: only its maker answers it (M5a §4.2)
        let mut st = store.conn().prepare(&format!(
            "SELECT invite_id, invite_tag, expiry_min, state FROM invite WHERE (state IN (1, 2) AND (kind = 2 OR creator_device_id IS NULL)) OR (state = 3 AND kind = 2 AND {UNDER_WAY})"
        ))?;
        let it = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get(1)?, r.get::<_, i64>(2)? as u32, r.get(3)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    let mut out = Vec::new();
    for (id, tag, exp, state) in ids {
        if state == 3 {
            out.push((id, arr(&tag, "invite_tag")?, None, exp));
        } else {
            let (t, l) = invite_tags(store, id)?;
            out.push((id, t, Some(l), exp));
        }
    }
    Ok(out)
}

/// The invite a provisional contact came through (`contact.origin_invite`).
pub fn origin_invite(store: &Store, account_id: &[u8; 32]) -> Result<Option<i64>> {
    Ok(store.conn().query_row("SELECT origin_invite FROM contact WHERE account_id = ?1", [&account_id[..]], |r| r.get::<_, Option<i64>>(0)).optional()?.flatten())
}
