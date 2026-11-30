//! Preview-only span timing for performance runs (`HushpeerApp::start_perf_run`): named sections
//! add their wall time to per-thread totals while a run is active, and cost one atomic load
//! otherwise.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

static ENABLED: AtomicBool = AtomicBool::new(false);

thread_local! {
    static TOTALS: RefCell<Vec<(&'static str, f64, u64)>> = const { RefCell::new(Vec::new()) };
}

/// Turns span timing on or off.
pub fn enable(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// Times the section until the returned guard is dropped.
#[inline]
pub fn span(name: &'static str) -> Span {
    Span { name, start: ENABLED.load(Ordering::Relaxed).then(Instant::now) }
}

pub struct Span {
    name: &'static str,
    start: Option<Instant>,
}

impl Drop for Span {
    fn drop(&mut self) {
        if let Some(start) = self.start {
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            TOTALS.with(|t| {
                let mut t = t.borrow_mut();
                match t.iter_mut().find(|(n, _, _)| *n == self.name) {
                    Some(entry) => {
                        entry.1 += ms;
                        entry.2 += 1;
                    }
                    None => t.push((self.name, ms, 1)),
                }
            });
        }
    }
}

/// Totals per section over `frames` frames: name, ms per frame, calls per frame.
pub fn report(frames: usize) -> String {
    let frames = frames.max(1) as f64;
    TOTALS.with(|t| {
        let mut t = t.borrow().clone();
        t.sort_by(|a, b| b.1.total_cmp(&a.1));
        t.iter()
            .map(|(name, ms, calls)| format!("  {name}: {:.3} ms/frame, {:.1} calls/frame", ms / frames, *calls as f64 / frames))
            .collect::<Vec<_>>()
            .join("\n")
    })
}
