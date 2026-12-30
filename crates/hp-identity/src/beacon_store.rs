//! What the account beacon (M5a §6.3, §3.6) keeps in the store. [`crate::beacon`] is the pure
//! half; `hp-node`'s `beacon` and `engine::beacon` say when to read, publish and fetch.
//!
//! - **The own object** ([`own_object`]): it is remade only when what it holds changes. A stop does
//!   not make a new one: contacts would fetch it again, and the pieces of the old one would stay at
//!   the anchors under tags nobody knows any more.
//! - **One object for all own devices** ([`adopt`]): each device can make one of the same contents,
//!   under its own random key. Of two, all take the one with the lower hash, so a contact that reads
//!   the beacon after another own device published it has nothing to fetch.
//! - **Which own sets** the beacon is read and published under ([`own_sets`]).
//! - **What was read of a contact's beacon** ([`read_state`]), and the own manifest the user was
//!   told of ([`alert`]).

use hp_crypto::hash;
use hp_store::sql::{params, OptionalExtension, Transaction};
use hp_store::Store;
use hp_wire::beacon::{ManifestObject, ManifestObjectSealed, ObjectRef};
use hp_wire::{Manifest, OwnAddressKeySet, PrekeyRecord, SecretKey32};
use rand_core::CryptoRng;
use subtle::ConstantTimeEq;

use crate::account::{arr, load_manifest, load_own_aks, own_aks_full, own_prekey_record, txn, Account};
use crate::beacon::{seal_object, CheckedObject, SealedObject};
use crate::error::{IdentityError, Result};

const ROW: &[u8] = &[1];

/// This account's object, as its anchors hold it.
#[derive(Debug)]
pub struct OwnObject {
    pub manifest_version: u64,
    pub sealed: SealedObject,
}

/// What the object is to hold now: the own manifest that stands and one record of each of its
/// devices. `None` while a device's record is not here yet: the object lists them all, and another
/// own device makes it meanwhile.
fn contents(store: &Store, account: &Account) -> Result<Option<ManifestObject>> {
    let (manifest, _) = load_manifest(store, &account.account_id)?.ok_or(IdentityError::Corrupt("own manifest missing"))?;
    let mut prekeys = Vec::with_capacity(manifest.devices.len());
    for d in &manifest.devices {
        let rec: Option<Vec<u8>> = if d.device_id == account.device.device_id {
            Some(own_prekey_record(store)?)
        } else {
            store.conn().query_row("SELECT record FROM prekey WHERE account_id = ?1 AND device_id = ?2", params![&account.account_id[..], &d.device_id[..]], |r| r.get(0)).optional()?
        };
        let Some(rec) = rec else { return Ok(None) };
        prekeys.push(PrekeyRecord::decode(&rec)?);
    }
    Ok(Some(ManifestObject { manifest, prekeys }))
}

