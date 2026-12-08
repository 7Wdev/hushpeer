//! `hp-api` (HLD §15; M3 spec §7): the UI seam. The UI starts a node with [`start`], sends
//! [`Command`]s and drains [`Event`]s on its own executor. No other `hp-*` type crosses into the UI.

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::sync::Arc;

pub use hp_node::api::*;
pub use hp_node::power::{PowerSnapshot, SimulatedPower};
pub use hp_node::{CommandSender, EventReceiver, InternetConfig, StartError};

/// Where and how the node runs.
pub struct NodeOptions {
    /// The account's data directory.
    pub dir: PathBuf,
    /// The passphrase of the key vault (M3 Q4: a passphrase vault until the OS keystores arrive).
    /// Never take it from a command line.
    pub passphrase: String,
    /// Mobile runtime (2 worker threads).
    pub mobile: bool,
    /// The device's power state; `None` = mains power, unmetered.
    pub power: Option<SimulatedPower>,
    /// Tests only (M3 spec §3.2): peers to dial at start, mDNS off, a fixed first port.
    pub peers: Vec<std::net::SocketAddr>,
    pub discovery: bool,
    pub port: u16,
    /// A label for the engine thread (traces).
    pub label: String,
    /// M4: the internet overlay; `None` = LAN only.
    pub internet: Option<InternetConfig>,
}

/// Starts a node with the platform defaults (passphrase vault, system clock, OS randomness, LAN
/// interfaces per K2, the OS network for link previews).
pub fn start(o: NodeOptions) -> Result<(CommandSender, EventReceiver), StartError> {
    let cfg = hp_node::Config::new(o.dir);
    let cfg = hp_node::Config { mobile: o.mobile, peers: o.peers, discovery: o.discovery, port: o.port, label: o.label, internet: o.internet, gpu_mint: true, ..cfg };
    let plat = hp_node::Platform {
        vault: Box::new(hp_platform::PassphraseVault),
        auth: Box::new(hp_platform::FixedAuth::new(&o.passphrase)),
        power: Arc::new(o.power.unwrap_or_else(SimulatedPower::full)),
        lan_interfaces: Box::new(hp_platform::DefaultLanInterfaces),
        clock: Arc::new(hp_node::power::SystemClock),
        rng: Box::new(hp_link::rng::OsRng),
        net: Arc::new(hp_node::preview::OsNet),
        internet: Arc::new(hp_node::ProductionNet),
    };
    hp_node::start(cfg, plat)
}
