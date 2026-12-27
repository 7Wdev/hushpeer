//! M5a §7.7, orch's ruling on issue #1 (8005355588, point 3): a contact's mailbox ask, answer and
//! release, and what they make this account send, over a stop at each point. And what waits of a
//! contact that is blocked or removed.

use super::*;
use hp_identity::mailbox_store::{self, ChoiceMemory};
use hp_identity::syncstore::{self, OwnDevices};
use hp_wire::sync::{MailboxAnswer, MailboxAsk, MailboxRelease};
use hp_wire::{SecretKey32, WireError};

/// A contact with no session, for the choice.
pub(super) const D: [u8; 32] = [0xD0; 32];
pub(super) const NOW: u64 = T0 + 60_000;
const SLOT: u8 = 0;

pub(super) fn ask(k: u8) -> Vec<u8> {
    MailboxAsk { slot: SLOT, key: SecretKey32::from_bytes([k; 32]), quota: 1 << 20 }.encode().unwrap().to_vec()
}

pub(super) fn answer(accept: bool) -> Result<Vec<u8>, WireError> {
    Ok(MailboxAnswer { slot: SLOT, accept }.encode()?.to_vec())
}

pub(super) fn release() -> Vec<u8> {
    MailboxRelease { slot: SLOT }.encode().unwrap().to_vec()
}

/// Mailbox object `ct` of C is in E's next commit.
pub(super) fn comes(eng: &mut Engine, w: &World, ct: u8, sent_ms: u64, object: &[u8]) {
    let live = eng.live.as_mut().unwrap();
    live.identity.push(IdOp::Mailbox(w.cid, ct, sent_ms, zeroize::Zeroizing::new(object.to_vec())));
    live.dirty = true;
    eng.commit_and_release();
}

/// The mailbox objects for C in E's outbox, as C's device reads them.
pub(super) fn told(w: &mut World, eng: &Engine) -> Vec<(u8, Vec<u8>)> {
    let mut st = store(eng).conn().prepare("SELECT envelope FROM outbox WHERE to_account = ?1 ORDER BY out_id").unwrap();
    let rows: Vec<Vec<u8>> = st.query_map([&w.cid[..]], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
    let dev = w.dev_c.as_mut().unwrap();
    let mut out = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        for e in dev.deliver(50_000 + i as u64, r, NOW, &mut TestRng::seeded(77)) {
            if let SEv::Control { ctype, payload, .. } = e {
                out.push((ctype, payload.0.to_vec()));
            }
        }
    }
    out
}

/// Whether E serves C, and since which ask.
pub(super) fn serves(s: &Store, c: &[u8; 32]) -> Option<(bool, u64)> {
    mailbox_store::duty_row(s.conn(), s.sealer(), c).unwrap().map(|d| (d.state == mailbox_store::SERVING, d.accepted_ms))
}

/// The own mailboxes: the account and whether it has accepted.
pub(super) fn mailboxes(s: &Store) -> Vec<([u8; 32], bool)> {
    account::current_mailboxes(s).unwrap().iter().map(|m| (m.account_id, m.active)).collect()
}

/// E asked C to be its mailbox.
pub(super) fn asked(eng: &mut Engine, w: &World) {
    let live = eng.live.as_mut().unwrap();
    mailbox_store::record_seen(&mut live.store, &w.cid, NOW, true).unwrap();
    let (hk, own) = (syncstore::hash_key(&live.store).unwrap().unwrap(), OwnDevices::load(&live.store, &live.account).unwrap());
    let out = mailbox_store::choose_now(&mut live.store, &hk, &own, &mut ChoiceMemory::default(), NOW, &mut *eng.plat.rng).unwrap();
    assert_eq!(out.asks.iter().map(|(a, k)| (*a, k.slot)).collect::<Vec<_>>(), vec![(w.cid, SLOT)]);
}

/// D is a contact too, and was seen, so it takes the slot when C has no room.
pub(super) fn another(eng: &mut Engine) {
    let live = eng.live.as_mut().unwrap();
    let set = account::own_aks(&live.store, &live.account).unwrap();
    account::add_contact(&mut live.store, &D, "D", &set, T0, &mut *eng.plat.rng).unwrap();
    mailbox_store::record_seen(&mut live.store, &D, NOW, true).unwrap();
}

