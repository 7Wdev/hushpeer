//! Two devices: setup, an exchange across several post-quantum epochs, reordering, duplicates.

use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_session::testkit::Drbg;
use hp_session::{Device, Event, Known};
use hp_wire::session::{ctype, ContentObject};

fn dev(i: u8, account: u8) -> Device {
    Device::new(
        [account; 32],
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

fn emits(ev: &[Event]) -> Vec<[u8; 400]> {
    ev.iter().filter_map(|e| if let Event::Emit { envelope, .. } = e { Some(*envelope) } else { None }).collect()
}

fn results(ev: &[Event]) -> Vec<&'static str> {
    ev.iter().filter_map(|e| if let Event::Recv { result, .. } = e { Some(*result) } else { None }).collect()
}

fn text(t: u64, s: &str) -> ContentObject {
    ContentObject { ctype: ctype::TEXT, sent_ms: t, parents: vec![], payload: s.as_bytes().to_vec() }
}

#[test]
fn setup_and_long_exchange_crosses_epochs() {
    let mut a = dev(1, 0xA);
    let mut b = dev(2, 0xB);
    a.known = vec![known(&b)];
    b.known = vec![known(&a)];
    let mut ra = Drbg::new(1, "A1");
    let mut rb = Drbg::new(1, "B1");
    let frags = emits(&a.setup(&known(&b), None, 0, &mut ra).unwrap());
    let want = hp_wire::consts::SETUP_CONTACT_LEN.div_ceil(hp_wire::consts::FRAGMENT_DATA_LEN);
    assert_eq!(want, 19, "M4c D7");
    assert_eq!(frags.len(), want, "contact setup is 19 fragments");
    let mut res = vec![];
    for (i, f) in frags.iter().enumerate() {
        res.extend(results(&b.deliver(i as u64, f, 1, &mut rb)));
    }
    assert_eq!(res.last(), Some(&"ok"), "{res:?}");
    let mut t = 10;
    let mut epochs_a = 0;
    for round in 0..200 {
        // A → B, then B → A, alternating bursts of 1..3
        for k in 0..(round % 3 + 1) {
            t += 1;
            let ev = a.send_content(&[0xB; 32], &text(t, &format!("a{round}.{k}")), t, &mut ra).unwrap();
            let e = emits(&ev);
            assert_eq!(e.len(), 1);
            let r = b.deliver(1000 + t, &e[0], t, &mut rb);
            assert_eq!(results(&r), vec!["ok"], "round {round}");
            epochs_a += r.iter().filter(|e| matches!(e, Event::Key(k, _) if k.starts_with("pq_epoch"))).count();
        }
        t += 1;
        let ev = b.send_content(&[0xA; 32], &text(t, &format!("b{round}")), t, &mut rb).unwrap();
        let e = emits(&ev);
        let r = a.deliver(1000 + t, &e[0], t, &mut ra);
        assert_eq!(results(&r), vec!["ok"], "round {round}");
        epochs_a += r.iter().filter(|e| matches!(e, Event::Key(k, _) if k.starts_with("pq_epoch"))).count();
    }
    assert!(epochs_a >= 4, "post-quantum epochs completed: {epochs_a}");
    let ga = a.graphs.get(&[0xB; 32]).unwrap().order();
    let gb = b.graphs.get(&[0xA; 32]).unwrap().order();
    assert_eq!(ga, gb, "identical graphs");
    println!("messages {}, pq epoch keys seen {epochs_a}", ga.len());
}

#[test]
fn reordered_and_duplicated_delivery() {
    let mut a = dev(3, 0xA);
    let mut b = dev(4, 0xB);
    a.known = vec![known(&b)];
    b.known = vec![known(&a)];
    let mut ra = Drbg::new(2, "A1");
    let mut rb = Drbg::new(2, "B1");
    let mut queue: Vec<[u8; 400]> = emits(&a.setup(&known(&b), None, 0, &mut ra).unwrap());
    let mut sent = 0;
    for i in 0..120u64 {
        queue.extend(emits(&a.send_content(&[0xB; 32], &text(i, &format!("m{i}")), i, &mut ra).unwrap()));
        sent += 1;
    }
    // deliver in reverse, everything twice
    let mut oks = 0;
    let mut dups = 0;
    for (i, e) in queue.iter().enumerate().rev() {
        for _ in 0..2 {
            for r in results(&b.deliver(i as u64, e, 500, &mut rb)) {
                match r {
                    "ok" => oks += 1,
                    "dup" => dups += 1,
                    _ => {}
                }
            }
        }
    }
    let n = b.graphs.get(&[0xA; 32]).map(|g| g.nodes.len()).unwrap_or(0);
    assert_eq!(n, sent, "every message delivered exactly once");
    assert!(dups >= queue.len());
    println!("oks {oks} dups {dups}");
}

/// z1 (Stand-in, 2026-12-16): an own object that `Content::parse` refuses is refused before
/// anything is stored or sent; it would not load at the next start.
#[test]
fn a_refused_object_is_never_stored() {
    use hp_session::SessionError;
    let mut a = dev(5, 0xA);
    let b = dev(6, 0xB);
    a.known = vec![known(&b)];
    let mut ra = Drbg::new(3, "A1");
    a.setup(&known(&b), None, 0, &mut ra).unwrap();
    a.send_content(&[0xB; 32], &text(1, "first"), 1, &mut ra).unwrap();
    let _ = a.take_rows();
    let before = a.graphs.get(&[0xB; 32]).map(|g| g.nodes.len());
    let sid = a.sessions[0].id;
    let empty_edit = ContentObject { ctype: ctype::EDIT, sent_ms: 2, parents: vec![], payload: vec![7; 8] };
    let preview = |url: &str| {
        let payload = [&4u16.to_be_bytes()[..], b"text", &(url.len() as u16).to_be_bytes(), url.as_bytes(), &[1], b"t", &0u16.to_be_bytes()].concat();
        ContentObject { ctype: ctype::TEXT_PREVIEW, sent_ms: 2, parents: vec![], payload }
    };
    assert!(hp_wire::session::Content::parse(&preview("https://example.com")).is_ok(), "only the address is wrong");
    let http_preview = preview("http://example.com");
    for c in [&empty_edit, &text(2, ""), &http_preview] {
        assert_eq!(a.send_content(&[0xB; 32], c, 2, &mut ra).err(), Some(SessionError::Malformed));
        assert_eq!(a.send_in_session(&sid, c, 2, &mut ra).err(), Some(SessionError::Malformed));
    }
    assert_eq!(a.graphs.get(&[0xB; 32]).map(|g| g.nodes.len()), before, "nothing entered the graph");
    assert!(a.take_rows().is_empty(), "no row to commit");
}

/// A message's stored object was replaced (edited, or a marker for a text that is gone): the graph
/// takes it only if `sent_ms` and the parents are the same, so the order and the gaps cannot move.
#[test]
fn a_replaced_content_keeps_the_graph_as_it_is() {
    use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
    use hp_session::graph::Node;
    use hp_wire::session::{ctype, ContentObject};
    let mut d = hp_session::Device::new([1; 32], [2; 16], XWingSecretKey::from_seed(SecretBytes::from_array([4; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([5; 32])));
    let peer = [3; 32];
    let obj = |ct: u8, sent_ms: u64, parents: Vec<[u8; 8]>, payload: &[u8]| ContentObject { ctype: ct, sent_ms, parents, payload: payload.to_vec() }.encode().unwrap();
    for (id, sent, parents, text) in [([1; 8], 10, vec![[9; 8]], "first"), ([2; 8], 20, vec![[1; 8]], "second")] {
        d.restore_message(peer, id, Node { sent_ms: sent, parents: parents.clone(), sender_account: peer, sender_device: [0; 16], content: obj(ctype::TEXT, sent, parents, text.as_bytes()) });
    }
    let before = d.graphs[&peer].clone();
    let marker = obj(ctype::DELETE, 10, vec![[9; 8]], &[1; 8]);
    // another time, other parents, no content object, no such message, no such conversation
    assert!(!d.replace_content(&peer, &[1; 8], obj(ctype::DELETE, 11, vec![[9; 8]], &[1; 8])));
    assert!(!d.replace_content(&peer, &[1; 8], obj(ctype::DELETE, 10, vec![], &[1; 8])));
    assert!(!d.replace_content(&peer, &[1; 8], vec![1]));
    assert!(!d.replace_content(&peer, &[7; 8], marker.clone()));
    assert!(!d.replace_content(&[8; 32], &[1; 8], marker.clone()));
    assert!(d.graphs[&peer] == before && d.graphs.len() == 1);
    assert!(d.replace_content(&peer, &[1; 8], marker.clone()));
    let g = &d.graphs[&peer];
    assert_eq!(g.nodes[&[1; 8]].content, marker);
    assert_eq!((g.order(), g.gaps(), g.parents_for_new()), (before.order(), before.gaps(), before.parents_for_new()));
    assert!(d.take_rows().is_empty(), "nothing to store: the store has it");
}
