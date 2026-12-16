//! A rotated signed prekey (M1a §5.4) in the session layer: setups made with the previous prekey
//! still open during its grace, the same envelope is never accepted twice, and once the previous prekey is
//! dropped its setups fail (Stand-in, issue #1, upkeep point 3).

use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_session::testkit::Drbg;
use hp_session::{Device, Event, Known};

fn spk(b: u8) -> XwhSecretKey {
    XwhSecretKey::from_seed(SecretBytes::from_array([b; 32]))
}

fn dev(i: u8) -> Device {
    Device::new([i; 32], [i; 16], XWingSecretKey::from_seed(SecretBytes::from_array([i.wrapping_mul(3).wrapping_add(1); 32])), 1, spk(i.wrapping_mul(5).wrapping_add(2)))
}

fn known(d: &Device) -> Known {
    let (spk_id, spk_pub) = d.spk_public();
    Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
}

fn results(ev: &[Event]) -> Vec<&'static str> {
    ev.iter().filter_map(|e| if let Event::Recv { result, .. } = e { Some(*result) } else { None }).collect()
}

fn deliver(to: &mut Device, ev: &[Event], tag: &mut u64, rng: &mut Drbg) -> Vec<&'static str> {
    let mut out = Vec::new();
    for e in ev {
        if let Event::Emit { envelope, .. } = e {
            *tag += 1;
            out.extend(results(&to.deliver(*tag, envelope, 10, rng)));
        }
    }
    out
}

#[test]
fn a_setup_with_the_previous_prekey_opens_until_it_is_dropped() {
    let (mut a, mut b, mut c) = (dev(1), dev(2), dev(3));
    let (mut ra, mut rb, mut rc) = (Drbg::new(7, "A"), Drbg::new(7, "B"), Drbg::new(7, "C"));
    let old = known(&b);
    a.known = vec![known(&b)];
    c.known = vec![known(&b)];
    b.known = vec![known(&a), known(&c)];
    // B rotates; A and C still hold B's previous record
    let prev = spk(2u8.wrapping_mul(5).wrapping_add(2));
    b.set_prekeys((2, spk(0x77)), vec![(1, prev)]);
    assert_eq!(b.spk_public().0, 2);
    assert_ne!(b.spk_public().1.as_bytes(), old.spk_pub.as_bytes());
    let mut tag = 0;
    let s = a.setup(&old, None, 0, &mut ra).unwrap();
    assert_eq!(deliver(&mut b, &s, &mut tag, &mut rb).last(), Some(&"ok"), "the previous prekey still opens a setup");
    assert!(b.active_session(&a.account, &a.device_id).is_some());
    let again = deliver(&mut b, &s, &mut tag, &mut rb);
    assert!(again.iter().all(|r| *r != "ok"), "the same envelope is never accepted twice: {again:?}");
    // the previous prekey's grace ends
    b.set_prekeys((2, spk(0x77)), Vec::new());
    let s = c.setup(&old, None, 0, &mut rc).unwrap();
    let r = deliver(&mut b, &s, &mut tag, &mut rb);
    assert!(r.iter().all(|r| *r != "ok"), "a dropped prekey opens nothing: {r:?}");
    assert!(b.active_session(&c.account, &c.device_id).is_none());
}
