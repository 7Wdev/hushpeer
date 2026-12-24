//! Tests of the history copy (M5a §2.7): the order, seeks, the window, both ack rules, the
//! receiver's checks, the end, and resumes at any point (L5, L6, L8).

use super::*;

fn cid(i: usize) -> [u8; 16] {
    let mut c = [0u8; 16];
    c[0] = 0xC0;
    c[1] = i as u8;
    c
}

fn row(conv: usize) -> HistoryItem {
    HistoryItem::Conversation { conv_id: cid(conv), kind: 1, peer: [conv as u8 + 1; 32], disappearing_s: 0 }
}

/// A text content object of about `len` bytes (at least its 13-byte head; ASCII, so it parses), as a
/// stored message body is.
fn obj_body(index: u32, len: usize) -> Vec<u8> {
    hp_wire::session::ContentObject { ctype: 1, sent_ms: 1_000 + u64::from(index), parents: vec![], payload: (0..len.saturating_sub(13)).map(|i| b'a' + ((i + index as usize) % 26) as u8).collect() }.encode().unwrap()
}

/// The store's deletion marker for message `id` (as `view::deleted_body` makes it).
fn marker_body(id: [u8; 8]) -> Vec<u8> {
    hp_wire::session::ContentObject { ctype: hp_wire::session::ctype::DELETE, sent_ms: 1_000, parents: vec![[3; 8]], payload: id.to_vec() }.encode().unwrap()
}

fn head(conv: usize, index: u32, body_len: usize) -> MessageHead {
    let mut message_id = [0u8; 8];
    message_id[..4].copy_from_slice(&index.to_be_bytes());
    message_id[7] = conv as u8;
    MessageHead {
        conv_id: cid(conv),
        message_id,
        sender_account: [7; 32],
        sender_device: [8; 16],
        sent_ms: 1_000 + u64::from(index),
        received_ms: 2_000 + u64::from(index),
        content_type: 1,
        state: 1,
        delivery: 2,
        edited: false,
        deleted: false,
        read_ms: None,
        expires_ms: None,
        graph_pos: u64::from(index) + 1,
        body_len: obj_body(index, body_len).len() as u32,
        body: UserText(obj_body(index, body_len)),
    }
}

fn reaction(conv: usize, index: u32) -> HistoryItem {
    HistoryItem::Reaction { conv_id: cid(conv), target: head(conv, index, 0).message_id, account: [9; 32], add: true, graph_pos: 99, emoji: UserText(b":)".to_vec()) }
}

fn edge(conv: usize, index: u32) -> HistoryItem {
    HistoryItem::ParentEdge { conv_id: cid(conv), message_id: head(conv, index, 0).message_id, parent_id: [3; 8] }
}

/// What E's store would give for each unit: every message has one reaction and one parent edge,
/// and a body of `body` bytes.
fn load(s: &mut HistorySender, u: Unit, body: usize) {
    match u {
        Unit::Row { conv } => s.push_row(&row(conv)).unwrap(),
        Unit::Message { conv, index } => s.push_message(&head(conv, index, body), &[reaction(conv, index)], &[edge(conv, index)], 0).unwrap(),
    }
}

fn units(plan: &[ConvPlan]) -> Vec<Unit> {
    let mut s = HistorySender::new(plan);
    let mut v = vec![];
    while let Some(u) = s.next_unit() {
        v.push(u);
    }
    v
}

fn plan(sizes: &[u32]) -> Vec<ConvPlan> {
    sizes.iter().enumerate().map(|(i, &n)| ConvPlan { conv_id: cid(i), messages: n }).collect()
}

/// The order of §2.7: every row with its newest 50, then the rest round-robin, 50 at a time.
#[test]
fn tails_first_then_round_robin() {
    let u = units(&plan(&[3, 120, 60]));
    let mut want = vec![Unit::Row { conv: 0 }];
    want.extend((0..3).map(|i| Unit::Message { conv: 0, index: i }));
    want.push(Unit::Row { conv: 1 });
    want.extend((0..50).map(|i| Unit::Message { conv: 1, index: i }));
    want.push(Unit::Row { conv: 2 });
    want.extend((0..50).map(|i| Unit::Message { conv: 2, index: i }));
    want.extend((50..100).map(|i| Unit::Message { conv: 1, index: i }));
    want.extend((50..60).map(|i| Unit::Message { conv: 2, index: i }));
    want.extend((100..120).map(|i| Unit::Message { conv: 1, index: i }));
    assert_eq!(u, want);
    // an empty conversation still sends its row
    assert_eq!(units(&plan(&[0])), vec![Unit::Row { conv: 0 }]);
}

/// `HistorySeek` sends the rest of that conversation next; a seek for a conversation that is
/// done, or not in the copy, changes nothing; a new seek replaces the old one.
#[test]
fn a_seek_sends_the_rest_of_that_conversation_next() {
    let p = plan(&[60, 60, 60]);
    let mut s = HistorySender::new(&p);
    for _ in 0..3 {
        s.next_unit();
    }
    // conversation 2, not yet started: its row, then all 60, before anything else
    s.seek(&cid(2));
    let mut got = vec![];
    for _ in 0..61 {
        got.push(s.next_unit().unwrap());
    }
    assert_eq!(got[0], Unit::Row { conv: 2 });
    assert!(got[1..].iter().enumerate().all(|(i, u)| *u == Unit::Message { conv: 2, index: i as u32 }));
    // then the normal order goes on where it was (conversation 0's tail)
    assert_eq!(s.next_unit(), Some(Unit::Message { conv: 0, index: 2 }));
    // a seek for a done conversation or an unknown one is ignored
    s.seek(&cid(2));
    s.seek(&cid(9));
    assert_eq!(s.next_unit(), Some(Unit::Message { conv: 0, index: 3 }));
    // a new seek replaces the old one
    s.seek(&cid(0));
    s.seek(&cid(1));
    assert_eq!(s.next_unit(), Some(Unit::Row { conv: 1 }));
    // every unit comes exactly once in all
    let mut all = got;
    all.extend([Unit::Message { conv: 0, index: 2 }, Unit::Message { conv: 0, index: 3 }, Unit::Row { conv: 1 }]);
    while let Some(u) = s.next_unit() {
        all.push(u);
    }
    all.extend([Unit::Row { conv: 0 }, Unit::Message { conv: 0, index: 0 }, Unit::Message { conv: 0, index: 1 }]);
    let mut sorted = all.clone();
    sorted.sort_by_key(|u| match u {
        Unit::Row { conv } => (*conv, 0, 0),
        Unit::Message { conv, index } => (*conv, 1, *index),
    });
    sorted.dedup();
    assert_eq!(sorted.len(), all.len(), "a unit came twice");
    assert_eq!(all.len(), 3 + 180);
}

