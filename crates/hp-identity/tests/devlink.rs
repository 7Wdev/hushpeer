//! M5a §2.1–§2.4, §2.7 and §7.2: the device-link handshake, the digits, the sealed channel and
//! the resume, both sides, with every check.

use hp_crypto::test_rng::TestRng;
use hp_identity::devlink::*;
use hp_identity::IdentityError;
use hp_wire::consts::{LINK_BAD_HELLO_MAX, LINK_CODE_LIFETIME, LINK_DIGIT_TRIES};
use hp_wire::devlink::{msg_type, sealed_nonce, AbortReason, AccountHello, DevlinkMsg, Dir, JoinAnswer, LinkCode, LinkHint, SealedInner};

const NOW: u64 = 1_800_000_000;

fn hints() -> Vec<LinkHint> {
    vec![LinkHint::V4 { addr: [192, 168, 1, 20], port: 41_000 }]
}

fn aborted(r: Result<impl Sized, IdentityError>, want: AbortReason) {
    match r {
        Err(IdentityError::LinkAborted(got)) => assert_eq!(got, want),
        Err(e) => panic!("expected LinkAborted({want:?}), got {e:?}"),
        Ok(_) => panic!("expected LinkAborted({want:?}), got Ok"),
    }
}

/// The text form, as N's user would type it.
fn typed(code: &LinkCode) -> LinkCode {
    LinkCode::from_text(&code.to_text().unwrap()).unwrap()
}

/// A full handshake: E's code holder and both sessions.
fn link(seed: u64) -> (CodeHolder, Session, Session) {
    let mut rng = TestRng::seeded(seed);
    let (mut holder, code) = CodeHolder::new(&mut rng, hints(), NOW).unwrap();
    let (mut n, hello) = Joiner::start(&typed(&code), &mut rng).unwrap();
    assert_eq!(hello.0, msg_type::HELLO);
    let HelloOutcome::Bound(e, offer) = holder.on_hello(&hello.1, NOW + 1, &mut rng).unwrap() else { panic!("not bound") };
    let accept = n.on_offer(offer.0, &offer.1, &mut rng).unwrap();
    let (e, confirm) = e.on_accept(accept.0, &accept.1).unwrap();
    let n = n.on_confirm(confirm.0, &confirm.1).unwrap();
    (holder, e, n)
}

#[test]
fn both_sides_agree_and_n_alone_shows_the_digits() {
    let (_, mut e, mut n) = link(1);
    let d = n.digits().unwrap();
    assert!(d < 1_000_000);
    assert_eq!(e.digits(), None);
    assert!(!e.confirmed());
    assert_eq!(e.check_digits(d).unwrap(), Digits::Confirmed);
    // both directions open under the agreed keys
    let hello = SealedInner::AccountHello(AccountHello { name: b"Ada".to_vec(), device_count: 1, label: b"laptop".to_vec(), node_again: [7; 32] });
    let m = e.seal(&hello).unwrap();
    assert!(matches!(n.open(m.0, &m.1).unwrap(), SealedInner::AccountHello(h) if h.name == b"Ada"));
    let m = n.seal(&SealedInner::JoinAnswer(JoinAnswer { accept: true, label: b"phone".to_vec() })).unwrap();
    assert!(matches!(e.open(m.0, &m.1).unwrap(), SealedInner::JoinAnswer(a) if a.accept));
    // two runs give different digits and keys
    let (_, _, n2) = link(2);
    assert_ne!(n2.digits(), n.digits());
}

#[test]
fn the_sealed_nonce_is_the_spec_layout() {
    // `dir ‖ 0x000000 ‖ ctr`: the same bytes `CounterAead::with_prefix` builds from `[dir, 0, 0, 0]`.
    let n = sealed_nonce(Dir::NToE, 0x0102);
    assert_eq!(n, [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 2]);
}

#[test]
fn no_account_detail_before_the_digits_and_three_wrong_entries_abort() {
    let (_, mut e, n) = link(3);
    let hello = SealedInner::AccountHello(AccountHello { name: b"Ada".to_vec(), device_count: 1, label: vec![], node_again: [7; 32] });
    aborted(e.seal(&hello), AbortReason::Internal);
    // an abort may still go out
    e.seal(&SealedInner::Abort(AbortReason::Cancelled)).unwrap();
    let right = n.digits().unwrap();
    let wrong = (right + 1) % 1_000_000;
    for left in (1..LINK_DIGIT_TRIES).rev() {
        assert_eq!(e.check_digits(wrong).unwrap(), Digits::Wrong { left });
    }
    assert_eq!(e.check_digits(wrong).unwrap(), Digits::Aborted);
    aborted(e.seal(&hello), AbortReason::Internal);

    // the right digits after two wrong ones are accepted
    let (_, mut e, n) = link(4);
    let right = n.digits().unwrap();
    e.check_digits((right + 7) % 1_000_000).unwrap();
    assert_eq!(e.check_digits(right).unwrap(), Digits::Confirmed);
    e.seal(&hello).unwrap();
}

