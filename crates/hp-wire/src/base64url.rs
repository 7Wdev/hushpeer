//! Base64url without padding (RFC 4648 §5), canonical form only (spec §6.4).

use crate::error::{ErrorKind, Result, WireError};

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn value(c: u8) -> Option<u32> {
    match c {
        b'A'..=b'Z' => Some(u32::from(c - b'A')),
        b'a'..=b'z' => Some(u32::from(c - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(c - b'0') + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    }
}

fn sym(v: u32) -> char {
    char::from(ALPHABET.get((v & 63) as usize).copied().unwrap_or(b'A'))
}

pub fn encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let mut n = 0u32;
        for (i, &b) in chunk.iter().enumerate() {
            n |= u32::from(b) << (16 - 8 * i);
        }
        let chars = chunk.len() + 1;
        for i in 0..chars {
            out.push(sym(n >> (18 - 6 * i)));
        }
    }
    out
}

/// Rejects characters outside the alphabet, `=`, a length of 1 mod 4, and non-zero unused
/// trailing bits. `offset` is added to error positions.
pub fn decode(text: &[u8], offset: usize) -> Result<Vec<u8>> {
    let bad = |i: usize| WireError::new(ErrorKind::BadBase64, offset + i);
    if text.len() % 4 == 1 {
        return Err(bad(text.len()));
    }
    let mut out = Vec::with_capacity(text.len() / 4 * 3 + 2);
    for (ci, chunk) in text.chunks(4).enumerate() {
        let base = ci * 4;
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n |= value(c).ok_or(bad(base + i))? << (18 - 6 * i);
        }
        let bytes = chunk.len() - 1;
        // Bits beyond the last whole byte must be zero (canonical encoding).
        let used_bits = 8 * bytes;
        let mask = (1u32 << (24 - used_bits)) - 1;
        if n & mask != 0 {
            return Err(bad(base + chunk.len() - 1));
        }
        for i in 0..bytes {
            out.push((n >> (16 - 8 * i)) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc4648_vectors() {
        // RFC 4648 §10, without padding.
        for (plain, enc) in [("", ""), ("f", "Zg"), ("fo", "Zm8"), ("foo", "Zm9v"), ("foob", "Zm9vYg"), ("fooba", "Zm9vYmE"), ("foobar", "Zm9vYmFy")] {
            assert_eq!(encode(plain.as_bytes()), enc);
            assert_eq!(decode(enc.as_bytes(), 0).unwrap(), plain.as_bytes());
        }
        assert_eq!(encode(&[0xfb, 0xff]), "-_8");
    }

    #[test]
    fn rejects_non_canonical() {
        assert!(decode(b"Zg==", 0).is_err());
        assert!(decode(b"Z", 0).is_err());
        assert!(decode(b"Zh", 0).is_err()); // trailing bits
        assert!(decode(b"Zm9", 0).is_err()); // trailing bits
        assert!(decode(b"Zm+v", 0).is_err()); // standard alphabet
        assert!(decode(b"Zm/v", 0).is_err());
    }
}