/// `prepare` in one run of E; in the next one object `ct` of C comes, and E stops at `crash` (or
/// after the commit that writes what the object made it send). After two more starts: what C is
/// told, and `state`.
#[allow(clippy::type_complexity)]
fn over<T>(name: &str, crash: Option<CrashAt>, prepare: impl Fn(&mut Engine, &World), ct: u8, object: &[u8], state: impl Fn(&Store, &World) -> T) -> (Vec<(u8, Vec<u8>)>, T) {
    let (mut w, vault) = world(name, 390);
    let (mut eng, rt) = start(&w.dirs[0], vault, NOW, 1, None);
    prepare(&mut eng, &w);
    eng.commit_and_release();
    assert_eq!(waiting(store(&eng)), 0);
    let vault = kill(eng, rt);
    let (mut eng, rt) = start(&w.dirs[0], vault, NOW, 2, crash);
    // (its clock is an hour ahead: the send time counts as now, also when it is applied later)
    comes(&mut eng, &w, ct, NOW + 3_600_000, object);
    assert_eq!(eng.crashed, crash.is_some(), "{name}");
    if crash.is_none() {
        eng.commit_and_release();
        assert_eq!(waiting(store(&eng)), 0, "{name}: control");
    }
    let mut vault = kill(eng, rt);
    for (i, seed) in [3, 4].into_iter().enumerate() {
        let (mut eng, rt) = start(&w.dirs[0], vault, NOW + 1_000 * (i as u64 + 1), seed, None);
        eng.commit_and_release();
        assert_eq!(waiting(store(&eng)), 0, "{name}: start {i}");
        vault = kill(eng, rt);
    }
    let (eng, rt) = start(&w.dirs[0], vault, NOW + 5_000, 5, None);
    let out = (told(&mut w, &eng), state(store(&eng), &w));
    drop(kill(eng, rt));
    w.cleanup();
    out
}

/// The same with no stop, with one before the object is applied, and with one right after it.
fn same_over_every_stop<T: PartialEq + std::fmt::Debug>(name: &str, prepare: impl Fn(&mut Engine, &World), ct: u8, object: &[u8], state: impl Fn(&Store, &World) -> T) -> (Vec<(u8, Vec<u8>)>, T) {
    let control = over(&format!("{name}-0"), None, &prepare, ct, object, &state);
    for (i, at) in [CrashAt::MainCommit(1), CrashAt::BeforeMailboxOp(1), CrashAt::AfterMailboxOp(1)].into_iter().enumerate() {
        assert_eq!(over(&format!("{name}-{}", i + 1), Some(at), &prepare, ct, object, &state), control, "{at:?}");
    }
    control
}

#[test]
fn an_ask_and_its_answer_survive_a_stop() {
    let (told, duty) = same_over_every_stop("idp-mb-ask", |_, _| (), ctype::MAILBOX_ASK, &ask(5), |s, w| serves(s, &w.cid));
    assert_eq!(told, vec![(ctype::MAILBOX_ANSWER, answer(true).unwrap())], "answered once");
    assert_eq!(duty, Some((true, NOW)));
}

#[test]
fn a_release_survives_a_stop() {
    let served = |eng: &mut Engine, w: &World| comes(eng, w, ctype::MAILBOX_ASK, NOW - 1, &ask(5));
    let (_, duty) = same_over_every_stop("idp-mb-rel", served, ctype::MAILBOX_RELEASE, &release(), |s, w| serves(s, &w.cid));
    assert_eq!(duty, Some((false, NOW - 1)), "no longer served");
}

#[test]
fn an_accept_survives_a_stop() {
    let (_, own) = same_over_every_stop("idp-mb-acc", asked, ctype::MAILBOX_ANSWER, &answer(true).unwrap(), |s, w| mailboxes(s) == vec![(w.cid, true)]);
    assert!(own, "C is a mailbox");
}

