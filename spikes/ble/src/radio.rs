//! What the tests need from a radio. One file per system: `win.rs`, `linux.rs`, and `tcp.rs`,
//! which is no radio at all but lets every test run without one.

use std::{sync::Arc, sync::mpsc::Receiver, time::Duration, time::Instant};

use crate::wire::Tag;

/// What went wrong, in words that hold no address.
pub type Fail = String;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Write without response one way, notifications the other.
    Gatt,
    /// An L2CAP channel beside an open GATT connection, through which speed and rate are asked for.
    L2cap,
    /// An L2CAP channel alone, with the channel number from the advertisement.
    L2capBare,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "gatt" => Self::Gatt,
            "l2cap" => Self::L2cap,
            "l2cap-bare" => Self::L2capBare,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Gatt => "gatt",
            Self::L2cap => "l2cap",
            Self::L2capBare => "l2cap-bare",
        }
    }
}

/// One advertisement that was heard.
#[derive(Clone, Copy, Debug)]
pub struct Sighting {
    /// The radio address as the system gives it. Only compared and dialled, never said.
    pub address: u64,
    /// 0 public, 1 random, 2 unknown.
    pub address_kind: u8,
    pub tag: Tag,
    pub rssi: i16,
    /// The advertisement also gives a device name, which would tell who it is.
    pub named: bool,
    pub at: Instant,
}

/// One connection that carries pieces of the byte stream, in order.
pub trait Link: Send + Sync {
    /// Waits until the system has taken the piece. That is no proof that it arrived.
    fn send(&self, piece: &[u8]) -> Result<(), Fail>;
    /// `None` when nothing came in time, an error once the link is gone.
    fn recv(&self, wait: Duration) -> Result<Option<Vec<u8>>, Fail>;
    /// The largest piece.
    fn piece(&self) -> usize;
    /// What the system tells about the link: times of each step, MTU, interval, PHY.
    fn facts(&self) -> Vec<(&'static str, String)>;
    fn close(&self);
}

pub trait Radio: Send + Sync {
    /// "Windows, both roles", or what the adapter can't do.
    fn about(&self) -> Vec<(&'static str, String)>;
    /// Advertises and serves until the end. Links of others come out of the receiver.
    fn serve(&self, run: u32) -> Result<Receiver<Arc<dyn Link>>, Fail>;
    /// Changes the slot in the data. `restart` stops advertising and starts it again, which is
    /// what makes a system take a new address; otherwise only the data changes.
    fn set_slot(&self, slot: u16, restart: bool) -> Result<(), Fail>;
    /// Runs until `stop_scan`; the receiver ends then.
    fn scan(&self) -> Result<Receiver<Sighting>, Fail>;
    fn stop_scan(&self);
    fn connect(&self, to: &Sighting, mode: Mode) -> Result<Arc<dyn Link>, Fail>;
}

/// The spike's own service and its three characteristics, made at random for it. 128 bits long:
/// a 16-bit id as in HLD §7.1 has to be assigned by the Bluetooth SIG.
pub const SERVICE: u128 = 0x5083b4b0_dcaf_48d4_8763_91143f95fad9;
/// Read: the tag, with the L2CAP channel number.
pub const INFO: u128 = SERVICE + (1 << 96);
/// Written by the central.
pub const RX: u128 = SERVICE + (2 << 96);
/// Notified by the peripheral.
pub const TX: u128 = SERVICE + (3 << 96);
