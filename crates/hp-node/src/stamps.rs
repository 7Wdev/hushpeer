//! Whose postage is minted next (orch's ruling, 2026-12-31).
//!
//! A stamp takes every core, so this device mints one at a time. Until 2026-12-31 each step's bundles had a
//! task of their own, and tasks that overlapped shared the processor: a user's first message after a restore
//! went at a half to a third of the speed beside the notices to all contacts. Now all stamps wait in one
//! queue, by [`Rank`]. A stamp that runs is not stopped, so what the user writes loses one stamp's time at
//! most.
//!
//! **Nobody waits for ever.** A rank that had no turn for [`TURN_AT_LATEST`] while others went before it gets
//! one stamp, and waits again. One, not all that it has: 32 notices at once would hold up the next message
//! for 12 s on a slow phone.
//!
//! **What somebody else causes can't hold up the user.** A contact request costs its sender little, and this
//! device answers with dozens of stamps. So those have a rank below what the user does, and in it the accounts
//! take turns, one stamp each: one that floods doesn't hold up an honest one either.
//!
//! **Late stamps** (M4 §15.15, decision 2: the postage of what went out without it first) come last. Nobody
//! acknowledges a content chunk, so 20 s after an identity went to a new contact its chunks are stamped,
//! though the contact has them; beside the next request that made it take 15 to 17 s instead of 3 (issue #1,
//! 7972878992, cause A). They also wait while a request is on its way through the engine ([`Hold`]).

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long a rank waits at most for one stamp while others go before it (not an HLD §17 constant).
pub(crate) const TURN_AT_LATEST: Duration = Duration::from_secs(60);

/// Who goes first, the first one first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Rank {
    /// This end's value of a link, to a contact or to whom the user asked: bundles without postage wait for it.
    Binding,
    /// What the user writes, with the setup it needs; the user's own request; a revocation, to the own devices
    /// and the mailboxes.
    User,
    /// What somebody else causes: the answer to a request, this device's papers for a newcomer, what is built
    /// again for a contact under its new key set, the user's texts that go again because a contact dropped a
    /// device, and a second link value to one account within a minute.
    Newcomer,
    /// A revocation, to the contacts.
    Revocation,
    /// The own other devices, receipts, a new manifest or key set to the contacts, the mailboxes.
    Soon,
    /// A restore's notices, an identity that goes again.
    Upkeep,
    /// The backup, for the mailboxes. After a restore they hold the one that it was made from.
    Backup,
    /// What went out without postage, and gets it later.
    Late,
}

const RANKS: usize = Rank::Late as usize + 1;

/// One bundle that needs a stamp.
pub(crate) struct Entry<T> {
    pub(crate) rank: Rank,
    /// The account that it goes to.
    pub(crate) who: Option<[u8; 32]>,
    /// A setup, a manifest or a notice without which `who` can't read what comes after it: it goes no later
    /// than that.
    pub(crate) needed: bool,
    pub(crate) job: T,
}

/// One rank's stamps, in the order they came.
struct Line<T> {
    waiting: VecDeque<Entry<T>>,
    /// Since when it has had no turn, while something waits.
    since: Option<Instant>,
}

impl<T> Line<T> {
    fn take_out(&mut self, f: impl Fn(&Entry<T>) -> bool) -> Vec<Entry<T>> {
        if !self.waiting.iter().any(&f) {
            return Vec::new();
        }
        let (out, stay): (Vec<_>, VecDeque<_>) = std::mem::take(&mut self.waiting).into_iter().fold((Vec::new(), VecDeque::new()), |(mut o, mut s), e| {
            if f(&e) {
                o.push(e);
            } else {
                s.push_back(e);
            }
            (o, s)
        });
        self.waiting = stay;
        if self.waiting.is_empty() {
            self.since = None;
        }
        out
    }
}

/// What [`Order::next`] says.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Next<T> {
    Job(T),
    /// Only late stamps are left, and something holds them for so long at most.
    Wait(Duration),
    Empty,
}

/// The queue itself: no clock, no thread.
pub(crate) struct Order<T> {
    lines: [Line<T>; RANKS],
    /// When each newcomer had its last turn, by a number that grows. Forgotten when none waits.
    turns: BTreeMap<[u8; 32], u64>,
    turn: u64,
}

