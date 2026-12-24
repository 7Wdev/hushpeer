//! Session setup (M1b §3; HLD §6.1; decision 1; step-0 answers A2, A4; Q4; C2). Suite `0x02`
//! (M4c, S7 §9.3): the prekey is an XWH key, so steps 2 and 3 change (`ct_s` is an XWH
//! ciphertext, `TH1` hashes it and the XWH prekey); steps 4–13 do not. `dh1` and Bob's first
//! ratchet key use the prekey's X-Wing half, so the HQC secret enters `K1` and `S` only through
//! `ss_s`.

use hp_crypto::labels::ratchet::{SID_PREFIX, TH1_PREFIX, TH_PREFIX};
use hp_crypto::labels::{SESSION_ACK_FRAGMENT, SESSION_SETUP, SESSION_SETUP_ID};
use hp_crypto::{aead_open, aead_seal, derive_key, hash, kdf, SecretBytes, X25519Secret, XWingCiphertext, XWingPublicKey, XWingSecretKey, XwhCiphertext, XwhPublicKey, XwhSecretKey};
use hp_wire::consts::{ENVELOPE_LEN, REQUEST_BODY_LEN, XWING_PUBLIC_KEY_LEN};
use hp_wire::session::{DeviceMessage, DmBody, Envelope, SetupMessage, SetupMode};
use rand_core::CryptoRng;

use crate::ec::Ec;
use crate::error::{SessionError, Trace};
use crate::kdf::dup;
use crate::session::{Session, Status};
use crate::spqr::Spqr;

fn first16(h: &[u8; 32]) -> [u8; 16] {
    let mut o = [0u8; 16];
    o.copy_from_slice(&h[..16]);
    o
}

/// `session_id = BLAKE3("hushpeer/v1/session/sid" ‖ setup_id)[0..16]` (§3.6).
pub fn session_id(setup_id: &[u8; 16]) -> [u8; 16] {
    first16(&hash(&[SID_PREFIX, &setup_id[..]].concat()))
}

/// `setup_id = BLAKE3(setup message)[0..16]`.
pub fn setup_id(setup: &[u8]) -> [u8; 16] {
    first16(&hash(setup))
}

/// `TH1 = BLAKE3(TH1_PREFIX ‖ u8(mode) ‖ u32(spk_id) ‖ EK_A ‖ ct_s (5 553) ‖ ct_d ‖ SPK_B (3 457) ‖ DIK_B)`.
fn th1(mode: SetupMode, spk_id: u32, ek_a: &[u8; 32], ct_s: &[u8], ct_d: &[u8], spk: &XwhPublicKey, dik_b: &XWingPublicKey) -> [u8; 32] {
    hash(&[TH1_PREFIX, &[mode as u8], &spk_id.to_be_bytes(), ek_a, ct_s, ct_d, spk.as_bytes(), dik_b.as_bytes()].concat())
}

fn th(th1: &[u8; 32], e: &[u8], dik_a: &XWingPublicKey) -> [u8; 32] {
    hash(&[TH_PREFIX, th1, e, dik_a.as_bytes()].concat())
}

/// The 128-byte setup output and the session's AD.
struct Keys {
    sk_ec: SecretBytes<32>,
    sk_scka: SecretBytes<32>,
    hk_a: SecretBytes<32>,
    nhk_b: SecretBytes<32>,
}

fn split(s: &SecretBytes<128>) -> Keys {
    let b = s.expose_secret();
    let k = |i: usize| {
        let mut a = [0u8; 32];
        a.copy_from_slice(&b[32 * i..32 * i + 32]);
        SecretBytes::from_array(a)
    };
    Keys { sk_ec: k(0), sk_scka: k(1), hk_a: k(2), nhk_b: k(3) }
}

fn trace_keys(tr: &mut dyn Trace, t1: &[u8; 32], k1: &SecretBytes<32>, t: &[u8; 32], k: &Keys) {
    tr.key("th1", t1);
    tr.key("k1", k1.expose_secret());
    tr.key("th", t);
    tr.key("sk_ec", k.sk_ec.expose_secret());
    tr.key("sk_scka", k.sk_scka.expose_secret());
    tr.key("hk_a", k.hk_a.expose_secret());
    tr.key("nhk_b", k.nhk_b.expose_secret());
}

