//! M5c's own wire types (docs/spec/M5c-layouts.md §2, §3, §5): golden vectors, round trips,
//! rejections. The word in the link is in `wire.rs`, the sync ops in `sync_wire.rs`.

mod common;

use common::*;
use hp_wire::block::*;
use hp_wire::consts::*;
use hp_wire::session::*;
use hp_wire::{ErrorKind, Field, InviteSeed, SecretKey32};

fn list() -> MarkList {
    let mut m = Box::new([[0u8; MARK_LEN]; MARK_SLOTS]);
    for (i, x) in m.iter_mut().enumerate() {
        *x = pat(i as u8);
        x[0] = i as u8;
    }
    MarkList::new(m).unwrap()
}

fn notice() -> BlockNotice {
    BlockNotice { secret: SecretKey32::from_bytes(pat(0x90)) }
}

fn with_link() -> UnblockPlain {
    UnblockPlain { link: Some(UnblockLink { seed: InviteSeed::from_bytes(pat(0x91)), expiry: 29_520_000 }) }
}

fn sealed() -> UnblockSealed {
    UnblockSealed { nonce: pat(0x92), ct: pat(0x93) }
}

/// Every cut, and one byte more.
fn no_other_length(good: &[u8], fine: &dyn Fn(&[u8]) -> bool) {
    assert!(fine(good));
    for n in 0..good.len() {
        assert!(!fine(&good[..n]), "{n} of {} bytes", good.len());
    }
    assert!(!fine(&[good, &[0]].concat()));
}

#[test]
fn lists_of_marks() {
    let v = golden("mark_list", &list().encode());
    assert_eq!((v.len(), MARK_LIST_LEN), (1024, 1024));
    assert_eq!(MarkList::decode(&v).unwrap(), list());
    no_other_length(&v, &|b| MarkList::decode(b).is_ok());
    for (at, want) in [(0usize, 8usize), (63 * 8, 64 * 8), (126 * 8, 127 * 8)] {
        // a mark that's like the next one, and one that's above it
        let mut x = v.clone();
        x.copy_within(at + 8..at + 16, at);
        let e = MarkList::decode(&x).unwrap_err();
        assert_eq!((e.kind, e.offset), (ErrorKind::NotSorted(Field::Mark), want));
        x[at..at + 8].fill(0xFF);
        assert_eq!(MarkList::decode(&x).unwrap_err().kind, ErrorKind::NotSorted(Field::Mark));
    }
    // all of it is the marks: nothing is refused for looking made up
    let mut low = Box::new([[0u8; 8]; MARK_SLOTS]);
    for (i, m) in low.iter_mut().enumerate() {
        m[7] = i as u8;
    }
    assert!(MarkList::new(low).is_ok(), "a mark may be all zeros");
    assert_eq!(format!("{:?}", list()), "MarkList");
}

#[test]
fn marks_of_a_device() {
    for (name, m) in [("marks_one", vec![pat::<8>(0x94)]), ("marks_two", vec![pat(0x95), pat(0x94)])] {
        let marks = Marks::new(m.clone()).unwrap();
        let v = golden(name, &marks.encode());
        assert_eq!(v.len(), 1 + 8 * m.len());
        assert_eq!(Marks::decode(&v).unwrap().marks(), m, "their order stays");
        no_other_length(&v, &|b| Marks::decode(b).is_ok());
    }
    assert!(Marks::new(vec![]).is_err());
    assert_eq!(Marks::new(vec![pat(1), pat(1)]).unwrap_err().kind, ErrorKind::Duplicate(Field::Mark));
    assert!(Marks::new(vec![pat(1), pat(2), pat(3)]).is_err());
    let three = [&[3u8][..], &pat::<24>(1)].concat();
    assert_eq!(Marks::decode(&three).unwrap_err().kind, ErrorKind::OutOfRange(Field::Mark));
    assert_eq!(Marks::decode(&[0]).unwrap_err().kind, ErrorKind::OutOfRange(Field::Mark));
    let twice = [&[2u8][..], &pat::<8>(1), &pat::<8>(1)].concat();
    assert_eq!(Marks::decode(&twice).unwrap_err().kind, ErrorKind::Duplicate(Field::Mark));
    assert_eq!(format!("{:?}", Marks::new(vec![pat(1)]).unwrap()), "Marks(1)");
}