impl<T> Default for Order<T> {
    fn default() -> Self {
        Self { lines: std::array::from_fn(|_| Line { waiting: VecDeque::new(), since: None }), turns: BTreeMap::new(), turn: 0 }
    }
}

impl<T> Order<T> {
    pub(crate) fn push(&mut self, e: Entry<T>, now: Instant) {
        let at = e.rank as usize;
        let mut before = Vec::new();
        if e.who.is_some() && !e.needed && e.rank <= Rank::Newcomer {
            for l in &mut self.lines[at + 1..] {
                before.extend(l.take_out(|x| x.needed && x.who == e.who));
            }
        }
        let l = &mut self.lines[at];
        l.waiting.extend(before);
        l.waiting.push_back(e);
        l.since.get_or_insert(now);
    }

    /// Takes out all that `f` finds something for: they need no stamp any more, so no turn either.
    fn free<N>(&mut self, f: impl Fn(&T) -> Option<N>) -> Vec<(T, N)> {
        let mut out = Vec::new();
        for l in &mut self.lines {
            for e in std::mem::take(&mut l.waiting) {
                match f(&e.job) {
                    Some(n) => out.push((e.job, n)),
                    None => l.waiting.push_back(e),
                }
            }
            if l.waiting.is_empty() {
                l.since = None;
            }
        }
        out
    }

    /// The next stamp. `held`: late stamps wait for something that isn't here yet.
    pub(crate) fn next(&mut self, held: bool, now: Instant) -> Next<T> {
        let waits = |l: &Line<T>| l.since.map(|t| now.saturating_duration_since(t));
        let Some(first) = self.lines.iter().position(|l| !l.waiting.is_empty()) else { return Next::Empty };
        // of those that waited too long, the one that waited longest
        let over = (first + 1..RANKS).filter_map(|i| waits(&self.lines[i]).filter(|w| *w >= TURN_AT_LATEST).map(|w| (w, i))).max_by_key(|(w, i)| (*w, std::cmp::Reverse(*i)));
        let at = over.map_or(first, |(_, i)| i);
        if at == Rank::Late as usize && held {
            let waited = waits(&self.lines[at]).unwrap_or_default();
            if waited < TURN_AT_LATEST {
                return Next::Wait(TURN_AT_LATEST - waited);
            }
        }
        let place = if at == Rank::Newcomer as usize { self.whose_turn() } else { 0 };
        let l = &mut self.lines[at];
        let e = l.waiting.remove(place);
        l.since = (!l.waiting.is_empty()).then_some(now);
        if at == Rank::Newcomer as usize && self.lines[at].waiting.is_empty() {
            self.turns.clear();
        }
        e.map_or(Next::Empty, |e| Next::Job(e.job))
    }

    /// The place of the newcomer's stamp whose account had its last turn longest ago.
    fn whose_turn(&mut self) -> usize {
        let l = &self.lines[Rank::Newcomer as usize].waiting;
        let last = |e: &Entry<T>| e.who.and_then(|w| self.turns.get(&w).copied()).unwrap_or(0);
        let place = l.iter().enumerate().min_by_key(|(i, e)| (last(e), *i)).map_or(0, |(i, _)| i);
        if let Some(w) = l.get(place).and_then(|e| e.who) {
            self.turn += 1;
            self.turns.insert(w, self.turn);
        }
        place
    }

    /// The one that comes next, if nothing else comes meanwhile and nobody has waited too long.
    pub(crate) fn peek(&self) -> Option<&T> {
        let l = self.lines.iter().find(|l| !l.waiting.is_empty())?;
        l.waiting.front().map(|e| &e.job)
    }

    /// How many wait that were never sent: all but the late stamps.
    fn first(&self) -> usize {
        self.lines[..Rank::Late as usize].iter().map(|l| l.waiting.len()).sum()
    }
}

struct State<T> {
    order: Order<T>,
    /// Stamps being minted that are no late ones, and requests on their way through the engine.
    held: usize,
    /// Whether a [`Worker`] is at the queue: one at a time, since each stamp takes every core.
    worker: bool,
}

/// The stamps of one engine.
pub(crate) struct Stamps<T> {
    state: Mutex<State<T>>,
    changed: Condvar,
}

