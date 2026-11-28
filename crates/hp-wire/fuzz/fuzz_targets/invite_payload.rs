#![no_main]
use hp_wire::Invite;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(i) = Invite::decode_qr_payload(data) {
        assert_eq!(i.encode_qr_payload().expect("re-encode"), data);
    }
    if let Ok(i) = Invite::decode_link_payload(data) {
        assert_eq!(i.encode_link_payload().expect("re-encode"), data);
    }
});
