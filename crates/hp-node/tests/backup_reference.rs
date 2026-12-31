//! Rust ≡ Python for the account beacon, the reintroduction and the backup version 2 (M5a §6.1 to
//! §6.3, §7.4): computes the results for `reference/vectors/m5a-*-inputs.kat`, whose inputs the
//! independent Python reference chose, from the spec and orch's rulings alone.
//!
//! The results are the app's own functions' wherever they give one; the random bytes they draw are
//! the inputs'. The two sides are compared by a SHA-256 of their lines, `<case> <name>=<value>`.

use std::convert::Infallible;
use std::fmt::Write as _;
use std::path::PathBuf;

use hp_crypto::{derive_key, hash, keyed_hash, labels, sha256, Ed25519SigningKey, RandomNonceAead, SecretBytes};
use hp_identity::backup::{week_of, RecoveryKeys};
use hp_identity::beacon::{beacon_epoch, beacon_lookup_key, beacon_signer, object_tag, reintro_secret, seal_beacon, seal_notice};
use hp_identity::reintro::{link_binding, PairKey, Reintroducer, Responder};
use hp_wire::backup::{AccountBackupV2, BackupBlock, BackupContact, BackupInvitePrekey, BackupPiece};
use hp_wire::beacon::{manifest_object_ad, AccountBeacon, ManifestObjectSealed, ObjectRef, ReintroNoticePlain};
use hp_wire::devrecord::{InviteRow, MailboxOwn, Setting, UserText};
use hp_wire::consts::SETUP_CONTACT_LEN;
use hp_wire::presence::Anchor;
use hp_wire::sync::{OpId, SyncOp};
use hp_wire::reintro::{msg_type, split, ReintroMsg, ReintroPart, ReintroReassembly, CHANNEL_REINTRO};
use hp_wire::{AddressKeySet, Endpoint, Frame, FrameSize, OwnAddressKeySet, SecretKey32};

/// Gives the bytes it was made with, and no others.
struct Feed(std::collections::VecDeque<u8>);

impl Feed {
    fn new(parts: &[&[u8]]) -> Self {
        Self(parts.concat().into())
    }
}

impl rand_core::TryRng for Feed {
    type Error = Infallible;
    fn try_next_u32(&mut self) -> Result<u32, Infallible> {
        unreachable!("only bytes are drawn")
    }
    fn try_next_u64(&mut self) -> Result<u64, Infallible> {
        unreachable!("only bytes are drawn")
    }
    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Infallible> {
        dst.iter_mut().for_each(|b| *b = self.0.pop_front().expect("more random bytes are drawn than the case gives"));
        Ok(())
    }
}

impl rand_core::TryCryptoRng for Feed {}

fn unhex(s: &str) -> Vec<u8> {
    if s == "-" {
        return Vec::new();
    }
    assert_eq!(s.len() % 2, 0, "{s}");
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().fold(String::new(), |mut s, x| {
        let _ = write!(s, "{x:02x}");
        s
    })
}

fn arr<const N: usize>(s: &str) -> [u8; N] {
    unhex(s).try_into().unwrap_or_else(|v: Vec<u8>| panic!("{} bytes, not {N}", v.len()))
}

fn key(s: &str) -> SecretKey32 {
    SecretKey32::from_bytes(arr(s))
}

fn some_key(s: &str) -> Option<SecretKey32> {
    (s != "-").then(|| key(s))
}

struct Case(Vec<(String, String)>);

impl Case {
    fn get(&self, k: &str) -> Option<&str> {
        self.0.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str())
    }
    fn s(&self, k: &str) -> &str {
        self.get(k).unwrap_or_else(|| panic!("no {k} in {}", self.name()))
    }
    fn name(&self) -> &str {
        self.get("case").unwrap().strip_prefix("text:").unwrap()
    }
    fn n(&self, k: &str) -> u64 {
        self.s(k).parse().unwrap()
    }
    /// `<k>_0`, `<k>_1` and so on.
    fn list(&self, k: &str) -> Vec<&str> {
        (0..).map_while(|i| self.get(&format!("{k}_{i}"))).collect()
    }
    fn split(&self, k: &str) -> Vec<&str> {
        self.s(k).split(',').filter(|x| *x != "-").collect()
    }
}

