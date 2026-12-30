//! Byte layouts of M1b (`docs/spec/M1b-session.md`): setup message (§3.3), envelopes (§6),
//! ratchet header and body plaintext (§5.7, C1), device message (§7.1), content object and
//! content payloads (§9). Structure only; all cryptography is in `hp-session`.

use zeroize::Zeroize;

use crate::codec::{Reader, Writer};
use crate::consts::{
    fragment_count, CONTENT_CHUNK_DATA_LEN, ENVELOPE_LEN, FRAGMENTS_MAX, FRAGMENT_DATA_LEN, FRAGMENT_FIRST_LEN, FRAGMENT_HASH_LEN, HAVE_IDS_MAX, OBJECT_FMT_V1, PQ_PIECES_MAX, PQ_PIECE_LEN, RATCHET_BODY_LEN, RATCHET_HEADER_LEN, REQUEST_BODY_LEN, SESSION_NUMBER_LIMIT,
    SUITE_V2, XWH_CIPHERTEXT_LEN, XWING_CIPHERTEXT_LEN,
};
use crate::error::{ErrorKind, Field, Result, WireError};
use crate::identity::SecretKey32;

fn oor(f: Field, at: usize) -> WireError {
    WireError::new(ErrorKind::OutOfRange(f), at)
}

// ------------------------------------------------------------------------------ setup message

/// Setup mode (M1b §3.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupMode {
    Contact = 0x01,
    Invite = 0x02,
}

impl SetupMode {
    /// Length of the encrypted identity block `E`.
    pub const fn e_len(self) -> usize {
        match self {
            Self::Contact => 48 + 16,
            Self::Invite => 1_232 + REQUEST_BODY_LEN + 16,
        }
    }
    /// Length of the whole setup message.
    pub const fn total_len(self) -> usize {
        E_OFFSET + self.e_len() + ENVELOPE_LEN
    }
}

/// Offset of `E` in a setup message.
const E_OFFSET: usize = 7 + 32 + XWH_CIPHERTEXT_LEN + XWING_CIPHERTEXT_LEN;

/// Setup message (M1b §3.3; M4c S7 §9.3): 7 176 B (contact) or 9 296 B (invite).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetupMessage {
    pub mode: SetupMode,
    /// `spk_id` (contact) or `prekey_id` (invite), ≥ 1.
    pub prekey_id: u32,
    pub ek_a: [u8; 32],
    /// XWH ciphertext to the signed prekey or invite prekey.
    pub ct_s: Box<[u8; XWH_CIPHERTEXT_LEN]>,
    /// X-Wing ciphertext to the DIK.
    pub ct_d: Box<[u8; XWING_CIPHERTEXT_LEN]>,
    /// Encrypted identity block, `mode.e_len()` bytes.
    pub e: Vec<u8>,
    /// Alice's first ratchet envelope.
    pub f: Box<[u8; ENVELOPE_LEN]>,
}

impl SetupMessage {
    pub fn encode(&self) -> Result<Vec<u8>> {
        if self.prekey_id == 0 {
            return Err(oor(Field::PrekeyId, 3));
        }
        if self.e.len() != self.mode.e_len() {
            return Err(oor(Field::SetupLen, E_OFFSET));
        }
        let mut out = vec![0u8; self.mode.total_len()];
        let mut w = Writer::new(&mut out);
        w.u8(SUITE_V2)?;
        w.u8(OBJECT_FMT_V1)?;
        w.u8(self.mode as u8)?;
        w.u32(self.prekey_id)?;
        w.bytes(&self.ek_a)?;
        w.bytes(&self.ct_s[..])?;
        w.bytes(&self.ct_d[..])?;
        w.bytes(&self.e)?;
        w.bytes(&self.f[..])?;
        w.finish()?;
        Ok(out)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        if r.u8()? != SUITE_V2 {
            return Err(WireError::new(ErrorKind::UnknownSuite, 0));
        }
        if r.u8()? != OBJECT_FMT_V1 {
            return Err(WireError::new(ErrorKind::UnknownFormat, 1));
        }
        let mode = match r.u8()? {
            0x01 => SetupMode::Contact,
            0x02 => SetupMode::Invite,
            _ => return Err(oor(Field::Kind, 2)),
        };
        if input.len() != mode.total_len() {
            return Err(oor(Field::SetupLen, 0));
        }
        let prekey_id = r.u32()?;
        if prekey_id == 0 {
            return Err(oor(Field::PrekeyId, 3));
        }
        let ek_a = *r.array::<32>()?;
        let ct_s = Box::new(*r.array::<XWH_CIPHERTEXT_LEN>()?);
        let ct_d = Box::new(*r.array::<XWING_CIPHERTEXT_LEN>()?);
        let e = r.bytes(mode.e_len())?.to_vec();
        let f = Box::new(*r.array::<ENVELOPE_LEN>()?);
        r.finish()?;
        Ok(Self { mode, prekey_id, ek_a, ct_s, ct_d, e, f })
    }
}

// ------------------------------------------------------------------------------------ envelopes

