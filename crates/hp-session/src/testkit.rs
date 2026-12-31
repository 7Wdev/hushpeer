//! M1b §13: the deterministic generator, the script format and the transcript writer. Test and
//! harness code only (feature `testkit`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use core::convert::Infallible;

use hp_crypto::labels::TEST_DRBG;
use hp_crypto::{derive_key, CoverKind, SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_wire::consts::{ENVELOPE_LEN, FRAGMENTS_MAX, FRAGMENT_DATA_LEN, FRAGMENT_FIRST_LEN, FRAGMENT_HASH_LEN, REQUEST_BODY_LEN};
use hp_wire::session::{ctype, ContentObject, ETYPE_REINTRO, ETYPE_SETUP};
use rand_core::{TryCryptoRng, TryRng};

use crate::device::{fragment, Bringer, Device, Event, Known, Under};

// ------------------------------------------------------------------------------ ChaCha20 DRBG

fn qr(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(16);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(12);
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(8);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(7);
}

/// The ChaCha20 block function of RFC 8439 §2.3.
pub fn chacha20_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    let mut st = [0u32; 16];
    st[0] = 0x6170_7865;
    st[1] = 0x3320_646e;
    st[2] = 0x7962_2d32;
    st[3] = 0x6b20_6574;
    for i in 0..8 {
        st[4 + i] = u32::from_le_bytes([key[4 * i], key[4 * i + 1], key[4 * i + 2], key[4 * i + 3]]);
    }
    st[12] = counter;
    for i in 0..3 {
        st[13 + i] = u32::from_le_bytes([nonce[4 * i], nonce[4 * i + 1], nonce[4 * i + 2], nonce[4 * i + 3]]);
    }
    let mut w = st;
    for _ in 0..10 {
        qr(&mut w, 0, 4, 8, 12);
        qr(&mut w, 1, 5, 9, 13);
        qr(&mut w, 2, 6, 10, 14);
        qr(&mut w, 3, 7, 11, 15);
        qr(&mut w, 0, 5, 10, 15);
        qr(&mut w, 1, 6, 11, 12);
        qr(&mut w, 2, 7, 8, 13);
        qr(&mut w, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for i in 0..16 {
        out[4 * i..4 * i + 4].copy_from_slice(&w[i].wrapping_add(st[i]).to_le_bytes());
    }
    out
}

/// The generator of M1b §13.1: ChaCha20 keystream under `DERIVE(TEST_DRBG, u64(seed) ‖ D, 32)`,
/// zero nonce, counter from 0, consumed byte by byte.
pub struct Drbg {
    key: [u8; 32],
    counter: u32,
    buf: [u8; 64],
    pos: usize,
}

impl Drbg {
    pub fn new(seed: u64, device: &str) -> Self {
        let m = [&seed.to_be_bytes()[..], device.as_bytes()].concat();
        let key = *derive_key::<32>(&TEST_DRBG, &m).expose_secret();
        Self { key, counter: 0, buf: [0u8; 64], pos: 64 }
    }
}

impl TryRng for Drbg {
    type Error = Infallible;
    fn try_next_u32(&mut self) -> Result<u32, Infallible> {
        let mut b = [0u8; 4];
        self.try_fill_bytes(&mut b)?;
        Ok(u32::from_be_bytes(b))
    }
    fn try_next_u64(&mut self) -> Result<u64, Infallible> {
        let mut b = [0u8; 8];
        self.try_fill_bytes(&mut b)?;
        Ok(u64::from_be_bytes(b))
    }
    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Infallible> {
        for d in dst {
            if self.pos == 64 {
                self.buf = chacha20_block(&self.key, self.counter, &[0u8; 12]);
                self.counter = self.counter.wrapping_add(1);
                self.pos = 0;
            }
            *d = self.buf[self.pos];
            self.pos += 1;
        }
        Ok(())
    }
}
impl TryCryptoRng for Drbg {}

// ----------------------------------------------------------------------------- scripts

pub fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        let _ = write!(s, "{x:02x}");
    }
    s
}

pub fn unhex(s: &str) -> Result<Vec<u8>, String> {
    if !s.len().is_multiple_of(2) {
        return Err(format!("odd hex length: {s}"));
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|e| e.to_string())).collect()
}

fn arr<const N: usize>(s: &str) -> Result<[u8; N], String> {
    let v = unhex(s)?;
    v.try_into().map_err(|_| format!("expected {N} bytes: {s}"))
}

