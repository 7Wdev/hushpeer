#![no_main]
// M5c layouts §2, §3, §5: the list of marks, a device's marks, the notice of a block, and the unblock
// object, sealed and plain. The first byte says which. What decodes encodes to the same bytes.
use hp_wire::block::{BlockNotice, MarkList, Marks, UnblockPlain, UnblockSealed};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Some((which, data)) = data.split_first() else { return };
    match which % 5 {
        0 => {
            if let Ok(l) = MarkList::decode(data) {
                assert_eq!(l.encode(), data);
                assert!(l.marks().windows(2).all(|w| w[0] < w[1]));
            }
        }
        1 => {
            if let Ok(m) = Marks::decode(data) {
                assert_eq!(m.encode(), data);
            }
        }
        2 => {
            if let Ok(n) = BlockNotice::decode(data) {
                assert_eq!(&n.encode().unwrap()[..], data);
            }
        }
        3 => {
            if let Ok(p) = UnblockPlain::decode(data) {
                assert_eq!(&p.encode().unwrap()[..], data);
            }
        }
        _ => {
            if let Ok(s) = UnblockSealed::decode(data) {
                assert_eq!(s.encode(), data);
            }
        }
    }
});
