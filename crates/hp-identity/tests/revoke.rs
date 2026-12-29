//! Device revocation (M5a §3.2): one transaction, then the sends.

mod common;

use common::*;
use hp_crypto::test_rng::TestRng;
use hp_identity::account::{self, InviteOptions, ReplacedLink};
use hp_identity::manifest::{build_manifest, verify_manifest};
use hp_identity::IdentityError;
use hp_platform::NoAuth;
use hp_store::sql::params;
use hp_wire::{DeviceEntry, InviteKind};

fn entry(seed: u64) -> DeviceEntry {
    let mut r = TestRng::seeded(seed + 100);
    let d = hp_identity::keys::DeviceKeys::generate(&mut r, &[]);
    DeviceEntry { device_id: d.device_id, dsk_pub: Box::new(*d.dsk.verifying_key().as_bytes()), dik_pub: Box::new(*d.dik.public_key().as_bytes()), added_at: 1 }
}

/// A node whose manifest lists itself and `others`, with `revoked` already revoked.
fn node_with(name: &str, seed: u64, others: &[DeviceEntry], revoked: Vec<[u8; 16]>) -> Node {
    let mut a = Node::new(name, seed);
    let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    let (cur, _) = account::load_manifest(&a.store, &a.account.account_id).unwrap().unwrap();
    let mut devs = vec![a.account.device_entry(1)];
    devs.extend(others.iter().cloned());
    let m = build_manifest(&keys.aik, devs, revoked, cur.version, 1, &mut a.rng).unwrap();
    account::accept_manifest(&mut a.store, &m, Some(&a.account.account_id), T0).unwrap();
    a
}

