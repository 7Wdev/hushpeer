//! What a device knows of the backup's posts (M5a §6.1): the digests of the contents, whose change
//! waits for a post and which post covers it, the names of posts, and a revoked device's posts.

mod common;

use common::*;
use hp_crypto::test_rng::TestRng;
use hp_identity::account::{self, InviteOptions};
use hp_identity::backup::week_of;
use hp_identity::keys::DeviceKeys;
use hp_identity::manifest::build_manifest;
use hp_identity::posting::{self, digests, own_change, settle, state, Digests};
use hp_identity::prekey::create_spk;
use hp_identity::syncrepair::{RepairMemory, SyncHashKey};
use hp_identity::syncstore::{self, OwnDevices};
use hp_identity::transfer::export_state;
use hp_identity::{mailbox_store, Account};
use hp_platform::{InMemoryVault, NoAuth};
use hp_store::sql::params;
use hp_store::Store;
use hp_wire::devrecord::UserText;
use hp_wire::sync::{sync_kind, OpId, SyncBody, SyncOp};
use hp_wire::InviteKind;

const HOUR: u64 = 3_600_000;
const WEEK_MS: u64 = 7 * 86_400_000;

/// One own device: its store, its account, and the clock its calls are given.
struct Dev {
    node: Node,
    hk: SyncHashKey,
}

impl Dev {
    fn id(&self) -> [u8; 16] {
        self.node.account.device.device_id
    }
    fn own(&self) -> OwnDevices {
        OwnDevices::load(&self.node.store, &self.node.account).unwrap()
    }
    fn now(&self) -> Digests {
        digests(&self.node.store, &self.node.account).unwrap()
    }
    fn block(&mut self, n: u8, at: u64) {
        syncstore::block_with_op(&mut self.node.store, Some(&self.hk), &self.node.account, &[n; 32], 1, at, &mut self.node.rng).unwrap();
    }
    fn blocks(&self) -> Vec<u8> {
        let mut st = self.node.store.conn().prepare("SELECT account_id FROM blocklist ORDER BY account_id").unwrap();
        st.query_map([], |r| r.get::<_, Vec<u8>>(0)).unwrap().map(|v| v.unwrap()[0]).collect()
    }
    /// A full post at `at`: its op.
    fn post(&mut self, at: u64) -> OpId {
        let (own, d) = (self.own(), self.now());
        let id = posting::reserve(&mut self.node.store, &self.node.account).unwrap();
        let name = posting::name_post(self.node.store.conn(), at).unwrap();
        self.node.store.transaction_with(|tx, _| posting::record_full(tx, &own, id, name, &d, at)).unwrap();
        id
    }
    fn retag(&mut self, to_week: u32, full_ms: u64, at: u64) -> OpId {
        let own = self.own();
        self.node.store.transaction_with(|tx, _| posting::record_retag(tx, &own, to_week, full_ms, at)).unwrap()
    }
    /// The ops waiting for `to`, as they would leave: rebuilt, in order, their rows cleared.
    fn leave(&mut self, to: &[u8; 16]) -> Vec<SyncOp> {
        let w = syncstore::waiting(&self.node.store, to).unwrap();
        self.node.store.transaction(|tx, _| Ok(tx.execute("DELETE FROM sync_pending WHERE to_device = ?1", [&to[..]])?)).unwrap();
        w.into_iter().filter_map(|w| w.op).collect()
    }
    /// Ops of `from` arrive, one by one, with the contents looked at around each as the node does.
    fn hear(&mut self, from: &[u8; 16], ops: Vec<SyncOp>, at: u64) {
        for op in ops {
            let (before, own) = (self.now(), self.own());
            let bytes = op.encode().unwrap();
            syncstore::receive(&mut self.node.store, &self.hk, &own, &mut RepairMemory::default(), *from, &bytes, None, at, &mut self.node.rng).unwrap();
            let after = self.now();
            posting::explained(&mut self.node.store, &before, &after).unwrap();
        }
    }
    fn waits(&self) -> usize {
        posting::waiting(self.node.store.conn()).unwrap().len()
    }
    /// The next check: whether this device has a change of its own to post, and how many of the
    /// others' changes still wait.
    fn check(&mut self) -> (bool, usize) {
        let now = self.now();
        let left = settle(&mut self.node.store, &now).unwrap();
        (own_change(state(self.node.store.conn()).unwrap().as_ref(), &now), left.len())
    }
    fn posted(&self) -> Option<Digests> {
        state(self.node.store.conn()).unwrap().and_then(|s| s.posted)
    }
}

