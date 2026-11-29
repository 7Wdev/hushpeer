//! `hp-sim` binary (spec §12.1).
//!
//! ```text
//! hp-sim a1 [--seeds 1,2,3] [--online 0,0.1,0.3] [--easy] [--mode device|link|unlimited|all]
//!           [--acks production|gossip|both] [--skew-min 0] [--no-tap]
//! ```

use std::time::Instant;

use hp_sim::sim::{AckRule, Config, LinkMode, Metrics, Sim};

fn arg<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(|s| s.as_str())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn line(name: &str, ms: &[Metrics], secs: f64) {
    let n = ms.len() as f64;
    let avg = |f: &dyn Fn(&Metrics) -> f64| ms.iter().map(f).sum::<f64>() / n;
    println!(
        "{name:<52} {:>6.1}% {:>7.1} {:>7.1} {:>6.2} {:>8.0} {:>7.0} {:>5.1}% {:>6} {:>6} {:>5} {:>5.0}s",
        avg(&|m| m.delivered_pct()),
        avg(&|m| m.median_delay()),
        avg(&|m| m.tx_per_msg()),
        avg(&|m| m.false_handovers as f64 / m.msgs as f64),
        avg(&|m| m.mean_contact_bytes()),
        avg(&|m| m.p95_contact_bytes() as f64),
        ms.iter().map(|m| m.max_fill_pct).fold(0.0, f64::max),
        ms.iter().map(|m| m.token_refusals).sum::<u64>(),
        ms.iter().map(|m| m.quota_violations).sum::<u64>(),
        ms.iter().map(|m| m.tap_hits.len()).sum::<usize>(),
        secs
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("a1");
    if cmd != "a1" {
        eprintln!("usage: hp-sim a1 [options]");
        std::process::exit(2);
    }
    let seeds: Vec<u64> = arg(&args, "--seeds").unwrap_or("1,2,3").split(',').filter_map(|s| s.parse().ok()).collect();
    let onlines: Vec<f64> = arg(&args, "--online").unwrap_or("0").split(',').filter_map(|s| s.parse().ok()).collect();
    let easy = args.iter().any(|a| a == "--easy");
    let modes: Vec<LinkMode> = match arg(&args, "--mode").unwrap_or("device") {
        "link" => vec![LinkMode::BtLink],
        "unlimited" => vec![LinkMode::Unlimited],
        "all" => vec![LinkMode::BtDevice, LinkMode::BtLink, LinkMode::Unlimited],
        _ => vec![LinkMode::BtDevice],
    };
    let ackss: Vec<AckRule> = match arg(&args, "--acks").unwrap_or("production") {
        "gossip" => vec![AckRule::Gossip],
        "both" => vec![AckRule::Production, AckRule::Gossip],
        _ => vec![AckRule::Production],
    };
    let skew_min: u64 = arg(&args, "--skew-min").and_then(|s| s.parse().ok()).unwrap_or(0);
    let tap = !args.iter().any(|a| a == "--no-tap");
    let twice = args.iter().any(|a| a == "--twice");
    let relearn = args.iter().any(|a| a == "--diag-relearn");
    println!(
        "{:<52} {:>7} {:>7} {:>7} {:>6} {:>8} {:>7} {:>6} {:>6} {:>6} {:>5} {:>6}",
        "scenario", "deliv", "med min", "tx/msg", "fp/msg", "B/cont", "p95 B", "fill", "tokref", "quota", "tap", "time"
    );
    for &online in &onlines {
        for &mode in &modes {
            for &acks in &ackss {
                let t = Instant::now();
                let run = |seed: u64| {
                    let (s, roam) = if easy { (seed + 100, 0.15) } else { (seed, 0.05) };
                    let mut c = Config::a1(s, roam, online, mode, acks);
                    c.clock_skew_ms = skew_min * 60_000;
                    c.wire_tap = tap;
                    c.relearn_standing = relearn;
                    Sim::new(c).run()
                };
                let ms: Vec<Metrics> = std::thread::scope(|sc| {
                    let hs: Vec<_> = seeds.iter().map(|&s| sc.spawn(move || run(s))).collect();
                    hs.into_iter().map(|h| h.join().expect("seed thread")).collect()
                });
                let name = format!("{}{:.0}% online, {:?}, {:?} acks{}", if easy { "easy 15% roam, " } else { "" }, online * 100.0, mode, acks, if skew_min > 0 { format!(", clocks ±{skew_min} min") } else { String::new() }) + if relearn { ", DIAG relearn" } else { "" };
                line(&name, &ms, t.elapsed().as_secs_f64());
                for (s, m) in seeds.iter().zip(&ms) {
                    let cases: Vec<String> = m.tx_by_case.iter().map(|(k, v)| format!("{k} {:.2}", *v as f64 / m.msgs as f64)).collect();
                    let hops_max = m.hops_used.keys().max().copied().unwrap_or(0);
                    let mut hv: Vec<(u8, u64)> = m.hops_used.iter().map(|(k, v)| (*k, *v)).collect();
                    hv.sort();
                    println!(
                        "    seed {s}: delivered {}/{}  tx/case [{}]  probes {} dead-ends {}  acks req {} ok {}  hops max {hops_max} dist {:?}  interest {}B  sketch {}B max  hash {}",
                        m.delivered,
                        m.msgs,
                        cases.join(", "),
                        m.probes,
                        m.dead_ends,
                        m.ack_requests,
                        m.acks_verified,
                        hv,
                        m.interest_bytes.0 / m.interest_bytes.1.max(1),
                        m.sketch_bytes.2,
                        &hex(&m.result_hash())[..16]
                    );
                    let u = m.undelivered_diag;
                    println!("    seed {s}: undelivered {} (held by someone {}, by a chosen mailbox {}, holders {})", u.0, u.1, u.2, u.3);
                    for h in m.tap_hits.iter().take(3) {
                        println!("    TAP: {h}");
                    }
                }
                if twice {
                    let again: Vec<Metrics> = seeds.iter().map(|&s| run(s)).collect();
                    let same = ms.iter().zip(&again).all(|(a, b)| a.result_hash() == b.result_hash());
                    println!("    determinism (check 9): second run {}", if same { "identical" } else { "DIFFERENT" });
                }
            }
        }
    }
}
