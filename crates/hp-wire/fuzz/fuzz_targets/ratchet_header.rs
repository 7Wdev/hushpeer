#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(h) = hp_wire::session::RatchetHeader::decode(data) {
        assert_eq!(&h.encode().unwrap()[..], data);
    }
});
