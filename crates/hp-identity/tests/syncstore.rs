//! Own-device sync over the store (M5a §4.2 to §4.4, step 6b): `sync_hash_key` is made at
//! creation, restore and linking, and two linked devices apply, wait and repair lost ops in SQL by
//! the rules `syncsm` models.

mod common;

use common::*;
use hp_crypto::test_rng::TestRng;
use hp_crypto::SecretBytes;
use hp_identity::account;
use hp_identity::own_again::Dropped;
use hp_identity::keys::{AccountKeys, DeviceKeys};
use hp_identity::manifest::build_manifest;
use hp_identity::prekey::create_spk;
use hp_identity::syncrepair::{RepairMemory, SyncHashKey};
use hp_identity::mailbox_store::{self, AskOutcome, ChoiceMemory};
use hp_identity::syncstore::{self, OwnDevices};
use hp_identity::transfer::export_state;
use hp_identity::Account;
use hp_platform::{InMemoryVault, NoAuth};
use hp_store::sql::{params, OptionalExtension};
use hp_store::{BucketKind, PutPolicy, Store};
use hp_wire::consts::MAILBOX_QUOTA_PER_OWNER;
use hp_wire::devrecord::UserText;
use hp_wire::sync::{block_key, sync_kind, MailboxAnswer, MailboxAsk, OpId, SyncBody, SyncOp};

const DAY: u64 = 86_400_000;
const B: [u8; 32] = [0xB; 32];
const X: [u8; 32] = [0x5; 32];
const Y: [u8; 32] = [0x6; 32];

/// E and N, linked: one account, two devices of its manifest.
struct Pair {
    e: Node,
    n_store: Store,
    n: Account,
    n_vault: InMemoryVault,
    n_dir: std::path::PathBuf,
    hk: SyncHashKey,
}

impl Drop for Pair {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.n_dir);
    }
}

/// Randomness for sealing at rest (an applied op may seal a key in the store): a new seed each
/// call, so no two seals share a nonce.
fn rng() -> TestRng {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0x5eed);
    TestRng::seeded(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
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
    linked_prep(name, seed, |e| before(&e.store))
}

/// [`linked`], with `prep` run on E just before its state is exported (a change made there is
/// carried by the link transfer).
fn linked_prep(name: &str, seed: u64, prep: impl FnOnce(&mut Node)) -> Pair {
    link_full(name, seed, false, prep, |_| {}).0
}

/// E (and with `with_d` a third own device D, in E's manifest only) linked to N: `prep` runs on
/// E just before its state is exported, `between` after the export and before E's commit point.
/// E commits with [`account::accept_linked_manifest`], N imports with E as the device that linked
/// it. Returns D's id too.
fn link_full(name: &str, seed: u64, with_d: bool, prep: impl FnOnce(&mut Node), between: impl FnOnce(&mut Node)) -> (Pair, Option<[u8; 16]>) {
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
    prep(&mut e);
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
    (Pair { e, n_store, n, n_vault: vault, n_dir, hk }, d)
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
            syncstore::receive(&mut p.n_store, &p.hk, &on, mem_n, oe.device, &bytes, Some(hp_identity::syncrepair::ListRoute::Link), now, &mut rng()).unwrap()
        } else {
            syncstore::receive(&mut p.e.store, &p.hk, &oe, mem_e, on.device, &bytes, Some(hp_identity::syncrepair::ListRoute::Link), now, &mut rng()).unwrap()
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
    syncstore::make_op(&mut p.e.store, &p.hk, &oe, update("Bee"), T0 + 10, &mut rng()).unwrap();
    syncstore::make_op(&mut p.e.store, &p.hk, &oe, block(X), T0 + 20, &mut rng()).unwrap();
    assert_eq!(nickname(&p.e.store, &B).as_deref(), Some("Bee"));
    assert!(blocked(&p.e.store, &X));
    // both wait for N, in kind order
    let w = syncstore::waiting(&p.e.store, &p.n.device.device_id).unwrap();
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
    let (b1, _) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, block(X), T0 + 10, &mut rng()).unwrap();
    let (u1, _) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, SyncBody::Unblock { undoes: b1, account_id: X }, T0 + 20, &mut rng()).unwrap();
    assert!(!blocked(&p.e.store, &X));
    // N blocks X again; its op reaches E before E's waiting ops leave
    p.n_store.conn().execute("INSERT INTO sync_clock (id, counter) VALUES (1, ?1) ON CONFLICT (id) DO UPDATE SET counter = excluded.counter", [u1.counter as i64]).unwrap();
    let (b2, _) = syncstore::make_op(&mut p.n_store, &p.hk, &on, block(X), T0 + 30, &mut rng()).unwrap();
    assert!(b2 > u1);
    let op = syncstore::rebuild(&p.n_store, sync_kind::BLOCK, &block_key(&X, &b2)).unwrap().unwrap();
    let a = syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut RepairMemory::default(), on.device, &op.encode().unwrap(), None, T0 + 40, &mut rng()).unwrap();
    assert!(a.send.is_empty());
    assert!(blocked(&p.e.store, &X), "N's newer block stands on E");
    // E's waiting Unblock is rebuilt naming b1, and N stays blocked
    let w = syncstore::waiting(&p.e.store, &on.device).unwrap();
    let ops: Vec<&SyncOp> = w.iter().filter_map(|x| x.op.as_ref()).collect();
    let un = ops.iter().find(|o| o.body.kind() == sync_kind::UNBLOCK).unwrap();
    assert!(matches!(un.body, SyncBody::Unblock { undoes, .. } if undoes == b1));
    assert_eq!(un.id, u1);
    for o in ops {
        syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &o.encode().unwrap(), None, T0 + 50, &mut rng()).unwrap();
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
    syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &op.encode().unwrap(), None, T0, &mut rng()).unwrap();
    assert!(syncstore::rebuild(&p.n_store, sync_kind::CONTACT_UPDATE, &c).unwrap().is_none());
    assert_eq!(syncstore::clock(p.n_store.conn()).unwrap().counter(), 5, "the clock moved all the same");
    // E removes B; N then gets an older ContactUpdate: dropped
    let old = syncstore::rebuild(&p.e.store, sync_kind::CONTACT_ADDED, &B).unwrap();
    assert!(old.is_none(), "ContactAdded has no body yet");
    syncstore::make_op(&mut p.e.store, &p.hk, &oe, SyncBody::ContactRemoved { account_id: B }, T0 + 10, &mut rng()).unwrap();
    assert_eq!(nickname(&p.e.store, &B), None);
    let rm = syncstore::rebuild(&p.e.store, sync_kind::CONTACT_REMOVED, &B).unwrap().unwrap();
    // the removal deleted the kind 1 row on E (lower id), so a ContactUpdate is now orphaned there
    assert!(syncstore::rebuild(&p.e.store, sync_kind::CONTACT_UPDATE, &B).unwrap().is_none());
    syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &rm.encode().unwrap(), None, T0 + 20, &mut rng()).unwrap();
    let n_contacts: i64 = p.n_store.conn().query_row("SELECT count(*) FROM contact WHERE account_id = ?1", [&B[..]], |r| r.get(0)).unwrap();
    assert_eq!(n_contacts, 0, "N removed B");
    let stale = SyncOp { id: OpId { counter: 1, device_id: oe.device }, body: update("Old") };
    syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &stale.encode().unwrap(), None, T0 + 30, &mut rng()).unwrap();
    assert!(syncstore::rebuild(&p.n_store, sync_kind::CONTACT_UPDATE, &B).unwrap().is_none());
    // 90 days on, the removal shrinks to sync_gone; the digest does not change
    let before = syncstore::digest(&p.n_store, &p.hk, &on.account).unwrap();
    assert_eq!(syncstore::shrink(&mut p.n_store, &p.hk, T0 + 91 * DAY).unwrap(), 1);
    assert_eq!(syncstore::digest(&p.n_store, &p.hk, &on.account).unwrap(), before);
    // an old ContactUpdate now hits sync_gone: dropped, and the removal is sent back once
    let mut mem = RepairMemory::default();
    let a = syncstore::receive(&mut p.n_store, &p.hk, &on, &mut mem, oe.device, &stale.encode().unwrap(), None, T0 + 92 * DAY, &mut rng()).unwrap();
    assert_eq!(a.send.len(), 1);
    assert_eq!(a.send[0].id, rm.id);
    assert!(matches!(a.send[0].body, SyncBody::ContactRemoved { account_id } if account_id == B));
    let a = syncstore::receive(&mut p.n_store, &p.hk, &on, &mut mem, oe.device, &stale.encode().unwrap(), None, T0 + 92 * DAY, &mut rng()).unwrap();
    assert!(a.send.is_empty(), "once per key per round");
}

#[test]
fn ops_from_a_device_outside_the_own_manifest_change_nothing() {
    let mut p = linked("ss-sender", 950);
    let on = own_n(&p);
    let stranger = [0x77; 16];
    let op = SyncOp { id: OpId { counter: 9, device_id: stranger }, body: block(X) };
    let a = syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), stranger, &op.encode().unwrap(), None, T0, &mut rng()).unwrap();
    assert!(a.send.is_empty() && a.effects.is_empty());
    assert!(!blocked(&p.n_store, &X));
    assert_eq!(syncstore::clock(p.n_store.conn()).unwrap().counter(), 1, "the clock did not move");
    // a digest whose header names another device than the session's: dropped
    let oe = own_e(&p);
    let d = syncstore::digest_op(&p.e.store, &p.hk, &oe).unwrap().unwrap();
    let a = syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), stranger, &d.encode().unwrap(), Some(hp_identity::syncrepair::ListRoute::Link), T0, &mut rng()).unwrap();
    assert!(a.send.is_empty());
}

#[test]
fn a_waiting_row_goes_with_the_id_that_left_and_stays_for_a_newer_op() {
    let mut p = linked("ss-wait", 960);
    let oe = own_e(&p);
    let nd = p.n.device.device_id;
    let (u1, _) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, update("One"), T0 + 10, &mut rng()).unwrap();
    let w = syncstore::waiting(&p.e.store, &nd).unwrap();
    assert_eq!((w.len(), w[0].id), (1, Some(u1)));
    // a newer op for the key is made before the commit of the one that left: its row stays
    let (u2, _) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, update("Two"), T0 + 20, &mut rng()).unwrap();
    p.e.store.transaction(|tx, _| Ok(syncstore::clear_waiting(tx, &nd, w[0].kind, &w[0].key, w[0].id)?)).unwrap();
    assert_eq!(syncstore::pending_count(p.e.store.conn(), &nd).unwrap(), 1);
    let w = syncstore::waiting(&p.e.store, &nd).unwrap();
    assert_eq!(w[0].id, Some(u2));
    assert!(matches!(&w[0].op, Some(SyncOp { id, body: SyncBody::ContactUpdate { nickname, .. } }) if *id == u2 && nickname.0 == b"Two"));
    p.e.store.transaction(|tx, _| Ok(syncstore::clear_waiting(tx, &nd, w[0].kind, &w[0].key, w[0].id)?)).unwrap();
    assert_eq!(syncstore::pending_count(p.e.store.conn(), &nd).unwrap(), 0);
    // a row whose key has no op stored goes without a send (Q-S12)
    p.e.store.conn().execute("INSERT INTO sync_pending (to_device, kind, key) VALUES (?1, ?2, ?3)", params![&nd[..], sync_kind::CONTACT_UPDATE, &X[..]]).unwrap();
    let w = syncstore::waiting(&p.e.store, &nd).unwrap();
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
    let (b1, _) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, block(X), T0 + 10, &mut rng()).unwrap();
    // N blocks X too, and E hears of it
    p.n_store.conn().execute("UPDATE sync_clock SET counter = ?1", [b1.counter as i64]).unwrap();
    let (b2, _) = syncstore::make_op(&mut p.n_store, &p.hk, &on, block(X), T0 + 20, &mut rng()).unwrap();
    let op = syncstore::rebuild(&p.n_store, sync_kind::BLOCK, &block_key(&X, &b2)).unwrap().unwrap();
    syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut RepairMemory::default(), on.device, &op.encode().unwrap(), None, T0 + 30, &mut rng()).unwrap();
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
    syncstore::unblock_with_op(&mut p.e.store, Some(&p.hk), &p.e.account, &X, T0 + 40, &mut rng()).unwrap();
    assert!(!blocked(&p.e.store, &X));
    let w = syncstore::waiting(&p.e.store, &on.device).unwrap();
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
    let (b1, _) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, SyncBody::Block { account_id: X, blocked_ms: T0 + 1, source: 2 }, T0 + 10, &mut rng()).unwrap();
    let (b2, _) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, SyncBody::Block { account_id: X, blocked_ms: T0 + 2, source: 3 }, T0 + 11, &mut rng()).unwrap();
    assert!(b1 < b2 && blocked(&p.e.store, &X));
    let effects = syncstore::unblock_with_op(&mut p.e.store, Some(&p.hk), &p.e.account, &X, T0 + 20, &mut rng()).unwrap();
    assert_eq!(effects, vec![syncstore::Effect::Unblocked(X)]);
    assert!(!blocked(&p.e.store, &X));
    assert!(syncstore::unblock_bodies(p.e.store.conn(), &X).unwrap().is_empty());
    // with no Block standing (a block made before sync ops were made) the row goes and nothing is told
    account::block(&mut p.e.store, &Y, 1, T0 + 30).unwrap();
    assert!(blocked(&p.e.store, &Y));
    assert!(syncstore::unblock_with_op(&mut p.e.store, Some(&p.hk), &p.e.account, &Y, T0 + 40, &mut rng()).unwrap().is_empty());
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
    let (b1, a) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, SyncBody::Block { account_id: X, blocked_ms: T0 + 1, source: 2 }, T0 + 10, &mut rng()).unwrap();
    let _ = (b1, a);
    syncstore::unblock_with_op(&mut p.e.store, Some(&p.hk), &p.e.account, &X, T0 + 20, &mut rng()).unwrap();
    assert!(!blocked(&p.e.store, &X));
    // N, which saw neither, blocks X
    let (b2, _) = syncstore::make_op(&mut p.n_store, &p.hk, &on, SyncBody::Block { account_id: X, blocked_ms: T0 + 2, source: 3 }, T0 + 15, &mut rng()).unwrap();
    let op = syncstore::rebuild(&p.n_store, sync_kind::BLOCK, &block_key(&X, &b2)).unwrap().unwrap();
    let a = syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut mem, on.device, &op.encode().unwrap(), None, T0 + 30, &mut rng()).unwrap();
    assert_eq!(a.effects, vec![syncstore::Effect::Blocked(X)]);
    let row: (i64, u8) = p.e.store.conn().query_row("SELECT blocked_ms, source FROM blocklist WHERE account_id = ?1", [&X[..]], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(row, ((T0 + 2) as i64, 3), "the standing Block's own values");
    // the same Block again changes nothing and tells nothing
    let a = syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut mem, on.device, &op.encode().unwrap(), None, T0 + 31, &mut rng()).unwrap();
    assert!(a.effects.is_empty());
    // a rebuilt Block keeps its own values
    assert!(matches!(syncstore::rebuild(&p.e.store, sync_kind::BLOCK, &block_key(&X, &b2)).unwrap().unwrap().body, SyncBody::Block { blocked_ms, source: 3, .. } if blocked_ms == T0 + 2));
}

/// An `Unblock` row shrinks only once its 90 days are over and every own other device has shown an
/// equal kind 6 digest (Q-S19), and takes its `Block` with it; a `Block` re-sent after that gets its
/// `Unblock` back under the stored id, once per round (Q-S18).
#[test]
fn an_unblock_shrinks_once_every_own_device_holds_it() {
    let mut p = linked("ss-marks", 987);
    let (oe, on) = (own_e(&p), own_n(&p));
    let (b1, _) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, block(X), T0 + 10, &mut rng()).unwrap();
    syncstore::unblock_with_op(&mut p.e.store, Some(&p.hk), &p.e.account, &X, T0 + 20, &mut rng()).unwrap();
    let marks = |st: &Store| -> i64 { st.conn().query_row("SELECT count(*) FROM sync_mark", [], |r| r.get(0)).unwrap() };
    assert_eq!(marks(&p.e.store), 1, "N is marked");
    assert_eq!(syncstore::shrink(&mut p.e.store, &p.hk, T0 + 91 * DAY).unwrap(), 0, "the 90 days are over, the mark is not");
    // N gets both ops and marks E in turn; their digests cross
    let (mut me, mut mn) = (RepairMemory::default(), RepairMemory::default());
    for w in syncstore::waiting(&p.e.store, &on.device).unwrap() {
        syncstore::receive(&mut p.n_store, &p.hk, &on, &mut mn, oe.device, &w.op.unwrap().encode().unwrap(), None, T0 + 30, &mut rng()).unwrap();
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
    let a = syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut mem, on.device, &old.encode().unwrap(), None, T0 + 92 * DAY, &mut rng()).unwrap();
    assert!(!blocked(&p.e.store, &X));
    assert_eq!(a.send.len(), 1);
    assert!(matches!(a.send[0].body, SyncBody::Unblock { undoes, account_id } if undoes == b1 && account_id == X));
    let a = syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut mem, on.device, &old.encode().unwrap(), None, T0 + 92 * DAY, &mut rng()).unwrap();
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
    syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut me, nd, &unb.encode().unwrap(), None, T0 + 10, &mut rng()).unwrap();
    syncstore::receive(&mut p.n_store, &p.hk, &on, &mut mn, oe.device, &unb.encode().unwrap(), None, T0 + 10, &mut rng()).unwrap();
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
        let a = syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut mem, nd, &u.encode().unwrap(), None, now, &mut rng()).unwrap();
        assert!(a.send.is_empty(), "counter {c}");
        assert_eq!(gone(&p.e.store), vec![(6, 5)], "counter {c}");
    }
    // its Block: dropped as a live row, the Unblock goes back, and it is kept as a gone kind 5
    // row (Q-S20 as changed, orch 2026-12-17), so kind 5 agrees with a device that held the pair
    let b = SyncOp { id: blk, body: block(X) };
    let a = syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut mem, nd, &b.encode().unwrap(), None, now, &mut rng()).unwrap();
    assert_eq!(a.send.len(), 1);
    assert!(matches!(a.send[0].body, SyncBody::Unblock { undoes, account_id } if undoes == blk && account_id == X) && a.send[0].id == unb.id);
    assert!(!blocked(&p.e.store, &X));
    assert_eq!(gone(&p.e.store), vec![(5, 3), (6, 5)], "a gone kind 5 row (Q-S20 as changed)");
    let after = syncstore::digest(&p.e.store, &p.hk, &oe.account).unwrap();
    assert_eq!(after.get(6), before.get(6));
    assert_ne!(after.get(5), before.get(5));
    // a second copy adds nothing
    syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut mem, nd, &b.encode().unwrap(), None, now + 1, &mut rng()).unwrap();
    assert_eq!(gone(&p.e.store), vec![(5, 3), (6, 5)]);
    assert_eq!(syncstore::digest(&p.e.store, &p.hk, &oe.account).unwrap(), after);
}

