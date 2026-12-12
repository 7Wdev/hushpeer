//! M5a sync ops, mailbox content types, backup v2, backup pieces and `Reintroduce`
//! (docs/spec/M5a-devices-mailboxes.md §4.2, §5.2, §6, §7.4): golden vectors, round trips,
//! rejections, sizes.

mod common;

use std::time::Duration;

use common::*;
use hp_wire::backup::*;
use hp_wire::consts::*;
use hp_wire::devrecord::*;
use hp_wire::identity::{AddressKeySet, OwnAddressKeySet, SecretKey32};
use hp_wire::session::{ctype, Content, ContentObject, Envelope, Fragment};
use hp_wire::sync::*;
use hp_wire::{ErrorKind, Field};

fn sk(seed: u8) -> SecretKey32 {
    SecretKey32::from_bytes(pat(seed))
}

fn aks(v: u64) -> AddressKeySet {
    AddressKeySet {
        aks_version: v,
        effective_epoch: 20_420 + v,
        tag_key: sk(20),
        addr_key: sk(21),
        intro_key: Some(sk(22)),
        mbox_keys: (0..3).map(|i| sk(30 + i)).collect(),
        beacon_pub: pat(23),
    }
}

fn own_aks(v: u64) -> OwnAddressKeySet {
    OwnAddressKeySet { set: aks(v), beacon_seed: sk(24) }
}

fn contact() -> ContactRow {
    ContactRow {
        account_id: pat(0x40),
        display_name: UserText(b"Bea".to_vec()),
        nickname: UserText(b"B".to_vec()),
        verified: true,
        provisional: None,
        origin_invite_tag: Some(pat(0x43)),
        added_ms: 1_770_000_000_001,
        reintro_secret: Some(sk(0x44)),
    }
}

fn invite() -> InviteRow {
    InviteRow {
        invite_tag: pat(0x50),
        kind: 2,
        seed: sk(0x51),
        access_key: Some(sk(0x52)),
        label: UserText(b"conference badge".to_vec()),
        created_ms: 1_770_000_000_002,
        expiry_min: 0,
        state: 1,
        min_work: 3,
        creator_device_id: pat(0x53),
    }
}

fn mailbox_own(slot: u8) -> MailboxOwn {
    MailboxOwn { slot, account_id: pat(0x46), key: sk(0x47), state: 2, asked_ms: 1_770_000_000_006, listen_until_epoch: None }
}

fn id(counter: u64) -> OpId {
    OpId { counter, device_id: pat(0x70) }
}

fn bodies() -> Vec<(&'static str, SyncBody)> {
    vec![
        ("sync_contact_added", SyncBody::ContactAdded(ContactAdded { row: contact(), manifest: manifest_max(), aks: vec![aks(2), aks(1)] })),
        ("sync_contact_prekey", SyncBody::ContactPrekey { account_id: pat(0x40), record: prekey() }),
        ("sync_contact_update", SyncBody::ContactUpdate { account_id: pat(0x40), nickname: UserText(b"Bee".to_vec()), verified: true }),
        ("sync_contact_removed", SyncBody::ContactRemoved { account_id: pat(0x40) }),
        ("sync_block", SyncBody::Block { account_id: pat(0x45), blocked_ms: 1_770_000_000_003, source: 1 }),
        ("sync_unblock", SyncBody::Unblock { undoes: OpId { counter: 41, device_id: pat(0x71) }, account_id: pat(0x45) }),
        ("sync_aks_update", SyncBody::AksUpdate(own_aks(3))),
        ("sync_invite_created", SyncBody::InviteCreated(invite())),
        ("sync_invite_changed", SyncBody::InviteChanged(InviteRow { state: 4, ..invite() })),
        (
            "sync_invite_prekey",
            SyncBody::InvitePrekey { invite_tag: pat(0x50), prekey_id: 7, created_s: 1_770_000_004, seed: sk(0x54), superseded_ms: None, delete_after_ms: Some(1_770_000_000_005) },
        ),
        ("sync_invite_revoked", SyncBody::InviteRevoked { invite_tag: pat(0x50) }),
        ("sync_request_done", SyncBody::RequestDone { request_id: pat(0x55) }),
        ("sync_setting", SyncBody::Setting(Setting::DisplayName(UserText(b"Ada".to_vec())))),
        ("sync_conversation_setting", SyncBody::ConversationSetting { conv_id: pat(0x60), peer: pat(0x40), disappearing_s: 86_400 }),
        ("sync_mailbox_choice", SyncBody::MailboxChoice(mailbox_own(3))),
        ("sync_mailbox_exclude", SyncBody::MailboxExclude { account_id: pat(0x48), excluded: true }),
        (
            "sync_mailbox_duty",
            SyncBody::MailboxDuty(MailboxDuty { owner: pat(0x49), key: sk(0x4A), slot: 1, accepted_ms: 1_770_000_000_007, last_owner_seen_ms: 1_770_000_000_008, state: 1 }),
        ),
        ("sync_device_label", SyncBody::DeviceLabel { device_id: pat(0x4D), label: UserText(b"work laptop".to_vec()) }),
        ("sync_backup_posted", SyncBody::BackupPosted { week: 2_930, posted_ms: 1_770_000_000_009 }),
        (
            "sync_contact_presence",
            SyncBody::ContactPresence(ContactPresence { account_id: pat(0x40), hours: pat(0x72), meets: pat(0x73), unmetered: pat(0x74), ring_hour: 491_666 }),
        ),
    ]
}

