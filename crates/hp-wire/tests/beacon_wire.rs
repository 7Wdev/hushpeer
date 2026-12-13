//! M5a Q9 account beacon (docs/spec/M5a-devices-mailboxes.md §6.3, §7.4): golden vectors, round
//! trips, rejections.

mod common;

use common::*;
use hp_wire::backup::BackupPiece;
use hp_wire::beacon::*;
use hp_wire::consts::*;
use hp_wire::presence::Anchor;
use hp_wire::{ErrorKind, Field, SecretKey32};

fn oref(pieces: u8) -> ObjectRef {
    ObjectRef { object_key: SecretKey32::from_bytes(pat(0x31)), object_hash: pat(0x32), piece_count: pieces }
}

fn anchors(n: u8) -> Vec<Anchor> {
    (0..n).map(|i| Anchor { endpoint: ep(0x33 + i, 443 + u16::from(i)), node_key: pat(0x36 + i) }).collect()
}

fn beacon(n: u8) -> AccountBeacon {
    AccountBeacon { manifest_version: 7, object: oref(14), anchors: anchors(n) }
}

/// A manifest object for `manifest_max()`, each record carrying its device's id.
fn object_max() -> ManifestObject {
    let manifest = manifest_max();
    let prekeys = manifest.devices.iter().map(|d| PrekeyRecord { device_id: d.device_id, ..prekey() }).collect();
    ManifestObject { manifest, prekeys }
}

fn object_min() -> ManifestObject {
    let manifest = manifest_min();
    let prekeys = vec![PrekeyRecord { device_id: manifest.devices[0].device_id, ..prekey() }];
    ManifestObject { manifest, prekeys }
}

use hp_wire::manifest::PrekeyRecord;

fn kind<T: core::fmt::Debug>(r: hp_wire::error::Result<T>) -> ErrorKind {
    r.unwrap_err().kind
}

#[test]
fn constants() {
    assert_eq!(OBJECT_REF_LEN, 65);
    assert_eq!(BEACON_VALUE_LEN, 512);
    assert_eq!(BEACON_SEALED_LEN, 552);
    assert_eq!(MANIFEST_OBJECT_MAX, 96 * 1024);
    assert_eq!(MANIFEST_OBJECT_PIECES_MAX, 14);
    assert_eq!(beacon_ad(0x0102_0304_0506_0708), [0x02, 0x10, 1, 2, 3, 4, 5, 6, 7, 8]);
    let ad = manifest_object_ad(&pat(0x40));
    assert_eq!(ad[..2], [0x02, 0x11]);
    assert_eq!(ad[2..], pat::<32>(0x40));
}

#[test]
fn golden_and_round_trips() {
    // the object ref
    let v = golden("object_ref", &oref(3).encode().unwrap());
    assert_eq!(v.len(), OBJECT_REF_LEN);
    assert_eq!(ObjectRef::decode(&v).unwrap().encode().unwrap()[..], v[..]);
    // the beacon, with no anchors and with three
    for (name, n) in [("account_beacon_min", 0u8), ("account_beacon_max", 3)] {
        let b = beacon(n);
        let v = golden(name, &b.encode().unwrap());
        assert_eq!(v.len(), BEACON_VALUE_LEN);
        assert_eq!(v[0], BEACON_VERSION);
        let back = AccountBeacon::decode(&v).unwrap();
        assert_eq!(back.anchors, b.anchors);
        assert_eq!(back.manifest_version, 7);
        assert_eq!(back.encode().unwrap()[..], v[..]);
    }
    let s = AccountBeaconSealed { nonce: pat(0x50), ct: boxed(0x51) };
    let v = golden("account_beacon_sealed", &s.encode());
    assert_eq!(v.len(), BEACON_SEALED_LEN);
    assert_eq!(AccountBeaconSealed::decode(&v).unwrap(), s);
    // the manifest object, smallest and largest
    for (name, o) in [("manifest_object_min", object_min()), ("manifest_object_max", object_max())] {
        let v = golden(name, &o.encode().unwrap());
        assert_eq!(ManifestObject::decode(&v).unwrap(), o, "{name}");
    }
    let max = object_max().encode().unwrap();
    assert_eq!(max.len(), 1 + 4 + MANIFEST_MAX_LEN + 1 + 8 * (4 + PREKEY_RECORD_LEN));
    assert_eq!(max.len(), 94_511, "about 94 KB, as §6.3 says");
    let sealed = ManifestObjectSealed { nonce: pat(0x52), ct: vec![0x5a; max.len() + AEAD_TAG_LEN] };
    let enc = sealed.encode().unwrap();
    assert_eq!(enc.len(), 94_551);
    assert_eq!(ManifestObjectSealed::decode(&enc).unwrap(), sealed);
    // its pieces: 14 at most, joined back whole, in any order
    let mut p = sealed.pieces().unwrap();
    assert_eq!(p.len(), ManifestObjectSealed::piece_count(enc.len()));
    assert_eq!(p.len(), 14);
    p.reverse();
    assert_eq!(ManifestObjectSealed::from_pieces(&p, 14).unwrap(), sealed);
    let small = ManifestObjectSealed { nonce: pat(0x53), ct: vec![0x5b; object_min().encode().unwrap().len() + AEAD_TAG_LEN] };
    let v = golden("manifest_object_sealed_min", &small.encode().unwrap());
    assert_eq!(v.len(), MANIFEST_OBJECT_SEALED_MIN);
    assert_eq!(small.pieces().unwrap().len(), 4);
}

