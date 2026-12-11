//! M1b §5.10: a session serialised and restored at every step behaves exactly like one that was
//! never stored (same keys, same envelopes), across several post-quantum epochs.

use hp_crypto::{SecretBytes, XWingPublicKey, XWingSecretKey, XwhPublicKey, XwhSecretKey};
use hp_session::session::Session;
use hp_session::setup::{self, SetupKeysB, SetupTo};
use hp_session::state;
use hp_session::testkit::Drbg;
use hp_session::Trace;
use hp_wire::session::{DeviceMessage, DmBody, Envelope, SetupMode};

struct Bob(XWingSecretKey, XwhSecretKey, XWingPublicKey);
impl SetupKeysB for Bob {
    fn prekey(&self, id: u32) -> Option<(XwhSecretKey, XwhPublicKey)> {
        (id == 1).then(|| (XwhSecretKey::from_seed(SecretBytes::from_array(*self.1.expose_seed())), self.1.public_key()))
    }
    fn dik(&self) -> &XWingSecretKey {
        &self.0
    }
    fn initiator_dik(&self, _: &[u8; 32], _: &[u8; 16]) -> Option<XWingPublicKey> {
        Some(self.2.clone())
    }
    fn own_account(&self) -> [u8; 32] {
        [2; 32]
    }
    fn own_device(&self) -> [u8; 16] {
        [2; 16]
    }
}

struct Log(Vec<(String, Vec<u8>)>);
impl Trace for Log {
    fn key(&mut self, n: &str, v: &[u8]) {
        self.0.push((n.into(), v.to_vec()));
    }
}

type Keys = Vec<(String, Vec<u8>)>;

fn run(restore: bool) -> (Keys, Vec<[u8; 408]>) {
    run_n(restore, 400)
}

fn run_n(restore: bool, count: u64) -> (Keys, Vec<[u8; 408]>) {
    let mut ra = Drbg::new(3, "A");
    let mut rb = Drbg::new(3, "B");
    let a_dik = XWingSecretKey::from_seed(SecretBytes::from_array([1; 32]));
    let bob = Bob(XWingSecretKey::from_seed(SecretBytes::from_array([2; 32])), XwhSecretKey::from_seed(SecretBytes::from_array([3; 32])), a_dik.public_key());
    let to = SetupTo { mode: SetupMode::Contact, peer_account: [2; 32], peer_device: [2; 16], spk_id: 1, spk: &bob.1.public_key(), dik_b: &bob.0.public_key(), psk: None, body: None };
    let mut log = Log(vec![]);
    let (mut a, bytes) = setup::initiate(&[1; 32], &[1; 16], &a_dik, &to, None, 0, &mut ra, &mut log).unwrap();
    let mut b = setup::respond(&bytes, &bob, None, 0, &mut rb, &mut log).unwrap().session;
    let dm = DeviceMessage { conv_peer: None, orig_device: None, body: DmBody::Ack }.encode().unwrap();
    let mut envs = vec![];
    let rt = |s: Session| -> Session { if restore { state::decode(&state::encode(&s)).unwrap() } else { s } };
    for i in 0..count {
        let (from, to, rf, rt_) = if i % 3 == 2 { (&mut b, &mut a, &mut rb, &mut ra) } else { (&mut a, &mut b, &mut ra, &mut rb) };
        let e = from.encrypt(&dm, i, rf, &mut log).unwrap();
        envs.push(e);
        let r = match Envelope::decode(&e).unwrap() {
            Envelope::Ratchet(r) => r,
            _ => unreachable!(),
        };
        let (k, h, hk) = to.open_header(&r).unwrap();
        let (n, _) = to.decrypt(&r, k, &h, &hk, i, rt_, &mut log).unwrap();
        *to = n;
        a = rt(a.snapshot());
        b = rt(b.snapshot());
    }
    (log.0, envs)
}

#[test]
fn restore_at_every_step_changes_nothing() {
    let (k1, e1) = run(false);
    let (k2, e2) = run(true);
    assert!(k1.iter().filter(|(n, _)| n.starts_with("pq_epoch")).count() >= 4, "crosses post-quantum epochs");
    assert_eq!(k1, k2);
    assert_eq!(e1, e2);
}

/// M4c (S7 §9.4, spec §7 A2): the same across two HQC rekey epochs (30 and 60), with a restore
/// inside each of their states (`hqc_seed`, `pk_hqc`, `ct_hqc` in `SessionState` 0x02).
#[test]
fn restore_at_every_step_across_rekey_epochs() {
    let (k1, e1) = run_n(false, 3_000);
    for e in ["pq_epoch_30", "pq_epoch_60"] {
        let both: Vec<&Vec<u8>> = k1.iter().filter(|(n, _)| n == e).map(|(_, k)| k).collect();
        assert_eq!(both.len(), 2, "{e}: both sides derive the rekey epoch's key");
        assert_eq!(both[0], both[1], "{e}: and agree on it");
    }
    let (k2, e2) = run_n(true, 3_000);
    assert_eq!(k1, k2);
    assert_eq!(e1, e2);
}

