//! Groups (docs/spec/M5b-layouts.md): golden vectors, round trips, and what each decoder refuses.

mod common;

use common::*;
use hp_wire::backup::BackupPiece;
use hp_wire::beacon::ObjectRef;
use hp_wire::consts::*;
use hp_wire::error::Result;
use hp_wire::group::*;
use hp_wire::group_op::*;
use hp_wire::group_records::*;
use hp_wire::group_welcome::*;
use hp_wire::presence::Anchor;
use hp_wire::session::{ctype, ContentObject, DeviceMessage, Envelope};
use hp_wire::{Endpoint, ErrorKind, Field, SecretKey32};

fn sk(seed: u8) -> SecretKey32 {
    SecretKey32::from_bytes(pat(seed))
}

fn kind<T>(r: Result<T>) -> ErrorKind {
    match r {
        Ok(_) => panic!("taken"),
        Err(e) => e.kind,
    }
}

fn oor(f: Field) -> ErrorKind {
    ErrorKind::OutOfRange(f)
}

fn oref(seed: u8) -> ObjectRef {
    ObjectRef { object_key: sk(seed), object_hash: pat(seed + 1), piece_count: 1 }
}

fn located(seed: u8, anchors: usize) -> Located {
    let anchors = (0..anchors as u8).map(|i| Anchor { endpoint: Endpoint::ipv4([192, 0, 2, 10 + i], 4433), node_key: pat(seed + 2 + i) }).collect();
    Located { object: oref(seed), anchors }
}

/// `n` ids, ascending.
fn ids<const N: usize>(n: u8) -> Vec<[u8; N]> {
    let mut l: Vec<[u8; N]> = (0..n).map(pat).collect();
    l.sort_unstable();
    l
}

/// Every shorter input is refused, and one byte more.
fn exact<T>(v: &[u8], decode: impl Fn(&[u8]) -> Result<T>) {
    assert!(decode(v).is_ok());
    // every length of a short one, and some of a long one
    let step = (v.len() / 400).max(1);
    for n in (0..v.len()).step_by(step).chain([v.len() - 1]) {
        assert!(decode(&v[..n]).is_err(), "{n} of {} bytes", v.len());
    }
    let mut x = v.to_vec();
    x.push(0);
    assert!(decode(&x).is_err(), "one byte more");
}

fn with(v: &[u8], at: usize, b: u8) -> Vec<u8> {
    let mut x = v.to_vec();
    x[at] = b;
    x
}

// ------------------------------------------------------------------------- a part of a message

fn part(seq: u64, part: u8, parts: u8, len: usize) -> GroupPart {
    GroupPart { seq, part, parts, state_tag: pat(0x11), secret_id: pat(0x12), data: (0..len).map(|i| i as u8).collect::<Vec<_>>().into() }
}

#[test]
fn a_part_in_a_session_is_golden_and_strict() {
    for (name, orig, p, len) in [
        ("group_dm_one", None, part(7, 0, 1, 40), 10 + 22 + 40),
        ("group_dm_alone", None, part(7, 0, 1, 233), 265),
        ("group_dm_full", None, part(7, 1, 8, 217), 249),
        ("group_dm_resent", Some(pat(0x13)), part(7, 0, 2, 217), 265),
        ("group_dm_control", None, part(0, 0, 1, 224), 256),
    ] {
        let m = GroupDm { orig_device: orig, group_ref: pat(0x14), part: p };
        let v = golden(name, &m.encode().unwrap());
        assert_eq!(v.len(), len, "{name}");
        assert_eq!(v[..2], [0x06, if orig.is_some() { 2 } else { 0 }]);
        assert_eq!(GroupDm::decode(&v).unwrap(), m);
        // a node of today refuses it
        assert_eq!(kind(DeviceMessage::decode(&v)), ErrorKind::UnknownType);
        for bits in [0x01, 0x04, 0x80] {
            assert_eq!(kind(GroupDm::decode(&with(&v, 1, v[1] | bits))), ErrorKind::ReservedNonZero);
        }
        assert_eq!(kind(GroupDm::decode(&with(&v, 0, 1))), ErrorKind::UnknownType);
    }
}

/// `part` counts from 0, all but the last are full, and a control object has one. More than one part
/// are cut at 217 B, so that another own device can send them again as they were.
#[test]
fn a_part_has_one_way_to_be_cut() {
    let dm = |p: GroupPart| GroupDm { orig_device: None, group_ref: pat(0x14), part: p }.encode().map(|v| v.to_vec());
    for (what, p) in [
        ("no parts", part(7, 0, 0, 9)),
        ("nine parts", part(7, 0, 9, 217)),
        ("the second of one", part(7, 1, 1, 9)),
        ("not the last and not full", part(7, 0, 2, 216)),
        ("too full", part(7, 0, 1, 234)),
        ("as full as a part alone", part(7, 0, 2, 233)),
        ("and as the last one", part(7, 1, 2, 218)),
        ("empty", part(7, 0, 1, 0)),
        ("a control object in two", part(0, 0, 2, 217)),
    ] {
        assert_eq!(kind(dm(p)), oor(Field::GroupPart), "{what}");
    }
    // and the decoder says the same of the bytes
    let v = dm(part(7, 0, 2, 217)).unwrap();
    assert_eq!(kind(GroupDm::decode(&v[..v.len() - 1])), oor(Field::GroupPart));
    assert_eq!(kind(GroupDm::decode(&with(&v, 10 + 8, 2))), oor(Field::GroupPart));
    assert_eq!(kind(GroupDm::decode(&with(&v, 10 + 9, 0))), oor(Field::GroupPart));
    assert_eq!(kind(GroupDm::decode(&with(&v, 10 + 9, 9))), oor(Field::GroupPart));
    assert_eq!(kind(GroupDm::decode(&with(&v, 10 + 7, 0))), oor(Field::GroupPart), "seq 0 in two parts");
    // no part at all
    assert!(GroupDm::decode(&v[..10 + 22]).is_err());
}

#[test]
fn a_content_comes_back_from_its_parts() {
    for (room, alone, full) in [(PartRoom::SMALL, 233, 217), (PartRoom::RESENT, 217, 217), (PartRoom::BIG, 283, 283)] {
        assert_eq!(room.longest(), 8 * full);
        for len in [1, alone - 1, alone, alone + 1, 2 * full, 2 * full + 1, 8 * full - 1, 8 * full] {
            let content: Vec<u8> = (0..len).map(|i| (i * 7) as u8).collect();
            let parts = GroupPart::cut(&content, 3, [1; 8], [2; 4], room).unwrap();
            assert_eq!(parts.len(), if len <= alone { 1 } else { len.div_ceil(full) });
            assert_eq!(parts.iter().flat_map(|p| p.data.iter().copied()).collect::<Vec<_>>(), content);
        }
        assert!(GroupPart::cut(&vec![1; 8 * full + 1], 3, [1; 8], [2; 4], room).is_err());
        assert!(GroupPart::cut(&[], 3, [1; 8], [2; 4], room).is_err());
    }
}

/// Another own device sends the parts again as they were, but for a part alone with more than 217 B:
/// that content goes as two.
#[test]
fn another_own_device_can_send_every_part_again() {
    let again = |p: GroupPart| GroupDm { orig_device: Some(pat(0x13)), group_ref: pat(0x14), part: p }.encode().is_ok();
    for len in [1, 217, 218, 233, 234, 434, 1_000, 1_736] {
        let content = vec![7; len];
        let parts = GroupPart::cut(&content, 3, [1; 8], [2; 4], PartRoom::SMALL).unwrap();
        let alone = parts.len() == 1 && len > 217;
        let resent = GroupPart::cut(&content, 3, [1; 8], [2; 4], PartRoom::RESENT).unwrap();
        assert_eq!(parts == resent, !alone, "{len}");
        assert_eq!(resent.len(), if alone { 2 } else { parts.len() });
        assert!(resent.into_iter().all(again));
    }
}

#[test]
fn an_envelope_is_golden_and_its_name_leaves_out_the_arc() {
    let e = GroupEnvelope { arc: Arc { from: 0x0102, to: 0xFFFE }, hint: pat(0x21), sealed: boxed(0x22) };
    let v = golden("group_envelope", &e.encode().unwrap());
    assert_eq!((v.len(), v[0]), (400, 0x17));
    assert_eq!(v[1..5], [0x01, 0x02, 0xFF, 0xFE]);
    assert_eq!(GroupEnvelope::decode(&v).unwrap(), e);
    exact(&v, GroupEnvelope::decode);
    assert_eq!(kind(GroupEnvelope::decode(&with(&v, 0, 0x11))), ErrorKind::UnknownType);
    // a node of today refuses it
    assert_eq!(kind(Envelope::decode(&v)), ErrorKind::UnknownType);
    assert_eq!(e.without_arc()[..], [&v[..1], &v[5..]].concat());
    let mut other = e.clone();
    other.arc = Arc::default();
    assert_eq!(other.without_arc(), e.without_arc());
    let ad = group_message_ad(&pat(0x21), &pat(0x23), &pat(0x24), &pat(0x25), 6, 7);
    let ad = golden("group_message_ad", &ad);
    assert_eq!((ad[0], &ad[89..]), (0x17, &[0, 0, 0, 6, 0, 0, 0, 7][..]));
}

