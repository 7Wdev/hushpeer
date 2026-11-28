//! Bundle (HLD §8.3; spec §6.2) and symbol-bundle payload (spec §6.3).

use crate::codec::{Reader, Writer};
use crate::consts::{
    BUNDLE_ID_LEN, BUNDLE_LEN, BUNDLE_PAYLOAD_LEN, BUNDLE_PRIORITY_MAX, BUNDLE_VER, OBJECT_ID_LEN,
    POSTAGE_NONCE_LEN, PRM_SYMBOL_SMALL, SYMBOL_MAC_LEN, SYMBOL_USED_LEN, SYMBOL_VER, TAG_LEN,
    TAG_SLOTS,
};
use crate::error::{ErrorKind, Field, Result, WireError};

/// Bundle kind, the low two bits of `class`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BundleKind {
    Msg = 0,
    Symbol = 1,
    Ack = 2,
    Control = 3,
}

impl BundleKind {
    fn from_bits(b: u8) -> Self {
        match b & 0b11 {
            0 => Self::Msg,
            1 => Self::Symbol,
            2 => Self::Ack,
            _ => Self::Control,
        }
    }
}

/// The 408-byte payload: a symbol payload for `kind = symbol`, otherwise an opaque sealed
/// envelope (HLD §6.3, defined in M1).
#[derive(Clone, PartialEq, Eq)]
pub enum Payload {
    Sealed(Box<[u8; BUNDLE_PAYLOAD_LEN]>),
    Symbol(Box<SymbolPayload>),
}

impl core::fmt::Debug for Payload {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Sealed(_) => f.write_str("Sealed(..)"),
            Self::Symbol(s) => s.fmt(f),
        }
    }
}

/// Symbol-bundle payload (spec §6.3).
#[derive(Clone, PartialEq, Eq)]
pub struct SymbolPayload {
    pub object_id: [u8; OBJECT_ID_LEN],
    pub symbol_index: u32,
    pub symbol: [u8; PRM_SYMBOL_SMALL],
    pub mac: [u8; SYMBOL_MAC_LEN],
}

impl core::fmt::Debug for SymbolPayload {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SymbolPayload")
            .field("symbol_index", &self.symbol_index)
            .finish_non_exhaustive()
    }
}

impl SymbolPayload {
    pub fn encode(&self) -> [u8; BUNDLE_PAYLOAD_LEN] {
        let mut out = [0u8; BUNDLE_PAYLOAD_LEN];
        // The buffer has the exact size; these writes cannot fail.
        let _ = self.encode_into(&mut out);
        out
    }

    fn encode_into(&self, out: &mut [u8; BUNDLE_PAYLOAD_LEN]) -> Result<()> {
        let mut w = Writer::new(out);
        w.u8(SYMBOL_VER)?;
        w.bytes(&self.object_id)?;
        w.u32(self.symbol_index)?;
        w.bytes(&self.symbol)?;
        w.bytes(&self.mac)?;
        w.zeros(BUNDLE_PAYLOAD_LEN - SYMBOL_USED_LEN)?;
        w.finish()
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        if r.remaining() < BUNDLE_PAYLOAD_LEN {
            return Err(WireError::new(ErrorKind::Truncated, input.len()));
        }
        if r.u8()? != SYMBOL_VER {
            return Err(WireError::new(ErrorKind::UnknownVersion, 0));
        }
        let object_id = *r.array::<OBJECT_ID_LEN>()?;
        let symbol_index = r.u32()?;
        let symbol = *r.array::<PRM_SYMBOL_SMALL>()?;
        let mac = *r.array::<SYMBOL_MAC_LEN>()?;
        r.zeros(BUNDLE_PAYLOAD_LEN - SYMBOL_USED_LEN, ErrorKind::PaddingNonZero)?;
        r.finish()?;
        Ok(Self { object_id, symbol_index, symbol, mac })
    }
}

/// A bundle. Fields are private so that `bundle_id` always matches the content: it is
/// computed by [`Bundle::new`] and checked by [`Bundle::decode`]. Only the two mutable bytes
/// (`hops_left`, `copies`) and the postage nonce can change afterwards.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bundle {
    priority: u8,
    kind: BundleKind,
    hops_left: u8,
    copies: u8,
    expiry: u32,
    bundle_id: [u8; BUNDLE_ID_LEN],
    postage_nonce: [u8; POSTAGE_NONCE_LEN],
    tags: [[u8; TAG_LEN]; TAG_SLOTS],
    payload: Payload,
}

/// Inputs to [`Bundle::new`].
pub struct BundleFields {
    pub priority: u8,
    pub hops_left: u8,
    pub copies: u8,
    /// Unix minutes.
    pub expiry: u32,
    pub postage_nonce: [u8; POSTAGE_NONCE_LEN],
    /// Unused slots must already hold random bytes (HLD §8.3).
    pub tags: [[u8; TAG_LEN]; TAG_SLOTS],
    pub payload: Payload,
}

