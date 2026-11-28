#![no_main]
use hp_wire::Invite;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Ok(text) = core::str::from_utf8(data) else { return };
    if let Ok(i) = Invite::from_qr_text(text) {
        assert_eq!(i.to_qr_text().expect("re-encode"), text);
    }
});
