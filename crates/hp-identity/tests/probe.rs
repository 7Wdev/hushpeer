//! Review probes (stand-in): each asserts what the spec asks; a failure confirms a finding.
mod common;
use common::*;
use hp_crypto::test_rng::TestRng;
use hp_identity::account;
use hp_identity::devlink::*;
use hp_identity::mailbox::plan;
use hp_identity::manifest::build_manifest;
use hp_platform::NoAuth;
use hp_store::sql::params;
use hp_wire::devlink::{AccountHello, LinkHint, SealedInner};
use hp_wire::DeviceEntry;

const NOW: u64 = 1_800_000_000;
const DAY: u64 = 86_400_000;

fn link(seed: u64) -> (Session, Session) {
    let mut rng = TestRng::seeded(seed);
    let (mut h, code) = CodeHolder::new(&mut rng, vec![LinkHint::V4 { addr: [127, 0, 0, 1], port: 41_000 }], NOW).unwrap();
    let (mut n, hello) = Joiner::start(&code, &mut rng).unwrap();
    let HelloOutcome::Bound(e, offer) = h.on_hello(&hello.1, NOW + 1, &mut rng).unwrap() else { panic!() };
    let a = n.on_offer(offer.0, &offer.1, &mut rng).unwrap();
    let (e, c) = e.on_accept(a.0, &a.1).unwrap();
    (e, n.on_confirm(c.0, &c.1).unwrap())
}

#[test]
fn p1_no_fourth_digit_try() {
    let (mut e, n) = link(1);
    let right = n.digits().unwrap();
    for _ in 0..3 {
        e.check_digits((right + 1) % 1_000_000).unwrap();
    }
    let r = e.check_digits(right);
    assert!(r.is_err(), "a fourth try was accepted: {r:?}, confirmed = {}", e.confirmed());
}

#[test]
fn p2_a_link_that_drops_twice_still_resumes() {
    let mut rng = TestRng::seeded(2);
    let (mut e, n) = link(3);
    e.check_digits(n.digits().unwrap()).unwrap();
    let mut keepers = vec![e.resume_keeper()];
    let (s, rh) = n.resume(&mut rng).unwrap();
    let (_, _e2, ro) = on_resume_hello(&mut keepers, &rh.1, &mut rng).unwrap().unwrap();
    let n2 = s.on_offer(ro.0, &ro.1).unwrap();
    // the resumed link drops too: N resumes from the session it now holds
    let (s, rh) = n2.resume(&mut rng).unwrap();
    let (_, mut e3, ro) = on_resume_hello(&mut keepers, &rh.1, &mut rng).unwrap().unwrap();
    let mut n3 = s.on_offer(ro.0, &ro.1).unwrap();
    let m = n3.seal(&SealedInner::Resume(5)).unwrap();
    e3.open(m.0, &m.1).expect("the second resume opens");
}

#[test]
fn p3_no_resume_before_the_digits() {
    let mut rng = TestRng::seeded(4);
    let (e, n) = link(5);
    assert!(!e.confirmed());
    let mut keepers = vec![e.resume_keeper()];
    let (_, rh) = n.resume(&mut rng).unwrap();
    if let Some((_, mut e2, _)) = on_resume_hello(&mut keepers, &rh.1, &mut rng).unwrap() {
        let r = e2.seal(&SealedInner::AccountHello(AccountHello { name: b"Ada".to_vec(), device_count: 1, label: vec![] }));
        assert!(r.is_err(), "E sealed the account name though no digits were typed");
    }
}

#[test]
fn p4_a_replaced_mailbox_does_not_lose_its_slot_row() {
    let id = |n: u8| [n; 32];
    let cur: Vec<(u8, [u8; 32])> = (0..5u8).map(|s| (s, id(s + 1))).collect();
    let p = plan(&cur, &[id(1), id(2), id(3), id(4), id(9)]);
    assert!(p.ask.iter().all(|(s, _)| p.release.iter().all(|(r, _)| r != s)), "the new mailbox takes the released slot, whose row holds the old key: {p:?}");
}

