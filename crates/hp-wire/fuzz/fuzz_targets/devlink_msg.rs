#![no_main]
// M5a §7.2: first byte msg_type, the rest the message body. A decoded message re-encodes to the
// same bytes; every input is also tried as a device-link part.
use hp_wire::devlink::{DevlinkMsg, DevlinkPart};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(p) = DevlinkPart::decode(data) {
        assert_eq!(p.encode().unwrap(), data);
    }
    let Some((&ty, rest)) = data.split_first() else { return };
    if let Ok(m) = DevlinkMsg::decode(ty, rest) {
        assert_eq!(m.msg_type(), ty);
        assert_eq!(m.encode().unwrap(), rest);
        assert_eq!(m.transcript_bytes().unwrap(), data);
    }
});
