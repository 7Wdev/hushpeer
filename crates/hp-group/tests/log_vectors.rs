//! The rules of M5b-groups.md §6.3 against histories that other programs have solved: the cases of
//! the spec's model and of the reference, and random histories of both. How a file reads is said at
//! its top. `HP_GROUP_LOG_VECTORS=<file>` runs a longer one of the same form.

use std::collections::{BTreeMap, BTreeSet};

use hp_group::log::{AccountId, Added, Body, Cutoffs, DeviceId, DeviceKeys, Inserted, KeyHash, Keys, Log, Op, OpHash, Role, State, Verdict, Who};

fn account(name: &str) -> AccountId {
    let mut a = [0; 32];
    a[..name.len()].copy_from_slice(name.as_bytes());
    a
}

fn name(a: &AccountId) -> String {
    a.iter().take_while(|b| **b != 0).map(|b| *b as char).collect()
}

fn device(owner: &str, n: &str) -> DeviceId {
    let mut d = [0; 16];
    let s = format!("{owner}{n}");
    d[..s.len()].copy_from_slice(s.as_bytes());
    d
}

/// `A1` is the true key of device 1 of A, `A1~` one that somebody has made up for it.
fn key(name: &str) -> KeyHash {
    let mut k = [b'k'; 32];
    k[..name.len()].copy_from_slice(name.as_bytes());
    k
}

fn key_of(d: &DeviceId) -> KeyHash {
    key(&d.iter().take_while(|b| **b != 0).map(|b| *b as char).collect::<String>())
}

/// Keys that `owner`'s devices have: `1=A1,2=A2~`.
fn listed(owner: &str, s: &str) -> DeviceKeys {
    fields(s).into_iter().map(|(d, k)| (device(owner, d), key(k))).collect()
}

/// What an app knows beside the log.
#[derive(Default)]
struct App {
    /// It has a session with every device, and every manifest.
    all: bool,
    said: BTreeSet<DeviceId>,
    /// Devices 1 and 2 are in every manifest that isn't here.
    manifests: BTreeMap<AccountId, Vec<DeviceId>>,
}

impl Keys for App {
    fn said(&self, _: &AccountId, d: &DeviceId) -> Option<KeyHash> {
        (self.all || self.said.contains(d)).then(|| key_of(d))
    }

    fn in_manifest(&self, a: &AccountId, d: &DeviceId) -> bool {
        self.all || self.manifests.get(a).map_or([device(&name(a), "1"), device(&name(a), "2")].contains(d), |m| m.contains(d))
    }

    fn manifest_agrees(&self, _: &OpHash) -> bool {
        true
    }
}

fn who(v: &str) -> Who {
    if v == "all" { Who::All } else { Who::Admins }
}

/// `add=all,write=admins`
fn fields(s: &str) -> BTreeMap<&str, &str> {
    s.split(',').filter_map(|f| f.split_once('=')).collect()
}

#[derive(Default)]
struct Case {
    name: String,
    cap: usize,
    ops: Vec<Op>,
    came: Vec<OpHash>,
    /// The order in which the `Devices` came.
    devices: Vec<OpHash>,
    app: App,
    is: String,
    stands: BTreeSet<OpHash>,
    /// The keys that count now, for each person, if the file says so.
    keys: Option<BTreeMap<AccountId, DeviceKeys>>,
}