/// C has no room: the slot goes to D, and C gets its release, once.
#[test]
fn a_full_and_the_new_choice_survive_a_stop() {
    let prepare = |eng: &mut Engine, w: &World| {
        asked(eng, w);
        another(eng);
    };
    let (told, own) = same_over_every_stop("idp-mb-full", prepare, ctype::MAILBOX_ANSWER, &answer(false).unwrap(), |s, _| mailboxes(s));
    assert_eq!(told, vec![(ctype::MAILBOX_RELEASE, release())]);
    assert_eq!(own, vec![(D, false)], "D is asked");
    // and D its ask, which waits with the release until the commit that writes both
    let (w, vault) = world("idp-mb-owed", 391);
    let (mut eng, rt) = start(&w.dirs[0], vault, NOW, 1, Some(CrashAt::AfterMailboxOp(1)));
    prepare(&mut eng, &w);
    comes(&mut eng, &w, ctype::MAILBOX_ANSWER, NOW, &answer(false).unwrap());
    let mut owed: Vec<(Vec<u8>, i64)> = rows(store(&eng)).into_iter().map(|r| (r.1, r.2)).collect();
    owed.sort();
    let mut expect = vec![(w.cid.to_vec(), i64::from(ctype::MAILBOX_RELEASE)), (D.to_vec(), i64::from(ctype::MAILBOX_ASK))];
    expect.sort();
    assert_eq!(owed, expect);
    // sealed at rest: an ask carries the mailbox key
    for (_, _, _, _, sealed) in rows(store(&eng)) {
        assert!(!sealed.windows(32).any(|x| x == [5; 32]));
    }
    drop(kill(eng, rt));
    w.cleanup();
}

/// What was owed before a stop says nothing that is no longer so: here C released E, asked again
/// or lost its slot since.
#[test]
fn a_mailbox_object_owed_before_a_stop_is_not_sent_against_what_stands_now() {
    let conn = |s: &Store, q: &str| {
        s.conn().execute(q, []).unwrap();
    };
    type Case = (&'static str, bool, u8, Vec<u8>, &'static str, usize);
    let cases: [Case; 7] = [
        ("accept", false, ctype::MAILBOX_ASK, ask(5), "", 1),
        ("accept, released", false, ctype::MAILBOX_ASK, ask(5), "UPDATE mailbox_duty SET state = 2", 0),
        ("accept, in another slot", false, ctype::MAILBOX_ASK, ask(5), "UPDATE mailbox_duty SET slot = 3", 0),
        ("accept, no contact", false, ctype::MAILBOX_ASK, ask(5), "DELETE FROM contact", 0),
        ("release", true, ctype::MAILBOX_ANSWER, answer(false).unwrap(), "", 1),
        ("release, asked again", true, ctype::MAILBOX_ANSWER, answer(false).unwrap(), "UPDATE mailbox_own SET account_id = (SELECT account_id FROM contact WHERE display_name = 'C')", 0),
        ("release, blocked", true, ctype::MAILBOX_ANSWER, answer(false).unwrap(), "INSERT INTO blocklist (account_id, blocked_ms, source) SELECT account_id, 1, 1 FROM contact WHERE display_name = 'C'", 0),
    ];
    for (i, (what, owner, ct, object, since, n)) in cases.into_iter().enumerate() {
        let (w, vault) = world(&format!("idp-mb-late{i}"), 392);
        let (mut eng, rt) = start(&w.dirs[0], vault, NOW, 1, Some(CrashAt::AfterMailboxOp(1)));
        if owner {
            asked(&mut eng, &w);
            another(&mut eng);
        }
        comes(&mut eng, &w, ct, NOW, &object);
        assert!(eng.crashed);
        if !since.is_empty() {
            conn(store(&eng), since);
        }
        let vault = kill(eng, rt);
        let (mut eng, rt) = start(&w.dirs[0], vault, NOW + 1_000, 2, None);
        eng.commit_and_release();
        assert_eq!((out_to(store(&eng), &w.cid) > 0, waiting(store(&eng))), (n > 0, 0), "{what}");
        drop(kill(eng, rt));
        w.cleanup();
    }
}