#[test]
fn an_arc_is_from_up_to_but_without_to() {
    let a = Arc { from: 10, to: 13 };
    assert_eq!((a.len(), a.is_empty()), (3, false));
    assert_eq!([9, 10, 12, 13].map(|p| a.contains(p)), [false, true, true, false]);
    // across the end
    let a = Arc { from: 65_534, to: 2 };
    assert_eq!(a.len(), 4);
    assert_eq!([65_533, 65_534, 65_535, 0, 1, 2].map(|p| a.contains(p)), [false, true, true, true, true, false]);
    let none = Arc { from: 5, to: 5 };
    assert!(none.is_empty() && !none.contains(5) && !none.contains(4));
}

#[test]
fn what_an_envelope_seals_is_golden_and_strict() {
    for (name, p) in [("group_plain_one", part(9, 0, 1, 50)), ("group_plain_full", part(9, 0, 8, 283))] {
        let g = GroupPlain { signature: pat(0x31), part: p };
        let v = golden(name, &g.encode().unwrap());
        assert_eq!(v.len(), 371);
        assert_eq!(v[64..], GroupPlain::rest(&g.part).unwrap()[..]);
        assert_eq!(GroupPlain::decode(&v).unwrap(), g);
        exact(&v, GroupPlain::decode);
    }
    let v = GroupPlain { signature: pat(0x31), part: part(9, 0, 1, 50) }.encode().unwrap();
    assert_eq!(kind(GroupPlain::decode(&with(&v, 370, 1))), ErrorKind::PaddingNonZero);
    // a length that takes in padding makes another part, and one over the end none
    assert_eq!(GroupPlain::decode(&with(&v, 65, v[65] + 1)).unwrap().part.data.len(), 51);
    assert_eq!(kind(GroupPlain::decode(&with(&v, 64, 2))), oor(Field::GroupLen));
    assert_eq!(kind(GroupPlain::decode(&with(&v, 65, 21))), oor(Field::GroupPart));
}

#[test]
fn long_content_is_golden_and_names_what_it_is() {
    let l = LongContent { inner: ctype::TEXT, at: located(0x35, 3) };
    let v = golden("group_long", &l.encode().unwrap());
    assert_eq!(v.len(), 1 + 65 + 151);
    exact(&v, LongContent::decode);
    assert_eq!(LongContent::decode(&v).unwrap().encode().unwrap()[..], v[..]);
    for t in 0..=255u8 {
        let ok = matches!(t, 0x01 | 0x02 | 0x04 | 0x0B);
        assert_eq!(LongContent::decode(&with(&v, 0, t)).is_ok(), ok, "{t:#04x}");
        assert_eq!(LongContent { inner: t, at: located(0x35, 0) }.encode().is_ok(), ok);
    }
}

// ------------------------------------------------------------------------------ control objects

fn controls() -> Vec<(&'static str, GroupControl, u8, usize)> {
    let sender_key = SenderKey { generation: 3, n: 999, chain_key: sk(0x44), hint_key: sk(0x45), sign_pub: pat(0x46), next_seq: 12 };
    let hello = |wants_chain| GroupControl::Hello(Hello { op_key_hash: pat(0x47), ack_key: sk(0x48), manifest_version: 4, secret_id: pat(0x49), wants_chain });
    vec![
        ("group_op_notice", GroupControl::OpNotice { op_hash: pat(0x40), at: located(0x41, 2) }, 0x28, 198),
        ("group_sender_key", GroupControl::SenderKey(sender_key), 0x29, 112),
        ("group_hello", hello(false), 0x2A, 77),
        ("group_hello_chain", hello(true), 0x2A, 77),
        ("group_ask_secret", GroupControl::Ask(Ask::Secret), 0x2B, 2),
        ("group_ask_messages", GroupControl::Ask(Ask::Messages(ids(24))), 0x2B, 194),
        ("group_ask_ops", GroupControl::Ask(Ask::Ops(ids(6))), 0x2B, 194),
        ("group_ask_keys", GroupControl::Ask(Ask::Keys(vec![pat(1)])), 0x2B, 34),
        ("group_ask_welcome", GroupControl::Ask(Ask::Welcome), 0x2B, 2),
        ("group_heads", GroupControl::Heads(Heads { log: pat(0x4A), state: pat(0x4B), unknown: 255, ops: ids(4), messages: ids(8) }), 0x2C, 211),
        ("group_heads_none", GroupControl::Heads(Heads { log: pat(0x4A), state: pat(0x4B), unknown: 0, ops: vec![], messages: vec![] }), 0x2C, 19),
        ("group_secret", GroupControl::Secret(GroupSecret { group_secret: sk(0x4C), door_key: sk(0x4D), op_hash: pat(0x4E) }), 0x2D, 96),
        ("group_welcome", GroupControl::Welcome(Welcome { group_id: pat(0x4F), at: located(0x50, 2) }), 0x2E, 198),
        ("group_mailbox_set", GroupControl::MailboxGroupKey(MailboxGroupKey { slot: 4, i: 2, keys: Some((sk(0x55), sk(0x56))) }), 0x2F, 67),
        ("group_mailbox_drop", GroupControl::MailboxGroupKey(MailboxGroupKey { slot: 0, i: 0, keys: None }), 0x2F, 67),
    ]
}

/// Every control object is golden, comes back as it went, and fits one part in a small group too.
#[test]
fn control_objects_are_golden_and_fit_one_part() {
    for (name, c, t, len) in controls() {
        assert_eq!(c.ctype(), t, "{name}");
        let v = golden(name, &c.encode().unwrap());
        assert_eq!(v.len(), len, "{name}");
        assert!(v.len() <= GROUP_CONTROL_MAX);
        assert_eq!(GroupControl::decode(t, &v).unwrap().encode().unwrap()[..], v[..], "{name}");
        exact(&v, |b| GroupControl::decode(t, b));
        let object = ContentObject { ctype: t, sent_ms: 1_764_000_000_123, parents: vec![], payload: v }.encode().unwrap();
        assert_eq!(GroupPart::cut(&object, 0, [0; 8], [0; 4], PartRoom::SMALL).unwrap().len(), 1, "{name}");
        // a node of today refuses it
        assert_eq!(kind(ContentObject::decode(&object)), ErrorKind::UnknownType);
    }
    for t in [0x00, 0x0D, 0x27, 0x30] {
        assert_eq!(kind(GroupControl::decode(t, &[])), ErrorKind::UnknownType);
    }
}

#[test]
fn control_objects_refuse_what_the_text_does_not_name() {
    let get = |n: &str| controls().into_iter().find(|c| c.0 == n).map(|c| c.1.encode().unwrap().to_vec()).unwrap();
    // a third anchor would not fit
    assert_eq!(kind(GroupControl::OpNotice { op_hash: [1; 32], at: located(1, 3) }.encode()), oor(Field::AnchorCount));
    let mut v = [&[1u8; 32][..], &oref(1).encode().unwrap()].concat();
    v.push(3);
    for a in 0..3u8 {
        v.extend_from_slice(&with(&[0u8; 50], 17, a + 1));
    }
    assert_eq!(kind(GroupControl::decode(0x28, &v)), oor(Field::AnchorCount));
    // a chain ends after 1 000 messages
    let v = get("group_sender_key");
    assert_eq!(kind(GroupControl::decode(0x29, &with(&v, 7, v[7] + 1))), oor(Field::GroupValue));
    // one flag has a name
    let v = get("group_hello");
    for b in [2, 3, 0x80] {
        assert_eq!(kind(GroupControl::decode(0x2A, &with(&v, 76, b))), ErrorKind::ReservedNonZero);
    }
    // an ask
    for bad in [&[0u8, 0][..], &[6, 0], &[1, 1, 0, 0, 0, 0, 0, 0, 0, 0], &[5, 1], &[2, 0], &[3, 0], &[4, 0]] {
        assert!(GroupControl::decode(0x2B, bad).is_err(), "{bad:?}");
    }
    assert!(GroupControl::Ask(Ask::Messages(vec![])).encode().is_err());
    assert!(GroupControl::Ask(Ask::Messages(vec![[0; 8]; 25])).encode().is_err());
    assert!(GroupControl::Ask(Ask::Ops(vec![[0; 32]; 7])).encode().is_err());
    assert_eq!(kind(GroupControl::decode(0x2B, &[&[2u8, 25][..], &[0; 200]].concat())), oor(Field::GroupLen));
    assert_eq!(kind(GroupControl::decode(0x2B, &[&[3u8, 7][..], &[0; 224]].concat())), oor(Field::GroupLen));
    // ids are ascending, none twice
    let (one, two) = ([1u8; 32], [2u8; 32]);
    for (l, k) in [(vec![two, one], ErrorKind::NotSorted(Field::GroupId)), (vec![one, one], ErrorKind::Duplicate(Field::GroupId))] {
        assert_eq!(kind(GroupControl::Ask(Ask::Ops(l.clone())).encode()), k);
        assert_eq!(kind(GroupControl::decode(0x2B, &[&[4u8, 2][..], &l.concat()].concat())), k);
        assert_eq!(kind(GroupControl::decode(0x2C, &[&[0u8; 17][..], &[2], &l.concat(), &[0]].concat())), k);
        assert_eq!(kind(GroupControl::Heads(Heads { log: [0; 8], state: [0; 8], unknown: 0, ops: l.clone(), messages: vec![] }).encode()), k);
        let short: Vec<[u8; 8]> = l.iter().map(|x| [x[0]; 8]).collect();
        assert_eq!(kind(GroupControl::decode(0x2B, &[&[2u8, 2][..], &short.concat()].concat())), k);
        assert_eq!(kind(GroupControl::Heads(Heads { log: [0; 8], state: [0; 8], unknown: 0, ops: vec![], messages: short }).encode()), k);
    }
    // heads
    assert_eq!(kind(GroupControl::decode(0x2C, &[&[0u8; 17][..], &[5], &[0; 161]].concat())), oor(Field::GroupLen));
    assert_eq!(kind(GroupControl::decode(0x2C, &[&[0u8; 17][..], &[0, 9], &[0; 72]].concat())), oor(Field::GroupLen));
    // a mailbox key
    let v = get("group_mailbox_set");
    assert_eq!(kind(GroupControl::decode(0x2F, &with(&v, 0, 5))), oor(Field::MailboxSlot));
    assert_eq!(kind(GroupControl::decode(0x2F, &with(&v, 1, 3))), oor(Field::GroupValue));
    assert_eq!(kind(GroupControl::decode(0x2F, &with(&v, 2, 3))), oor(Field::Kind));
    assert_eq!(kind(GroupControl::decode(0x2F, &with(&v, 2, 2))), ErrorKind::PaddingNonZero, "a drop has no keys");
}

