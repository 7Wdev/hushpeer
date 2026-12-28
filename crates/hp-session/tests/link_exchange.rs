//! Rust ≡ Python for the exchange that proves a link (M4 §15.15): computes the results for
//! `reference/vectors/m4-link-exchange-inputs.kat`, whose inputs the independent Python reference
//! chose. A script (M1b §13) makes the session; then the dialer's offer and the acceptor's answer
//! go as the next messages in it, and each side opens the other's. The two sides are compared by a
//! SHA-256 of their lines, `<case> <name>=<value>`.
//!
//! The link's values are made here by the spec's formula, since the app's own maker of them is the
//! node's: its test `exchange::tests::the_values_are_the_references` has the same numbers.

use std::fmt::Write as _;
use std::path::PathBuf;

use hp_crypto::{derive_key, keyed_hash, labels, sha256, SecretBytes};
use hp_session::testkit::{hex, run_devices, unhex, Run, Script};
use hp_session::{Device, Event};
use hp_wire::session::{ctype, ContentObject, Envelope};
use hp_wire::{Frame, FrameSize};

/// The SHA-256 of the reference's lines, less its four `pieces`. Both sides had theirs before either
/// saw the other's (orch, 2026-12-28).
const REFERENCE: &str = "2f1ae8a2b30a653ca8ed83771931d8b3078acb249c1a2465f7a04699e8c1ba86";

fn cases(name: &str) -> Vec<Vec<(String, String)>> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../reference/vectors/{name}-inputs.kat"));
    let text = std::fs::read_to_string(path).expect("the reference's inputs").replace('\r', "");
    text.split("\n\n")
        .map(|r| r.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once(" = ")).map(|(k, v)| (k.trim().to_string(), v.trim().trim_start_matches("text:").to_string())).collect())
        .filter(|c: &Vec<_>| !c.is_empty())
        .collect()
}

/// For a comparison line by line.
fn keep(name: &str, out: &str) {
    if let Some(dir) = std::env::var_os("HP_REFERENCE_OUT") {
        std::fs::write(PathBuf::from(dir).join(format!("{name}-rust.txt")), out).unwrap();
    }
}

/// The script of case `c`, run: its last time and its devices.
fn ran(c: &[(String, String)]) -> (u64, Vec<Run>) {
    let script: String = c.iter().filter(|(k, _)| k.starts_with("script_")).map(|(_, v)| format!("{v}\n")).collect();
    let script = Script::parse(&script).unwrap();
    let now = script.ops.last().unwrap().1;
    (now, run_devices(&script).unwrap().1)
}

/// `KEY` records in their order, `<prefix>_<name>`; a name that comes twice is numbered.
fn keys(out: &mut String, case: &str, prefix: &str, evs: &[Event]) {
    let list: Vec<(String, String)> = evs.iter().filter_map(|e| if let Event::Key(k, v) = e { Some((k.to_string(), hex(v))) } else { None }).collect();
    for (i, (k, v)) in list.iter().enumerate() {
        let n = list[..i].iter().filter(|(x, _)| x == k).count() + 1;
        let twice = list.iter().filter(|(x, _)| x == k).count() > 1;
        let _ = if twice { writeln!(out, "{case} {prefix}_{k}_{n}={v}") } else { writeln!(out, "{case} {prefix}_{k}={v}") };
    }
}