/// E with the contact `c` (its manifest and set, so that it can be backed up), linked to N.
fn pair(name: &str, seed: u64) -> (Dev, Dev, Node) {
    let mut e = Node::new(name, seed);
    let c = Node::new(&format!("{name}-c"), seed + 1);
    let set = account::own_aks(&c.store, &c.account).unwrap();
    let cid = c.account.account_id;
    let (_, m) = account::load_manifest(&c.store, &cid).unwrap().unwrap();
    account::accept_manifest(&mut e.store, &m, Some(&cid), T0).unwrap();
    account::add_contact(&mut e.store, &cid, "Cee", &set, T0, &mut e.rng).unwrap();
    let keys = e.account.aik(&e.store, &mut e.vault, &mut NoAuth).unwrap();
    let nk = DeviceKeys::generate(&mut TestRng::seeded(seed + 2), &[]);
    let n_id = nk.device_id;
    let (rec, spk) = create_spk(&nk.dsk, n_id, 1, T0 / 1000, &mut e.rng).unwrap();
    let me = e.account.account_id;
    let entry = Account { account_id: me, aik_pub: keys.aik_pub.clone(), device: nk, display_name: String::new() }.device_entry(2);
    let (cur, _) = account::load_manifest(&e.store, &me).unwrap().unwrap();
    let manifest = build_manifest(&keys.aik, vec![e.account.device_entry(1), entry], vec![], cur.version, 1, &mut e.rng).unwrap();
    let root = e.account.root_seed(&e.store, &mut e.vault, &mut NoAuth).unwrap();
    let items = export_state(&e.store, &e.account, &root, &manifest, &rec).unwrap();
    let sent = export_state(&e.store, &e.account, &root, &manifest, &rec).unwrap();
    let mut rng = TestRng::seeded(seed + 3);
    let dir = tmpdir(&format!("{name}-n"));
    let mut vault = InMemoryVault::new(&mut rng);
    let nk = DeviceKeys::generate(&mut TestRng::seeded(seed + 2), &[]);
    let (store, n) = Account::create_from_link(&dir, &mut vault, &mut NoAuth, &mut rng, T0, nk, &rec, &spk, items).unwrap();
    account::accept_linked_manifest(&mut e.store, &manifest, &n_id, &sent, T0).unwrap();
    let hk = || SyncHashKey::derive(&root);
    (Dev { node: e, hk: hk() }, Dev { node: Node { dir, vault, store, account: n, rng }, hk: hk() }, c)
}

/// A pair whose first post is known to both.
fn posted_pair(name: &str, seed: u64) -> (Dev, Dev, Node) {
    let (mut e, mut n, c) = pair(name, seed);
    e.post(T0);
    let ops = e.leave(&n.id());
    n.hear(&e.id(), ops, T0);
    assert_eq!((e.check(), n.check()), ((false, 0), (false, 0)));
    (e, n, c)
}

// ------------------------------------------------------------------------------- the digests

