//! A prekey record that comes before the manifest that lists its device waits for it (Stand-in's
//! bug report on the project issue, 7949612496; orch's ruling 7949644726 and 7949743550, Stand-in
//! 7949714111): it is kept sealed, unchecked, and checked with every check of M1a §5.4 in the
//! transaction that stores the manifest.

mod common;

use common::*;
use hp_crypto::test_rng::TestRng;
use hp_identity::account::{self, IdentityEvent};
use hp_identity::keys::DeviceKeys;
use hp_identity::manifest::build_manifest;
use hp_identity::prekey::{create_spk, PrekeyOutcome};
use hp_identity::syncstore::{self, OwnDevices};
use hp_identity::IdentityError;
use hp_platform::NoAuth;
use hp_store::Store;
use hp_wire::consts::{MANIFEST_MAX_DEVICES, SPK_ROTATION};
use hp_wire::sync::SyncBody;
use hp_wire::DeviceEntry;
use hp_store::sql::params;

/// Account A (the contact, with a second device N not yet in its manifest) seen by B.
struct World {
    a: Node,
    b: Node,
    nseed: u64,
    rng: TestRng,
    /// The version of the last manifest `next` built.
    built: u64,
}

fn world(name: &str, seed: u64) -> World {
    let a = Node::new(&format!("{name}-a"), seed);
    let b = Node::new(&format!("{name}-b"), seed + 1);
    World { a, b, nseed: seed + 2, rng: TestRng::seeded(seed + 3), built: 0 }
}

fn entry(k: &DeviceKeys) -> DeviceEntry {
    DeviceEntry { device_id: k.device_id, dsk_pub: Box::new(*k.dsk.verifying_key().as_bytes()), dik_pub: Box::new(*k.dik.public_key().as_bytes()), added_at: 2 }
}

impl World {
    /// A's new device N (the same keys on every call: DeviceKeys is not Clone).
    fn n(&self) -> DeviceKeys {
        DeviceKeys::generate(&mut TestRng::seeded(self.nseed), &[])
    }

    fn aid(&self) -> [u8; 32] {
        self.a.account.account_id
    }

    /// A's own first manifest (A alone).
    fn m1(&self) -> Vec<u8> {
        account::load_manifest(&self.a.store, &self.aid()).unwrap().unwrap().1
    }

    /// A's next manifest, with `devices` beside A's own and `revoked`.
    fn next(&mut self, devices: &[&DeviceKeys], revoked: Vec<[u8; 16]>) -> Vec<u8> {
        let keys = self.a.account.aik(&self.a.store, &mut self.a.vault, &mut NoAuth).unwrap();
        let mut devs = vec![self.a.account.device_entry(1)];
        devs.extend(devices.iter().map(|k| entry(k)));
        let (cur, _) = account::load_manifest(&self.a.store, &self.aid()).unwrap().unwrap();
        let m = build_manifest(&keys.aik, devs, revoked, cur.version.max(self.built), 1, &mut self.rng).unwrap();
        self.built = hp_wire::Manifest::decode(&m).unwrap().version;
        m
    }

    /// A record of device `k`, created at `created_s`.
    fn rec(&mut self, k: &DeviceKeys, spk_id: u32, created_s: u64) -> Vec<u8> {
        create_spk(&k.dsk, k.device_id, spk_id, created_s, &mut self.rng).unwrap().0
    }

    /// A's own device's record.
    fn a_rec(&mut self, spk_id: u32, created_s: u64) -> Vec<u8> {
        create_spk(&self.a.account.device.dsk, self.a.account.device.device_id, spk_id, created_s, &mut self.rng).unwrap().0
    }
}

fn stored(s: &Store, acc: &[u8; 32], dev: &[u8; 16]) -> Option<Vec<u8>> {
    s.conn().query_row("SELECT record FROM prekey WHERE account_id = ?1 AND device_id = ?2", params![&acc[..], &dev[..]], |r| r.get(0)).ok()
}

fn waiting(s: &Store, acc: &[u8; 32]) -> i64 {
    s.conn().query_row("SELECT count(*) FROM prekey_waiting WHERE account_id = ?1", [&acc[..]], |r| r.get(0)).unwrap()
}

fn late(ev: &Option<IdentityEvent>) -> Vec<[u8; 16]> {
    match ev {
        Some(IdentityEvent::PrekeysAcceptedLate { devices, .. }) => devices.clone(),
        _ => vec![],
    }
}

