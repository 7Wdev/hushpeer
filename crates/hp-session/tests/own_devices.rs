//! M5a §4.1, §5.2, §3.2 in the session layer: `SYNC` to own devices only, mailbox objects from
//! contacts only, neither in the message graph, and a revoked device forgotten.

use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_session::testkit::Drbg;
use hp_session::{Device, Event, Known, SessionError};
use hp_wire::session::{ctype, ContentObject};

const A: [u8; 32] = [0xA; 32];
const B: [u8; 32] = [0xB; 32];
const E: [u8; 16] = [1; 16];
const N: [u8; 16] = [3; 16];
const BD: [u8; 16] = [2; 16];

fn dev(i: u8, account: [u8; 32]) -> Device {
    Device::new(
        account,
        [i; 16],
        XWingSecretKey::from_seed(SecretBytes::from_array([i.wrapping_mul(3).wrapping_add(1); 32])),
        1,
        XwhSecretKey::from_seed(SecretBytes::from_array([i.wrapping_mul(5).wrapping_add(2); 32])),
    )
}

fn known(d: &Device) -> Known {
    let (spk_id, spk_pub) = d.spk_public();
    Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
}

fn unhex(s: &str) -> Vec<u8> {
    let s: Vec<u8> = s.bytes().filter(|b| b.is_ascii_hexdigit()).collect();
    s.chunks(2).map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap()).collect()
}

fn obj(ct: u8, payload: Vec<u8>) -> ContentObject {
    ContentObject { ctype: ct, sent_ms: 5, parents: vec![], payload }
}

fn sync_block() -> ContentObject {
    obj(ctype::SYNC, unhex(include_str!("../../hp-wire/tests/vectors/sync_block.hex")))
}

/// Emitted envelopes with their recipient.
fn emits(ev: &[Event]) -> Vec<([u8; 408], Option<[u8; 16]>)> {
    ev.iter().filter_map(|e| if let Event::Emit { envelope, to } = e { Some((*envelope, to.map(|t| t.device))) } else { None }).collect()
}

/// (account, device, content type, payload) of each `Event::Control`.
type Ctl<'a> = (&'a [u8; 32], &'a [u8; 16], u8, Vec<u8>);

fn controls(ev: &[Event]) -> Vec<Ctl<'_>> {
    ev.iter().filter_map(|e| if let Event::Control { account, device, ctype, payload, .. } = e { Some((account, device, *ctype, payload.0.to_vec())) } else { None }).collect()
}

fn msgs(ev: &[Event]) -> usize {
    ev.iter().filter(|e| matches!(e, Event::Msg { .. })).count()
}

fn results(ev: &[Event]) -> Vec<&'static str> {
    ev.iter().filter_map(|e| if let Event::Recv { result, .. } = e { Some(*result) } else { None }).collect()
}

struct World {
    e: Device,
    n: Device,
    b: Device,
    re: Drbg,
    rn: Drbg,
    rb: Drbg,
    tag: u64,
}

impl World {
    /// E and N are devices of account A, B the one device of a contact. E sets up sessions to N
    /// (an own device, contact mode, as for any device) and to B.
    fn new() -> World {
        let mut w = World { e: dev(1, A), n: dev(3, A), b: dev(2, B), re: Drbg::new(1, "E"), rn: Drbg::new(1, "N"), rb: Drbg::new(1, "B"), tag: 0 };
        let (ke, kn, kb) = (known(&w.e), known(&w.n), known(&w.b));
        w.e.known = vec![kn.clone(), kb.clone()];
        w.n.known = vec![ke.clone(), kb];
        w.b.known = vec![ke, kn.clone()];
        let to_n = w.e.setup(&kn, None, 0, &mut w.re).unwrap();
        let r = w.to(N, &to_n);
        assert_eq!(results(&r).last(), Some(&"ok"), "N accepts E's setup: {:?}", results(&r));
        let kb = known(&w.b);
        let to_b = w.e.setup(&kb, None, 0, &mut w.re).unwrap();
        let r = w.to(BD, &to_b);
        assert_eq!(results(&r).last(), Some(&"ok"));
        w
    }

