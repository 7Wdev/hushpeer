//! E's and N's drivers against each other, with real stores and vaults: a whole link with and
//! without history, wrong digits, `Stored` lost (L6), a drop and a resume (L5), E restarted after
//! its commit point, the final ack lost and the verdict, a large history at both transaction
//! sizes (L8).

use std::collections::VecDeque;

use hp_crypto::test_rng::TestRng;
use hp_platform::{InMemoryVault, NoAuth};
use hp_store::sql::params;
use hp_wire::session::{ctype, ContentObject};

use super::*;

const T0: u64 = 1_800_000_000_000;
const BOB: [u8; 32] = [0xB0; 32];
/// The node at E's end of a link, and another device's.
const E_NODE: [u8; 32] = [0xE0; 32];
const OTHER: [u8; 32] = [0xDD; 32];

fn tmp(name: &str) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let k = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("hp-node-devlink-{name}-{k}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// Leftovers of N's temporary directory beside `dir`.
fn creating(dir: &Path) -> usize {
    let (Some(parent), Some(name)) = (dir.parent(), dir.file_name().and_then(|n| n.to_str())) else { return 0 };
    std::fs::read_dir(parent).map(|r| r.filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().starts_with(&format!("{name}.creating-"))).count()).unwrap_or(0)
}

/// What a test does to the traffic.
#[derive(Clone, Copy, PartialEq)]
enum Cut {
    None,
    /// Drop N's `Stored` and take the link down.
    Stored,
    /// Take the link down after this many history messages reached N.
    AfterHistory(usize),
    /// Lose every frame from N after this many history acks reached E (the final ack among them).
    AcksAfter(usize),
    /// Take the link down once this many frames have reached N since its store is in place.
    AtFrame(usize),
}

/// What is killed when a cut takes the link down, and started again from its store alone.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kill {
    Nobody,
    E,
    N,
    Both,
}

pub(crate) struct Pair {
    pub(crate) e: ELink,
    pub(crate) n: NLink,
    pub(crate) es: Store,
    pub(crate) ea: Account,
    pub(crate) evault: InMemoryVault,
    pub(crate) ns: Option<Store>,
    pub(crate) nvault: InMemoryVault,
    rng: TestRng,
    pub(crate) ndir: PathBuf,
    pub(crate) now: u64,
    /// The link's ids on E and on N, while it is up.
    pub(crate) up: Option<(u64, u64)>,
    next_id: u64,
    dials: usize,
    /// N reaches E when it dials (false: E has gone, or is unreachable).
    reachable: bool,
    to_n: VecDeque<Vec<u8>>,
    to_e: VecDeque<Vec<u8>>,
    pub(crate) e_ev: Vec<DlEvent>,
    pub(crate) n_ev: Vec<DlEvent>,
    pub(crate) published: usize,
    nodes: usize,
    cut: Cut,
    kill: Kill,
    /// More cuts, one after the other: after how many further frames, and what is killed.
    then: VecDeque<(usize, Kill)>,
    /// How long the killed ones stay off.
    off_ms: u64,
    txn: u32,
    /// E's node: another one after a restart.
    e_node: [u8; 32],
    frames_in: usize,
    /// E's snapshot fails.
    no_snapshot: bool,
    /// N cannot reach E again after the cut.
    gone_after_cut: bool,
    /// A wrong clock at the drop: E's and N's time then, ahead by this much.
    e_skew: u64,
    n_skew: u64,
    /// E's oldest message expires once the first history reached N (it is loaded last).
    expire_oldest: bool,
    history_in: usize,
    acks_in: usize,
    /// N's frames that `Cut::AcksAfter` kept from E.
    pub(crate) lost: Vec<Vec<u8>>,
}

/// E's store: Alice, with Bob as a contact and `msgs` messages from him.
fn e_side(msgs: u32, body: usize) -> (Store, Account, InMemoryVault, TestRng) {
    let mut rng = TestRng::seeded(7);
    let mut vault = InMemoryVault::new(&mut rng);
    let (store, acc) = Account::create(&tmp("e"), &mut vault, &mut NoAuth, &mut rng, T0, "Alice").unwrap();
    let c = hp_session::store::conv_id(&BOB);
    store.conn().execute("INSERT INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, 'Bob', 'bob', 1)", [&BOB[..]]).unwrap();
    store.conn().execute("INSERT INTO conversation (conv_id, kind, peer_account_id) VALUES (?1, 1, ?2)", params![&c[..], &BOB[..]]).unwrap();
    for i in 0..msgs {
        let id = (u64::from(i) + 1).to_be_bytes();
        let parents = if i == 0 { vec![] } else { vec![u64::from(i).to_be_bytes()] };
        let b = ContentObject { ctype: ctype::TEXT, sent_ms: T0 + u64::from(i), parents: parents.clone(), payload: vec![b'x'; body] }.encode().unwrap();
        store
            .conn()
            .execute(
                "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state, delivery, graph_pos) VALUES (?1, ?2, ?3, ?4, ?5, ?5, 1, ?6, 1, 2, ?7)",
                params![&c[..], &id[..], &BOB[..], &[7u8; 16][..], (T0 + u64::from(i)) as i64, b, i64::from(i)],
            )
            .unwrap();
        for p in parents {
            store.conn().execute("INSERT INTO message_parent (conv_id, message_id, parent_id) VALUES (?1, ?2, ?3)", params![&c[..], &id[..], &p[..]]).unwrap();
        }
    }
    (store, acc, vault, rng)
}

impl Pair {
    pub(crate) fn new(msgs: u32, body: usize, txn: u32) -> Self {
        let (es, ea, evault, mut rng) = e_side(msgs, body);
        let mut e = ELink::with_txn(txn);
        let listen: Vec<SocketAddr> = vec!["127.0.0.1:4000".parse().unwrap()];
        let out = e.start(&listen, T0, &mut rng).unwrap();
        let Some(DlOut::Event(DlEvent::Code(text))) = out.into_iter().next() else { panic!("a code") };
        let ndir = tmp("n");
        let (n, nout) = NLink::with_txn(&ndir, &text, T0, txn);
        let nvault = InMemoryVault::new(&mut rng);
        let mut p = Pair {
            e,
            n,
            es,
            ea,
            evault,
            ns: None,
            nvault,
            rng,
            ndir,
            now: T0,
            up: None,
            next_id: 1,
            dials: 0,
            reachable: true,
            to_n: VecDeque::new(),
            to_e: VecDeque::new(),
            e_ev: Vec::new(),
            n_ev: Vec::new(),
            published: 0,
            nodes: 0,
            cut: Cut::None,
            kill: Kill::Nobody,
            then: VecDeque::new(),
            off_ms: 0,
            txn,
            e_node: E_NODE,
            frames_in: 0,
            no_snapshot: false,
            gone_after_cut: false,
            e_skew: 0,
            n_skew: 0,
            expire_oldest: false,
            history_in: 0,
            acks_in: 0,
            lost: Vec::new(),
        };
        p.on_n_out(nout);
        p
    }

    fn on_e_out(&mut self, outs: Vec<DlOut>) {
        for o in outs {
            match o {
                DlOut::Frame { link, body } => {
                    if self.up.is_some_and(|(el, _)| el == link) {
                        self.to_n.push_back(body);
                    }
                }
                DlOut::Event(e) => self.e_ev.push(e),
                DlOut::WantSnapshot { copy } if self.no_snapshot => {
                    let more = self.e.on_snapshot_failed(copy, &mut self.es, self.now);
                    self.on_e_out(more);
                }
                DlOut::WantSnapshot { copy } => {
                    let snap = self.es.transaction(|tx, _| Snapshot::take(tx)).unwrap();
                    let more = self.e.on_snapshot(copy, snap, &mut self.es, self.now);
                    self.on_e_out(more);
                }
                DlOut::Publish { prekey } => {
                    assert!(!prekey.is_empty());
                    self.published += 1;
                }
                DlOut::Note(n) => note(&mut self.es, n),
                other => panic!("E does not ask for {other:?}"),
            }
        }
    }

    fn on_n_out(&mut self, outs: Vec<DlOut>) {
        for o in outs {
            match o {
                DlOut::Frame { link, body } => {
                    if self.up.is_some_and(|(_, nl)| nl == link) {
                        self.to_e.push_back(body);
                    }
                }
                DlOut::Event(e) => self.n_ev.push(e),
                DlOut::Dial(_) => self.dials += 1,
                DlOut::Ready(s, _) => self.ns = Some(*s),
                DlOut::Nodes(v) => self.nodes += v.len(),
                DlOut::Effects(_) => {}
                DlOut::Note(n) => note(self.ns.as_mut().unwrap(), n),
                other => panic!("N does not ask for {other:?}"),
            }
        }
    }

    fn connect(&mut self) {
        let (el, nl) = (self.next_id, self.next_id + 100);
        self.next_id += 1;
        self.up = Some((el, nl));
        let out = self.n.on_link_up(nl, &self.e_node, true, true, self.now, &mut self.rng);
        self.on_n_out(out);
    }

    fn down(&mut self) {
        let Some((el, nl)) = self.up.take() else { return };
        self.to_e.clear();
        self.to_n.clear();
        let out = self.e.on_link_down(el, self.now.wrapping_add(self.e_skew));
        self.on_e_out(out);
        let out = self.n.on_link_down(nl, self.now.wrapping_add(self.n_skew));
        self.on_n_out(out);
    }