#[test]
fn the_results_are_the_references() {
    let mut out = String::new();
    for c in cases("m4-link-exchange") {
        let get = |k: &str| c.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str()).unwrap_or_else(|| panic!("no {k}"));
        let case = get("case");
        let (now, mut devs) = ran(&c);
        let at = |devs: &[Run], n: &str| devs.iter().position(|d| d.0 == n).unwrap();
        let (dialer, acceptor) = (at(&devs, get("dialer")), at(&devs, get("acceptor")));
        let secret = unhex(get("link_secret")).unwrap();
        let k = [0u8, 1].map(|kind| derive_key::<32>(&labels::ROUTE_LINK_BINDING, &[&secret[..], &[kind]].concat()));
        let value = |k: &SecretBytes<32>, d: &Device| keyed_hash(k, &[&d.account[..], &d.device_id[..]].concat())[..16].to_vec();
        let values = [value(&k[0], &devs[dialer].1), value(&k[1], &devs[acceptor].1)];
        let mut put = |name: &str, v: String| {
            let _ = writeln!(out, "{case} {name}={v}");
        };
        put("k0", hex(k[0].expose_secret()));
        put("k1", hex(k[1].expose_secret()));
        put("value_dialer", hex(&values[0]));
        put("value_acceptor", hex(&values[1]));
        for (kind, name, from, to) in [(0u8, "offer", dialer, acceptor), (1, "answer", acceptor, dialer)] {
            let payload = [&[kind][..], &values[usize::from(kind)]].concat();
            let content = ContentObject { ctype: ctype::LINK_BINDING, sent_ms: 0, parents: Vec::new(), payload: payload.clone() }.encode().unwrap();
            let (to_id, from_id) = ((devs[to].1.account, devs[to].1.device_id), (devs[from].1.account, devs[from].1.device_id));
            let (_, d, rng) = &mut devs[from];
            let session = d.active_session(&to_id.0, &to_id.1).unwrap();
            let sent = d.send_binding_to(&to_id.0, &to_id.1, payload.clone(), now, rng).unwrap();
            let env: Vec<_> = sent.iter().filter_map(|e| if let Event::Emit { envelope, .. } = e { Some(*envelope) } else { None }).collect();
            assert_eq!(env.len(), 1, "one envelope and nothing with it");
            let _ = writeln!(out, "{case} {name}_session_id={}", hex(&session));
            let _ = writeln!(out, "{case} {name}_content={}", hex(&content));
            let _ = writeln!(out, "{case} {name}_dm=0100{}", hex(&content));
            keys(&mut out, case, &format!("{name}_send"), &sent);
            let Ok(Envelope::Ratchet(r)) = Envelope::decode(&env[0]) else { panic!("a ratchet message") };
            let _ = writeln!(out, "{case} {name}_hint={}", hex(&r.hint));
            let _ = writeln!(out, "{case} {name}_envelope={}", hex(&env[0]));
            let _ = writeln!(out, "{case} {name}_frame={}", hex(&Frame::Flow(env[0].to_vec()).encode(FrameSize::M).unwrap()));
            let (_, d, rng) = &mut devs[to];
            let got = d.deliver_flow(1, &env[0], now, rng);
            keys(&mut out, case, &format!("{name}_recv"), &got);
            let brought = got.iter().find_map(|e| if let Event::Control { account, device, ctype: ctype::LINK_BINDING, sent_ms: 0, payload } = e { Some(((*account, *device), payload.0.to_vec())) } else { None });
            assert_eq!(brought, Some((from_id, payload)), "{case}: the {name} opens at the other end, as its sender's");
        }
    }
    keep("m4-link-exchange", &out);
    assert_eq!((out.lines().count(), hex(&sha256(out.as_bytes()))), (70, REFERENCE.to_string()));
}

