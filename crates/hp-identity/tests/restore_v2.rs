//! Restoring from a version 2 backup into a new store (M5a §6.3).

mod common;

use common::*;
use hp_crypto::SecretBytes;
use hp_identity::account;
use hp_identity::invite::InviteSecrets;
use hp_identity::manifest::verify_manifest;
use hp_identity::IdentityError;
use hp_platform::NoAuth;
use hp_wire::backup::{AccountBackupV2, BackupBlock, BackupContact, BackupInvitePrekey};
use hp_wire::devrecord::{InviteRow, MailboxOwn, Setting, UserText};
use hp_wire::sync::OpId;
use hp_wire::{Invite, InviteKind, InviteSeed, SecretKey32};

const SEED: [u8; 32] = [21; 32];

fn contact(n: u8, nick: &[u8], reintro: bool, rng: &mut hp_crypto::test_rng::TestRng) -> BackupContact {
    BackupContact {
        account_id: [n; 32],
        name: UserText(b"Contact".to_vec()),
        nickname: UserText(nick.to_vec()),
        verified: n % 2 == 1,
        aks: hp_identity::aks::generate(3, 1, 100, true, 2, rng).set,
        device_ids: vec![[n; 16], [n + 1; 16]],
        reintro_secret: reintro.then(|| SecretKey32::from_bytes([n + 50; 32])),
        unanswered: n == 3,
    }
}

fn mailbox(slot: u8, state: u8, key: u8) -> MailboxOwn {
    MailboxOwn { slot, account_id: [slot + 30; 32], key: SecretKey32::from_bytes([key; 32]), state, asked_ms: 1, listen_until_epoch: None }
}

fn backup(floor: u64, rng: &mut hp_crypto::test_rng::TestRng) -> AccountBackupV2 {
    let tag = InviteSecrets::derive(&SecretBytes::from_array(SEED)).invite_tag;
    let prekey = |id: u32, s: u8| BackupInvitePrekey { invite_tag: tag, prekey_id: id, created_s: 1_000 + u64::from(id), seed: SecretKey32::from_bytes([s; 32]), superseded_ms: None, delete_after_ms: None };
    AccountBackupV2 {
        seq: 9,
        seq_device: [4; 16],
        made_week: 2900,
        own_aks: hp_identity::aks::generate(5, 1, 200, true, 1, rng),
        contacts: vec![contact(1, b"Nick", true, rng), contact(3, b"", false, rng)],
        blocks: vec![BackupBlock { id: OpId { counter: 6, device_id: [4; 16] }, account_id: [9; 32], blocked_ms: 55, source: 1, again: true, secret: SecretKey32::from_bytes([77; 32]) }],
        mailboxes: vec![mailbox(1, 2, 41), mailbox(3, 1, 43)],
        invites: vec![InviteRow {
            invite_tag: tag,
            kind: 2,
            seed: SecretKey32::from_bytes(SEED),
            access_key: Some(SecretKey32::from_bytes([22; 32])),
            label: UserText(b"club".to_vec()),
            created_ms: 5,
            expiry_min: 0,
            state: 1,
            min_work: hp_wire::consts::REQUEST_WORK_BASE,
            creator_device_id: [4; 16],
            key_secret: Some(SecretKey32::from_bytes([78; 32])),
        }],
        invite_prekeys: vec![prekey(1, 61), prekey(2, 62)],
        settings: vec![Setting::ReadReceipts(false), Setting::DisappearDefault(3600)],
        manifest_floor: floor,
        left_out: 2,
        ops: vec![],
    }
}

