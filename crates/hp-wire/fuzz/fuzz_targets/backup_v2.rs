#![no_main]
// M5a §6.2: the account-state backup, version 2, before sealing. A decoded backup re-encodes to
// the same bytes, padding included.
use hp_wire::backup::AccountBackupV2;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(b) = AccountBackupV2::decode(data) {
        assert_eq!(&b.encode().unwrap()[..], data);
        assert_eq!(b.padded_len(), data.len());
    }
});
