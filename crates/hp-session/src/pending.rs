//! Fragments (M1b §6.4): splitting an object, and the objects whose fragments aren't all here yet.
//! An object is *checked* once its first fragment is here, which says what the others have to be;
//! before that each bringer's fragments are held by themselves. Nothing here knows
//! `seen_envelope`: what leaves is handed to the caller by its envelope hash.

use std::collections::{BTreeMap, BTreeSet};

use hp_crypto::labels::{SESSION_FRAGMENT, SESSION_OBJECT_ID};
use hp_crypto::{derive_key, CoverKind};
use hp_wire::consts::{
    fragment_count, BUNDLE_MAX_LIFETIME, ENVELOPE_LEN, FRAGMENTS_UNCHECKED_MAX, FRAGMENT_DATA_LEN, FRAGMENT_FIRST_LEN, FRAGMENT_HASH_LEN, FRAGMENT_OBJECTS_ACCOUNTS, FRAGMENT_OBJECTS_INVITES, FRAGMENT_OBJECTS_MAX,
    FRAGMENT_OBJECTS_PER_LINK, FRAGMENT_OBJECT_LIFE, FRAGMENT_TAGS_MAX, HELD_FRAGMENTS_PER_INDEX,
};
use hp_wire::group::ETYPE_GROUP;
use hp_wire::session::{Envelope, Fragment, FragmentPart, ETYPE_CHUNK, ETYPE_INVITE_BUNDLE, ETYPE_RATCHET, ETYPE_REINTRO, ETYPE_REQUEST, ETYPE_SETUP};
use rand_core::CryptoRng;

use crate::error::SessionError;

/// Who brought an envelope (M1b §6.4): the account of the bound link it came on, or else that link.
/// The order is that of the draw: accounts, links, nobody.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Bringer {
    Account([u8; 32]),
    Link(u64),
    /// Not known: before the last restart, or the caller doesn't say.
    #[default]
    Unknown,
}

impl Bringer {
    fn bound(&self) -> bool {
        matches!(self, Bringer::Account(_))
    }
}

/// What an envelope came under (M1b §6.7): the kind of the tag in slot 0 of its bundle, whose key
/// took the cover off, and the tag. No tag: the envelope came in no bundle (a `Flow` frame).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Under {
    pub kind: CoverKind,
    pub slot0: Option<[u8; 8]>,
}

impl Under {
    /// The kind of tag that an envelope's type belongs to; tests and tools that know no tags.
    pub fn of_type(env: &[u8]) -> Self {
        let kind = match env.first() {
            Some(&ETYPE_CHUNK) => CoverKind::Account,
            Some(&ETYPE_REQUEST) => CoverKind::Invite,
            Some(&ETYPE_INVITE_BUNDLE) => CoverKind::Lan,
            _ => CoverKind::Device,
        };
        Self { kind, slot0: Some([0; 8]) }
    }

    /// The table of M1b §6.7: whether an envelope of this type may come under such a tag.
    pub fn allows(&self, etype: u8) -> bool {
        match self.kind {
            // a chunk from an own device goes under the device's tag: under the account's its sender
            // would keep it as its own mail (M5a §4.1). Two contacts use their own tags in a group, too
            CoverKind::Device => matches!(etype, ETYPE_RATCHET | ETYPE_CHUNK | ETYPE_SETUP | ETYPE_REINTRO | ETYPE_GROUP),
            CoverKind::Account => matches!(etype, ETYPE_CHUNK | ETYPE_REINTRO),
            CoverKind::Invite => matches!(etype, ETYPE_REQUEST | ETYPE_RATCHET | ETYPE_CHUNK),
            CoverKind::Reply => matches!(etype, ETYPE_RATCHET | ETYPE_CHUNK),
            CoverKind::Lan => etype == ETYPE_INVITE_BUNDLE,
            // M5b layouts §1; long content of a group has a way of its own, so no chunk
            CoverKind::Group => matches!(etype, ETYPE_RATCHET | ETYPE_SETUP | ETYPE_GROUP),
            CoverKind::Door => etype == ETYPE_REINTRO,
        }
    }
}

