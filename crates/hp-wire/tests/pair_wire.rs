//! The pair-key proof of own devices (docs/spec/M5a-devices-mailboxes.md §4.6, §7.4): the frame on
//! `CHANNEL_PAIR` and the content `PAIR_KEY`. Golden vectors, round trips, rejections.

mod common;

use common::*;
use hp_wire::consts::*;
use hp_wire::pair::*;
use hp_wire::session::{ctype, Content, ContentObject};
use hp_wire::{ErrorKind, Field, SecretKey32};

fn frame(seq: u16) -> PairFrame {
    PairFrame { seq, slots: core::array::from_fn(|i| pat(0x80 + i as u8)) }
}

fn kind<T: core::fmt::Debug>(r: hp_wire::error::Result<T>) -> ErrorKind {
    r.unwrap_err().kind
}

#[test]
fn constants() {
    assert_eq!(CHANNEL_PAIR, 0x05);
    assert_eq!(PAIR_LINK_VERSION, 0x01);
    assert_eq!((PAIR_SLOTS, PAIR_SLOT_LEN, PAIR_KEYS_HELD), (8, 16, 2));
    assert_eq!(PAIR_TRIES, 14, "two keys for each of the seven other own devices");
    assert_eq!(PAIR_FRAME_LEN, 137);
    const { assert!(PAIR_FRAME_LEN <= FRAME_S_CAP) }; // also on Bluetooth
    const { assert!(PAIR_SLOTS >= MANIFEST_MAX_DEVICES as usize - 1) };
    assert_eq!(PAIR_KEY_ROTATION, SPK_ROTATION);
    assert_eq!(PAIR_FRAME_EVERY.as_secs(), 15 * 60);
    assert_eq!(PAIR_KEY_REPEAT.as_secs(), 86_400);
    assert_eq!(PAIR_KEY_REPEAT_MAX, 8 * PAIR_KEY_REPEAT);
    assert_eq!(PAIR_CHECK_RATE, 4);
}

/// `05 ‖ 01 ‖ seq (2) ‖ 0000 ‖ 0001 ‖ 01 ‖ 8 × slot (16)`, 137 B, and nothing else.
#[test]
fn the_frame_layout_is_golden_and_strict() {
    for (name, seq) in [("pair_frame_first", 0u16), ("pair_frame_later", 0x0102)] {
        let f = frame(seq);
        let v = golden(name, &f.encode());
        assert_eq!(v.len(), PAIR_FRAME_LEN);
        assert_eq!(v[..9], [0x05, 0x01, (seq >> 8) as u8, seq as u8, 0, 0, 0, 1, 1]);
        assert_eq!(v[9..25], pat::<16>(0x80));
        assert_eq!(v[121..], pat::<16>(0x87));
        assert_eq!(PairFrame::decode(&v).unwrap(), f);
        for n in 0..v.len() {
            assert!(PairFrame::decode(&v[..n]).is_err(), "{n} bytes");
        }
        let mut x = v.clone();
        x.push(0);
        assert_eq!(kind(PairFrame::decode(&x)), ErrorKind::TrailingBytes);
        let with = |at: usize, b: u8| {
            let mut x = v.clone();
            x[at] = b;
            kind(PairFrame::decode(&x))
        };
        assert_eq!(with(0, 0x01), ErrorKind::OutOfRange(Field::PairChannel));
        assert_eq!(with(1, 0x00), ErrorKind::UnknownType);
        assert_eq!(with(1, 0x02), ErrorKind::UnknownType);
        // one part only
        for (at, b) in [(4, 1), (5, 1), (6, 1), (7, 0), (7, 2)] {
            assert_eq!(with(at, b), ErrorKind::OutOfRange(Field::PairPart), "byte {at}");
        }
        assert_eq!(with(8, 0x00), ErrorKind::UnknownVersion);
        assert_eq!(with(8, 0x02), ErrorKind::UnknownVersion);
    }
}

