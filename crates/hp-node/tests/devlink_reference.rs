//! L7 through the drivers (M5a §2.1–§2.4, step 6c): the reference's `m5a-devlink.kat`, replayed
//! through `hp_node::devlink`'s `ELink` and `NLink` with every value the reference drew injected.
//! For each scenario that starts with a normal handshake, the drivers' `Hello`, `Offer`, `Accept`
//! and `Confirm`, as they leave in control frames and are reassembled, are byte for byte the
//! reference's, and N shows the reference's digits.
//!
//! The sealed phase is checked against the reference at the layer below
//! (`hp-identity/tests/devlink_reference.rs`): its plaintexts carry the reference's synthetic
//! state and history, while the drivers seal what a real store holds.

use core::convert::Infallible;
use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;

use hp_crypto::sha3_256;
use hp_crypto::test_rng::TestRng;
use hp_identity::Account;
use hp_node::devlink::{DlEvent, DlOut, ELink, NLink};
use hp_platform::{InMemoryVault, NoAuth};
use hp_wire::devlink::{msg_type, DevlinkPart, DevlinkReassembly};
use rand_core::{TryCryptoRng, TryRng};

/// The reference's start time, in seconds.
const T0: u64 = 1_766_000_000;

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

struct Step {
    from: String,
    link: String,
    ty: u8,
    /// `msg_type ‖ body`, or its length and SHA3-256.
    msg: Result<Vec<u8>, (usize, Vec<u8>)>,
}

#[derive(Default)]
struct Scenario {
    name: String,
    draws: HashMap<(String, String), VecDeque<Vec<u8>>>,
    steps: Vec<Step>,
    keys: Vec<(String, String, Vec<u8>)>,
}

impl Scenario {
    fn draw(&mut self, party: &str, what: &str) -> Vec<u8> {
        self.draws.get_mut(&(party.into(), what.into())).and_then(VecDeque::pop_front).unwrap_or_else(|| panic!("{}: {party} has no draw \"{what}\"", self.name))
    }

    fn key(&self, party: &str, what: &str) -> &[u8] {
        &self.keys.iter().find(|(p, k, _)| p == party && k == what).unwrap_or_else(|| panic!("{}: no key {what}", self.name)).2
    }
}

/// The same reading of the file as `hp-identity`'s test, for the records this one needs.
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
                kv.insert(k, v);
            }
        }
        let text = |k: &str| kv[k].strip_prefix("text:").unwrap().to_string();
        let int = |k: &str| kv[k].strip_prefix("int:").unwrap().parse::<u64>().unwrap();
        if kv.contains_key("scenario") {
            out.push(Scenario { name: text("scenario"), ..Default::default() });
            continue;
        }
        let Some(s) = out.last_mut() else { continue };
        if kv.contains_key("step") {
            let msg = match kv.get("message") {
                Some(b) => Ok(unhex(b)),
                None => Err((int("message_len") as usize, unhex(kv["message_sha3"]))),
            };
            s.steps.push(Step { from: text("frm"), link: text("link"), ty: int("msg_type") as u8, msg });
        } else if kv.contains_key("input") {
            let p = text("party");
            let what = comment.strip_prefix(&format!("{p} draws ")).unwrap().to_string();
            s.draws.entry((p, what)).or_default().push_back(unhex(kv["input"]));
        } else if kv.contains_key("value") {
            s.keys.push((text("party"), text("key"), unhex(kv["value"])));
        }
    }
    out
}

/// Hands out the reference's draws, one per call, each of exactly the length asked for.
struct Script(VecDeque<Vec<u8>>);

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

/// The frames one driver call sent, reassembled into messages (`msg_type ‖ body`); also the
/// frame bodies, for the other driver.
fn messages(r: &mut DevlinkReassembly, outs: &[DlOut]) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let mut msgs = Vec::new();
    let mut frames = Vec::new();
    for o in outs {
        if let DlOut::Frame { body, .. } = o {
            frames.push(body.clone());
            if let Some(m) = r.push(DevlinkPart::decode(body).unwrap()).unwrap() {
                let mut v = vec![m.msg_type()];
                v.extend(m.encode().unwrap());
                msgs.push(v);
            }
        }
    }
    (msgs, frames)
}

fn check(want: &Step, got: &[u8], what: &str) {
    match &want.msg {
        Ok(b) => assert!(b == got, "{what}: differs from the reference at byte {:?}", b.iter().zip(got).position(|(a, b)| a != b)),
        Err((len, h)) => {
            assert_eq!(*len, got.len(), "{what}: length");
            assert_eq!(&h[..], &sha3_256(got)[..], "{what}: SHA3-256");
        }
    }
}

