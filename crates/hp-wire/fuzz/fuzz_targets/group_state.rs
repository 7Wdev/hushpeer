#![no_main]
// M5b layouts §6: a state record about a group. Input: `kind (1) ‖ body`. What decodes encodes to the same
// bytes.
use hp_wire::group_records::GroupState;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let [kind, body @ ..] = data else { return };
    if let Ok(x) = GroupState::decode(*kind, body) {
        assert_eq!(x.encode().expect("re-encode")[..], body[..]);
    }
});