fn op_err(b: &[u8]) -> ErrorKind {
    SyncOp::decode(b).unwrap_err().kind
}

#[test]
fn sync_golden_and_round_trips() {
    let all = bodies();
    let kinds: Vec<u8> = all.iter().map(|(_, b)| b.kind()).collect();
    assert_eq!(kinds, (sync_kind::CONTACT_ADDED..=sync_kind::CONTACT_PRESENCE).collect::<Vec<_>>(), "every kind has a vector, in order");
    for (i, (name, body)) in all.into_iter().enumerate() {
        let op = SyncOp { id: id(1_000 + i as u64), body };
        let v = op.encode().unwrap();
        assert_eq!(v.len(), op.encoded_len(), "{name}: the buffer is sized once");
        assert_eq!(v.len(), SYNC_HEADER_LEN + op.body.body_len());
        golden(name, &v);
        let back = SyncOp::decode(&v).unwrap();
        assert_eq!(back.id, op.id);
        assert_eq!(back.encode().unwrap().to_vec(), v.to_vec(), "{name}");
        let mut t = v.to_vec();
        t.push(0);
        assert_eq!(op_err(&t), ErrorKind::OutOfRange(Field::SyncLen), "{name}: trailing byte");
        let mut t = v.to_vec();
        t.push(0);
        let n = (t.len() - SYNC_HEADER_LEN) as u32;
        t[26..30].copy_from_slice(&n.to_be_bytes());
        assert!(SyncOp::decode(&t).is_err(), "{name}: a body one byte long");
        assert!(SyncOp::decode(&v[..v.len() - 1]).is_err(), "{name}: truncated");
        // a content object carries it
        let c = ContentObject { ctype: ctype::SYNC, sent_ms: 1, parents: vec![], payload: v.to_vec() };
        let back = ContentObject::decode(&c.encode().unwrap()).unwrap();
        assert_eq!(Content::parse(&back).unwrap(), Content::Sync);
    }
    // the largest op, a ContactAdded with a full manifest and two address key sets, fits one
    // content payload
    let big = SyncOp { id: id(1), body: bodies().remove(0).1 };
    assert_eq!(big.encoded_len(), SYNC_HEADER_LEN + CONTACT_ROW_LEN + 4 + MANIFEST_MAX_LEN + 1 + 2 * ADDRESS_KEY_SET_LEN);
    assert_eq!(big.encoded_len(), 40_499);
    assert!(big.encoded_len() <= SYNC_OP_MAX);
    assert_eq!(SYNC_HEADER_LEN, 30);
}

#[test]
fn op_ids_order_by_counter_then_device() {
    let a = OpId { counter: 5, device_id: [9; 16] };
    let b = OpId { counter: 6, device_id: [1; 16] };
    let c = OpId { counter: 6, device_id: [2; 16] };
    assert!(a < b && b < c);
}

