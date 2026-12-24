//! The pair-key proof of own devices (docs/spec/M5a-devices-mailboxes.md §4.6, §7.4): the frame of
//! channel [`CHANNEL_PAIR`], by which two own devices recognise each other on a link, and the
//! content `PAIR_KEY` that brings the key.
//!
//! Every device sends the frame on every link, so it tells a stranger nothing: `PAIR_SLOTS` slots
//! of 16 B, a keyed hash for each own other device and random bytes for the rest. The hashes are
//! made and checked (in constant time) by `hp-identity`; this module checks layout only.

use zeroize::Zeroizing;

use crate::codec::Reader;
use crate::consts::{PAIR_FRAME_LEN, PAIR_LINK_VERSION, PAIR_SLOTS, PAIR_SLOT_LEN};
use crate::error::{ErrorKind, Field, Result, WireError};
use crate::identity::SecretKey32;

/// The pair channel of link-control frames.
pub const CHANNEL_PAIR: u8 = 0x05;

pub mod msg_type {
    pub const SLOTS: u8 = 0x01;
}

/// The one message of [`CHANNEL_PAIR`], a control frame's whole body: `channel ‖ type 01 ‖ seq (2)
/// ‖ part 0000 ‖ parts 0001 ‖ ver 01 ‖ 8 × slot (16)`, the part header being the route channel's.
/// It is always one part. `seq` is the low 16 bits of the sender's frame number on the link, as on
/// the other channels; the number itself is in the slots' hashes and is not sent.
#[derive(Clone, PartialEq, Eq)]
pub struct PairFrame {
    pub seq: u16,
    pub slots: [[u8; PAIR_SLOT_LEN]; PAIR_SLOTS],
}

/// Without the slots: in a log they could tie two frames or devices together.
impl core::fmt::Debug for PairFrame {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("PairFrame").field("seq", &self.seq).finish_non_exhaustive()
    }
}

impl PairFrame {
    pub fn encode(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(PAIR_FRAME_LEN);
        v.push(CHANNEL_PAIR);
        v.push(msg_type::SLOTS);
        v.extend_from_slice(&self.seq.to_be_bytes());
        v.extend_from_slice(&0u16.to_be_bytes());
        v.extend_from_slice(&1u16.to_be_bytes());
        v.push(PAIR_LINK_VERSION);
        for s in &self.slots {
            v.extend_from_slice(s);
        }
        v
    }

    /// Decodes a control frame's body. An error closes the link, as on the route channel.
    pub fn decode(body: &[u8]) -> Result<Self> {
        let mut r = Reader::new(body);
        if r.u8()? != CHANNEL_PAIR {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::PairChannel), 0));
        }
        if r.u8()? != msg_type::SLOTS {
            return Err(WireError::new(ErrorKind::UnknownType, 1));
        }
        let seq = r.u16()?;
        if (r.u16()?, r.u16()?) != (0, 1) {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::PairPart), 4));
        }
        if r.u8()? != PAIR_LINK_VERSION {
            return Err(WireError::new(ErrorKind::UnknownVersion, 8));
        }
        let mut slots = [[0u8; PAIR_SLOT_LEN]; PAIR_SLOTS];
        for s in slots.iter_mut() {
            *s = *r.array()?;
        }
        r.finish()?;
        Ok(Self { seq, slots })
    }
}

/// `PAIR_KEY` (0x1D), in the own conversation, straight from one own device to the other: the key
/// the two share, or its confirmation. `made_ms` names the key: it is never zero and fits the
/// store's integer.
#[derive(Debug)]
pub enum PairKeyMsg {
    /// `00 ‖ made_ms (8) ‖ key (32)`, the key not all zero.
    Give { made_ms: u64, key: SecretKey32 },
    /// `01 ‖ made_ms (8)`.
    Confirm { made_ms: u64 },
}

const GIVE: u8 = 0;
const CONFIRM: u8 = 1;

fn made(ms: u64) -> Result<u64> {
    if ms == 0 || i64::try_from(ms).is_err() {
        return Err(WireError::new(ErrorKind::OutOfRange(Field::PairMade), 1));
    }
    Ok(ms)
}

fn not_zero(k: &SecretKey32) -> Result<()> {
    if k.expose_secret() == &[0u8; 32] {
        return Err(WireError::new(ErrorKind::OutOfRange(Field::PairKey), 9));
    }
    Ok(())
}

impl PairKeyMsg {
    /// The payload. Wiped on drop (it may hold the key).
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        let mut v = Zeroizing::new(Vec::with_capacity(1 + 8 + 32));
        match self {
            Self::Give { made_ms, key } => {
                not_zero(key)?;
                v.push(GIVE);
                v.extend_from_slice(&made(*made_ms)?.to_be_bytes());
                v.extend_from_slice(key.expose_secret());
            }
            Self::Confirm { made_ms } => {
                v.push(CONFIRM);
                v.extend_from_slice(&made(*made_ms)?.to_be_bytes());
            }
        }
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        let kind = r.u8()?;
        if kind > CONFIRM {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::Kind), 0));
        }
        let made_ms = made(r.u64()?)?;
        let m = if kind == GIVE {
            let key = SecretKey32::from_bytes(*r.array()?);
            not_zero(&key)?;
            Self::Give { made_ms, key }
        } else {
            Self::Confirm { made_ms }
        };
        r.finish()?;
        Ok(m)
    }
}
