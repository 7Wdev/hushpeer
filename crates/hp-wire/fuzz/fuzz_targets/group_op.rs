#![no_main]
// M5b layouts §4: an operation, whole and without its key and signature. What decodes encodes to the
// same bytes, and what is hashed is everything before the key.
use hp_wire::group_op::{before_key, OpCore, Operation};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(c) = OpCore::decode(data) {
        assert_eq!(c.encode().expect("re-encode"), data);
    }
    let hashed = before_key(data);
    if let Ok(o) = Operation::decode(data) {
        assert_eq!(o.encode().expect("re-encode"), data);
        assert_eq!(hashed, Some(&o.core.encode().expect("re-encode")[..]));
    }
});
