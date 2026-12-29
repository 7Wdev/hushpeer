//! The live reintroduction handshake of M5a Q9 (docs/spec/M5a-devices-mailboxes.md §6.3, §7.4):
//! the messages of channel [`CHANNEL_REINTRO`].
//!
//! The part header is the route channel's (channel, `msg_type`, `msg_seq`, part, parts), as on
//! the net and device-link channels; the message type is carried only by the part header, and
//! every body starts with `REINTRO_LINK_VERSION`. A wrong size, an unknown type or an unknown
//! `ver` is an error, and the receiver ends the handshake on that link with no answer.
//!
//! | type | name | way | body after `ver` |
//! |---|---|---|---|
//! | `0x01` | `Hello` | R → C | `nonce_R (16) ‖ probe (16)` |
//! | `0x02` | `Proof` | C → R | `nonce_C (16) ‖ mac_C (32)` |
//! | `0x03` | `Offer` | R → C | `mac_R (32) ‖ ObjectRef (65)` |
//! | `0x04` | `Answer` | C → R | `mac_A (32) ‖ setup_len (4) ‖ setup` |
//!
//! `setup` is empty (C already has a session with R's device) or one contact-mode M1b setup
//! message (`SETUP_CONTACT_LEN`), checked here in full. The keyed hashes are computed and checked
//! (in constant time) by `hp-identity`; this module checks layout only. `Offer` carries the
//! object key, so every encoding is wiped on drop.

use zeroize::Zeroizing;

use crate::beacon::ObjectRef;
use crate::codec::Reader;
use crate::consts::{FRAME_M_CAP, OBJECT_REF_LEN, REINTRO_LINK_VERSION, REINTRO_MSG_MAX, REINTRO_NONCE_LEN, REINTRO_PROBE_LEN, SETUP_CONTACT_LEN};
use crate::error::{ErrorKind, Field, Result, WireError};
use crate::route::PART_HEADER_LEN;
use crate::session::{SetupMessage, SetupMode};

/// The reintroduction channel of link-control frames.
pub const CHANNEL_REINTRO: u8 = 0x04;

pub mod msg_type {
    pub const HELLO: u8 = 0x01;
    pub const PROOF: u8 = 0x02;
    pub const OFFER: u8 = 0x03;
    pub const ANSWER: u8 = 0x04;
}

/// A message of channel `CHANNEL_REINTRO`. `Debug` prints only the type (and whether an
/// `Answer` carries a setup): a nonce, probe or MAC in a log could link a handshake.
pub enum ReintroMsg {
    /// R → C: `nonce_R ‖ probe`.
    Hello { nonce_r: [u8; REINTRO_NONCE_LEN], probe: [u8; REINTRO_PROBE_LEN] },
    /// C → R: `nonce_C ‖ mac_C`.
    Proof { nonce_c: [u8; REINTRO_NONCE_LEN], mac_c: [u8; 32] },
    /// R → C: `mac_R ‖ ObjectRef`.
    Offer { mac_r: [u8; 32], object: ObjectRef },
    /// C → R: `mac_A ‖ setup_len ‖ setup`; `None` means C already has a session.
    Answer { mac_a: [u8; 32], setup: Option<Box<SetupMessage>> },
}

impl core::fmt::Debug for ReintroMsg {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Hello { .. } => f.write_str("ReintroHello"),
            Self::Proof { .. } => f.write_str("ReintroProof"),
            Self::Offer { .. } => f.write_str("ReintroOffer"),
            Self::Answer { setup, .. } => f.debug_struct("ReintroAnswer").field("setup", &setup.is_some()).finish(),
        }
    }
}

impl ReintroMsg {
    pub fn msg_type(&self) -> u8 {
        use msg_type::*;
        match self {
            Self::Hello { .. } => HELLO,
            Self::Proof { .. } => PROOF,
            Self::Offer { .. } => OFFER,
            Self::Answer { .. } => ANSWER,
        }
    }

