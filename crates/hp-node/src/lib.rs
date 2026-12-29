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
mod late;
pub mod devlink;
pub mod linkhistory;
mod linkresume;
pub mod outbound;
mod pastanchors;
pub mod power;
pub mod preview;
mod repair;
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
/// the engine's thread has ended, [`STOP_WAIT`] at most. A process must not end while that thread is at
/// work: the libraries clean up under it, and a page read in the database then crashes. Who wants to
/// know that the node stopped sends `Shutdown` and waits for [`api::Event::Stopped`] before.
pub struct EventReceiver {
    rx: mpsc::UnboundedReceiver<Event>,
    tx: mpsc::UnboundedSender<EngineInput>,
    engine: Option<std::thread::JoinHandle<()>>,
    _rt: Arc<tokio::runtime::Runtime>,
}

/// How long dropping an [`EventReceiver`] waits for the engine.
const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

impl Drop for EventReceiver {
    fn drop(&mut self) {
        let Some(engine) = self.engine.take() else { return };
        // after a `Shutdown` nobody reads this one
        let _ = self.tx.send(EngineInput::Command(0, api::Command::Shutdown));
        let end = std::time::Instant::now() + STOP_WAIT;
        while !engine.is_finished() && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        if engine.is_finished() {
            let _ = engine.join();
        }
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
    let engine = std::thread::Builder::new().name(name).spawn(move || engine.run(rx)).map_err(|e| StartError(e.to_string()))?;
    Ok((CommandSender { tx: tx.clone(), next: Arc::new(AtomicU64::new(1)) }, EventReceiver { rx: ev_rx, tx, engine: Some(engine), _rt: rt }))
}
