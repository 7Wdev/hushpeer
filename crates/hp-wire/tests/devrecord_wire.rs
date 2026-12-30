//! M5a device link record bodies (docs/spec/M5a-devices-mailboxes.md §2.5, §2.7, §7.3):
//! golden vectors, round trips, rejections.

mod common;

use common::*;
use hp_wire::consts::*;
use hp_wire::devlink::{history_kind, state_kind, Record};
use hp_wire::devrecord::*;
use hp_wire::block::Marks;
use hp_wire::sync::{block_key, split_block_key, sync_kind, BlockOp, BlockedState, OpId, SyncBody, SyncOp, SYNC_VERSION};
use hp_wire::identity::{AddressKeySet, OwnAddressKeySet, SecretKey32};
use hp_wire::{ErrorKind, Field};
use zeroize::Zeroizing;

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

fn contact(full: bool) -> ContactRow {
    ContactRow {
        account_id: pat(0x40),
        display_name: UserText(b"Bea".to_vec()),
        nickname: UserText(if full { b"B".to_vec() } else { vec![] }),
        verified: full,
        provisional: full.then(|| Provisional { until_ms: 1_770_000_000_500, claimed_device_id: pat(0x41), claimed_dik_hash: pat(0x42) }),
        origin_invite_tag: full.then(|| pat(0x43)),
        added_ms: 1_770_000_000_001,
        reintro_secret: full.then(|| sk(0x44)),
        unanswered: full,
    }
}

fn invite(reusable: bool) -> InviteRow {
    InviteRow {
        invite_tag: pat(0x50),
        kind: if reusable { 2 } else { 1 },
        seed: sk(0x51),
        access_key: reusable.then(|| sk(0x52)),
        key_secret: reusable.then(|| sk(0x55)),
        label: UserText(b"conference badge".to_vec()),
        created_ms: 1_770_000_000_002,
        expiry_min: if reusable { 0 } else { 29_500_000 },
        state: 1,
        min_work: 3,
        creator_device_id: pat(0x53),
    }
}

fn block_op() -> SyncOp {
    let body = BlockOp { account_id: pat(0x45), blocked_ms: 1_770_000_000_003, source: 3, again: true, secret: sk(0x56), told: vec![pat(0x57)] };
    SyncOp { id: OpId { counter: 98, device_id: pat(0x4D) }, body: SyncBody::Block(body) }
}

fn states() -> Vec<(&'static str, StateItem)> {
    vec![
        ("devrec_root_seed", StateItem::RootSeed(sk(0x01))),
        ("devrec_own_manifest", StateItem::OwnManifest(manifest_max())),
        ("devrec_linked_by", StateItem::LinkedBy(core::array::from_fn(|i| 0xB2 + i as u8))),
        ("devrec_own_prekey", StateItem::OwnPrekey(prekey())),
        ("devrec_own_aks", StateItem::OwnAks(OwnAks { listen_until_epoch: Some(20_500), set: own_aks(2) })),
        ("devrec_contact_full", StateItem::Contact(contact(true))),
        ("devrec_contact_min", StateItem::Contact(contact(false))),
        ("devrec_contact_manifest", StateItem::ContactManifest(manifest_min())),
        ("devrec_contact_prekey", StateItem::ContactPrekey { account_id: pat(0x40), record: prekey() }),
        ("devrec_contact_aks", StateItem::ContactAks { account_id: pat(0x40), set: aks(1) }),
        ("devrec_op_block", StateItem::Op(Box::new(block_op()))),
        ("devrec_invite_single", StateItem::Invite(invite(false))),
        ("devrec_invite_reusable", StateItem::Invite(invite(true))),
        (
            "devrec_invite_prekey",
            StateItem::InvitePrekey { invite_tag: pat(0x50), prekey_id: 7, created_s: 1_770_000_004, seed: sk(0x54), superseded_ms: Some(1_770_000_000_005), delete_after_ms: None },
        ),
        ("devrec_setting_receipts", StateItem::Setting(Setting::ReadReceipts(true))),
        ("devrec_setting_previews", StateItem::Setting(Setting::LinkPreviews(false))),
        ("devrec_setting_disappear", StateItem::Setting(Setting::DisappearDefault(86_400))),
        ("devrec_setting_ask_first", StateItem::Setting(Setting::AskFirst(true))),
        ("devrec_setting_name", StateItem::Setting(Setting::DisplayName(UserText(b"Ada".to_vec())))),
        ("devrec_conversation_setting", StateItem::ConversationSetting { conv_id: pat(0x60), peer: pat(0x40), disappearing_s: 3_600 }),
        (
            "devrec_mailbox_own",
            StateItem::MailboxOwn(MailboxOwn { slot: 4, account_id: pat(0x46), key: sk(0x47), state: 2, asked_ms: 1_770_000_000_006, listen_until_epoch: None }),
        ),
        ("devrec_mailbox_exclude", StateItem::MailboxExclude(pat(0x48))),
        (
            "devrec_mailbox_duty",
            StateItem::MailboxDuty(MailboxDuty { owner: pat(0x49), key: sk(0x4A), slot: 0, accepted_ms: 1_770_000_000_007, last_owner_seen_ms: 1_770_000_000_008, state: 1 }),
        ),
        ("devrec_sync_clock", StateItem::SyncClock(SYNC_COUNTER_MAX - 1)),
        (
            "devrec_sync_lww",
            StateItem::SyncLww(SyncLww { kind: 4, key: pat::<32>(0x40).to_vec(), counter: 99, device_id: pat(0x4B), tombstone_until_ms: Some(1_770_000_000_009), undoes: None }),
        ),
        (
            "devrec_sync_lww_prekey",
            StateItem::SyncLww(SyncLww { kind: 2, key: pat::<48>(0x42).to_vec(), counter: 101, device_id: pat(0x4E), tombstone_until_ms: None, undoes: None }),
        ),
        (
            "devrec_sync_lww_unblock",
            StateItem::SyncLww(SyncLww {
                kind: 6,
                key: block_key(&pat(0x41), &OpId { counter: 98, device_id: pat(0x4D) }).to_vec(),
                counter: 100,
                device_id: pat(0x4C),
                tombstone_until_ms: Some(1_770_000_000_012),
                undoes: Some(OpId { counter: 98, device_id: pat(0x4D) }),
            }),
        ),
        (
            "devrec_sync_lww_answered",
            StateItem::SyncLww(SyncLww { kind: 25, key: pat::<32>(0x40).to_vec(), counter: 103, device_id: pat(0x4B), tombstone_until_ms: None, undoes: None }),
        ),
        ("devrec_sync_gone", StateItem::SyncGone(SyncGone { kind: 6, key_hash: pat(0x4F), counter: 102, device_id: pat(0x50) })),
        ("devrec_sync_tombstone", StateItem::SyncTombstone { account_id: pat(0x4C), until_ms: 1_770_000_000_010 }),
        ("devrec_device_label", StateItem::DeviceLabel { device_id: pat(0x4D), label: UserText(b"work laptop".to_vec()), last_seen_ms: Some(1_770_000_000_011) }),
        ("devrec_end", StateItem::End { count: 41, hash: pat(0x4E) }),
        ("devrec_padding", StateItem::Padding(17)),
    ]
}

