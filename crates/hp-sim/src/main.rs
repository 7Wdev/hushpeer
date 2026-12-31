//! `hp-sim` binary (spec §12.1).
//!
//! ```text
//! hp-sim a1 [--seeds 1,2,3] [--online 0,0.1,0.3] [--easy] [--mode device|link|unlimited|all]
//!           [--acks production|gossip|both] [--skew-min 0] [--no-tap]
//! hp-sim m9 [--seeds 1] [--devices 200] [--days 7] [--msgs-per-day 400]   (M5a §9.2 M9)
//! hp-sim groups g1|g1b|g1c|g2|g3|g18|dht [--runs 200]   (M5b §12, piece S)
//! ```

mod groups_cmd;

use std::collections::BTreeMap;
use std::time::Instant;

use hp_route::CopyBack;
use hp_wire::consts::HEARD_SATURATION;
use hp_sim::sim::{AckRule, Config, LinkMode, Metrics, Sim};

fn arg<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(|s| s.as_str())
}

/// `--sat-guard N` or `--sat-guard off`: another guard of the heard sketch than production's.
fn sketch_guard(args: &[String]) -> Option<u32> {
    match arg(args, "--sat-guard") {
        None => Some(u32::from(HEARD_SATURATION)),
        Some(s) => s.parse().ok(),
    }
}