// -------------------------------------------------------------------------------------- objects

#[test]
fn objects_and_notices_are_golden_and_strict() {
    let o = GroupObject { kind: object_kind::CONTENT, bytes: b"a long story".to_vec().into() };
    let v = golden("group_object", &o.encode().unwrap());
    let back = GroupObject::decode(&v).unwrap();
    assert_eq!((back.kind, &back.bytes[..]), (4, &b"a long story"[..]));
    assert!(GroupObject::decode(&v[..1]).is_err() && GroupObject::decode(&[]).is_err());
    for k in [0, 8, 255] {
        assert_eq!(kind(GroupObject::decode(&with(&v, 0, k))), oor(Field::Kind));
    }
    let big = |n: usize| GroupObject { kind: 1, bytes: vec![1; n].into() }.encode().map(|v| v.len());
    // with its nonce and tag as large as a manifest object
    assert_eq!(big(GROUP_OBJECT_BYTES_MAX).unwrap() + 24 + 16, 96 * 1024);
    assert!(big(GROUP_OBJECT_BYTES_MAX + 1).is_err());

    let s = GroupObjectSealed { nonce: pat(0x61), ct: (0..60).collect() };
    let v = golden("group_object_sealed", &s.encode().unwrap());
    assert_eq!(GroupObjectSealed::decode(&v).unwrap(), s);
    assert!(GroupObjectSealed::decode(&v[..41]).is_err() && GroupObjectSealed::decode(&v[..42]).is_ok());
    assert!(GroupObjectSealed::decode(&vec![0; 96 * 1024]).is_ok() && GroupObjectSealed::decode(&vec![0; 96 * 1024 + 1]).is_err());
    assert_eq!(golden("group_object_ad", &group_object_ad(&pat(0x62)))[..2], [2, 0x12]);

    for (name, anchors) in [("group_door_plain_min", 0), ("group_door_plain_max", 3)] {
        let p = DoorNoticePlain { account_id: pat(0x63), manifest_version: 9, at: located(0x64, anchors) };
        let v = golden(name, &p.encode().unwrap());
        assert_eq!(v.len(), 256);
        assert_eq!(DoorNoticePlain::decode(&v).unwrap().encode().unwrap()[..], v[..]);
        exact(&v, DoorNoticePlain::decode);
        let mut x = v.clone();
        x[32..40].fill(0);
        assert_eq!(kind(DoorNoticePlain::decode(&x)), oor(Field::Version));
        if anchors == 0 {
            assert_eq!(kind(DoorNoticePlain::decode(&with(&v, 255, 1))), ErrorKind::PaddingNonZero);
        }
    }
    let n = DoorNotice { nonce: pat(0x65), ct: boxed(0x66) };
    let v = golden("group_door_notice", &n.encode());
    assert_eq!((v.len(), &v[..2]), (298, &[2, 3][..]));
    assert_eq!(DoorNotice::decode(&v).unwrap(), n);
    exact(&v, DoorNotice::decode);
    assert_eq!(kind(DoorNotice::decode(&with(&v, 1, 2))), ErrorKind::UnknownVersion, "a ReintroNotice isn't one");
    assert_eq!(golden("group_door_ad", &door_notice_ad(&pat(0x62)))[..2], [2, 3]);
}

#[test]
fn link_messages_are_golden_and_strict() {
    let arc = Arc { from: 1, to: 2 };
    for (name, body, len) in [
        ("group_link_took", GroupLinkBody::Took { envelope: pat(0x71), arc, answer: TookAnswer::Took }, 9 + 21),
        ("group_link_served", GroupLinkBody::Served { envelope: pat(0x71), arc, acks: 300 }, 9 + 22),
        ("group_link_ask", GroupLinkBody::AskObject((0..8).map(pat).collect()), 9 + 1 + 256),
        ("group_link_object", GroupLinkBody::Object { object_hash: pat(0x72), piece: BackupPiece { index: 13, count: 14, data: vec![7; 40] } }, 9 + 32 + 3 + 40),
    ] {
        let m = GroupLinkMsg { group_ref: pat(0x70), body };
        let v = golden(name, &m.encode().unwrap());
        let t = m.msg_type();
        assert_eq!((v.len(), v[0]), (len, 1), "{name}");
        assert_eq!(v[1..9], pat::<8>(0x70));
        assert!(GroupLinkMsg::decode(t, &v).unwrap() == m);
        assert_eq!(kind(GroupLinkMsg::decode(t, &with(&v, 0, 2))), ErrorKind::UnknownVersion);
        for t in [0, 5, 255] {
            assert_eq!(kind(GroupLinkMsg::decode(t, &v)), ErrorKind::UnknownType);
        }
        if t != link_type::OBJECT {
            exact(&v, |b| GroupLinkMsg::decode(t, b));
        }
    }
    // the largest object has 14 pieces, though the form lets a backup have more
    let object = |index, count| GroupLinkMsg { group_ref: pat(0x70), body: GroupLinkBody::Object { object_hash: pat(0x72), piece: BackupPiece { index, count, data: vec![7; 40] } } };
    assert_eq!(GROUP_OBJECT_MAX.div_ceil(BACKUP_PIECE_DATA_MAX), 14);
    assert!(object(13, 14).encode().is_ok());
    assert_eq!(kind(object(14, 15).encode()), oor(Field::BackupPiece));
    let v = with(&with(&object(13, 14).encode().unwrap(), 43, 15), 42, 14);
    assert_eq!(kind(GroupLinkMsg::decode(link_type::OBJECT, &v)), oor(Field::BackupPiece));
    let took = GroupLinkMsg { group_ref: pat(0x70), body: GroupLinkBody::Took { envelope: pat(0x71), arc, answer: TookAnswer::CantOpen } }.encode().unwrap();
    for b in [0, 4] {
        assert_eq!(kind(GroupLinkMsg::decode(1, &with(&took, 29, b))), oor(Field::GroupValue));
    }
    for n in [0, 9] {
        assert!(GroupLinkMsg { group_ref: [0; 8], body: GroupLinkBody::AskObject(vec![[0; 32]; n]) }.encode().is_err());
    }
    assert!(GroupLinkMsg::decode(3, &[&[1u8][..], &[0; 8], &[0]].concat()).is_err());
}

