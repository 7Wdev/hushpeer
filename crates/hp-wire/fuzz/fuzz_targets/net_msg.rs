#![no_main]
// first byte: msg_type; the rest: the message body. A decoded message re-encodes to the same
// bytes; unknown types decode to None. Covers every net message, `InvitePunch` (0x12, M4 §15.28),
// `AskClient`, `ClientReply` and `FetchPiece` (0x13 to 0x15, M5a §6.3) included; `make_seeds.py` seeds it with each type's golden vector.
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Some((&ty, rest)) = data.split_first() else { return };
    if let Ok(Some(m)) = hp_wire::net::NetMsg::decode(ty, rest) {
        assert_eq!(m.msg_type(), ty);
        assert_eq!(m.encode().unwrap(), rest);
    }
    if let Ok(p) = hp_wire::net::NetPart::decode(data) {
        assert_eq!(p.encode().unwrap(), data);
    }
});