    /// Delivers to device `d` every envelope of `ev` addressed to it or to everyone.
    fn to(&mut self, d: [u8; 16], ev: &[Event]) -> Vec<Event> {
        let mut out = Vec::new();
        for (env, to) in emits(ev) {
            if to.is_some_and(|t| t != d) {
                continue;
            }
            self.tag += 1;
            let (dv, rng) = match d {
                E => (&mut self.e, &mut self.re),
                N => (&mut self.n, &mut self.rn),
                _ => (&mut self.b, &mut self.rb),
            };
            out.extend(dv.deliver(self.tag, &env, 10, rng));
        }
        out
    }
}

#[test]
fn a_sync_reaches_own_devices_only_and_never_a_graph() {
    let mut w = World::new();
    let c = sync_block();
    let ev = w.e.send_content(&A, &c, 10, &mut w.re).unwrap();
    assert_eq!(msgs(&ev), 0, "the sender keeps no message");
    let out = emits(&ev);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].1, Some(N), "only the own other device");
    let got = w.to(N, &ev);
    assert_eq!(controls(&got), vec![(&A, &E, ctype::SYNC, c.payload.clone())]);
    assert_eq!(msgs(&got), 0);
    assert!(!w.e.graphs.contains_key(&A) && !w.n.graphs.contains_key(&A), "no own-conversation graph");
    assert!(w.e.take_rows().iter().all(|r| !matches!(r, hp_session::RowChange::Message { .. })));
    assert!(!w.n.save().windows(c.payload.len()).any(|x| x == c.payload.as_slice()), "the op is not in the saved state");
}

#[test]
fn a_sync_sent_to_one_own_device_reaches_that_device_alone() {
    let mut w = World::new();
    // a third own device M, known to E, with no session yet
    w.e.known.push(known(&dev(4, A)));
    let c = sync_block();
    let all = w.e.send_content(&A, &c, 10, &mut w.re).unwrap();
    assert!(all.iter().any(|e| matches!(e, Event::NoSession { to } if to.device == [4; 16])), "send_content goes to every own device");
    let ev = w.e.send_sync_to(&N, &c, 10, &mut w.re).unwrap();
    assert!(!ev.iter().any(|e| matches!(e, Event::NoSession { .. })), "M is not asked");
    let out = emits(&ev);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].1, Some(N));
    assert_eq!(controls(&w.to(N, &ev)), vec![(&A, &E, ctype::SYNC, c.payload.clone())]);
    assert!(w.e.send_sync_to(&[9; 16], &c, 10, &mut w.re).unwrap().is_empty(), "an unknown device gets nothing");
    let not_sync = obj(ctype::MANIFEST, vec![]);
    assert_eq!(w.e.send_sync_to(&N, &not_sync, 10, &mut w.re).err(), Some(SessionError::WrongConversation));
}

#[test]
fn a_large_sync_goes_by_pointer_to_own_devices() {
    let mut w = World::new();
    let c = obj(ctype::SYNC, unhex(include_str!("../../hp-wire/tests/vectors/sync_contact_added.hex")));
    assert!(c.payload.len() > 40_000);
    let ev = w.e.send_content(&A, &c, 10, &mut w.re).unwrap();
    assert!(emits(&ev).iter().any(|(_, to)| to.is_none()), "chunks");
    let got = w.to(N, &ev);
    let ctl = controls(&got);
    assert_eq!(ctl.len(), 1);
    assert_eq!((ctl[0].0, ctl[0].1, ctl[0].2), (&A, &E, ctype::SYNC));
    assert_eq!(ctl[0].3, c.payload);
    assert!(!w.n.graphs.contains_key(&A));
}

