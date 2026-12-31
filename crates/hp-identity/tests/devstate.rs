//! The account-state stream (M5a §2.5 step 3, §7.3): order, padding, `End`.

use hp_identity::devstate::{pack, pad_bodies, Read, StateReader, StateWriter, PAD_RECORD_MAX};
use hp_wire::consts::{DEVLINK_RECORD_HEADER_LEN, DEVLINK_SEALED_PLAIN_MAX, DEVLINK_STATE_PAD_STEP};
use hp_wire::devlink::{Record, SealedInner};
use hp_wire::devrecord::StateItem;
use zeroize::Zeroizing;

/// A state item from hp-wire's golden vectors (framed: `kind ‖ ver ‖ len ‖ body`).
fn vector(name: &str) -> StateItem {
    let p = format!("{}/../hp-wire/tests/vectors/{name}.hex", env!("CARGO_MANIFEST_DIR"));
    let hex: String = std::fs::read_to_string(p).unwrap().split_whitespace().collect();
    let b: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let rec = Record { kind: b[0], body: Zeroizing::new(b[DEVLINK_RECORD_HEADER_LEN..].to_vec()) };
    StateItem::from_record(&rec).unwrap()
}

fn manifest_account() -> [u8; 32] {
    match vector("devrec_contact_manifest") {
        StateItem::ContactManifest(m) => m.account_id,
        _ => unreachable!(),
    }
}

fn contact(id: [u8; 32]) -> StateItem {
    match vector("devrec_contact_full") {
        StateItem::Contact(mut c) => {
            c.account_id = id;
            StateItem::Contact(c)
        }
        _ => unreachable!(),
    }
}

fn contact_prekey(id: [u8; 32]) -> StateItem {
    match vector("devrec_contact_prekey") {
        StateItem::ContactPrekey { record, .. } => StateItem::ContactPrekey { account_id: id, record },
        _ => unreachable!(),
    }
}

fn contact_aks(id: [u8; 32]) -> StateItem {
    match vector("devrec_contact_aks") {
        StateItem::ContactAks { set, .. } => StateItem::ContactAks { account_id: id, set },
        _ => unreachable!(),
    }
}

fn invite_prekey(tag: [u8; 8]) -> StateItem {
    match vector("devrec_invite_prekey") {
        StateItem::InvitePrekey { prekey_id, created_s, seed, superseded_ms, delete_after_ms, .. } => {
            StateItem::InvitePrekey { invite_tag: tag, prekey_id, created_s, seed, superseded_ms, delete_after_ms }
        }
        _ => unreachable!(),
    }
}

fn invite_tag() -> [u8; 8] {
    match vector("devrec_invite_single") {
        StateItem::Invite(i) => i.invite_tag,
        _ => unreachable!(),
    }
}

/// E's own device in the manifest vector (the first one it lists).
fn e_id() -> [u8; 16] {
    match vector("devrec_own_manifest") {
        StateItem::OwnManifest(m) => m.devices[0].device_id,
        _ => unreachable!(),
    }
}

fn own() -> Vec<StateItem> {
    vec![vector("devrec_root_seed"), vector("devrec_own_manifest"), StateItem::LinkedBy(e_id()), vector("devrec_own_prekey"), vector("devrec_own_aks")]
}

/// A full account: own part, two contacts (one with every record), an invite with its
/// prekey, settings, the clock, a sync_lww and a sync_gone row, a block's whole op and a device label.
fn account() -> Vec<StateItem> {
    let a = manifest_account();
    let mut b = a;
    b[0] ^= 1;
    let mut v = own();
    v.extend([contact(a), vector("devrec_contact_manifest"), contact_prekey(a), contact_aks(a), contact_aks(a)]);
    v.extend([contact(b), contact_prekey(b)]);
    v.extend([vector("devrec_invite_single"), invite_prekey(invite_tag()), invite_prekey(invite_tag())]);
    v.extend([vector("devrec_setting_receipts"), vector("devrec_setting_name"), vector("devrec_conversation_setting")]);
    v.extend([vector("devrec_mailbox_own"), vector("devrec_mailbox_exclude"), vector("devrec_mailbox_duty")]);
    v.extend([vector("devrec_sync_clock"), vector("devrec_sync_lww"), vector("devrec_sync_gone"), vector("devrec_op_block"), vector("devrec_sync_tombstone"), vector("devrec_device_label")]);
    v
}

