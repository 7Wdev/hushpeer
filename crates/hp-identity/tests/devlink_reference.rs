//! Rust ≡ Python for the device link (M5a §2, §7.2–§7.3): replays `reference/vectors/m5a-devlink.kat`,
//! written by the independent Python reference from the spec alone. Every value the reference drew
//! is injected, and every message Rust makes must be byte for byte the one in the file: the plain
//! messages, the sealed ones (so both keys, the nonces, the associated data and `th_hs` agree),
//! the aborts and the resumes. The receiving side opens each one too.
//!
//! What the vectors cannot check, because the reference's record bodies are synthetic: the bodies
//! of state and history records. What the driver owns (timeouts, the `Hello` rate, the resume
//! window, N's directory, keeping a resume entry only once `Stored` is accepted) is taken from the
//! scenario, not checked here.

use core::convert::Infallible;
use std::collections::{HashMap, VecDeque};

use hp_crypto::{sha3_256, SecretBytes, XWingSecretKey};
use hp_identity::devlink::*;
use hp_identity::devstate::{pack, pad_bodies};
use hp_identity::IdentityError;
use hp_wire::consts::{DEVLINK_RECORD_HEADER_LEN, DEVLINK_SEALED_PLAIN_MAX, DEVLINK_STATE_PAD_STEP, LINK_CODE_LIFETIME};
use hp_wire::devrecord::StateItem;
use hp_wire::consts::DEVLINK_VERSION;
use hp_wire::devlink::{history_kind, inner_type, msg_type, sealed_ad, sealed_nonce, state_kind, AbortReason, Dir, LinkCode, LinkHint, Record, SealedInner};
use rand_core::{TryCryptoRng, TryRng};
use zeroize::Zeroizing;

/// The reference's start time, in seconds.
const T0: u64 = 1_766_000_000;

// -------------------------------------------------------------------------------- the KAT file

