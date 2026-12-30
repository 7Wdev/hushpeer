//! `hp-sim groups g1|g1b|g1c|g2|g3|g18|dht [--runs N]`: M5b's piece S. The report is `docs/reports/M5b-sim.md`.

use hp_sim::groups::dht::{Net, Timing};
use hp_sim::groups::load::{self, Queue};
use hp_sim::groups::pass::{Again, Belief, Config, Outcome, World, S24, SLOW_2018};
use hp_sim::groups::quiet::{self, Pattern};
use hp_sim::groups::see;

/// `f` for the seeds 1 to `n`, on 4 threads, in the order of the seeds.
fn seeds<T: Send>(n: u64, f: impl Fn(u64) -> T + Sync) -> Vec<T> {
    let mut v: Vec<(u64, T)> = std::thread::scope(|s| {
        let h: Vec<_> = (0..4)
            .map(|t| {
                let f = &f;
                s.spawn(move || (1..=n).filter(|x| x % 4 == t).map(|x| (x, f(x))).collect::<Vec<_>>())
            })
            .collect();
        h.into_iter().flat_map(|h| h.join().expect("a seed's thread")).collect()
    });
    v.sort_by_key(|x| x.0);
    v.into_iter().map(|x| x.1).collect()
}

fn quantile(mut v: Vec<f64>, q: f64) -> f64 {
    v.sort_by(f64::total_cmp);
    v.get(((v.len() as f64 * q) as usize).min(v.len().saturating_sub(1))).copied().unwrap_or(f64::NAN)
}
fn median(v: Vec<f64>) -> f64 {
    quantile(v, 0.5)
}
fn mean(v: impl Iterator<Item = f64>) -> f64 {
    let (s, n) = v.fold((0.0, 0.0), |(s, n), x| (s + x, n + 1.0));
    s / n
}

fn head(c: &Config) -> String {
    format!("{:3} members, {} contacts, {}", c.members, c.contacts, if c.stamp < 0.1 { "S24 " } else { "2018" })
}

fn g1_line(what: &str, c: &Config, runs: u64) -> Vec<Outcome> {
    let r = seeds(runs, |s| World::new(c.clone(), s).measure());
    let missed = 100.0 * r.iter().map(Outcome::missed).sum::<usize>() as f64 / r.iter().map(Outcome::live).sum::<usize>().max(1) as f64;
    println!(
        "{} | {what:<34} | half {:5.1}  95 % {:5.1}  (runs' p95 {:5.1}) s | never {missed:4.1} % | stamps: writer {:3.0}, most {:3.0}, each {:.2} | up {:4.0} KB",
        head(c),
        median(r.iter().map(|o| o.until(0.5)).collect()),
        median(r.iter().map(|o| o.until(0.95)).collect()),
        quantile(r.iter().map(|o| o.until(0.95)).collect(), 0.95),
        median(r.iter().map(|o| f64::from(o.stamps[0])).collect()),
        median(r.iter().map(|o| f64::from(o.stamps.iter().copied().max().unwrap_or(0))).collect()),
        mean(r.iter().map(|o| f64::from(o.stamps.iter().sum::<u32>()) / o.on.len() as f64)),
        median(r.iter().map(|o| o.up[0] as f64 / 1000.0).collect()),
    );
    r
}

/// The spec's rules with two changes that the runs speak for: the own anchor looks again after 1 s in
/// place of 5 s, and "served" is said after the first round.
fn cured(mut c: Config) -> Config {
    c.again = Again::After(1.0);
    c.served_early = true;
    c
}

fn g1(runs: u64) {
    println!("G1. Seconds until half and 95 % of those who are on have a message; a third is on; {runs} runs, the median.");
    for members in [5, 30, 250] {
        for contacts in [0.0, 2.0, 4.0, 7.0] {
            if members < 30 && contacts > 4.0 {
                continue;
            }
            for stamp in [S24, SLOW_2018] {
                let c = Config::new(members, contacts, stamp);
                let mut ideal = c.clone();
                ideal.dht.miss = 0.0;
                g1_line("every lookup finds it", &ideal, runs);
                g1_line("3 in 40 find nothing", &c, runs);
                let mut c = c;
                c.again = Again::After(5.0);
                g1_line("the spec: asked again after 5 s", &c, runs);
                let mut c = cured(c);
                g1_line("after 1 s, 'served' early", &c, runs);
                c.belief = Belief::Wrong(0.3);
                g1_line("..., 3 in 10 wrongly believed on", &c, runs);
            }
        }
    }
}

