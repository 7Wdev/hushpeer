//! M4 benchmarks (brief step 3 item 9; acceptance gaps item 9): start-up to "reachable", presence
//! publish and lookup, time to connect per tier, and relay throughput.
//!
//! The network rows run the production `hp-net` node on the simulated internet (`hp-netsim`), so
//! they run the same on the PC and on the phone, with no network of either. Each is given twice:
//! - **sim**: simulated seconds (tokio's paused clock): protocol round trips, timers and polls,
//!   with every packet taking the simulator's fixed latency;
//! - **wall**: real time for the same run, which is the CPU the node spends (crypto, QUIC,
//!   proofs of work at the test difficulty).
//!
//! Real networks add their round trips to "sim", and the simulated DHT answers at once (live DHT
//! figures: spec §13). "Linked by" names the dial that made the link; a tier-3 connection is a
//! knock dial after the target's anchor forwarded the punch request ("punch-on-request").
//! The relay's proof of work runs at 4 bits here
//! (tests' difficulty), not `RELAY_POW_BITS`; its production cost is a separate CPU row.

use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use hp_crypto::test_rng::TestRng;
use hp_crypto::{BlindingFactor, HybridSigningKey, SecretBytes};
use hp_link::{LinkEvent, LinkKind};
use hp_net::node::{ContactDevice, NetCmd, NetConfig, NetEvent, Own};
use hp_net::presence;
use hp_netsim::{Filtering, HostId, Mapping, NatCfg, SimDhtStore, SimNode, World};
use hp_wire::consts::FRAME_M_PLAIN;
use hp_wire::{NatClass, PresencePlain};
use tokio::sync::mpsc::UnboundedReceiver;

fn med_us(iters: u32, rounds: usize, mut f: impl FnMut()) -> f64 {
    for _ in 0..iters.min(10) {
        f();
    }
    let mut v: Vec<f64> = (0..rounds)
        .map(|_| {
            let t = Instant::now();
            for _ in 0..iters {
                f();
            }
            t.elapsed().as_secs_f64() * 1e6 / f64::from(iters)
        })
        .collect();
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn median(mut v: Vec<f64>) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// "median (min–max)" of simulated seconds: with few runs the median mostly shows where the
/// node's internal ticks (250 ms, 500 ms) fell, so the spread is printed too.
fn spread(v: &[f64]) -> String {
    let lo = v.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    format!("{:.2} ({lo:.2}–{hi:.2})", median(v.to_vec()))
}

fn row(name: &str, v: String, note: &str) {
    println!("{name:<56} {v:>24}  {note}");
}

fn own(seed: u8) -> Own {
    Own { dsk_seed: SecretBytes::from_array([seed; 64]), addr_key: SecretBytes::from_array([seed ^ 0x55; 32]), device_id: [seed; 16] }
}

fn contact(seed: u8) -> ContactDevice {
    let dsk = HybridSigningKey::from_seed(SecretBytes::from_array([seed; 64]));
    ContactDevice { account: [seed; 32], device_id: [seed; 16], a: dsk.verifying_key().ed25519(), addr_key: SecretBytes::from_array([seed ^ 0x55; 32]) }
}

fn cfg(relay: bool) -> NetConfig {
    let mut c = NetConfig::new(false);
    c.relay = relay;
    c.pow_bits = 4;
    c
}

#[derive(Clone, Copy)]
enum Place {
    Public,
    PortRestricted,
    Symmetric,
}

fn place(world: &World, p: Place, i: u8) -> HostId {
    let public = Ipv4Addr::new(192, 0, 2, 10 + i);
    let nat = |m, f| world.add_nat(NatCfg::new(m, f), public, None);
    match p {
        Place::Public => world.add_host(Ipv4Addr::new(203, 0, 113, 10 + i), None),
        Place::PortRestricted => world.add_host(Ipv4Addr::new(10, 0, 0, 2), Some(nat(Mapping::EndpointIndependent, Filtering::AddressPortDependent))),
        Place::Symmetric => world.add_host(Ipv4Addr::new(10, 0, 0, 2), Some(nat(Mapping::AddressPortDependent, Filtering::AddressPortDependent))),
    }
}

/// A paused-clock runtime, as in the simulator's tests.
fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().start_paused(true).build().expect("runtime")
}

