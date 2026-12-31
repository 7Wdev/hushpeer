//! The account state moved to a new device (M5a §2.5 step 3 and 4): E reads its store into
//! [`StateItem`]s in stream order, and N writes them into a new store. The stream's order,
//! padding and `End` are [`crate::devstate`]'s.

use std::collections::HashMap;
use std::path::Path;

use hp_crypto::{hash, SecretBytes, XwhSecretKey};
use hp_platform::{KeyVault, UserAuth};
use hp_store::sql::params;
use hp_store::{seal_value, Store};
use hp_wire::devrecord::{ContactRow, InviteRow, MailboxDuty, MailboxOwn, OwnAks, Provisional, Setting, StateItem, SyncGone, SyncLww, UserText};
use hp_wire::devrecord::whole_op_kind;
use hp_wire::sync::OpId;
use hp_wire::{Manifest, OwnAddressKeySet, PrekeyRecord, SecretKey32};
use rand_core::CryptoRng;
use zeroize::Zeroize;

use crate::account::{aks_row_key, arr, copy32, load_own_aks, own_prekey_record, secs, txn, Account};
use crate::error::{IdentityError, Result};
use crate::blockstore;
use crate::invite::InviteSecrets;
use crate::keys::{AccountKeys, DeviceKeys};
use crate::lanes::FloodState;
use crate::names::{normalize_name, skeleton};

fn key32(b: &SecretBytes<32>) -> SecretKey32 {
    SecretKey32::from_bytes(*b.expose_secret())
}

fn opt_u64(v: Option<i64>) -> Option<u64> {
    v.filter(|&x| x > 0).map(|x| x as u64)
}

