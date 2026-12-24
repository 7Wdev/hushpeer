//! M5a §4.5 rule A in the session layer: an own device forwards a contact's message to a newly
//! linked own device, which holds it under the contact's own id; the checks on a forward; the
//! offers of ids and the gap requests between own devices; rule B's re-send to a contact's
//! remaining devices with the same id.

use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_session::graph::message_id;
use hp_session::testkit::Drbg;
use hp_session::{Device, Event, Known, SessionError};
use hp_wire::session::{ctype, ContentObject, DeviceMessage, DmBody};

const A: [u8; 32] = [0xA; 32];
const B: [u8; 32] = [0xB; 32];
const E: [u8; 16] = [1; 16];
const BD: [u8; 16] = [2; 16];
const N: [u8; 16] = [3; 16];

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

fn text(s: &str, sent_ms: u64) -> ContentObject {
    ContentObject { ctype: ctype::TEXT, sent_ms, parents: vec![], payload: s.as_bytes().to_vec() }
}

fn emits(ev: &[Event]) -> Vec<([u8; 400], Option<[u8; 16]>)> {
    ev.iter().filter_map(|e| if let Event::Emit { envelope, to } = e { Some((*envelope, to.map(|t| t.device))) } else { None }).collect()
}

/// (conversation, id, content) of each `Event::Msg`.
fn msgs(ev: &[Event]) -> Vec<([u8; 32], [u8; 8], Vec<u8>)> {
    ev.iter().filter_map(|e| if let Event::Msg { conv, id, content, .. } = e { Some((*conv, *id, content.clone())) } else { None }).collect()
}

/// (device, conversation, content type, ids) of an `Event::Offer`.
type Offer = ([u8; 16], [u8; 32], u8, Vec<[u8; 8]>);

fn offers(ev: &[Event]) -> Vec<Offer> {
    ev.iter().filter_map(|e| if let Event::Offer { device, conv, ctype, ids } = e { Some((*device, *conv, *ctype, ids.clone())) } else { None }).collect()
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
    /// E and N are devices of account A, B the one device of contact B. E has sessions to N and
    /// B, N one to B; B knows only E at first (N's manifest has not reached it).
    fn new() -> World {
        let mut w = World { e: dev(1, A), n: dev(3, A), b: dev(2, B), re: Drbg::new(7, "E"), rn: Drbg::new(7, "N"), rb: Drbg::new(7, "B"), tag: 0 };
        let (ke, kn, kb) = (known(&w.e), known(&w.n), known(&w.b));
        w.e.known = vec![kn.clone(), kb.clone()];
        w.n.known = vec![ke.clone(), kb.clone()];
        w.b.known = vec![ke];
        let s = w.e.setup(&kn, None, 0, &mut w.re).unwrap();
        w.to(N, &s);
        let s = w.e.setup(&kb, None, 0, &mut w.re).unwrap();
        w.to(BD, &s);
        let s = w.n.setup(&kb, None, 0, &mut w.rn).unwrap();
        w.to(BD, &s);
        w
    }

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

    /// B writes `c` to account A; E gets it. Returns E's events and the content bytes.
    fn b_writes(&mut self, c: &ContentObject) -> (Vec<Event>, Vec<u8>) {
        let ev = self.b.send_content(&A, c, 10, &mut self.rb).unwrap();
        let got = self.to(E, &ev);
        (got, c.encode().unwrap())
    }

    /// E's session to N, to put a hand-made device message on the wire.
    fn raw_e_to_n(&mut self, dm: &DeviceMessage) -> Vec<Event> {
        let i = self.e.sessions.iter().position(|s| s.peer_device == N).unwrap();
        let env = self.e.sessions[i].encrypt(&dm.encode().unwrap(), 10, &mut self.re, &mut hp_session::NoTrace).unwrap();
        self.tag += 1;
        self.n.deliver(self.tag, &env, 10, &mut self.rn)
    }
}

