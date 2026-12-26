//! M3 §5.2: a commit that fails has taken nothing (orch, issue #1, 7975627787). Two contacts' real
//! engines, stores, sessions and routers; the test plays the links. `Side::fails` is the storage
//! that takes nothing.

use super::backup_tests::{pair, Node, Pair};
use super::*;
use std::sync::atomic::Ordering;

const STEP: u64 = 250;

impl Node {
    fn fails(&mut self, on: bool) {
        self.live().store.conn().execute_batch(&format!("PRAGMA query_only = {}", u8::from(on))).unwrap();
    }
    /// The step whose commit fails for want of storage.
    fn block(&mut self) {
        self.fails(true);
        self.live().dirty = true;
        let texts = self.texts().len();
        self.e.commit_and_release();
        assert!(!self.live().dirty && self.texts().len() == texts, "control: the commit failed");
    }
    fn says(&mut self, to: &[u8; 32], text: &str) {
        self.command(7, Command::SendText { conv: ConvId(conv_of(to)), text: text.into(), reply_to: None, preview: None });
    }
    fn command(&mut self, id: CommandId, c: Command) {
        self.e.input(EngineInput::Command(id, c));
    }
    /// The texts here, in the order shown, with how far they got.
    fn texts(&mut self) -> Vec<(String, i64)> {
        let c = self.live().store.conn();
        let mut st = c.prepare("SELECT body, delivery FROM message WHERE content_type = 1 ORDER BY graph_pos, sent_ms").unwrap();
        st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get(1)?)))
            .unwrap()
            .map(|x| {
                let (b, d) = x.unwrap();
                (String::from_utf8(ContentObject::decode(&b).unwrap().payload.clone()).unwrap(), d)
            })
            .collect()
    }
    fn words(&mut self) -> Vec<String> {
        self.texts().into_iter().map(|t| t.0).collect()
    }
    fn events(&mut self) -> Vec<Event> {
        std::iter::from_fn(|| self.evr.try_recv().ok()).collect()
    }
    /// Message keys used up for sending, over all sessions.
    fn sealed(&mut self) -> u32 {
        self.live().dev.sessions.iter().map(|s| s.ec.ns).sum()
    }
    /// One iteration of the engine's thread: what its own work brought, `frames`, a tick, the commit.
    fn turn(&mut self, frames: Vec<(u64, Vec<u8>)>) {
        while let Ok(i) = self.inputs.try_recv() {
            self.e.input(i);
        }
        self.hear(frames);
        self.e.input(EngineInput::Tick);
        self.e.commit_and_release();
    }
    fn hear(&mut self, frames: Vec<(u64, Vec<u8>)>) {
        for (id, pt) in frames {
            if self.e.lan_links.contains(&id) {
                self.e.input(EngineInput::Link(LinkEvent::Frame { id, plain: Box::new(pt.try_into().unwrap()) }));
            }
        }
    }
    fn left(&mut self) -> Vec<(u64, Vec<u8>)> {
        std::mem::take(&mut self.live().tap)
    }
    /// The app is gone, with what its memory held, and starts again.
    fn restart(&mut self) {
        while self.inputs.try_recv().is_ok() {}
        self.e.live = None;
        self.e.lan_links.clear();
        self.e.open_existing().unwrap();
        self.e.refresh_contacts();
    }
}

impl Pair {
    fn up(&mut self, id: u64) {
        self.link(id);
        let now = self.clock.now_ms();
        for n in [&mut self.e, &mut self.m] {
            let live = n.e.live.as_mut().unwrap();
            live.share_bound();
            live.router_bound(now, &mut *n.e.plat.rng);
        }
    }
    /// Both ends for a moment. How many frames E sent.
    fn turn(&mut self) -> usize {
        self.clock.0.fetch_add(STEP, Ordering::Relaxed);
        let (from_e, from_m) = (self.e.left(), self.m.left());
        let n = from_e.len();
        self.m.turn(from_e);
        self.e.turn(from_m);
        std::thread::sleep(Duration::from_millis(1));
        n
    }
    fn turns(&mut self, n: usize) -> usize {
        (0..n).map(|_| self.turn()).sum()
    }
    fn until(&mut self, what: &str, mut done: impl FnMut(&mut Pair) -> bool) {
        let end = std::time::Instant::now() + Duration::from_secs(120);
        loop {
            self.turn();
            if done(self) {
                return;
            }
            assert!(std::time::Instant::now() < end, "never: {what}; E {:?}, M {:?}", self.e.texts(), self.m.texts());
        }
    }
    fn ids(&mut self) -> ([u8; 32], [u8; 32]) {
        (self.e.key().0, self.m.key().0)
    }
}

