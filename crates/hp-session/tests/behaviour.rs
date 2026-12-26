//! Behaviour tests: simultaneous start converges (C5), the blocklist drops messages after
//! decryption and before storage (brief item 8), no message key is ever used twice (A8).

use std::collections::HashSet;

use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_session::session::Session;
use hp_session::testkit::Drbg;
use hp_session::{Device, Event, Known, Trace};
use hp_wire::session::{ctype, ContentObject, DeviceMessage, DmBody};

fn dev(i: u8, account: u8) -> Device {
    Device::new(
        [account; 32],
        [i; 16],
        XWingSecretKey::from_seed(SecretBytes::from_array([i ^ 0x55; 32])),
        1,
        XwhSecretKey::from_seed(SecretBytes::from_array([i ^ 0xAA; 32])),
    )
}
fn known(d: &Device) -> Known {
    let (spk_id, spk_pub) = d.spk_public();
    Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
}
fn emits(ev: &[Event]) -> Vec<[u8; 400]> {
    ev.iter().filter_map(|e| if let Event::Emit { envelope, .. } = e { Some(*envelope) } else { None }).collect()
}
fn text(t: u64) -> ContentObject {
    ContentObject { ctype: ctype::TEXT, sent_ms: t, parents: vec![], payload: format!("m{t}").into_bytes() }
}

#[test]
fn simultaneous_start_converges_on_the_greater_session_id() {
    let mut a = dev(1, 0xA);
    let mut b = dev(2, 0xB);
    a.known = vec![known(&b)];
    b.known = vec![known(&a)];
    let (mut ra, mut rb) = (Drbg::new(5, "A"), Drbg::new(5, "B"));
    let fa = emits(&a.setup(&known(&b), None, 0, &mut ra).unwrap());
    let fb = emits(&b.setup(&known(&a), None, 0, &mut rb).unwrap());
    for (i, f) in fa.iter().enumerate() {
        b.deliver(i as u64, f, 1, &mut rb);
    }
    for (i, f) in fb.iter().enumerate() {
        a.deliver(100 + i as u64, f, 1, &mut ra);
    }
    assert_eq!(a.sessions.len(), 2);
    // both started in the same second, so the numbers are equal and the id decides (M1b §3.7 rule 1)
    assert_eq!(a.sessions[0].number, a.sessions[1].number);
    let greater = a.sessions.iter().map(|s| s.id).max().unwrap();
    // both keep replying; both settle on the greater id and every message is delivered once
    let mut t = 10;
    for _ in 0..30 {
        t += 1;
        for e in emits(&a.send_content(&[0xB; 32], &text(t), t, &mut ra).unwrap()) {
            b.deliver(t, &e, t, &mut rb);
        }
        t += 1;
        for e in emits(&b.send_content(&[0xA; 32], &text(t), t, &mut rb).unwrap()) {
            a.deliver(t, &e, t, &mut ra);
        }
    }
    assert_eq!(a.active_session(&[0xB; 32], &[2; 16]), Some(greater));
    assert_eq!(b.active_session(&[0xA; 32], &[1; 16]), Some(greater));
    assert_eq!(a.graphs[&[0xB; 32]].order(), b.graphs[&[0xA; 32]].order());
    assert_eq!(a.graphs[&[0xB; 32]].nodes.len(), 60);
}

