#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(f) = hp_wire::VaultFile::decode(data) {
        assert_eq!(f.encode().expect("re-encode"), data);
    }
});
