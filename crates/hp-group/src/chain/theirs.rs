//! The chains of all other devices that write in one group.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use hp_crypto::group as crypto;
use hp_crypto::sig::{Ed25519PublicKey, Ed25519Signature};
use hp_wire::consts::{GROUP_KEEP, GROUP_PLAIN_LEN, GROUP_SKIP_MAX, SENDER_KEY_ROTATION_MSGS};
use hp_wire::group::{group_message_ad, GroupEnvelope, GroupPart, GroupPlain, SenderKey};
use hp_wire::{Reader, SecretKey32};
use zeroize::Zeroizing;

use super::{copy, get_count, get_key, ms, onward, put_count, Key, CHAINS_MAX, CHAIN_GONE, SAVED, Unreadable};
use crate::pass::MemberDevice;

/// So many hints ahead of each chain are kept ready. One further ahead is found by a search.
const AHEAD: u32 = 64;
/// A search costs up to 1 000 hashes for each chain, and rubbish starts one. So of those that find
/// nothing there are this many in `SEARCH_MS`.
const SEARCHES: usize = 10;
const SEARCH_MS: u64 = 600_000;

type Hint = [u8; 8];

/// The key of a number that was passed over. The chain's own key is further on already.
pub(super) struct Skipped {
    key: Key,
    nonce: [u8; 24],
    since_ms: u64,
}

pub(super) struct Chain {
    from: MemberDevice,
    generation: u32,
    /// The number that we were told it from.
    first: u32,
    /// The number that `key` is for; `SENDER_KEY_ROTATION_MSGS` after the last one.
    pub(super) n: u32,
    key: Key,
    hint_key: Key,
    sign_pub: [u8; 32],
    next_seq: u64,
    told_ms: u64,
    pub(super) skipped: BTreeMap<u32, Skipped>,
}

/// What a `SenderKey` was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Learned {
    /// A new chain, or a known one from an earlier place on. *Now try what didn't open before*
    /// ([`Theirs::fits`]), and store the writer's row.
    New,
    Known,
    /// It contradicts what this device told before. Nothing changed.
    Refused,
}

/// What an envelope was.
#[derive(Debug, PartialEq, Eq)]
pub enum Opens {
    /// Store the writer's row together with the content.
    Opened { writer: MemberDevice, part: GroupPart },
    /// Its signature holds, and what is in it can't be read: the writer's app is broken. The number
    /// is used up, so store the row. It isn't kept or passed on.
    Broken { writer: MemberDevice },
    /// A member made it with another one's keys. Nothing changed; it isn't kept, passed on or acked.
    Forged,
    /// No chain opens it: one that we haven't been told yet, a number that was opened before, or
    /// rubbish. Nobody can say which, so it goes under `GROUP_BLIND`.
    Unknown,
}

/// The others' chains.
pub struct Theirs {
    group_id: [u8; 32],
    /// By a number of our own.
    pub(super) chains: BTreeMap<u32, Chain>,
    next_id: u32,
    /// Hint, chain, number: of everything passed over, and of the next `AHEAD` of each chain.
    pub(super) index: BTreeSet<(Hint, u32, u32)>,
    /// When a search found nothing.
    searched: VecDeque<u64>,
}

impl Theirs {
    pub fn new(group_id: [u8; 32]) -> Self {
        Self { group_id, chains: BTreeMap::new(), next_id: 0, index: BTreeSet::new(), searched: VecDeque::new() }
    }

    /// A chain that the device `from` told in *its own session with us*. Whether it's a member's is
    /// the caller's to ask.
    pub fn learn(&mut self, from: MemberDevice, k: &SenderKey, now_ms: u64) -> Learned {
        if k.n >= SENDER_KEY_ROTATION_MSGS {
            return Learned::Refused;
        }
        let key = Key::from_array(*k.chain_key.expose_secret());
        // The signing key tells two of one generation apart: a device that left and came back with a
        // new store counts from 1 again.
        let known = self.of(&from).find(|(_, c)| c.generation == k.generation && c.sign_pub == k.sign_pub).map(|(id, _)| id);
        if let Some(id) = known {
            return self.compare(id, k, &key, now_ms);
        }
        // Honest devices tell theirs oldest first. Only its own chains are in reach here.
        let mut mine: Vec<(u64, u32, u32)> = self.of(&from).map(|(id, c)| (c.told_ms, c.generation, id)).collect();
        mine.sort_unstable();
        let more = (mine.len() + 1).saturating_sub(CHAINS_MAX);
        self.forget(&mine.into_iter().take(more).map(|(_, _, id)| id).collect());
        let c = Chain { from, generation: k.generation, first: k.n, n: k.n, key, hint_key: Key::from_array(*k.hint_key.expose_secret()), sign_pub: k.sign_pub, next_seq: k.next_seq, told_ms: now_ms, skipped: BTreeMap::new() };
        self.add(c);
        Learned::New
    }

