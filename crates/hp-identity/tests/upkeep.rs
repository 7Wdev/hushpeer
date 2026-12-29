//! The upkeep the app never ran (Stand-in, issue #1, after step 5): an expired invite is refused
//! by `process_request` itself, and a prekey deadline set under a clock that ran fast gives the
//! old key its full grace from the moment the clock is right again (M1a §5.4, §6.2).

mod common;

use common::*;
use hp_crypto::test_rng::TestRng;
use hp_identity::account::{self, InviteOptions, RequestOutcome};
use hp_wire::InviteKind;

const DAY: u64 = 86_400_000;
const MIN: u64 = 60_000;

#[test]
fn an_expired_single_use_invite_is_refused_without_its_tick() {
    let mut inv = Node::new("up-su", 401);
    let (_, link, bundle) = invite(&mut inv, InviteKind::SingleUse, None);
    let r = Node::new("up-su-r", 402);
    let mut rng = TestRng::seeded(403);
    let q = make_request(&link, &bundle, &Req::from_node(&r, "R"), &mut rng);
    let mut op = StubOpener { opened: 0 };
    // `invite_tick` never ran: the row still says open
    let (out, _) = account::process_request(&mut inv.store, &inv.account, &q, &mut op, T0 + 7 * DAY + MIN, &mut inv.rng).unwrap();
    assert!(matches!(out, RequestOutcome::Dropped(_)), "{out:?}");
    assert_eq!(op.opened, 0, "the setup of an expired invite is not even opened");
    assert_eq!(account::contact_state(&inv.store, &r.account.account_id).unwrap(), None);
}

#[test]
fn an_expired_reusable_invite_is_refused_without_its_tick() {
    let mut inv = Node::new("up-ru", 404);
    let expiry_min = (T0 / MIN + 60) as u32;
    let (id, link) = account::create_invite(&mut inv.store, &inv.account, InviteKind::Reusable, InviteOptions { expiry_min, ..Default::default() }, T0, &mut inv.rng).unwrap();
    let bundle = account::invite_bundle_sealed(&inv.store, id).unwrap();
    let r = Node::new("up-ru-r", 405);
    let mut rng = TestRng::seeded(406);
    let mut op = StubOpener { opened: 0 };
    let q = make_request(&link, &bundle, &Req::from_node(&r, "R"), &mut rng);
    let (out, _) = account::process_request(&mut inv.store, &inv.account, &q, &mut op, T0 + 61 * MIN, &mut inv.rng).unwrap();
    assert!(matches!(out, RequestOutcome::Dropped(_)), "{out:?}");
    assert_eq!(op.opened, 0);
    // before its expiry the same link works
    let q = make_request(&link, &bundle, &Req::from_node(&r, "R"), &mut rng);
    let (out, _) = account::process_request(&mut inv.store, &inv.account, &q, &mut op, T0 + 59 * MIN, &mut inv.rng).unwrap();
    assert!(matches!(out, RequestOutcome::Stored { .. }), "{out:?}");
}

#[test]
fn a_superseded_prekey_keeps_its_full_grace_after_a_fast_clock() {
    let mut a = Node::new("up-spk", 407);
    let wrong = T0 + 365 * DAY;
    // the clock runs a year fast: SPK 1 is superseded with a deadline a year ahead
    assert!(account::spk_tick(&mut a.store, &a.account, wrong, &mut a.rng).unwrap().is_some());
    // the clock is right again: contacts refused SPK 2 as from the future and still use SPK 1
    let now = T0 + DAY;
    account::spk_tick(&mut a.store, &a.account, now, &mut a.rng).unwrap();
    assert!(account::own_spk_secret(&a.store, 1).unwrap().is_some(), "SPK 1 is not deleted at once");
    account::spk_tick(&mut a.store, &a.account, now + 7 * DAY - 1000, &mut a.rng).unwrap();
    assert!(account::own_spk_secret(&a.store, 1).unwrap().is_some(), "SPK 1 keeps its full grace from now");
    account::spk_tick(&mut a.store, &a.account, now + 7 * DAY, &mut a.rng).unwrap();
    assert!(account::own_spk_secret(&a.store, 1).unwrap().is_none(), "and goes when that grace ends, not a year later");
}