async fn ev(rx: &mut UnboundedReceiver<NetEvent>, secs: u64, mut f: impl FnMut(&NetEvent) -> bool) -> bool {
    let end = tokio::time::Instant::now() + Duration::from_secs(secs);
    loop {
        match tokio::time::timeout_at(end, rx.recv()).await {
            Ok(Some(e)) if f(&e) => return true,
            Ok(Some(_)) => continue,
            _ => return false,
        }
    }
}

async fn up(rx: &mut UnboundedReceiver<LinkEvent>, secs: u64, kind: LinkKind) -> Option<u64> {
    let end = tokio::time::Instant::now() + Duration::from_secs(secs);
    loop {
        match tokio::time::timeout_at(end, rx.recv()).await {
            Ok(Some(LinkEvent::Up { id, kind: k, .. })) if k == kind => return Some(id),
            Ok(Some(_)) => continue,
            _ => return None,
        }
    }
}

/// (sim s, wall s) of a start to the first presence record published after the reflexive address
/// is known; and the put's own sim ms.
fn startup(p: Place) -> Option<(f64, f64, f64)> {
    rt().block_on(async {
        let world = World::new();
        let store = SimDhtStore::new(&world);
        let h = place(&world, p, 1);
        let (t, w) = (tokio::time::Instant::now(), Instant::now());
        let mut n = SimNode::start(&world, &store, h, cfg(false), 1);
        n.net.send(NetCmd::SetOwn(own(1)));
        // reachable: a presence record published once the node knows its reflexive address (an
        // earlier record carries no address)
        let mut put_ms = f64::NAN;
        let mut reflexive = false;
        let ok = ev(&mut n.events, 60, |e| match e {
            NetEvent::Reflexive { .. } => {
                reflexive = true;
                false
            }
            NetEvent::Published { ok: true, ms } if reflexive => {
                put_ms = *ms as f64;
                true
            }
            _ => false,
        })
        .await;
        let r = ok.then(|| (t.elapsed().as_secs_f64(), w.elapsed().as_secs_f64(), put_ms));
        n.shutdown();
        r
    })
}

/// One connection: A knows B (and B knows A if `mutual`); a relay if `relay`. Returns (sim s,
/// wall s, the tiers that dialed successfully, the presence lookups' sim ms) from `SetContacts`
/// to the link at B; with `frames`, then sends that many frames A → B over it and returns the
/// transfer's (sim s, wall s) too.
struct Conn {
    sim: f64,
    wall: f64,
    tiers: Vec<String>,
    lookups_ms: Vec<f64>,
    transfer: Option<(f64, f64)>,
}