#[test]
fn every_kind_of_change_shows_in_its_digest_and_a_chat_in_none() {
    let (mut e, _n, c) = pair("po-dig", 1_000);
    let cid = c.account.account_id;
    let second = Node::new("po-dig-d", 1_009);
    let did = second.account.account_id;
    let conn = |e: &Dev, sql: &str| {
        assert!(e.node.store.conn().execute(sql, []).unwrap() > 0, "{sql}");
    };
    let mut last = e.now();
    // (what, the user digest moves, the drift digest moves)
    let mut step = |e: &mut Dev, what: &str, user: bool, drift: bool| {
        let now = e.now();
        assert_eq!((now.user != last.user, now.drift != last.drift), (user, drift), "{what}");
        last = now;
    };
    step(&mut e, "nothing", false, false);
    // a second contact: its set alone cannot be backed up yet
    let set = account::own_aks(&second.store, &second.account).unwrap();
    account::add_contact(&mut e.node.store, &did, "Dee", &set, T0 + 1, &mut e.node.rng).unwrap();
    step(&mut e, "a contact without its manifest", false, false);
    let (_, m) = account::load_manifest(&second.store, &did).unwrap().unwrap();
    account::accept_manifest(&mut e.node.store, &m, Some(&did), T0).unwrap();
    step(&mut e, "a contact", true, true);
    // a chat makes the older contact the most active one: only the order in the blob changes
    e.node.store.conn().execute("INSERT INTO conversation (conv_id, kind, peer_account_id) VALUES (zeroblob(16), 1, ?1)", [&cid[..]]).unwrap();
    let order = |e: &Dev| hp_identity::backup::contents_v2(&e.node.store, &e.node.account, 1, [1; 16], T0).unwrap().contacts[0].account_id;
    assert_eq!(order(&e), did);
    e.node
        .store
        .conn()
        .execute(
            "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, graph_pos, content_type, state, body) \
             VALUES (zeroblob(16), zeroblob(8), ?1, zeroblob(16), ?2, ?2, 0, 1, 1, x'01')",
            params![&cid[..], (T0 + 9) as i64],
        )
        .unwrap();
    assert_eq!(order(&e), cid);
    step(&mut e, "a chat", false, false);
    e.block(9, T0);
    step(&mut e, "a block", true, false);
    syncstore::unblock_with_op(&mut e.node.store, Some(&e.hk), &e.node.account, &[9; 32], T0, &mut e.node.rng).unwrap();
    step(&mut e, "an unblock", true, false);
    conn(&e, "UPDATE contact SET nickname = 'Cici'");
    step(&mut e, "a nickname", true, false);
    conn(&e, "UPDATE contact SET verified = 1");
    step(&mut e, "the verified flag", true, false);
    conn(&e, "INSERT INTO settings (key, value) VALUES ('read_receipts', x'00')");
    step(&mut e, "a setting", true, false);
    let (id, _) = account::create_invite(&mut e.node.store, &e.node.account, InviteKind::Reusable, InviteOptions { label: Some("club"), ..Default::default() }, T0, &mut e.node.rng).unwrap();
    step(&mut e, "an invite", true, true);
    conn(&e, "UPDATE invite SET min_work = min_work + 1");
    step(&mut e, "an invite's work level", false, true);
    conn(&e, "UPDATE invite_prekey SET created_s = created_s + 1");
    step(&mut e, "an invite's prekey", false, true);
    account::revoke_invite(&mut e.node.store, id, T0).unwrap();
    step(&mut e, "a revoked invite", true, true);
    let plan = hp_identity::mailbox::plan(&[], &[cid]);
    account::apply_mailbox_plan(&mut e.node.store, &plan, T0, &mut e.node.rng).unwrap();
    step(&mut e, "a mailbox", true, false);
    e.node.store.conn().execute("UPDATE mailbox_own SET asked_ms = asked_ms + 1", []).unwrap();
    step(&mut e, "the time it was asked", false, false);
    conn(&e, "UPDATE rotation_state SET pending_since_ms = 1");
    account::rotation_tick(&mut e.node.store, &e.node.account, T0 + 5, &mut e.node.rng).unwrap().unwrap();
    step(&mut e, "a rotation", true, false);
    // what a contact changes of its own
    let set = hp_identity::aks::generate(7, set.manifest_version, 100, true, 0, &mut e.node.rng).set;
    account::accept_contact_aks(&mut e.node.store, &did, "Dee", &set, None, T0 + 2, &mut e.node.rng).unwrap();
    step(&mut e, "a contact's new set", false, true);
    conn(&e, "UPDATE contact SET display_name = 'Dora' WHERE display_name = 'Dee'");
    step(&mut e, "a contact's name", false, true);
    account::block(&mut e.node.store, &cid, 1, T0).unwrap();
    step(&mut e, "a blocked contact", true, true);
}

#[test]
fn the_piece_count_is_the_posts() {
    use hp_identity::backup::{build_post, contents_v2, fit_v2, RecoveryKeys};
    let (e, _n, _c) = pair("po-pieces", 1_010);
    let root = hp_crypto::SecretBytes::from_array([7; 32]);
    let me = e.node.account.account_id;
    let mut rng = TestRng::seeded(5);
    for contacts in [0u32, 30, 150, 1_700] {
        let mut b = contents_v2(&e.node.store, &e.node.account, 5, e.id(), T0).unwrap();
        let one = b.contacts.pop().unwrap();
        for i in 0..contacts {
            let mut id = [0x77; 32];
            id[..4].copy_from_slice(&i.to_be_bytes());
            b.contacts.push(hp_wire::backup::BackupContact {
                account_id: id,
                name: one.name.clone(),
                nickname: UserText(Vec::new()),
                verified: false,
                aks: hp_wire::AddressKeySet::decode(&one.aks.encode().unwrap()).unwrap(),
                device_ids: one.device_ids.clone(),
                reintro_secret: None,
                unanswered: false,
            });
        }
        let d = posting::digests_of(&b).unwrap();
        fit_v2(&mut b).unwrap();
        let post = build_post(&RecoveryKeys::derive(&root), &me, b, &mut rng).unwrap();
        assert_eq!(usize::from(d.pieces), post.pieces.len(), "{contacts} contacts");
        assert_eq!(contacts == 1_700, post.pieces.len() == hp_wire::consts::BACKUP_PIECES_MAX, "the last one does not fit whole");
    }
}

// -------------------------------------------------------------------------- posts and changes

