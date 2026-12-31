//! What the vectors don't say: keys, cut-offs, waiting for parents, and what holds in any history.

use std::collections::BTreeSet;

use hp_crypto::test_rng::TestRng;
use hp_group::log::{
    AccountId, AllKnown, Body, Cutoffs, DeviceId, Hearing, Inserted, Keys, Level, Log, Op, OpHash, Reason, Refused, Role, Verdict, Who,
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
        self.ops.push(Op { hash, account: id(by), device: dev(by, d), parents: parents.to_vec(), body });
        hash
    }

    fn add(&mut self, by: char, d: u8, parents: &[OpHash], who: &str) -> OpHash {
        self.op(by, d, parents, Body::Add { accounts: who.chars().map(id).collect() })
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
    Body::Promote { account: id(x) }
}

fn remove(x: char, c: &[(char, u8, u64)]) -> Body {
    Body::Remove { account: id(x), cutoffs: cut(c) }
}

fn leave(c: &[(char, u8, u64)]) -> Body {
    Body::Leave { cutoffs: cut(c) }
}

fn demote(x: char, c: &[(char, u8, u64)]) -> Body {
    Body::Demote { account: id(x), cutoffs: cut(c) }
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
    m.op('N', 2, &[a], Body::Devices { revoked: vec![dev('N', 1)] });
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

// ---- keys (layouts §4.3) ----

/// Keys that aren't known at a level, or at none.
struct Unknown(Vec<(OpHash, Option<Level>)>);

impl Keys for Unknown {
    fn known(&self, op: &Op, level: Level) -> bool {
        !self.0.iter().any(|(h, l)| *h == op.hash && l.is_none_or(|l| l == level))
    }
}

#[test]
fn an_operation_whose_key_is_not_known_has_no_effect_and_holds_nothing_up() {
    let (mut m, c) = Made::new(Who::All, Who::All);
    let a = m.add('O', 1, &[c], "MN");
    let bad = m.op('O', 1, &[a], remove('N', &[]));
    let z = m.add('M', 1, &[bad], "Z");
    let log = m.log();
    let j = log.judge(&Unknown(vec![(bad, None)]));
    assert_eq!(j.verdict(&bad), Some(Verdict::KeyUnknown));
    assert_eq!(j.verdict(&z), Some(Verdict::Stands(Level::Member)));
    assert_eq!(j.state().people.len(), 4);
    // once it's known it counts
    assert_eq!(log.judge(&AllKnown).state().people.len(), 3);
}

/// orch, 8205259894: a join key is good for what a plain member does, and for nothing else.
#[test]
fn a_key_can_be_good_for_a_member_and_not_for_an_admin() {
    let (mut m, c) = Made::new(Who::All, Who::All);
    let a = m.add('O', 1, &[c], "AN");
    let before = m.add('A', 1, &[a], "Y");
    let p = m.op('O', 1, &[before], promote('A'));
    let r = m.op('A', 1, &[p], remove('N', &[]));
    let t = m.op('O', 1, &[r], Body::TransferOwner { to: id('A') });
    let take = m.op('A', 1, &[t], Body::Accept { offer: t });
    let log = m.log();
    let only_member = |h| [(h, Some(Level::Admin)), (h, Some(Level::Owner))];
    let j = log.judge(&Unknown([before, r, take].into_iter().flat_map(only_member).collect()));
    assert_eq!(j.verdict(&before), Some(Verdict::Stands(Level::Member)));
    assert_eq!(j.verdict(&r), Some(Verdict::KeyUnknown));
    assert_eq!(j.verdict(&take), Some(Verdict::KeyUnknown));
    assert_eq!(j.state().owners, [id('O')]);
    assert!(j.state().people.contains_key(&id('N')));
    assert_eq!(log.judge(&AllKnown).state().owners, [id('O'), id('A')]);
}

#[test]
fn an_unknown_revocation_revokes_nothing_and_an_unknown_leave_leaves_nothing() {
    let (mut m, c) = Made::new(Who::All, Who::Admins);
    let a = m.add('O', 1, &[c], "M");
    let d = m.op('O', 2, &[c], Body::Devices { revoked: vec![dev('O', 1)] });
    let l = m.op('M', 1, &[a], leave(&[]));
    let log = m.log();
    assert_eq!(log.judge(&AllKnown).verdict(&a), Some(Verdict::Void(Reason::Revoked)));
    let j = log.judge(&Unknown(vec![(d, None), (l, None)]));
    assert_eq!(j.verdict(&a), Some(Verdict::Stands(Level::Owner)));
    assert!(j.state().people.contains_key(&id('M')));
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
        let t = m.op(from, 1, &[tip], Body::TransferOwner { to: id(to) });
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
    let op = |parents: &[OpHash], body| Op { hash: [9; 32], account: id('O'), device: dev('O', 1), parents: parents.to_vec(), body };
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
        Op { hash, account: id(by), device: dev(by, 1), parents: vec![[n as u8 | 1; 32]], body: leave(&[]) }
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
            0..3 => (Body::Add { accounts: vec![id(x)] }, by),
            3 | 4 => (remove(x, &[]), by),
            5 | 6 => (promote(x), by),
            7 => (demote(x, &[]), by),
            8 => (mute(x, &[]), by),
            9 => (unmute(x, &[]), by),
            10 => (leave(&[]), by),
            11 => (Body::Devices { revoked: vec![dev(by, 3 - d)] }, by),
            12 => (Body::SetPolicy { write: Some(g.of(&[Who::All, Who::Admins])), add: Some(g.of(&[Who::All, Who::Admins])), cutoffs: cut(&[]) }, by),
            13 | 14 if !offers.is_empty() => {
                let (t, to) = g.of(&offers);
                parents.insert(t);
                (Body::Accept { offer: t }, to)
            }
            _ => (Body::TransferOwner { to: id(x) }, by),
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

        // operations whose keys nobody knows are as if they weren't there, but that they were seen
        let gone: BTreeSet<OpHash> = m.ops[1..].iter().filter(|_| g.below(5) == 0).map(|o| o.hash).collect();
        let keys = Unknown(gone.iter().map(|h| (*h, None)).collect());
        let rest = without(&m, &gone);
        if rest.ops.iter().all(|o| o.parents.len() <= 8) {
            let mut small = rest.log();
            small.take_over(log.judge(&keys).first_accepts());
            let (a, b) = (log.judge(&keys), small.judge(&AllKnown));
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
                    && !m.ops.iter().any(|q| log.has_seen(&q.hash, &o.hash) && (q.account == *account || matches!(&q.body, Body::Add { accounts } if accounts.contains(account)) || matches!(&q.body, Body::Promote { account: a } if a == account))) =>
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
                0 => Body::Add { accounts: vec![id(x)] },
                1 => remove(x, &[]),
                2 => promote(x),
                3 => mute(x, &[]),
                4 => leave(&[]),
                5 => Body::Devices { revoked: vec![dev(by, 1)] },
                _ => Body::TransferOwner { to: id(x) },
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
        tip = m.op('O', 1, &[tip], Body::Add { accounts: (0..16).map(|k| who(i * 16 + k)).take(if i == 15 { 9 } else { 16 }).collect() });
    }
    for i in 0..10 {
        tip = m.op('O', 1, &[tip], Body::Promote { account: who(i) });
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
                    0 | 1 => Body::Add { accounts: vec![x] },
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
        tip = m.op('M', 1, &[tip], Body::Add { accounts: (0..16).map(|k| who(i * 16 + k)).collect() });
    }
    time("a member adds 16 strangers each time, in a row", &m);
    let (mut m, mut tip) = start();
    for i in 0..n {
        let a = Body::Add { accounts: vec![who(i + 1)] };
        tip = m.op('M', 1, &[tip], a);
        if i > 0 {
            m.ops.last_mut().unwrap().account = who(i);
        }
    }
    time("each newcomer adds the next one", &m);
}
