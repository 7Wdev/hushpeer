//! Lost sync ops (M5a §4.4): the keyed key hash, digests, list pages, what each side re-sends
//! (the forced key-hash collision and kind 7 by its version pair included), and the pace.

use hp_crypto::labels::{SYNC_DIGEST, SYNC_KEY_HASH};
use hp_crypto::{derive_key, keyed_hash, SecretBytes};
use hp_identity::sync::SyncClock;
use hp_identity::syncrepair::*;
use hp_wire::consts::{PREKEY_FUTURE_SKEW, SYNC_DIGEST_GAP, SYNC_LIST_MAX, SYNC_RESEND_MAX};
use hp_wire::sync::{sync_kind, ListEntry, ListStamp, OpId, SyncBody, SyncList, SyncOp};

const A: [u8; 16] = [1; 16];
const B: [u8; 16] = [2; 16];
const GONE: [u8; 16] = [3; 16];
const OWN: [u8; 32] = [9; 32];

fn hk(seed: u8) -> SyncHashKey {
    SyncHashKey::derive(&SecretBytes::from_array([seed; 32]))
}

fn id(counter: u64, device_id: [u8; 16]) -> OpId {
    OpId { counter, device_id }
}

fn e(hash: u8, counter: u64, device_id: [u8; 16]) -> ListEntry {
    ListEntry { key_hash: [hash; 8], stamp: ListStamp::Counter(counter), device_id }
}

fn aks(mv: u64, av: u64, maker: [u8; 16]) -> ListEntry {
    aks_entry(&hk(7), &OWN, mv, av, maker).unwrap()
}

#[test]
fn the_key_hash_is_keyed_by_the_account_and_the_kind() {
    let k = hk(7);
    let acc = [0x40u8; 32];
    let h = k.key_hash(sync_kind::CONTACT_REMOVED, &acc);
    // BLAKE3-keyed(derive_key(SYNC_KEY_HASH, root_seed), kind ‖ key)[..8]
    let key: SecretBytes<32> = derive_key(&SYNC_KEY_HASH, &[7u8; 32]);
    let mut m = vec![sync_kind::CONTACT_REMOVED];
    m.extend_from_slice(&acc);
    assert_eq!(h[..], keyed_hash(&key, &m)[..8]);
    assert_eq!(k.expose_secret(), key.expose_secret());
    assert_eq!(SyncHashKey::from_secret(key).key_hash(sync_kind::CONTACT_REMOVED, &acc), h);
    // another kind, another key, another account: unrelated
    assert_ne!(k.key_hash(sync_kind::CONTACT_ADDED, &acc), h);
    assert_ne!(k.key_hash(sync_kind::CONTACT_REMOVED, &[0x41; 32]), h);
    assert_ne!(hk(8).key_hash(sync_kind::CONTACT_REMOVED, &acc), h, "without the account's key the hash means nothing");
    // the entries take only kinds of the digest, and kind 7 only by its version pair
    let ok = lww_entry(&k, sync_kind::CONTACT_REMOVED, &acc, id(5, A)).unwrap();
    assert_eq!(ok, ListEntry { key_hash: h, stamp: ListStamp::Counter(5), device_id: A });
    for kind in [0, sync_kind::AKS_UPDATE, sync_kind::REQUEST_DONE, sync_kind::BACKUP_POSTED, sync_kind::CONTACT_PRESENCE, sync_kind::SYNC_DIGEST, sync_kind::SYNC_LIST] {
        assert!(lww_entry(&k, kind, &acc, id(5, A)).is_err(), "{kind}");
    }
    assert!(lww_entry(&k, sync_kind::SETTING, &[], id(5, A)).is_err());
    assert!(lww_entry(&k, sync_kind::CONTACT_REMOVED, &acc, id(0, A)).is_err());
    assert!(lww_entry(&k, sync_kind::CONTACT_REMOVED, &acc, id(5, [0; 16])).is_err());
    assert!(aks_entry(&k, &OWN, 0, 1, A).is_err());
    assert!(aks_entry(&k, &OWN, 1, 0, A).is_err());
    // a shrunk deletion is the entry it was before it shrank
    assert_eq!(gone_entry(sync_kind::CONTACT_REMOVED, h, id(5, A)).unwrap(), ok);
    assert!(gone_entry(sync_kind::CONTACT_ADDED, h, id(5, A)).is_err());
    assert!(gone_entry(sync_kind::INVITE_REVOKED, h, id(5, A)).is_ok());
    // a Block with its Unblock, or a lone Unblock, shrinks too (§4.3, Q-S20)
    assert!(gone_entry(sync_kind::BLOCK, h, id(5, A)).is_ok());
    assert!(gone_entry(sync_kind::UNBLOCK, h, id(5, A)).is_ok());
    assert!(gone_entry(sync_kind::CONTACT_UPDATE, h, id(5, A)).is_err());
}