fn unhex(s: &str) -> Vec<u8> {
    assert_eq!(s.len() % 2, 0);
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

/// A message, a sealed body or a plaintext: whole, or its length and SHA3-256.
enum Want {
    Bytes(Vec<u8>),
    Hash(usize, Vec<u8>),
}

impl Want {
    fn check(&self, got: &[u8], what: &str) {
        match self {
            Self::Bytes(b) => assert!(b == got, "{what}: differs from the reference at byte {:?} (lengths {} and {})", b.iter().zip(got).position(|(a, b)| a != b), b.len(), got.len()),
            Self::Hash(len, h) => {
                assert_eq!(*len, got.len(), "{what}: length");
                assert_eq!(&h[..], &sha3_256(got)[..], "{what}: SHA3-256");
            }
        }
    }
}

struct Step {
    from: String,
    link: String,
    ty: u8,
    msg: Want,
}

struct Sealed {
    dir: u8,
    ctr: u64,
    nonce: Vec<u8>,
    ad: Vec<u8>,
    plain: Want,
    body: Want,
}

impl Sealed {
    /// The plaintext. A hashed one is looked up among `known`.
    fn plain<'a>(&'a self, known: &'a Known) -> &'a [u8] {
        match &self.plain {
            Want::Bytes(b) => b,
            Want::Hash(len, h) => {
                let p = known.get(h).expect("a hashed plaintext that is neither elsewhere in the file nor in the history");
                assert_eq!(p.len(), *len);
                p
            }
        }
    }
}

/// Plaintexts by SHA3-256.
type Known = HashMap<Vec<u8>, Vec<u8>>;

/// The scenarios with more than 4 MiB of history give their large plaintexts as hashes. Their
/// state and device offer stand in full in the other scenarios; their histories are made here as
/// the reference makes them.
fn known(all: &[Scenario]) -> Known {
    let whole = all.iter().flat_map(|s| s.sealed.values().flatten()).filter_map(|t| match &t.plain {
        Want::Bytes(b) => Some(b.clone()),
        Want::Hash(..) => None,
    });
    let made = [history(2, 6_000, 400), history(1, 200, 59_800), history_long(2, 40), history_long(1, 6), history_long(1, 60)].into_iter().flatten();
    whole.chain(made).map(|p| (sha3_256(&p).to_vec(), p)).collect()
}

/// The reference's synthetic history, as `HistoryRecords` plaintexts packed greedily: the rows of
/// `convs` conversations, then `messages` messages of `len` bytes in each, round-robin.
fn history(convs: u8, messages: u64, len: usize) -> Vec<Vec<u8>> {
    history_of(convs, messages, |_| len)
}

/// The reference's history with bodies longer than a record: 65 000 B, and 400 B in every third
/// message.
fn history_long(convs: u8, messages: u64) -> Vec<Vec<u8>> {
    history_of(convs, messages, |i| if i % 3 == 2 { 400 } else { 65_000 })
}

/// What a `Message` of the reference's long histories holds of its body; the rest is one
/// `MessageMore`.
const FIRST_PART: usize = 61_000;

fn history_of(convs: u8, messages: u64, len: impl Fn(u64) -> usize) -> Vec<Vec<u8>> {
    let rec = |kind, body: Vec<u8>| Record { kind, body: Zeroizing::new(body) };
    let (conv, sender) = (|c: u8| [0x70 + c; 16], |c: u8| [0xB0 + c; 32]);
    let mut recs: Vec<Record> = (0..convs).map(|c| rec(history_kind::CONVERSATION, [&conv(c)[..], &[1], &sender(c), &[0; 4]].concat())).collect();
    for i in 0..messages {
        for c in 0..convs {
            let len = len(i);
            let mut body = format!("message {i} in conversation {c} ").into_bytes();
            body.resize(len, b'.');
            let sent = T0 * 1_000 - i * 1_000;
            let head = [&conv(c)[..], &(i * 16 + u64::from(c)).to_be_bytes(), &sender(c), &[0x11; 16], &sent.to_be_bytes(), &(sent + 50).to_be_bytes(), &[1, 2, 3, 0], &[0; 16], &i.to_be_bytes(), &(len as u32).to_be_bytes()].concat();
            let more = body.split_off(len.min(FIRST_PART));
            recs.push(rec(history_kind::MESSAGE, [head, body].concat()));
            if !more.is_empty() {
                let at = (FIRST_PART as u32).to_be_bytes();
                recs.push(rec(history_kind::MESSAGE_MORE, [&conv(c)[..], &(i * 16 + u64::from(c)).to_be_bytes(), &at, &more].concat()));
            }
        }
    }
    let mut out = Vec::new();
    let mut cur: Vec<Record> = Vec::new();
    let mut size = 3;
    let mut close = |cur: &mut Vec<Record>| out.push(SealedInner::HistoryRecords(core::mem::take(cur)).encode().unwrap().to_vec());
    for x in recs {
        let n = DEVLINK_RECORD_HEADER_LEN + x.body.len();
        if size + n > DEVLINK_SEALED_PLAIN_MAX {
            close(&mut cur);
            size = 3;
        }
        size += n;
        cur.push(x);
    }
    close(&mut cur);
    out
}

#[derive(Default)]
struct Scenario {
    name: String,
    draws: HashMap<(String, String), VecDeque<Vec<u8>>>,
    steps: Vec<Step>,
    sealed: HashMap<String, VecDeque<Sealed>>,
    keys: Vec<(String, String, Vec<u8>)>,
    events: Vec<(String, String)>,
}

impl Scenario {
    fn draw(&mut self, party: &str, what: &str) -> Vec<u8> {
        self.draws.get_mut(&(party.into(), what.into())).and_then(VecDeque::pop_front).unwrap_or_else(|| panic!("{}: {party} has no draw \"{what}\" left", self.name))
    }

    fn key(&self, party: &str, what: &str) -> &[u8] {
        &self.keys.iter().find(|(p, k, _)| p == party && k == what).unwrap_or_else(|| panic!("{}: no key {what}", self.name)).2
    }

    fn events(&self, party: &str, start: &str) -> usize {
        self.events.iter().filter(|(p, e)| p == party && e.starts_with(start)).count()
    }
}

fn load() -> Vec<Scenario> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reference/vectors/m5a-devlink.kat");
    let text = std::fs::read_to_string(path).expect("the reference's vectors").replace('\r', "");
    let mut out: Vec<Scenario> = Vec::new();
    for rec in text.split("\n\n") {
        let mut comment = "";
        let mut kv: HashMap<&str, &str> = HashMap::new();
        for l in rec.lines() {
            if let Some(c) = l.strip_prefix("# ") {
                comment = c;
            } else if let Some((k, v)) = l.split_once(" = ") {
                assert!(kv.insert(k, v).is_none());
            }
        }
        let text = |k: &str| kv[k].strip_prefix("text:").unwrap().to_string();
        let int = |k: &str| kv[k].strip_prefix("int:").unwrap().parse::<u64>().unwrap();
        let want = |whole: &str, len: &str, hash: &str| match kv.get(whole) {
            Some(b) => Want::Bytes(unhex(b)),
            None => Want::Hash(int(len) as usize, unhex(kv[hash])),
        };
        // the record vectors at the end of the file are read by `the_references_record_vectors_parse`
        if kv.contains_key("part") {
            break;
        }
        if kv.contains_key("scenario") {
            out.push(Scenario { name: text("scenario"), ..Default::default() });
            continue;
        }
        let Some(s) = out.last_mut() else { continue };
        if kv.contains_key("step") {
            s.steps.push(Step { from: text("frm"), link: text("link"), ty: int("msg_type") as u8, msg: want("message", "message_len", "message_sha3") });
        } else if kv.contains_key("input") {
            let p = text("party");
            let what = comment.strip_prefix(&format!("{p} draws ")).unwrap().to_string();
            s.draws.entry((p, what)).or_default().push_back(unhex(kv["input"]));
        } else if kv.contains_key("ctr") {
            let t = Sealed { dir: int("dir") as u8, ctr: int("ctr"), nonce: unhex(kv["nonce"]), ad: unhex(kv["ad"]), plain: want("plaintext", "plaintext_len", "plaintext_sha3"), body: want("body", "body_len", "body_sha3") };
            s.sealed.entry(text("party")).or_default().push_back(t);
        } else if kv.contains_key("value") {
            s.keys.push((text("party"), text("key"), unhex(kv["value"])));
        } else if kv.contains_key("event") {
            s.events.push((text("party"), text("event")));
        } else {
            assert!(kv.is_empty(), "unknown record: {comment}");
        }
    }
    out
}

