//! Own-device sync over the store (M5a §4.2 to §4.4, step 6b): `sync_hash_key` is made at
//! creation, restore and linking, and two linked devices apply, wait and repair lost ops in SQL by
//! the rules `syncsm` models.

mod common;

use common::*;
use hp_crypto::test_rng::TestRng;
use hp_identity::account;
use hp_identity::keys::DeviceKeys;
use hp_identity::manifest::build_manifest;
use hp_identity::prekey::create_spk;
use hp_identity::syncrepair::{RepairMemory, SyncHashKey};
use hp_identity::syncstore::{self, OwnDevices};
use hp_identity::transfer::export_state;
use hp_identity::Account;
use hp_platform::{InMemoryVault, NoAuth};
use hp_store::sql::{params, OptionalExtension};
use hp_store::Store;
use hp_wire::devrecord::UserText;
use hp_wire::sync::{sync_kind, OpId, SyncBody, SyncOp};

const DAY: u64 = 86_400_000;
const B: [u8; 32] = [0xB; 32];
const X: [u8; 32] = [0x5; 32];

/// E and N, linked: one account, two devices of its manifest.
struct Pair {
    e: Node,
    n_store: Store,
    n: Account,
    n_dir: std::path::PathBuf,
    hk: SyncHashKey,
}

impl Drop for Pair {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.n_dir);
    }
}

fn n_keys(seed: u64) -> DeviceKeys {
    DeviceKeys::generate(&mut TestRng::seeded(seed), &[])
}

/// E with contact B (and a `ContactAdded` row for it, as if made before the link), linked to N.
fn linked(name: &str, seed: u64) -> Pair {
    linked_with(name, seed, |_| {})
}

/// [`linked`], with `before` run on E's store just before its state is exported.
fn linked_with(name: &str, seed: u64, before: impl FnOnce(&Store)) -> Pair {
    let mut e = Node::new(name, seed);
    let keys = e.account.aik(&e.store, &mut e.vault, &mut NoAuth).unwrap();
    let b = Node::new(&format!("{name}-b"), seed + 1);
    let set_b = account::own_aks(&b.store, &b.account).unwrap();
    account::add_contact(&mut e.store, &B, "Bea", &set_b, T0, &mut e.rng).unwrap();
    // the ContactAdded that a sync-aware device made when B was added
    e.store.conn().execute("INSERT INTO sync_clock (id, counter) VALUES (1, 1)", []).unwrap();
    e.store.conn().execute("INSERT INTO sync_lww (kind, key, counter, device_id) VALUES (1, ?1, 1, ?2)", params![&B[..], &e.account.device.device_id[..]]).unwrap();
    let nk = n_keys(seed + 2);
    let (spk_record, spk_seed) = create_spk(&nk.dsk, nk.device_id, 1, T0 / 1000, &mut e.rng).unwrap();
    let (cur, _) = account::load_manifest(&e.store, &e.account.account_id).unwrap().unwrap();
    let devs = vec![e.account.device_entry(1), Account { account_id: e.account.account_id, aik_pub: keys.aik_pub.clone(), device: nk, display_name: String::new() }.device_entry(2)];
    let manifest = build_manifest(&keys.aik, devs, vec![], cur.version, 1, &mut e.rng).unwrap();
    let root = e.account.root_seed(&e.store, &mut e.vault, &mut NoAuth).unwrap();
    before(&e.store);
    let items = export_state(&e.store, &e.account, &root, &manifest, &spk_record).unwrap();
    let mut rng = TestRng::seeded(seed + 3);
    let n_dir = tmpdir(&format!("{name}-n"));
    let mut vault = InMemoryVault::new(&mut rng);
    let (n_store, n) = Account::create_from_link(&n_dir, &mut vault, &mut NoAuth, &mut rng, T0, n_keys(seed + 2), &spk_record, &spk_seed, items).unwrap();
    let own = e.account.account_id;
    account::accept_manifest(&mut e.store, &manifest, Some(&own), T0).unwrap();
    let hk = SyncHashKey::derive(&root);
    Pair { e, n_store, n, n_dir, hk }
}

fn own_e(p: &Pair) -> OwnDevices {
    OwnDevices::load(&p.e.store, &p.e.account).unwrap()
}

fn own_n(p: &Pair) -> OwnDevices {
    OwnDevices::load(&p.n_store, &p.n).unwrap()
}