#[test]
fn a_forwarded_message_has_the_contacts_id_and_a_later_copy_from_the_contact_is_a_duplicate() {
    let mut w = World::new();
    let c = text("hello E", 100);
    let (got, bytes) = w.b_writes(&c);
    let id = message_id(&B, &BD, &bytes);
    assert_eq!(msgs(&got), vec![(B, id, bytes.clone())], "E holds B's message");
    let fwd = w.e.forward_to(&N, &B, &BD, &bytes, 20, &mut w.re).unwrap();
    assert!(msgs(&fwd).is_empty(), "E's graph is unchanged");
    assert_eq!(emits(&fwd).iter().map(|e| e.1).collect::<Vec<_>>(), vec![Some(N)], "to N only");
    let got = w.to(N, &fwd);
    assert_eq!(msgs(&got), vec![(B, id, bytes.clone())], "N holds it under B's own id");
    let node = &w.n.graphs[&B].nodes[&id];
    assert_eq!((node.sender_account, node.sender_device, node.sent_ms), (B, BD, 100), "sent by B's device, at B's time");
    // B learns N and sends the same object to N: a duplicate
    w.b.known.push(known(&w.n));
    let ev = w.b.send_content(&A, &c, 30, &mut w.rb).unwrap();
    assert!(msgs(&w.to(N, &ev)).is_empty(), "the copy from B is dropped by id");
}

#[test]
fn a_long_message_is_forwarded_by_pointer() {
    let mut w = World::new();
    let c = text(&"x".repeat(3000), 100);
    let (_, bytes) = w.b_writes(&c);
    let fwd = w.e.forward_to(&N, &B, &BD, &bytes, 20, &mut w.re).unwrap();
    let to = emits(&fwd);
    assert!(to.len() > 2 && to.iter().all(|e| e.1 == Some(N)), "its chunks, for N alone (orch, issue #1, 7975901764)");
    let got = w.to(N, &fwd);
    assert_eq!(msgs(&got), vec![(B, message_id(&B, &BD, &bytes), bytes)]);
}

#[test]
fn a_forward_is_refused_for_a_blocked_contact_or_a_device_not_in_its_manifest() {
    let mut w = World::new();
    let (_, bytes) = w.b_writes(&text("hi", 100));
    // a device B's manifest does not list
    let other = [9u8; 16];
    let dm = |orig: [u8; 16]| DeviceMessage { conv_peer: Some(B), orig_device: Some(orig), forward: true, body: DmBody::Inline(zeroize::Zeroizing::new(bytes.clone())) };
    assert!(msgs(&w.raw_e_to_n(&dm(other))).is_empty(), "not a device of B's manifest");
    // the same device from the manifest N got with its link (dropped since): taken
    w.n.link_devices.insert((B, other));
    assert_eq!(msgs(&w.raw_e_to_n(&dm(other))).len(), 1, "a device of the manifest N got with its link");
    // a blocked contact
    w.n.block(B);
    let (_, bytes2) = w.b_writes(&text("again", 101));
    let dm2 = DeviceMessage { conv_peer: Some(B), orig_device: Some(BD), forward: true, body: DmBody::Inline(zeroize::Zeroizing::new(bytes2)) };
    assert!(msgs(&w.raw_e_to_n(&dm2)).is_empty(), "a blocked contact");
    // the own account as the conversation
    let dm3 = DeviceMessage { conv_peer: Some(A), orig_device: Some(E), forward: true, body: DmBody::Inline(zeroize::Zeroizing::new(text("own", 5).encode().unwrap())) };
    assert!(msgs(&w.raw_e_to_n(&dm3)).is_empty(), "never the own conversation");
}