#[test]
fn a_digest_depends_on_the_entries_only() {
    let one = vec![e(1, 5, A), e(2, 7, B), e(3, 9, A)];
    let mut shuffled = vec![one[2], one[0], one[1], one[0]];
    let d1 = build_digest(|k| Ok(if k == sync_kind::CONTACT_ADDED { one.clone() } else { vec![] })).unwrap();
    let d2 = build_digest(|k| Ok(if k == sync_kind::CONTACT_ADDED { std::mem::take(&mut shuffled) } else { vec![] })).unwrap();
    assert_eq!(d1, d2, "order and exact repeats do not matter");
    // derive_key(SYNC_DIGEST, kind ‖ entries)[..16]
    let mut m = vec![sync_kind::CONTACT_ADDED];
    for x in &one {
        x.put(&mut m);
    }
    let full: SecretBytes<32> = derive_key(&SYNC_DIGEST, &m);
    assert_eq!(d1.get(sync_kind::CONTACT_ADDED).unwrap()[..], full.expose_secret()[..16]);
    assert_eq!(d1.get(sync_kind::CONTACT_ADDED), Some(&kind_digest(sync_kind::CONTACT_ADDED, &kind_entries(sync_kind::CONTACT_ADDED, one.clone()).unwrap())));
    // an empty kind has a digest of its own, per kind
    assert_eq!(d1.get(sync_kind::BLOCK), Some(&kind_digest(sync_kind::BLOCK, &[])));
    assert_ne!(kind_digest(sync_kind::BLOCK, &[]), kind_digest(sync_kind::UNBLOCK, &[]));
    // one counter more, and only that kind differs
    let d3 = build_digest(|k| Ok(if k == sync_kind::CONTACT_ADDED { vec![e(1, 5, A), e(2, 8, B), e(3, 9, A)] } else { vec![] })).unwrap();
    assert_eq!(kinds_to_list(&d1, &d3), vec![sync_kind::CONTACT_ADDED]);
    assert!(kinds_to_list(&d1, &d2).is_empty());
    // it travels as a SyncDigest
    let op = SyncOp { id: id(3, A), body: SyncBody::SyncDigest(d1.clone()) };
    match SyncOp::decode(&op.encode().unwrap()).unwrap().body {
        SyncBody::SyncDigest(back) => assert_eq!(back, d1),
        b => panic!("{b:?}"),
    }
    // entries that do not fit their kind are refused
    assert!(build_digest(|k| Ok(if k == sync_kind::AKS_UPDATE { vec![e(1, 5, A)] } else { vec![] })).is_err());
    assert!(build_digest(|k| Ok(if k == sync_kind::CONTACT_ADDED { vec![aks(1, 1, A)] } else { vec![] })).is_err());
    assert!(build_digest(|k| Ok(if k == sync_kind::AKS_UPDATE { vec![aks(1, 1, A), aks(1, 2, A)] } else { vec![] })).is_err(), "one key");
    assert!(kind_entries(sync_kind::REQUEST_DONE, vec![]).is_err());
}

