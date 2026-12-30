#![no_main]
// M5b layouts §6: a group in the backup. What decodes encodes to the same bytes.
use hp_wire::group_records::GroupBackup;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(x) = GroupBackup::decode(data) {
        assert_eq!(x.encode().expect("re-encode")[..], data[..]);
    }
});
