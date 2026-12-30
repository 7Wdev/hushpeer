//! Byte layouts of M1a (`docs/spec/M1a-store-and-identity.md`): invite bundle (§6.3), contact
//! request (§6.4), request body (§6.6), address key set (§8.4), vault blob and vault file (§2.2,
//! §2.3). Structure only; every cryptographic check belongs to `hp-identity` and `hp-platform`.

use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::codec::{Reader, Writer};
use crate::consts::{
    ACCOUNT_ID_LEN, ADDRESS_KEY_SET_LEN, AKS_FMT_V3, AEAD_TAG_LEN, AIK_PUBLIC_KEY_LEN, CONTACT_REQUEST_HEADER_LEN, CONTACT_REQUEST_POSTAGE_OFFSET,
    CONTACT_REQUEST_WORK_NONCE_OFFSET, DEVICE_ID_LEN, DISPLAY_NAME_MAX, INTRO_TOKENS,
    INTRO_TOKEN_LEN, INVITE_BUNDLE_LEN, INVITE_BUNDLE_PERSONAL_LEN, INVITE_KEY_LEN, INVITE_MBOX_EPOCHS, INVITE_MBOX_SLOTS,
    OBJECT_FMT_V1, OWN_ADDRESS_KEY_SET_LEN, REQUEST_BODY_LEN, REQUEST_WORK_BASE, REQUEST_WORK_MAX, SETUP_MAX_LEN, SUITE_V2, TAG_LEN,
    VAULT_BLOB_LEN, VAULT_BLOB_MAX, VAULT_SALT_LEN, XNONCE_LEN, XWH_PUBLIC_KEY_LEN, XWING_PUBLIC_KEY_LEN,
};
use crate::error::{ErrorKind, Field, Result, WireError};
use crate::block::{MarkList, Word, WordKind};
use crate::invite::InviteKind;

fn header(r: &mut Reader<'_>) -> Result<()> {
    if r.u8()? != SUITE_V2 {
        return Err(WireError::new(ErrorKind::UnknownSuite, 0));
    }
    if r.u8()? != OBJECT_FMT_V1 {
        return Err(WireError::new(ErrorKind::UnknownFormat, 1));
    }
    Ok(())
}

fn write_header(w: &mut Writer<'_>) -> Result<()> {
    w.u8(SUITE_V2)?;
    w.u8(OBJECT_FMT_V1)
}

fn boxed<const N: usize>(r: &mut Reader<'_>) -> Result<Box<[u8; N]>> {
    let s = r.bytes(N)?;
    let mut b = Box::new([0u8; N]);
    b.copy_from_slice(s);
    Ok(b)
}

fn kind_from(b: u8, at: usize) -> Result<InviteKind> {
    match b {
        0x01 => Ok(InviteKind::SingleUse),
        0x02 => Ok(InviteKind::Reusable),
        _ => Err(WireError::new(ErrorKind::OutOfRange(Field::Kind), at)),
    }
}

/// A display name field: `len (1) ‖ bytes (64)`, zero padded. Bytes are not required to be UTF-8;
/// receivers normalise (M1a spec §9).
fn read_name(r: &mut Reader<'_>) -> Result<Vec<u8>> {
    let at = r.offset();
    let len = usize::from(r.u8()?);
    if len > DISPLAY_NAME_MAX {
        return Err(WireError::new(ErrorKind::OutOfRange(Field::Name), at));
    }
    let raw = r.bytes(DISPLAY_NAME_MAX)?;
    let (name, pad) = raw.split_at(len);
    if let Some(i) = pad.iter().position(|&b| b != 0) {
        return Err(WireError::new(ErrorKind::PaddingNonZero, at + 1 + len + i));
    }
    Ok(name.to_vec())
}

fn write_name(w: &mut Writer<'_>, name: &[u8]) -> Result<()> {
    if name.len() > DISPLAY_NAME_MAX {
        return Err(WireError::new(ErrorKind::OutOfRange(Field::Name), 0));
    }
    w.u8(name.len() as u8)?;
    w.bytes(name)?;
    w.zeros(DISPLAY_NAME_MAX - name.len())
}

