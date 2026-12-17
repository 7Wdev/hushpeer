#![no_main]
// M5a §4.4: a `SyncList` body (`kind ‖ page ‖ pages ‖ n ‖ entry × n ‖ pad`, entries strictly
// ascending, zero pad to a multiple of 64 entries). A decoded list re-encodes to the same
// bytes and is the same list again.
use hp_wire::sync::SyncList;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(l) = SyncList::decode(data) {
        let v = l.encode().unwrap();
        assert_eq!(v, data);
        assert_eq!(l.encoded_len(), data.len());
        assert_eq!(SyncList::decode(&v).unwrap(), l);
    }
});
