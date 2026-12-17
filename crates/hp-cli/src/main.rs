//! `hp-cli` (M3 spec §8): a headless node. Commands are JSON lines on stdin, events JSON lines on
//! stdout; stderr carries only lifecycle lines. The passphrase comes from a file or the first line
//! of stdin, never from the command line (Q4). No option disables relaying, carrying or mailbox
//! duty (D17); `--sim-power` only simulates the device's state.

#![forbid(unsafe_code)]

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::Duration;

use clap::{Parser, Subcommand};

mod friend;
use hp_api::{Command, ConvId, Delivery, DeviceId, Event, MailboxState, MessageId, MessageItem, NodeOptions, PowerSnapshot, RequestId, Secret, Setting, SimulatedPower};
use serde_json::{json, Value};

#[derive(Parser)]
#[command(name = "hp-cli", about = "Headless Hushpeer node (JSON lines on stdin and stdout)")]
struct Cli {
    #[command(subcommand)]
    cmd: Sub,
}

#[derive(Subcommand)]
enum Sub {
    /// Run a node in DIR until a Shutdown command or end of input.
    Run {
        #[arg(long)]
        dir: PathBuf,
        /// Read the vault passphrase from this file.
        #[arg(long, conflicts_with = "passphrase_stdin")]
        passphrase_file: Option<PathBuf>,
        /// Read the vault passphrase from the first line of stdin.
        #[arg(long)]
        passphrase_stdin: bool,
        /// Mobile runtime (2 worker threads).
        #[arg(long)]
        mobile: bool,
        /// Simulated power state, JSON: {"battery":30,"charging":false,"saver":false,"thermal":false,"metered":false,"roaming":false,"suspended":false}
        #[arg(long)]
        sim_power: Option<String>,
        /// Tests only: dial this peer at start (no mDNS needed).
        #[arg(long)]
        peer: Vec<std::net::SocketAddr>,
        /// Tests only: turn mDNS off.
        #[arg(long)]
        no_discovery: bool,
        /// Tests only: fixed port of the first link identity.
        #[arg(long, default_value_t = 0)]
        port: u16,
        /// M4: join the internet overlay (DHT presence, the race; a UPnP port mapping unless
        /// --no-portmap). With --no-discovery the node has no LAN shortcut at all.
        #[arg(long)]
        internet: bool,
        /// M4: no UPnP port mapping.
        #[arg(long)]
        no_portmap: bool,
        /// M4: fixed port of the internet (DHT) socket.
        #[arg(long, default_value_t = 0)]
        net_port: u16,
        /// Mint postage on the CPU only, without the GPU (M4 spec §15.19).
        #[arg(long)]
        no_gpu_mint: bool,
    },
    /// M4 real-internet test with a friend's PC (docs/testing/friend-internet-test.md; tools/friend/).
    FriendTest {
        /// owner (creates the invite, answers) or friend (opens it, measures).
        #[arg(long)]
        role: String,
        /// A fresh data directory for the test account (the friend's is deleted at the end).
        #[arg(long)]
        dir: PathBuf,
        /// The single-use invite link: written by the owner, read by the friend.
        #[arg(long)]
        link_file: PathBuf,
        /// Where the JSON result goes (timings, counts, tiers; no addresses, keys or content).
        #[arg(long)]
        out: PathBuf,
        /// Messages each way.
        #[arg(long, default_value_t = 100)]
        n: u32,
        /// Owner only: stop after this many minutes at the latest.
        #[arg(long, default_value_t = 120)]
        max_minutes: u64,
    },
}

fn read_first_line() -> Option<String> {
    let mut s = String::new();
    match std::io::stdin().read_line(&mut s) {
        Ok(n) if n > 0 => Some(s.trim_end_matches(['\r', '\n']).to_string()),
        _ => None,
    }
}

fn item(i: &MessageItem) -> Value {
    json!({
        "id": i.id.to_string(),
        "from_me": i.from_me,
        "sent_ms": i.sent_ms,
        "text": i.text,
        "reply_to": i.reply_to.as_ref().map(|(id, ex)| json!({"id": id.to_string(), "excerpt": ex})),
        "preview": i.preview.as_ref().map(|p| json!({"url": p.url, "title": p.title, "description": p.description})),
        "edited": i.edited,
        "deleted": i.deleted,
        "state": i.state.map(state),
        "reactions": i.reactions.iter().map(|(e, n, m)| json!({"emoji": e, "count": n, "mine": m})).collect::<Vec<_>>(),
        "expires_ms": i.expires_ms,
    })
}

