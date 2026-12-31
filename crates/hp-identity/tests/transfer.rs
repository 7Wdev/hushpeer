//! The account state moved to a new device (M5a §2.5): E's export, the stream's own checks, and
//! N's new store.

mod common;

use common::*;
use hp_crypto::test_rng::TestRng;
use hp_identity::account::{self, InviteOptions};
use hp_identity::devstate::{Read, StateReader, StateWriter};
use hp_identity::keys::DeviceKeys;
use hp_identity::manifest::build_manifest;
use hp_identity::prekey::create_spk;
use hp_identity::transfer::export_state;
use hp_identity::{Account, IdentityError};
use hp_platform::{InMemoryVault, NoAuth};
use hp_store::sql::params;
use hp_wire::devrecord::StateItem;
use hp_wire::InviteKind;

fn count(store: &hp_store::Store, sql: &str) -> i64 {
    store.conn().query_row(sql, [], |r| r.get(0)).unwrap()
}

/// N's device keys: the same seed gives the same keys, so a test can build them twice.
fn n_keys(seed: u64) -> DeviceKeys {
    DeviceKeys::generate(&mut TestRng::seeded(seed), &[])
}

/// E with one contact, one block, two invites, a mailbox, settings and a device label, and the
/// manifest that adds N.
fn setup(name: &str, seed: u64, n_seed: u64) -> (Node, Vec<u8>, Vec<u8>, hp_crypto::SecretBytes<32>) {
    let mut e = Node::new(name, seed);
    let keys = e.account.aik(&e.store, &mut e.vault, &mut NoAuth).unwrap();
    let b = Node::new(&format!("{name}-b"), seed + 1);
    let c = Node::new(&format!("{name}-c"), seed + 2);
    let set_b = account::own_aks(&b.store, &b.account).unwrap();
    account::add_contact(&mut e.store, &b.account.account_id, "Bea", &set_b, T0, &mut e.rng).unwrap();
    hp_identity::syncstore::block_with_op(&mut e.store, None, &e.account, &c.account.account_id, 1, T0, &mut e.rng).unwrap();
    account::create_invite(&mut e.store, &e.account, InviteKind::SingleUse, InviteOptions::default(), T0, &mut e.rng).unwrap();
    let opts = InviteOptions { label: Some("club"), access_word: Some("otter"), expiry_min: 0 };
    account::create_invite(&mut e.store, &e.account, InviteKind::Reusable, opts, T0, &mut e.rng).unwrap();
    let sealed = e.store.sealer().seal(&mut e.rng, "mailbox_own", "key_sealed", &[0u8], &[7u8; 32]).unwrap();
    e.store
        .conn()
        .execute("INSERT INTO mailbox_own (slot, account_id, key_sealed, state, asked_ms) VALUES (0, ?1, ?2, 2, 5)", params![&b.account.account_id[..], sealed])
        .unwrap();
    e.store.conn().execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('read_receipts', x'00')", []).unwrap();
    e.store.conn().execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('disappear_default', x'00000e10')", []).unwrap();

    let n = n_keys(n_seed);
    let (spk_record, spk_seed) = create_spk(&n.dsk, n.device_id, 1, T0 / 1000, &mut e.rng).unwrap();
    let (cur, _) = account::load_manifest(&e.store, &e.account.account_id).unwrap().unwrap();
    let devs = vec![e.account.device_entry(1), Account { account_id: e.account.account_id, aik_pub: keys.aik_pub.clone(), device: n, display_name: String::new() }.device_entry(2)];
    let manifest = build_manifest(&keys.aik, devs, vec![], cur.version, 1, &mut e.rng).unwrap();
    (e, manifest, spk_record, spk_seed)
}

/// The items after the stream's own encoding and checks, as N reads them.
fn through_stream(items: &[StateItem]) -> Vec<StateItem> {
    let mut w = StateWriter::new();
    let mut recs: Vec<_> = items.iter().map(|i| w.push(i).unwrap()).collect();
    recs.extend(w.finish().unwrap());
    let mut r = StateReader::new();
    let mut out = Vec::new();
    for rec in &recs {
        if let Read::Item(i) = r.push(rec).unwrap() {
            out.push(*i);
        }
    }
    assert!(r.done());
    out
}

