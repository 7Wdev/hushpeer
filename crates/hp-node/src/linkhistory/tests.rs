//! The store side of the history copy: E's snapshot order, the load rules (deleted, expired), a
//! full copy E → N through `devhistory`, and N's import rules (idempotent, never overwriting,
//! no revived contact, held edits applied, graph nodes returned).

use hp_crypto::test_rng::TestRng;
use hp_identity::devhistory::{Acked, Fresh, HistoryReceiver, HistorySender};
use hp_store::sql::params;
use hp_store::Store;
use hp_wire::devlink::SealedInner;
use hp_wire::session::{ctype, ContentObject};

use super::*;

const ALICE: [u8; 32] = [0xA1; 32];
const BOB: [u8; 32] = [0xB0; 32];
const CAROL: [u8; 32] = [0xCA; 32];
/// N's last commit, as the driver gives it: Alice's account, read receipts on.
const FIN: Finish = Finish { own_account: ALICE, read_receipts: true };

fn cv(peer: &[u8; 32]) -> [u8; 16] {
    let mut c = [0u8; 16];
    c.copy_from_slice(&peer[..16]);
    c
}

fn store(name: &str) -> Store {
    // a directory of its own for every store: the tests run in parallel
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let k = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("hp-node-linkhistory-{name}-{k}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    Store::create_plain_for_test(&dir, &mut TestRng::seeded(1)).unwrap()
}

fn contact(s: &Store, peer: &[u8; 32]) {
    s.conn().execute("INSERT OR IGNORE INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, 'x', 'x', 1)", [&peer[..]]).unwrap();
}

fn conv(s: &Store, peer: &[u8; 32]) {
    s.conn().execute("INSERT OR IGNORE INTO conversation (conv_id, kind, peer_account_id) VALUES (?1, 1, ?2)", params![&cv(peer)[..], &peer[..]]).unwrap();
}

fn text(sent: u64, parents: Vec<[u8; 8]>, t: &str) -> Vec<u8> {
    ContentObject { ctype: ctype::TEXT, sent_ms: sent, parents, payload: t.as_bytes().to_vec() }.encode().unwrap()
}

/// A text message from `sender` in the conversation with `peer`.
fn msg(s: &Store, peer: &[u8; 32], id: u8, sender: &[u8; 32], received: i64, parents: Vec<[u8; 8]>) {
    let body = text(1_000 + u64::from(id), parents.clone(), &format!("message {id}"));
    s.conn()
        .execute(
            "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state, delivery, graph_pos) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, 1, 2, ?8)",
            params![&cv(peer)[..], &[id; 8][..], &sender[..], &[7u8; 16][..], 1_000 + i64::from(id), received, body, i64::from(id)],
        )
        .unwrap();
    for p in parents {
        s.conn().execute("INSERT INTO message_parent (conv_id, message_id, parent_id) VALUES (?1, ?2, ?3)", params![&cv(peer)[..], &[id; 8][..], &p[..]]).unwrap();
    }
}

fn reaction(s: &Store, peer: &[u8; 32], target: u8, gpos: i64) {
    s.conn()
        .execute("INSERT OR REPLACE INTO reaction (conv_id, target, account, emoji, op, graph_pos) VALUES (?1, ?2, ?3, '👍', 1, ?4)", params![&cv(peer)[..], &[target; 8][..], &BOB[..], gpos])
        .unwrap();
}

/// E's history: Bob (3 messages, the newest activity), Carol (1), and an empty conversation.
fn e_store() -> Store {
    let s = store("e");
    for p in [&BOB, &CAROL, &[0xDD; 32]] {
        contact(&s, p);
        conv(&s, p);
    }
    msg(&s, &BOB, 1, &BOB, 100, vec![]);
    msg(&s, &BOB, 2, &ALICE, 300, vec![[1; 8]]);
    msg(&s, &BOB, 3, &BOB, 500, vec![[2; 8]]);
    reaction(&s, &BOB, 2, 10);
    msg(&s, &CAROL, 4, &CAROL, 200, vec![]);
    s
}

#[test]
fn the_snapshot_orders_conversations_by_activity_and_messages_newest_first() {
    let mut s = e_store();
    let snap = s.transaction(|tx, _| Snapshot::take(tx)).unwrap();
    assert_eq!(snap.plan.iter().map(|p| p.conv_id).collect::<Vec<_>>(), vec![cv(&BOB), cv(&CAROL), cv(&[0xDD; 32])]);
    assert_eq!(snap.plan.iter().map(|p| p.messages).collect::<Vec<_>>(), vec![3, 1, 0]);
    assert_eq!(snap.ids[0], vec![[3; 8], [2; 8], [1; 8]]);
    // a message that arrives after the commit point does not shift the fixed list
    msg(&s, &BOB, 9, &BOB, 900, vec![]);
    assert_eq!(snap.ids[0], vec![[3; 8], [2; 8], [1; 8]]);
}

/// What N's graph in memory holds after an import: the content of each message, by id.
type Mem = std::collections::BTreeMap<Vec<u8>, Vec<u8>>;

fn stored(s: &Store) -> Mem {
    let mut st = s.conn().prepare("SELECT message_id, body FROM message").unwrap();
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|x| x.unwrap()).collect()
}

/// As the engine does with a committed import: its nodes, then the bodies its effects name.
fn take(mem: &mut Mem, n: &Store, out: Imported) {
    for x in out.nodes {
        mem.insert(x.id.to_vec(), x.node.content);
    }
    let now = stored(n);
    for f in out.effects {
        if let Effect::Body { id, .. } = f {
            mem.insert(id.to_vec(), now[&id.to_vec()].clone());
        }
    }
}

/// Runs a whole copy from `e` to `n` through devhistory, with the store side on both ends. N's
/// graph in memory holds after it what its store holds. Every commit has an importer of its own,
/// as when N restarts between any two.
fn copy(e: &mut Store, n: &mut Store, now: u64) -> Importer {
    let snap = e.transaction(|tx, _| Snapshot::take(tx)).unwrap();
    let mut tx_e = HistorySender::with_txn(&snap.plan, 2);
    let mut rx = HistoryReceiver::new(2);
    let mut mem = stored(n);
    loop {
        while tx_e.wants_units() {
            let Some(u) = tx_e.next_unit() else { break };
            e.transaction(|tx, _| snap.load(tx, u, &mut tx_e, now)).unwrap();
        }
        let m = tx_e.next_message().expect("no stall");
        let cs = match m {
            SealedInner::HistoryRecords(r) => rx.on_records(&r).unwrap(),
            SealedInner::HistoryEnd(c) => vec![rx.on_end(c).unwrap()],
            _ => unreachable!(),
        };
        for c in cs {
            let mut imp = Importer::new();
            let out = n.transaction(|tx, _| imp.import(tx, &c.items, c.last.then_some(&FIN))).unwrap();
            take(&mut mem, n, out);
            rx.committed(c.upto).unwrap();
            if tx_e.on_ack(c.upto).unwrap() == Acked::Done {
                assert!(mem == stored(n), "N's graph in memory differs from its store");
                return imp;
            }
        }
    }
}

type Dump = Vec<(Vec<u8>, Vec<u8>, Vec<u8>, i64, i64, i64)>;
type Edges = Vec<(Vec<u8>, Vec<u8>, Vec<u8>)>;
type Reactions = Vec<(Vec<u8>, Vec<u8>, Vec<u8>, String, i64)>;

fn dump(s: &Store) -> (Dump, Edges, Reactions) {
    let mut st = s.conn().prepare("SELECT conv_id, message_id, body, deleted, delivery, graph_pos FROM message ORDER BY conv_id, message_id").unwrap();
    let m = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))).unwrap().map(|x| x.unwrap()).collect();
    let mut st = s.conn().prepare("SELECT conv_id, message_id, parent_id FROM message_parent ORDER BY 1, 2, 3").unwrap();
    let p = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|x| x.unwrap()).collect();
    // a reaction's graph_pos is its own device's (a copied one is -1 on N): not compared
    let mut st = s.conn().prepare("SELECT conv_id, target, account, emoji, op FROM reaction ORDER BY 1, 2, 3, 4").unwrap();
    let r = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).unwrap().map(|x| x.unwrap()).collect();
    (m, p, r)
}