/// The first byte of an envelope says its type and, with it, the version of its layout (M1b §6.1).
pub const ETYPE_RATCHET: u8 = 0x11;
pub const ETYPE_CHUNK: u8 = 0x12;
/// Fragments: of a setup message, a contact request, a sealed invite bundle (M3 V8), and a
/// `ReintroNotice` (M5a §6.3), which is always one fragment.
pub const ETYPE_SETUP: u8 = 0x13;
pub const ETYPE_REQUEST: u8 = 0x14;
pub const ETYPE_INVITE_BUNDLE: u8 = 0x15;
pub const ETYPE_REINTRO: u8 = 0x16;
/// The end of a block, told to who was blocked (M5c layouts §5): always one fragment. (`0x17` is for
/// the groups' sender keys, M5b.)
pub const ETYPE_UNBLOCK: u8 = 0x18;

/// The objects that travel in fragments.
fn is_fragment(etype: u8) -> bool {
    matches!(etype, ETYPE_SETUP..=ETYPE_REINTRO | ETYPE_UNBLOCK)
}

/// Those that are never longer than one.
fn is_one_fragment(etype: u8) -> bool {
    matches!(etype, ETYPE_REINTRO | ETYPE_UNBLOCK)
}

/// One 400 B envelope (M1b §6). A bundle carries it under its cover (§6.7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Envelope {
    Ratchet(RatchetEnvelope),
    Chunk(ContentChunk),
    Fragment(Fragment),
}

/// Ratchet envelope (§6.2, C1): `type ‖ hint (8) ‖ C_h (76) ‖ C_b (315)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RatchetEnvelope {
    pub hint: [u8; 8],
    pub c_h: [u8; RATCHET_HEADER_LEN + 16],
    pub c_b: Box<[u8; RATCHET_BODY_LEN + 16]>,
}

impl RatchetEnvelope {
    /// The 9-byte prefix, also the header AD.
    pub fn prefix(&self) -> [u8; 9] {
        let mut p = [ETYPE_RATCHET; 9];
        p[1..].copy_from_slice(&self.hint);
        p
    }
    /// The header nonce: the last 12 bytes of the body tag (§5.7).
    pub fn header_nonce(&self) -> [u8; 12] {
        let mut n = [0u8; 12];
        if let Some(s) = self.c_b.get(RATCHET_BODY_LEN + 4..) {
            n.copy_from_slice(s);
        }
        n
    }
}

/// Fragment (§6.4). Its structure is checked here; whether it fits its `object_id`, or the list in
/// the first fragment, takes a hash (`hp-session`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fragment {
    /// The object's type, `ETYPE_SETUP` to `ETYPE_REINTRO`, or `ETYPE_UNBLOCK`.
    pub obj: u8,
    pub object_id: [u8; 8],
    pub part: FragmentPart,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FragmentPart {
    /// Fragment 0: it says how many there are, how long the object is, and what the others have to be.
    First {
        total_len: u16,
        /// The hashes of fragments 1 to `count - 1`.
        list: Vec<[u8; FRAGMENT_HASH_LEN]>,
        /// The first bytes of the object: what the list leaves of `FRAGMENT_FIRST_LEN`.
        data: Vec<u8>,
    },
    /// Fragment `index`, 1 to 32.
    Next { index: u8, data: Box<[u8; FRAGMENT_DATA_LEN]> },
}

impl Fragment {
    pub fn index(&self) -> u8 {
        match &self.part {
            FragmentPart::First { .. } => 0,
            FragmentPart::Next { index, .. } => *index,
        }
    }
}

/// Content chunk (§6.6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentChunk {
    pub content_id: [u8; 16],
    pub index: u16,
    pub count: u16,
    /// AEAD ciphertext of 363 B ‖ tag.
    pub sealed: Box<[u8; CONTENT_CHUNK_DATA_LEN + 16]>,
}

impl ContentChunk {
    /// Bytes 0..21, the chunk AEAD's AD.
    pub fn aad(&self) -> [u8; 21] {
        let mut a = [ETYPE_CHUNK; 21];
        a[1..17].copy_from_slice(&self.content_id);
        a[17..19].copy_from_slice(&self.index.to_be_bytes());
        a[19..21].copy_from_slice(&self.count.to_be_bytes());
        a
    }
}

