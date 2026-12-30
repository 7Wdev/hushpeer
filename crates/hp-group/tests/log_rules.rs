//! What the vectors don't say: keys, cut-offs, waiting for parents, and what holds in any history.

use std::collections::BTreeSet;

use hp_crypto::test_rng::TestRng;
use hp_group::log::{
    AccountId, Added, Body, Cutoffs, DeviceId, Hearing, Inserted, KeyHash, Keys, Level, Log, Op, OpHash, Reason, Refused, Role, Verdict, Who,
    WAITING_BYTES_MAX, WAITING_MAX,
};
use rand_core::Rng;

fn id(c: char) -> AccountId {
    [c as u8; 32]
}

fn dev(c: char, n: u8) -> DeviceId {
    let mut d = [c as u8; 16];
    d[15] = n;
    d
}

/// The true key of a device.
fn key(d: &DeviceId) -> KeyHash {
    hp_crypto::kdf::hash(d)
}

/// What an app knows that has a session with every device.
struct AllKnown;

impl Keys for AllKnown {
    fn said(&self, _: &AccountId, d: &DeviceId) -> Option<KeyHash> {
        Some(key(d))
    }

    fn in_manifest(&self, _: &AccountId, _: &DeviceId) -> bool {
        true
    }

    fn manifest_agrees(&self, _: &OpHash) -> bool {
        true
    }
}

fn add(who: impl IntoIterator<Item = AccountId>) -> Body {
    Body::Add { people: who.into_iter().map(|account| Added { account, join_key: [0; 32] }).collect() }
}

fn revoke(d: DeviceId) -> Body {
    Body::Devices { keys: vec![], revoked: vec![d], join_key: None }
}

/// A history under construction. Operations are named by their hash; the last byte counts.
struct Made {
    ops: Vec<Op>,
}

impl Made {
    fn new(write: Who, add: Who) -> (Made, OpHash) {
        let mut m = Made { ops: Vec::new() };
        let h = m.op('O', 1, &[], Body::Create { write, add, timer_s: 0, picture: false });
        (m, h)
    }

    fn op(&mut self, by: char, d: u8, parents: &[OpHash], body: Body) -> OpHash {
        let n = self.ops.len() as u32;
        let mut hash = [0; 32];
        // scattered, so that the order of the hashes says nothing about the history
        hash[..4].copy_from_slice(&n.wrapping_mul(2_654_435_761).to_be_bytes());
        hash[28..].copy_from_slice(&n.to_be_bytes());
        self.ops.push(Op { hash, account: id(by), device: dev(by, d), key: key(&dev(by, d)), parents: parents.to_vec(), body });
        hash
    }

    fn add(&mut self, by: char, d: u8, parents: &[OpHash], who: &str) -> OpHash {
        self.op(by, d, parents, add(who.chars().map(id)))
    }

    fn log(&self) -> Log {
        let mut log = Log::new(self.ops[0].clone()).unwrap();
        for op in &self.ops[1..] {
            assert!(matches!(log.insert(op.clone(), 1), Ok(Inserted::Joined(_))));
        }
        log
    }
}

fn promote(x: char) -> Body {
    Body::Promote { account: id(x), keys: vec![] }
}

fn remove(x: char, c: &[(char, u8, u64)]) -> Body {
    Body::Remove { account: id(x), cutoffs: cut(c) }
}

fn leave(c: &[(char, u8, u64)]) -> Body {
    Body::Leave { cutoffs: cut(c) }
}

fn demote(x: char, c: &[(char, u8, u64)]) -> Body {
    Body::Demote { account: id(x), keys: vec![], cutoffs: cut(c) }
}

fn mute(x: char, c: &[(char, u8, u64)]) -> Body {
    Body::Mute { account: id(x), cutoffs: cut(c) }
}

fn unmute(x: char, c: &[(char, u8, u64)]) -> Body {
    Body::Unmute { account: id(x), cutoffs: cut(c) }
}

fn write(who: Who, c: &[(char, u8, u64)]) -> Body {
    Body::SetPolicy { write: Some(who), add: None, cutoffs: cut(c) }
}

/// Stands in for `DERIVE(GROUP_CUT, …)`.
fn cut_id(salt: &[u8; 8], a: &AccountId, d: &DeviceId) -> [u8; 8] {
    let h = hp_crypto::kdf::hash(&[&salt[..], a, d].concat());
    h[..8].try_into().unwrap()
}

fn cut(c: &[(char, u8, u64)]) -> Cutoffs {
    let salt = [c.len() as u8; 8];
    let mut counters: Vec<_> = c.iter().map(|&(a, d, s)| (cut_id(&salt, &id(a), &dev(a, d)), s)).collect();
    counters.sort_unstable();
    Cutoffs { salt, counters }
}

fn hears(log: &Log, a: char, d: u8, seqs: &[u64]) -> Vec<Hearing> {
    let j = log.judge(&AllKnown);
    seqs.iter().map(|&s| j.hears(&id(a), &dev(a, d), s, cut_id)).collect()
}

fn role(log: &Log, x: char) -> Option<Role> {
    log.judge(&AllKnown).state().people.get(&id(x)).map(|p| p.role)
}

use Hearing::{Cut, Heard, Late};

// ---- cut-offs (§6.5) ----

#[test]
fn a_mute_cuts_off_what_is_above_it_for_every_device() {
    let (mut m, c) = Made::new(Who::All, Who::Admins);
    let a = m.add('O', 1, &[c], "M");
    let mu = m.op('O', 1, &[a], mute('M', &[('M', 1, 5)]));
    // a device that isn't on the list has 0: one that is linked after the mute is muted, too
    assert_eq!(hears(&m.log(), 'M', 1, &[1, 5, 6]), [Heard, Heard, Cut]);
    assert_eq!(hears(&m.log(), 'M', 2, &[1]), [Cut]);
    assert_eq!(hears(&m.log(), 'O', 1, &[1, 999]), [Heard, Heard]);
    assert_eq!(hears(&m.log(), 'X', 1, &[1]), [Late]);

    // what was written while muted stays away after the end of the mute
    m.op('O', 1, &[mu], unmute('M', &[('M', 1, 9), ('M', 2, 3)]));
    assert_eq!(hears(&m.log(), 'M', 1, &[5, 6, 9, 10]), [Heard, Cut, Cut, Heard]);
    assert_eq!(hears(&m.log(), 'M', 2, &[1, 3, 4]), [Cut, Cut, Heard]);
}