/// The parts have the net channel's header, and come back in their order alone.
#[test]
fn a_link_message_goes_in_parts_and_comes_back() {
    let object = GroupLinkMsg { group_ref: pat(0x70), body: GroupLinkBody::Object { object_hash: pat(0x72), piece: BackupPiece { index: 0, count: 14, data: vec![7; BACKUP_PIECE_DATA_MAX] } } };
    let took = GroupLinkMsg { group_ref: pat(0x70), body: GroupLinkBody::Took { envelope: pat(0x71), arc: Arc::default(), answer: TookAnswer::Paused } };
    assert_eq!(object.encode().unwrap().len(), GROUP_LINK_MSG_MAX);
    let v = golden("group_link_part", &GroupLinkPart::split(&took, 0x0102, FRAME_M_CAP).unwrap()[0].encode().unwrap());
    assert_eq!(v[..9], [6, 1, 1, 2, 0, 0, 0, 1, 1]);
    assert_eq!(GroupLinkPart::decode(&v).unwrap().data, took.encode().unwrap());
    for bad in [&v[..8], &v[..7], &with(&v, 0, 5), &with(&v, 5, 1), &with(&v, 7, 0), &with(&v, 7, 65)] {
        assert!(GroupLinkPart::decode(bad).is_err());
    }
    for cap in [FRAME_S_CAP, FRAME_M_CAP] {
        let mut r = GroupLinkReassembly::default();
        let mut whole = 0;
        for (seq, m) in [&took, &object, &took].into_iter().enumerate() {
            for p in GroupLinkPart::split(m, seq as u16, cap).unwrap() {
                let p = p.encode().unwrap();
                assert!(p.len() <= cap);
                if let Some(back) = r.push(GroupLinkPart::decode(&p).unwrap()).unwrap() {
                    assert!(back == *m);
                    whole += 1;
                }
            }
        }
        assert_eq!(whole, 3);
    }
    let parts = || GroupLinkPart::split(&object, 0, FRAME_M_CAP).unwrap();
    let wrong = |l: Vec<GroupLinkPart>| {
        let mut r = GroupLinkReassembly::default();
        l.into_iter().map(|p| r.push(p)).last().unwrap().err().map(|e| e.kind)
    };
    let bad = Some(oor(Field::GroupPart));
    assert_eq!(wrong(parts().split_off(1)), bad, "not from the first");
    let mut l = parts();
    l.remove(1);
    l.truncate(2);
    assert_eq!(wrong(l), bad, "one is missing");
    assert_eq!(wrong(GroupLinkPart::split(&took, 1, FRAME_M_CAP).unwrap()), bad, "one message is missing");
    let mut l = parts();
    l.truncate(2);
    l[1].msg_type = 1;
    assert_eq!(wrong(l), bad, "another type");
    // more than a message can have
    let long = (0..64).map(|part| GroupLinkPart { msg_type: 4, msg_seq: 0, part, parts: 64, data: vec![1; 200] }).take(37).collect();
    assert_eq!(wrong(long), bad);
}

fn person(first: u8, devices: usize) -> Person {
    let mut account: [u8; 32] = pat(0xA8);
    account[0] = first;
    Person { account, role: Role::Member, muted: false, manifest_version: 3, manifest_hash: pat(0xA9), manifest: Some(located(0xAA, 2)), devices: (0..devices).map(|i| (pat_id(i), pat(0xB0 + i as u8))).collect() }
}

fn pat_id(i: usize) -> [u8; 16] {
    (1 + i as u128).to_be_bytes()
}

fn state(accepts: usize, people: Vec<Person>) -> WelcomeState {
    WelcomeState {
        group_secret: sk(0x01),
        group_secret_before: None,
        door_key: sk(0x02),
        door_key_before: Some(sk(0x03)),
        join_seed: Some(sk(0x04)),
        log: pat(0x05),
        state: pat(0x06),
        // in the order of the reigns, not by their hashes
        accepts: (0..accepts).rev().map(|i| [i as u8; 32]).collect(),
        refs: vec![(RefKind::Log, oref(0x07)), (RefKind::People, oref(0x08)), (RefKind::Proofs, oref(0x09))],
        people,
    }
}

#[test]
fn a_welcomes_state_is_golden_and_strict() {
    let owner = Person { role: Role::Owner, ..person(1, 1) };
    let muted = Person { role: Role::Admin, muted: true, ..person(2, 8) };
    let new = Person { manifest: None, ..person(3, 0) };
    let v = golden("group_state", &state(2, vec![owner, muted, new]).encode().unwrap());
    let head = 1 + 160 + 16;
    // 338 B for a person of two devices, 48 for each device and 166 for the manifest
    assert_eq!(v.len(), head + 2 + 64 + 1 + 3 * 66 + 2 + 3 * (338 - 96) + 9 * 48 - 166);
    assert_eq!(v[head..head + 2], [0, 3], "the first reign counts");
    assert_eq!(WelcomeState::decode(&v).unwrap().encode().unwrap()[..], v[..]);
    exact(&v, WelcomeState::decode);
    let back = WelcomeState::decode(&v).unwrap();
    assert!(back.group_secret_before.is_none() && back.door_key_before.is_some());
    let mut unknown = v.clone();
    unknown[1 + 4 * 32..1 + 5 * 32].fill(0);
    assert!(WelcomeState::decode(&unknown).unwrap().join_seed.is_none(), "not the adder's");
    assert_eq!(kind(WelcomeState::decode(&with(&v, 0, 2))), ErrorKind::UnknownVersion);
    assert_eq!(kind(WelcomeState::decode(&with(&v, head + 1, 0))), oor(Field::GroupLen), "no reign at all");
    let refs = head + 2 + 64;
    for k in [0, 1, 2, 4, 5, 8] {
        assert_eq!(kind(WelcomeState::decode(&with(&v, refs + 1, k))), oor(Field::Kind));
    }
    let first = refs + 1 + 3 * 66 + 2;
    for k in [0, 4] {
        assert_eq!(kind(WelcomeState::decode(&with(&v, first + 32, k))), oor(Field::GroupValue), "role");
    }
    assert_eq!(kind(WelcomeState::decode(&with(&v, first + 33, 2))), oor(Field::GroupValue), "muted");
    assert_eq!(kind(WelcomeState::decode(&with(&v, first + 74, 2))), oor(Field::GroupValue), "has_ref");
    assert_eq!(kind(WelcomeState::decode(&with(&v, first, 9))), ErrorKind::NotSorted(Field::GroupAccount));
    assert_eq!(kind(state(0, vec![person(2, 1), person(2, 1)]).encode()), ErrorKind::Duplicate(Field::GroupAccount));
    assert_eq!(kind(state(0, vec![person(2, 9)]).encode()), oor(Field::DeviceCount));
    let mut twice = person(2, 2);
    twice.devices[1].0 = twice.devices[0].0;
    assert_eq!(kind(state(0, vec![twice]).encode()), ErrorKind::Duplicate(Field::Device));
    let zero = WelcomeState { group_secret_before: Some(SecretKey32::from_bytes([0; 32])), ..state(0, vec![]) };
    assert_eq!(kind(zero.encode()), oor(Field::GroupValue), "zero says that there is none");
    assert_eq!(format!("{:?}", state(2, vec![person(1, 1)])), "WelcomeState(3 reigns, 3 refs, 1 people)");
}

/// `S` travels as a hash alone, so there are its bytes and no decoder.
#[test]
fn the_state_that_is_hashed_is_golden() {
    let one = |first: u8, role, muted, keys| {
        let p = person(first, 0);
        DigestPerson { account: p.account, role, muted, manifest_version: 3, keys }
    };
    // two promotions beside each other named two keys for the admin's first device
    let twice = vec![(pat_id(0), [1; 32]), (pat_id(0), [2; 32]), (pat_id(1), [1; 32])];
    let s = StateDigest {
        group_id: pat(0xC1),
        owners: vec![pat(0xC2), pat(0xC3), pat(0xC2)],
        people: vec![one(1, Role::Owner, false, keys(1)), one(2, Role::Admin, false, twice), one(3, Role::Member, true, vec![])],
        who_may_write: Who::OwnerAndAdmins,
        who_may_add: Who::All,
        timer_s: 86_400,
        name: pat(0xC4),
        description: pat(0xC5),
        picture: Some(pat(0xC6)),
    };
    let v = golden("group_state_s", &s.encode().unwrap());
    assert_eq!(v.len(), 32 + 2 + 96 + 2 + 3 * 43 + 4 * 48 + 6 + 96);
    let without = StateDigest { picture: None, ..s.clone() };
    let v = golden("group_state_s_no_picture", &without.encode().unwrap());
    assert_eq!(v[v.len() - 32..], [0; 32]);

    assert_eq!(kind(StateDigest { owners: vec![], ..s.clone() }.encode()), oor(Field::GroupLen));
    let mut x = s.clone();
    x.people.swap(0, 1);
    assert_eq!(kind(x.encode()), ErrorKind::NotSorted(Field::GroupAccount));
    let with = |keys| StateDigest { people: vec![one(1, Role::Admin, false, keys)], ..s.clone() }.encode();
    assert_eq!(kind(with(vec![(pat_id(0), [2; 32]), (pat_id(0), [1; 32])])), ErrorKind::NotSorted(Field::Device), "the smaller first");
    assert_eq!(kind(with(vec![(pat_id(0), [2; 32]); 2])), ErrorKind::NotSorted(Field::Device), "one key once");
    assert_eq!(kind(with((0..3).map(|k| (pat_id(0), [k; 32])).collect())), ErrorKind::Duplicate(Field::Device), "three for one device");
    let many = |n: usize| with((0..n).map(|i| (pat_id(i / 2), [(i % 2) as u8; 32])).collect());
    assert!(many(16).is_ok());
    assert_eq!(kind(many(17)), oor(Field::DeviceCount));
    assert_eq!(format!("{s:?}"), "StateDigest(3 reigns, 3 people)");
}