fn write(items: &[StateItem]) -> Vec<Record> {
    let mut w = StateWriter::new();
    let mut recs: Vec<Record> = items.iter().map(|i| w.push(i).unwrap()).collect();
    recs.extend(w.finish().unwrap());
    recs
}

/// Feeds records to a reader; the index of the first one it refuses, or `None` if all pass and
/// the stream ended.
fn read(recs: &[Record]) -> Option<usize> {
    let mut r = StateReader::new();
    for (i, rec) in recs.iter().enumerate() {
        if r.push(rec).is_err() {
            assert!(r.push(rec).is_err(), "a failed reader stays failed");
            return Some(i);
        }
    }
    assert!(r.done());
    None
}

/// Records without padding or `End`, as a stream E built by hand would have them.
fn raw(items: &[StateItem]) -> Vec<Record> {
    items.iter().map(|i| i.to_record().unwrap()).collect()
}

/// A hand-built stream with a correct `End`, for order checks on the reader alone.
fn with_end(items: &[StateItem]) -> Vec<Record> {
    let mut recs = raw(items);
    let mut all = Vec::new();
    for r in &recs {
        all.push(r.kind);
        all.push(hp_wire::consts::DEVLINK_VERSION);
        all.extend_from_slice(&(r.body.len() as u32).to_be_bytes());
        all.extend_from_slice(&r.body);
    }
    recs.push(StateItem::End { count: recs.len() as u32, hash: hp_crypto::hash(&all) }.to_record().unwrap());
    recs
}

#[test]
fn a_full_account_streams_padded_packed_and_checked() {
    let items = account();
    let recs = write(&items);
    let total: usize = recs.iter().map(|r| DEVLINK_RECORD_HEADER_LEN + r.body.len()).sum();
    assert_eq!(total % DEVLINK_STATE_PAD_STEP, 0, "the stream is a whole number of 64 KiB steps");
    assert!(recs.iter().filter(|r| r.kind == 0xFF).all(|r| r.body.len() <= PAD_RECORD_MAX));

    let msgs = pack(recs).unwrap();
    let mut r = StateReader::new();
    let mut got = 0;
    let mut end = None;
    for m in &msgs {
        let enc = m.encode().unwrap();
        assert!(enc.len() <= DEVLINK_SEALED_PLAIN_MAX, "each message fits one Sealed");
        let SealedInner::StateRecords(recs) = SealedInner::decode(&enc).unwrap() else { panic!() };
        for rec in &recs {
            match r.push(rec).unwrap() {
                Read::Item(_) => got += 1,
                Read::Padding => {}
                Read::End { hash } => end = Some(hash),
            }
        }
    }
    assert!(r.done());
    assert_eq!(got, items.len());
    assert!(end.is_some());
}

#[test]
fn the_smallest_account_streams() {
    assert_eq!(read(&write(&own())), None);
}

#[test]
fn padding_always_lands_on_a_step() {
    let step = DEVLINK_STATE_PAD_STEP;
    for used in (1..200).chain(step - 200..step + 200).chain(3 * step - 40..3 * step + 40) {
        let pads = pad_bodies(used);
        let total = used + pads.iter().map(|b| DEVLINK_RECORD_HEADER_LEN + b).sum::<usize>();
        assert_eq!(total % step, 0, "used {used}");
        assert!(total - used < 2 * step, "used {used}: at most one extra step");
        assert!(pads.iter().all(|&b| b <= PAD_RECORD_MAX), "used {used}");
    }
    assert!(pad_bodies(step).is_empty());
}

