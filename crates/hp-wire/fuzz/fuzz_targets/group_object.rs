#![no_main]
// M5b layouts §5.1: the plaintext of a group's object. What decodes encodes to the same bytes.
use hp_wire::group::GroupObject;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(x) = GroupObject::decode(data) {
        assert_eq!(x.encode().expect("re-encode")[..], data[..]);
    }
});
