//! Route messages (docs/spec/M2-route-sim.md §3.4, §6): the encoded position set, the nine
//! messages of the contact procedure, and their carriage in link-control frames.

use crate::codec::Reader;
use crate::consts::{HEARD_BITS, ACK_COMMIT_LEN, ACK_OFFER_MAX, ACK_PUSH_MAX, GATEWAY_IDS_MAX, ACK_REQUESTS_MAX, ACK_SECRET_LEN, BLOOM_BITS_PER_ITEM, POSITION_SET_DENSE_MAX, REFUSED_MAX, ROUTE_MSG_PARTS_MAX, ROUTE_VERSION, SUMMARY_MAX};
use crate::error::{ErrorKind, Field, Result, WireError};

fn oor(f: Field, at: usize) -> WireError {
    WireError::new(ErrorKind::OutOfRange(f), at)
}

// ------------------------------------------------------------------------------ position set

const FORM_GR: u8 = 0x00;
const FORM_DENSE: u8 = 0x01;
/// Smallest and largest filter size (log2 bits).
pub const POSITION_BITS_MIN: u8 = 10;
pub const POSITION_BITS_MAX: u8 = 15;

/// A set of filter positions in `0..2^log2_bits` (spec §3.4). Positions are kept sorted and
/// distinct.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PositionSet {
    log2_bits: u8,
    positions: Vec<u16>,
}

/// The Golomb-Rice parameter of spec §3.4: the largest `r ≥ 0` with `100·n·2^r ≤ 69·2^b`.
pub fn rice_parameter(n: usize, log2_bits: u8) -> u8 {
    if n == 0 {
        return 0;
    }
    let lim = 69u128 << log2_bits;
    let mut r = 0u8;
    while r < 63 && 100u128 * n as u128 * (1u128 << (r + 1)) <= lim {
        r += 1;
    }
    if 100u128 * n as u128 > lim { 0 } else { r }
}

struct BitW {
    out: Vec<u8>,
    acc: u8,
    used: u8,
}
impl BitW {
    fn bit(&mut self, b: bool) {
        self.acc = (self.acc << 1) | u8::from(b);
        self.used += 1;
        if self.used == 8 {
            self.out.push(self.acc);
            self.acc = 0;
            self.used = 0;
        }
    }
    fn finish(mut self) -> Vec<u8> {
        if self.used > 0 {
            self.acc <<= 8 - self.used;
            self.out.push(self.acc);
        }
        self.out
    }
}

struct BitR<'a> {
    b: &'a [u8],
    pos: usize,
}
impl BitR<'_> {
    fn bit(&mut self) -> Option<bool> {
        let byte = *self.b.get(self.pos / 8)?;
        let v = byte & (0x80 >> (self.pos % 8)) != 0;
        self.pos += 1;
        Some(v)
    }
}

impl PositionSet {
    /// A set from arbitrary positions (sorted and deduplicated here); positions must be
    /// below `2^log2_bits`.
    pub fn new(log2_bits: u8, mut positions: Vec<u16>) -> Result<Self> {
        if !(POSITION_BITS_MIN..=POSITION_BITS_MAX).contains(&log2_bits) {
            return Err(oor(Field::PositionBits, 0));
        }
        positions.sort_unstable();
        positions.dedup();
        let lim = 1u32 << log2_bits;
        if positions.last().is_some_and(|&p| u32::from(p) >= lim) {
            return Err(oor(Field::Position, 0));
        }
        Ok(Self { log2_bits, positions })
    }
    /// From a bitmap of `2^log2_bits` bits (bit `j` = byte `j >> 3`, mask `0x80 >> (j & 7)`).
    pub fn from_bitmap(log2_bits: u8, bitmap: &[u8]) -> Result<Self> {
        let n = 1usize << log2_bits;
        if bitmap.len() != n / 8 {
            return Err(oor(Field::PositionBits, 0));
        }
        let mut v = Vec::new();
        for (i, byte) in bitmap.iter().enumerate() {
            for k in 0..8 {
                if byte & (0x80 >> k) != 0 {
                    v.push((i * 8 + k) as u16);
                }
            }
        }
        Self::new(log2_bits, v)
    }
    pub fn log2_bits(&self) -> u8 {
        self.log2_bits
    }
    pub fn positions(&self) -> &[u16] {
        &self.positions
    }
    /// The bitmap form.
    pub fn bitmap(&self) -> Vec<u8> {
        let mut m = vec![0u8; (1usize << self.log2_bits) / 8];
        for &p in &self.positions {
            if let Some(b) = m.get_mut(usize::from(p >> 3)) {
                *b |= 0x80 >> (p & 7);
            }
        }
        m
    }
    /// Folded to `2^b` bits (`b ≤ log2_bits`): `position & (2^b − 1)` (ALGORITHMS §1).
    pub fn fold(&self, b: u8) -> Result<Self> {
        if b > self.log2_bits {
            return Err(oor(Field::PositionBits, 0));
        }
        let mask = ((1u32 << b) - 1) as u16;
        Self::new(b, self.positions.iter().map(|p| p & mask).collect())
    }