fn count(n: &Node, sql: &str) -> i64 {
    n.store.conn().query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn revocation_replaces_keys_links_and_sessions_in_one_go() {
    let dev2 = entry(1);
    let mut a = node_with("rv-a", 40, &[dev2.clone(), entry(2)], vec![]);
    let me = a.account.account_id;
    let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    // invites: one single-use, one reusable with an access word and a label
    let (single, _) = account::create_invite(&mut a.store, &a.account, InviteKind::SingleUse, InviteOptions::default(), T0, &mut a.rng).unwrap();
    let opts = InviteOptions { label: Some("club"), access_word: Some("otter"), expiry_min: 0 };
    let (reusable, _) = account::create_invite(&mut a.store, &a.account, InviteKind::Reusable, opts, T0, &mut a.rng).unwrap();
    // contacts: one plain, one blocked
    let b = Node::new("rv-b", 41);
    let c = Node::new("rv-c", 42);
    let set_b = account::own_aks(&b.store, &b.account).unwrap();
    let set_c = account::own_aks(&c.store, &c.account).unwrap();
    account::add_contact(&mut a.store, &b.account.account_id, "b", &set_b, T0, &mut a.rng).unwrap();
    account::add_contact(&mut a.store, &c.account.account_id, "c", &set_c, T0, &mut a.rng).unwrap();
    account::block(&mut a.store, &c.account.account_id, 1, T0).unwrap();
    // mailboxes: slots 0 and 3 active, 2 asked, 4 free (a released key lives in mailbox_key_held)
    for (slot, state, who) in [(0u8, 2u8, [10u8; 32]), (2, 1, [12; 32]), (3, 2, [13; 32])] {
        a.store
            .conn()
            .execute("INSERT INTO mailbox_own (slot, account_id, key_sealed, state, asked_ms) VALUES (?1, ?2, x'01', ?3, 5)", params![slot, &who[..], state])
            .unwrap();
    }
    // the revoked device's prekey record, session and skipped key; another device's session stays
    let sess = |n: &Node, sid: u8, dev: &[u8; 16]| {
        n.store
            .conn()
            .execute(
                "INSERT INTO session (session_id, setup_id, peer_account_id, peer_device_id, status, state_version, state_sealed, updated_ms) VALUES (?1, ?2, ?3, ?4, 2, 1, x'00', 0)",
                params![&[sid; 16][..], &[sid + 100; 16][..], &me[..], &dev[..]],
            )
            .unwrap();
    };
    sess(&a, 1, &dev2.device_id);
    sess(&a, 2, &entry(2).device_id);
    a.store.conn().execute("INSERT INTO skipped_key (session_id, chain, epoch, n, key_sealed, expires_ms) VALUES (?1, 1, 0, 0, x'00', 0)", [&[1u8; 16][..]]).unwrap();
    a.store
        .conn()
        .execute("INSERT INTO prekey (account_id, device_id, spk_id, created_s, record) VALUES (?1, ?2, 1, 0, x'00')", params![&me[..], &dev2.device_id[..]])
        .unwrap();
    let old = account::own_aks(&a.store, &a.account).unwrap();
    let (before, _) = account::load_manifest(&a.store, &me).unwrap().unwrap();

    let now = T0 + 10_000_000;
    a.store.conn().execute("INSERT INTO own_device (device_id, label) VALUES (?1, 'old phone')", params![&dev2.device_id[..]]).unwrap();
    let r = account::revoke_device(&mut a.store, &a.account, &keys, &dev2.device_id, now, &mut a.rng).unwrap();
    assert_eq!(count(&a, "SELECT count(*) FROM own_device"), 0, "the revoked device's label goes too");

    // the manifest: without the device, the device in `revoked`, stored and marked unpublished
    let m = verify_manifest(&r.manifest, Some(&me)).unwrap();
    assert!(m.version > before.version);
    assert_eq!(m.devices.len(), 2);
    assert!(m.devices.iter().all(|d| d.device_id != dev2.device_id));
    assert_eq!(m.revoked, vec![dev2.device_id]);
    assert_eq!(account::load_manifest(&a.store, &me).unwrap().unwrap().1, r.manifest);
    assert_eq!(count(&a, "SELECT version FROM manifest_publish_pending WHERE id = 1"), m.version as i64);
    // step 6a: the new set is marked as not yet sent in the same transaction (upkeep B4), so a
    // stop before the commit of its sends still gets it to every contact
    assert_eq!(count(&a, "SELECT aks_version FROM rotation_unsent WHERE id = 1"), r.aks.aks_version as i64);
    assert_eq!(account::unsent_aks(&mut a.store, &a.account).unwrap().map(|s| s.aks_version), Some(r.aks.aks_version));
    // step 6d: so are its `AksUpdate` op, the mailboxes' `MailboxChoice` ops and their asks, built
    // again from the rows with the same new keys; clearing another version's mark leaves them
    let v = Some(r.aks.aks_version as i64);
    let owed = account::SetOwed { aks_op: v, mailbox_ops: v, mailbox_asks: v };
    assert_eq!(account::set_owed(&a.store).unwrap(), owed);
    let asks = |x: &[([u8; 32], hp_wire::sync::MailboxAsk)]| -> Vec<([u8; 32], u8, [u8; 32], u64)> { x.iter().map(|(acc, k)| (*acc, k.slot, *k.key.expose_secret(), k.quota)).collect() };
    assert_eq!(asks(&account::mailbox_asks_now(&a.store).unwrap()), asks(&r.mailbox_asks));
    let other = v.map(|v| v - 1);
    a.store.transaction(|tx, _| Ok(account::clear_owed(tx, &account::SetOwed { aks_op: other, mailbox_ops: other, mailbox_asks: other })?)).unwrap();
    assert_eq!(account::set_owed(&a.store).unwrap(), owed);
    a.store.transaction(|tx, _| Ok(account::clear_owed(tx, &account::SetOwed { mailbox_asks: v, ..Default::default() })?)).unwrap();
    assert_eq!(account::set_owed(&a.store).unwrap(), account::SetOwed { mailbox_asks: None, ..owed });
    // the address key set: rotated at once, one mailbox key per active slot, the old set listened on
    assert_eq!(r.aks.aks_version, hp_identity::aks::next_version(old.aks_version, now).unwrap(), "max(v + 1, now_s)");
    assert_eq!(account::own_aks(&a.store, &a.account).unwrap().aks_version, r.aks.aks_version);
    assert_ne!(r.aks.tag_key.expose_secret(), old.tag_key.expose_secret());
    assert_ne!(r.aks.addr_key.expose_secret(), old.addr_key.expose_secret());
    assert_eq!(r.aks.mbox_keys.len(), 2);
    let q = format!("SELECT count(*) FROM address_key_set WHERE aks_version = {} AND listen_until_epoch IS NOT NULL", old.aks_version);
    assert_eq!(count(&a, &q), 1);
    // the notice: contacts that are not blocked
    assert_eq!(r.notify, vec![b.account.account_id]);
    // mailboxes: every asked or active slot gets a new key and a new ask; a free slot stays free
    let slots: Vec<u8> = r.mailbox_asks.iter().map(|(_, ask)| ask.slot).collect();
    assert_eq!(slots, vec![0, 2, 3]);
    assert_eq!(r.mailbox_asks[0].0, [10; 32]);
    assert_eq!(r.mailbox_asks[0].1.key.expose_secret(), r.aks.mbox_keys[0].expose_secret());
    assert_eq!(r.mailbox_asks[2].1.key.expose_secret(), r.aks.mbox_keys[1].expose_secret());
    assert!(r.aks.mbox_keys.iter().all(|k| k.expose_secret() != r.mailbox_asks[1].1.key.expose_secret()));
    for (_, ask) in &r.mailbox_asks {
        let sealed: Vec<u8> = a.store.conn().query_row("SELECT key_sealed FROM mailbox_own WHERE slot = ?1", [ask.slot], |x| x.get(0)).unwrap();
        let k = a.store.sealer().open_array::<32>("mailbox_own", "key_sealed", &[ask.slot], &sealed).unwrap();
        assert_eq!(k.expose_secret(), ask.key.expose_secret());
        assert_eq!(ask.quota, hp_wire::consts::MAILBOX_QUOTA_PER_OWNER);
    }
    assert_eq!(count(&a, "SELECT count(*) FROM mailbox_own WHERE slot = 4"), 0);
    assert_eq!(count(&a, "SELECT asked_ms FROM mailbox_own WHERE slot = 2"), now as i64);
    assert_eq!(count(&a, "SELECT asked_ms FROM mailbox_own WHERE slot = 0"), 5);
    // invites: all open links revoked, reusable ones listed for replacing
    assert_eq!(r.revoked_invites, vec![single]);
    assert_eq!(r.replaced_links, vec![ReplacedLink { invite_id: reusable, label: Some("club".into()), expiry_min: 0, had_access_word: true }]);
    assert_eq!(count(&a, "SELECT count(*) FROM invite WHERE state != 4"), 0);
    assert_eq!(count(&a, "SELECT count(*) FROM invite_prekey"), 0);
    assert_eq!(count(&a, "SELECT count(*) FROM invite WHERE length(seed_sealed) > 0 OR length(bundle_sealed) > 0 OR access_key_sealed IS NOT NULL"), 0);
    // the device's sessions, skipped keys and prekey record are gone; the other device's stay
    assert_eq!(count(&a, "SELECT count(*) FROM session"), 1);
    assert_eq!(count(&a, "SELECT count(*) FROM skipped_key"), 0);
    assert_eq!(count(&a, "SELECT count(*) FROM prekey"), 0);
    // the revocation was the rotation: none follows within the batch
    assert!(account::rotation_tick(&mut a.store, &a.account, now + 1, &mut a.rng).unwrap().is_none());
}

#[test]
fn revocation_refuses_this_device_and_unknown_ones_and_changes_nothing() {
    let dev2 = entry(3);
    let mut a = node_with("rv-r", 43, &[dev2], vec![]);
    let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    let (before, bytes) = account::load_manifest(&a.store, &a.account.account_id).unwrap().unwrap();
    let own = a.account.device.device_id;
    let e = account::revoke_device(&mut a.store, &a.account, &keys, &own, T0, &mut a.rng);
    assert!(matches!(e, Err(IdentityError::InvalidInput(_))));
    let e = account::revoke_device(&mut a.store, &a.account, &keys, &[0xEE; 16], T0, &mut a.rng);
    assert!(matches!(e, Err(IdentityError::InvalidInput(_))));
    // another account's AIK is refused
    let mut b = Node::new("rv-r2", 44);
    let other = b.account.aik(&b.store, &mut b.vault, &mut NoAuth).unwrap();
    let e = account::revoke_device(&mut a.store, &a.account, &other, &entry(3).device_id, T0, &mut a.rng);
    assert!(matches!(e, Err(IdentityError::WrongAccountId)));
    let (after, after_bytes) = account::load_manifest(&a.store, &a.account.account_id).unwrap().unwrap();
    assert_eq!((before.version, bytes), (after.version, after_bytes));
    assert_eq!(count(&a, "SELECT count(*) FROM address_key_set"), 1);
}

/// The split of M5a §3.2 (`hp-node` signs off its engine thread): a revoking manifest signed
/// from a stored manifest that changed meanwhile is refused with nothing changed, and so is a
/// manifest that is not the revocation of that device (another device dropped, an older version,
/// another account's); the one signed from the current manifest then commits.
#[test]
fn a_revocation_signed_from_a_manifest_that_changed_meanwhile_or_not_this_revocation_is_refused() {
    let (dev2, dev3) = (entry(5), entry(6));
    let mut a = node_with("rv-s", 46, &[dev2.clone(), dev3.clone()], vec![]);
    let me = a.account.account_id;
    let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    let (inv, _) = account::create_invite(&mut a.store, &a.account, InviteKind::SingleUse, InviteOptions::default(), T0, &mut a.rng).unwrap();
    let (cur, base) = account::revocation_base(&a.store, &a.account, &dev2.device_id).unwrap();
    let signed = hp_identity::manifest::revoke_device(&keys.aik, &cur, &dev2.device_id, T0 / 1000, &mut a.rng).unwrap();
    let unchanged = |a: &Node, inv: i64, what: &str| {
        assert_eq!(count(a, "SELECT count(*) FROM address_key_set"), 1, "{what}: no new set");
        assert_eq!(count(a, &format!("SELECT state FROM invite WHERE invite_id = {inv}")), 1, "{what}: the invite stays open");
        assert_eq!(count(a, "SELECT count(*) FROM manifest_publish_pending"), 0, "{what}: nothing to publish");
    };
    // not this revocation: another device dropped, or another account's manifest
    let other = hp_identity::manifest::revoke_device(&keys.aik, &cur, &dev3.device_id, T0 / 1000, &mut a.rng).unwrap();
    let e = account::commit_revocation(&mut a.store, &a.account, &dev2.device_id, &base, &other, T0, &mut a.rng);
    assert!(matches!(e, Err(IdentityError::InvalidInput(_))), "{:?}", e.err());
    let mut b = Node::new("rv-s2", 47);
    let kb = b.account.aik(&b.store, &mut b.vault, &mut NoAuth).unwrap();
    let (cb, _) = account::load_manifest(&b.store, &b.account.account_id).unwrap().unwrap();
    let theirs = build_manifest(&kb.aik, cb.devices.clone(), vec![dev2.device_id], cb.version, T0 / 1000, &mut b.rng).unwrap();
    let e = account::commit_revocation(&mut a.store, &a.account, &dev2.device_id, &base, &theirs, T0, &mut a.rng);
    assert!(matches!(e, Err(IdentityError::WrongAccountId)), "{:?}", e.err());
    unchanged(&a, inv, "not this revocation");
    // the stored manifest changes meanwhile (a newer own manifest arrived): refused
    let mut devs = cur.devices.clone();
    devs.retain(|d| d.device_id != dev3.device_id);
    let newer = build_manifest(&keys.aik, devs, vec![dev3.device_id], cur.version, T0 / 1000 + 5, &mut a.rng).unwrap();
    account::accept_manifest(&mut a.store, &newer, Some(&me), T0).unwrap();
    // that manifest removes a device, so it closed the link this device had made (M5a §3.2 step 4,
    // `revoke_links.rs`); a link made after it is what the refused commit must leave open
    assert_eq!(count(&a, &format!("SELECT state FROM invite WHERE invite_id = {inv}")), 4);
    let (inv, _) = account::create_invite(&mut a.store, &a.account, InviteKind::SingleUse, InviteOptions::default(), T0, &mut a.rng).unwrap();
    let e = account::commit_revocation(&mut a.store, &a.account, &dev2.device_id, &base, &signed, T0, &mut a.rng);
    assert!(matches!(e, Err(IdentityError::StaleVersion { .. })), "{:?}", e.err());
    unchanged(&a, inv, "a manifest that changed meanwhile");
    assert_eq!(account::load_manifest(&a.store, &me).unwrap().unwrap().1, newer);
    // signed again from the current manifest: it commits
    let (cur, base) = account::revocation_base(&a.store, &a.account, &dev2.device_id).unwrap();
    let signed = hp_identity::manifest::revoke_device(&keys.aik, &cur, &dev2.device_id, T0 / 1000, &mut a.rng).unwrap();
    let r = account::commit_revocation(&mut a.store, &a.account, &dev2.device_id, &base, &signed, T0, &mut a.rng).unwrap();
    assert_eq!(r.manifest, signed);
    assert_eq!(r.revoked_invites, vec![inv]);
    let m = verify_manifest(&account::load_manifest(&a.store, &me).unwrap().unwrap().1, Some(&me)).unwrap();
    let mut revoked = m.revoked.clone();
    revoked.sort();
    let mut want = vec![dev3.device_id, dev2.device_id];
    want.sort();
    assert_eq!(revoked, want);
    assert_eq!(account::own_aks(&a.store, &a.account).unwrap().aks_version, r.aks.aks_version, "the set rotated");
}

#[test]
fn the_33rd_revocation_fails_before_anything_changes() {
    let dev2 = entry(4);
    let full: Vec<[u8; 16]> = (0..32u8).map(|i| [i + 1; 16]).collect();
    let mut a = node_with("rv-f", 45, std::slice::from_ref(&dev2), full);
    let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    let (inv, _) = account::create_invite(&mut a.store, &a.account, InviteKind::SingleUse, InviteOptions::default(), T0, &mut a.rng).unwrap();
    let e = account::revoke_device(&mut a.store, &a.account, &keys, &dev2.device_id, T0, &mut a.rng);
    assert!(matches!(e, Err(IdentityError::TooManyRevoked)));
    assert_eq!(count(&a, "SELECT count(*) FROM address_key_set"), 1);
    assert_eq!(count(&a, &format!("SELECT state FROM invite WHERE invite_id = {inv}")), 1);
}

#[test]
fn an_old_sets_mailbox_keys_are_held_not_listened_on_and_the_hold_is_bounded() {
    const DAY: u64 = 86_400_000;
    let mut a = node_with("rv-h", 60, &[entry(61)], vec![]);
    let me = a.account.account_id;
    // all five mailboxes, so every set holds `MAILBOXES_MAX` mailbox keys
    for slot in 0..hp_wire::consts::MAILBOXES_MAX as u8 {
        a.store.conn().execute("INSERT INTO mailbox_own (slot, account_id, key_sealed, state, asked_ms) VALUES (?1, ?2, x'01', 2, 5)", params![slot, &[10 + slot; 32][..]]).unwrap();
    }
    // a rotation every hour (a block each time)
    let mut versions = Vec::new();
    for h in 0..(hp_wire::consts::AKS_HELD_MAX as u64 + 6) {
        let now = T0 + h * 3_600_000;
        account::block(&mut a.store, &[h as u8 + 100; 32], 1, now).unwrap();
        if let Some(r) = account::rotation_tick(&mut a.store, &a.account, now, &mut a.rng).unwrap() {
            assert_eq!(r.aks.mbox_keys.len(), hp_wire::consts::MAILBOXES_MAX as usize);
            versions.push(r.aks.aks_version);
        }
    }
    // 10 days later: past every listening window, inside the hold
    let later = T0 + 10 * DAY;
    account::block(&mut a.store, &[250; 32], 1, later).unwrap();
    account::rotation_tick(&mut a.store, &a.account, later, &mut a.rng).unwrap();
    let epoch = hp_identity::aks::tag_epoch(later) as i64;
    let listened = count(&a, &format!("SELECT count(*) FROM address_key_set WHERE account_id = x'{}' AND listen_until_epoch >= {epoch}", hex(&me)));
    let old = count(&a, &format!("SELECT count(*) FROM address_key_set WHERE account_id = x'{}' AND listen_until_epoch < {epoch}", hex(&me)));
    assert_eq!(listened, 1, "only the set superseded today is listened on");
    assert_eq!(old, 0, "an old set goes when its listening ends (M1a §8.3); only its mailbox keys are held");
    let held = count(&a, "SELECT count(*) FROM mailbox_key_held WHERE mode = 2");
    assert_eq!(held as usize, hp_wire::consts::AKS_HELD_KEYS_MAX, "the hold is bounded: 32 sets' worth of keys (orch)");
    // the oldest went first: the rows left are the newest ones
    let first: i64 = count(&a, "SELECT min(id) FROM mailbox_key_held");
    let last: i64 = count(&a, "SELECT max(id) FROM mailbox_key_held");
    assert_eq!(last - first + 1, held, "the oldest held keys went first");
    // the first set was made before the mailboxes, so it had no mailbox key; every later one had five
    assert_eq!(versions.len() * hp_wire::consts::MAILBOXES_MAX as usize, last as usize, "five held keys per superseded set that had them");
    assert!(account::held_mailbox_keys(&a.store, epoch as u64).unwrap().listen.is_empty(), "none of them is listened on");
    // 40 days later every held key is gone (the hold is MAILBOX_HOLD_EPOCHS after the listening)
    let much_later = later + 40 * DAY;
    account::rotation_tick(&mut a.store, &a.account, much_later, &mut a.rng).unwrap();
    let left = count(&a, &format!("SELECT count(*) FROM address_key_set WHERE account_id = x'{}'", hex(&me)));
    assert_eq!(count(&a, "SELECT count(*) FROM mailbox_key_held"), 0, "every held key is gone");
    assert_eq!(left, 1, "only the current set is left");
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Stand-in's review of 6b, point 4: a revoked own device's `sync_pending` rows go with it, as
/// its label does; a contact's manifest that drops a device with the id of an own device
/// (contacts know our device ids from our manifest) leaves that device's rows.
#[test]
fn a_revoked_devices_waiting_ops_go_with_it() {
    let (dev2, dev3) = (entry(62), entry(63));
    let mut a = node_with("rv-pend", 64, &[dev2.clone(), dev3.clone()], vec![]);
    let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    for d in [&dev2, &dev3] {
        a.store.conn().execute("INSERT INTO sync_pending (to_device, kind, key) VALUES (?1, 5, ?2)", params![&d.device_id[..], &[0x58u8; 32][..]]).unwrap();
    }
    let waiting = |a: &Node, d: &DeviceEntry| a.store.conn().query_row("SELECT count(*) FROM sync_pending WHERE to_device = ?1", [&d.device_id[..]], |r| r.get::<_, i64>(0)).unwrap();
    // a contact lists a device with dev3's id, then drops it
    let mut c = Node::new("rv-pend-c", 65);
    let ckeys = c.account.aik(&c.store, &mut c.vault, &mut NoAuth).unwrap();
    let (cur, _) = account::load_manifest(&c.store, &c.account.account_id).unwrap().unwrap();
    let fake = DeviceEntry { device_id: dev3.device_id, ..entry(66) };
    let m1 = build_manifest(&ckeys.aik, vec![c.account.device_entry(1), fake], vec![], cur.version, 1, &mut c.rng).unwrap();
    let v1 = hp_wire::Manifest::decode(&m1).unwrap().version;
    let m2 = build_manifest(&ckeys.aik, vec![c.account.device_entry(1)], vec![], v1, 2, &mut c.rng).unwrap();
    account::accept_manifest(&mut a.store, &m1, Some(&c.account.account_id), T0).unwrap();
    account::accept_manifest(&mut a.store, &m2, Some(&c.account.account_id), T0).unwrap();
    assert_eq!(waiting(&a, &dev3), 1, "a contact's manifest deleted an own device's waiting op");
    account::revoke_device(&mut a.store, &a.account, &keys, &dev2.device_id, T0 + 10_000_000, &mut a.rng).unwrap();
    assert_eq!(waiting(&a, &dev2), 0, "the revoked device's waiting ops go with it");
    assert_eq!(waiting(&a, &dev3), 1, "another device's stay");
}
