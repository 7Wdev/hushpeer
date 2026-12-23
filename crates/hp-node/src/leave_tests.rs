//! M5a §3.4: a device leaves its account, through two engines: E, which leaves, and N, which stays
//! and takes over. Contact B is a session layer alone. The envelopes go from outbox to outbox by
//! hand, so each step and each stop can be placed.

use super::own_fixture::{b_known, linked, B, BD, T0};
use super::{account, conv_of, manifest_waits, outbound, Config, Engine, EngineInput, Platform, ROut};
use crate::api::{Command, ConvId, DeviceId, ErrorKind, Event, Secret};
use crate::power::{Clock, SimulatedPower};
use hp_crypto::test_rng::TestRng;
use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_identity::Account;
use hp_platform::{InMemoryVault, KeyVault, NoAuth};
use hp_session::{Device, Event as SEv, Known};
use hp_store::sql::params;
use hp_store::{Store, StoreError};
use hp_wire::consts::ENVELOPE_LEN;
use hp_wire::session::{ctype, ContentObject};
use hp_wire::{DeviceEntry, Manifest};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

const DAY: u64 = 86_400_000;

#[derive(Clone)]
struct At(Arc<AtomicU64>);
impl Clock for At {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// An engine without links, its own inputs (the off-thread work's results) and its events.
struct Eng {
    eng: Engine,
    at: At,
    inputs: mpsc::UnboundedReceiver<EngineInput>,
    events: mpsc::UnboundedReceiver<Event>,
    /// The outbox rows already read by `sent`.
    seen: i64,
    bundle: u8,
    _rt: tokio::runtime::Runtime,
}

fn engine(dir: &Path, vault: Box<dyn KeyVault + Send>, now: u64, seed: u64) -> Eng {
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let (me, inputs) = mpsc::unbounded_channel();
    let (ev, events) = mpsc::unbounded_channel();
    let at = At(Arc::new(AtomicU64::new(now)));
    let mut cfg = Config::new(dir.to_path_buf());
    cfg.discovery = false;
    let plat = Platform {
        vault,
        auth: Box::new(NoAuth),
        power: Arc::new(SimulatedPower::full()),
        lan_interfaces: Box::new(hp_platform::DefaultLanInterfaces),
        clock: Arc::new(at.clone()),
        rng: Box::new(TestRng::seeded(seed)),
        net: Arc::new(crate::preview::OsNet),
        internet: Arc::new(hp_net::node::ProductionNet),
    };
    let eng = Engine::new(cfg, plat, rt.handle().clone(), me, ev);
    Eng { eng, at, inputs, events, seen: 0, bundle: 0, _rt: rt }
}

/// One envelope of the outbox: its account and device, and its fixed tag if it has one.
struct Row {
    env: [u8; ENVELOPE_LEN],
    to: Option<[u8; 32]>,
    dev: Option<[u8; 16]>,
    tag0: Option<[u8; 8]>,
}

impl Eng {
    fn store(&mut self) -> &mut Store {
        &mut self.eng.live.as_mut().unwrap().store
    }

    /// One tick at `now` and its commit.
    fn step(&mut self, now: u64) {
        self.at.0.store(now, Ordering::SeqCst);
        self.eng.input(EngineInput::Tick);
        if !self.eng.crashed {
            self.eng.commit_and_release();
        }
    }

    fn command(&mut self, id: u64, c: Command) {
        self.eng.input(EngineInput::Command(id, c));
        self.eng.commit_and_release();
    }

    fn events(&mut self) -> Vec<Event> {
        std::iter::from_fn(|| self.events.try_recv().ok()).collect()
    }