const S0: u64 = T0 / 1000;

#[test]
fn a_prekey_record_before_the_manifest_is_stored_once_the_manifest_comes() {
    let mut w = world("pkw-first", 10);
    let aid = w.aid();
    let dev = w.a.account.device.device_id;
    let r = w.a_rec(2, S0 + 5);
    assert_eq!(account::receive_prekey(&mut w.b.store, &aid, &r, T0 + 10, &mut w.rng).unwrap(), PrekeyOutcome::Waiting);
    assert_eq!(stored(&w.b.store, &aid, &dev), None, "nothing reads it before the check");
    assert_eq!(waiting(&w.b.store, &aid), 1);
    // the same record again, or an older one, waits as one row
    assert_eq!(account::receive_prekey(&mut w.b.store, &aid, &r, T0 + 11, &mut w.rng).unwrap(), PrekeyOutcome::Ignore);
    let old = w.a_rec(1, S0 + 1);
    assert_eq!(account::receive_prekey(&mut w.b.store, &aid, &old, T0 + 12, &mut w.rng).unwrap(), PrekeyOutcome::Ignore);
    let m1 = w.m1();
    let (_, ev) = account::accept_manifest(&mut w.b.store, &m1, Some(&aid), T0 + 20).unwrap();
    assert_eq!(late(&ev), vec![dev], "accepted late, and told");
    assert_eq!(stored(&w.b.store, &aid, &dev), Some(r));
    assert_eq!(waiting(&w.b.store, &aid), 0);
}

#[test]
fn a_new_devices_record_before_the_manifest_that_lists_it_is_stored_with_that_manifest() {
    let mut w = world("pkw-n", 20);
    let aid = w.aid();
    let m1 = w.m1();
    account::accept_manifest(&mut w.b.store, &m1, Some(&aid), T0).unwrap();
    let n = DeviceKeys::generate(&mut TestRng::seeded(22), &[]);
    let rn = w.rec(&n, 1, S0 + 5);
    assert_eq!(account::receive_prekey(&mut w.b.store, &aid, &rn, T0 + 10, &mut w.rng).unwrap(), PrekeyOutcome::Waiting);
    // a manifest that still does not list N leaves it waiting
    let (_, ev) = account::accept_manifest(&mut w.b.store, &m1, Some(&aid), T0 + 15).unwrap();
    assert!(late(&ev).is_empty());
    assert_eq!(waiting(&w.b.store, &aid), 1);
    let m2 = w.next(&[&n], vec![]);
    let (_, ev) = account::accept_manifest(&mut w.b.store, &m2, Some(&aid), T0 + 20).unwrap();
    assert_eq!(late(&ev), vec![n.device_id]);
    assert_eq!(stored(&w.b.store, &aid, &n.device_id), Some(rn));
    assert_eq!(waiting(&w.b.store, &aid), 0);

    // the same on an own device: E's own N record before E's own manifest that lists N
    let own = w.aid();
    let n2 = DeviceKeys::generate(&mut TestRng::seeded(23), &[]);
    let rn2 = w.rec(&n2, 1, S0 + 5);
    assert_eq!(account::receive_prekey(&mut w.a.store, &own, &rn2, T0 + 30, &mut w.rng).unwrap(), PrekeyOutcome::Waiting);
    let m3 = w.next(&[&n2], vec![]);
    let (_, ev) = account::accept_manifest(&mut w.a.store, &m3, Some(&own), T0 + 40).unwrap();
    assert_eq!(late(&ev), vec![n2.device_id]);
    assert_eq!(stored(&w.a.store, &own, &n2.device_id), Some(rn2));
}