/// A 32-byte secret key carried by a wire object. Zeroized on drop, not `Clone`, redacted `Debug`.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct SecretKey32([u8; 32]);

impl SecretKey32 {
    pub fn from_bytes(b: [u8; 32]) -> Self {
        Self(b)
    }
    pub fn expose_secret(&self) -> &[u8; 32] {
        &self.0
    }
}

impl core::fmt::Debug for SecretKey32 {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("SecretKey32(<redacted>)")
    }
}

// ------------------------------------------------------------------------------ invite bundle

/// Mailbox tags of an invite bundle: 8 epochs × 5 slots.
pub type MailboxRows = [[[u8; TAG_LEN]; INVITE_MBOX_SLOTS]; INVITE_MBOX_EPOCHS];

/// Invite bundle plaintext (M1a spec §6.3; M4c S7 §9.3), 7 143 B; a personal link's has the list of
/// marks at its end (M5c layouts §2), 8 167 B.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InviteBundle {
    pub kind: InviteKind,
    pub account_id: [u8; ACCOUNT_ID_LEN],
    /// The AIK's three keys.
    pub aik_pub: Box<[u8; AIK_PUBLIC_KEY_LEN]>,
    pub device_id: [u8; DEVICE_ID_LEN],
    pub dik_pub: Box<[u8; XWING_PUBLIC_KEY_LEN]>,
    /// ≥ 1.
    pub prekey_id: u32,
    /// Unix seconds.
    pub prekey_created_at: u64,
    /// XWH public key of the invite prekey.
    pub prekey_pub: Box<[u8; XWH_PUBLIC_KEY_LEN]>,
    /// Single-use: 0; reusable: `REQUEST_WORK_BASE..=REQUEST_WORK_MAX`.
    pub min_work: u8,
    /// At most 64 bytes.
    pub name: Vec<u8>,
    /// Number of mailboxes, 0..=5.
    pub mbox_count: u8,
    /// Tag epoch of row 0; 0 iff `mbox_count == 0`.
    pub mbox_first_epoch: u32,
    pub mbox_tags: Box<MailboxRows>,
    /// In a personal (reusable) link always, in a one-time one never.
    pub marks: Option<MarkList>,
}

impl InviteBundle {
    /// Offset of `prekey_id`.
    pub const PREKEY_ID_OFFSET: usize = 3 + ACCOUNT_ID_LEN + AIK_PUBLIC_KEY_LEN + DEVICE_ID_LEN + XWING_PUBLIC_KEY_LEN;
    /// Offset of `min_work`.
    pub const MIN_WORK_OFFSET: usize = Self::PREKEY_ID_OFFSET + 4 + 8 + XWH_PUBLIC_KEY_LEN;
    /// Offset of the display name's length byte.
    pub const NAME_OFFSET: usize = Self::MIN_WORK_OFFSET + 1;
    /// Offset of `mbox_count`.
    pub const MBOX_OFFSET: usize = Self::NAME_OFFSET + 1 + DISPLAY_NAME_MAX;

