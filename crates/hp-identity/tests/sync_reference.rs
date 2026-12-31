//! Rust ≡ Python for the lost-op repair (M5a §4.3, §4.4, §7.4): replays
//! `reference/vectors/m5a-sync.kat`, written by the independent Python reference
//! (`reference/session/sync_*.py`) from the spec and orch's rulings alone.
//!
//! - parts 1 to 3: `key_hash`, the digests, the `SyncDigest` and `SyncList` bytes (padding and
//!   paging included), built here from the same inputs;
//! - part 4: every row of §4.4's comparison table, the kind 7 order, a forced key hash collision
//!   and the 256 cut;
//! - part 6: block state in all 24 arrival orders (§4.3);
//! - part 7, scenarios about what M5c keeps (M5c layouts §4);
//! - the scenarios, each in both arrival orders: the same scenario is run on `syncsm::SyncDevice`,
//!   and every message must be the reference's, in the same order (ops by kind, key and id,
//!   Q-S6; `SyncDigest` and `SyncList` byte for byte, or by SHA3-256 above 4 096 B), with the same
//!   final digests and clocks.

use std::collections::{BTreeMap, VecDeque};

use hp_crypto::{sha3_256, SecretBytes};
use hp_identity::syncrepair::{aks_entry, build_lists, compare, kind_digest, kind_entries, lww_entry, SyncHashKey};
use hp_identity::syncsm::{Item, Kept, Op, SyncDevice, Val};
use hp_wire::sync::{block_key, came_key, ListEntry, ListStamp, OpId, SyncBody, SyncDigest, SyncOp, Way, DIGEST_KINDS};

const T0: u64 = 1_766_000_000_000;
const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;

type Dev = [u8; 16];

// -------------------------------------------------------------------------------- the KAT file

fn unhex(s: &str) -> Vec<u8> {
    assert_eq!(s.len() % 2, 0, "{s}");
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

struct Rec {
    comment: String,
    kv: Vec<(String, String)>,
}

impl Rec {
    fn has(&self, k: &str) -> bool {
        self.kv.iter().any(|(a, _)| a == k)
    }
    fn raw(&self, k: &str) -> &str {
        &self.kv.iter().find(|(a, _)| a == k).unwrap_or_else(|| panic!("no {k} in {:?}", self.comment)).1
    }
    fn hex(&self, k: &str) -> Vec<u8> {
        unhex(self.raw(k))
    }
    fn int(&self, k: &str) -> u64 {
        self.raw(k).strip_prefix("int:").unwrap().parse().unwrap()
    }
    fn text(&self, k: &str) -> String {
        self.raw(k).strip_prefix("text:").unwrap().to_string()
    }
}

fn load() -> Vec<Rec> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reference/vectors/m5a-sync.kat");
    let text = std::fs::read_to_string(path).expect("the reference's vectors").replace('\r', "");
    text.split("\n\n")
        .map(|r| {
            let mut comment = String::new();
            let mut kv = Vec::new();
            for l in r.lines() {
                if let Some(c) = l.strip_prefix("# ") {
                    comment = c.to_string();
                } else if let Some((k, v)) = l.split_once(" = ") {
                    kv.push((k.to_string(), v.to_string()));
                } else if let Some(k) = l.strip_suffix(" =") {
                    kv.push((k.to_string(), String::new()));
                }
            }
            Rec { comment, kv }
        })
        .collect()
}

/// The records of one section: from the record with `key = text:value` to the next section.
fn section<'a>(recs: &'a [Rec], key: &str, value: &str, order: Option<u64>) -> &'a [Rec] {
    let start = recs
        .iter()
        .position(|r| r.has(key) && r.text(key) == value && order.is_none_or(|o| r.int("order") == o))
        .unwrap_or_else(|| panic!("no section {key} {value}"));
    let len = recs[start + 1..].iter().position(|r| r.has("part") || r.has("scenario")).unwrap_or(recs.len() - start - 1);
    &recs[start + 1..start + 1 + len]
}

// ---------------------------------------------------------------------------- the reference's inputs

fn pat(tag: u64, n: usize) -> Vec<u8> {
    (0..n as u64).map(|i| ((tag * 37 + i * 11 + 1) % 256) as u8).collect()
}

fn arr<const N: usize>(v: &[u8]) -> [u8; N] {
    v.try_into().unwrap()
}

fn root_seed() -> [u8; 32] {
    arr(&pat(1, 32))
}

fn acct() -> [u8; 32] {
    arr(&pat(2, 32))
}

fn acc_x() -> [u8; 32] {
    arr(&x())
}

fn x() -> Vec<u8> {
    pat(3, 32)
}

fn y() -> Vec<u8> {
    pat(4, 32)
}

fn dev(n: char) -> Dev {
    let i = "ABCD".find(n).unwrap() as u8;
    let mut d = [0u8; 16];
    d[0] = 0xA0 + i;
    d[1..].copy_from_slice(&pat(10 + u64::from(i), 15));
    d
}

fn hk() -> SyncHashKey {
    SyncHashKey::derive(&SecretBytes::from_array(root_seed()))
}

fn id(counter: u64, d: char) -> OpId {
    OpId { counter, device_id: dev(d) }
}

fn entry_of(kind: u8, b: &[u8]) -> ListEntry {
    if kind == 7 {
        ListEntry {
            key_hash: arr(&b[..8]),
            stamp: ListStamp::Aks { manifest_version: u64::from_be_bytes(arr(&b[8..16])), aks_version: u64::from_be_bytes(arr(&b[16..24])) },
            device_id: arr(&b[24..40]),
        }
    } else {
        ListEntry { key_hash: arr(&b[..8]), stamp: ListStamp::Counter(u64::from_be_bytes(arr(&b[8..16]))), device_id: arr(&b[16..32]) }
    }
}

fn entries_of(kind: u8, b: &[u8]) -> Vec<ListEntry> {
    b.chunks(if kind == 7 { 40 } else { 32 }).map(|c| entry_of(kind, c)).collect()
}

fn join(es: &[ListEntry]) -> Vec<u8> {
    es.iter().flat_map(ListEntry::to_bytes).collect()
}

fn list_op(body: SyncBody) -> Vec<u8> {
    SyncOp { id: id(41, 'A'), body }.encode().unwrap().to_vec()
}

// ---------------------------------------------------------------------------- parts 1 to 4, and 6

#[test]
fn key_hash_digests_and_list_bytes_match_the_reference() {
    let recs = load();
    let hk = hk();
    // part 1
    let p = section(&recs, "part", "key_hash", None);
    assert_eq!(p[0].hex("root_seed"), root_seed());
    assert_eq!(p[0].hex("sync_hash_key"), hk.expose_secret());
    let mut n = 0;
    for r in p.iter().filter(|r| r.has("key_hash")) {
        assert_eq!(hk.key_hash(r.int("kind") as u8, &r.hex("key")).to_vec(), r.hex("key_hash"), "kind {}", r.int("kind"));
        n += 1;
    }
    assert_eq!(n, DIGEST_KINDS.len());
    let r = p.iter().find(|r| r.has("kind_a")).unwrap();
    assert_eq!(hk.key_hash(1, &x()).to_vec(), r.hex("key_hash_a"));
    assert_eq!(hk.key_hash(3, &x()).to_vec(), r.hex("key_hash_b"));
    // part 2
    let p = section(&recs, "part", "digest", None);
    let mut empty = BTreeMap::new();
    for r in p.iter().filter(|r| r.has("empty_digest")) {
        let k = r.int("kind") as u8;
        assert_eq!(kind_digest(k, &[]).to_vec(), r.hex("empty_digest"), "kind {k}");
        empty.insert(k, ());
    }
    assert_eq!(empty.len(), DIGEST_KINDS.len());
    let ents3 = kind_entries(
        3,
        [(x(), 5, 'A'), (y(), 9, 'B'), (pat(7, 32), 2, 'A'), (x(), 5, 'A')].iter().map(|(k, c, d)| lww_entry(&hk, 3, k, id(*c, *d)).unwrap()).collect(),
    )
    .unwrap();
    let r = p.iter().find(|r| r.has("entries")).unwrap();
    assert_eq!(join(&ents3), r.hex("entries"));
    assert_eq!(kind_digest(3, &ents3).to_vec(), r.hex("digest"));
    let mut digests = [[0u8; 16]; DIGEST_KINDS.len()];
    for (k, d) in DIGEST_KINDS.iter().zip(digests.iter_mut()) {
        *d = kind_digest(*k, if *k == 3 { &ents3 } else { &[] });
    }
    let d = SyncDigest { digests };
    let r = p.iter().find(|r| r.has("body")).unwrap();
    assert_eq!(d.encode(), r.hex("body"));
    assert_eq!(list_op(SyncBody::SyncDigest(d)), r.hex("op"));
    // part 3
    let p = section(&recs, "part", "list", None);
    let small: Vec<&Rec> = p.iter().filter(|r| r.has("page") && !r.has("pages")).collect();
    let e7 = aks_entry(&hk, &acct(), 3, 5, dev('B')).unwrap();
    for (r, (kind, es)) in small.iter().zip([(3u8, ents3.clone()), (7, vec![e7]), (18, vec![])]) {
        let pages = build_lists(kind, es).unwrap();
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].encode().unwrap(), r.hex("page"), "{}", r.comment);
        assert_eq!(list_op(SyncBody::SyncList(pages[0].clone())), r.hex("op"), "{}", r.comment);
    }
    let big = kind_entries(14, (0..1985u64).map(|i| {
        let mut key = pat(100 + i % 200, 15);
        key.push((i / 200) as u8);
        lww_entry(&hk, 14, &key, id(1 + i, 'A')).unwrap()
    }).collect())
    .unwrap();
    let pages = build_lists(14, big.clone()).unwrap();
    let recs3: Vec<&Rec> = p.iter().filter(|r| r.has("pages")).collect();
    assert_eq!(pages.len(), recs3.len());
    for (pg, r) in pages.iter().zip(recs3) {
        assert_eq!((u64::from(pg.page), u64::from(pg.pages), pg.entries.len() as u64), (r.int("page"), r.int("pages"), r.int("n")));
        let op = list_op(SyncBody::SyncList(pg.clone()));
        if r.has("op") {
            assert_eq!(op, r.hex("op"));
        } else {
            assert_eq!((op.len() as u64, sha3_256(&op).to_vec()), (r.int("op_len"), r.hex("op_sha3")));
        }
    }
    let r = p.iter().find(|r| r.has("entries_sha3")).unwrap();
    assert_eq!(sha3_256(&join(&big)).to_vec(), r.hex("entries_sha3"));
    assert_eq!(kind_digest(14, &big).to_vec(), r.hex("digest"));
}

