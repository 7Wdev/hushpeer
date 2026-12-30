//! The engine's side of the pair-key proof (M5a §4.6; orch, issue #1, 7980774432): the frames on
//! `CHANNEL_PAIR`, the keys' messages between own devices, and what a proof turns on.
//!
//! **Every device sends the frames** on every link, before anything else on it, and one more every
//! `PAIR_FRAME_EVERY`: also one with no account yet, or with no own other device. So the state
//! stands in the engine, not in `Live`.
//!
//! **A proof makes the link a bound link** to that own device, as `LINK_BINDING` does for a
//! contact's (M4 §15.15): rows to it go without postage, on that link alone. What differs: the
//! token bucket stays on it, against floods; the own key set goes first to a device
//! that is behind it, as `Flow` frames, so that two devices whose sets both changed while they were
//! apart know each other's tags; and the
//! digest waits a random time, so that nobody nearby sees which frame fitted. A proof never opens
//! content: what comes over the link has to open in the session, as on any link.

use hp_identity::pair::{self, PairLink, PairRing, Step};
use hp_wire::consts::PAIR_KEY_REPEAT;
use hp_wire::pair::CHANNEL_PAIR;

use super::*;

const SETTING_DAILY: &str = "pair_daily_ms";
/// The digest after a proof waits this long at least, and up to `DIGEST_WAIT_MAX_MS`.
const DIGEST_WAIT_MIN_MS: u64 = 5_000;
const DIGEST_WAIT_MAX_MS: u64 = crate::repair::PROOF_WAIT_MAX_MS;

/// The pair-key state of the engine.
#[derive(Default)]
pub(crate) struct Pairing {
    /// The keys, as the store has them; `None` until the first frame.
    ring: Option<PairRing>,
    /// Every link that is up.
    links: BTreeMap<u64, PairLink>,
    /// Whether the own manifest listed this device, and the own other devices the session layer
    /// knew, when `ring` was loaded.
    known: Option<(bool, Vec<[u8; 16]>)>,
    /// When the keys were last looked after ([`pair::upkeep`]).
    checked_ms: u64,
    /// The next daily run: a key made under a clock that ran fast is replaced only then.
    daily_ms: Option<u64>,
    /// Tests only: the frames of an engine with neither an account nor links.
    #[cfg(test)]
    tap: Vec<(u64, Vec<u8>)>,
}

impl Engine {
    /// A link event, before the drivers of device linking and the router see it. `true`: a frame
    /// of this channel, which nobody else sees.
    pub(super) fn pair_link_event(&mut self, e: &LinkEvent, now: u64) -> bool {
        match e {
            LinkEvent::Up { id, link_secret, dialed, .. } => {
                self.pairing.links.insert(*id, PairLink::new(link_secret, *dialed));
                self.pair_frame(*id, now);
                false
            }
            LinkEvent::Down { id, .. } => {
                self.pairing.links.remove(id);
                false
            }
            LinkEvent::Frame { id, plain } => {
                let Ok(Frame::Control(body)) = Frame::decode(FrameSize::M, &plain[..]) else { return false };
                if body.first() != Some(&CHANNEL_PAIR) {
                    return false;
                }
                self.pair_heard(*id, &body, now);
                true
            }
            _ => false,
        }
    }

    /// The next frame of link `id`, whatever this device has to prove.
    fn pair_frame(&mut self, id: u64, now: u64) {
        let rng = &mut *self.plat.rng;
        let ring = self.pairing.ring.get_or_insert_with(|| PairRing::none(rng));
        let Some(l) = self.pairing.links.get_mut(&id) else { return };
        let Some(f) = l.send(ring, now, rng) else {
            // no number left for a slot
            if let Some(m) = &self.links {
                m.close(id);
            }
            return;
        };
        let Ok(pt) = Frame::Control(f.encode()).encode(FrameSize::M) else { return };
        match (self.live.as_mut(), self.links.as_ref()) {
            // in its place before the route messages (§4.6): they go by the same queue
            (Some(live), _) => live.frames.push((id, pt)),
            (None, Some(m)) => {
                if let Ok(b) = <Box<[u8; FRAME_M_PLAIN]>>::try_from(pt.into_boxed_slice()) {
                    m.send(id, b);
                }
            }
            (None, None) => {
                #[cfg(test)]
                self.pairing.tap.push((id, pt));
            }
        }
        self.pair_settle(id, now);
    }