/// A full copy: N ends with E's messages, edges and reactions, row for row; repeating every
/// commit changes nothing.
#[test]
fn a_copy_gives_n_the_same_rows_and_repeating_it_changes_nothing() {
    let mut e = e_store();
    let mut n = store("n1");
    for p in [&BOB, &CAROL, &[0xDD; 32]] {
        contact(&n, p);
    }
    copy(&mut e, &mut n, 0);
    assert_eq!(dump(&n), dump(&e));
    let pos: Vec<i64> = n.conn().prepare("SELECT graph_pos FROM reaction").unwrap().query_map([], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect();
    assert_eq!(pos, vec![-1], "a copied reaction sits below N's own graph");
    copy(&mut e, &mut n, 0);
    assert_eq!(dump(&n), dump(&e), "idempotent");
}

/// A conversation whose contact E removed or blocked (`account::block` removes the contact) is
/// not sent at all.
/// After a restart of E: each conversation goes on behind the last message that N acknowledged, in
/// the first order. Of two received at the same time the order goes on by when they were sent, then
/// by their ids. One that is gone moves nothing, one that came since the commit point is not the
/// copy's, and a contact removed since takes its conversation along.
#[test]
fn after_a_restart_the_snapshot_is_what_n_has_not_got() {
    use crate::linkresume::{out_listed, out_progress};
    let mut s = e_store();
    // Bob: 3, then 7, 6 and 5 received together (6 and 7 sent together, so by id), 2, 1
    for (id, sent) in [(5u8, 40), (6, 50), (7, 50)] {
        msg(&s, &BOB, id, &BOB, 400, vec![]);
        s.conn().execute("UPDATE message SET sent_ms = ?1 WHERE message_id = ?2", params![sent, &[id; 8][..]]).unwrap();
    }
    let dev = [9u8; 16];
    s.conn().execute("INSERT INTO history_out (device_id, th_hs, port, what, last_ms) VALUES (?1, zeroblob(32), 1, 1, 1)", [&dev[..]]).unwrap();
    let snap = s.transaction(|tx, _| Snapshot::take(tx)).unwrap();
    assert_eq!(snap.ids[0], [3u8, 6, 7, 5, 2, 1].map(|i| [i; 8]));
    out_listed(&mut s, &dev, Some(&snap)).unwrap();
    let left = |s: &mut Store| {
        let (snap, left) = s.transaction(|tx, _| Snapshot::left(tx, &dev, snap.max_rowid)).unwrap();
        assert_eq!(snap.plan, left.iter().map(|l| l.plan).collect::<Vec<_>>());
        (snap, left)
    };
    let ids = |s: &Snapshot, c: usize| s.ids[c].iter().map(|i| i[0]).collect::<Vec<_>>();
    let sent = |l: &[ConvLeft]| l.iter().map(|x| x.sent).collect::<Vec<_>>();
    let (n0, l0) = left(&mut s);
    assert_eq!((n0.ids.clone(), sent(&l0)), (snap.ids.clone(), vec![None; 3]), "nothing acknowledged: all of it");
    // N has Bob's row and two messages, and Carol's row
    let u = |conv, index| Unit::Message { conv, index };
    out_progress(&mut s, &dev, Some(&snap), &[u(0, 1), Unit::Row { conv: 1 }], 5).unwrap();
    let (n1, l1) = left(&mut s);
    assert_eq!((ids(&n1, 0), ids(&n1, 1), sent(&l1)), (vec![7, 5, 2, 1], vec![4], vec![Some(2), Some(0), None]));
    // a newer message, and the last acknowledged one is gone: the place stays
    msg(&s, &BOB, 9, &BOB, 450, vec![]);
    s.conn().execute("DELETE FROM message WHERE message_id = ?1", [&[6u8; 8][..]]).unwrap();
    assert_eq!(ids(&left(&mut s).0, 0), [7, 5, 2, 1]);
    // from the second sender on, whose indices start at 0 again: 7 and 5 are with N too
    out_progress(&mut s, &dev, Some(&n1), &[u(0, 1), u(1, 0)], 6).unwrap();
    s.conn().execute("DELETE FROM message WHERE message_id = ?1", [&[2u8; 8][..]]).unwrap();
    let (n2, l2) = left(&mut s);
    assert_eq!((ids(&n2, 0), ids(&n2, 1), sent(&l2)), (vec![1], vec![], vec![Some(4), Some(1), None]));
    // Carol is removed: the others keep their places
    s.conn().execute("DELETE FROM contact WHERE account_id = ?1", [&CAROL[..]]).unwrap();
    let (n3, l3) = left(&mut s);
    assert_eq!((n3.plan.iter().map(|p| p.conv_id).collect::<Vec<_>>(), sent(&l3)), (vec![cv(&BOB), cv(&[0xDD; 32])], vec![Some(4), None]));
    out_progress(&mut s, &dev, Some(&n3), &[Unit::Row { conv: 1 }], 7).unwrap();
    assert_eq!(sent(&left(&mut s).1), [Some(4), Some(0)], "its own row, not Carol's");
}

/// What a device sends to every contact by itself does not move a conversation: only what the user sees in
/// it does. One in which there is nothing to see is as recent as its contact.
#[test]
fn a_key_set_to_everybody_leaves_the_snapshots_order() {
    let mut s = e_store();
    let empty = [0xDD; 32];
    let order = |s: &mut Store| s.transaction(|tx, _| Snapshot::take(tx)).unwrap().plan.iter().map(|p| p.conv_id).collect::<Vec<_>>();
    for (i, p) in [&BOB, &CAROL, &empty].into_iter().enumerate() {
        msg(&s, p, 20 + i as u8, &ALICE, 900 + i as i64, vec![]);
        s.conn().execute("UPDATE message SET content_type = ?1 WHERE message_id = ?2", params![ctype::ADDRESS_KEY_SET, &[20 + i as u8; 8][..]]).unwrap();
    }
    assert_eq!(order(&mut s), [cv(&BOB), cv(&CAROL), cv(&empty)]);
    s.conn().execute("UPDATE contact SET added_ms = 300 WHERE account_id = ?1", [&empty[..]]).unwrap();
    assert_eq!(order(&mut s), [cv(&BOB), cv(&empty), cv(&CAROL)], "met between their messages");
    msg(&s, &CAROL, 30, &CAROL, 600, vec![]);
    assert_eq!(order(&mut s), [cv(&CAROL), cv(&BOB), cv(&empty)]);
}

#[test]
fn the_snapshot_leaves_out_a_conversation_without_a_contact() {
    let mut s = e_store();
    s.conn().execute("DELETE FROM contact WHERE account_id = ?1", [&CAROL[..]]).unwrap();
    let snap = s.transaction(|tx, _| Snapshot::take(tx)).unwrap();
    assert_eq!(snap.plan.iter().map(|p| p.conv_id).collect::<Vec<_>>(), vec![cv(&BOB), cv(&[0xDD; 32])]);
    // nor one of an unproven contact, whose id is E's own (M1a §6.9)
    s.conn().execute("UPDATE contact SET provisional = 1, claimed_account_id = ?2 WHERE account_id = ?1", [&BOB[..], &CAROL[..]]).unwrap();
    let snap = s.transaction(|tx, _| Snapshot::take(tx)).unwrap();
    assert_eq!(snap.plan.iter().map(|p| p.conv_id).collect::<Vec<_>>(), vec![cv(&[0xDD; 32])]);
}

/// A deleted message goes as the store's marker and keeps its edges, not its reactions; an
/// expired one is not sent; a message N already has (newer state) is not overwritten.
#[test]
fn deleted_expired_and_newer_rows_on_n() {
    let mut e = e_store();
    // message 2 deleted (as apply_delete leaves it), message 1 expired
    let marker = ContentObject { ctype: ctype::DELETE, sent_ms: 1_002, parents: vec![[1; 8]], payload: vec![2; 8] }.encode().unwrap();
    e.conn().execute("UPDATE message SET body = ?1, deleted = 1 WHERE message_id = ?2", params![marker, &[2u8; 8][..]]).unwrap();
    e.conn().execute("DELETE FROM reaction WHERE target = ?1", [&[2u8; 8][..]]).unwrap();
    e.conn().execute("UPDATE message SET expires_ms = 50 WHERE message_id = ?1", [&[1u8; 8][..]]).unwrap();
    let mut n = store("n2");
    for p in [&BOB, &CAROL] {
        contact(&n, p);
    }
    // N already has message 3 from Bob, read (delivery 3)
    conv(&n, &BOB);
    msg(&n, &BOB, 3, &BOB, 500, vec![[2; 8]]);
    n.conn().execute("UPDATE message SET delivery = 3 WHERE message_id = ?1", [&[3u8; 8][..]]).unwrap();
    copy(&mut e, &mut n, 100);
    let (m, p, r) = dump(&n);
    assert!(!m.iter().any(|x| x.1 == [1u8; 8]), "the expired message is not copied");
    let two = m.iter().find(|x| x.1 == [2u8; 8]).expect("the deleted message is copied as its marker");
    assert_eq!((two.2.clone(), two.3), (marker, 1));
    assert!(ContentObject::decode(&two.2).is_ok(), "it loads as a graph node");
    assert!(p.iter().any(|x| x.1 == [2u8; 8]), "its edge stays");
    assert!(r.is_empty(), "no reaction to the deleted message");
    let three = m.iter().find(|x| x.1 == [3u8; 8]).unwrap();
    assert_eq!(three.4, 3, "N's newer delivery state is kept");
}

/// A contact removed or blocked on N during the copy is not brought back by a later
/// `Conversation` record, and none of its messages are written.
#[test]
fn a_removed_or_blocked_contact_is_not_revived() {
    let mut e = e_store();
    let mut n = store("n3");
    contact(&n, &BOB);
    contact(&n, &CAROL);
    // Carol was removed on N (no contact row); Bob is blocked
    n.conn().execute("DELETE FROM contact WHERE account_id = ?1", [&CAROL[..]]).unwrap();
    n.conn().execute("INSERT INTO blocklist (account_id, blocked_ms, source) VALUES (?1, 1, 1)", [&BOB[..]]).unwrap();
    copy(&mut e, &mut n, 0);
    let convs: i64 = n.conn().query_row("SELECT count(*) FROM conversation", [], |r| r.get(0)).unwrap();
    let msgs: i64 = n.conn().query_row("SELECT count(*) FROM message", [], |r| r.get(0)).unwrap();
    assert_eq!((convs, msgs), (0, 0));
}

/// The stand-in's point 1: an edit and a delete that reached N live before the copy brought their
/// target are applied to it in the import's transaction.
#[test]
fn held_edits_and_deletes_are_applied_to_copied_messages() {
    let mut e = e_store();
    let mut n = store("n4");
    for p in [&BOB, &CAROL] {
        contact(&n, p);
    }
    conv(&n, &BOB);
    conv(&n, &CAROL);
    // Bob's edit of message 3 and Carol's delete of message 4 came first
    let edit = ContentObject { ctype: ctype::EDIT, sent_ms: 1_010, parents: vec![[3; 8]], payload: [&[3u8; 8][..], b"new words"].concat() }.encode().unwrap();
    let del = ContentObject { ctype: ctype::DELETE, sent_ms: 1_011, parents: vec![[4; 8]], payload: vec![4; 8] }.encode().unwrap();
    for (peer, id, body, sender) in [(&BOB, 0x31u8, &edit, &BOB), (&CAROL, 0x41u8, &del, &CAROL)] {
        n.conn()
            .execute(
                "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state) VALUES (?1, ?2, ?3, ?4, 1010, 1010, 1, ?5, 1)",
                params![&cv(peer)[..], &[id; 8][..], &sender[..], &[7u8; 16][..], body],
            )
            .unwrap();
        let target = if id == 0x31 { [3u8; 8] } else { [4u8; 8] };
        n.conn().execute("INSERT INTO pending_edit (conv_id, message_id, target, body, arrived_ms) VALUES (?1, ?2, ?3, ?4, 1)", params![&cv(peer)[..], &[id; 8][..], &target[..], body]).unwrap();
    }
    copy(&mut e, &mut n, 0);
    let (edited, body3): (i64, Vec<u8>) = n.conn().query_row("SELECT edited, body FROM message WHERE message_id = ?1", [&[3u8; 8][..]], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(edited, 1);
    assert!(String::from_utf8_lossy(&body3).contains("new words"));
    let deleted: i64 = n.conn().query_row("SELECT deleted FROM message WHERE message_id = ?1", [&[4u8; 8][..]], |r| r.get(0)).unwrap();
    assert_eq!(deleted, 1);
    let held: i64 = n.conn().query_row("SELECT count(*) FROM pending_edit", [], |r| r.get(0)).unwrap();
    assert_eq!(held, 0);
}

/// Every message written comes back as a graph node built as `hp_session::store::load` builds it.
#[test]
fn written_messages_come_back_as_graph_nodes() {
    let mut e = e_store();
    let snap = e.transaction(|tx, _| Snapshot::take(tx)).unwrap();
    let mut n = store("n5");
    contact(&n, &BOB);
    let mut tx_e = HistorySender::new(&snap.plan);
    while tx_e.wants_units() {
        let Some(u) = tx_e.next_unit() else { break };
        e.transaction(|tx, _| snap.load(tx, u, &mut tx_e, 0)).unwrap();
    }
    let Some(SealedInner::HistoryRecords(r)) = tx_e.next_message() else { panic!() };
    let mut rx = HistoryReceiver::new(1_000);
    rx.on_records(&r).unwrap();
    let c = rx.on_end(r.len() as u64).unwrap_or_else(|_| panic!("all in one message"));
    let mut imp = Importer::new();
    let done = n.transaction(|tx, _| imp.import(tx, &c.items, None)).unwrap();
    let ids: Vec<[u8; 8]> = done.nodes.iter().map(|x| x.id).collect();
    assert_eq!(ids, vec![[3; 8], [2; 8], [1; 8]], "Bob's three; Carol is not a contact of N here");
    let three = &done.nodes[0];
    assert_eq!(three.peer, BOB);
    assert_eq!(three.node.parents, vec![[2u8; 8]]);
    assert_eq!(three.node.sender_account, BOB);
}

#[test]
fn fresh_reads_the_store_as_it_is_now() {
    let mut e = e_store();
    let marker = ContentObject { ctype: ctype::DELETE, sent_ms: 1_002, parents: vec![[1; 8]], payload: vec![2; 8] }.encode().unwrap();
    e.conn().execute("UPDATE message SET body = ?1, deleted = 1 WHERE message_id = ?2", params![marker, &[2u8; 8][..]]).unwrap();
    e.conn().execute("UPDATE message SET expires_ms = 50 WHERE message_id = ?1", [&[1u8; 8][..]]).unwrap();
    e.conn().execute("UPDATE message SET deleted = 2 WHERE message_id = ?1", [&[4u8; 8][..]]).unwrap();
    let mut f = |id: u8, now: u64| e.transaction(|tx, _| fresh(tx, &cv(if id == 4 { &CAROL } else { &BOB }), &[id; 8], now)).unwrap();
    assert_eq!(f(3, 100), Fresh::Keep);
    assert_eq!(f(2, 100), Fresh::Deleted(marker));
    assert_eq!(f(1, 49), Fresh::Keep);
    assert_eq!(f(1, 50), Fresh::Expired);
    assert_eq!(f(4, 0), Fresh::Expired, "already replaced by the expiry pass");
    assert_eq!(f(9, 0), Fresh::Expired, "gone");
}

// ------------------------------------------------- the stand-in's review of 5ddd558 (a1 to a6)


/// The items of every commit of a copy from `e`, one unit per commit batch of `txn` records.
fn commits(e: &mut Store, txn: u32, now: u64) -> Vec<Vec<HistoryItem>> {
    let snap = e.transaction(|tx, _| Snapshot::take(tx)).unwrap();
    let mut tx_e = HistorySender::with_txn(&snap.plan, txn);
    let mut rx = HistoryReceiver::new(txn);
    let mut v = Vec::new();
    loop {
        while tx_e.wants_units() {
            let Some(u) = tx_e.next_unit() else { break };
            e.transaction(|tx, _| snap.load(tx, u, &mut tx_e, now)).unwrap();
        }
        let cs = match tx_e.next_message().expect("no stall") {
            SealedInner::HistoryRecords(r) => rx.on_records(&r).unwrap(),
            SealedInner::HistoryEnd(c) => vec![rx.on_end(c).unwrap()],
            _ => unreachable!(),
        };
        for c in cs {
            rx.committed(c.upto).unwrap();
            let done = tx_e.on_ack(c.upto).unwrap() == Acked::Done;
            v.push(c.items);
            if done {
                return v;
            }
        }
    }
}

/// N receives `body` live from `sender`: the row as the session commit writes it, then the view
/// rule, with the position N's own graph gives it.
fn live(n: &mut Store, peer: &[u8; 32], id: u8, sender: &[u8; 32], body: &[u8]) {
    let o = ContentObject::decode(body).unwrap();
    conv(n, peer);
    n.conn()
        .execute(
            "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state) VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7, 1)",
            params![&cv(peer)[..], &[id; 8][..], &sender[..], &[7u8; 16][..], o.sent_ms as i64, i64::from(o.ctype), body],
        )
        .unwrap();
    let mut g = hp_session::graph::Graph::default();
    {
        let mut st = n.conn().prepare("SELECT message_id, sender_account_id, body FROM message WHERE conv_id = ?1").unwrap();
        let rows: Vec<(Vec<u8>, Vec<u8>, Vec<u8>)> = st.query_map([&cv(peer)[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|x| x.unwrap()).collect();
        for (i, s, b) in rows {
            let o = ContentObject::decode(&b).unwrap();
            g.add(arr::<8>(&i).unwrap(), Node { sent_ms: o.sent_ms, parents: o.parents.clone(), sender_account: arr::<32>(&s).unwrap(), sender_device: [7; 16], content: b });
        }
    }
    let pos = g.order().iter().position(|x| *x == [id; 8]).unwrap() as i64;
    n.transaction(|tx, _| {
        view::arrive(tx, &view::Arrival { conv: cv(peer), id: [id; 8], sender: *sender, own_account: ALICE, content: body, graph_pos: pos, now_ms: o.sent_ms, read_receipts: true })?;
        Ok(())
    })
    .unwrap();
}

fn react(sent: u64, target: u8, add: bool) -> Vec<u8> {
    let e = "👍".as_bytes();
    let mut p = vec![target; 8];
    p.push(if add { 1 } else { 2 });
    p.push(e.len() as u8);
    p.extend_from_slice(e);
    let b = ContentObject { ctype: ctype::REACTION, sent_ms: sent, parents: vec![[target; 8]], payload: p }.encode().unwrap();
    assert!(hp_wire::session::Content::parse(&ContentObject::decode(&b).unwrap()).is_ok());
    b
}

fn op(n: &Store, target: u8) -> Option<i64> {
    n.conn().query_row("SELECT op FROM reaction WHERE target = ?1 AND account = ?2", params![&[target; 8][..], &BOB[..]], |r| r.get(0)).optional().unwrap()
}

/// a1: the contact is blocked on N after its `Conversation` record was stored.
#[test]
fn a1_a_contact_blocked_mid_copy_gets_no_more_messages() {
    let mut e = e_store();
    let mut n = store("a1");
    contact(&n, &BOB);
    contact(&n, &CAROL);
    let cs = commits(&mut e, 2, 0);
    let mut imp = Importer::new();
    n.transaction(|tx, _| imp.import(tx, &cs[0], None)).unwrap();
    // as `account::block` does
    n.conn().execute("INSERT INTO blocklist (account_id, blocked_ms, source) VALUES (?1, 1, 1)", [&BOB[..]]).unwrap();
    n.conn().execute("DELETE FROM contact WHERE account_id = ?1", [&BOB[..]]).unwrap();
    let count = |n: &Store| -> i64 { n.conn().query_row("SELECT count(*) FROM message WHERE conv_id = ?1", [&cv(&BOB)[..]], |r| r.get(0)).unwrap() };
    let before = count(&n);
    for c in &cs[1..] {
        n.transaction(|tx, _| imp.import(tx, c, None)).unwrap();
    }
    assert_eq!(count(&n), before, "messages of a blocked contact were still written");
}

/// a1b: the conversation goes on N mid-copy (contact removed with its conversation).
#[test]
fn a1b_a_conversation_deleted_mid_copy_does_not_stop_the_copy() {
    let mut e = e_store();
    let mut n = store("a1b");
    contact(&n, &BOB);
    contact(&n, &CAROL);
    let cs = commits(&mut e, 2, 0);
    let mut imp = Importer::new();
    n.transaction(|tx, _| imp.import(tx, &cs[0], None)).unwrap();
    n.conn().execute("DELETE FROM contact WHERE account_id = ?1", [&BOB[..]]).unwrap();
    n.conn().execute("DELETE FROM conversation WHERE conv_id = ?1", [&cv(&BOB)[..]]).unwrap();
    for (i, c) in cs[1..].iter().enumerate() {
        let r = n.transaction(|tx, _| imp.import(tx, c, None));
        assert!(r.is_ok(), "commit {}: {:?}", i + 1, r.err());
    }
}

/// a2: Carol's delete reached E before the message it deletes; the message then reaches N live.
#[test]
fn a2_a_delete_held_on_e_still_deletes_on_n() {
    let mut e = e_store();
    let mut n = store("a2");
    contact(&n, &BOB);
    contact(&n, &CAROL);
    let del = ContentObject { ctype: ctype::DELETE, sent_ms: 2_000, parents: vec![[0x50; 8]], payload: vec![0x50; 8] }.encode().unwrap();
    live(&mut e, &CAROL, 0x51, &CAROL, &del);
    let held: i64 = e.conn().query_row("SELECT count(*) FROM pending_edit", [], |r| r.get(0)).unwrap();
    assert_eq!(held, 1, "E holds it");
    copy(&mut e, &mut n, 0);
    for s in [&mut e, &mut n] {
        live(s, &CAROL, 0x50, &CAROL, &text(1_900, vec![], "a secret sent by mistake"));
    }
    let deleted = |s: &Store| -> i64 { s.conn().query_row("SELECT deleted FROM message WHERE message_id = ?1", [&[0x50u8; 8][..]], |r| r.get(0)).unwrap() };
    assert_eq!(deleted(&e), 1, "control: E shows it deleted");
    assert_eq!(deleted(&n), 1, "N shows a message its sender deleted");
}

/// a3: one body on E that does not decode (z1 on `main` can store one).
#[test]
fn a3_one_bad_body_on_e_does_not_stop_the_copy() {
    let mut e = e_store();
    let mut n = store("a3");
    contact(&n, &BOB);
    contact(&n, &CAROL);
    e.conn().execute("UPDATE message SET body = x'01' WHERE message_id = ?1", [&[2u8; 8][..]]).unwrap();
    let snap = e.transaction(|tx, _| Snapshot::take(tx)).unwrap();
    let mut tx_e = HistorySender::new(&snap.plan);
    let mut rx = HistoryReceiver::default();
    let mut imp = Importer::new();
    while tx_e.wants_units() {
        let Some(u) = tx_e.next_unit() else { break };
        e.transaction(|tx, _| snap.load(tx, u, &mut tx_e, 0)).unwrap();
    }
    while let Some(m) = tx_e.next_message() {
        let cs = match m {
            SealedInner::HistoryRecords(r) => rx.on_records(&r),
            SealedInner::HistoryEnd(c) => rx.on_end(c).map(|c| vec![c]),
            _ => unreachable!(),
        };
        assert!(cs.is_ok(), "N aborts the whole copy: {:?}", cs.err());
        for c in cs.unwrap() {
            n.transaction(|tx, _| imp.import(tx, &c.items, c.last.then_some(&FIN))).unwrap();
        }
    }
    let msgs: i64 = n.conn().query_row("SELECT count(*) FROM message", [], |r| r.get(0)).unwrap();
    assert_eq!(msgs, 3);
}

/// a4: E's positions count messages N never gets (expired ones); Bob takes his reaction back
/// after the copy.
#[test]
fn a4_a_reaction_taken_back_after_the_copy_goes_on_n() {
    let mut e = e_store();
    for id in 0x60..0x70u8 {
        msg(&e, &BOB, id, &BOB, 50, vec![]);
        e.conn().execute("UPDATE message SET deleted = 2, sent_ms = 10 WHERE message_id = ?1", [&[id; 8][..]]).unwrap();
        let b = ContentObject { ctype: ctype::DELETE, sent_ms: 10, parents: vec![], payload: vec![id; 8] }.encode().unwrap();
        e.conn().execute("UPDATE message SET body = ?1 WHERE message_id = ?2", params![b, &[id; 8][..]]).unwrap();
    }
    e.conn().execute("DELETE FROM reaction", []).unwrap();
    live(&mut e, &BOB, 0x30, &BOB, &react(2_000, 2, true));
    let mut n = store("a4");
    contact(&n, &BOB);
    contact(&n, &CAROL);
    copy(&mut e, &mut n, 100);
    assert_eq!(op(&n, 2), Some(1), "the reaction is copied");
    for s in [&mut e, &mut n] {
        live(s, &BOB, 0x31, &BOB, &react(3_000, 2, false));
    }
    assert_eq!(op(&e, 2), Some(2), "control: E shows it taken back");
    assert_eq!(op(&n, 2), Some(2), "N still shows the reaction");
}

/// a4c, control: the same with nothing expired and the copy finished.
#[test]
fn a4c_control_a_reaction_taken_back_with_equal_graphs() {
    let mut e = e_store();
    e.conn().execute("DELETE FROM reaction", []).unwrap();
    live(&mut e, &BOB, 0x30, &BOB, &react(2_000, 2, true));
    let mut n = store("a4c");
    contact(&n, &BOB);
    contact(&n, &CAROL);
    copy(&mut e, &mut n, 100);
    live(&mut n, &BOB, 0x31, &BOB, &react(3_000, 2, false));
    assert_eq!(op(&n, 2), Some(2));
}

/// a4b: the same with nothing expired, while the copy still runs (N holds few messages yet).
#[test]
fn a4b_a_reaction_taken_back_during_the_copy_goes_on_n() {
    let mut e = store("e4b");
    contact(&e, &BOB);
    conv(&e, &BOB);
    for id in 1..=40u8 {
        msg(&e, &BOB, id, &BOB, i64::from(id) * 10, if id == 1 { vec![] } else { vec![[id - 1; 8]] });
    }
    live(&mut e, &BOB, 0x70, &BOB, &react(1_041, 40, true));
    let mut n = store("a4b");
    contact(&n, &BOB);
    let cs = commits(&mut e, 10, 0);
    let mut imp = Importer::new();
    n.transaction(|tx, _| imp.import(tx, &cs[0], None)).unwrap();
    assert_eq!(op(&n, 40), Some(1), "the reaction is copied first (newest first)");
    for s in [&mut e, &mut n] {
        live(s, &BOB, 0x71, &BOB, &react(3_000, 40, false));
    }
    for c in &cs[1..] {
        n.transaction(|tx, _| imp.import(tx, c, None)).unwrap();
    }
    assert_eq!(op(&e, 40), Some(2), "control: E shows it taken back");
    assert_eq!(op(&n, 40), Some(2), "N still shows the reaction");
}

/// a5: Bob's read receipt reaches N between E's load of the message and N's import of it.
#[test]
fn a5_a_receipt_that_comes_before_its_message_is_not_lost() {
    let mut e = e_store();
    let mut n = store("a5");
    contact(&n, &BOB);
    contact(&n, &CAROL);
    let cs = commits(&mut e, 500, 0);
    let rd = [vec![1u8], vec![0, 1], vec![]]
        .iter()
        .filter_map(|h| ContentObject { ctype: ctype::READ, sent_ms: 4_000, parents: vec![[2; 8]], payload: [&h[..], &[2u8; 8][..]].concat() }.encode().ok())
        .find(|b| ContentObject::decode(b).is_ok_and(|o| matches!(hp_wire::session::Content::parse(&o), Ok(hp_wire::session::Content::Read(v)) if v == vec![[2u8; 8]])))
        .expect("the probe's receipt");
    assert!(hp_wire::session::Content::parse(&ContentObject::decode(&rd).unwrap()).is_ok(), "the probe's receipt parses");
    for s in [&mut e, &mut n] {
        live(s, &BOB, 0x32, &BOB, &rd);
    }
    let mut imp = Importer::new();
    for (i, c) in cs.iter().enumerate() {
        n.transaction(|tx, _| imp.import(tx, c, (i + 1 == cs.len()).then_some(&FIN))).unwrap();
    }
    let d = |s: &Store| -> i64 { s.conn().query_row("SELECT delivery FROM message WHERE message_id = ?1", [&[2u8; 8][..]], |r| r.get(0)).unwrap() };
    assert_eq!(d(&e), 3, "control: E shows it read");
    assert_eq!(d(&n), 3, "N never shows it read");
}

/// a6: times of the snapshot, the loads and the import, and what it costs per message.
#[test]
#[ignore]
fn a6_speed() {
    let count: i64 = std::env::var("N").ok().and_then(|v| v.parse().ok()).unwrap_or(100_000);
    let mut e = store("e6");
    let mut n = store("a6");
    let peers: Vec<[u8; 32]> = (1..=50u8).map(|i| { let mut p = [i; 32]; p[0] = 0x80 | i; p }).collect();
    for p in &peers {
        contact(&e, p);
        contact(&n, p);
        conv(&e, p);
    }
    e.transaction(|tx, _| {
        for i in 0..count {
            let p = &peers[(i % 50) as usize];
            let id = (i as u64 + 1).to_be_bytes();
            let parents = if i >= 50 { vec![((i - 50) as u64 + 1).to_be_bytes()] } else { vec![] };
            let b = text(1_000 + i as u64, parents.clone(), &"x".repeat(100));
            tx.execute(
                "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state, delivery, graph_pos) VALUES (?1, ?2, ?3, ?4, ?5, ?5, 1, ?6, 1, 2, ?7)",
                params![&cv(p)[..], &id[..], &p[..], &[7u8; 16][..], 1_000 + i, b, i / 50],
            )?;
            for q in parents {
                tx.execute("INSERT INTO message_parent (conv_id, message_id, parent_id) VALUES (?1, ?2, ?3)", params![&cv(p)[..], &id[..], &q[..]])?;
            }
        }
        Ok(())
    })
    .unwrap();
    let t = std::time::Instant::now();
    let snap = e.transaction(|tx, _| Snapshot::take(tx)).unwrap();
    println!("PROBE snapshot of {count}: {:?}", t.elapsed());
    let mut tx_e = HistorySender::new(&snap.plan);
    let mut rx = HistoryReceiver::default();
    let mut imp = Importer::new();
    let (mut load, mut import, mut bytes) = (std::time::Duration::ZERO, std::time::Duration::ZERO, 0usize);
    'o: loop {
        let t = std::time::Instant::now();
        while tx_e.wants_units() {
            let Some(u) = tx_e.next_unit() else { break };
            e.transaction(|tx, _| snap.load(tx, u, &mut tx_e, 0)).unwrap();
        }
        load += t.elapsed();
        let cs = match tx_e.next_message().expect("no stall") {
            SealedInner::HistoryRecords(r) => {
                bytes += r.iter().map(|x| x.body.len() + 6).sum::<usize>();
                rx.on_records(&r).unwrap()
            }
            SealedInner::HistoryEnd(c) => vec![rx.on_end(c).unwrap()],
            _ => unreachable!(),
        };
        for c in cs {
            let t = std::time::Instant::now();
            n.transaction(|tx, _| imp.import(tx, &c.items, c.last.then_some(&FIN))).unwrap();
            import += t.elapsed();
            rx.committed(c.upto).unwrap();
            if tx_e.on_ack(c.upto).unwrap() == Acked::Done {
                break 'o;
            }
        }
    }
    let mb = bytes as f64 / 1e6;
    println!("PROBE {mb:.1} MB of records; E loads {load:?} ({:.1} MB/s); N imports {import:?} ({:.1} MB/s)", mb / load.as_secs_f64(), mb / import.as_secs_f64());
}

/// The pump's batched reads (`load_wanted`, profile fix (d)) give the sender exactly what the
/// per-unit `load` gives, message for message, with a deleted, an expired and a gone message in
/// the runs and more than one read-ahead run per conversation.
#[test]
fn batched_reads_load_what_single_reads_load() {
    let mut e = store("e-batch");
    let peers: Vec<[u8; 32]> = (1..=3u8).map(|i| [0x40 + i; 32]).collect();
    for p in &peers {
        contact(&e, p);
        conv(&e, p);
    }
    for k in 0..300u32 {
        let p = &peers[(k % 3) as usize];
        let id = (k as u64 + 1).to_be_bytes();
        let b = text(5_000 + u64::from(k), vec![], &format!("m{k}"));
        e.conn()
            .execute(
                "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state, delivery, graph_pos) VALUES (?1, ?2, ?3, ?4, ?5, ?5, 1, ?6, 1, 2, ?7)",
                params![&cv(p)[..], &id[..], &p[..], &[7u8; 16][..], 5_000 + i64::from(k), b, i64::from(k)],
            )
            .unwrap();
        if k > 2 {
            let parent = (k as u64 - 2).to_be_bytes();
            e.conn().execute("INSERT INTO message_parent (conv_id, message_id, parent_id) VALUES (?1, ?2, ?3)", params![&cv(p)[..], &id[..], &parent[..]]).unwrap();
        }
        if k % 7 == 0 {
            e.conn().execute("INSERT INTO reaction (conv_id, target, account, emoji, op, graph_pos) VALUES (?1, ?2, ?3, 'x', 1, 1)", params![&cv(p)[..], &id[..], &p[..]]).unwrap();
        }
    }
    let marker = ContentObject { ctype: ctype::DELETE, sent_ms: 1, parents: vec![], payload: 10u64.to_be_bytes().to_vec() }.encode().unwrap();
    e.conn().execute("UPDATE message SET deleted = 1, body = ?1 WHERE message_id = ?2", params![marker, &10u64.to_be_bytes()[..]]).unwrap();
    e.conn().execute("UPDATE message SET expires_ms = 50 WHERE message_id = ?1", [&20u64.to_be_bytes()[..]]).unwrap();
    e.conn().execute("UPDATE message SET body = x'01' WHERE message_id = ?1", [&30u64.to_be_bytes()[..]]).unwrap();
    // the same message id in two conversations, both within one read-ahead
    for (p, t) in [(&peers[0], "in the first"), (&peers[1], "in the second")] {
        let id = 0xABCDu64.to_be_bytes();
        let b = text(6_000, vec![], t);
        e.conn()
            .execute(
                "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state, delivery, graph_pos) VALUES (?1, ?2, ?3, ?4, 6000, 6000, 1, ?5, 1, 2, 999)",
                params![&cv(p)[..], &id[..], &p[..], &[7u8; 16][..], b],
            )
            .unwrap();
    }
    let snap = e.transaction(|tx, _| Snapshot::take(tx)).unwrap();
    // one copy through single loads, one through batched loads whose calls share one read-ahead
    // (as a pump's do), the same window
    let run = |batched: bool, e: &mut Store| -> Vec<Vec<u8>> {
        let mut s = HistorySender::new(&snap.plan);
        let mut ahead = ReadAhead::default();
        let mut out = Vec::new();
        let mut upto = 0u64;
        loop {
            e.transaction(|tx, _| {
                if batched {
                    snap.load_wanted(tx, &mut s, &mut ahead, 100)
                } else {
                    while s.wants_units() {
                        let Some(u) = s.next_unit() else { break };
                        snap.load(tx, u, &mut s, 100)?;
                    }
                    Ok(())
                }
            })
            .unwrap();
            match s.next_message() {
                Some(SealedInner::HistoryRecords(r)) => {
                    upto += r.len() as u64;
                    out.extend(r.iter().map(|x| [&[x.kind][..], &x.body[..]].concat()));
                }
                Some(SealedInner::HistoryEnd(c)) => {
                    out.push(c.to_be_bytes().to_vec());
                    return out;
                }
                _ => unreachable!(),
            }
            s.on_ack(upto).unwrap();
        }
    };
    let single = run(false, &mut e);
    let batched = run(true, &mut e);
    assert!(single.len() > 300);
    assert_eq!(batched, single, "the same records, in the same order");
}

/// The calls of one pump share what was read ahead: messages of 20 KB, about three to a `load_wanted`
/// call, are each read from the store once. (With a read-ahead per call, 64 were read for every
/// three used.)
#[test]
fn a_pump_reads_each_message_once() {
    let mut e = store("e-once");
    let p = [0x51u8; 32];
    contact(&e, &p);
    conv(&e, &p);
    for k in 0..150u32 {
        let b = text(5_000 + u64::from(k), vec![], &"x".repeat(20_000));
        e.conn()
            .execute(
                "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state, delivery, graph_pos) VALUES (?1, ?2, ?3, ?4, ?5, ?5, 1, ?6, 1, 2, ?7)",
                params![&cv(&p)[..], &u64::from(k + 1).to_be_bytes()[..], &p[..], &[7u8; 16][..], 5_000 + i64::from(k), b, i64::from(k)],
            )
            .unwrap();
    }
    let snap = e.transaction(|tx, _| Snapshot::take(tx)).unwrap();
    let mut s = HistorySender::new(&snap.plan);
    let mut ahead = ReadAhead::default();
    let (mut calls, mut sent) = (0, 0u64);
    // one pump, as `ELink::pump`: load, send what the window allows, until neither moves
    loop {
        e.transaction(|tx, _| snap.load_wanted(tx, &mut s, &mut ahead, 100)).unwrap();
        calls += 1;
        let before = sent;
        while let Some(m) = s.next_message() {
            if let SealedInner::HistoryRecords(r) = m {
                sent += r.len() as u64;
            }
        }
        if sent == before || !s.wants_units() {
            break;
        }
    }
    assert!(calls > 10 && sent >= 150, "{calls} calls, {sent} records: more than one call to a read-ahead");
    assert_eq!(ahead.read, 150, "each message read once in {calls} calls");
}

/// The first round takes 50 messages of each conversation and a read brings 64: what is left of
/// one conversation's run is dropped at the next read, so a pump over many conversations never
/// holds more than one run.
#[test]
fn a_pump_holds_one_run_at_most() {
    let mut e = store("e-one-run");
    for c in 0..12u8 {
        let p = [0x60 + c; 32];
        contact(&e, &p);
        conv(&e, &p);
        for k in 0..70u32 {
            let b = text(5_000 + u64::from(k), vec![], "x");
            e.conn()
                .execute(
                    "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state, delivery, graph_pos) VALUES (?1, ?2, ?3, ?4, ?5, ?5, 1, ?6, 1, 2, ?7)",
                    params![&cv(&p)[..], &u64::from(k + 1).to_be_bytes()[..], &p[..], &[7u8; 16][..], 5_000 + i64::from(k), b, i64::from(k)],
                )
                .unwrap();
        }
    }
    let snap = e.transaction(|tx, _| Snapshot::take(tx)).unwrap();
    let mut s = HistorySender::new(&snap.plan);
    let mut ahead = ReadAhead::default();
    let mut most = 0;
    loop {
        e.transaction(|tx, _| snap.load_wanted(tx, &mut s, &mut ahead, 100)).unwrap();
        most = most.max(ahead.rows.len());
        let mut sent = false;
        while s.next_message().is_some() {
            sent = true;
        }
        if !sent || !s.wants_units() {
            break;
        }
    }
    assert!(ahead.read > 12 * 50, "all the tails in one pump: {}", ahead.read);
    assert!(most <= READ_AHEAD, "{most} messages held");
}

/// B8 with the copy: on N an edit came before its message and is shown in its place. The copy brings
/// the message: it is shown edited, and the edit is no longer shown beside it.
#[test]
fn a_copied_message_replaces_the_edit_shown_in_its_place() {
    let mut e = e_store();
    msg(&e, &BOB, 0x21, &BOB, 9_000, vec![]);
    let mut n = store("n-standin");
    contact(&n, &BOB);
    conv(&n, &BOB);
    let edit = ContentObject { ctype: ctype::EDIT, sent_ms: 9_500, parents: vec![[0x21; 8]], payload: [&[0x21u8; 8][..], b"edited text"].concat() }.encode().unwrap();
    live(&mut n, &BOB, 0x22, &BOB, &edit);
    let shown = |n: &Store, id: u8| view::item(n.conn(), &cv(&BOB), &[id; 8], &ALICE).unwrap();
    assert!(shown(&n, 0x22).is_some_and(|i| i.text == "edited text" && i.edited), "control: shown in its place");
    copy(&mut e, &mut n, 0);
    assert!(shown(&n, 0x22).is_none(), "the edit is still shown beside the message");
    assert!(shown(&n, 0x21).is_some_and(|i| i.text == "edited text" && i.edited));
}

fn edit(sent: u64, target: u8, t: &str) -> Vec<u8> {
    ContentObject { ctype: ctype::EDIT, sent_ms: sent, parents: vec![[target; 8]], payload: [&[target; 8][..], t.as_bytes()].concat() }.encode().unwrap()
}

/// What a store shows in the conversation with Bob for row `id`: its text and whether it is edited.
fn shows(s: &Store, id: u8) -> Option<(String, bool)> {
    view::item(s.conn(), &cv(&BOB), &[id; 8], &ALICE).unwrap().map(|i| (i.text, i.edited))
}

fn n_with_bob(name: &str) -> Store {
    let n = store(name);
    contact(&n, &BOB);
    contact(&n, &CAROL);
    n
}

/// The stand-in's point 5: an edit of a message E does not have is shown in its place on E. After
/// the copy N shows the same; when the message then reaches N, it takes its place back, edited.
#[test]
fn an_edit_shown_in_place_of_a_missing_message_is_shown_on_n_too() {
    let mut e = e_store();
    let mut n = n_with_bob("p5");
    live(&mut e, &BOB, 0x22, &BOB, &edit(9_500, 0x21, "edited text"));
    let want = Some(("edited text".to_string(), true));
    assert_eq!(shows(&e, 0x22), want, "control: E shows it");
    copy(&mut e, &mut n, 0);
    assert_eq!(shows(&n, 0x22), want, "N shows what E shows");
    live(&mut n, &BOB, 0x21, &BOB, &text(9_000, vec![], "first text"));
    assert_eq!(shows(&n, 0x22), None, "the message is here: nothing in its place");
    assert_eq!(shows(&n, 0x21), want);
}

/// Of several edits held for one message, N shows the one E shows, also when they arrived in the
/// same millisecond, and the message ends with that text.
#[test]
fn of_several_copied_edits_n_shows_the_one_e_shows() {
    let mut e = e_store();
    let mut n = n_with_bob("p5-two");
    live(&mut e, &BOB, 0x22, &BOB, &edit(9_500, 0x21, "second text"));
    live(&mut e, &BOB, 0x23, &BOB, &edit(9_500, 0x21, "third text"));
    let third = Some(("third text".to_string(), true));
    assert_eq!((shows(&e, 0x22), shows(&e, 0x23)), (None, third.clone()), "control");
    copy(&mut e, &mut n, 0);
    assert_eq!((shows(&n, 0x22), shows(&n, 0x23)), (None, third.clone()));
    live(&mut n, &BOB, 0x21, &BOB, &text(9_000, vec![], "first text"));
    assert_eq!((shows(&n, 0x21), shows(&n, 0x22), shows(&n, 0x23)), (third, None, None));
}

/// A later edit that N got live stays shown over an older one the copy brings: one row, not two.
#[test]
fn a_later_live_edit_stays_shown_over_a_copied_one() {
    let mut e = e_store();
    let mut n = n_with_bob("p5-live");
    live(&mut e, &BOB, 0x22, &BOB, &edit(9_500, 0x21, "second text"));
    live(&mut n, &BOB, 0x23, &BOB, &edit(9_600, 0x21, "third text"));
    copy(&mut e, &mut n, 0);
    assert_eq!((shows(&n, 0x22), shows(&n, 0x23)), (None, Some(("third text".to_string(), true))));
}

/// The sender's delete of the missing message comes with the copy: an edit N shows in its place
/// goes, as it does when the delete arrives live.
#[test]
fn a_copied_delete_takes_away_the_edit_shown_on_n() {
    let mut e = e_store();
    let mut n = n_with_bob("p5-del");
    let del = ContentObject { ctype: ctype::DELETE, sent_ms: 9_700, parents: vec![[0x21; 8]], payload: vec![0x21; 8] }.encode().unwrap();
    live(&mut e, &BOB, 0x24, &BOB, &del);
    live(&mut n, &BOB, 0x22, &BOB, &edit(9_500, 0x21, "second text"));
    assert!(shows(&n, 0x22).is_some(), "control");
    copy(&mut e, &mut n, 0);
    assert_eq!(shows(&n, 0x22), None);
    let body: Vec<u8> = n.conn().query_row("SELECT body FROM message WHERE message_id = ?1", [&[0x22u8; 8][..]], |r| r.get(0)).unwrap();
    assert!(!String::from_utf8_lossy(&body).contains("second text"), "nor is its text kept");
}

/// An edit goes with the message it edited. That message has disappeared on E, so N does not get
/// it; it must not get its text by the edit either, least of all shown.
#[test]
fn the_edit_of_a_disappeared_message_is_not_copied() {
    for pass in [false, true] {
        let mut e = e_store();
        let mut n = n_with_bob("p5-gone");
        live(&mut e, &BOB, 0x21, &BOB, &text(9_000, vec![], "first text"));
        live(&mut e, &BOB, 0x22, &BOB, &edit(9_500, 0x21, "edited text"));
        e.conn().execute("UPDATE message SET expires_ms = 20000 WHERE message_id = ?1", [&[0x21u8; 8][..]]).unwrap();
        if pass {
            e.transaction(|tx, _| view::expire(tx, 20_000)).unwrap();
        }
        copy(&mut e, &mut n, 20_000);
        let rows: i64 = n.conn().query_row("SELECT count(*) FROM message WHERE message_id IN (?1, ?2)", params![&[0x21u8; 8][..], &[0x22u8; 8][..]], |r| r.get(0)).unwrap();
        assert_eq!((rows, shows(&n, 0x22)), (0, None), "after the expiry pass: {pass}");
        let f = e.transaction(|tx, _| fresh(tx, &cv(&BOB), &[0x22; 8], 20_000)).unwrap();
        assert_eq!(f, Fresh::Expired, "nor at a resume");
    }
}

/// The message can disappear on E between its edit's turn and its own (newest first): the edit
/// goes with the message's expiry, so on N it disappears then too.
#[test]
fn a_copied_edit_expires_with_its_message() {
    let mut e = e_store();
    let mut n = n_with_bob("p5-exp");
    live(&mut e, &BOB, 0x21, &BOB, &text(9_000, vec![], "first text"));
    live(&mut e, &BOB, 0x22, &BOB, &edit(9_500, 0x21, "edited text"));
    e.conn().execute("UPDATE message SET expires_ms = 20000 WHERE message_id = ?1", [&[0x21u8; 8][..]]).unwrap();
    // Bob's edit, at 19 999: by each of the two ways to load
    let one = e.transaction(|tx, _| load_message(tx, &cv(&BOB), &[0x22; 8], 19_999)).unwrap().expect("sent");
    let run = e.transaction(|tx, _| load_batch(tx, &cv(&BOB), &[[0x22; 8]], 19_999)).unwrap().remove(0).1.expect("sent");
    assert_eq!((one.0.expires_ms, run.0.expires_ms), (Some(20_000), Some(20_000)));
    copy(&mut e, &mut n, 19_999);
    n.transaction(|tx, _| view::expire(tx, 20_000)).unwrap();
    let mut st = n.conn().prepare("SELECT body FROM message").unwrap();
    let bodies: Vec<Vec<u8>> = st.query_map([], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect();
    assert!(!bodies.iter().any(|b| String::from_utf8_lossy(b).contains("edited text")), "the text is still on N");
}

fn del(sent: u64, target: u8) -> Vec<u8> {
    ContentObject { ctype: ctype::DELETE, sent_ms: sent, parents: vec![[target; 8]], payload: vec![target; 8] }.encode().unwrap()
}

/// The copy carries no text of a deleted or disappeared message, by its edits either, and of an
/// edited message only the text in force.
#[test]
fn the_copy_carries_no_replaced_or_deleted_text() {
    let mut e = e_store();
    let mut n = n_with_bob("no-text");
    for (m, t) in [(0x21, "text a"), (0x31, "text b"), (0x41, "text c")] {
        live(&mut e, &BOB, m, &BOB, &text(9_000, vec![], t));
        live(&mut e, &BOB, m + 1, &BOB, &edit(9_100, m, &format!("{t} one")));
        live(&mut e, &BOB, m + 2, &BOB, &edit(9_200, m, &format!("{t} two")));
    }
    live(&mut e, &BOB, 0x24, &BOB, &del(9_300, 0x21));
    e.conn().execute("UPDATE message SET expires_ms = 20000 WHERE message_id = ?1", [&[0x31u8; 8][..]]).unwrap();
    e.transaction(|tx, _| view::expire(tx, 20_000)).unwrap();
    copy(&mut e, &mut n, 20_000);
    for s in [&e, &n] {
        for t in ["text a", "text b", "text c one"] {
            assert_eq!(view::found_in(s.conn(), t), Vec::<String>::new(), "{t}");
        }
    }
    assert_eq!(shows(&n, 0x41), Some(("text c two".to_string(), true)));
    assert_eq!(view::found_in(n.conn(), "text c two").len(), 1, "the message's row and its edit's: one column");
}

/// The message was deleted on N, live, before the copy brings an edit of it: the edit's text does
/// not stay, also when the copy never ends.
#[test]
fn an_edit_copied_after_its_message_was_deleted_leaves_no_text() {
    let mut e = e_store();
    let mut n = n_with_bob("late-edit");
    live(&mut e, &BOB, 0x22, &BOB, &edit(9_500, 0x21, "edited text"));
    live(&mut n, &BOB, 0x21, &BOB, &text(9_000, vec![], "first text"));
    live(&mut n, &BOB, 0x24, &BOB, &del(9_700, 0x21));
    let cs = commits(&mut e, 1, 0);
    let mut imp = Importer::new();
    let mut mem = stored(&n);
    for c in &cs[..cs.len() - 1] {
        let out = n.transaction(|tx, _| imp.import(tx, c, None)).unwrap();
        take(&mut mem, &n, out);
    }
    assert!(mem == stored(&n), "N's graph in memory differs from its store");
    assert_eq!(n.conn().query_row("SELECT count(*) FROM message WHERE message_id = ?1", [&[0x22u8; 8][..]], |r| r.get::<_, i64>(0)).unwrap(), 1, "control: copied");
    assert_eq!(view::found_in(n.conn(), "edited text"), Vec::<String>::new());
}

/// N got a later edit live, in force when the copy brings the earlier one: the message keeps the
/// later text and the earlier one does not stay.
#[test]
fn an_earlier_edit_copied_under_a_later_live_one_leaves_no_text() {
    let mut e = e_store();
    let mut n = n_with_bob("under");
    live(&mut e, &BOB, 0x21, &BOB, &text(9_000, vec![], "first text"));
    live(&mut e, &BOB, 0x22, &BOB, &edit(9_500, 0x21, "second text"));
    live(&mut n, &BOB, 0x23, &BOB, &edit(9_600, 0x21, "third text"));
    copy(&mut e, &mut n, 0);
    assert_eq!(shows(&n, 0x21), Some(("third text".to_string(), true)));
    // E's message came edited already; its row and N's own edit hold the text in force
    assert_eq!(view::found_in(n.conn(), "second text"), Vec::<String>::new());
    assert!(!view::found_in(n.conn(), "third text").is_empty());
}

/// E got the edit before its message, so the copy, newest first, brings the message, edited, and
/// then the edit. A later edit reaches N live between the two: the earlier one does not stay.
#[test]
fn an_edit_copied_after_a_later_one_applied_leaves_no_text() {
    let mut e = e_store();
    let mut n = n_with_bob("between");
    live(&mut e, &BOB, 0x22, &BOB, &edit(9_500, 0x21, "second text"));
    live(&mut e, &BOB, 0x21, &BOB, &text(9_000, vec![], "first text"));
    e.conn().execute("UPDATE message SET received_ms = 9600 WHERE message_id = ?1", [&[0x21u8; 8][..]]).unwrap();
    let items: Vec<HistoryItem> = commits(&mut e, 1, 0).into_iter().flatten().collect();
    let at = |id: u8| items.iter().position(|i| matches!(i, HistoryItem::Message(m) if m.message_id == [id; 8])).unwrap();
    let cut = at(0x21) + 1;
    assert!(cut <= at(0x22), "control: the message comes first");
    let mut imp = Importer::new();
    n.transaction(|tx, _| imp.import(tx, &items[..cut], None)).unwrap();
    live(&mut n, &BOB, 0x23, &BOB, &edit(9_700, 0x21, "third text"));
    let mut mem = stored(&n);
    let out = n.transaction(|tx, _| imp.import(tx, &items[cut..], Some(&FIN))).unwrap();
    take(&mut mem, &n, out);
    assert!(mem == stored(&n), "N's graph in memory differs from its store");
    assert_eq!(shows(&n, 0x21), Some(("third text".to_string(), true)));
    assert_eq!(view::found_in(n.conn(), "second text"), Vec::<String>::new());
}

/// Bob reacted on E to a message that neither device has; N already shows Bob's edit in its place,
/// which came live. The copied reaction shows there, and the app is told of what it shows.
#[test]
fn a_copied_reaction_shows_on_the_edit_in_its_messages_place() {
    let mut e = n_with_bob("react-e");
    live(&mut e, &BOB, 0x71, &BOB, &react(2_000, 0x70, true));
    let mut n = n_with_bob("react-n");
    live(&mut n, &BOB, 0x72, &BOB, &edit(3_000, 0x70, "edited"));
    let mut imp = Importer::new();
    let cs = commits(&mut e, 50, 0);
    let mut fx = Vec::new();
    for (i, c) in cs.iter().enumerate() {
        let last = (i + 1 == cs.len()).then_some(&FIN);
        fx.extend(n.transaction(|tx, _| imp.import(tx, c, last)).unwrap().effects);
    }
    let i = crate::view::item(n.conn(), &cv(&BOB), &[0x72; 8], &ALICE).unwrap().unwrap();
    assert_eq!((i.text.as_str(), i.reactions.len()), ("edited", 1));
    assert!(fx.contains(&Effect::Changed { conv: cv(&BOB), id: [0x72; 8] }), "{fx:?}");
}

/// What an own device read, and a receipt of the contact's, that reached N before the history copy
/// brought their messages.
#[test]
fn receipts_kept_before_the_copy_apply_to_what_it_brings() {
    let mut e = e_store();
    e.conn().execute("UPDATE message SET delivery = 0", []).unwrap();
    let mut n = store("kept");
    contact(&n, &BOB);
    contact(&n, &CAROL);
    conv(&n, &BOB);
    n.transaction(|tx, _| crate::view::read_elsewhere(tx, &cv(&BOB), &ALICE, &[[1; 8], [0x99; 8]], 7_000, 9_000).map(|_| ())).unwrap();
    n.conn().execute("INSERT INTO pending_receipt (conv_id, target, kind, at_ms) VALUES (?1, ?2, 2, 1)", params![&cv(&BOB)[..], &[2u8; 8][..]]).unwrap();
    copy(&mut e, &mut n, 0);
    let got: (Option<i64>, i64) = n.conn().query_row("SELECT (SELECT read_ms FROM message WHERE message_id = ?1), (SELECT delivery FROM message WHERE message_id = ?2)", params![&[1u8; 8][..], &[2u8; 8][..]], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(got, (Some(7_000), 2));
    let left: Vec<Vec<u8>> = {
        let mut st = n.conn().prepare("SELECT target FROM pending_receipt").unwrap();
        st.query_map([], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect()
    };
    assert_eq!(left, vec![vec![0x99; 8]], "the one whose message did not come");
}

/// A timer counts from its receiving at the latest, and on a new device that is when the device it
/// was copied from received it, not when the copy came: a message dated after that is under it on
/// both, and one dated before it on neither.
#[test]
fn a_copied_timer_counts_from_when_it_was_first_received() {
    let mut e = store("timer-e");
    let mut n = store("timer-n");
    for s in [&e, &n] {
        contact(s, &BOB);
        conv(s, &BOB);
    }
    msg(&e, &BOB, 1, &BOB, 5_000, vec![]); // sent at 1 001, stands after the timer
    msg(&e, &BOB, 9, &BOB, 5_000, vec![]); // sent at 1 009
    let year = 31_536_000_000u64;
    let on = ContentObject { ctype: ctype::DISAPPEARING, sent_ms: year, parents: vec![], payload: 3_600u32.to_be_bytes().to_vec() }.encode().unwrap();
    e.conn()
        .execute(
            "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state, delivery, graph_pos) VALUES (?1, ?2, ?3, ?4, ?5, 1005, 8, ?6, 1, 2, 0)",
            params![&cv(&BOB)[..], &[8u8; 8][..], &BOB[..], &[7u8; 16][..], year as i64, on],
        )
        .unwrap();
    copy(&mut e, &mut n, 1_000_000);
    for s in [&mut e, &mut n] {
        s.transaction(|tx, _| crate::view::read_messages(tx, &cv(&BOB), &ALICE, &[[1; 8], [9; 8]], 2_000_000).map(|r| assert_eq!(r.len(), 2))).unwrap();
        let mut st = s.conn().prepare("SELECT expires_ms FROM message WHERE content_type = 1 ORDER BY message_id").unwrap();
        let got: Vec<Option<i64>> = st.query_map([], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect();
        assert_eq!(got, vec![None, Some(2_000_000 + 3_600_000)]);
    }
}

/// A reply that came with the history knows what it answers: when that message is deleted on N later,
/// the app is given the reply again, and nothing of the text is in N's store.
#[test]
fn a_copied_reply_follows_the_message_it_answers() {
    let mut e = n_with_bob("reply-e");
    let mut n = n_with_bob("reply-n");
    live(&mut e, &BOB, 0x81, &BOB, &text(2_000, vec![], "a secret question"));
    let reply = ContentObject { ctype: ctype::REPLY, sent_ms: 2_001, parents: vec![[0x81; 8]], payload: [&[0x81u8; 8][..], b"an answer"].concat() }.encode().unwrap();
    live(&mut e, &BOB, 0x82, &ALICE, &reply);
    copy(&mut e, &mut n, 0);
    let quote = |n: &Store| crate::view::item(n.conn(), &cv(&BOB), &[0x82; 8], &ALICE).unwrap().unwrap().reply_to.unwrap().quote;
    assert_eq!(quote(&n), crate::api::Quote::Text { from_me: false, text: "a secret question".into(), edited: false });
    live(&mut n, &BOB, 0x83, &BOB, &del(2_002, 0x81));
    assert_eq!(quote(&n), crate::api::Quote::Deleted);
    assert!(crate::view::found_in(n.conn(), "secret").is_empty());
    let mut fx = Vec::new();
    n.transaction(|tx, _| { fx = crate::view::quotes_of(tx, &[Effect::Changed { conv: cv(&BOB), id: [0x81; 8] }])?; Ok(()) }).unwrap();
    assert_eq!(fx, vec![Effect::Changed { conv: cv(&BOB), id: [0x82; 8] }]);
}