#[test]
fn a_post_ends_the_makers_change_and_the_others_wait() {
    let (mut e, mut n, _c) = posted_pair("po-one", 1_020);
    e.block(9, T0 + 1);
    assert_eq!(e.check(), (true, 0), "the user's device posts");
    let ops = e.leave(&n.id());
    n.hear(&e.id(), ops, T0 + 2);
    let before = n.posted();
    assert_eq!(n.check(), (false, 1), "the other one waits");
    assert_eq!(n.posted(), before, "nothing is taken as posted while it does");
    let h = posting::waiting(n.node.store.conn()).unwrap()[0];
    assert_eq!((h.maker, h.heard_ms), (e.id(), T0 + 2));
    // a further change does not put the wait off
    e.block(10, T0 + 3);
    let ops = e.leave(&n.id());
    n.hear(&e.id(), ops, T0 + 4);
    assert_eq!(posting::waiting(n.node.store.conn()).unwrap()[0].heard_ms, T0 + 2);
    e.post(T0 + HOUR);
    assert_eq!(e.check(), (false, 0));
    let ops = e.leave(&n.id());
    n.hear(&e.id(), ops, T0 + HOUR);
    // covered: N takes its own contents as posted, and posts nothing
    assert_eq!(n.check(), (false, 0));
    assert_eq!((n.waits(), n.posted()), (0, Some(n.now())));
    // or N's own post ends the wait, at once
    e.block(11, T0 + 2 * HOUR);
    let ops = e.leave(&n.id());
    n.hear(&e.id(), ops, T0 + 2 * HOUR);
    assert_eq!(n.waits(), 1);
    n.post(T0 + 3 * HOUR);
    assert_eq!((n.waits(), n.posted()), (0, Some(n.now())));
}

/// The maker is revoked while its change waits: the change stands, and still has to be posted
/// (orch).
#[test]
fn a_revoked_makers_change_still_waits_for_a_post() {
    let (mut e, mut n, _c) = posted_pair("po-revm", 1_130);
    e.block(9, T0 + 1);
    let ops = e.leave(&n.id());
    let e_id = e.id();
    n.hear(&e_id, ops, T0 + 2);
    let keys = n.node.account.aik(&n.node.store, &mut n.node.vault, &mut NoAuth).unwrap();
    let (cur, _) = account::load_manifest(&n.node.store, &n.node.account.account_id).unwrap().unwrap();
    let gone = build_manifest(&keys.aik, vec![n.node.account.device_entry(2)], vec![e_id], cur.version, 1, &mut n.node.rng).unwrap();
    let before = n.now();
    account::accept_manifest(&mut n.node.store, &gone, Some(&n.node.account.account_id), T0 + 3).unwrap();
    let after = n.now();
    posting::explained(&mut n.node.store, &before, &after).unwrap();
    assert_eq!((n.blocks(), n.check()), (vec![9], (false, 1)));
    // also when the revoked device's own post had come, but had not been looked at yet
    n.post(T0 + HOUR);
    assert_eq!((n.waits(), n.check()), (0, (false, 0)));
}

#[test]
fn a_makers_post_covers_its_change_whichever_comes_first() {
    let (mut e, mut n, _c) = posted_pair("po-order", 1_030);
    e.block(9, T0 + 1);
    e.post(T0 + HOUR);
    let mut ops = e.leave(&n.id());
    assert_eq!(ops.len(), 2);
    ops.reverse();
    n.hear(&e.id(), ops, T0 + HOUR);
    assert_eq!((n.blocks(), n.check()), (vec![9], (false, 0)));
}

#[test]
fn a_retag_covers_no_change() {
    let (mut e, mut n, _c) = posted_pair("po-retag", 1_040);
    let full = e.posted();
    e.block(9, T0 + 1);
    let ops = e.leave(&n.id());
    n.hear(&e.id(), ops, T0 + 2);
    e.retag(week_of(T0) + 1, T0, T0 + WEEK_MS);
    let ops = e.leave(&n.id());
    n.hear(&e.id(), ops, T0 + WEEK_MS);
    assert_eq!(n.check(), (false, 1), "the retagged pieces lack the block");
    assert_eq!((e.check(), e.posted()), ((true, 0), full));
    let last = posting::last_post(n.node.store.conn(), T0 + WEEK_MS).unwrap().unwrap();
    assert_eq!((last.full_ms, last.week), (T0, week_of(T0) + 1));
    // a full post whose op comes after its device's later retag still covers it
    let mut e2 = e;
    e2.post(T0 + WEEK_MS + 1);
    let mut ops = e2.leave(&n.id());
    let post = ops.pop().unwrap();
    let later = SyncOp { id: OpId { counter: post.id.counter + 1, ..post.id }, body: SyncBody::BackupPosted { week: week_of(T0) + 2, posted_ms: T0 + WEEK_MS + 1 } };
    n.hear(&e2.id(), vec![later, post], T0 + 2 * WEEK_MS);
    assert_eq!(n.check(), (false, 0));
}