/// Alice's side of a setup.
pub struct SetupTo<'a> {
    pub mode: SetupMode,
    pub peer_account: [u8; 32],
    pub peer_device: [u8; 16],
    pub spk_id: u32,
    /// Bob's signed prekey (contact) or invite prekey (invite): an XWH key.
    pub spk: &'a XwhPublicKey,
    pub dik_b: &'a XWingPublicKey,
    /// `invite_psk` (invite mode only).
    pub psk: Option<&'a SecretBytes<32>>,
    /// The request body (invite mode only).
    pub body: Option<&'a [u8; REQUEST_BODY_LEN]>,
    /// The new session's number, and the highest one known with this peer device before (§3.7
    /// rule 1): [`crate::Device::next_number`].
    pub number: u64,
    pub known: u64,
}

/// Runs M1b §3.2. Returns Alice's new session (status `Initiated`) and the setup message bytes.
#[allow(clippy::too_many_arguments)]
pub fn initiate(
    own_account: &[u8; 32],
    own_device: &[u8; 16],
    dik_a: &XWingSecretKey,
    to: &SetupTo<'_>,
    first_content: Option<Vec<u8>>,
    now_ms: u64,
    rng: &mut dyn CryptoRng,
    tr: &mut dyn Trace,
) -> Result<(Session, Vec<u8>), SessionError> {
    initiate_full(own_account, own_device, dik_a, to, first_content, now_ms, rng, tr).map(|(s, b, _)| (s, b))
}

/// Routing ack secret of fragment `i` of a setup message or contact request:
/// `DERIVE(SESSION_ACK_FRAGMENT, S ‖ u8(i), 16)` (M2 step-0 answers).
pub fn fragment_ack(setup_secret: &SecretBytes<128>, index: u8) -> [u8; 16] {
    let mut m = [0u8; 129];
    m[..128].copy_from_slice(setup_secret.expose_secret());
    m[128] = index;
    *derive_key::<16>(&SESSION_ACK_FRAGMENT, &m).expose_secret()
}

/// As [`initiate`], also returning the setup secret `S` (for [`fragment_ack`]).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn initiate_full(
    own_account: &[u8; 32],
    own_device: &[u8; 16],
    dik_a: &XWingSecretKey,
    to: &SetupTo<'_>,
    first_content: Option<Vec<u8>>,
    now_ms: u64,
    rng: &mut dyn CryptoRng,
    tr: &mut dyn Trace,
) -> Result<(Session, Vec<u8>, SecretBytes<128>), SessionError> {
    let psk: &[u8] = match (to.mode, to.psk) {
        (SetupMode::Invite, Some(p)) => p.expose_secret(),
        (SetupMode::Contact, None) => &[],
        _ => return Err(SessionError::Malformed),
    };
    // 1–2: draws 32; 64 + 16 + 16 (XWH: eseed, m, salt); 64
    let ek = X25519Secret::generate(rng);
    let ek_a = ek.public();
    let (ct_s, ss_s) = to.spk.encapsulate(rng)?;
    let (ct_d, ss_d) = to.dik_b.encapsulate(rng);
    // 3–6
    let t1 = th1(to.mode, to.spk_id, &ek_a, ct_s.as_bytes(), ct_d.as_bytes(), to.spk, to.dik_b);
    let ikm1 = [ss_s.expose_secret().as_slice(), ss_d.expose_secret(), psk].concat();
    let k1: SecretBytes<32> = kdf(&SESSION_SETUP_ID, &ikm1, &t1);
    let dik_a_pub = dik_a.public_key();
    let i: Vec<u8> = match to.mode {
        SetupMode::Contact => [own_account.as_slice(), own_device].concat(),
        SetupMode::Invite => {
            let body = to.body.ok_or(SessionError::Malformed)?;
            [own_device.as_slice(), dik_a_pub.as_bytes(), body].concat()
        }
    };
    let e = aead_seal(&k1, &[0u8; 12], &t1, &i);
    // 7–9: the X25519 half of the prekey's X-Wing part
    let spk_x = to.spk.x25519_public();
    let dh1 = ek.dh(&spk_x)?;
    let dh2 = dik_a.x25519_dh(&spk_x)?;
    let t = th(&t1, &e, &dik_a_pub);
    let ikm = [dh1.expose_secret().as_slice(), ss_s.expose_secret(), ss_d.expose_secret(), dh2.expose_secret(), psk].concat();
    let s: SecretBytes<128> = kdf(&SESSION_SETUP, &ikm, &t);
    let keys = split(&s);
    trace_keys(tr, &t1, &k1, &t, &keys);
    // 10–11: draws 32
    let ec = Ec::init_alice(&keys.sk_ec, &spk_x, dup(&keys.hk_a), dup(&keys.nhk_b), rng, tr)?;
    let spqr = Spqr::init(&keys.sk_scka, true, now_ms);
    let mut sess = Session {
        id: [0u8; 16],
        setup_id: [0u8; 16],
        peer_account: to.peer_account,
        peer_device: to.peer_device,
        a2b: true,
        status: Status::Initiated,
        session_ad: t,
        created_ms: now_ms,
        last_recv_ms: 0,
        last_send_ms: now_ms,
        received_any: false,
        setup_sent_ms: now_ms,
        number: to.number,
        known: to.known,
        carried: 0,
        step: 0,
        copy_x: 0,
        leaving: None,
        forgotten: false,
        ec,
        spqr,
    };
    // 12: F
    let dm = DeviceMessage { conv_peer: None, orig_device: None, forward: false, body: DmBody::Setup { number: to.number, known: to.known, content: first_content } }.encode()?;
    let f = sess.encrypt(&dm, now_ms, rng, tr)?;
    // it goes with the setup, not after it
    sess.carried = 0;
    // the last draw: when the setup's first copy goes (§6.7 point 3)
    sess.copy_x = crate::session::draw_x(rng);
    let msg = SetupMessage {
        mode: to.mode,
        prekey_id: to.spk_id,
        ek_a,
        ct_s: Box::new(*ct_s.as_bytes()),
        ct_d: Box::new(*ct_d.as_bytes()),
        e,
        f: Box::new(f),
    };
    let bytes = msg.encode()?;
    sess.setup_id = setup_id(&bytes);
    sess.id = session_id(&sess.setup_id);
    Ok((sess, bytes, s))
}

