//! The net channel (M4 spec §5): link-control frames with channel `CHANNEL_NET`, carrying the
//! anchor, punch, relay and probe messages. The part header is the route channel's (channel,
//! `msg_type`, `msg_seq`, part, parts); every message body starts with `NET_VERSION`.
//!
//! Endpoints are M0's `Endpoint` (16 B address, IPv4 as IPv4-mapped, ‖ port: 18 B). The spec
//! table said "family u8 ‖ 16 B ‖ port = 19 B"; M0's type is used as it is (correction, C2).
//!
//! Unknown message types decode to `None` (ignored, §5); a malformed known type is an error,
//! which closes the link (M3 rule).

use crate::codec::Reader;
use crate::consts::{INVITE_BUNDLE_MAX, NET_VERSION, PUNCH_SEALED_LEN, REGISTER_MAX, ROUTE_MSG_PARTS_MAX};
use crate::endpoint::Endpoint;
use crate::error::{ErrorKind, Field, Result, WireError};
use crate::route::PART_HEADER_LEN;

fn oor(f: Field, at: usize) -> WireError {
    WireError::new(ErrorKind::OutOfRange(f), at)
}

/// The net channel of link-control frames.
pub const CHANNEL_NET: u8 = 0x02;

pub mod msg_type {
    pub const RELAY_HELLO: u8 = 0x01;
    pub const REGISTER: u8 = 0x02;
    pub const REGISTERED: u8 = 0x03;
    pub const UNREGISTER: u8 = 0x04;
    pub const CACHE_BUNDLE: u8 = 0x05;
    pub const FETCH_BUNDLE: u8 = 0x06;
    pub const BUNDLE_REPLY: u8 = 0x07;
    pub const DROP_BUNDLE: u8 = 0x08;
    pub const PUNCH_REQUEST: u8 = 0x09;
    pub const PUNCH_FORWARD: u8 = 0x0A;
    pub const RELAY_OPEN: u8 = 0x0B;
    pub const RELAY_INCOMING: u8 = 0x0C;
    pub const RELAY_ACCEPT: u8 = 0x0D;
    pub const RELAY_CLOSE: u8 = 0x0E;
    pub const PROBE_REQUEST: u8 = 0x0F;
    pub const PROBE_ASK: u8 = 0x10;
    pub const PROBE_DONE: u8 = 0x11;
    pub const INVITE_PUNCH: u8 = 0x12;
    pub const ASK_CLIENT: u8 = 0x13;
    pub const CLIENT_REPLY: u8 = 0x14;
    pub const FETCH_PIECE: u8 = 0x15;
    pub const TAKE_THERE: u8 = 0x16;
    pub const FETCH_THERE: u8 = 0x17;
    pub const THERE: u8 = 0x18;
}