#[test]
fn sync_rejections() {
    let op = |body| SyncOp { id: id(7), body };
    let base = op(SyncBody::ContactRemoved { account_id: pat(1) }).encode().unwrap().to_vec();
    // version, kind
    let mut v = base.clone();
    v[0] = 2;
    assert_eq!(op_err(&v), ErrorKind::UnknownVersion);
    for k in [0u8, 21, 0xFF] {
        let mut v = base.clone();
        v[1] = k;
        assert_eq!(op_err(&v), ErrorKind::OutOfRange(Field::SyncKind), "{k}");
    }
    // counter 0 and at or past SYNC_COUNTER_MAX; a zero device
    for c in [0, SYNC_COUNTER_MAX, u64::MAX] {
        let mut v = base.clone();
        v[2..10].copy_from_slice(&c.to_be_bytes());
        assert_eq!(op_err(&v), ErrorKind::OutOfRange(Field::SyncCounter), "{c}");
        assert!(SyncOp { id: id(c), body: SyncBody::ContactRemoved { account_id: pat(1) } }.encode().is_err());
    }
    let mut v = base.clone();
    v[2..10].copy_from_slice(&(SYNC_COUNTER_MAX - 1).to_be_bytes());
    assert!(SyncOp::decode(&v).is_ok());
    let mut v = base.clone();
    v[10..26].fill(0);
    assert_eq!(op_err(&v), ErrorKind::OutOfRange(Field::Device));
    // len
    let mut v = base.clone();
    v[26..30].copy_from_slice(&31u32.to_be_bytes());
    assert_eq!(op_err(&v), ErrorKind::OutOfRange(Field::SyncLen));
    assert_eq!(op_err(&vec![1u8; SYNC_OP_MAX + 1]), ErrorKind::OutOfRange(Field::SyncLen));
    // Unblock names a valid op
    let u = op(SyncBody::Unblock { undoes: id(3), account_id: pat(1) }).encode().unwrap().to_vec();
    let mut v = u.clone();
    v[30..38].fill(0);
    assert_eq!(op_err(&v), ErrorKind::OutOfRange(Field::SyncCounter));
    let mut v = u.clone();
    v[38..54].fill(0);
    assert_eq!(op_err(&v), ErrorKind::OutOfRange(Field::Device));
    assert!(op(SyncBody::Unblock { undoes: id(0), account_id: pat(1) }).encode().is_err());
    // ContactAdded: one or two address key sets, a manifest length in range
    for n in [0usize, 3] {
        let b = SyncBody::ContactAdded(ContactAdded { row: contact(), manifest: manifest_min(), aks: (0..n as u64).map(aks).collect() });
        assert!(op(b).encode().is_err(), "{n}");
    }
    let ca = op(SyncBody::ContactAdded(ContactAdded { row: contact(), manifest: manifest_min(), aks: vec![aks(1)] })).encode().unwrap().to_vec();
    let at = SYNC_HEADER_LEN + CONTACT_ROW_LEN;
    for n in [MANIFEST_MIN_LEN as u32 - 1, MANIFEST_MAX_LEN as u32 + 1] {
        let mut v = ca.clone();
        v[at..at + 4].copy_from_slice(&n.to_be_bytes());
        assert_eq!(op_err(&v), ErrorKind::OutOfRange(Field::SyncLen), "{n}");
    }
    let mut v = ca.clone();
    v[at + 4 + MANIFEST_MIN_LEN] = 0;
    assert_eq!(op_err(&v), ErrorKind::OutOfRange(Field::DevlinkValue));
    // booleans are 0 or 1
    let mut v = op(SyncBody::ContactUpdate { account_id: pat(1), nickname: UserText::default(), verified: false }).encode().unwrap().to_vec();
    *v.last_mut().unwrap() = 2;
    assert_eq!(op_err(&v), ErrorKind::OutOfRange(Field::DevlinkValue));
    let mut v = op(SyncBody::MailboxExclude { account_id: pat(1), excluded: false }).encode().unwrap().to_vec();
    *v.last_mut().unwrap() = 2;
    assert_eq!(op_err(&v), ErrorKind::OutOfRange(Field::DevlinkValue));
    // the shared row checks still hold inside an op
    assert!(op(SyncBody::MailboxChoice(mailbox_own(5))).encode().is_err());
    assert!(op(SyncBody::Block { account_id: pat(1), blocked_ms: 1, source: 4 }).encode().is_err());
    assert!(op(SyncBody::DeviceLabel { device_id: [0; 16], label: UserText::default() }).encode().is_err());
    assert!(op(SyncBody::ConversationSetting { conv_id: [0; 16], peer: pat(1), disappearing_s: 0 }).encode().is_err());
    assert!(op(SyncBody::ContactUpdate { account_id: pat(1), nickname: UserText(vec![b'x'; DISPLAY_NAME_MAX + 1]), verified: false }).encode().is_err());
}

