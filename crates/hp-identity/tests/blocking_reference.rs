//! Rust ≡ Python for the layouts of blocking (`docs/spec/M5c-layouts.md`): replays
//! `reference/vectors/m5c-layouts.txt`, which the independent reference
//! (`reference/blocking/layout_vectors.py`) wrote from the spec alone. Every row is made here from the
//! same inputs, and read back. What the reader must refuse stands there too.

use std::collections::BTreeMap;

use hp_crypto::test_rng::TestRng;
use hp_crypto::SecretBytes;
use hp_identity::door::Way as DoorWay;
use hp_identity::invitekey::{listen_tags, InviteKey, InviteKeyKind};
use hp_identity::syncrepair::SyncHashKey;
use hp_identity::syncstore::key_of;
use hp_wire::backup::{AccountBackupV2, BackupBlock};
use hp_wire::devrecord::UserText;
use hp_wire::sync::{BlockOp, BlockedState, DoorPlaces, LinkShared, OpId, SharedTo, SyncBody, SyncOp, Way};
use hp_wire::consts::INTRO_TOKENS;
use hp_wire::block::{BlockNotice, LinkWord, MarkList, Marks, Word, WordKind};
use hp_wire::{Invite, InviteKind, InviteSeed, RequestBody, SecretKey32};

// ------------------------------------------------------------------------------------- the file

fn unhex(s: &str) -> Vec<u8> {
    assert_eq!(s.len() % 2, 0, "{s}");
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// SHA-256 (FIPS 180-4), for the rows that give a long value by its hash. The product has none.
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
        0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
        0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
        0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut m = data.to_vec();
    m.push(0x80);
    while m.len() % 64 != 56 {
        m.push(0);
    }
    m.extend_from_slice(&(data.len() as u64 * 8).to_be_bytes());
    for block in m.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (x, b) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *x = u32::from_be_bytes(*b);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let t1 = v[7].wrapping_add(s1).wrapping_add((v[4] & v[5]) ^ (!v[4] & v[6])).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let t2 = s0.wrapping_add((v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]));
            v = [t1.wrapping_add(t2), v[0], v[1], v[2], v[3].wrapping_add(t1), v[4], v[5], v[6]];
        }
        for (x, y) in h.iter_mut().zip(v) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 32];
    for (o, x) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        *o = x.to_be_bytes();
    }
    out
}

struct Ref {
    inputs: BTreeMap<String, String>,
    /// Row id → name → value, without the `in.` ones, which are for people.
    rows: BTreeMap<String, BTreeMap<String, String>>,
}

impl Ref {
    fn load() -> Self {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reference/vectors/m5c-layouts.txt");
        let text = std::fs::read_to_string(path).expect("the reference's vectors");
        let (mut inputs, mut rows) = (BTreeMap::new(), BTreeMap::<String, BTreeMap<String, String>>::new());
        for l in text.lines().map(str::trim_end).filter(|l| !l.starts_with('#') && !l.is_empty()) {
            let (id, rest) = l.split_once(' ').unwrap();
            let (k, v) = rest.split_once('=').unwrap();
            if id == "input" {
                inputs.insert(k.into(), v.into());
            } else if !k.starts_with("in.") {
                rows.entry(id.into()).or_default().insert(k.into(), v.into());
            }
        }
        Self { inputs, rows }
    }

    fn bytes<const N: usize>(&self, name: &str) -> [u8; N] {
        unhex(&self.inputs[name]).try_into().unwrap()
    }

    fn int(&self, name: &str) -> u64 {
        self.inputs[name].parse().unwrap()
    }

    fn row(&self, id: &str, name: &str) -> &str {
        self.rows.get(id).and_then(|r| r.get(name)).unwrap_or_else(|| panic!("no {name} of {id}"))
    }

    fn hex(&self, id: &str, name: &str) -> Vec<u8> {
        unhex(self.row(id, name))
    }