    /// The cut: the link goes down, and what is to be killed starts again.
    fn cut_now(&mut self) {
        self.cut = Cut::None;
        self.down();
        if self.kill != Kill::Nobody {
            self.now += self.off_ms;
        }
        if matches!(self.kill, Kill::E | Kill::Both) {
            self.start_e();
        }
        if matches!(self.kill, Kill::N | Kill::Both) {
            self.start_n();
        }
        if self.gone_after_cut {
            self.reachable = false;
        }
        if let Some((k, kill)) = self.then.pop_front() {
            self.frames_in = 0;
            self.cut = Cut::AtFrame(k);
            self.kill = kill;
        }
    }

    /// E is killed and starts again: nothing but its store.
    fn start_e(&mut self) {
        self.e = ELink::with_txn(self.txn);
        if let Some((seed, port)) = self.e.restore(&mut self.es, &self.ea.account_id, &self.ea.device.dik, self.now).unwrap() {
            assert_eq!(port, 4000, "the port the code named");
            self.e_node = hp_link::identity::node_id_of(&seed).unwrap();
            assert_ne!(self.e_node, E_NODE);
        }
    }

    /// N is killed and starts again, its database read from the disk.
    fn start_n(&mut self) {
        drop(self.ns.take().expect("N's store is in place"));
        let mut s = Store::open(&self.ndir, &mut self.nvault, &mut NoAuth).unwrap();
        let (n, outs) = NLink::restore_with(&mut s, &self.ea.account_id, self.now, self.txn).unwrap();
        self.ns = Some(s);
        self.n = n.unwrap_or_else(|| NLink::empty(Path::new(""), self.now, self.txn));
        self.dials = 0;
        self.on_n_out(outs);
    }

    fn rows(s: &Store) -> [i64; 3] {
        ["history_out", "history_out_conv", "history_in"].map(|t| s.conn().query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get(0)).unwrap())
    }

    /// The copy ended whole, each message once, and nothing of it is left to resume from.
    fn whole(&self, msgs: i64, what: &str) {
        assert!(self.n_ev.iter().any(|e| matches!(e, DlEvent::HistoryCopied { complete: true, conversations: 1 })), "{what}: {:?}", self.n_ev);
        assert!(self.e_ev.iter().any(|e| matches!(e, DlEvent::HistoryCopied { complete: true, .. })), "{what}: {:?}", self.e_ev);
        assert!(!self.n_ev.iter().any(|e| matches!(e, DlEvent::HistoryCopied { complete: false, .. } | DlEvent::HistoryIncomplete)), "{what}: {:?}", self.n_ev);
        assert!(!self.e_ev.iter().any(|e| matches!(e, DlEvent::OfferRemove { .. })), "{what}: {:?}", self.e_ev);
        assert_eq!((self.n_messages(), self.nodes as i64), (msgs, msgs), "{what}: each message once");
        assert_eq!((Self::rows(&self.es), Self::rows(self.ns.as_ref().unwrap())), ([0; 3], [0; 3]), "{what}: the rows are gone");
        assert!(!self.n.active() && !self.e.in_session(), "{what}");
    }

    /// A link without history up to its last message: N's final ack is in `lost`, not at E.
    pub(crate) fn confirm_but_the_final_ack(&mut self) {
        self.cut = Cut::AcksAfter(0);
        self.confirm(false);
        assert!(!self.lost.is_empty(), "control: N acknowledged");
    }

    /// A link cut during the history copy, with E out of reach from then on.
    pub(crate) fn confirm_and_lose_the_link_in_the_copy(&mut self) {
        self.cut = Cut::AfterHistory(3);
        self.gone_after_cut = true;
        self.confirm(true);
        assert!(self.n.active() && self.n.link().is_none(), "control: N's copy waits for E");
    }

    /// Delivers until nothing moves.
    pub(crate) fn run(&mut self) {
        for _ in 0..1_000_000 {
            if self.up.is_none() && self.dials > 0 {
                self.dials = 0;
                if self.reachable {
                    self.connect();
                }
            }
            if let Some(b) = self.to_n.pop_front() {
                let Some((_, nl)) = self.up else { continue };
                // what kind of message, for the cuts: the part header's type, then its first byte
                let sealed = b.get(1) == Some(&msg_type::SEALED);
                let out = self.n.on_frame(nl, &b, self.ns.as_mut(), &mut self.nvault, &mut NoAuth, self.now, &mut self.rng);
                self.frames_in += usize::from(self.ns.is_some());
                let history = sealed && out.iter().any(|o| matches!(o, DlOut::Nodes(_)) || matches!(o, DlOut::Event(DlEvent::Linked)));
                self.on_n_out(out);
                if history {
                    self.history_in += 1;
                    if self.expire_oldest && self.history_in == 1 {
                        self.es.conn().execute("UPDATE message SET expires_ms = ?1 WHERE message_id = ?2", params![self.now as i64, &1u64.to_be_bytes()[..]]).unwrap();
                    }
                    if self.cut == Cut::AfterHistory(self.history_in) {
                        self.cut_now();
                    }
                }
                if self.cut == Cut::AtFrame(self.frames_in) {
                    self.cut_now();
                }
                continue;
            }
            if let Some(b) = self.to_e.pop_front() {
                let Some((el, _)) = self.up else { continue };
                if self.cut == Cut::Stored && self.e_ev.contains(&DlEvent::SendingAccount) && !self.e_ev.iter().any(|e| matches!(e, DlEvent::DeviceAdded { .. })) && self.n.stage_is_stored_sent() {
                    // N's `Stored` is lost with the link
                    self.cut = Cut::None;
                    self.down();
                    continue;
                }
                if let Cut::AcksAfter(k) = self.cut
                    && self.e.copies.first().is_some_and(|c| c.sender.is_some())
                {
                    if self.acks_in >= k {
                        self.lost.push(b);
                        continue;
                    }
                    self.acks_in += 1;
                }
                let out = self.e.on_frame(el, &b, &mut self.es, &self.ea, self.now, &mut self.rng);
                self.on_e_out(out);
                continue;
            }
            return;
        }
        panic!("no end");
    }

    /// The user steps: digits typed on E, the join accepted on N.
    pub(crate) fn confirm(&mut self, copy_history: bool) {
        self.run();
        self.confirm_digits(copy_history);
    }

    /// As `confirm`, for a test that has delivered N's `Accept` by hand.
    fn confirm_from_the_digits(&mut self) {
        self.run();
        self.confirm_digits(true);
    }

    fn confirm_digits(&mut self, copy_history: bool) {
        let d = self.n_ev.iter().find_map(|e| if let DlEvent::Digits(d) = e { Some(*d) } else { None }).expect("N shows the digits");
        let out = self.e.confirm(d, copy_history, &self.es, &self.ea, self.ea.root_seed(&self.es, &mut self.evault, &mut NoAuth).unwrap(), self.now);
        self.on_e_out(out);
        self.run();
        assert!(self.n_ev.iter().any(|e| matches!(e, DlEvent::Account { name, .. } if name == "Alice")), "N shows the account: {:?}", self.n_ev);
        let out = self.n.answer(true, "phone", self.now, &mut self.rng);
        self.on_n_out(out);
        self.run();
    }

    fn wait(&mut self, ms_: u64) {
        let end = self.now + ms_;
        while self.now < end {
            self.now = (self.now + 1_000).min(end);
            let out = self.e.tick(self.now);
            self.on_e_out(out);
            let out = self.n.tick(self.now, &mut self.rng);
            self.on_n_out(out);
            self.run();
        }
    }

    fn n_messages(&self) -> i64 {
        self.ns.as_ref().map_or(0, |s| s.conn().query_row("SELECT count(*) FROM message", [], |r| r.get(0)).unwrap())
    }

    fn e_devices(&self) -> usize {
        account::load_manifest(&self.es, &self.ea.account_id).unwrap().unwrap().0.devices.len()
    }
}

impl NLink {
    fn stage_is_stored_sent(&self) -> bool {
        matches!(self.stage, NStage::StoredSent)
    }
}

#[test]
fn a_whole_link_with_history() {
    let mut p = Pair::new(30, 100, HISTORY_TXN_RECORDS);
    p.confirm(true);
    assert!(p.n_ev.contains(&DlEvent::Linked), "{:?}", p.n_ev);
    assert!(p.n_ev.iter().any(|e| matches!(e, DlEvent::HistoryCopied { complete: true, conversations: 1 })), "{:?}", p.n_ev);
    assert!(p.e_ev.iter().any(|e| matches!(e, DlEvent::DeviceAdded { label, .. } if label == "phone")));
    assert!(p.e_ev.iter().any(|e| matches!(e, DlEvent::LinkDone { .. })));
    assert!(p.e_ev.iter().any(|e| matches!(e, DlEvent::HistoryCopied { complete: true, .. })), "{:?}", p.e_ev);
    assert_eq!(p.published, 1);
    assert_eq!(p.e_devices(), 2);
    let pending: i64 = p.es.conn().query_row("SELECT count(*) FROM manifest_publish_pending", [], |r| r.get(0)).unwrap();
    assert_eq!(pending, 1, "the next start publishes if the publish did not go out");
    assert_eq!(p.n_messages(), 30);
    assert_eq!(p.nodes, 30);
    assert!(p.ndir.exists() && creating(&p.ndir) == 0, "renamed into place");
    // N's account is E's, with both devices
    let ns = p.ns.as_ref().unwrap();
    let acc = Account::load(ns).unwrap();
    assert_eq!(acc.account_id, p.ea.account_id);
    assert_eq!(account::load_manifest(ns, &acc.account_id).unwrap().unwrap().0.devices.len(), 2);
    assert!(!p.n.active());
}