/// An account made before the sync hash key was kept can still block (orch's ruling, rule 6).
#[test]
fn a_block_needs_no_hash_key() {
    let mut p = linked("ss-block-nohk", 989);
    syncstore::block_with_op(&mut p.e.store, None, &p.e.account, &X, 1, T0 + 10, &mut rng()).unwrap();
    assert!(blocked(&p.e.store, &X));
    syncstore::unblock_with_op(&mut p.e.store, None, &p.e.account, &X, T0 + 20, &mut rng()).unwrap();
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
    syncstore::make_op(&mut p.e.store, &p.hk, &oe, SyncBody::ContactRemoved { account_id: B }, T0 + 10, &mut rng()).unwrap();
    let rm = syncstore::rebuild(&p.e.store, sync_kind::CONTACT_REMOVED, &B).unwrap().unwrap();
    syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &rm.encode().unwrap(), None, T0 + 20, &mut rng()).unwrap();
    for s in [&p.e.store, &p.n_store] {
        assert_eq!(forward_rows(s, &B), 0, "the removed contact's");
        assert_eq!(forward_rows(s, &c), 5, "another contact's stay");
    }
    // a block, made on N and applied on E
    let (id, _) = syncstore::make_op(&mut p.n_store, &p.hk, &on, block(c), T0 + 30, &mut rng()).unwrap();
    let bl = syncstore::rebuild(&p.n_store, sync_kind::BLOCK, &block_key(&c, &id)).unwrap().unwrap();
    syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut RepairMemory::default(), on.device, &bl.encode().unwrap(), None, T0 + 40, &mut rng()).unwrap();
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
    syncstore::block_with_op(&mut p.e.store, Some(&p.hk), &p.e.account, &B, 1, T0 + 10, &mut rng()).unwrap();
    assert!(blocked(&p.e.store, &B));
    assert_eq!(forward_rows(&p.e.store, &B), 0, "the blocked contact's");
    assert_eq!(forward_rows(&p.e.store, &c), 5, "another contact's stay");
}

/// An outbox row for `acc`, built as `bundle` or not yet.
fn put_waiting(s: &Store, acc: &[u8; 32], bundle: Option<[u8; 16]>) -> i64 {
    let c = s.conn();
    c.execute("INSERT INTO outbox (envelope, to_account, created_ms, bundle_id) VALUES (zeroblob(400), ?1, 1, ?2)", params![&acc[..], bundle.as_ref().map(|b| &b[..])]).unwrap();
    c.last_insert_rowid()
}

/// M5a §5.3: a row of the outbox ends with a block, in the block's transaction: made here, with its
/// op or without, and heard of from an own device, which tells the node what went. Another
/// contact's rows stay, and a removal leaves them all.
#[test]
fn a_block_drops_the_outbox_rows_of_the_blocked_account() {
    let mut p = linked("ss-waiting", 965);
    let (oe, on) = (own_e(&p), own_n(&p));
    let c = [0xC; 32];
    let rows = |s: &Store, acc: &[u8; 32]| account::waiting_rows(s.conn(), acc).unwrap();
    let mut ids = Vec::new();
    for s in [&p.e.store, &p.n_store] {
        ids.push((put_waiting(s, &B, Some([1; 16])), put_waiting(s, &B, None)));
        put_waiting(s, &c, Some([2; 16]));
    }
    let of_b = |i: usize| Dropped { rows: vec![ids[i].0, ids[i].1], bundles: vec![[1; 16]] };
    assert_eq!((rows(&p.e.store, &B), rows(&p.n_store, &B)), (of_b(0), of_b(1)));
    assert_eq!(account::all_waiting_rows(p.e.store.conn()).unwrap().into_keys().collect::<Vec<_>>(), [B, c].into_iter().collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>());
    syncstore::block_with_op(&mut p.e.store, Some(&p.hk), &p.e.account, &B, 1, T0 + 10, &mut rng()).unwrap();
    let mut told = Dropped::default();
    for w in syncstore::waiting(&p.e.store, &on.device).unwrap() {
        let op = w.op.expect("rebuilt").encode().unwrap();
        let a = syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &op, None, T0 + 20, &mut rng()).unwrap();
        told.rows.extend(a.waiting.rows);
        told.bundles.extend(a.waiting.bundles);
    }
    assert_eq!(told, of_b(1), "the node hears which");
    for s in [&p.e.store, &p.n_store] {
        assert_eq!((rows(s, &B), rows(s, &c).rows.len()), (Dropped::default(), 1), "the blocked account's went, and no other's");
    }
    syncstore::remove_contact_with_op(&mut p.e.store, &p.e.account, &c, T0 + 30, &mut rng()).unwrap();
    assert_eq!(rows(&p.e.store, &c).rows.len(), 1, "a removal is no block");
    account::block(&mut p.e.store, &c, 1, T0 + 40).unwrap();
    assert_eq!(rows(&p.e.store, &c), Dropped::default());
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
    assert!(matches!(syncstore::rebuild(&p.n_store, sync_kind::UNBLOCK, &block_key(&X, &undoes)).unwrap().unwrap().body, SyncBody::Unblock { undoes: u, .. } if u == undoes));
    // at the commit point N holds exactly E's kind 6 rows, so neither marks the other (orch,
    // 2026-12-17; the link-time marks are tested below)
    let marked = |st: &Store, d: &[u8; 16]| -> bool {
        st.conn().query_row("SELECT 1 FROM sync_mark WHERE to_device = ?1 AND key = ?2", params![&d[..], &block_key(&X, &undoes)[..]], |_| Ok(())).optional().unwrap().is_some()
    };
    assert!(!marked(&p.n_store, &p.e.account.device.device_id));
    assert!(!marked(&p.e.store, &p.n.device.device_id));
}

// ------------------------------------------------------------- mailbox kinds 15, 17, 20 (step 6d)

const C: [u8; 32] = [0xC; 32];
const HOUR: u64 = 3_600_000;

/// [`linked`], with contact C added on both devices.
fn linked_bc(name: &str, seed: u64) -> Pair {
    let mut p = linked(name, seed);
    let set = account::own_aks(&p.e.store, &p.e.account).unwrap();
    account::add_contact(&mut p.e.store, &C, "Cee", &set, T0, &mut p.e.rng).unwrap();
    account::add_contact(&mut p.n_store, &C, "Cee", &set, T0, &mut TestRng::seeded(seed + 9)).unwrap();
    p
}

/// Sends every op waiting on one device for the other, and forgets them there. `to_n`: E to N.
fn deliver(p: &mut Pair, to_n: bool, now: u64) -> Vec<syncstore::Answer> {
    let (oe, on) = (own_e(p), own_n(p));
    let (from, to_dev) = if to_n { (&p.e.store, on.device) } else { (&p.n_store, oe.device) };
    let ops: Vec<SyncOp> = syncstore::waiting(from, &to_dev).unwrap().into_iter().filter_map(|w| w.op).collect();
    let from = if to_n { &p.e.store } else { &p.n_store };
    from.conn().execute("DELETE FROM sync_pending WHERE to_device = ?1", [&to_dev[..]]).unwrap();
    let mut rng = TestRng::seeded(now);
    ops.iter()
        .map(|op| {
            let bytes = op.encode().unwrap();
            if to_n {
                syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &bytes, None, now, &mut rng).unwrap()
            } else {
                syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut RepairMemory::default(), on.device, &bytes, None, now, &mut rng).unwrap()
            }
        })
        .collect()
}

/// `(slot, account, key)` of each own mailbox row.
fn mailboxes(store: &Store) -> Vec<(u8, [u8; 32], [u8; 32])> {
    account::current_mailboxes(store)
        .unwrap()
        .iter()
        .map(|m| (m.slot, m.account_id, *mailbox_store::choice_row(store.conn(), store.sealer(), m.slot).unwrap().key.expose_secret()))
        .collect()
}

fn listen_keys(store: &Store) -> i64 {
    store.conn().query_row("SELECT count(*) FROM mailbox_key_held WHERE mode = 1", [], |r| r.get(0)).unwrap()
}

/// One device sees `acc` every hour of the day before `now` and chooses.
fn choose_on(store: &mut Store, own: &OwnDevices, hk: &SyncHashKey, acc: &[u8; 32], now: u64, seed: u64) -> mailbox_store::ChoiceOutcome {
    for h in now / HOUR - 23..=now / HOUR {
        mailbox_store::record_seen(store, acc, h * HOUR, true).unwrap();
    }
    mailbox_store::choose_now(store, hk, own, &mut ChoiceMemory::default(), now, &mut TestRng::seeded(seed)).unwrap()
}

#[test]
fn a_duty_and_its_owners_block_reach_the_other_device() {
    let mut p = linked_bc("ss-duty", 1000);
    let oe = own_e(&p);
    let a = MailboxAsk { slot: 2, key: hp_wire::SecretKey32::from_bytes([7; 32]), quota: 1 };
    let r = mailbox_store::on_ask(&mut p.e.store, &p.hk, &oe, &B, &a, T0 + 10, u64::MAX, T0 + 10, &mut TestRng::seeded(1)).unwrap();
    assert_eq!(r, AskOutcome::Answer(MailboxAnswer { slot: 2, accept: true }));
    let ans = deliver(&mut p, true, T0 + 20);
    assert!(ans.iter().any(|a| a.mailbox.duties_changed));
    let d = mailbox_store::duties(&p.n_store).unwrap();
    assert_eq!((d.len(), d[0].owner, d[0].slot, *d[0].key.expose_secret(), d[0].serving), (1, B, 2, [7; 32], true));
    // N serves B too, and holds a bundle for it
    let r = p.n_store.relay();
    let bucket = r.ensure_bucket(BucketKind::Mailbox, &B, MAILBOX_QUOTA_PER_OWNER).unwrap();
    r.put(bucket, &[1; 16], 0, T0, T0 + 30 * DAY, &[0u8; 100], PutPolicy::Reject).unwrap();
    // E blocks B: on N the duty ends and the bucket is deleted
    syncstore::make_op(&mut p.e.store, &p.hk, &oe, block(B), T0 + 30, &mut rng()).unwrap();
    assert!(mailbox_store::duties(&p.e.store).unwrap().is_empty());
    let ans = deliver(&mut p, true, T0 + 40);
    assert!(ans.iter().any(|a| a.effects.contains(&syncstore::Effect::Blocked(B))));
    assert!(mailbox_store::duties(&p.n_store).unwrap().is_empty());
    assert!(p.n_store.relay().items(BucketKind::Mailbox).unwrap().is_empty());
    assert_eq!(p.n_store.relay().kind_used(BucketKind::Mailbox).unwrap(), 0);
}

#[test]
fn two_devices_choosing_one_slot_keep_the_newer_ask() {
    let mut p = linked_bc("ss-choice-new", 1010);
    let (oe, on) = (own_e(&p), own_n(&p));
    let t = T0 + 30 * HOUR;
    let e_out = choose_on(&mut p.e.store, &oe, &p.hk, &B, t, 1);
    let n_out = choose_on(&mut p.n_store, &on, &p.hk, &C, t + 1000, 2);
    assert_eq!((e_out.asks[0].0, e_out.asks[0].1.slot), (B, 0));
    assert_eq!((n_out.asks[0].0, n_out.asks[0].1.slot), (C, 0));
    // E's older row loses on N, which makes its row again
    let ans = deliver(&mut p, true, t + 2000);
    assert!(ans.iter().all(|a| a.mailbox.release.is_empty()));
    assert_eq!(mailboxes(&p.n_store).iter().map(|m| m.1).collect::<Vec<_>>(), vec![C]);
    // N's row stands on E, which releases B
    let ans = deliver(&mut p, false, t + 3000);
    assert!(ans.iter().any(|a| a.mailbox.release == vec![(B, 0)]));
    assert_eq!(mailboxes(&p.e.store), mailboxes(&p.n_store));
    assert_eq!(mailboxes(&p.e.store)[0].1, C);
    assert_eq!(listen_keys(&p.e.store), 1, "B's key is held and listened on");
    assert!(deliver(&mut p, true, t + 4000).is_empty(), "quiet");
    assert_eq!(syncstore::digest(&p.e.store, &p.hk, &oe.account).unwrap(), syncstore::digest(&p.n_store, &p.hk, &on.account).unwrap());
}

#[test]
fn two_devices_asking_for_one_slot_at_once_keep_the_lower_account() {
    let mut p = linked_bc("ss-choice-tie", 1020);
    let (oe, on) = (own_e(&p), own_n(&p));
    let t = T0 + 30 * HOUR;
    choose_on(&mut p.e.store, &oe, &p.hk, &B, t, 1);
    choose_on(&mut p.n_store, &on, &p.hk, &C, t, 2);
    let ans = deliver(&mut p, true, t + 1000);
    assert!(ans.iter().any(|a| a.mailbox.release == vec![(C, 0)]), "B < C: N releases C");
    deliver(&mut p, false, t + 2000);
    assert_eq!(mailboxes(&p.e.store), mailboxes(&p.n_store));
    assert_eq!(mailboxes(&p.e.store)[0].1, B);
    assert_eq!(listen_keys(&p.n_store), 1);
    assert_eq!(syncstore::digest(&p.e.store, &p.hk, &oe.account).unwrap(), syncstore::digest(&p.n_store, &p.hk, &on.account).unwrap());
}

#[test]
fn a_released_mailbox_is_released_on_the_other_device() {
    let mut p = linked_bc("ss-choice-rel", 1030);
    let oe = own_e(&p);
    let t = T0 + 30 * HOUR;
    choose_on(&mut p.e.store, &oe, &p.hk, &B, t, 1);
    deliver(&mut p, true, t + 1000);
    assert_eq!(mailboxes(&p.n_store), mailboxes(&p.e.store));
    mailbox_store::set_excluded(&mut p.e.store, &p.hk, &oe, &B, true, t + 2000, &mut rng()).unwrap();
    let out = mailbox_store::choose_now(&mut p.e.store, &p.hk, &oe, &mut ChoiceMemory::default(), t + 3000, &mut TestRng::seeded(3)).unwrap();
    assert_eq!(out.releases, vec![(B, 0)]);
    let ans = deliver(&mut p, true, t + 4000);
    assert!(ans.iter().any(|a| a.mailbox.release == vec![(B, 0)]));
    assert!(mailboxes(&p.n_store).is_empty());
    assert_eq!(listen_keys(&p.n_store), 1, "the key is held and listened on");
    assert!(mailbox_store::candidates(&p.n_store, &ChoiceMemory::default(), t + 5000).unwrap().is_empty(), "excluded on N too");
}

/// The choice's rows and the ops that tell the own other devices are one commit. With the rows alone,
/// a stop in between would leave the own devices apart for good: no digest shows a row without an op.
#[test]
fn a_choice_and_an_ask_are_stored_with_their_ops_or_not_at_all() {
    let mut p = linked_bc("ss-choice-one", 1035);
    let oe = own_e(&p);
    let t = T0 + 30 * HOUR;
    let fail = |s: &Store, table: &str| s.conn().execute_batch(&format!("CREATE TEMP TRIGGER injected BEFORE INSERT ON main.{table} BEGIN SELECT RAISE(ABORT, 'injected'); END")).unwrap();
    let mend = |s: &Store| s.conn().execute_batch("DROP TRIGGER temp.injected").unwrap();
    choose_on(&mut p.e.store, &oe, &p.hk, &B, t, 1);
    deliver(&mut p, true, t + 1000);
    let (before, keys) = (mailboxes(&p.e.store), listen_keys(&p.e.store));
    assert_eq!(before.len(), 1);
    mailbox_store::set_excluded(&mut p.e.store, &p.hk, &oe, &B, true, t + 2000, &mut rng()).unwrap();
    deliver(&mut p, true, t + 2500);
    let choose = |s: &mut Store, now: u64| mailbox_store::choose_now(s, &p.hk, &oe, &mut ChoiceMemory::default(), now, &mut TestRng::seeded(3));
    fail(&p.e.store, "sync_pending");
    assert!(choose(&mut p.e.store, t + 3000).is_err());
    assert_eq!((mailboxes(&p.e.store), listen_keys(&p.e.store)), (before, keys), "nothing is released without its op");
    mend(&p.e.store);
    assert_eq!(choose(&mut p.e.store, t + 4000).unwrap().releases, vec![(B, 0)]);
    deliver(&mut p, true, t + 5000);
    assert!(mailboxes(&p.n_store).is_empty(), "and N hears of it");
    // the served side: the duty with its op and its quota
    let a = MailboxAsk { slot: 1, key: hp_wire::SecretKey32::from_bytes([7; 32]), quota: 1 << 20 };
    p.e.store.conn().execute_batch("CREATE TEMP TRIGGER injected BEFORE UPDATE OF quota ON main.mailbox_duty BEGIN SELECT RAISE(ABORT, 'injected'); END").unwrap();
    assert!(mailbox_store::on_ask(&mut p.e.store, &p.hk, &oe, &C, &a, t + 6000, u64::MAX, t + 6000, &mut rng()).is_err());
    assert!(mailbox_store::duties(&p.e.store).unwrap().is_empty(), "no duty with another quota than the one asked for");
    mend(&p.e.store);
    mailbox_store::on_ask(&mut p.e.store, &p.hk, &oe, &C, &a, t + 7000, u64::MAX, t + 7000, &mut rng()).unwrap();
    assert_eq!(mailbox_store::duties(&p.e.store).unwrap()[0].quota, 1 << 20);
}