/// `RelayHello` caps (bit 0 metered, bit 1 data relay, bit 2 holding).
pub const CAP_METERED: u8 = 1;
pub const CAP_DATA_RELAY: u8 = 2;
pub const CAP_HOLDING: u8 = 4;
/// `Register` flags.
pub const REG_RESERVED_INVITE_TAG: u8 = 1;
pub const REG_INVITE_BUNDLE_FOLLOWS: u8 = 2;
/// The anchor announces the tag as one whose client is away, whether it is there or not.
pub const REG_HELD: u8 = 4;
const REG_FLAGS: u8 = REG_RESERVED_INVITE_TAG | REG_INVITE_BUNDLE_FOLLOWS | REG_HELD;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayHello {
    pub relay_key: [u8; 32],
    pub week: u32,
    pub pow_nonce: u64,
    pub caps: u8,
    pub rate_cap_kbit: u32,
    /// Ed25519(`relay_key`, `LABEL_RELAY_HELLO` ‖ link `node_key` ‖ week).
    pub sig: [u8; 64],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegisterItem {
    pub tag: [u8; 8],
    /// Unix minutes; 0 = the anchor's default.
    pub hold_until_min: u32,
    pub flags: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegStatus {
    Ok = 0,
    QuotaFull = 1,
    Refused = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegisteredItem {
    pub tag: [u8; 8],
    pub status: RegStatus,
    pub hold_until_min: u32,
}

/// M4 §6.1, *Senders*: what came of a client's errand. It says where the anchor got to and never that
/// anything arrived: whoever is announced under a tag may take a bundle and say nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThereStatus {
    /// Handed to a relay that takes bundles for the tag, or this anchor serves the tag itself.
    Brought = 0,
    /// The lookups are over, and nobody is announced under the tag.
    Nobody = 1,
    /// Somebody is announced or named, but wasn't reached; or the anchor has no room for it now.
    NotNow = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    Done = 0,
    Refused = 1,
    Cap = 2,
    Gone = 3,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetMsg {
    RelayHello(Box<RelayHello>),
    Register(Vec<RegisterItem>),
    Registered(Vec<RegisteredItem>),
    Unregister(Vec<[u8; 8]>),
    CacheBundle { invite_tag: [u8; 8], bundle: Vec<u8> },
    FetchBundle { invite_tag: [u8; 8] },
    BundleReply { invite_tag: [u8; 8], bundle: Option<Vec<u8>> },
    DropBundle { invite_tag: [u8; 8] },
    PunchRequest { target: [u8; 32], sealed: Box<[u8; PUNCH_SEALED_LEN]> },
    PunchForward { observed: Endpoint, sealed: Box<[u8; PUNCH_SEALED_LEN]> },
    RelayOpen { circuit_id: u32, target: [u8; 32] },
    RelayIncoming { circuit_id: u32 },
    RelayAccept { circuit_id: u32 },
    RelayClose { circuit_id: u32, reason: CloseReason },
    ProbeRequest { nonce: [u8; 16], target: Endpoint },
    ProbeAsk { nonce: [u8; 16], target: Endpoint },
    ProbeDone { nonce: [u8; 16], sent: u8 },
    /// M4 §15.28: a joiner's punch request for the inviter of the single-use invite whose tag is
    /// `invite_tag`, sent to an anchor that serves the tag; `sealed` as in `PunchRequest`, under
    /// the invite's punch key. The anchor forwards it as `PunchForward`.
    InvitePunch { invite_tag: [u8; 8], sealed: Box<[u8; PUNCH_SEALED_LEN]> },
    /// M5a §6.3: an anchor passes on to its client what somebody asked it for (`FetchBundle`).
    /// `ask` stands for the asker, whom the client learns nothing else about: whoever asks again
    /// has the same number, and no two have one at the same client.
    AskClient { ask: u32, tag: [u8; 8] },
    /// M5a §6.3: the client's answer, which the anchor passes back as a `BundleReply`.
    ClientReply { ask: u32, tag: [u8; 8], bundle: Option<Vec<u8>> },
    /// M5a §6.3: asks for a further piece of the backup whose first piece the other end gave under
    /// `first`; answered as a `FetchBundle` is.
    FetchPiece { first: [u8; 8], tag: [u8; 8] },
    /// M4 §6.1: a sender has its own anchor look up the anchors of these recipient tags, go there
    /// and hand over what it holds for them. The sender itself goes to nobody it doesn't know.
    /// `answer`: it wants to hear what came of each (`There`); otherwise there is no answer.
    TakeThere { answer: bool, tags: Vec<[u8; 8]> },
    /// M4 §6.1: a client has its own anchor fetch the piece under `tag` from the relay at `relay` whose
    /// link key is `node_key`. The answer is that relay's (`BundleReply`), or `There` if it wasn't asked.
    FetchThere { relay: Endpoint, node_key: [u8; 32], tag: [u8; 8] },
    /// M4 §6.1: what came of a client's `TakeThere` and `FetchThere`.
    There(Vec<([u8; 8], ThereStatus)>),
}

fn put_endpoint(v: &mut Vec<u8>, e: &Endpoint) {
    v.extend_from_slice(&e.addr);
    v.extend_from_slice(&e.port.to_be_bytes());
}

fn get_endpoint(r: &mut Reader<'_>) -> Result<Endpoint> {
    let addr = *r.array::<16>()?;
    let port = r.u16()?;
    Ok(Endpoint { addr, port })
}

/// `found` u8, and then, if there is one, `len` u16 and the bundle.
fn put_found(v: &mut Vec<u8>, bundle: Option<&[u8]>) -> Result<()> {
    let Some(b) = bundle else {
        v.push(0);
        return Ok(());
    };
    if b.is_empty() || b.len() > INVITE_BUNDLE_MAX {
        return Err(oor(Field::NetLen, v.len() + 1));
    }
    v.push(1);
    v.extend_from_slice(&(b.len() as u16).to_be_bytes());
    v.extend_from_slice(b);
    Ok(())
}

fn get_found(r: &mut Reader<'_>) -> Result<Option<Vec<u8>>> {
    let at = r.offset();
    match r.u8()? {
        0 => Ok(None),
        1 => {
            let at = r.offset();
            let len = usize::from(r.u16()?);
            if len == 0 || len > INVITE_BUNDLE_MAX {
                return Err(oor(Field::NetLen, at));
            }
            Ok(Some(r.bytes(len)?.to_vec()))
        }
        _ => Err(oor(Field::NetStatus, at)),
    }
}

impl NetMsg {
    pub fn msg_type(&self) -> u8 {
        use msg_type::*;
        match self {
            Self::RelayHello(_) => RELAY_HELLO,
            Self::Register(_) => REGISTER,
            Self::Registered(_) => REGISTERED,
            Self::Unregister(_) => UNREGISTER,
            Self::CacheBundle { .. } => CACHE_BUNDLE,
            Self::FetchBundle { .. } => FETCH_BUNDLE,
            Self::BundleReply { .. } => BUNDLE_REPLY,
            Self::DropBundle { .. } => DROP_BUNDLE,
            Self::PunchRequest { .. } => PUNCH_REQUEST,
            Self::InvitePunch { .. } => INVITE_PUNCH,
            Self::AskClient { .. } => ASK_CLIENT,
            Self::ClientReply { .. } => CLIENT_REPLY,
            Self::FetchPiece { .. } => FETCH_PIECE,
            Self::PunchForward { .. } => PUNCH_FORWARD,
            Self::RelayOpen { .. } => RELAY_OPEN,
            Self::RelayIncoming { .. } => RELAY_INCOMING,
            Self::RelayAccept { .. } => RELAY_ACCEPT,
            Self::RelayClose { .. } => RELAY_CLOSE,
            Self::ProbeRequest { .. } => PROBE_REQUEST,
            Self::ProbeAsk { .. } => PROBE_ASK,
            Self::ProbeDone { .. } => PROBE_DONE,
            Self::TakeThere { .. } => TAKE_THERE,
            Self::FetchThere { .. } => FETCH_THERE,
            Self::There(_) => THERE,
        }
    }

    /// The message body (after the part header): `NET_VERSION` ‖ fields.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut v = vec![NET_VERSION];
        let count = |n: usize| if n == 0 || n > REGISTER_MAX as usize { Err(oor(Field::NetCount, 1)) } else { Ok(n as u8) };
        match self {
            Self::RelayHello(h) => {
                if h.caps & !(CAP_METERED | CAP_DATA_RELAY | CAP_HOLDING) != 0 {
                    return Err(WireError::new(ErrorKind::ReservedNonZero, 45));
                }
                v.extend_from_slice(&h.relay_key);
                v.extend_from_slice(&h.week.to_be_bytes());
                v.extend_from_slice(&h.pow_nonce.to_be_bytes());
                v.push(h.caps);
                v.extend_from_slice(&h.rate_cap_kbit.to_be_bytes());
                v.extend_from_slice(&h.sig);
            }
            Self::Register(items) => {
                v.push(count(items.len())?);
                for i in items {
                    if i.flags & !REG_FLAGS != 0 {
                        return Err(WireError::new(ErrorKind::ReservedNonZero, v.len() + 12));
                    }
                    v.extend_from_slice(&i.tag);
                    v.extend_from_slice(&i.hold_until_min.to_be_bytes());
                    v.push(i.flags);
                }
            }
            Self::Registered(items) => {
                v.push(count(items.len())?);
                for i in items {
                    v.extend_from_slice(&i.tag);
                    v.push(i.status as u8);
                    v.extend_from_slice(&i.hold_until_min.to_be_bytes());
                }
            }
            Self::Unregister(tags) => {
                v.push(count(tags.len())?);
                for t in tags {
                    v.extend_from_slice(t);
                }
            }
            Self::TakeThere { answer, tags } => {
                v.push(count(tags.len())?);
                v.push(u8::from(*answer));
                for t in tags {
                    v.extend_from_slice(t);
                }
            }
            Self::FetchThere { relay, node_key, tag } => {
                put_endpoint(&mut v, relay);
                v.extend_from_slice(node_key);
                v.extend_from_slice(tag);
            }
            Self::There(items) => {
                v.push(count(items.len())?);
                for (t, s) in items {
                    v.extend_from_slice(t);
                    v.push(*s as u8);
                }
            }
            Self::CacheBundle { invite_tag, bundle } => {
                if bundle.is_empty() || bundle.len() > INVITE_BUNDLE_MAX {
                    return Err(oor(Field::NetLen, 9));
                }
                v.extend_from_slice(invite_tag);
                v.extend_from_slice(&(bundle.len() as u16).to_be_bytes());
                v.extend_from_slice(bundle);
            }
            Self::FetchBundle { invite_tag } | Self::DropBundle { invite_tag } => v.extend_from_slice(invite_tag),
            Self::BundleReply { invite_tag, bundle } => {
                v.extend_from_slice(invite_tag);
                put_found(&mut v, bundle.as_deref())?;
            }
            Self::AskClient { ask, tag } => {
                v.extend_from_slice(&ask.to_be_bytes());
                v.extend_from_slice(tag);
            }
            Self::FetchPiece { first, tag } => {
                v.extend_from_slice(first);
                v.extend_from_slice(tag);
            }
            Self::ClientReply { ask, tag, bundle } => {
                v.extend_from_slice(&ask.to_be_bytes());
                v.extend_from_slice(tag);
                put_found(&mut v, bundle.as_deref())?;
            }
            Self::PunchRequest { target, sealed } => {
                v.extend_from_slice(target);
                v.extend_from_slice(&(PUNCH_SEALED_LEN as u16).to_be_bytes());
                v.extend_from_slice(&sealed[..]);
            }
            Self::PunchForward { observed, sealed } => {
                put_endpoint(&mut v, observed);
                v.extend_from_slice(&(PUNCH_SEALED_LEN as u16).to_be_bytes());
                v.extend_from_slice(&sealed[..]);
            }
            Self::InvitePunch { invite_tag, sealed } => {
                v.extend_from_slice(invite_tag);
                v.extend_from_slice(&(PUNCH_SEALED_LEN as u16).to_be_bytes());
                v.extend_from_slice(&sealed[..]);
            }
            Self::RelayOpen { circuit_id, target } => {
                v.extend_from_slice(&circuit_id.to_be_bytes());
                v.extend_from_slice(target);
            }
            Self::RelayIncoming { circuit_id } | Self::RelayAccept { circuit_id } => v.extend_from_slice(&circuit_id.to_be_bytes()),
            Self::RelayClose { circuit_id, reason } => {
                v.extend_from_slice(&circuit_id.to_be_bytes());
                v.push(*reason as u8);
            }
            Self::ProbeRequest { nonce, target } | Self::ProbeAsk { nonce, target } => {
                v.extend_from_slice(nonce);
                put_endpoint(&mut v, target);
            }
            Self::ProbeDone { nonce, sent } => {
                if *sent > 1 {
                    return Err(oor(Field::NetCount, 17));
                }
                v.extend_from_slice(nonce);
                v.push(*sent);
            }
        }
        Ok(v)
    }

    /// Decodes a complete message body of type `msg_type`. `Ok(None)`: an unknown type, to be
    /// ignored (§5). Errors: unknown `NET_VERSION`, out-of-range fields, trailing bytes.
    pub fn decode(msg_type: u8, data: &[u8]) -> Result<Option<Self>> {
        use msg_type::*;
        if !(RELAY_HELLO..=THERE).contains(&msg_type) {
            return Ok(None);
        }
        let mut r = Reader::new(data);
        if r.u8()? != NET_VERSION {
            return Err(WireError::new(ErrorKind::UnknownVersion, 0));
        }
        let count = |r: &mut Reader<'_>| -> Result<usize> {
            let at = r.offset();
            let n = r.u8()?;
            if n == 0 || u32::from(n) > REGISTER_MAX {
                return Err(oor(Field::NetCount, at));
            }
            Ok(usize::from(n))
        };
        let m = match msg_type {
            RELAY_HELLO => {
                let relay_key = *r.array::<32>()?;
                let week = r.u32()?;
                let pow_nonce = r.u64()?;
                let at = r.offset();
                let caps = r.u8()?;
                if caps & !(CAP_METERED | CAP_DATA_RELAY | CAP_HOLDING) != 0 {
                    return Err(WireError::new(ErrorKind::ReservedNonZero, at));
                }
                let rate_cap_kbit = r.u32()?;
                let sig = *r.array::<64>()?;
                Self::RelayHello(Box::new(RelayHello { relay_key, week, pow_nonce, caps, rate_cap_kbit, sig }))
            }
            REGISTER => {
                let n = count(&mut r)?;
                let mut items = Vec::with_capacity(n);
                for _ in 0..n {
                    let tag = *r.array::<8>()?;
                    let hold_until_min = r.u32()?;
                    let at = r.offset();
                    let flags = r.u8()?;
                    if flags & !REG_FLAGS != 0 {
                        return Err(WireError::new(ErrorKind::ReservedNonZero, at));
                    }
                    items.push(RegisterItem { tag, hold_until_min, flags });
                }
                Self::Register(items)
            }
            REGISTERED => {
                let n = count(&mut r)?;
                let mut items = Vec::with_capacity(n);
                for _ in 0..n {
                    let tag = *r.array::<8>()?;
                    let at = r.offset();
                    let status = match r.u8()? {
                        0 => RegStatus::Ok,
                        1 => RegStatus::QuotaFull,
                        2 => RegStatus::Refused,
                        _ => return Err(oor(Field::NetStatus, at)),
                    };
                    let hold_until_min = r.u32()?;
                    items.push(RegisteredItem { tag, status, hold_until_min });
                }
                Self::Registered(items)
            }
            UNREGISTER | TAKE_THERE => {
                let n = count(&mut r)?;
                let at = r.offset();
                let flags = if msg_type == TAKE_THERE { r.u8()? } else { 0 };
                if flags > 1 {
                    return Err(WireError::new(ErrorKind::ReservedNonZero, at));
                }
                let mut tags = Vec::with_capacity(n);
                for _ in 0..n {
                    tags.push(*r.array::<8>()?);
                }
                if msg_type == TAKE_THERE { Self::TakeThere { answer: flags == 1, tags } } else { Self::Unregister(tags) }
            }
            FETCH_THERE => {
                let relay = get_endpoint(&mut r)?;
                Self::FetchThere { relay, node_key: *r.array::<32>()?, tag: *r.array::<8>()? }
            }
            THERE => {
                let n = count(&mut r)?;
                let mut items = Vec::with_capacity(n);
                for _ in 0..n {
                    let tag = *r.array::<8>()?;
                    let at = r.offset();
                    let status = match r.u8()? {
                        0 => ThereStatus::Brought,
                        1 => ThereStatus::Nobody,
                        2 => ThereStatus::NotNow,
                        _ => return Err(oor(Field::NetStatus, at)),
                    };
                    items.push((tag, status));
                }
                Self::There(items)
            }
            CACHE_BUNDLE => {
                let invite_tag = *r.array::<8>()?;
                let at = r.offset();
                let len = usize::from(r.u16()?);
                if len == 0 || len > INVITE_BUNDLE_MAX {
                    return Err(oor(Field::NetLen, at));
                }
                Self::CacheBundle { invite_tag, bundle: r.bytes(len)?.to_vec() }
            }
            FETCH_BUNDLE => Self::FetchBundle { invite_tag: *r.array::<8>()? },
            BUNDLE_REPLY => {
                let invite_tag = *r.array::<8>()?;
                Self::BundleReply { invite_tag, bundle: get_found(&mut r)? }
            }
            ASK_CLIENT => {
                let ask = r.u32()?;
                Self::AskClient { ask, tag: *r.array::<8>()? }
            }
            FETCH_PIECE => {
                let first = *r.array::<8>()?;
                Self::FetchPiece { first, tag: *r.array::<8>()? }
            }
            CLIENT_REPLY => {
                let ask = r.u32()?;
                let tag = *r.array::<8>()?;
                Self::ClientReply { ask, tag, bundle: get_found(&mut r)? }
            }
            DROP_BUNDLE => Self::DropBundle { invite_tag: *r.array::<8>()? },
            PUNCH_REQUEST => {
                let target = *r.array::<32>()?;
                let at = r.offset();
                if usize::from(r.u16()?) != PUNCH_SEALED_LEN {
                    return Err(oor(Field::NetLen, at));
                }
                Self::PunchRequest { target, sealed: Box::new(*r.array::<PUNCH_SEALED_LEN>()?) }
            }
            INVITE_PUNCH => {
                let invite_tag = *r.array::<8>()?;
                let at = r.offset();
                if usize::from(r.u16()?) != PUNCH_SEALED_LEN {
                    return Err(oor(Field::NetLen, at));
                }
                Self::InvitePunch { invite_tag, sealed: Box::new(*r.array::<PUNCH_SEALED_LEN>()?) }
            }
            PUNCH_FORWARD => {
                let observed = get_endpoint(&mut r)?;
                let at = r.offset();
                if usize::from(r.u16()?) != PUNCH_SEALED_LEN {
                    return Err(oor(Field::NetLen, at));
                }
                Self::PunchForward { observed, sealed: Box::new(*r.array::<PUNCH_SEALED_LEN>()?) }
            }
            RELAY_OPEN => {
                let circuit_id = r.u32()?;
                Self::RelayOpen { circuit_id, target: *r.array::<32>()? }
            }
            RELAY_INCOMING => Self::RelayIncoming { circuit_id: r.u32()? },
            RELAY_ACCEPT => Self::RelayAccept { circuit_id: r.u32()? },
            RELAY_CLOSE => {
                let circuit_id = r.u32()?;
                let at = r.offset();
                let reason = match r.u8()? {
                    0 => CloseReason::Done,
                    1 => CloseReason::Refused,
                    2 => CloseReason::Cap,
                    3 => CloseReason::Gone,
                    _ => return Err(oor(Field::NetStatus, at)),
                };
                Self::RelayClose { circuit_id, reason }
            }
            PROBE_REQUEST => {
                let nonce = *r.array::<16>()?;
                Self::ProbeRequest { nonce, target: get_endpoint(&mut r)? }
            }
            PROBE_ASK => {
                let nonce = *r.array::<16>()?;
                Self::ProbeAsk { nonce, target: get_endpoint(&mut r)? }
            }
            PROBE_DONE => {
                let nonce = *r.array::<16>()?;
                let at = r.offset();
                let sent = r.u8()?;
                if sent > 1 {
                    return Err(oor(Field::NetCount, at));
                }
                Self::ProbeDone { nonce, sent }
            }
            _ => return Ok(None),
        };
        r.finish()?;
        Ok(Some(m))
    }
}

// ------------------------------------------------------------------------------ carriage

/// One part of a net message, the body of a link-control frame (same header as `RoutePart`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetPart {
    pub msg_type: u8,
    pub msg_seq: u16,
    pub part: u16,
    pub parts: u16,
    pub data: Vec<u8>,
}

