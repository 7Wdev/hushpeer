#![no_main]
// M5b layouts §2.2, §6: an envelope 0x17, alone and as one kept for others. What decodes encodes to
// the same bytes, and its name leaves out the arc and nothing else.
use hp_wire::group::GroupEnvelope;
use hp_wire::group_records::GroupHistoryEnvelope;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(e) = GroupEnvelope::decode(data) {
        assert_eq!(e.encode().expect("re-encode")[..], data[..]);
        assert_eq!(e.without_arc()[..], [&data[..1], &data[5..]].concat());
    }
    if let Ok(h) = GroupHistoryEnvelope::decode(data) {
        assert_eq!(h.encode().expect("re-encode"), data);
    }
});