    fn pair_heard(&mut self, id: u64, body: &[u8], now: u64) {
        let rng = &mut *self.plat.rng;
        let ring = self.pairing.ring.get_or_insert_with(|| PairRing::none(rng));
        let Some(l) = self.pairing.links.get_mut(&id) else { return };
        match l.receive(ring, body, now) {
            Ok(hit) => {
                if let Some(c) = hit.and_then(|h| ring.heard(&h))
                    && let Some(live) = self.live.as_mut()
                {
                    live.pair_changes.push(c);
                    live.dirty = true;
                }
            }
            Err(_) => {
                trace(format_args!("link {id}: pair channel broken, closing the link"));
                if let Some(m) = &self.links {
                    m.close(id);
                }
            }
        }
        self.pair_settle(id, now);
    }

    /// What link `id` proves now, into the bound links.
    fn pair_settle(&mut self, id: u64, now: u64) {
        let proven = self.pairing.links.get(&id).and_then(PairLink::proven);
        let Some(live) = self.live.as_mut() else { return };
        let own = live.account.account_id;
        let want = proven.map(|d| (own, d)).filter(|k| live.may_be_bound(k));
        let have = live.bound.get(&id).copied().filter(|k| k.0 == own);
        if want == have {
            return;
        }
        if have.is_some() {
            live.own_link_unproven(id, now, &mut *self.plat.rng);
        }
        if let Some((_, d)) = want {
            live.own_link_proven(id, d, now, &mut *self.plat.rng);
        }
    }

    /// The frames that are due on the links that are up.
    pub(super) fn pair_tick(&mut self, now: u64) {
        let due: Vec<u64> = self.pairing.links.iter().filter(|(_, l)| l.due(now)).map(|(id, _)| *id).collect();
        for id in due {
            self.pair_frame(id, now);
        }
    }

    /// Before the commit of a step: the key messages that came in it, answered in the same commit;
    /// the ring again when its rows or the own devices changed, which ends the proof of a device
    /// that the own manifest dropped before any frame of the step goes out; and the maker's part.
    pub(super) fn pair_step(&mut self, now: u64) {
        let rng = &mut *self.plat.rng;
        let Some(live) = self.live.as_mut() else { return };
        let (own, me) = (live.account.account_id, live.account.device.device_id);
        let (mine, others): (Vec<_>, Vec<_>) = live.dev.known.iter().filter(|k| k.account == own).map(|k| k.device_id).partition(|d| *d == me);
        // a manifest without this device leaves the others as they were, and ends every key all the
        // same: they go from memory in this step, as their rows went with the manifest's commit
        let known = (!mine.is_empty(), others);
        let changed = self.pairing.known.as_ref() != Some(&known);
        if changed || std::mem::take(&mut live.pair_reload) {
            match PairRing::load(&live.store, &live.account, rng) {
                Ok(ring) => {
                    for l in self.pairing.links.values_mut() {
                        l.retain(ring.others());
                    }
                    self.pairing.ring = Some(ring);
                    self.pairing.known = Some(known);
                }
                // no key is better than an old one: nothing is proven until it loads
                Err(e) => {
                    trace(format_args!("pair keys not loaded: {e:?}"));
                    self.pairing.ring = Some(PairRing::none(rng));
                    self.pairing.known = None;
                    for l in self.pairing.links.values_mut() {
                        l.retain(&[]);
                    }
                }
            }
            for id in self.pairing.links.keys().copied().collect::<Vec<_>>() {
                self.pair_settle(id, now);
            }
        }
        let rng = &mut *self.plat.rng;
        let (Some(live), Some(ring)) = (self.live.as_mut(), self.pairing.ring.as_ref()) else { return };
        for (from, payload) in std::mem::take(&mut live.pair_in) {
            match pair::receive(&live.store, ring, &from, &payload.0, rng) {
                Ok(Some(s)) => live.pair_send(s, now, rng),
                Ok(None) => {}
                Err(e) => trace(format_args!("pair key not taken: {e:?}")),
            }
        }
        // a device that was off is there again: a key that waits for it goes daily from here on
        for d in std::mem::take(&mut live.pair_from) {
            if let Some(c) = ring.back(&d) {
                live.pair_changes.push(c);
                live.dirty = true;
            }
        }
        // as the sync ops: nothing to an own device before an own manifest that waits (R1)
        let again = live.pair_again;
        let due = changed || again || now >= self.pairing.checked_ms.saturating_add(ROTATION_CHECK_MS) || now < self.pairing.checked_ms;
        if ring.others().is_empty() || !due || live.aks_held || live.manifest_not_queued() {
            return;
        }
        self.pairing.checked_ms = now;
        live.pair_again = false;
        let every = PAIR_KEY_REPEAT.as_millis() as u64;
        let at = *self.pairing.daily_ms.get_or_insert_with(|| crate::repair::setting_u64(&live.store, SETTING_DAILY).unwrap_or(0));
        let daily = hp_identity::due::reached(at, every, now);
        if daily {
            let next = now.saturating_add(every);
            self.pairing.daily_ms = Some(next);
            crate::repair::set_setting_u64(&mut live.store, SETTING_DAILY, next);
        }
        let steps = pair::upkeep(&live.store, ring, |d| live.dev.active_session(&own, d).is_some(), daily, again, now, rng);
        match steps {
            Ok(steps) => steps.into_iter().for_each(|s| live.pair_send(s, now, rng)),
            Err(e) => trace(format_args!("pair keys not looked after: {e:?}")),
        }
    }
}

