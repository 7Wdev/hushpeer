//! Brief item 9 / M1b §11: kill and restart at every persist point of a 200-message exchange.
//! Each device keeps its session layer in an `hp-store` database (sealed `engine_state` and the
//! `outbox`). A step's state and its outgoing envelopes are committed in one transaction, the
//! envelopes are released only after the commit, and a received envelope is acknowledged (taken
//! off the channel) only after the receiver's commit. The run is repeated with one crash at every
//! persist point, both before the commit and after it (before release). Every run must deliver all
//! 200 messages, and no two released envelopes may share a message key.

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;

use hp_crypto::test_rng::TestRng;
use hp_crypto::{SecretBytes, XWingSecretKey};
use hp_platform::{InMemoryVault, NoAuth};
use hp_session::testkit::Drbg;
use hp_session::{Device, Event, Known};
use hp_store::sql::params;
use hp_store::Store;
use hp_wire::session::{ctype, ContentObject};

const MESSAGES: usize = 200;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Crash {
    BeforeCommit,
    AfterCommit,
}

struct Node {
    name: &'static str,
    dir: PathBuf,
    vault: InMemoryVault,
    store: Option<Store>,
    dev: Device,
    rng: Drbg,
    restarts: u32,
}

fn keys(i: u8) -> (XWingSecretKey, XWingSecretKey) {
    (XWingSecretKey::from_seed(SecretBytes::from_array([i; 32])), XWingSecretKey::from_seed(SecretBytes::from_array([i ^ 0xFF; 32])))
}

