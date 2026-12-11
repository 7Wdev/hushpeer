#![no_main]
use hp_crypto::params::{XWH_CIPHERTEXT_LEN, XWH_PUBLIC_KEY_LEN, XWH_SECRET_KEY_LEN};
use hp_crypto::secret::SecretBytes;
use hp_crypto::test_rng::TestRng;
use hp_crypto::{XwhCiphertext, XwhPublicKey, XwhSecretKey};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    // An arbitrary public key: parse, encode back, encapsulate.
    if let Ok(b) = <[u8; XWH_PUBLIC_KEY_LEN]>::try_from(data) {
        if let Ok(pk) = XwhPublicKey::from_bytes(&b) {
            assert_eq!(pk.as_bytes(), &b);
            let _ = pk.encapsulate(&mut TestRng::seeded(0));
        }
        return;
    }
    // Otherwise seed ‖ ct, zero-filled when short and cut when long: Decaps is infallible and
    // deterministic on any ciphertext.
    let mut buf = [0u8; XWH_SECRET_KEY_LEN + XWH_CIPHERTEXT_LEN];
    let n = data.len().min(buf.len());
    buf[..n].copy_from_slice(&data[..n]);
    let (s, c) = buf.split_at(XWH_SECRET_KEY_LEN);
    let (Some(seed), Ok(c)) = (SecretBytes::<XWH_SECRET_KEY_LEN>::from_slice(s), <[u8; XWH_CIPHERTEXT_LEN]>::try_from(c)) else {
        return;
    };
    let sk = XwhSecretKey::from_seed(seed);
    let ct = XwhCiphertext::from_bytes(&c);
    assert_eq!(sk.decapsulate(&ct).expose_secret(), sk.decapsulate(&ct).expose_secret());
    // An honest ciphertext under the same key agrees; with its first data byte's bit flipped in
    // either half, it no longer does.
    if let Ok((ct2, ss)) = sk.public_key().encapsulate(&mut TestRng::seeded(1)) {
        assert_eq!(sk.decapsulate(&ct2).expose_secret(), ss.expose_secret());
        let mut bad = *ct2.as_bytes();
        let i = data.first().map_or(0, |b| usize::from(*b)) * 21 % XWH_CIPHERTEXT_LEN;
        bad[i] ^= 1;
        assert_ne!(sk.decapsulate(&XwhCiphertext::from_bytes(&bad)).expose_secret(), ss.expose_secret());
    }
});