#[test]
fn an_unmute_ends_only_the_mutes_that_it_has_seen() {
    let (mut m, c) = Made::new(Who::All, Who::Admins);
    let a = m.add('O', 1, &[c], "M");
    let m1 = m.op('O', 1, &[a], mute('M', &[('M', 1, 5)]));
    m.op('O', 1, &[m1], unmute('M', &[('M', 1, 7)]));
    m.op('O', 2, &[m1], mute('M', &[('M', 1, 8)]));
    assert!(m.log().judge(&AllKnown).state().people[&id('M')].muted);
    assert_eq!(hears(&m.log(), 'M', 1, &[5, 6, 8, 9]), [Heard, Cut, Heard, Cut]);
}

#[test]
fn a_mute_that_does_not_count_cuts_nothing_off() {
    let (mut m, c) = Made::new(Who::All, Who::Admins);
    let a = m.add('O', 1, &[c], "AM");
    let p = m.op('O', 1, &[a], promote('A'));
    m.op('A', 1, &[p], mute('M', &[('M', 1, 5)]));
    assert_eq!(hears(&m.log(), 'M', 1, &[6]), [Cut]);
    m.op('O', 1, &[p], promote('M')); // beside it, and the owner's word goes first
    assert_eq!(hears(&m.log(), 'M', 1, &[6]), [Heard]);
}

#[test]
fn a_removed_member_is_heard_up_to_the_cut_off() {
    let (mut m, c) = Made::new(Who::All, Who::Admins);
    let a = m.add('O', 1, &[c], "M");
    let r = m.op('O', 1, &[a], remove('M', &[('M', 1, 5)]));
    assert_eq!(hears(&m.log(), 'M', 1, &[5, 6]), [Heard, Cut]);
    // in again. An `Add` has no counters, so all is heard from the cut-off on
    m.add('O', 1, &[r], "M");
    assert_eq!(hears(&m.log(), 'M', 1, &[5, 6]), [Heard, Heard]);
}

#[test]
fn a_mute_ends_with_a_removal_but_its_gap_stays() {
    let (mut m, c) = Made::new(Who::All, Who::Admins);
    let a = m.add('O', 1, &[c], "M");
    let mu = m.op('O', 1, &[a], mute('M', &[('M', 1, 5)]));
    let r = m.op('O', 1, &[mu], remove('M', &[('M', 1, 8)]));
    m.add('O', 1, &[r], "M");
    assert_eq!(hears(&m.log(), 'M', 1, &[5, 6, 8, 9]), [Heard, Cut, Cut, Heard]);
}

/// The one who leaves lists their own devices, so a goodbye that comes after the `Leave` is shown.
#[test]
fn who_left_is_heard_up_to_what_they_said() {
    let (mut m, c) = Made::new(Who::All, Who::Admins);
    let a = m.add('O', 1, &[c], "M");
    let l = m.op('M', 1, &[a], leave(&[('M', 1, 7)]));
    assert_eq!(hears(&m.log(), 'M', 1, &[7, 8]), [Heard, Cut]);
    assert_eq!(hears(&m.log(), 'M', 2, &[1]), [Cut]);
    // whoever names too high a counter is ended by a Remove: the lower of two lists counts
    m.op('O', 1, &[l], remove('M', &[('M', 1, 5)]));
    assert_eq!(hears(&m.log(), 'M', 1, &[5, 6]), [Heard, Cut]);
}

#[test]
fn a_leave_ends_a_mute_too() {
    let (mut m, c) = Made::new(Who::All, Who::Admins);
    let a = m.add('O', 1, &[c], "M");
    let mu = m.op('O', 1, &[a], mute('M', &[('M', 1, 5)]));
    let l = m.op('M', 1, &[mu], leave(&[('M', 1, 8)]));
    m.add('O', 1, &[l], "M");
    assert_eq!(hears(&m.log(), 'M', 1, &[5, 6, 8, 9]), [Heard, Cut, Cut, Heard]);
}

#[test]
fn a_revoked_device_is_late_and_not_cut_off() {
    let (mut m, c) = Made::new(Who::All, Who::Admins);
    let a = m.add('O', 1, &[c], "N");
    m.op('N', 2, &[a], revoke(dev('N', 1)));
    assert_eq!(hears(&m.log(), 'N', 1, &[1]), [Late]);
    assert_eq!(hears(&m.log(), 'N', 2, &[1]), [Heard]);
}

#[test]
fn a_read_only_group() {
    let (mut m, c) = Made::new(Who::All, Who::Admins);
    let a = m.add('O', 1, &[c], "AM");
    let p = m.op('O', 1, &[a], promote('A'));
    let ro = m.op('O', 1, &[p], write(Who::Admins, &[('M', 1, 5)]));
    let n = m.add('O', 1, &[ro], "N");
    assert_eq!(hears(&m.log(), 'M', 1, &[5, 6]), [Heard, Cut]);
    assert_eq!(hears(&m.log(), 'N', 1, &[1]), [Cut]);
    assert_eq!(hears(&m.log(), 'A', 1, &[1, 99]), [Heard, Heard]);
    assert_eq!(hears(&m.log(), 'O', 1, &[99]), [Heard]);
    let open = m.op('O', 1, &[n], write(Who::All, &[('M', 1, 9)]));
    assert_eq!(hears(&m.log(), 'M', 1, &[5, 6, 9, 10]), [Heard, Cut, Cut, Heard]);
    assert_eq!(hears(&m.log(), 'N', 1, &[1]), [Heard]);
    // closed again beside the opening: the stricter one, and its own cut-off
    m.op('O', 2, &[n], write(Who::Admins, &[('M', 1, 12)]));
    assert_eq!(m.log().judge(&AllKnown).state().write, Who::Admins);
    assert_eq!(hears(&m.log(), 'M', 1, &[6, 9, 10, 12, 13]), [Cut, Cut, Heard, Heard, Cut]);
    let _ = open;
}

