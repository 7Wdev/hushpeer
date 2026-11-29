#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(b) = hp_wire::VaultBlob::decode(data) {
        assert_eq!(b.encode(), data);
    }
});