/// The lockstep copy: E's sender and N's receiver, N's acks delivered at once. `drops` lists the
/// message numbers whose sending drops the link (the message is lost, N resumes from its last
/// commit). Returns what N stored, in order, and the number of commits.
fn lockstep(sizes: &[u32], body: usize, txn: u32, drops: &[usize]) -> (Vec<HistoryItem>, usize) {
    lockstep_gone(sizes, body, txn, drops, &[], &[])
}

/// As [`lockstep`], with messages gone by their turn: `deleted` ones the store no longer has
/// (nothing is pushed for them), `expired` ones whose `expires_ms` passed before the commit point
/// (`now_ms` is 5 000; they carry `expires_ms` 4 000).
fn lockstep_gone(sizes: &[u32], body: usize, txn: u32, drops: &[usize], deleted: &[(usize, u32)], expired: &[(usize, u32)]) -> (Vec<HistoryItem>, usize) {
    let p = plan(sizes);
    let mut e = HistorySender::with_txn(&p, txn);
    let mut n = HistoryReceiver::new(txn);
    let mut stored = vec![];
    let mut commits = 0;
    let mut sent = 0usize;
    for _ in 0..1_000_000 {
        while e.wants_units() {
            let Some(u) = e.next_unit() else { break };
            match u {
                Unit::Message { conv, index } if deleted.contains(&(conv, index)) => {}
                Unit::Message { conv, index } if expired.contains(&(conv, index)) => {
                    let mut h = head(conv, index, body);
                    h.expires_ms = Some(4_000);
                    e.push_message(&h, &[reaction(conv, index)], &[edge(conv, index)], 5_000).unwrap();
                }
                u => load(&mut e, u, body),
            }
        }
        assert!(e.outstanding() <= HISTORY_AHEAD_MAX, "window exceeded");
        let Some(m) = e.next_message() else {
            panic!("stall: E has nothing to send and the copy is not done ({e:?}, {n:?})");
        };
        sent += 1;
        if drops.contains(&sent) {
            let upto = n.resume_upto();
            e.on_resume(upto, |_, _| Fresh::Keep).unwrap();
            continue;
        }
        let cs = match m {
            SealedInner::HistoryRecords(recs) => n.on_records(&recs).unwrap(),
            SealedInner::HistoryEnd(count) => vec![n.on_end(count).unwrap()],
            _ => unreachable!(),
        };
        for c in cs {
            stored.extend(c.items);
            commits += 1;
            n.committed(c.upto).unwrap();
            if e.on_ack(c.upto).unwrap() == Acked::Done {
                assert!(c.last);
                return (stored, commits);
            }
        }
    }
    panic!("the copy did not end");
}

fn count_kind(items: &[HistoryItem], kind: u8) -> usize {
    items.iter().filter(|i| i.kind() == kind).count()
}

#[test]
fn a_copy_reaches_the_end_with_every_item_once() {
    let (items, _) = lockstep(&[3, 120, 60, 0], 40, HISTORY_TXN_RECORDS, &[]);
    assert_eq!(count_kind(&items, hp_wire::devlink::history_kind::CONVERSATION), 4);
    assert_eq!(count_kind(&items, hp_wire::devlink::history_kind::MESSAGE), 183);
    assert_eq!(count_kind(&items, hp_wire::devlink::history_kind::REACTION), 183);
    assert_eq!(count_kind(&items, hp_wire::devlink::history_kind::PARENT_EDGE), 183);
    assert_eq!(count_kind(&items, hp_wire::devlink::history_kind::MESSAGE_MORE), 0, "pieces are joined before storing");
}

/// No history: E's first message is `HistoryEnd { count: 0 }`, and N's final ack is 0.
#[test]
fn no_history_ends_at_once_with_zero() {
    let mut e = HistorySender::new(&[]);
    assert!(!e.wants_units());
    let Some(SealedInner::HistoryEnd(0)) = e.next_message() else { panic!("HistoryEnd(0) first") };
    assert!(e.next_message().is_none(), "HistoryEnd once");
    let mut n = HistoryReceiver::default();
    let c = n.on_end(0).unwrap();
    assert!(c.items.is_empty() && c.upto == 0 && c.last);
    n.committed(0).unwrap();
    assert_eq!(e.on_ack(0).unwrap(), Acked::Done);
}

/// L5/L6: a drop at any point, resumed from N's last commit, gives exactly the copy without
/// drops: nothing lost, nothing twice. Also two drops in a row, and a drop of `HistoryEnd`.
#[test]
fn a_resume_at_any_point_gives_the_same_copy() {
    let sizes = [5, 80, 30];
    let (want, _) = lockstep(&sizes, 20_000, 50, &[]);
    let mut total = 0;
    // count the messages of the full run, to drop at each one and at the end
    {
        let p = plan(&sizes);
        let mut e = HistorySender::with_txn(&p, 50);
        let mut n = HistoryReceiver::new(50);
        loop {
            while e.wants_units() {
                let Some(u) = e.next_unit() else { break };
                load(&mut e, u, 20_000);
            }
            let Some(m) = e.next_message() else { break };
            total += 1;
            let cs = match m {
                SealedInner::HistoryRecords(r) => n.on_records(&r).unwrap(),
                SealedInner::HistoryEnd(c) => vec![n.on_end(c).unwrap()],
                _ => unreachable!(),
            };
            let mut done = false;
            for c in cs {
                n.committed(c.upto).unwrap();
                done |= e.on_ack(c.upto).unwrap() == Acked::Done;
            }
            if done {
                break;
            }
        }
    }
    assert!(total > 20, "{total} messages");
    for d in 1..=total {
        let (got, _) = lockstep(&sizes, 20_000, 50, &[d]);
        assert!(got == want, "drop at message {d} of {total}");
    }
    let (got, _) = lockstep(&sizes, 20_000, 50, &[3, 4, 9]);
    assert!(got == want, "several drops");
}

