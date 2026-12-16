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

/// Runs a whole copy from `e` to `n` through devhistory, with the store side on both ends.
fn copy(e: &mut Store, n: &mut Store, now: u64) -> Importer {
    let snap = e.transaction(|tx, _| Snapshot::take(tx)).unwrap();
    let mut tx_e = HistorySender::new(&snap.plan);
    let mut rx = HistoryReceiver::default();
    let mut imp = Importer::new();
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
            n.transaction(|tx, _| imp.import(tx, &c.items)).unwrap();
            rx.committed(c.upto).unwrap();
            if tx_e.on_ack(c.upto).unwrap() == Acked::Done {
                return imp;
            }
        }
    }
}

type Dump = Vec<(Vec<u8>, Vec<u8>, Vec<u8>, i64, i64, i64)>;
type Edges = Vec<(Vec<u8>, Vec<u8>, Vec<u8>)>;
type Reactions = Vec<(Vec<u8>, Vec<u8>, i64)>;

fn dump(s: &Store) -> (Dump, Edges, Reactions) {
    let mut st = s.conn().prepare("SELECT conv_id, message_id, body, deleted, delivery, graph_pos FROM message ORDER BY conv_id, message_id").unwrap();
    let m = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))).unwrap().map(|x| x.unwrap()).collect();
    let mut st = s.conn().prepare("SELECT conv_id, message_id, parent_id FROM message_parent ORDER BY 1, 2, 3").unwrap();
    let p = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|x| x.unwrap()).collect();
    let mut st = s.conn().prepare("SELECT conv_id, target, graph_pos FROM reaction ORDER BY 1, 2").unwrap();
    let r = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|x| x.unwrap()).collect();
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
    copy(&mut e, &mut n, 0);
    assert_eq!(dump(&n), dump(&e), "idempotent");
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
    let done = n.transaction(|tx, _| imp.import(tx, &c.items)).unwrap();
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
