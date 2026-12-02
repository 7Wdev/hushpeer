//! M4 C2, tiers 1–2 on one machine: two internet nodes on a local DHT testnet publish presence,
//! look each other up, race, and attach the winning QUIC link to their link managers; frames
//! flow; when the link is closed the race reconnects.

use std::net::{IpAddr, Ipv4Addr, SocketAddrV4};
use std::time::Duration;

use hp_crypto::test_rng::TestRng;
use hp_crypto::{HybridSigningKey, SecretBytes};
use hp_link::{LinkEvent, LinkKind, LinkManager, ManagerConfig};
use hp_net::node::{self, ContactDevice, NetCmd, NetConfig, NetEvent, Own};
use hp_wire::consts::FRAME_M_PLAIN;
use n0_mainline::Testnet;
use tokio::sync::mpsc::UnboundedReceiver;

fn frame(i: u32) -> Box<[u8; FRAME_M_PLAIN]> {
    let pt = hp_wire::Frame::Flow(i.to_be_bytes().to_vec()).encode(hp_wire::FrameSize::M).unwrap();
    Box::new(pt.try_into().unwrap())
}

fn decode(p: &[u8]) -> Option<u32> {
    match hp_wire::Frame::decode(hp_wire::FrameSize::M, p).ok()? {
        hp_wire::Frame::Flow(b) if b.len() == 4 => Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]])),
        _ => None,
    }
}

fn mcfg() -> ManagerConfig {
    let mut c = ManagerConfig::lan(Vec::new());
    c.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
    c.discovery = false;
    c.rotation = Duration::from_secs(3600);
    c
}

async fn up(rx: &mut UnboundedReceiver<LinkEvent>, secs: u64) -> (u64, [u8; 32]) {
    loop {
        match tokio::time::timeout(Duration::from_secs(secs), rx.recv()).await.expect("Up in time").expect("closed") {
            LinkEvent::Up { id, peer, kind: LinkKind::Internet, .. } => return (id, peer),
            _ => continue,
        }
    }
}

struct Dev {
    dsk_seed: [u8; 64],
    addr_key: [u8; 32],
    device_id: [u8; 16],
}

impl Dev {
    fn new(i: u8) -> Self {
        Self { dsk_seed: [i; 64], addr_key: [i ^ 0x55; 32], device_id: [i; 16] }
    }
    fn own(&self) -> Own {
        Own { dsk_seed: SecretBytes::from_array(self.dsk_seed), addr_key: SecretBytes::from_array(self.addr_key), device_id: self.device_id }
    }
    fn contact(&self) -> ContactDevice {
        let dsk = HybridSigningKey::from_seed(SecretBytes::from_array(self.dsk_seed));
        ContactDevice { account: [self.device_id[0]; 32], device_id: self.device_id, a: dsk.verifying_key().ed25519(), addr_key: SecretBytes::from_array(self.addr_key) }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_nodes_find_and_link_over_the_dht_and_relink_after_a_drop() {
    let _ = TestRng::seeded(0);
    let net = Testnet::new(6).await.expect("testnet");
    let (ma, mut ae) = LinkManager::start(mcfg(), Box::new(TestRng::seeded(1)), 0).unwrap();
    let (mb, mut be) = LinkManager::start(mcfg(), Box::new(TestRng::seeded(2)), 0).unwrap();
    let (da, db) = (Dev::new(1), Dev::new(2));
    let (pa, pb) = (47391u16, 47392u16);
    let start = |port: u16, links| {
        let bootstrap = net.bootstrap.clone();
        async move {
            let (etx, erx) = tokio::sync::mpsc::unbounded_channel::<NetEvent>();
            let cfg = NetConfig { bootstrap: Some(bootstrap), port, advertise: Some(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)), ..NetConfig::new(false) };
            (node::start(cfg, links, etx).await.expect("start"), erx)
        }
    };
    let (na, mut ea) = start(pa, ma.clone()).await;
    let (nb, mut eb) = start(pb, mb.clone()).await;
    na.send(NetCmd::SetOwn(da.own()));
    nb.send(NetCmd::SetOwn(db.own()));
    // both presences are on the DHT before either side looks (otherwise the first lookup misses
    // and the next is LEG_REPROBE later)
    for e in [&mut ea, &mut eb] {
        loop {
            match tokio::time::timeout(Duration::from_secs(30), e.recv()).await.expect("published").expect("events") {
                NetEvent::Published { ok, ms } => {
                    assert!(ok, "publish");
                    eprintln!("published in {ms} ms");
                    break;
                }
                _ => continue,
            }
        }
    }
    na.send(NetCmd::SetContacts(vec![db.contact()]));
    nb.send(NetCmd::SetContacts(vec![da.contact()]));
    let t = std::time::Instant::now();
    // either side may win the race; each manager reports one Internet link
    let (ida, peer_b) = up(&mut ae, 60).await;
    let (idb, peer_a) = up(&mut be, 60).await;
    eprintln!("internet link after {:?}", t.elapsed());
    na.send(NetCmd::LinkUp { id: ida, peer: peer_b });
    nb.send(NetCmd::LinkUp { id: idb, peer: peer_a });
    // exactly one link: no second Up on either side (a duplicate would be closed, not reported)
    tokio::time::sleep(Duration::from_secs(5)).await;
    for (rx, name) in [(&mut ae, "A"), (&mut be, "B")] {
        while let Ok(e) = rx.try_recv() {
            match &e {
                LinkEvent::Up { id, .. } => eprintln!("{name}: Up id {id}"),
                LinkEvent::Down { id, reason } => eprintln!("{name}: Down id {id} {reason:?}"),
                _ => {}
            }
            assert!(!matches!(e, LinkEvent::Up { .. }), "a second link on {name}");
        }
    }
    for i in 0..100 {
        ma.send(ida, frame(i));
    }
    let mut next = 0;
    while next < 100 {
        if let LinkEvent::Frame { plain, .. } = tokio::time::timeout(Duration::from_secs(10), be.recv()).await.unwrap().unwrap()
            && let Some(i) = decode(&plain[..])
        {
            assert_eq!(i, next);
            next += 1;
        }
    }
    // the link drops: both races restart and a new link comes up
    let tc = std::time::Instant::now();
    ma.close(ida);
    let mut downs = 0;
    while downs < 1 {
        match tokio::time::timeout(Duration::from_secs(10), ae.recv()).await.unwrap().unwrap() {
            LinkEvent::Down { id, reason } => {
                eprintln!("A: Down id {id} {reason:?} at {:?}", tc.elapsed());
                na.send(NetCmd::LinkDown { id });
                downs += 1;
            }
            LinkEvent::Up { id, .. } => eprintln!("A: Up id {id} at {:?} (before the Down)", tc.elapsed()),
            _ => {}
        }
    }
    loop {
        match tokio::time::timeout(Duration::from_secs(10), be.recv()).await.unwrap().unwrap() {
            LinkEvent::Down { id, reason } => {
                eprintln!("B: Down id {id} {reason:?} at {:?}", tc.elapsed());
                nb.send(NetCmd::LinkDown { id });
                break;
            }
            LinkEvent::Up { id, .. } => eprintln!("B: Up id {id} at {:?} (before the Down)", tc.elapsed()),
            _ => {}
        }
    }
    let (ida2, _) = up(&mut ae, 90).await;
    eprintln!("re-linked (A id {ida2}, was {ida}) {:?} after the close", tc.elapsed());
    assert_ne!(ida2, ida);
    na.send(NetCmd::Shutdown(None));
    nb.send(NetCmd::Shutdown(None));
    ma.shutdown();
    mb.shutdown();
}
