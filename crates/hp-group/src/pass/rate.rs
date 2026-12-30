//! What others are helped with is counted (spec §3.3; layouts §2.2).

use std::collections::{BTreeMap, VecDeque};

use super::arc::MemberDevice;
use super::params::*;

/// At most `max` in any `window_ms`.
struct Window {
    max: usize,
    window_ms: u64,
    at: VecDeque<u64>,
}

impl Window {
    fn new(max: usize, window_ms: u64) -> Self {
        Self { max, window_ms, at: VecDeque::new() }
    }

    fn drop_old(&mut self, now_ms: u64) {
        while self.at.front().is_some_and(|t| t.saturating_add(self.window_ms) <= now_ms) {
            self.at.pop_front();
        }
    }

    fn has_room(&mut self, now_ms: u64) -> bool {
        self.drop_old(now_ms);
        self.at.len() < self.max
    }
}

struct Writer {
    short: Window,
    day: Window,
    /// The messages of `short`, by `seq`: a message in several envelopes counts once.
    seqs: VecDeque<(u64, u64)>,
}

pub(super) struct Rates {
    writers: BTreeMap<MemberDevice, Writer>,
    blind: Window,
    help: Window,
}

impl Rates {
    pub(super) fn new() -> Self {
        Self { writers: BTreeMap::new(), blind: Window::new(GROUP_BLIND, GROUP_BLIND_MS), help: Window::new(GROUP_HELP_RATE, GROUP_HELP_RATE_MS) }
    }

    /// Whether this envelope of `writer` is still one that others pass on; counted if it is.
    /// `seq` 0 is a control object, and each of those counts (all of them have it).
    pub(super) fn writer(&mut self, writer: MemberDevice, seq: u64, now_ms: u64) -> bool {
        let w = self.writers.entry(writer).or_insert_with(|| Writer {
            short: Window::new(GROUP_RATE, GROUP_RATE_MS),
            day: Window::new(GROUP_RATE_DAY, GROUP_RATE_DAY_MS),
            seqs: VecDeque::new(),
        });
        while w.seqs.front().is_some_and(|(t, _)| t.saturating_add(GROUP_RATE_MS) <= now_ms) {
            w.seqs.pop_front();
        }
        if seq != 0 && w.seqs.iter().any(|(_, s)| *s == seq) {
            return true;
        }
        if !w.short.has_room(now_ms) || !w.day.has_room(now_ms) {
            return false;
        }
        w.short.at.push_back(now_ms);
        w.day.at.push_back(now_ms);
        w.seqs.push_back((now_ms, seq));
        true
    }

    /// The same for one that doesn't open here, of whomever it is.
    pub(super) fn blind(&mut self, now_ms: u64) -> bool {
        let ok = self.blind.has_room(now_ms);
        if ok {
            self.blind.at.push_back(now_ms);
        }
        ok
    }

    /// Whether one more stamp for others fits in this minute.
    pub(super) fn may_help(&mut self, now_ms: u64) -> bool {
        self.help.has_room(now_ms)
    }

    pub(super) fn helped(&mut self, now_ms: u64) {
        self.help.at.push_back(now_ms);
    }

    /// When the next one fits, as far as is known: the last ones counted.
    pub(super) fn help_again_ms(&self) -> Option<u64> {
        self.help.at.front().map(|t| t.saturating_add(self.help.window_ms))
    }

    #[cfg(test)]
    pub(super) fn set_help(&mut self, max: usize) {
        self.help.max = max;
    }

    /// Forgets the writers of whom nothing counts any more.
    pub(super) fn tidy(&mut self, now_ms: u64) {
        self.writers.retain(|_, w| {
            w.day.drop_old(now_ms);
            !w.day.at.is_empty()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: MemberDevice = MemberDevice { account: [1; 32], device: [1; 16] };

    #[test]
    fn sixty_messages_in_ten_minutes_and_each_window_moves() {
        let mut r = Rates::new();
        for i in 0..60 {
            assert!(r.writer(W, i + 1, i * 1_000));
        }
        assert!(!r.writer(W, 61, 60_000));
        assert!(!r.writer(W, 61, 599_999));
        assert!(r.writer(W, 61, 600_000), "the first is 10 min old");
        assert!(!r.writer(W, 62, 600_001), "the second isn't");
        assert!(r.writer(MemberDevice { account: [2; 32], ..W }, 1, 60_000), "each device has its own");
    }

    #[test]
    fn a_thousand_a_day() {
        let mut r = Rates::new();
        // one every 11 s stays below 60 in 10 min
        let n = (0..1_100u64).filter(|i| r.writer(W, i + 1, i * 11_000)).count();
        assert_eq!(n, 1_000);
        assert!(!r.writer(W, 5_000, 86_399_999));
        assert!(r.writer(W, 5_000, 86_400_000));
    }

    #[test]
    fn parts_of_one_message_count_once_and_control_objects_each() {
        let mut r = Rates::new();
        for i in 0..59 {
            assert!(r.writer(W, 0, i));
        }
        for _ in 0..8 {
            assert!(r.writer(W, 7, 100));
        }
        assert!(!r.writer(W, 0, 101));
        assert!(r.writer(W, 7, 101), "another part of one that counts already");
        assert!(!r.writer(W, 8, 101));
    }

    #[test]
    fn ten_that_dont_open_in_ten_minutes() {
        let mut r = Rates::new();
        assert_eq!((0..50).filter(|i| r.blind(*i)).count(), 10);
        assert!(!r.blind(599_999));
        assert!(r.blind(600_000));
    }

    #[test]
    fn a_writer_is_forgotten_after_a_day() {
        let mut r = Rates::new();
        r.writer(W, 1, 0);
        r.tidy(86_399_999);
        assert_eq!(r.writers.len(), 1);
        r.tidy(86_400_000);
        assert!(r.writers.is_empty());
    }
}