#[test]
fn mailbox_content() {
    let ask = MailboxAsk { slot: 2, key: sk(0x47), quota: 500 * 1024 * 1024 };
    let a = golden("mbox_ask", &ask.encode().unwrap());
    assert_eq!(a.len(), MAILBOX_ASK_LEN);
    assert_eq!(MAILBOX_ASK_LEN, 41);
    let back = MailboxAsk::decode(&a).unwrap();
    assert_eq!((back.slot, back.quota), (2, ask.quota));
    assert_eq!(back.granted_quota(), MAILBOX_QUOTA_PER_OWNER, "a larger ask is clamped");
    assert_eq!(MailboxAsk { quota: 7, ..back }.granted_quota(), 7);
    let mut v = a.clone();
    v[0] = 5;
    assert_eq!(MailboxAsk::decode(&v).unwrap_err().kind, ErrorKind::OutOfRange(Field::MailboxSlot));
    let mut v = a.clone();
    v[1..33].fill(0);
    assert_eq!(MailboxAsk::decode(&v).unwrap_err().kind, ErrorKind::OutOfRange(Field::DevlinkValue));
    assert!(MailboxAsk::decode(&a[..40]).is_err());
    let mut v = a.clone();
    v.push(0);
    assert!(MailboxAsk::decode(&v).is_err());
    assert!(MailboxAsk { slot: 5, key: sk(1), quota: 1 }.encode().is_err());

    for (name, ans) in [("mbox_answer_accept", MailboxAnswer { slot: 4, accept: true }), ("mbox_answer_full", MailboxAnswer { slot: 0, accept: false })] {
        let b = golden(name, &ans.encode().unwrap());
        assert_eq!(MailboxAnswer::decode(&b).unwrap(), ans);
    }
    for bad in [[0u8, 0], [0, 3], [5, 1]] {
        assert!(MailboxAnswer::decode(&bad).is_err(), "{bad:?}");
    }
    assert!(MailboxAnswer::decode(&[0, 1, 0]).is_err());
    let r = golden("mbox_release", &MailboxRelease { slot: 3 }.encode().unwrap());
    assert_eq!(MailboxRelease::decode(&r).unwrap(), MailboxRelease { slot: 3 });
    assert!(MailboxRelease::decode(&[5]).is_err());
    assert!(MailboxRelease::decode(&[]).is_err());

    let piece = BackupPiece { index: 1, count: 2, data: b"tail of the sealed backup".to_vec() };
    let mb = MailboxBackup { week: 2_930, piece_tag: pat(0x75), piece };
    let b = golden("mbox_backup", &mb.encode().unwrap());
    assert_eq!(MailboxBackup::decode(&b).unwrap(), mb);
    let mut v = b.clone();
    v.push(0);
    assert_eq!(MailboxBackup::decode(&v).unwrap_err().kind, ErrorKind::OutOfRange(Field::BackupLen));

    // the weekly retag of an unchanged backup (§6.1)
    let rt = MailboxBackupRetag { from_week: 2_930, to_week: 2_931, piece_tags: vec![pat(0x76), pat(0x77), pat(0x78)] };
    let t = golden("mbox_backup_retag", &rt.encode().unwrap());
    assert_eq!(t.len(), 9 + 3 * 8);
    assert_eq!(MailboxBackupRetag::decode(&t).unwrap(), rt);
    for bad in [
        MailboxBackupRetag { to_week: 2_930, ..rt.clone() },
        MailboxBackupRetag { to_week: 2_929, ..rt.clone() },
        MailboxBackupRetag { piece_tags: vec![], ..rt.clone() },
        MailboxBackupRetag { piece_tags: vec![pat(0x76), pat(0x77), pat(0x76)], ..rt.clone() },
        MailboxBackupRetag { piece_tags: (0..=BACKUP_PIECES_MAX as u8).map(|i| [i; 8]).collect(), ..rt.clone() },
    ] {
        assert!(bad.encode().is_err(), "{bad:?}");
    }
    let most = MailboxBackupRetag { piece_tags: (0..BACKUP_PIECES_MAX as u8).map(|i| [i; 8]).collect(), ..rt.clone() };
    assert_eq!(MailboxBackupRetag::decode(&most.encode().unwrap()).unwrap(), most);
    let mut v = t.clone();
    v.push(0);
    assert!(MailboxBackupRetag::decode(&v).is_err(), "trailing byte");
    assert!(MailboxBackupRetag::decode(&t[..t.len() - 1]).is_err(), "short");
    let mut v = t.clone();
    v[8] = 4;
    assert!(MailboxBackupRetag::decode(&v).is_err(), "count past the tags");

    // each rides in a content object, and the parsed content keeps no secret
    for (t, payload, want) in [
        (ctype::MAILBOX_ASK, a.clone(), Content::MailboxAsk),
        (ctype::MAILBOX_ANSWER, vec![1, 1], Content::MailboxAnswer { slot: 1, accept: true }),
        (ctype::MAILBOX_RELEASE, vec![4], Content::MailboxRelease { slot: 4 }),
        (ctype::MAILBOX_BACKUP, b.clone(), Content::MailboxBackup),
        (ctype::MAILBOX_BACKUP_RETAG, t.clone(), Content::MailboxBackupRetag),
    ] {
        let c = ContentObject { ctype: t, sent_ms: 1, parents: vec![], payload };
        assert_eq!(Content::parse(&ContentObject::decode(&c.encode().unwrap()).unwrap()).unwrap(), want);
    }
    let bad = ContentObject { ctype: ctype::MAILBOX_ASK, sent_ms: 1, parents: vec![], payload: vec![9; 41] };
    assert!(ContentObject::decode(&bad.encode().unwrap()).is_err());
    let unknown = ContentObject { ctype: 0x1B, sent_ms: 1, parents: vec![], payload: vec![] };
    assert_eq!(ContentObject::decode(&unknown.encode().unwrap()).unwrap_err().kind, ErrorKind::UnknownType);
    assert_eq!((ctype::SYNC, ctype::MAILBOX_ASK, ctype::MAILBOX_ANSWER, ctype::MAILBOX_RELEASE, ctype::MAILBOX_BACKUP, ctype::MAILBOX_BACKUP_RETAG), (0x15, 0x16, 0x17, 0x18, 0x19, 0x1A));
    // the owner's 512 KiB backup (2026-12-12): 73 pieces
    assert_eq!((BACKUP_V2_MAX, BACKUP_PIECES_MAX), (512 * 1024, 73));
}