fn nickname(store: &Store, acc: &[u8; 32]) -> Option<String> {
    store.conn().query_row("SELECT nickname FROM contact WHERE account_id = ?1", [&acc[..]], |r| r.get(0)).optional().unwrap().flatten()
}

fn blocked(store: &Store, acc: &[u8; 32]) -> bool {
    account::blocked(store, acc).unwrap()
}

fn update(nick: &str) -> SyncBody {
    SyncBody::ContactUpdate { account_id: B, nickname: UserText(nick.as_bytes().to_vec()), verified: true }
}

fn block(acc: [u8; 32]) -> SyncBody {
    SyncBody::Block { account_id: acc, blocked_ms: T0, source: 1 }
}

/// One exchange: what one side's `receive` answers goes to the other, until both are quiet.
/// Returns how many messages went.
fn exchange(p: &mut Pair, first: Vec<(bool, Vec<u8>)>, mem_e: &mut RepairMemory, mem_n: &mut RepairMemory, now: u64) -> usize {
    let (oe, on) = (own_e(p), own_n(p));
    let mut queue = first;
    let mut n = 0;
    while let Some((to_n, bytes)) = (!queue.is_empty()).then(|| queue.remove(0)) {
        n += 1;
        assert!(n < 200, "the rounds end");
        let ans = if to_n {
            syncstore::receive(&mut p.n_store, &p.hk, &on, mem_n, oe.device, &bytes, Some(hp_identity::syncrepair::ListRoute::Link), now).unwrap()
        } else {
            syncstore::receive(&mut p.e.store, &p.hk, &oe, mem_e, on.device, &bytes, Some(hp_identity::syncrepair::ListRoute::Link), now).unwrap()
        };
        queue.extend(ans.send.iter().map(|op| (!to_n, op.encode().unwrap().to_vec())));
    }
    n
}

#[test]
fn the_hash_key_is_made_at_creation_restore_and_linking() {
    let mut e = Node::new("ss-hk", 900);
    let root = e.account.root_seed(&e.store, &mut e.vault, &mut NoAuth).unwrap();
    let want = SyncHashKey::derive(&root);
    let got = syncstore::hash_key(&e.store).unwrap().expect("made at creation");
    assert_eq!(got.expose_secret(), want.expose_secret());
    // sealed under the device key: the column is not the key
    let sealed: Vec<u8> = e.store.conn().query_row("SELECT sync_hash_key_sealed FROM account", [], |r| r.get(0)).unwrap();
    assert!(!sealed.windows(32).any(|w| w == want.expose_secret()));
    // restore from the words: the same key
    let words = e.account.phrase(&e.store, &mut e.vault, &mut NoAuth).unwrap();
    let mut rng = TestRng::seeded(901);
    let dir = tmpdir("ss-hk-r");
    let mut vault = InMemoryVault::new(&mut rng);
    let (r_store, _) = Account::restore(&dir, words.expose_secret(), &mut vault, &mut NoAuth, &mut rng, T0, "E").unwrap();
    assert_eq!(syncstore::hash_key(&r_store).unwrap().unwrap().expose_secret(), want.expose_secret());
    drop(r_store);
    let _ = std::fs::remove_dir_all(&dir);
    // linking: N has E's key
    let p = linked("ss-hk-l", 910);
    let e_key = syncstore::hash_key(&p.e.store).unwrap().unwrap();
    assert_eq!(syncstore::hash_key(&p.n_store).unwrap().unwrap().expose_secret(), e_key.expose_secret());
}

#[test]
fn a_lost_contact_update_and_a_lost_block_are_repaired_by_one_round() {
    let mut p = linked("ss-round", 920);
    let oe = own_e(&p);
    syncstore::make_op(&mut p.e.store, &p.hk, &oe, update("Bee"), T0 + 10).unwrap();
    syncstore::make_op(&mut p.e.store, &p.hk, &oe, block(X), T0 + 20).unwrap();
    assert_eq!(nickname(&p.e.store, &B).as_deref(), Some("Bee"));
    assert!(blocked(&p.e.store, &X));
    // both wait for N, in kind order
    let w = syncstore::waiting(p.e.store.conn(), &p.n.device.device_id).unwrap();
    assert_eq!(w.iter().map(|x| x.kind).collect::<Vec<_>>(), vec![sync_kind::CONTACT_UPDATE, sync_kind::BLOCK]);
    // ... and are lost: they left, and never arrived
    p.e.store.conn().execute("DELETE FROM sync_pending", []).unwrap();
    assert_ne!(syncstore::digest(&p.e.store, &p.hk, &oe.account).unwrap(), syncstore::digest(&p.n_store, &p.hk, &oe.account).unwrap());

    let (mut me, mut mn) = (RepairMemory::default(), RepairMemory::default());
    assert!(me.start_digest(p.n.device.device_id, T0 + DAY));
    let d = syncstore::digest_op(&p.e.store, &p.hk, &oe).unwrap().unwrap();
    exchange(&mut p, vec![(true, d.encode().unwrap().to_vec())], &mut me, &mut mn, T0 + DAY);

    assert_eq!(syncstore::digest(&p.e.store, &p.hk, &oe.account).unwrap(), syncstore::digest(&p.n_store, &p.hk, &oe.account).unwrap());
    assert_eq!(nickname(&p.n_store, &B).as_deref(), Some("Bee"));
    assert!(blocked(&p.n_store, &X));
    assert_eq!(syncstore::clock(p.n_store.conn()).unwrap(), syncstore::clock(p.e.store.conn()).unwrap());
}