    fn gr_stream(&self, r: u8) -> Vec<u8> {
        let mut w = BitW { out: Vec::new(), acc: 0, used: 0 };
        let mut prev: Option<u16> = None;
        for &p in &self.positions {
            let gap = match prev {
                None => u32::from(p),
                Some(q) => u32::from(p) - u32::from(q) - 1,
            };
            for _ in 0..(gap >> r) {
                w.bit(true);
            }
            w.bit(false);
            for i in (0..r).rev() {
                w.bit(gap >> i & 1 == 1);
            }
            prev = Some(p);
        }
        w.finish()
    }

    /// Spec §3.4's form rule: Golomb-Rice iff `7 + len < 4 + 2^b/8` (and within the size cap).
    fn gr_is_canonical(&self, stream_len: usize) -> bool {
        let dense_len = (1usize << self.log2_bits) / 8;
        7 + stream_len < 4 + dense_len && stream_len <= POSITION_SET_DENSE_MAX
    }

    /// Spec §3.4: Golomb-Rice if `7 + len < 4 + 2^b/8`, else dense.
    pub fn encode(&self) -> Vec<u8> {
        let n = self.positions.len();
        let r = rice_parameter(n, self.log2_bits);
        let stream = self.gr_stream(r);
        let mut v = Vec::new();
        if self.gr_is_canonical(stream.len()) {
            v.push(FORM_GR);
            v.push(self.log2_bits);
            v.extend_from_slice(&(n as u16).to_be_bytes());
            v.push(r);
            v.extend_from_slice(&(stream.len() as u16).to_be_bytes());
            v.extend_from_slice(&stream);
        } else {
            v.push(FORM_DENSE);
            v.push(self.log2_bits);
            v.extend_from_slice(&(n as u16).to_be_bytes());
            v.extend_from_slice(&self.bitmap());
        }
        v
    }

    /// Decodes one set from `r` (used inside messages).
    pub fn read(r: &mut Reader<'_>) -> Result<Self> {
        let at = r.offset();
        let form = r.u8()?;
        let b = r.u8()?;
        if !(POSITION_BITS_MIN..=POSITION_BITS_MAX).contains(&b) {
            return Err(oor(Field::PositionBits, at + 1));
        }
        let n = usize::from(r.u16()?);
        let size = 1usize << b;
        if n > size {
            return Err(oor(Field::PositionCount, at + 2));
        }
        match form {
            FORM_DENSE => {
                let bm = r.bytes(size / 8)?;
                let s = Self::from_bitmap(b, bm)?;
                if s.positions.len() != n {
                    return Err(oor(Field::PositionCount, at + 2));
                }
                // canonical form only: dense where the rule chooses Golomb-Rice is rejected
                // (a fuzzer finding, M2)
                if s.gr_is_canonical(s.gr_stream(rice_parameter(n, b)).len()) {
                    return Err(oor(Field::PositionForm, at));
                }
                Ok(s)
            }
            FORM_GR => {
                let rp = r.u8()?;
                if rp != rice_parameter(n, b) {
                    return Err(oor(Field::PositionCount, at + 4));
                }
                let len = usize::from(r.u16()?);
                let sat = r.offset();
                let bytes = r.bytes(len)?;
                let mut br = BitR { b: bytes, pos: 0 };
                let mut out = Vec::with_capacity(n);
                let mut prev: Option<u32> = None;
                for _ in 0..n {
                    let mut q = 0u32;
                    loop {
                        match br.bit() {
                            Some(true) => {
                                q += 1;
                                if q > size as u32 {
                                    return Err(oor(Field::Position, sat));
                                }
                            }
                            Some(false) => break,
                            None => return Err(WireError::new(ErrorKind::Truncated, sat)),
                        }
                    }
                    let mut low = 0u32;
                    for _ in 0..rp {
                        low = (low << 1) | u32::from(br.bit().ok_or(WireError::new(ErrorKind::Truncated, sat))?);
                    }
                    let gap = (q << rp) | low;
                    let p = match prev {
                        None => gap,
                        Some(x) => x + gap + 1,
                    };
                    if p >= size as u32 {
                        return Err(oor(Field::Position, sat));
                    }
                    out.push(p as u16);
                    prev = Some(p);
                }
                // the stream must be exactly as long as needed, padded with zero bits
                let used_bytes = br.pos.div_ceil(8);
                if used_bytes != len {
                    return Err(WireError::new(ErrorKind::TrailingBytes, sat + used_bytes));
                }
                while !br.pos.is_multiple_of(8) {
                    if br.bit() == Some(true) {
                        return Err(WireError::new(ErrorKind::PaddingNonZero, sat + len - 1));
                    }
                }
                let s = Self { log2_bits: b, positions: out };
                // canonical form only: Golomb-Rice where the rule chooses dense is rejected
                if !s.gr_is_canonical(len) {
                    return Err(oor(Field::PositionForm, at));
                }
                Ok(s)
            }
            _ => Err(oor(Field::PositionForm, at)),
        }
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        let s = Self::read(&mut r)?;
        r.finish()?;
        Ok(s)
    }
}