/// A message body over one record: `Message` plus `MessageMore` pieces, joined on N; and a
/// resume between the pieces, after a commit in the middle of the message, still gives the
/// whole body once.
#[test]
fn long_bodies_are_cut_and_joined_also_across_a_commit_and_a_resume() {
    let body = 64_000; // two records (a body is at most 64 KiB)
    let (want, _) = lockstep(&[2], body, 2, &[]);
    let msgs: Vec<&HistoryItem> = want.iter().filter(|i| i.kind() == hp_wire::devlink::history_kind::MESSAGE).collect();
    assert_eq!(msgs.len(), 2);
    for (k, m) in msgs.iter().enumerate() {
        let HistoryItem::Message(h) = m else { unreachable!() };
        assert_eq!(*h, head(0, k as u32, body), "the whole body, joined");
    }
    for d in 1..6 {
        assert!(lockstep(&[2], body, 2, &[d]).0 == want, "drop at message {d}");
    }
}

/// L8: records of about 60 KB at both transaction sizes reach the end with no stall, and N
/// acknowledges at 2 MiB of encodings, well before 500 (or 5 000) records.
#[test]
fn large_records_never_stall_and_acks_come_at_two_mib() {
    let body = RECORD_BODY_MAX - MESSAGE_HEAD_LEN; // one full record per message body
    for txn in [500, 5_000] {
        let (items, commits) = lockstep(&[120], body, txn, &[]);
        assert_eq!(count_kind(&items, hp_wire::devlink::history_kind::MESSAGE), 120);
        // 120 messages of ~60 KB plus two small records each: ~7.2 MB, so a few commits at 2 MiB
        assert!((3..=6).contains(&commits), "txn {txn}: {commits} commits");
    }
    // and the same with drops
    assert!(lockstep(&[40], body, 500, &[2, 7]).0 == lockstep(&[40], body, 500, &[]).0);
}

/// The 500-record rule: small records are acknowledged every `txn_records`.
#[test]
fn small_records_are_acknowledged_every_txn_records() {
    let mut n = HistoryReceiver::new(500);
    let recs: Vec<Record> = (0..1_200).map(|i| edge(0, i).to_record().unwrap()).collect();
    let cs = n.on_records(&recs).unwrap();
    assert_eq!(cs.iter().map(|c| c.upto).collect::<Vec<_>>(), vec![500, 1_000]);
    assert!(cs.iter().all(|c| c.items.len() == 500));
}

/// The window: with no acks, E never has more than `HISTORY_AHEAD_MAX` of encodings in flight,
/// and goes on once N acknowledges.
#[test]
fn the_window_holds_without_acks_and_opens_on_an_ack() {
    let p = plan(&[200]);
    let mut e = HistorySender::new(&p);
    let body = RECORD_BODY_MAX - MESSAGE_HEAD_LEN;
    let mut sent = 0u64;
    loop {
        while e.wants_units() {
            let Some(u) = e.next_unit() else { break };
            load(&mut e, u, body);
        }
        match e.next_message() {
            Some(SealedInner::HistoryRecords(r)) => sent += r.len() as u64,
            Some(_) => panic!("not the end yet"),
            None => break,
        }
        assert!(e.outstanding() <= HISTORY_AHEAD_MAX);
    }
    assert!(e.outstanding() > HISTORY_AHEAD_MAX - DEVLINK_SEALED_PLAIN_MAX, "the window is used, not left half empty");
    assert!(e.next_message().is_none(), "blocked until an ack");
    e.on_ack(sent).unwrap();
    assert_eq!(e.outstanding(), 0);
    assert!(matches!(e.next_message(), Some(SealedInner::HistoryRecords(_))), "an ack opens the window");
}

/// An ack or resume backwards, or past what E sent, is refused.
#[test]
fn acks_and_resumes_stay_within_what_was_sent() {
    let p = plan(&[3]);
    let mut e = HistorySender::new(&p);
    while e.wants_units() {
        let Some(u) = e.next_unit() else { break };
        load(&mut e, u, 10);
    }
    let Some(SealedInner::HistoryRecords(r)) = e.next_message() else { panic!() };
    let n = r.len() as u64;
    assert!(e.on_ack(n + 1).is_err(), "past what was sent");
    let mut e2 = HistorySender::new(&p);
    while e2.wants_units() {
        let Some(u) = e2.next_unit() else { break };
        load(&mut e2, u, 10);
    }
    e2.next_message();
    e2.on_ack(2).unwrap();
    assert!(e2.on_ack(1).is_err(), "backwards");
    assert!(e2.on_resume(1, |_, _| Fresh::Keep).is_err(), "a resume before the last ack");
    e2.on_resume(2, |_, _| Fresh::Keep).unwrap();
}

/// N refuses a piece out of place: a `MessageMore` with no message, at the wrong offset, of
/// another message, past `body_len`, or anything else between a message and its pieces.
#[test]
fn pieces_out_of_place_are_refused() {
    let h = head(0, 0, 100);
    let mut first = h.clone();
    first.body = UserText(h.body.0[..40].to_vec());
    let msg = HistoryItem::Message(first).to_record().unwrap();
    let more = |offset: u32, len: usize, id: [u8; 8]| {
        let data = h.body.0.get(offset as usize..offset as usize + len).map(|d| d.to_vec()).unwrap_or_else(|| vec![1; len]);
        HistoryItem::MessageMore { conv_id: cid(0), message_id: id, offset, data: UserText(data) }.to_record().unwrap()
    };
    let id = h.message_id;
    let cases: Vec<(&str, Vec<Record>)> = vec![
        ("no message", vec![more(0, 10, id)]),
        ("wrong offset", vec![copy(&msg), more(41, 10, id)]),
        ("another message", vec![copy(&msg), more(40, 10, [9; 8])]),
        ("past body_len", vec![copy(&msg), more(40, h.body.len() - 40 + 1, id)]),
        ("something between", vec![copy(&msg), edge(0, 0).to_record().unwrap()]),
    ];
    for (name, recs) in cases {
        assert!(HistoryReceiver::default().on_records(&recs).is_err(), "{name}");
    }
    // the right pieces join
    let mut n = HistoryReceiver::new(1_000);
    let rest = h.body.len() - 70;
    n.on_records(&[copy(&msg), more(40, 30, id), more(70, rest, id)]).unwrap();
    let c = n.on_end(3).unwrap();
    assert_eq!(c.items.len(), 1);
}

