#![no_main]
// M5b layouts §5.4: a message between two linked members, its type first. What decodes encodes to the
// same bytes.
use hp_wire::group::GroupLinkMsg;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Some((t, body)) = data.split_first() else { return };
    if let Ok(x) = GroupLinkMsg::decode(*t, body) {
        assert_eq!(x.encode().expect("re-encode")[..], body[..]);
    }
});
