//! The device-link handshake and its sealed channel (M5a §2.1–§2.4, §2.7 resume, §7.2), pure.
//!
//! E is the device that has the account and shows the code; N is the new device.
//!
//! 1. E: [`CodeHolder::new`] draws `(sk_E, pk_E)` and makes the [`LinkCode`] with
//!    `commit = BLAKE3(DEVLINK_COMMIT ‖ pk_E)`.
//! 2. N: [`Joiner::start`] sends `Hello { pk_N, nonce_N, proof }`, `proof = keyed_hash(derive_key(
//!    DEVLINK_HELLO, commit), pk_N ‖ nonce_N)`.
//! 3. E: [`CodeHolder::on_hello`] checks the proof in constant time. A wrong proof is dropped and
//!    counted, never answered and never burns the code. The first valid one binds the code; a
//!    second valid one is `CodeSeenTwice`. E answers `Offer { pk_E, ct_1, nonce_E }`.
//! 4. N: [`Joiner::on_offer`] checks `pk_E` against `commit` (`BadCommit`), decapsulates `ss_1`,
//!    encapsulates `ss_2` to `pk_E` and sends `Accept { ct_2, mac_N }`.
//! 5. E: [`EHandshake::on_accept`] checks `mac_N` (`BadMac`) and sends `Confirm { mac_E }`.
//! 6. N: [`Joiner::on_confirm`] checks `mac_E`. Both now hold a [`Session`].
//!
//! `prk = derive_key(DEVLINK_KEY, commit ‖ th_3' ‖ ss_1 ‖ ss_2)`; the transcript hashes cover
//! each message as `msg_type ‖ body`, exactly as it crossed the link. From `prk`: the two
//! sealing keys, `resume_secret` and the six digits. `ss_1`, `ss_2`, `sk_N`, `sk_E` and `prk` are
//! wiped as soon as these exist.
//!
//! **No account detail before the digits.** E's [`Session`] seals nothing but `Abort` until its
//! user has typed the digits shown on N ([`Session::check_digits`]); three wrong entries end the
//! session. Each side also refuses every sealed message the other side may not send.
//!
//! **Counters.** Each direction has its own key and nonce prefix, starts at 0, and accepts only
//! exactly the next counter, so a replay or a gap ends the session, and a key and nonce pair is
//! never used twice. A resume ([`ResumeStart`], [`ResumeKeeper`]) runs with fresh keys and
//! counters from 0.
//!
//! Any failure leaves the object dead: every later call fails with [`IdentityError::LinkAborted`].
//! The driver (step 6) owns timeouts, the per-link `Hello` rate and the link itself.

use hp_crypto::{derive_key, hash, keyed_hash, labels, CounterAead, SecretBytes, XWingCiphertext, XWingKeyPair, XWingPublicKey};
use hp_wire::consts::{DEVLINK_NONCE_LEN, DEVLINK_RESUME_ID_LEN, DEVLINK_SEALED_MSGS_MAX, LINK_BAD_HELLO_MAX, LINK_CODE_LIFETIME, LINK_DIGIT_TRIES, LINK_SAS_DIGITS};
use hp_wire::devlink::{inner_type, msg_type, sealed_ad, AbortReason, DevlinkMsg, Dir, LinkCode, LinkHint, SealedInner};
use rand_core::CryptoRng;
use subtle::{Choice, ConstantTimeEq};
use zeroize::{Zeroize, Zeroizing};

use crate::error::{IdentityError, Result};

/// A message to send: its part-header type and its body. Bodies before the sealed phase hold
/// public keys, ciphertexts and MACs; sealed bodies are ciphertext.
pub type Outgoing = (u8, Vec<u8>);

fn out(m: &DevlinkMsg) -> Result<Outgoing> {
    Ok((m.msg_type(), m.encode()?))
}

fn abort(r: AbortReason) -> IdentityError {
    IdentityError::LinkAborted(r)
}

/// A message that does not parse: `BadRecord` (§2.6, Q-M5a-9).
fn bad_record<E>(_: E) -> IdentityError {
    abort(AbortReason::BadRecord)
}

/// The plain `Abort` sent before keys exist (§2.6).
pub fn plain_abort(reason: AbortReason) -> Result<Outgoing> {
    out(&DevlinkMsg::Abort { reason })
}

/// `msg_type ‖ body`, the transcript's unit.
fn unit(ty: u8, body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(1 + body.len());
    v.push(ty);
    v.extend_from_slice(body);
    v
}

