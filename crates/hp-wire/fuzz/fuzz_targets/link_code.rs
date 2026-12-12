#![no_main]
// M5a §2.1: the link code, as bytes and as text. A decoded code re-encodes to the same bytes or
// text; `make_seeds.py` seeds it with `devlink_link_code.hex` and `.txt`.
use hp_wire::devlink::LinkCode;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(c) = LinkCode::decode(data) {
        assert_eq!(&c.encode().unwrap()[..], data);
    }
    if let Ok(text) = core::str::from_utf8(data) {
        if let Ok(c) = LinkCode::from_text(text) {
            assert_eq!(&c.to_text().unwrap()[..], text);
        }
    }
});
