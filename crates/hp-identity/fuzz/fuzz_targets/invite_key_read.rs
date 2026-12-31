#![no_main]
// M5c §3.1: the key in a link comes from a stranger. Reading never panics, whatever reads encodes
// back to the same word, and a real key with anything changed in it is none.

use hp_crypto::{test_rng::TestRng, SecretBytes};
use hp_identity::invitekey::{InviteKey, InviteKeyKind};

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Some((secret, rest)) = data.split_first_chunk::<32>() else { return };
    let Some((kind, rest)) = rest.split_first() else { return };
    let Some((change, _)) = rest.split_first_chunk::<16>() else { return };
    let secret = SecretBytes::from_array(*secret);
    if let Some(k) = InviteKey::read(&secret, change) {
        assert_eq!(k.word(&secret), *change);
    }
    let kind = if kind & 1 == 0 { InviteKeyKind::Given } else { InviteKeyKind::Public };
    let key = InviteKey::draw(kind, |_| false, &mut TestRng::from_seed(*secret.expose_secret()));
    let mut word = key.word(&secret);
    for (w, c) in word.iter_mut().zip(change) {
        *w ^= c;
    }
    assert_eq!(InviteKey::read(&secret, &word), (*change == [0; 16]).then_some(key));
});