    /// The body: `REINTRO_LINK_VERSION ‖ fields`. Wiped on drop (an `Offer` holds a key).
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        let cap = match self {
            Self::Answer { setup: Some(_), .. } => REINTRO_MSG_MAX,
            _ => 1 + 32 + OBJECT_REF_LEN,
        };
        let mut v = Zeroizing::new(Vec::with_capacity(cap));
        v.push(REINTRO_LINK_VERSION);
        match self {
            Self::Hello { nonce_r, probe } => {
                v.extend_from_slice(nonce_r);
                v.extend_from_slice(probe);
            }
            Self::Proof { nonce_c, mac_c } => {
                v.extend_from_slice(nonce_c);
                v.extend_from_slice(mac_c);
            }
            Self::Offer { mac_r, object } => {
                v.extend_from_slice(mac_r);
                object.put(&mut v, 33)?;
            }
            Self::Answer { mac_a, setup } => {
                v.extend_from_slice(mac_a);
                match setup {
                    None => v.extend_from_slice(&0u32.to_be_bytes()),
                    Some(s) => {
                        if s.mode != SetupMode::Contact {
                            return Err(WireError::new(ErrorKind::OutOfRange(Field::Kind), 37));
                        }
                        let b = s.encode()?;
                        v.extend_from_slice(&(b.len() as u32).to_be_bytes());
                        v.extend_from_slice(&b);
                    }
                }
            }
        }
        Ok(v)
    }

    /// Decodes a body of type `msg_type`. An unknown type is an error.
    pub fn decode(msg_type: u8, data: &[u8]) -> Result<Self> {
        use msg_type::*;
        if !(HELLO..=ANSWER).contains(&msg_type) {
            return Err(WireError::new(ErrorKind::UnknownType, 0));
        }
        if data.len() > REINTRO_MSG_MAX {
            return Err(WireError::new(ErrorKind::TrailingBytes, REINTRO_MSG_MAX));
        }
        let mut r = Reader::new(data);
        if r.u8()? != REINTRO_LINK_VERSION {
            return Err(WireError::new(ErrorKind::UnknownVersion, 0));
        }
        let m = match msg_type {
            HELLO => Self::Hello { nonce_r: *r.array()?, probe: *r.array()? },
            PROOF => Self::Proof { nonce_c: *r.array()?, mac_c: *r.array()? },
            OFFER => Self::Offer { mac_r: *r.array()?, object: ObjectRef::get(&mut r)? },
            _ => {
                let mac_a = *r.array()?;
                let at = r.offset();
                let setup = match r.u32()? as usize {
                    0 => None,
                    SETUP_CONTACT_LEN => {
                        let b = r.bytes(SETUP_CONTACT_LEN)?;
                        let s = SetupMessage::decode(b).map_err(|e| WireError::new(e.kind, e.offset + at + 4))?;
                        if s.mode != SetupMode::Contact {
                            return Err(WireError::new(ErrorKind::OutOfRange(Field::Kind), at + 4 + 2));
                        }
                        Some(Box::new(s))
                    }
                    _ => return Err(WireError::new(ErrorKind::OutOfRange(Field::SetupLen), at)),
                };
                Self::Answer { mac_a, setup }
            }
        };
        r.finish()?;
        Ok(m)
    }
}

// ------------------------------------------------------------------------------ carriage

/// The most parts a message of this channel has: an `Answer` with a setup, in M frames. Every other
/// message is one part.
pub const REINTRO_PARTS_MAX: u16 = REINTRO_MSG_MAX.div_ceil(FRAME_M_CAP - PART_HEADER_LEN) as u16;

fn bad_part(at: usize) -> WireError {
    WireError::new(ErrorKind::OutOfRange(Field::ReintroPart), at)
}

/// One part of a message, the body of a link-control frame (the header of `RoutePart`, channel
/// [`CHANNEL_REINTRO`]). Wiped on drop: an `Offer` holds a key. `Debug` prints no data.
pub struct ReintroPart {
    pub msg_type: u8,
    pub msg_seq: u16,
    pub part: u16,
    pub parts: u16,
    pub data: Zeroizing<Vec<u8>>,
}

impl core::fmt::Debug for ReintroPart {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "ReintroPart(type {:#04x}, {} of {}, {} B)", self.msg_type, self.part, self.parts, self.data.len())
    }
}

impl ReintroPart {
    /// Whether a message of `msg_type` may have `parts` parts, and this number is one of them.
    fn fits(msg_type: u8, part: u16, parts: u16) -> bool {
        let most = if msg_type == msg_type::ANSWER { REINTRO_PARTS_MAX } else { 1 };
        (1..=most).contains(&parts) && part < parts
    }