impl Envelope {
    pub fn encode(&self) -> Result<[u8; ENVELOPE_LEN]> {
        let mut out = [0u8; ENVELOPE_LEN];
        let mut w = Writer::new(&mut out);
        match self {
            Envelope::Ratchet(e) => {
                w.u8(ETYPE_RATCHET)?;
                w.bytes(&e.hint)?;
                w.bytes(&e.c_h)?;
                w.bytes(&e.c_b[..])?;
            }
            Envelope::Chunk(c) => {
                if c.count == 0 || c.index >= c.count {
                    return Err(oor(Field::Kind, 17));
                }
                w.u8(ETYPE_CHUNK)?;
                w.bytes(&c.content_id)?;
                w.u16(c.index)?;
                w.u16(c.count)?;
                w.bytes(&c.sealed[..])?;
            }
            Envelope::Fragment(f) => {
                check_fragment(f)?;
                w.u8(f.obj)?;
                w.bytes(&f.object_id)?;
                w.u8(f.index())?;
                match &f.part {
                    FragmentPart::First { total_len, list, data } => {
                        w.u8(list.len() as u8 + 1)?;
                        w.u16(*total_len)?;
                        for h in list {
                            w.bytes(h)?;
                        }
                        w.bytes(data)?;
                    }
                    FragmentPart::Next { data, .. } => w.bytes(&data[..])?,
                }
            }
        }
        w.finish()?;
        Ok(out)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        if input.len() != ENVELOPE_LEN {
            return Err(WireError::new(ErrorKind::WrongFrameSize, 0));
        }
        let mut r = Reader::new(input);
        let e = match r.u8()? {
            ETYPE_RATCHET => {
                let hint = *r.array::<8>()?;
                let c_h = *r.array::<{ RATCHET_HEADER_LEN + 16 }>()?;
                let c_b = Box::new(*r.array::<{ RATCHET_BODY_LEN + 16 }>()?);
                Envelope::Ratchet(RatchetEnvelope { hint, c_h, c_b })
            }
            ETYPE_CHUNK => {
                let content_id = *r.array::<16>()?;
                let index = r.u16()?;
                let count = r.u16()?;
                if count == 0 || index >= count {
                    return Err(oor(Field::Kind, 17));
                }
                let sealed = Box::new(*r.array::<{ CONTENT_CHUNK_DATA_LEN + 16 }>()?);
                Envelope::Chunk(ContentChunk { content_id, index, count, sealed })
            }
            obj if is_fragment(obj) => {
                let object_id = *r.array::<8>()?;
                let index = r.u8()?;
                // before the number of fragments is known, and before any memory is taken
                if usize::from(index) >= FRAGMENTS_MAX || (is_one_fragment(obj) && index != 0) {
                    return Err(oor(Field::Kind, 9));
                }
                let part = if index == 0 {
                    let count = r.u8()?;
                    let total_len = r.u16()?;
                    if fragment_count(usize::from(total_len)) != Some(count) {
                        return Err(oor(Field::SetupLen, 10));
                    }
                    let mut list = Vec::with_capacity(usize::from(count) - 1);
                    for _ in 1..count {
                        list.push(*r.array::<FRAGMENT_HASH_LEN>()?);
                    }
                    let data = r.bytes(FRAGMENT_FIRST_LEN - FRAGMENT_HASH_LEN * list.len())?.to_vec();
                    FragmentPart::First { total_len, list, data }
                } else {
                    FragmentPart::Next { index, data: Box::new(*r.array::<FRAGMENT_DATA_LEN>()?) }
                };
                let f = Fragment { obj, object_id, part };
                check_fragment(&f)?;
                Envelope::Fragment(f)
            }
            _ => return Err(WireError::new(ErrorKind::UnknownType, 0)),
        };
        r.finish()?;
        Ok(e)
    }
}

fn check_fragment(f: &Fragment) -> Result<()> {
    if !is_fragment(f.obj) {
        return Err(oor(Field::Kind, 0));
    }
    match &f.part {
        FragmentPart::First { total_len, list, data } => {
            let tl = usize::from(*total_len);
            let count = list.len() + 1;
            if fragment_count(tl).map(usize::from) != Some(count) || (is_one_fragment(f.obj) && count != 1) {
                return Err(oor(Field::SetupLen, 10));
            }
            if data.len() != FRAGMENT_FIRST_LEN - FRAGMENT_HASH_LEN * list.len() {
                return Err(oor(Field::SetupLen, 13));
            }
            // with others, the padding is in the last one: `hp-session` sees it when all are here
            if count == 1 && data.get(tl..).is_some_and(|s| s.iter().any(|&b| b != 0)) {
                return Err(WireError::new(ErrorKind::PaddingNonZero, 13 + tl));
            }
        }
        FragmentPart::Next { index, .. } => {
            if *index == 0 || usize::from(*index) >= FRAGMENTS_MAX || is_one_fragment(f.obj) {
                return Err(oor(Field::Kind, 9));
            }
        }
    }
    Ok(())
}

// ----------------------------------------------------------------------- ratchet header and body

/// Braid message types (M1b §5.5).
pub mod pq_type {
    pub const NONE: u8 = 0;
    pub const HDR: u8 = 1;
    pub const EK: u8 = 2;
    pub const EK_CT1_ACK: u8 = 3;
    pub const CT1_ACK: u8 = 4;
    pub const CT1: u8 = 5;
    pub const CT2: u8 = 6;
    /// Whether the type carries pieces.
    pub const fn has_data(t: u8) -> bool {
        matches!(t, HDR | EK | EK_CT1_ACK | CT1 | CT2)
    }
}

/// Ratchet header plaintext `H` (60 B, M1b §5.7, C1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RatchetHeader {
    pub ec_dh: [u8; 32],
    pub ec_pn: u32,
    pub ec_n: u32,
    pub pq_epoch: u64,
    pub pq_type: u8,
    pub pq_pn: u32,
    pub pq_n: u32,
    pub start: u16,
    pub n: u8,
}

