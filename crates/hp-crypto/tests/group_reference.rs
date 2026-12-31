//! The layouts of groups against the Python reference, which was made from the text alone (M5b
//! layouts §1 to §6): each row of its file is built here with our types from the row's own inputs, and
//! must come out as the same bytes; every one is read back and written again, too.
//!
//! `group_links.txt` has the operations of group links and `came_by`. Its inputs are the reference's; *the
//! results are ours*, for whoever compares them with the reference's, which are held back.
//!
//! The file is the reference's, as it is. A row that differs is a question to whoever wrote the text.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use hp_crypto::aead::RandomNonceAead;
use hp_crypto::group::*;
use hp_crypto::kdf::{derive_key, hash, keyed_hash};
use hp_crypto::labels::{IDENTITY_MANIFEST_OBJECT, SIG_GROUP_JOIN, SIG_GROUP_OP};
use hp_crypto::sig::Ed25519SigningKey;
use hp_crypto::{CoverKey, HybridSigningKey, SecretBytes};
use hp_wire::backup::BackupPiece;
use hp_wire::beacon::ObjectRef;
use hp_wire::devrecord::UserText;
use hp_wire::endpoint::Endpoint;
use hp_wire::group::*;
use hp_wire::group_op::*;
use hp_wire::group_records::*;
use hp_wire::group_welcome::*;
use hp_wire::presence::Anchor;
use hp_wire::SecretKey32;
use rand_core::{TryCryptoRng, TryRng};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// The inputs that are decimal numbers.
const NUMBERS: [&str; 4] = ["EPOCH", "AT_MS", "R30_GIVEN", "R30_PUBLIC"];
const FILE: &str = include_str!("vectors/hushpeer/group_reference.txt");
const LINKS: &str = include_str!("vectors/hushpeer/group_links.txt");

/// Gives the bytes that the file names: a nonce, or the zeros that ML-DSA gets there.
struct Given([u8; 32]);

impl TryRng for Given {
    type Error = core::convert::Infallible;
    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        unreachable!()
    }
    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        unreachable!()
    }
    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Self::Error> {
        dst.copy_from_slice(&self.0[..dst.len()]);
        Ok(())
    }
}

impl TryCryptoRng for Given {}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    assert!(s.len().is_multiple_of(2) && s.bytes().all(|c| c.is_ascii_hexdigit()), "not hex: {s}");
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn arr<const N: usize>(b: &[u8]) -> [u8; N] {
    b.try_into().unwrap_or_else(|_| panic!("{} B, not {N}", b.len()))
}

fn sec(b: &[u8]) -> SecretBytes<32> {
    SecretBytes::from_array(arr(b))
}

fn key(b: &[u8]) -> SecretKey32 {
    SecretKey32::from_bytes(arr(b))
}

/// The file: its inputs, each row's, the results, and what we have made ourselves of the rows so far. A
/// row that takes another's result gets ours.
struct Reference {
    inputs: BTreeMap<&'static str, Vec<u8>>,
    numbers: BTreeMap<&'static str, u64>,
    given: BTreeMap<(&'static str, &'static str), &'static str>,
    results: BTreeMap<(&'static str, &'static str), &'static str>,
    ours: RefCell<BTreeMap<(String, String), Vec<u8>>>,
    /// Every difference, so that one run shows them all.
    differs: RefCell<Vec<String>>,
    met: Cell<usize>,
}

impl Reference {
    fn read(file: &'static str) -> Self {
        let mut f = Self { inputs: BTreeMap::new(), numbers: BTreeMap::new(), given: BTreeMap::new(), results: BTreeMap::new(), ours: RefCell::default(), differs: RefCell::default(), met: Cell::new(0) };
        for l in file.lines().filter(|l| !l.starts_with('#')) {
            let (name, value) = l.split_once('=').unwrap();
            let (row, field) = name.split_once(' ').unwrap();
            let twice = if row == "input" {
                if NUMBERS.contains(&field) {
                    f.numbers.insert(field, value.parse().unwrap()).is_some()
                } else {
                    f.inputs.insert(field, unhex(value)).is_some()
                }
            } else if let Some(field) = field.strip_prefix("in.") {
                f.given.insert((row, field), value).is_some()
            } else {
                f.results.insert((row, field), value).is_some()
            };
            assert!(!twice, "{name} stands twice");
        }
        f
    }

    /// The bytes that a name stands for: an input, a result, or a row by its name alone.
    fn bytes(&self, name: &str) -> Vec<u8> {
        if let Some(b) = self.inputs.get(name) {
            return b.clone();
        }
        let ours = self.ours.borrow();
        let (row, field) = name.split_once(' ').unwrap_or((name, ""));
        let mut of_row = ours.iter().filter(|((r, f), _)| r == row && (field.is_empty() || f == field)).map(|(_, b)| b);
        let b = of_row.next().unwrap_or_else(|| panic!("nothing called {name} yet"));
        assert!(of_row.next().is_none(), "{name} is more than one thing");
        b.clone()
    }

    fn row(&self, row: &'static str) -> Row<'_> {
        Row { f: self, row }
    }
}

struct Row<'a> {
    f: &'a Reference,
    row: &'static str,
}

