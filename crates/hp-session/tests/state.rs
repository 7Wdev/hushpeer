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
    let to = SetupTo { mode: SetupMode::Contact, peer_account: [2; 32], peer_device: [2; 16], spk_id: 1, spk: &bob.1.public_key(), dik_b: &bob.0.public_key(), psk: None, body: None, number: 1, known: 0 };
    let mut log = Log(vec![]);
    let (mut a, bytes) = setup::initiate(&[1; 32], &[1; 16], &a_dik, &to, None, 0, &mut ra, &mut log).unwrap();
    let mut b = setup::respond(&bytes, &bob, None, 0, &mut rb, &mut log).unwrap().session;
    let dm = DeviceMessage { conv_peer: None, orig_device: None, forward: false, body: DmBody::Ack }.encode().unwrap();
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
/// inside each of their states (`hqc_seed`, `pk_hqc`, `ct_hqc` in `SessionState`).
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
    let to = SetupTo { mode: SetupMode::Contact, peer_account: [2; 32], peer_device: [2; 16], spk_id: 1, spk: &bob.1.public_key(), dik_b: &bob.0.public_key(), psk: None, body: None, number: 1, known: 0 };
    let (mut a, bytes) = setup::initiate(&[1; 32], &[1; 16], &a_dik, &to, None, 0, &mut ra, &mut hp_session::NoTrace).unwrap();
    let mut b = setup::respond(&bytes, &bob, None, 0, &mut rb, &mut hp_session::NoTrace).unwrap().session;
    let dm = DeviceMessage { conv_peer: None, orig_device: None, forward: false, body: DmBody::Ack }.encode().unwrap();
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
    for ver in [0x01, 0x02, 0x04] {
        let mut v = bytes.clone();
        v[0] = ver;
        assert!(state::decode(&v).is_err(), "version {ver} (0x01 is retired, M4c D4; 0x02 has other fields)");
    }
}