/// How an envelope came: `via account <hex32>` or `via link <u64>` (§6.4), nobody known without;
/// then `under device|account|invite|reply|lan` (§6.7), the kind that belongs to its type without.
#[derive(Clone, Copy, Debug, Default)]
pub struct Came {
    pub via: Bringer,
    pub under: Option<CoverKind>,
}

fn came(w: &[&str]) -> Result<Came, String> {
    let (via, w) = match w {
        ["via", "account", a, rest @ ..] => (Bringer::Account(arr(a)?), rest),
        ["via", "link", n, rest @ ..] => (Bringer::Link(n.parse().map_err(|_| format!("link {n}"))?), rest),
        _ => (Bringer::Unknown, w),
    };
    let under = match w {
        [] => None,
        ["under", "device"] => Some(CoverKind::Device),
        ["under", "account"] => Some(CoverKind::Account),
        ["under", "invite"] => Some(CoverKind::Invite),
        ["under", "reply"] => Some(CoverKind::Reply),
        ["under", "lan"] => Some(CoverKind::Lan),
        _ => return Err("via or under".into()),
    };
    Ok(Came { via, under })
}

/// `<k>` for 0 to k - 1, or `<i>-<j>`, both included.
fn which(s: &str) -> Result<(u8, u8), String> {
    let n = |s: &str| s.parse::<u8>().map_err(|_| format!("pieces {s}"));
    match s.split_once('-') {
        Some((i, j)) => Ok((n(i)?, n(j)?.checked_add(1).ok_or("pieces")?)),
        None => Ok((0, n(s)?)),
    }
}

/// `object` and what follows `pieces`: `<which> [type <hex2>] [wrong <hex2>]`, then how they came.
fn pieces(to: &str, object: &str, count: &str, w: &[&str]) -> Result<Op, String> {
    let (first, mut w) = w.split_first().ok_or("pieces")?;
    let (from, to_excl) = which(first)?;
    let count = count.parse::<u8>().ok().filter(|n| (1..=FRAGMENTS_MAX as u8).contains(n)).ok_or("count")?;
    if from >= to_excl || to_excl > count {
        return Err("pieces".into());
    }
    let (mut etype, mut wrong) = (ETYPE_SETUP, 0);
    if let ["type", t, rest @ ..] = w {
        (etype, w) = (arr::<1>(t)?[0], rest);
    }
    if let ["wrong", x, rest @ ..] = w {
        (wrong, w) = (arr::<1>(x)?[0], rest);
    }
    if !(ETYPE_SETUP..=ETYPE_REINTRO).contains(&etype) {
        return Err("type".into());
    }
    Ok(Op::Pieces { to: to.into(), object: arr(object)?, count, from, to_excl, etype, wrong, came: came(w)? })
}

#[derive(Clone, Debug)]
pub struct ScriptDevice {
    pub name: String,
    pub account: [u8; 32],
    pub device_id: [u8; 16],
    pub dik_seed: [u8; 32],
    pub spk_id: u32,
    pub spk_seed: [u8; 32],
}

#[derive(Clone, Debug)]
pub enum Op {
    Setup { from: String, to: String },
    InviteSetup { from: String, to: String, psk: [u8; 32], body: Box<[u8; REQUEST_BODY_LEN]> },
    Send { from: String, to_account: [u8; 32], text: Vec<u8> },
    Deliver { r: u64, to: String, came: Came },
    /// Envelope `r` with byte `at` changed by `xor`, as somebody who saw it go by can make it.
    DeliverChanged { r: u64, to: String, at: usize, xor: u8, came: Came },
    /// Fragments `from` to `to_excl - 1` of a made-up object of `count` fragments: the longest there
    /// is, its first bytes the label `object`, all others zero. The last byte of each is changed by
    /// `wrong` after the list was made.
    Pieces { to: String, object: [u8; 8], count: u8, from: u8, to_excl: u8, etype: u8, wrong: u8, came: Came },
    /// Records the device's pending fragment objects.
    Pending { device: String },
    Drop { r: u64 },
    Tick { device: String },
    /// A newer prekey record of the device, which every device has at once; it keeps the older ones.
    Prekey { device: String, id: u32, seed: [u8; 32] },
    /// The device deletes the secret of that prekey.
    PrekeyDelete { device: String, id: u32 },
    /// The device loses its sessions and their numbers (`Device::forget_sessions`).
    Forget { device: String },
    /// The clock from which the device takes a session's number is this far off from here on.
    Clock { device: String, offset_ms: i64 },
}