fn count(n: &Node, sql: &str) -> i64 {
    n.store.conn().query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn a_v2_backup_restores_contacts_keys_mailboxes_invites_and_settings() {
    let mut r = Node::new("r2-a", 60);
    let keys = r.account.aik(&r.store, &mut r.vault, &mut NoAuth).unwrap();
    let me = r.account.account_id;
    let (cur, _) = account::load_manifest(&r.store, &me).unwrap().unwrap();
    let floor = cur.version + 1_000;
    let b = backup(floor, &mut r.rng);
    let now = T0 + 5_000;
    let out = account::restore_v2(&mut r.store, &r.account, &keys, &b, now, &mut r.rng).unwrap();

    // the manifest: above the floor, this device only, stored and marked unpublished
    let m = verify_manifest(&out.manifest, Some(&me)).unwrap();
    assert!(m.version > floor);
    assert_eq!(m.devices.len(), 1);
    assert_eq!(account::load_manifest(&r.store, &me).unwrap().unwrap().1, out.manifest);
    assert_eq!(count(&r, "SELECT version FROM manifest_publish_pending"), m.version as i64);
    // own sets: v kept for listening for the beacon hold, v + 1 new with a new beacon key
    let next = now / 1000;
    assert_eq!((out.old_aks_version, out.aks.aks_version), (5, next), "max(v + 1, now_s)");
    assert_eq!(account::own_aks(&r.store, &r.account).unwrap().aks_version, next);
    let old = account::load_own_aks(&r.store, &me, 5).unwrap().unwrap();
    assert_eq!(old.set.tag_key.expose_secret(), b.own_aks.set.tag_key.expose_secret());
    assert_eq!(old.beacon_seed.expose_secret(), b.own_aks.beacon_seed.expose_secret());
    assert_ne!(out.aks.beacon_pub, b.own_aks.set.beacon_pub);
    assert_ne!(out.aks.tag_key.expose_secret(), b.own_aks.set.tag_key.expose_secret());
    let hold_epochs = hp_wire::consts::RESTORE_BEACON_HOLD.as_secs() / 86_400;
    assert_eq!(out.old_listen_until_epoch, hp_identity::aks::tag_epoch(now) + hold_epochs);
    assert_eq!(count(&r, "SELECT listen_until_epoch FROM address_key_set WHERE aks_version = 5"), out.old_listen_until_epoch as i64);
    assert_eq!(count(&r, &format!("SELECT count(*) FROM address_key_set WHERE account_id = x'{}'", hex(&me))), 2);
    // mailboxes: new keys and asks for the active and the asked slot
    assert_eq!(out.aks.mbox_keys.len(), 1);
    let asked: Vec<u8> = out.mailbox_asks.iter().map(|(_, a)| a.slot).collect();
    assert_eq!(asked, vec![1, 3]);
    assert_eq!(out.mailbox_asks[0].0, [31; 32]);
    assert_eq!(out.mailbox_asks[0].1.key.expose_secret(), out.aks.mbox_keys[0].expose_secret());
    assert_ne!(out.mailbox_asks[1].1.key.expose_secret(), &[43; 32]);
    let key_of = |slot: u8| {
        let s: Vec<u8> = r.store.conn().query_row("SELECT key_sealed FROM mailbox_own WHERE slot = ?1", [slot], |x| x.get(0)).unwrap();
        *r.store.sealer().open_array::<32>("mailbox_own", "key_sealed", &[slot], &s).unwrap().expose_secret()
    };
    assert_eq!(&key_of(3), out.mailbox_asks[1].1.key.expose_secret());
    assert_eq!(count(&r, "SELECT count(*) FROM mailbox_own WHERE slot = 0"), 0);
    let held = account::held_mailbox_keys(&r.store, hp_identity::aks::tag_epoch(now)).unwrap();
    assert!(held.listen.is_empty(), "a backup holds no released mailbox");
    // the backup's set 5 is superseded: its mailbox key is held, recognise only
    assert_eq!(held.recognise.len(), b.own_aks.set.mbox_keys.len());
    // contacts: address key sets, names, nickname, verified, reintro_secret; ids in backup order
    assert_eq!(out.contacts, vec![([1; 32], vec![[1; 16], [2; 16]]), ([3; 32], vec![[3; 16], [4; 16]])]);
    for c in &b.contacts {
        let got = account::load_aks(&r.store, &c.account_id, 3).unwrap().unwrap();
        assert_eq!(got.addr_key.expose_secret(), c.aks.addr_key.expose_secret());
        assert_eq!(account::contact_state(&r.store, &c.account_id).unwrap(), Some(false));
    }
    assert_eq!(count(&r, "SELECT count(*) FROM contact WHERE nickname = 'Nick' AND verified = 1"), 1);
    let sealed: Vec<u8> = r.store.conn().query_row("SELECT reintro_secret_sealed FROM contact WHERE account_id = ?1", [&[1u8; 32][..]], |x| x.get(0)).unwrap();
    let k = r.store.sealer().open_array::<32>("contact", "reintro_secret_sealed", &[1; 32], &sealed).unwrap();
    assert_eq!(k.expose_secret(), &[51; 32]);
    assert_eq!(count(&r, "SELECT count(*) FROM contact WHERE reintro_secret_sealed IS NULL"), 1);
    assert_eq!(out.left_out, 2);
    // blocklist
    assert!(account::blocked(&r.store, &[9; 32]).unwrap());
    // the reusable invite: its prekeys, and a bundle re-sealed for this device under its newest prekey
    let id: i64 = r.store.conn().query_row("SELECT invite_id FROM invite", [], |x| x.get(0)).unwrap();
    assert_eq!(count(&r, "SELECT count(*) FROM invite_prekey"), 2);
    assert_eq!(account::invite_protection(&r.store, id).unwrap().1, hp_wire::consts::REQUEST_WORK_BASE);
    let link = Invite { kind: InviteKind::Reusable, account_id: me, seed: InviteSeed::from_bytes(SEED), expiry: 0, word: None, nodes: vec![], hints: Default::default() };
    let opened = account::open_link_bundle(&link, &account::invite_bundle_sealed(&r.store, id).unwrap(), now).unwrap();
    assert_eq!(opened.bundle.device_id, r.account.device.device_id);
    assert_eq!(opened.bundle.prekey_id, 2);
    // settings
    assert_eq!(count(&r, "SELECT count(*) FROM settings WHERE key = 'read_receipts' AND value = x'00'"), 1);
    assert_eq!(count(&r, "SELECT count(*) FROM settings WHERE key = 'disappear_default' AND value = x'00000e10'"), 1);
}

#[test]
fn a_restore_needs_a_fresh_store_and_a_sound_backup_and_changes_nothing_when_refused() {
    let mut r = Node::new("r2-b", 61);
    let keys = r.account.aik(&r.store, &mut r.vault, &mut NoAuth).unwrap();
    let before = account::load_manifest(&r.store, &r.account.account_id).unwrap().unwrap().1;
    // a beacon key that is not the one made from the seed
    let mut bad = backup(0, &mut r.rng);
    bad.own_aks.set.beacon_pub = [1; 32];
    assert!(matches!(account::restore_v2(&mut r.store, &r.account, &keys, &bad, T0, &mut r.rng), Err(IdentityError::Corrupt(_))));
    // the same mailbox slot twice
    let mut bad = backup(0, &mut r.rng);
    bad.mailboxes.push(mailbox(1, 2, 49));
    assert!(matches!(account::restore_v2(&mut r.store, &r.account, &keys, &bad, T0, &mut r.rng), Err(IdentityError::Corrupt(_))));
    // a released mailbox row (state 3): no device writes one into a backup (orch, 2026-12-16)
    let mut bad = backup(0, &mut r.rng);
    bad.mailboxes.push(MailboxOwn { listen_until_epoch: Some(5), ..mailbox(0, 3, 40) });
    assert!(matches!(account::restore_v2(&mut r.store, &r.account, &keys, &bad, T0, &mut r.rng), Err(IdentityError::Corrupt(_))));
    // the same contact twice: the transaction rolls back
    let mut bad = backup(0, &mut r.rng);
    let again = contact(1, b"", false, &mut r.rng);
    bad.contacts.push(again);
    assert!(matches!(account::restore_v2(&mut r.store, &r.account, &keys, &bad, T0, &mut r.rng), Err(IdentityError::Corrupt(_))));
    assert_eq!(count(&r, "SELECT count(*) FROM contact"), 0);
    assert_eq!(count(&r, "SELECT count(*) FROM mailbox_own"), 0);
    assert_eq!(account::own_aks(&r.store, &r.account).unwrap().aks_version, 1);
    assert_eq!(account::load_manifest(&r.store, &r.account.account_id).unwrap().unwrap().1, before);
    // another account's AIK
    let mut o = Node::new("r2-c", 62);
    let other = o.account.aik(&o.store, &mut o.vault, &mut NoAuth).unwrap();
    let b = backup(0, &mut r.rng);
    assert!(matches!(account::restore_v2(&mut r.store, &r.account, &other, &b, T0, &mut r.rng), Err(IdentityError::WrongAccountId)));
    // a store that is no longer fresh
    account::restore_v2(&mut r.store, &r.account, &keys, &b, T0, &mut r.rng).unwrap();
    let b = backup(0, &mut r.rng);
    assert!(matches!(account::restore_v2(&mut r.store, &r.account, &keys, &b, T0, &mut r.rng), Err(IdentityError::InvalidInput(_))));
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The 6d/6e seam (issue #1, 7797045695): `current_mailboxes` reads the own mailboxes, asked and
/// active, in slot order, without a blocked account's; `begin_restore_v2` is the restore of the
/// first blob that opened.
#[test]
fn current_mailboxes_lists_the_restored_ones_in_slot_order() {
    let mut r = Node::new("r2-mb", 66);
    let keys = r.account.aik(&r.store, &mut r.vault, &mut NoAuth).unwrap();
    assert!(account::current_mailboxes(&r.store).unwrap().is_empty());
    let b = backup(1, &mut r.rng);
    let now = T0 + 7_000;
    let out = account::begin_restore_v2(&mut r.store, &r.account, &keys, &b, now, &mut r.rng).unwrap();
    assert_eq!(out.mailbox_asks.len(), 2);
    let got = account::current_mailboxes(&r.store).unwrap();
    assert_eq!(
        got,
        vec![
            account::OwnMailbox { slot: 1, account_id: [31; 32], active: true, since_ms: now },
            account::OwnMailbox { slot: 3, account_id: [33; 32], active: false, since_ms: now },
        ]
    );
    // a newly asked mailbox is listed as asked, in its slot
    let p = hp_identity::mailbox::plan(&[(1, [31; 32]), (3, [33; 32])], &[[31; 32], [33; 32], [34; 32]]);
    account::apply_mailbox_plan(&mut r.store, &p, now + 1, &mut r.rng).unwrap();
    let got = account::current_mailboxes(&r.store).unwrap();
    assert_eq!(got.iter().map(|m| (m.slot, m.account_id[0], m.active)).collect::<Vec<_>>(), vec![(0, 34, false), (1, 31, true), (3, 33, false)]);
    // a blocked account is never listed
    account::block(&mut r.store, &[31; 32], 1, now + 2).unwrap();
    assert_eq!(account::current_mailboxes(&r.store).unwrap().iter().map(|m| m.slot).collect::<Vec<_>>(), vec![0, 3]);
}

/// `replace_restore_v2` belongs to a restore whose search is under way (its rules are in
/// `restore_merge.rs`): any other store refuses it and changes nothing.
#[test]
fn a_store_with_no_search_under_way_takes_no_newer_blob() {
    let mut r = Node::new("r2-rp", 67);
    let keys = r.account.aik(&r.store, &mut r.vault, &mut NoAuth).unwrap();
    let b = backup(1, &mut r.rng);
    account::begin_restore_v2(&mut r.store, &r.account, &keys, &b, T0, &mut r.rng).unwrap();
    let before = (count(&r, "SELECT count(*) FROM contact"), count(&r, "SELECT count(*) FROM blocklist"), count(&r, "SELECT count(*) FROM mailbox_own"));
    let mut newer = backup(1, &mut r.rng);
    newer.seq += 1;
    newer.contacts.pop();
    newer.blocks.clear();
    assert!(matches!(account::replace_restore_v2(&mut r.store, &r.account, Some(&keys), &newer, T0 + 1, &mut r.rng), Err(IdentityError::InvalidInput(_))));
    let after = (count(&r, "SELECT count(*) FROM contact"), count(&r, "SELECT count(*) FROM blocklist"), count(&r, "SELECT count(*) FROM mailbox_own"));
    assert_eq!(before, after);
}
