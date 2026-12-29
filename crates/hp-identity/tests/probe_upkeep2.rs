//! Stand-in's probes for `claude/upkeep`: a clock that ran slow, and a link that expires while
//! someone is still joining through it.
mod common;
use common::*;
use hp_crypto::test_rng::TestRng;
use hp_identity::account::{self, InviteOptions, RequestOutcome};
use hp_wire::InviteKind;

const DAY: u64 = 86_400_000;

#[test]
fn v1_a_slow_clock_does_not_delete_the_prekey_contacts_use() {
    let mut a = Node::new("v1", 501);
    let first: u32 = a.store.conn().query_row("SELECT max(spk_id) FROM own_spk", [], |r| r.get(0)).unwrap();
    // the device starts with an empty battery: its clock is a year behind. The prekey made now is
    // dated before `first`, so every contact ignores its record (M1a §5.4, step 6)
    account::spk_tick(&mut a.store, &a.account, T0 - 365 * DAY, &mut a.rng).unwrap();
    // a minute later the clock is right
    account::spk_tick(&mut a.store, &a.account, T0 + DAY, &mut a.rng).unwrap();
    assert!(account::own_spk_secret(&a.store, first).unwrap().is_some(), "the prekey every contact still uses is gone after a minute");
}

fn joiner_on_an_expiring_link(name: &str, seed: u64) -> (Node, i64, [u8; 16]) {
    let mut inv = Node::new(name, seed);
    let opts = InviteOptions { expiry_min: ((T0 + DAY) / 60_000) as u32, ..Default::default() };
    let (id, link) = account::create_invite(&mut inv.store, &inv.account, InviteKind::Reusable, opts, T0, &mut inv.rng).unwrap();
    let bundle = account::invite_bundle_sealed(&inv.store, id).unwrap();
    let r = Node::new(&format!("{name}-r"), seed + 1);
    let q = make_request(&link, &bundle, &Req::from_node(&r, "R"), &mut TestRng::seeded(seed + 2));
    let mut op = StubOpener { opened: 0 };
    let rid = match account::process_request(&mut inv.store, &inv.account, &q, &mut op, T0, &mut inv.rng).unwrap().0 {
        RequestOutcome::Stored { request_id, .. } => request_id,
        o => panic!("{o:?}"),
    };
    (inv, id, rid)
}

fn listens(n: &Node, id: i64) -> bool {
    account::open_invites(&n.store).unwrap().iter().any(|i| i.0 == id)
}

#[test]
fn v2_a_join_under_way_survives_the_links_expiry() {
    let (mut inv, id, rid) = joiner_on_an_expiring_link("v2", 511);
    // accepted an hour before the link expires; the joiner answers to the invite tag (M3 §15)
    account::accept_request(&mut inv.store, &rid, T0 + DAY - DAY / 24, &mut inv.rng).unwrap();
    assert!(listens(&inv, id));
    account::invite_tick(&mut inv.store, &inv.account, T0 + DAY + 60_000, &mut inv.rng).unwrap();
    assert!(listens(&inv, id), "the inviter no longer listens on the tag the joiner sends its identity to");
}

#[test]
fn v3_a_request_made_in_time_can_be_accepted_after_the_expiry_or_is_gone() {
    let (mut inv, id, rid) = joiner_on_an_expiring_link("v3", 521);
    account::invite_tick(&mut inv.store, &inv.account, T0 + DAY + 60_000, &mut inv.rng).unwrap();
    let accepted = account::accept_request(&mut inv.store, &rid, T0 + 2 * DAY, &mut inv.rng).is_ok();
    assert!(!accepted || listens(&inv, id), "the request is accepted, but the joiner's answer can't arrive");
}

// ------------------------------------------------------------- the end of the drain (B3)

const MIN: u64 = 60_000;

fn state(n: &Node, id: i64) -> i64 {
    n.store.conn().query_row("SELECT state FROM invite WHERE invite_id = ?1", [id], |r| r.get(0)).unwrap()
}

fn requests(n: &Node, id: i64) -> i64 {
    n.store.conn().query_row("SELECT count(*) FROM request WHERE invite_id = ?1", [id], |r| r.get(0)).unwrap()
}

/// The expired link keeps no secret while its tag is still listened on, and the drain ends at
/// most `INVITE_LIFETIME` after the expiry: the tag is no longer listened on and the stored
/// requests are gone, even though a provisional contact accepted late is still there.
#[test]
fn the_tag_and_the_stored_requests_go_a_lifetime_after_the_expiry() {
    let (mut inv, id, rid) = joiner_on_an_expiring_link("v2-end", 531);
    let expiry = T0 + DAY;
    let life = hp_wire::consts::INVITE_LIFETIME.as_millis() as u64;
    assert!(account::invite_tick(&mut inv.store, &inv.account, expiry + MIN, &mut inv.rng).unwrap(), "the expiry is reported");
    assert!(listens(&inv, id), "a stored request is left");
    let wiped: i64 = inv
        .store
        .conn()
        .query_row("SELECT count(*) FROM invite WHERE invite_id = ?1 AND length(seed_sealed) = 0 AND length(bundle_sealed) = 0 AND access_key_sealed IS NULL", [id], |r| r.get(0))
        .unwrap();
    assert_eq!(wiped, 1, "seed, bundle and access key go at the expiry");
    // a second stored request is accepted late: its provisional contact outlives the drain
    let (mut inv2, id2, rid2) = joiner_on_an_expiring_link("v2-end2", 541);
    account::invite_tick(&mut inv2.store, &inv2.account, expiry + MIN, &mut inv2.rng).unwrap();
    account::accept_request(&mut inv2.store, &rid2, expiry + DAY, &mut inv2.rng).unwrap();
    for (n, i) in [(&mut inv, id), (&mut inv2, id2)] {
        assert!(!account::invite_tick(&mut n.store, &n.account, expiry + life - MIN, &mut n.rng).unwrap());
        assert!(listens(n, i), "still within INVITE_LIFETIME of the expiry");
        assert!(account::invite_tick(&mut n.store, &n.account, expiry + life, &mut n.rng).unwrap(), "the end of the drain is reported");
        assert!(!listens(n, i), "the tag is listened on past INVITE_LIFETIME after the expiry");
        assert_eq!(requests(n, i), 0, "the stored requests are gone");
        assert_eq!(state(n, i), 4);
    }
    assert!(account::accept_request(&mut inv.store, &rid, expiry + life + MIN, &mut inv.rng).is_err(), "nothing left to accept");
}

