//! Stand-in's probes for the upkeep gap: what the app does today, since nothing calls the ticks.
mod common;
use common::*;
use hp_crypto::test_rng::TestRng;
use hp_identity::account::{self, InviteOptions, RequestOutcome};
use hp_wire::InviteKind;

const DAY: u64 = 86_400_000;

#[test]
fn u1_an_expired_single_use_link_is_refused() {
    let mut inv = Node::new("u1", 401);
    let (_, link, bundle) = invite(&mut inv, InviteKind::SingleUse, None);
    let r = Node::new("u1-r", 402);
    let q = make_request(&link, &bundle, &Req::from_node(&r, "R"), &mut TestRng::seeded(403));
    let mut op = StubOpener { opened: 0 };
    // a year after the link was made; the joiner skips its own expiry check
    let o = account::process_request(&mut inv.store, &inv.account, &q, &mut op, T0 + 365 * DAY, &mut inv.rng).unwrap().0;
    assert!(matches!(o, RequestOutcome::Dropped(_)), "a link that expired a year ago is accepted");
}

#[test]
fn u2_an_expired_reusable_link_is_refused() {
    let mut inv = Node::new("u2", 411);
    let opts = InviteOptions { expiry_min: ((T0 + DAY) / 60_000) as u32, ..Default::default() };
    let (id, link) = account::create_invite(&mut inv.store, &inv.account, InviteKind::Reusable, opts, T0, &mut inv.rng).unwrap();
    let bundle = account::invite_bundle_sealed(&inv.store, id).unwrap();
    let r = Node::new("u2-r", 412);
    let q = make_request(&link, &bundle, &Req::from_node(&r, "R"), &mut TestRng::seeded(413));
    let mut op = StubOpener { opened: 0 };
    let o = account::process_request(&mut inv.store, &inv.account, &q, &mut op, T0 + 30 * DAY, &mut inv.rng).unwrap().0;
    assert!(matches!(o, RequestOutcome::Dropped(_)), "a request on a link that expired 29 days ago is stored");
}

#[test]
fn u3_the_prekey_contacts_still_use_keeps_its_grace() {
    let mut a = Node::new("u3", 421);
    let first: u32 = a.store.conn().query_row("SELECT max(spk_id) FROM own_spk", [], |r| r.get(0)).unwrap();
    // the clock runs a year fast once: contacts refuse this record (`FromFuture`) and keep `first`
    assert!(account::spk_tick(&mut a.store, &a.account, T0 + 365 * DAY, &mut a.rng).unwrap().is_some());
    // the clock is right again
    assert!(account::spk_tick(&mut a.store, &a.account, T0 + DAY, &mut a.rng).unwrap().is_some());
    assert!(account::own_spk_secret(&a.store, first).unwrap().is_some(), "deleted at once: setups to it are lost");
    account::spk_tick(&mut a.store, &a.account, T0 + 9 * DAY, &mut a.rng).unwrap();
    assert!(account::own_spk_secret(&a.store, first).unwrap().is_none(), "kept past its grace");
}

#[test]
fn u4_an_invite_prekey_goes_after_its_grace() {
    let mut a = Node::new("u4", 431);
    let (id, _, _) = invite(&mut a, InviteKind::Reusable, None);
    let held = |a: &Node| -> Vec<u32> {
        let mut st = a.store.conn().prepare("SELECT prekey_id FROM invite_prekey WHERE invite_id = ?1 ORDER BY prekey_id").unwrap();
        st.query_map([id], |r| r.get(0)).unwrap().flatten().collect()
    };
    let first = held(&a)[0];
    account::invite_tick(&mut a.store, &a.account, T0 + 365 * DAY, &mut a.rng).unwrap();
    account::invite_tick(&mut a.store, &a.account, T0 + DAY, &mut a.rng).unwrap();
    assert!(held(&a).contains(&first), "it gets its full grace");
    account::invite_tick(&mut a.store, &a.account, T0 + 60 * DAY, &mut a.rng).unwrap();
    assert!(!held(&a).contains(&first), "60 days later the first prekey is still held: {:?}", held(&a));
}
