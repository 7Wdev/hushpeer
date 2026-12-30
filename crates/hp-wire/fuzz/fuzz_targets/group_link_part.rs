#![no_main]
// M5b layouts §5.4: the parts of messages between two linked members, each with 2 bytes of length
// before it, through the reassembly. A part that decodes encodes to the same bytes.
use hp_wire::group::{GroupLinkPart, GroupLinkReassembly};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(x) = GroupLinkPart::decode(data) {
        assert_eq!(x.encode().expect("re-encode")[..], data[..]);
    }
    let (mut rest, mut r) = (data, GroupLinkReassembly::default());
    while let Some((n, more)) = rest.split_first_chunk::<2>() {
        let (one, more) = more.split_at(usize::from(u16::from_be_bytes(*n)).min(more.len()));
        rest = more;
        let Ok(p) = GroupLinkPart::decode(one) else { return };
        if r.push(p).is_err() {
            return;
        }
    }
});
