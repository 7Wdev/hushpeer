//! `docs/spec/m1-scripts/cover-inputs.kat` (M1b §13.3a): 57 cases of the cover, the ack tag, the
//! reply tag and the list in an object's first fragment. The file holds inputs only. Both
//! implementations worked out the results on their own; `cover-results.sha256` is the sum of the
//! list that both had.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use hp_crypto::{ack_commit, ack_tag, reply_tag, sha256, CoverKey, CoverKind, SecretBytes};
use hp_session::device::fragment;
use hp_session::testkit::{hex, unhex, Drbg};
use hp_session::{Bringer, Device, Event, Under};
use hp_wire::consts::{ENVELOPE_LEN, FRAGMENT_DATA_LEN};
use hp_wire::session::ETYPE_SETUP;

type Case = BTreeMap<String, String>;

fn a<const N: usize>(s: &str) -> [u8; N] {
    unhex(s).unwrap().try_into().unwrap()
}

fn kind(n: &str) -> CoverKind {
    match n {
        "1" => CoverKind::Device,
        "2" => CoverKind::Account,
        "3" => CoverKind::Invite,
        "4" => CoverKind::Reply,
        "5" => CoverKind::Lan,
        _ => panic!("kind {n}"),
    }
}

#[derive(Clone)]
struct Cover {
    kind: CoverKind,
    secret: [u8; 32],
    ctx: [u8; 16],
    epoch: u64,
    tags: [[u8; 8]; 5],
    envelope: [u8; ENVELOPE_LEN],
}

impl Cover {
    fn of(c: &Case) -> Self {
        let t: [u8; 40] = a(&c["tags"]);
        Self { kind: kind(&c["kind"]), secret: a(&c["secret"]), ctx: a(&c["ctx"]), epoch: c["epoch"].parse().unwrap(), tags: core::array::from_fn(|i| a(&hex(&t[8 * i..8 * i + 8]))), envelope: a(&c["envelope"]) }
    }
    fn key(&self) -> CoverKey {
        CoverKey::derive(self.kind, &SecretBytes::from_array(self.secret), &self.ctx, self.epoch)
    }
}

/// `<what> byte <n> xor <hex2>`.
fn xor(change: &str) -> Option<(&str, usize, u8)> {
    let w: Vec<&str> = change.split(' ').collect();
    match w[..] {
        [what, "byte", n, "xor", x] => Some((what, n.parse().unwrap(), a::<1>(x)[0])),
        _ => None,
    }
}

fn uncover(from: &Case, change: &str) -> Option<[u8; ENVELOPE_LEN]> {
    let mut c = Cover::of(from);
    let mut payload = c.key().cover(&c.tags, &c.envelope);
    match (xor(change), change) {
        (Some(("tags", n, x)), _) => c.tags[n / 8][n % 8] ^= x,
        (Some(("payload", n, x)), _) => payload[n] ^= x,
        (Some(("secret", n, x)), _) => c.secret[n] ^= x,
        (_, "nothing") => {}
        (_, "epoch + 1") => c.epoch += 1,
        (_, "epoch - 1") => c.epoch -= 1,
        (_, "ctx zero") => c.ctx = [0; 16],
        (_, s) if s.starts_with("ctx = ") => c.ctx = a(&s[6..]),
        (_, s) if s.starts_with("kind ") => c.kind = kind(&s[5..6]),
        _ => panic!("{change}"),
    }
    c.key().uncover(&c.tags, &payload)
}

/// A device without contacts: what it says of a fragment is what §6.4 says of it.
fn receiver() -> (Device, Drbg) {
    let dik = hp_crypto::XWingSecretKey::from_seed(SecretBytes::from_array([1; 32]));
    let spk = hp_crypto::XwhSecretKey::from_seed(SecretBytes::from_array([2; 32]));
    (Device::new([3; 32], [4; 16], dik, 1, spk), Drbg::new(1, "r"))
}

/// One fragment against its object's first one, in the order of §6.4.
fn check(object: &[u8], tag_kind: CoverKind, change: &str) -> &'static str {
    let frags = fragment(ETYPE_SETUP, object).unwrap();
    let mut words = change.split([' ', ',', '(', ')']).filter(|w| !w.is_empty());
    assert_eq!(words.next(), Some("fragment"));
    let i: usize = words.next().unwrap().parse().unwrap();
    let mut env = frags[i];
    let w: Vec<&str> = words.collect();
    let mut at = 0;
    while at < w.len() {
        match w[at..] {
            ["byte", n, "xor", x, ..] => env[n.parse::<usize>().unwrap()] ^= a::<1>(x)[0],
            ["byte", n, "in", "the", "list", "xor", x, ..] => env[n.parse::<usize>().unwrap()] ^= a::<1>(x)[0],
            ["byte", n, "=", x, ..] => env[n.parse::<usize>().unwrap()] = a::<1>(x)[0],
            ["bytes", "11-12", "=", x, ..] => env[11..13].copy_from_slice(&a::<2>(x)),
            _ => {}
        }
        at += 1;
    }
    let (mut d, mut rng) = receiver();
    // the object is checked already, unless the case is about its first fragment
    if i != 0 {
        d.deliver(1, &frags[0], 1, &mut rng);
    }
    let ev = d.deliver_on(2, &env, 1, &mut rng, Bringer::Unknown, Under { kind: tag_kind, slot0: Some([0; 8]) });
    let Some(Event::Recv { result, .. }) = ev.last() else { panic!("{ev:?}") };
    if *result == "held" { "fits" } else { result }
}

