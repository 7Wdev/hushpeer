//! Groups on the wire (docs/spec/M5b-layouts.md §2, §3, §5): the parts of a message and the two
//! ways that they travel, control objects, sealed objects, and the messages between two linked
//! members. Operations are in [`crate::group_op`], records of own devices in
//! [`crate::group_records`]. Structure only: keys, tags and hashes are `hp_crypto::group`'s, and
//! the rules are `hp-group`'s.
//!
//! Nothing calls these yet. The types in `session.rs`, `sync.rs`, `devlink.rs` and `backup.rs` that
//! these layouts belong in don't know them, so a node of today refuses every one of them.
//!
//! *`Debug` prints no key, tag, id or content.*

use core::fmt;

use zeroize::Zeroizing;

use crate::backup::BackupPiece;
use crate::beacon::{get_anchors, put_anchors, ObjectRef};
use crate::codec::{Reader, Writer};
use crate::consts::{
    ACCOUNT_ID_LEN, AEAD_TAG_LEN, BACKUP_PIECE_MAX, DEVICE_ID_LEN, ENVELOPE_LEN, GROUP_ASK_MESSAGES, GROUP_ASK_OPS, GROUP_HEADS_MESSAGES, GROUP_HEADS_OPS, GROUP_LINK_ASK_MAX, GROUP_OBJECT_MAX,
    GROUP_PARTS_MAX, GROUP_PART_DATA_BIG, GROUP_PART_DATA_RESENT, GROUP_PART_DATA_SMALL, GROUP_PART_HEADER_LEN, GROUP_PLAIN_LEN, MAILBOXES_MAX, MANIFEST_OBJECT_PIECES_MAX, OBJECT_REF_LEN,
    ROUTE_MSG_PARTS_MAX, SENDER_KEY_ROTATION_MSGS, SUITE_V2, XNONCE_LEN,
};
use crate::error::{ErrorKind, Field, Result, WireError};
use crate::identity::SecretKey32;
use crate::presence::Anchor;
use crate::route::PART_HEADER_LEN;
use crate::session::ctype;

/// Envelope type: a message under its writer's sender key.
pub const ETYPE_GROUP: u8 = 0x17;
/// Device message type: a part of a group's message in a session.
pub const DTYPE_GROUP: u8 = 0x06;
/// The channel of link-control frames between two linked members.
pub const CHANNEL_GROUP: u8 = 0x06;
/// The second byte of a group object's associated data.
pub const GROUP_OBJECT_AD_TYPE: u8 = 0x12;
/// `ver` of a message on [`CHANNEL_GROUP`].
pub const GROUP_LINK_VERSION: u8 = 0x01;

/// Content types of groups (§2.3, §3). None can create a session.
pub mod group_ctype {
    /// Long content: the payload is an object at the writer's anchors. Shown, so below 0x10.
    pub const LONG: u8 = 0x0D;
    pub const OP_NOTICE: u8 = 0x28;
    pub const SENDER_KEY: u8 = 0x29;
    pub const HELLO: u8 = 0x2A;
    pub const ASK: u8 = 0x2B;
    pub const HEADS: u8 = 0x2C;
    pub const SECRET: u8 = 0x2D;
    pub const WELCOME: u8 = 0x2E;
    pub const MAILBOX_GROUP_KEY: u8 = 0x2F;
}

pub(crate) fn oor(f: Field, at: usize) -> WireError {
    WireError::new(ErrorKind::OutOfRange(f), at)
}

pub(crate) fn key(r: &mut Reader<'_>) -> Result<SecretKey32> {
    Ok(SecretKey32::from_bytes(*r.array()?))
}

pub(crate) fn flag(r: &mut Reader<'_>) -> Result<bool> {
    let at = r.offset();
    match r.u8()? {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(oor(Field::GroupValue, at)),
    }
}

/// Each before the next, so none twice.
fn check_ascending<const N: usize>(l: &[[u8; N]], at: usize) -> Result<()> {
    for (i, w) in l.windows(2).enumerate() {
        if let [a, b] = w
            && a >= b
        {
            let k = if a == b { ErrorKind::Duplicate(Field::GroupId) } else { ErrorKind::NotSorted(Field::GroupId) };
            return Err(WireError::new(k, at + 1 + N * (i + 1)));
        }
    }
    Ok(())
}

/// `n (1) ‖ id × n`, at most `max`, ascending, none twice.
fn get_ids<const N: usize>(r: &mut Reader<'_>, max: usize) -> Result<Vec<[u8; N]>> {
    let at = r.offset();
    let l = get_list(r, max)?;
    check_ascending(&l, at)?;
    Ok(l)
}

fn put_ids<const N: usize>(v: &mut Vec<u8>, l: &[[u8; N]], max: usize) -> Result<()> {
    check_ascending(l, v.len())?;
    put_list(v, l, max)
}

/// `n (1) ‖ entry × n`, at most `max`, in the order in which they come.
fn get_list<const N: usize>(r: &mut Reader<'_>, max: usize) -> Result<Vec<[u8; N]>> {
    let at = r.offset();
    let n = usize::from(r.u8()?);
    if n > max {
        return Err(oor(Field::GroupLen, at));
    }
    let mut v = Vec::with_capacity(n);
    for _ in 0..n {
        v.push(*r.array()?);
    }
    Ok(v)
}

fn put_list<const N: usize>(v: &mut Vec<u8>, l: &[[u8; N]], max: usize) -> Result<()> {
    if l.len() > max {
        return Err(oor(Field::GroupLen, v.len()));
    }
    v.push(l.len() as u8);
    for e in l {
        v.extend_from_slice(e);
    }
    Ok(())
}

/// Where an object is and how to open it: `ObjectRef ‖ anchors`. The anchors stand in the order that
/// their author gave them.
pub struct Located {
    pub object: ObjectRef,
    pub anchors: Vec<Anchor>,
}

impl fmt::Debug for Located {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Located({} anchors)", self.anchors.len())
    }
}

/// Anchors beside an `ObjectRef` in a notice or a welcome, which have to fit one part.
pub const NOTICE_ANCHORS_MAX: usize = 2;