/// Hands out the reference's draws, one per call, each of exactly the length asked for.
struct Script(VecDeque<Vec<u8>>);

impl Script {
    fn new(v: impl IntoIterator<Item = Vec<u8>>) -> Self {
        Self(v.into_iter().collect())
    }
}

impl TryRng for Script {
    type Error = Infallible;
    fn try_next_u32(&mut self) -> Result<u32, Infallible> {
        panic!("the device link draws bytes only")
    }
    fn try_next_u64(&mut self) -> Result<u64, Infallible> {
        panic!("the device link draws bytes only")
    }
    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Infallible> {
        let v = self.0.pop_front().expect("a draw the reference did not make");
        assert_eq!(v.len(), dst.len(), "a draw of another length");
        dst.copy_from_slice(&v);
        Ok(())
    }
}

impl TryCryptoRng for Script {}

// --------------------------------------------------------------------------------- the replay

const SK_E: &str = "sk_E seed (X-Wing secret key)";
const SK_N: &str = "sk_N seed (X-Wing secret key)";
const E_CT1: &str = "eseed for ct_1 = XWing.Encaps(pk_N)";
const E_CT2: &str = "eseed for ct_2 = XWing.Encaps(pk_E)";

fn unit(m: &Outgoing) -> Vec<u8> {
    let mut v = vec![m.0];
    v.extend_from_slice(&m.1);
    v
}

fn reason<T>(r: Result<T, IdentityError>) -> AbortReason {
    match r {
        Err(IdentityError::LinkAborted(a)) => a,
        Err(e) => panic!("not an abort: {e:?}"),
        Ok(_) => panic!("not refused"),
    }
}

