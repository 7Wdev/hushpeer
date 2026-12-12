#![no_main]
use hp_wire::beacon::{AccountBeacon, AccountBeaconSealed, ObjectRef};
use hp_wire::consts::{ANCHORS_MAX, BEACON_VALUE_LEN, MANIFEST_OBJECT_PIECES_MAX};

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(b) = AccountBeacon::decode(data) {
        assert_ne!(b.manifest_version, 0);
        assert!(b.anchors.len() <= usize::from(ANCHORS_MAX));
        assert!((1..=MANIFEST_OBJECT_PIECES_MAX).contains(&usize::from(b.object.piece_count)));
        let v = b.encode().expect("re-encode");
        assert_eq!(v.len(), BEACON_VALUE_LEN);
        assert_eq!(&v[..], data);
    }
    if let Ok(o) = ObjectRef::decode(data) {
        assert_eq!(&o.encode().expect("re-encode")[..], data);
    }
    if let Ok(s) = AccountBeaconSealed::decode(data) {
        assert_eq!(s.encode(), data);
    }
});
