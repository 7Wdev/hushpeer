#![no_main]
use hp_crypto::test_rng::TestRng;
use hp_crypto::XWingPublicKey;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Ok(b) = <[u8; 1216]>::try_from(data) else { return };
    if let Ok(pk) = XWingPublicKey::from_bytes(&b) {
        assert_eq!(pk.as_bytes(), &b);
        let _ = pk.encapsulate(&mut TestRng::seeded(0));
    }
});
