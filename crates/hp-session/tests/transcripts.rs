//! M1b §13 and M1-review D5: runs every script of `docs/spec/m1-scripts/`, writes the transcripts
//! to `tests/transcripts/` (git-ignored, regenerated on every run), and checks their SHA-256
//! against `docs/spec/m1-scripts/transcripts.sha256` (`sha256sum` format), the checksums of the
//! transcripts both implementations agreed on (M1-review §2a). The file is required. On a
//! mismatch, run the reference and `diff`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use hp_crypto::sha256;
use hp_session::testkit::{hex, run, Script};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn scripts_dir() -> PathBuf {
    root().join("../../docs/spec/m1-scripts")
}

fn scripts() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(scripts_dir()).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "hps")).collect();
    v.sort();
    v
}

/// Counts `RECV` results and other record kinds.
fn summary(t: &str) -> BTreeMap<String, usize> {
    let mut m = BTreeMap::new();
    for l in t.lines().skip(2) {
        let w: Vec<&str> = l.split(' ').collect();
        let k = match w.get(2) {
            Some(&"RECV") => format!("RECV {}", w.get(4).unwrap_or(&"")),
            Some(k) => k.to_string(),
            None => continue,
        };
        *m.entry(k).or_insert(0) += 1;
    }
    m
}

#[test]
fn all_scripts() {
    let out_dir = root().join("tests/transcripts");
    std::fs::create_dir_all(&out_dir).unwrap();
    let list = scripts();
    assert!(list.len() >= 20, "at least 20 scripts");
    let mut sums = String::new();
    let mut total = 0usize;
    for p in list {
        let s = Script::parse(&std::fs::read_to_string(&p).unwrap()).unwrap();
        let t = run(&s).unwrap_or_else(|e| panic!("{}: {e}", s.name));
        let sum = summary(&t);
        println!("{:<26} {:?}", s.name, sum);
        for k in sum.keys() {
            assert!(!k.contains("KeyConfirmationFailed") && !k.contains("BadIdentityBlock") && !k.contains("Malformed"), "{}: {k}", s.name);
        }
        // determinism: a second run is identical
        assert_eq!(run(&s).unwrap(), t, "{} is not deterministic", s.name);
        let name = format!("{}.hpt", s.name);
        std::fs::write(out_dir.join(&name), &t).unwrap();
        total += t.len();
        sums.push_str(&format!("{}  {name}\n", hex(&sha256(t.as_bytes()))));
    }
    println!("transcripts: {total} bytes in {}", out_dir.display());
    let agreed = scripts_dir().join("transcripts.sha256");
    let stored = std::fs::read_to_string(&agreed).unwrap_or_else(|_| panic!("missing {}: it holds the agreed checksums (M1-review D5)", agreed.display()));
    if stored.replace("\r\n", "\n") != sums {
        panic!("transcripts differ from the agreed checksums in {}; run the reference and diff. Now:\n{sums}", agreed.display());
    }
    println!("all {} transcripts match docs/spec/m1-scripts/transcripts.sha256", sums.lines().count());
}

