//! M1a §6.9: a request in the name of an account that is a contact here already, and several
//! requests in one name (orch, issue #1, 8005696475). An accepted request stands under an account
//! id of its own until a manifest proves its claim, so nothing of it reaches the contact's place.

mod common;

use common::*;
use hp_crypto::test_rng::TestRng;
use hp_identity::account::{self, IdentityEvent, InviteOptions, RequestClaim, RequestOutcome};
use hp_identity::manifest::build_manifest;
use hp_identity::Account;
use hp_platform::NoAuth;
use hp_store::sql::params;
use hp_store::Store;
use hp_wire::consts::{INVITE_LIFETIME, UNPROVEN_PER_ACCOUNT_MAX};
use hp_wire::{Invite, InviteKind};

const DAY: u64 = 86_400_000;

fn count(s: &Store, q: &str, p: &[u8]) -> i64 {
    s.conn().query_row(q, [p], |r| r.get(0)).unwrap()
}

fn sessions(s: &Store, acc: &[u8; 32]) -> i64 {
    count(s, "SELECT count(*) FROM session WHERE peer_account_id = ?1", acc)
}

/// `inv` with `who` as a final contact: its manifest, prekey record and address key set.
fn add(inv: &mut Node, who: &Node) {
    let id = who.account.account_id;
    account::accept_manifest(&mut inv.store, &manifest(who), Some(&id), T0).unwrap();
    account::accept_prekey(&mut inv.store, &id, &account::own_prekey_record(&who.store).unwrap(), T0).unwrap();
    account::add_contact(&mut inv.store, &id, "Bob", &account::own_aks(&who.store, &who.account).unwrap(), T0, &mut inv.rng).unwrap();
}

fn manifest(n: &Node) -> Vec<u8> {
    account::load_manifest(&n.store, &n.account.account_id).unwrap().unwrap().1
}

fn invite(inv: &mut Node, kind: InviteKind) -> (Invite, Vec<u8>) {
    let (id, link) = account::create_invite(&mut inv.store, &inv.account, kind, InviteOptions::default(), T0, &mut inv.rng).unwrap();
    let b = account::invite_bundle_sealed(&inv.store, id).unwrap();
    (link, b)
}

/// The request `q` goes through `kind` of invite of `inv` and is accepted. The claim as the user
/// sees it before accepting, and the account id the session stands under.
fn accepted(inv: &mut Node, kind: InviteKind, q: &Req<'_>, now: u64) -> (RequestClaim, [u8; 32]) {
    let (link, b) = invite(inv, kind);
    let req = make_request(&link, &b, q, &mut TestRng::seeded(now ^ 77));
    let mut op = StubOpener { opened: 0 };
    let (claim, sid) = match account::process_request(&mut inv.store, &inv.account, &req, &mut op, now, &mut inv.rng).unwrap().0 {
        RequestOutcome::AcceptedProvisional { claim, session_id, ack, .. } => {
            assert!(!ack.is_empty(), "it is answered like any");
            (claim, session_id)
        }
        RequestOutcome::Stored { claim, request_id, .. } => {
            assert_eq!(kind, InviteKind::Reusable);
            (claim, account::accept_request(&mut inv.store, &request_id, now, &mut inv.rng).unwrap().1)
        }
        other => panic!("{other:?}"),
    };
    (claim, account::unproven_contact(&inv.store, &sid).unwrap().expect("unproven"))
}

/// Mallory in Bob's name, with Bob's device id (every contact of his has it) and her own DIK.
fn in_bobs_name<'a>(mallory: &Node, bob: &Node) -> Req<'a> {
    let mut q = Req::from_node(mallory, "Bob");
    (q.requester_id, q.device_id) = (bob.account.account_id, bob.account.device.device_id);
    q
}