fn g1_belief(runs: u64) {
    println!("G1b. Who is believed to be on by the rule: a sign in the last hour. 250 members, lookups asked again, {runs} runs.");
    for contacts in [0.0, 2.0, 4.0] {
        for stamp in [S24, SLOW_2018] {
            for hour in [0, 1, 8, 40] {
                let mut c = cured(Config::new(250, contacts, stamp));
                c.belief = Belief::Signs(hour);
                let r = g1_line(&format!("{hour:2} messages in the hour before"), &c, runs);
                println!("{:49} the writer believes {:.0} of {} to be on", "", median(r.iter().map(|o| o.believed as f64).collect()), r[0].on.len() - 1);
                c.guess = true;
                g1_line("  ... with drawn helpers", &c, runs);
                c.away = true;
                g1_line("  ... and relays that say 'away'", &c, runs);
            }
        }
    }
}

fn g1_more(runs: u64) {
    println!("G1c. One thing changed at a time. 250 members, {runs} runs.");
    for (contacts, stamp) in [(4.0, S24), (4.0, SLOW_2018), (2.0, S24), (2.0, SLOW_2018)] {
        let mut c = Config::new(250, contacts, stamp);
        c.again = Again::AtEnd;
        g1_line("asked again when the lookup ends", &c, runs);
        c.again = Again::After(5.0);
        g1_line("asked again after 5 s (the spec)", &c, runs);
        c.again = Again::After(1.0);
        g1_line("asked again after 1 s", &c, runs);
        c.served_early = true;
        g1_line("and 'served' after the first round", &c, runs);
        for known in [0.1, 0.5, 0.9] {
            c.known = known;
            g1_line(&format!("and {:.0} in 10 anchors known", 10.0 * known), &c, runs);
        }
        c.known = 0.0;
        c.relays = 50;
        g1_line("50 relays in place of 2 000", &c, runs);
    }
}

fn g2(runs: u64) {
    println!("G2. What others learn, {runs} groups.");
    for (members, contacts) in [(5, 2.0), (30, 2.0), (250, 4.0)] {
        for relays in [2_000, 50] {
            let mut c = cured(Config::new(members, contacts, S24));
            c.relays = relays;
            let r = seeds(runs, |s| {
                let (w, d) = see::day(&c, s, 20);
                let t: Vec<see::ByTag> = d.iter().map(|(_, o)| see::by_tag(o)).collect();
                let busiest = d.iter().map(|(_, o)| o.relay_bytes.values().copied().max().unwrap_or(0)).max().unwrap_or(0);
                (t.iter().map(|t| t.served).max().unwrap_or(0), t.iter().map(|t| t.sent).max().unwrap_or(0), see::own_anchor_knows(&w, &d), busiest)
            });
            println!(
                "{members:3} members, {relays:4} relays | one relay serves at most {:.0} devices of the group | most tags from one client for one message {:.0} | after 20 messages the own anchor has seen {:.0} % of the group's tags | busiest relay {:.0} KB for a message",
                median(r.iter().map(|x| x.0 as f64).collect()),
                median(r.iter().map(|x| x.1 as f64).collect()),
                100.0 * mean(r.iter().map(|x| x.2)),
                median(r.iter().map(|x| x.3 as f64 / 1000.0).collect()),
            );
            for n in [1, 3, 5, 20, 200] {
                if n > 20 && (members > 30 || relays < 100) && runs > 10 {
                    continue;
                }
                let r = seeds(runs, |s| {
                    see::by_time(&see::day(&c, s, n).1, s)
                });
                let sum = |f: fn(&see::ByTime) -> usize| r.iter().map(f).sum::<usize>();
                println!("    by the time, {n:3} messages a day: {} of {} pairs of one group at one relay stand out; {} of {} pairs of strangers", sum(|x| x.found), sum(|x| x.pairs), sum(|x| x.wrong), sum(|x| x.strangers));
            }
        }
        let q = Net::public(1, 0.2).mean(false, false, 200, 5)[2];
        for known in [0.0, 0.1, 0.5, 0.9] {
            for nodes in [0.0001, 0.001, 0.01] {
                let mut line = format!("    by the lookups, {:.2} % of the DHT's nodes, {:.0} % of the anchors known:", 100.0 * nodes, 100.0 * known);
                for n in [1, 5, 20] {
                    let mut c = cured(Config::new(members, contacts, S24));
                    c.known = known;
                    let r = seeds(runs, |s| {
                        let (w, d) = see::day(&c, s, n);
                        see::by_lookup(&w, &d, nodes, q, 0.1, s)
                    });
                    line += &format!("  {n} messages: {:.0} % of the tags in one heap ({:.1} foreign);", 100.0 * mean(r.iter().map(|x| x.0)), mean(r.iter().map(|x| x.1 as f64)));
                }
                println!("{line}");
            }
        }
    }
}