    fn validate(&self) -> Result<()> {
        if self.prekey_id == 0 {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::PrekeyId), Self::PREKEY_ID_OFFSET));
        }
        check_min_work(self.kind, self.min_work, Self::MIN_WORK_OFFSET)?;
        if self.name.len() > DISPLAY_NAME_MAX {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::Name), Self::NAME_OFFSET));
        }
        if self.marks.is_some() != (self.kind == InviteKind::Reusable) {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::Mark), INVITE_BUNDLE_LEN));
        }
        check_mailboxes(self.mbox_count, self.mbox_first_epoch, &self.mbox_tags, Self::MBOX_OFFSET)
    }

    /// The encoding's length, by the kind of link.
    pub fn len_of(kind: InviteKind) -> usize {
        match kind {
            InviteKind::SingleUse => INVITE_BUNDLE_LEN,
            InviteKind::Reusable => INVITE_BUNDLE_PERSONAL_LEN,
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let mut out = vec![0u8; Self::len_of(self.kind)];
        let mut w = Writer::new(&mut out);
        write_header(&mut w)?;
        w.u8(self.kind as u8)?;
        w.bytes(&self.account_id)?;
        w.bytes(&self.aik_pub[..])?;
        w.bytes(&self.device_id)?;
        w.bytes(&self.dik_pub[..])?;
        w.u32(self.prekey_id)?;
        w.u64(self.prekey_created_at)?;
        w.bytes(&self.prekey_pub[..])?;
        w.u8(self.min_work)?;
        write_name(&mut w, &self.name)?;
        w.u8(self.mbox_count)?;
        w.u32(self.mbox_first_epoch)?;
        for row in self.mbox_tags.iter() {
            for slot in row {
                w.bytes(slot)?;
            }
        }
        if let Some(l) = &self.marks {
            for m in l.marks() {
                w.bytes(m)?;
            }
        }
        w.finish()?;
        Ok(out)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        header(&mut r)?;
        let kind = kind_from(r.u8()?, 2)?;
        let account_id = *r.array::<ACCOUNT_ID_LEN>()?;
        let aik_pub = boxed::<AIK_PUBLIC_KEY_LEN>(&mut r)?;
        let device_id = *r.array::<DEVICE_ID_LEN>()?;
        let dik_pub = boxed::<XWING_PUBLIC_KEY_LEN>(&mut r)?;
        let prekey_id = r.u32()?;
        let prekey_created_at = r.u64()?;
        let prekey_pub = boxed::<XWH_PUBLIC_KEY_LEN>(&mut r)?;
        let min_work = r.u8()?;
        let name = read_name(&mut r)?;
        let mbox_count = r.u8()?;
        let mbox_first_epoch = r.u32()?;
        let mut mbox_tags = Box::new([[[0u8; TAG_LEN]; INVITE_MBOX_SLOTS]; INVITE_MBOX_EPOCHS]);
        for row in mbox_tags.iter_mut() {
            for slot in row.iter_mut() {
                *slot = *r.array::<TAG_LEN>()?;
            }
        }
        let marks = match kind {
            InviteKind::SingleUse => None,
            InviteKind::Reusable => Some(MarkList::read(&mut r)?),
        };
        r.finish()?;
        let b = Self {
            kind,
            account_id,
            aik_pub,
            device_id,
            dik_pub,
            prekey_id,
            prekey_created_at,
            prekey_pub,
            min_work,
            name,
            mbox_count,
            mbox_first_epoch,
            mbox_tags,
            marks,
        };
        b.validate()?;
        Ok(b)
    }
}

fn check_min_work(kind: InviteKind, w: u8, at: usize) -> Result<()> {
    let ok = match kind {
        InviteKind::SingleUse => w == 0,
        InviteKind::Reusable => (REQUEST_WORK_BASE..=REQUEST_WORK_MAX).contains(&w),
    };
    if ok { Ok(()) } else { Err(WireError::new(ErrorKind::OutOfRange(Field::MinWork), at)) }
}

fn check_mailboxes(count: u8, first_epoch: u32, rows: &MailboxRows, at: usize) -> Result<()> {
    if usize::from(count) > INVITE_MBOX_SLOTS {
        return Err(WireError::new(ErrorKind::OutOfRange(Field::MailboxCount), at));
    }
    if (count == 0) != (first_epoch == 0) {
        return Err(WireError::new(ErrorKind::OutOfRange(Field::MailboxEpoch), at + 1));
    }
    for (ri, row) in rows.iter().enumerate() {
        for (si, slot) in row.iter().enumerate() {
            if si >= usize::from(count) && slot.iter().any(|&b| b != 0) {
                let off = at + 5 + (ri * INVITE_MBOX_SLOTS + si) * TAG_LEN;
                return Err(WireError::new(ErrorKind::PaddingNonZero, off));
            }
        }
    }
    Ok(())
}

/// Sealed invite bundle (M1a spec §6.3; M4c), 7 185 B, or 8 209 B for a personal link: `suite ‖ fmt ‖
/// nonce (24) ‖ ciphertext ‖ tag`. XChaCha20-Poly1305 under `bundle_key`, AAD = bytes `0..2`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InviteBundleSealed {
    pub nonce: [u8; XNONCE_LEN],
    /// Ciphertext ‖ tag: one of two lengths, by the kind of link.
    pub ciphertext: Vec<u8>,
}

