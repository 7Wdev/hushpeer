#![no_main]
// M5a §7.2, §7.3: the plaintext inside `Sealed` (inner type, then body; state and history
// records). A decoded plaintext re-encodes to the same bytes.
use hp_wire::devlink::SealedInner;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(m) = SealedInner::decode(data) {
        assert_eq!(&m.encode().unwrap()[..], data);
    }
});
