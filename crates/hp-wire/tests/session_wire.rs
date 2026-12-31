//! M1b wire types (docs/spec/M1b-session.md §3.3, §5.7, §6, §7.1, §9): golden vectors, round
//! trips, rejections.

mod common;

use common::*;
use hp_wire::consts::*;
use hp_wire::session::*;
use hp_wire::{ErrorKind, Field, SecretKey32};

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
    Envelope::Fragment(Fragment { obj: ETYPE_SETUP, object_id: pat(11), part: FragmentPart::Next { index: 3, data: boxed(12) } })
}
/// The first of 19, as a setup with a contact has.
fn first() -> Envelope {
    let list = (0..18).map(|i| pat(40 + i)).collect();
    Envelope::Fragment(Fragment { obj: ETYPE_SETUP, object_id: pat(11), part: FragmentPart::First { total_len: SETUP_CONTACT_LEN as u16, list, data: pat::<171>(60).to_vec() } })
}
/// An object of 300 B, whole in its first fragment.
fn single() -> Envelope {
    let data = [&pat::<300>(61)[..], &[0; 87]].concat();
    Envelope::Fragment(Fragment { obj: ETYPE_INVITE_BUNDLE, object_id: pat(11), part: FragmentPart::First { total_len: 300, list: vec![], data } })
}
fn header() -> RatchetHeader {
    RatchetHeader { ec_dh: pat(13), ec_pn: 4, ec_n: 9, pq_epoch: 3, pq_type: pq_type::EK, pq_pn: 2, pq_n: 11, start: 40, n: 9 }
}
fn content() -> ContentObject {
    ContentObject { ctype: ctype::REPLY, sent_ms: 1_764_000_000_123, parents: vec![pat(14), pat(15)], payload: [&pat::<8>(16)[..], "réponse ✓".as_bytes()].concat() }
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
    let all = [(ratchet(), "envelope_ratchet", 0x11), (chunk(), "envelope_chunk", 0x12), (first(), "envelope_fragment_first", 0x13), (fragment(), "envelope_fragment", 0x13), (single(), "envelope_fragment_single", 0x15)];
    for (e, name, ty) in all {
        let b = e.encode().unwrap();
        assert_eq!((b.len(), b[0]), (ENVELOPE_LEN, ty));
        golden(name, &b);
        assert_eq!(Envelope::decode(&b).unwrap(), e);
        for l in [ENVELOPE_LEN - 1, 408] {
            let v: Vec<u8> = b.iter().copied().chain([0; 8]).take(l).collect();
            assert_eq!(Envelope::decode(&v).unwrap_err().kind, ErrorKind::WrongFrameSize);
        }
        // nothing of an older layout is read as a new one, nor any other type
        for t in [0x00, 0x01, 0x02, 0x03, 0x10, 0x17, 0xFF] {
            let mut v = b;
            v[0] = t;
            assert_eq!(Envelope::decode(&v).unwrap_err().kind, ErrorKind::UnknownType);
        }
    }
    if let Envelope::Ratchet(r) = ratchet() {
        assert_eq!(&r.header_nonce()[..], &r.c_b[303..315]);
        assert_eq!((r.prefix()[0], &r.prefix()[1..]), (0x11, &r.hint[..]));
    }
    // chunk index ≥ count
    let mut c = chunk().encode().unwrap();
    c[17..19].copy_from_slice(&5u16.to_be_bytes());
    assert!(Envelope::decode(&c).is_err());
}