impl Located {
    pub(crate) fn put(&self, v: &mut Vec<u8>, most: usize) -> Result<()> {
        let at = v.len();
        self.object.put(v, at)?;
        if self.anchors.len() > most {
            return Err(oor(Field::AnchorCount, at + OBJECT_REF_LEN));
        }
        put_anchors(v, &self.anchors, at + OBJECT_REF_LEN)
    }

    pub(crate) fn get(r: &mut Reader<'_>, most: usize) -> Result<Self> {
        let object = ObjectRef::get(r)?;
        let at = r.offset();
        let anchors = get_anchors(r)?;
        if anchors.len() > most {
            return Err(oor(Field::AnchorCount, at));
        }
        Ok(Self { object, anchors })
    }
}

// ------------------------------------------------------------------------- a part of a message

/// `seq (8) ‖ part (1) ‖ parts (1) ‖ state_tag (8) ‖ secret_id (4) ‖ data` (§2.1).
#[derive(PartialEq, Eq)]
pub struct GroupPart {
    /// The device's counter for this group, the same in all parts of a message. 0 is a control object.
    pub seq: u64,
    /// From 0.
    pub part: u8,
    pub parts: u8,
    pub state_tag: [u8; 8],
    pub secret_id: [u8; 4],
    /// A piece of one content object, never empty.
    pub data: Zeroizing<Vec<u8>>,
}

impl fmt::Debug for GroupPart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GroupPart({} of {}, {} B)", self.part, self.parts, self.data.len())
    }
}

/// How much content a part holds on one of the two ways (§2.1). Every part but the last is full, so a
/// content has one way to be cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PartRoom {
    /// The only part of its message.
    alone: usize,
    /// One of more.
    full: usize,
}

impl PartRoom {
    /// In an envelope `0x17`.
    pub const BIG: Self = Self { alone: GROUP_PART_DATA_BIG, full: GROUP_PART_DATA_BIG };
    /// In a session. More than one part are cut as if they named the device that wrote them: another
    /// own device can then send them again as they were.
    pub const SMALL: Self = Self { alone: GROUP_PART_DATA_SMALL, full: GROUP_PART_DATA_RESENT };
    /// In a session, and naming that device.
    pub const RESENT: Self = Self { alone: GROUP_PART_DATA_RESENT, full: GROUP_PART_DATA_RESENT };

    /// The longest content that goes in parts.
    pub const fn longest(self) -> usize {
        self.full * GROUP_PARTS_MAX as usize
    }
}
const _: () = assert!(PartRoom::BIG.longest() == 2_264 && PartRoom::SMALL.longest() == 1_736);

impl GroupPart {
    fn check(&self, room: PartRoom) -> Result<()> {
        if self.parts == 0 || self.parts > GROUP_PARTS_MAX || self.part >= self.parts || (self.seq == 0 && self.parts != 1) {
            return Err(oor(Field::GroupPart, 8));
        }
        let len = self.data.len();
        let most = if self.parts == 1 { room.alone } else { room.full };
        if len == 0 || len > most || (self.part + 1 < self.parts && len != most) {
            return Err(oor(Field::GroupPart, GROUP_PART_HEADER_LEN));
        }
        Ok(())
    }

    pub(crate) fn put(&self, v: &mut Vec<u8>, room: PartRoom) -> Result<()> {
        self.check(room)?;
        v.extend_from_slice(&self.seq.to_be_bytes());
        v.extend_from_slice(&[self.part, self.parts]);
        v.extend_from_slice(&self.state_tag);
        v.extend_from_slice(&self.secret_id);
        v.extend_from_slice(&self.data);
        Ok(())
    }

    /// Reads the part that the next `len` bytes are.
    fn get(r: &mut Reader<'_>, len: usize, room: PartRoom) -> Result<Self> {
        let at = r.offset();
        let Some(data) = len.checked_sub(GROUP_PART_HEADER_LEN) else { return Err(oor(Field::GroupPart, at)) };
        let p = Self { seq: r.u64()?, part: r.u8()?, parts: r.u8()?, state_tag: *r.array()?, secret_id: *r.array()?, data: Zeroizing::new(r.bytes(data)?.to_vec()) };
        p.check(room).map_err(|e| WireError::new(e.kind, e.offset + at))?;
        Ok(p)
    }

    /// Cuts a content object into parts. Too long for `GROUP_PARTS_MAX` of them is an error: such a
    /// content goes as an object ([`LongContent`]).
    pub fn cut(content: &[u8], seq: u64, state_tag: [u8; 8], secret_id: [u8; 4], room: PartRoom) -> Result<Vec<Self>> {
        let full = if content.len() <= room.alone { room.alone } else { room.full };
        let parts = u8::try_from(content.len().div_ceil(full)).ok().filter(|n| (1..=GROUP_PARTS_MAX).contains(n)).ok_or(oor(Field::GroupPart, 0))?;
        let v: Vec<Self> = (0..parts).zip(content.chunks(full)).map(|(part, c)| Self { seq, part, parts, state_tag, secret_id, data: Zeroizing::new(c.to_vec()) }).collect();
        v.iter().try_for_each(|p| p.check(room))?;
        Ok(v)
    }
}

/// A part in a session (§2.1): `0x06 ‖ flags ‖ orig_device (16, with flag bit 1) ‖ group_ref (8) ‖
/// GroupPart`, the plaintext of one device message.
#[derive(PartialEq, Eq)]
pub struct GroupDm {
    /// An answer to a gap request: the device of the same account that wrote it.
    pub orig_device: Option<[u8; DEVICE_ID_LEN]>,
    /// The first 8 bytes of the `group_id`.
    pub group_ref: [u8; 8],
    pub part: GroupPart,
}

impl fmt::Debug for GroupDm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GroupDm(resent {}, {:?})", self.orig_device.is_some(), self.part)
    }
}

const DM_FLAG_RESEND: u8 = 0x02;

