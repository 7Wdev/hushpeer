#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(a) = hp_wire::AddressKeySet::decode(data) {
        assert_eq!(a.encode().expect("re-encode")[..], data[..]);
    }
});