/// §6.4, "The order of the checks", steps 3 and 4 as far as no hash is needed.
#[test]
fn a_fragments_index_count_and_length_have_to_fit() {
    let with = |e: &Envelope, at: usize, v: &[u8]| {
        let mut b = e.encode().unwrap();
        b[at..at + v.len()].copy_from_slice(v);
        Envelope::decode(&b)
    };
    // an index is at most 32, and only a `ReintroNotice`'s and an unblock's is always 0
    assert!(with(&fragment(), 9, &[32]).is_ok());
    for i in [33, 64, 255] {
        assert!(with(&fragment(), 9, &[i]).is_err(), "index {i}");
    }
    for t in [0x14, 0x15] {
        assert!(with(&fragment(), 0, &[t]).is_ok(), "type {t:#x}");
    }
    for t in [0x16, 0x18] {
        assert!(with(&fragment(), 0, &[t]).is_err(), "a second fragment of a notice, type {t:#x}");
        assert!(with(&first(), 0, &[t]).is_err(), "a notice of more than one, type {t:#x}");
        assert!(with(&single(), 0, &[t]).is_ok(), "type {t:#x}");
    }
    // the number of fragments is the smallest that holds the object
    for (count, len) in [(18, SETUP_CONTACT_LEN), (20, SETUP_CONTACT_LEN), (19, 7_192), (19, 6_813), (0, SETUP_CONTACT_LEN), (34, 12_484), (255, 65_535), (19, 0)] {
        let v = [&[count][..], &(len as u16).to_be_bytes()].concat();
        assert!(with(&first(), 10, &v).is_err(), "{count} fragments for {len} B");
    }
    for len in [6_814u16, 7_191] {
        assert!(with(&first(), 11, &len.to_be_bytes()).is_ok(), "19 fragments for {len} B");
    }
    // padding, where one fragment holds all of it
    assert!(with(&single(), 13 + 300, &[1]).is_err());
    assert!(with(&single(), 13 + 299, &[1]).is_ok(), "the object's last byte");
    // what doesn't fit isn't written either
    let f = |part| Envelope::Fragment(Fragment { obj: ETYPE_SETUP, object_id: pat(1), part }).encode();
    assert!(f(FragmentPart::Next { index: 0, data: boxed(2) }).is_err());
    assert!(f(FragmentPart::Next { index: 33, data: boxed(2) }).is_err());
    assert!(f(FragmentPart::First { total_len: 388, list: vec![], data: vec![0; 387] }).is_err());
    assert!(f(FragmentPart::First { total_len: 388, list: vec![[0; 12]], data: vec![0; 387] }).is_err());
    assert!(f(FragmentPart::First { total_len: 388, list: vec![[0; 12]], data: vec![0; 375] }).is_ok());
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
        ("dm_inline", DeviceMessage { conv_peer: None, orig_device: None, forward: false, body: DmBody::Inline(zeroize::Zeroizing::new(content().encode().unwrap())) }),
        ("dm_pointer", DeviceMessage { conv_peer: Some(pat(30)), orig_device: Some(pat(31)), forward: false, body: DmBody::Pointer { ck: SecretKey32::from_bytes(pat(32)), content_hash: pat(33), content_len: 1000, count: 3 } }),
        ("dm_ack", DeviceMessage { conv_peer: None, orig_device: None, forward: false, body: DmBody::Ack }),
        ("dm_setup_empty", DeviceMessage { conv_peer: None, orig_device: None, forward: false, body: DmBody::Setup { number: 1_764_000_001, known: 1_764_000_000, content: None } }),
        ("dm_setup_content", DeviceMessage { conv_peer: None, orig_device: None, forward: false, body: DmBody::Setup { number: 1, known: 0, content: Some(content().encode().unwrap()) } }),
        // M5a §4.5 rule A: a contact's content forwarded between own devices (flags 0x07)
        ("dm_forward_inline", DeviceMessage { conv_peer: Some(pat(30)), orig_device: Some(pat(31)), forward: true, body: DmBody::Inline(zeroize::Zeroizing::new(content().encode().unwrap())) }),
        ("dm_forward_pointer", DeviceMessage { conv_peer: Some(pat(30)), orig_device: Some(pat(31)), forward: true, body: DmBody::Pointer { ck: SecretKey32::from_bytes(pat(32)), content_hash: pat(33), content_len: 1000, count: 3 } }),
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
    let p = DeviceMessage { conv_peer: None, orig_device: None, forward: false, body: DmBody::Pointer { ck: SecretKey32::from_bytes(pat(32)), content_hash: pat(33), content_len: 1000, count: 3 } };
    assert_eq!(p.encode().unwrap().len(), 72);
}