/// `BLAKE3(DEVLINK_COMMIT ‖ pk_E)`: a plain hash with the label as a prefix (§2.1).
pub fn commit(pk_e: &[u8]) -> [u8; 32] {
    let mut m = Vec::with_capacity(labels::DEVLINK_COMMIT.as_bytes().len() + pk_e.len());
    m.extend_from_slice(labels::DEVLINK_COMMIT.as_bytes());
    m.extend_from_slice(pk_e);
    hash(&m)
}

fn proof(commit: &[u8; 32], pk_n: &[u8], nonce_n: &[u8; DEVLINK_NONCE_LEN]) -> [u8; 32] {
    let k = derive_key::<32>(&labels::DEVLINK_HELLO, commit);
    let mut m = Vec::with_capacity(pk_n.len() + DEVLINK_NONCE_LEN);
    m.extend_from_slice(pk_n);
    m.extend_from_slice(nonce_n);
    keyed_hash(&k, &m)
}

/// The keys both sides derive once `ss_1` and `ss_2` exist.
struct Keys {
    mac_n: [u8; 32],
    prk: SecretBytes<32>,
}

fn keys(commit: &[u8; 32], th3: &[u8; 32], ss_1: &SecretBytes<32>, ss_2: &SecretBytes<32>) -> Keys {
    let mut m = Zeroizing::new([0u8; 128]);
    m[..32].copy_from_slice(commit);
    m[32..64].copy_from_slice(th3);
    m[64..96].copy_from_slice(ss_1.expose_secret());
    m[96..].copy_from_slice(ss_2.expose_secret());
    let prk = derive_key::<32>(&labels::DEVLINK_KEY, m.as_slice());
    let mac_n = keyed_hash(&derive_key::<32>(&labels::DEVLINK_MAC_N, prk.expose_secret()), th3);
    Keys { mac_n, prk }
}

fn mac_e(prk: &SecretBytes<32>, th4: &[u8; 32]) -> [u8; 32] {
    keyed_hash(&derive_key::<32>(&labels::DEVLINK_MAC_E, prk.expose_secret()), th4)
}

/// The six digits: `derive_key(DEVLINK_SAS, prk)` read as a big-endian u64, modulo 10⁶.
fn sas(prk: &SecretBytes<32>) -> u32 {
    let d = derive_key::<8>(&labels::DEVLINK_SAS, prk.expose_secret());
    (u64::from_be_bytes(*d.expose_secret()) % 10u64.pow(LINK_SAS_DIGITS)) as u32
}

// --------------------------------------------------------------------------------- E: the code

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CodeState {
    Live,
    Bound,
    Burned,
}

/// What a `Hello` did to E's live code.
pub enum HelloOutcome {
    /// Expired, burned, or a wrong proof: no answer. `attacked` is true once
    /// `LINK_BAD_HELLO_MAX` wrong proofs arrived in this code's life (E shows `CodeAttacked`; the
    /// code stays live).
    Ignored { attacked: bool },
    /// The first valid `Hello`: answer with the `Offer`, then go on with the handshake.
    Bound(Box<EHandshake>, Outgoing),
    /// A second valid `Hello`: both sessions abort with `CodeSeenTwice`; the code is burned.
    SeenTwice,
}

/// E's live code: `sk_E` in memory only, wiped when the code ends (on drop). One code is good
/// for one link session.
pub struct CodeHolder {
    kp: Option<XWingKeyPair>,
    pk_e: Box<[u8; hp_wire::consts::XWING_PUBLIC_KEY_LEN]>,
    commit: [u8; 32],
    expires_s: u64,
    bad: u32,
    state: CodeState,
}

impl core::fmt::Debug for CodeHolder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "CodeHolder({:?}, <redacted>)", self.state)
    }
}

impl Drop for CodeHolder {
    fn drop(&mut self) {
        self.commit.zeroize();
    }
}

impl CodeHolder {
    /// Draws `(sk_E, pk_E)` and makes the code: `commit`, expiry `now + LINK_CODE_LIFETIME`
    /// (whole Unix minutes), and E's local hints (checked by `LinkCode::encode`).
    pub fn new<R: CryptoRng + ?Sized>(rng: &mut R, hints: Vec<LinkHint>, now_s: u64) -> Result<(Self, LinkCode)> {
        let kp = XWingKeyPair::generate(rng);
        let pk_e = Box::new(*kp.public.as_bytes());
        let c = commit(&pk_e[..]);
        let expires_s = now_s + LINK_CODE_LIFETIME.as_secs();
        let code = LinkCode { commit: c, expires_min: u32::try_from(expires_s / 60).map_err(|_| IdentityError::InvalidInput("time"))?, hints };
        code.encode()?;
        Ok((Self { kp: Some(kp), pk_e, commit: c, expires_s: (expires_s / 60) * 60, bad: 0, state: CodeState::Live }, code))
    }