/// Orch's case: two devices post at the same time, and neither blob has both changes. The one a
/// restore would pick (the higher) must be followed by one that has both.
#[test]
fn two_posts_at_the_same_time_converge_to_both_changes() {
    for (seed, swap) in [(1_050, false), (1_060, true)] {
        let (mut e, mut n, _c) = posted_pair(&format!("po-two{swap}"), seed);
        e.block(9, T0 + 1);
        n.block(10, T0 + 1);
        // the blobs a mailbox may hold, by their order: the blocks in each
        let mut blobs = vec![(e.post(T0 + HOUR), e.blocks()), (n.post(T0 + HOUR), n.blocks())];
        assert!(blobs.iter().all(|b| b.1.len() == 1));
        for round in 0..4 {
            let (from_e, from_n) = (e.leave(&n.id()), n.leave(&e.id()));
            let (e_id, n_id) = (e.id(), n.id());
            let at = T0 + (round + 1) * HOUR;
            let order = |mut v: Vec<SyncOp>| {
                if swap {
                    v.reverse();
                }
                v
            };
            n.hear(&e_id, order(from_e), at);
            e.hear(&n_id, order(from_n), at);
            // the wait of whoever still has one is over
            for d in [&mut e, &mut n] {
                let (own, left) = d.check();
                assert!(!own, "round {round}");
                if left > 0 {
                    let id = d.post(at + HOUR);
                    blobs.push((id, d.blocks()));
                }
            }
        }
        blobs.sort();
        assert_eq!(blobs.last().unwrap().1, vec![9, 10], "the highest blob has both");
        assert_eq!(blobs.len(), 3, "by one more post, not by two");
        assert_eq!((e.check(), n.check()), ((false, 0), (false, 0)), "and it ends");
    }
}

#[test]
fn an_own_change_is_not_covered_by_another_devices_post() {
    let (mut e, mut n, _c) = posted_pair("po-own", 1_070);
    // N changes something without an op (as most kinds do today), before and after E's change
    n.node.store.conn().execute("INSERT INTO settings (key, value) VALUES ('read_receipts', x'00')", []).unwrap();
    e.block(9, T0 + 1);
    e.post(T0 + HOUR);
    let ops = e.leave(&n.id());
    let before = n.posted();
    n.hear(&e.id(), ops, T0 + HOUR);
    assert_eq!(n.check(), (true, 0), "E's change is covered, N's setting is not");
    assert_eq!(n.posted(), before);
    n.post(T0 + 2 * HOUR);
    assert_eq!(n.check(), (false, 0));
    // now the change comes between E's change and E's post
    e.block(10, T0 + 3 * HOUR);
    let ops = e.leave(&n.id());
    n.hear(&e.id(), ops, T0 + 3 * HOUR);
    n.node.store.conn().execute("UPDATE settings SET value = x'01'", []).unwrap();
    e.post(T0 + 4 * HOUR);
    let ops = e.leave(&n.id());
    n.hear(&e.id(), ops, T0 + 4 * HOUR);
    assert_eq!(n.check(), (true, 0));
}

#[test]
fn a_moved_set_of_a_contact_is_taken_as_posted_only_if_it_moved_before_the_post() {
    let (mut e, mut n, c) = posted_pair("po-drift", 1_080);
    let cid = c.account.account_id;
    let mv = account::load_manifest(&c.store, &cid).unwrap().unwrap().0.version;
    let mut version = 10;
    let mut moves = |n: &mut Dev| {
        version += 1;
        let set = hp_identity::aks::generate(version, mv, 100, true, 0, &mut n.node.rng).set;
        let got = account::accept_contact_aks(&mut n.node.store, &cid, "Cee", &set, None, T0, &mut n.node.rng).unwrap();
        assert_eq!(got, account::AksOutcome::Stored);
    };
    let old = n.posted().unwrap().drift;
    moves(&mut n);
    // not seen before E's post was made: it may lack it
    e.post(T0 + HOUR);
    let ops = e.leave(&n.id());
    n.hear(&e.id(), ops, T0 + HOUR);
    assert_eq!(n.check(), (false, 0), "no change of the user's");
    assert_eq!(n.posted().unwrap().drift, old);
    // seen at a check, then E's next post
    let now = n.now();
    posting::note_drift(&mut n.node.store, &now, T0 + 2 * HOUR).unwrap();
    posting::note_drift(&mut n.node.store, &now, T0 + 3 * HOUR).unwrap();
    assert_eq!(state(n.node.store.conn()).unwrap().unwrap().drift_since_ms, Some(T0 + 2 * HOUR), "since the first time");
    n.check();
    assert_eq!(n.posted().unwrap().drift, old, "E's last post was before that");
    e.post(T0 + 4 * HOUR);
    let ops = e.leave(&n.id());
    n.hear(&e.id(), ops, T0 + 4 * HOUR);
    n.check();
    assert_eq!(n.posted(), Some(n.now()));
    assert_eq!(state(n.node.store.conn()).unwrap().unwrap().drift_since_ms, None);
    // and the note goes when the drift is what was posted again, or its time was a wrong clock's
    moves(&mut n);
    let now = n.now();
    posting::note_drift(&mut n.node.store, &now, T0 + 1_000 * HOUR).unwrap();
    posting::note_drift(&mut n.node.store, &now, T0 + 5 * HOUR).unwrap();
    assert_eq!(state(n.node.store.conn()).unwrap().unwrap().drift_since_ms, Some(T0 + 5 * HOUR));
    n.post(T0 + 6 * HOUR);
    assert_eq!(state(n.node.store.conn()).unwrap().unwrap().drift_since_ms, None);
}

