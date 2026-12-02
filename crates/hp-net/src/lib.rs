//! `hp-net` (M4, `docs/spec/M4-net.md`): the internet overlay. C1 contents: presence on the
//! DHT, NAT classification, and `HookSocket` (QUIC on the DHT's socket).

#![forbid(unsafe_code)]

pub mod dht;
pub mod hook;
pub mod invitedht;
pub mod knock;
pub mod nat;
pub mod node;
pub mod portmap;
pub mod presence;
pub mod punch;
pub mod race;
pub mod relay;
pub mod stream_dgram;
pub mod tagdir;

pub use hook::HookSocket;

#[derive(Debug, PartialEq, Eq)]
pub enum NetError {
    Encode,
    Dht(String),
    Io(String),
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