impl<T> Default for Stamps<T> {
    fn default() -> Self {
        Self { state: Mutex::new(State { order: Order::default(), held: 0, worker: false }), changed: Condvar::new() }
    }
}

impl<T> Stamps<T> {
    fn state(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Queues them. Returns the worker to run, unless one is at work already.
    pub(crate) fn push(self: &Arc<Self>, entries: impl IntoIterator<Item = Entry<T>>, now: Instant) -> Option<Worker<T>> {
        let mut st = self.state();
        let mut any = false;
        for e in entries {
            st.order.push(e, now);
            any = true;
        }
        self.changed.notify_all();
        if !any || std::mem::replace(&mut st.worker, true) {
            return None;
        }
        Some(Worker { stamps: self.clone(), at_work: true })
    }

    /// Gives `f` what waits for account `who`, one after another, until it says that it has done its work.
    pub(crate) fn with_waiting(&self, who: &[u8; 32], f: impl FnMut(&mut T) -> bool) -> bool {
        let mut st = self.state();
        st.order.lines.iter_mut().flat_map(|l| l.waiting.iter_mut()).filter(|e| e.who.as_ref() == Some(who)).map(|e| &mut e.job).any(f)
    }

    /// Late stamps wait until the value is dropped: something that goes before them is about to come.
    pub(crate) fn hold(self: &Arc<Self>) -> Hold<T> {
        self.state().held += 1;
        Hold(self.clone())
    }

    /// Whether nothing is being minted, queued or about to come, but late stamps.
    pub(crate) fn idle(&self) -> bool {
        self.open() == 0
    }

    /// Whether nothing is being minted, waits or is about to come.
    #[cfg(test)]
    pub(crate) fn done(&self) -> bool {
        let st = self.state();
        !st.worker && st.held == 0
    }

    /// How many wait in the queue; what is about to come doesn't count.
    #[cfg(test)]
    pub(crate) fn waiting(&self) -> usize {
        self.state().order.first()
    }

    pub(crate) fn open(&self) -> usize {
        let st = self.state();
        st.held + st.order.first()
    }
}

/// See [`Stamps::hold`].
pub(crate) struct Hold<T>(Arc<Stamps<T>>);

impl<T> Drop for Hold<T> {
    fn drop(&mut self) {
        self.0.state().held -= 1;
        self.0.changed.notify_all();
    }
}

/// Gives out the stamps, one at a time: the next one is chosen when it is asked for. It ends when the queue
/// is empty.
pub(crate) struct Worker<T> {
    stamps: Arc<Stamps<T>>,
    at_work: bool,
}

impl<T> Worker<T> {
    /// All that `f` finds something for, out of the queue: they need no stamp any more.
    pub(crate) fn free<N>(&self, f: impl Fn(&T) -> Option<N>) -> Vec<(T, N)> {
        self.stamps.state().order.free(f)
    }

    /// The next stamp, and what `next` makes of the one that would follow it now.
    pub(crate) fn take<N>(&mut self, next: impl Fn(&T) -> Option<N>) -> Option<(T, Option<N>)> {
        let stamps = self.stamps.clone();
        let mut st = stamps.state();
        loop {
            let held = st.held > 0;
            match st.order.next(held, Instant::now()) {
                Next::Job(job) => {
                    let n = st.order.peek().and_then(&next);
                    return Some((job, n));
                }
                Next::Wait(left) => st = stamps.changed.wait_timeout(st, left).unwrap_or_else(PoisonError::into_inner).0,
                Next::Empty => {
                    // under the same lock as `push`, so nothing is left behind without a worker
                    st.worker = false;
                    self.at_work = false;
                    return None;
                }
            }
        }
    }
}

impl<T> Drop for Worker<T> {
    /// A worker that stopped early (the engine is gone) leaves the queue to the next one.
    fn drop(&mut self) {
        if self.at_work {
            self.stamps.state().worker = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One stamp on the slow end of the 2018 phones.
    const STAMP: Duration = Duration::from_millis(385);

    fn entry<T>(rank: Rank, who: u8, job: T) -> Entry<T> {
        Entry { rank, who: Some([who; 32]), needed: false, job }
    }

    /// A phone that mints: its queue, and its clock.
    struct Phone {
        order: Order<&'static str>,
        now: Instant,
    }

    impl Phone {
        fn new() -> Self {
            Self { order: Order::default(), now: Instant::now() }
        }
        fn put(&mut self, n: usize, rank: Rank, who: u8, what: &'static str) {
            for _ in 0..n {
                self.order.push(entry(rank, who, what), self.now);
            }
        }
        /// Mints one stamp.
        fn stamp(&mut self) -> Option<&'static str> {
            let j = self.order.next(false, self.now);
            self.now += STAMP;
            if let Next::Job(j) = j { Some(j) } else { None }
        }
        fn stamps(&mut self, n: usize) -> Vec<&'static str> {
            (0..n).filter_map(|_| self.stamp()).collect()
        }
    }

