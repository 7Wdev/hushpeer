//! Own-device sync over the store (M5a §4.2 to §4.4, step 6b): `sync_hash_key` is made at
//! creation, restore and linking, and two linked devices apply, wait and repair lost ops in SQL by
//! the rules `syncsm` models.

mod common;

use common::*;
use hp_crypto::test_rng::TestRng;
use hp_crypto::SecretBytes;
use hp_identity::account;
use hp_identity::keys::{AccountKeys, DeviceKeys};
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
use hp_wire::sync::{block_key, sync_kind, OpId, SyncBody, SyncOp};

const DAY: u64 = 86_400_000;
const B: [u8; 32] = [0xB; 32];
const X: [u8; 32] = [0x5; 32];
const Y: [u8; 32] = [0x6; 32];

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
    link_full(name, seed, false, before, |_| {}).0
}

/// E (and with `with_d` a third own device D, in E's manifest only) linked to N: `before` runs on
/// E's store just before its state is exported, `between` after the export and before E's commit
/// point. E commits with [`account::accept_linked_manifest`], N imports with E as the device that
/// linked it. Returns D's id too.
fn link_full(name: &str, seed: u64, with_d: bool, before: impl FnOnce(&Store), between: impl FnOnce(&mut Node)) -> (Pair, Option<[u8; 16]>) {
    let mut e = Node::new(name, seed);
    let keys = e.account.aik(&e.store, &mut e.vault, &mut NoAuth).unwrap();
    let b = Node::new(&format!("{name}-b"), seed + 1);
    let set_b = account::own_aks(&b.store, &b.account).unwrap();
    account::add_contact(&mut e.store, &B, "Bea", &set_b, T0, &mut e.rng).unwrap();
    // the ContactAdded that a sync-aware device made when B was added
    e.store.conn().execute("INSERT INTO sync_clock (id, counter) VALUES (1, 1)", []).unwrap();
    e.store.conn().execute("INSERT INTO sync_lww (kind, key, counter, device_id) VALUES (1, ?1, 1, ?2)", params![&B[..], &e.account.device.device_id[..]]).unwrap();
    let own = e.account.account_id;
    let entry = |k: DeviceKeys| Account { account_id: own, aik_pub: keys.aik_pub.clone(), device: k, display_name: String::new() }.device_entry(2);
    let mut devs = vec![e.account.device_entry(1)];
    let d = with_d.then(|| {
        let dk = n_keys(seed + 5);
        let id = dk.device_id;
        let (d_rec, _) = create_spk(&dk.dsk, id, 1, T0 / 1000, &mut e.rng).unwrap();
        devs.push(entry(dk));
        let (cur, _) = account::load_manifest(&e.store, &own).unwrap().unwrap();
        let m = build_manifest(&keys.aik, devs.clone(), vec![], cur.version, 1, &mut e.rng).unwrap();
        account::accept_manifest(&mut e.store, &m, Some(&own), T0).unwrap();
        account::accept_prekey(&mut e.store, &own, &d_rec, T0).unwrap();
        id
    });
    let nk = n_keys(seed + 2);
    let (spk_record, spk_seed) = create_spk(&nk.dsk, nk.device_id, 1, T0 / 1000, &mut e.rng).unwrap();
    let (cur, _) = account::load_manifest(&e.store, &own).unwrap().unwrap();
    let n_id = nk.device_id;
    devs.push(entry(nk));
    let manifest = build_manifest(&keys.aik, devs, vec![], cur.version, 1, &mut e.rng).unwrap();
    let root = e.account.root_seed(&e.store, &mut e.vault, &mut NoAuth).unwrap();
    before(&e.store);
    let items = export_state(&e.store, &e.account, &root, &manifest, &spk_record).unwrap();
    // what E keeps of the stream it sent (StateItem is not Clone: it holds secrets)
    let sent = export_state(&e.store, &e.account, &root, &manifest, &spk_record).unwrap();
    let mut rng = TestRng::seeded(seed + 3);
    let n_dir = tmpdir(&format!("{name}-n"));
    let mut vault = InMemoryVault::new(&mut rng);
    let (n_store, n) = Account::create_from_link(&n_dir, &mut vault, &mut NoAuth, &mut rng, T0, n_keys(seed + 2), &spk_record, &spk_seed, items).unwrap();
    between(&mut e);
    account::accept_linked_manifest(&mut e.store, &manifest, &n_id, &sent, T0).unwrap();
    let hk = SyncHashKey::derive(&root);
    (Pair { e, n_store, n, n_dir, hk }, d)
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
    let op = syncstore::rebuild(p.n_store.conn(), sync_kind::BLOCK, &block_key(&X, &b2)).unwrap().unwrap();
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
fn an_unblock_made_here_names_every_block_that_stands() {
    let mut p = linked("ss-unblock-body", 980);
    let (oe, on) = (own_e(&p), own_n(&p));
    assert!(syncstore::unblock_bodies(p.e.store.conn(), &X).unwrap().is_empty(), "no stored Block, no Unblock");
    let (b1, _) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, block(X), T0 + 10).unwrap();
    // N blocks X too, and E hears of it
    p.n_store.conn().execute("UPDATE sync_clock SET counter = ?1", [b1.counter as i64]).unwrap();
    let (b2, _) = syncstore::make_op(&mut p.n_store, &p.hk, &on, block(X), T0 + 20).unwrap();
    let op = syncstore::rebuild(p.n_store.conn(), sync_kind::BLOCK, &block_key(&X, &b2)).unwrap().unwrap();
    syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut RepairMemory::default(), on.device, &op.encode().unwrap(), None, T0 + 30).unwrap();
    let names: Vec<OpId> = syncstore::unblock_bodies(p.e.store.conn(), &X)
        .unwrap()
        .into_iter()
        .map(|b| match b {
            SyncBody::Unblock { undoes, account_id } if account_id == X => undoes,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(names, vec![b1, b2], "one for each standing Block, oldest first");
    // the user's unblock: both Unblocks, in the same transaction as the blocklist change
    syncstore::unblock_with_op(&mut p.e.store, Some(&p.hk), &p.e.account, &X, T0 + 40).unwrap();
    assert!(!blocked(&p.e.store, &X));
    let w = syncstore::waiting(p.e.store.conn(), &on.device).unwrap();
    let un: Vec<OpId> = w.iter().filter_map(|x| x.op.as_ref()).filter_map(|o| match o.body { SyncBody::Unblock { undoes, .. } => Some(undoes), _ => None }).collect();
    assert_eq!(un, vec![b1, b2]);
    assert!(syncstore::unblock_bodies(p.e.store.conn(), &X).unwrap().is_empty());
}

/// A local unblock with two `Block`s standing tells the node once that the account is unblocked:
/// the first `Unblock` leaves the other `Block` standing and the row as it is, so the account is
/// not blocked again on the way (no stray `Blocked`, no second pass over its contact rows).
#[test]
fn a_local_unblock_of_two_blocks_tells_only_unblocked() {
    let mut p = linked("ss-unblock-two", 981);
    let oe = own_e(&p);
    let (b1, _) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, SyncBody::Block { account_id: X, blocked_ms: T0 + 1, source: 2 }, T0 + 10).unwrap();
    let (b2, _) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, SyncBody::Block { account_id: X, blocked_ms: T0 + 2, source: 3 }, T0 + 11).unwrap();
    assert!(b1 < b2 && blocked(&p.e.store, &X));
    let effects = syncstore::unblock_with_op(&mut p.e.store, Some(&p.hk), &p.e.account, &X, T0 + 20).unwrap();
    assert_eq!(effects, vec![syncstore::Effect::Unblocked(X)]);
    assert!(!blocked(&p.e.store, &X));
    assert!(syncstore::unblock_bodies(p.e.store.conn(), &X).unwrap().is_empty());
    // with no Block standing (a block made before sync ops were made) the row goes and nothing is told
    account::block(&mut p.e.store, &Y, 1, T0 + 30).unwrap();
    assert!(blocked(&p.e.store, &Y));
    assert!(syncstore::unblock_with_op(&mut p.e.store, Some(&p.hk), &p.e.account, &Y, T0 + 40).unwrap().is_empty());
    assert!(!blocked(&p.e.store, &Y));
}