/// M5a §4.3: what goes again to an own device waits for a session with it. However much of that there
/// is, it holds up no other device, nor the setup of that session itself.
#[test]
fn what_waits_for_one_own_device_holds_up_no_other() {
    use hp_identity::own_again::{due, OwnRef};
    let p = linked("ss-again", 1036);
    let (d1, d2) = ([1u8; 16], [2u8; 16]);
    let put = |d: &[u8; 16], r: &OwnRef| p.e.store.conn().execute("INSERT INTO own_again (to_device, own_ref, until_ms) VALUES (?1, ?2, ?3)", params![&d[..], r.encode(), (T0 + DAY) as i64]).unwrap();
    let msg = |i: u64| OwnRef::Message { conv: B, id: i.to_be_bytes() };
    for i in 0..100 {
        put(&d1, &msg(i));
    }
    put(&d1, &OwnRef::Setup);
    put(&d2, &OwnRef::Setup);
    put(&d2, &msg(7));
    let got = |with: &[[u8; 16]], limit| due(p.e.store.conn(), T0, |d| with.contains(d), limit).unwrap().into_iter().map(|a| (a.device, a.what)).collect::<Vec<_>>();
    assert_eq!(got(&[d2], 64), vec![(d1, OwnRef::Setup), (d2, OwnRef::Setup), (d2, msg(7))]);
    assert_eq!(got(&[], 64), vec![(d1, OwnRef::Setup), (d2, OwnRef::Setup)]);
    let all = got(&[d1, d2], 64);
    assert_eq!((all.len(), &all[0], &all[63]), (64, &(d1, msg(0)), &(d1, msg(63))), "in the order it was sent, and no more at once");
}

#[test]
fn presence_rings_from_another_device_are_merged_and_not_stored_as_ops() {
    let mut p = linked("ss-presence", 1040);
    let oe = own_e(&p);
    let h = T0 / HOUR + 50;
    mailbox_store::record_seen(&mut p.e.store, &B, (h - 3) * HOUR, true).unwrap();
    mailbox_store::record_met(&mut p.e.store, &B, (h - 3) * HOUR).unwrap();
    mailbox_store::record_seen(&mut p.n_store, &B, (h - 1) * HOUR, false).unwrap();
    let rows: i64 = p.e.store.conn().query_row("SELECT count(*) FROM sync_lww", [], |r| r.get(0)).unwrap();
    let ops = mailbox_store::presence_ops(&mut p.e.store, &oe, h * HOUR).unwrap();
    assert_eq!(ops.len(), 1);
    let on = own_n(&p);
    for op in &ops {
        syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &op.encode().unwrap(), None, h * HOUR, &mut TestRng::seeded(1)).unwrap();
    }
    let got = mailbox_store::presence(p.n_store.conn(), &B).unwrap().unwrap();
    assert_eq!(got.uptime(), 2 * 1000 / 336, "both hours, merged");
    assert!(got.meet() > 0);
    assert_eq!(got.internet(), 500);
    let kind20: i64 = p.n_store.conn().query_row("SELECT count(*) FROM sync_lww WHERE kind = 20", [], |r| r.get(0)).unwrap();
    assert_eq!(kind20, 0);
    let after: i64 = p.e.store.conn().query_row("SELECT count(*) FROM sync_lww", [], |r| r.get(0)).unwrap();
    assert_eq!(after, rows, "no row made on E either");
}

// ------------------------------------------------------------------------ step 6d's kinds

fn op_bytes(op: &SyncOp) -> Vec<u8> {
    op.encode().unwrap().to_vec()
}

/// The op stored at `(kind, key)`, rebuilt and encoded (its body holds keys: compared as bytes).
fn stored(store: &Store, kind: u8, key: &[u8]) -> Option<Vec<u8>> {
    syncstore::rebuild(store, kind, key).unwrap().map(|o| op_bytes(&o))
}

/// E's waiting ops leave for N, which applies each; the effects N reported.
fn drain(p: &mut Pair, now: u64) -> Vec<syncstore::Effect> {
    let (oe, on) = (own_e(p), own_n(p));
    let mut eff = Vec::new();
    for x in syncstore::waiting(&p.e.store, &on.device).unwrap() {
        let op = x.op.expect("rebuilt");
        let a = syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &op_bytes(&op), None, now, &mut rng()).unwrap();
        eff.extend(a.effects);
    }
    p.e.store.conn().execute("DELETE FROM sync_pending", []).unwrap();
    eff
}

fn same_digests(p: &Pair) {
    let own = own_e(p).account;
    assert_eq!(syncstore::digest(&p.e.store, &p.hk, &own).unwrap(), syncstore::digest(&p.n_store, &p.hk, &own).unwrap());
}

/// Makes the op of `(kind, key)` on E from E's state now; it waits for N with its stored id.
fn make_from_state(p: &mut Pair, kind: u8, key: &[u8], now: u64) -> OpId {
    let oe = own_e(p);
    let body = syncstore::body_now(&p.e.store, kind, key).unwrap().expect("state to make it from");
    let (id, _) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, body, now, &mut rng()).unwrap();
    let w = syncstore::waiting(&p.e.store, &p.n.device.device_id).unwrap();
    let x = w.iter().find(|x| x.kind == kind && x.key == key).expect("waiting for N");
    assert_eq!(x.id, Some(id));
    assert_eq!(x.op.as_ref().map(|o| o.id), Some(id), "rebuilt with the stored id");
    id
}

fn held_listen(store: &Store, now: u64) -> Vec<[u8; 32]> {
    account::held_mailbox_keys(store, hp_identity::aks::tag_epoch(now)).unwrap().listen.iter().map(|k| *k.expose_secret()).collect()
}

#[test]
fn a_mailbox_choice_made_here_converges_on_the_other_device() {
    let mut p = linked("ss-mbox", 1100);
    let plan = hp_identity::mailbox::SlotPlan { ask: vec![(1, B)], release: vec![] };
    account::apply_mailbox_plan(&mut p.e.store, &plan, T0 + 10, &mut p.e.rng).unwrap();
    let id = make_from_state(&mut p, sync_kind::MAILBOX_CHOICE, &[1], T0 + 20);
    let eff = drain(&mut p, T0 + 30);
    assert_eq!(eff, vec![syncstore::Effect::MailboxesChanged]);
    let n_boxes = account::current_mailboxes(&p.n_store).unwrap();
    assert_eq!(n_boxes.len(), 1);
    assert_eq!(n_boxes, account::current_mailboxes(&p.e.store).unwrap());
    assert_eq!(stored(&p.n_store, sync_kind::MAILBOX_CHOICE, &[1]), stored(&p.e.store, sync_kind::MAILBOX_CHOICE, &[1]), "the same row, key included");
    assert_eq!(syncstore::rebuild(&p.n_store, sync_kind::MAILBOX_CHOICE, &[1]).unwrap().unwrap().id, id);
    same_digests(&p);
}

#[test]
fn a_released_mailbox_goes_as_its_released_row_and_its_key_is_held_there() {
    let mut p = linked("ss-mbox-rel", 1110);
    let ask = hp_identity::mailbox::SlotPlan { ask: vec![(1, B)], release: vec![] };
    account::apply_mailbox_plan(&mut p.e.store, &ask, T0 + 10, &mut p.e.rng).unwrap();
    make_from_state(&mut p, sync_kind::MAILBOX_CHOICE, &[1], T0 + 20);
    drain(&mut p, T0 + 30);
    let now = T0 + DAY;
    assert!(held_listen(&p.n_store, now).is_empty());
    // E releases the slot: its op is the released row, all zeros but the slot
    let rel = hp_identity::mailbox::SlotPlan { ask: vec![], release: vec![(1, B)] };
    account::apply_mailbox_plan(&mut p.e.store, &rel, now, &mut p.e.rng).unwrap();
    let id = make_from_state(&mut p, sync_kind::MAILBOX_CHOICE, &[1], now + 10);
    let op = syncstore::rebuild(&p.e.store, sync_kind::MAILBOX_CHOICE, &[1]).unwrap().unwrap();
    assert_eq!(op.id, id);
    let SyncBody::MailboxChoice(m) = &op.body else { panic!("kind 15") };
    assert_eq!((m.slot, m.state, m.account_id, *m.key.expose_secret(), m.asked_ms, m.listen_until_epoch), (1, 3, [0; 32], [0; 32], 0, None));
    let e_held = held_listen(&p.e.store, now);
    assert_eq!(e_held.len(), 1);
    let eff = drain(&mut p, now + 20);
    assert_eq!(eff, vec![syncstore::Effect::MailboxesChanged]);
    assert!(account::current_mailboxes(&p.n_store).unwrap().is_empty(), "the slot is free on N");
    assert_eq!(held_listen(&p.n_store, now), e_held, "N listens on the released key, as at a release made there");
    assert_eq!(stored(&p.n_store, sync_kind::MAILBOX_CHOICE, &[1]), stored(&p.e.store, sync_kind::MAILBOX_CHOICE, &[1]));
    same_digests(&p);

    // a device that never had the slot only stores the row
    let mut q = linked("ss-mbox-rel2", 1120);
    account::apply_mailbox_plan(&mut q.e.store, &ask, T0 + 10, &mut q.e.rng).unwrap();
    account::apply_mailbox_plan(&mut q.e.store, &rel, now, &mut q.e.rng).unwrap();
    let id = make_from_state(&mut q, sync_kind::MAILBOX_CHOICE, &[1], now + 10);
    let eff = drain(&mut q, now + 20);
    assert_eq!(eff, vec![syncstore::Effect::Other]);
    assert!(held_listen(&q.n_store, now).is_empty());
    assert_eq!(syncstore::rebuild(&q.n_store, sync_kind::MAILBOX_CHOICE, &[1]).unwrap().unwrap().id, id);
    same_digests(&q);
}

#[test]
fn a_mailbox_released_with_a_key_or_an_account_is_dropped() {
    let mut p = linked("ss-mbox-bad", 1125);
    let (oe, on) = (own_e(&p), own_n(&p));
    let bad = SyncOp {
        id: OpId { counter: 7, device_id: oe.device },
        body: SyncBody::MailboxChoice(hp_wire::devrecord::MailboxOwn { slot: 2, account_id: [0; 32], key: hp_wire::SecretKey32::from_bytes([9; 32]), state: 3, asked_ms: 0, listen_until_epoch: None }),
    };
    syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &op_bytes(&bad), None, T0, &mut rng()).unwrap();
    assert!(syncstore::rebuild(&p.n_store, sync_kind::MAILBOX_CHOICE, &[2]).unwrap().is_none(), "no row");
}

#[test]
fn a_mailbox_duty_converges_and_its_release_follows() {
    let mut p = linked("ss-duty-row", 1130);
    let c = [0xC; 32];
    let mut r = TestRng::seeded(1131);
    let sealed = p.e.store.sealer().seal(&mut r, "mailbox_duty", "key_sealed", &c, &[0x42; 32]).unwrap();
    p.e.store
        .conn()
        .execute("INSERT INTO mailbox_duty (owner, key_sealed, slot, accepted_ms, last_owner_seen_ms, state) VALUES (?1, ?2, 3, ?3, ?3, 1)", params![&c[..], sealed, T0 as i64])
        .unwrap();
    let id = make_from_state(&mut p, sync_kind::MAILBOX_DUTY, &c, T0 + 10);
    assert_eq!(drain(&mut p, T0 + 20), vec![syncstore::Effect::DutyChanged(c)]);
    assert_eq!(stored(&p.n_store, sync_kind::MAILBOX_DUTY, &c), stored(&p.e.store, sync_kind::MAILBOX_DUTY, &c), "the same duty, key included");
    assert_eq!(syncstore::rebuild(&p.n_store, sync_kind::MAILBOX_DUTY, &c).unwrap().unwrap().id, id);
    same_digests(&p);
    // released on E
    p.e.store.conn().execute("UPDATE mailbox_duty SET state = 2 WHERE owner = ?1", [&c[..]]).unwrap();
    make_from_state(&mut p, sync_kind::MAILBOX_DUTY, &c, T0 + 30);
    drain(&mut p, T0 + 40);
    let state: i64 = p.n_store.conn().query_row("SELECT state FROM mailbox_duty WHERE owner = ?1", [&c[..]], |r| r.get(0)).unwrap();
    assert_eq!(state, 2);
    same_digests(&p);
}

#[test]
fn an_aks_update_after_a_rotation_converges_and_the_old_set_is_listened_on() {
    let mut p = linked("ss-aks", 1150);
    let own = own_e(&p).account;
    let old = account::own_aks(&p.n_store, &p.n).unwrap();
    account::block(&mut p.e.store, &X, 1, T0 + DAY).unwrap();
    let rot = account::rotation_tick(&mut p.e.store, &p.e.account, T0 + DAY, &mut p.e.rng).unwrap().expect("rotates");
    let id = make_from_state(&mut p, sync_kind::AKS_UPDATE, &own, T0 + DAY + 10);
    assert_eq!(drain(&mut p, T0 + DAY + 20), vec![syncstore::Effect::AksChanged]);
    let n_set = account::own_aks_full(&p.n_store, &p.n).unwrap();
    assert_eq!(&n_set.set.encode().unwrap()[..], &rot.aks.encode().unwrap()[..], "N's set is E's new one");
    assert_eq!(&n_set.encode().unwrap()[..], &account::own_aks_full(&p.e.store, &p.e.account).unwrap().encode().unwrap()[..], "with its beacon_seed");
    let listen: Option<i64> = p
        .n_store
        .conn()
        .query_row("SELECT listen_until_epoch FROM address_key_set WHERE account_id = ?1 AND aks_version = ?2", params![&own[..], old.aks_version as i64], |r| r.get(0))
        .unwrap();
    assert!(listen.is_some(), "the old set is listened on until AKS_OLD_LISTEN ends");
    assert_eq!(syncstore::rebuild(&p.n_store, sync_kind::AKS_UPDATE, &own).unwrap().unwrap().id, id);
    same_digests(&p);
    // the same op again changes nothing
    let op = syncstore::rebuild(&p.e.store, sync_kind::AKS_UPDATE, &own).unwrap().unwrap();
    let (oe, on) = (own_e(&p), own_n(&p));
    let a = syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &op_bytes(&op), None, T0 + DAY + 30, &mut rng()).unwrap();
    assert!(a.effects.is_empty());
}

/// §4.3 with step 6a's order: equal pairs from two makers go to the lower BLAKE3 of the public
/// set, in both orders of arrival; the same maker's other set with that pair never wins.
#[test]
fn an_aks_tie_goes_to_the_lower_hash_in_both_orders() {
    let mut r = TestRng::seeded(1161);
    let (own, e_dev, n_dev, cur) = {
        let p = linked("ss-aks-tie0", 1160);
        (own_e(&p).account, p.e.account.device.device_id, p.n.device.device_id, account::own_aks(&p.n_store, &p.n).unwrap())
    };
    let pair = (cur.manifest_version, cur.aks_version + 100);
    let mk = |r: &mut TestRng| hp_identity::aks::generate(pair.1, pair.0, cur.effective_epoch, true, 0, r);
    let h = |s: &hp_wire::OwnAddressKeySet| hp_crypto::hash(&s.set.encode().unwrap());
    let (s_e, s_n) = (mk(&mut r), mk(&mut r));
    let low = if h(&s_e) < h(&s_n) { (e_dev, h(&s_e)) } else { (n_dev, h(&s_n)) };
    let op = |c: u64, d: [u8; 16], s: &hp_wire::OwnAddressKeySet| SyncOp { id: OpId { counter: c, device_id: d }, body: SyncBody::AksUpdate(hp_wire::OwnAddressKeySet::decode(&s.encode().unwrap()).unwrap()) };
    for (name, seed, first) in [("ss-aks-tie1", 1160, true), ("ss-aks-tie2", 1160, false)] {
        let mut p = linked(name, seed);
        let (oe, on) = (own_e(&p), own_n(&p));
        let (a, b) = (op(10, e_dev, &s_e), op(11, n_dev, &s_n));
        let order = if first { [a, b] } else { [b, a] };
        for o in &order {
            // both come over E's session; N's own set is a re-sent op with its maker's id
            syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &op_bytes(o), None, T0 + DAY, &mut rng()).unwrap();
        }
        let stands = account::own_aks(&p.n_store, &p.n).unwrap();
        assert_eq!(hp_crypto::hash(&stands.encode().unwrap()), low.1, "{name}: the lower hash stands");
        let st = syncstore::rebuild(&p.n_store, sync_kind::AKS_UPDATE, &own).unwrap().unwrap();
        assert_eq!(st.id.device_id, low.0, "{name}: with its maker");
        // the same maker's other set with the same pair never wins, even with a lower hash
        let lower = loop {
            let s = mk(&mut r);
            if h(&s) < low.1 {
                break s;
            }
        };
        syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &op_bytes(&op(12, low.0, &lower)), None, T0 + DAY, &mut rng()).unwrap();
        assert_eq!(hp_crypto::hash(&account::own_aks(&p.n_store, &p.n).unwrap().encode().unwrap()), low.1, "{name}: same maker, no win");
    }
}

