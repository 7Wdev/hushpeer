#![no_main]
// first byte: msg_type; the rest: the message data
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Some((&ty, rest)) = data.split_first() else { return };
    if let Ok(m) = hp_wire::route::RouteMsg::decode(ty, rest) {
        assert_eq!(m.msg_type(), ty);
        assert_eq!(m.encode().unwrap(), rest);
    }
});
