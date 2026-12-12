#![no_main]
// M5a §6.1: one piece of a sealed backup (`ver ‖ index ‖ count ‖ data`). A decoded piece
// re-encodes to the same bytes, and a lone piece joins only when it is the whole backup.
use hp_wire::backup::BackupPiece;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(p) = BackupPiece::decode(data) {
        assert_eq!(p.encode().unwrap(), data);
        let joined = BackupPiece::join(std::slice::from_ref(&p));
        assert_eq!(joined.is_ok(), p.count == 1);
        if let Ok(j) = joined {
            assert_eq!(BackupPiece::split(&j).unwrap(), vec![p]);
        }
    }
});
