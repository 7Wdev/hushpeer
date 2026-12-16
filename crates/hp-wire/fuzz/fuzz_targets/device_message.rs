#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(m) = hp_wire::session::DeviceMessage::decode(data) {
        assert_eq!(m.encode().unwrap().as_slice(), data);
    }
});
