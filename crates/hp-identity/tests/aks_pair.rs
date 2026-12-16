//! Step 6a: address key sets compare by `(manifest_version, aks_version)` (orch's ruling 1,
//! issue #1, 2026-12-16), and a contact keeps a set that names a newer manifest only while its
//! sending device is still in the account's manifest (the gap in 7778160678).
mod common;
use common::*;
use hp_crypto::test_rng::TestRng;
use hp_identity::account::{self, AksOutcome};
use hp_identity::aks;
use hp_identity::sync;
use hp_identity::manifest::build_manifest;
use hp_platform::NoAuth;
use hp_wire::{AddressKeySet, DeviceEntry};

const DAY: u64 = 86_400_000;

fn device(seed: u64) -> DeviceEntry {
    let d = hp_identity::keys::DeviceKeys::generate(&mut TestRng::seeded(seed), &[]);
    DeviceEntry { device_id: d.device_id, dsk_pub: Box::new(*d.dsk.verifying_key().as_bytes()), dik_pub: Box::new(*d.dik.public_key().as_bytes()), added_at: 1 }
}

/// Adds `dev` to `a`'s manifest and returns the new manifest's bytes.
fn add_device(a: &mut Node, dev: &DeviceEntry) -> Vec<u8> {
    let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    let (cur, _) = account::load_manifest(&a.store, &a.account.account_id).unwrap().unwrap();
    let mut devices = cur.devices.clone();
    devices.push(dev.clone());
    let m = build_manifest(&keys.aik, devices, cur.revoked.clone(), cur.version, 1, &mut a.rng).unwrap();
    account::accept_manifest(&mut a.store, &m, Some(&a.account.account_id), T0).unwrap();
    m
}

/// `a`'s manifest again, with its version raised to at least `floor + 1` (devices unchanged).
fn bump_manifest(a: &mut Node, floor: u64) -> Vec<u8> {
    let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    let (cur, _) = account::load_manifest(&a.store, &a.account.account_id).unwrap().unwrap();
    let m = build_manifest(&keys.aik, cur.devices.clone(), cur.revoked.clone(), floor.max(cur.version), 1, &mut a.rng).unwrap();
    account::accept_manifest(&mut a.store, &m, Some(&a.account.account_id), T0).unwrap();
    m
}

fn own_manifest(a: &Node) -> (u64, Vec<u8>) {
    let (m, b) = account::load_manifest(&a.store, &a.account.account_id).unwrap().unwrap();
    (m.version, b)
}

fn forged(v: u64, mv: u64, rng: &mut TestRng) -> AddressKeySet {
    aks::generate(v, mv, 1, true, 0, rng).set
}

fn current_tag(c: &Node, acc: &[u8; 32]) -> [u8; 32] {
    *account::current_aks(&c.store, acc).unwrap().expect("a current set").tag_key.expose_secret()
}

fn rows(c: &Node, acc: &[u8; 32]) -> i64 {
    c.store.conn().query_row("SELECT count(*) FROM address_key_set WHERE account_id = ?1", [&acc[..]], |r| r.get(0)).unwrap()
}

/// Owner `a` with a second device `s`, and contact `c` that holds `a`'s manifest and current set.
fn setup(name: &str, seed: u64) -> (Node, DeviceEntry, Node) {
    let mut a = Node::new(&format!("{name}-a"), seed);
    let s = device(seed + 1);
    let m = add_device(&mut a, &s);
    let mut c = Node::new(&format!("{name}-c"), seed + 2);
    account::accept_manifest(&mut c.store, &m, Some(&a.account.account_id), T0).unwrap();
    let set = account::own_aks(&a.store, &a.account).unwrap();
    let got = account::accept_contact_aks(&mut c.store, &a.account.account_id, "a", &set, Some(a.account.device.device_id), T0, &mut c.rng).unwrap();
    assert_eq!(got, AksOutcome::Stored);
    (a, s, c)
}