fn rows<T>(store: &Store, sql: &str, f: impl FnMut(&hp_store::sql::Row<'_>) -> core::result::Result<T, hp_store::sql::Error>) -> Result<Vec<T>> {
    let mut st = store.conn().prepare(sql)?;
    let it = st.query_map([], f)?;
    Ok(it.collect::<core::result::Result<_, _>>()?)
}

// ---------------------------------------------------------------------------------- E: export

/// E's side of §2.5 step 3: every state record, in stream order, for the new device whose
/// signed prekey record is `new_prekey`. `manifest` is the new manifest (N added, not yet
/// published). Never read: sessions, skipped keys, own signed prekey seeds, E's device keys,
/// outbox rows, held envelopes, fragments, request lanes, the relay store, `engine_state`.
///
/// Each open invite goes out with the device that made it (`creator_device_id`, E when NULL).
/// Right after the manifest, `LinkedBy` names E itself.
pub fn export_state(store: &Store, account: &Account, root_seed: &SecretBytes<32>, manifest: &[u8], new_prekey: &[u8]) -> Result<Vec<StateItem>> {
    let me = account.account_id;
    let m = Manifest::decode(manifest)?;
    if m.account_id != me {
        return Err(IdentityError::WrongAccountId);
    }
    let mut out = vec![StateItem::RootSeed(key32(root_seed))];
    // own part: prekey records of every device in the new manifest, own sets
    let mut prekeys: HashMap<[u8; 16], Vec<u8>> = HashMap::new();
    prekeys.insert(account.device.device_id, own_prekey_record(store)?);
    let n = PrekeyRecord::decode(new_prekey)?;
    prekeys.insert(n.device_id, new_prekey.to_vec());
    for (dev, rec) in rows(store, &format!("SELECT device_id, record FROM prekey WHERE account_id = x'{}'", hex(&me)), |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)))? {
        prekeys.entry(arr(&dev, "device_id")?).or_insert(rec);
    }
    let devices: Vec<[u8; 16]> = m.devices.iter().map(|d| d.device_id).collect();
    out.push(StateItem::OwnManifest(m));
    // E names itself, so N knows which device not to mark (orch, issue #1, 7925413089)
    out.push(StateItem::LinkedBy(account.device.device_id));
    for d in &devices {
        let rec = prekeys.get(d).ok_or(IdentityError::InvalidInput("no prekey record for an own device"))?;
        out.push(StateItem::OwnPrekey(PrekeyRecord::decode(rec)?));
    }
    let own: Vec<(i64, Option<i64>)> = rows(store, &format!("SELECT aks_version, listen_until_epoch FROM address_key_set WHERE account_id = x'{}' ORDER BY manifest_version, aks_version", hex(&me)), |r| {
        Ok((r.get(0)?, r.get(1)?))
    })?;
    for (v, until) in own {
        let set = load_own_aks(store, &me, v as u64)?.ok_or(IdentityError::Corrupt("own address key set"))?;
        out.push(StateItem::OwnAks(OwnAks { listen_until_epoch: until.map(|e| e as u64), set }));
    }

    // contacts, each with its manifest, prekey records and newest two sets
    let tags: HashMap<i64, [u8; 8]> = rows(store, "SELECT invite_id, invite_tag FROM invite", |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))?
        .into_iter()
        .filter_map(|(i, t)| <[u8; 8]>::try_from(t.as_slice()).ok().map(|t| (i, t)))
        .collect();
    // not an unproven contact (M1a §6.9): its session is this device's alone, and so is the id it
    // stands under. Once it is proven here, the new device hears of it as of any new contact.
    type ContactCols = (Vec<u8>, String, Option<String>, i64, i64, Option<i64>, Option<Vec<u8>>, Option<Vec<u8>>, Option<i64>, i64, Option<Vec<u8>>, bool);
    let contacts: Vec<ContactCols> = rows(
        store,
        "SELECT account_id, display_name, nickname, verified, provisional, provisional_until_ms, claimed_device_id, claimed_dik_hash, origin_invite, added_ms, reintro_secret_sealed, unanswered \
         FROM contact WHERE claimed_account_id IS NULL ORDER BY account_id",
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?, r.get(11)?)),
    )?;
    for (id, name, nick, verified, prov, until, dev, dik, origin, added, reintro, unanswered) in contacts {
        let account_id: [u8; 32] = arr(&id, "account_id")?;
        let provisional = if prov != 0 {
            Some(Provisional {
                until_ms: opt_u64(until).ok_or(IdentityError::Corrupt("provisional contact"))?,
                claimed_device_id: arr(dev.as_deref().unwrap_or_default(), "claimed_device_id")?,
                claimed_dik_hash: arr(dik.as_deref().unwrap_or_default(), "claimed_dik_hash")?,
            })
        } else {
            None
        };
        let reintro_secret = match reintro {
            Some(s) => Some(key32(&store.sealer().open_array::<32>("contact", "reintro_secret_sealed", &account_id, &s)?)),
            None => None,
        };
        out.push(StateItem::Contact(ContactRow {
            account_id,
            display_name: UserText(name.into_bytes()),
            nickname: UserText(nick.unwrap_or_default().into_bytes()),
            verified: verified != 0,
            provisional,
            origin_invite_tag: origin.and_then(|i| tags.get(&i).copied()),
            added_ms: added as u64,
            reintro_secret,
            unanswered,
        }));
        let man: Option<Vec<u8>> = rows(store, &format!("SELECT bytes FROM manifest WHERE account_id = x'{}'", hex(&account_id)), |r| r.get(0))?.pop();
        if let Some(b) = man {
            out.push(StateItem::ContactManifest(Manifest::decode(&b)?));
        }
        for rec in rows(store, &format!("SELECT record FROM prekey WHERE account_id = x'{}' ORDER BY device_id", hex(&account_id)), |r| r.get::<_, Vec<u8>>(0))? {
            out.push(StateItem::ContactPrekey { account_id, record: PrekeyRecord::decode(&rec)? });
        }
        // the sets of the two highest usable pairs by (manifest_version, aks_version); a set
        // waiting on a newer manifest stays behind (its sender is known only to this device). The
        // new device stores them without a sender, keyed by version alone: of two pairs with one
        // version, only the higher goes.
        let mut sets = crate::account::usable_aks(store, &account_id, 2)?;
        if let [hi, lo] = sets.as_slice()
            && hi.aks_version == lo.aks_version
        {
            sets.truncate(1);
        }
        for set in sets.into_iter().rev() {
            out.push(StateItem::ContactAks { account_id, set });
        }
    }

    // open invites; reusable ones with their prekey seeds
    type InviteCols = (i64, i64, Vec<u8>, Vec<u8>, Option<Vec<u8>>, Option<String>, i64, i64, u8, u8, Option<Vec<u8>>, Option<Vec<u8>>);
    let invites: Vec<InviteCols> = rows(
        store,
        "SELECT invite_id, kind, seed_sealed, invite_tag, access_key_sealed, label, created_ms, expiry_min, state, min_work, creator_device_id, key_secret_sealed FROM invite WHERE state = 1 ORDER BY invite_id",
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?, r.get(11)?)),
    )?;
    for (iid, kind, seed, tag, access, label, created, expiry, state, min_work, creator, key_secret) in invites {
        let creator_device_id = match creator {
            Some(c) => arr(&c, "creator_device_id")?,
            None => account.device.device_id,
        };
        let rk = (iid as u64).to_be_bytes();
        let invite_tag: [u8; 8] = arr(&tag, "invite_tag")?;
        let seed = store.sealer().open_array::<32>("invite", "seed_sealed", &rk, &seed)?;
        let access_key = match access {
            Some(a) => Some(key32(&store.sealer().open_array::<32>("invite", "access_key_sealed", &rk, &a)?)),
            None => None,
        };
        let key_secret = match key_secret {
            Some(s) => Some(key32(&store.sealer().open_array::<32>("invite", "key_secret_sealed", &rk, &s)?)),
            None => None,
        };
        out.push(StateItem::Invite(InviteRow {
            invite_tag,
            kind: u8::try_from(kind).map_err(|_| IdentityError::Corrupt("invite kind"))?,
            seed: key32(&seed),
            access_key,
            label: UserText(label.unwrap_or_default().into_bytes()),
            created_ms: created as u64,
            expiry_min: u32::try_from(expiry).map_err(|_| IdentityError::Corrupt("invite expiry"))?,
            state,
            min_work,
            creator_device_id,
            key_secret,
        }));
        // a single-use link's prekey seed never leaves the device that made it (orch, §2.5): N
        // gets the invite seed to show and revoke the link, never the seed that opens a request
        if kind != 2 {
            continue;
        }
        type PrekeyCols = (u32, i64, Vec<u8>, Option<i64>, Option<i64>);
        let pks: Vec<PrekeyCols> = rows(
            store,
            &format!("SELECT prekey_id, created_s, seed_sealed, superseded_ms, delete_after_ms FROM invite_prekey WHERE invite_id = {iid} ORDER BY prekey_id"),
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
        for (pid, created_s, sealed, sup, del) in pks {
            let mut prk = rk.to_vec();
            prk.extend_from_slice(&pid.to_be_bytes());
            let s = store.sealer().open_array::<32>("invite_prekey", "seed_sealed", &prk, &sealed)?;
            out.push(StateItem::InvitePrekey { invite_tag, prekey_id: pid, created_s: created_s as u64, seed: key32(&s), superseded_ms: opt_u64(sup), delete_after_ms: opt_u64(del) });
        }
    }

    // settings: the keys hp-node reads, and the account's name
    let setting = |key: &str| -> Result<Option<Vec<u8>>> { Ok(rows(store, &format!("SELECT value FROM settings WHERE key = '{key}'"), |r| r.get(0))?.pop()) };
    if let Some(v) = setting("read_receipts")? {
        out.push(StateItem::Setting(Setting::ReadReceipts(v.first().is_some_and(|&b| b != 0))));
    }
    if let Some(v) = setting("link_previews")? {
        out.push(StateItem::Setting(Setting::LinkPreviews(v.first().is_some_and(|&b| b != 0))));
    }
    if let Some(v) = setting("disappear_default")? {
        let s: [u8; 4] = arr(&v, "disappear_default")?;
        out.push(StateItem::Setting(Setting::DisappearDefault(u32::from_be_bytes(s))));
    }
    if let Some(v) = setting("ask_first")? {
        out.push(StateItem::Setting(Setting::AskFirst(v.first().is_some_and(|&b| b != 0))));
    }
    out.push(StateItem::Setting(Setting::DisplayName(UserText(account.display_name.clone().into_bytes()))));
    for (conv, peer, d) in rows(
        store,
        "SELECT conv_id, peer_account_id, disappearing_s FROM conversation WHERE kind = 1 AND peer_account_id IS NOT NULL AND disappearing_s IS NOT NULL ORDER BY conv_id",
        |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, i64>(2)?)),
    )? {
        out.push(StateItem::ConversationSetting {
            conv_id: arr(&conv, "conv_id")?,
            peer: arr(&peer, "peer")?,
            disappearing_s: u32::try_from(d).map_err(|_| IdentityError::Corrupt("disappearing_s"))?,
        });
    }

    // mailboxes, both sides
    for (slot, acc, key, state, asked) in rows(store, "SELECT slot, account_id, key_sealed, state, asked_ms FROM mailbox_own ORDER BY slot", |r| {
        Ok((r.get::<_, u8>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, Vec<u8>>(2)?, r.get::<_, u8>(3)?, r.get::<_, i64>(4)?))
    })? {
        let key = key32(&store.sealer().open_array::<32>("mailbox_own", "key_sealed", &[slot], &key)?);
        out.push(StateItem::MailboxOwn(MailboxOwn { slot, account_id: arr(&acc, "account_id")?, key, state, asked_ms: asked as u64, listen_until_epoch: None }));
    }
    for id in rows(store, "SELECT account_id FROM mailbox_exclude ORDER BY account_id", |r| r.get::<_, Vec<u8>>(0))? {
        out.push(StateItem::MailboxExclude(arr(&id, "account_id")?));
    }
    for (owner, key, slot, acc, seen, state) in rows(store, "SELECT owner, key_sealed, slot, accepted_ms, last_owner_seen_ms, state FROM mailbox_duty ORDER BY owner", |r| {
        Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, u8>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?, r.get::<_, u8>(5)?))
    })? {
        let owner: [u8; 32] = arr(&owner, "owner")?;
        let key = key32(&store.sealer().open_array::<32>("mailbox_duty", "key_sealed", &owner, &key)?);
        out.push(StateItem::MailboxDuty(MailboxDuty { owner, key, slot, accepted_ms: acc as u64, last_owner_seen_ms: seen as u64, state }));
    }

    // sync state and labels
    if let Some(c) = rows(store, "SELECT counter FROM sync_clock WHERE id = 1", |r| r.get::<_, i64>(0))?.pop() {
        out.push(StateItem::SyncClock(c as u64));
    }
    // a row that has its op's whole body goes as that op (M5c layouts §6)
    let mut whole = Vec::new();
    type LwwRow = (u8, Vec<u8>, i64, Vec<u8>, Option<i64>, Option<Vec<u8>>, Option<Vec<u8>>);
    for (kind, key, counter, dev, until, undoes, body) in rows(store, "SELECT kind, key, counter, device_id, tombstone_until_ms, undoes, body_sealed FROM sync_lww ORDER BY kind, key", |r| {
        Ok::<LwwRow, _>((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
    })? {
        if whole_op_kind(kind) {
            let id = crate::syncstore::id_of(counter, &dev)?;
            let sealed = body.ok_or(IdentityError::Corrupt("sync_lww.body_sealed"))?;
            whole.push(StateItem::Op(Box::new(blockstore::open_whole(store.sealer(), kind, &key, id, &sealed)?)));
            continue;
        }
        let undoes = match undoes {
            Some(u) => {
                let (c, d) = u.split_at_checked(8).ok_or(IdentityError::Corrupt("sync_lww.undoes"))?;
                Some(OpId { counter: u64::from_be_bytes(arr(c, "sync_lww.undoes")?), device_id: arr(d, "sync_lww.undoes")? })
            }
            None => None,
        };
        out.push(StateItem::SyncLww(SyncLww { kind, key, counter: counter as u64, device_id: arr(&dev, "device_id")?, tombstone_until_ms: opt_u64(until), undoes }));
    }
    // sync_gone (orch, 2026-12-17; §7.3): N derives the same sync_hash_key, so the rows stay
    // valid, and its kind 4, 5, 6 and 11 digests equal E's
    for (kind, kh, counter, dev) in rows(store, "SELECT kind, key_hash, counter, device_id FROM sync_gone ORDER BY kind, key_hash, counter, device_id", |r| {
        Ok((r.get::<_, u8>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, i64>(2)?, r.get::<_, Vec<u8>>(3)?))
    })? {
        let counter = u64::try_from(counter).map_err(|_| IdentityError::Corrupt("sync_gone.counter"))?;
        out.push(StateItem::SyncGone(SyncGone { kind, key_hash: arr(&kh, "sync_gone.key_hash")?, counter, device_id: arr(&dev, "device_id")? }));
    }
    out.append(&mut whole);
    for (id, until) in rows(store, "SELECT account_id, until_ms FROM sync_tombstone_contact ORDER BY account_id", |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?)))? {
        out.push(StateItem::SyncTombstone { account_id: arr(&id, "account_id")?, until_ms: until as u64 });
    }
    for (dev, label, seen) in rows(store, "SELECT device_id, label, last_seen_ms FROM own_device ORDER BY device_id", |r| {
        Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<i64>>(2)?))
    })? {
        out.push(StateItem::DeviceLabel { device_id: arr(&dev, "device_id")?, label: UserText(label.unwrap_or_default().into_bytes()), last_seen_ms: opt_u64(seen) });
    }
    Ok(out)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// ---------------------------------------------------------------------------------- N: import

