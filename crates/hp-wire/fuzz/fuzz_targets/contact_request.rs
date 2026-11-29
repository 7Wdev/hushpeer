#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(r) = hp_wire::ContactRequest::decode(data) {
        assert_eq!(r.encode().expect("re-encode"), data);
        let _ = r.request_id().expect("id");
        let _ = r.puzzle_core().expect("core");
    }
});
