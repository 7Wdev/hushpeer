//! The restore from version 2 backups as a whole (M5a §6.1, §6.3 step 1): the sync clock after
//! it, a store the user has already changed, a newer blob, and the version 1 copy.

mod common;

use common::*;
use hp_crypto::test_rng::TestRng;
use hp_crypto::SecretBytes;
use hp_identity::backup::{contents_v2, V2Restore};
use hp_identity::invite::InviteSecrets;
use hp_identity::manifest::verify_manifest;
use hp_identity::syncstore::OwnDevices;
use hp_identity::{account, restore, syncstore, Account, IdentityError};
use hp_platform::{InMemoryVault, NoAuth};
use hp_store::{sql::params, Store};
use hp_wire::backup::{AccountBackupV2, BackupBlock, BackupContact, BackupInvitePrekey};
use hp_wire::consts::SYNC_COUNTER_MAX;
use hp_wire::devrecord::{InviteRow, MailboxOwn, Setting, UserText};
use hp_wire::sync::{OpId, SyncBody};
use hp_wire::SecretKey32;

/// A device made from `from`'s words at `now`, as `RestoreAccount` makes it.
fn restored(name: &str, seed: u64, from: &mut Node, now: u64) -> Node {
    let words = from.account.phrase(&from.store, &mut from.vault, &mut NoAuth).unwrap();
    let mut rng = TestRng::seeded(seed);
    let dir = tmpdir(name);
    let mut vault = InMemoryVault::new(&mut rng);
    let (store, account) = Account::restore(&dir, words.expose_secret(), &mut vault, &mut NoAuth, &mut rng, now, "R").unwrap();
    Node { dir, vault, store, account, rng }
}

const NOW: u64 = T0 + 9_000_000;

#[test]
fn a_restored_device_posts_above_the_blob_it_came_from() {
    let mut e = Node::new("rm-clock-e", 700);
    for seq in [500, NOW / 1000 + 5_000] {
        let b = contents_v2(&e.store, &e.account, seq, e.account.device.device_id, T0).unwrap();
        let mut r = restored("rm-clock-r", 701, &mut e, NOW);
        let keys = r.account.aik(&r.store, &mut r.vault, &mut NoAuth).unwrap();
        account::restore_v2(&mut r.store, &r.account, &keys, &b, NOW, &mut r.rng).unwrap();
        let c = syncstore::clock(r.store.conn()).unwrap().counter();
        assert_eq!(c, seq.max(NOW / 1000), "max(seq, now_s)");
    }
}

#[test]
fn a_restored_devices_first_set_is_above_any_a_contact_holds() {
    let mut e = Node::new("rm-set-e", 702);
    let r = restored("rm-set-r", 703, &mut e, NOW);
    assert_eq!(account::own_aks(&r.store, &r.account).unwrap().aks_version, NOW / 1000, "M1a A2: from now_s, not 1");
    assert_eq!(account::own_aks(&e.store, &e.account).unwrap().aks_version, 1, "a new account still starts at 1");
}

// ------------------------------------------------------------------------------ the merge

/// The seed of reusable invite `n`, and its tag.
fn invite_seed(n: u8) -> ([u8; 32], [u8; 8]) {
    let s = [n; 32];
    (s, InviteSecrets::derive(&SecretBytes::from_array(s)).invite_tag)
}

