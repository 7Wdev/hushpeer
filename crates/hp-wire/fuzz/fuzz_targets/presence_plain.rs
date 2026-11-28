#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(p) = hp_wire::PresencePlain::decode(data) {
        assert_eq!(&p.encode().expect("re-encode")[..], data);
    }
});