#[test]
fn lost_aks_mailbox_and_duty_ops_are_repaired_by_one_round() {
    let mut p = linked("ss-6d-round", 1170);
    let own = own_e(&p).account;
    account::block(&mut p.e.store, &X, 1, T0 + DAY).unwrap();
    account::rotation_tick(&mut p.e.store, &p.e.account, T0 + DAY, &mut p.e.rng).unwrap().expect("rotates");
    make_from_state(&mut p, sync_kind::AKS_UPDATE, &own, T0 + DAY + 1);
    let plan = hp_identity::mailbox::SlotPlan { ask: vec![(0, B)], release: vec![] };
    account::apply_mailbox_plan(&mut p.e.store, &plan, T0 + DAY + 2, &mut p.e.rng).unwrap();
    make_from_state(&mut p, sync_kind::MAILBOX_CHOICE, &[0], T0 + DAY + 3);
    let c = [0xC; 32];
    let sealed = p.e.store.sealer().seal(&mut TestRng::seeded(1171), "mailbox_duty", "key_sealed", &c, &[0x42; 32]).unwrap();
    p.e.store
        .conn()
        .execute("INSERT INTO mailbox_duty (owner, key_sealed, slot, accepted_ms, last_owner_seen_ms, state) VALUES (?1, ?2, 0, ?3, ?3, 1)", params![&c[..], sealed, T0 as i64])
        .unwrap();
    make_from_state(&mut p, sync_kind::MAILBOX_DUTY, &c, T0 + DAY + 4);
    // the three ops left and never arrived
    p.e.store.conn().execute("DELETE FROM sync_pending", []).unwrap();
    let oe = own_e(&p);
    assert_ne!(syncstore::digest(&p.e.store, &p.hk, &own).unwrap(), syncstore::digest(&p.n_store, &p.hk, &own).unwrap());
    let (mut me, mut mn) = (RepairMemory::default(), RepairMemory::default());
    assert!(me.start_digest(p.n.device.device_id, T0 + 2 * DAY));
    let d = syncstore::digest_op(&p.e.store, &p.hk, &oe).unwrap().unwrap();
    exchange(&mut p, vec![(true, d.encode().unwrap().to_vec())], &mut me, &mut mn, T0 + 2 * DAY);
    same_digests(&p);
    assert_eq!(&account::own_aks_full(&p.n_store, &p.n).unwrap().encode().unwrap()[..], &account::own_aks_full(&p.e.store, &p.e.account).unwrap().encode().unwrap()[..]);
    assert_eq!(account::current_mailboxes(&p.n_store).unwrap(), account::current_mailboxes(&p.e.store).unwrap());
    assert_eq!(stored(&p.n_store, sync_kind::MAILBOX_DUTY, &c), stored(&p.e.store, sync_kind::MAILBOX_DUTY, &c));
}

// ------------------------------------------------- Q-6d-3, Q-6d-4 and the clock (orch, issue #1)

/// N's `sync_lww` rows, in order.
fn lww_rows(store: &Store) -> Vec<(u8, Vec<u8>, i64, Vec<u8>)> {
    let mut st = store.conn().prepare("SELECT kind, key, counter, device_id FROM sync_lww ORDER BY kind, key").unwrap();
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().collect::<Result<_, _>>().unwrap()
}

fn n_clock(p: &Pair) -> u64 {
    syncstore::clock(p.n_store.conn()).unwrap().counter()
}

/// A set one step above N's, as a revoked device or E may have made it.
fn higher_set(p: &Pair, up: u64, seed: u64) -> hp_wire::OwnAddressKeySet {
    let cur = account::own_aks(&p.n_store, &p.n).unwrap();
    hp_identity::aks::generate(cur.aks_version + up, cur.manifest_version, cur.effective_epoch, true, 0, &mut TestRng::seeded(seed))
}

/// Q-6d-3: an `AksUpdate` whose maker the current own manifest lists as revoked is refused, also
/// when no kind 7 row is stored, and the clock still moves (orch, 7800012353).
#[test]
fn a_revoked_makers_aks_update_is_refused_with_or_without_a_stored_row() {
    let mut p = linked("ss-aks-revoked", 1200);
    let oe = own_e(&p);
    let r_dev = [0xD0; 16];
    let mut on = own_n(&p);
    on.revoked.push(r_dev);
    let own = on.account;
    let set_before = account::own_aks_full(&p.n_store, &p.n).unwrap().encode().unwrap();
    assert!(lww_rows(&p.n_store).iter().all(|r| r.0 != sync_kind::AKS_UPDATE), "no kind 7 row yet");
    let rows = lww_rows(&p.n_store);
    let op = SyncOp { id: OpId { counter: 10, device_id: r_dev }, body: SyncBody::AksUpdate(higher_set(&p, 9, 1201)) };
    let a = syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &op_bytes(&op), None, T0 + DAY, &mut rng()).unwrap();
    assert!(a.effects.is_empty() && a.send.is_empty());
    assert_eq!(lww_rows(&p.n_store), rows, "refused: no kind 7 row");
    assert_eq!(&account::own_aks_full(&p.n_store, &p.n).unwrap().encode().unwrap()[..], &set_before[..], "the own set is unchanged");
    assert_eq!(n_clock(&p), 10, "the clock moved");
    // a current device's set is then taken
    let op = SyncOp { id: OpId { counter: 11, device_id: oe.device }, body: SyncBody::AksUpdate(higher_set(&p, 3, 1202)) };
    syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &op_bytes(&op), None, T0 + DAY, &mut rng()).unwrap();
    assert_eq!(syncstore::rebuild(&p.n_store, sync_kind::AKS_UPDATE, &own).unwrap().unwrap().id, op.id);
    // and the revoked maker's higher pair does not replace it
    let set_now = account::own_aks_full(&p.n_store, &p.n).unwrap().encode().unwrap();
    let rows = lww_rows(&p.n_store);
    let late = SyncOp { id: OpId { counter: 20, device_id: r_dev }, body: SyncBody::AksUpdate(higher_set(&p, 9, 1203)) };
    syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &op_bytes(&late), None, T0 + DAY, &mut rng()).unwrap();
    assert_eq!(lww_rows(&p.n_store), rows);
    assert_eq!(&account::own_aks_full(&p.n_store, &p.n).unwrap().encode().unwrap()[..], &set_now[..]);
    assert_eq!(n_clock(&p), 20, "the clock moved");
}

/// Orch's rule (7800012353): the counter check of §4.2 runs before any kind's own rule, so every
/// op dropped after it still moves the clock: a malformed body, a kind whose body is not built,
/// an op naming the own account, one whose contact is missing, one a newer removal guards, one
/// that loses by last writer wins. No table but the clock changes.
#[test]
fn every_op_dropped_after_the_counter_check_moves_the_clock() {
    let mut p = linked("ss-drop-clock", 1210);
    let (oe, on) = (own_e(&p), own_n(&p));
    let y = [0x6; 32];
    // rows stored without the clock seeing their counters (as after a link transfer)
    p.n_store.conn().execute("INSERT INTO sync_lww (kind, key, counter, device_id, tombstone_until_ms) VALUES (4, ?1, 500, ?2, ?3)", params![&y[..], &oe.device[..], (T0 + 90 * DAY) as i64]).unwrap();
    p.n_store.conn().execute("INSERT INTO sync_lww (kind, key, counter, device_id) VALUES (18, ?1, 900, ?2)", params![&on.device[..], &oe.device[..]]).unwrap();
    let mut bad_aks = higher_set(&p, 1, 1211);
    bad_aks.beacon_seed = hp_wire::SecretKey32::from_bytes([0x33; 32]);
    let cases: Vec<(&str, SyncBody)> = vec![
        ("an AksUpdate whose beacon_pub is not its beacon_seed's", SyncBody::AksUpdate(bad_aks)),
        // kind 14 was this case until opkinds built it; kind 19 is still not built
        ("a kind whose body is not built", SyncBody::BackupPosted { week: 3, posted_ms: T0 }),
        ("an op naming the own account", SyncBody::ContactRemoved { account_id: on.account }),
        ("an op whose contact is missing", SyncBody::ContactUpdate { account_id: X, nickname: UserText(b"x".to_vec()), verified: false }),
        ("an op a newer removal guards", SyncBody::ContactUpdate { account_id: y, nickname: UserText(b"y".to_vec()), verified: false }),
        ("an op that loses by last writer wins", SyncBody::DeviceLabel { device_id: on.device, label: UserText(b"older".to_vec()) }),
    ];
    let set_before = account::own_aks_full(&p.n_store, &p.n).unwrap().encode().unwrap();
    let rows = lww_rows(&p.n_store);
    for (i, (what, body)) in cases.into_iter().enumerate() {
        let c = 10 * (i as u64 + 1);
        let op = SyncOp { id: OpId { counter: c, device_id: oe.device }, body };
        let a = syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &op_bytes(&op), None, T0 + DAY, &mut rng()).unwrap();
        assert!(a.effects.is_empty() && a.send.is_empty(), "{what}");
        assert_eq!(lww_rows(&p.n_store), rows, "{what}: no row changed");
        assert_eq!(n_clock(&p), c, "{what}: the clock moved");
    }
    assert_eq!(&account::own_aks_full(&p.n_store, &p.n).unwrap().encode().unwrap()[..], &set_before[..]);
    assert!(nickname(&p.n_store, &B).is_none() || nickname(&p.n_store, &B) == nickname(&p.e.store, &B));
}

/// Q-6d-4 (orch, issue #1): a set that loses the tie at its own pair and is replaced has its
/// mailbox keys held as after a rotation: listened on until `AKS_OLD_LISTEN` ends, then recognised
/// for `MAILBOX_HOLD_EPOCHS` more. The set itself goes (one own set per version).
#[test]
fn a_set_that_loses_the_tie_has_its_mailbox_keys_held_as_after_a_rotation() {
    use hp_identity::aks::{hold_until, listen_until, tag_epoch};
    let mut p = linked("ss-aks-tie-held", 1220);
    let (oe, on) = (own_e(&p), own_n(&p));
    let cur = account::own_aks(&p.n_store, &p.n).unwrap();
    let mut r = TestRng::seeded(1221);
    let pair = (cur.manifest_version, cur.aks_version + 100);
    let mk = |r: &mut TestRng| hp_identity::aks::generate(pair.1, pair.0, cur.effective_epoch, true, 2, r);
    let h = |s: &hp_wire::OwnAddressKeySet| hp_crypto::hash(&s.set.encode().unwrap());
    let (s1, s2) = (mk(&mut r), mk(&mut r));
    let ((lose, lose_dev), (win, win_dev)) = if h(&s1) < h(&s2) { ((s2, on.device), (s1, oe.device)) } else { ((s1, oe.device), (s2, on.device)) };
    let lose_keys: Vec<[u8; 32]> = lose.set.mbox_keys.iter().map(|k| *k.expose_secret()).collect();
    let now = T0 + DAY;
    for (c, d, s) in [(10, lose_dev, &lose), (11, win_dev, &win)] {
        let op = SyncOp { id: OpId { counter: c, device_id: d }, body: SyncBody::AksUpdate(hp_wire::OwnAddressKeySet::decode(&s.encode().unwrap()).unwrap()) };
        syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &op_bytes(&op), None, now, &mut rng()).unwrap();
    }
    assert_eq!(h(&account::own_aks_full(&p.n_store, &p.n).unwrap()), h(&win), "the lower hash stands");
    let held = |e: u64| {
        let k = account::held_mailbox_keys(&p.n_store, e).unwrap();
        let has = |v: &[hp_wire::SecretKey32]| lose_keys.iter().all(|x| v.iter().any(|k| k.expose_secret() == x));
        (has(&k.listen), has(&k.recognise))
    };
    let e = tag_epoch(now);
    assert_eq!(held(e), (true, true), "listened on at once");
    assert_eq!(held(listen_until(e)), (true, true), "until AKS_OLD_LISTEN ends");
    assert_eq!(held(listen_until(e) + 1), (false, true), "then recognised only");
    assert_eq!(held(hold_until(listen_until(e))), (false, true));
    assert_eq!(held(hold_until(listen_until(e)) + 1), (false, false), "until MAILBOX_HOLD_EPOCHS after");
}

// ------------------------------------------------------- kinds 1 and 2: contacts (opkinds)

/// Contact D made complete in `store`: its manifest, its prekey record and its address key set,
/// as the identity messages of a join bring them.
fn full_contact(store: &mut Store, d: &Node, now: u64, seed: u64) {
    let (_, m) = account::load_manifest(&d.store, &d.account.account_id).unwrap().unwrap();
    account::accept_manifest(store, &m, Some(&d.account.account_id), now).unwrap();
    let rec = account::own_prekey_record(&d.store).unwrap();
    account::accept_prekey(store, &d.account.account_id, &rec, now).unwrap();
    let set = account::own_aks(&d.store, &d.account).unwrap();
    account::add_contact(store, &d.account.account_id, "Dee", &set, now, &mut TestRng::seeded(seed)).unwrap();
}

/// A contact as the tests compare it: nickname, verified, and short hashes of its manifest, its
/// current set and its prekey records.
type ContactView = (Option<String>, bool, [u8; 4], [u8; 4], Vec<[u8; 4]>);

