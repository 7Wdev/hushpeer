//! M5a Q9 reintroduction handshake on `CHANNEL_REINTRO` (docs/spec/M5a-devices-mailboxes.md
//! §6.3, §7.4): golden vectors, round trips, rejections.

mod common;

use common::*;
use hp_wire::beacon::ObjectRef;
use hp_wire::consts::*;
use hp_wire::reintro::*;
use hp_wire::session::{SetupMessage, SetupMode};
use hp_wire::{ErrorKind, Field, SecretKey32};

fn oref() -> ObjectRef {
    ObjectRef { object_key: SecretKey32::from_bytes(pat(0x71)), object_hash: pat(0x72), piece_count: 3 }
}

fn setup(mode: SetupMode) -> SetupMessage {
    SetupMessage { mode, prekey_id: 7, ek_a: pat(1), ct_s: boxed(2), ct_d: boxed(3), e: (0..mode.e_len()).map(|i| (i * 7 + 4) as u8).collect(), f: boxed(5) }
}

fn kind<T: core::fmt::Debug>(r: hp_wire::error::Result<T>) -> ErrorKind {
    r.unwrap_err().kind
}

fn all() -> Vec<(&'static str, ReintroMsg, usize)> {
    vec![
        ("reintro_hello", ReintroMsg::Hello { nonce_r: pat(0x61), probe: pat(0x62) }, 33),
        ("reintro_proof", ReintroMsg::Proof { nonce_c: pat(0x63), mac_c: pat(0x64) }, 49),
        ("reintro_offer", ReintroMsg::Offer { mac_r: pat(0x65), object: oref() }, 98),
        ("reintro_answer_none", ReintroMsg::Answer { mac_a: pat(0x66), setup: None }, 37),
        ("reintro_answer_setup", ReintroMsg::Answer { mac_a: pat(0x67), setup: Some(Box::new(setup(SetupMode::Contact))) }, 37 + SETUP_CONTACT_LEN),
    ]
}

#[test]
fn constants() {
    assert_eq!(CHANNEL_REINTRO, 0x04);
    assert_eq!(REINTRO_LINK_VERSION, 0x01);
    assert_eq!(REINTRO_MSG_MAX, 7_213);
}

