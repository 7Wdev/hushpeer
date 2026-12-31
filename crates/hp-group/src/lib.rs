//! `hp-group`: groups (HLD §10; docs/spec/M5b-groups.md). Pure state machines, with no clock, I/O
//! or global RNG.

#![forbid(unsafe_code)]

pub mod chain;
pub mod log;
pub mod pass;
