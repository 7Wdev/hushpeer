//! LAN discovery with mDNS-SD (M3 spec §3, decision 6): announce the current identity's instance
//! on the chosen LAN interfaces only (K2), browse continuously, empty TXT record.

use std::net::{IpAddr, SocketAddr};

use hp_platform::LanIf;
use mdns_sd::{IfKind, ServiceDaemon, ServiceEvent, ServiceInfo};
use tokio::sync::mpsc;

pub const SERVICE: &str = "_hushpeer._udp.local.";

/// What browsing reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MdnsEvent {
    Resolved { instance: String, addrs: Vec<SocketAddr> },
    Removed { instance: String },
}

#[derive(Debug)]
pub struct MdnsError(pub String);

pub struct Mdns {
    daemon: ServiceDaemon,
    registered: Vec<String>,
    lan: Vec<IpAddr>,
}

fn err(e: impl std::fmt::Display) -> MdnsError {
    MdnsError(e.to_string())
}

/// The instance part of a full name `<instance>._hushpeer._udp.local.`.
fn instance_of(fullname: &str) -> Option<String> {
    let inst = fullname.strip_suffix(SERVICE)?.strip_suffix('.')?;
    (inst.len() == 16 && inst.bytes().all(|b| b.is_ascii_hexdigit())).then(|| inst.to_ascii_lowercase())
}

impl Mdns {
    /// Starts the daemon restricted to `lan`, and a browser whose events go to the returned channel.
    pub fn start(lan: &[LanIf]) -> Result<(Self, mpsc::UnboundedReceiver<MdnsEvent>), MdnsError> {
        let daemon = ServiceDaemon::new().map_err(err)?;
        daemon.disable_interface(IfKind::All).map_err(err)?;
        let addrs: Vec<IpAddr> = lan.iter().map(|l| l.addr).collect();
        for a in &addrs {
            daemon.enable_interface(IfKind::Addr(*a)).map_err(err)?;
        }
        let rx = daemon.browse(SERVICE).map_err(err)?;
        let (tx, out) = mpsc::unbounded_channel();
        std::thread::Builder::new()
            .name("hp-mdns".into())
            .spawn(move || {
                while let Ok(ev) = rx.recv() {
                    let m = match ev {
                        ServiceEvent::ServiceResolved(info) => {
                            let Some(instance) = instance_of(info.get_fullname()) else { continue };
                            let port = info.get_port();
                            let mut v: Vec<SocketAddr> = info.get_addresses().iter().map(|ip| SocketAddr::new(*ip, port)).collect();
                            v.sort_by_key(|a| (a.is_ipv6(), *a)); // IPv4 first
                            MdnsEvent::Resolved { instance, addrs: v }
                        }
                        ServiceEvent::ServiceRemoved(_, full) => {
                            let Some(instance) = instance_of(&full) else { continue };
                            MdnsEvent::Removed { instance }
                        }
                        _ => continue,
                    };
                    if tx.send(m).is_err() {
                        break;
                    }
                }
            })
            .map_err(err)?;
        Ok((Self { daemon, registered: Vec::new(), lan: addrs }, out))
    }

    /// Announces `instance` at `port` on the LAN addresses; host name `<instance>.local.`.
    pub fn announce(&mut self, instance: &str, port: u16) -> Result<(), MdnsError> {
        let host = format!("{instance}.local.");
        let info = ServiceInfo::new(SERVICE, instance, &host, &self.lan[..], port, None::<std::collections::HashMap<String, String>>).map_err(err)?;
        let full = info.get_fullname().to_string();
        self.daemon.register(info).map_err(err)?;
        self.registered.push(full);
        Ok(())
    }

    /// Withdraws `instance` (sends goodbye packets).
    pub fn withdraw(&mut self, instance: &str) {
        let full = format!("{instance}.{SERVICE}");
        if let Some(i) = self.registered.iter().position(|f| *f == full) {
            self.registered.remove(i);
            let _ = self.daemon.unregister(&full);
        }
    }

    pub fn shutdown(self) {
        for f in &self.registered {
            let _ = self.daemon.unregister(f);
        }
        let _ = self.daemon.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_names() {
        assert_eq!(instance_of("0123456789abcdef._hushpeer._udp.local."), Some("0123456789abcdef".into()));
        assert_eq!(instance_of("0123456789abcdeg._hushpeer._udp.local."), None);
        assert_eq!(instance_of("short._hushpeer._udp.local."), None);
        assert_eq!(instance_of("0123456789abcdef._other._udp.local."), None);
    }
}