#[test]
fn compare_matches_the_reference_table() {
    let recs = load();
    let p = section(&recs, "part", "compare", None);
    let mut n = 0;
    for r in p.iter().filter(|r| r.has("own")) {
        let kind = r.int("kind") as u8;
        let man: Vec<Dev> = r.hex("manifest").chunks(16).map(arr).collect();
        let c = compare(kind, &entries_of(kind, &r.hex("own")), &entries_of(kind, &r.hex("peer")), &man);
        assert_eq!(join(&c.resend), r.hex("resend"), "{}", r.comment);
        assert_eq!((u64::from(c.more), u64::from(c.they_hold_newer)), (r.int("more"), r.int("peer_newer")), "{}", r.comment);
        n += 1;
    }
    assert_eq!(n, 17);
    // 300 own entries the peer lacks
    let hk = hk();
    let r = p.iter().find(|r| r.has("own_sha3")).unwrap();
    let own = kind_entries(3, (0..300u64).map(|i| lww_entry(&hk, 3, &pat(200 + i, 32), id(1 + i, 'A')).unwrap()).collect()).unwrap();
    assert_eq!(sha3_256(&join(&own)).to_vec(), r.hex("own_sha3"));
    let c = compare(3, &own, &[], &[dev('A'), dev('B')]);
    assert_eq!(sha3_256(&join(&c.resend)).to_vec(), r.hex("resend_sha3"));
    assert_eq!((c.resend.len() as u64, u64::from(c.more), u64::from(c.they_hold_newer)), (r.int("resend_count"), r.int("more"), r.int("peer_newer")));
}

/// Part 6 of the reference (§4.3; Q-S17): blocks 5 and 7, op 9 undoing 7 and op 10 undoing 5.
/// Each `Block` has an `Unblock` naming it, so X is unblocked in all 24 orders.
#[test]
fn block_state_in_all_24_orders_matches_the_reference() {
    let recs = load();
    let p = section(&recs, "part", "block_orders", None);
    let ops: Vec<Op> = p
        .iter()
        .filter(|r| r.has("op_kind"))
        .map(|r| {
            let kind = r.int("op_kind") as u8;
            let val = if kind == 6 { Val::Undoes(OpId { counter: r.int("names_counter"), device_id: arr(&r.hex("names_device")) }) } else { Val::Opaque(b"block".to_vec()) };
            let id = OpId { counter: r.int("op_counter"), device_id: arr(&r.hex("op_device")) };
            let key = match &val {
                Val::Undoes(b) => block_key(&acc_x(), b),
                _ => block_key(&acc_x(), &id),
            };
            assert_eq!(r.hex("op_key"), key, "the Block's key, or the key of the Block it names");
            Op { kind, key: r.hex("op_key"), id, val }
        })
        .collect();
    assert_eq!(ops.len(), 4);
    let arrivals: Vec<&Rec> = p.iter().filter(|r| r.has("arrival")).collect();
    assert_eq!(arrivals.len(), 24);
    for r in arrivals {
        let mut b = SyncDevice::new(dev('B'), acct(), root_seed(), &[dev('A'), dev('B'), dev('C')], &[]);
        for c in r.text("arrival").chars() {
            let op = &ops[c.to_digit(10).unwrap() as usize];
            assert!(b.recv(op.id.device_id, &Item::Op(op.clone()), T0).unwrap().is_empty());
        }
        assert_eq!(u64::from(b.blocked(&x())), r.int("x_blocked"), "{}", r.text("arrival"));
        assert!(!b.blocked(&x()), "{}", r.text("arrival"));
    }
}

// ---------------------------------------------------------------------------------- the scenarios

enum Logged {
    Item(Item),
    Lost(Op),
}

struct Net {
    devs: Vec<SyncDevice>,
    queue: VecDeque<(Dev, Dev, Item)>,
    log: Vec<(u64, Dev, Dev, Logged)>,
    now: u64,
    /// `(from, to, op)` -> true loses an op on its way; `None` loses nothing.
    drop: Option<fn(Dev, Dev, &Op) -> bool>,
}

impl Net {
    fn new(devs: Vec<SyncDevice>) -> Self {
        Self { devs, queue: VecDeque::new(), log: Vec::new(), now: T0, drop: None }
    }

    fn at(&mut self, d: Dev) -> &mut SyncDevice {
        self.devs.iter_mut().find(|x| x.device_id == d).unwrap()
    }

    fn push(&mut self, from: Dev, outs: Vec<(Dev, Item)>) {
        for (to, it) in outs {
            self.queue.push_back((from, to, it));
        }
    }

    fn run(&mut self) {
        while let Some((from, to, it)) = self.queue.pop_front() {
            let now = self.now;
            if let (Some(lose), Item::Op(op)) = (self.drop, &it)
                && lose(from, to, op)
            {
                self.log.push((now, from, to, Logged::Lost(op.clone())));
                continue;
            }
            let outs = if self.devs.iter().any(|x| x.device_id == to) { self.at(to).recv(from, &it, now).unwrap() } else { Vec::new() };
            self.log.push((now, from, to, Logged::Item(it)));
            self.push(to, outs);
        }
    }

    fn op(&mut self, by: char, kind: u8, key: &[u8], val: Val, deliver: &str, lose: &str) -> Op {
        let now = self.now;
        let x = self.at(dev(by));
        let op = x.make(kind, key, val, now).unwrap();
        for p in x.pending.values_mut() {
            p.remove(&(kind, op.key.clone()));
        }
        for n in deliver.chars() {
            self.queue.push_back((dev(by), dev(n), Item::Op(op.clone())));
        }
        for n in lose.chars() {
            self.log.push((now, dev(by), dev(n), Logged::Lost(op.clone())));
        }
        self.run();
        op
    }

    fn link(&mut self, a: char, b: char, order: u64) {
        let (f, s) = if order == 0 { (a, b) } else { (b, a) };
        let now = self.now;
        let o = self.at(dev(f)).link_up(dev(s), now).unwrap();
        self.push(dev(f), o);
        let o = self.at(dev(s)).link_up(dev(f), now).unwrap();
        self.push(dev(s), o);
        self.run();
    }

    fn unlink(&mut self, a: char, b: char) {
        self.at(dev(a)).link_down(&dev(b));
        self.at(dev(b)).link_down(&dev(a));
    }

    fn trigger(&mut self, d: char) {
        let now = self.now;
        let o = self.at(dev(d)).trigger(now).unwrap();
        self.push(dev(d), o);
    }

    fn advance(&mut self, ms: u64) {
        self.now += ms;
        let now = self.now;
        for i in 0..self.devs.len() {
            let o = self.devs[i].tick(now).unwrap();
            let from = self.devs[i].device_id;
            self.push(from, o);
        }
        self.run();
    }

    fn digests(&self, d: char) -> SyncDigest {
        self.devs.iter().find(|x| x.device_id == dev(d)).unwrap().digests().unwrap()
    }

    fn converged(&self, names: &str) -> bool {
        let ds: Vec<SyncDigest> = names.chars().map(|n| self.digests(n)).collect();
        ds.iter().all(|d| *d == ds[0])
    }

    fn lww_val(&self, d: char, kind: u8, key: &[u8]) -> Option<Val> {
        self.devs.iter().find(|x| x.device_id == dev(d)).unwrap().lww.get(&(kind, key.to_vec())).map(|r| r.val.clone())
    }

    /// The newest `Block` of X stored on `d`.
    fn block_id(&self, d: char) -> OpId {
        let x = self.devs.iter().find(|x| x.device_id == dev(d)).unwrap();
        x.lww.iter().filter(|((k, key), _)| *k == 5 && key.starts_with(&acc_x())).map(|(_, r)| r.id).max().unwrap()
    }
}

