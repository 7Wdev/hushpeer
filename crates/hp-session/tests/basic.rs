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

fn emits(ev: &[Event]) -> Vec<[u8; 408]> {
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
    let mut queue: Vec<[u8; 408]> = emits(&a.setup(&known(&b), None, 0, &mut ra).unwrap());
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