fn backup_contact(i: u16, name_len: usize) -> BackupContact {
    let mut account_id = pat::<32>(0x20);
    account_id[..2].copy_from_slice(&i.to_be_bytes());
    BackupContact {
        account_id,
        name: UserText(vec![b'n'; name_len]),
        nickname: UserText::default(),
        verified: i.is_multiple_of(2),
        aks: aks(1),
        device_ids: vec![pat(0x21), pat(0x22)],
        reintro_secret: Some(sk(0x23)),
    }
}

fn backup() -> AccountBackupV2 {
    AccountBackupV2 {
        seq: 41,
        seq_device: pat(0x0d),
        made_week: 2_920,
        own_aks: own_aks(5),
        contacts: vec![backup_contact(1, 3), BackupContact { nickname: UserText(b"B".to_vec()), reintro_secret: None, device_ids: vec![pat(0x24)], ..backup_contact(2, 0) }],
        blocks: vec![BackupBlock { account_id: pat(0x45), blocked_ms: 1_770_000_000_003, source: 2 }],
        mailboxes: vec![mailbox_own(0), mailbox_own(4)],
        invites: vec![invite()],
        invite_prekeys: vec![BackupInvitePrekey { invite_tag: pat(0x50), prekey_id: 7, created_s: 1_770_000_004, seed: sk(0x54), superseded_ms: None, delete_after_ms: None }],
        settings: vec![Setting::ReadReceipts(true), Setting::DisappearDefault(0), Setting::DisplayName(UserText(b"Ada".to_vec()))],
        manifest_floor: 9,
        left_out: 3,
    }
}

#[test]
fn backup_v2_golden_and_round_trip() {
    let b = backup();
    let v = b.encode().unwrap();
    assert_eq!(v.len(), BACKUP_V2_STEP, "padded to one step");
    assert_eq!(v.len(), b.padded_len());
    golden("backup_v2", &v);
    let back = AccountBackupV2::decode(&v).unwrap();
    assert_eq!(back.encode().unwrap().to_vec(), v.to_vec());
    assert_eq!((back.contacts.len(), back.manifest_floor, back.left_out), (2, 9, 3));
    assert!(back.contacts[1].reintro_secret.is_none());
    // the body is exactly as long as its header says
    const H: usize = BACKUP_V2_HEADER_LEN;
    assert_eq!(H, 33);
    assert_eq!(u64::from_be_bytes(v[1..9].try_into().unwrap()), 41);
    assert_eq!(v[9..25], pat::<16>(0x0d));
    assert_eq!(u32::from_be_bytes(v[25..29].try_into().unwrap()), 2_920);
    assert_eq!((back.seq, back.seq_device, back.made_week), (41, pat(0x0d), 2_920));
    let body_len = u32::from_be_bytes(v[H - 4..H].try_into().unwrap()) as usize;
    assert_eq!(body_len, b.body_len());
    assert!(v[H + body_len..].iter().all(|&x| x == 0));
    // an empty account still has a body
    let empty = AccountBackupV2 { contacts: vec![], blocks: vec![], mailboxes: vec![], invites: vec![], invite_prekeys: vec![], settings: vec![], ..backup() };
    let e = empty.encode().unwrap();
    assert_eq!(e.len(), BACKUP_V2_STEP);
    assert_eq!(AccountBackupV2::decode(&e).unwrap().contacts.len(), 0);
}

#[test]
fn backup_v2_capacity() {
    // A contact with a 20-byte name, no nickname, two devices and a reintro secret.
    let per = backup_contact(0, 20).encoded_len();
    assert_eq!(per, 32 + 21 + 1 + 1 + ADDRESS_KEY_SET_LEN + 1 + 32 + 32);
    let mut b = AccountBackupV2 { contacts: vec![], ..backup() };
    let mut n = 0u16;
    loop {
        b.contacts.push(backup_contact(n, 20));
        if b.padded_len() > BACKUP_V2_MAX {
            b.contacts.pop();
            break;
        }
        n += 1;
    }
    assert!(n >= 600, "about 650 such contacts fit, not 1 600: {n}");
    let v = b.encode().unwrap();
    assert_eq!(v.len(), BACKUP_V2_MAX);
    assert_eq!(AccountBackupV2::decode(&v).unwrap().contacts.len(), usize::from(n));
    b.contacts.push(backup_contact(n, 20));
    assert_eq!(b.encode().unwrap_err().kind, ErrorKind::OutOfRange(Field::BackupLen));
}