fn devices(names: &str, manifest: &str) -> Vec<SyncDevice> {
    let man: Vec<Dev> = manifest.chars().map(dev).collect();
    names.chars().map(|n| SyncDevice::new(dev(n), acct(), root_seed(), &man, &[])).collect()
}

fn s(v: &str) -> Val {
    Val::Opaque(v.as_bytes().to_vec())
}

fn aks(set: Vec<u8>) -> Val {
    Val::Aks { manifest_version: 3, aks_version: 5, set }
}

fn sc_lost_update(_order: u64) -> (Net, &'static str) {
    let mut n = Net::new(devices("AB", "AB"));
    n.op('A', 1, &x(), s("contact X"), "B", "");
    n.op('A', 3, &x(), s("nickname 1"), "", "B");
    n.op('B', 18, &dev('B'), s("label phone"), "", "A");
    n.link('A', 'B', _order);
    assert_eq!(n.lww_val('B', 3, &x()), Some(s("nickname 1")));
    assert_eq!(n.lww_val('A', 18, &dev('B')), Some(s("label phone")));
    (n, "AB")
}

fn sc_unblock_after_revoke(order: u64) -> (Net, &'static str) {
    let mut n = Net::new(devices("ABD", "ABD"));
    n.op('D', 5, &x(), s("block (D)"), "A", "B");
    let blk = n.block_id('A');
    n.op('A', 6, &x(), Val::Undoes(blk), "", "BD");
    for d in ['A', 'B'] {
        n.at(dev(d)).revoke_device(&dev('D'));
    }
    n.link('A', 'B', order);
    assert!(!n.at(dev('B')).blocked(&x()) && !n.at(dev('A')).blocked(&x()));
    n.queue.push_back((dev('D'), dev('B'), Item::Op(Op { kind: 5, key: block_key(&acc_x(), &id(99, 'D')).to_vec(), id: id(99, 'D'), val: s("late block (D)") })));
    n.run();
    assert!(!n.at(dev('B')).blocked(&x()));
    (n, "AB")
}

fn sc_block_newer_than_unblock(order: u64) -> (Net, &'static str) {
    let mut n = Net::new(devices("ABC", "ABC"));
    let lose5 = if order == 0 { "B" } else { "" };
    let first = if lose5.is_empty() { "CB" } else { "C" };
    n.op('A', 5, &x(), s("block (A)"), first, lose5);
    let b5 = n.block_id('A');
    n.op('A', 6, &x(), Val::Undoes(b5), first, lose5);
    n.op('C', 5, &x(), s("block (C)"), if lose5.is_empty() { "A" } else { "AB" }, if lose5.is_empty() { "B" } else { "" });
    n.link('A', 'B', 0);
    for d in ['A', 'B', 'C'] {
        assert!(n.at(dev(d)).blocked(&x()), "{d}");
    }
    (n, "AB")
}

fn tie_winner(sa: &[u8], sb: &[u8]) -> Vec<u8> {
    if hp_crypto::hash(sa) < hp_crypto::hash(sb) { sa.to_vec() } else { sb.to_vec() }
}

fn sc_aks_tie(order: u64) -> (Net, &'static str) {
    let mut n = Net::new(devices("AB", "AB"));
    n.op('A', 1, &x(), s("contact X"), "B", "");
    let (sa, sb) = (pat(50, 318), pat(51, 318));
    n.op('A', 7, &acct(), aks(sa.clone()), "", "B");
    n.op('B', 7, &acct(), aks(sb.clone()), "", "A");
    n.link('A', 'B', order);
    let w = tie_winner(&sa, &sb);
    assert_eq!(n.lww_val('A', 7, &acct()), Some(aks(w.clone())));
    assert_eq!(n.lww_val('B', 7, &acct()), Some(aks(w)));
    (n, "AB")
}

fn sc_orphan_update(order: u64) -> (Net, &'static str) {
    assert!(dev('B') > dev('A'));
    let mut n = Net::new(devices("AB", "AB"));
    n.op('A', 1, &x(), s("contact X"), "B", "");
    n.op('A', 18, &dev('A'), s("label"), "B", "");
    n.op('B', 3, &x(), s("nickname (B)"), "", "A");
    n.op('A', 4, &x(), s("removed (A)"), "", "B");
    n.link('A', 'B', order);
    for d in ['A', 'B'] {
        assert!(!n.at(dev(d)).lww.keys().any(|(k, key)| [1, 2, 3].contains(k) && key[..32] == x()[..]), "{d}");
    }
    (n, "AB")
}

fn sc_aks_tie_one_side(order: u64) -> (Net, &'static str) {
    let mut n = Net::new(devices("AB", "AB"));
    n.op('A', 1, &x(), s("contact X"), "B", "");
    n.link('A', 'B', 0);
    n.advance(2 * HOUR);
    let (sa, sb) = (pat(50, 318), pat(51, 318));
    n.op('A', 7, &acct(), aks(sa.clone()), "", "B");
    n.op('B', 7, &acct(), aks(sb.clone()), "", "A");
    n.advance(DAY);
    n.trigger(if order == 0 { 'A' } else { 'B' });
    n.run();
    let w = tie_winner(&sa, &sb);
    assert_eq!(n.lww_val('A', 7, &acct()), Some(aks(w.clone())));
    assert_eq!(n.lww_val('B', 7, &acct()), Some(aks(w)));
    (n, "AB")
}

fn sc_off_91_days(order: u64) -> (Net, &'static str) {
    let mut n = Net::new(devices("AB", "AB"));
    n.op('A', 1, &x(), s("contact X"), "B", "");
    n.op('A', 3, &x(), s("nickname"), "B", "");
    n.op('A', 4, &x(), s("removed"), "", "B");
    n.advance(91 * DAY);
    assert!(!n.at(dev('A')).gone.is_empty() && n.lww_val('A', 4, &x()).is_none());
    n.trigger('B');
    n.link('A', 'B', order);
    assert!(n.lww_val('B', 1, &x()).is_none() && n.lww_val('B', 4, &x()).is_some());
    (n, "AB")
}

fn sc_quiet(order: u64) -> (Net, &'static str) {
    let mut n = Net::new(devices("AB", "AB"));
    n.op('A', 1, &x(), s("contact X"), "", "B");
    n.op('A', 4, &x(), s("removed"), "", "B");
    n.op('A', 18, &dev('A'), s("label"), "B", "");
    n.advance(91 * DAY);
    n.link('A', 'B', order);
    n.unlink('A', 'B');
    n.advance(HOUR);
    n.link('A', 'B', order);
    n.advance(DAY);
    n.trigger('A');
    n.trigger('B');
    n.run();
    n.advance(HOUR);
    n.unlink('A', 'B');
    n.link('A', 'B', order);
    n.op('B', 4, &y(), s("removed (B)"), "", "A");
    n.advance(HOUR);
    n.unlink('A', 'B');
    n.link('A', 'B', order);
    let (da, db) = (n.digests('A'), n.digests('B'));
    for (i, k) in DIGEST_KINDS.iter().enumerate() {
        assert_eq!(da.digests[i] == db.digests[i], *k != 4, "kind {k}");
    }
    (n, "AB")
}

fn sc_paging_and_cut(order: u64) -> (Net, &'static str) {
    let mut n = Net::new(devices("AB", "AB"));
    for i in 0..2100u64 {
        let mut key = pat(300 + i % 250, 15);
        key.push((i / 250) as u8);
        n.op('A', 14, &key, Val::Opaque(format!("timer {i}").into_bytes()), "", "B");
    }
    n.link('A', 'B', order);
    let mut rounds = 0;
    while !n.converged("AB") && rounds < 20 {
        n.advance(HOUR);
        rounds += 1;
    }
    assert_eq!(n.at(dev('B')).lww.keys().filter(|(k, _)| *k == 14).count(), 2100);
    (n, "AB")
}

/// §4.4, an `Unblock` row stores the id it names, on the `sync_pending` path: A blocks X and
/// unblocks it; before the `Unblock` leaves for C, B blocks X again. The pending `Unblock` is
/// rebuilt naming A's `Block`, never B's, so X stays blocked on C. Order 0: C has B's `Block` before
/// A's link to C; order 1: B's `Block` is lost to C, and A's round re-sends it.
fn sc_pending_unblock_target(order: u64) -> (Net, &'static str) {
    let mut n = Net::new(devices("ABC", "ABC"));
    n.op('A', 1, &x(), s("contact X"), "BC", "");
    let blk_a = n.op('A', 5, &x(), s("block (A)"), "BC", "").id;
    let now = n.now;
    let unb = n.at(dev('A')).make(6, &x(), Val::Undoes(blk_a), now).unwrap();
    n.at(dev('A')).pending.get_mut(&dev('B')).unwrap().remove(&(6, unb.key.clone()));
    n.queue.push_back((dev('A'), dev('B'), Item::Op(unb.clone())));
    n.run();
    let (to_c, lose_c) = if order == 0 { ("AC", "") } else { ("A", "C") };
    n.op('B', 5, &x(), s("block (B)"), to_c, lose_c);
    assert!(n.at(dev('A')).pending[&dev('C')].contains(&(6, unb.key.clone())));
    assert_eq!(n.at(dev('A')).block_state(&x()).live().map(|b| b.device_id).collect::<Vec<_>>(), vec![dev('B')]);
    n.link('A', 'C', 0);
    let sent: Vec<Op> = n.log.iter().filter_map(|(_, f, t, l)| match l {
        Logged::Item(Item::Op(op)) if *f == dev('A') && *t == dev('C') => Some(op.clone()),
        _ => None,
    }).collect();
    assert_eq!(sent.iter().rfind(|op| op.kind == 6).map(|op| op.val.clone()), Some(Val::Undoes(blk_a)), "the rebuilt Unblock names the stored target");
    if order == 1 {
        assert!(sent.iter().any(|op| op.kind == 5 && op.id.device_id == dev('B')), "A re-sends B's Block to C in the same round");
    }
    for d in ['A', 'B', 'C'] {
        assert!(n.at(dev(d)).blocked(&x()), "{d}");
    }
    for (p, q) in [('A', 'B'), ('A', 'C'), ('B', 'C')] {
        n.unlink(p, q);
    }
    n.advance(HOUR);
    n.link('A', 'B', 0);
    n.link('A', 'C', 0);
    n.link('B', 'C', 0);
    (n, "ABC")
}