/// `HistoryEnd` whose count is not the last position, or with a message still pending, is
/// refused; nothing is accepted after the end.
#[test]
fn history_end_must_match() {
    let mut n = HistoryReceiver::default();
    n.on_records(&[edge(0, 0).to_record().unwrap(), edge(0, 1).to_record().unwrap()]).unwrap();
    assert!(n.on_end(1).is_err());
    let mut n = HistoryReceiver::default();
    n.on_records(&[edge(0, 0).to_record().unwrap()]).unwrap();
    assert!(n.on_end(2).is_err());
    let mut n = HistoryReceiver::default();
    let h = head(0, 0, 100);
    let mut first = h.clone();
    first.body = UserText(h.body.0[..40].to_vec());
    n.on_records(&[HistoryItem::Message(first).to_record().unwrap()]).unwrap();
    assert!(n.on_end(1).is_err(), "a message still pending");
    let mut n = HistoryReceiver::default();
    n.on_records(&[edge(0, 0).to_record().unwrap()]).unwrap();
    n.on_end(1).unwrap();
    assert!(n.on_records(&[edge(0, 1).to_record().unwrap()]).is_err(), "after the end");
}

/// A message whose `expires_ms` has passed at the commit point is not sent, nor are its
/// reactions and edges.
#[test]
fn expired_messages_are_not_sent() {
    let mut e = HistorySender::new(&plan(&[2]));
    let mut gone = head(0, 0, 10);
    gone.expires_ms = Some(5_000);
    let mut kept = head(0, 1, 10);
    kept.expires_ms = Some(5_001);
    e.push_message(&gone, &[reaction(0, 0)], &[edge(0, 0)], 5_000).unwrap();
    e.push_message(&kept, &[reaction(0, 1)], &[edge(0, 1)], 5_000).unwrap();
    let Some(SealedInner::HistoryRecords(r)) = e.next_message() else { panic!() };
    assert_eq!(r.len(), 3);
    let HistoryItem::Message(m) = HistoryItem::from_record(&r[0]).unwrap() else { panic!() };
    assert_eq!(m.message_id, kept.message_id);
}

/// Commits must be reported in order, and only those made.
#[test]
fn commits_are_reported_in_order() {
    let mut n = HistoryReceiver::new(1);
    let cs = n.on_records(&[edge(0, 0).to_record().unwrap(), edge(0, 1).to_record().unwrap()]).unwrap();
    assert_eq!(cs.len(), 2);
    assert!(n.committed(2).is_err());
    let mut n = HistoryReceiver::new(1);
    n.on_records(&[edge(0, 0).to_record().unwrap(), edge(0, 1).to_record().unwrap()]).unwrap();
    n.committed(1).unwrap();
    n.committed(2).unwrap();
    assert!(n.committed(3).is_err());
    assert_eq!(n.committed_upto(), 2);
}

/// The stand-in's point (issue #1, 19:27Z): a message gone by its turn, deleted from E's store or
/// expired, leaves no gap. Positions are given only to the records E makes, and E sends again from
/// what it kept in memory, so `upto` and `HistoryEnd` stay right, also with a drop and a resume
/// between the snapshot and the message's turn (no Padding record is needed).
#[test]
fn messages_gone_by_their_turn_leave_no_gap_also_across_a_resume() {
    let sizes = [3, 70];
    let deleted = [(1, 10), (1, 55), (0, 2)];
    let expired = [(1, 11), (1, 60)];
    let (want, _) = lockstep_gone(&sizes, 900, 40, &[], &deleted, &expired);
    let msgs = count_kind(&want, hp_wire::devlink::history_kind::MESSAGE);
    assert_eq!(msgs, 73 - 5, "deleted and expired messages are not stored");
    assert_eq!(count_kind(&want, hp_wire::devlink::history_kind::REACTION), msgs, "nor their reactions");
    for d in 1..12 {
        let (got, _) = lockstep_gone(&sizes, 900, 40, &[d], &deleted, &expired);
        assert!(got == want, "drop at message {d}");
    }
    // a conversation whose every message is gone still ends
    let (got, _) = lockstep_gone(&[2], 10, 500, &[1], &[(0, 0)], &[(0, 1)]);
    assert_eq!(got.len(), 1, "only the row");
}

