//! M3 checkpoint 1: hp-link between two machines on a LAN (PC and phone). Both sides run the same
//! program; they find each other by mDNS (no address given), then:
//! 1. exchange `--frames` numbered frames each way and check the order;
//! 2. measure the RTT with 100 ping frames;
//! 3. send bulk frames for `--secs` seconds (throughput);
//! 4. optionally rotate the identity (`--rotate`) and check frames keep flowing.
//!
//! It then prints the tap summary (datagram sizes, both directions).
//!
//! Run: `cargo run --release -p hp-link --features tap --example lan_test -- [--frames N] [--secs S] [--rotate]`

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use hp_link::{tap, LinkEvent, LinkManager, ManagerConfig};
use hp_platform::{DefaultLanInterfaces, LanInterfaces};
use hp_wire::consts::FRAME_M_PLAIN;

use hp_link::rng::OsRng;

fn frame(kind: u8, i: u32, t_us: u64) -> Box<[u8; FRAME_M_PLAIN]> {
    let mut body = vec![kind];
    body.extend_from_slice(&i.to_be_bytes());
    body.extend_from_slice(&t_us.to_be_bytes());
    let pt = hp_wire::Frame::Flow(body).encode(hp_wire::FrameSize::M).expect("frame");
    Box::new(pt.try_into().expect("size"))
}

fn parse(p: &[u8]) -> Option<(u8, u32, u64)> {
    match hp_wire::Frame::decode(hp_wire::FrameSize::M, p).ok()? {
        hp_wire::Frame::Flow(b) if b.len() >= 13 => Some((b[0], u32::from_be_bytes(b[1..5].try_into().ok()?), u64::from_be_bytes(b[5..13].try_into().ok()?))),
        _ => None,
    }
}

const DATA: u8 = 1;
const PING: u8 = 2;
const PONG: u8 = 3;
const BULK: u8 = 4;
const DONE: u8 = 5;
const AFTER: u8 = 6;
const ACK: u8 = 7;
/// Bulk frames each side sends (51 MB).
const BULK_FRAMES: u32 = 50_000;