/// 250 people of two devices are in one object. With eight each they aren't: the rest goes on in
/// objects of kind 7.
#[test]
fn a_large_groups_people_fit_one_object_or_go_on_in_another() {
    let all = |devices, from: u8, to: u8| (from..to).map(|i| person(i, devices)).collect::<Vec<_>>();
    let v = state(0, all(2, 0, 250)).encode().unwrap();
    assert_eq!(v.len(), 1 + 160 + 16 + 2 + 1 + 3 * 66 + 2 + 250 * 338);
    assert!(GroupObject { kind: object_kind::STATE, bytes: v }.encode().is_ok());
    assert_eq!(kind(state(0, all(8, 0, 250)).encode()), oor(Field::GroupLen));
    assert_eq!(kind(encode_people(&all(8, 0, 250))), oor(Field::GroupLen));
    let rest = encode_people(&all(8, 120, 250)).unwrap();
    assert_eq!(decode_people(&rest).unwrap().len(), 130);
    let v = golden("group_people", &encode_people(&all(2, 0, 2)).unwrap());
    assert_eq!(v.len(), 2 + 2 * 338);
    assert_eq!(encode_people(&decode_people(&v).unwrap()).unwrap()[..], v[..]);
    exact(&v, decode_people);
    assert_eq!(kind(decode_people(&with(&v, 2, 1))), ErrorKind::Duplicate(Field::GroupAccount));
    assert!(GroupObject { kind: object_kind::PEOPLE, bytes: v.into() }.encode().is_ok());
    // no memory for a number that the input doesn't back
    assert_eq!(kind(decode_people(&[0xFF, 0xFF])), ErrorKind::Truncated);
}

// ----------------------------------------------------------------------------------- operations

fn cuts(n: usize) -> Cutoffs {
    Cutoffs { salt: pat(0x80), list: (0..n as u64).map(|i| ((i * 3).to_be_bytes(), 1_000 + i)).collect() }
}

fn leave() -> OpBody {
    OpBody::Leave { cutoffs: Cutoffs::default() }
}

fn text(s: &str) -> GroupText {
    GroupText(s.into())
}

fn added(first: u8) -> Added {
    let mut account: [u8; 32] = pat(0x81);
    account[0] = first;
    Added { account, manifest_version: 5, manifest_hash: pat(0x82), join_key_hash: pat(0x83) }
}

fn keys(n: usize) -> DeviceKeys {
    (0..n).map(|i| (pat_id(i), pat(0x90 + i as u8))).collect()
}

fn devices(join: bool, n: usize, m: usize) -> Devices {
    let id = |i: usize| (1 + i as u128).to_be_bytes();
    Devices { with_join_key: join, manifest_hash: pat(0x84), manifest: located(0x85, 2), devices: (0..n).map(|i| (id(i), pat(0x90 + i as u8))).collect(), revoked: (0..m).map(|i| id(100 + i)).collect() }
}

fn bodies() -> Vec<(&'static str, OpBody, u8, usize)> {
    let create = |name: &str, d: &str, picture| OpBody::Create { nonce: pat(0x86), who_may_write: Who::All, who_may_add: Who::OwnerAndAdmins, timer_s: 86_400, name: text(name), description: text(d), picture };
    vec![
        ("create", create("Climbing on Sundays ", "", None), 1, 46),
        ("create_max", create(&"é".repeat(32), &"x".repeat(512), Some(located(0x87, 3))), 1, 22 + 65 + 514 + 1 + 216),
        ("add_one", OpBody::Add { people: vec![added(1)], by_link: None }, 2, 106),
        ("add_16", OpBody::Add { people: (0..16).map(added).collect(), by_link: None }, 2, 1666),
        ("add_link", OpBody::Add { people: vec![added(1)], by_link: Some(ByLink { link_id: pat(0x88), came_by: pat(0x89) }) }, 2, 118),
        ("remove", OpBody::Remove { account: pat(0x8A), keeps_coming: false, had_left: false, cutoffs: cuts(2) }, 3, 74),
        ("remove_flags", OpBody::Remove { account: pat(0x8A), keeps_coming: true, had_left: true, cutoffs: cuts(40) }, 3, 42 + 640),
        ("leave", OpBody::Leave { cutoffs: cuts(2) }, 4, 41),
        ("role_admin", OpBody::SetRole { account: pat(0x8A), to: NewRole::Admin { keys: keys(2) } }, 5, 130),
        ("role_member", OpBody::SetRole { account: pat(0x8A), to: NewRole::Member { keys: vec![], cutoffs: cuts(2) } }, 5, 33 + 1 + 41),
        ("role_member_keys", OpBody::SetRole { account: pat(0x8A), to: NewRole::Member { keys: keys(8), cutoffs: cuts(40) } }, 5, 33 + 385 + 649),
        ("mute", OpBody::Mute { account: pat(0x8A), until_ms: 1_764_000_000_000, cutoffs: cuts(2) }, 6, 81),
        ("unmute", OpBody::Unmute { account: pat(0x8A), cutoffs: cuts(0) }, 7, 41),
        ("policy_write", OpBody::SetPolicy { who_may_write: Some(Who::OwnerAndAdmins), who_may_add: None, cutoffs: cuts(3) }, 8, 13 + 48),
        ("policy_open", OpBody::SetPolicy { who_may_write: Some(Who::All), who_may_add: None, cutoffs: cuts(2) }, 8, 13 + 32),
        ("policy_add", OpBody::SetPolicy { who_may_write: None, who_may_add: Some(Who::All), cutoffs: Cutoffs::default() }, 8, 13),
        ("profile_all", OpBody::SetProfile { name: Some(text("New name")), description: Some(text("")), picture: Some(Some(located(0x8B, 0))) }, 9, 1 + 9 + 2 + 1 + 66),
        ("profile_no_picture", OpBody::SetProfile { name: None, description: None, picture: Some(None) }, 9, 2),
        ("timer_off", OpBody::SetTimer { timer_s: 0 }, 10, 4),
        ("transfer", OpBody::TransferOwner { to: pat(0x8A), good_until_ms: 1_764_000_000_000, keys: keys(2) }, 11, 137),
        ("accept", OpBody::Accept { offer: pat(0x8C) }, 12, 32),
        ("devices", OpBody::Devices(devices(false, 2, 0)), 13, 297),
        ("devices_join", OpBody::Devices(devices(true, 8, 32)), 13, 1 + 32 + 166 + 1 + 384 + 1 + 512),
        ("rotate", OpBody::RotateSecret { secret_hash: pat(0x8D), door_key_hash: None }, 14, 64),
        ("rotate_door", OpBody::RotateSecret { secret_hash: pat(0x8D), door_key_hash: Some(pat(0x8E)) }, 14, 64),
        ("link", OpBody::CreateLink { link_id: pat(0x88), approval: true, max_uses: 100, expiry_min: 29_400_000, joins_per_hour: 10 }, 15, 16),
        ("link_open", OpBody::CreateLink { link_id: pat(0x88), approval: false, max_uses: 0, expiry_min: 0, joins_per_hour: 1 }, 15, 16),
        ("link_revoke", OpBody::RevokeLink { link_id: pat(0x88) }, 16, 8),
        ("door_open", OpBody::OpenDoor { link_id: pat(0x88) }, 17, 8),
    ]
}

fn core(body: OpBody) -> OpCore {
    let create = matches!(body, OpBody::Create { .. });
    OpCore {
        group_id: if create { [0; 32] } else { pat(0xA0) },
        account: pat(0xA1),
        device: pat(0xA2),
        manifest_version: 3,
        at_ms: 1_764_000_000_123,
        parents: if create { vec![] } else { vec![[1; 32], [2; 32]] },
        body,
    }
}

fn signed(seed: u8) -> Signed {
    Signed { key: boxed(seed), signature: boxed(seed + 1) }
}

/// Each body alone in an operation without its key, golden; its length as the text works it out.
#[test]
fn operations_are_golden_and_come_back_as_they_went() {
    for (name, body, k, len) in bodies() {
        let c = core(body);
        assert_eq!(c.body.kind(), k, "{name}");
        let v = golden(&format!("group_op_{name}"), &c.encode().unwrap());
        let head = 102 + 32 * c.parents.len();
        assert_eq!(v.len(), head + len, "{name}");
        assert_eq!((v[head - 3], usize::from(v[head - 2]) << 8 | usize::from(v[head - 1])), (k, len), "{name}");
        assert_eq!(OpCore::decode(&v).unwrap().encode().unwrap(), v, "{name}");
        exact(&v, OpCore::decode);

        let join = matches!(&c.body, OpBody::Devices(d) if d.with_join_key);
        let op = Operation { core: c, signed: signed(0xB0), join: join.then(|| signed(0xB2)) };
        let whole = op.encode().unwrap();
        assert_eq!(whole.len(), v.len() + 5_357 * if join { 2 } else { 1 });
        assert_eq!(before_key(&whole), Some(&v[..]), "what is hashed");
        assert_eq!(Operation::decode(&whole).unwrap().encode().unwrap(), whole);
        exact(&whole, Operation::decode);
    }
    // 5 459 B without parents and body
    let c = core(leave());
    assert_eq!(Operation { core: c, signed: signed(0xB0), join: None }.encode().unwrap().len(), 5_459 + 64 + 9);
}

