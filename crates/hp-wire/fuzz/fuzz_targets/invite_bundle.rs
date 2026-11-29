#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(b) = hp_wire::InviteBundle::decode(data) {
        assert_eq!(b.encode().expect("re-encode"), data);
    }
});