/// `h_i = DERIVE(SESSION_FRAGMENT, type ‖ u8(i) ‖ the fragment's 390 bytes, 12)`.
fn fragment_hash(obj: u8, index: u8, data: &[u8; FRAGMENT_DATA_LEN]) -> [u8; FRAGMENT_HASH_LEN] {
    let mut m = [0u8; 2 + FRAGMENT_DATA_LEN];
    m[0] = obj;
    m[1] = index;
    m[2..].copy_from_slice(data);
    *derive_key::<FRAGMENT_HASH_LEN>(&SESSION_FRAGMENT, &m).expose_secret()
}

/// The `object_id` that belongs to a first fragment: over all of it but the id itself.
fn id_of_first(env: &[u8; ENVELOPE_LEN]) -> [u8; 8] {
    let mut m = [0u8; ENVELOPE_LEN - 8];
    m[0] = env[0];
    m[1..].copy_from_slice(&env[9..]);
    *derive_key::<8>(&SESSION_OBJECT_ID, &m).expose_secret()
}

/// Splits an object into fragments (M1b §6.4). They depend on the object alone.
pub fn fragment(obj_type: u8, obj: &[u8]) -> Result<Vec<[u8; ENVELOPE_LEN]>, SessionError> {
    let count = fragment_count(obj.len()).ok_or(SessionError::TooLarge)?;
    let room = FRAGMENT_FIRST_LEN - FRAGMENT_HASH_LEN * (usize::from(count) - 1);
    let (head, rest) = obj.split_at(room.min(obj.len()));
    let mut first = head.to_vec();
    first.resize(room, 0);
    let mut list = Vec::with_capacity(usize::from(count) - 1);
    let mut next = Vec::with_capacity(usize::from(count) - 1);
    for (i, c) in rest.chunks(FRAGMENT_DATA_LEN).enumerate() {
        let mut data = Box::new([0u8; FRAGMENT_DATA_LEN]);
        data[..c.len()].copy_from_slice(c);
        let index = i as u8 + 1;
        list.push(fragment_hash(obj_type, index, &data));
        next.push(FragmentPart::Next { index, data });
    }
    let mut env = Envelope::Fragment(Fragment { obj: obj_type, object_id: [0; 8], part: FragmentPart::First { total_len: obj.len() as u16, list, data: first } }).encode()?;
    let object_id = id_of_first(&env);
    env[1..9].copy_from_slice(&object_id);
    let mut out = Vec::with_capacity(usize::from(count));
    out.push(env);
    for part in next {
        out.push(Envelope::Fragment(Fragment { obj: obj_type, object_id, part }).encode()?);
    }
    Ok(out)
}

/// The `object_id` of an object.
pub(crate) fn object_id(obj_type: u8, obj: &[u8]) -> Option<[u8; 8]> {
    let first = *fragment(obj_type, obj).ok()?.first()?;
    first.get(1..9)?.try_into().ok()
}

/// Which bundles of a completed object get their ack (M1b §6.7): those that came under one tag.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Acked {
    pub slot0: [u8; 8],
    /// Bit `i`: fragment `i` came under it.
    pub fragments: u64,
}

impl Acked {
    pub fn has(&self, index: u8) -> bool {
        self.fragments >> index & 1 == 1
    }
}

struct Part {
    index: u8,
    env: Box<[u8; ENVELOPE_LEN]>,
    /// `BLAKE3(envelope)[0..16]`, as in `seen_envelope`.
    hash: [u8; 16],
    /// Not stored: after a restart nobody has brought it.
    by: Bringer,
    /// Its place in the order of arrival, over all objects.
    n: u64,
    at_ms: u64,
    /// How many of its bundles came under each of the object's `tags`, up to 255.
    under: [u8; FRAGMENT_TAGS_MAX],
}

impl Part {
    fn data(&self) -> &[u8] {
        &self.env[ENVELOPE_LEN - FRAGMENT_DATA_LEN..]
    }
}

/// What a first fragment says.
struct First {
    total_len: usize,
    list: Vec<[u8; FRAGMENT_HASH_LEN]>,
}

impl First {
    fn count(&self) -> usize {
        self.list.len() + 1
    }
    fn fits(&self, obj: u8, index: u8, data: &[u8]) -> bool {
        let (Some(want), Ok(data)) = (usize::from(index).checked_sub(1).and_then(|i| self.list.get(i)), <&[u8; FRAGMENT_DATA_LEN]>::try_from(data)) else { return false };
        fragment_hash(obj, index, data) == *want
    }
}

/// `object_id`, type, bringer: the order of the draw. A checked object stands under nobody; there is
/// no unchecked one beside it.
type Key = ([u8; 8], u8, Bringer);

