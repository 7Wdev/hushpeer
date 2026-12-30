#![no_main]
// M5b layouts §2.2: what an envelope 0x17 seals. What decodes encodes to the same bytes.
use hp_wire::group::GroupPlain;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(x) = GroupPlain::decode(data) {
        assert_eq!(x.encode().expect("re-encode")[..], data[..]);
    }
});
