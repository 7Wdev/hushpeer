//! Tier 4, the DHT knock (HLD §7.3), on one socket shared by the DHT and the punch datagrams.
//!
//! dht-punch knock --role a|b --secret S --attempts N [--start K] [--window 60]
//!
//! Both sides run the same command (roles a and b). For attempt k each side announces on the
//! PEER's knock infohash H(secret ‖ peer role ‖ k) with an implied port (the DHT stores the
//! announcer's reflexive address) and polls `get_peers` on its OWN infohash every 2 s. When it
//! learns the peer's address it sends punch probes (first byte 0x00, outside KRPC) every 100 ms
//! from the DHT socket; a received probe is answered with an ack (first byte 0x01). Success: an
//! ack from the peer. Attempts are aligned by wall clock (`--window` seconds each), so the two
//! machines need no other channel.

use std::collections::BTreeSet;
use std::net::SocketAddrV4;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use n0_mainline::{DatagramHook, Dht, Id};
use sha2::{Digest, Sha512};

fn arg<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(|s| s.as_str())
}

fn infohash(secret: &str, role: &str, k: u64) -> Id {
    let mut h = Sha512::new();
    h.update(b"hushpeer/spike/knock");
    h.update(secret.as_bytes());
    h.update(role.as_bytes());
    h.update(k.to_be_bytes());
    Id::from_bytes(&h.finalize()[..20]).expect("20 bytes")
}

#[derive(Default)]
struct Seen {
    probes_from: BTreeSet<SocketAddrV4>,
    acked: Option<(Instant, SocketAddrV4)>,
    attempt: u64,
}

pub async fn run(args: &[String]) {
    let role = arg(args, "--role").unwrap_or("a").to_string();
    let peer_role = if role == "a" { "b" } else { "a" }.to_string();
    let secret = arg(args, "--secret").unwrap_or("spike").to_string();
    let attempts: u64 = arg(args, "--attempts").and_then(|s| s.parse().ok()).unwrap_or(10);
    let window: u64 = arg(args, "--window").and_then(|s| s.parse().ok()).unwrap_or(60);
    let t = Instant::now();
    let dht = Dht::client().expect("dht");
    let ok = dht.bootstrapped().await.unwrap_or(false);
    let info = dht.info().await.expect("info");
    println!("role {role}: bootstrap {:.0} ms ok {ok}; local {:?} public {:?}", crate::ms(t.elapsed()), info.local_addr(), info.public_address());

    let seen = Arc::new(Mutex::new(Seen::default()));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(u8, u64, SocketAddrV4)>();
    let s2 = seen.clone();
    dht.set_datagram_hook(Some(DatagramHook::new(move |b, from| {
        // 0x00 probe / 0x01 ack, then the attempt number (8 B, big endian)
        if b.len() != 9 || b[0] > 1 {
            return false;
        }
        let k = u64::from_be_bytes(b[1..9].try_into().unwrap_or([0; 8]));
        if let Ok(mut s) = s2.lock()
            && k == s.attempt
        {
            if b[0] == 0 {
                s.probes_from.insert(from);
            } else if s.acked.is_none() {
                s.acked = Some((Instant::now(), from));
            }
        }
        let _ = tx.send((b[0], k, from));
        true
    })))
    .await
    .expect("hook");

    let start_k: u64 = arg(args, "--start").and_then(|s| s.parse().ok()).unwrap_or_else(|| SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() / window + 1).unwrap_or(0));
    let mut ok_n = 0;
    let mut times = Vec::new();
    let mut learn_times = Vec::new();
    for k in start_k..start_k + attempts {
        // wait for the attempt's window to open (both machines use the same clock windows)
        let open = k * window;
        loop {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            if now >= open {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        {
            let mut s = seen.lock().unwrap();
            *s = Seen { attempt: k, ..Default::default() };
        }
        let t0 = Instant::now();
        let deadline = t0 + Duration::from_secs(window - 5);
        let d2 = dht.clone();
        let ih = infohash(&secret, &peer_role, k);
        let ann = tokio::spawn(async move { d2.announce_peer(ih, None).await });
        let mut learned: Option<(Instant, Vec<SocketAddrV4>)> = None;
        let mut last_poll = Instant::now() - Duration::from_secs(10);
        let mut last_probe = Instant::now() - Duration::from_secs(10);
        let mut result = None;
        while Instant::now() < deadline {
            // answer probes, note acks
            while let Ok((kind, kk, from)) = rx.try_recv() {
                if kind == 0 && kk == k {
                    let mut m = vec![1u8];
                    m.extend_from_slice(&k.to_be_bytes());
                    let _ = dht.send_datagram(m, from).await;
                }
            }
            if let Some((at, from)) = seen.lock().unwrap().acked {
                result = Some((at.duration_since(t0), from));
                break;
            }
            if learned.is_none() && last_poll.elapsed() >= Duration::from_secs(2) {
                last_poll = Instant::now();
                if let Ok(mut st) = dht.get_peers(infohash(&secret, &role, k)).await {
                    use futures_lite::StreamExt;
                    let mut found = BTreeSet::new();
                    while let Some(v) = st.next().await {
                        found.extend(v);
                    }
                    if !found.is_empty() {
                        learned = Some((Instant::now(), found.into_iter().collect()));
                    }
                }
            }
            // probe the learned addresses, and any address a probe came from
            if last_probe.elapsed() >= Duration::from_millis(100) {
                last_probe = Instant::now();
                let mut to: BTreeSet<SocketAddrV4> = seen.lock().unwrap().probes_from.clone();
                if let Some((_, a)) = &learned {
                    to.extend(a.iter().copied());
                }
                for a in to {
                    let mut m = vec![0u8];
                    m.extend_from_slice(&k.to_be_bytes());
                    let _ = dht.send_datagram(m, a).await;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let ann_ok = matches!(ann.await, Ok(Ok(_)));
        let learned_s = learned.as_ref().map(|(at, a)| format!("learned {:?} after {:.1} s", a, at.duration_since(t0).as_secs_f64())).unwrap_or("peer address not learned".into());
        match result {
            Some((d, from)) => {
                ok_n += 1;
                times.push(crate::ms(d));
                if let Some((at, _)) = &learned {
                    learn_times.push(crate::ms(at.duration_since(t0)));
                }
                println!("attempt {k}: OK in {:.1} s via {from}; {learned_s}; announce ok {ann_ok}", d.as_secs_f64());
            }
            None => println!("attempt {k}: FAIL; {learned_s}; probes from {:?}; announce ok {ann_ok}", seen.lock().unwrap().probes_from),
        }
    }
    println!("tier 4 ({role}): {ok_n}/{attempts} succeeded");
    crate::stats("time to the peer's ack", &mut times);
    crate::stats("time to learn the peer's address", &mut learn_times);
}
