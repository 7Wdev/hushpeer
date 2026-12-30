#![no_main]
// M5b layouts §5.1, kinds 3 and 6: a log without keys, and the keys. What decodes encodes to the same
// bytes.
use hp_wire::group_op::{decode_log, decode_proofs, encode_log, encode_proofs};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(l) = decode_log(data) {
        assert_eq!(encode_log(&l).expect("re-encode"), data);
    }
    if let Ok(p) = decode_proofs(data) {
        assert_eq!(encode_proofs(&p).expect("re-encode")[..], data[..]);
    }
});
