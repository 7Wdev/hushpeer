//! A device that leaves its account (M5a §3.4): the leaving device's steps, and what a remaining
//! own device takes over with its manifest.

mod common;

use common::*;
use hp_crypto::hash;
use hp_crypto::test_rng::TestRng;
use hp_identity::account::{self, InviteOptions};
use hp_identity::leave::{self, Receipt};
use hp_identity::manifest::{build_manifest, revoke_device, verify_manifest, ManifestDecision};
use hp_identity::{Account, IdentityError};
use hp_platform::NoAuth;
use hp_store::sql::params;
use hp_store::{BucketKind, PutPolicy, Store, StoreError};
use hp_wire::{DeviceEntry, InviteKind};

const DAY: u64 = 86_400_000;

fn entry(seed: u64) -> DeviceEntry {
    let d = hp_identity::keys::DeviceKeys::generate(&mut TestRng::seeded(seed + 100), &[]);
    DeviceEntry { device_id: d.device_id, dsk_pub: Box::new(*d.dsk.verifying_key().as_bytes()), dik_pub: Box::new(*d.dik.public_key().as_bytes()), added_at: 1 }
}

/// A node whose manifest lists itself and `others`.
fn node_with(name: &str, seed: u64, others: &[DeviceEntry]) -> Node {
    let mut a = Node::new(name, seed);
    let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    let (cur, _) = account::load_manifest(&a.store, &a.account.account_id).unwrap().unwrap();
    let mut devs = vec![a.account.device_entry(1)];
    devs.extend(others.iter().cloned());
    let m = build_manifest(&keys.aik, devs, vec![], cur.version, 1, &mut a.rng).unwrap();
    account::accept_manifest(&mut a.store, &m, Some(&a.account.account_id), T0).unwrap();
    a
}

fn count(n: &Node, sql: &str) -> i64 {
    n.store.conn().query_row(sql, [], |r| r.get(0)).unwrap()
}

/// `a`'s manifest without `device`, signed from the stored one, and that one's hash.
fn without(a: &mut Node, device: &[u8; 16], now: u64) -> (Vec<u8>, [u8; 32]) {
    let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    let (cur, bytes) = account::load_manifest(&a.store, &a.account.account_id).unwrap().unwrap();
    (revoke_device(&keys.aik, &cur, device, now / 1000, &mut a.rng).unwrap(), hash(&bytes))
}

/// `a` leaves: step 1 at `now`.
fn leaves(a: &mut Node, now: u64) -> Vec<u8> {
    let me = a.account.device.device_id;
    let (m, _) = without(a, &me, now);
    let (_, base) = leave::base(&a.store, &a.account).unwrap();
    leave::commit(&mut a.store, &a.account, &base, &m, now).unwrap();
    m
}

fn receipt() -> Receipt {
    Receipt { envelope: [6; 408], ack_secret: [7; 16], tag: [8; 8] }
}

#[test]
fn the_last_device_cannot_leave_and_a_leave_starts_once() {
    let mut a = Node::new("lv-last", 60);
    let me = a.account.device.device_id;
    assert!(matches!(leave::base(&a.store, &a.account), Err(IdentityError::LastDevice)));
    // nor by a manifest made some other way: an empty one cannot be signed at all
    let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    let (cur, _) = account::load_manifest(&a.store, &a.account.account_id).unwrap().unwrap();
    assert!(revoke_device(&keys.aik, &cur, &me, T0 / 1000, &mut a.rng).is_err());
    assert!(!leave::leaving(&a.store, &a.account).unwrap());

    let mut a = node_with("lv-once", 61, &[entry(1)]);
    leaves(&mut a, T0 + 5);
    assert!(leave::leaving(&a.store, &a.account).unwrap());
    assert!(matches!(leave::base(&a.store, &a.account), Err(IdentityError::Leaving)));
}

