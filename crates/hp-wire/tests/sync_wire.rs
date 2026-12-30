//! M5a sync ops, mailbox content types, backup v2 and backup pieces
//! (docs/spec/M5a-devices-mailboxes.md §4.2, §5.2, §6, §7.4): golden vectors, round trips,
//! rejections, sizes.

mod common;

use std::time::Duration;

use common::*;
use hp_wire::backup::*;
use hp_wire::block::Marks;
use hp_wire::consts::*;
use hp_wire::devrecord::*;
use hp_wire::identity::{AddressKeySet, OwnAddressKeySet, SecretKey32};
use hp_wire::session::{ctype, Content, ContentObject};
use hp_wire::sync::*;
use hp_wire::{ErrorKind, Field};

fn sk(seed: u8) -> SecretKey32 {
    SecretKey32::from_bytes(pat(seed))
}

fn aks(v: u64) -> AddressKeySet {
    AddressKeySet {
        aks_version: v,
        manifest_version: 7,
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
        unanswered: false,
    }
}

fn invite() -> InviteRow {
    InviteRow {
        invite_tag: pat(0x50),
        kind: 2,
        seed: sk(0x51),
        access_key: Some(sk(0x52)),
        key_secret: Some(sk(0x55)),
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

fn digest() -> SyncDigest {
    let mut digests = [[0u8; SYNC_DIGEST_LEN]; DIGEST_KINDS.len()];
    for (i, d) in digests.iter_mut().enumerate() {
        *d = pat(0x80 + i as u8);
    }
    SyncDigest { digests }
}

fn entry(seed: u8, counter: u64) -> ListEntry {
    ListEntry { key_hash: pat(seed), stamp: ListStamp::Counter(counter), device_id: pat(seed.wrapping_add(1)) }
}

/// Three entries of `ContactRemoved`, in ascending order; the second and third share a key hash
/// (a forced collision: both are listed).
fn list_entries() -> Vec<ListEntry> {
    let mut e = vec![entry(0x90, 12), entry(0x91, 7), ListEntry { stamp: ListStamp::Counter(9), ..entry(0x91, 7) }];
    e.sort_by_key(|x| x.to_bytes());
    assert_eq!(e[1].key_hash, e[2].key_hash);
    e
}

fn list() -> SyncList {
    SyncList { kind: sync_kind::CONTACT_REMOVED, page: 0, pages: 1, entries: list_entries() }
}

fn aks_list() -> SyncList {
    SyncList {
        kind: sync_kind::AKS_UPDATE,
        page: 0,
        pages: 1,
        entries: vec![ListEntry { key_hash: pat(0x92), stamp: ListStamp::Aks { manifest_version: 4, aks_version: 1_770_000_100 }, device_id: pat(0x93) }],
    }
}

fn block() -> BlockOp {
    let mut told = vec![pat::<16>(0x57), pat(0x58)];
    told.sort();
    BlockOp { account_id: pat(0x45), blocked_ms: 1_770_000_000_003, source: 1, again: true, secret: sk(0x56), told }
}

/// A key's number, with its kind on top.
const GIVEN: u32 = 0x1234_5678;
const PUBLIC: u32 = 1 << 30 | 0x0234_5678;

fn came(way: Way) -> SyncBody {
    SyncBody::Came { account_id: pat(0x40), at_ms: 1_770_000_000_020, way }
}

fn by_friend() -> Way {
    Way::Friend { friend: pat(0x59), day: 20_452, n: 9, named: true }
}

fn shared() -> LinkShared {
    LinkShared { number: GIVEN, link: pat(0x50), shared_ms: 1_770_000_000_021, public: false, to: SharedTo::Account(pat(0x40)), app: UserText(b"WhatsApp".to_vec()), note: UserText(b"for Bea".to_vec()) }
}

fn door_places() -> DoorPlaces {
    let mut p = Box::new([([0u8; 8], 0u32); MARK_SLOTS]);
    for (i, x) in p.iter_mut().enumerate() {
        x.0 = pat(0x5A + i as u8);
        x.0[0] = 2 * i as u8;
        x.1 = 20_452 + i as u32;
    }
    DoorPlaces::new(p).unwrap()
}

fn blocked_by(state: BlockedState) -> SyncBody {
    SyncBody::BlockedBy { account_id: pat(0x40), s_id: pat(0x5B), day: 20_453, state }
}

fn bodies() -> Vec<(&'static str, SyncBody)> {
    vec![
        ("sync_contact_added", SyncBody::ContactAdded(ContactAdded { row: contact(), manifest: manifest_max(), aks: vec![aks(2), aks(1)] })),
        ("sync_contact_prekey", SyncBody::ContactPrekey { account_id: pat(0x40), record: prekey() }),
        ("sync_contact_update", SyncBody::ContactUpdate { account_id: pat(0x40), nickname: UserText(b"Bee".to_vec()), verified: true }),
        ("sync_contact_removed", SyncBody::ContactRemoved { account_id: pat(0x40) }),
        ("sync_block", SyncBody::Block(block())),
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
        ("sync_digest", SyncBody::SyncDigest(digest())),
        ("sync_list", SyncBody::SyncList(list())),
        ("sync_came", came(by_friend())),
        ("sync_mark", SyncBody::Mark { account_id: pat(0x40), device_id: pat(0x5C), marks: Marks::new(vec![pat(0x5D), pat(0x5E)]).unwrap() }),
        ("sync_answered", SyncBody::Answered { account_id: pat(0x40) }),
        ("sync_link_shared", SyncBody::LinkShared(shared())),
        ("sync_door_opened", SyncBody::DoorOpened { group: pat(0x5F), at_ms: 1_770_000_000_022 }),
        ("sync_heard_ahead", SyncBody::HeardAhead { kind: sync_kind::BLOCK, op: id(41), heard_ms: 1_770_000_000_023 }),
        ("sync_door_list", SyncBody::DoorList(door_places())),
        ("sync_blocked_by", blocked_by(BlockedState::Stands(sk(0x62)))),
    ]
}

fn op_err(b: &[u8]) -> ErrorKind {
    SyncOp::decode(b).unwrap_err().kind
}

#[test]
fn sync_golden_and_round_trips() {
    let all = bodies();
    let kinds: Vec<u8> = all.iter().map(|(_, b)| b.kind()).collect();
    let want = (sync_kind::CONTACT_ADDED..=sync_kind::BLOCKED_BY).filter(|&k| k != 30);
    assert_eq!(kinds, want.collect::<Vec<_>>(), "every kind has a vector, in order");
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
    assert_eq!(big.encoded_len(), 40_515);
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
    // version (those before M5c were never released and are refused), kind (30 is kept for piece 4)
    assert_eq!(SYNC_VERSION, 0x03);
    for ver in [0u8, 1, 2, 4, 0xFF] {
        let mut v = base.clone();
        v[0] = ver;
        assert_eq!(op_err(&v), ErrorKind::UnknownVersion, "{ver}");
    }
    for k in [0u8, 30, 32, 0xFF] {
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
    assert!(op(SyncBody::Block(BlockOp { source: 4, ..block() })).encode().is_err());
    assert!(op(SyncBody::DeviceLabel { device_id: [0; 16], label: UserText::default() }).encode().is_err());
    assert!(op(SyncBody::ConversationSetting { conv_id: [0; 16], peer: pat(1), disappearing_s: 0 }).encode().is_err());
    assert!(op(SyncBody::ContactUpdate { account_id: pat(1), nickname: UserText(vec![b'x'; DISPLAY_NAME_MAX + 1]), verified: false }).encode().is_err());
}

/// The lost-op repair kinds (§4.4): golden vectors beyond the one per kind, body-only codecs,
/// sizes.
#[test]
fn sync_digest_and_list() {
    // kinds 12, 19, 20 (and the repair kinds) are not in the digest, all of M5c's are
    assert_eq!(DIGEST_KINDS.len(), 25);
    for k in (1..=sync_kind::BLOCKED_BY).filter(|&k| k != 30) {
        let left_out = [sync_kind::REQUEST_DONE, sync_kind::BACKUP_POSTED, sync_kind::CONTACT_PRESENCE, sync_kind::SYNC_DIGEST, sync_kind::SYNC_LIST];
        assert_eq!(in_digest(k), !left_out.contains(&k), "{k}");
    }
    assert!(DIGEST_KINDS.windows(2).all(|w| w[0] < w[1]));
    // the digest: 426 B, 456 as an op
    let d = digest();
    assert_eq!(SYNC_DIGEST_BODY_LEN, 426);
    let op = SyncOp { id: id(5), body: SyncBody::SyncDigest(d.clone()) };
    assert_eq!(op.encoded_len(), 456);
    let v = op.encode().unwrap();
    assert_eq!(&v[SYNC_HEADER_LEN..], &d.encode()[..]);
    assert_eq!(SyncDigest::decode(&d.encode()).unwrap(), d);
    assert_eq!(d.get(sync_kind::CONTACT_ADDED), Some(&pat(0x80)));
    assert_eq!(d.get(sync_kind::SETTING), Some(&pat(0x80 + 11)));
    assert_eq!(d.get(sync_kind::CAME), Some(&pat(0x80 + 17)));
    assert_eq!(d.get(sync_kind::BLOCKED_BY), Some(&pat(0x80 + 24)));
    assert_eq!((d.get(sync_kind::REQUEST_DONE), d.get(30)), (None, None));
    assert!(!in_digest(30) && !in_digest(32));
    // the kind 7 list: 40-byte entries, the version pair in place of the counter
    let a = aks_list();
    let op = SyncOp { id: id(6), body: SyncBody::SyncList(a.clone()) };
    let v = golden("sync_list_aks", &op.encode().unwrap());
    assert_eq!(v.len(), SYNC_HEADER_LEN + SYNC_LIST_HEADER_LEN + 40);
    assert_eq!(&v[SYNC_HEADER_LEN + SYNC_LIST_HEADER_LEN + 8..SYNC_HEADER_LEN + SYNC_LIST_HEADER_LEN + 16], &4u64.to_be_bytes());
    assert_eq!(&v[SYNC_HEADER_LEN + SYNC_LIST_HEADER_LEN + 16..SYNC_HEADER_LEN + SYNC_LIST_HEADER_LEN + 24], &1_770_000_100u64.to_be_bytes());
    match SyncOp::decode(&v).unwrap().body {
        SyncBody::SyncList(back) => assert_eq!(back, a),
        b => panic!("{b:?}"),
    }
    assert_eq!(list_entry_len(sync_kind::AKS_UPDATE), 40);
    assert_eq!(list_entry_len(sync_kind::CONTACT_ADDED), 32);
    // an empty list (a side with no entries of a kind)
    let empty = SyncList { kind: sync_kind::INVITE_REVOKED, page: 0, pages: 1, entries: vec![] };
    let v = golden("sync_list_empty", &SyncOp { id: id(7), body: SyncBody::SyncList(empty.clone()) }.encode().unwrap());
    assert_eq!(v.len(), SYNC_HEADER_LEN + SYNC_LIST_HEADER_LEN + SYNC_LIST_PAD * 32, "an empty page is padded to 64 entries");
    assert_eq!(SyncList::decode(&empty.encode().unwrap()).unwrap(), empty);
    // a full page fits one content payload; page 0 of 2 must be full, the last page not empty
    let full: Vec<ListEntry> = (0..SYNC_LIST_MAX as u32)
        .map(|i| {
            let mut h = [0u8; 8];
            h[4..].copy_from_slice(&i.to_be_bytes());
            ListEntry { key_hash: h, stamp: ListStamp::Counter(1), device_id: pat(1) }
        })
        .collect();
    let page0 = SyncList { kind: sync_kind::CONTACT_PREKEY, page: 0, pages: 2, entries: full.clone() };
    let op = SyncOp { id: id(8), body: SyncBody::SyncList(page0.clone()) };
    assert_eq!(op.encoded_len(), 63_523);
    let v = op.encode().unwrap();
    assert!(v.len() <= SYNC_OP_MAX);
    assert!(SyncOp::decode(&v).is_ok());
    assert_eq!(SyncList::decode(&page0.encode().unwrap()).unwrap(), page0);
    let last = SyncList { page: 1, entries: vec![entry(0xF0, 3)], ..page0.clone() };
    assert!(last.encode().is_ok());
    // body-only decoders reject trailing bytes
    let mut b = d.encode();
    b.push(0);
    assert!(SyncDigest::decode(&b).is_err());
    let mut b = list().encode().unwrap();
    b.push(0);
    assert!(SyncList::decode(&b).is_err());
    // the key hash is not printed
    let dbg = format!("{:?}", list());
    assert!(!dbg.contains(&format!("{:?}", list_entries()[0].key_hash)[1..20]), "{dbg}");
}

/// M5c's kinds (`docs/spec/M5c-layouts.md` §4): the other shapes of each, and what is refused.
#[test]
fn blocking_ops() {
    const B: usize = SYNC_HEADER_LEN;
    let op = |body| SyncOp { id: id(7), body };
    let bytes = |body| op(body).encode().unwrap().to_vec();
    let refused = |v: &[u8], at: usize, new: &[u8]| {
        let mut x = v.to_vec();
        x[B + at..B + at + new.len()].copy_from_slice(new);
        match SyncOp::decode(&x) {
            Err(e) => e.kind,
            Ok(o) => panic!("taken: kind {}, byte {at} = {new:?}", o.body.kind()),
        }
    };
    // lengths, by the table
    let mut lens: Vec<(u8, usize)> = bodies().iter().map(|(_, b)| (b.kind(), b.body_len())).filter(|(k, _)| *k == 5 || *k >= 23).collect();
    lens.sort_unstable();
    assert_eq!(lens, [(5, 203), (23, 79), (24, 65), (25, 32), (26, 152), (27, 40), (28, 33), (29, 1_536), (31, 77)]);

    // the shapes that `bodies` doesn't have
    let more = [
        ("sync_block_first", SyncBody::Block(BlockOp { again: false, source: 3, told: vec![], ..block() })),
        ("sync_came_given", came(Way::Given { number: GIVEN })),
        ("sync_came_public", came(Way::Public { number: PUBLIC })),
        ("sync_came_group", came(Way::Group { group: pat(0x5F) })),
        ("sync_mark_one", SyncBody::Mark { account_id: pat(0x40), device_id: pat(0x5C), marks: Marks::new(vec![pat(0x5D)]).unwrap() }),
        ("sync_link_shared_public", SyncBody::LinkShared(LinkShared { number: PUBLIC, public: true, to: SharedTo::Unknown, app: UserText::default(), note: UserText::default(), ..shared() })),
        ("sync_link_shared_group", SyncBody::LinkShared(LinkShared { public: true, to: SharedTo::Group(pat(0x5F)), ..shared() })),
        ("sync_door_opened_public", SyncBody::DoorOpened { group: [0; 32], at_ms: 1_770_000_000_022 }),
        ("sync_blocked_by_ended", blocked_by(BlockedState::Ended)),
        ("sync_setting_ask_first", SyncBody::Setting(Setting::AskFirst(true))),
    ];
    for (name, body) in more {
        let o = op(body);
        let v = golden(name, &o.encode().unwrap());
        assert_eq!(v.len(), o.encoded_len(), "{name}");
        assert_eq!(SyncOp::decode(&v).unwrap().encode().unwrap().to_vec(), v, "{name}");
    }

    // Block: source, again, S, and the devices that were told
    let v = bytes(SyncBody::Block(block()));
    for (at, new, want) in [
        (40, vec![0u8], ErrorKind::OutOfRange(Field::DevlinkValue)),
        (40, vec![4], ErrorKind::OutOfRange(Field::DevlinkValue)),
        (41, vec![2], ErrorKind::OutOfRange(Field::DevlinkValue)),
        (42, vec![0; 32], ErrorKind::OutOfRange(Field::BlockSecret)),
        (74, vec![9], ErrorKind::OutOfRange(Field::DeviceCount)),
        (74, vec![1], ErrorKind::PaddingNonZero),
        (74, vec![3], ErrorKind::OutOfRange(Field::Device)),
        (75, vec![0; 16], ErrorKind::OutOfRange(Field::Device)),
        (75, vec![0xFF; 16], ErrorKind::NotSorted(Field::Device)),
        (75, v[B + 91..B + 107].to_vec(), ErrorKind::NotSorted(Field::Device)),
        (202, vec![1], ErrorKind::PaddingNonZero),
    ] {
        assert_eq!(refused(&v, at, &new), want, "block, byte {at}");
    }
    let nine = (1..=9).map(|i| [i; 16]).collect();
    let backwards = block().told.into_iter().rev().collect();
    for told in [nine, backwards, vec![[0; 16]]] {
        assert!(op(SyncBody::Block(BlockOp { told, ..block() })).encode().is_err());
    }
    let full: Vec<_> = (1..=8).map(|i| [i; 16]).collect();
    let v = bytes(SyncBody::Block(BlockOp { told: full.clone(), ..block() }));
    assert!(matches!(SyncOp::decode(&v).unwrap().body, SyncBody::Block(b) if b.told == full));
    assert!(op(SyncBody::Block(BlockOp { secret: SecretKey32::from_bytes([0; 32]), ..block() })).encode().is_err());

    // Came: the way, what goes with it, and nothing that doesn't
    let v = bytes(came(by_friend()));
    for w in [0u8, 5, 0xFF] {
        refused(&v, 40, &[w]);
    }
    for (at, new) in [(41, vec![0u8; 32]), (77, vec![INTRO_A_DAY]), (78, vec![2])] {
        refused(&v, at, &new);
    }
    for (name, way) in [("given", Way::Given { number: GIVEN }), ("public", Way::Public { number: PUBLIC }), ("group", Way::Group { group: pat(0x5F) })] {
        let v = bytes(came(way));
        for at in 73..79 {
            refused(&v, at, &[1]);
        }
        if name != "group" {
            // the number's kind has to fit the way, and nothing follows it
            refused(&v, 41, &[v[B + 41] ^ 0x40]);
            refused(&v, 41, &[v[B + 41] | 0x80]);
            refused(&v, 45, &[1]);
            refused(&v, 72, &[1]);
        } else {
            refused(&v, 41, &[0; 32]);
        }
    }
    for bad in [
        Way::Given { number: PUBLIC },
        Way::Public { number: GIVEN },
        Way::Given { number: 2 << 30 },
        Way::Group { group: [0; 32] },
        Way::Friend { friend: [0; 32], day: 1, n: 0, named: false },
        Way::Friend { friend: pat(1), day: 1, n: INTRO_A_DAY, named: false },
    ] {
        assert!(op(came(bad)).encode().is_err());
    }
    // its key: `account ‖ at_ms ‖ way ‖ by[..15]`; two ways, two times or two accounts are two rows
    let k = came_key(&pat(0x40), 5, &by_friend());
    assert_eq!(k.to_vec(), [&pat::<32>(0x40)[..], &5u64.to_be_bytes(), &[4], &pat::<32>(0x59)[..15]].concat());
    assert_eq!(whole_op_key(&op(came(by_friend()))).unwrap(), came_key(&pat(0x40), 1_770_000_000_020, &by_friend()));
    let keys = [k, came_key(&pat(0x40), 6, &by_friend()), came_key(&pat(0x41), 5, &by_friend()), came_key(&pat(0x40), 5, &Way::Given { number: GIVEN }), came_key(&pat(0x40), 5, &Way::Given { number: GIVEN + 1 })];
    assert_eq!(keys.iter().collect::<std::collections::BTreeSet<_>>().len(), 5);

    // Mark
    let v = bytes(bodies().remove(23).1);
    assert_eq!(v[1], sync_kind::MARK);
    for (at, new) in [(32, vec![0u8; 16]), (48, vec![0]), (48, vec![3]), (48, vec![1]), (57, v[B + 49..B + 57].to_vec())] {
        refused(&v, at, &new);
    }
    assert!(op(SyncBody::Mark { account_id: pat(1), device_id: [0; 16], marks: Marks::new(vec![pat(1)]).unwrap() }).encode().is_err());

    // LinkShared
    let v = bytes(SyncBody::LinkShared(shared()));
    for (at, new) in [
        (0, vec![0x80u8]),
        (4, vec![0; 8]),
        (20, vec![2]),
        (21, vec![0]),
        (21, vec![3]),
        (22, vec![0; 32]),
        (54, vec![LINK_APP_MAX as u8 + 1]),
        (55 + LINK_APP_MAX - 1, vec![1]),
        (87, vec![LINK_NOTE_MAX as u8 + 1]),
        (151, vec![1]),
    ] {
        refused(&v, at, &new);
    }
    refused(&bytes(SyncBody::LinkShared(LinkShared { number: PUBLIC, public: true, ..shared() })), 20, &[0]);
    for bad in [
        LinkShared { number: PUBLIC, ..shared() },
        LinkShared { number: 3 << 30, public: true, ..shared() },
        LinkShared { link: [0; 8], ..shared() },
        LinkShared { to: SharedTo::Account([0; 32]), ..shared() },
        LinkShared { to: SharedTo::Group([0; 32]), ..shared() },
        LinkShared { app: UserText(vec![b'x'; LINK_APP_MAX + 1]), ..shared() },
        LinkShared { note: UserText(vec![b'x'; LINK_NOTE_MAX + 1]), ..shared() },
    ] {
        assert!(op(SyncBody::LinkShared(bad)).encode().is_err());
    }

    // HeardAhead names only what the door counts
    let v = bytes(SyncBody::HeardAhead { kind: sync_kind::CAME, op: id(3), heard_ms: 4 });
    for k in 0..=0xFF {
        let fine = [sync_kind::BLOCK, sync_kind::CAME, sync_kind::DOOR_OPENED].contains(&k);
        assert_eq!(can_be_ahead(k), fine, "{k}");
        let mut x = v.clone();
        x[B] = k;
        assert_eq!(SyncOp::decode(&x).is_ok(), fine, "{k}");
        assert_eq!(op(SyncBody::HeardAhead { kind: k, op: id(3), heard_ms: 4 }).encode().is_ok(), fine, "{k}");
    }
    refused(&v, 1, &[0; 8]);
    refused(&v, 1, &SYNC_COUNTER_MAX.to_be_bytes());
    refused(&v, 9, &[0; 16]);
    assert_eq!(whole_op_key(&op(SyncBody::HeardAhead { kind: 23, op: id(3), heard_ms: 4 })).unwrap(), [&[23][..], &3u64.to_be_bytes(), &pat::<16>(0x70), &pat::<16>(0x70)].concat());

    // DoorList: strictly ascending by mark, whatever the days say
    let v = bytes(SyncBody::DoorList(door_places()));
    assert_eq!(refused(&v, 0, &v[B + 12..B + 24]), ErrorKind::NotSorted(Field::Mark));
    assert_eq!(refused(&v, 0, &v[B + 12..B + 20]), ErrorKind::NotSorted(Field::Mark), "one mark twice");
    let mut p = Box::new(*door_places().places());
    p.swap(3, 4);
    assert!(DoorPlaces::new(p).is_err());

    // BlockedBy: a secret exactly while it stands; the state is in the key
    let v = bytes(blocked_by(BlockedState::Stands(sk(0x62))));
    refused(&v, 44, &[0]);
    refused(&v, 44, &[3]);
    refused(&v, 44, &[2]);
    refused(&v, 45, &[0; 32]);
    refused(&bytes(blocked_by(BlockedState::Ended)), 44, &[1]);
    assert!(op(blocked_by(BlockedState::Stands(SecretKey32::from_bytes([0; 32])))).encode().is_err());
    let key = |s| whole_op_key(&op(blocked_by(s))).unwrap();
    let (one, two) = (key(BlockedState::Stands(sk(0x62))), key(BlockedState::Ended));
    assert_eq!((one[..40].to_vec(), one[40], two[40]), ([&pat::<32>(0x40)[..], &pat::<8>(0x5B)].concat(), 1, 2));
    assert_eq!(one[..40], two[..40]);

    // which ops go whole to a new device
    for (_, body) in bodies() {
        let k = body.kind();
        assert_eq!(whole_op_key(&op(body)).is_some(), whole_op_kind(k), "{k}");
        assert!(!backup_op_kind(k) || whole_op_kind(k), "{k}");
    }
}

fn list_err(b: &[u8]) -> ErrorKind {
    SyncList::decode(b).unwrap_err().kind
}

#[test]
fn sync_digest_rejections() {
    let d = digest().encode();
    let op = SyncOp { id: id(5), body: SyncBody::SyncDigest(digest()) }.encode().unwrap().to_vec();
    // the count is exactly the 25 kinds
    for n in [0u8, 1, 17, 24, 26, 32, 0xFF] {
        let mut v = d.clone();
        v[0] = n;
        assert_eq!(SyncDigest::decode(&v).unwrap_err().kind, ErrorKind::OutOfRange(Field::SyncLen), "{n}");
        let mut v = op.clone();
        v[SYNC_HEADER_LEN] = n;
        assert_eq!(op_err(&v), ErrorKind::OutOfRange(Field::SyncLen), "{n}");
    }
    // each kind in its place: no kind left out, swapped, repeated or out of the digest
    for (i, bad) in [(0usize, 0u8), (0, 2), (6, 12), (11, 12), (16, 19), (16, 20), (16, 21), (16, 22), (1, 1), (17, 22), (24, 30), (24, 32)] {
        let mut v = d.clone();
        v[1 + i * 17] = bad;
        assert_eq!(SyncDigest::decode(&v).unwrap_err().kind, ErrorKind::OutOfRange(Field::SyncKind), "{i} {bad}");
    }
    // truncated and trailing, also inside an op (its len must match)
    assert!(SyncDigest::decode(&d[..d.len() - 1]).is_err());
    let mut v = op.clone();
    v.push(0);
    let n = (v.len() - SYNC_HEADER_LEN) as u32;
    v[26..30].copy_from_slice(&n.to_be_bytes());
    assert!(SyncOp::decode(&v).is_err());
}

#[test]
fn sync_list_rejections() {
    let l = list().encode().unwrap();
    // only kinds of the digest
    for k in [0u8, sync_kind::REQUEST_DONE, sync_kind::BACKUP_POSTED, sync_kind::CONTACT_PRESENCE, sync_kind::SYNC_DIGEST, sync_kind::SYNC_LIST, 30, 32, 0xFF] {
        let mut v = l.clone();
        v[0] = k;
        assert_eq!(list_err(&v), ErrorKind::OutOfRange(Field::SyncKind), "{k}");
        assert!(SyncList { kind: k, ..list() }.encode().is_err(), "{k}");
    }
    // page < pages, pages ≥ 1
    for (page, pages) in [(0u8, 0u8), (1, 1), (2, 1), (0xFF, 0xFF)] {
        let mut v = l.clone();
        v[1] = page;
        v[2] = pages;
        assert_eq!(list_err(&v), ErrorKind::OutOfRange(Field::SyncListPage), "{page}/{pages}");
        assert!(SyncList { page, pages, ..list() }.encode().is_err());
    }
    // a page that is not the last must be full; the last of several is not empty
    let mut v = l.clone();
    v[2] = 2;
    assert_eq!(list_err(&v), ErrorKind::OutOfRange(Field::SyncListPage));
    assert!(SyncList { pages: 2, ..list() }.encode().is_err());
    assert!(SyncList { page: 1, pages: 2, entries: vec![], ..list() }.encode().is_err());
    let v = [sync_kind::CONTACT_REMOVED, 1, 2, 0, 0];
    assert_eq!(list_err(&v), ErrorKind::OutOfRange(Field::SyncListPage));
    // n: at most SYNC_LIST_MAX, at most one for kind 7, and it must match the bytes
    let mut v = l.clone();
    v[3..5].copy_from_slice(&(SYNC_LIST_MAX as u16 + 1).to_be_bytes());
    assert_eq!(list_err(&v), ErrorKind::OutOfRange(Field::SyncLen));
    let mut v = l.clone();
    v[3..5].copy_from_slice(&2u16.to_be_bytes());
    assert_eq!(list_err(&v), ErrorKind::OutOfRange(Field::SyncListPad), "n below the entries: the third is in the pad");
    let mut v = l.clone();
    v[3..5].copy_from_slice(&4u16.to_be_bytes());
    assert_eq!(list_err(&v), ErrorKind::OutOfRange(Field::SyncCounter), "n above the entries: the fourth is zeros");
    let mut v = l.clone();
    v[3..5].copy_from_slice(&65u16.to_be_bytes());
    assert_eq!(list_err(&v), ErrorKind::Truncated, "fewer than n entries' bytes");
    let mut a = aks_list();
    a.entries.push(ListEntry { key_hash: pat(0x99), ..a.entries[0] });
    assert!(a.encode().is_err());
    let mut v = aks_list().encode().unwrap();
    v[3..5].copy_from_slice(&2u16.to_be_bytes());
    let second = v[5..45].to_vec();
    v.extend_from_slice(&second);
    assert_eq!(list_err(&v), ErrorKind::OutOfRange(Field::SyncLen));
    // strictly ascending: no repeat, no swap (also between two entries that share a key hash)
    let e = list_entries();
    for bad in [vec![e[0], e[0]], vec![e[1], e[0]], vec![e[2], e[1]], vec![e[0], e[2], e[2]]] {
        let x = SyncList { entries: bad.clone(), ..list() };
        assert!(x.encode().is_err());
        let mut v = vec![sync_kind::CONTACT_REMOVED, 0, 1];
        v.extend_from_slice(&(bad.len() as u16).to_be_bytes());
        for b in &bad {
            b.put(&mut v);
        }
        assert_eq!(list_err(&v), ErrorKind::OutOfRange(Field::SyncListOrder));
    }
    // an entry's counter in 1..SYNC_COUNTER_MAX, a non-zero device
    for c in [0, SYNC_COUNTER_MAX, u64::MAX] {
        let mut v = l.clone();
        v[5 + 8..5 + 16].copy_from_slice(&c.to_be_bytes());
        assert_eq!(list_err(&v), ErrorKind::OutOfRange(Field::SyncCounter), "{c}");
        assert!(SyncList { entries: vec![entry(1, c)], ..list() }.encode().is_err());
    }
    let mut v = l.clone();
    v[5 + 16..5 + 32].fill(0);
    assert_eq!(list_err(&v), ErrorKind::OutOfRange(Field::Device));
    // kind 7: both versions non-zero; the stamp must fit the kind
    for at in [8usize, 16] {
        let mut v = aks_list().encode().unwrap();
        v[5 + at..5 + at + 8].fill(0);
        assert_eq!(list_err(&v), ErrorKind::OutOfRange(Field::SyncListEntry), "{at}");
    }
    let mut v = aks_list().encode().unwrap();
    v[5 + 24..5 + 40].fill(0);
    assert_eq!(list_err(&v), ErrorKind::OutOfRange(Field::Device));
    assert!(SyncList { kind: sync_kind::AKS_UPDATE, entries: vec![entry(1, 1)], ..list() }.encode().is_err());
    assert!(SyncList { kind: sync_kind::CONTACT_ADDED, entries: aks_list().entries, ..list() }.encode().is_err());
    // a 32-byte entry where kind 7 wants 40 bytes is truncated, not read at other offsets
    let mut v = l.clone();
    v[0] = sync_kind::AKS_UPDATE;
    v[3..5].copy_from_slice(&1u16.to_be_bytes());
    v.truncate(5 + 32);
    assert_eq!(list_err(&v), ErrorKind::Truncated);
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

    // the mailbox's answer to a whole post or a retag: what it holds now (§6.1)
    let held = MailboxBackupHeld { week: 2_931, post_ms: 1_770_000_000_007, count: 73 };
    let h = golden("mbox_backup_held", &held.encode().unwrap());
    assert_eq!(h.len(), 13);
    assert_eq!(MailboxBackupHeld::decode(&h).unwrap(), held);
    let none = golden("mbox_backup_held_none", &MailboxBackupHeld::NONE.encode().unwrap());
    assert_eq!(none, [0; 13]);
    assert_eq!(MailboxBackupHeld::decode(&none).unwrap(), MailboxBackupHeld::NONE);
    // a set has a time and 1 to `BACKUP_PIECES_MAX` pieces; no set has neither time nor week
    for bad in [
        MailboxBackupHeld { count: 0, ..held },
        MailboxBackupHeld { count: 0, post_ms: 0, ..held },
        MailboxBackupHeld { count: 0, week: 0, ..held },
        MailboxBackupHeld { post_ms: 0, ..held },
        MailboxBackupHeld { count: BACKUP_PIECES_MAX as u8 + 1, ..held },
        MailboxBackupHeld { count: u8::MAX, ..held },
    ] {
        assert!(bad.encode().is_err(), "{bad:?}");
        let mut v = bad.week.to_be_bytes().to_vec();
        v.extend_from_slice(&bad.post_ms.to_be_bytes());
        v.push(bad.count);
        assert!(MailboxBackupHeld::decode(&v).is_err(), "{bad:?}");
    }
    let mut v = h.clone();
    v.push(0);
    assert!(MailboxBackupHeld::decode(&v).is_err(), "trailing byte");
    for n in 0..h.len() {
        assert!(MailboxBackupHeld::decode(&h[..n]).is_err(), "{n} bytes");
    }

    // what an owner's device got (M1b §6.7): 1 to 50 bundles
    let fetched = |n: usize| MailboxFetched { bundles: (0..n).map(|i| pat(i as u8)).collect() };
    let f = golden("sync_mailbox_fetched", &fetched(3).encode().unwrap());
    assert_eq!((f.len(), MailboxFetched::decode(&f).unwrap()), (1 + 3 * 16, fetched(3)));
    assert_eq!(MailboxFetched::decode(&fetched(50).encode().unwrap()).unwrap(), fetched(50));
    assert!(fetched(0).encode().is_err() && fetched(51).encode().is_err());
    for bad in [vec![0], vec![51; 1 + 51 * 16], f[..f.len() - 1].to_vec(), [&f[..], &[0]].concat()] {
        assert!(MailboxFetched::decode(&bad).is_err());
    }

    // each rides in a content object, and the parsed content keeps no secret
    for (t, payload, want) in [
        (ctype::MAILBOX_ASK, a.clone(), Content::MailboxAsk),
        (ctype::MAILBOX_ANSWER, vec![1, 1], Content::MailboxAnswer { slot: 1, accept: true }),
        (ctype::MAILBOX_RELEASE, vec![4], Content::MailboxRelease { slot: 4 }),
        (ctype::MAILBOX_BACKUP, b.clone(), Content::MailboxBackup),
        (ctype::MAILBOX_BACKUP_RETAG, t.clone(), Content::MailboxBackupRetag),
        (ctype::MAILBOX_BACKUP_HELD, h.clone(), Content::MailboxBackupHeld(held)),
        (ctype::MAILBOX_FETCHED, f.clone(), Content::MailboxFetched),
    ] {
        let c = ContentObject { ctype: t, sent_ms: 1, parents: vec![], payload };
        assert_eq!(Content::parse(&ContentObject::decode(&c.encode().unwrap()).unwrap()).unwrap(), want);
    }
    let bad = ContentObject { ctype: ctype::MAILBOX_ASK, sent_ms: 1, parents: vec![], payload: vec![9; 41] };
    assert!(ContentObject::decode(&bad.encode().unwrap()).is_err());
    // 0x1B is `HAVE_IDS` (M5a §4.5), 0x1C the mailbox's answer, 0x1D `PAIR_KEY` (§4.6), 0x1E what an owner's device got, 0x1F to 0x21 M5c's; the next type is the first unknown
    let unknown = ContentObject { ctype: 0x22, sent_ms: 1, parents: vec![], payload: vec![] };
    assert_eq!(ContentObject::decode(&unknown.encode().unwrap()).unwrap_err().kind, ErrorKind::UnknownType);
    assert_eq!((ctype::SYNC, ctype::MAILBOX_ASK, ctype::MAILBOX_ANSWER, ctype::MAILBOX_RELEASE, ctype::MAILBOX_BACKUP, ctype::MAILBOX_BACKUP_RETAG), (0x15, 0x16, 0x17, 0x18, 0x19, 0x1A));
    assert_eq!((ctype::HAVE_IDS, ctype::MAILBOX_BACKUP_HELD, ctype::PAIR_KEY, ctype::MAILBOX_FETCHED), (0x1B, 0x1C, 0x1D, 0x1E));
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
        unanswered: false,
    }
}

fn backup_block(counter: u64) -> BackupBlock {
    BackupBlock { id: OpId { counter, device_id: pat(0x4D) }, account_id: pat(0x45), blocked_ms: 1_770_000_000_003, source: 2, again: true, secret: sk(0x56) }
}

/// One op of each kind that a backup has, in order.
fn backup_ops() -> Vec<SyncOp> {
    let marks = Marks::new(vec![pat(0x5D)]).unwrap();
    let mut at = 50;
    let bodies = vec![
        came(by_friend()),
        SyncBody::Mark { account_id: pat(0x45), device_id: pat(0x5C), marks },
        SyncBody::DoorOpened { group: [0; 32], at_ms: 1_770_000_000_022 },
        SyncBody::HeardAhead { kind: sync_kind::CAME, op: id(50), heard_ms: 1_770_000_000_023 },
        SyncBody::DoorList(door_places()),
        blocked_by(BlockedState::Ended),
    ];
    let next = |body| {
        at += 1;
        SyncOp { id: id(at), body }
    };
    bodies.into_iter().map(next).collect()
}

fn backup() -> AccountBackupV2 {
    AccountBackupV2 {
        seq: 41,
        seq_device: pat(0x0d),
        made_week: 2_920,
        own_aks: own_aks(5),
        contacts: vec![backup_contact(1, 3), BackupContact { nickname: UserText(b"B".to_vec()), reintro_secret: None, device_ids: vec![pat(0x24)], unanswered: true, ..backup_contact(2, 0) }],
        blocks: vec![backup_block(97), backup_block(98)],
        mailboxes: vec![mailbox_own(0), mailbox_own(4)],
        invites: vec![invite()],
        invite_prekeys: vec![BackupInvitePrekey { invite_tag: pat(0x50), prekey_id: 7, created_s: 1_770_000_004, seed: sk(0x54), superseded_ms: None, delete_after_ms: None }],
        settings: vec![Setting::ReadReceipts(true), Setting::DisappearDefault(0), Setting::DisplayName(UserText(b"Ada".to_vec()))],
        manifest_floor: 9,
        left_out: 3,
        ops: backup_ops(),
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
    assert_eq!((back.contacts[0].unanswered, back.contacts[1].unanswered), (false, true));
    assert_eq!((v[0], back.blocks.len(), back.ops.len()), (3, 2, 6));
    assert_eq!((back.blocks[1].id, back.blocks[1].again, back.blocks[1].secret.expose_secret()), (OpId { counter: 98, device_id: pat(0x4D) }, true, sk(0x56).expose_secret()));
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
    let empty = AccountBackupV2 { contacts: vec![], blocks: vec![], mailboxes: vec![], invites: vec![], invite_prekeys: vec![], settings: vec![], ops: vec![], ..backup() };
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
    for ver in [1, 2, 4] {
        x[0] = ver;
        assert_eq!(err(&x), ErrorKind::UnknownVersion, "{ver}");
    }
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
    x[flags] |= 8;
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
    // a block (M5c layouts §6): its op's id, source, `again`, a secret; in order, none twice
    let b0 = H + 3 + OWN_ADDRESS_KEY_SET_LEN + 3 + backup().contacts.iter().map(BackupContact::encoded_len).sum::<usize>() + 3;
    assert_eq!((&v[b0..b0 + 8], BACKUP_BLOCK_LEN), (&97u64.to_be_bytes()[..], 98));
    for (at, n, bad) in [(0, 8, 0u8), (0, 8, 0xFF), (8, 16, 0), (64, 1, 0), (64, 1, 4), (65, 1, 2), (66, 32, 0)] {
        let mut x = v.clone();
        x[b0 + at..b0 + at + n].fill(bad);
        assert_eq!(err(&x), ErrorKind::OutOfRange(Field::DevlinkValue), "{at} {bad}");
    }
    for (counter, order) in [(98u64, "twice"), (99, "backwards")] {
        let mut x = v.clone();
        x[b0..b0 + 8].copy_from_slice(&counter.to_be_bytes());
        assert_eq!(err(&x), ErrorKind::NotSorted(Field::BackupSection), "{order}");
    }
    for bad in [vec![backup_block(98), backup_block(97)], vec![backup_block(98), backup_block(98)], vec![BackupBlock { source: 0, ..backup_block(1) }], vec![BackupBlock { secret: SecretKey32::from_bytes([0; 32]), ..backup_block(1) }]] {
        assert!(AccountBackupV2 { blocks: bad, ..backup() }.encode().is_err());
    }
    // the ops: of six kinds, ascending by kind and key, each as long as it says
    let ops_len: usize = backup_ops().iter().map(|o| 2 + o.encoded_len()).sum();
    let o0 = H + body_len - ops_len;
    assert_eq!((v[o0 - 3], &v[o0 - 2..o0]), (section::OPS, &6u16.to_be_bytes()[..]));
    let first = usize::from(u16::from_be_bytes([v[o0], v[o0 + 1]]));
    assert_eq!(first, backup_ops()[0].encoded_len());
    for n in [0, first - 1, first + 1, 0xFFFF] {
        let mut x = v.clone();
        x[o0..o0 + 2].copy_from_slice(&(n as u16).to_be_bytes());
        assert!(AccountBackupV2::decode(&x).is_err(), "{n}");
    }
    let mut x = v.clone();
    x[o0 + 2] = SYNC_VERSION - 1;
    assert_eq!(err(&x), ErrorKind::UnknownVersion);
    let with = |ops: Vec<SyncOp>| AccountBackupV2 { ops, ..backup() }.encode();
    let mut ops = backup_ops();
    ops.swap(0, 1);
    assert_eq!(with(ops).unwrap_err().kind, ErrorKind::NotSorted(Field::SyncKind));
    let mut ops = backup_ops();
    ops[1] = SyncOp { id: id(60), body: came(by_friend()) };
    assert!(with(ops).is_err(), "one key twice");
    for (k, body) in [(5, SyncBody::Block(block())), (25, SyncBody::Answered { account_id: pat(1) }), (26, SyncBody::LinkShared(shared())), (4, SyncBody::ContactRemoved { account_id: pat(1) })] {
        assert!(!backup_op_kind(k) && body.kind() == k);
        assert!(with(vec![SyncOp { id: id(1), body }]).is_err(), "kind {k} isn't in a backup so");
    }
    // the same, written by a changed app: a kind that has no place there, and the wrong order
    let one = SyncOp { id: id(1), body: SyncBody::Answered { account_id: pat(1) } }.encode().unwrap();
    let mut x = v.clone();
    let from = o0 + 2;
    x[o0..o0 + 2].copy_from_slice(&(one.len() as u16).to_be_bytes());
    x[from..from + one.len()].copy_from_slice(&one);
    assert!(AccountBackupV2::decode(&x).is_err());
    let twice = SyncOp { id: id(51), body: came(by_friend()) }.encode().unwrap();
    let mut alone = AccountBackupV2 { ops: vec![SyncOp { id: id(51), body: came(by_friend()) }], ..backup() }.encode().unwrap().to_vec();
    let end = alone.iter().rposition(|&b| b != 0).unwrap() + 1;
    let again = [&(twice.len() as u16).to_be_bytes()[..], &twice[..]].concat();
    alone[end..end + again.len()].copy_from_slice(&again);
    let n = end - (2 + twice.len()) - 2;
    alone[n..n + 2].copy_from_slice(&2u16.to_be_bytes());
    let l = u32::from_be_bytes(alone[H - 4..H].try_into().unwrap()) + again.len() as u32;
    alone[H - 4..H].copy_from_slice(&l.to_be_bytes());
    assert_eq!(err(&alone), ErrorKind::NotSorted(Field::SyncKind));
    // encoder checks
    let mut b = backup();
    b.mailboxes = vec![mailbox_own(1), mailbox_own(1)];
    assert!(b.encode().is_err(), "duplicate slot");
    let mut b = backup();
    b.mailboxes = (0..6).map(|_| mailbox_own(0)).collect();
    assert!(b.encode().is_err(), "more than MAILBOXES_MAX");
    let mut b = backup();
    b.invites = vec![InviteRow { kind: 1, access_key: None, key_secret: None, ..invite() }];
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

/// `SyncList` padding (§4.4, orch 7788431187): zero bytes after the `n` entries up to the next
/// multiple of `SYNC_LIST_PAD` entries, always; an empty page to 64; kind 7 unpadded. The parser
/// requires exactly that length and only zeros.
#[test]
fn sync_list_padding() {
    let padded = |n: usize| SYNC_LIST_HEADER_LEN + n * 32;
    // three entries: padded to 64
    let l = list().encode().unwrap();
    assert_eq!(l.len(), padded(64));
    assert!(l[SYNC_LIST_HEADER_LEN + 3 * 32..].iter().all(|&b| b == 0));
    assert_eq!(list().encoded_len(), l.len());
    // empty: 64 entries of zeros
    let empty = SyncList { kind: sync_kind::DEVICE_LABEL, page: 0, pages: 1, entries: vec![] };
    let e = empty.encode().unwrap();
    assert_eq!(e.len(), padded(64));
    assert_eq!(SyncList::decode(&e).unwrap(), empty);
    // kind 7: no pad, 75 B as an op; an empty kind 7 list is 35 B as an op
    assert_eq!(aks_list().encode().unwrap().len(), SYNC_LIST_HEADER_LEN + 40);
    assert_eq!(SyncOp { id: id(1), body: SyncBody::SyncList(aks_list()) }.encoded_len(), 75);
    let e7 = SyncList { kind: sync_kind::AKS_UPDATE, page: 0, pages: 1, entries: vec![] };
    assert_eq!(SyncOp { id: id(1), body: SyncBody::SyncList(e7.clone()) }.encode().unwrap().len(), 35);
    assert_eq!(SyncList::decode(&e7.encode().unwrap()).unwrap(), e7);
    // 64 entries: no extra pad; 65: to 128; a full page (1 984 = 31 × 64): none
    let many = |n: u32| -> Vec<ListEntry> {
        (0..n)
            .map(|i| {
                let mut h = [0u8; 8];
                h[4..].copy_from_slice(&i.to_be_bytes());
                ListEntry { key_hash: h, stamp: ListStamp::Counter(1), device_id: pat(1) }
            })
            .collect()
    };
    for (n, want) in [(1u32, 64usize), (63, 64), (64, 64), (65, 128), (128, 128), (1_983, 1_984), (1_984, 1_984)] {
        let x = SyncList { kind: sync_kind::SETTING, page: 0, pages: 1, entries: many(n) };
        let v = x.encode().unwrap();
        assert_eq!(v.len(), padded(want), "{n}");
        assert_eq!(x.encoded_len(), v.len(), "{n}");
        assert_eq!(SyncList::decode(&v).unwrap(), x, "{n}");
    }
    // a page of up to 64 entries is 2 083 B as an op
    assert_eq!(SyncOp { id: id(1), body: SyncBody::SyncList(list()) }.encode().unwrap().len(), 2_083);
    // too short: Truncated, also one byte short and with no pad at all
    for cut in [1usize, 32, 61 * 32] {
        assert_eq!(list_err(&l[..l.len() - cut]), ErrorKind::Truncated, "{cut}");
    }
    assert_eq!(list_err(&l[..SYNC_LIST_HEADER_LEN + 3 * 32]), ErrorKind::Truncated);
    assert_eq!(list_err(&[sync_kind::DEVICE_LABEL, 0, 1, 0, 0]), ErrorKind::Truncated);
    // a non-zero pad byte, anywhere in the pad: OutOfRange(SyncListPad)
    for at in [SYNC_LIST_HEADER_LEN + 3 * 32, SYNC_LIST_HEADER_LEN + 40 * 32 + 7, l.len() - 1] {
        let mut v = l.clone();
        v[at] = 1;
        assert_eq!(list_err(&v), ErrorKind::OutOfRange(Field::SyncListPad), "{at}");
    }
    let mut v = e.clone();
    v[SYNC_LIST_HEADER_LEN] = 0x80;
    assert_eq!(list_err(&v), ErrorKind::OutOfRange(Field::SyncListPad));
    // one more byte, or one more pad step of zeros: TrailingBytes
    for extra in [1usize, 64 * 32] {
        let mut v = l.clone();
        v.extend(std::iter::repeat_n(0u8, extra));
        assert_eq!(list_err(&v), ErrorKind::TrailingBytes, "{extra}");
    }
    let mut v = aks_list().encode().unwrap();
    v.push(0);
    assert_eq!(list_err(&v), ErrorKind::TrailingBytes, "kind 7 has no pad");
    // inside an op, the same rules (len must match the rest)
    let op = SyncOp { id: id(2), body: SyncBody::SyncList(list()) }.encode().unwrap().to_vec();
    let mut v = op.clone();
    let last = v.len() - 1;
    v[last] = 9;
    assert_eq!(op_err(&v), ErrorKind::OutOfRange(Field::SyncListPad));
}

#[test]
fn constants() {
    const DAY: u64 = 86_400;
    assert_eq!(MAILBOX_OWNER_IDLE, Duration::from_secs(60 * DAY));
    assert_eq!(MAILBOX_UNNAMED_FOR, Duration::from_secs(7 * DAY));
    assert_eq!(MAILBOX_ACCEPT_WITHIN, Duration::from_secs(6 * DAY));
    assert_eq!(SYNC_TOMBSTONE, Duration::from_secs(90 * DAY));
    assert_eq!(MBOX_EXPIRY_JITTER, Duration::from_secs(6 * 3_600));
    assert_eq!(MBOX_HANDOVER_SKIP, 4);
    assert_eq!(BACKUP_V2_MAX, 512 * 1024);
    assert_eq!(BACKUP_FULL_REPOST, Duration::from_secs(28 * DAY));
    assert_eq!(BACKUP_V2_STEP, 16 * 1024);
    assert_eq!(BACKUP_V2_SEAL_OVERHEAD, 28);
    // a number of its own since M5c: the invite bundle has grown, a piece hasn't
    assert_eq!((BACKUP_PIECE_MAX, INVITE_BUNDLE_MAX), (7_200, 8_224));
    const { assert!(BACKUP_PIECE_MAX <= INVITE_BUNDLE_MAX) };
    assert_eq!(SYNC_KEY_HASH_LEN, 8);
    assert_eq!(SYNC_DIGEST_LEN, 16);
    assert_eq!(SYNC_LIST_MAX, 1_984);
    assert_eq!(SYNC_LIST_MAX % SYNC_LIST_PAD, 0);
    assert_eq!(SYNC_LIST_PAD, 64);
    assert_eq!(SYNC_LIST_MAILBOX_AFTER, Duration::from_secs(7 * DAY));
    assert_eq!(SYNC_RESEND_MAX, 256);
    assert_eq!(SYNC_DIGEST_EVERY, Duration::from_secs(DAY));
    assert_eq!(SYNC_DIGEST_GAP, Duration::from_secs(3_600));
    assert!(SYNC_HEADER_LEN + SYNC_LIST_HEADER_LEN + SYNC_LIST_MAX * list_entry_len(sync_kind::CONTACT_ADDED) <= SYNC_OP_MAX);
}

#[test]
fn secrets_and_user_text_are_not_printed() {
    // a constant secret cannot match the varying pattern bytes of public keys
    let hot = || SecretKey32::from_bytes([0x5A; 32]);
    let secret = format!("{:?}", [0x5Au8; 32]);
    let items = [
        format!("{:?}", SyncOp { id: id(1), body: SyncBody::ContactAdded(ContactAdded { row: ContactRow { reintro_secret: Some(hot()), display_name: UserText(b"Beatrice".to_vec()), ..contact() }, manifest: manifest_min(), aks: vec![aks(1)] }) }),
        format!("{:?}", SyncOp { id: id(1), body: SyncBody::InviteCreated(InviteRow { seed: hot(), access_key: Some(hot()), key_secret: Some(hot()), label: UserText(b"Beatrice".to_vec()), ..invite() }) }),
        format!("{:?}", SyncOp { id: id(1), body: SyncBody::Block(BlockOp { secret: hot(), ..block() }) }),
        format!("{:?}", SyncOp { id: id(1), body: blocked_by(BlockedState::Stands(hot())) }),
        format!("{:?}", SyncOp { id: id(1), body: SyncBody::LinkShared(LinkShared { app: UserText(b"Beatrice".to_vec()), note: UserText(b"Beatrice".to_vec()), ..shared() }) }),
        format!("{:?}", BackupBlock { secret: hot(), ..backup_block(1) }),
        format!("{:?}", SyncOp { id: id(1), body: SyncBody::InvitePrekey { invite_tag: pat(1), prekey_id: 1, created_s: 1, seed: hot(), superseded_ms: None, delete_after_ms: None } }),
        format!("{:?}", SyncOp { id: id(1), body: SyncBody::MailboxChoice(MailboxOwn { key: hot(), ..mailbox_own(0) }) }),
        format!("{:?}", SyncOp { id: id(1), body: SyncBody::ContactUpdate { account_id: pat(1), nickname: UserText(b"Beatrice".to_vec()), verified: true } }),
        format!("{:?}", MailboxAsk { slot: 0, key: hot(), quota: 1 }),
        format!("{:?}", SyncOp { id: id(1), body: SyncBody::MailboxDuty(MailboxDuty { owner: pat(1), key: hot(), slot: 0, accepted_ms: 1, last_owner_seen_ms: 1, state: 1 }) }),
        format!("{:?}", SyncOp { id: id(1), body: SyncBody::DeviceLabel { device_id: pat(1), label: UserText(b"Beatrice".to_vec()) } }),
        format!("{:?}", SyncOp { id: id(1), body: SyncBody::Setting(Setting::DisplayName(UserText(b"Beatrice".to_vec()))) }),
        format!("{:?}", AccountBackupV2 { contacts: vec![BackupContact { name: UserText(b"Beatrice".to_vec()), reintro_secret: Some(hot()), ..backup_contact(1, 0) }], ..backup() }),
        // a content object carrying a key prints the payload's length only
        format!("{:?}", ContentObject { ctype: ctype::MAILBOX_ASK, sent_ms: 1, parents: vec![], payload: MailboxAsk { slot: 0, key: hot(), quota: 1 }.encode().unwrap().to_vec() }),
        format!("{:?}", ContentObject { ctype: ctype::TEXT, sent_ms: 1, parents: vec![], payload: b"Beatrice".to_vec() }),
    ];
    for (i, dbg) in items.iter().enumerate() {
        assert!(!dbg.contains(&secret[1..40]), "item {i} prints a secret");
        assert!(!dbg.contains("Beatrice"), "item {i} prints user text");
    }
}
