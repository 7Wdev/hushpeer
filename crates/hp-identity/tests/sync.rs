//! Own-device sync rules (M5a §4.2, §4.3).

use hp_identity::sync::{aks_wins, lww_wins, sender_ok, tombstone_until_ms, BlockState, SyncClock};
use hp_wire::consts::{SYNC_COUNTER_JUMP, SYNC_COUNTER_MAX};
use hp_wire::sync::OpId;

const A: [u8; 16] = [1; 16];
const B: [u8; 16] = [2; 16];
const GONE: [u8; 16] = [3; 16];

fn id(counter: u64, device_id: [u8; 16]) -> OpId {
    OpId { counter, device_id }
}

#[test]
fn the_clock_moves_past_everything_seen() {
    let mut c = SyncClock::new(0).unwrap();
    assert_eq!(c.next(A).unwrap(), id(1, A));
    c.observe(40).unwrap();
    c.observe(7).unwrap();
    assert_eq!(c.next(A).unwrap(), id(41, A), "max(own, seen) + 1");
    assert_eq!(c.counter(), 41);
}

#[test]
fn the_clock_refuses_jumps_and_the_top() {
    let mut c = SyncClock::new(100).unwrap();
    assert!(c.observe(0).is_err());
    assert!(c.observe(100 + SYNC_COUNTER_JUMP + 1).is_err(), "a jump past SYNC_COUNTER_JUMP");
    assert!(c.observe(SYNC_COUNTER_MAX).is_err());
    assert!(c.observe(u64::MAX).is_err());
    assert_eq!(c.counter(), 100, "a refused counter does not move the clock");
    c.observe(100 + SYNC_COUNTER_JUMP).unwrap();
    assert_eq!(c.counter(), 100 + SYNC_COUNTER_JUMP);

    // Stepping by the largest jump never reaches the top, and a device never makes an op there.
    let mut top = SyncClock::new(SYNC_COUNTER_MAX - 1).unwrap();
    assert!(top.next(A).is_err());
    assert!(SyncClock::new(SYNC_COUNTER_MAX).is_err());
}

#[test]
fn only_a_current_own_device_sends_its_own_ops() {
    let own = [A, B];
    assert!(sender_ok(&id(5, A), &A, &own));
    assert!(!sender_ok(&id(5, B), &A, &own), "an op claiming another device");
    assert!(!sender_ok(&id(5, GONE), &GONE, &own), "a revoked device, late ops included");
    let mut c = SyncClock::new(0).unwrap();
    assert!(c.accept(&id(5, GONE), &GONE, &own).is_err());
    assert_eq!(c.counter(), 0, "a refused sender does not move the clock");
    c.accept(&id(5, B), &B, &own).unwrap();
    assert_eq!(c.counter(), 5);
}

#[test]
fn last_writer_wins_in_any_order() {
    assert!(lww_wins(None, id(1, A)));
    assert!(lww_wins(Some(id(1, B)), id(2, A)), "counter first");
    assert!(lww_wins(Some(id(2, A)), id(2, B)), "then device_id");
    assert!(!lww_wins(Some(id(2, B)), id(2, B)), "the same op twice applies once");
    assert!(!lww_wins(Some(id(3, A)), id(2, B)));

    // Every order of the same ops ends on the same winner.
    let ops = [id(3, A), id(1, B), id(3, B), id(2, A)];
    let mut winners = std::collections::BTreeSet::new();
    for p in permutations(&ops) {
        let mut stored = None;
        for op in p {
            if lww_wins(stored, op) {
                stored = Some(op);
            }
        }
        winners.insert(stored);
    }
    assert_eq!(winners.into_iter().collect::<Vec<_>>(), vec![Some(id(3, B))]);
}

#[derive(Clone, Copy)]
enum Op {
    Block(OpId),
    Unblock(OpId),
}

fn blocked_after(ops: &[Op]) -> bool {
    let mut s = BlockState::default();
    for op in ops {
        match *op {
            Op::Block(i) => s.on_block(i),
            Op::Unblock(u) => s.on_unblock(u),
        }
    }
    s.blocked()
}

#[test]
fn block_wins_over_a_concurrent_unblock_in_every_order() {
    let b1 = id(5, A);
    let b2 = id(6, B);
    // B blocks again while A, not knowing of it, unblocks b1.
    let ops = [Op::Block(b1), Op::Unblock(b1), Op::Block(b2)];
    for p in permutations(&ops) {
        assert!(blocked_after(&p), "a block made without knowledge of the unblock stands");
    }
    // Unblocking the newest block unblocks, in every order.
    let ops = [Op::Block(b1), Op::Block(b2), Op::Unblock(b2)];
    for p in permutations(&ops) {
        assert!(!blocked_after(&p));
    }
    // Block, unblock, block again.
    let b3 = id(9, A);
    let ops = [Op::Block(b1), Op::Unblock(b1), Op::Block(b3)];
    for p in permutations(&ops) {
        assert!(blocked_after(&p));
    }
    assert!(!blocked_after(&[]));
    assert!(!blocked_after(&[Op::Unblock(b1)]), "an unblock alone blocks nothing");
}

#[test]
fn the_newer_address_key_set_wins_and_ties_go_to_the_lower_device() {
    let both = [A, B];
    assert!(aks_wins(((7, 3), B), ((7, 4), B), &both));
    assert!(!aks_wins(((7, 4), A), ((7, 3), A), &both));
    assert!(aks_wins(((7, 4), B), ((7, 4), A), &both), "equal versions: the lower device_id");
    assert!(!aks_wins(((7, 4), A), ((7, 4), B), &both));
    assert!(!aks_wins(((7, 4), A), ((7, 4), A), &both), "the same set twice");
}

#[test]
fn a_set_from_a_device_no_longer_in_the_own_manifest_always_loses() {
    // A (the lower id) was revoked; B is the only device left
    let left = [B];
    assert!(!aks_wins(((7, 4), B), ((7, 4), A), &left), "on a tie the revoked device's lower id does not win");
    assert!(!aks_wins(((7, 4), B), ((7, 9), A), &left), "nor with a higher version");
    assert!(aks_wins(((7, 9), A), ((7, 4), B), &left), "a stored set of the revoked device loses to the revoker's");
    assert!(aks_wins(((7, 4), A), ((7, 4), B), &left));
    assert!(!aks_wins(((7, 4), A), ((7, 5), A), &left), "one revoked set never replaces another");
}

#[test]
fn the_manifest_version_ranks_first() {
    let both = [A, B];
    assert!(aks_wins(((7, u64::MAX), A), ((8, 1), B), &both), "a newer manifest beats any version under an older one");
    assert!(!aks_wins(((8, 1), B), ((7, u64::MAX), A), &both));
    assert!(aks_wins(((8, 5), B), ((8, 5), A), &both), "equal pairs: the lower device_id");
}

#[test]
fn a_tombstone_lasts_ninety_days() {
    assert_eq!(tombstone_until_ms(1_000), 1_000 + 90 * 86_400_000);
    assert_eq!(tombstone_until_ms(u64::MAX), u64::MAX);
}

fn permutations<T: Copy>(v: &[T]) -> Vec<Vec<T>> {
    if v.len() <= 1 {
        return vec![v.to_vec()];
    }
    let mut out = Vec::new();
    for i in 0..v.len() {
        let mut rest = v.to_vec();
        let x = rest.remove(i);
        for mut p in permutations(&rest) {
            p.insert(0, x);
            out.push(p);
        }
    }
    out
}
