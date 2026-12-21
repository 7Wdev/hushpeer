//! Own-device sync rules (M5a §4.2, §4.3).

use hp_crypto::hash;
use hp_crypto::test_rng::TestRng;
use hp_identity::aks;
use hp_identity::sync::{aks_order, aks_tie_wins, aks_wins, lww_wins, op_sender_ok, sender_ok, tombstone_until_ms, AksOrder, BlockState, SyncClock};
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
    /// The `Unblock`'s own id, and the `Block` it names.
    Unblock(OpId, OpId),
}

fn blocked_after(ops: &[Op]) -> bool {
    let mut s = BlockState::default();
    for op in ops {
        match *op {
            Op::Block(i) => s.on_block(i),
            Op::Unblock(own, undoes) => s.on_unblock(own, undoes),
        }
    }
    s.blocked()
}

#[test]
fn block_wins_over_a_concurrent_unblock_in_every_order() {
    let b1 = id(5, A);
    let b2 = id(6, B);
    // B blocks again while A, not knowing of it, unblocks b1.
    let ops = [Op::Block(b1), Op::Unblock(id(6, A), b1), Op::Block(b2)];
    for p in permutations(&ops) {
        assert!(blocked_after(&p), "a block made without knowledge of the unblock stands");
    }
    // An unblock seen with both blocks names both (orch's ruling on the Block keys, rule 2) and
    // unblocks, in every order; naming the newest alone leaves the older one standing.
    let ops = [Op::Block(b1), Op::Block(b2), Op::Unblock(id(7, B), b1), Op::Unblock(id(8, B), b2)];
    for p in permutations(&ops) {
        assert!(!blocked_after(&p));
    }
    for p in permutations(&[Op::Block(b1), Op::Block(b2), Op::Unblock(id(7, B), b2)]) {
        assert!(blocked_after(&p), "b1 has no Unblock naming it");
    }
    // Block, unblock, block again.
    let b3 = id(9, A);
    let ops = [Op::Block(b1), Op::Unblock(id(6, A), b1), Op::Block(b3)];
    for p in permutations(&ops) {
        assert!(blocked_after(&p));
    }
    assert!(!blocked_after(&[]));
    assert!(!blocked_after(&[Op::Unblock(id(6, A), b1)]), "an unblock alone blocks nothing");
}

/// §4.3 block state, the Stand-in's case (orch 7788670091), flipped by orch's ruling on the Block
/// keys (rule 8): an account is blocked while some `Block` has no `Unblock` naming it. Blocks 5
/// (A) and 7 (C); C undoes 7 (op 9); A, which never saw 7, undoes 5 (op 10). Both blocks are
/// undone: X is unblocked in all 24 orders of arrival.
#[test]
fn every_block_needs_its_own_unblock_in_all_24_orders() {
    const C: [u8; 16] = [4; 16];
    let ops = [Op::Block(id(5, A)), Op::Block(id(7, C)), Op::Unblock(id(9, C), id(7, C)), Op::Unblock(id(10, A), id(5, A))];
    let all = permutations(&ops);
    assert_eq!(all.len(), 24);
    for p in all {
        assert!(!blocked_after(&p), "each Block has an Unblock naming it");
    }
    // the same ops without the late unblock of 5: block 5 has no Unblock, X stays blocked
    for p in permutations(&ops[..3]) {
        assert!(blocked_after(&p));
    }
    // an Unblock that arrives before the Block it names takes effect once that Block is stored
    let mut s = BlockState::default();
    s.on_unblock(id(8, A), id(5, A));
    assert!(!s.blocked());
    s.on_block(id(5, A));
    assert!(!s.blocked());
    // an Unblock of another Block leaves this one's alone; of the same Block, the newer is kept
    s.on_unblock(id(6, B), id(3, B));
    s.on_unblock(id(7, B), id(5, A));
    assert_eq!(s.unblocks.get(&id(5, A)), Some(&id(8, A)));
    assert_eq!(s.unblocks.get(&id(3, B)), Some(&id(6, B)));
    assert!(!s.blocked());
    s.on_block(id(9, B));
    assert_eq!((s.blocked(), s.newest_live()), (true, Some(id(9, B))));
}