#[test]
fn backup_v2_rejections() {
    let v = backup().encode().unwrap().to_vec();
    let body_len = backup().body_len();
    let err = |b: &[u8]| AccountBackupV2::decode(b).unwrap_err().kind;
    const H: usize = BACKUP_V2_HEADER_LEN;
    // the post's order: seq in 1..SYNC_COUNTER_MAX, a non-zero device
    let mut x = v.clone();
    x[1..9].fill(0);
    assert_eq!(err(&x), ErrorKind::OutOfRange(Field::BackupSeq));
    let mut x = v.clone();
    x[1..9].copy_from_slice(&SYNC_COUNTER_MAX.to_be_bytes());
    assert_eq!(err(&x), ErrorKind::OutOfRange(Field::BackupSeq));
    let mut x = v.clone();
    x[9..25].fill(0);
    assert_eq!(err(&x), ErrorKind::OutOfRange(Field::Device));
    assert!(AccountBackupV2 { seq: 0, ..backup() }.encode().is_err());
    assert!(AccountBackupV2 { seq_device: [0; 16], ..backup() }.encode().is_err());
    // version, total length, body length, padding
    let mut x = v.clone();
    x[0] = 1;
    assert_eq!(err(&x), ErrorKind::UnknownVersion);
    assert_eq!(err(&v[..v.len() - 1]), ErrorKind::OutOfRange(Field::BackupLen));
    assert_eq!(err(&[]), ErrorKind::OutOfRange(Field::BackupLen));
    let mut x = v.clone();
    x.extend_from_slice(&[0; BACKUP_V2_STEP]);
    assert_eq!(err(&x), ErrorKind::OutOfRange(Field::BackupLen), "pad only to the next step");
    assert_eq!(err(&vec![0; BACKUP_V2_MAX + BACKUP_V2_STEP]), ErrorKind::OutOfRange(Field::BackupLen));
    let mut x = v.clone();
    x[H - 4..H].copy_from_slice(&(BACKUP_V2_STEP as u32).to_be_bytes());
    assert_eq!(err(&x), ErrorKind::OutOfRange(Field::BackupLen));
    let mut x = v.clone();
    x[H - 4..H].copy_from_slice(&(body_len as u32 + 1).to_be_bytes());
    assert_eq!(err(&x), ErrorKind::TrailingBytes);
    let mut x = v.clone();
    *x.last_mut().unwrap() = 1;
    assert_eq!(err(&x), ErrorKind::PaddingNonZero);
    // sections: order, and the single-entry ones hold one
    let mut x = v.clone();
    x[H] = section::CONTACTS;
    assert_eq!(err(&x), ErrorKind::OutOfRange(Field::BackupSection));
    let mut x = v.clone();
    x[H + 1..H + 3].copy_from_slice(&2u16.to_be_bytes());
    assert_eq!(err(&x), ErrorKind::OutOfRange(Field::BackupSection));
    // a contact: name too long, an unknown flag, no or duplicate devices, a zero secret
    let c0 = H + 3 + OWN_ADDRESS_KEY_SET_LEN + 3;
    let mut x = v.clone();
    x[c0 + 32] = (DISPLAY_NAME_MAX + 1) as u8;
    assert_eq!(err(&x), ErrorKind::OutOfRange(Field::Name));
    let flags = c0 + 32 + 1 + 3 + 1;
    let mut x = v.clone();
    x[flags] |= 4;
    assert_eq!(err(&x), ErrorKind::ReservedNonZero);
    let dc = flags + 1 + ADDRESS_KEY_SET_LEN;
    let mut x = v.clone();
    x[dc] = 0;
    assert_eq!(err(&x), ErrorKind::OutOfRange(Field::DeviceCount));
    let mut x = v.clone();
    x[dc + 17..dc + 33].copy_from_slice(&pat::<16>(0x21));
    assert_eq!(err(&x), ErrorKind::Duplicate(Field::Device));
    let mut x = v.clone();
    x[dc + 33..dc + 65].fill(0);
    assert_eq!(err(&x), ErrorKind::OutOfRange(Field::DevlinkValue));
    // encoder checks
    let mut b = backup();
    b.mailboxes = vec![mailbox_own(1), mailbox_own(1)];
    assert!(b.encode().is_err(), "duplicate slot");
    let mut b = backup();
    b.mailboxes = (0..6).map(|_| mailbox_own(0)).collect();
    assert!(b.encode().is_err(), "more than MAILBOXES_MAX");
    let mut b = backup();
    b.invites = vec![InviteRow { kind: 1, access_key: None, ..invite() }];
    assert_eq!(b.encode().unwrap_err().kind, ErrorKind::OutOfRange(Field::Kind), "single-use invites are not backed up");
    let mut b = backup();
    b.contacts[0].device_ids = vec![];
    assert!(b.encode().is_err());
    let mut b = backup();
    b.contacts[0].device_ids = vec![[0; 16]];
    assert!(b.encode().is_err());
}

