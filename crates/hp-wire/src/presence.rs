//! Presence record (HLD §7.2; spec §6.7): the 512-byte plaintext and the sealed BEP-44 value's
//! framing. Sealing and opening (XChaCha20-Poly1305) are done by the caller with `hp-crypto`.

use crate::codec::{Reader, Writer};
use crate::consts::{
    AEAD_TAG_LEN, ENDPOINT_LEN, OBJECT_FMT_V1, PRESENCE_ANCHOR_LEN, PRESENCE_MAX_IPV6,
    PRESENCE_PLAIN_LEN, PRESENCE_SEALED_LEN, SUITE_V2, XNONCE_LEN, ANCHORS_MAX,
};
use crate::endpoint::Endpoint;
use crate::error::{ErrorKind, Field, Result, WireError};

/// NAT behaviour class (HLD §7.2, values from spec §6.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NatClass {
    Unknown = 0,
    NoNat = 1,
    FullCone = 2,
    AddressRestricted = 3,
    PortRestricted = 4,
    Symmetric = 5,
}

impl NatClass {
    fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::Unknown,
            1 => Self::NoNat,
            2 => Self::FullCone,
            3 => Self::AddressRestricted,
            4 => Self::PortRestricted,
            5 => Self::Symmetric,
            _ => return None,
        })
    }
}

/// An anchor relay: endpoint and the relay's `node_key`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Anchor {
    pub endpoint: Endpoint,
    pub node_key: [u8; 32],
}

/// Presence record plaintext.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresencePlain {
    /// Unix seconds.
    pub timestamp: u64,
    pub nat_class: NatClass,
    /// Reflexive IPv4 address and port; the port is non-zero.
    pub ipv4: Option<([u8; 4], u16)>,
    /// Mapped port (UPnP / NAT-PMP / PCP); non-zero.
    pub mapped_port: Option<u16>,
    /// Up to 3; ports non-zero.
    pub ipv6: Vec<Endpoint>,
    pub node_key: [u8; 32],
    /// Up to 3; ports non-zero.
    pub anchors: Vec<Anchor>,
    /// v3 onion service public key.
    pub onion: Option<[u8; 32]>,
}

const F_IPV4: u8 = 1 << 0;
const F_MAPPED: u8 = 1 << 1;
const F_ONION: u8 = 1 << 2;

const O_FLAGS: usize = 8;
const O_NAT: usize = 9;
const O_IPV4: usize = 10;
const O_MAPPED: usize = 16;
const O_IPV6_COUNT: usize = 18;
const O_IPV6: usize = 19;
const O_ANCHOR_COUNT: usize = 105;
const O_ANCHORS: usize = 106;
const O_ONION: usize = 256;
const O_PAD: usize = 288;