fn held(n: &Node, invite_id: i64, prekey_id: u32) -> bool {
    n.store.conn().query_row("SELECT count(*) FROM invite_prekey WHERE invite_id = ?1 AND prekey_id = ?2", (invite_id, prekey_id), |r| r.get::<_, i64>(0)).unwrap() == 1
}

#[test]
fn a_superseded_invite_prekey_keeps_its_full_grace_after_a_fast_clock() {
    let mut inv = Node::new("up-ipk", 408);
    let (id, _, _) = invite(&mut inv, InviteKind::Reusable, None);
    let wrong = T0 + 365 * DAY;
    account::invite_tick(&mut inv.store, &inv.account, wrong, &mut inv.rng).unwrap();
    assert!(held(&inv, id, 1) && held(&inv, id, 2), "rotated under the fast clock");
    let now = T0 + DAY;
    account::invite_tick(&mut inv.store, &inv.account, now, &mut inv.rng).unwrap();
    assert!(held(&inv, id, 1), "prekey 1 is not deleted at once");
    account::invite_tick(&mut inv.store, &inv.account, now + 7 * DAY - 1000, &mut inv.rng).unwrap();
    assert!(held(&inv, id, 1), "prekey 1 keeps its full grace from now");
    account::invite_tick(&mut inv.store, &inv.account, now + 7 * DAY, &mut inv.rng).unwrap();
    assert!(!held(&inv, id, 1), "and goes when that grace ends, not a year later");
}

/// A reusable link past its expiry behaves like a revocation (reviewer): its access key goes with
/// its seed and bundle.
#[test]
fn an_expired_reusable_link_wipes_its_access_key() {
    let mut a = Node::new("up-acc", 431);
    let opts = InviteOptions { expiry_min: ((T0 + DAY) / 60_000) as u32, access_word: Some("otter"), label: None };
    let (id, _) = account::create_invite(&mut a.store, &a.account, InviteKind::Reusable, opts, T0, &mut a.rng).unwrap();
    let key = |a: &Node| -> Option<Vec<u8>> { a.store.conn().query_row("SELECT access_key_sealed FROM invite WHERE invite_id = ?1", [id], |r| r.get(0)).unwrap() };
    assert!(key(&a).is_some());
    account::invite_tick(&mut a.store, &a.account, T0 + 2 * DAY, &mut a.rng).unwrap();
    assert_eq!(key(&a), None, "the expired link still holds its access key");
}

fn seen(n: &Node) -> Vec<u8> {
    let mut st = n.store.conn().prepare("SELECT setup_id FROM seen_setup ORDER BY setup_id").unwrap();
    st.query_map([], |r| r.get::<_, Vec<u8>>(0)).unwrap().map(|v| v.unwrap()[0]).collect()
}

/// M1b C3: a `seen_setup` row lasts until the prekey its setup named is deleted, plus
/// `PREKEY_FUTURE_SKEW`, and then goes (it had lasted for ever). A setup accepted before a
/// rotation named the superseded prekey or the one before it; one accepted after it may name the
/// new prekey, so it lasts until that one is deleted.
#[test]
fn a_seen_setup_goes_with_the_prekey_it_named() {
    let mut a = Node::new("up-seen", 408);
    let skew = hp_wire::consts::PREKEY_FUTURE_SKEW.as_millis() as u64;
    let add = |n: &Node, id: u8| {
        n.store.conn().execute("INSERT INTO seen_setup (setup_id, until_ms) VALUES (?1, 0)", [&[id; 16][..]]).unwrap();
    };
    add(&a, 1);
    assert!(account::spk_tick(&mut a.store, &a.account, T0 + DAY, &mut a.rng).unwrap().is_none());
    assert_eq!(seen(&a), vec![1], "nothing goes while its prekey is current");
    let rot = T0 + 8 * DAY;
    assert!(account::spk_tick(&mut a.store, &a.account, rot, &mut a.rng).unwrap().is_some(), "SPK 1 superseded");
    add(&a, 2);
    // SPK 1 is deleted at the end of its grace (and SPK 2 is superseded in the same run)
    assert!(account::spk_tick(&mut a.store, &a.account, rot + 7 * DAY, &mut a.rng).unwrap().is_some());
    assert!(account::own_spk_secret(&a.store, 1).unwrap().is_none());
    assert_eq!(seen(&a), vec![1, 2], "the row outlives its prekey by the skew");
    account::spk_tick(&mut a.store, &a.account, rot + 7 * DAY + skew - 1, &mut a.rng).unwrap();
    assert_eq!(seen(&a), vec![1, 2]);
    account::spk_tick(&mut a.store, &a.account, rot + 7 * DAY + skew, &mut a.rng).unwrap();
    assert_eq!(seen(&a), vec![2], "the setup that named SPK 1 is forgotten; one that may name SPK 2 is kept");
    account::spk_tick(&mut a.store, &a.account, rot + 14 * DAY + skew, &mut a.rng).unwrap();
    assert!(account::own_spk_secret(&a.store, 2).unwrap().is_none());
    assert_eq!(seen(&a), Vec::<u8>::new());
}