fn histories() -> Vec<(&'static str, HistoryItem)> {
    let head = MessageHead {
        conv_id: pat(0x60),
        message_id: pat(0x61),
        sender_account: pat(0x40),
        sender_device: pat(0x62),
        sent_ms: 1_770_000_000_012,
        received_ms: 1_770_000_000_013,
        content_type: 1,
        state: 2,
        delivery: 3,
        edited: true,
        deleted: false,
        read_ms: Some(1_770_000_000_014),
        expires_ms: None,
        graph_pos: 12,
        body_len: 11,
        body: UserText(b"hello there".to_vec()),
    };
    vec![
        ("devrec_h_conversation", HistoryItem::Conversation { conv_id: pat(0x60), kind: 1, peer: pat(0x40), disappearing_s: 0 }),
        ("devrec_h_message", HistoryItem::Message(head.clone())),
        ("devrec_h_message_split", HistoryItem::Message(MessageHead { body_len: 65_535, body: UserText(b"first piece".to_vec()), ..head })),
        ("devrec_h_message_more", HistoryItem::MessageMore { conv_id: pat(0x60), message_id: pat(0x61), offset: 11, data: UserText(b"rest".to_vec()) }),
        ("devrec_h_reaction", HistoryItem::Reaction { conv_id: pat(0x60), target: pat(0x61), account: pat(0x40), add: true, graph_pos: 13, emoji: UserText("👍".as_bytes().to_vec()) }),
        ("devrec_h_parent_edge", HistoryItem::ParentEdge { conv_id: pat(0x60), message_id: pat(0x63), parent_id: pat(0x61) }),
    ]
}

/// A record's bytes in the stream framing: `kind ‖ ver ‖ len ‖ body`.
fn framed(r: &Record) -> Vec<u8> {
    let mut v = vec![r.kind, DEVLINK_VERSION];
    v.extend_from_slice(&(r.body.len() as u32).to_be_bytes());
    v.extend_from_slice(&r.body);
    v
}

fn rec(kind: u8, body: Vec<u8>) -> Record {
    Record { kind, body: Zeroizing::new(body) }
}

fn state_err(kind: u8, body: &[u8]) -> ErrorKind {
    StateItem::from_record(&rec(kind, body.to_vec())).unwrap_err().kind
}

fn hist_err(kind: u8, body: &[u8]) -> ErrorKind {
    HistoryItem::from_record(&rec(kind, body.to_vec())).unwrap_err().kind
}