/// Step 1 stores the manifest and its mark and deletes nothing: a stop right after it loses no key,
/// no session and no row. No address key set is made.
#[test]
fn the_first_step_stores_the_manifest_and_deletes_nothing() {
    let mut a = node_with("lv-first", 62, &[entry(1)]);
    let own = a.account.account_id;
    let me = a.account.device.device_id;
    account::create_invite(&mut a.store, &a.account, InviteKind::Reusable, InviteOptions::default(), T0, &mut a.rng).unwrap();
    let tables: Vec<String> = {
        let mut st = a.store.conn().prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name").unwrap();
        st.query_map([], |r| r.get(0)).unwrap().flatten().collect()
    };
    let rows = |a: &Node| -> Vec<(String, i64)> { tables.iter().filter(|t| *t != "manifest_publish_pending").map(|t| (t.clone(), count(a, &format!("SELECT count(*) FROM {t}")))).collect() };
    let before = rows(&a);
    let aks = account::own_aks(&a.store, &a.account).unwrap().aks_version;

    // checked as any revocation: a wrong base, or a manifest that revokes another device
    let (m, base) = without(&mut a, &me, T0 + 5);
    assert!(matches!(leave::commit(&mut a.store, &a.account, &[0; 32], &m, T0 + 5), Err(IdentityError::StaleVersion { .. })));
    let (other, _) = without(&mut a, &entry(1).device_id, T0 + 5);
    assert!(leave::commit(&mut a.store, &a.account, &base, &other, T0 + 5).is_err());
    let mut bad = m.clone();
    *bad.last_mut().unwrap() ^= 1;
    assert!(leave::commit(&mut a.store, &a.account, &base, &bad, T0 + 5).is_err());
    assert!(!leave::leaving(&a.store, &a.account).unwrap(), "a refused leave changes nothing");

    leave::commit(&mut a.store, &a.account, &base, &m, T0 + 5).unwrap();
    let new = verify_manifest(&m, Some(&own)).unwrap();
    assert!(new.revoked.contains(&me) && new.devices.len() == 1);
    assert_eq!(account::unpublished_manifest(&mut a.store, &a.account).unwrap().map(|(v, b)| (v, b == m)), Some((new.version, true)));
    assert_eq!(rows(&a), before, "nothing is deleted");
    assert_eq!(account::own_aks(&a.store, &a.account).unwrap().aks_version, aks);
    assert!(a.account.root_seed(&a.store, &mut a.vault, &mut NoAuth).is_ok());
    // after a restart it is still leaving
    let s = Store::open(a.store.dir(), &mut a.vault, &mut NoAuth).unwrap();
    assert!(leave::leaving(&s, &Account::load(&s).unwrap()).unwrap());
}