    /// A chain that we have, if its keys lead to the same place.
    fn compare(&mut self, id: u32, k: &SenderKey, key: &Key, now_ms: u64) -> Learned {
        let Some(c) = self.chains.get_mut(&id) else { return Learned::Refused };
        let (behind, ahead) = if k.n <= c.n { (key, &c.key) } else { (&c.key, key) };
        let same = c.hint_key.expose_secret() == k.hint_key.expose_secret() && onward(behind, k.n.abs_diff(c.n)).expose_secret() == ahead.expose_secret();
        if !same {
            return Learned::Refused;
        }
        if k.n >= c.first {
            return Learned::Known;
        }
        // what was sealed before we were told: those numbers count as passed over
        let mut at = copy(key);
        let first = c.first;
        for n in k.n..first {
            c.pass_over(n, &at, now_ms);
            self.index.insert((crypto::hint(&c.hint_key, n), id, n));
            at = crypto::next_chain_key(&at);
        }
        c.first = k.n;
        c.next_seq = k.next_seq;
        let from = c.from;
        self.trim(&from);
        Learned::New
    }

    /// Whether a chain could be this envelope's. For those that are held because none was: it costs
    /// next to nothing.
    pub fn fits(&self, hint: &Hint) -> bool {
        self.fitting(hint).next().is_some()
    }

    /// Opens an envelope. *Ask first whether it's known by its `E`*: one that was opened is `Unknown`
    /// here. Nothing changes unless its signature holds.
    pub fn open(&mut self, e: &GroupEnvelope, now_ms: u64) -> Opens {
        let mut fit: Vec<(u32, u32)> = self.fitting(&e.hint).collect();
        let mut by_search = false;
        if fit.is_empty() {
            self.searched.retain(|t| now_ms.abs_diff(*t) < SEARCH_MS);
            if self.searched.len() >= SEARCHES {
                return Opens::Unknown;
            }
            fit = self.search(&e.hint);
            by_search = true;
        }
        // All that fit, since a member can tell us another one's hint key as its own.
        let mut forged = false;
        for (id, n) in fit {
            match self.chains.get(&id).map_or(Tried::No, |c| c.try_open(&self.group_id, e, n)) {
                Tried::No => {}
                Tried::Forged => forged = true,
                Tried::Holds(plain) => {
                    let Some(writer) = self.used(id, n, now_ms) else { continue };
                    return match GroupPlain::decode(&plain) {
                        Ok(p) => Opens::Opened { writer, part: p.part },
                        Err(_) => Opens::Broken { writer },
                    };
                }
            }
        }
        if by_search {
            self.searched.push_back(now_ms);
        }
        if forged {
            Opens::Forged
        } else {
            Opens::Unknown
        }
    }