#[test]
fn state_golden_and_round_trips() {
    let all = states();
    let kinds: std::collections::BTreeSet<u8> = all.iter().map(|(_, s)| s.kind()).collect();
    let mut want: std::collections::BTreeSet<u8> = (state_kind::ROOT_SEED..=state_kind::END).collect();
    want.remove(&9); // a block's row, until M5c
    want.insert(state_kind::OP);
    want.insert(state_kind::SYNC_GONE);
    want.insert(state_kind::LINKED_BY);
    want.insert(state_kind::PADDING);
    assert_eq!(kinds, want, "every state kind has a vector");
    for (name, item) in all {
        let r = item.to_record().unwrap();
        assert_eq!(r.kind, item.kind());
        assert_eq!(r.body.len(), item.body_len(), "{name}: the buffer is sized once");
        golden(name, &framed(&r));
        let back = StateItem::from_record(&r).unwrap();
        assert_eq!(back.to_record().unwrap().body.to_vec(), r.body.to_vec(), "{name}");
        let mut t = r.body.to_vec();
        t.push(0);
        if r.kind != state_kind::PADDING {
            assert!(StateItem::from_record(&rec(r.kind, t)).is_err(), "{name}: trailing byte");
        }
        if r.kind != state_kind::PADDING && r.kind != state_kind::OWN_MANIFEST && r.kind != state_kind::CONTACT_MANIFEST {
            assert!(StateItem::from_record(&rec(r.kind, r.body[..r.body.len() - 1].to_vec())).is_err(), "{name}: truncated");
        }
    }
    // fixed sizes
    let len = |s: StateItem| s.to_record().unwrap().body.len();
    assert_eq!(len(StateItem::Contact(contact(true))), CONTACT_ROW_LEN);
    assert_eq!(CONTACT_ROW_LEN, 251);
    assert_eq!(len(StateItem::Invite(invite(true))), INVITE_ROW_LEN);
    assert_eq!(INVITE_ROW_LEN, 201);
    assert_eq!(len(StateItem::OwnAks(OwnAks { listen_until_epoch: None, set: own_aks(1) })), 8 + OWN_ADDRESS_KEY_SET_LEN);
    assert_eq!(len(StateItem::Setting(Setting::DisplayName(UserText::default()))), 66);
    // contacts and invites of different content have one size
    assert_eq!(len(StateItem::Contact(contact(false))), CONTACT_ROW_LEN);
    assert_eq!(len(StateItem::Invite(invite(false))), INVITE_ROW_LEN);
}

#[test]
fn history_golden_and_round_trips() {
    let all = histories();
    let kinds: std::collections::BTreeSet<u8> = all.iter().map(|(_, h)| h.kind()).collect();
    assert_eq!(kinds, (history_kind::CONVERSATION..=history_kind::PARENT_EDGE).collect());
    for (name, item) in all {
        let r = item.to_record().unwrap();
        assert_eq!(r.body.len(), item.body_len(), "{name}: the buffer is sized once");
        golden(name, &framed(&r));
        assert_eq!(HistoryItem::from_record(&r).unwrap(), item, "{name}");
        let mut t = r.body.to_vec();
        t.push(0);
        let trailing = HistoryItem::from_record(&rec(r.kind, t));
        // a message or a body piece takes any further bytes as body, up to `body_len`
        match item {
            HistoryItem::Message(ref m) if m.body.len() < m.body_len as usize => assert!(trailing.is_ok()),
            HistoryItem::MessageMore { .. } => assert!(trailing.is_ok()),
            _ => assert!(trailing.is_err(), "{name}: trailing byte"),
        }
    }
    assert_eq!(MESSAGE_HEAD_LEN, 120);
}