/// Orch (7966065250, point 2): the manifest that confirms a provisional contact reports the
/// records it let in, as any contact's does; one that lets none in reports nothing.
#[test]
fn a_provisional_contacts_waiting_record_is_told_when_the_manifest_confirms_it() {
    for waits in [true, false] {
        let mut w = world(if waits { "pkw-prov" } else { "pkw-prov0" }, 25);
        let aid = w.aid();
        let dh = hp_crypto::hash(w.a.account.device.dik.public_key().as_bytes());
        w.b.store
            .conn()
            .execute(
                "INSERT INTO contact (account_id, display_name, name_skeleton, provisional, provisional_until_ms, claimed_device_id, claimed_dik_hash, added_ms) VALUES (?1, 'A', 'a', 1, ?2, ?3, ?4, 0)",
                params![&aid[..], (T0 + 86_400_000) as i64, &w.a.account.device.device_id[..], &dh[..16]],
            )
            .unwrap();
        let n = DeviceKeys::generate(&mut TestRng::seeded(27), &[]);
        if waits {
            let rn = w.rec(&n, 1, S0 + 5);
            assert_eq!(account::receive_prekey(&mut w.b.store, &aid, &rn, T0 + 10, &mut w.rng).unwrap(), PrekeyOutcome::Waiting);
        }
        let m = w.next(&[&n], vec![]);
        let r = account::confirm_provisional(&mut w.b.store, &aid, &m, T0 + 20).unwrap();
        let want = waits.then(|| IdentityEvent::PrekeysAcceptedLate { account_id: aid, devices: vec![n.device_id] });
        assert_eq!(r, Ok(want));
        assert_eq!(account::contact_state(&w.b.store, &aid).unwrap(), Some(false), "confirmed");
        assert_eq!(stored(&w.b.store, &aid, &n.device_id).is_some(), waits);
    }
}

#[test]
fn a_waiting_record_survives_a_stop() {
    let mut w = world("pkw-stop", 30);
    let aid = w.aid();
    let dev = w.a.account.device.device_id;
    let r = w.a_rec(2, S0 + 5);
    assert_eq!(account::receive_prekey(&mut w.b.store, &aid, &r, T0 + 10, &mut w.rng).unwrap(), PrekeyOutcome::Waiting);
    // the record is sealed: its bytes are not in the row
    let sealed: Vec<u8> = w.b.store.conn().query_row("SELECT record_sealed FROM prekey_waiting", [], |r| r.get(0)).unwrap();
    assert!(!sealed.windows(64).any(|x| r.windows(64).next() == Some(x)));
    let dir = w.b.dir.clone();
    w.b.store = Store::open(&dir, &mut w.b.vault, &mut NoAuth).unwrap();
    assert_eq!(waiting(&w.b.store, &aid), 1);
    let m1 = w.m1();
    let (_, ev) = account::accept_manifest(&mut w.b.store, &m1, Some(&aid), T0 + 20).unwrap();
    assert_eq!(late(&ev), vec![dev]);
    assert_eq!(stored(&w.b.store, &aid, &dev), Some(r));
}

#[test]
fn at_most_eight_devices_of_one_account_wait_and_a_ninth_pushes_nothing_out() {
    let mut w = world("pkw-cap", 40);
    let aid = w.aid();
    let keys: Vec<DeviceKeys> = (0..=u64::from(MANIFEST_MAX_DEVICES)).map(|i| DeviceKeys::generate(&mut TestRng::seeded(400 + i), &[])).collect();
    for (i, k) in keys.iter().take(usize::from(MANIFEST_MAX_DEVICES)).enumerate() {
        let r = w.rec(k, 1, S0 + i as u64);
        assert_eq!(account::receive_prekey(&mut w.b.store, &aid, &r, T0 + 10, &mut w.rng).unwrap(), PrekeyOutcome::Waiting, "{i}");
    }
    let ninth = w.rec(&keys[usize::from(MANIFEST_MAX_DEVICES)], 1, S0 + 100);
    assert!(matches!(account::receive_prekey(&mut w.b.store, &aid, &ninth, T0 + 10, &mut w.rng), Err(IdentityError::UnknownDevice)));
    assert_eq!(waiting(&w.b.store, &aid), i64::from(MANIFEST_MAX_DEVICES), "nothing pushed out");
    // a newer record of a device already waiting replaces its own row
    let newer = w.rec(&keys[0], 2, S0 + 50);
    assert_eq!(account::receive_prekey(&mut w.b.store, &aid, &newer, T0 + 10, &mut w.rng).unwrap(), PrekeyOutcome::Waiting);
    assert_eq!(waiting(&w.b.store, &aid), i64::from(MANIFEST_MAX_DEVICES));
    // another account has its own eight
    let c = Node::new("pkw-cap-c", 49);
    let cr = create_spk(&c.account.device.dsk, c.account.device.device_id, 1, S0, &mut w.rng).unwrap().0;
    assert_eq!(account::receive_prekey(&mut w.b.store, &c.account.account_id, &cr, T0 + 10, &mut w.rng).unwrap(), PrekeyOutcome::Waiting);
    // the manifest that lists the first device takes its newest record; the rest still wait
    let m2 = w.next(&[&keys[0]], vec![]);
    let (_, ev) = account::accept_manifest(&mut w.b.store, &m2, Some(&aid), T0 + 20).unwrap();
    assert_eq!(late(&ev), vec![keys[0].device_id]);
    assert_eq!(stored(&w.b.store, &aid, &keys[0].device_id), Some(newer));
    assert_eq!(waiting(&w.b.store, &aid), i64::from(MANIFEST_MAX_DEVICES) - 1);
}