impl InviteBundleSealed {
    /// AAD of the seal.
    pub const AAD: [u8; 2] = [SUITE_V2, OBJECT_FMT_V1];

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(2 + XNONCE_LEN + self.ciphertext.len());
        out.extend_from_slice(&Self::AAD);
        out.extend_from_slice(&self.nonce);
        out.extend_from_slice(&self.ciphertext[..]);
        out
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        header(&mut r)?;
        let nonce = *r.array::<XNONCE_LEN>()?;
        // of any other length it's told as what a reader of a fixed size would say
        let left = r.remaining();
        let n = if left < INVITE_BUNDLE_PERSONAL_LEN + AEAD_TAG_LEN { INVITE_BUNDLE_LEN } else { INVITE_BUNDLE_PERSONAL_LEN };
        let ciphertext = r.bytes(n + AEAD_TAG_LEN)?.to_vec();
        r.finish()?;
        Ok(Self { nonce, ciphertext })
    }
}

// ---------------------------------------------------------------------------- contact request

/// Contact request, outer object (M1a spec §6.4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContactRequest {
    pub kind: InviteKind,
    pub invite_tag: [u8; TAG_LEN],
    /// Single-use: 0; reusable: `REQUEST_WORK_BASE..=REQUEST_WORK_MAX`.
    pub work_level: u8,
    /// Single-use: 0.
    pub work_nonce: u64,
    pub postage_nonce: u64,
    /// Session setup message (M1b), 1..=16384 bytes.
    pub setup: Vec<u8>,
}

impl ContactRequest {
    fn validate(&self) -> Result<()> {
        check_min_work(self.kind, self.work_level, 11).map_err(|_| WireError::new(ErrorKind::OutOfRange(Field::WorkLevel), 11))?;
        if self.kind == InviteKind::SingleUse && self.work_nonce != 0 {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::WorkNonce), CONTACT_REQUEST_WORK_NONCE_OFFSET));
        }
        if self.setup.is_empty() || self.setup.len() > SETUP_MAX_LEN {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::SetupLen), 28));
        }
        Ok(())
    }

    pub fn encoded_len(&self) -> usize {
        CONTACT_REQUEST_HEADER_LEN + self.setup.len()
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let mut out = vec![0u8; self.encoded_len()];
        let mut w = Writer::new(&mut out);
        write_header(&mut w)?;
        w.u8(self.kind as u8)?;
        w.bytes(&self.invite_tag)?;
        w.u8(self.work_level)?;
        w.u64(self.work_nonce)?;
        w.u64(self.postage_nonce)?;
        w.u16(self.setup.len() as u16)?;
        w.bytes(&self.setup)?;
        w.finish()?;
        Ok(out)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        header(&mut r)?;
        let kind = kind_from(r.u8()?, 2)?;
        let invite_tag = *r.array::<TAG_LEN>()?;
        let work_level = r.u8()?;
        let work_nonce = r.u64()?;
        let postage_nonce = r.u64()?;
        let len_at = r.offset();
        let len = usize::from(r.u16()?);
        if len == 0 || len > SETUP_MAX_LEN {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::SetupLen), len_at));
        }
        let setup = r.bytes(len)?.to_vec();
        r.finish()?;
        let c = Self { kind, invite_tag, work_level, work_nonce, postage_nonce, setup };
        c.validate()?;
        Ok(c)
    }

    /// The bytes over which `request_id` is computed: the encoding with `postage_nonce` zero.
    pub fn id_input(&self) -> Result<Vec<u8>> {
        let mut e = self.encode()?;
        zero_range(&mut e, CONTACT_REQUEST_POSTAGE_OFFSET, 8);
        Ok(e)
    }

    /// `request_id = BLAKE3(encoding with postage_nonce zero)[0..16]` (M1a spec §6.4).
    pub fn request_id(&self) -> Result<[u8; 16]> {
        let h = blake3::hash(&self.id_input()?);
        let mut id = [0u8; 16];
        id.copy_from_slice(&h.as_bytes()[..16]);
        Ok(id)
    }

    /// `core` of the work puzzle: the encoding with `work_nonce` and `postage_nonce` zero.
    pub fn puzzle_core(&self) -> Result<Vec<u8>> {
        let mut e = self.encode()?;
        zero_range(&mut e, CONTACT_REQUEST_WORK_NONCE_OFFSET, 16);
        Ok(e)
    }
}

