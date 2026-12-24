//! Persistence of a device's session layer (M1b §11). M1 stores the whole engine as one sealed
//! blob per device (deviation recorded in the M1 report; per-table rows come with `hp-node`).
//! Format version `0x06` (`0x05` before an object kept when its first fragment came, M1b §6.4; `0x03` before chunks had their count, §6.6). Since M1-review D9 the conversation graph and `seen_envelope` are rows
//! (`message`, `message_parent`, `seen_envelope`), not part of the blob; `0x02` still held them.
//! The blob holds the fields of [`Device`] in declaration order, sessions as
//! [`crate::state`] blobs. The hint index is rebuilt on load.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_wire::consts::{CONTENT_CHUNK_DATA_LEN, ENVELOPE_LEN, FRAGMENT_DATA_LEN};
use hp_wire::session::{ContentChunk, Envelope};
use hp_wire::Reader;

use crate::device::{envelope_hash, Device, FragState, HeldChunk, HeldChunks, PendingPointer};
use crate::error::SessionError;
use crate::state;

const VER: u8 = 0x06;
/// As M1 wrote it: chunks without their count, one for each index, and pointers without a time.
const VER_M1: u8 = 0x03;

fn put_bytes(v: &mut Vec<u8>, b: &[u8]) {
    v.extend_from_slice(&(b.len() as u32).to_be_bytes());
    v.extend_from_slice(b);
}
fn get_bytes(r: &mut Reader<'_>) -> Result<Vec<u8>, SessionError> {
    let n = r.u32()? as usize;
    Ok(r.bytes(n)?.to_vec())
}

/// A held chunk as the envelope that it came in.
pub(crate) fn chunk_envelope(c: &ContentChunk) -> [u8; ENVELOPE_LEN] {
    let mut e = [0u8; ENVELOPE_LEN];
    e[..22].copy_from_slice(&c.aad());
    e[22..].copy_from_slice(&c.sealed[..]);
    e
}