#[test]
fn a_whole_operation_is_golden() {
    let op = Operation { core: core(OpBody::Devices(devices(true, 2, 0))), signed: signed(0xB0), join: Some(signed(0xB2)) };
    let v = golden("group_op_whole", &op.encode().unwrap());
    // a first `Devices` with one parent has 11 145 B (layouts.py), and this one has two
    assert_eq!(v.len(), 11_145 + 32);
    // the join key's pair is there exactly with its flag
    let Operation { core, signed: s, .. } = op;
    assert_eq!(kind(Operation { core, signed: s, join: None }.encode()), oor(Field::Flags));
    let plain = Operation { core: self::core(leave()), signed: signed(0xB0), join: Some(signed(0xB2)) };
    assert_eq!(kind(plain.encode()), oor(Field::Flags));
}

fn refused(c: OpCore) -> ErrorKind {
    kind(c.encode())
}

/// What the header may say, by the encoder and by the decoder.
#[test]
fn an_operations_header_is_checked() {
    let v = core(leave()).encode().unwrap();
    assert_eq!(kind(OpCore::decode(&with(&v, 0, 1))), ErrorKind::UnknownSuite);
    assert_eq!(kind(OpCore::decode(&with(&v, 1, 2))), ErrorKind::UnknownFormat);
    let parents = |p: Vec<[u8; 32]>| OpCore { parents: p, ..core(leave()) };
    assert_eq!(refused(parents(vec![])), oor(Field::GroupParent), "only Create has none");
    assert_eq!(refused(parents((0..9).map(|i| [i; 32]).collect())), oor(Field::GroupParent));
    assert_eq!(refused(parents(vec![[2; 32], [1; 32]])), ErrorKind::NotSorted(Field::GroupParent));
    assert_eq!(refused(parents(vec![[2; 32], [2; 32]])), ErrorKind::Duplicate(Field::GroupParent));
    assert!(parents((0..8).map(|i| [i; 32]).collect()).encode().is_ok());
    assert_eq!(kind(OpCore::decode(&with(&v, 99, 3))), ErrorKind::NotSorted(Field::GroupParent));
    assert_eq!(kind(OpCore::decode(&with(&v, 98, 9))), oor(Field::GroupParent));
    // a group_id everywhere but in Create
    assert_eq!(refused(OpCore { group_id: [0; 32], ..core(leave()) }), oor(Field::GroupId));
    let create = || core(bodies().remove(0).1);
    assert_eq!(refused(OpCore { group_id: [1; 32], ..create() }), oor(Field::GroupId));
    assert_eq!(refused(OpCore { parents: vec![[1; 32]], ..create() }), oor(Field::GroupParent));
    // what isn't known
    let at = v.len() - 3 - 9;
    for k in [0u8, 18, 255] {
        let e = OpCore::decode(&with(&v, at, k)).unwrap_err();
        assert_eq!((e.kind, e.offset), (oor(Field::GroupOp), at), "kind {k}");
    }
    // a length that isn't the body's
    assert_eq!(kind(OpCore::decode(&with(&v, at + 2, 1))), ErrorKind::Truncated);
}

/// Nobody adds, removes, mutes or unmutes themself, or gives themself a role. To offer oneself the group
/// is how an offer is taken back.
#[test]
fn an_operation_about_its_author_is_refused() {
    let me = pat(0xA1);
    let mut people = vec![added(0), added(2), added(255)];
    people[1].account = me;
    people.sort_unstable_by_key(|p| p.account);
    for body in [
        OpBody::Add { people, by_link: None },
        OpBody::Remove { account: me, keeps_coming: false, had_left: false, cutoffs: cuts(0) },
        OpBody::Mute { account: me, until_ms: 0, cutoffs: cuts(0) },
        OpBody::SetRole { account: me, to: NewRole::Admin { keys: keys(1) } },
        OpBody::SetRole { account: me, to: NewRole::Member { keys: vec![], cutoffs: cuts(0) } },
        OpBody::Unmute { account: me, cutoffs: cuts(0) },
    ] {
        assert_eq!(refused(core(body)), oor(Field::GroupSelf));
    }
    assert!(core(OpBody::TransferOwner { to: me, good_until_ms: 0, keys: keys(1) }).encode().is_ok());
    // and the decoder: the author's id written over the target's
    let mut v = core(OpBody::Unmute { account: pat(0x8A), cutoffs: cuts(0) }).encode().unwrap();
    v[102 + 64..102 + 96].copy_from_slice(&pat::<32>(0xA1));
    assert_eq!(kind(OpCore::decode(&v)), oor(Field::GroupSelf));
}

#[test]
fn bodies_refuse_what_the_text_does_not_allow() {
    let create = |name: String, d: String, timer_s| core(OpBody::Create { nonce: [1; 16], who_may_write: Who::All, who_may_add: Who::All, timer_s, name: GroupText(name), description: GroupText(d), picture: None });
    assert_eq!(refused(create(String::new(), String::new(), 0)), oor(Field::Name));
    assert_eq!(refused(create("x".repeat(65), String::new(), 0)), oor(Field::Name));
    assert_eq!(refused(create("x".into(), "x".repeat(513), 0)), oor(Field::Name));
    for t in [1, 3_599, 2_419_201, u32::MAX] {
        assert_eq!(refused(create("x".into(), String::new(), t)), oor(Field::Expiry));
        assert_eq!(refused(core(OpBody::SetTimer { timer_s: t })), oor(Field::Expiry));
    }
    let v = create("x".into(), String::new(), 0).encode().unwrap();
    let b = 102;
    assert_eq!(kind(OpCore::decode(&with(&v, b + 16, 0))), oor(Field::GroupValue), "who may write");
    assert_eq!(kind(OpCore::decode(&with(&v, b + 17, 3))), oor(Field::GroupValue), "who may add");
    assert_eq!(kind(OpCore::decode(&with(&v, b + 21, 1))), oor(Field::Expiry));
    assert_eq!(kind(OpCore::decode(&with(&v, b + 23, 0xFF))), oor(Field::Name), "no UTF-8");
    assert_eq!(kind(OpCore::decode(&with(&v, v.len() - 1, 2))), oor(Field::GroupValue), "has_picture");

    let add = |people: Vec<Added>, link: bool| core(OpBody::Add { people, by_link: link.then_some(ByLink { link_id: [1; 8], came_by: [2; 4] }) });
    assert_eq!(refused(add(vec![], false)), oor(Field::GroupAccount));
    assert_eq!(refused(add((0..17).map(added).collect(), false)), oor(Field::GroupAccount));
    assert_eq!(refused(add(vec![added(1), added(2)], true)), oor(Field::GroupAccount), "by a link one at a time");
    assert_eq!(refused(add(vec![added(2), added(1)], false)), ErrorKind::NotSorted(Field::GroupAccount));
    assert_eq!(refused(add(vec![added(2), added(2)], false)), ErrorKind::Duplicate(Field::GroupAccount));

    let cut = |list: Vec<([u8; 8], u64)>| core(OpBody::Unmute { account: [9; 32], cutoffs: Cutoffs { salt: [1; 8], list } });
    assert_eq!(refused(cut(vec![([2; 8], 1), ([1; 8], 1)])), ErrorKind::NotSorted(Field::GroupCut));
    assert_eq!(refused(cut(vec![([2; 8], 1), ([2; 8], 5)])), ErrorKind::Duplicate(Field::GroupCut), "one device, two counters");
    assert_eq!(refused(core(OpBody::Unmute { account: [9; 32], cutoffs: cuts(41) })), oor(Field::GroupCut));

    let v = core(OpBody::Remove { account: [9; 32], keeps_coming: false, had_left: false, cutoffs: cuts(0) }).encode().unwrap();
    assert_eq!(kind(OpCore::decode(&with(&v, 102 + 64 + 32, 4))), ErrorKind::ReservedNonZero);

    assert_eq!(refused(core(OpBody::SetPolicy { who_may_write: None, who_may_add: None, cutoffs: Cutoffs::default() })), oor(Field::GroupValue));
    // cut-offs come only with who may write
    for c in [cuts(0), Cutoffs { salt: [0; 8], list: cuts(1).list }] {
        assert_eq!(refused(core(OpBody::SetPolicy { who_may_write: None, who_may_add: Some(Who::All), cutoffs: c })), oor(Field::GroupCut));
    }
    let mut v = core(OpBody::SetPolicy { who_may_write: Some(Who::OwnerAndAdmins), who_may_add: Some(Who::All), cutoffs: cuts(2) }).encode().unwrap();
    v[102 + 64..102 + 66].copy_from_slice(&[2, 0]);
    assert_eq!(kind(OpCore::decode(&v)), oor(Field::GroupCut));
    let v = core(OpBody::SetPolicy { who_may_write: Some(Who::All), who_may_add: None, cutoffs: Cutoffs::default() }).encode().unwrap();
    let b = 102 + 64;
    assert_eq!(kind(OpCore::decode(&with(&v, b, 0))), oor(Field::GroupValue));
    assert_eq!(kind(OpCore::decode(&with(&v, b, 5))), ErrorKind::ReservedNonZero);
    assert_eq!(kind(OpCore::decode(&with(&v, b + 1, 0))), oor(Field::GroupValue), "named and 0");
    assert_eq!(kind(OpCore::decode(&with(&v, b + 2, 1))), oor(Field::GroupValue), "not named and not 0");

    assert_eq!(refused(core(OpBody::SetProfile { name: None, description: None, picture: None })), oor(Field::GroupValue));
    let v = core(OpBody::SetProfile { name: None, description: None, picture: Some(None) }).encode().unwrap();
    assert_eq!(kind(OpCore::decode(&with(&v, b, 0x0C))), ErrorKind::ReservedNonZero);
    assert_eq!(refused(core(OpBody::RotateSecret { secret_hash: [1; 32], door_key_hash: Some([0; 32]) })), oor(Field::GroupValue), "zero is: the door key stays");
}