    /// Wrong proofs counted so far.
    pub fn bad_hellos(&self) -> u32 {
        self.bad
    }

    /// Ends the code (cancelled, or its session finished or failed); `sk_E` is wiped if still
    /// held.
    pub fn burn(&mut self) {
        self.kp = None;
        self.state = CodeState::Burned;
    }

    /// One `Hello` body from a link. The caller holds `LINK_HELLO_RATE` per link before calling.
    pub fn on_hello<R: CryptoRng + ?Sized>(&mut self, body: &[u8], now_s: u64, rng: &mut R) -> Result<HelloOutcome> {
        let ignored = |bad: u32| HelloOutcome::Ignored { attacked: bad >= LINK_BAD_HELLO_MAX };
        if self.state == CodeState::Burned || now_s >= self.expires_s {
            return Ok(ignored(self.bad));
        }
        let Ok(DevlinkMsg::Hello { pk_n, nonce_n, proof: p }) = DevlinkMsg::decode(msg_type::HELLO, body) else {
            self.bad = self.bad.saturating_add(1);
            return Ok(ignored(self.bad));
        };
        let want = proof(&self.commit, &pk_n[..], &nonce_n);
        if !bool::from(want.ct_eq(&p)) {
            self.bad = self.bad.saturating_add(1);
            return Ok(ignored(self.bad));
        }
        if self.state == CodeState::Bound {
            self.burn();
            return Ok(HelloOutcome::SeenTwice);
        }
        self.state = CodeState::Bound;
        let Some(kp) = self.kp.take() else { return Err(abort(AbortReason::Internal)) };
        // A valid proof needs the code, so a bad key here is from whoever holds it: the code is
        // used up.
        let Ok(pk_n_key) = XWingPublicKey::from_bytes(&pk_n) else {
            return Err(abort(AbortReason::Internal));
        };
        let (ct_1, ss_1) = pk_n_key.encapsulate(rng);
        let mut nonce_e = [0u8; DEVLINK_NONCE_LEN];
        rng.fill_bytes(&mut nonce_e);
        let offer = DevlinkMsg::Offer { pk_e: self.pk_e.clone(), ct_1: Box::new(*ct_1.as_bytes()), nonce_e };
        let o = out(&offer)?;
        let mut transcript = unit(msg_type::HELLO, body);
        transcript.extend_from_slice(&unit(o.0, &o.1));
        let hs = EHandshake { kp, commit: self.commit, ss_1, transcript, dead: false };
        Ok(HelloOutcome::Bound(Box::new(hs), o))
    }
}

/// E between its `Offer` and N's `Accept`.
pub struct EHandshake {
    kp: XWingKeyPair,
    commit: [u8; 32],
    ss_1: SecretBytes<32>,
    transcript: Vec<u8>,
    dead: bool,
}

impl core::fmt::Debug for EHandshake {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("EHandshake(<redacted>)")
    }
}

impl Drop for EHandshake {
    fn drop(&mut self) {
        self.commit.zeroize();
    }
}

/// The `Accept` up to `ct_2`: `ver ‖ ct_2`.
const ACCEPT_HEAD: usize = 1 + hp_wire::consts::XWING_CIPHERTEXT_LEN;

impl EHandshake {
    /// N's `Accept`: decapsulates `ss_2`, derives `prk`, checks `mac_N` (`BadMac`), and returns
    /// E's session and the `Confirm`.
    pub fn on_accept(mut self, ty: u8, body: &[u8]) -> Result<(Session, Outgoing)> {
        if self.dead || ty != msg_type::ACCEPT {
            self.dead = true;
            return Err(abort(AbortReason::BadRecord));
        }
        self.dead = true;
        let DevlinkMsg::Accept { ct_2, mac_n } = DevlinkMsg::decode(ty, body).map_err(bad_record)? else { return Err(abort(AbortReason::BadRecord)) };
        let ss_2 = self.kp.secret.decapsulate(&XWingCiphertext::from_bytes(&ct_2));
        let mut t3 = self.transcript.clone();
        t3.extend_from_slice(&unit(ty, body.get(..ACCEPT_HEAD).ok_or(abort(AbortReason::BadRecord))?));
        let th3 = hash(&t3);
        let k = keys(&self.commit, &th3, &self.ss_1, &ss_2);
        if !bool::from(k.mac_n.ct_eq(&mac_n)) {
            return Err(abort(AbortReason::BadMac));
        }
        self.transcript.extend_from_slice(&unit(ty, body));
        let th4 = hash(&self.transcript);
        let confirm = out(&DevlinkMsg::Confirm { mac_e: mac_e(&k.prk, &th4) })?;
        self.transcript.extend_from_slice(&unit(confirm.0, &confirm.1));
        let th_hs = hash(&self.transcript);
        Ok((Session::new(Role::E, &k.prk, th_hs), confirm))
    }
}

