//! M4 §15.15, decision 2: the postage of bundles that went out without it first ("send first,
//! stamp later") is minted when no bundle that was never sent is still waiting for its own.
//!
//! Nobody acknowledges a content chunk, so 20 s after an identity went to a new contact all of its
//! about 65 chunks are stamped, though the contact has them. That minting ran beside the postage
//! of whatever the user did next: a second contact request took 15 to 17 s instead of 3 (issue #1,
//! 7972878992, cause A; orch's ruling 7972913017). Now a late stamp waits for the first postage of
//! others, but never longer than [`LATE_STAMP_WAIT`], so a device that keeps sending still stamps
//! in the end. The postage is the same; only its time changes.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long a late stamp waits at most, from the moment it is due (not an HLD §17 constant).
pub(crate) const LATE_STAMP_WAIT: Duration = Duration::from_secs(60);

/// The outbox row and the id of its bundle.
type Row = (i64, [u8; 16]);

#[derive(Default)]
struct State {
    /// First postages being minted or queued for it.
    first: usize,
    /// The late stamps, each with the time it stops waiting, in the order they came due.
    queue: VecDeque<(Row, Instant)>,
    /// Whether a [`Worker`] is at the queue: one at a time, since each stamp takes every core.
    worker: bool,
}

/// The late stamps of one engine, and how many first postages they give way to.
#[derive(Default)]
pub(crate) struct LateStamps {
    state: Mutex<State>,
    changed: Condvar,
}

impl LateStamps {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `n` first postages are to be minted: late stamps wait until each is reported done
    /// ([`FirstPostage::one_done`]) or the value is dropped.
    pub(crate) fn first_postage(self: &Arc<Self>, n: usize) -> FirstPostage {
        self.state().first += n;
        FirstPostage { late: self.clone(), n }
    }

    /// Whether no first postage is being minted or queued.
    pub(crate) fn idle(&self) -> bool {
        self.state().first == 0
    }

    /// How many first postages are open.
    #[cfg(test)]
    pub(crate) fn open(&self) -> usize {
        self.state().first
    }

    /// Queues `rows`, due at `now`. Returns the worker to run, unless one is at work already.
    pub(crate) fn push(self: &Arc<Self>, rows: impl IntoIterator<Item = Row>, now: Instant) -> Option<Worker> {
        let mut st = self.state();
        st.queue.extend(rows.into_iter().map(|r| (r, now + LATE_STAMP_WAIT)));
        if st.queue.is_empty() || std::mem::replace(&mut st.worker, true) {
            return None;
        }
        Some(Worker { late: self.clone(), at_work: true })
    }
}

/// First postages still to be minted; what is left of them is taken off when it is dropped.
pub(crate) struct FirstPostage {
    late: Arc<LateStamps>,
    n: usize,
}

impl FirstPostage {
    pub(crate) fn one_done(&mut self) {
        self.take(1);
    }

    fn take(&mut self, n: usize) {
        let n = n.min(self.n);
        self.n -= n;
        let mut st = self.late.state();
        st.first -= n;
        if st.first == 0 {
            self.late.changed.notify_all();
        }
    }
}

impl Drop for FirstPostage {
    fn drop(&mut self) {
        self.take(self.n);
    }
}

/// Yields the late stamps in order, each when it may be minted; blocks while one has to wait. It
/// ends when the queue is empty.
pub(crate) struct Worker {
    late: Arc<LateStamps>,
    at_work: bool,
}

impl Iterator for Worker {
    type Item = Row;

    fn next(&mut self) -> Option<Row> {
        let late = self.late.clone();
        let mut st = late.state();
        loop {
            let Some(&(row, until)) = st.queue.front() else {
                // under the same lock as `push`, so no row is left behind without a worker
                st.worker = false;
                self.at_work = false;
                return None;
            };
            let left = until.saturating_duration_since(Instant::now());
            if st.first == 0 || left.is_zero() {
                st.queue.pop_front();
                return Some(row);
            }
            st = late.changed.wait_timeout(st, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

impl Drop for Worker {
    /// A worker that stopped early (the engine is gone) leaves the queue to the next one.
    fn drop(&mut self) {
        if self.at_work {
            self.late.state().worker = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn row(i: i64) -> Row {
        (i, [i as u8; 16])
    }

    fn run(w: Worker) -> mpsc::Receiver<i64> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for (r, _) in w {
                let _ = tx.send(r);
            }
        });
        rx
    }

    /// The late stamps wait for every first postage, then come in the order they were due. A
    /// first postage that begins between two of them holds the rest back again.
    #[test]
    fn late_stamps_wait_for_first_postages() {
        let late: Arc<LateStamps> = Arc::default();
        let mut first = late.first_postage(2);
        let rx = run(late.push([row(1), row(2)], Instant::now()).unwrap());
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err(), "two first postages are open");
        first.one_done();
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err(), "one is still open");
        first.one_done();
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(1));
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(2));
        assert!(rx.recv().is_err(), "the queue is empty: the worker ends");

        // the worker itself, without a thread: it is asked between two stamps
        let mut w = late.push([row(3), row(4)], Instant::now()).expect("the first worker has ended");
        assert_eq!(w.next(), Some(row(3)));
        let first = late.first_postage(1);
        let rx = run(w);
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err(), "a new first postage goes before row 4");
        drop(first);
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(4), "a job that ended early lets it go too");
    }

    /// The bound: a stamp that has waited its time is minted beside a first postage.
    #[test]
    fn a_late_stamp_waits_no_longer_than_its_bound() {
        let late: Arc<LateStamps> = Arc::default();
        let _first = late.first_postage(1);
        let now = Instant::now();
        let Some(long_ago) = now.checked_sub(LATE_STAMP_WAIT) else { return };
        let mut w = late.push([row(1)], long_ago).unwrap();
        assert!(late.push([row(2)], now + Duration::from_millis(200) - LATE_STAMP_WAIT).is_none(), "one worker at a time");
        assert_eq!(w.next(), Some(row(1)), "it is past its bound");
        assert!(now.elapsed() < Duration::from_millis(200));
        assert_eq!(w.next(), Some(row(2)));
        assert!(now.elapsed() >= Duration::from_millis(200), "row 2 waited until its own bound");
    }

    /// Rows are never left without a worker: not after one ended, nor after one stopped early.
    #[test]
    fn a_new_worker_takes_over_what_a_stopped_one_left() {
        let late: Arc<LateStamps> = Arc::default();
        assert!(late.push([], Instant::now()).is_none(), "nothing to do");
        let mut w = late.push([row(1), row(2)], Instant::now()).unwrap();
        assert_eq!(w.next(), Some(row(1)));
        drop(w);
        let w = late.push([row(3)], Instant::now()).expect("the old worker is gone");
        assert_eq!(w.map(|r| r.0).collect::<Vec<_>>(), vec![2, 3]);
        assert!(late.push([row(4)], Instant::now()).is_some(), "an ended worker is replaced");
    }
}
