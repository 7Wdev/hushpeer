//! The account-state backup's post and its restore (M5a §6.1–§6.3, step 6e, the pure part): the
//! store read into an `AccountBackupV2`, cut into pieces under the week's tags, and joined again
//! from pieces fetched by tag.

mod common;

use common::*;
use hp_crypto::test_rng::TestRng;
use hp_identity::account::{self, InviteOptions};
use hp_identity::backup::{build_post, contents_v2, week_of, PieceCollector, RecoveryKeys, V2Offer, V2Restore};
use hp_identity::syncstore;
use hp_platform::NoAuth;
use hp_store::sql::params;
use hp_wire::backup::BackupPiece;
use hp_wire::devrecord::Setting;
use hp_wire::InviteKind;

/// Alice with two contacts (Dan wrote last), a block, a single-use and a reusable invite, a
/// mailbox and a setting.
fn alice(name: &str, seed: u64) -> (Node, [u8; 32], [u8; 32]) {
    let mut a = Node::new(name, seed);
    let b = Node::new(&format!("{name}-bea"), seed + 1);
    let d = Node::new(&format!("{name}-dan"), seed + 2);
    let x = Node::new(&format!("{name}-x"), seed + 3);
    for (n, label) in [(&b, "Bea"), (&d, "Dan")] {
        let set = account::own_aks(&n.store, &n.account).unwrap();
        account::add_contact(&mut a.store, &n.account.account_id, label, &set, T0, &mut a.rng).unwrap();
        // the identity exchange: their manifests
        let (_, m) = account::load_manifest(&n.store, &n.account.account_id).unwrap().unwrap();
        account::accept_manifest(&mut a.store, &m, Some(&n.account.account_id), T0).unwrap();
    }
    // Dan's conversation has the newest message
    let conv = [0x44u8; 16];
    a.store.conn().execute("INSERT INTO conversation (conv_id, kind, peer_account_id) VALUES (?1, 1, ?2)", params![&conv[..], &d.account.account_id[..]]).unwrap();
    a.store
        .conn()
        .execute(
            "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state) VALUES (?1, ?2, ?3, ?4, ?5, ?5, 1, x'00', 1)",
            params![&conv[..], &[1u8; 8][..], &d.account.account_id[..], &[7u8; 16][..], (T0 + 5_000) as i64],
        )
        .unwrap();
    syncstore::block_with_op(&mut a.store, None, &a.account, &x.account.account_id, 1, T0, &mut a.rng).unwrap();
    account::create_invite(&mut a.store, &a.account, InviteKind::SingleUse, InviteOptions::default(), T0, &mut a.rng).unwrap();
    let opts = InviteOptions { label: Some("club"), access_word: Some("otter"), expiry_min: 0 };
    account::create_invite(&mut a.store, &a.account, InviteKind::Reusable, opts, T0, &mut a.rng).unwrap();
    let sealed = a.store.sealer().seal(&mut a.rng, "mailbox_own", "key_sealed", &[0u8], &[7u8; 32]).unwrap();
    a.store.conn().execute("INSERT INTO mailbox_own (slot, account_id, key_sealed, state, asked_ms) VALUES (0, ?1, ?2, 2, 5)", params![&b.account.account_id[..], sealed]).unwrap();
    a.store.conn().execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('read_receipts', x'00')", []).unwrap();
    (a, b.account.account_id, d.account.account_id)
}

fn keys(a: &mut Node) -> RecoveryKeys {
    RecoveryKeys::derive(&a.account.root_seed(&a.store, &mut a.vault, &mut NoAuth).unwrap())
}

/// Only what the user sees in a chat makes its contact active. An own address key set goes to every
/// contact at once, and the message table has it too: counted, it would put all of them level, and which
/// contacts stay in a blob that is too large would hang on their ids.
#[test]
fn what_goes_to_every_contact_by_itself_makes_none_active() {
    use hp_wire::session::ctype;
    let (a, bea, dan) = alice("bp-active", 806);
    let order = |t: u64| -> Vec<[u8; 32]> { contents_v2(&a.store, &a.account, 7, [3; 16], t).unwrap().contacts.iter().map(|c| c.account_id).collect() };
    let conv = |of: &[u8; 32]| if *of == dan { [0x44u8; 16] } else { [0x55; 16] };
    a.store.conn().execute("INSERT INTO conversation (conv_id, kind, peer_account_id) VALUES (?1, 1, ?2)", params![&conv(&bea)[..], &bea[..]]).unwrap();
    let write = |of: &[u8; 32], id: u8, what: u8, at: u64| {
        a.store
            .conn()
            .execute(
                "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state) VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, x'00', 1)",
                params![&conv(of)[..], &[id; 8][..], &a.account.account_id[..], &[7u8; 16][..], at as i64, what],
            )
            .unwrap();
    };
    let (mut id, mut at) = (10, T0 + 6_000);
    for what in [ctype::MANIFEST, ctype::PREKEY, ctype::ADDRESS_KEY_SET, ctype::MAILBOX_ASK, ctype::LINK_BINDING, ctype::DELIVERED, ctype::READ, ctype::REACTION, ctype::EDIT] {
        write(&bea, id, what, at);
        assert_eq!(order(at), [dan, bea], "type {what}");
        (id, at) = (id + 1, at + 1);
    }
    for (n, what) in [ctype::TEXT, ctype::REPLY, ctype::TEXT_PREVIEW].into_iter().enumerate() {
        let (now, before) = if n % 2 == 0 { (bea, dan) } else { (dan, bea) };
        write(&now, id, what, at);
        assert_eq!(order(at), [now, before], "type {what}");
        (id, at) = (id + 1, at + 1);
    }
    // an edit whose message is not here is shown in its place
    write(&dan, id, ctype::EDIT, at);
    assert_eq!(order(at), [bea, dan]);
    a.store.conn().execute("UPDATE message SET stand_in_for = zeroblob(8) WHERE message_id = ?1", [&[id; 8][..]]).unwrap();
    assert_eq!(order(at), [dan, bea]);
}