impl Live {
    /// One step of the keys' life: its message as rows of this step, its change in their commit.
    /// With no session for the message, neither: the next check makes it again.
    fn pair_send(&mut self, s: Step, now: u64, rng: &mut dyn CryptoRng) {
        if let Some(m) = &s.msg {
            let Ok(payload) = m.encode() else { return };
            let c = ContentObject { ctype: ctype::PAIR_KEY, sent_ms: now, parents: Vec::new(), payload: payload.to_vec() };
            match self.dev.send_pair_key_to(&s.to, &c, now, rng) {
                Ok(evs) => self.emit_own(evs, &OwnRef::PairKey),
                Err(e) => return trace(format_args!("pair key not sent: {e:?}")),
            }
        }
        if let Some(c) = s.change {
            self.pair_changes.push(c);
        }
        self.dirty = true;
    }

    /// Link `l` is proven to be to own device `d`.
    fn own_link_proven(&mut self, l: u64, d: [u8; 16], now: u64, rng: &mut dyn CryptoRng) {
        let key = (self.account.account_id, d);
        self.bound.insert(l, key);
        if let Some(n) = self.link_node.get(&l).copied() {
            self.node_of.insert(key, n);
            self.contact_bound.push((l, key.0, d));
        }
        self.share_bound();
        self.router_bound(now, rng);
        self.repoint(&key, now, rng);
        let wait = DIGEST_WAIT_MIN_MS + u64::from(rng.next_u32()) % (DIGEST_WAIT_MAX_MS - DIGEST_WAIT_MIN_MS + 1);
        self.repair.own_link(d, l, now, now.saturating_add(wait));
        self.dirty = true;
        trace(format_args!("link proven to be to an own device"));
    }

    /// The proof of link `l`, which stays up, ended: what waited on it goes as when it is lost.
    fn own_link_unproven(&mut self, l: u64, now: u64, rng: &mut dyn CryptoRng) {
        let Some(key) = self.bound.remove(&l) else { return };
        self.repair.own_link_ended(l, now);
        self.drop_lists(l);
        self.share_bound();
        self.router_bound(now, rng);
        self.lost_bound.insert(l, (key, now));
        self.rebind(&key, now, rng);
        self.dirty = true;
        trace(format_args!("link not proven to be to an own device any more"));
    }
}

/// Two own devices' engines, with real stores, sessions and routers, and a link between them that
/// carries every frame either one sends.
#[cfg(test)]
mod tests {
    use super::super::own_fixture::{linked, Own, T0};
    use super::*;
    use crate::power::SimulatedPower;
    use hp_crypto::test_rng::TestRng;
    use hp_link::LinkKind;
    use hp_platform::NoAuth;
    use hp_wire::consts::PAIR_FRAME_EVERY;
    use hp_wire::sync::{SyncBody, SyncOp};
    use std::sync::atomic::{AtomicU64, Ordering};

    const X: [u8; 32] = [0x58; 32];

    #[derive(Clone)]
    struct Hands(Arc<AtomicU64>);
    impl Clock for Hands {
        fn now_ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    struct Side {
        eng: Engine,
        inputs: mpsc::UnboundedReceiver<EngineInput>,
        _rt: tokio::runtime::Runtime,
    }

    struct Two {
        /// E, N.
        s: [Side; 2],
        dirs: [PathBuf; 2],
        clock: Hands,
        rng: TestRng,
    }

    fn side(dir: &std::path::Path, vault: Box<dyn KeyVault + Send>, clock: &Hands, seed: u64, open: bool) -> Side {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (me, inputs) = mpsc::unbounded_channel();
        let (ev, _) = mpsc::unbounded_channel();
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
        let mut eng = Engine::new(cfg, plat, rt.handle().clone(), me, ev);
        if open {
            eng.open_existing().unwrap();
            eng.refresh_contacts();
        }
        Side { eng, inputs, _rt: rt }
    }