/// Stand-in's review of 6a, point 1: after a clock that ran slow, the rotation that gives the
/// prekey contacts still use its full grace keeps the `seen_setup` rows that may name it as long.
/// Under the slow clock SPK 2 was made and the rows of setups that named SPK 1 got a deadline a
/// year back; once the clock is right, SPK 1 opens setups for its full grace, so a replayed setup
/// naming it must still be known as seen.
#[test]
fn a_slow_clock_does_not_forget_the_setups_of_the_prekey_contacts_use() {
    let mut a = Node::new("up-seen-slow", 433);
    let skew = hp_wire::consts::PREKEY_FUTURE_SKEW.as_millis() as u64;
    a.store.conn().execute("INSERT INTO seen_setup (setup_id, until_ms) VALUES (?1, 0)", [&[1u8; 16][..]]).unwrap();
    // the clock runs a year slow: SPK 2 is made under it, dated before SPK 1
    assert!(account::spk_tick(&mut a.store, &a.account, T0 - 365 * DAY, &mut a.rng).unwrap().is_some());
    // the clock is right again: contacts ignored SPK 2 and still use SPK 1, which gets its full
    // grace from now
    let now = T0 + DAY;
    assert!(account::spk_tick(&mut a.store, &a.account, now, &mut a.rng).unwrap().is_some());
    assert!(account::own_spk_secret(&a.store, 1).unwrap().is_some());
    assert_eq!(seen(&a), vec![1], "the setup that named SPK 1 is forgotten while SPK 1 still opens setups");
    account::spk_tick(&mut a.store, &a.account, now + 7 * DAY + skew - 1, &mut a.rng).unwrap();
    assert!(account::own_spk_secret(&a.store, 1).unwrap().is_none(), "SPK 1 went at the end of its grace");
    assert_eq!(seen(&a), vec![1], "the row outlives SPK 1 by the skew");
    account::spk_tick(&mut a.store, &a.account, now + 7 * DAY + skew, &mut a.rng).unwrap();
    assert_eq!(seen(&a), Vec::<u8>::new());
}

/// The same for a reusable link's prekey after a clock that ran slow (Stand-in's review of the
/// upkeep, B2): the prekey made under the slow clock is dated before prekey 1, so joiners keep
/// prekey 1, and it gets its full grace from the rotation after the clock is right again.
#[test]
fn a_slow_clock_does_not_delete_the_invite_prekey_joiners_use() {
    let mut inv = Node::new("up-ipk-slow", 432);
    let (id, _, _) = invite(&mut inv, InviteKind::Reusable, None);
    account::invite_tick(&mut inv.store, &inv.account, T0 - 365 * DAY, &mut inv.rng).unwrap();
    assert!(held(&inv, id, 1) && held(&inv, id, 2), "rotated under the slow clock");
    let now = T0 + DAY;
    account::invite_tick(&mut inv.store, &inv.account, now, &mut inv.rng).unwrap();
    assert!(held(&inv, id, 1), "the prekey joiners still use is gone once the clock is right");
    account::invite_tick(&mut inv.store, &inv.account, now + 7 * DAY - 1000, &mut inv.rng).unwrap();
    assert!(held(&inv, id, 1), "prekey 1 keeps its full grace from now");
    account::invite_tick(&mut inv.store, &inv.account, now + 7 * DAY, &mut inv.rng).unwrap();
    assert!(!held(&inv, id, 1), "and goes when that grace ends");
}