impl NetPart {
    pub fn encode(&self) -> Result<Vec<u8>> {
        if self.parts == 0 || self.parts > ROUTE_MSG_PARTS_MAX || self.part >= self.parts || self.data.is_empty() {
            return Err(oor(Field::NetPart, 4));
        }
        let mut v = Vec::with_capacity(PART_HEADER_LEN + self.data.len());
        v.push(CHANNEL_NET);
        v.push(self.msg_type);
        v.extend_from_slice(&self.msg_seq.to_be_bytes());
        v.extend_from_slice(&self.part.to_be_bytes());
        v.extend_from_slice(&self.parts.to_be_bytes());
        v.extend_from_slice(&self.data);
        Ok(v)
    }

    pub fn decode(body: &[u8]) -> Result<Self> {
        let mut r = Reader::new(body);
        if r.u8()? != CHANNEL_NET {
            return Err(oor(Field::NetChannel, 0));
        }
        let msg_type = r.u8()?;
        let msg_seq = r.u16()?;
        let part = r.u16()?;
        let parts = r.u16()?;
        if parts == 0 || parts > ROUTE_MSG_PARTS_MAX || part >= parts {
            return Err(oor(Field::NetPart, 4));
        }
        let data = r.bytes(r.remaining())?.to_vec();
        if data.is_empty() {
            return Err(oor(Field::NetPart, PART_HEADER_LEN));
        }
        Ok(Self { msg_type, msg_seq, part, parts, data })
    }
}