#[test]
fn golden_and_round_trips() {
    for (i, (name, m, len)) in all().into_iter().enumerate() {
        assert_eq!(usize::from(m.msg_type()), (i + 1).min(4));
        let v = golden(name, &m.encode().unwrap());
        assert_eq!(v.len(), len, "{name}");
        assert_eq!(v[0], REINTRO_LINK_VERSION);
        let back = ReintroMsg::decode(m.msg_type(), &v).unwrap();
        assert_eq!(back.encode().unwrap()[..], v[..], "{name}");
        // every size but the right one is refused, and so is any other version
        assert!(ReintroMsg::decode(m.msg_type(), &v[..v.len() - 1]).is_err(), "{name}");
        let mut x = v.clone();
        x.push(0);
        assert!(ReintroMsg::decode(m.msg_type(), &x).is_err(), "{name}");
        let mut x = v.clone();
        x[0] = 2;
        assert_eq!(kind(ReintroMsg::decode(m.msg_type(), &x)), ErrorKind::UnknownVersion, "{name}");
    }
    // the offer's object key comes back
    let v = all().remove(2).1.encode().unwrap().to_vec();
    match ReintroMsg::decode(msg_type::OFFER, &v).unwrap() {
        ReintroMsg::Offer { mac_r, object } => {
            assert_eq!(mac_r, pat::<32>(0x65));
            assert_eq!(object.object_key.expose_secret(), &pat::<32>(0x71));
            assert_eq!(object.piece_count, 3);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn rejections() {
    let hello = ReintroMsg::Hello { nonce_r: pat(1), probe: pat(2) }.encode().unwrap().to_vec();
    assert_eq!(kind(ReintroMsg::decode(0x00, &hello)), ErrorKind::UnknownType);
    assert_eq!(kind(ReintroMsg::decode(0x05, &hello)), ErrorKind::UnknownType);
    // a hello's body read as another type has the wrong size
    assert!(ReintroMsg::decode(msg_type::PROOF, &hello).is_err());
    assert!(ReintroMsg::decode(msg_type::OFFER, &hello).is_err());
    // the offer's object ref is checked
    let offer = ReintroMsg::Offer { mac_r: pat(3), object: oref() }.encode().unwrap().to_vec();
    let mut x = offer.clone();
    x[33..65].fill(0);
    assert_eq!(kind(ReintroMsg::decode(msg_type::OFFER, &x)), ErrorKind::OutOfRange(Field::ObjectKey));
    let mut x = offer.clone();
    x[97] = 0;
    assert_eq!(kind(ReintroMsg::decode(msg_type::OFFER, &x)), ErrorKind::OutOfRange(Field::ObjectPieces));
    // an answer's setup is empty or one contact-mode setup, nothing else
    let answer = ReintroMsg::Answer { mac_a: pat(4), setup: Some(Box::new(setup(SetupMode::Contact))) }.encode().unwrap().to_vec();
    let mut x = answer.clone();
    x[33..37].copy_from_slice(&1u32.to_be_bytes());
    assert_eq!(kind(ReintroMsg::decode(msg_type::ANSWER, &x)), ErrorKind::OutOfRange(Field::SetupLen));
    let mut x = answer[..37].to_vec();
    x[33..37].copy_from_slice(&(SETUP_INVITE_LEN as u32).to_be_bytes());
    x.extend_from_slice(&setup(SetupMode::Invite).encode().unwrap());
    assert!(ReintroMsg::decode(msg_type::ANSWER, &x).is_err()); // over REINTRO_MSG_MAX, and not a contact setup
    assert!(ReintroMsg::Answer { mac_a: pat(4), setup: Some(Box::new(setup(SetupMode::Invite))) }.encode().is_err());
    let mut x = answer.clone();
    x[37] = 1; // the setup's suite
    assert_eq!(kind(ReintroMsg::decode(msg_type::ANSWER, &x)), ErrorKind::UnknownSuite);
    let mut x = answer.clone();
    x[39] = 2; // the setup's mode byte says invite, at the contact size
    assert!(ReintroMsg::decode(msg_type::ANSWER, &x).is_err());
    let mut big = answer.clone();
    big.resize(REINTRO_MSG_MAX + 1, 0);
    assert!(ReintroMsg::decode(msg_type::ANSWER, &big).is_err());
}

#[test]
fn debug_prints_no_nonce_probe_mac_or_hash() {
    // a printed byte array would show as `[..]`
    for (name, m, _) in all() {
        let d = format!("{m:?}");
        assert!(!d.contains('[') && d.len() < 40, "{name} prints bytes: {d}");
    }
    assert_eq!(format!("{:?}", ReintroMsg::Answer { mac_a: pat(1), setup: Some(Box::new(setup(SetupMode::Contact))) }), "ReintroAnswer { setup: true }");
    assert_eq!(format!("{:?}", ReintroMsg::Answer { mac_a: pat(1), setup: None }), "ReintroAnswer { setup: false }");
    assert_eq!(format!("{:?}", oref()), "ObjectRef { piece_count: 3, .. }");
}

/// The carriage: every message in parts of M frames and back, and the refusals. Only an `Answer` has
/// more than one part, so nobody makes a device keep a piece of anything else.
#[test]
fn parts_round_trip_and_bad_ones_are_refused() {
    for (name, m, len) in all() {
        let body = m.encode().unwrap();
        let parts = split(m.msg_type(), &body, 9).unwrap();
        assert_eq!(parts.len(), len.div_ceil(FRAME_M_CAP - 8), "{name}");
        let mut r = ReintroReassembly::default();
        for (i, p) in parts.iter().enumerate() {
            let v = p.encode().unwrap();
            assert!(v.len() <= FRAME_M_CAP);
            assert_eq!(v[..8], [0x04, m.msg_type(), 0, 9, 0, i as u8, 0, parts.len() as u8], "{name}");
            let got = r.push(ReintroPart::decode(&v).unwrap()).unwrap();
            assert_eq!(got.is_some(), i + 1 == parts.len());
            if let Some((ty, b)) = got {
                assert_eq!((ty, &b[..]), (m.msg_type(), &body[..]), "{name}");
            }
        }
    }
    assert_eq!(REINTRO_PARTS_MAX, 8);
    let head = |ty: u8, part: u8, parts: u8, data: &[u8]| [&[0x04, ty, 0, 1, 0, part, 0, parts][..], data].concat();
    let out = ErrorKind::OutOfRange(Field::ReintroPart);
    assert_eq!(kind(ReintroPart::decode(&[&[0x03][..], &head(1, 0, 1, b"x")[1..]].concat())), out, "another channel");
    for ty in [0, 5] {
        assert_eq!(kind(ReintroPart::decode(&head(ty, 0, 1, b"x"))), ErrorKind::UnknownType);
    }
    for (ty, part, parts) in [(1, 0, 0), (1, 0, 2), (2, 0, 2), (3, 0, 2), (3, 1, 1), (4, 8, 8), (4, 0, 9)] {
        assert_eq!(kind(ReintroPart::decode(&head(ty, part, parts, b"x"))), out, "{ty} {part} {parts}");
    }
    assert_eq!(kind(ReintroPart::decode(&head(1, 0, 1, b""))), out, "empty");
    assert_eq!(kind(ReintroPart::decode(&head(1, 0, 1, b"x")[..7])), ErrorKind::Truncated);
    // every part but the last is full, and none is more than that
    let full = FRAME_M_CAP - 8;
    for (part, parts, len, ok) in [(0, 3, full, true), (1, 3, full, true), (2, 3, 1, true), (2, 3, full, true), (0, 1, full, true), (0, 3, full - 1, false), (1, 3, 1, false), (0, 3, full + 1, false), (2, 3, full + 1, false)] {
        assert_eq!(ReintroPart::decode(&head(4, part, parts, &vec![7; len])).is_ok(), ok, "part {part} of {parts}, {len} B");
        let p = ReintroPart { msg_type: msg_type::ANSWER, msg_seq: 1, part: part.into(), parts: parts.into(), data: vec![7; len].into() };
        assert_eq!(p.encode().is_ok(), ok, "part {part} of {parts}, {len} B");
    }
    assert!(split(msg_type::OFFER, &[1; FRAME_M_CAP], 0).is_err() && split(msg_type::HELLO, &[], 0).is_err());
    // out of order, of another message, or too long
    let part = |seq: u16, part: u16, len: usize| ReintroPart { msg_type: msg_type::ANSWER, msg_seq: seq, part, parts: 3, data: vec![7; len].into() };
    for (a, b) in [((1, 1, 5), None), ((1, 0, 5), Some((1, 2, 5))), ((1, 0, 5), Some((2, 1, 5))), ((1, 0, REINTRO_MSG_MAX), Some((1, 1, 1)))] {
        let mut r = ReintroReassembly::default();
        let first = r.push(part(a.0, a.1, a.2));
        match b {
            None => assert!(first.is_err()),
            Some(b) => {
                assert!(matches!(first, Ok(None)));
                assert!(r.push(part(b.0, b.1, b.2)).is_err());
                // and it begins anew
                assert!(matches!(r.push(part(3, 0, 5)), Ok(None)));
            }
        }
    }
    assert_eq!(format!("{:?}", part(1, 0, 5)), "ReintroPart(type 0x04, 0 of 3, 5 B)");
}