#[test]
fn lists_are_cut_into_full_pages_and_joined_in_any_order() {
    let n = 2 * SYNC_LIST_MAX + 1;
    let all: Vec<ListEntry> = (0..n as u32)
        .map(|i| {
            let mut h = [0u8; 8];
            h[4..].copy_from_slice(&i.to_be_bytes());
            ListEntry { key_hash: h, stamp: ListStamp::Counter(u64::from(i) + 1), device_id: A }
        })
        .collect();
    let pages = build_lists(sync_kind::CONTACT_PREKEY, all.iter().rev().copied().collect()).unwrap();
    assert_eq!(pages.len(), 3);
    assert_eq!(pages.iter().map(|p| p.entries.len()).collect::<Vec<_>>(), vec![SYNC_LIST_MAX, SYNC_LIST_MAX, 1]);
    // each page goes on the wire, and back
    let back: Vec<SyncList> = pages
        .iter()
        .map(|p| match SyncOp::decode(&SyncOp { id: id(4, A), body: SyncBody::SyncList(p.clone()) }.encode().unwrap()).unwrap().body {
            SyncBody::SyncList(l) => l,
            b => panic!("{b:?}"),
        })
        .collect();
    let shuffled = vec![back[2].clone(), back[0].clone(), back[1].clone()];
    assert_eq!(join_pages(sync_kind::CONTACT_PREKEY, &shuffled).unwrap(), all);
    // a page missing, twice, of another kind or of another count
    assert!(join_pages(sync_kind::CONTACT_PREKEY, &back[..2]).is_err());
    assert!(join_pages(sync_kind::CONTACT_PREKEY, &[back[0].clone(), back[0].clone(), back[2].clone()]).is_err());
    assert!(join_pages(sync_kind::CONTACT_ADDED, &back).is_err());
    assert!(join_pages(sync_kind::CONTACT_PREKEY, &[]).is_err());
    let mut other = back.clone();
    other[2] = SyncList { pages: 4, page: 3, ..back[2].clone() };
    assert!(join_pages(sync_kind::CONTACT_PREKEY, &other).is_err());
    // the order holds across pages: a last page whose entry sorts before page 1's is refused
    let mut swapped = back.clone();
    swapped[2].entries = vec![e(0, 1, A)];
    assert!(join_pages(sync_kind::CONTACT_PREKEY, &swapped).is_err());
    // no entries: one empty page
    let empty = build_lists(sync_kind::INVITE_REVOKED, vec![]).unwrap();
    assert_eq!(empty, vec![SyncList { kind: sync_kind::INVITE_REVOKED, page: 0, pages: 1, entries: vec![] }]);
    assert!(join_pages(sync_kind::INVITE_REVOKED, &empty).unwrap().is_empty());
}

/// A lost op: the side that holds it re-sends it; the side that lacks it learns that the peer
/// holds newer and sends its own list.
#[test]
fn the_side_that_holds_more_re_sends() {
    let own = [A, B];
    let a = vec![e(1, 5, A), e(2, 7, B)];
    let b = vec![e(1, 5, A)];
    let at_a = compare(sync_kind::BLOCK, &a, &b, &own);
    assert_eq!(at_a, ListCompare { resend: vec![e(2, 7, B)], more: false, they_hold_newer: false });
    let at_b = compare(sync_kind::BLOCK, &b, &a, &own);
    assert_eq!(at_b, ListCompare { resend: vec![], more: false, they_hold_newer: true });
    // a greater op id for one key: (counter, device)
    let at_a = compare(sync_kind::BLOCK, &[e(1, 6, A)], &[e(1, 5, B)], &own);
    assert_eq!(at_a.resend, vec![e(1, 6, A)]);
    let at_a = compare(sync_kind::BLOCK, &[e(1, 5, A)], &[e(1, 5, B)], &own);
    assert!(at_a.resend.is_empty() && at_a.they_hold_newer, "equal counters: the higher device id is greater");
    // a re-sent op keeps its maker's id, even a revoked maker's: the order is the op's alone
    let at_a = compare(sync_kind::BLOCK, &[e(1, 9, GONE)], &[e(1, 5, B)], &own);
    assert_eq!(at_a.resend, vec![e(1, 9, GONE)]);
    // the same entries: nothing
    assert_eq!(compare(sync_kind::BLOCK, &a, &a, &own), ListCompare::default());
}