#[test]
fn state_rejections() {
    let body = |s: StateItem| s.to_record().unwrap().body.to_vec();
    // unknown kinds
    assert_eq!(state_err(0, &[]), ErrorKind::OutOfRange(Field::DevlinkRecordKind));
    for k in [9, 25] {
        assert_eq!(state_err(k, &[]), ErrorKind::OutOfRange(Field::DevlinkRecordKind), "{k}");
    }
    // contact: unknown flag, padding past the name, zeroed fields that must be zero, a zero secret
    let c = body(StateItem::Contact(contact(false)));
    let flag_at = 32 + 65 + 65;
    let mut v = c.clone();
    v[flag_at] = 0x20;
    assert_eq!(state_err(state_kind::CONTACT, &v), ErrorKind::ReservedNonZero);
    let mut v = c.clone();
    v[32 + 1 + 3] = 1;
    assert_eq!(state_err(state_kind::CONTACT, &v), ErrorKind::PaddingNonZero);
    let mut v = c.clone();
    v[32] = 65;
    assert_eq!(state_err(state_kind::CONTACT, &v), ErrorKind::OutOfRange(Field::Name));
    for off in [flag_at + 1, flag_at + 1 + 8 + 16 + 16, CONTACT_ROW_LEN - 1] {
        let mut v = c.clone();
        v[off] = 1;
        assert_eq!(state_err(state_kind::CONTACT, &v), ErrorKind::PaddingNonZero, "{off}");
    }
    let mut v = body(StateItem::Contact(contact(true)));
    v[CONTACT_ROW_LEN - 32..].fill(0);
    assert_eq!(state_err(state_kind::CONTACT, &v), ErrorKind::OutOfRange(Field::DevlinkValue));
    let mut v = body(StateItem::Contact(contact(true)));
    v[flag_at + 1..flag_at + 9].fill(0);
    assert_eq!(state_err(state_kind::CONTACT, &v), ErrorKind::OutOfRange(Field::DevlinkValue));
    // invite: kind, an access key on a single-use invite, state, a zero creator
    let i = body(StateItem::Invite(invite(true)));
    let mut v = i.clone();
    v[8] = 3;
    assert_eq!(state_err(state_kind::INVITE, &v), ErrorKind::OutOfRange(Field::DevlinkValue));
    let mut v = i.clone();
    v[8] = 1;
    assert_eq!(state_err(state_kind::INVITE, &v), ErrorKind::OutOfRange(Field::DevlinkValue));
    let mut v = i.clone();
    v[8 + 1 + 32] = 2;
    assert_eq!(state_err(state_kind::INVITE, &v), ErrorKind::OutOfRange(Field::DevlinkValue));
    let mut v = body(StateItem::Invite(invite(false)));
    v[8 + 1 + 32 + 1] = 1;
    assert_eq!(state_err(state_kind::INVITE, &v), ErrorKind::PaddingNonZero);
    // its key secret (M5c layouts §6): there in a personal link, never zero, and in no other
    let ks = 8 + 1 + 32 + 1 + 32;
    let mut v = i.clone();
    v[ks..ks + 32].fill(0);
    assert_eq!(state_err(state_kind::INVITE, &v), ErrorKind::OutOfRange(Field::DevlinkValue));
    let mut v = body(StateItem::Invite(invite(false)));
    v[ks + 31] = 1;
    assert_eq!(state_err(state_kind::INVITE, &v), ErrorKind::OutOfRange(Field::DevlinkValue));
    assert!(StateItem::Invite(InviteRow { key_secret: None, ..invite(true) }).to_record().is_err());
    assert!(StateItem::Invite(InviteRow { key_secret: Some(SecretKey32::from_bytes([0; 32])), ..invite(true) }).to_record().is_err());
    assert!(StateItem::Invite(InviteRow { key_secret: Some(sk(1)), ..invite(false) }).to_record().is_err());
    let state_at = INVITE_ROW_LEN - 16 - 2;
    for s in [0u8, 5] {
        let mut v = i.clone();
        v[state_at] = s;
        assert_eq!(state_err(state_kind::INVITE, &v), ErrorKind::OutOfRange(Field::DevlinkValue));
    }
    let mut v = i.clone();
    v[INVITE_ROW_LEN - 16..].fill(0);
    assert_eq!(state_err(state_kind::INVITE, &v), ErrorKind::OutOfRange(Field::Device));
    assert!(StateItem::Invite(InviteRow { access_key: Some(sk(1)), ..invite(false) }).to_record().is_err());
    assert!(StateItem::Invite(InviteRow { label: UserText(vec![b'x'; INVITE_LABEL_MAX + 1]), ..invite(false) }).to_record().is_err());
    // setting ids and booleans
    assert_eq!(state_err(state_kind::SETTING, &[0, 1]), ErrorKind::OutOfRange(Field::DevlinkValue));
    assert_eq!(state_err(state_kind::SETTING, &[6, 1]), ErrorKind::OutOfRange(Field::DevlinkValue));
    assert_eq!(state_err(state_kind::SETTING, &[5, 2]), ErrorKind::OutOfRange(Field::DevlinkValue));
    assert_eq!(state_err(state_kind::SETTING, &[1, 2]), ErrorKind::OutOfRange(Field::DevlinkValue));
    assert_eq!(state_err(state_kind::SETTING, &[3, 0, 0, 0]), ErrorKind::Truncated);
    // mailbox slots and states
    let m = body(StateItem::MailboxOwn(MailboxOwn { slot: 0, account_id: pat(1), key: sk(2), state: 1, asked_ms: 3, listen_until_epoch: None }));
    let mut v = m.clone();
    v[0] = 5;
    assert_eq!(state_err(state_kind::MAILBOX_OWN, &v), ErrorKind::OutOfRange(Field::DevlinkValue));
    let mut v = m.clone();
    v[65] = 4;
    assert_eq!(state_err(state_kind::MAILBOX_OWN, &v), ErrorKind::OutOfRange(Field::DevlinkValue));
    let d = body(StateItem::MailboxDuty(MailboxDuty { owner: pat(1), key: sk(2), slot: 0, accepted_ms: 3, last_owner_seen_ms: 4, state: 1 }));
    let mut v = d.clone();
    v[64] = 5;
    assert_eq!(state_err(state_kind::MAILBOX_DUTY, &v), ErrorKind::OutOfRange(Field::DevlinkValue));
    let mut v = d.clone();
    v[d.len() - 1] = 3;
    assert_eq!(state_err(state_kind::MAILBOX_DUTY, &v), ErrorKind::OutOfRange(Field::DevlinkValue));
    // the sync clock and counters stay below 2^63; keys are 1..=32 bytes
    assert_eq!(state_err(state_kind::SYNC_CLOCK, &SYNC_COUNTER_MAX.to_be_bytes()), ErrorKind::OutOfRange(Field::DevlinkValue));
    assert!(StateItem::SyncClock(SYNC_COUNTER_MAX).to_record().is_err());
    let lww = SyncLww { kind: 1, key: vec![7], counter: 1, device_id: pat(1), tombstone_until_ms: None, undoes: None };
    let l = body(StateItem::SyncLww(lww.clone()));
    for n in [0u8, 57] {
        let mut v = l.clone();
        v[1] = n;
        assert_eq!(state_err(state_kind::SYNC_LWW, &v), ErrorKind::OutOfRange(Field::DevlinkValue), "{n}");
    }
    let mut v = l.clone();
    v[3..11].copy_from_slice(&SYNC_COUNTER_MAX.to_be_bytes());
    assert_eq!(state_err(state_kind::SYNC_LWW, &v), ErrorKind::OutOfRange(Field::DevlinkValue));
    let mut v = l.clone();
    v[11..27].fill(0);
    assert_eq!(state_err(state_kind::SYNC_LWW, &v), ErrorKind::OutOfRange(Field::Device));
    assert!(StateItem::SyncLww(SyncLww { key: vec![], ..lww.clone() }).to_record().is_err());
    assert!(StateItem::SyncLww(SyncLww { key: vec![0; 57], ..lww.clone() }).to_record().is_err());
    // kinds 1..=20 only (Q-M5a-30), but `Block`, and `Answered`: the others come whole, as ops (M5c
    // layouts §6). A 56-byte key (an Unblock's, orch 7808384432) goes
    for k in [0u8, 5, 21, 22, 23, 24, 26, 27, 28, 29, 30, 31, 32, 255] {
        let mut v = l.clone();
        v[0] = k;
        assert_eq!(state_err(state_kind::SYNC_LWW, &v), ErrorKind::OutOfRange(Field::DevlinkValue), "kind {k}");
        assert!(StateItem::SyncLww(SyncLww { kind: k, ..lww.clone() }).to_record().is_err());
    }
    let wide = SyncLww { kind: 2, key: vec![0x22; SYNC_LWW_KEY_MAX], ..lww.clone() };
    assert!(matches!(StateItem::from_record(&rec(state_kind::SYNC_LWW, body(StateItem::SyncLww(wide.clone())))).unwrap(), StateItem::SyncLww(x) if x == wide));
    assert_eq!(SYNC_LWW_KEY_MAX, 56);
    // `undoes` (§7.3 row 18): 24 B after the tombstone, present exactly for kind 6
    assert_eq!(l.len(), 3 + 8 + 16 + 8 + 24);
    let mut v = l.clone();
    v[35..43].copy_from_slice(&5u64.to_be_bytes());
    v[43..59].fill(9);
    assert_eq!(state_err(state_kind::SYNC_LWW, &v), ErrorKind::OutOfRange(Field::DevlinkValue), "undoes on kind 1");
    let named = OpId { counter: 5, device_id: pat(9) };
    let un = SyncLww { kind: 6, key: block_key(&pat(8), &named).to_vec(), undoes: Some(named), ..lww.clone() };
    let u = body(StateItem::SyncLww(un.clone()));
    assert_eq!(u.len(), 114, "the longest SyncLww row");
    assert!(matches!(StateItem::from_record(&rec(state_kind::SYNC_LWW, u.clone())).unwrap(), StateItem::SyncLww(x) if x == un));
    let ua = 2 + 56 + 8 + 16 + 8;
    let mut v = u.clone();
    v[ua..ua + 24].fill(0);
    assert_eq!(state_err(state_kind::SYNC_LWW, &v), ErrorKind::OutOfRange(Field::DevlinkValue), "kind 6 without undoes");
    let mut v = u.clone();
    v[ua..ua + 8].fill(0);
    assert_eq!(state_err(state_kind::SYNC_LWW, &v), ErrorKind::OutOfRange(Field::DevlinkValue), "undoes counter 0");
    let mut v = u.clone();
    v[ua..ua + 8].copy_from_slice(&SYNC_COUNTER_MAX.to_be_bytes());
    assert_eq!(state_err(state_kind::SYNC_LWW, &v), ErrorKind::OutOfRange(Field::DevlinkValue), "undoes counter max");
    let mut v = u.clone();
    v[ua + 8..ua + 24].fill(0);
    assert_eq!(state_err(state_kind::SYNC_LWW, &v), ErrorKind::OutOfRange(Field::DevlinkValue), "undoes device 0");
    // a kind 6 key names exactly its undoes (§4.4, orch 7808384432)
    let mut v = u.clone();
    v[ua + 7] ^= 1;
    assert_eq!(state_err(state_kind::SYNC_LWW, &v), ErrorKind::OutOfRange(Field::DevlinkValue), "undoes other than the key's block");
    let mut v = u.clone();
    v[2 + 32 + 7] ^= 1;
    assert_eq!(state_err(state_kind::SYNC_LWW, &v), ErrorKind::OutOfRange(Field::DevlinkValue), "key other than the undoes");
    assert!(StateItem::SyncLww(SyncLww { undoes: None, ..un.clone() }).to_record().is_err());
    assert!(StateItem::SyncLww(SyncLww { kind: 1, ..un.clone() }).to_record().is_err());
    assert!(StateItem::SyncLww(SyncLww { key: vec![7], ..un.clone() }).to_record().is_err(), "kind 6 with a short key");
    assert!(StateItem::SyncLww(SyncLww { undoes: Some(OpId { counter: 0, device_id: pat(9) }), kind: 6, ..lww.clone() }).to_record().is_err());
    // an op that comes whole (kind 24; M5c layouts §6): as `SyncOp` encodes it, of the kinds whose
    // body no other record says
    let op = block_op();
    let o = body(StateItem::Op(Box::new(block_op())));
    assert_eq!(o, op.encode().unwrap().to_vec());
    let of = |body: SyncBody| StateItem::Op(Box::new(SyncOp { id: OpId { counter: 3, device_id: pat(1) }, body }));
    let marks = Marks::new(vec![pat(3)]).unwrap();
    let ended = SyncBody::BlockedBy { account_id: pat(1), s_id: pat(2), day: 20_452, state: BlockedState::Ended };
    for fine in [
        SyncBody::Mark { account_id: pat(1), device_id: pat(2), marks },
        SyncBody::DoorOpened { group: [0; 32], at_ms: 5 },
        SyncBody::HeardAhead { kind: sync_kind::BLOCK, op: op.id, heard_ms: 6 },
        ended,
    ] {
        let k = fine.kind();
        assert!(whole_op_kind(k));
        let r = of(fine).to_record().unwrap();
        assert!(matches!(StateItem::from_record(&r).unwrap(), StateItem::Op(x) if x.body.kind() == k && x.id.counter == 3));
    }
    for other in [SyncBody::Answered { account_id: pat(1) }, SyncBody::ContactRemoved { account_id: pat(1) }, SyncBody::Unblock { undoes: op.id, account_id: pat(1) }] {
        let k = other.kind();
        assert!(!whole_op_kind(k));
        let bytes = SyncOp { id: OpId { counter: 3, device_id: pat(1) }, body: other };
        assert_eq!(state_err(state_kind::OP, &bytes.encode().unwrap()), ErrorKind::OutOfRange(Field::SyncKind), "kind {k}");
        assert!(StateItem::Op(Box::new(bytes)).to_record().is_err());
    }
    assert!(StateItem::from_record(&rec(state_kind::OP, vec![])).is_err());
    let mut v = o.clone();
    v[0] = SYNC_VERSION - 1;
    assert_eq!(state_err(state_kind::OP, &v), ErrorKind::UnknownVersion);
    // a sync_gone row (kind 22; orch, 2026-12-17): kind (1) ‖ key_hash (8) ‖ counter (8) ‖
    // device_id (16), 33 B; kinds 4, 5, 6 and 11; counter 1..SYNC_COUNTER_MAX; device not zero
    let gone = SyncGone { kind: 5, key_hash: pat(3), counter: 9, device_id: pat(4) };
    let g = body(StateItem::SyncGone(gone.clone()));
    assert_eq!(g.len(), SYNC_GONE_LEN);
    assert_eq!(SYNC_GONE_LEN, 33);
    assert_eq!((g[0], &g[1..9], &g[9..17], &g[17..]), (5, &pat::<8>(3)[..], &9u64.to_be_bytes()[..], &pat::<16>(4)[..]));
    for k in [4u8, 5, 6, 11] {
        let x = SyncGone { kind: k, ..gone.clone() };
        assert!(matches!(StateItem::from_record(&rec(state_kind::SYNC_GONE, body(StateItem::SyncGone(x.clone())))).unwrap(), StateItem::SyncGone(y) if y == x));
    }
    for k in [0u8, 1, 3, 7, 10, 12, 20, 21, 22, 23, 25, 31, 255] {
        let mut v = g.clone();
        v[0] = k;
        assert_eq!(state_err(state_kind::SYNC_GONE, &v), ErrorKind::OutOfRange(Field::DevlinkValue), "gone kind {k}");
        assert!(StateItem::SyncGone(SyncGone { kind: k, ..gone.clone() }).to_record().is_err());
    }
    for c in [0u64, SYNC_COUNTER_MAX, u64::MAX] {
        let mut v = g.clone();
        v[9..17].copy_from_slice(&c.to_be_bytes());
        assert_eq!(state_err(state_kind::SYNC_GONE, &v), ErrorKind::OutOfRange(Field::DevlinkValue), "counter {c}");
        assert!(StateItem::SyncGone(SyncGone { counter: c, ..gone.clone() }).to_record().is_err());
    }
    let mut v = g.clone();
    v[17..].fill(0);
    assert_eq!(state_err(state_kind::SYNC_GONE, &v), ErrorKind::OutOfRange(Field::Device));
    assert!(StateItem::SyncGone(SyncGone { device_id: [0; 16], ..gone.clone() }).to_record().is_err());
    assert_eq!(state_err(state_kind::SYNC_GONE, &g[..32]), ErrorKind::Truncated);
    let mut v = g.clone();
    v.push(0);
    assert!(StateItem::from_record(&rec(state_kind::SYNC_GONE, v)).is_err(), "trailing byte");
    let dbg = format!("{:?}", StateItem::SyncGone(SyncGone { key_hash: [0xAB; 8], ..gone }));
    assert!(!dbg.contains("171, 171, 171"), "the key hash is not printed: {dbg}");
    // E's own device, right after `OwnManifest` (kind 23; orch, issue #1, 7925413089):
    // device_id (16), not zero
    assert_eq!(state_kind::LINKED_BY, 23);
    let lb = body(StateItem::LinkedBy(pat(7)));
    assert_eq!(lb.as_slice(), &pat::<16>(7)[..]);
    assert!(matches!(StateItem::from_record(&rec(state_kind::LINKED_BY, lb.clone())).unwrap(), StateItem::LinkedBy(d) if d == pat::<16>(7)));
    assert_eq!(state_err(state_kind::LINKED_BY, &[0; 16]), ErrorKind::OutOfRange(Field::Device));
    assert!(StateItem::LinkedBy([0; 16]).to_record().is_err());
    assert_eq!(state_err(state_kind::LINKED_BY, &lb[..15]), ErrorKind::Truncated);
    assert_eq!(state_err(state_kind::LINKED_BY, &[]), ErrorKind::Truncated);
    let mut v = lb.clone();
    v.push(0);
    assert_eq!(state_err(state_kind::LINKED_BY, &v), ErrorKind::TrailingBytes);
    // labels, padding, the AKS inside and the conversation id
    assert!(StateItem::DeviceLabel { device_id: pat(1), label: UserText(vec![b'x'; DEVICE_LABEL_MAX + 1]), last_seen_ms: None }.to_record().is_err());
    assert_eq!(state_err(state_kind::DEVICE_LABEL, &[0; 16 + 33 + 8]), ErrorKind::OutOfRange(Field::Device));
    assert_eq!(state_err(state_kind::PADDING, &[0, 0, 1]), ErrorKind::PaddingNonZero);
    let mut v = body(StateItem::OwnAks(OwnAks { listen_until_epoch: None, set: own_aks(1) }));
    v[8..16].fill(0);
    assert!(StateItem::from_record(&rec(state_kind::OWN_AKS, v)).is_err());
    assert_eq!(state_err(state_kind::CONVERSATION_SETTING, &[0; 52]), ErrorKind::OutOfRange(Field::DevlinkValue));
}

