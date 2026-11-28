#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(m) = hp_wire::Manifest::decode(data) {
        assert_eq!(m.encode().expect("re-encode"), data);
    }
});