/// Orch: if two keys of one kind share a key hash, the side that notices sends both ops in full.
#[test]
fn a_forced_key_hash_collision_sends_both_ops() {
    let own = [A, B];
    // A holds two keys under hash 1 (counters 5 and 9); B holds only the first
    let a = vec![e(1, 5, A), e(1, 9, A), e(2, 3, B)];
    let b = vec![e(1, 5, A), e(2, 3, B)];
    let at_a = compare(sync_kind::CONTACT_ADDED, &a, &b, &own);
    assert_eq!(at_a.resend, vec![e(1, 9, A)], "everything under the shared hash that B lacks");
    assert!(!at_a.they_hold_newer);
    let at_b = compare(sync_kind::CONTACT_ADDED, &b, &a, &own);
    assert!(at_b.resend.is_empty());
    assert!(at_b.they_hold_newer);
    // B holds a newer op for one of the keys and lacks the other: B sends its op, A sends both
    // of its own (neither is B's), so whichever op is newest for each key wins on both sides
    let b = vec![e(1, 12, B), e(2, 3, B)];
    let at_a = compare(sync_kind::CONTACT_ADDED, &a, &b, &own);
    assert_eq!(at_a.resend, vec![e(1, 5, A), e(1, 9, A)]);
    assert!(at_a.they_hold_newer);
    let at_b = compare(sync_kind::CONTACT_ADDED, &b, &a, &own);
    assert_eq!(at_b.resend, vec![e(1, 12, B)]);
    assert!(at_b.they_hold_newer);
    // the collision travels in one list: both entries, in order
    let pages = build_lists(sync_kind::CONTACT_ADDED, a.clone()).unwrap();
    let l = SyncList::decode(&pages[0].encode().unwrap()).unwrap();
    assert_eq!(l.entries, a);
}

/// The Stand-in's case 2: kind 7 compares by `(manifest_version, aks_version)` through the
/// `aks_order` rule, never by the counter, and a revoked maker's set never wins.
#[test]
fn kind_7_compares_by_the_version_pair() {
    let own = [A, B];
    let k = sync_kind::AKS_UPDATE;
    // D1's set: version 100; D2's: version 99 (its op had the higher counter, which is not listed)
    let d1 = vec![aks(1, 100, A)];
    let d2 = vec![aks(1, 99, B)];
    assert_eq!(compare(k, &d1, &d2, &own).resend, d1, "D1 re-sends the winner");
    let at_d2 = compare(k, &d2, &d1, &own);
    assert!(at_d2.resend.is_empty(), "D2 never re-sends its losing set");
    assert!(at_d2.they_hold_newer);
    // the manifest version comes first (a revocation raises it; aks_version restarts from now)
    assert!(entry_greater(k, &aks(2, 1, B), &aks(1, 1_000_000, A), &own));
    assert!(!entry_greater(k, &aks(1, 1_000_000, A), &aks(2, 1, B), &own));
    // equal pairs: the sets' bytes decide (the lower BLAKE3, orch's tie rule), and a list has
    // none, so entries of different makers are each greater: both sides re-send, and the
    // receiver ranks the sets; one maker's entry is one op, never greater
    assert!(entry_greater(k, &aks(1, 100, A), &aks(1, 100, B), &own));
    assert!(entry_greater(k, &aks(1, 100, B), &aks(1, 100, A), &own));
    assert!(!entry_greater(k, &aks(1, 100, A), &aks(1, 100, A), &own));
    let (ta, tb) = (vec![aks(1, 100, A)], vec![aks(1, 100, B)]);
    assert_eq!(compare(k, &ta, &tb, &own).resend, ta, "A re-sends its set");
    assert_eq!(compare(k, &tb, &ta, &own).resend, tb, "and B its own");
    assert!(compare(k, &ta, &ta, &own).resend.is_empty(), "the same op on both sides: nothing to send");
    // a revoked maker's entry still never wins a tie
    assert!(!entry_greater(k, &aks(1, 100, GONE), &aks(1, 100, A), &own));
    assert!(entry_greater(k, &aks(1, 100, A), &aks(1, 100, GONE), &own));
    // a set made by a device no longer in the own manifest never wins and loses to any current one
    let revoked = vec![aks(9, 9, GONE)];
    assert!(compare(k, &revoked, &d2, &own).resend.is_empty());
    assert_eq!(compare(k, &d2, &revoked, &own).resend, d2);
    assert!(!entry_greater(k, &aks(9, 9, GONE), &aks(1, 1, GONE), &own));
    // the entry is 40 bytes, the pair in place of the counter
    let x = aks(3, 4, A);
    let b = x.to_bytes();
    assert_eq!(b.len(), 40);
    assert_eq!(b[8..16], 3u64.to_be_bytes());
    assert_eq!(b[16..24], 4u64.to_be_bytes());
    assert_eq!(b[24..], A);
    // stamps that do not fit the kind are never greater
    assert!(!entry_greater(k, &e(1, 9, A), &e(1, 1, B), &own));
    assert!(!entry_greater(sync_kind::BLOCK, &aks(9, 9, A), &aks(1, 1, B), &own));
}