#[test]
fn a_link_without_history_ends_with_history_end_zero() {
    let mut p = Pair::new(5, 100, HISTORY_TXN_RECORDS);
    p.confirm(false);
    assert!(p.n_ev.contains(&DlEvent::Linked));
    assert_eq!(p.n_messages(), 0);
    assert!(p.n_ev.iter().any(|e| matches!(e, DlEvent::HistoryCopied { complete: true, conversations: 0 })));
    assert!(p.e_ev.iter().any(|e| matches!(e, DlEvent::LinkDone { .. })));
}

#[test]
fn three_wrong_digits_abort_and_nothing_is_published() {
    let mut p = Pair::new(1, 10, HISTORY_TXN_RECORDS);
    p.run();
    let d = p.n_ev.iter().find_map(|e| if let DlEvent::Digits(d) = e { Some(*d) } else { None }).unwrap();
    for i in 0..3 {
        let out = p.e.confirm((d + 1 + i) % 1_000_000, true, &p.es, &p.ea, p.ea.root_seed(&p.es, &mut p.evault, &mut NoAuth).unwrap(), p.now);
        p.on_e_out(out);
        p.run();
    }
    assert!(p.e_ev.contains(&DlEvent::WrongDigits { left: 2 }));
    assert!(p.e_ev.contains(&DlEvent::Failed(Failure::Aborted(AbortReason::WrongDigits))));
    assert!(p.n_ev.contains(&DlEvent::Failed(Failure::Aborted(AbortReason::WrongDigits))), "{:?}", p.n_ev);
    // the right digits now: refused, the code is burned
    let out = p.e.confirm(d, true, &p.es, &p.ea, p.ea.root_seed(&p.es, &mut p.evault, &mut NoAuth).unwrap(), p.now);
    assert!(out.is_empty());
    assert_eq!((p.published, p.e_devices()), (0, 1));
    assert!(!p.ndir.exists() && creating(&p.ndir) == 0);
}

/// L6: `Stored` is lost with the link. E never published; N re-dials, its `ResumeHello` gets no
/// answer (E has no keeper), and after `HISTORY_RESUME` N deletes its directory.
#[test]
fn stored_lost_leaves_no_half_linked_n() {
    let mut p = Pair::new(3, 10, HISTORY_TXN_RECORDS);
    p.cut = Cut::Stored;
    p.confirm(true);
    assert_eq!((p.published, p.e_devices()), (0, 1), "nothing published before Stored");
    assert!(p.e_ev.iter().any(|e| matches!(e, DlEvent::Failed(_))));
    assert!(creating(&p.ndir) == 1 && !p.ndir.exists(), "N waits, not renamed");
    p.wait(ms(HISTORY_RESUME) + 2_000);
    assert!(p.n_ev.contains(&DlEvent::Failed(Failure::NotConfirmed)), "{:?}", p.n_ev);
    assert!(!p.ndir.exists() && creating(&p.ndir) == 0, "deleted");
}

/// L5: the link drops half way through the history; N resumes and the copy is complete, with no
/// duplicates.
#[test]
fn a_drop_during_the_history_resumes_and_completes() {
    let mut p = Pair::new(400, 2_000, 50);
    p.cut = Cut::AfterHistory(4);
    p.confirm(true);
    assert!(p.n_ev.contains(&DlEvent::Linked));
    p.wait(5_000);
    assert!(p.n_ev.iter().any(|e| matches!(e, DlEvent::HistoryCopied { complete: true, .. })), "{:?}", p.n_ev);
    assert_eq!(p.n_messages(), 400);
    assert_eq!(p.nodes, 400, "each message once");
    assert!(p.e_ev.iter().any(|e| matches!(e, DlEvent::HistoryCopied { complete: true, .. })));
    assert!(!p.e_ev.iter().any(|e| matches!(e, DlEvent::OfferRemove { .. })));
}

/// L5 over a restart (orch, issue #1, 8005789664; the Stand-in's phone, 8005764887): either end is
/// killed during the copy, or both, right after a commit whose ack is lost with the link, or with a
/// batch half received. Each starts again from its store alone, and the copy ends whole.
#[test]
fn a_copy_goes_on_after_a_restart_of_either_end_or_of_both() {
    for kill in [Kill::E, Kill::N, Kill::Both] {
        for cut in [Cut::AfterHistory(1), Cut::AfterHistory(4), Cut::AtFrame(1), Cut::AtFrame(7), Cut::AtFrame(150), Cut::AtFrame(333), Cut::AtFrame(700)] {
            let what = match cut {
                Cut::AfterHistory(k) => format!("{kill:?} killed after commit {k}"),
                Cut::AtFrame(k) => format!("{kill:?} killed at frame {k}"),
                _ => unreachable!(),
            };
            let mut p = Pair::new(400, 2_000, 50);
            p.cut = cut;
            p.kill = kill;
            p.off_ms = 60_000;
            p.confirm(true);
            assert!(p.cut == Cut::None, "{what}: control: it was cut");
            p.wait(15_000);
            p.whole(400, &what);
        }
    }
}

/// Killed again and again, each time a little later: at the end nothing is missing or twice.
#[test]
fn a_copy_that_is_killed_again_and_again_ends_whole() {
    let mut p = Pair::new(400, 2_000, 50);
    p.cut = Cut::AtFrame(100);
    p.kill = Kill::Both;
    p.off_ms = 10_000;
    // some of them before the resume has brought anything new
    p.then = [(120, Kill::N), (3, Kill::E), (150, Kill::Both), (40, Kill::N), (1, Kill::Both), (97, Kill::E), (160, Kill::Both)].into();
    p.confirm(true);
    p.wait(120_000);
    assert!(p.then.is_empty() && p.cut == Cut::None, "control: {} left", p.then.len());
    p.whole(400, "again and again");
}

/// A message longer than one record, with the ack point inside it: a kill there leaves no half of it.
#[test]
fn a_kill_inside_a_long_message_leaves_no_half_of_it() {
    for kill in [Kill::E, Kill::N, Kill::Both] {
        for at in [1, 160, 175, 300, 640] {
            let mut p = Pair::new(12, 64_000, 1);
            p.cut = Cut::AtFrame(at);
            p.kill = kill;
            p.confirm(true);
            assert!(p.cut == Cut::None, "control: it was cut at {at}");
            p.wait(15_000);
            p.whole(12, &format!("{kill:?} at {at}"));
        }
    }
}

/// A copy without history, killed before the final ack is at E: it ends, and E has its verdict.
#[test]
fn a_link_without_history_ends_after_a_restart() {
    for kill in [Kill::E, Kill::N, Kill::Both] {
        let mut p = Pair::new(5, 100, HISTORY_TXN_RECORDS);
        p.confirm_but_the_final_ack();
        assert_eq!(Pair::rows(&p.es)[0], 1);
        p.kill = kill;
        p.cut_now();
        p.wait(2_000);
        // N had stored the end: it has nothing to resume, and shows up as an own device
        let out = p.e.seen_device(&p.ea.account_id, &p.e.copies.first().expect("E waits").device.clone());
        p.on_e_out(out);
        p.wait(ms(HISTORY_RESUME) + 2_000);
        assert!(p.e_ev.iter().any(|e| matches!(e, DlEvent::LinkDone { .. })), "{kill:?}");
        assert!(!p.e_ev.iter().any(|e| matches!(e, DlEvent::OfferRemove { .. })), "{kill:?}: {:?}", p.e_ev);
        assert_eq!((Pair::rows(&p.es), Pair::rows(p.ns.as_ref().unwrap())), ([0; 3], [0; 3]), "{kill:?}");
    }
}

/// The time runs out: the secrets go, N's store says that its history isn't whole, and every start
/// says so.
#[test]
fn a_copy_that_is_off_too_long_is_marked_for_good() {
    let secret = |s: &Store, t: &str| s.conn().query_row(&format!("SELECT count(*) FROM {t} WHERE secret_sealed IS NOT NULL"), [], |r| r.get::<_, i64>(0)).unwrap();
    let mut p = Pair::new(400, 2_000, 50);
    p.cut = Cut::AfterHistory(3);
    p.kill = Kill::Both;
    p.off_ms = ms(HISTORY_RESUME);
    p.confirm(true);
    let said = |p: &Pair| p.n_ev.iter().filter(|e| matches!(e, DlEvent::HistoryCopied { complete: false, .. })).count();
    assert_eq!(said(&p), 1, "at the start");
    p.wait(2_000);
    assert_eq!((secret(&p.es, "history_out"), secret(p.ns.as_ref().unwrap(), "history_in")), (0, 0));
    assert_eq!((Pair::rows(&p.es), Pair::rows(p.ns.as_ref().unwrap())), ([1, 0, 0], [0, 0, 1]), "E's verdict is open: no ack had reached it");
    for n in 2..4 {
        p.now += 86_400_000;
        p.start_n();
        assert_eq!(said(&p), n, "and at each one after it");
        assert!(!p.n.active());
    }
    // the same when the time runs out while the device is on
    let mut p = Pair::new(400, 2_000, 50);
    p.confirm_and_lose_the_link_in_the_copy();
    p.wait(ms(HISTORY_RESUME) + 2_000);
    assert_eq!((said(&p), secret(p.ns.as_ref().unwrap(), "history_in"), secret(&p.es, "history_out")), (1, 0, 0));
    p.start_n();
    assert_eq!(said(&p), 2);
}

