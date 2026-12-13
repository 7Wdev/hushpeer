//! M5a §6.3: the live reintroduction handshake, both sides, with every check.

use hp_crypto::test_rng::TestRng;
use hp_identity::reintro::*;
use hp_identity::IdentityError;
use hp_wire::beacon::ObjectRef;
use hp_wire::consts::LINK_HELLO_RATE;
use hp_wire::reintro::{msg_type, ReintroMsg};
use hp_wire::session::{SetupMessage, SetupMode};
use hp_wire::SecretKey32;

fn oref() -> ObjectRef {
    ObjectRef { object_key: SecretKey32::from_bytes([0x71; 32]), object_hash: [0x72; 32], piece_count: 3 }
}

fn setup() -> Box<SetupMessage> {
    let m = SetupMode::Contact;
    Box::new(SetupMessage {
        mode: m,
        prekey_id: 7,
        ek_a: std::array::from_fn(|i| i as u8),
        ct_s: Box::new(std::array::from_fn(|i| (i * 3) as u8)),
        ct_d: Box::new(std::array::from_fn(|i| (i * 5) as u8)),
        e: (0..m.e_len()).map(|i| (i * 7 + 4) as u8).collect(),
        f: Box::new(std::array::from_fn(|i| (i * 11) as u8)),
    })
}

fn secret(b: u8) -> SecretKey32 {
    SecretKey32::from_bytes([b; 32])
}

/// C's keys for `n` contacts; the pair's secret is contact `at`'s.
fn contacts(n: usize, at: usize, pair: &SecretKey32) -> Vec<PairKey> {
    (0..n).map(|i| if i == at { PairKey::new(pair) } else { PairKey::new(&secret(100 + i as u8)) }).collect()
}

fn hs(setup_sent: Option<Box<SetupMessage>>) {
    let mut rng = TestRng::seeded(1);
    let pair = secret(7);
    let lb = link_binding(&[9; 32]);
    let (mut r, (t, hello)) = Reintroducer::start(&pair, lb, &mut rng).unwrap();
    assert_eq!(t, msg_type::HELLO);
    let keys = contacts(50, 31, &pair);
    let (i, mut c, (t, proof)) = Responder::on_hello(&keys, lb, t, &hello, &mut rng).unwrap();
    assert_eq!((i, t), (31, msg_type::PROOF));
    let (t, offer) = r.on_proof(t, &proof, &oref()).unwrap();
    assert_eq!(t, msg_type::OFFER);
    let got = c.on_offer(t, &offer).unwrap();
    assert_eq!(got.object_key.expose_secret(), &[0x71; 32]);
    assert_eq!((got.object_hash, got.piece_count), ([0x72; 32], 3));
    let expect = setup_sent.as_ref().map(|s| s.encode().unwrap());
    let (t, answer) = c.answer(setup_sent).unwrap();
    assert_eq!(t, msg_type::ANSWER);
    let opened = r.on_answer(t, &answer).unwrap();
    assert_eq!(opened.map(|s| s.encode().unwrap()), expect);
    // over: nothing more is accepted on either side
    assert!(r.on_answer(t, &answer).is_err());
    assert!(c.answer(None).is_err());
}

#[test]
fn a_full_handshake_with_and_without_a_setup() {
    hs(Some(setup()));
    hs(None);
}

#[test]
fn a_device_that_is_not_a_contact_stays_silent() {
    let mut rng = TestRng::seeded(2);
    let lb = link_binding(&[9; 32]);
    let (_, (t, hello)) = Reintroducer::start(&secret(7), lb, &mut rng).unwrap();
    let keys = contacts(40, usize::MAX, &secret(7));
    assert!(Responder::on_hello(&keys, lb, t, &hello, &mut rng).is_none());
    assert!(Responder::on_hello(&[], lb, t, &hello, &mut rng).is_none());
    // the right contact but another link: the probe binds lb
    let keys = contacts(40, 3, &secret(7));
    assert!(Responder::on_hello(&keys, link_binding(&[8; 32]), t, &hello, &mut rng).is_none());
    // a wrong type or a malformed body is dropped
    assert!(Responder::on_hello(&keys, lb, msg_type::PROOF, &hello, &mut rng).is_none());
    assert!(Responder::on_hello(&keys, lb, t, &hello[..32], &mut rng).is_none());
}

#[test]
fn match_probe_finds_the_first_match_anywhere() {
    let lb = [5u8; 16];
    let nonce = [6u8; 16];
    let pair = secret(7);
    let mut rng = TestRng::seeded(3);
    let (_, (_, hello)) = Reintroducer::start(&pair, lb, &mut rng).unwrap();
    let ReintroMsg::Hello { nonce_r, probe } = ReintroMsg::decode(msg_type::HELLO, &hello).unwrap() else { panic!() };
    for at in [0, 1, 17, 99] {
        assert_eq!(match_probe(&contacts(100, at, &pair), &lb, &nonce_r, &probe), Some(at));
    }
    // the same secret twice (never in practice): the first index wins
    let keys = vec![PairKey::new(&secret(1)), PairKey::new(&pair), PairKey::new(&pair)];
    assert_eq!(match_probe(&keys, &lb, &nonce_r, &probe), Some(1));
    assert_eq!(match_probe(&keys, &lb, &nonce, &probe), None, "another nonce");
}