fn state(d: Delivery) -> &'static str {
    match d {
        Delivery::Queued => "queued",
        Delivery::Carried => "carried",
        Delivery::Delivered => "delivered",
        Delivery::Read => "read",
    }
}

fn mailbox_state(m: MailboxState) -> &'static str {
    match m {
        MailboxState::Asked => "asked",
        MailboxState::Active => "active",
    }
}

fn event(e: &Event) -> Value {
    match e {
        Event::Started { api_version, node_version, has_account } => json!({"ev": "Started", "api_version": api_version, "node_version": node_version, "has_account": has_account}),
        Event::AccountReady { display_name } => json!({"ev": "AccountReady", "display_name": display_name}),
        Event::InviteCreated { id, link } => json!({"ev": "InviteCreated", "id": id, "link": link}),
        Event::ContactRequest { id, display_name } => json!({"ev": "ContactRequest", "id": id.to_string(), "display_name": display_name}),
        Event::ContactAdded { conv, display_name } => json!({"ev": "ContactAdded", "conv": conv.to_string(), "display_name": display_name}),
        Event::Conversations(v) => json!({"ev": "Conversations", "list": v.iter().map(|c| json!({"conv": c.conv.to_string(), "display_name": c.display_name, "disappear_s": c.disappear_s, "last_ms": c.last_ms})).collect::<Vec<_>>()}),
        Event::Messages { conv, items } => json!({"ev": "Messages", "conv": conv.to_string(), "items": items.iter().map(item).collect::<Vec<_>>()}),
        Event::MessageReceived { conv, item: i } => json!({"ev": "MessageReceived", "conv": conv.to_string(), "item": item(i)}),
        Event::MessageChanged { conv, item: i } => json!({"ev": "MessageChanged", "conv": conv.to_string(), "item": item(i)}),
        Event::MessageStateChanged { conv, id, state: s } => json!({"ev": "MessageStateChanged", "conv": conv.to_string(), "id": id.to_string(), "state": state(*s)}),
        Event::Typing { conv, on } => json!({"ev": "Typing", "conv": conv.to_string(), "on": on}),
        Event::PreviewReady { url, title, description } => json!({"ev": "PreviewReady", "url": url, "title": title, "description": description}),
        Event::PreviewFailed { url, reason } => json!({"ev": "PreviewFailed", "url": url, "reason": reason}),
        Event::LinkStateChanged { lan_links } => json!({"ev": "LinkStateChanged", "lan_links": lan_links}),
        Event::NetStage { stage } => json!({"ev": "NetStage", "stage": stage}),
        Event::ContributionChanged { level, reason } => json!({"ev": "ContributionChanged", "level": format!("{level:?}"), "reason": reason}),
        Event::Error { command, kind, detail } => json!({"ev": "Error", "command": command, "kind": format!("{kind:?}"), "detail": detail}),
        Event::Stats { outbox, built, flow_sent, commits, busy_us, own_off_anchor, unreadable_rows } => {
            json!({"ev": "Stats", "outbox": outbox, "built": built, "flow_sent": flow_sent, "commits": commits, "busy_us": busy_us, "own_off_anchor": own_off_anchor, "unreadable_rows": unreadable_rows})
        }
        Event::DeviceRevoked { device, root_exposed_if_unlocked } => json!({"ev": "DeviceRevoked", "device": device.to_string(), "root_exposed_if_unlocked": root_exposed_if_unlocked}),
        Event::DeviceAdded { device, label } => json!({"ev": "DeviceAdded", "device": device.to_string(), "label": label}),
        Event::Left => json!({"ev": "Left"}),
        Event::OwnDevices { items } => json!({"ev": "OwnDevices", "items": items.iter().map(|d| json!({"device": d.device.to_string(), "label": d.label, "this_device": d.this_device, "last_seen_ms": d.last_seen_ms})).collect::<Vec<_>>()}),
        Event::Mailboxes { mine, serving, used_bytes } => json!({"ev": "Mailboxes", "mine": mine.iter().map(|m| json!({"conv": m.conv.to_string(), "state": mailbox_state(m.state)})).collect::<Vec<_>>(), "serving": serving, "used_bytes": used_bytes}),
        Event::Stopped => json!({"ev": "Stopped"}),
        other => json!({"ev": format!("{other:?}")}),
    }
}

