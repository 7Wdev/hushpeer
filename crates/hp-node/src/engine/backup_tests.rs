//! The owner E and its mailbox M as two engines with real stores and sessions, without sockets:
//! the test plays the links.

use super::*;
use crate::backup_send::{Object, WINDOW};
use crate::power::SimulatedPower;
use hp_crypto::test_rng::TestRng;
use hp_identity::backup::{week_of, RecoveryKeys};
use hp_link::LinkKind;
use hp_platform::{InMemoryVault, NoAuth};
use hp_wire::backup::{AccountBackupV2, BackupPiece};
use hp_wire::consts::{BACKUP_PIECES_MAX, BACKUP_PIECE_DATA_MAX};
use hp_wire::devrecord::Setting;
use hp_wire::sync::{MailboxAsk, MailboxBackup, MailboxBackupHeld, MailboxBackupRetag};
use hp_wire::SecretKey32;
use std::sync::atomic::{AtomicU64, Ordering};

const T0: u64 = 1_800_000_000_000;
const HOUR: u64 = 3_600_000;

#[derive(Clone)]
pub(super) struct At(pub(super) Arc<AtomicU64>);
impl Clock for At {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

pub(super) struct Node {
    pub(super) e: Engine,
    _rt: tokio::runtime::Runtime,
    dir: PathBuf,
    ev: mpsc::UnboundedSender<Event>,
    pub(super) evr: mpsc::UnboundedReceiver<Event>,
    /// The results of the engine's work off its thread.
    pub(super) inputs: mpsc::UnboundedReceiver<EngineInput>,
    pub(super) node: [u8; 32],
}

/// E, M and the clock of both.
pub(super) struct Pair {
    pub(super) e: Node,
    pub(super) m: Node,
    pub(super) clock: At,
}

impl Drop for Node {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Node {
    pub(super) fn live(&mut self) -> &mut Live {
        self.e.live.as_mut().unwrap()
    }
    pub(super) fn key(&mut self) -> DevKey {
        let a = &self.live().account;
        (a.account_id, a.device.device_id)
    }
    pub(super) fn up(&mut self, id: u64, peer: [u8; 32], kind: LinkKind) {
        self.up_of(id, peer, kind, Vec::new());
    }
    /// The link's event names `whose` it is.
    pub(super) fn up_of(&mut self, id: u64, peer: [u8; 32], kind: LinkKind, whose: Vec<DevKey>) {
        let now = self.e.now();
        self.e.link(LinkEvent::Up { id, peer, link_secret: [id as u8; 32], rtt_ms: 1, metered: false, kind, dialed: self.node < peer, whose }, now);
    }
    pub(super) fn down(&mut self, id: u64) {
        let now = self.e.now();
        self.e.link(LinkEvent::Down { id, reason: None }, now);
    }
    /// What this iteration's commit releases as `Flow` frames: (link, frame, a backup's).
    fn frames(&mut self) -> Vec<(u64, Vec<u8>, bool)> {
        let live = self.live();
        let low = live.backups.frames.iter().cloned().map(|(l, f)| (l, f, true));
        live.sync_frames.iter().cloned().map(|(l, f)| (l, f, false)).chain(low).collect()
    }
    /// The bundles' envelopes of this iteration (outbox rows to be).
    fn rows(&mut self) -> Vec<Vec<u8>> {
        self.live().out.iter().map(|r| r.envelope.to_vec()).collect()
    }
    /// An envelope as a bundle would bring it.
    pub(super) fn bundle(&mut self, env: &[u8]) {
        let now = self.e.now();
        let ev = self.ev.clone();
        let live = self.e.live.as_mut().unwrap();
        live.next_tag += 1;
        let evs = live.dev.deliver(live.next_tag, env, now, &mut *self.e.plat.rng);
        live.dirty = true;
        live.session_events(evs, &ev, now);
    }
    /// Whether something waits for the engine, in `rx` or left behind by its last round.
    pub(super) fn waits(&self, rx: &mpsc::UnboundedReceiver<EngineInput>) -> bool {
        !rx.is_empty() || !self.e.inputs.is_empty()
    }
    /// One round of the engine's loop over what waits in `rx`.
    pub(super) fn round(&mut self, rx: &mut mpsc::UnboundedReceiver<EngineInput>) {
        assert!(self.waits(rx), "something waits");
        for i in self.e.take_round(None, rx) {
            self.e.input(i);
        }
        self.e.commit_and_release();
    }
    fn pieces_held(&mut self) -> usize {
        self.live().store.relay().items(BucketKind::Recovery).unwrap().len()
    }
}

/// What a slow device finds in its queue: more than one round takes, ticks among it, and `last` behind it all.
pub(super) fn queue(last: EngineInput) -> mpsc::UnboundedReceiver<EngineInput> {
    let (tx, rx) = mpsc::unbounded_channel();
    for i in 0..300 {
        tx.send(EngineInput::Command(i, Command::Stats)).ok().unwrap();
        if i % 10 == 0 {
            tx.send(EngineInput::Tick).ok().unwrap();
        }
    }
    tx.send(last).ok().unwrap();
    rx
}

pub(super) fn start(name: &str, dir: &std::path::Path, vault: Box<dyn hp_platform::KeyVault + Send>, clock: &At, seed: u64, node: u8) -> Node {
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let (me, inputs) = mpsc::unbounded_channel();
    let (ev, evr) = mpsc::unbounded_channel();
    let mut cfg = Config::new(dir.to_path_buf());
    cfg.discovery = false;
    let plat = Platform {
        vault,
        auth: Box::new(NoAuth),
        power: Arc::new(SimulatedPower::full()),
        lan_interfaces: Box::new(hp_platform::DefaultLanInterfaces),
        clock: Arc::new(clock.clone()),
        rng: Box::new(TestRng::seeded(seed)),
        net: Arc::new(crate::preview::OsNet),
        internet: Arc::new(hp_net::node::ProductionNet),
    };
    let mut e = Engine::new(cfg, plat, rt.handle().clone(), me, ev.clone());
    e.open_existing().unwrap_or_else(|x| panic!("{name}: {x}"));
    Node { e, _rt: rt, dir: dir.to_path_buf(), ev, evr, inputs, node: [node; 32] }
}

/// E and M are contacts with a session both ways; M is E's active mailbox in slot 0 and serves it.
pub(super) fn pair(name: &str, seed: u64) -> Pair {
    let clock = At(Arc::new(AtomicU64::new(T0)));
    let mut rng = TestRng::seeded(seed);
    let mut made = ["e", "m"].map(|x| {
        let dir = std::env::temp_dir().join(format!("hp-node-bk-{name}-{x}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut vault = InMemoryVault::new(&mut rng);
        let (s, a) = Account::create(&dir, &mut vault, &mut NoAuth, &mut rng, T0, x).unwrap();
        (dir, vault, s, a)
    });
    // each knows the other's address key set, manifest and prekey record
    for (i, j) in [(0, 1), (1, 0)] {
        let (id, set, man, rec) = {
            let (_, _, s, a) = &made[j];
            (a.account_id, account::own_aks(s, a).unwrap(), account::load_manifest(s, &a.account_id).unwrap().unwrap().1, account::own_prekey_record(s).unwrap())
        };
        let s = &mut made[i].2;
        account::add_contact(s, &id, "C", &set, T0, &mut rng).unwrap();
        account::accept_manifest(s, &man, Some(&id), T0).unwrap();
        account::accept_prekey(s, &id, &rec, T0).unwrap();
    }
    let [(de, ve, se, _), (dm, vm, sm, _)] = made;
    drop((se, sm));
    let mut p = Pair { e: start("e", &de, Box::new(ve), &clock, seed + 1, 0xE1), m: start("m", &dm, Box::new(vm), &clock, seed + 2, 0xA1), clock };
    let (ek, mk) = (p.e.key(), p.m.key());
    p.e.e.refresh_contacts();
    p.m.e.refresh_contacts();
    // the session: E's setup, and M's answer in it
    let live = p.e.e.live.as_mut().unwrap();
    let k = live.dev.known.iter().find(|k| k.account == mk.0).unwrap().clone();
    let evs = live.dev.setup(&k, None, T0, &mut *p.e.e.plat.rng).unwrap();
    live.emit_rows(&mk.0, evs);
    p.settle();
    let live = p.m.e.live.as_mut().unwrap();
    live.send_quiet(&ek.0, ctype::MAILBOX_RELEASE, vec![4], T0, &mut *p.m.e.plat.rng);
    p.settle();
    // M is E's mailbox, both ways
    let live = p.e.e.live.as_mut().unwrap();
    account::apply_mailbox_plan(&mut live.store, &hp_identity::mailbox::plan(&[], &[mk.0]), T0, &mut *p.e.e.plat.rng).unwrap();
    live.store.conn().execute("UPDATE mailbox_own SET state = 2", []).unwrap();
    let ask = MailboxAsk { slot: 0, key: SecretKey32::from_bytes([5; 32]), quota: 100 << 20 }.encode().unwrap().to_vec();
    let ev = p.m.ev.clone();
    let live = p.m.e.live.as_mut().unwrap();
    live.identity_op(IdOp::Mailbox(ek.0, ctype::MAILBOX_ASK, T0, zeroize::Zeroizing::new(ask)), None, T0, &mut *p.m.e.plat.rng, &ev);
    p.settle();
    assert_eq!(hp_identity::mailbox_store::serving_quota(p.m.live().store.conn(), &ek.0).unwrap(), Some(100 << 20));
    p
}

impl Pair {
    fn mbox(&mut self) -> account::OwnMailbox {
        account::current_mailboxes(&self.e.live().store).unwrap()[0]
    }
    /// Link `id` comes up between them, and each has bound it (as after a binding both ways).
    pub(super) fn link(&mut self, id: u64) {
        let (en, mn, ek, mk) = (self.e.node, self.m.node, self.e.key(), self.m.key());
        self.e.up(id, mn, LinkKind::Internet);
        self.m.up(id, en, LinkKind::Internet);
        self.e.live().bound.insert(id, mk);
        self.m.live().bound.insert(id, ek);
    }
    pub(super) fn unlink(&mut self, id: u64) {
        self.e.down(id);
        self.m.down(id);
    }
    /// The bundles of both sides, delivered, until none is left.
    pub(super) fn settle(&mut self) {
        for _ in 0..20 {
            let (a, b) = (self.e.rows(), self.m.rows());
            self.e.e.commit_and_release();
            self.m.e.commit_and_release();
            // a commit can queue more (a binding's answer)
            if a.is_empty() && b.is_empty() && self.e.rows().is_empty() && self.m.rows().is_empty() {
                return;
            }
            a.iter().for_each(|x| self.m.bundle(x));
            b.iter().for_each(|x| self.e.bundle(x));
        }
        panic!("never settles");
    }
    /// One round of link `id`: each side's commit releases its frames and the other side gets
    /// them; then E hears that its backup frames have gone. How many of E's frames were a backup's.
    fn round(&mut self, id: u64) -> usize {
        let (fe, fm) = (self.e.frames(), self.m.frames());
        self.e.e.commit_and_release();
        self.m.e.commit_and_release();
        let now = self.clock.now_ms();
        let mut n = 0;
        for (from_e, frames) in [(true, fe), (false, fm)] {
            let to = if from_e { &mut self.m } else { &mut self.e };
            for (l, pt, backup) in frames {
                assert_eq!(l, id, "on this link only");
                n += usize::from(backup);
                assert!(from_e || !backup);
                to.e.link(LinkEvent::Frame { id, plain: Box::new(pt.try_into().unwrap()) }, now);
            }
        }
        if n > 0 {
            self.e.e.link(LinkEvent::LowSent { id }, now);
        }
        n
    }
    /// Rounds until nothing moves; the number of E's backup frames.
    fn run(&mut self, id: u64) -> usize {
        let mut n = 0;
        for _ in 0..200 {
            let k = self.round(id);
            n += k;
            if k == 0 && self.e.frames().is_empty() && self.m.frames().is_empty() && !self.m.live().dirty && !self.e.live().dirty {
                return n;
            }
        }
        panic!("never ends");
    }
    fn send(&mut self, sent_ms: u64, objects: &[Object]) -> Result<(), MailboxSendError> {
        let (m, now) = (self.mbox(), self.clock.now_ms());
        let live = self.e.e.live.as_mut().unwrap();
        live.send_to_mailbox(&m, sent_ms, objects, now, &mut *self.e.e.plat.rng)
    }
    fn route(&mut self) -> Option<u64> {
        let m = self.mbox();
        backup_route(&self.e.live().bound, &m)
    }
    /// What E last heard that M holds.
    pub(super) fn heard(&mut self) -> Option<MailboxBackupHeld> {
        let m = self.m.key().0;
        self.e.live().backup_held.get(&m).copied()
    }
    fn outbox(&mut self) -> i64 {
        self.e.live().store.conn().query_row("SELECT count(*) FROM outbox", [], |r| r.get(0)).unwrap()
    }
}

fn tag(week: u32, i: u8) -> [u8; 8] {
    let mut t = [i; 8];
    t[..4].copy_from_slice(&week.to_be_bytes());
    t
}

/// A whole post of `n` pieces under `week`'s tags.
fn post(week: u32, b: u8, n: usize) -> Vec<Object> {
    let ps = BackupPiece::split(&vec![b; (n - 1) * BACKUP_PIECE_DATA_MAX + 10]).unwrap();
    ps.into_iter().enumerate().map(|(i, piece)| (ctype::MAILBOX_BACKUP, MailboxBackup { week, piece_tag: tag(week, i as u8), piece }.encode().unwrap())).collect()
}

fn retag(from_week: u32, to_week: u32, n: u8) -> Vec<Object> {
    vec![(ctype::MAILBOX_BACKUP_RETAG, MailboxBackupRetag { from_week, to_week, piece_tags: (0..n).map(|i| tag(to_week, i)).collect() }.encode().unwrap())]
}

fn held(week: u32, post_ms: u64, count: u8) -> Option<MailboxBackupHeld> {
    Some(MailboxBackupHeld { week, post_ms, count })
}

/// Orch's A and B (7938602668, 7945543850): a post goes as `Flow` frames on the live bound link,
/// never as bundles, and the mailbox answers once it holds the whole of it; so does a retag.
#[test]
fn a_post_goes_over_the_live_link_and_the_mailbox_says_what_it_holds() {
    let mut p = pair("post", 301);
    let wk = week_of(T0);
    assert_eq!(p.route(), None);
    assert_eq!(p.send(T0, &post(wk, 1, 7)), Err(MailboxSendError::NoLink), "no bundle instead");
    assert!(p.e.rows().is_empty() && p.e.frames().is_empty());
    p.link(7);
    assert_eq!(p.route(), Some(7));
    let rows = p.outbox();
    p.send(T0, &post(wk, 1, 7)).unwrap();
    assert!(p.e.rows().is_empty(), "never an outbox row");
    let n = p.run(7);
    // a piece of 7 200 B: 20 chunks and the message that names them; the last piece is small
    assert_eq!(n, 6 * 21 + 1);
    assert_eq!(p.outbox(), rows);
    assert_eq!((p.heard(), p.m.pieces_held()), (held(wk, T0, 7), 7));
    let p0 = p.m.live().store.relay().piece_by_tag(&tag(wk, 0), T0).unwrap().unwrap();
    assert_eq!(BackupPiece::decode(&p0).unwrap().data, vec![1; BACKUP_PIECE_DATA_MAX]);
    // the next week's retag, by the post's own time
    p.clock.0.store(T0 + 7 * 24 * HOUR, Ordering::Relaxed);
    p.send(T0, &retag(wk, wk + 1, 7)).unwrap();
    assert!(p.run(7) > 0);
    assert_eq!((p.heard(), p.m.pieces_held()), (held(wk + 1, T0, 7), 7));
    // one for a post that M does not hold: the answer names the one it does
    p.send(T0 + 1, &retag(wk + 1, wk + 2, 7)).unwrap();
    p.run(7);
    assert_eq!(p.heard(), held(wk + 1, T0, 7));
    assert_eq!(p.outbox(), rows, "the answers were no bundles either");
}

/// A link that drops takes the unsent rest with it, the mailbox keeps what it held whole, and the
/// post goes again on the next link (`backup_route` names another).
#[test]
fn a_link_that_drops_leaves_the_held_set_and_the_post_goes_again_on_the_next() {
    let mut p = pair("drop", 311);
    let (wk, to) = (week_of(T0), p.m.key());
    p.link(7);
    p.send(T0, &post(wk, 1, 3)).unwrap();
    p.run(7);
    let have = held(wk, T0, 3);
    assert_eq!(p.heard(), have);
    let new = post(wk, 2, 12);
    p.send(T0 + HOUR, &new).unwrap();
    p.round(7);
    assert_eq!(p.e.live().backups.waiting(&to), 12 - WINDOW, "the second window is sealed, not committed");
    // both ends lose the link in the middle of it
    p.unlink(7);
    assert_eq!((p.route(), p.e.live().backups.waiting(&to), p.e.frames().len()), (None, 0, 0));
    p.settle();
    assert_eq!((p.heard(), p.m.pieces_held()), (have, 3));
    assert!(p.m.live().keeper.is_empty(), "the unfinished post went with its link");
    p.link(8);
    assert_eq!(p.route(), Some(8));
    p.send(T0 + HOUR, &new).unwrap();
    p.run(8);
    assert_eq!((p.heard(), p.m.pieces_held()), (held(wk, T0 + HOUR, 12), 12));
}

/// Pieces are sealed a window at a time, the next when the last has left; a newer post takes the
/// place of what still waits; the same one handed over again on the same link is not sent twice.
#[test]
fn pieces_wait_for_the_link_and_a_newer_post_overtakes() {
    let mut p = pair("window", 321);
    let (wk, to) = (week_of(T0), p.m.key());
    p.link(7);
    p.send(T0, &post(wk, 1, BACKUP_PIECES_MAX)).unwrap();
    assert_eq!(p.e.frames().len(), WINDOW * 21, "one window");
    p.e.e.commit_and_release();
    p.e.e.commit_and_release();
    assert!(p.e.frames().is_empty(), "no more until the link says the frames have gone");
    p.send(T0, &post(wk, 1, BACKUP_PIECES_MAX)).unwrap();
    assert_eq!(p.e.live().backups.waiting(&to), BACKUP_PIECES_MAX - WINDOW, "not started again");
    p.send(T0 + HOUR, &post(wk, 2, 2)).unwrap();
    assert!(p.e.frames().is_empty(), "the older post's frames are still on the link");
    let now = p.clock.now_ms();
    p.e.e.link(LinkEvent::LowSent { id: 7 }, now);
    assert_eq!(p.run(7), 21 + 1, "only the newer post");
    assert_eq!((p.heard(), p.m.pieces_held()), (held(wk, T0 + HOUR, 2), 2));
    // nothing goes when nothing is new
    p.send(T0 + HOUR, &post(wk, 2, 2)).unwrap();
    assert_eq!(p.run(7), 0);
}

/// The largest backup: whole at the mailbox, with no chunk of it left behind there.
#[test]
fn the_largest_backup_arrives_whole() {
    let mut p = pair("largest", 331);
    let wk = week_of(T0);
    p.link(7);
    p.send(T0, &post(wk, 1, BACKUP_PIECES_MAX)).unwrap();
    assert_eq!(p.run(7), (BACKUP_PIECES_MAX - 1) * 21 + 1);
    assert_eq!((p.heard(), p.m.pieces_held()), (held(wk, T0, BACKUP_PIECES_MAX as u8), BACKUP_PIECES_MAX));
}

/// A refused post is answered too, over the link; after the duty ended nothing is taken.
#[test]
fn a_refused_post_is_answered_over_the_link() {
    let mut p = pair("refused", 341);
    let (wk, ek) = (week_of(T0), p.e.key().0);
    p.link(7);
    p.send(T0 + 5, &post(wk, 1, 2)).unwrap();
    p.run(7);
    p.send(T0 + 4, &post(wk, 2, 3)).unwrap();
    p.run(7);
    assert_eq!((p.heard(), p.m.pieces_held()), (held(wk, T0 + 5, 2), 2), "an older post");
    p.m.live().store.conn().execute("UPDATE mailbox_duty SET state = 2 WHERE owner = ?1", [&ek[..]]).unwrap();
    p.send(T0 + 6, &post(wk, 3, 3)).unwrap();
    p.run(7);
    assert_eq!((p.heard(), p.m.pieces_held()), (held(wk, T0 + 5, 2), 2), "not served any more");
}

/// A commit that fails sends nothing; the same pieces go with the next one.
#[test]
fn pieces_whose_commit_failed_go_with_the_next() {
    let mut p = pair("commit", 351);
    let (wk, to) = (week_of(T0), p.m.key());
    p.link(7);
    p.send(T0, &post(wk, 1, 6)).unwrap();
    let backup = |p: &mut Pair| p.e.frames().into_iter().filter(|f| f.2).collect::<Vec<_>>();
    let sealed = backup(&mut p);
    p.e.live().store.conn().execute_batch("PRAGMA query_only = 1").unwrap();
    p.e.e.commit_and_release();
    p.e.live().store.conn().execute_batch("PRAGMA query_only = 0").unwrap();
    assert!(p.e.live().tap.is_empty() && p.e.live().low_frames.is_empty(), "nothing leaves");
    assert!(!sealed.is_empty() && backup(&mut p) == sealed, "sealed once");
    assert_eq!(p.e.live().backups.waiting(&to), 6);
    p.e.e.tick(T0);
    p.run(7);
    assert_eq!(p.heard(), held(wk, T0, 6));
}

/// Backup objects are taken from a live link only, and an answer only from an active mailbox.
#[test]
fn no_piece_is_taken_from_a_bundle_and_no_answer_from_anyone_but_a_mailbox() {
    let mut p = pair("only", 361);
    let (wk, ek, mk) = (week_of(T0), p.e.key(), p.m.key());
    let live = p.e.e.live.as_mut().unwrap();
    for (ct, payload) in post(wk, 1, 1).into_iter().chain(retag(wk, wk + 1, 1)) {
        live.send_quiet(&mk.0, ct, payload, T0, &mut *p.e.e.plat.rng);
    }
    p.settle();
    assert_eq!((p.heard(), p.m.pieces_held()), (None, 0));
    let lie = MailboxBackupHeld { week: wk, post_ms: T0, count: 1 };
    let say = |p: &mut Pair| {
        let live = p.m.e.live.as_mut().unwrap();
        live.send_quiet(&ek.0, ctype::MAILBOX_BACKUP_HELD, lie.encode().unwrap(), T0, &mut *p.m.e.plat.rng);
        p.settle();
    };
    p.e.live().store.conn().execute("UPDATE mailbox_own SET state = 1", []).unwrap();
    say(&mut p);
    assert_eq!(p.heard(), None, "asked, not active");
    assert_eq!(p.send(T0, &post(wk, 1, 1)), Err(MailboxSendError::NotAllowed));
    p.e.live().store.conn().execute("UPDATE mailbox_own SET state = 2", []).unwrap();
    say(&mut p);
    assert_eq!(p.heard(), Some(lie), "an active one's answer counts, also as a message");
    // the owner is no mailbox of the mailbox's
    let live = p.e.e.live.as_mut().unwrap();
    live.send_quiet(&mk.0, ctype::MAILBOX_BACKUP_HELD, lie.encode().unwrap(), T0, &mut *p.e.e.plat.rng);
    p.settle();
    assert!(p.m.live().backup_held.is_empty());
}

/// Orch's rulings 7797045695 (b), 7969634348 (1, 2) and 8028724370 (2): an internet link between the
/// owner and its mailbox is bound at both ends by the exchange that every link has (M4 §15.15), with
/// no stamped message, and a post can go. Not one to a node that isn't known as the mailbox's, nor a
/// LAN link whose filter has none of its tags.
#[test]
fn a_mailboxs_internet_link_is_bound_by_the_exchange_and_a_post_goes() {
    let mut p = pair("bind", 371);
    let (wk, en, mn, ek, mk) = (week_of(T0), p.e.node, p.m.node, p.e.key(), p.m.key());
    // `secs` seconds of ticks at both ends, and every frame between them
    let run = |p: &mut Pair, secs: u64| {
        for _ in 0..secs * 4 {
            let now = p.clock.0.fetch_add(250, Ordering::Relaxed) + 250;
            for n in [&mut p.e, &mut p.m] {
                n.e.tick(now);
                n.e.commit_and_release();
            }
            for from_e in [true, false] {
                let (a, b) = if from_e { (&mut p.e, &mut p.m) } else { (&mut p.m, &mut p.e) };
                for (id, pt) in std::mem::take(&mut a.live().tap) {
                    if matches!(Frame::decode(FrameSize::M, &pt), Ok(Frame::Flow(_))) {
                        b.e.link(LinkEvent::Frame { id, plain: Box::new(pt.try_into().unwrap()) }, now);
                        b.e.commit_and_release();
                    }
                }
            }
        }
    };
    // a LAN link without a filter, and an internet link to a node that E doesn't know as M's
    p.e.up(5, mn, LinkKind::Lan);
    p.m.up(5, en, LinkKind::Lan);
    p.e.up(6, mn, LinkKind::Internet);
    p.m.up(6, en, LinkKind::Internet);
    run(&mut p, 5);
    assert_eq!((p.route(), p.m.live().bound.len()), (None, 0));
    let c = hp_net::node::ContactEndpoint { account: mk.0, device_id: mk.1, node_key: mn, addr: "192.0.2.9:4000".parse().unwrap() };
    p.e.e.input(EngineInput::Net(hp_net::node::NetEvent::ContactEndpoint(c)));
    p.e.up(7, mn, LinkKind::Internet);
    p.m.up(7, en, LinkKind::Internet);
    run(&mut p, 3);
    assert_eq!((p.e.live().bound.clone(), p.m.live().bound.clone()), (BTreeMap::from([(7, mk)]), BTreeMap::from([(7, ek)])));
    assert!(p.e.live().hinted.is_empty() && p.m.live().hinted.is_empty(), "without a stamped message");
    assert_eq!(p.route(), Some(7));
    let now = p.clock.now_ms();
    p.send(now, &post(wk, 1, 2)).unwrap();
    p.run(7);
    assert_eq!(p.heard(), held(wk, now, 2));
}

/// The same over real links on loopback: the frames go through the link's writer, whose
/// `LowSent` brings each next window, and the mailbox's answer comes back.
#[test]
fn a_post_goes_through_the_links_writer() {
    let mut p = pair("wire", 381);
    let wk = week_of(T0);
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let start = |seed: u64| {
        let mut c = hp_link::ManagerConfig::lan(Vec::new());
        c.bind = std::net::Ipv4Addr::LOCALHOST.into();
        c.discovery = false;
        rt.block_on(async { hp_link::LinkManager::start(c, Box::new(TestRng::seeded(seed)), 0).unwrap() })
    };
    let ((a, mut ae), (b, mut be)) = (start(1), start(2));
    p.e.e.links = Some(a.clone());
    p.m.e.links = Some(b.clone());
    a.add_peer(b.local_addrs()[0]);
    let (ek, mk, rows) = (p.e.key(), p.m.key(), p.outbox());
    let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let (mut windows, mut sent) = (0, false);
    while p.heard() != held(wk, T0, 21) {
        assert!(std::time::Instant::now() < end, "no answer; {windows} windows gone, {:?} pieces wait", p.e.live().backups.waiting(&mk));
        for (n, rx, peer) in [(&mut p.e, &mut ae, mk), (&mut p.m, &mut be, ek)] {
            while let Ok(ev) = rx.try_recv() {
                let up = if let LinkEvent::Up { id, .. } = &ev { Some(*id) } else { None };
                windows += usize::from(matches!(ev, LinkEvent::LowSent { .. }));
                n.e.link(ev, T0);
                if let Some(id) = up {
                    n.live().bound.insert(id, peer);
                }
            }
            n.e.commit_and_release();
        }
        if !sent && p.route().is_some() && !p.m.live().bound.is_empty() {
            p.send(T0, &post(wk, 1, 21)).unwrap();
            sent = true;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!((p.m.pieces_held(), p.outbox()), (21, rows), "no row for a carrier");
    assert!(windows <= 21usize.div_ceil(WINDOW), "one `LowSent` per window: {windows}");
    a.shutdown();
    b.shutdown();
}

// ------------------------------------------------------------------ the posting over all of it

/// What M holds of E's backup, opened as a restoring device would: by its tags.
pub(super) fn opened(p: &mut Pair, keys: &RecoveryKeys) -> AccountBackupV2 {
    let (ek, now) = (p.e.key().0, p.clock.now_ms());
    let store = &mut p.m.live().store;
    let h = store.relay().held_set(&ek, now).unwrap().unwrap();
    let tags = keys.piece_tags(h.week, usize::from(h.count)).unwrap();
    let pieces: Vec<BackupPiece> = tags.iter().map(|t| BackupPiece::decode(&store.relay().piece_by_tag(t, now).unwrap().unwrap()).unwrap()).collect();
    AccountBackupV2::decode(&keys.open_v2(&ek, &BackupPiece::join(&pieces).unwrap()).unwrap()).unwrap()
}

/// The account slot was unlocked in this run, so the posting has its keys; link 7 is up and E past
/// the start's delay. Its first post is at M.
pub(super) fn posting(name: &str, seed: u64) -> (Pair, RecoveryKeys, u64) {
    let mut p = pair(name, seed);
    let live = p.e.e.live.as_mut().unwrap();
    let root = live.account.root_seed(&live.store, &mut *p.e.e.plat.vault, &mut NoAuth).unwrap();
    live.recovery = Some(RecoveryKeys::derive(&root));
    let keys = RecoveryKeys::derive(&root);
    p.link(7);
    p.tick(T0);
    p.run(7);
    assert_eq!(p.m.pieces_held(), 0, "not in the first minute");
    let t = T0 + 61_000;
    assert!(p.post_at(t) > 0);
    assert_eq!(p.heard().map(|h| (h.week, h.post_ms)), Some((week_of(t), t)));
    (p, keys, t)
}

impl Pair {
    /// E's driver tick at `now`. M was seen in the hour, so it stays the mailbox.
    fn tick(&mut self, now: u64) {
        self.clock.0.store(now, Ordering::Relaxed);
        let m = self.m.key().0;
        hp_identity::mailbox_store::record_seen(&mut self.e.live().store, &m, now, true).unwrap();
        self.e.e.tick(now);
    }
    /// A tick at `now`, and all that follows on link 7: how many frames of a backup went.
    pub(super) fn post_at(&mut self, now: u64) -> usize {
        self.tick(now);
        self.run(7)
    }
    /// E's `backup_mailbox` row: the post, its name at M, its week.
    fn confirmed(&mut self) -> Option<(u64, u64, u32)> {
        let row = self.e.live().store.conn().query_row("SELECT post_ms, sent_ms, week FROM backup_mailbox", [], |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64, r.get(2)?)));
        row.optional().unwrap()
    }
    /// The post that E's `BackupPosted` op names: its week and time.
    fn op(&mut self) -> Option<(u32, u64)> {
        hp_identity::syncstore::backup_posts(self.e.live().store.conn()).unwrap().first().map(|x| (x.week, x.posted_ms))
    }
}

/// M5a §6.1, end to end: what the owner changes is in the mailbox's store after the next tick, and
/// the mailbox's answer makes the op. Then nothing more goes, and nothing of it was a bundle.
#[test]
fn an_owners_change_reaches_the_mailboxs_store_and_the_mailbox_answers() {
    let (mut p, keys, t) = posting("owner", 391);
    let (wk, m) = (week_of(t), p.m.key().0);
    let b = opened(&mut p, &keys);
    assert_eq!((b.mailboxes.len(), b.mailboxes[0].account_id), (1, m));
    assert!(!b.settings.contains(&Setting::ReadReceipts(false)));
    assert_eq!((p.confirmed(), p.op()), (Some((t, t, wk)), Some((wk, t))));
    let (rows, seq) = (p.outbox(), b.seq);
    p.e.e.command(1, Command::SetSetting(api::Setting::ReadReceipts(false)));
    assert_eq!(p.post_at(t + HOUR - 1_000), 0, "one post an hour");
    let t = t + HOUR;
    assert!(p.post_at(t) > 0);
    let b = opened(&mut p, &keys);
    assert!(b.settings.contains(&Setting::ReadReceipts(false)) && b.seq > seq);
    assert_eq!((p.confirmed(), p.op()), (Some((t, t, wk)), Some((wk, t))));
    assert_eq!(p.post_at(t + 2 * HOUR), 0);
    p.unlink(7);
    p.link(7);
    assert_eq!(p.post_at(t + 3 * HOUR), 0, "nor on another link");
    assert_eq!(p.outbox(), rows, "never a bundle");
}

/// The week turns: the pieces move to its tags. A mailbox that lost them refuses that, and gets
/// the whole post on the same link; one that refuses the post too gets it again an hour later,
/// still on that link.
#[test]
fn the_weekly_retag_and_a_mailbox_that_lost_the_backup() {
    let (mut p, keys, t) = posting("weekly", 401);
    let (wk, ek, count) = (week_of(t), p.e.key().0, p.heard().unwrap().count);
    let turn = |k: u32| T0 + u64::from(k) * 7 * 24 * HOUR;
    assert!(p.post_at(turn(1)) <= 2, "one retag, no piece");
    assert_eq!((p.heard(), p.confirmed(), p.op()), (held(wk + 1, t, count), Some((t, t, wk + 1)), Some((wk + 1, t))));
    assert_eq!(opened(&mut p, &keys).made_week, wk);
    p.m.live().store.relay().drop_bucket(BucketKind::Recovery, &ek).unwrap();
    p.post_at(turn(2));
    assert_eq!((p.heard(), p.confirmed()), (held(0, 0, 0), None));
    assert!(p.post_at(turn(2) + 1_000) > 2);
    assert_eq!((p.heard(), p.confirmed()), (held(wk + 2, t, count), Some((t, t, wk + 2))));
    opened(&mut p, &keys);
    // it serves nobody for a while
    let serves = |p: &mut Pair, state: u8| p.m.live().store.conn().execute("UPDATE mailbox_duty SET state = ?1 WHERE owner = ?2", params![state, &ek[..]]).unwrap();
    p.m.live().store.relay().drop_bucket(BucketKind::Recovery, &ek).unwrap();
    serves(&mut p, 2);
    let at = turn(3);
    p.post_at(at);
    assert!(p.post_at(at + 1_000) > 2, "the whole post, refused");
    assert_eq!((p.heard(), p.confirmed()), (held(0, 0, 0), None));
    serves(&mut p, 1);
    assert_eq!(p.post_at(at + HOUR / 2), 0, "not before the next batch");
    assert!(p.post_at(at + HOUR + 2_000) > 2);
    assert_eq!((p.heard(), p.confirmed()), (held(wk + 3, t, count), Some((t, t, wk + 3))));
    opened(&mut p, &keys);
}

/// Another device of E's, whose clock is three days ahead, posted to M. E's next post is refused,
/// and goes again at once under the time after that one.
#[test]
fn a_change_gets_past_a_set_from_a_fast_clock() {
    let (mut p, keys, t) = posting("fast", 411);
    let (ek, fast) = (p.e.key().0, t + 3 * 24 * HOUR);
    let at = t + HOUR;
    let set = [([9; 8], vec![9; 50])];
    assert!(p.m.live().store.relay().store_set(&ek, 100 << 20, week_of(fast), fast, &[0xF; 16], &set, at, at + 90 * 24 * HOUR).unwrap().0);
    p.e.e.command(1, Command::SetSetting(api::Setting::ReadReceipts(false)));
    p.post_at(at);
    assert_eq!(p.heard(), held(week_of(fast), fast, 1));
    p.post_at(at + 1_000);
    assert_eq!(p.heard().map(|h| (h.week, h.post_ms)), Some((week_of(fast), fast + 1)));
    assert!(opened(&mut p, &keys).settings.contains(&Setting::ReadReceipts(false)));
    assert_eq!((p.confirmed(), p.op()), (Some((at, fast + 1, week_of(fast))), Some((week_of(at), at))), "the op has the post's own time");
}

/// The session with M goes in the middle of a post, and the link stays: the rest cannot be sealed.
/// The whole post goes again once that link is bound to a new session, not only on the next link.
#[test]
fn a_post_that_lost_its_session_goes_again_on_the_same_link() {
    let (mut p, keys, t) = posting("resession", 421);
    let mk = p.m.key();
    // more than one window of pieces
    let many = (0..1_500u32).map(|i| {
        let mut a = [0xCC; 32];
        a[..4].copy_from_slice(&i.to_be_bytes());
        a
    });
    crate::repair::store_blocks(&mut p.e.live().store, many, &mut TestRng::seeded(422));
    let t = t + 2 * HOUR;
    p.tick(t);
    p.round(7);
    assert!(p.e.live().backups.waiting(&mk) > 0, "in the middle of it");
    let k = p.e.live().dev.known.iter().find(|k| k.account == mk.0).unwrap().clone();
    p.e.live().dev.forget_device(&mk.0, &mk.1);
    p.run(7);
    assert_eq!(opened(&mut p, &keys).blocks.len(), 0);
    let live = p.e.e.live.as_mut().unwrap();
    live.dev.known.push(k.clone());
    let evs = live.dev.setup(&k, None, t, &mut *p.e.e.plat.rng).unwrap();
    live.emit_rows(&mk.0, evs);
    p.settle();
    assert_eq!(p.route(), None, "the link was that device's no more");
    let ek = p.e.key();
    p.e.live().bound.insert(7, mk);
    p.m.live().bound.insert(7, ek);
    for s in 1..5 {
        p.post_at(t + s * 1_000);
    }
    assert_eq!(opened(&mut p, &keys).blocks.len(), 1_500);
}

// ------------------------------------------------------------- while the storage is blocked

/// `n`'s disk is full, and its next step is the one that finds it so.
fn fill(n: &mut Node, to: &[u8; 32], now: u64) {
    let live = n.live();
    // no page of the file is free
    live.store.conn().execute_batch("VACUUM").unwrap();
    if !live.store.has_reserve() {
        live.store.make_reserve(&mut TestRng::seeded(3)).unwrap();
    }
    live.store.fill_disk_for_test(true);
    for _ in 0..60 {
        live.send_quiet(to, ctype::MAILBOX_RELEASE, vec![4], now, &mut TestRng::seeded(4));
    }
}

/// `n` has space again at `now`.
fn space(n: &mut Node, now: u64) {
    n.live().store.fill_disk_for_test(false);
    for _ in 0..3 {
        n.e.tick(now);
        n.e.commit_and_release();
    }
    assert!(!n.live().disk_full());
}

/// M3 §5.2, M5a §6.1: the step that finds the mailbox's disk full brings a whole post or a retag.
/// The room of the reserve is not for it: nothing is stored nor answered, and it is taken on the
/// next link once there is space.
#[test]
fn a_mailbox_with_a_full_disk_stores_no_post_and_answers_none() {
    for retagged in [false, true] {
        let (mut p, _keys, t) = posting(&format!("mfull{retagged}"), 431);
        let (ek, wk, was) = (p.e.key().0, week_of(t), p.heard());
        let now = t + 1_000;
        p.clock.0.store(now, Ordering::Relaxed);
        let (sent, objects) = if retagged { (t, retag(wk, wk + 1, was.unwrap().count)) } else { (now, post(wk, 9, 1)) };
        let will = if retagged { held(wk + 1, t, was.unwrap().count) } else { held(wk, now, 1) };
        p.send(sent, &objects).unwrap();
        let frames = p.e.frames();
        p.e.e.commit_and_release();
        fill(&mut p.m, &ek, now);
        for (id, pt, _) in frames {
            p.m.e.link(LinkEvent::Frame { id, plain: Box::new(pt.try_into().unwrap()) }, now);
        }
        p.m.e.commit_and_release();
        let live = p.m.live();
        assert!(live.disk_full() && live.unwritten.is_none(), "control: the step is written");
        assert!(live.keeper.is_empty() && live.sync_frames.is_empty());
        let has = |p: &mut Pair| p.m.live().store.relay().held_set(&ek, now).unwrap().map(|h| MailboxBackupHeld { week: h.week, post_ms: h.post_ms, count: h.count });
        assert_eq!(has(&mut p), was, "retag {retagged}: as before");
        space(&mut p.m, now + 40_000);
        p.unlink(7);
        p.link(7);
        p.send(sent, &objects).unwrap();
        p.run(7);
        assert_eq!((has(&mut p), p.heard()), (will, will), "retag {retagged}");
    }
}

/// The mailbox's answer comes in the step that finds the owner's disk full, or the storage refuses
/// what it changes: it is taken once there is room, without a new post.
#[test]
fn a_mailboxs_answer_is_kept_until_the_owners_storage_takes_it() {
    let (mut p, _keys, t) = posting("ofull", 441);
    let m = p.m.key().0;
    p.e.e.command(1, Command::SetSetting(api::Setting::ReadReceipts(false)));
    let at = t + HOUR;
    p.tick(at);
    while p.m.frames().is_empty() {
        p.round(7);
    }
    let answer = p.m.frames();
    p.m.e.commit_and_release();
    fill(&mut p.e, &m, at);
    for (id, pt, _) in answer {
        p.e.e.link(LinkEvent::Frame { id, plain: Box::new(pt.try_into().unwrap()) }, at);
    }
    p.e.e.commit_and_release();
    assert!(p.e.live().disk_full(), "control");
    assert_eq!((p.confirmed(), p.op(), p.e.live().held_later.len()), (Some((t, t, week_of(t))), Some((week_of(t), t)), 1));
    space(&mut p.e, at + 40_000);
    let done = (Some((at, at, week_of(at))), Some((week_of(at), at)));
    assert_eq!((p.confirmed(), p.op(), p.e.live().held_later.len()), (done.0, done.1, 0));
    // refused by a storage that is not full
    let (week, post_ms, count) = p.m.live().store.relay().held_set(&p.e.key().0, at).unwrap().map(|h| (h.week, h.post_ms, h.count)).unwrap();
    p.e.live().store.conn().execute("DELETE FROM backup_mailbox", []).unwrap();
    p.e.live().store.conn().execute_batch("PRAGMA query_only = 1").unwrap();
    p.e.live().on_backup_confirmed(&m, week, post_ms, count, at + 41_000);
    p.e.live().store.conn().execute_batch("PRAGMA query_only = 0").unwrap();
    assert_eq!(p.confirmed(), None);
    p.tick(at + 42_000);
    assert_eq!((p.confirmed(), p.e.live().held_later.len()), (done.0, 0));
}

/// While a commit of the owner's waits, its posting reads, makes and sends nothing, though a change
/// is due.
#[test]
fn an_owner_whose_commit_waits_posts_nothing() {
    let (mut p, keys, t) = posting("oblocked", 451);
    p.e.e.command(1, Command::SetSetting(api::Setting::ReadReceipts(false)));
    p.run(7);
    let out = |p: &mut Pair| p.e.live().store.conn().query_row("SELECT post_ms FROM backup_out", [], |r| r.get::<_, i64>(0)).unwrap() as u64;
    p.e.live().store.conn().execute_batch("PRAGMA query_only = 1").unwrap();
    p.e.live().dirty = true;
    p.e.e.commit_and_release();
    let checks = p.e.live().poster.checks;
    for h in 1..4 {
        p.clock.0.store(t + h * HOUR, Ordering::Relaxed);
        p.e.e.tick(t + h * HOUR);
        p.e.e.commit_and_release();
        assert!(p.e.live().unwritten.is_some(), "control");
        assert!(p.e.frames().is_empty());
        assert_eq!((out(&mut p), p.e.live().poster.checks), (t, checks));
    }
    p.e.live().store.conn().execute_batch("PRAGMA query_only = 0").unwrap();
    let at = t + 4 * HOUR;
    for s in 0..3 {
        p.post_at(at + s * 1_000);
    }
    assert!(opened(&mut p, &keys).settings.contains(&Setting::ReadReceipts(false)));
}

/// A chat's time in the list is that of the last message the user sees in it. An own key set goes to
/// every contact at once: it would give all chats its time. A new contact with whom nobody has written
/// yet has the time it was added.
#[test]
fn a_chats_time_is_that_of_what_the_user_sees() {
    let (mut p, _, _) = posting("chat-time", 730);
    let (own, m) = (p.e.key(), p.m.key().0);
    let live = p.e.live();
    let conv = conv_of(&m);
    let added: i64 = live.store.conn().query_row("SELECT added_ms FROM contact WHERE account_id = ?1", [&m[..]], |r| r.get(0)).unwrap();
    live.store.conn().execute("INSERT OR IGNORE INTO conversation (conv_id, kind, peer_account_id) VALUES (?1, 1, ?2)", params![&conv[..], &m[..]]).unwrap();
    let time = |live: &Live| live.conversations().into_iter().find(|c| c.conv.0 == conv).unwrap().last_ms;
    let write = |live: &Live, id: u8, what: u8, at: i64| {
        live.store
            .conn()
            .execute(
                "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state) VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, x'00', 1)",
                params![&conv[..], &[id; 8][..], &own.0[..], &own.1[..], at, what],
            )
            .unwrap();
    };
    write(live, 1, ctype::ADDRESS_KEY_SET, added + 5_000);
    assert_eq!(time(live), added as u64, "nobody has written yet");
    write(live, 2, ctype::TEXT, added + 6_000);
    write(live, 3, ctype::ADDRESS_KEY_SET, added + 7_000);
    assert_eq!(time(live), added as u64 + 6_000);
}
