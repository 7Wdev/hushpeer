#![no_main]
use hp_wire::{Frame, FrameSize};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(f) = Frame::decode(FrameSize::S, data) {
        assert_eq!(f.encode(FrameSize::S).expect("re-encode"), data);
    }
});