/// Q-6d-3: an `AksUpdate` whose maker is revoked is refused, even with no kind 7 row stored. D made
/// a set with the higher pair before its revocation; B, with no kind 7 row, gets D's op and A's
/// over A's session. Order 0: D's first, refused, no row; order 1: A's first. B keeps A's set.
fn sc_aks_revoked_maker(order: u64) -> (Net, &'static str) {
    let mut n = Net::new(devices("ABD", "ABD"));
    let now = n.now;
    let op_d = n.at(dev('D')).make(7, &acct(), Val::Aks { manifest_version: 9, aks_version: 9, set: pat(60, 318) }, now).unwrap();
    for d in ['A', 'B'] {
        n.at(dev(d)).revoke_device(&dev('D'));
    }
    let op_a = n.op('A', 7, &acct(), aks(pat(61, 318)), "", "B");
    assert!(n.lww_val('B', 7, &acct()).is_none());
    let (first, second) = if order == 0 { (op_d, op_a.clone()) } else { (op_a.clone(), op_d) };
    n.queue.push_back((dev('A'), dev('B'), Item::Op(first)));
    n.run();
    let after_first = n.at(dev('B')).lww.get(&(7, acct().to_vec())).map(|r| r.id);
    assert_eq!(after_first, (order == 1).then_some(op_a.id), "a revoked maker's set is refused with no row stored");
    n.queue.push_back((dev('A'), dev('B'), Item::Op(second)));
    n.run();
    assert_eq!(n.at(dev('B')).lww.get(&(7, acct().to_vec())).map(|r| (r.id, r.val.clone())), Some((op_a.id, op_a.val.clone())));
    n.link('A', 'B', 0);
    (n, "AB")
}

/// Q-S17: B blocks Y and unblocks it, naming its own `Block`; A blocks Y with a smaller id. A's
/// `Block` is named by no `Unblock`, so Y ends blocked everywhere. Order 0: C has B's pair first,
/// and A's `Block` comes by repair; order 1: C has A's `Block` first, and B's pair by repair.
fn sc_older_block_survives(order: u64) -> (Net, &'static str) {
    let mut n = Net::new(devices("ABC", "ABC"));
    let (c_first, c_late) = if order == 0 { ("C", "") } else { ("", "C") };
    let blk_a = n.op('A', 5, &y(), s("block (A)"), c_late, &format!("B{c_first}")).id;
    let blk_b = n.op('B', 5, &y(), s("block (B)"), c_first, &format!("A{c_late}")).id;
    assert!(blk_a < blk_b, "A's Block has the smaller (counter, device_id)");
    n.op('B', 6, &y(), Val::Undoes(blk_b), c_first, &format!("A{c_late}"));
    assert_eq!(n.at(dev('C')).blocked(&y()), order == 1);
    assert!(!n.at(dev('B')).blocked(&y()));
    n.link('A', 'B', 0);
    n.link('A', 'C', 0);
    n.link('B', 'C', 0);
    for d in ['A', 'B', 'C'] {
        let x = n.at(dev(d));
        assert!(x.blocked(&y()), "{d}");
        assert_eq!(x.block_state(&y()).live().copied().collect::<Vec<_>>(), vec![blk_a], "{d}");
    }
    (n, "ABC")
}

/// Q-S19: A blocks X (B and C get it) and unblocks it; the `Unblock` is lost to both, and storing
/// it marked it for B and for C. 91 days later the pair is past `SYNC_TOMBSTONE` but marked, so it
/// stays whole; repair re-sends the `Unblock`, and X is unblocked everywhere. A digest from each
/// whose kind 6 equals A's clears that peer's mark; with none left, A's pair moves to `sync_gone`.
/// Order 0: A meets B first; order 1: C first.
fn sc_unblock_waits_for_match(order: u64) -> (Net, &'static str) {
    let mut n = Net::new(devices("ABC", "ABC"));
    let blk = n.op('A', 5, &x(), s("block (A)"), "BC", "").id;
    let unb = n.op('A', 6, &x(), Val::Undoes(blk), "", "BC");
    let marked = |n: &mut Net| -> String {
        let a = n.at(dev('A'));
        "ABC".chars().filter(|d| a.marks.get(&dev(*d)).is_some_and(|m| m.contains(&unb.key))).collect()
    };
    n.advance(91 * DAY);
    assert!(n.lww_val('A', 6, &unb.key).is_some() && n.lww_val('A', 5, &unb.key).is_some(), "past 90 days, kept whole: marks left");
    assert_eq!(marked(&mut n), "BC");
    assert!(n.at(dev('B')).blocked(&x()) && n.at(dev('C')).blocked(&x()) && !n.at(dev('A')).blocked(&x()));
    let (first, second) = if order == 0 { ('B', 'C') } else { ('C', 'B') };
    n.link('A', first, 0);
    n.link('A', second, 0);
    for d in ['A', 'B', 'C'] {
        assert!(!n.at(dev(d)).blocked(&x()), "{d}");
    }
    assert_eq!(marked(&mut n), "BC", "the digests before the repair did not match kind 6");
    n.unlink('A', 'B');
    n.unlink('A', 'C');
    n.advance(2 * HOUR);
    n.link('A', first, 0);
    assert_eq!(marked(&mut n), second.to_string(), "one peer's mark cleared; the other's left");
    n.link('A', second, 0);
    n.advance(HOUR);
    assert!(n.lww_val('A', 6, &unb.key).is_none() && n.lww_val('A', 5, &unb.key).is_none(), "both matched: A's pair shrinks");
    assert!(n.lww_val('B', 6, &unb.key).is_some() && n.lww_val('C', 6, &unb.key).is_some(), "B and C keep theirs for 90 days from their own copy");
    (n, "ABC")
}

/// Q-S20 as changed (orch, 2026-12-17): B blocks X, delivered to A and lost to C; A unblocks it,
/// delivered to B and C. Every re-sent `Block` to C is lost too, so C holds only the `Unblock`,
/// while every kind 6 digest matches and clears the marks. 91 days later A and B have gone pairs
/// and C a lone gone `Unblock`. A held copy of B's `Block` then reaches C, which stores it as a
/// gone kind 5 row and sends the `Unblock` back, so the kind 5 digests agree. Order 0: the copy
/// comes from B; order 1: from A.
fn sc_late_block_after_shrink(order: u64) -> (Net, &'static str) {
    let mut n = Net::new(devices("ABC", "ABC"));
    let held = n.op('B', 5, &x(), s("block (B)"), "A", "C");
    n.op('A', 6, &x(), Val::Undoes(held.id), "BC", "");
    n.drop = Some(|_, to, op| to == dev('C') && op.kind == 5);
    n.link('A', 'C', 0);
    n.link('B', 'C', 0);
    n.drop = None;
    n.link('A', 'B', 0);
    for d in ['A', 'B', 'C'] {
        assert!(!n.at(dev(d)).marks.values().any(|m| m.contains(&held.key)), "{d}: every kind 6 digest matched");
    }
    assert!(n.lww_val('C', 5, &held.key).is_none(), "C never got the Block");
    for (a, b) in [('A', 'B'), ('A', 'C'), ('B', 'C')] {
        n.unlink(a, b);
    }
    n.advance(91 * DAY);
    let kinds = |n: &mut Net, d: char| -> Vec<u8> {
        let mut v: Vec<u8> = n.at(dev(d)).gone.iter().map(|g| g.0).collect();
        v.sort_unstable();
        v
    };
    for d in ['A', 'B', 'C'] {
        assert!(n.at(dev(d)).lww.is_empty(), "{d}");
    }
    assert_eq!((kinds(&mut n, 'A'), kinds(&mut n, 'B'), kinds(&mut n, 'C')), (vec![5, 6], vec![5, 6], vec![6]));
    assert_ne!(n.digests('C').get(5), n.digests('A').get(5));
    let src = if order == 0 { 'B' } else { 'A' };
    n.queue.push_back((dev(src), dev('C'), Item::Op(held)));
    n.run();
    assert_eq!(kinds(&mut n, 'C'), vec![5, 6], "C keeps the late Block as a gone kind 5 row");
    assert_eq!(n.digests('C').get(5), n.digests('A').get(5));
    for d in ['A', 'B', 'C'] {
        assert!(!n.at(dev(d)).blocked(&x()), "{d}");
    }
    (n, "ABC")
}