fn contact_view(store: &Store, acc: &[u8; 32]) -> Option<ContactView> {
    let h = |b: &[u8]| -> [u8; 4] { hp_crypto::hash(b)[..4].try_into().unwrap() };
    let row: Option<(Option<String>, i64)> = store.conn().query_row("SELECT nickname, verified FROM contact WHERE account_id = ?1", [&acc[..]], |r| Ok((r.get(0)?, r.get(1)?))).optional().unwrap();
    let (nick, verified) = row?;
    let (_, m) = account::load_manifest(store, acc).unwrap()?;
    let set = account::current_aks(store, acc).unwrap()?.encode().unwrap();
    let mut st = store.conn().prepare("SELECT record FROM prekey WHERE account_id = ?1 ORDER BY device_id").unwrap();
    let recs: Vec<Vec<u8>> = st.query_map([&acc[..]], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
    Some((nick, verified != 0, h(&m), h(&set), recs.iter().map(|r| h(r)).collect()))
}

/// One round of the repair from E: its digest to N, and what follows, until both are quiet.
fn round(p: &mut Pair, now: u64) {
    let oe = own_e(p);
    let (mut me, mut mn) = (RepairMemory::default(), RepairMemory::default());
    assert!(me.start_digest(p.n.device.device_id, now));
    let d = syncstore::digest_op(&p.e.store, &p.hk, &oe).unwrap().unwrap();
    exchange(p, vec![(true, d.encode().unwrap().to_vec())], &mut me, &mut mn, now);
}

#[test]
fn a_contact_added_renamed_and_removed_on_e_shows_on_n() {
    let mut p = linked("ss-c-ops", 1200);
    let d = Node::new("ss-c-ops-d", 1205);
    let did = d.account.account_id;
    full_contact(&mut p.e.store, &d, T0 + 10, 1);
    let w = syncstore::waiting(&p.e.store, &p.n.device.device_id).unwrap();
    assert_eq!(w.iter().map(|x| x.kind).collect::<Vec<_>>(), vec![sync_kind::CONTACT_ADDED, sync_kind::CONTACT_PREKEY], "the contact, then its record");
    let eff = drain(&mut p, T0 + 20);
    assert!(eff.contains(&syncstore::Effect::ContactAdded(did)));
    assert_eq!(account::contact_state(&p.n_store, &did).unwrap(), Some(false), "a final contact on N");
    assert_eq!(contact_view(&p.n_store, &did), contact_view(&p.e.store, &did));
    same_digests(&p);
    // rename and verify: one op, in the change's own transaction
    syncstore::update_contact_with_op(&mut p.e.store, &p.e.account, &did, Some("Dd"), true, T0 + 30, &mut rng()).unwrap();
    assert_eq!(nickname(&p.e.store, &did).as_deref(), Some("Dd"));
    drain(&mut p, T0 + 40);
    assert_eq!(contact_view(&p.n_store, &did), contact_view(&p.e.store, &did));
    assert_eq!(nickname(&p.n_store, &did).as_deref(), Some("Dd"));
    same_digests(&p);
    // remove
    syncstore::remove_contact_with_op(&mut p.e.store, &p.e.account, &did, T0 + 50, &mut rng()).unwrap();
    assert_eq!(account::contact_state(&p.e.store, &did).unwrap(), None);
    let eff = drain(&mut p, T0 + 60);
    assert!(eff.contains(&syncstore::Effect::ContactRemoved(did)));
    assert_eq!(account::contact_state(&p.n_store, &did).unwrap(), None);
    assert_eq!(contact_view(&p.n_store, &did), None);
    let recs: i64 = p.n_store.conn().query_row("SELECT count(*) FROM prekey WHERE account_id = ?1", [&did[..]], |r| r.get(0)).unwrap();
    assert_eq!(recs, 0);
    same_digests(&p);
}

#[test]
fn a_lost_contact_and_its_removal_are_repaired_by_a_round() {
    let mut p = linked("ss-c-rep", 1210);
    let d = Node::new("ss-c-rep-d", 1215);
    let did = d.account.account_id;
    full_contact(&mut p.e.store, &d, T0 + 10, 1);
    syncstore::update_contact_with_op(&mut p.e.store, &p.e.account, &did, Some("Dd"), false, T0 + 20, &mut rng()).unwrap();
    // lost: they left, and never arrived
    p.e.store.conn().execute("DELETE FROM sync_pending", []).unwrap();
    round(&mut p, T0 + DAY);
    same_digests(&p);
    assert_eq!(contact_view(&p.n_store, &did), contact_view(&p.e.store, &did));
    assert_eq!(nickname(&p.n_store, &did).as_deref(), Some("Dd"));
    syncstore::remove_contact_with_op(&mut p.e.store, &p.e.account, &did, T0 + DAY + 10, &mut rng()).unwrap();
    p.e.store.conn().execute("DELETE FROM sync_pending", []).unwrap();
    round(&mut p, T0 + 3 * DAY);
    same_digests(&p);
    assert_eq!(account::contact_state(&p.n_store, &did).unwrap(), None);
}

#[test]
fn a_contact_added_before_a_link_reaches_the_new_device_with_its_ops() {
    let d = Node::new("ss-c-link-d", 1225);
    let did = d.account.account_id;
    let p = linked_prep("ss-c-link", 1220, |e| {
        full_contact(&mut e.store, &d, T0 + 10, 1);
        syncstore::update_contact_with_op(&mut e.store, &e.account, &did, Some("Dd"), true, T0 + 20, &mut rng()).unwrap();
    });
    assert_eq!(contact_view(&p.n_store, &did), contact_view(&p.e.store, &did));
    same_digests(&p);
    // N holds the ops too, and can send them on as E would
    for (kind, key) in [(sync_kind::CONTACT_ADDED, did.to_vec()), (sync_kind::CONTACT_UPDATE, did.to_vec())] {
        assert!(stored(&p.e.store, kind, &key).is_some(), "E rebuilds kind {kind}");
        assert_eq!(stored(&p.n_store, kind, &key), stored(&p.e.store, kind, &key), "kind {kind}");
    }
    let mut key = did.to_vec();
    key.extend_from_slice(&d.account.device.device_id);
    assert_eq!(stored(&p.n_store, sync_kind::CONTACT_PREKEY, &key), stored(&p.e.store, sync_kind::CONTACT_PREKEY, &key));
}

#[test]
fn a_contact_added_op_that_names_another_accounts_manifest_or_the_own_account_is_dropped() {
    let mut p = linked("ss-c-bad", 1230);
    let d = Node::new("ss-c-bad-d", 1235);
    let did = d.account.account_id;
    full_contact(&mut p.e.store, &d, T0 + 10, 1);
    let good = syncstore::rebuild(&p.e.store, sync_kind::CONTACT_ADDED, &did).unwrap().unwrap();
    let SyncBody::ContactAdded(mut c) = good.body else { panic!() };
    let (oe, on) = (own_e(&p), own_n(&p));
    // the own manifest under D's row
    let (own_m, _) = account::load_manifest(&p.e.store, &oe.account).unwrap().unwrap();
    c.manifest = own_m;
    let op = SyncOp { id: OpId { counter: 50, device_id: oe.device }, body: SyncBody::ContactAdded(c) };
    let a = syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &op_bytes(&op), None, T0 + 20, &mut rng()).unwrap();
    assert!(a.effects.is_empty());
    assert_eq!(account::contact_state(&p.n_store, &did).unwrap(), None);
    assert!(lww_rows(&p.n_store).iter().all(|r| r.0 != sync_kind::CONTACT_ADDED || r.1 != did), "no row");
    // a ContactPrekey before its contact: dropped with no row (what an op needs)
    let mut key = did.to_vec();
    key.extend_from_slice(&d.account.device.device_id);
    let pk = syncstore::rebuild(&p.e.store, sync_kind::CONTACT_PREKEY, &key).unwrap().unwrap();
    syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &op_bytes(&pk), None, T0 + 30, &mut rng()).unwrap();
    let recs: i64 = p.n_store.conn().query_row("SELECT count(*) FROM prekey WHERE account_id = ?1", [&did[..]], |r| r.get(0)).unwrap();
    assert_eq!(recs, 0);
    assert!(lww_rows(&p.n_store).iter().all(|r| r.0 != sync_kind::CONTACT_PREKEY));
}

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
    let a = p.n_store.transaction(|tx, sealer| Ok(syncstore::apply_op(tx, sealer, &mut rng(), hk, &own, &mut RepairMemory::default(), Some(ed), &op, T0 + DAY).unwrap())).unwrap();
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
    p.n_store.transaction(|tx, sealer| Ok(syncstore::apply_op(tx, sealer, &mut rng(), hk, &own, &mut RepairMemory::default(), Some(ed), &op, T0 + DAY).unwrap())).unwrap();
    let n: i64 = p.n_store.conn().query_row("SELECT count(*) FROM contact WHERE account_id = ?1", [&B[..]], |r| r.get(0)).unwrap();
    assert_eq!(n, 0);
}

// ---------------------------------------------- kinds 8 to 12: invites and requests (opkinds)

/// An invite as the tests compare it: kind, state, label, expiry, and its prekeys (id, created,
/// superseded, delete after, a short hash of the public key, made from the seed).
type InviteView = (i64, i64, Option<String>, i64, Vec<(i64, i64, Option<i64>, Option<i64>, [u8; 4])>);

fn invite_view(store: &Store, tag: &[u8; 8]) -> Option<InviteView> {
    let h = |b: &[u8]| -> [u8; 4] { hp_crypto::hash(b)[..4].try_into().unwrap() };
    let row: Option<(i64, i64, i64, Option<String>, i64)> = store
        .conn()
        .query_row("SELECT invite_id, kind, state, label, expiry_min FROM invite WHERE invite_tag = ?1", [&tag[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
        .optional()
        .unwrap();
    let (id, kind, state, label, expiry) = row?;
    let mut st = store.conn().prepare("SELECT prekey_id, created_s, superseded_ms, delete_after_ms, pub FROM invite_prekey WHERE invite_id = ?1 ORDER BY prekey_id").unwrap();
    let pks = st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, h(&r.get::<_, Vec<u8>>(4)?)))).unwrap().map(|r| r.unwrap()).collect();
    Some((kind, state, label, expiry, pks))
}

fn tag_of(store: &Store, invite_id: i64) -> [u8; 8] {
    let t: Vec<u8> = store.conn().query_row("SELECT invite_tag FROM invite WHERE invite_id = ?1", [invite_id], |r| r.get(0)).unwrap();
    t.try_into().unwrap()
}

fn kinds_waiting(p: &Pair) -> Vec<u8> {
    syncstore::waiting(&p.e.store, &p.n.device.device_id).unwrap().iter().map(|x| x.kind).collect()
}

fn open_tags(store: &Store) -> Vec<[u8; 8]> {
    account::open_invites(store).unwrap().iter().map(|i| i.1).collect()
}

#[test]
fn a_reusable_invite_created_rotated_and_revoked_on_e_shows_on_n() {
    use hp_wire::InviteKind;
    let mut p = linked("ss-i-ops", 1300);
    let opts = account::InviteOptions { label: Some("park"), ..Default::default() };
    let (iid, _) = account::create_invite(&mut p.e.store, &p.e.account, InviteKind::Reusable, opts, T0 + 10, &mut rng()).unwrap();
    let tag = tag_of(&p.e.store, iid);
    assert_eq!(kinds_waiting(&p), vec![sync_kind::INVITE_CREATED, sync_kind::INVITE_PREKEY], "the invite, then its prekey");
    let eff = drain(&mut p, T0 + 20);
    assert!(eff.contains(&syncstore::Effect::InviteChanged(tag)));
    assert!(invite_view(&p.e.store, &tag).is_some());
    assert_eq!(invite_view(&p.n_store, &tag), invite_view(&p.e.store, &tag));
    assert_eq!(stored(&p.n_store, sync_kind::INVITE_CREATED, &tag), stored(&p.e.store, sync_kind::INVITE_CREATED, &tag), "the same seed and maker");
    same_digests(&p);
    // N answers a reusable link: listened on, and its bundle made with N's account
    assert!(open_tags(&p.n_store).contains(&tag));
    assert!(account::reseal_invite(&mut p.n_store, &p.n, &tag, &mut rng()).unwrap());
    assert!(!account::invite_bundle_sealed(&p.n_store, account::open_invites(&p.n_store).unwrap().iter().find(|i| i.1 == tag).unwrap().0).unwrap().is_empty());
    // the prekey's rotation: the new prekey and the superseded one
    let later = T0 + hp_wire::consts::REUSABLE_PREKEY_ROTATION.as_millis() as u64 + 1000;
    assert!(account::invite_tick(&mut p.e.store, &p.e.account, later, &mut rng()).unwrap());
    assert_eq!(kinds_waiting(&p), vec![sync_kind::INVITE_PREKEY, sync_kind::INVITE_PREKEY]);
    drain(&mut p, later + 10);
    assert_eq!(invite_view(&p.n_store, &tag), invite_view(&p.e.store, &tag));
    assert_eq!(invite_view(&p.n_store, &tag).unwrap().4.len(), 2, "the old one in its grace");
    same_digests(&p);
    // its grace ends on both: the prekey and its op's row go at the time the op carries, with
    // nothing sent for them (E, the maker, also rotates again then: that goes as ops)
    let grace = later + hp_wire::consts::REUSABLE_PREKEY_GRACE.as_millis() as u64 + 1000;
    account::invite_tick(&mut p.e.store, &p.e.account, grace, &mut rng()).unwrap();
    account::invite_tick(&mut p.n_store, &p.n, grace, &mut rng()).unwrap();
    let mut first = tag.to_vec();
    first.extend_from_slice(&1u32.to_be_bytes());
    for s in [&p.e.store, &p.n_store] {
        assert!(lww_rows(s).iter().all(|r| !(r.0 == sync_kind::INVITE_PREKEY && r.1 == first)), "the first prekey's row is gone");
        assert!(invite_view(s, &tag).unwrap().4.iter().all(|k| k.0 != 1), "and the prekey");
    }
    assert!(syncstore::waiting(&p.e.store, &p.n.device.device_id).unwrap().iter().all(|x| x.key != first));
    drain(&mut p, grace + 5);
    assert_eq!(invite_view(&p.n_store, &tag), invite_view(&p.e.store, &tag));
    same_digests(&p);
    // revoke
    account::revoke_invite(&mut p.e.store, iid, grace + 10).unwrap();
    assert_eq!(kinds_waiting(&p), vec![sync_kind::INVITE_REVOKED]);
    let eff = drain(&mut p, grace + 20);
    assert!(eff.contains(&syncstore::Effect::InviteRevoked(tag)));
    let v = invite_view(&p.n_store, &tag).unwrap();
    assert_eq!((v.1, v.4.len()), (4, 0), "revoked, its prekeys gone");
    assert!(!open_tags(&p.n_store).contains(&tag));
    same_digests(&p);
}

#[test]
fn a_single_use_invite_reaches_n_without_its_prekey_and_its_use_follows() {
    use hp_wire::InviteKind;
    let mut p = linked("ss-i-su", 1310);
    let (iid, link) = account::create_invite(&mut p.e.store, &p.e.account, InviteKind::SingleUse, Default::default(), T0 + 10, &mut rng()).unwrap();
    let bundle = account::invite_bundle_sealed(&p.e.store, iid).unwrap();
    let tag = tag_of(&p.e.store, iid);
    assert_eq!(kinds_waiting(&p), vec![sync_kind::INVITE_CREATED], "a single-use prekey seed never leaves");
    drain(&mut p, T0 + 20);
    let v = invite_view(&p.n_store, &tag).unwrap();
    assert_eq!((v.0, v.1, v.4.len()), (1, 1, 0));
    assert!(!open_tags(&p.n_store).contains(&tag), "answered only by its maker");
    let maker: Option<Vec<u8>> = p.n_store.conn().query_row("SELECT creator_device_id FROM invite WHERE invite_tag = ?1", [&tag[..]], |r| r.get(0)).unwrap();
    assert_eq!(maker.as_deref(), Some(&p.e.account.device.device_id[..]));
    same_digests(&p);
    // a prekey op for it is dropped on N, with no row
    let pk = SyncBody::InvitePrekey { invite_tag: tag, prekey_id: 1, created_s: T0 / 1000, seed: hp_wire::SecretKey32::from_bytes([7; 32]), superseded_ms: None, delete_after_ms: None };
    let (oe, on) = (own_e(&p), own_n(&p));
    let op = SyncOp { id: OpId { counter: 90, device_id: oe.device }, body: pk };
    syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &op_bytes(&op), None, T0 + 30, &mut rng()).unwrap();
    assert_eq!(invite_view(&p.n_store, &tag).unwrap().4.len(), 0);
    assert!(lww_rows(&p.n_store).iter().all(|r| r.0 != sync_kind::INVITE_PREKEY));
    // used on E: the change reaches N
    let r = Node::new("ss-i-su-r", 1315);
    let q = make_request(&link, &bundle, &Req::from_node(&r, "R"), &mut TestRng::seeded(1316));
    let (out, _) = account::process_request(&mut p.e.store, &p.e.account, &q, &mut StubOpener { opened: 0 }, T0 + 40, &mut rng()).unwrap();
    assert!(matches!(out, account::RequestOutcome::AcceptedProvisional { .. }), "{out:?}");
    assert_eq!(kinds_waiting(&p), vec![sync_kind::INVITE_CHANGED]);
    drain(&mut p, T0 + 50);
    assert_eq!(invite_view(&p.n_store, &tag).unwrap().1, 2, "used");
    same_digests(&p);
}

#[test]
fn a_request_answered_on_e_leaves_ns_lanes_and_is_not_stored_again() {
    use hp_wire::InviteKind;
    let mut p = linked("ss-i-req", 1320);
    let (iid, link) = account::create_invite(&mut p.e.store, &p.e.account, InviteKind::Reusable, Default::default(), T0 + 10, &mut rng()).unwrap();
    let bundle = account::invite_bundle_sealed(&p.e.store, iid).unwrap();
    drain(&mut p, T0 + 20);
    let n_iid = account::open_invites(&p.n_store).unwrap()[0].0;
    // one request, heard by both devices (it goes to the invite tag)
    let r = Node::new("ss-i-req-r", 1325);
    let q = make_request(&link, &bundle, &Req::from_node(&r, "R"), &mut TestRng::seeded(1326));
    let stored_on = |store: &mut Store, acc: &Account| match account::process_request(store, acc, &q, &mut StubOpener { opened: 0 }, T0 + 30, &mut rng()).unwrap().0 {
        account::RequestOutcome::Stored { request_id, .. } => Some(request_id),
        _ => None,
    };
    let rid = stored_on(&mut p.e.store, &p.e.account).expect("stored on E");
    assert_eq!(stored_on(&mut p.n_store, &p.n), Some(rid), "and on N");
    let count = |s: &Store| -> i64 { s.conn().query_row("SELECT count(*) FROM request WHERE request_id = ?1", [&rid[..]], |r| r.get(0)).unwrap() };
    let _ = n_iid;
    account::decline_request(&mut p.e.store, &rid, T0 + 40).unwrap();
    assert_eq!(kinds_waiting(&p), vec![sync_kind::REQUEST_DONE]);
    let eff = drain(&mut p, T0 + 50);
    assert!(eff.contains(&syncstore::Effect::RequestDone(rid)));
    assert_eq!(count(&p.n_store), 0, "gone from N's lanes");
    // the requester sends it again: N does not store it again
    assert_eq!(stored_on(&mut p.n_store, &p.n), None);
    assert_eq!(count(&p.n_store), 0);
}

#[test]
fn a_lost_invite_and_its_revocation_are_repaired_by_a_round_and_an_older_revocation_keeps_a_newer_invite() {
    use hp_wire::InviteKind;
    let mut p = linked("ss-i-rep", 1330);
    let (iid, _) = account::create_invite(&mut p.e.store, &p.e.account, InviteKind::Reusable, Default::default(), T0 + 10, &mut rng()).unwrap();
    let tag = tag_of(&p.e.store, iid);
    p.e.store.conn().execute("DELETE FROM sync_pending", []).unwrap();
    round(&mut p, T0 + DAY);
    same_digests(&p);
    assert_eq!(invite_view(&p.n_store, &tag), invite_view(&p.e.store, &tag));
    // an InviteRevoked older than the stored InviteCreated: kept as a row, no effect (as si_r1)
    let (oe, on) = (own_e(&p), own_n(&p));
    let old = SyncOp { id: OpId { counter: 1, device_id: oe.device }, body: SyncBody::InviteRevoked { invite_tag: tag } };
    syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &op_bytes(&old), None, T0 + DAY + 10, &mut rng()).unwrap();
    assert_eq!(invite_view(&p.n_store, &tag).unwrap().1, 1, "still open");
    assert!(open_tags(&p.n_store).contains(&tag));
    // revoked on E, lost, repaired
    account::revoke_invite(&mut p.e.store, iid, T0 + 2 * DAY).unwrap();
    p.e.store.conn().execute("DELETE FROM sync_pending", []).unwrap();
    round(&mut p, T0 + 3 * DAY);
    same_digests(&p);
    assert_eq!(invite_view(&p.n_store, &tag).unwrap().1, 4);
}