#[test]
fn a_round_re_sends_at_most_sync_resend_max() {
    let ours: Vec<ListEntry> = (0..300u16)
        .map(|i| {
            let mut h = [0u8; 8];
            h[6..].copy_from_slice(&i.to_be_bytes());
            ListEntry { key_hash: h, stamp: ListStamp::Counter(1), device_id: A }
        })
        .collect();
    let c = compare(sync_kind::CONTACT_PREKEY, &ours, &[], &[A]);
    assert_eq!(c.resend.len(), SYNC_RESEND_MAX);
    assert_eq!(c.resend[..], ours[..SYNC_RESEND_MAX], "the lowest first, so rounds go through all");
    assert!(c.more);
    let c = compare(sync_kind::CONTACT_PREKEY, &ours[SYNC_RESEND_MAX..], &[], &[A]);
    assert!(!c.more);
}

#[test]
fn digests_and_lists_are_paced_per_peer() {
    let gap = SYNC_DIGEST_GAP.as_millis() as u64;
    let mut p = RepairPace::default();
    let t = 1_770_000_000_000;
    assert!(p.take_digest(A, t));
    assert!(!p.take_digest(A, t + 1), "a second trigger within the hour coalesces");
    assert!(!p.take_digest(A, t + gap - 1));
    assert!(p.take_digest(B, t + 1), "another peer has its own pace");
    assert!(p.take_digest(A, t + gap));
    assert!(!p.take_digest(A, t + gap - PREKEY_FUTURE_SKEW.as_millis() as u64), "a clock that went back (within the skew) counts as no time passed");
    // lists: one round per kind per peer per hour
    assert!(p.take_list(A, sync_kind::BLOCK, t));
    assert!(!p.take_list(A, sync_kind::BLOCK, t + 5));
    assert!(p.take_list(A, sync_kind::UNBLOCK, t + 5));
    assert!(p.take_list(B, sync_kind::BLOCK, t + 5));
    assert!(p.take_list(A, sync_kind::BLOCK, t + gap));
    assert!(!p.take_list(A, sync_kind::REQUEST_DONE, t), "not a digest kind");
    // a revoked device is forgotten
    p.forget(&A);
    assert!(p.take_digest(A, t + gap + 1));
    assert!(p.take_list(A, sync_kind::UNBLOCK, t + gap + 1));
}

#[test]
fn the_repair_header_is_the_clock_as_it_stands() {
    let c = SyncClock::new(0).unwrap();
    assert_eq!(repair_op_id(&c, A), None, "a device that has seen no op has nothing to repair");
    let mut c = SyncClock::new(41).unwrap();
    assert_eq!(repair_op_id(&c, A), Some(id(41, A)));
    assert_eq!(c.counter(), 41, "not advanced");
    assert_eq!(c.next(A).unwrap(), id(42, A));
    // the receiver's usual checks take it
    let mut r = SyncClock::new(40).unwrap();
    r.accept(&id(41, A), &A, &[A, B]).unwrap();
    assert_eq!(r.counter(), 41);
}