fn zero_range(v: &mut [u8], at: usize, n: usize) {
    if let Some(s) = v.get_mut(at..at + n) {
        s.fill(0);
    }
}

// ------------------------------------------------------------------------------- request body

/// Request body (M1a spec §6.6, C1; M5c layouts §2), 952 B, inside the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestBody {
    /// The claimed account (M1a spec §6.9).
    pub requester_id: [u8; ACCOUNT_ID_LEN],
    pub name: Vec<u8>,
    /// Random, not all zero, for either kind of link: the inviter's answer goes under the tag that
    /// both ends derive from it, and under a cover that nobody else with the link can take off
    /// (M1b §6.7).
    pub reply_key: [u8; 32],
    pub access_mac: Option<[u8; 32]>,
    /// Single-use: empty; reusable: exactly 48.
    pub tokens: Vec<[u8; INTRO_TOKEN_LEN]>,
    /// The word that was in the link: with a personal (reusable) one always, else never.
    pub word: Option<Word>,
}

const TOKENS_OFFSET: usize = 165;
const REQUEST_WORD_OFFSET: usize = TOKENS_OFFSET + INTRO_TOKENS as usize * INTRO_TOKEN_LEN;

impl RequestBody {
    fn validate(&self, kind: InviteKind) -> Result<()> {
        if self.name.len() > DISPLAY_NAME_MAX {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::Name), 34));
        }
        let tokens_ok = match kind {
            InviteKind::SingleUse => self.tokens.is_empty(),
            InviteKind::Reusable => self.tokens.len() == INTRO_TOKENS as usize,
        };
        if self.reply_key == [0u8; 32] {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::ReplyTag), 99));
        }
        if !tokens_ok {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::TokenCount), 164));
        }
        if self.word.is_some() != (kind == InviteKind::Reusable) {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::LinkWord), REQUEST_WORD_OFFSET));
        }
        Ok(())
    }

    pub fn encode(&self, kind: InviteKind) -> Result<Vec<u8>> {
        self.validate(kind)?;
        let mut out = vec![0u8; REQUEST_BODY_LEN];
        let mut w = Writer::new(&mut out);
        write_header(&mut w)?;
        w.bytes(&self.requester_id)?;
        write_name(&mut w, &self.name)?;
        w.bytes(&self.reply_key)?;
        w.u8(u8::from(self.access_mac.is_some()))?;
        match &self.access_mac {
            Some(m) => w.bytes(m)?,
            None => w.zeros(32)?,
        }
        w.u8(self.tokens.len() as u8)?;
        for t in &self.tokens {
            w.bytes(t)?;
        }
        w.zeros((INTRO_TOKENS as usize - self.tokens.len()) * INTRO_TOKEN_LEN)?;
        match &self.word {
            Some(x) => {
                w.u8(x.kind as u8)?;
                w.bytes(&x.word)?;
            }
            None => w.zeros(1 + INVITE_KEY_LEN)?,
        }
        w.zeros(2)?;
        w.finish()?;
        Ok(out)
    }

    pub fn decode(input: &[u8], kind: InviteKind) -> Result<Self> {
        let mut r = Reader::new(input);
        header(&mut r)?;
        let requester_id = *r.array::<ACCOUNT_ID_LEN>()?;
        let name = read_name(&mut r)?;
        let reply_key = *r.array::<32>()?;
        let flags_at = r.offset();
        let flags = r.u8()?;
        if flags & !1 != 0 {
            return Err(WireError::new(ErrorKind::ReservedNonZero, flags_at));
        }
        let mac = *r.array::<32>()?;
        let access_mac = if flags & 1 == 1 {
            Some(mac)
        } else {
            if mac != [0u8; 32] {
                return Err(WireError::new(ErrorKind::PaddingNonZero, flags_at + 1));
            }
            None
        };
        let tc_at = r.offset();
        let tc = usize::from(r.u8()?);
        if tc != 0 && tc != INTRO_TOKENS as usize {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::TokenCount), tc_at));
        }
        let mut tokens = Vec::with_capacity(tc);
        for _ in 0..tc {
            tokens.push(*r.array::<INTRO_TOKEN_LEN>()?);
        }
        r.zeros((INTRO_TOKENS as usize - tc) * INTRO_TOKEN_LEN, ErrorKind::PaddingNonZero)?;
        let w_at = r.offset();
        let word = match r.u8()? {
            0 => {
                r.zeros(INVITE_KEY_LEN, ErrorKind::PaddingNonZero)?;
                None
            }
            k => Some(Word { kind: WordKind::from_u8(k, w_at)?, word: *r.array()? }),
        };
        r.zeros(2, ErrorKind::PaddingNonZero)?;
        r.finish()?;
        debug_assert_eq!(TOKENS_OFFSET, tc_at + 1);
        let b = Self { requester_id, name, reply_key, access_mac, tokens, word };
        b.validate(kind)?;
        Ok(b)
    }
}

