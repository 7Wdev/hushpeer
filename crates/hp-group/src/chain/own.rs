//! This device's own chain in one group.

use std::collections::{BTreeMap, BTreeSet};

use hp_crypto::group as crypto;
use hp_crypto::sig::Ed25519SigningKey;
use hp_wire::consts::{AEAD_TAG_LEN, GROUP_PLAIN_LEN, SENDER_KEY_ROTATION, SENDER_KEY_ROTATION_MSGS};
use hp_wire::group::{group_message_ad, Arc, GroupEnvelope, GroupPart, GroupPlain, PartRoom, SenderKey};
use hp_wire::{Reader, SecretKey32};
use rand_core::CryptoRng;
use zeroize::Zeroizing;

use super::{copy, get_count, get_device, get_key, ms, put_count, put_device, Key, CHAINS_MAX, CHAIN_GONE, SAVED, Unreadable};
use crate::pass::MemberDevice;

/// After a `Leave` alone a new chain is made this often at most (§5.2). Else somebody who joins and
/// leaves in turn has every writer send a key to all, again and again.
const LEAVE_AGAIN_MS: u64 = 3_600_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChainError {
    /// The content doesn't fit into an envelope's parts: it goes as an object (layouts §2.3).
    TooLong,
    /// No numbers are left for messages or for chains. Nobody gets here by writing.
    NoNumbers,
}

/// Why somebody who has the chain shouldn't.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stale {
    Left,
    /// Removed, revoked, or an `Add` that turned out void.
    Out,
}

/// The chain at one of its places, for those who are to have it from there on.
struct Mark {
    key: Key,
    next_seq: u64,
    whom: BTreeSet<MemberDevice>,
}

pub(super) struct Chain {
    generation: u32,
    /// The number of the next envelope, which `key` is for.
    pub(super) n: u32,
    key: Key,
    hint_key: Key,
    /// The seed of the signing key. `None` once the chain is over: it's kept for its marks alone.
    sign_seed: Option<Key>,
    sign_pub: [u8; 32],
    made_ms: u64,
    /// By number. A mark goes when all of its devices have had the key or are out.
    marks: BTreeMap<u32, Mark>,
}

/// This device's chain, and its counter of messages, which goes on over all chains (§6.5).
pub struct Own {
    group_id: [u8; 32],
    me: MemberDevice,
    pub(super) members: BTreeSet<MemberDevice>,
    next_seq: u64,
    /// Of the last chain made.
    pub(super) generation: u32,
    pub(super) chain: Option<Chain>,
    /// Who has the present chain.
    has: BTreeSet<MemberDevice>,
    stale: Option<Stale>,
    /// When a chain was made last because of a `Leave` alone.
    leave_ms: Option<u64>,
    /// Chains that are over while somebody hasn't asked for them yet, oldest first.
    pub(super) over: Vec<Chain>,
}

/// One message, sealed.
#[derive(Debug)]
pub struct Written {
    pub seq: u64,
    /// One for each part, in order, with an empty arc.
    pub envelopes: Vec<GroupEnvelope>,
}

impl Own {
    /// `next_seq` is 1 in a new group. After a move to a new device it's what the old one had.
    pub fn new(group_id: [u8; 32], me: MemberDevice, next_seq: u64) -> Self {
        Self { group_id, me, members: BTreeSet::new(), next_seq: next_seq.max(1), generation: 0, chain: None, has: BTreeSet::new(), stale: None, leave_ms: None, over: Vec::new() }
    }

    pub fn next_seq(&self) -> u64 {
        self.next_seq
    }

    /// All devices of all members by the state of the log, whenever that changes. `left`: whoever of
    /// those that are gone went by a `Leave` of their own, and by nothing else.
    ///
    /// *Whoever is out and in again between two calls is lost here,* so call it for each state.
    pub fn members(&mut self, now: &BTreeSet<MemberDevice>, left: &BTreeSet<MemberDevice>) {
        let gone: Vec<MemberDevice> = self.members.difference(now).copied().collect();
        for d in &gone {
            if self.has.contains(d) && self.stale != Some(Stale::Out) {
                self.stale = Some(if left.contains(d) { Stale::Left } else { Stale::Out });
            }
            for c in self.over.iter_mut().chain(&mut self.chain) {
                c.unmark(d);
            }
        }
        // a newcomer reads from here on, whenever it asks
        let new: Vec<MemberDevice> = now.difference(&self.members).filter(|d| **d != self.me).copied().collect();
        let next_seq = self.next_seq;
        if let Some(c) = &mut self.chain {
            c.mark(&new, next_seq);
        }
        // Whoever left and is back within the hour has the old chain still, so `has` keeps them: if
        // they are removed then, a new one has to come at once.
        self.members.clone_from(now);
        self.members.remove(&self.me);
        self.drop_over(None);
    }

