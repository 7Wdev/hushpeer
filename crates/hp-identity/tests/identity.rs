//! M1a acceptance parts of the brief's items 4–9 for `hp-identity` (spec §4–§10).

mod common;

use common::*;
use hp_crypto::test_rng::TestRng;
use hp_crypto::{seed_from_mnemonic, SecretBytes, XwhSecretKey};
use hp_identity::account::{self, IdentityEvent, InviteOptions, RequestOutcome};
use hp_identity::lanes::Lane;
use hp_identity::manifest::{build_manifest, verify_manifest, ManifestDecision};
use hp_identity::prekey::PrekeyOutcome;
use hp_identity::{aks, keys::AccountKeys, Account, IdentityError};
use hp_platform::NoAuth;
use hp_wire::{DeviceEntry, InviteKind, Manifest};

const DAY: u64 = 86_400_000;

// ---------------------------------------------------------------------------------- item 4

#[test]
fn phrase_restore_gives_the_same_account() {
    let mut a = Node::new("restore-a", 1);
    let words = a.account.phrase(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    let mut rng = TestRng::seeded(2);
    let dir = tmpdir("restore-b");
    let mut vault = hp_platform::InMemoryVault::new(&mut rng);
    let (store_b, b) = Account::restore(&dir, words.expose_secret(), &mut vault, &mut NoAuth, &mut rng, T0 + DAY, "Again").unwrap();
    assert_eq!(b.account_id, a.account.account_id);
    assert_eq!(b.aik_pub.as_bytes(), a.account.aik_pub.as_bytes());
    assert_ne!(b.device.device_id, a.account.device.device_id, "device keys are new");
    // the restored manifest outranks the old one (A2: version floor = now)
    let (ma, _) = account::load_manifest(&a.store, &a.account.account_id).unwrap().unwrap();
    let (mb, _) = account::load_manifest(&store_b, &b.account_id).unwrap().unwrap();
    assert!(mb.version > ma.version);
    drop(store_b);
    let _ = std::fs::remove_dir_all(&dir);
    // 100 random seeds: derivation is a pure function of the seed
    let mut r = TestRng::seeded(3);
    for _ in 0..100 {
        let s = SecretBytes::<32>::random(&mut r);
        let w = hp_crypto::mnemonic_from_seed(&s);
        let back = seed_from_mnemonic(w.expose_secret()).unwrap();
        let (x, y) = (AccountKeys::derive(&s), AccountKeys::derive(&back));
        assert_eq!(x.account_id, y.account_id);
        assert_eq!(x.aik_pub.as_bytes(), y.aik_pub.as_bytes());
    }
}

fn entry(seed: u8) -> DeviceEntry {
    let mut r = TestRng::seeded(seed as u64 + 100);
    let d = hp_identity::keys::DeviceKeys::generate(&mut r, &[]);
    DeviceEntry { device_id: d.device_id, dsk_pub: Box::new(*d.dsk.verifying_key().as_bytes()), dik_pub: Box::new(*d.dik.public_key().as_bytes()), added_at: 1 }
}

#[test]
fn manifest_rules() {
    let mut a = Node::new("mf-a", 4);
    let keys = a.account.aik(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    let mut rng = TestRng::seeded(5);
    let me = a.account.device_entry(1);
    // two devices built directly with the AIK (brief decision 4)
    let two = build_manifest(&keys.aik, vec![me.clone(), entry(1)], vec![], 0, 1_000, &mut rng).unwrap();
    let m2 = verify_manifest(&two, Some(&a.account.account_id)).unwrap();
    assert_eq!(m2.devices.len(), 2);
    // forged signature
    let mut forged = two.clone();
    let n = forged.len();
    forged[n - 100] ^= 1;
    assert!(matches!(verify_manifest(&forged, None), Err(IdentityError::BadSignature)));
    let mut forged = two.clone();
    forged[2100] ^= 1; // inside a device key: signature no longer covers it
    assert!(matches!(verify_manifest(&forged, None), Err(IdentityError::BadSignature) | Err(IdentityError::BadKey)));
    // wrong account_id: expected another account, or a manifest whose id does not hash the AIK
    assert!(matches!(verify_manifest(&two, Some(&[9u8; 32])), Err(IdentityError::WrongAccountId)));
    let mut wrong = two.clone();
    wrong[2] ^= 1;
    assert!(matches!(verify_manifest(&wrong, None), Err(IdentityError::WrongAccountId)));
    // ninth device, 33rd revocation
    let nine: Vec<DeviceEntry> = (0..9).map(entry).collect();
    assert!(matches!(build_manifest(&keys.aik, nine, vec![], 0, 1, &mut rng), Err(IdentityError::TooManyDevices)));
    let rev: Vec<[u8; 16]> = (0..33u8).map(|i| [i + 1; 16]).collect();
    assert!(matches!(build_manifest(&keys.aik, vec![me.clone()], rev, 0, 1, &mut rng), Err(IdentityError::TooManyRevoked)));
    // accept: higher wins, lower rejected, equal-other is a conflict
    let mut b = Node::new("mf-b", 6);
    let v_hi = build_manifest(&keys.aik, vec![me.clone(), entry(1)], vec![], 5_000, 1, &mut rng).unwrap();
    let v_lo = build_manifest(&keys.aik, vec![me.clone()], vec![], 100, 1, &mut rng).unwrap();
    assert!(matches!(account::accept_manifest(&mut b.store, &v_hi, Some(&a.account.account_id), T0).unwrap().0, ManifestDecision::Store { .. }));
    assert!(matches!(account::accept_manifest(&mut b.store, &v_lo, None, T0), Err(IdentityError::StaleVersion { stored: 5001 })));
    assert_eq!(account::accept_manifest(&mut b.store, &v_hi, None, T0).unwrap().0, ManifestDecision::Duplicate);
    let same_v = build_manifest(&keys.aik, vec![me.clone()], vec![], 5_000, 1, &mut rng).unwrap();
    let (d, ev) = account::accept_manifest(&mut b.store, &same_v, None, T0).unwrap();
    assert_eq!(d, ManifestDecision::Conflict);
    assert_eq!(ev, Some(IdentityEvent::ManifestConflict { account_id: a.account.account_id }));
    // the same content signed again (hedged: other signature bytes) is a duplicate, not a conflict
    let resigned = build_manifest(&keys.aik, vec![me.clone(), entry(1)], vec![], 5_000, 1, &mut rng).unwrap();
    assert_ne!(resigned, v_hi, "hedged signing gives other signature bytes");
    assert_eq!(account::accept_manifest(&mut b.store, &resigned, None, T0).unwrap(), (ManifestDecision::Duplicate, None));
    // revoke device 2: it disappears; it can never return
    let cur = Manifest::decode(&v_hi).unwrap();
    let dev2 = cur.devices.iter().find(|d| d.device_id != me.device_id).unwrap().device_id;
    let revoked = hp_identity::manifest::revoke_device(&keys.aik, &cur, &dev2, 1, &mut rng).unwrap();
    match account::accept_manifest(&mut b.store, &revoked, None, T0).unwrap().0 {
        ManifestDecision::Store { removed } => assert_eq!(removed, vec![dev2]),
        other => panic!("{other:?}"),
    }
    let mut dev2_entry = entry(1);
    dev2_entry.device_id = dev2;
    let revived = build_manifest(&keys.aik, vec![me, dev2_entry], vec![], 9_000, 1, &mut rng).unwrap();
    assert!(matches!(account::accept_manifest(&mut b.store, &revived, None, T0), Err(IdentityError::RevivedDevice)));
}

#[test]
fn prekey_rotation_and_grace_over_simulated_time() {
    let mut a = Node::new("spk", 7);
    assert!(account::spk_tick(&mut a.store, &a.account, T0 + 7 * DAY - 1000, &mut a.rng).unwrap().is_none());
    let rec = account::spk_tick(&mut a.store, &a.account, T0 + 7 * DAY, &mut a.rng).unwrap().expect("rotated at 7 d");
    assert_eq!(hp_wire::PrekeyRecord::decode(&rec).unwrap().spk_id, 2);
    // previous SPK usable through the grace period, gone after
    assert!(account::own_spk_secret(&a.store, 1).unwrap().is_some());
    account::spk_tick(&mut a.store, &a.account, T0 + 14 * DAY - 1000, &mut a.rng).unwrap();
    assert!(account::own_spk_secret(&a.store, 1).unwrap().is_some(), "still in grace just before 14 d");
    // at 14 d SPK 2 is itself 7 days old: it rotates to 3, and SPK 1's grace ends
    let rec3 = account::spk_tick(&mut a.store, &a.account, T0 + 14 * DAY, &mut a.rng).unwrap().expect("rotated at 14 d");
    assert_eq!(hp_wire::PrekeyRecord::decode(&rec3).unwrap().spk_id, 3);
    assert!(account::own_spk_secret(&a.store, 1).unwrap().is_none(), "deleted at 14 d");
    assert!(account::own_spk_secret(&a.store, 2).unwrap().is_some());
    // a device off for three weeks rotates once on wake, the previous key gets its full grace
    let rec4 = account::spk_tick(&mut a.store, &a.account, T0 + 35 * DAY, &mut a.rng).unwrap().unwrap();
    assert_eq!(hp_wire::PrekeyRecord::decode(&rec4).unwrap().spk_id, 4);
    assert!(account::own_spk_secret(&a.store, 2).unwrap().is_none(), "SPK 2 superseded at 14 d, grace over at 21 d");
    assert!(account::own_spk_secret(&a.store, 3).unwrap().is_some(), "SPK 3 superseded now, in grace");
    assert!(account::spk_tick(&mut a.store, &a.account, T0 + 36 * DAY, &mut a.rng).unwrap().is_none());

    // peer side: newest created_at wins; unknown device ignored; future rejected
    let mut b = Node::new("spk-b", 8);
    let (ma, mbytes) = account::load_manifest(&a.store, &a.account.account_id).unwrap().unwrap();
    assert_eq!(ma.devices.len(), 1);
    account::accept_manifest(&mut b.store, &mbytes, Some(&a.account.account_id), T0).unwrap();
    let r1 = account::own_prekey_record(&a.store).unwrap();
    assert_eq!(account::accept_prekey(&mut b.store, &a.account.account_id, &r1, T0 + 40 * DAY).unwrap(), PrekeyOutcome::Store);
    assert_eq!(account::accept_prekey(&mut b.store, &a.account.account_id, &rec, T0 + 40 * DAY).unwrap(), PrekeyOutcome::Ignore, "older");
    let (fut, _) = hp_identity::prekey::create_spk(&a.account.device.dsk, a.account.device.device_id, 9, (T0 + 50 * DAY) / 1000, &mut a.rng).unwrap();
    assert!(matches!(account::accept_prekey(&mut b.store, &a.account.account_id, &fut, T0 + 40 * DAY), Err(IdentityError::FromFuture)));
    let other = hp_identity::keys::DeviceKeys::generate(&mut a.rng, &[]);
    let (stranger, _) = hp_identity::prekey::create_spk(&other.dsk, other.device_id, 1, T0 / 1000, &mut a.rng).unwrap();
    assert!(matches!(account::accept_prekey(&mut b.store, &a.account.account_id, &stranger, T0 + 40 * DAY), Err(IdentityError::UnknownDevice)));
}

// ---------------------------------------------------------------------------------- item 5

#[test]
fn a_single_use_link_another_own_device_made_is_never_answered_here() {
    let mut inv = Node::new("su-other", 14);
    let (id, link, bundle) = invite(&mut inv, InviteKind::SingleUse, None);
    // as a linked device stores it (M5a §4.2): made by another own device
    inv.store.conn().execute("UPDATE invite SET creator_device_id = ?1 WHERE invite_id = ?2", hp_store::sql::params![&[0xD2u8; 16][..], id]).unwrap();
    let r = Node::new("su-other-r", 15);
    let mut rng = TestRng::seeded(16);
    let q = make_request(&link, &bundle, &Req::from_node(&r, "R"), &mut rng);
    let mut op = StubOpener { opened: 0 };
    let (o, _) = account::process_request(&mut inv.store, &inv.account, &q, &mut op, T0, &mut inv.rng).unwrap();
    assert_eq!(o, RequestOutcome::Dropped("single-use invite of another own device"));
    assert_eq!(op.opened, 0, "not even decrypted");
    assert_eq!(account::contact_state(&inv.store, &r.account.account_id).unwrap(), None);
    // nor listened for or published here
    assert!(account::open_invites(&inv.store).unwrap().iter().all(|o| o.0 != id));
}

#[test]
fn single_use_first_valid_request_wins() {
    let mut inv = Node::new("su-inviter", 10);
    let (_id, link, bundle) = invite(&mut inv, InviteKind::SingleUse, None);
    let r1 = Node::new("su-r1", 11);
    let r2 = Node::new("su-r2", 12);
    let mut rng = TestRng::seeded(13);
    let q1 = make_request(&link, &bundle, &Req::from_node(&r1, "First"), &mut rng);
    let q2 = make_request(&link, &bundle, &Req::from_node(&r2, "Second"), &mut rng);
    let mut op = StubOpener { opened: 0 };
    let (o1, _) = account::process_request(&mut inv.store, &inv.account, &q1, &mut op, T0, &mut inv.rng).unwrap();
    let ack = match o1 {
        RequestOutcome::AcceptedProvisional { requester_id, ack, .. } => {
            assert_eq!(requester_id, r1.account.account_id);
            ack
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(account::contact_state(&inv.store, &r1.account.account_id).unwrap(), Some(true), "provisional (C1)");
    // the same request again gets the same acknowledgement; another requester is rejected
    assert_eq!(account::process_request(&mut inv.store, &inv.account, &q1, &mut op, T0 + 1000, &mut inv.rng).unwrap().0, RequestOutcome::ResendAck(ack));
    assert!(matches!(account::process_request(&mut inv.store, &inv.account, &q2, &mut op, T0, &mut inv.rng).unwrap().0, RequestOutcome::Dropped(_)));
    assert_eq!(op.opened, 1, "the second request is not even decrypted");
    // manifest proves the claim: contact becomes final
    let (_, mbytes) = account::load_manifest(&r1.store, &r1.account.account_id).unwrap().unwrap();
    assert_eq!(account::confirm_provisional(&mut inv.store, &r1.account.account_id, &mbytes, T0).unwrap(), Ok(None));
    assert_eq!(account::contact_state(&inv.store, &r1.account.account_id).unwrap(), Some(false));
}

/// §6.5 step 5: whoever has the link can write any account into the request, the inviter's own too.
/// Nothing is stored of that, and the link stays open for an honest one.
#[test]
fn a_request_in_the_inviters_own_name_is_dropped() {
    for kind in [InviteKind::SingleUse, InviteKind::Reusable] {
        let mut a = Node::new(&format!("own-name-{kind:?}"), 40);
        let b = Node::new(&format!("own-name-r-{kind:?}"), 41);
        let mut rng = TestRng::seeded(50);
        let mut opener = StubOpener { opened: 0 };
        let (_, link, bundle) = invite(&mut a, kind, None);
        let rows = |a: &Node| ["request", "contact", "invite_used"].map(|t| a.store.conn().query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get::<_, i64>(0)).unwrap());
        let before = rows(&a);
        let own = Req { requester_id: a.account.account_id, ..Req::from_node(&b, "Alice") };
        let req = make_request(&link, &bundle, &own, &mut rng);
        let r = account::process_request(&mut a.store, &a.account, &req, &mut opener, T0, &mut a.rng).unwrap();
        assert!(matches!(r, (RequestOutcome::Dropped("own account"), None)), "{kind:?}: {r:?}");
        assert_eq!(opener.opened, 1, "{kind:?}: control: everything before that step held");
        assert_eq!(rows(&a), before, "{kind:?}: nothing is stored");
        let req = make_request(&link, &bundle, &Req::from_node(&b, "Bob"), &mut rng);
        let r = account::process_request(&mut a.store, &a.account, &req, &mut opener, T0, &mut a.rng).unwrap();
        assert!(matches!(r.0, RequestOutcome::AcceptedProvisional { .. } | RequestOutcome::Stored { .. }), "{kind:?}: control: an honest one: {r:?}");
    }
}

#[test]
fn single_use_requires_postage_and_respects_expiry() {
    let mut inv = Node::new("su-postage", 14);
    let (_, link, bundle) = invite(&mut inv, InviteKind::SingleUse, None);
    let r = Node::new("su-postage-r", 15);
    let mut rng = TestRng::seeded(16);
    let mut q = make_request(&link, &bundle, &Req::from_node(&r, "R"), &mut rng);
    q[27] ^= 0xFF; // postage nonce
    let mut op = StubOpener { opened: 0 };
    assert_eq!(account::process_request(&mut inv.store, &inv.account, &q, &mut op, T0, &mut inv.rng).unwrap().0, RequestOutcome::Dropped("postage"));
    // after 7 days the invite expires and its prekey is deleted
    account::invite_tick(&mut inv.store, &inv.account, T0 + 7 * DAY + 60_000, &mut inv.rng).unwrap();
    let q = make_request(&link, &bundle, &Req::from_node(&r, "R"), &mut rng);
    assert!(matches!(account::process_request(&mut inv.store, &inv.account, &q, &mut op, T0 + 8 * DAY, &mut inv.rng).unwrap().0, RequestOutcome::Dropped(_)));
    assert!(account::open_link_bundle(&link, &bundle, T0 + 8 * DAY).is_err(), "the requester sees the expiry too");
}

#[test]
fn reusable_requests_need_confirmation_and_revocation_ends_them() {
    let mut inv = Node::new("ru-inviter", 20);
    let (id, link, bundle) = invite(&mut inv, InviteKind::Reusable, None);
    let rs: Vec<Node> = (0..4).map(|i| Node::new(&format!("ru-r{i}"), 21 + i)).collect();
    let mut rng = TestRng::seeded(30);
    let mut op = StubOpener { opened: 0 };
    let mut stored = vec![];
    for r in &rs[..3] {
        let q = make_request(&link, &bundle, &Req::from_node(r, "Req"), &mut rng);
        match account::process_request(&mut inv.store, &inv.account, &q, &mut op, T0, &mut inv.rng).unwrap().0 {
            RequestOutcome::Stored { lane: Lane::Others, request_id, .. } => stored.push((request_id, r.account.account_id)),
            other => panic!("{other:?}"),
        }
        assert_eq!(account::contact_state(&inv.store, &r.account.account_id).unwrap(), None, "nothing until accepted");
    }
    for (rid, who) in &stored {
        let (requester, _sid, state) = account::accept_request(&mut inv.store, rid, T0 + 1000, &mut inv.rng).unwrap();
        assert_eq!(&requester, who);
        assert!(state.starts_with(b"stub-session-state:"));
        assert_eq!(account::contact_state(&inv.store, who).unwrap(), Some(true));
    }
    // requesters cannot see each other's reply keys: each one is only inside its own encrypted body;
    // nothing the inviter stores in the clear contains them
    let keys: Vec<[u8; 32]> = rs[..3].iter().map(|r| Req::from_node(r, "x").reply_key).collect();
    let files: Vec<u8> = std::fs::read_dir(&inv.dir).unwrap().flatten().flat_map(|e| std::fs::read(e.path()).unwrap_or_default()).collect();
    for k in &keys {
        assert!(!files.windows(32).any(|w| w == k));
    }
    account::revoke_invite(&mut inv.store, id, T0 + 2000).unwrap();
    let q4 = make_request(&link, &bundle, &Req::from_node(&rs[3], "Fourth"), &mut rng);
    assert!(matches!(account::process_request(&mut inv.store, &inv.account, &q4, &mut op, T0 + 3000, &mut inv.rng).unwrap().0, RequestOutcome::Dropped(_)));
    // even bypassing the invite state, the setup cannot be opened: the prekeys are gone
    let req = hp_wire::ContactRequest::decode(&q4).unwrap();
    let prekeys: Vec<(u32, XwhSecretKey)> = vec![];
    let psk = SecretBytes::from_array([0u8; 32]);
    let keys = hp_identity::SetupKeys { prekeys: &prekeys, dik: &inv.account.device.dik, psk: &psk };
    assert!(hp_identity::SetupOpener::open(&mut op, &req.setup, &keys).is_none());
}

// ---------------------------------------------------------------------------------- item 6

/// Gives `a` and `b` a common contact `c` (same address key set on both sides).
fn share_contact(a: &mut Node, b: &mut Node, c_id: [u8; 32], rng: &mut TestRng) {
    let set = aks::generate(1, 1, 1, true, 0, rng).set;
    let enc = set.encode().unwrap();
    account::add_contact(&mut a.store, &c_id, "Carol", &hp_wire::AddressKeySet::decode(&enc).unwrap(), T0, rng).unwrap();
    account::add_contact(&mut b.store, &c_id, "Carol", &hp_wire::AddressKeySet::decode(&enc).unwrap(), T0, rng).unwrap();
}

#[test]
fn mutual_contact_and_access_word_reach_known() {
    let mut inv = Node::new("mc-inviter", 40);
    let (_, link, bundle) = invite(&mut inv, InviteKind::Reusable, None);
    let mut friend = Node::new("mc-friend", 41);
    let mut rng = TestRng::seeded(42);
    share_contact(&mut inv, &mut friend, [0xCC; 32], &mut rng);
    let mut op = StubOpener { opened: 0 };
    let q = make_request(&link, &bundle, &Req::from_node(&friend, "Friend"), &mut rng);
    match account::process_request(&mut inv.store, &inv.account, &q, &mut op, T0, &mut inv.rng).unwrap().0 {
        RequestOutcome::Stored { lane, matched, .. } => {
            assert_eq!(lane, Lane::Known);
            assert_eq!(matched, vec![[0xCC; 32]]);
        }
        other => panic!("{other:?}"),
    }
    // access word on another link
    let (_, link2, bundle2) = invite(&mut inv, InviteKind::Reusable, Some("sesame"));
    let stranger = Node::new("mc-stranger", 43);
    let mut r = Req::from_node(&stranger, "Stranger");
    r.access_word = Some("sesame");
    let q = make_request(&link2, &bundle2, &r, &mut rng);
    assert!(matches!(account::process_request(&mut inv.store, &inv.account, &q, &mut op, T0, &mut inv.rng).unwrap().0, RequestOutcome::Stored { lane: Lane::Known, .. }));
    r.access_word = Some("wrong");
    r.reply_key = [7; 32];
    let q = make_request(&link2, &bundle2, &r, &mut rng);
    assert!(matches!(account::process_request(&mut inv.store, &inv.account, &q, &mut op, T0, &mut inv.rng).unwrap().0, RequestOutcome::Stored { lane: Lane::Others, .. }));
}

#[test]
fn junk_never_displaces_known_and_eviction_is_lowest_work_then_oldest() {
    let mut inv = Node::new("junk-inviter", 50);
    let (id, link, bundle) = invite(&mut inv, InviteKind::Reusable, None);
    let mut friend = Node::new("junk-friend", 51);
    let mut rng = TestRng::seeded(52);
    share_contact(&mut inv, &mut friend, [0xDD; 32], &mut rng);
    let mut op = StubOpener { opened: 0 };
    let q = make_request(&link, &bundle, &Req::from_node(&friend, "Friend"), &mut rng);
    let known_id = match account::process_request(&mut inv.store, &inv.account, &q, &mut op, T0, &mut inv.rng).unwrap().0 {
        RequestOutcome::Stored { lane: Lane::Known, request_id, .. } => request_id,
        other => panic!("{other:?}"),
    };
    // 10 000 junk requests: valid postage, garbage setup (they fail at step 4)
    let tag = hp_identity::invite::InviteSecrets::derive(&SecretBytes::from_array(*link.seed.expose_secret())).invite_tag;
    // The junk claims a work level it never solved: minting real work for 10 000 requests would
    // take hours, and junk this cheap is what a flooder sends. It fails at step 4 (the setup does
    // not open) before any Argon2id evaluation.
    let mut dropped = 0u32;
    let n_junk = 10_000u32;
    for i in 0..n_junk {
        let mut setup = vec![0xA5u8; 2148];
        setup[..4].copy_from_slice(&i.to_be_bytes());
        let mut r = hp_wire::ContactRequest { kind: InviteKind::Reusable, invite_tag: tag, work_level: 5, work_nonce: u64::from(i), postage_nonce: 0, setup };
        let p = hp_crypto::postage_mint(&r.request_id().unwrap(), 12).unwrap();
        r.postage_nonce = u64::from_be_bytes(p);
        let out = account::process_request(&mut inv.store, &inv.account, &r.encode().unwrap(), &mut op, T0 + 1000, &mut inv.rng).unwrap().0;
        assert!(matches!(out, RequestOutcome::Dropped(_)));
        dropped += 1;
    }
    assert_eq!(dropped, n_junk);
    let still: i64 = inv.store.conn().query_row("SELECT count(*) FROM request WHERE request_id = ?1 AND lane = 1", [&known_id[..]], |r| r.get(0)).unwrap();
    assert_eq!(still, 1, "the Known request survived");
    let _ = id;
}

#[test]
fn others_eviction_order_and_replacement_by_the_same_device_only() {
    // Eviction is exercised with the real 5000-entry limit replaced by filling the lane's byte
    // budget is impractical in a test (each admission costs ~32 Argon2id evaluations). The
    // ordering itself is checked here on a full lane built from a handful of real requests whose
    // stored size is inflated to the 25 MiB budget.
    let mut inv = Node::new("evict", 60);
    let (id, link, bundle) = invite(&mut inv, InviteKind::Reusable, None);
    let mut rng = TestRng::seeded(61);
    let mut op = StubOpener { opened: 0 };
    let rs: Vec<Node> = (0..4).map(|i| Node::new(&format!("evict-r{i}"), 62 + i)).collect();
    let mut ids = vec![];
    for (i, r) in rs[..3].iter().enumerate() {
        let mut q = Req::from_node(r, "R");
        q.work = if i == 1 { 6 } else { 5 };
        let req = make_request(&link, &bundle, &q, &mut rng);
        match account::process_request(&mut inv.store, &inv.account, &req, &mut op, T0 + i as u64 * 1000, &mut inv.rng).unwrap().0 {
            RequestOutcome::Stored { request_id, .. } => ids.push(request_id),
            other => panic!("{other:?}"),
        }
    }
    // inflate the stored sizes so the lane is at its 25 MiB budget
    inv.store.conn().execute("UPDATE request SET size = 9000000 WHERE invite_id = ?1", [id]).unwrap();
    // a new w = 5 request evicts the lowest (w = 5, oldest): ids[0]
    let req = make_request(&link, &bundle, &Req::from_node(&rs[3], "R4"), &mut rng);
    match account::process_request(&mut inv.store, &inv.account, &req, &mut op, T0 + 10_000, &mut inv.rng).unwrap().0 {
        RequestOutcome::Stored { evicted: true, .. } => {}
        other => panic!("{other:?}"),
    }
    let left: Vec<Vec<u8>> = {
        let mut st = inv.store.conn().prepare("SELECT request_id FROM request ORDER BY arrival_ms").unwrap();
        st.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
    };
    assert!(!left.contains(&ids[0].to_vec()), "lowest work, oldest evicted");
    assert!(left.contains(&ids[1].to_vec()) && left.contains(&ids[2].to_vec()));

    // C2: an attacker claiming rs[1]'s id with its own DIK is a separate entry and never
    // replaces rs[1]'s request
    let attacker = Node::new("evict-attacker", 70);
    let mut q = Req::from_node(&attacker, "Mallory");
    q.requester_id = rs[1].account.account_id;
    q.work = 7;
    inv.store.conn().execute("UPDATE request SET size = 1000 WHERE invite_id = ?1", [id]).unwrap();
    let req = make_request(&link, &bundle, &q, &mut rng);
    match account::process_request(&mut inv.store, &inv.account, &req, &mut op, T0 + 20_000, &mut inv.rng).unwrap().0 {
        RequestOutcome::Stored { replaced: false, .. } => {}
        other => panic!("{other:?}"),
    }
    let victim: i64 = inv.store.conn().query_row("SELECT count(*) FROM request WHERE request_id = ?1", [&ids[1][..]], |r| r.get(0)).unwrap();
    assert_eq!(victim, 1, "the victim's request is untouched");
    // the victim's own retry at a higher level does replace its entry
    let mut q = Req::from_node(&rs[1], "R2");
    q.work = 7;
    let req = make_request(&link, &bundle, &q, &mut rng);
    match account::process_request(&mut inv.store, &inv.account, &req, &mut op, T0 + 30_000, &mut inv.rng).unwrap().0 {
        RequestOutcome::Stored { replaced: true, .. } => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_false_claim_is_dropped_at_the_manifest_check() {
    // C1: Mallory shares a contact with the inviter and claims Bob's account id. The request
    // reaches Known (her tokens are valid for her own id… so she computes them for Bob's id,
    // which she can because she holds Carol's intro key).
    let mut inv = Node::new("c1-inviter", 80);
    let (_, link, bundle) = invite(&mut inv, InviteKind::Reusable, None);
    let mut mallory = Node::new("c1-mallory", 81);
    let bob = Node::new("c1-bob", 82);
    let mut rng = TestRng::seeded(83);
    share_contact(&mut inv, &mut mallory, [0xEE; 32], &mut rng);
    let mut q = Req::from_node(&mallory, "Bob");
    q.requester_id = bob.account.account_id;
    let req = make_request(&link, &bundle, &q, &mut rng);
    let mut op = StubOpener { opened: 0 };
    let rid = match account::process_request(&mut inv.store, &inv.account, &req, &mut op, T0, &mut inv.rng).unwrap().0 {
        RequestOutcome::Stored { lane: Lane::Known, request_id, .. } => request_id,
        other => panic!("{other:?}"),
    };
    account::accept_request(&mut inv.store, &rid, T0 + 1, &mut inv.rng).unwrap();
    assert_eq!(account::contact_state(&inv.store, &bob.account.account_id).unwrap(), Some(true));
    // Mallory cannot produce Bob's manifest listing her device; Bob's real manifest does not list it
    let (_, bob_manifest) = account::load_manifest(&bob.store, &bob.account.account_id).unwrap().unwrap();
    let r = account::confirm_provisional(&mut inv.store, &bob.account.account_id, &bob_manifest, T0 + 2).unwrap();
    assert_eq!(r, Err(IdentityEvent::RequestIdentityMismatch { claimed: bob.account.account_id }));
    assert_eq!(account::contact_state(&inv.store, &bob.account.account_id).unwrap(), None, "deleted");
    let sessions: i64 = inv.store.conn().query_row("SELECT count(*) FROM session", [], |r| r.get(0)).unwrap();
    let messages: i64 = inv.store.conn().query_row("SELECT count(*) FROM message", [], |r| r.get(0)).unwrap();
    assert_eq!((sessions, messages), (0, 0), "nothing kept, nothing shown");
}

#[test]
fn provisional_contacts_expire() {
    let mut inv = Node::new("prov-exp", 90);
    let (_, link, bundle) = invite(&mut inv, InviteKind::SingleUse, None);
    let r = Node::new("prov-exp-r", 91);
    let mut rng = TestRng::seeded(92);
    let q = make_request(&link, &bundle, &Req::from_node(&r, "R"), &mut rng);
    let mut op = StubOpener { opened: 0 };
    account::process_request(&mut inv.store, &inv.account, &q, &mut op, T0, &mut inv.rng).unwrap();
    assert_eq!(account::provisional_tick(&mut inv.store, T0 + 7 * DAY - 1).unwrap().len(), 0);
    assert_eq!(account::provisional_tick(&mut inv.store, T0 + 7 * DAY).unwrap().len(), 1);
    assert_eq!(account::contact_state(&inv.store, &r.account.account_id).unwrap(), None);
}

#[test]
fn flood_enters_protected_mode_and_raises_min_work() {
    let mut inv = Node::new("flood", 100);
    let (id, link, bundle) = invite(&mut inv, InviteKind::Reusable, None);
    let mut rng = TestRng::seeded(101);
    let mut op = StubOpener { opened: 0 };
    let r = Node::new("flood-r", 102);
    let mut events = vec![];
    for i in 0..21u8 {
        let mut q = Req::from_node(&r, "R");
        q.reply_key = [i + 1; 32];
        q.requester_id[0] = i; // 21 different claimed requesters
        let req = make_request(&link, &bundle, &q, &mut rng);
        let (o, ev) = account::process_request(&mut inv.store, &inv.account, &req, &mut op, T0 + u64::from(i) * 60_000, &mut inv.rng).unwrap();
        assert!(matches!(o, RequestOutcome::Stored { lane: Lane::Others, .. }), "{o:?}");
        events.extend(ev);
    }
    assert_eq!(events, vec![IdentityEvent::InviteFlood { invite_id: id }], "entered on the 21st");
    assert_eq!(account::invite_protection(&inv.store, id).unwrap(), (true, 8));
    // the rebuilt bundle advertises min_work 8; a w = 5 request is still accepted for 24 h
    let b2 = account::invite_bundle_sealed(&inv.store, id).unwrap();
    assert_eq!(account::open_link_bundle(&link, &b2, T0).unwrap().bundle.min_work, 8);
    // 72 quiet hours after the last-24 count falls below half the trigger: protection ends
    let mut t = T0;
    let mut left = false;
    for h in 1..200u64 {
        t = T0 + h * 3_600_000;
        account::flood_tick(&mut inv.store, &inv.account, t, &mut inv.rng).unwrap();
        if !account::invite_protection(&inv.store, id).unwrap().0 {
            left = true;
            break;
        }
    }
    assert!(left, "left protected mode");
    assert!((t - T0) / 3_600_000 >= 72 + 24 - 1, "not before 72 quiet hours");
    assert_eq!(account::invite_protection(&inv.store, id).unwrap(), (false, 5));
}

// ---------------------------------------------------------------------------------- item 7

#[test]
fn same_name_label() {
    let mut inv = Node::new("names", 110);
    let mut rng = TestRng::seeded(111);
    let set = aks::generate(1, 1, 1, true, 0, &mut rng).set;
    account::add_contact(&mut inv.store, &[0x11; 32], "PayPal", &set, T0, &mut rng).unwrap();
    assert_eq!(account::same_name_as(&inv.store, "names", "PayPaI").unwrap(), Some(account::SameName::Contact([0x11; 32])));
    assert_eq!(account::same_name_as(&inv.store, "names", "na\u{200B}mes").unwrap(), Some(account::SameName::Own));
    assert_eq!(account::same_name_as(&inv.store, "names", "Anne").unwrap(), None);
}

// ---------------------------------------------------------------------------------- item 8

#[test]
fn blocking_rotates_keys_once_per_hour_and_drops_requests() {
    let mut me = Node::new("block", 120);
    let mut rng = TestRng::seeded(121);
    for i in 1..=4u8 {
        let set = aks::generate(1, 1, 1, true, 0, &mut rng).set;
        account::add_contact(&mut me.store, &[i; 32], &format!("C{i}"), &set, T0, &mut rng).unwrap();
    }
    let before = account::own_aks(&me.store, &me.account).unwrap();
    account::block(&mut me.store, &[1; 32], 1, T0).unwrap();
    let rot = account::rotation_tick(&mut me.store, &me.account, T0, &mut me.rng).unwrap().expect("rotates");
    assert_eq!(rot.aks.aks_version, aks::next_version(before.aks_version, T0).unwrap(), "max(v + 1, now_s)");
    assert_ne!(rot.aks.tag_key.expose_secret(), before.tag_key.expose_secret());
    assert_ne!(rot.aks.addr_key.expose_secret(), before.addr_key.expose_secret());
    assert_eq!(rot.notify, vec![[2; 32], [3; 32], [4; 32]], "one notice per remaining contact");
    // the own row keeps its beacon_seed and gets a fresh beacon key (M5a §7.4); contacts see the
    // public set only
    let own = account::own_aks_full(&me.store, &me.account).unwrap();
    assert!(aks::check_own(&own));
    assert_eq!(own.set.beacon_pub, rot.aks.beacon_pub);
    assert_ne!(rot.aks.beacon_pub, before.beacon_pub);
    let pub_only = account::load_aks(&me.store, &me.account.account_id, rot.aks.aks_version).unwrap().unwrap();
    assert_eq!(pub_only.encode().unwrap(), rot.aks.encode().unwrap());
    // two more blocks 10 and 20 minutes later: one rotation, at +1 h
    account::block(&mut me.store, &[2; 32], 1, T0 + 600_000).unwrap();
    assert!(account::rotation_tick(&mut me.store, &me.account, T0 + 600_000, &mut me.rng).unwrap().is_none());
    account::block(&mut me.store, &[3; 32], 1, T0 + 1_200_000).unwrap();
    assert!(account::rotation_tick(&mut me.store, &me.account, T0 + 3_599_999, &mut me.rng).unwrap().is_none());
    let rot2 = account::rotation_tick(&mut me.store, &me.account, T0 + 3_600_000, &mut me.rng).unwrap().expect("batched rotation");
    assert_eq!(rot2.notify, vec![[4; 32]]);
    assert!(account::rotation_tick(&mut me.store, &me.account, T0 + 3_700_000, &mut me.rng).unwrap().is_none());
    // the old set is kept for listening for 4 epochs, then its keys go
    assert!(account::load_aks(&me.store, &me.account.account_id, 1).unwrap().is_some());
    account::rotation_tick(&mut me.store, &me.account, T0 + 6 * DAY, &mut me.rng).unwrap();
    assert!(account::load_aks(&me.store, &me.account.account_id, 1).unwrap().is_none());
    // a blocked account's request is dropped in the Blocked lane
    let (_, link, bundle) = invite(&mut me, InviteKind::Reusable, None);
    let blocked = Node::new("block-r", 122);
    account::block(&mut me.store, &blocked.account.account_id, 3, T0).unwrap();
    let q = make_request(&link, &bundle, &Req::from_node(&blocked, "B"), &mut rng);
    let mut op = StubOpener { opened: 0 };
    assert_eq!(account::process_request(&mut me.store, &me.account, &q, &mut op, T0, &mut me.rng).unwrap().0, RequestOutcome::Blocked);
}

/// M4 §6.1: from a block until the next own set stands, whoever was blocked knows the set, so the
/// device follows nobody's word that something is held under its tags. The same after a block that
/// another own device made, whose set hasn't come yet.
#[test]
fn the_own_set_is_known_outside_from_a_block_until_the_next_one() {
    let mut me = Node::new("known", 123);
    let mut rng = TestRng::seeded(124);
    for i in 1..=2u8 {
        let set = aks::generate(1, 1, 1, true, 0, &mut rng).set;
        account::add_contact(&mut me.store, &[i; 32], &format!("C{i}"), &set, T0, &mut rng).unwrap();
    }
    let known = |n: &Node| account::own_set_is_known_outside(&n.store, &n.account.account_id).unwrap();
    assert!(!known(&me), "a new account's set");
    account::block(&mut me.store, &[1; 32], 1, T0 + 1_000).unwrap();
    assert!(known(&me), "blocked, and the set still stands");
    account::rotation_tick(&mut me.store, &me.account, T0 + 1_000, &mut me.rng).unwrap().expect("rotates");
    assert!(!known(&me), "the new set stands");
    // a second block within the hour waits for its rotation
    account::block(&mut me.store, &[2; 32], 1, T0 + 600_000).unwrap();
    assert!(account::rotation_tick(&mut me.store, &me.account, T0 + 600_000, &mut me.rng).unwrap().is_none());
    assert!(known(&me), "the rotation waits for its hour, the blocked account doesn't");
    account::rotation_tick(&mut me.store, &me.account, T0 + 3_601_000, &mut me.rng).unwrap().expect("rotates");
    assert!(!known(&me));
    // another own device's block came by sync: no rotation is due here
    me.store.conn().execute("INSERT INTO blocklist (account_id, blocked_ms, source) VALUES (?1, ?2, 1)", hp_store::sql::params![&[3u8; 32][..], (T0 + 4_000_000) as i64]).unwrap();
    assert!(known(&me), "its set hasn't come yet");
}

// ---------------------------------------------------------------------------------- item 9

#[test]
fn no_identity_plaintext_in_files() {
    let mut a = Node::new("scan", 130);
    let root = a.account.root_seed(&a.store, &mut a.vault, &mut NoAuth).unwrap();
    let dsk = *a.account.device.dsk_seed.expose_secret();
    let dik = *a.account.device.dik.expose_seed();
    let (_, link, _) = invite(&mut a, InviteKind::Reusable, Some("sesame"));
    let seed = *link.seed.expose_secret();
    let name = a.account.display_name.clone();
    let dir = a.dir.clone();
    a.store.checkpoint(T0).unwrap();
    let files: Vec<u8> = std::fs::read_dir(&dir).unwrap().flatten().flat_map(|e| std::fs::read(e.path()).unwrap_or_default()).collect();
    for (what, bytes) in [("root seed", &root.expose_secret()[..]), ("DSK seed", &dsk[..32]), ("DIK seed", &dik[..]), ("invite seed", &seed[..]), ("name", name.as_bytes())] {
        assert!(!files.windows(bytes.len()).any(|w| w == bytes), "{what} found in a file");
    }
    // the sealed device keys load back
    let back = Account::load(&a.store).unwrap();
    assert_eq!(back.account_id, a.account.account_id);
    assert_eq!(back.device.dik.expose_seed(), &dik);
    let _ = InviteOptions::default();
}

// M5a §7.3: an invite label over `INVITE_LABEL_MAX` bytes is refused when the invite is made, never cut.
#[test]
fn an_invite_label_over_64_bytes_is_refused() {
    let mut a = Node::new("label", 41);
    let max = hp_wire::consts::INVITE_LABEL_MAX;
    let fits = "é".repeat(max / 2);
    assert_eq!(fits.len(), max);
    let (id, _) = account::create_invite(&mut a.store, &a.account, InviteKind::Reusable, InviteOptions { label: Some(&fits), ..Default::default() }, T0, &mut a.rng).unwrap();
    let kept: String = a.store.conn().query_row("SELECT label FROM invite WHERE invite_id = ?1", [id], |r| r.get(0)).unwrap();
    assert_eq!(kept, fits);
    let long = format!("{fits}x");
    let n: i64 = a.store.conn().query_row("SELECT count(*) FROM invite", [], |r| r.get(0)).unwrap();
    for kind in [InviteKind::Reusable, InviteKind::SingleUse] {
        let e = account::create_invite(&mut a.store, &a.account, kind, InviteOptions { label: Some(&long), ..Default::default() }, T0, &mut a.rng);
        assert!(matches!(e, Err(IdentityError::InvalidInput(_))), "{kind:?}");
    }
    let after: i64 = a.store.conn().query_row("SELECT count(*) FROM invite", [], |r| r.get(0)).unwrap();
    assert_eq!(after, n, "nothing was stored");
}

/// M5a §7.7 (`identity_pending`; the PC agent's review point B1): the caller's statement runs
/// inside the transaction that applies a received object, so the two are committed together or
/// not at all, and it does not run when the object changes nothing.
#[test]
fn the_callers_statement_is_committed_with_what_an_object_changes() {
    use std::cell::Cell;
    let mut a = Node::new("in-apply-a", 90);
    let mut b = Node::new("in-apply-b", 91);
    let own = a.account.account_id;
    let ran = Cell::new(0);
    let ok = |_: &hp_store::sql::Transaction<'_>| {
        ran.set(ran.get() + 1);
        Ok(())
    };
    let fail = |_: &hp_store::sql::Transaction<'_>| Err(hp_store::sql::Error::InvalidQuery);
    let (_, mbytes) = account::load_manifest(&a.store, &own).unwrap().unwrap();
    // a failing statement takes the manifest with it
    assert!(account::accept_manifest_in(&mut b.store, &mbytes, Some(&own), T0, Some(&fail)).is_err());
    assert!(account::load_manifest(&b.store, &own).unwrap().is_none(), "rolled back with the statement");
    assert!(matches!(account::accept_manifest_in(&mut b.store, &mbytes, Some(&own), T0, Some(&ok)).unwrap().0, ManifestDecision::Store { .. }));
    assert_eq!(ran.get(), 1);
    assert!(account::load_manifest(&b.store, &own).unwrap().is_some());
    // a duplicate changes nothing: the statement does not run
    assert_eq!(account::accept_manifest_in(&mut b.store, &mbytes, Some(&own), T0, Some(&ok)).unwrap().0, ManifestDecision::Duplicate);
    assert_eq!(ran.get(), 1);
    // the same for a prekey record
    let rec = account::own_prekey_record(&a.store).unwrap();
    let spk = |s: &hp_store::Store| s.conn().query_row("SELECT count(*) FROM prekey WHERE account_id = ?1", [&own[..]], |r| r.get::<_, i64>(0)).unwrap();
    assert!(account::accept_prekey_in(&mut b.store, &own, &rec, T0, Some(&fail)).is_err());
    assert_eq!(spk(&b.store), 0);
    assert_eq!(account::accept_prekey_in(&mut b.store, &own, &rec, T0, Some(&ok)).unwrap(), PrekeyOutcome::Store);
    assert_eq!((ran.get(), spk(&b.store)), (2, 1));
    assert_ne!(account::accept_prekey_in(&mut b.store, &own, &rec, T0, Some(&ok)).unwrap(), PrekeyOutcome::Store);
    assert_eq!(ran.get(), 2);
    // a claim proven, in the transaction that makes the contact final
    let (_, link, bundle) = invite(&mut a, InviteKind::SingleUse, None);
    let r = Node::new("in-apply-r", 92);
    let q = make_request(&link, &bundle, &Req::from_node(&r, "R"), &mut TestRng::seeded(93));
    let mut op = StubOpener { opened: 0 };
    assert!(matches!(account::process_request(&mut a.store, &a.account, &q, &mut op, T0, &mut a.rng).unwrap().0, RequestOutcome::AcceptedProvisional { .. }));
    let rid = r.account.account_id;
    let (_, rbytes) = account::load_manifest(&r.store, &rid).unwrap().unwrap();
    let c = account::unproven(&a.store).unwrap()[0].contact;
    assert!(account::confirm_claim_in(&mut a.store, &c, &rbytes, T0, Some(&fail)).is_err());
    assert_eq!(account::contact_state(&a.store, &c).unwrap(), Some(true), "still a claim");
    assert_eq!(account::confirm_claim_in(&mut a.store, &c, &rbytes, T0, Some(&ok)).unwrap().unwrap().proven.len(), 1);
    assert_eq!((ran.get(), account::contact_state(&a.store, &rid).unwrap()), (3, Some(false)));
    // one that its manifest does not prove goes, in the transaction that carries the statement
    let (_, link, bundle) = invite(&mut a, InviteKind::SingleUse, None);
    let x = Node::new("in-apply-x", 94);
    let q = make_request(&link, &bundle, &Req::from_node(&x, "X"), &mut TestRng::seeded(95));
    assert!(matches!(account::process_request(&mut a.store, &a.account, &q, &mut op, T0, &mut a.rng).unwrap().0, RequestOutcome::AcceptedProvisional { .. }));
    let c = account::unproven(&a.store).unwrap()[0].contact;
    assert!(account::confirm_claim_in(&mut a.store, &c, &rbytes, T0, Some(&fail)).is_err());
    assert_eq!(account::contact_state(&a.store, &c).unwrap(), Some(true), "still a claim");
    assert!(account::confirm_claim_in(&mut a.store, &c, &rbytes, T0, Some(&ok)).unwrap().is_err());
    assert_eq!((ran.get(), account::contact_state(&a.store, &c).unwrap()), (4, None));
}

/// M5a §7.7 (orch's ruling 7812318125: a contact request waits in `identity_pending` too): the
/// caller's statement runs in the transaction that accepts a single-use request, and not for the
/// same request again (its acknowledgement is re-sent) nor for one refused.
#[test]
fn the_callers_statement_is_committed_with_an_accepted_request() {
    use std::cell::Cell;
    let mut a = Node::new("in-req-a", 94);
    let ran = Cell::new(0);
    let ok = |_: &hp_store::sql::Transaction<'_>| {
        ran.set(ran.get() + 1);
        Ok(())
    };
    let fail = |_: &hp_store::sql::Transaction<'_>| Err(hp_store::sql::Error::InvalidQuery);
    let (_, link, bundle) = invite(&mut a, InviteKind::SingleUse, None);
    let r = Node::new("in-req-r", 95);
    let rid = r.account.account_id;
    let q = make_request(&link, &bundle, &Req::from_node(&r, "R"), &mut TestRng::seeded(96));
    let mut op = StubOpener { opened: 0 };
    // a failing statement takes the provisional contact and the used invite with it
    assert!(account::process_request_in(&mut a.store, &a.account, &q, &mut op, T0, &mut a.rng, Some(&fail)).is_err());
    assert!(account::unproven(&a.store).unwrap().is_empty(), "rolled back with the statement");
    let ack = match account::process_request_in(&mut a.store, &a.account, &q, &mut op, T0, &mut a.rng, Some(&ok)).unwrap().0 {
        RequestOutcome::AcceptedProvisional { ack, .. } => ack,
        other => panic!("{other:?}"),
    };
    let claims = account::unproven(&a.store).unwrap();
    assert_eq!((ran.get(), claims.len(), claims[0].account), (1, 1, rid));
    // the same request again changes nothing: the statement does not run
    assert_eq!(account::process_request_in(&mut a.store, &a.account, &q, &mut op, T0, &mut a.rng, Some(&ok)).unwrap().0, RequestOutcome::ResendAck(ack));
    assert_eq!(ran.get(), 1);
}

/// Orch's ruling 7985128225: the user's own acceptance of a request on a reusable link carries the
/// caller's statement, which can name the session before it is made.
#[test]
fn the_callers_statement_is_committed_with_the_users_acceptance() {
    use std::cell::Cell;
    let mut a = Node::new("in-ans-a", 97);
    let ran = Cell::new(0);
    let ok = |_: &hp_store::sql::Transaction<'_>| {
        ran.set(ran.get() + 1);
        Ok(())
    };
    let fail = |_: &hp_store::sql::Transaction<'_>| Err(hp_store::sql::Error::InvalidQuery);
    let (_, link, bundle) = invite(&mut a, InviteKind::Reusable, None);
    let r = Node::new("in-ans-r", 98);
    let who = r.account.account_id;
    let q = make_request(&link, &bundle, &Req::from_node(&r, "R"), &mut TestRng::seeded(99));
    let mut op = StubOpener { opened: 0 };
    let id = match account::process_request(&mut a.store, &a.account, &q, &mut op, T0, &mut a.rng).unwrap().0 {
        RequestOutcome::Stored { request_id, .. } => request_id,
        other => panic!("{other:?}"),
    };
    let named = account::request_session(&a.store, &id).unwrap();
    // a failing statement takes the acceptance with it: the request still waits for the user
    assert!(account::accept_request_in(&mut a.store, &id, T0 + 1, &mut a.rng, Some(&fail)).is_err());
    assert!(account::unproven(&a.store).unwrap().is_empty(), "rolled back with the statement");
    let sessions = |a: &Node| a.store.conn().query_row("SELECT count(*) FROM session", [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(sessions(&a), 0);
    assert_eq!(account::request_session(&a.store, &id).unwrap(), named);
    let (requester, sid, _) = account::accept_request_in(&mut a.store, &id, T0 + 1, &mut a.rng, Some(&ok)).unwrap();
    assert_eq!((requester, sid), (who, named));
    let claims = account::unproven(&a.store).unwrap();
    assert_eq!((ran.get(), sessions(&a), claims.len(), claims[0].account), (1, 1, 1, who));
    // nothing left to accept: the statement does not run
    assert!(account::accept_request_in(&mut a.store, &id, T0 + 2, &mut a.rng, Some(&ok)).is_err());
    assert_eq!(ran.get(), 1);
}
