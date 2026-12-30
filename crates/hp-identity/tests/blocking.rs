//! M5c piece 2 over the store: whoever is blocked has a key that is dead, on every own device, after
//! a restore and after a link, in whatever order the ops come; and what is kept for that, is kept on
//! all of them alike (`docs/spec/M5c-layouts.md` §4, §6 and §8).

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::*;
use hp_crypto::test_rng::TestRng;
use hp_crypto::SecretBytes;
use hp_identity::account::{self, InviteOptions, LinkCopy};
use hp_identity::backup::contents_v2;
use hp_identity::blockstore::{self, HowBlocked};
use hp_identity::door::{Answer, Blocked, Came, Door, Opened, Way as DoorWay};
use hp_identity::invitekey::{InviteKey, InviteKeyKind};
use hp_identity::keys::AccountKeys;
use hp_identity::syncrepair::{ListRoute, RepairMemory, SyncHashKey};
use hp_identity::transfer::export_state;
use hp_identity::{syncstore, Account};
use hp_platform::{InMemoryVault, NoAuth};
use hp_store::{sql::params, Store};
use hp_wire::block::Marks;
use hp_wire::consts::CAME_KEPT_MAX;
use hp_wire::devrecord::StateItem;
use hp_wire::sync::{sync_kind, whole_op_key, OpId, SyncBody, SyncOp, Way, DIGEST_KINDS};
use hp_wire::{Invite, InviteKind, SecretKey32};
use rand_core::Rng;

const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;

/// The user's own devices, linked, with a personal link; and the people who come.
struct Own {
    d: Vec<Dev3>,
    keys: AccountKeys,
    root: SecretBytes<32>,
    hk: SyncHashKey,
    vault: InMemoryVault,
    rng: TestRng,
    name: String,
    seed: u64,
    now: u64,
    link: i64,
    people: Vec<Node>,
}

impl Own {
    fn new(name: &str, seed: u64, devices: usize, people: usize) -> Own {
        let mut rng = TestRng::seeded(seed);
        let dir = tmpdir(name);
        let mut vault = InMemoryVault::new(&mut rng);
        let (mut store, account) = Account::create(&dir, &mut vault, &mut NoAuth, &mut rng, T0, "V").unwrap();
        let keys = account.aik(&store, &mut vault, &mut NoAuth).unwrap();
        let root = account.root_seed(&store, &mut vault, &mut NoAuth).unwrap();
        let hk = SyncHashKey::derive(&root);
        let (link, _) = account::create_invite(&mut store, &account, InviteKind::Reusable, InviteOptions::default(), T0, &mut rng).unwrap();
        let first = Dev3 { store, account, mem: RepairMemory::default(), _dir: Some(dir) };
        let people = (0..people).map(|i| Node::new(&format!("{name}-p{i}"), seed + 100 + i as u64)).collect();
        let mut o = Own { d: vec![first], keys, root, hk, vault, rng, name: name.into(), seed, now: T0 + HOUR, link, people };
        for _ in 1..devices {
            o.links_another();
        }
        o
    }

    /// The first device links one more; the others hear of it.
    fn links_another(&mut self) -> usize {
        let n = self.d.len();
        let (first, others) = self.d.split_first_mut().unwrap();
        let mut others: Vec<&mut Dev3> = others.iter_mut().collect();
        let new = link_new(first, &self.keys, &self.root, &mut self.rng, &format!("{}-d{n}", self.name), self.seed + 10 + n as u64, &mut others);
        self.d.push(new);
        n
    }

    fn id(&self, who: usize) -> [u8; 32] {
        self.people[who].account.account_id
    }

    /// Device `at` lets `who` in, by `way` if it's one that is noted.
    fn comes(&mut self, at: usize, who: usize, way: Option<Way>) {
        self.now += 1_000;
        let id = self.id(who);
        full_contact(&mut self.d[at].store, &self.people[who], self.now, self.now);
        assert_eq!(account::contact_state(&self.d[at].store, &id).unwrap(), Some(false));
        if let Some(way) = way {
            let Dev3 { store, account, .. } = &mut self.d[at];
            blockstore::came(store, account, &id, way, self.now, &mut self.rng).unwrap();
        }
    }

    fn removes(&mut self, at: usize, who: usize) {
        self.now += 1_000;
        let id = self.id(who);
        let Dev3 { store, account, .. } = &mut self.d[at];
        syncstore::remove_contact_with_op(store, account, &id, self.now, &mut self.rng).unwrap();
    }

    fn blocks(&mut self, at: usize, who: usize, again: bool) {
        self.now += 1_000;
        let id = self.id(who);
        let Dev3 { store, account, .. } = &mut self.d[at];
        syncstore::block_as_with_op(store, Some(&self.hk), account, &id, 1, &HowBlocked { again, ..Default::default() }, self.now, &mut self.rng).unwrap();
    }

    fn unblocks(&mut self, at: usize, who: usize) {
        self.now += 1_000;
        let id = self.id(who);
        let Dev3 { store, account, .. } = &mut self.d[at];
        syncstore::unblock_with_op(store, Some(&self.hk), account, &id, self.now, &mut self.rng).unwrap();
    }

    /// A new copy of the link, with the way by which somebody comes who has it.
    fn shares(&mut self, at: usize, kind: InviteKeyKind) -> (Invite, Way) {
        self.now += 1_000;
        let Dev3 { store, account, .. } = &mut self.d[at];
        let link = account::share_link(store, account, link_on(store), &LinkCopy { kind, ..Default::default() }, self.now, &mut self.rng).unwrap();
        let n = key_on(store, &link).number();
        let way = if kind == InviteKeyKind::Public { Way::Public { number: 1 << 30 | n } } else { Way::Given { number: n } };
        (link, way)
    }

    /// What waits on `from` for `to` goes, in its order. With `lost` it's lost.
    fn sends(&mut self, from: usize, to: usize, lost: bool) {
        self.now += 1_000;
        let (peer, target) = (self.d[from].id(), self.d[to].id());
        let ops: Vec<SyncOp> = syncstore::waiting(&self.d[from].store, &target).unwrap().into_iter().filter_map(|w| w.op).collect();
        self.d[from].store.conn().execute("DELETE FROM sync_pending WHERE to_device = ?1", [&target[..]]).unwrap();
        for op in ops.iter().filter(|_| !lost) {
            self.hears(to, peer, op);
        }
    }

    fn hears(&mut self, to: usize, peer: [u8; 16], op: &SyncOp) -> Vec<SyncOp> {
        let own = self.d[to].own();
        let Dev3 { store, mem, .. } = &mut self.d[to];
        syncstore::receive(store, &self.hk, &own, mem, peer, &op.encode().unwrap(), Some(ListRoute::Link), self.now, &mut self.rng).unwrap().send
    }

    /// Everything that waits reaches everybody.
    fn all_hear(&mut self) {
        for _ in 0..2 {
            for (a, b) in self.pairs() {
                self.sends(a, b, false);
                self.sends(b, a, false);
            }
        }
    }

    fn pairs(&self) -> Vec<(usize, usize)> {
        (0..self.d.len()).flat_map(|a| (a + 1..self.d.len()).map(move |b| (a, b))).collect()
    }

