#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(c) = hp_wire::session::ContentObject::decode(data) {
        assert_eq!(c.encode().unwrap(), data);
        let _ = hp_wire::session::Content::parse(&c);
    }
});