/// E restarts before N has ever shown that it is there, and the window passes: E still offers to
/// remove it, at each start, until N shows up.
#[test]
fn an_open_verdict_outlives_a_restart_of_e() {
    let mut p = Pair::new(400, 2_000, 50);
    p.cut = Cut::AfterHistory(1);
    p.gone_after_cut = true;
    p.kill = Kill::E;
    p.confirm(true);
    let offers = |p: &Pair| p.e_ev.iter().filter(|e| matches!(e, DlEvent::OfferRemove { .. })).count();
    p.wait(ms(HISTORY_RESUME) - 5_000);
    assert_eq!(offers(&p), 0);
    p.wait(7_000);
    assert_eq!((offers(&p), Pair::rows(&p.es)), (1, [1, 0, 0]));
    p.start_e();
    p.wait(1_000);
    assert_eq!(offers(&p), 2);
    let d = p.e.copies[0].device;
    let out = p.e.seen_device(&p.ea.account_id, &d);
    p.on_e_out(out);
    p.wait(1_000);
    assert!(p.e_ev.iter().any(|e| matches!(e, DlEvent::OfferWithdrawn { .. })));
    p.start_e();
    p.wait(1_000);
    assert_eq!((offers(&p), Pair::rows(&p.es)), (2, [0; 3]));
}

/// Either device is removed during the copy: nothing is left at E, and N's copy counts as not whole.
#[test]
fn a_removed_device_takes_the_copy_with_it() {
    let mut p = Pair::new(400, 2_000, 50);
    p.confirm_and_lose_the_link_in_the_copy();
    let own = p.ea.account_id;
    let (e, n) = (p.ea.device.device_id, p.e.copies[0].device);
    let keys = p.ea.aik(&p.es, &mut p.evault, &mut NoAuth).unwrap();
    let (cur, _) = account::load_manifest(&p.es, &own).unwrap().unwrap();
    let without = |d: [u8; 16], rng: &mut TestRng| {
        let left: Vec<_> = cur.devices.iter().filter(|x| x.device_id != d).cloned().collect();
        hp_identity::manifest::build_manifest(&keys.aik, left, vec![d], cur.version, p.now / 1_000, rng).unwrap()
    };
    let (no_n, no_e) = (without(n, &mut p.rng), without(e, &mut p.rng));
    // a device of the same id in a contact's manifest is no own device
    assert_eq!((Pair::rows(&p.es)[0], Pair::rows(p.ns.as_ref().unwrap())[2]), (1, 1));
    account::accept_manifest(&mut p.es, &no_n, Some(&own), p.now).unwrap();
    assert_eq!(Pair::rows(&p.es), [0; 3]);
    account::accept_manifest(p.ns.as_mut().unwrap(), &no_e, Some(&own), p.now).unwrap();
    let out = p.n.device_removed(&e);
    p.on_n_out(out);
    assert!(!p.n.active() && p.n_ev.contains(&DlEvent::HistoryIncomplete));
    let left: Option<Vec<u8>> = p.ns.as_ref().unwrap().conn().query_row("SELECT secret_sealed FROM history_in", [], |r| r.get(0)).unwrap();
    assert!(left.is_none());
}

/// A nonce that E has answered gets no second answer, also after a restart; and E answers no
/// `ResumeHello` for a copy that is over.
#[test]
fn a_replayed_resume_hello_gets_no_answer_after_a_restart() {
    let mut p = Pair::new(400, 2_000, 50);
    p.confirm_and_lose_the_link_in_the_copy();
    p.kill = Kill::E;
    p.cut_now();
    p.reachable = false;
    let (_, hello) = p.n.of.as_ref().unwrap().resume(&mut p.rng).unwrap();
    let body = DevlinkPart { msg_type: msg_type::RESUME_HELLO, msg_seq: 0, part: 0, parts: 1, data: hello.1.clone() }.encode().unwrap();
    let answers = |p: &mut Pair, link: u64| {
        let out = p.e.on_frame(link, &body, &mut p.es, &p.ea, p.now, &mut p.rng);
        out.iter().filter(|o| matches!(o, DlOut::Frame { .. })).count()
    };
    assert_eq!(answers(&mut p, 901), 1);
    assert_eq!(answers(&mut p, 902), 0, "control: in memory");
    p.start_e();
    assert_eq!(answers(&mut p, 903), 0);
}

/// E's half of the copy is gone: N's `ResumeHello` gets no answer, and N, already renamed, ends
/// linked with the copy incomplete.
#[test]
fn when_e_has_no_half_any_more_n_ends_linked_with_the_copy_incomplete() {
    let mut p = Pair::new(400, 2_000, 50);
    p.confirm_and_lose_the_link_in_the_copy();
    p.es.conn().execute("DELETE FROM history_out", []).unwrap();
    p.reachable = true;
    p.start_e();
    p.wait(ms(HISTORY_RESUME) + 2_000);
    assert!(p.n_ev.contains(&DlEvent::Linked), "renamed before the drop");
    assert!(p.n_ev.iter().any(|e| matches!(e, DlEvent::HistoryCopied { complete: false, .. })), "{:?}", p.n_ev);
    let got = p.n_messages();
    assert!(got > 0 && got < 400, "{got}");
    assert!(p.ndir.exists() && creating(&p.ndir) == 0);
    assert_eq!(p.e_devices(), 2, "E's publish stands");
}

/// §2.5 step 7: the final ack is lost; E offers to remove N at the end of the window, and
/// withdraws the offer when a normal-session message from N arrives.
#[test]
fn a_lost_final_ack_offers_removal_until_n_shows_up() {
    let mut p = Pair::new(0, 10, HISTORY_TXN_RECORDS);
    p.cut = Cut::AcksAfter(0);
    p.confirm(false);
    assert!(p.n_ev.iter().any(|e| matches!(e, DlEvent::HistoryCopied { complete: true, .. })), "N is done");
    p.down();
    p.reachable = false;
    p.wait(ms(HISTORY_RESUME) + 2_000);
    let device = p.e_ev.iter().find_map(|e| if let DlEvent::OfferRemove { device } = e { Some(*device) } else { None }).expect("the offer");
    // a device id alone confirms nothing: another account's device with the same id
    let out = p.e.seen_device(&[0xEE; 32], &device);
    assert!(out.is_empty(), "never a device id alone");
    let out = p.e.seen_device(&p.ea.account_id, &device);
    p.on_e_out(out);
    assert!(p.e_ev.contains(&DlEvent::OfferWithdrawn { device }));
    assert!(p.e_ev.contains(&DlEvent::LinkDone { device }));
}

/// L8: records of about 60 KB at both transaction sizes; N acknowledges at 2 MiB of encodings, so
/// the copy never stalls.
#[test]
fn large_records_reach_the_end_at_both_transaction_sizes() {
    for txn in [500, 5_000] {
        let mut p = Pair::new(80, 60_000, txn);
        p.confirm(true);
        assert!(p.n_ev.iter().any(|e| matches!(e, DlEvent::HistoryCopied { complete: true, .. })), "txn {txn}: {:?}", p.n_ev);
        assert_eq!(p.n_messages(), 80);
    }
}

/// A wrong proof is counted, never answered, and the 8th shows `CodeAttacked`; the real N still
/// links (L4). Hellos past the rate are dropped unchecked.
#[test]
fn wrong_proofs_are_counted_and_the_real_n_still_links() {
    let mut p = Pair::new(1, 10, HISTORY_TXN_RECORDS);
    let junk = DevlinkPart { msg_type: msg_type::HELLO, msg_seq: 0, part: 0, parts: 1, data: vec![hp_wire::consts::DEVLINK_VERSION; 1_265] };
    for k in 0..8u64 {
        // a fresh link each, one Hello a second: all checked
        p.now += 1_000;
        let w = DevlinkPart { msg_seq: 0, ..junk.clone() }.encode().unwrap();
        let out = p.e.on_frame(500 + k, &w, &mut p.es, &p.ea, p.now, &mut p.rng);
        assert!(out.iter().all(|o| !matches!(o, DlOut::Frame { .. })), "no answer");
        p.on_e_out(out);
    }
    assert_eq!(p.e_ev.iter().filter(|e| **e == DlEvent::CodeAttacked).count(), 1);
    p.confirm(true);
    assert!(p.n_ev.contains(&DlEvent::Linked));
}

