#![no_main]
// M5a §4.4: a `SyncDigest` body (`count ‖ (kind ‖ digest) × count`, every digest kind once, in
// order). A decoded digest re-encodes to the same bytes.
use hp_wire::sync::SyncDigest;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(d) = SyncDigest::decode(data) {
        assert_eq!(d.encode(), data);
    }
});
