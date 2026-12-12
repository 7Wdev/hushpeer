#![no_main]
// M5a §7.3: the typed bodies of state and history records. Input: `list (1: even state, odd
// history) ‖ kind (1) ‖ body`. A decoded body re-encodes to the same bytes.
use hp_wire::devlink::Record;
use hp_wire::devrecord::{HistoryItem, StateItem};
use zeroize::Zeroizing;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let [list, kind, body @ ..] = data else { return };
    let rec = Record { kind: *kind, body: Zeroizing::new(body.to_vec()) };
    if list & 1 == 0 {
        if let Ok(item) = StateItem::from_record(&rec) {
            let back = item.to_record().unwrap();
            assert_eq!((back.kind, &back.body[..]), (*kind, body));
        }
    } else if let Ok(item) = HistoryItem::from_record(&rec) {
        let back = item.to_record().unwrap();
        assert_eq!((back.kind, &back.body[..]), (*kind, body));
    }
});
