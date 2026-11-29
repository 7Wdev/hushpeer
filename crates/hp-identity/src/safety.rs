//! Safety code (HLD §5.3; M1a spec §10, C3): one fingerprint per account, the pair's code is
//! both fingerprints, lower `account_id` first: 12 words or 40 digits.

use hp_crypto::labels::SAFETY_CODE;
use hp_crypto::{derive_key, public_word, SecretBytes};

/// `fp(id) = derive_key::<16>(SAFETY_CODE, id)`. Public (it is shown on screen).
pub fn fingerprint(account_id: &[u8; 32]) -> [u8; 16] {
    let k: SecretBytes<16> = derive_key(&SAFETY_CODE, account_id);
    *k.expose_secret()
}

/// Six BIP-39 words from the first 66 bits of a fingerprint, most significant bit first.
pub fn fingerprint_words(fp: &[u8; 16]) -> [&'static str; 6] {
    let v = u128::from_be_bytes(*fp);
    let mut out = [""; 6];
    for (i, w) in out.iter_mut().enumerate() {
        let idx = ((v >> (128 - 11 * (i + 1))) & 0x7FF) as u16;
        // Every index is < 2048, so the lookup cannot fail.
        *w = public_word(idx).unwrap_or("");
    }
    out
}

/// Twenty digits: `u128_be(fp) mod 10²⁰`, zero padded.
pub fn fingerprint_digits(fp: &[u8; 16]) -> String {
    format!("{:020}", u128::from_be_bytes(*fp) % 100_000_000_000_000_000_000u128)
}

/// The pair's fingerprints, lower `account_id` first.
fn ordered(a: &[u8; 32], b: &[u8; 32]) -> [[u8; 16]; 2] {
    if a <= b { [fingerprint(a), fingerprint(b)] } else { [fingerprint(b), fingerprint(a)] }
}

/// The 12-word safety code of a pair, the same whichever side computes it.
pub fn safety_words(a: &[u8; 32], b: &[u8; 32]) -> [&'static str; 12] {
    let [x, y] = ordered(a, b);
    let mut out = [""; 12];
    out[..6].copy_from_slice(&fingerprint_words(&x));
    out[6..].copy_from_slice(&fingerprint_words(&y));
    out
}

/// The 40-digit safety code of a pair, in ten groups of 4.
pub fn safety_digits(a: &[u8; 32], b: &[u8; 32]) -> String {
    let [x, y] = ordered(a, b);
    let s = format!("{}{}", fingerprint_digits(&x), fingerprint_digits(&y));
    s.as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).into_owned()).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symmetric_and_shaped() {
        let a = [1u8; 32];
        let b = [2u8; 32];
        assert_eq!(safety_words(&a, &b), safety_words(&b, &a));
        assert_eq!(safety_digits(&a, &b), safety_digits(&b, &a));
        let d = safety_digits(&a, &b);
        assert_eq!(d.len(), 40 + 9);
        assert!(d.split(' ').all(|g| g.len() == 4 && g.bytes().all(|c| c.is_ascii_digit())));
        assert!(safety_words(&a, &b).iter().all(|w| !w.is_empty()));
        assert_ne!(safety_words(&a, &b), safety_words(&a, &[3u8; 32]));
        // the first half is the lower id's fingerprint
        assert_eq!(&safety_words(&b, &a)[..6], &fingerprint_words(&fingerprint(&a))[..]);
    }

    #[test]
    fn word_bits_msb_first() {
        let mut fp = [0u8; 16];
        fp[0] = 0b0000_0000;
        fp[1] = 0b0010_0000; // index 1 for the first word (bits 0..11 = 00000000001)
        assert_eq!(fingerprint_words(&fp)[0], "ability");
        assert_eq!(fingerprint_words(&[0u8; 16]), ["abandon"; 6]);
        assert_eq!(fingerprint_digits(&[0xFF; 16]), format!("{:020}", u128::MAX % 100_000_000_000_000_000_000));
    }
}