/// The list of a `SetPolicy` leaves the admins out, so it says nothing about an admin who loses the
/// role later. The operation that takes the role does.
#[test]
fn an_admin_who_loses_the_role_in_a_read_only_group() {
    let (mut m, c) = Made::new(Who::All, Who::Admins);
    let a = m.add('O', 1, &[c], "A");
    let p = m.op('O', 1, &[a], promote('A'));
    let ro = m.op('O', 1, &[p], write(Who::Admins, &[]));
    let d = m.op('O', 1, &[ro], demote('A', &[('A', 1, 5)]));
    assert_eq!(hears(&m.log(), 'A', 1, &[1, 5, 6]), [Heard, Heard, Cut]);
    // open again, and what was written in between stays unheard
    m.op('O', 1, &[d], write(Who::All, &[('A', 1, 8)]));
    assert_eq!(hears(&m.log(), 'A', 1, &[5, 6, 8, 9]), [Heard, Cut, Cut, Heard]);
}

/// Neither has seen the other: the `SetPolicy` took A for an admin, the other one the group for open.
#[test]
fn the_role_goes_while_the_group_becomes_read_only() {
    let (mut m, c) = Made::new(Who::All, Who::Admins);
    let a = m.add('O', 1, &[c], "A");
    let p = m.op('O', 1, &[a], promote('A'));
    m.op('O', 1, &[p], write(Who::Admins, &[]));
    m.op('O', 2, &[p], demote('A', &[('A', 1, 5)]));
    assert_eq!(hears(&m.log(), 'A', 1, &[5, 6]), [Heard, Cut]);
}

/// In a group that is open the loss of the role closes nothing, not even once the group is read-only.
#[test]
fn the_loss_of_the_role_alone_closes_nothing() {
    let (mut m, c) = Made::new(Who::All, Who::Admins);
    let a = m.add('O', 1, &[c], "A");
    let p = m.op('O', 1, &[a], promote('A'));
    let d = m.op('O', 1, &[p], demote('A', &[('A', 1, 5)]));
    assert_eq!(hears(&m.log(), 'A', 1, &[6]), [Heard]);
    m.op('O', 1, &[d], write(Who::Admins, &[('A', 1, 10)]));
    assert_eq!(hears(&m.log(), 'A', 1, &[6, 10, 11]), [Heard, Heard, Cut]);
}

#[test]
fn only_the_last_loss_of_the_role_counts() {
    let (mut m, c) = Made::new(Who::All, Who::Admins);
    let a = m.add('O', 1, &[c], "A");
    let p = m.op('O', 1, &[a], promote('A'));
    let ro = m.op('O', 1, &[p], write(Who::Admins, &[]));
    let d = m.op('O', 1, &[ro], demote('A', &[('A', 1, 5)]));
    let p2 = m.op('O', 1, &[d], promote('A'));
    assert_eq!(hears(&m.log(), 'A', 1, &[6]), [Heard]);
    m.op('O', 1, &[p2], demote('A', &[('A', 1, 9)]));
    assert_eq!(hears(&m.log(), 'A', 1, &[6, 9, 10]), [Heard, Heard, Cut]);
}

/// The `SetPolicy` took X for an admin, and the promotion is lost beside a word of the owner's. So
/// no list says anything about X, who may not write: nothing new is taken, and what is there stays.
#[test]
fn whoever_was_an_admin_by_a_promotion_that_is_lost_is_late() {
    let (mut m, c) = Made::new(Who::All, Who::Admins);
    let a = m.add('O', 1, &[c], "BX");
    let b = m.op('O', 1, &[a], promote('B'));
    let p = m.op('B', 1, &[b], promote('X'));
    m.op('O', 1, &[p], write(Who::Admins, &[]));
    m.op('O', 2, &[b], unmute('X', &[]));
    assert_eq!(role(&m.log(), 'X'), Some(Role::Member));
    assert_eq!(hears(&m.log(), 'X', 1, &[1]), [Late]);
}

/// An admin of a read-only group who is removed and added again is a member, and may not write.
/// Nothing but the `Remove` says from where on.
#[test]
fn an_admin_who_was_removed_and_is_in_again_may_not_write_in_a_read_only_group() {
    let (mut m, c) = Made::new(Who::All, Who::Admins);
    let a = m.add('O', 1, &[c], "A");
    let p = m.op('O', 1, &[a], promote('A'));
    let ro = m.op('O', 1, &[p], write(Who::Admins, &[]));
    let r = m.op('O', 1, &[ro], remove('A', &[('A', 1, 5)]));
    m.add('O', 1, &[r], "A");
    assert_eq!(hears(&m.log(), 'A', 1, &[5, 6]), [Heard, Cut]);
}

#[test]
fn a_group_that_begins_read_only() {
    let (mut m, c) = Made::new(Who::Admins, Who::Admins);
    m.add('O', 1, &[c], "M");
    assert_eq!(hears(&m.log(), 'M', 1, &[1]), [Cut]);
    assert_eq!(hears(&m.log(), 'O', 1, &[1]), [Heard]);
}

// ---- keys (layouts §4.3); the histories with keys are in log_vectors.rs ----

/// What an app knows beside the log: sessions, the devices in each manifest, and the `Devices`
/// whose manifest isn't here or says something else.
#[derive(Default)]
struct App {
    said: Vec<(DeviceId, KeyHash)>,
    not_named: Vec<DeviceId>,
    no_manifest: Vec<OpHash>,
}

impl Keys for App {
    fn said(&self, _: &AccountId, d: &DeviceId) -> Option<KeyHash> {
        self.said.iter().find(|(e, _)| e == d).map(|(_, k)| *k)
    }