// -------------------------------------------------------------------------------- N: the join

#[derive(PartialEq, Eq)]
enum JState {
    SentHello,
    SentAccept,
    Done,
}

/// N's side, from its `Hello` to E's `Confirm`.
pub struct Joiner {
    kp: XWingKeyPair,
    commit: [u8; 32],
    transcript: Vec<u8>,
    prk: Option<SecretBytes<32>>,
    state: JState,
}

impl core::fmt::Debug for Joiner {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Joiner(<redacted>)")
    }
}

impl Drop for Joiner {
    fn drop(&mut self) {
        self.commit.zeroize();
    }
}

impl Joiner {
    /// Draws `(sk_N, pk_N)` and `nonce_N` and makes the `Hello` for `code`.
    pub fn start<R: CryptoRng + ?Sized>(code: &LinkCode, rng: &mut R) -> Result<(Self, Outgoing)> {
        let kp = XWingKeyPair::generate(rng);
        let mut nonce_n = [0u8; DEVLINK_NONCE_LEN];
        rng.fill_bytes(&mut nonce_n);
        let p = proof(&code.commit, kp.public.as_bytes(), &nonce_n);
        let hello = out(&DevlinkMsg::Hello { pk_n: Box::new(*kp.public.as_bytes()), nonce_n, proof: p })?;
        let transcript = unit(hello.0, &hello.1);
        Ok((Self { kp, commit: code.commit, transcript, prk: None, state: JState::SentHello }, hello))
    }

    /// E's `Offer`: checks `pk_E` against `commit` (`BadCommit`), then answers the `Accept`.
    pub fn on_offer<R: CryptoRng + ?Sized>(&mut self, ty: u8, body: &[u8], rng: &mut R) -> Result<Outgoing> {
        if self.state != JState::SentHello || ty != msg_type::OFFER {
            self.state = JState::Done;
            return Err(abort(AbortReason::BadRecord));
        }
        self.state = JState::Done;
        let DevlinkMsg::Offer { pk_e, ct_1, .. } = DevlinkMsg::decode(ty, body).map_err(bad_record)? else { return Err(abort(AbortReason::BadRecord)) };
        if !bool::from(commit(&pk_e[..]).ct_eq(&self.commit)) {
            return Err(abort(AbortReason::BadCommit));
        }
        let pk_e = XWingPublicKey::from_bytes(&pk_e).map_err(bad_record)?;
        let ss_1 = self.kp.secret.decapsulate(&XWingCiphertext::from_bytes(&ct_1));
        let (ct_2, ss_2) = pk_e.encapsulate(rng);
        self.transcript.extend_from_slice(&unit(ty, body));
        let mut head = Vec::with_capacity(ACCEPT_HEAD);
        head.push(hp_wire::consts::DEVLINK_VERSION);
        head.extend_from_slice(ct_2.as_bytes());
        let mut t3 = self.transcript.clone();
        t3.extend_from_slice(&unit(msg_type::ACCEPT, &head));
        let k = keys(&self.commit, &hash(&t3), &ss_1, &ss_2);
        let accept = out(&DevlinkMsg::Accept { ct_2: Box::new(*ct_2.as_bytes()), mac_n: k.mac_n })?;
        self.transcript.extend_from_slice(&unit(accept.0, &accept.1));
        self.prk = Some(k.prk);
        self.state = JState::SentAccept;
        Ok(accept)
    }

    /// E's `Confirm`: checks `mac_E` (`BadMac`) and returns N's session. N shows
    /// [`Session::digits`] at once.
    pub fn on_confirm(mut self, ty: u8, body: &[u8]) -> Result<Session> {
        let prk = self.prk.take();
        let (true, Some(prk)) = (self.state == JState::SentAccept && ty == msg_type::CONFIRM, prk) else {
            return Err(abort(AbortReason::BadRecord));
        };
        let DevlinkMsg::Confirm { mac_e: m } = DevlinkMsg::decode(ty, body).map_err(bad_record)? else { return Err(abort(AbortReason::BadRecord)) };
        if !bool::from(mac_e(&prk, &hash(&self.transcript)).ct_eq(&m)) {
            return Err(abort(AbortReason::BadMac));
        }
        self.transcript.extend_from_slice(&unit(ty, body));
        Ok(Session::new(Role::N, &prk, hash(&self.transcript)))
    }
}

