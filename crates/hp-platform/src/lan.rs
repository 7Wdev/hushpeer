//! LAN platform hooks (M3 spec §3.2): which interfaces count as "the LAN" (K2), and the multicast
//! lock Android needs to receive mDNS.

use std::any::Any;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};

/// One chosen interface address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanIf {
    pub name: String,
    pub addr: IpAddr,
    /// The interface carries the default route (its source address for a public destination).
    pub default_route: bool,
}

/// The LAN interfaces mDNS announces and listens on.
pub trait LanInterfaces: Send + Sync {
    fn list(&self) -> Vec<LanIf>;
}

/// Held while discovery runs; Android: `WifiManager.MulticastLock`. Elsewhere a no-op.
pub trait Multicast: Send + Sync {
    fn acquire(&self) -> Box<dyn Any + Send>;
}

/// No-op multicast lock (desktop, `hp-cli`).
pub struct NoMulticastLock;

impl Multicast for NoMulticastLock {
    fn acquire(&self) -> Box<dyn Any + Send> {
        Box::new(())
    }
}

/// Interface names never used for LAN discovery (K2's second filter).
pub const DENY_PREFIXES: &[&str] = &["vEthernet", "VMware", "VirtualBox", "ZeroTier", "zt", "tun", "tap", "wg", "utun", "docker", "br-", "veth", "virbr"];

/// The default selection of M3 spec §3.2 (K2): up, not loopback, multicast-capable, and either
/// carrying the default route or holding an RFC 1918 IPv4, an IPv6 ULA or an IPv6 link-local
/// address; then the deny list.
///
/// `if-addrs` lists only interfaces that are up and reports no multicast flag; an IPv4 address with
/// a broadcast address is taken as broadcast- and multicast-capable, and an IPv6 address on an
/// interface that also has such an IPv4 address likewise.
pub struct DefaultLanInterfaces;

/// Source address of the default route, without sending a packet: a UDP socket "connected" to a
/// public address reports the local address the OS would use.
pub fn default_route_addrs() -> Vec<IpAddr> {
    let mut out = Vec::new();
    for (bind, dst) in [
        (SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)), SocketAddr::from((Ipv4Addr::new(192, 0, 2, 1), 9))),
        (SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)), SocketAddr::from((Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1), 9))),
    ] {
        if let Ok(s) = UdpSocket::bind(bind)
            && s.connect(dst).is_ok()
            && let Ok(a) = s.local_addr()
            && !a.ip().is_unspecified()
        {
            out.push(a.ip());
        }
    }
    out
}

fn rfc1918(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 10 || (o[0] == 172 && (16..=31).contains(&o[1])) || (o[0] == 192 && o[1] == 168)
}

fn ula(ip: Ipv6Addr) -> bool {
    ip.segments()[0] & 0xfe00 == 0xfc00
}

fn v6_link_local(ip: Ipv6Addr) -> bool {
    ip.segments()[0] & 0xffc0 == 0xfe80
}

/// Pure selection over a listed set, for tests: `(name, addr, v4 broadcast present)`.
pub fn select(ifs: &[(String, IpAddr, bool)], default_route: &[IpAddr]) -> Vec<LanIf> {
    let capable: Vec<&str> = ifs.iter().filter(|(_, a, b)| a.is_ipv4() && *b).map(|(n, _, _)| n.as_str()).collect();
    let mut out = Vec::new();
    for (name, addr, _) in ifs {
        if addr.is_loopback() || !capable.contains(&name.as_str()) {
            continue;
        }
        if DENY_PREFIXES.iter().any(|p| name.starts_with(p)) {
            continue;
        }
        let dr = default_route.contains(addr);
        let private = match addr {
            IpAddr::V4(v4) => rfc1918(*v4),
            IpAddr::V6(v6) => ula(*v6) || v6_link_local(*v6),
        };
        if dr || private {
            out.push(LanIf { name: name.clone(), addr: *addr, default_route: dr });
        }
    }
    out
}

impl LanInterfaces for DefaultLanInterfaces {
    fn list(&self) -> Vec<LanIf> {
        let Ok(ifs) = if_addrs::get_if_addrs() else { return Vec::new() };
        let flat: Vec<(String, IpAddr, bool)> = ifs
            .iter()
            .map(|i| {
                let bcast = matches!(&i.addr, if_addrs::IfAddr::V4(v) if v.broadcast.is_some());
                (i.name.clone(), i.ip(), bcast)
            })
            .collect();
        select(&flat, &default_route_addrs())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection() {
        let v4 = |s: &str| s.parse::<IpAddr>().unwrap();
        let ifs = vec![
            ("Ethernet 2".to_string(), v4("10.0.0.38"), true),
            ("Ethernet 2".to_string(), v4("fe80::1"), false),
            ("ZeroTier One [fada62b015f76df1]".to_string(), v4("192.168.191.44"), true),
            ("vEthernet (WSL (Hyper-V firewall))".to_string(), v4("172.28.144.1"), true),
            ("VMware Network Adapter VMnet8".to_string(), v4("192.168.77.1"), true),
            ("VirtualBox Host-Only Network".to_string(), v4("192.168.56.1"), true),
            ("Loopback".to_string(), v4("127.0.0.1"), true),
            ("wlan0".to_string(), v4("100.70.1.2"), true),
            ("rmnet0".to_string(), v4("100.71.2.3"), false),
        ];
        let got: Vec<(String, IpAddr)> = select(&ifs, &[v4("100.70.1.2")]).into_iter().map(|l| (l.name, l.addr)).collect();
        assert_eq!(
            got,
            vec![("Ethernet 2".to_string(), v4("10.0.0.38")), ("Ethernet 2".to_string(), v4("fe80::1")), ("wlan0".to_string(), v4("100.70.1.2"))]
        );
    }
}