impl GroupDm {
    fn room(resent: bool) -> PartRoom {
        if resent { PartRoom::RESENT } else { PartRoom::SMALL }
    }

    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        let mut v = Zeroizing::new(Vec::with_capacity(2 + DEVICE_ID_LEN + 8 + GROUP_PART_HEADER_LEN + self.part.data.len()));
        v.push(DTYPE_GROUP);
        v.push(if self.orig_device.is_some() { DM_FLAG_RESEND } else { 0 });
        if let Some(d) = &self.orig_device {
            v.extend_from_slice(d);
        }
        v.extend_from_slice(&self.group_ref);
        self.part.put(&mut v, Self::room(self.orig_device.is_some()))?;
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        if r.u8()? != DTYPE_GROUP {
            return Err(WireError::new(ErrorKind::UnknownType, 0));
        }
        let flags = r.u8()?;
        if flags & !DM_FLAG_RESEND != 0 {
            return Err(WireError::new(ErrorKind::ReservedNonZero, 1));
        }
        let orig_device = if flags & DM_FLAG_RESEND != 0 { Some(*r.array()?) } else { None };
        let group_ref = *r.array()?;
        let n = r.remaining();
        let part = GroupPart::get(&mut r, n, Self::room(orig_device.is_some()))?;
        r.finish()?;
        Ok(Self { orig_device, group_ref, part })
    }
}

// -------------------------------------------------------------------------------- envelope 0x17

/// Places on the ring of 65 536, from `from` up to but without `to`, across the end if `to` is the
/// smaller one. `from = to` is the empty arc (§2.2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Arc {
    pub from: u16,
    pub to: u16,
}

impl Arc {
    pub fn is_empty(self) -> bool {
        self.from == self.to
    }

    /// Its number of places; the whole ring can't be said.
    pub fn len(self) -> u16 {
        self.to.wrapping_sub(self.from)
    }

    pub fn contains(self, place: u16) -> bool {
        place.wrapping_sub(self.from) < self.len()
    }

    fn put(self, v: &mut Vec<u8>) {
        v.extend_from_slice(&self.from.to_be_bytes());
        v.extend_from_slice(&self.to.to_be_bytes());
    }

    fn get(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self { from: r.u16()?, to: r.u16()? })
    }
}

const SEALED_LEN: usize = GROUP_PLAIN_LEN + AEAD_TAG_LEN;

/// The envelope `0x17`: `type ‖ arc (4) ‖ hint (8) ‖ sealed (387)`, 400 B.
#[derive(Clone, PartialEq, Eq)]
pub struct GroupEnvelope {
    /// Set anew by each helper; nothing covers it.
    pub arc: Arc,
    pub hint: [u8; 8],
    pub sealed: Box<[u8; SEALED_LEN]>,
}

impl fmt::Debug for GroupEnvelope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GroupEnvelope").field("arc", &self.arc).finish_non_exhaustive()
    }
}

impl GroupEnvelope {
    pub fn encode(&self) -> Result<[u8; ENVELOPE_LEN]> {
        let mut out = [0u8; ENVELOPE_LEN];
        let mut w = Writer::new(&mut out);
        w.u8(ETYPE_GROUP)?;
        w.u16(self.arc.from)?;
        w.u16(self.arc.to)?;
        w.bytes(&self.hint)?;
        w.bytes(&self.sealed[..])?;
        w.finish()?;
        Ok(out)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        if input.len() != ENVELOPE_LEN {
            return Err(WireError::new(ErrorKind::WrongFrameSize, 0));
        }
        let mut r = Reader::new(input);
        if r.u8()? != ETYPE_GROUP {
            return Err(WireError::new(ErrorKind::UnknownType, 0));
        }
        let e = Self { arc: Arc::get(&mut r)?, hint: *r.array()?, sealed: Box::new(*r.array()?) };
        r.finish()?;
        Ok(e)
    }

    /// The type and everything after the arc: what `hp_crypto::group::envelope_name` hashes to `E`, the
    /// same at everybody.
    pub fn without_arc(&self) -> [u8; ENVELOPE_LEN - 4] {
        let mut o = [ETYPE_GROUP; ENVELOPE_LEN - 4];
        let (head, sealed) = o.split_at_mut(9);
        if let Some(h) = head.get_mut(1..) {
            h.copy_from_slice(&self.hint);
        }
        sealed.copy_from_slice(&self.sealed[..]);
        o
    }
}

/// The associated data of an envelope, which its signature covers, too: `0x17 ‖ hint ‖ group_id ‖
/// account_id ‖ device_id ‖ u32(gen) ‖ u32(n)`.
pub fn group_message_ad(hint: &[u8; 8], group_id: &[u8; 32], account_id: &[u8; ACCOUNT_ID_LEN], device_id: &[u8; DEVICE_ID_LEN], generation: u32, n: u32) -> [u8; 97] {
    let mut a = [ETYPE_GROUP; 97];
    a[1..9].copy_from_slice(hint);
    a[9..41].copy_from_slice(group_id);
    a[41..73].copy_from_slice(account_id);
    a[73..89].copy_from_slice(device_id);
    a[89..93].copy_from_slice(&generation.to_be_bytes());
    a[93..].copy_from_slice(&n.to_be_bytes());
    a
}

/// What an envelope seals (371 B): `signature (64) ‖ len (2) ‖ GroupPart ‖ zeros`.
#[derive(PartialEq, Eq)]
pub struct GroupPlain {
    pub signature: [u8; 64],
    pub part: GroupPart,
}

impl fmt::Debug for GroupPlain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GroupPlain({:?})", self.part)
    }
}

impl GroupPlain {
    /// Everything after the signature, 307 B, which the writer signs after the associated data. The
    /// reader has the same as `plain[64..]`.
    pub fn rest(part: &GroupPart) -> Result<Zeroizing<Vec<u8>>> {
        let mut v = Zeroizing::new(Vec::with_capacity(GROUP_PLAIN_LEN - 64));
        v.extend_from_slice(&((GROUP_PART_HEADER_LEN + part.data.len()) as u16).to_be_bytes());
        part.put(&mut v, PartRoom::BIG)?;
        v.resize(GROUP_PLAIN_LEN - 64, 0);
        Ok(v)
    }

    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        let mut v = Zeroizing::new(Vec::with_capacity(GROUP_PLAIN_LEN));
        v.extend_from_slice(&self.signature);
        v.extend_from_slice(&Self::rest(&self.part)?);
        Ok(v)
    }

    pub fn decode(plain: &[u8]) -> Result<Self> {
        if plain.len() != GROUP_PLAIN_LEN {
            return Err(WireError::new(ErrorKind::WrongFrameSize, 0));
        }
        let mut r = Reader::new(plain);
        let signature = *r.array()?;
        let len = usize::from(r.u16()?);
        if len > r.remaining() {
            return Err(oor(Field::GroupLen, 64));
        }
        let part = GroupPart::get(&mut r, len, PartRoom::BIG)?;
        let n = r.remaining();
        r.zeros(n, ErrorKind::PaddingNonZero)?;
        r.finish()?;
        Ok(Self { signature, part })
    }
}