fn bad_record() -> IdentityError {
    IdentityError::LinkAborted(hp_wire::devlink::AbortReason::BadRecord)
}

fn text(t: &UserText, what: &'static str) -> Result<String> {
    String::from_utf8(t.0.clone()).map_err(|_| IdentityError::Corrupt(what))
}

impl Account {
    /// N's side of §2.5 step 4: writes the received state (already checked by
    /// [`crate::devstate::StateReader`], `End` included) into a new store, made in a temporary
    /// sibling directory and renamed into place (M1a C4). `device` and the signed prekey
    /// (`spk_record`, `spk_seed`) are the ones N sent in its `DeviceOffer`.
    ///
    /// The root seed must give the manifest's `account_id`, else `WrongAccountId` (`BadAccount`
    /// on the link), and the manifest must list `device` with its keys. The record after the
    /// manifest is `LinkedBy`, E's `device_id`: another device of the manifest, never this one,
    /// else `BadRecord` (orch, issue #1, 7925413089). The transferred `Unblock` rows are marked
    /// for every other own device but E (M5a §4.3, orch 2026-12-17); the id is not stored.
    ///
    /// Invites (§4.2): N stores every open one, so it can show and revoke it, with the device
    /// that made it. Reusable ones are answered by N too (their bundles are sealed for N);
    /// single-use ones are answered only by their creator, so N gets no prekey or bundle for them.
    #[allow(clippy::too_many_arguments)]
    pub fn create_from_link(
        dir: &Path,
        vault: &mut dyn KeyVault,
        auth: &mut dyn UserAuth,
        rng: &mut dyn CryptoRng,
        now_ms: u64,
        device: DeviceKeys,
        spk_record: &[u8],
        spk_seed: &SecretBytes<32>,
        items: Vec<StateItem>,
    ) -> Result<(Store, Account)> {
        let (pending, account) = Self::create_from_link_pending(dir, vault, auth, rng, now_ms, device, spk_record, spk_seed, items)?;
        Ok((pending.finalize()?, account))
    }