impl Row<'_> {
    fn text(&self, field: &str) -> &'static str {
        self.f.given.iter().find(|((r, f), _)| *r == self.row && *f == field).unwrap_or_else(|| panic!("{} has no {field}", self.row)).1
    }
    fn b(&self, field: &str) -> Vec<u8> {
        self.f.bytes(self.text(field))
    }
    fn a<const N: usize>(&self, field: &str) -> [u8; N] {
        arr(&self.b(field))
    }
    fn s(&self, field: &str) -> SecretBytes<32> {
        sec(&self.b(field))
    }
    fn k(&self, field: &str) -> SecretKey32 {
        key(&self.b(field))
    }
    /// A key, or `None` for "zero".
    fn maybe(&self, field: &str) -> Option<SecretKey32> {
        (self.text(field) != "zero").then(|| self.k(field))
    }
    fn n(&self, field: &str) -> u64 {
        let t = self.text(field);
        let t = t.split_once(" (").map_or(t, |(n, _)| n);
        t.parse().unwrap_or_else(|_| self.f.numbers[t])
    }
    /// A byte of flags, which the file has in hex.
    fn flags(&self, field: &str) -> u8 {
        u8::from_str_radix(&self.text(field)[..2], 16).unwrap()
    }
    fn names(&self, field: &str) -> Vec<Vec<u8>> {
        self.text(field).split(' ').map(|n| self.f.bytes(n)).collect()
    }

    /// Ours for one of the row's results, which has to be the reference's.
    fn is(&self, result: &'static str, ours: impl AsRef<[u8]>) {
        let ours = ours.as_ref();
        let theirs = self.f.results.get(&(self.row, result)).unwrap_or_else(|| panic!("{} has no {result}", self.row));
        let got = if theirs.starts_with("len ") { format!("len {} sha256 {}", ours.len(), hex(&Sha256::digest(ours))) } else { hex(ours) };
        if got != **theirs {
            self.f.differs.borrow_mut().push(format!("{} {result}\n  ours   {got}\n  theirs {theirs}", self.row));
        }
        let first = self.f.ours.borrow_mut().insert((self.row.into(), result.into()), ours.to_vec()).is_none();
        assert!(first, "{} {result} twice", self.row);
        self.f.met.set(self.f.met.get() + 1);
    }

    /// `n x ANCHOR`.
    fn anchors(&self, field: &str) -> Vec<Anchor> {
        let (n, name) = self.text(field).split_once(" x ").unwrap();
        vec![anchor(&self.f.bytes(name)); n.parse().unwrap()]
    }
    fn located(&self, before: &str) -> Located {
        Located { object: object_ref(&self.b(&format!("{before}object_ref"))), anchors: self.anchors(&format!("{before}anchors")) }
    }
    /// `count: DEVICE key, DEVICE key`.
    fn device_keys(&self, text: &str) -> DeviceKeys {
        let Some((n, l)) = text.split_once(": ") else {
            assert_eq!(text, "0");
            return vec![];
        };
        let l: DeviceKeys = l.split(", ").map(|e| e.split_once(' ').unwrap()).map(|(d, k)| (arr(&self.f.bytes(d)), arr(&self.f.bytes(k)))).collect();
        assert_eq!(l.len().to_string(), n);
        l
    }
    /// `ACCOUNT DEVICE seq n, …`, sorted as the layout wants them.
    fn cuts(&self, salt: [u8; 8], text: &str) -> Cutoffs {
        let mut list: Vec<_> = text
            .split(", ")
            .filter(|t| *t != "none")
            .map(|t| {
                let [account, device, "seq", n] = t.split(' ').collect::<Vec<_>>()[..] else { panic!("{t}") };
                (cut_id(&salt, &arr(&self.f.bytes(account)), &arr(&self.f.bytes(device))), n.parse().unwrap())
            })
            .collect();
        list.sort();
        Cutoffs { salt, list }
    }
    /// `salt SALT; …`.
    fn cutoffs(&self) -> Cutoffs {
        let (salt, l) = self.text("body.cutoffs").strip_prefix("salt ").unwrap().split_once("; ").unwrap();
        self.cuts(arr(&self.f.bytes(salt)), l)
    }
}

fn anchor(b: &[u8]) -> Anchor {
    assert_eq!(b.len(), 50);
    Anchor { endpoint: Endpoint { addr: arr(&b[..16]), port: u16::from_be_bytes(arr(&b[16..18])) }, node_key: arr(&b[18..]) }
}

fn object_ref(b: &[u8]) -> ObjectRef {
    assert_eq!(b.len(), 65);
    ObjectRef { object_key: key(&b[..32]), object_hash: arr(&b[32..64]), piece_count: b[64] }
}

fn who(n: u64) -> Who {
    match n {
        1 => Who::All,
        2 => Who::OwnerAndAdmins,
        _ => panic!("who {n}"),
    }
}

fn section_1(f: &Reference) {
    let r = f.row("1.secret_id");
    r.is("value", secret_id(&r.s("group_secret")));
    let r = f.row("1.group_ref");
    r.is("value", group_ref(&r.a("group_id")));
    let r = f.row("1.inbox_key");
    r.is("value", inbox_key(&r.s("group_secret"), &r.a("account_id")).expose_secret());
    for row in ["1.mbox_key0", "1.mbox_key1", "1.mbox_key2"] {
        let r = f.row(row);
        r.is("value", mbox_key(&r.s("inbox_key"), r.n("i") as u8).expose_secret());
    }
    for row in ["1.door_sub0", "1.door_sub1", "1.door_sub2"] {
        let r = f.row(row);
        r.is("value", door_sub(&r.s("door_key"), r.n("s") as u8).expose_secret());
    }
    let r = f.row("1.device_tag");
    r.is("value", device_tag(&r.s("inbox_key"), &r.a("device_id"), r.n("epoch")));
    let r = f.row("1.mailbox_tag");
    r.is("value", mailbox_tag(&r.s("mbox_key"), r.n("epoch")));
    let r = f.row("1.door_tag");
    r.is("value", door_tag(&r.s("door_sub"), r.n("epoch")));
    let r = f.row("1.merged_secret");
    let l = r.names("secrets");
    r.is("value", merged_secret(&sec(&l[0]), &sec(&l[1])).expose_secret());
    assert_eq!(merged_secret(&sec(&l[1]), &sec(&l[0])).expose_secret()[..], f.bytes("1.merged_secret"));
}

fn part_of(r: &Row<'_>, data: &[u8]) -> GroupPart {
    let whole = f_part(r.f);
    GroupPart { seq: r.n("seq"), part: r.n("part") as u8, parts: r.n("parts") as u8, state_tag: whole.0, secret_id: whole.1, data: Zeroizing::new(data.to_vec()) }
}

/// The state's tag and the secret's id that every part of the file has.
fn f_part(f: &Reference) -> ([u8; 8], [u8; 4]) {
    let r = f.row("2.1.GroupPart");
    (r.a("state_tag"), r.a("secret_id"))
}

fn dm(r: &Row<'_>, part: GroupPart) {
    let m = GroupDm { orig_device: (r.flags("flags") & 2 != 0).then(|| r.a("orig_device")), group_ref: arr(&r.f.bytes("1.group_ref")), part };
    let b = m.encode().unwrap();
    r.is("bytes", &b[..]);
    assert_eq!(GroupDm::decode(&b).unwrap().encode().unwrap(), b, "{}", r.row);
}

