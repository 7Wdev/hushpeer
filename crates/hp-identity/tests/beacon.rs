//! M5a §6.3: the account beacon, the manifest object and the reintroduction notice.

mod common;

use common::{Node, T0};
use hp_crypto::test_rng::TestRng;
use hp_crypto::SecretBytes;
use hp_identity::account;
use hp_identity::beacon::*;
use hp_identity::IdentityError;
use hp_wire::beacon::{AccountBeacon, ManifestObject, ManifestObjectSealed, ObjectRef, ReintroNoticePlain};
use hp_wire::presence::Anchor;
use hp_wire::{Endpoint, PrekeyRecord, SecretKey32};

fn object_of(n: &Node) -> ManifestObject {
    let (manifest, _) = account::load_manifest(&n.store, &n.account.account_id).unwrap().unwrap();
    let rec = PrekeyRecord::decode(&account::own_prekey_record(&n.store).unwrap()).unwrap();
    ManifestObject { manifest, prekeys: vec![rec] }
}

fn copy_ref(r: &ObjectRef) -> ObjectRef {
    ObjectRef { object_key: SecretKey32::from_bytes(*r.object_key.expose_secret()), object_hash: r.object_hash, piece_count: r.piece_count }
}

fn anchor(i: u8) -> Anchor {
    Anchor { endpoint: Endpoint { addr: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 198, 51, 100, i], port: 4000 + u16::from(i) }, node_key: [i; 32] }
}

const NOW_S: u64 = T0 / 1000 + 60;

#[test]
fn beacon_seals_per_epoch_and_key() {
    let mut rng = TestRng::seeded(1);
    let addr = SecretKey32::from_bytes([7; 32]);
    let r = ObjectRef { object_key: SecretKey32::from_bytes([9; 32]), object_hash: [3; 32], piece_count: 2 };
    let b = AccountBeacon { manifest_version: 1_765_000_000, object: r, anchors: vec![anchor(1), anchor(2)] };
    let e = beacon_epoch(NOW_S);
    let s1 = seal_beacon(&b, &addr, e, &mut rng).unwrap();
    let s2 = seal_beacon(&b, &addr, e, &mut rng).unwrap();
    assert_ne!(s1, s2, "a fresh nonce each publication");
    let o = open_beacon(&s1, &addr, e).unwrap();
    assert_eq!(o.manifest_version, b.manifest_version);
    assert_eq!(o.object.object_key.expose_secret(), &[9; 32]);
    assert_eq!(o.anchors.len(), 2);
    // another epoch, another addr_key, a flipped bit, a short value: all refused
    assert!(matches!(open_beacon(&s1, &addr, e + 1), Err(IdentityError::NotOpened)));
    assert!(matches!(open_beacon(&s1, &SecretKey32::from_bytes([8; 32]), e), Err(IdentityError::NotOpened)));
    let mut t = s1;
    t[100] ^= 1;
    assert!(matches!(open_beacon(&t, &addr, e), Err(IdentityError::NotOpened)));
    assert!(matches!(open_beacon(&s1[..551], &addr, e), Err(IdentityError::Wire(_))));
}

#[test]
fn the_blinded_beacon_key_is_found_from_the_address_key_set_only() {
    let mut rng = TestRng::seeded(2);
    let own = hp_identity::aks::generate(1, 1, 1, true, 0, &mut rng);
    let e = beacon_epoch(NOW_S);
    let signer = beacon_signer(&own.beacon_seed, &own.set.addr_key, e);
    let look = beacon_lookup_key(&own.set.beacon_pub, &own.set.addr_key, e).unwrap();
    assert_eq!(signer.public_key(), look, "R's item key equals the contact's lookup key");
    let msg = b"3:seqi1e1:v3:abc";
    look.verify_strict(msg, &signer.sign(msg)).unwrap();
    assert_ne!(look.as_bytes(), &own.set.beacon_pub, "BK_pub never appears on the DHT");
    assert_ne!(beacon_lookup_key(&own.set.beacon_pub, &own.set.addr_key, e + 1).unwrap(), look, "a new key each epoch");
    let other = SecretKey32::from_bytes([1; 32]);
    assert_ne!(beacon_lookup_key(&own.set.beacon_pub, &other, e).unwrap(), look, "another addr_key finds nothing");
    assert!(matches!(beacon_lookup_key(&[0; 32], &own.set.addr_key, e), Err(IdentityError::BadKey)), "a small-order key is refused");
}

