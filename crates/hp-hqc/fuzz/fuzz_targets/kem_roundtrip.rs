#![no_main]
use hp_hqc::{CT_LEN, M_LEN, PK_LEN, SALT_LEN, SEED_LEN, decaps, encaps, keygen};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    // seed ‖ m ‖ salt ‖ index (2, big-endian) ‖ xor mask (1)
    if data.len() != SEED_LEN + M_LEN + SALT_LEN + 3 {
        return;
    }
    let (seed, rest) = data.split_at(SEED_LEN);
    let (m, rest) = rest.split_at(M_LEN);
    let (salt, rest) = rest.split_at(SALT_LEN);
    let (Ok(seed), Ok(m), Ok(salt)) =
        (<&[u8; SEED_LEN]>::try_from(seed), <&[u8; M_LEN]>::try_from(m), <&[u8; SALT_LEN]>::try_from(salt))
    else {
        return;
    };
    let pk = keygen(seed);
    // n = 17 669: the 3 bits of the last byte of s above n are clear (hp-crypto's key rule).
    assert_eq!(pk[PK_LEN - 1] & 0xE0, 0);
    let (mut ct, ss) = encaps(&pk, m, salt);
    assert_eq!(decaps(seed, &ct), ss);
    let i = usize::from(u16::from_be_bytes([rest[0], rest[1]])) % CT_LEN;
    let mask = rest[2];
    if mask != 0 {
        ct[i] ^= mask;
        let _ = decaps(seed, &ct);
    }
});