#[test]
fn a_rebuilt_unblock_names_the_stored_block_not_a_newer_one() {
    let mut p = linked("ss-unblock", 930);
    let (oe, on) = (own_e(&p), own_n(&p));
    let (b1, _) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, block(X), T0 + 10).unwrap();
    let (u1, _) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, SyncBody::Unblock { undoes: b1, account_id: X }, T0 + 20).unwrap();
    assert!(!blocked(&p.e.store, &X));
    // N blocks X again; its op reaches E before E's waiting ops leave
    p.n_store.conn().execute("INSERT INTO sync_clock (id, counter) VALUES (1, ?1) ON CONFLICT (id) DO UPDATE SET counter = excluded.counter", [u1.counter as i64]).unwrap();
    let (b2, _) = syncstore::make_op(&mut p.n_store, &p.hk, &on, block(X), T0 + 30).unwrap();
    assert!(b2 > u1);
    let op = syncstore::rebuild(p.n_store.conn(), sync_kind::BLOCK, &X).unwrap().unwrap();
    let a = syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut RepairMemory::default(), on.device, &op.encode().unwrap(), None, T0 + 40).unwrap();
    assert!(a.send.is_empty());
    assert!(blocked(&p.e.store, &X), "N's newer block stands on E");
    // E's waiting Unblock is rebuilt naming b1, and N stays blocked
    let w = syncstore::waiting(p.e.store.conn(), &on.device).unwrap();
    let ops: Vec<&SyncOp> = w.iter().filter_map(|x| x.op.as_ref()).collect();
    let un = ops.iter().find(|o| o.body.kind() == sync_kind::UNBLOCK).unwrap();
    assert!(matches!(un.body, SyncBody::Unblock { undoes, .. } if undoes == b1));
    assert_eq!(un.id, u1);
    for o in ops {
        syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &o.encode().unwrap(), None, T0 + 50).unwrap();
    }
    assert!(blocked(&p.n_store, &X), "an unblock of b1 does not undo b2");
}

