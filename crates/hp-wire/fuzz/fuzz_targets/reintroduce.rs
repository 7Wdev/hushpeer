#![no_main]
// M5a §6.3: a reintroduction. Input: `which (1: even sealed, odd plaintext) ‖ bytes`. A decoded
// value re-encodes to the same bytes.
use hp_wire::backup::{Reintroduce, ReintroducePlain};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let [which, p @ ..] = data else { return };
    if which & 1 == 0 {
        if let Ok(r) = Reintroduce::decode(p) {
            assert_eq!(r.encode().unwrap(), p);
        }
    } else if let Ok(r) = ReintroducePlain::decode(p) {
        assert_eq!(r.encode().unwrap(), p);
    }
});