    fn fitting(&self, hint: &Hint) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.index.range((*hint, 0, 0)..=(*hint, u32::MAX, u32::MAX)).map(|(_, id, n)| (*id, *n))
    }

    /// Further ahead than the index goes: somebody missed more than `AHEAD` of one writer.
    fn search(&self, hint: &Hint) -> Vec<(u32, u32)> {
        let one = |(id, c): (&u32, &Chain)| (c.ahead()..SENDER_KEY_ROTATION_MSGS).find(|n| crypto::hint(&c.hint_key, *n) == *hint).map(|n| (*id, n));
        self.chains.iter().filter_map(one).collect()
    }

    /// The number `n` of a chain is used up: its key goes, and those before it that haven't come are
    /// kept.
    fn used(&mut self, id: u32, n: u32, now_ms: u64) -> Option<MemberDevice> {
        let c = self.chains.get_mut(&id)?;
        let from = c.from;
        self.index.remove(&(crypto::hint(&c.hint_key, n), id, n));
        if n < c.n {
            c.skipped.remove(&n);
            return Some(from);
        }
        let had = c.ahead();
        for at in c.n..n {
            let key = copy(&c.key);
            c.pass_over(at, &key, now_ms);
            c.key = crypto::next_chain_key(&key);
            if at >= had {
                self.index.insert((crypto::hint(&c.hint_key, at), id, at));
            }
        }
        c.key = crypto::next_chain_key(&c.key);
        c.n = n.saturating_add(1);
        for at in had.max(c.n)..c.ahead() {
            self.index.insert((crypto::hint(&c.hint_key, at), id, at));
        }
        self.trim(&from);
        Some(from)
    }

    /// At most `GROUP_SKIP_MAX` kept keys for each writer, over all its chains; the oldest go. So
    /// nobody can push out what another one wrote.
    fn trim(&mut self, from: &MemberDevice) {
        let max = usize::try_from(GROUP_SKIP_MAX).unwrap_or(usize::MAX);
        let mut all: Vec<(u64, u32, u32, u32)> = self.of(from).flat_map(|(id, c)| c.skipped.keys().map(move |n| (c.told_ms, c.generation, *n, id))).collect();
        let over = all.len().saturating_sub(max);
        all.sort_unstable();
        for (_, _, n, id) in all.into_iter().take(over) {
            self.drop_skipped(id, n);
        }
    }

    fn drop_skipped(&mut self, id: u32, n: u32) {
        if let Some(c) = self.chains.get_mut(&id) {
            c.skipped.remove(&n);
            self.index.remove(&(crypto::hint(&c.hint_key, n), id, n));
        }
    }

    /// Once an hour or so. The writers whose rows changed.
    pub fn tidy(&mut self, now_ms: u64) -> BTreeSet<MemberDevice> {
        let gone: BTreeSet<u32> = self.chains.iter().filter(|(_, c)| now_ms.abs_diff(c.told_ms) >= ms(CHAIN_GONE)).map(|(id, _)| *id).collect();
        let mut changed: BTreeSet<MemberDevice> = gone.iter().filter_map(|id| self.chains.get(id)).map(|c| c.from).collect();
        self.forget(&gone);
        let old: Vec<(u32, u32)> = self.chains.iter().flat_map(|(id, c)| c.skipped.iter().filter(|(_, s)| now_ms.abs_diff(s.since_ms) >= ms(GROUP_KEEP)).map(move |(n, _)| (*id, *n))).collect();
        for (id, n) in old {
            changed.extend(self.chains.get(&id).map(|c| c.from));
            self.drop_skipped(id, n);
        }
        changed
    }

    /// Everything as it stands now, for a new device of our own (`GroupChain`). The keys of what was
    /// passed over aren't in it.
    pub fn tell(&self) -> Vec<(MemberDevice, SenderKey)> {
        let wire = |k: &Key| SecretKey32::from_bytes(*k.expose_secret());
        let mut all: Vec<&Chain> = self.chains.values().filter(|c| c.n < SENDER_KEY_ROTATION_MSGS).collect();
        all.sort_by_key(|c| (c.from, c.generation));
        all.into_iter().map(|c| (c.from, SenderKey { generation: c.generation, n: c.n, chain_key: wire(&c.key), hint_key: wire(&c.hint_key), sign_pub: c.sign_pub, next_seq: c.next_seq })).collect()
    }

    pub(super) fn of<'a>(&'a self, from: &'a MemberDevice) -> impl Iterator<Item = (u32, &'a Chain)> + 'a {
        self.chains.iter().filter(move |(_, c)| c.from == *from).map(|(id, c)| (*id, c))
    }

    fn add(&mut self, c: Chain) {
        let id = self.next_id;
        self.next_id = id.wrapping_add(1);
        for n in c.skipped.keys().copied().chain(c.n..c.ahead()) {
            self.index.insert((crypto::hint(&c.hint_key, n), id, n));
        }
        self.chains.insert(id, c);
    }

    fn forget(&mut self, ids: &BTreeSet<u32>) {
        if !ids.is_empty() {
            self.chains.retain(|id, _| !ids.contains(id));
            self.index.retain(|(_, id, _)| !ids.contains(id));
        }
    }

    // --- as it is stored ------------------------------------------------------------------------

    /// All chains of one writer, for its row in `grp_chain`. `None` if there is none: the row goes.
    pub fn save(&self, writer: &MemberDevice) -> Option<Zeroizing<Vec<u8>>> {
        let mine: Vec<&Chain> = self.of(writer).map(|(_, c)| c).collect();
        if mine.is_empty() {
            return None;
        }
        // sized once, so that no growth leaves keys behind
        let len = 5 + mine.iter().map(|c| CHAIN_LEN + SKIPPED_LEN * c.skipped.len()).sum::<usize>();
        let mut v = Zeroizing::new(Vec::with_capacity(len));
        v.push(SAVED);
        put_count(&mut v, mine.len());
        for c in mine {
            for n in [c.generation, c.first, c.n] {
                v.extend_from_slice(&n.to_be_bytes());
            }
            for k in [c.key.expose_secret(), c.hint_key.expose_secret(), &c.sign_pub] {
                v.extend_from_slice(k);
            }
            v.extend_from_slice(&c.next_seq.to_be_bytes());
            v.extend_from_slice(&c.told_ms.to_be_bytes());
            put_count(&mut v, c.skipped.len());
            for (n, s) in &c.skipped {
                v.extend_from_slice(&n.to_be_bytes());
                v.extend_from_slice(s.key.expose_secret());
                v.extend_from_slice(&s.nonce);
                v.extend_from_slice(&s.since_ms.to_be_bytes());
            }
        }
        Some(v)
    }

    /// Takes in one writer's row. All or nothing: a row that can't be read changes nothing.
    pub fn load(&mut self, writer: MemberDevice, saved: &[u8]) -> Result<(), Unreadable> {
        let mut r = Reader::new(saved);
        if r.u8()? != SAVED {
            return Err(Unreadable);
        }
        let mut all = Vec::new();
        for _ in 0..get_count(&mut r, CHAIN_LEN)? {
            let (generation, first, n) = (r.u32()?, r.u32()?, r.u32()?);
            if n > SENDER_KEY_ROTATION_MSGS || first > n {
                return Err(Unreadable);
            }
            let (key, hint_key, sign_pub) = (get_key(&mut r)?, get_key(&mut r)?, *r.array()?);
            let (next_seq, told_ms) = (r.u64()?, r.u64()?);
            let mut skipped = BTreeMap::new();
            for _ in 0..get_count(&mut r, SKIPPED_LEN)? {
                skipped.insert(r.u32()?, Skipped { key: get_key(&mut r)?, nonce: *r.array()?, since_ms: r.u64()? });
            }
            all.push(Chain { from: writer, generation, first, n, key, hint_key, sign_pub, next_seq, told_ms, skipped });
        }
        r.finish()?;
        let before: BTreeSet<u32> = self.of(&writer).map(|(id, _)| id).collect();
        self.forget(&before);
        all.into_iter().for_each(|c| self.add(c));
        Ok(())
    }
}

