//! `hp-netsim` (M4 spec §9.1, N1): an in-process internet for testing `hp-net`.
//!
//! - **Hosts** live in a realm: the public internet, or behind a NAT. NATs nest (a home NAT
//!   behind a carrier NAT is CGNAT).
//! - **NAT boxes** (RFC 4787 terms): mapping endpoint-independent, address-dependent or
//!   address-and-port-dependent ("symmetric"); filtering endpoint-independent ("full cone"),
//!   address-dependent or address-and-port-dependent ("port-restricted"); hairpinning on or
//!   off; a mapping lifetime.
//! - **`SimSocket`** implements `quinn::AsyncUdpSocket`, so the real QUIC stack and the M3
//!   masked envelope run unchanged.
//! - **`SimDht`** implements `hp_net::dht::DhtApi`: an in-memory DHT whose every operation is
//!   a packet from the node's socket to the DHT's public address, so the NAT mapping it opens
//!   and the address it observes are those of a real DHT.
//!
//! Time is tokio's: tests run with the clock paused (`start_paused`), so simulated time
//! advances only when every task is idle. Each packet takes `LATENCY` per direction, or, under
//! a `PathModel` (`World::set_paths`, or `HP_NETSIM_PATHS` for every world), a per-path delay
//! with jitter and loss drawn from a seed.

#![forbid(unsafe_code)]

pub mod dht;
pub mod factory;
pub mod harness;
pub mod net;
pub mod net6;

pub use dht::{SimDht, SimDhtStore};
pub use factory::SimNetFactory;
pub use harness::{SimNode, NODE_PORT};
pub use net::{Access, Filtering, HostId, Mapping, NatCfg, NatId, PathModel, Radio, SimSocket, World};
pub use net6::{SimSocket6, World6};