/// Step 6 (§2.7): `HISTORY_TXN_RECORDS` at 500 against 5 000, measured through both drivers
/// (E's loads, sealing, framing, N's opening, commits and acks). Ignored by default; run with
/// `--ignored --nocapture`; `N` sets the message count (default 50 000), `BODY` the text size.
#[test]
#[ignore]
fn measure_history_txn_records() {
    let count: u32 = std::env::var("N").ok().and_then(|v| v.parse().ok()).unwrap_or(50_000);
    let body: usize = std::env::var("BODY").ok().and_then(|v| v.parse().ok()).unwrap_or(100);
    for txn in [500u32, 5_000, 500, 5_000] {
        let mut p = Pair::new(count, body, txn);
        let bytes: i64 = p.es.conn().query_row("SELECT sum(length(body)) FROM message", [], |r| r.get(0)).unwrap();
        let t = std::time::Instant::now();
        p.confirm(true);
        let s = t.elapsed().as_secs_f64();
        assert!(p.n_ev.iter().any(|e| matches!(e, DlEvent::HistoryCopied { complete: true, .. })));
        assert_eq!(p.n_messages(), i64::from(count));
        println!("PROBE txn {txn}: {count} messages, {:.1} MB of bodies, {s:.2} s from the digits, {:.1} MB/s, {:.0} messages/s", bytes as f64 / 1e6, bytes as f64 / 1e6 / s, f64::from(count) / s);
    }
}

const YEAR: u64 = 365 * 86_400_000;

/// Recurring bug 1, a wrong clock: N's clock is a year ahead when `Stored` is lost with the link,
/// then right. N still deletes its directory within `HISTORY_RESUME` of the right time, not a year
/// later.
#[test]
fn n_clock_a_year_ahead_at_the_drop_then_right() {
    let mut p = Pair::new(3, 10, HISTORY_TXN_RECORDS);
    p.cut = Cut::Stored;
    p.n_skew = YEAR;
    p.confirm(true);
    assert_eq!(p.e_devices(), 1);
    p.wait(ms(HISTORY_RESUME) + 5_000);
    assert!(p.n_ev.contains(&DlEvent::Failed(Failure::NotConfirmed)), "{:?}", p.n_ev);
    assert!(!p.ndir.exists() && creating(&p.ndir) == 0);
}

/// Recurring bug 1 on E: its clock is a year ahead when the link drops before the final ack, then
/// right. E still offers to remove the unconfirmed device within `HISTORY_RESUME`.
#[test]
fn e_clock_a_year_ahead_at_the_drop_then_right() {
    let mut p = Pair::new(0, 10, HISTORY_TXN_RECORDS);
    p.cut = Cut::AcksAfter(0);
    p.confirm(false);
    p.e_skew = YEAR;
    p.down();
    p.reachable = false;
    p.wait(ms(HISTORY_RESUME) + 5_000);
    assert!(p.e_ev.iter().any(|e| matches!(e, DlEvent::OfferRemove { .. })), "{:?}", p.e_ev);
}

/// Recurring bug 1, the other way: the clock a year behind at the drop, then right. Nothing waits
/// a year either; the window ends at once at the right time, as it would have long passed.
#[test]
fn n_clock_a_year_behind_at_the_drop_then_right() {
    let mut p = Pair::new(3, 10, HISTORY_TXN_RECORDS);
    p.cut = Cut::Stored;
    p.n_skew = 0u64.wrapping_sub(YEAR);
    p.confirm(true);
    p.wait(ms(HISTORY_RESUME) + 5_000);
    assert!(p.n_ev.contains(&DlEvent::Failed(Failure::NotConfirmed)), "{:?}", p.n_ev);
    assert!(!p.ndir.exists() && creating(&p.ndir) == 0);
}

/// Recurring bug 2, a stop between two commits: N stops after `Stored`, before E's confirmation.
/// Its temporary directory is all that is left, and the next start without an account removes
/// it (`Store::remove_leftovers_at`, run by the engine at every such start).
#[test]
fn n_stopped_after_stored_leaves_nothing_after_its_next_start() {
    let mut p = Pair::new(3, 10, HISTORY_TXN_RECORDS);
    p.cut = Cut::Stored;
    p.confirm(true);
    assert_eq!(creating(&p.ndir), 1);
    // the stop: N's driver is gone with its pending store
    p.n = NLink::start(&tmp("other"), "hushpeer-link:x", p.now).0;
    hp_store::Store::remove_leftovers_at(&p.ndir).unwrap();
    assert!(!p.ndir.exists() && creating(&p.ndir) == 0);
}

/// Recurring bug 4, a removed device with things queued: N is revoked while its copy waits for a
/// resume. The copy ends, and E offers nothing about a device the user already removed.
#[test]
fn a_removed_device_s_copy_ends_without_an_offer() {
    let mut p = Pair::new(400, 2_000, 50);
    p.cut = Cut::AfterHistory(2);
    p.gone_after_cut = true;
    p.confirm(true);
    let device = p.e_ev.iter().find_map(|e| if let DlEvent::DeviceAdded { device, .. } = e { Some(*device) } else { None }).unwrap();
    let out = p.e.device_removed(&p.ea.account_id, &device);
    p.on_e_out(out);
    p.wait(ms(HISTORY_RESUME) + 5_000);
    assert!(!p.e_ev.iter().any(|e| matches!(e, DlEvent::OfferRemove { .. })), "{:?}", p.e_ev);
    assert!(p.e.copies.is_empty(), "nothing is kept for it");
}

/// Recurring bug 5, expiry while another step needs it: a message expires after the commit point,
/// before its turn to be loaded. It is not sent, and the copy still ends complete.
#[test]
fn a_message_expiring_during_the_copy_is_left_out() {
    // more than E's 4 MiB window, so the oldest message is loaded only after N's first acks
    let mut p = Pair::new(200, 30_000, 500);
    p.expire_oldest = true;
    p.confirm(true);
    assert!(p.n_ev.iter().any(|e| matches!(e, DlEvent::HistoryCopied { complete: true, .. })), "{:?}", p.n_ev);
    assert_eq!(p.n_messages(), 199);
}

impl Pair {
    /// Another own device in E's manifest, from before the link; with `label` its name on E.
    pub(crate) fn add_own_device(&mut self, label: Option<&str>) -> [u8; 16] {
        let id = self.ea.account_id;
        let keys = self.ea.aik(&self.es, &mut self.evault, &mut NoAuth).unwrap();
        let k = DeviceKeys::generate(&mut self.rng, &[]);
        let device = k.device_id;
        let (rec, _) = hp_identity::prekey::create_spk(&k.dsk, device, 1, T0 / 1000, &mut self.rng).unwrap();
        let entry = Account { account_id: id, aik_pub: keys.aik_pub.clone(), device: k, display_name: String::new() }.device_entry(3);
        let (cur, _) = account::load_manifest(&self.es, &id).unwrap().unwrap();
        let mut devs = cur.devices.clone();
        devs.push(entry);
        let m = hp_identity::manifest::build_manifest(&keys.aik, devs, vec![], cur.version, 1, &mut self.rng).unwrap();
        account::accept_manifest(&mut self.es, &m, Some(&id), T0).unwrap();
        account::accept_prekey(&mut self.es, &id, &rec, T0).unwrap();
        if let Some(l) = label {
            self.label(&device, l);
        }
        device
    }

    pub(crate) fn label(&self, device: &[u8; 16], label: &str) {
        self.es.conn().execute("INSERT INTO own_device (device_id, label) VALUES (?1, ?2) ON CONFLICT (device_id) DO UPDATE SET label = excluded.label", params![&device[..], label]).unwrap();
    }

    /// An `Unblock` row on E: N marks every own device but the one that linked it for it.
    fn unblock_row(&self) {
        let me = self.ea.device.device_id;
        self.es
            .conn()
            .execute("INSERT INTO sync_lww (kind, key, counter, device_id, undoes) VALUES (6, ?1, 2, ?2, ?3)", params![&[&[0xAB; 32][..], &1u64.to_be_bytes()[..], &me[..]].concat(), &me[..], &[&1u64.to_be_bytes()[..], &me[..]].concat()])
            .unwrap();
    }

