//! `hp-link` (HLD §7.1; `docs/spec/M3-link-node-api.md` §2–§3): QUIC links on the LAN with
//! masked fixed-size datagrams, node identities, mDNS-SD discovery and the link manager.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod envelope;
pub mod frames;
mod gate;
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
pub use manager::{DeviceKey, LinkEvent, LinkId, LinkManager, ManagerConfig, ManagerHandle};
pub use quic::{CloseReason, LinkError, QuicLink, QuicNode};

/// Link kinds (HLD §7.1). M3 builds `Lan`; M4 adds the internet kinds (spec N8): a direct QUIC
/// link over the internet, and an end-to-end link tunnelled through an anchor (tier 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkKind {
    Lan,
    Internet,
    PeerRelay,
}

/// Link capabilities (HLD §7.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkCaps {
    pub frame: hp_wire::FrameSize,
    pub reliable: bool,
    pub rtt_ms: u32,
    pub metered: bool,
}
