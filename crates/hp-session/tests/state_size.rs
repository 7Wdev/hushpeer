//! M3 spec §10.6: the `engine_state` size before (the M1 0x03 blob) and after the persistence split
//! (the bounded rest, format 0x04), with 1 and 50 sessions. Sessions are rows after the split, so
//! the rest does not grow with them. Run with `--nocapture` to see the numbers.

use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_session::testkit::Drbg;
use hp_session::{Device, Known};

fn device(i: u8) -> Device {
    let mut account = [0u8; 32];
    account[0] = i;
    account[1] = 0xa5;
    let mut id = [0u8; 16];
    id[0] = i;
    let dik = XWingSecretKey::from_seed(SecretBytes::from_array([i; 32]));
    let spk = XwhSecretKey::from_seed(SecretBytes::from_array([i ^ 0x55; 32]));
    Device::new(account, id, dik, 1, spk)
}

fn known(d: &Device) -> Known {
    let (spk_id, spk_pub) = d.spk_public();
    Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
}

#[test]
fn engine_state_size_with_1_and_50_sessions() {
    let mut hub = device(0);
    let mut rng = Drbg::new(7, "hub");
    let mut sizes = Vec::new();
    for i in 1..=50u8 {
        let peer = device(i);
        let k = known(&peer);
        hub.known.push(k.clone());
        hub.setup(&k, None, 1_000 + u64::from(i), &mut rng).expect("setup");
        if i == 1 || i == 50 {
            sizes.push((i, hub.save().len(), hub.save_rest().len()));
        }
    }
    for (n, m1, rest) in &sizes {
        eprintln!("{n} sessions, unanswered setups: M1 blob {m1} B, engine_state rest {rest} B");
    }
    // unanswered setups are kept for re-sending, so they count while the sessions are Initiated;
    // once the sessions are established (here: retired from Initiated by hand), the rest is bounded
    for s in hub.sessions.iter_mut() {
        s.status = hp_session::session::Status::Established;
    }
    hub.prune_setups();
    let established = (hub.save().len(), hub.save_rest().len());
    eprintln!("50 sessions, established: M1 blob {} B, engine_state rest {} B", established.0, established.1);
    let empty = device(0).save_rest().len();
    assert_eq!(established.1, empty, "the rest no longer holds anything per session");
    assert!(sizes[1].1 > 40 * sizes[0].1 / 2, "the M1 blob grows with the sessions");
}
