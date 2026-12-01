//! Port mapping on the default gateway: UPnP IGD (igd-next), PCP and NAT-PMP (crab_nat). Every
//! mapping made here is removed before returning, and the removal is checked.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::num::NonZeroU16;
use std::time::{Duration, Instant};

const GATEWAY: Ipv4Addr = Ipv4Addr::new(10, 0, 0, 138);

pub async fn run() {
    let local = UdpSocket::bind("0.0.0.0:0").expect("bind");
    let port = local.local_addr().unwrap().port();
    let lan: IpAddr = crate::local_ip().parse().expect("local ip");
    println!("local {lan}:{port} (UDP), gateway {GATEWAY}");

    // UPnP IGD
    let t = Instant::now();
    match igd_next::aio::tokio::search_gateway({
        let mut o = igd_next::SearchOptions::default();
        o.timeout = Some(Duration::from_secs(5));
        // multicast from the LAN interface (the PC also has ZeroTier and another default route)
        o.bind_addr = SocketAddr::new(lan, 0);
        o
    }).await {
        Ok(gw) => {
            println!("UPnP: gateway {} found in {:.0} ms", gw.addr, crate::ms(t.elapsed()));
            println!("UPnP: external ip {:?}", gw.get_external_ip().await);
            let ext = port;
            let r = gw.add_port(igd_next::PortMappingProtocol::UDP, ext, SocketAddr::new(lan, port), 3600, "hushpeer-spike-s1").await;
            println!("UPnP: add UDP {ext} -> {lan}:{port} lease 3600 s: {r:?}");
            if r.is_ok() {
                for i in 0..32 {
                    match gw.get_generic_port_mapping_entry(i).await {
                        Ok(e) if e.port_mapping_description.contains("hushpeer") => println!("UPnP: entry {i}: {:?} ext {} -> {}:{} lease {} s", e.protocol, e.external_port, e.internal_client, e.internal_port, e.lease_duration),
                        Ok(_) => {}
                        Err(_) => break,
                    }
                }
                println!("UPnP: remove: {:?}", gw.remove_port(igd_next::PortMappingProtocol::UDP, ext).await);
                let mut left = 0;
                for i in 0..32 {
                    match gw.get_generic_port_mapping_entry(i).await {
                        Ok(e) if e.port_mapping_description.contains("hushpeer") => left += 1,
                        Ok(_) => {}
                        Err(_) => break,
                    }
                }
                println!("UPnP: hushpeer entries left after removal: {left}");
            }
        }
        Err(e) => println!("UPnP: no gateway ({e:?}) after {:.0} ms", crate::ms(t.elapsed())),
    }

    // PCP, then NAT-PMP (crab_nat tries PCP first and falls back to NAT-PMP)
    let t = Instant::now();
    let opts = crab_nat::PortMappingOptions { external_port: NonZeroU16::new(port), lifetime_seconds: Some(3600), timeout_config: None };
    match crab_nat::PortMapping::new(IpAddr::V4(GATEWAY).into(), lan, crab_nat::InternetProtocol::Udp, NonZeroU16::new(port).unwrap(), opts).await {
        Ok(m) => {
            println!("PCP/NAT-PMP: {:?} external port {} lifetime {} s ({:.0} ms)", m.mapping_type(), m.external_port(), m.lifetime(), crate::ms(t.elapsed()));
            match m.try_drop().await {
                Ok(()) => println!("PCP/NAT-PMP: removed"),
                Err((e, _)) => println!("PCP/NAT-PMP: REMOVE FAILED {e:?} (lifetime ends by itself)"),
            }
        }
        Err(e) => println!("PCP/NAT-PMP: no mapping ({e:?}) after {:.0} ms", crate::ms(t.elapsed())),
    }
    // NAT-PMP directly (crab_nat does not fall back after a PCP timeout): first a read-only query
    let t = Instant::now();
    println!("NAT-PMP external address: {:?} ({:.0} ms)", crab_nat::natpmp::external_address(IpAddr::V4(GATEWAY).into(), None).await, crate::ms(t.elapsed()));
    let t = Instant::now();
    let opts = crab_nat::PortMappingOptions { external_port: NonZeroU16::new(port), lifetime_seconds: Some(3600), timeout_config: None };
    match crab_nat::natpmp::port_mapping(IpAddr::V4(GATEWAY).into(), crab_nat::InternetProtocol::Udp, NonZeroU16::new(port).unwrap(), opts).await {
        Ok(m) => {
            println!("NAT-PMP: external port {} lifetime {} s ({:.0} ms)", m.external_port(), m.lifetime(), crate::ms(t.elapsed()));
            match m.try_drop().await {
                Ok(()) => println!("NAT-PMP: removed"),
                Err((e, _)) => println!("NAT-PMP: REMOVE FAILED {e:?} (lifetime ends by itself)"),
            }
        }
        Err(e) => println!("NAT-PMP: no mapping ({e:?}) after {:.0} ms", crate::ms(t.elapsed())),
    }
    drop(local);
}
