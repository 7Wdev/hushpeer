//! What the account beacon keeps in the store (M5a §3.6, §6.3).

mod common;

use common::{Node, T0};
use hp_crypto::test_rng::TestRng;
use hp_identity::account;
use hp_identity::beacon::{check_object, seal_object};
use hp_identity::beacon_store::*;
use hp_identity::keys::DeviceKeys;
use hp_identity::manifest::build_manifest;
use hp_identity::prekey::create_spk;
use hp_platform::NoAuth;
use hp_wire::backup::AccountBackupV2;
use hp_wire::beacon::ManifestObject;
use hp_wire::consts::RESTORE_BEACON_HOLD;
use hp_wire::{DeviceEntry, Manifest, PrekeyRecord};

struct Other {
    entry: DeviceEntry,
    record: Vec<u8>,
}

fn other(seed: u64) -> Other {
    let mut r = TestRng::seeded(seed + 100);
    let d = DeviceKeys::generate(&mut r, &[]);
    let (record, _) = create_spk(&d.dsk, d.device_id, 1, T0 / 1000, &mut r).unwrap();
    Other { entry: DeviceEntry { device_id: d.device_id, dsk_pub: Box::new(*d.dsk.verifying_key().as_bytes()), dik_pub: Box::new(*d.dik.public_key().as_bytes()), added_at: 1 }, record }
}

/// A manifest of `n`'s account after version `prev`, with `devices` beside its own (if `me`).
fn manifest(n: &mut Node, prev: u64, me: bool, devices: &[&Other]) -> Vec<u8> {
    let keys = n.account.aik(&n.store, &mut n.vault, &mut NoAuth).unwrap();
    let mut devs = if me { vec![n.account.device_entry(1)] } else { Vec::new() };
    devs.extend(devices.iter().map(|o| o.entry.clone()));
    build_manifest(&keys.aik, devs, vec![], prev, 1, &mut n.rng).unwrap()
}

fn own_version(n: &Node) -> u64 {
    account::load_manifest(&n.store, &n.account.account_id).unwrap().unwrap().0.version
}

fn accept(n: &mut Node, m: &[u8]) {
    let id = n.account.account_id;
    account::accept_manifest(&mut n.store, m, Some(&id), T0).unwrap();
}

/// The object stays the same over any number of publications and starts, and is another one, under
/// another key, when the manifest or a record in it is. It waits for a new device's record.
#[test]
fn the_own_object_is_made_again_only_when_what_it_holds_changes() {
    let mut n = Node::new("bs-own", 70);
    let mut rng = TestRng::seeded(1);
    let me = n.account.account_id;
    let a = own_object(&mut n.store, &n.account, &mut rng).unwrap().unwrap();
    let b = own_object(&mut n.store, &n.account, &mut rng).unwrap().unwrap();
    assert!(same_object(&a.sealed.object, &b.sealed.object));
    assert_eq!(a.sealed.object.object_key.expose_secret(), b.sealed.object.object_key.expose_secret());
    assert_eq!(a.sealed.sealed.encode().unwrap(), b.sealed.sealed.encode().unwrap());
    assert_eq!((a.sealed.object.piece_count, a.manifest_version), (b.sealed.object.piece_count, b.manifest_version));
    let got = check_object(&b.sealed.sealed.encode().unwrap(), &b.sealed.object, &me, None, T0 / 1000).unwrap();
    assert_eq!(got.prekeys.len(), 1);

    let o = other(1);
    let v = own_version(&n);
    let m = manifest(&mut n, v, true, &[&o]);
    accept(&mut n, &m);
    assert!(own_object(&mut n.store, &n.account, &mut rng).unwrap().is_none(), "the new device's record is not here");
    account::accept_prekey(&mut n.store, &me, &o.record, T0).unwrap();
    let c = own_object(&mut n.store, &n.account, &mut rng).unwrap().unwrap();
    assert!(!same_object(&a.sealed.object, &c.sealed.object));
    assert_ne!(a.sealed.object.object_key.expose_secret(), c.sealed.object.object_key.expose_secret());
    assert_eq!(c.manifest_version, own_version(&n));
    let got = check_object(&c.sealed.sealed.encode().unwrap(), &c.sealed.object, &me, None, T0 / 1000).unwrap();
    assert_eq!(got.prekeys.len(), 2);
    // a row nobody can read is no reason to publish nothing
    n.store.conn().execute("UPDATE beacon_object SET key_sealed = x'00'", []).unwrap();
    assert!(own_object(&mut n.store, &n.account, &mut rng).unwrap().is_some());
}