#[test]
fn an_invite_made_before_a_link_reaches_the_new_device_with_its_ops() {
    use hp_wire::InviteKind;
    let mut iid = 0;
    let p = linked_prep("ss-i-link", 1340, |e| {
        iid = account::create_invite(&mut e.store, &e.account, InviteKind::Reusable, Default::default(), T0 + 10, &mut rng()).unwrap().0;
    });
    let tag = tag_of(&p.e.store, iid);
    assert_eq!(invite_view(&p.n_store, &tag), invite_view(&p.e.store, &tag));
    same_digests(&p);
    assert!(stored(&p.e.store, sync_kind::INVITE_CREATED, &tag).is_some());
    assert_eq!(stored(&p.n_store, sync_kind::INVITE_CREATED, &tag), stored(&p.e.store, sync_kind::INVITE_CREATED, &tag));
    let mut key = tag.to_vec();
    key.extend_from_slice(&1u32.to_be_bytes());
    assert!(stored(&p.e.store, sync_kind::INVITE_PREKEY, &key).is_some());
    assert_eq!(stored(&p.n_store, sync_kind::INVITE_PREKEY, &key), stored(&p.e.store, sync_kind::INVITE_PREKEY, &key));
}

// -------------------------------------------------- kinds 13 and 14: settings (opkinds)

/// The settings as the tests compare them: the `settings` rows hp-node reads, the account's name
/// and each one-to-one conversation's timer.
type SettingsView = (Vec<(String, Vec<u8>)>, String, Vec<(Vec<u8>, Option<i64>)>);

fn settings_view(store: &Store) -> SettingsView {
    let mut st = store.conn().prepare("SELECT key, value FROM settings WHERE key IN ('read_receipts', 'link_previews', 'disappear_default') ORDER BY key").unwrap();
    let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect();
    let name: String = store.conn().query_row("SELECT display_name FROM account WHERE id = 1", [], |r| r.get(0)).unwrap();
    let mut st = store.conn().prepare("SELECT conv_id, disappearing_s FROM conversation WHERE kind = 1 ORDER BY conv_id").unwrap();
    let convs = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect();
    (rows, name, convs)
}

fn set_all(store: &mut Store, now: u64) {
    use hp_wire::devrecord::Setting;
    for s in [Setting::ReadReceipts(false), Setting::LinkPreviews(true), Setting::DisappearDefault(86_400), Setting::DisplayName(UserText(b"Eve two".to_vec()))] {
        syncstore::set_setting_with_op(store, s, now).unwrap();
    }
}

const CONV_B: [u8; 16] = [0xCB; 16];

#[test]
fn settings_and_a_conversation_timer_changed_on_e_show_on_n() {
    let mut p = linked("ss-s-ops", 1400);
    set_all(&mut p.e.store, T0 + 10);
    assert_eq!(settings_view(&p.e.store).1, "Eve two");
    assert_eq!(kinds_waiting(&p), vec![sync_kind::SETTING; 4]);
    let eff = drain(&mut p, T0 + 20);
    assert!(eff.contains(&syncstore::Effect::SettingChanged));
    assert_eq!(settings_view(&p.n_store), settings_view(&p.e.store));
    same_digests(&p);
    syncstore::set_disappearing_with_op(&mut p.e.store, &CONV_B, &B, 3600, T0 + 30).unwrap();
    assert_eq!(kinds_waiting(&p), vec![sync_kind::CONVERSATION_SETTING]);
    let eff = drain(&mut p, T0 + 40);
    assert!(eff.contains(&syncstore::Effect::ConversationChanged(CONV_B)));
    assert_eq!(settings_view(&p.n_store).2, vec![(CONV_B.to_vec(), Some(3600))]);
    // off again
    syncstore::set_disappearing_with_op(&mut p.e.store, &CONV_B, &B, 0, T0 + 50).unwrap();
    drain(&mut p, T0 + 60);
    assert_eq!(settings_view(&p.n_store), settings_view(&p.e.store));
    assert_eq!(settings_view(&p.n_store).2, vec![(CONV_B.to_vec(), None)]);
    same_digests(&p);
    // a timer for the own account is refused
    let own = p.e.account.account_id;
    assert!(syncstore::set_disappearing_with_op(&mut p.e.store, &[0xEE; 16], &own, 3600, T0 + 70).is_err());
}

/// M5a §4.1: the messages of a conversation decide its timer. The contact turned it off after E had
/// set it, and that message came to N before E's op, which is older: the timer stays off.
#[test]
fn a_timer_op_does_not_undo_a_message_that_sets_the_timer() {
    for came in [false, true] {
        let mut p = linked(&format!("ss-s-late-{came}"), 1405);
        syncstore::set_disappearing_with_op(&mut p.e.store, &CONV_B, &B, 3600, T0 + 30).unwrap();
        p.n_store.conn().execute("INSERT INTO conversation (conv_id, kind, peer_account_id) VALUES (?1, 1, ?2)", params![&CONV_B[..], &B[..]]).unwrap();
        if came {
            let msg = "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state) VALUES (?1, zeroblob(8), ?2, zeroblob(16), ?3, ?3, 8, zeroblob(4), 0)";
            p.n_store.conn().execute(msg, params![&CONV_B[..], &B[..], T0 as i64 + 40]).unwrap();
        }
        let eff = drain(&mut p, T0 + 50);
        assert_eq!(eff.contains(&syncstore::Effect::ConversationChanged(CONV_B)), !came);
        assert_eq!(settings_view(&p.n_store).2, vec![(CONV_B.to_vec(), (!came).then_some(3600))]);
        same_digests(&p);
    }
}

