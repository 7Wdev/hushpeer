//! Where a waiting identity op (M5a §7.7) meets a commit that fails (M3 §5.2), and what the storage
//! refuses to the op itself.

use super::mailbox::{another, answer, ask, asked, comes, mailboxes, release, serves, told, D, NOW};
use super::*;
use hp_store::StoreError;

const DAY: u64 = 86_400_000;

/// The storage takes nothing from here on, or takes everything again.
fn fails(eng: &Engine, on: bool) {
    store(eng).conn().execute_batch(&format!("PRAGMA query_only = {}", u8::from(on))).unwrap();
}

fn commits(eng: &mut Engine) {
    eng.live.as_mut().unwrap().dirty = true;
    eng.commit_and_release();
}

fn holds_a_step(eng: &Engine) -> bool {
    eng.live.as_ref().unwrap().unwritten.is_some()
}

/// Which commit fails, and what follows.
#[derive(Clone, Copy, Debug)]
enum Fails {
    /// The one that stores the object.
    Object { stop: bool },
    /// The one that writes what the object made this account send.
    Sends { stop: bool },
}

const EVERY: [Option<Fails>; 5] = [None, Some(Fails::Object { stop: false }), Some(Fails::Object { stop: true }), Some(Fails::Sends { stop: false }), Some(Fails::Sends { stop: true })];

/// `arrives` puts an object in E's next commit. That one or the next fails, as `how` says; then the
/// storage takes everything again, or E stops first, and what no commit has written comes again.
fn over_a_failure(w: &World, vault: Box<dyn KeyVault + Send>, how: Option<Fails>, prepare: impl Fn(&mut Engine), arrives: impl Fn(&mut Engine)) -> (Engine, tokio::runtime::Runtime) {
    let (mut eng, mut rt) = start(&w.dirs[0], vault, NOW, 1, None);
    prepare(&mut eng);
    eng.commit_and_release();
    assert_eq!(waiting(store(&eng)), 0, "{how:?}");
    let before = snapshot(store(&eng));
    let again = |eng: Engine, rt| start(&w.dirs[0], kill(eng, rt), NOW + 1_000, 2, None);
    if let Some(Fails::Object { stop }) = how {
        fails(&eng, true);
        arrives(&mut eng);
        assert!(holds_a_step(&eng), "{how:?}: control");
        // it stays one step, however often it is tried
        commits(&mut eng);
        assert_eq!((waiting(store(&eng)), snapshot(store(&eng)) == before), (0, true), "{how:?}: nothing is taken");
        if stop {
            (eng, rt) = again(eng, rt);
            assert_eq!((waiting(store(&eng)), snapshot(store(&eng)) == before), (0, true), "{how:?}: nor after a stop");
            arrives(&mut eng);
        } else {
            fails(&eng, false);
            commits(&mut eng);
        }
    } else {
        arrives(&mut eng);
    }
    assert!(!holds_a_step(&eng));
    if let Some(Fails::Sends { stop }) = how {
        let held = waiting(store(&eng));
        fails(&eng, true);
        commits(&mut eng);
        commits(&mut eng);
        assert!(holds_a_step(&eng), "{how:?}: control");
        assert_eq!(waiting(store(&eng)), held, "{how:?}: the rows of the sends wait too");
        if stop {
            (eng, rt) = again(eng, rt);
        } else {
            fails(&eng, false);
        }
    }
    commits(&mut eng);
    commits(&mut eng);
    assert_eq!((waiting(store(&eng)), holds_a_step(&eng)), (0, false), "{how:?}");
    (eng, rt)
}