/// §6.2's list, and nothing else: a single-use invite and its seeds never go.
#[test]
fn the_backup_holds_what_the_spec_lists_and_never_a_single_use_invite() {
    let (a, bea, dan) = alice("bp-list", 801);
    let b = contents_v2(&a.store, &a.account, 7, [3; 16], T0).unwrap();
    assert_eq!((b.seq, b.seq_device, b.made_week), (7, [3; 16], week_of(T0)));
    assert_eq!(b.own_aks.encode().unwrap(), account::own_aks_full(&a.store, &a.account).unwrap().encode().unwrap(), "the own set with its beacon seed");
    let order: Vec<[u8; 32]> = b.contacts.iter().map(|c| c.account_id).collect();
    assert_eq!(order, vec![dan, bea], "newest-active first");
    assert!(b.contacts.iter().all(|c| !c.device_ids.is_empty()), "device ids from the stored manifests");
    assert_eq!(b.blocks.len(), 1);
    assert_eq!(b.mailboxes.len(), 1);
    // the reusable invite only, with its prekey seeds; the single-use one, never
    let single: i64 = a.store.conn().query_row("SELECT count(*) FROM invite WHERE kind = 1 AND state = 1", [], |r| r.get(0)).unwrap();
    assert_eq!(single, 1, "the store has a single-use invite");
    assert_eq!(b.invites.len(), 1);
    assert!(b.invites.iter().all(|i| i.kind == 2), "a single-use invite never goes");
    let reusable_tag = b.invites[0].invite_tag;
    assert!(!b.invite_prekeys.is_empty());
    assert!(b.invite_prekeys.iter().all(|p| p.invite_tag == reusable_tag), "no single-use prekey seed");
    assert!(b.settings.iter().any(|s| matches!(s, Setting::ReadReceipts(false))));
    assert!(b.settings.iter().any(|s| matches!(s, Setting::DisplayName(_))));
    let (m, _) = account::load_manifest(&a.store, &a.account.account_id).unwrap().unwrap();
    assert_eq!(b.manifest_floor, m.version);
    assert_eq!(b.left_out, 0);
}

/// A contact whose identity exchange has not finished (no manifest yet) cannot be restored: it is
/// not in the blob, and it is counted in `left_out`, never skipped silently (orch).
#[test]
fn a_contact_without_a_manifest_is_counted_as_left_out() {
    let (mut a, _, _) = alice("bp-left", 831);
    let fresh = Node::new("bp-left-new", 834);
    let set = account::own_aks(&fresh.store, &fresh.account).unwrap();
    account::add_contact(&mut a.store, &fresh.account.account_id, "New", &set, T0, &mut a.rng).unwrap();
    let b = contents_v2(&a.store, &a.account, 7, [3; 16], T0).unwrap();
    assert_eq!(b.contacts.len(), 2);
    assert!(!b.contacts.iter().any(|c| c.account_id == fresh.account.account_id));
    assert_eq!(b.left_out, 1);
    // and fitting adds to it
    let k = keys(&mut a);
    let post = build_post(&k, &a.account.account_id, b, &mut TestRng::seeded(4)).unwrap();
    let (mut c, _) = PieceCollector::start(&k, post.week, post.pieces[0].1.clone()).unwrap();
    for (tag, p) in &post.pieces[1..] {
        c.add(tag, p.clone()).unwrap();
    }
    let mut r = V2Restore::default();
    assert_eq!(c.finish(&k, &a.account.account_id, &mut r), V2Offer::Kept);
    assert_eq!(r.best().unwrap().left_out, 1);
}