#[test]
fn a_wrong_proof_is_ignored_and_counted_and_never_burns_the_code() {
    let mut rng = TestRng::seeded(5);
    let (mut holder, code) = CodeHolder::new(&mut rng, hints(), NOW).unwrap();
    let mut other = typed(&code);
    other.commit[0] ^= 1;
    for i in 1..=LINK_BAD_HELLO_MAX {
        let (_, bad) = Joiner::start(&other, &mut rng).unwrap();
        let HelloOutcome::Ignored { attacked } = holder.on_hello(&bad.1, NOW, &mut rng).unwrap() else { panic!("answered a wrong proof") };
        assert_eq!(attacked, i >= LINK_BAD_HELLO_MAX);
    }
    // garbage too
    assert!(matches!(holder.on_hello(b"\x01junk", NOW, &mut rng).unwrap(), HelloOutcome::Ignored { attacked: true }));
    assert_eq!(holder.bad_hellos(), LINK_BAD_HELLO_MAX + 1);
    // the code still works for its real holder
    let (_, hello) = Joiner::start(&typed(&code), &mut rng).unwrap();
    assert!(matches!(holder.on_hello(&hello.1, NOW, &mut rng).unwrap(), HelloOutcome::Bound(..)));
}

#[test]
fn a_second_valid_hello_is_code_seen_twice_and_burns_the_code() {
    let mut rng = TestRng::seeded(6);
    let (mut holder, code) = CodeHolder::new(&mut rng, hints(), NOW).unwrap();
    let (_, h1) = Joiner::start(&typed(&code), &mut rng).unwrap();
    let (_, h2) = Joiner::start(&typed(&code), &mut rng).unwrap();
    assert!(matches!(holder.on_hello(&h1.1, NOW, &mut rng).unwrap(), HelloOutcome::Bound(..)));
    assert!(matches!(holder.on_hello(&h2.1, NOW, &mut rng).unwrap(), HelloOutcome::SeenTwice));
    // burned: even the first hello again gets no answer
    assert!(matches!(holder.on_hello(&h1.1, NOW, &mut rng).unwrap(), HelloOutcome::Ignored { .. }));
}

#[test]
fn an_expired_or_burned_code_answers_nothing() {
    let mut rng = TestRng::seeded(7);
    let (mut holder, code) = CodeHolder::new(&mut rng, hints(), NOW).unwrap();
    assert_eq!(u64::from(code.expires_min) * 60, (NOW + LINK_CODE_LIFETIME.as_secs()) / 60 * 60);
    let (_, hello) = Joiner::start(&typed(&code), &mut rng).unwrap();
    assert!(matches!(holder.on_hello(&hello.1, NOW + LINK_CODE_LIFETIME.as_secs(), &mut rng).unwrap(), HelloOutcome::Ignored { attacked: false }));
    holder.burn();
    assert!(matches!(holder.on_hello(&hello.1, NOW, &mut rng).unwrap(), HelloOutcome::Ignored { .. }));
}

#[test]
fn n_refuses_an_offer_whose_key_does_not_match_the_commit() {
    let mut rng = TestRng::seeded(8);
    let (mut holder, code) = CodeHolder::new(&mut rng, hints(), NOW).unwrap();
    let (mut n, hello) = Joiner::start(&typed(&code), &mut rng).unwrap();
    let HelloOutcome::Bound(_, offer) = holder.on_hello(&hello.1, NOW, &mut rng).unwrap() else { panic!() };
    // an offer whose `pk_E` is not the one the code commits to
    let mut forged = offer.1.clone();
    forged[5] ^= 1;
    aborted(n.on_offer(offer.0, &forged, &mut rng), AbortReason::BadCommit);
    // the joiner is spent: a second offer is out of order (Q-M5a-9)
    aborted(n.on_offer(offer.0, &offer.1, &mut rng), AbortReason::BadRecord);
}

