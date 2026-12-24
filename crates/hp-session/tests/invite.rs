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
    };
    let body = body.encode(link.kind).unwrap();
    let mut body_arr = [0u8; hp_wire::consts::REQUEST_BODY_LEN];
    body_arr.copy_from_slice(&body);
    let spk = hp_crypto::XwhPublicKey::from_bytes(&ob.bundle.prekey_pub).unwrap();
    let dik_b = hp_crypto::XWingPublicKey::from_bytes(&ob.bundle.dik_pub).unwrap();
    let to = SetupTo { mode: SetupMode::Invite, peer_account: link.account_id, peer_device: ob.bundle.device_id, spk_id: ob.bundle.prekey_id, spk: &spk, dik_b: &dik_b, psk: Some(&sec.psk), body: Some(&body_arr), number: 1, known: 0 };
    let (sess, setup_bytes) = setup::initiate(&r.account.account_id, &r.account.device.device_id, &r.account.device.dik, &to, None, T0, &mut r.rng, &mut NoTrace).unwrap();
    assert_eq!(setup_bytes.len(), hp_wire::consts::SETUP_INVITE_LEN, "invite setup size (C2)");
    assert_eq!(setup_bytes.len(), 9_296, "invite setup at suite 0x02");
    let w = if reusable { ob.bundle.min_work } else { 0 };
    let (req, _) = build_request(link.kind, sec.invite_tag, w, setup_bytes).unwrap();
    assert_eq!(req.len(), hp_wire::consts::CONTACT_REQUEST_LEN, "contact request size (C2)");
    assert_eq!(req.len(), 9_326, "contact request at suite 0x02");
    (req, sess)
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
