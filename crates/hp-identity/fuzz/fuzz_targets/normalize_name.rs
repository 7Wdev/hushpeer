#![no_main]
// M1a spec §13: arbitrary bytes; the result is at most 64 bytes, normalises to itself, and its
// skeleton can be computed.
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let n = hp_identity::names::normalize_name(data);
    assert!(n.len() <= 64);
    assert_eq!(hp_identity::names::normalize_name(n.as_bytes()), n);
    let _ = hp_identity::names::skeleton(&n);
});