// ---------------------------------------------------------------------------- address key set

/// Address key set (M1a spec §8.4; M5a §7.4: `beacon_pub` and `manifest_version` added), 318 B.
/// Holds secrets: not `Clone`.
#[derive(Debug)]
pub struct AddressKeySet {
    /// ≥ 1.
    pub aks_version: u64,
    /// The version of the own manifest its maker held when it made the set, ≥ 1. Sets compare by
    /// `(manifest_version, aks_version)` (orch's ruling 1, 2026-12-16): a revocation raises the
    /// manifest version, so the revoker's set beats every set the revoked device made. The set is
    /// not signed, so this is its sender's claim; `hp-identity` decides when to believe it.
    pub manifest_version: u64,
    pub effective_epoch: u64,
    pub tag_key: SecretKey32,
    pub addr_key: SecretKey32,
    /// `None` iff the account does not permit mutual-contact proofs.
    pub intro_key: Option<SecretKey32>,
    /// 0..=5 mailbox keys.
    pub mbox_keys: Vec<SecretKey32>,
    /// The account beacon's public key `BK_pub` (M5a §6.3), non-zero. Its seed never goes to a
    /// contact; own devices hold it in [`OwnAddressKeySet`].
    pub beacon_pub: [u8; 32],
}

impl AddressKeySet {
    /// Offset of `beacon_pub` in the encoding.
    pub const BEACON_PUB_OFFSET: usize = ADDRESS_KEY_SET_LEN - 2 - 32;