// ------------------------------------------------------------------------------- the session

/// Which device this session runs on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    /// The existing device.
    E,
    /// The new device.
    N,
}

/// What a digit entry on E did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Digits {
    /// Right: E may now send `AccountHello`.
    Confirmed,
    /// Wrong; `left` tries remain.
    Wrong { left: u32 },
    /// The last try was wrong: the session ends with `WrongDigits` (send the returned abort).
    Aborted,
}

/// The sealed phase of one device-link session (§7.2). Secret.
pub struct Session {
    role: Role,
    send: CounterAead,
    recv: CounterAead,
    recv_next: u64,
    /// The transcript hash this session's sealed messages bind to: `th_hs`, or `th_r` after a resume.
    th: [u8; 32],
    /// The first handshake's transcript hash. Every resume hashes this one (§2.7), however many
    /// times the link dropped before.
    th_hs: [u8; 32],
    resume_secret: SecretBytes<32>,
    /// The six digits of the first handshake; a resumed session has none to show or check.
    digits: Option<u32>,
    tries: u32,
    confirmed: bool,
    dead: bool,
}

impl core::fmt::Debug for Session {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Session({:?}, <redacted>)", self.role)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(d) = self.digits.as_mut() {
            d.zeroize();
        }
        self.digits = None;
    }
}

fn dirs(role: Role) -> (Dir, Dir) {
    match role {
        Role::E => (Dir::EToN, Dir::NToE),
        Role::N => (Dir::NToE, Dir::EToN),
    }
}

fn seal_keys(prk: &SecretBytes<32>, role: Role) -> (CounterAead, CounterAead) {
    let en = derive_key::<32>(&labels::DEVLINK_SEAL_EN, prk.expose_secret());
    let ne = derive_key::<32>(&labels::DEVLINK_SEAL_NE, prk.expose_secret());
    let en = CounterAead::with_prefix(en, [Dir::EToN as u8, 0, 0, 0]);
    let ne = CounterAead::with_prefix(ne, [Dir::NToE as u8, 0, 0, 0]);
    match role {
        Role::E => (en, ne),
        Role::N => (ne, en),
    }
}

/// May `from` send this inner type? (§7.2's "Way" column.)
fn way_ok(from: Role, ty: u8) -> bool {
    use inner_type::*;
    match ty {
        ABORT => true,
        ACCOUNT_HELLO | STATE_RECORDS | HISTORY_RECORDS | HISTORY_END => from == Role::E,
        JOIN_ANSWER | DEVICE_OFFER | STORED | HISTORY_ACK | RESUME | HISTORY_SEEK => from == Role::N,
        _ => false,
    }
}

impl Session {
    fn new(role: Role, prk: &SecretBytes<32>, th: [u8; 32]) -> Self {
        let (send, recv) = seal_keys(prk, role);
        Self {
            role,
            send,
            recv,
            recv_next: 0,
            th,
            th_hs: th,
            resume_secret: derive_key(&labels::DEVLINK_RESUME, prk.expose_secret()),
            digits: Some(sas(prk)),
            tries: 0,
            // N has nothing to confirm; E needs its user's digits first.
            confirmed: role == Role::N,
            dead: false,
        }
    }

    pub fn role(&self) -> Role {
        self.role
    }

    /// N: the six digits to show (§2.4 step 1). `None` on E, which never shows them, and on a
    /// resumed session, which has none.
    pub fn digits(&self) -> Option<u32> {
        self.digits.filter(|_| self.role == Role::N)
    }

    /// E: whether its user has typed the right digits.
    pub fn confirmed(&self) -> bool {
        self.confirmed
    }

    /// E: the digits its user typed, compared in constant time. `LINK_DIGIT_TRIES` wrong entries
    /// end the session: after the last one every entry is refused, the right digits too, and only
    /// `Abort` may still be sealed.
    pub fn check_digits(&mut self, typed: u32) -> Result<Digits> {
        if self.dead || self.role != Role::E || self.confirmed || self.tries >= LINK_DIGIT_TRIES {
            return Err(abort(AbortReason::Internal));
        }
        let Some(digits) = self.digits else { return Err(abort(AbortReason::Internal)) };
        if bool::from(typed.to_be_bytes().ct_eq(&digits.to_be_bytes())) {
            self.confirmed = true;
            return Ok(Digits::Confirmed);
        }
        self.tries += 1;
        if self.tries >= LINK_DIGIT_TRIES {
            return Ok(Digits::Aborted);
        }
        Ok(Digits::Wrong { left: LINK_DIGIT_TRIES - self.tries })
    }