    /// One round of the repair between two devices, begun by `a`.
    fn round(&mut self, a: usize, b: usize) {
        self.now += 2 * HOUR;
        for x in [a, b] {
            self.d[x].mem = RepairMemory::default();
        }
        let (ia, ib) = (self.d[a].id(), self.d[b].id());
        assert!(self.d[a].mem.start_digest(ib, self.now));
        let d = syncstore::digest_op(&self.d[a].store, &self.hk, &self.d[a].own()).unwrap().unwrap();
        let mut queue = std::collections::VecDeque::from([(b, d)]);
        let mut n = 0;
        while let Some((to, op)) = queue.pop_front() {
            n += 1;
            assert!(n < 20_000, "the round ends");
            let (from, back) = if to == a { (ib, b) } else { (ia, a) };
            queue.extend(self.hears(to, from, &op).into_iter().map(|o| (back, o)));
        }
    }

    /// Rounds between all until they hold the same.
    fn repairs(&mut self) {
        for _ in 0..12 {
            if self.same() {
                return;
            }
            for (a, b) in self.pairs() {
                self.round(a, b);
            }
        }
        for k in DIGEST_KINDS {
            assert!(self.d.windows(2).all(|w| self.digest(&w[0]).get(k) == self.digest(&w[1]).get(k)), "kind {k} still differs");
        }
    }

    fn digest(&self, d: &Dev3) -> hp_wire::sync::SyncDigest {
        syncstore::digest(&d.store, &self.hk, &d.account.account_id).unwrap()
    }

    fn same(&self) -> bool {
        self.d.windows(2).all(|w| self.digest(&w[0]) == self.digest(&w[1]))
    }

    /// Whether the key in `link` lets nobody in any more, on each device.
    fn dead(&self, link: &Invite) -> Vec<bool> {
        self.d.iter().map(|d| dead_on(&d.store, link, self.now)).collect()
    }

    /// 91 days go by, and each device forgets what it may.
    fn forgets(&mut self) {
        self.now += 91 * DAY;
        // the marks of the Unblock rows are cleared by a digest that shows them
        self.repairs();
        for (a, b) in self.pairs() {
            self.round(a, b);
            self.round(b, a);
        }
        for d in &mut self.d {
            syncstore::shrink(&mut d.store, &self.hk, self.now).unwrap();
        }
    }
}

fn link_on(store: &Store) -> i64 {
    store.conn().query_row("SELECT invite_id FROM invite WHERE kind = 2 AND state = 1", [], |r| r.get(0)).unwrap()
}

fn key_on(store: &Store, link: &Invite) -> InviteKey {
    let secret = account::key_secret(store, link_on(store)).unwrap().unwrap();
    InviteKey::read(&secret, &link.word.as_ref().unwrap().word.word).expect("a key of this link")
}

fn dead_on(store: &Store, link: &Invite, now: u64) -> bool {
    let way = blockstore::way_of_key(store, &key_on(store, link)).unwrap();
    blockstore::door(store, now).unwrap().answer(way) != Answer::In
}