/// M5a §3.4: the seven receipts of a device that stays for one that leaves, in two sessions, one
/// that either of them started: sealed one after the other, each covered under the tag of its day and
/// built into its bundle but for the postage. The leaving device opens each.
#[test]
fn the_leave_receipts_are_the_references() {
    use hp_crypto::{hash, tag, CoverKey, TagKind};
    use hp_wire::consts::{BUNDLE_HOPS_INITIAL, LEAVE_RECEIPT_DAYS, SPRAY_COPIES};
    use hp_wire::{Bundle, BundleFields, BundleKind, Payload};
    const DAY: u64 = 86_400_000;
    let mut out = String::new();
    for c in cases("m5a-leave-receipt") {
        let get = |k: &str| c.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str()).unwrap_or_else(|| panic!("no {k}"));
        let case = get("case");
        let commit: u64 = get("commit_ms").parse().unwrap();
        let (_, mut devs) = ran(&c);
        let at = |devs: &[Run], n: &str| devs.iter().position(|d| d.0 == n).unwrap();
        let (n, e) = (at(&devs, get("stays")), at(&devs, get("leaves")));
        let (own, leaver) = (devs[n].1.account, devs[e].1.device_id);
        assert_eq!(devs[e].1.account, own, "one account");
        let key = SecretBytes::<32>::from_array(unhex(get("tag_key")).unwrap().try_into().unwrap());
        let id = &hash(&unhex(get("manifest")).unwrap())[..8];
        let receipt = ContentObject { ctype: ctype::DELIVERED, sent_ms: commit, parents: Vec::new(), payload: [&[1][..], id].concat() };
        let content = receipt.encode().unwrap();
        let session = devs[n].1.active_session(&own, &leaver).unwrap();
        for (k, v) in [("receipt_id", hex(id)), ("content", hex(&content)), ("dm", format!("0101{}{}", hex(&own), hex(&content))), ("session_id", hex(&session))] {
            let _ = writeln!(out, "{case} {k}={v}");
        }
        // N's own work first, as when it takes the leave
        let mut made = Vec::new();
        for day in LEAVE_RECEIPT_DAYS {
            let (_, d, rng) = &mut devs[n];
            let sent = d.send_own_receipt(&leaver, &receipt, commit, rng).unwrap();
            let env: Vec<_> = sent.iter().filter_map(|x| if let Event::Emit { envelope, .. } = x { Some(*envelope) } else { None }).collect();
            assert_eq!(env.len(), 1);
            let due = commit + u64::from(day) * DAY;
            let input = |k: &str| get(&format!("day{day}_{k}")).to_string();
            assert_eq!(input("release_ms"), due.to_string());
            let expiry = ((due + 3 * DAY - input("drawn_ms").parse::<u64>().unwrap()) / 60_000) as u32;
            assert_eq!(input("expiry_min"), expiry.to_string());
            let epoch = due / DAY;
            let t0 = tag(&key, TagKind::Device(&leaver), epoch);
            let spare = unhex(&input("spare_tags")).unwrap();
            let mut tags = [t0; 5];
            for (t, s) in tags[1..].iter_mut().zip(spare.chunks(8)) {
                t.copy_from_slice(s);
            }
            let payload = CoverKey::device(&key, &leaver, epoch).cover(&tags, &env[0]);
            let b = Bundle::new(
                BundleKind::Msg,
                BundleFields { priority: 2, hops_left: BUNDLE_HOPS_INITIAL, copies: SPRAY_COPIES, expiry, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new(payload)) },
            )
            .unwrap();
            made.push((day, epoch, sent, env[0], b));
        }
        for (day, epoch, sent, env, b) in made {
            let p = format!("day{day}");
            let mut put = |k: &str, v: String| {
                let _ = writeln!(out, "{case} {p}_{k}={v}");
            };
            put("epoch", epoch.to_string());
            put("envelope", hex(&env));
            put("tag", hex(&b.tags()[0]));
            put("tags", hex(&b.tags().concat()));
            let Payload::Sealed(payload) = b.payload() else { panic!("sealed") };
            put("payload", hex(&payload[..]));
            put("bundle_id", hex(b.bundle_id()));
            put("bundle", hex(&b.encode()));
            keys(&mut out, case, &format!("{p}_send"), &sent);
            // E takes it as it comes: the cover off, then its session
            let opened = CoverKey::device(&key, &leaver, epoch).uncover(b.tags(), payload).expect("its cover fits");
            assert_eq!(opened, env);
            let (_, d, rng) = &mut devs[e];
            let got = d.deliver(1, &opened, commit + u64::from(day) * DAY, rng);
            keys(&mut out, case, &format!("{p}_recv"), &got);
            let brought = got.iter().any(|x| matches!(x, Event::Control { account, ctype: ctype::DELIVERED, payload, .. } if *account == own && payload.0[..] == receipt.payload[..]));
            assert!(brought, "{case}, day {day}: E opens it");
        }
    }
    keep("m5a-leave-receipt", &out);
    // the reference's lines, less the cover's inner values and `pieces`; both sides had theirs before
    // either saw the other's (orch, 2026-12-28)
    let sum = "1612c4f3159d7d1492cd1df6a5cfd6685f4656498f0b31ed0345e5e73bf02b43";
    assert_eq!((out.lines().count(), hex(&sha256(out.as_bytes()))), (220, sum.to_string()));
}