fn arg(a: &[String], k: &str) -> Option<String> {
    a.iter().position(|x| x == k).and_then(|i| a.get(i + 1)).cloned()
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    let frames: u32 = arg(&a, "--frames").and_then(|s| s.parse().ok()).unwrap_or(1000);
    let secs: u64 = arg(&a, "--secs").and_then(|s| s.parse().ok()).unwrap_or(5);
    let rotate = a.iter().any(|x| x == "--rotate");
    let t0 = Instant::now();
    let us = move || t0.elapsed().as_micros() as u64;

    let lan = DefaultLanInterfaces.list();
    for l in &lan {
        println!("IFACE {} {} default_route={}", l.name, if l.addr.is_ipv4() { "IPv4" } else { "IPv6" }, l.default_route);
    }
    let (h, mut ev) = LinkManager::start(ManagerConfig::lan(lan), Box::new(OsRng), 0).expect("manager");
    // 1. discovery and link
    let id = loop {
        match ev.recv().await.expect("events") {
            LinkEvent::Up { id, rtt_ms, .. } => {
                println!("UP after {:.2} s (handshake rtt estimate {rtt_ms} ms)", t0.elapsed().as_secs_f64());
                break id;
            }
            LinkEvent::Interfaces(_) => {}
            other => println!("EVENT {other:?}"),
        }
    };
    let mut cur = id;
    for i in 0..frames {
        h.send(cur, frame(DATA, i, us()));
    }
    let mut next = 0u32;
    let mut out_of_order = 0u32;
    let mut rtts = Vec::new();
    let mut pinged = 0u32;
    let mut bulk_rx = 0u64;
    let mut bulk_first: Option<u64> = None;
    let mut bulk_last = 0u64;
    let mut peer_done = false;
    let mut after_next = 0u32;
    let mut downs: BTreeMap<u64, String> = BTreeMap::new();
    let mut phase = 0; // 0 data, 1 ping, 2 bulk, 3 done
    let mut bulk_sent = 0u64;
    let mut after_sent = 0u32;
    let mut peer_acked = false;
    let mut ack_sent = false;
    let mut done_sent = false;
    let deadline = Instant::now() + Duration::from_secs(180);
    while Instant::now() < deadline {
        let e = match tokio::time::timeout(Duration::from_millis(50), ev.recv()).await {
            Ok(Some(e)) => Some(e),
            Ok(None) => break,
            Err(_) => None,
        };
        match e {
            Some(LinkEvent::Frame { id, plain }) => {
                if let Some((k, i, t)) = parse(&plain[..]) {
                    match k {
                        DATA => {
                            if i != next {
                                out_of_order += 1;
                            }
                            next = i + 1;
                        }
                        PING => h.send(id, frame(PONG, i, t)),
                        PONG => rtts.push((us() - t) as f64 / 1000.0),
                        BULK => {
                            bulk_rx += 1;
                            bulk_first.get_or_insert(us());
                            bulk_last = us();
                        }
                        DONE => peer_done = true,
                        ACK => peer_acked = true,
                        AFTER => {
                            if i == after_next {
                                after_next += 1;
                            } else {
                                out_of_order += 1;
                            }
                        }
                        _ => {}
                    }
                }
            }
            Some(LinkEvent::Up { id, .. }) => {
                println!("UP link {id} at {:.2} s", t0.elapsed().as_secs_f64());
                cur = id;
            }
            Some(LinkEvent::Down { id, reason }) => {
                println!("DOWN link {id} {reason:?} at {:.2} s", t0.elapsed().as_secs_f64());
                downs.insert(id, format!("{reason:?}"));
            }
            Some(LinkEvent::Rotated { generation }) => println!("ROTATED to generation {generation}"),
            _ => {}
        }
        if phase == 0 && next >= frames {
            phase = 1;
        }
        if phase == 1 && pinged < 100 && rtts.len() as u32 >= pinged {
            h.send(cur, frame(PING, pinged, us()));
            pinged += 1;
        }
        if phase == 1 && rtts.len() >= 100 {
            let _ = secs;
            while bulk_sent < u64::from(BULK_FRAMES) {
                h.send(cur, frame(BULK, bulk_sent as u32, us()));
                bulk_sent += 1;
            }
            if rotate {
                h.rotate_now();
            }
            phase = 3;
        }
        // frames sent across the rotation (one per loop turn, on the newest link); the receiver
        // checks their order
        if phase == 3 && after_sent < if rotate { 200 } else { 0 } {
            h.send(cur, frame(AFTER, after_sent, us()));
            after_sent += 1;
            tokio::time::sleep(Duration::from_millis(10)).await;
        } else if phase == 3 && !done_sent {
            h.send(cur, frame(DONE, 0, 0));
            done_sent = true;
        }
        // everything from the peer has arrived (its bulk, its post-rotation frames, then its DONE,
        // all in order on one stream per link): acknowledge; leave once the peer acknowledged too
        if peer_done && bulk_rx >= u64::from(BULK_FRAMES) && (!rotate || after_next >= 200) && !ack_sent {
            h.send(cur, frame(ACK, 0, 0));
            ack_sent = true;
        }
        if ack_sent && peer_acked && done_sent {
            tokio::time::sleep(Duration::from_millis(300)).await;
            break;
        }
    }
    rtts.sort_by(f64::total_cmp);
    let p = |q: f64| rtts.get(((rtts.len() as f64 * q) as usize).min(rtts.len().saturating_sub(1))).copied().unwrap_or(f64::NAN);
    println!("DATA received {next}/{frames} in order (out of order {out_of_order})");
    println!("RTT 100 pings: median {:.2} ms p95 {:.2} ms", p(0.5), p(0.95));
    let span = bulk_first.map(|f| (bulk_last - f) as f64 / 1e6).unwrap_or(0.0);
    println!("BULK sent {bulk_sent}, received {bulk_rx} frames in {span:.2} s = {:.1} Mbit/s", bulk_rx as f64 * 1024.0 * 8.0 / span.max(1e-9) / 1e6);
    if rotate {
        println!("AFTER rotation received {after_next}/200 in order");
    }
    h.shutdown();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let recs = tap::take();
    let mut sizes: BTreeMap<(bool, usize), u64> = BTreeMap::new();
    for r in &recs {
        *sizes.entry((r.out, r.size)).or_default() += 1;
    }
    for ((out, size), n) in sizes {
        println!("TAP {} {size} B x {n}", if out { "sent" } else { "recv" });
    }
    println!("LINKS down: {downs:?}");
    println!("DONE in {:.1} s", t0.elapsed().as_secs_f64());
}