#[test]
fn history_rejections() {
    let body = |h: HistoryItem| h.to_record().unwrap().body.to_vec();
    assert_eq!(hist_err(0, &[]), ErrorKind::OutOfRange(Field::DevlinkRecordKind));
    assert_eq!(hist_err(6, &[]), ErrorKind::OutOfRange(Field::DevlinkRecordKind));
    // conversation: zero id, unknown kind
    let c = body(HistoryItem::Conversation { conv_id: pat(1), kind: 1, peer: pat(2), disappearing_s: 0 });
    let mut v = c.clone();
    v[..16].fill(0);
    assert_eq!(hist_err(history_kind::CONVERSATION, &v), ErrorKind::OutOfRange(Field::DevlinkValue));
    let mut v = c;
    v[16] = 2;
    assert_eq!(hist_err(history_kind::CONVERSATION, &v), ErrorKind::OutOfRange(Field::DevlinkValue));
    // message: delivery, flags, a body longer than body_len
    let all = histories();
    let HistoryItem::Message(head) = &all[1].1 else { unreachable!() };
    let m = body(HistoryItem::Message(head.clone()));
    let mut v = m.clone();
    v[16 + 8 + 32 + 16 + 16 + 2] = 4;
    assert_eq!(hist_err(history_kind::MESSAGE, &v), ErrorKind::OutOfRange(Field::DevlinkValue));
    let mut v = m.clone();
    v[16 + 8 + 32 + 16 + 16 + 3] = 4;
    assert_eq!(hist_err(history_kind::MESSAGE, &v), ErrorKind::ReservedNonZero);
    let mut v = m.clone();
    v.push(b'!');
    assert_eq!(hist_err(history_kind::MESSAGE, &v), ErrorKind::OutOfRange(Field::DevlinkLen));
    assert!(HistoryItem::Message(MessageHead { body_len: 2, ..head.clone() }).to_record().is_err());
    assert_eq!(hist_err(history_kind::MESSAGE, &m[..MESSAGE_HEAD_LEN - 1]), ErrorKind::Truncated);
    // a body piece is not empty
    assert_eq!(hist_err(history_kind::MESSAGE_MORE, &[1; 28]), ErrorKind::Truncated);
    assert!(HistoryItem::MessageMore { conv_id: pat(1), message_id: pat(2), offset: 0, data: UserText::default() }.to_record().is_err());
    // reaction: op, empty emoji
    let r = body(HistoryItem::Reaction { conv_id: pat(1), target: pat(2), account: pat(3), add: false, graph_pos: 4, emoji: UserText(vec![b'x']) });
    let mut v = r.clone();
    v[56] = 3;
    assert_eq!(hist_err(history_kind::REACTION, &v), ErrorKind::OutOfRange(Field::DevlinkValue));
    let mut v = r[..65].to_vec();
    v.push(0);
    assert_eq!(hist_err(history_kind::REACTION, &v), ErrorKind::OutOfRange(Field::DevlinkValue));
    assert!(HistoryItem::Reaction { conv_id: pat(1), target: pat(2), account: pat(3), add: true, graph_pos: 4, emoji: UserText::default() }.to_record().is_err());
}