    /// Whether the next message of `parts` parts makes a new chain.
    pub fn due(&self, parts: u32, now_ms: u64) -> bool {
        let Some(c) = &self.chain else { return true };
        let stale = match self.stale {
            Some(Stale::Out) => true,
            Some(Stale::Left) => self.leave_ms.is_none_or(|t| now_ms >= t.saturating_add(LEAVE_AGAIN_MS)),
            None => false,
        };
        // a clock that went back can't keep a chain for ever, nor can a jump ahead do harm
        let old = now_ms.abs_diff(c.made_ms) >= ms(SENDER_KEY_ROTATION);
        stale || old || c.n.saturating_add(parts) > SENDER_KEY_ROTATION_MSGS
    }

    /// Makes the chain anew if that's due. *Before a message,* and then [`Self::owed`] get their keys
    /// first, so that nobody holds an envelope that they can't open.
    pub fn ready(&mut self, parts: u32, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<bool, ChainError> {
        self.drop_over(Some(now_ms));
        if !self.due(parts, now_ms) {
            return Ok(false);
        }
        self.generation = self.generation.checked_add(1).ok_or(ChainError::NoNumbers)?;
        if self.stale == Some(Stale::Left) {
            self.leave_ms = Some(now_ms);
        }
        let seed = Key::random(rng);
        let sign_pub = *Ed25519SigningKey::from_seed(&seed).public_key().as_bytes();
        let mut c = Chain { generation: self.generation, n: 0, key: Key::random(rng), hint_key: Key::random(rng), sign_seed: Some(seed), sign_pub, made_ms: now_ms, marks: BTreeMap::new() };
        // All of them from the first message on. Whoever has no session with us yet asks later.
        c.mark(&self.members.iter().copied().collect::<Vec<_>>(), self.next_seq);
        if let Some(mut old) = self.chain.replace(c) {
            old.sign_seed = None;
            // whoever was to have it from its end on has missed nothing of it
            old.marks.retain(|n, _| *n < old.n);
            self.over.push(old);
        }
        self.has.clear();
        self.stale = None;
        self.drop_over(Some(now_ms));
        Ok(true)
    }

    /// Once an hour or so, for a group that nobody writes in here.
    pub fn tidy(&mut self, now_ms: u64) {
        self.drop_over(Some(now_ms));
    }

    /// Who hasn't the present chain, or one before it that they should have.
    pub fn owed(&self) -> BTreeSet<MemberDevice> {
        self.over.iter().chain(&self.chain).flat_map(|c| c.marks.values()).flat_map(|m| m.whom.iter().copied()).collect()
    }

    /// The keys for one device, in a session with it: of each chain that it is to have, from its
    /// place on. A device that has had them and asks once more gets the present chain as it stands.
    /// Nothing for somebody who is no member.
    ///
    /// *From here on the device counts as having the chain,* so store that before the key leaves.
    pub fn give(&mut self, to: &MemberDevice) -> Vec<SenderKey> {
        if !self.members.contains(to) {
            return Vec::new();
        }
        let mut out: Vec<SenderKey> = self.over.iter().filter_map(|c| c.marked(to)).collect();
        for c in &mut self.over {
            c.unmark(to);
        }
        if let Some(c) = &mut self.chain {
            // none after the last number: then a new chain comes before the next message
            out.extend(c.marked(to).or_else(|| (c.n < SENDER_KEY_ROTATION_MSGS).then(|| c.key_at(c.n, &c.key, self.next_seq))));
            c.unmark(to);
            self.has.insert(*to);
        }
        self.drop_over(None);
        out
    }

    /// The number for a message, also for one that goes in sessions (`0x06`): there is one counter.
    pub fn take_seq(&mut self) -> Result<u64, ChainError> {
        let seq = self.next_seq;
        self.next_seq = seq.checked_add(1).ok_or(ChainError::NoNumbers)?;
        Ok(seq)
    }

    /// A message: one content object, in as many parts as it takes.
    pub fn write(&mut self, content: &[u8], state_tag: [u8; 8], secret_id: [u8; 4], now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Written, ChainError> {
        // cut first: what can't be sent takes no number
        let mut parts = GroupPart::cut(content, self.next_seq, state_tag, secret_id, PartRoom::BIG).map_err(|_| ChainError::TooLong)?;
        self.ready(u32::try_from(parts.len()).unwrap_or(u32::MAX), now_ms, rng)?;
        let seq = self.take_seq()?;
        for p in &mut parts {
            p.seq = seq;
        }
        Ok(Written { seq, envelopes: self.seal(&parts)? })
    }

    /// A control object to all (`OpNotice`): `seq` 0, one part.
    pub fn control(&mut self, content: &[u8], state_tag: [u8; 8], secret_id: [u8; 4], now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Written, ChainError> {
        let parts = GroupPart::cut(content, 0, state_tag, secret_id, PartRoom::BIG).map_err(|_| ChainError::TooLong)?;
        self.ready(1, now_ms, rng)?;
        Ok(Written { seq: 0, envelopes: self.seal(&parts)? })
    }

    fn seal(&mut self, parts: &[GroupPart]) -> Result<Vec<GroupEnvelope>, ChainError> {
        let Some(c) = &mut self.chain else { return Err(ChainError::NoNumbers) };
        let Some(seed) = &c.sign_seed else { return Err(ChainError::NoNumbers) };
        let sign = Ed25519SigningKey::from_seed(seed);
        let mut out = Vec::with_capacity(parts.len());
        for p in parts {
            if c.n >= SENDER_KEY_ROTATION_MSGS {
                return Err(ChainError::NoNumbers);
            }
            let hint = crypto::hint(&c.hint_key, c.n);
            let ad = group_message_ad(&hint, &self.group_id, &self.me.account, &self.me.device, c.generation, c.n);
            let rest = GroupPlain::rest(p).map_err(|_| ChainError::TooLong)?;
            let sig = crypto::sign_message(&sign, &ad, &rest);
            let mut plain = Zeroizing::new(Vec::with_capacity(GROUP_PLAIN_LEN));
            plain.extend_from_slice(sig.as_bytes());
            plain.extend_from_slice(&rest);
            let (mk, nonce) = crypto::message_key(&c.key);
            let mut sealed = Box::new([0u8; GROUP_PLAIN_LEN + AEAD_TAG_LEN]);
            crypto::seal_message(&mk, &nonce, &ad, &plain, &mut sealed[..]).map_err(|_| ChainError::TooLong)?;
            c.key = crypto::next_chain_key(&c.key);
            c.n = c.n.saturating_add(1);
            out.push(GroupEnvelope { arc: Arc::default(), hint, sealed });
        }
        Ok(out)
    }

    /// Chains that are over go once nobody waits for them, or nobody has their envelopes any more.
    /// The present one gives up its marks then as well: it's too old to be written with again.
    fn drop_over(&mut self, now_ms: Option<u64>) {
        let gone = |c: &Chain| now_ms.is_some_and(|now| now.abs_diff(c.made_ms) >= ms(CHAIN_GONE));
        self.over.retain(|c| !c.marks.is_empty() && !gone(c));
        let more = (self.over.len() + 1).saturating_sub(CHAINS_MAX);
        self.over.drain(..more);
        if let Some(c) = self.chain.as_mut().filter(|c| gone(c)) {
            c.marks.clear();
        }
    }

    // --- as it is stored ------------------------------------------------------------------------

    /// The whole state. It holds keys: it goes into the sealed columns of `grp_chain` (layouts §6).
    pub fn save(&self) -> Zeroizing<Vec<u8>> {
        let mut v = Zeroizing::new(Vec::with_capacity(512 + 48 * (self.members.len() + self.has.len())));
        v.push(SAVED);
        v.extend_from_slice(&self.group_id);
        put_device(&mut v, &self.me);
        v.extend_from_slice(&self.next_seq.to_be_bytes());
        v.extend_from_slice(&self.generation.to_be_bytes());
        v.push(match self.stale {
            None => 0,
            Some(Stale::Left) => 1,
            Some(Stale::Out) => 2,
        });
        v.push(u8::from(self.leave_ms.is_some()));
        v.extend_from_slice(&self.leave_ms.unwrap_or(0).to_be_bytes());
        for set in [&self.members, &self.has] {
            put_count(&mut v, set.len());
            set.iter().for_each(|d| put_device(&mut v, d));
        }
        v.push(u8::from(self.chain.is_some()));
        put_count(&mut v, self.over.len());
        self.chain.iter().chain(&self.over).for_each(|c| c.save(&mut v));
        v
    }

    pub fn load(saved: &[u8]) -> Result<Self, Unreadable> {
        let mut r = Reader::new(saved);
        if r.u8()? != SAVED {
            return Err(Unreadable);
        }
        let group_id = *r.array()?;
        let me = get_device(&mut r)?;
        let (next_seq, generation) = (r.u64()?, r.u32()?);
        let stale = match r.u8()? {
            0 => None,
            1 => Some(Stale::Left),
            2 => Some(Stale::Out),
            _ => return Err(Unreadable),
        };
        let leave = r.u8()? != 0;
        let leave_ms = leave.then_some(r.u64()?);
        let members = get_devices(&mut r)?;
        let has = get_devices(&mut r)?;
        let chain = if r.u8()? != 0 { 1 } else { 0 };
        let over = get_count(&mut r, 125)?;
        let mut all = Vec::with_capacity(over);
        for _ in 0..chain + over {
            all.push(Chain::load(&mut r)?);
        }
        r.finish()?;
        let over = all.split_off(chain);
        Ok(Self { group_id, me, members, next_seq, generation, chain: all.pop(), has, stale, leave_ms, over })
    }
}

fn get_devices(r: &mut Reader<'_>) -> Result<BTreeSet<MemberDevice>, Unreadable> {
    let n = get_count(r, 48)?;
    (0..n).map(|_| get_device(r)).collect()
}

impl Chain {
    /// These get the chain from its present place on.
    fn mark(&mut self, whom: &[MemberDevice], next_seq: u64) {
        if whom.is_empty() || self.n >= SENDER_KEY_ROTATION_MSGS {
            return;
        }
        let key = copy(&self.key);
        self.marks.entry(self.n).or_insert_with(|| Mark { key, next_seq, whom: BTreeSet::new() }).whom.extend(whom);
    }

    fn unmark(&mut self, d: &MemberDevice) {
        self.marks.retain(|_, m| {
            m.whom.remove(d);
            !m.whom.is_empty()
        });
    }

    fn marked(&self, d: &MemberDevice) -> Option<SenderKey> {
        let (n, m) = self.marks.iter().find(|(_, m)| m.whom.contains(d))?;
        Some(self.key_at(*n, &m.key, m.next_seq))
    }

    fn key_at(&self, n: u32, key: &Key, next_seq: u64) -> SenderKey {
        let wire = |k: &Key| SecretKey32::from_bytes(*k.expose_secret());
        SenderKey { generation: self.generation, n, chain_key: wire(key), hint_key: wire(&self.hint_key), sign_pub: self.sign_pub, next_seq }
    }

    fn save(&self, v: &mut Vec<u8>) {
        v.extend_from_slice(&self.generation.to_be_bytes());
        v.extend_from_slice(&self.n.to_be_bytes());
        v.extend_from_slice(&self.made_ms.to_be_bytes());
        v.extend_from_slice(self.key.expose_secret());
        v.extend_from_slice(self.hint_key.expose_secret());
        v.push(u8::from(self.sign_seed.is_some()));
        // the seed of a chain that is under way, the public key of one that is over
        v.extend_from_slice(self.sign_seed.as_ref().map_or(&self.sign_pub, |k| k.expose_secret()));
        put_count(v, self.marks.len());
        for (n, m) in &self.marks {
            v.extend_from_slice(&n.to_be_bytes());
            v.extend_from_slice(m.key.expose_secret());
            v.extend_from_slice(&m.next_seq.to_be_bytes());
            put_count(v, m.whom.len());
            m.whom.iter().for_each(|d| put_device(v, d));
        }
    }

    fn load(r: &mut Reader<'_>) -> Result<Self, Unreadable> {
        let (generation, n, made_ms) = (r.u32()?, r.u32()?, r.u64()?);
        let (key, hint_key) = (get_key(r)?, get_key(r)?);
        let (sign_seed, sign_pub) = if r.u8()? != 0 {
            let seed = get_key(r)?;
            let public = *Ed25519SigningKey::from_seed(&seed).public_key().as_bytes();
            (Some(seed), public)
        } else {
            (None, *r.array()?)
        };
        let mut marks = BTreeMap::new();
        for _ in 0..get_count(r, 48)? {
            let n = r.u32()?;
            let (key, next_seq) = (get_key(r)?, r.u64()?);
            marks.insert(n, Mark { key, next_seq, whom: get_devices(r)? });
        }
        Ok(Self { generation, n, key, hint_key, sign_seed, sign_pub, made_ms, marks })
    }
}