/// Long content (`0x0D`): `inner (1) ‖ ObjectRef ‖ anchors`. The object of kind 4 is the payload of
/// content type `inner`.
pub struct LongContent {
    pub inner: u8,
    pub at: Located,
}

impl fmt::Debug for LongContent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LongContent({:#04x})", self.inner)
    }
}

impl LongContent {
    fn inner_ok(t: u8) -> bool {
        matches!(t, ctype::TEXT | ctype::REPLY | ctype::EDIT | ctype::TEXT_PREVIEW)
    }

    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        if !Self::inner_ok(self.inner) {
            return Err(oor(Field::Kind, 0));
        }
        let mut v = Zeroizing::new(Vec::with_capacity(LOCATED_MAX + 1));
        v.push(self.inner);
        self.at.put(&mut v, usize::MAX)?;
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        let inner = r.u8()?;
        if !Self::inner_ok(inner) {
            return Err(oor(Field::Kind, 0));
        }
        let at = Located::get(&mut r, usize::MAX)?;
        r.finish()?;
        Ok(Self { inner, at })
    }
}

/// The longest `ObjectRef ‖ anchors`: buffers with a key are sized once.
pub(crate) const LOCATED_MAX: usize = OBJECT_REF_LEN + 1 + 3 * 50;

// ------------------------------------------------------------------------------ control objects

/// What a device asks another one for (`0x2B`). Ids are ascending, none twice.
#[derive(Clone, PartialEq, Eq)]
pub enum Ask {
    /// The present secret.
    Secret,
    /// Messages, by their ids: 1 to `GROUP_ASK_MESSAGES`.
    Messages(Vec<[u8; 8]>),
    /// Operations, by their hashes: 1 to `GROUP_ASK_OPS`.
    Ops(Vec<[u8; 32]>),
    /// Keys and signatures of operations, as many.
    Keys(Vec<[u8; 32]>),
    /// A new welcome.
    Welcome,
}

/// The heads of a device's log and of its messages (`0x2C`).
#[derive(Clone, PartialEq, Eq)]
pub struct Heads {
    pub log: [u8; 8],
    pub state: [u8; 8],
    /// Operations in the log whose key the sender doesn't know, 255 at most.
    pub unknown: u8,
    /// Those with the largest `(depth, hash)`, ascending by hash, as the messages by id.
    pub ops: Vec<[u8; 32]>,
    pub messages: Vec<[u8; 8]>,
}

/// One device's chain, for one other device (`0x29`).
pub struct SenderKey {
    pub generation: u32,
    /// The number of the envelope that `chain_key` is for; below `SENDER_KEY_ROTATION_MSGS`.
    pub n: u32,
    pub chain_key: SecretKey32,
    pub hint_key: SecretKey32,
    pub sign_pub: [u8; 32],
    pub next_seq: u64,
}

/// `SenderKey`'s length.
pub const SENDER_KEY_LEN: usize = 4 + 4 + 32 + 32 + 32 + 8;

impl SenderKey {
    pub(crate) fn put(&self, v: &mut Vec<u8>) -> Result<()> {
        if self.n >= SENDER_KEY_ROTATION_MSGS {
            return Err(oor(Field::GroupValue, v.len() + 4));
        }
        v.extend_from_slice(&self.generation.to_be_bytes());
        v.extend_from_slice(&self.n.to_be_bytes());
        v.extend_from_slice(self.chain_key.expose_secret());
        v.extend_from_slice(self.hint_key.expose_secret());
        v.extend_from_slice(&self.sign_pub);
        v.extend_from_slice(&self.next_seq.to_be_bytes());
        Ok(())
    }

    pub(crate) fn get(r: &mut Reader<'_>) -> Result<Self> {
        let generation = r.u32()?;
        let at = r.offset();
        let n = r.u32()?;
        if n >= SENDER_KEY_ROTATION_MSGS {
            return Err(oor(Field::GroupValue, at));
        }
        Ok(Self { generation, n, chain_key: key(r)?, hint_key: key(r)?, sign_pub: *r.array()?, next_seq: r.u64()? })
    }
}

/// The first thing that each side says in a member session (`0x2A`).
pub struct Hello {
    pub op_key_hash: [u8; 32],
    /// With it the sender of a copy of `0x17` knows this device's acks.
    pub ack_key: SecretKey32,
    pub manifest_version: u64,
    pub secret_id: [u8; 4],
    /// "Please send me your chain."
    pub wants_chain: bool,
}

/// The group's secrets, and the hash of the `RotateSecret` that they belong to (`0x2D`).
pub struct GroupSecret {
    pub group_secret: SecretKey32,
    pub door_key: SecretKey32,
    pub op_hash: [u8; 32],
}

impl GroupSecret {
    pub(crate) fn put(&self, v: &mut Vec<u8>) {
        v.extend_from_slice(self.group_secret.expose_secret());
        v.extend_from_slice(self.door_key.expose_secret());
        v.extend_from_slice(&self.op_hash);
    }

    pub(crate) fn get(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self { group_secret: key(r)?, door_key: key(r)?, op_hash: *r.array()? })
    }
}

/// Where a newcomer finds the group's state (`0x2E`): an object of kind 2.
pub struct Welcome {
    pub group_id: [u8; 32],
    pub at: Located,
}

impl Welcome {
    pub(crate) fn put(&self, v: &mut Vec<u8>) -> Result<()> {
        v.extend_from_slice(&self.group_id);
        self.at.put(v, NOTICE_ANCHORS_MAX)
    }

    pub(crate) fn get(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self { group_id: *r.array()?, at: Located::get(r, NOTICE_ANCHORS_MAX)? })
    }
}

/// What a mailbox gets to serve its owner in one group (`0x2F`).
pub struct MailboxGroupKey {
    /// The owner's mailbox slot (M5a §5.2).
    pub slot: u8,
    /// Which of the group's three mailbox tags.
    pub i: u8,
    /// `mbox_key(i)` and `inbox_key`; none ends it.
    pub keys: Option<(SecretKey32, SecretKey32)>,
}