#[derive(Default)]
struct Object {
    /// `Some`: checked.
    first: Option<First>,
    /// In the order of arrival.
    parts: Vec<Part>,
    /// Whose share it takes.
    owner: Bringer,
    /// The tags in slot 0 that its bundles came under, with the place in the order of arrival of the
    /// first one of each, in that order.
    tags: Vec<([u8; 8], u64)>,
}

impl Object {
    fn indices(&self) -> BTreeSet<u8> {
        self.parts.iter().map(|p| p.index).collect()
    }

    /// How many of its fragments `b` brought. What nobody brought counts for nobody.
    fn brought(&self, b: Bringer) -> usize {
        if b == Bringer::Unknown { 0 } else { self.parts.iter().filter(|p| p.by == b).count() }
    }

    fn bundles_under(&self, tag: usize) -> usize {
        self.parts.iter().map(|p| usize::from(p.under[tag])).sum()
    }

    /// The place of `slot0` among the tags. A ninth tag takes the place of the one with the fewest
    /// bundles, with a tie of the one that came first.
    fn tag_place(&mut self, slot0: [u8; 8], n: u64) -> usize {
        if let Some(i) = self.tags.iter().position(|(t, _)| *t == slot0) {
            return i;
        }
        if self.tags.len() == FRAGMENT_TAGS_MAX {
            let least = (0..FRAGMENT_TAGS_MAX).min_by_key(|i| self.bundles_under(*i)).unwrap_or(0);
            self.tags.remove(least);
            for p in &mut self.parts {
                p.under.copy_within(least + 1.., least);
                p.under[FRAGMENT_TAGS_MAX - 1] = 0;
            }
        }
        self.tags.push((slot0, n));
        self.tags.len() - 1
    }

    /// Adds `parts`, whose bundles are counted under `tags`. All stay in the order of arrival.
    fn take(&mut self, parts: Vec<Part>, tags: &[([u8; 8], u64)]) {
        for mut p in parts {
            let under = core::mem::take(&mut p.under);
            let at = self.parts.len();
            self.parts.push(p);
            for (c, (t, n)) in under.into_iter().zip(tags).filter(|(c, _)| *c > 0) {
                let i = self.tag_place(*t, *n);
                self.parts[at].under[i] = self.parts[at].under[i].saturating_add(c);
            }
        }
        self.parts.sort_by_key(|p| p.n);
        // which one came first decides ties; the counts go along
        let mut order: Vec<usize> = (0..self.tags.len()).collect();
        order.sort_by_key(|&i| self.tags[i].1);
        self.tags = order.iter().map(|&i| self.tags[i]).collect();
        for p in &mut self.parts {
            let was = p.under;
            for (new, &old) in order.iter().enumerate() {
                p.under[new] = was[old];
            }
        }
    }

    /// The one tag whose bundles are acked, when the object is complete: the one that most of them
    /// came under; with a tie `last`, the tag of the bundle that completed it, or else the one that
    /// came first.
    fn acked(&self, last: [u8; 8]) -> Acked {
        let most = (0..self.tags.len()).map(|i| self.bundles_under(i)).max().unwrap_or(0);
        let mut best = (0..self.tags.len()).filter(|&i| self.bundles_under(i) == most);
        let Some(i) = best.clone().find(|&i| self.tags[i].0 == last).or_else(|| best.next()) else { return Acked::default() };
        Acked { slot0: self.tags[i].0, fragments: self.parts.iter().filter(|p| p.under[i] > 0).fold(0, |m, p| m | 1 << p.index) }
    }
}

/// A complete object.
pub(crate) struct Done {
    pub obj: u8,
    pub object_id: [u8; 8],
    /// `None`: its padding isn't zero.
    pub object: Option<Vec<u8>>,
    pub acked: Acked,
    /// The hashes of its envelopes, to take them out of `seen_envelope` again if need be.
    pub envelopes: Vec<[u8; 16]>,
}

/// What became of a fragment.
pub(crate) enum Added {
    Held,
    /// It doesn't fit its `object_id` or the list.
    Undecryptable,
    /// No room (`HoldFull`): not kept, and it may come again.
    NoRoom,
    Complete(Box<Done>),
}