#[test]
fn a_forged_waiting_record_is_refused_when_the_manifest_comes_and_a_good_one_after_it_is_taken() {
    let mut w = world("pkw-forged", 50);
    let aid = w.aid();
    let n = w.n();
    // signed by a key that is not N's
    let other = DeviceKeys::generate(&mut TestRng::seeded(51), &[]);
    let forged = create_spk(&other.dsk, n.device_id, 7, S0 + 9, &mut w.rng).unwrap().0;
    assert_eq!(account::receive_prekey(&mut w.b.store, &aid, &forged, T0 + 10, &mut w.rng).unwrap(), PrekeyOutcome::Waiting);
    let m1 = w.m1();
    account::accept_manifest(&mut w.b.store, &m1, Some(&aid), T0 + 15).unwrap();
    assert_eq!(waiting(&w.b.store, &aid), 1, "N is not listed yet: still unchecked");
    let m2 = w.next(&[&n], vec![]);
    let (_, ev) = account::accept_manifest(&mut w.b.store, &m2, Some(&aid), T0 + 20).unwrap();
    assert!(late(&ev).is_empty(), "the forged record is not accepted");
    assert_eq!(stored(&w.b.store, &aid, &n.device_id), None);
    assert_eq!(waiting(&w.b.store, &aid), 0, "and deleted");
    let good = w.rec(&n, 1, S0 + 5);
    assert_eq!(account::receive_prekey(&mut w.b.store, &aid, &good, T0 + 30, &mut w.rng).unwrap(), PrekeyOutcome::Store, "an older created_at than the forged one");
    assert_eq!(stored(&w.b.store, &aid, &n.device_id), Some(good));

    // a forged record that a newer good one replaces while both wait
    let mut w = world("pkw-forged2", 55);
    let aid = w.aid();
    let n = w.n();
    let forged = create_spk(&other.dsk, n.device_id, 7, S0 + 1, &mut w.rng).unwrap().0;
    assert_eq!(account::receive_prekey(&mut w.b.store, &aid, &forged, T0 + 10, &mut w.rng).unwrap(), PrekeyOutcome::Waiting);
    let good = w.rec(&n, 1, S0 + 5);
    assert_eq!(account::receive_prekey(&mut w.b.store, &aid, &good, T0 + 11, &mut w.rng).unwrap(), PrekeyOutcome::Waiting);
    let m2 = w.next(&[&n], vec![]);
    let (_, ev) = account::accept_manifest(&mut w.b.store, &m2, Some(&aid), T0 + 20).unwrap();
    assert_eq!(late(&ev), vec![n.device_id]);
    assert_eq!(stored(&w.b.store, &aid, &n.device_id), Some(good));
}