// ------------------------------------------------------------------------------ bloom filter

/// A Bloom filter of `n` items in `bits.len() · 8` bits (spec §3.6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bloom {
    pub n: u16,
    pub bits: Vec<u8>,
}

impl Bloom {
    /// Filter size in bits for `n` items: `10·n` rounded up to a multiple of 8, at least 64.
    pub fn bits_for(n: usize) -> usize {
        (n * BLOOM_BITS_PER_ITEM as usize).div_ceil(8).max(8) * 8
    }
    fn write(&self, v: &mut Vec<u8>) {
        v.extend_from_slice(&self.n.to_be_bytes());
        v.extend_from_slice(&((self.bits.len() * 8) as u32).to_be_bytes());
        v.extend_from_slice(&self.bits);
    }
    fn read(r: &mut Reader<'_>, max_n: u32) -> Result<Self> {
        let at = r.offset();
        let n = r.u16()?;
        if u32::from(n) > max_n {
            return Err(oor(Field::ItemCount, at));
        }
        let m = r.u32()? as usize;
        if !m.is_multiple_of(8) || m != Self::bits_for(usize::from(n)) {
            return Err(oor(Field::BloomBits, at + 2));
        }
        Ok(Self { n, bits: r.bytes(m / 8)?.to_vec() })
    }
}

// ------------------------------------------------------------------------------ messages

pub mod msg_type {
    pub const HELLO: u8 = 0x01;
    pub const ACK_OFFER: u8 = 0x02;
    pub const ACK_REQUEST: u8 = 0x03;
    pub const ACK_REPLY: u8 = 0x04;
    pub const INTEREST: u8 = 0x05;
    pub const SUMMARY: u8 = 0x06;
    pub const SKETCH_REQUEST: u8 = 0x07;
    pub const SKETCH_REPLY: u8 = 0x08;
    pub const REACH: u8 = 0x09;
    /// E1: secrets the peer's offer lacks.
    pub const ACK_PUSH: u8 = 0x0A;
    /// F1: bundle ids the following case-G transfers carry.
    pub const GATEWAY_IDS: u8 = 0x0B;
    /// M4 §7.1: bundles the receiver refused for want of tokens.
    pub const REFUSED: u8 = 0x0C;
}

/// `Hello` (spec §6.2), 16 B.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hello {
    pub period: u64,
    /// `true` for M frames.
    pub frame_m: bool,
    pub uplink: bool,
    pub metered: bool,
    /// 0 unknown, 1 low, 2 mid, 3 high.
    pub battery: u8,
    /// 0: takes no foreign bundle (paused, or full). Any other value: it does. Senders write 1.
    pub store_free_kib: u32,
}