fn node2(name: &str, seed: u64) -> (Node, [u8; 16]) {
    let mut a = Node::new(name, seed);
    let mut r = TestRng::seeded(seed + 100);
    let d = hp_identity::keys::DeviceKeys::generate(&mut r, &[]);
    let dev = DeviceEntry { device_id: d.device_id, dsk_pub: Box::new(*d.dsk.verifying_key().as_bytes()), dik_pub: Box::new(*d.dik.public_key().as_bytes()), added_at: 1 };
    let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    let (cur, _) = account::load_manifest(&a.store, &a.account.account_id).unwrap().unwrap();
    let m = build_manifest(&keys.aik, vec![a.account.device_entry(1), dev.clone()], vec![], cur.version, 1, &mut a.rng).unwrap();
    account::accept_manifest(&mut a.store, &m, Some(&a.account.account_id), T0).unwrap();
    a.store.conn().execute("INSERT INTO mailbox_own (slot, account_id, key_sealed, state, asked_ms) VALUES (0, ?1, x'01', 2, 5)", params![&[10u8; 32][..]]).unwrap();
    (a, dev.device_id)
}

fn slot_key(a: &Node) -> [u8; 32] {
    let s: Vec<u8> = a.store.conn().query_row("SELECT key_sealed FROM mailbox_own WHERE slot = 0", [], |r| r.get(0)).unwrap();
    *a.store.sealer().open_array::<32>("mailbox_own", "key_sealed", &[0u8], &s).unwrap().expose_secret()
}

#[test]
fn p5_a_block_rotation_keeps_set_and_mailbox_in_step() {
    let (mut a, dev) = node2("pb-a", 70);
    let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    let r = account::revoke_device(&mut a.store, &a.account, &keys, &dev, T0, &mut a.rng).unwrap();
    assert_eq!(r.aks.mbox_keys[0].expose_secret(), &slot_key(&a));
    let b = Node::new("pb-b", 71);
    let set_b = account::own_aks(&b.store, &b.account).unwrap();
    account::add_contact(&mut a.store, &b.account.account_id, "b", &set_b, T0, &mut a.rng).unwrap();
    account::block(&mut a.store, &b.account.account_id, 1, T0 + DAY).unwrap();
    let mut rot = None;
    for i in 0..5 {
        rot = rot.or(account::rotation_tick(&mut a.store, &a.account, T0 + DAY + i * 3_600_000, &mut a.rng).unwrap());
    }
    let rot = rot.expect("rotated");
    assert_eq!(rot.aks.mbox_keys.len(), 1);
    assert_eq!(rot.aks.mbox_keys[0].expose_secret(), &slot_key(&a), "senders now use a mailbox key that no mailbox was given");
}

#[test]
fn p6_old_mailbox_keys_are_kept_as_long_as_mailboxes_hold() {
    let (mut a, dev) = node2("pc-a", 72);
    let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    let r = account::revoke_device(&mut a.store, &a.account, &keys, &dev, T0, &mut a.rng).unwrap();
    let old = r.aks.aks_version;
    // a second rotation (a block), then 6 days pass; mailboxes hold bundles for 31 epochs
    account::block(&mut a.store, &[77; 32], 1, T0 + DAY).unwrap();
    for i in 0..5 {
        account::rotation_tick(&mut a.store, &a.account, T0 + DAY + i * 3_600_000, &mut a.rng).unwrap();
    }
    account::rotation_tick(&mut a.store, &a.account, T0 + 7 * DAY, &mut a.rng).unwrap();
    let kept = account::load_own_aks(&a.store, &a.account.account_id, old).unwrap().is_some();
    assert!(kept, "after 6 days the old mailbox key is gone, but mailboxes still hold bundles under it for 31 epochs");
}

#[test]
fn p7_a_contact_takes_the_restored_set() {
    // the contact holds v + 3 (rotations after the backup was made); R restores the backup at v
    // (fix-up: R's version is `next_version(v, now)`, as `restore_v2` makes it, not `v + 1`; a
    // contact that took a lower version than it holds could be rolled back by anyone who had one)
    let mut c = Node::new("pd-c", 74);
    let mut rng = TestRng::seeded(75);
    let v = 5;
    let newest = hp_identity::aks::generate(v + 3, 100, true, 0, &mut rng).set;
    account::add_contact(&mut c.store, &[50; 32], "r", &newest, T0, &mut c.rng).unwrap();
    let rv = hp_identity::aks::next_version(v, 120 * DAY).unwrap();
    assert!(rv > v + 3);
    let restored = hp_identity::aks::generate(rv, 120, true, 0, &mut rng).set;
    account::add_contact(&mut c.store, &[50; 32], "r", &restored, T0, &mut c.rng).unwrap();
    let used: i64 = c.store.conn().query_row("SELECT max(aks_version) FROM address_key_set WHERE account_id = ?1", [&[50u8; 32][..]], |r| r.get(0)).unwrap();
    assert_eq!(used as u64, rv, "the contact goes on using a set the restored device does not have");
    // the jump does not delete the previous set at once: the newest two are kept by rank
    let n: i64 = c.store.conn().query_row("SELECT count(*) FROM address_key_set WHERE account_id = ?1", [&[50u8; 32][..]], |r| r.get(0)).unwrap();
    assert_eq!(n, 2);
}

