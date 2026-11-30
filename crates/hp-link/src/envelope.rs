//! The masked envelope (M3 spec §2.4.3, V2): every UDP datagram on a QUIC link is exactly
//! `QUIC_DATAGRAM_LEN` bytes,
//!
//! ```text
//! mlen (2) = u16_be(L) ⊕ S[0..2]  ‖  packet (L)  ‖  pad (1250 − L) = S[2 .. 2 + 1250 − L]
//! S = BLAKE3-XOF keyed(k, packet[0..20])
//! ```
//!
//! so that neither the length field nor the padding shows the QUIC packet's length. Pure functions.

use hp_crypto::{derive_key, keyed_xof, labels::LINK_MASK_PUBLIC, SecretBytes};
use hp_wire::consts::{QUIC_DATAGRAM_LEN, QUIC_MTU};

/// Smallest QUIC packet (RFC 9001 §5.4.2: header protection samples 16 B starting 4 B after the
/// packet number, so 1 + 4 + 16).
pub const MIN_PACKET: usize = 21;
/// Bytes of the packet that key the stream.
pub const SAMPLE: usize = 20;
/// Pad bytes the receiver checks.
pub const CHECK: usize = 16;

/// A 32-byte mask key (one per direction; or the public handshake key).
pub type MaskKey = SecretBytes<32>;

/// The public key of the handshake phase.
pub fn public_key() -> MaskKey {
    derive_key::<32>(&LINK_MASK_PUBLIC, b"")
}

#[derive(Debug, PartialEq, Eq)]
pub enum EnvelopeError {
    /// The packet is shorter than 21 B or longer than the MTU.
    PacketLength(usize),
}

/// Wraps `packet` into a 1 252 B envelope.
pub fn mask(key: &MaskKey, packet: &[u8], out: &mut [u8; QUIC_DATAGRAM_LEN]) -> Result<(), EnvelopeError> {
    let l = packet.len();
    if !(MIN_PACKET..=QUIC_MTU).contains(&l) {
        return Err(EnvelopeError::PacketLength(l));
    }
    let pad = QUIC_MTU - l;
    let mut s = [0u8; 2 + QUIC_MTU];
    keyed_xof(key, &packet[..SAMPLE], &mut s[..2 + pad]);
    let lb = (l as u16).to_be_bytes();
    out[0] = lb[0] ^ s[0];
    out[1] = lb[1] ^ s[1];
    out[2..2 + l].copy_from_slice(packet);
    out[2 + l..].copy_from_slice(&s[2..2 + pad]);
    Ok(())
}

/// Opens an envelope under `key`: the packet length `L` if the key is right, else `None`.
/// Accepts iff `21 ≤ L ≤ 1250` and the first `min(16, 1250 − L)` pad bytes match the stream.
pub fn unmask(key: &MaskKey, d: &[u8]) -> Option<usize> {
    if d.len() != QUIC_DATAGRAM_LEN {
        return None;
    }
    let mut s = [0u8; 2 + CHECK];
    keyed_xof(key, &d[2..2 + SAMPLE], &mut s);
    let l = usize::from(u16::from_be_bytes([d[0] ^ s[0], d[1] ^ s[1]]));
    if !(MIN_PACKET..=QUIC_MTU).contains(&l) {
        return None;
    }
    let check = CHECK.min(QUIC_MTU - l);
    let pad = d.get(2 + l..2 + l + check)?;
    // a branch-free comparison: timing reveals at most accept/reject, which the sender's next
    // behaviour reveals anyway
    let ok: bool = subtle_eq(pad, &s[2..2 + check]);
    ok.then_some(l)
}

fn subtle_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(b: u8) -> MaskKey {
        SecretBytes::from_array([b; 32])
    }

    #[test]
    fn round_trip_every_length() {
        let k = key(7);
        let mut out = [0u8; QUIC_DATAGRAM_LEN];
        for l in MIN_PACKET..=QUIC_MTU {
            let p: Vec<u8> = (0..l).map(|i| (i * 31 + l) as u8).collect();
            mask(&k, &p, &mut out).unwrap();
            assert_eq!(unmask(&k, &out), Some(l), "len {l}");
            assert_eq!(&out[2..2 + l], &p[..]);
        }
    }

    #[test]
    fn rejections() {
        let k = key(7);
        let mut out = [0u8; QUIC_DATAGRAM_LEN];
        assert_eq!(mask(&k, &[0u8; 20], &mut out), Err(EnvelopeError::PacketLength(20)));
        assert_eq!(mask(&k, &[0u8; QUIC_MTU + 1], &mut out), Err(EnvelopeError::PacketLength(QUIC_MTU + 1)));
        let p = [9u8; 100];
        mask(&k, &p, &mut out).unwrap();
        // wrong key
        assert_eq!(unmask(&key(8), &out), None);
        // other sizes
        assert_eq!(unmask(&k, &out[..QUIC_DATAGRAM_LEN - 1]), None);
        // a flipped pad byte
        let mut bad = out;
        bad[2 + 100 + 3] ^= 1;
        assert_eq!(unmask(&k, &bad), None);
        // a flipped length byte
        let mut bad = out;
        bad[1] ^= 1;
        assert_eq!(unmask(&k, &bad), None);
    }

    #[test]
    fn wrong_key_essentially_never_passes() {
        // 20 000 envelopes of random-ish lengths under key A, opened under key B
        let (a, b) = (key(1), key(2));
        let mut out = [0u8; QUIC_DATAGRAM_LEN];
        let mut passes = 0;
        for i in 0..20_000usize {
            let l = MIN_PACKET + (i * 7919) % (QUIC_MTU - MIN_PACKET);
            let p: Vec<u8> = (0..l).map(|j| (j ^ i) as u8).collect();
            mask(&a, &p, &mut out).unwrap();
            if unmask(&b, &out).is_some() {
                passes += 1;
            }
        }
        assert_eq!(passes, 0);
    }
}
