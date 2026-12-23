//! `hp-route`: blinded store-carry-forward routing (HLD §8; docs/spec/M2-route-sim.md). A pure
//! state machine: `Router::step(input, now_ms, rng) -> outputs`, with no clock, I/O or global RNG.

#![forbid(unsafe_code)]

pub mod filter;
pub mod params;
pub mod router;
pub mod store;

pub use params::{CopyBack, RouteParams};
pub use router::{commit_of, Case, Contribution, Input, LinkId, MailboxDuty, Output, OwnKept, OwnPlace, PersistChange, RouteEvent, Router, Served, TagSource};