#[test]
fn an_op_before_its_contact_leaves_no_row_and_a_removal_guards_its_key() {
    let mut p = linked("ss-rules", 940);
    let (oe, on) = (own_e(&p), own_n(&p));
    let c = [0xC; 32];
    // a ContactUpdate for an account with no ContactAdded row: dropped, no row, no change
    let op = SyncOp { id: OpId { counter: 5, device_id: oe.device }, body: SyncBody::ContactUpdate { account_id: c, nickname: UserText(b"Cee".to_vec()), verified: false } };
    syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &op.encode().unwrap(), None, T0).unwrap();
    assert!(syncstore::rebuild(p.n_store.conn(), sync_kind::CONTACT_UPDATE, &c).unwrap().is_none());
    assert_eq!(syncstore::clock(p.n_store.conn()).unwrap().counter(), 5, "the clock moved all the same");
    // E removes B; N then gets an older ContactUpdate: dropped
    let old = syncstore::rebuild(p.e.store.conn(), sync_kind::CONTACT_ADDED, &B).unwrap();
    assert!(old.is_none(), "ContactAdded has no body yet");
    syncstore::make_op(&mut p.e.store, &p.hk, &oe, SyncBody::ContactRemoved { account_id: B }, T0 + 10).unwrap();
    assert_eq!(nickname(&p.e.store, &B), None);
    let rm = syncstore::rebuild(p.e.store.conn(), sync_kind::CONTACT_REMOVED, &B).unwrap().unwrap();
    // the removal deleted the kind 1 row on E (lower id), so a ContactUpdate is now orphaned there
    assert!(syncstore::rebuild(p.e.store.conn(), sync_kind::CONTACT_UPDATE, &B).unwrap().is_none());
    syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &rm.encode().unwrap(), None, T0 + 20).unwrap();
    let n_contacts: i64 = p.n_store.conn().query_row("SELECT count(*) FROM contact WHERE account_id = ?1", [&B[..]], |r| r.get(0)).unwrap();
    assert_eq!(n_contacts, 0, "N removed B");
    let stale = SyncOp { id: OpId { counter: 1, device_id: oe.device }, body: update("Old") };
    syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &stale.encode().unwrap(), None, T0 + 30).unwrap();
    assert!(syncstore::rebuild(p.n_store.conn(), sync_kind::CONTACT_UPDATE, &B).unwrap().is_none());
    // 90 days on, the removal shrinks to sync_gone; the digest does not change
    let before = syncstore::digest(&p.n_store, &p.hk, &on.account).unwrap();
    assert_eq!(syncstore::shrink(&mut p.n_store, &p.hk, T0 + 91 * DAY).unwrap(), 1);
    assert_eq!(syncstore::digest(&p.n_store, &p.hk, &on.account).unwrap(), before);
    // an old ContactUpdate now hits sync_gone: dropped, and the removal is sent back once
    let mut mem = RepairMemory::default();
    let a = syncstore::receive(&mut p.n_store, &p.hk, &on, &mut mem, oe.device, &stale.encode().unwrap(), None, T0 + 92 * DAY).unwrap();
    assert_eq!(a.send.len(), 1);
    assert_eq!(a.send[0].id, rm.id);
    assert!(matches!(a.send[0].body, SyncBody::ContactRemoved { account_id } if account_id == B));
    let a = syncstore::receive(&mut p.n_store, &p.hk, &on, &mut mem, oe.device, &stale.encode().unwrap(), None, T0 + 92 * DAY).unwrap();
    assert!(a.send.is_empty(), "once per key per round");
}

#[test]
fn ops_from_a_device_outside_the_own_manifest_change_nothing() {
    let mut p = linked("ss-sender", 950);
    let on = own_n(&p);
    let stranger = [0x77; 16];
    let op = SyncOp { id: OpId { counter: 9, device_id: stranger }, body: block(X) };
    let a = syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), stranger, &op.encode().unwrap(), None, T0).unwrap();
    assert!(a.send.is_empty() && a.effects.is_empty());
    assert!(!blocked(&p.n_store, &X));
    assert_eq!(syncstore::clock(p.n_store.conn()).unwrap().counter(), 1, "the clock did not move");
    // a digest whose header names another device than the session's: dropped
    let oe = own_e(&p);
    let d = syncstore::digest_op(&p.e.store, &p.hk, &oe).unwrap().unwrap();
    let a = syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), stranger, &d.encode().unwrap(), Some(hp_identity::syncrepair::ListRoute::Link), T0).unwrap();
    assert!(a.send.is_empty());
}

#[test]
fn a_waiting_row_goes_with_the_id_that_left_and_stays_for_a_newer_op() {
    let mut p = linked("ss-wait", 960);
    let oe = own_e(&p);
    let nd = p.n.device.device_id;
    let (u1, _) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, update("One"), T0 + 10).unwrap();
    let w = syncstore::waiting(p.e.store.conn(), &nd).unwrap();
    assert_eq!((w.len(), w[0].id), (1, Some(u1)));
    // a newer op for the key is made before the commit of the one that left: its row stays
    let (u2, _) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, update("Two"), T0 + 20).unwrap();
    p.e.store.transaction(|tx, _| Ok(syncstore::clear_waiting(tx, &nd, w[0].kind, &w[0].key, w[0].id)?)).unwrap();
    assert_eq!(syncstore::pending_count(p.e.store.conn(), &nd).unwrap(), 1);
    let w = syncstore::waiting(p.e.store.conn(), &nd).unwrap();
    assert_eq!(w[0].id, Some(u2));
    assert!(matches!(&w[0].op, Some(SyncOp { id, body: SyncBody::ContactUpdate { nickname, .. } }) if *id == u2 && nickname.0 == b"Two"));
    p.e.store.transaction(|tx, _| Ok(syncstore::clear_waiting(tx, &nd, w[0].kind, &w[0].key, w[0].id)?)).unwrap();
    assert_eq!(syncstore::pending_count(p.e.store.conn(), &nd).unwrap(), 0);
    // a row whose key has no op stored goes without a send (Q-S12)
    p.e.store.conn().execute("INSERT INTO sync_pending (to_device, kind, key) VALUES (?1, ?2, ?3)", params![&nd[..], sync_kind::CONTACT_UPDATE, &X[..]]).unwrap();
    let w = syncstore::waiting(p.e.store.conn(), &nd).unwrap();
    assert!(w[0].id.is_none() && w[0].op.is_none());
    p.e.store.transaction(|tx, _| Ok(syncstore::clear_waiting(tx, &nd, w[0].kind, &w[0].key, w[0].id)?)).unwrap();
    assert_eq!(syncstore::pending_count(p.e.store.conn(), &nd).unwrap(), 0);
}