/// A route message (spec §6.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RouteMsg {
    Hello(Hello),
    AckOffer(Bloom),
    AckRequest(Vec<[u8; ACK_COMMIT_LEN]>),
    AckReply(Vec<[u8; ACK_SECRET_LEN]>),
    Interest { period: u64, set: PositionSet },
    Summary(Bloom),
    SketchRequest,
    /// Four buckets, newest first: `(period, set)`.
    SketchReply(Box<[(u64, PositionSet); 4]>),
    Reach { period: u64, set: PositionSet },
    /// Verifiable ack gossip (run-1 answer E1): `n u16 ‖ n × secret (16)`.
    AckPush(Vec<[u8; ACK_SECRET_LEN]>),
    /// The bundles of the following case-G transfers (run-2 answer F1): `n u16 ‖ n × id (16)`.
    GatewayIds(Vec<[u8; 16]>),
    /// Bundles refused for want of tokens, to be re-offered (M4 §7.1): `n u16 ‖ n × id (16)`.
    Refused(Vec<[u8; 16]>),
}

impl RouteMsg {
    pub fn msg_type(&self) -> u8 {
        use msg_type::*;
        match self {
            Self::Hello(_) => HELLO,
            Self::AckOffer(_) => ACK_OFFER,
            Self::AckRequest(_) => ACK_REQUEST,
            Self::AckReply(_) => ACK_REPLY,
            Self::Interest { .. } => INTEREST,
            Self::Summary(_) => SUMMARY,
            Self::SketchRequest => SKETCH_REQUEST,
            Self::SketchReply(_) => SKETCH_REPLY,
            Self::Reach { .. } => REACH,
            Self::AckPush(_) => ACK_PUSH,
            Self::GatewayIds(_) => GATEWAY_IDS,
            Self::Refused(_) => REFUSED,
        }
    }

