#![no_main]
use hp_crypto::{labels, HybridSignature, HybridVerifyingKey};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    // key (1984) ‖ signature (3373) ‖ message (rest)
    if data.len() < 1984 + 3373 {
        return;
    }
    let (k, rest) = data.split_at(1984);
    let (s, msg) = rest.split_at(3373);
    let Ok(vk) = HybridVerifyingKey::from_bytes(k.try_into().unwrap()) else { return };
    let sig = HybridSignature::from_bytes(s.try_into().unwrap());
    let _ = vk.verify(&labels::SIG_PREKEY, msg, &sig);
});
