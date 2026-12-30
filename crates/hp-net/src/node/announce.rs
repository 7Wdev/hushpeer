//! What an anchor announces, and in which order (M4 §6.1).
//!
//! One announcement takes about 3 s on the real DHT. One after another, the last of a new client's 64
//! tags was found after 4 minutes, and a full anchor's round took two hours, though one is due every
//! `RELAY_ANNOUNCE`. So there is one queue for all, and [`AT_ONCE`] are under way.
//!
//! - **What is new goes first,** and the clients take turns, so that nobody waits for one with many
//!   tags. While a repeat is due too, one in [`REPEAT_EVERY`] is one all the same: a client that
//!   changes its tags all the time could otherwise keep the others' from being announced again, until
//!   the DHT forgets them.
//! - **The repeats of a round start one each [`REPEAT_GAP`],** a large round's in [`SPREAD_MAX`] all the
//!   same. Nobody waits for them, and each writes to some 150 addresses, for each of which a home router
//!   keeps an entry for a while (`docs/spikes/dht-load.md`).
//! - **Those announced longest ago go first,** so that none waits much longer than `RELAY_ANNOUNCE`: the
//!   DHT forgets an address after some 30 min. Those of the same [`MIXED`] go by infohash, or each round
//!   would tell anew which tags came together, and so are one client's.
//! - **A round begins once the one before is through.** What is new later isn't part of it, so nobody
//!   can put the next round off with it.
//! - What is given up before its turn isn't announced.

use super::*;
use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard};

/// How many announcements are under way at once.
pub(super) const AT_ONCE: usize = 16;
/// While new ones and repeats wait, every so many of those that start is a repeat.
const REPEAT_EVERY: u8 = 4;
/// From one repeat's start to the next one's, and how long a round's may take in all, less than
/// `RELAY_ANNOUNCE`; so many start at once at its beginning.
const REPEAT_GAP: Duration = Duration::from_secs(2);
const SPREAD_MAX: Duration = Duration::from_secs(15 * 60);
const SPREAD_FIRST: usize = 4;
/// Repeats whose last announcements lie in the same stretch of this length are mixed.
const MIXED: Duration = Duration::from_secs(3 * 60);
/// Longer than any announcement took (15.7 s): one that never ends would keep its place, and the next
/// round from beginning.
const GIVEN_UP: Duration = Duration::from_secs(60);

type Ih = [u8; 20];

#[derive(Default)]
struct Queue {
    /// What wasn't announced yet, by client; the first one's turn is next.
    new: VecDeque<(NodeId, VecDeque<Ih>)>,
    /// What was announced before and is to be once more in this round.
    repeats: VecDeque<Ih>,
    /// When it began (`now_ms`), and with how many repeats.
    began_ms: u64,
    began_with: usize,
    /// All that this round has not announced yet: the repeats, and what was new when it began.
    round: BTreeSet<Ih>,
    under_way: Vec<Ih>,
    /// When each was announced last (`now_ms`).
    last: BTreeMap<Ih, u64>,
    /// The tasks that announce, `AT_ONCE` at most.
    tasks: usize,
    /// How many new ones started since the last repeat, while one was due.
    since_repeat: u8,
    /// The mapped port, if any, as the last tick knew it.
    port: Option<u16>,
}

impl Queue {
    /// How many repeats may start now.
    fn due(&self) -> usize {
        let spread = (REPEAT_GAP.as_millis() as usize * self.began_with).clamp(1, SPREAD_MAX.as_millis() as usize);
        let passed = (now_ms().saturating_sub(self.began_ms) as usize).min(spread);
        let by_now = SPREAD_FIRST + self.began_with * passed / spread;
        self.repeats.len().saturating_sub(self.began_with.saturating_sub(by_now))
    }

    /// How many may start now, for all that `AT_ONCE` says.
    fn ready(&self) -> usize {
        self.due() + self.new.iter().map(|(_, v)| v.len()).sum::<usize>()
    }