/// What a blob says, by small numbers: contacts, blocks, mailboxes (slot, account), invites
/// (seed, label), settings.
#[derive(Clone, Default)]
struct Says {
    seq: u64,
    week: u32,
    contacts: Vec<u8>,
    nick: &'static str,
    verified: Vec<u8>,
    blocks: Vec<u8>,
    mailboxes: Vec<(u8, u8)>,
    invites: Vec<(u8, &'static str)>,
    settings: Vec<Setting>,
    floor: u64,
}

const WEEK: u32 = 2_917;

fn blob(s: &Says, rng: &mut TestRng) -> AccountBackupV2 {
    let contacts = s
        .contacts
        .iter()
        .map(|n| BackupContact {
            account_id: [*n; 32],
            name: UserText(b"Name".to_vec()),
            nickname: UserText(s.nick.as_bytes().to_vec()),
            verified: s.verified.contains(n),
            aks: hp_identity::aks::generate(10 + s.seq, 1, 100, true, 0, rng).set,
            device_ids: vec![[*n; 16]],
            reintro_secret: Some(SecretKey32::from_bytes([*n + 100; 32])),
            unanswered: false,
        })
        .collect();
    let invites = s
        .invites
        .iter()
        .map(|(n, label)| InviteRow {
            invite_tag: invite_seed(*n).1,
            kind: 2,
            seed: SecretKey32::from_bytes(invite_seed(*n).0),
            access_key: None,
            label: UserText(label.as_bytes().to_vec()),
            created_ms: 5,
            expiry_min: 0,
            state: 1,
            min_work: hp_wire::consts::REQUEST_WORK_BASE,
            creator_device_id: [4; 16],
            key_secret: Some(SecretKey32::from_bytes([*n + 1; 32])),
        })
        .collect();
    let invite_prekeys = s
        .invites
        .iter()
        .map(|(n, _)| BackupInvitePrekey { invite_tag: invite_seed(*n).1, prekey_id: s.seq as u32, created_s: 1_000, seed: SecretKey32::from_bytes([*n ^ 0x55; 32]), superseded_ms: None, delete_after_ms: None })
        .collect();
    AccountBackupV2 {
        seq: s.seq,
        seq_device: [4; 16],
        made_week: s.week,
        own_aks: hp_identity::aks::generate(100 + s.seq, 1, 200, true, s.mailboxes.len(), rng),
        contacts,
        blocks: blocks_of(&s.blocks),
        mailboxes: s.mailboxes.iter().map(|(slot, n)| MailboxOwn { slot: *slot, account_id: [*n; 32], key: SecretKey32::from_bytes([*n + 60; 32]), state: 2, asked_ms: 1, listen_until_epoch: None }).collect(),
        invites,
        invite_prekeys,
        settings: s.settings.clone(),
        manifest_floor: s.floor,
        left_out: 0,
        ops: vec![],
    }
}

/// The lost device blocked each of them once, account `n` with its op `n`.
fn blocks_of(accounts: &[u8]) -> Vec<BackupBlock> {
    let mut v: Vec<BackupBlock> = accounts
        .iter()
        .map(|n| BackupBlock { id: OpId { counter: u64::from(*n), device_id: [4; 16] }, account_id: [*n; 32], blocked_ms: 55, source: 1, again: false, secret: SecretKey32::from_bytes([*n + 2; 32]) })
        .collect();
    v.sort_by_key(BackupBlock::order);
    v
}

/// The store in the same small numbers.
#[derive(Debug, PartialEq, Eq)]
struct Holds {
    contacts: Vec<(u8, Option<String>, bool)>,
    blocks: Vec<u8>,
    mailboxes: Vec<(u8, u8)>,
    /// Tag, label and state of each reusable invite.
    invites: Vec<([u8; 8], Option<String>, i64)>,
    settings: Vec<(String, Vec<u8>)>,
}

fn holds(s: &Store) -> Holds {
    fn rows<T>(s: &Store, sql: &str, f: impl FnMut(&hp_store::sql::Row<'_>) -> Result<T, hp_store::sql::Error>) -> Vec<T> {
        s.conn().prepare(sql).unwrap().query_map([], f).unwrap().map(Result::unwrap).collect()
    }
    let first = |r: &hp_store::sql::Row<'_>, i: usize| r.get::<_, Vec<u8>>(i).map(|v| v[0]);
    Holds {
        contacts: rows(s, "SELECT account_id, nickname, verified FROM contact ORDER BY account_id", |r| Ok((first(r, 0)?, r.get(1)?, r.get::<_, i64>(2)? != 0))),
        blocks: rows(s, "SELECT account_id FROM blocklist ORDER BY account_id", |r| first(r, 0)),
        mailboxes: rows(s, "SELECT slot, account_id FROM mailbox_own ORDER BY slot", |r| Ok((r.get(0)?, first(r, 1)?))),
        invites: rows(s, "SELECT invite_tag, label, state FROM invite WHERE kind = 2 ORDER BY invite_id", |r| Ok((r.get::<_, Vec<u8>>(0)?.try_into().unwrap(), r.get(1)?, r.get(2)?))),
        settings: rows(s, "SELECT key, value FROM settings ORDER BY key", |r| Ok((r.get(0)?, r.get(1)?))),
    }
}

impl Holds {
    fn ids(&self) -> Vec<u8> {
        self.contacts.iter().map(|c| c.0).collect()
    }
    fn nick(&self, n: u8) -> Option<String> {
        self.contacts.iter().find(|c| c.0 == n).unwrap().1.clone()
    }
    fn open_invites(&self) -> Vec<Option<String>> {
        self.invites.iter().filter(|i| i.2 == 1).map(|i| i.1.clone()).collect()
    }
}

/// A restored device whose search runs.
fn searching(name: &str, seed: u64) -> Node {
    let mut e = Node::new(&format!("{name}-e"), seed);
    restored(&format!("{name}-r"), seed + 1, &mut e, NOW)
}

/// Applies a blob without the AIK: the restored device's manifest is above these floors.
fn replace(r: &mut Node, s: &Says, at: u64) -> account::RestoredV2 {
    let b = blob(s, &mut r.rng);
    assert!(!restore::needs_manifest(&r.store, &r.account, &b).unwrap());
    account::replace_restore_v2(&mut r.store, &r.account, None, &b, at, &mut r.rng).unwrap()
}

fn unblock(r: &mut Node, n: u8, at: u64) {
    syncstore::unblock_with_op(&mut r.store, None, &r.account, &[n; 32], at, &mut r.rng).unwrap();
}

fn block(r: &mut Node, n: u8, at: u64) {
    syncstore::block_with_op(&mut r.store, None, &r.account, &[n; 32], 1, at, &mut r.rng).unwrap();
}

/// As a contact removed by the user: `ContactRemoved` applied here.
fn remove(r: &mut Node, n: u8, at: u64) {
    let own = OwnDevices::load(&r.store, &r.account).unwrap();
    let hk = syncstore::hash_key(&r.store).unwrap().unwrap();
    syncstore::make_op(&mut r.store, &hk, &own, SyncBody::ContactRemoved { account_id: [n; 32] }, at, &mut r.rng).unwrap();
}

fn add(r: &mut Node, n: u8, at: u64) {
    let set = hp_identity::aks::generate(3, 1, 100, true, 0, &mut r.rng).set;
    account::add_contact(&mut r.store, &[n; 32], "New", &set, at, &mut r.rng).unwrap();
}

fn first() -> Says {
    Says {
        seq: 10,
        week: WEEK,
        contacts: vec![1, 2, 3, 4],
        nick: "old",
        verified: vec![],
        blocks: vec![20, 21],
        mailboxes: vec![(0, 1), (1, 2)],
        invites: vec![(41, "club"), (42, "shop")],
        settings: vec![Setting::ReadReceipts(true), Setting::LinkPreviews(true)],
        floor: 1,
    }
}

/// The lost device after the first blob: 2 removed, 5 added, 21 unblocked, 3 blocked, a mailbox and
/// an invite replaced, a setting changed.
fn second() -> Says {
    Says {
        seq: 11,
        contacts: vec![1, 4, 5],
        nick: "new",
        blocks: vec![20, 3],
        mailboxes: vec![(0, 1), (2, 5)],
        invites: vec![(41, "team"), (43, "desk")],
        settings: vec![Setting::ReadReceipts(false)],
        ..first()
    }
}

#[test]
fn a_newer_blob_replaces_the_restore_whole() {
    let mut r = searching("rm-whole", 710);
    replace(&mut r, &first(), NOW);
    assert_eq!(holds(&r.store).ids(), vec![1, 2, 3, 4]);
    let before = account::own_aks(&r.store, &r.account).unwrap();
    let out = replace(&mut r, &second(), NOW + 1);
    let h = holds(&r.store);
    assert_eq!(h.ids(), vec![1, 4, 5], "removed, blocked and added there");
    assert_eq!(h.nick(1).as_deref(), Some("new"));
    assert_eq!(h.blocks, vec![3, 20], "an unblock there wins too");
    assert_eq!(h.mailboxes, vec![(0, 1), (2, 5)]);
    assert_eq!(h.open_invites(), vec![Some("team".into()), Some("desk".into())]);
    // (the next choice of mailboxes is a day after the ones that came)
    assert_eq!(h.settings, vec![("mailbox_choice_ms".to_string(), (NOW + 1).to_be_bytes().to_vec()), ("read_receipts".to_string(), vec![0])]);
    assert_eq!(out.dropped, vec![[2; 32], [3; 32]]);
    assert_eq!(out.contacts.iter().map(|c| c.0[0]).collect::<Vec<_>>(), vec![1, 4, 5]);
    // a mailbox that goes with its contact gets no release; both new ones are asked
    assert_eq!((out.mailbox_releases.len(), out.mailbox_asks.len()), (0, 2));
    // a new own set above all; the blob's and this device's last are still listened on
    let now = account::own_aks(&r.store, &r.account).unwrap();
    assert!((now.manifest_version, now.aks_version) > (before.manifest_version, before.aks_version));
    assert_eq!(now.aks_version, out.aks.aks_version);
    for v in [110, 111, before.aks_version] {
        let until: Option<i64> = r.store.conn().query_row("SELECT listen_until_epoch FROM address_key_set WHERE account_id = ?1 AND aks_version = ?2", hp_store::sql::params![&r.account.account_id[..], v as i64], |x| x.get(0)).unwrap();
        assert!(until.is_some(), "version {v}");
    }
    // contacts that hold this device's last set are sent the new one
    assert_eq!(account::unsent_aks(&mut r.store, &r.account).unwrap().unwrap().aks_version, now.aks_version);
    // the session state of a contact that went goes
    let left: i64 = r.store.conn().query_row("SELECT count(*) FROM address_key_set WHERE account_id IN (?1, ?2)", hp_store::sql::params![&[2u8; 32][..], &[3u8; 32][..]], |x| x.get(0)).unwrap();
    assert_eq!(left, 0);
}

#[test]
fn a_mailbox_the_newer_blob_dropped_is_released_and_still_listened_on() {
    let mut r = searching("rm-mbox", 712);
    replace(&mut r, &first(), NOW);
    let key = account::own_aks(&r.store, &r.account).unwrap().mbox_keys[1].expose_secret().to_owned();
    let out = replace(&mut r, &Says { seq: 11, mailboxes: vec![(0, 1)], ..first() }, NOW + 1);
    assert_eq!(out.mailbox_releases, vec![(1, [2; 32])]);
    let held = account::held_mailbox_keys(&r.store, hp_identity::aks::tag_epoch(NOW)).unwrap();
    assert!(held.listen.iter().any(|k| k.expose_secret() == &key), "it keeps what it holds");
}

/// What the user does between two blobs, and what holds afterwards.
fn users_changes(r: &mut Node, at: u64) {
    unblock(r, 20, at);
    block(r, 1, at);
    remove(r, 4, at);
    add(r, 30, at);
    let c = r.store.conn();
    c.execute("UPDATE contact SET nickname = 'mine', verified = 1 WHERE account_id = ?1", [&[2u8; 32][..]]).unwrap();
    c.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('link_previews', x'00')", []).unwrap();
    let id: i64 = c.query_row("SELECT invite_id FROM invite WHERE label = 'shop'", [], |x| x.get(0)).unwrap();
    c.execute("UPDATE invite SET label = 'mine' WHERE label = 'club'", []).unwrap();
    account::revoke_invite(&mut r.store, id, at).unwrap();
}

fn users_changes_hold(r: &Node, what: &str) {
    let h = holds(&r.store);
    assert!(!h.blocks.contains(&20), "{what}: unblocked");
    assert!(h.blocks.contains(&1) && !h.ids().contains(&1), "{what}: blocked");
    assert!(!h.ids().contains(&4), "{what}: removed");
    assert!(h.ids().contains(&30), "{what}: added");
    assert_eq!(h.contacts.iter().find(|c| c.0 == 2), Some(&(2, Some("mine".into()), true)), "{what}: nickname and verified");
    assert!(h.settings.contains(&("link_previews".into(), vec![0])), "{what}: setting");
    assert!(h.invites.iter().any(|i| i.0 == invite_seed(42).1 && i.2 == 4), "{what}: revoked link");
    assert!(h.open_invites().contains(&Some("mine".into())), "{what}: label");
    assert!(!h.mailboxes.iter().any(|m| m.1 == 1), "{what}: a blocked contact is no mailbox");
}

#[test]
fn the_users_changes_stay_on_top_of_every_newer_blob() {
    let mut r = searching("rm-user", 714);
    replace(&mut r, &first(), NOW);
    users_changes(&mut r, NOW + 1);
    users_changes_hold(&r, "before");
    // the lost device changed nothing of it
    replace(&mut r, &Says { seq: 11, nick: "new", ..first() }, NOW + 2);
    users_changes_hold(&r, "same");
    assert_eq!(holds(&r.store).nick(3).as_deref(), Some("new"), "the rest follows the blob");
    // the lost device had done the same as the user
    let same = Says {
        seq: 12,
        contacts: vec![2, 3, 30],
        nick: "mine",
        verified: vec![2],
        blocks: vec![1, 21],
        mailboxes: vec![(1, 2)],
        invites: vec![(41, "mine")],
        settings: vec![Setting::ReadReceipts(true), Setting::LinkPreviews(false)],
        ..first()
    };
    replace(&mut r, &same, NOW + 3);
    users_changes_hold(&r, "agreeing");
    // and undid it again: what the user decided here still stands
    replace(&mut r, &Says { seq: 13, ..first() }, NOW + 4);
    users_changes_hold(&r, "after an agreeing one");
    assert_eq!(holds(&r.store).ids(), vec![2, 3, 30]);
}

#[test]
fn an_unblock_of_a_restored_block_holds_when_a_later_blob_has_the_block_again() {
    let mut r = searching("rm-noop", 716);
    replace(&mut r, &first(), NOW);
    unblock(&mut r, 21, NOW + 1);
    let ops: i64 = r.store.conn().query_row("SELECT count(*) FROM sync_lww WHERE kind IN (5, 6)", [], |x| x.get(0)).unwrap();
    assert_eq!(ops, 3, "the two blocks came as ops, and the unblock names one of them");
    // two blobs without it, then one that has it again
    replace(&mut r, &Says { seq: 11, blocks: vec![20], ..first() }, NOW + 2);
    replace(&mut r, &Says { seq: 12, ..first() }, NOW + 3);
    assert_eq!(holds(&r.store).blocks, vec![20]);
}

/// A block or a removal that made no sync op here still shows as a difference from the base, also
/// after a blob that agreed with it.
#[test]
fn a_block_and_a_removal_without_an_op_hold_too() {
    let mut r = searching("rm-raw", 717);
    replace(&mut r, &first(), NOW);
    account::block(&mut r.store, &[60; 32], 3, NOW + 1).unwrap();
    r.store.conn().execute("DELETE FROM contact WHERE account_id = ?1", [&[4u8; 32][..]]).unwrap();
    let agreeing = Says { seq: 12, contacts: vec![1, 2, 3], blocks: vec![20, 21, 60], ..first() };
    for (what, s) in [("against", Says { seq: 11, ..first() }), ("agreeing", agreeing), ("against again", Says { seq: 13, ..first() })] {
        replace(&mut r, &s, NOW + s.seq);
        let h = holds(&r.store);
        assert_eq!((h.ids(), h.blocks), (vec![1, 2, 3], vec![20, 21, 60]), "{what}");
    }
}

#[test]
fn a_store_the_user_changed_before_the_first_blob_is_restored_too() {
    let mut r = searching("rm-early", 718);
    add(&mut r, 30, NOW);
    add(&mut r, 1, NOW);
    block(&mut r, 2, NOW + 1);
    let mine = account::own_aks(&r.store, &r.account).unwrap().aks_version;
    r.store.conn().execute("INSERT INTO settings (key, value) VALUES ('read_receipts', x'00')", []).unwrap();
    let keys = r.account.aik(&r.store, &mut r.vault, &mut NoAuth).unwrap();
    let b = blob(&first(), &mut r.rng);
    assert!(matches!(account::begin_restore_v2(&mut r.store, &r.account, &keys, &b, NOW + 2, &mut r.rng), Err(IdentityError::InvalidInput(_))));
    let out = replace(&mut r, &first(), NOW + 2);
    let h = holds(&r.store);
    assert_eq!(h.ids(), vec![1, 3, 4, 30], "the backup's and the user's own");
    assert_eq!(h.blocks, vec![2, 20, 21]);
    assert_eq!(h.mailboxes, vec![(0, 1)], "2 is blocked");
    assert!(h.settings.contains(&("read_receipts".into(), vec![0])) && h.settings.contains(&("link_previews".into(), vec![1])));
    // contact 1 was made here: its row stays, its newest set wins
    assert_eq!(h.nick(1), None);
    assert_eq!(account::current_aks(&r.store, &[1; 32]).unwrap().unwrap().aks_version, 20);
    // the set contact 30 was sent is still listened on
    let until: Option<i64> = r.store.conn().query_row("SELECT listen_until_epoch FROM address_key_set WHERE account_id = ?1 AND aks_version = ?2", hp_store::sql::params![&r.account.account_id[..], mine as i64], |x| x.get(0)).unwrap();
    assert!(until.is_some());
    assert!(out.aks.aks_version > mine);
}

#[test]
fn what_the_user_undid_before_the_first_blob_stays_undone() {
    let mut r = searching("rm-undo", 719);
    add(&mut r, 3, NOW);
    remove(&mut r, 3, NOW + 1);
    // 21 is blocked and unblocked by the user; the blob blocks it
    block(&mut r, 21, NOW + 1);
    unblock(&mut r, 21, NOW + 2);
    for (seq, at) in [(10, NOW + 3), (11, NOW + 4)] {
        replace(&mut r, &Says { seq, ..first() }, at);
        let h = holds(&r.store);
        assert_eq!((h.ids(), h.blocks), (vec![1, 2, 4], vec![20]), "blob {seq}");
    }
    assert!(v1(&mut r, &[21], hp_identity::backup::week_of(NOW), NOW + 5).is_empty());
}

/// The app could not show the user that the account was blocked, so making the contact decided
/// nothing about the block (orch). An unblock does.
#[test]
fn a_blob_blocks_a_contact_the_user_made_since_unless_the_user_unblocked_it() {
    let mut r = searching("rm-made", 720);
    // before the first blob, which blocks 20
    add(&mut r, 20, NOW);
    let out = replace(&mut r, &first(), NOW + 1);
    let h = holds(&r.store);
    assert!(!h.ids().contains(&20) && h.blocks.contains(&20), "the block stays");
    // the app can tell: the contact is named, and its account is on the blocklist
    assert_eq!(out.dropped, vec![[20; 32]]);
    assert!(account::blocked(&r.store, &[20; 32]).unwrap());
    // between two blobs: 30 is blocked only by the second, 4 only no longer in it
    add(&mut r, 30, NOW + 2);
    let out = replace(&mut r, &Says { seq: 11, contacts: vec![1, 2, 3], blocks: vec![20, 21, 30], ..first() }, NOW + 3);
    assert_eq!(out.dropped, vec![[4; 32], [30; 32]]);
    assert_eq!([4, 30].map(|n| account::blocked(&r.store, &[n; 32]).unwrap()), [false, true]);
    // now the user knows of the block, undoes it and makes the contact again: that stands
    unblock(&mut r, 30, NOW + 4);
    add(&mut r, 30, NOW + 4);
    for seq in [12, 13] {
        let out = replace(&mut r, &Says { seq, blocks: vec![20, 21, 30], ..first() }, NOW + seq);
        let h = holds(&r.store);
        assert!(h.ids().contains(&30) && !h.blocks.contains(&30), "blob {seq}");
        assert!(out.dropped.is_empty());
    }
}

#[test]
fn a_higher_set_of_a_contact_here_is_not_lowered() {
    let mut r = searching("rm-aks", 722);
    replace(&mut r, &first(), NOW);
    let set = hp_identity::aks::generate(90, 1, 100, true, 0, &mut r.rng).set;
    account::add_contact(&mut r.store, &[1; 32], "Name", &set, NOW + 1, &mut r.rng).unwrap();
    replace(&mut r, &Says { seq: 11, ..first() }, NOW + 2);
    assert_eq!(account::current_aks(&r.store, &[1; 32]).unwrap().unwrap().aks_version, 90);
    assert_eq!(account::current_aks(&r.store, &[2; 32]).unwrap().unwrap().aks_version, 21, "the blob's, elsewhere");
}

#[test]
fn an_older_or_malformed_blob_changes_nothing() {
    let mut r = searching("rm-old", 724);
    replace(&mut r, &first(), NOW);
    let before = holds(&r.store);
    for seq in [0, 9, 10, SYNC_COUNTER_MAX] {
        let mut b = blob(&second(), &mut r.rng);
        b.seq = seq;
        assert!(account::replace_restore_v2(&mut r.store, &r.account, None, &b, NOW + 1, &mut r.rng).is_err(), "seq {seq}");
    }
    // the same counter from a greater device is newer
    let mut b = blob(&second(), &mut r.rng);
    (b.seq, b.seq_device) = (10, [3; 16]);
    assert!(account::replace_restore_v2(&mut r.store, &r.account, None, &b, NOW + 1, &mut r.rng).is_err());
    // an error in the transaction, after most of it was written, leaves nothing behind
    let mut b = blob(&second(), &mut r.rng);
    b.contacts[2].aks.effective_epoch = u64::MAX;
    let aks = account::own_aks(&r.store, &r.account).unwrap().aks_version;
    assert!(account::replace_restore_v2(&mut r.store, &r.account, None, &b, NOW + 1, &mut r.rng).is_err());
    assert_eq!(holds(&r.store), before);
    assert_eq!(account::own_aks(&r.store, &r.account).unwrap().aks_version, aks);
    assert_eq!(restore::state(&r.store).unwrap().unwrap().chosen, Some((10, [4; 16], WEEK)));
    let mut b = blob(&second(), &mut r.rng);
    (b.seq, b.seq_device) = (10, [5; 16]);
    account::replace_restore_v2(&mut r.store, &r.account, None, &b, NOW + 1, &mut r.rng).unwrap();
}

#[test]
fn a_blob_that_needs_a_manifest_waits_for_the_unlock() {
    let mut r = searching("rm-aik", 726);
    replace(&mut r, &first(), NOW);
    let before = holds(&r.store);
    let (m, _) = account::load_manifest(&r.store, &r.account.account_id).unwrap().unwrap();
    // at the very version, too: a second manifest with the same number would be a conflict
    for floor in [m.version, m.version + 50] {
        let b = blob(&Says { floor, ..second() }, &mut r.rng);
        assert!(restore::needs_manifest(&r.store, &r.account, &b).unwrap());
        assert!(matches!(account::replace_restore_v2(&mut r.store, &r.account, None, &b, NOW + 1, &mut r.rng), Err(IdentityError::NeedsUnlock)));
        assert_eq!(holds(&r.store), before, "no half state");
    }
    let b = blob(&Says { seq: 13, floor: m.version + 50, ..second() }, &mut r.rng);
    assert!(restore::keep_newer(&mut r.store, &b, &mut r.rng).unwrap());
    // an older one does not take its place, and applying one in between leaves it waiting
    let older = blob(&Says { seq: 12, ..second() }, &mut r.rng);
    assert!(!restore::keep_newer(&mut r.store, &older, &mut r.rng).unwrap());
    replace(&mut r, &Says { seq: 11, ..first() }, NOW + 2);
    let mut r = reopened(r);
    let kept = restore::state(&r.store).unwrap().unwrap().newer.expect("kept over a restart");
    assert_eq!(kept.seq, 13);
    let keys = r.account.aik(&r.store, &mut r.vault, &mut NoAuth).unwrap();
    let out = account::replace_restore_v2(&mut r.store, &r.account, Some(&keys), &kept, NOW + 3, &mut r.rng).unwrap();
    let got = verify_manifest(&out.manifest, Some(&r.account.account_id)).unwrap();
    assert!(got.version > m.version + 50);
    assert_eq!(out.aks.manifest_version, got.version);
    assert_eq!(holds(&r.store).ids(), vec![1, 4, 5]);
    assert!(restore::state(&r.store).unwrap().unwrap().newer.is_none());
}

fn reopened(mut r: Node) -> Node {
    let dir = r.dir.clone();
    // the directory stays: `Node`'s drop would delete it
    r.dir = dir.join("moved");
    let vault = std::mem::replace(&mut r.vault, InMemoryVault::new(&mut TestRng::seeded(1)));
    let rng = std::mem::replace(&mut r.rng, TestRng::seeded(2));
    drop(r);
    let mut vault = vault;
    let store = Store::open(&dir, &mut vault, &mut NoAuth).unwrap();
    let account = Account::load(&store).unwrap();
    Node { dir, vault, store, account, rng }
}

#[test]
fn a_restart_keeps_the_search_and_the_base() {
    let r = searching("rm-stop", 728);
    // before any blob
    let mut r = reopened(r);
    let st = restore::state(&r.store).unwrap().expect("the search goes on");
    assert_eq!((st.deadline_ms, st.chosen), (NOW + restore::RESTORE_SEARCH_MS, None));
    replace(&mut r, &first(), NOW);
    users_changes(&mut r, NOW + 1);
    // between two blobs
    let mut r = reopened(r);
    assert_eq!(restore::state(&r.store).unwrap().unwrap().chosen, Some((10, [4; 16], WEEK)));
    replace(&mut r, &Says { seq: 11, nick: "new", ..first() }, NOW + 2);
    users_changes_hold(&r, "after a restart");
    assert_eq!(holds(&r.store).nick(3).as_deref(), Some("new"));
    // the end
    restore::end_search(&mut r.store, NOW + 3, &mut r.rng).unwrap();
    assert!(restore::state(&r.store).unwrap().is_none());
    let b = blob(&Says { seq: 12, ..second() }, &mut r.rng);
    assert!(account::replace_restore_v2(&mut r.store, &r.account, None, &b, NOW + 4, &mut r.rng).is_err(), "the search is over");
    // a new account searches for nothing
    let n = Node::new("rm-stop-new", 730);
    assert!(restore::state(&n.store).unwrap().is_none());
}

#[test]
fn a_deadline_is_never_further_away_than_a_whole_search() {
    let whole = restore::RESTORE_SEARCH_MS;
    let mut r = searching("rm-late", 760);
    assert_eq!(restore::deadline(&mut r.store, NOW + 5).unwrap(), Some(NOW + whole), "as it was set");
    assert_eq!(restore::deadline(&mut r.store, NOW + 2 * whole).unwrap(), Some(NOW + whole), "one that has passed stays");
    // the clock is set back by a year
    let back = NOW - 365 * 86_400_000;
    assert_eq!(restore::deadline(&mut r.store, back).unwrap(), Some(back + whole));
    let mut r = reopened(r);
    assert_eq!(restore::state(&r.store).unwrap().unwrap().deadline_ms, back + whole, "and it is written");
    assert_eq!(restore::deadline(&mut r.store, back + 60_000).unwrap(), Some(back + whole), "not moved again");
    restore::end_search(&mut r.store, back, &mut r.rng).unwrap();
    assert_eq!(restore::deadline(&mut r.store, back).unwrap(), None);
}

#[test]
fn a_blob_that_waits_can_be_dropped_and_is_nothing_found() {
    let mut r = searching("rm-drop", 762);
    let found = |r: &Node| restore::state(&r.store).unwrap().unwrap().found();
    let b = blob(&first(), &mut r.rng);
    assert!(restore::keep_newer(&mut r.store, &b, &mut r.rng).unwrap());
    assert!(!found(&r), "it is not put in yet");
    restore::drop_newer(&mut r.store).unwrap();
    let st = restore::state(&r.store).unwrap().expect("the search goes on");
    assert!(st.newer.is_none());
    // another copy of it may come again
    assert!(restore::keep_newer(&mut r.store, &b, &mut r.rng).unwrap());
    replace(&mut r, &first(), NOW);
    assert!(found(&r));
    let mut r = searching("rm-drop1", 764);
    v1(&mut r, &[50], hp_identity::backup::week_of(NOW), NOW);
    assert!(found(&r));
}

#[test]
fn the_mailboxes_of_a_blob_are_asked_with_their_new_keys_also_after_a_stop() {
    let mut r = searching("rm-asks", 766);
    replace(&mut r, &first(), NOW);
    let mut r = reopened(r);
    let v = account::own_aks(&r.store, &r.account).unwrap().aks_version;
    let owed = account::set_owed(&r.store).unwrap();
    assert_eq!(owed.mailbox_asks, Some(v as i64));
    assert!(!account::mailbox_asks_now(&r.store).unwrap().is_empty());
    // a newer blob's set owes them in its place
    replace(&mut r, &second(), NOW + 1);
    let v2 = account::own_aks(&r.store, &r.account).unwrap().aks_version;
    assert!(v2 > v);
    assert_eq!(account::set_owed(&r.store).unwrap().mailbox_asks, Some(v2 as i64));
}

/// §6.3 step 3: every contact without a manifest here is owed the new set, by whichever blob it came,
/// until its manifest names its devices; and it is owed to nobody once the contact is gone. The rotation's
/// own way serves a contact whose manifest is here, and one that a join is with, whose device is known by
/// the invite: a debt to unknown devices would wait there for the next manifest and send the set again.
#[test]
fn a_blobs_contacts_are_owed_the_new_set() {
    let owed = |r: &Node| -> Vec<(u8, u8, i64)> {
        let mut st = r.store.conn().prepare("SELECT to_account, to_device, what FROM identity_due ORDER BY to_account").unwrap();
        st.query_map([], |x| Ok((x.get::<_, Vec<u8>>(0)?[0], x.get::<_, Vec<u8>>(1)?[0], x.get(2)?))).unwrap().map(|x| x.unwrap()).collect()
    };
    let mut r = searching("rm-owed", 768);
    r.store.conn().execute("INSERT INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, 'J', 'j', 0)", [&[77u8; 32][..]]).unwrap();
    r.store.conn().execute("INSERT INTO joining (inviter_account, link_sealed, reply_tag, state, created_ms) VALUES (?1, x'00', zeroblob(8), 4, 0)", [&[77u8; 32][..]]).unwrap();
    r.store.conn().execute("INSERT INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, 'M', 'm', 0)", [&[78u8; 32][..]]).unwrap();
    r.store.conn().execute("INSERT INTO manifest (account_id, version, bytes, hash, received_ms) VALUES (?1, 1, x'00', zeroblob(32), 0)", [&[78u8; 32][..]]).unwrap();
    let all = |s: &Says| -> Vec<(u8, u8, i64)> {
        let mut v: Vec<u8> = s.contacts.iter().filter(|c| !s.blocks.contains(c)).copied().collect();
        v.sort();
        v.into_iter().map(|c| (c, 0, 18)).collect()
    };
    replace(&mut r, &first(), NOW);
    assert_eq!(owed(&r), all(&first()));
    replace(&mut r, &second(), NOW + 1);
    assert_eq!(owed(&r), all(&second()));
    assert!([77, 78].iter().all(|n| holds(&r.store).ids().contains(n)), "both are still contacts");
}

// ---------------------------------------------------------------------- the version 1 copy

fn v1(r: &mut Node, blocks: &[u8], week: u32, at: u64) -> Vec<u8> {
    let ids: Vec<[u8; 32]> = blocks.iter().map(|n| [*n; 32]).collect();
    restore::add_v1_blocks(&mut r.store, &r.account, &ids, week, at).unwrap().iter().map(|a| a[0]).collect()
}

#[test]
fn a_v1_copys_blocks_go_again_with_a_blob_of_its_week_but_not_the_users() {
    let now_week = hp_identity::backup::week_of(NOW);
    let mut r = searching("rm-v1", 732);
    assert_eq!(v1(&mut r, &[50, 51, 52, 20], now_week - 1, NOW), vec![50, 51, 52, 20]);
    unblock(&mut r, 51, NOW + 1);
    block(&mut r, 52, NOW + 1);
    // the same week's blob does not know 50: it was unblocked there after the copy
    replace(&mut r, &Says { week: now_week - 1, ..first() }, NOW + 2);
    assert_eq!(holds(&r.store).blocks, vec![20, 21, 52], "50 out, 51 stays undone, 52 is the user's own");
    // the copies again: the same week adds nothing, a later one never what the user undid
    assert!(v1(&mut r, &[50, 51], now_week - 1, NOW + 3).is_empty());
    assert_eq!(v1(&mut r, &[50, 51], now_week, NOW + 3), vec![50]);
    // a copy from a week that has not come is not believed
    assert!(v1(&mut r, &[53], now_week + 1, NOW + 3).is_empty());
    // a newer blob of the earlier week keeps the later copy's block; one of its week does not
    replace(&mut r, &Says { seq: 11, week: now_week - 1, ..first() }, NOW + 4);
    assert_eq!(holds(&r.store).blocks, vec![20, 21, 50, 52]);
    replace(&mut r, &Says { seq: 12, week: now_week, ..first() }, NOW + 5);
    assert_eq!(holds(&r.store).blocks, vec![20, 21, 52]);
}

#[test]
fn a_later_v1_copy_blocks_a_contact_whoever_made_it() {
    let now_week = hp_identity::backup::week_of(NOW);
    let mut r = searching("rm-v1c", 734);
    replace(&mut r, &Says { week: now_week - 1, ..first() }, NOW);
    add(&mut r, 30, NOW + 1);
    // 21 is unblocked by the user and made a contact again: that is a decision about the block
    unblock(&mut r, 21, NOW + 1);
    add(&mut r, 21, NOW + 1);
    assert_eq!(v1(&mut r, &[2, 30, 21], now_week, NOW + 2), vec![2, 30]);
    let h = holds(&r.store);
    assert_eq!((h.ids(), h.blocks), (vec![1, 3, 4, 21], vec![2, 20, 30]));
    assert_eq!(h.mailboxes, vec![(0, 1)], "a blocked contact is no mailbox");
    // the keys they hold are rotated away
    assert!(account::rotation_tick(&mut r.store, &r.account, NOW + 3 + 3_600_000, &mut r.rng).unwrap().is_some());
}

// ------------------------------------------------------------------------ a second restore

/// The next post of `r`, as its `BackupPosted` op would order it.
fn next_post(r: &Node) -> AccountBackupV2 {
    let mut c = syncstore::clock(r.store.conn()).unwrap();
    let id = c.next(r.account.device.device_id).unwrap();
    contents_v2(&r.store, &r.account, id.counter, id.device_id, NOW + 1).unwrap()
}

#[test]
fn a_second_restore_picks_the_restored_devices_post_over_the_lost_ones() {
    let week = hp_identity::backup::week_of(NOW + 1);
    for (seed, seq, found) in [(740, 500, true), (743, 500, false), (746, NOW / 1000 + 77, true)] {
        let mut e = Node::new(&format!("rm-2nd-e{seed}"), seed);
        account::block(&mut e.store, &[9; 32], 1, T0).unwrap();
        let lost = contents_v2(&e.store, &e.account, seq, e.account.device.device_id, T0).unwrap();
        let mut r = restored(&format!("rm-2nd-r{seed}"), seed + 1, &mut e, NOW);
        if found {
            account::replace_restore_v2(&mut r.store, &r.account, None, &lost, NOW, &mut r.rng)
                .or_else(|e| {
                    assert!(matches!(e, IdentityError::NeedsUnlock));
                    let keys = r.account.aik(&r.store, &mut r.vault, &mut NoAuth)?;
                    account::replace_restore_v2(&mut r.store, &r.account, Some(&keys), &lost, NOW, &mut r.rng)
                })
                .unwrap();
            unblock(&mut r, 9, NOW + 1);
        }
        restore::end_search(&mut r.store, NOW + 1, &mut r.rng).unwrap();
        let mine = next_post(&r);
        // both are found by a third device, in either order
        for turn in [[&lost, &mine], [&mine, &lost]] {
            let mut pick = V2Restore::default();
            for b in turn {
                pick.offer(week, &b.encode().unwrap());
            }
            let best = pick.best().unwrap();
            assert_eq!(best.seq_device, r.account.device.device_id, "seq {seq}, found {found}");
            assert!(best.blocks.is_empty(), "no undone block comes back");
        }
    }
}

#[test]
fn a_clock_far_ahead_does_not_push_the_counter_past_what_others_take() {
    let mut e = Node::new("rm-far-e", 750);
    let far = 1_000 * 400 * 365 * 86_400_000u64 / 1_000;
    let mut r = restored("rm-far-r", 751, &mut e, far);
    restore::end_search(&mut r.store, far, &mut r.rng).unwrap();
    let c = syncstore::clock(r.store.conn()).unwrap().counter();
    assert_eq!(c, hp_wire::consts::SYNC_COUNTER_JUMP - 1);
}

/// The rows of `restored_device`, in the small numbers.
fn known_devices(r: &Node) -> Vec<(u8, Vec<u8>)> {
    let mut v: Vec<(u8, Vec<u8>)> = (1..=60u8).map(|n| (n, restore::restored_devices(&r.store, &[n; 32]).unwrap().iter().map(|d| d[0]).collect())).collect();
    v.retain(|(_, d)| !d.is_empty());
    let rows: i64 = r.store.conn().query_row("SELECT count(*) FROM restored_device", [], |x| x.get(0)).unwrap();
    assert_eq!(rows as usize, v.iter().map(|(_, d)| d.len()).sum::<usize>(), "no row of anyone else");
    v
}

/// §6.3 step 6: the devices of the contacts a blob brings are kept for the push, and are the newer
/// blob's once there is one. A contact the user made, or one that goes, has none.
#[test]
fn the_contacts_devices_are_kept_with_the_blob() {
    let one = |v: &[u8]| -> Vec<(u8, Vec<u8>)> { v.iter().map(|n| (*n, vec![*n])).collect() };
    let mut r = searching("rm-dev", 700);
    // made by the user since: not the blob's, whether or not the blob has it too
    add(&mut r, 4, NOW + 1);
    add(&mut r, 9, NOW + 1);
    replace(&mut r, &first(), NOW + 2);
    assert_eq!(known_devices(&r), one(&[1, 2, 3]));
    // 2 is gone from the newer one and 3 is blocked by it; 5 is new; 1 has two other devices now
    let mut b = blob(&second(), &mut r.rng);
    b.contacts[0].device_ids = vec![[71; 16], [72; 16]];
    assert_eq!(b.contacts[0].account_id, [1; 32], "control");
    account::replace_restore_v2(&mut r.store, &r.account, None, &b, NOW + 3, &mut r.rng).unwrap();
    assert_eq!(known_devices(&r), vec![(1, vec![71, 72]), (5, vec![5])]);
    // a push that ended: this contact's go, the others stay
    restore::forget_restored_devices(&mut r.store, &[1; 32]).unwrap();
    assert_eq!(known_devices(&r), one(&[5]));
}

/// They go with the contact, at a removal and at a block by whatever way it comes, and all of them
/// when `RESTORE_BEACON_HOLD` has passed, by the daily upkeep.
#[test]
fn the_contacts_devices_go_with_the_contact_and_after_the_hold() {
    let one = |v: &[u8]| -> Vec<(u8, Vec<u8>)> { v.iter().map(|n| (*n, vec![*n])).collect() };
    let mut r = searching("rm-dev-gone", 710);
    replace(&mut r, &Says { contacts: vec![1, 2, 3, 4, 5, 6], ..first() }, NOW);
    assert_eq!(known_devices(&r), one(&[1, 2, 3, 4, 5, 6]));
    remove(&mut r, 1, NOW + 1);
    assert_eq!(known_devices(&r), one(&[2, 3, 4, 5, 6]), "removed");
    block(&mut r, 2, NOW + 2);
    account::block(&mut r.store, &[3; 32], 1, NOW + 2).unwrap();
    assert_eq!(known_devices(&r), one(&[4, 5, 6]), "blocked");
    // by a version 1 copy of a later week
    v1(&mut r, &[4], WEEK + 1, NOW + 7 * 86_400_000);
    assert_eq!(known_devices(&r), one(&[5, 6]), "blocked by a version 1 copy");
    let hold = hp_wire::consts::RESTORE_BEACON_HOLD.as_millis() as u64;
    account::rotation_tick(&mut r.store, &r.account, NOW + hold, &mut r.rng).unwrap();
    assert_eq!(known_devices(&r), one(&[5, 6]), "to the end of the last day");
    account::rotation_tick(&mut r.store, &r.account, NOW + hold + 86_400_000, &mut r.rng).unwrap();
    assert_eq!(known_devices(&r), vec![]);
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

/// A restored device may serve owners already when a blob, or a version 1 copy, blocks one of them:
/// that one's backup goes, the others' stay. The same for a join under way by an invite of the
/// account (§2.5).
#[test]
fn a_blob_that_blocks_an_owner_ends_the_keeping_of_its_backup() {
    let mut r = searching("rm-owner", 780);
    for owner in [20, 30, 50, 60] {
        keep_backup(&mut r.store, owner, NOW);
        put_join(&r.store, owner);
    }
    let now_week = hp_identity::backup::week_of(NOW);
    replace(&mut r, &Says { week: now_week - 1, ..first() }, NOW + 1);
    assert!(holds(&r.store).blocks.contains(&20) && !keeps_backup(&mut r.store, 20, NOW + 1), "by the blob");
    assert_eq!(joins(&r.store), vec![30, 50, 60]);
    add(&mut r, 30, NOW + 2);
    assert_eq!(v1(&mut r, &[30, 50], now_week, NOW + 3), vec![30, 50]);
    assert!(!keeps_backup(&mut r.store, 30, NOW + 3) && !keeps_backup(&mut r.store, 50, NOW + 3), "by a later version 1 copy, a contact or not");
    assert!(keeps_backup(&mut r.store, 60, NOW + 3));
    assert_eq!(joins(&r.store), vec![60]);
}

/// A contact that only a newer blob lets go is served no more (§5.6), as one that the user removes:
/// its duty goes with its bucket.
#[test]
fn a_contact_the_newer_blob_dropped_is_served_no_more() {
    let mut r = searching("rm-duty", 790);
    replace(&mut r, &first(), NOW);
    for owner in [2u8, 4] {
        r.store.conn().execute("INSERT INTO mailbox_duty (owner, key_sealed, slot, accepted_ms, last_owner_seen_ms, state) VALUES (?1, x'00', 0, 1, 1, 1)", [&[owner; 32][..]]).unwrap();
        keep_backup(&mut r.store, owner, NOW);
    }
    assert_eq!(replace(&mut r, &second(), NOW + 1).dropped, vec![[2; 32], [3; 32]]);
    let left: Vec<u8> = {
        let mut st = r.store.conn().prepare("SELECT owner FROM mailbox_duty").unwrap();
        st.query_map([], |x| Ok(x.get::<_, Vec<u8>>(0)?[0])).unwrap().map(Result::unwrap).collect()
    };
    assert_eq!(left, vec![4]);
    assert!(!keeps_backup(&mut r.store, 2, NOW + 1) && keeps_backup(&mut r.store, 4, NOW + 1));
}

/// Of a contact that a newer blob lets go, a join under way keeps its session, as at any removal
/// (M5a §2.5). An account that a blob or a version 1 copy blocks keeps nothing, a stranger too: no
/// session, no join, no request.
#[test]
fn a_join_outlives_the_contact_a_blob_dropped_but_no_block() {
    let mut r = searching("rm-joins", 800);
    replace(&mut r, &first(), NOW);
    let invite: i64 = r.store.conn().query_row("SELECT min(invite_id) FROM invite", [], |x| x.get(0)).unwrap();
    // 2 is a contact that the second blob dropped, 70 and 71 are strangers
    for n in [2u8, 70, 71] {
        let c = r.store.conn();
        put_join(&r.store, n);
        c.execute("UPDATE joining SET setup = ?1 WHERE inviter_account = ?2", params![&[n][..], &[n; 32][..]]).unwrap();
        for (id, setup) in [(n, [n]), (n + 100, [0])] {
            c.execute(
                "INSERT INTO session (session_id, setup_id, peer_account_id, peer_device_id, status, state_version, state_sealed, updated_ms) VALUES (?1, ?2, ?3, zeroblob(16), 2, 2, x'00', 0)",
                params![&[id; 16][..], if setup[0] == 0 { [id; 16].to_vec() } else { hp_crypto::hash(&setup)[..16].to_vec() }, &[n; 32][..]],
            )
            .unwrap();
        }
        c.execute(
            "INSERT INTO request (request_id, invite_id, requester_id, dik_hash, lane, work_level, arrival_ms, size, display_name, name_skeleton, body_sealed) VALUES (?1, ?2, ?3, zeroblob(16), 1, 1, 1, 1, '', '', x'00')",
            params![&[n; 16][..], invite, &[n; 32][..]],
        )
        .unwrap();
    }
    let left = |s: &Store, sql: &str| -> Vec<u8> {
        let mut st = s.conn().prepare(sql).unwrap();
        st.query_map([], |x| Ok(x.get::<_, Vec<u8>>(0)?[0])).unwrap().map(Result::unwrap).collect()
    };
    let week = hp_identity::backup::week_of(NOW);
    let mut says = Says { week: week - 1, ..second() };
    says.blocks.push(70);
    replace(&mut r, &says, NOW + 1);
    let sessions = "SELECT session_id FROM session ORDER BY session_id";
    let requests = "SELECT requester_id FROM request ORDER BY requester_id";
    assert_eq!(left(&r.store, sessions), vec![2, 71, 171]);
    assert_eq!((joins(&r.store), left(&r.store, requests)), (vec![2, 71], vec![71]));
    assert_eq!(v1(&mut r, &[71], week, NOW + 2), vec![71]);
    assert_eq!(left(&r.store, sessions), vec![2]);
    assert_eq!((joins(&r.store), left(&r.store, requests)), (vec![2], vec![]));
}