/// What Bob learns from an opened setup.
pub struct Opened {
    pub session: Session,
    pub mode: SetupMode,
    pub initiator_account: Option<[u8; 32]>,
    pub initiator_device: [u8; 16],
    pub initiator_dik: Box<[u8; XWING_PUBLIC_KEY_LEN]>,
    /// The request body (invite mode).
    pub body: Option<Vec<u8>>,
    /// `F`'s device message.
    pub first_dm: Vec<u8>,
    /// The setup secret `S`, for the fragments' routing acks ([`fragment_ack`]).
    pub setup_secret: SecretBytes<128>,
}

/// Bob's view of his own keys and of known initiators.
pub trait SetupKeysB {
    /// The prekey named by `id` (current or in grace): an XWH key.
    fn prekey(&self, id: u32) -> Option<(XwhSecretKey, XwhPublicKey)>;
    fn dik(&self) -> &XWingSecretKey;
    /// Contact mode: the DIK public key of a known initiator device.
    fn initiator_dik(&self, account: &[u8; 32], device: &[u8; 16]) -> Option<XWingPublicKey>;
    fn own_account(&self) -> [u8; 32];
    fn own_device(&self) -> [u8; 16];
}

/// Runs M1b §3.4.
pub fn respond(setup: &[u8], keys: &dyn SetupKeysB, psk: Option<&SecretBytes<32>>, now_ms: u64, rng: &mut dyn CryptoRng, tr: &mut dyn Trace) -> Result<Opened, SessionError> {
    respond_or_claim(setup, keys, psk, now_ms, rng, tr)?.map_err(|_| SessionError::UnknownInitiator)
}

/// An opened setup, or the `(account, device)` that an unknown initiator's identity block claims.
pub(crate) type OpenedOrClaim = Result<Opened, ([u8; 32], [u8; 16])>;