const MAILBOX_KEY_SET: u8 = 1;
const MAILBOX_KEY_DROP: u8 = 2;

impl MailboxGroupKey {
    fn check(slot: u8, i: u8, at: usize) -> Result<()> {
        if u32::from(slot) >= MAILBOXES_MAX {
            return Err(oor(Field::MailboxSlot, at));
        }
        if i > 2 {
            return Err(oor(Field::GroupValue, at + 1));
        }
        Ok(())
    }

    pub(crate) fn put(&self, v: &mut Vec<u8>) -> Result<()> {
        Self::check(self.slot, self.i, v.len())?;
        v.extend_from_slice(&[self.slot, self.i]);
        match &self.keys {
            Some((mbox, inbox)) => {
                v.push(MAILBOX_KEY_SET);
                v.extend_from_slice(mbox.expose_secret());
                v.extend_from_slice(inbox.expose_secret());
            }
            None => {
                v.push(MAILBOX_KEY_DROP);
                v.extend_from_slice(&[0; 64]);
            }
        }
        Ok(())
    }

    pub(crate) fn get(r: &mut Reader<'_>) -> Result<Self> {
        let at = r.offset();
        let (slot, i) = (r.u8()?, r.u8()?);
        Self::check(slot, i, at)?;
        let keys = match r.u8()? {
            MAILBOX_KEY_SET => Some((key(r)?, key(r)?)),
            MAILBOX_KEY_DROP => {
                r.zeros(64, ErrorKind::PaddingNonZero)?;
                None
            }
            _ => return Err(oor(Field::Kind, at + 2)),
        };
        Ok(Self { slot, i, keys })
    }
}

/// A control object's payload, by its content type (§3).
pub enum GroupControl {
    /// "There is this operation": `op_hash (32) ‖ ObjectRef ‖ anchors`.
    OpNotice { op_hash: [u8; 32], at: Located },
    SenderKey(SenderKey),
    Hello(Hello),
    Ask(Ask),
    Heads(Heads),
    Secret(GroupSecret),
    Welcome(Welcome),
    MailboxGroupKey(MailboxGroupKey),
}

impl fmt::Debug for GroupControl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GroupControl({:#04x})", self.ctype())
    }
}

/// The longest payload of a control object (`Heads`).
pub const GROUP_CONTROL_MAX: usize = 211;

impl GroupControl {
    pub fn ctype(&self) -> u8 {
        use group_ctype::*;
        match self {
            Self::OpNotice { .. } => OP_NOTICE,
            Self::SenderKey(_) => SENDER_KEY,
            Self::Hello(_) => HELLO,
            Self::Ask(_) => ASK,
            Self::Heads(_) => HEADS,
            Self::Secret(_) => SECRET,
            Self::Welcome(_) => WELCOME,
            Self::MailboxGroupKey(_) => MAILBOX_GROUP_KEY,
        }
    }

    /// The payload. Wiped on drop: most of them hold a key.
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        let mut v = Zeroizing::new(Vec::with_capacity(GROUP_CONTROL_MAX));
        match self {
            Self::OpNotice { op_hash, at } => {
                v.extend_from_slice(op_hash);
                at.put(&mut v, NOTICE_ANCHORS_MAX)?;
            }
            Self::SenderKey(k) => k.put(&mut v)?,
            Self::Hello(h) => {
                v.extend_from_slice(&h.op_key_hash);
                v.extend_from_slice(h.ack_key.expose_secret());
                v.extend_from_slice(&h.manifest_version.to_be_bytes());
                v.extend_from_slice(&h.secret_id);
                v.push(u8::from(h.wants_chain));
            }
            Self::Ask(a) => {
                fn some<const N: usize>(v: &mut Vec<u8>, what: u8, l: &[[u8; N]], max: usize) -> Result<()> {
                    if l.is_empty() {
                        return Err(oor(Field::GroupLen, 1));
                    }
                    v.push(what);
                    put_ids(v, l, max)
                }
                match a {
                    Ask::Secret => v.extend_from_slice(&[ASK_SECRET, 0]),
                    Ask::Messages(l) => some(&mut v, ASK_MESSAGES, l, GROUP_ASK_MESSAGES)?,
                    Ask::Ops(l) => some(&mut v, ASK_OPS, l, GROUP_ASK_OPS)?,
                    Ask::Keys(l) => some(&mut v, ASK_KEYS, l, GROUP_ASK_OPS)?,
                    Ask::Welcome => v.extend_from_slice(&[ASK_WELCOME, 0]),
                }
            }
            Self::Heads(h) => {
                v.extend_from_slice(&h.log);
                v.extend_from_slice(&h.state);
                v.push(h.unknown);
                put_ids(&mut v, &h.ops, GROUP_HEADS_OPS)?;
                put_ids(&mut v, &h.messages, GROUP_HEADS_MESSAGES)?;
            }
            Self::Secret(s) => s.put(&mut v),
            Self::Welcome(w) => w.put(&mut v)?,
            Self::MailboxGroupKey(k) => k.put(&mut v)?,
        }
        Ok(v)
    }

    pub fn decode(ctype: u8, payload: &[u8]) -> Result<Self> {
        use group_ctype::*;
        let mut r = Reader::new(payload);
        let c = match ctype {
            OP_NOTICE => Self::OpNotice { op_hash: *r.array()?, at: Located::get(&mut r, NOTICE_ANCHORS_MAX)? },
            SENDER_KEY => Self::SenderKey(SenderKey::get(&mut r)?),
            HELLO => {
                let (op_key_hash, ack_key, manifest_version, secret_id) = (*r.array()?, key(&mut r)?, r.u64()?, *r.array()?);
                let at = r.offset();
                let wants_chain = match r.u8()? {
                    0 => false,
                    1 => true,
                    _ => return Err(WireError::new(ErrorKind::ReservedNonZero, at)),
                };
                Self::Hello(Hello { op_key_hash, ack_key, manifest_version, secret_id, wants_chain })
            }
            ASK => {
                let what = r.u8()?;
                let ask = match what {
                    ASK_SECRET | ASK_WELCOME => {
                        if r.u8()? != 0 {
                            return Err(oor(Field::GroupLen, 1));
                        }
                        if what == ASK_SECRET { Ask::Secret } else { Ask::Welcome }
                    }
                    ASK_MESSAGES => Ask::Messages(get_ids(&mut r, GROUP_ASK_MESSAGES)?),
                    ASK_OPS => Ask::Ops(get_ids(&mut r, GROUP_ASK_OPS)?),
                    ASK_KEYS => Ask::Keys(get_ids(&mut r, GROUP_ASK_OPS)?),
                    _ => return Err(oor(Field::Kind, 0)),
                };
                if matches!(&ask, Ask::Messages(l) if l.is_empty()) || matches!(&ask, Ask::Ops(l) | Ask::Keys(l) if l.is_empty()) {
                    return Err(oor(Field::GroupLen, 1));
                }
                Self::Ask(ask)
            }
            HEADS => Self::Heads(Heads {
                log: *r.array()?,
                state: *r.array()?,
                unknown: r.u8()?,
                ops: get_ids(&mut r, GROUP_HEADS_OPS)?,
                messages: get_ids(&mut r, GROUP_HEADS_MESSAGES)?,
            }),
            SECRET => Self::Secret(GroupSecret::get(&mut r)?),
            WELCOME => Self::Welcome(Welcome::get(&mut r)?),
            MAILBOX_GROUP_KEY => Self::MailboxGroupKey(MailboxGroupKey::get(&mut r)?),
            _ => return Err(WireError::new(ErrorKind::UnknownType, 0)),
        };
        r.finish()?;
        Ok(c)
    }
}