fn section_2(f: &Reference) {
    let r = f.row("2.1.GroupPart");
    let content = r.b("data");
    let whole = || part_of(&f.row("2.1.GroupPart"), &content);
    // the part's own bytes are the end of the session's message, after its type, flags and group_ref
    let b = GroupDm { orig_device: None, group_ref: arr(&f.bytes("1.group_ref")), part: whole() }.encode().unwrap();
    r.is("bytes", &b[1 + 1 + 8..]);
    let r = f.row("2.1.message_id");
    r.is("value", message_id(&r.a("group_id"), &r.a("account_id"), &r.a("device_id"), &r.b("content")));
    dm(&f.row("2.1.dtype06"), whole());
    dm(&f.row("2.1.dtype06_resend"), whole());
    let long = f.bytes("LONG");
    let (tag, id) = f_part(f);
    let cut = GroupPart::cut(&long, 8, tag, id, PartRoom::SMALL).unwrap();
    assert_eq!(cut.len(), 2);
    for (row, data, ours) in [("2.1.dtype06_part0of2", &long[..217], &cut[0]), ("2.1.dtype06_part1of2", &long[217..], &cut[1])] {
        let r = f.row(row);
        assert_eq!(r.text("data"), if row.ends_with("0of2") { "LONG[0..217]" } else { "LONG[217..]" });
        // our own cut is the file's
        assert_eq!((r.n("seq"), r.n("part"), r.n("parts"), data), (ours.seq, u64::from(ours.part), u64::from(ours.parts), &ours.data[..]));
        dm(&r, part_of(&r, data));
    }

    let r = f.row("2.2");
    let (group, account, device) = (arr(&f.bytes("GROUP_ID")), r.a("account_id"), r.a("device_id"));
    let (ck, generation, n) = (r.s("ck_n"), r.n("gen") as u32, r.n("n") as u32);
    let (mk, nonce) = message_key(&ck);
    f.row("2.2.mk").is("value", mk.expose_secret());
    f.row("2.2.nonce").is("value", nonce);
    f.row("2.2.ck_next").is("value", next_chain_key(&ck).expose_secret());
    let h = hint(&r.s("hint_key"), n);
    f.row("2.2.hint").is("value", h);
    let ad = group_message_ad(&h, &group, &account, &device, generation, n);
    f.row("2.2.ad").is("value", ad);
    let sign = Ed25519SigningKey::from_seed(&sec(&f.bytes(r.text("sign_seed").strip_suffix(" (Ed25519)").unwrap())));
    f.row("2.2.sign_pub").is("value", sign.public_key().as_bytes());
    let rest = GroupPlain::rest(&whole()).unwrap();
    let signature = sign_message(&sign, &ad, &rest);
    verify_message(&sign.public_key(), &ad, &rest, &signature).unwrap();
    f.row("2.2.signature").is("value", signature.as_bytes());
    let plain = GroupPlain { signature: *signature.as_bytes(), part: whole() }.encode().unwrap();
    let sealed = seal(&mk, &nonce, &ad, &plain);
    assert_eq!(r.text("arc"), "from 100, to 40000");
    let e = GroupEnvelope { arc: Arc { from: 100, to: 40_000 }, hint: h, sealed: Box::new(arr(&sealed[24..])) };
    let b = e.encode().unwrap();
    f.row("2.2.envelope").is("bytes", b);
    assert_eq!(GroupEnvelope::decode(&b).unwrap().encode().unwrap(), b);
    let name = envelope_name(&e.without_arc());
    f.row("2.2.E").is("value", name);
    let p = f.results[&("2.2.ring_place", "value")];
    assert_eq!(place(&name, &account, &device).to_string(), p, "2.2.ring_place");
    f.met.set(f.met.get() + 1);
    let r = f.row("2.2.ack_key");
    let k = ack_key(&r.s("ack_root"), &r.a("group_id"), &r.a("account_id"), &r.a("device_id"));
    r.is("value", k.expose_secret());
    f.row("2.2.ack_secret").is("value", ack_secret(&k, &name));

    cover(f, "1.cover6", [arr(&f.bytes("1.device_tag")), [0; 8], [0; 8], [0; 8], arr(&f.bytes("SLOT4"))]);
    cover(f, "1.cover7", [arr(&f.bytes("1.door_tag")), [0; 8], [0; 8], [0; 8], [0; 8]]);
}

/// `nonce ‖ ct`, with the nonce that the file names.
fn seal(k: &SecretBytes<32>, nonce: &[u8; 24], ad: &[u8], plain: &[u8]) -> Vec<u8> {
    let aead = RandomNonceAead::new(SecretBytes::from_array(*k.expose_secret()));
    let mut out = vec![0; 24 + plain.len() + 16];
    let mut given = Given([0; 32]);
    given.0[..24].copy_from_slice(nonce);
    aead.seal(&mut given, ad, plain, &mut out).unwrap();
    let mut back = vec![0; plain.len()];
    aead.open(ad, &out, &mut back).unwrap();
    assert_eq!(back, plain);
    out
}

fn cover(f: &Reference, row: &'static str, mut tags: [[u8; 8]; 5]) {
    let r = f.row(row);
    let kind = r.n("kind") as u8;
    let rest: Vec<u8> = if kind == 6 {
        assert_eq!(r.text("tags"), "1.device_tag || the 3 mailbox tags of mbox_key0..2 || SLOT4");
        ["1.mbox_key0", "1.mbox_key1", "1.mbox_key2"].iter().flat_map(|k| mailbox_tag(&sec(&f.bytes(k)), r.n("epoch"))).chain(f.bytes("SLOT4")).collect()
    } else {
        assert_eq!(r.text("tags"), "1.door_tag || TAGS7_REST");
        f.bytes("TAGS7_REST")
    };
    for (t, b) in tags[1..].iter_mut().zip(rest.chunks(8)) {
        *t = arr(b);
    }
    let ctx = if r.text("ctx") == "16 zero bytes" { vec![0; 16] } else { r.b("ctx") };
    let k = if kind == 6 { CoverKey::group(&r.s("secret"), &arr(&ctx), r.n("epoch")) } else { CoverKey::door(&r.s("secret"), r.n("epoch")) };
    let envelope = arr(&r.b("envelope"));
    let payload = k.cover(&tags, &envelope);
    r.is("tags", tags.concat());
    r.is("keys", k.to_bytes().expose_secret());
    r.is("s", &payload[..8]);
    r.is("payload", payload);
    assert_eq!(k.uncover(&tags, &payload), Some(envelope));
}