fn g3(runs: u64) {
    println!("G3. Members who take arcs and serve nobody, 250 members, {runs} runs.");
    for (contacts, stamp) in [(4.0, S24), (4.0, SLOW_2018), (2.0, S24), (2.0, SLOW_2018)] {
        let base = cured(Config::new(250, contacts, stamp));
        let mut c = base.clone();
        for share in [0.05, 0.2] {
            c.idle = share;
            c.liar = false;
            g1_line(&format!("{:.0} % say 'took' and do nothing", 100.0 * share), &c, runs);
            c.liar = true;
            g1_line(&format!("{:.0} % say 'served' as well", 100.0 * share), &c, runs);
        }
        let mut c = base;
        c.bad_contact = true;
        g1_line("a contact takes every arc", &c, runs);
        c.liar = true;
        g1_line("... and says 'served'", &c, runs);
    }
    println!("G3b. Nobody writes any more: how long somebody who lacks the message goes without it, in hours on. {} groups of 500 devices.", 10 * runs);
    for pattern in [Pattern::Always, Pattern::Hours(8.0), Pattern::Hours(1.0)] {
        for bad in [0.0, 0.2] {
            for both in [false, true] {
                for (every_h, aim) in [(6.0, 0.0), (6.0, 0.8), (1.0, 0.0)] {
                    let c = quiet::Config { devices: 500, pattern, lack: 0.05, bad, both, every_h, aim };
                    let v: Vec<f64> = seeds(10 * runs, |s| quiet::run(c, s)).into_iter().flatten().collect();
                    println!(
                        "    {:<12} {:2.0} % name nothing | {} | every {every_h} h, {:2.0} % to somebody who is on | p50 {:4.1}  p95 {:4.1}  p99 {:4.1} | more than 6 h: {:4.1} %",
                        format!("{pattern:?}"),
                        100.0 * bad,
                        if both { "both sides say what the other lacks" } else { "only what is named in the heads    " },
                        100.0 * aim,
                        quantile(v.clone(), 0.5),
                        quantile(v.clone(), 0.95),
                        quantile(v.clone(), 0.99),
                        100.0 * v.iter().filter(|x| **x > 6.0).count() as f64 / v.len().max(1) as f64
                    );
                }
            }
        }
    }
}

fn dht() -> [f64; 4] {
    println!("The DHT: what an operation costs.");
    for (n, counted) in [(200, "30 to 33 KB, late answers 37 to 46"), (500, "36 to 42 KB, late 47 to 56"), (1_000, "42 to 47 KB, late 53 to 62"), (2_000, "48 to 49 KB, late 65 to 72")] {
        let net = Net::library(1, n);
        let (x, y) = (net.mean(true, false, 200, 3), net.mean(false, false, 200, 4));
        println!("{n:7} nodes of the library: announce {:.0} datagrams, {:.1} KB (counted: {counted}) | lookup {:.0}, {:.1} KB", x[0], x[1] / 1000.0, y[0], y[1] / 1000.0);
    }
    let mut out = [0.0; 4];
    for dead in [0.0, 0.2, 0.4] {
        let net = Net::public(1, dead);
        let (x, z, y) = (net.mean(true, false, 200, 3), net.mean(true, true, 200, 3), net.mean(false, false, 200, 4));
        println!("3.7 million nodes, {:.0} % don't answer: announce {:.0} datagrams, {:.1} KB, at most {:.0} questions open, {:.1} s | from the nodes of last time {:.0}, {:.1} KB | lookup {:.0}, {:.1} KB, {:.0} questions", 100.0 * dead, x[0], x[1] / 1000.0, x[3], x[4] / 1000.0, z[0], z[1] / 1000.0, y[0], y[1] / 1000.0, y[2]);
        if dead == 0.2 {
            out = [x[1], z[1], y[1], x[3]];
        }
    }
    out
}