fn read(text: &str) -> Vec<Case> {
    let mut out: Vec<Case> = Vec::new();
    for line in text.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        if word == "case" {
            out.push(Case { name: rest.into(), cap: 250, app: App { all: true, ..App::default() }, ..Case::default() });
            continue;
        }
        let case = out.last_mut().expect("a case first");
        let hash = |n: &str| case.ops[n.parse::<usize>().unwrap()].hash;
        match word {
            "cap" => case.cap = rest.parse().unwrap(),
            "devices" => case.devices = rest.split(' ').map(hash).collect(),
            "said" => case.app.said = rest.split(' ').map(|d| device(&d[..1], &d[1..])).collect(),
            "manifest" => {
                let one = |m: &str| m.split_once(':').map(|(a, d)| (account(a), d.split('+').map(|d| device(a, d)).collect()));
                case.app.manifests = rest.split(' ').filter_map(one).collect();
            }
            "keys" => {
                let one = |m: &str| m.split_once(':').map(|(a, k)| (account(a), k.split('+').filter_map(|k| k.split_once('=')).map(|(d, k)| (device(a, d), key(k))).collect()));
                case.keys = Some(rest.split(' ').filter_map(one).collect());
            }
            "came" | "accepts" => case.came = rest.split(' ').map(hash).collect(),
            "is" => case.is = rest.into(),
            "stands" => case.stands = rest.split(' ').filter(|n| !n.is_empty()).map(hash).collect(),
            "op" => {
                let f: Vec<&str> = rest.split(' ').collect();
                // a history with keys has three fields more, and then nothing is known but from it
                let (f, more) = f.split_at(7);
                let [n, h, by, dev, kind, arg, parents] = f[..] else { panic!("{line}") };
                let true_key = format!("{by}{dev}");
                let [signed, keys, join] = if let [a, b, c] = more[..] { [a, b, c] } else { [&true_key, "-", "-"] };
                case.app.all &= more.is_empty();
                // `join` is the number of the `Add`, or the join key's name, which the `Add` has then in `keys`
                let named = if kind == "add" { keys } else { join };
                let number = if named == "-" { n } else { named };
                let join_key = if more.is_empty() { [0; 32] } else { key(&format!("join {number}")) };
                assert_eq!(n.parse::<usize>().unwrap(), case.ops.len());
                let mut op_hash = [0; 32];
                op_hash[..8].copy_from_slice(&u64::from_str_radix(h, 16).unwrap().to_be_bytes());
                op_hash[8..12].copy_from_slice(&n.parse::<u32>().unwrap().to_be_bytes());
                let set = fields(arg);
                let cutoffs = Cutoffs::default();
                let body = match kind {
                    "create" => Body::Create { write: Who::All, add: Who::Admins, timer_s: 0, picture: false },
                    "add" => Body::Add { people: arg.split(',').map(|a| Added { account: account(a), join_key }).collect() },
                    "remove" => Body::Remove { account: account(arg), cutoffs },
                    "leave" => Body::Leave { cutoffs },
                    "promote" => Body::Promote { account: account(arg), keys: listed(arg, keys) },
                    "demote" => Body::Demote { account: account(arg), keys: listed(arg, keys), cutoffs },
                    "mute" => Body::Mute { account: account(arg), cutoffs },
                    "unmute" => Body::Unmute { account: account(arg), cutoffs },
                    "policy" => Body::SetPolicy { write: set.get("write").map(|v| who(v)), add: set.get("add").map(|v| who(v)), cutoffs },
                    "profile" => Body::SetProfile {
                        name: arg.contains("name"),
                        description: arg.contains("description"),
                        picture: arg.contains("picture"),
                    },
                    "timer" => Body::SetTimer { timer_s: arg.parse().unwrap() },
                    "offer" => Body::TransferOwner { to: account(arg), keys: listed(arg, keys) },
                    "accept" => Body::Accept { offer: hash(arg) },
                    "devices" => Body::Devices { keys: listed(by, keys), revoked: if arg == "-" { vec![] } else { vec![device(by, arg)] }, join_key: (join != "-").then_some(join_key) },
                    _ => panic!("{line}"),
                };
                let parents = parents.split(',').filter(|p| *p != "-").map(hash).collect();
                case.ops.push(Op { hash: op_hash, account: account(by), device: device(by, dev), key: key(signed), parents, body });
            }
            _ => panic!("{line}"),
        }
    }
    out
}

fn show(s: &State, case: &Case) -> BTreeMap<String, String> {
    let role = |r| match r {
        Role::Owner => "owner",
        Role::Admin => "admin",
        Role::Member => "member",
    };
    let people = s.people.iter().map(|(a, p)| format!("{}:{}{}", name(a), role(p.role), if p.muted { "/muted" } else { "" }));
    let may = |w| if w == Who::All { "all" } else { "admins" };
    let number = |h: &OpHash| case.ops.iter().position(|o| o.hash == *h).unwrap().to_string();
    let mut out: BTreeMap<String, String> = [
        ("owners", s.owners.iter().map(name).collect::<Vec<_>>().join(",")),
        ("people", people.collect::<Vec<_>>().join(",")),
        ("add", may(s.add).into()),
        ("write", may(s.write).into()),
        ("timer", s.timer_s.to_string()),
        ("name", number(&s.name)),
        ("description", number(&s.description)),
    ]
    .map(|(k, v)| (k.into(), v))
    .into();
    if let Some(p) = &s.picture {
        out.insert("picture".into(), number(p));
    }
    out
}