#[test]
fn debug_prints_no_slot() {
    let d = format!("{:?}", frame(7));
    assert_eq!(d, "PairFrame { seq: 7, .. }");
}

/// `PAIR_KEY` (0x1D): `00 ‖ made_ms (8) ‖ key (32)` gives a key, `01 ‖ made_ms (8)` confirms it.
#[test]
fn the_key_message_is_golden_and_strict() {
    assert_eq!(ctype::PAIR_KEY, 0x1D);
    let made = 1_764_000_000_123u64;
    let give = PairKeyMsg::Give { made_ms: made, key: SecretKey32::from_bytes(pat(0x91)) };
    let g = golden("pair_key_give", &give.encode().unwrap());
    assert_eq!(g.len(), 41);
    assert_eq!(g[0], 0);
    assert_eq!(g[1..9], made.to_be_bytes());
    match PairKeyMsg::decode(&g).unwrap() {
        PairKeyMsg::Give { made_ms, key } => assert_eq!((made_ms, key.expose_secret()), (made, &pat::<32>(0x91))),
        other => panic!("{other:?}"),
    }
    let c = golden("pair_key_confirm", &PairKeyMsg::Confirm { made_ms: made }.encode().unwrap());
    assert_eq!(c.len(), 9);
    assert!(matches!(PairKeyMsg::decode(&c).unwrap(), PairKeyMsg::Confirm { made_ms } if made_ms == made));

    for v in [&g, &c] {
        for n in 0..v.len() {
            assert!(PairKeyMsg::decode(&v[..n]).is_err(), "{n} bytes");
        }
        let mut x = v.clone();
        x.push(0);
        assert_eq!(kind(PairKeyMsg::decode(&x)), ErrorKind::TrailingBytes);
        let mut x = v.clone();
        x[0] = 2;
        assert_eq!(kind(PairKeyMsg::decode(&x)), ErrorKind::OutOfRange(Field::Kind));
        // no time, or one that does not fit the store's integer
        for bad in [0, 1u64 << 63, u64::MAX] {
            let mut x = v.clone();
            x[1..9].copy_from_slice(&bad.to_be_bytes());
            assert_eq!(kind(PairKeyMsg::decode(&x)), ErrorKind::OutOfRange(Field::PairMade));
            assert!(PairKeyMsg::Confirm { made_ms: bad }.encode().is_err());
        }
    }
    let mut x = g.clone();
    x[9..].fill(0);
    assert_eq!(kind(PairKeyMsg::decode(&x)), ErrorKind::OutOfRange(Field::PairKey));
    assert!(PairKeyMsg::Give { made_ms: 1, key: SecretKey32::from_bytes([0; 32]) }.encode().is_err());
}

#[test]
fn the_key_message_is_a_content_object() {
    for (name, m) in [
        ("content_pair_key_give", PairKeyMsg::Give { made_ms: 5, key: SecretKey32::from_bytes(pat(0x92)) }),
        ("content_pair_key_confirm", PairKeyMsg::Confirm { made_ms: 5 }),
    ] {
        let c = ContentObject { ctype: ctype::PAIR_KEY, sent_ms: 1_764_000_000_123, parents: vec![], payload: m.encode().unwrap().to_vec() };
        let b = golden(name, &c.encode().unwrap());
        assert_eq!(ContentObject::decode(&b).unwrap(), c);
        assert_eq!(Content::parse(&c).unwrap(), Content::PairKey);
        let mut bad = c.clone();
        bad.payload.push(0);
        assert!(Content::parse(&bad).is_err());
        assert!(ContentObject::decode(&bad.encode().unwrap()).is_err());
    }
}

#[test]
fn debug_prints_no_key() {
    let d = format!("{:?}", PairKeyMsg::Give { made_ms: 5, key: SecretKey32::from_bytes(pat(0x91)) });
    assert_eq!(d, "Give { made_ms: 5, key: SecretKey32(<redacted>) }");
}
