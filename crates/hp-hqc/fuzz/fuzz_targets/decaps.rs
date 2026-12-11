#![no_main]
use hp_hqc::{CT_LEN, SEED_LEN, decaps};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    // seed ‖ ct; a short input is zero-filled and a long one cut, so every input is used.
    let mut buf = [0u8; SEED_LEN + CT_LEN];
    let n = data.len().min(buf.len());
    buf[..n].copy_from_slice(&data[..n]);
    let (s, c) = buf.split_at(SEED_LEN);
    let (Ok(seed), Ok(ct)) = (<&[u8; SEED_LEN]>::try_from(s), <&[u8; CT_LEN]>::try_from(c)) else {
        return;
    };
    // Infallible and deterministic on any input.
    assert_eq!(decaps(seed, ct), decaps(seed, ct));
});