#[test]
fn object_ref_and_beacon_rejections() {
    let v = oref(3).encode().unwrap().to_vec();
    assert_eq!(kind(ObjectRef::decode(&v[..64])), ErrorKind::Truncated);
    let mut x = v.clone();
    x.push(0);
    assert_eq!(kind(ObjectRef::decode(&x)), ErrorKind::TrailingBytes);
    let mut x = v.clone();
    x[..32].fill(0);
    assert_eq!(kind(ObjectRef::decode(&x)), ErrorKind::OutOfRange(Field::ObjectKey));
    for bad in [0u8, 15] {
        let mut x = v.clone();
        x[64] = bad;
        assert_eq!(kind(ObjectRef::decode(&x)), ErrorKind::OutOfRange(Field::ObjectPieces), "{bad} pieces");
    }
    assert!(ObjectRef { object_key: SecretKey32::from_bytes([0; 32]), ..oref(1) }.encode().is_err());
    assert!(oref(0).encode().is_err());

    let b = beacon(2).encode().unwrap().to_vec();
    let mut x = b.clone();
    x[0] = 2;
    assert_eq!(kind(AccountBeacon::decode(&x)), ErrorKind::UnknownVersion);
    let mut x = b.clone();
    x[1..9].fill(0);
    assert_eq!(kind(AccountBeacon::decode(&x)), ErrorKind::OutOfRange(Field::Version));
    assert!(AccountBeacon { manifest_version: 0, ..beacon(0) }.encode().is_err());
    let count = 9 + OBJECT_REF_LEN;
    let mut x = b.clone();
    x[count] = 4;
    assert_eq!(kind(AccountBeacon::decode(&x)), ErrorKind::OutOfRange(Field::AnchorCount));
    let mut x = b.clone();
    x[count + 1 + 16..count + 1 + 18].fill(0);
    assert_eq!(kind(AccountBeacon::decode(&x)), ErrorKind::OutOfRange(Field::Anchor));
    let mut x = b.clone();
    *x.last_mut().unwrap() = 1;
    assert_eq!(kind(AccountBeacon::decode(&x)), ErrorKind::PaddingNonZero);
    let mut x = b.clone();
    x[count + 1 + 2 * PRESENCE_ANCHOR_LEN] = 1; // the first byte past the two anchors
    assert_eq!(kind(AccountBeacon::decode(&x)), ErrorKind::PaddingNonZero);
    assert_eq!(kind(AccountBeacon::decode(&b[..511])), ErrorKind::Truncated);
    let mut x = b.clone();
    x.push(0);
    assert_eq!(kind(AccountBeacon::decode(&x)), ErrorKind::TrailingBytes);
    assert!(AccountBeacon { anchors: anchors(4), ..beacon(0) }.encode().is_err());
    let s = AccountBeaconSealed { nonce: pat(0x50), ct: boxed(0x51) }.encode();
    assert_eq!(kind(AccountBeaconSealed::decode(&s[..551])), ErrorKind::Truncated);
    let mut x = s.clone();
    x.push(0);
    assert_eq!(kind(AccountBeaconSealed::decode(&x)), ErrorKind::TrailingBytes);
}