/// Store → post → pieces → pieces fetched by tag, in any order → the restore's blob: the same
/// backup. A retag to a later week keeps it whole (no week in the seal).
#[test]
fn a_post_comes_back_whole_from_its_pieces() {
    let (mut a, _, _) = alice("bp-round", 811);
    let k = keys(&mut a);
    let me = a.account.account_id;
    let b = contents_v2(&a.store, &a.account, 9, [3; 16], T0).unwrap();
    let want = b.encode().unwrap().to_vec();
    let post = build_post(&k, &me, b, &mut TestRng::seeded(5)).unwrap();
    assert_eq!(post.week, week_of(T0));
    assert_eq!(post.left_out, 0);
    for (i, (tag, p)) in post.pieces.iter().enumerate() {
        assert_eq!(*tag, k.piece_tag(post.week, i as u8));
        assert_eq!((usize::from(p.index), usize::from(p.count)), (i, post.pieces.len()));
    }
    let mut r = V2Restore::default();
    let (mut c, rest) = PieceCollector::start(&k, post.week, post.pieces[0].1.clone()).unwrap();
    assert_eq!(rest, post.pieces[1..].iter().map(|(t, _)| *t).collect::<Vec<_>>(), "the other tags to fetch");
    let mut whole = post.pieces.len() == 1;
    for (tag, p) in post.pieces[1..].iter().rev() {
        whole = c.add(tag, p.clone()).unwrap();
    }
    assert!(whole);
    assert_eq!(c.finish(&k, &me, &mut r), V2Offer::Kept);
    assert_eq!(r.best().unwrap().encode().unwrap().to_vec(), want);
    // the same pieces after a retag to the next week, under that week's tags
    let next = post.week + 1;
    let moved: Vec<([u8; 8], BackupPiece)> = post.pieces.iter().enumerate().map(|(i, (_, p))| (k.piece_tag(next, i as u8), p.clone())).collect();
    let (mut c, _) = PieceCollector::start(&k, next, moved[0].1.clone()).unwrap();
    for (tag, p) in &moved[1..] {
        c.add(tag, p.clone()).unwrap();
    }
    assert_eq!(c.finish(&k, &me, &mut r), V2Offer::NotNewer, "the same post again");
}

/// A large account: many pieces, the least active contacts left out to fit, and the blob still
/// whole. A piece under a wrong tag or of another count is refused; a forged one makes the week
/// fail as a whole. (A synthetic backup: `build_post` is pure.)
#[test]
fn pieces_that_do_not_fit_are_refused_and_a_forged_one_fails_the_week() {
    let (mut a, _, _) = alice("bp-forge", 821);
    let k = keys(&mut a);
    let me = a.account.account_id;
    let mut b = contents_v2(&a.store, &a.account, 11, [3; 16], T0).unwrap();
    // 1 400 more contacts, more than 512 KiB holds
    let mut rng = TestRng::seeded(9);
    for i in 0..1_400u32 {
        let mut id = [0u8; 32];
        id[..4].copy_from_slice(&i.to_be_bytes());
        id[31] = 0xC0;
        b.contacts.push(hp_wire::backup::BackupContact {
            account_id: id,
            name: hp_wire::devrecord::UserText(b"Many".to_vec()),
            nickname: hp_wire::devrecord::UserText(Vec::new()),
            verified: false,
            aks: hp_identity::aks::generate(1, 1, 1, true, 0, &mut rng).set,
            device_ids: vec![[1; 16]],
            reintro_secret: None,
            unanswered: false,
        });
    }
    let post = build_post(&k, &me, b, &mut TestRng::seeded(6)).unwrap();
    assert!(post.left_out > 0, "the least active contacts are left out");
    assert!(post.pieces.len() > 10);
    let (mut c, _) = PieceCollector::start(&k, post.week, post.pieces[0].1.clone()).unwrap();
    // under another piece's tag, or of another count: refused
    assert!(c.add(&post.pieces[2].0, post.pieces[1].1.clone()).is_err());
    let mut other = post.pieces[1].1.clone();
    other.count -= 1;
    assert!(c.add(&post.pieces[1].0, other).is_err());
    assert!(c.add(&k.piece_tag(post.week + 1, 1), post.pieces[1].1.clone()).is_err(), "another week's tag");
    // one forged byte: the week fails, nothing is restored
    for (i, (tag, p)) in post.pieces.iter().enumerate().skip(1) {
        let mut p = p.clone();
        if i == 3 {
            p.data[0] ^= 1;
        }
        c.add(tag, p).unwrap();
    }
    let mut r = V2Restore::default();
    assert_eq!(c.finish(&k, &me, &mut r), V2Offer::Discarded);
    assert!(r.best().is_none());
    // the real pieces open, with the most active contacts kept
    let (mut c, _) = PieceCollector::start(&k, post.week, post.pieces[0].1.clone()).unwrap();
    for (tag, p) in &post.pieces[1..] {
        c.add(tag, p.clone()).unwrap();
    }
    assert_eq!(c.finish(&k, &me, &mut r), V2Offer::Kept);
    let got = r.best().unwrap();
    assert_eq!(got.left_out as usize, post.left_out);
    assert_eq!(got.contacts.len() + got.left_out as usize, 1_402);
    // not piece 0
    assert!(PieceCollector::start(&k, post.week, post.pieces[1].1.clone()).is_err());
}