/// Q-S1 and the orphan rule (§4.4): a removal deletes its key's covered rows with a lower id; with
/// no head row left, the rest of kinds 2 and 3 (9 and 10) go whatever their ids.
#[test]
fn a_removal_deletes_its_rows_and_the_orphans() {
    let x = [5u8; 32];
    let mut k2 = x.to_vec();
    k2.extend_from_slice(&A);
    // the Stand-in's case: an update (3, B) higher than the removal (3, A), the contact gone
    let rows: Vec<(u8, &[u8], OpId)> = vec![(1, &x, id(1, A)), (2, &k2, id(2, A)), (3, &x, id(3, B))];
    assert_eq!(removal_deletes(sync_kind::CONTACT_REMOVED, id(3, A), &rows), vec![0, 1, 2]);
    // a contact added again by a newer op stays, with its newer rows
    let rows: Vec<(u8, &[u8], OpId)> = vec![(1, &x, id(9, B)), (2, &k2, id(2, A)), (3, &x, id(10, A))];
    assert_eq!(removal_deletes(sync_kind::CONTACT_REMOVED, id(5, A), &rows), vec![1]);
    // InviteRevoked: kind 8 checked, 9 and 10 deleted
    let t = [7u8; 8];
    let mut k10 = t.to_vec();
    k10.extend_from_slice(&3u32.to_be_bytes());
    let rows: Vec<(u8, &[u8], OpId)> = vec![(9, &t, id(8, B)), (10, &k10, id(9, B))];
    assert_eq!(removal_deletes(sync_kind::INVITE_REVOKED, id(4, A), &rows), vec![0, 1]);
    let rows: Vec<(u8, &[u8], OpId)> = vec![(8, &t, id(6, B)), (9, &t, id(8, B))];
    assert_eq!(removal_deletes(sync_kind::INVITE_REVOKED, id(4, A), &rows), Vec::<usize>::new());
    assert!(removal_deletes(sync_kind::BLOCK, id(4, A), &rows).is_empty());
    // the tables of what an op needs and what guards it
    assert_eq!(owner_key(2, &k2), Some(&x[..]));
    assert_eq!(owner_key(10, &k10), Some(&t[..]));
    assert_eq!(owner_key(5, &x), None);
    assert_eq!((needs(2), needs(3), needs(9), needs(10), needs(5), needs(6), needs(1)), (Some(1), Some(1), Some(8), Some(8), None, None, None));
    for k in [1u8, 2, 3] {
        assert_eq!(guarded_by(k), Some(4));
    }
    for k in [8u8, 9, 10] {
        assert_eq!(guarded_by(k), Some(11));
    }
    assert_eq!(guarded_by(5), None);
}

/// Orch 7788362695 and 7788431187: a released slot is rebuilt as state 3 with the account, the key
/// and the times all zero; it encodes and parses as a `MailboxChoice`.
#[test]
fn a_released_mailbox_is_rebuilt_with_zeros() {
    let m = released_mailbox_choice(2).unwrap();
    assert_eq!((m.slot, m.state, m.account_id, *m.key.expose_secret(), m.asked_ms, m.listen_until_epoch), (2, 3, [0; 32], [0; 32], 0, None));
    let op = SyncOp { id: id(4, A), body: SyncBody::MailboxChoice(m) }.encode().unwrap();
    match SyncOp::decode(&op).unwrap().body {
        SyncBody::MailboxChoice(b) => assert_eq!((b.slot, b.state, b.account_id), (2, 3, [0; 32])),
        b => panic!("{b:?}"),
    }
    assert!(released_mailbox_choice(5).is_err());
}

/// Orch 7788362695 points 5 and 6: the digest waits for the pending ops, an hour at most; a list
/// goes over a live link, or through a mailbox after 7 days without one.
#[test]
fn digest_timing_and_list_routes() {
    let h = SYNC_DIGEST_GAP.as_millis() as u64;
    assert!(digest_after_pending(0, 1_000, 1_000));
    assert!(!digest_after_pending(3, 1_000, 1_000 + h - 1));
    assert!(digest_after_pending(3, 1_000, 1_000 + h));
    assert!(!digest_after_pending(3, 1_000, 10), "a clock that went back counts as no time");
    let week = 7 * 24 * h;
    assert_eq!(list_route(true, 0, 0), Some(ListRoute::Link));
    assert_eq!(list_route(false, 1_000, 1_000 + week - 1), None);
    assert_eq!(list_route(false, 1_000, 1_000 + week), Some(ListRoute::Mailbox));
    assert_eq!(list_route(false, 1_000, 5), None);
}

