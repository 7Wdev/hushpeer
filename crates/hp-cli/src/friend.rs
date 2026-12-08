//! `hp-cli friend-test` (M4, docs/testing/friend-internet-test.md, Phase 2 partial): the scripted
//! real-internet cases between the owner's PC and a friend's PC, internet path only (no LAN
//! discovery, no address typed in).
//!
//! - owner: creates a test account and a single-use invite, writes the link to `--link-file`,
//!   waits for the friend's contact, answers every "f N" with "echo N", sends its own `n`
//!   messages "o N", and answers the friend's re-link messages "r N".
//! - friend: opens the link from `--link-file` (single-use invite over the internet: its
//!   `invite_knock`), sends `n` messages "f N" and measures the round trip by the echoes, counts
//!   the owner's "o N", then restarts its node and measures the re-link (presence, the race),
//!   with 10 more round trips "r N". Its data directory is deleted at the end.
//!
//! Both write a JSON result with timings, counts, the tiers that connected and pass or fail.
//! No addresses, keys or message content. The test account's passphrase is random, made here.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hp_api::{Command, ConvId, Event, InternetConfig, NodeOptions};
use serde_json::{json, Value};

const VERSION: u32 = 1;

struct Node {
    tx: hp_api::CommandSender,
    rx: hp_api::EventReceiver,
    stages: Vec<String>,
}

fn passphrase() -> String {
    let mut b = [0u8; 16];
    rand_core::Rng::fill_bytes(&mut hp_link::rng::OsRng, &mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn start(dir: &Path, pass: &str, portmap: bool) -> Result<Node, String> {
    let opts = NodeOptions {
        dir: dir.to_path_buf(),
        passphrase: pass.to_string(),
        mobile: false,
        power: None,
        peers: Vec::new(),
        discovery: false,
        port: 0,
        label: String::new(),
        internet: Some(InternetConfig { portmap, ..Default::default() }),
        gpu_mint: true,
    };
    let (tx, rx) = hp_api::start(opts).map_err(|e| format!("start: {e:?}"))?;
    // hp-cli counts as an app in the foreground (owner decision: fast knock polls)
    tx.send(Command::Foreground(true));
    Ok(Node { tx, rx, stages: Vec::new() })
}

impl Node {
    /// The next event within `d`; `NetStage` events are kept for the summary.
    fn next(&mut self, d: Duration) -> Option<Event> {
        let e = self.rx.recv_timeout(d)?;
        if let Event::NetStage { stage } = &e {
            self.stages.push(stage.clone());
        }
        Some(e)
    }

    fn wait<T>(&mut self, secs: u64, mut f: impl FnMut(&Event) -> Option<T>) -> Option<T> {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if let Some(e) = self.next(Duration::from_millis(200))
                && let Some(t) = f(&e)
            {
                return Some(t);
            }
        }
        None
    }

    fn stop(&mut self) {
        self.tx.send(Command::Shutdown);
        let _ = self.wait(30, |e| matches!(e, Event::Stopped).then_some(()));
    }

    fn send_text(&self, conv: ConvId, text: String) {
        self.tx.send(Command::SendText { conv, text, reply_to: None, preview: None });
    }
}

/// Tier counts and stage outcomes from the node's `NetStage` events (no addresses in them).
fn summary(stages: &[String]) -> Value {
    let mut dialed: BTreeMap<String, (u32, u32)> = BTreeMap::new();
    let mut fast_ms: BTreeMap<String, u64> = BTreeMap::new();
    let count = |k: &str| stages.iter().filter(|s| s.starts_with(k)).count();
    for s in stages {
        if let Some(rest) = s.strip_prefix("Dialed { tier: ") {
            let tier = rest.split(',').next().unwrap_or("?").to_string();
            let ok = rest.contains("ok: true");
            let e = dialed.entry(tier.clone()).or_default();
            if ok {
                e.0 += 1;
                if let Some(ms) = rest.split("ms: ").nth(1).and_then(|x| x.trim_end_matches(" }").parse::<u64>().ok()) {
                    let m = fast_ms.entry(tier).or_insert(ms);
                    *m = (*m).min(ms);
                }
            } else {
                e.1 += 1;
            }
        }
    }
    json!({
        "dialed_ok_fail_by_tier": dialed.iter().map(|(k, (o, f))| (k.clone(), json!([o, f]))).collect::<serde_json::Map<_, _>>(),
        "fastest_ok_dial_ms_by_tier": fast_ms,
        "accepted_inbound": count("Accepted"),
        "port_mapped": count("Mapped { ok: true"),
        "port_map_failed": count("Mapped { ok: false"),
        "reflexive_learned": count("Reflexive"),
        "presence_published_ok": count("Published { ok: true"),
        "presence_published_failed": count("Published { ok: false"),
        "lookups_found": count("Looked { found: true"),
        "lookups_empty": count("Looked { found: false"),
        "invite_polls": count("InvitePolled"),
        "punching": count("Punching"),
        "network_changes": count("NetworkChanged"),
        "timeouts": count("TimedOut"),
    })
}

/// Whether the conversation's stored (graph) order of the messages "<prefix> N" is 0..n: the
/// acceptance criterion "in order" (as in M3), not the order of arrival.
fn stored_in_order(node: &mut Node, conv: ConvId, prefix: &str, n: u32) -> bool {
    node.tx.send(Command::LoadMessages { conv, limit: 2000 });
    let items = node.wait(30, |e| if let Event::Messages { conv: c, items } = e { (*c == conv).then(|| items.clone()) } else { None });
    let seq: Vec<u32> = items
        .unwrap_or_default()
        .iter()
        .filter_map(|m| {
            let mut w = m.text.split(' ');
            (w.next() == Some(prefix)).then(|| w.next().and_then(|x| x.parse().ok())).flatten()
        })
        .collect();
    seq == (0..n).collect::<Vec<u32>>()
}

fn pct(v: &mut [f64], q: f64) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    Some(v[((v.len() as f64 * q) as usize).min(v.len() - 1)])
}

