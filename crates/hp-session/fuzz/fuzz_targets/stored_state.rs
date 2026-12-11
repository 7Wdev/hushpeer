#![no_main]
//! Stored session-layer data (read from disk): `SessionState` (M1b §5.10) and the device blob
//! (`Device::load`). First byte selects the decoder. Any input must be handled without a panic;
//! a blob that loads must reach a fixed point after one load/save pass (map order and duplicates
//! are normalised on load, so the first pass may change the bytes).

use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_session::{state, Device};

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Some((&which, rest)) = data.split_first() else { return };
    if which % 2 == 0 {
        if let Ok(s) = state::decode(rest) {
            let once = state::encode(&s);
            let twice = state::encode(&state::decode(&once).expect("re-encoded state decodes"));
            assert_eq!(once, twice);
        }
    } else {
        let dik = || XWingSecretKey::from_seed(SecretBytes::from_array([7; 32]));
        let spk = || XwhSecretKey::from_seed(SecretBytes::from_array([7; 32]));
        if let Ok(d) = Device::load(rest, dik(), 1, spk()) {
            let once = d.save();
            let twice = Device::load(&once, dik(), 1, spk()).expect("re-saved device loads").save();
            assert_eq!(once, twice);
        }
    }
});