/// The stand-in's point (issue #1, 19:34Z): at a resume, each kept message is checked against the
/// store again. One expired since is left out, with its reactions and edges; one deleted since goes
/// as its deletion marker (no text, no pieces); positions after `upto` are given again, so
/// `HistoryEnd` and the final ack still match.
#[test]
fn a_resume_rechecks_kept_messages_against_the_store() {
    let p = plan(&[6]);
    let mut e = HistorySender::new(&p);
    let mut n = HistoryReceiver::new(1_000);
    let body = 25_000; // three messages are made before the first send
    while e.wants_units() {
        let Some(u) = e.next_unit() else { break };
        load(&mut e, u, body);
    }
    // the first message goes and is acknowledged at once; the next is lost with the link
    let Some(SealedInner::HistoryRecords(r)) = e.next_message() else { panic!() };
    let cs = n.on_records(&r).unwrap();
    assert!(cs.is_empty(), "under both ack rules");
    assert!(r.len() >= 2, "the first message holds more than one record");
    let _lost = e.next_message();
    let upto = n.resume_upto();
    assert_eq!(upto, 0, "nothing committed yet");
    let m1 = head(0, 1, 0).message_id;
    let m2 = head(0, 2, 0).message_id;
    // the store's marker body (any content-object bytes here)
    let marker = marker_body(head(0, 2, 0).message_id);
    let mut asked = vec![];
    e.on_resume(upto, |_, id| {
        asked.push(*id);
        if *id == m1 {
            Fresh::Expired
        } else if *id == m2 {
            Fresh::Deleted(marker.clone())
        } else {
            Fresh::Keep
        }
    })
    .unwrap();
    assert!(asked.contains(&m1) && asked.contains(&m2), "both were kept, so both are checked again ({} asked)", asked.len());
    // from now on the store says the same for messages not loaded yet: m1 has expired, m2 is a
    // deletion marker
    let mut stored = vec![];
    loop {
        while e.wants_units() {
            let Some(u) = e.next_unit() else { break };
            match u {
                Unit::Message { conv, index } if index == 1 => {
                    let mut h = head(conv, index, body);
                    h.expires_ms = Some(0);
                    e.push_message(&h, &[reaction(conv, index)], &[edge(conv, index)], 0).unwrap();
                }
                Unit::Message { conv, index } if index == 2 => {
                    // as the store has it: the marker, no reactions
                    let mut h = head(conv, index, 0);
                    h.deleted = true;
                    h.body = UserText(marker.clone());
                    h.body_len = marker.len() as u32;
                    e.push_message(&h, &[], &[edge(conv, index)], 0).unwrap();
                }
                u => load(&mut e, u, body),
            }
        }
        let Some(m) = e.next_message() else { panic!("stall") };
        let cs = match m {
            SealedInner::HistoryRecords(r) => n.on_records(&r).unwrap(),
            SealedInner::HistoryEnd(c) => vec![n.on_end(c).unwrap()],
            _ => unreachable!(),
        };
        let mut done = false;
        for c in cs {
            stored.extend(c.items);
            n.committed(c.upto).unwrap();
            done |= e.on_ack(c.upto).unwrap() == Acked::Done;
        }
        if done {
            break;
        }
    }
    let msgs: Vec<MessageHead> = stored.iter().filter_map(|i| if let HistoryItem::Message(h) = i { Some(h.clone()) } else { None }).collect();
    assert!(!msgs.iter().any(|h| h.message_id == m1), "the expired message is left out");
    let got = msgs.iter().find(|h| h.message_id == m2).expect("the deleted message goes as its marker");
    assert!(got.deleted && got.body.0 == marker && got.body_len as usize == marker.len(), "the store's marker body");
    let reactions = stored.iter().filter(|i| i.kind() == hp_wire::devlink::history_kind::REACTION).count();
    assert_eq!(reactions, 4, "neither the expired nor the deleted message keeps its reaction");
    assert_eq!(msgs.len(), 5);
    let edges = stored.iter().filter(|i| i.kind() == hp_wire::devlink::history_kind::PARENT_EDGE).count();
    assert_eq!(edges, 5, "the expired message's edge goes with it; the marker keeps its own");
}

// ------------------------------------------------- the stand-in's review of 3f48b51 (x1 to x4)

fn fill(e: &mut HistorySender, body: usize) {
    while e.wants_units() {
        let Some(u) = e.next_unit() else { break };
        load(e, u, body);
    }
}

/// Sends everything; returns the messages, `HistoryEnd` last.
fn send_all(e: &mut HistorySender) -> Vec<SealedInner> {
    let mut v = vec![];
    loop {
        fill(e, 40);
        match e.next_message() {
            Some(m) => v.push(m),
            None => return v,
        }
    }
}

/// x1: exactly HISTORY_TXN_RECORDS records. N's ordinary ack for 500 and its final ack for 500 carry
/// the same number; only the second ends the copy.
#[test]
fn x1_the_final_ack_after_an_ordinary_one_at_the_same_position() {
    let p = plan(&[100, 66]); // 2 rows + 166 * 3 records = 500
    let mut e = HistorySender::new(&p);
    let mut n = HistoryReceiver::default();
    let sent = send_all(&mut e);
    assert!(matches!(sent.last(), Some(SealedInner::HistoryEnd(500))), "500 records");
    let mut acks = vec![];
    for m in sent {
        let cs = match m {
            SealedInner::HistoryRecords(r) => n.on_records(&r).unwrap(),
            SealedInner::HistoryEnd(c) => vec![n.on_end(c).unwrap()],
            _ => unreachable!(),
        };
        for c in cs {
            n.committed(c.upto).unwrap();
            acks.push((c.upto, c.last));
        }
    }
    assert_eq!(acks, vec![(500, false), (500, true)], "N sends two acks with the same number");
    assert_eq!(e.on_ack(500).unwrap(), Acked::Continue, "the ordinary ack does not end the copy");
    assert_eq!(e.on_ack(500).unwrap(), Acked::Done, "the final one does");
}

/// x2: the same, and the link drops after the ordinary ack, before N gets `HistoryEnd`: E still
/// accepts the resume and sends `HistoryEnd` again.
#[test]
fn x2_a_resume_after_the_ordinary_ack_when_history_end_was_lost() {
    let p = plan(&[100, 66]);
    let mut e = HistorySender::new(&p);
    let mut n = HistoryReceiver::default();
    for m in send_all(&mut e) {
        if let SealedInner::HistoryRecords(r) = m {
            for c in n.on_records(&r).unwrap() {
                n.committed(c.upto).unwrap();
                assert_eq!(e.on_ack(c.upto).unwrap(), Acked::Continue, "N has not seen HistoryEnd yet");
            }
        }
    }
    let upto = n.resume_upto();
    e.on_resume(upto, |_, _| Fresh::Keep).expect("N can resume to get HistoryEnd");
    let Some(SealedInner::HistoryEnd(c)) = e.next_message() else { panic!("HistoryEnd again") };
    let fin = n.on_end(c).unwrap();
    n.committed(fin.upto).unwrap();
    assert_eq!(e.on_ack(fin.upto).unwrap(), Acked::Done, "after a resume the counts start again: one ack at the end now");
}

/// x4: a message deleted since has no reactions in E's store (`apply_delete` removes them), so the
/// resume sends its marker and its edges only.
#[test]
fn x4_a_deleted_message_is_sent_again_without_its_reactions() {
    let p = plan(&[3]);
    let mut e = HistorySender::new(&p);
    fill(&mut e, 40);
    let _lost = e.next_message();
    let gone = head(0, 1, 0).message_id;
    e.on_resume(0, |_, id| if *id == gone { Fresh::Deleted(marker_body(gone)) } else { Fresh::Keep }).unwrap();
    let Some(SealedInner::HistoryRecords(r)) = e.next_message() else { panic!() };
    let items: Vec<HistoryItem> = r.iter().map(|r| HistoryItem::from_record(r).unwrap()).collect();
    assert!(items.iter().any(|i| matches!(i, HistoryItem::Message(h) if h.message_id == gone && h.deleted && h.body.0 == marker_body(gone))), "the marker is there");
    assert!(!items.iter().any(|i| matches!(i, HistoryItem::Reaction { target, .. } if *target == gone)), "no reaction to the deleted message");
    assert!(items.iter().any(|i| matches!(i, HistoryItem::ParentEdge { message_id, .. } if *message_id == gone)), "its edge stays");
}

