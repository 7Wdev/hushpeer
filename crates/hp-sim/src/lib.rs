//! `hp-sim`: the deterministic simulator of M2 (`docs/briefs/M2-route-sim.md`).
//!
//! Step 0 contains only the mobility and contact model, ported exactly from `spikes/route-sim`
//! (brief decision 2); the rest follows the approved spec.

#![forbid(unsafe_code)]

pub mod model;