#[test]
fn an_object_round_trips_and_every_check_holds() {
    let n = Node::new("beacon-obj", 3);
    let mut rng = TestRng::seeded(3);
    let id = n.account.account_id;
    let obj = object_of(&n);
    let version = obj.manifest.version;
    let s = seal_object(&obj, &id, &mut rng).unwrap();
    let bytes = s.sealed.encode().unwrap();
    assert_eq!(usize::from(s.object.piece_count), ManifestObjectSealed::piece_count(bytes.len()));

    // R's pull (nothing stored) and a contact holding an older version both accept it
    let c = check_object(&bytes, &s.object, &id, None, NOW_S).unwrap();
    assert_eq!(c.manifest.version, version);
    assert_eq!(c.manifest_bytes, account::load_manifest(&n.store, &id).unwrap().unwrap().1, "the exact signed bytes");
    assert_eq!(c.prekeys.len(), 1);
    assert_eq!(c.prekeys[0].1, account::own_prekey_record(&n.store).unwrap());
    check_object(&bytes, &s.object, &id, Some((version - 1, &[][..])), NOW_S).unwrap();
    // pieces
    let pieces = s.pieces().unwrap();
    assert_eq!(pieces.len(), usize::from(s.object.piece_count));
    check_object_pieces(&pieces, &s.object, &id, None, NOW_S).unwrap();

    // the version must be above the stored one, or equal with the very same manifest bytes
    assert!(matches!(check_object(&bytes, &s.object, &id, Some((version, &[][..])), NOW_S), Err(IdentityError::StaleVersion { .. })));
    assert!(!c.same_manifest);
    let same = check_object(&bytes, &s.object, &id, Some((version, c.manifest_bytes.as_slice())), NOW_S).unwrap();
    assert!(same.same_manifest, "a prekey update under the stored manifest");
    // another account's id: the associated data does not match
    assert!(matches!(check_object(&bytes, &s.object, &[1; 32], None, NOW_S), Err(IdentityError::NotOpened)));
    // a hash that does not match, a wrong key, a wrong piece count
    let mut r = copy_ref(&s.object);
    r.object_hash[0] ^= 1;
    assert!(matches!(check_object(&bytes, &r, &id, None, NOW_S), Err(IdentityError::NotOpened)));
    let mut r = copy_ref(&s.object);
    r.object_key = SecretKey32::from_bytes([5; 32]);
    assert!(matches!(check_object(&bytes, &r, &id, None, NOW_S), Err(IdentityError::NotOpened)));
    let mut r = copy_ref(&s.object);
    r.piece_count += 1;
    assert!(check_object(&bytes, &r, &id, None, NOW_S).is_err());
    // a tampered byte fails the hash; with the hash fixed up, it fails the AEAD
    let mut t = bytes.clone();
    t[40] ^= 1;
    assert!(matches!(check_object(&t, &s.object, &id, None, NOW_S), Err(IdentityError::NotOpened)));
    let mut r = copy_ref(&s.object);
    r.object_hash = hp_crypto::hash(&t);
    assert!(matches!(check_object(&t, &r, &id, None, NOW_S), Err(IdentityError::NotOpened)));
    // a fresh seal gives a fresh key, nonce and hash
    let s2 = seal_object(&obj, &id, &mut rng).unwrap();
    assert_ne!(s2.object.object_key.expose_secret(), s.object.object_key.expose_secret());
    assert_ne!(s2.object.object_hash, s.object.object_hash);
}

#[test]
fn a_badly_signed_prekey_record_or_a_foreign_manifest_discards_the_object() {
    let a = Node::new("beacon-a", 4);
    let b = Node::new("beacon-b", 5);
    let mut rng = TestRng::seeded(4);
    let id = a.account.account_id;
    // a prekey record with a broken signature, sealed by someone holding the object key
    let mut obj = object_of(&a);
    obj.prekeys[0].sig_dsk[10] ^= 1;
    let s = seal_object(&obj, &id, &mut rng).unwrap();
    assert!(matches!(check_object(&s.sealed.encode().unwrap(), &s.object, &id, None, NOW_S), Err(IdentityError::BadSignature)));
    // B's own valid object sealed with A's account id: B's manifest is not A's account
    let s = seal_object(&object_of(&b), &id, &mut rng).unwrap();
    assert!(matches!(check_object(&s.sealed.encode().unwrap(), &s.object, &id, None, NOW_S), Err(IdentityError::WrongAccountId)));
    // a record dated in the future
    let s = seal_object(&object_of(&a), &id, &mut rng).unwrap();
    assert!(matches!(check_object(&s.sealed.encode().unwrap(), &s.object, &id, None, T0 / 1000 - 30 * 86_400), Err(IdentityError::FromFuture)));
}

