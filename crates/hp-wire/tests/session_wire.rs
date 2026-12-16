//! M1b wire types (docs/spec/M1b-session.md §3.3, §5.7, §6, §7.1, §9): golden vectors, round
//! trips, rejections.

mod common;

use common::*;
use hp_wire::consts::*;
use hp_wire::session::*;
use hp_wire::{ErrorKind, SecretKey32};

fn setup(mode: SetupMode) -> SetupMessage {
    SetupMessage { mode, prekey_id: 7, ek_a: pat(1), ct_s: boxed(2), ct_d: boxed(3), e: (0..mode.e_len()).map(|i| (i * 7 + 4) as u8).collect(), f: boxed(5) }
}
fn ratchet() -> Envelope {
    Envelope::Ratchet(RatchetEnvelope { hint: pat(6), c_h: pat(7), c_b: boxed(8) })
}
fn chunk() -> Envelope {
    Envelope::Chunk(ContentChunk { content_id: pat(9), index: 2, count: 5, sealed: boxed(10) })
}
fn fragment() -> Envelope {
    Envelope::Fragment(Fragment { obj: 1, object_id: pat(11), index: 3, count: 7, total_len: 2751, data: boxed(12) })
}
fn header() -> RatchetHeader {
    RatchetHeader { ec_dh: pat(13), ec_pn: 4, ec_n: 9, pq_epoch: 3, pq_type: pq_type::EK, pq_pn: 2, pq_n: 11, start: 40, n: 9 }
}
fn content() -> ContentObject {
    ContentObject { ctype: ctype::REPLY, sent_ms: 1_764_000_000_123, parents: vec![pat(14), pat(15)], payload: [&pat::<8>(16)[..], &[5], b"hello", "réponse ✓".as_bytes()].concat() }
}

#[test]
fn setup_message_vectors_and_round_trip() {
    // suite 0x02 (M4c, S7 §9.3): XWH ct_s
    for (mode, name, len) in [(SetupMode::Contact, "setup_contact", SETUP_CONTACT_LEN), (SetupMode::Invite, "setup_invite", SETUP_INVITE_LEN)] {
        let s = setup(mode);
        let b = s.encode().unwrap();
        assert_eq!(b.len(), len);
        assert_eq!(b.len(), mode.total_len());
        assert_eq!(b[..2], [0x02, 0x01]);
        // the retired suite 0x01 is rejected (M4c D4)
        let mut old = b.clone();
        old[0] = 0x01;
        assert_eq!(SetupMessage::decode(&old).unwrap_err().kind, ErrorKind::UnknownSuite);
        golden(name, &b);
        assert_eq!(SetupMessage::decode(&b).unwrap(), s);
        // trailing byte, truncation, unknown version, unknown mode
        let mut t = b.clone();
        t.push(0);
        assert!(SetupMessage::decode(&t).is_err());
        assert!(SetupMessage::decode(&b[..b.len() - 1]).is_err());
        let mut v = b.clone();
        v[0] ^= 0xFF;
        assert!(SetupMessage::decode(&v).is_err());
        let mut m = b.clone();
        m[1] = 0x03;
        assert!(SetupMessage::decode(&m).is_err());
    }
    let mut z = setup(SetupMode::Contact);
    z.prekey_id = 0;
    assert!(z.encode().is_err());
}

#[test]
fn envelope_vectors_and_round_trip() {
    for (e, name) in [(ratchet(), "envelope_ratchet"), (chunk(), "envelope_chunk"), (fragment(), "envelope_fragment")] {
        let b = e.encode().unwrap();
        assert_eq!(b.len(), ENVELOPE_LEN);
        golden(name, &b);
        assert_eq!(Envelope::decode(&b).unwrap(), e);
        assert_eq!(Envelope::decode(&b[..407]).unwrap_err().kind, ErrorKind::WrongFrameSize);
        let mut v = b;
        v[0] = 0x02;
        assert_eq!(Envelope::decode(&v).unwrap_err().kind, ErrorKind::UnknownVersion);
        let mut t = b;
        t[1] = 0x09;
        assert!(Envelope::decode(&t).is_err());
    }
    if let Envelope::Ratchet(r) = ratchet() {
        assert_eq!(&r.header_nonce()[..], &r.c_b[310..322]);
        assert_eq!(r.prefix()[..2], [0x01, 0x01]);
    }
    // chunk index ≥ count, fragment index ≥ count are rejected
    let mut c = chunk().encode().unwrap();
    c[18..20].copy_from_slice(&5u16.to_be_bytes());
    assert!(Envelope::decode(&c).is_err());
    let mut f = fragment().encode().unwrap();
    f[11] = 7;
    assert!(Envelope::decode(&f).is_err());
}