// ---- part 7: M5c's storage rules (M5c layouts §4)

/// The tag of the user's personal link.
fn personal() -> Vec<u8> {
    pat(12, 8)
}

/// The key of a `Came`: by the link's copy `number`, or by a friend (way 4).
fn came(who: &[u8], at_ms: u64, way: Way) -> Vec<u8> {
    came_key(&arr(who), at_ms, &way).to_vec()
}

fn have(n: &Net, names: &str, kind: u8, key: &[u8]) -> Vec<bool> {
    names.chars().map(|d| n.devs.iter().find(|x| x.device_id == dev(d)).unwrap().lww.contains_key(&(kind, key.to_vec()))).collect()
}

fn unlink_all(n: &mut Net) {
    for (a, b) in [('A', 'B'), ('A', 'C'), ('B', 'C')] {
        n.unlink(a, b);
    }
}

/// X comes by a given key on A; A removes X (lost to C); B lets X in again by a one-time link (no
/// `Came`) and blocks it; A unblocks. The `Came` stays on all three throughout.
fn sc_m5c_came_outlives(order: u64) -> (Net, &'static str) {
    let mut n = Net::new(devices("ABC", "ABC"));
    n.op('A', 1, &x(), s("contact X"), "BC", "");
    let k = came(&x(), n.now, Way::Given { number: 5 });
    n.op('A', 23, &k, s("came"), "BC", "");
    n.op('A', 4, &x(), s("removed"), "B", "C");
    assert_eq!(have(&n, "ABC", 23, &k), [true; 3], "the removal leaves the Came");
    n.link(if order == 0 { 'B' } else { 'A' }, 'C', 0);
    assert_eq!((have(&n, "C", 4, &x()), have(&n, "ABC", 23, &k)), (vec![true], vec![true; 3]));
    n.advance(HOUR);
    n.op('B', 1, &x(), s("contact X again"), "AC", "");
    n.op('B', 5, &x(), s("block (B)"), "AC", "");
    assert_eq!(have(&n, "ABC", 23, &k), [true; 3]);
    let undone = n.block_id('A');
    n.op('A', 6, &x(), Val::Undoes(undone), "BC", "");
    for d in ['A', 'B', 'C'] {
        assert!(!n.at(dev(d)).blocked(&x()));
    }
    assert_eq!(have(&n, "ABC", 23, &k), [true; 3]);
    (n, "ABC")
}

/// X comes by its given key and is removed (lost to C until repair). 91 days later only the key keeps
/// the `Came`, and it stays until the user gives the link up.
fn sc_m5c_came_kept_by_key(order: u64) -> (Net, &'static str) {
    let mut n = Net::new(devices("ABC", "ABC"));
    n.op('A', 8, &personal(), Val::Personal, "BC", "");
    n.op('A', 1, &x(), s("contact X"), "BC", "");
    let k = came(&x(), n.now, Way::Given { number: 5 });
    n.op('A', 23, &k, s("came"), "BC", "");
    n.op('A', 4, &x(), s("removed"), "B", "C");
    n.link(if order == 0 { 'A' } else { 'B' }, 'C', 0);
    unlink_all(&mut n);
    n.advance(91 * DAY);
    assert_eq!((have(&n, "ABC", 4, &x()), have(&n, "ABC", 23, &k)), (vec![false; 3], vec![true; 3]));
    for d in ['A', 'B', 'C'] {
        assert_eq!(n.at(dev(d)).kept(23, &k), Some(Kept::Key));
    }
    n.op('A', 11, &personal(), s("given up"), "BC", "");
    assert_eq!(have(&n, "ABC", 23, &k), [false; 3], "no personal link: nothing keeps it");
    (n, "ABC")
}

/// The `ContactAdded` is lost to C and the `Came` reaches it: C keeps no row, and the repair sends kind
/// 1 before kind 23, so C has both after one round.
fn sc_m5c_came_before_contact(order: u64) -> (Net, &'static str) {
    let mut n = Net::new(devices("ABC", "ABC"));
    n.op('A', 1, &x(), s("contact X"), "B", "C");
    let k = came(&x(), n.now, Way::Friend { friend: arr(&y()), day: 0, n: 0, named: false });
    n.op('A', 23, &k, s("came"), "BC", "");
    assert_eq!(have(&n, "ABC", 23, &k), [true, true, false]);
    n.link(if order == 0 { 'B' } else { 'A' }, 'C', 0);
    assert_eq!((have(&n, "ABC", 23, &k), have(&n, "C", 1, &x())), (vec![true; 3], vec![true]));
    (n, "ABC")
}

/// A hears that a block of this user is over, which is lost to C; C hears the notice late and writes "it
/// stands" with a higher id. Only the end is left anywhere.
fn sc_m5c_blocked_by_end(order: u64) -> (Net, &'static str) {
    let mut n = Net::new(devices("ABC", "ABC"));
    let of = |state: u8| [&pat(11, 32)[..], &pat(13, 8), &[state]].concat();
    n.op('A', 31, &of(2), s(""), "B", "C");
    n.advance(HOUR);
    n.op('C', 31, &of(1), s(""), "", "AB");
    assert_eq!(have(&n, "C", 31, &of(1)), [true]);
    n.link('C', if order == 0 { 'A' } else { 'B' }, 0);
    unlink_all(&mut n);
    n.advance(2 * HOUR);
    n.link('A', 'B', 0);
    n.link('B', 'C', 0);
    n.link('A', 'C', 0);
    assert_eq!((have(&n, "ABC", 31, &of(1)), have(&n, "ABC", 31, &of(2))), (vec![false; 3], vec![true; 3]));
    (n, "ABC")
}

/// B answers X (lost to A); A removes X with a higher id, which takes B's `Answered` with it.
fn sc_m5c_answered_with_removal(order: u64) -> (Net, &'static str) {
    let mut n = Net::new(devices("AB", "AB"));
    n.op('A', 1, &x(), s("contact X"), "B", "");
    n.op('B', 25, &x(), s(""), "", "A");
    n.op('A', 4, &x(), s("removed"), "B", "");
    assert_eq!(have(&n, "AB", 25, &x()), [false; 2]);
    n.link('A', 'B', order);
    assert_eq!((have(&n, "AB", 25, &x()), have(&n, "AB", 4, &x())), (vec![false; 2], vec![true; 2]));
    (n, "AB")
}

/// `CAME_KEPT_MAX` cut to 2: three come by a key and are removed, and after 91 days the two newest stay.
/// Order 1: the last one is lost to C, which keeps the first until the repair brings it.
fn sc_m5c_came_cut(order: u64) -> (Net, &'static str) {
    let mut n = Net::new(devices("ABC", "ABC"));
    for d in &mut n.devs {
        d.came_kept_max = 2;
    }
    n.op('A', 8, &personal(), Val::Personal, "BC", "");
    let mut keys = Vec::new();
    for (i, who) in [x(), y(), pat(10, 32)].iter().enumerate() {
        n.op('A', 1, who, s("contact"), "BC", "");
        let k = came(who, n.now, if i == 1 { Way::Public { number: 7 } } else { Way::Given { number: 7 } });
        let (to, lost) = if order == 1 && i == 2 { ("B", "C") } else { ("BC", "") };
        n.op('A', 23, &k, s("came"), to, lost);
        n.op('A', 4, who, s("removed"), "BC", "");
        n.advance(HOUR);
        keys.push(k);
    }
    n.advance(91 * DAY);
    if order == 1 {
        assert_eq!((have(&n, "C", 23, &keys[0]), have(&n, "C", 23, &keys[2])), (vec![true], vec![false]));
    }
    n.link('A', 'B', 0);
    n.link('B', 'C', 0);
    n.link('A', 'C', 0);
    for (k, want) in keys.iter().zip([false, true, true]) {
        assert_eq!(have(&n, "ABC", 23, k), [want; 3]);
    }
    (n, "ABC")
}

/// Two change the list behind the link at once: the higher id wins. `LinkShared` and `DoorOpened` are
/// rows of their own.
fn sc_m5c_door_list(order: u64) -> (Net, &'static str) {
    let mut n = Net::new(devices("AB", "AB"));
    n.op('A', 29, &[0], s("list of A"), "", "B");
    n.op('B', 29, &[0], s("list of B"), "", "A");
    n.op('A', 26, &0x123u32.to_be_bytes(), s("shared by WhatsApp"), "", "B");
    let opened = [&[0; 32][..], &T0.to_be_bytes()].concat();
    n.op('B', 27, &opened, s(""), "", "A");
    n.link('A', 'B', order);
    assert_eq!((n.lww_val('A', 29, &[0]), n.lww_val('B', 29, &[0])), (Some(s("list of B")), Some(s("list of B"))));
    assert_eq!((have(&n, "B", 26, &0x123u32.to_be_bytes()), have(&n, "A", 27, &opened)), (vec![true], vec![true]));
    (n, "AB")
}