/// Two own devices end with one object: the one with the lower hash. One of other contents never
/// takes its place.
#[test]
fn own_devices_agree_on_one_object() {
    let mut n = Node::new("bs-adopt", 71);
    let me = n.account.account_id;
    let mut rng = TestRng::seeded(2);
    let mine = own_object(&mut n.store, &n.account, &mut rng).unwrap().unwrap().sealed;
    let (m, _) = account::load_manifest(&n.store, &me).unwrap().unwrap();
    let rec = PrekeyRecord::decode(&account::own_prekey_record(&n.store).unwrap()).unwrap();
    let held = ManifestObject { manifest: m.clone(), prekeys: vec![rec.clone()] };
    let mut seen = [false; 2];
    let mut lowest = mine.object.object_hash;
    while seen != [true; 2] {
        let theirs = seal_object(&held, &me, &mut rng).unwrap();
        let checked = check_object(&theirs.sealed.encode().unwrap(), &theirs.object, &me, None, T0 / 1000).unwrap();
        let lower = theirs.object.object_hash < lowest;
        assert_eq!(adopt(&mut n.store, &n.account, &theirs.object, &theirs.sealed, &checked, &mut rng).unwrap(), lower);
        lowest = lowest.min(theirs.object.object_hash);
        seen[usize::from(lower)] = true;
        let now = own_object(&mut n.store, &n.account, &mut rng).unwrap().unwrap().sealed;
        assert_eq!(now.object.object_hash, lowest, "and that one is published from now on");
        assert_eq!(hp_crypto::hash(&now.sealed.encode().unwrap()), lowest);
    }
    // the object of a later manifest, that this device doesn't hold
    let o = other(2);
    let later = Manifest::decode(&manifest(&mut n, m.version, true, &[&o])).unwrap();
    let theirs = seal_object(&ManifestObject { manifest: later, prekeys: vec![rec, PrekeyRecord::decode(&o.record).unwrap()] }, &me, &mut rng).unwrap();
    let checked = check_object(&theirs.sealed.encode().unwrap(), &theirs.object, &me, None, T0 / 1000).unwrap();
    assert!(!adopt(&mut n.store, &n.account, &theirs.object, &theirs.sealed, &checked, &mut rng).unwrap());
}

fn backup(n: &mut Node, floor: u64, epoch: u64) -> AccountBackupV2 {
    AccountBackupV2 {
        seq: 9,
        seq_device: [4; 16],
        made_week: 2900,
        own_aks: hp_identity::aks::generate(5, 1, epoch, true, 0, &mut n.rng),
        contacts: vec![],
        blocks: vec![],
        mailboxes: vec![],
        invites: vec![],
        invite_prekeys: vec![],
        settings: vec![],
        manifest_floor: floor,
        left_out: 0,
        ops: vec![],
    }
}

/// After a restore the beacon stands under the blob's set too, for `RESTORE_BEACON_HOLD`; the next
/// rotation ends that, since it is there to make this account unfindable for somebody.
#[test]
fn a_restores_old_set_is_published_until_its_hold_ends_or_a_rotation() {
    let now = T0 + 5_000;
    let epoch = now / 86_400_000;
    for rotate in [false, true] {
        let mut n = Node::new(if rotate { "bs-old1" } else { "bs-old0" }, 72);
        assert_eq!(own_sets(&n.store, &n.account, epoch).unwrap().iter().map(|s| s.publish).collect::<Vec<_>>(), [true], "before any restore");
        let o = other(3);
        let v = own_version(&n);
        let b = backup(&mut n, v + 10, epoch - 30);
        let keys = n.account.aik(&n.store, &mut n.vault, &mut NoAuth).unwrap();
        account::restore_v2(&mut n.store, &n.account, &keys, &b, now, &mut n.rng).unwrap();
        let sets = own_sets(&n.store, &n.account, epoch).unwrap();
        assert_eq!(sets.iter().map(|s| (s.set.set.aks_version == 5, s.publish)).collect::<Vec<_>>(), [(false, true), (true, true)]);
        assert_eq!(sets[1].set.set.beacon_pub, b.own_aks.set.beacon_pub);
        assert_eq!(sets[1].set.beacon_seed.expose_secret(), b.own_aks.beacon_seed.expose_secret(), "it can be signed for");
        if rotate {
            let v = own_version(&n);
            let m = manifest(&mut n, v, true, &[&o]);
            accept(&mut n, &m);
            account::revoke_device(&mut n.store, &n.account, &keys, &o.entry.device_id, now + 1, &mut n.rng).unwrap();
            let sets = own_sets(&n.store, &n.account, epoch).unwrap();
            assert_eq!(sets.iter().map(|s| s.publish).collect::<Vec<_>>(), [true, false, false][..sets.len()], "read, not published");
            assert!(sets.len() >= 2);
            continue;
        }
        let last = (now + RESTORE_BEACON_HOLD.as_millis() as u64) / 86_400_000;
        assert_eq!(own_sets(&n.store, &n.account, last).unwrap().len(), 2);
        assert_eq!(own_sets(&n.store, &n.account, last + 1).unwrap().len(), 1);
    }
}

