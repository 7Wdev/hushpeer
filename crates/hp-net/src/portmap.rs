//! UPnP IGD port mapping (M4 spec §3.4, N9). A mapping is used only if the gateway's external
//! IPv4 equals the DHT reflexive address and is public (not 100.64/10, not RFC 1918); otherwise
//! it is removed at once (CGNAT, S1). Description `hushpeer`; removed on shutdown.
//! PCP and NAT-PMP (`crab_nat`) are not tried in this step: the home gateway answers neither (S1).

use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::Duration;

use igd_next::aio::tokio::Tokio;
use igd_next::aio::Gateway;
use igd_next::PortMappingProtocol;

/// `PORTMAP_LEASE` of the spec, in seconds (2 h); renewed at half-life by the caller.
pub const LEASE_S: u32 = 7200;
const DESCRIPTION: &str = "hushpeer";

/// The local address of the interface of the default route (no packet is sent).
pub fn default_route_ip() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("1.1.1.1:53").ok()?;
    match s.local_addr().ok()?.ip() {
        IpAddr::V4(v) => Some(v),
        IpAddr::V6(_) => None,
    }
}

/// Public unicast IPv4: not private, not shared (100.64/10), not loopback or link-local.
pub fn is_public(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || ip.is_broadcast() || ip.is_multicast() || (o[0] == 100 && (o[1] & 0xC0) == 64))
}

pub struct Mapping {
    gw: Gateway<Tokio>,
    pub external: SocketAddrV4,
    internal: SocketAddr,
}

#[derive(Debug, PartialEq, Eq)]
pub enum MapError {
    NoGateway,
    /// The gateway's external address is not the reflexive one, or not public (CGNAT).
    NotPublic,
    Refused,
}

/// Maps UDP `port` (external = internal port) to this host, under the N9 conditions.
pub async fn map(port: u16, reflexive: Ipv4Addr) -> Result<Mapping, MapError> {
    let lan = default_route_ip().ok_or(MapError::NoGateway)?;
    let mut o = igd_next::SearchOptions::default();
    o.timeout = Some(Duration::from_secs(5));
    // SSDP from the default route's interface (S1: from 0.0.0.0 it timed out on a multi-homed PC)
    o.bind_addr = SocketAddr::new(IpAddr::V4(lan), 0);
    let gw = igd_next::aio::tokio::search_gateway(o).await.map_err(|_| MapError::NoGateway)?;
    let ext = match gw.get_external_ip().await {
        Ok(IpAddr::V4(v)) => v,
        _ => return Err(MapError::NotPublic),
    };
    if ext != reflexive || !is_public(ext) {
        return Err(MapError::NotPublic);
    }
    let internal = SocketAddr::new(IpAddr::V4(lan), port);
    gw.add_port(PortMappingProtocol::UDP, port, internal, LEASE_S, DESCRIPTION).await.map_err(|_| MapError::Refused)?;
    Ok(Mapping { gw, external: SocketAddrV4::new(ext, port), internal })
}

impl Mapping {
    /// Renews the lease (call at half-life).
    pub async fn renew(&self) -> bool {
        self.gw.add_port(PortMappingProtocol::UDP, self.external.port(), self.internal, LEASE_S, DESCRIPTION).await.is_ok()
    }

    /// Removes the mapping.
    pub async fn remove(self) -> bool {
        self.gw.remove_port(PortMappingProtocol::UDP, self.external.port()).await.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_addresses() {
        for (s, p) in [("8.8.8.8", true), ("100.64.0.1", false), ("10.0.0.38", false), ("192.168.1.1", false), ("172.16.0.1", false), ("100.128.0.1", true), ("127.0.0.1", false), ("169.254.1.1", false)] { // privacy-check: allow (test values, not real hosts)
            assert_eq!(is_public(s.parse().unwrap()), p, "{s}");
        }
    }
}