/// The stored object, with the digest of what it holds.
fn stored(store: &Store) -> Result<Option<(OwnObject, [u8; 32])>> {
    // manifest_version, content_hash, key_sealed, object
    type Row = (i64, Vec<u8>, Vec<u8>, Vec<u8>);
    let row: Option<Row> =
        store.conn().query_row("SELECT manifest_version, content_hash, key_sealed, object FROM beacon_object WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).optional()?;
    let Some((version, content, key, object)) = row else { return Ok(None) };
    let key = store.sealer().open("beacon_object", "key_sealed", ROW, &key)?;
    let object_key = SecretKey32::from_bytes(arr(key.expose_secret(), "beacon object key")?);
    let sealed = ManifestObjectSealed::decode(&object)?;
    let piece_count = u8::try_from(ManifestObjectSealed::piece_count(object.len())).map_err(|_| IdentityError::Corrupt("object pieces"))?;
    let sealed = SealedObject { sealed, object: ObjectRef { object_key, object_hash: hash(&object), piece_count } };
    Ok(Some((OwnObject { manifest_version: version as u64, sealed }, arr(&content, "beacon object contents")?)))
}

fn put(store: &mut Store, version: u64, content: &[u8; 32], o: &SealedObject, rng: &mut dyn CryptoRng) -> Result<()> {
    let bytes = o.sealed.encode()?;
    let key = store.sealer().seal(rng, "beacon_object", "key_sealed", ROW, o.object.object_key.expose_secret())?;
    txn(store, |tx, _| {
        tx.execute(
            "INSERT OR REPLACE INTO beacon_object (id, manifest_version, content_hash, key_sealed, object) VALUES (1, ?1, ?2, ?3, ?4)",
            params![version as i64, &content[..], key, bytes],
        )?;
        Ok(())
    })
}

/// This account's manifest object: the stored one while it holds what stands now, else a new one
/// under a new `object_key`, stored before it is given. `None` while an own device's prekey record
/// is not here.
///
/// Nobody is told of the own manifest by this before its own commit: the caller waits for that.
pub fn own_object(store: &mut Store, account: &Account, rng: &mut dyn CryptoRng) -> Result<Option<OwnObject>> {
    let Some(c) = contents(store, account)? else { return Ok(None) };
    let content = hash(&c.encode()?);
    // a row that can't be read is made anew
    if let Ok(Some((o, held))) = stored(store)
        && held == content
    {
        return Ok(Some(o));
    }
    let sealed = seal_object(&c, &account.account_id, rng)?;
    put(store, c.manifest.version, &content, &sealed, rng)?;
    Ok(Some(OwnObject { manifest_version: c.manifest.version, sealed }))
}

/// Another own device published `r` for the same contents (`checked` came of it): from now on this
/// device publishes that one too, if its hash is the lower one. Whether it does.
pub fn adopt(store: &mut Store, account: &Account, r: &ObjectRef, sealed: &ManifestObjectSealed, checked: &CheckedObject, rng: &mut dyn CryptoRng) -> Result<bool> {
    let Some(c) = contents(store, account)? else { return Ok(false) };
    let theirs = ManifestObject { manifest: checked.manifest.clone(), prekeys: checked.prekeys.iter().map(|(p, _)| p.clone()).collect() };
    let content = hash(&c.encode()?);
    if hash(&theirs.encode()?) != content {
        return Ok(false);
    }
    if stored(store)?.is_some_and(|(o, held)| held == content && o.sealed.object.object_hash <= r.object_hash) {
        return Ok(false);
    }
    let object = ObjectRef { object_key: SecretKey32::from_bytes(*r.object_key.expose_secret()), object_hash: r.object_hash, piece_count: r.piece_count };
    put(store, c.manifest.version, &content, &SealedObject { sealed: sealed.clone(), object }, rng)?;
    Ok(true)
}

/// An own address key set that the beacon is read under.
pub struct OwnSet {
    pub set: OwnAddressKeySet,
    /// And published: the set that stands, and after a restore the set of its backup (§6.3 step 3).
    pub publish: bool,
}

/// The own sets still listened on at `epoch`, the one that stands first.
///
/// The set of a restore's backup is published under for `RESTORE_BEACON_HOLD`, so that contacts who
/// hold only that one find the restored device. That ends early with the next rotation: a set is
/// rotated because somebody who knows it is not to find this account any more.
pub fn own_sets(store: &Store, account: &Account, epoch: u64) -> Result<Vec<OwnSet>> {
    let cur = own_aks_full(store, account)?;
    let versions: Vec<i64> = {
        let mut st = store.conn().prepare("SELECT aks_version FROM address_key_set WHERE account_id = ?1 AND from_device IS NULL AND listen_until_epoch >= ?2 ORDER BY aks_version DESC")?;
        let it = st.query_map(params![&account.account_id[..], epoch as i64], |r| r.get(0))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    let (now_v, now_pub) = (cur.set.aks_version, cur.set.beacon_pub);
    let mut out = vec![OwnSet { set: cur, publish: true }];
    for v in versions {
        let v = v as u64;
        // a mailbox update keeps the beacon key: the set before it has the same item
        let Some(set) = load_own_aks(store, &account.account_id, v)?.filter(|_| v != now_v) else { continue };
        if out.iter().any(|o| o.set.set.beacon_pub == set.set.beacon_pub) {
            continue;
        }
        let with: Option<Vec<u8>> =
            store.conn().query_row("SELECT with_pub FROM beacon_old WHERE aks_version = ?1 AND until_epoch >= ?2", params![v as i64, epoch as i64], |r| r.get(0)).optional()?;
        out.push(OwnSet { set, publish: with.is_some_and(|w| w == now_pub) });
    }
    Ok(out)
}

/// In the transaction of a restore: its backup's own set `old` stays published under until `until`,
/// beside the new one whose beacon key is `new_pub`. `cur_pub`: the set that stood before; what an
/// earlier blob of the same restore left stays, if nothing was rotated since.
pub(crate) fn restored_in(tx: &Transaction<'_>, old: i64, until: i64, cur_pub: &[u8; 32], new_pub: &[u8; 32]) -> Result<()> {
    tx.execute("DELETE FROM beacon_old WHERE with_pub <> ?1", [&cur_pub[..]])?;
    tx.execute("UPDATE beacon_old SET with_pub = ?1", [&new_pub[..]])?;
    tx.execute("INSERT OR REPLACE INTO beacon_old (aks_version, until_epoch, with_pub) VALUES (?1, ?2, ?3)", params![old, until, &new_pub[..]])?;
    Ok(())
}

/// What this device knows of an account's beacon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadState {
    /// When a read of it last ended, with or without a beacon.
    pub read_ms: Option<u64>,
    /// The last object fetched for it ([`crate::beacon::worth_a_fetch`]).
    pub object_hash: Option<[u8; 32]>,
}

pub fn read_state(store: &Store, account: &[u8; 32]) -> Result<ReadState> {
    let row: Option<(i64, Option<Vec<u8>>)> = store.conn().query_row("SELECT read_ms, object_hash FROM beacon_read WHERE account_id = ?1", [&account[..]], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    let Some((read, object)) = row else { return Ok(ReadState::default()) };
    Ok(ReadState { read_ms: Some(read as u64), object_hash: object.map(|h| arr(&h, "beacon_read.object_hash")).transpose()? })
}

/// A read of `account`'s beacon ended at `now_ms`; `object`: the object fetched and taken with it.
/// The rows of accounts that are no contacts any more go.
pub fn note_read(store: &mut Store, account: &[u8; 32], object: Option<&[u8; 32]>, now_ms: u64) -> Result<()> {
    note_reads(store, &[(*account, object.copied())], now_ms)
}

/// [`note_read`] for several accounts, in one transaction.
pub fn note_reads(store: &mut Store, reads: &[([u8; 32], Option<[u8; 32]>)], now_ms: u64) -> Result<()> {
    if reads.is_empty() {
        return Ok(());
    }
    txn(store, |tx, _| {
        tx.execute("DELETE FROM beacon_read WHERE account_id NOT IN (SELECT account_id FROM contact)", [])?;
        let mut put = tx.prepare(
            "INSERT INTO beacon_read (account_id, read_ms, object_hash) VALUES (?1, ?2, ?3) ON CONFLICT (account_id) DO UPDATE SET read_ms = excluded.read_ms, object_hash = coalesce(excluded.object_hash, object_hash)",
        )?;
        for (account, object) in reads {
            put.execute(params![&account[..], now_ms as i64, object.as_ref().map(|h| &h[..])])?;
        }
        Ok(())
    })
}

/// The newest own manifest that own-device sync never brought and the user was told of (§3.6).
pub fn alert(store: &Store) -> Result<Option<Manifest>> {
    let row: Option<Vec<u8>> = store.conn().query_row("SELECT manifest FROM beacon_alert WHERE id = 1", [], |r| r.get(0)).optional()?;
    Ok(row.map(|b| Manifest::decode(&b)).transpose()?)
}

/// The user is told of `manifest`, once: whether this is a newer one than the last.
pub fn note_alert(store: &mut Store, manifest: &Manifest) -> Result<bool> {
    if alert(store).ok().flatten().is_some_and(|m| m.version >= manifest.version) {
        return Ok(false);
    }
    let bytes = manifest.encode()?;
    txn(store, |tx, _| {
        tx.execute("INSERT OR REPLACE INTO beacon_alert (id, manifest) VALUES (1, ?1)", params![bytes])?;
        Ok(true)
    })
}

/// How an own manifest `seen` in the beacon differs from the one `held` that own-device sync brought
/// here (§3.6), if the user is to hear of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Elsewhere {
    pub added: Vec<[u8; 16]>,
    pub removed: Vec<[u8; 16]>,
}

/// §3.6, once `BEACON_ALERT_WAIT` is over: `None` if own-device sync has brought `seen`, or a later
/// manifest that knows every device of it.
///
/// A later manifest alone says nothing: this device may have linked or revoked one meanwhile, on top
/// of what it held, and never have heard of the device that `seen` adds.
pub fn elsewhere(held: &Manifest, seen: &Manifest, me: &[u8; 16]) -> Option<Elsewhere> {
    let has = |m: &Manifest, d: &[u8; 16]| m.devices.iter().any(|x| &x.device_id == d);
    let added: Vec<_> = seen.devices.iter().map(|d| d.device_id).filter(|d| !has(held, d) && !held.revoked.contains(d)).collect();
    let removed: Vec<_> = held.devices.iter().map(|d| d.device_id).filter(|d| !has(seen, d)).collect();
    let differs = if seen.version > held.version {
        true
    } else if seen.version == held.version {
        // two manifests of one version: the list tells them apart
        !added.is_empty() || !removed.is_empty()
    } else {
        !added.is_empty() || !has(seen, me)
    };
    differs.then_some(Elsewhere { added, removed })
}

/// Whether `a` and `b` name the same object.
pub fn same_object(a: &ObjectRef, b: &ObjectRef) -> bool {
    bool::from(a.object_hash.ct_eq(&b.object_hash))
}

/// The secret that this account shares with each contact (M5a §6.3, `reintro_secret`): of every proven
/// one that is not blocked and has one. A row that does not open is left out.
pub fn reintro_secrets(store: &Store) -> Result<Vec<([u8; 32], SecretKey32)>> {
    let rows: Vec<(Vec<u8>, Vec<u8>)> = {
        let mut st = store.conn().prepare(
            "SELECT account_id, reintro_secret_sealed FROM contact WHERE provisional = 0 AND reintro_secret_sealed IS NOT NULL \
             AND account_id NOT IN (SELECT account_id FROM blocklist) ORDER BY rowid",
        )?;
        let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    let open = |(a, s): &(Vec<u8>, Vec<u8>)| {
        let a: [u8; 32] = a.as_slice().try_into().ok()?;
        let k = store.sealer().open_array::<32>("contact", "reintro_secret_sealed", &a, s).ok()?;
        Some((a, SecretKey32::from_bytes(*k.expose_secret())))
    };
    Ok(rows.iter().filter_map(open).collect())
}