/// A fragment that came, with everything about its bundle that counts here.
pub(crate) struct Arrived<'a> {
    pub fragment: &'a Fragment,
    pub env: &'a [u8; ENVELOPE_LEN],
    pub hash: [u8; 16],
    pub slot0: [u8; 8],
    pub from: Bringer,
    pub now_ms: u64,
}

/// A stored fragment.
pub(crate) struct StoredPart {
    pub hash: [u8; 16],
    pub env: Box<[u8; ENVELOPE_LEN]>,
    pub n: u64,
    pub at_ms: u64,
    /// For each tag: `tag (8) ‖ u64(place of the first bundle under it) ‖ u8(bundles)`.
    pub tags: Vec<u8>,
}

const STORED_TAG: usize = 8 + 8 + 1;

/// The pending objects of a device.
#[derive(Default)]
pub(crate) struct Pending {
    objects: BTreeMap<Key, Object>,
    /// The next place in the order of arrival.
    next: u64,
    /// What left since the last [`Self::take_gone`].
    gone: Vec<[u8; 16]>,
    made_room: bool,
}

/// Contact requests and invite bundles have places of their own.
fn of_invites(obj: u8) -> bool {
    matches!(obj, ETYPE_REQUEST | ETYPE_INVITE_BUNDLE)
}

impl Pending {
    /// The envelopes that left without becoming an object, by their hashes: they aren't seen any
    /// more, since a copy has the same bytes and must be able to complete.
    pub fn take_gone(&mut self) -> Vec<[u8; 16]> {
        core::mem::take(&mut self.gone)
    }

    /// Whether what found no room before is worth another try.
    pub fn take_made_room(&mut self) -> bool {
        core::mem::take(&mut self.made_room)
    }

    fn checked(&self, obj: u8, id: &[u8; 8]) -> bool {
        self.objects.get(&(*id, obj, Bringer::Unknown)).is_some_and(|o| o.first.is_some())
    }