fn load(part: &str) -> Vec<Case> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../reference/vectors/m5a-{part}-inputs.kat"));
    let text = std::fs::read_to_string(path).expect("the reference's inputs").replace('\r', "");
    let cases: Vec<Case> = text
        .split("\n\n")
        .map(|r| Case(r.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once(" = ")).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect()))
        .filter(|c| !c.0.is_empty())
        .collect();
    assert!(!cases.is_empty());
    cases
}

struct Out(String);

impl Out {
    fn put(&mut self, c: &Case, name: &str, v: impl std::fmt::Display) {
        let _ = writeln!(self.0, "{} {name}={v}", c.name());
    }
    fn bytes(&mut self, c: &Case, name: &str, b: &[u8]) {
        self.put(c, name, hex(b));
    }
}

fn object_ref(s: &str) -> ObjectRef {
    let b = unhex(s);
    assert_eq!(b.len(), 65);
    ObjectRef { object_key: SecretKey32::from_bytes(b[..32].try_into().unwrap()), object_hash: b[32..64].try_into().unwrap(), piece_count: b[64] }
}

fn anchors(c: &Case) -> Vec<Anchor> {
    c.list("anchor")
        .into_iter()
        .map(|a| {
            let f: Vec<&str> = a.split(' ').collect();
            Anchor { endpoint: Endpoint { addr: arr(f[0]), port: f[1].parse().unwrap() }, node_key: arr(f[2]) }
        })
        .collect()
}

// ------------------------------------------------------------------------------- the parts

/// The manifest and the records are opaque, so the sealing is `seal_object`'s, done here.
fn manifest_object(c: &Case, o: &mut Out) {
    let (manifest, records) = (unhex(c.s("manifest")), c.list("record"));
    let mut plain = vec![1u8];
    plain.extend_from_slice(&(manifest.len() as u32).to_be_bytes());
    plain.extend_from_slice(&manifest);
    plain.push(records.len() as u8);
    for r in records {
        let r = unhex(r);
        plain.extend_from_slice(&(r.len() as u32).to_be_bytes());
        plain.extend_from_slice(&r);
    }
    let object_key = key(c.s("object_key"));
    let mut sealed = vec![0u8; plain.len() + 24 + 16];
    RandomNonceAead::new(SecretBytes::from_array(arr(c.s("object_key"))))
        .seal(&mut Feed::new(&[&unhex(c.s("nonce"))]), &manifest_object_ad(&arr(c.s("account_id"))), &plain, &mut sealed)
        .unwrap();
    // `ManifestObjectSealed::pieces` cuts so too, but takes no manifest shorter than a real one
    let pieces = BackupPiece::split(&sealed).unwrap();
    let r = ObjectRef { object_key: key(c.s("object_key")), object_hash: hash(&sealed), piece_count: ManifestObjectSealed::piece_count(sealed.len()) as u8 };
    assert_eq!(pieces.len(), usize::from(r.piece_count));
    o.put(c, "plain_len", plain.len());
    o.put(c, "sealed_len", sealed.len());
    o.bytes(c, "object_hash", &r.object_hash);
    o.put(c, "piece_count", r.piece_count);
    o.bytes(c, "object_ref", &r.encode().unwrap());
    for (i, p) in pieces.iter().enumerate() {
        o.bytes(c, &format!("piece_{i}"), &p.encode().unwrap());
    }
    for i in 0..r.piece_count {
        o.bytes(c, &format!("object_tag_{i}"), &object_tag(&object_key, i));
    }
}

