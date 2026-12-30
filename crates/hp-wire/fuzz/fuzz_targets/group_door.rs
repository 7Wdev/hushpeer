#![no_main]
// M5b layouts §5.3: a door's notice, sealed and in the clear. What decodes encodes to the same bytes.
use hp_wire::group::{DoorNotice, DoorNoticePlain};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(n) = DoorNotice::decode(data) {
        assert_eq!(n.encode(), data);
    }
    if let Ok(p) = DoorNoticePlain::decode(data) {
        assert_eq!(p.encode().expect("re-encode")[..], data[..]);
    }
});
