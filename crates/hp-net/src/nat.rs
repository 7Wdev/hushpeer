//! NAT classification (HLD §7.3; M4 spec §3.3). Mapping behaviour from the reflexive addresses
//! that different DHT nodes report for one socket (BEP-42 `ip`). Filtering is learned only from
//! inbound probes (§3.4), so an endpoint-independent mapping is reported as `PortRestricted`
//! until a probe says more.

use std::collections::BTreeSet;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

use hp_wire::presence::NatClass;

/// At least this many reports to classify (spec §3.3).
pub const MIN_REPORTS: usize = 4;

/// The mapping class from `(node, reported reflexive address)` pairs; `local` is the socket's
/// local address.
pub fn classify(reports: &[SocketAddrV4], local: SocketAddrV4) -> NatClass {
    if reports.len() < MIN_REPORTS {
        return NatClass::Unknown;
    }
    let distinct: BTreeSet<&SocketAddrV4> = reports.iter().collect();
    if distinct.len() > 1 {
        return NatClass::Symmetric;
    }
    let only = reports[0];
    if only == local || (only.port() == local.port() && *only.ip() == *local.ip()) {
        NatClass::NoNat
    } else {
        NatClass::PortRestricted
    }
}

/// One KRPC `ping` and the `ip` field of the answer (BEP-42), on a blocking socket.
fn ping(sock: &UdpSocket, to: SocketAddrV4, id: &[u8; 20]) -> Option<SocketAddrV4> {
    let mut m = Vec::with_capacity(64);
    m.extend_from_slice(b"d1:ad2:id20:");
    m.extend_from_slice(id);
    m.extend_from_slice(b"e1:q4:ping1:t2:hp1:y1:qe");
    sock.send_to(&m, to).ok()?;
    let mut buf = [0u8; 1500];
    let deadline = Instant::now() + Duration::from_millis(800);
    while Instant::now() < deadline {
        let Ok((n, from)) = sock.recv_from(&mut buf) else { continue };
        if from != SocketAddr::V4(to) {
            continue;
        }
        let r = &buf[..n];
        let i = r.windows(6).position(|w| w == b"2:ip6:")?;
        let b = r.get(i + 6..i + 12)?;
        return Some(SocketAddrV4::new(Ipv4Addr::new(b[0], b[1], b[2], b[3]), u16::from_be_bytes([b[4], b[5]])));
    }
    None
}

/// Pings up to 16 nodes of distinct /16 prefixes from a fresh socket and classifies.
/// Blocking: run it on a blocking thread. Returns the class and the reports.
pub fn sweep(nodes: &[SocketAddrV4], local_ip: Ipv4Addr) -> (NatClass, Vec<SocketAddrV4>) {
    let Ok(sock) = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0)) else { return (NatClass::Unknown, Vec::new()) };
    let _ = sock.set_read_timeout(Some(Duration::from_millis(200)));
    let local = SocketAddrV4::new(local_ip, sock.local_addr().map(|a| a.port()).unwrap_or(0));
    let mut id = [0u8; 20];
    id[0] = 0x68;
    let mut prefixes = BTreeSet::new();
    let mut reports = Vec::new();
    for n in nodes {
        let o = n.ip().octets();
        if !prefixes.insert((o[0], o[1])) {
            continue;
        }
        if let Some(r) = ping(&sock, *n, &id) {
            reports.push(r);
        }
        if prefixes.len() >= 16 {
            break;
        }
    }
    (classify(&reports, local), reports)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(s: &str) -> SocketAddrV4 {
        s.parse().unwrap()
    }

    #[test]
    fn classes() {
        let local = a("10.0.0.38:53660");
        assert_eq!(classify(&[a("147.235.220.220:55118"); 3], local), NatClass::Unknown, "too few");
        assert_eq!(classify(&[a("147.235.220.220:55118"); 36], local), NatClass::PortRestricted, "S1 home: EIM");
        let mut v = vec![a("147.235.220.220:55118"); 5];
        v.push(a("147.235.220.220:55119"));
        assert_eq!(classify(&v, local), NatClass::Symmetric);
        assert_eq!(classify(&[a("93.184.216.34:4000"); 5], a("93.184.216.34:4000")), NatClass::NoNat);
    }
}
