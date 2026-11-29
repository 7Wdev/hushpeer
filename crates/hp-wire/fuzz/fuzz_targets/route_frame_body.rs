#![no_main]
// a sequence of link-control bodies, split at each 0xFF 0xFF; fed to one reassembly
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let mut r = hp_wire::route::Reassembly::default();
    for body in data.split(|&b| b == 0xFF) {
        match hp_wire::route::RoutePart::decode(body) {
            Ok(p) => {
                assert_eq!(p.encode().unwrap(), body);
                if r.push(p).is_err() {
                    return;
                }
            }
            Err(_) => return,
        }
    }
});
