//! M5a §3.4: a device leaves its account, through two engines: E, which leaves, and N, which stays
//! and takes over. Contact B is a session layer alone. The envelopes go from outbox to outbox by
//! hand, so each step and each stop can be placed; N's receipts go as the finished bundles they
//! are, with the tag and the cover of their day.

use super::own_fixture::{b_known, linked, B, BD, T0};
use super::{account, anchor_tags, conv_of, manifest_waits, outbound, Config, Engine, EngineInput, Platform, ROut};
use crate::api::{Command, ConvId, DeviceId, ErrorKind, Event, Secret};
use crate::power::{Clock, SimulatedPower};
use hp_crypto::test_rng::TestRng;
use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_identity::{leave, Account};
use hp_platform::{InMemoryVault, KeyVault, NoAuth};
use hp_session::{Device, Event as SEv, Known};
use hp_store::sql::params;
use hp_store::{Store, StoreError};
use hp_wire::consts::ENVELOPE_LEN;
use hp_wire::consts::LEAVE_RECEIPT_DAYS;
use hp_wire::session::{ctype, ContentObject};
use hp_wire::{Bundle, DeviceEntry, Manifest, Payload};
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
            let o = live.covered(e, id, now);
            live.handle_router(vec![o], now, &mut *self.eng.plat.rng);
        }
        let acks = !self.eng.live.as_ref().unwrap().acks_after.is_empty();
        self.eng.commit_and_release();
        acks
    }

    /// `b` as the router hands it over at this engine's time, in one iteration. The router does so
    /// only for a tag it listens on. Whether it did.
    fn gets(&mut self, b: &Bundle) -> bool {
        let now = self.at.now_ms();
        let live = self.eng.live.as_mut().unwrap();
        if !anchor_tags(&live.router).contains(&b.tags()[0]) {
            return false;
        }
        let Payload::Sealed(p) = b.payload() else { panic!("a sealed bundle") };
        live.handle_router(vec![ROut::ToSession { payload: p.clone(), tags: *b.tags(), bundle_id: *b.bundle_id(), hops_left: 1 }], now, &mut *self.eng.plat.rng);
        self.eng.commit_and_release();
        true
    }

    /// The `LeaveWaiting` events since the last look at the events, as (devices, messages, told).
    fn waits(&mut self) -> Vec<(Vec<[u8; 16]>, u32, bool)> {
        self.events().into_iter().filter_map(|e| if let Event::LeaveWaiting { devices, messages, told } = e { Some((devices.into_iter().map(|d| d.0).collect(), messages, told)) } else { None }).collect()
    }

    /// The results of the work off the thread, until the outbox has a bundle for every row that
    /// waits for one under tag `tag0`.
    fn built(&mut self, tag0: &[u8; 8]) -> Bundle {
        let end = Instant::now() + Duration::from_secs(300);
        while Instant::now() < end {
            let b: Option<Vec<u8>> = self.store().conn().query_row("SELECT bundle FROM outbox WHERE tag0 = ?1", [&tag0[..]], |r| r.get(0)).unwrap();
            if let Some(b) = b {
                return Bundle::decode(&b).unwrap();
            }
            match self.inputs.try_recv() {
                Ok(i) => {
                    self.eng.input(i);
                    self.eng.commit_and_release();
                }
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        panic!("no bundle");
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
    let super::own_fixture::Own { dirs, vault_e, vault_n, store_e, store_n, rng, .. } = o;
    drop((store_e, store_n));
    let mut e = engine(&dirs[0], Box::new(vault_e), NOW, 3);
    e.eng.open_existing().unwrap();
    let mut n = engine(&dirs[1], Box::new(vault_n), NOW, 4);
    n.eng.open_existing().unwrap();
    let mut w = World { dirs, e, n, b, own, e_id, n_id, rng, tag };
    w.settle();
    w
}

impl World {
    /// What a first start sends: E and N get each other's, and have acknowledged it.
    fn settle(&mut self) {
        for _ in 0..3 {
            self.e.step(NOW);
            self.n.step(NOW);
            let (e, n) = (self.e.sent(), self.n.sent());
            self.e.take(&self.for_own(&n, &self.e_id));
            self.n.take(&self.for_own(&e, &self.n_id));
        }
        for x in [&mut self.e, &mut self.n] {
            assert_eq!(rows_in(x.store(), "sync_pending"), 0);
            x.store().conn().execute("DELETE FROM outbox", []).unwrap();
            x.sent();
            x.events();
        }
    }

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

    /// E leaves ([`Self::leaves`]), and N, which was on all along, has shown already that it has all
    /// of E's ops (the leave waits for that from each device that stays).
    fn leave(&mut self) {
        self.leaves();
        let n = self.n_id;
        self.e.store().transaction(|tx, _| {
            leave::heard(tx, &n, &[]).unwrap();
            Ok(())
        }).unwrap();
    }

    /// One step of each at `now`; what they send each other arrives, and is acknowledged. What E
    /// sent, besides.
    fn talk(&mut self, now: u64) -> Vec<Row> {
        self.e.step(now);
        self.n.step(now);
        let (e, n, own) = (self.e.sent(), self.n.sent(), self.own);
        self.n.take(&self.for_own(&e, &self.n_id));
        self.e.take(&self.for_own(&n, &self.e_id));
        let more = self.e.sent();
        self.n.take(&self.for_own(&more, &self.n_id));
        self.e.acked(&own);
        // (N's to E: what it sent while it took E's goes with the next call)
        e.into_iter().chain(more).collect()
    }

    fn out(&self) -> bool {
        self.e.eng.live.as_ref().unwrap().leave.as_ref().unwrap().out
    }

    /// `RevokeDevice` of E at E, and the step that takes its signature.
    fn leaves(&mut self) {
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

    /// The receipt that goes out at N at `now`, if one does: a row with no destination, whose bundle
    /// is made. It goes under the tag E listens on that day, and lives three days at most.
    fn receipt(&mut self, now: u64) -> Option<Bundle> {
        self.n.step(now);
        let bare: Vec<Row> = self.n.sent().into_iter().filter(|r| r.to.is_none()).collect();
        assert!(bare.len() <= 1, "one receipt at a time");
        let r = bare.first()?;
        let tag0 = r.tag0.expect("a tag");
        let e = self.e.store();
        let set = account::own_aks(e, &Account::load(e).unwrap()).unwrap();
        let k = SecretBytes::from_array(*set.tag_key.expose_secret());
        assert_eq!(tag0, outbound::device_tag(&k, &self.e_id, now), "the tag of its day");
        let b = Bundle::decode(&leave::made_bundle(self.n.store().conn(), &tag0, &r.env).expect("a finished bundle")).unwrap();
        assert_eq!(b.tags()[0], tag0);
        let left = (u64::from(b.expiry()) * 60_000).saturating_sub(now);
        assert!(left <= 3 * DAY && left > 2 * DAY);
        Some(b)
    }

    /// The manifest went out at E: N takes it, and its first receipt goes.
    fn n_takes(&mut self, rows: &[Row], now: u64) -> Bundle {
        self.n.at.0.store(now, Ordering::SeqCst);
        self.n.take(&self.for_own(rows, &self.n_id));
        self.n.eng.commit_and_release();
        self.receipt(now).expect("the receipt of day 0")
    }

    /// `d` killed and started again at `now`.
    fn restart(&mut self, at_n: bool, now: u64) {
        let dir = self.dirs[usize::from(at_n)].clone();
        let slot = if at_n { &mut self.n } else { &mut self.e };
        let seen = slot.seen;
        let vault = std::mem::replace(slot, engine(Path::new("unused"), Box::new(InMemoryVault::new(&mut TestRng::seeded(1))), now, 1)).kill();
        let mut e = engine(&dir, vault, now, 5);
        e.eng.open_existing().unwrap();
        e.seen = seen;
        *slot = e;
    }

    /// A third own device, which is off for good: listed in the manifest at E and at N.
    fn third(&mut self) -> [u8; 16] {
        let id = [0x33; 16];
        for x in [&mut self.e, &mut self.n] {
            let (mut m, _) = account::load_manifest(x.store(), &self.own).unwrap().unwrap();
            let like = m.devices[0].clone();
            m.devices.push(DeviceEntry { device_id: id, ..like });
            m.devices.sort_by_key(|d| d.device_id);
            let b = m.encode().unwrap();
            x.store().conn().execute("UPDATE manifest SET bytes = ?1, hash = ?2 WHERE account_id = ?3", params![b, &hp_crypto::hash(&b)[..], &self.own[..]]).unwrap();
        }
        id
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

/// The text messages of contacts and of this account.
fn texts(s: &Store) -> i64 {
    s.conn().query_row("SELECT count(*) FROM message WHERE content_type = ?1", [ctype::TEXT], |r| r.get(0)).unwrap()
}

/// The whole leave: refused commands, the wait for a message and an own bundle, the manifest to the
/// own devices alone, N's takeover (manifest, then set), no ack by E any more, the receipt, and the
/// end.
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
    assert!(w.e.sent().is_empty());
    assert_eq!(w.e.waits(), [(vec![n_id], 1, false)], "the app hears once what it waits for");
    let to_n = w.for_own(&words, &n_id);
    w.n.take(&to_n);
    w.e.acked(&own);
    w.e.step(NOW + 5000);
    assert!(w.e.sent().is_empty(), "B has not acknowledged the message");
    assert_eq!(w.e.waits(), [(vec![], 1, false)]);
    assert_eq!(has(&w.at_b(&words), ctype::TEXT), 1);
    w.e.store().conn().execute("UPDATE message SET acked = 1", []).unwrap();
    w.e.step(NOW + 6000);
    let rows = w.e.sent();
    let got = w.at_b(&rows);
    assert!(got.is_empty() && rows.iter().all(|r| r.to == Some(own)), "nothing goes to B: a contact hears of it from N");
    let to_n = w.for_own(&rows, &n_id);
    assert!(to_n.len() > 1);
    let ev = w.e.events();
    assert_eq!(ev.iter().filter(|e| matches!(e, Event::DeviceRevoked { device, .. } if device.0 == e_id)).count(), 1, "the command's answer");
    assert!(!ev.iter().any(|e| matches!(e, Event::Left)));
    assert_eq!(ev.iter().filter(|e| matches!(e, Event::LeaveWaiting { devices, messages: 0, told: true } if devices.is_empty())).count(), 1);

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
    assert!(rows.iter().all(|r| r.dev != Some(e_id)), "nothing goes to E in the session that ends");
    let got = w.at_b(&rows);
    assert_eq!((has(&got, ctype::MANIFEST), has(&got, ctype::ADDRESS_KEY_SET)), (1, 0), "N sends the manifest to B, not yet a set");
    assert_eq!(rows_in(w.n.store(), "leave_receipt"), 7);
    w.n.step(NOW + 1000);
    let rows = w.n.sent();
    let tag0 = rows.iter().find(|r| r.to.is_none()).and_then(|r| r.tag0).expect("the first receipt");
    let got = w.at_b(&rows);
    let sets_b: Vec<_> = got.iter().filter(|(c, _)| *c == ctype::ADDRESS_KEY_SET).collect();
    assert_eq!((sets_b.len(), has(&got, ctype::MANIFEST)), (1, 0));
    let set = hp_wire::AddressKeySet::decode(&sets_b[0].1).unwrap();
    assert_eq!(set.manifest_version, m.version);
    assert_ne!(set.tag_key.expose_secret(), old.tag_key.expose_secret(), "E knows none of the new keys");

    // N finishes the receipt with its postage as any bundle: the one made with the manifest
    let env: Vec<u8> = w.n.store().conn().query_row("SELECT envelope FROM outbox WHERE tag0 = ?1", [&tag0[..]], |r| r.get(0)).unwrap();
    let made = Bundle::decode(&leave::made_bundle(w.n.store().conn(), &tag0, &env.try_into().unwrap()).unwrap()).unwrap();
    let b = w.n.built(&tag0);
    assert_eq!((b.bundle_id(), b.tags(), b.expiry()), (made.bundle_id(), made.tags(), made.expiry()));
    assert!(hp_crypto::postage_bits(b.bundle_id(), b.postage_nonce()) >= u32::from(hp_wire::consts::POSTAGE_BITS_MSG));

    // the receipt: E erases, tells the app and is gone
    assert!(!w.e.events().iter().any(|e| matches!(e, Event::Left)));
    assert!(w.e.gets(&b));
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
    assert!(w.e.eng.live.as_ref().unwrap().revoking.is_none());
    // (another input may be there: what the network's threads tell the engine)
    while let Ok(i) = w.e.inputs.try_recv() {
        assert!(!matches!(i, EngineInput::RevocationSigned(..)), "nothing is signed");
    }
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
    assert!(!w.e.eng.live.as_ref().unwrap().leave.as_ref().unwrap().out, "N has not acknowledged the forward");
    assert_eq!((rows_in(w.e.store(), "forward_offer"), rows_in(w.e.store(), "forward_out")), (0, 0));
    let to_n = w.for_own(&rows, &n_id);
    w.n.take(&to_n);
    let read: i64 = w.n.store().conn().query_row("SELECT count(*) FROM message WHERE message_id = ?1", [&id], |r| r.get(0)).unwrap();
    assert_eq!(read, 1, "N holds the message");
    w.e.acked(&own);
    w.e.step(NOW + 5000);
    let rows = w.e.sent();
    assert!(w.e.eng.live.as_ref().unwrap().leave.as_ref().unwrap().out && !w.for_own(&rows, &n_id).is_empty());
    w.end();
}

/// N is off for the whole life of what E sent it: the bundles expire while the leave waits. That is no
/// ack: E goes on waiting for N, and seals it anew. The message that B never got either is named to
/// the end.
#[test]
fn what_expires_while_a_leave_waits_goes_again() {
    let mut w = world("lv-expired", 160);
    let n_id = w.n_id;
    w.e.command(9, Command::SendText { conv: ConvId(conv_of(&B)), text: "last words".into(), reply_to: None, preview: None });
    w.e.command(10, Command::CreateInvite { reusable: true });
    let first = w.e.sent();
    w.leave();
    w.e.step(NOW + 1000);
    assert_eq!(w.e.waits(), [(vec![n_id], 1, false)]);
    let late = NOW + 3 * DAY - 1000;
    w.e.at.0.store(late, Ordering::SeqCst);
    let c = w.e.store().conn();
    c.execute("UPDATE outbox SET bundle = NULL, bundle_id = randomblob(16), created_ms = 1, expiry_ms = 2", []).unwrap();
    let ids: Vec<Vec<u8>> = c.prepare("SELECT bundle_id FROM outbox").unwrap().query_map([], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect();
    let live = w.e.eng.live.as_mut().unwrap();
    live.purged = ids.into_iter().map(|x| x.try_into().unwrap()).collect();
    w.e.eng.commit_and_release();
    let mut again = w.e.sent();
    for t in 0..3 {
        w.e.step(late + t * 100);
        again.extend(w.e.sent());
    }
    assert!(!w.e.eng.live.as_ref().unwrap().leave.as_ref().unwrap().out, "N has nothing of it");
    let to_n = w.for_own(&again, &n_id);
    assert!(!to_n.is_empty() && again.iter().all(|r| r.to == Some(w.own) && first.iter().all(|f| f.env != r.env)), "sealed anew, to N alone");
    w.n.at.0.store(late, Ordering::SeqCst);
    w.n.take(&to_n);
    assert_eq!((rows_in(w.n.store(), "message"), rows_in(w.n.store(), "invite")), (1, 1), "N holds the message and the op");
    let own = w.own;
    w.e.acked(&own);
    w.e.step(late + 500);
    assert_eq!(w.e.waits().last(), Some(&(vec![], 1, true)), "B never had it");
    w.end();
}

/// A contact that never stops writing doesn't hold a leave up (Stand-in, issue #1, 8116426101): N is
/// new and B doesn't know it yet, so everything B writes reaches E alone and is E's to hand on.
/// Three days after the leave began E takes nothing new from B. What it took before is at N when the
/// manifest goes, and what it did not take is still B's: N gets that by B's re-send (§4.5 rule B),
/// so between them nothing is lost.
#[test]
fn a_contact_who_keeps_writing_does_not_hold_a_leave_up() {
    const EVERY: u64 = 20 * 60_000;
    let mut w = world("lv-chatty", 161);
    let (own, e_id, n_id) = (w.own, w.e_id, w.n_id);
    w.e.store().conn().execute("INSERT OR IGNORE INTO forward_watch (new_device, account_id, device_id, since_ms) VALUES (?1, ?2, ?3, ?4)", params![&n_id[..], &B[..], &BD[..], NOW as i64]).unwrap();
    w.leave();
    let (mut kept, mut taken, mut out_at) = (Vec::new(), 0, None);
    let (mut on_the_way, mut waits) = (Vec::new(), Vec::new());
    let mut now = NOW;
    while now < NOW + 73 * 3_600_000 {
        now += EVERY;
        // what E sent N at the step before arrives, and is acknowledged
        w.n.at.0.store(now, Ordering::SeqCst);
        w.e.at.0.store(now, Ordering::SeqCst);
        w.n.take(&on_the_way);
        w.e.acked(&own);
        let c = ContentObject { ctype: ctype::TEXT, sent_ms: now, parents: vec![], payload: format!("at {now}").into_bytes() }.encode().unwrap();
        let evs = w.b.send_content(&own, &ContentObject::decode(&c).unwrap(), now, &mut w.rng).unwrap();
        let env: Vec<[u8; ENVELOPE_LEN]> = evs.iter().filter_map(|e| if let SEv::Emit { envelope, to: Some(t) } = e { (t.device == e_id).then_some(*envelope) } else { None }).collect();
        if w.e.take(&env) {
            taken += 1;
        } else {
            kept.push(c);
        }
        w.e.step(now);
        let rows = w.e.sent();
        on_the_way = w.for_own(&rows, &n_id);
        assert!(w.at_b(&rows).iter().all(|(ct, _)| *ct != ctype::MANIFEST), "B hears nothing of the leave from E");
        waits.extend(w.e.waits());
        if w.e.eng.live.as_ref().unwrap().leave.as_ref().unwrap().out {
            out_at = Some(now);
            break;
        }
    }
    let out_at = out_at.expect("the manifest goes although B keeps writing");
    assert!(out_at >= NOW + 3 * DAY, "until then it takes what B writes, and hands it on");
    assert_eq!((waits.first(), waits.last()), (Some(&(vec![n_id], 0, false)), Some(&(vec![], 0, true))), "the app hears what it always hears");
    // each of B's messages is at N, or B has no ack for it
    assert!(taken >= 3 * DAY / EVERY - 1 && !kept.is_empty(), "{taken} taken, {} not", kept.len());
    assert_eq!(texts(w.n.store()), taken as i64);
    assert_eq!(texts(w.e.store()), taken as i64, "E keeps nothing that it did not acknowledge");
    // N takes the manifest and B learns of it from N; then B sends N what nobody acknowledged
    w.n.take(&on_the_way);
    w.n.step(now + 1000);
    let rows = w.n.sent();
    assert_eq!(has(&w.at_b(&rows), ctype::MANIFEST), 1);
    let mut again = Vec::new();
    for c in &kept {
        let evs = w.b.resend_to(&own, c, &[n_id], now + 1000, &mut w.rng).unwrap();
        again.extend(evs.iter().filter_map(|e| if let SEv::Emit { envelope, .. } = e { Some(*envelope) } else { None }));
    }
    assert!(w.n.take(&again), "N acknowledges them");
    assert_eq!(texts(w.n.store()), (taken + kept.len() as u64) as i64, "nothing is lost");
    w.end();
}

/// The same three days over, seen in detail: a contact's message and set-up change nothing at E, not
/// after a restart either, while what own devices send still goes in; a content whose pointer was
/// acknowledged before still comes in and goes to N; and `EraseNow` still ends the leave.
#[test]
fn after_three_days_a_leaver_takes_only_what_its_own_devices_send() {
    let mut w = world("lv-late", 162);
    let (own, e_id, n_id) = (w.own, w.e_id, w.n_id);
    let to_e = |evs: Vec<SEv>| -> Vec<[u8; ENVELOPE_LEN]> { evs.iter().filter_map(|e| if let SEv::Emit { envelope, to } = e { to.as_ref().is_none_or(|t| t.device == e_id).then_some(*envelope) } else { None }).collect() };
    let text = |t: &str, at: u64| ContentObject { ctype: ctype::TEXT, sent_ms: at, parents: vec![], payload: t.as_bytes().to_vec() };
    w.e.store().conn().execute("INSERT OR IGNORE INTO forward_watch (new_device, account_id, device_id, since_ms) VALUES (?1, ?2, ?3, ?4)", params![&n_id[..], &B[..], &BD[..], NOW as i64]).unwrap();
    w.leave();
    // N is behind: nobody has everything, so the leave waits on
    w.e.store().conn().execute("INSERT INTO own_rebuild (device_id) VALUES (?1)", [&n_id[..]]).unwrap();
    w.e.store().conn().execute("INSERT INTO own_aks_lag (device_id, tag_key_sealed, manifest_version, sent_ms) VALUES (?1, x'01', 1, ?2)", params![&n_id[..], i64::MAX]).unwrap();
    // a long message: its pointer is in, its chunks are still on their way
    let long = to_e(w.b.send_content(&own, &text(&"long ".repeat(400), NOW), NOW, &mut w.rng).unwrap());
    let pointer: Vec<_> = long.iter().filter(|e| matches!(hp_wire::session::Envelope::decode(&e[..]), Ok(hp_wire::session::Envelope::Ratchet(_)))).copied().collect();
    let chunks: Vec<_> = long.iter().filter(|e| matches!(hp_wire::session::Envelope::decode(&e[..]), Ok(hp_wire::session::Envelope::Chunk(_)))).copied().collect();
    assert!(pointer.len() == 1 && !chunks.is_empty() && long.len() == 1 + chunks.len());
    w.e.at.0.store(NOW + 1000, Ordering::SeqCst);
    assert!(w.e.take(&pointer), "acknowledged: B counts it as arrived");
    let just = to_e(w.b.send_content(&own, &text("just in time", NOW), NOW, &mut w.rng).unwrap());
    w.e.step(NOW + 3 * DAY - 1000);
    assert!(w.e.take(&just));
    let _ = (w.e.events(), w.e.sent());

    for restarted in [false, true] {
        let now = NOW + 3 * DAY + 1000 + u64::from(restarted) * 1000;
        if restarted {
            w.restart(false, now);
        }
        w.e.step(now);
        assert!(!w.e.eng.live.as_ref().unwrap().leave.as_ref().unwrap().out);
        if restarted {
            assert_eq!(w.e.waits(), [(vec![n_id], 0, false)], "the app hears what it always hears");
        }
        let (texts_e, sessions) = (texts(w.e.store()), rows_in(w.e.store(), "session"));
        let late = to_e(w.b.send_content(&own, &text("too late", now), now, &mut w.rng).unwrap());
        assert!(!w.e.take(&late), "no ack");
        // a new device of B's account sets up a session
        let known: Vec<Known> = w.b.known.iter().filter(|k| k.device_id == e_id).cloned().collect();
        let mut b2 = Device::new(B, BD, XWingSecretKey::from_seed(SecretBytes::from_array([4; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([5; 32])));
        b2.known = known.clone();
        let setup = to_e(b2.setup(&known[0], None, now, &mut w.rng).unwrap());
        assert!(!setup.is_empty() && !w.e.take(&setup));
        assert_eq!((texts(w.e.store()), rows_in(w.e.store(), "session")), (texts_e, sessions), "nothing of B's is stored");
        // an own device's op goes in, and is acknowledged
        let label = format!("new {restarted}");
        w.n.at.0.store(now, Ordering::SeqCst);
        w.n.command(20, Command::SendText { conv: ConvId(conv_of(&B)), text: label, reply_to: None, preview: None });
        let rows = w.n.sent();
        assert!(w.e.take(&w.for_own(&rows, &e_id)));
        assert_eq!(texts(w.e.store()), texts_e + 1);
    }
    // the rest of the long message: B will not send it again, so it is E's to hand on
    let _ = w.e.sent();
    w.e.take(&chunks);
    w.e.step(NOW + 3 * DAY + 4000);
    let rows = w.e.sent();
    w.n.at.0.store(NOW + 3 * DAY + 4000, Ordering::SeqCst);
    let before = texts(w.n.store());
    w.n.take(&w.for_own(&rows, &n_id));
    assert_eq!(texts(w.n.store()), before + 1, "N has it");
    assert!(w.at_b(&rows).is_empty(), "and B gets no receipt for it: its copies would be waited for");
    w.e.command(9, Command::EraseNow { auth: Secret::new("passphrase".into()) });
    assert!(w.e.events().iter().any(|e| matches!(e, Event::Left)) && w.e.eng.live.is_none());
    w.end();
}

/// N was off for longer than a bundle lives (80 h), and what E made meanwhile expired on its way
/// before E left: nothing waits at E, but only E has it (Stand-in, issue #1, 8116426101). So E asks
/// N what it holds, and its manifest goes only once N has all of E's ops: also while N makes ops of
/// its own that E lacks, over a restart of E, and with N coming back only later.
#[test]
fn an_op_that_expired_before_the_leave_is_at_the_others_before_the_manifest_goes() {
    for (k, case) in ["back", "restart", "later"].into_iter().enumerate() {
        let mut w = world(&format!("lv-off-{case}"), 170 + k as u64);
        let (own, n_id) = (w.own, w.n_id);
        w.e.command(9, Command::CreateInvite { reusable: true });
        w.e.step(NOW + 1000);
        let went = w.e.sent();
        assert!(!w.for_own(&went, &n_id).is_empty() && rows_in(w.e.store(), "sync_pending") == 0);
        let mut now = NOW + 80 * 3_600_000;
        for x in [&mut w.e, &mut w.n] {
            x.at.0.store(now, Ordering::SeqCst);
        }
        // its bundles' lives are over
        w.e.acked(&own);
        let _ = w.e.events();
        w.leaves();
        if case == "later" {
            for t in 1..4 {
                w.e.step(now + t * DAY);
                assert!(!w.out(), "N has not said what it holds");
            }
            assert_eq!(w.e.waits(), [(vec![n_id], 0, false)], "and the app hears whom it waits for");
            now += 4 * DAY;
        }
        for t in 0..20 {
            if w.out() {
                break;
            }
            now += 2000;
            if t == 1 && case == "restart" {
                w.restart(false, now);
            }
            // N's own ops keep the two apart for good
            w.n.command(30 + t, Command::CreateInvite { reusable: true });
            w.talk(now);
        }
        assert!(w.out(), "{case}: the manifest goes");
        let tag: Vec<u8> = w.e.store().conn().query_row("SELECT invite_tag FROM invite ORDER BY invite_id LIMIT 1", [], |r| r.get(0)).unwrap();
        let at_n: i64 = w.n.store().conn().query_row("SELECT count(*) FROM invite WHERE invite_tag = ?1", [&tag], |r| r.get(0)).unwrap();
        assert_eq!(at_n, 1, "{case}: N has E's invite");
        w.end();
    }
}

/// N, which was on all along, says at once which ops it holds, because E asks (it would send its
/// digest only once a day): also in an account whose address key set never changed, so that no op
/// of it was ever made. (R3 found this: such a leave never went out.)
#[test]
fn a_device_that_is_on_shows_at_once_what_it_holds() {
    for (k, first_set) in [false, true].into_iter().enumerate() {
        let mut w = world(&format!("lv-ask-{k}"), 180 + k as u64);
        let (own, e_id) = (w.own, w.e_id);
        for x in [&mut w.e, &mut w.n] {
            assert_eq!(x.store().conn().query_row("SELECT count(*) FROM sync_lww WHERE kind = 7", [], |r| r.get::<_, i64>(0)).unwrap(), 0, "no op of the first set");
            if !first_set {
                x.store().conn().execute("INSERT INTO sync_lww (kind, key, counter, device_id) VALUES (7, ?1, 1, ?2)", params![&own[..], &e_id[..]]).unwrap();
            }
        }
        w.leaves();
        let mut now = NOW;
        while !w.out() && now < NOW + 60_000 {
            now += 2000;
            w.talk(now);
        }
        assert!(w.out(), "the manifest goes, first set: {first_set}");
        w.end();
    }
}

/// A stop once the manifest is out: the next start is still leaving, sends the manifest to N again
/// at its first tick (N may have lost it) and not to B, tells the app that it waits, and takes N's
/// receipt.
#[test]
fn a_restart_while_waiting_goes_on() {
    let mut w = world("lv-restart", 123);
    w.leave();
    w.e.step(NOW + 1000);
    let rows = w.e.sent();
    assert!(w.at_b(&rows).is_empty() && !w.for_own(&rows, &w.n_id).is_empty());
    w.restart(false, NOW + 2000);
    let l = w.e.eng.live.as_ref().unwrap();
    assert!(l.leave.as_ref().is_some_and(|l| l.out) && !manifest_waits(&l.store, &w.own));
    w.e.step(NOW + 2000);
    let rows = w.e.sent();
    assert!(w.at_b(&rows).is_empty());
    assert_eq!(w.e.waits(), [(vec![], 0, true)]);
    let b = w.n_takes(&rows, NOW + 2000);
    assert!(w.e.gets(&b));
    w.e.step(NOW + 3000);
    assert!(w.e.events().iter().any(|e| matches!(e, Event::Left)));
    w.end();
}

/// The bundles of E's links travel for three days on their LAN tags, and one names E as the device
/// to set up with. When E leaves it acknowledges them itself, so they go wherever they are carried,
/// also after a stop, and nobody sets up with a device that is gone. Not before the leave.
#[test]
fn a_leaver_calls_the_bundles_of_its_links_back() {
    let mut w = world("lv-links", 125);
    for reusable in [true, false] {
        w.e.command(7, Command::CreateInvite { reusable });
        w.e.step(NOW);
    }
    let tags: Vec<[u8; 8]> = account::open_invites(w.e.store()).unwrap().into_iter().filter_map(|i| i.2).collect();
    assert_eq!(tags.len(), 2);
    let commits = |w: &mut World| -> Vec<[u8; 8]> {
        let c = w.e.store().conn();
        let mut st = c.prepare("SELECT bundle FROM outbox WHERE kind = 3").unwrap();
        st.query_map([], |r| r.get::<_, Option<Vec<u8>>>(0)).unwrap().flatten().map(|b| Bundle::decode(&b.expect("built")).unwrap().tags()[4]).collect()
    };
    let end = Instant::now() + Duration::from_secs(600);
    while w.e.store().conn().query_row("SELECT count(*) FROM outbox WHERE kind = 3 AND bundle IS NULL", [], |r| r.get::<_, i64>(0)).unwrap() > 0 {
        assert!(Instant::now() < end, "not built");
        match w.e.inputs.try_recv() {
            Ok(i) => {
                w.e.eng.input(i);
                w.e.eng.commit_and_release();
            }
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    w.e.step(NOW);
    let all = commits(&mut w);
    assert!(all.len() > 2);
    let knows = |w: &World, c: &[u8; 8]| w.e.eng.live.as_ref().unwrap().router.knows_ack(c);
    assert!(!all.iter().any(|c| knows(&w, c)), "an open link's bundles stay");
    w.leaves();
    w.restart(false, NOW + 1000);
    // after a start the router gets the own bundles with a commit, and their acks a tick later
    for k in 1..=3 {
        w.e.step(NOW + k * 1000);
    }
    assert!(all.iter().all(|c| knows(&w, c)), "each has its ack, which goes to every neighbour");
    assert!(commits(&mut w).is_empty(), "and E has none left");
    w.end();
}

/// A receipt of N for each day of `LEAVE_RECEIPT_DAYS`, each with its own tag and bytes. E is off
/// while the first ones come: back on day 3 it finds one that still travels. Back on day 20 there is
/// none, it goes on waiting and says so, and the one of day 29 ends it.
#[test]
fn a_leaver_that_was_off_finds_a_later_receipt() {
    for (back, ends) in [(3, 3), (20, 29)] {
        let mut w = world(&format!("lv-day{back}"), 140 + back);
        w.leave();
        w.e.step(NOW);
        let rows = w.e.sent();
        w.n_takes(&rows, NOW);
        let mut all: Vec<(u64, Bundle)> = Vec::new();
        // N restarts now and then; day 0 was read above, and is read again as the store has it
        let tag0: Vec<u8> = w.n.store().conn().query_row("SELECT tag FROM leave_receipt WHERE released = 1", [], |r| r.get(0)).unwrap();
        let first: Vec<u8> = w.n.store().conn().query_row("SELECT bundle FROM leave_receipt WHERE tag = ?1", [&tag0], |r| r.get(0)).unwrap();
        all.push((0, Bundle::decode(&first).unwrap()));
        for day in 1..=ends {
            if day % 5 == 0 {
                w.restart(true, NOW + day * DAY);
            }
            all.extend(w.receipt(NOW + day * DAY).map(|b| (day, b)));
        }
        let days: Vec<u64> = LEAVE_RECEIPT_DAYS.iter().map(|d| u64::from(*d)).filter(|d| *d <= ends).collect();
        assert_eq!(all.iter().map(|x| x.0).collect::<Vec<_>>(), days);
        // nothing in two of them is the same: a carrier can't tell that they are for one device
        for (i, (_, x)) in all.iter().enumerate() {
            for (_, y) in &all[..i] {
                assert!(x.tags().iter().all(|t| !y.tags().contains(t)));
                let (Payload::Sealed(p), Payload::Sealed(q)) = (x.payload(), y.payload()) else { panic!("sealed") };
                assert!(p.windows(16).all(|a| !q.windows(16).any(|b| a == b)));
            }
        }
        // what a carrier or an anchor still has on that day
        let live = |all: &[(u64, Bundle)], day: u64| -> Vec<Bundle> { all.iter().filter(|(d, b)| *d <= day && u64::from(b.expiry()) * 60_000 > NOW + day * DAY).map(|x| x.1.clone()).collect() };
        w.restart(false, NOW + back * DAY);
        w.e.step(NOW + back * DAY);
        assert_eq!(w.e.waits(), [(vec![], 0, true)]);
        let now = live(&all, back);
        assert_eq!(now.is_empty(), ends != back, "day {back}");
        if ends != back {
            w.e.step(NOW + ends * DAY);
            assert!(!w.e.events().iter().any(|e| matches!(e, Event::Left)));
        }
        let now = live(&all, ends);
        assert!(now.iter().any(|b| w.e.gets(b)), "a tag it listens on");
        w.e.step(NOW + ends * DAY + 1000);
        assert!(w.e.events().iter().any(|e| matches!(e, Event::Left)), "back on day {back}, gone on day {ends}");
        w.end();
    }
}

/// Three own devices, one of them off: the manifest waits for that one too, for three days, then
/// goes, and the app hears which device may lack something. While nobody has everything it does not
/// go at all.
#[test]
fn a_device_that_is_off_is_waited_for_and_named() {
    let mut w = world("lv-three", 124);
    let (own, n_id, off) = (w.own, w.n_id, w.third());
    let c = |w: &mut World, d: &[u8; 16]| w.e.store().conn().execute("INSERT INTO forward_out (kind, to_account, to_device, conv_account, message_id, until_ms) VALUES (3, ?1, ?2, ?3, x'0102030405060708', ?4)", params![&own[..], &d[..], &B[..], i64::MAX]).unwrap();
    w.leave();
    let out = |w: &World| w.e.eng.live.as_ref().unwrap().leave.as_ref().unwrap().out;
    // N is behind too at first (an op of a kind the repair doesn't send by itself here)
    c(&mut w, &off);
    w.e.store().conn().execute("INSERT INTO own_rebuild (device_id) VALUES (?1)", [&n_id[..]]).unwrap();
    w.e.store().conn().execute("INSERT INTO own_aks_lag (device_id, tag_key_sealed, manifest_version, sent_ms) VALUES (?1, x'01', 1, ?2)", params![&n_id[..], i64::MAX]).unwrap();
    let _ = w.e.events();
    w.e.step(NOW + 1000);
    let mut both = vec![n_id, off];
    both.sort();
    assert_eq!(w.e.waits(), [(both, 0, false)]);
    w.e.step(NOW + 4 * DAY);
    assert!(!out(&w), "nobody has everything");
    // N has caught up; after a day more or less it makes no difference: three days are over
    w.e.store().conn().execute("DELETE FROM own_aks_lag", []).unwrap();
    w.e.store().conn().execute("DELETE FROM own_rebuild", []).unwrap();
    w.e.store().conn().execute("UPDATE manifest SET received_ms = ?1 WHERE account_id = ?2", params![(NOW + 4 * DAY) as i64, &own[..]]).unwrap();
    w.e.step(NOW + 7 * DAY - 1000);
    assert!(!out(&w), "it waits for the one that is off, too");
    assert_eq!(w.e.waits(), [(vec![off], 0, false)]);
    let _ = w.e.sent();
    w.e.step(NOW + 7 * DAY);
    assert!(out(&w));
    assert_eq!(w.e.waits(), [(vec![off], 0, true)], "and the app knows which device may lack something");
    let rows = w.e.sent();
    assert!(!w.for_own(&rows, &n_id).is_empty());
    w.end();
}

/// `EraseNow`: refused with a wrong passphrase, and when the device isn't leaving; else the keys go
/// at once, whether the others were told yet or not. Nobody is told by it: no contact ever saw the
/// manifest, so a later one of N's is no surprise to it.
#[test]
fn erase_now_ends_the_leave_without_a_receipt() {
    for told in [false, true] {
        let mut w = world(&format!("lv-now-{told}"), 125 + u64::from(told));
        let erase = |pass: &str| Command::EraseNow { auth: Secret::new(pass.into()) };
        let refused = |w: &mut World, id: u64| w.e.events().iter().any(|e| matches!(e, Event::Error { command: Some(c), kind: ErrorKind::NotAllowed, .. } if *c == id));
        w.e.command(7, erase("passphrase"));
        assert!(refused(&mut w, 7), "it is not leaving");
        w.leave();
        if !told {
            w.e.store().conn().execute("INSERT INTO own_rebuild (device_id) VALUES (?1)", [&w.n_id[..]]).unwrap();
            w.e.store().conn().execute("INSERT INTO own_aks_lag (device_id, tag_key_sealed, manifest_version, sent_ms) VALUES (?1, x'01', 1, ?2)", params![&w.n_id[..], i64::MAX]).unwrap();
        }
        w.e.step(NOW + 1000);
        assert_eq!(w.e.waits().last().map(|x| x.2), Some(told));
        let rows = w.e.sent();
        assert_eq!(!w.for_own(&rows, &w.n_id).is_empty(), told);
        assert!(w.at_b(&rows).is_empty());
        w.e.eng.plat.vault = Box::new(Checked(std::mem::replace(&mut w.e.eng.plat.vault, Box::new(InMemoryVault::new(&mut TestRng::seeded(1))))));
        w.e.command(8, erase("wrong"));
        assert!(refused(&mut w, 8) && w.e.eng.live.is_some());
        w.e.command(9, erase("passphrase"));
        let ev = w.e.events();
        assert!(ev.iter().any(|e| matches!(e, Event::Left)) && !ev.iter().any(|e| matches!(e, Event::Error { .. })), "{ev:?}");
        assert!(w.e.eng.live.is_none());
        assert!(matches!(opens(&w.dirs[0], &mut *w.e.eng.plat.vault), Err(StoreError::Left)));
        w.end();
    }
}

/// `EraseNow` needs the vault's file alone: it ends the leave while the storage takes nothing (M3
/// §5.2), and on a full disk. What can't be deleted then is unreadable without the keys.
#[test]
fn erase_now_works_while_nothing_can_be_written() {
    for full in [false, true] {
        let mut w = world(&format!("lv-now-blocked-{full}"), 128 + u64::from(full));
        w.leave();
        w.e.step(NOW + 500);
        w.e.sent();
        if full {
            assert!(w.e.store().has_reserve(), "control");
            w.e.store().fill_disk_for_test(true);
        } else {
            w.e.store().conn().execute_batch("PRAGMA query_only = 1").unwrap();
        }
        let live = w.e.eng.live.as_mut().unwrap();
        live.send_obj(&B, ctype::TEXT, vec![7; 3_000], NOW, &mut TestRng::seeded(3));
        live.dirty = true;
        w.e.eng.commit_and_release();
        assert!(w.e.eng.live.as_ref().unwrap().blocked.is_some(), "control: blocked, full {full}");
        // (a full disk has the reserve's room for that step)
        w.e.sent();
        for s in 1..4 {
            w.e.step(NOW + s * 1_000);
        }
        assert!(w.e.sent().is_empty(), "a leave goes no further meanwhile");
        w.e.events();
        w.e.command(9, Command::EraseNow { auth: Secret::new("passphrase".into()) });
        let ev = w.e.events();
        assert!(ev.iter().any(|e| matches!(e, Event::Left)) && !ev.iter().any(|e| matches!(e, Event::Error { command: Some(_), .. })), "full {full}: {ev:?}");
        assert!(w.e.eng.live.is_none());
        assert!(matches!(opens(&w.dirs[0], &mut *w.e.eng.plat.vault), Err(StoreError::Left)));
        w.end();
    }
}

/// The receipt comes, and the commit that records it fails: the step waits, and nothing is erased
/// before it is written. A leaver that erased itself on it could have dropped what the same step
/// brought.
#[test]
fn a_receipt_whose_commit_fails_erases_nothing_until_it_is_written() {
    let mut w = world("lv-receipt-blocked", 131);
    w.leave();
    w.e.step(NOW + 1_000);
    let rows = w.e.sent();
    let b = w.n_takes(&rows, NOW + 2_000);
    w.e.step(NOW + 2_500);
    w.e.store().conn().execute_batch("PRAGMA query_only = 1").unwrap();
    assert!(w.e.gets(&b));
    for s in 3..8 {
        w.e.step(NOW + s * 1_000);
    }
    assert!(w.e.eng.live.as_ref().is_some_and(|l| l.unwritten.as_ref().is_some_and(|s| s.left_for_good)), "the step waits with the receipt");
    assert!(!w.e.events().iter().any(|e| matches!(e, Event::Left)));
    w.e.store().conn().execute_batch("PRAGMA query_only = 0").unwrap();
    for s in 8..11 {
        if w.e.eng.live.is_some() {
            w.e.step(NOW + s * 1_000);
        }
    }
    assert!(w.e.events().iter().any(|e| matches!(e, Event::Left)) && w.e.eng.live.is_none());
    w.end();
}

/// While a new device is being linked here, this device does not leave: the link would end in an
/// account it is no part of. A code that is only shown ends with the leave: nobody can use it.
#[test]
fn a_leave_waits_for_a_device_link_and_ends_a_code() {
    use crate::devlink::{DlEvent, DlOut, NLink};
    let mut w = world("lv-link", 127);
    let rng = &mut TestRng::seeded(9);
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], 4000));
    let code = |outs: Vec<DlOut>| outs.into_iter().find_map(|o| if let DlOut::Event(DlEvent::Code(c)) = o { Some(c) } else { None }).expect("a code");
    let c = code(w.e.eng.linking.e.start(&[addr], NOW, rng).unwrap());
    let dir = std::env::temp_dir().join(format!("hp-node-lv-link-new-{}", std::process::id()));
    let (mut new, _) = NLink::start(&dir, &c, NOW);
    let live = w.e.eng.live.as_mut().unwrap();
    for o in new.on_link_up(1, &[1; 32], true, true, NOW, rng) {
        if let DlOut::Frame { body, .. } = o {
            w.e.eng.linking.e.on_frame(1, &body, &mut live.store, &live.account, NOW, rng);
        }
    }
    assert!(w.e.eng.linking.e.busy());
    w.e.command(1, Command::RevokeDevice { device: DeviceId(w.e_id), auth: Secret::new("passphrase".into()) });
    assert!(w.e.events().iter().any(|e| matches!(e, Event::Error { command: Some(1), kind: ErrorKind::Busy, .. })));
    assert!(w.e.eng.live.as_ref().unwrap().revoking.is_none());
    w.e.eng.linking.e.cancel();
    code(w.e.eng.linking.e.start(&[addr], NOW, rng).unwrap());
    w.leave();
    assert!(w.e.eng.live.as_ref().unwrap().leave.is_some() && !w.e.eng.linking.e.listening());
    // a link's drivers hold keys, and a history copy the messages: they go with the account
    w.e.eng.linking.n = Some(new);
    w.e.command(2, Command::EraseNow { auth: Secret::new("passphrase".into()) });
    assert!(w.e.eng.live.is_none() && w.e.eng.linking.n.is_none());
    // no new link into this directory: it would end only once the other device had confirmed it
    let _ = w.e.events();
    w.e.command(3, Command::JoinWithCode { code: Secret::new(c.to_string()), label: "again".into() });
    assert!(w.e.events().iter().any(|e| matches!(e, Event::Error { command: Some(3), kind: ErrorKind::AlreadyExists, .. })));
    w.end();
}

/// The fixture's vault takes any authentication; this one asks for the passphrase, as the
/// production's does.
struct Checked(Box<dyn KeyVault + Send>);
impl KeyVault for Checked {
    fn kind(&self) -> hp_platform::VaultKind {
        self.0.kind()
    }
    fn wrap(&mut self, slot: hp_platform::VaultSlot, key: &SecretBytes<32>, auth: &mut dyn hp_platform::UserAuth, rng: &mut dyn rand_core::CryptoRng) -> Result<Vec<u8>, hp_platform::VaultError> {
        self.0.wrap(slot, key, auth, rng)
    }
    fn unwrap(&mut self, slot: hp_platform::VaultSlot, blob: &[u8], auth: &mut dyn hp_platform::UserAuth) -> Result<SecretBytes<32>, hp_platform::VaultError> {
        if slot == hp_platform::VaultSlot::Account && auth.passphrase(hp_platform::AuthPurpose::UnlockAccount).ok().is_none_or(|p| p.expose_secret() != b"passphrase") {
            return Err(hp_platform::VaultError::AuthFailed);
        }
        self.0.unwrap(slot, blob, auth)
    }
}

/// What ends a leave is a receipt from an own device that stays, for this manifest, and nothing
/// else: not one that names the manifest before it, and not the same bytes from a contact.
#[test]
fn only_an_own_devices_receipt_for_this_manifest_ends_it() {
    let mut w = world("lv-other", 128);
    let own = w.own;
    let (_, before) = account::load_manifest(w.e.store(), &own).unwrap().unwrap();
    w.leave();
    w.e.step(NOW);
    let (_, m) = account::load_manifest(w.e.store(), &own).unwrap().unwrap();
    let receipt = |payload: Vec<u8>| ContentObject { ctype: ctype::DELIVERED, sent_ms: NOW, parents: vec![], payload };
    let envs = |evs: Vec<SEv>, d: [u8; 16]| -> Vec<[u8; ENVELOPE_LEN]> { evs.iter().filter_map(|e| if let SEv::Emit { envelope, to: Some(t) } = e { (t.device == d).then_some(*envelope) } else { None }).collect() };
    let from_b = envs(w.b.send_content(&own, &receipt(leave::receipt_payload(&m)), NOW, &mut w.rng).unwrap(), w.e_id);
    let old = envs(w.n.eng.live.as_mut().unwrap().dev.send_own_receipt(&w.e_id, &receipt(leave::receipt_payload(&before)), NOW, &mut w.rng).unwrap(), w.e_id);
    assert_eq!((from_b.len(), old.len()), (1, 1));
    w.e.take(&[from_b[0], old[0]]);
    w.e.step(NOW + 1000);
    assert!(w.e.eng.live.is_some() && !leave::confirmed(w.e.store()).unwrap());
    let good = envs(w.n.eng.live.as_mut().unwrap().dev.send_own_receipt(&w.e_id, &receipt(leave::receipt_payload(&m)), NOW, &mut w.rng).unwrap(), w.e_id);
    w.e.take(&good);
    w.e.step(NOW + 2000);
    assert!(w.e.events().iter().any(|e| matches!(e, Event::Left)));
    w.end();
}

/// A contact's device that lacked the own manifest gets the one that lists E while E is leaving,
/// never the one by which it leaves; so does an own device for which records go again.
#[test]
fn a_leaver_shows_others_the_manifest_before_the_leave() {
    let mut w = world("lv-shown", 129);
    let own = w.own;
    let (_, before) = account::load_manifest(w.e.store(), &own).unwrap().unwrap();
    w.leave();
    w.e.store().conn().execute("INSERT INTO identity_due (to_account, to_device, what) VALUES (?1, ?2, ?3)", params![&B[..], &BD[..], ctype::MANIFEST]).unwrap();
    w.e.step(NOW + 1000);
    w.e.step(NOW + 2000);
    let rows = w.e.sent();
    let got: Vec<Vec<u8>> = w.at_b(&rows).into_iter().filter(|(c, _)| *c == ctype::MANIFEST).map(|x| x.1).collect();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0], before);
    let live = w.e.eng.live.as_ref().unwrap();
    let recs = super::own_records(&live.store, &live.account).unwrap();
    assert_eq!(recs[0], (ctype::MANIFEST, before));
    w.end();
}

/// The crash points of a leave (`CrashAt::Leave`, and `MainCommit` right after the manifest's
/// rows): the process stops dead there, the next start goes on, and in the end N has taken over and
/// E's keys are gone, never before N held the manifest. B hears nothing from E, whatever happens.
#[cfg(feature = "crash-points")]
#[test]
fn a_crash_at_any_step_of_a_leave_is_continued_or_harmless() {
    use super::CrashAt;
    for (k, point) in ["stored", "queued", "confirmed", "erased"].into_iter().enumerate() {
        eprintln!("[leave] crash point {point}");
        let mut w = world(&format!("lv-crash-{point}"), 130 + k as u64);
        if point == "stored" {
            w.e.eng.cfg.crash = Some(CrashAt::Leave(w.e.eng.crash_n[10] + 1));
        }
        w.leave();
        if point == "queued" {
            w.e.eng.cfg.crash = Some(CrashAt::MainCommit(w.e.eng.crash_n[0] + 1));
        }
        if point != "stored" {
            w.e.step(NOW + 1000);
        }
        let mut rows = w.e.sent();
        if point == "confirmed" || point == "erased" {
            let b = w.n_takes(&rows, NOW + 1000);
            w.e.eng.cfg.crash = Some(CrashAt::Leave(w.e.eng.crash_n[10] + if point == "confirmed" { 1 } else { 2 }));
            assert!(w.e.gets(&b));
            w.e.step(NOW + 2000);
        }
        assert!(w.e.eng.crashed, "{point}: stopped");
        assert!(!w.e.events().iter().any(|e| matches!(e, Event::Left)), "{point}");
        w.restart(false, NOW + 3000);
        if point == "erased" {
            // nothing can be read: the rows not deleted are of no use to anybody
            assert!(w.e.eng.left && w.e.eng.live.is_none());
            assert!(matches!(opens(&w.dirs[0], &mut *w.e.eng.plat.vault), Err(StoreError::Left)));
        } else {
            let s = w.e.store();
            assert!(leave::leaving(s, &Account::load(s).unwrap()).unwrap(), "{point}: still leaving");
            w.e.step(NOW + 3000);
            if point != "confirmed" {
                rows.extend(w.e.sent());
                let b = w.n_takes(&rows, NOW + 3000);
                assert!(w.e.gets(&b));
                w.e.step(NOW + 4000);
            }
            assert!(w.e.events().iter().any(|e| matches!(e, Event::Left)), "{point}: it ends");
            assert!(matches!(opens(&w.dirs[0], &mut *w.e.eng.plat.vault), Err(StoreError::Left)));
        }
        assert!(w.at_b(&rows).is_empty(), "{point}: B hears nothing from E");
        let n = w.n.eng.live.as_ref().unwrap();
        assert!(!account::load_manifest(&n.store, &w.own).unwrap().unwrap().0.devices.iter().any(|d| d.device_id == w.e_id), "{point}: N has it");
        w.end();
    }
}

/// N stops around the takeover: before the commit of the manifest's rows for the contacts, or with
/// its receipt in the outbox and no bundle of it stored. The next start publishes, and the receipt
/// that goes is the one made with the manifest, bit for bit but for its postage.
#[cfg(feature = "crash-points")]
#[test]
fn a_crash_at_n_loses_neither_the_manifest_nor_the_receipt() {
    use super::CrashAt;
    for (k, point) in ["taken", "released"].into_iter().enumerate() {
        eprintln!("[leave] crash point at N: {point}");
        let mut w = world(&format!("lv-crash-n-{point}"), 150 + k as u64);
        w.leave();
        w.e.step(NOW);
        let rows = w.e.sent();
        let mut sent = Vec::new();
        if point == "taken" {
            // the iteration that takes the last chunk commits, stores the manifest, and commits its
            // rows: the last of these is the one that is lost
            for env in w.for_own(&rows, &w.n_id) {
                let held = account::load_manifest(w.n.store(), &w.own).unwrap().unwrap().0.revoked.is_empty();
                assert!(held && !w.n.eng.crashed);
                w.n.take(&[env]);
                if !account::load_manifest(w.n.store(), &w.own).unwrap().unwrap().0.revoked.is_empty() {
                    break;
                }
            }
            if !w.n.eng.live.as_ref().unwrap().out.is_empty() || w.n.eng.live.as_ref().unwrap().aks_held {
                w.n.eng.cfg.crash = Some(CrashAt::MainCommit(w.n.eng.crash_n[0] + 1));
                w.n.eng.commit_and_release();
            }
            assert!(w.n.eng.crashed, "stopped before the manifest's rows were stored");
        } else {
            w.n_takes(&rows, NOW);
            w.n.eng.crashed = true;
        }
        let first: Vec<u8> = w.n.store().conn().query_row("SELECT bundle FROM leave_receipt WHERE due_ms = ?1", [NOW as i64], |r| r.get(0)).unwrap();
        w.restart(true, NOW + 1000);
        for t in 1..4 {
            w.n.step(NOW + t * 1000);
            sent.extend(w.n.sent());
        }
        if point == "taken" {
            assert_eq!(has(&w.at_b(&sent), ctype::MANIFEST), 1, "B has it from N");
        }
        let made = Bundle::decode(&first).unwrap();
        let b = w.n.built(&made.tags()[0]);
        assert_eq!((b.bundle_id(), b.tags(), b.payload() == made.payload()), (made.bundle_id(), made.tags(), true));
        assert_eq!(w.n.store().conn().query_row("SELECT count(*) FROM outbox WHERE tag0 = ?1", [&made.tags()[0][..]], |r| r.get::<_, i64>(0)).unwrap(), 1, "once");
        assert!(w.e.gets(&b));
        w.e.step(NOW + 5000);
        assert!(w.e.events().iter().any(|e| matches!(e, Event::Left)));
        w.end();
    }
}
