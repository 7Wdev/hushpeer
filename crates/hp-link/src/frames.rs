//! The frame stream of a link (M3 spec §2.5, V4): `FRAME_M`-byte records sent back to back on one
//! QUIC stream, each an `FRAME_M_PLAIN`-byte plaintext sealed with the direction's counter AEAD.
//! Pure functions, so the stream decoder can be fuzzed without QUIC (`link_frame_stream`).

use hp_crypto::CounterAead;
use hp_wire::consts::{FRAME_M, FRAME_M_PLAIN};

/// Seals one plaintext frame into a stream record.
pub fn seal_frame(aead: &mut CounterAead, plain: &[u8]) -> Option<[u8; FRAME_M]> {
    if plain.len() != FRAME_M_PLAIN {
        return None;
    }
    let mut buf = [0u8; FRAME_M];
    buf[..FRAME_M_PLAIN].copy_from_slice(plain);
    let (_, tag) = aead.seal(&[], &mut buf[..FRAME_M_PLAIN]).ok()?;
    buf[FRAME_M_PLAIN..].copy_from_slice(&tag);
    Some(buf)
}

/// Opens the next record of the stream; `counter` is the number of records opened before it, and
/// advances only on success. `None` means the link must close (`FRAME_ERROR`).
pub fn open_frame(aead: &CounterAead, counter: &mut u64, rec: &[u8; FRAME_M]) -> Option<Box<[u8; FRAME_M_PLAIN]>> {
    let mut tag = [0u8; 16];
    tag.copy_from_slice(&rec[FRAME_M_PLAIN..]);
    let mut plain = Box::new([0u8; FRAME_M_PLAIN]);
    plain.copy_from_slice(&rec[..FRAME_M_PLAIN]);
    aead.open(*counter, &[], &mut plain[..], &tag).ok()?;
    *counter += 1;
    Some(plain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hp_crypto::SecretBytes;

    #[test]
    fn records_open_in_order_only() {
        let k = || SecretBytes::from_array([7u8; 32]);
        let (mut tx, rx) = (CounterAead::new(k()), CounterAead::new(k()));
        let a = seal_frame(&mut tx, &[1u8; FRAME_M_PLAIN]).unwrap();
        let b = seal_frame(&mut tx, &[2u8; FRAME_M_PLAIN]).unwrap();
        let mut n = 0;
        // out of order: refused, and the counter does not move
        assert!(open_frame(&rx, &mut n, &b).is_none());
        assert_eq!(n, 0);
        assert_eq!(open_frame(&rx, &mut n, &a).unwrap()[0], 1);
        assert_eq!(open_frame(&rx, &mut n, &b).unwrap()[0], 2);
        // a replay is refused
        assert!(open_frame(&rx, &mut n, &a).is_none());
        // a flipped bit is refused
        let mut c = seal_frame(&mut tx, &[3u8; FRAME_M_PLAIN]).unwrap();
        c[5] ^= 1;
        assert!(open_frame(&rx, &mut n, &c).is_none());
        assert!(seal_frame(&mut tx, &[0u8; 10]).is_none());
    }
}