fn connect(a: Place, b: Place, relay: bool, mutual: bool, frames: u32) -> Option<Conn> {
    rt().block_on(async {
        let world = World::new();
        let store = SimDhtStore::new(&world);
        let (ha, hb) = (place(&world, a, 1), place(&world, b, 2));
        let mut r = relay.then(|| SimNode::start(&world, &store, world.add_host(Ipv4Addr::new(203, 0, 113, 200), None), cfg(true), 9));
        let mut na = SimNode::start(&world, &store, ha, cfg(false), 1);
        let mut nb = SimNode::start(&world, &store, hb, cfg(false), 2);
        if let Some(r) = &r {
            r.net.send(NetCmd::SetOwn(own(9)));
        }
        na.net.send(NetCmd::SetOwn(own(1)));
        nb.net.send(NetCmd::SetOwn(own(2)));
        if let Some(r) = r.as_mut() {
            ev(&mut r.events, 60, |e| matches!(e, NetEvent::RelayReady { .. })).await;
            ev(&mut nb.events, 120, |e| matches!(e, NetEvent::Anchored { .. })).await;
            ev(&mut na.events, 120, |e| matches!(e, NetEvent::Anchored { .. })).await;
        }
        ev(&mut nb.events, 30, |e| matches!(e, NetEvent::Published { ok: true, .. })).await;
        ev(&mut na.events, 30, |e| matches!(e, NetEvent::Published { ok: true, .. })).await;
        while nb.link_events.try_recv().is_ok() {}
        while na.link_events.try_recv().is_ok() {}
        while na.events.try_recv().is_ok() {}
        while nb.events.try_recv().is_ok() {}
        let (t, w) = (tokio::time::Instant::now(), Instant::now());
        na.net.send(NetCmd::SetContacts(vec![contact(2)]));
        if mutual {
            nb.net.send(NetCmd::SetContacts(vec![contact(1)]));
        }
        let kind = if matches!((a, b), (Place::Symmetric, Place::Symmetric)) { LinkKind::PeerRelay } else { LinkKind::Internet };
        let ida = if kind == LinkKind::PeerRelay { up(&mut na.link_events, 60, kind).await } else { None };
        let idb = up(&mut nb.link_events, 60, kind).await;
        let (sim, wall) = (t.elapsed().as_secs_f64(), w.elapsed().as_secs_f64());
        let mut tiers = Vec::new();
        let mut lookups_ms = Vec::new();
        for rx in [&mut na.events, &mut nb.events] {
            while let Ok(e) = rx.try_recv() {
                match e {
                    NetEvent::Dialed { tier, ok: true, .. } => tiers.push(format!("{tier:?}")),
                    NetEvent::Looked { found: true, ms } => lookups_ms.push(ms as f64),
                    NetEvent::PunchedOnRequest => tiers.push("punch-on-request".into()),
                    _ => {}
                }
            }
        }
        tiers.sort();
        tiers.dedup();
        let mut transfer = None;
        if frames > 0
            && let (Some(ida), Some(_)) = (ida, idb)
        {
            let (t, w) = (tokio::time::Instant::now(), Instant::now());
            for i in 0..frames {
                let pt = hp_wire::Frame::Flow(i.to_be_bytes().to_vec()).encode(hp_wire::FrameSize::M).ok()?;
                na.links.send(ida, Box::new(<[u8; FRAME_M_PLAIN]>::try_from(pt.as_slice()).ok()?));
            }
            let mut got = 0;
            let end = tokio::time::Instant::now() + Duration::from_secs(300);
            while got < frames {
                match tokio::time::timeout_at(end, nb.link_events.recv()).await {
                    Ok(Some(LinkEvent::Frame { .. })) => got += 1,
                    Ok(Some(_)) => {}
                    _ => break,
                }
            }
            if got == frames {
                transfer = Some((t.elapsed().as_secs_f64(), w.elapsed().as_secs_f64()));
            }
        }
        for n in [Some(&na), Some(&nb), r.as_ref()].into_iter().flatten() {
            n.shutdown();
        }
        idb.map(|_| Conn { sim, wall, tiers, lookups_ms, transfer })
    })
}

