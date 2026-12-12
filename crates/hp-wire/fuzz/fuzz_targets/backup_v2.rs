#![no_main]
// M5a §6.2: the account-state backup, version 2, before sealing. A decoded backup re-encodes to
// the same bytes, padding included, and its order (§6.1) is in range.
use hp_wire::backup::AccountBackupV2;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(b) = AccountBackupV2::decode(data) {
        assert_eq!(&b.encode().unwrap()[..], data);
        assert_eq!(b.padded_len(), data.len());
        assert!(b.seq >= 1 && b.seq < hp_wire::consts::SYNC_COUNTER_MAX && b.seq_device != [0; 16]);
    }
});
