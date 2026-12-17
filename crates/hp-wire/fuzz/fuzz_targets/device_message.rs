#![no_main]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(m) = hp_wire::session::DeviceMessage::decode(data) {
        assert_eq!(m.encode().unwrap().as_slice(), data);
        // M5a §4.5: a forward always names the conversation and the original device, and carries
        // content
        if m.forward {
            assert!(m.conv_peer.is_some() && m.orig_device.is_some());
            assert!(matches!(m.body, hp_wire::session::DmBody::Inline(_) | hp_wire::session::DmBody::Pointer { .. }));
        }
    }
});
