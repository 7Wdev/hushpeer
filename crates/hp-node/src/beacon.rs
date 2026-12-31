//! M5a §6.3: reading account beacons and fetching the manifest objects that they name.
//!
//! Pure: it is told what came and when, and gives what to ask of the internet node and what a read
//! came to. Whose beacon is read, when, and what is done with the object is the engine's
//! (`engine::beacon`).
//!
//! **One read** ([`Request`]) looks under all keys of one account at once. The first beacon that
//! opens and is worth a fetch is fetched at once, without waiting for the lookups to end; one with
//! a newer manifest that comes meanwhile takes its place. With [`Request::early`] the object is given out
//! as soon as it is here and checked, and the read makes room for another: its lookups take ten times as
//! long as their first answer. They go on beside the others, and an object with a newer manifest that they
//! still bring is given out as well.
//!
//! **The object** is asked of one holder at a time: the links to that account's devices first, then
//! the anchors that the beacon names. A piece proves nothing, only the whole object does (its hash
//! is in the beacon), so all pieces come of one holder, and one whose object has another hash lied:
//! the next is asked. A right hash with contents that don't check is the account's own fault, and
//! no other holder has better.

use std::collections::{BTreeMap, VecDeque};

use hp_identity::beacon::{check_object, object_tag, open_beacon, worth_a_fetch, CheckedObject};
use hp_identity::IdentityError;
use hp_net::node::Holder;
use hp_wire::backup::BackupPiece;
use hp_wire::beacon::{AccountBeacon, ManifestObjectSealed, ObjectRef};
use hp_wire::consts::REINTRO_PARALLEL;
use hp_wire::presence::Anchor;
use hp_wire::SecretKey32;

/// A read that heard nothing of its end by then has ended (the node's own limit is 15 s).
pub(crate) const READ_WAIT_MS: u64 = 20_000;
/// So long one holder has for a whole object, its dial included, before the next is asked.
const HOLDER_WAIT_MS: u64 = 10_000;
/// Reads that go on at once, with those that have given their object and only wait for their lookups to
/// end: each lookup asks dozens of nodes, which a home router has to keep track of. *Provisional, for
/// orch;* what a router bears wasn't measured.
const READS_MAX: usize = 2 * REINTRO_PARALLEL;
/// Beacons of one read that can wait for their fetch. An account has one for each of its sets and
/// two epochs; whoever knows a set's `beacon_seed` can sign more.
const FOUND_MAX: usize = 4;

/// One key to look under.
pub(crate) struct Key {
    /// The item's DHT key.
    pub lookup: [u8; 32],
    pub addr_key: SecretKey32,
    pub epoch: u64,
}

/// What to read: `account`'s beacon under `keys`.
pub(crate) struct Request {
    pub account: [u8; 32],
    pub keys: Vec<Key>,
    /// The manifest version stored here, and the hash of the last object taken for it.
    pub stored: Option<(u64, [u8; 32])>,
    /// Objects known not to be worth another fetch.
    pub skip: Vec<[u8; 32]>,
    /// Links to devices of that account.
    pub links: Vec<u64>,
    /// Its object is wanted at once, and not only when the lookups have ended.
    pub early: bool,
}

/// An object that passed its checks, for the engine to take.
#[derive(Debug)]
pub(crate) struct Object {
    pub object: ObjectRef,
    pub sealed: ManifestObjectSealed,
    pub checked: CheckedObject,
}

/// What a read came to, or an object that was wanted early while its lookups go on.
#[derive(Debug)]
pub(crate) struct End {
    pub account: [u8; 32],
    /// The read has brought an object, this one or one that was given out before.
    pub brought: bool,
    /// The highest item number seen under each key, in the request's order: whoever publishes there
    /// has to go above it.
    pub seqs: Vec<Option<i64>>,
    /// The highest manifest version that a beacon under each key names; `None` where none opened.
    pub claims: Vec<Option<u64>>,
    /// The object, if one was worth a fetch and came.
    pub object: Option<Box<Object>>,
}

pub(crate) enum Out {
    Read { ask: u64, keys: Vec<[u8; 32]> },
    Ask { from: Holder, tags: Vec<[u8; 8]> },
    End(Box<End>),
}

