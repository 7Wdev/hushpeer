//! M1b §13: runs every script of `docs/spec/m1-scripts/` and checks the transcripts against the
//! stored ones in `tests/transcripts/` (regenerate with `HP_SESSION_REGEN_TRANSCRIPTS=1`). The
//! reference implementation writes its own transcripts from the same scripts; the orchestrator
//! compares them (HLD §16 row M1).

use std::collections::BTreeMap;
use std::path::PathBuf;

use hp_session::testkit::{run, Script};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn scripts() -> Vec<PathBuf> {
    let dir = root().join("../../docs/spec/m1-scripts");
    let mut v: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "hps")).collect();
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
    let regen = std::env::var_os("HP_SESSION_REGEN_TRANSCRIPTS").is_some();
    let list = scripts();
    assert!(list.len() >= 20, "at least 20 scripts");
    for p in list {
        let s = Script::parse(&std::fs::read_to_string(&p).unwrap()).unwrap();
        let t = run(&s).unwrap_or_else(|e| panic!("{}: {e}", s.name));
        let sum = summary(&t);
        println!("{:<26} {:?}", s.name, sum);
        // every script ends with all devices' graphs equal where both hold the same messages;
        // the generator never loses setups except in setup_resend, so no setup failures appear
        for k in sum.keys() {
            assert!(!k.contains("KeyConfirmationFailed") && !k.contains("BadIdentityBlock") && !k.contains("Malformed"), "{}: {k}", s.name);
        }
        let f = out_dir.join(format!("{}.hpt", s.name));
        if regen {
            std::fs::write(&f, &t).unwrap();
        }
        let stored = std::fs::read_to_string(&f).unwrap_or_else(|_| panic!("missing {}; run with HP_SESSION_REGEN_TRANSCRIPTS=1", f.display()));
        assert_eq!(stored.replace("\r\n", "\n"), t, "transcript {} changed", s.name);
        // determinism: a second run is identical
        assert_eq!(run(&s).unwrap(), t);
    }
}
