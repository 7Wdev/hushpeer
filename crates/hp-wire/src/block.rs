//! What a block puts on the wire (`docs/spec/M5c-layouts.md` §2, §3 and §5): the word in a personal
//! link, the marks of devices and the list behind the link, the notice to who is blocked, and the
//! object that tells them of the end. Structure only: whether a word is real, whose mark it is and
//! what opens the object belong to `hp-identity`.

use zeroize::{Zeroize, Zeroizing};

use crate::codec::Reader;
use crate::consts::{
    ACCOUNT_ID_LEN, AEAD_TAG_LEN, INVITE_KEY_LEN, INVITE_SEED_LEN, MARKS_PER_DEVICE, MARK_LEN, MARK_LIST_LEN, MARK_SLOTS, SUITE_V2, TAG_LEN,
    UNBLOCK_PLAIN_LEN, UNBLOCK_SEALED_LEN, XNONCE_LEN,
};
use crate::error::{ErrorKind, Field, Result, WireError};
use crate::identity::SecretKey32;
use crate::invite::InviteSeed;

fn oor(f: Field, at: usize) -> WireError {
    WireError::new(ErrorKind::OutOfRange(f), at)
}

// ------------------------------------------------------------------------- the word in the link

/// What the word in a personal link is. It's said openly: V has to look for an introduction among
/// all friends, days and numbers, and a made-up key mustn't take longer than a dead one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum WordKind {
    /// A copy of the link that the user shared (spec §3.1).
    Key = 1,
    /// A friend's introduction (spec §3.3).
    Intro = 2,
}

impl WordKind {
    pub(crate) fn from_u8(b: u8, at: usize) -> Result<Self> {
        match b {
            1 => Ok(Self::Key),
            2 => Ok(Self::Intro),
            _ => Err(oor(Field::LinkWord, at)),
        }
    }
}

/// The word itself. Whoever has it comes in by it, so `Debug` doesn't show it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Word {
    pub kind: WordKind,
    pub word: [u8; INVITE_KEY_LEN],
}

impl core::fmt::Debug for Word {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Word({:?})", self.kind)
    }
}

/// The word in a personal link, and the tag to which the request goes: a key's, or that of the
/// introductions. What is behind the link is found by the tag that follows from its seed.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct LinkWord {
    pub word: Word,
    pub tag: [u8; TAG_LEN],
}

impl core::fmt::Debug for LinkWord {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Link{:?}", self.word)
    }
}

// ------------------------------------------------------------------------------ marks of devices

/// A device's mark for one account: `r (4) ‖ m (4)` (spec §3.2).
pub type Mark = [u8; MARK_LEN];

/// The list behind a personal link: always 128 marks, strictly ascending. Most of them are made up,
/// and nothing says which.
#[derive(Clone, PartialEq, Eq)]
pub struct MarkList(Box<[Mark; MARK_SLOTS]>);

impl core::fmt::Debug for MarkList {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("MarkList")
    }
}

impl MarkList {
    /// Refuses a list that isn't strictly ascending.
    pub fn new(marks: Box<[Mark; MARK_SLOTS]>) -> Result<Self> {
        for (i, w) in marks.windows(2).enumerate() {
            if w.first() >= w.last() {
                return Err(WireError::new(ErrorKind::NotSorted(Field::Mark), (i + 1) * MARK_LEN));
            }
        }
        Ok(Self(marks))
    }

    pub fn marks(&self) -> &[Mark; MARK_SLOTS] {
        &self.0
    }

    pub(crate) fn put(&self, v: &mut Vec<u8>) {
        for m in self.0.iter() {
            v.extend_from_slice(m);
        }
    }

    pub(crate) fn read(r: &mut Reader<'_>) -> Result<Self> {
        let at = r.offset();
        let mut marks = Box::new([[0u8; MARK_LEN]; MARK_SLOTS]);
        for m in marks.iter_mut() {
            *m = *r.array()?;
        }
        Self::new(marks).map_err(|e| WireError::new(e.kind, e.offset + at))
    }

    /// The payload of `DOOR_LIST` (0x21), 1 024 B.
    pub fn encode(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(MARK_LIST_LEN);
        self.put(&mut v);
        v
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        let l = Self::read(&mut r)?;
        r.finish()?;
        Ok(l)
    }
}

/// `MARKS` (0x20): `count (1: 1 or 2) ‖ mark (8) × count`, distinct. The sending device's marks for
/// the account that it writes to; two if its two places for the secret differ.
#[derive(Clone, PartialEq, Eq)]
pub struct Marks(Vec<Mark>);

impl core::fmt::Debug for Marks {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Marks({})", self.0.len())
    }
}

impl Marks {
    /// One or two, distinct; their order stays.
    pub fn new(marks: Vec<Mark>) -> Result<Self> {
        if marks.is_empty() || marks.len() > MARKS_PER_DEVICE {
            return Err(oor(Field::Mark, 0));
        }
        if marks.iter().skip(1).any(|m| Some(m) == marks.first()) {
            return Err(WireError::new(ErrorKind::Duplicate(Field::Mark), 1 + MARK_LEN));
        }
        Ok(Self(marks))
    }

    pub fn marks(&self) -> &[Mark] {
        &self.0
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(1 + MARK_LEN * self.0.len());
        v.push(self.0.len() as u8);
        for m in &self.0 {
            v.extend_from_slice(m);
        }
        v
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        let n = usize::from(r.u8()?);
        if n == 0 || n > MARKS_PER_DEVICE {
            return Err(oor(Field::Mark, 0));
        }
        let mut marks = Vec::with_capacity(n);
        for _ in 0..n {
            marks.push(*r.array()?);
        }
        r.finish()?;
        Self::new(marks)
    }
}