/// The manifest waits for what only this device holds: ops, forwards and unacknowledged bundles for
/// the own devices (one of them with nothing waiting is enough, however long it takes), and
/// messages no device of the contact acknowledged, for `BUNDLE_MAX_LIFETIME` at most.
#[test]
fn the_manifest_waits_for_ops_forwards_and_unread_messages() {
    let (n, m) = (entry(1), entry(2));
    let mut a = node_with("lv-drain", 63, &[n.clone(), m.clone()]);
    let (own, me) = (a.account.account_id, a.account.device.device_id);
    let now = T0 + 5;
    leaves(&mut a, now);
    let ready = |a: &Node, t: u64| leave::drained(&a.store, &a.account, t).unwrap();
    assert!(ready(&a, now));
    let run = |a: &Node, sql: &str| a.store.conn().execute(sql, []).unwrap();
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let own_x = hex(&own);
    for put in [
        "INSERT INTO sync_pending (to_device, kind, key) VALUES (x'DEV', 5, zeroblob(56))".to_string(),
        format!("INSERT INTO forward_out (kind, to_account, to_device, conv_account, message_id, until_ms) VALUES (1, x'{own_x}', x'DEV', zeroblob(32), zeroblob(8), 9)"),
        format!("INSERT INTO outbox (envelope, to_account, to_device, created_ms) VALUES (zeroblob(408), x'{own_x}', x'DEV', 1)"),
    ] {
        run(&a, &put.replace("DEV", &hex(&n.device_id)));
        assert!(ready(&a, now), "the other own device has everything: {put}");
        run(&a, &put.replace("DEV", &hex(&m.device_id)));
        assert!(!ready(&a, now) && !ready(&a, now + 400 * DAY), "both wait: {put}");
        for t in ["sync_pending", "forward_out", "outbox"] {
            run(&a, &format!("DELETE FROM {t}"));
        }
    }
    // a message to a contact: waits while its row is there and nobody acknowledged it
    let c = a.store.conn();
    c.execute("INSERT INTO conversation (conv_id, kind, peer_account_id) VALUES (zeroblob(16), 1, zeroblob(32))", []).unwrap();
    let put = |id: u8, ctype: u8, dev: &[u8; 16]| {
        c.execute(
            "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state) VALUES (zeroblob(16), ?1, ?2, ?3, 1, 1, ?4, x'', 1)",
            params![&[id; 8][..], &own[..], &dev[..], ctype],
        )
        .unwrap();
        c.execute("INSERT INTO outbox (envelope, to_account, to_device, created_ms, conv_id, message_id) VALUES (zeroblob(408), zeroblob(32), zeroblob(16), 1, zeroblob(16), ?1)", [&[id; 8][..]]).unwrap();
    };
    put(1, 0x10, &me); // a manifest: not something the user wrote
    put(2, 0x01, &n.device_id); // another own device's message
    assert!(ready(&a, now));
    put(3, 0x01, &me);
    assert!(!ready(&a, now) && !ready(&a, now + 3 * DAY - 1));
    assert!(ready(&a, now + 3 * DAY), "after BUNDLE_MAX_LIFETIME it goes anyway");
    c.execute("UPDATE message SET acked = 1", []).unwrap();
    assert!(ready(&a, now), "a device of the contact has it");
    c.execute("UPDATE message SET acked = 0", []).unwrap();
    c.execute("DELETE FROM outbox", []).unwrap();
    assert!(ready(&a, now), "its row expired");
}

/// The receipt counts only from a device that stays in the account, for the stored manifest, while
/// this device is leaving; the record survives a restart.
#[test]
fn only_a_remaining_devices_receipt_of_this_manifest_confirms() {
    let n = entry(1);
    let mut a = node_with("lv-rcpt", 64, std::slice::from_ref(&n));
    let me = a.account.device.device_id;
    let (_, cur) = account::load_manifest(&a.store, &a.account.account_id).unwrap().unwrap();
    assert!(!leave::is_receipt(&a.store, &a.account, &n.device_id, &leave::receipt_payload(&cur)), "not leaving");
    let m = leaves(&mut a, T0 + 5);
    let p = leave::receipt_payload(&m);
    assert_eq!(p.len(), 9);
    assert!(leave::is_receipt(&a.store, &a.account, &n.device_id, &p));
    assert!(!leave::is_receipt(&a.store, &a.account, &me, &p) && !leave::is_receipt(&a.store, &a.account, &[9; 16], &p));
    assert!(!leave::is_receipt(&a.store, &a.account, &n.device_id, &leave::receipt_payload(&cur)), "the manifest before");
    assert!(!leave::is_receipt(&a.store, &a.account, &n.device_id, &[]));
    assert!(!leave::confirmed(&a.store).unwrap());
    a.store.transaction(|tx, _| Ok(leave::confirm(tx)?)).unwrap();
    let s = Store::open(a.store.dir(), &mut a.vault, &mut NoAuth).unwrap();
    assert!(leave::confirmed(&s).unwrap());
}

/// What the deletion keeps, each on purpose: rows that hold no key of this account or device (the
/// spec has the keys and sessions deleted, not the user's messages). A new table fails this test
/// until it is put in one of the two lists.
const KEPT: [&str; 29] = [
    "schema_version", "contact", "conversation", "message", "message_parent", "reaction", "graph_gap", "pending_edit", "join_queue", "blocklist", "manifest", "manifest_conflict", "prekey", "settings", "rotation_state", "seen_envelope",
    "seen_setup", "contact_route", "net_nodes", "contact_endpoint", "own_device", "sync_clock", "sync_lww", "sync_gone", "sync_mark", "mailbox_exclude", "contact_presence", "backup_state", "sync_tombstone_contact",
];
const KEPT_FORWARD: [&str; 5] = ["forward_device", "forward_watch", "forward_day", "forward_offer", "link_contact_device"];