/// Splits a message into parts for frames of body capacity `cap`.
pub fn split(msg: &NetMsg, msg_seq: u16, cap: usize) -> Result<Vec<NetPart>> {
    let data = msg.encode()?;
    let room = cap.checked_sub(PART_HEADER_LEN).filter(|r| *r > 0).ok_or_else(|| oor(Field::NetPart, 0))?;
    let chunks: Vec<&[u8]> = data.chunks(room).collect();
    if chunks.len() > usize::from(ROUTE_MSG_PARTS_MAX) {
        return Err(oor(Field::NetPart, 0));
    }
    let parts = chunks.len() as u16;
    Ok(chunks.into_iter().enumerate().map(|(i, c)| NetPart { msg_type: msg.msg_type(), msg_seq, part: i as u16, parts, data: c.to_vec() }).collect())
}

/// Reassembly of one direction's net messages: parts arrive in order.
#[derive(Default, Debug)]
pub struct NetReassembly {
    next_seq: u16,
    pending: Option<(u8, u16, u16, Vec<u8>)>,
}

impl NetReassembly {
    /// Feeds one part. `Ok(Some(Some(m)))`: a message; `Ok(Some(None))`: a complete message of
    /// an unknown type (ignored); `Ok(None)`: more parts to come. An error closes the link.
    pub fn push(&mut self, p: NetPart) -> Result<Option<Option<NetMsg>>> {
        match &mut self.pending {
            None => {
                if p.part != 0 || p.msg_seq != self.next_seq {
                    return Err(oor(Field::NetPart, 2));
                }
                self.pending = Some((p.msg_type, p.parts, 1, p.data));
            }
            Some((ty, parts, got, data)) => {
                if p.msg_seq != self.next_seq || p.msg_type != *ty || p.parts != *parts || p.part != *got {
                    return Err(oor(Field::NetPart, 2));
                }
                data.extend_from_slice(&p.data);
                *got += 1;
            }
        }
        let done = matches!(&self.pending, Some((_, parts, got, _)) if got == parts);
        if !done {
            return Ok(None);
        }
        let Some((ty, _, _, data)) = self.pending.take() else { return Ok(None) };
        self.next_seq = self.next_seq.wrapping_add(1);
        NetMsg::decode(ty, &data).map(Some)
    }
}