impl RatchetHeader {
    fn validate(&self) -> Result<()> {
        if self.pq_epoch == 0 {
            return Err(oor(Field::Version, 40));
        }
        if self.pq_type > pq_type::CT2 {
            return Err(oor(Field::Kind, 48));
        }
        if usize::from(self.n) > PQ_PIECES_MAX {
            return Err(oor(Field::Kind, 59));
        }
        if pq_type::has_data(self.pq_type) {
            if self.n == 0 {
                return Err(oor(Field::Kind, 59));
            }
        } else if self.n != 0 || self.start != 0 {
            return Err(oor(Field::Kind, 57));
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<[u8; RATCHET_HEADER_LEN]> {
        self.validate()?;
        let mut out = [0u8; RATCHET_HEADER_LEN];
        let mut w = Writer::new(&mut out);
        w.bytes(&self.ec_dh)?;
        w.u32(self.ec_pn)?;
        w.u32(self.ec_n)?;
        w.u64(self.pq_epoch)?;
        w.u8(self.pq_type)?;
        w.u32(self.pq_pn)?;
        w.u32(self.pq_n)?;
        w.u16(self.start)?;
        w.u8(self.n)?;
        w.finish()?;
        Ok(out)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        let h = Self {
            ec_dh: *r.array::<32>()?,
            ec_pn: r.u32()?,
            ec_n: r.u32()?,
            pq_epoch: r.u64()?,
            pq_type: r.u8()?,
            pq_pn: r.u32()?,
            pq_n: r.u32()?,
            start: r.u16()?,
            n: r.u8()?,
        };
        r.finish()?;
        h.validate()?;
        Ok(h)
    }
}

/// Body plaintext `P` (306 B): `pieces (32 n) ‖ u16 len ‖ dm ‖ zeros`.
pub fn encode_body(pieces: &[[u8; PQ_PIECE_LEN]], dm: &[u8]) -> Result<[u8; RATCHET_BODY_LEN]> {
    let used = pieces.len() * PQ_PIECE_LEN + 2 + dm.len();
    if used > RATCHET_BODY_LEN || dm.len() > u16::MAX as usize {
        return Err(oor(Field::SetupLen, 0));
    }
    let mut out = [0u8; RATCHET_BODY_LEN];
    let mut w = Writer::new(&mut out);
    for p in pieces {
        w.bytes(p)?;
    }
    w.u16(dm.len() as u16)?;
    w.bytes(dm)?;
    w.zeros(RATCHET_BODY_LEN - used)?;
    w.finish()?;
    Ok(out)
}

/// Splits a body plaintext with `n` pieces.
pub fn decode_body(input: &[u8], n: u8) -> Result<(Vec<[u8; PQ_PIECE_LEN]>, Vec<u8>)> {
    if input.len() != RATCHET_BODY_LEN || usize::from(n) > PQ_PIECES_MAX {
        return Err(WireError::new(ErrorKind::WrongOutputSize, 0));
    }
    let mut r = Reader::new(input);
    let mut pieces = Vec::with_capacity(usize::from(n));
    for _ in 0..n {
        pieces.push(*r.array::<PQ_PIECE_LEN>()?);
    }
    let at = r.offset();
    let len = usize::from(r.u16()?);
    if len > r.remaining() {
        return Err(oor(Field::SetupLen, at));
    }
    let dm = r.bytes(len)?.to_vec();
    let pad = r.remaining();
    r.zeros(pad, ErrorKind::PaddingNonZero)?;
    r.finish()?;
    Ok((pieces, dm))
}

// ------------------------------------------------------------------------------ device message

/// Device message types (§7.1).
pub mod dtype {
    pub const INLINE: u8 = 0x01;
    pub const POINTER: u8 = 0x02;
    pub const ACK: u8 = 0x03;
    pub const SETUP: u8 = 0x04;
    /// A content object never stored in the graph nor re-sent: typing indicators (M3 spec §6.7).
    pub const EPHEMERAL: u8 = 0x05;
}

/// The body of a device message.
#[derive(Debug)]
pub enum DmBody {
    /// A content object's bytes (it may hold secrets, such as a `SYNC`'s invite seed or mailbox
    /// key: wiped on drop).
    Inline(zeroize::Zeroizing<Vec<u8>>),
    Pointer { ck: SecretKey32, content_hash: [u8; 32], content_len: u32, count: u16 },
    Ack,
    /// `F`'s message (M1b §3.7 rule 1): the session's number, the highest number its sender knew with
    /// this peer device before, and nothing or a content object.
    Setup { number: u64, known: u64, content: Option<Vec<u8>> },
    /// One content object of an ephemeral type (Typing); M3 V6.
    Ephemeral(Vec<u8>),
}

/// M1b §7.1: `1 <= number < 2^62`, and `known` is below it (its sender chose a greater number than
/// every one it knew).
fn valid_number(number: u64, known: u64) -> bool {
    number < SESSION_NUMBER_LIMIT && known < number
}

/// Device message (§7.1, C4, C6).
#[derive(Debug)]
pub struct DeviceMessage {
    /// Present iff `self_sync`.
    pub conv_peer: Option<[u8; 32]>,
    /// Present iff `resend`.
    pub orig_device: Option<[u8; 16]>,
    /// Flags bit 2 (M5a §4.5 rule A): the body is `conv_peer`'s content, sent by its device
    /// `orig_device`, forwarded between own devices. Valid only with `self_sync` and `resend`
    /// (both `conv_peer` and `orig_device` present) and an Inline or Pointer body.
    pub forward: bool,
    pub body: DmBody,
}

impl DeviceMessage {
    /// The encoding, wiped on drop: it holds the content object or a pointer's key. Sized up front,
    /// so no growth leaves an unwiped copy behind.
    pub fn encode(&self) -> Result<zeroize::Zeroizing<Vec<u8>>> {
        let body_len = match &self.body {
            DmBody::Inline(c) => c.len(),
            DmBody::Pointer { .. } => 32 + 32 + 4 + 2,
            DmBody::Ack => 0,
            DmBody::Setup { content, .. } => 8 + 8 + content.as_ref().map_or(0, |c| c.len()),
            DmBody::Ephemeral(c) => c.len(),
        };
        let len = 2 + if self.conv_peer.is_some() { 32 } else { 0 } + if self.orig_device.is_some() { 16 } else { 0 } + body_len;
        let mut v = zeroize::Zeroizing::new(Vec::with_capacity(len));
        let dt = match &self.body {
            DmBody::Inline(_) => dtype::INLINE,
            DmBody::Pointer { .. } => dtype::POINTER,
            DmBody::Ack => dtype::ACK,
            DmBody::Setup { .. } => dtype::SETUP,
            DmBody::Ephemeral(_) => dtype::EPHEMERAL,
        };
        if self.forward && (self.conv_peer.is_none() || self.orig_device.is_none() || !matches!(self.body, DmBody::Inline(_) | DmBody::Pointer { .. })) {
            return Err(oor(Field::Flags, 1));
        }
        // a setup without content is about no conversation (M1b §3.4 step 7)
        if self.conv_peer.is_some() && matches!(self.body, DmBody::Setup { content: None, .. }) {
            return Err(oor(Field::Flags, 1));
        }
        v.push(dt);
        v.push(u8::from(self.conv_peer.is_some()) | (u8::from(self.orig_device.is_some()) << 1) | (u8::from(self.forward) << 2));
        if let Some(p) = &self.conv_peer {
            v.extend_from_slice(p);
        }
        if let Some(d) = &self.orig_device {
            v.extend_from_slice(d);
        }
        match &self.body {
            DmBody::Inline(c) => {
                if c.is_empty() {
                    return Err(oor(Field::SetupLen, v.len()));
                }
                v.extend_from_slice(c)
            }
            DmBody::Pointer { ck, content_hash, content_len, count } => {
                if *content_len == 0 || *count == 0 {
                    return Err(oor(Field::SetupLen, v.len()));
                }
                v.extend_from_slice(ck.expose_secret());
                v.extend_from_slice(content_hash);
                v.extend_from_slice(&content_len.to_be_bytes());
                v.extend_from_slice(&count.to_be_bytes());
            }
            DmBody::Ack => {}
            DmBody::Setup { number, known, content } => {
                if !valid_number(*number, *known) {
                    return Err(oor(Field::SessionNumber, v.len()));
                }
                v.extend_from_slice(&number.to_be_bytes());
                v.extend_from_slice(&known.to_be_bytes());
                if let Some(c) = content {
                    v.extend_from_slice(c)
                }
            }
            DmBody::Ephemeral(c) => {
                if c.is_empty() {
                    return Err(oor(Field::SetupLen, v.len()));
                }
                v.extend_from_slice(c)
            }
        }
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        let dt = r.u8()?;
        let flags = r.u8()?;
        if flags & !7 != 0 {
            return Err(WireError::new(ErrorKind::ReservedNonZero, 1));
        }
        // M5a §4.5: `forward` only with `self_sync` and `resend`
        let forward = flags & 4 != 0;
        if forward && flags & 3 != 3 {
            return Err(oor(Field::Flags, 1));
        }
        let conv_peer = if flags & 1 != 0 { Some(*r.array::<32>()?) } else { None };
        let orig_device = if flags & 2 != 0 { Some(*r.array::<16>()?) } else { None };
        let at = r.offset();
        let body = match dt {
            dtype::INLINE => {
                let rest = r.bytes(r.remaining())?;
                if rest.is_empty() {
                    return Err(oor(Field::SetupLen, at));
                }
                // the body is exactly one content object (self-delimiting: no trailing bytes)
                ContentObject::decode(rest)?;
                DmBody::Inline(zeroize::Zeroizing::new(rest.to_vec()))
            }
            dtype::POINTER => {
                let ck = SecretKey32::from_bytes(*r.array::<32>()?);
                let content_hash = *r.array::<32>()?;
                let content_len = r.u32()?;
                let count = r.u16()?;
                let need = (content_len as usize).div_ceil(CONTENT_CHUNK_DATA_LEN);
                if content_len == 0 || usize::from(count) != need {
                    return Err(oor(Field::SetupLen, at));
                }
                DmBody::Pointer { ck, content_hash, content_len, count }
            }
            dtype::ACK => DmBody::Ack,
            dtype::SETUP => {
                let (number, known) = (r.u64()?, r.u64()?);
                if !valid_number(number, known) {
                    return Err(oor(Field::SessionNumber, at));
                }
                let rest = r.bytes(r.remaining())?;
                if !rest.is_empty() {
                    ContentObject::decode(rest)?;
                }
                DmBody::Setup { number, known, content: if rest.is_empty() { None } else { Some(rest.to_vec()) } }
            }
            dtype::EPHEMERAL => {
                let rest = r.bytes(r.remaining())?;
                // exactly one content object, of an ephemeral type
                let c = ContentObject::decode(rest)?;
                if c.ctype != ctype::TYPING {
                    return Err(oor(Field::Kind, at));
                }
                DmBody::Ephemeral(rest.to_vec())
            }
            _ => return Err(WireError::new(ErrorKind::UnknownType, 0)),
        };
        r.finish()?;
        if orig_device.is_some() && !matches!(body, DmBody::Inline(_) | DmBody::Pointer { .. }) {
            return Err(oor(Field::Flags, 1));
        }
        if conv_peer.is_some() && matches!(body, DmBody::Setup { content: None, .. }) {
            return Err(oor(Field::Flags, 1));
        }
        Ok(Self { conv_peer, orig_device, forward, body })
    }
}

// ------------------------------------------------------------------------------ content object

/// Content types (§9.2).
pub mod ctype {
    pub const TEXT: u8 = 0x01;
    pub const REPLY: u8 = 0x02;
    pub const REACTION: u8 = 0x03;
    pub const EDIT: u8 = 0x04;
    pub const DELETE: u8 = 0x05;
    pub const DELIVERED: u8 = 0x06;
    pub const READ: u8 = 0x07;
    pub const DISAPPEARING: u8 = 0x08;
    pub const GAP_REQUEST: u8 = 0x09;
    pub const MANIFEST: u8 = 0x10;
    pub const PREKEY: u8 = 0x11;
    pub const ADDRESS_KEY_SET: u8 = 0x12;
    pub const STALE_VERSION: u8 = 0x13;
    /// M4 §15.15: a link binding, `kind (1) ‖ value (16)`: kind 0 comes from the end that dialed
    /// the link, kind 1 from the end that accepted it; `value = keyed_hash(derive_key(
    /// ROUTE_LINK_BINDING, link_secret ‖ kind), account_id ‖ device_id)[..16]` with the sending
    /// device's ids. A control type, never shown.
    pub const LINK_BINDING: u8 = 0x14;
    /// M5a §4.1: one `sync::SyncOp`, to own other devices only. A control type, never shown.
    pub const SYNC: u8 = 0x15;
    /// M5a §5.2: `sync::MailboxAsk`.
    pub const MAILBOX_ASK: u8 = 0x16;
    /// M5a §5.2: `sync::MailboxAnswer`.
    pub const MAILBOX_ANSWER: u8 = 0x17;
    /// M5a §5.2: `sync::MailboxRelease`.
    pub const MAILBOX_RELEASE: u8 = 0x18;
    /// M5a §6.1: `sync::MailboxBackup`, one backup piece.
    pub const MAILBOX_BACKUP: u8 = 0x19;
    /// M5a §6.1: `sync::MailboxBackupRetag`, the weekly retag of an unchanged backup.
    pub const MAILBOX_BACKUP_RETAG: u8 = 0x1A;
    /// M5a §4.5 rule A: `n (1, 1..=HAVE_IDS_MAX) ‖ ids (8 B each)`, the ids of a contact's
    /// messages that an own device holds, offered to a newly linked own device. Between own
    /// devices only, in the contact's conversation. A control type, never shown.
    pub const HAVE_IDS: u8 = 0x1B;
    /// M5a §6.1: `sync::MailboxBackupHeld`, a mailbox's answer to a whole backup post or a retag.
    pub const MAILBOX_BACKUP_HELD: u8 = 0x1C;
    /// M5a §4.6: `pair::PairKeyMsg`, the key by which two own devices prove a link to each other, or
    /// its confirmation. From one own device to the other, in the own conversation; never a sync
    /// op, which would reach the third device. A control type, never shown. (`0x1C` is
    /// `MAILBOX_BACKUP_HELD`, step 6e.)
    pub const PAIR_KEY: u8 = 0x1D;
    /// M1b §6.7: `sync::MailboxFetched`, the bundles that an owner's device has got and gives no ack
    /// for. To that mailbox's device alone, on its bound link. A control type, never shown.
    pub const MAILBOX_FETCHED: u8 = 0x1E;
    /// M5c §2.1: `block::BlockNotice`, "you're blocked". To one device, never makes a session, and
    /// counts only from a device of that account's manifest that stands. A control type.
    pub const BLOCK_NOTICE: u8 = 0x1F;
    /// M5c §3.2: `block::Marks`, the sending device's marks for the account that it writes to. To all
    /// of that account's devices. A control type, never shown.
    pub const MARKS: u8 = 0x20;
    /// M5c §3.2: `block::MarkList`, the list behind the sender's personal link, with their first
    /// answer. To one device. A control type, never shown.
    pub const DOOR_LIST: u8 = 0x21;
    /// Typing indicator; only inside an Ephemeral device message (M3 spec §6.2).
    pub const TYPING: u8 = 0x0A;
    /// Text with a link preview (M3 spec §6.2).
    pub const TEXT_PREVIEW: u8 = 0x0B;
}

/// Limits of a link preview (M3 spec §6.2; HLD §17).
pub const PREVIEW_URL_MAX: usize = 2048;
pub const PREVIEW_TITLE_MAX: usize = 200;
pub const PREVIEW_DESC_MAX: usize = 500;

/// Content object (§9.1). The payload is wiped on drop, because `SYNC`, `MAILBOX_ASK`,
/// `MAILBOX_BACKUP`, `PAIR_KEY` (M5a §7.4) and `BLOCK_NOTICE` payloads carry keys, and `Debug` prints
/// only its length.
#[derive(Clone, PartialEq, Eq)]
pub struct ContentObject {
    pub ctype: u8,
    pub sent_ms: u64,
    /// 0..=4, distinct.
    pub parents: Vec<[u8; 8]>,
    pub payload: Vec<u8>,
}

impl Drop for ContentObject {
    fn drop(&mut self) {
        self.payload.zeroize();
    }
}

impl core::fmt::Debug for ContentObject {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ContentObject")
            .field("ctype", &self.ctype)
            .field("sent_ms", &self.sent_ms)
            .field("parents", &self.parents)
            .field("payload_len", &self.payload.len())
            .finish()
    }
}

impl ContentObject {
    pub fn encode(&self) -> Result<Vec<u8>> {
        if self.parents.len() > 4 || self.payload.len() > u16::MAX as usize {
            return Err(oor(Field::SetupLen, 11));
        }
        for (i, p) in self.parents.iter().enumerate() {
            if self.parents.iter().take(i).any(|q| q == p) {
                return Err(WireError::new(ErrorKind::Duplicate(Field::Device), 12 + 8 * i));
            }
        }
        let mut v = Vec::with_capacity(13 + 8 * self.parents.len() + self.payload.len());
        v.push(0x01);
        v.push(self.ctype);
        v.extend_from_slice(&self.sent_ms.to_be_bytes());
        v.push(self.parents.len() as u8);
        for p in &self.parents {
            v.extend_from_slice(p);
        }
        v.extend_from_slice(&(self.payload.len() as u16).to_be_bytes());
        v.extend_from_slice(&self.payload);
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        if r.u8()? != 0x01 {
            return Err(WireError::new(ErrorKind::UnknownVersion, 0));
        }
        let ctype = r.u8()?;
        let sent_ms = r.u64()?;
        let pc = r.u8()?;
        if pc > 4 {
            return Err(oor(Field::DeviceCount, 10));
        }
        let mut parents: Vec<[u8; 8]> = Vec::with_capacity(usize::from(pc));
        for i in 0..usize::from(pc) {
            let p = *r.array::<8>()?;
            if parents.contains(&p) {
                return Err(WireError::new(ErrorKind::Duplicate(Field::Device), 11 + 8 * i));
            }
            parents.push(p);
        }
        let len = usize::from(r.u16()?);
        let payload = r.bytes(len)?.to_vec();
        r.finish()?;
        let c = Self { ctype, sent_ms, parents, payload };
        Content::parse(&c)?;
        Ok(c)
    }
}

/// Parsed content payloads (§9.2). Structural checks only; the receiver rules that need state
/// (edit window, authorship) are in `hp-session`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    Text(String),
    /// `target ‖ text`: only the id of the message it answers, none of its text.
    Reply { target: [u8; 8], text: String },
    Reaction { target: [u8; 8], add: bool, emoji: String },
    Edit { target: [u8; 8], text: String },
    Delete { target: [u8; 8] },
    Delivered(Vec<[u8; 8]>),
    Read(Vec<[u8; 8]>),
    Disappearing { seconds: u32 },
    GapRequest(Vec<[u8; 8]>),
    Manifest(Vec<u8>),
    Prekey(Vec<u8>),
    AddressKeySet(Vec<u8>),
    StaleVersion(u64),
    /// `answer`: kind 1, from the end that accepted the link.
    LinkBinding { answer: bool, value: [u8; 16] },
    Typing(bool),
    TextPreview { text: String, url: String, title: String, description: String },
    /// A valid `sync::SyncOp`. It may hold secrets, so no copy is kept here: decode the payload
    /// with `SyncOp::decode`.
    Sync,
    /// A valid `sync::MailboxAsk` (holds `mbox_key`; decode the payload with `MailboxAsk::decode`).
    MailboxAsk,
    MailboxAnswer { slot: u8, accept: bool },
    MailboxRelease { slot: u8 },
    MailboxFetched,
    /// A valid `sync::MailboxBackup` (decode the payload with `MailboxBackup::decode`).
    MailboxBackup,
    /// A valid `sync::MailboxBackupRetag` (decode the payload with `MailboxBackupRetag::decode`).
    MailboxBackupRetag,
    MailboxBackupHeld(crate::sync::MailboxBackupHeld),
    /// M5a §4.5: the message ids an own device offers.
    HaveIds(Vec<[u8; 8]>),
    /// A valid `pair::PairKeyMsg` (it may hold the key; decode the payload with
    /// `PairKeyMsg::decode`).
    PairKey,
    /// A valid `block::BlockNotice` (it holds the block's secret; decode the payload with
    /// `BlockNotice::decode`).
    BlockNotice,
    Marks(crate::block::Marks),
    DoorList(crate::block::MarkList),
}