/// Without `target`, `signing_scalar` and `signing_prefix`, which no function of the app gives: the
/// signature is right only if they are.
fn beacon(c: &Case, o: &mut Out) {
    let (seed, addr_key) = (key(c.s("beacon_seed")), key(c.s("addr_key")));
    let epoch = beacon_epoch(c.n("unix_s"));
    let bk_seed = derive_key::<32>(&labels::IDENTITY_BEACON, seed.expose_secret());
    let bk_pub = *Ed25519SigningKey::from_seed(&bk_seed).public_key().as_bytes();
    let with = |first: &[&[u8]]| [first.concat(), epoch.to_be_bytes().to_vec()].concat();
    let mut h = *derive_key::<32>(&labels::IDENTITY_BEACON_BLIND, &with(&[addr_key.expose_secret(), &bk_pub])).expose_secret();
    o.bytes(c, "bk_seed", bk_seed.expose_secret());
    o.bytes(c, "bk_pub", &bk_pub);
    o.put(c, "epoch", epoch);
    o.bytes(c, "h_raw", &h);
    h[0] &= 248;
    h[31] = h[31] & 63 | 64;
    o.bytes(c, "h", &h);
    let signer = beacon_signer(&seed, &addr_key, epoch);
    let lookup = beacon_lookup_key(&bk_pub, &addr_key, epoch).unwrap();
    assert_eq!(signer.public_key().as_bytes(), lookup.as_bytes(), "both ends have the same key");
    o.bytes(c, "lookup_key", lookup.as_bytes());
    o.bytes(c, "seal_key", derive_key::<32>(&labels::IDENTITY_BEACON_SEAL, &with(&[addr_key.expose_secret()])).expose_secret());
    let b = AccountBeacon { manifest_version: c.n("manifest_version"), object: object_ref(c.s("object_ref")), anchors: anchors(c) };
    o.bytes(c, "plain", &b.encode().unwrap());
    let value = seal_beacon(&b, &addr_key, epoch, &mut Feed::new(&[&unhex(c.s("nonce"))])).unwrap();
    o.bytes(c, "value", &value);
    // BEP-44, as `hp-net`'s `presence::signable`
    let mut m = format!("3:seqi{}e1:v{}:", c.n("seq"), value.len()).into_bytes();
    m.extend_from_slice(&value);
    o.bytes(c, "signature", signer.sign(&m).as_bytes());
}

fn handshake(c: &Case, o: &mut Out) {
    let (rs, lb) = (key(c.s("reintro_secret")), link_binding(&arr(c.s("link_secret"))));
    let (nonce_r, nonce_c) = (unhex(c.s("nonce_r")), unhex(c.s("nonce_c")));
    let object = object_ref(c.s("object_ref"));
    let (mut r, (ty, hello)) = Reintroducer::start(&rs, lb, &mut Feed::new(&[&nonce_r])).unwrap();
    let (i, mut responder, (ty_p, proof)) = Responder::on_hello(&[PairKey::new(&rs)], lb, ty, &hello, &mut Feed::new(&[&nonce_c])).unwrap();
    assert_eq!(i, 0);
    let (ty_o, offer) = r.on_proof(ty_p, &proof, &object).unwrap();
    responder.on_offer(ty_o, &offer).unwrap();
    // the setup is opaque here, and the app only takes one that parses: its mac is made as `mac_a`
    let setup = unhex(c.s("setup"));
    let k_pair = derive_key::<32>(&labels::IDENTITY_REINTRO_LINK, rs.expose_secret());
    let mac_a = keyed_hash(&k_pair, &[&[4u8][..], &lb, &nonce_r, &nonce_c, &hash(&setup)].concat());
    let answer = [&[1u8][..], &mac_a, &(setup.len() as u32).to_be_bytes(), &setup].concat();
    if setup.is_empty() {
        let (ty_a, a) = responder.answer(None).unwrap();
        assert_eq!(*a, answer);
        assert!(r.on_answer(ty_a, &a).unwrap().is_none());
    }
    o.bytes(c, "k_pair", k_pair.expose_secret());
    o.bytes(c, "lb", &lb);
    o.bytes(c, "probe", &hello[17..]);
    o.bytes(c, "mac_c", &proof[17..]);
    o.bytes(c, "mac_r", &offer[1..33]);
    o.bytes(c, "mac_a", &mac_a);
    o.bytes(c, "hello", &hello);
    o.bytes(c, "proof", &proof);
    o.bytes(c, "offer", &offer);
    o.bytes(c, "answer", &answer);
}

