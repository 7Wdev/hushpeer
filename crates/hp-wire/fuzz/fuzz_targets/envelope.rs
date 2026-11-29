#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(e) = hp_wire::session::Envelope::decode(data) {
        assert_eq!(&e.encode().unwrap()[..], data);
    }
});