/// x3, N's side: a `Message` whose whole body does not decode as a content object never reaches the
/// store (an empty one, or junk, joined from pieces or not).
#[test]
fn x3_a_message_whose_body_does_not_decode_is_refused() {
    for body in [vec![], vec![0xAB; 40]] {
        let mut h = head(0, 0, 0);
        h.body = UserText(body.clone());
        h.body_len = body.len() as u32;
        let rec = HistoryItem::Message(h).to_record().unwrap();
        assert!(HistoryReceiver::default().on_records(&[rec]).is_err(), "body of {} bytes", body.len());
    }
    // the store's marker is fine
    let mut h = head(0, 0, 0);
    h.deleted = true;
    h.body = UserText(marker_body(h.message_id));
    h.body_len = h.body.len() as u32;
    assert!(HistoryReceiver::default().on_records(&[HistoryItem::Message(h).to_record().unwrap()]).is_ok());
}

/// The fourth point of the review: a message is judged expired at the time it is loaded, not at
/// the commit point.
#[test]
fn expiry_is_judged_when_a_message_is_loaded() {
    let mut e = HistorySender::new(&plan(&[1]));
    let mut h = head(0, 0, 10);
    h.expires_ms = Some(2_000);
    e.push_message(&h, &[], &[], 1_999).unwrap();
    let mut e2 = HistorySender::new(&plan(&[1]));
    e2.push_message(&h, &[], &[], 2_000).unwrap();
    assert!(matches!(e.next_message(), Some(SealedInner::HistoryRecords(r)) if r.len() == 1), "still live at its load");
    assert!(e2.next_message().is_none() || matches!(e2.next_message(), Some(SealedInner::HistoryEnd(_))), "expired by its load");
}

// ------------------------------------------------- the stand-in's review of 864bbb6 (y1, y2)

/// The stand-in's tests on 864bbb6 (issue #1, 20:49Z).
///
/// y1: the ordinary ack at the last position arrives while E still has units to load, and those
/// turn out to have expired, so no record follows. N then sends its final ack.
#[test]
fn y1_the_last_units_have_expired_and_the_ordinary_ack_came_before_they_were_loaded() {
    let p = plan(&[100, 67]); // 2 rows + 166 * 3 records = 500, then one expired message
    let mut e = HistorySender::new(&p);
    let mut n = HistoryReceiver::default();
    let mut acks = vec![];
    for _ in 0..2 + 166 {
        let u = e.next_unit().unwrap();
        load(&mut e, u, 40);
        if !e.wants_units() {
            while let Some(SealedInner::HistoryRecords(r)) = e.next_message() {
                acks.extend(n.on_records(&r).unwrap().iter().map(|c| c.upto));
            }
        }
    }
    while let Some(SealedInner::HistoryRecords(r)) = e.next_message() {
        acks.extend(n.on_records(&r).unwrap().iter().map(|c| c.upto));
    }
    assert_eq!(acks, vec![500], "N's ordinary ack");
    n.committed(500).unwrap();
    assert_eq!(e.on_ack(500).unwrap(), Acked::Continue);
    let Some(Unit::Message { conv, index }) = e.next_unit() else { panic!("one unit is left") };
    let mut h = head(conv, index, 40);
    h.expires_ms = Some(1);
    e.push_message(&h, &[], &[], 2).unwrap();
    assert!(matches!(e.next_message(), Some(SealedInner::HistoryEnd(500))));
    let c = n.on_end(500).unwrap();
    assert!(c.last);
    assert_eq!(e.on_ack(500).unwrap(), Acked::Done, "N's final ack: N has finished and forgotten the resume, E still waits");
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum St {
    Live,
    Deleted,
    Expired,
}

struct Rand(u64);
impl Rand {
    fn n(&mut self, m: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) % m
    }
}

fn deleted_head(conv: usize, index: u32) -> MessageHead {
    let mut h = head(conv, index, 0);
    h.deleted = true;
    h.body = UserText(marker_body(h.message_id));
    h.body_len = h.body.len() as u32;
    h
}