/// Runs to C's proof and R's offer, for the failure tests.
fn to_offer(rng: &mut TestRng) -> (Reintroducer, Responder, Vec<u8>, Vec<u8>, [u8; 16]) {
    let pair = secret(7);
    let lb = link_binding(&[9; 32]);
    let (mut r, (_, hello)) = Reintroducer::start(&pair, lb, rng).unwrap();
    let (_, c, (_, proof)) = Responder::on_hello(&contacts(5, 2, &pair), lb, msg_type::HELLO, &hello, rng).unwrap();
    let (_, offer) = r.on_proof(msg_type::PROOF, &proof, &oref()).unwrap();
    (r, c, proof.to_vec(), offer.to_vec(), lb)
}

#[test]
fn every_mac_is_checked_and_a_failure_ends_the_handshake() {
    let mut rng = TestRng::seeded(4);
    let pair = secret(7);
    let lb = link_binding(&[9; 32]);

    // a tampered proof
    let (mut r, (_, hello)) = Reintroducer::start(&pair, lb, &mut rng).unwrap();
    let (_, _, (_, proof)) = Responder::on_hello(&contacts(5, 2, &pair), lb, msg_type::HELLO, &hello, &mut rng).unwrap();
    let mut bad = proof.to_vec();
    *bad.last_mut().unwrap() ^= 1;
    assert!(matches!(r.on_proof(msg_type::PROOF, &bad, &oref()), Err(IdentityError::HandshakeFailed)));
    assert!(r.on_proof(msg_type::PROOF, &proof, &oref()).is_err(), "aborted: the right proof is not taken after a wrong one");

    // a proof made on another link (its lb) does not check
    let (mut r, _) = Reintroducer::start(&pair, lb, &mut rng).unwrap();
    let other = link_binding(&[1; 32]);
    let (_r2, (_, hello2)) = Reintroducer::start(&pair, other, &mut rng).unwrap();
    let (_, _, (_, proof2)) = Responder::on_hello(&contacts(5, 2, &pair), other, msg_type::HELLO, &hello2, &mut rng).unwrap();
    assert!(r.on_proof(msg_type::PROOF, &proof2, &oref()).is_err(), "replayed onto another link");

    // a tampered offer: the key, the hash or the MAC
    for at in [1usize, 33, 33 + 32, 33 + 64] {
        let (_, mut c, _, offer, _) = to_offer(&mut rng);
        let mut bad = offer.clone();
        bad[at] ^= 1;
        assert!(c.on_offer(msg_type::OFFER, &bad).is_err(), "byte {at}");
        assert!(c.on_offer(msg_type::OFFER, &offer).is_err(), "aborted after a wrong offer");
        assert!(c.answer(None).is_err());
    }

    // a tampered answer: the MAC, or a setup other than the one MACed
    let (mut r, mut c, _, offer, _) = to_offer(&mut rng);
    c.on_offer(msg_type::OFFER, &offer).unwrap();
    let (_, answer) = c.answer(Some(setup())).unwrap();
    let mut bad = answer.to_vec();
    bad[200] ^= 1;
    assert!(r.on_answer(msg_type::ANSWER, &bad).is_err());
    assert!(r.on_answer(msg_type::ANSWER, &answer).is_err(), "aborted");

    let (mut r, mut c, _, offer, _) = to_offer(&mut rng);
    c.on_offer(msg_type::OFFER, &offer).unwrap();
    let (_, answer) = c.answer(Some(setup())).unwrap();
    let mut none = answer[..33].to_vec();
    none.extend_from_slice(&0u32.to_be_bytes());
    assert!(r.on_answer(msg_type::ANSWER, &none).is_err(), "the setup cannot be dropped");
}

#[test]
fn messages_out_of_order_are_refused() {
    let mut rng = TestRng::seeded(5);
    let (mut r, mut c, proof, offer, _) = to_offer(&mut rng);
    // R: a second proof after the offer; an offer type; C: an answer before the offer
    assert!(r.on_proof(msg_type::PROOF, &proof, &oref()).is_err());
    let (_, mut c2, _, _, _) = to_offer(&mut rng);
    assert!(c2.answer(None).is_err(), "no answer before a checked offer");
    // R receives its own offer back as an answer
    assert!(r.on_answer(msg_type::OFFER, &offer).is_err());
    // C: the offer under another type
    assert!(c.on_offer(msg_type::ANSWER, &offer).is_err());
}

#[test]
fn the_link_binding_is_kind_two() {
    let ls = [3u8; 32];
    let mut m = [0u8; 33];
    m[..32].copy_from_slice(&ls);
    for k in 0u8..2 {
        m[32] = k;
        let v = *hp_crypto::derive_key::<16>(&hp_crypto::labels::ROUTE_LINK_BINDING, &m).expose_secret();
        assert_ne!(v, link_binding(&ls), "never equal to M4's kinds 0 and 1");
    }
    m[32] = 2;
    assert_eq!(*hp_crypto::derive_key::<16>(&hp_crypto::labels::ROUTE_LINK_BINDING, &m).expose_secret(), link_binding(&ls));
}

#[test]
fn hellos_are_limited_per_second() {
    let mut h = HelloRate::default();
    let t = 1_765_000_000_000u64;
    for _ in 0..LINK_HELLO_RATE {
        assert!(h.allow(t));
    }
    assert!(!h.allow(t + 999), "the rest of that second is dropped");
    assert!(h.allow(t + 1000), "the next second starts again");
}
