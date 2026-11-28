//! Link frame plaintext (HLD §7.1, §8.3; spec §6.1). The link layer seals the plaintext with
//! ChaCha20-Poly1305 and appends the 16-byte tag; this module never sees the tag.

use crate::bundle::Bundle;
use crate::codec::{Reader, Writer};
use crate::consts::{
    BUNDLE_LEN, FRAME_HEADER_LEN, FRAME_M_CAP, FRAME_M_PLAIN, FRAME_S_CAP, FRAME_S_PLAIN, FRAME_VER,
};
use crate::error::{ErrorKind, Field, Result, WireError};

/// Frame size, fixed per link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameSize {
    /// 512 B on the wire (Bluetooth).
    S,
    /// 1024 B on the wire (everything else).
    M,
}

impl FrameSize {
    /// Body capacity.
    pub const fn cap(self) -> usize {
        match self {
            Self::S => FRAME_S_CAP,
            Self::M => FRAME_M_CAP,
        }
    }
    /// Plaintext length (`hp-wire` input and output).
    pub const fn plain_len(self) -> usize {
        match self {
            Self::S => FRAME_S_PLAIN,
            Self::M => FRAME_M_PLAIN,
        }
    }
}

const TYPE_KEEPALIVE: u8 = 0x01;
const TYPE_BUNDLES: u8 = 0x02;
const TYPE_CELL: u8 = 0x03;
const TYPE_FLOW: u8 = 0x04;
const TYPE_CONTROL: u8 = 0x05;

/// Frame body by type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Frame {
    /// Keep-alive or cover, empty body.
    KeepAlive,
    /// One bundle (S or M) or two (M only).
    Bundles(Box<Bundle>, Option<Box<Bundle>>),
    /// A circuit cell (M only), exactly `FRAME_M_CAP` bytes, opaque until M8.
    Cell(Vec<u8>),
    /// Flow data, 1..=cap bytes, opaque until M4.
    Flow(Vec<u8>),
    /// Link control, 1..=cap bytes, opaque until M3.
    Control(Vec<u8>),
}

impl Frame {
    /// Encodes the plaintext of a frame of `size`.
    pub fn encode(&self, size: FrameSize) -> Result<Vec<u8>> {
        let mut out = vec![0u8; size.plain_len()];
        let (ty, body): (u8, Vec<u8>) = match self {
            Frame::KeepAlive => (TYPE_KEEPALIVE, Vec::new()),
            Frame::Bundles(a, b) => {
                if b.is_some() && size == FrameSize::S {
                    return Err(WireError::new(ErrorKind::OutOfRange(Field::FrameLen), 3));
                }
                let mut v = a.encode().to_vec();
                if let Some(b) = b {
                    v.extend_from_slice(&b.encode());
                }
                (TYPE_BUNDLES, v)
            }
            Frame::Cell(c) => {
                if size != FrameSize::M || c.len() != FRAME_M_CAP {
                    return Err(WireError::new(ErrorKind::OutOfRange(Field::FrameLen), 3));
                }
                (TYPE_CELL, c.clone())
            }
            Frame::Flow(d) | Frame::Control(d) => {
                if d.is_empty() || d.len() > size.cap() {
                    return Err(WireError::new(ErrorKind::OutOfRange(Field::FrameLen), 3));
                }
                let ty = if matches!(self, Frame::Flow(_)) { TYPE_FLOW } else { TYPE_CONTROL };
                (ty, d.clone())
            }
        };
        let len = u16::try_from(body.len())
            .map_err(|_| WireError::new(ErrorKind::OutOfRange(Field::FrameLen), 3))?;
        let mut w = Writer::new(&mut out);
        w.u8(FRAME_VER)?;
        w.u8(ty)?;
        w.u8(0)?;
        w.u16(len)?;
        w.bytes(&body)?;
        w.zeros(size.cap() - body.len())?;
        w.finish()?;
        Ok(out)
    }

    /// Decodes the plaintext of a frame of `size`. The input must be exactly
    /// `size.plain_len()` bytes.
    pub fn decode(size: FrameSize, input: &[u8]) -> Result<Self> {
        if input.len() != size.plain_len() {
            return Err(WireError::new(ErrorKind::WrongFrameSize, 0));
        }
        let mut r = Reader::new(input);
        if r.u8()? != FRAME_VER {
            return Err(WireError::new(ErrorKind::UnknownVersion, 0));
        }
        let ty = r.u8()?;
        if r.u8()? != 0 {
            return Err(WireError::new(ErrorKind::ReservedNonZero, 2));
        }
        let len = usize::from(r.u16()?);
        if len > size.cap() {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::FrameLen), 3));
        }
        let body = r.bytes(len)?;
        r.zeros(size.cap() - len, ErrorKind::PaddingNonZero)?;
        r.finish()?;
        let bad_len = || WireError::new(ErrorKind::OutOfRange(Field::FrameLen), 3);
        let at = |e: WireError| WireError::new(e.kind, FRAME_HEADER_LEN + e.offset);
        match ty {
            TYPE_KEEPALIVE => {
                if len != 0 {
                    return Err(bad_len());
                }
                Ok(Frame::KeepAlive)
            }
            TYPE_BUNDLES => {
                let two = size == FrameSize::M && len == 2 * BUNDLE_LEN;
                if len != BUNDLE_LEN && !two {
                    return Err(bad_len());
                }
                let (first, rest) = body.split_at_checked(BUNDLE_LEN).ok_or_else(bad_len)?;
                let a = Box::new(Bundle::decode(first).map_err(at)?);
                let b = if two {
                    let b = Bundle::decode(rest)
                        .map_err(|e| WireError::new(e.kind, FRAME_HEADER_LEN + BUNDLE_LEN + e.offset))?;
                    Some(Box::new(b))
                } else {
                    None
                };
                Ok(Frame::Bundles(a, b))
            }
            TYPE_CELL => {
                if size != FrameSize::M {
                    return Err(WireError::new(ErrorKind::UnknownType, 1));
                }
                if len != FRAME_M_CAP {
                    return Err(bad_len());
                }
                Ok(Frame::Cell(body.to_vec()))
            }
            TYPE_FLOW | TYPE_CONTROL => {
                if len == 0 {
                    return Err(bad_len());
                }
                Ok(if ty == TYPE_FLOW { Frame::Flow(body.to_vec()) } else { Frame::Control(body.to_vec()) })
            }
            _ => Err(WireError::new(ErrorKind::UnknownType, 1)),
        }
    }
}