fn name(d: &Dev) -> String {
    ["A", "B", "C", "D"].iter().find(|n| dev(n.chars().next().unwrap()) == *d).map_or_else(|| d.iter().take(4).map(|b| format!("{b:02x}")).collect(), |n| n.to_string())
}

fn check_scenario(recs: &[Rec], scenario: &str, build: fn(u64) -> (Net, &'static str)) {
    let mut finals = Vec::new();
    for order in [0u64, 1] {
        let (net, parties) = build(order);
        let want = section(recs, "scenario", scenario, Some(order));
        let steps: Vec<&Rec> = want.iter().filter(|r| r.has("step")).collect();
        assert_eq!(net.log.len(), steps.len(), "{scenario} order {order}: messages");
        for (i, ((t, from, to, got), r)) in net.log.iter().zip(steps).enumerate() {
            let at = format!("{scenario} order {order} step {i}");
            assert_eq!(r.int("step"), i as u64, "{at}");
            assert_eq!((t - T0, name(from), name(to)), (r.int("t_ms"), r.text("frm"), r.text("to")), "{at}");
            match got {
                Logged::Item(Item::Bytes(b)) if r.has("message") => assert_eq!(*b, r.hex("message"), "{at}"),
                Logged::Item(Item::Bytes(b)) => assert_eq!((b.len() as u64, sha3_256(b).to_vec()), (r.int("message_len"), r.hex("message_sha3")), "{at}"),
                Logged::Item(Item::Op(op)) | Logged::Lost(op) => {
                    let lost = matches!(got, Logged::Lost(_));
                    assert_eq!(
                        (u64::from(op.kind), op.key.clone(), op.id.counter, op.id.device_id.to_vec(), u64::from(lost)),
                        (r.int("op_kind"), r.hex("op_key"), r.int("op_counter"), r.hex("op_device"), r.int("lost")),
                        "{at}"
                    );
                }
            }
        }
        let mut fin = Vec::new();
        for p in parties.chars() {
            let d = net.digests(p);
            let mine: Vec<&Rec> = want.iter().filter(|r| r.has("final_kind") && r.text("party") == p.to_string()).collect();
            assert_eq!(mine.len(), DIGEST_KINDS.len());
            for r in mine {
                assert_eq!(d.get(r.int("final_kind") as u8).unwrap().to_vec(), r.hex("final_digest"), "{scenario} order {order} {p} kind {}", r.int("final_kind"));
            }
            let c = want.iter().find(|r| r.has("final_clock") && r.text("party") == p.to_string()).unwrap();
            assert_eq!(net.devs.iter().find(|x| x.device_id == dev(p)).unwrap().clock.counter(), c.int("final_clock"), "{scenario} {p} clock");
            fin.push(d);
        }
        finals.push(fin);
    }
    assert_eq!(finals[0], finals[1], "{scenario}: both orders end alike");
}

type Scenario = (&'static str, fn(u64) -> (Net, &'static str));

const SCENARIOS: [Scenario; 21] = [
    ("lost_update", sc_lost_update),
    ("unblock_after_revoke", sc_unblock_after_revoke),
    ("block_newer_than_unblock", sc_block_newer_than_unblock),
    ("aks_tie", sc_aks_tie),
    ("pending_unblock_target", sc_pending_unblock_target),
    ("orphan_update", sc_orphan_update),
    ("aks_tie_one_side", sc_aks_tie_one_side),
    ("off_91_days", sc_off_91_days),
    ("quiet_after_no_change", sc_quiet),
    ("paging_and_cut", sc_paging_and_cut),
    ("aks_revoked_maker", sc_aks_revoked_maker),
    ("older_block_survives", sc_older_block_survives),
    ("unblock_waits_for_match", sc_unblock_waits_for_match),
    ("late_block_after_shrink", sc_late_block_after_shrink),
    ("m5c_came_outlives", sc_m5c_came_outlives),
    ("m5c_came_kept_by_key", sc_m5c_came_kept_by_key),
    ("m5c_came_before_contact", sc_m5c_came_before_contact),
    ("m5c_blocked_by_end", sc_m5c_blocked_by_end),
    ("m5c_answered_with_removal", sc_m5c_answered_with_removal),
    ("m5c_came_cut", sc_m5c_came_cut),
    ("m5c_door_list", sc_m5c_door_list),
];

#[test]
fn scenarios_match_the_reference_message_for_message() {
    let recs = load();
    for (name, build) in SCENARIOS {
        check_scenario(&recs, name, build);
    }
}

/// Every scenario of the `.kat` is replayed here: a scenario the reference adds cannot be missed.
#[test]
fn every_scenario_of_the_reference_is_replayed() {
    let mut in_kat: Vec<String> = load().iter().filter(|r| r.has("scenario")).map(|r| r.text("scenario")).collect();
    in_kat.dedup();
    let replayed: Vec<String> = SCENARIOS.iter().map(|(n, _)| n.to_string()).collect();
    assert_eq!(in_kat, replayed);
}

// ------------------------------------------------------------- beyond the reference's scenarios

/// §4.4, the special kinds (the Stand-in's review, orch 7788362695): A blocks X (op 5) and
/// unblocks (op 6, naming 5); before op 6 leaves for C, B blocks X again (op 7). A rebuilt
/// `Unblock` names the stored `undoes`, never the `Block` stored at its key now, so C keeps X
/// blocked: on the `sync_pending` path and on the repair path, in both orders of arrival at C.
#[test]
fn a_rebuilt_unblock_names_what_the_user_undid() {
    for repair in [false, true] {
        for order in [0u64, 1] {
            let mut n = Net::new(devices("ABC", "ABC"));
            n.op('A', 5, &x(), s("block (A)"), "BC", "");
            let b5 = n.block_id('A');
            // op 6 waits for C (sync_pending), or is lost on its way (repair)
            let now = n.now;
            let u = n.at(dev('A')).make(6, &x(), Val::Undoes(b5), now).unwrap();
            assert_eq!(n.at(dev('A')).pending[&dev('C')].iter().filter(|(k, _)| *k == 6).count(), 1);
            if repair {
                n.at(dev('A')).pending.clear();
                n.log.push((n.now, dev('A'), dev('C'), Logged::Lost(u.clone())));
            }
            let late_block = |n: &mut Net| {
                n.op('B', 5, &x(), s("block (B)"), "AC", "");
            };
            if order == 0 {
                late_block(&mut n);
                n.link('A', 'C', 0);
            } else {
                n.link('A', 'C', 0);
                late_block(&mut n);
            }
            if repair {
                n.advance(DAY);
                n.trigger('A');
                n.run();
            }
            let sent: Vec<&Op> = n.log.iter().filter_map(|(_, f, t, l)| match l {
                Logged::Item(Item::Op(op)) if *f == dev('A') && *t == dev('C') && op.kind == 6 => Some(op),
                _ => None,
            }).collect();
            assert!(!sent.is_empty(), "repair {repair} order {order}: the Unblock reached C");
            for op in sent {
                assert_eq!((op.id, &op.val), (u.id, &Val::Undoes(b5)), "repair {repair} order {order}: rebuilt with its id and the stored undoes");
            }
            for d in ['A', 'B', 'C'] {
                assert!(n.at(dev(d)).blocked(&x()), "repair {repair} order {order}: {d} keeps the newer block");
            }
            assert!(n.converged("AC") || !repair, "repair {repair} order {order}: A and C converge");
        }
    }
}

/// §4.4, "What an op needs" and the order: an op dropped for a missing contact or invite leaves
/// no `sync_lww` row, so the digests differ and a round brings it again; waiting ops leave in
/// ascending kind order, so a `ContactAdded` goes before its `ContactPrekey`.
#[test]
fn an_op_before_what_it_needs_leaves_no_row_and_waiting_ops_go_in_kind_order() {
    let mut n = Net::new(devices("AB", "AB"));
    let mut key2 = x();
    key2.extend_from_slice(&dev('C'));
    n.op('A', 1, &x(), s("contact X"), "", "B");
    n.op('A', 2, &key2, s("prekey"), "B", "");
    n.op('A', 10, &[pat(5, 8), 7u32.to_be_bytes().to_vec()].concat(), s("invite prekey"), "B", "");
    assert!(n.at(dev('B')).lww.is_empty(), "no row for an op whose contact or invite is missing");
    assert_ne!(n.digests('A'), n.digests('B'));
    n.link('A', 'B', 0);
    assert!(n.converged("AB"));
    assert!(n.lww_val('B', 2, &key2).is_some());
    // the pending path: made out of kind order, the waiting ops leave in kind order, then by key
    let mut n = Net::new(devices("AB", "AB"));
    let now = n.now;
    let ik = [pat(5, 8), 7u32.to_be_bytes().to_vec()].concat();
    for (k, key) in [(8u8, pat(5, 8)), (1, x()), (10, ik), (2, key2.clone()), (1, y())] {
        n.at(dev('A')).make(k, &key, s("v"), now).unwrap();
    }
    n.link('A', 'B', 0);
    let sent: Vec<(u8, Vec<u8>)> = n.log.iter().filter_map(|(_, f, _, l)| match l {
        Logged::Item(Item::Op(op)) if *f == dev('A') => Some((op.kind, op.key.clone())),
        _ => None,
    }).collect();
    let mut want = sent.clone();
    want.sort();
    assert_eq!(sent.iter().map(|(k, _)| *k).collect::<Vec<_>>(), vec![1, 1, 2, 8, 10]);
    assert_eq!(sent, want);
    assert!(n.converged("AB"));
}