    fn unchecked<'a>(&'a self, obj: u8, id: &[u8; 8]) -> impl Iterator<Item = (&'a Key, &'a Object)> {
        self.objects.range((*id, obj, Bringer::Account([0; 32]))..=(*id, obj, Bringer::Unknown)).filter(|(_, o)| o.first.is_none())
    }

    /// Whether a fragment that found no room is worth another try now.
    pub fn room_for(&self, f: &Fragment) -> bool {
        let max = if of_invites(f.obj) { FRAGMENT_OBJECTS_INVITES } else { FRAGMENT_OBJECTS_MAX };
        self.checked(f.obj, &f.object_id) || (self.unchecked(f.obj, &f.object_id).next().is_none() && self.pool(of_invites(f.obj)).count() < max as usize)
    }

    /// Whether an envelope with this hash is one of a pending object.
    pub fn has(&self, hash: &[u8; 16]) -> bool {
        self.objects.values().any(|o| o.parts.iter().any(|p| &p.hash == hash))
    }

    /// Another bundle of a fragment that is here.
    pub fn count_copy(&mut self, hash: &[u8; 16], slot0: [u8; 8]) {
        let n = self.next;
        let Some(o) = self.objects.values_mut().find(|o| o.parts.iter().any(|p| &p.hash == hash)) else { return };
        self.next += 1;
        let i = o.tag_place(slot0, n);
        if let Some(p) = o.parts.iter_mut().find(|p| &p.hash == hash) {
            p.under[i] = p.under[i].saturating_add(1);
        }
    }

    pub fn add(&mut self, a: &Arrived<'_>, rng: &mut dyn CryptoRng) -> Added {
        let f = a.fragment;
        let checked = self.checked(f.obj, &f.object_id);
        let mut under = [0; FRAGMENT_TAGS_MAX];
        under[0] = 1;
        let part = Part { index: f.index(), env: Box::new(*a.env), hash: a.hash, by: a.from, n: self.next, at_ms: a.now_ms, under };
        self.next += 1;
        let tags = [(a.slot0, part.n)];
        match &f.part {
            FragmentPart::First { total_len, list, .. } => {
                // a second one with this id would be a collision of 64 bits
                if checked || id_of_first(a.env) != f.object_id {
                    return Added::Undecryptable;
                }
                self.check(First { total_len: usize::from(*total_len), list: list.clone() }, f.obj, f.object_id, part, a.slot0, rng)
            }
            FragmentPart::Next { index, data } if checked => {
                let full = self.share_full(of_invites(f.obj), a.from);
                let accounts_full = !of_invites(f.obj) && self.owned_by_accounts() >= FRAGMENT_OBJECTS_ACCOUNTS as usize;
                let key = (f.object_id, f.obj, Bringer::Unknown);
                let Some(o) = self.objects.get_mut(&key) else { return Added::Undecryptable };
                if !o.first.as_ref().is_some_and(|w| w.fits(f.obj, *index, &data[..])) {
                    return Added::Undecryptable;
                }
                if o.parts.iter().any(|p| p.index == *index) {
                    return Added::Held;
                }
                o.take(vec![part], &tags);
                // whoever has brought more of it than its owner takes it over, account or link: so
                // nobody gets another device's setup into their own share, where they can push it
                // out, without bringing most of it
                let (new, old) = (a.from, o.owner);
                if new != old && o.brought(new) > o.brought(old) && !full && (!new.bound() || old.bound() || !accounts_full) {
                    o.owner = new;
                }
                self.finish(key, a.slot0)
            }
            FragmentPart::Next { index, .. } => {
                let key = (f.object_id, f.obj, a.from);
                match self.objects.get(&key) {
                    Some(o) => {
                        if o.parts.len() >= FRAGMENTS_UNCHECKED_MAX || o.parts.iter().filter(|p| p.index == *index).count() >= HELD_FRAGMENTS_PER_INDEX {
                            return Added::NoRoom;
                        }
                    }
                    None => {
                        if !self.make_room(of_invites(f.obj), a.from, rng) {
                            return Added::NoRoom;
                        }
                    }
                }
                let o = self.objects.entry(key).or_insert_with(|| Object { owner: a.from, ..Object::default() });
                o.take(vec![part], &tags);
                Added::Held
            }
        }
    }

    /// The first fragment of an object is here: of what came before, one fragment for each index
    /// stays, the first that fits the list.
    fn check(&mut self, first: First, obj: u8, id: [u8; 8], part: Part, slot0: [u8; 8], rng: &mut dyn CryptoRng) -> Added {
        let before: Vec<Key> = self.unchecked(obj, &id).map(|(k, _)| *k).collect();
        self.made_room |= !before.is_empty();
        // each part with the tags that its object came under
        type Tags = Vec<([u8; 8], u64)>;
        let mut all: Vec<(Part, Tags)> = Vec::new();
        for k in before {
            if let Some(o) = self.objects.remove(&k) {
                let tags = o.tags;
                all.extend(o.parts.into_iter().map(|p| (p, tags.clone())));
            }
        }
        all.sort_by_key(|(p, _)| p.n);
        let n = part.n;
        let mut o = Object::default();
        let mut here = BTreeSet::new();
        for (p, tags) in all {
            if first.fits(obj, p.index, p.data()) && here.insert(p.index) {
                o.take(vec![p], &tags);
            } else {
                self.gone.push(p.hash);
            }
        }
        o.take(vec![part], &[(slot0, n)]);
        // the parts are in the order of arrival, so the first of the best wins a tie
        let mut owner = Bringer::Unknown;
        for p in &o.parts {
            if o.brought(p.by) > o.brought(owner) {
                owner = p.by;
            }
        }
        o.owner = owner;
        let whole = o.parts.len() == first.count();
        o.first = Some(first);
        // complete at once: it takes no place, and nothing is drawn for it
        if !whole && !self.make_room(of_invites(obj), owner, rng) {
            self.gone.extend(o.parts.iter().map(|p| p.hash));
            return Added::NoRoom;
        }
        let key = (id, obj, Bringer::Unknown);
        self.objects.insert(key, o);
        self.finish(key, slot0)
    }

    /// Puts a checked object together if all of it is here.
    fn finish(&mut self, key: Key, last: [u8; 8]) -> Added {
        if self.objects.get(&key).is_none_or(|o| o.first.as_ref().is_none_or(|f| o.parts.len() < f.count())) {
            return Added::Held;
        }
        let Some((o, first)) = self.objects.remove(&key).and_then(|mut o| o.first.take().map(|f| (o, f))) else { return Added::Held };
        self.made_room = true;
        let acked = o.acked(last);
        let envelopes = o.parts.iter().map(|p| p.hash).collect();
        let mut parts = o.parts;
        parts.sort_by_key(|p| p.index);
        let mut object = Vec::with_capacity(first.total_len + FRAGMENT_DATA_LEN);
        for p in &parts {
            let from = if p.index == 0 { ENVELOPE_LEN - FRAGMENT_FIRST_LEN + FRAGMENT_HASH_LEN * first.list.len() } else { ENVELOPE_LEN - FRAGMENT_DATA_LEN };
            object.extend_from_slice(&p.env[from..]);
        }
        let zero = object.get(first.total_len..).is_some_and(|s| s.iter().all(|b| *b == 0));
        object.truncate(first.total_len);
        Added::Complete(Box::new(Done { obj: key.1, object_id: key.0, object: zero.then_some(object), acked, envelopes }))
    }

    /// The objects of one of the two sets of places.
    fn pool(&self, invites: bool) -> impl Iterator<Item = (&Key, &Object)> {
        self.objects.iter().filter(move |((_, obj, _), _)| of_invites(*obj) == invites)
    }

    /// M1b §6.4: whether `from` has as many pending objects as one account or link may.
    fn share_full(&self, invites: bool, from: Bringer) -> bool {
        from != Bringer::Unknown && self.pool(invites).filter(|(_, o)| o.owner == from).count() >= FRAGMENT_OBJECTS_PER_LINK as usize
    }

    /// The pending objects that accounts own, without those of requests.
    fn owned_by_accounts(&self) -> usize {
        self.pool(false).filter(|(_, o)| o.owner.bound()).count()
    }

    /// M1b §6.4: makes room for one more pending object of `from`; `false` if there is none.
    /// With the share of `from` full, one of its own goes. With the places of all accounts taken, one
    /// of the account that owns the most, or of `from` if none owns more. With all places taken, one
    /// that no account owns; among requests and invite bundles, any. Which one is drawn, and one with
    /// twice the fragments is half as likely, up to 16 of them. Any fixed order can be used: whoever
    /// keeps 15 objects that rank above a setup under way pushes it out with one bundle at a time.
    fn make_room(&mut self, invites: bool, from: Bringer, rng: &mut dyn CryptoRng) -> bool {
        let own = self.share_full(invites, from);
        let accounts_full = !invites && from.bound() && self.owned_by_accounts() >= FRAGMENT_OBJECTS_ACCOUNTS as usize;
        let max = if invites { FRAGMENT_OBJECTS_INVITES } else { FRAGMENT_OBJECTS_MAX };
        if !own && !accounts_full && self.pool(invites).count() < max as usize {
            return true;
        }
        let mut owned: BTreeMap<Bringer, usize> = BTreeMap::new();
        for (_, o) in self.pool(invites).filter(|(_, o)| o.owner.bound()) {
            *owned.entry(o.owner).or_default() += 1;
        }
        let of = |b: &Bringer| owned.get(b).copied().unwrap_or(0);
        let most = owned.values().copied().max().unwrap_or(0);
        let may_go = |o: &Object| match (own, accounts_full) {
            (true, _) => o.owner == from,
            (_, true) if of(&from) == most => o.owner == from,
            (_, true) => o.owner.bound() && of(&o.owner) == most,
            _ => invites || !o.owner.bound(),
        };
        // 720 720 is a multiple of 1 to 16. A setup that comes over four links is four objects until
        // its first fragment is here: they weigh as much as one with all of their fragments
        let weight = |k: &Key, o: &Object| {
            let n = if o.first.is_some() { o.indices().len() } else { self.unchecked(k.1, &k.0).flat_map(|(_, o)| o.indices()).collect::<BTreeSet<u8>>().len() };
            720_720 / (n as u64).clamp(1, 16)
        };
        let weights: Vec<(Key, u64)> = self.pool(invites).filter(|(_, o)| may_go(o)).map(|(k, o)| (*k, weight(k, o))).collect();
        let sum: u64 = weights.iter().map(|(_, w)| w).sum();
        if sum == 0 {
            return false;
        }
        let mut b = [0u8; 8];
        rng.fill_bytes(&mut b);
        let mut x = u64::from_be_bytes(b) % sum;
        for (k, w) in weights {
            if x < w {
                self.drop_object(&k);
                return true;
            }
            x -= w;
        }
        false
    }

    fn drop_object(&mut self, k: &Key) {
        if let Some(o) = self.objects.remove(k) {
            self.gone.extend(o.parts.iter().map(|p| p.hash));
        }
    }

    /// Objects that got nothing new for 72 h, or whose first fragment came 144 h ago, end.
    pub fn expire(&mut self, now_ms: u64) {
        let over = |t: Option<u64>, limit: core::time::Duration| t.is_some_and(|t| now_ms.saturating_sub(t) > limit.as_millis() as u64);
        let old: Vec<Key> =
            self.objects.iter().filter(|(_, o)| over(o.parts.iter().map(|p| p.at_ms).max(), BUNDLE_MAX_LIFETIME) || over(o.parts.iter().map(|p| p.at_ms).min(), FRAGMENT_OBJECT_LIFE)).map(|(k, _)| *k).collect();
        for k in old {
            self.drop_object(&k);
            self.made_room = true;
        }
    }

    /// What account `from` brought is `to`'s from now on.
    pub fn rename(&mut self, from: &[u8; 32], to: &[u8; 32]) {
        let (from, to) = (Bringer::Account(*from), Bringer::Account(*to));
        for ((id, obj, by), mut o) in core::mem::take(&mut self.objects) {
            let now = |b: Bringer| if b == from { to } else { b };
            o.owner = now(o.owner);
            for p in &mut o.parts {
                p.by = now(p.by);
            }
            match self.objects.entry((id, obj, now(by))) {
                std::collections::btree_map::Entry::Vacant(e) => {
                    e.insert(o);
                }
                std::collections::btree_map::Entry::Occupied(mut e) => {
                    let tags = o.tags;
                    e.get_mut().take(o.parts, &tags);
                }
            }
        }
    }

    /// Each pending object in the order of the draw, and how many of its fragments are held.
    pub fn list(&self) -> Vec<([u8; 8], usize)> {
        self.objects.iter().map(|((id, ..), o)| (*id, o.parts.len())).collect()
    }

    /// Whose the objects with this id are.
    pub fn owners(&self, id: &[u8; 8]) -> Vec<Bringer> {
        self.objects.iter().filter(|((i, ..), _)| i == id).map(|(_, o)| o.owner).collect()
    }

    #[cfg_attr(not(feature = "store"), allow(dead_code))]
    pub fn stored(&self) -> impl Iterator<Item = StoredPart> {
        self.objects.values().flat_map(|o| {
            o.parts.iter().map(|p| {
                let mut tags = Vec::new();
                for ((t, n), c) in o.tags.iter().zip(p.under).filter(|(_, c)| *c > 0) {
                    tags.extend_from_slice(t);
                    tags.extend_from_slice(&n.to_be_bytes());
                    tags.push(c);
                }
                StoredPart { hash: p.hash, env: p.env.clone(), n: p.n, at_ms: p.at_ms, tags }
            })
        })
    }

    /// The pending objects from their stored fragments. Who brought what isn't stored, so what
    /// several brought of an unchecked one is one object now, which is nobody's.
    #[cfg_attr(not(feature = "store"), allow(dead_code))]
    pub fn from_stored(mut rows: Vec<StoredPart>) -> Result<Self, SessionError> {
        rows.sort_by_key(|r| r.n);
        let mut p = Self::default();
        for r in rows {
            let Ok(Envelope::Fragment(f)) = Envelope::decode(&r.env[..]) else { return Err(SessionError::Malformed) };
            if !r.tags.len().is_multiple_of(STORED_TAG) || r.tags.len() > STORED_TAG * FRAGMENT_TAGS_MAX {
                return Err(SessionError::Malformed);
            }
            let mut under = [0; FRAGMENT_TAGS_MAX];
            let mut tags = Vec::new();
            for (t, c) in r.tags.chunks(STORED_TAG).zip(&mut under) {
                let (mut tag, mut n) = ([0; 8], [0; 8]);
                tag.copy_from_slice(&t[..8]);
                n.copy_from_slice(&t[8..16]);
                tags.push((tag, u64::from_be_bytes(n)));
                *c = t[16];
                p.next = p.next.max(u64::from_be_bytes(n).saturating_add(1));
            }
            p.next = p.next.max(r.n.saturating_add(1));
            let o = p.objects.entry((f.object_id, f.obj, Bringer::Unknown)).or_default();
            if let FragmentPart::First { total_len, list, .. } = &f.part {
                o.first = Some(First { total_len: usize::from(*total_len), list: list.clone() });
            }
            o.take(vec![Part { index: f.index(), env: r.env, hash: r.hash, by: Bringer::Unknown, n: r.n, at_ms: r.at_ms, under }], &tags);
        }
        Ok(p)
    }
}