#[test]
fn blocked_account_is_dropped_after_decryption() {
    let mut a = dev(3, 0xA);
    let mut b = dev(4, 0xB);
    a.known = vec![known(&b)];
    b.known = vec![known(&a)];
    let (mut ra, mut rb) = (Drbg::new(6, "A"), Drbg::new(6, "B"));
    for (i, f) in emits(&a.setup(&known(&b), None, 0, &mut ra).unwrap()).iter().enumerate() {
        b.deliver(i as u64, f, 1, &mut rb);
    }
    let e = emits(&a.send_content(&[0xB; 32], &text(5), 5, &mut ra).unwrap());
    b.deliver(50, &e[0], 5, &mut rb);
    assert_eq!(b.graphs[&[0xA; 32]].nodes.len(), 1);
    // block on B's side: the session goes; a new setup from A still decrypts but nothing is stored
    b.block([0xA; 32]);
    assert!(b.sessions.is_empty());
    let before = b.graphs[&[0xA; 32]].nodes.len();
    let mut a2 = dev(3, 0xA);
    a2.known = vec![known(&b)];
    let mut ra2 = Drbg::new(7, "A again");
    for (i, f) in emits(&a2.setup(&known(&b), None, 10, &mut ra2).unwrap()).iter().enumerate() {
        b.deliver(200 + i as u64, f, 11, &mut rb);
    }
    for (i, e) in emits(&a2.send_content(&[0xB; 32], &text(12), 12, &mut ra2).unwrap()).iter().enumerate() {
        b.deliver(300 + i as u64, e, 12, &mut rb);
    }
    assert_eq!(b.graphs[&[0xA; 32]].nodes.len(), before, "nothing from a blocked account is stored");
    assert!(b.dropped_blocked >= 1, "dropped after decryption: {}", b.dropped_blocked);
}

struct Mks(HashSet<Vec<u8>>, usize);
impl Trace for Mks {
    fn key(&mut self, name: &str, v: &[u8]) {
        if name == "mk" {
            self.1 += 1;
            assert!(self.0.insert(v.to_vec()), "a message key was used twice");
        }
    }
}

#[test]
fn message_keys_are_never_reused() {
    let mut a = dev(5, 0xA);
    let mut b = dev(6, 0xB);
    a.known = vec![known(&b)];
    b.known = vec![known(&a)];
    let (mut ra, mut rb) = (Drbg::new(8, "A"), Drbg::new(8, "B"));
    for (i, f) in emits(&a.setup(&known(&b), None, 0, &mut ra).unwrap()).iter().enumerate() {
        b.deliver(i as u64, f, 1, &mut rb);
    }
    // encrypt directly with the sessions, collecting every mk on the sending side
    let mut sa: Session = a.sessions.remove(0);
    let mut sb: Session = b.sessions.remove(0);
    let mut seen = Mks(HashSet::new(), 0);
    let dm = DeviceMessage { conv_peer: None, orig_device: None, forward: false, body: DmBody::Ack }.encode().unwrap();
    for i in 0..500u64 {
        let e = sa.encrypt(&dm, i, &mut ra, &mut seen).unwrap();
        let r = match hp_wire::session::Envelope::decode(&e).unwrap() {
            hp_wire::session::Envelope::Ratchet(r) => r,
            _ => unreachable!(),
        };
        let (k, h, hk) = sb.open_header(&r).unwrap();
        sb = sb.decrypt(&r, k, &h, &hk, i, &mut rb, &mut hp_session::NoTrace).unwrap().0;
        if i % 4 == 0 {
            let e = sb.encrypt(&dm, i, &mut rb, &mut seen).unwrap();
            let r = match hp_wire::session::Envelope::decode(&e).unwrap() {
                hp_wire::session::Envelope::Ratchet(r) => r,
                _ => unreachable!(),
            };
            let (k, h, hk) = sa.open_header(&r).unwrap();
            sa = sa.decrypt(&r, k, &h, &hk, i, &mut ra, &mut hp_session::NoTrace).unwrap().0;
        }
    }
    assert_eq!(seen.1, 625);
}