/// Steps 2 and 3 of §3.4: the vault holds no key, every sealed column is empty, sessions, mailbox
/// duty and relay buckets are gone; messages and contacts stay as rows, and nothing opens again.
#[test]
fn erasing_leaves_no_key_no_session_and_no_bucket() {
    let mut a = node_with("lv-erase", 65, &[entry(1)]);
    let me = a.account.device.device_id;
    account::create_invite(&mut a.store, &a.account, InviteKind::SingleUse, InviteOptions::default(), T0, &mut a.rng).unwrap();
    let opts = InviteOptions { label: Some("club"), access_word: Some("otter"), expiry_min: 0 };
    account::create_invite(&mut a.store, &a.account, InviteKind::Reusable, opts, T0, &mut a.rng).unwrap();
    let b = Node::new("lv-erase-b", 66);
    let set = account::own_aks(&b.store, &b.account).unwrap();
    account::add_contact(&mut a.store, &b.account.account_id, "b", &set, T0, &mut a.rng).unwrap();
    a.store
        .conn()
        .execute_batch(
            "UPDATE contact SET reintro_secret_sealed = x'01';
             INSERT INTO session (session_id, setup_id, peer_account_id, peer_device_id, status, state_version, state_sealed, updated_ms) VALUES (zeroblob(16), zeroblob(16), zeroblob(32), zeroblob(16), 2, 1, x'01', 0);
             INSERT INTO skipped_key (session_id, chain, epoch, n, key_sealed, expires_ms) VALUES (zeroblob(16), 1, 0, 0, x'01', 0);
             INSERT INTO engine_state (id, blob_sealed, saved_ms) VALUES (1, x'01', 0);
             INSERT INTO outbox (envelope, created_ms, ack_secret_sealed) VALUES (zeroblob(408), 1, x'01');
             INSERT INTO pending_content (content_id, ck_sealed) VALUES (zeroblob(16), x'01');
             INSERT INTO held_setup (setup_id, setup_sealed, arrived_ms) VALUES (zeroblob(16), x'01', 5);
             INSERT INTO prekey_waiting (account_id, device_id, created_s, record_sealed, received_ms) VALUES (zeroblob(32), zeroblob(16), 1, x'01', 5);
             INSERT INTO mailbox_own (slot, account_id, key_sealed, state, asked_ms) VALUES (0, zeroblob(32), x'01', 2, 0);
             INSERT INTO mailbox_key_held (id, key_sealed, mode, listen_until_epoch, hold_until_epoch, since_epoch) VALUES (1, x'01', 1, 5, 9, 1);
             INSERT INTO mailbox_duty (owner, key_sealed, slot, accepted_ms, last_owner_seen_ms, state) VALUES (zeroblob(32), x'01', 0, 0, 0, 1);
             INSERT INTO joining (inviter_account, link_sealed, reply_tag, state, created_ms, setup_secret_sealed) VALUES (zeroblob(32), x'01', zeroblob(8), 1, 0, x'01');
             INSERT INTO outgoing_request (inviter_id, link_sealed, work_level, last_sent_ms) VALUES (zeroblob(32), x'01', 0, 0);
             INSERT INTO conversation (conv_id, kind) VALUES (zeroblob(16), 1);
             INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state) VALUES (zeroblob(16), zeroblob(8), zeroblob(32), zeroblob(16), 1, 1, 1, x'6869', 1);",
        )
        .unwrap();
    let invite: i64 = count(&a, "SELECT max(invite_id) FROM invite");
    a.store.conn().execute("INSERT INTO request (request_id, invite_id, requester_id, dik_hash, lane, work_level, arrival_ms, size, display_name, name_skeleton, body_sealed) VALUES (zeroblob(16), ?1, zeroblob(32), zeroblob(16), 1, 0, 0, 0, 'x', 'x', x'01')", [invite]).unwrap();
    for (kind, owner) in [(BucketKind::Mailbox, &[1u8; 32][..]), (BucketKind::Carried, &b""[..])] {
        let bucket = a.store.relay().ensure_bucket(kind, owner, 10_000).unwrap();
        a.store.relay().put(bucket, &[1; 16], 0, 1, 2, &[9; 50], PutPolicy::Reject).unwrap();
    }
    let sealed: Vec<(String, String)> = {
        let mut st = a.store.conn().prepare("SELECT m.name, c.name FROM sqlite_master m JOIN pragma_table_info(m.name) c WHERE m.type = 'table' AND c.name LIKE '%_sealed' ORDER BY 1, 2").unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().flatten().collect()
    };
    let full = |a: &Node| -> Vec<String> { sealed.iter().filter(|(t, c)| count(a, &format!("SELECT count(*) FROM {t} WHERE length({c}) > 0")) > 0).map(|(t, c)| format!("{t}.{c}")).collect() };
    assert!(sealed.len() >= 23 && full(&a).len() == sealed.len(), "the test fills every sealed column: {:?} of {sealed:?}", full(&a));

    leaves(&mut a, T0 + 5);
    a.store.erase_vault().unwrap();
    leave::delete_rows(&mut a.store, T0 + 10).unwrap();
    assert_eq!(full(&a), Vec::<String>::new(), "a sealed value is left");
    let tables: Vec<String> = {
        let mut st = a.store.conn().prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'").unwrap();
        st.query_map([], |r| r.get(0)).unwrap().flatten().collect()
    };
    for t in tables.iter().filter(|t| !KEPT.contains(&t.as_str()) && !KEPT_FORWARD.contains(&t.as_str())) {
        assert_eq!(count(&a, &format!("SELECT count(*) FROM {t}")), 0, "{t}");
    }
    assert_eq!((count(&a, "SELECT count(*) FROM message"), count(&a, "SELECT count(*) FROM contact")), (1, 1), "the spec deletes neither");
    assert_eq!(a.store.relay().totals().unwrap().0, 0);
    let wal = std::fs::metadata(a.store.dir().join("hushpeer.db-wal")).map(|m| m.len()).unwrap_or(0);
    assert_eq!(wal, 0, "the WAL is truncated");
    assert!(!hash(&me).is_empty() && matches!(Store::open(a.store.dir(), &mut a.vault, &mut NoAuth), Err(StoreError::Left)));
    // a second run (a stop came before the end) is harmless
    leave::delete_rows(&mut a.store, T0 + 20).unwrap();
}