fn code_of(sc: &mut Scenario) -> (CodeHolder, LinkCode) {
    let mut loopback = [0u8; 16];
    loopback[15] = 1;
    let hints = vec![LinkHint::V4 { addr: [127, 0, 0, 1], port: 47_001 }, LinkHint::V6 { addr: loopback, port: 47_001 }];
    let (h, code) = CodeHolder::new(&mut Script::new([sc.draw("E", SK_E)]), hints, T0).unwrap();
    assert_eq!(&code.commit[..], sc.key("E", "commit"), "{}: commit", sc.name);
    assert_eq!(sc.name == "bad_commit", sc.key("E", "commit") != sc.key("N", "commit (from the code)"), "{}: N's code", sc.name);
    assert_eq!(u64::from(code.expires_min), T0 / 60 + LINK_CODE_LIFETIME.as_secs() / 60, "{}: expires_min", sc.name);
    (h, LinkCode::from_text(&code.to_text().unwrap()).unwrap())
}

/// Both ends of the session that is up, and what E keeps for a resume.
#[derive(Default)]
struct Live {
    e: Option<Session>,
    n: Option<Session>,
    keepers: Vec<ResumeKeeper>,
}

/// Replays one scenario; returns how many messages Rust made itself and compared.
fn replay(mut sc: Scenario, known: &Known) -> usize {
    let name = sc.name.clone();
    let now = if name == "timeout_offer" { T0 + LINK_CODE_LIFETIME.as_secs() } else { T0 };
    let (mut holder, code) = code_of(&mut sc);
    let mut joiners: HashMap<String, Joiner> = HashMap::new();
    let mut e_hs: Option<Box<EHandshake>> = None;
    let mut live = Live::default();
    let mut start: Option<ResumeStart> = None;
    // What Rust wants to send next, by sender.
    let mut due: HashMap<String, VecDeque<Outgoing>> = HashMap::new();
    let mut junk = 0;
    let mut made = 0;
    for (i, st) in core::mem::take(&mut sc.steps).into_iter().enumerate() {
        let what = format!("{name} step {i} (type {}, from {})", st.ty, st.from);
        let body = |w: &Want| match w {
            Want::Bytes(b) => b[1..].to_vec(),
            Want::Hash(..) => panic!("{what}: only sealed messages are hashed"),
        };
        // What the sender makes.
        match st.ty {
            msg_type::HELLO if name == "bad_proofs" && st.from == "X" => {}
            msg_type::HELLO => {
                let mut rng = Script::new([sc.draw(&st.from, SK_N), sc.draw(&st.from, "nonce_N")]);
                let (j, hello) = Joiner::start(&code, &mut rng).unwrap();
                assert!(joiners.insert(st.link.clone(), j).is_none());
                due.entry(st.from.clone()).or_default().push_back(hello);
            }
            msg_type::RESUME_HELLO if st.from == "N" => {
                let (s, hello) = live.n.as_ref().unwrap().resume(&mut Script::new([sc.draw("N", "nonce_N' (resume)")])).unwrap();
                start = Some(s);
                due.entry("N".into()).or_default().push_back(hello);
            }
            msg_type::ABORT if due.get(&st.from).is_none_or(VecDeque::is_empty) => panic!("{what}: Rust did not abort"),
            msg_type::SEALED => {
                let t = sc.sealed.get_mut(&st.from).and_then(VecDeque::pop_front).unwrap();
                let plain = t.plain(known);
                let inner = SealedInner::decode(plain).unwrap_or_else(|e| panic!("{what}: plaintext does not parse: {e:?}"));
                if st.from == "E" && !live.e.as_ref().unwrap().confirmed() {
                    digits(&sc, live.e.as_mut().unwrap(), inner.inner_type() == inner_type::ABORT);
                }
                if let SealedInner::AccountHello(hello) = &inner {
                    // §2.7: E's node after a restart, from its device key and `resume_secret`
                    let dik = XWingSecretKey::from_seed(SecretBytes::from_slice(sc.key("E", "dik_seed_E (fixed input)")).unwrap());
                    let seed = live.e.as_ref().unwrap().resumable().node_seed(&dik);
                    assert!(seed.expose_secret()[..] == *sc.key("E", "resume-node seed"), "{what}: the seed of E's node");
                    assert_eq!(hello.node_again[..], *sc.key("E", "node_again"), "{what}: node_again");
                }
                let (me, peer, dir) = if st.from == "E" { (&mut live.e, &mut live.n, Dir::EToN) } else { (&mut live.n, &mut live.e, Dir::NToE) };
                let m = me.as_mut().unwrap().seal(&inner).unwrap_or_else(|e| panic!("{what}: not sealed: {e:?}"));
                assert_eq!(t.dir, dir as u8, "{what}: direction");
                assert_eq!(t.nonce, sealed_nonce(dir, t.ctr), "{what}: nonce");
                assert_eq!(t.ad[..], sealed_ad(dir, t.ctr, t.ad[10..].try_into().unwrap())[..], "{what}: associated data");
                t.body.check(&m.1, &format!("{what}, sealed body"));
                st.msg.check(&unit(&m), &what);
                made += 1;
                let stored = inner.inner_type() == inner_type::STORED;
                if stored && name.starts_with("stored_lost") {
                    continue; // the link drops under it
                }
                let got = peer.as_mut().unwrap().open(m.0, &m.1).unwrap_or_else(|e| panic!("{what}: not opened: {e:?}"));
                assert!(got.encode().unwrap()[..] == *plain, "{what}: opened to something else");
                if stored && sc.events("E", "commit point") == 1 {
                    // E keeps a resume entry from here on, with or without history.
                    live.keepers.push(live.e.as_ref().unwrap().resume_keeper());
                }
                continue;
            }
            _ => {}
        }
        // Compare it, then give the reference's message to the receiver.
        let b = body(&st.msg);
        if st.from != "X" || joiners.contains_key(&st.link) {
            let m = due.get_mut(&st.from).and_then(VecDeque::pop_front).unwrap_or_else(|| panic!("{what}: Rust sends nothing here"));
            if name == "bad_mac" && st.ty == msg_type::ACCEPT {
                // The reference's N spoils the first byte of its own mac_N.
                let at = b.len() - 32;
                assert_eq!(b[at] ^ 1, m.1[at], "{what}");
                assert!(b[..at] == m.1[..at] && b[at + 1..] == m.1[at + 1..], "{what}");
            } else {
                st.msg.check(&unit(&m), &what);
            }
            made += 1;
        }
        let e_due = |due: &mut HashMap<String, VecDeque<Outgoing>>, m| due.entry("E".into()).or_default().push_back(m);
        match st.ty {
            msg_type::HELLO => {
                if name == "bad_proofs" && st.from == "X" {
                    junk += 1;
                    if junk == 5 {
                        continue; // over LINK_HELLO_RATE: the driver drops it unchecked
                    }
                }
                let binds = e_hs.is_none() && live.e.is_none() && name != "timeout_offer" && !(name == "bad_proofs" && st.from == "X");
                let mut rng = if binds { Script::new([sc.draw("E", E_CT1), sc.draw("E", "nonce_E")]) } else { Script::new([]) };
                match holder.on_hello(&b, now, &mut rng).unwrap() {
                    HelloOutcome::Bound(hs, offer) => {
                        assert!(binds, "{what}: bound");
                        e_hs = Some(hs);
                        e_due(&mut due, offer);
                    }
                    HelloOutcome::Ignored { attacked } => {
                        assert!(!binds, "{what}: ignored");
                        assert_eq!(attacked, junk == 9, "{what}: CodeAttacked after the 8th checked wrong proof");
                    }
                    HelloOutcome::SeenTwice => {
                        assert_eq!(name, "code_seen_twice");
                        e_hs = None;
                        e_due(&mut due, plain_abort(AbortReason::CodeSeenTwice).unwrap());
                        e_due(&mut due, plain_abort(AbortReason::CodeSeenTwice).unwrap());
                    }
                }
            }
            msg_type::OFFER if st.link.starts_with('x') => {}
            msg_type::OFFER => {
                let a = joiners.get_mut(&st.link).unwrap().on_offer(st.ty, &b, &mut Script::new([sc.draw("N", E_CT2)])).unwrap();
                due.entry("N".into()).or_default().push_back(a);
            }
            msg_type::ACCEPT => match e_hs.take().unwrap().on_accept(st.ty, &b) {
                Ok((s, confirm)) => {
                    assert_ne!(name, "bad_mac");
                    live.e = Some(s);
                    e_due(&mut due, confirm);
                }
                Err(IdentityError::LinkAborted(r)) => e_due(&mut due, plain_abort(r).unwrap()),
                Err(e) => panic!("{what}: {e:?}"),
            },
            msg_type::CONFIRM => {
                let s = joiners.remove(&st.link).unwrap().on_confirm(st.ty, &b).unwrap();
                let d = format!("{:06}", s.digits().unwrap());
                assert_eq!(d.as_bytes(), sc.key("E", "sas (6 digits, ASCII)"), "{what}: digits");
                assert_eq!(sc.events("N", &format!("N shows digits: {d}")), 1, "{what}: digits");
                live.n = Some(s);
            }
            msg_type::RESUME_HELLO => {
                let answers = st.from == "N" && !live.keepers.is_empty();
                let mut rng = if answers { Script::new([sc.draw("E", "nonce_E' (resume)")]) } else { Script::new([]) };
                match on_resume_hello(&mut live.keepers, &b, &mut rng).unwrap() {
                    Some((_, s, offer)) => {
                        assert!(answers, "{what}: a replay was answered");
                        live.e = Some(s);
                        e_due(&mut due, offer);
                    }
                    None => assert!(!answers, "{what}: no answer"),
                }
            }
            msg_type::RESUME_OFFER => {
                let s = start.take().unwrap().on_offer(st.ty, &b).unwrap();
                assert_eq!(s.digits(), None, "{what}: a resumed N shows no digits");
                live.n = Some(s);
            }
            _ => {}
        }
    }
    assert!(due.values().all(VecDeque::is_empty), "{name}: Rust wants to send more");
    assert!(sc.sealed.values().all(VecDeque::is_empty), "{name}: sealed messages left");
    let left: Vec<_> = sc.draws.iter().filter(|(_, v)| !v.is_empty()).map(|(k, _)| k).collect();
    assert!(left.is_empty(), "{name}: draws Rust did not make: {left:?}");
    made
}