#[test]
fn a_tampered_accept_or_confirm_is_bad_mac() {
    let mut rng = TestRng::seeded(9);
    let (mut holder, code) = CodeHolder::new(&mut rng, hints(), NOW).unwrap();
    let (mut n, hello) = Joiner::start(&typed(&code), &mut rng).unwrap();
    let HelloOutcome::Bound(e, offer) = holder.on_hello(&hello.1, NOW, &mut rng).unwrap() else { panic!() };
    let accept = n.on_offer(offer.0, &offer.1, &mut rng).unwrap();
    let mut bad = accept.1.clone();
    *bad.last_mut().unwrap() ^= 1;
    aborted(e.on_accept(accept.0, &bad), AbortReason::BadMac);

    // a changed ct_2 gives another ss_2, so mac_N fails too
    let mut rng = TestRng::seeded(10);
    let (mut holder, code) = CodeHolder::new(&mut rng, hints(), NOW).unwrap();
    let (mut n, hello) = Joiner::start(&typed(&code), &mut rng).unwrap();
    let HelloOutcome::Bound(e, offer) = holder.on_hello(&hello.1, NOW, &mut rng).unwrap() else { panic!() };
    let accept = n.on_offer(offer.0, &offer.1, &mut rng).unwrap();
    let mut bad = accept.1.clone();
    bad[10] ^= 1;
    aborted(e.on_accept(accept.0, &bad), AbortReason::BadMac);

    // a tampered confirm
    let mut rng = TestRng::seeded(11);
    let (mut holder, code) = CodeHolder::new(&mut rng, hints(), NOW).unwrap();
    let (mut n, hello) = Joiner::start(&typed(&code), &mut rng).unwrap();
    let HelloOutcome::Bound(e, offer) = holder.on_hello(&hello.1, NOW, &mut rng).unwrap() else { panic!() };
    let accept = n.on_offer(offer.0, &offer.1, &mut rng).unwrap();
    let (_, confirm) = e.on_accept(accept.0, &accept.1).unwrap();
    let mut bad = confirm.1.clone();
    bad[1] ^= 1;
    aborted(n.on_confirm(confirm.0, &bad), AbortReason::BadMac);
}

#[test]
fn messages_out_of_order_are_refused() {
    let mut rng = TestRng::seeded(12);
    let (mut holder, code) = CodeHolder::new(&mut rng, hints(), NOW).unwrap();
    let (mut n, hello) = Joiner::start(&typed(&code), &mut rng).unwrap();
    let HelloOutcome::Bound(e, offer) = holder.on_hello(&hello.1, NOW, &mut rng).unwrap() else { panic!() };
    // out of order is `BadRecord`, not `BadCommit` or `BadMac` (Q-M5a-9)
    // a confirm before the offer
    let confirm = (msg_type::CONFIRM, DevlinkMsg::Confirm { mac_e: [0; 32] }.encode().unwrap());
    aborted(n.on_offer(confirm.0, &confirm.1, &mut rng), AbortReason::BadRecord);
    // E given the offer back in place of an accept
    aborted(e.on_accept(offer.0, &offer.1), AbortReason::BadRecord);
}

#[test]
fn a_replayed_dropped_or_tampered_sealed_message_ends_the_session() {
    let (_, mut e, mut n) = link(13);
    e.check_digits(n.digits().unwrap()).unwrap();
    let hello = SealedInner::AccountHello(AccountHello { name: b"A".to_vec(), device_count: 2, label: vec![], node_again: [7; 32] });
    let m0 = e.seal(&hello).unwrap();
    let m1 = e.seal(&hello).unwrap();
    n.open(m0.0, &m0.1).unwrap();
    // replay of counter 0
    aborted(n.open(m0.0, &m0.1), AbortReason::BadMac);
    aborted(n.open(m1.0, &m1.1), AbortReason::Internal);

    // a gap: counter 1 before 0
    let (_, mut e, mut n) = link(14);
    e.check_digits(n.digits().unwrap()).unwrap();
    let _m0 = e.seal(&hello).unwrap();
    let m1 = e.seal(&hello).unwrap();
    aborted(n.open(m1.0, &m1.1), AbortReason::BadMac);

    // a flipped ciphertext byte
    let (_, mut e, mut n) = link(15);
    e.check_digits(n.digits().unwrap()).unwrap();
    let mut m = e.seal(&hello).unwrap();
    let last = m.1.len() - 1;
    m.1[last] ^= 1;
    aborted(n.open(m.0, &m.1), AbortReason::BadMac);

    // a message from another session (other keys, other transcript)
    let (_, mut e1, n1) = link(16);
    let (_, _, mut n2) = link(17);
    e1.check_digits(n1.digits().unwrap()).unwrap();
    let m = e1.seal(&hello).unwrap();
    aborted(n2.open(m.0, &m.1), AbortReason::BadMac);
}