/// Stand-in's review of 6b, point 2: a time kept under a clock that ran fast does not stop the
/// pace for as long as the clock was ahead (`due::due`): more than `PREKEY_FUTURE_SKEW` ahead of
/// the clock it counts as due now; within the skew, a clock that went back counts as no time.
#[test]
fn a_time_kept_under_a_fast_clock_does_not_stop_the_pace() {
    let h = SYNC_DIGEST_GAP.as_millis() as u64;
    let skew = PREKEY_FUTURE_SKEW.as_millis() as u64;
    let t = 1_770_000_000_000;
    let fast = t + 365 * 24 * h;
    let mut p = RepairPace::default();
    assert!(p.take_digest(A, fast));
    assert!(!p.take_digest(A, fast - skew), "within the skew: no time passed");
    assert!(p.take_digest(A, t), "a digest sent under a clock a year fast does not stop the next for a year");
    assert!(p.take_list(A, sync_kind::BLOCK, fast));
    assert!(p.take_list(A, sync_kind::BLOCK, t));
    let mut m = RepairMemory::default();
    let (d1, d2, d3) = ([1u8; 16], [2u8; 16], [3u8; 16]);
    assert!(m.start_digest(A, fast));
    assert!(m.start_digest(A, t), "the round's pace");
    assert_eq!(m.take_list(A, 3, d1, d2, fast), ListGate::Send);
    assert_eq!(m.take_list(A, 3, d3, d2, t), ListGate::Send, "the list's pace");
    // a digest held back under the fast clock is due an hour after it: due now once the clock is
    // right; one due within the hour (plus the skew) still waits
    assert!(m.start_digest(B, fast) && !m.start_digest(B, fast + 1));
    assert_eq!(m.take_due(t, |_| true), vec![B], "a held digest due a year on is due now");
    assert!(m.start_digest(B, t + h) && !m.start_digest(B, t + h + 1));
    assert!(m.take_due(t + h + 1, |_| true).is_empty(), "within the hour it waits");
    assert!(m.start_digest(GONE, fast));
    m.cut(GONE, t + h + 1);
    assert_eq!(m.take_due(t + h + 1, |_| true), vec![GONE], "a cut after a digest under the fast clock is due now");
    // the digest after the pending ops: an hour after the link came up, or now if that is ahead
    assert!(!digest_after_pending(3, t + skew, t), "within the skew it waits");
    assert!(digest_after_pending(3, fast, t));
}