/// The blocklist row shows the newest standing `Block`'s values (orch's ruling, rule 5), and a
/// `Block` this device had not seen blocks again after an unblock, with the effect that tells the
/// node (rule 7).
#[test]
fn a_block_not_seen_before_an_unblock_blocks_again() {
    let mut p = linked("ss-reblock", 985);
    let (oe, on) = (own_e(&p), own_n(&p));
    let mut mem = RepairMemory::default();
    let (b1, a) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, SyncBody::Block { account_id: X, blocked_ms: T0 + 1, source: 2 }, T0 + 10).unwrap();
    let _ = (b1, a);
    syncstore::unblock_with_op(&mut p.e.store, Some(&p.hk), &p.e.account, &X, T0 + 20).unwrap();
    assert!(!blocked(&p.e.store, &X));
    // N, which saw neither, blocks X
    let (b2, _) = syncstore::make_op(&mut p.n_store, &p.hk, &on, SyncBody::Block { account_id: X, blocked_ms: T0 + 2, source: 3 }, T0 + 15).unwrap();
    let op = syncstore::rebuild(p.n_store.conn(), sync_kind::BLOCK, &block_key(&X, &b2)).unwrap().unwrap();
    let a = syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut mem, on.device, &op.encode().unwrap(), None, T0 + 30).unwrap();
    assert_eq!(a.effects, vec![syncstore::Effect::Blocked(X)]);
    let row: (i64, u8) = p.e.store.conn().query_row("SELECT blocked_ms, source FROM blocklist WHERE account_id = ?1", [&X[..]], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(row, ((T0 + 2) as i64, 3), "the standing Block's own values");
    // the same Block again changes nothing and tells nothing
    let a = syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut mem, on.device, &op.encode().unwrap(), None, T0 + 31).unwrap();
    assert!(a.effects.is_empty());
    // a rebuilt Block keeps its own values
    assert!(matches!(syncstore::rebuild(p.e.store.conn(), sync_kind::BLOCK, &block_key(&X, &b2)).unwrap().unwrap().body, SyncBody::Block { blocked_ms, source: 3, .. } if blocked_ms == T0 + 2));
}

/// An `Unblock` row shrinks only once its 90 days are over and every own other device has shown an
/// equal kind 6 digest (Q-S19), and takes its `Block` with it; a `Block` re-sent after that gets its
/// `Unblock` back under the stored id, once per round (Q-S18).
#[test]
fn an_unblock_shrinks_once_every_own_device_holds_it() {
    let mut p = linked("ss-marks", 987);
    let (oe, on) = (own_e(&p), own_n(&p));
    let (b1, _) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, block(X), T0 + 10).unwrap();
    syncstore::unblock_with_op(&mut p.e.store, Some(&p.hk), &p.e.account, &X, T0 + 20).unwrap();
    let marks = |st: &Store| -> i64 { st.conn().query_row("SELECT count(*) FROM sync_mark", [], |r| r.get(0)).unwrap() };
    assert_eq!(marks(&p.e.store), 1, "N is marked");
    assert_eq!(syncstore::shrink(&mut p.e.store, &p.hk, T0 + 91 * DAY).unwrap(), 0, "the 90 days are over, the mark is not");
    // N gets both ops and marks E in turn; their digests cross
    let (mut me, mut mn) = (RepairMemory::default(), RepairMemory::default());
    for w in syncstore::waiting(p.e.store.conn(), &on.device).unwrap() {
        syncstore::receive(&mut p.n_store, &p.hk, &on, &mut mn, oe.device, &w.op.unwrap().encode().unwrap(), None, T0 + 30).unwrap();
    }
    assert!(!blocked(&p.n_store, &X));
    assert_eq!(marks(&p.n_store), 1, "E is marked on N");
    assert!(me.start_digest(on.device, T0 + 91 * DAY));
    let d = syncstore::digest_op(&p.e.store, &p.hk, &oe).unwrap().unwrap();
    exchange(&mut p, vec![(true, d.encode().unwrap().to_vec())], &mut me, &mut mn, T0 + 91 * DAY);
    assert_eq!(marks(&p.n_store), 0, "N saw E's equal kind 6 digest");
    let dn = syncstore::digest_op(&p.n_store, &p.hk, &on).unwrap().unwrap();
    exchange(&mut p, vec![(false, dn.encode().unwrap().to_vec())], &mut me, &mut mn, T0 + 91 * DAY);
    assert_eq!(marks(&p.e.store), 0);
    let before = syncstore::digest(&p.e.store, &p.hk, &oe.account).unwrap();
    assert_eq!(syncstore::shrink(&mut p.e.store, &p.hk, T0 + 91 * DAY).unwrap(), 2, "the Unblock and its Block");
    assert_eq!(syncstore::digest(&p.e.store, &p.hk, &oe.account).unwrap(), before, "shrinking changes no digest");
    let gone: i64 = p.e.store.conn().query_row("SELECT count(*) FROM sync_gone WHERE kind IN (5, 6)", [], |r| r.get(0)).unwrap();
    assert_eq!(gone, 2);
    // the old Block, re-sent: dropped, and its Unblock goes back once per round
    let old = SyncOp { id: b1, body: block(X) };
    let mut mem = RepairMemory::default();
    let a = syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut mem, on.device, &old.encode().unwrap(), None, T0 + 92 * DAY).unwrap();
    assert!(!blocked(&p.e.store, &X));
    assert_eq!(a.send.len(), 1);
    assert!(matches!(a.send[0].body, SyncBody::Unblock { undoes, account_id } if undoes == b1 && account_id == X));
    let a = syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut mem, on.device, &old.encode().unwrap(), None, T0 + 92 * DAY).unwrap();
    assert!(a.send.is_empty(), "once per round");
    assert_eq!(syncstore::digest(&p.e.store, &p.hk, &oe.account).unwrap(), before);
}