#[test]
fn a_forward_carries_only_what_a_peer_may_send() {
    let mut w = World::new();
    for (ct, payload) in [(ctype::GAP_REQUEST, [&[1u8][..], &[7; 8][..]].concat()), (ctype::DELIVERED, [&[1u8][..], &[7; 8][..]].concat()), (ctype::STALE_VERSION, vec![0, 0, 0, 0, 0, 0, 0, 9])] {
        let bytes = ContentObject { ctype: ct, sent_ms: 5, parents: vec![], payload }.encode().unwrap();
        let dm = DeviceMessage { conv_peer: Some(B), orig_device: Some(BD), forward: true, body: DmBody::Inline(zeroize::Zeroizing::new(bytes.clone())) };
        let got = w.raw_e_to_n(&dm);
        assert!(msgs(&got).is_empty() && offers(&got).is_empty(), "content type {ct:#04x}");
        assert!(matches!(w.e.forward_to(&N, &B, &BD, &bytes, 20, &mut w.re), Err(SessionError::WrongConversation)), "E does not forward {ct:#04x}");
    }
    // allowed: an edit, carried under B's id
    let bytes = ContentObject { ctype: ctype::EDIT, sent_ms: 5, parents: vec![], payload: [&[7u8; 8][..], b"new"].concat() }.encode().unwrap();
    let dm = DeviceMessage { conv_peer: Some(B), orig_device: Some(BD), forward: true, body: DmBody::Inline(zeroize::Zeroizing::new(bytes.clone())) };
    assert_eq!(msgs(&w.raw_e_to_n(&dm)), vec![(B, message_id(&B, &BD, &bytes), bytes)]);
}

/// A contact cannot forward: a device message from a contact's session with the forward flags
/// (`self_sync` from a peer) is dropped, and E forwards only to an own device.
#[test]
fn only_an_own_device_forwards_and_only_to_an_own_device() {
    let mut w = World::new();
    let kn = known(&w.n);
    w.b.known.push(kn.clone());
    let s = w.b.setup(&kn, None, 5, &mut w.rb).unwrap();
    w.to(N, &s);
    let bytes = text("not mine", 5).encode().unwrap();
    let dm = DeviceMessage { conv_peer: Some(B), orig_device: Some(BD), forward: true, body: DmBody::Inline(zeroize::Zeroizing::new(bytes.clone())) };
    let i = w.b.sessions.iter().position(|s| s.peer_device == N).unwrap();
    let env = w.b.sessions[i].encrypt(&dm.encode().unwrap(), 10, &mut w.rb, &mut hp_session::NoTrace).unwrap();
    assert!(msgs(&w.n.deliver(99, &env, 10, &mut w.rn)).is_empty());
    assert!(w.e.forward_to(&BD, &B, &BD, &bytes, 20, &mut w.re).is_err(), "never to a contact");
    assert!(w.e.forward_to(&E, &B, &BD, &bytes, 20, &mut w.re).is_err(), "never to itself");
}

#[test]
fn offers_and_gap_requests_pass_between_own_devices_only_and_never_enter_a_graph() {
    let mut w = World::new();
    let ids: Vec<[u8; 8]> = (0..40u8).map(|i| [i; 8]).collect();
    let have = ContentObject { ctype: ctype::HAVE_IDS, sent_ms: 5, parents: vec![], payload: [&[40u8][..], &ids.concat()].concat() };
    let ev = w.e.send_offer_to(&N, &B, &have, 20, &mut w.re).unwrap();
    assert!(msgs(&ev).is_empty());
    let got = w.to(N, &ev);
    assert_eq!(offers(&got), vec![(E, B, ctype::HAVE_IDS, ids.clone())], "40 ids, by pointer");
    assert!(msgs(&got).is_empty() && !w.n.graphs.get(&B).is_some_and(|g| !g.nodes.is_empty()));
    let gap = ContentObject { ctype: ctype::GAP_REQUEST, sent_ms: 6, parents: vec![], payload: [&[1u8][..], &[3u8; 8][..]].concat() };
    let ev = w.n.send_offer_to(&E, &B, &gap, 21, &mut w.rn).unwrap();
    let got = w.to(E, &ev);
    assert_eq!(offers(&got), vec![(N, B, ctype::GAP_REQUEST, vec![[3u8; 8]])]);
    // never to a contact, never by send_content, never another type
    assert!(w.e.send_offer_to(&BD, &B, &have, 22, &mut w.re).is_err());
    assert!(matches!(w.e.send_content(&B, &have, 22, &mut w.re), Err(SessionError::WrongConversation)));
    assert!(w.e.send_offer_to(&N, &B, &text("x", 1), 22, &mut w.re).is_err());
    assert!(w.e.send_offer_to(&N, &A, &gap, 22, &mut w.re).is_err(), "not about the own conversation");
    // a HAVE_IDS from a contact: dropped; a contact's GAP_REQUEST is no offer
    let raw = |w: &mut World, c: &ContentObject| {
        let dm = DeviceMessage { conv_peer: None, orig_device: None, forward: false, body: DmBody::Inline(zeroize::Zeroizing::new(c.encode().unwrap())) };
        let i = w.b.sessions.iter().position(|s| s.peer_device == E).unwrap();
        let env = w.b.sessions[i].encrypt(&dm.encode().unwrap(), 10, &mut w.rb, &mut hp_session::NoTrace).unwrap();
        w.tag += 1;
        w.e.deliver(w.tag, &env, 10, &mut w.re)
    };
    let have1 = ContentObject { ctype: ctype::HAVE_IDS, sent_ms: 5, parents: vec![], payload: [&[1u8][..], &[3u8; 8][..]].concat() };
    let got = raw(&mut w, &have1);
    assert!(offers(&got).is_empty() && msgs(&got).is_empty(), "a contact's HAVE_IDS");
    assert!(offers(&raw(&mut w, &gap)).is_empty(), "a contact's GAP_REQUEST is no offer");
}