#[test]
fn the_writer_refuses_what_the_reader_would() {
    let mut w = StateWriter::new();
    assert!(w.push(&vector("devrec_own_manifest")).is_err(), "root seed first");
    let mut w = StateWriter::new();
    assert!(w.push(&StateItem::Padding(3)).is_err(), "finish adds padding");
    assert!(w.push(&StateItem::End { count: 0, hash: [0; 32] }).is_err(), "finish adds End");
    let mut w = StateWriter::new();
    for i in own() {
        w.push(&i).unwrap();
    }
    w.push(&vector("devrec_op_block")).unwrap();
    assert!(w.push(&contact(manifest_account())).is_err(), "contacts before the ops");
    let w = StateWriter::new();
    assert!(w.finish().is_err(), "no own part, no End");
    let mut w = StateWriter::new();
    w.push(&vector("devrec_root_seed")).unwrap();
    w.push(&vector("devrec_own_manifest")).unwrap();
    assert!(w.push(&vector("devrec_own_prekey")).is_err(), "LinkedBy right after the manifest");
    let mut w = StateWriter::new();
    w.push(&vector("devrec_root_seed")).unwrap();
    w.push(&vector("devrec_own_manifest")).unwrap();
    assert!(w.push(&StateItem::LinkedBy([0x42; 16])).is_err(), "a device of the manifest");
}

/// LinkedBy's body is 16 bytes, not zero: a 15 or 17 byte body or a zero one is refused where it
/// stands, and the reader stays failed (M5a §7.3, orch, issue #1, 7925413089).
#[test]
fn the_reader_refuses_a_bad_linked_by_body() {
    for body in [vec![0xB2; 15], vec![0xB2; 17], vec![0; 16], vec![]] {
        let mut recs = with_end(&own());
        recs[2] = Record { kind: hp_wire::devlink::state_kind::LINKED_BY, body: Zeroizing::new(body.clone()) };
        assert_eq!(read(&recs), Some(2), "{} bytes", body.len());
    }
}

