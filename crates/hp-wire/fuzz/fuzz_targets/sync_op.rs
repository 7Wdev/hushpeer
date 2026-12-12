#![no_main]
// M5a §4.2, §7.4: a sync op (`ver ‖ kind ‖ counter ‖ device ‖ len ‖ body`). A decoded op
// re-encodes to the same bytes.
use hp_wire::sync::SyncOp;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(op) = SyncOp::decode(data) {
        assert_eq!(&op.encode().unwrap()[..], data);
        assert_eq!(op.encoded_len(), data.len());
    }
});
