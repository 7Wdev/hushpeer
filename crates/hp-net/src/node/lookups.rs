//! M4 §6.1, §15.26: the lookups of anchors and holders that this device has under way, and who goes next.
//!
//! Each lookup takes seconds to its end (2.6 to 3 s at the median, 10 s at p95), and its first answer comes
//! after about 0.24 s. Until 2026-12-30 the lookups of one round ran one after another, each to its end, and
//! nobody was dialed before the last one was over. A restore asks for 56 (14 weeks, two tags each, two
//! infohashes each): about 4 min until the backup's holder was dialed.
//!
//! Now they run side by side, and whoever is found is dialed at once. At most [`ALL`] run, and no purpose
//! takes the places of another: a restore's search for its backup has at most [`BACKUP`], what looks for the
//! recipients of messages at most [`SEEK`], so a join always finds some free.

use std::collections::{BTreeSet, VecDeque};

/// Lookups under way at once.
pub(super) const ALL: usize = 32;
/// Of them for a restore's backup.
pub(super) const BACKUP: usize = 12;
/// Of them for messages, out ([`For::Seek`]) and in ([`For::Collect`]).
pub(super) const SEEK: usize = 12;
/// Beside [`ALL`], an anchor's for its clients ([`For::Taken`]).
pub(super) const TAKEN: usize = 16;

type Tag = [u8; 8];
type Infohash = [u8; 20];

/// What a lookup is for. In this order they get a free place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum For {
    /// The relays' swarm of a day: two of them, while this device has too few anchors.
    Relays,
    /// An invite's bundle.
    Join,
    /// What holders keep for this device: at most `COLLECT_BATCH` a minute.
    Collect,
    /// The anchors and holders of a recipient that no link takes.
    Seek,
    /// A restored account's backup.
    Backup,
    /// Anchor: the same as [`For::Seek`], for its clients (§6.1, *Senders*). Nobody's own lookup waits for one.
    Taken,
}

const KINDS: [For; 6] = [For::Relays, For::Join, For::Collect, For::Seek, For::Backup, For::Taken];

/// One lookup: what for, and the infohash.
pub(super) type Lookup = (For, Infohash);

#[derive(Default)]
pub(super) struct Lookups {
    running: BTreeSet<Lookup>,
    /// All that run or wait.
    here: BTreeSet<Lookup>,
    /// By purpose: what is looked up for the first time, and what was looked up before.
    waiting: [[VecDeque<(Tag, Infohash)>; 2]; KINDS.len()],
}

impl Lookups {
    /// `ih` of `tag` is to be looked up, behind what waits already. What is looked up for the first time goes
    /// ahead of what is looked up `again`, so a new message doesn't wait for a thousand old ones. Once is
    /// enough: one that waits or runs isn't taken twice.
    pub fn add(&mut self, what: For, tag: Tag, ih: Infohash, again: bool) {
        if self.here.insert((what, ih)) {
            self.waiting[what as usize][usize::from(again)].push_back((tag, ih));
        }
    }

    /// Only `tags` are still sought for `what`: the others' lookups that wait are dropped, those that run end
    /// by themselves.
    pub fn only(&mut self, what: For, tags: &[Tag]) {
        let w = &mut self.waiting[what as usize];
        if w.iter().any(|w| !w.is_empty()) {
            let (tags, here) = (tags.iter().collect::<BTreeSet<&Tag>>(), &mut self.here);
            w.iter_mut().for_each(|w| w.retain(|(t, ih)| tags.contains(t) || !here.remove(&(what, *ih))));
        }
    }

    fn has_place(&self, what: For) -> bool {
        let runs = |of: &[For]| self.running.iter().filter(|(w, _)| of.contains(w)).count();
        if what == For::Taken {
            return runs(&[For::Taken]) < TAKEN;
        }
        if self.running.len() - runs(&[For::Taken]) >= ALL {
            return false;
        }
        match what {
            For::Relays | For::Join | For::Taken => true,
            For::Collect | For::Seek => runs(&[For::Collect, For::Seek]) < SEEK,
            For::Backup => runs(&[For::Backup]) < BACKUP,
        }
    }

    /// The next lookup to start, if there is a place: call it until it gives none.
    pub fn next(&mut self) -> Option<Lookup> {
        let what = KINDS.into_iter().find(|k| self.waiting[*k as usize].iter().any(|w| !w.is_empty()) && self.has_place(*k))?;
        let (_, ih) = self.waiting[what as usize].iter_mut().find_map(VecDeque::pop_front)?;
        self.running.insert((what, ih));
        Some((what, ih))
    }

    /// How many wait for `what`.
    pub fn waits(&self, what: For) -> usize {
        self.waiting[what as usize].iter().map(VecDeque::len).sum()
    }

    /// One for `what` runs or waits.
    pub fn any(&self, what: For) -> bool {
        self.here.iter().any(|(w, _)| *w == what)
    }

    /// `l` has ended.
    pub fn done(&mut self, l: &Lookup) {
        self.running.remove(l);
        self.here.remove(l);
    }
}

#[cfg(test)]
mod tests;