/// Linked, and what a new link brings is done.
fn linked_pair(name: &str, seed: u64) -> Pair {
    let mut p = pair(name, seed);
    p.up(7);
    let (e, m) = p.ids();
    p.e.says(&m, "hello");
    p.until("E's first text", |p| delivered(p, 1));
    p.m.says(&e, "hi");
    p.until("M's first text", |p| delivered(p, 2));
    p.turns(20);
    p.e.events();
    p.m.events();
    p
}

/// Both hold `n` texts, and each knows that its own arrived.
fn delivered(p: &mut Pair, n: usize) -> bool {
    p.e.texts().len() == n && p.m.texts().len() == n && own_arrived(&mut p.e) && own_arrived(&mut p.m)
}

fn own_arrived(n: &mut Node) -> bool {
    let me = n.key().0;
    let waiting: i64 = n.live().store.conn().query_row("SELECT count(*) FROM message WHERE content_type = 1 AND sender_account_id = ?1 AND delivery < 2", [&me[..]], |r| r.get(0)).unwrap();
    waiting == 0
}

fn blocked_events(evs: &[Event]) -> Vec<bool> {
    evs.iter().filter_map(|e| if let Event::StorageBlocked { on } = e { Some(*on) } else { None }).collect()
}

fn storage_errors(evs: &[Event]) -> Vec<Option<CommandId>> {
    evs.iter().filter_map(|e| if let Event::Error { command, kind: ErrorKind::Storage, .. } = e { Some(*command) } else { None }).collect()
}