/// E's user types: the wrong entries of the scenario, then the right digits unless it aborts.
fn digits(sc: &Scenario, e: &mut Session, aborts: bool) {
    let right: u32 = std::str::from_utf8(sc.key("E", "sas (6 digits, ASCII)")).unwrap().parse().unwrap();
    let wrong = sc.events("E", "wrong digits");
    for i in 1..=wrong {
        let want = if i == 3 { Digits::Aborted } else { Digits::Wrong { left: 3 - i as u32 } };
        assert_eq!(e.check_digits((right + 1) % 1_000_000).unwrap(), want, "{}", sc.name);
    }
    if !aborts {
        assert_eq!(e.check_digits(right).unwrap(), Digits::Confirmed, "{}", sc.name);
    }
}

#[test]
fn every_message_is_the_references() {
    let mut seen = Vec::new();
    let mut made = 0;
    let all = load();
    let known = known(&all);
    for sc in all {
        // An impostor with its own pk_E: its own test below.
        if sc.name == "bad_commit" {
            continue;
        }
        seen.push(sc.name.clone());
        let n = replay(sc, &known);
        println!("{}: {n} messages", seen.last().unwrap());
        made += n;
    }
    assert_eq!(seen.len(), 27, "{seen:?}");
    assert!(made > 600, "only {made} messages compared");
}