/// The whole of what is stored about a contact, to see that it stays as it was.
fn place(s: &Store, acc: &[u8; 32]) -> Vec<String> {
    let mut out = Vec::new();
    for t in ["contact", "session", "prekey", "address_key_set", "contact_route", "manifest"] {
        let col = if t == "session" { "peer_account_id" } else { "account_id" };
        let mut st = s.conn().prepare(&format!("SELECT * FROM {t} WHERE {col} = ?1")).unwrap();
        let n = st.column_count();
        let rows = st.query_map([&acc[..]], |r| Ok((0..n).map(|i| format!("{:?}", r.get_ref(i).unwrap())).collect::<Vec<_>>().join("|"))).unwrap();
        out.extend(rows.map(|r| format!("{t}: {}", r.unwrap())));
    }
    out
}

/// The gap on `main`: such a request's session stood under the contact, unchecked for good.
#[test]
fn a_request_in_a_contacts_name_never_reaches_its_place() {
    for kind in [InviteKind::SingleUse, InviteKind::Reusable] {
        let (mut inv, bob, mallory) = (Node::new("cl-a", 1), Node::new("cl-a-b", 2), Node::new("cl-a-m", 3));
        add(&mut inv, &bob);
        let bid = bob.account.account_id;
        let before = place(&inv.store, &bid);
        let (claim, own) = accepted(&mut inv, kind, &in_bobs_name(&mallory, &bob), T0 + 10);
        assert_eq!(claim, RequestClaim::Contradicted, "the user can be told at once");
        assert_ne!(own, bid);
        assert_eq!((sessions(&inv.store, &bid), sessions(&inv.store, &own)), (0, 1), "{kind:?}");
        assert_eq!(place(&inv.store, &bid), before, "nothing of Bob's changed");
        // Bob's own manifest, which is all Mallory can show, says that it isn't his device
        let r = account::confirm_claim(&mut inv.store, &own, &manifest(&bob), T0 + 20).unwrap();
        assert_eq!(r, Err(IdentityEvent::RequestIdentityMismatch { claimed: bid }));
        assert_eq!(sessions(&inv.store, &own), 0);
        assert!(account::unproven(&inv.store).unwrap().is_empty());
        assert_eq!(place(&inv.store, &bid), before);
        assert_eq!(account::contact_state(&inv.store, &bid).unwrap(), Some(false));
    }
}

/// What the claim is known to be before the user accepts it; and any manifest of the account
/// settles it, whoever brought it.
#[test]
fn the_user_sees_what_is_known_of_a_claim() {
    let (mut inv, bob, mallory) = (Node::new("cl-b", 11), Node::new("cl-b-b", 12), Node::new("cl-b-m", 13));
    let new = Req::from_node(&bob, "Bob");
    assert_eq!(accepted(&mut inv, InviteKind::Reusable, &new, T0 + 1).0, RequestClaim::New, "no contact here");
    add(&mut inv, &bob);
    assert_eq!(accepted(&mut inv, InviteKind::Reusable, &new, T0 + 2).0, RequestClaim::Contact, "his device, still unproven");
    let mut other = in_bobs_name(&mallory, &bob);
    other.device_id = [9; 16];
    assert_eq!(accepted(&mut inv, InviteKind::Reusable, &other, T0 + 3).0, RequestClaim::Contact, "a device that isn't known");
    assert_eq!(accepted(&mut inv, InviteKind::Reusable, &in_bobs_name(&mallory, &bob), T0 + 4).0, RequestClaim::Contradicted);
    assert_eq!(account::unproven(&inv.store).unwrap().len(), 4);
    let s = account::settle_claims(&mut inv.store, Some(&bob.account.account_id), T0 + 5).unwrap();
    assert_eq!(s.proven.len(), 2, "his two, by the manifest held");
    // hers doesn't end by it, though it is false: she would see that he is a contact here
    assert_eq!(account::unproven(&inv.store).unwrap().len(), 2);
    // until its time is over
    let life = INVITE_LIFETIME.as_millis() as u64;
    assert_eq!(account::provisional_tick(&mut inv.store, T0 + 3 + life - 1).unwrap().len(), 0);
    assert_eq!(account::provisional_tick(&mut inv.store, T0 + 4 + life).unwrap().len(), 2);
    assert_eq!(account::contact_state(&inv.store, &bob.account.account_id).unwrap(), Some(false), "Bob stays");
}