#[derive(Clone, Debug)]
pub struct Script {
    pub name: String,
    pub seed: u64,
    pub now: u64,
    /// `rule5 off`: M1b §3.7 rule 5 is not applied (`skip_limit` tests the limit itself).
    pub rule5: bool,
    pub devices: Vec<ScriptDevice>,
    /// `(1-based file line, t_ms, op)`.
    pub ops: Vec<(usize, u64, Op)>,
}

impl Script {
    pub fn parse(text: &str) -> Result<Script, String> {
        let mut name = String::new();
        let mut seed = None;
        let mut now = 0;
        let mut rule5 = true;
        let mut devices = Vec::new();
        let mut ops = Vec::new();
        let mut header = false;
        let mut last_t = 0u64;
        for (i, raw) in text.lines().enumerate() {
            let line_no = i + 1;
            let l = raw.split('#').next().unwrap_or("").trim();
            if l.is_empty() {
                continue;
            }
            let w: Vec<&str> = l.split_whitespace().collect();
            let err = |m: &str| format!("line {line_no}: {m}: {raw}");
            if !header {
                if w != ["hushpeer-m1-script", "1"] {
                    return Err(err("missing header"));
                }
                header = true;
                continue;
            }
            match w[0] {
                "name" => name = w.get(1).ok_or_else(|| err("name"))?.to_string(),
                "seed" => seed = Some(w.get(1).ok_or_else(|| err("seed"))?.parse::<u64>().map_err(|_| err("seed"))?),
                "now" => {
                    now = w.get(1).ok_or_else(|| err("now"))?.parse::<u64>().map_err(|_| err("now"))?;
                    last_t = now;
                }
                "rule5" if w == ["rule5", "off"] && last_t != 0 && devices.is_empty() && ops.is_empty() => rule5 = false,
                "device" => {
                    if w.len() != 12 || w[2] != "account" || w[4] != "device_id" || w[6] != "dik_seed" || w[8] != "spk_id" || w[10] != "spk_seed" {
                        return Err(err("device line"));
                    }
                    devices.push(ScriptDevice {
                        name: w[1].to_string(),
                        account: arr(w[3]).map_err(|e| err(&e))?,
                        device_id: arr(w[5]).map_err(|e| err(&e))?,
                        dik_seed: arr(w[7]).map_err(|e| err(&e))?,
                        spk_id: w[9].parse().map_err(|_| err("spk_id"))?,
                        spk_seed: arr(w[11]).map_err(|e| err(&e))?,
                    });
                }
                t => {
                    let t: u64 = t.parse().map_err(|_| err("time"))?;
                    if t < last_t {
                        return Err(err("t_ms decreases (C8)"));
                    }
                    last_t = t;
                    let op = match (w.get(1).copied(), w.len()) {
                        (Some("setup"), 4) => Op::Setup { from: w[2].into(), to: w[3].into() },
                        (Some("invite_setup"), 8) if w[4] == "psk" && w[6] == "body" => Op::InviteSetup {
                            from: w[2].into(),
                            to: w[3].into(),
                            psk: arr(w[5]).map_err(|e| err(&e))?,
                            body: Box::new(arr(w[7]).map_err(|e| err(&e))?),
                        },
                        (Some("send"), 6) if w[4] == "text" => Op::Send { from: w[2].into(), to_account: arr(w[3]).map_err(|e| err(&e))?, text: unhex(w[5]).map_err(|e| err(&e))? },
                        (Some("deliver"), 4..) => Op::Deliver { r: w[2].parse().map_err(|_| err("ref"))?, to: w[3].into(), came: came(&w[4..]).map_err(|e| err(&e))? },
                        (Some("deliver_changed"), 8..) if w[4] == "byte" && w[6] == "xor" => Op::DeliverChanged {
                            r: w[2].parse().map_err(|_| err("ref"))?,
                            to: w[3].into(),
                            at: w[5].parse().ok().filter(|n| *n < ENVELOPE_LEN).ok_or_else(|| err("byte"))?,
                            xor: arr::<1>(w[7]).map_err(|e| err(&e))?[0],
                            came: came(&w[8..]).map_err(|e| err(&e))?,
                        },
                        (Some("pieces"), 9..) if w[3] == "object" && w[5] == "count" && w[7] == "pieces" => pieces(w[2], w[4], w[6], &w[8..]).map_err(|e| err(&e))?,
                        (Some("pending"), 3) => Op::Pending { device: w[2].into() },
                        (Some("drop"), 3) => Op::Drop { r: w[2].parse().map_err(|_| err("ref"))? },
                        (Some("tick"), 3) => Op::Tick { device: w[2].into() },
                        (Some("prekey"), 7) if w[3] == "spk_id" && w[5] == "spk_seed" => Op::Prekey { device: w[2].into(), id: w[4].parse().map_err(|_| err("spk_id"))?, seed: arr(w[6]).map_err(|e| err(&e))? },
                        (Some("prekey_delete"), 5) if w[3] == "spk_id" => Op::PrekeyDelete { device: w[2].into(), id: w[4].parse().map_err(|_| err("spk_id"))? },
                        (Some("forget"), 3) => Op::Forget { device: w[2].into() },
                        (Some("clock"), 5) if w[3] == "offset_ms" => Op::Clock { device: w[2].into(), offset_ms: w[4].parse().map_err(|_| err("offset_ms"))? },
                        _ => return Err(err("unknown directive")),
                    };
                    ops.push((line_no, t, op));
                }
            }
        }
        Ok(Script { name, seed: seed.ok_or("missing seed")?, now, rule5, devices, ops })
    }
}