#[test]
fn the_wrong_conversation_is_refused_when_sending() {
    let mut w = World::new();
    assert_eq!(w.e.send_content(&B, &sync_block(), 10, &mut w.re).err(), Some(SessionError::WrongConversation));
    let text = obj(ctype::TEXT, b"note".to_vec());
    assert_eq!(w.e.send_content(&A, &text, 10, &mut w.re).err(), Some(SessionError::WrongConversation));
    let release = obj(ctype::MAILBOX_RELEASE, vec![0]);
    assert_eq!(w.e.send_content(&A, &release, 10, &mut w.re).err(), Some(SessionError::WrongConversation));
    let set = obj(ctype::ADDRESS_KEY_SET, vec![0; 318]);
    assert_eq!(w.e.send_content(&A, &set, 10, &mut w.re).err(), Some(SessionError::WrongConversation), "the own set goes by `SYNC`");
}

/// Step 6a: the account's own manifest and prekey records go straight to own other devices in
/// the own conversation (M5a §2.5 step 5, §3.2 step 6), inline or by pointer, and never enter a
/// graph: N gets each as a control object named with E, the session's own peer device.
#[test]
fn own_manifest_and_prekey_records_reach_own_devices_only_and_never_a_graph() {
    let mut w = World::new();
    for (ct, len) in [(ctype::MANIFEST, 300), (ctype::MANIFEST, 6_000), (ctype::PREKEY, 300)] {
        let c = obj(ct, vec![ct; len]);
        let ev = w.e.send_content(&A, &c, 10, &mut w.re).unwrap();
        assert_eq!(msgs(&ev), 0, "the sender keeps no message");
        assert!(emits(&ev).iter().all(|(_, to)| to.is_none() || *to == Some(N)), "only the own other device");
        let got = w.to(N, &ev);
        assert_eq!(controls(&got), vec![(&A, &E, ct, c.payload.clone())]);
        assert_eq!(msgs(&got), 0);
    }
    assert!(!w.e.graphs.contains_key(&A) && !w.n.graphs.contains_key(&A), "no own-conversation graph");
}

/// A contact's prekey record sent to the account is the contact's, in its own conversation: it
/// never comes up as an own record.
#[test]
fn a_contacts_prekey_record_is_never_an_own_control_object() {
    let mut w = World::new();
    let hi = obj(ctype::TEXT, b"hi".to_vec());
    let ev = w.e.send_content(&B, &hi, 10, &mut w.re).unwrap();
    let _ = w.to(BD, &ev);
    let pk = obj(ctype::PREKEY, vec![7; 300]);
    let ev = w.b.send_content(&A, &pk, 11, &mut w.rb).unwrap();
    let got = w.to(E, &ev);
    assert!(controls(&got).is_empty());
    assert!(got.iter().any(|e| matches!(e, Event::Msg { conv, .. } if *conv == B)), "in B's conversation");
}

#[test]
fn a_sync_from_a_contact_is_dropped() {
    let mut w = World::new();
    // B answers once so it has a sending chain, then forges a `SYNC` in its session with E
    let hi = obj(ctype::TEXT, b"hi".to_vec());
    let ev = w.e.send_content(&B, &hi, 10, &mut w.re).unwrap();
    let got = w.to(BD, &ev);
    assert_eq!(msgs(&got), 1);
    let sid = w.b.active_session(&A, &E).unwrap();
    let ev = w.b.send_in_session(&sid, &sync_block(), 11, &mut w.rb).unwrap();
    let got = w.to(E, &ev);
    assert_eq!(results(&got), vec!["ok"], "it decrypts");
    assert!(controls(&got).is_empty(), "but is not passed on");
    assert_eq!(msgs(&got), 0);
}