    /// The outbox rows written since the last call.
    fn sent(&mut self) -> Vec<Row> {
        let since = self.seen;
        type R = (i64, Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>, Option<Vec<u8>>);
        let rows: Vec<R> = {
            let mut st = self.store().conn().prepare("SELECT out_id, envelope, to_account, to_device, tag0 FROM outbox WHERE out_id > ?1 ORDER BY out_id").unwrap();
            st.query_map([since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).unwrap().flatten().collect()
        };
        self.seen = rows.last().map_or(since, |r| r.0);
        rows.into_iter()
            .map(|(_, e, a, d, t)| Row { env: e.try_into().unwrap(), to: a.map(|a| a.try_into().unwrap()), dev: d.map(|d| d.try_into().unwrap()), tag0: t.map(|t| t.try_into().unwrap()) })
            .collect()
    }

    /// `envs` as the router hands them over, in one iteration. Whether any routing ack is due.
    fn take(&mut self, envs: &[[u8; ENVELOPE_LEN]]) -> bool {
        let now = self.at.now_ms();
        for e in envs {
            self.bundle += 1;
            let mut id = [0x77; 16];
            id[0] = self.bundle;
            let live = self.eng.live.as_mut().unwrap();
            live.handle_router(vec![ROut::ToSession { envelope: Box::new(*e), bundle_id: id, hops_left: 1 }], now, &mut *self.eng.plat.rng);
        }
        let acks = !self.eng.live.as_ref().unwrap().acks_after.is_empty();
        self.eng.commit_and_release();
        acks
    }

    /// The outbox rows to `account` acknowledged: they go (SQLite then gives their ids again).
    fn acked(&mut self, account: &[u8; 32]) {
        let c = self.store().conn();
        c.execute("DELETE FROM outbox WHERE to_account = ?1", [&account[..]]).unwrap();
        self.seen = c.query_row("SELECT coalesce(max(out_id), 0) FROM outbox", [], |r| r.get(0)).unwrap();
    }

    fn kill(self) -> Box<dyn KeyVault + Send> {
        let Engine { plat, .. } = self.eng;
        plat.vault
    }
}

/// B's manifest as a contact holds it: only its device list is read here, the rest is filler.
fn give_b_manifest(s: &Store) {
    let k = b_known();
    let m = Manifest {
        account_id: B,
        aik_pub: Box::new([1; hp_wire::consts::AIK_PUBLIC_KEY_LEN]),
        version: 1,
        devices: vec![DeviceEntry { device_id: BD, dsk_pub: Box::new([1; hp_wire::consts::HYBRID_PUBLIC_KEY_LEN]), dik_pub: Box::new(*k.dik_pub.as_bytes()), added_at: 1 }],
        revoked: vec![],
        sig_aik: Box::new([0; hp_wire::consts::AIK_SIGNATURE_LEN]),
    };
    let b = m.encode().unwrap();
    s.conn().execute("INSERT OR REPLACE INTO manifest (account_id, version, bytes, hash, received_ms) VALUES (?1, 1, ?2, zeroblob(32), 0)", params![&B[..], b]).unwrap();
    s.conn().execute("INSERT OR IGNORE INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, 'B', 'b', 0)", [&B[..]]).unwrap();
}

struct World {
    dirs: [PathBuf; 2],
    e: Eng,
    n: Eng,
    b: Device,
    own: [u8; 32],
    e_id: [u8; 16],
    n_id: [u8; 16],
    rng: TestRng,
    tag: u64,
}

const NOW: u64 = T0 + 60_000;

fn world(name: &str, seed: u64) -> World {
    let mut o = linked(name, seed);
    let own = o.e.account_id;
    let (e_id, n_id) = (o.e.device.device_id, o.n.device.device_id);
    let mut b = Device::new(B, BD, XWingSecretKey::from_seed(SecretBytes::from_array([4; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([5; 32])));
    b.known = [(&o.dev_e, e_id), (&o.dev_n, n_id)]
        .map(|(d, id)| {
            let (spk_id, spk_pub) = d.spk_public();
            Known { account: own, device_id: id, dik_pub: d.dik_public(), spk_id, spk_pub }
        })
        .to_vec();
    o.dev_e.forget_device(&B, &BD);
    let mut tag = 0;
    for d in [&mut o.dev_e, &mut o.dev_n] {
        d.known.push(b_known());
        for ev in d.setup(&b_known(), None, T0, &mut o.rng).unwrap() {
            if let SEv::Emit { envelope, .. } = ev {
                tag += 1;
                b.deliver(tag, &envelope, T0, &mut o.rng);
            }
        }
    }
    for (s, d) in [(&mut o.store_e, &mut o.dev_e), (&mut o.store_n, &mut o.dev_n)] {
        give_b_manifest(s);
        hp_session::store::commit_rows(s, d, &[], T0, &mut o.rng, |_| Ok(())).unwrap();
    }
    let super::own_fixture::Own { dirs, vault_e, store_e, store_n, rng, .. } = o;
    drop(store_e);
    let mut e = engine(&dirs[0], Box::new(vault_e), NOW, 3);
    e.eng.open_existing().unwrap();
    // N's vault stayed in the fixture: its engine takes the open store
    let mut n = engine(&dirs[1], Box::new(InMemoryVault::new(&mut TestRng::seeded(1))), NOW, 4);
    n.eng.load(store_n).unwrap();
    World { dirs, e, n, b, own, e_id, n_id, rng, tag }
}

impl World {
    /// What of `rows` reaches B, by content type; B's session layer takes it as `hp-node` does.
    fn at_b(&mut self, rows: &[Row]) -> Vec<(u8, Vec<u8>)> {
        let mut got = Vec::new();
        for r in rows.iter().filter(|r| r.to == Some(B)) {
            self.tag += 1;
            for ev in self.b.deliver(self.tag, &r.env, NOW, &mut self.rng) {
                if let SEv::Msg { content, .. } = ev {
                    let o = ContentObject::decode(&content).unwrap();
                    got.push((o.ctype, o.payload.clone()));
                }
            }
        }
        got
    }

    /// The envelopes of `rows` for own device `d`.
    fn for_own(&self, rows: &[Row], d: &[u8; 16]) -> Vec<[u8; ENVELOPE_LEN]> {
        rows.iter().filter(|r| r.to == Some(self.own) && r.dev.is_none_or(|x| &x == d)).map(|r| r.env).collect()
    }

    /// `RevokeDevice` of E at E, and the step that takes its signature.
    fn leave(&mut self) {
        self.e.command(1, Command::RevokeDevice { device: DeviceId(self.e_id), auth: Secret::new("passphrase".into()) });
        let end = Instant::now() + Duration::from_secs(900);
        while Instant::now() < end {
            match self.e.inputs.try_recv() {
                Ok(EngineInput::Tick) => {}
                Ok(i) => {
                    let signed = matches!(i, EngineInput::RevocationSigned(..));
                    self.e.eng.input(i);
                    if signed {
                        if !self.e.eng.crashed {
                            self.e.eng.commit_and_release();
                        }
                        return;
                    }
                    self.e.eng.commit_and_release();
                }
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        panic!("no signature");
    }

    /// The receipt N wrote, checked: no destination, the tag E listens on.
    fn receipt(&mut self, rows: &[Row]) -> [u8; ENVELOPE_LEN] {
        let bare: Vec<&Row> = rows.iter().filter(|r| r.to.is_none()).collect();
        assert_eq!(bare.len(), 1, "one receipt");
        let e = self.e.store();
        let set = account::own_aks(e, &Account::load(e).unwrap()).unwrap();
        let k = SecretBytes::from_array(*set.tag_key.expose_secret());
        assert_eq!(bare[0].tag0, Some(outbound::device_tag(&k, &self.e_id, NOW)));
        bare[0].env
    }

    fn end(self) {
        let dirs = self.dirs.clone();
        drop(self);
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}

fn has(got: &[(u8, Vec<u8>)], ct: u8) -> usize {
    got.iter().filter(|(c, _)| *c == ct).count()
}

fn opens(dir: &Path, vault: &mut dyn KeyVault) -> Result<Store, StoreError> {
    Store::open(dir, vault, &mut NoAuth)
}

fn rows_in(s: &Store, table: &str) -> i64 {
    s.conn().query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap()
}

/// The whole leave: refused commands, the wait for a message and an own bundle, the manifest to
/// everyone, N's takeover (manifest, then set), no ack by E any more, the receipt, and the end.
#[test]
fn a_leave_goes_out_is_taken_over_and_only_then_erases() {
    let mut w = world("lv-all", 120);
    let (own, e_id, n_id) = (w.own, w.e_id, w.n_id);
    let conv = ConvId(conv_of(&B));
    // something only E has: a message B has not acknowledged, and its copy for N
    w.e.command(9, Command::SendText { conv, text: "last words".into(), reply_to: None, preview: None });
    let words = w.e.sent();
    assert!(words.iter().any(|r| r.dev == Some(BD)) && words.iter().any(|r| r.dev == Some(n_id)));
    let _ = w.e.events();

    w.leave();
    assert!(w.e.eng.live.as_ref().unwrap().leave.is_some());
    let e = w.e.store();
    let (m, bytes) = account::load_manifest(e, &own).unwrap().unwrap();
    assert!(m.revoked.contains(&e_id) && m.devices.iter().map(|d| d.device_id).collect::<Vec<_>>() == [n_id]);
    let (sessions, sets) = (rows_in(e, "session"), rows_in(e, "address_key_set"));
    assert!(sessions >= 2 && sets == 1);
    // now it only shows what it has
    w.e.command(2, Command::SendText { conv, text: "no".into(), reply_to: None, preview: None });
    w.e.command(3, Command::RevokeDevice { device: DeviceId(n_id), auth: Secret::new("passphrase".into()) });
    w.e.command(4, Command::CreateInvite { reusable: false });
    w.e.command(5, Command::LoadMessages { conv, limit: 10 });
    let ev = w.e.events();
    let kinds: Vec<(Option<u64>, ErrorKind)> = ev.iter().filter_map(|e| if let Event::Error { command, kind, .. } = e { Some((*command, *kind)) } else { None }).collect();
    assert_eq!(kinds, vec![(Some(2), ErrorKind::NotAllowed), (Some(3), ErrorKind::Busy), (Some(4), ErrorKind::NotAllowed)]);
    assert!(ev.iter().any(|e| matches!(e, Event::Messages { items, .. } if items.len() == 1)));
    assert!(!ev.iter().any(|e| matches!(e, Event::DeviceRevoked { .. } | Event::Left)));

    // the manifest waits: for N's copy, then for the message
    for t in 1..4 {
        w.e.step(NOW + t * 1000);
    }
    assert!(w.e.sent().is_empty() && w.e.events().iter().all(|e| !matches!(e, Event::DeviceRevoked { .. })));
    let to_n = w.for_own(&words, &n_id);
    w.n.take(&to_n);
    w.e.acked(&own);
    w.e.step(NOW + 5000);
    assert!(w.e.sent().is_empty(), "B has not acknowledged the message");
    assert_eq!(has(&w.at_b(&words), ctype::TEXT), 1);
    w.e.store().conn().execute("UPDATE message SET acked = 1", []).unwrap();
    w.e.step(NOW + 6000);
    let rows = w.e.sent();
    let got = w.at_b(&rows);
    assert_eq!(got.iter().filter(|(c, p)| *c == ctype::MANIFEST && *p == bytes).count(), 1, "B gets the manifest");
    assert_eq!(has(&got, ctype::ADDRESS_KEY_SET), 0, "E makes no key set");
    let to_n = w.for_own(&rows, &n_id);
    assert!(to_n.len() > 1);
    let ev = w.e.events();
    assert_eq!(ev.iter().filter(|e| matches!(e, Event::DeviceRevoked { device, .. } if device.0 == e_id)).count(), 1, "the command's answer");
    assert!(!ev.iter().any(|e| matches!(e, Event::Left)));

    // from here E acknowledges nothing: B's message is still B's to send again
    let c = ContentObject { ctype: ctype::TEXT, sent_ms: NOW, parents: vec![], payload: b"late".to_vec() };
    let late: Vec<[u8; ENVELOPE_LEN]> = w.b.send_content(&own, &c, NOW, &mut w.rng).unwrap().iter().filter_map(|e| if let SEv::Emit { envelope, to: Some(t) } = e { (t.device == e_id).then_some(*envelope) } else { None }).collect();
    assert_eq!(late.len(), 1);
    assert!(!w.e.take(&late), "no routing ack");
    // days without a receipt: nothing is erased, and the manifest goes to N again once a day
    let _ = w.e.sent();
    w.e.step(NOW + 7000);
    let rows = w.e.sent();
    assert!(w.for_own(&rows, &n_id).is_empty());
    w.e.step(NOW + 2 * DAY);
    let again = w.e.sent();
    assert!(!w.for_own(&again, &n_id).is_empty() && has(&w.at_b(&again), ctype::MANIFEST) == 0, "to N only");
    let vault = &mut *w.e.eng.plat.vault;
    drop(opens(&w.dirs[0], vault).expect("the keys are there while nobody confirmed"));
    assert_eq!(rows_in(w.e.store(), "address_key_set"), sets);

    // N takes it over: the manifest and the receipt first, its own new set in the step after
    let old = account::own_aks(&w.n.eng.live.as_ref().unwrap().store, &w.n.eng.live.as_ref().unwrap().account).unwrap();
    w.n.take(&to_n);
    let n = w.n.eng.live.as_ref().unwrap();
    assert_eq!(account::load_manifest(&n.store, &own).unwrap().unwrap().1, bytes, "N holds the manifest");
    assert!(n.dev.active_session(&own, &e_id).is_none(), "E's session is gone at N");
    w.n.eng.commit_and_release();
    let rows = w.n.sent();
    let env = w.receipt(&rows);
    assert!(rows.iter().all(|r| r.dev != Some(e_id)), "nothing else goes to E");
    let got = w.at_b(&rows);
    assert_eq!((has(&got, ctype::MANIFEST), has(&got, ctype::ADDRESS_KEY_SET)), (1, 0), "N sends the manifest to B, not yet a set");
    w.n.step(NOW + 1000);
    let rows = w.n.sent();
    let got = w.at_b(&rows);
    let sets_b: Vec<_> = got.iter().filter(|(c, _)| *c == ctype::ADDRESS_KEY_SET).collect();
    assert_eq!((sets_b.len(), has(&got, ctype::MANIFEST)), (1, 0));
    let set = hp_wire::AddressKeySet::decode(&sets_b[0].1).unwrap();
    assert_eq!(set.manifest_version, m.version);
    assert_ne!(set.tag_key.expose_secret(), old.tag_key.expose_secret(), "E knows none of the new keys");

    // the receipt: E erases, tells the app and is gone
    assert!(!w.e.events().iter().any(|e| matches!(e, Event::Left)));
    w.e.take(&[env]);
    w.e.step(NOW + 2 * DAY + 1000);
    assert_eq!(w.e.events().iter().filter(|e| matches!(e, Event::Left)).count(), 1);
    assert!(w.e.eng.live.is_none() && w.e.eng.links.is_none());
    w.e.step(NOW + 2 * DAY + 2000);
    w.e.command(6, Command::ListConversations);
    assert!(w.e.events().iter().any(|e| matches!(e, Event::Error { kind: ErrorKind::NoAccount, .. })));
    assert!(matches!(opens(&w.dirs[0], &mut *w.e.eng.plat.vault), Err(StoreError::Left)));
    assert!(w.dirs[0].join(hp_store::MAIN_DB).is_file(), "the files are the user's to delete");

    // the next start says so at once, with no error
    let World { dirs, e, n, .. } = w;
    let vault = e.kill();
    let Eng { eng, mut events, _rt, .. } = engine(&dirs[0], vault, NOW + 3 * DAY, 9);
    let (tx, rx) = mpsc::unbounded_channel();
    tx.send(EngineInput::Command(1, Command::Shutdown)).unwrap();
    eng.run(rx);
    let ev: Vec<Event> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    assert!(matches!(ev[..], [Event::Started { has_account: false, .. }, Event::Left, Event::Stopped]), "{ev:?}");
    drop((n, _rt));
    for d in dirs {
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// The account's last device is refused, with nothing signed or stored.
#[test]
fn the_last_device_is_refused() {
    let mut w = world("lv-one", 121);
    // N is off the account: E is alone
    let (cur, _) = account::load_manifest(w.e.store(), &w.own).unwrap().unwrap();
    let alone = Manifest { devices: cur.devices.iter().filter(|d| d.device_id == w.e_id).cloned().collect(), ..cur };
    w.e.store().conn().execute("UPDATE manifest SET bytes = ?1 WHERE account_id = ?2", params![alone.encode().unwrap(), &w.own[..]]).unwrap();
    w.e.command(1, Command::RevokeDevice { device: DeviceId(w.e_id), auth: Secret::new("passphrase".into()) });
    assert!(w.e.events().iter().any(|e| matches!(e, Event::Error { command: Some(1), kind: ErrorKind::NotAllowed, .. })));
    assert!(w.e.eng.live.as_ref().unwrap().revoking.is_none() && w.e.inputs.try_recv().is_err());
    w.end();
}

/// A message that a contact's device sent to E only, whose id E would offer N the next day (§4.5
/// rule A), is forwarded at once, and the manifest waits for it.
#[test]
fn what_would_be_offered_later_is_forwarded_before_the_manifest() {
    let mut w = world("lv-fwd", 122);
    let own = w.own;
    let c = ContentObject { ctype: ctype::TEXT, sent_ms: NOW, parents: vec![], payload: b"only to E".to_vec() };
    let envs: Vec<[u8; ENVELOPE_LEN]> = w.b.send_content(&own, &c, NOW, &mut w.rng).unwrap().iter().filter_map(|e| if let SEv::Emit { envelope, to: Some(t) } = e { (t.device == w.e_id).then_some(*envelope) } else { None }).collect();
    assert!(w.e.take(&envs), "acknowledged before the leave");
    let id: Vec<u8> = w.e.store().conn().query_row("SELECT message_id FROM message", [], |r| r.get(0)).unwrap();
    let n_id = w.n_id;
    w.e.acked(&own);
    w.e.store().conn().execute("INSERT INTO forward_offer (new_device, account_id, message_id, received_ms) VALUES (?1, ?2, ?3, 1)", params![&n_id[..], &B[..], id]).unwrap();
    w.leave();
    let mut rows = w.e.sent();
    for t in 1..4 {
        w.e.step(NOW + t * 1000);
        rows.extend(w.e.sent());
    }
    assert_eq!(has(&w.at_b(&rows), ctype::MANIFEST), 0, "N has not acknowledged the forward");
    assert_eq!((rows_in(w.e.store(), "forward_offer"), rows_in(w.e.store(), "forward_out")), (0, 0));
    let to_n = w.for_own(&rows, &n_id);
    w.n.take(&to_n);
    let read: i64 = w.n.store().conn().query_row("SELECT count(*) FROM message WHERE message_id = ?1", [&id], |r| r.get(0)).unwrap();
    assert_eq!(read, 1, "N holds the message");
    w.e.acked(&own);
    w.e.step(NOW + 5000);
    let rows = w.e.sent();
    assert_eq!(has(&w.at_b(&rows), ctype::MANIFEST), 1);
    w.end();
}

/// A stop once the manifest is out: the next start is still leaving, sends the manifest to N again
/// at its first tick (N may have lost it) and not to B, and takes N's receipt.
#[test]
fn a_restart_while_waiting_goes_on() {
    let mut w = world("lv-restart", 123);
    w.leave();
    w.e.step(NOW + 1000);
    let rows = w.e.sent();
    assert_eq!(has(&w.at_b(&rows), ctype::MANIFEST), 1);
    let seen = w.e.seen;
    let vault = std::mem::replace(&mut w.e, engine(Path::new("unused"), Box::new(InMemoryVault::new(&mut TestRng::seeded(1))), NOW, 1)).kill();
    let mut e = engine(&w.dirs[0], vault, NOW + 2000, 5);
    e.eng.open_existing().unwrap();
    e.seen = seen;
    w.e = e;
    let l = w.e.eng.live.as_ref().unwrap();
    assert!(l.leave.as_ref().is_some_and(|l| l.out) && !manifest_waits(&l.store, &w.own));
    w.e.step(NOW + 2000);
    let rows = w.e.sent();
    assert_eq!(has(&w.at_b(&rows), ctype::MANIFEST), 0);
    let to_n = w.for_own(&rows, &w.n_id);
    assert!(!to_n.is_empty());
    w.n.take(&to_n);
    w.n.eng.commit_and_release();
    let rows = w.n.sent();
    let env = w.receipt(&rows);
    w.e.take(&[env]);
    w.e.step(NOW + 3000);
    assert!(w.e.events().iter().any(|e| matches!(e, Event::Left)));
    w.end();
}

/// The crash points of a leave (`CrashAt::Leave`, and `MainCommit` right after the manifest's
/// rows): the process stops dead there, the next start goes on, and in the end B has the manifest,
/// N has taken over, and E's keys are gone, never before N held the manifest.
#[cfg(feature = "crash-points")]
#[test]
fn a_crash_at_any_step_of_a_leave_is_continued_or_harmless() {
    use super::CrashAt;
    for (k, point) in ["stored", "queued", "confirmed", "erased"].into_iter().enumerate() {
        eprintln!("[leave] crash point {point}");
        let mut w = world(&format!("lv-crash-{point}"), 130 + k as u64);
        if point == "stored" {
            w.e.eng.cfg.crash = Some(CrashAt::Leave(w.e.eng.crash_n[4] + 1));
        }
        w.leave();
        let mut at_b = 0;
        if point == "queued" {
            w.e.eng.cfg.crash = Some(CrashAt::MainCommit(w.e.eng.crash_n[0] + 1));
        }
        if point != "stored" {
            w.e.step(NOW + 1000);
        }
        let rows = w.e.sent();
        if point == "confirmed" || point == "erased" {
            w.n.take(&w.for_own(&rows, &w.n_id));
            w.n.eng.commit_and_release();
            let sent = w.n.sent();
            let env = w.receipt(&sent);
            w.e.eng.cfg.crash = Some(CrashAt::Leave(w.e.eng.crash_n[4] + if point == "confirmed" { 1 } else { 2 }));
            w.e.take(&[env]);
            w.e.step(NOW + 2000);
        }
        assert!(w.e.eng.crashed, "{point}: stopped");
        assert!(!w.e.events().iter().any(|e| matches!(e, Event::Left)), "{point}");
        at_b += has(&w.at_b(&rows), ctype::MANIFEST);
        let seen = w.e.seen;
        let vault = std::mem::replace(&mut w.e, engine(Path::new("unused"), Box::new(InMemoryVault::new(&mut TestRng::seeded(1))), NOW, 1)).kill();
        let mut e = engine(&w.dirs[0], vault, NOW + 3000, 6);
        e.eng.open_existing().unwrap();
        e.seen = seen;
        w.e = e;
        if point == "erased" {
            // nothing can be read: the rows not deleted are of no use to anybody
            assert!(w.e.eng.left && w.e.eng.live.is_none());
            assert!(matches!(opens(&w.dirs[0], &mut *w.e.eng.plat.vault), Err(StoreError::Left)));
        } else {
            let s = w.e.store();
            assert!(hp_identity::leave::leaving(s, &Account::load(s).unwrap()).unwrap(), "{point}: still leaving");
            w.e.step(NOW + 3000);
            if point != "confirmed" {
                let new = w.e.sent();
                at_b += has(&w.at_b(&new), ctype::MANIFEST);
                w.n.take(&[w.for_own(&rows, &w.n_id), w.for_own(&new, &w.n_id)].concat());
                w.n.eng.commit_and_release();
                let sent = w.n.sent();
                let env = w.receipt(&sent);
                w.e.take(&[env]);
                w.e.step(NOW + 4000);
            }
            assert!(w.e.events().iter().any(|e| matches!(e, Event::Left)), "{point}: it ends");
            assert!(matches!(opens(&w.dirs[0], &mut *w.e.eng.plat.vault), Err(StoreError::Left)));
        }
        assert_eq!(at_b, 1, "{point}: B gets the manifest from E once");
        let n = w.n.eng.live.as_ref().unwrap();
        assert!(!account::load_manifest(&n.store, &w.own).unwrap().unwrap().0.devices.iter().any(|d| d.device_id == w.e_id), "{point}: N has it");
        w.end();
    }
}