fn control(r: &Row<'_>, c: GroupControl) {
    let b = c.encode().unwrap();
    r.is("payload", &b[..]);
    assert_eq!(GroupControl::decode(c.ctype(), &b).unwrap().encode().unwrap(), b, "{}", r.row);
}

fn section_3(f: &Reference) {
    let r = f.row("3.OpNotice");
    control(&r, GroupControl::OpNotice { op_hash: r.a("op_hash"), at: r.located("") });
    let r = f.row("3.SenderKey");
    control(
        &r,
        GroupControl::SenderKey(SenderKey { generation: r.n("gen") as u32, n: r.n("n") as u32, chain_key: r.k("ck_n"), hint_key: r.k("hint_key"), sign_pub: r.a("sign_pub"), next_seq: r.n("next_seq") }),
    );
    let r = f.row("3.Hello");
    control(
        &r,
        GroupControl::Hello(Hello { op_key_hash: r.a("op_key_hash"), ack_key: r.k("ack_key"), manifest_version: r.n("manifest_version"), secret_id: r.a("secret_id"), wants_chain: r.flags("flags") == 1 }),
    );
    control(&f.row("3.Ask_secret"), GroupControl::Ask(Ask::Secret));
    let r = f.row("3.Ask_messages");
    control(&r, GroupControl::Ask(Ask::Messages(r.names("ids").iter().map(|b| arr(b)).collect())));
    let r = f.row("3.Ask_ops");
    control(&r, GroupControl::Ask(Ask::Ops(r.names("ids").iter().map(|b| arr(b)).collect())));
    let r = f.row("3.Ask_keys");
    control(&r, GroupControl::Ask(Ask::Keys(r.names("ids").iter().map(|b| arr(b)).collect())));
    control(&f.row("3.Ask_welcome"), GroupControl::Ask(Ask::Welcome));
    let r = f.row("3.Heads");
    let ops = r.names("op_hashes").iter().map(|b| arr(b)).collect();
    let messages = r.names("message_ids").iter().map(|b| arr(b)).collect();
    control(&r, GroupControl::Heads(Heads { log: r.a("log"), state: r.a("state"), unknown: r.n("unknown") as u8, ops, messages }));
    let r = f.row("3.Secret");
    control(&r, GroupControl::Secret(GroupSecret { group_secret: r.k("group_secret"), door_key: r.k("door_key"), op_hash: r.a("op_hash") }));
    let r = f.row("3.Welcome");
    control(&r, GroupControl::Welcome(Welcome { group_id: r.a("group_id"), at: r.located("") }));
    let r = f.row("3.MailboxGroupKey");
    control(&r, GroupControl::MailboxGroupKey(MailboxGroupKey { slot: r.n("slot") as u8, i: r.n("i") as u8, keys: Some((r.k("mbox_key"), r.k("inbox_key"))) }));
    let r = f.row("3.MailboxGroupKey_drop");
    assert_eq!((r.n("op"), r.text("keys")), (2, "64 zero bytes"));
    control(&r, GroupControl::MailboxGroupKey(MailboxGroupKey { slot: r.n("slot") as u8, i: r.n("i") as u8, keys: None }));
}

fn op_seed(f: &Reference, name: &str) -> HybridSigningKey {
    HybridSigningKey::from_seed(SecretBytes::from_array(arr(&f.bytes(name))))
}

fn hash_of(k: &HybridSigningKey) -> [u8; 32] {
    op_key_hash(k.verifying_key().as_bytes())
}

fn body(r: &Row<'_>) -> OpBody {
    let text = |t: &str| GroupText(t.into());
    let picture = || (r.n("body.has_picture") == 1).then(|| r.located("body."));
    match r.n("kind") {
        1 => OpBody::Create {
            nonce: r.a("body.nonce"),
            who_may_write: who(r.n("body.who_may_write")),
            who_may_add: who(r.n("body.who_may_add")),
            timer_s: r.n("body.timer_s") as u32,
            name: text(r.text("body.name")),
            description: text(r.text("body.description")),
            picture: picture(),
        },
        2 => {
            assert_eq!(r.n("body.count"), 1);
            let by_link = (r.n("body.by_link") == 1).then(|| ByLink { link_id: r.a("body.link_id"), came_by: r.a("body.came_by") });
            let p = Added { account: r.a("body.account"), manifest_version: r.n("body.manifest_version"), manifest_hash: r.a("body.manifest_hash"), join_key_hash: r.a("body.join_key_hash") };
            OpBody::Add { people: vec![p], by_link }
        }
        3 => {
            let fl = r.flags("body.flags");
            OpBody::Remove { account: r.a("body.account"), keeps_coming: fl & 1 != 0, had_left: fl & 2 != 0, cutoffs: r.cutoffs() }
        }
        4 => OpBody::Leave { cutoffs: r.cutoffs() },
        5 => {
            let keys = r.device_keys(r.text("body.keys"));
            let to = if r.n("body.role") == 2 { NewRole::Admin { keys } } else { NewRole::Member { keys, cutoffs: r.cutoffs() } };
            OpBody::SetRole { account: r.a("body.account"), to }
        }
        6 => OpBody::Mute { account: r.a("body.account"), until_ms: r.n("body.until_ms"), cutoffs: r.cutoffs() },
        7 => OpBody::Unmute { account: r.a("body.account"), cutoffs: r.cutoffs() },
        8 => {
            let fl = r.flags("body.fields");
            let which = |bit: u8, field: &str| {
                let v = r.n(field);
                (fl & bit != 0).then(|| who(v)).or_else(|| {
                    assert_eq!(v, 0);
                    None
                })
            };
            let cutoffs = if fl & 1 != 0 { r.cuts(r.a("body.salt"), r.text("body.list")) } else { Cutoffs::default() };
            OpBody::SetPolicy { who_may_write: which(1, "body.who_may_write"), who_may_add: which(2, "body.who_may_add"), cutoffs }
        }
        9 => {
            let fl = r.flags("body.fields");
            OpBody::SetProfile { name: (fl & 1 != 0).then(|| text(r.text("body.name"))), description: (fl & 2 != 0).then(|| text(r.text("body.description"))), picture: (fl & 4 != 0).then(picture) }
        }
        10 => OpBody::SetTimer { timer_s: r.n("body.timer_s") as u32 },
        11 => OpBody::TransferOwner { to: r.a("body.to"), good_until_ms: r.n("body.good_until_ms"), keys: r.device_keys(r.text("body.keys")) },
        12 => OpBody::Accept { offer: r.a("body.op_hash") },
        13 => {
            let revoked = if r.text("body.revoked") == "none" { vec![] } else { r.names("body.revoked").iter().map(|b| arr(b)).collect() };
            OpBody::Devices(Devices {
                with_join_key: r.flags("body.flags") == 1,
                manifest_hash: r.a("body.manifest_hash"),
                manifest: r.located("body."),
                devices: r.device_keys(r.text("body.keys")),
                revoked,
            })
        }
        14 => {
            let door = (r.text("body.door_key") != "stays: zero").then(|| secret_hash(&r.s("body.door_key")));
            OpBody::RotateSecret { secret_hash: secret_hash(&r.s("body.group_secret")), door_key_hash: door }
        }
        15 => {
            let approval = [1, 2].into_iter().position(|a| a == r.n("body.approval")).unwrap() == 0;
            OpBody::CreateLink { link_id: r.a("body.link_id"), approval, max_uses: r.n("body.max_uses") as u16, expiry_min: r.n("body.expiry_min") as u32, joins_per_hour: r.n("body.joins_per_hour") as u8 }
        }
        16 => OpBody::RevokeLink { link_id: r.a("body.link_id") },
        17 => OpBody::OpenDoor { link_id: r.a("body.link_id") },
        k => panic!("kind {k}"),
    }
}

