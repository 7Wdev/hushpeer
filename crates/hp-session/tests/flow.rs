//! `Device::deliver_flow` (M3 §6.7): what a `Flow` frame may leave behind. The frame brought no
//! postage and passed no router, and any node this device has a link with can send one.

use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_session::testkit::Drbg;
use hp_session::{Device, Event, Known};
use hp_wire::consts::{FRAGMENT_OBJECTS_MAX, HELD_ENVELOPES_MAX};
use hp_wire::session::{ctype, ContentObject, Envelope};

const B: [u8; 32] = [0xB; 32];
type Env = [u8; 400];

fn dev(i: u8, account: u8) -> Device {
    Device::new([account; 32], [i; 16], XWingSecretKey::from_seed(SecretBytes::from_array([i ^ 0x55; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([i ^ 0xAA; 32])))
}
fn known(d: &Device) -> Known {
    let (spk_id, spk_pub) = d.spk_public();
    Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
}
fn emits(ev: &[Event]) -> Vec<Env> {
    ev.iter().filter_map(|e| if let Event::Emit { envelope, .. } = e { Some(*envelope) } else { None }).collect()
}
fn result(ev: &[Event]) -> &'static str {
    ev.iter().find_map(|e| if let Event::Recv { result, .. } = e { Some(*result) } else { None }).unwrap()
}
fn text(t: u64, len: usize) -> ContentObject {
    ContentObject { ctype: ctype::TEXT, sent_ms: t, parents: vec![], payload: vec![b'x'; len] }
}
fn msgs(ev: &[Event]) -> usize {
    ev.iter().filter(|e| matches!(e, Event::Msg { .. })).count()
}
fn chunk(e: &Env) -> bool {
    matches!(Envelope::decode(e), Ok(Envelope::Chunk(_)))
}

struct W {
    a: Device,
    b: Device,
    ra: Drbg,
    rb: Drbg,
}

/// A has a session with B, or (`session: false`) only knows it.
fn world(seed: u8, session: bool) -> W {
    let (mut a, mut b) = (dev(1, 0xA), dev(2, 0xB));
    a.known = vec![known(&b)];
    b.known = vec![known(&a)];
    let mut w = W { a, b, ra: Drbg::new(seed.into(), "A"), rb: Drbg::new(seed.into(), "B") };
    for (i, f) in emits(&w.a.setup(&known(&w.b), None, 0, &mut w.ra).unwrap()).iter().enumerate() {
        if session {
            w.b.deliver(i as u64, f, 1, &mut w.rb);
        }
    }
    w.b.take_rows();
    w
}

/// B's whole state, and that no row waits: `deliver_flow` left nothing if it is the same after.
fn state(b: &mut Device) -> Vec<u8> {
    assert!(b.take_rows().is_empty(), "no row");
    b.save()
}

#[test]
fn a_fragment_is_never_taken() {
    let mut w = world(1, false);
    let mut a = dev(1, 0xA);
    a.known = vec![known(&w.b)];
    let setup = emits(&a.setup(&known(&w.b), None, 0, &mut w.ra).unwrap());
    let before = state(&mut w.b);
    for i in 0..3 {
        for (n, f) in setup.iter().enumerate() {
            assert_eq!(result(&w.b.deliver_flow(100 * i + n as u64, f, 1, &mut w.rb)), "refused");
        }
    }
    assert_eq!(state(&mut w.b), before);
    // the same setup as paid bundles still opens
    for (n, f) in setup.iter().enumerate() {
        w.b.deliver(1000 + n as u64, f, 2, &mut w.rb);
    }
    assert_eq!(w.b.sessions.len(), 1);
}

#[test]
fn a_ratchet_envelope_is_taken_only_when_a_session_opens_it_now() {
    let mut w = world(2, false);
    let setup = {
        // A's setup, kept back from B
        let mut a = dev(3, 0xA);
        a.known = vec![known(&w.b)];
        w.b.known = vec![known(&a)];
        let s = emits(&a.setup(&known(&w.b), None, 0, &mut w.ra).unwrap());
        w.a = a;
        s
    };
    let e = emits(&w.a.send_content(&B, &text(5, 10), 5, &mut w.ra).unwrap());
    assert_eq!(e.len(), 1);
    let before = state(&mut w.b);
    for t in 0..(2 * u64::from(HELD_ENVELOPES_MAX)) {
        assert_eq!(result(&w.b.deliver_flow(t, &e[0], 5, &mut w.rb)), "undecryptable");
    }
    assert_eq!(state(&mut w.b), before, "not held, and not marked as seen");
    // it was not used up: the same envelope as a paid bundle is delivered once the session is there
    for (n, f) in setup.iter().enumerate() {
        w.b.deliver(5000 + n as u64, f, 6, &mut w.rb);
    }
    let ev = w.b.deliver_flow(6000, &e[0], 7, &mut w.rb);
    assert_eq!((result(&ev), msgs(&ev)), ("ok", 1), "and on a link");
    assert_eq!(result(&w.b.deliver_flow(6001, &e[0], 7, &mut w.rb)), "dup");
}

#[test]
fn a_chunk_is_taken_only_after_its_message_and_only_if_it_opens() {
    let mut w = world(3, true);
    let all = emits(&w.a.send_content(&B, &text(5, 2000), 5, &mut w.ra).unwrap());
    let (chunks, pointer): (Vec<Env>, Vec<Env>) = all.iter().partition(|e| chunk(e));
    assert_eq!((chunks.len(), pointer.len()), (6, 1));
    // before its message: refused, at any number
    w.b.take_rows();
    let before = state(&mut w.b);
    for t in 0..(2 * u64::from(HELD_ENVELOPES_MAX)) {
        assert_eq!(result(&w.b.deliver_flow(100 + t, &chunks[t as usize % 6], 5, &mut w.rb)), "refused");
    }
    assert_eq!(state(&mut w.b), before);
    assert_eq!(result(&w.b.deliver_flow(5000, &pointer[0], 6, &mut w.rb)), "ok");
    // someone who saw the content's id on its way cannot spoil it: a forged chunk changes nothing
    w.b.take_rows();
    let before = state(&mut w.b);
    for (n, c) in chunks.iter().enumerate() {
        let mut bad = *c;
        bad[399] ^= 1;
        assert_eq!(result(&w.b.deliver_flow(5100 + n as u64, &bad, 6, &mut w.rb)), "undecryptable");
    }
    assert_eq!(state(&mut w.b), before);
    let mut got = 0;
    for (n, c) in chunks.iter().enumerate() {
        let ev = w.b.deliver_flow(5200 + n as u64, c, 6, &mut w.rb);
        assert_eq!(result(&ev), "held");
        got += msgs(&ev);
    }
    assert_eq!(got, 1, "the whole message");
    // and its chunks again are nothing any more
    assert_eq!(result(&w.b.deliver_flow(5300, &chunks[0], 6, &mut w.rb)), "refused");
}

/// What strangers send on their links leaves the room of the paid envelopes alone.
#[test]
fn frames_of_strangers_take_no_room() {
    let mut w = world(4, false);
    let mut n = 0u64;
    let mut flow = |w: &mut W, e: &Env| {
        n += 1;
        result(&w.b.deliver_flow(n, e, 5, &mut w.rb))
    };
    let mut i = 0u32;
    let mut junk = |ty: Envelope| {
        i += 1;
        let mut e = ty.encode().unwrap();
        e[2..6].copy_from_slice(&i.to_be_bytes());
        e
    };
    let mut other = dev(9, 0xC);
    other.known = vec![known(&w.b)];
    let frag = emits(&other.setup(&known(&w.b), None, 0, &mut w.ra).unwrap())[0];
    let ratchet = emits(&other.send_content(&B, &text(1, 5), 1, &mut w.ra).unwrap())[0];
    let ch = *emits(&other.send_content(&B, &text(1, 2000), 1, &mut w.ra).unwrap()).iter().find(|e| chunk(e)).unwrap();
    let before = state(&mut w.b);
    for e in [frag, ratchet, ch] {
        for _ in 0..2 * HELD_ENVELOPES_MAX.max(FRAGMENT_OBJECTS_MAX) {
            let e = junk(Envelope::decode(&e).unwrap());
            assert!(!matches!(flow(&mut w, &e), "ok" | "held"));
        }
    }
    assert_eq!(state(&mut w.b), before);
}

/// M4 §15.15: a link's binding in a `Flow` frame goes to one device, as a control object that is in no
/// message graph: one that is dropped is missed by nobody. In a bundle it is in the graph, as ever.
#[test]
fn a_binding_on_a_link_is_in_no_graph() {
    const A: [u8; 32] = [0xA; 32];
    let mut w = world(5, true);
    let c = |v: u8| ContentObject { ctype: ctype::LINK_BINDING, sent_ms: 5, parents: vec![], payload: [&[1][..], &[v; 16]].concat() };
    // A's session is established once B has said something
    assert!(!w.a.sends_on_link(&B, &[2; 16]));
    assert!(w.a.send_binding_to(&B, &[2; 16], c(1).payload.clone(), 5, &mut w.ra).unwrap().is_empty(), "no session is started for it");
    for e in emits(&w.b.send_content(&A, &text(3, 5), 3, &mut w.rb).unwrap()) {
        w.a.deliver(900, &e, 4, &mut w.ra);
    }
    assert!(w.a.sends_on_link(&B, &[2; 16]) && !w.a.sends_on_link(&B, &[3; 16]) && !w.a.sends_on_link(&A, &[1; 16]));
    let nodes = |d: &Device, acc: &[u8; 32]| d.graphs.get(acc).map_or(0, |g| g.nodes.len());
    let before = (nodes(&w.a, &B), nodes(&w.b, &A));
    let dropped = emits(&w.a.send_binding_to(&B, &[2; 16], c(1).payload.clone(), 5, &mut w.ra).unwrap());
    assert_eq!(dropped.len(), 1);
    let sent = emits(&w.a.send_binding_to(&B, &[2; 16], c(2).payload.clone(), 6, &mut w.ra).unwrap());
    let ev = w.b.deliver_flow(901, &sent[0], 7, &mut w.rb);
    assert_eq!((result(&ev), msgs(&ev)), ("ok", 0));
    let got: Vec<_> = ev.iter().filter_map(|e| if let Event::Control { account, device, ctype, payload, .. } = e { Some((*account, *device, *ctype, payload.0.to_vec())) } else { None }).collect();
    assert_eq!(got, vec![(A, [1; 16], ctype::LINK_BINDING, c(2).payload.clone())]);
    assert_eq!((nodes(&w.a, &B), nodes(&w.b, &A)), before);
    // the next message names nothing that B misses
    for (i, e) in emits(&w.a.send_content(&B, &text(8, 5), 8, &mut w.ra).unwrap()).iter().enumerate() {
        assert_eq!(msgs(&w.b.deliver(910 + i as u64, e, 9, &mut w.rb)), 1);
    }
    assert!(w.b.graphs[&A].gaps().is_empty());
    // in a bundle it is a message as before, also in a `Flow` frame's stead
    let ev = w.a.send_content(&B, &c(3), 10, &mut w.ra).unwrap();
    assert_eq!(msgs(&ev), 1);
    let ev = w.b.deliver(920, &emits(&ev)[0], 11, &mut w.rb);
    assert_eq!(msgs(&ev), 1);
    // nothing but a contact's binding goes this way
    assert!(w.a.send_binding_to(&B, &[2; 16], text(12, 5).payload.clone(), 12, &mut w.ra).is_err());
    assert!(w.a.send_binding_to(&A, &[1; 16], c(4).payload.clone(), 12, &mut w.ra).is_err());
}

/// The two kinds of binding are told apart by what is in them, not by the way they came: who carries
/// one, or got one for another link, can put it into the other form (M4 §15.15). Taken by the way it
/// came, a binding from a link would enter B's graph in a bundle and A would miss it for good, and
/// one from a bundle would not enter it on a link and B would.
#[test]
fn a_binding_that_changes_its_way_leaves_no_gap() {
    const A: [u8; 32] = [0xA; 32];
    let mut w = world(6, true);
    let value = [&[1][..], &[7; 16]].concat();
    for e in emits(&w.b.send_content(&A, &text(3, 5), 3, &mut w.rb).unwrap()) {
        w.a.deliver(900, &e, 4, &mut w.ra);
    }
    // made for a link, and passed on in a bundle
    let c = ContentObject { ctype: ctype::LINK_BINDING, sent_ms: 5, parents: vec![], payload: value.clone() };
    let e = emits(&w.a.send_binding_to(&B, &[2; 16], value, 5, &mut w.ra).unwrap());
    let ev = w.b.deliver(901, &e[0], 6, &mut w.rb);
    assert_eq!((result(&ev), msgs(&ev)), ("ok", 0));
    for e in emits(&w.b.send_content(&A, &text(8, 5), 8, &mut w.rb).unwrap()) {
        w.a.deliver(902, &e, 9, &mut w.ra);
    }
    assert!(w.a.graphs[&B].gaps().is_empty(), "A misses nothing");
    // made for a bundle, and passed on on a link
    let e = emits(&w.a.send_content(&B, &c, 10, &mut w.ra).unwrap());
    let ev = w.b.deliver_flow(903, &e[0], 11, &mut w.rb);
    assert_eq!((result(&ev), msgs(&ev)), ("ok", 1));
    for e in emits(&w.a.send_content(&B, &text(12, 5), 12, &mut w.ra).unwrap()) {
        w.b.deliver(904, &e, 13, &mut w.rb);
    }
    assert!(w.b.graphs[&A].gaps().is_empty(), "B misses nothing");
}

/// Which session a hint names, and whether that one opens the envelope: asked of a frame on a link
/// that nothing has proven, before anything is tried (M4 §15.15). Asking changes nothing.
#[test]
fn a_hint_names_one_session_and_only_that_one_is_asked() {
    let mut w = world(7, true);
    let e = emits(&w.a.send_content(&B, &text(5, 5), 5, &mut w.ra).unwrap())[0];
    let before = state(&mut w.b);
    assert_eq!(w.b.hint_opens(&e), Some(true));
    // the hint of a session of B's, on what that session doesn't open
    let mut junk = e;
    junk[9..].iter_mut().for_each(|b| *b ^= 0x5A);
    assert_eq!(w.b.hint_opens(&junk), Some(false));
    // a hint that names none: also if a session would open the rest
    let mut none = e;
    none[1..9].iter_mut().for_each(|b| *b ^= 0x5A);
    assert_eq!(w.b.hint_opens(&none), None);
    assert_eq!((w.b.hint_opens(&[]), w.b.hint_opens(&e[..399])), (None, None));
    assert_eq!(state(&mut w.b), before);
    // once read, its hint names nothing any more
    assert_eq!(result(&w.b.deliver_flow(900, &e, 6, &mut w.rb)), "ok");
    assert_eq!(w.b.hint_opens(&e), None);
    // a fragment has no hint
    let k = known(&w.b);
    let f = emits(&w.a.setup(&k, None, 7, &mut w.ra).unwrap())[0];
    assert_eq!(w.b.hint_opens(&f), None);
}