#[test]
fn an_account_without_a_hash_key_gets_one_from_its_root_seed() {
    let mut e = Node::new("ss-hk-old", 970);
    let root = e.account.root_seed(&e.store, &mut e.vault, &mut NoAuth).unwrap();
    e.store.conn().execute("UPDATE account SET sync_hash_key_sealed = NULL", []).unwrap();
    assert!(syncstore::hash_key(&e.store).unwrap().is_none());
    let mut rng = TestRng::seeded(971);
    let k = syncstore::ensure_hash_key(&mut e.store, &mut rng, &root).unwrap();
    assert_eq!(k.expose_secret(), SyncHashKey::derive(&root).expose_secret());
    assert_eq!(syncstore::hash_key(&e.store).unwrap().unwrap().expose_secret(), k.expose_secret());
    // one kept is kept
    let sealed: Vec<u8> = e.store.conn().query_row("SELECT sync_hash_key_sealed FROM account", [], |r| r.get(0)).unwrap();
    syncstore::ensure_hash_key(&mut e.store, &mut rng, &root).unwrap();
    let again: Vec<u8> = e.store.conn().query_row("SELECT sync_hash_key_sealed FROM account", [], |r| r.get(0)).unwrap();
    assert_eq!(sealed, again);
}

#[test]
fn an_unblock_made_here_names_the_stored_block() {
    let mut p = linked("ss-unblock-body", 980);
    let oe = own_e(&p);
    assert!(syncstore::unblock_body(p.e.store.conn(), &X).unwrap().is_none(), "no stored Block, no Unblock");
    let (b1, _) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, block(X), T0 + 10).unwrap();
    assert!(matches!(syncstore::unblock_body(p.e.store.conn(), &X).unwrap(), Some(SyncBody::Unblock { undoes, account_id }) if undoes == b1 && account_id == X));
}

/// What rules A and B keep for a contact (M5a §4.5): its rows in the four tables.
fn forward_rows(s: &Store, acc: &[u8; 32]) -> i64 {
    ["SELECT count(*) FROM forward_watch WHERE account_id = ?1", "SELECT count(*) FROM forward_offer WHERE account_id = ?1", "SELECT count(*) FROM forward_out WHERE conv_account = ?1", "SELECT count(*) FROM link_contact_device WHERE account_id = ?1"]
        .iter()
        .map(|q| s.conn().query_row(q, [&acc[..]], |r| r.get::<_, i64>(0)).unwrap())
        .sum()
}

/// Five rows of [`forward_rows`] for `acc`.
fn put_forward_rows(s: &Store, acc: &[u8; 32]) {
    let c = s.conn();
    c.execute("INSERT INTO forward_watch (new_device, account_id, device_id, since_ms) VALUES (zeroblob(16), ?1, zeroblob(16), 1)", [&acc[..]]).unwrap();
    c.execute("INSERT INTO forward_offer (new_device, account_id, message_id, received_ms) VALUES (zeroblob(16), ?1, zeroblob(8), 1)", [&acc[..]]).unwrap();
    for k in [1, 2] {
        c.execute("INSERT INTO forward_out (kind, to_account, to_device, conv_account, message_id, until_ms) VALUES (?1, ?2, zeroblob(16), ?2, zeroblob(8), 9)", params![k, &acc[..]]).unwrap();
    }
    c.execute("INSERT INTO link_contact_device (account_id, device_id, until_ms) VALUES (?1, zeroblob(16), 9)", [&acc[..]]).unwrap();
}