    /// The 318-byte encoding. Secret: it holds every key of the set.
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        if self.aks_version == 0 {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::AksVersion), 2));
        }
        if self.manifest_version == 0 {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::AksManifestVersion), 10));
        }
        if self.mbox_keys.len() > INVITE_MBOX_SLOTS {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::MailboxCount), 123));
        }
        if self.beacon_pub == [0u8; 32] {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::BeaconPub), Self::BEACON_PUB_OFFSET));
        }
        let mut out = Zeroizing::new(vec![0u8; ADDRESS_KEY_SET_LEN]);
        let mut w = Writer::new(&mut out);
        w.u8(SUITE_V2)?;
        w.u8(AKS_FMT_V3)?;
        w.u64(self.aks_version)?;
        w.u64(self.manifest_version)?;
        w.u64(self.effective_epoch)?;
        w.bytes(self.tag_key.expose_secret())?;
        w.bytes(self.addr_key.expose_secret())?;
        w.u8(u8::from(self.intro_key.is_some()))?;
        match &self.intro_key {
            Some(k) => w.bytes(k.expose_secret())?,
            None => w.zeros(32)?,
        }
        w.u8(self.mbox_keys.len() as u8)?;
        for k in &self.mbox_keys {
            w.bytes(k.expose_secret())?;
        }
        w.zeros((INVITE_MBOX_SLOTS - self.mbox_keys.len()) * 32)?;
        w.bytes(&self.beacon_pub)?;
        w.zeros(2)?;
        w.finish()?;
        Ok(out)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        if r.u8()? != SUITE_V2 {
            return Err(WireError::new(ErrorKind::UnknownSuite, 0));
        }
        if r.u8()? != AKS_FMT_V3 {
            return Err(WireError::new(ErrorKind::UnknownFormat, 1));
        }
        let v_at = r.offset();
        let aks_version = r.u64()?;
        if aks_version == 0 {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::AksVersion), v_at));
        }
        let m_at = r.offset();
        let manifest_version = r.u64()?;
        if manifest_version == 0 {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::AksManifestVersion), m_at));
        }
        let effective_epoch = r.u64()?;
        let tag_key = SecretKey32(*r.array::<32>()?);
        let addr_key = SecretKey32(*r.array::<32>()?);
        let f_at = r.offset();
        let flags = r.u8()?;
        if flags & !1 != 0 {
            return Err(WireError::new(ErrorKind::ReservedNonZero, f_at));
        }
        let ik = SecretKey32(*r.array::<32>()?);
        let intro_key = if flags & 1 == 1 {
            if ik.0 == [0u8; 32] {
                return Err(WireError::new(ErrorKind::OutOfRange(Field::IntroKey), f_at + 1));
            }
            Some(ik)
        } else {
            if ik.0 != [0u8; 32] {
                return Err(WireError::new(ErrorKind::PaddingNonZero, f_at + 1));
            }
            None
        };
        let mc_at = r.offset();
        let mc = usize::from(r.u8()?);
        if mc > INVITE_MBOX_SLOTS {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::MailboxCount), mc_at));
        }
        let mut mbox_keys = Vec::with_capacity(mc);
        for _ in 0..mc {
            mbox_keys.push(SecretKey32(*r.array::<32>()?));
        }
        r.zeros((INVITE_MBOX_SLOTS - mc) * 32, ErrorKind::PaddingNonZero)?;
        let b_at = r.offset();
        debug_assert_eq!(b_at, Self::BEACON_PUB_OFFSET);
        let beacon_pub = *r.array::<32>()?;
        if beacon_pub == [0u8; 32] {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::BeaconPub), b_at));
        }
        r.zeros(2, ErrorKind::PaddingNonZero)?;
        r.finish()?;
        Ok(Self { aks_version, manifest_version, effective_epoch, tag_key, addr_key, intro_key, mbox_keys, beacon_pub })
    }
}

/// The account's own address key set as own devices hold it (M5a §7.4): `AddressKeySet (318) ‖
/// beacon_seed (32)`, 350 B. It travels in `OwnAks`, `AksUpdate`, the link transfer and backup
/// section 1, never to a contact. `beacon_seed` is non-zero. Whether `beacon_pub` is the key made
/// from `beacon_seed` is checked by `hp-identity`, which has the curve (`aks::check_own`).
#[derive(Debug)]
pub struct OwnAddressKeySet {
    pub set: AddressKeySet,
    pub beacon_seed: SecretKey32,
}

impl OwnAddressKeySet {
    /// The 350-byte encoding. Secret.
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        if self.beacon_seed.expose_secret() == &[0u8; 32] {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::BeaconSeed), ADDRESS_KEY_SET_LEN));
        }
        let mut out = Zeroizing::new(Vec::with_capacity(OWN_ADDRESS_KEY_SET_LEN));
        out.extend_from_slice(&self.set.encode()?);
        out.extend_from_slice(self.beacon_seed.expose_secret());
        Ok(out)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        if input.len() != OWN_ADDRESS_KEY_SET_LEN {
            let at = input.len().min(OWN_ADDRESS_KEY_SET_LEN);
            return Err(WireError::new(if input.len() < OWN_ADDRESS_KEY_SET_LEN { ErrorKind::Truncated } else { ErrorKind::TrailingBytes }, at));
        }
        let (a, b) = input.split_at(ADDRESS_KEY_SET_LEN);
        let set = AddressKeySet::decode(a)?;
        let mut seed = [0u8; 32];
        seed.copy_from_slice(b);
        if seed == [0u8; 32] {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::BeaconSeed), ADDRESS_KEY_SET_LEN));
        }
        Ok(Self { set, beacon_seed: SecretKey32(seed) })
    }
}

// --------------------------------------------------------------------------------- vault types