/// The gap in 7778160678: a stolen device plants a set naming a far manifest version; the owner
/// revokes it and later reaches that version by ordinary manifest changes. The planted set must
/// never become the contact's current set.
#[test]
fn a_planted_far_future_set_never_wins() {
    let (mut a, s, mut c) = setup("pair1", 401);
    let acc = a.account.account_id;
    let (v, _) = own_manifest(&a);
    let far = v + 5;
    // the largest version the store keeps, under a manifest version the owner has not reached
    let planted = forged(i64::MAX as u64, far, &mut c.rng);
    assert_eq!(account::accept_contact_aks(&mut c.store, &acc, "a", &planted, Some(s.device_id), T0, &mut c.rng).unwrap(), AksOutcome::Waiting);
    // the owner revokes the stolen device
    let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    let r = account::revoke_device(&mut a.store, &a.account, &keys, &s.device_id, T0 + DAY, &mut a.rng).unwrap();
    account::accept_manifest(&mut c.store, &r.manifest, Some(&acc), T0 + DAY).unwrap();
    assert_eq!(account::accept_contact_aks(&mut c.store, &acc, "a", &r.aks, Some(a.account.device.device_id), T0 + DAY, &mut c.rng).unwrap(), AksOutcome::Stored);
    assert_eq!(current_tag(&c, &acc), *r.aks.tag_key.expose_secret());
    // later manifest changes reach the planted version, with no rotation
    let m = bump_manifest(&mut a, far);
    account::accept_manifest(&mut c.store, &m, Some(&acc), T0 + 2 * DAY).unwrap();
    assert_eq!(current_tag(&c, &acc), *r.aks.tag_key.expose_secret(), "the stolen device's planted set took over");
}

/// A stolen device's set with the largest version it can give loses to the revoker's set, in
/// both arrival orders of the revoking manifest and the new set.
#[test]
fn the_revokers_set_beats_a_stolen_devices_largest_version() {
    for manifest_first in [true, false] {
        let (mut a, s, mut c) = setup(if manifest_first { "pair2a" } else { "pair2b" }, 411);
        let acc = a.account.account_id;
        let (v, _) = own_manifest(&a);
        let big = forged(i64::MAX as u64, v, &mut c.rng);
        assert_eq!(account::accept_contact_aks(&mut c.store, &acc, "a", &big, Some(s.device_id), T0, &mut c.rng).unwrap(), AksOutcome::Stored);
        assert_eq!(current_tag(&c, &acc), *big.tag_key.expose_secret());
        let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
        let r = account::revoke_device(&mut a.store, &a.account, &keys, &s.device_id, T0 + DAY, &mut a.rng).unwrap();
        assert_eq!(r.aks.manifest_version, hp_wire::Manifest::decode(&r.manifest).unwrap().version);
        if manifest_first {
            account::accept_manifest(&mut c.store, &r.manifest, Some(&acc), T0 + DAY).unwrap();
            assert_eq!(account::accept_contact_aks(&mut c.store, &acc, "a", &r.aks, Some(a.account.device.device_id), T0 + DAY, &mut c.rng).unwrap(), AksOutcome::Stored);
        } else {
            // the set arrives first: it waits for its manifest, then is taken
            assert_eq!(account::accept_contact_aks(&mut c.store, &acc, "a", &r.aks, Some(a.account.device.device_id), T0 + DAY, &mut c.rng).unwrap(), AksOutcome::Waiting);
            assert_eq!(current_tag(&c, &acc), *big.tag_key.expose_secret(), "a waiting set is not used yet");
            account::accept_manifest(&mut c.store, &r.manifest, Some(&acc), T0 + DAY).unwrap();
        }
        assert_eq!(current_tag(&c, &acc), *r.aks.tag_key.expose_secret());
    }
}

