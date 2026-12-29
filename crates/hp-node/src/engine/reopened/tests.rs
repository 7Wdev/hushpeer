//! The joiner J and the inviter P as two engines with real stores; the test carries what each has in
//! its outbox to the other, and to J only what comes under the reply tag that it listens on.

use super::*;
use crate::engine::backup_tests::{start, At, Node};
use hp_crypto::test_rng::TestRng;
use hp_platform::{InMemoryVault, NoAuth};
use hp_wire::Endpoint;
use std::sync::atomic::{AtomicU64, Ordering};

const T0: u64 = 1_800_000_000_000;
const LIFE: u64 = INVITE_LIFETIME.as_millis() as u64;

struct World {
    j: Node,
    p: Node,
    clock: At,
    /// The last outbox row carried, of J and of P.
    carried: [i64; 2],
}

/// How far J's join is when the link is opened again.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Stage {
    NoBundle,
    Building,
    Unstamped,
    Out,
    Restarted,
    Acknowledged,
}

fn world(name: &str, seed: u64) -> World {
    let clock = At(Arc::new(AtomicU64::new(T0)));
    let mut rng = TestRng::seeded(seed);
    let [j, p] = [("j", 1u8), ("p", 2)].map(|(x, n)| {
        let dir = std::env::temp_dir().join(format!("hp-node-again-{name}-{x}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut vault = InMemoryVault::new(&mut rng);
        drop(Account::create(&dir, &mut vault, &mut NoAuth, &mut rng, T0, x).unwrap());
        start(name, &dir, Box::new(vault), &clock, seed + u64::from(n), n)
    });
    World { j, p, clock, carried: [0; 2] }
}

/// One iteration of `n`'s engine, with all that came back from its work off the thread.
fn turn(n: &mut Node, now: u64) {
    while let Ok(i) = n.inputs.try_recv() {
        n.e.input(i);
        n.e.commit_and_release();
    }
    n.e.tick(now);
    n.e.start_request_builds();
    n.e.commit_and_release();
}

type Row = (Vec<u8>, Vec<u8>, i64, i64);

impl World {
    fn now(&self) -> u64 {
        self.clock.now_ms()
    }
    fn later(&self, ms: u64) {
        self.clock.0.fetch_add(ms, Ordering::Relaxed);
    }
    fn invite(&mut self, kind: InviteKind) -> (Invite, Vec<u8>) {
        let now = self.now();
        let live = self.p.live();
        let (id, link) = account::create_invite(&mut live.store, &live.account, kind, account::InviteOptions::default(), now, &mut TestRng::seeded(now)).unwrap();
        (link, account::invite_bundle_sealed(&live.store, id).unwrap())
    }
    fn open(&mut self, link: &Invite) {
        self.j.e.command(1, Command::OpenInvite { link: link.to_link().unwrap() });
        self.j.e.commit_and_release();
    }
    /// J's join with P: its link and reply tag, its beginning and state.
    fn join(&mut self) -> Row {
        let p = self.p.key().0;
        self.j.live().store.conn().query_row("SELECT link_sealed, reply_tag, created_ms, state FROM joining WHERE inviter_account = ?1", [&p[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap()
    }
    /// The envelopes of J's request in its outbox, and how many wait for a stamp.
    fn request(&mut self) -> (Vec<Vec<u8>>, usize) {
        let live = self.j.live();
        let mut st = live.store.conn().prepare("SELECT envelope, bundle IS NULL FROM outbox WHERE kind = 2 ORDER BY out_id").unwrap();
        let rows: Vec<(Vec<u8>, bool)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|x| x.unwrap()).collect();
        let unstamped = rows.iter().filter(|r| r.1).count();
        (rows.into_iter().map(|r| r.0).collect(), unstamped)
    }
    /// J's engine goes on until `done`.
    fn until(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(300);
        while !done(self) {
            assert!(std::time::Instant::now() < end, "{what}");
            std::thread::sleep(std::time::Duration::from_millis(5));
            let now = self.now();
            turn(&mut self.j, now);
        }
    }
    /// J opens `link`, and its join comes to `stage`.
    fn begin(&mut self, link: &Invite, sealed: Vec<u8>, stage: Stage) {
        self.open(link);
        if stage == Stage::NoBundle {
            return;
        }
        self.j.live().identity.push(IdOp::Bundle(sealed));
        self.j.live().dirty = true;
        self.j.e.commit_and_release();
        assert!(self.j.live().pending_requests.len() == 1 && self.join().3 == 1, "being built");
        if stage == Stage::Building {
            return;
        }
        // the request is in the outbox, and no stamp is taken in yet
        self.until("the request", |w| w.join().3 == 2);
        self.j.e.commit_and_release();
        let (all, unstamped) = self.request();
        assert!(all.len() > 1 && unstamped > 0, "{} fragments, {unstamped} without a stamp", all.len());
        if stage == Stage::Unstamped {
            return;
        }
        self.until("its stamps", |w| w.request().1 == 0);
        if stage == Stage::Restarted {
            self.j.e.live = None;
            self.j.e.open_existing().unwrap();
        }
        if stage == Stage::Acknowledged {
            let p = self.p.key().0;
            self.j.live().identity.push(IdOp::PeerAck(p));
            self.j.live().dirty = true;
            self.j.e.commit_and_release();
            assert_eq!(self.join().3, 3);
        }
    }
    /// Everything new in both outboxes gets to the other side.
    fn carry(&mut self) {
        let now = self.now();
        turn(&mut self.j, now);
        turn(&mut self.p, now);
        let tag = self.join().1;
        for from_j in [true, false] {
            let (from, to) = if from_j { (&mut self.j, &mut self.p) } else { (&mut self.p, &mut self.j) };
            let last = &mut self.carried[usize::from(!from_j)];
            let rows: Vec<(i64, Vec<u8>, Option<Vec<u8>>)> = {
                let live = from.live();
                let mut st = live.store.conn().prepare("SELECT out_id, envelope, tag0 FROM outbox WHERE out_id > ?1 ORDER BY out_id").unwrap();
                st.query_map([*last], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|x| x.unwrap()).collect()
            };
            for (id, env, tag0) in rows {
                *last = id;
                // J takes what comes under its reply tag; what has no tag of its own goes by address keys
                if from_j || tag0.is_none_or(|t| t == tag) {
                    to.bundle(&env);
                    to.e.commit_and_release();
                }
            }
        }
        while let Ok(e) = self.p.evr.try_recv() {
            if let Event::ContactRequest { id, .. } = e {
                self.p.e.command(9, Command::AnswerRequest { id, accept: true });
                self.p.e.commit_and_release();
            }
        }
    }
    /// Whether each side has the other as a proven contact, and J's join is done.
    fn joined(&mut self) -> bool {
        let (jk, pk) = (self.j.key(), self.p.key());
        self.join().3 == 4 && account::contact_state(&self.j.live().store, &pk.0).unwrap() == Some(false) && account::contact_state(&self.p.live().store, &jk.0).unwrap() == Some(false)
    }
}

/// The same invite, written in another way: with the address of a DHT node in it.
fn written_otherwise(link: &Invite) -> Invite {
    let mut other = Invite::from_link(&link.to_link().unwrap()).unwrap();
    other.nodes.push(Endpoint::ipv4([192, 0, 2, 77], 7));
    assert_ne!(other.to_link().unwrap(), link.to_link().unwrap());
    other
}

/// Opened again at any step of its join, a link of either kind keeps that join: the same row and reply
/// key, one session, and the two become contacts. The request goes again only while it waits for its
/// answer, and then with the same bytes.
#[test]
fn a_link_that_is_opened_again_keeps_its_join() {
    use Stage::*;
    let kinds = [InviteKind::SingleUse, InviteKind::Reusable];
    for (i, (kind, stage)) in kinds.into_iter().flat_map(|k| [NoBundle, Building, Unstamped, Out, Restarted, Acknowledged].map(|s| (k, s))).enumerate() {
        let what = format!("{kind:?}, {stage:?}");
        let mut w = world(&format!("keep-{i}"), 900 + 10 * i as u64);
        let (link, sealed) = w.invite(kind);
        w.begin(&link, sealed.clone(), stage);
        let (had, before) = (w.join(), w.request().0);
        w.later(1_000);
        while w.j.evr.try_recv().is_ok() {}
        w.open(&written_otherwise(&link));
        assert_eq!(w.join(), had, "{what}: the join stands");
        assert!(std::iter::from_fn(|| w.j.evr.try_recv().ok()).any(|e| matches!(e, Event::JoinStarted { .. })), "{what}: the app hears that it is under way");
        let again = [Out, Restarted].contains(&stage);
        assert_eq!(w.j.live().resending.len(), usize::from(again), "{what}");
        if again {
            // a third time while it is being built: once
            w.open(&link);
            w.until("the request again", |w| w.j.live().resending.is_empty());
            w.j.e.commit_and_release();
            let now: Vec<Vec<u8>> = w.request().0;
            assert_eq!(now, [&before[..], &before[..]].concat(), "{what}: the same bytes, once more");
            // and again before those have their stamps: not
            if w.request().1 > 0 {
                w.open(&link);
                assert!(w.j.live().resending.is_empty(), "{what}");
            }
        }
        if stage == NoBundle {
            w.j.live().identity.push(IdOp::Bundle(sealed));
            w.j.live().dirty = true;
        }
        let end = std::time::Instant::now() + std::time::Duration::from_secs(300);
        while !w.joined() {
            assert!(std::time::Instant::now() < end, "{what}: J's join is in state {}", w.join().3);
            w.later(250);
            w.carry();
        }
        assert_eq!((w.join().0, w.join().1), (had.0, had.1), "{what}");
        let pk = w.p.key();
        let of = |n: &mut Node, k: DevKey| n.live().dev.sessions.iter().filter(|s| (s.peer_account, s.peer_device) == k).count();
        let jk = w.j.key();
        assert_eq!((of(&mut w.j, pk), of(&mut w.p, jk)), (1, 1), "{what}: one session");
        // both hold the same secret for a restore's push (M5a §6.3)
        let secret = |n: &mut Node| hp_identity::beacon_store::reintro_secrets(&n.live().store).unwrap().pop().map(|(_, s)| *s.expose_secret());
        assert!(secret(&mut w.j).is_some() && secret(&mut w.j) == secret(&mut w.p), "{what}");
        // done: a single-use link has nothing more to give, a reusable one may be asked again
        let done = w.join();
        w.open(&link);
        assert_eq!(w.join() == done, kind == InviteKind::SingleUse, "{what}: opened once more when it is done");
    }
}

/// What begins a new join: another invite of the same account, and the same link once nothing can come
/// of its join any more.
#[test]
fn a_join_that_is_over_makes_room_for_a_new_one() {
    for (i, kind) in [InviteKind::SingleUse, InviteKind::Reusable].into_iter().enumerate() {
        let mut w = world(&format!("over-{i}"), 1_100 + 10 * i as u64);
        let (link, sealed) = w.invite(kind);
        w.begin(&link, sealed, Stage::Out);
        let had = w.join();
        // the last moment: a reusable link here has no date, a single-use one lives as long as the wait
        let last = if kind == InviteKind::Reusable { T0 + LIFE } else { u64::from(link.expiry) * 60_000 + LIFE };
        w.clock.0.store(last - 1, Ordering::Relaxed);
        w.open(&link);
        assert_eq!(w.join(), had, "{kind:?}: it stands");
        assert_eq!(w.j.live().resending.len(), usize::from(kind == InviteKind::Reusable), "a link past its date takes no request");
        w.clock.0.store(last, Ordering::Relaxed);
        w.open(&link);
        let next = w.join();
        assert!(next.3 == 1 && next.1 != had.1, "{kind:?}: a new join");
        let (other, _) = w.invite(kind);
        w.open(&other);
        assert!(w.join().1 != next.1, "{kind:?}: another invite");
    }
}
