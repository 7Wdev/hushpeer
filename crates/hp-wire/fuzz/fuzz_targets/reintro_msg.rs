#![no_main]
// M5a §6.3, §7.4: a message of the reintroduction channel. Input: `msg_type (1) ‖ body`. A decoded
// value re-encodes to the same bytes. The same bytes as a part of the channel, too.
use hp_wire::reintro::{ReintroMsg, ReintroPart, ReintroReassembly};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(p) = ReintroPart::decode(data) {
        assert_eq!(p.encode().expect("re-encode")[..], data[..]);
        let _ = ReintroReassembly::default().push(p);
    }
    let [t, body @ ..] = data else { return };
    if let Ok(m) = ReintroMsg::decode(*t, body) {
        assert_eq!(m.msg_type(), *t);
        assert_eq!(m.encode().expect("re-encode")[..], body[..]);
    }
});
