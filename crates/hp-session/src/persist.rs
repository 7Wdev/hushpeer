//! Persistence of a device's session layer (M1b §11). M1 stores the whole engine as one sealed
//! blob per device (deviation recorded in the M1 report; per-table rows come with `hp-node`).
//! Format version `0x03`. Since M1-review D9 the conversation graph and `seen_envelope` are rows
//! (`message`, `message_parent`, `seen_envelope`), not part of the blob; `0x02` still held them.
//! The blob holds the fields of [`Device`] in declaration order, sessions as
//! [`crate::state`] blobs. The hint index is rebuilt on load.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use hp_crypto::{SecretBytes, XWingSecretKey};
use hp_wire::consts::{CONTENT_CHUNK_DATA_LEN, ENVELOPE_LEN, FRAGMENT_DATA_LEN};
use hp_wire::Reader;

use crate::device::{Device, FragState, HeldChunks, PendingPointer};
use crate::error::SessionError;
use crate::state;

const VER: u8 = 0x03;

fn put_bytes(v: &mut Vec<u8>, b: &[u8]) {
    v.extend_from_slice(&(b.len() as u32).to_be_bytes());
    v.extend_from_slice(b);
}
fn get_bytes(r: &mut Reader<'_>) -> Result<Vec<u8>, SessionError> {
    let n = r.u32()? as usize;
    Ok(r.bytes(n)?.to_vec())
}

impl Device {
    /// Serialises everything but the device keys and the contact list (those come from the store
    /// and the identity layer).
    pub fn save(&self) -> Vec<u8> {
        let mut v = vec![VER];
        v.extend_from_slice(&self.account);
        v.extend_from_slice(&self.device_id);
        let mut psk: Vec<_> = self.psk.iter().collect();
        psk.sort_by_key(|(k, _)| **k);
        v.extend_from_slice(&(psk.len() as u32).to_be_bytes());
        for (k, p) in psk {
            v.extend_from_slice(&k.to_be_bytes());
            v.extend_from_slice(p.expose_secret());
        }
        v.extend_from_slice(&(self.sessions.len() as u32).to_be_bytes());
        for s in &self.sessions {
            put_bytes(&mut v, &state::encode(s));
        }
        let mut setups: Vec<_> = self.setups.iter().collect();
        setups.sort_by_key(|(k, _)| **k);
        v.extend_from_slice(&(setups.len() as u32).to_be_bytes());
        for (k, b) in setups {
            v.extend_from_slice(k);
            put_bytes(&mut v, b);
        }
        v.extend_from_slice(&(self.seen_setup.len() as u32).to_be_bytes());
        for h in &self.seen_setup {
            v.extend_from_slice(h);
        }
        v.extend_from_slice(&(self.held.len() as u32).to_be_bytes());
        for (tag, env, at) in &self.held {
            v.extend_from_slice(&tag.to_be_bytes());
            v.extend_from_slice(env);
            v.extend_from_slice(&at.to_be_bytes());
        }
        v.extend_from_slice(&(self.fragments.len() as u32).to_be_bytes());
        for (id, f) in &self.fragments {
            v.extend_from_slice(id);
            v.push(f.obj);
            v.push(f.count);
            v.extend_from_slice(&f.total_len.to_be_bytes());
            v.extend_from_slice(&f.arrived_ms.to_be_bytes());
            v.extend_from_slice(&f.last_tag.to_be_bytes());
            v.push(f.parts.len() as u8);
            for (i, p) in &f.parts {
                v.push(*i);
                v.extend_from_slice(&p[..]);
            }
        }
        v.extend_from_slice(&(self.chunks.len() as u32).to_be_bytes());
        for (cid, held) in &self.chunks {
            v.extend_from_slice(cid);
            v.extend_from_slice(&held.arrived_ms.to_be_bytes());
            v.extend_from_slice(&(held.parts.len() as u32).to_be_bytes());
            for (i, s) in &held.parts {
                v.extend_from_slice(&i.to_be_bytes());
                v.extend_from_slice(&s[..]);
            }
        }
        v.extend_from_slice(&(self.pointers.len() as u32).to_be_bytes());
        for (cid, p) in &self.pointers {
            v.extend_from_slice(cid);
            v.extend_from_slice(p.ck.expose_secret());
            v.extend_from_slice(&p.content_hash);
            v.extend_from_slice(&p.content_len.to_be_bytes());
            v.extend_from_slice(&p.count.to_be_bytes());
            v.extend_from_slice(&p.sender_account);
            v.extend_from_slice(&p.sender_device);
            v.extend_from_slice(&p.conv);
        }
        v.extend_from_slice(&(self.blocked.len() as u32).to_be_bytes());
        for b in &self.blocked {
            v.extend_from_slice(b);
        }
        v.extend_from_slice(&self.decrypted.to_be_bytes());
        v.extend_from_slice(&self.dropped_blocked.to_be_bytes());
        v
    }

