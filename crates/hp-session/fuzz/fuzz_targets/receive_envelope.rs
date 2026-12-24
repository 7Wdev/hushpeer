#![no_main]
//! Feeds arbitrary 400 B envelopes to a device that holds two established sessions (two devices
//! of the peer account, M1b §15). Any input must be handled without a panic,
//! and the session must still decrypt the next real message afterwards. As the envelope of a
//! `Flow` frame (M3 §6.7), one that is not taken must leave the device as it was.

use std::sync::OnceLock;

use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_session::testkit::Drbg;
use hp_session::{Device, Event, Known};

fn dev(i: u8) -> Device {
    dev_of(i, i)
}
fn dev_of(account: u8, i: u8) -> Device {
    Device::new([account; 32], [i; 16], XWingSecretKey::from_seed(SecretBytes::from_array([i; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([!i; 32])))
}
fn known(d: &Device) -> Known {
    let (spk_id, spk_pub) = d.spk_public();
    Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
}

struct Fixture {
    b_state: Vec<u8>,
    a_state: Vec<u8>,
    next: [u8; 400],
}

fn fixture() -> &'static Fixture {
    static F: OnceLock<Fixture> = OnceLock::new();
    F.get_or_init(|| {
        let mut a = dev(1);
        let mut a2 = dev_of(1, 3);
        let mut b = dev(2);
        a.known = vec![known(&b)];
        a2.known = vec![known(&b)];
        b.known = vec![known(&a), known(&a2)];
        let mut ra = Drbg::new(1, "A");
        let mut ra2 = Drbg::new(1, "A2");
        let mut rb = Drbg::new(1, "B");
        let mut tag = 0u64;
        for (d, r) in [(&mut a, &mut ra), (&mut a2, &mut ra2)] {
            for e in d.setup(&known(&b), None, 0, r).unwrap() {
                if let Event::Emit { envelope, .. } = e {
                    tag += 1;
                    b.deliver(tag, &envelope, 1, &mut rb);
                }
            }
        }
        assert_eq!(b.sessions.len(), 2);
        let c = hp_wire::session::ContentObject { ctype: hp_wire::session::ctype::TEXT, sent_ms: 2, parents: vec![], payload: b"x".to_vec() };
        let next = a.send_content(&[2; 32], &c, 2, &mut ra).unwrap().into_iter().find_map(|e| if let Event::Emit { envelope, .. } = e { Some(envelope) } else { None }).unwrap();
        Fixture { b_state: b.save(), a_state: a.save(), next }
    })
}

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let f = fixture();
    let _ = &f.a_state;
    let load = || {
        let mut b = Device::load(&f.b_state, XWingSecretKey::from_seed(SecretBytes::from_array([2; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([!2; 32]))).unwrap();
        b.known = vec![known(&dev(1)), known(&dev_of(1, 3))];
        b
    };
    let (mut b, mut c) = (load(), load());
    let untouched = c.save();
    let mut rng = Drbg::new(2, "fuzz");
    for (i, chunk) in data.chunks(400).enumerate() {
        let mut e = [0u8; 400];
        e[..chunk.len()].copy_from_slice(chunk);
        let _ = b.deliver(10 + i as u64, &e, 10 + i as u64, &mut rng);
        b.tick(10 + i as u64);
        let ev = c.deliver_flow(10 + i as u64, &e, 10 + i as u64, &mut rng);
        assert!(ev.iter().any(|x| matches!(x, Event::Recv { result, .. } if matches!(*result, "ok" | "held"))) || c.save() == untouched, "a frame that was not taken left something");
    }
    // the real next message still decrypts (fuzzed input changed nothing it should not)
    let before = b.decrypted;
    let _ = b.deliver(1_000_000, &f.next, 20, &mut rng);
    assert_eq!(b.decrypted, before + 1, "the session no longer decrypts");
});
