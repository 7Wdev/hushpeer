//! Device manifest (HLD §5.1; spec §6.5) and prekey record (spec §6.6), suite `0x02` (M4c: the
//! AIK's triple key and signature, an XWH signed prekey; S7 §9.3, §9.5). Structure only: the
//! `account_id` hash and the signatures are checked by `hp-identity` (M1).

use crate::codec::{Reader, Writer};
use crate::consts::{
    ACCOUNT_ID_LEN, AIK_PUBLIC_KEY_LEN, AIK_SIGNATURE_LEN, DEVICE_ID_LEN, HYBRID_PUBLIC_KEY_LEN,
    HYBRID_SIGNATURE_LEN, MANIFEST_DEVICE_ENTRY_LEN, MANIFEST_MAX_DEVICES, MANIFEST_MAX_REVOKED,
    OBJECT_FMT_V1, PREKEY_RECORD_LEN, SUITE_V2, XWH_PUBLIC_KEY_LEN, XWING_PUBLIC_KEY_LEN,
};
use crate::error::{ErrorKind, Field, Result, WireError};

fn header(r: &mut Reader<'_>) -> Result<()> {
    if r.u8()? != SUITE_V2 {
        return Err(WireError::new(ErrorKind::UnknownSuite, 0));
    }
    if r.u8()? != OBJECT_FMT_V1 {
        return Err(WireError::new(ErrorKind::UnknownFormat, 1));
    }
    Ok(())
}

fn boxed<const N: usize>(r: &mut Reader<'_>) -> Result<Box<[u8; N]>> {
    let s = r.bytes(N)?;
    let mut b = Box::new([0u8; N]);
    b.copy_from_slice(s);
    Ok(b)
}

/// One device of a manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceEntry {
    pub device_id: [u8; DEVICE_ID_LEN],
    /// Hybrid verifying key of the device signing key.
    pub dsk_pub: Box<[u8; HYBRID_PUBLIC_KEY_LEN]>,
    /// X-Wing public key of the device identity KEM key.
    pub dik_pub: Box<[u8; XWING_PUBLIC_KEY_LEN]>,
    /// Unix seconds.
    pub added_at: u64,
}

/// A device manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub account_id: [u8; ACCOUNT_ID_LEN],
    /// The AIK's three keys: Ed25519 ‖ ML-DSA-65 ‖ SLH-DSA-SHA2-128s.
    pub aik_pub: Box<[u8; AIK_PUBLIC_KEY_LEN]>,
    pub version: u64,
    /// 1..=8 entries, strictly ascending by `device_id`.
    pub devices: Vec<DeviceEntry>,
    /// 0..=32 entries, strictly ascending, disjoint from `devices`.
    pub revoked: Vec<[u8; DEVICE_ID_LEN]>,
    /// AIK triple signature over all preceding bytes.
    pub sig_aik: Box<[u8; AIK_SIGNATURE_LEN]>,
}

const DEVICES_OFFSET: usize = 2 + ACCOUNT_ID_LEN + AIK_PUBLIC_KEY_LEN + 8;

impl Manifest {
    /// Length of the encoding.
    pub fn encoded_len(&self) -> usize {
        DEVICES_OFFSET
            + 1
            + self.devices.len() * MANIFEST_DEVICE_ENTRY_LEN
            + 1
            + self.revoked.len() * DEVICE_ID_LEN
            + AIK_SIGNATURE_LEN
    }

    /// Length of the prefix covered by `sig_aik`.
    pub fn signed_len(&self) -> usize {
        self.encoded_len() - AIK_SIGNATURE_LEN
    }