#[test]
fn mailbox_objects_go_to_the_contact_only_and_come_from_contacts_only() {
    let mut w = World::new();
    let release = obj(ctype::MAILBOX_RELEASE, unhex(include_str!("../../hp-wire/tests/vectors/mbox_release.hex")));
    let ev = w.e.send_content(&B, &release, 10, &mut w.re).unwrap();
    assert_eq!(msgs(&ev), 0);
    assert!(emits(&ev).iter().all(|(_, to)| *to == Some(BD)), "not to own devices");
    let got = w.to(BD, &ev);
    assert_eq!(controls(&got), vec![(&A, &E, ctype::MAILBOX_RELEASE, release.payload.clone())]);
    assert!(w.b.graphs.get(&A).is_none_or(|g| g.order().is_empty()));

    // a malformed one is dropped after decryption (z1: our own sender refuses it)
    let bad = obj(ctype::MAILBOX_RELEASE, vec![9, 9]);
    assert_eq!(w.e.send_content(&B, &bad, 11, &mut w.re).err(), Some(hp_session::SessionError::Malformed));
    let ev = w.e.send_content_unparsed(&B, &bad, 11, &mut w.re).unwrap();
    let got = w.to(BD, &ev);
    assert_eq!(results(&got), vec!["ok"]);
    assert!(controls(&got).is_empty());

    // from an own device (in its session, so without `conv_peer`) it is dropped
    let ev = w.e.send_content(&A, &sync_block(), 12, &mut w.re).unwrap();
    w.to(N, &ev);
    let sid = w.n.active_session(&A, &E).unwrap();
    let ev = w.n.send_in_session(&sid, &release, 13, &mut w.rn).unwrap();
    let got = w.to(E, &ev);
    assert_eq!(results(&got), vec!["ok"]);
    assert!(controls(&got).is_empty());
}

#[test]
fn a_message_reaches_the_contact_and_own_devices_in_the_contacts_conversation() {
    let mut w = World::new();
    let hi = obj(ctype::TEXT, b"hello".to_vec());
    let ev = w.e.send_content(&B, &hi, 10, &mut w.re).unwrap();
    let to: Vec<_> = emits(&ev).into_iter().map(|(_, t)| t).collect();
    assert_eq!(to, vec![Some(N), Some(BD)], "by (account, device)");
    let got = w.to(N, &ev);
    assert!(got.iter().any(|e| matches!(e, Event::Msg { conv, .. } if *conv == B)), "stored in B's conversation");
    let node = w.n.graphs.get(&B).unwrap().nodes.values().next().unwrap();
    assert_eq!((node.sender_account, node.sender_device), (A, E), "as sent by the account");
}

#[test]
fn a_forgotten_device_gets_nothing_and_is_heard_no_more() {
    let mut w = World::new();
    let ev = w.e.send_content(&A, &sync_block(), 10, &mut w.re).unwrap();
    w.to(N, &ev);
    let sid = w.n.active_session(&A, &E).unwrap();
    w.e.forget_device(&A, &N);
    assert!(w.e.active_session(&A, &N).is_none());
    assert!(w.e.known.iter().all(|k| k.device_id != N));
    // nothing more goes to N
    let ev = w.e.send_content(&A, &sync_block(), 11, &mut w.re).unwrap();
    assert!(emits(&ev).is_empty());
    // and what N still sends opens in no session
    let ev = w.n.send_in_session(&sid, &sync_block(), 12, &mut w.rn).unwrap();
    let got = w.to(E, &ev);
    assert!(controls(&got).is_empty());
    assert!(!results(&got).contains(&"ok"), "{:?}", results(&got));
}

/// Stand-in's addition 1 (M5a §3.2): own-device content only from a device in the own manifest.
/// A session with a device of the own account that `known` doesn't list carries nothing.
#[test]
fn own_device_content_needs_the_device_in_the_own_manifest() {
    let mut w = World::new();
    // N no longer lists E (as if E were not in N's copy of the own manifest)
    w.n.known.retain(|k| k.device_id != E);
    let ev = w.e.send_content(&A, &sync_block(), 10, &mut w.re).unwrap();
    let got = w.to(N, &ev);
    assert!(controls(&got).is_empty(), "a SYNC from an unlisted own device is dropped");
    // nor does a copy of a message to the contact's conversation arrive
    let c = obj(ctype::TEXT, b"hi".to_vec());
    let ev = w.e.send_content(&B, &c, 11, &mut w.re).unwrap();
    let got = w.to(N, &ev);
    assert_eq!(msgs(&got), 0);
    assert!(!w.n.graphs.contains_key(&B));
}

/// The ids and times of the `Event::OwnRead`s.
fn own_reads(ev: &[Event]) -> Vec<([u8; 16], [u8; 32], u64, usize)> {
    ev.iter().filter_map(|e| if let Event::OwnRead { device, conv, at_ms, ids } = e { Some((*device, *conv, *at_ms, ids.len())) } else { None }).collect()
}