    /// Whether `part` of `parts` may hold `len` bytes: every one but the last is full, so a message
    /// has one way to be cut (M5a §7.4).
    fn filled(part: u16, parts: u16, len: usize) -> bool {
        const FULL: usize = FRAME_M_CAP - PART_HEADER_LEN;
        if part + 1 < parts { len == FULL } else { (1..=FULL).contains(&len) }
    }

    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        if !Self::fits(self.msg_type, self.part, self.parts) || !Self::filled(self.part, self.parts, self.data.len()) {
            return Err(bad_part(4));
        }
        let mut v = Zeroizing::new(Vec::with_capacity(PART_HEADER_LEN + self.data.len()));
        v.push(CHANNEL_REINTRO);
        v.push(self.msg_type);
        v.extend_from_slice(&self.msg_seq.to_be_bytes());
        v.extend_from_slice(&self.part.to_be_bytes());
        v.extend_from_slice(&self.parts.to_be_bytes());
        v.extend_from_slice(&self.data);
        Ok(v)
    }

    pub fn decode(body: &[u8]) -> Result<Self> {
        let mut r = Reader::new(body);
        if r.u8()? != CHANNEL_REINTRO {
            return Err(bad_part(0));
        }
        let msg_type = r.u8()?;
        if !(msg_type::HELLO..=msg_type::ANSWER).contains(&msg_type) {
            return Err(WireError::new(ErrorKind::UnknownType, 1));
        }
        let (msg_seq, part, parts) = (r.u16()?, r.u16()?, r.u16()?);
        if !Self::fits(msg_type, part, parts) {
            return Err(bad_part(4));
        }
        let data = Zeroizing::new(r.bytes(r.remaining())?.to_vec());
        if !Self::filled(part, parts, data.len()) {
            return Err(bad_part(PART_HEADER_LEN));
        }
        Ok(Self { msg_type, msg_seq, part, parts, data })
    }
}

/// Splits a message body ([`ReintroMsg::encode`]) of type `msg_type` into parts for M frames.
pub fn split(msg_type: u8, body: &[u8], msg_seq: u16) -> Result<Vec<ReintroPart>> {
    let chunks: Vec<&[u8]> = body.chunks(FRAME_M_CAP - PART_HEADER_LEN).collect();
    let parts = u16::try_from(chunks.len()).map_err(|_| bad_part(0))?;
    if parts == 0 || !ReintroPart::fits(msg_type, 0, parts) {
        return Err(bad_part(0));
    }
    Ok((0u16..).zip(chunks).map(|(part, c)| ReintroPart { msg_type, msg_seq, part, parts, data: Zeroizing::new(c.to_vec()) }).collect())
}

/// Puts one message together: its parts come in order, and it holds at most `REINTRO_MSG_MAX`
/// bytes. `msg_seq` counts one direction's messages; here it only says which parts belong together.
/// The messages of one part are complete as they come. An error ends the handshake on the link.
#[derive(Default)]
pub struct ReintroReassembly {
    pending: Option<Pending>,
}

/// A message whose first `got` of `parts` parts are here.
struct Pending {
    msg_type: u8,
    msg_seq: u16,
    parts: u16,
    got: u16,
    data: Zeroizing<Vec<u8>>,
}

impl ReintroReassembly {
    /// Feeds one part. `Ok(Some((msg_type, body)))`: a whole message; `Ok(None)`: more to come.
    pub fn push(&mut self, p: ReintroPart) -> Result<Option<(u8, Zeroizing<Vec<u8>>)>> {
        // as large as it can get at once, so that no growth leaves a copy behind
        let room = if p.parts > 1 { REINTRO_MSG_MAX } else { p.data.len() };
        let first = || Pending { msg_type: p.msg_type, msg_seq: p.msg_seq, parts: p.parts, got: 0, data: Zeroizing::new(Vec::with_capacity(room)) };
        let mut m = self.pending.take().unwrap_or_else(first);
        if (p.msg_type, p.msg_seq, p.parts, p.part) != (m.msg_type, m.msg_seq, m.parts, m.got) || m.data.len() + p.data.len() > REINTRO_MSG_MAX {
            return Err(bad_part(2));
        }
        m.data.extend_from_slice(&p.data);
        m.got += 1;
        if m.got == m.parts {
            return Ok(Some((m.msg_type, m.data)));
        }
        self.pending = Some(m);
        Ok(None)
    }
}