    fn in_manifest(&self, _: &AccountId, d: &DeviceId) -> bool {
        !self.not_named.contains(d)
    }

    fn manifest_agrees(&self, h: &OpHash) -> bool {
        !self.no_manifest.contains(h)
    }
}

const JOIN: KeyHash = [0x4a; 32];

/// O adds M with a join key, and M's first `Devices` lists both devices of M, with these keys.
fn newcomer(keys: [KeyHash; 2]) -> (Made, OpHash, OpHash) {
    let (mut m, c) = Made::new(Who::All, Who::All);
    let a = m.op('O', 1, &[c], Body::Add { people: vec![Added { account: id('M'), join_key: JOIN }] });
    let d = m.op('M', 1, &[a], Body::Devices { keys: vec![(dev('M', 1), keys[0]), (dev('M', 2), keys[1])], revoked: vec![], join_key: Some(JOIN) });
    m.ops.last_mut().unwrap().key = keys[0];
    (m, a, d)
}

/// Made-up keys, for the times.
fn key_no(i: usize) -> KeyHash {
    let mut k = [7; 32];
    k[..8].copy_from_slice(&(i as u64).to_be_bytes());
    k
}

fn trues(c: char) -> [KeyHash; 2] {
    [key(&dev(c, 1)), key(&dev(c, 2))]
}

#[test]
fn a_newcomer_is_known_by_the_join_key_once_the_manifest_is_here() {
    let (mut m, _, d) = newcomer(trues('M'));
    let z = m.add('M', 2, &[d], "Z");
    let log = m.log();
    let j = log.judge(&App::default());
    assert_eq!(j.verdict(&z), Some(Verdict::Stands(Level::Member)));
    let both = [(dev('M', 1), trues('M')[0]), (dev('M', 2), trues('M')[1])];
    assert_eq!(j.keys_of(&id('M')), both);
    assert_eq!(j.keys_of(&id('Z')), []);
    // without the manifest that goes with it the `Devices` does nothing, and nothing by M counts
    let j = log.judge(&App { no_manifest: vec![d], ..App::default() });
    assert_eq!(j.verdict(&d), Some(Verdict::NoEffect));
    assert_eq!(j.verdict(&z), Some(Verdict::NoEffect));
    assert_eq!(j.keys_of(&id('M')), []);
    // a key for a device that the manifest doesn't name counts for nothing
    let j = log.judge(&App { not_named: vec![dev('M', 2)], ..App::default() });
    assert_eq!(j.verdict(&z), Some(Verdict::NoEffect));
    assert_eq!(j.keys_of(&id('M')), &both[..1]);
}

/// Whoever has the key of a device for this group, and not the account's, revokes nothing with it.
#[test]
fn a_revocation_needs_the_manifest_too() {
    let (mut m, _, d) = newcomer(trues('M'));
    let z = m.add('M', 1, &[d], "Z");
    let r = m.op('M', 2, &[d], revoke(dev('M', 1)));
    let log = m.log();
    assert_eq!(log.judge(&App::default()).verdict(&z), Some(Verdict::Void(Reason::Revoked)));
    let j = log.judge(&App { no_manifest: vec![r], ..App::default() });
    assert_eq!(j.verdict(&z), Some(Verdict::Stands(Level::Member)));
    assert_eq!(j.verdict(&r), Some(Verdict::NoEffect));
    assert_eq!(j.keys_of(&id('M')).len(), 2);
}

/// The adder signs for the newcomer. A session with one device ends all of that list, and the
/// other device is heard once there's a session with it, too.
#[test]
fn a_session_ends_a_false_list() {
    let (mut m, _, d) = newcomer([[1; 32], [2; 32]]);
    let z = m.add('M', 1, &[d], "Z");
    m.ops.last_mut().unwrap().key = [1; 32];
    let y = m.add('M', 1, &[d], "Y");
    let log = m.log();
    let stands = |app: &App, h| matches!(log.judge(app).verdict(&h), Some(Verdict::Stands(_)));
    assert!(stands(&App::default(), z) && !stands(&App::default(), y));
    let one = |n: u8| App { said: vec![(dev('M', n), trues('M')[n as usize - 1])], ..App::default() };
    assert!(!stands(&one(1), z) && stands(&one(1), y));
    assert!(!stands(&one(2), z) && !stands(&one(2), y));
    assert_eq!(log.judge(&one(2)).keys_of(&id('M')), [(dev('M', 2), trues('M')[1])]);
}

/// Two lists with one join key: the first that came counts, and another device has to be told.
#[test]
fn which_devices_came_first_is_handed_on() {
    let (mut m, a, d) = newcomer(trues('M'));
    let e = m.op('M', 1, &[a], Body::Devices { keys: vec![(dev('M', 1), [1; 32])], revoked: vec![], join_key: Some(JOIN) });
    m.ops.last_mut().unwrap().key = [1; 32];
    let log = m.log();
    assert_eq!(log.devices_in_order(), [d, e]);
    let first = |log: &Log| log.judge(&App::default()).keys_of(&id('M'))[0].1;
    assert_eq!(first(&log), trues('M')[0]);
    let mut other = Log::new(m.ops[0].clone()).unwrap();
    for h in [3, 1, 2] {
        other.insert(m.ops[h].clone(), 1).unwrap();
    }
    assert_eq!(first(&other), [1; 32]);
    other.take_over(vec![], log.devices_in_order());
    assert_eq!(first(&other), trues('M')[0]);
    assert_eq!(other.devices_in_order(), [d, e]);
}

impl Made {
    /// With a key that isn't the device's.
    fn forged(&mut self, by: char, d: u8, k: u8, parents: &[OpHash], body: Body) -> OpHash {
        let h = self.op(by, d, parents, body);
        self.ops.last_mut().unwrap().key = [k; 32];
        h
    }
}

fn admin(x: char, keys: [KeyHash; 2]) -> Body {
    Body::Promote { account: id(x), keys: vec![(dev(x, 1), keys[0]), (dev(x, 2), keys[1])] }
}