    /// Seals one inner message with the next counter. E seals nothing but `Abort` before its
    /// user's digits are confirmed, and neither side seals what the other side must send.
    pub fn seal(&mut self, inner: &SealedInner) -> Result<Outgoing> {
        let ty = inner.inner_type();
        if self.dead || !way_ok(self.role, ty) || (!self.confirmed && ty != inner_type::ABORT) {
            return Err(abort(AbortReason::Internal));
        }
        let ctr = self.send.next_counter();
        if ctr >= DEVLINK_SEALED_MSGS_MAX {
            self.dead = true;
            return Err(abort(AbortReason::Internal));
        }
        let (dir, _) = dirs(self.role);
        let mut buf = inner.encode()?;
        let (c, tag) = self.send.seal(&sealed_ad(dir, ctr, &self.th), &mut buf).map_err(|_| abort(AbortReason::Internal))?;
        debug_assert_eq!(c, ctr);
        let mut ct = Vec::with_capacity(buf.len() + tag.len());
        ct.extend_from_slice(&buf);
        ct.extend_from_slice(&tag);
        out(&DevlinkMsg::Sealed { ctr, ct })
    }

    /// Opens the next sealed message. A counter other than exactly the next, a message that does
    /// not open or parse, or an inner type the peer may not send ends the session.
    pub fn open(&mut self, ty: u8, body: &[u8]) -> Result<SealedInner> {
        if self.dead {
            return Err(abort(AbortReason::Internal));
        }
        self.dead = true;
        if ty != msg_type::SEALED {
            return Err(abort(AbortReason::BadRecord));
        }
        let DevlinkMsg::Sealed { ctr, ct } = DevlinkMsg::decode(ty, body).map_err(bad_record)? else { return Err(abort(AbortReason::BadRecord)) };
        if ctr != self.recv_next {
            return Err(abort(AbortReason::BadMac));
        }
        let (_, dir) = dirs(self.role);
        let split = ct.len().checked_sub(16).ok_or(abort(AbortReason::BadMac))?;
        let mut buf = Zeroizing::new(ct[..split].to_vec());
        let mut tag = [0u8; 16];
        tag.copy_from_slice(&ct[split..]);
        self.recv.open(ctr, &sealed_ad(dir, ctr, &self.th), &mut buf, &tag).map_err(|_| abort(AbortReason::BadMac))?;
        let inner = SealedInner::decode(&buf).map_err(bad_record)?;
        let peer = match self.role {
            Role::E => Role::N,
            Role::N => Role::E,
        };
        if !way_ok(peer, inner.inner_type()) {
            return Err(abort(AbortReason::BadRecord));
        }
        self.recv_next = ctr + 1;
        self.dead = false;
        Ok(inner)
    }

    /// Ends the session; later calls fail.
    pub fn close(&mut self) {
        self.dead = true;
    }

    /// E: what it keeps to accept N's resume until the history copy ends (§2.7). Only a live E
    /// session whose digits were confirmed gives a keeper that answers; on N, before the digits or
    /// after the session died the keeper never answers, so no resumed session can carry account
    /// detail to a peer nobody confirmed.
    pub fn resume_keeper(&self) -> ResumeKeeper {
        let live = self.role == Role::E && self.confirmed && !self.dead;
        ResumeKeeper { of: self.resumable(), seen: Vec::new(), live }
    }

    /// What either end keeps to resume this session's history copy (§2.7): the first handshake's
    /// `th_hs`, also when this session is itself a resume.
    pub fn resumable(&self) -> Resumable {
        Resumable { secret: SecretBytes::from_array(*self.resume_secret.expose_secret()), th_hs: self.th_hs }
    }

    /// N: starts a resume of this session's history copy.
    pub fn resume<R: CryptoRng + ?Sized>(&self, rng: &mut R) -> Result<(ResumeStart, Outgoing)> {
        self.resumable().resume(rng)
    }
}

/// What a resume needs of the first session (§2.7): `resume_secret` and `th_hs`. Kept in memory
/// and, sealed, in the store, until the copy ends or `HISTORY_RESUME` does.
pub struct Resumable {
    secret: SecretBytes<32>,
    th_hs: [u8; 32],
}

impl core::fmt::Debug for Resumable {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Resumable(<redacted>)")
    }
}

impl Resumable {
    /// From the store ([`Self::seal`]).
    pub fn open(sealer: &hp_store::ColumnSealer, table: &str, row_key: &[u8], sealed: &[u8], th_hs: [u8; 32]) -> Result<Self> {
        Ok(Self { secret: sealer.open_array::<32>(table, COPY_SECRET, row_key, sealed)?, th_hs })
    }