#[test]
fn lost_settings_are_repaired_by_a_round_and_reach_a_new_device_by_the_link() {
    let mut p = linked("ss-s-rep", 1410);
    set_all(&mut p.e.store, T0 + 10);
    syncstore::set_disappearing_with_op(&mut p.e.store, &CONV_B, &B, 7200, T0 + 20).unwrap();
    p.e.store.conn().execute("DELETE FROM sync_pending", []).unwrap();
    round(&mut p, T0 + DAY);
    same_digests(&p);
    assert_eq!(settings_view(&p.n_store), settings_view(&p.e.store));
    let q = linked_prep("ss-s-link", 1420, |e| {
        set_all(&mut e.store, T0 + 10);
        // the node's account in memory follows its name (hp-node does this with the op)
        e.account.display_name = "Eve two".to_string();
        syncstore::set_disappearing_with_op(&mut e.store, &CONV_B, &B, 7200, T0 + 20).unwrap();
    });
    assert_eq!(settings_view(&q.n_store), settings_view(&q.e.store));
    same_digests(&q);
    for key in [&[1u8][..], &[2], &[3], &[4]] {
        assert!(stored(&q.e.store, sync_kind::SETTING, key).is_some());
        assert_eq!(stored(&q.n_store, sync_kind::SETTING, key), stored(&q.e.store, sync_kind::SETTING, key));
    }
    assert_eq!(stored(&q.n_store, sync_kind::CONVERSATION_SETTING, &CONV_B), stored(&q.e.store, sync_kind::CONVERSATION_SETTING, &CONV_B));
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
    let (mut p, d) = link_full("ss-link-marks", 962, true, |e| unblock(&e.store, 2), |e| unblock(&e.store, 4));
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
    syncstore::receive(&mut p.e.store, &p.hk, &on, &mut mem, d, &u.encode().unwrap(), None, T0 + 1, &mut rng()).unwrap();
    assert_eq!(marks(&p.e.store, &k(6)), sorted(vec![d, nd]), "a row stored after the commit point is marked for D and N");
    // N marks E on a row it stores after the commit point
    let on = own_n(&p);
    let u = SyncOp { id: OpId { counter: 11, device_id: d }, body: SyncBody::Unblock { undoes: OpId { counter: 8, device_id: [0x77; 16] }, account_id: X } };
    syncstore::receive(&mut p.n_store, &p.hk, &on, &mut mem, d, &u.encode().unwrap(), None, T0 + 1, &mut rng()).unwrap();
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
            st.store.conn()
                .execute("INSERT INTO sync_lww (kind, key, counter, device_id, undoes) VALUES (6, ?1, 3, ?2, ?3)", params![&k[..], &[0x77u8; 16][..], &[&2u64.to_be_bytes()[..], &[0x77u8; 16][..]].concat()])
                .unwrap();
            let own: Vec<u8> = st.store.conn().query_row("SELECT account_id FROM account", [], |r| r.get(0)).unwrap();
            let (m, _) = account::load_manifest(&st.store, &own.try_into().unwrap()).unwrap().unwrap();
            for dev in m.devices.iter().map(|x| x.device_id).chain([n_id]) {
                st.store.conn().execute("INSERT OR REPLACE INTO own_device (device_id, label) VALUES (?1, 'Phone')", [&dev[..]]).unwrap();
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
    let body = |b: &OpId| syncstore::rebuild(&p.n_store, sync_kind::BLOCK, &block_key(&X, b)).unwrap().unwrap().body;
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
    syncstore::receive(&mut to.store, hk, &own, &mut to.mem, peer, &d.encode().unwrap(), None, now, &mut rng()).unwrap();
}

/// The op at `(kind, key)` on `from`, rebuilt and delivered to `to`.
fn deliver3(hk: &SyncHashKey, from: &Dev3, to: &mut Dev3, kind: u8, key: &[u8], now: u64) {
    let op = syncstore::rebuild(&from.store, kind, key).unwrap().unwrap();
    let (own, peer) = (to.own(), from.id());
    syncstore::receive(&mut to.store, hk, &own, &mut to.mem, peer, &op.encode().unwrap(), None, now, &mut rng()).unwrap();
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
    syncstore::block_with_op(&mut av.store, Some(&hk), &av.account, &X, 1, T0 + 10, &mut rng).unwrap();
    let k1 = block_keys(&av).pop().unwrap();
    syncstore::unblock_with_op(&mut av.store, Some(&hk), &av.account, &X, T0 + 20, &mut rng).unwrap();
    deliver3(&hk, &av, &mut b, 5, &k1, T0 + 30);
    deliver3(&hk, &av, &mut b, 6, &k1, T0 + 30);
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
    syncstore::block_with_op(&mut av.store, Some(&hk), &av.account, &X, 1, now, &mut rng).unwrap();
    let k2 = block_keys(&av).pop().unwrap();
    syncstore::unblock_with_op(&mut av.store, Some(&hk), &av.account, &X, now, &mut rng).unwrap();
    for x in [&mut b, &mut c] {
        deliver3(&hk, &av, x, 5, &k2, now);
        deliver3(&hk, &av, x, 6, &k2, now);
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

// ---------------------------------- a mailbox key that a newer own set dropped (orch, 6d, M5a §4.3)

/// Contact accounts that are mailboxes.
const M1: [u8; 32] = [0xA1; 32];
const M2: [u8; 32] = [0xA2; 32];
const M3: [u8; 32] = [0xA3; 32];

/// An active own mailbox row, as an accept on this device leaves it.
fn accepted(store: &Store, slot: u8, acc: &[u8; 32], key: u8) {
    let sealed = store.sealer().seal(&mut rng(), "mailbox_own", "key_sealed", &[slot], &[key; 32]).unwrap();
    store.conn().execute("INSERT INTO mailbox_own (slot, account_id, key_sealed, state, asked_ms) VALUES (?1, ?2, ?3, 2, 5)", params![slot, &acc[..], sealed]).unwrap();
}

/// The mailbox keys of the own set that stands, sorted.
fn set_keys(store: &Store, acc: &Account) -> Vec<[u8; 32]> {
    let mut v: Vec<[u8; 32]> = account::own_aks(store, acc).unwrap().mbox_keys.iter().map(|k| *k.expose_secret()).collect();
    v.sort_unstable();
    v
}

/// The keys of the own mailbox rows, in slot order.
fn row_keys(store: &Store) -> Vec<[u8; 32]> {
    let mut st = store.conn().prepare("SELECT slot, key_sealed FROM mailbox_own ORDER BY slot").unwrap();
    let rows: Vec<(u8, Vec<u8>)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap();
    rows.iter().map(|(slot, k)| *store.sealer().open_array::<32>("mailbox_own", "key_sealed", &[*slot], k).unwrap().expose_secret()).collect()
}

fn n_tick(p: &mut Pair, now: u64) -> Option<account::Rotation> {
    account::mailbox_update_tick(&mut p.n_store, &p.n, now, &mut rng()).unwrap()
}

fn e_tick(p: &mut Pair, now: u64) -> Option<account::Rotation> {
    account::mailbox_update_tick(&mut p.e.store, &p.e.account, now, &mut rng()).unwrap()
}

/// E's or N's op of `(kind, key)` as it stands goes to the other device.
fn give(p: &mut Pair, from_e: bool, kind: u8, key: &[u8], now: u64) {
    let (oe, on) = (own_e(p), own_n(p));
    let (store, own, vs, vo) = if from_e { (&mut p.e.store, &oe, &mut p.n_store, &on) } else { (&mut p.n_store, &on, &mut p.e.store, &oe) };
    let body = syncstore::body_now(store, kind, key).unwrap().expect("a body");
    syncstore::make_op(store, &p.hk, own, body, now, &mut rng()).unwrap();
    let op = syncstore::rebuild(store, kind, key).unwrap().unwrap();
    syncstore::receive(vs, &p.hk, vo, &mut RepairMemory::default(), own.device, &op_bytes(&op), None, now, &mut rng()).unwrap();
}

/// E and N with the mailboxes M1 and M2 under the keys 1 and 2, in the own set and in both stores.
fn with_mailboxes(name: &str, seed: u64, with_d: bool) -> (Pair, Option<[u8; 16]>) {
    let (mut p, d) = link_full(name, seed, with_d, |_| {}, |_| {});
    accepted(&p.e.store, 0, &M1, 1);
    accepted(&p.e.store, 1, &M2, 2);
    e_tick(&mut p, T0 + HOUR).expect("published");
    let own = own_e(&p).account;
    give(&mut p, true, sync_kind::AKS_UPDATE, &own, T0 + HOUR + 1);
    give(&mut p, true, sync_kind::MAILBOX_CHOICE, &[0], T0 + HOUR + 2);
    give(&mut p, true, sync_kind::MAILBOX_CHOICE, &[1], T0 + HOUR + 3);
    assert_eq!(set_keys(&p.n_store, &p.n), vec![[1; 32], [2; 32]]);
    assert_eq!(row_keys(&p.n_store), vec![[1; 32], [2; 32]]);
    assert!(n_tick(&mut p, T0 + 3 * HOUR).is_none(), "nothing to do");
    (p, d)
}

fn restart_n(p: &mut Pair) {
    p.n_store = Store::open(&p.n_dir, &mut p.n_vault, &mut NoAuth).unwrap();
}

/// Orch (6d, high): E blocks a contact, or revokes a device, and rotates: new mailbox keys. N gets
/// the new set and the `MailboxChoice` ops with the new keys in either order, with a stop of N in
/// between. N once took "my rows' keys are not the set's" for a change made here and published a
/// newer set with the OLD keys, which the blocked contact or the revoked device knows. No set N
/// makes has a key that E's set dropped, and a mailbox accepted on N meanwhile is still published.
#[test]
fn an_own_device_never_publishes_mailbox_keys_that_a_newer_own_set_dropped() {
    for (i, (revoke, set_first)) in [(false, true), (false, false), (true, true), (true, false)].into_iter().enumerate() {
        let case = format!("revoke {revoke}, set first {set_first}");
        let (mut p, d) = with_mailboxes(&format!("ss-drop-{i}"), 1300 + 10 * i as u64, revoke);
        let own = own_e(&p).account;
        let t = T0 + 2 * DAY;
        if revoke {
            let keys = p.e.account.aik(&p.e.store, &mut p.e.vault, &mut NoAuth).unwrap();
            let r = account::revoke_device(&mut p.e.store, &p.e.account, &keys, &d.unwrap(), t, &mut p.e.rng).unwrap();
            account::accept_manifest(&mut p.n_store, &r.manifest, Some(&own), t).unwrap();
        } else {
            account::block(&mut p.e.store, &X, 1, t).unwrap();
            account::rotation_tick(&mut p.e.store, &p.e.account, t, &mut p.e.rng).unwrap().expect("rotates");
        }
        let new = set_keys(&p.e.store, &p.e.account);
        assert!(new.len() == 2 && !new.contains(&[1; 32]) && !new.contains(&[2; 32]));
        let with9 = |ks: &[[u8; 32]]| {
            let mut v = ks.to_vec();
            v.push([9; 32]);
            v.sort_unstable();
            v
        };
        if set_first {
            give(&mut p, true, sync_kind::AKS_UPDATE, &own, t + 10);
            assert!(n_tick(&mut p, t + 20).is_none(), "{case}: N's old rows are no news");
            restart_n(&mut p);
            assert!(n_tick(&mut p, t + 30).is_none(), "{case}: nor after a stop");
            assert_eq!(set_keys(&p.n_store, &p.n), new);
            // a mailbox accepted on N, its other rows still old
            accepted(&p.n_store, 2, &M3, 9);
            n_tick(&mut p, t + 40).unwrap_or_else(|| panic!("{case}: M3 is published"));
            assert_eq!(set_keys(&p.n_store, &p.n), with9(&new), "{case}: E's new keys and M3's");
            restart_n(&mut p);
            for slot in [0u8, 1] {
                give(&mut p, true, sync_kind::MAILBOX_CHOICE, &[slot], t + 50 + u64::from(slot));
                assert!(n_tick(&mut p, t + 60).is_none(), "{case}");
            }
        } else {
            for slot in [0u8, 1] {
                give(&mut p, true, sync_kind::MAILBOX_CHOICE, &[slot], t + 10 + u64::from(slot));
                assert!(n_tick(&mut p, t + 20).is_none(), "{case}: E's set with the new key is on its way");
            }
            accepted(&p.n_store, 2, &M3, 9);
            restart_n(&mut p);
            assert!(n_tick(&mut p, t + 30).is_none(), "{case}: no set of N's before E's");
            give(&mut p, true, sync_kind::AKS_UPDATE, &own, t + 40);
            assert_eq!(set_keys(&p.n_store, &p.n), new);
            n_tick(&mut p, t + 50).unwrap_or_else(|| panic!("{case}: M3 is published"));
            assert_eq!(set_keys(&p.n_store, &p.n), with9(&new), "{case}");
        }
        // N's set and M3's row reach E: both devices stand on it, and neither has anything to do
        give(&mut p, false, sync_kind::AKS_UPDATE, &own, t + 100);
        give(&mut p, false, sync_kind::MAILBOX_CHOICE, &[2], t + 101);
        assert_eq!(set_keys(&p.e.store, &p.e.account), with9(&new), "{case}");
        assert_eq!(row_keys(&p.e.store), row_keys(&p.n_store), "{case}");
        for now in [t + 200, t + 3 * HOUR, t + 40 * DAY] {
            assert!(e_tick(&mut p, now).is_none() && n_tick(&mut p, now).is_none(), "{case}: quiet at {now}");
        }
        for (st, acc) in [(&p.e.store, &p.e.account), (&p.n_store, &p.n)] {
            let pending: Option<i64> = st.conn().query_row("SELECT pending_since_ms FROM rotation_state WHERE id = 1", [], |r| r.get(0)).unwrap();
            assert!(pending.is_none(), "{case}: no rotation for nothing on {:?}", acc.device.device_id);
        }
    }
}

/// The ops with the new keys never come. The old keys stay out of every set and out of every op and
/// ask, also once they are no longer held (the mark is in the row). An own device that does not run
/// the choice leaves it at that. The one that does gives the mailboxes new keys an hour after the
/// set came, asks them and publishes the keys; the set's keys without a row go.
#[test]
fn a_row_whose_new_key_never_comes_gets_one_from_the_device_that_runs_the_choice() {
    let (mut p, _) = with_mailboxes("ss-drop-late", 1350, false);
    let own = own_e(&p).account;
    let t = T0 + 2 * DAY;
    account::block(&mut p.e.store, &X, 1, t).unwrap();
    account::rotation_tick(&mut p.e.store, &p.e.account, t, &mut p.e.rng).unwrap().expect("rotates");
    let new = set_keys(&p.e.store, &p.e.account);
    give(&mut p, true, sync_kind::AKS_UPDATE, &own, t + 10);
    assert!(account::mailbox_asks_now(&p.n_store).unwrap().is_empty(), "no ask with an old key");
    assert!(account::mailbox_op_slots(&p.n_store).unwrap().is_empty() && stored(&p.n_store, sync_kind::MAILBOX_CHOICE, &[0]).is_none(), "nor an op");
    for now in [t + HOUR / 2, t + 2 * HOUR, t + 90 * DAY] {
        account::rotation_tick(&mut p.n_store, &p.n, now, &mut rng()).unwrap();
        assert!(account::mailbox_update(&mut p.n_store, &p.n, false, now, &mut rng()).unwrap().is_none(), "at {now}");
        restart_n(&mut p);
    }
    let held: i64 = p.n_store.conn().query_row("SELECT count(*) FROM mailbox_key_held", [], |r| r.get(0)).unwrap();
    assert_eq!(held, 0, "control: the old keys are held no more");
    let r = n_tick(&mut p, t + 90 * DAY + 1).expect("the device that runs the choice");
    let keys = set_keys(&p.n_store, &p.n);
    assert_eq!(keys.len(), 2);
    assert!(keys.iter().all(|k| *k != [1; 32] && *k != [2; 32] && !new.contains(k)), "new keys");
    let mut asked: Vec<([u8; 32], [u8; 32])> = r.mailbox_asks.iter().map(|(a, k)| (*a, *k.key.expose_secret())).collect();
    asked.sort_unstable();
    let rows = row_keys(&p.n_store);
    assert_eq!(asked, vec![(M1, rows[0]), (M2, rows[1])], "each mailbox is asked with its row's key");
    let owed = account::set_owed(&p.n_store).unwrap();
    assert!(owed.aks_op.is_some() && owed.mailbox_ops.is_some() && owed.mailbox_asks.is_some(), "owed as after a rotation");
    assert_eq!(account::mailbox_op_slots(&p.n_store).unwrap(), vec![0, 1]);
    assert!(n_tick(&mut p, t + 91 * DAY).is_none());
}

/// N publishes a mailbox that it accepted while E blocks a contact and rotates. E's set wins. The
/// contact E blocked may have N's set, so its key 9 is one that a newer set dropped, on E too
/// although E never stood on N's set: it is not published again. An hour later the mailbox gets a
/// new key.
#[test]
fn a_key_of_an_own_set_that_lost_is_not_published_again() {
    let (mut p, _) = with_mailboxes("ss-drop-lost", 1360, false);
    let own = own_e(&p).account;
    let t = T0 + 2 * DAY;
    accepted(&p.n_store, 2, &M3, 9);
    n_tick(&mut p, t).expect("published on N");
    account::block(&mut p.e.store, &X, 1, t + 5_000).unwrap();
    account::rotation_tick(&mut p.e.store, &p.e.account, t + 5_000, &mut p.e.rng).unwrap().expect("rotates");
    let new = set_keys(&p.e.store, &p.e.account);
    give(&mut p, false, sync_kind::AKS_UPDATE, &own, t + 6_000);
    assert_eq!(set_keys(&p.e.store, &p.e.account), new, "control: N's set lost");
    give(&mut p, false, sync_kind::MAILBOX_CHOICE, &[2], t + 6_001);
    for now in [t + 7_000, t + 5_000 + HOUR - 1] {
        assert!(e_tick(&mut p, now).is_none(), "key 9 at {now}");
    }
    let r = e_tick(&mut p, t + 6_001 + HOUR).expect("a new key for M3");
    assert_eq!(r.mailbox_asks.iter().map(|(a, _)| *a).collect::<Vec<_>>(), vec![M3]);
    let keys = set_keys(&p.e.store, &p.e.account);
    assert!(keys.len() == 3 && new.iter().all(|k| keys.contains(k)) && !keys.contains(&[9; 32]));
}

/// The other way round: N, which does not know of E's rotation yet, makes a newer set with the
/// old tag key and the old mailbox keys, and it wins by its version. E, which knows them as
/// dropped, rotates again: the contact it blocked does not keep the account's tags.
#[test]
fn a_set_made_without_knowledge_of_a_rotation_makes_the_device_that_knows_it_rotate_again() {
    let (mut p, _) = with_mailboxes("ss-drop-undo", 1370, false);
    let own = own_e(&p).account;
    let t = T0 + 2 * DAY;
    account::block(&mut p.e.store, &X, 1, t).unwrap();
    account::rotation_tick(&mut p.e.store, &p.e.account, t, &mut p.e.rng).unwrap().expect("rotates");
    accepted(&p.n_store, 2, &M3, 9);
    let undo = n_tick(&mut p, t + 5_000).expect("N knows nothing of it").aks;
    give(&mut p, false, sync_kind::AKS_UPDATE, &own, t + 6_000);
    let now = account::own_aks(&p.e.store, &p.e.account).unwrap();
    assert_eq!(now.aks_version, undo.aks_version, "control: N's set won");
    assert!(e_tick(&mut p, t + 7_000).is_none(), "folded into the rotation");
    let r = account::rotation_tick(&mut p.e.store, &p.e.account, t + HOUR, &mut p.e.rng).unwrap().expect("rotates again, batched");
    assert!(r.aks.tag_key.expose_secret() != undo.tag_key.expose_secret());
    let keys = set_keys(&p.e.store, &p.e.account);
    assert!([1u8, 2, 9].iter().all(|k| !keys.contains(&[*k; 32])));
    // and N takes that one, with no rotation of its own
    give(&mut p, true, sync_kind::AKS_UPDATE, &own, t + HOUR + 1);
    assert_eq!(set_keys(&p.n_store, &p.n), keys);
    assert!(account::rotation_tick(&mut p.n_store, &p.n, t + 3 * HOUR, &mut rng()).unwrap().is_none());
}

/// E blocks a contact that is a mailbox; its `Block` op reaches N before the set. N makes no set of
/// its own (it would carry the old tag key and could win over E's). If E's set does not come within
/// an hour, the device that runs the choice takes the blocked contact's key out. A removed contact's
/// key goes at once: no rotation comes with that.
#[test]
fn a_block_from_another_device_waits_for_its_set_and_a_removal_does_not() {
    let (mut p, _) = with_mailboxes("ss-drop-block", 1380, false);
    let t = T0 + 2 * DAY;
    let (oe, on) = (own_e(&p), own_n(&p));
    let op = SyncOp { id: OpId { counter: 50, device_id: oe.device }, body: SyncBody::Block { account_id: M1, blocked_ms: t, source: 1 } };
    syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &op_bytes(&op), None, t + 10, &mut rng()).unwrap();
    assert_eq!(row_keys(&p.n_store), vec![[2; 32]], "control: M1 is no mailbox any more");
    assert!(n_tick(&mut p, t + 20).is_none(), "E's set is on its way");
    n_tick(&mut p, t + HOUR).expect("it did not come");
    assert_eq!(set_keys(&p.n_store, &p.n), vec![[2; 32]]);
    // M2 is removed on E
    let op = SyncOp { id: OpId { counter: 60, device_id: oe.device }, body: SyncBody::ContactRemoved { account_id: M2 } };
    syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &op_bytes(&op), None, t + 2 * HOUR, &mut rng()).unwrap();
    n_tick(&mut p, t + 2 * HOUR + 1).expect("released");
    assert!(set_keys(&p.n_store, &p.n).is_empty());
}

/// A device linked while E has a row whose key is in no set of its own cannot tell a mailbox E has
/// just accepted from a key that a set dropped (the held keys stay on E): it publishes neither. E
/// publishes the former.
#[test]
fn a_newly_linked_device_publishes_no_row_that_is_not_in_the_set() {
    let mut p = linked_with("ss-drop-link", 1390, |st| accepted(st, 0, &M1, 1));
    let own = own_e(&p).account;
    assert!(n_tick(&mut p, T0 + 60_000).is_none());
    e_tick(&mut p, T0 + 60_000).expect("E's own accept");
    give(&mut p, true, sync_kind::AKS_UPDATE, &own, T0 + 61_000);
    assert!(n_tick(&mut p, T0 + 62_000).is_none() && n_tick(&mut p, T0 + DAY).is_none());
    assert_eq!(set_keys(&p.n_store, &p.n), vec![[1; 32]]);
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
    syncstore::receive(&mut p.n_store, &p.hk, &own, &mut RepairMemory::default(), e, &op, None, now, &mut rng()).unwrap()
}

#[test]
fn a_backup_post_reaches_the_other_own_device() {
    let mut p = linked("ss-bp", 960);
    let (oe, e_id, n_id) = (own_e(&p), p.e.account.device.device_id, p.n.device.device_id);
    let digest = |s: &Store, p: &Pair| syncstore::digest(s, &p.hk, &p.n.account_id).unwrap();
    let before = digest(&p.e.store, &p);
    let (id, a) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, posted(T0), T0, &mut rng()).unwrap();
    assert!(a.stored);
    // it waits for N, and is rebuilt as it was made
    let w = syncstore::waiting(&p.e.store, &n_id).unwrap();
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
    assert!(syncstore::rebuild(&p.e.store, sync_kind::BACKUP_POSTED, &week.to_be_bytes()).unwrap().is_none());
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
        syncstore::make_op(&mut p.n_store, &p.hk, &on, posted(T0 + 7), T0 + 7, &mut rng()).unwrap();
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
    // a time after its own week, one whose week is past what a week number holds, or one past what
    // the store can hold
    for posted_ms in [year, T0 + (1 << 32) * WEEK_MS, u64::MAX] {
        at_n(&mut p, OpId { counter: 11, device_id: e_id }, SyncBody::BackupPosted { week, posted_ms }, T0);
    }
    at_n(&mut p, OpId { counter: 12, device_id: e_id }, posted(T0 + 2 * WEEK_MS), T0);
    assert!(posts(&p.n_store).is_empty() && post_rows(&p.n_store).is_empty(), "two weeks ahead is too far");
    at_n(&mut p, OpId { counter: 13, device_id: e_id }, posted(T0 + WEEK_MS), T0);
    assert_eq!(post_rows(&p.n_store), vec![(week + 1, 13)], "one week is the clocks' turn");
    // on the device itself: once its clock is right, its own far row is in nobody's way
    let oe = own_e(&p);
    syncstore::make_op(&mut p.e.store, &p.hk, &oe, posted(year), year, &mut rng()).unwrap();
    let (id, a) = syncstore::make_op(&mut p.e.store, &p.hk, &oe, posted(T0), T0, &mut rng()).unwrap();
    assert!(a.stored);
    assert_eq!(posts(&p.e.store), vec![(id.counter, e_id, week, T0)]);
    assert_eq!(post_rows(&p.e.store), vec![(week, id.counter as i64)]);
    // and another device's far post, taken while this one's clock was as far ahead, goes too
    at_n(&mut p, OpId { counter: 14, device_id: e_id }, posted(year), year);
    assert_eq!(posts(&p.n_store).len(), 1);
    let on = own_n(&p);
    let (id, _) = syncstore::make_op(&mut p.n_store, &p.hk, &on, posted(T0), T0, &mut rng()).unwrap();
    assert_eq!(posts(&p.n_store), vec![(id.counter, p.n.device.device_id, week, T0)]);
}

/// The finished join (state 4) by an invite of X and one under way (state 2) of Y, each with the
/// session its request made (its `setup_id` is the setup's hash), and an older session with Y. Each
/// account has the numbers kept for two devices, one of which has the sessions.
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
        for d in [0u8, 1] {
            s.conn().execute("INSERT OR REPLACE INTO session_number (account_id, device_id, highest) VALUES (?1, ?2, 5)", params![&acc[..], &[d; 16][..]]).unwrap();
        }
    }
    sid(0x77, b"older", &Y);
}

fn join_states(s: &Store) -> Vec<(u8, i64)> {
    let mut st = s.conn().prepare("SELECT inviter_account, state FROM joining ORDER BY inviter_account").unwrap();
    st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?[0], r.get(1)?))).unwrap().map(|x| x.unwrap()).collect()
}

/// The sessions, and whose devices' numbers are kept.
fn sessions(s: &Store) -> (Vec<u8>, Vec<(u8, u8)>) {
    let mut st = s.conn().prepare("SELECT session_id FROM session ORDER BY session_id").unwrap();
    let ids = st.query_map([], |r| Ok(r.get::<_, Vec<u8>>(0)?[0])).unwrap().map(|x| x.unwrap()).collect();
    let mut st = s.conn().prepare("SELECT account_id, device_id FROM session_number ORDER BY account_id, device_id").unwrap();
    let kept = st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?[0], r.get::<_, Vec<u8>>(1)?[0]))).unwrap().map(|x| x.unwrap()).collect();
    (ids, kept)
}

/// At every way a contact goes, its finished join goes in the same transaction. A removal leaves a
/// join under way, with its session, the only one the inviter answers in, and no other; a block
/// ends it too (orch's ruling, 2026-12-23) and leaves no session. The numbers go with the sessions
/// (M1b §3.7 rule 1): only that of the device a join under way is with stays.
#[test]
fn a_finished_join_goes_with_its_contact_and_one_under_way_stays() {
    // an own device's ContactRemoved, and one made here
    let mut p = linked("ss-join", 960);
    put_joins(&p.e.store);
    let oe = own_e(&p);
    for acc in [X, Y] {
        syncstore::make_op(&mut p.e.store, &p.hk, &oe, SyncBody::ContactRemoved { account_id: acc }, T0 + 10, &mut rng()).unwrap();
    }
    assert_eq!((join_states(&p.e.store), sessions(&p.e.store)), (vec![(Y[0], 2)], (vec![Y[0]], vec![(Y[0], 0)])));

    // a block by an op, and here
    put_joins(&p.n_store);
    let on = own_n(&p);
    for acc in [X, Y] {
        syncstore::make_op(&mut p.n_store, &p.hk, &on, block(acc), T0 + 20, &mut rng()).unwrap();
    }
    assert_eq!((join_states(&p.n_store), sessions(&p.n_store)), (vec![], (vec![], vec![])));
    let mut a = Node::new("ss-join-b", 970);
    put_joins(&a.store);
    for acc in [X, Y] {
        account::block(&mut a.store, &acc, 1, T0).unwrap();
    }
    assert_eq!((join_states(&a.store), sessions(&a.store)), (vec![], (vec![], vec![])));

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
    assert_eq!((join_states(&a.store), sessions(&a.store)), (vec![(Y[0], 2)], (vec![Y[0]], vec![(Y[0], 0)])));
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
        c.execute("INSERT INTO outbox (envelope, created_ms, kind, tag0) VALUES (zeroblob(400), 0, 2, ?1)", params![&tag[..]]).unwrap();
        c.execute("INSERT INTO outbox (envelope, created_ms, kind, to_account) VALUES (zeroblob(400), 0, 0, ?1)", params![&acc[..]]).unwrap();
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
    syncstore::make_op(&mut p.n_store, &p.hk, &on, block(Y), T0 + 20, &mut rng()).unwrap();
    assert_eq!((join_states(&p.n_store), left(&p.n_store)), (vec![(X[0], 2)], (1, 1, 1, 2 + before)), "a block by an op");
    // a removal is not a block: a new invite under way stays with all it has
    syncstore::make_op(&mut p.n_store, &p.hk, &on, SyncBody::ContactRemoved { account_id: X }, T0 + 30, &mut rng()).unwrap();
    assert_eq!(left(&p.n_store), (1, 1, 1, 2 + before));
}

