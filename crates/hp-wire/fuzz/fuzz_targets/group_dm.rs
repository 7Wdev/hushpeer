#![no_main]
// M5b layouts §2.1: a part of a group's message in a session. What decodes encodes to the same bytes.
use hp_wire::group::GroupDm;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(x) = GroupDm::decode(data) {
        assert_eq!(x.encode().expect("re-encode")[..], data[..]);
    }
});