    fn validate(&self) -> Result<()> {
        if self.version == 0 {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::Version), DEVICES_OFFSET - 8));
        }
        if self.devices.is_empty() || self.devices.len() > usize::from(MANIFEST_MAX_DEVICES) {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::DeviceCount), DEVICES_OFFSET));
        }
        if self.revoked.len() > usize::from(MANIFEST_MAX_REVOKED) {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::RevokedCount), 0));
        }
        check_ids(self.devices.iter().map(|d| &d.device_id), Field::Device, DEVICES_OFFSET + 1, MANIFEST_DEVICE_ENTRY_LEN)?;
        // no all-zero id (M0 §6.5); in ascending order only the first can be one
        if self.devices.first().is_some_and(|d| d.device_id == [0; DEVICE_ID_LEN]) {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::Device), DEVICES_OFFSET + 1));
        }
        let rev_at = DEVICES_OFFSET + 2 + self.devices.len() * MANIFEST_DEVICE_ENTRY_LEN;
        check_ids(self.revoked.iter(), Field::Revoked, rev_at, DEVICE_ID_LEN)?;
        if self.revoked.first() == Some(&[0; DEVICE_ID_LEN]) {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::Revoked), rev_at));
        }
        for (i, r) in self.revoked.iter().enumerate() {
            if self.devices.iter().any(|d| &d.device_id == r) {
                return Err(WireError::new(ErrorKind::Duplicate(Field::Revoked), rev_at + i * DEVICE_ID_LEN));
            }
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let mut out = vec![0u8; self.encoded_len()];
        let mut w = Writer::new(&mut out);
        w.u8(SUITE_V2)?;
        w.u8(OBJECT_FMT_V1)?;
        w.bytes(&self.account_id)?;
        w.bytes(&self.aik_pub[..])?;
        w.u64(self.version)?;
        w.u8(self.devices.len() as u8)?;
        for d in &self.devices {
            w.bytes(&d.device_id)?;
            w.bytes(&d.dsk_pub[..])?;
            w.bytes(&d.dik_pub[..])?;
            w.u64(d.added_at)?;
        }
        w.u8(self.revoked.len() as u8)?;
        for r in &self.revoked {
            w.bytes(r)?;
        }
        w.bytes(&self.sig_aik[..])?;
        w.finish()?;
        Ok(out)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        header(&mut r)?;
        let account_id = *r.array::<ACCOUNT_ID_LEN>()?;
        let aik_pub = boxed::<AIK_PUBLIC_KEY_LEN>(&mut r)?;
        let v_at = r.offset();
        let version = r.u64()?;
        if version == 0 {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::Version), v_at));
        }
        let dc_at = r.offset();
        let dc = r.u8()?;
        if dc == 0 || dc > MANIFEST_MAX_DEVICES {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::DeviceCount), dc_at));
        }
        // Allocate only after the input is known to hold every entry.
        if r.remaining() < usize::from(dc) * MANIFEST_DEVICE_ENTRY_LEN {
            return Err(WireError::new(ErrorKind::Truncated, input.len()));
        }
        let mut devices: Vec<DeviceEntry> = Vec::with_capacity(usize::from(dc));
        for _ in 0..dc {
            let at = r.offset();
            let device_id = *r.array::<DEVICE_ID_LEN>()?;
            if device_id == [0; DEVICE_ID_LEN] {
                return Err(WireError::new(ErrorKind::OutOfRange(Field::Device), at));
            }
            if let Some(prev) = devices.last() {
                if prev.device_id == device_id {
                    return Err(WireError::new(ErrorKind::Duplicate(Field::Device), at));
                }
                if prev.device_id > device_id {
                    return Err(WireError::new(ErrorKind::NotSorted(Field::Device), at));
                }
            }
            let dsk_pub = boxed::<HYBRID_PUBLIC_KEY_LEN>(&mut r)?;
            let dik_pub = boxed::<XWING_PUBLIC_KEY_LEN>(&mut r)?;
            let added_at = r.u64()?;
            devices.push(DeviceEntry { device_id, dsk_pub, dik_pub, added_at });
        }
        let rc_at = r.offset();
        let rc = r.u8()?;
        if rc > MANIFEST_MAX_REVOKED {
            return Err(WireError::new(ErrorKind::OutOfRange(Field::RevokedCount), rc_at));
        }
        if r.remaining() < usize::from(rc) * DEVICE_ID_LEN {
            return Err(WireError::new(ErrorKind::Truncated, input.len()));
        }
        let mut revoked: Vec<[u8; DEVICE_ID_LEN]> = Vec::with_capacity(usize::from(rc));
        for _ in 0..rc {
            let at = r.offset();
            let id = *r.array::<DEVICE_ID_LEN>()?;
            if id == [0; DEVICE_ID_LEN] {
                return Err(WireError::new(ErrorKind::OutOfRange(Field::Revoked), at));
            }
            if let Some(prev) = revoked.last() {
                if *prev == id {
                    return Err(WireError::new(ErrorKind::Duplicate(Field::Revoked), at));
                }
                if *prev > id {
                    return Err(WireError::new(ErrorKind::NotSorted(Field::Revoked), at));
                }
            }
            if devices.iter().any(|d| d.device_id == id) {
                return Err(WireError::new(ErrorKind::Duplicate(Field::Revoked), at));
            }
            revoked.push(id);
        }
        let sig_aik = boxed::<AIK_SIGNATURE_LEN>(&mut r)?;
        r.finish()?;
        Ok(Self { account_id, aik_pub, version, devices, revoked, sig_aik })
    }
}

