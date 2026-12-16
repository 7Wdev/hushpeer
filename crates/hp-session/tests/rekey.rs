//! M4c (spec §2.6; S7 §9.4): the ML-KEM Braid with an HQC-1 rekey every `HQC_REKEY_EPOCHS`
//! epochs, driven directly: both sides derive the same key for every epoch, rekey epochs included,
//! with pieces lost and reordered; the rekey sizes are those of the spec.

use std::collections::BTreeMap;

use hp_crypto::params::{HQC_CIPHERTEXT_LEN, HQC_PUBLIC_KEY_LEN};
use hp_crypto::mlkem_incremental::CT1_LEN;
use hp_session::braid::{ct1_len, header_len, is_rekey, Braid, BraidMsg};
use hp_session::testkit::Drbg;
use hp_wire::consts::{HQC_REKEY_EPOCHS, PQ_PIECES_MAX};

#[test]
fn rekey_epochs_and_sizes() {
    assert_eq!(HQC_REKEY_EPOCHS, 30);
    assert!(!is_rekey(1) && !is_rekey(29) && is_rekey(30) && !is_rekey(31) && is_rekey(60));
    assert_eq!((header_len(29), header_len(30)), (64, 64 + HQC_PUBLIC_KEY_LEN));
    assert_eq!((ct1_len(29), ct1_len(30)), (CT1_LEN, CT1_LEN + HQC_CIPHERTEXT_LEN));
    assert_eq!((header_len(30), ct1_len(30)), (2305, 5393));
}

/// Two Braids in lockstep, each message delivered unless `drop(step)`; messages held back by
/// `delay(step)` arrive one step late (reordering). Returns each side's `epoch → key`.
fn lockstep(drop: impl Fn(u64) -> bool, delay: impl Fn(u64) -> bool, until: u64) -> (BTreeMap<u64, [u8; 32]>, BTreeMap<u64, [u8; 32]>) {
    let (mut a, mut b) = (Braid::init_alice(), Braid::init_bob());
    let (mut ra, mut rb) = (Drbg::new(30, "A"), Drbg::new(30, "B"));
    let (mut ka, mut kb) = (BTreeMap::new(), BTreeMap::new());
    let (mut late_ab, mut late_ba): (Vec<BraidMsg>, Vec<BraidMsg>) = (vec![], vec![]);
    let n = PQ_PIECES_MAX;
    let mut step = 0u64;
    while (a.epoch() <= until || b.epoch() <= until) && step < 200_000 {
        step += 1;
        let (m, _, k) = a.send(n, &mut ra).expect("send A");
        if let Some((e, k)) = k {
            ka.insert(e, *k.expose_secret());
        }
        let mut batch: Vec<BraidMsg> = std::mem::take(&mut late_ab);
        if !drop(step) {
            batch.push(m);
        }
        for m in batch {
            if delay(step) && late_ab.is_empty() {
                late_ab.push(m);
                continue;
            }
            if let Some((e, k)) = b.receive(&m).expect("receive B") {
                kb.insert(e, *k.expose_secret());
            }
        }
        let (m, _, k) = b.send(n, &mut rb).expect("send B");
        if let Some((e, k)) = k {
            kb.insert(e, *k.expose_secret());
        }
        let mut batch: Vec<BraidMsg> = std::mem::take(&mut late_ba);
        if !drop(step + 7) {
            batch.push(m);
        }
        for m in batch {
            if delay(step + 3) && late_ba.is_empty() {
                late_ba.push(m);
                continue;
            }
            if let Some((e, k)) = a.receive(&m).expect("receive A") {
                ka.insert(e, *k.expose_secret());
            }
        }
    }
    (ka, kb)
}

fn check(ka: &BTreeMap<u64, [u8; 32]>, kb: &BTreeMap<u64, [u8; 32]>, until: u64) {
    for e in 1..=until {
        let (x, y) = (ka.get(&e), kb.get(&e));
        assert!(x.is_some() && y.is_some(), "epoch {e}: A {} B {}", x.is_some(), y.is_some());
        assert_eq!(x, y, "epoch {e}");
    }
    // every epoch key is distinct
    let mut all: Vec<&[u8; 32]> = ka.values().collect();
    all.sort();
    all.dedup();
    assert_eq!(all.len(), ka.len());
}

#[test]
fn both_sides_agree_through_two_rekey_epochs() {
    let (ka, kb) = lockstep(|_| false, |_| false, 61);
    check(&ka, &kb, 61);
}

#[test]
fn both_sides_agree_through_two_rekey_epochs_with_loss_and_reordering() {
    // about a quarter of the messages lost, and some held back a step
    let (ka, kb) = lockstep(|s| s % 4 == 1, |s| s % 5 == 2, 61);
    check(&ka, &kb, 61);
}