const OPS: [&str; 22] = [
    "4.2.01.Create",
    "4.2.01.Create_picture",
    "4.2.02.Add",
    "4.2.03.Remove",
    "4.2.04.Leave",
    "4.2.05.SetRole_admin",
    "4.2.05.SetRole_member",
    "4.2.05.SetRole_member_keys",
    "4.2.06.Mute",
    "4.2.07.Unmute",
    "4.2.08.SetPolicy_write",
    "4.2.08.SetPolicy_add",
    "4.2.09.SetProfile_name",
    "4.2.09.SetProfile_picture",
    "4.2.09.SetProfile_no_picture",
    "4.2.10.SetTimer",
    "4.2.11.TransferOwner",
    "4.2.12.Accept",
    "4.2.14.RotateSecret",
    "4.2.14.RotateSecret_same_door",
    "4.2.13.Devices",
    "4.2.13.Devices_revoke",
];

fn operation(f: &Reference, row: &'static str) {
    let r = f.row(row);
    assert_eq!((r.text("suite"), r.text("fmt"), r.text("key"), r.text("signature")), ("02", "01", "the pair of OP_SEED", "M0 hybrid, label op-sig, rnd zero"));
    let group_id = if r.text("group_id") == "zero" { [0; 32] } else { r.a("group_id") };
    let parents: Vec<[u8; 32]> = if r.text("parents") == "none" { vec![] } else { r.names("parents").iter().map(|b| arr(b)).collect() };
    let core = OpCore { group_id, account: r.a("account"), device: r.a("device"), manifest_version: r.n("manifest_version"), at_ms: r.n("at_ms"), parents, body: body(&r) };
    let fields = core.encode().unwrap();
    // `suite ‖ fmt ‖ group_id ‖ account ‖ device ‖ version ‖ at_ms ‖ count ‖ parents ‖ kind ‖ len (2)`
    let at = 2 + 32 + 32 + 16 + 8 + 8 + 1 + 32 * core.parents.len() + 1 + 2;
    assert_eq!(usize::from(u16::from_be_bytes([fields[at - 2], fields[at - 1]])), fields.len() - at);
    r.is("body", &fields[at..]);
    r.is("fields", &fields);
    let own = op_seed(f, "OP_SEED");
    let join = matches!(&core.body, OpBody::Devices(d) if d.with_join_key).then(|| join_key(&sec(&f.bytes("JOIN_SEED"))));
    let h = op_hash(&fields, &hash_of(&own), join.as_ref().map(hash_of).as_ref());
    r.is("op_hash", h);
    let signed = |k: &HybridSigningKey, label| {
        let s = k.sign(label, &h, &mut Given([0; 32])).unwrap();
        k.verifying_key().verify(label, &h, &s).unwrap();
        Signed { key: Box::new(*k.verifying_key().as_bytes()), signature: Box::new(*s.as_bytes()) }
    };
    let op = Operation { core, signed: signed(&own, &SIG_GROUP_OP), join: join.as_ref().map(|j| signed(j, &SIG_GROUP_JOIN)) };
    let b = op.encode().unwrap();
    r.is("op", &b);
    assert_eq!(Operation::decode(&b).unwrap().encode().unwrap(), b, "{row}");
    assert_eq!(before_key(&b), Some(&fields[..]), "{row}");
}

/// `ACCOUNT role r muted m mv v [rest] keys …`: the parts of one person's line.
fn person(t: &str) -> (&str, Role, bool, u64, &str, &str) {
    let (head, keys) = t.split_once(" keys ").unwrap();
    let w: Vec<&str> = head.splitn(8, ' ').collect();
    let [account, "role", role, "muted", muted, "mv", version] = w[..7] else { panic!("{t}") };
    let role = match role {
        "1" => Role::Member,
        "2" => Role::Admin,
        "3" => Role::Owner,
        _ => panic!("role {role}"),
    };
    (account, role, muted == "1", version.parse().unwrap(), w.get(7).copied().unwrap_or(""), keys)
}

