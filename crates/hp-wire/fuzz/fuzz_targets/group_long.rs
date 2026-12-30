#![no_main]
// M5b layouts §2.3: long content. What decodes encodes to the same bytes.
use hp_wire::group::LongContent;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(x) = LongContent::decode(data) {
        assert_eq!(x.encode().expect("re-encode")[..], data[..]);
    }
});