/// Q-S17, Q-S18 and Q-S20 as the reference has them: an op of kind 5 or 6 whose pair is in
/// `sync_gone` is dropped whatever its id; only a `Block` gets its `Unblock` back. After a lone
/// `Unblock` shrank alone, its `Block` is dropped as a live row and kept as a gone kind 5 row
/// (Q-S20 as changed); an `Unblock` leaves `sync_gone` as it is.
#[test]
fn an_op_of_a_gone_pair_is_dropped_and_only_a_block_gets_its_unblock_back() {
    let mut p = linked("ss-gone-pair", 991);
    let (oe, on) = (own_e(&p), own_n(&p));
    let nd = on.device;
    let blk = OpId { counter: 3, device_id: nd };
    let unb = SyncOp { id: OpId { counter: 5, device_id: nd }, body: SyncBody::Unblock { undoes: blk, account_id: X } };
    // a lone Unblock on E (its Block never came), held by N too
    let (mut me, mut mn) = (RepairMemory::default(), RepairMemory::default());
    syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut me, nd, &unb.encode().unwrap(), None, T0 + 10).unwrap();
    syncstore::receive(&mut p.n_store, &p.hk, &on, &mut mn, oe.device, &unb.encode().unwrap(), None, T0 + 10).unwrap();
    let now = T0 + 91 * DAY;
    assert!(me.start_digest(nd, now));
    let d = syncstore::digest_op(&p.e.store, &p.hk, &oe).unwrap().unwrap();
    exchange(&mut p, vec![(true, d.encode().unwrap().to_vec())], &mut me, &mut mn, now);
    let dn = syncstore::digest_op(&p.n_store, &p.hk, &on).unwrap().unwrap();
    exchange(&mut p, vec![(false, dn.encode().unwrap().to_vec())], &mut me, &mut mn, now);
    assert_eq!(syncstore::shrink(&mut p.e.store, &p.hk, now).unwrap(), 1, "the lone Unblock alone");
    let gone = |st: &Store| -> Vec<(i64, i64)> {
        let mut q = st.conn().prepare("SELECT kind, counter FROM sync_gone ORDER BY kind, counter").unwrap();
        q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect()
    };
    assert_eq!(gone(&p.e.store), vec![(6, 5)]);
    let before = syncstore::digest(&p.e.store, &p.hk, &oe.account).unwrap();
    // Unblocks of the gone pair with another id: dropped, nothing back, sync_gone as it was
    let mut mem = RepairMemory::default();
    for c in [4u64, 9] {
        let u = SyncOp { id: OpId { counter: c, device_id: nd }, body: SyncBody::Unblock { undoes: blk, account_id: X } };
        let a = syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut mem, nd, &u.encode().unwrap(), None, now).unwrap();
        assert!(a.send.is_empty(), "counter {c}");
        assert_eq!(gone(&p.e.store), vec![(6, 5)], "counter {c}");
    }
    // its Block: dropped as a live row, the Unblock goes back, and it is kept as a gone kind 5
    // row (Q-S20 as changed, orch 2026-12-17), so kind 5 agrees with a device that held the pair
    let b = SyncOp { id: blk, body: block(X) };
    let a = syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut mem, nd, &b.encode().unwrap(), None, now).unwrap();
    assert_eq!(a.send.len(), 1);
    assert!(matches!(a.send[0].body, SyncBody::Unblock { undoes, account_id } if undoes == blk && account_id == X) && a.send[0].id == unb.id);
    assert!(!blocked(&p.e.store, &X));
    assert_eq!(gone(&p.e.store), vec![(5, 3), (6, 5)], "a gone kind 5 row (Q-S20 as changed)");
    let after = syncstore::digest(&p.e.store, &p.hk, &oe.account).unwrap();
    assert_eq!(after.get(6), before.get(6));
    assert_ne!(after.get(5), before.get(5));
    // a second copy adds nothing
    syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut mem, nd, &b.encode().unwrap(), None, now + 1).unwrap();
    assert_eq!(gone(&p.e.store), vec![(5, 3), (6, 5)]);
    assert_eq!(syncstore::digest(&p.e.store, &p.hk, &oe.account).unwrap(), after);
}

