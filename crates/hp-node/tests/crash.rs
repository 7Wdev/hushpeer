//! M3 spec §10.7: crash points through the engine (feature `crash-points`). Chain A - B - C, B
//! relaying A's messages to C. Set up once and snapshotted; each case restores the snapshot, sends
//! 20 messages A → C, stops one node dead at one persist point (as a kill would), restarts it, and
//! checks that C holds every message exactly once and in send order, and A each own message once.
//! Then (M5a §7.7) joins with a stop between the main commit and an identity op (`join_case`), and
//! the same for a mailbox ask, its answer and a release (`mailbox_case`).
//!
//! M5a step 6d: C is also A's mailbox; A is stopped between a rotation's commit and the commit of
//! its sends, and after the restart A, its address key set at C and C's duty name the same keys.
//!
//! Run: `cargo test -p hp-node --release --features crash-points --test crash -- --nocapture`

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hp_node::api::{Command, ConvId, Event};
use hp_node::power::{SimulatedPower, SystemClock};
use hp_node::{start, CommandSender, Config, CrashAt, EventReceiver, Platform};
use hp_platform::{DefaultLanInterfaces, FixedAuth, PassphraseVault};

const N: usize = 20;
const PORTS: [u16; 3] = [47201, 47202, 47203];
const PASS: &str = "crash test passphrase";
/// One test at a time: they share the ports and the directories.
static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Node {
    tx: CommandSender,
    rx: EventReceiver,
}

impl Node {
    fn wait<T>(&mut self, secs: u64, what: &str, mut f: impl FnMut(&Event) -> Option<T>) -> Option<T> {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if let Some(e) = self.rx.recv_timeout(Duration::from_millis(100))
                && let Some(t) = f(&e)
            {
                return Some(t);
            }
        }
        eprintln!("timeout waiting for {what}");
        None
    }

    fn must<T>(&mut self, secs: u64, what: &str, f: impl FnMut(&Event) -> Option<T>) -> T {
        self.wait(secs, what, f).unwrap_or_else(|| panic!("timeout waiting for {what}"))
    }

    fn stop(mut self) {
        self.tx.send(Command::Shutdown);
        self.wait(30, "Stopped", |e| matches!(e, Event::Stopped).then_some(()));
    }

    /// The conversation's texts in graph order.
    fn texts(&mut self, conv: ConvId) -> Vec<String> {
        self.tx.send(Command::LoadMessages { conv, limit: 1000 });
        // oldest first (the API's order)
        self.must(30, "Messages", |e| if let Event::Messages { items, .. } = e { Some(items.iter().map(|i| i.text.clone()).collect::<Vec<_>>()) } else { None })
    }
}

fn node(dir: &Path, i: usize, crash: Option<CrashAt>) -> Node {
    let mut cfg = Config::new(dir.to_path_buf());
    cfg.discovery = false;
    cfg.bind = IpAddr::V4(Ipv4Addr::LOCALHOST);
    cfg.port = PORTS[i];
    cfg.label = format!("crash{i}");
    cfg.lan = Some(Vec::new());
    cfg.rotation = Duration::from_secs(3600);
    // the chain: A <- B <- C (B dials A, C dials B); a restarted node dials its neighbours
    let peers: &[usize] = match i {
        0 => &[1],
        1 => &[0, 2],
        _ => &[1],
    };
    for p in peers {
        cfg.peers.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), PORTS[*p]));
    }
    cfg.crash = crash;
    let plat = Platform {
        vault: Box::new(PassphraseVault),
        auth: Box::new(FixedAuth::new(PASS)),
        power: Arc::new(SimulatedPower::full()),
        lan_interfaces: Box::new(DefaultLanInterfaces),
        clock: Arc::new(SystemClock),
        rng: Box::new(hp_link::rng::OsRng),
        net: Arc::new(hp_node::preview::OsNet),
        internet: Arc::new(hp_node::ProductionNet),
    };
    let (tx, rx) = start(cfg, plat).expect("start");
    let mut n = Node { tx, rx };
    n.must(30, "Started", |e| matches!(e, Event::Started { .. }).then_some(()));
    n
}