impl PresencePlain {
    fn validate(&self) -> Result<()> {
        if matches!(self.ipv4, Some((_, 0))) {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::Ipv4), O_IPV4 + 4));
        }
        if self.mapped_port == Some(0) {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::MappedPort), O_MAPPED));
        }
        if self.ipv6.len() > usize::from(PRESENCE_MAX_IPV6) {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::Ipv6Count), O_IPV6_COUNT));
        }
        if let Some(i) = self.ipv6.iter().position(|e| e.port == 0) {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::Ipv6), O_IPV6 + i * ENDPOINT_LEN));
        }
        if self.anchors.len() > usize::from(ANCHORS_MAX) {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::AnchorCount), O_ANCHOR_COUNT));
        }
        if let Some(i) = self.anchors.iter().position(|a| a.endpoint.port == 0) {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::Anchor), O_ANCHORS + i * PRESENCE_ANCHOR_LEN));
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<[u8; PRESENCE_PLAIN_LEN]> {
        self.validate()?;
        let mut out = [0u8; PRESENCE_PLAIN_LEN];
        let mut w = Writer::new(&mut out);
        w.u64(self.timestamp)?;
        let mut flags = 0;
        if self.ipv4.is_some() {
            flags |= F_IPV4;
        }
        if self.mapped_port.is_some() {
            flags |= F_MAPPED;
        }
        if self.onion.is_some() {
            flags |= F_ONION;
        }
        w.u8(flags)?;
        w.u8(self.nat_class as u8)?;
        let (a4, p4) = self.ipv4.unwrap_or(([0; 4], 0));
        w.bytes(&a4)?;
        w.u16(p4)?;
        w.u16(self.mapped_port.unwrap_or(0))?;
        w.u8(self.ipv6.len() as u8)?;
        for e in &self.ipv6 {
            e.write(&mut w)?;
        }
        w.zeros((usize::from(PRESENCE_MAX_IPV6) - self.ipv6.len()) * ENDPOINT_LEN)?;
        w.bytes(&self.node_key)?;
        w.u8(self.anchors.len() as u8)?;
        for a in &self.anchors {
            a.endpoint.write(&mut w)?;
            w.bytes(&a.node_key)?;
        }
        w.zeros((usize::from(ANCHORS_MAX) - self.anchors.len()) * PRESENCE_ANCHOR_LEN)?;
        w.bytes(&self.onion.unwrap_or([0; 32]))?;
        w.zeros(PRESENCE_PLAIN_LEN - O_PAD)?;
        w.finish()?;
        Ok(out)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        let timestamp = r.u64()?;
        let flags = r.u8()?;
        if flags & !(F_IPV4 | F_MAPPED | F_ONION) != 0 {
            return Err(WireError::new(ErrorKind::ReservedNonZero, O_FLAGS));
        }
        let nat_class = NatClass::from_u8(r.u8()?)
            .ok_or(WireError::new(ErrorKind::OutOfRange(Field::NatClass), O_NAT))?;
        let a4 = *r.array::<4>()?;
        let p4 = r.u16()?;
        let ipv4 = if flags & F_IPV4 != 0 {
            if p4 == 0 {
                return Err(WireError::new(ErrorKind::OutOfRange(Field::Ipv4), O_IPV4 + 4));
            }
            Some((a4, p4))
        } else {
            if a4 != [0; 4] || p4 != 0 {
                return Err(WireError::new(ErrorKind::OutOfRange(Field::Ipv4), O_IPV4));
            }
            None
        };
        let mp = r.u16()?;
        let mapped_port = match (flags & F_MAPPED != 0, mp) {
            (true, 0) | (false, 1..) => {
                return Err(WireError::new(ErrorKind::OutOfRange(Field::MappedPort), O_MAPPED));
            }
            (true, p) => Some(p),
            (false, _) => None,
        };
        let n6 = r.u8()?;
        if n6 > PRESENCE_MAX_IPV6 {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::Ipv6Count), O_IPV6_COUNT));
        }
        let mut ipv6 = Vec::with_capacity(usize::from(n6));
        for i in 0..PRESENCE_MAX_IPV6 {
            let at = r.offset();
            let e = Endpoint::read(&mut r)?;
            if i < n6 {
                if e.port == 0 {
                    return Err(WireError::new(ErrorKind::OutOfRange(Field::Ipv6), at));
                }
                ipv6.push(e);
            } else if !e.is_zero() {
                return Err(WireError::new(ErrorKind::PaddingNonZero, at));
            }
        }
        let node_key = *r.array::<32>()?;
        let na = r.u8()?;
        if na > ANCHORS_MAX {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::AnchorCount), O_ANCHOR_COUNT));
        }
        let mut anchors = Vec::with_capacity(usize::from(na));
        for i in 0..ANCHORS_MAX {
            let at = r.offset();
            let endpoint = Endpoint::read(&mut r)?;
            let key = *r.array::<32>()?;
            if i < na {
                if endpoint.port == 0 {
                    return Err(WireError::new(ErrorKind::OutOfRange(Field::Anchor), at));
                }
                anchors.push(Anchor { endpoint, node_key: key });
            } else if !endpoint.is_zero() || key != [0; 32] {
                return Err(WireError::new(ErrorKind::PaddingNonZero, at));
            }
        }
        let onion_b = *r.array::<32>()?;
        let onion = if flags & F_ONION != 0 {
            Some(onion_b)
        } else {
            if onion_b != [0; 32] {
                return Err(WireError::new(ErrorKind::OutOfRange(Field::Onion), O_ONION));
            }
            None
        };
        r.zeros(PRESENCE_PLAIN_LEN - O_PAD, ErrorKind::PaddingNonZero)?;
        r.finish()?;
        Ok(Self { timestamp, nat_class, ipv4, mapped_port, ipv6, node_key, anchors, onion })
    }
}

/// Sealed presence record framing (the BEP-44 value), 554 bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresenceSealed {
    pub nonce: [u8; XNONCE_LEN],
    /// XChaCha20-Poly1305 ciphertext of the 512-byte plaintext, followed by the 16-byte tag.
    pub ciphertext: Box<[u8; PRESENCE_PLAIN_LEN + AEAD_TAG_LEN]>,
}

impl PresenceSealed {
    /// The AEAD's associated data: `suite_id ‖ fmt`.
    pub const AAD: [u8; 2] = [SUITE_V2, OBJECT_FMT_V1];

    pub fn encode(&self) -> [u8; PRESENCE_SEALED_LEN] {
        let mut out = [0u8; PRESENCE_SEALED_LEN];
        let mut w = Writer::new(&mut out);
        let _ = w.bytes(&Self::AAD);
        let _ = w.bytes(&self.nonce);
        let _ = w.bytes(&self.ciphertext[..]);
        out
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        if r.u8()? != SUITE_V2 {
            return Err(WireError::new(ErrorKind::UnknownSuite, 0));
        }
        if r.u8()? != OBJECT_FMT_V1 {
            return Err(WireError::new(ErrorKind::UnknownFormat, 1));
        }
        let nonce = *r.array::<XNONCE_LEN>()?;
        let s = r.bytes(PRESENCE_PLAIN_LEN + AEAD_TAG_LEN)?;
        let mut ciphertext = Box::new([0u8; PRESENCE_PLAIN_LEN + AEAD_TAG_LEN]);
        ciphertext.copy_from_slice(s);
        r.finish()?;
        Ok(Self { nonce, ciphertext })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn offsets_match_spec() {
        use super::*;
        assert_eq!(O_IPV6 + 3 * ENDPOINT_LEN, 73);
        assert_eq!(O_ANCHOR_COUNT, 73 + 32);
        assert_eq!(O_ANCHORS + 3 * PRESENCE_ANCHOR_LEN, O_ONION);
        assert_eq!(O_ONION + 32, O_PAD);
    }
}
