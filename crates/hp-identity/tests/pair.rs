//! The pair-key proof of own devices (M5a §4.6): the keys' life over two linked devices' stores,
//! and what a link's frames prove.

mod common;

use common::*;
use hp_crypto::test_rng::TestRng;
use hp_identity::account::{self, accept_manifest};
use hp_identity::keys::DeviceKeys;
use hp_identity::manifest::build_manifest;
use hp_identity::pair::{self, Change, Dev, PairLink, PairRing, Step};
use hp_identity::prekey::create_spk;
use hp_identity::transfer::export_state;
use hp_identity::Account;
use hp_platform::{InMemoryVault, NoAuth};
use hp_store::sql::params;
use hp_store::Store;
use hp_wire::pair::{PairFrame, PairKeyMsg};
use hp_wire::SecretKey32;

const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;
const WEEK: u64 = 7 * DAY;
const S: [u8; 32] = [0x51; 32];

/// One of the two linked devices.
struct Side {
    store: Store,
    account: Account,
    rng: TestRng,
}

impl Side {
    fn id(&self) -> Dev {
        self.account.device.device_id
    }
    fn ring(&mut self) -> PairRing {
        PairRing::load(&self.store, &self.account, &mut self.rng).unwrap()
    }
    fn upkeep(&mut self, daily: bool, now: u64) -> Vec<Step> {
        let ring = self.ring();
        pair::upkeep(&self.store, &ring, |_| true, daily, false, now, &mut self.rng).unwrap()
    }
    fn commit(&mut self, change: Option<Change>) -> bool {
        let c: Vec<Change> = change.into_iter().collect();
        self.store.transaction(|tx, _| pair::commit(tx, &c)).unwrap()
    }
    fn receive(&mut self, from: &Dev, msg: &PairKeyMsg) -> Option<Step> {
        let ring = self.ring();
        pair::receive(&self.store, &ring, from, &msg.encode().unwrap(), &mut self.rng).unwrap()
    }
    /// (made_ms, confirmed) of each stored key, newest first.
    fn keys(&self) -> Vec<(u64, bool)> {
        let mut st = self.store.conn().prepare("SELECT made_ms, confirmed FROM own_pair_key ORDER BY made_ms DESC").unwrap();
        st.query_map([], |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? == 1))).unwrap().map(|r| r.unwrap()).collect()
    }
    fn count(&self, sql: &str) -> i64 {
        self.store.conn().query_row(sql, [], |r| r.get(0)).unwrap()
    }
}

/// Two linked devices of one account: `m` has the lower device id, so it makes the keys, `t` takes
/// them.
struct Two {
    m: Side,
    t: Side,
    vault: InMemoryVault,
    dirs: Vec<std::path::PathBuf>,
}