    fn n_marks(&self) -> Vec<Vec<u8>> {
        let mut st = self.ns.as_ref().expect("N is linked").conn().prepare("SELECT to_device FROM sync_mark").unwrap();
        st.query_map([], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect()
    }
}

/// N knows which device linked it from the `LinkedBy` record alone (§2.5 step 3), whatever the
/// devices are called: with one other device, with labels of their own, and with empty or equal
/// ones, which could not link before the record existed. N marks the third device, never E.
#[test]
fn a_third_device_links_whatever_the_labels_are() {
    let labels = [(None, None), (None, Some("tablet")), (Some("laptop"), None), (Some("phone 1"), Some("phone 1")), (Some("laptop"), Some("tablet"))];
    for (e_label, other) in labels {
        let mut p = Pair::new(0, 10, HISTORY_TXN_RECORDS);
        let me = p.ea.device.device_id;
        if let Some(l) = e_label {
            p.label(&me, l);
        }
        let other_id = p.add_own_device(other);
        p.unblock_row();
        p.confirm(false);
        assert!(p.n_ev.contains(&DlEvent::Linked), "{e_label:?} {other:?}: {:?}", p.n_ev);
        assert_eq!((p.published, p.e_devices()), (1, 3), "{e_label:?} {other:?}");
        assert_eq!(p.n_marks(), vec![other_id.to_vec()], "{e_label:?} {other:?}: the third device, not E");
    }
    let mut p = Pair::new(0, 10, HISTORY_TXN_RECORDS);
    p.unblock_row();
    p.confirm(false);
    assert!(p.n_ev.contains(&DlEvent::Linked), "{:?}", p.n_ev);
    assert!(p.n_marks().is_empty(), "E is the only other device: N holds exactly its rows");
}

impl Pair {
    /// A link up to E's `SendingAccount`: the state is sent, `Stored` is not back yet.
    pub(crate) fn until_account_sent(&mut self, copy_history: bool) {
        self.run();
        let d = self.n_ev.iter().find_map(|e| if let DlEvent::Digits(d) = e { Some(*d) } else { None }).expect("the digits");
        let out = self.e.confirm(d, copy_history, &self.es, &self.ea, self.ea.root_seed(&self.es, &mut self.evault, &mut NoAuth).unwrap(), self.now);
        self.on_e_out(out);
        self.run();
        let out = self.n.answer(true, "phone", self.now, &mut self.rng);
        self.on_n_out(out);
        while !self.e_ev.contains(&DlEvent::SendingAccount) {
            let (el, nl) = self.up.unwrap();
            if let Some(b) = self.to_n.pop_front() {
                let out = self.n.on_frame(nl, &b, self.ns.as_mut(), &mut self.nvault, &mut NoAuth, self.now, &mut self.rng);
                self.on_n_out(out);
                continue;
            }
            let b = self.to_e.pop_front().unwrap_or_else(|| panic!("stopped: E {:?} N {:?}", self.e_ev, self.n_ev));
            let out = self.e.on_frame(el, &b, &mut self.es, &self.ea, self.now, &mut self.rng);
            self.on_e_out(out);
        }
    }

    /// N takes the state and answers with `Stored`, which is returned and not given to E: the
    /// message that takes E to its commit point.
    pub(crate) fn stored_of_n(&mut self) -> Vec<Vec<u8>> {
        self.until_account_sent(false);
        let (_, nl) = self.up.unwrap();
        while let Some(b) = self.to_n.pop_front() {
            let out = self.n.on_frame(nl, &b, self.ns.as_mut(), &mut self.nvault, &mut NoAuth, self.now, &mut self.rng);
            self.on_n_out(out);
        }
        assert!(self.n.stage_is_stored_sent(), "control: N stored the state");
        self.to_e.drain(..).collect()
    }
}

/// The stand-in's d1: while a link is under way (the state is sent, `Stored` not yet back), the
/// user removes another own device on E. It stays removed: the manifest the link built is from
/// before, so the commit point stores nothing and aborts.
#[test]
fn a_device_removed_while_a_link_is_under_way_stays_removed() {
    let mut p = Pair::new(1, 10, HISTORY_TXN_RECORDS);
    let id = p.ea.account_id;
    let r = p.add_own_device(None);
    p.until_account_sent(false);
    let keys = p.ea.aik(&p.es, &mut p.evault, &mut NoAuth).unwrap();
    account::revoke_device(&mut p.es, &p.ea, &keys, &r, p.now, &mut p.rng).unwrap();
    let (m, after) = account::load_manifest(&p.es, &id).unwrap().unwrap();
    assert!(m.revoked.contains(&r) && !m.devices.iter().any(|d| d.device_id == r), "control: removed");
    p.run();
    let (m, now) = account::load_manifest(&p.es, &id).unwrap().unwrap();
    assert!(!m.devices.iter().any(|d| d.device_id == r), "the link put the removed device back");
    assert!(m.revoked.contains(&r), "and forgot that it was removed");
    assert!(now == after, "the revocation's manifest stands");
    let conflicts: i64 = p.es.conn().query_row("SELECT count(*) FROM manifest_conflict", [], |x| x.get(0)).unwrap();
    assert_eq!(conflicts, 0, "no conflict warning over the user's own change");
    assert_eq!(p.published, 0);
    assert!(p.e_ev.iter().any(|e| matches!(e, DlEvent::Failed(_))) && p.n_ev.iter().any(|e| matches!(e, DlEvent::Failed(_))), "E {:?} N {:?}", p.e_ev, p.n_ev);
    assert!(!p.ndir.exists() && creating(&p.ndir) == 0, "nothing is left on N");
}

/// The commit point marks N (§4.3, Q-S19) for exactly the `Unblock` rows it did not get: one that
/// E stored after the state was sent, not the one the state carried. Until `Stored`, E keeps of the
/// state only its kind 6 rows (the stream starts with the root seed).
#[test]
fn the_commit_point_marks_n_for_the_unblock_rows_it_did_not_get() {
    let mut p = Pair::new(0, 10, HISTORY_TXN_RECORDS);
    p.unblock_row();
    p.until_account_sent(false);
    let kept = &p.e.pre.as_ref().unwrap().sent;
    assert!(kept.len() == 1 && kept.iter().all(|i| matches!(i, StateItem::SyncLww(l) if l.kind == 6)), "{} items kept", kept.len());
    let me = p.ea.device.device_id;
    let late = [&[0xCD; 32][..], &3u64.to_be_bytes()[..], &me[..]].concat();
    p.es
        .conn()
        .execute("INSERT INTO sync_lww (kind, key, counter, device_id, undoes) VALUES (6, ?1, 4, ?2, ?3)", params![&late, &me[..], &[&3u64.to_be_bytes()[..], &me[..]].concat()])
        .unwrap();
    p.run();
    let device = p.e_ev.iter().find_map(|e| if let DlEvent::DeviceAdded { device, .. } = e { Some(*device) } else { None }).expect("the commit point");
    let mut st = p.es.conn().prepare("SELECT to_device, key FROM sync_mark").unwrap();
    let marks: Vec<(Vec<u8>, Vec<u8>)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|x| x.unwrap()).collect();
    assert_eq!(marks, vec![(device.to_vec(), late)]);
}

/// An error in the commit point's last write (N's label): nothing at all is stored, not the
/// manifest, the publish mark, N's prekey record or its marks, and the link is aborted.
#[test]
fn an_error_at_the_commit_point_stores_nothing_and_aborts() {
    let mut p = Pair::new(1, 10, HISTORY_TXN_RECORDS);
    let id = p.ea.account_id;
    p.until_account_sent(false);
    // stored after the state was sent, so the commit point would mark N for it
    p.unblock_row();
    let (_, before) = account::load_manifest(&p.es, &id).unwrap().unwrap();
    let count = |p: &Pair, t: &str| -> i64 { p.es.conn().query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get(0)).unwrap() };
    let tables = ["manifest_publish_pending", "prekey", "own_device", "sync_mark", "manifest_conflict"];
    let rows: Vec<i64> = tables.iter().map(|t| count(&p, t)).collect();
    p.es.conn().execute_batch("CREATE TEMP TRIGGER injected BEFORE INSERT ON main.own_device BEGIN SELECT RAISE(ABORT, 'injected'); END").unwrap();
    p.run();
    assert!(account::load_manifest(&p.es, &id).unwrap().unwrap().1 == before, "the manifest was stored");
    assert_eq!(tables.iter().map(|t| count(&p, t)).collect::<Vec<_>>(), rows, "{tables:?}");
    assert_eq!(p.published, 0);
    assert!(!p.e_ev.iter().any(|e| matches!(e, DlEvent::DeviceAdded { .. })), "{:?}", p.e_ev);
    let aborted = DlEvent::Failed(Failure::Aborted(AbortReason::Internal));
    assert!(p.e_ev.contains(&aborted) && p.n_ev.contains(&aborted), "E {:?} N {:?}", p.e_ev, p.n_ev);
    assert!(!p.ndir.exists() && creating(&p.ndir) == 0, "nothing is left on N");
}

/// 6c, point 4a: E's snapshot fails after the commit point. E still ends the link: `HistoryEnd(0)`,
/// so N is confirmed, renamed and linked. E's user is told that the history was not copied.
#[test]
fn a_failed_snapshot_still_ends_the_link() {
    let mut p = Pair::new(5, 10, HISTORY_TXN_RECORDS);
    p.no_snapshot = true;
    p.confirm(true);
    assert!(p.n_ev.contains(&DlEvent::Linked), "N waits for a confirmation: {:?}", p.n_ev);
    assert_eq!(p.n_messages(), 0);
    assert!(p.e_ev.iter().any(|e| matches!(e, DlEvent::LinkDone { .. })));
    assert!(p.e_ev.contains(&DlEvent::HistoryCopied { conversations: 0, complete: false }), "{:?}", p.e_ev);
    p.wait(ms(HISTORY_RESUME) + 2_000);
    assert!(!p.e_ev.iter().any(|e| matches!(e, DlEvent::OfferRemove { .. })));
    assert!(!p.n.active());
}