/// A false claim to somebody who is no contact goes with the manifest it brought, though that is
/// valid: this device keeps nothing of an account that only a refused request named.
#[test]
fn a_refused_claim_leaves_no_manifest() {
    let (mut inv, bob, mallory) = (Node::new("cl-i", 91), Node::new("cl-i-b", 92), Node::new("cl-i-m", 93));
    let mut unlisted = in_bobs_name(&mallory, &bob);
    unlisted.device_id = [9; 16];
    for (i, q) in [in_bobs_name(&mallory, &bob), unlisted].iter().enumerate() {
        let (_, own) = accepted(&mut inv, InviteKind::SingleUse, q, T0 + i as u64);
        assert!(account::confirm_claim(&mut inv.store, &own, &manifest(&bob), T0 + 9).unwrap().is_err());
        assert!(account::load_manifest(&inv.store, &bob.account.account_id).unwrap().is_none(), "claim {i}");
    }
}

/// Two requests in one name, neither a contact yet: on `main` the second one's session was covered
/// by the first one's claim, and stayed when that was confirmed.
#[test]
fn of_two_requests_in_one_name_only_the_real_one_is_confirmed() {
    for mallory_first in [true, false] {
        let (mut inv, bob, mallory) = (Node::new("cl-c", 21), Node::new("cl-c-b", 22), Node::new("cl-c-m", 23));
        let bid = bob.account.account_id;
        let (real, false_) = (Req::from_node(&bob, "Bob"), in_bobs_name(&mallory, &bob));
        let order = if mallory_first { [&false_, &real] } else { [&real, &false_] };
        let ids: Vec<[u8; 32]> = order.iter().enumerate().map(|(i, q)| accepted(&mut inv, InviteKind::SingleUse, q, T0 + i as u64).1).collect();
        assert_eq!(account::contact_state(&inv.store, &bid).unwrap(), Some(true), "provisional");
        let real_id = ids[usize::from(mallory_first)];
        let s = account::confirm_claim(&mut inv.store, &real_id, &manifest(&bob), T0 + 9).unwrap().unwrap();
        assert_eq!(s.proven.len(), 1, "Bob's is proven, and Mallory's goes on as before");
        assert_eq!((s.proven[0].from, s.proven[0].to, s.proven[0].held), (real_id, bid, false));
        assert_eq!(account::contact_state(&inv.store, &bid).unwrap(), Some(false), "final");
        assert_eq!(sessions(&inv.store, &bid), 1);
        let false_id = ids[usize::from(!mallory_first)];
        assert_eq!(sessions(&inv.store, &false_id), 1);
        // until her session brings a manifest, whichever: she has none of his that lists her
        assert!(account::confirm_claim(&mut inv.store, &false_id, &manifest(&bob), T0 + 10).unwrap().is_err());
        assert_eq!(count(&inv.store, "SELECT count(*) FROM session WHERE length(?1) > 0", &[1]), 1, "one session is left");
        assert_eq!((sessions(&inv.store, &bid), account::contact_state(&inv.store, &bid).unwrap()), (1, Some(false)));
    }
}

/// A made-up name can't be held against the real person: a claim more drops the oldest one, and
/// each is one session's.
#[test]
fn at_most_four_unproven_claims_to_one_account() {
    let (mut inv, bob, mallory) = (Node::new("cl-d", 31), Node::new("cl-d-b", 32), Node::new("cl-d-m", 33));
    let mut ids = Vec::new();
    for i in 0..UNPROVEN_PER_ACCOUNT_MAX as u8 + 2 {
        let mut q = in_bobs_name(&mallory, &bob);
        q.device_id = [i; 16];
        ids.push(accepted(&mut inv, InviteKind::SingleUse, &q, T0 + u64::from(i)).1);
    }
    let left: Vec<[u8; 32]> = account::unproven(&inv.store).unwrap().iter().map(|c| c.contact).collect();
    assert_eq!(left, ids[2..], "the two oldest are gone");
    assert_eq!(sessions(&inv.store, &ids[0]), 0, "with their sessions");
    // somebody else's are not counted with them
    let (_, other) = accepted(&mut inv, InviteKind::SingleUse, &Req::from_node(&mallory, "M"), T0 + 50);
    assert_eq!(account::unproven(&inv.store).unwrap().len(), UNPROVEN_PER_ACCOUNT_MAX as usize + 1);
    assert_eq!(sessions(&inv.store, &other), 1);
}

