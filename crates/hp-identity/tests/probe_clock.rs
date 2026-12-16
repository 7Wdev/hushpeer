//! Stand-in's probes: a device clock that once ran a year fast and is right again.
mod common;
use common::*;
use hp_identity::account;
use hp_identity::backup::{post_action, LastPost, PostAction};
use hp_identity::mailbox::Presence;

const DAY: u64 = 86_400_000;

#[test]
fn q5_the_prekey_still_rotates() {
    let mut a = Node::new("q5-a", 311);
    let wrong = T0 + 365 * DAY;
    assert!(account::spk_tick(&mut a.store, &a.account, wrong, &mut a.rng).unwrap().is_some());
    let r = account::spk_tick(&mut a.store, &a.account, T0 + 60 * DAY, &mut a.rng).unwrap();
    assert!(r.is_some(), "60 days later the prekey dated a year ahead is still the newest one");
}

#[test]
fn q6_the_presence_ring_recovers() {
    let h = T0 / 3_600_000;
    let mut mine = Presence::new(h);
    // another own device with a fast clock shares its ring once
    let mut fast = Presence::new(h + 24 * 365);
    fast.seen(h + 24 * 365, true);
    mine.merge(&fast);
    for i in 1..=336 {
        // the driver brings the ring to the clock before it records (`seen` takes an event's hour)
        mine.at(h + i);
        mine.seen(h + i, true);
    }
    assert!(mine.uptime() > 900, "a contact seen every hour for 14 days scores {} of 1000", mine.uptime());
}

#[test]
fn q7_the_backup_is_posted_again() {
    let wrong = T0 + 365 * DAY;
    let last = LastPost { full_ms: wrong, week: hp_identity::backup::week_of(wrong) };
    let a = post_action(Some(last), true, T0 + 60 * DAY);
    assert!(matches!(a, PostAction::Full), "60 days later a changed backup still waits: {a:?}");
}