#[test]
fn p8_a_blocked_contact_gets_no_new_mailbox_key() {
    let (mut a, dev) = node2("pe-a", 76);
    let b = Node::new("pe-b", 77);
    let id = b.account.account_id;
    let set_b = account::own_aks(&b.store, &b.account).unwrap();
    account::add_contact(&mut a.store, &id, "b", &set_b, T0, &mut a.rng).unwrap();
    a.store.conn().execute("UPDATE mailbox_own SET account_id = ?1 WHERE slot = 0", params![&id[..]]).unwrap();
    account::block(&mut a.store, &id, 1, T0).unwrap();
    let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    let r = account::revoke_device(&mut a.store, &a.account, &keys, &dev, T0 + DAY, &mut a.rng).unwrap();
    assert!(r.mailbox_asks.iter().all(|(who, _)| who != &id), "the blocked contact is sent the new mailbox key");
}

#[test]
fn p9_a_contacts_manifest_does_not_touch_own_device_rows() {
    let (mut a, n_id) = node2("pf-a", 80);
    a.store.conn().execute("INSERT INTO own_device (device_id, label, last_seen_ms) VALUES (?1, 'tablet', 5)", params![&n_id[..]]).unwrap();
    // a contact lists a device with the id of A's own second device (contacts know it from A's manifest), then drops it
    let mut c = Node::new("pf-c", 81);
    let keys = c.account.aik(&c.store, &mut c.vault, &mut NoAuth).unwrap();
    let (cur, _) = account::load_manifest(&c.store, &c.account.account_id).unwrap().unwrap();
    let d = hp_identity::keys::DeviceKeys::generate(&mut TestRng::seeded(82), &[]);
    let fake = DeviceEntry { device_id: n_id, dsk_pub: Box::new(*d.dsk.verifying_key().as_bytes()), dik_pub: Box::new(*d.dik.public_key().as_bytes()), added_at: 1 };
    let m1 = build_manifest(&keys.aik, vec![c.account.device_entry(1), fake], vec![], cur.version, 1, &mut c.rng).unwrap();
    let v1 = hp_wire::Manifest::decode(&m1).unwrap().version;
    let m2 = build_manifest(&keys.aik, vec![c.account.device_entry(1)], vec![], v1, 2, &mut c.rng).unwrap();
    account::accept_manifest(&mut a.store, &m1, Some(&c.account.account_id), T0).unwrap();
    account::accept_manifest(&mut a.store, &m2, Some(&c.account.account_id), T0).unwrap();
    let n: i64 = a.store.conn().query_row("SELECT count(*) FROM own_device", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 1, "a contact's manifest deleted the label and last sight of our own device");
}

#[test]
fn p10_a_single_use_links_prekey_never_leaves_its_maker() {
    use hp_wire::devrecord::StateItem;
    let mut a = Node::new("pg-a", 83);
    account::create_invite(&mut a.store, &a.account, hp_wire::InviteKind::SingleUse, account::InviteOptions::default(), T0, &mut a.rng).unwrap();
    let n = hp_identity::keys::DeviceKeys::generate(&mut TestRng::seeded(84), &[]);
    let (rec, _) = hp_identity::prekey::create_spk(&n.dsk, n.device_id, 1, T0 / 1000, &mut a.rng).unwrap();
    let (_, m) = account::load_manifest(&a.store, &a.account.account_id).unwrap().unwrap();
    let items = hp_identity::transfer::export_state(&a.store, &a.account, &hp_crypto::SecretBytes::from_array([1; 32]), &m, &rec).unwrap();
    let pks = items.iter().filter(|i| matches!(i, StateItem::InvitePrekey { .. })).count();
    assert_eq!(pks, 0, "the single-use link's prekey seed is sent to the new device");
}