#[test]
fn object_tags_depend_on_the_key_and_index() {
    let k = SecretKey32::from_bytes([1; 32]);
    let t: Vec<_> = (0..14u8).map(|i| object_tag(&k, i)).collect();
    for (i, x) in t.iter().enumerate() {
        assert!(t[i + 1..].iter().all(|y| y != x), "distinct per index");
    }
    assert_ne!(object_tag(&SecretKey32::from_bytes([2; 32]), 0), t[0]);
    assert_eq!(object_tag(&k, 3), t[3], "deterministic");
}

#[test]
fn a_notice_opens_for_its_pair_only() {
    let mut rng = TestRng::seeded(6);
    let s = SecretBytes::<128>::random(&mut rng);
    let th = [4u8; 32];
    let secret = reintro_secret(&s, &th);
    assert_eq!(secret.expose_secret(), reintro_secret(&s, &th).expose_secret(), "both sides derive the same secret");
    assert_ne!(secret.expose_secret(), reintro_secret(&s, &[5; 32]).expose_secret(), "bound to the transcript");
    let (r_id, c_id) = ([1u8; 32], [2u8; 32]);
    let plain = ReintroNoticePlain {
        manifest_version: 1_765_000_000,
        object: ObjectRef { object_key: SecretKey32::from_bytes([9; 32]), object_hash: [3; 32], piece_count: 1 },
        anchors: vec![anchor(1)],
    };
    let n = seal_notice(&plain, &secret, &r_id, &c_id, &mut rng).unwrap();
    assert_eq!(n.encode().len(), hp_wire::consts::REINTRO_NOTICE_LEN);
    let o = open_notice(&n, &secret, &r_id, &c_id).unwrap();
    assert_eq!(o.manifest_version, plain.manifest_version);
    assert_eq!(o.object.object_key.expose_secret(), &[9; 32]);
    assert_eq!(o.anchors.len(), 1);
    // reflected to its sender, moved to another contact, another secret, tampered
    assert!(matches!(open_notice(&n, &secret, &c_id, &r_id), Err(IdentityError::NotOpened)));
    assert!(matches!(open_notice(&n, &secret, &r_id, &[3; 32]), Err(IdentityError::NotOpened)));
    assert!(matches!(open_notice(&n, &SecretKey32::from_bytes([1; 32]), &r_id, &c_id), Err(IdentityError::NotOpened)));
    let mut t = n.clone();
    t.ct[0] ^= 1;
    assert!(matches!(open_notice(&t, &secret, &r_id, &c_id), Err(IdentityError::NotOpened)));
    // a fresh nonce each time
    assert_ne!(seal_notice(&plain, &secret, &r_id, &c_id, &mut rng).unwrap().nonce, n.nonce);
}

/// The same account's object at a newer manifest version (the stored one is `old`).
fn newer_object(n: &mut Node, old: &ManifestObject) -> ManifestObject {
    let keys = n.account.aik(&n.store, &mut n.vault, &mut hp_platform::NoAuth).unwrap();
    let bytes = hp_identity::manifest::build_manifest(&keys.aik, old.manifest.devices.clone(), vec![], old.manifest.version, NOW_S, &mut n.rng).unwrap();
    let manifest = hp_wire::Manifest::decode(&bytes).unwrap();
    assert!(manifest.version > old.manifest.version);
    ManifestObject { manifest, prekeys: old.prekeys.clone() }
}