/// The four messages of a handshake as the frames they leave in.
fn handshake_frames(c: &Case, o: &mut Out) {
    for (name, from, ty, seq) in [("hello", "R", msg_type::HELLO, 0), ("proof", "C", msg_type::PROOF, 0), ("offer", "R", msg_type::OFFER, 1), ("answer", "C", msg_type::ANSWER, 1)] {
        let parts = split(ty, &unhex(c.s(&format!("{name}_body"))), seq).unwrap();
        o.put(c, &format!("{name}_from"), from);
        o.put(c, &format!("{name}_msg_type"), ty);
        o.put(c, &format!("{name}_msg_seq"), seq);
        o.put(c, &format!("{name}_parts"), parts.len());
        for (i, p) in parts.iter().enumerate() {
            let f = Frame::Control(p.encode().unwrap().to_vec()).encode(FrameSize::M).unwrap();
            o.bytes(c, &format!("{name}_frame_{i}"), &f);
        }
    }
}

/// What the frames of one direction bring, up to the first one that is refused: as `engine::push`
/// takes them, which puts only answers together.
fn join(c: &Case, o: &mut Out) {
    let mut answer = ReintroReassembly::default();
    let mut n = 0;
    let mut say = |o: &mut Out, s: String| {
        o.put(c, &format!("result_{n}"), s);
        n += 1;
    };
    for (i, (_, f)) in c.0.iter().filter(|(k, _)| k.starts_with("frame_")).enumerate() {
        let whole = match Frame::decode(FrameSize::M, &unhex(f)) {
            Ok(Frame::Control(b)) if b.first() == Some(&CHANNEL_REINTRO) => match ReintroPart::decode(&b) {
                Ok(p) if p.msg_type == msg_type::ANSWER => answer.push(p).map_err(|_| ()),
                Ok(p) => Ok(Some((p.msg_type, p.data))),
                Err(_) => Err(()),
            },
            Ok(_) => Ok(None),
            Err(_) => Err(()),
        };
        // the setups of the cases are opaque, and the app takes only one that parses
        let opaque = |b: &[u8]| b.len() == 37 + SETUP_CONTACT_LEN && b[0] == 1 && b[33..37] == (SETUP_CONTACT_LEN as u32).to_be_bytes();
        match whole {
            Ok(None) => {}
            Ok(Some((ty, b))) if ReintroMsg::decode(ty, &b).is_ok() || (ty == msg_type::ANSWER && opaque(&b)) => say(o, format!("whole {ty} {}", hex(&hash(&b)))),
            _ => return say(o, format!("refused {i}")),
        }
    }
}

fn notice(c: &Case, o: &mut Out) {
    let rs = key(c.s("reintro_secret"));
    let p = ReintroNoticePlain { manifest_version: c.n("manifest_version"), object: object_ref(c.s("object_ref")), anchors: anchors(c) };
    let n = seal_notice(&p, &rs, &arr(c.s("sender")), &arr(c.s("recipient")), &mut Feed::new(&[&unhex(c.s("nonce"))])).unwrap().encode();
    o.bytes(c, "key", derive_key::<32>(&labels::IDENTITY_REINTRODUCE, rs.expose_secret()).expose_secret());
    o.bytes(c, "plain", &p.encode().unwrap());
    o.bytes(c, "notice", &n);
    let f = hp_session::device::fragment(hp_wire::session::ETYPE_REINTRO, &n).unwrap();
    assert_eq!(f.len(), 1);
    // type (1) ‖ object_id (8) ‖ index (1) ‖ count (1) ‖ total_len (2) (M1b §6.4)
    o.bytes(c, "object_id", &f[0][1..9]);
    o.bytes(c, "fragment", &f[0]);
}

fn set(c: &Case, p: &str) -> AddressKeySet {
    let f = |k: &str| c.s(&format!("{p}.{k}"));
    AddressKeySet {
        aks_version: f("aks_version").parse().unwrap(),
        manifest_version: f("manifest_version").parse().unwrap(),
        effective_epoch: f("effective_epoch").parse().unwrap(),
        tag_key: key(f("tag_key")),
        addr_key: key(f("addr_key")),
        intro_key: (f("intro_permitted") == "1").then(|| key(f("intro_key"))),
        mbox_keys: c.split(&format!("{p}.mbox_keys")).into_iter().map(key).collect(),
        beacon_pub: arr(f("beacon_pub")),
    }
}

