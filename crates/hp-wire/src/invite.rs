//! Invite link and QR payload (HLD §5.3; spec §6.4).

use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::base64url;
use crate::codec::{Reader, Writer};
use crate::consts::{
    ACCOUNT_ID_LEN, BLE_SERVICE_DATA_LEN, ENDPOINT_LEN, INVITE_LINK_PREFIX, INVITE_MAX_HINTS,
    INVITE_FMT_V2, INVITE_KEY_LEN, INVITE_MAX_NODES, INVITE_SEED_LEN, SUITE_V2, TAG_LEN,
};
use crate::block::{LinkWord, Word, WordKind};
use crate::endpoint::Endpoint;
use crate::error::{ErrorKind, Field, Result, WireError};

/// Invite kind (HLD §5.3, D11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InviteKind {
    SingleUse = 0x01,
    Reusable = 0x02,
}

/// The 32-byte invite seed. Secret: zeroized on drop, not `Clone`, no `Debug` output.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct InviteSeed([u8; INVITE_SEED_LEN]);

impl InviteSeed {
    pub fn from_bytes(b: [u8; INVITE_SEED_LEN]) -> Self {
        Self(b)
    }
    pub fn expose_secret(&self) -> &[u8; INVITE_SEED_LEN] {
        &self.0
    }
}

impl core::fmt::Debug for InviteSeed {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("InviteSeed(<redacted>)")
    }
}

/// Link hints, QR payload only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hints {
    /// BLE service data (HLD §7.1).
    pub ble: Option<[u8; BLE_SERVICE_DATA_LEN]>,
    /// LAN endpoint.
    pub lan: Option<Endpoint>,
}

impl Hints {
    fn count(&self) -> u8 {
        u8::from(self.ble.is_some()) + u8::from(self.lan.is_some())
    }
}

const HINT_BLE: u8 = 0x01;
const HINT_LAN: u8 = 0x02;

/// An invite. Not `Clone`, because it holds the seed.
#[derive(Debug)]
pub struct Invite {
    pub kind: InviteKind,
    pub account_id: [u8; ACCOUNT_ID_LEN],
    pub seed: InviteSeed,
    /// Unix minutes; 0 = no expiry (reusable links only).
    pub expiry: u32,
    /// In a personal (reusable) link always, in a one-time one never (M5c layouts §2).
    pub word: Option<LinkWord>,
    /// Up to 4 DHT nodes.
    pub nodes: Vec<Endpoint>,
    /// QR payload only; must be empty in a link.
    pub hints: Hints,
}

fn check_endpoint(e: &Endpoint, offset: usize, field: Field) -> Result<()> {
    if e.port == 0 || e.addr == [0u8; 16] {
        return Err(WireError::new(ErrorKind::OutOfRange(field), offset));
    }
    Ok(())
}

/// Offset of `expiry`, and of what comes after it.
const EXPIRY_AT: usize = 67;
const WORD_AT: usize = EXPIRY_AT + 4;
/// `word_kind ‖ word ‖ tag`, in a personal link.
const WORD_LEN: usize = 1 + INVITE_KEY_LEN + TAG_LEN;

impl Invite {
    /// Offset of the number of nodes.
    fn nodes_at(&self) -> usize {
        WORD_AT + if self.word.is_some() { WORD_LEN } else { 0 }
    }