/// 6c, point 4b: N shows its proof only on a link it dialed itself. One that another device on the
/// network opened to it gets nothing, and N still waits for its own dial.
#[test]
fn n_says_hello_only_on_a_link_it_dialed() {
    let mut p = Pair::new(1, 10, HISTORY_TXN_RECORDS);
    let out = p.n.on_link_up(900, &OTHER, true, false, p.now, &mut p.rng);
    assert!(out.is_empty(), "nothing on a link someone else opened: {out:?}");
    let out = p.n.on_link_up(901, &OTHER, false, true, p.now, &mut p.rng);
    assert!(out.is_empty(), "nor on one that is not a LAN link: {out:?}");
    assert_eq!(p.n.link(), None);
    p.confirm(true);
    assert!(p.n_ev.contains(&DlEvent::Linked), "{:?}", p.n_ev);
    assert_eq!(p.n_messages(), 1);
}

/// After a drop N resumes only with E's node, which it knows since the `Offer`. With discovery on,
/// it also dials others then, and the same dial could have gone to one of them.
#[test]
fn n_resumes_only_on_a_link_to_es_node() {
    let mut p = Pair::new(400, 2_000, 50);
    p.cut = Cut::AfterHistory(4);
    p.gone_after_cut = true;
    p.confirm(true);
    for (link, peer, lan, dialed) in [(900, OTHER, true, false), (901, OTHER, true, true), (902, E_NODE, false, true)] {
        let out = p.n.on_link_up(link, &peer, lan, dialed, p.now, &mut p.rng);
        assert!(out.is_empty(), "{link}: {out:?}");
    }
    // its own next dial
    p.reachable = true;
    p.wait(HINT_DIAL_MS + 1_000);
    assert!(p.n_ev.iter().any(|e| matches!(e, DlEvent::HistoryCopied { complete: true, .. })), "{:?}", p.n_ev);
    assert_eq!(p.n_messages(), 400);
}

/// E's app is killed in the middle of the copy: its link just goes silent, and N isn't told. E is back on
/// another link. N goes on there after 2 s, not after the 30 s of a dead link; at once if that link
/// is to the node that E has after a restart; and not at all while E still talks on the old one.
#[test]
fn n_leaves_a_silent_link_for_another_one_to_es_node() {
    for again in [false, true] {
        let mut p = Pair::new(400, 2_000, 50);
        p.cut = Cut::AfterHistory(4);
        p.gone_after_cut = true;
        p.confirm(true);
        // the copy goes on over 300, and then nothing comes any more
        let out = p.n.on_link_up(300, &E_NODE, true, false, p.now, &mut p.rng);
        assert_eq!(hello_on(&out), vec![300]);
        let peer = if again { p.n.e_again.unwrap() } else { E_NODE };
        let mut out = p.n.on_link_up(301, &peer, true, false, p.now, &mut p.rng);
        if !again {
            assert!(out.is_empty(), "300 may still be alive");
            assert!(p.n.tick(p.now + LINK_SILENT_MS - 1, &mut p.rng).is_empty(), "not before its time");
            p.now += LINK_SILENT_MS;
            out = p.n.tick(p.now, &mut p.rng);
        }
        assert_eq!((hello_on(&out), closed(&out)), (vec![300, 301], vec![]), "again {again}: an abort on the old one, the hello on the new");
        assert!(dialed(&out).is_empty(), "nothing to dial");
        p.dials = 0;
        p.up = Some((200, 301));
        p.on_n_out(out);
        p.run();
        assert!(p.n_ev.iter().any(|e| matches!(e, DlEvent::HistoryCopied { complete: true, .. })), "again {again}: {:?}", p.n_ev);
        assert_eq!(p.n_messages(), 400);
    }
}

/// Without another link to E's node a silent link is kept for the 30 s, and one that comes up to somebody
/// else changes nothing.
#[test]
fn a_silent_link_is_kept_when_there_is_no_other_one_to_e() {
    let mut p = Pair::new(400, 2_000, 50);
    p.cut = Cut::AfterHistory(4);
    p.gone_after_cut = true;
    p.confirm(true);
    p.n.on_link_up(300, &E_NODE, true, false, p.now, &mut p.rng);
    let again = p.n.e_again.unwrap();
    for (link, peer, lan) in [(301, OTHER, true), (302, E_NODE, false), (303, again, false)] {
        assert!(p.n.on_link_up(link, &peer, lan, false, p.now, &mut p.rng).is_empty(), "{link}");
    }
    assert!(p.n.tick(p.now + LINK_SILENT_MS + 1, &mut p.rng).is_empty());
    assert!(p.n.tick(p.now + ms(LINK_TRANSFER_IDLE) - 1, &mut p.rng).is_empty());
    let out = p.n.tick(p.now + ms(LINK_TRANSFER_IDLE), &mut p.rng);
    assert_eq!(hello_on(&out), vec![300], "a drop as before: an abort, and no hello yet");
    assert!(!dialed(&out).is_empty(), "it dials");
}

/// After a drop E may find N on the LAN and dial it before N's own dial gets through, or while N
/// still holds the old link: N resumes on that link as well.
#[test]
fn n_resumes_on_a_link_that_es_node_opened() {
    for early in [false, true] {
        let mut p = Pair::new(400, 2_000, 50);
        p.cut = Cut::AfterHistory(4);
        p.gone_after_cut = true;
        p.confirm(true);
        let mut out = p.n.on_link_up(300, &E_NODE, true, false, p.now, &mut p.rng);
        assert_eq!(hello_on(&out), vec![300], "early {early}");
        let mut link = 300;
        if early {
            // another one comes up while N still holds that, which then drops: taken at the next
            // tick, not at N's next dial
            assert!(p.n.on_link_up(301, &E_NODE, true, false, p.now, &mut p.rng).is_empty());
            p.n.on_link_down(300, p.now);
            out = p.n.tick(p.now, &mut p.rng);
            assert_eq!(hello_on(&out), vec![301]);
            link = 301;
        }
        p.dials = 0;
        p.up = Some((200, link));
        p.on_n_out(out);
        p.run();
        assert!(p.n_ev.iter().any(|e| matches!(e, DlEvent::HistoryCopied { complete: true, .. })), "early {early}: {:?}", p.n_ev);
        assert_eq!(p.n_messages(), 400);
    }
}

/// N with a code of `ports`, all on this machine, and what it did at once.
fn n_with(ports: &[u16], p: &mut Pair) -> (NLink, Vec<DlOut>) {
    let listen: Vec<SocketAddr> = ports.iter().map(|x| SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), *x)).collect();
    let out = p.e.start(&listen, p.now, &mut p.rng).unwrap();
    let Some(DlOut::Event(DlEvent::Code(text))) = out.into_iter().next() else { panic!("a code") };
    NLink::start(&tmp("hints"), &text, p.now)
}

fn dialed(out: &[DlOut]) -> Vec<u16> {
    out.iter().filter_map(|o| if let DlOut::Dial(a) = o { Some(a.port()) } else { None }).collect()
}

fn closed(out: &[DlOut]) -> Vec<LinkId> {
    out.iter().filter_map(|o| if let DlOut::Close(l) = o { Some(*l) } else { None }).collect()
}

fn hello_on(out: &[DlOut]) -> Vec<LinkId> {
    let mut v: Vec<LinkId> = out.iter().filter_map(|o| if let DlOut::Frame { link, .. } = o { Some(*link) } else { None }).collect();
    v.dedup();
    v
}

/// The hints are dialed 250 ms apart, each once, and none any more once a link is up. With none
/// up, N gives up when the last one has had its time.
#[test]
fn the_hints_are_dialed_250_ms_apart() {
    let mut p = Pair::new(0, 10, HISTORY_TXN_RECORDS);
    let (mut n, out) = n_with(&[1, 2, 3, 4], &mut p);
    let t = p.now;
    assert_eq!(dialed(&out), vec![1]);
    let mut got = Vec::new();
    for k in 1..=20u64 {
        for port in dialed(&n.tick(t + k * 50, &mut p.rng)) {
            got.push((k * 50, port));
        }
    }
    assert_eq!(got, vec![(250, 2), (500, 3), (750, 4)]);
    assert!(n.tick(t + 750 + HINT_DIAL_MS - 1, &mut p.rng).is_empty() && n.active(), "the last one still has time");
    let out = n.tick(t + 750 + HINT_DIAL_MS, &mut p.rng);
    assert!(out.iter().any(|o| matches!(o, DlOut::Event(DlEvent::Failed(Failure::Unreachable)))), "{out:?}");

    let (mut n, _) = n_with(&[1, 2, 3, 4], &mut p);
    assert_eq!(dialed(&n.tick(t + 250, &mut p.rng)), vec![2]);
    assert_eq!(hello_on(&n.on_link_up(7, &E_NODE, true, true, t + 260, &mut p.rng)), vec![7]);
    assert!((1..20).all(|k| dialed(&n.tick(t + 260 + k * 100, &mut p.rng)).is_empty()), "a link is up: no more dials");
}

