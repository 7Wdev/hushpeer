//! Hushpeer end-to-end sessions (HLD §6; `docs/spec/M1b-session.md`).
//!
//! Pure: no I/O, no clock, no global randomness. Time is `now_ms`, randomness an injected
//! `rand_core::CryptoRng`, and every operation returns its effects as data.
//!
//! - [`setup`]: session setup (§3).
//! - [`ec`], [`spqr`], [`braid`], [`rs`], [`kdf`]: the Triple Ratchet (§5).
//! - [`session`]: one session's encryption and transactional decryption (§5.7, §5.8).
//! - [`device`]: one device's sessions, envelopes, fan-out and graphs (§3.7, §6, §7, §8).
//! - [`member`]: sessions with the members of a group who aren't contacts, and what goes in them
//!   (M5b spec §5.1, §5.3).
//! - `pending`: fragments and the objects they belong to (§6.4).
//! - [`graph`]: the conversation graph (§8).

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod braid;
pub mod device;
pub mod ec;
pub mod error;
pub mod graph;
pub mod kdf;
pub mod member;
mod pending;
#[cfg(feature = "opener")]
pub mod opener;
pub mod persist;
pub mod rs;
pub mod session;
pub mod setup;
pub mod spqr;
pub mod state;
#[cfg(feature = "store")]
pub mod store;

#[cfg(feature = "testkit")]
pub mod testkit;

pub use device::{is_control, own_conv_type, peer_may_send, Acked, Bringer, ControlPayload, Device, Event, Known, RowChange, To, Under};
pub use error::{NoTrace, SessionError, Trace};