/// A link that expires with nothing from it left is closed at once, as before.
#[test]
fn an_expired_link_with_nothing_left_is_closed_at_once() {
    let mut a = Node::new("v2-none", 551);
    let opts = InviteOptions { expiry_min: ((T0 + DAY) / 60_000) as u32, ..Default::default() };
    let (id, _) = account::create_invite(&mut a.store, &a.account, InviteKind::Reusable, opts, T0, &mut a.rng).unwrap();
    assert!(listens(&a, id));
    assert!(account::invite_tick(&mut a.store, &a.account, T0 + DAY, &mut a.rng).unwrap());
    assert!(!listens(&a, id));
    assert_eq!(state(&a, id), 4);
}

/// The last stored request declined: the drain ends at the next tick.
#[test]
fn the_drain_ends_when_nothing_from_the_link_is_left() {
    let (mut inv, id, rid) = joiner_on_an_expiring_link("v2-decl", 561);
    account::invite_tick(&mut inv.store, &inv.account, T0 + DAY + MIN, &mut inv.rng).unwrap();
    assert!(listens(&inv, id));
    account::decline_request(&mut inv.store, &rid, T0 + DAY + MIN).unwrap();
    assert!(!listens(&inv, id));
    assert!(account::invite_tick(&mut inv.store, &inv.account, T0 + DAY + 2 * MIN, &mut inv.rng).unwrap(), "reported, so the driver drops the tag");
    assert_eq!(state(&inv, id), 4);
}

/// The joiner's manifest, prekey and address key set go to the invite tag as separate objects,
/// in any order: the tag is listened on until all three are here, not only until the contact
/// is final (the manifest).
#[test]
fn a_join_keeps_the_tag_until_the_joiners_identity_is_complete() {
    let mut inv = Node::new("v2-full", 571);
    let opts = InviteOptions { expiry_min: ((T0 + DAY) / 60_000) as u32, ..Default::default() };
    let (id, link) = account::create_invite(&mut inv.store, &inv.account, InviteKind::Reusable, opts, T0, &mut inv.rng).unwrap();
    let bundle = account::invite_bundle_sealed(&inv.store, id).unwrap();
    let r = Node::new("v2-full-r", 572);
    let q = make_request(&link, &bundle, &Req::from_node(&r, "R"), &mut TestRng::seeded(573));
    let mut op = StubOpener { opened: 0 };
    let rid = match account::process_request(&mut inv.store, &inv.account, &q, &mut op, T0, &mut inv.rng).unwrap().0 {
        RequestOutcome::Stored { request_id, .. } => request_id,
        o => panic!("{o:?}"),
    };
    let rid_acc = r.account.account_id;
    account::accept_request(&mut inv.store, &rid, T0 + DAY / 2, &mut inv.rng).unwrap();
    let now = T0 + DAY + MIN;
    account::invite_tick(&mut inv.store, &inv.account, now, &mut inv.rng).unwrap();
    assert!(listens(&inv, id), "provisional");
    let (_, manifest) = account::load_manifest(&r.store, &rid_acc).unwrap().unwrap();
    assert!(account::confirm_provisional(&mut inv.store, &rid_acc, &manifest, now).unwrap().is_ok());
    assert_eq!(account::contact_state(&inv.store, &rid_acc).unwrap(), Some(false), "final");
    assert!(listens(&inv, id), "final, but its prekey and address key set may still be on the way");
    account::accept_prekey(&mut inv.store, &rid_acc, &account::own_prekey_record(&r.store).unwrap(), now).unwrap();
    assert!(listens(&inv, id), "its address key set may still be on the way");
    account::add_contact(&mut inv.store, &rid_acc, "R", &account::own_aks(&r.store, &r.account).unwrap(), now, &mut inv.rng).unwrap();
    assert!(!listens(&inv, id), "the join is complete");
    assert!(account::invite_tick(&mut inv.store, &inv.account, now + MIN, &mut inv.rng).unwrap());
    assert_eq!(state(&inv, id), 4);
}

/// A link the user revokes is closed at once, also while it drains after its expiry.
#[test]
fn a_revoked_link_closes_at_once_also_while_it_drains() {
    let (mut inv, id, rid) = joiner_on_an_expiring_link("v2-rev", 581);
    account::accept_request(&mut inv.store, &rid, T0 + DAY / 2, &mut inv.rng).unwrap();
    account::invite_tick(&mut inv.store, &inv.account, T0 + DAY + MIN, &mut inv.rng).unwrap();
    assert!(listens(&inv, id));
    account::revoke_invite(&mut inv.store, id, T0 + DAY + 2 * MIN).unwrap();
    assert!(!listens(&inv, id));
    assert_eq!(state(&inv, id), 4);
}