    /// A message beside the notices to 1 250 contacts is as fast as alone, but for the stamp that runs.
    #[test]
    fn a_message_goes_ahead_of_the_notices() {
        let mut p = Phone::new();
        p.put(1_250, Rank::Upkeep, 1, "notice");
        assert_eq!(p.stamps(20), ["notice"; 20]);
        // while the next one runs, the user writes
        assert_eq!(p.stamp(), Some("notice"));
        p.put(22, Rank::User, 2, "message");
        assert_eq!(p.stamps(22), ["message"; 22]);
        assert_eq!(p.stamp(), Some("notice"));
    }

    /// Somebody writes without a pause: the notices still come to an end, one in `TURN_AT_LATEST` each, and
    /// never two together.
    #[test]
    fn the_notices_end_while_somebody_writes_on() {
        let mut p = Phone::new();
        p.put(20, Rank::Upkeep, 1, "notice");
        p.put(1, Rank::User, 2, "message");
        let (mut left, mut since) = (20, 0);
        let began = p.now;
        while left > 0 {
            assert!(p.now - began < TURN_AT_LATEST * 21, "{left} are left");
            p.put(1, Rank::User, 2, "message");
            if p.stamp() == Some("notice") {
                assert!(since >= 150, "only {since} stamps of the user's before it");
                (left, since) = (left - 1, 0);
            } else {
                since += 1;
            }
        }
    }

    /// Fifty strangers ask at once, and each is owed 70 stamps. What the user writes doesn't wait for them.
    #[test]
    fn strangers_requests_do_not_hold_up_the_user() {
        let mut p = Phone::new();
        for who in 0..50 {
            p.put(70, Rank::Newcomer, 10 + who, "papers");
        }
        assert_eq!(p.stamp(), Some("papers"));
        p.put(22, Rank::User, 2, "message");
        assert_eq!(p.stamps(22), ["message"; 22]);
    }

    /// Two newcomers, one of them flooding: they take turns, so the honest one has its 70 after 140 stamps.
    #[test]
    fn a_newcomer_that_floods_does_not_hold_up_another() {
        let mut p = Phone::new();
        p.put(5_000, Rank::Newcomer, 1, "flood");
        assert_eq!(p.stamps(30), ["flood"; 30]);
        p.put(70, Rank::Newcomer, 2, "honest");
        let got = p.stamps(141);
        assert_eq!(got.iter().filter(|x| **x == "honest").count(), 70);
        assert!(got[..140].chunks(2).all(|c| c.contains(&"honest")), "by turns");
        assert_eq!(p.stamp(), Some("flood"), "control: the other one has more");
    }

    /// The ranks in their order, whatever came first; and in one rank, what came first.
    #[test]
    fn the_ranks_go_in_their_order() {
        let mut p = Phone::new();
        for (rank, what) in [(Rank::Late, "late"), (Rank::Backup, "backup"), (Rank::Upkeep, "notice"), (Rank::Soon, "receipt"), (Rank::Revocation, "revocation"), (Rank::Newcomer, "papers"), (Rank::User, "message"), (Rank::Binding, "binding"), (Rank::User, "another")] {
            p.put(1, rank, 1, what);
        }
        assert_eq!(p.stamps(10), ["binding", "message", "another", "papers", "revocation", "receipt", "notice", "backup", "late"]);
    }