/// A `0x02` state, as stored before sessions had a number (M1b §3.7): it still opens, with number 0
/// and nothing counted, and is written as `0x03`.
#[test]
fn a_session_state_from_before_the_numbers_still_opens() {
    let old = hp_session::testkit::unhex(include_str!("vectors/session_state_02.hex").trim()).unwrap();
    assert_eq!(old[0], 0x02);
    let s = state::decode(&old).unwrap();
    assert_eq!((s.number, s.known, s.carried, s.step, s.leaving, s.forgotten), (0, 0, 0, 0, None, false));
    assert!(s.received_any && s.peer_account == [1; 32]);
    let new = state::encode(&s);
    assert_eq!((new[0], new.len()), (0x03, old.len() + 8 + 8 + 4 + 1 + 1 + 1));
    assert_eq!(state::encode(&state::decode(&new).unwrap()), new);
    // what a leaving session keeps
    let mut l = s;
    (l.number, l.known, l.leaving, l.forgotten, l.carried, l.step) = (7, 6, Some(2), true, 33, 1);
    let b = state::encode(&l);
    let l = state::decode(&b).unwrap();
    assert_eq!((l.number, l.known, l.leaving, l.forgotten, l.carried, l.step), (7, 6, Some(2), true, 33, 1));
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
    // the same device as version 0x03 (M1) wrote it
    let old = hp_session::testkit::unhex(include_str!("vectors/device_blob_03.hex").trim()).unwrap();
    let back = Device::load(&old, XWingSecretKey::from_seed(SecretBytes::from_array([2; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([!2; 32]))).unwrap();
    assert_eq!(back.save(), blob);
}

/// Version 0x03 of the device's blob had held chunks without their `count` (M1b §6.6). They go when it
/// is read, and what comes after them is read all the same.
#[test]
fn a_blob_of_version_03_loses_its_held_chunks_only() {
    use hp_session::Device;
    use hp_wire::session::ContentChunk;
    let load = |blob: &[u8]| Device::load(blob, XWingSecretKey::from_seed(SecretBytes::from_array([2; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([3; 32])));
    let mut d = Device::new([2; 32], [2; 16], XWingSecretKey::from_seed(SecretBytes::from_array([2; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([3; 32])));
    d.blocked.insert([9; 32]);
    let mut r = Drbg::new(6, "D");
    let envs = [1u8, 2].map(|n| Envelope::Chunk(ContentChunk { content_id: [7; 16], index: 3, count: 5, sealed: Box::new([n; 386]) }).encode().unwrap());
    for (i, e) in envs.iter().enumerate() {
        d.deliver(i as u64, e, 5, &mut r);
    }
    assert_eq!(d.held_chunks(), (2, 0, 0));
    let blob = d.save();
    assert_eq!(load(&blob).unwrap().save(), blob, "both chunks of the index");
    // as 0x03 wrote it: one for an index, `index ‖ sealed`
    let at = blob.windows(408).position(|w| w == envs[0]).unwrap();
    let mut old = [&[3u8][..], &blob[1..at - 4], &[0, 0, 0, 1], &envs[0][18..20], &envs[0][22..]].concat();
    old.extend_from_slice(&blob[at + 2 * 408..]);
    let back = load(&old).unwrap();
    assert_eq!(back.held_chunks(), (0, 0, 0));
    assert!(back.blocked.contains(&[9; 32]));
}

/// A fresh session (Alice's, right after the setup), for the decode checks below.
fn alice() -> Session {
    let mut ra = Drbg::new(5, "A");
    let a_dik = XWingSecretKey::from_seed(SecretBytes::from_array([1; 32]));
    let bob = Bob(XWingSecretKey::from_seed(SecretBytes::from_array([2; 32])), XwhSecretKey::from_seed(SecretBytes::from_array([3; 32])), a_dik.public_key());
    let to = SetupTo { mode: SetupMode::Contact, peer_account: [2; 32], peer_device: [2; 16], spk_id: 1, spk: &bob.1.public_key(), dik_b: &bob.0.public_key(), psk: None, body: None, number: 1, known: 0 };
    setup::initiate(&[1; 32], &[1; 16], &a_dik, &to, None, 0, &mut ra, &mut hp_session::NoTrace).unwrap().0
}

/// The session with its Braid replaced by `b`, encoded and decoded again.
fn with_braid(b: hp_session::braid::Braid) -> Result<Session, hp_session::SessionError> {
    let mut s = alice();
    s.spqr.braid = b;
    state::decode(&state::encode(&s))
}

/// M4c, defence in depth: a stored decoder must have the length its state and epoch imply (the
/// header and `ct1` are longer in a rekey epoch); any other length is refused on decode.
#[test]
fn a_stored_decoder_of_the_wrong_length_is_refused() {
    use hp_crypto::mlkem_incremental::EK_VECTOR_LEN;
    use hp_session::braid::{ct1_len, header_len, Braid};
    use hp_session::rs::Decoder;
    // the header decoder: 64 B in an ordinary epoch, 2 305 B in a rekey epoch
    assert!(with_braid(Braid::NoHeaderReceived { epoch: 2, header_dec: Decoder::new(header_len(2)) }).is_ok());
    assert!(with_braid(Braid::NoHeaderReceived { epoch: 30, header_dec: Decoder::new(header_len(30)) }).is_ok());
    assert!(with_braid(Braid::NoHeaderReceived { epoch: 2, header_dec: Decoder::new(header_len(30)) }).is_err());
    assert!(with_braid(Braid::NoHeaderReceived { epoch: 30, header_dec: Decoder::new(header_len(2)) }).is_err());
    // the ek_vector decoder never changes length
    let hr = |epoch: u64, len: usize| Braid::HeaderReceived {
        epoch,
        ek_seed: [4; 32],
        hek: [5; 32],
        ek_dec: Decoder::new(len),
        pk_hqc: hp_session::braid::is_rekey(epoch).then(|| Box::new([0u8; hp_crypto::params::HQC_PUBLIC_KEY_LEN])),
    };
    assert!(with_braid(hr(2, EK_VECTOR_LEN)).is_ok());
    assert!(with_braid(hr(2, EK_VECTOR_LEN + 1)).is_err());
    assert!(with_braid(hr(2, ct1_len(2))).is_err());
}

/// M4c, defence in depth: a rekey field (here `pk_hqc`, and `hqc_seed`) is present exactly in a
/// rekey epoch. HQC material in an ordinary epoch would otherwise make transition (5) derive that
/// epoch's key with `KDF_OK_HQC`.
#[test]
fn a_rekey_field_outside_a_rekey_epoch_or_missing_in_one_is_refused() {
    use hp_crypto::mlkem_incremental::EK_VECTOR_LEN;
    use hp_session::braid::Braid;
    use hp_session::rs::Decoder;
    let pk = || Some(Box::new([0u8; hp_crypto::params::HQC_PUBLIC_KEY_LEN]));
    let hr = |epoch: u64, pk_hqc| Braid::HeaderReceived { epoch, ek_seed: [4; 32], hek: [5; 32], ek_dec: Decoder::new(EK_VECTOR_LEN), pk_hqc };
    assert!(with_braid(hr(30, pk())).is_ok());
    assert!(with_braid(hr(29, None)).is_ok());
    assert!(with_braid(hr(29, pk())).is_err(), "pk_hqc in an ordinary epoch");
    assert!(with_braid(hr(30, None)).is_err(), "no pk_hqc in a rekey epoch");
    // hqc_seed, on the keygen side
    let mut s = alice();
    let mut rng = Drbg::new(6, "A");
    let dm = DeviceMessage { conv_peer: None, orig_device: None, forward: false, body: DmBody::Ack }.encode().unwrap();
    s.encrypt(&dm, 1, &mut rng, &mut hp_session::NoTrace).unwrap();
    let Braid::KeysSampled { epoch, ek_vector, hek, header_enc, .. } = s.spqr.braid.snapshot() else { panic!("Alice samples her keys on the first send") };
    assert_eq!(epoch, 1);
    let dk = match &s.spqr.braid {
        Braid::KeysSampled { dk, .. } => dk.snapshot(),
        _ => unreachable!(),
    };
    s.spqr.braid = Braid::KeysSampled { epoch, dk, ek_vector, hek, header_enc, hqc_seed: Some(SecretBytes::from_array([7; 32])) };
    assert!(state::decode(&state::encode(&s)).is_err(), "hqc_seed in an ordinary epoch");
}