#[test]
fn backup_pieces() {
    assert_eq!(BACKUP_PIECE_DATA_MAX, 7_197);
    assert_eq!(BACKUP_V2_SEALED_MAX, 524_316);
    assert_eq!(BACKUP_PIECES_MAX, 73);
    let sealed: Vec<u8> = (0..BACKUP_V2_SEALED_MAX).map(|i| (i * 7 % 251) as u8).collect();
    let pieces = BackupPiece::split(&sealed).unwrap();
    assert_eq!(pieces.len(), BACKUP_PIECES_MAX);
    for p in &pieces {
        let e = p.encode().unwrap();
        assert!(e.len() <= BACKUP_PIECE_MAX, "one cached bundle");
        assert_eq!(&BackupPiece::decode(&e).unwrap(), p);
    }
    let mut shuffled = pieces.clone();
    shuffled.reverse();
    shuffled.swap(3, 17);
    assert_eq!(BackupPiece::join(&shuffled).unwrap(), sealed);
    // missing, repeated, mismatched count
    assert!(BackupPiece::join(&pieces[1..]).is_err());
    let mut x = pieces.clone();
    x[1] = x[0].clone();
    assert_eq!(BackupPiece::join(&x).unwrap_err().kind, ErrorKind::Duplicate(Field::BackupPiece));
    let mut x = pieces.clone();
    x[2].count = BACKUP_PIECES_MAX as u8 - 1;
    assert!(BackupPiece::join(&x).is_err());
    assert!(BackupPiece::join(&[]).is_err());
    // shapes: index below count, every piece but the last full, nothing past the limits
    assert!(BackupPiece { index: 2, count: 2, data: vec![1] }.encode().is_err());
    assert!(BackupPiece { index: 0, count: 0, data: vec![1] }.encode().is_err());
    assert!(BackupPiece { index: 0, count: BACKUP_PIECES_MAX as u8 + 1, data: vec![1; BACKUP_PIECE_DATA_MAX] }.encode().is_err());
    assert!(BackupPiece { index: 0, count: 2, data: vec![1; 10] }.encode().is_err());
    assert!(BackupPiece { index: 1, count: 2, data: vec![] }.encode().is_err());
    assert!(BackupPiece { index: 0, count: 1, data: vec![1; BACKUP_PIECE_DATA_MAX + 1] }.encode().is_err());
    assert_eq!(BackupPiece::decode(&[1, 0, 1, 5]).unwrap_err().kind, ErrorKind::UnknownVersion);
    assert!(BackupPiece::split(&[]).is_err());
    assert!(BackupPiece::split(&vec![0; BACKUP_V2_SEALED_MAX + 1]).is_err());
    let small = BackupPiece::split(&[9; 100]).unwrap();
    assert_eq!(small.len(), 1);
    golden("backup_piece", &small[0].encode().unwrap());
}

#[test]
fn reintroduce() {
    assert_eq!(REINTRODUCE_MAX, 25_152);
    let plain = ReintroducePlain { manifest: manifest_min(), prekey: prekey() };
    let p = plain.encode().unwrap();
    golden("reintroduce_plain", &p);
    assert_eq!(p.len(), 4 + MANIFEST_MIN_LEN + PREKEY_RECORD_LEN);
    let back = ReintroducePlain::decode(&p).unwrap();
    assert_eq!(back.manifest, plain.manifest);
    assert_eq!(back.prekey, plain.prekey);
    // a one-device manifest fits in 60 fragments; a full one does not fit at all
    let total = REINTRODUCE_HEADER_LEN + p.len() + AEAD_TAG_LEN;
    assert_eq!(total, 23_419);
    assert_eq!(total.div_ceil(FRAGMENT_DATA_LEN), 60);
    assert_eq!(ReintroducePlain { manifest: manifest_max(), prekey: prekey() }.encode().unwrap_err().kind, ErrorKind::OutOfRange(Field::ReintroduceLen));
    let mut x = p.clone();
    x.push(0);
    assert!(ReintroducePlain::decode(&x).is_err());
    let mut x = p.clone();
    x[..4].copy_from_slice(&(MANIFEST_MIN_LEN as u32 - 1).to_be_bytes());
    assert!(ReintroducePlain::decode(&x).is_err());

    let r = Reintroduce { nonce: pat(0x76), ct: (0..p.len() + AEAD_TAG_LEN).map(|i| (i % 253) as u8).collect() };
    let e = golden("reintroduce", &r.encode().unwrap());
    assert_eq!(e.len(), 23_419);
    assert_eq!(Reintroduce::decode(&e).unwrap(), r);
    let mut x = e.clone();
    x[0] = 1;
    assert_eq!(Reintroduce::decode(&x).unwrap_err().kind, ErrorKind::UnknownSuite);
    let mut x = e.clone();
    x[1] = 2;
    assert_eq!(Reintroduce::decode(&x).unwrap_err().kind, ErrorKind::UnknownVersion);
    assert_eq!(Reintroduce::decode(&e[..REINTRODUCE_HEADER_LEN + REINTRODUCE_CT_MIN - 1]).unwrap_err().kind, ErrorKind::OutOfRange(Field::ReintroduceLen));
    assert!(Reintroduce::decode(&vec![2; REINTRODUCE_MAX + 1]).is_err());
    assert!(Reintroduce { nonce: [0; 24], ct: vec![0; REINTRODUCE_MAX] }.encode().is_err());
    assert!(Reintroduce { nonce: [0; 24], ct: vec![0; 10] }.encode().is_err());
    // the AD binds both accounts and the direction
    let ad = reintroduce_aad(&pat(1), &pat(2));
    golden("reintroduce_aad", &ad);
    assert_ne!(ad, reintroduce_aad(&pat(2), &pat(1)));
    assert_eq!(&ad[..2], &[REINTRODUCE_SUITE, REINTRODUCE_VERSION]);
    // its fragments use obj 0x04
    let f = Fragment { obj: 0x04, object_id: pat(1), index: 0, count: 60, total_len: 23_419, data: boxed(2) };
    let env = Envelope::Fragment(f.clone()).encode().unwrap();
    assert!(Envelope::decode(&env).is_ok());
    let env5 = Envelope::Fragment(Fragment { obj: 0x05, ..f }).encode();
    assert!(env5.is_err() || Envelope::decode(&env5.unwrap()).is_err());
}