fn g18(runs: u64) {
    let [announce, again, lookup, open] = dht();
    let dht = Timing::REAL;
    println!("G18. Relays: 20 000 devices, 3 anchors each, {} seeds.", runs.min(5));
    for relay_of in [5, 10, 20] {
        for groups in [0, 20, 50] {
            for room in [false, true] {
                let r = seeds(runs.min(5), |s| load::places(load::Config { devices: 20_000, relay_of, groups, room }, s));
                let x = &r[0];
                let n: usize = x.anchors.iter().sum();
                let gb = |b: f64| load::announces_a_day(x.tags.0) * b / 1e9;
                println!(
                    "1 in {relay_of:2} a relay, {groups:2} groups{} | clients {:3.0} (most {:3}) tags {:4.0} | none {:4.1} %, 1 anchor {:4.1} %, 2 {:4.1} %, 3 {:5.1} % | midnight: no place for {:4.1} % of the new tags, {:4.1} % of the devices can't be found under one | {:6.0} announces a day, {:5.1} GB ({:4.1} from the nodes of last time)",
                    if room { ", room kept" } else { "           " },
                    mean(r.iter().map(|x| x.clients.0)),
                    r.iter().map(|x| x.clients.1).max().unwrap_or(0),
                    mean(r.iter().map(|x| x.tags.0)),
                    100.0 * x.anchors[0] as f64 / n as f64,
                    100.0 * x.anchors[1] as f64 / n as f64,
                    100.0 * x.anchors[2] as f64 / n as f64,
                    100.0 * x.anchors[3] as f64 / n as f64,
                    100.0 * mean(r.iter().map(|x| x.no_place)),
                    100.0 * x.unfound as f64 / n as f64,
                    load::announces_a_day(x.tags.0),
                    gb(announce),
                    gb(again),
                );
            }
        }
    }
    println!("At most {:.0} questions open for one announce, so {:.0} for 16 at once.", open, 16.0 * open);
    println!("Until the last new tag can be found, median and p95 of 200:");
    for (what, tags, new, spread) in [("a client with 34 tags comes", 1_900, 34, 0.0), ("a client with 64 tags comes", 1_900, 64, 0.0), ("midnight, 37 clients with 23 new tags each, all at once", 1_272, 851, 0.0), ("the same, spread over an hour", 1_272, 851, 3_600.0)] {
        for q in [Queue::OneByOne, Queue::AtOnce(16), Queue::AtOnce(32)] {
            let v: Vec<(f64, usize)> = (0..200).map(|s| load::until_found(q, tags, new, spread, &dht, s)).collect();
            println!("    {what:<56} {q:?}: {:6.0} s, {:6.0} s; at most {} announces under way", quantile(v.iter().map(|x| x.0).collect(), 0.5), quantile(v.iter().map(|x| x.0).collect(), 0.95), v.iter().map(|x| x.1).max().unwrap_or(0));
        }
    }
    println!("What passing on costs relays, without the announces: one message in a group of 250, S24.");
    for (contacts, known) in [(4.0, 0.0), (4.0, 0.9), (2.0, 0.0), (2.0, 0.9)] {
        let mut c = cured(Config::new(250, contacts, S24));
        c.known = known;
        let r = seeds(runs.min(50), |s| World::new(c.clone(), s).measure());
        let looks = mean(r.iter().map(|o| f64::from(o.lookups.values().sum::<u32>())));
        let bytes = mean(r.iter().map(|o| o.relay_bytes.values().sum::<u64>() as f64));
        println!("    {contacts} contacts, {:2.0} % of the anchors known: {looks:.0} lookups, {:.1} MB; dials and copies {:.1} MB; for each device {:.0} KB a message", 100.0 * known, looks * lookup / 1e6, bytes / 1e6, (looks * lookup + bytes) / 500.0 / 1000.0);
    }
}

pub fn run(args: &[String]) {
    let runs: u64 = args.iter().position(|a| a == "--runs").and_then(|i| args.get(i + 1)).and_then(|s| s.parse().ok()).unwrap_or(200);
    match args.first().map(String::as_str) {
        Some("g1") => g1(runs),
        Some("g1b") => g1_belief(runs),
        Some("g1c") => g1_more(runs),
        Some("g2") => g2(runs),
        Some("g3") => g3(runs),
        Some("g18") => g18(runs),
        Some("dht") => {
            dht();
        }
        _ => {
            eprintln!("usage: hp-sim groups g1|g1b|g1c|g2|g3|g18|dht [--runs 200]");
            std::process::exit(2);
        }
    }
}