#[test]
fn a_device_just_linked_waits_for_a_post_instead_of_making_one() {
    let (mut e, mut n, _c) = pair("po-link", 1_090);
    assert_eq!(state(e.node.store.conn()).unwrap(), None);
    assert_eq!(e.check(), (true, 0), "never posted: E posts");
    assert_eq!((n.check(), n.posted()), ((false, 1), None), "N waits");
    // N's own change shows at once
    n.block(9, T0 + 1);
    assert_eq!(n.check(), (true, 1));
    syncstore::unblock_with_op(&mut n.node.store, Some(&n.hk), &n.node.account, &[9; 32], T0 + 1, &mut n.node.rng).unwrap();
    e.post(T0 + 2);
    let ops = e.leave(&n.id());
    n.hear(&e.id(), ops, T0 + 2);
    assert_eq!(n.check(), (false, 0));
    assert_eq!(n.posted(), Some(n.now()));
}

// ------------------------------------------------------------------- names, stops, revocation

#[test]
fn a_posts_week_is_the_week_of_its_time_also_when_that_was_raised_into_the_next() {
    let (mut e, mut n, _c) = pair("po-turn", 1_100);
    let turn = (T0 / WEEK_MS + 1) * WEEK_MS + 4 * 86_400_000 - WEEK_MS;
    let turn = if turn > T0 { turn } else { turn + WEEK_MS };
    assert_eq!(week_of(turn), week_of(turn - 1) + 1, "the turn of a week");
    // N's clock is a little ahead and its post is the last millisecond's
    n.post(turn - 1);
    let ops = n.leave(&e.id());
    let at = turn - 60_000;
    e.hear(&n.id(), ops, at);
    let (sent, week) = posting::name_post(e.node.store.conn(), at).unwrap();
    assert_eq!((sent, week), (turn, week_of(turn)), "above N's, and so in the next week");
    // every own device takes it, though its own clock says the week before
    let id = e.post(at);
    let ops = e.leave(&n.id());
    n.hear(&e.id(), ops, at);
    let got = syncstore::backup_posts(n.node.store.conn()).unwrap()[0];
    assert_eq!((got.id, got.week, got.full), (id, week, Some((id.counter, turn))));
    // the own ones count too, and a time from a clock a year ahead does not
    let (own, d) = (e.own(), e.now());
    assert_eq!(posting::name_post(e.node.store.conn(), at).unwrap().0, turn + 1);
    let far = at + 52 * WEEK_MS;
    let id = posting::reserve(&mut e.node.store, &e.node.account).unwrap();
    e.node.store.transaction_with(|tx, _| posting::record_full(tx, &own, id, (far, week_of(far)), &d, far)).unwrap();
    assert_eq!(posting::name_post(e.node.store.conn(), at + 5).unwrap(), (turn, week_of(turn)), "above N's again");
    assert_eq!(posting::last_post(e.node.store.conn(), at + 5).unwrap().unwrap().full_ms, turn - 1, "N's");
}