/// M1b §7.1: a session's number is 1 to 2^62 - 1, and `known` is below it.
#[test]
fn setup_numbers_and_their_limits() {
    let dm = |number, known| DeviceMessage { conv_peer: None, orig_device: None, forward: false, body: DmBody::Setup { number, known, content: None } };
    let wire = |number: u64, known: u64| [&[0x04u8, 0][..], &number.to_be_bytes(), &known.to_be_bytes()].concat();
    let max = SESSION_NUMBER_LIMIT - 1;
    for (n, k) in [(1, 0), (2, 1), (max, 0), (max, max - 1)] {
        let b = dm(n, k).encode().unwrap();
        assert_eq!((b.len(), &b[..]), (18, &wire(n, k)[..]));
        let DmBody::Setup { number, known, content: None } = DeviceMessage::decode(&b).unwrap().body else { panic!() };
        assert_eq!((number, known), (n, k));
    }
    for (n, k) in [(0, 0), (1, 1), (5, 6), (max + 1, 0), (u64::MAX, 0), (u64::MAX, u64::MAX), (1, u64::MAX)] {
        assert!(dm(n, k).encode().is_err(), "{n} {k}");
        assert_eq!(DeviceMessage::decode(&wire(n, k)).unwrap_err().kind, ErrorKind::OutOfRange(Field::SessionNumber), "{n} {k}");
    }
    // the old empty body, and a cut one
    for len in 2..18 {
        assert!(DeviceMessage::decode(&wire(2, 1)[..len]).is_err(), "{len} B");
    }
}

/// M5a §4.5 rule A: flags bit 2 `forward` is valid only with bits 0 (`self_sync`) and 1
/// (`resend`), and only on an Inline or Pointer body; bits 3 to 7 stay reserved.
#[test]
fn forward_flag_needs_both_other_flags_and_a_content_body() {
    let inline = || DmBody::Inline(zeroize::Zeroizing::new(content().encode().unwrap()));
    let ok = DeviceMessage { conv_peer: Some(pat(30)), orig_device: Some(pat(31)), forward: true, body: inline() }.encode().unwrap();
    assert_eq!(ok[1], 0x07);
    let back = DeviceMessage::decode(&ok).unwrap();
    assert!(back.forward && back.conv_peer == Some(pat(30)) && back.orig_device == Some(pat(31)));
    for (cp, od) in [(None, None), (Some(pat(30)), None), (None, Some(pat(31)))] {
        assert!(DeviceMessage { conv_peer: cp, orig_device: od, forward: true, body: inline() }.encode().is_err(), "forward without both flags is not encoded");
    }
    for body in [DmBody::Ack, DmBody::Setup { number: 1, known: 0, content: None }, DmBody::Setup { number: 1, known: 0, content: Some(content().encode().unwrap()) }] {
        assert!(DeviceMessage { conv_peer: Some(pat(30)), orig_device: Some(pat(31)), forward: true, body }.encode().is_err());
    }
    // flags 0x04, 0x05 and 0x06 on the wire: refused
    for (flags, drop) in [(0x04u8, 48usize), (0x05, 16), (0x06, 32)] {
        let mut b = vec![ok[0], flags];
        b.extend_from_slice(&ok[2 + drop..]);
        assert!(DeviceMessage::decode(&b).is_err(), "flags {flags:#04x}");
    }
    for bit in 3..8 {
        let mut b = ok.to_vec();
        b[1] |= 1 << bit;
        assert!(DeviceMessage::decode(&b).is_err(), "reserved bit {bit}");
    }
    // a forwarded ack or setup body on the wire: refused
    let ack = [0x03u8, 0x07].iter().copied().chain(pat::<48>(1)).collect::<Vec<u8>>();
    assert!(DeviceMessage::decode(&ack).is_err());
    let plain = DeviceMessage { conv_peer: Some(pat(30)), orig_device: Some(pat(31)), forward: false, body: inline() }.encode().unwrap();
    assert!(!DeviceMessage::decode(&plain).unwrap().forward);
}

