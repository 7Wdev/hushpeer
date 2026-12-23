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