struct Found {
    version: u64,
    object: ObjectRef,
    anchors: Vec<Anchor>,
}

struct Fetch {
    of: Found,
    /// Who is still to be asked.
    holders: VecDeque<Holder>,
    /// The piece tags in order, and the pieces that came of the present holder.
    tags: Vec<[u8; 8]>,
    pieces: BTreeMap<usize, BackupPiece>,
    /// Whose answers count: the anchor's node key, or any for a link.
    from: Option<Holder>,
    until: u64,
}

struct Job {
    ask: u64,
    account: [u8; 32],
    keys: Vec<Key>,
    stored: Option<(u64, [u8; 32])>,
    links: Vec<u64>,
    seqs: Vec<Option<i64>>,
    claims: Vec<Option<u64>>,
    /// The lookups go on until then; `None` once they are over.
    reading: Option<u64>,
    waiting: Vec<Found>,
    fetch: Option<Fetch>,
    /// Hashes of the objects fetched or given up in this read.
    tried: Vec<[u8; 32]>,
    got: Option<Box<Object>>,
    early: bool,
    /// An object was given out before the lookups ended.
    gave: bool,
}

#[derive(Default)]
pub(crate) struct Reader {
    jobs: Vec<Job>,
    next: u64,
}

fn same(a: &Holder, b: &Holder) -> bool {
    match (a, b) {
        (Holder::Anchor(a), Holder::Anchor(b)) => a.node_key == b.node_key,
        (a, b) => a == b,
    }
}

impl Fetch {
    fn new(of: Found, links: &[u64]) -> Self {
        let holders = links.iter().map(|l| Holder::Link(*l)).chain(of.anchors.iter().map(|a| Holder::Anchor(*a))).collect();
        let tags = (0..of.object.piece_count).map(|i| object_tag(&of.object.object_key, i)).collect();
        Self { of, holders, tags, pieces: BTreeMap::new(), from: None, until: 0 }
    }

    /// The next holder's turn; `None` when there is none left.
    fn next(&mut self, now: u64) -> Option<Out> {
        self.pieces.clear();
        self.from = self.holders.pop_front();
        self.until = now.saturating_add(HOLDER_WAIT_MS);
        self.from.map(|from| Out::Ask { from, tags: self.tags.clone() })
    }
}

impl Job {
    /// Goes on as far as it can without an answer: the newest beacon found is fetched.
    fn go(&mut self, now: u64, out: &mut Vec<Out>) {
        loop {
            if let Some(f) = &mut self.fetch {
                if f.from.is_some() {
                    return;
                }
                if let Some(o) = f.next(now) {
                    out.push(o);
                    return;
                }
                let gone = self.fetch.take();
                self.tried.extend(gone.map(|f| f.of.object.object_hash));
            }
            let best = (0..self.waiting.len()).max_by_key(|i| self.waiting[*i].version);
            match best {
                Some(i) => self.fetch = Some(Fetch::new(self.waiting.swap_remove(i), &self.links)),
                None => return,
            }
        }
    }

    /// What it came to so far.
    fn end(&mut self) -> Out {
        let object = self.got.take();
        Out::End(Box::new(End { account: self.account, brought: self.gave || object.is_some(), seqs: self.seqs.clone(), claims: self.claims.clone(), object }))
    }

    /// The object that is wanted early, once it is here.
    fn give(&mut self) -> Option<Out> {
        let g = self.got.as_ref().filter(|_| self.early && self.reading.is_some())?;
        // from now on as good as stored: only a newer one is worth a fetch
        self.stored = Some((g.checked.manifest.version, g.object.object_hash));
        let out = self.end();
        self.gave = true;
        Some(out)
    }

    fn over(&self) -> bool {
        self.fetch.is_none() && self.waiting.is_empty() && self.reading.is_none()
    }

