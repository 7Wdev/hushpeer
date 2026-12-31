//! Tests only ([`SimCpu`]): the minting of one simulated device takes turns.
//!
//! Each burst of bundles is minted by a task of its own, so that an acknowledgement doesn't wait behind a
//! long one. On a real device such tasks share the processor. The model slows each task by itself, so
//! until 2026-12-31 two bursts at once had the whole phone each: in M10's restore the notices took 16.9 M
//! tries a second on a phone modelled with 10.9 M. Now each stamp waits for its turn, first come, first
//! served. A task asks for one stamp at a time, so bursts that overlap go by turns, as on a shared
//! processor, and all of them together are never faster than the profile.

use std::sync::{Arc, Condvar, Mutex, PoisonError};

use super::SimCpu;

/// The next number to give out, and the one whose turn it is.
#[derive(Default)]
struct Numbers {
    next: u64,
    now: u64,
}

/// One simulated device's turns.
#[derive(Clone, Default)]
pub(super) struct Turns(Arc<(Mutex<Numbers>, Condvar)>);

/// A turn, until it is dropped: hold it over the minting and the time slept for it.
pub(super) struct Turn(Turns);

impl Turns {
    /// Waits for the next turn. A real device (`sim`: none) has none to wait for.
    pub(super) fn take(&self, sim: Option<SimCpu>) -> Option<Turn> {
        sim?;
        let (numbers, moved) = &*self.0;
        let mut n = numbers.lock().unwrap_or_else(PoisonError::into_inner);
        let mine = n.next;
        n.next += 1;
        while n.now != mine {
            n = moved.wait(n).unwrap_or_else(PoisonError::into_inner);
        }
        Some(Turn(self.clone()))
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let (numbers, moved) = &*self.0.0;
        numbers.lock().unwrap_or_else(PoisonError::into_inner).now += 1;
        moved.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    const PHONE: SimCpu = SimCpu { mint_threads: 4, slowdown: 15.9, mint_slowdown: 16.0, gpu_mint_rate: 0.0 };

    /// Three bursts at once take as long as one after another, and none waits for another's end.
    #[test]
    fn bursts_that_overlap_share_the_phone() {
        const STAMPS: usize = 8;
        const EACH: Duration = Duration::from_millis(10);
        let (turns, done) = (Turns::default(), Mutex::new(Vec::new()));
        let began = Instant::now();
        std::thread::scope(|s| {
            // the first turn is held until all three wait
            let held = turns.take(Some(PHONE));
            for burst in 0..3 {
                let (turns, done) = (turns.clone(), &done);
                s.spawn(move || {
                    for _ in 0..STAMPS {
                        let _turn = turns.take(Some(PHONE));
                        std::thread::sleep(EACH);
                        done.lock().unwrap().push(burst);
                    }
                });
            }
            while turns.0.0.lock().unwrap().next < 4 {
                std::thread::yield_now();
            }
            drop(held);
        });
        assert!(began.elapsed() >= EACH * 3 * STAMPS as u32, "one stamp at a time");
        let done = done.into_inner().unwrap();
        for burst in 0..3 {
            assert!(done[..6].contains(&burst), "each has its turn soon: {done:?}");
        }
    }

    #[test]
    fn a_real_device_waits_for_no_turn() {
        let turns = Turns::default();
        let held = turns.take(Some(PHONE));
        assert!(held.is_some() && turns.take(None).is_none());
    }
}
