#![no_main]
use hp_hqc::{CT_LEN, SEED_LEN, decaps};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if data.len() != SEED_LEN + CT_LEN {
        return;
    }
    let (s, c) = data.split_at(SEED_LEN);
    let (Ok(seed), Ok(ct)) = (<&[u8; SEED_LEN]>::try_from(s), <&[u8; CT_LEN]>::try_from(c)) else {
        return;
    };
    // Infallible and deterministic on any input.
    assert_eq!(decaps(seed, ct), decaps(seed, ct));
});