#[test]
fn manifest_object_rejections() {
    let v = object_min().encode().unwrap();
    let m = manifest_min().encode().unwrap().len();
    let mut x = v.clone();
    x[0] = 2;
    assert_eq!(kind(ManifestObject::decode(&x)), ErrorKind::UnknownVersion);
    let mut x = v.clone();
    x[1..5].copy_from_slice(&((MANIFEST_MIN_LEN - 1) as u32).to_be_bytes());
    assert_eq!(kind(ManifestObject::decode(&x)), ErrorKind::OutOfRange(Field::ManifestObjectLen));
    // the count must be the manifest's devices
    let mut x = v.clone();
    x[5 + m] = 2;
    assert_eq!(kind(ManifestObject::decode(&x)), ErrorKind::OutOfRange(Field::DeviceCount));
    // each record is a whole prekey record
    let mut x = v.clone();
    x[6 + m..10 + m].copy_from_slice(&((PREKEY_RECORD_LEN - 1) as u32).to_be_bytes());
    assert_eq!(kind(ManifestObject::decode(&x)), ErrorKind::OutOfRange(Field::ManifestObjectLen));
    // a record for another device, or in another order
    let mut x = v.clone();
    x[12 + m] ^= 1; // the record's device_id, after suite and fmt
    assert_eq!(kind(ManifestObject::decode(&x)), ErrorKind::OutOfRange(Field::Device));
    let mut o = object_max();
    o.prekeys.swap(0, 1);
    assert_eq!(o.encode().unwrap_err().kind, ErrorKind::OutOfRange(Field::Device));
    let mut o = object_max();
    o.prekeys.pop();
    assert_eq!(o.encode().unwrap_err().kind, ErrorKind::OutOfRange(Field::DeviceCount));
    // trailing bytes, truncation, a manifest that does not parse
    let mut x = v.clone();
    x.push(0);
    assert_eq!(kind(ManifestObject::decode(&x)), ErrorKind::TrailingBytes);
    assert!(ManifestObject::decode(&v[..v.len() - 1]).is_err());
    let mut x = v.clone();
    x[5] = 0x7f; // the manifest's suite byte
    assert!(ManifestObject::decode(&x).is_err());

    // the sealed object: its size range, and pieces that must match the ObjectRef
    let ok = ManifestObjectSealed { nonce: pat(1), ct: vec![1; MANIFEST_OBJECT_SEALED_MIN - XNONCE_LEN] };
    assert!(ok.encode().is_ok());
    let short = ManifestObjectSealed { nonce: pat(1), ct: vec![1; MANIFEST_OBJECT_SEALED_MIN - XNONCE_LEN - 1] };
    assert_eq!(short.encode().unwrap_err().kind, ErrorKind::OutOfRange(Field::ManifestObjectLen));
    let long = ManifestObjectSealed { nonce: pat(1), ct: vec![1; MANIFEST_OBJECT_MAX - XNONCE_LEN + 1] };
    assert_eq!(long.encode().unwrap_err().kind, ErrorKind::OutOfRange(Field::ManifestObjectLen));
    assert_eq!(kind(ManifestObjectSealed::decode(&vec![0; MANIFEST_OBJECT_MAX + 1])), ErrorKind::OutOfRange(Field::ManifestObjectLen));
    let p = ok.pieces().unwrap();
    assert_eq!(kind(ManifestObjectSealed::from_pieces(&p, 5)), ErrorKind::OutOfRange(Field::ObjectPieces));
    assert!(ManifestObjectSealed::from_pieces(&p[..3], 4).is_err(), "a missing piece");
    // pieces of a backup-sized blob are refused here
    let big = BackupPiece::split(&vec![2; MANIFEST_OBJECT_MAX + 8_000]).unwrap();
    assert!(ManifestObjectSealed::from_pieces(&big, big[0].count).is_err());
}

#[test]
fn decoders_never_panic_on_noise() {
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    for len in [0usize, 1, 64, 65, 66, 511, 512, 513, 552, 1000, 30_000] {
        for _ in 0..50 {
            let v: Vec<u8> = (0..len)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    (x >> 32) as u8
                })
                .collect();
            let _ = ObjectRef::decode(&v);
            let _ = AccountBeacon::decode(&v);
            let _ = AccountBeaconSealed::decode(&v);
            let _ = ManifestObject::decode(&v);
            let _ = ManifestObjectSealed::decode(&v);
        }
    }
}

#[test]
fn debug_hides_the_object_key() {
    let s = format!("{:?}", beacon(1));
    assert!(s.contains("ObjectRef { piece_count"), "the key and hash are left out: {s}");
    assert!(!s.contains(&format!("{:?}", pat::<32>(0x31))));
}