fn section_4(f: &Reference) {
    let (one, two, join) = (op_seed(f, "OP_SEED"), op_seed(f, "OP_SEED_2"), join_key(&sec(&f.bytes("JOIN_SEED"))));
    f.row("4.1.op_key").is("vk_sha256", Sha256::digest(one.verifying_key().as_bytes()));
    f.row("4.1.op_key_hash").is("value", hash_of(&one));
    f.row("4.1.op_key_hash_2").is("value", hash_of(&two));
    f.row("4.1.join_key").is("vk_sha256", Sha256::digest(join.verifying_key().as_bytes()));
    f.row("4.1.join_key_hash").is("value", hash_of(&join));
    for row in OPS {
        operation(f, row);
    }

    let r = f.row("4.4.log");
    let heads: Vec<[u8; 32]> = r.names("heads").iter().map(|b| arr(b)).collect();
    let log = log_tag(&r.a("group_id"), &heads);
    r.is("value", log);
    let r = f.row("4.4.S");
    let people = r
        .text("people")
        .split("; ")
        .map(|t| {
            let (account, role, muted, manifest_version, rest, keys) = person(t);
            assert_eq!(rest, "");
            DigestPerson { account: arr(&f.bytes(account)), role, muted, manifest_version, keys: r.device_keys(keys) }
        })
        .collect();
    let owners: Vec<[u8; 32]> = r.names("owners").iter().map(|b| arr(b)).collect();
    assert_eq!(r.n("reigns") as usize, owners.len());
    assert_eq!(r.text("picture"), "zero");
    let s = StateDigest {
        group_id: r.a("group_id"),
        owners,
        people,
        who_may_write: who(r.n("who_may_write")),
        who_may_add: who(r.n("who_may_add")),
        timer_s: r.n("timer_s") as u32,
        name: r.a("name"),
        description: r.a("description"),
        picture: None,
    };
    let b = s.encode().unwrap();
    r.is("bytes", &b);
    let state = state_hash(&b);
    f.row("4.4.state").is("value", state);
    f.row("4.4.state_tag").is("value", state_tag(&log, &state));
}

/// Seals an object of `kind` and cuts it, as it would lie at an anchor.
fn object(f: &Reference, row: &'static str, kind: u8, bytes: &[u8]) {
    let r = f.row(row);
    let plain = GroupObject { kind, bytes: Zeroizing::new(bytes.to_vec()) }.encode().unwrap();
    let (k, ad) = (r.s("object_key"), group_object_ad(&arr(&f.bytes("GROUP_ID"))));
    let sealed = seal(&k, &r.a("nonce"), &ad, &plain);
    assert_eq!(GroupObjectSealed::decode(&sealed).unwrap().encode().unwrap(), sealed);
    r.is("sealed", &sealed);
    r.is("object_hash", hash(&sealed));
    let pieces: Vec<&[u8]> = sealed.chunks(hp_wire::consts::BACKUP_PIECE_DATA_MAX).collect();
    let count = pieces.len() as u8;
    r.is("object_ref", [&k.expose_secret()[..], &hash(&sealed), &[count]].concat());
    let tags = derive_key::<32>(&IDENTITY_MANIFEST_OBJECT, k.expose_secret());
    for (i, (p, (piece, tag))) in pieces.iter().zip([("piece0", "object_tag0"), ("piece1", "object_tag1"), ("piece2", "object_tag2")]).enumerate() {
        let b = BackupPiece { index: i as u8, count, data: p.to_vec() }.encode().unwrap();
        r.is(piece, &b);
        assert_eq!(BackupPiece::decode(&b).unwrap().encode().unwrap(), b);
        r.is(tag, &keyed_hash(&tags, &[i as u8])[..8]);
    }
}

fn decoded(f: &Reference, name: &str) -> Operation {
    Operation::decode(&f.bytes(name)).unwrap()
}

