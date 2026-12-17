//! Two `hp-cli` processes on loopback, driven only through JSON lines (M3 spec §8): account,
//! invite, contact, a message each way. The passphrase goes in on stdin, never on the command line.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

struct Cli {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Value>,
    _dir: std::path::PathBuf,
}

impl Cli {
    fn start(name: &str, port: u16, peer: Option<u16>) -> Cli {
        let dir = std::env::temp_dir().join(format!("hp-cli-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut c = Command::new(env!("CARGO_BIN_EXE_hp-cli"));
        c.args(["run", "--passphrase-stdin", "--no-discovery", "--port", &port.to_string(), "--dir"]).arg(&dir);
        if let Some(p) = peer {
            c.args(["--peer", &format!("127.0.0.1:{p}")]);
        }
        let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().expect("spawn hp-cli");
        let mut stdin = child.stdin.take().expect("stdin");
        writeln!(stdin, "correct horse battery staple").expect("passphrase");
        let out = child.stdout.take().expect("stdout");
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines() {
                let Ok(l) = l else { break };
                let v: Value = serde_json::from_str(&l).unwrap_or_else(|e| panic!("stdout line is not JSON ({e}): {l}"));
                if tx.send(v).is_err() {
                    break;
                }
            }
        });
        Cli { child, stdin, rx, _dir: dir }
    }

    fn send(&mut self, v: Value) {
        writeln!(self.stdin, "{v}").expect("write command");
    }

    fn wait(&self, secs: u64, ev: &str, pred: impl Fn(&Value) -> bool) -> Value {
        let end = Instant::now() + Duration::from_secs(secs);
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            if let Ok(v) = self.rx.recv_timeout(left)
                && v["ev"] == ev
                && pred(&v)
            {
                return v;
            }
        }
        panic!("timeout waiting for {ev}");
    }
}

impl Drop for Cli {
    fn drop(&mut self) {
        let _ = writeln!(self.stdin, "{}", json!({"cmd": "Shutdown"}));
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            if let Ok(Some(_)) = self.child.try_wait() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = self.child.kill();
        let _ = std::fs::remove_dir_all(&self._dir);
    }
}

#[test]
fn two_cli_nodes_chat() {
    let mut a = Cli::start("a", 47131, None);
    let mut b = Cli::start("b", 47132, Some(47131));
    a.wait(30, "Started", |_| true);
    b.wait(30, "Started", |_| true);
    a.send(json!({"cmd": "CreateAccount", "display_name": "Alice"}));
    b.send(json!({"cmd": "CreateAccount", "display_name": "Bob"}));
    a.wait(60, "AccountReady", |_| true);
    b.wait(60, "AccountReady", |_| true);
    // an invalid line is reported, not fatal
    a.send(json!({"cmd": "NoSuchCommand"}));
    a.wait(10, "Error", |v| v["kind"] == "Invalid");
    a.send(json!({"cmd": "CreateInvite", "reusable": false}));
    let link = a.wait(30, "InviteCreated", |_| true)["link"].as_str().expect("link").to_string();
    b.send(json!({"cmd": "OpenInvite", "link": link}));
    let cb = b.wait(120, "ContactAdded", |_| true)["conv"].as_str().expect("conv").to_string();
    let ca = a.wait(120, "ContactAdded", |_| true)["conv"].as_str().expect("conv").to_string();
    a.send(json!({"cmd": "SendText", "conv": ca, "text": "hello from a"}));
    b.wait(60, "MessageReceived", |v| v["item"]["text"] == "hello from a");
    b.send(json!({"cmd": "SendText", "conv": cb, "text": "hello from b"}));
    a.wait(60, "MessageReceived", |v| v["item"]["text"] == "hello from b");
}