impl Device {
    /// Puts a stored chunk back; its content id, or `None` if it isn't a chunk.
    pub(crate) fn put_chunk(&mut self, env: &[u8; ENVELOPE_LEN], arrived_ms: u64) -> Option<[u8; 16]> {
        let Ok(Envelope::Chunk(c)) = Envelope::decode(env) else { return None };
        let cid = c.content_id;
        let h = self.chunks.entry(cid).or_insert_with(|| HeldChunks { arrived_ms, parts: BTreeMap::new() });
        h.parts.entry(c.index).or_default().push(HeldChunk { hash: envelope_hash(env), chunk: c });
        Some(cid)
    }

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
            v.extend_from_slice(&f.first_ms.to_be_bytes());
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
            v.extend_from_slice(&(held.parts.values().map(Vec::len).sum::<usize>() as u32).to_be_bytes());
            for c in held.parts.values().flatten() {
                v.extend_from_slice(&chunk_envelope(&c.chunk));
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
            v.extend_from_slice(&p.fresh_ms.to_be_bytes());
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
    pub fn load(bytes: &[u8], dik: XWingSecretKey, spk_id: u32, spk: XwhSecretKey) -> Result<Device, SessionError> {
        let mut r = Reader::new(bytes);
        let ver = r.u8()?;
        if ver != VER && ver != VER_M1 {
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
            let first_ms = if ver == VER_M1 { arrived_ms } else { r.u64()? };
            let last_tag = r.u64()?;
            let np = r.u8()?;
            let mut parts = BTreeMap::new();
            for _ in 0..np {
                let i = r.u8()?;
                parts.insert(i, Box::new(*r.array::<FRAGMENT_DATA_LEN>()?));
            }
            d.fragments.insert(id, FragState { obj, count, total_len, parts, arrived_ms, last_tag, first_ms, from: Default::default(), by: BTreeMap::new() });
        }
        let n = r.u32()?;
        for _ in 0..n {
            let cid = *r.array::<16>()?;
            let arrived_ms = r.u64()?;
            let np = r.u32()?;
            if ver == VER_M1 {
                // without their count nobody can say what they are chunks of
                r.bytes((2 + CONTENT_CHUNK_DATA_LEN + 16).checked_mul(np as usize).ok_or(SessionError::Malformed)?)?;
                continue;
            }
            for _ in 0..np {
                d.put_chunk(r.array::<ENVELOPE_LEN>()?, arrived_ms).filter(|c| *c == cid).ok_or(SessionError::Malformed)?;
            }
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
                fresh_ms: if ver == VER_M1 { 0 } else { r.u64()? },
                // the M1 blob does not carry it: such a pointer counts as not from the peer
                from_peer: false,
                forwarded: false,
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
/// blob uses for that item. Their only user is the store layer (`store.rs`), so they are built
/// with it (hp-sim builds this crate without it).
#[cfg(feature = "store")]
pub(crate) mod item {
    use super::*;
    use crate::device::{HeldContent, HeldSetup};

    pub fn fragment(f: &FragState) -> Vec<u8> {
        let mut v = vec![f.obj, f.count];
        v.extend_from_slice(&f.total_len.to_be_bytes());
        v.extend_from_slice(&f.arrived_ms.to_be_bytes());
        v.extend_from_slice(&f.first_ms.to_be_bytes());
        v.extend_from_slice(&f.last_tag.to_be_bytes());
        v.push(f.parts.len() as u8);
        for (i, p) in &f.parts {
            v.push(*i);
            v.extend_from_slice(&p[..]);
        }
        v
    }

    /// Secret: holds the content key. Ends with a byte: 1 from the peer (step 6a, A1), 2 a
    /// forward (M5a §4.5), else 0; a row written before step 6a has no such byte and reads as not
    /// from the peer.
    pub fn pointer(p: &PendingPointer) -> zeroize::Zeroizing<Vec<u8>> {
        let mut v = zeroize::Zeroizing::new(Vec::with_capacity(POINTER_LEN_V1 + 1));
        v.extend_from_slice(p.ck.expose_secret());
        v.extend_from_slice(&p.content_hash);
        v.extend_from_slice(&p.content_len.to_be_bytes());
        v.extend_from_slice(&p.count.to_be_bytes());
        v.extend_from_slice(&p.sender_account);
        v.extend_from_slice(&p.sender_device);
        v.extend_from_slice(&p.conv);
        // 0 not from the peer, 1 from the peer, 2 forwarded (M5a §4.5; never from the peer)
        v.push(if p.forwarded { 2 } else { u8::from(p.from_peer) });
        v
    }

    /// The length of a pointer row written before step 6a, without `from_peer`.
    const POINTER_LEN_V1: usize = 32 + 32 + 4 + 2 + 32 + 16 + 32;

    pub fn pointer_from(bytes: &[u8]) -> Result<PendingPointer, SessionError> {
        let mut r = Reader::new(bytes);
        let mut p = PendingPointer {
            ck: SecretBytes::from_array(*r.array::<32>()?),
            content_hash: *r.array::<32>()?,
            content_len: r.u32()?,
            count: r.u16()?,
            sender_account: *r.array::<32>()?,
            sender_device: *r.array::<16>()?,
            conv: *r.array::<32>()?,
            // a column of its own (`arrived_ms`)
            fresh_ms: 0,
            from_peer: false,
            forwarded: false,
        };
        if bytes.len() > POINTER_LEN_V1 {
            match r.u8()? {
                0 => {}
                1 => p.from_peer = true,
                2 => p.forwarded = true,
                _ => return Err(SessionError::Malformed),
            }
        }
        r.finish()?;
        Ok(p)
    }

    /// The format of a `held_content` row (M1a §6.9).
    const HELD_CONTENT_VER: u8 = 0x01;

    /// A content kept of an unproven session (sealed in its row, whose key names the session and
    /// the place): `u8(1) ‖ sender_device ‖ u8(flags) ‖ content`; flags: bit 0 `direct`, bit 1
    /// `from_peer`.
    pub fn held_content(h: &HeldContent) -> zeroize::Zeroizing<Vec<u8>> {
        let mut v = zeroize::Zeroizing::new(Vec::with_capacity(18 + h.content.len()));
        v.push(HELD_CONTENT_VER);
        v.extend_from_slice(&h.sender_device);
        v.push(u8::from(h.direct) | u8::from(h.from_peer) << 1);
        v.extend_from_slice(&h.content);
        v
    }

    pub fn held_content_from(session: [u8; 16], n: u64, arrived_ms: u64, bytes: &[u8]) -> Result<HeldContent, SessionError> {
        let mut r = Reader::new(bytes);
        if r.u8()? != HELD_CONTENT_VER {
            return Err(SessionError::Malformed);
        }
        let sender_device = *r.array::<16>()?;
        let flags = r.u8()?;
        if flags > 3 {
            return Err(SessionError::Malformed);
        }
        let content = zeroize::Zeroizing::new(bytes.get(18..).unwrap_or_default().to_vec());
        Ok(HeldContent { session, n, sender_device, direct: flags & 1 != 0, from_peer: flags & 2 != 0, arrived_ms, content })
    }

    /// The format of a `held_setup` row (M5a §2.5, §7.7).
    const HELD_SETUP_VER: u8 = 0x01;

    /// A held setup (sealed in its row): `u8(1) ‖ account ‖ device ‖ object_id ‖ u8(count) ‖
    /// u64(tag) ‖ u64(arrived_ms) ‖ u8(has_via) ‖ [via] ‖ u16(len) ‖ setup`.
    pub fn held_setup(h: &HeldSetup) -> Vec<u8> {
        let mut v = vec![HELD_SETUP_VER];
        v.extend_from_slice(&h.account);
        v.extend_from_slice(&h.device);
        v.extend_from_slice(&h.frags.0);
        v.push(h.frags.1);
        v.extend_from_slice(&h.tag.to_be_bytes());
        v.extend_from_slice(&h.arrived_ms.to_be_bytes());
        match &h.via {
            Some(a) => {
                v.push(1);
                v.extend_from_slice(a);
            }
            None => v.push(0),
        }
        v.extend_from_slice(&(h.setup.len() as u16).to_be_bytes());
        v.extend_from_slice(&h.setup);
        v
    }

    /// Reads a held setup; its id is the setup's own (`setup::setup_id`), so a row can name no
    /// other.
    pub fn held_setup_from(bytes: &[u8]) -> Result<HeldSetup, SessionError> {
        let mut r = Reader::new(bytes);
        if r.u8()? != HELD_SETUP_VER {
            return Err(SessionError::Malformed);
        }
        let account = *r.array::<32>()?;
        let device = *r.array::<16>()?;
        let frags = (*r.array::<8>()?, r.u8()?);
        let tag = r.u64()?;
        let arrived_ms = r.u64()?;
        let via = match r.u8()? {
            0 => None,
            1 => Some(*r.array::<32>()?),
            _ => return Err(SessionError::Malformed),
        };
        let len = usize::from(r.u16()?);
        let setup = r.bytes(len)?.to_vec();
        r.finish()?;
        Ok(HeldSetup { account, device, setup_id: crate::setup::setup_id(&setup), setup, frags, tag, arrived_ms, via })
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
    pub fn load_rest(bytes: &[u8], dik: XWingSecretKey, spk_id: u32, spk: XwhSecretKey) -> Result<Device, SessionError> {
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

#[cfg(all(test, feature = "store"))]
mod tests {
    use super::item::{held_content, held_content_from, held_setup, held_setup_from, pointer, pointer_from};
    use crate::device::{HeldContent, HeldSetup, PendingPointer};
    use hp_crypto::SecretBytes;

    fn p(from_peer: bool) -> PendingPointer {
        PendingPointer { ck: SecretBytes::from_array([1; 32]), content_hash: [2; 32], content_len: 318, count: 1, sender_account: [3; 32], sender_device: [4; 16], conv: [5; 32], fresh_ms: 0, from_peer, forwarded: false }
    }

    /// Step 6a (A1): a pending pointer row keeps whether the pointer came from the session's own
    /// peer device; a row written before has no such byte and reads as not from the peer.
    #[test]
    fn a_pointer_row_keeps_from_peer() {
        for f in [true, false] {
            let enc = pointer(&p(f));
            let back = pointer_from(&enc).unwrap();
            assert_eq!((back.from_peer, back.sender_device, back.content_len), (f, [4; 16], 318));
        }
        let enc = pointer(&p(true));
        assert!(!pointer_from(&enc[..enc.len() - 1]).unwrap().from_peer, "a row from before step 6a");
        // M5a §4.5: a forwarded pointer keeps that it was forwarded, and is never from the peer
        let fwd = PendingPointer { forwarded: true, ..p(false) };
        let back = pointer_from(&pointer(&fwd)).unwrap();
        assert!(back.forwarded && !back.from_peer);
        let mut bad = enc.to_vec();
        *bad.last_mut().unwrap() = 3;
        assert!(pointer_from(&bad).is_err());
        bad.push(1);
        assert!(pointer_from(&bad).is_err(), "trailing bytes");
    }

    /// M1a §6.9: a kept content's row reads back as written; an unknown format, unknown flags and a
    /// short row are refused.
    #[test]
    fn a_held_content_row_round_trips() {
        for (direct, from_peer) in [(false, false), (true, false), (false, true), (true, true)] {
            let h = HeldContent { session: [1; 16], n: 7, sender_device: [2; 16], direct, from_peer, arrived_ms: 9, content: zeroize::Zeroizing::new(vec![5; 40]) };
            let enc = held_content(&h);
            let b = held_content_from([1; 16], 7, 9, &enc).unwrap();
            assert_eq!((b.sender_device, b.direct, b.from_peer, &b.content[..]), ([2; 16], direct, from_peer, &[5u8; 40][..]));
            for (at, v) in [(0, 2), (17, 4)] {
                let mut bad = enc.to_vec();
                bad[at] = v;
                assert!(held_content_from([1; 16], 7, 9, &bad).is_err());
            }
            assert!(held_content_from([1; 16], 7, 9, &enc[..17]).is_err());
        }
    }

    /// M5a §2.5: a held setup's row reads back as written, its id the setup's own; an unknown
    /// format, a bad flag, a short setup and trailing bytes are refused.
    #[test]
    fn a_held_setup_row_round_trips() {
        for via in [None, Some([9u8; 32])] {
            let setup = vec![7u8; 1300];
            let h = HeldSetup { account: [1; 32], device: [2; 16], setup_id: crate::setup::setup_id(&setup), setup, frags: ([3; 8], 6), tag: 44, arrived_ms: 55, via };
            let enc = held_setup(&h);
            let b = held_setup_from(&enc).unwrap();
            assert_eq!((b.account, b.device, b.setup_id, b.frags, b.tag, b.arrived_ms, b.via), (h.account, h.device, h.setup_id, h.frags, 44, 55, via));
            assert_eq!(b.setup, h.setup);
            let mut bad = enc.clone();
            bad[0] = 2;
            assert!(held_setup_from(&bad).is_err(), "unknown format");
            let mut bad = enc.clone();
            bad[1 + 32 + 16 + 8 + 1 + 8 + 8] = 2;
            assert!(held_setup_from(&bad).is_err(), "bad via flag");
            assert!(held_setup_from(&enc[..enc.len() - 1]).is_err(), "short");
            let mut bad = enc.clone();
            bad.push(0);
            assert!(held_setup_from(&bad).is_err(), "trailing bytes");
        }
    }
}
