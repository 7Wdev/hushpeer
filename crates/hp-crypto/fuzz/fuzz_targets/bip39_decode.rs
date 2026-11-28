#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Ok(text) = core::str::from_utf8(data) else { return };
    if let Ok(seed) = hp_crypto::seed_from_mnemonic(text) {
        // Canonical re-encoding decodes to the same seed.
        let m = hp_crypto::mnemonic_from_seed(&seed);
        let again = hp_crypto::seed_from_mnemonic(m.expose_secret()).expect("round trip");
        assert_eq!(again.expose_secret(), seed.expose_secret());
    }
});