/// The impostor knows the code but not `sk_E`, so it offers its own `pk_E`.
#[test]
fn an_offer_with_another_key_is_bad_commit() {
    let mut sc = load().into_iter().find(|s| s.name == "bad_commit").unwrap();
    let (_, own) = code_of(&mut sc);
    let commit = sc.key("N", "commit (from the code)").try_into().unwrap();
    let code = LinkCode { commit, expires_min: own.expires_min, hints: own.hints.clone() };
    let (mut n, hello) = Joiner::start(&code, &mut Script::new([sc.draw("N", SK_N), sc.draw("N", "nonce_N")])).unwrap();
    sc.steps[0].msg.check(&unit(&hello), "bad_commit: Hello");
    let Want::Bytes(offer) = &sc.steps[1].msg else { unreachable!() };
    let r = reason(n.on_offer(offer[0], &offer[1..], &mut Script::new([])));
    assert_eq!(r, AbortReason::BadCommit);
    sc.steps[2].msg.check(&unit(&plain_abort(r).unwrap()), "bad_commit: abort");
    assert_eq!(sc.steps.len(), 3);
}

/// §7.3: records are packed greedily, and padding brings the records' total to a multiple of
/// 64 KiB. Where the padding is cut may differ: the receiver takes any cut.
#[test]
fn the_state_stream_is_packed_and_padded_alike() {
    let mut checked = 0;
    let all = load();
    let known = known(&all);
    for sc in &all {
        let Some(sealed) = sc.sealed.get("E") else { continue };
        let plains: Vec<&[u8]> = sealed.iter().map(|t| t.plain(&known)).filter(|p| p[0] == inner_type::STATE_RECORDS).collect();
        if plains.is_empty() {
            continue;
        }
        let recs = || -> Vec<_> {
            plains.iter().flat_map(|p| match SealedInner::decode(p).unwrap() {
                SealedInner::StateRecords(r) => r,
                _ => unreachable!(),
            }).collect()
        };
        // `cut_after_linked_by` splits E's first message right after `LinkedBy` on purpose (the
        // link is lost there), so only its padding is compared, not its packing
        if sc.name != "cut_after_linked_by" {
            let packed = pack(recs()).unwrap();
            assert_eq!(packed.len(), plains.len(), "{}", sc.name);
            for (a, b) in packed.iter().zip(&plains) {
                assert!(a.encode().unwrap()[..] == **b, "{}: packed differently", sc.name);
            }
        }
        let len = |pad: bool| recs().iter().filter(|r| (r.kind == state_kind::PADDING) == pad).map(|r| DEVLINK_RECORD_HEADER_LEN + r.body.len()).sum::<usize>();
        assert_eq!((len(true) + len(false)) % DEVLINK_STATE_PAD_STEP, 0, "{}", sc.name);
        let ours: usize = pad_bodies(len(false)).iter().map(|b| DEVLINK_RECORD_HEADER_LEN + b).sum();
        assert_eq!(ours, len(true), "{}: padding", sc.name);
        checked += 1;
    }
    assert!(checked >= 3, "{checked}");
}