const ASK_SECRET: u8 = 1;
const ASK_MESSAGES: u8 = 2;
const ASK_OPS: u8 = 3;
const ASK_KEYS: u8 = 4;
const ASK_WELCOME: u8 = 5;

// -------------------------------------------------------------------------------------- objects

/// What a group's object holds (§5.1).
pub mod object_kind {
    /// One operation, [`crate::group_op::Operation`].
    pub const OP: u8 = 1;
    /// The state for a newcomer, [`crate::group_welcome::WelcomeState`] (§5.2).
    pub const STATE: u8 = 2;
    /// Operations without keys and signatures, [`crate::group_op::decode_log`].
    pub const LOG: u8 = 3;
    /// The payload of a [`super::LongContent`].
    pub const CONTENT: u8 = 4;
    /// A picture (M7).
    pub const PICTURE: u8 = 5;
    /// Keys and signatures of operations, [`crate::group_op::OpProof`].
    pub const PROOFS: u8 = 6;
    /// More people of a state, [`crate::group_welcome::encode_people`].
    pub const PEOPLE: u8 = 7;
}

/// The plaintext of a group's object: `kind (1) ‖ bytes`.
pub struct GroupObject {
    pub kind: u8,
    pub bytes: Zeroizing<Vec<u8>>,
}

impl fmt::Debug for GroupObject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GroupObject(kind {}, {} B)", self.kind, self.bytes.len())
    }
}

/// The longest `bytes` of an object: sealed, the whole has `GROUP_OBJECT_MAX`.
pub const GROUP_OBJECT_BYTES_MAX: usize = GROUP_OBJECT_MAX - XNONCE_LEN - 1 - AEAD_TAG_LEN;

impl GroupObject {
    fn check(kind: u8, len: usize) -> Result<()> {
        if !(object_kind::OP..=object_kind::PEOPLE).contains(&kind) {
            return Err(oor(Field::Kind, 0));
        }
        if len == 0 || len > GROUP_OBJECT_BYTES_MAX {
            return Err(oor(Field::GroupLen, 1));
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        Self::check(self.kind, self.bytes.len())?;
        let mut v = Zeroizing::new(Vec::with_capacity(1 + self.bytes.len()));
        v.push(self.kind);
        v.extend_from_slice(&self.bytes);
        Ok(v)
    }

    pub fn decode(plain: &[u8]) -> Result<Self> {
        let mut r = Reader::new(plain);
        let kind = r.u8()?;
        Self::check(kind, r.remaining())?;
        Ok(Self { kind, bytes: Zeroizing::new(r.bytes(r.remaining())?.to_vec()) })
    }
}

/// The object as it lies at an anchor: `nonce (24) ‖ ct`. Its hash in an `ObjectRef` is BLAKE3 of these
/// bytes, and its pieces go under M5a §7.4's `object_tag(i)`, as a manifest object's.
#[derive(Clone, PartialEq, Eq)]
pub struct GroupObjectSealed {
    pub nonce: [u8; XNONCE_LEN],
    pub ct: Vec<u8>,
}

impl fmt::Debug for GroupObjectSealed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GroupObjectSealed({} B)", XNONCE_LEN + self.ct.len())
    }
}

impl GroupObjectSealed {
    fn check(len: usize) -> Result<()> {
        // a kind and at least one byte
        if !(XNONCE_LEN + 2 + AEAD_TAG_LEN..=GROUP_OBJECT_MAX).contains(&len) {
            return Err(oor(Field::GroupLen, XNONCE_LEN));
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        Self::check(XNONCE_LEN + self.ct.len())?;
        let mut v = Vec::with_capacity(XNONCE_LEN + self.ct.len());
        v.extend_from_slice(&self.nonce);
        v.extend_from_slice(&self.ct);
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        Self::check(input.len())?;
        let mut r = Reader::new(input);
        Ok(Self { nonce: *r.array()?, ct: r.bytes(r.remaining())?.to_vec() })
    }
}

/// The object's associated data: `0x02 ‖ 0x12 ‖ group_id`, so it can't be passed off as another
/// group's.
pub fn group_object_ad(group_id: &[u8; 32]) -> [u8; 34] {
    let mut a = [0u8; 34];
    a[0] = SUITE_V2;
    a[1] = GROUP_OBJECT_AD_TYPE;
    a[2..].copy_from_slice(group_id);
    a
}

// ---------------------------------------------------------------------------- the door's notice

/// `ver` of a door's notice, beside the `ReintroNotice`'s 0x02 (§5.3).
pub const DOOR_NOTICE_VERSION: u8 = 0x03;
/// The notice's plaintext, padded to three anchors so that every notice has one size.
pub const DOOR_NOTICE_PLAIN_LEN: usize = ACCOUNT_ID_LEN + 8 + LOCATED_MAX;
/// `0x02 ‖ 0x03 ‖ nonce (24) ‖ ct`, 298 B: one fragment `0x16`.
pub const DOOR_NOTICE_LEN: usize = 2 + XNONCE_LEN + DOOR_NOTICE_PLAIN_LEN + AEAD_TAG_LEN;
const _: () = assert!(DOOR_NOTICE_LEN == 298 && DOOR_NOTICE_LEN <= crate::consts::FRAGMENT_FIRST_LEN);

/// What somebody who comes back after long, or from the 24 words, tells a door of the group.
pub struct DoorNoticePlain {
    pub account_id: [u8; ACCOUNT_ID_LEN],
    /// Not zero.
    pub manifest_version: u64,
    /// The account's manifest object.
    pub at: Located,
}

impl fmt::Debug for DoorNoticePlain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DoorNoticePlain({:?})", self.at)
    }
}

