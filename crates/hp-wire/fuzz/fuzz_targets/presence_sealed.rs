#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(p) = hp_wire::PresenceSealed::decode(data) {
        assert_eq!(&p.encode()[..], data);
    }
});