/// The log of a case. `came` first, each with what it hangs on, then the rest from the end, so
/// that many operations have to wait for their parents.
fn build(case: &Case) -> Log {
    let by_hash: BTreeMap<OpHash, &Op> = case.ops.iter().map(|o| (o.hash, o)).collect();
    let mut log = Log::new(case.ops[0].clone()).unwrap();
    fn give(log: &mut Log, by_hash: &BTreeMap<OpHash, &Op>, h: &OpHash) {
        let op = by_hash[h];
        if matches!(op.body, Body::Create { .. }) {
            return;
        }
        for p in &op.parents {
            give(log, by_hash, p);
        }
        log.insert(op.clone(), 1).unwrap();
    }
    if !case.devices.is_empty() {
        log.take_over(case.came.clone(), case.devices.clone());
    }
    for a in &case.came {
        give(&mut log, &by_hash, a);
    }
    for op in case.ops[1..].iter().rev() {
        log.insert(op.clone(), 1).unwrap();
    }
    assert_eq!(log.len(), case.ops.len(), "{}", case.name);
    assert!(log.missing().is_empty());
    log
}

fn check(text: &str) -> usize {
    let cases = read(text);
    let mut wrong = Vec::new();
    for case in &cases {
        let log = build(case);
        let judged = log.judge_with_room(&case.app, case.cap);
        let is = show(judged.state(), case);
        let want: BTreeMap<String, String> = case.is.split(' ').filter_map(|f| f.split_once('=')).map(|(k, v)| (k.into(), v.into())).collect();
        let mut differs: Vec<String> = want.iter().filter(|(k, v)| is.get(*k) != Some(v)).map(|(k, v)| format!("{k}: {:?}, not {v}", is.get(k))).collect();
        let stands: BTreeSet<OpHash> = case.ops.iter().map(|o| o.hash).filter(|h| matches!(judged.verdict(h), Some(Verdict::Stands(_)))).collect();
        let odd: Vec<usize> = (0..case.ops.len()).filter(|&i| stands.contains(&case.ops[i].hash) != case.stands.contains(&case.ops[i].hash)).collect();
        if let Some(want) = &case.keys {
            let is: BTreeMap<AccountId, DeviceKeys> = judged.state().people.keys().map(|a| (*a, judged.keys_of(a).to_vec())).collect();
            if is != *want {
                let show = |m: &BTreeMap<AccountId, DeviceKeys>| m.iter().map(|(a, k)| format!("{}:{}", name(a), k.iter().map(|(_, k)| String::from_utf8_lossy(k).replace("kk", "")).collect::<Vec<_>>().join("+"))).collect::<Vec<_>>().join(" ");
                differs.push(format!("keys {}, not {}", show(&is), show(want)));
            }
        }
        if !differs.is_empty() || !odd.is_empty() {
            wrong.push(format!("{}: {} operations; {differs:?}; verdict on {odd:?}", case.name, case.ops.len()));
        }
        // with the first `Accept`s handed on, any order of arrival gives the same
        let mut other = Log::new(case.ops[0].clone()).unwrap();
        other.take_over(judged.first_accepts(), log.devices_in_order());
        for op in case.ops[1..].iter().rev() {
            assert!(!matches!(other.insert(op.clone(), 1), Ok(Inserted::Known)));
        }
        let again = other.judge_with_room(&case.app, case.cap);
        assert_eq!(again.first_accepts(), judged.first_accepts());
        assert_eq!(again.state(), judged.state(), "{}", case.name);
    }
    wrong.sort_by_key(|w| w.split(": ").nth(1).and_then(|n| n.split(' ').next()?.parse::<usize>().ok()));
    assert!(wrong.is_empty(), "{} of {} differ:\n{}", wrong.len(), cases.len(), wrong[..wrong.len().min(8)].join("\n"));
    cases.len()
}

#[test]
fn the_histories_of_the_model_and_of_the_reference() {
    let n = check(include_str!("vectors/m5b-log.kat"));
    assert!(n > 60, "{n}");
}

/// Whose key it is (layouts §4.3): the cases of the plan's model, and random histories of it.
#[test]
fn the_histories_with_keys() {
    let n = check(include_str!("vectors/m5b-keys.kat"));
    assert!(n > 60, "{n}");
}

#[test]
fn a_longer_file() {
    let Ok(path) = std::env::var("HP_GROUP_LOG_VECTORS") else { return };
    println!("{} histories", check(&std::fs::read_to_string(path).unwrap()));
}