fn section_5(f: &Reference) {
    assert_eq!(f.row("5.1.kind1").text("bytes"), "4.2.02.Add op");
    object(f, "5.1.kind1", object_kind::OP, &f.bytes("4.2.02.Add op"));
    assert_eq!(f.row("5.1.kind3").text("bytes"), "4.2.01.Create, 4.2.02.Add, 4.2.13.Devices, in that order, each with 4.1.op_key_hash");
    let hash_in = |s: &Signed| op_key_hash(&s.key);
    let log: Vec<LogEntry> = ["4.2.01.Create op", "4.2.02.Add op", "4.2.13.Devices op"]
        .iter()
        .map(|n| decoded(f, n))
        .map(|op| LogEntry { op_key_hash: hash_in(&op.signed), join_key_hash: op.join.as_ref().map(hash_in), core: op.core })
        .collect();
    let b = encode_log(&log).unwrap();
    assert_eq!(encode_log(&decode_log(&b).unwrap()).unwrap(), b);
    object(f, "5.1.kind3", object_kind::LOG, &b);
    assert_eq!(f.row("5.1.kind6").text("bytes"), "the keys and signatures of 4.2.02.Add and 4.2.13.Devices");
    let proofs: Vec<OpProof> = ["4.2.02.Add", "4.2.13.Devices"]
        .iter()
        .map(|n| (decoded(f, &format!("{n} op")), arr(&f.bytes(&format!("{n} op_hash")))))
        .map(|(op, op_hash)| OpProof { op_hash, signed: op.signed, join: op.join })
        .collect();
    let b = encode_proofs(&proofs).unwrap();
    assert_eq!(encode_proofs(&decode_proofs(&b).unwrap()).unwrap(), b);
    object(f, "5.1.kind6", object_kind::PROOFS, &b);

    let r = f.row("5.2.welcome_bytes");
    assert_eq!(r.n("ver"), 1);
    let people = || -> Vec<Person> {
        let of = |t: &str| {
            let (account, role, muted, manifest_version, rest, keys) = person(t);
            let (hash, manifest) = rest.split_once(" has_ref ").unwrap();
            let manifest = manifest.strip_prefix("1 ").map(|l| {
                let (o, l) = l.split_once(' ').unwrap();
                let (n, a) = l.split_once(" x ").unwrap();
                Located { object: object_ref(&f.bytes(o)), anchors: vec![anchor(&f.bytes(a)); n.parse().unwrap()] }
            });
            Person { account: arr(&f.bytes(account)), role, muted, manifest_version, manifest_hash: arr(&f.bytes(hash)), manifest, devices: r.device_keys(keys) }
        };
        r.text("people").split("; ").map(of).collect()
    };
    let refs = r
        .text("refs")
        .split(", ")
        .map(|t| t.split_once(' ').unwrap())
        .map(|(k, name)| (if k == "3" { RefKind::Log } else { RefKind::Proofs }, object_ref(&f.bytes(name))))
        .collect();
    let accepts: Vec<[u8; 32]> = r.names("first_accepts").iter().map(|b| arr(b)).collect();
    assert_eq!(r.n("reigns") as usize, accepts.len() + 1);
    let w = WelcomeState {
        group_secret: r.k("group_secret"),
        group_secret_before: r.maybe("before"),
        door_key: r.k("door_key"),
        door_key_before: r.maybe("door_before"),
        join_seed: r.maybe("join_seed"),
        log: r.a("log"),
        state: r.a("state"),
        accepts,
        refs,
        people: people(),
    };
    let b = w.encode().unwrap();
    r.is("bytes", &b[..]);
    assert_eq!(WelcomeState::decode(&b).unwrap().encode().unwrap(), b);
    assert_eq!(f.row("5.1.kind2").text("bytes"), "5.2.welcome_bytes");
    object(f, "5.1.kind2", object_kind::STATE, &b);
    assert_eq!(f.row("5.1.kind7").text("bytes"), "people 1, the person ACCOUNT_N of 5.2");
    let b = encode_people(&people()[1..]).unwrap();
    assert_eq!(encode_people(&decode_people(&b).unwrap()).unwrap(), b);
    object(f, "5.1.kind7", object_kind::PEOPLE, &b);

    let r = f.row("5.3.door_notice");
    let plain = DoorNoticePlain { account_id: r.a("account_id"), manifest_version: r.n("manifest_version"), at: r.located("") }.encode().unwrap();
    let nonce = r.a("nonce");
    let sealed = seal(&door_seal_key(&r.s("door_key")), &nonce, &door_notice_ad(&r.a("group_id")), &plain);
    let b = DoorNotice { nonce, ct: Box::new(arr(&sealed[24..])) }.encode();
    r.is("bytes", &b);
    assert_eq!(DoorNotice::decode(&b).unwrap().encode(), b);

    let arc = |r: &Row<'_>| Arc { from: r.n("frm") as u16, to: r.n("to") as u16 };
    let link = |r: Row<'_>, body: GroupLinkBody| {
        assert_eq!(r.n("ver"), 1);
        let m = GroupLinkMsg { group_ref: r.a("group_ref"), body };
        let b = m.encode().unwrap();
        r.is("body", &b);
        // the row's number is the message's type
        assert_eq!(r.row.split('.').nth(2), Some(m.msg_type().to_string().as_str()));
        assert_eq!(GroupLinkMsg::decode(m.msg_type(), &b).unwrap().encode().unwrap(), b);
    };
    let r = f.row("5.4.1.Took");
    assert_eq!(r.n("answer"), 1);
    let m = GroupLinkBody::Took { envelope: r.a("E"), arc: arc(&r), answer: TookAnswer::Took };
    link(r, m);
    let r = f.row("5.4.2.Served");
    let m = GroupLinkBody::Served { envelope: r.a("E"), arc: arc(&r), acks: r.n("acks") as u16 };
    link(r, m);
    let r = f.row("5.4.3.AskObject");
    assert_eq!(r.n("count"), 1);
    let m = GroupLinkBody::AskObject(vec![r.a("object_hash")]);
    link(r, m);
    let r = f.row("5.4.4.Object");
    let m = GroupLinkBody::Object { object_hash: r.a("object_hash"), piece: BackupPiece::decode(&r.b("piece")).unwrap() };
    link(r, m);
}

/// The control message that a row's payload is.
fn payload(f: &Reference, ctype: u8, name: &str) -> GroupControl {
    GroupControl::decode(ctype, &f.bytes(name)).unwrap()
}

fn section_6(f: &Reference) {
    let sync = |r: Row<'_>, s: GroupSync| {
        let b = s.encode().unwrap();
        r.is("body", &b[..]);
        assert!(r.row.starts_with(&format!("6.sync{}.", s.kind())));
        assert_eq!(GroupSync::decode(s.kind(), &b).unwrap().encode().unwrap(), b, "{}", r.row);
    };
    let r = f.row("6.sync40.GroupJoined");
    let s = GroupSync::Joined(Welcome { group_id: r.a("group_id"), at: r.located("") });
    sync(r, s);
    let r = f.row("6.sync41.GroupGone");
    assert_eq!(r.n("why"), 2);
    let s = GroupSync::Gone { group_id: r.a("group_id"), why: GoneWhy::Removed };
    sync(r, s);
    let r = f.row("6.sync42.GroupOpKey");
    let s = GroupSync::OpKey { group_id: r.a("group_id"), op_key_hash: r.a("op_key_hash") };
    sync(r, s);
    let r = f.row("6.sync43.GroupSecretHeld");
    let GroupControl::Secret(secret) = payload(f, group_ctype::SECRET, r.text("secret")) else { panic!() };
    let s = GroupSync::SecretHeld { group_id: r.a("group_id"), secret };
    sync(r, s);
    let r = f.row("6.sync44.GroupOfferBack");
    let s = GroupSync::OfferBack { group_id: r.a("group_id"), offer: r.a("op_hash"), withdrawal: object_ref(&r.b("object_ref")) };
    sync(r, s);
    let r = f.row("6.sync45.GroupRead");
    let s = GroupSync::Read { group_id: r.a("group_id"), message_id: r.a("message_id") };
    sync(r, s);
    let r = f.row("6.sync46.GroupSetting");
    assert_eq!(r.flags("flags"), 0);
    let s = GroupSync::Setting { group_id: r.a("group_id"), silent_until_ms: r.n("silent_until_ms") };
    sync(r, s);

    let state = |r: Row<'_>, s: GroupState| {
        let b = s.encode().unwrap();
        r.is("body", &b[..]);
        assert!(r.row.starts_with(&format!("6.devlink{}.", s.kind())));
        assert_eq!(GroupState::decode(s.kind(), &b).unwrap().encode().unwrap(), b, "{}", r.row);
    };
    let r = f.row("6.devlink32.Group");
    assert_eq!(r.flags("flags"), 0);
    let s = GroupState::Group(GroupRow {
        group_id: r.a("group_id"),
        secret: r.k("secret"),
        secret_before: r.maybe("before"),
        door_key: r.k("door_key"),
        door_key_before: r.maybe("door_before"),
        next_seq: r.n("next_seq"),
        joined_ms: r.n("joined_ms"),
    });
    state(r, s);
    let r = f.row("6.devlink33.GroupOp");
    let s = GroupState::Op(Box::new(decoded(f, r.text("op"))));
    state(r, s);
    let r = f.row("6.devlink34.GroupReign");
    let s = GroupState::Reign { group_id: r.a("group_id"), number: r.n("number") as u16, accept: r.a("op_hash") };
    state(r, s);
    let r = f.row("6.devlink35.GroupChain");
    let GroupControl::SenderKey(chain) = payload(f, group_ctype::SENDER_KEY, r.text("sender_key")) else { panic!() };
    let s = GroupState::Chain { group_id: r.a("group_id"), account: r.a("account"), device: r.a("device"), chain };
    state(r, s);
    let r = f.row("6.devlink36.GroupCutoff");
    let s = GroupState::Cutoff { group_id: r.a("group_id"), account: r.a("account"), device: r.a("device"), seq: r.n("seq") };
    state(r, s);
    let r = f.row("6.devlink37.GroupMailbox");
    let GroupControl::MailboxGroupKey(key) = payload(f, group_ctype::MAILBOX_GROUP_KEY, r.text("mailbox_group_key")) else { panic!() };
    let s = GroupState::Mailbox { owner: r.a("owner"), key };
    state(r, s);
    let r = f.row("6.devlink38.GroupSaid");
    let s = GroupState::Said { group_id: r.a("group_id"), account: r.a("account"), device: r.a("device"), op_key_hash: r.a("op_key_hash") };
    state(r, s);

    let r = f.row("6.backup10");
    assert_eq!(r.flags("flags"), 0);
    let b = GroupBackup { group_id: r.a("group_id"), secret: r.k("group_secret"), door_key: r.k("door_key"), name: UserText(r.text("name").as_bytes().to_vec()), joined_ms: r.n("joined_ms") };
    let b = b.encode().unwrap();
    r.is("entry", &b[..]);
    assert_eq!(GroupBackup::decode(&b).unwrap().encode().unwrap(), b);
}