#[test]
fn a_devices_list_is_checked_as_a_manifests() {
    let with_ids = |d: &[u8], r: &[u8]| {
        let mut x = devices(false, 0, 0);
        x.devices = d.iter().map(|b| ([*b; 16], [7; 32])).collect();
        x.revoked = r.iter().map(|b| [*b; 16]).collect();
        core(OpBody::Devices(x))
    };
    assert!(with_ids(&[1, 2], &[3, 4]).encode().is_ok());
    assert_eq!(refused(with_ids(&[], &[])), oor(Field::DeviceCount));
    assert_eq!(refused(with_ids(&[1, 2, 3, 4, 5, 6, 7, 8, 9], &[])), oor(Field::DeviceCount));
    assert_eq!(refused(with_ids(&[2, 1], &[])), ErrorKind::NotSorted(Field::Device));
    assert_eq!(refused(with_ids(&[2, 2], &[])), ErrorKind::Duplicate(Field::Device));
    assert_eq!(refused(with_ids(&[0, 2], &[])), oor(Field::Device));
    assert_eq!(refused(with_ids(&[1], &[4, 3])), ErrorKind::NotSorted(Field::Revoked));
    assert_eq!(refused(with_ids(&[1], &[0])), oor(Field::Revoked));
    assert_eq!(refused(with_ids(&[1, 2], &[2])), ErrorKind::Duplicate(Field::Revoked), "there and gone");
    assert_eq!(refused(core(OpBody::Devices(devices(false, 1, 33)))), oor(Field::RevokedCount));
    let v = core(OpBody::Devices(devices(false, 1, 0))).encode().unwrap();
    assert_eq!(kind(OpCore::decode(&with(&v, 102 + 64, 2))), ErrorKind::ReservedNonZero);
    // its header names the manifest's version, which is never 0
    let e = OpCore::decode(&with(&v, 89, 0)).unwrap_err();
    assert_eq!((e.kind, e.offset), (oor(Field::Version), 82));
    assert_eq!(refused(OpCore { manifest_version: 0, ..core(OpBody::Devices(devices(false, 1, 0))) }), oor(Field::Version));
    assert!(OpCore { manifest_version: 0, ..core(leave()) }.encode().is_ok());
}

#[test]
fn a_link_says_who_lets_in_and_how_many_an_hour() {
    let link = |joins_per_hour| core(OpBody::CreateLink { link_id: pat(0x88), approval: true, max_uses: 1, expiry_min: 1, joins_per_hour });
    let v = link(1).encode().unwrap();
    let b = 102 + 64;
    for approval in [0, 3] {
        assert_eq!(kind(OpCore::decode(&with(&v, b + 8, approval))), oor(Field::GroupValue));
    }
    assert_eq!(refused(link(0)), oor(Field::GroupValue));
    let e = OpCore::decode(&with(&v, b + 15, 0)).unwrap_err();
    assert_eq!((e.kind, e.offset), (oor(Field::GroupValue), b + 15));
}

/// Power goes to keys that are named: one at least, in order, none twice.
#[test]
fn lists_of_keys_are_checked() {
    let admin = |keys| core(OpBody::SetRole { account: pat(0x8A), to: NewRole::Admin { keys } });
    let member = |keys| core(OpBody::SetRole { account: pat(0x8A), to: NewRole::Member { keys, cutoffs: cuts(0) } });
    let offer = |keys| core(OpBody::TransferOwner { to: pat(0x8A), good_until_ms: 0, keys });
    assert_eq!(refused(admin(vec![])), oor(Field::DeviceCount));
    assert_eq!(refused(offer(vec![])), oor(Field::DeviceCount));
    assert!(member(vec![]).encode().is_ok());
    let (one, two) = (([1; 16], [1; 32]), ([2; 16], [2; 32]));
    for f in [&admin as &dyn Fn(DeviceKeys) -> OpCore, &member, &offer] {
        assert_eq!(refused(f((0..9).map(|i| ([i; 16], [i; 32])).collect())), oor(Field::DeviceCount));
        assert_eq!(refused(f(vec![two, one])), ErrorKind::NotSorted(Field::Device));
        assert_eq!(refused(f(vec![one, (one.0, two.1)])), ErrorKind::Duplicate(Field::Device), "two keys for one device");
    }
    // and by the decoder
    let v = admin(keys(1)).encode().unwrap();
    let b = 102 + 64;
    for role in [0, 3] {
        assert_eq!(kind(OpCore::decode(&with(&v, b + 32, role))), oor(Field::GroupValue));
    }
    let mut none = v[..b + 34].to_vec();
    none[b + 33] = 0;
    none[b - 2..b].copy_from_slice(&34u16.to_be_bytes());
    assert_eq!(kind(OpCore::decode(&none)), oor(Field::DeviceCount));
    assert_eq!(kind(OpCore::decode(&with(&v, b + 32, 1))), ErrorKind::Truncated, "a member's has cut-offs, too");
}

/// The largest there is: 250 members with 8 devices each, read-only from now on.
#[test]
fn the_largest_operation_fits_and_a_larger_one_is_refused() {
    let policy = |n| {
        let mut c = core(OpBody::SetPolicy { who_may_write: Some(Who::OwnerAndAdmins), who_may_add: None, cutoffs: cuts(n) });
        c.parents = (0..8).map(|i| [i; 32]).collect();
        Operation { core: c, signed: signed(0xB0), join: None }
    };
    let v = policy(2_000).encode().unwrap();
    assert_eq!(v.len(), 37_728);
    assert_eq!(Operation::decode(&v).unwrap().encode().unwrap(), v);
    assert_eq!(kind(policy(2_001).encode()), oor(Field::GroupCut));
    assert_eq!(kind(Operation::decode(&vec![0; GROUP_OP_MAX + 1])), oor(Field::GroupLen));
    // no memory for a number that the input doesn't back
    let mut short = policy(0).core.encode().unwrap();
    let n = short.len();
    short[n - 2..].copy_from_slice(&2_000u16.to_be_bytes());
    assert_eq!(kind(OpCore::decode(&short)), ErrorKind::Truncated);
}

#[test]
fn a_cut_off_has_zero_for_whoever_it_does_not_name() {
    let c = cuts(3);
    assert_eq!(c.get(&3u64.to_be_bytes()), 1_001);
    assert_eq!(c.get(&4u64.to_be_bytes()), 0);
}

#[test]
fn a_log_without_keys_and_its_proofs_are_golden() {
    let log: Vec<LogEntry> = bodies()
        .into_iter()
        .filter(|b| matches!(b.0, "create" | "add_one" | "devices_join" | "leave"))
        .map(|(_, b, k, _)| LogEntry { op_key_hash: pat(0xC8), join_key_hash: (k == 13).then(|| pat(0xC9)), core: core(b) })
        .collect();
    let v = golden("group_log", &encode_log(&log).unwrap());
    let back = decode_log(&v).unwrap();
    assert_eq!(back.len(), 4);
    assert_eq!(back.iter().filter(|e| e.join_key_hash == Some(pat(0xC9))).count(), 1);
    assert_eq!(encode_log(&back).unwrap(), v);
    // cut anywhere but between two operations it's refused
    let mut ends = vec![0];
    let mut at = 0;
    while at < v.len() {
        at += 2 + (usize::from(v[at]) << 8 | usize::from(v[at + 1]));
        ends.push(at);
    }
    assert_eq!(ends.last(), Some(&v.len()));
    for n in 0..v.len() {
        assert_eq!(decode_log(&v[..n]).is_ok(), n != 0 && ends.contains(&n), "{n} bytes");
    }
    // a usual operation, an `Add` of one with one parent, has some 270 B here
    let mut one = core(OpBody::Add { people: vec![added(1)], by_link: None });
    one.parents.pop();
    assert_eq!(encode_log(&[LogEntry { op_key_hash: [0; 32], join_key_hash: None, core: one }]).unwrap().len(), 274);
    // the join key's hash is there exactly with the flag
    assert!(encode_log(&[LogEntry { op_key_hash: [0; 32], join_key_hash: Some([1; 32]), core: core(leave()) }]).is_err());
    assert!(encode_log(&[LogEntry { op_key_hash: [0; 32], join_key_hash: None, core: core(OpBody::Devices(devices(true, 1, 0))) }]).is_err());
    assert!(encode_log(&[]).is_err() && decode_log(&[]).is_err());

    let proofs = [OpProof { op_hash: pat(0xC0), signed: signed(0xC1), join: None }, OpProof { op_hash: pat(0xC3), signed: signed(0xC4), join: Some(signed(0xC6)) }];
    let v = golden("group_proofs", &encode_proofs(&proofs).unwrap());
    assert_eq!(v.len(), 1 + 2 * 33 + 3 * 5_357);
    assert!(decode_proofs(&v).unwrap() == proofs);
    exact(&v, decode_proofs);
    assert_eq!(kind(decode_proofs(&with(&v, 33, 2))), oor(Field::GroupValue));
    assert!(encode_proofs(&[]).is_err() && decode_proofs(&[0]).is_err());
    // as many as fit an object, and no more
    let many = |n| encode_proofs(&vec![OpProof { op_hash: [0; 32], signed: signed(0), join: None }; n]).is_ok();
    assert!(many(18) && !many(19));
}