impl DoorNoticePlain {
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        if self.manifest_version == 0 {
            return Err(oor(Field::Version, ACCOUNT_ID_LEN));
        }
        let mut v = Zeroizing::new(Vec::with_capacity(DOOR_NOTICE_PLAIN_LEN));
        v.extend_from_slice(&self.account_id);
        v.extend_from_slice(&self.manifest_version.to_be_bytes());
        self.at.put(&mut v, usize::MAX)?;
        v.resize(DOOR_NOTICE_PLAIN_LEN, 0);
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        if input.len() > DOOR_NOTICE_PLAIN_LEN {
            return Err(WireError::new(ErrorKind::TrailingBytes, DOOR_NOTICE_PLAIN_LEN));
        }
        let mut r = Reader::new(input);
        let account_id = *r.array()?;
        let manifest_version = r.u64()?;
        if manifest_version == 0 {
            return Err(oor(Field::Version, ACCOUNT_ID_LEN));
        }
        let at = Located::get(&mut r, usize::MAX)?;
        let pad = DOOR_NOTICE_PLAIN_LEN - r.offset();
        r.zeros(pad, ErrorKind::PaddingNonZero)?;
        r.finish()?;
        Ok(Self { account_id, manifest_version, at })
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct DoorNotice {
    pub nonce: [u8; XNONCE_LEN],
    pub ct: Box<[u8; DOOR_NOTICE_PLAIN_LEN + AEAD_TAG_LEN]>,
}

impl fmt::Debug for DoorNotice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DoorNotice(..)")
    }
}

impl DoorNotice {
    pub fn encode(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(DOOR_NOTICE_LEN);
        v.extend_from_slice(&[SUITE_V2, DOOR_NOTICE_VERSION]);
        v.extend_from_slice(&self.nonce);
        v.extend_from_slice(&self.ct[..]);
        v
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        if r.u8()? != SUITE_V2 {
            return Err(WireError::new(ErrorKind::UnknownSuite, 0));
        }
        if r.u8()? != DOOR_NOTICE_VERSION {
            return Err(WireError::new(ErrorKind::UnknownVersion, 1));
        }
        let n = Self { nonce: *r.array()?, ct: Box::new(*r.array()?) };
        r.finish()?;
        Ok(n)
    }
}

/// The notice's associated data: `0x02 ‖ 0x03 ‖ group_id`.
pub fn door_notice_ad(group_id: &[u8; 32]) -> [u8; 34] {
    let mut a = group_object_ad(group_id);
    a[1] = DOOR_NOTICE_VERSION;
    a
}

// ------------------------------------------------------------------- between two linked members

/// A message on [`CHANNEL_GROUP`] (§5.4), only on a link that is bound to a device of the group:
/// `ver (1) ‖ group_ref (8) ‖` fields. Its type stands in the header of its parts ([`GroupLinkPart`]).
#[derive(Clone, PartialEq, Eq)]
pub struct GroupLinkMsg {
    pub group_ref: [u8; 8],
    pub body: GroupLinkBody,
}

/// The answer to an arc that was handed over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum TookAnswer {
    Took = 1,
    /// It has the message, and serves nobody.
    Paused = 2,
    /// It can't open it.
    CantOpen = 3,
}