    fn arr<const N: usize>(&self, id: &str, name: &str) -> [u8; N] {
        self.hex(id, name).try_into().unwrap()
    }

    /// `got` is what the row says, in full or by its length and hash.
    fn same(&self, id: &str, name: &str, got: &[u8]) {
        let want = self.row(id, name);
        let got = if want.starts_with("len ") { format!("len {} sha256 {}", got.len(), hex(&sha256(got))) } else { hex(got) };
        assert_eq!(got, want, "{id} {name}");
    }

    fn account(&self, name: &str) -> [u8; 32] {
        self.bytes(name)
    }

    fn device(&self, name: &str) -> [u8; 16] {
        self.bytes(name)
    }

    fn at(&self) -> u64 {
        self.int("AT_MS")
    }

    fn day(&self) -> u32 {
        self.int("DAY") as u32
    }

    fn secret(&self, name: &str) -> SecretKey32 {
        SecretKey32::from_bytes(self.bytes(name))
    }

    fn mark(&self, id: &str) -> [u8; 8] {
        self.arr(id, "value")
    }

    /// The list of 128: the two real marks and 126 made from `FREE_SEED`, ascending.
    fn list(&self) -> Box<[[u8; 8]; 128]> {
        let seed: [u8; 32] = self.bytes("FREE_SEED");
        let mut v = vec![self.mark("1.mark"), self.mark("1.mark_2")];
        v.extend((0..126u8).map(|i| {
            let k = blake3::derive_key("hushpeer/v1/test/free", &[&seed[..], &[i]].concat());
            <[u8; 8]>::try_from(&k[..8]).unwrap()
        }));
        v.sort_unstable();
        v.into_boxed_slice().try_into().unwrap()
    }

    fn number(&self, id: &str) -> u32 {
        u32::from_be_bytes(self.arr(id, "number"))
    }

    fn came_by_key(&self) -> SyncBody {
        SyncBody::Came { account_id: self.account("ACCOUNT_B"), at_ms: self.at(), way: Way::Given { number: self.number("1.key_word_given") } }
    }

    /// Every op of section 4, with the maker's id.
    fn ops(&self) -> Vec<(&'static str, SyncOp)> {
        let id = OpId { counter: self.int("COUNTER"), device_id: self.device("DEVICE_A") };
        let text = |s: &str| UserText(s.as_bytes().to_vec());
        let shared = |number, later, public, to, app: &str, note: &str| {
            SyncBody::LinkShared(LinkShared { number, link: self.bytes("LINK_TAG"), shared_ms: self.at() + later, public, to, app: text(app), note: text(note) })
        };
        let (given, public) = (self.number("1.key_word_given"), self.number("1.key_word_public"));
        let places: Vec<([u8; 8], u32)> = self.list().iter().enumerate().map(|(i, m)| (*m, self.day() + 730 - (i as u32 % 90))).collect();
        let marks = |v: &[&str]| Marks::new(v.iter().map(|m| self.mark(m)).collect()).unwrap();
        let (b, v, n) = (self.account("ACCOUNT_B"), self.account("ACCOUNT_V"), self.account("ACCOUNT_N"));
        let group = self.bytes("GROUP_ID");
        let s_id = self.arr("1.s_id", "value");
        let op = |body| SyncOp { id, body };
        vec![
            (
                "4.05.Block",
                op(SyncBody::Block(BlockOp { account_id: b, blocked_ms: self.at(), source: 1, again: false, secret: self.secret("BLOCK_S"), told: vec![self.device("DEVICE_T1"), self.device("DEVICE_T2")] })),
            ),
            ("4.23.Came_key", op(self.came_by_key())),
            (
                "4.23.Came_friend",
                op(SyncBody::Came { account_id: n, at_ms: self.at() + 60_000, way: Way::Friend { friend: self.account("ACCOUNT_C"), day: self.day(), n: self.int("INTRO_N") as u8, named: true } }),
            ),
            ("4.24.Mark_2", op(SyncBody::Mark { account_id: b, device_id: self.device("DEVICE_T1"), marks: marks(&["1.mark", "1.mark_2"]) })),
            ("4.24.Mark_1", op(SyncBody::Mark { account_id: b, device_id: self.device("DEVICE_T2"), marks: marks(&["1.mark"]) })),
            ("4.25.Answered", op(SyncBody::Answered { account_id: n })),
            ("4.26.LinkShared", op(shared(given, 0, false, SharedTo::Account(n), "Signal", "for Nora"))),
            ("4.26.LinkShared_public", op(shared(public, 0, true, SharedTo::Unknown, "", ""))),
            ("4.26.LinkShared_given_made_public", op(shared(given, 86_400_000, true, SharedTo::Group(group), "Signal", ""))),
            ("4.27.DoorOpened_open_now", op(SyncBody::DoorOpened { group: [0; 32], at_ms: self.at() })),
            ("4.27.DoorOpened_group", op(SyncBody::DoorOpened { group, at_ms: self.at() })),
            ("4.29.DoorList", op(SyncBody::DoorList(DoorPlaces::new(places.into_boxed_slice().try_into().unwrap()).unwrap()))),
            (
                "4.31.BlockedBy_stands",
                op(SyncBody::BlockedBy { account_id: v, s_id, day: self.day(), state: BlockedState::Stands(SecretKey32::from_bytes(self.arr("1.s", "value"))) }),
            ),
            (
                "4.31.BlockedBy_ended",
                SyncOp { id: OpId { counter: 43, ..id }, body: SyncBody::BlockedBy { account_id: v, s_id, day: self.day() + 5, state: BlockedState::Ended } },
            ),
        ]
    }