#[test]
fn reintro_notice() {
    assert_eq!(REINTRO_NOTICE_PLAIN_LEN, 224);
    assert_eq!(REINTRO_NOTICE_LEN, 266);
    // the plaintext, with no anchors and with three, is always the same size
    for (name, n) in [("reintro_notice_plain_min", 0u8), ("reintro_notice_plain_max", 3)] {
        let p = ReintroNoticePlain { manifest_version: 9, object: oref(2), anchors: anchors(n) };
        let v = golden(name, &p.encode().unwrap());
        assert_eq!(v.len(), REINTRO_NOTICE_PLAIN_LEN);
        let back = ReintroNoticePlain::decode(&v).unwrap();
        assert_eq!(back.manifest_version, 9);
        assert_eq!(back.anchors, p.anchors);
        assert_eq!(back.encode().unwrap()[..], v[..]);
    }
    let good = ReintroNoticePlain { manifest_version: 9, object: oref(2), anchors: anchors(1) }.encode().unwrap().to_vec();
    assert_eq!(kind(ReintroNoticePlain { manifest_version: 0, object: oref(2), anchors: vec![] }.encode()), ErrorKind::OutOfRange(Field::Version));
    let mut x = good.clone();
    x[..8].fill(0);
    assert_eq!(kind(ReintroNoticePlain::decode(&x)), ErrorKind::OutOfRange(Field::Version));
    let mut x = good.clone();
    x[8..40].fill(0);
    assert_eq!(kind(ReintroNoticePlain::decode(&x)), ErrorKind::OutOfRange(Field::ObjectKey));
    let mut x = good.clone();
    x[8 + 64] = 0;
    assert_eq!(kind(ReintroNoticePlain::decode(&x)), ErrorKind::OutOfRange(Field::ObjectPieces));
    let mut x = good.clone();
    x[8 + OBJECT_REF_LEN] = 4;
    assert_eq!(kind(ReintroNoticePlain::decode(&x)), ErrorKind::OutOfRange(Field::AnchorCount));
    let mut x = good.clone();
    x[REINTRO_NOTICE_PLAIN_LEN - 1] = 1;
    assert_eq!(kind(ReintroNoticePlain::decode(&x)), ErrorKind::PaddingNonZero);
    assert_eq!(kind(ReintroNoticePlain::decode(&good[1..])), ErrorKind::Truncated);
    let mut x = good.clone();
    x.push(0);
    assert_eq!(kind(ReintroNoticePlain::decode(&x)), ErrorKind::TrailingBytes);

    // the sealed notice
    let n = ReintroNotice { nonce: pat(0x60), ct: boxed(0x61) };
    let v = golden("reintro_notice", &n.encode());
    assert_eq!(v.len(), REINTRO_NOTICE_LEN);
    assert_eq!(v[..2], [SUITE_V2, REINTRO_NOTICE_VERSION]);
    assert_eq!(ReintroNotice::decode(&v).unwrap(), n);
    let mut x = v.clone();
    x[0] = 1;
    assert_eq!(kind(ReintroNotice::decode(&x)), ErrorKind::UnknownSuite);
    // `ver = 0x01`, the retired `Reintroduce`, is refused
    let mut x = v.clone();
    x[1] = 0x01;
    assert_eq!(kind(ReintroNotice::decode(&x)), ErrorKind::UnknownVersion);
    assert_eq!(kind(ReintroNotice::decode(&v[..v.len() - 1])), ErrorKind::Truncated);
    let mut x = v.clone();
    x.push(0);
    assert_eq!(kind(ReintroNotice::decode(&x)), ErrorKind::TrailingBytes);

    // the AD binds both accounts and the direction
    let ad = golden("reintro_notice_ad", &reintro_notice_ad(&pat(1), &pat(2)));
    assert_eq!(ad[..2], [0x02, 0x02]);
    assert_ne!(ad[..], reintro_notice_ad(&pat(2), &pat(1))[..]);

    // it travels as exactly one fragment with obj 0x04
    use hp_wire::session::{Envelope, Fragment};
    let mut data = [0u8; FRAGMENT_DATA_LEN];
    data[..v.len()].copy_from_slice(&v);
    let f = Fragment { obj: 0x04, object_id: pat(1), index: 0, count: 1, total_len: v.len() as u16, data: Box::new(data) };
    let env = Envelope::Fragment(f.clone()).encode().unwrap();
    assert!(Envelope::decode(&env).is_ok());
    let two = Fragment { count: 2, total_len: (FRAGMENT_DATA_LEN + 1) as u16, data: boxed(2), ..f.clone() };
    let e2 = Envelope::Fragment(two).encode();
    assert!(e2.is_err() || Envelope::decode(&e2.unwrap()).is_err());
    let e5 = Envelope::Fragment(Fragment { obj: 0x05, ..f }).encode();
    assert!(e5.is_err() || Envelope::decode(&e5.unwrap()).is_err());
}
