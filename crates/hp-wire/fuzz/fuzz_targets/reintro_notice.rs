#![no_main]
// M5a §6.3, §7.4: a reintroduction notice. Input: `which (1: even sealed, odd plaintext) ‖ bytes`.
// A decoded value re-encodes to the same bytes.
use hp_wire::beacon::{ReintroNotice, ReintroNoticePlain};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let [which, p @ ..] = data else { return };
    if which & 1 == 0 {
        if let Ok(r) = ReintroNotice::decode(p) {
            assert_eq!(r.encode()[..], p[..]);
        }
    } else if let Ok(r) = ReintroNoticePlain::decode(p) {
        assert_ne!(r.manifest_version, 0);
        assert_eq!(r.encode().expect("re-encode")[..], p[..]);
    }
});
