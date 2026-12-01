#![no_main]
//! M3 spec §10.8: arbitrary bytes as a received frame stream. Records are opened in order with a
//! fixed key until one fails (the link would close); each opened plaintext goes to the frame
//! decoder. The first input byte chooses whether genuine records (sealed from the input) are mixed
//! in, so the fuzzer also reaches the decoder past the AEAD.
use hp_crypto::{CounterAead, SecretBytes};
use hp_link::frames::{open_frame, seal_frame};
use hp_wire::consts::{FRAME_M, FRAME_M_PLAIN};
use hp_wire::{Frame, FrameSize};

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Some((&mode, rest)) = data.split_first() else { return };
    let key = || SecretBytes::from_array([0x33; 32]);
    let rx = CounterAead::new(key());
    let mut n = 0u64;
    if mode & 1 == 0 {
        // raw stream
        for rec in rest.chunks_exact(FRAME_M) {
            let rec: &[u8; FRAME_M] = rec.try_into().unwrap();
            let Some(p) = open_frame(&rx, &mut n, rec) else { break };
            let _ = Frame::decode(FrameSize::M, &p[..]);
        }
    } else {
        // genuine records carrying the input as plaintexts, the last one corrupted if mode says so
        let mut tx = CounterAead::new(key());
        let chunks: Vec<&[u8]> = rest.chunks(FRAME_M_PLAIN).collect();
        for (i, c) in chunks.iter().enumerate() {
            let mut plain = [0u8; FRAME_M_PLAIN];
            plain[..c.len()].copy_from_slice(c);
            let mut rec = seal_frame(&mut tx, &plain).unwrap();
            let corrupt = mode & 2 != 0 && i + 1 == chunks.len();
            if corrupt {
                rec[usize::from(mode) % FRAME_M] ^= 0x80;
            }
            match open_frame(&rx, &mut n, &rec) {
                Some(p) => {
                    assert!(!corrupt);
                    assert_eq!(&p[..], &plain[..]);
                    let _ = Frame::decode(FrameSize::M, &p[..]);
                }
                None => {
                    assert!(corrupt);
                    break;
                }
            }
        }
    }
});