/// E writes one text and gets another in the iteration whose commit fails.
fn both_in_a_failed_step(name: &str, seed: u64) -> Pair {
    let mut p = linked_pair(name, seed);
    let (e, m) = p.ids();
    p.m.says(&e, "in");
    p.m.e.commit_and_release();
    for _ in 0..400 {
        let from_m = p.m.left();
        p.e.hear(from_m);
        if !p.e.live().arrivals.is_empty() {
            break;
        }
        p.e.e.commit_and_release();
        let from_e = p.e.left();
        p.m.turn(from_e);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(p.e.live().arrivals.len(), 1, "control: M's text is in this step");
    p.e.says(&m, "out");
    p.e.left();
    p.e.block();
    assert!(p.e.left().is_empty(), "nothing leaves with a failed commit");
    p
}

/// The two texts that were lost (7975607843): neither was stored, and the sender of the one that
/// came saw "delivered".
#[test]
fn a_failed_commit_loses_neither_what_was_written_nor_what_came() {
    let mut p = both_in_a_failed_step("b-two", 501);
    assert_eq!(p.turns(40), 0, "nothing leaves meanwhile");
    assert_eq!(p.e.words(), ["hello", "hi"], "control: nothing is stored");
    assert!(!own_arrived(&mut p.m), "M is told of no arrival");
    p.e.fails(false);
    p.until("both texts at both ends", |p| delivered(p, 4));
    let (mut a, mut b) = (p.e.words(), p.m.words());
    a.sort();
    b.sort();
    assert_eq!((&a, &b), (&["hello", "hi", "in", "out"].map(String::from).to_vec(), &a), "each once");
    let evs = p.e.events();
    assert_eq!((blocked_events(&evs), storage_errors(&evs)), (vec![true, false], vec![None]), "told once, with its cause");
}

/// However long it lasts: the step waits as it is, sealed once.
#[test]
fn a_commit_that_fails_for_many_ticks_seals_nothing_and_is_told_once() {
    let mut p = both_in_a_failed_step("b-long", 511);
    let sealed = p.e.sealed();
    let rows: Vec<_> = p.e.live().unwritten.as_ref().unwrap().out.iter().map(|r| r.envelope).collect();
    assert!(!rows.is_empty());
    // past the times of the timers: an hour
    for _ in 0..1200 {
        p.clock.0.fetch_add(3_000, Ordering::Relaxed);
        p.e.turn(Vec::new());
    }
    assert!(p.e.left().is_empty());
    assert_eq!(p.e.sealed(), sealed, "nothing is sealed meanwhile");
    assert!(p.e.live().unwritten.as_ref().unwrap().out.iter().map(|r| r.envelope).eq(rows), "the same rows");
    let evs = p.e.events();
    assert_eq!((blocked_events(&evs), storage_errors(&evs)), (vec![true], vec![None]));
    p.e.fails(false);
    p.until("both texts at both ends", |p| delivered(p, 4));
    assert_eq!(blocked_events(&p.e.events()), [false]);
}

/// A stop meanwhile: nothing was stored, sent or acknowledged. What came is still with its sender;
/// what was written in that step is gone, which `StorageBlocked` told.
#[test]
fn a_stop_while_a_commit_waits_loses_nothing_that_came() {
    let mut p = both_in_a_failed_step("b-stop", 521);
    p.turns(8);
    assert!(!own_arrived(&mut p.m));
    p.e.restart();
    p.unlink(7);
    assert_eq!(p.e.words(), ["hello", "hi"]);
    p.up(8);
    p.until("M's text", |p| own_arrived(&mut p.m) && p.e.words().contains(&"in".to_string()));
    assert_eq!(p.e.words(), ["hello", "hi", "in"], "once");
    // and the sessions go on: the key of the text that was never sent is used by the next one alone
    let (_, m) = p.ids();
    p.e.says(&m, "after");
    p.until("E's next text", |p| own_arrived(&mut p.e));
    assert_eq!(p.m.words(), ["hello", "hi", "in", "after"]);
}

/// What comes while the storage is blocked is not opened and not acknowledged; the router keeps it.
#[test]
fn what_comes_while_blocked_is_opened_afterwards_in_its_order() {
    for stop in [false, true] {
        let mut p = linked_pair(if stop { "b-came-s" } else { "b-came" }, 531);
        let (e, _) = p.ids();
        p.e.block();
        p.turns(4);
        for t in ["one", "two", "three"] {
            p.m.says(&e, t);
            p.turns(4);
        }
        // longer than a bundle without postage waits
        assert_eq!(p.turns(200), 0, "nothing leaves meanwhile");
        assert!(!own_arrived(&mut p.m));
        assert_eq!(p.e.words(), ["hello", "hi"]);
        if stop {
            p.e.restart();
            p.unlink(7);
            p.up(8);
        } else {
            p.e.fails(false);
        }
        p.until("the three texts", |p| own_arrived(&mut p.m));
        assert_eq!(p.e.words(), ["hello", "hi", "one", "two", "three"], "stop {stop}");
        assert_eq!(p.m.words(), p.e.words());
    }
}

/// Orch's condition: nothing leaves that was sealed after the last good commit. Whatever happens
/// meanwhile: typing, reading, commands, a new link, frames of every kind.
#[test]
fn nothing_leaves_while_the_storage_is_blocked() {
    let mut p = linked_pair("b-quiet", 541);
    let (e, m) = p.ids();
    let conv = ConvId(conv_of(&m));
    p.m.says(&e, "read me");
    p.until("it is here", |p| own_arrived(&mut p.m) && p.e.words().len() == 3);
    let last = p.e.live().store.conn().query_row("SELECT message_id FROM message WHERE content_type = 1 ORDER BY graph_pos DESC LIMIT 1", [], |r| r.get::<_, Vec<u8>>(0)).unwrap();
    let last = MessageId(last.try_into().unwrap());
    p.turns(20);
    p.e.block();
    let before = p.e.left();
    p.m.turn(before);
    p.e.events();
    let sealed = p.e.sealed();
    p.e.command(1, Command::SetTyping { conv, on: true });
    p.e.command(2, Command::MarkRead { conv, up_to: last });
    p.e.command(3, Command::SendText { conv, text: "no".into(), reply_to: None, preview: None });
    p.e.command(4, Command::LoadMessages { conv, limit: 10 });
    p.e.command(5, Command::Block { conv });
    p.e.e.commit_and_release();
    let evs = p.e.events();
    assert_eq!(storage_errors(&evs), [Some(3), Some(5)], "each refused with its id: {evs:?}");
    assert!(evs.iter().any(|x| matches!(x, Event::Messages { items, .. } if items.len() == 3)), "reading goes on");
    let read = |p: &mut Pair| p.e.live().store.conn().query_row("SELECT read_ms FROM message WHERE message_id = ?1", [&last.0[..]], |r| r.get::<_, Option<i64>>(0)).optional().unwrap().flatten();
    assert_eq!(read(&mut p), None, "it stays unread");
    // M types and writes, the link goes and another comes
    p.m.command(1, Command::SetTyping { conv: ConvId(conv_of(&e)), on: true });
    p.m.says(&e, "meanwhile");
    let mut n = p.turns(60);
    p.unlink(7);
    n += p.turns(4);
    p.up(8);
    n += p.turns(60);
    assert_eq!(n, 0, "no frame of any kind");
    assert_eq!((p.e.live().tap.len(), p.e.sealed()), (0, sealed), "and nothing is sealed");
    assert!(!p.e.events().iter().any(|x| matches!(x, Event::Typing { .. } | Event::MessageReceived { .. })), "nor heard");
    p.e.fails(false);
    p.until("M's text", |p| own_arrived(&mut p.m));
    p.e.command(6, Command::MarkRead { conv, up_to: last });
    p.e.says(&m, "again");
    p.until("E's text", |p| own_arrived(&mut p.e));
    assert_eq!(p.m.words(), p.e.words());
    assert_eq!(p.e.words(), ["hello", "hi", "read me", "meanwhile", "again"]);
    assert!(read(&mut p).is_some());
}

/// A checkpoint that fails after a good commit (M1a §2.7): the commit counts. It is told once, as
/// what it is, and stays owed.
#[test]
fn a_failed_checkpoint_is_no_failed_commit() {
    let mut p = linked_pair("b-check", 551);
    let (_, m) = p.ids();
    p.e.live().store.fail_checkpoints_for_test(true);
    p.e.says(&m, "goes anyway");
    p.until("E's text", |p| own_arrived(&mut p.e));
    p.turns(40);
    assert_eq!(p.m.words(), ["hello", "hi", "goes anyway"]);
    let evs = p.e.events();
    let told: Vec<&String> = evs.iter().filter_map(|x| if let Event::Error { detail, .. } = x { Some(detail) } else { None }).collect();
    assert!(told.len() == 1 && told[0].starts_with("checkpoint"), "{told:?}");
    assert!(blocked_events(&evs).is_empty());
    assert!(p.e.live().store.checkpoint_error().is_some());
    p.e.live().store.fail_checkpoints_for_test(false);
    p.e.says(&m, "and works again");
    p.until("E's text", |p| own_arrived(&mut p.e));
    p.turns(10);
    assert!(p.e.live().store.checkpoint_error().is_none());
}

/// Two of the losses listed in 8005507806: what the mailbox choice sends. Each came back only at the
/// next day's choice, or never.
#[test]
fn an_ask_and_a_release_wait_for_a_failed_commit() {
    for release in [true, false] {
        let mut p = linked_pair(if release { "b-release" } else { "b-ask" }, 561);
        let (e, m) = p.ids();
        let serves = |p: &mut Pair| hp_identity::mailbox_store::serving_quota(p.m.live().store.conn(), &e).unwrap().is_some();
        let active = |p: &mut Pair| p.e.live().is_active_mailbox(&m);
        assert!(serves(&mut p) && active(&mut p), "control");
        if release {
            p.e.live().store.conn().execute("INSERT INTO mailbox_exclude (account_id) VALUES (?1)", [&m[..]]).unwrap();
        } else {
            p.e.live().store.conn().execute("DELETE FROM mailbox_own", []).unwrap();
            p.m.live().store.conn().execute("DELETE FROM mailbox_duty", []).unwrap();
            assert!(!serves(&mut p) && !active(&mut p), "control");
        }
        // the day's choice, whose own transaction is stored; the commit of what it sends fails
        let state = |p: &mut Pair| -> (i64, i64) { p.e.live().store.conn().query_row("SELECT (SELECT ifnull(max(out_id), 0) FROM outbox), (SELECT count(*) FROM settings WHERE key = 'mailbox_choice_ms')", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap() };
        let last = state(&mut p).0;
        let live = p.e.live();
        live.store.conn().execute_batch("DELETE FROM settings WHERE key = 'mailbox_choice_ms'; CREATE TEMP TRIGGER injected BEFORE INSERT ON main.outbox BEGIN SELECT RAISE(ABORT, 'injected'); END").unwrap();
        live.rotation_checked_ms = 0;
        p.turns(8);
        let (row, chosen) = state(&mut p);
        assert!(row <= last && chosen == 1, "control: the choice is made, and what it sends is not stored");
        p.e.live().store.conn().execute_batch("DROP TRIGGER injected").unwrap();
        let t = p.clock.now_ms();
        p.until("the mailbox knows", |p| if release { !serves(p) } else { serves(p) && active(p) });
        assert!(p.clock.now_ms() < t + 3_600_000, "not by the next day's choice");
    }
}

/// A revocation whose signature comes while the storage is blocked is carried out afterwards: what
/// waited goes first, then its manifest.
#[test]
fn a_revocation_signed_while_blocked_is_carried_out_afterwards() {
    use super::own_fixture::{b_known, B, T0};
    use super::revoke_step_tests::{at_b_all, kill, outbox, start, world};
    use hp_crypto::test_rng::TestRng;
    let mut w = world("b-revoke", 571);
    let (own, n_id, now) = (w.o.e.account_id, w.o.n.device.device_id, T0 + 60_000);
    let vault = std::mem::replace(&mut w.o.vault_e, hp_platform::InMemoryVault::new(&mut TestRng::seeded(1)));
    let (mut eng, rt, mut inputs, mut evr) = start(&w.o.dirs[0], Box::new(vault), now, 572);
    eng.input(EngineInput::Command(1, Command::RevokeDevice { device: api::DeviceId(n_id), auth: api::Secret::new("passphrase".into()) }));
    eng.commit_and_release();
    let end = std::time::Instant::now() + Duration::from_secs(300);
    let signed = loop {
        match inputs.try_recv() {
            Ok(i @ EngineInput::RevocationSigned(..)) => break i,
            _ => assert!(std::time::Instant::now() < end, "no signature"),
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let fails = |eng: &Engine, on: bool| eng.live.as_ref().unwrap().store.conn().execute_batch(&format!("PRAGMA query_only = {}", u8::from(on))).unwrap();
    let live = eng.live.as_mut().unwrap();
    live.send_obj(&B, ctype::TEXT, b"before".to_vec(), now, &mut TestRng::seeded(573));
    live.dirty = true;
    fails(&eng, true);
    eng.commit_and_release();
    eng.input(signed);
    for _ in 0..20 {
        eng.tick(now);
        eng.commit_and_release();
    }
    let lists_n = |eng: &Engine| account::load_manifest(&eng.live.as_ref().unwrap().store, &own).unwrap().unwrap().0.devices.iter().any(|d| d.device_id == n_id);
    assert!(lists_n(&eng), "not half done");
    let evs: Vec<Event> = std::iter::from_fn(|| evr.try_recv().ok()).collect();
    assert!(!evs.iter().any(|e| matches!(e, Event::DeviceRevoked { .. } | Event::Error { command: Some(_), .. })), "not answered yet: {evs:?}");
    fails(&eng, false);
    let known = &mut eng.live.as_mut().unwrap().dev.known;
    if !known.iter().any(|k| k.account == B) {
        known.push(b_known());
    }
    for _ in 0..4 {
        eng.tick(now);
        eng.commit_and_release();
        // the rotation's refresh reads them again, and the fixture stores no manifest of B
        let known = &mut eng.live.as_mut().unwrap().dev.known;
        if !known.iter().any(|k| k.account == B) {
            known.push(b_known());
        }
    }
    assert!(!lists_n(&eng));
    assert!(std::iter::from_fn(|| evr.try_recv().ok()).any(|e| matches!(e, Event::DeviceRevoked { device, .. } if device.0 == n_id)));
    let rows = outbox(&eng.live.as_ref().unwrap().store);
    let (got, to_n) = at_b_all(&rows, &own, &n_id, &mut w.dev_b, &mut w.tag, &mut w.o.rng, now);
    let kinds: Vec<u8> = got.iter().map(|g| g.0).filter(|c| matches!(*c, ctype::TEXT | ctype::MANIFEST | ctype::ADDRESS_KEY_SET)).collect();
    assert_eq!((kinds, to_n), (vec![ctype::TEXT, ctype::MANIFEST, ctype::ADDRESS_KEY_SET], 0));
    let _ = kill(eng);
    drop(rt);
    w.o.cleanup();
}