/// The first link is another device's. It gives no `Offer`: after its time N closes it and says
/// `Hello` on the next one that is up, with a fresh key; that one is E, and the rest are closed.
#[test]
fn n_goes_on_when_the_first_address_is_not_e() {
    let mut p = Pair::new(1, 10, HISTORY_TXN_RECORDS);
    let (n, _) = n_with(&[1, 2, 3], &mut p);
    p.n = n;
    let t = p.now;
    p.n.tick(t + 250, &mut p.rng);
    let first = p.n.on_link_up(7, &OTHER, true, true, t + 300, &mut p.rng);
    assert_eq!(hello_on(&first), vec![7]);
    // two more come up meanwhile: they wait, and get nothing
    assert!(p.n.on_link_up(108, &E_NODE, true, true, t + 400, &mut p.rng).is_empty());
    assert!(p.n.on_link_up(109, &OTHER, true, true, t + 500, &mut p.rng).is_empty());
    assert!(p.n.tick(t + 300 + HINT_DIAL_MS - 1, &mut p.rng).is_empty(), "the first still has time");
    let t = t + 300 + HINT_DIAL_MS;
    assert_eq!(closed(&p.n.tick(t, &mut p.rng)), vec![7]);
    let next = p.n.tick(t + 250, &mut p.rng);
    assert_eq!(hello_on(&next), vec![108]);
    let body = |o: &[DlOut]| o.iter().find_map(|x| if let DlOut::Frame { body, .. } = x { Some(body.clone()) } else { None }).unwrap();
    assert!(body(&first) != body(&next), "a fresh key and nonce");
    // E answers on that link
    p.now = t + 250;
    p.dials = 0;
    p.up = Some((8, 108));
    for b in next.into_iter().filter_map(|o| if let DlOut::Frame { body, .. } = o { Some(body) } else { None }) {
        let out = p.e.on_frame(8, &b, &mut p.es, &p.ea, p.now, &mut p.rng);
        p.on_e_out(out);
    }
    let mut shut = Vec::new();
    while let Some(b) = p.to_n.pop_front() {
        let out = p.n.on_frame(108, &b, None, &mut p.nvault, &mut NoAuth, p.now, &mut p.rng);
        shut.extend(closed(&out));
        p.on_n_out(out.into_iter().filter(|o| !matches!(o, DlOut::Close(_))).collect());
    }
    assert_eq!(shut, vec![109], "the others are closed once E has answered");
    p.n_ev.clear();
    p.confirm_from_the_digits();
    assert!(p.n_ev.contains(&DlEvent::Linked), "{:?}", p.n_ev);
    assert_eq!(closed(&p.n.on_link_up(110, &OTHER, true, true, p.now, &mut p.rng)), Vec::<LinkId>::new(), "after the link, others' links are none of its business");
}

/// The wrong device closes the link itself, or it was the last address: N goes on at once, or
/// ends as an unanswered code does.
#[test]
fn a_wrong_device_that_hangs_up_is_left_at_once() {
    let mut p = Pair::new(1, 10, HISTORY_TXN_RECORDS);
    let (mut n, _) = n_with(&[1, 2], &mut p);
    let t = p.now;
    n.on_link_up(7, &OTHER, true, true, t + 10, &mut p.rng);
    assert!(n.on_link_down(7, t + 20).is_empty() && n.active());
    assert_eq!(dialed(&n.tick(t + 250, &mut p.rng)), vec![2]);
    assert_eq!(hello_on(&n.on_link_up(8, &OTHER, true, true, t + 300, &mut p.rng)), vec![8]);
    let out = n.tick(t + 300 + ms(LINK_OFFER_TIMEOUT), &mut p.rng);
    assert!(out.iter().any(|o| matches!(o, DlOut::Event(DlEvent::Failed(Failure::CodeExpired)))), "{out:?}");
    // while the digits are compared, a late link of the code's is closed
    let mut p = Pair::new(1, 10, HISTORY_TXN_RECORDS);
    p.run();
    assert_eq!(closed(&p.n.on_link_up(99, &OTHER, true, true, p.now, &mut p.rng)), vec![99]);
}

/// The chat had a timer when N was linked, and it is changed after that. A contact's message that
/// was sent under the old one goes when it is read on N, whether N has the message that set the
/// old timer (with the history) or only knows the timer (without), and one sent after the change
/// goes by the new. With the history, one written before the timer stays.
#[test]
fn the_timer_a_chat_had_at_the_link_covers_what_was_sent_under_it() {
    let hour = 3_600_000i64;
    let conv = hp_session::store::conv_id(&BOB);
    for history in [false, true] {
        let mut p = Pair::new(2, 10, HISTORY_TXN_RECORDS);
        // E: message 1, the timer, message 2; neither is read
        let on = |t: u64, s: u32| ContentObject { ctype: ctype::DISAPPEARING, sent_ms: t, parents: vec![], payload: s.to_be_bytes().to_vec() }.encode().unwrap();
        let put = |s: &Store, id: u8, t: u64, pos: i64, ct: u8, body: &[u8]| {
            s.conn()
                .execute(
                    "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state, delivery, graph_pos) VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7, 1, 0, ?8)",
                    params![&conv[..], &[id; 8][..], &BOB[..], &[7u8; 16][..], t as i64, i64::from(ct), body, pos],
                )
                .unwrap();
        };
        p.es.conn().execute("UPDATE message SET graph_pos = 2, sent_ms = ?1 WHERE message_id = ?2", params![(T0 + 2) as i64, &2u64.to_be_bytes()[..]]).unwrap();
        put(&p.es, 0x71, T0 + 1, 1, ctype::DISAPPEARING, &on(T0 + 1, 3_600));
        p.es.conn().execute("UPDATE conversation SET disappearing_s = 3600", []).unwrap();
        p.confirm(history);
        assert!(p.n_ev.contains(&DlEvent::Linked));
        let ns = p.ns.as_mut().unwrap();
        // on N, live: one more under the old timer, the timer off, and one after that
        let text = |t: u64| ContentObject { ctype: ctype::TEXT, sent_ms: t, parents: vec![], payload: b"live".to_vec() }.encode().unwrap();
        for (id, t, pos, ct, body) in [(0x72u8, 10, 10, ctype::TEXT, text(T0 + 10)), (0x73, 20, 20, ctype::DISAPPEARING, on(T0 + 20, 0)), (0x74, 30, 30, ctype::TEXT, text(T0 + 30))] {
            put(ns, id, T0 + t, pos, ct, &body);
            let a = crate::view::Arrival { conv, id: [id; 8], sender: BOB, own_account: p.ea.account_id, content: &body, graph_pos: pos, now_ms: T0 + t, read_receipts: true };
            ns.transaction(|tx, _| {
                crate::view::arrive(tx, &a)?;
                crate::view::settle(tx, std::slice::from_ref(&a), &[9; 16], &Default::default()).map(|_| ())
            })
            .unwrap();
        }
        let read = T0 + 1_000;
        let expiry = |s: &mut Store, id: [u8; 8]| -> Option<i64> {
            s.transaction(|tx, _| crate::view::read_elsewhere(tx, &conv, &p.ea.account_id, &[id], read, read).map(|_| ())).unwrap();
            s.conn().query_row("SELECT expires_ms FROM message WHERE message_id = ?1", [&id[..]], |r| r.get(0)).unwrap()
        };
        let goes = Some(read as i64 + hour);
        assert_eq!((expiry(ns, [0x72; 8]), expiry(ns, [0x74; 8])), (goes, None), "history {history}: live, under the old timer and after it");
        if history {
            assert_eq!((expiry(ns, 1u64.to_be_bytes()), expiry(ns, 2u64.to_be_bytes())), (None, goes), "copied, before the timer and under it");
        }
    }
}

/// Two copies open when E stops: E comes back as the node of the one whose commit point was later,
/// whichever was heard from last (M5a §2.7, "Finding each other"). Its seed takes E's device key:
/// `resume_secret`, which N has too, gives another one.
#[test]
fn e_comes_back_as_the_node_of_the_copy_linked_last() {
    let (mut store, acc, _v, mut rng) = {
        let mut rng = TestRng::seeded(91);
        let mut vault = InMemoryVault::new(&mut rng);
        let (s, a) = Account::create(&tmp("two"), &mut vault, &mut NoAuth, &mut rng, T0, "Alice").unwrap();
        (s, a, vault, rng)
    };
    let (first, second) = ([9u8; 16], [2u8; 16]);
    for (d, secret, port) in [(first, [1u8; 32], 7001u16), (second, [2; 32], 7002)] {
        let sealed = store.sealer().seal(&mut rng, "history_out", "secret_sealed", &d, &secret).unwrap();
        store.transaction(|tx, _| linkresume::out_begin(tx, &d, &sealed, &[5; 32], port, false, T0)).unwrap();
    }
    linkresume::out_progress(&mut store, &first, None, &[], T0 + 9_000).unwrap();
    let mut e = ELink::new();
    let (seed, port) = e.restore(&mut store, &acc.account_id, &acc.device.dik, T0 + 10_000).unwrap().unwrap();
    assert_eq!(port, 7002);
    let sealed = store.sealer().seal(&mut rng, "history_out", "secret_sealed", &second, &[2; 32]).unwrap();
    let of = hp_identity::devlink::Resumable::open(store.sealer(), "history_out", &second, &sealed, [5; 32]).unwrap();
    assert_eq!(seed.expose_secret(), of.node_seed(&acc.device.dik).expose_secret());
    let other = hp_identity::keys::DeviceKeys::generate(&mut rng, &[]);
    assert_ne!(seed.expose_secret(), of.node_seed(&other.dik).expose_secret(), "N, with its own device key");
    assert_ne!(seed.expose_secret(), hp_crypto::derive_key::<32>(&hp_crypto::labels::DEVLINK_RESUME_NODE, &[2; 32]).expose_secret(), "nor without one");
}
