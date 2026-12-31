//! `hp-node` (HLD §15; `docs/spec/M3-link-node-api.md` §5): the runtime and the drivers of
//! `hp-session`, `hp-route`, `hp-store` and `hp-identity`, the policy engine and the link-preview
//! fetcher. `hp-api` is its face to the UI.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod api;
mod backup_keep;
mod backup_post;
mod backup_restore;
mod backup_send;
mod beacon;
mod endpoints;
mod cover;
mod duty;
mod engine;
mod flow;
mod forward;
mod gpu_gate;
mod idpending;
mod idsent;
pub mod devlink;
pub mod linkhistory;
mod linkresume;
pub mod outbound;
mod pastanchors;
pub mod power;
pub mod preview;
mod repair;
mod stamps;
pub mod view;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use tokio::sync::mpsc;

pub use engine::{Config, InternetConfig, Platform, SimCpu};
pub use hp_net::node::{NetFactory, ProductionNet};
#[cfg(feature = "crash-points")]
pub use engine::CrashAt;

use crate::api::{Command, CommandId, Event};
use crate::engine::{Engine, EngineInput};

/// Sends commands; cheap to clone.
#[derive(Clone)]
pub struct CommandSender {
    tx: mpsc::UnboundedSender<EngineInput>,
    next: Arc<AtomicU64>,
}

impl CommandSender {
    /// Queues a command; returns its id (results and errors carry it).
    pub fn send(&self, c: Command) -> CommandId {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let _ = self.tx.send(EngineInput::Command(id, c));
        id
    }
}

/// Receives events; the UI drains it on its own executor.
///
/// **Dropping it stops the node** as [`api::Command::Shutdown`] does, if that wasn't sent, and waits until
/// the engine's thread has ended. What was queued before is still done, so with much of it, or on a busy
/// machine, that takes its time. Only an engine that gets nothing done for [`STOP_WAIT`] is left alone. A
/// process must not end while that thread is at work: SQLCipher wipes and frees its memory at the end of
/// a process, and a database page read or written then crashes. Who wants to know that the node stopped
/// sends `Shutdown` and waits for [`api::Event::Stopped`] before.
///
/// **An app with a screen never drops this on its main thread.** The wait can take longer than a system lets
/// that thread stand still (Android: 5 s). It sends `Shutdown`, goes on, and waits for `Stopped` elsewhere.
pub struct EventReceiver {
    rx: mpsc::UnboundedReceiver<Event>,
    tx: mpsc::UnboundedSender<EngineInput>,
    engine: Option<std::thread::JoinHandle<()>>,
    /// Goes up with every step that the engine has done ([`Engine::steps`]).
    steps: Arc<AtomicU64>,
    _rt: Arc<tokio::runtime::Runtime>,
}

/// How long dropping an [`EventReceiver`] waits for an engine that gets nothing done. One step is one
/// input or one part of the end, and the longest that it waits by itself is 5 s (the network's stop, a
/// locked database). An engine that hangs, for instance in a question to the user that needs the thread
/// that drops this, must not keep the process for ever.
const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Waits until `engine` has ended, for as long as `steps` goes up; without a step for `patience` it gives
/// up. Returns whether the thread has ended.
fn wait_for_end(engine: std::thread::JoinHandle<()>, steps: &AtomicU64, patience: std::time::Duration) -> bool {
    let mut seen = steps.load(Ordering::Relaxed);
    let mut since = std::time::Instant::now();
    while !engine.is_finished() {
        let now = steps.load(Ordering::Relaxed);
        if now != seen {
            (seen, since) = (now, std::time::Instant::now());
        } else if since.elapsed() >= patience {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let _ = engine.join();
    true
}

impl Drop for EventReceiver {
    fn drop(&mut self) {
        let Some(engine) = self.engine.take() else { return };
        // after a `Shutdown` nobody reads this one
        let _ = self.tx.send(EngineInput::Command(0, api::Command::Shutdown));
        wait_for_end(engine, &self.steps, STOP_WAIT);
    }
}

impl EventReceiver {
    pub fn try_recv(&mut self) -> Option<Event> {
        self.rx.try_recv().ok()
    }
    pub async fn recv(&mut self) -> Option<Event> {
        self.rx.recv().await
    }
    /// Blocking receive with a timeout (tests, CLI).
    pub fn recv_timeout(&mut self, d: std::time::Duration) -> Option<Event> {
        let deadline = std::time::Instant::now() + d;
        loop {
            match self.rx.try_recv() {
                Ok(e) => return Some(e),
                Err(mpsc::error::TryRecvError::Disconnected) => return None,
                Err(mpsc::error::TryRecvError::Empty) => {}
            }
            if std::time::Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

#[derive(Debug)]
pub struct StartError(pub String);

/// Starts a node (M3 spec §7.1): its own tokio runtime (2 workers on mobile) and the engine thread.
pub fn start(cfg: Config, plat: Platform) -> Result<(CommandSender, EventReceiver), StartError> {
    let mut b = tokio::runtime::Builder::new_multi_thread();
    if cfg.mobile {
        b.worker_threads(2);
    }
    let rt = Arc::new(b.enable_all().thread_name("hp-node").build().map_err(|e| StartError(e.to_string()))?);
    let (tx, rx) = mpsc::unbounded_channel();
    let (ev_tx, ev_rx) = mpsc::unbounded_channel();
    let name = if cfg.label.is_empty() { "hp-engine".to_string() } else { format!("hp-engine-{}", cfg.label) };
    let engine = Engine::new(cfg, plat, rt.handle().clone(), tx.clone(), ev_tx);
    let steps = engine.steps();
    let engine = std::thread::Builder::new().name(name).spawn(move || engine.run(rx)).map_err(|e| StartError(e.to_string()))?;
    Ok((CommandSender { tx: tx.clone(), next: Arc::new(AtomicU64::new(1)) }, EventReceiver { rx: ev_rx, tx, engine: Some(engine), steps, _rt: rt }))
}

#[cfg(test)]
mod end_tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// The wait goes by what the engine gets done, not by the clock alone.
    #[test]
    fn the_end_waits_while_steps_are_done() {
        let steps = Arc::new(AtomicU64::new(0));
        let s = steps.clone();
        let t = std::thread::spawn(move || {
            for _ in 0..12 {
                std::thread::sleep(Duration::from_millis(100));
                s.fetch_add(1, Ordering::Relaxed);
            }
        });
        let t0 = Instant::now();
        assert!(wait_for_end(t, &steps, Duration::from_millis(1000)), "given up while it was at work");
        assert!(t0.elapsed() >= Duration::from_millis(1200));
    }

    /// An engine that hangs doesn't keep the process.
    #[test]
    fn the_end_gives_up_on_one_that_hangs() {
        let (end, hang) = std::sync::mpsc::channel::<()>();
        let t = std::thread::spawn(move || {
            let _ = hang.recv();
        });
        assert!(!wait_for_end(t, &AtomicU64::new(0), Duration::from_millis(200)));
        drop(end);
    }
}