#[test]
fn all_cases_give_the_sum_that_both_sides_had() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/spec/m1-scripts");
    let text = std::fs::read_to_string(dir.join("cover-inputs.kat")).unwrap();
    let mut cases: Vec<Case> = Vec::new();
    for l in text.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        let (k, v) = l.split_once(" = ").unwrap();
        if k == "case" {
            cases.push(Case::new());
        }
        cases.last_mut().unwrap().insert(k.into(), v.strip_prefix("text:").unwrap_or(v).into());
    }
    assert_eq!(cases.len(), 57);
    let from = |c: &Case| cases.iter().find(|x| x["case"] == c["from"]).unwrap();
    let mut out = String::new();
    for c in &cases {
        let mut line = |k: &str, v: &str| writeln!(out, "{} {k}={v}", c["case"]).unwrap();
        match c["op"].as_str() {
            "cover" => {
                let x = Cover::of(c);
                let keys = x.key().to_bytes();
                let payload = x.key().cover(&x.tags, &x.envelope);
                line("k_s", &hex(&keys.expose_secret()[..32]));
                line("k_e", &hex(&keys.expose_secret()[32..]));
                line("s", &hex(&payload[..8]));
                line("payload", &hex(&payload));
            }
            "uncover" => {
                let e = uncover(from(c), &c["change"]);
                line("fits", if e.is_some() { "yes" } else { "no" });
                if let Some(e) = e {
                    line("envelope", &hex(&e));
                }
            }
            "reply_tag" => line("reply_tag", &hex(&reply_tag(&SecretBytes::from_array(a(&c["reply_key"]))))),
            "ack_t" => {
                let t = ack_tag(&a(&c["ack_secret"]), &a(&c["slot0"]));
                line("ack_t", &hex(&t));
                line("ack_commit", &hex(&ack_commit(&t)));
            }
            "fragments" => {
                let t = a::<1>(&c["type"])[0];
                let mut object = unhex(&c["object"]).unwrap();
                let len = object.len();
                let bad = c.get("padding").map(|p| a::<1>(p)[0]);
                if let Some(p) = bad {
                    // what `fragment` never makes: padding of another byte, as part of the object, and
                    // then the shorter length said in its first fragment
                    let n = usize::from(fragment(t, &object).unwrap()[0][10]);
                    object.resize(387 + 378 * (n - 1), p);
                }
                let mut f = fragment(t, &object).unwrap();
                if bad.is_some() {
                    f[0][11..13].copy_from_slice(&(len as u16).to_be_bytes());
                    let m = [&f[0][..1], &f[0][9..]].concat();
                    let id = *hp_crypto::derive_key::<8>(&hp_crypto::labels::SESSION_OBJECT_ID, &m).expose_secret();
                    f.iter_mut().for_each(|e| e[1..9].copy_from_slice(&id));
                }
                line("count", &f.len().to_string());
                line("object_id", &hex(&f[0][1..9]));
                for i in 1..f.len() {
                    line(&format!("h_{i}"), &hex(&f[0][13 + 12 * (i - 1)..13 + 12 * i]));
                }
                for (i, e) in f.iter().enumerate() {
                    line(&format!("fragment_{i}"), &hex(e));
                }
                if bad.is_some() {
                    let (mut d, mut rng) = receiver();
                    let last = f.iter().map(|e| d.deliver(1, e, 1, &mut rng)).last().unwrap();
                    let Some(Event::Recv { result, .. }) = last.last() else { panic!() };
                    line("result", result);
                }
            }
            "check" => line("result", check(&unhex(&from(c)["object"]).unwrap(), kind(&c["tag_kind"]), &c["change"])),
            o => panic!("{o}"),
        }
    }
    assert_eq!(FRAGMENT_DATA_LEN, 390);
    let want = std::fs::read_to_string(dir.join("cover-results.sha256")).unwrap();
    if let Ok(p) = std::env::var("HP_COVER_RESULTS") {
        std::fs::write(p, &out).unwrap();
    }
    assert_eq!(out.lines().count(), 343);
    assert_eq!(hex(&sha256(out.as_bytes())), want.split(' ').next().unwrap(), "the list differs from what both sides had");
}