    /// As [`Self::create_from_link`], but the store stays in its temporary directory, committed
    /// and not renamed into place: N renames it (`PendingStore::finalize`) only once E has
    /// confirmed `Stored`, and deletes it (`PendingStore::abandon`) on an `Abort` before that
    /// (M5a §2.5 step 4).
    #[allow(clippy::too_many_arguments)]
    pub fn create_from_link_pending(
        dir: &Path,
        vault: &mut dyn KeyVault,
        auth: &mut dyn UserAuth,
        rng: &mut dyn CryptoRng,
        now_ms: u64,
        device: DeviceKeys,
        spk_record: &[u8],
        spk_seed: &SecretBytes<32>,
        items: Vec<StateItem>,
    ) -> Result<(hp_store::PendingStore, Account)> {
        // the own part first, checked before anything is written
        let mut it = items.into_iter();
        let root = match it.next() {
            Some(StateItem::RootSeed(k)) => SecretBytes::<32>::from_array(*k.expose_secret()),
            _ => return Err(IdentityError::InvalidInput("the state starts with the root seed")),
        };
        let keys = AccountKeys::derive(&root);
        let manifest = match it.next() {
            Some(StateItem::OwnManifest(m)) => m,
            _ => return Err(IdentityError::InvalidInput("the root seed is followed by the manifest")),
        };
        let mbytes = manifest.encode()?;
        crate::manifest::verify_manifest(&mbytes, Some(&keys.account_id))?;
        let mut account = Account { account_id: keys.account_id, aik_pub: keys.aik_pub.clone(), device, display_name: String::new() };
        let me = manifest.devices.iter().find(|d| d.device_id == account.device.device_id).ok_or(IdentityError::InvalidInput("this device is not in the manifest"))?;
        if account.device_entry(me.added_at) != *me {
            return Err(IdentityError::InvalidInput("this device's keys are not the manifest's"));
        }
        // E, the device that linked this one, is another device of the manifest
        let linked_by = match it.next() {
            Some(StateItem::LinkedBy(d)) if d != account.device.device_id && manifest.devices.iter().any(|x| x.device_id == d) => d,
            _ => return Err(bad_record()),
        };
        let spk = PrekeyRecord::decode(spk_record)?;
        if spk.device_id != account.device.device_id {
            return Err(IdentityError::InvalidInput("the prekey record is not this device's"));
        }
        let rest: Vec<StateItem> = it.collect();
        // the own part is whole (as the reader's `End` check requires), so a stream cut short
        // makes no store
        if !rest.iter().any(|i| matches!(i, StateItem::OwnPrekey(_))) || !rest.iter().any(|i| matches!(i, StateItem::OwnAks(_))) {
            return Err(bad_record());
        }
        let name = rest
            .iter()
            .find_map(|i| match i {
                StateItem::Setting(Setting::DisplayName(n)) => Some(text(n, "display name")),
                _ => None,
            })
            .transpose()?
            .map(|n| normalize_name(n.as_bytes()))
            .unwrap_or_default();
        account.display_name = name;

        let mut pending = Store::create(dir, vault, auth, rng)?;
        let auk = copy32(pending.auk());
        let root_sealed = seal_value(&auk, rng, "account", "root_seed_sealed", &account.account_id, root.expose_secret())?;
        let store = pending.store();
        let dsk_sealed = store.sealer().seal(rng, "device_self", "dsk_seed_sealed", &account.device.device_id, account.device.dsk_seed.expose_secret())?;
        let dik_sealed = store.sealer().seal(rng, "device_self", "dik_seed_sealed", &account.device.device_id, account.device.dik.expose_seed())?;
        let spk_sealed = store.sealer().seal(rng, "own_spk", "seed_sealed", &spk.spk_id.to_be_bytes(), spk_seed.expose_secret())?;
        // M5a §4.4: the same sync_hash_key as every own device, from the root seed
        let hk_sealed = crate::syncstore::seal_hash_key(store.sealer(), rng, &account.account_id, &root)?;
        let me_id = account.account_id;
        txn(store, |tx, _| {
            tx.execute(
                "INSERT INTO account (id, account_id, aik_pub, root_seed_sealed, display_name, created_ms, sync_hash_key_sealed) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)",
                params![&me_id[..], &account.aik_pub.as_bytes()[..], root_sealed, account.display_name, now_ms as i64, hk_sealed],
            )?;
            tx.execute(
                "INSERT INTO device_self (id, device_id, dsk_seed_sealed, dik_seed_sealed, created_ms) VALUES (1, ?1, ?2, ?3, ?4)",
                params![&account.device.device_id[..], dsk_sealed, dik_sealed, now_ms as i64],
            )?;
            tx.execute(
                "INSERT INTO manifest (account_id, version, bytes, hash, received_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![&me_id[..], manifest.version as i64, mbytes, &hash(&mbytes)[..], now_ms as i64],
            )?;
            tx.execute(
                "INSERT INTO own_spk (spk_id, created_s, record, seed_sealed) VALUES (?1, ?2, ?3, ?4)",
                params![spk.spk_id, spk.created_at as i64, spk_record, spk_sealed],
            )?;
            tx.execute("INSERT INTO rotation_state (id) VALUES (1)", [])?;
            // §2.5 step 6: its sessions are still to be set up. The commit that writes the
            // set-ups clears it, so a stop before that makes them at the next start
            tx.execute("INSERT INTO link_setup_pending (id) VALUES (1)", [])?;
            Ok(())
        })?;
        import(store, &account, rest, &linked_by, now_ms, rng)?;
        // §6.1: it knows of no backup post yet, and waits for one
        crate::posting::linked(store, &account, &linked_by, now_ms)?;
        Ok((pending, account))
    }
}