    fn word(&self, id: &str, kind: WordKind) -> Word {
        Word { kind, word: self.arr(id, "word") }
    }
}

// ------------------------------------------------------------------------------------- the rows

/// Rows whose maker isn't in the product yet. Each leaves this list with the piece that brings it.
const LATER: [&str; 9] = ["1.s", "1.s_id", "1.intro_word_named", "1.intro_word_unnamed", "1.intro_tag", "1.intro_days", "1.unblock", "1.mark", "1.mark_2"];

/// `HeardAhead` was taken out again (orch, 8230980270), and its kind stays free. The reference's file was
/// made before that, so its bytes stand here as an op that has to be refused.
const TAKEN_OUT: &str = "4.28.HeardAhead";

/// A row that is neither made here nor known to come later would be one that nobody checks.
#[test]
fn every_row_of_the_reference_is_looked_at() {
    let r = Ref::load();
    let mut here: Vec<&str> = r.ops().iter().map(|o| o.0).collect();
    here.extend(LATER);
    here.push(TAKEN_OUT);
    here.extend(["1.key_tag0", "1.key_tag1", "1.key_tag2", "1.key_tag3", "1.key_word_given", "1.key_word_public"]);
    here.extend(["2.invite_tail_key", "2.invite_tail_intro", "2.request_tail_key", "2.request_tail_one_time", "2.bundle_marks"]);
    here.extend(["3.0x1F.BlockNotice", "3.0x20.Marks_1", "3.0x20.Marks_2", "3.0x21.DoorList", "6.backup_block", "6.section_3", "6.section_11"]);
    here.sort_unstable();
    let there: Vec<&str> = r.rows.keys().map(String::as_str).filter(|k| !k.starts_with("R.")).collect();
    assert_eq!(here, there);
    assert_eq!(hex(&sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
}

#[test]
fn the_words_in_the_link_and_the_tags_they_go_to() {
    let r = Ref::load();
    let secret = SecretBytes::from_array(r.bytes::<32>("KEY_SECRET"));
    for (i, t) in listen_tags(&secret).iter().enumerate() {
        r.same(&format!("1.key_tag{i}"), "value", t);
    }
    for (id, kind, number) in [("1.key_word_given", InviteKeyKind::Given, "R30_GIVEN"), ("1.key_word_public", InviteKeyKind::Public, "R30_PUBLIC")] {
        let k = InviteKey::read(&secret, &r.arr(id, "word")).expect("a word of this link");
        assert_eq!((k.kind, u64::from(k.number())), (kind, r.int(number)), "{id}");
        r.same(id, "word", &k.word(&secret));
        let way = match k.way() {
            DoorWay::Given(n) => Way::Given { number: n },
            DoorWay::Public(n) => Way::Public { number: 1 << 30 | n },
            _ => unreachable!(),
        };
        let as_stored = match way {
            Way::Given { number } | Way::Public { number } => number,
            _ => unreachable!(),
        };
        assert_eq!(as_stored, r.number(id), "{id}: as it stands in the ops");
    }
}

#[test]
fn the_link_the_request_and_the_list_behind_the_link() {
    let r = Ref::load();
    let secret = SecretBytes::from_array(r.bytes::<32>("KEY_SECRET"));
    let key = InviteKey::read(&secret, &r.arr("1.key_word_given", "word")).unwrap();
    let words = [
        ("2.invite_tail_key", LinkWord { word: r.word("1.key_word_given", WordKind::Key), tag: key.tag(&secret) }),
        ("2.invite_tail_intro", LinkWord { word: r.word("1.intro_word_named", WordKind::Intro), tag: r.arr("1.intro_tag", "value") }),
    ];
    for (id, word) in words {
        let link = Invite { kind: InviteKind::Reusable, account_id: r.account("ACCOUNT_V"), seed: InviteSeed::from_bytes([7; 32]), expiry: 0, word: Some(word), nodes: vec![], hints: Default::default() };
        let tail = r.hex(id, "bytes");
        let enc = link.encode_link_payload().unwrap();
        assert_eq!(enc.windows(tail.len()).filter(|w| *w == tail).count(), 1, "{id}");
        assert_eq!(Invite::decode_link_payload(&enc).unwrap().word, Some(word), "{id}");
    }
    for (id, kind, word) in [("2.request_tail_key", InviteKind::Reusable, Some(words[0].1.word)), ("2.request_tail_one_time", InviteKind::SingleUse, None)] {
        let tokens = if word.is_some() { (0..INTRO_TOKENS as u8).map(|i| [i + 1; 16]).collect() } else { vec![] };
        let body = RequestBody { requester_id: r.account("ACCOUNT_B"), name: b"Tom".to_vec(), reply_key: [3; 32], access_mac: None, tokens, word };
        assert!(body.encode(kind).unwrap().ends_with(&r.hex(id, "bytes")), "{id}");
    }
    let list = MarkList::new(r.list()).unwrap();
    r.same("2.bundle_marks", "bytes", &list.encode());
    r.same("3.0x21.DoorList", "payload", &list.encode());
    assert_eq!(MarkList::decode(&list.encode()).unwrap(), list);
}

#[test]
fn what_a_session_carries() {
    let r = Ref::load();
    let n = BlockNotice { secret: SecretKey32::from_bytes(r.arr("1.s", "value")) }.encode().unwrap();
    r.same("3.0x1F.BlockNotice", "payload", &n);
    assert_eq!(BlockNotice::decode(&n).unwrap().secret.expose_secret(), &r.arr::<32>("1.s", "value"));
    for (id, marks) in [("3.0x20.Marks_1", vec![r.mark("1.mark")]), ("3.0x20.Marks_2", vec![r.mark("1.mark"), r.mark("1.mark_2")])] {
        let m = Marks::new(marks).unwrap();
        r.same(id, "payload", &m.encode());
        assert_eq!(Marks::decode(&m.encode()).unwrap(), m);
    }
}

#[test]
fn every_op_its_key_and_its_key_hash() {
    let r = Ref::load();
    let hk = SyncHashKey::from_secret(SecretBytes::from_array(r.bytes("SYNC_HASH_KEY")));
    for (id, op) in r.ops() {
        let enc = op.encode().unwrap();
        r.same(id, "op", &enc);
        r.same(id, "body", &enc[enc.len() - op.body.body_len()..]);
        let key = key_of(&op, &r.account("ACCOUNT_V")).unwrap();
        r.same(id, "key", &key);
        r.same(id, "key_hash", &hk.key_hash(op.body.kind(), &key));
        assert_eq!(SyncOp::decode(&enc).unwrap().encode().unwrap().to_vec(), enc.to_vec(), "{id}");
    }
}

#[test]
fn what_the_reference_says_to_refuse_is_refused() {
    let r = Ref::load();
    let mut n = 0;
    for (id, row) in r.rows.iter().filter(|(id, _)| id.starts_with("R.")) {
        assert!(SyncOp::decode(&unhex(&row["op"])).is_err(), "{id}: {}", row["refused"]);
        n += 1;
    }
    assert_eq!(n, 19);
    assert!(SyncOp::decode(&r.hex(TAKEN_OUT, "op")).is_err(), "a kind that no version has");
}

#[test]
fn the_backups_sections_for_blocks_and_whole_ops() {
    let r = Ref::load();
    let block = |counter, device: &str, blocked_ms, source, again| BackupBlock {
        id: OpId { counter, device_id: r.device(device) },
        account_id: r.account("ACCOUNT_B"),
        blocked_ms,
        source,
        again,
        secret: r.secret("BLOCK_S"),
    };
    let blocks = vec![block(7, "DEVICE_B", r.at() - 86_400_000, 2, true), block(r.int("COUNTER"), "DEVICE_A", r.at(), 1, false)];
    let kept = |id: &str| ["4.23", "4.24", "4.27", "4.29", "4.31"].iter().any(|k| id.starts_with(k));
    let mut ops: Vec<SyncOp> = r.ops().into_iter().filter(|(id, _)| kept(id)).map(|(_, op)| op).collect();
    ops.sort_by_key(|op| (op.body.kind(), key_of(op, &r.account("ACCOUNT_V")).unwrap()));
    assert_eq!(ops.len(), 9);
    let section_11 = ops.iter().fold(vec![11, 0, 9], |mut v, op| {
        let b = op.encode().unwrap();
        v.extend_from_slice(&(b.len() as u16).to_be_bytes());
        v.extend_from_slice(&b);
        v
    });
    let b = AccountBackupV2 {
        seq: 7,
        seq_device: r.device("DEVICE_A"),
        made_week: 2_973,
        own_aks: hp_identity::aks::generate(1, 1, 1, true, 0, &mut TestRng::seeded(1)),
        contacts: vec![],
        blocks,
        mailboxes: vec![],
        invites: vec![],
        invite_prekeys: vec![],
        settings: vec![],
        manifest_floor: 1,
        left_out: 0,
        ops,
    };
    let enc = b.encode().unwrap();
    let section_3 = r.hex("6.section_3", "bytes");
    assert!(enc.windows(section_3.len()).any(|w| w == section_3), "section 3");
    let entry = r.hex("6.backup_block", "entry");
    assert!(section_3.ends_with(&entry), "the reference's own rows agree");
    // each op has been held against its row above. The row's own hash counts the op that was taken out
    assert!(enc.windows(section_11.len()).any(|w| w == section_11), "section 11");
    let old = section_11.len() + 2 + r.hex(TAKEN_OUT, "op").len();
    assert!(r.row("6.section_11", "bytes").starts_with(&format!("len {old} ")));
    let back = AccountBackupV2::decode(&enc).unwrap();
    assert_eq!((back.blocks.len(), back.ops.len()), (2, 9));
    assert_eq!(back.encode().unwrap().to_vec(), enc.to_vec());
}