/// Q-S4, Q-S8, Q-S9, Q-S11, Q-S16: what the repair keeps in memory per peer.
#[test]
fn repair_memory_rounds_stops_and_due_digests() {
    let h = SYNC_DIGEST_GAP.as_millis() as u64;
    let mut m = RepairMemory::default();
    // a digest starts a round; one within the hour is held and due at its end
    assert!(m.start_digest(A, 0));
    assert!(m.aks_once(A));
    assert!(!m.aks_once(A), "once per round");
    assert!(m.send_back_once(A, 4, &[5; 32]));
    assert!(!m.send_back_once(A, 4, &[5; 32]));
    assert!(m.send_back_once(A, 4, &[6; 32]), "per key");
    assert!(m.send_back_once(B, 4, &[5; 32]), "per peer");
    assert!(!m.start_digest(A, 10));
    assert!(!m.aks_once(A), "a held digest starts no round");
    assert!(m.take_due(h - 1, |_| true).is_empty());
    assert!(m.take_due(h, |_| false).is_empty(), "only over a link");
    assert_eq!(m.take_due(h, |_| true), vec![A]);
    assert!(m.take_due(h, |_| true).is_empty(), "taken off");
    // a received digest starts a round too
    m.digest_received(A);
    assert!(m.aks_once(A));
    assert!(m.send_back_once(A, 4, &[5; 32]));
    // the cut: due at max(now, last digest + 1 h)
    m.cut(A, 100);
    assert!(m.take_due(h - 1, |_| true).is_empty());
    assert_eq!(m.take_due(h, |_| true), vec![A]);
    m.cut(B, 500);
    assert_eq!(m.take_due(500 + h, |_| true), vec![B], "no digest yet: now + 1 h");
    // lists: the pace, then the stop on an unchanged pair of digests
    let (d1, d2, d3) = ([1u8; 16], [2u8; 16], [3u8; 16]);
    assert_eq!(m.take_list(A, 3, d1, d2, 0), ListGate::Send);
    assert_eq!(m.take_list(A, 3, d1, d3, 1), ListGate::Paced);
    assert_eq!(m.take_list(A, 3, d1, d2, h), ListGate::Stopped);
    assert_eq!(m.take_list(A, 3, d3, d2, h), ListGate::Send, "a local change ends the stop");
    assert_eq!(m.take_list(A, 4, d3, d2, h), ListGate::Send, "per kind");
    assert_eq!(m.take_list(A, 12, d3, d2, h), ListGate::Paced, "not a digest kind");
    assert_eq!(m.take_list(A, 3, d3, d2, 2 * h), ListGate::Stopped);
    m.clear_stops();
    assert_eq!(m.take_list(A, 3, d3, d2, 2 * h), ListGate::Send, "the daily trigger clears the stops");
    m.forget(&A);
    assert!(m.start_digest(A, 2 * h + 1), "a revoked device is forgotten");
}

/// §4.4 (orch): a list that never left (its live link went down before it was sent) lifts its
/// stop, so the next round sends it again; the pace stays, and a list that did go stops again.
#[test]
fn a_list_not_sent_lifts_its_stop_but_keeps_its_pace() {
    let h = SYNC_DIGEST_GAP.as_millis() as u64;
    let mut m = RepairMemory::default();
    let (d1, d2) = ([1u8; 16], [2u8; 16]);
    assert_eq!(m.take_list(A, 3, d1, d2, 0), ListGate::Send);
    assert_eq!(m.take_list(B, 3, d1, d2, 0), ListGate::Send);
    m.list_not_sent(A, 3);
    assert_eq!(m.take_list(A, 3, d1, d2, 1), ListGate::Paced, "the pace stays");
    assert_eq!(m.take_list(A, 3, d1, d2, h), ListGate::Send, "the stop is lifted: it goes again");
    assert_eq!(m.take_list(B, 3, d1, d2, h), ListGate::Stopped, "another peer's stop stays");
    assert_eq!(m.take_list(A, 3, d1, d2, 2 * h), ListGate::Stopped, "this one went: stopped again");
}

/// Pages buffer per peer and kind until the last arrives, in any order; a bad join drops them.
#[test]
fn repair_memory_joins_pages() {
    let mut m = RepairMemory::default();
    let n = SYNC_LIST_MAX + 1;
    let es: Vec<ListEntry> = (0..n as u32).map(|i| ListEntry { key_hash: [0, 0, 0, 0, (i >> 24) as u8, (i >> 16) as u8, (i >> 8) as u8, i as u8], ..e(0, 1, A) }).collect();
    let pages = build_lists(sync_kind::SETTING, es.clone()).unwrap();
    assert_eq!(pages.len(), 2);
    assert!(m.add_page(A, pages[1].clone()).is_none());
    let (k, got) = m.add_page(A, pages[0].clone()).unwrap().unwrap();
    assert_eq!((k, got), (sync_kind::SETTING, es));
    // the same page twice is refused, and the buffer is emptied
    assert!(m.add_page(B, pages[0].clone()).is_none());
    assert!(m.add_page(B, pages[0].clone()).unwrap().is_err());
    assert!(m.add_page(B, pages[1].clone()).is_none());
    let _ = SyncList::decode(&pages[0].encode().unwrap()).unwrap();
}
