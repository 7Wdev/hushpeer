//! M1b §13: the deterministic generator, the script format and the transcript writer. Test and
//! harness code only (feature `testkit`).

use std::collections::BTreeMap;
use std::fmt::Write as _;

use core::convert::Infallible;

use hp_crypto::labels::TEST_DRBG;
use hp_crypto::{derive_key, SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_wire::consts::{ENVELOPE_LEN, FRAGMENT_DATA_LEN, REQUEST_BODY_LEN};
use hp_wire::session::{ctype, ContentObject, Envelope, Fragment};
use rand_core::{TryCryptoRng, TryRng};

use crate::device::{Bringer, Device, Event, Known};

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

/// `via account <hex32>`, `via link <u64>`, or nothing: who brought an envelope (§6.4).
fn via(w: &[&str]) -> Result<Bringer, String> {
    match w {
        [] => Ok(Bringer::Unknown),
        ["via", "account", a] => Ok(Bringer::Account(arr(a)?)),
        ["via", "link", n] => Ok(Bringer::Link(n.parse().map_err(|_| format!("link {n}"))?)),
        _ => Err("via".into()),
    }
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
    Deliver { r: u64, to: String, via: Bringer },
    /// Envelope `r` with byte `at` changed by `xor`, as somebody who saw it go by can make it.
    DeliverChanged { r: u64, to: String, at: usize, xor: u8 },
    /// The first `pieces` fragments of a made-up setup of `count` fragments, all their data zero.
    Pieces { to: String, object: [u8; 8], count: u8, pieces: u8, via: Bringer },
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
                        (Some("deliver"), 4 | 7) => Op::Deliver { r: w[2].parse().map_err(|_| err("ref"))?, to: w[3].into(), via: via(w.get(4..).unwrap_or_default()).map_err(|e| err(&e))? },
                        (Some("deliver_changed"), 8) if w[4] == "byte" && w[6] == "xor" => Op::DeliverChanged {
                            r: w[2].parse().map_err(|_| err("ref"))?,
                            to: w[3].into(),
                            at: w[5].parse().ok().filter(|n| *n < ENVELOPE_LEN).ok_or_else(|| err("byte"))?,
                            xor: arr::<1>(w[7]).map_err(|e| err(&e))?[0],
                        },
                        (Some("pieces"), 9 | 12) if w[3] == "object" && w[5] == "count" && w[7] == "pieces" => Op::Pieces {
                            to: w[2].into(),
                            object: arr(w[4]).map_err(|e| err(&e))?,
                            count: w[6].parse().map_err(|_| err("count"))?,
                            pieces: w[8].parse().map_err(|_| err("pieces"))?,
                            via: via(w.get(9..).unwrap_or_default()).map_err(|e| err(&e))?,
                        },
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

/// Runs a script (M1b §13.4) and returns the transcript (§13.3, §13.5).
pub fn run(script: &Script) -> Result<String, String> {
    let mut out = format!("hushpeer-m1-transcript 1\nscript {} seed {}\n", script.name, script.seed);
    let mut devs: Vec<(String, Device, Drbg)> = Vec::new();
    for d in &script.devices {
        let dik = XWingSecretKey::from_seed(SecretBytes::from_array(d.dik_seed));
        // the signed prekey is an XWH key from `spk_seed` (M4c), as in the Python reference
        let spk = XwhSecretKey::from_seed(SecretBytes::from_array(d.spk_seed));
        devs.push((d.name.clone(), Device::new(d.account, d.device_id, dik, d.spk_id, spk), Drbg::new(script.seed, &d.name)));
    }
    let known: Vec<(String, Known)> = devs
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
    let name_of = |id: &[u8; 16]| known.iter().find(|(_, k)| &k.device_id == id).map(|(n, _)| n.clone()).unwrap_or_else(|| hex(id));
    let idx = |devs: &Vec<(String, Device, Drbg)>, n: &str| devs.iter().position(|(m, _, _)| m == n).ok_or_else(|| format!("unknown device {n}"));
    let mut envs: Vec<[u8; ENVELOPE_LEN]> = Vec::new();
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
                    Event::Ack { .. } | Event::FragmentAck { .. } | Event::ContactRequest { .. } | Event::InviteBundle { .. } | Event::PeerAck { .. } | Event::Ephemeral { .. } | Event::Control { .. } | Event::OwnRead { .. } | Event::Offer { .. } | Event::Again { .. } => {}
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
                let evs = d.send_content(to_account, &c, *t, r).map_err(|e| format!("line {line}: {e}"))?;
                write(&mut out, from, evs, &mut envs);
            }
            Op::Deliver { r: rf, to, .. } | Op::DeliverChanged { r: rf, to, .. } => {
                let ti = idx(&devs, to)?;
                let mut env = *envs.get(*rf as usize).ok_or_else(|| format!("line {line}: no envelope {rf}"))?;
                let from = match op {
                    Op::Deliver { via, .. } => *via,
                    Op::DeliverChanged { at, xor, .. } => {
                        env[*at] ^= xor;
                        Bringer::Unknown
                    }
                    _ => Bringer::Unknown,
                };
                let (_, d, r) = &mut devs[ti];
                let evs = d.deliver_on(*rf, &env, *t, r, from);
                write(&mut out, to, evs, &mut envs);
            }
            Op::Pieces { to, object, count, pieces, via } => {
                let ti = idx(&devs, to)?;
                let (_, d, r) = &mut devs[ti];
                for index in 0..*pieces {
                    let f = Fragment { obj: 0x01, object_id: *object, index, count: *count, total_len: u16::from(*count) * FRAGMENT_DATA_LEN as u16, data: Box::new([0; FRAGMENT_DATA_LEN]) };
                    let env = Envelope::Fragment(f).encode().map_err(|e| format!("line {line}: {e}"))?;
                    for e in d.deliver_on(u64::MAX, &env, *t, r, *via) {
                        if let Event::Recv { result, .. } = e {
                            let _ = writeln!(out, "{line} {to} RECV {}:{index} {result}", hex(object));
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
                let evs = devs[i].1.tick(*t);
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
                for k in devs.iter_mut().flat_map(|(_, d, _)| d.known.iter_mut()).filter(|k| k.device_id == me) {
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
    Ok(out)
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