    /// The message's data (without the frame-part header).
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut v = Vec::new();
        match self {
            Self::Hello(h) => {
                if h.battery > 3 {
                    return Err(oor(Field::Battery, 12));
                }
                v.push(ROUTE_VERSION);
                v.extend_from_slice(&h.period.to_be_bytes());
                v.push(u8::from(h.frame_m));
                v.push(u8::from(h.uplink) | (u8::from(h.metered) << 1));
                v.push(h.battery);
                v.extend_from_slice(&h.store_free_kib.to_be_bytes());
            }
            Self::AckOffer(b) => {
                if u32::from(b.n) > ACK_OFFER_MAX || b.bits.len() * 8 != Bloom::bits_for(usize::from(b.n)) {
                    return Err(oor(Field::ItemCount, 0));
                }
                b.write(&mut v);
            }
            Self::Summary(b) => {
                if u32::from(b.n) > SUMMARY_MAX || b.bits.len() * 8 != Bloom::bits_for(usize::from(b.n)) {
                    return Err(oor(Field::ItemCount, 0));
                }
                b.write(&mut v);
            }
            Self::AckRequest(c) => {
                if c.len() > ACK_REQUESTS_MAX as usize {
                    return Err(oor(Field::ItemCount, 0));
                }
                v.extend_from_slice(&(c.len() as u16).to_be_bytes());
                for x in c {
                    v.extend_from_slice(x);
                }
            }
            Self::AckReply(s) => {
                if s.len() > ACK_REQUESTS_MAX as usize {
                    return Err(oor(Field::ItemCount, 0));
                }
                v.extend_from_slice(&(s.len() as u16).to_be_bytes());
                for x in s {
                    v.extend_from_slice(x);
                }
            }
            Self::Interest { period, set } => {
                if set.log2_bits() != 15 {
                    return Err(oor(Field::PositionBits, 8));
                }
                v.extend_from_slice(&period.to_be_bytes());
                v.extend_from_slice(&set.encode());
            }
            Self::Reach { period, set } => {
                if set.log2_bits() != 14 {
                    return Err(oor(Field::PositionBits, 8));
                }
                v.extend_from_slice(&period.to_be_bytes());
                v.extend_from_slice(&set.encode());
            }
            Self::AckPush(s) => {
                if s.len() > ACK_PUSH_MAX as usize {
                    return Err(oor(Field::ItemCount, 0));
                }
                v.extend_from_slice(&(s.len() as u16).to_be_bytes());
                for x in s {
                    v.extend_from_slice(x);
                }
            }
            Self::GatewayIds(ids) => {
                if ids.is_empty() || ids.len() > GATEWAY_IDS_MAX as usize {
                    return Err(oor(Field::ItemCount, 0));
                }
                v.extend_from_slice(&(ids.len() as u16).to_be_bytes());
                for x in ids {
                    v.extend_from_slice(x);
                }
            }
            Self::Refused(ids) => {
                if ids.is_empty() || ids.len() > REFUSED_MAX as usize {
                    return Err(oor(Field::ItemCount, 0));
                }
                v.extend_from_slice(&(ids.len() as u16).to_be_bytes());
                for x in ids {
                    v.extend_from_slice(x);
                }
            }
            Self::SketchRequest => {}
            Self::SketchReply(b) => {
                for (period, set) in b.iter() {
                    if u32::from(set.log2_bits()) != HEARD_BITS.trailing_zeros() {
                        return Err(oor(Field::PositionBits, 0));
                    }
                    v.extend_from_slice(&period.to_be_bytes());
                    v.extend_from_slice(&set.encode());
                }
            }
        }
        Ok(v)
    }

    pub fn decode(msg_type: u8, data: &[u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        let m = match msg_type {
            msg_type::HELLO => {
                if r.u8()? != ROUTE_VERSION {
                    return Err(WireError::new(ErrorKind::UnknownVersion, 0));
                }
                let period = r.u64()?;
                let frame = r.u8()?;
                if frame > 1 {
                    return Err(oor(Field::FrameType, 9));
                }
                let flags = r.u8()?;
                if flags & !3 != 0 {
                    return Err(WireError::new(ErrorKind::ReservedNonZero, 10));
                }
                let battery = r.u8()?;
                if battery > 3 {
                    return Err(oor(Field::Battery, 11));
                }
                let store_free_kib = r.u32()?;
                Self::Hello(Hello { period, frame_m: frame == 1, uplink: flags & 1 != 0, metered: flags & 2 != 0, battery, store_free_kib })
            }
            msg_type::ACK_OFFER => Self::AckOffer(Bloom::read(&mut r, ACK_OFFER_MAX)?),
            msg_type::SUMMARY => Self::Summary(Bloom::read(&mut r, SUMMARY_MAX)?),
            msg_type::ACK_REQUEST => {
                let n = r.u16()?;
                if u32::from(n) > ACK_REQUESTS_MAX {
                    return Err(oor(Field::ItemCount, 0));
                }
                Self::AckRequest((0..n).map(|_| r.array::<ACK_COMMIT_LEN>().copied()).collect::<Result<_>>()?)
            }
            msg_type::ACK_REPLY => {
                let n = r.u16()?;
                if u32::from(n) > ACK_REQUESTS_MAX {
                    return Err(oor(Field::ItemCount, 0));
                }
                Self::AckReply((0..n).map(|_| r.array::<ACK_SECRET_LEN>().copied()).collect::<Result<_>>()?)
            }
            msg_type::INTEREST | msg_type::REACH => {
                let period = r.u64()?;
                let set = PositionSet::read(&mut r)?;
                let want = if msg_type == msg_type::INTEREST { 15 } else { 14 };
                if set.log2_bits() != want {
                    return Err(oor(Field::PositionBits, 9));
                }
                if msg_type == msg_type::INTEREST { Self::Interest { period, set } } else { Self::Reach { period, set } }
            }
            msg_type::ACK_PUSH => {
                let n = r.u16()?;
                if u32::from(n) > ACK_PUSH_MAX {
                    return Err(oor(Field::ItemCount, 0));
                }
                Self::AckPush((0..n).map(|_| r.array::<ACK_SECRET_LEN>().copied()).collect::<Result<_>>()?)
            }
            msg_type::GATEWAY_IDS => {
                let n = r.u16()?;
                if n == 0 || u32::from(n) > GATEWAY_IDS_MAX {
                    return Err(oor(Field::ItemCount, 0));
                }
                Self::GatewayIds((0..n).map(|_| r.array::<16>().copied()).collect::<Result<_>>()?)
            }
            msg_type::REFUSED => {
                let n = r.u16()?;
                if n == 0 || u32::from(n) > REFUSED_MAX {
                    return Err(oor(Field::ItemCount, 0));
                }
                Self::Refused((0..n).map(|_| r.array::<16>().copied()).collect::<Result<_>>()?)
            }
            msg_type::SKETCH_REQUEST => Self::SketchRequest,
            msg_type::SKETCH_REPLY => {
                let mut read = || -> Result<(u64, PositionSet)> {
                    let p = r.u64()?;
                    let s = PositionSet::read(&mut r)?;
                    if u32::from(s.log2_bits()) != HEARD_BITS.trailing_zeros() {
                        return Err(oor(Field::PositionBits, 0));
                    }
                    Ok((p, s))
                };
                let a = read()?;
                let b = read()?;
                let c = read()?;
                let d = read()?;
                Self::SketchReply(Box::new([a, b, c, d]))
            }
            _ => return Err(WireError::new(ErrorKind::UnknownType, 0)),
        };
        r.finish()?;
        Ok(m)
    }
}