/// Seals and writes the rest of the stream (after the root seed and the manifest).
fn import(store: &mut Store, account: &Account, items: Vec<StateItem>, linked_by: &[u8; hp_wire::consts::DEVICE_ID_LEN], now_ms: u64, rng: &mut dyn CryptoRng) -> Result<()> {
    let me = account.account_id;
    // invites first, so contacts can point at the new ids
    let mut invite_ids: HashMap<[u8; 8], i64> = HashMap::new();
    let mut invite_rows = Vec::new();
    type Pk = (u32, u64, SecretBytes<32>, Option<u64>, Option<u64>);
    let mut invite_pks: HashMap<[u8; 8], Vec<Pk>> = HashMap::new();
    for i in &items {
        match i {
            StateItem::Invite(r) if matches!(r.kind, 1 | 2) => {
                invite_ids.insert(r.invite_tag, invite_ids.len() as i64 + 1);
                invite_rows.push(r);
            }
            StateItem::InvitePrekey { invite_tag, prekey_id, created_s, seed, superseded_ms, delete_after_ms } => {
                invite_pks.entry(*invite_tag).or_default().push((*prekey_id, *created_s, SecretBytes::from_array(*seed.expose_secret()), *superseded_ms, *delete_after_ms));
            }
            _ => {}
        }
    }

    // the own other devices but E, each marked for the Unblock rows that come (M5a §4.3, Q-S19):
    // at the commit point this device holds exactly E's kind 6 rows (orch, 2026-12-17)
    let others: Vec<[u8; hp_wire::consts::DEVICE_ID_LEN]> = crate::account::load_manifest(store, &me)?
        .map(|(m, _)| m.devices.iter().map(|d| d.device_id).filter(|d| *d != account.device.device_id && d != linked_by).collect())
        .unwrap_or_default();

    // sealing, all of it before the transaction
    let mut sql: Vec<(String, Vec<hp_store::sql::Value>)> = Vec::new();
    use hp_store::sql::Value as V;
    let b = |v: &[u8]| V::Blob(v.to_vec());
    let i = |v: i64| V::Integer(v);
    let on = |v: Option<u64>| v.map_or(V::Null, |x| V::Integer(x as i64));
    for r in &invite_rows {
        let id = invite_ids[&r.invite_tag];
        let rk = (id as u64).to_be_bytes();
        let seed = SecretBytes::<32>::from_array(*r.seed.expose_secret());
        let sec = InviteSecrets::derive(&seed);
        if sec.invite_tag != r.invite_tag {
            return Err(IdentityError::Corrupt("invite tag"));
        }
        // a single-use invite is answered only by its creator: no prekey, no bundle here
        let pks = if r.kind == 2 { invite_pks.remove(&r.invite_tag).unwrap_or_default() } else { Vec::new() };
        let creator = if r.creator_device_id == account.device.device_id { V::Null } else { b(&r.creator_device_id) };
        let mut pk_sql = Vec::new();
        for (pid, created_s, s, sup, del) in &pks {
            let pubk = *XwhSecretKey::from_seed(copy32(s)).public_key().as_bytes();
            let mut prk = rk.to_vec();
            prk.extend_from_slice(&pid.to_be_bytes());
            let sealed = store.sealer().seal(rng, "invite_prekey", "seed_sealed", &prk, s.expose_secret())?;
            pk_sql.push((
                "INSERT INTO invite_prekey (invite_id, prekey_id, created_s, pub, seed_sealed, superseded_ms, delete_after_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)".to_string(),
                vec![i(id), i(i64::from(*pid)), i(*created_s as i64), b(&pubk), V::Blob(sealed), on(*sup), on(*del)],
            ));
        }
        // a personal link's bundle is sealed below, once the list of marks is here
        if (r.kind == 2) != r.key_secret.is_some() {
            return Err(IdentityError::Corrupt("invite key secret"));
        }
        let key_secret = match &r.key_secret {
            Some(k) => V::Blob(store.sealer().seal(rng, "invite", "key_secret_sealed", &rk, k.expose_secret())?),
            None => V::Null,
        };
        let seed_sealed = store.sealer().seal(rng, "invite", "seed_sealed", &rk, seed.expose_secret())?;
        let access = match &r.access_key {
            Some(k) => V::Blob(store.sealer().seal(rng, "invite", "access_key_sealed", &rk, k.expose_secret())?),
            None => V::Null,
        };
        let label = if r.label.0.is_empty() { V::Null } else { V::Text(text(&r.label, "invite label")?) };
        sql.push((
            "INSERT INTO invite (invite_id, kind, seed_sealed, invite_tag, access_key_sealed, label, created_ms, expiry_min, state, min_work, bundle_sealed, creator_device_id, key_secret_sealed) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, x'', ?11, ?12)"
                .to_string(),
            vec![
                i(id),
                i(i64::from(r.kind)),
                V::Blob(seed_sealed),
                b(&r.invite_tag),
                access,
                label,
                i(r.created_ms as i64),
                i(i64::from(r.expiry_min)),
                i(i64::from(r.state)),
                i(i64::from(r.min_work)),
                creator,
                key_secret,
            ],
        ));
        sql.extend(pk_sql);
        if r.state == 1 && r.kind == 2 {
            sql.push((
                "INSERT INTO flood_state (invite_id, ring, ring_hour, protected, quiet_hours, min_work_prev, min_work_changed_ms) VALUES (?1, ?2, ?3, 0, 0, ?4, 0)".to_string(),
                vec![i(id), V::Blob(FloodState::new(now_ms).ring_bytes().to_vec()), i((now_ms / 3_600_000) as i64), i(i64::from(r.min_work))],
            ));
        }
    }

    for item in &items {
        match item {
            StateItem::OwnPrekey(rec) if rec.device_id != account.device.device_id => sql.push((
                "INSERT INTO prekey (account_id, device_id, spk_id, created_s, record) VALUES (?1, ?2, ?3, ?4, ?5)".to_string(),
                vec![b(&me), b(&rec.device_id), i(i64::from(rec.spk_id)), i(rec.created_at as i64), b(&rec.encode())],
            )),
            StateItem::OwnPrekey(_) => {}
            StateItem::OwnAks(o) => {
                let set = OwnAddressKeySet::decode(&o.set.encode()?)?;
                if !crate::aks::check_own(&set) {
                    return Err(IdentityError::Corrupt("own address key set: beacon key"));
                }
                if i64::try_from(set.set.aks_version).is_err() || i64::try_from(set.set.manifest_version).is_err() {
                    return Err(IdentityError::Corrupt("own address key set: version"));
                }
                let mut e = set.encode()?;
                let sealed = store.sealer().seal(rng, "address_key_set", "keys_sealed", &aks_row_key(&me, set.set.aks_version), &e)?;
                e.zeroize();
                sql.push((
                    "INSERT INTO address_key_set (account_id, aks_version, manifest_version, effective_epoch, listen_until_epoch, intro_permitted, keys_sealed, received_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"
                        .to_string(),
                    vec![
                        b(&me),
                        i(set.set.aks_version as i64),
                        i(set.set.manifest_version as i64),
                        i(set.set.effective_epoch as i64),
                        on(o.listen_until_epoch),
                        i(i64::from(set.set.intro_key.is_some())),
                        V::Blob(sealed),
                        i(now_ms as i64),
                    ],
                ));
            }
            StateItem::Contact(c) => {
                let name = normalize_name(&c.display_name.0);
                let nick = if c.nickname.0.is_empty() { None } else { Some(normalize_name(&c.nickname.0)) };
                let reintro = match &c.reintro_secret {
                    Some(k) => V::Blob(store.sealer().seal(rng, "contact", "reintro_secret_sealed", &c.account_id, k.expose_secret())?),
                    None => V::Null,
                };
                let (prov, until, dev, dik) = match &c.provisional {
                    Some(p) => (1, i(p.until_ms as i64), b(&p.claimed_device_id), b(&p.claimed_dik_hash)),
                    None => (0, V::Null, V::Null, V::Null),
                };
                let origin = c.origin_invite_tag.and_then(|t| invite_ids.get(&t).copied()).map_or(V::Null, V::Integer);
                sql.push((
                    "INSERT INTO contact (account_id, display_name, name_skeleton, nickname, nickname_skeleton, verified, provisional, provisional_until_ms, claimed_device_id, claimed_dik_hash, origin_invite, added_ms, reintro_secret_sealed, unanswered) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)"
                        .to_string(),
                    vec![
                        b(&c.account_id),
                        V::Text(name.clone()),
                        V::Text(skeleton(&name)),
                        nick.clone().map_or(V::Null, V::Text),
                        nick.as_deref().map(skeleton).map_or(V::Null, V::Text),
                        i(i64::from(c.verified)),
                        i(prov),
                        until,
                        dev,
                        dik,
                        origin,
                        i(c.added_ms as i64),
                        reintro,
                        i(i64::from(c.unanswered)),
                    ],
                ));
            }
            StateItem::ContactManifest(m) => {
                let bytes = m.encode()?;
                sql.push((
                    "INSERT INTO manifest (account_id, version, bytes, hash, received_ms) VALUES (?1, ?2, ?3, ?4, ?5)".to_string(),
                    vec![b(&m.account_id), i(m.version as i64), b(&bytes), b(&hash(&bytes)), i(now_ms as i64)],
                ));
            }
            StateItem::ContactPrekey { account_id, record } => sql.push((
                "INSERT INTO prekey (account_id, device_id, spk_id, created_s, record) VALUES (?1, ?2, ?3, ?4, ?5)".to_string(),
                vec![b(account_id), b(&record.device_id), i(i64::from(record.spk_id)), i(record.created_at as i64), b(&record.encode())],
            )),
            StateItem::ContactAks { account_id, set } => {
                if i64::try_from(set.aks_version).is_err() || i64::try_from(set.manifest_version).is_err() {
                    return Err(IdentityError::Corrupt("contact address key set: version"));
                }
                let mut e = set.encode()?;
                let sealed = store.sealer().seal(rng, "address_key_set", "keys_sealed", &aks_row_key(account_id, set.aks_version), &e)?;
                e.zeroize();
                sql.push((
                    "INSERT INTO address_key_set (account_id, aks_version, manifest_version, effective_epoch, intro_permitted, keys_sealed, received_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)".to_string(),
                    vec![b(account_id), i(set.aks_version as i64), i(set.manifest_version as i64), i(set.effective_epoch as i64), i(i64::from(set.intro_key.is_some())), V::Blob(sealed), i(now_ms as i64)],
                ));
            }
            // stored below, whole and with its id; the blocklist follows from the blocks that stand
            StateItem::Op(_) => {}
            StateItem::Setting(s) => {
                let (k, v) = match s {
                    Setting::ReadReceipts(x) => ("read_receipts", vec![u8::from(*x)]),
                    Setting::LinkPreviews(x) => ("link_previews", vec![u8::from(*x)]),
                    Setting::DisappearDefault(x) => ("disappear_default", x.to_be_bytes().to_vec()),
                    Setting::AskFirst(x) => ("ask_first", vec![u8::from(*x)]),
                    Setting::DisplayName(_) => continue,
                };
                sql.push(("INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)".to_string(), vec![V::Text(k.to_string()), V::Blob(v)]));
            }
            StateItem::ConversationSetting { conv_id, peer, disappearing_s } => sql.push((
                // §4.1: the message that set the timer is not here, so the timer is also the base
                "INSERT INTO conversation (conv_id, kind, peer_account_id, disappearing_s, timer_base_s) VALUES (?1, 1, ?2, ?3, ?3)".to_string(),
                vec![b(conv_id), b(peer), i(i64::from(*disappearing_s))],
            )),
            // held mailbox keys stay on the device that holds them (§5.2): what a mailbox holds
            // under them was sealed for the devices of that time. No device sends a released row
            // (state 3, only in the `MailboxChoice` sync op); one read here is dropped.
            StateItem::MailboxOwn(m) if m.state == 3 => {}
            StateItem::MailboxOwn(m) => {
                let sealed = store.sealer().seal(rng, "mailbox_own", "key_sealed", &[m.slot], m.key.expose_secret())?;
                sql.push((
                    "INSERT INTO mailbox_own (slot, account_id, key_sealed, state, asked_ms) VALUES (?1, ?2, ?3, ?4, ?5)".to_string(),
                    vec![i(i64::from(m.slot)), b(&m.account_id), V::Blob(sealed), i(i64::from(m.state)), i(m.asked_ms as i64)],
                ));
            }
            StateItem::MailboxExclude(id) => sql.push(("INSERT INTO mailbox_exclude (account_id) VALUES (?1)".to_string(), vec![b(id)])),
            StateItem::MailboxDuty(d) => {
                let sealed = store.sealer().seal(rng, "mailbox_duty", "key_sealed", &d.owner, d.key.expose_secret())?;
                sql.push((
                    "INSERT INTO mailbox_duty (owner, key_sealed, slot, accepted_ms, last_owner_seen_ms, state) VALUES (?1, ?2, ?3, ?4, ?5, ?6)".to_string(),
                    vec![b(&d.owner), V::Blob(sealed), i(i64::from(d.slot)), i(d.accepted_ms as i64), i(d.last_owner_seen_ms as i64), i(i64::from(d.state))],
                ));
            }
            StateItem::SyncClock(c) => sql.push(("INSERT INTO sync_clock (id, counter) VALUES (1, ?1)".to_string(), vec![i(*c as i64)])),
            StateItem::SyncLww(l) => {
                sql.push((
                    "INSERT INTO sync_lww (kind, key, counter, device_id, tombstone_until_ms, undoes) VALUES (?1, ?2, ?3, ?4, ?5, ?6)".to_string(),
                    vec![
                        i(i64::from(l.kind)),
                        b(&l.key),
                        i(l.counter as i64),
                        b(&l.device_id),
                        on(l.tombstone_until_ms),
                        l.undoes.map_or(V::Null, |u| V::Blob([&u.counter.to_be_bytes()[..], &u.device_id[..]].concat())),
                    ],
                ));
            }
            StateItem::SyncGone(g) => sql.push((
                "INSERT INTO sync_gone (kind, key_hash, counter, device_id) VALUES (?1, ?2, ?3, ?4)".to_string(),
                vec![i(i64::from(g.kind)), b(&g.key_hash), i(g.counter as i64), b(&g.device_id)],
            )),
            StateItem::SyncTombstone { account_id, until_ms } => sql.push((
                "INSERT INTO sync_tombstone_contact (account_id, until_ms) VALUES (?1, ?2)".to_string(),
                vec![b(account_id), i(*until_ms as i64)],
            )),
            StateItem::DeviceLabel { device_id, label, last_seen_ms } => {
                let l = if label.0.is_empty() { V::Null } else { V::Text(normalize_name(&label.0)) };
                sql.push(("INSERT INTO own_device (device_id, label, last_seen_ms) VALUES (?1, ?2, ?3)".to_string(), vec![b(device_id), l, on(*last_seen_ms)]));
            }
            StateItem::RootSeed(_) | StateItem::OwnManifest(_) => return Err(IdentityError::InvalidInput("own part twice")),
            StateItem::LinkedBy(_) => return Err(bad_record()),
            StateItem::Invite(_) | StateItem::InvitePrekey { .. } | StateItem::Padding(_) | StateItem::End { .. } => {}
        }
    }
    txn(store, |tx, sealer| {
        for (q, args) in &sql {
            tx.execute(q, hp_store::sql::params_from_iter(args.iter()))?;
        }
        // rows as E has them, so nothing is judged here: both devices keep and drop by the same rules
        for item in &items {
            let StateItem::Op(op) = item else { continue };
            blockstore::put_whole_in(tx, &mut crate::syncstore::Sealing { sealer, rng: &mut *rng }, op, now_ms)?;
        }
        crate::syncstore::list_blocks_in(tx)?;
        crate::account::reseal_links_in(tx, sealer, account, now_ms, rng)?;
        // the old mailbox keys stay on the device that holds them, and its rows' marks are not in
        // the records: a row's key that is not in the set may be one that a newer set dropped, so
        // this device publishes none of those (§4.3); the set of the device that may tells it
        crate::account::mark_dropped_tx(tx, sealer, &account.account_id, true)?;
        for d in &others {
            crate::syncstore::mark_linked(tx, d)?;
        }
        Ok(())
    })?;
    Ok(())
}

/// For tests and the driver: `secs` of the store's clock rule.
#[doc(hidden)]
pub fn now_s(ms: u64) -> u64 {
    secs(ms)
}