const CHAIN_LEN: usize = 3 * 4 + 3 * 32 + 2 * 8 + 4;
const SKIPPED_LEN: usize = 4 + 32 + 24 + 8;

enum Tried {
    /// Sealed with another key.
    No,
    /// Sealed with this chain's key, and not signed by its writer.
    Forged,
    Holds(Zeroizing<Vec<u8>>),
}

impl Chain {
    /// Up to but without this number the index has its hints.
    fn ahead(&self) -> u32 {
        self.n.saturating_add(AHEAD).min(SENDER_KEY_ROTATION_MSGS)
    }

    fn pass_over(&mut self, n: u32, key: &Key, now_ms: u64) {
        let (key, nonce) = crypto::message_key(key);
        self.skipped.insert(n, Skipped { key, nonce, since_ms: now_ms });
    }

    fn try_open(&self, group_id: &[u8; 32], e: &GroupEnvelope, n: u32) -> Tried {
        let (mk, nonce) = match self.skipped.get(&n) {
            Some(s) => (copy(&s.key), s.nonce),
            None if n >= self.n => crypto::message_key(&onward(&self.key, n - self.n)),
            None => return Tried::No,
        };
        let ad = group_message_ad(&e.hint, group_id, &self.from.account, &self.from.device, self.generation, n);
        let mut plain = Zeroizing::new(vec![0u8; GROUP_PLAIN_LEN]);
        if crypto::open_message(&mk, &nonce, &ad, &e.sealed[..], &mut plain).is_err() {
            return Tried::No;
        }
        let Some((sig, rest)) = plain.split_first_chunk::<64>() else { return Tried::No };
        match crypto::verify_message(&Ed25519PublicKey::from_bytes(self.sign_pub), &ad, rest, &Ed25519Signature::from_bytes(*sig)) {
            Ok(()) => Tried::Holds(plain),
            Err(_) => Tried::Forged,
        }
    }
}