#[test]
fn the_newer_address_key_set_wins_and_ties_go_to_the_lower_hash() {
    let both = [A, B];
    assert_eq!(aks_order(((7, 3), B), ((7, 4), B), &both), AksOrder::Wins);
    assert_eq!(aks_order(((7, 4), A), ((7, 3), A), &both), AksOrder::Loses);
    // equal pairs: the sets decide, not the makers (orch's tie rule, 7778263408)
    assert_eq!(aks_order(((7, 4), B), ((7, 4), A), &both), AksOrder::Tie);
    assert_eq!(aks_order(((7, 4), A), ((7, 4), B), &both), AksOrder::Tie);
    let mut rng = TestRng::seeded(5);
    let x = aks::generate(4, 7, 1, true, 0, &mut rng).set;
    let y = aks::generate(4, 7, 1, true, 0, &mut rng).set;
    let lower_y = hash(&y.encode().unwrap()) < hash(&x.encode().unwrap());
    for (mx, my) in [(A, B), (B, A)] {
        assert_eq!(aks_wins((&x, mx), (&y, my), &both).unwrap(), lower_y, "the lower BLAKE3 of the 318 B set, whoever made it");
        assert_eq!(aks_wins((&y, my), (&x, mx), &both).unwrap(), !lower_y);
    }
    assert_eq!(aks_tie_wins(&x, &y).unwrap(), lower_y);
    assert!(!aks_wins((&x, A), (&x, A), &both).unwrap(), "the same set twice");
    assert!(!aks_wins((&x, A), (&x, B), &both).unwrap(), "the same set from another maker");
    assert!(!aks_tie_wins(&x, &x).unwrap());
    // the pair still ranks first
    let z = aks::generate(5, 7, 1, true, 0, &mut rng).set;
    assert!(aks_wins((&x, A), (&z, B), &both).unwrap());
    assert!(!aks_wins((&z, B), (&x, A), &both).unwrap());
}

#[test]
fn a_set_from_a_device_no_longer_in_the_own_manifest_always_loses() {
    // A (the lower id) was revoked; B is the only device left
    let left = [B];
    assert_eq!(aks_order(((7, 4), B), ((7, 4), A), &left), AksOrder::Loses, "on a tie the revoked device's set does not win");
    assert_eq!(aks_order(((7, 4), B), ((7, 9), A), &left), AksOrder::Loses, "nor with a higher version");
    assert_eq!(aks_order(((7, 9), A), ((7, 4), B), &left), AksOrder::Wins, "a stored set of the revoked device loses to the revoker's");
    assert_eq!(aks_order(((7, 4), A), ((7, 4), B), &left), AksOrder::Wins);
    assert_eq!(aks_order(((7, 4), A), ((7, 5), A), &left), AksOrder::Loses, "one revoked set never replaces another");
    // whatever the sets' hashes
    let mut rng = TestRng::seeded(6);
    let x = aks::generate(4, 7, 1, true, 0, &mut rng).set;
    let y = aks::generate(4, 7, 1, true, 0, &mut rng).set;
    assert!(!aks_wins((&x, B), (&y, A), &left).unwrap() && !aks_wins((&y, B), (&x, A), &left).unwrap());
    assert!(aks_wins((&x, A), (&y, B), &left).unwrap() && aks_wins((&y, A), (&x, B), &left).unwrap());
}

#[test]
fn the_manifest_version_ranks_first() {
    let both = [A, B];
    assert_eq!(aks_order(((7, u64::MAX), A), ((8, 1), B), &both), AksOrder::Wins, "a newer manifest beats any version under an older one");
    assert_eq!(aks_order(((8, 1), B), ((7, u64::MAX), A), &both), AksOrder::Loses);
    assert_eq!(aks_order(((8, 5), B), ((8, 5), A), &both), AksOrder::Tie, "equal pairs: the sets decide");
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

/// §4.4, "Re-sending" (orch 7768363794): the session's device must be current; the op's maker is
/// that device, or, for a re-sent op, a current device or one of the manifest's revoked list.
#[test]
fn a_re_sent_op_may_carry_another_makers_id() {
    let own = [A, B];
    let revoked = [GONE];
    let stranger = [7u8; 16];
    assert!(op_sender_ok(&id(5, A), &A, &own, &revoked));
    assert!(op_sender_ok(&id(5, B), &A, &own, &revoked), "a current device's op re-sent by A");
    assert!(op_sender_ok(&id(5, GONE), &A, &own, &revoked), "a revoked device's op re-sent by A");
    assert!(!op_sender_ok(&id(5, stranger), &A, &own, &revoked), "a maker in neither list");
    assert!(!op_sender_ok(&id(5, A), &GONE, &own, &revoked), "never over a revoked device's session");
    assert!(!op_sender_ok(&id(5, GONE), &GONE, &own, &revoked));
    // the header rule stays strict
    assert!(!sender_ok(&id(5, B), &A, &own));
    let mut c = SyncClock::new(1).unwrap();
    assert!(c.accept_op(&id(5, stranger), &A, &own, &revoked).is_err());
    assert_eq!(c.counter(), 1, "a refused op does not move the clock");
    c.accept_op(&id(5, GONE), &A, &own, &revoked).unwrap();
    assert_eq!(c.counter(), 5);
}