#[test]
fn a_stop_in_a_post_leaves_no_trace_but_a_gap_in_the_counters() {
    let (mut e, n, _c) = posted_pair("po-stop", 1_110);
    e.block(9, T0 + 1);
    let ops = |e: &Dev| e.node.store.conn().query_row("SELECT count(*) FROM sync_pending WHERE kind = 19", [], |r| r.get::<_, i64>(0)).unwrap();
    let before = (state(e.node.store.conn()).unwrap(), syncstore::backup_posts(e.node.store.conn()).unwrap(), ops(&e));
    let id = posting::reserve(&mut e.node.store, &e.node.account).unwrap();
    let (own, d) = (e.own(), e.now());
    let name = posting::name_post(e.node.store.conn(), T0 + HOUR).unwrap();
    let r = e.node.store.transaction_with(|tx, _| {
        posting::record_full(tx, &own, id, name, &d, T0 + HOUR)?;
        Err::<(), _>(hp_identity::IdentityError::InvalidInput("the commit fails"))
    });
    assert!(r.is_err());
    assert_eq!((state(e.node.store.conn()).unwrap(), syncstore::backup_posts(e.node.store.conn()).unwrap(), ops(&e)), before);
    assert_eq!(e.check(), (true, 0), "the next check posts it");
    let next = e.post(T0 + HOUR);
    assert_eq!(next.counter, id.counter + 1);
    assert_eq!(state(e.node.store.conn()).unwrap().unwrap().full_counter, Some(next.counter));
    assert_eq!(syncstore::waiting(&e.node.store, &n.id()).unwrap().iter().filter(|w| w.kind == sync_kind::BACKUP_POSTED).count(), 1);
}

#[test]
fn a_revoked_devices_post_goes_in_the_revocation() {
    let (mut e, mut n, mut c) = posted_pair("po-rev", 1_120);
    n.node.store.conn().execute("UPDATE sync_clock SET counter = 900", []).unwrap();
    n.post(T0 + HOUR);
    let ops = n.leave(&e.id());
    e.hear(&n.id(), ops, T0 + HOUR);
    let (e_id, n_id) = (e.id(), n.id());
    let makers = |d: &Store| syncstore::backup_posts(d.conn()).unwrap().iter().map(|p| p.id.device_id).collect::<Vec<_>>();
    assert_eq!(makers(&e.node.store), vec![n_id, e_id]);
    // a contact whose manifest once listed our device's id and drops it does not reach the row
    let keys = c.account.aik(&c.store, &mut c.vault, &mut NoAuth).unwrap();
    let (cur, _) = account::load_manifest(&c.store, &c.account.account_id).unwrap().unwrap();
    let mut claimed = c.account.device_entry(5);
    claimed.device_id = n_id;
    let m1 = build_manifest(&keys.aik, vec![c.account.device_entry(1), claimed], vec![], cur.version, 1, &mut c.rng).unwrap();
    let v1 = hp_wire::Manifest::decode(&m1).unwrap().version;
    let m2 = build_manifest(&keys.aik, vec![c.account.device_entry(1)], vec![n_id], v1, 1, &mut c.rng).unwrap();
    for m in [m1, m2] {
        account::accept_manifest(&mut e.node.store, &m, Some(&c.account.account_id), T0).unwrap();
    }
    assert_eq!(makers(&e.node.store), vec![n_id, e_id]);
    let keys = e.node.account.aik(&e.node.store, &mut e.node.vault, &mut NoAuth).unwrap();
    let r = account::revoke_device(&mut e.node.store, &e.node.account, &keys, &n_id, T0 + 2 * HOUR, &mut e.node.rng).unwrap();
    assert_eq!(makers(&e.node.store), vec![e_id]);
    assert_eq!(e.check(), (true, 0), "the revocation is a change to post");
    // on another own device, by the manifest that drops it (here N stands for one that lists E gone)
    let gone = build_manifest(&keys.aik, vec![n.node.account.device_entry(2)], vec![e_id], hp_wire::Manifest::decode(&r.manifest).unwrap().version, 1, &mut e.node.rng).unwrap();
    account::accept_manifest(&mut n.node.store, &gone, Some(&n.node.account.account_id), T0 + 2 * HOUR).unwrap();
    assert_eq!(makers(&n.node.store), vec![n_id]);
}

/// A backup post of owner `n` that this device keeps as a mailbox, and whether it still does.
fn keep_backup(s: &mut Store, n: u8, at: u64) {
    let week = hp_identity::backup::week_of(at);
    assert!(s.relay().store_set(&[n; 32], 1 << 20, week, at, &[n; 16], &[([n; 8], vec![n; 50])], at, at + 86_400_000).unwrap().0);
}

fn keeps_backup(s: &mut Store, n: u8, at: u64) -> bool {
    let held = s.relay().held_set(&[n; 32], at).unwrap().is_some();
    assert_eq!(held, s.relay().piece_by_tag(&[n; 8], at).unwrap().is_some());
    held
}

/// A join by an invite of account `n`, under way.
fn put_join(s: &Store, n: u8) {
    s.conn().execute("INSERT INTO joining (inviter_account, link_sealed, reply_tag, state, created_ms) VALUES (?1, x'00', zeroblob(8), 2, 0)", [&[n; 32][..]]).unwrap();
}

fn joins(s: &Store) -> Vec<u8> {
    let mut st = s.conn().prepare("SELECT inviter_account FROM joining ORDER BY inviter_account").unwrap();
    st.query_map([], |r| Ok(r.get::<_, Vec<u8>>(0)?[0])).unwrap().map(Result::unwrap).collect()
}

