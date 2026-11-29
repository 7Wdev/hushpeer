#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(s) = hp_wire::route::PositionSet::decode(data) {
        assert_eq!(s.encode(), data);
    }
});
