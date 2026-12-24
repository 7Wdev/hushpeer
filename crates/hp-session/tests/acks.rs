//! M2 spec §4.2: the routing ack secrets the two ends produce agree, for ratchet messages and for
//! every fragment of a setup; a third device never produces them; the M1 transcripts are
//! unchanged (checked by `tests/transcripts.rs` against `transcripts.sha256`).

use hp_crypto::{hash, SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_session::testkit::Drbg;
use hp_session::{Device, Event, Known};
use hp_wire::session::{ctype, ContentObject, Envelope};

fn dev(i: u8) -> Device {
    Device::new([i; 32], [i; 16], XWingSecretKey::from_seed(SecretBytes::from_array([i; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([!i; 32])))
}
fn known(d: &Device) -> Known {
    let (spk_id, spk_pub) = d.spk_public();
    Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
}

#[test]
fn both_ends_produce_the_same_acks() {
    let (mut a, mut b) = (dev(1), dev(2));
    a.known = vec![known(&b)];
    b.known = vec![known(&a)];
    let (mut ra, mut rb) = (Drbg::new(1, "A"), Drbg::new(1, "B"));
    // setup: one FragmentAck per fragment at the sender, the same set at the receiver
    let ev = a.setup(&known(&b), None, 0, &mut ra).unwrap();
    let mut sent_frag: Vec<([u8; 8], u8, [u8; 16])> = Vec::new();
    let mut frags = Vec::new();
    for e in &ev {
        match e {
            Event::Emit { envelope, .. } => frags.push(*envelope),
            Event::FragmentAck { object_id, index, ack, slot0: None } => sent_frag.push((*object_id, *index, *ack)),
            _ => {}
        }
    }
    assert_eq!(sent_frag.len(), frags.len());
    let mut got_frag = Vec::new();
    for (i, f) in frags.iter().enumerate() {
        for e in b.deliver(i as u64, f, 1, &mut rb) {
            if let Event::FragmentAck { object_id, index, ack, slot0: Some(_) } = e {
                got_frag.push((object_id, index, ack));
            }
        }
    }
    assert_eq!(got_frag, sent_frag, "fragment acks agree");
    // each fragment's object id and index are the fragment header's
    for (f, (oid, idx, _)) in frags.iter().zip(&sent_frag) {
        let Envelope::Fragment(fr) = Envelope::decode(f).unwrap() else { panic!() };
        assert_eq!((&fr.object_id, fr.index()), (oid, *idx));
    }
    // ratchet messages: the sender's Ack follows its Emit; the recipient's carries the tag
    for t in 0..20u64 {
        let c = ContentObject { ctype: ctype::TEXT, sent_ms: 10 + t, parents: vec![], payload: format!("m{t}").into_bytes() };
        let ev = a.send_content(&[2; 32], &c, 10 + t, &mut ra).unwrap();
        let mut env = None;
        let mut sent = None;
        for e in &ev {
            match e {
                Event::Emit { envelope, .. } => env = Some(*envelope),
                Event::Ack { tag: None, ack, .. } => sent = Some(*ack),
                _ => {}
            }
        }
        let (env, sent) = (env.unwrap(), sent.unwrap());
        let tag = 1000 + t;
        let got: Vec<[u8; 16]> = b.deliver(tag, &env, 10 + t, &mut rb).into_iter().filter_map(|e| if let Event::Ack { tag: Some(x), ack, slot0: Some(_) } = e { (x == tag).then_some(ack) } else { None }).collect();
        assert_eq!(got, vec![sent], "message {t}: one ack at the recipient, equal to the sender's");
        // the commit is what goes in tag slot 4
        assert_ne!(hash(&sent)[..8], [0u8; 8]);
        // a duplicate produces no new ack (it is answered from the router's ack table)
        assert!(!b.deliver(tag, &env, 10 + t, &mut rb).iter().any(|e| matches!(e, Event::Ack { .. })));
    }
    // a third device that receives the envelopes cannot produce acks
    let mut c3 = dev(3);
    c3.known = vec![known(&a), known(&b)];
    let mut rc = Drbg::new(1, "C");
    let c = ContentObject { ctype: ctype::TEXT, sent_ms: 99, parents: vec![], payload: b"x".to_vec() };
    for e in a.send_content(&[2; 32], &c, 99, &mut ra).unwrap() {
        if let Event::Emit { envelope, .. } = e {
            assert!(!c3.deliver(7, &envelope, 99, &mut rc).iter().any(|e| matches!(e, Event::Ack { .. })));
        }
    }
}