#[test]
fn each_side_refuses_what_the_other_may_not_send() {
    let (_, mut e, mut n) = link(18);
    e.check_digits(n.digits().unwrap()).unwrap();
    // E may not seal N's messages, N may not seal E's
    aborted(e.seal(&SealedInner::Stored([1; 32])), AbortReason::Internal);
    aborted(n.seal(&SealedInner::AccountHello(AccountHello { name: vec![], device_count: 1, label: vec![], node_again: [7; 32] })), AbortReason::Internal);
    aborted(n.seal(&SealedInner::StateRecords(vec![])), AbortReason::Internal);
    // what each may send still goes through
    let m = n.seal(&SealedInner::Stored([2; 32])).unwrap();
    assert!(matches!(e.open(m.0, &m.1).unwrap(), SealedInner::Stored(_)));
}

#[test]
fn a_resume_uses_fresh_keys_and_a_replayed_resume_hello_gets_no_answer() {
    let mut rng = TestRng::seeded(19);
    let (_, mut e, mut n) = link(20);
    e.check_digits(n.digits().unwrap()).unwrap();
    let ack = SealedInner::HistoryAck(5);
    let before = n.seal(&ack).unwrap();
    e.open(before.0, &before.1).unwrap();

    let mut keepers = vec![link(21).1.resume_keeper(), e.resume_keeper(), link(22).1.resume_keeper()];
    let (start, rh) = n.resume(&mut rng).unwrap();
    assert_eq!(rh.0, msg_type::RESUME_HELLO);
    let (i, mut e2, ro) = on_resume_hello(&mut keepers, &rh.1, &mut rng).unwrap().unwrap();
    assert_eq!(i, 1);
    let mut n2 = start.on_offer(ro.0, &ro.1).unwrap();
    // counters restart at 0 under new keys: the resumed message differs from the old one
    let m = n2.seal(&SealedInner::Resume(5)).unwrap();
    assert_ne!(m.1, before.1);
    let DevlinkMsg::Sealed { ctr, .. } = DevlinkMsg::decode(m.0, &m.1).unwrap() else { panic!() };
    assert_eq!(ctr, 0);
    assert!(matches!(e2.open(m.0, &m.1).unwrap(), SealedInner::Resume(5)));
    // the old session's keys do not open it
    aborted(e.open(m.0, &m.1), AbortReason::BadMac);
    // a replayed ResumeHello gets no answer
    assert!(on_resume_hello(&mut keepers, &rh.1, &mut rng).unwrap().is_none());
    // a resume id made with another secret is unknown
    let (_, _, other) = link(23);
    let (_, rh) = other.resume(&mut rng).unwrap();
    assert!(on_resume_hello(&mut keepers, &rh.1, &mut rng).unwrap().is_none());
    // a second resume of the same session gets yet other keys
    let (start, rh) = n.resume(&mut rng).unwrap();
    let (_, mut e3, ro) = on_resume_hello(&mut keepers, &rh.1, &mut rng).unwrap().unwrap();
    let mut n3 = start.on_offer(ro.0, &ro.1).unwrap();
    let m3 = n3.seal(&SealedInner::Resume(5)).unwrap();
    assert_ne!(m3.1, m.1);
    aborted(e2.open(m3.0, &m3.1), AbortReason::BadMac);
    assert!(matches!(e3.open(m3.0, &m3.1).unwrap(), SealedInner::Resume(5)));
}

#[test]
fn debug_prints_no_secret() {
    let mut rng = TestRng::seeded(24);
    let (holder, code) = CodeHolder::new(&mut rng, hints(), NOW).unwrap();
    let (j, _) = Joiner::start(&typed(&code), &mut rng).unwrap();
    let (_, e, n) = link(25);
    for s in [format!("{holder:?}"), format!("{j:?}"), format!("{e:?}"), format!("{n:?}"), format!("{:?}", e.resume_keeper())] {
        assert!(s.len() < 40 && !s.contains('['), "{s}");
    }
}
