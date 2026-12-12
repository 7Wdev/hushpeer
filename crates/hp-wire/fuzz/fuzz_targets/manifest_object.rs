#![no_main]
use hp_wire::beacon::{ManifestObject, ManifestObjectSealed};
use hp_wire::consts::{MANIFEST_OBJECT_MAX, MANIFEST_OBJECT_PIECES_MAX};

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(o) = ManifestObject::decode(data) {
        assert_eq!(o.prekeys.len(), o.manifest.devices.len());
        for (d, p) in o.manifest.devices.iter().zip(&o.prekeys) {
            assert_eq!(d.device_id, p.device_id);
        }
        assert_eq!(o.encode().expect("re-encode"), data);
    }
    if let Ok(s) = ManifestObjectSealed::decode(data) {
        assert!(data.len() <= MANIFEST_OBJECT_MAX);
        assert_eq!(s.encode().expect("re-encode"), data);
        let p = s.pieces().expect("pieces");
        assert!(p.len() <= MANIFEST_OBJECT_PIECES_MAX);
        let count = p[0].count;
        assert_eq!(ManifestObjectSealed::from_pieces(&p, count).expect("join"), s);
    }
});
