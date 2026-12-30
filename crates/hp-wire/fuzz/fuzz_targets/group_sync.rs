#![no_main]
// M5b layouts §6: a sync op about a group. Input: `kind (1) ‖ body`. What decodes encodes to the same
// bytes.
use hp_wire::group_records::GroupSync;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let [kind, body @ ..] = data else { return };
    if let Ok(x) = GroupSync::decode(*kind, body) {
        assert_eq!(x.encode().expect("re-encode")[..], body[..]);
    }
});