/// Q-S8: a device that drops ops of one key against its `sync_gone` row sends the removal back
/// once per round, however many ops of that key come; a new round may send it again.
#[test]
fn a_removal_is_sent_back_once_per_key_per_round() {
    let mut n = Net::new(devices("AB", "AB"));
    n.op('A', 1, &x(), s("contact X"), "B", "");
    n.op('A', 3, &x(), s("nickname"), "B", "");
    n.op('A', 4, &x(), s("removed"), "", "B");
    n.advance(91 * DAY);
    let backs = |n: &Net| n.log.iter().filter(|(_, f, _, l)| *f == dev('A') && matches!(l, Logged::Item(Item::Op(op)) if op.kind == 4)).count();
    // B's two ops of X (ContactAdded, ContactUpdate) reach A without a round
    for k in [1u8, 3] {
        let row = n.at(dev('B')).lww[&(k, x())].clone();
        n.queue.push_back((dev('B'), dev('A'), Item::Op(Op { kind: k, key: x(), id: row.id, val: row.val })));
    }
    n.run();
    assert_eq!(backs(&n), 1, "one send-back for the key");
    assert!(n.lww_val('B', 1, &x()).is_none() && n.lww_val('B', 3, &x()).is_none(), "the old removal wins on B");
    // a new round starts when a digest is sent: the mark clears
    n.link('A', 'B', 0);
    n.queue.push_back((dev('B'), dev('A'), Item::Op(Op { kind: 1, key: x(), id: OpId { counter: 1, device_id: dev('A') }, val: s("contact X") })));
    n.run();
    assert_eq!(backs(&n), 2);
}

/// Orch's rule (issue #1, 7800012353): a dropped op still moves the receiver's clock, since the
/// counter check of §4.2 runs before any kind's own rule. So does an `AksUpdate` refused because
/// its maker is revoked (Q-6d-3), with or without a stored kind 7 row; one for another account
/// or with another body; an op guarded by a newer removal; one whose contact is missing; one that
/// loses by last writer wins. Only the sender check and a counter out of range leave the clock.
#[test]
fn a_dropped_op_still_moves_the_clock() {
    let mut b = SyncDevice::new(dev('B'), acct(), root_seed(), &[dev('A'), dev('B'), dev('C')], &[dev('D')]);
    let aks_at = |mv, av, tag| Val::Aks { manifest_version: mv, aks_version: av, set: pat(tag, 318) };
    // rows stored without the clock seeing their counters (as after a link transfer)
    let key18 = dev('C').to_vec();
    b.lww.insert((4, y()), hp_identity::syncsm::Row { id: id(100, 'C'), val: s("removed Y"), until: Some(T0 + DAY) });
    b.lww.insert((18, key18.clone()), hp_identity::syncsm::Row { id: id(200, 'C'), val: s("label"), until: None });
    let before = b.lww.clone();
    let cases: Vec<(&str, Op)> = vec![
        ("a revoked maker's AksUpdate, no kind 7 row", Op { kind: 7, key: acct().to_vec(), id: id(10, 'D'), val: aks_at(9, 9, 70) }),
        ("an AksUpdate naming another account", Op { kind: 7, key: x(), id: id(20, 'A'), val: aks_at(9, 9, 71) }),
        ("an AksUpdate without a set", Op { kind: 7, key: acct().to_vec(), id: id(30, 'A'), val: s("not a set") }),
        ("an op whose contact is missing", Op { kind: 3, key: x(), id: id(40, 'A'), val: s("nickname") }),
        ("an op a newer removal guards", Op { kind: 3, key: y(), id: id(80, 'A'), val: s("nickname") }),
        ("an op that loses by last writer wins", Op { kind: 18, key: key18.clone(), id: id(150, 'A'), val: s("older label") }),
    ];
    for (what, op) in cases {
        let c = op.id.counter;
        assert!(b.recv(dev('A'), &Item::Op(op), T0).unwrap().is_empty(), "{what}");
        assert_eq!(b.lww, before, "{what}: no row changed");
        assert_eq!(b.clock.counter(), c, "{what}: the clock moved");
    }
    // with a stored kind 7 row, a revoked maker's higher pair is refused too, and the clock moves
    b.lww.insert((7, acct().to_vec()), hp_identity::syncsm::Row { id: id(300, 'A'), val: aks_at(1, 1, 72), until: None });
    let before = b.lww.clone();
    b.recv(dev('A'), &Item::Op(Op { kind: 7, key: acct().to_vec(), id: id(250, 'D'), val: aks_at(9, 9, 73) }), T0).unwrap();
    assert_eq!((&b.lww, b.clock.counter()), (&before, 250), "a revoked maker's set over a stored one");
    // the sender check and a counter out of range leave the clock
    b.recv(dev('D'), &Item::Op(Op { kind: 3, key: x(), id: id(260, 'D'), val: s("from a revoked session") }), T0).unwrap();
    b.recv(dev('A'), &Item::Op(Op { kind: 3, key: x(), id: id(250 + (1 << 32) + 1, 'A'), val: s("too far") }), T0).unwrap();
    assert_eq!((&b.lww, b.clock.counter()), (&before, 250), "dropped before the counter check");
}

fn digest_item(by: Dev, counter: u64, d: SyncDigest) -> Item {
    Item::Bytes(SyncOp { id: OpId { counter, device_id: by }, body: SyncBody::SyncDigest(d) }.encode().unwrap().to_vec())
}

fn bop(kind: u8, acc: &[u8; 32], named: OpId, id: OpId) -> Op {
    let val = if kind == 6 { Val::Undoes(named) } else { s("block") };
    Op { kind, key: block_key(acc, &named).to_vec(), id, val }
}

