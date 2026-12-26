#![no_main]
// M5a §4.6, §7.4: the payload of the content `PAIR_KEY`. A decoded message re-encodes to the same
// bytes, and its time fits the store's integer.
use hp_wire::pair::PairKeyMsg;
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(m) = PairKeyMsg::decode(data) {
        let (PairKeyMsg::Give { made_ms, .. } | PairKeyMsg::Confirm { made_ms }) = &m;
        assert!(*made_ms > 0 && i64::try_from(*made_ms).is_ok());
        assert_eq!(&m.encode().unwrap()[..], data);
    }
});