// ------------------------------------------------ review of the op kinds (lead, 2026-12-23)

/// D's manifest number `n` with a second device, or (`dropped`) with that device revoked.
fn manifest_with(d: &mut Node, second: u64, dropped: bool, n: u64) -> Vec<u8> {
    let keys = d.account.aik(&d.store, &mut d.vault, &mut NoAuth).unwrap();
    let mut devs = vec![d.account.device_entry(1)];
    let device = n_keys(second);
    let id = device.device_id;
    if !dropped {
        devs.push(Account { account_id: d.account.account_id, aik_pub: keys.aik_pub.clone(), device, display_name: String::new() }.device_entry(1));
    }
    build_manifest(&keys.aik, devs, if dropped { vec![id] } else { vec![] }, T0 / 1000 + n, 1, &mut d.rng).unwrap()
}

fn put_session(s: &Store, acc: &[u8; 32], dev: &[u8; 16]) {
    s.conn()
        .execute(
            "INSERT INTO session (session_id, setup_id, peer_account_id, peer_device_id, status, state_version, state_sealed, updated_ms) VALUES (randomblob(16), randomblob(16), ?1, ?2, 1, 1, x'01', 5)",
            params![&acc[..], &dev[..]],
        )
        .unwrap();
}

fn sessions_with(s: &Store, acc: &[u8; 32], dev: &[u8; 16]) -> i64 {
    s.conn().query_row("SELECT count(*) FROM session WHERE peer_account_id = ?1 AND peer_device_id = ?2", params![&acc[..], &dev[..]], |r| r.get(0)).unwrap()
}

/// D revoked its second device. E, which has D's new manifest, removes D and adds it again; N was
/// off and holds the old manifest, with a session with the revoked device. N gets the new manifest
/// inside the `ContactAdded`: what it had of the revoked device has to go, as with any manifest,
/// since the same manifest from D itself is only a duplicate then.
#[test]
fn lead_1_a_manifest_that_comes_in_a_contact_added_drops_the_devices_it_revokes() {
    let mut p = linked("ld-1", 2100);
    let mut d = Node::new("ld-1-d", 2105);
    let did = d.account.account_id;
    let second = n_keys(2106).device_id;
    let (m1, m2) = (manifest_with(&mut d, 2106, false, 0), manifest_with(&mut d, 2106, true, 10));
    let set = account::own_aks(&d.store, &d.account).unwrap();
    account::accept_manifest(&mut p.e.store, &m1, Some(&did), T0 + 5).unwrap();
    account::add_contact(&mut p.e.store, &did, "Dee", &set, T0 + 5, &mut rng()).unwrap();
    drain(&mut p, T0 + 10);
    assert_eq!(account::load_manifest(&p.n_store, &did).unwrap().unwrap().1, m1, "control: N has the first manifest");
    put_session(&p.n_store, &did, &second);
    syncstore::remove_contact_with_op(&mut p.e.store, &p.e.account, &did, T0 + 20, &mut rng()).unwrap();
    account::accept_manifest(&mut p.e.store, &m2, Some(&did), T0 + 30).unwrap();
    account::add_contact(&mut p.e.store, &did, "Dee", &set, T0 + 30, &mut rng()).unwrap();
    drain(&mut p, T0 + 40);
    assert_eq!(account::load_manifest(&p.n_store, &did).unwrap().unwrap().1, m2, "control: N has the second one");
    let (dec, _) = account::accept_manifest(&mut p.n_store, &m2, Some(&did), T0 + 50).unwrap();
    assert!(matches!(dec, hp_identity::manifest::ManifestDecision::Duplicate), "control: D's own message of it changes nothing");
    assert_eq!(sessions_with(&p.n_store, &did, &second), 0, "the session with the revoked device goes");
}

/// A `ContactPrekey` for a device that D's manifest no longer lists: no record of it stays here,
/// whether the op comes before the `ContactAdded` with the manifest that drops the device or after.
#[test]
fn a_contact_prekey_for_a_dropped_device_stays_in_no_order() {
    for prekey_first in [true, false] {
        let mut p = linked("ld-3", 2120);
        let mut d = Node::new("ld-3-d", 2125);
        let did = d.account.account_id;
        let second = n_keys(2126);
        let (m1, m2) = (manifest_with(&mut d, 2126, false, 0), manifest_with(&mut d, 2126, true, 10));
        let set = account::own_aks(&d.store, &d.account).unwrap();
        account::accept_manifest(&mut p.e.store, &m1, Some(&did), T0 + 5).unwrap();
        account::add_contact(&mut p.e.store, &did, "Dee", &set, T0 + 5, &mut rng()).unwrap();
        drain(&mut p, T0 + 10);
        let (rec, _) = hp_identity::prekey::create_spk(&second.dsk, second.device_id, 1, T0 / 1000, &mut rng()).unwrap();
        let record = hp_wire::PrekeyRecord::decode(&rec).unwrap();
        let (oe, on) = (own_e(&p), own_n(&p));
        let op = SyncOp { id: OpId { counter: 90, device_id: oe.device }, body: SyncBody::ContactPrekey { account_id: did, record } };
        let count = |p: &Pair| -> i64 { p.n_store.conn().query_row("SELECT count(*) FROM prekey WHERE account_id = ?1 AND device_id = ?2", params![&did[..], &second.device_id[..]], |r| r.get(0)).unwrap() };
        let gives = |p: &mut Pair| {
            syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &op_bytes(&op), None, T0 + 35, &mut rng()).unwrap();
        };
        if prekey_first {
            gives(&mut p);
            assert_eq!(count(&p), 1, "control: taken while the device is listed");
        }
        syncstore::remove_contact_with_op(&mut p.e.store, &p.e.account, &did, T0 + 20, &mut rng()).unwrap();
        account::accept_manifest(&mut p.e.store, &m2, Some(&did), T0 + 30).unwrap();
        account::add_contact(&mut p.e.store, &did, "Dee", &set, T0 + 30, &mut rng()).unwrap();
        drain(&mut p, T0 + 40);
        assert!(account::load_manifest(&p.n_store, &did).unwrap().unwrap().1 == m2, "control: N has the second one");
        if !prekey_first {
            gives(&mut p);
        }
        assert_eq!(count(&p), 0, "prekey first {prekey_first}");
    }
}

/// N accepted a request that claims to be D, with D's device id and another DIK (M1a §6.9). Then E
/// adds the real D, and N gets the `ContactAdded`. The request's session never stood under D's
/// account, and the op neither puts it there nor ends it (orch, 8005889815, point 7): it ends with
/// its own manifest or its time. A real request of D's is proven by the manifest in the op.
#[test]
fn lead_2_a_contact_added_leaves_a_request_in_that_contacts_name_apart() {
    let mut p = linked("ld-2", 2110);
    let d = Node::new("ld-2-d", 2115);
    let (did, dev) = (d.account.account_id, d.account.device.device_id);
    let dik = hp_crypto::hash(d.account.device_entry(1).dik_pub.as_slice());
    for (own_id, dik) in [([0xF1u8; 32], [0u8; 16]), ([0xF2; 32], dik[..16].try_into().unwrap())] {
        p.n_store
            .conn()
            .execute(
                "INSERT INTO contact (account_id, display_name, name_skeleton, verified, provisional, provisional_until_ms, claimed_device_id, claimed_dik_hash, added_ms, claimed_account_id) VALUES (?1, 'Dee', 'dee', 0, 1, ?2, ?3, ?4, 5, ?5)",
                params![&own_id[..], (T0 + 7 * DAY) as i64, &dev[..], &dik[..], &did[..]],
            )
            .unwrap();
        put_session(&p.n_store, &own_id, &dev);
    }
    full_contact(&mut p.e.store, &d, T0 + 10, 1);
    drain(&mut p, T0 + 20);
    assert_eq!(account::contact_state(&p.n_store, &did).unwrap(), Some(false), "control: D is a contact on N");
    assert_eq!(sessions_with(&p.n_store, &did, &dev), 0, "no request's session is D's by the op alone");
    // the node settles the claims after the op
    let s = account::settle_claims(&mut p.n_store, Some(&did), T0 + 21).unwrap();
    assert_eq!(s.proven.iter().map(|x| x.from).collect::<Vec<_>>(), [[0xF2; 32]]);
    assert_eq!((sessions_with(&p.n_store, &did, &dev), sessions_with(&p.n_store, &[0xF1; 32], &dev)), (1, 1));
}

/// Somebody who was blocked, unblocked and became a contact again on E is one on N as well: with
/// every op delivered in its turn, and when N was away for all of it. In the second case the new
/// `ContactAdded` comes before the `Unblock` (a lower kind), so it has no effect on N, and the repair
/// has to bring it once more.
#[test]
fn a_contact_added_again_after_a_block_reaches_the_other_device() {
    for away in [false, true] {
        let mut p = linked(&format!("ss-c-again-{away}"), 1210);
        let d = Node::new(&format!("ss-c-again-d-{away}"), 1215);
        let did = d.account.account_id;
        full_contact(&mut p.e.store, &d, T0 + 10, 1);
        drain(&mut p, T0 + 20);
        assert_eq!(account::contact_state(&p.n_store, &did).unwrap(), Some(false));
        syncstore::block_with_op(&mut p.e.store, Some(&p.hk), &p.e.account, &did, 1, T0 + 30, &mut rng()).unwrap();
        if !away {
            drain(&mut p, T0 + 40);
            assert!(blocked(&p.n_store, &did));
            assert_eq!(account::contact_state(&p.n_store, &did).unwrap(), None);
        }
        syncstore::unblock_with_op(&mut p.e.store, Some(&p.hk), &p.e.account, &did, T0 + 50, &mut rng()).unwrap();
        if !away {
            drain(&mut p, T0 + 60);
            assert!(!blocked(&p.n_store, &did));
            same_digests(&p);
        }
        full_contact(&mut p.e.store, &d, T0 + 70, 2);
        drain(&mut p, T0 + 80);
        round(&mut p, T0 + 90);
        assert!(!blocked(&p.n_store, &did) && !blocked(&p.e.store, &did));
        assert_eq!(account::contact_state(&p.e.store, &did).unwrap(), Some(false), "a contact on E, away: {away}");
        assert_eq!(account::contact_state(&p.n_store, &did).unwrap(), Some(false), "and on N, away: {away}");
        assert_eq!(contact_view(&p.n_store, &did), contact_view(&p.e.store, &did));
        same_digests(&p);
    }
}

/// Whoever was blocked and unblocked again, and not added again, is a contact nowhere (orch,
/// issue #1, 8205133558): the block closed what was before it, also now that it is undone.
fn nowhere(p: &Pair, did: &[u8; 32], what: &str) {
    for (at, st) in [("E", &p.e.store), ("N", &p.n_store)] {
        assert!(!blocked(st, did), "{what}: not blocked on {at}");
        assert_eq!(account::contact_state(st, did).unwrap(), None, "{what}: no contact on {at}");
    }
    same_digests(p);
}

/// N is away while E blocks and unblocks D. N still has D when it comes back, and the digest comes
/// first, from either side: N's old `ContactAdded` has no effect on E, and N's contact goes.
#[test]
fn an_undone_block_keeps_an_old_contact_away() {
    for n_first in [false, true] {
        let mut p = linked(&format!("ss-c-old-{n_first}"), 1220);
        let d = Node::new(&format!("ss-c-old-d-{n_first}"), 1225);
        let did = d.account.account_id;
        full_contact(&mut p.e.store, &d, T0 + 10, 1);
        drain(&mut p, T0 + 20);
        syncstore::block_with_op(&mut p.e.store, Some(&p.hk), &p.e.account, &did, 1, T0 + 30, &mut rng()).unwrap();
        syncstore::unblock_with_op(&mut p.e.store, Some(&p.hk), &p.e.account, &did, T0 + 40, &mut rng()).unwrap();
        // what E sent is lost
        p.e.store.conn().execute("DELETE FROM sync_pending", []).unwrap();
        assert_eq!(account::contact_state(&p.n_store, &did).unwrap(), Some(false), "N hasn't heard");
        if n_first {
            let (mut me, mut mn) = (RepairMemory::default(), RepairMemory::default());
            let (oe, on) = (own_e(&p), own_n(&p));
            assert!(mn.start_digest(oe.device, T0 + 50));
            let dn = syncstore::digest_op(&p.n_store, &p.hk, &on).unwrap().unwrap();
            exchange(&mut p, vec![(false, dn.encode().unwrap().to_vec())], &mut me, &mut mn, T0 + 50);
        }
        round(&mut p, T0 + 60);
        nowhere(&p, &did, "after the round");
    }
}

/// A copy of D's old `ContactAdded` that lay in a mailbox comes to both after the block and its end:
/// while the ops stand, and after they shrank.
#[test]
fn a_late_copy_of_a_contact_from_before_a_block_does_nothing() {
    let mut p = linked("ss-c-late", 1230);
    let d = Node::new("ss-c-late-d", 1235);
    let did = d.account.account_id;
    full_contact(&mut p.e.store, &d, T0 + 10, 1);
    let old = syncstore::rebuild(&p.e.store, sync_kind::CONTACT_ADDED, &did).unwrap().expect("D's ContactAdded");
    drain(&mut p, T0 + 20);
    syncstore::block_with_op(&mut p.e.store, Some(&p.hk), &p.e.account, &did, 1, T0 + 30, &mut rng()).unwrap();
    syncstore::unblock_with_op(&mut p.e.store, Some(&p.hk), &p.e.account, &did, T0 + 40, &mut rng()).unwrap();
    drain(&mut p, T0 + 50);
    nowhere(&p, &did, "both have heard");
    let late = |p: &mut Pair, now: u64| {
        let (oe, on) = (own_e(p), own_n(p));
        let bytes = old.encode().unwrap();
        syncstore::receive(&mut p.e.store, &p.hk, &oe, &mut RepairMemory::default(), on.device, &bytes, None, now, &mut rng()).unwrap();
        syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, &bytes, None, now, &mut rng()).unwrap();
    };
    late(&mut p, T0 + 30 * DAY);
    nowhere(&p, &did, "a late copy");
    // a new one is no late copy
    full_contact(&mut p.e.store, &d, T0 + 31 * DAY, 2);
    drain(&mut p, T0 + 31 * DAY);
    late(&mut p, T0 + 32 * DAY);
    for st in [&p.e.store, &p.n_store] {
        assert_eq!(account::contact_state(st, &did).unwrap(), Some(false), "added again");
    }
    same_digests(&p);
}

/// The first word of a block is its `Unblock`: D goes then, as if both had come in their order, and
/// the `Block` that follows changes nothing more. But whoever was added again since stays.
#[test]
fn an_unblock_that_comes_first_takes_the_contact_from_before_its_block() {
    let mut p = linked("ss-c-first", 1240);
    let d = Node::new("ss-c-first-d", 1245);
    let did = d.account.account_id;
    full_contact(&mut p.e.store, &d, T0 + 10, 1);
    drain(&mut p, T0 + 20);
    let (oe, on) = (own_e(&p), own_n(&p));
    syncstore::block_with_op(&mut p.e.store, Some(&p.hk), &p.e.account, &did, 1, T0 + 30, &mut rng()).unwrap();
    syncstore::unblock_with_op(&mut p.e.store, Some(&p.hk), &p.e.account, &did, T0 + 40, &mut rng()).unwrap();
    let ops: Vec<SyncOp> = syncstore::waiting(&p.e.store, &on.device).unwrap().into_iter().filter_map(|w| w.op).collect();
    let of = |k: u8| ops.iter().find(|o| o.body.kind() == k).expect("made").encode().unwrap();
    let to_n = |p: &mut Pair, bytes: &[u8]| {
        let a = syncstore::receive(&mut p.n_store, &p.hk, &on, &mut RepairMemory::default(), oe.device, bytes, None, T0 + 50, &mut rng()).unwrap();
        (a.effects, a.waiting)
    };
    // a message of N's to D waits, and one to somebody else (§5.3; orch, issue #1, 8219843462)
    let row = put_waiting(&p.n_store, &did, Some([1; 16]));
    put_waiting(&p.n_store, &[0xC; 32], Some([2; 16]));
    let gone = Dropped { rows: vec![row], bundles: vec![[1; 16]] };
    assert_eq!(to_n(&mut p, &of(sync_kind::UNBLOCK)), (vec![syncstore::Effect::ContactRemoved(did)], gone), "the node hears which");
    assert_eq!(account::waiting_rows(p.n_store.conn(), &did).unwrap(), Dropped::default());
    assert_eq!(account::waiting_rows(p.n_store.conn(), &[0xC; 32]).unwrap().rows.len(), 1, "no other's");
    assert_eq!(account::contact_state(&p.n_store, &did).unwrap(), None);
    // N's user adds D again before the Block comes
    full_contact(&mut p.n_store, &d, T0 + 60, 2);
    put_waiting(&p.n_store, &did, Some([3; 16]));
    assert_eq!(to_n(&mut p, &of(sync_kind::BLOCK)), (vec![], Dropped::default()), "nothing new");
    assert_eq!(account::waiting_rows(p.n_store.conn(), &did).unwrap().rows.len(), 1, "what was written since stays");
    assert!(!blocked(&p.n_store, &did));
    assert_eq!(account::contact_state(&p.n_store, &did).unwrap(), Some(false), "added again since");
}