/// B9 (7801677280): a removal or a block of a contact, applied from an own device's op, deletes in
/// its transaction what rules A and B keep for that contact; another contact's rows stay.
#[test]
fn a_removal_or_a_block_drops_the_forwarding_rows_of_the_contact() {
    let mut p = linked("ss-fwd", 950);
    let (oe, on) = (own_e(&p), own_n(&p));
    let c = [0xC; 32];
    for s in [&p.e.store, &p.n_store] {
        put_forward_rows(s, &B);
        put_forward_rows(s, &c);
    }
    // E removes B; N applies E's op
    syncstore::make_op(&mut p.e.store, &p.hk, &oe, SyncBody::ContactRemoved { account_id: B }, T0 + 10).unwrap();
    let rm = syncstore::rebuild(p.e.store.conn(), sync_kind::CONTACT_REMOVED, &B).unwrap().unwrap();
    syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &rm.encode().unwrap(), None, T0 + 20).unwrap();
    for s in [&p.e.store, &p.n_store] {
        assert_eq!(forward_rows(s, &B), 0, "the removed contact's");
        assert_eq!(forward_rows(s, &c), 5, "another contact's stay");
    }
    // a block, made on N and applied on E
    syncstore::make_op(&mut p.n_store, &p.hk, &on, block(c), T0 + 30).unwrap();
    let bl = syncstore::rebuild(p.n_store.conn(), sync_kind::BLOCK, &c).unwrap().unwrap();
    syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut RepairMemory::default(), on.device, &bl.encode().unwrap(), None, T0 + 40).unwrap();
    for s in [&p.e.store, &p.n_store] {
        assert_eq!(forward_rows(s, &c), 0, "the blocked contact's");
    }
}

/// B9 with 7b1f882: a block made here by the command's path (`block_with_op`, the block and its op
/// in one transaction) deletes the blocked contact's forwarding rows in that transaction too.
#[test]
fn a_block_with_its_op_drops_the_forwarding_rows_of_the_contact() {
    let mut p = linked("ss-fwd-op", 960);
    let c = [0xC; 32];
    put_forward_rows(&p.e.store, &B);
    put_forward_rows(&p.e.store, &c);
    syncstore::block_with_op(&mut p.e.store, Some(&p.hk), &p.e.account, &B, 1, T0 + 10).unwrap();
    assert!(blocked(&p.e.store, &B));
    assert_eq!(forward_rows(&p.e.store, &B), 0, "the blocked contact's");
    assert_eq!(forward_rows(&p.e.store, &c), 5, "another contact's stay");
}

/// §7.3 row 18: a kind 6 row's `undoes`, and a kind 2 row's 48-byte key, go with the link transfer, so N's stored `Unblock`
/// names the same `Block` as E's (and passes N's CHECK on `undoes`).
#[test]
fn the_link_transfer_carries_an_unblocks_undoes() {
    let undoes = OpId { counter: 2, device_id: [0x77; 16] };
    let named = [&undoes.counter.to_be_bytes()[..], &undoes.device_id[..]].concat();
    let p = linked_with("ss-transfer-undoes", 950, |st| {
        st.conn()
            .execute(
                "INSERT INTO sync_lww (kind, key, counter, device_id, undoes) VALUES (6, ?1, 3, ?2, ?3)",
                params![&X[..], &[0x77u8; 16][..], &named],
            )
            .unwrap();
        // a ContactPrekey row, keyed by account_id ‖ device_id (48 B, Q-M5a-31)
        st.conn().execute("INSERT INTO sync_lww (kind, key, counter, device_id) VALUES (2, ?1, 4, ?2)", params![&[0x22u8; 48][..], &[0x77u8; 16][..]]).unwrap();
    });
    let prekey = |st: &Store| -> Option<i64> { st.conn().query_row("SELECT counter FROM sync_lww WHERE kind = 2 AND length(key) = 48", [], |r| r.get(0)).optional().unwrap() };
    assert_eq!(prekey(&p.n_store), Some(4), "a 48-byte key goes with the link transfer");
    let row = |st: &Store| -> Option<(i64, Vec<u8>, Option<Vec<u8>>)> {
        st.conn().query_row("SELECT counter, device_id, undoes FROM sync_lww WHERE kind = 6 AND key = ?1", [&X[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional().unwrap()
    };
    assert_eq!(row(&p.n_store), row(&p.e.store));
    assert_eq!(row(&p.n_store).unwrap().2, Some(named));
    assert!(matches!(syncstore::rebuild(p.n_store.conn(), sync_kind::UNBLOCK, &X).unwrap().unwrap().body, SyncBody::Unblock { undoes: u, .. } if u == undoes));
}
