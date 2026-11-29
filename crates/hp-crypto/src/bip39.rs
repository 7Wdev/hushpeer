//! BIP-39, English list, 24 words for a 32-byte seed (spec §2.12). The seed is the BIP-39
//! entropy itself; BIP-39's PBKDF2 seed stretching is not used.

use sha2::{Digest as _, Sha256};
use subtle::{Choice, ConditionallySelectable, ConstantTimeEq};
use zeroize::Zeroize;

use crate::error::CryptoError;
use crate::params::BIP39_WORDS;
use crate::secret::{SecretBytes, SecretVec};

/// `bip-0039/english.txt` from bitcoin/bips (MIT), SHA-256
/// 2f5eed53a4727b4bf8880d8f3f199efc90e58503646d9ff8eff3a2ed3b24dbda.
const LIST: &str = include_str!("bip39-english.txt");

fn words() -> impl Iterator<Item = &'static str> {
    // Tolerates CRLF checkouts.
    LIST.lines().map(|l| l.trim_end_matches('\r')).filter(|l| !l.is_empty())
}

/// The word at `index` (0..2048) of the English list, for public values such as the safety
/// code (M1a spec §10). Not constant-time: do not use it for secrets.
pub fn public_word(index: u16) -> Option<&'static str> {
    words().nth(usize::from(index))
}

/// Longest word in the English list.
const MAX_WORD: usize = 8;

fn pad(w: &str) -> [u8; MAX_WORD] {
    let mut p = [0u8; MAX_WORD];
    for (d, s) in p.iter_mut().zip(w.bytes()) {
        *d = s;
    }
    p
}

/// The word at `i`, selected by a full scan with constant-time comparisons, so the time taken
/// does not depend on the (secret) index. Returns the padded word and its length.
fn word(i: usize) -> ([u8; MAX_WORD], usize) {
    let mut out = [0u8; MAX_WORD];
    let mut len = 0u8;
    for (j, w) in words().enumerate() {
        let hit = (j as u16).ct_eq(&(i as u16));
        let p = pad(w);
        for (o, b) in out.iter_mut().zip(p) {
            o.conditional_assign(&b, hit);
        }
        len.conditional_assign(&(w.len() as u8), hit);
    }
    (out, usize::from(len))
}

/// Index of `w`, by a full scan with constant-time comparisons. Only the word's length can
/// influence timing.
fn index_of(w: &str) -> Option<usize> {
    if w.len() > MAX_WORD {
        return None;
    }
    let target = pad(w);
    let mut idx = 0u16;
    let mut found = Choice::from(0);
    for (j, x) in words().enumerate() {
        let eq = pad(x).ct_eq(&target) & (x.len() as u8).ct_eq(&(w.len() as u8));
        idx.conditional_assign(&(j as u16), eq);
        found |= eq;
    }
    if bool::from(found) { Some(usize::from(idx)) } else { None }
}

/// A mnemonic. Secret (its `SecretVec` zeroizes on drop).
pub struct Mnemonic(SecretVec);

impl zeroize::ZeroizeOnDrop for Mnemonic {}

impl core::fmt::Debug for Mnemonic {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Mnemonic(<redacted>)")
    }
}

impl Mnemonic {
    /// The words separated by single spaces.
    pub fn expose_secret(&self) -> &str {
        core::str::from_utf8(self.0.expose_secret()).unwrap_or("")
    }
    pub fn words(&self) -> impl Iterator<Item = &str> {
        self.expose_secret().split(' ')
    }
}

/// 256 bits of entropy + 8 checksum bits → 24 × 11 bits.
pub fn mnemonic_from_seed(seed: &SecretBytes<32>) -> Mnemonic {
    let mut bits = [0u8; 33];
    bits[..32].copy_from_slice(seed.expose_secret());
    bits[32] = Sha256::digest(seed.expose_secret())[0];
    let mut text = Vec::with_capacity(24 * 9);
    for i in 0..BIP39_WORDS {
        let mut idx = 0usize;
        for b in 0..11 {
            let bit = i * 11 + b;
            idx = (idx << 1) | usize::from((bits[bit / 8] >> (7 - bit % 8)) & 1);
        }
        if i > 0 {
            text.push(b' ');
        }
        let (w, l) = word(idx);
        text.extend_from_slice(&w[..l]);
    }
    bits.zeroize();
    Mnemonic(SecretVec::from_vec(text))
}

/// Exactly 24 lowercase English-list words separated by ASCII whitespace; checksum checked.
pub fn seed_from_mnemonic(text: &str) -> Result<SecretBytes<32>, CryptoError> {
    let mut bits = [0u8; 33];
    let mut n = 0usize;
    for w in text.split_ascii_whitespace() {
        if n == BIP39_WORDS {
            bits.zeroize();
            return Err(CryptoError::Bip39WrongWordCount);
        }
        let Some(idx) = index_of(w) else {
            bits.zeroize();
            return Err(CryptoError::Bip39UnknownWord);
        };
        for b in 0..11 {
            if (idx >> (10 - b)) & 1 == 1 {
                let bit = n * 11 + b;
                bits[bit / 8] |= 1 << (7 - bit % 8);
            }
        }
        n += 1;
    }
    if n != BIP39_WORDS {
        bits.zeroize();
        return Err(CryptoError::Bip39WrongWordCount);
    }
    let mut seed = [0u8; 32];
    seed.copy_from_slice(&bits[..32]);
    let ok = Sha256::digest(seed)[0] == bits[32];
    bits.zeroize();
    let out = SecretBytes::from_array(seed);
    if !ok {
        return Err(CryptoError::Bip39BadChecksum);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_is_the_published_one() {
        let v: Vec<&str> = words().collect();
        assert_eq!(v.len(), 2048);
        assert!(v.windows(2).all(|w| w[0] < w[1]), "sorted and unique");
        let joined: String = v.iter().map(|w| format!("{w}\n")).collect();
        assert_eq!(
            Sha256::digest(joined.as_bytes())[..],
            [0x2f, 0x5e, 0xed, 0x53, 0xa4, 0x72, 0x7b, 0x4b, 0xf8, 0x88, 0x0d, 0x8f, 0x3f, 0x19, 0x9e, 0xfc, 0x90, 0xe5, 0x85, 0x03, 0x64, 0x6d, 0x9f, 0xf8, 0xef, 0xf3, 0xa2, 0xed, 0x3b, 0x24, 0xdb, 0xda]
        );
    }
}