    /// Restores a device saved with [`Device::save`]; keys come from the caller.
    pub fn load(bytes: &[u8], dik: XWingSecretKey, spk_id: u32, spk: XWingSecretKey) -> Result<Device, SessionError> {
        let mut r = Reader::new(bytes);
        if r.u8()? != VER {
            return Err(SessionError::Malformed);
        }
        let account = *r.array::<32>()?;
        let device_id = *r.array::<16>()?;
        let mut d = Device::new(account, device_id, dik, spk_id, spk);
        let n = r.u32()?;
        let mut psk = HashMap::new();
        for _ in 0..n {
            let k = r.u32()?;
            psk.insert(k, SecretBytes::from_array(*r.array::<32>()?));
        }
        d.psk = psk;
        let n = r.u32()?;
        for _ in 0..n {
            let s = state::decode(&get_bytes(&mut r)?)?;
            d.sessions.push(s);
        }
        let n = r.u32()?;
        for _ in 0..n {
            let k = *r.array::<16>()?;
            let b = get_bytes(&mut r)?;
            d.setups.insert(k, b);
        }
        let n = r.u32()?;
        let mut set = BTreeSet::new();
        for _ in 0..n {
            set.insert(*r.array::<16>()?);
        }
        d.seen_setup = set;
        let n = r.u32()?;
        for _ in 0..n {
            let tag = r.u64()?;
            let env = *r.array::<ENVELOPE_LEN>()?;
            let at = r.u64()?;
            d.held.push((tag, env, at));
        }
        let n = r.u32()?;
        for _ in 0..n {
            let id = *r.array::<8>()?;
            let obj = r.u8()?;
            let count = r.u8()?;
            let total_len = r.u16()?;
            let arrived_ms = r.u64()?;
            let last_tag = r.u64()?;
            let np = r.u8()?;
            let mut parts = BTreeMap::new();
            for _ in 0..np {
                let i = r.u8()?;
                parts.insert(i, Box::new(*r.array::<FRAGMENT_DATA_LEN>()?));
            }
            d.fragments.insert(id, FragState { obj, count, total_len, parts, arrived_ms, last_tag });
        }
        let n = r.u32()?;
        for _ in 0..n {
            let cid = *r.array::<16>()?;
            let arrived_ms = r.u64()?;
            let np = r.u32()?;
            let mut parts = BTreeMap::new();
            for _ in 0..np {
                let i = r.u16()?;
                parts.insert(i, Box::new(*r.array::<{ CONTENT_CHUNK_DATA_LEN + 16 }>()?));
            }
            d.chunks.insert(cid, HeldChunks { arrived_ms, parts });
        }
        let n = r.u32()?;
        for _ in 0..n {
            let cid = *r.array::<16>()?;
            let p = PendingPointer {
                ck: SecretBytes::from_array(*r.array::<32>()?),
                content_hash: *r.array::<32>()?,
                content_len: r.u32()?,
                count: r.u16()?,
                sender_account: *r.array::<32>()?,
                sender_device: *r.array::<16>()?,
                conv: *r.array::<32>()?,
            };
            d.pointers.insert(cid, p);
        }
        let n = r.u32()?;
        for _ in 0..n {
            d.blocked.insert(*r.array::<32>()?);
        }
        d.decrypted = r.u64()?;
        d.dropped_blocked = r.u64()?;
        r.finish()?;
        d.rebuild_hints();
        Ok(d)
    }
}

/// Format of the bounded rest of a device once sessions and pending items are rows (M3 decision 7).
const REST_VER: u8 = 0x04;

/// Per-item encodings of the row-stored parts (M3 decision 7). Each is the same bytes the full
/// blob uses for that item.
pub(crate) mod item {
    use super::*;

    pub fn fragment(f: &FragState) -> Vec<u8> {
        let mut v = vec![f.obj, f.count];
        v.extend_from_slice(&f.total_len.to_be_bytes());
        v.extend_from_slice(&f.arrived_ms.to_be_bytes());
        v.extend_from_slice(&f.last_tag.to_be_bytes());
        v.push(f.parts.len() as u8);
        for (i, p) in &f.parts {
            v.push(*i);
            v.extend_from_slice(&p[..]);
        }
        v
    }

    pub fn fragment_from(bytes: &[u8]) -> Result<FragState, SessionError> {
        let mut r = Reader::new(bytes);
        let obj = r.u8()?;
        let count = r.u8()?;
        let total_len = r.u16()?;
        let arrived_ms = r.u64()?;
        let last_tag = r.u64()?;
        let np = r.u8()?;
        let mut parts = BTreeMap::new();
        for _ in 0..np {
            let i = r.u8()?;
            parts.insert(i, Box::new(*r.array::<FRAGMENT_DATA_LEN>()?));
        }
        r.finish()?;
        Ok(FragState { obj, count, total_len, parts, arrived_ms, last_tag })
    }

