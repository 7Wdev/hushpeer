#![no_main]
use hp_hqc::{CT_LEN, M_LEN, PK_LEN, SALT_LEN, SEED_LEN, decaps, encaps, keygen};
const HEAD: usize = SEED_LEN + M_LEN + SALT_LEN;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    // seed ‖ m ‖ salt (zero-filled when short), then any number of 3-byte patches:
    // index (2, big-endian) ‖ xor mask (1). The patches damage the honest ciphertext, from one
    // bit up to far beyond what the Reed-Muller and Reed-Solomon decoders can correct.
    let mut head = [0u8; HEAD];
    let n = data.len().min(HEAD);
    head[..n].copy_from_slice(&data[..n]);
    let (seed, rest) = head.split_at(SEED_LEN);
    let (m, salt) = rest.split_at(M_LEN);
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
    let honest = ct.clone();
    for p in data.get(HEAD..).unwrap_or(&[]).chunks_exact(3) {
        // The index spreads over the whole ciphertext: 65 536 values onto 4 433 bytes.
        let i = usize::from(u16::from_be_bytes([p[0], p[1]])) % CT_LEN;
        ct[i] ^= p[2];
    }
    let out = decaps(seed, &ct);
    // Fujisaki-Okamoto: only the honest ciphertext gives the honest secret.
    assert_eq!(out == ss, ct == honest);
});