/// Golden vector of `SessionState` (M1b §5.10, §15): Bob's state after the setup and three
/// messages each way. Regenerate with `HP_SESSION_REGEN_VECTORS=1`.
#[test]
fn session_state_golden_vector() {
    let mut ra = Drbg::new(4, "A");
    let mut rb = Drbg::new(4, "B");
    let a_dik = XWingSecretKey::from_seed(SecretBytes::from_array([1; 32]));
    let bob = Bob(XWingSecretKey::from_seed(SecretBytes::from_array([2; 32])), XwhSecretKey::from_seed(SecretBytes::from_array([3; 32])), a_dik.public_key());
    let to = SetupTo { mode: SetupMode::Contact, peer_account: [2; 32], peer_device: [2; 16], spk_id: 1, spk: &bob.1.public_key(), dik_b: &bob.0.public_key(), psk: None, body: None };
    let (mut a, bytes) = setup::initiate(&[1; 32], &[1; 16], &a_dik, &to, None, 0, &mut ra, &mut hp_session::NoTrace).unwrap();
    let mut b = setup::respond(&bytes, &bob, None, 0, &mut rb, &mut hp_session::NoTrace).unwrap().session;
    let dm = DeviceMessage { conv_peer: None, orig_device: None, body: DmBody::Ack }.encode().unwrap();
    for i in 0..6u64 {
        let (from, to, rf, rt) = if i % 2 == 1 { (&mut b, &mut a, &mut rb, &mut ra) } else { (&mut a, &mut b, &mut ra, &mut rb) };
        let e = from.encrypt(&dm, i, rf, &mut hp_session::NoTrace).unwrap();
        let Envelope::Ratchet(r) = Envelope::decode(&e).unwrap() else { unreachable!() };
        let (k, h, hk) = to.open_header(&r).unwrap();
        *to = to.decrypt(&r, k, &h, &hk, i, rt, &mut hp_session::NoTrace).unwrap().0;
    }
    let bytes = state::encode(&b);
    let text = hp_session::testkit::hex(&bytes);
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/session_state.hex");
    if std::env::var_os("HP_SESSION_REGEN_VECTORS").is_some() {
        std::fs::write(&p, format!("{text}\n")).unwrap();
    }
    let stored = std::fs::read_to_string(&p).expect("missing vector; run with HP_SESSION_REGEN_VECTORS=1");
    assert_eq!(stored.trim(), text);
    assert_eq!(state::encode(&state::decode(&bytes).unwrap()), bytes);
    let mut t = bytes.clone();
    t.push(0);
    assert!(state::decode(&t).is_err(), "trailing byte");
    for ver in [0x01, 0x03] {
        let mut v = bytes.clone();
        v[0] = ver;
        assert!(state::decode(&v).is_err(), "version {ver} (0x01 is retired, M4c D4)");
    }
}

/// Golden vector of the device blob (`Device::save`, M1 persistence): device B after a setup
/// from A and three text messages each way. Also the fuzz seed of `stored_state`.
#[test]
fn device_blob_golden_vector() {
    use hp_session::{Device, Event, Known};
    use hp_wire::session::{ctype, ContentObject};
    let mk = |i: u8| Device::new([i; 32], [i; 16], XWingSecretKey::from_seed(SecretBytes::from_array([i; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([!i; 32])));
    let known = |d: &Device| {
        let (spk_id, spk_pub) = d.spk_public();
        Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
    };
    let (mut a, mut b) = (mk(1), mk(2));
    a.known = vec![known(&b)];
    b.known = vec![known(&a)];
    let (mut ra, mut rb) = (Drbg::new(5, "A"), Drbg::new(5, "B"));
    let emits = |ev: Vec<Event>| -> Vec<[u8; 408]> { ev.into_iter().filter_map(|e| if let Event::Emit { envelope, .. } = e { Some(envelope) } else { None }).collect() };
    let mut tag = 0;
    for e in emits(a.setup(&known(&b), None, 0, &mut ra).unwrap()) {
        tag += 1;
        b.deliver(tag, &e, 1, &mut rb);
    }
    for i in 0..6u64 {
        let (s, r, rs, rr, to) = if i % 2 == 0 { (&mut a, &mut b, &mut ra, &mut rb, [2u8; 32]) } else { (&mut b, &mut a, &mut rb, &mut ra, [1u8; 32]) };
        let parents = s.graphs.get(&to).map(|g| g.parents_for_new()).unwrap_or_default();
        let c = ContentObject { ctype: ctype::TEXT, sent_ms: 10 + i, parents, payload: format!("m{i}").into_bytes() };
        for e in emits(s.send_content(&to, &c, 10 + i, rs).unwrap()) {
            tag += 1;
            r.deliver(tag, &e, 10 + i, rr);
        }
    }
    let blob = b.save();
    let text = hp_session::testkit::hex(&blob);
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/device_blob.hex");
    if std::env::var_os("HP_SESSION_REGEN_VECTORS").is_some() {
        std::fs::write(&p, format!("{text}\n")).unwrap();
    }
    let stored = std::fs::read_to_string(&p).expect("missing vector; run with HP_SESSION_REGEN_VECTORS=1");
    assert_eq!(stored.trim(), text);
    let back = Device::load(&blob, XWingSecretKey::from_seed(SecretBytes::from_array([2; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([!2; 32]))).unwrap();
    assert_eq!(back.save(), blob);
    let mut t = blob.clone();
    t.push(0);
    assert!(Device::load(&t, XWingSecretKey::from_seed(SecretBytes::from_array([2; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([!2; 32]))).is_err(), "trailing byte");
}
