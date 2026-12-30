#![no_main]
// M5b layouts §3: a control object. Input: `content type (1) ‖ payload`. What decodes encodes to the same
// bytes.
use hp_wire::group::GroupControl;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let [kind, body @ ..] = data else { return };
    if let Ok(x) = GroupControl::decode(*kind, body) {
        assert_eq!(x.encode().expect("re-encode")[..], body[..]);
    }
});