/// M1b §6.7: a bundle that waited at a mailbox goes under the set its writer had, up to 30 days ago. For
/// each day the device keeps the finished keys of that day's own tags, and nothing more: 74 rows at
/// most for a set, each gone 31 days after its day. A day that has no row can't be computed again.
#[test]
fn the_tags_of_a_replaced_set_stay_for_31_days_each() {
    use hp_crypto::{tag, CoverKind, TagKind};
    use hp_identity::covers;
    let mut a = Node::new("up-covers", 409);
    let own = |a: &Node| hp_crypto::SecretBytes::from_array(*account::own_aks(&a.store, &a.account).unwrap().tag_key.expose_secret());
    let old = own(&a);
    let day = 86_400_000u64;
    assert!(!covers::keep_old(&mut a.store, &a.account, T0, &mut a.rng).unwrap() && covers::old_tags(&a.store).unwrap().is_empty(), "no set was replaced");
    account::block(&mut a.store, &[9; 32], 1, T0).unwrap();
    assert!(account::rotation_tick(&mut a.store, &a.account, T0, &mut a.rng).unwrap().is_some());
    assert_ne!(own(&a).expose_secret(), old.expose_secret());
    assert!(covers::keep_old(&mut a.store, &a.account, T0, &mut a.rng).unwrap());
    let today = T0 / day;
    let rows = covers::old_tags(&a.store).unwrap();
    // 31 days back, today, the 3 more on which they are listened on, and one for a clock ahead
    let days: std::collections::BTreeSet<u64> = rows.iter().map(|r| r.epoch).collect();
    assert_eq!((days.first(), days.last(), rows.len()), (Some(&(today - 31)), Some(&(today + 4)), 2 * 36));
    let me = a.account.device.device_id;
    let tags = [[1; 8], [2; 8], [3; 8], [4; 8], [5; 8]];
    for r in &rows {
        let (t, want) = match r.kind {
            CoverKind::Device => (tag(&old, TagKind::Device(&me), r.epoch), hp_crypto::CoverKey::device(&old, &me, r.epoch)),
            _ => (tag(&old, TagKind::Account, r.epoch), hp_crypto::CoverKey::account(&old, r.epoch)),
        };
        assert_eq!(r.tag, t);
        assert_eq!(r.key.cover(&tags, &[7; 400]), want.cover(&tags, &[7; 400]));
    }
    assert!(!covers::keep_old(&mut a.store, &a.account, T0, &mut a.rng).unwrap(), "once");
    // the set itself goes with its listening; the rows go one day after the other
    for d in 1..=40 {
        let now = T0 + d * day;
        account::rotation_tick(&mut a.store, &a.account, now, &mut a.rng).unwrap();
        covers::keep_old(&mut a.store, &a.account, now, &mut a.rng).unwrap();
        let left: Vec<u64> = covers::old_tags(&a.store).unwrap().iter().map(|r| r.epoch).collect();
        assert!(left.iter().all(|e| (today + d).saturating_sub(31) <= *e && *e <= today + 4), "day {d}");
        assert_eq!(left.len() as u64, 2 * 36u64.saturating_sub(d), "day {d}");
    }
    assert!(covers::old_tags(&a.store).unwrap().is_empty());
}

/// A stop right after the change, and the device is off until long after the old set's listening: the
/// upkeep that deletes the set writes its rows first.
#[test]
fn the_rows_of_an_old_set_are_written_before_it_goes() {
    let mut a = Node::new("up-covers-off", 410);
    account::block(&mut a.store, &[9; 32], 1, T0).unwrap();
    assert!(account::rotation_tick(&mut a.store, &a.account, T0, &mut a.rng).unwrap().is_some());
    assert!(hp_identity::covers::old_tags(&a.store).unwrap().is_empty(), "control: a stop came before the rows");
    account::rotation_tick(&mut a.store, &a.account, T0 + 10 * DAY, &mut a.rng).unwrap();
    let days: std::collections::BTreeSet<u64> = hp_identity::covers::old_tags(&a.store).unwrap().iter().map(|r| r.epoch).collect();
    assert_eq!((days.first(), days.last()), (Some(&(T0 / DAY - 21)), Some(&(T0 / DAY + 4))));
}