/// Which software vault made a blob (M1a spec §2.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VaultKind {
    InMemory = 0x01,
    Passphrase = 0x02,
}

/// Vault slot (M1a spec §2.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VaultSlot {
    Device = 0x01,
    Account = 0x02,
}

/// Wrapped key of the software vaults (M1a spec §2.2), 92 B:
/// `suite ‖ fmt ‖ kind ‖ slot ‖ salt (16) ‖ nonce (24) ‖ ciphertext (32) ‖ tag (16)`.
/// The in-memory vault writes a zero salt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultBlob {
    pub kind: VaultKind,
    pub slot: VaultSlot,
    pub salt: [u8; VAULT_SALT_LEN],
    pub nonce: [u8; XNONCE_LEN],
    /// Ciphertext ‖ tag of the 32-byte key.
    pub sealed: [u8; 32 + AEAD_TAG_LEN],
}

impl VaultBlob {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(VAULT_BLOB_LEN);
        out.extend_from_slice(&[SUITE_V2, OBJECT_FMT_V1, self.kind as u8, self.slot as u8]);
        out.extend_from_slice(&self.salt);
        out.extend_from_slice(&self.nonce);
        out.extend_from_slice(&self.sealed);
        out
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        header(&mut r)?;
        let kind = match r.u8()? {
            0x01 => VaultKind::InMemory,
            0x02 => VaultKind::Passphrase,
            _ => return Err(WireError::new(ErrorKind::OutOfRange(Field::VaultKind), 2)),
        };
        let slot = match r.u8()? {
            0x01 => VaultSlot::Device,
            0x02 => VaultSlot::Account,
            _ => return Err(WireError::new(ErrorKind::OutOfRange(Field::VaultSlot), 3)),
        };
        let salt = *r.array::<VAULT_SALT_LEN>()?;
        let nonce = *r.array::<XNONCE_LEN>()?;
        let sealed = *r.array::<{ 32 + AEAD_TAG_LEN }>()?;
        r.finish()?;
        Ok(Self { kind, slot, salt, nonce, sealed })
    }

    /// Associated data of the seal: `"hp-vault" ‖ kind ‖ slot`.
    pub fn aad(kind: VaultKind, slot: VaultSlot) -> [u8; 10] {
        let mut a = [0u8; 10];
        a[..8].copy_from_slice(b"hp-vault");
        a[8] = kind as u8;
        a[9] = slot as u8;
        a
    }
}

/// `vault.bin` (M1a spec §2.3): `suite ‖ fmt ‖ device_len (2) ‖ device_blob ‖ account_len (2) ‖
/// account_blob`, each blob 1..=512 bytes and opaque here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultFile {
    pub device_blob: Vec<u8>,
    pub account_blob: Vec<u8>,
}

impl VaultFile {
    pub fn encode(&self) -> Result<Vec<u8>> {
        for b in [&self.device_blob, &self.account_blob] {
            if b.is_empty() || b.len() > VAULT_BLOB_MAX {
                return Err(WireError::new(ErrorKind::OutOfRange(Field::VaultBlobLen), 2));
            }
        }
        let mut out = Vec::with_capacity(6 + self.device_blob.len() + self.account_blob.len());
        out.extend_from_slice(&[SUITE_V2, OBJECT_FMT_V1]);
        out.extend_from_slice(&(self.device_blob.len() as u16).to_be_bytes());
        out.extend_from_slice(&self.device_blob);
        out.extend_from_slice(&(self.account_blob.len() as u16).to_be_bytes());
        out.extend_from_slice(&self.account_blob);
        Ok(out)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        header(&mut r)?;
        fn blob(r: &mut Reader<'_>) -> Result<Vec<u8>> {
            let at = r.offset();
            let n = usize::from(r.u16()?);
            if n == 0 || n > VAULT_BLOB_MAX {
                return Err(WireError::new(ErrorKind::OutOfRange(Field::VaultBlobLen), at));
            }
            Ok(r.bytes(n)?.to_vec())
        }
        let device_blob = blob(&mut r)?;
        let account_blob = blob(&mut r)?;
        r.finish()?;
        Ok(Self { device_blob, account_blob })
    }
}