#[test]
fn secrets_are_not_printed() {
    let items = [
        StateItem::RootSeed(sk(0xAB)),
        StateItem::Contact(ContactRow { reintro_secret: Some(sk(0xAB)), ..contact(true) }),
        StateItem::Invite(InviteRow { seed: sk(0xAB), access_key: Some(sk(0xAB)), key_secret: Some(sk(0xAB)), ..invite(true) }),
        StateItem::Op(Box::new(SyncOp { id: OpId { counter: 1, device_id: pat(1) }, body: SyncBody::Block(BlockOp { account_id: pat(1), blocked_ms: 1, source: 1, again: false, secret: sk(0xAB), told: vec![] }) })),
        StateItem::InvitePrekey { invite_tag: pat(1), prekey_id: 1, created_s: 1, seed: sk(0xAB), superseded_ms: None, delete_after_ms: None },
        StateItem::MailboxOwn(MailboxOwn { slot: 0, account_id: pat(1), key: sk(0xAB), state: 1, asked_ms: 1, listen_until_epoch: None }),
        StateItem::MailboxDuty(MailboxDuty { owner: pat(1), key: sk(0xAB), slot: 0, accepted_ms: 1, last_owner_seen_ms: 1, state: 1 }),
    ];
    let secret = pat::<32>(0xAB);
    let shown = format!("{:?}", secret);
    for it in items {
        let dbg = format!("{it:?}");
        assert!(!dbg.contains(&shown[1..40]), "{dbg}");
    }
}

