//! M6 §7.4: which tags the filter for somebody nearby has. E has a LAN link and one over the
//! internet to somebody who knows the tags.

use super::backup_tests::{pair, Node, Pair};
use super::*;
use hp_crypto::test_rng::TestRng;
use hp_identity::account::InviteOptions;
use hp_link::LinkKind;
use hp_platform::InMemoryVault;
use std::sync::atomic::Ordering;

const MIN: u64 = 60_000;
const LAN: u64 = 5;
const NET: u64 = 6;

/// E, on both links.
fn both(name: &str, seed: u64) -> Pair {
    let mut p = pair(name, seed);
    p.e.up(LAN, [0x71; 32], LinkKind::Lan);
    p.e.up(NET, [0x72; 32], LinkKind::Internet);
    p
}

/// `ms` later, and a tick then.
fn later(p: &mut Pair, ms: u64) -> u64 {
    let now = p.clock.0.fetch_add(ms, Ordering::Relaxed) + ms;
    p.e.e.tick(now);
    p.e.e.commit_and_release();
    now
}

/// Whether the filters for the neighbour and for the other one have `t`.
fn seen(p: &mut Pair, t: &[u8; 8]) -> (bool, bool) {
    let at = hp_route::router::tag_positions(t, p.clock.now_ms());
    let r = &p.e.live().router;
    (r.interest_on(LAN).contains(&at), r.interest_on(NET).contains(&at))
}

fn says(n: &mut Node, c: Command) -> Vec<Event> {
    while n.evr.try_recv().is_ok() {}
    n.e.input(EngineInput::Command(1, c));
    n.e.commit_and_release();
    std::iter::from_fn(|| n.evr.try_recv().ok()).filter(|e| matches!(e, Event::InviteCreated { .. } | Event::Error { .. })).collect()
}

fn makes(p: &mut Pair, reusable: bool) -> (i64, [u8; 8]) {
    let id = match &says(&mut p.e, Command::CreateInvite { reusable })[..] {
        [Event::InviteCreated { id, .. }] => *id,
        other => panic!("{other:?}"),
    };
    (id, account::invite_tags(&p.e.live().store, id).unwrap().0)
}

const BOTH: (bool, bool) = (true, true);
const FAR_ONE: (bool, bool) = (false, true);

/// Whoever has a link for many people sees by its tag that the owner is near only while the app
/// shows it, and 10 minutes after. A link for one person stays.
#[test]
fn whoever_has_a_link_sees_its_owner_nearby_only_while_it_is_shown() {
    let mut p = both("near-link", 940);
    let (one, t1) = makes(&mut p, false);
    let (id, t) = makes(&mut p, true);
    assert_eq!((seen(&mut p, &t), seen(&mut p, &t1)), (BOTH, BOTH), "just made, so shown");
    later(&mut p, 10 * MIN - 250);
    assert_eq!(seen(&mut p, &t), BOTH);
    later(&mut p, 250);
    assert_eq!((seen(&mut p, &t), seen(&mut p, &t1)), (FAR_ONE, BOTH));
    // to stop showing what isn't shown opens nothing
    assert_eq!(says(&mut p.e, Command::ShowInvite { id, on: false }), []);
    assert_eq!(seen(&mut p, &t), FAR_ONE);
    assert_eq!(says(&mut p.e, Command::ShowInvite { id, on: true }), []);
    assert_eq!(seen(&mut p, &t), BOTH);
    later(&mut p, 60 * MIN);
    assert_eq!(seen(&mut p, &t), BOTH, "for as long as it is shown");
    for _ in 0..2 {
        assert_eq!(says(&mut p.e, Command::ShowInvite { id, on: false }), []);
        assert_eq!(seen(&mut p, &t), BOTH);
        later(&mut p, 5 * MIN);
    }
    assert_eq!(seen(&mut p, &t), FAR_ONE, "10 minutes from the first word, not from the last");
    // a start: nothing is on the screen
    says(&mut p.e, Command::ShowInvite { id, on: true });
    p.e.e.live = None;
    p.e.e.open_existing().unwrap();
    p.e.up(LAN, [0x71; 32], LinkKind::Lan);
    p.e.up(NET, [0x72; 32], LinkKind::Internet);
    p.e.e.refresh_extra_tags();
    assert_eq!((seen(&mut p, &t), seen(&mut p, &t1)), (FAR_ONE, BOTH));
    // one that is over isn't shown
    says(&mut p.e, Command::RevokeInvite { id });
    for id in [id, 9_999] {
        assert!(matches!(&says(&mut p.e, Command::ShowInvite { id, on: true })[..], [Event::Error { kind: ErrorKind::NotFound, .. }]));
    }
    let _ = one;
}