    fn next_new(&mut self) -> Option<Ih> {
        let (client, mut v) = self.new.pop_front()?;
        let ih = v.pop_front();
        if !v.is_empty() {
            self.new.push_back((client, v));
        }
        ih
    }

    fn next(&mut self) -> Option<Ih> {
        let due = self.due() > 0;
        let repeat = due && (self.new.is_empty() || self.since_repeat + 1 >= REPEAT_EVERY);
        self.since_repeat = if repeat || !due { 0 } else { self.since_repeat + 1 };
        let ih = if repeat { self.repeats.pop_front() } else { self.next_new() }?;
        self.under_way.push(ih);
        self.last.insert(ih, now_ms());
        Some(ih)
    }
}

/// The queue. When its node ends, what waits is dropped.
#[derive(Default)]
pub(super) struct Announcer(Arc<Mutex<Queue>>);

impl Drop for Announcer {
    fn drop(&mut self) {
        self.keep(|_| false);
    }
}

fn lock(q: &Mutex<Queue>) -> MutexGuard<'_, Queue> {
    q.lock().unwrap_or_else(|p| p.into_inner())
}

impl Announcer {
    /// Whether the last round is not through yet.
    pub(super) fn round_runs(&self) -> bool {
        !lock(&self.0).round.is_empty()
    }

    /// Only what `f` says still waits.
    pub(super) fn keep(&self, f: impl Fn(&Ih) -> bool) {
        let mut q = lock(&self.0);
        q.repeats.retain(&f);
        q.round.retain(&f);
        q.last.retain(|ih, _| f(ih));
        q.new.iter_mut().for_each(|(_, v)| v.retain(&f));
        q.new.retain(|(_, v)| !v.is_empty());
    }

    /// These are new; each with the client it is for.
    pub(super) fn add(&self, new: impl Iterator<Item = (Ih, NodeId)>) {
        let mut q = lock(&self.0);
        for (ih, client) in new.filter(|(ih, _)| !q.under_way.contains(ih)).collect::<Vec<_>>() {
            match q.new.iter_mut().find(|(c, _)| *c == client) {
                Some((_, v)) => v.push_back(ih),
                None => q.new.push_back((client, VecDeque::from([ih]))),
            }
        }
    }

    /// A round: all of these once more, but for what waits or is under way anyway.
    pub(super) fn round(&self, all: impl Iterator<Item = Ih>) {
        let mut q = lock(&self.0);
        let anyway: BTreeSet<Ih> = q.new.iter().flat_map(|(_, v)| v).chain(&q.under_way).copied().collect();
        q.round = all.collect();
        let mut repeats: Vec<Ih> = q.round.difference(&anyway).copied().collect();
        // stable: by infohash within a stretch
        repeats.sort_by_key(|ih| q.last.get(ih).map_or(0, |at| at / MIXED.as_millis() as u64));
        q.repeats = repeats.into();
        (q.began_ms, q.began_with) = (now_ms(), q.repeats.len());
    }

    /// Starts as many as may be under way; called on every tick, since repeats become due by the time.
    pub(super) fn run<D: DhtApi>(&self, dht: &D, port: Option<u16>) {
        let more = {
            let mut q = lock(&self.0);
            q.port = port;
            // nothing to count for as long as all places are taken
            if q.tasks == AT_ONCE {
                return;
            }
            let more = q.ready().min(AT_ONCE - q.tasks);
            q.tasks += more;
            more
        };
        for _ in 0..more {
            let (dht, q) = (dht.clone(), self.0.clone());
            tokio::spawn(async move {
                loop {
                    let (ih, port) = {
                        let mut q = lock(&q);
                        let Some(ih) = q.next() else {
                            q.tasks -= 1;
                            return;
                        };
                        (ih, q.port)
                    };
                    let _ = tokio::time::timeout(GIVEN_UP, dht.announce(ih, port)).await;
                    let mut q = lock(&q);
                    q.under_way.retain(|x| *x != ih);
                    q.round.remove(&ih);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests;
