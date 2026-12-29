#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(c) = hp_wire::session::ContentObject::decode(data) {
        assert_eq!(c.encode().unwrap(), data);
        let parsed = hp_wire::session::Content::parse(&c);
        // a reply is its target and its text, and holds nothing besides them
        if let Ok(hp_wire::session::Content::Reply { target, text }) = &parsed {
            assert_eq!(c.payload, [&target[..], text.as_bytes()].concat());
            assert!(!text.is_empty());
        }
        // M5a §4.5: `HAVE_IDS` holds 1..=40 ids and nothing else
        if let Ok(hp_wire::session::Content::HaveIds(ids)) = parsed {
            assert!((1..=hp_wire::consts::HAVE_IDS_MAX).contains(&ids.len()));
            assert_eq!(c.payload.len(), 1 + 8 * ids.len());
        }
    }
});