/// One random copy: units loaded, messages, commits and acks each at their own pace, with drops
/// (commits in progress lost or kept), restarts of either end from what it stored, seeks,
/// deletions and expiries at any moment.
fn random_copy(seed: u64) -> std::result::Result<(), String> {
    use std::collections::BTreeMap;
    let mut r = Rand(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    for _ in 0..5 {
        r.n(2);
    }
    let sizes: Vec<u32> = (0..1 + r.n(4)).map(|_| r.n(90) as u32).collect();
    let txn = 1 + r.n(12) as u32;
    let body = match r.n(8) {
        0 => 62_000,
        1 => 30_000,
        _ => 14 + r.n(2_000) as usize,
    };
    let mutate = r.n(3); // 0: never
    let drops = r.n(3);
    let restarts = r.n(2) == 0;
    // E's store: how many messages of each conversation are with N (`None`: not its row either),
    // as of the last ack it wrote; and where the indices of the sender it has now start
    let mut place: Vec<Option<u32>> = vec![None; sizes.len()];
    let mut base: Vec<u32> = vec![0; sizes.len()];
    let mut again = false;
    let p = plan(&sizes);
    let mut state: BTreeMap<(usize, u32), St> = sizes.iter().enumerate().flat_map(|(c, &n)| (0..n).map(move |i| ((c, i), St::Live))).collect();
    let keys: Vec<(usize, u32)> = state.keys().copied().collect();
    let by_id: BTreeMap<[u8; 8], (usize, u32)> = keys.iter().map(|&(c, i)| (head(c, i, 0).message_id, (c, i))).collect();
    let mut e = HistorySender::with_txn(&p, txn);
    let mut n = HistoryReceiver::new(txn);
    let (mut en, mut commits, mut ne) = (VecDeque::new(), VecDeque::new(), VecDeque::new());
    let mut stored: Vec<HistoryItem> = vec![];
    let mut gone: BTreeMap<[u8; 8], St> = BTreeMap::new();
    let mut n_done = false;
    let mut e_done = false;
    let mut idle = 0;
    for _step in 0..400_000 {
        if e_done {
            break;
        }
        if n_done && en.is_empty() && ne.is_empty() && commits.is_empty() {
            return Err(format!("seed {seed}: N has finished and its final ack has arrived, but E still waits ({e:?})"));
        }
        idle += 1;
        if idle > 5_000 {
            return Err(format!("seed {seed}: stall ({e:?}, {n:?})"));
        }
        match r.n(100) {
            0..=39 if e.wants_units() => {
                idle = 0;
                let Some(u) = e.next_unit() else { continue };
                match u {
                    Unit::Row { conv } => e.push_row(&row(conv)).unwrap(),
                    Unit::Message { conv, index } if state[&(conv, base[conv] + index)] == St::Expired => {}
                    Unit::Message { conv, index } => match state[&(conv, base[conv] + index)] {
                        St::Live => {
                            let index = base[conv] + index;
                            e.push_message(&head(conv, index, body), &[reaction(conv, index)], &[edge(conv, index)], 0).unwrap()
                        }
                        _ => {
                            let index = base[conv] + index;
                            e.push_message(&deleted_head(conv, index), &[], &[edge(conv, index)], 0).unwrap()
                        }
                    },
                }
            }
            40..=59 => {
                if let Some(m) = e.next_message() {
                    idle = 0;
                    if let SealedInner::HistoryRecords(rs) = &m {
                        for x in rs {
                            if let HistoryItem::Message(h) = HistoryItem::from_record(x).unwrap() {
                                match gone.get(&h.message_id) {
                                    Some(St::Expired) => return Err(format!("seed {seed}: an expired message was sent after a resume")),
                                    Some(St::Deleted) if !h.deleted => return Err(format!("seed {seed}: a deleted message's text was sent after a resume")),
                                    _ => {}
                                }
                            }
                        }
                    }
                    en.push_back(m);
                }
            }
            60..=74 => {
                if let Some(m) = en.pop_front() {
                    idle = 0;
                    let cs = match m {
                        SealedInner::HistoryRecords(rs) => n.on_records(&rs).map_err(|x| format!("seed {seed}: N refused records: {x:?}"))?,
                        SealedInner::HistoryEnd(c) => vec![n.on_end(c).map_err(|x| format!("seed {seed}: N refused the end: {x:?}"))?],
                        _ => unreachable!(),
                    };
                    commits.extend(cs);
                }
            }
            75..=84 => {
                if let Some(c) = commits.pop_front() {
                    idle = 0;
                    let c: Commit = c;
                    stored.extend(c.items);
                    n.committed(c.upto).unwrap();
                    n_done |= c.last;
                    ne.push_back(c.upto);
                }
            }
            85..=94 => {
                if let Some(a) = ne.pop_front() {
                    idle = 0;
                    e_done = e.on_ack(a).map_err(|x| format!("seed {seed}: E refused ack {a}: {x:?}"))? == Acked::Done;
                    if e_done && !n_done {
                        return Err(format!("seed {seed}: E is done before N"));
                    }
                    // E writes it, or is killed before it does
                    if r.n(6) != 0 {
                        for u in e.progress() {
                            match u {
                                Unit::Row { conv } => place[conv] = Some(place[conv].unwrap_or(0)),
                                Unit::Message { conv, index } => {
                                    let at = base[conv] + index + 1;
                                    if place[conv].is_some_and(|p| p >= at) {
                                        return Err(format!("seed {seed}: a conversation's place went back"));
                                    }
                                    place[conv] = Some(at);
                                }
                            }
                        }
                    }
                }
            }
            95..=96 if mutate > 0 && !keys.is_empty() => {
                let k = keys[r.n(keys.len() as u64) as usize];
                let to = if r.n(2) == 0 { St::Deleted } else { St::Expired };
                if state[&k] != St::Expired {
                    state.insert(k, to);
                }
            }
            97 if !sizes.is_empty() => e.seek(&cid(r.n(sizes.len() as u64) as usize)),
            98 if drops > 0 && r.n(8) == 0 => {
                en.clear();
                ne.clear();
                if r.n(2) == 0 {
                    for c in commits.drain(..) {
                        stored.extend(c.items);
                        n.committed(c.upto).unwrap();
                        n_done |= c.last;
                    }
                }
                commits.clear();
                if n_done {
                    return Ok(()); // the final ack was lost: N is complete and does not resume
                }
                let mut upto = n.resume_upto();
                if restarts && r.n(2) == 0 {
                    n = HistoryReceiver::restored(upto, txn);
                    upto = n.resume_upto();
                }
                if restarts && r.n(2) == 0 {
                    again = true;
                    base = place.iter().map(|p| p.unwrap_or(0)).collect();
                    let left: Vec<ConvLeft> = p.iter().zip(&place).map(|(c, &sent)| ConvLeft { plan: ConvPlan { messages: c.messages - sent.unwrap_or(0), ..*c }, sent }).collect();
                    e = HistorySender::restored(&left, txn);
                    if e.wants_units() || e.next_unit().is_some() || e.next_message().is_some() || e.on_ack(0).is_ok() {
                        return Err(format!("seed {seed}: E goes on before N's resume"));
                    }
                }
                gone.clear();
                e.on_resume(upto, |_, id| match state[&by_id[id]] {
                    St::Live => Fresh::Keep,
                    s @ St::Deleted => {
                        gone.insert(*id, s);
                        Fresh::Deleted(marker_body(*id))
                    }
                    s @ St::Expired => {
                        gone.insert(*id, s);
                        Fresh::Expired
                    }
                })
                .map_err(|x| format!("seed {seed}: E refused the resume at {upto}: {x:?}"))?;
            }
            _ => {}
        }
    }
    if !e_done {
        return Err(format!("seed {seed}: not finished"));
    }
    // what N holds
    let mut seen: BTreeMap<[u8; 8], bool> = BTreeMap::new();
    let mut rows = 0;
    // what comes a second time after a restart of E, N has already: its store leaves it out
    let mut had = std::collections::BTreeSet::new();
    for i in &stored {
        let key = match i {
            HistoryItem::Conversation { conv_id, .. } => (0, *conv_id, [0; 8]),
            HistoryItem::Message(h) => (1, h.conv_id, h.message_id),
            HistoryItem::Reaction { conv_id, target, .. } => (2, *conv_id, *target),
            HistoryItem::ParentEdge { conv_id, message_id, .. } => (3, *conv_id, *message_id),
            HistoryItem::MessageMore { .. } => return Err(format!("seed {seed}: a piece was given to store")),
        };
        if !had.insert(key) && again {
            continue;
        }
        match i {
            HistoryItem::Conversation { .. } => rows += 1,
            HistoryItem::Message(h) => {
                if seen.insert(h.message_id, h.deleted).is_some() {
                    return Err(format!("seed {seed}: a message was stored twice"));
                }
                let (c, ix) = by_id[&h.message_id];
                if !h.deleted && h.body != head(c, ix, body).body {
                    return Err(format!("seed {seed}: a body changed"));
                }
            }
            HistoryItem::Reaction { target, .. } if seen.get(target) != Some(&false) => return Err(format!("seed {seed}: a reaction without its message, or to a deleted one")),
            HistoryItem::ParentEdge { message_id, .. } if !seen.contains_key(message_id) => return Err(format!("seed {seed}: an edge without its message")),
            _ => {}
        }
    }
    if rows != sizes.len() {
        return Err(format!("seed {seed}: {rows} rows for {} conversations", sizes.len()));
    }
    for (k, s) in &state {
        if *s == St::Live && seen.get(&head(k.0, k.1, 0).message_id) != Some(&false) {
            return Err(format!("seed {seed}: a live message is missing"));
        }
    }
    Ok(())
}

/// E restarts between N's commit and its own write: what comes again is only what E had not
/// written, the tails still go first, and positions go on from N's.
#[test]
fn after_a_restart_e_goes_on_behind_what_it_wrote() {
    let p = plan(&[80, 3, 60]);
    let mut e = HistorySender::with_txn(&p, 30);
    let mut n = HistoryReceiver::new(30);
    let mut wrote = vec![];
    let mut upto;
    'copy: loop {
        fill(&mut e, 40);
        let Some(SealedInner::HistoryRecords(r)) = e.next_message() else { panic!("more") };
        for c in n.on_records(&r).unwrap() {
            n.committed(c.upto).unwrap();
            upto = c.upto;
            if upto > 200 {
                break 'copy; // N's last commit, whose ack E never got
            }
            e.on_ack(c.upto).unwrap();
            wrote = e.progress();
        }
    }
    // 3 records a message: row 0 and 50 messages are 151, row 1 and 3 messages 10, row 2, then its
    assert_eq!(upto, 210);
    let u = |conv, index| Unit::Message { conv, index };
    assert_eq!(wrote, vec![u(0, 49), u(1, 2), u(2, 5)], "what the ack at 180, the last one E wrote, brought");
    let left = [
        ConvLeft { plan: ConvPlan { messages: 30, ..p[0] }, sent: Some(50) },
        ConvLeft { plan: ConvPlan { messages: 0, ..p[1] }, sent: Some(3) },
        ConvLeft { plan: ConvPlan { messages: 54, ..p[2] }, sent: Some(6) },
    ];
    let mut e = HistorySender::restored(&left, 30);
    assert!(e.next_unit().is_none() && e.next_message().is_none(), "nothing before Resume");
    e.on_resume(upto, |_, _| panic!("nothing was kept")).unwrap();
    let mut units = vec![];
    while let Some(u) = e.next_unit() {
        units.push(u);
    }
    let mut want: Vec<Unit> = (0..44).map(|index| Unit::Message { conv: 2, index }).collect(); // to 50 of them
    want.extend((0..30).map(|index| Unit::Message { conv: 0, index }));
    want.extend((44..54).map(|index| Unit::Message { conv: 2, index }));
    assert_eq!(units, want);
    // and nothing left at all: the end, at N's position
    let done: Vec<ConvLeft> = p.iter().map(|&plan| ConvLeft { plan: ConvPlan { messages: 0, ..plan }, sent: Some(9) }).collect();
    let mut e = HistorySender::restored(&done, 30);
    e.on_resume(446, |_, _| panic!("nothing was kept")).unwrap();
    assert!(matches!(e.next_message(), Some(SealedInner::HistoryEnd(446))));
    assert_eq!(e.on_ack(446).unwrap(), Acked::Done);
}