#[test]
fn every_row_of_the_reference_comes_out_the_same() {
    let f = Reference::read(FILE);
    section_1(&f);
    section_2(&f);
    section_3(&f);
    section_4(&f);
    section_5(&f);
    section_6(&f);
    let d = f.differs.borrow();
    assert!(d.is_empty(), "{} differ:\n{}", d.len(), d.join("\n"));
    assert_eq!(f.met.get(), f.results.len(), "a result that nothing here makes: {:?}", f.results.keys().filter(|(r, x)| !f.ours.borrow().contains_key(&(r.to_string(), x.to_string()))).collect::<Vec<_>>());
}

/// M5c §3.1's word of a copy, made here by hand: that code isn't on this branch.
fn word(secret: &[u8], number: [u8; 4]) -> [u8; 16] {
    let key = |what: &str| blake3::derive_key(&format!("hushpeer/v1/invite/key-{what}"), secret);
    let tag = *blake3::keyed_hash(&key("tag"), &number).as_bytes();
    let mask = *blake3::keyed_hash(&key("mask"), &tag[..12]).as_bytes();
    std::array::from_fn(|i| if i < 4 { number[i] ^ mask[i] } else { tag[i - 4] })
}

fn links(f: &Reference) {
    for row in ["4.2.15.CreateLink_approval", "4.2.15.CreateLink_open", "4.2.16.RevokeLink", "4.2.17.OpenDoor"] {
        operation(f, row);
    }
    for row in ["9.1.word_given", "9.1.word_public"] {
        let r = f.row(row);
        let number = ((r.n("kind") as u32) << 30 | r.n("r30") as u32).to_be_bytes();
        r.is("number", number);
        r.is("word", word(&r.b("key_secret"), number));
    }
    f.row("9.1.came_key").is("value", derive_key::<32>(&hp_crypto::labels::GROUP_CAME, &f.bytes("KEY_SECRET")).expose_secret());
    for row in ["9.1.came_by_given_ACCOUNT_N", "9.1.came_by_public_ACCOUNT_N", "9.1.came_by_given_ACCOUNT_W", "9.1.came_by_public_ACCOUNT_W"] {
        let r = f.row(row);
        let (k, account, number) = (sec(&f.bytes("KEY_SECRET")), r.a("account"), r.a("number"));
        let c = came_by(&k, &account, &number);
        r.is("came_by", c);
        assert_eq!(came_by(&k, &account, &c), number);
    }
    for row in ["4.1.join_key_hash", "4.1.join_key_hash_W"] {
        let r = f.row(row);
        r.is("value", hash_of(&join_key(&r.s("seed"))));
    }
    for row in ["4.2.02.Add_by_link_ACCOUNT_N", "4.2.02.Add_by_link_ACCOUNT_W"] {
        operation(f, row);
    }
    // what a reader must refuse, in the operation that it is a change of; as it was, it is read
    let as_op = |row: &'static str, kind: u8, body: &[u8]| {
        let good = f.bytes(&format!("{row} op"));
        let (n, was) = (f.bytes(&format!("{row} fields")).len(), f.bytes(&format!("{row} body")).len());
        let mut b = good[..n - was - 3].to_vec();
        b.push(kind);
        b.extend((body.len() as u16).to_be_bytes());
        b.extend(body);
        b.extend(&good[n..]);
        b
    };
    for (row, of, kind) in [
        ("R.15.approval_0", "4.2.15.CreateLink_approval", 15),
        ("R.15.approval_3", "4.2.15.CreateLink_approval", 15),
        ("R.15.joins_per_hour_0", "4.2.15.CreateLink_approval", 15),
        ("R.02.by_link_count_2", "4.2.02.Add_by_link_ACCOUNT_N", 2),
    ] {
        assert!(Operation::decode(&as_op(of, kind, &f.bytes(&format!("{of} body")))).is_ok(), "{of}");
        let refused = Operation::decode(&as_op(of, kind, &unhex(f.row(row).text("body")))).is_err();
        f.row(row).is("refused", [u8::from(refused)]);
        assert!(refused, "{row}");
    }
}

/// Our results for the inputs of group links, as the file has them.
#[test]
fn the_rows_of_group_links_are_as_the_file_has_them() {
    let f = Reference::read(LINKS);
    links(&f);
    let d = f.differs.borrow();
    assert!(d.is_empty(), "{} differ:\n{}", d.len(), d.join("\n"));
    assert_eq!(f.met.get(), f.results.len());
}