/// The scripts of `m1-scripts/s37`, by the reference implementation: the difficult cases of §3.7. Both
/// sides made the sums on their own, and they were equal (issue #1, 7996104328, 8005091972).
#[test]
fn scripts_of_sessions_with_numbers() {
    let dir = scripts_dir().join("s37");
    let mut list: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "hps")).collect();
    list.sort();
    assert_eq!(list.len(), 16);
    // four at once: some of them have 4 000 messages, and an `ORDER` over all of them for each one
    let sums: Vec<String> = std::thread::scope(|scope| {
        let of = |k: usize| list.iter().skip(k).step_by(4).cloned().collect::<Vec<_>>();
        let all: Vec<_> = (0..4)
            .map(|k| {
                let some = of(k);
                scope.spawn(move || {
                    let mut sums = Vec::new();
                    for p in some {
                        let s = Script::parse(&std::fs::read_to_string(&p).unwrap()).unwrap();
                        let t = run(&s).unwrap_or_else(|e| panic!("{}: {e}", s.name));
                        println!("{:<26} {:?}", s.name, summary(&t));
                        sums.push(format!("{}  {}.hpt", hex(&sha256(t.as_bytes())), s.name));
                    }
                    sums
                })
            })
            .collect();
        all.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    let mut sums = sums;
    sums.sort_by(|a, b| a[64..].cmp(&b[64..]));
    let want = std::fs::read_to_string(dir.join("transcripts.sha256")).unwrap();
    assert_eq!(sums, want.lines().collect::<Vec<_>>());
}

/// The scripts of `m1-scripts/s6`: which pending object goes (§6.4), and made-up chunks (§6.6), with
/// the sums that both sides made on their own.
#[test]
fn scripts_of_what_is_held() {
    let dir = scripts_dir().join("s6");
    let out_dir = root().join("tests/transcripts");
    std::fs::create_dir_all(&out_dir).unwrap();
    let mut sums = Vec::new();
    let mut of = |name: &str| {
        let s = Script::parse(&std::fs::read_to_string(dir.join(format!("{name}.hps"))).unwrap()).unwrap();
        assert_eq!(s.name, name);
        let t = run(&s).unwrap();
        assert_eq!(run(&s).unwrap(), t, "{name} is not deterministic");
        println!("{name:<26} {:?}", summary(&t));
        std::fs::write(out_dir.join(format!("{name}.hpt")), &t).unwrap();
        sums.push(format!("{}  {name}.hpt", hex(&sha256(t.as_bytes()))));
        t
    };
    // the results of the envelopes and of what they opened, by script line
    let chunks = of("made_up_chunks");
    let sum = summary(&chunks);
    assert_eq!((sum["RECV HoldFull"], sum["RECV undecryptable"]), (2, 4));
    assert_eq!(chunks.lines().filter(|l| l.contains(" B1 MSG ")).count(), 3, "all three that can open");

    let draw = of("pending_draw");
    let pending: Vec<Vec<&str>> = draw.lines().filter(|l| l.contains(" PENDING ")).map(|l| l.split(' ').skip(4).map(|o| o.split(':').next().unwrap()).collect()).collect();
    let gone: Vec<usize> = pending.windows(2).map(|w| w[0].iter().filter(|o| !w[1].contains(*o)).count()).collect();
    println!("objects that went between two records: {gone:?}");
    assert!(gone[..15].iter().sum::<usize>() >= 10, "{gone:?}");
    assert_eq!(pending.iter().map(Vec::len).max(), Some(64));
    assert_eq!(draw.lines().filter(|l| l.contains(" A1 MSG ")).count(), 1, "the setup got through");
    // who owns an object, the places of accounts, and when things end
    for name in ["pending_owner", "pending_accounts", "pending_ends"] {
        of(name);
    }
    sums.sort_by(|a, b| a[64..].cmp(&b[64..]));
    let want = std::fs::read_to_string(dir.join("transcripts.sha256")).unwrap();
    assert_eq!(sums, want.lines().collect::<Vec<_>>());
}

/// The scripts of `m1-scripts/s8`: what the cover changed for the sessions (M1b §6.4 to §6.7). Both
/// sides made the sums on their own, and all 52 of all scripts were equal at once (2026-12-24).
/// `setup_gives_no_session` came later (2026-12-26): its first comparison showed that `setup` took the
/// prekey of the script's start here, whatever `prekey` had set since.
#[test]
fn scripts_of_the_cover() {
    let dir = scripts_dir().join("s8");
    let of = |name: &str| run(&Script::parse(&std::fs::read_to_string(dir.join(format!("{name}.hps"))).unwrap()).unwrap()).unwrap_or_else(|e| panic!("{name}: {e}"));
    let count = |t: &str, what: &str| t.lines().filter(|l| l.contains(what)).count();
    let names = ["before_fragment_0", "copies_drawn", "held_under_invite", "merge_owner", "merge_place", "places_of_requests", "setup_gives_no_session", "types_and_tags", "unchecked_limits"];
    let all: Vec<String> = names.iter().map(|n| of(n)).collect();
    let [before, copies, held, _, _, places, _, types, _] = &all[..] else { unreachable!() };
    // the made-up fragments cost the setup nothing, and its message opens
    assert_eq!(count(before, " B1 MSG "), 1);
    assert_eq!(count(before, " HoldFull"), 2, "the fifth for one index, twice");
    // the copies: nobody answers, so 8 or 9 of them in 3 days, 19 fragments each
    let copied = count(copies, " A1 EMIT ") - 20;
    assert!(copied.is_multiple_of(19) && (8..=9).contains(&(copied / 19)), "{copied}");
    // 64 and 750 from one bringer, 128 and 1 500 in all
    let full: Vec<&str> = held.lines().filter(|l| l.ends_with(" HoldFull")).collect();
    assert_eq!(full.len(), 1 + 2 + 2 + 7, "{full:?}");
    assert_eq!(count(held, " B1 MSG "), 3, "the message that waited, the content, the contact's");
    // the flood of requests touches no setup, and the real request gets through
    assert!(places.lines().filter(|l| l.contains(" RECV ")).filter(|l| l.ends_with(" ok")).count() >= 2);
    assert!(count(types, " Malformed") > 50);
    let want = std::fs::read_to_string(dir.join("transcripts.sha256")).unwrap();
    let sums: Vec<String> = names.iter().zip(&all).map(|(n, t)| format!("{}  {n}.hpt", hex(&sha256(t.as_bytes())))).collect();
    assert_eq!(sums, want.lines().collect::<Vec<_>>());
}

/// The sums of every script, for the comparison with the reference: into the file `HP_SUMS` names,
/// which stays on this machine until both sides have theirs. The transcripts go beside it.
#[test]
#[ignore = "for the comparison with the reference"]
fn sums_of_all_scripts() {
    let out = PathBuf::from(std::env::var("HP_SUMS").unwrap());
    let mut list = Vec::new();
    for d in ["", "s37", "s6", "s8"] {
        let dir = scripts_dir().join(d);
        let mut of: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "hps")).collect();
        of.sort();
        list.extend(of.into_iter().map(|p| (d, p)));
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                while let Some((d, p)) = list.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let script = Script::parse(&std::fs::read_to_string(p).unwrap()).unwrap();
                    let line = match run(&script) {
                        Ok(t) => {
                            std::fs::write(out.with_file_name(format!("{}{}.hpt", d, script.name)), &t).unwrap();
                            hex(&sha256(t.as_bytes()))
                        }
                        Err(e) => format!("FAILED {e}"),
                    };
                    done.lock().unwrap().push(format!("{line}  {}{}.hpt", if d.is_empty() { String::new() } else { format!("{d}/") }, script.name));
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap();
    done.sort_by(|a, b| a.split("  ").nth(1).cmp(&b.split("  ").nth(1)));
    std::fs::write(&out, done.join("\n") + "\n").unwrap();
}
