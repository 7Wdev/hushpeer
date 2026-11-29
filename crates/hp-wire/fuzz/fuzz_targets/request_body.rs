#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    // First byte selects the invite kind; the rest is the body.
    let Some((&k, rest)) = data.split_first() else { return };
    let kind = if k & 1 == 0 { hp_wire::InviteKind::SingleUse } else { hp_wire::InviteKind::Reusable };
    if let Ok(b) = hp_wire::RequestBody::decode(rest, kind) {
        assert_eq!(b.encode(kind).expect("re-encode"), rest);
    }
});