/// Bob restored his account on a new device and opens a new invite: this device's manifest of him
/// doesn't list it yet. His own proves it, and he is one contact with one device more.
#[test]
fn a_contact_with_a_new_device_is_proven_by_its_manifest() {
    for kind in [InviteKind::SingleUse, InviteKind::Reusable] {
        let (mut inv, mut bob, new) = (Node::new("cl-e", 41), Node::new("cl-e-b", 42), Node::new("cl-e-n", 43));
        add(&mut inv, &bob);
        let bid = bob.account.account_id;
        inv.store.conn().execute("UPDATE contact SET nickname = 'Bobby', verified = 1 WHERE account_id = ?1", [&bid[..]]).unwrap();
        let keys = bob.account.aik(&bob.store, &mut bob.vault, &mut NoAuth).unwrap();
        let device = hp_identity::keys::DeviceKeys::generate(&mut TestRng::seeded(44), &[]);
        let nid = device.device_id;
        let mut q = Req::from_node(&new, "Robert");
        (q.requester_id, q.device_id, q.dik_pub) = (bid, nid, *device.dik.public_key().as_bytes());
        let (claim, own) = accepted(&mut inv, kind, &q, T0 + 10);
        assert_eq!(claim, RequestClaim::Contact);
        // what is under way for it here moves with it
        inv.store.conn().execute("INSERT INTO contact_route (account_id, tag, until_ms) VALUES (?1, x'0101010101010101', ?2)", params![&own[..], (T0 + DAY) as i64]).unwrap();
        inv.store.conn().execute("INSERT INTO outbox (envelope, to_account, to_device, created_ms, kind, expiry_ms) VALUES (zeroblob(408), ?1, ?2, 0, 0, 0)", params![&own[..], &nid[..]]).unwrap();
        // the manifest here says nothing of the new device, so the claim stays open
        assert_eq!(account::settle_claims(&mut inv.store, None, T0 + 5).unwrap(), Default::default());
        let entry = Account { account_id: bid, aik_pub: keys.aik_pub.clone(), device, display_name: String::new() }.device_entry(2);
        let old = account::load_manifest(&bob.store, &bid).unwrap().unwrap().0;
        let m = build_manifest(&keys.aik, vec![bob.account.device_entry(1), entry], vec![], old.version, 2, &mut bob.rng).unwrap();
        let s = account::confirm_claim(&mut inv.store, &own, &m, T0 + 20).unwrap().unwrap();
        assert_eq!((s.proven.len(), s.proven[0].to, s.proven[0].device, s.proven[0].held), (1, bid, nid, true));
        assert_eq!((sessions(&inv.store, &bid), sessions(&inv.store, &own)), (1, 0), "{kind:?}");
        let (name, nick, verified, prov): (String, String, i64, i64) =
            inv.store.conn().query_row("SELECT display_name, nickname, verified, provisional FROM contact WHERE account_id = ?1", [&bid[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
        assert_eq!((name.as_str(), nick.as_str(), verified, prov), ("Bob", "Bobby", 1, 0), "the contact keeps what the user gave it");
        for t in ["SELECT count(*) FROM contact_route WHERE account_id = ?1", "SELECT count(*) FROM outbox WHERE to_account = ?1"] {
            assert_eq!((count(&inv.store, t, &bid), count(&inv.store, t, &own)), (1, 0), "{t}");
        }
        assert_eq!(count(&inv.store, "SELECT count(*) FROM identity_due WHERE to_account = ?1", &bid), 3, "this account's identity is due to it, also after a stop");
    }
}

/// An expired link is listened on until the new device's own identity is here, not only the
/// contact's (M1a §6.8).
#[test]
fn an_expired_link_waits_for_the_new_devices_identity() {
    let (mut inv, mut bob, new) = (Node::new("cl-f", 51), Node::new("cl-f-b", 52), Node::new("cl-f-n", 53));
    add(&mut inv, &bob);
    let bid = bob.account.account_id;
    let keys = bob.account.aik(&bob.store, &mut bob.vault, &mut NoAuth).unwrap();
    let mut device = Req::from_node(&new, "Bob");
    device.requester_id = bid;
    let (_, own) = accepted(&mut inv, InviteKind::Reusable, &device, T0 + 10);
    let entry = Account { account_id: bid, aik_pub: keys.aik_pub.clone(), device: hp_identity::keys::DeviceKeys::generate(&mut TestRng::seeded(53), &[]), display_name: String::new() }.device_entry(2);
    let entry = hp_wire::DeviceEntry { device_id: device.device_id, dik_pub: Box::new(device.dik_pub), ..entry };
    let old = account::load_manifest(&bob.store, &bid).unwrap().unwrap().0;
    let m = build_manifest(&keys.aik, vec![bob.account.device_entry(1), entry], vec![], old.version, 2, &mut bob.rng).unwrap();
    account::confirm_claim(&mut inv.store, &own, &m, T0 + 20).unwrap().unwrap();
    inv.store.conn().execute("UPDATE invite SET state = 3", []).unwrap();
    assert_eq!(account::open_invites(&inv.store).unwrap().len(), 1, "its prekey record and address key set are still to come");
    let c = inv.store.conn();
    c.execute("INSERT INTO prekey (account_id, device_id, spk_id, created_s, record) VALUES (?1, ?2, 1, 1, x'00')", params![&bid[..], &device.device_id[..]]).unwrap();
    assert_eq!(account::open_invites(&inv.store).unwrap().len(), 1, "the address key set");
    c.execute("UPDATE address_key_set SET from_device = ?1 WHERE account_id = ?2", params![&device.device_id[..], &bid[..]]).unwrap();
    assert_eq!(account::open_invites(&inv.store).unwrap().len(), 0, "all here: the link's drain can end");
}

#[test]
fn a_block_takes_the_claims_to_the_account_with_it() {
    let (mut inv, bob) = (Node::new("cl-g", 61), Node::new("cl-g-b", 62));
    let (_, own) = accepted(&mut inv, InviteKind::SingleUse, &Req::from_node(&bob, "Bob"), T0 + 1);
    account::block(&mut inv.store, &bob.account.account_id, 1, T0 + 2).unwrap();
    assert!(account::unproven(&inv.store).unwrap().is_empty());
    assert_eq!(sessions(&inv.store, &own), 0);
}

/// A linked device gets nothing of an unproven contact: the id it stands under is this device's own.
#[test]
fn a_linked_device_hears_nothing_of_an_unproven_contact() {
    let (mut inv, bob, mallory) = (Node::new("cl-l", 71), Node::new("cl-l-b", 72), Node::new("cl-l-m", 73));
    add(&mut inv, &bob);
    accepted(&mut inv, InviteKind::SingleUse, &in_bobs_name(&mallory, &bob), T0 + 1);
    let root = inv.account.root_seed(&inv.store, &mut inv.vault, &mut NoAuth).unwrap();
    let items = hp_identity::transfer::export_state(&inv.store, &inv.account, &root, &manifest(&inv), &account::own_prekey_record(&inv.store).unwrap()).unwrap();
    let contacts: Vec<[u8; 32]> = items.iter().filter_map(|i| if let hp_wire::devrecord::StateItem::Contact(c) = i { Some(c.account_id) } else { None }).collect();
    assert_eq!(contacts, [bob.account.account_id]);
}