    fn found(&mut self, b: AccountBeacon) {
        let hash = b.object.object_hash;
        let known = self.tried.contains(&hash) || self.waiting.iter().any(|w| w.object.object_hash == hash) || self.fetch.as_ref().is_some_and(|f| f.of.object.object_hash == hash);
        // what this read brought already is as good as stored
        let have = match (&self.got, &self.stored) {
            (Some(g), _) => Some((g.checked.manifest.version, &g.object.object_hash)),
            (None, Some((v, h))) => Some((*v, h)),
            (None, None) => None,
        };
        if known || !worth_a_fetch(b.manifest_version, &hash, have) {
            return;
        }
        let f = Found { version: b.manifest_version, object: b.object, anchors: b.anchors };
        // a newer manifest than the one being fetched goes first
        if let Some(old) = self.fetch.take_if(|now| now.of.version < f.version) {
            self.waiting.push(old.of);
        }
        if self.waiting.len() >= FOUND_MAX {
            let low = (0..self.waiting.len()).min_by_key(|i| self.waiting[*i].version);
            match low {
                Some(i) if self.waiting[i].version < f.version => drop(self.waiting.swap_remove(i)),
                _ => return,
            }
        }
        self.waiting.push(f);
    }

    /// Whether a piece from `by` under `tag` is the present fetch's: its number.
    fn wants(&self, by: &[u8; 32], tag: &[u8; 8]) -> Option<usize> {
        let f = self.fetch.as_ref()?;
        match f.from? {
            Holder::Anchor(a) if a.node_key != *by => return None,
            _ => {}
        }
        f.tags.iter().position(|t| t == tag)
    }

    fn piece(&mut self, at: usize, piece: Option<&[u8]>, now: u64) {
        let Some(f) = &mut self.fetch else { return };
        // a holder without one piece, or with one that is none, is no use for the others
        let good = piece.and_then(|p| BackupPiece::decode(p).ok()).filter(|p| usize::from(p.index) == at && p.count == f.of.object.piece_count);
        let Some(good) = good else {
            f.from = None;
            return;
        };
        f.pieces.insert(at, good);
        if f.pieces.len() < f.tags.len() {
            return;
        }
        let pieces: Vec<BackupPiece> = std::mem::take(&mut f.pieces).into_values().collect();
        let whole = ManifestObjectSealed::from_pieces(&pieces, f.of.object.piece_count).and_then(|s| Ok((s.encode()?, s)));
        let checked = match whole {
            // against the stored manifest the store checks again, with its bytes
            Ok((bytes, s)) => check_object(&bytes, &f.of.object, &self.account, None, now / 1000).map(|c| (s, c)),
            Err(_) => Err(IdentityError::NotOpened),
        };
        match checked {
            Err(IdentityError::NotOpened) => f.from = None,
            Err(_) => {
                self.tried.push(f.of.object.object_hash);
                self.fetch = None;
            }
            Ok((sealed, checked)) => {
                let Some(f) = self.fetch.take() else { return };
                self.tried.push(f.of.object.object_hash);
                let version = checked.manifest.version;
                if self.got.as_ref().is_none_or(|g| g.checked.manifest.version <= version) {
                    self.got = Some(Box::new(Object { object: f.of.object, sealed, checked }));
                }
                // an older one, or another object of the same manifest, adds nothing
                self.waiting.retain(|w| w.version > version);
            }
        }
    }
}

impl Reader {
    /// How many more reads may start.
    pub fn room(&self) -> usize {
        let gave = self.jobs.iter().filter(|j| j.gave).count();
        (REINTRO_PARALLEL + gave).min(READS_MAX).saturating_sub(self.jobs.len())
    }

    pub fn busy(&self, account: &[u8; 32]) -> bool {
        self.jobs.iter().any(|j| j.account == *account)
    }

    /// A read of `account` goes on that has brought no object yet.
    pub fn waits(&self, account: &[u8; 32]) -> bool {
        self.jobs.iter().any(|j| j.account == *account && !j.gave)
    }

    /// Starts a read. The caller asks [`Self::room`] and [`Self::busy`] first.
    pub fn read(&mut self, r: Request, now: u64) -> Vec<Out> {
        let ask = self.job(r, Some(now.saturating_add(READ_WAIT_MS)));
        let keys = self.jobs.last().map(|j| j.keys.iter().map(|k| k.lookup).collect()).unwrap_or_default();
        vec![Out::Read { ask, keys }]
    }