/// The reference's rule tests for Q-S17 to Q-S20 (`sync_tests.py`, orch/ref-block-keys), on
/// `syncsm`: keys, the Cloud helper's case, one user unblock, the pair's 90 days, the marks, and a
/// re-sent `Block` or `Unblock` of a gone pair.
#[test]
fn the_block_rules_match_the_references_tests() {
    let (a, b, d) = (dev('A'), dev('B'), dev('D'));
    let yy = acc_x();
    let one = |me: Dev, man: &[Dev]| SyncDevice::new(me, acct(), root_seed(), man, &[]);
    // keys
    let mut q = one(b, &[a, b]);
    q.recv(a, &Item::Op(Op { kind: 5, key: x(), id: id(5, 'A'), val: s("block") }), T0).unwrap();
    assert!(!q.blocked(&x()) && q.lww.is_empty(), "a Block with a 32 B key is dropped");
    q.recv(a, &Item::Op(Op { kind: 5, key: block_key(&yy, &id(4, 'A')).to_vec(), id: id(5, 'A'), val: s("block") }), T0).unwrap();
    assert!(q.lww.is_empty(), "a Block whose key does not carry its own id is dropped");
    q.recv(a, &Item::Op(Op { kind: 6, key: block_key(&yy, &id(4, 'A')).to_vec(), id: id(6, 'A'), val: Val::Undoes(id(3, 'A')) }), T0).unwrap();
    assert!(q.lww.is_empty(), "an Unblock whose key does not carry its undoes is dropped");
    q.recv(a, &Item::Op(Op { kind: 6, key: block_key(&yy, &id(0, 'A')).to_vec(), id: id(6, 'A'), val: Val::Undoes(id(0, 'A')) }), T0).unwrap();
    assert!(q.lww.is_empty(), "an Unblock naming counter 0 is dropped");
    // the Cloud helper's case: B blocks and unblocks; A blocks with a smaller id
    q.recv(b, &Item::Op(bop(5, &yy, id(9, 'B'), id(9, 'B'))), T0).unwrap();
    q.recv(b, &Item::Op(bop(6, &yy, id(9, 'B'), id(10, 'B'))), T0).unwrap();
    q.recv(a, &Item::Op(bop(5, &yy, id(8, 'A'), id(8, 'A'))), T0).unwrap();
    assert!(q.blocked(&x()), "an older Block (8, A) keeps the account blocked after (9, B) is undone");
    assert_eq!(q.block_state(&x()).live().copied().collect::<Vec<_>>(), vec![id(8, 'A')]);
    let mut q2 = one(b, &[a, b]);
    q2.recv(b, &Item::Op(bop(6, &yy, id(9, 'B'), id(10, 'B'))), T0).unwrap();
    assert!(!q2.blocked(&x()) && q2.lww.contains_key(&(6, block_key(&yy, &id(9, 'B')).to_vec())), "an Unblock before its Block");
    q2.recv(b, &Item::Op(bop(5, &yy, id(9, 'B'), id(9, 'B'))), T0).unwrap();
    assert!(q2.lww.contains_key(&(5, block_key(&yy, &id(9, 'B')).to_vec())) && !q2.blocked(&x()), "its Block arriving later is stored and stays undone");
    // one user unblock: one Unblock per live Block
    let mut u = one(a, &[a, b]);
    u.recv(b, &Item::Op(bop(5, &yy, id(3, 'B'), id(3, 'B'))), T0).unwrap();
    let mine = u.block(&x(), s("new block"), T0).unwrap().id;
    let ops = u.unblock(&x(), T0).unwrap();
    let mut want = vec![id(3, 'B'), mine];
    want.sort_by_key(|i| block_key(&yy, i));
    assert_eq!(ops.iter().map(|o| o.val.clone()).collect::<Vec<_>>(), want.into_iter().map(Val::Undoes).collect::<Vec<_>>());
    assert!(!u.blocked(&x()));
    // the pair moves to sync_gone 90 days after its Unblock, once B has matched kind 6
    let k3 = block_key(&yy, &id(3, 'B')).to_vec();
    let mut g = one(a, &[a, b]);
    g.recv(b, &Item::Op(bop(5, &yy, id(3, 'B'), id(3, 'B'))), T0).unwrap();
    g.recv(b, &Item::Op(bop(6, &yy, id(3, 'B'), id(4, 'B'))), T0).unwrap();
    g.tick(T0 + tomb() - 1).unwrap();
    assert!(g.lww.contains_key(&(5, k3.clone())) && g.lww.contains_key(&(6, k3.clone())), "kept until 90 days after the Unblock");
    g.tick(T0 + tomb()).unwrap();
    assert!(g.lww.contains_key(&(5, k3.clone())) && g.lww.contains_key(&(6, k3.clone())), "Q-S19: kept whole while B is marked");
    let mut other = g.digests().unwrap();
    other.digests[DIGEST_KINDS.iter().position(|&k| k == 6).unwrap()] = kind_digest(6, &[]);
    g.recv(b, &digest_item(b, 5, other), T0 + tomb() + 1).unwrap();
    g.tick(T0 + tomb() + 1).unwrap();
    assert!(g.lww.contains_key(&(6, k3.clone())), "a digest from B with another kind 6 digest does not count");
    let own = g.digests().unwrap();
    g.recv(b, &digest_item(b, 6, own), T0 + tomb() + 2).unwrap();
    g.tick(T0 + tomb() + 2).unwrap();
    assert!(g.lww.is_empty() && g.gone.iter().map(|e| e.0).collect::<std::collections::BTreeSet<u8>>() == std::collections::BTreeSet::from([5, 6]), "after a matching kind 6 digest from B, both move to sync_gone");
    // marks: one per other device, cleared by a matching kind 6 digest
    let mut m = one(a, &[a, b, d]);
    m.recv(b, &Item::Op(bop(6, &yy, id(3, 'B'), id(4, 'B'))), T0).unwrap();
    let marked = |m: &SyncDevice| -> Vec<Dev> { m.marks.iter().filter(|(_, ks)| ks.contains(&k3)).map(|(d, _)| *d).collect() };
    assert_eq!(marked(&m), vec![b, d], "a stored Unblock gets a mark for each other device");
    m.revoke_device(&d);
    assert_eq!(marked(&m), vec![b], "a revoked device's marks are dropped");
    let (e5, e6) = ([0xE5; 16], [0xE6; 16]);
    m.link_device(e5);
    assert_eq!(marked(&m), vec![b, e5], "a newly linked device gets a mark on every kind 6 row");
    let own = m.digests().unwrap();
    m.recv(b, &digest_item(b, 5, own), T0 + 1).unwrap();
    assert_eq!(marked(&m), vec![e5], "a matching kind 6 digest clears that peer's marks only");
    m.tick(T0 + tomb()).unwrap();
    assert!(m.lww.contains_key(&(6, k3.clone())), "90 days over with a mark left: kept whole");
    m.link_device(e6);
    let own = m.digests().unwrap();
    m.recv(e5, &digest_item(e5, 6, own), T0 + 2).unwrap();
    m.tick(T0 + tomb()).unwrap();
    assert!(m.lww.contains_key(&(6, k3.clone())) && marked(&m) == vec![e6], "a device linked later than the match still holds a mark");
    let own = m.digests().unwrap();
    m.recv(e6, &digest_item(e6, 7, own), T0 + 3).unwrap();
    m.tick(T0 + tomb()).unwrap();
    assert!(m.lww.is_empty() && m.gone.iter().all(|e| e.0 == 6) && m.gone.len() == 1, "a lone Unblock with no mark left moves to sync_gone alone (Q-S20)");
    // beyond the reference's tests, by its rule (Q-S17: an op of kind 5 or 6 whose pair is gone is
    // dropped): an Unblock of a gone pair with another id is dropped, sends nothing back and
    // leaves sync_gone as it was (before any send-back of this round)
    let gone = g.gone.clone();
    for u in [id(2, 'B'), id(11, 'B')] {
        assert!(g.recv(b, &Item::Op(bop(6, &yy, id(3, 'B'), u)), T0 + tomb()).unwrap().is_empty(), "{u:?}");
        assert_eq!(g.gone, gone, "{u:?}");
    }
    // a re-sent Block of a gone pair: dropped, its Unblock sent back under its stored id, once per round
    let d5 = g.digests().unwrap();
    let back = g.recv(b, &Item::Op(bop(5, &yy, id(3, 'B'), id(3, 'B'))), T0 + tomb()).unwrap();
    assert!(!g.blocked(&x()) && g.digests().unwrap() == d5);
    assert_eq!(back.len(), 1);
    assert!(matches!(&back[0], (p, Item::Op(o)) if *p == b && (o.kind, &o.key, o.id, &o.val) == (6, &k3, id(4, 'B'), &Val::Undoes(id(3, 'B')))));
    assert!(g.recv(b, &Item::Op(bop(5, &yy, id(3, 'B'), id(3, 'B'))), T0 + tomb()).unwrap().is_empty(), "only once per round");
    assert!(g.recv(b, &Item::Op(bop(6, &yy, id(3, 'B'), id(4, 'B'))), T0 + tomb()).unwrap().is_empty() && g.lww.is_empty(), "a re-sent Unblock of a gone pair is dropped");
    // Q-S20 as changed (orch, 2026-12-17): after a lone Unblock shrank, a copy of its Block is
    // dropped as a live row, its Unblock goes back, and it is stored as a gone kind 5 row, so the
    // kind 5 digest equals a device's that held the pair; a second copy adds nothing
    let kinds = |m: &SyncDevice| -> Vec<u8> {
        let mut v: Vec<u8> = m.gone.iter().map(|e| e.0).collect();
        v.sort_unstable();
        v
    };
    assert_eq!(kinds(&m), vec![6], "before: the lone Unblock left no kind 5 gone row");
    let back = m.recv(b, &Item::Op(bop(5, &yy, id(3, 'B'), id(3, 'B'))), T0 + tomb()).unwrap();
    assert_eq!(back.len(), 1);
    assert!(!m.blocked(&x()) && m.lww.is_empty() && kinds(&m) == vec![5, 6], "a gone kind 5 row, not a live row");
    assert_eq!(m.digests().unwrap().get(5), g.digests().unwrap().get(5), "its kind 5 digest equals a device's that held the pair");
    let before = m.gone.clone();
    m.recv(b, &Item::Op(bop(5, &yy, id(3, 'B'), id(3, 'B'))), T0 + tomb() + 1).unwrap();
    assert_eq!(m.gone, before, "a second copy adds nothing");
    // a link (orch, 2026-12-17): E adds no mark for N on its kind 6 rows; N marks every other
    // device but E
    let n0 = [0xE7; 16];
    let marked = |m: &SyncDevice, key: &[u8]| -> Vec<Dev> { m.marks.iter().filter(|(_, ks)| ks.contains(key)).map(|(d, _)| *d).collect() };
    let mut e = one(a, &[a, b]);
    e.recv(b, &Item::Op(bop(6, &yy, id(3, 'B'), id(4, 'B'))), T0).unwrap();
    e.link_device_here(n0);
    assert_eq!(marked(&e, &k3), vec![b], "E, linking N, adds no mark for N on its existing kind 6 rows");
    let mut n = one(n0, &[a, b, n0]);
    n.load_transfer(e.lww.clone(), e.gone.clone(), a).unwrap();
    assert_eq!(marked(&n, &k3), vec![b], "N marks every other device except E on the transferred kind 6 rows");
    let k5 = block_key(&yy, &id(5, 'B')).to_vec();
    e.recv(b, &Item::Op(bop(6, &yy, id(5, 'B'), id(6, 'B'))), T0 + 1).unwrap();
    assert_eq!(marked(&e, &k5), vec![b, n0], "a kind 6 row stored after the commit point gets a mark for N as usual");
    let mut c3 = one(b, &[a, b]);
    c3.recv(a, &Item::Op(bop(6, &yy, id(3, 'B'), id(4, 'B'))), T0).unwrap();
    c3.link_device(n0);
    assert!(marked(&c3, &k3).contains(&n0), "another own device that learns of N adds a mark for N");
}

fn tomb() -> u64 {
    hp_wire::consts::SYNC_TOMBSTONE.as_millis() as u64
}