#[test]
fn the_reader_refuses_order_and_group_breaks() {
    let a = manifest_account();
    let mut b = a;
    b[0] ^= 1;
    let mut cases: Vec<(&str, Vec<StateItem>)> = Vec::new();
    let mut root_twice = own();
    root_twice.insert(1, vector("devrec_root_seed"));
    cases.push(("root seed twice", root_twice));
    let mut no_aks = own();
    no_aks.pop();
    cases.push(("no own AKS", no_aks));
    let mut prekey_first = own();
    prekey_first.swap(1, 3);
    cases.push(("own prekey before the manifest", prekey_first));
    // LinkedBy (kind 23): exactly once, the very next record after OwnManifest, a device of it
    let mut v = own();
    v.remove(2);
    cases.push(("no LinkedBy", v));
    let mut v = own();
    v.insert(3, StateItem::LinkedBy(e_id()));
    cases.push(("LinkedBy twice", v));
    let mut v = own();
    v.swap(2, 3);
    cases.push(("LinkedBy after an own prekey", v));
    let mut v = own();
    v.swap(1, 2);
    cases.push(("LinkedBy before the manifest", v));
    let mut v = own();
    let lb = v.remove(2);
    v.push(lb);
    cases.push(("LinkedBy at the end", v));
    let mut v = own();
    v[2] = StateItem::LinkedBy([0x42; 16]);
    cases.push(("LinkedBy of a device not in the manifest", v));
    let mut v = own();
    v.truncate(3);
    cases.push(("the stream cut right after LinkedBy", v));
    let mut v = own();
    v.extend([vector("devrec_op_block"), contact(a)]);
    cases.push(("contact after an op", v));
    let mut v = own();
    v.extend([contact(b), vector("devrec_contact_manifest")]);
    cases.push(("manifest of another account", v));
    let mut v = own();
    v.extend([contact(a), contact_prekey(b)]);
    cases.push(("prekey of another account", v));
    let mut v = own();
    v.extend([contact(a), contact_aks(a), contact_prekey(a)]);
    cases.push(("prekey after AKS", v));
    let mut v = own();
    v.extend([contact(a), contact_aks(a), contact_aks(a), contact_aks(a)]);
    cases.push(("three AKS", v));
    let mut v = own();
    v.extend([contact(a), contact_prekey(a), vector("devrec_contact_manifest")]);
    cases.push(("manifest after a prekey", v));
    let mut v = own();
    v.extend([contact(a), contact(b), contact(a)]);
    cases.push(("contact twice", v));
    let mut v = own();
    v.extend([vector("devrec_invite_single"), contact_prekey(a)]);
    cases.push(("prekey with no contact before it", v));
    let mut v = own();
    v.extend([vector("devrec_invite_single"), invite_prekey([9; 8])]);
    cases.push(("invite prekey of another invite", v));
    let mut v = own();
    v.extend([vector("devrec_invite_single"), vector("devrec_invite_single")]);
    cases.push(("invite twice", v));
    let mut v = own();
    v.extend([vector("devrec_sync_clock"), vector("devrec_sync_clock")]);
    cases.push(("clock twice", v));
    let mut v = own();
    v.extend([StateItem::Padding(4), vector("devrec_device_label")]);
    cases.push(("a record after padding", v));
    // a sync_gone row (kind 22) comes just after the SyncLww rows (§7.3)
    let mut v = own();
    v.extend([vector("devrec_sync_gone"), vector("devrec_sync_lww")]);
    cases.push(("sync_gone before sync_lww", v));
    let mut v = own();
    v.extend([vector("devrec_sync_tombstone"), vector("devrec_sync_gone")]);
    cases.push(("sync_gone after a contact tombstone", v));
    let mut v = own();
    v.extend([vector("devrec_sync_gone"), vector("devrec_sync_clock")]);
    cases.push(("sync_gone before the clock", v));
    // a whole op (kind 24) comes just after the sync_gone rows (M5c §6)
    let mut v = own();
    v.extend([vector("devrec_op_block"), vector("devrec_sync_gone")]);
    cases.push(("an op before sync_gone", v));
    let mut v = own();
    v.extend([vector("devrec_sync_tombstone"), vector("devrec_op_block")]);
    cases.push(("an op after a contact tombstone", v));
    for (name, items) in cases {
        assert!(read(&with_end(&items)).is_some(), "{name}");
    }
    // The same builder passes a good stream, so the refusals above are the order's.
    assert_eq!(read(&with_end(&account())), None);
}

#[test]
fn the_reader_checks_end() {
    let good = write(&own());
    let n = good.len();
    let mut wrong_count = raw(&own());
    wrong_count.push(StateItem::End { count: 3, hash: [0; 32] }.to_record().unwrap());
    assert_eq!(read(&wrong_count), Some(5));

    // A flipped byte in any record before End breaks the hash.
    let mut flipped = write(&own());
    flipped[0].body[5] ^= 1;
    assert_eq!(read(&flipped), Some(n - 1));

    // A dropped padding record breaks the count.
    let mut short = write(&own());
    if short[n - 2].kind == 0xFF {
        short.remove(n - 2);
        assert_eq!(read(&short), Some(n - 2));
    }

    // Nothing after End.
    let mut after = write(&own());
    after.push(StateItem::Padding(0).to_record().unwrap());
    assert_eq!(read(&after), Some(n));
}

#[test]
fn oversized_records_are_not_packed() {
    let big = Record { kind: 0xFF, body: Zeroizing::new(vec![0; DEVLINK_SEALED_PLAIN_MAX]) };
    assert!(pack(vec![big]).is_err());
}