fn utf8(b: &[u8], at: usize) -> Result<String> {
    String::from_utf8(b.to_vec()).map_err(|_| oor(Field::Name, at))
}

fn ids(r: &mut Reader<'_>, max: u8) -> Result<Vec<[u8; 8]>> {
    let at = r.offset();
    let n = r.u8()?;
    if n == 0 || n > max {
        return Err(oor(Field::DeviceCount, at));
    }
    let mut v = Vec::with_capacity(usize::from(n));
    for _ in 0..n {
        v.push(*r.array::<8>()?);
    }
    Ok(v)
}

impl Content {
    pub fn parse(c: &ContentObject) -> Result<Self> {
        let p = &c.payload;
        let mut r = Reader::new(p);
        let out = match c.ctype {
            ctype::TEXT => {
                if p.is_empty() {
                    return Err(oor(Field::Name, 0));
                }
                let t = utf8(r.bytes(p.len())?, 0)?;
                Content::Text(t)
            }
            ctype::REPLY => {
                let target = *r.array::<8>()?;
                let rest = r.remaining();
                let text = utf8(r.bytes(rest)?, 8)?;
                if text.is_empty() {
                    return Err(oor(Field::Name, 8));
                }
                Content::Reply { target, text }
            }
            ctype::REACTION => {
                let target = *r.array::<8>()?;
                let op = r.u8()?;
                if op != 1 && op != 2 {
                    return Err(oor(Field::Kind, 8));
                }
                let el = r.u8()?;
                if el == 0 || el > 32 {
                    return Err(oor(Field::Name, 9));
                }
                let emoji = utf8(r.bytes(usize::from(el))?, 10)?;
                Content::Reaction { target, add: op == 1, emoji }
            }
            ctype::EDIT => {
                let target = *r.array::<8>()?;
                let rest = r.remaining();
                let text = utf8(r.bytes(rest)?, 8)?;
                if text.is_empty() {
                    return Err(oor(Field::Name, 8));
                }
                Content::Edit { target, text }
            }
            ctype::DELETE => Content::Delete { target: *r.array::<8>()? },
            ctype::DELIVERED => Content::Delivered(ids(&mut r, 50)?),
            ctype::READ => Content::Read(ids(&mut r, 50)?),
            ctype::DISAPPEARING => {
                let s = r.u32()?;
                if s != 0 && !(3600..=2_419_200).contains(&s) {
                    return Err(oor(Field::Expiry, 0));
                }
                Content::Disappearing { seconds: s }
            }
            ctype::GAP_REQUEST => Content::GapRequest(ids(&mut r, 40)?),
            ctype::MANIFEST => Content::Manifest(r.bytes(p.len())?.to_vec()),
            ctype::PREKEY => Content::Prekey(r.bytes(p.len())?.to_vec()),
            ctype::ADDRESS_KEY_SET => Content::AddressKeySet(r.bytes(p.len())?.to_vec()),
            ctype::STALE_VERSION => Content::StaleVersion(r.u64()?),
            ctype::LINK_BINDING => {
                let kind = r.u8()?;
                if kind > 1 {
                    return Err(oor(Field::Kind, 0));
                }
                Content::LinkBinding { answer: kind == 1, value: *r.array::<16>()? }
            }
            ctype::TYPING => {
                let on = r.u8()?;
                if on > 1 {
                    return Err(oor(Field::Kind, 0));
                }
                Content::Typing(on == 1)
            }
            ctype::TEXT_PREVIEW => {
                let tl = usize::from(r.u16()?);
                let text = utf8(r.bytes(tl)?, 2)?;
                if text.is_empty() {
                    return Err(oor(Field::Name, 2));
                }
                let at = r.offset();
                let ul = usize::from(r.u16()?);
                if ul == 0 || ul > PREVIEW_URL_MAX {
                    return Err(oor(Field::Name, at));
                }
                let url = utf8(r.bytes(ul)?, at + 2)?;
                if !url.starts_with("https://") {
                    return Err(oor(Field::Name, at + 2));
                }
                let at = r.offset();
                let tl = usize::from(r.u8()?);
                if tl > PREVIEW_TITLE_MAX {
                    return Err(oor(Field::Name, at));
                }
                let title = utf8(r.bytes(tl)?, at + 1)?;
                let at = r.offset();
                let dl = usize::from(r.u16()?);
                if dl > PREVIEW_DESC_MAX {
                    return Err(oor(Field::Name, at));
                }
                let description = utf8(r.bytes(dl)?, at + 2)?;
                if title.is_empty() && description.is_empty() {
                    return Err(oor(Field::Name, at));
                }
                Content::TextPreview { text, url, title, description }
            }
            ctype::SYNC => {
                crate::sync::SyncOp::decode(r.bytes(p.len())?)?;
                Content::Sync
            }
            ctype::MAILBOX_ASK => {
                crate::sync::MailboxAsk::decode(r.bytes(p.len())?)?;
                Content::MailboxAsk
            }
            ctype::MAILBOX_ANSWER => {
                let a = crate::sync::MailboxAnswer::decode(r.bytes(p.len())?)?;
                Content::MailboxAnswer { slot: a.slot, accept: a.accept }
            }
            ctype::MAILBOX_RELEASE => Content::MailboxRelease { slot: crate::sync::MailboxRelease::decode(r.bytes(p.len())?)?.slot },
            ctype::MAILBOX_BACKUP => {
                crate::sync::MailboxBackup::decode(r.bytes(p.len())?)?;
                Content::MailboxBackup
            }
            ctype::MAILBOX_BACKUP_RETAG => {
                crate::sync::MailboxBackupRetag::decode(r.bytes(p.len())?)?;
                Content::MailboxBackupRetag
            }
            ctype::MAILBOX_BACKUP_HELD => Content::MailboxBackupHeld(crate::sync::MailboxBackupHeld::decode(r.bytes(p.len())?)?),
            ctype::MAILBOX_FETCHED => {
                crate::sync::MailboxFetched::decode(r.bytes(p.len())?)?;
                Content::MailboxFetched
            }
            ctype::HAVE_IDS => Content::HaveIds(ids(&mut r, HAVE_IDS_MAX as u8)?),
            ctype::PAIR_KEY => {
                crate::pair::PairKeyMsg::decode(r.bytes(p.len())?)?;
                Content::PairKey
            }
            ctype::BLOCK_NOTICE => {
                crate::block::BlockNotice::decode(r.bytes(p.len())?)?;
                Content::BlockNotice
            }
            ctype::MARKS => Content::Marks(crate::block::Marks::decode(r.bytes(p.len())?)?),
            ctype::DOOR_LIST => Content::DoorList(crate::block::MarkList::decode(r.bytes(p.len())?)?),
            _ => return Err(WireError::new(ErrorKind::UnknownType, 1)),
        };
        r.finish()?;
        Ok(out)
    }
}
