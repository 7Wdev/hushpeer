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