#[test]
fn rule_b_re_sends_with_the_same_id_to_the_named_devices_only() {
    let mut w = World::new();
    // A's device E writes to B; B's new device B2 joins B's manifest later
    let mut b2 = dev(4, B);
    b2.known = vec![known(&w.e)];
    let mut rb2 = Drbg::new(7, "B2");
    let c = text("queued for the old phone", 50);
    let ev = w.e.send_content(&B, &c, 50, &mut w.re).unwrap();
    let id = msgs(&ev)[0].1;
    let bytes = c.encode().unwrap();
    w.e.known.push(known(&b2));
    let s = w.e.setup(&known(&b2), None, 60, &mut w.re).unwrap();
    for (env, to) in emits(&s) {
        if to.is_none_or(|t| t == b2.device_id) {
            b2.deliver(1, &env, 60, &mut rb2);
        }
    }
    let re = w.e.resend_to(&B, &bytes, &[b2.device_id], 70, &mut w.re).unwrap();
    assert!(msgs(&re).is_empty(), "the graph is not touched");
    assert_eq!(emits(&re).iter().map(|e| e.1).collect::<Vec<_>>(), vec![Some(b2.device_id)], "the named device only, no own device");
    let mut got = Vec::new();
    for (env, _) in emits(&re) {
        got.extend(b2.deliver(2, &env, 70, &mut rb2));
    }
    assert_eq!(msgs(&got).iter().map(|m| m.1).collect::<Vec<_>>(), vec![id], "the same id");
    // only this device's own message held in that conversation
    let (_, from_b) = w.b_writes(&text("B's", 80));
    assert!(w.e.resend_to(&B, &from_b, &[b2.device_id], 90, &mut w.re).is_err());
    assert!(w.e.resend_to(&B, &text("never sent", 1).encode().unwrap(), &[b2.device_id], 90, &mut w.re).is_err());
}