// -------------------------------------------------------------------------------- being told

const NOTICE_BLOCKED: u8 = 1;

/// `BLOCK_NOTICE` (0x1F): `kind (1) = 1 ‖ s (32)`: "you're blocked", and the secret by which the end
/// of it will be told (spec §2.1).
#[derive(Debug)]
pub struct BlockNotice {
    /// Not zero.
    pub secret: SecretKey32,
}

/// `BlockNotice`'s length.
pub const BLOCK_NOTICE_LEN: usize = 1 + 32;

impl BlockNotice {
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        if self.secret.expose_secret() == &[0u8; 32] {
            return Err(oor(Field::BlockSecret, 1));
        }
        let mut v = Zeroizing::new(Vec::with_capacity(BLOCK_NOTICE_LEN));
        v.push(NOTICE_BLOCKED);
        v.extend_from_slice(self.secret.expose_secret());
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        if r.u8()? != NOTICE_BLOCKED {
            return Err(oor(Field::Kind, 0));
        }
        let secret = SecretKey32::from_bytes(*r.array()?);
        r.finish()?;
        if secret.expose_secret() == &[0u8; 32] {
            return Err(oor(Field::BlockSecret, 1));
        }
        Ok(Self { secret })
    }
}

/// The format of the unblock object, its second byte.
pub const UNBLOCK_VERSION: u8 = 0x01;
/// The second byte of its associated data (`docs/wire-numbers.md`).
pub const UNBLOCK_AD_TYPE: u8 = 0x13;

/// `0x02 ‖ 0x13 ‖ blocker (32) ‖ blocked (32) ‖ w (4)`: whose word it is, for whom, and the week
/// under whose key it's sealed.
pub fn unblock_ad(blocker: &[u8; ACCOUNT_ID_LEN], blocked: &[u8; ACCOUNT_ID_LEN], week: u32) -> [u8; 2 + 2 * ACCOUNT_ID_LEN + 4] {
    let mut a = [0u8; 2 + 2 * ACCOUNT_ID_LEN + 4];
    a[0] = SUITE_V2;
    a[1] = UNBLOCK_AD_TYPE;
    a[2..2 + ACCOUNT_ID_LEN].copy_from_slice(blocker);
    a[2 + ACCOUNT_ID_LEN..2 + 2 * ACCOUNT_ID_LEN].copy_from_slice(blocked);
    a[2 + 2 * ACCOUNT_ID_LEN..].copy_from_slice(&week.to_be_bytes());
    a
}

/// The one-time link that may come with the end of a block, without nodes. Its account is the one
/// that had blocked.
#[derive(Debug)]
pub struct UnblockLink {
    pub seed: InviteSeed,
    /// Unix minutes, not 0.
    pub expiry: u32,
}

const UNBLOCK_KIND: u8 = 1;

/// The unblock object's plaintext: `kind (1) = 1 ‖ link (1) ‖ seed (32) ‖ expiry (4)`, 38 B. Without
/// a link the rest is zero, so its length doesn't say whether there is one.
#[derive(Debug)]
pub struct UnblockPlain {
    pub link: Option<UnblockLink>,
}

impl UnblockPlain {
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        let mut v = Zeroizing::new(Vec::with_capacity(UNBLOCK_PLAIN_LEN));
        v.extend_from_slice(&[UNBLOCK_KIND, u8::from(self.link.is_some())]);
        match &self.link {
            Some(l) => {
                if l.expiry == 0 {
                    return Err(oor(Field::Expiry, 2 + INVITE_SEED_LEN));
                }
                v.extend_from_slice(l.seed.expose_secret());
                v.extend_from_slice(&l.expiry.to_be_bytes());
            }
            None => v.resize(UNBLOCK_PLAIN_LEN, 0),
        }
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        if r.u8()? != UNBLOCK_KIND {
            return Err(oor(Field::Kind, 0));
        }
        let link = match r.u8()? {
            0 => {
                r.zeros(INVITE_SEED_LEN + 4, ErrorKind::PaddingNonZero)?;
                None
            }
            1 => {
                let mut seed = *r.array::<INVITE_SEED_LEN>()?;
                let l = UnblockLink { seed: InviteSeed::from_bytes(seed), expiry: r.u32()? };
                seed.zeroize();
                if l.expiry == 0 {
                    return Err(oor(Field::Expiry, 2 + INVITE_SEED_LEN));
                }
                Some(l)
            }
            _ => return Err(WireError::new(ErrorKind::ReservedNonZero, 1)),
        };
        r.finish()?;
        Ok(Self { link })
    }
}

/// The unblock object (envelope type `0x18`, always one fragment): `suite ‖ ver ‖ nonce (24) ‖ ct`,
/// 80 B, XChaCha20-Poly1305.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnblockSealed {
    pub nonce: [u8; XNONCE_LEN],
    pub ct: [u8; UNBLOCK_PLAIN_LEN + AEAD_TAG_LEN],
}

impl UnblockSealed {
    pub fn encode(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(UNBLOCK_SEALED_LEN);
        v.extend_from_slice(&[SUITE_V2, UNBLOCK_VERSION]);
        v.extend_from_slice(&self.nonce);
        v.extend_from_slice(&self.ct);
        v
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        if r.u8()? != SUITE_V2 {
            return Err(WireError::new(ErrorKind::UnknownSuite, 0));
        }
        if r.u8()? != UNBLOCK_VERSION {
            return Err(WireError::new(ErrorKind::UnknownVersion, 1));
        }
        let s = Self { nonce: *r.array()?, ct: *r.array()? };
        r.finish()?;
        Ok(s)
    }
}