fn keys_of(store: &Store, kind: u8) -> Vec<Vec<u8>> {
    let mut st = store.conn().prepare("SELECT key FROM sync_lww WHERE kind = ?1 ORDER BY key").unwrap();
    st.query_map([kind], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
}

/// Tom comes by a key and is blocked, unblocked, comes back by a one-time link, for which nothing is
/// noted, and is blocked again. The key dies each time, on every device, and lives in between. Max's
/// lives throughout, and so does the one that Tom's friend gets later.
#[test]
fn the_key_dies_with_each_block_on_every_device() {
    let mut o = Own::new("bl-dies", 3_000, 3, 2);
    let (toms, way) = o.shares(0, InviteKeyKind::Given);
    let (maxs, max_way) = o.shares(1, InviteKeyKind::Given);
    o.all_hear();
    o.comes(2, 0, Some(way));
    o.comes(1, 1, Some(max_way));
    o.all_hear();
    assert_eq!((o.dead(&toms), o.dead(&maxs)), (vec![false; 3], vec![false; 3]));
    for back in [false, true] {
        if back {
            o.comes(1, 0, None);
            o.all_hear();
            assert_eq!(o.dead(&toms), [false; 3], "nobody who came by it is blocked");
        }
        o.blocks(0, 0, false);
        assert_eq!(o.dead(&toms), [true, false, false], "here at once");
        o.all_hear();
        assert_eq!((o.dead(&toms), o.dead(&maxs)), (vec![true; 3], vec![false; 3]), "back: {back}");
        o.unblocks(2, 0);
        o.all_hear();
        assert_eq!(o.dead(&toms), [false; 3]);
    }
    let (new, _) = o.shares(2, InviteKeyKind::Given);
    o.blocks(1, 0, false);
    o.all_hear();
    assert_eq!((o.dead(&toms), o.dead(&new)), (vec![true; 3], vec![false; 3]));
    assert!(o.same());
}

/// Tom came by a key and was removed. That is forgotten, he comes by a one-time link and is blocked:
/// he still has the key, and it's dead. The same after a block that was undone and forgotten.
#[test]
fn a_key_dies_also_when_nothing_else_is_known_of_how_he_came() {
    for undone in [false, true] {
        let mut o = Own::new(&format!("bl-forgot-{undone}"), 3_100, 2, 1);
        let (toms, way) = o.shares(0, InviteKeyKind::Given);
        o.all_hear();
        o.comes(1, 0, Some(way));
        o.all_hear();
        if undone {
            o.blocks(0, 0, false);
            o.unblocks(0, 0);
        } else {
            o.removes(0, 0);
        }
        o.all_hear();
        o.forgets();
        for d in &o.d {
            let left: Vec<usize> = [1, 4, 5, 6, sync_kind::CAME].iter().map(|k| keys_of(&d.store, *k).len()).collect();
            assert_eq!(left, [0, 0, 0, 0, 1], "undone: {undone}");
        }
        o.comes(0, 0, None);
        o.blocks(0, 0, false);
        o.all_hear();
        assert_eq!(o.dead(&toms), [true; 2], "undone: {undone}");
        // when the user gives the link up, no key opens anything, and nothing is kept for it
        o.unblocks(1, 0);
        o.all_hear();
        o.forgets();
        let id = o.link;
        account::revoke_invite(&mut o.d[0].store, id, o.now).unwrap();
        o.all_hear();
        assert!(o.d.iter().all(|d| keys_of(&d.store, sync_kind::CAME).is_empty()) && o.same());
    }
}

/// A device that is linked after the block, and one that is restored from the words and a backup, know
/// the key as dead, and that the door has shut.
#[test]
fn a_linked_and_a_restored_device_know_the_dead_key() {
    let mut o = Own::new("bl-new", 3_200, 1, 2);
    let (toms, way) = o.shares(0, InviteKeyKind::Given);
    let (public, public_way) = o.shares(0, InviteKeyKind::Public);
    o.comes(0, 0, Some(way));
    o.comes(0, 1, Some(public_way));
    o.blocks(0, 0, false);
    o.blocks(0, 1, true);
    // the whole ops go in one run right behind the rows that are gone, ascending by kind and key
    o.d[0].store.conn().execute("INSERT INTO sync_gone (kind, key_hash, counter, device_id) VALUES (4, x'0404040404040404', 1, zeroblob(16))", []).unwrap();
    let first = &o.d[0];
    let (_, manifest) = account::load_manifest(&first.store, &first.account.account_id).unwrap().unwrap();
    let items = export_state(&first.store, &first.account, &o.root, &manifest, &account::own_prekey_record(&first.store).unwrap()).unwrap();
    let gone = items.iter().rposition(|i| matches!(i, StateItem::SyncGone(_))).unwrap();
    let run: Vec<(u8, Vec<u8>)> = items[gone + 1..].iter().map_while(|i| if let StateItem::Op(op) = i { Some((op.body.kind(), whole_op_key(op).unwrap())) } else { None }).collect();
    assert_eq!(run.len(), items.iter().filter(|i| matches!(i, StateItem::Op(_))).count(), "one run");
    assert!(run.is_sorted_by(|a, b| a < b) && [5, 23, 26, 29].iter().all(|k| run.iter().any(|r| r.0 == *k)));
    let n = o.links_another();
    assert_eq!((o.dead(&toms), o.dead(&public)), (vec![true; 2], vec![true; 2]));
    let at = o.now;
    let door = |s: &Store| blockstore::door(s, at).unwrap();
    assert!(door(&o.d[0].store).opens_at().is_some() && door(&o.d[0].store) == door(&o.d[n].store));
    // the backup, and a device that has nothing but the words
    let first = &o.d[0];
    let b = contents_v2(&first.store, &first.account, at / 1000, first.id(), at).unwrap();
    let b = hp_wire::backup::AccountBackupV2::decode(&b.encode().unwrap()).unwrap();
    let words = first.account.phrase(&first.store, &mut o.vault, &mut NoAuth).unwrap();
    let mut rng = TestRng::seeded(3_250);
    let dir = tmpdir("bl-new-r");
    let mut vault = InMemoryVault::new(&mut rng);
    let (mut store, account) = Account::restore(&dir, words.expose_secret(), &mut vault, &mut NoAuth, &mut rng, at, "R").unwrap();
    let keys = account.aik(&store, &mut vault, &mut NoAuth).unwrap();
    account::restore_v2(&mut store, &account, &keys, &b, at, &mut rng).unwrap();
    assert!(dead_on(&store, &toms, at) && dead_on(&store, &public, at));
    assert_eq!(door(&store), door(&first.store));
    assert_eq!(keys_of(&store, sync_kind::BLOCK), keys_of(&first.store, sync_kind::BLOCK), "ops again, with their ids");
    let r = Dev3 { store, account, mem: RepairMemory::default(), _dir: Some(dir) };
    // an unblock there names them, so it ends them for good
    let own = r.own();
    let ends = syncstore::unblock_bodies(r.store.conn(), &o.id(0)).unwrap();
    assert!(matches!(ends[..], [SyncBody::Unblock { undoes, .. }] if undoes.device_id != own.device));
}

/// A backup from before an unblock and one from after it, in both orders: the newer one says it, and what
/// comes later from the older one changes nothing. What Tom came by is known either way.
#[test]
fn of_two_backups_the_newer_one_says_whether_the_key_is_dead() {
    let mut o = Own::new("bl-two-b", 3_280, 1, 1);
    let (toms, way) = o.shares(0, InviteKeyKind::Given);
    o.comes(0, 0, Some(way));
    let copy = |o: &Own| contents_v2(&o.d[0].store, &o.d[0].account, o.now / 1000, o.d[0].id(), o.now).unwrap();
    o.blocks(0, 0, false);
    let with = copy(&o);
    o.unblocks(0, 0);
    let without = copy(&o);
    assert!(with.seq < without.seq);
    let words = o.d[0].account.phrase(&o.d[0].store, &mut o.vault, &mut NoAuth).unwrap();
    for older_first in [false, true] {
        let mut rng = TestRng::seeded(3_290);
        let dir = tmpdir("bl-two-b-r");
        let mut vault = InMemoryVault::new(&mut rng);
        let (mut store, account) = Account::restore(&dir, words.expose_secret(), &mut vault, &mut NoAuth, &mut rng, o.now, "R").unwrap();
        let mut takes = |b, says: bool| {
            let took = account::replace_restore_v2(&mut store, &account, None, b, o.now, &mut rng).is_ok();
            assert_eq!((took, dead_on(&store, &toms, o.now), keys_of(&store, sync_kind::CAME).len()), (says, std::ptr::eq(b, &with), 1), "older first: {older_first}");
        };
        if older_first {
            takes(&with, true);
            takes(&without, true);
        } else {
            takes(&without, true);
            takes(&without, false);
            assert!(account::replace_restore_v2(&mut store, &account, None, &with, o.now, &mut rng).is_err() && !dead_on(&store, &toms, o.now));
        }
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// What says how he came arrives after the block, or on a device that never had him as a contact.
#[test]
fn a_way_that_is_heard_of_late_dies_too() {
    let mut o = Own::new("bl-late", 3_300, 3, 1);
    let (toms, way) = o.shares(0, InviteKeyKind::Given);
    o.all_hear();
    o.comes(0, 0, Some(way));
    // the second hears of the contact and not how he came, the third of nothing
    let waits = syncstore::waiting(&o.d[0].store, &o.d[1].id()).unwrap();
    let (came, rest): (Vec<SyncOp>, Vec<SyncOp>) = waits.into_iter().filter_map(|w| w.op).partition(|op| op.body.kind() == sync_kind::CAME);
    o.d[0].store.conn().execute("DELETE FROM sync_pending", []).unwrap();
    let first = o.d[0].id();
    for op in &rest {
        o.hears(1, first, op);
    }
    o.blocks(1, 0, false);
    assert!(!o.dead(&toms)[1]);
    o.hears(1, first, &came[0]);
    assert_eq!(o.dead(&toms), [false, true, false]);
    // the third hears by which key, before it knows anything else of him: the key alone keeps that
    o.hears(2, first, &came[0]);
    assert_eq!((keys_of(&o.d[2].store, sync_kind::CAME).len(), o.dead(&toms)), (1, vec![false, true, false]));
    o.sends(1, 2, false);
    assert_eq!(o.dead(&toms), [false, true, true]);
    o.repairs();
    assert_eq!(o.dead(&toms), [true; 3]);
}

/// Who came by a friend's word, and with which marks, is kept only beside a contact. A device that hears
/// of either before the contact drops it, and gets it once more: by the repair, or when it adds the same
/// account itself and all others hear of that.
#[test]
fn what_comes_before_its_contact_comes_once_more() {
    for adds in [false, true] {
        let mut o = Own::new(&format!("bl-early-{adds}"), 3_350, 2, 2);
        let way = Way::Friend { friend: o.id(1), day: 20_000, n: 3, named: true };
        o.comes(0, 0, Some(way));
        let (tom, now, first) = (o.id(0), o.now, o.d[0].id());
        let Dev3 { store, account, .. } = &mut o.d[0];
        assert!(blockstore::note_marks(store, account, &tom, &[7; 16], Marks::new(vec![[1; 8]]).unwrap(), now, &mut o.rng).unwrap());
        let early: Vec<SyncOp> = syncstore::waiting(&o.d[0].store, &o.d[1].id()).unwrap().into_iter().filter_map(|w| w.op).filter(|op| [sync_kind::CAME, sync_kind::MARK].contains(&op.body.kind())).collect();
        o.d[0].store.conn().execute("DELETE FROM sync_pending", []).unwrap();
        assert_eq!(early.len(), 2);
        for op in &early {
            o.hears(1, first, op);
        }
        let holds = |o: &Own, at: usize| [sync_kind::CAME, sync_kind::MARK].map(|k| keys_of(&o.d[at].store, k).len());
        assert_eq!((holds(&o, 0), holds(&o, 1)), ([1, 1], [0, 0]));
        if adds {
            // the other device adds him too; that comes here, and what is known here goes there again
            o.comes(1, 0, None);
            o.sends(1, 0, false);
            o.sends(0, 1, false);
        } else {
            o.round(1, 0);
            if holds(&o, 1) != [1, 1] {
                o.round(1, 0);
            }
        }
        assert_eq!(holds(&o, 1), [1, 1], "adds: {adds}");
    }
}

/// Somebody who claims to be `who` and has not proven it, as an accepted request leaves them (M1a §6.9).
fn unproven(store: &Store, d: &Account, own_id: [u8; 32], until: u64) {
    let (dev, dik) = (d.device.device_id, hp_crypto::hash(d.device_entry(1).dik_pub.as_slice()));
    store
        .conn()
        .execute(
            "INSERT INTO contact (account_id, display_name, name_skeleton, verified, provisional, provisional_until_ms, claimed_device_id, claimed_dik_hash, added_ms, claimed_account_id) VALUES (?1, 'Dee', 'dee', 0, 1, ?2, ?3, ?4, 5, ?5)",
            params![&own_id[..], until as i64, &dev[..], &dik[..16], &d.account_id[..]],
        )
        .unwrap();
}

/// orch's attack (issue #1, 8236584877, point 3): somebody comes by a friend's word, never proves the
/// account, and lapses. No op tells of it, so the digests stay the same and nothing goes back and forth.
/// Whoever proves it is told of, with the time and the way of both of their devices.
#[test]
fn a_way_is_told_only_once_the_account_is_proven() {
    let mut o = Own::new("bl-claim", 3_380, 2, 2);
    o.all_hear();
    let friend = Way::Friend { friend: o.id(1), day: 20_000, n: 1, named: false };
    let (_, key) = o.shares(0, InviteKeyKind::Given);
    o.all_hear();
    let came = |o: &Own| -> Vec<usize> { o.d.iter().map(|d| keys_of(&d.store, sync_kind::CAME).len()).collect() };
    let comes = |o: &mut Own, own_id: [u8; 32], way: Way| {
        unproven(&o.d[0].store, &o.people[0].account, own_id, T0 + 7 * DAY);
        let Dev3 { store, account, .. } = &mut o.d[0];
        blockstore::came(store, account, &own_id, way, o.now, &mut o.rng).unwrap();
        assert_eq!(blockstore::say_ways(store, account, o.now, &mut o.rng).unwrap(), 0);
    };
    comes(&mut o, [0xF1; 32], friend);
    comes(&mut o, [0xF2; 32], key);
    let quiet = |o: &mut Own| {
        let d = syncstore::digest_op(&o.d[0].store, &o.hk, &o.d[0].own()).unwrap().unwrap();
        let first = o.d[0].id();
        o.d[1].mem = RepairMemory::default();
        assert!(o.same() && o.hears(1, first, &d).iter().all(|op| op.body.kind() == sync_kind::SYNC_DIGEST), "nothing to repair");
    };
    assert_eq!(came(&o), [0, 0]);
    quiet(&mut o);
    assert_eq!(account::provisional_tick(&mut o.d[0].store, T0 + 8 * DAY).unwrap().len(), 2);
    for _ in 0..3 {
        o.round(0, 1);
    }
    assert_eq!(came(&o), [0, 0]);
    quiet(&mut o);
    // again, and this time the account is proven, for both at once
    let at = o.now;
    comes(&mut o, [0xF1; 32], friend);
    comes(&mut o, [0xF2; 32], key);
    o.comes(0, 0, None);
    assert_eq!(account::settle_claims(&mut o.d[0].store, None, o.now).unwrap().proven.len(), 2);
    let Dev3 { store, account, .. } = &mut o.d[0];
    assert_eq!(blockstore::say_ways(store, account, o.now, &mut o.rng).unwrap(), 2);
    assert_eq!(blockstore::say_ways(store, account, o.now, &mut o.rng).unwrap(), 0);
    o.all_hear();
    assert_eq!(came(&o), [2, 2]);
    let tom = o.id(0);
    for way in [friend, key] {
        assert!(syncstore::rebuild(&o.d[1].store, sync_kind::CAME, &hp_wire::sync::came_key(&tom, at, &way)).unwrap().is_some(), "with the time at which it came");
    }
    quiet(&mut o);
}

/// Whoever is blocked before they have proven the account leave the key by which they came dead.
#[test]
fn a_block_of_an_unproven_account_kills_the_key_too() {
    // blocked on the device where they are, and on the other one, which doesn't know them
    for by in [0, 1] {
        let mut o = Own::new("bl-claim-b", 3_390, 2, 1);
        let (toms, way) = o.shares(0, InviteKeyKind::Public);
        o.all_hear();
        unproven(&o.d[0].store, &o.people[0].account, [0xF1; 32], T0 + 7 * DAY);
        let Dev3 { store, account, .. } = &mut o.d[0];
        blockstore::came(store, account, &[0xF1; 32], way, o.now, &mut o.rng).unwrap();
        assert_eq!(o.dead(&toms), [false; 2]);
        o.blocks(by, 0, true);
        o.all_hear();
        assert_eq!(o.dead(&toms), [true; 2], "blocked on device {by}");
        assert!(blockstore::door(&o.d[1].store, o.now).unwrap().opens_at().is_some() && o.same());
        let left: i64 = o.d[0].store.conn().query_row("SELECT count(*) FROM contact WHERE claimed_account_id IS NOT NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0);
    }
    // and by a backup that a restored device finds only later
    let mut o = Own::new("bl-claim-r", 3_395, 1, 1);
    let (toms, way) = o.shares(0, InviteKeyKind::Given);
    let copy = |o: &Own| contents_v2(&o.d[0].store, &o.d[0].account, o.now / 1000, o.d[0].id(), o.now).unwrap();
    let without = copy(&o);
    o.blocks(0, 0, false);
    let with = copy(&o);
    let words = o.d[0].account.phrase(&o.d[0].store, &mut o.vault, &mut NoAuth).unwrap();
    let mut rng = TestRng::seeded(3_396);
    let dir = tmpdir("bl-claim-r2");
    let mut vault = InMemoryVault::new(&mut rng);
    let (mut store, account) = Account::restore(&dir, words.expose_secret(), &mut vault, &mut NoAuth, &mut rng, o.now, "R").unwrap();
    account::replace_restore_v2(&mut store, &account, None, &without, o.now, &mut rng).unwrap();
    unproven(&store, &o.people[0].account, [0xF1; 32], T0 + 7 * DAY);
    blockstore::came(&mut store, &account, &[0xF1; 32], way, o.now, &mut rng).unwrap();
    assert!(!dead_on(&store, &toms, o.now));
    account::replace_restore_v2(&mut store, &account, None, &with, o.now, &mut rng).unwrap();
    assert_eq!((dead_on(&store, &toms, o.now), keys_of(&store, sync_kind::CAME).len()), (true, 1));
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

/// orch's attack (issue #1, 8237528574): four come at once by the public copy, each in the name of an account that
/// is never proven, and V blocks them one after the other. They were all there already, so nobody came back:
/// the door is shut for two hours, and not for 60 days. As with four who had proven it.
#[test]
fn whoever_was_there_before_a_block_came_before_it() {
    for proven in [true, false] {
        for by in [0, 1] {
            let mut o = Own::new("bl-four", 3_410, 2, 4);
            let (_, way) = o.shares(0, InviteKeyKind::Public);
            o.all_hear();
            for who in 0..4 {
                if proven {
                    o.comes(0, who, Some(way));
                } else {
                    let own_id = [0xF1 + who as u8; 32];
                    unproven(&o.d[0].store, &o.people[who].account, own_id, T0 + 7 * DAY);
                    let Dev3 { store, account, .. } = &mut o.d[0];
                    blockstore::came(store, account, &own_id, way, o.now, &mut o.rng).unwrap();
                }
            }
            o.all_hear();
            for who in 0..4 {
                o.blocks(by, who, true);
                let at = o.now;
                o.all_hear();
                for d in &o.d {
                    let door = blockstore::door(&d.store, o.now).unwrap();
                    assert_eq!(door.opens_at(), Some(at + 2 * HOUR), "proven: {proven}, blocked on {by}, number {who}");
                }
            }
            assert_eq!(keys_of(&o.d[1].store, sync_kind::CAME).len(), 4);
            assert!(o.same());
        }
    }
}

/// The same with a crowd that nobody hears of: a hundred claims on one device, and V blocks somebody on the
/// other one, then one of the crowd. The crowd's device hasn't run ahead of the other by them.
#[test]
fn claims_that_nobody_hears_of_move_no_clock() {
    let mut o = Own::new("bl-crowd", 3_440, 2, 2);
    let (_, way) = o.shares(0, InviteKeyKind::Public);
    o.comes(1, 1, Some(way));
    o.all_hear();
    for n in 0..100u8 {
        let own_id = [n + 1; 32];
        unproven(&o.d[0].store, &o.people[0].account, own_id, T0 + 7 * DAY);
        o.now += 1;
        let Dev3 { store, account, .. } = &mut o.d[0];
        blockstore::came(store, account, &own_id, way, o.now, &mut o.rng).unwrap();
    }
    o.blocks(1, 1, true);
    o.all_hear();
    o.blocks(0, 0, true);
    let at = o.now;
    o.all_hear();
    for d in &o.d {
        assert_eq!(blockstore::door(&d.store, o.now).unwrap().opens_at(), Some(at + 2 * HOUR));
        assert_eq!(keys_of(&d.store, sync_kind::CAME).len(), 101);
    }
    assert!(o.same());
}

/// The honest one among them: came before a block of somebody else, proven after it, and then blocked. Once,
/// and not twelve times as long. Whoever does come after it gets the twelve.
#[test]
fn whoever_is_proven_after_a_block_did_not_come_after_it() {
    for after in [false, true] {
        let mut o = Own::new("bl-late-proof", 3_420, 2, 2);
        let (_, way) = o.shares(0, InviteKeyKind::Public);
        let claims = |o: &mut Own| {
            unproven(&o.d[0].store, &o.people[0].account, [0xF1; 32], T0 + 7 * DAY);
            let Dev3 { store, account, .. } = &mut o.d[0];
            blockstore::came(store, account, &[0xF1; 32], way, o.now, &mut o.rng).unwrap();
        };
        if !after {
            claims(&mut o);
        }
        o.comes(0, 1, Some(way));
        o.blocks(0, 1, true);
        o.now += HOUR;
        if after {
            claims(&mut o);
        }
        o.comes(0, 0, None);
        assert_eq!(account::settle_claims(&mut o.d[0].store, None, o.now).unwrap().proven.len(), 1);
        let Dev3 { store, account, .. } = &mut o.d[0];
        assert_eq!(blockstore::say_ways(store, account, o.now, &mut o.rng).unwrap(), 1);
        o.all_hear();
        o.blocks(1, 0, true);
        let at = o.now;
        o.all_hear();
        for d in &o.d {
            let shut = blockstore::door(&d.store, o.now).unwrap().opens_at().unwrap() - at;
            // the first word has faded a little by then
            let twelve = 23 * HOUR..=24 * HOUR;
            assert!(if after { twelve.contains(&shut) } else { shut == 2 * HOUR }, "after: {after}, shut for {shut} ms");
        }
        assert!(o.same());
    }
}

/// Two claim the same account in the same millisecond and by the same way: that's one `Came`, and the block
/// goes through, in whichever order they are read.
#[test]
fn two_claims_in_one_moment_do_not_undo_the_block() {
    for ids in [[[0xF1; 32], [0xF2; 32]], [[0xF2; 32], [0xF1; 32]]] {
        for by in [0, 1] {
            let mut o = Own::new("bl-twice", 3_430, 2, 1);
            let (toms, way) = o.shares(0, InviteKeyKind::Public);
            o.all_hear();
            for own_id in ids {
                unproven(&o.d[0].store, &o.people[0].account, own_id, T0 + 7 * DAY);
                let Dev3 { store, account, .. } = &mut o.d[0];
                blockstore::came(store, account, &own_id, way, o.now, &mut o.rng).unwrap();
            }
            o.blocks(by, 0, true);
            o.all_hear();
            assert_eq!(o.dead(&toms), [true; 2], "blocked on {by}");
            assert_eq!(keys_of(&o.d[1].store, sync_kind::CAME).len(), 1);
            assert!(o.same());
        }
    }
}

/// orch's hole (issue #1, 8236584877, point 2): he comes in on a device that is a day ahead, and is blocked
/// on another one before it has heard of that. The word shuts the door all the same, on both; and so it
/// does when he comes on the one that hasn't heard of the block yet.
#[test]
fn a_way_in_that_is_dated_after_the_block_shuts_the_door() {
    for late in [false, true] {
        let mut o = Own::new("bl-ahead", 3_400, 2, 1);
        let (_, way) = o.shares(0, InviteKeyKind::Public);
        let Way::Public { number } = way else { panic!("public") };
        o.all_hear();
        let now = o.now;
        o.now += DAY;
        if late {
            // the block goes first, and the device that lets him in doesn't know it
            let real = std::mem::replace(&mut o.now, now);
            o.blocks(1, 0, true);
            o.now = real;
            o.comes(0, 0, Some(way));
        } else {
            o.comes(0, 0, Some(way));
            o.now = now;
            o.blocks(1, 0, true);
        }
        o.now = now + HOUR;
        o.all_hear();
        o.repairs();
        for (n, d) in o.d.iter().enumerate() {
            let door = blockstore::door(&d.store, o.now).unwrap();
            assert_eq!(door.answer(DoorWay::Public(number & ((1 << 30) - 1))), Answer::Wait, "late: {late}, device {n}");
            // `blocks` lets a second pass first
            assert_eq!(door.opens_at(), Some(now + 1_000 + 2 * HOUR));
        }
        assert!(o.same());
    }
}

/// orch's implementor (issue #1): what V wrote to him before the block isn't sent any more, by any way, also
/// once he's unblocked and a contact again. On the device that blocks, on one that hears of it, and on one that
/// hears of it only when it's over, and he's back. What V writes after that goes.
#[test]
fn what_was_written_before_a_block_never_goes_again() {
    let writes = |o: &Own, at: usize, n: u8, who: [u8; 32], to: usize, acked: i64| {
        let conv = &hp_crypto::hash(&o.id(to))[..16];
        let c = o.d[at].store.conn();
        c.execute("INSERT OR IGNORE INTO conversation (conv_id, kind, peer_account_id) VALUES (?1, 1, ?2)", params![conv, &o.id(to)[..]]).unwrap();
        c.execute(
            "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state, acked) VALUES (?1, ?2, ?3, ?4, ?5, ?5, 1, x'00', 0, ?6)",
            params![conv, &[n; 8][..], &who[..], &o.d[at].id()[..], o.now as i64, acked],
        )
        .unwrap();
    };
    let acked = |o: &Own, at: usize| -> Vec<(u8, i64)> {
        let mut st = o.d[at].store.conn().prepare("SELECT message_id, acked FROM message ORDER BY message_id").unwrap();
        st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?[0], r.get(1)?))).unwrap().map(|r| r.unwrap()).collect()
    };
    let mut o = Own::new("bl-before", 3_500, 3, 2);
    let me = o.d[0].account.account_id;
    for who in [0, 1] {
        o.comes(0, who, None);
    }
    o.all_hear();
    for at in 0..3 {
        writes(&o, at, 1, me, 0, 0);
        writes(&o, at, 2, me, 0, 1); // acknowledged
        writes(&o, at, 3, o.id(0), 0, 0); // his own
        writes(&o, at, 4, me, 1, 0); // to somebody else
    }
    o.blocks(0, 0, false);
    // the third device hears nothing until he's back
    o.sends(0, 1, false);
    for at in [0, 1] {
        assert_eq!(acked(&o, at), [(1, 2), (2, 1), (3, 0), (4, 0)], "{at}");
    }
    assert_eq!(acked(&o, 2)[0], (1, 0));
    o.unblocks(0, 0);
    o.comes(0, 0, None);
    o.sends(0, 1, false);
    o.now += HOUR;
    for at in 0..3 {
        writes(&o, at, 5, me, 0, 0);
    }
    o.all_hear();
    // what added him came while he was blocked there: the repair brings it once more
    o.repairs();
    for at in 0..3 {
        assert_eq!(account::contact_state(&o.d[at].store, &o.id(0)).unwrap(), Some(false), "{at}: a contact again");
        assert_eq!(acked(&o, at), [(1, 2), (2, 1), (3, 0), (4, 0), (5, 0)], "{at}");
    }
}

/// The same with a block that a newer backup brings to a device in a restore: what was written on it before the
/// block is given up, and what came after it is not.
#[test]
fn a_block_from_a_backup_gives_up_what_was_written_before_it() {
    let mut o = Own::new("bl-before-r", 3_510, 1, 1);
    o.comes(0, 0, None);
    let copy = |o: &Own| contents_v2(&o.d[0].store, &o.d[0].account, o.now / 1000, o.d[0].id(), o.now).unwrap();
    let without = copy(&o);
    o.now += HOUR;
    o.blocks(0, 0, false);
    let blocked = o.now;
    let with = copy(&o);
    let words = o.d[0].account.phrase(&o.d[0].store, &mut o.vault, &mut NoAuth).unwrap();
    let mut rng = TestRng::seeded(3_511);
    let dir = tmpdir("bl-before-r2");
    let mut vault = InMemoryVault::new(&mut rng);
    let (mut store, account) = Account::restore(&dir, words.expose_secret(), &mut vault, &mut NoAuth, &mut rng, o.now, "R").unwrap();
    account::replace_restore_v2(&mut store, &account, None, &without, o.now, &mut rng).unwrap();
    let conv = &hp_crypto::hash(&o.id(0))[..16];
    store.conn().execute("INSERT OR IGNORE INTO conversation (conv_id, kind, peer_account_id) VALUES (?1, 1, ?2)", params![conv, &o.id(0)[..]]).unwrap();
    for (n, at) in [(1u8, blocked - HOUR / 2), (2, blocked + HOUR)] {
        store
            .conn()
            .execute(
                "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state, acked) VALUES (?1, ?2, ?3, ?4, ?5, ?5, 1, x'00', 0, 0)",
                params![conv, &[n; 8][..], &account.account_id[..], &account.device.device_id[..], at as i64],
            )
            .unwrap();
    }
    account::replace_restore_v2(&mut store, &account, None, &with, o.now + 2 * HOUR, &mut rng).unwrap();
    assert_eq!(account::contact_state(&store, &o.id(0)).unwrap(), None);
    let acked: Vec<i64> = {
        let mut st = store.conn().prepare("SELECT acked FROM message ORDER BY message_id").unwrap();
        st.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
    };
    assert_eq!(acked, [2, 0]);
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

/// One device removes him while another blocks him, and they hear of each other in either order: the
/// removal takes nothing out of the block.
#[test]
fn a_removal_beside_a_block_saves_no_key() {
    for removal_first in [false, true] {
        let mut o = Own::new(&format!("bl-beside-{removal_first}"), 3_400, 2, 1);
        let (toms, way) = o.shares(0, InviteKeyKind::Given);
        o.all_hear();
        o.comes(0, 0, Some(way));
        o.all_hear();
        if removal_first {
            o.removes(0, 0);
            o.blocks(1, 0, false);
            o.sends(0, 1, false);
        } else {
            o.blocks(1, 0, false);
            o.removes(0, 0);
            o.sends(1, 0, false);
        }
        o.all_hear();
        assert_eq!(o.dead(&toms), [true; 2], "removal first: {removal_first}");
        assert!(o.same());
    }
}

/// Two devices let the same account in by two keys at once. After one round both know both, and a
/// block closes both.
#[test]
fn two_ways_at_once_are_both_known_and_both_die() {
    let mut o = Own::new("bl-two", 3_500, 2, 1);
    let (one, way_one) = o.shares(0, InviteKeyKind::Given);
    let (two, way_two) = o.shares(1, InviteKeyKind::Given);
    o.all_hear();
    o.comes(0, 0, Some(way_one));
    o.comes(1, 0, Some(way_two));
    for (a, b) in [(0, 1), (1, 0)] {
        o.sends(a, b, true);
    }
    o.round(0, 1);
    assert!(o.d.iter().all(|d| keys_of(&d.store, sync_kind::CAME).len() == 2));
    o.blocks(1, 0, false);
    o.all_hear();
    assert_eq!((o.dead(&one), o.dead(&two)), (vec![true; 2], vec![true; 2]));
}

/// 5 000 came by a key and were removed, and only the key keeps them: the newest stay, the same ones on
/// two devices that heard of them in different orders.
#[test]
fn of_those_that_only_a_key_keeps_the_newest_stay_alike_everywhere() {
    let mut o = Own::new("bl-many", 3_600, 2, 0);
    let (_, way) = o.shares(0, InviteKeyKind::Given);
    o.all_hear();
    const N: usize = 5_000;
    let maker = o.d[0].id();
    let base = o.now;
    // eleven of them came in one and the same millisecond, right where the cut is
    let cut = N - CAME_KEPT_MAX;
    let at = |i: usize| base + if i.abs_diff(cut) <= 5 { cut as u64 } else { i as u64 };
    let ops: Vec<SyncOp> = (0..N)
        .map(|i| {
            let who = hp_crypto::hash(&(i as u32).to_be_bytes());
            SyncOp { id: OpId { counter: 1_000 + i as u64, device_id: maker }, body: SyncBody::Came { account_id: who, at_ms: at(i), way } }
        })
        .collect();
    let peers = [o.d[1].id(), maker];
    for (to, peer) in [(0usize, peers[0]), (1, peers[1])] {
        // a fixed walk through all of them, another one for each device
        let step = [3usize, 1_237][to];
        let own = o.d[to].own();
        let Dev3 { store, mem, .. } = &mut o.d[to];
        for part in (0..N).collect::<Vec<_>>().chunks(500) {
            let done: Result<(), hp_identity::IdentityError> = store.transaction_with(|tx, sealer| {
                for i in part {
                    syncstore::apply_op(tx, sealer, &mut o.rng, &o.hk, &own, mem, Some(peer), &ops[(i * step + 17) % N], base + 10 * DAY)?;
                }
                Ok(())
            });
            done.unwrap();
        }
    }
    let left: Vec<BTreeSet<Vec<u8>>> = o.d.iter().map(|d| keys_of(&d.store, sync_kind::CAME).into_iter().collect()).collect();
    let mut want: Vec<(u64, Vec<u8>)> = ops.iter().enumerate().map(|(i, op)| (at(i), whole_op_key(op).unwrap())).collect();
    want.sort();
    let want: BTreeSet<Vec<u8>> = want.split_off(N - CAME_KEPT_MAX).into_iter().map(|w| w.1).collect();
    assert_eq!((left[0].len(), left[0] == want, left[1] == want), (CAME_KEPT_MAX, true, true));
}

/// The end of a block by somebody else is heard on one device, and the notice of it later on another
/// that was away: only the end is left. A new block of theirs is another one.
#[test]
fn a_notice_that_is_heard_after_its_end_tells_nothing() {
    let mut o = Own::new("bl-notice", 3_700, 3, 1);
    let who = o.id(0);
    let says = |o: &mut Own, at: usize, s: u8, stands: bool| {
        o.now += 1_000;
        let Dev3 { store, account, .. } = &mut o.d[at];
        blockstore::blocked_by(store, account, &who, &[s; 8], stands.then(|| SecretKey32::from_bytes([s; 32])), o.now, &mut o.rng).unwrap()
    };
    let standing = |o: &Own| -> Vec<Vec<u8>> { o.d.iter().map(|d| blockstore::blocked_by_whom(&d.store).unwrap().iter().map(|b| b.s_id[0]).collect()).collect() };
    assert!(says(&mut o, 0, 1, true) && !says(&mut o, 0, 1, true));
    o.sends(0, 1, false);
    assert_eq!(standing(&o), [vec![1], vec![1], vec![]]);
    assert!(says(&mut o, 0, 1, false));
    o.sends(0, 1, false);
    o.sends(0, 2, true);
    assert!(!says(&mut o, 1, 1, true), "its end is known here");
    // the third was away for all of it, and hears the notice only now
    assert!(says(&mut o, 2, 1, true));
    assert_eq!(standing(&o), [vec![], vec![], vec![1]]);
    o.sends(2, 0, false);
    assert_eq!(standing(&o)[0], [0u8; 0]);
    o.repairs();
    assert_eq!(standing(&o), vec![Vec::<u8>::new(); 3]);
    assert!(says(&mut o, 1, 2, true));
    o.all_hear();
    assert_eq!(standing(&o), vec![vec![2]; 3]);
}

/// A copy of the link is one on every own device: they listen where its tag says, read its key, and
/// carry the same list behind the link. No copy has a number that is known already.
#[test]
fn every_own_device_reads_every_copy() {
    let mut o = Own::new("bl-copy", 3_800, 2, 0);
    let mut numbers = BTreeSet::new();
    let mut links = Vec::new();
    for i in 0..12 {
        let kind = [InviteKeyKind::Given, InviteKeyKind::Public][i % 2];
        let (link, way) = o.shares(i / 2 % 2, kind);
        let (Way::Given { number } | Way::Public { number }) = way else { panic!() };
        assert!(numbers.insert(number & ((1 << 30) - 1)));
        links.push((link, kind));
        o.all_hear();
    }
    let tags: Vec<_> = o.d.iter().map(|d| account::copy_tags(&d.store, link_on(&d.store)).unwrap().unwrap()).collect();
    assert_eq!(tags[0], tags[1]);
    for (link, kind) in &links {
        let word = link.word.as_ref().unwrap();
        assert!(tags[0].contains(&word.tag));
        for d in &o.d {
            assert_eq!(matches!(key_on(&d.store, link).way(), DoorWay::Public(_)), *kind == InviteKeyKind::Public);
        }
    }
    // another personal link of the same user has other keys
    let first = &o.d[0];
    let other = SecretBytes::from_array([9; 32]);
    assert!(InviteKey::read(&other, &links[0].0.word.as_ref().unwrap().word.word).is_none());
    // one list, made up by the one that made the link
    assert_eq!(keys_of(&first.store, sync_kind::DOOR_LIST).len(), 1);
    assert_eq!(blockstore::door_places(&first.store).unwrap(), blockstore::door_places(&o.d[1].store).unwrap());
    let shared = |d: &Dev3| keys_of(&d.store, sync_kind::LINK_SHARED).len();
    assert_eq!((shared(first), shared(&o.d[1])), (13, 13), "with the link's first copy");
}

/// The next number that would be drawn is one that somebody came by, on a copy of an earlier link and of
/// the other kind: it's passed over.
#[test]
fn a_number_that_somebody_came_by_is_drawn_again() {
    struct Says(Vec<u32>, TestRng);
    impl rand_core::TryRng for Says {
        type Error = core::convert::Infallible;
        fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
            Ok(self.1.next_u32())
        }
        fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
            Ok(self.1.next_u64())
        }
        fn try_fill_bytes(&mut self, b: &mut [u8]) -> Result<(), Self::Error> {
            match (b.len(), self.0.is_empty()) {
                // a number is the upper 30 bits of what is drawn
                (4, false) => b.copy_from_slice(&(self.0.remove(0) << 2).to_be_bytes()),
                _ => self.1.fill_bytes(b),
            }
            Ok(())
        }
    }
    impl rand_core::TryCryptoRng for Says {}
    let mut o = Own::new("bl-number", 3_900, 1, 1);
    o.comes(0, 0, Some(Way::Public { number: 1 << 30 | 0x0ABC_DEF0 }));
    let now = o.now;
    let Dev3 { store, account, .. } = &mut o.d[0];
    let mut rng = Says(vec![0x0ABC_DEF0, 0x0ABC_DEF1], TestRng::seeded(3_950));
    let link = account::share_link(store, account, link_on(store), &LinkCopy::default(), now, &mut rng).unwrap();
    assert_eq!(key_on(store, &link).number(), 0x0ABC_DEF1);
    let mut rng = Says(vec![0x0ABC_DEF1, 0x0ABC_DEF0, 0x0ABC_DEF2], TestRng::seeded(3_951));
    let public = LinkCopy { kind: InviteKeyKind::Public, ..Default::default() };
    let link = account::share_link(store, account, link_on(store), &public, now, &mut rng).unwrap();
    assert_eq!(key_on(store, &link).number(), 0x0ABC_DEF2);
}

/// A contact's device says its marks: heard at once, then once a day at most; nothing for a stranger;
/// and they are there when the contact is blocked, on every device.
#[test]
fn marks_are_heard_once_a_day_and_outlive_the_contact() {
    let mut o = Own::new("bl-marks", 4_000, 2, 2);
    o.comes(0, 0, None);
    o.all_hear();
    let (tom, stranger) = (o.id(0), o.id(1));
    let says = |o: &mut Own, at: usize, who: [u8; 32], m: u8, now: u64| {
        let Dev3 { store, account, .. } = &mut o.d[at];
        blockstore::note_marks(store, account, &who, &[7; 16], Marks::new(vec![[m; 8]]).unwrap(), now, &mut o.rng).unwrap()
    };
    let t = o.now;
    assert!(says(&mut o, 0, tom, 1, t) && !says(&mut o, 0, tom, 1, t + 2 * DAY), "the same ones are no news");
    assert!(!says(&mut o, 0, tom, 2, t + DAY - 1) && says(&mut o, 0, tom, 2, t + DAY));
    assert!(!says(&mut o, 0, stranger, 3, t));
    o.now = t + DAY;
    o.blocks(1, 0, false);
    o.all_hear();
    for d in &o.d {
        assert_eq!(blockstore::marks_of(&d.store, &tom).unwrap(), BTreeSet::from([[2; 8]]));
        assert_eq!(account::contact_state(&d.store, &tom).unwrap(), None);
    }
}

/// What the ops of a whole history say, worked out from nothing but them.
#[derive(Default)]
struct Said {
    ops: BTreeMap<(OpId, u8), SyncOp>,
}

impl Said {
    /// Notes what `d` holds of the kinds that the door is worked out from.
    fn hears(&mut self, d: &Dev3) {
        for kind in [sync_kind::BLOCK, sync_kind::UNBLOCK, sync_kind::CAME, sync_kind::DOOR_OPENED] {
            for key in keys_of(&d.store, kind) {
                let op = syncstore::rebuild(&d.store, kind, &key).unwrap().unwrap();
                self.ops.entry((op.id, kind)).or_insert(op);
            }
        }
    }

    fn door(&self, now: u64) -> Door {
        let undone: BTreeSet<OpId> = self.ops.values().filter_map(|o| if let SyncBody::Unblock { undoes, .. } = &o.body { Some(*undoes) } else { None }).collect();
        let (mut came, mut blocked, mut opened) = (vec![], vec![], vec![]);
        for op in self.ops.values() {
            match &op.body {
                SyncBody::Block(b) if !undone.contains(&op.id) => blocked.push(Blocked { id: op.id, at_ms: b.blocked_ms, who: b.account_id, again: b.again }),
                SyncBody::Came { account_id, at_ms, way } => {
                    let n = (1 << 30) - 1;
                    let way = match way {
                        Way::Given { number } => DoorWay::Given(number & n),
                        Way::Public { number } => DoorWay::Public(number & n),
                        Way::Group { group } => DoorWay::Group(*group),
                        Way::Friend { friend, .. } => DoorWay::Friend(*friend),
                    };
                    came.push(Came { id: op.id, at_ms: *at_ms, who: *account_id, way });
                }
                SyncBody::DoorOpened { group, .. } => opened.push(Opened { id: op.id, group: (*group != [0; 32]).then_some(*group) }),
                _ => {}
            }
        }
        came.retain(|c| blocked.iter().any(|b| b.who == c.who));
        Door::work_out(&came, &blocked, &opened, now)
    }
}

/// Three devices do whatever people do, hear of each other in any order, some of it twice and some never,
/// and repair it now and then: they hold the same rows, and each has the door that the whole history
/// says.
fn a_long_history(name: &str, seed: u64) {
    let mut o = Own::new(name, seed, 3, 5);
    let mut r = TestRng::seeded(seed + 7);
    let mut said = Said::default();
    let mut ways = Vec::new();
    for i in 0..4 {
        ways.push(o.shares(i % 3, [InviteKeyKind::Given, InviteKeyKind::Public][i % 2]).1);
    }
    o.all_hear();
    let (mut shut, mut blocks) = (0, 0);
    for step in 1..=160u32 {
        let (at, who) = (r.next_u32() as usize % 3, r.next_u32() as usize % 5);
        let id = o.id(who);
        let is = |o: &Own| (account::contact_state(&o.d[at].store, &id).unwrap().is_some(), account::blocked(&o.d[at].store, &id).unwrap());
        match (r.next_u32() % 9, is(&o)) {
            (0..=3, (false, false)) => {
                let way = match r.next_u32() % 7 {
                    n @ 0..=3 => Some(ways[n as usize]),
                    4 => Some(Way::Friend { friend: o.id((who + 1) % 5), day: 20_000 + step, n: 3, named: false }),
                    5 => Some(Way::Group { group: [7; 32] }),
                    _ => None,
                };
                o.comes(at, who, way);
            }
            (0 | 1, (true, false)) => o.removes(at, who),
            (2..=4, (_, false)) => {
                o.blocks(at, who, !r.next_u32().is_multiple_of(3));
                blocks += 1;
            }
            (4 | 5, (_, true)) => o.unblocks(at, who),
            (6, _) if r.next_u32().is_multiple_of(3) => {
                let group = r.next_u32().is_multiple_of(2).then_some([7; 32]);
                let Dev3 { store, account, .. } = &mut o.d[at];
                blockstore::open_door(store, account, group, o.now, &mut o.rng).unwrap();
            }
            _ => {}
        }
        for d in &o.d {
            said.hears(d);
        }
        o.now += [1_000, HOUR, 7 * HOUR, 2 * DAY][r.next_u32() as usize % 4];
        // some of it goes, in any direction, and one in four is lost
        let to = (at + 1 + r.next_u32() as usize % 2) % 3;
        if r.next_u32().is_multiple_of(2) {
            let twice = syncstore::waiting(&o.d[at].store, &o.d[to].id()).unwrap();
            o.sends(at, to, r.next_u32().is_multiple_of(4));
            if r.next_u32().is_multiple_of(3) {
                let peer = o.d[at].id();
                for op in twice.into_iter().rev().filter_map(|w| w.op) {
                    o.hears(to, peer, &op);
                }
            }
        }
        if step % 16 != 0 {
            continue;
        }
        o.repairs();
        for back in [0, 6 * HOUR, DAY, 3 * DAY, 9 * DAY] {
            // a device whose clock is that much behind has the same door as one that is on time then
            let whole = said.door(o.now - back);
            shut += u32::from(whole.opens_at().is_some());
            for (n, d) in o.d.iter().enumerate() {
                assert_eq!(blockstore::door(&d.store, o.now - back).unwrap(), whole, "{name}, step {step}, device {n}, {back} ms behind");
            }
        }
        for (n, d) in o.d.iter().enumerate() {
            for kind in [sync_kind::BLOCK, sync_kind::UNBLOCK, sync_kind::CAME] {
                assert_eq!(keys_of(&d.store, kind), keys_of(&o.d[0].store, kind), "{name}, step {step}, device {n}, kind {kind}");
            }
        }
        for (a, b) in o.pairs() {
            o.sends(a, b, false);
            o.sends(b, a, false);
        }
    }
    println!("{name}: {blocks} blocks, shut at {shut} of 50 looks");
    assert!(blocks >= 8 && shut >= 3, "{name}: {blocks} blocks, shut at {shut} of 50 looks: too few to mean anything");
}

#[test]
fn three_devices_hold_the_same_door_1() {
    a_long_history("bl-any-1", 5_000);
}

#[test]
fn three_devices_hold_the_same_door_2() {
    a_long_history("bl-any-2", 5_200);
}

#[test]
fn three_devices_hold_the_same_door_3() {
    a_long_history("bl-any-3", 5_400);
}