/// A waiting set whose sender a newer manifest drops is deleted when that manifest arrives.
#[test]
fn a_waiting_set_from_a_dropped_device_is_deleted() {
    let (mut a, s, mut c) = setup("pair3", 421);
    let acc = a.account.account_id;
    let (v, _) = own_manifest(&a);
    let planted = forged(7, v + 1_000_000, &mut c.rng);
    assert_eq!(account::accept_contact_aks(&mut c.store, &acc, "a", &planted, Some(s.device_id), T0, &mut c.rng).unwrap(), AksOutcome::Waiting);
    assert_eq!(rows(&c, &acc), 2);
    let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    let r = account::revoke_device(&mut a.store, &a.account, &keys, &s.device_id, T0 + DAY, &mut a.rng).unwrap();
    account::accept_manifest(&mut c.store, &r.manifest, Some(&acc), T0 + DAY).unwrap();
    assert_eq!(rows(&c, &acc), 1, "the dropped device's waiting set is still stored");
}

/// One waiting set per sending device (the higher pair), so one device cannot push out another's;
/// a set that would wait needs a known sending device.
#[test]
fn one_waiting_set_per_device_and_none_without_a_sender() {
    let (a, s, mut c) = setup("pair4", 431);
    let acc = a.account.account_id;
    let (v, _) = own_manifest(&a);
    let mine = a.account.device.device_id;
    assert_eq!(account::accept_contact_aks(&mut c.store, &acc, "a", &forged(9, v + 1, &mut c.rng), Some(mine), T0, &mut c.rng).unwrap(), AksOutcome::Waiting);
    for (ver, mv) in [(10, v + 2), (11, v + 3)] {
        assert_eq!(account::accept_contact_aks(&mut c.store, &acc, "a", &forged(ver, mv, &mut c.rng), Some(s.device_id), T0, &mut c.rng).unwrap(), AksOutcome::Waiting);
    }
    // below the device's waiting pair: not kept
    assert_eq!(account::accept_contact_aks(&mut c.store, &acc, "a", &forged(12, v + 1, &mut c.rng), Some(s.device_id), T0, &mut c.rng).unwrap(), AksOutcome::Ignored);
    let waiting: Vec<(i64, Vec<u8>)> = {
        let mut st = c.store.conn().prepare("SELECT aks_version, from_device FROM address_key_set WHERE account_id = ?1 AND manifest_version > ?2 ORDER BY aks_version").unwrap();
        st.query_map(hp_store::sql::params![&acc[..], v as i64], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|x| x.unwrap()).collect()
    };
    assert_eq!(waiting, vec![(9, mine.to_vec()), (11, s.device_id.to_vec())], "one waiting set per device, the higher pair");
    assert_eq!(account::accept_contact_aks(&mut c.store, &acc, "a", &forged(13, v + 4, &mut c.rng), None, T0, &mut c.rng).unwrap(), AksOutcome::Dropped);
    assert_eq!(rows(&c, &acc), 3);
}

/// A set that repeats a version stored from the same sending device, with other keys, is
/// ignored, never written over it (A2: sets are keyed by sending device too). From another
/// current device it is a tie of equal pairs, which the lower BLAKE3 of the 318 B set decides.
#[test]
fn a_repeated_version_is_ignored() {
    let (a, s, mut c) = setup("pair5", 441);
    let acc = a.account.account_id;
    let cur = account::own_aks(&a.store, &a.account).unwrap();
    let copy = forged(cur.aks_version, cur.manifest_version, &mut c.rng);
    assert_eq!(account::accept_contact_aks(&mut c.store, &acc, "a", &copy, Some(a.account.device.device_id), T0, &mut c.rng).unwrap(), AksOutcome::Ignored);
    assert_eq!(current_tag(&c, &acc), *cur.tag_key.expose_secret());
    assert_eq!(account::accept_contact_aks(&mut c.store, &acc, "a", &cur, Some(a.account.device.device_id), T0, &mut c.rng).unwrap(), AksOutcome::Ignored, "the same set again");
    let copy_wins = sync::aks_tie_wins(&cur, &copy).unwrap();
    let got = account::accept_contact_aks(&mut c.store, &acc, "a", &copy, Some(s.device_id), T0, &mut c.rng).unwrap();
    assert_eq!(got, if copy_wins { AksOutcome::Stored } else { AksOutcome::Ignored });
    assert_eq!(current_tag(&c, &acc), *if copy_wins { &copy } else { &cur }.tag_key.expose_secret());
    assert_eq!(rows(&c, &acc), 1);
}