    impl Two {
        fn new(name: &str, seed: u64) -> Two {
            let Own { dirs, vault_e, vault_n, mut store_e, mut dev_e, mut store_n, mut dev_n, mut rng, .. } = linked(name, seed);
            for (s, d) in [(&mut store_e, &mut dev_e), (&mut store_n, &mut dev_n)] {
                hp_session::store::commit_rows(s, d, &[], T0, &mut rng, |_| Ok(())).unwrap();
                s.conn().execute("DELETE FROM outbox", []).unwrap();
            }
            drop((store_e, dev_e, store_n, dev_n));
            let clock = Hands(Arc::new(AtomicU64::new(T0 + 60_000)));
            let s = [side(&dirs[0], Box::new(vault_e), &clock, seed + 1, true), side(&dirs[1], Box::new(vault_n), &clock, seed + 2, true)];
            Two { s, dirs, clock, rng }
        }

        fn now(&self) -> u64 {
            self.clock.now_ms()
        }
        fn wait(&mut self, ms: u64) {
            self.clock.0.fetch_add(ms, Ordering::SeqCst);
        }
        fn live(&mut self, i: usize) -> &mut Live {
            self.s[i].eng.live.as_mut().unwrap()
        }
        fn dev(&mut self, i: usize) -> [u8; 16] {
            self.live(i).account.device.device_id
        }
        fn own(&mut self) -> [u8; 32] {
            self.live(0).account.account_id
        }

        /// A LAN link between them; E dialed.
        fn up(&mut self, id: u64) {
            let now = self.now();
            for (i, s) in self.s.iter_mut().enumerate() {
                s.eng.link(LinkEvent::Up { id, peer: [0x40 + i as u8; 32], link_secret: [id as u8; 32], rtt_ms: 1, metered: false, kind: LinkKind::Lan, dialed: i == 0, whose: Vec::new() }, now);
                s.eng.commit_and_release();
            }
        }
        fn down(&mut self, id: u64) {
            let now = self.now();
            for s in &mut self.s {
                s.eng.link(LinkEvent::Down { id, reason: None }, now);
                s.eng.commit_and_release();
            }
        }

        /// What waits for the links goes to the other end, until nothing does. The frames that went,
        /// from E and from N.
        fn carry(&mut self) -> [Vec<Vec<u8>>; 2] {
            let mut all = [Vec::new(), Vec::new()];
            loop {
                let mut any = false;
                for i in 0..2 {
                    let now = self.now();
                    for (id, pt) in std::mem::take(&mut self.live(i).tap) {
                        any = true;
                        let to = &mut self.s[1 - i].eng;
                        if to.lan_links.contains(&id) {
                            to.link(LinkEvent::Frame { id, plain: Box::new(pt.clone().try_into().unwrap()) }, now);
                            to.commit_and_release();
                        }
                        all[i].push(pt);
                    }
                }
                if !any {
                    return all;
                }
            }
        }

