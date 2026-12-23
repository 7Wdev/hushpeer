#![no_main]
// M5a §4.6, §7.4: the body of a control frame on `CHANNEL_PAIR`. A decoded frame has the one
// allowed length and re-encodes to the same bytes.
use hp_wire::pair::PairFrame;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(f) = PairFrame::decode(data) {
        assert_eq!(data.len(), hp_wire::consts::PAIR_FRAME_LEN);
        assert_eq!(f.encode(), data);
    }
});