#[test]
fn the_notice() {
    let v = golden("block_notice", &notice().encode().unwrap());
    assert_eq!((v.len(), v[0]), (BLOCK_NOTICE_LEN, 1));
    assert_eq!(BlockNotice::decode(&v).unwrap().secret.expose_secret(), &pat::<32>(0x90));
    no_other_length(&v, &|b| BlockNotice::decode(b).is_ok());
    for k in [0u8, 2, 0xFF] {
        let mut x = v.clone();
        x[0] = k;
        assert_eq!(BlockNotice::decode(&x).unwrap_err().kind, ErrorKind::OutOfRange(Field::Kind));
    }
    let zero = [&[1u8][..], &[0; 32]].concat();
    assert_eq!(BlockNotice::decode(&zero).unwrap_err().kind, ErrorKind::OutOfRange(Field::BlockSecret));
    assert!(BlockNotice { secret: SecretKey32::from_bytes([0; 32]) }.encode().is_err());
}

#[test]
fn the_end_of_a_block() {
    let (with, without) = (golden("unblock_plain_link", &with_link().encode().unwrap()), golden("unblock_plain", &UnblockPlain { link: None }.encode().unwrap()));
    // one length, so nobody sees whether there is a link
    assert_eq!((with.len(), without.len(), UNBLOCK_PLAIN_LEN), (38, 38, 38));
    let back = UnblockPlain::decode(&with).unwrap().link.unwrap();
    assert_eq!((back.seed.expose_secret(), back.expiry), (&pat::<32>(0x91), 29_520_000));
    assert!(UnblockPlain::decode(&without).unwrap().link.is_none());
    for v in [&with, &without] {
        no_other_length(v, &|b| UnblockPlain::decode(b).is_ok());
        for (at, bad) in [(0, 0u8), (0, 2), (1, 2), (1, 0xFF)] {
            let mut x = v.clone();
            x[at] = bad;
            assert!(UnblockPlain::decode(&x).is_err(), "byte {at} = {bad}");
        }
    }
    let mut x = with.clone();
    x[34..].fill(0);
    assert_eq!(UnblockPlain::decode(&x).unwrap_err().kind, ErrorKind::OutOfRange(Field::Expiry));
    let mut x = with.clone();
    x[1] = 0;
    assert_eq!(UnblockPlain::decode(&x).unwrap_err().kind, ErrorKind::PaddingNonZero, "a link that isn't said");
    for at in [2, 33, 37] {
        let mut x = without.clone();
        x[at] = 1;
        assert_eq!(UnblockPlain::decode(&x).unwrap_err().kind, ErrorKind::PaddingNonZero);
    }
    assert!(UnblockPlain { link: Some(UnblockLink { seed: InviteSeed::from_bytes(pat(1)), expiry: 0 }) }.encode().is_err());

    let s = golden("unblock_sealed", &sealed().encode());
    assert_eq!((s.len(), UNBLOCK_SEALED_LEN, &s[..2]), (80, 80, &[SUITE_V2, UNBLOCK_VERSION][..]));
    assert_eq!(UnblockSealed::decode(&s).unwrap(), sealed());
    no_other_length(&s, &|b| UnblockSealed::decode(b).is_ok());
    for (at, want) in [(0, ErrorKind::UnknownSuite), (1, ErrorKind::UnknownVersion)] {
        for bad in [0u8, 3, 0xFF] {
            let mut x = s.clone();
            x[at] = bad;
            assert_eq!(UnblockSealed::decode(&x).unwrap_err().kind, want);
        }
    }
    let ad = golden("unblock_ad", &unblock_ad(&pat(0x40), &pat(0x41), 2_922));
    assert_eq!((ad.len(), &ad[..2], &ad[66..]), (70, &[0x02, 0x13][..], &2_922u32.to_be_bytes()[..]));
    assert_ne!(ad, unblock_ad(&pat(0x41), &pat(0x40), 2_922), "who blocked whom");
}