/// A scenario whose first four steps are the normal handshake on one link, between E and N.
fn plain_start(sc: &Scenario) -> bool {
    let want = [(msg_type::HELLO, "N"), (msg_type::OFFER, "E"), (msg_type::ACCEPT, "N"), (msg_type::CONFIRM, "E")];
    sc.steps.len() >= 4 && sc.name != "bad_mac" && sc.name != "bad_commit" && sc.steps[..4].iter().zip(want).all(|(s, (ty, from))| s.ty == ty && s.from == from && s.link == sc.steps[0].link)
}

/// Drives one scenario's handshake through the drivers; returns the messages compared.
fn handshake(mut sc: Scenario, k: usize) -> usize {
    let name = sc.name.clone();
    let now = T0 * 1_000;
    // E: an account of its own (the handshake carries nothing of it)
    let mut r = TestRng::seeded(70 + k as u64);
    let dir = std::env::temp_dir().join(format!("hp-node-l7-{k}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut vault = InMemoryVault::new(&mut r);
    let (mut store, account) = Account::create(&dir, &mut vault, &mut NoAuth, &mut r, now, "Alice").unwrap();
    // the code with the reference's hints: IPv4 then IPv6 loopback, port 47 001
    let listen: Vec<SocketAddr> = vec!["127.0.0.1:47001".parse().unwrap(), "[::1]:47001".parse().unwrap()];
    let mut e = ELink::new();
    let out = e.start(&listen, now, &mut Script(VecDeque::from([sc.draw("E", "sk_E seed (X-Wing secret key)")]))).unwrap();
    let Some(DlOut::Event(DlEvent::Code(text))) = out.into_iter().next() else { panic!("{name}: a code") };
    let code = hp_wire::devlink::LinkCode::from_text(&text).unwrap();
    assert_eq!(&code.commit[..], sc.key("E", "commit"), "{name}: commit");
    let ndir = std::env::temp_dir().join(format!("hp-node-l7n-{k}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&ndir);
    let (mut n, _) = NLink::start(&ndir, &text, now);
    let (el, nl) = (1u64, 2u64);
    // one reassembly per direction, as each link's msg_seq runs on
    let (mut from_n, mut from_e) = (DevlinkReassembly::default(), DevlinkReassembly::default());
    let steps = core::mem::take(&mut sc.steps);
    // Hello
    let out = n.on_link_up(nl, &[0xE; 32], true, true, now, &mut Script(VecDeque::from([sc.draw("N", "sk_N seed (X-Wing secret key)"), sc.draw("N", "nonce_N")])));
    let (m, frames) = messages(&mut from_n, &out);
    check(&steps[0], &m[0], &format!("{name}: Hello"));
    // Offer
    let mut outs = Vec::new();
    let mut rng = Script(VecDeque::from([sc.draw("E", "eseed for ct_1 = XWing.Encaps(pk_N)"), sc.draw("E", "nonce_E")]));
    for f in &frames {
        outs.extend(e.on_frame(el, f, &mut store, &account, now, &mut rng));
    }
    let (m, frames) = messages(&mut from_e, &outs);
    check(&steps[1], &m[0], &format!("{name}: Offer"));
    // Accept
    let mut nv = InMemoryVault::new(&mut r);
    let mut outs = Vec::new();
    let mut rng = Script(VecDeque::from([sc.draw("N", "eseed for ct_2 = XWing.Encaps(pk_E)")]));
    for f in &frames {
        outs.extend(n.on_frame(nl, f, None, &mut nv, &mut NoAuth, now, &mut rng));
    }
    let (m, frames) = messages(&mut from_n, &outs);
    check(&steps[2], &m[0], &format!("{name}: Accept"));
    // Confirm
    let mut outs = Vec::new();
    for f in &frames {
        outs.extend(e.on_frame(el, f, &mut store, &account, now, &mut Script(VecDeque::new())));
    }
    let (m, frames) = messages(&mut from_e, &outs);
    check(&steps[3], &m[0], &format!("{name}: Confirm"));
    // N's digits
    let mut outs = Vec::new();
    for f in &frames {
        outs.extend(n.on_frame(nl, f, None, &mut nv, &mut NoAuth, now, &mut Script(VecDeque::new())));
    }
    let d = outs.iter().find_map(|o| if let DlOut::Event(DlEvent::Digits(d)) = o { Some(*d) } else { None }).unwrap_or_else(|| panic!("{name}: N shows no digits"));
    assert_eq!(format!("{d:06}").as_bytes(), sc.key("E", "sas (6 digits, ASCII)"), "{name}: digits");
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
    4
}

#[test]
fn the_drivers_handshake_is_the_references() {
    let all = load();
    let total = all.len();
    let mut done = Vec::new();
    let mut made = 0;
    for (k, sc) in all.into_iter().enumerate() {
        if plain_start(&sc) {
            done.push(sc.name.clone());
            made += handshake(sc, k);
        }
    }
    println!("{} of {total} scenarios through the drivers, {made} messages byte-equal: {done:?}", done.len());
    assert!(done.len() >= 10, "most scenarios start with a normal handshake: {done:?}");
}
