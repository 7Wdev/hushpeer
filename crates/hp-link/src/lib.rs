//! `hp-link` (HLD §7.1; `docs/spec/M3-link-node-api.md` §2–§3): QUIC links on the LAN with
//! masked fixed-size datagrams, node identities, mDNS-SD discovery and the link manager.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod envelope;
pub mod frames;
pub mod identity;
pub mod manager;
pub mod mdns;
pub mod quic;
pub mod rng;
pub mod socket;
#[cfg(feature = "tap")]
pub mod tap;
pub mod tls;

pub use identity::{instance_name, NodeId, NodeIdentity};
pub use manager::{LinkEvent, LinkId, LinkManager, ManagerConfig, ManagerHandle};
pub use quic::{CloseReason, LinkError, QuicLink, QuicNode};

/// Link kinds (HLD §7.1); M3 builds `Lan`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkKind {
    Lan,
}

/// Link capabilities (HLD §7.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkCaps {
    pub frame: hp_wire::FrameSize,
    pub reliable: bool,
    pub rtt_ms: u32,
    pub metered: bool,
}
