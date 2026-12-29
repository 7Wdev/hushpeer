#![no_main]
// M5a §5.4, §7.4: the mailbox content payloads. Input: `ctype (1) ‖ payload`, where ctype is
// 0x16 MailboxAsk, 0x17 MailboxAnswer, 0x18 MailboxRelease, 0x19 MailboxBackup,
// 0x1A MailboxBackupRetag, 0x1C MailboxBackupHeld or 0x1E MailboxFetched. A decoded payload re-encodes to the same bytes.
use hp_wire::sync::{MailboxAnswer, MailboxAsk, MailboxBackup, MailboxBackupHeld, MailboxBackupRetag, MailboxFetched, MailboxRelease};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let [ctype, p @ ..] = data else { return };
    match ctype {
        0x16 => {
            if let Ok(m) = MailboxAsk::decode(p) {
                assert_eq!(&m.encode().unwrap()[..], p);
            }
        }
        0x17 => {
            if let Ok(m) = MailboxAnswer::decode(p) {
                assert_eq!(&m.encode().unwrap()[..], p);
            }
        }
        0x18 => {
            if let Ok(m) = MailboxRelease::decode(p) {
                assert_eq!(&m.encode().unwrap()[..], p);
            }
        }
        0x19 => {
            if let Ok(m) = MailboxBackup::decode(p) {
                assert_eq!(&m.encode().unwrap()[..], p);
            }
        }
        0x1A => {
            if let Ok(m) = MailboxBackupRetag::decode(p) {
                assert_eq!(&m.encode().unwrap()[..], p);
            }
        }
        0x1C => {
            if let Ok(m) = MailboxBackupHeld::decode(p) {
                assert_eq!(&m.encode().unwrap()[..], p);
            }
        }
        0x1E => {
            if let Ok(m) = MailboxFetched::decode(p) {
                assert_eq!(&m.encode().unwrap()[..], p);
            }
        }
        _ => {}
    }
});