/// The reference's record vectors (§7.3 rows 18 and 22): each framed record is `kind ‖
/// DEVLINK_VERSION ‖ len ‖ body`, Rust parses its body as a `StateItem` of that kind, and encodes
/// it back to the same bytes. A trailing byte is refused.
#[test]
fn the_references_record_vectors_parse() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reference/vectors/m5a-devlink.kat");
    let text = std::fs::read_to_string(path).expect("the reference's vectors").replace('\r', "");
    let part = text.split("\npart = text:records\n").nth(1).expect("the record vectors");
    let mut n = 0;
    for rec in part.split("\n\n") {
        let kv: HashMap<&str, &str> = rec.lines().filter_map(|l| l.split_once(" = ")).collect();
        let Some(r) = kv.get("record") else { continue };
        let name = kv["name"];
        let b = unhex(r);
        let kind: u8 = kv["record_kind"].strip_prefix("int:").unwrap().parse().unwrap();
        let len: usize = kv["body_len"].strip_prefix("int:").unwrap().parse().unwrap();
        assert_eq!((b[0], b[1]), (kind, DEVLINK_VERSION), "{name}: kind and ver");
        assert_eq!(u32::from_be_bytes(b[2..6].try_into().unwrap()) as usize, len, "{name}: len");
        let body = b[DEVLINK_RECORD_HEADER_LEN..].to_vec();
        assert_eq!(body.len(), len, "{name}: body");
        let item = StateItem::from_record(&Record { kind, body: Zeroizing::new(body.clone()) }).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!(item.to_record().unwrap().body.to_vec(), body, "{name}: round trip");
        let mut t = body.clone();
        t.push(0);
        assert!(StateItem::from_record(&Record { kind, body: Zeroizing::new(t) }).is_err(), "{name}: trailing byte");
        n += 1;
    }
    assert!(n >= 8, "{n} record vectors");
}