/// Versions the store cannot rank (above `i64::MAX`) are refused.
#[test]
fn versions_past_the_store_range_are_refused() {
    let (a, s, mut c) = setup("pair6", 451);
    let acc = a.account.account_id;
    let (v, _) = own_manifest(&a);
    assert!(account::accept_contact_aks(&mut c.store, &acc, "a", &forged(u64::MAX, v, &mut c.rng), Some(s.device_id), T0, &mut c.rng).is_err());
    assert!(account::accept_contact_aks(&mut c.store, &acc, "a", &forged(5, u64::MAX, &mut c.rng), Some(s.device_id), T0, &mut c.rng).is_err());
    assert_eq!(rows(&c, &acc), 1);
}

/// After a revocation the version starts again from the clock, so a set made under a clock that
/// ran a year fast (or a planted maximum) cannot hold later versions up.
#[test]
fn a_revocation_starts_the_version_again_from_the_clock() {
    let (mut a, s, _c) = setup("pair7", 461);
    let wrong = T0 + 365 * DAY;
    account::block(&mut a.store, &[77; 32], 1, wrong).unwrap();
    let rot = account::rotation_tick(&mut a.store, &a.account, wrong, &mut a.rng).unwrap().unwrap();
    assert!(rot.aks.aks_version >= wrong / 1000);
    let now = T0 + DAY;
    let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    let r = account::revoke_device(&mut a.store, &a.account, &keys, &s.device_id, now, &mut a.rng).unwrap();
    assert_eq!(r.aks.aks_version, now / 1000, "the version starts again from now_s");
    assert!(r.aks.manifest_version > rot.aks.manifest_version);
    assert_eq!(account::own_aks(&a.store, &a.account).unwrap().aks_version, now / 1000, "the new set is the current one");
}

/// Within one manifest version a rotation keeps `max(v + 1, now_s)`.
#[test]
fn a_rotation_under_the_same_manifest_counts_on() {
    let mut a = Node::new("pair8", 471);
    let before = account::own_aks(&a.store, &a.account).unwrap();
    account::block(&mut a.store, &[77; 32], 1, T0).unwrap();
    let rot = account::rotation_tick(&mut a.store, &a.account, T0 + 2 * DAY, &mut a.rng).unwrap().unwrap();
    assert_eq!(rot.aks.manifest_version, before.manifest_version);
    assert_eq!(rot.aks.aks_version, aks::next_version(before.aks_version, T0 + 2 * DAY).unwrap());
}

/// A waiting set that names exactly the version of the manifest that drops its sender is deleted
/// with that manifest, not made usable by it: the version reaches the set, but the sender is gone.
#[test]
fn a_set_naming_the_revoking_manifest_is_deleted_by_it() {
    let (mut a, s, mut c) = setup("pair6", 461);
    let acc = a.account.account_id;
    let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    let r = account::revoke_device(&mut a.store, &a.account, &keys, &s.device_id, T0 + DAY, &mut a.rng).unwrap();
    let rv = hp_wire::Manifest::decode(&r.manifest).unwrap().version;
    // the stolen device guessed the revoking manifest's version, and its set arrives first
    let planted = forged(i64::MAX as u64, rv, &mut c.rng);
    assert_eq!(account::accept_contact_aks(&mut c.store, &acc, "a", &planted, Some(s.device_id), T0, &mut c.rng).unwrap(), AksOutcome::Waiting);
    account::accept_manifest(&mut c.store, &r.manifest, Some(&acc), T0 + DAY).unwrap();
    assert_eq!(rows(&c, &acc), 1, "the dropped device's set became usable with the manifest that drops it");
    assert_eq!(account::accept_contact_aks(&mut c.store, &acc, "a", &r.aks, Some(a.account.device.device_id), T0 + DAY, &mut c.rng).unwrap(), AksOutcome::Stored);
    assert_eq!(current_tag(&c, &acc), *r.aks.tag_key.expose_secret());
}

