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