/// An ask whose op failed, and whose row could not even be deleted then, waits when C's release
/// comes: the release ends it, or the next start would serve C again.
#[test]
fn an_older_mailbox_object_that_still_waits_ends_with_a_newer_one() {
    let (w, vault) = world("idp-mb-old", 393);
    let (mut eng, rt) = start(&w.dirs[0], vault, NOW, 1, Some(CrashAt::BeforeMailboxOp(1)));
    comes(&mut eng, &w, ctype::MAILBOX_ASK, NOW, &ask(5));
    let old = rows(store(&eng)).remove(0);
    let vault = kill(eng, rt);
    let (mut eng, rt) = start(&w.dirs[0], vault, NOW + 1_000, 2, None);
    eng.commit_and_release();
    assert_eq!(serves(store(&eng), &w.cid), Some((true, NOW)));
    store(&eng).conn().execute("INSERT INTO identity_pending (id, op, peer, ctype, payload_sealed) VALUES (?1, 4, ?2, ?3, ?4)", params![old.0, old.1, old.2, old.4]).unwrap();
    comes(&mut eng, &w, ctype::MAILBOX_RELEASE, NOW + 1_000, &release());
    assert_eq!((serves(store(&eng), &w.cid), waiting(store(&eng))), (Some((false, NOW)), 0));
    let vault = kill(eng, rt);
    let (eng, rt) = start(&w.dirs[0], vault, NOW + 2_000, 3, None);
    assert_eq!(serves(store(&eng), &w.cid), Some((false, NOW)), "not served again");
    drop(kill(eng, rt));
    w.cleanup();
}

/// C's new address key set and manifest wait for their ops when C is blocked or removed: neither
/// the next start nor the running app makes it a contact again.
#[test]
fn what_waits_of_a_blocked_or_removed_contact_brings_nothing_back() {
    let held = |s: &Store, c: &[u8; 32]| -> i64 { s.conn().query_row("SELECT (SELECT count(*) FROM contact WHERE account_id = ?1) + (SELECT count(*) FROM address_key_set WHERE account_id = ?1)", [&c[..]], |r| r.get(0)).unwrap() };
    for (i, (blocks, stops)) in [(true, true), (false, true), (true, false), (false, false)].into_iter().enumerate() {
        let what = format!("blocked {blocks}, stopped {stops}");
        let (w, vault) = world(&format!("idp-gone{i}"), 394);
        let (mut eng, mut rt) = start(&w.dirs[0], vault, NOW, 1, stops.then_some(CrashAt::BeforeIdentityOp(1)));
        let gone = |eng: &mut Engine| {
            let live = eng.live.as_mut().unwrap();
            let rng = &mut *eng.plat.rng;
            if blocks {
                syncstore::block_with_op(&mut live.store, live.repair.key(), &live.account, &w.cid, 1, NOW, rng).unwrap();
            } else {
                syncstore::remove_contact_with_op(&mut live.store, &live.account, &w.cid, NOW, rng).unwrap();
            }
        };
        if stops {
            to_e(&mut eng, &w.evs, NOW);
            assert_eq!(waiting(store(&eng)), 3, "{what}: control");
            gone(&mut eng);
            assert_eq!(waiting(store(&eng)), 0, "{what}: the rows go with the contact");
            let vault = kill(eng, rt);
            (eng, rt) = start(&w.dirs[0], vault, NOW + 1_000, 2, None);
        } else {
            // they were read, and the contact goes before the commit that would write them
            let live = eng.live.as_mut().unwrap();
            for (ct, p) in [ctype::MANIFEST, ctype::PREKEY, ctype::ADDRESS_KEY_SET].into_iter().zip(&w.payloads) {
                live.identity.push(IdOp::Control(w.cid, ct, zeroize::Zeroizing::new(p.clone()), Some(w.c1)));
            }
            live.dirty = true;
            gone(&mut eng);
            eng.commit_and_release();
        }
        assert_eq!((waiting(store(&eng)), held(store(&eng), &w.cid)), (0, 0), "{what}");
        drop(kill(eng, rt));
        w.cleanup();
    }
}