/// An `upto` inside a message is not one N can have acknowledged.
#[test]
fn an_ack_or_a_resume_inside_a_message_is_refused() {
    let mut e = HistorySender::with_txn(&plan(&[2]), 1);
    let mut sent = 0;
    fill(&mut e, 64_000);
    while let Some(SealedInner::HistoryRecords(r)) = e.next_message() {
        sent += r.len();
        fill(&mut e, 64_000);
    }
    assert!(sent > 4, "control: the row, two pieces, and the rest");
    assert!(e.on_ack(1).is_ok(), "control: after the row");
    assert!(e.on_ack(2).is_err(), "after the first piece");
    let mut e = HistorySender::with_txn(&plan(&[2]), 1);
    fill(&mut e, 64_000);
    while e.next_message().is_some() {
        fill(&mut e, 64_000);
    }
    assert!(e.on_resume(2, |_, _| Fresh::Keep).is_err(), "a resume there");
}

#[test]
fn y2_random_copies() {
    let mut bad: std::collections::BTreeMap<String, (u32, String)> = Default::default();
    let runs: u64 = std::env::var("HP_RANDOM_COPIES").ok().and_then(|x| x.parse().ok()).unwrap_or(500); // the stand-in ran 20 000 (about 100 s); 500 in the normal suite
    for s in 1..=runs {
        if let Err(x) = random_copy(s) {
            let kind = x.split_once(": ").map(|(_, k)| k.split('(').next().unwrap_or(k).to_string()).unwrap_or_default();
            bad.entry(kind).or_insert((0, x)).0 += 1;
        }
    }
    for (k, (n, x)) in &bad {
        println!("{n} of {runs}: {k} | first: {x}");
    }
    assert!(bad.is_empty());
}