// ---------------------------------------------------------------------------- own devices' records

#[test]
fn sync_ops_are_golden_and_strict() {
    let secret = GroupSecret { group_secret: sk(0xD1), door_key: sk(0xD2), op_hash: pat(0xD3) };
    for (name, s, k, len) in [
        ("group_sync_joined", GroupSync::Joined(Welcome { group_id: pat(0xD0), at: located(0xD4, 2) }), 40, 198),
        ("group_sync_gone", GroupSync::Gone { group_id: pat(0xD0), why: GoneWhy::Removed }, 41, 33),
        ("group_sync_op_key", GroupSync::OpKey { group_id: pat(0xD0), op_key_hash: pat(0xD5) }, 42, 64),
        ("group_sync_secret", GroupSync::SecretHeld { group_id: pat(0xD0), secret }, 43, 128),
        ("group_sync_offer_back", GroupSync::OfferBack { group_id: pat(0xD0), offer: pat(0xD6), withdrawal: oref(0xD7) }, 44, 129),
        ("group_sync_read", GroupSync::Read { group_id: pat(0xD0), message_id: pat(0xD8) }, 45, 40),
        ("group_sync_setting", GroupSync::Setting { group_id: pat(0xD0), silent_until_ms: 5 }, 46, 41),
    ] {
        let v = golden(name, &s.encode().unwrap());
        assert_eq!((s.kind(), v.len()), (k, len), "{name}");
        assert_eq!(GroupSync::decode(k, &v).unwrap().encode().unwrap()[..], v[..], "{name}");
        exact(&v, |b| GroupSync::decode(k, b));
        if k == 41 {
            assert!(GroupSync::decode(k, &with(&v, 32, 0)).is_err() && GroupSync::decode(k, &with(&v, 32, 4)).is_err());
        }
        if k == 46 {
            assert_eq!(kind(GroupSync::decode(k, &with(&v, 40, 1))), ErrorKind::ReservedNonZero, "no flag has a name yet");
        }
    }
    for k in [0, 22, 39, 47] {
        assert_eq!(kind(GroupSync::decode(k, &[])), oor(Field::SyncKind));
    }
}

#[test]
fn state_records_are_golden_and_strict() {
    let row = |before: bool| {
        GroupState::Group(GroupRow {
            group_id: pat(0xE0),
            secret: sk(0xE1),
            secret_before: before.then(|| sk(0xE2)),
            door_key: sk(0xE3),
            door_key_before: before.then(|| sk(0xE4)),
            next_seq: 77,
            joined_ms: 1_764_000_000_123,
        })
    };
    let chain = SenderKey { generation: 1, n: 0, chain_key: sk(0xE5), hint_key: sk(0xE6), sign_pub: pat(0xE7), next_seq: 1 };
    let op = Operation { core: core(leave()), signed: signed(0xB0), join: None };
    for (name, s, k, len) in [
        ("group_rec_group", row(true), 32, 177),
        ("group_rec_group_new", row(false), 32, 177),
        ("group_rec_op", GroupState::Op(Box::new(op)), 33, 5_532),
        ("group_rec_reign", GroupState::Reign { group_id: pat(0xE0), number: 2, accept: pat(0xE8) }, 34, 66),
        ("group_rec_chain", GroupState::Chain { group_id: pat(0xE0), account: pat(0xE9), device: pat(0xEA), chain }, 35, 192),
        ("group_rec_cutoff", GroupState::Cutoff { group_id: pat(0xE0), account: pat(0xE9), device: pat(0xEA), seq: 9 }, 36, 88),
        ("group_rec_mailbox", GroupState::Mailbox { owner: pat(0xE9), key: MailboxGroupKey { slot: 1, i: 1, keys: Some((sk(0xEB), sk(0xEC))) } }, 37, 99),
        ("group_rec_said", GroupState::Said { group_id: pat(0xE0), account: pat(0xE9), device: pat(0xEA), op_key_hash: pat(0xED) }, 38, 112),
    ] {
        let v = golden(name, &s.encode().unwrap());
        assert_eq!((s.kind(), v.len()), (k, len), "{name}");
        assert_eq!(GroupState::decode(k, &v).unwrap().encode().unwrap()[..], v[..], "{name}");
        exact(&v, |b| GroupState::decode(k, b));
        if k == 32 {
            assert_eq!(kind(GroupState::decode(k, &with(&v, 176, 1))), ErrorKind::ReservedNonZero);
        }
    }
    // a mailbox key that is dropped isn't one that an own device needs
    let drop = GroupState::Mailbox { owner: pat(0xE9), key: MailboxGroupKey { slot: 1, i: 1, keys: None } };
    assert_eq!(kind(drop.encode()), oor(Field::Kind));
    assert_eq!(kind(GroupState::decode(37, &[&[1u8; 32][..], &[1, 1, 2], &[0; 64]].concat())), oor(Field::Kind));
    let zero = GroupState::Group(GroupRow { group_id: [1; 32], secret: sk(1), secret_before: Some(SecretKey32::from_bytes([0; 32])), door_key: sk(1), door_key_before: None, next_seq: 1, joined_ms: 1 });
    assert_eq!(kind(zero.encode()), oor(Field::GroupValue), "zero says that there is none");
    for k in [0, 23, 31, 39, 255] {
        assert_eq!(kind(GroupState::decode(k, &[])), oor(Field::DevlinkRecordKind));
    }
}

#[test]
fn the_kept_envelope_and_the_backup_are_golden() {
    let h = GroupHistoryEnvelope { group_id: pat(0xF0), received_ms: 6, envelope: GroupEnvelope { arc: Arc { from: 5, to: 5 }, hint: pat(0xF1), sealed: boxed(0xF2) } };
    let v = golden("group_history_envelope", &h.encode().unwrap());
    assert_eq!(v.len(), 440);
    assert_eq!(GroupHistoryEnvelope::decode(&v).unwrap(), h);
    exact(&v, GroupHistoryEnvelope::decode);
    assert_eq!(GroupHistoryEnvelope::decode(&with(&v, 40, 0x11)).unwrap_err().offset, 40);

    let b = GroupBackup { group_id: pat(0xF3), secret: sk(0xF4), door_key: sk(0xF5), name: b"Climbing"[..].into(), joined_ms: 7 };
    let v = golden("group_backup", &b.encode().unwrap());
    assert_eq!(v.len(), 170);
    assert_eq!(GroupBackup::decode(&v).unwrap().encode().unwrap()[..], v[..]);
    exact(&v, GroupBackup::decode);
    assert_eq!(kind(GroupBackup::decode(&with(&v, 160, 1))), ErrorKind::PaddingNonZero);
    assert_eq!(kind(GroupBackup::decode(&with(&v, 169, 1))), ErrorKind::ReservedNonZero);
}

/// A log may hold what `Debug` prints: no key, no id, no name.
#[test]
fn debug_prints_nothing_of_a_group() {
    let named = [
        format!("{:?}", GroupDm { orig_device: Some([0xAB; 16]), group_ref: [0xAB; 8], part: part(1, 0, 1, 5) }),
        format!("{:?}", GroupEnvelope { arc: Arc::default(), hint: [0xAB; 8], sealed: Box::new([0xAB; 387]) }),
        format!("{:?}", controls().into_iter().map(|c| c.1).collect::<Vec<_>>()),
        format!("{:?}", GroupSync::OpKey { group_id: [0xAB; 32], op_key_hash: [0xAB; 32] }),
        format!("{:?}", GroupState::Said { group_id: [0xAB; 32], account: [0xAB; 32], device: [0xAB; 16], op_key_hash: [0xAB; 32] }),
        format!("{:?}", text("Climbing")),
        format!("{:?}", core(OpBody::Remove { account: [0xAB; 32], keeps_coming: false, had_left: false, cutoffs: Cutoffs { salt: [0xAB; 8], list: vec![([0xAB; 8], 1)] } })),
        format!("{:?}", DoorNoticePlain { account_id: [0xAB; 32], manifest_version: 1, at: located(1, 1) }),
    ];
    for d in named {
        assert!(!d.contains("171") && !d.contains("ab, ab") && !d.contains("Climbing"), "{d}");
    }
}