/// Two lists for one admin, beside each other. The owner's counts and an admin's doesn't, and an
/// admin's makes nothing void that is beside it (5(f)).
#[test]
fn the_owners_list_goes_before_an_admins() {
    let (mut m, _, d) = newcomer(trues('M'));
    let a = m.add('O', 1, &[d], "AX");
    let pa = m.op('O', 1, &[a], admin('A', trues('A')));
    let by_owner = m.op('O', 1, &[pa], admin('M', trues('M')));
    let by_admin = m.op('A', 1, &[pa], admin('M', [[1; 32], [2; 32]]));
    let after_both = m.forged('M', 1, 1, &[by_owner, by_admin], mute('X', &[]));
    let beside = m.op('M', 1, &[by_owner], remove('X', &[]));
    let log = m.log();
    let j = log.judge(&App::default());
    assert_eq!(j.verdict(&after_both), Some(Verdict::NoEffect));
    assert_eq!(j.verdict(&beside), Some(Verdict::Stands(Level::Admin)));
    // the other way round the owner's does
    let (mut m, _, d) = newcomer(trues('M'));
    let a = m.add('O', 1, &[d], "AX");
    let pa = m.op('O', 1, &[a], admin('A', trues('A')));
    let by_admin = m.op('A', 1, &[pa], admin('M', [[1; 32], [2; 32]]));
    let false_act = m.forged('M', 1, 1, &[by_admin], remove('X', &[]));
    assert_eq!(m.log().judge(&App::default()).verdict(&false_act), Some(Verdict::Stands(Level::Admin)));
    m.op('O', 1, &[pa], admin('M', trues('M')));
    assert_eq!(m.log().judge(&App::default()).verdict(&false_act), Some(Verdict::Void(Reason::KeyReplaced)));
}

/// "What was before X was last out counts no longer", for an owner of before and for somebody who
/// was added three times.
#[test]
fn after_a_removal_only_the_last_join_key_counts() {
    let (mut m, _, d) = newcomer(trues('M'));
    let t = m.op('O', 1, &[d], Body::TransferOwner { to: id('M'), keys: vec![(dev('M', 1), trues('M')[0])] });
    let mut tip = m.op('M', 1, &[t], Body::Accept { offer: t });
    for n in [1, 2] {
        // the owner removes O and adds them again, each time with another key for O's device
        let r = m.op('M', 1, &[tip], remove('O', &[]));
        let join_key = [0x40 + n; 32];
        let a = m.op('M', 1, &[r], Body::Add { people: vec![Added { account: id('O'), join_key }] });
        tip = m.forged('O', 1, n, &[a], Body::Devices { keys: vec![(dev('O', 1), [n; 32])], revoked: vec![], join_key: Some(join_key) });
        let old = if n == 1 { m.add('O', 1, &[tip], "Y") } else { m.forged('O', 1, 1, &[tip], add([id('Y')])) };
        let new = m.forged('O', 1, n, &[tip], add([id('Z')]));
        let log = m.log();
        let j = log.judge(&App::default());
        assert_eq!(j.verdict(&old), Some(Verdict::NoEffect), "{n}");
        assert_eq!(j.verdict(&new), Some(Verdict::Stands(Level::Member)), "{n}");
    }
}

/// O has given the group to M. A second offer to M, dated back and with made-up keys, is taken by
/// O in M's name: that `Accept` starts nothing.
#[test]
fn a_second_offer_with_other_keys_is_no_start() {
    let (mut m, _, d) = newcomer(trues('M'));
    let x = m.add('O', 1, &[d], "X");
    let offer = |k: KeyHash| Body::TransferOwner { to: id('M'), keys: vec![(dev('M', 1), k)] };
    let t = m.op('O', 1, &[x], offer(trues('M')[0]));
    m.op('M', 1, &[t], Body::Accept { offer: t });
    let t2 = m.op('O', 1, &[x], offer([1; 32]));
    let a2 = m.forged('M', 1, 1, &[t2], Body::Accept { offer: t2 });
    // M's own app has seen the false one only: M is no owner there
    let r = m.op('M', 1, &[a2], remove('X', &[]));
    let log = m.log();
    let j = log.judge(&App::default());
    assert_eq!(j.state().owners, [id('O'), id('M')]);
    assert_eq!(j.reign(&r), Some(0));
    assert_eq!(j.verdict(&r), Some(Verdict::NoRight));
}

// ---- transfers ----

/// Between the same two people, there and back, twice. What an owner did too late, after the first
/// offer, stays void when the second transfer comes: that one starts the fourth reign and not
/// the second as well.
#[test]
fn a_group_that_goes_to_and_fro_keeps_its_owner_and_its_verdicts() {
    let (mut m, c) = Made::new(Who::All, Who::Admins);
    let mut tip = m.add('O', 1, &[c], "DX");
    let mut late = None;
    for turn in 0..9 {
        let (from, to) = if turn % 2 == 0 { ('O', 'D') } else { ('D', 'O') };
        let t = m.op(from, 1, &[tip], Body::TransferOwner { to: id(to), keys: vec![] });
        let l = *late.get_or_insert_with(|| m.op('O', 2, &[tip], remove('X', &[])));
        tip = m.op(to, 1, &[t], Body::Accept { offer: t });
        tip = m.op(to, 1, &[tip, l], Body::SetTimer { timer_s: 60 + turn });
        let log = m.log();
        let j = log.judge(&AllKnown);
        assert_eq!(j.state().owners.len(), turn as usize + 2, "{turn}");
        assert_eq!(j.state().owners.last(), Some(&id(to)));
        assert_eq!(j.verdict(&l), Some(Verdict::Void(Reason::ReignOver)), "{turn}");
        assert_eq!(j.reign(&tip), Some(turn as usize + 1));
        assert_eq!(role(&log, 'X'), Some(Role::Member));
    }
}

// ---- several people in one `Add`, settings, what isn't judged ----