pub fn run(quick: bool) {
    let runs = if quick { 1 } else { 9 };
    println!();
    println!("M4  internet (production hp-net on the simulated internet; sim = simulated s, wall = real s; median of {runs})");
    println!("{:<56} {:>24}  note", "operation", "measured");

    // ---------------------------------------------------------------- presence, CPU
    let mut rng = TestRng::seeded(4);
    let dsk = HybridSigningKey::from_seed(SecretBytes::from_array([3; 64]));
    let addr_key = SecretBytes::from_array([7u8; 32]);
    let device_id = [5u8; 16];
    let epoch = presence::epoch_of(1_796_000_000);
    let plain = PresencePlain { timestamp: 1_796_000_000, nat_class: NatClass::PortRestricted, ipv4: Some(([192, 0, 2, 1], 40000)), mapped_port: Some(40001), ipv6: Vec::new(), node_key: [9; 32], anchors: Vec::new(), onion: None };
    let sealed = presence::seal(&plain, &addr_key, epoch, &mut rng).ok();
    let us_seal = med_us(200, 9, || {
        let _ = presence::seal(&plain, &addr_key, epoch, &mut rng);
    });
    let us_sign = sealed.as_ref().map_or(f64::NAN, |s| {
        med_us(100, 9, || {
            let _ = presence::signed_item(&dsk, &addr_key, &device_id, epoch, 1, s);
        })
    });
    let a = dsk.verifying_key().ed25519();
    let us_key = med_us(200, 9, || {
        let h = BlindingFactor::derive(&addr_key, &device_id, &a, epoch);
        let _ = a.blind(&h);
    });
    let us_open = sealed.as_ref().map_or(f64::NAN, |s| {
        med_us(200, 9, || {
            let _ = presence::open(s, &addr_key, epoch);
        })
    });
    row("presence publish, CPU: seal the record", format!("{us_seal:.1} µs"), "ChaCha20-Poly1305 under the epoch key");
    row("presence publish, CPU: blind and sign the item", format!("{us_sign:.1} µs"), "blinded Ed25519 key, BEP-44 signature");
    row("presence lookup, CPU: derive the blinded key", format!("{us_key:.1} µs"), "per contact device and epoch");
    row("presence lookup, CPU: open the record", format!("{us_open:.1} µs"), "decode and decrypt");

    // ---------------------------------------------------------------- relay proof of work, CPU
    // the relay hello's proof of work at production difficulty: one Argon2id evaluation each try,
    // 2^RELAY_POW_BITS tries expected (spec §13 item 6: about 43 s on the PC)
    let t = Instant::now();
    let mut n = 0u32;
    while t.elapsed() < Duration::from_secs(2) {
        let _ = hp_crypto::argon2id(hp_crypto::Argon2Profile::RequestWork, &n.to_be_bytes(), &[0u8; hp_crypto::params::ARGON2_SALT_LEN]);
        n += 1;
    }
    let per = t.elapsed().as_secs_f64() / f64::from(n.max(1));
    let bits = hp_wire::consts::RELAY_POW_BITS;
    row("relay identity proof of work, expected", format!("{:.1} s", per * f64::from(1u32 << bits)), &format!("{:.1} ms per Argon2id try × 2^{bits} tries", per * 1e3));

    // ---------------------------------------------------------------- start-up to reachable
    for (name, p) in [("start-up to reachable (presence published), public", Place::Public), ("start-up to reachable, behind a port-restricted NAT", Place::PortRestricted)] {
        let v: Vec<(f64, f64, f64)> = (0..runs).filter_map(|_| startup(p)).collect();
        let sims: Vec<f64> = v.iter().map(|x| x.0).collect();
        let wall = median(v.iter().map(|x| x.1).collect());
        row(name, format!("sim {} s", spread(&sims)), &format!("wall {:.1} ms; {}/{runs} runs", wall * 1e3, v.len()));
    }

    // ---------------------------------------------------------------- connect per tier
    let cases: [(&str, Place, Place, bool, bool); 4] = [
        ("connect: public ↔ public (presence, direct)", Place::Public, Place::Public, false, false),
        ("connect: tier 4, knock (port-restricted both, no relay)", Place::PortRestricted, Place::PortRestricted, false, true),
        ("connect: tier 3, punch via B's anchor (one-sided)", Place::PortRestricted, Place::PortRestricted, true, false),
        ("connect: tier 5, relayed (symmetric both)", Place::Symmetric, Place::Symmetric, true, false),
    ];
    let mut lookups = Vec::new();
    for (name, a, b, relay, mutual) in cases {
        let v: Vec<Conn> = (0..runs).filter_map(|_| connect(a, b, relay, mutual, 0)).collect();
        let tiers: Vec<String> = {
            let mut t: Vec<String> = v.iter().flat_map(|c| c.tiers.clone()).collect();
            t.sort();
            t.dedup();
            t
        };
        lookups.extend(v.iter().flat_map(|c| c.lookups_ms.clone()));
        let sims: Vec<f64> = v.iter().map(|c| c.sim).collect();
        let wall = median(v.iter().map(|c| c.wall).collect());
        row(name, format!("sim {} s", spread(&sims)), &format!("wall {:.1} ms; {}/{runs} linked; linked by {}", wall * 1e3, v.len(), tiers.join(", ")));
    }
    // the simulated DHT answers at once: these lookups show only that they succeed
    row("presence lookups in those runs, found", format!("{}", lookups.len()), "sim DHT answers at once; live DHT: median 268 ms, p95 419 ms (spec §13)");

    // ---------------------------------------------------------------- relay throughput
    let frames = if quick { 500 } else { 20_000 };
    let v: Vec<(f64, f64)> = (0..runs.min(3)).filter_map(|_| connect(Place::Symmetric, Place::Symmetric, true, false, frames).and_then(|c| c.transfer)).collect();
    let bytes = f64::from(frames) * FRAME_M_PLAIN as f64;
    let (sim, wall) = (median(v.iter().map(|x| x.0).collect()), median(v.iter().map(|x| x.1).collect()));
    row(
        "relay throughput, tier 5 (A → R → B)",
        format!("{:.1} MB/s wall", bytes / wall / 1e6),
        &format!("{frames} frames of {FRAME_M_PLAIN} B in {:.2} s wall, {sim:.2} s sim ({:.1} MB/s); {}/{} runs; CPU of all three nodes on one core", wall, bytes / sim / 1e6, v.len(), runs.min(3)),
    );
}