fn write(out: &Path, v: &Value) {
    let s = serde_json::to_string_pretty(v).unwrap_or_default();
    if let Err(e) = std::fs::write(out, s) {
        eprintln!("friend-test: cannot write {}: {e}", out.display());
    } else {
        eprintln!("friend-test: result written to {}", out.display());
    }
}

/// The owner's side. Runs until the friend's re-link messages were answered (plus 60 s), or
/// `max_min` minutes.
pub fn owner(dir: PathBuf, link_file: PathBuf, out: PathBuf, n: u32, max_min: u64) {
    let pass = passphrase();
    let t0 = Instant::now();
    let mut node = match start(&dir, &pass, true) {
        Ok(x) => x,
        Err(e) => return write(&out, &json!({"version": VERSION, "role": "owner", "error": e})),
    };
    let _ = node.wait(60, |e| matches!(e, Event::Started { .. }).then_some(()));
    node.tx.send(Command::CreateAccount { display_name: "Owner test".into() });
    let _ = node.wait(120, |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    node.tx.send(Command::CreateInvite { reusable: false });
    let Some(link) = node.wait(60, |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None }) else {
        node.stop();
        return write(&out, &json!({"version": VERSION, "role": "owner", "error": "no invite"}));
    };
    if let Err(e) = std::fs::write(&link_file, &link) {
        eprintln!("friend-test: cannot write the link file: {e}");
    }
    eprintln!("friend-test: invite link written to {} (single-use; give it to the friend's side)", link_file.display());
    let invite_at = Instant::now();
    let end = t0 + Duration::from_secs(max_min * 60);
    let mut conv = None;
    let mut contact_ms = None;
    let (mut f_got, mut f_dups, mut r_got) = (BTreeSet::new(), 0u32, BTreeSet::new());
    let mut own_sent = 0u32;
    let mut next_own: Option<Instant> = None;
    let mut done_at: Option<Instant> = None;
    let mut links_max = 0u32;
    while Instant::now() < end && done_at.is_none_or(|t| Instant::now() < t) {
        if let (Some(c), Some(t)) = (conv, next_own)
            && Instant::now() >= t
            && own_sent < n
        {
            node.send_text(c, format!("o {own_sent}"));
            own_sent += 1;
            next_own = Some(t + Duration::from_millis(500));
        }
        let Some(e) = node.next(Duration::from_millis(100)) else { continue };
        match e {
            Event::ContactAdded { conv: c, .. } if conv.is_none() => {
                conv = Some(c);
                contact_ms = Some(invite_at.elapsed().as_millis() as u64);
                eprintln!("friend-test: contact made {:.1} s after the invite", invite_at.elapsed().as_secs_f64());
            }
            Event::LinkStateChanged { lan_links } => links_max = links_max.max(lan_links),
            Event::MessageReceived { conv: c, item } if Some(c) == conv => {
                let mut w = item.text.split(' ');
                match (w.next(), w.next().and_then(|x| x.parse::<u32>().ok())) {
                    (Some("f"), Some(i)) => {
                        if !f_got.insert(i) {
                            f_dups += 1;
                        }
                        node.send_text(c, format!("echo f {i}"));
                        next_own.get_or_insert(Instant::now());
                    }
                    (Some("r"), Some(i)) => {
                        r_got.insert(i);
                        node.send_text(c, format!("echo r {i}"));
                        if r_got.len() >= 10 {
                            done_at.get_or_insert(Instant::now() + Duration::from_secs(60));
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    let f_order_ok = conv.is_some_and(|c| stored_in_order(&mut node, c, "f", n));
    node.stop();
    let _ = std::fs::remove_file(&link_file);
    let result = json!({
        "version": VERSION,
        "role": "owner",
        "contact_ok": conv.is_some(),
        "contact_ms_after_invite": contact_ms,
        "friend_messages_received": f_got.len(),
        "friend_messages_expected": n,
        "duplicates": f_dups,
        "stored_in_send_order": f_order_ok,
        "own_messages_sent": own_sent,
        "relink_messages_received": r_got.len(),
        "max_links": links_max,
        "net": summary(&node.stages),
        "minutes": t0.elapsed().as_secs() / 60,
    });
    write(&out, &result);
}

/// The friend's side.
pub fn friend(dir: PathBuf, link_file: PathBuf, out: PathBuf, n: u32) {
    let pass = passphrase();
    let t0 = Instant::now();
    let link = match std::fs::read_to_string(&link_file) {
        Ok(s) => s.trim().to_string(),
        Err(e) => return write(&out, &json!({"version": VERSION, "role": "friend", "error": format!("no link file: {e}")})),
    };
    let mut node = match start(&dir, &pass, true) {
        Ok(x) => x,
        Err(e) => return write(&out, &json!({"version": VERSION, "role": "friend", "error": e})),
    };
    let mut res = serde_json::Map::new();
    res.insert("version".into(), json!(VERSION));
    res.insert("role".into(), json!("friend"));
    let _ = node.wait(60, |e| matches!(e, Event::Started { .. }).then_some(()));
    node.tx.send(Command::CreateAccount { display_name: "Friend test".into() });
    let _ = node.wait(120, |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    // case 1: the single-use invite over the internet (invite_knock)
    let t = Instant::now();
    node.tx.send(Command::OpenInvite { link });
    let conv = node.wait(15 * 60, |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    res.insert("contact_ok".into(), json!(conv.is_some()));
    res.insert("contact_ms_after_open".into(), json!(conv.map(|_| t.elapsed().as_millis() as u64)));
    let Some(conv) = conv else {
        res.insert("net_phase1".into(), summary(&node.stages));
        node.stop();
        finish(&dir, &out, res, t0);
        return;
    };
    eprintln!("friend-test: contact made {:.1} s after opening the invite", t.elapsed().as_secs_f64());
    // the address keys and the manifest arrive just after the contact (the joiner gets the
    // manifest last); the re-link below needs them
    let _ = node.wait(15, |_| None::<()>);
    // case 2: chat, n each way; round trip by the owner's echoes
    let mut sent_at: BTreeMap<u32, Instant> = BTreeMap::new();
    let mut rtt: Vec<f64> = Vec::new();
    let (mut o_got, mut o_dups) = (BTreeSet::new(), 0u32);
    let mut next = Instant::now();
    let mut i = 0u32;
    let end = Instant::now() + Duration::from_secs(n as u64 / 2 + 300);
    while Instant::now() < end && (rtt.len() < n as usize || o_got.len() < n as usize) {
        if i < n && Instant::now() >= next {
            sent_at.insert(i, Instant::now());
            node.send_text(conv, format!("f {i}"));
            i += 1;
            next += Duration::from_millis(500);
        }
        let Some(Event::MessageReceived { conv: c, item }) = node.next(Duration::from_millis(50)) else { continue };
        if c != conv {
            continue;
        }
        let w: Vec<&str> = item.text.split(' ').collect();
        match w.as_slice() {
            ["echo", "f", x] => {
                if let Some(at) = x.parse::<u32>().ok().and_then(|k| sent_at.remove(&k)) {
                    rtt.push(at.elapsed().as_secs_f64() * 1000.0);
                }
            }
            ["o", x] => {
                if let Ok(k) = x.parse::<u32>()
                    && !o_got.insert(k)
                {
                    o_dups += 1;
                }
            }
            _ => {}
        }
    }
    let o_order_ok = stored_in_order(&mut node, conv, "o", n);
    res.insert("chat".into(), json!({
        "sent": i,
        "echoes_received": rtt.len(),
        "round_trip_ms_p50": pct(&mut rtt, 0.5),
        "round_trip_ms_p95": pct(&mut rtt, 0.95),
        "round_trip_ms_max": pct(&mut rtt, 1.0),
        "owner_messages_received": o_got.len(),
        "owner_messages_expected": n,
        "duplicates": o_dups,
        "stored_in_send_order": o_order_ok,
    }));
    res.insert("net_phase1".into(), summary(&node.stages));
    node.stop();
    // case 3: restart; re-link over presence and the race; 10 round trips
    let mut node = match start(&dir, &pass, true) {
        Ok(x) => x,
        Err(e) => {
            res.insert("relink_error".into(), json!(e));
            finish(&dir, &out, res, t0);
            return;
        }
    };
    let t = Instant::now();
    let _ = node.wait(60, |e| matches!(e, Event::Started { .. }).then_some(()));
    let linked = node.wait(5 * 60, |e| matches!(e, Event::LinkStateChanged { lan_links } if *lan_links >= 1).then_some(()));
    let relink_ms = linked.map(|_| t.elapsed().as_millis() as u64);
    let mut rtt2 = Vec::new();
    if linked.is_some() {
        let mut at = BTreeMap::new();
        for k in 0..10u32 {
            at.insert(k, Instant::now());
            node.send_text(conv, format!("r {k}"));
            std::thread::sleep(Duration::from_millis(500));
        }
        let end = Instant::now() + Duration::from_secs(120);
        while Instant::now() < end && rtt2.len() < 10 {
            if let Some(Event::MessageReceived { conv: c, item }) = node.next(Duration::from_millis(100))
                && c == conv
                && let ["echo", "r", x] = item.text.split(' ').collect::<Vec<_>>().as_slice()
                && let Some(s) = x.parse::<u32>().ok().and_then(|k| at.remove(&k))
            {
                rtt2.push(s.elapsed().as_secs_f64() * 1000.0);
            }
        }
    }
    res.insert("relink".into(), json!({
        "ok": linked.is_some(),
        "ms_after_restart": relink_ms,
        "round_trips": rtt2.len(),
        "round_trip_ms_p50": pct(&mut rtt2, 0.5),
    }));
    res.insert("net_phase2".into(), summary(&node.stages));
    node.stop();
    finish(&dir, &out, res, t0);
}

fn finish(dir: &Path, out: &Path, mut res: serde_json::Map<String, Value>, t0: Instant) {
    res.insert("minutes".into(), json!(t0.elapsed().as_secs() / 60));
    let chat_ok = res.get("chat").is_some_and(|c| c["echoes_received"] == c["sent"] && c["owner_messages_received"] == c["owner_messages_expected"] && c["duplicates"] == 0 && c["stored_in_send_order"] == true);
    let pass = res.get("contact_ok") == Some(&json!(true)) && chat_ok && res.get("relink").is_some_and(|r| r["ok"] == true && r["round_trips"] == 10);
    res.insert("pass".into(), json!(pass));
    write(out, &Value::Object(res));
    // the test account and its data are deleted; the node may hold a file for a moment after
    // Stopped (Windows refuses to delete an open file), so retry for up to 15 s
    let mut last = None;
    for _ in 0..30 {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => {
                last = None;
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                last = None;
                break;
            }
            Err(e) => last = Some(e),
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    match last {
        None => eprintln!("friend-test: data folder deleted"),
        Some(e) => eprintln!("friend-test: could not delete the data folder {}: {e}; delete it by hand", dir.display()),
    }
}