    fn validate(&self, allow_hints: bool) -> Result<()> {
        if self.kind == InviteKind::SingleUse && self.expiry == 0 {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::Expiry), EXPIRY_AT));
        }
        if self.word.is_some() != (self.kind == InviteKind::Reusable) {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::LinkWord), WORD_AT));
        }
        let nodes_at = self.nodes_at();
        if self.nodes.len() > usize::from(INVITE_MAX_NODES) {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::NodeCount), nodes_at));
        }
        for (i, n) in self.nodes.iter().enumerate() {
            check_endpoint(n, nodes_at + 1 + i * ENDPOINT_LEN, Field::Node)?;
        }
        if !allow_hints && self.hints.count() > 0 {
            return Err(WireError::new(ErrorKind::HintNotAllowed, nodes_at + 1 + self.nodes.len() * ENDPOINT_LEN));
        }
        if let Some(l) = &self.hints.lan {
            check_endpoint(l, 0, Field::Hint)?;
        }
        Ok(())
    }

    fn encoded_len(&self) -> usize {
        let mut n = self.nodes_at() + 1 + self.nodes.len() * ENDPOINT_LEN + 1;
        if self.hints.ble.is_some() {
            n += 2 + BLE_SERVICE_DATA_LEN;
        }
        if self.hints.lan.is_some() {
            n += 2 + ENDPOINT_LEN;
        }
        n
    }

    fn encode_payload(&self, allow_hints: bool) -> Result<Vec<u8>> {
        self.validate(allow_hints)?;
        let mut out = vec![0u8; self.encoded_len()];
        let mut w = Writer::new(&mut out);
        w.u8(SUITE_V2)?;
        w.u8(INVITE_FMT_V2)?;
        w.u8(self.kind as u8)?;
        w.bytes(&self.account_id)?;
        w.bytes(self.seed.expose_secret())?;
        w.u32(self.expiry)?;
        if let Some(l) = &self.word {
            w.u8(l.word.kind as u8)?;
            w.bytes(&l.word.word)?;
            w.bytes(&l.tag)?;
        }
        w.u8(self.nodes.len() as u8)?;
        for n in &self.nodes {
            n.write(&mut w)?;
        }
        w.u8(self.hints.count())?;
        if let Some(b) = &self.hints.ble {
            w.u8(HINT_BLE)?;
            w.u8(BLE_SERVICE_DATA_LEN as u8)?;
            w.bytes(b)?;
        }
        if let Some(l) = &self.hints.lan {
            w.u8(HINT_LAN)?;
            w.u8(ENDPOINT_LEN as u8)?;
            l.write(&mut w)?;
        }
        w.finish()?;
        Ok(out)
    }

    fn decode_payload(input: &[u8], allow_hints: bool, base: usize) -> Result<Self> {
        let at = |e: WireError| WireError::new(e.kind, base + e.offset);
        Self::decode_payload_inner(input, allow_hints).map_err(at)
    }

    fn decode_payload_inner(input: &[u8], allow_hints: bool) -> Result<Self> {
        let mut r = Reader::new(input);
        if r.u8()? != SUITE_V2 {
            return Err(WireError::new(ErrorKind::UnknownSuite, 0));
        }
        if r.u8()? != INVITE_FMT_V2 {
            return Err(WireError::new(ErrorKind::UnknownFormat, 1));
        }
        let kind = match r.u8()? {
            0x01 => InviteKind::SingleUse,
            0x02 => InviteKind::Reusable,
            _ => return Err(WireError::new(ErrorKind::OutOfRange(Field::Kind), 2)),
        };
        let account_id = *r.array::<ACCOUNT_ID_LEN>()?;
        let seed = InviteSeed(*r.array::<INVITE_SEED_LEN>()?);
        let expiry = r.u32()?;
        if kind == InviteKind::SingleUse && expiry == 0 {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::Expiry), EXPIRY_AT));
        }
        let word = match kind {
            InviteKind::SingleUse => None,
            InviteKind::Reusable => {
                let at = r.offset();
                let kind = WordKind::from_u8(r.u8()?, at)?;
                Some(LinkWord { word: Word { kind, word: *r.array()? }, tag: *r.array()? })
            }
        };
        let nc_at = r.offset();
        let node_count = r.u8()?;
        if node_count > INVITE_MAX_NODES {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::NodeCount), nc_at));
        }
        let mut nodes = Vec::with_capacity(usize::from(node_count));
        for _ in 0..node_count {
            let off = r.offset();
            let e = Endpoint::read(&mut r)?;
            check_endpoint(&e, off, Field::Node)?;
            nodes.push(e);
        }
        let hc_at = r.offset();
        let hint_count = r.u8()?;
        if !allow_hints && hint_count != 0 {
            return Err(WireError::new(ErrorKind::HintNotAllowed, hc_at));
        }
        if hint_count > INVITE_MAX_HINTS {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::HintCount), hc_at));
        }
        let mut hints = Hints::default();
        let mut last_type = 0u8;
        for _ in 0..hint_count {
            let off = r.offset();
            let ty = r.u8()?;
            let len = r.u8()?;
            // Types in strictly ascending order: each at most once, and the encoding canonical.
            if ty <= last_type {
                return Err(WireError::new(ErrorKind::NotSorted(Field::Hint), off));
            }
            last_type = ty;
            match (ty, usize::from(len)) {
                (HINT_BLE, BLE_SERVICE_DATA_LEN) => hints.ble = Some(*r.array::<BLE_SERVICE_DATA_LEN>()?),
                (HINT_LAN, ENDPOINT_LEN) => {
                    let e = Endpoint::read(&mut r)?;
                    check_endpoint(&e, off + 2, Field::Hint)?;
                    hints.lan = Some(e);
                }
                (HINT_BLE | HINT_LAN, _) => return Err(WireError::new(ErrorKind::OutOfRange(Field::Hint), off + 1)),
                _ => return Err(WireError::new(ErrorKind::UnknownType, off)),
            }
        }
        r.finish()?;
        Ok(Self { kind, account_id, seed, expiry, word, nodes, hints })
    }

    /// Binary payload of an invite link (no hints).
    pub fn encode_link_payload(&self) -> Result<Vec<u8>> {
        self.encode_payload(false)
    }
    /// Binary payload of a QR code (hints allowed).
    pub fn encode_qr_payload(&self) -> Result<Vec<u8>> {
        self.encode_payload(true)
    }
    pub fn decode_link_payload(input: &[u8]) -> Result<Self> {
        Self::decode_payload(input, false, 0)
    }
    pub fn decode_qr_payload(input: &[u8]) -> Result<Self> {
        Self::decode_payload(input, true, 0)
    }

    /// `hushpeer://i/<base64url>` for a link.
    pub fn to_link(&self) -> Result<String> {
        Ok(format!("{INVITE_LINK_PREFIX}{}", base64url::encode(&self.encode_link_payload()?)))
    }
    /// The same URL text with hints, for the QR code (spec §6.4).
    pub fn to_qr_text(&self) -> Result<String> {
        Ok(format!("{INVITE_LINK_PREFIX}{}", base64url::encode(&self.encode_qr_payload()?)))
    }
    pub fn from_link(text: &str) -> Result<Self> {
        Self::from_text(text, false)
    }
    pub fn from_qr_text(text: &str) -> Result<Self> {
        Self::from_text(text, true)
    }

    fn from_text(text: &str, allow_hints: bool) -> Result<Self> {
        let b = text.as_bytes();
        let p = INVITE_LINK_PREFIX.as_bytes();
        let rest = b.strip_prefix(p).ok_or(WireError::new(ErrorKind::BadPrefix, 0))?;
        let mut payload = base64url::decode(rest, p.len())?;
        // Error offsets inside the payload refer to decoded bytes, reported after the prefix.
        let out = Self::decode_payload(&payload, allow_hints, p.len());
        payload.zeroize();
        out
    }
}
