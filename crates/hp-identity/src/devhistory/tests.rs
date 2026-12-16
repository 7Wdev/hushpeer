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
        body_len: body_len as u32,
        body: UserText((0..body_len).map(|i| (i as u8) ^ (index as u8)).collect()),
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
        Unit::Message { conv, index } => s.push_message(&head(conv, index, body), &[reaction(conv, index)], &[edge(conv, index)]).unwrap(),
    }
}

fn units(plan: &[ConvPlan]) -> Vec<Unit> {
    let mut s = HistorySender::new(plan, 0);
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
    let mut s = HistorySender::new(&p, 0);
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
    let mut e = HistorySender::new(&p, 5_000);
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
                    e.push_message(&h, &[reaction(conv, index)], &[edge(conv, index)]).unwrap();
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
    let mut e = HistorySender::new(&[], 0);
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
        let mut e = HistorySender::new(&p, 0);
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
    let body = 150_000; // three records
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
    let mut e = HistorySender::new(&p, 0);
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
    let mut e = HistorySender::new(&p, 0);
    while e.wants_units() {
        let Some(u) = e.next_unit() else { break };
        load(&mut e, u, 10);
    }
    let Some(SealedInner::HistoryRecords(r)) = e.next_message() else { panic!() };
    let n = r.len() as u64;
    assert!(e.on_ack(n + 1).is_err(), "past what was sent");
    let mut e2 = HistorySender::new(&p, 0);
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
    let more = |offset: u32, len: usize, id: [u8; 8]| HistoryItem::MessageMore { conv_id: cid(0), message_id: id, offset, data: UserText(vec![1; len]) }.to_record().unwrap();
    let id = h.message_id;
    let cases: Vec<(&str, Vec<Record>)> = vec![
        ("no message", vec![more(0, 10, id)]),
        ("wrong offset", vec![copy(&msg), more(41, 10, id)]),
        ("another message", vec![copy(&msg), more(40, 10, [9; 8])]),
        ("past body_len", vec![copy(&msg), more(40, 61, id)]),
        ("something between", vec![copy(&msg), edge(0, 0).to_record().unwrap()]),
    ];
    for (name, recs) in cases {
        assert!(HistoryReceiver::default().on_records(&recs).is_err(), "{name}");
    }
    // the right pieces join
    let mut n = HistoryReceiver::new(1_000);
    n.on_records(&[copy(&msg), more(40, 30, id), more(70, 30, id)]).unwrap();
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
    let mut e = HistorySender::new(&plan(&[2]), 5_000);
    let mut gone = head(0, 0, 10);
    gone.expires_ms = Some(5_000);
    let mut kept = head(0, 1, 10);
    kept.expires_ms = Some(5_001);
    e.push_message(&gone, &[reaction(0, 0)], &[edge(0, 0)]).unwrap();
    e.push_message(&kept, &[reaction(0, 1)], &[edge(0, 1)]).unwrap();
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
    let mut e = HistorySender::new(&p, 0);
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
    let mut asked = vec![];
    e.on_resume(upto, |_, id| {
        asked.push(*id);
        if *id == m1 {
            Fresh::Expired
        } else if *id == m2 {
            Fresh::Deleted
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
                    e.push_message(&h, &[reaction(conv, index)], &[edge(conv, index)]).unwrap();
                }
                Unit::Message { conv, index } if index == 2 => {
                    let mut h = head(conv, index, 0);
                    h.deleted = true;
                    e.push_message(&h, &[reaction(conv, index)], &[edge(conv, index)]).unwrap();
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
    let marker = msgs.iter().find(|h| h.message_id == m2).expect("the deleted message goes as its marker");
    assert!(marker.deleted && marker.body.is_empty() && marker.body_len == 0);
    assert_eq!(msgs.len(), 5);
    let edges = stored.iter().filter(|i| i.kind() == hp_wire::devlink::history_kind::PARENT_EDGE).count();
    assert_eq!(edges, 5, "the expired message's edge goes with it; the marker keeps its own");
}