/// A remaining device takes the leaver's manifest with what a revoker owes, in one transaction: the
/// manifest marked for publishing, a rotation due at once inside the batch window, the leaver's
/// single-use link revoked and the others kept, its rows gone, and the receipt in the outbox.
#[test]
fn a_remaining_device_takes_over_the_revocation() {
    let e = entry(1);
    let mut n = node_with("lv-take", 67, &[e.clone(), entry(2)]);
    let own = n.account.account_id;
    let (mine, _) = account::create_invite(&mut n.store, &n.account, InviteKind::SingleUse, InviteOptions::default(), T0, &mut n.rng).unwrap();
    let (es, _) = account::create_invite(&mut n.store, &n.account, InviteKind::SingleUse, InviteOptions::default(), T0, &mut n.rng).unwrap();
    let (reusable, _) = account::create_invite(&mut n.store, &n.account, InviteKind::Reusable, InviteOptions::default(), T0, &mut n.rng).unwrap();
    n.store.conn().execute("UPDATE invite SET creator_device_id = ?1 WHERE invite_id IN (?2, ?3)", params![&e.device_id[..], es, reusable]).unwrap();
    n.store.conn().execute("INSERT INTO mailbox_own (slot, account_id, key_sealed, state, asked_ms) VALUES (0, zeroblob(32), x'01', 2, 5)", []).unwrap();
    n.store
        .conn()
        .execute("INSERT INTO session (session_id, setup_id, peer_account_id, peer_device_id, status, state_version, state_sealed, updated_ms) VALUES (zeroblob(16), zeroblob(16), ?1, ?2, 2, 1, x'01', 0)", params![&own[..], &e.device_id[..]])
        .unwrap();
    n.store.conn().execute("INSERT INTO outbox (envelope, to_account, to_device, created_ms) VALUES (zeroblob(408), ?1, ?2, 1)", params![&own[..], &e.device_id[..]]).unwrap();
    let now = T0 + 60_000;
    n.store.conn().execute("UPDATE rotation_state SET last_rotation_ms = ?1", [now as i64 - 1000]).unwrap();
    let (m, _) = without(&mut n, &e.device_id, now);
    assert!(leave::is_leave(&m, &e.device_id) && !leave::is_leave(&m, &entry(2).device_id) && !leave::is_leave(&m[..50], &e.device_id));
    assert!(leave::take(&mut n.store, &n.account, &m, &entry(2).device_id, &receipt(), now, &mut n.rng).is_err(), "not that device's leave");

    let (d, _) = leave::take(&mut n.store, &n.account, &m, &e.device_id, &receipt(), now, &mut n.rng).unwrap();
    assert_eq!(d, ManifestDecision::Store { removed: vec![e.device_id] });
    let (stored, bytes) = account::load_manifest(&n.store, &own).unwrap().unwrap();
    assert_eq!(bytes, m);
    assert_eq!(account::unpublished_manifest(&mut n.store, &n.account).unwrap().map(|x| x.0), Some(stored.version));
    assert_eq!(count(&n, "SELECT count(*) FROM session"), 0);
    let state = |id: i64| count(&n, &format!("SELECT state FROM invite WHERE invite_id = {id}"));
    assert_eq!((state(mine), state(es), state(reusable)), (1, 4, 1));
    assert_eq!(count(&n, &format!("SELECT count(*) FROM invite_prekey WHERE invite_id = {es}")), 0);
    // the one row left is the receipt, and its ack secret opens
    type Row = (Vec<u8>, Option<Vec<u8>>, Vec<u8>, Vec<u8>);
    let rows: Vec<Row> = {
        let mut st = n.store.conn().prepare("SELECT envelope, to_device, tag0, ack_secret_sealed FROM outbox").unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().flatten().collect()
    };
    let r = receipt();
    assert_eq!(rows.len(), 1);
    assert_eq!((&rows[0].0[..], &rows[0].1, &rows[0].2[..]), (&r.envelope[..], &None, &r.tag[..]));
    assert_eq!(n.store.sealer().open("outbox", "ack_secret_sealed", &hash(&r.envelope)[..16], &rows[0].3).unwrap().expose_secret(), &r.ack_secret[..]);
    // the rotation runs at once, although one ran a second ago, and names the new manifest
    let rot = account::rotation_tick(&mut n.store, &n.account, now, &mut n.rng).unwrap().expect("due at once");
    assert_eq!((rot.aks.manifest_version, rot.mailbox_asks.len()), (stored.version, 1));
    assert!(account::rotation_tick(&mut n.store, &n.account, now + 1, &mut n.rng).unwrap().is_none(), "once");
}

/// A second copy of the leave, or a manifest that is older, takes nothing over again and sends no
/// receipt.
#[test]
fn a_leave_already_stored_is_not_taken_over_twice() {
    let e = entry(1);
    let mut n = node_with("lv-twice", 68, std::slice::from_ref(&e));
    let (m, _) = without(&mut n, &e.device_id, T0 + 5);
    account::accept_manifest(&mut n.store, &m, Some(&n.account.account_id), T0 + 5).unwrap();
    let (d, _) = leave::take(&mut n.store, &n.account, &m, &e.device_id, &receipt(), T0 + 6, &mut n.rng).unwrap();
    assert_eq!(d, ManifestDecision::Duplicate);
    assert_eq!(count(&n, "SELECT (SELECT count(*) FROM outbox) + (SELECT count(*) FROM manifest_publish_pending)"), 0);
}