#[test]
fn a_waiting_record_of_a_device_the_new_manifest_revokes_goes() {
    let mut w = world("pkw-revoked", 60);
    let aid = w.aid();
    let m1 = w.m1();
    account::accept_manifest(&mut w.b.store, &m1, Some(&aid), T0).unwrap();
    let n = w.n();
    let rn = w.rec(&n, 1, S0 + 5);
    assert_eq!(account::receive_prekey(&mut w.b.store, &aid, &rn, T0 + 10, &mut w.rng).unwrap(), PrekeyOutcome::Waiting);
    let m2 = w.next(&[], vec![n.device_id]);
    let (_, ev) = account::accept_manifest(&mut w.b.store, &m2, Some(&aid), T0 + 20).unwrap();
    assert!(late(&ev).is_empty());
    assert_eq!(waiting(&w.b.store, &aid), 0, "revoked: gone");
    assert_eq!(stored(&w.b.store, &aid, &n.device_id), None);
    // a record of a device in the held manifest's revoked list never waits
    let rn2 = w.rec(&n, 2, S0 + 6);
    assert!(matches!(account::receive_prekey(&mut w.b.store, &aid, &rn2, T0 + 30, &mut w.rng), Err(IdentityError::UnknownDevice)));
    assert_eq!(waiting(&w.b.store, &aid), 0);

    // a device that waits while the held manifest does not revoke it goes with the manifest that does
    let x = DeviceKeys::generate(&mut TestRng::seeded(61), &[]);
    let rx = w.rec(&x, 1, S0 + 5);
    assert_eq!(account::receive_prekey(&mut w.b.store, &aid, &rx, T0 + 40, &mut w.rng).unwrap(), PrekeyOutcome::Waiting);
    let m3 = w.next(&[], vec![n.device_id, x.device_id]);
    account::accept_manifest(&mut w.b.store, &m3, Some(&aid), T0 + 50).unwrap();
    assert_eq!(waiting(&w.b.store, &aid), 0);
}

#[test]
fn a_record_dated_a_year_ahead_does_not_wait_and_a_good_one_after_it_is_stored() {
    let mut w = world("pkw-future", 70);
    let aid = w.aid();
    let dev = w.a.account.device.device_id;
    let far = w.a_rec(9, S0 + 365 * 86_400);
    assert!(matches!(account::receive_prekey(&mut w.b.store, &aid, &far, T0, &mut w.rng), Err(IdentityError::FromFuture)));
    assert_eq!(waiting(&w.b.store, &aid), 0);
    let good = w.a_rec(2, S0 + 5);
    assert_eq!(account::receive_prekey(&mut w.b.store, &aid, &good, T0 + 10, &mut w.rng).unwrap(), PrekeyOutcome::Waiting);
    let m1 = w.m1();
    let (_, ev) = account::accept_manifest(&mut w.b.store, &m1, Some(&aid), T0 + 20).unwrap();
    assert_eq!(late(&ev), vec![dev]);
    assert_eq!(stored(&w.b.store, &aid, &dev), Some(good));
}

#[test]
fn a_waiting_record_expires_after_spk_rotation() {
    let rot = SPK_ROTATION.as_millis() as u64;
    // by the upkeep tick
    let mut w = world("pkw-expire", 80);
    let aid = w.aid();
    let r = w.a_rec(2, S0 + 5);
    assert_eq!(account::receive_prekey(&mut w.b.store, &aid, &r, T0 + 10, &mut w.rng).unwrap(), PrekeyOutcome::Waiting);
    account::spk_tick(&mut w.b.store, &w.b.account, T0 + 10 + rot - 1, &mut w.b.rng).unwrap();
    assert_eq!(waiting(&w.b.store, &aid), 1, "kept just before");
    account::spk_tick(&mut w.b.store, &w.b.account, T0 + 10 + rot, &mut w.b.rng).unwrap();
    assert_eq!(waiting(&w.b.store, &aid), 0, "gone at SPK_ROTATION");
    // with no tick in between, a manifest after SPK_ROTATION does not take it
    let mut w = world("pkw-expire2", 85);
    let aid = w.aid();
    let dev = w.a.account.device.device_id;
    let r = w.a_rec(2, S0 + 5);
    assert_eq!(account::receive_prekey(&mut w.b.store, &aid, &r, T0 + 10, &mut w.rng).unwrap(), PrekeyOutcome::Waiting);
    let m1 = w.m1();
    let (_, ev) = account::accept_manifest(&mut w.b.store, &m1, Some(&aid), T0 + 10 + rot).unwrap();
    assert!(late(&ev).is_empty());
    assert_eq!(stored(&w.b.store, &aid, &dev), None);
    assert_eq!(waiting(&w.b.store, &aid), 0);
}