/// The unblock object is one fragment of its own type (M1b §6.4), and never more.
#[test]
fn it_goes_in_one_fragment() {
    let data = [&sealed().encode()[..], &[0; 387 - 80]].concat();
    let e = Envelope::Fragment(Fragment { obj: ETYPE_UNBLOCK, object_id: pat(0x96), part: FragmentPart::First { total_len: 80, list: vec![], data } });
    let v = golden("envelope_unblock", &e.encode().unwrap());
    assert_eq!((v.len(), v[0]), (ENVELOPE_LEN, 0x18));
    assert_eq!(Envelope::decode(&v).unwrap(), e);
    let next = Envelope::Fragment(Fragment { obj: ETYPE_UNBLOCK, object_id: pat(1), part: FragmentPart::Next { index: 1, data: boxed(2) } });
    assert!(next.encode().is_err());
    let two = Envelope::Fragment(Fragment { obj: ETYPE_UNBLOCK, object_id: pat(1), part: FragmentPart::First { total_len: 388, list: vec![[0; 12]], data: vec![0; 375] } });
    assert!(two.encode().is_err());
}

#[test]
fn the_contents() {
    assert_eq!((ctype::BLOCK_NOTICE, ctype::MARKS, ctype::DOOR_LIST), (0x1F, 0x20, 0x21));
    let of = |ctype, payload: Vec<u8>| {
        let c = ContentObject { ctype, sent_ms: 1, parents: vec![], payload };
        ContentObject::decode(&c.encode().unwrap()).and_then(|c| Content::parse(&c))
    };
    assert_eq!(of(0x1F, notice().encode().unwrap().to_vec()).unwrap(), Content::BlockNotice, "the parsed content keeps no secret");
    let two = Marks::new(vec![pat(1), pat(2)]).unwrap();
    assert_eq!(of(0x20, two.encode()).unwrap(), Content::Marks(two));
    assert_eq!(of(0x21, list().encode()).unwrap(), Content::DoorList(list()));
    for t in [0x1F, 0x20, 0x21] {
        for bad in [vec![], vec![0], vec![9; 33], vec![9; 1024]] {
            assert!(of(t, bad).is_err(), "type {t:#x}");
        }
    }
    // the payload of one isn't another's, and what comes next is unknown
    assert!(of(0x20, notice().encode().unwrap().to_vec()).is_err());
    assert_eq!(of(0x22, vec![]).unwrap_err().kind, ErrorKind::UnknownType);
}

#[test]
fn nothing_secret_is_printed() {
    let hot = format!("{:?}", [0x5Au8; 32]);
    let s = || SecretKey32::from_bytes([0x5A; 32]);
    let link = UnblockLink { seed: InviteSeed::from_bytes([0x5A; 32]), expiry: 1 };
    for shown in [format!("{:?}", BlockNotice { secret: s() }), format!("{:?}", UnblockPlain { link: Some(link) }), format!("{:?}", Word { kind: WordKind::Key, word: [0x5A; 16] })] {
        assert!(!shown.contains(&hot[1..20]), "{shown}");
    }
}

#[test]
fn no_panic_on_noise() {
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    for len in [0usize, 1, 9, 17, 33, 38, 79, 80, 81, 1023, 1024, 1025] {
        for _ in 0..200 {
            let v: Vec<u8> = (0..len)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    (x >> 32) as u8
                })
                .collect();
            let _ = MarkList::decode(&v);
            let _ = Marks::decode(&v);
            let _ = BlockNotice::decode(&v);
            let _ = UnblockPlain::decode(&v);
            let _ = UnblockSealed::decode(&v);
        }
    }
}