        /// Ticks at both ends, their jobs' results, and the link, for `secs` seconds.
        fn run(&mut self, secs: u64) -> [Vec<Vec<u8>>; 2] {
            let mut all = [Vec::new(), Vec::new()];
            for _ in 0..secs * 2 {
                self.wait(500);
                let now = self.now();
                for s in &mut self.s {
                    while let Ok(i) = s.inputs.try_recv() {
                        s.eng.input(i);
                        s.eng.commit_and_release();
                    }
                    s.eng.tick(now);
                    s.eng.commit_and_release();
                }
                let got = self.carry();
                for (a, g) in all.iter_mut().zip(got) {
                    a.extend(g);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            all
        }

        /// What waits in the outboxes for the other own device reaches it by another way (another
        /// node's, stamped), and is acknowledged; until nothing waits.
        fn post(&mut self) -> usize {
            let own = self.own();
            let mut n = 0;
            for _ in 0..8 {
                for i in 0..2 {
                    let (now, to) = (self.now(), self.dev(1 - i));
                    let rows: Vec<Vec<u8>> = {
                        let c = self.live(i).store.conn();
                        let mut st = c.prepare("SELECT envelope FROM outbox WHERE to_account = ?1 AND to_device = ?2 ORDER BY out_id").unwrap();
                        st.query_map([&own[..], &to[..]], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect()
                    };
                    self.live(i).store.conn().execute("DELETE FROM outbox", []).unwrap();
                    let eng = &mut self.s[1 - i].eng;
                    let ev = eng.ev.clone();
                    for env in rows {
                        n += 1;
                        let live = eng.live.as_mut().unwrap();
                        let tag = live.next_tag;
                        live.next_tag += 1;
                        let evs = live.dev.deliver(tag, &env, now, &mut *eng.plat.rng);
                        live.session_events(evs, &ev, now);
                        live.dirty = true;
                    }
                    eng.commit_and_release();
                }
            }
            n
        }

        /// (device, confirmed) of each stored key.
        fn keys(&mut self, i: usize) -> Vec<(Vec<u8>, i64)> {
            let c = self.live(i).store.conn();
            let mut st = c.prepare("SELECT device_id, confirmed FROM own_pair_key ORDER BY device_id, made_ms").unwrap();
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|x| x.unwrap()).collect()
        }

        /// Both ends hold the pair's key, and the maker has its confirmation.
        fn share_a_key(&mut self) {
            for s in &mut self.s {
                s.eng.commit_and_release();
            }
            assert!(self.post() >= 2, "the key, and its confirmation");
            let (e, n) = (self.dev(0), self.dev(1));
            let (ke, kn) = (self.keys(0), self.keys(1));
            assert_eq!((ke.len(), kn.len()), (1, 1));
            assert_eq!((&ke[0].0[..], &kn[0].0[..]), (&n[..], &e[..]));
            assert_eq!(if e < n { ke[0].1 } else { kn[0].1 }, 1, "the maker knows that the other end has it");
        }

        fn proven(&mut self, id: u64) -> [bool; 2] {
            let own = self.own();
            [0, 1].map(|i| {
                let d = self.dev(1 - i);
                let l = self.live(i);
                let b = l.bound.get(&id) == Some(&(own, d));
                assert_eq!((l.router.is_bound(id), l.repair.is_own_link(id), l.repair.list_link(&d) == Some(id)), (b, b, b), "the router's and the repair's word for it");
                b
            })
        }

        fn end(self) {
            let dirs = self.dirs.clone();
            drop(self);
            for d in dirs {
                let _ = std::fs::remove_dir_all(d);
            }
        }
    }

    fn is_pair(pt: &[u8]) -> bool {
        matches!(Frame::decode(FrameSize::M, pt), Ok(Frame::Control(b)) if b.first() == Some(&CHANNEL_PAIR))
    }
    /// The bundles in a frame, and how many of them have no postage.
    fn bundles(pt: &[u8]) -> (usize, usize) {
        let Ok(Frame::Bundles(a, b)) = Frame::decode(FrameSize::M, pt) else { return (0, 0) };
        let all: Vec<_> = std::iter::once(a).chain(b).collect();
        let bits = |x: &Bundle| hp_crypto::postage_bits(x.bundle_id(), x.postage_nonce());
        (all.len(), all.iter().filter(|x| bits(x) < u32::from(POSTAGE_BITS_MSG)).count())
    }

    /// S1's cause (issue #1, 7980715415): on a LAN two own devices prove the link by their key alone,
    /// and what one has for the other goes over it without postage.
    #[test]
    fn own_devices_prove_a_lan_link_and_send_on_it_without_postage() {
        let mut w = Two::new("pair-lan", 201);
        w.share_a_key();
        w.up(7);
        assert!(is_pair(&w.live(0).tap[0].1) && is_pair(&w.live(1).tap[0].1), "before the route messages");
        w.carry();
        assert_eq!(w.proven(7), [true, true]);
        // E blocks X: N has it over the link
        let now = w.now();
        let Engine { live, plat, .. } = &mut w.s[0].eng;
        let l = live.as_mut().unwrap();
        l.repair.made(&mut l.store, &l.account, SyncBody::Block { account_id: X, blocked_ms: now, source: 1 }, now, &mut *plat.rng);
        let sent = w.run(20);
        let blocked = |w: &mut Two| w.live(1).store.conn().query_row("SELECT count(*) FROM blocklist WHERE account_id = ?1", [&X[..]], |r| r.get::<_, i64>(0)).unwrap();
        assert!(blocked(&mut w) > 0);
        let (all, unstamped) = sent[0].iter().map(|p| bundles(p)).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
        assert!(all > 0 && unstamped == all, "{unstamped} of {all} bundles without postage");
        // the link ends, and the proof with it
        w.down(7);
        assert_eq!(w.proven(7), [false, false]);
        w.end();
    }

    /// Two of the losses listed in 8005507806: the `AksUpdate` that goes again when a link comes up,
    /// and the digest that confirms the set. A commit that failed with one of them cost a day.
    #[test]
    fn a_new_own_set_and_its_confirmation_wait_for_a_failed_commit() {
        let mut w = Two::new("pair-aks-fail", 241);
        w.share_a_key();
        let version = |w: &mut Two, i: usize| -> i64 { w.live(i).store.conn().query_row("SELECT max(aks_version) FROM address_key_set WHERE account_id = (SELECT account_id FROM account)", [], |r| r.get(0)).unwrap() };
        let lags = |w: &mut Two| -> i64 { w.live(0).store.conn().query_row("SELECT count(*) FROM own_aks_lag", [], |r| r.get(0)).unwrap() };
        let fail = |w: &mut Two, i: usize, what: &str| w.live(i).store.conn().execute_batch(&format!("CREATE TEMP TRIGGER injected BEFORE {what} BEGIN SELECT RAISE(ABORT, 'injected'); END")).unwrap();
        let works = |w: &mut Two, i: usize| w.live(i).store.conn().execute_batch("DROP TRIGGER injected").unwrap();
        // E's keys rotate; what it sends then is lost on its way
        let now = w.now();
        w.live(0).store.conn().execute("UPDATE rotation_state SET last_rotation_ms = NULL, pending_since_ms = ?1 WHERE id = 1", [now as i64]).unwrap();
        w.live(0).rotation_checked_ms = 0;
        w.run(5);
        assert_eq!(lags(&mut w), 1, "control: N is behind");
        assert!(version(&mut w, 1) < version(&mut w, 0));
        w.live(0).store.conn().execute("DELETE FROM outbox", []).unwrap();
        // on a link it goes without a row: its commit notes that it went
        fail(&mut w, 0, "UPDATE ON main.own_aks_lag");
        fail(&mut w, 1, "INSERT ON main.outbox WHEN NEW.own_ref = x'07'");
        w.up(7);
        w.run(5);
        assert!(version(&mut w, 1) < version(&mut w, 0), "control: the set was in the step that failed");
        works(&mut w, 0);
        w.run(20);
        assert_eq!(version(&mut w, 1), version(&mut w, 0), "the set goes with the commit that works");
        assert_eq!(lags(&mut w), 1, "control: N's digest was in the step that failed");
        works(&mut w, 1);
        w.run(20);
        assert_eq!(lags(&mut w), 0, "and the digest that confirms it");
        w.end();
    }

    /// A key that comes while a link is up counts from the next frame on, 15 minutes after the first:
    /// nothing goes sooner because of it.
    #[test]
    fn a_key_that_comes_later_counts_from_the_next_frame() {
        let mut w = Two::new("pair-later", 211);
        w.up(7);
        w.carry();
        w.share_a_key();
        assert_eq!(w.proven(7), [false, false]);
        let sent = w.run(30);
        assert_eq!(sent.iter().flatten().filter(|p| is_pair(p)).count(), 0);
        w.wait(PAIR_FRAME_EVERY.as_millis() as u64 - 40_000);
        let sent = w.run(20);
        assert_eq!(sent.map(|s| s.iter().filter(|p| is_pair(p)).count()), [1, 1]);
        assert_eq!(w.proven(7), [true, true]);
        w.end();
    }

    /// A key's message is lost while the other device is off, and the wait for the next one doubles.
    /// Then something comes from that device: the key goes to it again within a minute or two.
    #[test]
    fn a_device_that_comes_back_gets_its_key_at_once() {
        let mut w = Two::new("pair-back", 215);
        for s in &mut w.s {
            s.eng.commit_and_release();
        }
        let maker = usize::from(w.dev(0) > w.dev(1));
        let tries = |w: &mut Two| w.live(maker).store.conn().query_row("SELECT tries FROM own_pair_key", [], |r| r.get::<_, i64>(0)).unwrap();
        let day = 86_400_000;
        for (wait, want) in [(day, 1), (day, 1), (day, 2), (day, 2)] {
            w.wait(wait);
            w.s[maker].eng.commit_and_release();
            w.live(maker).store.conn().execute("DELETE FROM outbox", []).unwrap();
            assert_eq!(tries(&mut w), want);
        }
        // the other end's digest, or anything else
        let now = w.now();
        let Engine { live, plat, .. } = &mut w.s[1 - maker].eng;
        let l = live.as_mut().unwrap();
        l.repair.made(&mut l.store, &l.account, SyncBody::Block { account_id: X, blocked_ms: now, source: 1 }, now, &mut *plat.rng);
        l.dirty = true;
        w.s[1 - maker].eng.commit_and_release();
        w.run(2);
        w.post();
        w.wait(ROTATION_CHECK_MS);
        w.s[maker].eng.commit_and_release();
        w.post();
        assert_eq!(w.keys(1 - maker).len(), 1, "it has the key");
        assert_eq!(w.keys(maker)[0].1, 1, "and has confirmed it");
        w.end();
    }

    /// The digest after a proof waits 5 to 30 s, so that nobody nearby sees which frame fitted.
    #[test]
    fn the_digest_waits_after_a_proof() {
        let mut w = Two::new("pair-digest", 221);
        w.share_a_key();
        w.run(2);
        w.post();
        for i in 0..2 {
            assert!(w.live(i).repair.wanted().is_empty(), "control: none is due");
        }
        w.up(7);
        w.carry();
        w.run(4);
        let d = [w.dev(1), w.dev(0)];
        for (i, d) in d.iter().enumerate() {
            assert_eq!(w.live(i).repair.wanted(), [*d], "not yet");
        }
        w.run(28);
        for i in 0..2 {
            assert!(w.live(i).repair.wanted().is_empty(), "gone");
        }
        w.end();
    }

    /// Both devices changed the own key set while they were apart, and neither has heard of it: the
    /// proof needs no tag, and the sets go first, as `Flow` frames. Both stand on the same one then.
    #[test]
    fn both_key_sets_changed_while_apart_and_the_link_brings_them_together() {
        let mut w = Two::new("pair-sets", 231);
        w.share_a_key();
        let version = |w: &mut Two, i: usize| {
            let l = w.live(i);
            account::own_aks(&l.store, &l.account).unwrap().tag_key.expose_secret().to_vec()
        };
        let before = version(&mut w, 0);
        w.wait(3_600_000);
        for i in 0..2 {
            w.wait(1_000);
            let now = w.now();
            let Engine { live, plat, .. } = &mut w.s[i].eng;
            let l = live.as_mut().unwrap();
            l.store.conn().execute("UPDATE rotation_state SET last_rotation_ms = NULL, pending_since_ms = 1", []).unwrap();
            assert!(l.rotate_keys(now, &mut *plat.rng));
            w.s[i].eng.commit_and_release();
            // every message about it is lost
            let l = w.live(i);
            l.store.conn().execute_batch("DELETE FROM sync_pending; DELETE FROM outbox").unwrap();
        }
        let (a, b) = (version(&mut w, 0), version(&mut w, 1));
        assert!(a != b && a != before && b != before, "control: each its own");
        w.up(7);
        let sent = w.carry();
        assert_eq!(w.proven(7), [true, true]);
        for s in &sent {
            let first = s.iter().position(|p| matches!(Frame::decode(FrameSize::M, p), Ok(Frame::Flow(_)))).expect("each sent its own set");
            assert!(s[..first].iter().all(|p| bundles(p).0 == 0), "before any bundle");
        }
        assert_eq!(version(&mut w, 0), version(&mut w, 1), "one set, before the digests");
        w.end();
    }

    /// A device that the own manifest dropped: the proof ends in the step that takes the manifest,
    /// before any frame of that step, and the link stays up as a stranger's. Its key is gone.
    #[test]
    fn a_revoked_device_is_a_stranger_at_once() {
        let mut w = Two::new("pair-revoked", 241);
        w.share_a_key();
        w.up(7);
        w.carry();
        assert_eq!(w.proven(7), [true, true]);
        let (own, n, now) = (w.own(), w.dev(1), w.now());
        let Engine { live, plat, .. } = &mut w.s[0].eng;
        let l = live.as_mut().unwrap();
        let keys = l.account.aik(&l.store, &mut *plat.vault, &mut NoAuth).unwrap();
        let (cur, _) = account::load_manifest(&l.store, &own).unwrap().unwrap();
        let left: Vec<_> = cur.devices.iter().filter(|d| d.device_id != n).cloned().collect();
        let m = hp_identity::manifest::build_manifest(&keys.aik, left, vec![], cur.version, now / 1000, &mut w.rng).unwrap();
        account::accept_manifest(&mut l.store, &m, Some(&own), now).unwrap();
        l.dev.forget_device(&own, &n);
        assert!(w.keys(0).is_empty());
        w.s[0].eng.commit_and_release();
        let l = w.live(0);
        assert!(!l.bound.contains_key(&7) && !l.router.is_bound(7));
        assert!(w.s[0].eng.lan_links.contains(&7), "the link itself stays");
        // nor does a later frame of that device's prove anything
        w.wait(PAIR_FRAME_EVERY.as_millis() as u64);
        w.run(2);
        assert!(!w.live(0).bound.contains_key(&7));
        w.end();
    }

    /// The other end of it: once a manifest without this device is stored here, the device proves
    /// itself to nobody any more, in the same step. Its keys are gone, from memory too.
    #[test]
    fn a_device_that_was_removed_itself_forgets_its_keys_at_once() {
        let mut w = Two::new("pair-self-removed", 245);
        w.share_a_key();
        w.up(7);
        w.carry();
        assert_eq!(w.proven(7), [true, true]);
        let (own, n, now) = (w.own(), w.dev(1), w.now());
        let m = {
            let Engine { live, plat, .. } = &mut w.s[0].eng;
            let l = live.as_mut().unwrap();
            let keys = l.account.aik(&l.store, &mut *plat.vault, &mut NoAuth).unwrap();
            let (cur, _) = account::load_manifest(&l.store, &own).unwrap().unwrap();
            let left: Vec<_> = cur.devices.iter().filter(|d| d.device_id != n).cloned().collect();
            hp_identity::manifest::build_manifest(&keys.aik, left, vec![n], cur.version, now / 1000, &mut w.rng).unwrap()
        };
        let held = |w: &Two| w.s[1].eng.pairing.ring.as_ref().unwrap().others().len();
        assert_eq!(held(&w), 1, "control");
        account::accept_manifest(&mut w.live(1).store, &m, Some(&own), now).unwrap();
        w.s[1].eng.refresh_contacts();
        assert!(w.live(1).dev.known.iter().any(|k| k.account == own && k.device_id != n), "control: the other device is known as before");
        w.s[1].eng.commit_and_release();
        assert!(w.keys(1).is_empty());
        assert_eq!(held(&w), 0, "not only at the next start");
        let l = w.live(1);
        assert!(!l.bound.contains_key(&7) && !l.router.is_bound(7));
        assert!(w.s[1].eng.lan_links.contains(&7), "the link itself stays");
        // its later frames prove nothing to the other end, which hasn't heard of it yet
        w.wait(PAIR_FRAME_EVERY.as_millis() as u64);
        w.run(2);
        assert!(!w.live(0).bound.contains_key(&7) && !w.live(1).bound.contains_key(&7));
        w.end();
    }

    /// The frames of a relay that is linked to both, one link each: neither is proven.
    #[test]
    fn frames_passed_on_from_another_link_prove_nothing() {
        let mut w = Two::new("pair-relay", 251);
        w.share_a_key();
        let now = w.now();
        for (i, s) in w.s.iter_mut().enumerate() {
            // X accepted E's link, and dialed N
            s.eng.link(LinkEvent::Up { id: 7, peer: [9; 32], link_secret: [i as u8 + 1; 32], rtt_ms: 1, metered: false, kind: LinkKind::Lan, dialed: i == 0, whose: Vec::new() }, now);
            s.eng.commit_and_release();
        }
        assert!(w.carry().iter().flatten().any(|p| is_pair(p)));
        w.wait(PAIR_FRAME_EVERY.as_millis() as u64);
        w.run(2);
        assert_eq!(w.proven(7), [false, false]);
        w.end();
    }

    /// A device without an account sends the same frame at the same times, and takes one.
    #[test]
    fn a_device_without_an_account_sends_the_same_frames() {
        let dir = std::env::temp_dir().join(format!("hp-node-pair-none-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let clock = Hands(Arc::new(AtomicU64::new(T0)));
        let mut rng = TestRng::seeded(261);
        let mut s = side(&dir, Box::new(hp_platform::InMemoryVault::new(&mut rng)), &clock, 262, false);
        s.eng.link(LinkEvent::Up { id: 7, peer: [9; 32], link_secret: [7; 32], rtt_ms: 1, metered: false, kind: LinkKind::Lan, dialed: true, whose: Vec::new() }, T0);
        assert_eq!(s.eng.pairing.tap.len(), 1);
        assert!(is_pair(&s.eng.pairing.tap[0].1));
        // the other end's, from another device without an account
        let mut other = PairLink::new(&[7; 32], false);
        let ring = PairRing::none(&mut rng);
        for (k, now) in [(1, T0), (2, T0 + PAIR_FRAME_EVERY.as_millis() as u64)] {
            let f = other.send(&ring, now, &mut rng).unwrap();
            let pt = Frame::Control(f.encode()).encode(FrameSize::M).unwrap();
            s.eng.link(LinkEvent::Frame { id: 7, plain: Box::new(pt.try_into().unwrap()) }, now);
            s.eng.tick(now);
            assert_eq!(s.eng.pairing.tap.len(), k);
        }
        let pts: Vec<Vec<u8>> = s.eng.pairing.tap.iter().map(|(_, p)| p.clone()).collect();
        assert!(pts.iter().all(|p| is_pair(p)) && pts[0] != pts[1]);
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A `PAIR_KEY` is never a sync op, so it never reaches the third device (§4.6).
    #[test]
    fn a_pair_key_payload_is_no_sync_op() {
        let m = hp_wire::pair::PairKeyMsg::Give { made_ms: T0, key: hp_wire::SecretKey32::from_bytes([7; 32]) };
        assert!(SyncOp::decode(&m.encode().unwrap()).is_err());
    }
}