/// Owner `a` with devices D1 (its own), `s` and `d2`, and contact `c` that holds that manifest
/// and `a`'s current set.
fn setup_two(name: &str, seed: u64) -> (Node, DeviceEntry, DeviceEntry, Node) {
    let mut a = Node::new(&format!("{name}-a"), seed);
    let s = device(seed + 1);
    let d2 = device(seed + 3);
    add_device(&mut a, &s);
    let m = add_device(&mut a, &d2);
    let mut c = Node::new(&format!("{name}-c"), seed + 2);
    account::accept_manifest(&mut c.store, &m, Some(&a.account.account_id), T0).unwrap();
    let set = account::own_aks(&a.store, &a.account).unwrap();
    assert_eq!(account::accept_contact_aks(&mut c.store, &a.account.account_id, "a", &set, Some(a.account.device.device_id), T0, &mut c.rng).unwrap(), AksOutcome::Stored);
    (a, s, d2, c)
}

/// Stand-in's A2 (7778249499): a stolen device S guesses the pair of the revoker's next set and
/// plants its own set under it. The revoker's real set, with the same pair, arrives from D2: it is
/// kept beside S's (sets are keyed by sending device too), S's goes with the manifest that drops
/// S, and the real set is current.
#[test]
fn a_guessed_duplicate_from_a_stolen_device_does_not_hide_the_real_set() {
    let (mut a, s, d2, mut c) = setup_two("pair9", 481);
    let acc = a.account.account_id;
    let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    let r = account::revoke_device(&mut a.store, &a.account, &keys, &s.device_id, T0 + DAY, &mut a.rng).unwrap();
    let planted = forged(r.aks.aks_version, r.aks.manifest_version, &mut c.rng);
    assert_eq!(account::accept_contact_aks(&mut c.store, &acc, "a", &planted, Some(s.device_id), T0, &mut c.rng).unwrap(), AksOutcome::Waiting);
    assert_eq!(account::accept_contact_aks(&mut c.store, &acc, "a", &r.aks, Some(d2.device_id), T0 + DAY, &mut c.rng).unwrap(), AksOutcome::Waiting, "the real set is kept beside the guess");
    account::accept_manifest(&mut c.store, &r.manifest, Some(&acc), T0 + DAY).unwrap();
    assert_eq!(current_tag(&c, &acc), *r.aks.tag_key.expose_secret());
    let from: Vec<Option<Vec<u8>>> = {
        let mut st = c.store.conn().prepare("SELECT from_device FROM address_key_set WHERE account_id = ?1 AND aks_version = ?2").unwrap();
        st.query_map(hp_store::sql::params![&acc[..], r.aks.aks_version as i64], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect()
    };
    assert_eq!(from, vec![Some(d2.device_id.to_vec())], "only D2's copy is left");
}

/// Orch's tie rule (7778263408, 7778322560): two current devices made different sets with the
/// same `(manifest_version, aks_version)`. A contact and the own devices pick the same one, the
/// set with the lower BLAKE3 of its 318 B encoding, whichever device made or sent which and in
/// whichever order they arrive.
#[test]
fn one_pair_of_sets_ranks_the_same_as_a_contact_and_as_an_own_device() {
    let (a, _s, d2, _c) = setup_two("pair10", 491);
    let acc = a.account.account_id;
    let d1 = a.account.device.device_id;
    let own = [d1, d2.device_id];
    let cur = account::own_aks(&a.store, &a.account).unwrap();
    let mut rng = TestRng::seeded(492);
    let (v, mv) = (cur.aks_version + 1, cur.manifest_version);
    let x = aks::generate(v, mv, 1, true, 0, &mut rng);
    let y = aks::generate(v, mv, 1, true, 0, &mut rng);
    for (mx, my) in [(d1, d2.device_id), (d2.device_id, d1)] {
        // as own devices: X made by `mx`, Y by `my`; the own form is ranked by its public set
        let y_over_x = sync::aks_wins((&x.set, mx), (&y.set, my), &own).unwrap();
        let x_over_y = sync::aks_wins((&y.set, my), (&x.set, mx), &own).unwrap();
        assert_ne!(y_over_x, x_over_y, "exactly one wins");
        let own_pick = if y_over_x { &y.set } else { &x.set };
        // as a contact, both arrival orders; each set from its own maker
        for x_first in [true, false] {
            let mut c = Node::new(&format!("pair10-c-{}-{x_first}", mx[0]), 493);
            let (held, mb) = own_manifest(&a);
            assert!(held >= mv, "both sets are usable at once");
            account::accept_manifest(&mut c.store, &mb, Some(&acc), T0).unwrap();
            let order = if x_first { [(&x.set, mx), (&y.set, my)] } else { [(&y.set, my), (&x.set, mx)] };
            for (set, from) in order {
                account::accept_contact_aks(&mut c.store, &acc, "a", set, Some(from), T0, &mut c.rng).unwrap();
            }
            assert_eq!(current_tag(&c, &acc), *own_pick.tag_key.expose_secret(), "makers {:x}/{:x}, X first: {x_first}", mx[0], my[0]);
            assert_eq!(rows(&c, &acc), 1, "the losing set of the pair is not kept");
        }
    }
}

/// Orch's case (7778200899): any current own device may deliver the account's set, not only the
/// one that made it. D1 revokes S and cannot reach contact C; D2, still current, delivers D1's
/// new set later. C takes it (it waits, kept with D2), and it survives the next manifest because
/// D2 is still in it; it stays current through a later manifest too.
#[test]
fn a_current_device_delivers_the_set_another_device_made() {
    for set_first in [true, false] {
        let (mut a, s, d2, mut c) = setup_two(if set_first { "pair11a" } else { "pair11b" }, 501);
        let acc = a.account.account_id;
        let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
        let r = account::revoke_device(&mut a.store, &a.account, &keys, &s.device_id, T0 + DAY, &mut a.rng).unwrap();
        if set_first {
            assert_eq!(account::accept_contact_aks(&mut c.store, &acc, "a", &r.aks, Some(d2.device_id), T0 + DAY, &mut c.rng).unwrap(), AksOutcome::Waiting);
            account::accept_manifest(&mut c.store, &r.manifest, Some(&acc), T0 + DAY).unwrap();
        } else {
            account::accept_manifest(&mut c.store, &r.manifest, Some(&acc), T0 + DAY).unwrap();
            assert_eq!(account::accept_contact_aks(&mut c.store, &acc, "a", &r.aks, Some(d2.device_id), T0 + DAY, &mut c.rng).unwrap(), AksOutcome::Stored);
        }
        assert_eq!(current_tag(&c, &acc), *r.aks.tag_key.expose_secret(), "D1's set, delivered by D2");
        let m = bump_manifest(&mut a, r.aks.manifest_version + 1);
        account::accept_manifest(&mut c.store, &m, Some(&acc), T0 + 2 * DAY).unwrap();
        assert_eq!(current_tag(&c, &acc), *r.aks.tag_key.expose_secret());
    }
}
