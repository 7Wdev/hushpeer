#![no_main]
// M5a §6.3, §7.4: a message of the reintroduction channel. Input: `msg_type (1) ‖ body`. A decoded
// value re-encodes to the same bytes.
use hp_wire::reintro::ReintroMsg;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let [t, body @ ..] = data else { return };
    if let Ok(m) = ReintroMsg::decode(*t, body) {
        assert_eq!(m.msg_type(), *t);
        assert_eq!(m.encode().expect("re-encode")[..], body[..]);
    }
});
