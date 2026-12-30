#![no_main]
// M5b layouts §5.2: the state for a newcomer, and more people of it. What decodes encodes to the same
// bytes.
use hp_wire::group_welcome::{decode_people, encode_people, WelcomeState};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(x) = WelcomeState::decode(data) {
        assert_eq!(x.encode().expect("re-encode")[..], data[..]);
    }
    if let Ok(x) = decode_people(data) {
        assert_eq!(encode_people(&x).expect("re-encode")[..], data[..]);
    }
});