/// `--copy-back never|l|both` (production: `l`).
fn copy_back(args: &[String]) -> CopyBack {
    match arg(args, "--copy-back") {
        Some("never") => CopyBack::Never,
        Some("both") => CopyBack::Both,
        _ => CopyBack::L,
    }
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
    if cmd == "groups" {
        return groups_cmd::run(&args[2..]);
    }
    if cmd == "baselines" {
        // check-6 diagnosis (a): the spike's epidemic and spray-and-wait (8 copies), ideal acks,
        // 0 % online, on the sized trace and workload hp-route runs on
        let devices: usize = arg(&args, "--devices").and_then(|s| s.parse().ok()).unwrap_or(2000);
        let seeds: Vec<u64> = arg(&args, "--seeds").map(|s| s.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or(vec![1]);
        let k = (devices as f64 / 200.0).sqrt();
        for seed in seeds {
            let c = Config::a1(seed, 0.05, 0.0, LinkMode::BtDevice, AckRule::Production);
            let tr = hp_sim::model::trace_sized(seed, c.roam, devices, 2000.0 * k, c.steps);
            let su = hp_sim::model::setup_sized(seed, &tr.home, 0.0, 400 * devices / 200, c.gen_until);
            for (name, pr) in [("epidemic", hp_sim::baseline::Proto::Epidemic), ("spray-and-wait L=8", hp_sim::baseline::Proto::SprayWait(8))] {
                let t = Instant::now();
                let s = hp_sim::baseline::run(pr, &tr, &su.msgs);
                println!(
                    "{devices} devices, seed {seed}, {name:<20} delivered {}/{} = {:.1}%  median {:.1} min  tx/msg {:.1}  ({:.0} s)",
                    s.delivered,
                    s.msgs,
                    100.0 * s.delivered as f64 / s.msgs as f64,
                    s.median_min,
                    s.tx as f64 / s.msgs as f64,
                    t.elapsed().as_secs_f64()
                );
            }
        }
        return;
    }
    if cmd == "scale" {
        // check 6: 2 000 devices at the A1 density (area scaled by √10), 4 000 messages
        let devices: usize = arg(&args, "--devices").and_then(|s| s.parse().ok()).unwrap_or(2000);
        let k = (devices as f64 / 200.0).sqrt();
        let mut c = Config::a1(1, 0.05, 0.0, LinkMode::BtDevice, AckRule::Production);
        c.devices = devices;
        c.area = 2000.0 * k;
        c.msgs = 400 * devices / 200;
        c.wire_tap = !args.iter().any(|a| a == "--no-tap");
        c.diag_focus_margin = arg(&args, "--focus-margin").and_then(|s| s.parse().ok()).unwrap_or(0);
        c.diag_focus_fresh = args.iter().any(|a| a == "--focus-fresh");
        c.diag_focus_dev_only = args.iter().any(|a| a == "--focus-dev-only");
        c.diag_no_revisit = !args.iter().any(|a| a == "--allow-revisit");
        c.sketch_guard_pct = sketch_guard(&args);
        println!("    saturation guard {:?} %", c.sketch_guard_pct);
        if c.diag_focus_margin != 0 || c.diag_focus_fresh || c.diag_focus_dev_only || c.diag_no_revisit {
            println!("    DIAG focus margin {} only-fresh {} device-tag-only (d) {} no-revisit (G1) {}", c.diag_focus_margin, c.diag_focus_fresh, c.diag_focus_dev_only, c.diag_no_revisit);
        }
        let t = Instant::now();
        let m = Sim::new(c).run();
        let secs = t.elapsed().as_secs_f64();
        line(&format!("scale: {devices} devices, area {:.0} m, {} msgs", 2000.0 * k, 400 * devices / 200), std::slice::from_ref(&m), secs);
        println!(
            "    contacts {}  mean B/contact {:.0}  p95 {}  interest mean {} B max {} B  sketch reply max {} B  sketch fill {:.1}%  undelivered {:?}",
            m.contacts,
            m.mean_contact_bytes(),
            m.p95_contact_bytes(),
            m.interest_bytes.0 / m.interest_bytes.1.max(1),
            m.interest_bytes.2,
            m.sketch_bytes.2,
            m.sketch_fill.0 / m.sketch_fill.1.max(1) as f64,
            m.undelivered_diag
        );
        let cases: Vec<String> = m.tx_by_case.iter().map(|(k, v)| format!("{k} {:.2}", *v as f64 / m.msgs as f64)).collect();
        println!("    tx/case [{}]  run time {secs:.0} s", cases.join(", "));
        let f = m.f_total.max(1) as f64;
        println!(
            "    focus: F transfers {}  revisit {} ({:.1}%)  straight back {} ({:.1}%)  to chosen mailbox {} ({:.2}%)  to any recipient mailbox {} ({:.2}%)  leaving 0 hops {}",
            m.f_total,
            m.f_revisit,
            100.0 * m.f_revisit as f64 / f,
            m.f_back,
            100.0 * m.f_back as f64 / f,
            m.f_to_chosen_mb,
            100.0 * m.f_to_chosen_mb as f64 / f,
            m.f_to_any_mb,
            100.0 * m.f_to_any_mb as f64 / f,
            m.f_hops_zero
        );
        let mut v: Vec<u32> = m.f_per_bundle.values().copied().collect();
        v.sort_unstable();
        let edges = [1u32, 2, 5, 10, 20, 30, 50, 100, 200, u32::MAX];
        let mut hist = Vec::new();
        let mut lo = 1u32;
        for &e in &edges[1..] {
            let c = v.iter().filter(|&&x| x >= lo && x < e).count();
            hist.push(if e == u32::MAX { format!("{lo}+: {c}") } else { format!("{lo}-{}: {c}", e - 1) });
            lo = e;
        }
        let pct = |q: f64| v.get(((v.len() as f64 * q) as usize).min(v.len().saturating_sub(1))).copied().unwrap_or(0);
        println!(
            "    F per bundle (bundles with ≥1 F: {} of {} msgs): p50 {} p90 {} p99 {} max {}  [{}]",
            v.len(),
            m.msgs,
            pct(0.5),
            pct(0.9),
            pct(0.99),
            v.last().copied().unwrap_or(0),
            hist.join(", ")
        );
        let f = m.f_total.max(1) as f64;
        let com: Vec<String> = m.f_community.iter().map(|((s, r), c)| format!("{}->{} {:.1}%", if *s { "in" } else { "out" }, if *r { "in" } else { "out" }, 100.0 * *c as f64 / f)).collect();
        let ab: Vec<String> = m.f_ab.iter().map(|((a, b), c)| format!("a{a}b{b} {:.1}%", 100.0 * *c as f64 / f)).collect();
        let sl: Vec<String> = m.f_slot.iter().map(|(s, c)| format!("{} {:.1}%", if *s == 0 { "device".to_string() } else { format!("mbox{s}") }, 100.0 * *c as f64 / f)).collect();
        println!("    F by community (sender->receiver, recipient's home) [{}]", com.join(", "));
        println!("    F by recency (a own, b peer; 4 = not heard) [{}]", ab.join(", "));
        println!("    F by tag giving the peer's recency [{}]", sl.join(", "));
        let mut bands: BTreeMap<u32, (u64, u64)> = BTreeMap::new();
        for ((b, t), c) in &m.f_fill {
            let e = bands.entry(*b).or_default();
            if *t { e.0 += c } else { e.1 += c }
        }
        let fb: Vec<String> = bands.iter().map(|(b, (t, fl))| format!("{b}-{}%: {:.1}% of F ({:.0}% true)", b + 9, 100.0 * (*t + *fl) as f64 / f, 100.0 * *t as f64 / (*t + *fl).max(1) as f64)).collect();
        println!("    F by receiver's sketch fill (max of the 2 newest buckets) [{}]", fb.join(", "));
        println!("    F ground truth: receiver met recipient or a chosen mailbox in the last hour {:.1}%, sender {:.1}%", 100.0 * m.f_peer_met as f64 / f, 100.0 * m.f_self_met as f64 / f);
        let hops: Vec<String> = m.hops_used.iter().map(|(h, c)| format!("({h}, {c})")).collect();
        println!("    hops used by delivered copies [{}]", hops.join(", "));
        return;
    }
    if cmd == "check4" {
        // check 4: a small relay quota (64 bundles) and symbol sources; message bundles must never
        // be evicted while a symbol bundle is held
        let mut c = Config::a1(1, 0.05, 0.0, LinkMode::BtDevice, AckRule::Production);
        c.relay_quota = Some(64 * 544);
        c.symbols_per_step = 20;
        c.wire_tap = false;
        c.stays = !args.iter().any(|a| a == "--no-stays");
        c.copy_back = copy_back(&args);
        let t = Instant::now();
        let m = Sim::new(c).run();
        line("check 4: relay quota 64 bundles, 20 symbol bundles per step", std::slice::from_ref(&m), t.elapsed().as_secs_f64());
        println!("    evicted: {} message bundles, {} symbol bundles; message evictions while a symbol was held: {}; quota violations {}", m.evicted_msgs, m.evicted_symbols, m.evict_violations, m.quota_violations);
        return;
    }
    if cmd == "m9" {
        // M5a §9.2 M9: what a mailbox can guess of a bundle's sender (a measurement)
        let seeds: Vec<u64> = arg(&args, "--seeds").unwrap_or("1").split(',').filter_map(|s| s.parse().ok()).collect();
        let devices: usize = arg(&args, "--devices").and_then(|s| s.parse().ok()).unwrap_or(200);
        let days: usize = arg(&args, "--days").and_then(|s| s.parse().ok()).unwrap_or(7);
        let per_day: usize = arg(&args, "--msgs-per-day").and_then(|s| s.parse().ok()).unwrap_or(400);
        let steps: Option<usize> = arg(&args, "--steps").and_then(|s| s.parse().ok());
        for seed in seeds {
            let t = Instant::now();
            let mut c = Config::m9(seed, devices, days, per_day);
            if let Some(n) = steps {
                // a shorter run (timing): the same messages, made within its steps
                c.steps = n;
                c.gen_until = c.gen_until.min(n);
            }
            let msgs = c.msgs;
            let m = Sim::new(c).run();
            println!("M9 seed {seed}: {devices} accounts, {days} days, {msgs} messages; delivered {:.1} %, median {:.0} min; transfers by case {:?} ({:.0} s)", m.delivered_pct(), m.median_delay(), m.tx_by_case, t.elapsed().as_secs_f64());
            for l in m.m9.lines().into_iter().chain(m.m9.head_lines()).chain(m.m9.rule_lines()) {
                println!("{l}");
            }
            let left = m.hops_used.keys().next_back().copied().unwrap_or(0);
            println!("  hand-overs for each message {:.1}; hops used by the delivered, at most {left}: {:?}", m.tx_per_msg(), m.hops_used);
        }
        return;
    }
    if cmd != "a1" {
        eprintln!("usage: hp-sim a1|scale|check4|m9 [options]");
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
    let m3_off_s = arg(&args, "--m3-off").unwrap_or("").to_string();
    // production: (h) on M-frame links only; the switch restores the old all-links (h)
    let h_m_only = !args.iter().any(|a| a == "--m3-h-all-links");
    let m3_off: u8 = m3_off_s.split(',').map(|x| match x { "dprime" => 1, "f" => 2, "h" => 4, "erq" => 8, _ => 0 }).sum();
    let d_useful = args.iter().any(|a| a == "--diag-useful3");
    let d_reeval = args.iter().any(|a| a == "--diag-reeval10");
    let d_nomix = args.iter().any(|a| a == "--diag-nomix");
    let d_back = args.iter().any(|a| a == "--diag-focus-back");
    let d_noacct = args.iter().any(|a| a == "--diag-no-account-filter");
    let d_tbf = args.iter().any(|a| a == "--diag-tbf");
    let d_exact = args.iter().any(|a| a == "--diag-exact-summary");
    // case D keeps the last copy in production (F2 (7)); --diag-drop-last restores the old rule
    let d_keep = !args.iter().any(|a| a == "--diag-drop-last");
    // F3 is production; --no-f3 shows the rule without it
    let g_token = !args.iter().any(|a| a == "--no-f3");
    let deferred = !args.iter().any(|a| a == "--no-deferred-delete");
    let dd_down = args.iter().any(|a| a == "--dd-restore-on-down");
    // the paced pull is production, the switch shows the rule without it. So is that bundles stay
    // with their holder after L and F (`--no-stays`), and that a copy comes back when the link ends
    // too early, after L only (`--copy-back never|l|both`)
    let paced = !args.iter().any(|a| a == "--no-pull-paced");
    // and that a new link waits for the peer's first summary (`--no-first-summary`)
    let first_summary = !args.iter().any(|a| a == "--no-first-summary");
    // and that a stranger's summary counts for own bundles too, with filled filters (`--no-alike`)
    let alike = !args.iter().any(|a| a == "--no-alike");
    let stays = !args.iter().any(|a| a == "--no-stays");
    let copy_back = copy_back(&args);
    let d_devonly = args.iter().any(|a| a == "--focus-dev-only");
    let d_norevisit = !args.iter().any(|a| a == "--allow-revisit");
    let sat_guard = sketch_guard(&args);
    // M6 draft, diagnostics: `--radio links,delay,hold,rotate` (the last three in steps of 10 s), `--devices n` in
    // the same area, for a crowd
    let radio = arg(&args, "--radio").map(|s| s.split(',').filter_map(|x| x.parse().ok()).collect::<Vec<usize>>()).and_then(|v| match v[..] {
        [links, delay, hold, rotate] => Some(hp_sim::model::Radio { links, delay, hold, rotate }),
        _ => None,
    });
    let devices: Option<usize> = arg(&args, "--devices").and_then(|s| s.parse().ok());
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
                    c.m3_off = m3_off;
                    c.m3_h_m_only = h_m_only;
                    c.diag_useful3 = d_useful;
                    c.diag_reeval10 = d_reeval;
                    c.diag_no_mix = d_nomix;
                    c.diag_focus_back = d_back;
                    c.diag_no_account_filter = d_noacct;
                    c.diag_tbf = d_tbf;
                    c.diag_exact = d_exact;
                    c.diag_keep_last = d_keep;
                    c.g_costs_token = g_token;
                    c.deferred_delete = deferred;
                    c.dd_restore_on_down = dd_down;
                    c.pull_paced = paced;
                    c.first_summary = first_summary;
                    c.alike = alike;
                    c.stays = stays;
                    c.copy_back = copy_back;
                    c.diag_focus_dev_only = d_devonly;
                    c.diag_no_revisit = d_norevisit;
                    c.sketch_guard_pct = sat_guard;
                    c.radio = radio;
                    c.devices = devices.unwrap_or(c.devices);
                    Sim::new(c).run()
                };
                let ms: Vec<Metrics> = std::thread::scope(|sc| {
                    let hs: Vec<_> = seeds.iter().map(|&s| sc.spawn(move || run(s))).collect();
                    hs.into_iter().map(|h| h.join().expect("seed thread")).collect()
                });
                let name = (if m3_off != 0 { format!("[M3 off: {m3_off_s}] ") } else { String::new() }) + if !h_m_only { "[(h) on all links] " } else { "" } + &format!("{}{:.0}% online, {:?}, {:?} acks{}", if easy { "easy 15% roam, " } else { "" }, online * 100.0, mode, acks, if skew_min > 0 { format!(", clocks ±{skew_min} min") } else { String::new() }) + if relearn { ", DIAG relearn" } else { "" } + if d_useful { ", DIAG b<=2" } else { "" } + if d_reeval { ", DIAG reeval 10s" } else { "" } + if d_nomix { ", DIAG no mix" } else { "" } + if d_back { ", DIAG focus back" } else { "" } + if d_noacct { ", DIAG no acct tag in I" } else { "" } + if d_tbf { ", DIAG spike sketch" } else { "" } + if d_exact { ", DIAG exact summary" } else { "" } + if !d_keep { ", DIAG drop last (old D rule)" } else { "" } + if !g_token { ", without F3" } else { "" } + if !deferred { ", without deferred delete" } else { "" } + if dd_down { ", DD: restore on drop" } else { "" } + if !stays { ", without M5a stays" } else { match copy_back { CopyBack::Never => ", no copy back", CopyBack::L => "", CopyBack::Both => ", copy back after L and F" } } + if d_devonly { ", DIAG (d) device tag" } else { "" } + if !d_norevisit { ", without G1 (revisits allowed)" } else { "" } + &match sat_guard { Some(g) if g == u32::from(HEARD_SATURATION) => String::new(), Some(g) => format!(", DIAG guard {g}%"), None => ", without the sketch guard".into() };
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
                    println!("    seed {s}: undelivered {} (held by someone {}, by a chosen mailbox {}, holders {})  acks pushed {}  board posts {} lookups {} hits {}  sketch fill {:.1}%  peak held {} held+parked {} parked {}", u.0, u.1, u.2, u.3, m.acks_pushed, m.board_posts, m.board_lookups, m.board_hits, m.sketch_fill.0 / m.sketch_fill.1.max(1) as f64, m.peak_held, m.peak_held_parked, m.peak_parked);
                    let n = m.store_samples.max(1) as f64;
                    println!(
                        "    seed {s}: bundles in the own and relay stores, per device: mean {:.1} max {}  of them without a copy: mean {:.1} max {}  summary bytes {}  bytes in all {}",
                        m.store_sum as f64 / n,
                        m.store_max,
                        m.store_given_sum as f64 / n,
                        m.store_given_max,
                        m.bytes_by_type.get("summary").copied().unwrap_or(0),
                        m.contact_bytes.iter().sum::<u64>()
                    );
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
