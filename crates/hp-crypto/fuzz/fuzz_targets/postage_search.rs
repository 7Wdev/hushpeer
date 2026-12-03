#![no_main]
// The lane search of postage minting (spec §15.15) counts the same leading zero bits as the
// `blake3` crate (`postage_bits`), for every nonce of a pass. Input: bundle id (16) ‖ first nonce
// (8, big-endian).
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Ok(d) = <&[u8; 24]>::try_from(data) else { return };
    let mut id = [0u8; 16];
    id.copy_from_slice(&d[..16]);
    let mut first = [0u8; 8];
    first.copy_from_slice(&d[16..]);
    let first = u64::from_be_bytes(first);
    for (i, w) in hp_crypto::postage::postage_search_words(&id, first).iter().enumerate() {
        let nonce = first.wrapping_add(i as u64).to_be_bytes();
        assert_eq!(w.swap_bytes().leading_zeros(), hp_crypto::postage_bits(&id, &nonce).min(32));
    }
});