    /// `resume_secret` as `table`'s row `row_key` keeps it.
    pub fn seal(&self, sealer: &hp_store::ColumnSealer, rng: &mut dyn CryptoRng, table: &str, row_key: &[u8]) -> Result<Vec<u8>> {
        Ok(sealer.seal(rng, table, COPY_SECRET, row_key, self.secret.expose_secret())?)
    }

    pub fn th_hs(&self) -> &[u8; 32] {
        &self.th_hs
    }

    /// N: a fresh `ResumeHello`.
    pub fn resume<R: CryptoRng + ?Sized>(&self, rng: &mut R) -> Result<(ResumeStart, Outgoing)> {
        ResumeStart::new(&self.secret, self.th_hs, rng)
    }

    /// E, after a restart: the keeper of a copy, with every `nonce_N'` it has answered.
    pub fn keeper(self, seen: Vec<[u8; DEVLINK_NONCE_LEN]>) -> ResumeKeeper {
        ResumeKeeper { of: self, seen, live: true }
    }

    /// E: the seed of its LAN identity after a restart. Only E can make it, from its device key
    /// `dik`: N, which has `resume_secret` too, gets the node id alone (`AccountHello`), so it
    /// cannot pose as E's node. The same at every restart of this copy.
    pub fn node_seed(&self, dik: &hp_crypto::XWingSecretKey) -> SecretBytes<32> {
        let mut m = zeroize::Zeroizing::new([0u8; 64]);
        m[..32].copy_from_slice(dik.expose_seed());
        m[32..].copy_from_slice(self.secret.expose_secret());
        derive_key(&labels::DEVLINK_RESUME_NODE, &m[..])
    }
}

/// The column of both tables.
const COPY_SECRET: &str = "secret_sealed";

/// The own account's `device` is dropped: a history copy with it ends (§2.7). At E its row goes. At
/// N, if that is where the history came from, the copy counts as not whole.
pub(crate) fn drop_copies(tx: &hp_store::sql::Transaction<'_>, account: &[u8; 32], device: &[u8; hp_wire::consts::DEVICE_ID_LEN]) -> Result<()> {
    for q in [
        "DELETE FROM history_out_conv WHERE device_id = ?1 AND EXISTS (SELECT 1 FROM account WHERE account_id = ?2)",
        "DELETE FROM history_out WHERE device_id = ?1 AND EXISTS (SELECT 1 FROM account WHERE account_id = ?2)",
        "UPDATE history_in SET secret_sealed = NULL WHERE from_device = ?1 AND EXISTS (SELECT 1 FROM account WHERE account_id = ?2)",
    ] {
        tx.execute(q, hp_store::sql::params![&device[..], &account[..]])?;
    }
    Ok(())
}

// ------------------------------------------------------------------------------------ resume

fn resume_id(resume_secret: &SecretBytes<32>, nonce_n: &[u8; DEVLINK_NONCE_LEN]) -> [u8; DEVLINK_RESUME_ID_LEN] {
    let k = derive_key::<32>(&labels::DEVLINK_RESUME_ID, resume_secret.expose_secret());
    let mut id = [0u8; DEVLINK_RESUME_ID_LEN];
    id.copy_from_slice(&keyed_hash(&k, nonce_n)[..DEVLINK_RESUME_ID_LEN]);
    id
}

/// `prk' = derive_key(DEVLINK_RESUME_KEY, resume_secret ‖ nonce_N' ‖ nonce_E')`, and the session
/// under the fresh keys with `th_r = BLAKE3(th_hs ‖ ResumeHello ‖ ResumeOffer)`.
fn resumed(role: Role, resume_secret: &SecretBytes<32>, th_hs: &[u8; 32], hello: &Outgoing, offer: &Outgoing, nonce_n: &[u8; 16], nonce_e: &[u8; 16]) -> Session {
    let mut m = Zeroizing::new([0u8; 64]);
    m[..32].copy_from_slice(resume_secret.expose_secret());
    m[32..48].copy_from_slice(nonce_n);
    m[48..].copy_from_slice(nonce_e);
    let prk = derive_key::<32>(&labels::DEVLINK_RESUME_KEY, m.as_slice());
    let mut t = th_hs.to_vec();
    t.extend_from_slice(&unit(hello.0, &hello.1));
    t.extend_from_slice(&unit(offer.0, &offer.1));
    let (send, recv) = seal_keys(&prk, role);
    Session {
        role,
        send,
        recv,
        recv_next: 0,
        th: hash(&t),
        th_hs: *th_hs,
        resume_secret: SecretBytes::from_array(*resume_secret.expose_secret()),
        digits: None,
        tries: 0,
        // The digits were confirmed in the session this resumes: E answers only from a live keeper,
        // which a confirmed session gave, and N has nothing to confirm.
        confirmed: true,
        dead: false,
    }
}