    pub fn chunks(h: &HeldChunks) -> Vec<u8> {
        let mut v = h.arrived_ms.to_be_bytes().to_vec();
        v.extend_from_slice(&(h.parts.len() as u32).to_be_bytes());
        for (i, s) in &h.parts {
            v.extend_from_slice(&i.to_be_bytes());
            v.extend_from_slice(&s[..]);
        }
        v
    }

    pub fn chunks_from(bytes: &[u8]) -> Result<HeldChunks, SessionError> {
        let mut r = Reader::new(bytes);
        let arrived_ms = r.u64()?;
        let np = r.u32()?;
        let mut parts = BTreeMap::new();
        for _ in 0..np {
            let i = r.u16()?;
            parts.insert(i, Box::new(*r.array::<{ CONTENT_CHUNK_DATA_LEN + 16 }>()?));
        }
        r.finish()?;
        Ok(HeldChunks { arrived_ms, parts })
    }

    /// Secret: holds the content key.
    pub fn pointer(p: &PendingPointer) -> zeroize::Zeroizing<Vec<u8>> {
        let mut v = zeroize::Zeroizing::new(Vec::with_capacity(32 + 32 + 4 + 2 + 32 + 16 + 32));
        v.extend_from_slice(p.ck.expose_secret());
        v.extend_from_slice(&p.content_hash);
        v.extend_from_slice(&p.content_len.to_be_bytes());
        v.extend_from_slice(&p.count.to_be_bytes());
        v.extend_from_slice(&p.sender_account);
        v.extend_from_slice(&p.sender_device);
        v.extend_from_slice(&p.conv);
        v
    }

    pub fn pointer_from(bytes: &[u8]) -> Result<PendingPointer, SessionError> {
        let mut r = Reader::new(bytes);
        let p = PendingPointer {
            ck: SecretBytes::from_array(*r.array::<32>()?),
            content_hash: *r.array::<32>()?,
            content_len: r.u32()?,
            count: r.u16()?,
            sender_account: *r.array::<32>()?,
            sender_device: *r.array::<16>()?,
            conv: *r.array::<32>()?,
        };
        r.finish()?;
        Ok(p)
    }
}

impl Device {
    /// The bounded rest of the device (M3 decision 7): identity, PSKs, own setups, the blocklist and
    /// counters. Sessions, held envelopes, fragments, chunks, pointers and `seen_setup` are rows.
    pub fn save_rest(&self) -> Vec<u8> {
        let mut v = vec![REST_VER];
        v.extend_from_slice(&self.account);
        v.extend_from_slice(&self.device_id);
        let mut psk: Vec<_> = self.psk.iter().collect();
        psk.sort_by_key(|(k, _)| **k);
        v.extend_from_slice(&(psk.len() as u32).to_be_bytes());
        for (k, p) in psk {
            v.extend_from_slice(&k.to_be_bytes());
            v.extend_from_slice(p.expose_secret());
        }
        let mut setups: Vec<_> = self.setups.iter().collect();
        setups.sort_by_key(|(k, _)| **k);
        v.extend_from_slice(&(setups.len() as u32).to_be_bytes());
        for (k, b) in setups {
            v.extend_from_slice(k);
            put_bytes(&mut v, b);
        }
        v.extend_from_slice(&(self.blocked.len() as u32).to_be_bytes());
        for b in &self.blocked {
            v.extend_from_slice(b);
        }
        v.extend_from_slice(&self.decrypted.to_be_bytes());
        v.extend_from_slice(&self.dropped_blocked.to_be_bytes());
        v
    }

    /// Restores the rest saved by [`Device::save_rest`]; the rows are added by the store loader.
    pub fn load_rest(bytes: &[u8], dik: XWingSecretKey, spk_id: u32, spk: XWingSecretKey) -> Result<Device, SessionError> {
        let mut r = Reader::new(bytes);
        if r.u8()? != REST_VER {
            return Err(SessionError::Malformed);
        }
        let account = *r.array::<32>()?;
        let device_id = *r.array::<16>()?;
        let mut d = Device::new(account, device_id, dik, spk_id, spk);
        let n = r.u32()?;
        for _ in 0..n {
            let k = r.u32()?;
            d.psk.insert(k, SecretBytes::from_array(*r.array::<32>()?));
        }
        let n = r.u32()?;
        for _ in 0..n {
            let k = *r.array::<16>()?;
            let b = get_bytes(&mut r)?;
            d.setups.insert(k, b);
        }
        let n = r.u32()?;
        for _ in 0..n {
            d.blocked.insert(*r.array::<32>()?);
        }
        d.decrypted = r.u64()?;
        d.dropped_blocked = r.u64()?;
        r.finish()?;
        Ok(d)
    }
}