#[test]
fn a_new_device_gets_the_whole_account_and_nothing_it_must_not() {
    let (mut e, manifest, spk_record, spk_seed) = setup("tf-a", 60, 61);
    let root = e.account.root_seed(&e.store, &mut e.vault, &mut NoAuth).unwrap();
    let items = through_stream(&export_state(&e.store, &e.account, &root, &manifest, &spk_record).unwrap());
    // both invites go out; N keeps the reusable one only
    assert_eq!(items.iter().filter(|i| matches!(i, StateItem::Invite(_))).count(), 2);

    let mut rng = TestRng::seeded(62);
    let dir = tmpdir("tf-a-n");
    let mut vault = InMemoryVault::new(&mut rng);
    let (n_store, n_acc) = Account::create_from_link(&dir, &mut vault, &mut NoAuth, &mut rng, T0, n_keys(61), &spk_record, &spk_seed, items).unwrap();

    assert_eq!(n_acc.account_id, e.account.account_id);
    assert_eq!(n_acc.display_name, e.account.display_name);
    let loaded = Account::load(&n_store).unwrap();
    assert_eq!(loaded.device.device_id, n_keys(61).device_id);
    assert_eq!(n_acc.root_seed(&n_store, &mut vault, &mut NoAuth).unwrap().expose_secret(), root.expose_secret());
    let (m, bytes) = account::load_manifest(&n_store, &n_acc.account_id).unwrap().unwrap();
    assert_eq!(bytes, manifest);
    assert_eq!(m.devices.len(), 2);
    // own sets are E's, beacon seed included
    assert_eq!(account::own_aks_full(&n_store, &n_acc).unwrap().encode().unwrap(), account::own_aks_full(&e.store, &e.account).unwrap().encode().unwrap());
    // E's prekey record is there for sessions to E; N's own prekey is in own_spk
    assert_eq!(count(&n_store, "SELECT COUNT(*) FROM prekey WHERE account_id = (SELECT account_id FROM account)"), 1);
    assert_eq!(count(&n_store, "SELECT COUNT(*) FROM own_spk"), 1);
    assert_eq!(count(&n_store, "SELECT COUNT(*) FROM contact"), 1);
    assert_eq!(count(&n_store, "SELECT COUNT(*) FROM address_key_set WHERE account_id <> (SELECT account_id FROM account)"), 1);
    assert_eq!(count(&n_store, "SELECT COUNT(*) FROM blocklist"), 1);
    // the block came as its op, whole: with the secret by which its end is told
    let blocks = |s: &hp_store::Store, a: &Account| hp_identity::backup::contents_v2(s, a, 1, [1; 16], T0).unwrap().blocks.iter().map(|b| (b.id, b.account_id, b.secret.expose_secret().to_vec())).collect::<Vec<_>>();
    let (on_n, on_e) = (blocks(&n_store, &n_acc), blocks(&e.store, &e.account));
    assert!(on_n.len() == 1 && on_n == on_e);
    assert_eq!(count(&n_store, "SELECT COUNT(*) FROM invite WHERE kind = 2 AND state = 1 AND length(bundle_sealed) > 0"), 1);
    // the single-use link is there to show and revoke, with E as its maker, but N holds no
    // prekey or bundle for it and never answers it (§4.2)
    let e_dev: String = e.account.device.device_id.iter().map(|x| format!("{x:02x}")).collect();
    assert_eq!(count(&n_store, &format!("SELECT COUNT(*) FROM invite WHERE kind = 1 AND state = 1 AND creator_device_id = x'{e_dev}' AND length(bundle_sealed) = 0")), 1);
    assert_eq!(count(&n_store, "SELECT COUNT(*) FROM invite_prekey WHERE invite_id IN (SELECT invite_id FROM invite WHERE kind = 1)"), 0);
    assert_eq!(count(&n_store, "SELECT COUNT(*) FROM invite WHERE kind = 2 AND creator_device_id IS NOT NULL"), 1);
    assert_eq!(count(&n_store, "SELECT COUNT(*) FROM flood_state"), 1);
    assert_eq!(count(&n_store, "SELECT COUNT(*) FROM mailbox_own WHERE slot = 0 AND state = 2"), 1);
    assert_eq!(count(&n_store, "SELECT COUNT(*) FROM settings WHERE key = 'disappear_default' AND value = x'00000e10'"), 1);
    assert_eq!(count(&n_store, "SELECT COUNT(*) FROM settings WHERE key = 'read_receipts' AND value = x'00'"), 1);
    // never moved
    for t in ["session", "skipped_key", "outbox"] {
        assert_eq!(count(&n_store, &format!("SELECT COUNT(*) FROM {t}")), 0, "{t}");
    }
    // the mailbox key opens on N
    let k: Vec<u8> = n_store.conn().query_row("SELECT key_sealed FROM mailbox_own WHERE slot = 0", [], |r| r.get(0)).unwrap();
    assert_eq!(n_store.sealer().open_array::<32>("mailbox_own", "key_sealed", &[0], &k).unwrap().expose_secret(), &[7u8; 32]);
    drop(n_store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_wrong_root_or_a_device_not_in_the_manifest_leaves_no_store() {
    let (mut e, manifest, spk_record, spk_seed) = setup("tf-b", 70, 71);
    let root = e.account.root_seed(&e.store, &mut e.vault, &mut NoAuth).unwrap();
    let items = || export_state(&e.store, &e.account, &root, &manifest, &spk_record).unwrap();
    let mut rng = TestRng::seeded(72);
    let dir = tmpdir("tf-b-n");
    let mut vault = InMemoryVault::new(&mut rng);

    // another account's root seed
    let mut wrong = items();
    wrong[0] = StateItem::RootSeed(hp_wire::SecretKey32::from_bytes([9; 32]));
    let r = Account::create_from_link(&dir, &mut vault, &mut NoAuth, &mut rng, T0, n_keys(71), &spk_record, &spk_seed, wrong);
    assert!(matches!(r, Err(IdentityError::WrongAccountId)), "{:?}", r.err());
    assert!(!dir.exists());

    // a device the manifest doesn't list
    let r = Account::create_from_link(&dir, &mut vault, &mut NoAuth, &mut rng, T0, n_keys(79), &spk_record, &spk_seed, items());
    assert!(matches!(r, Err(IdentityError::InvalidInput(_))));
    assert!(!dir.exists());

    // the stream must open with the root seed
    let r = Account::create_from_link(&dir, &mut vault, &mut NoAuth, &mut rng, T0, n_keys(71), &spk_record, &spk_seed, items().into_iter().skip(1).collect());
    assert!(matches!(r, Err(IdentityError::InvalidInput(_))));
    assert!(!dir.exists());
}

/// `LinkedBy` (kind 23; orch, issue #1, 7925413089): E names its own device right after
/// `OwnManifest`; N takes the device that linked it from the stream. Missing, twice, in another
/// place, zero, N's own id or an id the manifest does not list: refused as `BadRecord`, with
/// nothing left on disk.
#[test]
fn linked_by_is_checked_and_a_refusal_leaves_no_store() {
    let (mut e, manifest, spk_record, spk_seed) = setup("tf-lb", 75, 76);
    let root = e.account.root_seed(&e.store, &mut e.vault, &mut NoAuth).unwrap();
    let items = || export_state(&e.store, &e.account, &root, &manifest, &spk_record).unwrap();
    let e_id = e.account.device.device_id;
    assert!(matches!(items()[2], StateItem::LinkedBy(d) if d == e_id), "E names itself right after the manifest");
    assert_eq!(items().iter().filter(|i| matches!(i, StateItem::LinkedBy(_))).count(), 1);
    let mut rng = TestRng::seeded(77);
    let dir = tmpdir("tf-lb-n");
    let mut vault = InMemoryVault::new(&mut rng);
    let mut cases: Vec<(&str, Vec<StateItem>)> = Vec::new();
    let mut v = items();
    v.remove(2);
    cases.push(("missing", v));
    let mut v = items();
    v.insert(3, StateItem::LinkedBy(e_id));
    cases.push(("twice", v));
    let mut v = items();
    let lb = v.remove(2);
    v.insert(3, lb);
    cases.push(("after an own prekey", v));
    let mut v = items();
    let lb = v.remove(2);
    v.push(lb);
    cases.push(("at the end", v));
    for (name, d) in [("zero", [0; 16]), ("N's own id", n_keys(76).device_id), ("not in the manifest", [0x42; 16])] {
        let mut v = items();
        v[2] = StateItem::LinkedBy(d);
        cases.push((name, v));
    }
    for (name, v) in cases {
        let r = Account::create_from_link(&dir, &mut vault, &mut NoAuth, &mut rng, T0, n_keys(76), &spk_record, &spk_seed, v);
        assert!(matches!(r, Err(IdentityError::LinkAborted(hp_wire::devlink::AbortReason::BadRecord))), "{name}: {:?}", r.err());
        assert!(!dir.exists(), "{name}: nothing on disk");
    }
    // the good stream makes the store
    let (n_store, _) = Account::create_from_link(&dir, &mut vault, &mut NoAuth, &mut rng, T0, n_keys(76), &spk_record, &spk_seed, items()).unwrap();
    drop(n_store);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The stream cut right after `LinkedBy` (E stops, or the link breaks): N's reader never reaches
/// `End`, the items it has make no store, and E, which never got `Stored`, stores and publishes
/// nothing.
#[test]
fn a_stream_cut_right_after_linked_by_leaves_nothing() {
    let (mut e, manifest, spk_record, spk_seed) = setup("tf-cut", 80, 81);
    let root = e.account.root_seed(&e.store, &mut e.vault, &mut NoAuth).unwrap();
    let own = e.account.account_id;
    let before = account::load_manifest(&e.store, &own).unwrap().unwrap().0.version;
    let items = export_state(&e.store, &e.account, &root, &manifest, &spk_record).unwrap();
    let mut w = StateWriter::new();
    let recs: Vec<_> = items.iter().take(3).map(|i| w.push(i).unwrap()).collect();
    assert_eq!(recs[2].kind, hp_wire::devlink::state_kind::LINKED_BY);
    let mut r = StateReader::new();
    let mut got = Vec::new();
    for rec in &recs {
        if let Read::Item(i) = r.push(rec).unwrap() {
            got.push(*i);
        }
    }
    assert!(!r.done(), "no End");
    let mut rng = TestRng::seeded(82);
    let dir = tmpdir("tf-cut-n");
    let mut vault = InMemoryVault::new(&mut rng);
    let res = Account::create_from_link(&dir, &mut vault, &mut NoAuth, &mut rng, T0, n_keys(81), &spk_record, &spk_seed, got);
    assert!(res.is_err(), "the cut stream makes no store");
    assert!(!dir.exists(), "nothing on N");
    assert_eq!(account::load_manifest(&e.store, &own).unwrap().unwrap().0.version, before, "E stores no new manifest");
    assert!(account::unpublished_manifest(&mut e.store, &e.account).unwrap().is_none(), "E publishes nothing");
}

/// M5a §2.5 step 4: `create_from_link_pending` commits the new store in its temporary directory
/// and does not rename it; finalizing puts it in place with everything, and abandoning leaves
/// nothing behind.
#[test]
fn the_new_store_is_renamed_only_when_told_and_abandoning_leaves_nothing() {
    let (mut e, manifest, spk_record, spk_seed) = setup("tf-p", 90, 91);
    let root = e.account.root_seed(&e.store, &mut e.vault, &mut NoAuth).unwrap();
    let items = || through_stream(&export_state(&e.store, &e.account, &root, &manifest, &spk_record).unwrap());
    let mut rng = TestRng::seeded(92);
    let mut vault = InMemoryVault::new(&mut rng);
    // abandon: no directory, no temporary one
    let dir = tmpdir("tf-p-a");
    let (pending, _) = Account::create_from_link_pending(&dir, &mut vault, &mut NoAuth, &mut rng, T0, n_keys(91), &spk_record, &spk_seed, items()).unwrap();
    assert!(!dir.exists(), "not renamed before it is told");
    pending.abandon().unwrap();
    assert!(!dir.exists());
    let parent = dir.parent().unwrap();
    let name = dir.file_name().unwrap().to_str().unwrap().to_string();
    let temps = std::fs::read_dir(parent).unwrap().flatten().filter(|x| x.file_name().to_str().is_some_and(|n| n.starts_with(&format!("{name}.creating-")))).count();
    assert_eq!(temps, 0);
    // finalize: the account is there, as create_from_link makes it
    let dir = tmpdir("tf-p-f");
    let (pending, acc) = Account::create_from_link_pending(&dir, &mut vault, &mut NoAuth, &mut rng, T0, n_keys(91), &spk_record, &spk_seed, items()).unwrap();
    assert!(!dir.exists());
    let store = pending.finalize().unwrap();
    assert!(dir.exists());
    assert_eq!(Account::load(&store).unwrap().account_id, acc.account_id);
    assert_eq!(count(&store, "SELECT COUNT(*) FROM contact"), 1);
}

/// M5a §2.5 step 6: `link_setup_pending` is written with the new device's account. A device that
/// stops before the rename leaves no store, so the mark goes with it: an account made there later
/// has no set-ups to make. Once renamed, the store has the mark.
#[test]
fn the_set_up_mark_comes_and_goes_with_the_new_store() {
    let (mut e, manifest, spk_record, spk_seed) = setup("tf-m", 95, 96);
    let root = e.account.root_seed(&e.store, &mut e.vault, &mut NoAuth).unwrap();
    let items = || through_stream(&export_state(&e.store, &e.account, &root, &manifest, &spk_record).unwrap());
    let mut rng = TestRng::seeded(97);
    let mut vault = InMemoryVault::new(&mut rng);
    let dir = tmpdir("tf-m-n");
    let (pending, _) = Account::create_from_link_pending(&dir, &mut vault, &mut NoAuth, &mut rng, T0, n_keys(96), &spk_record, &spk_seed, items()).unwrap();
    // the stop: neither renamed nor abandoned. The next start without an account cleans up
    drop(pending);
    assert!(!dir.exists(), "no store");
    hp_store::Store::remove_leftovers_at(&dir).unwrap();
    let (store, _) = Account::create(&dir, &mut vault, &mut NoAuth, &mut rng, T0, "Alice").unwrap();
    assert!(!account::link_setup_pending(&store).unwrap(), "a new account was not linked");
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);

    let (pending, _) = Account::create_from_link_pending(&dir, &mut vault, &mut NoAuth, &mut rng, T0, n_keys(96), &spk_record, &spk_seed, items()).unwrap();
    let store = pending.finalize().unwrap();
    assert!(account::link_setup_pending(&store).unwrap());
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}