/// A message sent while there was no session with an own device is the same message when its copy
/// goes later: this device's own, with the same id, in the contact's conversation; and not a
/// forward or a re-send, which claim another device. Only a message this device sent and holds,
/// and only to a current own other device.
#[test]
fn a_copy_that_goes_later_to_an_own_device_is_the_same_message() {
    let mut w = World::new();
    let m = [9; 16];
    let mut late = Device::new(A, m, XWingSecretKey::from_seed(SecretBytes::from_array([10; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([11; 32])));
    late.known = vec![known(&w.e), known(&w.b)];
    let mut rm = Drbg::new(7, "M");
    w.e.known.push(known(&late));
    for (k, len) in [(0u64, 20usize), (1, 3_000)] {
        let c = text(&"x".repeat(len), 50 + k);
        let ev = w.e.send_content(&B, &c, 50, &mut w.re).unwrap();
        assert_eq!(ev.iter().any(|e| matches!(e, Event::NoSession { to } if to.device == m)), k == 0, "control");
        let id = msgs(&ev)[0].1;
        let bytes = c.encode().unwrap();
        if k == 0 {
            let none = w.e.copy_to_own(&m, &B, &bytes, 55, &mut w.re).unwrap();
            assert!(emits(&none).is_empty(), "no session yet");
            for (env, to) in emits(&w.e.setup(&known(&late), None, 60, &mut w.re).unwrap()) {
                if to.is_none_or(|t| t == m) {
                    late.deliver(1, &env, 60, &mut rm);
                }
            }
        }
        let out = w.e.copy_to_own(&m, &B, &bytes, 70, &mut w.re).unwrap();
        assert!(msgs(&out).is_empty(), "the graph is not touched");
        assert!(emits(&out).iter().all(|(_, to)| to.is_none_or(|t| t == m)), "that device only");
        let mut got = Vec::new();
        for (env, _) in emits(&out) {
            got.extend(late.deliver(2, &env, 70, &mut rm));
        }
        assert_eq!(msgs(&got), vec![(B, id, bytes)], "{len} bytes: the same id, in B's conversation");
        assert!(got.iter().any(|e| matches!(e, Event::Msg { from_peer: true, .. })), "E's own, no claim of another device");
        let n = &late.graphs[&B].nodes[&id];
        assert_eq!((n.sender_account, n.sender_device), (A, E));
    }
    let (_, from_b) = w.b_writes(&text("B's", 80));
    assert!(w.e.copy_to_own(&m, &B, &from_b, 90, &mut w.re).is_err(), "a contact's message is forwarded, not copied");
    let own = text("mine", 91);
    let mine = own.encode().unwrap();
    assert!(w.e.copy_to_own(&m, &B, &mine, 90, &mut w.re).is_err(), "never sent");
    w.e.send_content(&B, &own, 91, &mut w.re).unwrap();
    assert!(w.e.copy_to_own(&E, &B, &mine, 92, &mut w.re).is_err(), "not to itself");
    assert!(w.e.copy_to_own(&[0x44; 16], &B, &mine, 92, &mut w.re).is_err(), "not to a device that is not listed");
    assert!(w.e.copy_to_own(&m, &A, &mine, 92, &mut w.re).is_err(), "not in the own conversation");
}

/// An identity object to one device goes to that device of that account, although a contact lists
/// a device with the same id (`send_identity_to`); nothing but identity objects goes that way.
#[test]
fn an_identity_object_to_one_device_names_its_account() {
    let mut w = World::new();
    // contact B claims a device with N's id
    let mut claimed = known(&w.b);
    claimed.device_id = N;
    w.e.known.push(claimed);
    let m = ContentObject { ctype: ctype::MANIFEST, sent_ms: 5, parents: vec![], payload: vec![7; 300] };
    let to = |ev: &[Event]| ev.iter().filter_map(|e| match e { Event::Emit { to: Some(t), .. } => Some((t.account, t.device, true)), Event::NoSession { to: t } => Some((t.account, t.device, false)), _ => None }).collect::<std::collections::BTreeSet<_>>();
    let own = w.e.send_identity_to(&A, &N, &m, 10, &mut w.re).unwrap();
    assert_eq!(to(&own).into_iter().collect::<Vec<_>>(), vec![(A, N, true)]);
    let b = w.e.send_identity_to(&B, &BD, &m, 10, &mut w.re).unwrap();
    assert_eq!(to(&b).into_iter().collect::<Vec<_>>(), vec![(B, BD, true)]);
    let n = w.e.send_identity_to(&B, &N, &m, 10, &mut w.re).unwrap();
    assert_eq!(to(&n).into_iter().collect::<Vec<_>>(), vec![(B, N, false)], "B's device, not the own one");
    assert!(w.e.send_identity_to(&B, &BD, &text("hello", 1), 10, &mut w.re).is_err());
}
