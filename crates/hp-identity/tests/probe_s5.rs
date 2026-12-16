//! Stand-in's review probes for step 5. Each asserts what should hold; a failure confirms a finding.
mod common;
use common::*;
use hp_crypto::test_rng::TestRng;
use hp_identity::account;
use hp_identity::manifest::build_manifest;
use hp_platform::NoAuth;
use hp_store::sql::params;
use hp_wire::DeviceEntry;


fn second_device(a: &mut Node, seed: u64) -> DeviceEntry {
    let d = hp_identity::keys::DeviceKeys::generate(&mut TestRng::seeded(seed), &[]);
    let dev = DeviceEntry { device_id: d.device_id, dsk_pub: Box::new(*d.dsk.verifying_key().as_bytes()), dik_pub: Box::new(*d.dik.public_key().as_bytes()), added_at: 1 };
    let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    let (cur, _) = account::load_manifest(&a.store, &a.account.account_id).unwrap().unwrap();
    let m = build_manifest(&keys.aik, vec![a.account.device_entry(1), dev.clone()], vec![], cur.version, 1, &mut a.rng).unwrap();
    account::accept_manifest(&mut a.store, &m, Some(&a.account.account_id), T0).unwrap();
    dev
}

/// A contact drops a device (lost or stolen) from its manifest: what is queued for it must go too.
#[test]
fn q3_nothing_stays_queued_for_a_dropped_device() {
    let mut a = Node::new("q3-a", 305);
    let mut b = Node::new("q3-b", 306);
    let x = second_device(&mut b, 307);
    let bid = b.account.account_id;
    let (cur, bytes) = account::load_manifest(&b.store, &bid).unwrap().unwrap();
    account::accept_manifest(&mut a.store, &bytes, Some(&bid), T0).unwrap();
    for (d, n) in [(b.account.device.device_id, 1u8), (x.device_id, 2)] {
        a.store
            .conn()
            .execute("INSERT INTO outbox (envelope, to_account, to_device, created_ms, kind, expiry_ms) VALUES (?1, ?2, ?3, 5, 0, 99)", params![&[n; 408][..], &bid[..], &d[..]])
            .unwrap();
    }
    let keys = b.account.aik(&b.store, &mut b.vault, &mut NoAuth).unwrap();
    let m = hp_identity::manifest::revoke_device(&keys.aik, &cur, &x.device_id, T0 / 1000, &mut b.rng).unwrap();
    account::accept_manifest(&mut a.store, &m, Some(&bid), T0).unwrap();
    let n = |d: &[u8; 16]| -> i64 { a.store.conn().query_row("SELECT count(*) FROM outbox WHERE to_device = ?1", [&d[..]], |r| r.get(0)).unwrap() };
    assert_eq!(n(&b.account.device.device_id), 1, "the device that stays keeps its queue");
    assert_eq!(n(&x.device_id), 0, "messages are still queued for the dropped device");
}