fn s<'a>(v: &'a Value, k: &str) -> Result<&'a str, String> {
    v.get(k).and_then(Value::as_str).ok_or_else(|| format!("missing string field {k}"))
}
fn b(v: &Value, k: &str) -> Result<bool, String> {
    v.get(k).and_then(Value::as_bool).ok_or_else(|| format!("missing bool field {k}"))
}
fn conv(v: &Value, k: &str) -> Result<ConvId, String> {
    ConvId::parse(s(v, k)?).ok_or_else(|| format!("bad id in {k}"))
}
fn mid(v: &Value, k: &str) -> Result<MessageId, String> {
    MessageId::parse(s(v, k)?).ok_or_else(|| format!("bad id in {k}"))
}

fn command(v: &Value) -> Result<Command, String> {
    let c = s(v, "cmd")?;
    Ok(match c {
        "CreateAccount" => Command::CreateAccount { display_name: s(v, "display_name")?.to_string() },
        "CreateInvite" => Command::CreateInvite { reusable: v.get("reusable").and_then(Value::as_bool).unwrap_or(false) },
        "RevokeInvite" => Command::RevokeInvite { id: v.get("id").and_then(Value::as_i64).ok_or("missing id")? },
        "OpenInvite" => Command::OpenInvite { link: s(v, "link")?.to_string() },
        "AnswerRequest" => Command::AnswerRequest { id: RequestId::parse(s(v, "id")?).ok_or("bad id")?, accept: b(v, "accept")? },
        "SendText" => Command::SendText {
            conv: conv(v, "conv")?,
            text: s(v, "text")?.to_string(),
            reply_to: v.get("reply_to").and_then(Value::as_str).and_then(MessageId::parse),
            preview: v.get("preview").filter(|p| p.is_object()).map(|p| hp_api::Preview {
                url: p.get("url").and_then(Value::as_str).unwrap_or_default().to_string(),
                title: p.get("title").and_then(Value::as_str).unwrap_or_default().to_string(),
                description: p.get("description").and_then(Value::as_str).unwrap_or_default().to_string(),
            }),
        },
        "React" => Command::React { conv: conv(v, "conv")?, target: mid(v, "target")?, emoji: s(v, "emoji")?.to_string(), add: b(v, "add")? },
        "Edit" => Command::Edit { conv: conv(v, "conv")?, target: mid(v, "target")?, text: s(v, "text")?.to_string() },
        "Delete" => Command::Delete { conv: conv(v, "conv")?, target: mid(v, "target")? },
        "Forward" => Command::Forward { from_conv: conv(v, "from_conv")?, message: mid(v, "message")?, to_conv: conv(v, "to_conv")? },
        "MarkRead" => Command::MarkRead { conv: conv(v, "conv")?, up_to: mid(v, "up_to")? },
        "SetTyping" => Command::SetTyping { conv: conv(v, "conv")?, on: b(v, "on")? },
        "SetDisappearing" => Command::SetDisappearing { conv: conv(v, "conv")?, seconds: v.get("seconds").and_then(Value::as_u64).ok_or("missing seconds")? as u32 },
        "SetSetting" => Command::SetSetting(match s(v, "key")? {
            "read_receipts" => Setting::ReadReceipts(b(v, "value")?),
            "link_previews" => Setting::LinkPreviews(b(v, "value")?),
            "disappear_default" => Setting::DisappearDefault(v.get("value").and_then(Value::as_u64).ok_or("missing value")? as u32),
            "display_name" => Setting::DisplayName(s(v, "value")?.to_string()),
            k => return Err(format!("unknown setting {k}")),
        }),
        "FetchPreview" => Command::FetchPreview { url: s(v, "url")?.to_string() },
        "ListConversations" => Command::ListConversations,
        "LoadMessages" => Command::LoadMessages { conv: conv(v, "conv")?, limit: v.get("limit").and_then(Value::as_u64).unwrap_or(100) as u32 },
        // M5a §3.5: the command's own passphrase, from its `auth` field (tests only, until the
        // platform vaults); never printed
        "RevokeDevice" => Command::RevokeDevice { device: DeviceId::parse(s(v, "device")?).ok_or("bad id in device")?, auth: Secret::new(s(v, "auth")?.to_string()) },
        // M5a §8: `device` = this device's id to leave (not built yet: `NotYet`)
        "ListOwnDevices" => Command::ListOwnDevices,
        "ExcludeMailbox" => Command::ExcludeMailbox { conv: conv(v, "conv")?, excluded: b(v, "excluded")? },
        "ListMailboxes" => Command::ListMailboxes,
        "Stats" => Command::Stats,
        "Shutdown" => Command::Shutdown,
        "Foreground" => Command::Foreground(b(v, "on")?),
        other => return Err(format!("unknown command {other}")),
    })
}