#[test]
fn an_add_of_several_stands_or_falls_as_one() {
    let (mut m, c) = Made::new(Who::All, Who::All);
    let a = m.add('O', 1, &[c], "MN");
    let with_self = m.add('M', 1, &[a], "MZ");
    let log = m.log();
    assert_eq!(log.judge(&AllKnown).verdict(&with_self), Some(Verdict::NoRight));
    assert_eq!(role(&log, 'Z'), None);
    assert_eq!(role(&log, 'N'), Some(Role::Member));
}

#[test]
fn a_timer_that_is_off_is_not_the_shortest() {
    let (mut m, c) = Made::new(Who::All, Who::Admins);
    m.op('O', 1, &[c], Body::SetTimer { timer_s: 0 });
    m.op('O', 2, &[c], Body::SetTimer { timer_s: 3600 });
    m.op('O', 3, &[c], Body::SetTimer { timer_s: 60 });
    assert_eq!(m.log().judge(&AllKnown).state().timer_s, 60);
}

#[test]
fn a_change_of_the_secret_is_not_judged_here() {
    let (mut m, c) = Made::new(Who::All, Who::Admins);
    let r = m.op('X', 1, &[c], Body::RotateSecret);
    assert_eq!(m.log().judge(&AllKnown).verdict(&r), Some(Verdict::NotJudged));
}

/// Rule 6(g): whoever finds no room is out for every rule, and is named as waiting.
#[test]
fn who_finds_no_room_waits_and_adds_nobody() {
    let (mut m, c) = Made::new(Who::All, Who::All);
    let a = m.add('O', 1, &[c], "MN");
    let b = m.add('M', 1, &[a], "P");
    let z = m.add('P', 1, &[b], "Q");
    let log = m.log();
    let j = log.judge_with_room(&AllKnown, 3);
    assert_eq!(j.verdict(&z), Some(Verdict::NoRight));
    assert_eq!(j.state().no_room, BTreeSet::from([id('P')]));
    assert_eq!(j.state().people.len(), 3);
    assert_eq!(log.judge(&AllKnown).state().people.len(), 5);
}

// ---- the log ----

#[test]
fn operations_wait_for_their_parents() {
    let (mut m, c) = Made::new(Who::All, Who::Admins);
    let a = m.add('O', 1, &[c], "M");
    let b = m.add('O', 1, &[a], "N");
    let d = m.add('O', 1, &[b, a], "P");
    let mut log = Log::new(m.ops[0].clone()).unwrap();
    assert_eq!(log.insert(m.ops[3].clone(), 9), Ok(Inserted::Waits(vec![a.min(b), a.max(b)])));
    assert_eq!(log.insert(m.ops[3].clone(), 9), Ok(Inserted::Known));
    assert_eq!(log.insert(m.ops[2].clone(), 9), Ok(Inserted::Waits(vec![a])));
    assert_eq!(log.missing(), BTreeSet::from([a]));
    assert_eq!(log.len(), 1);
    assert_eq!(log.insert(m.ops[1].clone(), 9), Ok(Inserted::Joined(vec![a, b, d])));
    assert_eq!((log.len(), log.missing().len(), log.depth(&d)), (4, 0, Some(4)));
    assert_eq!(log.heads().collect::<Vec<_>>(), [&d]);
    assert!(log.has_seen(&d, &c) && !log.has_seen(&a, &d) && !log.has_seen(&a, &a));
}

#[test]
fn what_cannot_be_in_a_log() {
    let (mut m, c) = Made::new(Who::All, Who::Admins);
    let a = m.add('O', 1, &[c], "M");
    let mut log = m.log();
    let op = |parents: &[OpHash], body| Op { hash: [9; 32], account: id('O'), device: dev('O', 1), key: [1; 32], parents: parents.to_vec(), body };
    assert_eq!(log.insert(op(&[], leave(&[])), 1), Err(Refused::Parents));
    assert_eq!(log.insert(op(&[a, a], leave(&[])), 1), Err(Refused::Parents));
    let nine: Vec<OpHash> = (0..9).map(|i| [i; 32]).collect();
    assert_eq!(log.insert(op(&nine, leave(&[])), 1), Err(Refused::Parents));
    assert_eq!(log.insert(op(&[[1; 32]], leave(&[])), WAITING_BYTES_MAX + 1), Err(Refused::TooLong));
    assert_eq!(log.insert(op(&[], m.ops[0].body.clone()), 1), Err(Refused::Create));
    assert!(Log::new(op(&[], leave(&[]))).is_err());
    assert!(Log::new(op(&[a], m.ops[0].body.clone())).is_err());
    assert_eq!(log.len(), 2);
}

/// Somebody who sends operations without parents, all in one name, doesn't push out others'.
#[test]
fn a_flood_of_operations_that_wait_pushes_out_its_own() {
    let (m, _) = Made::new(Who::All, Who::Admins);
    let mut log = m.log();
    let op = |n: u32, by: char| {
        let mut hash = [7; 32];
        hash[..4].copy_from_slice(&n.to_be_bytes());
        Op { hash, account: id(by), device: dev(by, 1), key: [1; 32], parents: vec![[n as u8 | 1; 32]], body: leave(&[]) }
    };
    log.insert(op(0, 'H'), 5000).unwrap();
    for n in 1..2000 {
        log.insert(op(n, 'X'), 5000).unwrap();
    }
    assert_eq!(log.insert(op(0, 'H'), 5000), Ok(Inserted::Known));
    assert!(matches!(log.insert(op(1, 'X'), 5000), Ok(Inserted::Waits(_))));
    let _ = WAITING_MAX;
}

// ---- what holds in any history ----

struct Dice(TestRng);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        (self.0.next_u32() as usize) % n
    }

    fn of<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len())]
    }
}