// ------------------------------------------------------------------------------ carriage

/// The route channel of link-control frames (spec §6.1, Q3).
pub const CHANNEL_ROUTE: u8 = 0x01;
/// Header of one part: channel, msg_type, msg_seq, part, parts.
pub const PART_HEADER_LEN: usize = 8;

/// One part of a route message, the body of a link-control frame (spec §6.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoutePart {
    pub msg_type: u8,
    pub msg_seq: u16,
    pub part: u16,
    pub parts: u16,
    pub data: Vec<u8>,
}

impl RoutePart {
    pub fn encode(&self) -> Result<Vec<u8>> {
        if self.parts == 0 || self.parts > ROUTE_MSG_PARTS_MAX || self.part >= self.parts {
            return Err(oor(Field::RoutePart, 4));
        }
        let mut v = Vec::with_capacity(PART_HEADER_LEN + self.data.len());
        v.push(CHANNEL_ROUTE);
        v.push(self.msg_type);
        v.extend_from_slice(&self.msg_seq.to_be_bytes());
        v.extend_from_slice(&self.part.to_be_bytes());
        v.extend_from_slice(&self.parts.to_be_bytes());
        v.extend_from_slice(&self.data);
        Ok(v)
    }
    pub fn decode(body: &[u8]) -> Result<Self> {
        let mut r = Reader::new(body);
        if r.u8()? != CHANNEL_ROUTE {
            return Err(oor(Field::RouteChannel, 0));
        }
        let msg_type = r.u8()?;
        let msg_seq = r.u16()?;
        let part = r.u16()?;
        let parts = r.u16()?;
        if parts == 0 || parts > ROUTE_MSG_PARTS_MAX || part >= parts {
            return Err(oor(Field::RoutePart, 4));
        }
        let data = r.bytes(r.remaining())?.to_vec();
        if data.is_empty() && !(parts == 1 && msg_type == msg_type::SKETCH_REQUEST) {
            return Err(oor(Field::RoutePart, PART_HEADER_LEN));
        }
        Ok(Self { msg_type, msg_seq, part, parts, data })
    }
}

/// Splits a message into parts for frames of body capacity `cap` (spec §6.3).
pub fn split(msg: &RouteMsg, msg_seq: u16, cap: usize) -> Result<Vec<RoutePart>> {
    let data = msg.encode()?;
    let room = cap - PART_HEADER_LEN;
    let chunks: Vec<&[u8]> = if data.is_empty() { vec![&data[..]] } else { data.chunks(room).collect() };
    if chunks.len() > usize::from(ROUTE_MSG_PARTS_MAX) {
        return Err(oor(Field::RoutePart, 0));
    }
    let parts = chunks.len() as u16;
    Ok(chunks.into_iter().enumerate().map(|(i, c)| RoutePart { msg_type: msg.msg_type(), msg_seq, part: i as u16, parts, data: c.to_vec() }).collect())
}

/// Reassembly of one direction's route messages (spec §6.1): parts arrive in order.
#[derive(Default, Debug)]
pub struct Reassembly {
    next_seq: u16,
    pending: Option<(u8, u16, u16, Vec<u8>)>,
}

impl Reassembly {
    /// Feeds one part; returns a complete message, or an error that closes the link.
    pub fn push(&mut self, p: RoutePart) -> Result<Option<RouteMsg>> {
        match &mut self.pending {
            None => {
                if p.part != 0 || p.msg_seq != self.next_seq {
                    return Err(oor(Field::RoutePart, 2));
                }
                self.pending = Some((p.msg_type, p.parts, 1, p.data));
            }
            Some((ty, parts, got, data)) => {
                if p.msg_seq != self.next_seq || p.msg_type != *ty || p.parts != *parts || p.part != *got {
                    return Err(oor(Field::RoutePart, 2));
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
        RouteMsg::decode(ty, &data).map(Some)
    }
}