/// M5a §8 (step 7): the own-device and mailbox commands as JSON lines on one node, and nothing
/// secret on stderr: a `RevokeDevice` passphrase (§3.5) never shows there or on stdout.
#[test]
fn own_devices_and_mailboxes_as_json_lines() {
    let dir = std::env::temp_dir().join(format!("hp-cli-test-own-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut child = Command::new(env!("CARGO_BIN_EXE_hp-cli"))
        .args(["run", "--passphrase-stdin", "--no-discovery", "--port", "47135", "--dir"])
        .arg(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn hp-cli");
    let mut stdin = child.stdin.take().expect("stdin");
    writeln!(stdin, "correct horse battery staple").expect("passphrase");
    let out = child.stdout.take().expect("stdout");
    let (tx, rx) = channel::<Value>();
    let lines = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let all = lines.clone();
    std::thread::spawn(move || {
        for l in BufReader::new(out).lines() {
            let Ok(l) = l else { break };
            all.lock().expect("lines").push_str(&l);
            let v: Value = serde_json::from_str(&l).unwrap_or_else(|e| panic!("stdout line is not JSON ({e}): {l}"));
            if tx.send(v).is_err() {
                break;
            }
        }
    });
    let wait = |ev: &str| -> Value {
        let end = Instant::now() + Duration::from_secs(60);
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            if let Ok(v) = rx.recv_timeout(left)
                && v["ev"] == ev
            {
                return v;
            }
        }
        panic!("timeout waiting for {ev}");
    };
    let mut send = |v: Value| writeln!(stdin, "{v}").expect("write command");
    wait("Started");
    send(json!({"cmd": "CreateAccount", "display_name": "Alice"}));
    wait("AccountReady");
    send(json!({"cmd": "ListOwnDevices"}));
    let v = wait("OwnDevices");
    let items = v["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "{v}");
    assert_eq!((&items[0]["this_device"], &items[0]["label"], &items[0]["last_seen_ms"]), (&json!(true), &json!(""), &Value::Null), "{v}");
    assert_eq!(items[0]["device"].as_str().map(str::len), Some(32), "{v}");
    send(json!({"cmd": "ListMailboxes"}));
    assert_eq!(wait("Mailboxes"), json!({"ev": "Mailboxes", "mine": [], "serving": 0, "used_bytes": 0}));
    send(json!({"cmd": "ExcludeMailbox", "conv": "77777777777777777777777777777777", "excluded": true}));
    assert_eq!(wait("Error")["kind"], "NotFound");
    send(json!({"cmd": "RevokeDevice", "device": "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee", "auth": "a secret test passphrase"}));
    assert_eq!(wait("Error")["kind"], "NotAllowed");
    send(json!({"cmd": "Shutdown"}));
    wait("Stopped");
    let status = child.wait_with_output().expect("hp-cli exits");
    let err = String::from_utf8_lossy(&status.stderr);
    for secret in ["a secret test passphrase", "correct horse battery staple"] {
        assert!(!err.contains(secret), "stderr shows a passphrase");
        assert!(!lines.lock().expect("lines").contains(secret), "stdout shows a passphrase");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// D17 (M3 spec §5.8): no `hp-api` command and no `hp-cli` option disables relaying, carrying or
/// mailbox duty. `--sim-power` only simulates the device's state and is exempt.
#[test]
fn no_switch_disables_contribution() {
    let bad = |s: &str| {
        let l = s.to_ascii_lowercase();
        let neg = ["disable", "no", "stop", "off"];
        let duty = ["relay", "carry", "mailbox", "forward"];
        neg.iter().any(|n| l.find(n).is_some_and(|i| duty.iter().any(|d| l[i..].contains(d))))
    };
    // hp-cli: every option name and help line
    for args in [vec!["--help"], vec!["run", "--help"]] {
        let o = Command::new(env!("CARGO_BIN_EXE_hp-cli")).args(&args).output().expect("help");
        let help = String::from_utf8_lossy(&o.stdout);
        for line in help.lines().filter(|l| !l.contains("sim-power") && !l.contains("\"battery\"")) {
            assert!(!bad(line), "hp-cli {args:?}: {line}");
        }
    }
    // hp-api: every Command variant, Setting variant and their doc lines
    let api = include_str!("../../hp-node/src/api.rs");
    for name in ["pub enum Command", "pub enum Setting"] {
        let start = api.find(name).expect(name);
        let body = &api[start..start + api[start..].find("\n}").expect("enum end")];
        for line in body.lines() {
            assert!(!bad(line), "{name}: {line}");
        }
    }
}

/// M4 §15.24 (orch, 2026-12-09): the test-only `sim` features of `hp-route` and `hp-node` (a lower
/// postage floor, changed quotas) never reach a production build. A crate outside the simulator
/// and test crates must not enable them in a normal dependency or in its default features.
#[test]
fn sim_feature_never_reaches_a_production_build() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    // crates that only test or simulate (never linked into the app) may enable it in a dependency
    let test_crates = ["hp-netsim", "hp-sim"];
    let mut checked = 0;
    for entry in std::fs::read_dir(&root).expect("crates") {
        let dir = entry.expect("entry").path();
        let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        let Ok(toml) = std::fs::read_to_string(dir.join("Cargo.toml")) else { continue };
        checked += 1;
        let mut section = String::new();
        for line in toml.lines() {
            let l = line.trim();
            if l.starts_with('[') {
                section = l.to_string();
                continue;
            }
            if l.starts_with('#') {
                continue;
            }
            let enables_sim = (l.contains("hp-route") || l.contains("hp-node")) && (l.contains("\"sim\"") || l.contains("/sim"));
            // a normal dependency of a production crate
            if section == "[dependencies]" && enables_sim {
                assert!(test_crates.contains(&name.as_str()), "{name}: a normal dependency enables `sim`: {l}");
            }
            // a production crate's default features, or any of its features
            // (hp-node may define its own opt-in feature `sim`, which forwards to hp-route's)
            let own_sim = name == "hp-node" && l.starts_with("sim =");
            if section == "[features]" && !test_crates.contains(&name.as_str()) && !own_sim {
                assert!(!l.contains("hp-route/sim") && !l.contains("hp-node/sim"), "{name}: a feature enables `sim`: {l}");
            }
            // nobody turns `sim` on by default
            if section == "[features]" && l.starts_with("default") {
                assert!(!l.contains("sim"), "{name}: `sim` in the default features: {l}");
            }
        }
    }
    assert!(checked > 10, "the workspace crates were read ({checked})");
}
