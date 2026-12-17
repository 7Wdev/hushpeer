
/// Stand-in: on E the user removes contact B (op 5) and adds it again (op 7) while N is off. Ops
/// leave in ascending kind order (§4.4), so N gets the `ContactAdded` first and the older
/// `ContactRemoved` after it. B must stay a contact on N. (`ContactAdded` has no body yet, so its
/// row is written here.)
#[test]
fn si_r1_an_older_removal_does_not_delete_a_contact_added_again() {
    let mut p = linked("si-r1", 980);
    let (ed, own) = (p.e.account.device.device_id, own_n(&p));
    p.n_store.conn().execute("UPDATE sync_lww SET counter = 7 WHERE kind = 1 AND key = ?1", params![&B[..]]).unwrap();
    let is_contact = |s: &Store| s.conn().query_row("SELECT count(*) FROM contact WHERE account_id = ?1", [&B[..]], |r| r.get::<_, i64>(0)).unwrap() == 1;
    assert!(is_contact(&p.n_store), "control: N holds B");
    let op = SyncOp { id: OpId { counter: 5, device_id: ed }, body: SyncBody::ContactRemoved { account_id: B } };
    let hk = &p.hk;
    let a = p.n_store.transaction(|tx, _| Ok(syncstore::apply_op(tx, hk, &own, &mut RepairMemory::default(), Some(ed), &op, T0 + DAY).unwrap())).unwrap();
    assert!(a.stored, "control: the removal is a row of its own");
    let added: i64 = p.n_store.conn().query_row("SELECT counter FROM sync_lww WHERE kind = 1 AND key = ?1", [&B[..]], |r| r.get(0)).unwrap();
    assert_eq!(added, 7, "control: the newer ContactAdded stays, so both devices compare equal and nothing repairs this");
    assert!(is_contact(&p.n_store), "the older removal deleted the contact that was added again");
}

/// Control: a removal newer than the `ContactAdded` does delete the contact.
#[test]
fn si_r2_control_a_newer_removal_deletes_the_contact() {
    let mut p = linked("si-r2", 985);
    let (ed, own) = (p.e.account.device.device_id, own_n(&p));
    let op = SyncOp { id: OpId { counter: 5, device_id: ed }, body: SyncBody::ContactRemoved { account_id: B } };
    let hk = &p.hk;
    p.n_store.transaction(|tx, _| Ok(syncstore::apply_op(tx, hk, &own, &mut RepairMemory::default(), Some(ed), &op, T0 + DAY).unwrap())).unwrap();
    let n: i64 = p.n_store.conn().query_row("SELECT count(*) FROM contact WHERE account_id = ?1", [&B[..]], |r| r.get(0)).unwrap();
    assert_eq!(n, 0);
}