    /// Several ranks have waited too long: each gets one stamp, the one that waited longest first, and then
    /// the user goes on.
    #[test]
    fn each_rank_that_waited_gets_one_stamp() {
        let mut p = Phone::new();
        for (rank, what) in [(Rank::Late, "late"), (Rank::Upkeep, "notice"), (Rank::Soon, "receipt")] {
            p.put(5, rank, 1, what);
            p.now += Duration::from_secs(1);
        }
        p.put(500, Rank::User, 2, "message");
        p.now += TURN_AT_LATEST;
        assert_eq!(p.stamps(5), ["late", "notice", "receipt", "message", "message"]);
    }

    /// Late stamps wait for a request that is on its way through the engine, but not longer than others.
    #[test]
    fn late_stamps_wait_for_what_is_about_to_come() {
        let (mut o, now) = (Order::default(), Instant::now());
        o.push(entry(Rank::Late, 1, "late"), now);
        assert_eq!(o.next(true, now), Next::Wait(TURN_AT_LATEST));
        o.push(entry(Rank::Upkeep, 1, "notice"), now);
        assert_eq!(o.next(true, now), Next::Job("notice"), "nothing else does");
        assert_eq!(o.next(true, now + TURN_AT_LATEST), Next::Job("late"));
        assert_eq!(o.next(true, now), Next::Empty);
    }

    /// The setup that a message can't be read without goes no later than the message, though it was queued
    /// for something less urgent. Nothing else of that contact's comes along, and no other contact's setup.
    #[test]
    fn a_message_takes_its_setup_along() {
        for (rank, what) in [(Rank::User, "message"), (Rank::Newcomer, "papers")] {
            let mut p = Phone::new();
            for (who, needed, job) in [(1, true, "other's setup"), (2, false, "receipt"), (2, true, "setup")] {
                p.order.push(Entry { needed, ..entry(Rank::Soon, who, job) }, p.now);
            }
            p.put(1, rank, 2, what);
            assert_eq!(p.stamps(5), ["setup", what, "other's setup", "receipt"]);
        }
        // a receipt doesn't
        let mut p = Phone::new();
        p.order.push(Entry { needed: true, ..entry(Rank::Upkeep, 2, "setup") }, p.now);
        p.put(1, Rank::Revocation, 1, "revocation");
        p.put(1, Rank::Soon, 2, "receipt");
        assert_eq!(p.stamps(3), ["revocation", "receipt", "setup"]);
    }

    /// What needs no stamp any more leaves the queue at once, whatever its place, and takes nobody's turn.
    #[test]
    fn what_needs_no_stamp_any_more_goes_at_once() {
        let mut p = Phone::new();
        p.put(3, Rank::User, 1, "message");
        p.put(2, Rank::Newcomer, 2, "bound now");
        p.put(1, Rank::Newcomer, 3, "papers");
        assert_eq!(p.order.free(|j| (*j == "bound now").then_some(7)), [("bound now", 7); 2]);
        assert!(p.order.free(|j| (*j == "bound now").then_some(7)).is_empty());
        assert_eq!(p.stamps(5), ["message", "message", "message", "papers"]);
    }

    /// One worker at a time. It ends with the queue, and one that stopped early leaves the rest to the next.
    #[test]
    fn one_worker_at_a_time() {
        let stamps: Arc<Stamps<u8>> = Arc::default();
        let now = Instant::now();
        let none = |_: &u8| None::<u8>;
        assert!(stamps.push([], now).is_none(), "nothing to do");
        let mut w = stamps.push([entry(Rank::User, 1, 1), entry(Rank::User, 1, 2)], now).unwrap();
        assert!(stamps.push([entry(Rank::Binding, 1, 3)], now).is_none(), "it is at work");
        assert_eq!(w.take(|x| Some(*x)), Some((3, Some(1))), "and is told of the one after it");
        drop(w);
        assert_eq!(stamps.open(), 2);
        let mut w = stamps.push([entry(Rank::Late, 1, 4)], now).unwrap();
        assert_eq!((w.take(none), w.take(none)), (Some((1, None)), Some((2, None))));
        assert!(stamps.idle(), "a late one doesn't count");
        assert_eq!((w.take(none), w.take(none)), (Some((4, None)), None));
        assert!(stamps.push([entry(Rank::User, 1, 5)], now).is_some());
    }
}
