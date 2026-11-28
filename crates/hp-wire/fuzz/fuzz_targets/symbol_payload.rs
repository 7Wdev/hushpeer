#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(s) = hp_wire::SymbolPayload::decode(data) {
        assert_eq!(&s.encode()[..], data);
    }
});