fn backup(c: &Case, o: &mut Out) {
    let text = |s: &str| UserText(unhex(s));
    let some = |s: &str| s.parse::<u64>().ok().filter(|n| *n != 0);
    let rows = |k: &str| -> Vec<Vec<String>> { c.list(k).iter().map(|r| r.split(' ').map(str::to_string).collect()).collect() };
    let contacts = (0..)
        .map_while(|i| c.get(&format!("contact_{i}.account_id")).map(|_| format!("contact_{i}")))
        .map(|p| {
            let f = |k: &str| c.s(&format!("{p}.{k}"));
            BackupContact {
                account_id: arr(f("account_id")),
                name: text(f("name")),
                nickname: text(f("nickname")),
                verified: f("verified") == "1",
                aks: set(c, &format!("{p}.aks")),
                device_ids: c.split(&format!("{p}.devices")).into_iter().map(arr).collect(),
                reintro_secret: some_key(f("reintro_secret")),
                unanswered: f("not_answered") == "1",
            }
        })
        .collect();
    // the inputs name them in no order; the layout has one (M5c-layouts §6, §7)
    let account: [u8; 32] = arr(c.s("account_id"));
    let mut b = AccountBackupV2 {
        seq: c.n("seq"),
        seq_device: arr(c.s("seq_device")),
        made_week: c.n("made_week") as u32,
        own_aks: OwnAddressKeySet { set: set(c, "own"), beacon_seed: key(c.s("own.beacon_seed")) },
        contacts,
        blocks: rows("block")
            .iter()
            .map(|r| BackupBlock {
                id: OpId { counter: r[0].parse().unwrap(), device_id: arr(&r[1]) },
                account_id: arr(&r[2]),
                blocked_ms: r[3].parse().unwrap(),
                source: r[4].parse().unwrap(),
                again: r[5] == "1",
                secret: key(&r[6]),
            })
            .collect(),
        mailboxes: rows("mailbox")
            .iter()
            .map(|r| MailboxOwn { slot: r[0].parse().unwrap(), account_id: arr(&r[1]), key: key(&r[2]), state: r[3].parse().unwrap(), asked_ms: r[4].parse().unwrap(), listen_until_epoch: some(&r[5]) })
            .collect(),
        invites: rows("invite")
            .iter()
            .map(|r| InviteRow {
                invite_tag: arr(&r[0]),
                kind: 2,
                seed: key(&r[1]),
                access_key: some_key(&r[2]),
                label: text(&r[3]),
                created_ms: r[4].parse().unwrap(),
                expiry_min: r[5].parse().unwrap(),
                state: r[6].parse().unwrap(),
                min_work: r[7].parse().unwrap(),
                creator_device_id: arr(&r[8]),
                key_secret: some_key(&r[9]),
            })
            .collect(),
        invite_prekeys: rows("invite_prekey")
            .iter()
            .map(|r| BackupInvitePrekey { invite_tag: arr(&r[0]), prekey_id: r[1].parse().unwrap(), created_s: r[2].parse().unwrap(), seed: key(&r[3]), superseded_ms: some(&r[4]), delete_after_ms: some(&r[5]) })
            .collect(),
        settings: rows("setting")
            .iter()
            .map(|r| {
                // `id value`, the value in its bytes
                let v = unhex(&r[1]);
                match &r[0][..] {
                    "1" => Setting::ReadReceipts(v == [1]),
                    "2" => Setting::LinkPreviews(v == [1]),
                    "3" => Setting::DisappearDefault(u32::from_be_bytes(v.try_into().unwrap())),
                    "4" => Setting::DisplayName(UserText(v[1..1 + usize::from(v[0])].to_vec())),
                    x => panic!("setting {x}"),
                }
            })
            .collect(),
        manifest_floor: c.n("manifest_floor"),
        left_out: c.n("left_out") as u32,
        ops: rows("op").iter().map(|r| SyncOp::decode(&unhex(&r[1])).unwrap()).inspect(|o| assert!(o.id.counter > 0)).collect(),
    };
    b.blocks.sort_by_key(|x| (x.account_id, x.id.counter, x.id.device_id));
    b.ops.sort_by_key(|o| (o.body.kind(), hp_identity::syncstore::key_of(o, &account).unwrap()));
    let plain = b.encode().unwrap();
    assert_eq!(*AccountBackupV2::decode(&plain).unwrap().encode().unwrap(), *plain, "one backup has one encoding");
    let root: SecretBytes<32> = SecretBytes::from_array(arr(c.s("root_seed")));
    let keys = RecoveryKeys::derive(&root);
    let sealed = keys.seal_v2(&account, &plain, &mut Feed::new(&[&unhex(c.s("nonce"))]));
    assert_eq!(*keys.open_v2(&account, &sealed).unwrap(), *plain);
    let pieces = BackupPiece::split(&sealed).unwrap();
    o.bytes(c, "backup_key", derive_key::<32>(&labels::ACCOUNT_BACKUP, root.expose_secret()).expose_secret());
    o.bytes(c, "piece_key", derive_key::<32>(&labels::IDENTITY_BACKUP_PIECE, root.expose_secret()).expose_secret());
    o.put(c, "body_len", u32::from_be_bytes(plain[29..33].try_into().unwrap()));
    o.put(c, "plain_len", plain.len());
    o.bytes(c, "plain", &plain);
    o.bytes(c, "sealed", &sealed);
    o.put(c, "piece_count", pieces.len());
    for (i, p) in pieces.iter().enumerate() {
        o.bytes(c, &format!("piece_{i}"), &p.encode().unwrap());
    }
    for w in c.split("weeks") {
        for (i, t) in keys.piece_tags(w.parse().unwrap(), pieces.len()).unwrap().iter().enumerate() {
            o.bytes(c, &format!("piece_tag_{w}_{i}"), t);
        }
    }
}