#[test]
fn constants() {
    const DAY: u64 = 86_400;
    assert_eq!(MAILBOX_OWNER_IDLE, Duration::from_secs(60 * DAY));
    assert_eq!(SYNC_TOMBSTONE, Duration::from_secs(90 * DAY));
    assert_eq!(MBOX_EXPIRY_JITTER, Duration::from_secs(6 * 3_600));
    assert_eq!(MBOX_HANDOVER_SKIP, 4);
    assert_eq!(BACKUP_V2_MAX, 512 * 1024);
    assert_eq!(BACKUP_FULL_REPOST, Duration::from_secs(28 * DAY));
    assert_eq!(BACKUP_V2_STEP, 16 * 1024);
    assert_eq!(BACKUP_V2_SEAL_OVERHEAD, 28);
    assert_eq!(BACKUP_PIECE_MAX, INVITE_BUNDLE_MAX);
}

#[test]
fn secrets_and_user_text_are_not_printed() {
    // a constant secret cannot match the varying pattern bytes of public keys
    let hot = || SecretKey32::from_bytes([0x5A; 32]);
    let secret = format!("{:?}", [0x5Au8; 32]);
    let items = [
        format!("{:?}", SyncOp { id: id(1), body: SyncBody::ContactAdded(ContactAdded { row: ContactRow { reintro_secret: Some(hot()), display_name: UserText(b"Beatrice".to_vec()), ..contact() }, manifest: manifest_min(), aks: vec![aks(1)] }) }),
        format!("{:?}", SyncOp { id: id(1), body: SyncBody::InviteCreated(InviteRow { seed: hot(), access_key: Some(hot()), label: UserText(b"Beatrice".to_vec()), ..invite() }) }),
        format!("{:?}", SyncOp { id: id(1), body: SyncBody::InvitePrekey { invite_tag: pat(1), prekey_id: 1, created_s: 1, seed: hot(), superseded_ms: None, delete_after_ms: None } }),
        format!("{:?}", SyncOp { id: id(1), body: SyncBody::MailboxChoice(MailboxOwn { key: hot(), ..mailbox_own(0) }) }),
        format!("{:?}", SyncOp { id: id(1), body: SyncBody::ContactUpdate { account_id: pat(1), nickname: UserText(b"Beatrice".to_vec()), verified: true } }),
        format!("{:?}", MailboxAsk { slot: 0, key: hot(), quota: 1 }),
        format!("{:?}", SyncOp { id: id(1), body: SyncBody::MailboxDuty(MailboxDuty { owner: pat(1), key: hot(), slot: 0, accepted_ms: 1, last_owner_seen_ms: 1, state: 1 }) }),
        format!("{:?}", SyncOp { id: id(1), body: SyncBody::DeviceLabel { device_id: pat(1), label: UserText(b"Beatrice".to_vec()) } }),
        format!("{:?}", SyncOp { id: id(1), body: SyncBody::Setting(Setting::DisplayName(UserText(b"Beatrice".to_vec()))) }),
        format!("{:?}", AccountBackupV2 { contacts: vec![BackupContact { name: UserText(b"Beatrice".to_vec()), reintro_secret: Some(hot()), ..backup_contact(1, 0) }], ..backup() }),
    ];
    for (i, dbg) in items.iter().enumerate() {
        assert!(!dbg.contains(&secret[1..40]), "item {i} prints a secret");
        assert!(!dbg.contains("Beatrice"), "item {i} prints user text");
    }
}
