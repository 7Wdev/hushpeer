#![no_main]
// M4 §6.6 / §15.8: the account-state backup's plaintext, as opened from a cached bundle fetched
// from the network. Strict decoding must never panic; whatever decodes, within the size the
// sealed form allows (`PLAIN_MAX`), encodes back to the same bytes with nothing left out.

use hp_identity::backup::{Backup, PLAIN_MAX};

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(b) = Backup::decode(data)
        && data.len() <= PLAIN_MAX
    {
        let (again, left_out) = b.encode();
        assert_eq!(left_out, 0, "a decoded backup within PLAIN_MAX fits again");
        assert_eq!(again, data, "decode then encode is the identity");
    }
});