#[test]
fn a_contacts_read_is_kept_and_goes_with_the_contact() {
    let mut n = Node::new("bs-read", 73);
    let c = Node::new("bs-read-c", 74);
    let id = c.account.account_id;
    let set = account::own_aks(&c.store, &c.account).unwrap();
    account::add_contact(&mut n.store, &id, "c", &set, T0, &mut n.rng).unwrap();
    assert_eq!(read_state(&n.store, &id).unwrap(), ReadState::default());
    note_read(&mut n.store, &id, Some(&[7; 32]), 100).unwrap();
    note_read(&mut n.store, &id, None, 200).unwrap();
    assert_eq!(read_state(&n.store, &id).unwrap(), ReadState { read_ms: Some(200), object_hash: Some([7; 32]) }, "a read that brought nothing new forgets no object");
    n.store.conn().execute("DELETE FROM contact", []).unwrap();
    note_read(&mut n.store, &[8; 32], None, 300).unwrap();
    assert_eq!(read_state(&n.store, &id).unwrap(), ReadState::default());
}

/// §3.6: who hears of what, and once.
#[test]
fn an_own_manifest_from_elsewhere_is_told_once_unless_sync_brought_it() {
    let mut n = Node::new("bs-else", 75);
    let me = n.account.device.device_id;
    let (x, y) = (other(4), other(5));
    let (ix, iy) = (x.entry.device_id, y.entry.device_id);
    let v = own_version(&n);
    let make = |n: &mut Node, prev: u64, me: bool, d: &[&Other]| Manifest::decode(&manifest(n, prev, me, d)).unwrap();
    let held = make(&mut n, v, true, &[&x]);
    let at = held.version;
    let seen = make(&mut n, at, true, &[&x, &y]);
    assert_eq!(elsewhere(&held, &seen, &me), Some(Elsewhere { added: vec![iy], removed: vec![] }));
    // sync brought it meanwhile, or a later one that knows its devices
    assert_eq!(elsewhere(&seen, &seen, &me), None);
    assert_eq!(elsewhere(&make(&mut n, seen.version, true, &[&x, &y]), &seen, &me), None);
    // a later one of this device's own making that never heard of y
    let later = make(&mut n, seen.version, true, &[]);
    let mut both = vec![ix, iy];
    both.sort_unstable();
    let mut added = elsewhere(&later, &seen, &me).unwrap().added;
    added.sort_unstable();
    assert_eq!(added, both);
    // unless it is the one that revoked it
    let mut revoked = later.clone();
    revoked.revoked = vec![ix, iy];
    assert_eq!(elsewhere(&revoked, &seen, &me), None);
    // this device's own removal, elsewhere: it is told, also when its own manifest is later
    let gone = make(&mut n, at, false, &[&y]);
    assert_eq!(elsewhere(&held, &gone, &me), Some(Elsewhere { added: vec![iy], removed: vec![me, ix] }));
    // a new version of the same devices: told, with two empty lists
    let same = make(&mut n, at, true, &[&x]);
    assert_eq!(elsewhere(&held, &same, &me), Some(Elsewhere { added: vec![], removed: vec![] }));

    assert!(alert(&n.store).unwrap().is_none());
    assert!(note_alert(&mut n.store, &seen).unwrap());
    assert!(!note_alert(&mut n.store, &seen).unwrap(), "once");
    assert!(!note_alert(&mut n.store, &held).unwrap(), "and not for an older one");
    assert_eq!(alert(&n.store).unwrap().unwrap().version, seen.version);
}

/// A device that only the beacon showed can be revoked from the alert: this device's own list
/// stays as it is, above the version the other manifest had.
#[test]
fn a_device_from_an_alert_can_be_revoked() {
    let mut n = Node::new("bs-revoke", 76);
    let (x, y) = (other(6), other(7));
    let id = y.entry.device_id;
    let v = own_version(&n);
    let m = manifest(&mut n, v, true, &[&x]);
    accept(&mut n, &m);
    let v = own_version(&n);
    let seen = Manifest::decode(&manifest(&mut n, v + 1_000_000_000, true, &[&x, &y])).unwrap();
    assert!(account::revocation_base(&n.store, &n.account, &id).is_err(), "nobody was told of it");
    note_alert(&mut n.store, &seen).unwrap();
    let keys = n.account.aik(&n.store, &mut n.vault, &mut NoAuth).unwrap();
    account::revoke_device(&mut n.store, &n.account, &keys, &id, T0 + 1, &mut n.rng).unwrap();
    let (now, _) = account::load_manifest(&n.store, &n.account.account_id).unwrap().unwrap();
    assert!(now.version > seen.version);
    assert_eq!((now.devices.len(), now.revoked.clone()), (2, vec![id]));
    assert_eq!(elsewhere(&now, &seen, &n.account.device.device_id), None);
}