fn power(j: &str) -> Result<SimulatedPower, String> {
    let v: Value = serde_json::from_str(j).map_err(|e| e.to_string())?;
    let g = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
    Ok(SimulatedPower::new(PowerSnapshot {
        battery_pct: v.get("battery").and_then(Value::as_u64).unwrap_or(100).min(100) as u8,
        charging: v.get("charging").and_then(Value::as_bool).unwrap_or(true),
        battery_saver: g("saver"),
        thermal_throttled: g("thermal"),
        metered: g("metered"),
        roaming: g("roaming"),
        os_suspended: g("suspended"),
    }))
}

fn out(v: &Value) {
    let mut o = std::io::stdout().lock();
    let _ = writeln!(o, "{v}");
    let _ = o.flush();
}

fn main() {
    let cli = Cli::parse();
    let (dir, passphrase_file, passphrase_stdin, mobile, sim_power, peer, no_discovery, port, internet, no_portmap, net_port, no_gpu_mint) = match cli.cmd {
        Sub::Run { dir, passphrase_file, passphrase_stdin, mobile, sim_power, peer, no_discovery, port, internet, no_portmap, net_port, no_gpu_mint } => (dir, passphrase_file, passphrase_stdin, mobile, sim_power, peer, no_discovery, port, internet, no_portmap, net_port, no_gpu_mint),
        Sub::FriendTest { role, dir, link_file, out, n, max_minutes } => {
            match role.as_str() {
                "owner" => friend::owner(dir, link_file, out, n, max_minutes),
                "friend" => friend::friend(dir, link_file, out, n),
                _ => {
                    eprintln!("hp-cli: --role is owner or friend");
                    std::process::exit(2);
                }
            }
            return;
        }
    };
    let passphrase = match (passphrase_file, passphrase_stdin) {
        (Some(f), _) => match std::fs::read_to_string(&f) {
            Ok(p) => p.trim_end_matches(['\r', '\n']).to_string(),
            Err(e) => {
                eprintln!("hp-cli: cannot read the passphrase file: {e}");
                std::process::exit(2);
            }
        },
        (None, true) => match read_first_line() {
            Some(p) => p,
            None => {
                eprintln!("hp-cli: no passphrase on stdin");
                std::process::exit(2);
            }
        },
        (None, false) => {
            eprintln!("hp-cli: give --passphrase-file or --passphrase-stdin");
            std::process::exit(2);
        }
    };
    let power = match sim_power.map(|j| power(&j)).transpose() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("hp-cli: bad --sim-power: {e}");
            std::process::exit(2);
        }
    };
    let internet = internet.then(|| hp_api::InternetConfig { portmap: !no_portmap, port: net_port, ..Default::default() });
    let opts = NodeOptions { dir, passphrase, mobile, power, peers: peer, discovery: !no_discovery, port, label: String::new(), internet, gpu_mint: !no_gpu_mint };
    let (tx, mut rx) = match hp_api::start(opts) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("hp-cli: start failed: {e:?}");
            std::process::exit(1);
        }
    };
    eprintln!("hp-cli: started");
    // hp-cli counts as an app in the foreground (owner decision, M4 C2: fast knock polls)
    tx.send(Command::Foreground(true));
    let tx2 = tx.clone();
    std::thread::spawn(move || {
        // Stdin's buffer is shared, so a passphrase line read earlier is not read again
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            match serde_json::from_str::<Value>(line).map_err(|e| e.to_string()).and_then(|v| command(&v)) {
                Ok(c) => {
                    let id = tx2.send(c);
                    out(&json!({"ev": "Accepted", "command": id}));
                }
                Err(e) => out(&json!({"ev": "Error", "command": null, "kind": "Invalid", "detail": e})),
            }
        }
        tx2.send(Command::Shutdown);
    });
    loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Some(e) => {
                let stop = matches!(e, Event::Stopped);
                out(&event(&e));
                if stop {
                    break;
                }
            }
            None => continue,
        }
    }
    eprintln!("hp-cli: stopped");
}