fn read(ids: usize, parents: Vec<[u8; 8]>, sent_ms: u64) -> ContentObject {
    let mut p = vec![ids as u8];
    for k in 0..ids {
        p.extend_from_slice(&[k as u8 + 1; 8]);
    }
    ContentObject { ctype: ctype::READ, sent_ms, parents, payload: p }
}

/// M5a §4.1: a `READ` for own devices only (receipts off) goes to them and to nobody else, enters
/// no graph on either side, and so is never the parent of a later message, which would show the
/// contact that something was kept from it. Inline and by pointer.
#[test]
fn a_read_for_own_devices_only_enters_no_graph() {
    for n in [1, 50] {
        let mut w = World::new();
        let first = ContentObject { ctype: ctype::TEXT, sent_ms: 5, parents: vec![], payload: b"one".to_vec() };
        let ev = w.e.send_content(&B, &first, 5, &mut w.re).unwrap();
        w.to(N, &ev);
        w.to(BD, &ev);
        w.e.take_rows();
        w.n.take_rows();
        let heads = (w.e.graphs[&B].parents_for_new(), w.n.graphs[&B].parents_for_new());
        let ev = w.e.send_own_read(&B, &read(n, vec![], 9), &N, 10, &mut w.re).unwrap();
        assert!(emits(&ev).iter().all(|(_, to)| to.is_none_or(|t| t == N)) && !emits(&ev).is_empty(), "to N alone");
        let got = w.to(N, &ev);
        assert_eq!((own_reads(&got), msgs(&got)), (vec![(E, B, 9, n)], 0));
        assert_eq!((w.e.graphs[&B].parents_for_new(), w.n.graphs[&B].parents_for_new()), heads, "no later message names it");
        for d in [&mut w.e, &mut w.n] {
            assert!(!d.take_rows().iter().any(|r| matches!(r, hp_session::RowChange::Message { .. })), "nor is it a row, so no history copy or gap offer has it");
        }
    }
}

/// The receiver keeps out of the graph that one shape and no other: a `READ` with no parents, from
/// an own device, as its own. A contact's `READ` is a message like any other, whatever its
/// parents, and so is an own one that has parents (receipts on).
#[test]
fn only_an_own_devices_read_without_parents_skips_the_graph() {
    let mut w = World::new();
    let out = w.b.setup(&known(&w.e), None, 0, &mut w.rb).unwrap();
    w.to(E, &out);
    let ev = w.b.send_content(&A, &read(1, vec![], 9), 10, &mut w.rb).unwrap();
    let got = w.to(E, &ev);
    assert_eq!((own_reads(&got).len(), msgs(&got)), (0, 1), "a contact's");
    let ev = w.e.send_content(&B, &read(1, vec![[7; 8]], 9), 10, &mut w.re).unwrap();
    let got = w.to(N, &ev);
    assert_eq!((own_reads(&got).len(), msgs(&got)), (0, 1), "an own one with parents");
    // another type without parents
    let ev = w.e.send_content(&B, &ContentObject { ctype: ctype::TEXT, sent_ms: 5, parents: vec![], payload: b"one".to_vec() }, 5, &mut w.re).unwrap();
    assert_eq!(msgs(&w.to(N, &ev)), 1);
    // what `send_own_read` takes
    for (c, conv) in [(read(1, vec![[7; 8]], 9), B), (read(1, vec![], 9), A), (ContentObject { ctype: ctype::DELIVERED, sent_ms: 9, parents: vec![], payload: vec![1, 1, 1, 1, 1, 1, 1, 1, 1] }, B)] {
        assert_eq!(w.e.send_own_read(&conv, &c, &N, 10, &mut w.re).err(), Some(SessionError::WrongConversation));
    }
    // to an own other device only
    for d in [E, BD, [0x77; 16]] {
        assert_eq!(w.e.send_own_read(&B, &read(1, vec![], 9), &d, 10, &mut w.re).err(), Some(SessionError::WrongConversation), "{d:?}");
    }
}