/// M5a §5.6, §6.1 (the Cloud helper, 7969605302): the backup kept for an account goes when it is
/// blocked: by the user here, on another own device, or by a version 1 copy found in a restore.
/// Another owner's stays.
#[test]
fn a_blocked_owners_backup_is_not_kept() {
    let (mut e, mut n, _c) = posted_pair("po-owner", 1_500);
    for d in [&mut e, &mut n] {
        for owner in [50, 51, 52, 60] {
            keep_backup(&mut d.node.store, owner, T0);
        }
    }
    e.block(50, T0 + 1);
    assert!(!keeps_backup(&mut e.node.store, 50, T0 + 1), "with its op");
    assert!(keeps_backup(&mut n.node.store, 50, T0 + 1), "control: N has not heard of it");
    let ops = e.leave(&n.id());
    n.hear(&e.id(), ops, T0 + 2);
    assert!(n.blocks().contains(&50) && !keeps_backup(&mut n.node.store, 50, T0 + 2), "by another own device's op");
    account::block(&mut e.node.store, &[51; 32], 1, T0 + 3).unwrap();
    assert!(!keeps_backup(&mut e.node.store, 51, T0 + 3), "without an op");
    put_join(&e.node.store, 52);
    put_join(&e.node.store, 60);
    let copy = hp_identity::backup::Backup { blocked: vec![[52; 32]], own_aks: vec![], contacts: vec![] };
    assert_eq!(hp_identity::backup::restore_blocklist(&mut e.node.store, &copy, T0 + 4).unwrap(), 1);
    assert!(!keeps_backup(&mut e.node.store, 52, T0 + 4), "by a version 1 copy");
    assert_eq!(joins(&e.node.store), vec![60], "and the join under way with it");
    assert!(keeps_backup(&mut e.node.store, 60, T0 + 4) && keeps_backup(&mut n.node.store, 60, T0 + 4) && keeps_backup(&mut n.node.store, 51, T0 + 4), "the others' stay");
}

/// The backup of a blocked account cannot be deleted at that moment: the block counts all the same,
/// with all that follows from it, and the deletion is owed. The upkeep makes up for it, also after a
/// stop between the two, and touches no contact's. One of an account that is no contact any more, nor
/// served here, goes too.
#[test]
fn a_block_counts_though_the_backup_cannot_be_deleted_yet() {
    let (mut e, mut n, _c) = posted_pair("po-owed", 1_600);
    for d in [&mut e, &mut n] {
        for owner in [50, 51, 60, 70] {
            keep_backup(&mut d.node.store, owner, T0);
        }
        for contact in [51u8, 60] {
            d.node.store.conn().execute("INSERT INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, 'X', 'x', 0)", [&[contact; 32][..]]).unwrap();
        }
        d.node.store.relay().fail_drops_for_test(true).unwrap();
    }
    syncstore::block_with_op(&mut e.node.store, Some(&e.hk), &e.node.account, &[50; 32], 1, T0 + 1, &mut e.node.rng).unwrap();
    account::block(&mut e.node.store, &[51; 32], 1, T0 + 1).unwrap();
    let ops = e.leave(&n.id());
    assert_eq!(ops.len(), 1);
    let own = n.own();
    let got = syncstore::receive(&mut n.node.store, &n.hk, &own, &mut RepairMemory::default(), e.id(), &ops[0].encode().unwrap(), None, T0 + 2, &mut n.node.rng).unwrap();
    assert_eq!(got.effects, vec![syncstore::Effect::Blocked([50; 32])], "the app is told");
    assert!(e.blocks().contains(&50) && e.blocks().contains(&51) && n.blocks().contains(&50));
    assert!(keeps_backup(&mut e.node.store, 50, T0 + 2) && keeps_backup(&mut n.node.store, 50, T0 + 2), "control: still there");
    assert!(mailbox_store::drop_ownerless_backups(&mut e.node.store).is_err(), "it still fails: owed");
    for (d, owed) in [(&mut e, 3), (&mut n, 2)] {
        let s = &mut d.node.store;
        s.relay().fail_drops_for_test(false).unwrap();
        assert_eq!(mailbox_store::drop_ownerless_backups(s).unwrap(), owed);
        assert_eq!((keeps_backup(s, 50, T0 + 3), keeps_backup(s, 51, T0 + 3), keeps_backup(s, 60, T0 + 3)), (false, owed == 2, true));
        assert!(!keeps_backup(s, 70, T0 + 3), "neither a contact nor served");
        assert_eq!(mailbox_store::drop_ownerless_backups(s).unwrap(), 0);
    }
}