impl Node {
    fn new(name: &'static str, i: u8, tag: &str) -> Node {
        let mut r = TestRng::seeded(u64::from(i));
        let mut vault = InMemoryVault::new(&mut r);
        let dir = std::env::temp_dir().join(format!("hp-session-crash-{name}-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::create(&dir, &mut vault, &mut NoAuth, &mut r).unwrap().finalize().unwrap();
        let (dik, spk) = keys(i);
        let dev = Device::new([i; 32], [i; 16], dik, 1, spk);
        Node { name, dir, vault, store: Some(store), dev, rng: Drbg::new(1, name), restarts: 0 }
    }

    fn store(&mut self) -> &mut Store {
        self.store.as_mut().unwrap()
    }

    /// One transaction: the engine state and the outgoing envelopes.
    fn commit(&mut self, out: &[[u8; 408]], now: u64) {
        let blob = self.dev.save();
        let mut r = TestRng::seeded(now);
        let s = self.store.as_mut().unwrap();
        let sealed = s.sealer().seal(&mut r, "engine_state", "blob_sealed", &[1], &blob).unwrap();
        s.transaction(|tx, _| {
            tx.execute("INSERT OR REPLACE INTO engine_state (id, blob_sealed, saved_ms) VALUES (1, ?1, ?2)", params![sealed, now as i64])?;
            for e in out {
                tx.execute("INSERT INTO outbox (envelope, created_ms) VALUES (?1, ?2)", params![&e[..], now as i64])?;
            }
            Ok(())
        })
        .unwrap();
    }

    /// Takes everything committed to the outbox (released to the channel).
    fn release(&mut self) -> Vec<[u8; 408]> {
        let s = self.store();
        let rows: Vec<(i64, Vec<u8>)> = {
            let mut st = s.conn().prepare("SELECT out_id, envelope FROM outbox ORDER BY out_id").unwrap();
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect()
        };
        s.transaction(|tx, _| Ok(tx.execute("DELETE FROM outbox", [])?)).unwrap();
        rows.into_iter().map(|(_, e)| e.try_into().unwrap()).collect()
    }

    /// Kills the process and restarts it from the store.
    fn restart(&mut self, peers: &[Known]) {
        drop(self.store.take());
        let s = Store::open(&self.dir, &mut self.vault, &mut NoAuth).unwrap();
        let sealed: Option<Vec<u8>> = s.conn().query_row("SELECT blob_sealed FROM engine_state WHERE id = 1", [], |r| r.get(0)).ok();
        let (dik, spk) = keys(self.dev.account[0]);
        self.dev = match sealed {
            Some(b) => {
                let blob = s.sealer().open("engine_state", "blob_sealed", &[1], &b).unwrap();
                Device::load(blob.expose_secret(), dik, 1, spk).unwrap()
            }
            None => Device::new(self.dev.account, self.dev.device_id, dik, 1, spk),
        };
        self.dev.known = peers.to_vec();
        self.store = Some(s);
        self.restarts += 1;
        // the generator is not stored; a restarted device draws from a new stream
        self.rng = Drbg::new(1000 + u64::from(self.restarts), self.name);
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        drop(self.store.take());
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn known(d: &Device) -> Known {
    let (spk_id, spk_pub) = d.spk_public();
    Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
}

/// Runs the exchange with one crash at persist point `at`. Returns the persist points used.
fn run(at: Option<(usize, Crash)>) -> usize {
    let tag = format!("{at:?}").replace(['(', ')', ',', ' '], "");
    let mut n = [Node::new("A", 1, &tag), Node::new("B", 2, &tag)];
    let ka = known(&n[0].dev);
    let kb = known(&n[1].dev);
    n[0].dev.known = vec![kb.clone()];
    n[1].dev.known = vec![ka.clone()];
    let peers = [vec![kb.clone()], vec![ka.clone()]];
    // the users' send queues (a message stays queued until its step committed)
    let mut queue: VecDeque<(usize, String)> = (0..MESSAGES).map(|i| (if (i / 3) % 2 == 0 { 0 } else { 1 }, format!("message {i}"))).collect();
    let mut channel: [VecDeque<[u8; 408]>; 2] = [VecDeque::new(), VecDeque::new()];
    // message keys of each node's own released encryptions
    let mut released_mks: [HashSet<Vec<u8>>; 2] = [HashSet::new(), HashSet::new()];
    let mut point = 0usize;
    let mut t = 1_764_000_000_000u64;
    let mut setup_done = false;
    // step: returns the events; `persist` decides crash handling
    let mut steps = 0;
    loop {
        steps += 1;
        assert!(steps < 100_000, "no progress");
        t += 1;
        // 1. setup, then deliveries, then sends
        let (who, evs, input): (usize, Vec<Event>, Option<usize>) = if !setup_done {
            let ev = n[0].dev.setup(&kb, None, t, &mut n[0].rng).unwrap();
            (0, ev, None)
        } else if let Some(j) = (0..2).find(|&j| !channel[j].is_empty()) {
            let env = *channel[j].front().unwrap();
            let r = &mut n[j];
            let ev = r.dev.deliver(t, &env, t, &mut r.rng);
            (j, ev, Some(j))
        } else if let Some((from, text)) = queue.front().cloned() {
            let to_acc = if from == 0 { [2u8; 32] } else { [1u8; 32] };
            let r = &mut n[from];
            let parents = r.dev.graphs.get(&to_acc).map(|g| g.parents_for_new()).unwrap_or_default();
            let c = ContentObject { ctype: ctype::TEXT, sent_ms: t, parents, payload: text.into_bytes() };
            match r.dev.send_content(&to_acc, &c, t, &mut r.rng) {
                Ok(ev) => (from, ev, None),
                Err(e) => panic!("send: {e}"),
            }
        } else {
            break;
        };
        // mks of this step's envelopes, in emission order
        let mut mks = Vec::new();
        let mut out = Vec::new();
        for e in &evs {
            match e {
                Event::Key(k, v) if k == "mk" => mks.push(v.clone()),
                Event::Emit { envelope, .. } => out.push(*envelope),
                _ => {}
            }
        }
        let crash = at.filter(|(p, _)| *p == point).map(|(_, c)| c);
        point += 1;
        if crash == Some(Crash::BeforeCommit) {
            // nothing committed: the step is lost and will be redone
            n[who].restart(&peers[who]);
            continue;
        }
        n[who].commit(&out, t);
        if crash == Some(Crash::AfterCommit) {
            n[who].restart(&peers[who]);
        }
        // the step's inputs are consumed only now
        match input {
            Some(j) => {
                channel[j].pop_front();
            }
            None if setup_done => {
                queue.pop_front();
            }
            None => setup_done = true,
        }
        // release what is committed (after a restart: re-sent from the outbox)
        for e in n[who].release() {
            channel[1 - who].push_back(e);
        }
        // a key equal to one the peer released is a decryption; any other is this node's own
        // encryption and must never have been released before
        for m in mks {
            if released_mks[1 - who].contains(&m) {
                continue;
            }
            assert!(released_mks[who].insert(m), "a message key was released twice (crash at {at:?})");
        }
    }
    let ga = n[0].dev.graphs.get(&[2u8; 32]).map(|g| g.order()).unwrap_or_default();
    let gb = n[1].dev.graphs.get(&[1u8; 32]).map(|g| g.order()).unwrap_or_default();
    assert_eq!(ga.len(), MESSAGES, "A lost messages (crash at {at:?})");
    assert_eq!(ga, gb, "graphs differ (crash at {at:?})");
    if at.is_none() {
        // brief item 9: no message text and no message key in any database file
        let mk = released_mks[0].iter().next().cloned().unwrap();
        for node in &mut n {
            node.store().conn().execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
            for f in std::fs::read_dir(&node.dir).unwrap() {
                let f = f.unwrap().path();
                let bytes = std::fs::read(&f).unwrap();
                for marker in [&b"message 199"[..], &b"message 0"[..], &mk[..]] {
                    assert!(!bytes.windows(marker.len()).any(|w| w == marker), "plaintext marker found in {}", f.display());
                }
            }
        }
        println!("plaintext scan: no message text or message key in the database files");
    }
    point
}

#[test]
fn kill_and_restart_at_every_persist_point() {
    let points = run(None);
    println!("persist points in a clean run: {points}");
    let stride: usize = std::env::var("HP_CRASH_STRIDE").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    let mut runs = 0;
    for p in (0..points).step_by(stride) {
        for c in [Crash::BeforeCommit, Crash::AfterCommit] {
            run(Some((p, c)));
            runs += 1;
        }
    }
    println!("crash runs: {runs} (every {stride}. persist point, before and after commit)");
}
