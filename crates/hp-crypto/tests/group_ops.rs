//! Operations of a group with real keys and the bytes of `hp-wire`: a copy of somebody's operation
//! that is signed with another key is another operation (M5b layouts §4.1; orch, 8217531303).

use hp_crypto::group::{join_key, op_hash, op_key_hash};
use hp_crypto::labels::{SIG_GROUP_JOIN, SIG_GROUP_OP};
use hp_crypto::test_rng::TestRng;
use hp_crypto::{HybridSignature, HybridSigningKey, HybridVerifyingKey, SecretBytes};
use hp_wire::beacon::ObjectRef;
use hp_wire::group::Located;
use hp_wire::group_op::*;
use hp_wire::SecretKey32;

fn pair(seed: u8) -> HybridSigningKey {
    join_key(&SecretBytes::from_array([seed; 32]))
}

fn hash_of(k: &HybridSigningKey) -> [u8; 32] {
    op_key_hash(k.verifying_key().as_bytes())
}

fn core(body: OpBody) -> OpCore {
    OpCore { group_id: [1; 32], account: [2; 32], device: [3; 16], manifest_version: 1, at_ms: 5, parents: vec![[4; 32]], body }
}

fn first_devices() -> OpCore {
    let manifest = Located { object: ObjectRef { object_key: SecretKey32::from_bytes([5; 32]), object_hash: [6; 32], piece_count: 1 }, anchors: vec![] };
    core(OpBody::Devices(Devices { with_join_key: true, manifest_hash: [7; 32], manifest, devices: vec![([3; 16], [8; 32])], revoked: vec![] }))
}

/// Signs `core` as its author would, with whichever keys: the whole operation's bytes.
fn sign(core: OpCore, own: &HybridSigningKey, join: Option<&HybridSigningKey>) -> Vec<u8> {
    let h = op_hash(&core.encode().unwrap(), &hash_of(own), join.map(hash_of).as_ref());
    let mut rng = TestRng::seeded(1);
    let mut signed = |k: &HybridSigningKey, label| Signed { key: Box::new(*k.verifying_key().as_bytes()), signature: Box::new(*k.sign(label, &h, &mut rng).unwrap().as_bytes()) };
    let (own, join) = (signed(own, &SIG_GROUP_OP), join.map(|j| signed(j, &SIG_GROUP_JOIN)));
    Operation { core, signed: own, join }.encode().unwrap()
}

/// What a receiver does with the bytes: the operation's hash, once its signatures hold.
fn open(bytes: &[u8]) -> Option<[u8; 32]> {
    let op = Operation::decode(bytes).unwrap();
    let join_hash = op.join.as_ref().map(|j| op_key_hash(&j.key));
    let h = op_hash(before_key(bytes).unwrap(), &op_key_hash(&op.signed.key), join_hash.as_ref());
    let holds = |s: &Signed, label| {
        let key = HybridVerifyingKey::from_bytes(&s.key).unwrap();
        key.verify(label, &h, &HybridSignature::from_bytes(&s.signature)).is_ok()
    };
    (holds(&op.signed, &SIG_GROUP_OP) && op.join.as_ref().is_none_or(|j| holds(j, &SIG_GROUP_JOIN))).then_some(h)
}

fn remove() -> OpCore {
    core(OpBody::Remove { account: [9; 32], keeps_coming: false, had_left: false, cutoffs: Cutoffs::default() })
}

#[test]
fn a_copy_under_another_key_is_another_operation() {
    let (owner, mallory) = (pair(1), pair(2));
    let real = sign(remove(), &owner, None);
    let copy = sign(remove(), &mallory, None);
    // the same fields, and both signatures hold
    assert_eq!(before_key(&real), before_key(&copy));
    let (a, b) = (open(&real).unwrap(), open(&copy).unwrap());
    assert_ne!(a, b);
    // her key beside the owner's signature, or the owner's beside hers, holds for nothing
    let mut mixed = Operation::decode(&real).unwrap();
    mixed.signed.key = Operation::decode(&copy).unwrap().signed.key;
    assert_eq!(open(&mixed.encode().unwrap()), None);
    let mut mixed = Operation::decode(&copy).unwrap();
    mixed.signed.key = Operation::decode(&real).unwrap().signed.key;
    assert_eq!(open(&mixed.encode().unwrap()), None);
}

#[test]
fn a_first_devices_under_another_join_key_is_another_operation() {
    let (own, join, other) = (pair(1), pair(3), pair(4));
    let real = sign(first_devices(), &own, Some(&join));
    let copy = sign(first_devices(), &own, Some(&other));
    assert_eq!(before_key(&real), before_key(&copy));
    assert_ne!(open(&real).unwrap(), open(&copy).unwrap());
    // another's join key and its signature put into the real one: the author's signature no longer holds
    let mut mixed = Operation::decode(&real).unwrap();
    mixed.join = Operation::decode(&copy).unwrap().join;
    assert_eq!(open(&mixed.encode().unwrap()), None);
}

/// `Create`'s hash is the group's id, so the id holds the founder's key.
#[test]
fn a_group_has_one_founder() {
    let create = || OpCore {
        group_id: [0; 32],
        parents: vec![],
        ..core(OpBody::Create { nonce: [1; 16], who_may_write: Who::All, who_may_add: Who::All, timer_s: 0, name: GroupText("x".into()), description: GroupText::default(), picture: None })
    };
    assert_ne!(open(&sign(create(), &pair(1), None)).unwrap(), open(&sign(create(), &pair(2), None)).unwrap());
}

/// A log without keys and signatures says every operation's hash, and one that lies about a key says
/// another.
#[test]
fn a_log_without_keys_gives_the_same_hashes() {
    let (own, join) = (pair(1), pair(3));
    for (core, bytes, j) in [(remove(), sign(remove(), &own, None), None), (first_devices(), sign(first_devices(), &own, Some(&join)), Some(hash_of(&join)))] {
        let log = encode_log(&[LogEntry { op_key_hash: hash_of(&own), join_key_hash: j, core }]).unwrap();
        let e = decode_log(&log).unwrap().remove(0);
        let fields = e.core.encode().unwrap();
        assert_eq!(Some(op_hash(&fields, &e.op_key_hash, e.join_key_hash.as_ref())), open(&bytes));
        assert_ne!(Some(op_hash(&fields, &hash_of(&pair(2)), e.join_key_hash.as_ref())), open(&bytes));
    }
}