/// Whether script device `d` has a row for such a tag (§13.2, Q-CB-2).
fn listens(inviters: &BTreeSet<String>, askers: &BTreeSet<String>, d: &str, kind: CoverKind) -> bool {
    match kind {
        CoverKind::Device | CoverKind::Account => true,
        CoverKind::Invite => inviters.contains(d),
        CoverKind::Reply => askers.contains(d),
        CoverKind::Lan => !inviters.contains(d),
        // no script has a group
        CoverKind::Group | CoverKind::Door => false,
    }
}

/// Runs a script (M1b §13.4) and returns the transcript (§13.3, §13.5).
pub fn run(script: &Script) -> Result<String, String> {
    Ok(run_devices(script)?.0)
}

/// A script's device: its name, its state and its generator.
pub type Run = (String, Device, Drbg);

/// As [`run`], with the devices as the script leaves them.
pub fn run_devices(script: &Script) -> Result<(String, Vec<Run>), String> {
    let mut out = format!("hushpeer-m1-transcript 1\nscript {} seed {}\n", script.name, script.seed);
    let mut devs: Vec<(String, Device, Drbg)> = Vec::new();
    for d in &script.devices {
        let dik = XWingSecretKey::from_seed(SecretBytes::from_array(d.dik_seed));
        // the signed prekey is an XWH key from `spk_seed` (M4c), as in the Python reference
        let spk = XwhSecretKey::from_seed(SecretBytes::from_array(d.spk_seed));
        devs.push((d.name.clone(), Device::new(d.account, d.device_id, dik, d.spk_id, spk), Drbg::new(script.seed, &d.name)));
    }
    let mut known: Vec<(String, Known)> = devs
        .iter()
        .map(|(n, d, _)| {
            let (spk_id, spk_pub) = d.spk_public();
            (n.clone(), Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub })
        })
        .collect();
    for (n, d, _) in devs.iter_mut() {
        d.no_renewal = !script.rule5;
        d.known = known.iter().filter(|(m, _)| m != n).map(|(_, k)| k.clone()).collect();
    }
    let names: Vec<(String, [u8; 16])> = known.iter().map(|(n, k)| (n.clone(), k.device_id)).collect();
    let name_of = |id: &[u8; 16]| names.iter().find(|(_, d)| d == id).map(|(n, _)| n.clone()).unwrap_or_else(|| hex(id));
    let idx = |devs: &Vec<(String, Device, Drbg)>, n: &str| devs.iter().position(|(m, _, _)| m == n).ok_or_else(|| format!("unknown device {n}"));
    let mut envs: Vec<[u8; ENVELOPE_LEN]> = Vec::new();
    // the devices that were the `D_to`, and those that were the `D_from` of an invite_setup: what tags
    // of links they listen on (§13.2, Q-CB-2)
    let (mut inviters, mut askers) = (BTreeSet::<String>::new(), BTreeSet::<String>::new());
    let mut prekeys: Vec<BTreeMap<u32, [u8; 32]>> = script.devices.iter().map(|d| BTreeMap::from([(d.spk_id, d.spk_seed)])).collect();
    for (line, t, op) in &script.ops {
        let write = |out: &mut String, name: &str, evs: Vec<Event>, envs: &mut Vec<[u8; ENVELOPE_LEN]>| {
            for e in evs {
                match e {
                    Event::Key(k, v) => {
                        let _ = writeln!(out, "{line} {name} KEY {k} {}", hex(&v));
                    }
                    Event::Emit { envelope, .. } => {
                        let _ = writeln!(out, "{line} {name} EMIT {} {}", envs.len(), hex(&envelope));
                        envs.push(envelope);
                    }
                    Event::Recv { tag, result } => {
                        let _ = writeln!(out, "{line} {name} RECV {tag} {result}");
                    }
                    Event::Msg { id, content, .. } => {
                        let _ = writeln!(out, "{line} {name} MSG {} {}", hex(&id), hex(&content));
                    }
                    Event::NoSession { to } => {
                        let _ = writeln!(out, "{line} {name} NOSESSION {}", name_of(&to.device));
                    }
                    // routing acks (M2) are not transcript records
                    Event::Ack { .. } | Event::FragmentAck { .. } | Event::ContactRequest { .. } | Event::InviteBundle { .. } | Event::ReintroNotice { .. } | Event::PeerAck { .. } | Event::Ephemeral { .. } | Event::Control { .. } | Event::OwnRead { .. } | Event::Offer { .. } | Event::Again { .. } | Event::GroupPart { .. } | Event::GroupControl { .. } => {}
                }
            }
        };
        match op {
            Op::Setup { from, to } | Op::InviteSetup { from, to, .. } => {
                let fi = idx(&devs, from)?;
                let ti = idx(&devs, to)?;
                let k = known[ti].1.clone();
                let invite = match op {
                    Op::InviteSetup { psk, body, .. } => {
                        devs[ti].1.psk.insert(k.spk_id, SecretBytes::from_array(*psk));
                        inviters.insert(to.clone());
                        askers.insert(from.clone());
                        Some((SecretBytes::from_array(*psk), body.clone()))
                    }
                    _ => None,
                };
                let (_, d, r) = &mut devs[fi];
                let evs = d.setup(&k, invite.as_ref().map(|(p, b)| (p, &**b)), *t, r).map_err(|e| format!("line {line}: {e}"))?;
                write(&mut out, from, evs, &mut envs);
            }
            Op::Send { from, to_account, text } => {
                let fi = idx(&devs, from)?;
                let (_, d, r) = &mut devs[fi];
                let parents = d.graphs.get(to_account).map(|g| g.parents_for_new()).unwrap_or_default();
                let c = ContentObject { ctype: ctype::TEXT, sent_ms: *t, parents, payload: text.clone() };
                // the own account's devices among themselves: the app sends them no text, but a script
                // may, to have a session answered
                let evs = if *to_account == d.account { d.send_own_unchecked(&c, *t, r) } else { d.send_content(to_account, &c, *t, r) };
                let evs = evs.map_err(|e| format!("line {line}: {e}"))?;
                write(&mut out, from, evs, &mut envs);
            }
            Op::Deliver { r: rf, to, came } | Op::DeliverChanged { r: rf, to, came, .. } => {
                let ti = idx(&devs, to)?;
                let mut env = *envs.get(*rf as usize).ok_or_else(|| format!("line {line}: no envelope {rf}"))?;
                // without `under`: the tag of its type as emitted (Q-CB-10)
                let under = Under { kind: came.under.unwrap_or(Under::of_type(&env).kind), slot0: Some([0; 8]) };
                if let Op::DeliverChanged { at, xor, .. } = op {
                    env[*at] ^= xor;
                }
                let evs = if listens(&inviters, &askers, to, under.kind) {
                    let (_, d, r) = &mut devs[ti];
                    d.deliver_on(*rf, &env, *t, r, came.via, under)
                } else {
                    vec![Event::Recv { tag: *rf, result: "Malformed" }]
                };
                write(&mut out, to, evs, &mut envs);
            }
            Op::Pieces { to, object, count, from, to_excl, etype, wrong, came } => {
                let ti = idx(&devs, to)?;
                let mut obj = vec![0u8; FRAGMENT_FIRST_LEN + (FRAGMENT_DATA_LEN - FRAGMENT_HASH_LEN) * (usize::from(*count) - 1)];
                obj[..8].copy_from_slice(object);
                let envs = fragment(*etype, &obj).map_err(|e| format!("line {line}: {e}"))?;
                let id = hex(&envs[0][1..9]);
                for index in *from..*to_excl {
                    let mut env = envs[usize::from(index)];
                    let under = Under { kind: came.under.unwrap_or(Under::of_type(&env).kind), slot0: Some([0; 8]) };
                    env[ENVELOPE_LEN - 1] ^= wrong;
                    let evs = if listens(&inviters, &askers, to, under.kind) {
                        let (_, d, r) = &mut devs[ti];
                        d.deliver_on(u64::MAX, &env, *t, r, came.via, under)
                    } else {
                        vec![Event::Recv { tag: u64::MAX, result: "Malformed" }]
                    };
                    for e in evs {
                        if let Event::Recv { result, .. } = e {
                            let _ = writeln!(out, "{line} {to} RECV {id}:{index} {result}");
                        }
                    }
                }
            }
            Op::Pending { device } => {
                let i = idx(&devs, device)?;
                let list: Vec<String> = devs[i].1.pending_objects().iter().map(|(id, n)| format!(" {}:{n}", hex(id))).collect();
                let _ = writeln!(out, "{line} {device} PENDING {}{}", list.len(), list.concat());
            }
            Op::Drop { .. } => {}
            Op::Tick { device } => {
                let i = idx(&devs, device)?;
                let (_, d, r) = &mut devs[i];
                let evs = d.tick(*t, r);
                write(&mut out, device, evs, &mut envs);
            }
            Op::Prekey { device, id, .. } | Op::PrekeyDelete { device, id } => {
                let i = idx(&devs, device)?;
                let own = &mut prekeys[i];
                if let Op::Prekey { seed, .. } = op {
                    own.insert(*id, *seed);
                } else if own.remove(id).is_none() {
                    return Err(format!("line {line}: no prekey {id}"));
                }
                let mut all: Vec<_> = own.iter().map(|(id, seed)| (*id, XwhSecretKey::from_seed(SecretBytes::from_array(*seed)))).collect();
                let newest = all.pop().ok_or_else(|| format!("line {line}: the last prekey"))?;
                devs[i].1.set_prekeys(newest, all);
                let (me, (spk_id, spk_pub)) = (devs[i].1.device_id, devs[i].1.spk_public());
                // `setup` takes it from `known`
                for k in devs.iter_mut().flat_map(|(_, d, _)| d.known.iter_mut()).chain(known.iter_mut().map(|k| &mut k.1)).filter(|k| k.device_id == me) {
                    (k.spk_id, k.spk_pub) = (spk_id, spk_pub.clone());
                }
            }
            Op::Forget { device } => {
                let i = idx(&devs, device)?;
                devs[i].1.forget_sessions();
            }
            Op::Clock { device, offset_ms } => {
                let i = idx(&devs, device)?;
                devs[i].1.number_clock_ms = *offset_ms;
            }
        }
        // ORDER records, devices in script order (§13.4); hashed (§13.3, M1-review D4)
        for (n, d, _) in devs.iter_mut() {
            let mut convs = d.take_changed();
            convs.sort();
            for c in convs {
                let order = d.graphs.get(&c).map(|g| g.order()).unwrap_or_default();
                let _ = writeln!(out, "{line} {n} ORDER {} {} {}", hex(&c), order.len(), hex(&order_hash(&order)));
            }
        }
    }
    // FINAL records after the last script line: devices in script order, conversations ascending
    // by peer account, the full display order (D4)
    if let Some((last, _, _)) = script.ops.last() {
        for (n, d, _) in &devs {
            for (c, g) in &d.graphs {
                let ids: Vec<String> = g.order().iter().map(|i| hex(i)).collect();
                let _ = writeln!(out, "{last} {n} FINAL {} {}", hex(c), ids.join(" "));
            }
        }
    }
    Ok((out, devs))
}

/// `BLAKE3(id_1 ‖ … ‖ id_count)[0..16]` of a display order (§13.3, D4).
pub fn order_hash(order: &[[u8; 8]]) -> [u8; 16] {
    let cat: Vec<u8> = order.iter().flat_map(|i| i.iter().copied()).collect();
    let h = hp_crypto::hash(&cat);
    let mut o = [0u8; 16];
    o.copy_from_slice(&h[..16]);
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 8439 §2.3.2 test vector.
    #[test]
    fn chacha20_block_rfc8439() {
        let key: [u8; 32] = core::array::from_fn(|i| i as u8);
        let nonce = [0, 0, 0, 9, 0, 0, 0, 0x4a, 0, 0, 0, 0];
        let b = chacha20_block(&key, 1, &nonce);
        assert_eq!(hex(&b[..16]), "10f1e7e4d13b5915500fdd1fa32071c4");
        assert_eq!(hex(&b[48..]), "b5129cd1de164eb9cbd083e8a2503c4e");
    }
}