/// Anybody does anything, with parents from anywhere.
fn wild(g: &mut Dice, n: usize) -> Made {
    let (mut m, c) = Made::new(Who::All, g.of(&[Who::All, Who::Admins]));
    let a = m.add('O', 1, &[c], "ABD");
    let p = m.op('O', 1, &[a], promote('A'));
    let mut all = vec![c, a, p];
    let mut offers: Vec<(OpHash, char)> = Vec::new();
    for _ in 0..n {
        let near = if g.below(3) == 0 { all.len() } else { all.len().min(4) };
        let mut parents = BTreeSet::new();
        for _ in 0..1 + g.below(3) {
            parents.insert(all[all.len() - 1 - g.below(near)]);
        }
        let (by, d) = (g.of(&['O', 'O', 'O', 'A', 'A', 'B', 'D']), 1 + g.below(2) as u8);
        let x = g.of(&['O', 'A', 'B', 'D', 'E']);
        let (body, by) = match g.below(16) {
            0..3 => (add([id(x)]), by),
            3 | 4 => (remove(x, &[]), by),
            5 | 6 => (promote(x), by),
            7 => (demote(x, &[]), by),
            8 => (mute(x, &[]), by),
            9 => (unmute(x, &[]), by),
            10 => (leave(&[]), by),
            11 => (revoke(dev(by, 3 - d)), by),
            12 => (Body::SetPolicy { write: Some(g.of(&[Who::All, Who::Admins])), add: Some(g.of(&[Who::All, Who::Admins])), cutoffs: cut(&[]) }, by),
            13 | 14 if !offers.is_empty() => {
                let (t, to) = g.of(&offers);
                parents.insert(t);
                (Body::Accept { offer: t }, to)
            }
            _ => (Body::TransferOwner { to: id(x), keys: vec![] }, by),
        };
        let offer = matches!(body, Body::TransferOwner { .. });
        let h = m.op(by, d, &parents.into_iter().collect::<Vec<_>>(), body);
        if offer {
            offers.push((h, x));
        }
        all.push(h);
    }
    m
}

/// The same history without some operations: whatever had one as a parent gets its parents.
fn without(m: &Made, gone: &BTreeSet<OpHash>) -> Made {
    let mut ops: Vec<Op> = Vec::new();
    let mut instead: std::collections::BTreeMap<OpHash, BTreeSet<OpHash>> = Default::default();
    for op in &m.ops {
        let mut parents = BTreeSet::new();
        for p in &op.parents {
            match instead.get(p) {
                Some(up) => parents.extend(up.iter().copied()),
                None => _ = parents.insert(*p),
            }
        }
        if gone.contains(&op.hash) {
            instead.insert(op.hash, parents);
        } else {
            ops.push(Op { parents: parents.into_iter().collect(), ..op.clone() });
        }
    }
    Made { ops }
}

#[test]
fn what_holds_in_any_history() {
    let mut g = Dice(TestRng::seeded(65));
    let (mut unknown, mut void, mut late) = (0, 0, 0);
    for _ in 0..3000 {
        let n = 6 + g.below(20);
        let m = wild(&mut g, n);
        let log = m.log();
        let j = log.judge(&AllKnown);
        let s = j.state();
        // one owner, who is in
        assert_eq!(s.people.values().filter(|p| p.role == Role::Owner).count(), 1);
        assert_eq!(s.people[s.owners.last().unwrap()].role, Role::Owner);
        assert_eq!(s.owners.len(), j.first_accepts().len() + 1);

        // operations by a key that isn't their device's are as if they weren't there, but that they were seen
        let gone: BTreeSet<OpHash> = m.ops[1..].iter().filter(|_| g.below(5) == 0).map(|o| o.hash).collect();
        let mut other = Made { ops: m.ops.clone() };
        other.ops.iter_mut().filter(|o| gone.contains(&o.hash)).for_each(|o| o.key = [0; 32]);
        let other = other.log();
        let rest = without(&m, &gone);
        if rest.ops.iter().all(|o| o.parents.len() <= 8) {
            let mut small = rest.log();
            small.take_over(other.judge(&AllKnown).first_accepts(), vec![]);
            let (a, b) = (other.judge(&AllKnown), small.judge(&AllKnown));
            // depths differ, and with them only the ties that go by depth: none here
            assert_eq!(a.state(), b.state());
            for op in &rest.ops {
                assert_eq!(a.verdict(&op.hash), b.verdict(&op.hash));
            }
            unknown += 1;
        }

        // the last operation, if it's void, changes nothing
        let last = m.ops.last().unwrap();
        if matches!(j.verdict(&last.hash), Some(Verdict::Void(_) | Verdict::NoRight)) {
            let less = without(&m, &BTreeSet::from([last.hash]));
            assert_eq!(less.log().judge(&AllKnown).state(), s);
            void += 1;
        }

        // somebody whom the present owner has removed for good writes something, dated back
        let k = s.owners.len() - 1;
        let removed = m.ops.iter().find_map(|o| match &o.body {
            Body::Remove { account, .. }
                if j.verdict(&o.hash) == Some(Verdict::Stands(Level::Owner))
                    && j.reign(&o.hash) == Some(k)
                    && !s.people.contains_key(account)
                    && !m.ops.iter().any(|q| log.has_seen(&q.hash, &o.hash) && (q.account == *account || matches!(&q.body, Body::Add { people } if people.iter().any(|p| p.account == *account)) || matches!(&q.body, Body::Promote { account: a, .. } if a == account))) =>
            {
                Some((o.hash, *account))
            }
            _ => None,
        });
        if let Some((r, who)) = removed {
            let before: Vec<OpHash> = m.ops.iter().map(|o| o.hash).filter(|h| *h != r && !log.has_seen(h, &r)).collect();
            let by = who[0] as char;
            let x = g.of(&['O', 'A', 'B', 'D', 'E', 'Z']);
            let body = match g.below(7) {
                0 => add([id(x)]),
                1 => remove(x, &[]),
                2 => promote(x),
                3 => mute(x, &[]),
                4 => leave(&[]),
                5 => revoke(dev(by, 1)),
                _ => Body::TransferOwner { to: id(x), keys: vec![] },
            };
            let mut more = Made { ops: m.ops.clone() };
            more.op(by, 2, &[g.of(&before)], body);
            assert_eq!(more.log().judge(&AllKnown).state(), s);
            late += 1;
        }
    }
    assert!(unknown > 2000 && void > 300 && late > 100, "{unknown} {void} {late}");
}