    /// §6.3 step 6, case (e): a notice or an offer named `object` and `anchors` itself, so that
    /// nothing is looked up. Nothing is asked for one that isn't worth it.
    pub fn fetch(&mut self, r: Request, manifest_version: u64, object: ObjectRef, anchors: Vec<Anchor>, now: u64) -> Vec<Out> {
        self.job(r, None);
        if let Some(j) = self.jobs.last_mut() {
            j.found(AccountBeacon { manifest_version, object, anchors });
        }
        self.settle(now)
    }

    fn job(&mut self, r: Request, reading: Option<u64>) -> u64 {
        self.next += 1;
        let (seqs, claims) = (vec![None; r.keys.len()], vec![None; r.keys.len()]);
        self.jobs.push(Job { ask: self.next, account: r.account, keys: r.keys, stored: r.stored, links: r.links, seqs, claims, reading, waiting: Vec::new(), fetch: None, tried: r.skip, got: None, early: r.early, gave: false });
        self.next
    }

    /// An item under key number `at` of read `ask`.
    pub fn item(&mut self, ask: u64, at: usize, seq: i64, value: &[u8], now: u64) -> Vec<Out> {
        let Some(j) = self.jobs.iter_mut().find(|j| j.ask == ask && j.reading.is_some()) else { return Vec::new() };
        let (Some(k), Some(top), Some(claim)) = (j.keys.get(at), j.seqs.get_mut(at), j.claims.get_mut(at)) else { return Vec::new() };
        *top = (*top).max(Some(seq));
        if let Ok(b) = open_beacon(value, &k.addr_key, k.epoch) {
            *claim = (*claim).max(Some(b.manifest_version));
            j.found(b);
        }
        self.settle(now)
    }

    /// The lookups of read `ask` are over.
    pub fn end(&mut self, ask: u64, now: u64) -> Vec<Out> {
        if let Some(j) = self.jobs.iter_mut().find(|j| j.ask == ask) {
            j.reading = None;
        }
        self.settle(now)
    }

    /// What `by` holds under `tag`.
    pub fn piece(&mut self, by: &[u8; 32], tag: &[u8; 8], piece: Option<&[u8]>, now: u64) -> Vec<Out> {
        for j in &mut self.jobs {
            if let Some(at) = j.wants(by, tag) {
                j.piece(at, piece, now);
                break;
            }
        }
        self.settle(now)
    }

    /// Link `link` is down: it answers nothing any more.
    pub fn gone(&mut self, link: u64) {
        for j in &mut self.jobs {
            j.links.retain(|l| *l != link);
            if let Some(f) = &mut j.fetch {
                f.holders.retain(|h| !same(h, &Holder::Link(link)));
                if f.from.is_some_and(|h| same(&h, &Holder::Link(link))) {
                    f.from = None;
                }
            }
        }
    }

    /// The waits that are over. `heard`: whatever came before then has been told here. On a slow device with
    /// much to do that is some time ago, and an answer that lies in its queue is no holder's fault.
    pub fn tick(&mut self, now: u64, heard: u64) -> Vec<Out> {
        for j in &mut self.jobs {
            // a clock set back must not hold a read for good
            j.reading = j.reading.map(|t| t.min(now.saturating_add(READ_WAIT_MS))).filter(|t| heard < *t);
            if let Some(f) = j.fetch.as_mut().filter(|f| f.from.is_some()) {
                f.until = f.until.min(now.saturating_add(HOLDER_WAIT_MS));
                if heard >= f.until {
                    f.from = None;
                }
            }
        }
        self.settle(now)
    }

    /// The internet node went: nothing asked is answered. Whose lookups were under way and have brought
    /// nothing yet.
    pub fn clear(&mut self) -> Vec<[u8; 32]> {
        std::mem::take(&mut self.jobs).into_iter().filter(|j| !j.keys.is_empty() && !j.gave).map(|j| j.account).collect()
    }

    /// Every read goes on as far as it can; those that are over end.
    fn settle(&mut self, now: u64) -> Vec<Out> {
        let mut out = Vec::new();
        for j in &mut self.jobs {
            j.go(now, &mut out);
            out.extend(j.give());
        }
        let (over, go): (Vec<Job>, Vec<Job>) = std::mem::take(&mut self.jobs).into_iter().partition(Job::over);
        self.jobs = go;
        out.extend(over.into_iter().map(|mut j| j.end()));
        out
    }
}

#[cfg(test)]
mod tests;