/// §5.9 with Q-R8: at most 4000 skipped keys per session; beyond that the oldest go first —
/// oldest `stored_ms`, classical before post-quantum, ascending `n`.
#[test]
fn skipped_keys_are_capped_per_session_oldest_first() {
    use hp_wire::session::Envelope;
    let mut a = dev(7, 0xA);
    let mut b = dev(8, 0xB);
    a.known = vec![known(&b)];
    b.known = vec![known(&a)];
    let (mut ra, mut rb) = (Drbg::new(9, "A"), Drbg::new(9, "B"));
    for (i, f) in emits(&a.setup(&known(&b), None, 0, &mut ra).unwrap()).iter().enumerate() {
        b.deliver(i as u64, f, 1, &mut rb);
    }
    let mut sa: Session = a.sessions.remove(0);
    let mut sb: Session = b.sessions.remove(0);
    let dm = DeviceMessage { conv_peer: None, orig_device: None, forward: false, body: DmBody::Ack }.encode().unwrap();
    let ratchet = |e: &[u8; 400]| match Envelope::decode(e).unwrap() {
        Envelope::Ratchet(r) => r,
        _ => unreachable!(),
    };
    let mut sent = Vec::new();
    for i in 0..2003u64 {
        sent.push(sa.encrypt(&dm, 10 + i, &mut ra, &mut hp_session::NoTrace).unwrap());
    }
    let open = |s: &Session, e: &[u8; 400], rng: &mut Drbg| -> Option<Session> {
        let r = ratchet(e);
        let (k, h, hk) = s.open_header(&r)?;
        s.decrypt(&r, k, &h, &hk, 5000, rng, &mut hp_session::NoTrace).ok().map(|x| x.0)
    };
    let count = |s: &Session| s.ec.skipped.len() + s.spqr.skipped.len();
    // the 2001st message: everything before it is skipped (2000 classical + 2000 post-quantum)
    sb = open(&sb, &sent[2000], &mut rb).expect("message 2001");
    assert_eq!(count(&sb), 4000, "classical {} + post-quantum {}", sb.ec.skipped.len(), sb.spqr.skipped.len());
    // the 2003rd: two more skipped keys (one of each); the two oldest go — both classical,
    // the lowest n, i.e. those of messages 1 and 2
    sb = open(&sb, &sent[2002], &mut rb).expect("message 2003");
    assert_eq!(count(&sb), 4000);
    assert!(open(&sb, &sent[0], &mut rb).is_none(), "message 1's classical key was evicted");
    assert!(open(&sb, &sent[1], &mut rb).is_none(), "message 2's classical key was evicted");
    assert!(open(&sb, &sent[2], &mut rb).is_some(), "message 3 still decrypts");
    assert!(open(&sb, &sent[2001], &mut rb).is_some(), "message 2002 still decrypts");
}

/// M4 §15.34 (the friend's review, 2026-12-10): a message re-sent with `orig_device` names its
/// device by claim only (any device of the account can set it), so it is not `direct`, and the
/// engine ignores a link binding in it. Only content inline from the session's own peer device is.
#[test]
fn a_re_sent_message_is_not_direct_so_its_link_binding_binds_nothing() {
    let mut a = dev(11, 0xA);
    let mut b = dev(12, 0xB);
    a.known = vec![known(&b)];
    b.known = vec![known(&a)];
    let (mut ra, mut rb) = (Drbg::new(21, "A"), Drbg::new(21, "B"));
    for (i, f) in emits(&a.setup(&known(&b), None, 0, &mut ra).unwrap()).iter().enumerate() {
        b.deliver(i as u64, f, 1, &mut rb);
    }
    let mut sa: Session = a.sessions.remove(0);
    let binding = |v: u8| ContentObject { ctype: ctype::LINK_BINDING, sent_ms: 5, parents: vec![], payload: [&[0u8][..], &[v; 16][..]].concat() }.encode().unwrap();
    let mut direct_of = |orig: Option<[u8; 16]>, v: u8, tag: u64| -> Vec<bool> {
        let dm = DeviceMessage { conv_peer: None, orig_device: orig, forward: false, body: DmBody::Inline(zeroize::Zeroizing::new(binding(v))) }.encode().unwrap();
        let e = sa.encrypt(&dm, 10 + tag, &mut ra, &mut hp_session::NoTrace).unwrap();
        b.deliver(100 + tag, &e, 10 + tag, &mut rb).into_iter().filter_map(|x| if let Event::Msg { direct, .. } = x { Some(direct) } else { None }).collect()
    };
    assert_eq!(direct_of(None, 1, 1), vec![true], "from the session's own peer device");
    assert_eq!(direct_of(Some([0x77; 16]), 2, 2), vec![false], "a re-send claiming another device of the account");
}
