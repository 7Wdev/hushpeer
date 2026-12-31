//! The members of a group: tags and covers, the secret that each is addressed under, and the manifest that
//! a `Devices` names (M5b spec §3.1; layouts §1, §4.2).

mod common;

use common::{Node, T0};
use hp_crypto::group::{device_tag, door_sub, door_tag, inbox_key, secret_id};
use hp_crypto::test_rng::TestRng;
use hp_crypto::{CoverKind, SecretBytes};
use hp_identity::account;
use hp_identity::beacon::seal_object;
use hp_identity::manifest::build_manifest;
use hp_identity::members::*;
use hp_identity::IdentityError;
use hp_wire::beacon::ManifestObject;
use hp_wire::group::Located;
use hp_wire::group_op::{Devices, OpBody, OpCore};
use hp_wire::{Manifest, PrekeyRecord};

const NOW_S: u64 = T0 / 1000 + 60;

fn key(i: u8) -> SecretBytes<32> {
    SecretBytes::from_array([i; 32])
}

#[test]
fn a_tag_and_its_cover_are_one_devices_on_one_day() {
    let (a, b) = ([1; 32], [2; 32]);
    let t = device(&key(1), &a, &[5; 16], 20_000);
    assert_eq!((t.tag, t.kind, t.epoch), (device_tag(&inbox_key(&key(1), &a), &[5; 16], 20_000), CoverKind::Group, 20_000));
    let d = door(&key(1), 2, 20_000);
    assert_eq!((d.tag, d.kind), (door_tag(&door_sub(&key(1), 2), 20_000), CoverKind::Door));
    // what one covers no other uncovers: another day, device, account, secret, or the door's
    let tags = [t.tag, [0; 8], [0; 8], [0; 8], [0; 8]];
    let env = [7; 400];
    let p = t.key.cover(&tags, &env);
    assert_eq!(device(&key(1), &a, &[5; 16], 20_000).key.uncover(&tags, &p), Some(env));
    for o in [device(&key(1), &a, &[5; 16], 20_001), device(&key(1), &a, &[6; 16], 20_000), device(&key(1), &b, &[5; 16], 20_000), device(&key(2), &a, &[5; 16], 20_000), d, door(&key(1), 1, 20_000)] {
        assert!(o.tag != t.tag && o.key.uncover(&tags, &p).is_none());
    }
}

#[test]
fn a_device_is_addressed_under_the_newest_secret_it_named() {
    let l = [key(1), key(2), key(3)];
    let id = |i| secret_id(&key(i));
    assert_eq!(confirmed(&l, None, id(2)), Some(id(2)));
    assert_eq!(confirmed(&l, Some(id(2)), id(3)), Some(id(3)));
    // one that comes late, one that nobody here knows
    assert_eq!(confirmed(&l, Some(id(3)), id(1)), Some(id(3)));
    assert_eq!(confirmed(&l, Some(id(2)), id(9)), Some(id(2)));
    assert_eq!(confirmed(&l, None, id(9)), None);
    // the one that it was addressed under is gone here
    assert_eq!(confirmed(&l[1..], Some(id(1)), id(2)), Some(id(2)));
    assert_eq!(confirmed(&l[1..], Some(id(1)), id(9)), None);
}

fn op(m: &Manifest, bytes: &[u8], at: Located) -> OpCore {
    let body = Devices { with_join_key: false, manifest_hash: manifest_hash(m, bytes).unwrap(), manifest: at, devices: m.devices.iter().map(|d| (d.device_id, [1; 32])).collect(), revoked: m.revoked.clone() };
    OpCore { group_id: [6; 32], account: m.account_id, device: m.devices[0].device_id, manifest_version: m.version, at_ms: T0, parents: vec![[1; 32]], body: OpBody::Devices(body) }
}

#[test]
fn a_member_is_known_by_the_manifest_that_the_operation_names() {
    let mut n = Node::new("member-obj", 3);
    let me = n.account.account_id;
    let (stored, _) = account::load_manifest(&n.store, &me).unwrap().unwrap();
    let keys = n.account.aik(&n.store, &mut n.vault, &mut hp_platform::NoAuth).unwrap();
    let bytes = build_manifest(&keys.aik, stored.devices.clone(), vec![[9; 16]], stored.version, NOW_S, &mut n.rng).unwrap();
    let m = Manifest::decode(&bytes).unwrap();
    let rec = PrekeyRecord::decode(&account::own_prekey_record(&n.store).unwrap()).unwrap();
    let mut rng = TestRng::seeded(3);
    let s = seal_object(&ManifestObject { manifest: Manifest::decode(&bytes).unwrap(), prekeys: vec![rec] }, &me, &mut rng).unwrap();
    let sealed = s.sealed.encode().unwrap();
    let good = op(&m, &bytes, Located { object: s.object, anchors: vec![] });
    let c = check_member(&sealed, &good, None, NOW_S).unwrap();
    assert_eq!((c.manifest_bytes == bytes, c.prekeys.len()), (true, 1));

    // the same content signed again is the same manifest
    let again = build_manifest(&keys.aik, stored.devices.clone(), vec![[9; 16]], stored.version, NOW_S, &mut n.rng).unwrap();
    assert_ne!(again, bytes);
    assert!(is_named_by(&Manifest::decode(&again).unwrap(), &again, &good));

    // whatever the operation says otherwise, it has no effect
    let with = |f: &dyn Fn(&mut OpCore, &mut Devices)| {
        let mut o = op(&m, &bytes, Located { object: clone_ref(&good), anchors: vec![] });
        let OpBody::Devices(mut d) = std::mem::replace(&mut o.body, OpBody::Accept { offer: [0; 32] }) else { unreachable!() };
        f(&mut o, &mut d);
        o.body = OpBody::Devices(d);
        o
    };
    assert!(check_member(&sealed, &with(&|_, _| ()), None, NOW_S).is_ok());
    #[allow(clippy::type_complexity)]
    let lies: [&dyn Fn(&mut OpCore, &mut Devices); 6] = [
        &|o, _| o.manifest_version += 1,
        &|_, d| d.manifest_hash[0] ^= 1,
        &|_, d| d.revoked.clear(),
        &|_, d| d.revoked = vec![[8; 16]],
        &|_, d| d.devices.push(([0xFE; 16], [1; 32])),
        &|_, d| d.devices[0].0[0] ^= 1,
    ];
    for f in lies {
        assert!(matches!(check_member(&sealed, &with(f), None, NOW_S), Err(IdentityError::InvalidInput(_))));
    }
    // another account's object isn't even opened, and no other operation names one
    assert!(matches!(check_member(&sealed, &with(&|o, _| o.account = [3; 32]), None, NOW_S), Err(IdentityError::NotOpened)));
    let mut o = with(&|_, _| ());
    o.body = OpBody::Accept { offer: [0; 32] };
    assert!(matches!(check_member(&sealed, &o, None, NOW_S), Err(IdentityError::InvalidInput(_))) && !is_named_by(&m, &bytes, &o));
}

fn clone_ref(o: &OpCore) -> hp_wire::beacon::ObjectRef {
    let OpBody::Devices(d) = &o.body else { panic!() };
    let r = &d.manifest.object;
    hp_wire::beacon::ObjectRef { object_key: hp_wire::SecretKey32::from_bytes(*r.object_key.expose_secret()), object_hash: r.object_hash, piece_count: r.piece_count }
}