fn check_ids<'a>(ids: impl Iterator<Item = &'a [u8; DEVICE_ID_LEN]>, field: Field, base: usize, stride: usize) -> Result<()> {
    let mut prev: Option<&[u8; DEVICE_ID_LEN]> = None;
    for (i, id) in ids.enumerate() {
        if let Some(p) = prev {
            if p == id {
                return Err(WireError::new(ErrorKind::Duplicate(field), base + i * stride));
            }
            if p > id {
                return Err(WireError::new(ErrorKind::NotSorted(field), base + i * stride));
            }
        }
        prev = Some(id);
    }
    Ok(())
}

/// Prekey record (spec §6.6; M4c S7 §9.3), 6 860 bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrekeyRecord {
    pub device_id: [u8; DEVICE_ID_LEN],
    pub spk_id: u32,
    /// Unix seconds.
    pub created_at: u64,
    /// XWH public key (X-Wing ‖ HQC-1).
    pub spk_pub: Box<[u8; XWH_PUBLIC_KEY_LEN]>,
    /// DSK hybrid signature over bytes `0..PrekeyRecord::SIGNED_LEN`.
    pub sig_dsk: Box<[u8; HYBRID_SIGNATURE_LEN]>,
}

impl PrekeyRecord {
    /// Length of the prefix covered by `sig_dsk`.
    pub const SIGNED_LEN: usize = PREKEY_RECORD_LEN - HYBRID_SIGNATURE_LEN;

    pub fn encode(&self) -> [u8; PREKEY_RECORD_LEN] {
        let mut out = [0u8; PREKEY_RECORD_LEN];
        let _ = self.encode_into(&mut out);
        out
    }

    fn encode_into(&self, out: &mut [u8]) -> Result<()> {
        let mut w = Writer::new(out);
        w.u8(SUITE_V2)?;
        w.u8(OBJECT_FMT_V1)?;
        w.bytes(&self.device_id)?;
        w.u32(self.spk_id)?;
        w.u64(self.created_at)?;
        w.bytes(&self.spk_pub[..])?;
        w.bytes(&self.sig_dsk[..])?;
        w.finish()
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        header(&mut r)?;
        let device_id = *r.array::<DEVICE_ID_LEN>()?;
        let spk_id = r.u32()?;
        let created_at = r.u64()?;
        let spk_pub = boxed::<XWH_PUBLIC_KEY_LEN>(&mut r)?;
        let sig_dsk = boxed::<HYBRID_SIGNATURE_LEN>(&mut r)?;
        r.finish()?;
        Ok(Self { device_id, spk_id, created_at, spk_pub, sig_dsk })
    }
}
