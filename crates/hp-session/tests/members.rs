//! Sessions with the members of a group (M5b spec §5.1, §5.3; layouts §2.1, §2.2, §3).

use std::collections::BTreeSet;

use hp_crypto::group::{ack_key, group_ref};
use hp_crypto::{ack_commit, ack_tag, CoverKind, SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_session::member::{copy_ack, CopyAcks, GroupHere, HelloSays, SetupBudget};
use hp_session::setup::{initiate, SetupTo};
use hp_session::testkit::Drbg;
use hp_session::{Bringer, Device, Event, Known, NoTrace, SessionError, To, Under};
use hp_wire::consts::{ENVELOPE_LEN, GROUP_SETUPS_ACCOUNT_DAY, GROUP_SETUPS_DAY, GROUP_SETUP_WAIT};
use hp_wire::group::{group_ctype, Arc, Ask, GroupControl, GroupDm, GroupEnvelope, GroupPart, MailboxGroupKey, SenderKey};
use hp_wire::session::{ctype, ContentObject, SetupMode};
use hp_wire::SecretKey32;

const G: [u8; 32] = [0x60; 32];
const H: [u8; 32] = [0x61; 32];
const DAY: u64 = 86_400_000;
const T0: u64 = 1_800_000_000_000;
const TAG: [u8; 8] = [7; 8];

fn dev_of(account: u8, i: u8) -> Device {
    let x = XWingSecretKey::from_seed(SecretBytes::from_array([i; 32]));
    Device::new([account; 32], [i; 16], x, 1, XwhSecretKey::from_seed(SecretBytes::from_array([!i; 32])))
}

fn dev(i: u8) -> Device {
    dev_of(i, i)
}

fn known(d: &Device) -> Known {
    let (spk_id, spk_pub) = d.spk_public();
    Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
}

fn to(d: &Device) -> To {
    To { account: d.account, device: d.device_id }
}

fn says(d: &Device) -> HelloSays {
    HelloSays { op_key_hash: [d.device_id[0]; 32], manifest_version: 3, secret_id: [4; 4], wants_chain: false }
}

fn root(d: &Device) -> SecretBytes<32> {
    SecretBytes::from_array([d.device_id[0] ^ 0x55; 32])
}

fn here(d: &Device, group_id: [u8; 32], members: &[u8], former: &[u8]) -> GroupHere {
    let of = |l: &[u8]| l.iter().map(|a| [*a; 32]).collect();
    GroupHere { group_id, members: of(members), former: of(former), hello: says(d) }
}

fn join(d: &mut Device, group_id: [u8; 32], members: &[u8]) {
    let (g, r) = (here(d, group_id, members, &[]), root(d));
    d.set_groups(vec![g], BTreeSet::new(), r).unwrap();
}

fn part(seq: u64, text: &str) -> GroupDm {
    part_in(G, seq, text)
}

fn part_in(group: [u8; 32], seq: u64, text: &str) -> GroupDm {
    let c = ContentObject { ctype: ctype::TEXT, sent_ms: T0, parents: vec![], payload: text.as_bytes().to_vec() };
    let p = GroupPart::cut(&c.encode().unwrap(), seq, TAG, [4; 4], hp_wire::group::PartRoom::SMALL).unwrap().remove(0);
    GroupDm { orig_device: None, group_ref: group_ref(&group), part: p }
}

fn text(s: &str) -> ContentObject {
    ContentObject { ctype: ctype::TEXT, sent_ms: T0, parents: vec![], payload: s.as_bytes().to_vec() }
}

fn envs(ev: &[Event]) -> Vec<[u8; ENVELOPE_LEN]> {
    ev.iter().filter_map(|e| if let Event::Emit { envelope, .. } = e { Some(*envelope) } else { None }).collect()
}

fn acks(ev: &[Event]) -> usize {
    ev.iter().filter(|e| matches!(e, Event::Ack { .. })).count()
}

/// Who wrote a part (account, device), whether that is the session's device, whether it has left, and its counter.
type Part = ([u8; 32], [u8; 16], bool, bool, u64);

/// What a device got: each result, and the events that say something.
#[derive(Default, Debug)]
struct Got {
    results: Vec<&'static str>,
    acked: usize,
    texts: Vec<Vec<u8>>,
    parts: Vec<Part>,
    controls: Vec<([u8; 16], GroupControl)>,
}

fn give(d: &mut Device, ev: &[Event], tag: &mut u64, now: u64) -> Got {
    give_envs(d, &envs(ev), tag, now)
}

fn give_envs(d: &mut Device, l: &[[u8; ENVELOPE_LEN]], tag: &mut u64, now: u64) -> Got {
    let mut rng = Drbg::new(*tag + 77, "in");
    let mut out = Vec::new();
    for e in l {
        *tag += 1;
        out.extend(d.deliver(*tag, e, now, &mut rng));
    }
    sort(out)
}

fn sort(l: Vec<Event>) -> Got {
    let mut g = Got::default();
    for e in l {
        match e {
            Event::Recv { result, .. } => g.results.push(result),
            Event::Ack { tag: Some(_), .. } => g.acked += 1,
            Event::Msg { content, .. } => g.texts.push(content),
            Event::GroupPart { group_id: _, account, device, direct, former, part } => g.parts.push((account, device, direct, former, part.seq)),
            Event::GroupControl { device, said, .. } => g.controls.push((device, *said.0)),
            Event::Control { .. } | Event::Ephemeral { .. } => panic!("not in a member session"),
            _ => {}
        }
    }
    g
}

/// 1 and 2 are strangers in group G, and 2 has set up with 1, which wants to write.
fn strangers() -> (Device, Device, Drbg, u64) {
    let (mut w, mut r) = (dev(1), dev(2));
    let mut rng = Drbg::new(5, "x");
    let mut tag = 0;
    for (d, o) in [(&mut w, known(&dev(2))), (&mut r, known(&dev(1)))] {
        join(d, G, &[1, 2, 3]);
        d.set_member_devices(vec![o]);
    }
    let ev = r.answer_writer(&mut SetupBudget::default(), to(&w), &group_ref(&G), TAG, T0, &mut rng).unwrap().unwrap();
    let got = give(&mut w, &ev, &mut tag, T0);
    assert_eq!(got.results.iter().filter(|r| **r == "ok").count(), 2, "the setup and the hello: {got:?}");
    let [(d, GroupControl::Hello(h))] = &got.controls[..] else { panic!("{got:?}") };
    assert_eq!((*d, h.op_key_hash, h.manifest_version, h.secret_id), ([2; 16], [2; 32], 3, [4; 4]));
    assert_eq!(h.ack_key.expose_secret(), ack_key(&root(&r), &G, &[1; 32], &[1; 16]).expose_secret());
    (w, r, rng, tag)
}

#[test]
fn a_reader_sets_up_and_the_writer_answers() {
    let (mut w, mut r, mut rng, mut tag) = strangers();
    assert!(w.member_only(&[2; 32]) && r.member_only(&[1; 32]));
    let key = SenderKey { generation: 0, n: 0, chain_key: SecretKey32::from_bytes([1; 32]), hint_key: SecretKey32::from_bytes([2; 32]), sign_pub: [3; 32], next_seq: 1 };
    let ev = w.tell_group(&[to(&r)], &group_ref(&G), TAG, &GroupControl::SenderKey(key), T0, &mut rng).unwrap();
    // its own hello goes ahead, and nothing else
    assert_eq!(envs(&ev).len(), 2);
    let got = give(&mut r, &ev, &mut tag, T0);
    assert!(matches!(&got.controls[..], [(_, GroupControl::Hello(_)), (_, GroupControl::SenderKey(_))]), "{got:?}");
    // from now on one envelope each, both ways, and each acknowledged
    for i in 1..20 {
        let ev = w.send_group(&[to(&r)], &part(i, "hi"), T0 + i, &mut rng).unwrap();
        assert_eq!((envs(&ev).len(), acks(&ev)), (1, 1));
        let got = give(&mut r, &ev, &mut tag, T0 + i);
        assert_eq!((got.acked, &got.parts[..]), (1, &[([1; 32], [1; 16], true, false, i)][..]));
        let ev = r.send_group(&[to(&w)], &part(i, "ho"), T0 + i, &mut rng).unwrap();
        assert_eq!(give(&mut w, &ev, &mut tag, T0 + i).parts, [([2; 32], [2; 16], true, false, i)]);
    }
    assert!(w.graphs.is_empty() && r.graphs.is_empty(), "nothing of a group is a conversation with one account");
}

#[test]
fn hello_is_said_once_in_a_session_and_again_when_it_changes() {
    let (mut w, mut r, mut rng, mut tag) = strangers();
    let g = group_ref(&G);
    assert_eq!(envs(&r.say_hello(&[to(&w)], &g, TAG, T0, &mut rng).unwrap()).len(), 0);
    let mut h = here(&r, G, &[1, 2, 3], &[]);
    h.hello.secret_id = [9; 4];
    let k = root(&r);
    r.set_groups(vec![h], BTreeSet::new(), k).unwrap();
    let ev = r.send_group(&[to(&w)], &part(1, "x"), T0, &mut rng).unwrap();
    let got = give(&mut w, &ev, &mut tag, T0);
    assert!(matches!(&got.controls[..], [(_, GroupControl::Hello(h))] if h.secret_id == [9; 4]));
    assert_eq!(got.parts.len(), 1);
    // a second group has its own
    let two = |d: &Device| vec![here(d, G, &[1, 2], &[]), here(d, H, &[1, 2], &[])];
    for d in [&mut w, &mut r] {
        let (l, k) = (two(d), root(d));
        d.set_groups(l, BTreeSet::new(), k).unwrap();
    }
    let ev = r.send_group(&[to(&w)], &part_in(H, 1, "x"), T0, &mut rng).unwrap();
    let got = give(&mut w, &ev, &mut tag, T0);
    assert_eq!((got.controls.len(), got.parts.len()), (1, 1));
}

/// Whoever is no contact gets nothing of a conversation in, whatever their app is made to send.
#[test]
fn a_member_session_takes_a_groups_things_alone() {
    let (mut w, mut r, mut rng, mut tag) = strangers();
    let ev = w.send_group(&[to(&r)], &part(1, "x"), T0, &mut rng).unwrap();
    give(&mut r, &ev, &mut tag, T0);
    // 1's app takes 2 for a contact
    w.known = vec![known(&dev(2))];
    let long = text(&"y".repeat(3_000));
    let binding = ContentObject { ctype: ctype::LINK_BINDING, sent_ms: 0, parents: vec![], payload: vec![0; 32] };
    let typing = ContentObject { ctype: ctype::TYPING, sent_ms: T0, parents: vec![], payload: vec![1] };
    let mut sent = Vec::new();
    sent.push(w.send_content(&[2; 32], &text("psst"), T0, &mut rng).unwrap());
    sent.push(w.send_content(&[2; 32], &long, T0, &mut rng).unwrap());
    for t in [ctype::MANIFEST, ctype::ADDRESS_KEY_SET, ctype::PREKEY, ctype::MAILBOX_ANSWER, ctype::DELIVERED, group_ctype::WELCOME, group_ctype::MAILBOX_GROUP_KEY] {
        sent.push(w.send_content_unparsed(&[2; 32], &ContentObject { ctype: t, sent_ms: T0, parents: vec![], payload: vec![0; 40] }, T0, &mut rng).unwrap());
    }
    sent.push(w.send_content_unparsed(&[2; 32], &binding, T0, &mut rng).unwrap());
    sent.push(w.send_ephemeral(&[2; 32], &typing, T0, &mut rng).unwrap());
    for ev in &sent {
        let ratchet: Vec<_> = envs(ev).into_iter().filter(|e| e[0] == hp_wire::session::ETYPE_RATCHET).collect();
        assert_eq!(ratchet.len(), 1);
        let got = give_envs(&mut r, &ratchet, &mut tag, T0);
        assert_eq!((&got.results[..], got.acked, got.texts.len()), (&["refused"][..], 0, 0));
    }
    assert!(r.graphs.is_empty() && r.held_chunks() == (0, 0, 0));
    // and the session goes on as if they had never come
    let ev = w.send_group(&[to(&r)], &part(2, "x"), T0, &mut rng).unwrap();
    assert_eq!(give(&mut r, &ev, &mut tag, T0).parts.len(), 1);
    // an ack is taken
    let sid = w.active_session(&[2; 32], &[2; 16]).unwrap();
    let env = w.send_ack(&sid, T0, &mut rng).unwrap().unwrap();
    assert_eq!(give_envs(&mut r, &[env], &mut tag, T0).results, ["ok"]);
}

#[test]
fn nothing_for_contacts_is_sent_to_a_member() {
    let (mut w, r, mut rng, _) = strangers();
    let (a, d) = ([2; 32], [2; 16]);
    let sid = w.active_session(&a, &d).unwrap();
    let typing = ContentObject { ctype: ctype::TYPING, sent_ms: T0, parents: vec![], payload: vec![1] };
    assert_eq!(w.send_content(&a, &text("x"), T0, &mut rng), Err(SessionError::WrongConversation));
    assert_eq!(w.send_in_session(&sid, &text("x"), T0, &mut rng), Err(SessionError::WrongConversation));
    assert_eq!(w.send_ephemeral_to(&a, &d, &typing, T0, &mut rng), Ok(vec![]));
    assert_eq!(w.send_binding_to(&a, &d, vec![0; 32], T0, &mut rng).map(|e| envs(&e).len()).unwrap_or(0), 0);
    assert!(!w.sends_on_link(&a, &d));
    // nor does a group's part go to somebody who isn't in it, or to this device itself
    assert_eq!(w.send_group(&[To { account: [9; 32], device: d }], &part(1, "x"), T0, &mut rng), Err(SessionError::WrongConversation));
    assert_eq!(w.send_group(&[to(&r), To { account: [1; 32], device: [1; 16] }], &part(1, "x"), T0, &mut rng), Err(SessionError::WrongConversation));
    assert_eq!(w.send_group(&[to(&r)], &part_in(H, 1, "x"), T0, &mut rng), Err(SessionError::WrongConversation));
    // a member without a session is named
    assert_eq!(w.send_group(&[To { account: [3; 32], device: [3; 16] }], &part(1, "x"), T0, &mut rng), Ok(vec![Event::NoSession { to: To { account: [3; 32], device: [3; 16] } }]));
}

/// Layouts §3: what comes before its operation waits, and nothing of it is shown.
#[test]
fn a_part_that_comes_before_its_operation_comes_again() {
    let (mut a, mut b) = (dev(1), dev(2));
    let mut rng = Drbg::new(9, "x");
    let mut tag = 0;
    // contacts; b hasn't heard of the group
    a.known = vec![known(&b)];
    b.known = vec![known(&a)];
    join(&mut a, G, &[1, 2]);
    let mut first = a.setup(&known(&b), None, T0, &mut rng).unwrap();
    first.extend(a.send_group(&[to(&b)], &part(1, "early"), T0, &mut rng).unwrap());
    let l = envs(&first);
    let got = give(&mut b, &first, &mut tag, T0);
    assert_eq!((&got.results[got.results.len() - 2..], got.acked), (&["HoldFull", "HoldFull"][..], 0), "the hello and the part");
    assert!(got.parts.is_empty() && got.controls.is_empty() && got.texts.is_empty());
    // it's in the group now, but by b's log a isn't yet
    join(&mut b, G, &[2, 3]);
    assert!(b.take_made_room());
    assert_eq!(give_envs(&mut b, &l[l.len() - 2..], &mut tag, T0).results, ["HoldFull"; 2]);
    // what goes between contacts isn't held up by it
    let ev = a.send_content(&[2; 32], &text("hello"), T0, &mut rng).unwrap();
    assert_eq!(give(&mut b, &ev, &mut tag, T0).texts.len(), 1);
    join(&mut b, G, &[1, 2, 3]);
    assert!(b.take_made_room());
    let got = give_envs(&mut b, &l[l.len() - 2..], &mut tag, T0);
    assert_eq!((got.acked, got.controls.len(), got.parts.len()), (2, 1, 1));
}

#[test]
fn a_group_that_is_gone_and_who_has_left_it() {
    let (mut w, mut r, mut rng, mut tag) = strangers();
    let g = group_ref(&G);
    // 1 has left by 2's log: what it wrote may count, what it asks doesn't
    let (h, k) = (here(&r, G, &[2, 3], &[1]), root(&r));
    r.set_groups(vec![h], BTreeSet::new(), k).unwrap();
    let mut ev = w.send_group(&[to(&r)], &part(4, "x"), T0, &mut rng).unwrap();
    ev.extend(w.tell_group(&[to(&r)], &g, TAG, &GroupControl::Ask(Ask::Secret), T0, &mut rng).unwrap());
    let got = give(&mut r, &ev, &mut tag, T0);
    assert_eq!((got.acked, &got.parts[..], got.controls.len()), (3, &[([1; 32], [1; 16], true, true, 4)][..], 0));
    // nor is it told anything
    assert_eq!(r.send_group(&[to(&w)], &part(1, "x"), T0, &mut rng), Err(SessionError::WrongConversation));
    // 2 itself has left G, and the two are in H still: what comes for G is dropped, and acknowledged
    let (h, k) = (here(&r, H, &[1, 2], &[]), root(&r));
    r.set_groups(vec![h], [g].into(), k).unwrap();
    let ev = w.send_group(&[to(&r)], &part(5, "x"), T0, &mut rng).unwrap();
    let got = give(&mut r, &ev, &mut tag, T0);
    assert_eq!((got.acked, got.parts.len()), (1, 0));
}

#[test]
fn a_member_session_ends_with_the_last_group() {
    let (_, mut r, ..) = strangers();
    let w = dev(1);
    let k = root(&r);
    r.set_groups(vec![here(&w, H, &[1, 2], &[])], BTreeSet::new(), k).unwrap();
    assert_eq!(r.sessions.len(), 1, "another group is enough");
    let k = root(&r);
    r.set_groups(vec![here(&w, H, &[2], &[])], BTreeSet::new(), k).unwrap();
    assert!(r.sessions.is_empty() && !r.member_only(&[1; 32]));
    // its devices aren't known any more either
    let mut rng = Drbg::new(1, "x");
    let k = root(&r);
    r.set_groups(vec![here(&w, H, &[1, 2], &[])], BTreeSet::new(), k).unwrap();
    assert_eq!(r.setup_member(to(&w), &group_ref(&H), TAG, T0, &mut rng), Ok(vec![Event::NoSession { to: to(&w) }]));

    // a contact's session stays; a blocked contact's doesn't
    for blocked in [false, true] {
        let (_, mut r, ..) = strangers();
        r.known = vec![known(&w)];
        if blocked {
            r.blocked.insert([1; 32]);
        }
        let k = root(&r);
        r.set_groups(vec![], BTreeSet::new(), k).unwrap();
        assert_eq!(r.sessions.is_empty(), blocked);
    }
}

/// Spec §5.1: a block ends the contact's session, and in a common group a member session takes its place.
#[test]
fn a_blocked_contact_is_a_member_still() {
    let (mut a, mut b) = (dev(1), dev(2));
    let mut rng = Drbg::new(9, "x");
    let mut tag = 0;
    a.known = vec![known(&b)];
    b.known = vec![known(&a)];
    for d in [&mut a, &mut b] {
        join(d, G, &[1, 2]);
    }
    let ev = a.setup(&known(&b), None, T0, &mut rng).unwrap();
    give(&mut b, &ev, &mut tag, T0);
    assert!(!b.member_only(&[1; 32]));
    b.block([1; 32]);
    assert!(b.member_only(&[1; 32]) && b.sessions.is_empty());
    let ev = b.setup_member(to(&a), &group_ref(&G), TAG, T0 + 5_000, &mut rng).unwrap();
    give(&mut a, &ev, &mut tag, T0);
    let ev = a.send_group(&[to(&b)], &part(1, "to all"), T0, &mut rng).unwrap();
    assert_eq!(give(&mut b, &ev, &mut tag, T0).parts.len(), 1);
    // what it writes to 2 alone is dropped as ever, with an ack
    let ev = a.send_content(&[2; 32], &text("let me in"), T0, &mut rng).unwrap();
    let got = give(&mut b, &ev, &mut tag, T0);
    assert_eq!((got.acked, got.texts.len(), b.dropped_blocked), (1, 0, 1));
    // and 2 writes nothing to it but in the group
    assert_eq!(b.send_content(&[1; 32], &text("x"), T0, &mut rng), Err(SessionError::WrongConversation));
}

#[test]
fn another_own_device_sends_a_message_again() {
    let (mut w, mut r, mut rng, mut tag) = strangers();
    let mut m = part(6, "x");
    m.orig_device = Some([0x1B; 16]);
    let ev = w.send_group(&[to(&r)], &m, T0, &mut rng).unwrap();
    assert_eq!(give(&mut r, &ev, &mut tag, T0).parts, [([1; 32], [0x1B; 16], false, false, 6)]);
    // but nobody speaks for another device: a control object is its sender's own
    let c = GroupControl::Ask(Ask::Secret);
    let data = ContentObject { ctype: c.ctype(), sent_ms: T0, parents: vec![], payload: c.encode().unwrap().to_vec() }.encode().unwrap();
    for (orig_device, ok) in [(None, 1), (Some([0x1B; 16]), 0)] {
        let part = GroupPart { seq: 0, part: 0, parts: 1, state_tag: TAG, secret_id: [4; 4], data: data.clone().into() };
        let ev = w.send_group(&[to(&r)], &GroupDm { orig_device, group_ref: group_ref(&G), part }, T0, &mut rng).unwrap();
        assert_eq!(give(&mut r, &ev, &mut tag, T0).controls.len(), ok);
    }
    // nor does a control object have parents, or a type that goes between contacts
    let with = |ctype, parents| ContentObject { ctype, sent_ms: T0, parents, payload: c.encode().unwrap().to_vec() }.encode().unwrap();
    let key = MailboxGroupKey { slot: 0, i: 0, keys: None };
    let key = ContentObject { ctype: group_ctype::MAILBOX_GROUP_KEY, sent_ms: T0, parents: vec![], payload: GroupControl::MailboxGroupKey(key).encode().unwrap().to_vec() }.encode().unwrap();
    for data in [with(c.ctype(), vec![[1; 8]]), key, with(ctype::TEXT, vec![]), vec![0xFF; 9]] {
        let part = GroupPart { seq: 0, part: 0, parts: 1, state_tag: TAG, secret_id: [4; 4], data: data.into() };
        let ev = w.send_group(&[to(&r)], &GroupDm { orig_device: None, group_ref: group_ref(&G), part }, T0, &mut rng).unwrap();
        assert_eq!(give(&mut r, &ev, &mut tag, T0).controls.len(), 0);
    }
}

#[test]
fn own_devices_are_members_like_any_other() {
    let (mut a, mut b) = (dev_of(1, 1), dev_of(1, 0x1B));
    let mut rng = Drbg::new(9, "x");
    let mut tag = 0;
    a.known = vec![known(&b)];
    b.known = vec![known(&a)];
    for d in [&mut a, &mut b] {
        join(d, G, &[1, 2]);
    }
    let ev = a.setup(&known(&b), None, T0, &mut rng).unwrap();
    give(&mut b, &ev, &mut tag, T0);
    let ev = a.send_group(&[to(&b)], &part(1, "x"), T0, &mut rng).unwrap();
    assert_eq!(give(&mut b, &ev, &mut tag, T0).parts, [([1; 32], [1; 16], true, false, 1)]);
    assert!(!b.member_only(&[1; 32]));
    // one that the own manifest no longer lists says nothing
    b.known.clear();
    let ev = a.send_group(&[to(&b)], &part(2, "x"), T0, &mut rng).unwrap();
    assert!(give(&mut b, &ev, &mut tag, T0).parts.is_empty());
}

/// M1a §6.9: what an unproven session brings waits for the proof, a group's part too.
#[test]
fn a_part_in_an_unproven_session_waits() {
    let (mut w, mut r, mut rng, mut tag) = strangers();
    r.set_unproven([([1; 32], [8; 32])].into());
    let ev = w.send_group(&[to(&r)], &part(1, "x"), T0, &mut rng).unwrap();
    assert!(give(&mut r, &ev, &mut tag, T0).results.iter().all(|x| *x == "HoldFull"));
    r.set_unproven(Default::default());
    assert_eq!(give(&mut r, &ev, &mut tag, T0).parts.len(), 1);
}

/// A reader's setup whose manifest isn't here yet is held like a contact's new device's (M5a §2.5).
#[test]
fn a_setup_waits_for_a_members_manifest() {
    let (mut w, mut r) = (dev(1), dev(2));
    let mut rng = Drbg::new(9, "x");
    let mut tag = 0;
    join(&mut w, G, &[1, 2]);
    join(&mut r, G, &[1, 2]);
    r.set_member_devices(vec![known(&w)]);
    let ev = r.setup_member(to(&w), &group_ref(&G), TAG, T0, &mut rng).unwrap();
    let got = give(&mut w, &ev, &mut tag, T0);
    assert!(got.controls.is_empty() && w.held_setups() == 1);
    assert_eq!(w.held_senders(), [([2; 32], T0)], "whose manifest to fetch");
    w.set_member_devices(vec![known(&r)]);
    let got = sort(w.open_held_setups(T0, &mut rng));
    assert_eq!((got.results.iter().filter(|r| **r == "ok").count(), got.controls.len()), (2, 1), "{got:?}");
    // an account that is in no group with it is as unknown as ever
    let mut x = dev(9);
    x.known = vec![known(&w)];
    let ev = x.setup(&known(&w), None, T0, &mut rng).unwrap();
    assert_eq!(give(&mut w, &ev, &mut tag, T0).results.last(), Some(&"UnknownInitiator"));
    // nor does a place in the members' list alone make it a member
    w.set_member_devices(vec![known(&r), known(&x)]);
    assert_eq!(give(&mut w, &ev, &mut tag, T0).results.last(), Some(&"UnknownInitiator"));
    // a device that was revoked isn't known any more, nor is its session
    w.forget_device(&[2; 32], &[2; 16]);
    assert!(w.sessions.is_empty());
    assert_eq!(w.setup_member(to(&r), &group_ref(&G), TAG, T0, &mut rng), Ok(vec![Event::NoSession { to: to(&r) }]));
}

/// A setup can bring a first message. A member's brings none (layouts §2.1).
#[test]
fn a_members_setup_brings_no_message() {
    for contact in [true, false] {
        let (mut w, r) = (dev(1), dev(2));
        let mut rng = Drbg::new(9, "x");
        join(&mut w, G, &[1, 2]);
        if contact {
            w.known = vec![known(&r)];
        } else {
            w.set_member_devices(vec![known(&r)]);
        }
        let k = known(&w);
        let st = SetupTo { mode: SetupMode::Contact, peer_account: k.account, peer_device: k.device_id, spk_id: k.spk_id, spk: &k.spk_pub, dik_b: &k.dik_pub, psk: None, body: None, number: 5, known: 0 };
        let dik = XWingSecretKey::from_seed(SecretBytes::from_array([2; 32]));
        let (_, setup) = initiate(&r.account, &r.device_id, &dik, &st, Some(text("psst").encode().unwrap()), T0, &mut rng, &mut NoTrace).unwrap();
        let got = sort(w.open_setup(1, &setup, T0, &mut rng));
        assert_eq!((got.results.as_slice(), got.texts.len(), w.sessions.len()), (&["ok"][..], usize::from(contact), 1));
    }
}

#[test]
fn a_member_who_makes_new_devices_costs_two_setups_a_day() {
    let mut r = dev(2);
    let mut rng = Drbg::new(9, "x");
    let all: Vec<u8> = (2..=60).collect();
    join(&mut r, G, &all);
    let g = group_ref(&G);
    // ten devices of account 3, one of each other
    let mut l: Vec<Device> = (100..110).map(|i| dev_of(3, i)).collect();
    l.extend((4..=60).map(dev));
    r.set_member_devices(l.iter().map(known).collect());
    let mut b = SetupBudget::default();
    let mut made = |r: &mut Device, b: &mut SetupBudget, d: &Device, now| r.answer_writer(b, to(d), &g, TAG, now, &mut rng).unwrap().is_some();
    let n = l[..10].iter().filter(|d| made(&mut r, &mut b, d, T0)).count();
    assert_eq!(n, GROUP_SETUPS_ACCOUNT_DAY as usize);
    let n = l[10..].iter().filter(|d| made(&mut r, &mut b, d, T0 + 1)).count();
    assert_eq!(n, (GROUP_SETUPS_DAY - GROUP_SETUPS_ACCOUNT_DAY) as usize);
    assert_eq!(r.sessions.len(), GROUP_SETUPS_DAY as usize);
    // whoever has a session costs nothing more, and what was kept is enough after a restart
    let mut b = SetupBudget::new(b.made().to_vec());
    assert!(made(&mut r, &mut b, &l[0], T0 + 2) && !made(&mut r, &mut b, &l[5], T0 + 2));
    // a clock that was ahead, and was set back, locks nobody out for longer than a day
    let mut ahead = SetupBudget::new(vec![([3; 32], T0 + 900 * DAY); 2]);
    assert!(!made(&mut r, &mut ahead, &l[5], T0 + 3));
    assert!(made(&mut r, &mut ahead, &l[5], T0 + 3 + DAY));
    assert!(made(&mut r, &mut b, &l[6], T0 + DAY + 1));
    // the budget isn't touched by a device whose keys aren't here
    let before = b.clone();
    let none = To { account: [4; 32], device: [0xEE; 16] };
    assert_eq!(r.answer_writer(&mut b, none, &g, TAG, T0 + DAY + 1, &mut Drbg::new(1, "x")), Ok(Some(vec![Event::NoSession { to: none }])));
    assert_eq!(b, before);
}

#[test]
fn the_writer_sets_up_with_those_who_have_not_come() {
    let (w, r, ..) = strangers();
    let t = |i: u8| To { account: [i; 32], device: [i; 16] };
    let l = [(t(3), 5), (to(&r), 9), (t(4), 7), (t(5), 7)];
    let wait = GROUP_SETUP_WAIT.as_millis() as u64;
    assert!(w.late_readers(&l, T0, T0 + wait - 1).is_empty());
    assert_eq!(w.late_readers(&l, T0, T0 + wait), [t(4), t(5), t(3)]);
}

#[test]
fn the_ack_of_a_copy_says_who_sent_it() {
    let r = dev(2);
    let all: Vec<To> = (0..498u16).map(|i| To { account: [i as u8; 32], device: [(i >> 8) as u8 + 1; 16] }).collect();
    let mine = CopyAcks::new(&root(&r), &G, all.iter().copied());
    let e = |arc| GroupEnvelope { arc, hint: [3; 8], sealed: Box::new([9; ENVELOPE_LEN - 13]) };
    let sent = e(Arc { from: 5, to: 900 });
    for t in [all[0], all[321], all[497]] {
        // what the sender was told in the hello
        let told = SecretKey32::from_bytes(*ack_key(&root(&r), &G, &t.account, &t.device).expose_secret());
        let s = copy_ack(&told, &sent);
        for slot0 in [[1; 8], [2; 8]] {
            let slot4 = ack_commit(&ack_tag(&s, &slot0));
            assert_eq!(mine.find(&sent, &slot0, &slot4), Some((t, s)));
            assert_eq!(mine.find(&sent, &[9; 8], &slot4), None);
        }
        // every copy has one ack, whatever its arc
        assert_eq!(copy_ack(&told, &e(Arc::default())), s);
    }
    assert_eq!(mine.find(&sent, &[1; 8], &[0xAB; 8]), None);
}

#[test]
fn what_may_come_under_a_groups_tags() {
    use hp_wire::session::*;
    let of = |kind| [ETYPE_RATCHET, ETYPE_CHUNK, ETYPE_SETUP, ETYPE_REQUEST, ETYPE_INVITE_BUNDLE, ETYPE_REINTRO, hp_wire::group::ETYPE_GROUP].into_iter().filter(|t| Under { kind, slot0: None }.allows(*t)).collect::<Vec<_>>();
    assert_eq!(of(CoverKind::Group), [ETYPE_RATCHET, ETYPE_SETUP, hp_wire::group::ETYPE_GROUP]);
    assert_eq!(of(CoverKind::Door), [ETYPE_REINTRO]);
    assert_eq!(of(CoverKind::Device), [ETYPE_RATCHET, ETYPE_CHUNK, ETYPE_SETUP, ETYPE_REINTRO, hp_wire::group::ETYPE_GROUP]);
    assert!(!of(CoverKind::Account).contains(&hp_wire::group::ETYPE_GROUP));
    // a member can't bring a contact request or an invite's bundle that way
    let (mut w, r, mut rng, _) = strangers();
    let ev = w.send_group(&[to(&r)], &part(1, "x"), T0, &mut rng).unwrap();
    let mut r = r;
    let e = envs(&ev).pop().unwrap();
    let out = r.deliver_on(9, &e, T0, &mut rng, Bringer::Unknown, Under { kind: CoverKind::Door, slot0: Some([0; 8]) });
    assert_eq!(out, [Event::Recv { tag: 9, result: "Malformed" }]);
}

/// Two groups with one `group_ref` can't be told apart (layouts §1).
#[test]
fn a_second_group_with_the_same_ref_is_refused() {
    let mut d = dev(1);
    let mut twin = G;
    twin[31] ^= 1;
    let l = vec![here(&d, G, &[1, 2], &[]), here(&d, twin, &[1, 3], &[])];
    let k = root(&d);
    assert_eq!(d.set_groups(l, BTreeSet::new(), k), Err(SessionError::WrongConversation));
    assert!(!d.member_only(&[2; 32]));
}

/// A measurement (spec §5.3): how many of 166 readers get a session with a writer, whose bundles all
/// come by one anchor, in turns. `cargo test --release … -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn how_many_setups_fit_through_one_link() {
    for beside in [1usize, 8, 16, 17, 24, 32, 50, 64, 100, 166] {
        let mut w = dev(1);
        let all: Vec<u8> = (1..=167).collect();
        join(&mut w, G, &all);
        let mut rng = Drbg::new(3, "x");
        let l: Vec<Vec<[u8; ENVELOPE_LEN]>> = (2..=167u8)
            .map(|i| {
                let mut r = dev(i);
                join(&mut r, G, &all);
                r.set_member_devices(vec![known(&w)]);
                envs(&r.setup(&known(&w), None, T0, &mut rng).unwrap())
            })
            .collect();
        w.set_member_devices((2..=167).map(|i| known(&dev(i))).collect());
        let mut tag = 0;
        for some in l.chunks(beside) {
            for i in 0..some[0].len() {
                for r in some {
                    tag += 1;
                    w.deliver_on(tag, &r[i], T0, &mut rng, Bringer::Link(1), Under { kind: CoverKind::Group, slot0: Some([1; 8]) });
                }
            }
        }
        println!("{beside} at a time: {} of 166", w.sessions.len());
    }
}