/// An account made before the sync hash key was kept can still block (orch's ruling, rule 6).
#[test]
fn a_block_needs_no_hash_key() {
    let mut p = linked("ss-block-nohk", 989);
    syncstore::block_with_op(&mut p.e.store, None, &p.e.account, &X, 1, T0 + 10).unwrap();
    assert!(blocked(&p.e.store, &X));
    syncstore::unblock_with_op(&mut p.e.store, None, &p.e.account, &X, T0 + 20).unwrap();
    assert!(!blocked(&p.e.store, &X));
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
    let (id, _) = syncstore::make_op(&mut p.n_store, &p.hk, &on, block(c), T0 + 30).unwrap();
    let bl = syncstore::rebuild(p.n_store.conn(), sync_kind::BLOCK, &block_key(&c, &id)).unwrap().unwrap();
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
                params![&block_key(&X, &undoes)[..], &[0x77u8; 16][..], &named],
            )
            .unwrap();
        // a ContactPrekey row, keyed by account_id ‖ device_id (48 B, Q-M5a-31)
        st.conn().execute("INSERT INTO sync_lww (kind, key, counter, device_id) VALUES (2, ?1, 4, ?2)", params![&[0x22u8; 48][..], &[0x77u8; 16][..]]).unwrap();
    });
    let prekey = |st: &Store| -> Option<i64> { st.conn().query_row("SELECT counter FROM sync_lww WHERE kind = 2 AND length(key) = 48", [], |r| r.get(0)).optional().unwrap() };
    assert_eq!(prekey(&p.n_store), Some(4), "a 48-byte key goes with the link transfer");
    let row = |st: &Store| -> Option<(i64, Vec<u8>, Option<Vec<u8>>)> {
        st.conn().query_row("SELECT counter, device_id, undoes FROM sync_lww WHERE kind = 6 AND key = ?1", [&block_key(&X, &undoes)[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional().unwrap()
    };
    assert_eq!(row(&p.n_store), row(&p.e.store));
    assert_eq!(row(&p.n_store).unwrap().2, Some(named));
    assert!(matches!(syncstore::rebuild(p.n_store.conn(), sync_kind::UNBLOCK, &block_key(&X, &undoes)).unwrap().unwrap().body, SyncBody::Unblock { undoes: u, .. } if u == undoes));
    // at the commit point N holds exactly E's kind 6 rows, so neither marks the other (orch,
    // 2026-12-17; the link-time marks are tested below)
    let marked = |st: &Store, d: &[u8; 16]| -> bool {
        st.conn().query_row("SELECT 1 FROM sync_mark WHERE to_device = ?1 AND key = ?2", params![&d[..], &block_key(&X, &undoes)[..]], |_| Ok(())).optional().unwrap().is_some()
    };
    assert!(!marked(&p.n_store, &p.e.account.device.device_id));
    assert!(!marked(&p.e.store, &p.n.device.device_id));
}

/// Link-time marks (orch, 2026-12-17; M5a §4.3): at the link's commit point N holds exactly E's
/// kind 6 rows. So N marks each transferred `Unblock` row for every other own device but E; E
/// adds no mark for N on the rows N got; a row E stored after the export (N lacks it) and every
/// row stored after the commit point are marked for N as usual; an own device that learns of N
/// from the manifest marks N on every row.
#[test]
fn link_time_marks_follow_the_commit_point() {
    let k = |c: u64| block_key(&X, &OpId { counter: c, device_id: [0x77; 16] });
    let unblock = |st: &Store, c: u64| {
        let named = [&c.to_be_bytes()[..], &[0x77u8; 16][..]].concat();
        st.conn()
            .execute("INSERT INTO sync_lww (kind, key, counter, device_id, undoes) VALUES (6, ?1, ?2, ?3, ?4)", params![&k(c)[..], (c + 1) as i64, &[0x77u8; 16][..], &named])
            .unwrap();
    };
    let (mut p, d) = link_full("ss-link-marks", 962, true, |st| unblock(st, 2), |e| unblock(&e.store, 4));
    let d = d.unwrap();
    let (ed, nd) = (p.e.account.device.device_id, p.n.device.device_id);
    let marks = |st: &Store, key: &[u8]| -> Vec<Vec<u8>> {
        let mut q = st.conn().prepare("SELECT to_device FROM sync_mark WHERE key = ?1 ORDER BY to_device").unwrap();
        q.query_map([key], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
    };
    let sorted = |mut v: Vec<[u8; 16]>| -> Vec<Vec<u8>> {
        v.sort_unstable();
        v.into_iter().map(|x| x.to_vec()).collect()
    };
    assert_eq!(marks(&p.n_store, &k(2)), sorted(vec![d]), "N marks D but not E on a transferred row");
    assert!(marks(&p.e.store, &k(2)).iter().all(|x| x[..] != nd[..]), "E adds no mark for N on a row N got");
    assert_eq!(marks(&p.e.store, &k(4)), sorted(vec![nd]), "a row E stored after the export is marked for N");
    // after the commit point: a new Unblock on E is marked for every other own device
    let on = own_e(&p);
    let mut mem = RepairMemory::default();
    let u = SyncOp { id: OpId { counter: 9, device_id: d }, body: SyncBody::Unblock { undoes: OpId { counter: 6, device_id: [0x77; 16] }, account_id: X } };
    syncstore::receive(&mut p.e.store, &p.hk, &on, &mut mem, d, &u.encode().unwrap(), None, T0 + 1).unwrap();
    assert_eq!(marks(&p.e.store, &k(6)), sorted(vec![d, nd]), "a row stored after the commit point is marked for D and N");
    // N marks E on a row it stores after the commit point
    let on = own_n(&p);
    let u = SyncOp { id: OpId { counter: 11, device_id: d }, body: SyncBody::Unblock { undoes: OpId { counter: 8, device_id: [0x77; 16] }, account_id: X } };
    syncstore::receive(&mut p.n_store, &p.hk, &on, &mut mem, d, &u.encode().unwrap(), None, T0 + 1).unwrap();
    assert_eq!(marks(&p.n_store, &k(8)), sorted(vec![d, ed]));
}

/// Three own devices E, D and N with the SAME label (orch, issue #1, 7925413089): N knows E by
/// the id `LinkedBy` carries, never by a label, so the link works and N marks only D on a
/// transferred `Unblock` row.
#[test]
fn three_devices_with_one_label_n_marks_only_the_third() {
    let k = block_key(&X, &OpId { counter: 2, device_id: [0x77; 16] });
    let n_id = n_keys(972 + 2).device_id;
    let (p, d) = link_full(
        "ss-link-label",
        972,
        true,
        |st| {
            st.conn()
                .execute("INSERT INTO sync_lww (kind, key, counter, device_id, undoes) VALUES (6, ?1, 3, ?2, ?3)", params![&k[..], &[0x77u8; 16][..], &[&2u64.to_be_bytes()[..], &[0x77u8; 16][..]].concat()])
                .unwrap();
            let own: Vec<u8> = st.conn().query_row("SELECT account_id FROM account", [], |r| r.get(0)).unwrap();
            let (m, _) = account::load_manifest(st, &own.try_into().unwrap()).unwrap().unwrap();
            for dev in m.devices.iter().map(|x| x.device_id).chain([n_id]) {
                st.conn().execute("INSERT OR REPLACE INTO own_device (device_id, label) VALUES (?1, 'Phone')", [&dev[..]]).unwrap();
            }
        },
        |_| {},
    );
    let d = d.unwrap();
    assert_eq!(p.n.device.device_id, n_id);
    let labels: i64 = p.n_store.conn().query_row("SELECT count(*) FROM own_device WHERE label = 'Phone'", [], |r| r.get(0)).unwrap();
    assert_eq!(labels, 3, "N got the three devices under one label");
    let mut q = p.n_store.conn().prepare("SELECT to_device FROM sync_mark WHERE key = ?1").unwrap();
    let marks: Vec<Vec<u8>> = q.query_map([&k[..]], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
    assert_eq!(marks, vec![d.to_vec()], "N marks D only, not E");
}

/// A `Block` row's own `blocked_ms` and `source` go in its record (§7.3 row 18; orch,
/// 2026-12-17), so N never invents them: with b1 (ms 100, source 2) and b2 (ms 200, source 3)
/// both standing, N holds 100 on b1 and 200 on b2 (the reviewer's case: N took the blocklist's 200
/// for both), and an undone Block keeps its own values too.
#[test]
fn the_link_transfer_carries_each_blocks_own_values() {
    let dv = [0x77u8; 16];
    let (b1, b2, b3) = (OpId { counter: 2, device_id: dv }, OpId { counter: 3, device_id: dv }, OpId { counter: 4, device_id: dv });
    let p = linked_with("ss-transfer-block", 955, |st| {
        for (b, ms, source) in [(b1, 100i64, 2u8), (b2, 200, 3), (b3, 50, 1)] {
            st.conn()
                .execute("INSERT INTO sync_lww (kind, key, counter, device_id, blocked_ms, source) VALUES (5, ?1, ?2, ?3, ?4, ?5)", params![&block_key(&X, &b)[..], b.counter as i64, &dv[..], ms, source])
                .unwrap();
        }
        // b3 is undone
        let named = [&b3.counter.to_be_bytes()[..], &dv[..]].concat();
        st.conn().execute("INSERT INTO sync_lww (kind, key, counter, device_id, undoes) VALUES (6, ?1, 5, ?2, ?3)", params![&block_key(&X, &b3)[..], &dv[..], &named]).unwrap();
        st.conn().execute("INSERT INTO blocklist (account_id, blocked_ms, source) VALUES (?1, 200, 3)", params![&X[..]]).unwrap();
    });
    assert!(blocked(&p.n_store, &X));
    let body = |b: &OpId| syncstore::rebuild(p.n_store.conn(), sync_kind::BLOCK, &block_key(&X, b)).unwrap().unwrap().body;
    assert!(matches!(body(&b1), SyncBody::Block { blocked_ms: 100, source: 2, account_id } if account_id == X));
    assert!(matches!(body(&b2), SyncBody::Block { blocked_ms: 200, source: 3, account_id } if account_id == X));
    assert!(matches!(body(&b3), SyncBody::Block { blocked_ms: 50, source: 1, account_id } if account_id == X));
}

/// One own device of the sync_gone transfer test: its store, account and repair memory.
struct Dev3 {
    store: Store,
    account: Account,
    mem: RepairMemory,
    _dir: Option<std::path::PathBuf>,
}

impl Drop for Dev3 {
    fn drop(&mut self) {
        if let Some(d) = &self._dir {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

impl Dev3 {
    fn own(&self) -> OwnDevices {
        OwnDevices::load(&self.store, &self.account).unwrap()
    }

    fn id(&self) -> [u8; 16] {
        self.account.device.device_id
    }
}

/// E links a new device (seed `seed`): the manifest grows by it, E commits with
/// `accept_linked_manifest` and stores its prekey record, and every device of `others` accepts
/// the new manifest and the record.
fn link_new(e: &mut Dev3, keys: &AccountKeys, root: &SecretBytes<32>, rng: &mut TestRng, name: &str, seed: u64, others: &mut [&mut Dev3]) -> Dev3 {
    let own = e.account.account_id;
    let nk = n_keys(seed);
    let n_id = nk.device_id;
    let (spk_record, spk_seed) = create_spk(&nk.dsk, n_id, 1, T0 / 1000, rng).unwrap();
    let (cur, _) = account::load_manifest(&e.store, &own).unwrap().unwrap();
    let mut devs = cur.devices.clone();
    devs.push(Account { account_id: own, aik_pub: keys.aik_pub.clone(), device: nk, display_name: String::new() }.device_entry(cur.version + 1));
    let manifest = build_manifest(&keys.aik, devs, vec![], cur.version, 1, rng).unwrap();
    let items = export_state(&e.store, &e.account, root, &manifest, &spk_record).unwrap();
    let sent = export_state(&e.store, &e.account, root, &manifest, &spk_record).unwrap();
    let dir = tmpdir(name);
    let mut vault = InMemoryVault::new(rng);
    let (store, account) = Account::create_from_link(&dir, &mut vault, &mut NoAuth, rng, T0, n_keys(seed), &spk_record, &spk_seed, items).unwrap();
    account::accept_linked_manifest(&mut e.store, &manifest, &n_id, &sent, T0).unwrap();
    account::accept_prekey(&mut e.store, &own, &spk_record, T0).unwrap();
    for o in others.iter_mut() {
        account::accept_manifest(&mut o.store, &manifest, Some(&own), T0).unwrap();
        account::accept_prekey(&mut o.store, &own, &spk_record, T0).unwrap();
    }
    Dev3 { store, account, mem: RepairMemory::default(), _dir: Some(dir) }
}

/// `from` sends its `SyncDigest` to `to` (the receiving side clears its marks for `from` when
/// their kind 6 digests match). No lists go (no route): the ops already went.
fn digest_to(hk: &SyncHashKey, from: &mut Dev3, to: &mut Dev3, now: u64) {
    from.mem.start_digest(to.id(), now);
    let d = syncstore::digest_op(&from.store, hk, &from.own()).unwrap().unwrap();
    let (own, peer) = (to.own(), from.id());
    syncstore::receive(&mut to.store, hk, &own, &mut to.mem, peer, &d.encode().unwrap(), None, now).unwrap();
}

/// The op at `(kind, key)` on `from`, rebuilt and delivered to `to`.
fn deliver(hk: &SyncHashKey, from: &Dev3, to: &mut Dev3, kind: u8, key: &[u8], now: u64) {
    let op = syncstore::rebuild(from.store.conn(), kind, key).unwrap().unwrap();
    let (own, peer) = (to.own(), from.id());
    syncstore::receive(&mut to.store, hk, &own, &mut to.mem, peer, &op.encode().unwrap(), None, now).unwrap();
}

/// The keys of the `Block` (kind 5) rows of `X` on `d`.
fn block_keys(d: &Dev3) -> Vec<Vec<u8>> {
    let mut q = d.store.conn().prepare("SELECT key FROM sync_lww WHERE kind = 5 ORDER BY key").unwrap();
    q.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
}

fn mark_count(d: &Dev3) -> i64 {
    d.store.conn().query_row("SELECT count(*) FROM sync_mark", [], |r| r.get(0)).unwrap()
}

/// `sync_gone` in the link transfer (orch, 2026-12-17; §7.3): A and B shrink a Block/Unblock pair;
/// C, linked afterwards, gets the gone rows (and the gone kind 4 and 11 rows), so its kind 4, 5, 6
/// and 11 digests equal A's. A then makes a new pair: all three kind 6 digests match, every mark
/// clears, and the pair shrinks on all three after 90 days. Without the record C's kind 6 digest
/// differs and the marks for C never clear.
#[test]
fn a_new_device_gets_sync_gone_and_its_digests_match() {
    let mut rng = TestRng::seeded(970);
    let a_dir = tmpdir("ss-gone-a");
    let mut vault = InMemoryVault::new(&mut rng);
    let (store, account) = Account::create(&a_dir, &mut vault, &mut NoAuth, &mut rng, T0, "A").unwrap();
    let keys = account.aik(&store, &mut vault, &mut NoAuth).unwrap();
    let root = account.root_seed(&store, &mut vault, &mut NoAuth).unwrap();
    let mut av = Dev3 { store, account, mem: RepairMemory::default(), _dir: Some(a_dir) };
    let a_id = av.id();
    let hk = SyncHashKey::derive(&root);
    let mut b = link_new(&mut av, &keys, &root, &mut rng, "ss-gone-b", 972, &mut []);
    // the first pair, held by A and B, shrinks on both
    syncstore::block_with_op(&mut av.store, Some(&hk), &av.account, &X, 1, T0 + 10).unwrap();
    let k1 = block_keys(&av).pop().unwrap();
    syncstore::unblock_with_op(&mut av.store, Some(&hk), &av.account, &X, T0 + 20).unwrap();
    deliver(&hk, &av, &mut b, 5, &k1, T0 + 30);
    deliver(&hk, &av, &mut b, 6, &k1, T0 + 30);
    digest_to(&hk, &mut av, &mut b, T0 + 40);
    digest_to(&hk, &mut b, &mut av, T0 + 40);
    assert_eq!((mark_count(&av), mark_count(&b)), (0, 0));
    let later = T0 + 91 * DAY;
    assert_eq!(syncstore::shrink(&mut av.store, &hk, later).unwrap(), 2);
    assert_eq!(syncstore::shrink(&mut b.store, &hk, later).unwrap(), 2);
    // A and B also hold gone removals (kinds 4 and 11)
    for x in [&av, &b] {
        for (k, c) in [(4u8, 3i64), (11, 4)] {
            x.store.conn().execute("INSERT INTO sync_gone (kind, key_hash, counter, device_id) VALUES (?1, ?2, ?3, ?4)", params![k, &[k; 8][..], c, &a_id[..]]).unwrap();
        }
    }
    // C is linked by A
    let mut c = link_new(&mut av, &keys, &root, &mut rng, "ss-gone-c", 974, &mut [&mut b]);
    let d = |x: &Dev3| syncstore::digest(&x.store, &hk, &x.account.account_id).unwrap();
    for k in [4u8, 5, 6, 11] {
        assert_eq!(d(&c).get(k), d(&av).get(k), "kind {k}: C's digest equals A's after the link");
    }
    // A makes a new pair; it reaches B and C
    let now = later + 10;
    syncstore::block_with_op(&mut av.store, Some(&hk), &av.account, &X, 1, now).unwrap();
    let k2 = block_keys(&av).pop().unwrap();
    syncstore::unblock_with_op(&mut av.store, Some(&hk), &av.account, &X, now).unwrap();
    for x in [&mut b, &mut c] {
        deliver(&hk, &av, x, 5, &k2, now);
        deliver(&hk, &av, x, 6, &k2, now);
    }
    assert_eq!(d(&b).get(6), d(&av).get(6));
    assert_eq!(d(&c).get(6), d(&av).get(6), "all three kind 6 digests match");
    // every pair of devices compares: every mark clears
    let t = now + 3_600_000;
    digest_to(&hk, &mut av, &mut b, t);
    digest_to(&hk, &mut b, &mut av, t);
    digest_to(&hk, &mut av, &mut c, t);
    digest_to(&hk, &mut c, &mut av, t);
    digest_to(&hk, &mut b, &mut c, t);
    digest_to(&hk, &mut c, &mut b, t);
    assert_eq!((mark_count(&av), mark_count(&b), mark_count(&c)), (0, 0, 0), "every mark cleared");
    // and the new pair shrinks on all three after 90 days
    let end = now + 91 * DAY;
    for x in [&mut av, &mut b, &mut c] {
        assert_eq!(syncstore::shrink(&mut x.store, &hk, end).unwrap(), 2);
    }
    for k in [4u8, 5, 6, 11] {
        assert_eq!(d(&c).get(k), d(&av).get(k), "kind {k}");
        assert_eq!(d(&b).get(k), d(&av).get(k), "kind {k}");
    }
}

/// `accept_linked_manifest_with`: an error in `also` undoes everything, its own writes, the
/// manifest and N's marks; without one, all of it is stored; and `also` does not run again for a
/// manifest that is stored already.
#[test]
fn what_e_writes_with_the_linked_manifest_is_stored_with_it_or_not_at_all() {
    let mut e = Node::new("ss-also", 990);
    let keys = e.account.aik(&e.store, &mut e.vault, &mut NoAuth).unwrap();
    let own = e.account.account_id;
    let me = e.account.device.device_id;
    let nk = n_keys(991);
    let n_id = nk.device_id;
    let entry = Account { account_id: own, aik_pub: keys.aik_pub.clone(), device: nk, display_name: String::new() }.device_entry(2);
    let (cur, before) = account::load_manifest(&e.store, &own).unwrap().unwrap();
    let manifest = build_manifest(&keys.aik, vec![e.account.device_entry(1), entry], vec![], cur.version, 1, &mut e.rng).unwrap();
    // a kind 6 row that N did not get
    let key = [&X[..], &1u64.to_be_bytes()[..], &me[..]].concat();
    e.store
        .conn()
        .execute("INSERT INTO sync_lww (kind, key, counter, device_id, undoes) VALUES (6, ?1, 2, ?2, ?3)", params![&key, &me[..], &[&1u64.to_be_bytes()[..], &me[..]].concat()])
        .unwrap();
    let count = |e: &Node, t: &str| -> i64 { e.store.conn().query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get(0)).unwrap() };
    let pending = |tx: &hp_store::sql::Transaction<'_>| tx.execute("INSERT INTO manifest_publish_pending (id, version) VALUES (1, 2)", []).map(|_| ());

    let r = account::accept_linked_manifest_with(&mut e.store, &manifest, &n_id, &[], T0, |tx| {
        pending(tx)?;
        Err(hp_identity::IdentityError::BadSignature)
    });
    assert!(r.is_err());
    assert!(account::load_manifest(&e.store, &own).unwrap().unwrap().1 == before, "the manifest was stored");
    assert_eq!((count(&e, "manifest_publish_pending"), count(&e, "sync_mark")), (0, 0));

    account::accept_linked_manifest_with(&mut e.store, &manifest, &n_id, &[], T0, |tx| Ok(pending(tx)?)).unwrap();
    assert!(account::load_manifest(&e.store, &own).unwrap().unwrap().1 == manifest, "the manifest was not stored");
    assert_eq!((count(&e, "manifest_publish_pending"), count(&e, "sync_mark")), (1, 1));

    account::accept_linked_manifest_with(&mut e.store, &manifest, &n_id, &[], T0, |_| panic!("stored already")).unwrap();
}

// ------------------------------------------------------------------ BackupPosted (§6.1, step 6e)

const WEEK_MS: u64 = 7 * DAY;

fn posted(at: u64) -> SyncBody {
    SyncBody::BackupPosted { week: hp_identity::backup::week_of(at), posted_ms: at }
}

/// The posts `store` knows: counter, device, week, `posted_ms`; the highest op first.
fn posts(store: &Store) -> Vec<(u64, [u8; 16], u32, u64)> {
    syncstore::backup_posts(store.conn()).unwrap().iter().map(|p| (p.id.counter, p.id.device_id, p.week, p.posted_ms)).collect()
}

/// The kind 19 rows of `sync_lww`: week and counter.
fn post_rows(store: &Store) -> Vec<(u32, i64)> {
    let mut st = store.conn().prepare("SELECT key, counter FROM sync_lww WHERE kind = 19 ORDER BY key").unwrap();
    st.query_map([], |r| Ok((u32::from_be_bytes(r.get::<_, Vec<u8>>(0)?.try_into().unwrap()), r.get(1)?))).unwrap().map(Result::unwrap).collect()
}

/// `op` from E's session, at N.
fn at_n(p: &mut Pair, id: OpId, body: SyncBody, now: u64) -> syncstore::Answer {
    let (own, e) = (own_n(p), p.e.account.device.device_id);
    let op = SyncOp { id, body }.encode().unwrap();
    syncstore::receive(&mut p.n_store, &p.hk, &own, &mut RepairMemory::default(), e, &op, None, now).unwrap()
}

#[test]
fn a_backup_post_reaches_the_other_own_device() {
    let mut p = linked("ss-bp", 960);
    let (oe, e_id, n_id) = (own_e(&p), p.e.account.device.device_id, p.n.device.device_id);
    let digest = |s: &Store, p: &Pair| syncstore::digest(s, &p.hk, &p.n.account_id).unwrap();
    let before = digest(&p.e.store, &p);
    let (id, a) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, posted(T0), T0).unwrap();
    assert!(a.stored);
    // it waits for N, and is rebuilt as it was made
    let w = syncstore::waiting(p.e.store.conn(), &n_id).unwrap();
    let op = w.into_iter().find(|w| w.kind == sync_kind::BACKUP_POSTED).unwrap().op.unwrap();
    let week = hp_identity::backup::week_of(T0);
    assert_eq!(op.id, id);
    assert!(matches!(op.body, SyncBody::BackupPosted { week: w, posted_ms: T0 } if w == week));
    at_n(&mut p, op.id, op.body, T0 + 5);
    assert_eq!(posts(&p.n_store), vec![(id.counter, e_id, week, T0)]);
    assert_eq!(posts(&p.n_store), posts(&p.e.store));
    assert_eq!(syncstore::clock(p.n_store.conn()).unwrap().counter(), id.counter);
    // it is not in the digest (§4.4)
    assert!(digest(&p.e.store, &p) == before);
    // a later post is what is known; the earlier op is not rebuilt with its time
    p.e.store.conn().execute("UPDATE backup_post SET counter = counter + 1, posted_ms = posted_ms + 1", []).unwrap();
    assert!(syncstore::rebuild(p.e.store.conn(), sync_kind::BACKUP_POSTED, &week.to_be_bytes()).unwrap().is_none());
}

#[test]
fn a_post_that_loses_to_a_higher_one_is_still_known_whichever_comes_first() {
    for n_first in [true, false] {
        let mut p = linked(&format!("ss-bp2-{n_first}"), 964);
        let (e_id, n_id) = (p.e.account.device.device_id, p.n.device.device_id);
        let low = OpId { counter: 40, device_id: e_id };
        // N's own post is op 101
        p.n_store.conn().execute("UPDATE sync_clock SET counter = 100", []).unwrap();
        let on = own_n(&p);
        if !n_first {
            at_n(&mut p, low, posted(T0), T0);
        }
        syncstore::make_op(&mut p.n_store, &p.hk, &on, posted(T0 + 7), T0 + 7).unwrap();
        if n_first {
            at_n(&mut p, low, posted(T0), T0);
        }
        let week = hp_identity::backup::week_of(T0);
        assert_eq!(posts(&p.n_store), vec![(101, n_id, week, T0 + 7), (40, e_id, week, T0)]);
        assert_eq!(post_rows(&p.n_store), vec![(week, 101)], "last writer wins for the week");
        // an older op of E does not replace its later one
        at_n(&mut p, OpId { counter: 39, device_id: e_id }, posted(T0 - 5), T0);
        assert_eq!(posts(&p.n_store)[1].0, 40);
    }
}

#[test]
fn only_the_newest_week_is_kept_and_a_retag_keeps_the_time_of_the_full_post() {
    let mut p = linked("ss-bp3", 968);
    let e_id = p.e.account.device.device_id;
    let week = hp_identity::backup::week_of(T0);
    at_n(&mut p, OpId { counter: 10, device_id: e_id }, posted(T0), T0);
    // the retag: the next week, the full post's time
    let retag = SyncBody::BackupPosted { week: week + 1, posted_ms: T0 };
    at_n(&mut p, OpId { counter: 11, device_id: e_id }, retag, T0 + WEEK_MS);
    assert_eq!(posts(&p.n_store), vec![(11, e_id, week + 1, T0)]);
    assert_eq!(post_rows(&p.n_store), vec![(week + 1, 11)]);
    // a late op of the week before brings no row back
    at_n(&mut p, OpId { counter: 12, device_id: e_id }, posted(T0 + 1), T0 + WEEK_MS);
    assert_eq!(post_rows(&p.n_store), vec![(week + 1, 11)]);
}

#[test]
fn a_device_whose_clock_is_a_year_ahead_holds_up_nobodys_posts() {
    let mut p = linked("ss-bp4", 972);
    let e_id = p.e.account.device.device_id;
    let week = hp_identity::backup::week_of(T0);
    let year = T0 + 52 * WEEK_MS;
    at_n(&mut p, OpId { counter: 10, device_id: e_id }, posted(year), T0);
    // a time after its own week, or past what the store can hold
    for posted_ms in [year, u64::MAX] {
        at_n(&mut p, OpId { counter: 11, device_id: e_id }, SyncBody::BackupPosted { week, posted_ms }, T0);
    }
    at_n(&mut p, OpId { counter: 12, device_id: e_id }, posted(T0 + 2 * WEEK_MS), T0);
    assert!(posts(&p.n_store).is_empty() && post_rows(&p.n_store).is_empty(), "two weeks ahead is too far");
    at_n(&mut p, OpId { counter: 13, device_id: e_id }, posted(T0 + WEEK_MS), T0);
    assert_eq!(post_rows(&p.n_store), vec![(week + 1, 13)], "one week is the clocks' turn");
    // on the device itself: once its clock is right, its own far row is in nobody's way
    let oe = own_e(&p);
    syncstore::make_op(&mut p.e.store, &p.hk, &oe, posted(year), year).unwrap();
    let (id, a) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, posted(T0), T0).unwrap();
    assert!(a.stored);
    assert_eq!(posts(&p.e.store), vec![(id.counter, e_id, week, T0)]);
    assert_eq!(post_rows(&p.e.store), vec![(week, id.counter as i64)]);
    // and another device's far post, taken while this one's clock was as far ahead, goes too
    at_n(&mut p, OpId { counter: 14, device_id: e_id }, posted(year), year);
    assert_eq!(posts(&p.n_store).len(), 1);
    let on = own_n(&p);
    let (id, _) = syncstore::make_op(&mut p.n_store, &p.hk, &on, posted(T0), T0).unwrap();
    assert_eq!(posts(&p.n_store), vec![(id.counter, p.n.device.device_id, week, T0)]);
}

/// The finished join (state 4) by an invite of X and one under way (state 2) of Y, each with the
/// session its request made (its `setup_id` is the setup's hash), and an older session with Y.
fn put_joins(s: &Store) {
    let sid = |n: u8, setup: &[u8], acc: &[u8; 32]| {
        s.conn()
            .execute(
                "INSERT INTO session (session_id, setup_id, peer_account_id, peer_device_id, status, state_version, state_sealed, updated_ms) VALUES (?1, ?2, ?3, zeroblob(16), 2, 2, x'00', 0)",
                params![&[n; 16][..], &hp_crypto::hash(setup)[..16], &acc[..]],
            )
            .unwrap();
    };
    for (acc, state, setup) in [(X, 4, b"x"), (Y, 2, b"y")] {
        s.conn()
            .execute("INSERT INTO joining (inviter_account, link_sealed, reply_tag, state, bundle, created_ms, setup) VALUES (?1, x'00', zeroblob(8), ?2, x'01', 0, ?3)", params![&acc[..], state, &setup[..]])
            .unwrap();
        sid(acc[0], setup, &acc);
    }
    sid(0x77, b"older", &Y);
}

fn join_states(s: &Store) -> Vec<(u8, i64)> {
    let mut st = s.conn().prepare("SELECT inviter_account, state FROM joining ORDER BY inviter_account").unwrap();
    st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?[0], r.get(1)?))).unwrap().map(|x| x.unwrap()).collect()
}

fn sessions(s: &Store) -> Vec<u8> {
    let mut st = s.conn().prepare("SELECT session_id FROM session ORDER BY session_id").unwrap();
    st.query_map([], |r| Ok(r.get::<_, Vec<u8>>(0)?[0])).unwrap().map(|x| x.unwrap()).collect()
}

/// At every way a contact goes, its finished join goes in the same transaction. A removal leaves a
/// join under way, with its session, the only one the inviter answers in, and no other; a block
/// ends it too (orch's ruling, 2026-12-23) and leaves no session.
#[test]
fn a_finished_join_goes_with_its_contact_and_one_under_way_stays() {
    // an own device's ContactRemoved, and one made here
    let mut p = linked("ss-join", 960);
    put_joins(&p.e.store);
    let oe = own_e(&p);
    for acc in [X, Y] {
        syncstore::make_op(&mut p.e.store, &p.hk, &oe, SyncBody::ContactRemoved { account_id: acc }, T0 + 10).unwrap();
    }
    assert_eq!((join_states(&p.e.store), sessions(&p.e.store)), (vec![(Y[0], 2)], vec![Y[0]]));

    // a block by an op, and here
    put_joins(&p.n_store);
    let on = own_n(&p);
    for acc in [X, Y] {
        syncstore::make_op(&mut p.n_store, &p.hk, &on, block(acc), T0 + 20).unwrap();
    }
    assert_eq!((join_states(&p.n_store), sessions(&p.n_store)), (vec![], vec![]));
    let mut a = Node::new("ss-join-b", 970);
    put_joins(&a.store);
    for acc in [X, Y] {
        account::block(&mut a.store, &acc, 1, T0).unwrap();
    }
    assert_eq!((join_states(&a.store), sessions(&a.store)), (vec![], vec![]));

    // a provisional contact that lapses (X, Y) and one whose manifest does not fit its claim
    let mut a = Node::new("ss-join-p", 980);
    let provisional = |s: &Store, acc: &[u8; 32]| {
        s.conn()
            .execute(
                "INSERT INTO contact (account_id, display_name, name_skeleton, provisional, provisional_until_ms, claimed_device_id, claimed_dik_hash, added_ms) VALUES (?1, 'x', 'x', 1, ?2, zeroblob(16), zeroblob(16), 0)",
                params![&acc[..], T0 as i64],
            )
            .unwrap();
    };
    put_joins(&a.store);
    provisional(&a.store, &X);
    provisional(&a.store, &Y);
    assert_eq!(account::provisional_tick(&mut a.store, T0 + 1).unwrap().len(), 2);
    assert_eq!((join_states(&a.store), sessions(&a.store)), (vec![(Y[0], 2)], vec![Y[0]]));
    let mut a = Node::new("ss-join-c", 990);
    put_joins(&a.store);
    provisional(&a.store, &X);
    assert!(account::confirm_provisional(&mut a.store, &X, b"not a manifest", T0).unwrap().is_err());
    assert_eq!(join_states(&a.store), vec![(Y[0], 2)]);
}

/// A block ends a join under way with the account (orch's ruling, 2026-12-23): its row goes in the
/// block's transaction, and with it what the join had queued: its request's fragments, the rows
/// addressed to the inviter, the first messages waiting and the route to the invite tag. Another
/// join's stay. The same here and by a `Block` from an own other device.
#[test]
fn a_block_ends_a_join_under_way_with_what_it_had_queued() {
    let queued = |s: &Store, acc: &[u8; 32], state: i64| {
        let tag = [acc[0]; 8];
        let c = s.conn();
        c.execute("INSERT INTO joining (inviter_account, link_sealed, reply_tag, state, created_ms) VALUES (?1, x'00', zeroblob(8), ?2, 0)", params![&acc[..], state]).unwrap();
        c.execute("INSERT INTO contact_route (account_id, tag, until_ms) VALUES (?1, ?2, 1)", params![&acc[..], &tag[..]]).unwrap();
        c.execute("INSERT INTO join_queue (inviter_account, content_type, payload, created_ms) VALUES (?1, 1, x'68', 0)", params![&acc[..]]).unwrap();
        // a request fragment to the invite tag, and a session row to the inviter
        c.execute("INSERT INTO outbox (envelope, created_ms, kind, tag0) VALUES (zeroblob(408), 0, 2, ?1)", params![&tag[..]]).unwrap();
        c.execute("INSERT INTO outbox (envelope, created_ms, kind, to_account) VALUES (zeroblob(408), 0, 0, ?1)", params![&acc[..]]).unwrap();
    };
    let left = |s: &Store| {
        let n = |t: &str| s.conn().query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get::<_, i64>(0)).unwrap();
        (n("joining"), n("contact_route"), n("join_queue"), n("outbox"))
    };
    for (i, state) in [1, 2, 3].into_iter().enumerate() {
        let i = i as u64;
        let mut a = Node::new(&format!("ss-endjoin-{state}"), 1000 + i);
        queued(&a.store, &X, state);
        queued(&a.store, &Y, state);
        account::block(&mut a.store, &Y, 1, T0).unwrap();
        assert_eq!((join_states(&a.store), left(&a.store)), (vec![(X[0], state)], (1, 1, 1, 2)), "a block here, state {state}");
    }
    let mut p = linked("ss-endjoin-op", 1010);
    let before = left(&p.n_store).3;
    queued(&p.n_store, &X, 2);
    queued(&p.n_store, &Y, 2);
    let on = own_n(&p);
    syncstore::make_op(&mut p.n_store, &p.hk, &on, block(Y), T0 + 20).unwrap();
    assert_eq!((join_states(&p.n_store), left(&p.n_store)), (vec![(X[0], 2)], (1, 1, 1, 2 + before)), "a block by an op");
    // a removal is not a block: a new invite under way stays with all it has
    syncstore::make_op(&mut p.n_store, &p.hk, &on, SyncBody::ContactRemoved { account_id: X }, T0 + 30).unwrap();
    assert_eq!(left(&p.n_store), (1, 1, 1, 2 + before));
}