fn copy_dir(from: &Path, to: &Path) {
    let _ = std::fs::remove_dir_all(to);
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
    }
}

fn base() -> PathBuf {
    std::env::temp_dir().join(format!("hp-node-crash-{}", std::process::id()))
}

/// A and C become contacts through B; the three directories are snapshotted.
fn setup() -> (ConvId, ConvId) {
    let snap: Vec<PathBuf> = (0..3).map(|i| base().join(format!("snap{i}"))).collect();
    for d in &snap {
        let _ = std::fs::remove_dir_all(d);
    }
    let mut a = node(&snap[0], 0, None);
    let mut b = node(&snap[1], 1, None);
    let mut c = node(&snap[2], 2, None);
    for (n, name) in [(&mut a, "A"), (&mut b, "B"), (&mut c, "C")] {
        n.tx.send(Command::CreateAccount { display_name: name.into() });
        n.must(60, "AccountReady", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }
    a.tx.send(Command::CreateInvite { reusable: false });
    let link = a.must(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    c.tx.send(Command::OpenInvite { link });
    let cc = c.must(300, "contact C", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    let ca = a.must(300, "contact A", |e| if let Event::ContactAdded { conv, .. } = e { Some(*conv) } else { None });
    // let the identity exchange settle before the snapshot
    std::thread::sleep(Duration::from_secs(5));
    a.stop();
    b.stop();
    c.stop();
    (ca, cc)
}

/// One case; returns a line for the report, and whether it passed.
fn case(k: usize, who: usize, at: CrashAt, ca: ConvId, cc: ConvId) -> (String, bool) {
    let dirs: Vec<PathBuf> = (0..3).map(|i| base().join(format!("case{k}-{i}"))).collect();
    for (i, d) in dirs.iter().enumerate() {
        copy_dir(&base().join(format!("snap{i}")), d);
    }
    let mut n: Vec<Option<Node>> = (0..3).map(|i| Some(node(&dirs[i], i, (i == who).then_some(at)))).collect();
    std::thread::sleep(Duration::from_secs(2));
    let a = n[0].as_mut().unwrap();
    for i in 0..N {
        a.tx.send(Command::SendText { conv: ca, text: format!("m{i:02}"), reply_to: None, preview: None });
        std::thread::sleep(Duration::from_millis(50));
    }
    // the crash
    let crashed = n[who].as_mut().unwrap().wait(90, "the crash point", |e| matches!(e, Event::Error { detail, .. } if detail.starts_with("crash point")).then_some(())).is_some();
    if crashed {
        // the dead engine's sockets go with its runtime; restart from the same directory
        drop(n[who].take());
        std::thread::sleep(Duration::from_secs(1));
        n[who] = Some(node(&dirs[who], who, None));
    }
    // A's committed own messages: each once, a prefix of the send order (a kill loses commands
    // that were never committed, and only those). C must hold exactly A's list.
    let all: Vec<String> = (0..N).map(|i| format!("m{i:02}")).collect();
    std::thread::sleep(Duration::from_secs(3));
    let own: Vec<String> = n[0].as_mut().unwrap().texts(ca).into_iter().filter(|t| t.starts_with('m')).collect();
    let end = Instant::now() + Duration::from_secs(180);
    let mut got = Vec::new();
    while Instant::now() < end {
        got = n[2].as_mut().unwrap().texts(cc).into_iter().filter(|t| t.starts_with('m')).collect();
        if got.len() >= own.len() {
            break;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    let own_ok = own[..] == all[..own.len()];
    let want = own.clone();
    let ok = own_ok && got == want && (who == 0 || own.len() == N);
    let line = format!(
        "{} {:?}: crash {}; C has {} ({}), A has {} own ({})",
        ["A", "B", "C"][who],
        at,
        if crashed { "hit" } else { "NOT REACHED" },
        got.len(),
        if got == want { "= A's, exactly once, in order" } else { "WRONG" },
        own.len(),
        if own_ok { "each once, send order" } else { "WRONG" }
    );
    for x in n.into_iter().flatten() {
        x.stop();
    }
    for d in &dirs {
        let _ = std::fs::remove_dir_all(d);
    }
    (line, ok && crashed)
}

/// M5a §7.7 (the PC agent's review point B1): a stop between the main commit and an identity op,
/// during a join. A fresh chain; A invites C, and node `who` (A or C) stops at `at`: before its
/// `k`-th waiting control op (the other side's manifest, prekey record and address key set, in
/// that order), before its `k`-th waiting request or ack, or (orch's ruling 7812318125) after
/// its `k`-th op that left sends waiting, before the commit that carries them. After the restart, which applies what waited, both hold the other as a contact and a
/// message from A reaches C.
fn join_case(i: usize, who: usize, at: CrashAt, reusable: bool) -> (String, bool) {
    let dirs: Vec<PathBuf> = (0..3).map(|j| base().join(format!("join{i}-{j}"))).collect();
    for d in &dirs {
        let _ = std::fs::remove_dir_all(d);
    }
    let mut n: Vec<Option<Node>> = (0..3).map(|j| Some(node(&dirs[j], j, (j == who).then_some(at)))).collect();
    for (j, name) in ["A", "B", "C"].into_iter().enumerate() {
        let x = n[j].as_mut().unwrap();
        x.tx.send(Command::CreateAccount { display_name: name.into() });
        x.must(60, "AccountReady", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    }
    let a = n[0].as_mut().unwrap();
    a.tx.send(Command::CreateInvite { reusable });
    let link = a.must(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
    n[2].as_mut().unwrap().tx.send(Command::OpenInvite { link });
    if reusable {
        // a reusable link's request waits for A's user
        let a = n[0].as_mut().unwrap();
        let id = a.must(120, "C's request", |e| if let Event::ContactRequest { id, .. } = e { Some(*id) } else { None });
        a.tx.send(Command::AnswerRequest { id, accept: true });
    }
    let crashed = n[who].as_mut().unwrap().wait(300, "the crash point", |e| matches!(e, Event::Error { detail, .. } if detail.starts_with("crash point")).then_some(())).is_some();
    if crashed {
        drop(n[who].take());
        std::thread::sleep(Duration::from_secs(1));
        n[who] = Some(node(&dirs[who], who, None));
    }
    // the conversation as listed: a restarted node announces its contacts while it starts,
    // before `node` returns
    let contact = |x: &mut Node| {
        let end = Instant::now() + Duration::from_secs(300);
        while Instant::now() < end {
            x.tx.send(Command::ListConversations);
            if let Some(Some(c)) = x.wait(5, "conversations", |e| if let Event::Conversations(v) = e { Some(v.first().map(|i| i.conv)) } else { None }) {
                return Some(c);
            }
            std::thread::sleep(Duration::from_secs(2));
        }
        None
    };
    let ca = contact(n[0].as_mut().unwrap());
    let cc = contact(n[2].as_mut().unwrap());
    let mut got = false;
    if let (Some(ca), Some(cc)) = (ca, cc) {
        n[0].as_mut().unwrap().tx.send(Command::SendText { conv: ca, text: "j0".into(), reply_to: None, preview: None });
        let end = Instant::now() + Duration::from_secs(120);
        while Instant::now() < end && !got {
            got = n[2].as_mut().unwrap().texts(cc).iter().any(|t| t == "j0");
            if !got {
                std::thread::sleep(Duration::from_secs(2));
            }
        }
    }
    let line = format!(
        "{} {:?} in a join{}: crash {}; contact at A {}, at C {}; A's message {}",
        ["A", "B", "C"][who],
        at,
        if reusable { " on a reusable link" } else { "" },
        if crashed { "hit" } else { "NOT REACHED" },
        if ca.is_some() { "yes" } else { "NO" },
        if cc.is_some() { "yes" } else { "NO" },
        if got { "reached C" } else { "LOST" }
    );
    for x in n.into_iter().flatten() {
        x.stop();
    }
    for d in &dirs {
        let _ = std::fs::remove_dir_all(d);
    }
    (line, crashed && got)
}

#[test]
fn crash_points_through_the_engine() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let (ca, cc) = setup();
    let mut cases: Vec<(usize, CrashAt)> = Vec::new();
    for k in 1..=4 {
        cases.push((0, CrashAt::MainCommit(k)));
        cases.push((1, CrashAt::MainCommit(k)));
        cases.push((2, CrashAt::MainCommit(k)));
    }
    // A's first commits happen at start-up, before any message; these land mid-send
    for k in [8, 12, 16, 24] {
        cases.push((0, CrashAt::MainCommit(k)));
    }
    for k in [1, 3] {
        cases.push((0, CrashAt::BeforeBuilt(k)));
        cases.push((1, CrashAt::BeforeRelayCommit(k)));
    }
    let mut all = true;
    for (k, (who, at)) in cases.into_iter().enumerate() {
        let (line, ok) = case(k, who, at, ca, cc);
        eprintln!("{} {line}", if ok { "PASS" } else { "FAIL" });
        all &= ok;
    }
    // M5a §7.7: the joiner C before A's manifest and before A's set; the inviter A before C's
    // manifest (the provisional contact's confirmation) and before C's prekey record. Orch's
    // ruling 7812318125: the inviter A before C's request and the joiner C before A's ack; A
    // after accepting C's request (its ack not yet in the outbox), A after making C final (its
    // identity not yet in the outbox), C after A's ack (its identity not yet in the outbox). Orch's
    // ruling 7985128225: on a reusable link, A right after its user accepts C's request
    let joins = [
        (2, CrashAt::BeforeIdentityOp(1), false),
        (2, CrashAt::BeforeIdentityOp(3), false),
        (0, CrashAt::BeforeIdentityOp(1), false),
        (0, CrashAt::BeforeIdentityOp(2), false),
        (0, CrashAt::BeforeJoinOp(1), false),
        (2, CrashAt::BeforeJoinOp(1), false),
        (0, CrashAt::AfterIdentityOp(1), false),
        (0, CrashAt::AfterIdentityOp(2), false),
        (2, CrashAt::AfterIdentityOp(1), false),
        (0, CrashAt::AfterIdentityOp(1), true),
    ];
    for (i, (who, at, reusable)) in joins.into_iter().enumerate() {
        let (line, ok) = join_case(i, who, at, reusable);
        eprintln!("{} {line}", if ok { "PASS" } else { "FAIL" });
        all &= ok;
    }
    let _ = std::fs::remove_dir_all(base());
    assert!(all, "a crash case failed (see the lines above)");
}

fn open(dir: &Path) -> hp_store::Store {
    hp_store::Store::open(dir, &mut PassphraseVault, &mut FixedAuth::new(PASS)).expect("the store opens")
}

/// The mailbox keys of A's rows, in slot order.
fn own_keys(a: &hp_store::Store) -> Vec<[u8; 32]> {
    hp_identity::account::mailbox_asks_now(a).unwrap().iter().map(|(_, k)| *k.key.expose_secret()).collect()
}

/// The mailbox keys that A's own set names: those of the mailboxes whose yes has reached A.
fn named_keys(a: &hp_store::Store) -> Vec<[u8; 32]> {
    let id: Vec<u8> = a.conn().query_row("SELECT account_id FROM account", [], |r| r.get(0)).unwrap();
    let set = hp_identity::account::current_aks(a, &id.try_into().unwrap()).unwrap().expect("A's own set");
    set.mbox_keys.iter().map(|k| *k.expose_secret()).collect()
}

/// The keys under which C serves (its only contact is A).
fn duty_keys(c: &hp_store::Store) -> Vec<[u8; 32]> {
    hp_identity::mailbox_store::duties(c).unwrap().iter().filter(|d| d.serving).map(|d| *d.key.expose_secret()).collect()
}

/// M5a step 6d (`CrashAt::BeforeSetCommit`): A's keys rotate, and A dies after the rotation's own
/// transaction and before the commit that sends its set and asks. The restart sends both: C holds
/// A's new set, and serves A under the mailbox key that the set names.
#[test]
fn a_crash_between_a_rotation_and_its_sends_leaves_the_mailbox_with_the_new_key() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let _ = setup();
    let dirs: Vec<PathBuf> = (0..3).map(|i| base().join(format!("snap{i}"))).collect();
    let run = |crash: Option<CrashAt>| -> Vec<Node> { (0..3).map(|i| node(&dirs[i], i, if i == 0 { crash } else { None })).collect() };
    // C becomes A's mailbox: the choice is due at once instead of a day after A's first start
    let mut before = Vec::new();
    for _ in 0..4 {
        open(&dirs[0]).conn().execute("DELETE FROM settings WHERE key = 'mailbox_choice_ms'", []).unwrap();
        let n = run(None);
        std::thread::sleep(Duration::from_secs(20));
        n.into_iter().for_each(Node::stop);
        before = own_keys(&open(&dirs[0]));
        // C's yes has to be here, too: a rotation while it is under way makes a set without C's key, and
        // the next set may come only `KEY_ROTATION_BATCH` (an hour) later
        if !before.is_empty() && duty_keys(&open(&dirs[2])) == before && named_keys(&open(&dirs[0])) == before {
            break;
        }
    }
    assert_eq!(before.len(), 1, "control: C is A's mailbox");
    assert_eq!(duty_keys(&open(&dirs[2])), before, "control: C serves A");
    assert_eq!(named_keys(&open(&dirs[0])), before, "control: and A knows it");
    open(&dirs[0]).conn().execute("UPDATE rotation_state SET last_rotation_ms = NULL, pending_since_ms = 1 WHERE id = 1", []).unwrap();

    let mut n = run(Some(CrashAt::BeforeSetCommit(1)));
    n[0].must(60, "the crash point", |e| matches!(e, Event::Error { detail, .. } if detail.starts_with("crash point")).then_some(()));
    drop(n.remove(0));
    std::thread::sleep(Duration::from_secs(1));
    {
        let a = open(&dirs[0]);
        assert_ne!(own_keys(&a), before, "the rotation is durable");
        assert_ne!(hp_identity::account::set_owed(&a).unwrap(), hp_identity::account::SetOwed::default(), "and its asks are owed");
    }
    n.insert(0, node(&dirs[0], 0, None));
    std::thread::sleep(Duration::from_secs(30));
    n.into_iter().for_each(Node::stop);

    let (a, c) = (open(&dirs[0]), open(&dirs[2]));
    let id: Vec<u8> = c.conn().query_row("SELECT account_id FROM contact", [], |r| r.get(0)).unwrap();
    let id: [u8; 32] = id.try_into().unwrap();
    let own = hp_identity::account::current_aks(&a, &id).unwrap().expect("A's own set");
    let at_c = hp_identity::account::current_aks(&c, &id).unwrap().expect("A's set at C");
    assert_eq!(at_c.aks_version, own.aks_version, "C has the new set");
    let named: Vec<[u8; 32]> = own.mbox_keys.iter().map(|k| *k.expose_secret()).collect();
    assert_eq!(own_keys(&a), named, "the set names the new key");
    assert_eq!(duty_keys(&c), named, "and C serves A under it");
    assert_eq!(hp_identity::account::set_owed(&a).unwrap().mailbox_asks, None, "the asks are sent");
    let _ = std::fs::remove_dir_all(base());
}

/// One stop while A asks C to be its mailbox, or releases it (`releases`; the snapshot has C as
/// A's mailbox then): node `who` stops at `at`, and starts again. Returns a line for the report,
/// and whether A and C agree in the end.
fn mailbox_case(k: usize, who: usize, at: CrashAt, releases: bool) -> (String, bool) {
    let dirs: Vec<PathBuf> = (0..3).map(|i| base().join(format!("mbox{k}-{i}"))).collect();
    for (i, d) in dirs.iter().enumerate() {
        copy_dir(&base().join(format!("snap{i}")), d);
    }
    let run = |crash: Option<CrashAt>| -> Vec<Node> { (0..3).map(|i| node(&dirs[i], i, if i == who { crash } else { None })).collect() };
    {
        // the choice is due at once instead of a day after A's first start; C is left out of it
        let a = open(&dirs[0]);
        a.conn().execute("DELETE FROM settings WHERE key = 'mailbox_choice_ms'", []).unwrap();
        if releases {
            a.conn().execute("INSERT INTO mailbox_exclude (account_id) SELECT account_id FROM contact", []).unwrap();
        }
    }
    let mut n = run(Some(at));
    let crashed = n[who].wait(90, "the crash point", |e| matches!(e, Event::Error { detail, .. } if detail.starts_with("crash point")).then_some(())).is_some();
    if crashed {
        drop(n.remove(who));
        std::thread::sleep(Duration::from_secs(1));
        n.insert(who, node(&dirs[who], who, None));
        std::thread::sleep(Duration::from_secs(20));
    }
    n.into_iter().for_each(Node::stop);
    let (a, c) = (open(&dirs[0]), open(&dirs[2]));
    let active = hp_identity::account::current_mailboxes(&a).unwrap().iter().filter(|m| m.active).count();
    let (own, duty) = (own_keys(&a), duty_keys(&c));
    let ok = if releases { own.is_empty() && duty.is_empty() } else { active == 1 && own == duty };
    let line = format!(
        "{} {at:?} at {}: crash {}; A has {} mailbox(es), {active} accepted; C {}",
        ["A", "B", "C"][who],
        if releases { "a release" } else { "an ask" },
        if crashed { "hit" } else { "NOT REACHED" },
        own.len(),
        if duty.is_empty() { "serves nobody" } else if duty == own { "serves A" } else { "serves A UNDER ANOTHER KEY" },
    );
    drop((a, c));
    for d in &dirs {
        let _ = std::fs::remove_dir_all(d);
    }
    (line, crashed && ok)
}

/// M5a §7.7 (orch, issue #1, 8005355588, point 3): a mailbox ask, its answer and a release, each
/// with a stop before it is applied and one right after it, before the commit that carries what it
/// makes the node send. Before, the ask and the answer were lost for days and the release for good.
#[test]
fn a_crash_around_a_mailbox_object_loses_none() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let _ = setup();
    let mut all = true;
    let mut case = |k: usize, who: usize, at: CrashAt, releases: bool| {
        let (line, ok) = mailbox_case(k, who, at, releases);
        eprintln!("{} {line}", if ok { "PASS" } else { "FAIL" });
        all &= ok;
    };
    // C takes A's ask; A takes C's answer
    case(0, 2, CrashAt::BeforeMailboxOp(1), false);
    case(1, 2, CrashAt::AfterMailboxOp(1), false);
    case(2, 0, CrashAt::BeforeMailboxOp(1), false);
    case(3, 0, CrashAt::AfterMailboxOp(1), false);
    // C is A's mailbox, in the snapshot, and takes its release
    let dirs: Vec<PathBuf> = (0..3).map(|i| base().join(format!("snap{i}"))).collect();
    for _ in 0..4 {
        open(&dirs[0]).conn().execute("DELETE FROM settings WHERE key = 'mailbox_choice_ms'", []).unwrap();
        let n: Vec<Node> = (0..3).map(|i| node(&dirs[i], i, None)).collect();
        std::thread::sleep(Duration::from_secs(20));
        n.into_iter().for_each(Node::stop);
        if duty_keys(&open(&dirs[2])).len() == 1 {
            break;
        }
    }
    assert_eq!(duty_keys(&open(&dirs[2])), own_keys(&open(&dirs[0])), "control: C serves A");
    case(4, 2, CrashAt::BeforeMailboxOp(1), true);
    case(5, 2, CrashAt::AfterMailboxOp(1), true);
    let _ = std::fs::remove_dir_all(base());
    assert!(all, "a crash case failed (see the lines above)");
}
