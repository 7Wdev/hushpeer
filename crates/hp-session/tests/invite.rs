//! Brief item 5 with the real session setup (the M1a stub replaced, M1b approval note): single-use
//! first-valid-wins, reusable confirmation, revocation, and the requester decrypting the inviter's
//! acknowledgement in the new session.

use std::fs;

use hp_crypto::test_rng::TestRng;
use hp_crypto::SecretBytes;
use hp_identity::account::{self, InviteOptions, RequestOutcome};
use hp_identity::invite::{build_request, InviteSecrets};
use hp_identity::Account;
use hp_platform::{InMemoryVault, NoAuth};
use hp_session::opener::InviteOpener;
use hp_session::session::Session;
use hp_session::setup::{self, SetupTo};
use hp_session::state;
use hp_session::NoTrace;
use hp_store::Store;
use hp_wire::session::{DeviceMessage, DmBody, Envelope, SetupMode};
use hp_wire::{InviteKind, RequestBody};

const T0: u64 = 1_764_000_000_000;

struct Node {
    dir: std::path::PathBuf,
    store: Store,
    account: Account,
    rng: TestRng,
}
impl Drop for Node {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}
fn node(name: &str, seed: u64) -> Node {
    let mut rng = TestRng::seeded(seed);
    let dir = std::env::temp_dir().join(format!("hp-session-invite-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut vault = InMemoryVault::new(&mut rng);
    let (store, account) = Account::create(&dir, &mut vault, &mut NoAuth, &mut rng, T0, name).unwrap();
    Node { dir, store, account, rng }
}

/// Builds a real request; returns it and the requester's new session.
fn request(link: &hp_wire::Invite, bundle_sealed: &[u8], r: &mut Node, reply_key: [u8; 32]) -> (Vec<u8>, Session) {
    let (req, sess, _) = request_with_secret(link, bundle_sealed, r, reply_key);
    (req, sess)
}

/// And the requester's `reintro_secret` of it.
fn request_with_secret(link: &hp_wire::Invite, bundle_sealed: &[u8], r: &mut Node, reply_key: [u8; 32]) -> (Vec<u8>, Session, [u8; 32]) {
    let ob = account::open_link_bundle(link, bundle_sealed, T0).unwrap();
    let seed = SecretBytes::from_array(*link.seed.expose_secret());
    let sec = InviteSecrets::derive(&seed);
    let reusable = link.kind == InviteKind::Reusable;
    let body = RequestBody {
        requester_id: r.account.account_id,
        name: b"Req".to_vec(),
        reply_key,
        access_mac: None,
        tokens: if reusable { hp_identity::lanes::make_tokens(&[], &r.account.account_id, &link.account_id, &mut r.rng) } else { vec![] },
        word: link.word.map(|w| w.word),
    };
    let body = body.encode(link.kind).unwrap();
    let mut body_arr = [0u8; hp_wire::consts::REQUEST_BODY_LEN];
    body_arr.copy_from_slice(&body);
    let spk = hp_crypto::XwhPublicKey::from_bytes(&ob.bundle.prekey_pub).unwrap();
    let dik_b = hp_crypto::XWingPublicKey::from_bytes(&ob.bundle.dik_pub).unwrap();
    let to = SetupTo { mode: SetupMode::Invite, peer_account: link.account_id, peer_device: ob.bundle.device_id, spk_id: ob.bundle.prekey_id, spk: &spk, dik_b: &dik_b, psk: Some(&sec.psk), body: Some(&body_arr), number: 1, known: 0 };
    let (sess, setup_bytes, s) = setup::initiate_full(&r.account.account_id, &r.account.device.device_id, &r.account.device.dik, &to, None, T0, &mut r.rng, &mut NoTrace).unwrap();
    let secret = *hp_identity::beacon::reintro_secret(&s, &sess.session_ad).expose_secret();
    assert_eq!(setup_bytes.len(), hp_wire::consts::SETUP_INVITE_LEN, "invite setup size (C2)");
    assert_eq!(setup_bytes.len(), 9_312, "invite setup at suite 0x02");
    let w = if reusable { ob.bundle.min_work } else { 0 };
    let (req, _) = build_request(link.kind, sec.invite_tag, w, setup_bytes).unwrap();
    assert_eq!(req.len(), hp_wire::consts::CONTACT_REQUEST_LEN, "contact request size (C2)");
    assert_eq!(req.len(), 9_342, "contact request at suite 0x02");
    (req, sess, secret)
}

fn open_ack(sess: &Session, ack: &[u8]) -> bool {
    let mut a = [0u8; hp_wire::consts::ENVELOPE_LEN];
    a.copy_from_slice(ack);
    let Ok(Envelope::Ratchet(r)) = Envelope::decode(&a) else { return false };
    let Some((k, h, hk)) = sess.open_header(&r) else { return false };
    let mut rng = TestRng::seeded(1);
    match sess.decrypt(&r, k, &h, &hk, T0, &mut rng, &mut NoTrace) {
        Ok((_, dm)) => matches!(DeviceMessage::decode(&dm).map(|m| m.body), Ok(DmBody::Ack)),
        Err(_) => false,
    }
}

#[test]
fn single_use_with_the_real_setup() {
    let mut inv = node("su", 1);
    let (_, link) = account::create_invite(&mut inv.store, &inv.account, InviteKind::SingleUse, InviteOptions::default(), T0, &mut inv.rng).unwrap();
    let b = account::invite_bundle_sealed(&inv.store, 1).unwrap();
    let mut r1 = node("su-r1", 2);
    let mut r2 = node("su-r2", 3);
    let (q1, s1) = request(&link, &b, &mut r1, [1; 32]);
    let (q2, _) = request(&link, &b, &mut r2, [2; 32]);
    let mut orng = TestRng::seeded(9);
    let mut op = InviteOpener { now_ms: T0, rng: &mut orng };
    let (o, _) = account::process_request(&mut inv.store, &inv.account, &q1, &mut op, T0, &mut inv.rng).unwrap();
    let ack = match o {
        RequestOutcome::AcceptedProvisional { requester_id, ack, .. } => {
            assert_eq!(requester_id, r1.account.account_id);
            ack
        }
        other => panic!("{other:?}"),
    };
    assert!(open_ack(&s1, &ack), "the requester decrypts the acknowledgement");
    assert!(matches!(account::process_request(&mut inv.store, &inv.account, &q2, &mut op, T0, &mut inv.rng).unwrap().0, RequestOutcome::Dropped(_)));
    // the stored session state is a real one
    let st: Vec<u8> = inv.store.conn().query_row("SELECT state_sealed FROM session", [], |r| r.get(0)).unwrap();
    let sid: Vec<u8> = inv.store.conn().query_row("SELECT session_id FROM session", [], |r| r.get(0)).unwrap();
    let plain = inv.store.sealer().open("session", "state_sealed", &sid, &st).unwrap();
    let s = state::decode(plain.expose_secret()).unwrap();
    assert_eq!(s.peer_account, [0u8; 32], "invite-mode sessions name the device; the account is the claim");
}

#[test]
fn reusable_confirmation_and_revocation_with_the_real_setup() {
    let mut inv = node("ru", 4);
    let (id, link) = account::create_invite(&mut inv.store, &inv.account, InviteKind::Reusable, InviteOptions::default(), T0, &mut inv.rng).unwrap();
    let b = account::invite_bundle_sealed(&inv.store, id).unwrap();
    let mut orng = TestRng::seeded(10);
    let mut stored = vec![];
    for i in 0..3u8 {
        let mut r = node(&format!("ru-r{i}"), 20 + u64::from(i));
        let (q, _) = request(&link, &b, &mut r, [i + 1; 32]);
        let mut op = InviteOpener { now_ms: T0, rng: &mut orng };
        match account::process_request(&mut inv.store, &inv.account, &q, &mut op, T0, &mut inv.rng).unwrap().0 {
            RequestOutcome::Stored { request_id, .. } => stored.push(request_id),
            other => panic!("{other:?}"),
        }
    }
    for rid in &stored {
        let (_, _, st) = account::accept_request(&mut inv.store, rid, T0, &mut inv.rng).unwrap();
        assert!(state::decode(&st).is_ok());
    }
    account::revoke_invite(&mut inv.store, id, T0).unwrap();
    let mut r4 = node("ru-r4", 30);
    let (q4, _) = request(&link, &b, &mut r4, [9; 32]);
    let mut op = InviteOpener { now_ms: T0, rng: &mut orng };
    assert!(matches!(account::process_request(&mut inv.store, &inv.account, &q4, &mut op, T0, &mut inv.rng).unwrap().0, RequestOutcome::Dropped(_)));
}

/// M5a §6.3: both sides of a request have the same `reintro_secret`, whichever kind of link it came by,
/// once the requester's manifest has proven it. A second request, of a requester that made the contact
/// anew, takes the first one's place. Another requester has another one.
#[test]
fn both_sides_of_a_request_have_the_same_reintro_secret() {
    let mut inv = node("rs", 31);
    let mut r = node("rs-r", 32);
    let id = r.account.account_id;
    let manifest = account::load_manifest(&r.store, &id).unwrap().unwrap().1;
    let mut orng = TestRng::seeded(33);
    let mut seen = Vec::new();
    for kind in [InviteKind::SingleUse, InviteKind::Reusable, InviteKind::SingleUse] {
        let (iid, link) = account::create_invite(&mut inv.store, &inv.account, kind, InviteOptions::default(), T0, &mut inv.rng).unwrap();
        let b = account::invite_bundle_sealed(&inv.store, iid).unwrap();
        let (q, _, secret) = request_with_secret(&link, &b, &mut r, [1; 32]);
        let mut op = InviteOpener { now_ms: T0, rng: &mut orng };
        let sid = match account::process_request(&mut inv.store, &inv.account, &q, &mut op, T0, &mut inv.rng).unwrap().0 {
            RequestOutcome::AcceptedProvisional { session_id, .. } => session_id,
            RequestOutcome::Stored { request_id, .. } => account::accept_request(&mut inv.store, &request_id, T0, &mut inv.rng).unwrap().1,
            other => panic!("{other:?}"),
        };
        let held = |s: &Store| hp_identity::beacon_store::reintro_secrets(s).unwrap().into_iter().map(|(a, k)| (a, *k.expose_secret())).collect::<Vec<_>>();
        assert_eq!(held(&inv.store), seen.last().map(|s| (id, *s)).into_iter().collect::<Vec<_>>(), "{kind:?}: a claim changes nothing");
        let own = account::unproven_contact(&inv.store, &sid).unwrap().unwrap();
        account::confirm_claim(&mut inv.store, &own, &manifest, T0 + 1).unwrap().unwrap();
        assert_eq!(held(&inv.store), [(id, secret)], "{kind:?}");
        assert!(!seen.contains(&secret));
        seen.push(secret);
    }
}

/// The same request again, as its re-send, changes nothing: the inviter holds the secret of the setup that
/// it accepted, whether the copy finds the claim open or proven.
#[test]
fn a_request_that_is_sent_again_leaves_the_secret() {
    let mut inv = node("ra", 51);
    let mut r = node("ra-r", 52);
    let id = r.account.account_id;
    let manifest = account::load_manifest(&r.store, &id).unwrap().unwrap().1;
    let mut orng = TestRng::seeded(53);
    for kind in [InviteKind::SingleUse, InviteKind::Reusable] {
        let (iid, link) = account::create_invite(&mut inv.store, &inv.account, kind, InviteOptions::default(), T0, &mut inv.rng).unwrap();
        let b = account::invite_bundle_sealed(&inv.store, iid).unwrap();
        let (q, _, secret) = request_with_secret(&link, &b, &mut r, [1; 32]);
        let mut op = InviteOpener { now_ms: T0, rng: &mut orng };
        let mut send = |inv: &mut Node| account::process_request(&mut inv.store, &inv.account, &q, &mut op, T0, &mut inv.rng).unwrap().0;
        let first = send(&mut inv);
        let copy = |o: RequestOutcome| assert!(matches!(o, RequestOutcome::ResendAck(_) | RequestOutcome::Dropped(_)), "{o:?}");
        copy(send(&mut inv));
        let sid = match first {
            RequestOutcome::AcceptedProvisional { session_id, .. } => session_id,
            RequestOutcome::Stored { request_id, .. } => account::accept_request(&mut inv.store, &request_id, T0, &mut inv.rng).unwrap().1,
            other => panic!("{other:?}"),
        };
        let own = account::unproven_contact(&inv.store, &sid).unwrap().unwrap();
        if kind == InviteKind::SingleUse {
            copy(send(&mut inv));
        }
        account::confirm_claim(&mut inv.store, &own, &manifest, T0 + 1).unwrap().unwrap();
        let held: Vec<[u8; 32]> = hp_identity::beacon_store::reintro_secrets(&inv.store).unwrap().iter().map(|(_, k)| *k.expose_secret()).collect();
        assert_eq!(held, [secret], "{kind:?}");
    }
}

/// The joiner's side. A link that was opened twice has made two requests, and the inviter may answer
/// either: the contact gets the secret of the newest that was answered, also if the other one's answer
/// comes later. Own other devices get it with the contact.
#[test]
fn the_joiners_contact_gets_the_secret_of_the_answered_request() {
    let mut j = node("rj", 41);
    let i = node("rj-i", 42);
    let id = i.account.account_id;
    let set = account::own_aks(&i.store, &i.account).unwrap();
    let secrets = |s: &Store| hp_identity::beacon_store::reintro_secrets(s).unwrap().iter().map(|(_, k)| k.expose_secret()[0]).collect::<Vec<_>>();
    let kept = |s: &Store| -> i64 { s.conn().query_row("SELECT count(*) FROM join_secret", [], |r| r.get(0)).unwrap() };
    let ask = |j: &mut Node, b: u8| {
        account::keep_join_secret(&mut j.store, &id, &[b; 16], &hp_wire::SecretKey32::from_bytes([b; 32]), &mut j.rng).unwrap();
        j.store.conn().execute("INSERT INTO session (session_id, setup_id, peer_account_id, peer_device_id, status, state_version, state_sealed, updated_ms) VALUES (?1, ?1, ?2, zeroblob(16), 1, 3, x'00', 0)", hp_store::sql::params![&[b; 16][..], &id[..]]).unwrap();
    };
    let answered = |j: &Node, b: u8| assert_eq!(j.store.conn().execute("UPDATE session SET status = 2 WHERE setup_id = ?1", [&[b; 16][..]]).unwrap(), 1);
    let take = |j: &mut Node| j.store.transaction(|tx, _| Ok(account::take_join_secret(tx, &id)?)).unwrap();
    ask(&mut j, 1);
    ask(&mut j, 2);
    answered(&j, 1);
    take(&mut j);
    assert_eq!((secrets(&j.store), kept(&j.store)), (vec![], 2), "no contact yet, so nothing is taken");
    account::accept_manifest(&mut j.store, &account::load_manifest(&i.store, &id).unwrap().unwrap().1, Some(&id), T0).unwrap();
    account::add_contact(&mut j.store, &id, "I", &set, T0, &mut j.rng).unwrap();
    assert_eq!((secrets(&j.store), kept(&j.store)), (vec![1], 1), "the first was answered, the second not yet");
    // for the own other devices, linked before or in the middle of it
    let op = hp_identity::syncstore::rebuild(&j.store, hp_wire::sync::sync_kind::CONTACT_ADDED, &id).unwrap().expect("the contact is told of");
    let hp_wire::sync::SyncBody::ContactAdded(c) = op.body else { panic!() };
    assert_eq!(c.row.reintro_secret.map(|k| k.expose_secret()[0]), Some(1));
    // the inviter took the second one too: its set comes again, and is known
    answered(&j, 2);
    account::add_contact(&mut j.store, &id, "I", &set, T0, &mut j.rng).unwrap();
    take(&mut j);
    assert_eq!((secrets(&j.store), kept(&j.store)), (vec![2], 0));
    // an older one never comes back, and what is never answered is bounded
    for b in 3..20 {
        ask(&mut j, b);
    }
    answered(&j, 3);
    take(&mut j);
    assert_eq!((secrets(&j.store), kept(&j.store)), (vec![2], 4));
    account::block(&mut j.store, &id, 0, T0).unwrap();
    assert_eq!(kept(&j.store), 0);
}