/// M5a §4.5 rule A: `HAVE_IDS` (0x1B) is `n (1, 1..=40) ‖ ids (8 B each)`, no trailing bytes.
#[test]
fn have_ids_vector_and_limits() {
    let ids: Vec<[u8; 8]> = (0..3).map(|i| pat(50 + i)).collect();
    let c = ContentObject { ctype: ctype::HAVE_IDS, sent_ms: 1_764_000_000_123, parents: vec![], payload: [&[3u8][..], &ids.concat()].concat() };
    let b = c.encode().unwrap();
    golden("content_have_ids", &b);
    assert_eq!(ContentObject::decode(&b).unwrap(), c);
    assert_eq!(Content::parse(&c).unwrap(), Content::HaveIds(ids.clone()));
    let full: Vec<[u8; 8]> = (0..40).map(pat).collect();
    let c40 = ContentObject { ctype: ctype::HAVE_IDS, sent_ms: 1, parents: vec![], payload: [&[40u8][..], &full.concat()].concat() };
    assert_eq!(Content::parse(&c40).unwrap(), Content::HaveIds(full.clone()));
    let mut bad: Vec<Vec<u8>> = vec![vec![], vec![0], vec![1], [&[1u8][..], &[7; 9][..]].concat(), [&[2u8][..], &[7; 8][..]].concat()];
    bad.push([&[41u8][..], &[7; 41 * 8][..]].concat());
    bad.push([&[40u8][..], &full.concat()[..], &[0u8][..]].concat());
    for p in bad {
        let o = ContentObject { ctype: ctype::HAVE_IDS, sent_ms: 1, parents: vec![], payload: p.clone() };
        assert!(Content::parse(&o).is_err(), "{} B", p.len());
        assert!(ContentObject::decode(&o.encode().unwrap()).is_err());
    }
}

#[test]
fn content_object_vector_and_parse() {
    let c = content();
    let b = c.encode().unwrap();
    golden("content_reply", &b);
    assert_eq!(ContentObject::decode(&b).unwrap(), c);
    assert_eq!(Content::parse(&c).unwrap(), Content::Reply { target: pat(16), text: "réponse ✓".into() });
    // hp-wire 0.1.2: a reply is a target and a text, nothing else; a short target, no text or
    // bad UTF-8 is refused
    for (payload, ok) in [(vec![7u8; 7], false), (vec![7; 8], false), ([&[7u8; 8][..], b"x"].concat(), true), ([&[7u8; 8][..], &[0xFF]].concat(), false)] {
        let r = ContentObject { ctype: ctype::REPLY, sent_ms: 1, parents: vec![], payload };
        assert_eq!(Content::parse(&r).is_ok(), ok, "{r:?}");
    }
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

/// M4 §15.15: a link binding is a kind (0 from the end that dialed the link, 1 from the one that accepted it) and 16 bytes.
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

/// M1b §3.4 step 7: a `Setup` never answers a gap request or forwards, and it names a conversation
/// only with a content object in it.
#[test]
fn a_setup_names_a_conversation_only_with_content() {
    let setup = |conv_peer, orig_device, full: bool| DeviceMessage { conv_peer, orig_device, forward: false, body: DmBody::Setup { number: 1, known: 0, content: full.then(|| content().encode().unwrap()) } };
    let own = setup(Some(pat(30)), None, true).encode().unwrap();
    assert!(DeviceMessage::decode(&own).unwrap().conv_peer == Some(pat(30)));
    assert!(setup(Some(pat(30)), None, false).encode().is_err());
    // type, flags, `conv_peer`, number and `known`, and then nothing
    assert!(DeviceMessage::decode(&own[..2 + 32 + 16]).is_err());
    assert!(DeviceMessage::decode(&setup(None, None, false).encode().unwrap()).is_ok());
    let mut resend = setup(None, None, true).encode().unwrap().to_vec();
    resend[1] = 0x02;
    resend.splice(2..2, pat::<16>(31));
    assert!(DeviceMessage::decode(&resend).is_err());
}