/// A clock that was ahead when a link was shown doesn't keep it open.
#[test]
fn a_clock_set_back_does_not_keep_a_link_open() {
    let mut p = both("near-clock", 941);
    let day = 24 * 60 * MIN;
    later(&mut p, day);
    let (_, t) = makes(&mut p, true);
    p.clock.0.fetch_sub(day, Ordering::Relaxed);
    p.e.e.refresh_extra_tags();
    assert_eq!(seen(&mut p, &t), FAR_ONE);
}

/// Somebody blocked knows the tags of the set that the block replaced. They stay in the filters for
/// four days, but in none for somebody nearby.
#[test]
fn the_tags_of_a_replaced_set_are_in_no_filter_for_a_neighbour() {
    let mut p = both("near-old", 942);
    let old = p.e.live().router.own_set_tags();
    for t in &old {
        assert_eq!(seen(&mut p, t), BOTH, "the set that stands");
    }
    let m = p.m.key().0;
    assert_eq!(says(&mut p.e, Command::Block { conv: ConvId(conv_of(&m)) }), []);
    // the change may wait for its hour
    for _ in 0..2 {
        later(&mut p, 31 * MIN);
    }
    let new = p.e.live().router.own_set_tags();
    assert!(new.iter().all(|t| !old.contains(t)));
    for t in &old {
        assert_eq!(seen(&mut p, t), FAR_ONE);
    }
    for t in &new {
        assert_eq!(seen(&mut p, t), BOTH);
    }
}

/// The one who joins: the inviter's answer goes to a tag that everybody with the link can work out in
/// part. It is in the filter for neighbours for 10 minutes, and with a link for one person until the end.
#[test]
fn a_join_shows_its_tags_to_neighbours_for_ten_minutes() {
    for reusable in [true, false] {
        let mut p = both(&format!("near-join-{reusable}"), 943);
        let mut rng = TestRng::seeded(6);
        let dir = std::env::temp_dir().join(format!("hp-node-near-x-{reusable}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let now = p.clock.now_ms();
        let (mut s, a) = Account::create(&dir, &mut InMemoryVault::new(&mut rng), &mut hp_platform::NoAuth, &mut rng, now, "X").unwrap();
        let kind = if reusable { InviteKind::Reusable } else { InviteKind::SingleUse };
        let (iid, link) = account::create_invite(&mut s, &a, kind, InviteOptions::default(), now, &mut rng).unwrap();
        let lan = account::invite_tags(&s, iid).unwrap().1;
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(says(&mut p.e, Command::OpenInvite { link: link.to_link().unwrap() }), []);
        let joins = listened_joins(p.e.live().store.conn(), now).unwrap();
        let reply: [u8; 8] = joins[0].1.as_slice().try_into().unwrap();
        for t in [lan, reply] {
            assert_eq!(seen(&mut p, &t), BOTH, "reusable {reusable}");
        }
        later(&mut p, 10 * MIN);
        for t in [lan, reply] {
            assert_eq!(seen(&mut p, &t), if reusable { FAR_ONE } else { BOTH }, "reusable {reusable}");
        }
    }
}
