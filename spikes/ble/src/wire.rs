//! The spike's own frames: 512 B like HLD §7.1's S frame, so the numbers are those of the real
//! frame size. Nothing here is a format of hushpeer. `android/.../Wire.java` is the same in Java.
//!
//! `magic (4) ‖ type (1) ‖ 0 (1) ‖ stream (2) ‖ seq (4) ‖ arg (4) ‖ body (492) ‖ crc32 (4)`,
//! integers big-endian.

pub const FRAME: usize = 512;
pub const HEAD: usize = 16;
pub const BODY: usize = FRAME - HEAD - 4;
const MAGIC: [u8; 4] = *b"HPS2";

pub const HELLO: u8 = 1;
pub const PING: u8 = 2;
pub const PONG: u8 = 3;
/// Three frames there, three back: the first two messages of an HLink (HLD §7.1).
pub const SHAPE: u8 = 4;
pub const SHAPE_BACK: u8 = 5;
/// "Send me data for `arg` ms on stream `stream`."
pub const GO: u8 = 6;
pub const DATA: u8 = 7;
/// `seq` is the number of DATA frames that were sent.
pub const END: u8 = 8;
pub const RESULT: u8 = 9;
pub const BYE: u8 = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub kind: u8,
    pub stream: u16,
    pub seq: u32,
    pub arg: u32,
    /// The start of the body; the rest is filler.
    pub body: Vec<u8>,
}

impl Frame {
    pub fn new(kind: u8, stream: u16, seq: u32, arg: u32) -> Self {
        Self { kind, stream, seq, arg, body: Vec::new() }
    }

    pub fn encode(&self) -> [u8; FRAME] {
        let mut out = [0u8; FRAME];
        out[..4].copy_from_slice(&MAGIC);
        out[4] = self.kind;
        out[6..8].copy_from_slice(&self.stream.to_be_bytes());
        out[8..12].copy_from_slice(&self.seq.to_be_bytes());
        out[12..16].copy_from_slice(&self.arg.to_be_bytes());
        // Filler that looks random, as sealed frames do, in case a radio ever compresses.
        let mut x = self.seq.wrapping_mul(0x9E37_79B9) | 1;
        for b in &mut out[HEAD..HEAD + BODY] {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            *b = x as u8;
        }
        let n = self.body.len().min(BODY);
        out[HEAD..HEAD + n].copy_from_slice(&self.body[..n]);
        let crc = crc32(&out[..FRAME - 4]);
        out[FRAME - 4..].copy_from_slice(&crc.to_be_bytes());
        out
    }

    fn decode(raw: &[u8]) -> Option<Self> {
        if raw.len() != FRAME || raw[..4] != MAGIC {
            return None;
        }
        if crc32(&raw[..FRAME - 4]) != be32(&raw[FRAME - 4..]) {
            return None;
        }
        Some(Self {
            kind: raw[4],
            stream: u16::from_be_bytes([raw[6], raw[7]]),
            seq: be32(&raw[8..]),
            arg: be32(&raw[12..]),
            body: raw[HEAD..HEAD + BODY].to_vec(),
        })
    }
}

pub fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// CRC-32 as in zip, the one of `java.util.zip.CRC32`.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// Puts frames together again from whatever pieces the radio brings. A piece that got lost costs
/// the frame it was in: the search goes on byte by byte until a frame checks out again.
#[derive(Default)]
pub struct Deframer {
    buf: Vec<u8>,
    /// Bytes that belonged to no whole frame.
    pub skipped: u64,
}

impl Deframer {
    pub fn push(&mut self, piece: &[u8]) -> Vec<Frame> {
        self.buf.extend_from_slice(piece);
        let mut out = Vec::new();
        let mut at = 0;
        while self.buf.len() - at >= FRAME {
            match Frame::decode(&self.buf[at..at + FRAME]) {
                Some(f) => {
                    out.push(f);
                    at += FRAME;
                }
                None => {
                    at += 1;
                    self.skipped += 1;
                }
            }
        }
        self.buf.drain(..at);
        out
    }
}

/// The 8 B of service data (HLD §7.1), with what the test needs in place of the real hash:
/// `run (4) ‖ slot (2) ‖ psm (1) ‖ check (1)`. `run` is random at each start and `slot` counts
/// the changes, so a watcher can tell a device whose address and data both changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tag {
    pub run: u32,
    pub slot: u16,
    /// The L2CAP channel number, 0 for none. LE gives 0x80 to 0xFF.
    pub psm: u8,
}

impl Tag {
    pub const LEN: usize = 8;

    pub fn encode(self) -> [u8; Self::LEN] {
        let r = self.run.to_be_bytes();
        let s = self.slot.to_be_bytes();
        let mut out = [r[0], r[1], r[2], r[3], s[0], s[1], self.psm, 0];
        out[7] = out[..7].iter().fold(0x5A, |a, b| a.rotate_left(1) ^ b);
        out
    }

    pub fn decode(raw: &[u8]) -> Option<Self> {
        if raw.len() != Self::LEN {
            return None;
        }
        let t = Self { run: be32(raw), slot: u16::from_be_bytes([raw[4], raw[5]]), psm: raw[6] };
        (t.encode() == raw).then_some(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_is_the_one_of_zip() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn frames_come_back_from_pieces_of_any_size() {
        for piece in [20, 182, 244, 495, 509, 512, 700] {
            let mut d = Deframer::default();
            let all: Vec<u8> = (0..40).flat_map(|i| Frame::new(DATA, 7, i, 9).encode()).collect();
            let got: Vec<Frame> = all.chunks(piece).flat_map(|c| d.push(c)).collect();
            assert_eq!(got.iter().map(|f| f.seq).collect::<Vec<_>>(), (0..40).collect::<Vec<_>>());
            assert_eq!(d.skipped, 0);
        }
    }

    #[test]
    fn a_lost_piece_costs_only_the_frames_it_was_in() {
        let mut d = Deframer::default();
        let all: Vec<u8> = (0..20).flat_map(|i| Frame::new(DATA, 1, i, 0).encode()).collect();
        let got: Vec<u32> = all
            .chunks(244)
            .enumerate()
            .filter(|(i, _)| *i != 10)
            .flat_map(|(_, c)| d.push(c))
            .map(|f| f.seq)
            .collect();
        // Piece 10 is bytes 2440..2684: the end of frame 4 and the start of frame 5.
        let want: Vec<u32> = (0..20).filter(|i| *i != 4 && *i != 5).collect();
        assert_eq!(got, want);
        assert_eq!(d.skipped, 2 * 512 - 244);
    }

    #[test]
    fn a_changed_byte_never_passes() {
        let good = Frame::new(DATA, 1, 2, 3).encode();
        for i in 0..FRAME {
            let mut bad = good;
            bad[i] ^= 0x10;
            assert!(Frame::decode(&bad).is_none(), "byte {i}");
        }
    }

    #[test]
    fn a_tag_of_somebody_else_is_no_tag() {
        let t = Tag { run: 0xDEAD_BEEF, slot: 3, psm: 0x81 };
        assert_eq!(Tag::decode(&t.encode()), Some(t));
        assert_eq!(Tag::decode(&[0; 8]), None);
        assert_eq!(Tag::decode(&t.encode()[..7]), None);
        let mut other = t.encode();
        other[2] ^= 1;
        assert_eq!(Tag::decode(&other), None);
    }
}