#[cfg(test)]
mod tests {
    use super::*;
    use hp_api::{MailboxItem, OwnDeviceItem};

    const D: &str = "0102030405060708090a0b0c0d0e0f10";
    const C: &str = "a0a1a2a3a4a5a6a7a8a9aaabacadaeaf";

    fn cmd(v: Value) -> Command {
        command(&v).unwrap()
    }

    /// M5a §8 (step 7): the own-device and mailbox commands as JSON lines.
    #[test]
    fn step7_commands_parse() {
        assert_eq!(cmd(json!({"cmd": "ListOwnDevices"})), Command::ListOwnDevices);
        assert_eq!(cmd(json!({"cmd": "ListMailboxes"})), Command::ListMailboxes);
        let conv = ConvId::parse(C).unwrap();
        assert_eq!(cmd(json!({"cmd": "ExcludeMailbox", "conv": C, "excluded": true})), Command::ExcludeMailbox { conv, excluded: true });
        assert_eq!(cmd(json!({"cmd": "ExcludeMailbox", "conv": C, "excluded": false})), Command::ExcludeMailbox { conv, excluded: false });
        assert!(command(&json!({"cmd": "ExcludeMailbox", "conv": C})).is_err(), "excluded is required");
        assert!(command(&json!({"cmd": "ExcludeMailbox", "conv": "zz", "excluded": true})).is_err());
        // RevokeDevice of this device (leave) is the same command; its passphrase never shows
        let c = cmd(json!({"cmd": "RevokeDevice", "device": D, "auth": "a test passphrase"}));
        assert!(matches!(&c, Command::RevokeDevice { device, .. } if device.to_string() == D));
        assert!(!format!("{c:?}").contains("passphrase"));
    }

    /// M5a §8 (step 7): the events as JSON lines.
    #[test]
    fn step7_events_print() {
        let device = DeviceId::parse(D).unwrap();
        let conv = ConvId::parse(C).unwrap();
        let e = Event::OwnDevices {
            items: vec![
                OwnDeviceItem { device, label: "laptop".into(), this_device: true, last_seen_ms: None },
                OwnDeviceItem { device, label: String::new(), this_device: false, last_seen_ms: Some(7) },
            ],
        };
        assert_eq!(
            event(&e),
            json!({"ev": "OwnDevices", "items": [
                {"device": D, "label": "laptop", "this_device": true, "last_seen_ms": null},
                {"device": D, "label": "", "this_device": false, "last_seen_ms": 7},
            ]})
        );
        let e = Event::Mailboxes { mine: vec![MailboxItem { conv, state: MailboxState::Active }, MailboxItem { conv, state: MailboxState::Asked }], serving: 2, used_bytes: 4096 };
        assert_eq!(event(&e), json!({"ev": "Mailboxes", "mine": [{"conv": C, "state": "active"}, {"conv": C, "state": "asked"}], "serving": 2, "used_bytes": 4096}));
        assert_eq!(event(&Event::DeviceAdded { device, label: "tablet".into() }), json!({"ev": "DeviceAdded", "device": D, "label": "tablet"}));
        assert_eq!(event(&Event::DeviceRevoked { device, root_exposed_if_unlocked: true }), json!({"ev": "DeviceRevoked", "device": D, "root_exposed_if_unlocked": true}));
        assert_eq!(event(&Event::Left), json!({"ev": "Left"}));
    }
}