#[test]
fn waiting_records_go_with_the_contact_and_on_a_block() {
    // a block: the records go, and a blocked account's record never waits
    let mut w = world("pkw-block", 90);
    let aid = w.aid();
    let r = w.a_rec(2, S0 + 5);
    assert_eq!(account::receive_prekey(&mut w.b.store, &aid, &r, T0 + 10, &mut w.rng).unwrap(), PrekeyOutcome::Waiting);
    account::block(&mut w.b.store, &aid, 1, T0 + 20).unwrap();
    assert_eq!(waiting(&w.b.store, &aid), 0);
    let r3 = w.a_rec(3, S0 + 6);
    assert!(matches!(account::receive_prekey(&mut w.b.store, &aid, &r3, T0 + 30, &mut w.rng), Err(IdentityError::UnknownDevice)));
    assert_eq!(waiting(&w.b.store, &aid), 0);

    // a contact removal (the sync op that removes it, also made on this device)
    let mut w = world("pkw-remove", 95);
    let aid = w.aid();
    let set = account::own_aks(&w.a.store, &w.a.account).unwrap();
    account::add_contact(&mut w.b.store, &aid, "Ada", &set, T0, &mut w.rng).unwrap();
    let r = w.a_rec(2, S0 + 5);
    assert_eq!(account::receive_prekey(&mut w.b.store, &aid, &r, T0 + 10, &mut w.rng).unwrap(), PrekeyOutcome::Waiting);
    let root = w.b.account.root_seed(&w.b.store, &mut w.b.vault, &mut NoAuth).unwrap();
    let hk = syncstore::ensure_hash_key(&mut w.b.store, &mut w.rng, &root).unwrap();
    let own = OwnDevices::load(&w.b.store, &w.b.account).unwrap();
    syncstore::make_op(&mut w.b.store, &hk, &own, SyncBody::ContactRemoved { account_id: aid }, T0 + 20, &mut w.rng).unwrap();
    assert_eq!(waiting(&w.b.store, &aid), 0);
}

/// M5a §7.7 (`identity_pending`): the caller's statement is committed with the record it keeps
/// waiting, or not at all, so a stop loses neither; it does not run for a record that changes
/// nothing. The manifest that stores the waiting record carries its own statement.
#[test]
fn the_callers_statement_is_committed_with_a_waiting_record() {
    use std::cell::Cell;
    let mut w = world("pkw-then", 140);
    let aid = w.aid();
    let dev = w.a.account.device.device_id;
    let r = w.a_rec(2, S0 + 5);
    let ran = Cell::new(0);
    let ok = |_: &hp_store::sql::Transaction<'_>| {
        ran.set(ran.get() + 1);
        Ok(())
    };
    let fail = |_: &hp_store::sql::Transaction<'_>| Err(hp_store::sql::Error::InvalidQuery);
    assert!(account::receive_prekey_in(&mut w.b.store, &aid, &r, T0 + 10, &mut w.rng, Some(&fail)).is_err());
    assert_eq!(waiting(&w.b.store, &aid), 0, "rolled back with the statement");
    assert_eq!(account::receive_prekey_in(&mut w.b.store, &aid, &r, T0 + 10, &mut w.rng, Some(&ok)).unwrap(), PrekeyOutcome::Waiting);
    assert_eq!((ran.get(), waiting(&w.b.store, &aid)), (1, 1));
    assert_eq!(account::receive_prekey_in(&mut w.b.store, &aid, &r, T0 + 11, &mut w.rng, Some(&ok)).unwrap(), PrekeyOutcome::Ignore);
    assert_eq!(ran.get(), 1, "a record that changes nothing: the caller ends the op itself");
    // the manifest, its waiting record and its statement are one transaction
    let m1 = w.m1();
    assert!(account::accept_manifest_in(&mut w.b.store, &m1, Some(&aid), T0 + 20, Some(&fail)).is_err());
    assert!(account::load_manifest(&w.b.store, &aid).unwrap().is_none());
    assert_eq!((waiting(&w.b.store, &aid), stored(&w.b.store, &aid, &dev)), (1, None), "the record still waits");
    let (_, ev) = account::accept_manifest_in(&mut w.b.store, &m1, Some(&aid), T0 + 20, Some(&ok)).unwrap();
    assert_eq!(late(&ev), vec![dev]);
    assert_eq!((ran.get(), waiting(&w.b.store, &aid), stored(&w.b.store, &aid, &dev)), (2, 0, Some(r)));
    // listed now: a newer record is stored at once, with the statement
    let r3 = w.a_rec(3, S0 + 30);
    assert_eq!(account::receive_prekey_in(&mut w.b.store, &aid, &r3, T0 + 31_000, &mut w.rng, Some(&ok)).unwrap(), PrekeyOutcome::Store);
    assert_eq!(ran.get(), 3);
}