#[test]
fn a_mailbox_object_is_applied_once_over_a_failed_commit() {
    type Case = (&'static str, u8, Vec<u8>, u8);
    let cases: [Case; 4] = [
        ("ask", ctype::MAILBOX_ASK, ask(5), 0),
        ("release", ctype::MAILBOX_RELEASE, release(), 1),
        ("accept", ctype::MAILBOX_ANSWER, answer(true).unwrap(), 2),
        ("full", ctype::MAILBOX_ANSWER, answer(false).unwrap(), 3),
    ];
    for (what, ct, object, prepared) in cases {
        let mut control = None;
        for (i, how) in EVERY.into_iter().enumerate() {
            let (mut w, vault) = world(&format!("idf-{what}{i}"), 400);
            let prepare = |eng: &mut Engine| match prepared {
                0 => (),
                1 => comes(eng, &w, ctype::MAILBOX_ASK, NOW - 1, &ask(5)),
                2 => asked(eng, &w),
                _ => {
                    asked(eng, &w);
                    another(eng);
                }
            };
            let (eng, rt) = over_a_failure(&w, vault, how, prepare, |eng| comes(eng, &w, ct, NOW, &object));
            let state = (told(&mut w, &eng), serves(store(&eng), &w.cid), mailboxes(store(&eng)));
            let expect = match prepared {
                0 => state.0 == vec![(ctype::MAILBOX_ANSWER, answer(true).unwrap())] && state.1 == Some((true, NOW)),
                1 => state.1 == Some((false, NOW - 1)),
                2 => state.0.is_empty() && state.2 == vec![(w.cid, true)],
                _ => state.0 == vec![(ctype::MAILBOX_RELEASE, release())] && state.2 == vec![(D, false)],
            };
            assert!(expect, "{what}, {how:?}: {state:?}");
            // each send once, each in the same order
            assert_eq!(control.get_or_insert_with(|| state.clone()), &state, "{what}, {how:?}");
            drop(kill(eng, rt));
            w.cleanup();
        }
    }
}

/// C's manifest, prekey record and address key set, by its session: a stop after the failed commit
/// leaves the session as it was, so they open again when they come again.
#[test]
fn a_contacts_identity_is_applied_once_over_a_failed_commit() {
    for (i, how) in EVERY.into_iter().enumerate() {
        let (w, vault) = world(&format!("idf-ctl{i}"), 410);
        let (eng, rt) = over_a_failure(&w, vault, how, |_| (), |eng| to_e(eng, &w.evs, NOW));
        assert!(w.applied(store(&eng)), "{how:?}");
        drop(kill(eng, rt));
        w.cleanup();
    }
}

/// J's request on a single-use link: one contact, one session, one acknowledgement.
#[test]
fn a_contact_request_is_accepted_once_over_a_failed_commit() {
    for (i, how) in EVERY.into_iter().enumerate() {
        let name = format!("idf-req{i}");
        let Own { dirs, vault_e, mut store_e, e, dev_e, store_n, dev_n, mut rng, .. } = linked(&name, 420);
        let jdir = std::env::temp_dir().join(format!("hp-node-{name}-j-{}", std::process::id()));
        let j = joiner(&jdir, &mut rng);
        let req = request(&mut store_e, &e, &j, hp_wire::InviteKind::SingleUse, &mut rng);
        drop((store_e, dev_e, store_n, dev_n));
        let w = World { dirs, cdir: jdir, cid: j.account_id, c1: [0; 16], c2: [0; 16], evs: Vec::new(), payloads: Vec::new(), dev_c: None };
        let before = std::cell::Cell::new(0);
        let (eng, rt) = over_a_failure(&w, Box::new(vault_e), how, |eng| before.set(outbox(store(eng))), |eng| {
            eng.live.as_mut().unwrap().identity.push(IdOp::Request(req.clone(), None));
            commits(eng);
        });
        sessions_with(&eng, &j.account_id, 1, &format!("{how:?}"));
        assert_eq!(outbox(store(&eng)) - before.get(), 1, "{how:?}: the acknowledgement");
        drop(kill(eng, rt));
        w.cleanup();
    }
}

/// The joiner's first message leaves its queue in the commit that writes it. One that fails keeps
/// both, and a flush meanwhile doesn't send it a second time.
#[test]
fn a_first_message_goes_once_over_a_failed_commit() {
    let mut control = None;
    for (i, how) in EVERY.into_iter().enumerate() {
        let (w, vault) = world_as(&format!("idf-first{i}"), 430, Shape::Joining(2));
        let ack = |eng: &mut Engine| {
            eng.live.as_mut().unwrap().identity.push(IdOp::PeerAck(w.cid));
            commits(eng);
        };
        let (mut eng, rt) = over_a_failure(&w, vault, how, |_| (), ack);
        eng.live.as_mut().unwrap().flush_join_queue(&w.cid, NOW, &mut TestRng::seeded(9));
        commits(&mut eng);
        let sent = out_to(store(&eng), &w.cid);
        assert!(sent > 0 && queued(store(&eng)) == 0, "{how:?}");
        assert_eq!(*control.get_or_insert(sent), sent, "{how:?}");
        drop(kill(eng, rt));
        w.cleanup();
    }
}

/// The main commit goes through, and the storage refuses the op's own transaction: the object is
/// still there, and is applied after the next commit.
#[test]
fn what_the_storage_refuses_to_an_op_is_applied_later() {
    let conn = |s: &Store, q: &str| -> i64 { s.conn().query_row(q, [], |r| r.get(0)).unwrap() };
    for kind in 0..6u8 {
        let shape = if kind == 5 { Shape::Joining(2) } else { Shape::Final };
        let (w, vault) = world_as(&format!("idf-op{kind}"), 440, shape);
        let (mut eng, rt) = start(&w.dirs[0], vault, NOW, 1, None);
        match kind {
            2 => comes(&mut eng, &w, ctype::MAILBOX_ASK, NOW - 1, &ask(5)),
            3 | 4 => asked(&mut eng, &w),
            _ => (),
        }
        eng.commit_and_release();
        // a stop before the first op leaves all of them
        eng.cfg.crash = Some(match kind {
            0 => CrashAt::BeforeIdentityOp(1),
            5 => CrashAt::BeforeJoinOp(1),
            _ => CrashAt::BeforeMailboxOp(1),
        });
        eng.crash_n = [0; 10];
        match kind {
            0 => to_e(&mut eng, &w.evs, NOW),
            1 => comes(&mut eng, &w, ctype::MAILBOX_ASK, NOW, &ask(5)),
            2 => comes(&mut eng, &w, ctype::MAILBOX_RELEASE, NOW, &release()),
            3 => comes(&mut eng, &w, ctype::MAILBOX_ANSWER, NOW, &answer(true).unwrap()),
            4 => comes(&mut eng, &w, ctype::MAILBOX_ANSWER, NOW, &answer(false).unwrap()),
            _ => {
                eng.live.as_mut().unwrap().identity.push(IdOp::PeerAck(w.cid));
                commits(&mut eng);
            }
        }
        let n = if kind == 0 { 3 } else { 1 };
        assert_eq!((eng.crashed, waiting(store(&eng))), (true, n), "op {kind}: control");
        (eng.crashed, eng.cfg.crash) = (false, None);
        let done = |s: &Store| match kind {
            0 => w.applied(s),
            1 => serves(s, &w.cid) == Some((true, NOW)),
            2 => serves(s, &w.cid) == Some((false, NOW - 1)),
            3 => mailboxes(s) == vec![(w.cid, true)],
            4 => mailboxes(s).is_empty(),
            _ => conn(s, "SELECT state FROM joining") == 3,
        };
        fails(&eng, true);
        eng.replay_identity(None);
        assert_eq!((done(store(&eng)), waiting(store(&eng))), (false, n), "op {kind}: refused, and still there");
        fails(&eng, false);
        // a commit alone does it, once
        commits(&mut eng);
        assert!(done(store(&eng)), "op {kind}: applied");
        commits(&mut eng);
        assert_eq!((waiting(store(&eng)), eng.live.as_ref().unwrap().ops_refused.len()), (0, 0), "op {kind}");
        drop(kill(eng, rt));
        w.cleanup();
    }
}

/// What the storage can't take now, and what no try will change.
#[test]
fn a_broken_constraint_is_no_refusal_of_the_storage() {
    let (w, vault) = world("idf-err", 450);
    let (eng, rt) = start(&w.dirs[0], vault, NOW, 1, None);
    let e = |q: &str| StoreError::from(store(&eng).conn().execute(q, []).unwrap_err());
    let twice = "INSERT INTO contact SELECT * FROM contact";
    assert!(!e(twice).is_storage());
    fails(&eng, true);
    assert!(e(twice).is_storage());
    drop(kill(eng, rt));
    w.cleanup();
}

/// C's `accept` came in time, and E stopped before it was applied. At its next start the ask may be
/// six days old: C has ended the duty by its own days then (§5.2), since no set of E's names the
/// key. So the time that counts is the one at which it is applied: the ask goes again, once, and only
/// an answer to that makes C a mailbox.
#[test]
fn an_accept_that_waited_over_a_long_stop_asks_again() {
    for (after, stops_again) in [(6 * DAY - 1, false), (6 * DAY, false), (6 * DAY, true)] {
        let what = format!("{after} ms, a second stop {stops_again}");
        let (mut w, vault) = world(&format!("idf-late{after}{stops_again}"), 460);
        let (mut eng, rt) = start(&w.dirs[0], vault, NOW, 1, None);
        asked(&mut eng, &w);
        eng.commit_and_release();
        let key = |eng: &Engine| account::mailbox_asks_now(store(eng)).unwrap().iter().map(|(_, a)| *a.key.expose_secret()).collect::<Vec<_>>();
        let first = key(&eng);
        eng.cfg.crash = Some(CrashAt::BeforeMailboxOp(1));
        eng.crash_n = [0; 10];
        comes(&mut eng, &w, ctype::MAILBOX_ANSWER, NOW + 1, &answer(true).unwrap());
        assert_eq!((eng.crashed, waiting(store(&eng))), (true, 1), "{what}: control");
        let vault = kill(eng, rt);
        let (mut eng, mut rt) = start(&w.dirs[0], vault, NOW + after, 2, None);
        if stops_again {
            assert_eq!(rows(store(&eng)).iter().map(|r| r.2).collect::<Vec<_>>(), vec![i64::from(ctype::MAILBOX_ASK)], "{what}: the ask is owed");
            (eng, rt) = start(&w.dirs[0], kill(eng, rt), NOW + after + 1_000, 3, None);
        }
        eng.commit_and_release();
        assert_eq!(waiting(store(&eng)), 0, "{what}");
        let late = after >= 6 * DAY;
        assert_eq!(mailboxes(store(&eng)), vec![(w.cid, !late)], "{what}");
        let heard: Vec<u8> = told(&mut w, &eng).into_iter().filter(|(c, _)| *c == ctype::MAILBOX_ASK).map(|x| x.0).collect();
        assert_eq!(heard.len(), usize::from(late), "{what}: asked again once");
        if late {
            assert_eq!(key(&eng), first, "{what}: with the same key");
            comes(&mut eng, &w, ctype::MAILBOX_ANSWER, NOW + after + 2_000, &answer(true).unwrap());
            assert_eq!(mailboxes(store(&eng)), vec![(w.cid, true)], "{what}: an answer to the new ask counts");
        }
        drop(kill(eng, rt));
        w.cleanup();
    }
}

/// C's old `accept` and the `false` it sent when it ended the duty wait together: D takes the slot,
/// and a second stop before the sends leaves no ask to C behind.
#[test]
fn an_old_accept_and_the_false_after_it_wait_together() {
    let (mut w, vault) = world("idf-both", 470);
    let (mut eng, rt) = start(&w.dirs[0], vault, NOW, 1, None);
    asked(&mut eng, &w);
    another(&mut eng);
    eng.commit_and_release();
    eng.cfg.crash = Some(CrashAt::BeforeMailboxOp(1));
    eng.crash_n = [0; 10];
    let live = eng.live.as_mut().unwrap();
    live.identity.push(IdOp::Mailbox(w.cid, ctype::MAILBOX_ANSWER, NOW, zeroize::Zeroizing::new(answer(true).unwrap())));
    comes(&mut eng, &w, ctype::MAILBOX_ANSWER, NOW + 1, &answer(false).unwrap());
    assert_eq!((eng.crashed, waiting(store(&eng))), (true, 2), "control");
    let late = NOW + 10 * DAY;
    let vault = kill(eng, rt);
    let (mut eng, rt) = start(&w.dirs[0], vault, late, 2, None);
    // (D was here lately)
    assert!(waiting(store(&eng)) >= 2, "the sends wait");
    let c_out = mailboxes(store(&eng)).iter().all(|m| m.0 != w.cid);
    assert!(c_out, "C has the slot no more");
    eng.live.as_mut().unwrap().dirty = false;
    let vault = kill(eng, rt);
    let (mut eng, rt) = start(&w.dirs[0], vault, late + 1_000, 3, None);
    eng.commit_and_release();
    assert_eq!(waiting(store(&eng)), 0);
    assert_eq!(told(&mut w, &eng), vec![(ctype::MAILBOX_RELEASE, release())], "its release alone, no ask");
    drop(kill(eng, rt));
    w.cleanup();
}

/// The step that finds the disk full is written with the reserve's room (M1a §2.9): what it stored
/// of an ask is applied at once, and the answer waits in the outbox.
#[test]
fn an_ask_in_the_step_that_fills_the_disk_is_applied() {
    let (mut w, vault) = world("idf-full", 480);
    let (mut eng, rt) = start(&w.dirs[0], vault, NOW, 1, None);
    commits(&mut eng);
    let live = eng.live.as_mut().unwrap();
    // no page of the file is free
    live.store.conn().execute_batch("VACUUM").unwrap();
    live.store.make_reserve(&mut TestRng::seeded(3)).unwrap();
    live.store.fill_disk_for_test(true);
    for _ in 0..40 {
        live.send_quiet(&w.cid, ctype::MAILBOX_RELEASE, release(), NOW, &mut TestRng::seeded(4));
    }
    comes(&mut eng, &w, ctype::MAILBOX_ASK, NOW, &ask(5));
    let live = eng.live.as_ref().unwrap();
    assert_eq!((live.disk_full(), live.unwritten.is_some(), live.store.has_reserve()), (true, false, false), "control");
    assert_eq!((serves(store(&eng), &w.cid), waiting(store(&eng))), (Some((true, NOW)), 1), "served, and the answer is owed");
    commits(&mut eng);
    assert_eq!(waiting(store(&eng)), 0);
    let answers = told(&mut w, &eng).into_iter().filter(|x| x.0 == ctype::MAILBOX_ANSWER).count();
    assert_eq!(answers, 1);
    drop(kill(eng, rt));
    w.cleanup();
}

fn tries(s: &Store) -> Vec<i64> {
    let mut st = s.conn().prepare("SELECT tries FROM identity_pending ORDER BY id").unwrap();
    st.query_map([], |r| r.get(0)).unwrap().flatten().collect()
}

/// C's manifest, prekey record and address key set wait, and E stopped before the first op.
fn three_wait(name: &str, seed: u64) -> (World, Engine, tokio::runtime::Runtime) {
    let (w, vault) = world(name, seed);
    let (mut eng, rt) = start(&w.dirs[0], vault, NOW, 1, Some(CrashAt::BeforeIdentityOp(1)));
    to_e(&mut eng, &w.evs, NOW);
    assert_eq!((eng.crashed, tries(store(&eng))), (true, vec![0, 0, 0]), "control");
    (w, eng, rt)
}

/// The stand-in, 8116426101: an op that stops the process does so at two starts, and the third gives it up.
/// What waits behind it is applied then, and the object can come again.
#[test]
fn an_op_that_stops_the_process_is_given_up_at_the_third_start() {
    let (w, eng, rt) = three_wait("idf-tries", 490);
    let mut vault = kill(eng, rt);
    for k in 1..=2 {
        let (eng, rt) = start(&w.dirs[0], vault, NOW + k, k, Some(CrashAt::OpAtStart(1)));
        assert_eq!((eng.crashed, tries(store(&eng))), (true, vec![k as i64, 0, 0]), "start {k}: those behind it had no try");
        vault = kill(eng, rt);
    }
    let (mut eng, rt) = start(&w.dirs[0], vault, NOW + 3, 3, None);
    assert_eq!(waiting(store(&eng)), 0);
    let spk: u32 = store(&eng).conn().query_row("SELECT spk_id FROM prekey WHERE account_id = ?1 AND device_id = ?2", params![&w.cid[..], &w.c1[..]], |r| r.get(0)).unwrap();
    assert_eq!((spk, w.applied(store(&eng))), (2, false), "the prekey record, not the manifest");
    // the manifest comes again: nothing of the first one is in its way
    eng.live.as_mut().unwrap().identity.push(IdOp::Control(w.cid, ctype::MANIFEST, zeroize::Zeroizing::new(w.payloads[0].clone()), Some(w.c1)));
    commits(&mut eng);
    commits(&mut eng);
    assert_eq!((w.applied(store(&eng)), waiting(store(&eng))), (true, 0));
    drop(kill(eng, rt));
    w.cleanup();
}

/// What the storage refuses is no try, at however many starts: neither when it refuses the count,
/// nor when it takes that and refuses the op.
#[test]
fn an_op_that_the_storage_refuses_is_kept_over_many_starts() {
    for full in [false, true] {
        let (w, mut eng, rt) = three_wait(&format!("idf-kept{full}"), 500);
        (eng.crashed, eng.cfg.crash) = (false, None);
        if full {
            let live = eng.live.as_mut().unwrap();
            // no page of the file is free
            live.store.conn().execute_batch("VACUUM").unwrap();
            live.store.fill_disk_for_test(true);
        } else {
            fails(&eng, true);
        }
        for k in 0..5 {
            // as a start does it
            eng.live.as_mut().unwrap().ops_refused.clear();
            eng.replay_identity(None);
            let left = rows(store(&eng));
            assert_eq!(left.first().map(|r| r.2), Some(i64::from(ctype::MANIFEST)), "full {full}, start {k}");
            assert_eq!(tries(store(&eng)), vec![0; left.len()], "full {full}, start {k}");
            assert!(!w.applied(store(&eng)));
        }
        eng.live.as_mut().unwrap().store.fill_disk_for_test(false);
        fails(&eng, false);
        // the next commit runs them, without a start
        commits(&mut eng);
        commits(&mut eng);
        assert_eq!((w.applied(store(&eng)), waiting(store(&eng))), (true, 0), "full {full}");
        drop(kill(eng, rt));
        w.cleanup();
    }
}