impl Bundle {
    /// Builds a bundle and computes its `bundle_id`. The kind follows from the payload: a
    /// symbol payload gives `Symbol`; a sealed payload takes `kind`, which must not be
    /// `Symbol`.
    pub fn new(kind: BundleKind, f: BundleFields) -> Result<Self> {
        if f.priority > BUNDLE_PRIORITY_MAX {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::Priority), 1));
        }
        if f.copies == 0 {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::Copies), 3));
        }
        let kind_ok = matches!(
            (&f.payload, kind),
            (Payload::Symbol(_), BundleKind::Symbol)
                | (Payload::Sealed(_), BundleKind::Msg | BundleKind::Ack | BundleKind::Control)
        );
        if !kind_ok {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::Kind), 1));
        }
        let mut b = Self {
            priority: f.priority,
            kind,
            hops_left: f.hops_left,
            copies: f.copies,
            expiry: f.expiry,
            bundle_id: [0; BUNDLE_ID_LEN],
            postage_nonce: f.postage_nonce,
            tags: f.tags,
            payload: f.payload,
        };
        b.bundle_id = compute_id(&b.encode());
        Ok(b)
    }

    pub fn priority(&self) -> u8 {
        self.priority
    }
    pub fn kind(&self) -> BundleKind {
        self.kind
    }
    pub fn hops_left(&self) -> u8 {
        self.hops_left
    }
    pub fn copies(&self) -> u8 {
        self.copies
    }
    /// Unix minutes.
    pub fn expiry(&self) -> u32 {
        self.expiry
    }
    pub fn bundle_id(&self) -> &[u8; BUNDLE_ID_LEN] {
        &self.bundle_id
    }
    pub fn postage_nonce(&self) -> &[u8; POSTAGE_NONCE_LEN] {
        &self.postage_nonce
    }
    pub fn tags(&self) -> &[[u8; TAG_LEN]; TAG_SLOTS] {
        &self.tags
    }
    pub fn payload(&self) -> &Payload {
        &self.payload
    }

    /// Mutable byte; not covered by `bundle_id`.
    pub fn set_hops_left(&mut self, v: u8) {
        self.hops_left = v;
    }

    /// Mutable byte; not covered by `bundle_id`. `0` is rejected.
    pub fn set_copies(&mut self, v: u8) -> Result<()> {
        if v == 0 {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::Copies), 3));
        }
        self.copies = v;
        Ok(())
    }

    /// Postage is computed over `bundle_id`, so the nonce is set after construction.
    pub fn set_postage_nonce(&mut self, n: [u8; POSTAGE_NONCE_LEN]) {
        self.postage_nonce = n;
    }

    pub fn encode(&self) -> [u8; BUNDLE_LEN] {
        let mut out = [0u8; BUNDLE_LEN];
        let _ = self.encode_into(&mut out);
        out
    }

    fn encode_into(&self, out: &mut [u8; BUNDLE_LEN]) -> Result<()> {
        let mut w = Writer::new(out);
        w.u8(BUNDLE_VER)?;
        w.u8((self.priority << 5) | self.kind as u8)?;
        w.u8(self.hops_left)?;
        w.u8(self.copies)?;
        w.u32(self.expiry)?;
        w.bytes(&self.bundle_id)?;
        w.bytes(&self.postage_nonce)?;
        for t in &self.tags {
            w.bytes(t)?;
        }
        match &self.payload {
            Payload::Sealed(p) => w.bytes(&p[..])?,
            Payload::Symbol(s) => w.bytes(&s.encode())?,
        }
        w.finish()
    }

    /// Decodes exactly one bundle and verifies its `bundle_id`.
    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        if r.remaining() < BUNDLE_LEN {
            return Err(WireError::new(ErrorKind::Truncated, input.len()));
        }
        if r.u8()? != BUNDLE_VER {
            return Err(WireError::new(ErrorKind::UnknownVersion, 0));
        }
        let class = r.u8()?;
        if class & 0b0001_1100 != 0 {
            return Err(WireError::new(ErrorKind::ReservedNonZero, 1));
        }
        let priority = class >> 5;
        let kind = BundleKind::from_bits(class);
        let hops_left = r.u8()?;
        let copies = r.u8()?;
        if copies == 0 {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::Copies), 3));
        }
        let expiry = r.u32()?;
        let bundle_id = *r.array::<BUNDLE_ID_LEN>()?;
        let postage_nonce = *r.array::<POSTAGE_NONCE_LEN>()?;
        let mut tags = [[0u8; TAG_LEN]; TAG_SLOTS];
        for t in &mut tags {
            *t = *r.array::<TAG_LEN>()?;
        }
        let at = r.offset();
        let raw = r.bytes(BUNDLE_PAYLOAD_LEN)?;
        r.finish()?;
        let payload = if kind == BundleKind::Symbol {
            Payload::Symbol(Box::new(SymbolPayload::decode(raw).map_err(|e| WireError::new(e.kind, at + e.offset))?))
        } else {
            let mut p = Box::new([0u8; BUNDLE_PAYLOAD_LEN]);
            p.copy_from_slice(raw);
            Payload::Sealed(p)
        };
        if compute_id(input) != bundle_id {
            return Err(WireError::new(ErrorKind::BundleIdMismatch, 8));
        }
        Ok(Self { priority, kind, hops_left, copies, expiry, bundle_id, postage_nonce, tags, payload })
    }
}

/// `BLAKE3(b[0..2] ‖ b[4..8] ‖ b[32..480])[0..16]` (HLD §8.3). `b` is a full 480-byte bundle;
/// callers have checked the length.
fn compute_id(b: &[u8]) -> [u8; BUNDLE_ID_LEN] {
    let mut h = blake3::Hasher::new();
    h.update(b.get(0..2).unwrap_or_default());
    h.update(b.get(4..8).unwrap_or_default());
    h.update(b.get(32..BUNDLE_LEN).unwrap_or_default());
    let mut id = [0u8; BUNDLE_ID_LEN];
    id.copy_from_slice(&h.finalize().as_bytes()[..BUNDLE_ID_LEN]);
    id
}