/// As [`respond`], but a contact-mode setup whose initiator device `keys` does not know gives
/// `Ok(Err((account, device)))`, the device its identity block claims (M5a §2.5: the caller may
/// hold it). Only `K1` is derived to read that block, as for the refusal; it is wiped here, and no
/// session key is derived and nothing is recorded in `tr`.
pub(crate) fn respond_or_claim(
    setup: &[u8],
    keys: &dyn SetupKeysB,
    psk: Option<&SecretBytes<32>>,
    now_ms: u64,
    rng: &mut dyn CryptoRng,
    tr: &mut dyn Trace,
) -> Result<OpenedOrClaim, SessionError> {
    let m = SetupMessage::decode(setup).map_err(|_| SessionError::Malformed)?;
    let psk_b: &[u8] = match (m.mode, psk) {
        (SetupMode::Invite, Some(p)) => p.expose_secret(),
        (SetupMode::Contact, _) => &[],
        (SetupMode::Invite, None) => return Err(SessionError::NoPrekey),
    };
    let (spk_sk, spk_pk) = keys.prekey(m.prekey_id).ok_or(SessionError::NoPrekey)?;
    let dik_b = keys.dik();
    let ss_s = spk_sk.decapsulate(&XwhCiphertext::from_bytes(&m.ct_s));
    let ss_d = dik_b.decapsulate(&XWingCiphertext::from_bytes(&m.ct_d));
    let t1 = th1(m.mode, m.prekey_id, &m.ek_a, &m.ct_s[..], &m.ct_d[..], &spk_pk, &dik_b.public_key());
    let ikm1 = [ss_s.expose_secret().as_slice(), ss_d.expose_secret(), psk_b].concat();
    let k1: SecretBytes<32> = kdf(&SESSION_SETUP_ID, &ikm1, &t1);
    let i = aead_open(&k1, &[0u8; 12], &t1, &m.e).map_err(|_| SessionError::BadIdentityBlock)?;
    let (account, device, dik_a, body) = match m.mode {
        SetupMode::Contact => {
            let mut a = [0u8; 32];
            let mut d = [0u8; 16];
            a.copy_from_slice(i.get(..32).ok_or(SessionError::BadIdentityBlock)?);
            d.copy_from_slice(i.get(32..48).ok_or(SessionError::BadIdentityBlock)?);
            let Some(dik) = keys.initiator_dik(&a, &d) else { return Ok(Err((a, d))) };
            (Some(a), d, dik, None)
        }
        SetupMode::Invite => {
            let mut d = [0u8; 16];
            d.copy_from_slice(i.get(..16).ok_or(SessionError::BadIdentityBlock)?);
            let mut pk = [0u8; XWING_PUBLIC_KEY_LEN];
            pk.copy_from_slice(i.get(16..16 + XWING_PUBLIC_KEY_LEN).ok_or(SessionError::BadIdentityBlock)?);
            let dik = XWingPublicKey::from_bytes(&pk).map_err(|_| SessionError::BadIdentityBlock)?;
            let body = i.get(16 + XWING_PUBLIC_KEY_LEN..).ok_or(SessionError::BadIdentityBlock)?.to_vec();
            (None, d, dik, Some(body))
        }
    };
    // the prekey's X-Wing part: `XW.x25519_sk(xw_seed)` (S7 §9.3)
    let spk_xw = XWingSecretKey::from_seed(SecretBytes::from_array(*spk_sk.xwing().expose_seed()));
    drop(spk_sk);
    let dh1 = spk_xw.x25519_dh(&m.ek_a)?;
    let dh2 = spk_xw.x25519_dh(&dik_a.x25519_public())?;
    let t = th(&t1, &m.e, &dik_a);
    let ikm = [dh1.expose_secret().as_slice(), ss_s.expose_secret(), ss_d.expose_secret(), dh2.expose_secret(), psk_b].concat();
    let s: SecretBytes<128> = kdf(&SESSION_SETUP, &ikm, &t);
    let k = split(&s);
    trace_keys(tr, &t1, &k1, &t, &k);
    let sid = setup_id(setup);
    let ec = Ec::init_bob(&k.sk_ec, spk_xw, dup(&k.hk_a), dup(&k.nhk_b));
    let spqr = Spqr::init(&k.sk_scka, false, now_ms);
    let sess = Session {
        id: session_id(&sid),
        setup_id: sid,
        peer_account: account.unwrap_or([0u8; 32]),
        peer_device: device,
        a2b: false,
        status: Status::Established,
        session_ad: t,
        created_ms: now_ms,
        last_recv_ms: now_ms,
        last_send_ms: 0,
        received_any: false,
        setup_sent_ms: 0,
        number: 0,
        known: 0,
        carried: 0,
        step: 0,
        copy_x: 0,
        leaving: None,
        forgotten: false,
        ec,
        spqr,
    };
    // 7: key confirmation with F
    let Envelope::Ratchet(f) = Envelope::decode(&m.f[..]).map_err(|_| SessionError::KeyConfirmationFailed)? else {
        return Err(SessionError::KeyConfirmationFailed);
    };
    let (kind, h, hk) = sess.open_header(&f).ok_or(SessionError::KeyConfirmationFailed)?;
    let (mut sess, dm) = sess.decrypt(&f, kind, &h, &hk, now_ms, rng, tr).map_err(|_| SessionError::KeyConfirmationFailed)?;
    let Ok(DeviceMessage { body: DmBody::Setup { number, known, .. }, .. }) = DeviceMessage::decode(&dm) else { return Err(SessionError::Malformed) };
    (sess.number, sess.known) = (number, known);
    debug_assert_eq!(m.f.len(), ENVELOPE_LEN);
    Ok(Ok(Opened { session: sess, mode: m.mode, initiator_account: account, initiator_device: device, initiator_dik: Box::new(*dik_a.as_bytes()), body, first_dm: dm, setup_secret: s }))
}