// ---- how long it takes (§11, G9) ----

/// `cargo test --release -p hp-group --test log_rules -- --ignored --nocapture how_long`
#[test]
#[ignore = "measures; release only"]
fn how_long_it_takes() {
    let time = |name: &str, m: &Made| {
        let t = std::time::Instant::now();
        let log = m.log();
        let built = t.elapsed();
        let t = std::time::Instant::now();
        let j = log.judge(&AllKnown);
        println!("{name:62} {:6} operations: joined in {built:9.1?}, judged in {:9.1?}, {} in", log.len(), t.elapsed(), j.state().people.len());
    };
    let who = |i: usize| -> AccountId {
        let mut a = [1; 32];
        a[..8].copy_from_slice(&(i as u64).to_be_bytes());
        a
    };
    let n = 5000;

    // G9: 250 members, 500 branches of 1 to 19 operations by 10 admins and the owner
    let mut g = Dice(TestRng::seeded(9));
    let (mut m, c) = Made::new(Who::All, Who::All);
    let mut tip = c;
    for i in 0..16 {
        tip = m.op('O', 1, &[tip], add((0..16).map(|k| who(i * 16 + k)).take(if i == 15 { 9 } else { 16 })));
    }
    for i in 0..10 {
        tip = m.op('O', 1, &[tip], Body::Promote { account: who(i), keys: vec![] });
    }
    let by = |m: &mut Made, a: usize, parents: &[OpHash], body: Body| {
        let h = m.op('O', 1, parents, body);
        if a < 250 {
            m.ops.last_mut().unwrap().account = who(a);
        }
        h
    };
    while m.ops.len() < n {
        let mut ends = Vec::new();
        for _ in 0..4 {
            let mut end = tip;
            for _ in 0..1 + g.below(19) {
                let x = who(10 + g.below(300));
                let body = match g.below(6) {
                    0 | 1 => add([x]),
                    2 => Body::Remove { account: x, cutoffs: cut(&[]) },
                    3 => Body::Mute { account: x, cutoffs: cut(&[]) },
                    4 => Body::Unmute { account: x, cutoffs: cut(&[]) },
                    _ => Body::SetProfile { name: true, description: false, picture: false },
                };
                let a = [g.below(10), g.below(250), 999][g.below(3)];
                end = by(&mut m, a, &[end], body);
            }
            ends.push(end);
        }
        tip = m.op('O', 1, &ends, Body::SetTimer { timer_s: 60 });
    }
    time("G9: 250 members, some 500 branches", &m);

    // what somebody could make to keep others busy
    let start = || {
        let (mut m, c) = Made::new(Who::All, Who::All);
        let a = m.add('O', 1, &[c], "AMX");
        let p = m.op('O', 1, &[a], promote('A'));
        (m, p)
    };
    let (mut m, mut tip) = start();
    for i in 0..n {
        tip = m.op('A', 1, &[tip], if i % 2 == 0 { mute('X', &[]) } else { unmute('X', &[]) });
    }
    time("an admin mutes one person again and again, in a row", &m);
    let (mut m, p) = start();
    for i in 0..n {
        m.op('A', 1, &[p], [mute('X', &[]), promote('X'), remove('X', &[])][i % 3].clone());
    }
    time("an admin acts on one person, all at the same moment", &m);
    let (mut m, p) = start();
    let mut ends = vec![p; 8];
    for i in 0..n {
        let e = i % 8;
        let parents: Vec<OpHash> = if i % 64 < 8 { ends.iter().copied().collect::<BTreeSet<_>>().into_iter().collect() } else { vec![ends[e]] };
        ends[e] = m.op('A', 1, &parents, [mute('X', &[]), promote('X'), remove('X', &[]), unmute('X', &[])][g.below(4)].clone());
    }
    time("the same in 8 branches that meet and part", &m);
    let (mut m, mut tip) = start();
    for i in 0..n {
        tip = m.op('M', 1, &[tip], add((0..16).map(|k| who(i * 16 + k))));
    }
    time("a member adds 16 strangers each time, in a row", &m);
    let (mut m, mut tip) = start();
    for i in 0..n {
        let a = add([who(i + 1)]);
        tip = m.op('M', 1, &[tip], a);
        if i > 0 {
            m.ops.last_mut().unwrap().account = who(i);
        }
    }
    time("each newcomer adds the next one", &m);

    // with keys from the log alone
    let keyed = |name: &str, m: &Made| {
        let log = m.log();
        let t = std::time::Instant::now();
        let j = log.judge(&App::default());
        println!("{name:62} {:6} operations: judged in {:9.1?}, {} in", log.len(), t.elapsed(), j.state().people.len());
    };
    let list = |i: usize| -> Vec<(DeviceId, KeyHash)> { vec![(dev('M', 1), trues('M')[0]), (dev('M', 9), key_no(i))] };
    let devices = |i: usize| Body::Devices { keys: list(i), revoked: vec![], join_key: None };
    let admin = |i: usize| Body::Promote { account: id('M'), keys: list(i) };
    let (mut m, _, mut tip) = newcomer(trues('M'));
    for i in 0..n {
        tip = m.op('M', 1, &[tip], devices(i));
    }
    keyed("a member lists devices again and again, in a row", &m);
    for apart in [false, true] {
        let (mut m, _, d) = newcomer(trues('M'));
        let (mut lists, mut own) = (d, d);
        for i in 0..n / 4 {
            lists = m.op('O', 1, &[lists], admin(i));
            own = if apart { m.op('M', 1, &[d], devices(i)) } else { m.op('M', 1, &[own], devices(i)) };
            m.op('M', 1, &[lists, own], mute('X', &[]));
            m.op('M', 1, &[lists, own], leave(&[]));
        }
        keyed(if apart { "a new list each time, and the devices all beside each other" } else { "the owner gives an admin a new list each time" }, &m);
    }
}
