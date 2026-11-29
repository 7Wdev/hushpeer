#![no_main]
// first byte: the header's piece count n; the rest: the 306 B body plaintext
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Some((&n, body)) = data.split_first() else { return };
    if let Ok((pieces, dm)) = hp_wire::session::decode_body(body, n) {
        assert_eq!(&hp_wire::session::encode_body(&pieces, &dm).unwrap()[..], body);
    }
});
