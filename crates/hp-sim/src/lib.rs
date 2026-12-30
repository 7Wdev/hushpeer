//! `hp-sim`: the deterministic simulator of M2 (`docs/briefs/M2-route-sim.md`).
//!
//! `model`: the mobility, contact and workload model, ported exactly from `spikes/route-sim`
//! (brief decision 2; hash-checked). `sim`: the engine of spec §12.

#![forbid(unsafe_code)]

pub mod baseline;
pub mod groups;
pub mod model;
pub mod sim;