impl TookAnswer {
    fn get(r: &mut Reader<'_>) -> Result<Self> {
        let at = r.offset();
        match r.u8()? {
            1 => Ok(Self::Took),
            2 => Ok(Self::Paused),
            3 => Ok(Self::CantOpen),
            _ => Err(oor(Field::GroupValue, at)),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum GroupLinkBody {
    /// Whether the asked device takes this arc.
    Took { envelope: [u8; 16], arc: Arc, answer: TookAnswer },
    /// "I have served this", for each part of an arc as it's done, with the number of acks.
    Served { envelope: [u8; 16], arc: Arc, acks: u16 },
    /// 1 to `GROUP_LINK_ASK_MAX` objects by their hashes.
    AskObject(Vec<[u8; 32]>),
    /// One piece of the sealed [`GroupObject`] with this hash, `MANIFEST_OBJECT_PIECES_MAX` at most.
    Object { object_hash: [u8; 32], piece: BackupPiece },
}

impl fmt::Debug for GroupLinkMsg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GroupLinkMsg({})", self.msg_type())
    }
}

pub mod link_type {
    pub const TOOK: u8 = 1;
    pub const SERVED: u8 = 2;
    pub const ASK_OBJECT: u8 = 3;
    pub const OBJECT: u8 = 4;
}

/// An object has fewer pieces than the form allows a backup.
fn piece_fits(p: &BackupPiece, at: usize) -> Result<()> {
    if usize::from(p.count) > MANIFEST_OBJECT_PIECES_MAX {
        return Err(oor(Field::BackupPiece, at + 2));
    }
    Ok(())
}

impl GroupLinkMsg {
    pub fn msg_type(&self) -> u8 {
        match self.body {
            GroupLinkBody::Took { .. } => link_type::TOOK,
            GroupLinkBody::Served { .. } => link_type::SERVED,
            GroupLinkBody::AskObject(_) => link_type::ASK_OBJECT,
            GroupLinkBody::Object { .. } => link_type::OBJECT,
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut v = vec![GROUP_LINK_VERSION];
        v.extend_from_slice(&self.group_ref);
        match &self.body {
            GroupLinkBody::Took { envelope, arc, answer } => {
                v.extend_from_slice(envelope);
                arc.put(&mut v);
                v.push(*answer as u8);
            }
            GroupLinkBody::Served { envelope, arc, acks } => {
                v.extend_from_slice(envelope);
                arc.put(&mut v);
                v.extend_from_slice(&acks.to_be_bytes());
            }
            GroupLinkBody::AskObject(l) => {
                if l.is_empty() {
                    return Err(oor(Field::GroupLen, v.len()));
                }
                put_list(&mut v, l, GROUP_LINK_ASK_MAX)?;
            }
            GroupLinkBody::Object { object_hash, piece } => {
                piece_fits(piece, v.len() + 32)?;
                v.extend_from_slice(object_hash);
                v.extend_from_slice(&piece.encode()?);
            }
        }
        Ok(v)
    }

    pub fn decode(msg_type: u8, input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        if r.u8()? != GROUP_LINK_VERSION {
            return Err(WireError::new(ErrorKind::UnknownVersion, 0));
        }
        let group_ref = *r.array()?;
        let body = match msg_type {
            link_type::TOOK => GroupLinkBody::Took { envelope: *r.array()?, arc: Arc::get(&mut r)?, answer: TookAnswer::get(&mut r)? },
            link_type::SERVED => GroupLinkBody::Served { envelope: *r.array()?, arc: Arc::get(&mut r)?, acks: r.u16()? },
            link_type::ASK_OBJECT => {
                let at = r.offset();
                let l = get_list(&mut r, GROUP_LINK_ASK_MAX)?;
                if l.is_empty() {
                    return Err(oor(Field::GroupLen, at));
                }
                GroupLinkBody::AskObject(l)
            }
            link_type::OBJECT => {
                let object_hash = *r.array()?;
                let at = r.offset();
                let piece = BackupPiece::decode(r.bytes(r.remaining())?).map_err(|e| WireError::new(e.kind, e.offset + at))?;
                piece_fits(&piece, at)?;
                GroupLinkBody::Object { object_hash, piece }
            }
            _ => return Err(WireError::new(ErrorKind::UnknownType, 0)),
        };
        r.finish()?;
        Ok(Self { group_ref, body })
    }
}

/// The longest [`GroupLinkMsg`]: an `Object` with a full piece.
pub const GROUP_LINK_MSG_MAX: usize = 1 + 8 + 32 + BACKUP_PIECE_MAX;

/// One part of a message, the body of a link-control frame: the net channel's header (M4 §2.2) with
/// [`CHANNEL_GROUP`]. `Debug` prints no data.
#[derive(Clone, PartialEq, Eq)]
pub struct GroupLinkPart {
    pub msg_type: u8,
    pub msg_seq: u16,
    pub part: u16,
    pub parts: u16,
    /// Never empty.
    pub data: Vec<u8>,
}

impl fmt::Debug for GroupLinkPart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GroupLinkPart(type {}, {} of {}, {} B)", self.msg_type, self.part, self.parts, self.data.len())
    }
}

impl GroupLinkPart {
    fn check(&self) -> Result<()> {
        if self.parts == 0 || self.parts > ROUTE_MSG_PARTS_MAX || self.part >= self.parts {
            return Err(oor(Field::GroupPart, 4));
        }
        if self.data.is_empty() {
            return Err(oor(Field::GroupPart, PART_HEADER_LEN));
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        self.check()?;
        let mut v = Vec::with_capacity(PART_HEADER_LEN + self.data.len());
        v.extend_from_slice(&[CHANNEL_GROUP, self.msg_type]);
        for n in [self.msg_seq, self.part, self.parts] {
            v.extend_from_slice(&n.to_be_bytes());
        }
        v.extend_from_slice(&self.data);
        Ok(v)
    }

    pub fn decode(body: &[u8]) -> Result<Self> {
        let mut r = Reader::new(body);
        if r.u8()? != CHANNEL_GROUP {
            return Err(oor(Field::GroupPart, 0));
        }
        let p = Self { msg_type: r.u8()?, msg_seq: r.u16()?, part: r.u16()?, parts: r.u16()?, data: r.bytes(r.remaining())?.to_vec() };
        p.check()?;
        Ok(p)
    }

    /// Cuts a message into parts for frames that hold `cap` bytes.
    pub fn split(msg: &GroupLinkMsg, msg_seq: u16, cap: usize) -> Result<Vec<Self>> {
        let data = msg.encode()?;
        let room = cap.checked_sub(PART_HEADER_LEN).filter(|r| *r > 0).ok_or(oor(Field::GroupPart, 0))?;
        let parts = u16::try_from(data.len().div_ceil(room)).ok().filter(|n| *n <= ROUTE_MSG_PARTS_MAX).ok_or(oor(Field::GroupPart, 0))?;
        Ok((0..parts).zip(data.chunks(room)).map(|(part, c)| Self { msg_type: msg.msg_type(), msg_seq, part, parts, data: c.to_vec() }).collect())
    }
}

/// Puts one direction's messages together: parts come in order, and a message has
/// `GROUP_LINK_MSG_MAX` bytes at most. After an error nothing more is taken from this link.
#[derive(Default)]
pub struct GroupLinkReassembly {
    next_seq: u16,
    /// The first part, with the data of those that have come since, and their number.
    pending: Option<(GroupLinkPart, u16)>,
}

impl GroupLinkReassembly {
    /// Feeds one part. `Ok(None)`: more to come.
    pub fn push(&mut self, p: GroupLinkPart) -> Result<Option<GroupLinkMsg>> {
        let (first, got) = match self.pending.take() {
            None if p.part == 0 && p.msg_seq == self.next_seq && p.data.len() <= GROUP_LINK_MSG_MAX => (p, 1),
            Some((mut m, got)) if (p.msg_type, p.msg_seq, p.parts, p.part) == (m.msg_type, m.msg_seq, m.parts, got) && m.data.len() + p.data.len() <= GROUP_LINK_MSG_MAX => {
                m.data.extend_from_slice(&p.data);
                (m, got + 1)
            }
            _ => return Err(oor(Field::GroupPart, 2)),
        };
        if got < first.parts {
            self.pending = Some((first, got));
            return Ok(None);
        }
        self.next_seq = self.next_seq.wrapping_add(1);
        GroupLinkMsg::decode(first.msg_type, &first.data).map(Some)
    }
}
