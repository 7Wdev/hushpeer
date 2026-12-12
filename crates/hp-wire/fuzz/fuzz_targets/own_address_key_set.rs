#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(a) = hp_wire::OwnAddressKeySet::decode(data) {
        assert_ne!(a.set.beacon_pub, [0u8; 32]);
        assert_eq!(a.encode().expect("re-encode")[..], data[..]);
        assert_eq!(a.set.encode().expect("public part")[..], data[..hp_wire::consts::ADDRESS_KEY_SET_LEN]);
    }
});