/// N's resume, between its `ResumeHello` and E's `ResumeOffer`.
pub struct ResumeStart {
    resume_secret: SecretBytes<32>,
    th_hs: [u8; 32],
    nonce_n: [u8; DEVLINK_NONCE_LEN],
    hello: Outgoing,
}

impl core::fmt::Debug for ResumeStart {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("ResumeStart(<redacted>)")
    }
}

impl ResumeStart {
    fn new<R: CryptoRng + ?Sized>(resume_secret: &SecretBytes<32>, th_hs: [u8; 32], rng: &mut R) -> Result<(Self, Outgoing)> {
        let mut nonce_n = [0u8; DEVLINK_NONCE_LEN];
        rng.fill_bytes(&mut nonce_n);
        let hello = out(&DevlinkMsg::ResumeHello { nonce_n, resume_id: resume_id(resume_secret, &nonce_n) })?;
        let s = Self { resume_secret: SecretBytes::from_array(*resume_secret.expose_secret()), th_hs, nonce_n, hello: hello.clone() };
        Ok((s, hello))
    }

    /// E's `ResumeOffer`: the session under fresh keys. N then seals `Resume { upto }` first.
    pub fn on_offer(self, ty: u8, body: &[u8]) -> Result<Session> {
        let Ok(DevlinkMsg::ResumeOffer { nonce_e }) = DevlinkMsg::decode(ty, body) else { return Err(abort(AbortReason::BadRecord)) };
        Ok(resumed(Role::N, &self.resume_secret, &self.th_hs, &self.hello, &(ty, body.to_vec()), &self.nonce_n, &nonce_e))
    }
}

/// E's record of one session that N may resume: `resume_secret`, `th_hs`, and every `nonce_N'`
/// seen, so a replayed `ResumeHello` gets no answer. Dropped (and wiped) when the copy ends.
pub struct ResumeKeeper {
    of: Resumable,
    seen: Vec<[u8; DEVLINK_NONCE_LEN]>,
    /// Made by a live, confirmed E session. A keeper that is not never answers.
    live: bool,
}

impl core::fmt::Debug for ResumeKeeper {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("ResumeKeeper(<redacted>)")
    }
}

impl ResumeKeeper {
    /// The keeper of a copy that is over: it answers nothing.
    pub fn none() -> Self {
        Self { of: Resumable { secret: SecretBytes::from_array([0; 32]), th_hs: [0; 32] }, seen: Vec::new(), live: false }
    }

    /// Every `nonce_N'` answered, the newest last.
    pub fn seen(&self) -> &[[u8; DEVLINK_NONCE_LEN]] {
        &self.seen
    }
}

/// E: finds the session a `ResumeHello` resumes. Every keeper is tried, each in constant time and
/// with no early exit. `None` (no answer) for an unknown id, a replayed `nonce_N'` or a bad body.
pub fn on_resume_hello<R: CryptoRng + ?Sized>(keepers: &mut [ResumeKeeper], body: &[u8], rng: &mut R) -> Result<Option<(usize, Session, Outgoing)>> {
    let Ok(DevlinkMsg::ResumeHello { nonce_n, resume_id: id }) = DevlinkMsg::decode(msg_type::RESUME_HELLO, body) else { return Ok(None) };
    let mut found: Option<usize> = None;
    for (i, k) in keepers.iter().enumerate() {
        let hit: Choice = resume_id(&k.of.secret, &nonce_n).ct_eq(&id);
        if bool::from(hit) && found.is_none() {
            found = Some(i);
        }
    }
    let Some(i) = found else { return Ok(None) };
    let Some(k) = keepers.get_mut(i) else { return Ok(None) };
    if !k.live || k.seen.contains(&nonce_n) {
        return Ok(None);
    }
    k.seen.push(nonce_n);
    let mut nonce_e = [0u8; DEVLINK_NONCE_LEN];
    rng.fill_bytes(&mut nonce_e);
    let offer = out(&DevlinkMsg::ResumeOffer { nonce_e })?;
    let s = resumed(Role::E, &k.of.secret, &k.of.th_hs, &(msg_type::RESUME_HELLO, body.to_vec()), &offer, &nonce_n, &nonce_e);
    Ok(Some((i, s, offer)))
}