impl Drop for Two {
    fn drop(&mut self) {
        for d in &self.dirs {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

fn two(name: &str, seed: u64) -> Two {
    let mut rng = TestRng::seeded(seed);
    let dir = tmpdir(name);
    let mut vault = InMemoryVault::new(&mut rng);
    let (mut store, account) = Account::create(&dir, &mut vault, &mut NoAuth, &mut rng, T0, name).unwrap();
    let keys = account.aik(&store, &mut vault, &mut NoAuth).unwrap();
    let nk = |s: u64| DeviceKeys::generate(&mut TestRng::seeded(s), &[]);
    let n = nk(seed + 2);
    let n_id = n.device_id;
    let (rec, spk) = create_spk(&n.dsk, n_id, 1, T0 / 1000, &mut rng).unwrap();
    let (cur, _) = account::load_manifest(&store, &account.account_id).unwrap().unwrap();
    let entry = Account { account_id: account.account_id, aik_pub: keys.aik_pub.clone(), device: n, display_name: String::new() }.device_entry(2);
    let manifest = build_manifest(&keys.aik, vec![account.device_entry(1), entry], vec![], cur.version, 1, &mut rng).unwrap();
    let root = account.root_seed(&store, &mut vault, &mut NoAuth).unwrap();
    let items = export_state(&store, &account, &root, &manifest, &rec).unwrap();
    let n_dir = tmpdir(&format!("{name}-n"));
    let mut n_vault = InMemoryVault::new(&mut rng);
    let (n_store, n_acc) = Account::create_from_link(&n_dir, &mut n_vault, &mut NoAuth, &mut rng, T0, nk(seed + 2), &rec, &spk, items).unwrap();
    accept_manifest(&mut store, &manifest, Some(&account.account_id), T0).unwrap();
    let e = Side { store, account, rng: TestRng::seeded(seed + 3) };
    let n = Side { store: n_store, account: n_acc, rng: TestRng::seeded(seed + 4) };
    let (m, t, vault) = if e.id() < n.id() { (e, n, vault) } else { (n, e, n_vault) };
    Two { m, t, vault, dirs: vec![dir, n_dir] }
}

impl Two {
    /// A new link between the two (the maker dials), one frame each way: whether each end takes it
    /// as proven, and what the frames change in the stores (committed if `commit`).
    fn link(&mut self, commit: bool, now: u64) -> (bool, bool) {
        let (rm, rt) = (self.m.ring(), self.t.ring());
        let (mut a, mut b) = (PairLink::new(&S, true), PairLink::new(&S, false));
        let fa = a.send(&rm, now, &mut self.m.rng).unwrap().encode();
        let fb = b.send(&rt, now, &mut self.t.rng).unwrap().encode();
        let ha = a.receive(&rm, &fb, now).unwrap();
        let hb = b.receive(&rt, &fa, now).unwrap();
        if commit {
            self.m.commit(ha.and_then(|h| rm.heard(&h)));
            self.t.commit(hb.and_then(|h| rt.heard(&h)));
        }
        let (mid, tid) = (self.m.id(), self.t.id());
        assert!(a.proven().is_none_or(|d| d == tid) && b.proven().is_none_or(|d| d == mid));
        (a.proven().is_some(), b.proven().is_some())
    }

    /// The maker's upkeep at `now` and its whole exchange. Returns whether a key was made.
    fn change(&mut self, now: u64) -> bool {
        let (mid, tid) = (self.m.id(), self.t.id());
        let steps = self.m.upkeep(false, now);
        let made = !steps.is_empty();
        for s in steps {
            self.m.commit(s.change);
            let a = self.t.receive(&mid, &s.msg.unwrap()).unwrap();
            self.t.commit(a.change);
            let c = self.m.receive(&tid, &a.msg.unwrap()).unwrap();
            assert!(c.msg.is_none());
            self.m.commit(c.change);
        }
        made
    }
}

fn copy(m: &PairKeyMsg) -> PairKeyMsg {
    PairKeyMsg::decode(&m.encode().unwrap()).unwrap()
}

/// The maker is the device with the lower id; the first key is made at once, and proves a link as
/// soon as both hold it, before its confirmation is back.
#[test]
fn the_lower_device_makes_the_first_key_and_both_prove_with_it() {
    let mut w = two("pk-first", 7000);
    let (mid, tid) = (w.m.id(), w.t.id());
    assert_eq!(w.link(true, T0), (false, false), "no key yet");
    assert!(w.t.upkeep(true, T0).is_empty(), "the other end makes none, also on its daily run");
    let mut s = w.m.upkeep(false, T0);
    assert_eq!(s.len(), 1);
    let s = s.remove(0);
    assert_eq!(s.to, tid);
    assert!(w.m.keys().is_empty(), "nothing is stored before the message's commit");
    w.m.commit(s.change);
    assert_eq!(w.m.keys(), vec![(T0, false)]);
    assert_eq!(w.link(true, T0), (false, false), "the other end lacks it");
    let a = w.t.receive(&mid, &s.msg.unwrap()).unwrap();
    assert_eq!(a.to, mid);
    assert!(matches!(a.msg, Some(PairKeyMsg::Confirm { made_ms }) if made_ms == T0));
    assert_eq!(w.link(false, T0), (false, false), "nor is it used before its commit");
    w.t.commit(a.change);
    // the confirmation is lost: the first frame confirms it at both ends
    assert_eq!(w.link(true, T0), (true, true));
    assert_eq!((w.m.keys(), w.t.keys()), (vec![(T0, true)], vec![(T0, true)]));
    assert!(w.m.upkeep(true, T0 + DAY).is_empty(), "nothing more to say");
}

/// A key is changed after 7 days, in steps that never leave the two without one they share: the
/// maker goes over to the new key only once it is confirmed, and the old one then goes at both.
#[test]
fn a_key_changes_after_seven_days_and_the_old_one_goes_when_the_new_one_is_confirmed() {
    let mut w = two("pk-week", 7010);
    let (mid, tid) = (w.m.id(), w.t.id());
    assert!(w.change(T0));
    assert_eq!(w.link(true, T0), (true, true));
    assert!(w.m.upkeep(true, T0 + WEEK - 1).is_empty());
    let s = w.m.upkeep(false, T0 + WEEK).remove(0);
    w.m.commit(s.change);
    let n1 = T0 + WEEK;
    assert_eq!(w.m.keys(), vec![(n1, false), (T0, true)]);
    assert_eq!(w.link(true, n1), (true, true), "the maker still uses the old one, which the other end holds");
    let a = w.t.receive(&mid, &s.msg.unwrap()).unwrap();
    w.t.commit(a.change);
    assert_eq!(w.t.keys(), vec![(n1, false), (T0, true)], "it keeps two");
    // the maker's slot is under the old key, the other end's under the new one: both are taken
    assert_eq!(w.link(false, n1), (true, true));
    let c = w.m.receive(&tid, &a.msg.unwrap()).unwrap();
    assert!(w.m.commit(c.change), "the old key goes at the maker");
    assert_eq!(w.m.keys(), vec![(n1, true)]);
    // at the other end it goes with the maker's first slot under the new one
    assert_eq!(w.link(true, n1), (true, true));
    assert_eq!(w.t.keys(), vec![(n1, true)]);
    assert!(w.m.upkeep(true, n1 + WEEK - 1).is_empty(), "the next one a week later");
    assert!(!w.m.upkeep(false, n1 + WEEK).is_empty());
}

/// An unconfirmed key is always the same one and never replaced, so two devices that are apart for
/// months still share the last one both have. Its message goes again after 1, 2, 4 and 8 days, and
/// then every 8, while nothing comes from the other end: 5 times in a month, not 30. Once something
/// does, the waits begin again, and it goes at once if the last one was over a day ago.
#[test]
fn an_unconfirmed_key_is_repeated_less_and_less_often_and_never_replaced() {
    let mut w = two("pk-apart", 7020);
    let (mid, tid) = (w.m.id(), w.t.id());
    w.change(T0);
    let s = w.m.upkeep(false, T0 + WEEK).remove(0);
    let first = s.msg.as_ref().unwrap().encode().unwrap();
    w.m.commit(s.change);
    assert!(w.m.ring().back(&tid).is_none(), "a day apart as it is");
    let mut went = Vec::new();
    let mut last = None;
    for h in 1..57 * 24 {
        let now = T0 + WEEK + h * HOUR;
        for r in w.m.upkeep(h % 24 == 5, now) {
            assert_eq!(r.msg.as_ref().unwrap().encode().unwrap()[..], first[..], "the same key");
            w.m.commit(r.change);
            went.push(h as f64 / 24.0);
            last = r.msg;
        }
        if h % 24 == 0 {
            assert_eq!(w.link(true, now), (true, true), "by the old one");
        }
    }
    assert_eq!(went, [1.0, 3.0, 7.0, 15.0, 23.0, 31.0, 39.0, 47.0, 55.0]);
    // something came from it on day 57
    let back = w.m.ring().back(&tid);
    assert!(back.is_some());
    w.m.commit(back);
    assert!(w.m.ring().back(&tid).is_none(), "once");
    for (d, n) in [(57, 1), (57, 0), (58, 0), (59, 1)] {
        let r = w.m.upkeep(false, T0 + WEEK + d * DAY);
        assert_eq!(r.len(), n, "day {d}");
        for r in r {
            w.m.commit(r.change);
        }
    }
    let a = w.t.receive(&mid, &last.unwrap()).unwrap();
    w.t.commit(a.change);
    assert!(w.t.ring().back(&mid).is_none(), "nothing to repeat at the end that makes none");
    assert_eq!(w.link(true, T0 + 70 * DAY), (true, true));
    assert_eq!(w.m.keys(), vec![(T0 + WEEK, true)], "the other end's slot confirmed it");
    assert!(w.m.ring().back(&tid).is_none(), "nor for a key that is confirmed");
}

/// A key's message that was dropped goes again now, whatever the wait, and the waits stay as they
/// were. A time of the last one from a clock that ran fast doesn't stop it.
#[test]
fn a_dropped_message_goes_again_now_and_a_fast_clock_stops_none() {
    let mut w = two("pk-again", 7025);
    let s = w.m.upkeep(false, T0).remove(0);
    w.m.commit(s.change);
    let ring = w.m.ring();
    let mut r = pair::upkeep(&w.m.store, &ring, |_| true, false, true, T0 + 1, &mut w.m.rng).unwrap();
    assert!(matches!(r[..], [Step { msg: Some(PairKeyMsg::Give { .. }), change: Some(Change::Sent { tries: 0, .. }), .. }]));
    w.m.commit(r.remove(0).change);
    assert!(w.m.upkeep(false, T0 + DAY).is_empty(), "a day after that one");
    assert_eq!(w.m.upkeep(false, T0 + DAY + 1).len(), 1);
    // the clock ran a year ahead when it last went
    w.m.store.conn().execute("UPDATE own_pair_key SET sent_ms = sent_ms + ?1, tries = 40", [365 * DAY as i64]).unwrap();
    assert_eq!(w.m.upkeep(false, T0 + 2 * DAY).len(), 1);
}

/// A stop, or a lost message, at every point of a change: before and after each commit. The daily
/// run or a frame repairs it, and at no point after the first key do the two lack a shared one.
#[test]
fn a_stop_at_any_commit_never_leaves_two_devices_without_a_shared_key() {
    for (first, seed) in [(true, 7030), (false, 7040)] {
        for stop in 0..5 {
            let mut w = two(&format!("pk-stop-{first}-{stop}"), seed + stop);
            let (mid, tid) = (w.m.id(), w.t.id());
            let mut now = T0;
            if !first {
                assert!(w.change(now));
                now += WEEK;
            }
            // 0: before the maker's commit; 1: the message is lost; 2: before the other end's
            // commit; 3: the answer is lost; 4: before the maker's second commit
            let s = w.m.upkeep(false, now).remove(0);
            'run: {
                if stop == 0 {
                    break 'run;
                }
                w.m.commit(s.change);
                if stop == 1 {
                    break 'run;
                }
                let a = w.t.receive(&mid, &s.msg.unwrap()).unwrap();
                if stop == 2 {
                    break 'run;
                }
                w.t.commit(a.change);
                if stop == 3 {
                    break 'run;
                }
                let _ = w.m.receive(&tid, &a.msg.unwrap()).unwrap();
            }
            let shared = stop >= 3 || !first;
            assert_eq!(w.link(false, now), (shared, shared), "first {first}, stop {stop}");
            // a day later: the daily run, with everything arriving
            let now = now + DAY;
            for s in w.m.upkeep(true, now) {
                w.m.commit(s.change);
                let a = w.t.receive(&mid, &s.msg.unwrap()).unwrap();
                w.t.commit(a.change);
                if let Some(c) = w.m.receive(&tid, &a.msg.unwrap()) {
                    w.m.commit(c.change);
                }
            }
            assert_eq!(w.link(true, now), (true, true), "first {first}, stop {stop}");
            assert_eq!(w.m.keys(), w.t.keys(), "first {first}, stop {stop}");
            assert!(matches!(w.m.keys()[..], [(made, true)] if first || made > T0), "one key, the new one: {:?}", w.m.keys());
        }
    }
}

/// What a device doesn't take: an older key, another key under a held one's time, a key from the
/// end that makes none, one from a device that isn't listed, a confirmation of a key it doesn't
/// hold, and one at the end that makes none.
#[test]
fn only_a_later_key_from_the_maker_is_taken() {
    let mut w = two("pk-rules", 7050);
    let (mid, tid) = (w.m.id(), w.t.id());
    w.change(T0);
    w.change(T0 + WEEK);
    let key = || SecretKey32::from_bytes([0x77; 32]);
    let held = T0 + WEEK;
    for made_ms in [1, T0, held - 1, held] {
        assert!(w.t.receive(&mid, &PairKeyMsg::Give { made_ms, key: key() }).is_none(), "{made_ms}");
    }
    assert!(w.m.receive(&tid, &PairKeyMsg::Give { made_ms: held + 1, key: key() }).is_none(), "the other end makes none");
    assert!(w.t.receive(&[9; 16], &PairKeyMsg::Give { made_ms: held + 1, key: key() }).is_none(), "a device that isn't listed");
    assert!(w.m.receive(&tid, &PairKeyMsg::Confirm { made_ms: held + 1 }).is_none(), "a key it doesn't hold");
    assert!(w.t.receive(&mid, &PairKeyMsg::Confirm { made_ms: held }).is_none(), "the taker needs none");
    // the store refuses an older or an equal one too, if two came in one step
    let newer = w.t.receive(&mid, &PairKeyMsg::Give { made_ms: held + 5, key: key() }).unwrap();
    let older = w.t.receive(&mid, &PairKeyMsg::Give { made_ms: held + 3, key: key() }).unwrap();
    w.t.commit(newer.change);
    w.t.commit(older.change);
    assert_eq!(w.t.keys().iter().map(|k| k.0).collect::<Vec<_>>(), vec![held + 5, held]);
    // a third one: the oldest goes, two stay
    let third = w.t.receive(&mid, &PairKeyMsg::Give { made_ms: held + 9, key: key() }).unwrap();
    assert!(w.t.commit(third.change), "a key was deleted");
    assert_eq!(w.t.keys().iter().map(|k| k.0).collect::<Vec<_>>(), vec![held + 9, held + 5]);
}

/// A key made while the clock ran a year fast is replaced once the clock is right, by one with a
/// later time (the other end takes no other), and then once a day, not at every tick.
#[test]
fn a_key_made_under_a_fast_clock_is_replaced_once_a_day() {
    let mut w = two("pk-fast", 7060);
    let fast = T0 + 365 * DAY;
    assert!(w.change(fast));
    assert!(w.m.upkeep(false, T0).is_empty());
    let s = w.m.upkeep(true, T0).remove(0);
    let Some(PairKeyMsg::Give { made_ms, .. }) = s.msg else { panic!() };
    assert_eq!(made_ms, fast + 1);
}

/// The two devices' keys go in the commit that takes the manifest without the device; a proof on a
/// link that is up ends with it, and a key on its way is not written any more. The device that was
/// off still answers the revoked one until it gets the manifest.
#[test]
fn a_revocation_deletes_the_key_and_ends_the_proof() {
    let mut w = two("pk-revoke", 7070);
    w.change(T0);
    assert_eq!(w.link(true, T0), (true, true));
    let (mid, tid) = (w.m.id(), w.t.id());
    // a link that is up and proven at the maker
    let mut up = PairLink::new(&S, true);
    let (rm, rt) = (w.m.ring(), w.t.ring());
    let mut far = PairLink::new(&S, false);
    up.send(&rm, T0, &mut w.m.rng).unwrap();
    up.receive(&rm, &far.send(&rt, T0, &mut w.t.rng).unwrap().encode(), T0).unwrap();
    assert_eq!(up.proven(), Some(tid));
    // a change that was made just before
    let late = w.m.upkeep(false, T0 + WEEK).remove(0);
    let keys = w.m.account.aik(&w.m.store, &mut w.vault, &mut NoAuth).unwrap();
    // the vault is the maker's
    let r = account::revoke_device(&mut w.m.store, &w.m.account, &keys, &tid, T0 + WEEK, &mut w.m.rng).unwrap();
    assert!(w.m.keys().is_empty(), "gone with the manifest's commit");
    w.m.commit(late.change);
    assert!(w.m.keys().is_empty(), "not written for a device that is gone");
    let ring = w.m.ring();
    assert!(ring.others().is_empty());
    up.retain(ring.others());
    assert_eq!(up.proven(), None, "the link is a stranger's now");
    assert!(up.receive(&ring, &far.send(&rt, T0, &mut w.t.rng).unwrap().encode(), T0).unwrap().is_none());
    // the revoked device still holds its key, and proves nothing here
    assert_eq!(w.t.keys().len(), 1);
    assert_eq!(w.link(true, T0 + WEEK), (false, false));
    // it gets the manifest that revokes it: its keys go too
    let own = w.t.account.account_id;
    accept_manifest(&mut w.t.store, &r.manifest, Some(&own), T0 + WEEK).unwrap();
    assert!(w.t.keys().is_empty());
    assert!(w.t.ring().others().is_empty());
    assert!(w.t.receive(&mid, &PairKeyMsg::Give { made_ms: T0 + 2 * WEEK, key: SecretKey32::from_bytes([1; 32]) }).is_none());
}

/// A contact knows the own device ids and may list one of them and drop it again: its manifest
/// deletes no pair key.
#[test]
fn a_contacts_manifest_deletes_no_pair_key() {
    let mut w = two("pk-contact", 7080);
    w.change(T0);
    let tid = w.t.id();
    let mut b = Node::new("pk-contact-b", 7090);
    let keys = b.account.aik(&b.store, &mut b.vault, &mut NoAuth).unwrap();
    let mut listed = b.account.device_entry(2);
    listed.device_id = tid;
    let me = b.account.device_entry(1);
    let with = build_manifest(&keys.aik, vec![me.clone(), listed], vec![], 5, 1, &mut b.rng).unwrap();
    let without = build_manifest(&keys.aik, vec![me], vec![tid], 6, 1, &mut b.rng).unwrap();
    for m in [with, without] {
        accept_manifest(&mut w.m.store, &m, Some(&b.account.account_id), T0).unwrap();
    }
    assert_eq!(w.m.keys().len(), 1);
}

/// Never in the device link's transfer, never in a backup (M5a §2.5, §6.2).
#[test]
fn a_pair_key_is_in_no_transfer_and_no_backup() {
    let mut w = two("pk-out", 7100);
    let s = w.m.upkeep(false, T0).remove(0);
    let Some(PairKeyMsg::Give { key, .. }) = &s.msg else { panic!() };
    let key = *key.expose_secret();
    w.m.commit(s.change);
    // sealed in the store
    let sealed: Vec<u8> = w.m.store.conn().query_row("SELECT key_sealed FROM own_pair_key", [], |r| r.get(0)).unwrap();
    assert!(!sealed.windows(32).any(|x| x == key));
    let (_, manifest) = account::load_manifest(&w.m.store, &w.m.account.account_id).unwrap().unwrap();
    let root = w.m.account.root_seed(&w.m.store, &mut w.vault, &mut NoAuth).unwrap();
    let rec = w.t.store.conn().query_row("SELECT record FROM own_spk", [], |r| r.get::<_, Vec<u8>>(0)).unwrap();
    let items = export_state(&w.m.store, &w.m.account, &root, &manifest, &rec).unwrap();
    let mut out = hp_identity::devstate::StateWriter::new();
    for i in &items {
        assert!(!out.push(i).unwrap().body.windows(32).any(|x| x == key));
    }
    let b = hp_identity::backup::contents_v2(&w.m.store, &w.m.account, 1, w.m.id(), T0).unwrap();
    assert!(!b.encode().unwrap().windows(32).any(|x| x == key));
    assert_eq!(w.t.count("SELECT count(*) FROM own_pair_key"), 0, "a linked device starts with none");
}

/// A row moved to another device or time doesn't open.
#[test]
fn a_stored_key_is_bound_to_its_device_and_time() {
    let mut w = two("pk-row", 7110);
    w.change(T0);
    w.m.store.conn().execute("UPDATE own_pair_key SET made_ms = ?1", params![T0 as i64 + 1]).unwrap();
    assert!(PairRing::load(&w.m.store, &w.m.account, &mut w.m.rng).is_err());
}

// ------------------------------------------------------------------------------- what a frame proves

/// The two ends' rings, sharing one key.
fn shared(name: &str, seed: u64) -> (Two, PairRing, PairRing) {
    let mut w = two(name, seed);
    w.change(T0);
    let (a, b) = (w.m.ring(), w.t.ring());
    (w, a, b)
}

/// X relays between E and N: it has a link to each, with two different secrets. Neither end takes
/// the other's frame from X as a proof, whichever of them dialed.
#[test]
fn a_relayed_frame_proves_nothing() {
    let (mut w, re, rn) = shared("pk-relay", 7120);
    for (e_dialed, n_dialed) in [(true, false), (true, true), (false, true), (false, false)] {
        let (mut e, mut n) = (PairLink::new(&[1; 32], e_dialed), PairLink::new(&[2; 32], n_dialed));
        let fe = e.send(&re, T0, &mut w.m.rng).unwrap().encode();
        let fn_ = n.send(&rn, T0, &mut w.t.rng).unwrap().encode();
        assert!(e.receive(&re, &fn_, T0).unwrap().is_none() && n.receive(&rn, &fe, T0).unwrap().is_none());
        assert_eq!((e.proven(), n.proven()), (None, None));
    }
}

/// An end's own frame sent back to it, and the other end's in a wrong place: a frame proves its
/// own number, role and link only.
#[test]
fn an_echoed_or_a_repeated_frame_proves_nothing() {
    let (mut w, re, rn) = shared("pk-echo", 7130);
    let tid = w.t.id();
    let (mut e, mut n) = (PairLink::new(&S, true), PairLink::new(&S, false));
    let mine = e.send(&re, T0, &mut w.m.rng).unwrap().encode();
    assert!(e.receive(&re, &mine, T0).unwrap().is_none(), "an echo");
    assert_eq!(e.proven(), None);
    // the peer's true first frame fits as number 0, and not again as number 1
    let mut e = PairLink::new(&S, true);
    e.send(&re, T0, &mut w.m.rng).unwrap();
    let f0 = n.send(&rn, T0, &mut w.t.rng).unwrap();
    assert!(e.receive(&re, &f0.encode(), T0).unwrap().is_some());
    assert_eq!(e.proven(), Some(tid));
    let again = PairFrame { seq: 1, slots: f0.slots };
    assert!(e.receive(&re, &again.encode(), T0 + 1_000).unwrap().is_none(), "the same slots as number 1");
    assert_eq!(e.proven(), None, "a newer frame that doesn't fit ends the proof");
    // its true frames go on from where they are
    n.send(&rn, T0, &mut w.t.rng).unwrap();
    let f2 = n.send(&rn, T0, &mut w.t.rng).unwrap().encode();
    assert!(e.receive(&re, &f2, T0 + 2_000).unwrap().is_some());
    assert_eq!(e.proven(), Some(tid));
}

/// A malformed frame, or one out of its number, is an error: the link closes.
#[test]
fn a_malformed_frame_or_a_gap_closes_the_link() {
    let (mut w, re, rn) = shared("pk-bad", 7140);
    let mut n = PairLink::new(&S, false);
    let f0 = n.send(&rn, T0, &mut w.t.rng).unwrap().encode();
    let f1 = n.send(&rn, T0, &mut w.t.rng).unwrap().encode();
    assert!(PairLink::new(&S, true).receive(&re, &f1, T0).is_err(), "the first one is missing");
    let mut e = PairLink::new(&S, true);
    e.send(&re, T0, &mut w.m.rng).unwrap();
    e.receive(&re, &f0, T0).unwrap();
    assert!(e.proven().is_some());
    assert!(e.receive(&re, &f0, T0).is_err(), "the same frame again");
    assert_eq!(e.proven(), None);
    let mut e = PairLink::new(&S, true);
    for bad in [&f0[..136], &[&f0[..], &[0]].concat()[..]] {
        assert!(e.receive(&re, bad, T0).is_err());
    }
}

/// At most four frames a second are checked. The rest are counted, so the next one fits its number
/// again, and a frame that wasn't checked proves nothing.
#[test]
fn four_frames_a_second_are_checked_and_all_are_counted() {
    let (mut w, re, rn) = shared("pk-rate", 7150);
    let (mut e, mut n) = (PairLink::new(&S, true), PairLink::new(&S, false));
    e.send(&re, T0, &mut w.m.rng).unwrap();
    for i in 0..10 {
        let f = n.send(&rn, T0, &mut w.t.rng).unwrap().encode();
        assert_eq!(e.receive(&re, &f, T0).unwrap().is_some(), i < 4, "frame {i}");
        assert_eq!(e.proven().is_some(), i < 4, "frame {i}");
    }
    let f = n.send(&rn, T0, &mut w.t.rng).unwrap().encode();
    assert!(e.receive(&re, &f, T0 + 1_000).unwrap().is_some(), "number 10, a second later");
    assert!(e.proven().is_some());
}

/// Both ends have to hold a slot for each other: without one in this end's newest frame a link is
/// not proven, though the other end's fits.
#[test]
fn a_link_is_proven_only_when_this_ends_newest_frame_had_a_slot_too() {
    let (mut w, re, rn) = shared("pk-both", 7160);
    let (mut e, mut n) = (PairLink::new(&S, true), PairLink::new(&S, false));
    let f = n.send(&rn, T0, &mut w.t.rng).unwrap().encode();
    assert!(e.receive(&re, &f, T0).unwrap().is_some());
    assert_eq!(e.proven(), None, "nothing sent yet");
    e.send(&re, T0, &mut w.m.rng).unwrap();
    assert!(e.proven().is_some());
    e.send(&PairRing::none(&mut w.m.rng), T0, &mut w.m.rng).unwrap();
    assert_eq!(e.proven(), None);
}

/// The frames' times are the clock's alone: the first at once, then one every 15 minutes, whatever
/// the device holds or hears.
#[test]
fn a_frame_is_due_at_once_and_then_every_fifteen_minutes() {
    let (mut w, re, rn) = shared("pk-due", 7170);
    let none = PairRing::none(&mut w.m.rng);
    for ring in [&re, &none] {
        let (mut l, mut n) = (PairLink::new(&S, true), PairLink::new(&S, false));
        assert!(l.due(T0));
        l.send(ring, T0, &mut w.m.rng).unwrap();
        let f = n.send(&rn, T0, &mut w.t.rng).unwrap().encode();
        l.receive(ring, &f, T0).unwrap();
        assert!(!l.due(T0) && !l.due(T0 + 15 * 60_000 - 1) && l.due(T0 + 15 * 60_000));
        assert!(l.due(T0 - DAY), "a clock set back holds no frame up");
    }
}

/// A contact, or anybody else, sees eight slots that fit nothing it knows and never come again,
/// also from a device with seven own others.
#[test]
fn a_contact_sees_only_random_slots() {
    let (mut w, re, _) = shared("pk-contact-sees", 7180);
    let mut b = Node::new("pk-sees-b", 7190);
    let theirs = PairRing::load(&b.store, &b.account, &mut b.rng).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for s in 0..32u8 {
        let (mut e, mut c) = (PairLink::new(&[s; 32], true), PairLink::new(&[s; 32], false));
        for i in 0..4 {
            let f = e.send(&re, T0, &mut w.m.rng).unwrap();
            assert!(f.slots.iter().all(|x| seen.insert(*x)), "no slot comes twice");
            assert!(c.receive(&theirs, &f.encode(), T0 + i * 1_000).unwrap().is_none());
            assert_eq!(c.proven(), None);
        }
    }
}

#[test]
fn a_repeated_message_is_the_same_message() {
    let m = PairKeyMsg::Give { made_ms: 5, key: SecretKey32::from_bytes([3; 32]) };
    assert_eq!(copy(&m).encode().unwrap(), m.encode().unwrap());
}