#[test]
fn a_lower_or_equal_version_from_a_beacon_a_notice_or_an_offer_never_rolls_back() {
    let mut n = Node::new("beacon-rollback", 7);
    let mut rng = TestRng::seeded(7);
    let id = n.account.account_id;
    let old = object_of(&n);
    let new = newer_object(&mut n, &old);
    let (v_old, v_new) = (old.manifest.version, new.manifest.version);
    let old_sealed = seal_object(&old, &id, &mut rng).unwrap();
    let new_sealed = seal_object(&new, &id, &mut rng).unwrap();
    // a contact holds v_new; an old object would be a rollback
    let stored = Some(v_new);
    let new_mbytes = new.manifest.encode().unwrap();
    let old_mbytes = old.manifest.encode().unwrap();
    let addr = SecretKey32::from_bytes([7; 32]);
    let e = beacon_epoch(NOW_S);

    // a stale beacon (replayed from an earlier epoch's value, or simply old): equal or lower
    for claimed in [v_old, v_new] {
        let b = AccountBeacon { manifest_version: claimed, object: copy_ref(&old_sealed.object), anchors: vec![] };
        let o = open_beacon(&seal_beacon(&b, &addr, e, &mut rng).unwrap(), &addr, e).unwrap();
        assert!(!newer_than_stored(o.manifest_version, stored), "no fetch for {claimed}");
    }
    // a replayed notice
    let secret = SecretKey32::from_bytes([3; 32]);
    let plain = ReintroNoticePlain { manifest_version: v_old, object: copy_ref(&old_sealed.object), anchors: vec![] };
    let notice = seal_notice(&plain, &secret, &id, &[2; 32], &mut rng).unwrap();
    let o = open_notice(&notice, &secret, &id, &[2; 32]).unwrap();
    assert!(!newer_than_stored(o.manifest_version, stored));
    // a beacon or notice that lies (claims v_new + 1 but points at the old object): the fetch
    // happens, and the object's own version is refused
    assert!(newer_than_stored(v_new + 1, stored));
    let old_bytes = old_sealed.sealed.encode().unwrap();
    assert!(matches!(check_object(&old_bytes, &old_sealed.object, &id, Some((v_new, new_mbytes.as_slice())), NOW_S), Err(IdentityError::StaleVersion { stored: s }) if s == v_new));
    // an Offer carries only the ObjectRef: the check after the fetch is what refuses it, also
    // at the same version
    use hp_identity::reintro::{link_binding, PairKey, Reintroducer, Responder};
    let lb = link_binding(&[9; 32]);
    let (mut r, (t, hello)) = Reintroducer::start(&secret, lb, &mut rng).unwrap();
    let (_, mut c, (t, proof)) = Responder::on_hello(&[PairKey::new(&secret)], lb, t, &hello, &mut rng).unwrap();
    let (t, offer) = r.on_proof(t, &proof, &old_sealed.object).unwrap();
    let offered = c.on_offer(t, &offer).unwrap();
    assert!(matches!(check_object(&old_bytes, &offered, &id, Some((v_new, new_mbytes.as_slice())), NOW_S), Err(IdentityError::StaleVersion { .. })));
    let new_bytes = new_sealed.sealed.encode().unwrap();
    // the same version: refused unless the manifest bytes are the stored ones (then only its
    // newer prekey records count, `same_manifest`)
    assert!(matches!(check_object(&new_bytes, &new_sealed.object, &id, Some((v_new, old_mbytes.as_slice())), NOW_S), Err(IdentityError::StaleVersion { .. })));
    assert!(check_object(&new_bytes, &new_sealed.object, &id, Some((v_new, new_mbytes.as_slice())), NOW_S).unwrap().same_manifest);
    // a fetch at the stored version only for an object other than the last one fetched
    assert!(!worth_a_fetch(v_old, &old_sealed.object.object_hash, Some((v_new, &new_sealed.object.object_hash))));
    assert!(!worth_a_fetch(v_new, &new_sealed.object.object_hash, Some((v_new, &new_sealed.object.object_hash))));
    assert!(worth_a_fetch(v_new, &old_sealed.object.object_hash, Some((v_new, &new_sealed.object.object_hash))));
    assert!(worth_a_fetch(v_new + 1, &old_sealed.object.object_hash, Some((v_new, &old_sealed.object.object_hash))));
    assert!(worth_a_fetch(1, &old_sealed.object.object_hash, None));
    // and the newer object is accepted by a contact that holds the older one, or nothing
    assert!(newer_than_stored(v_new, Some(v_old)) && newer_than_stored(v_old, None));
    assert_eq!(check_object(&new_bytes, &new_sealed.object, &id, Some((v_old, old_mbytes.as_slice())), NOW_S).unwrap().manifest.version, v_new);
}