#[test]
fn user_text_is_not_printed() {
    let c = ContactRow { display_name: UserText(b"Beatrice".to_vec()), nickname: UserText(b"Bee".to_vec()), ..contact(true) };
    let i = InviteRow { label: UserText(b"conference".to_vec()), ..invite(true) };
    let items: Vec<String> = vec![
        format!("{:?}", StateItem::Contact(c)),
        format!("{:?}", StateItem::Invite(i)),
        format!("{:?}", StateItem::Setting(Setting::DisplayName(UserText(b"Beatrice".to_vec())))),
        format!("{:?}", StateItem::DeviceLabel { device_id: pat(1), label: UserText(b"conference".to_vec()), last_seen_ms: None }),
        format!("{:?}", histories()),
    ];
    for dbg in items {
        for word in ["Beatrice", "Bee", "conference", "hello", "piece", "rest", "66, 101"] {
            assert!(!dbg.contains(word), "{word} in {dbg}");
        }
    }
}

/// The key of a `Block` and of the `Unblock` that names it (§4.4; orch, 7808384432):
/// `account_id ‖ counter (8, BE) ‖ device_id`, and back.
#[test]
fn block_keys_name_one_block() {
    let id = OpId { counter: 0x0102_0304_0506_0708, device_id: pat(3) };
    let k = block_key(&pat(2), &id);
    assert_eq!(k.len(), SYNC_BLOCK_KEY_LEN);
    assert_eq!(&k[..32], &pat::<32>(2)[..]);
    assert_eq!(&k[32..40], &[1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(&k[40..], &pat::<16>(3)[..]);
    assert_eq!(split_block_key(&k), Some((pat(2), id)));
    assert_eq!(split_block_key(&k[..55]), None);
    assert_eq!(split_block_key(&[&k[..], &[0]].concat()), None);
    let mut z = k;
    z[32..40].fill(0);
    assert_eq!(split_block_key(&z), None, "counter 0");
    let mut z = k;
    z[32..40].copy_from_slice(&SYNC_COUNTER_MAX.to_be_bytes());
    assert_eq!(split_block_key(&z), None, "counter at the maximum");
    let mut z = k;
    z[40..].fill(0);
    assert_eq!(split_block_key(&z), None, "device 0");
}
