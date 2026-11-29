#![no_main]
// M1a spec §13: arbitrary bytes into the verify-and-decide path of §5.2 / §5.3, against a fixed
// stored manifest built once from a constant AIK.

use std::sync::OnceLock;

use hp_crypto::test_rng::TestRng;
use hp_crypto::{HybridSigningKey, SecretBytes};
use hp_identity::manifest::{build_manifest, decide, verify_manifest};
use hp_wire::{DeviceEntry, Manifest};

fn stored() -> &'static (Manifest, Vec<u8>) {
    static S: OnceLock<(Manifest, Vec<u8>)> = OnceLock::new();
    S.get_or_init(|| {
        let mut rng = TestRng::seeded(1);
        let aik = HybridSigningKey::from_seed(SecretBytes::from_array([7u8; 64]));
        let dev = DeviceEntry { device_id: [1; 16], dsk_pub: Box::new(*aik.verifying_key().as_bytes()), dik_pub: Box::new([0u8; 1216]), added_at: 1 };
        let bytes = build_manifest(&aik, vec![dev], vec![[2; 16]], 0, 1000, &mut rng).expect("fixture");
        (Manifest::decode(&bytes).expect("fixture"), bytes)
    })
}

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let (m, b) = stored();
    if let Ok(new) = verify_manifest(data, None) {
        let _ = decide(Some((m, b)), &new, data);
    }
});