fn results(part: &str) -> String {
    let mut o = Out(String::new());
    for c in &load(part) {
        match c.s("op") {
            "text:manifest_object" => manifest_object(c, &mut o),
            "text:beacon" => beacon(c, &mut o),
            "text:reintro_secret" => {
                let s = reintro_secret(&SecretBytes::from_array(arr(c.s("S"))), &arr(c.s("TH")));
                o.bytes(c, "reintro_secret", s.expose_secret());
            }
            "text:handshake" => handshake(c, &mut o),
            "text:notice" => notice(c, &mut o),
            "text:handshake_frames" => handshake_frames(c, &mut o),
            "text:join" => join(c, &mut o),
            "text:week_of" => {
                for s in c.split("unix_s") {
                    o.put(c, &format!("week_{s}"), week_of(s.parse::<u64>().unwrap() * 1_000));
                }
            }
            "text:backup_v2" => backup(c, &mut o),
            x => panic!("an op without an implementation: {x}"),
        }
    }
    o.0
}

/// The SHA-256 of the reference's lines, less those that no function of the app gives (`beacon`).
/// Both sides had theirs before either saw the other's (orch, 2026-12-28 and 29).
const REFERENCE: [(&str, usize, &str); 4] = [
    ("beacon", 83, "a6a7dc2f4a44bfbe3750341c34cd0b857afdbc196f255999ad774141b849d88c"),
    ("reintro", 31, "a5c8f2d7ef93f77332e0a5dea7ea79e3beca09c9dec347523470cd41769aad08"),
    ("reintro-parts", 80, "59ea9c93d16a4811f0c5e34a94d610dc6482792ccc3b3ed3e1afc2580ee33b53"),
    ("backupv2", 43, "00f592d9a26a2c36de37601bc1785a8931462db0004b374b9b81994ce2892792"),
];

#[test]
fn the_results_are_the_references() {
    for (part, lines, sum) in REFERENCE {
        let r = results(part);
        // for a comparison line by line
        if let Some(dir) = std::env::var_os("HP_REFERENCE_OUT") {
            std::fs::write(PathBuf::from(dir).join(format!("m5a-{part}-rust.txt")), &r).unwrap();
        }
        assert_eq!((r.lines().count(), hex(&sha256(r.as_bytes()))), (lines, sum.to_string()), "{part}");
    }
}