#[test]
fn ratchet_header_vector_and_rejections() {
    let h = header();
    let b = h.encode().unwrap();
    assert_eq!(b.len(), RATCHET_HEADER_LEN);
    golden("ratchet_header", &b);
    assert_eq!(RatchetHeader::decode(&b).unwrap(), h);
    let mut e0 = h.clone();
    e0.pq_epoch = 0;
    assert!(e0.encode().is_err());
    let mut ty = h.clone();
    ty.pq_type = 7;
    assert!(ty.encode().is_err());
    let mut many = h.clone();
    many.n = 10;
    assert!(many.encode().is_err());
    let mut none = h.clone();
    none.pq_type = pq_type::NONE;
    assert!(none.encode().is_err(), "pieces without data type");
    none.n = 0;
    none.start = 0;
    assert!(none.encode().is_ok());
    assert!(RatchetHeader::decode(&b[..59]).is_err());
}

#[test]
fn body_vector_and_rejections() {
    let pieces: Vec<[u8; PQ_PIECE_LEN]> = (0..3).map(|i| pat(20 + i)).collect();
    let dm = b"device message".to_vec();
    let b = encode_body(&pieces, &dm).unwrap();
    golden("ratchet_body", &b);
    let (p2, d2) = decode_body(&b, 3).unwrap();
    assert_eq!((p2, d2), (pieces.clone(), dm.clone()));
    // non-zero padding, oversized dm
    let mut pad = b;
    pad[RATCHET_BODY_LEN - 1] = 1;
    assert!(decode_body(&pad, 3).is_err());
    assert!(encode_body(&pieces, &vec![0u8; RATCHET_BODY_LEN]).is_err());
    assert!(decode_body(&b, 10).is_err());
}

#[test]
fn device_message_vectors() {
    let cases: Vec<(&str, DeviceMessage)> = vec![
        ("dm_inline", DeviceMessage { conv_peer: None, orig_device: None, body: DmBody::Inline(zeroize::Zeroizing::new(content().encode().unwrap())) }),
        ("dm_pointer", DeviceMessage { conv_peer: Some(pat(30)), orig_device: Some(pat(31)), body: DmBody::Pointer { ck: SecretKey32::from_bytes(pat(32)), content_hash: pat(33), content_len: 1000, count: 3 } }),
        ("dm_ack", DeviceMessage { conv_peer: None, orig_device: None, body: DmBody::Ack }),
        ("dm_setup_empty", DeviceMessage { conv_peer: None, orig_device: None, body: DmBody::Setup(None) }),
        ("dm_setup_content", DeviceMessage { conv_peer: None, orig_device: None, body: DmBody::Setup(Some(content().encode().unwrap())) }),
    ];
    for (name, m) in cases {
        let b = m.encode().unwrap();
        golden(name, &b);
        let back = DeviceMessage::decode(&b).unwrap();
        assert_eq!(back.encode().unwrap(), b, "{name}");
        let mut t = b.clone();
        t.push(0);
        assert!(DeviceMessage::decode(&t).is_err(), "{name} trailing");
    }
    // the pointer device message is 72 B (C1 table)
    let p = DeviceMessage { conv_peer: None, orig_device: None, body: DmBody::Pointer { ck: SecretKey32::from_bytes(pat(32)), content_hash: pat(33), content_len: 1000, count: 3 } };
    assert_eq!(p.encode().unwrap().len(), 72);
}

#[test]
fn content_object_vector_and_parse() {
    let c = content();
    let b = c.encode().unwrap();
    golden("content_reply", &b);
    assert_eq!(ContentObject::decode(&b).unwrap(), c);
    assert!(matches!(Content::parse(&c).unwrap(), Content::Reply { .. }));
    let mut dup = c.clone();
    dup.parents = vec![pat(14), pat(14)];
    assert!(dup.encode().is_err() || ContentObject::decode(&dup.encode().unwrap()).is_err(), "duplicate parents");
    let mut five = c.clone();
    five.parents = (0..5).map(|i| pat(40 + i)).collect();
    assert!(five.encode().is_err());
    let empty_text = ContentObject { ctype: ctype::TEXT, sent_ms: 1, parents: vec![], payload: vec![] };
    assert!(Content::parse(&empty_text).is_err());
    let bad_utf8 = ContentObject { ctype: ctype::TEXT, sent_ms: 1, parents: vec![], payload: vec![0xFF, 0xFE] };
    assert!(Content::parse(&bad_utf8).is_err());
}

/// M4 §15.15: a link binding is a kind (0 offer, 1 answer) and 16 bytes.
#[test]
fn link_binding_round_trip_and_length() {
    for kind in [0u8, 1] {
        let c = ContentObject { ctype: ctype::LINK_BINDING, sent_ms: 1_764_000_000_123, parents: vec![pat(14)], payload: [&[kind][..], &pat::<16>(30)[..]].concat() };
        let b = c.encode().unwrap();
        golden(if kind == 0 { "content_link_offer" } else { "content_link_answer" }, &b);
        assert_eq!(b.len(), 13 + 8 + 17);
        assert_eq!(ContentObject::decode(&b).unwrap(), c);
        assert_eq!(Content::parse(&c).unwrap(), Content::LinkBinding { answer: kind == 1, value: pat(30) });
    }
    for p in [vec![], vec![0; 16], vec![0; 18], [&[2u8][..], &[7; 16][..]].concat()] {
        let bad = ContentObject { ctype: ctype::LINK_BINDING, sent_ms: 1, parents: vec![], payload: p.clone() };
        assert!(Content::parse(&bad).is_err(), "{p:?}");
    }
}
