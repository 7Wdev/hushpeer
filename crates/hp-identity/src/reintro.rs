//! The live reintroduction handshake (M5a §6.3, channel `CHANNEL_REINTRO`), pure.
//!
//! R is the restored device; C is a contact's device. Over one link:
//!
//! 1. R → C `Hello { nonce_R, probe }`, `probe = keyed_hash(k_pair, 0x01 ‖ lb ‖ nonce_R)[..16]`;
//! 2. C → R `Proof { nonce_C, mac_C }`, `mac_C = keyed_hash(k_pair, 0x02 ‖ lb ‖ nonce_R ‖ nonce_C)`;
//! 3. R → C `Offer { mac_R, ObjectRef }`, `mac_R = keyed_hash(k_pair, 0x03 ‖ lb ‖ nonce_R ‖
//!    nonce_C ‖ ObjectRef)`;
//! 4. C fetches and checks the object ([`crate::beacon::check_object`]);
//! 5. C → R `Answer { mac_A, setup }`, `mac_A = keyed_hash(k_pair, 0x04 ‖ lb ‖ nonce_R ‖ nonce_C ‖
//!    BLAKE3(setup))`;
//! 6. R opens the setup as M1b opens one that arrived in fragments.
//!
//! `k_pair = derive_key(IDENTITY_REINTRO_LINK, reintro_secret)` and `lb =
//! derive_key(ROUTE_LINK_BINDING, link_secret ‖ 0x02)[..16]`. Every probe and MAC is compared in
//! constant time, and C tries every contact's probe with no early exit, so neither the time nor
//! the answer tells a prober whether the two accounts are contacts. [`Reintroducer`] (R) and
//! [`Responder`] (C) take the raw bodies, so each MAC covers the exact bytes that crossed the
//! link, and refuse a message out of order. Any failure aborts the handshake on that link with
//! no answer ([`IdentityError::HandshakeFailed`]); the link stays up.

use hp_crypto::{derive_key, hash, keyed_hash, labels, SecretBytes};
use hp_wire::beacon::ObjectRef;
use hp_wire::consts::{LINK_HELLO_RATE, OBJECT_REF_LEN, REINTRO_NONCE_LEN, REINTRO_PROBE_LEN};
use hp_wire::reintro::{msg_type, ReintroMsg};
use hp_wire::session::SetupMessage;
use hp_wire::SecretKey32;
use rand_core::CryptoRng;
use subtle::{Choice, ConditionallySelectable, ConstantTimeEq};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::error::{IdentityError, Result};

/// The link binding of kind `0x02`: `derive_key(ROUTE_LINK_BINDING, link_secret ‖ 0x02)[..16]`.
/// Both ends of a link can compute it, and nobody else; kind `0x02` never equals the values M4
/// decision 2 sends (kinds `0x00` and `0x01`).
pub fn link_binding(link_secret: &[u8; 32]) -> [u8; 16] {
    let mut m = Zeroizing::new([0u8; 33]);
    m[..32].copy_from_slice(link_secret);
    m[32] = 0x02;
    *derive_key::<16>(&labels::ROUTE_LINK_BINDING, m.as_slice()).expose_secret()
}

/// `k_pair = derive_key(IDENTITY_REINTRO_LINK, reintro_secret)`, one per contact. A device keeps
/// these for all its contacts, so a hello costs one keyed hash per contact. Secret.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct PairKey(SecretBytes<32>);

impl core::fmt::Debug for PairKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("PairKey(<redacted>)")
    }
}

impl PairKey {
    pub fn new(reintro_secret: &SecretKey32) -> Self {
        Self(derive_key(&labels::IDENTITY_REINTRO_LINK, reintro_secret.expose_secret()))
    }

    fn mac(&self, step: u8, lb: &[u8; 16], parts: &[&[u8]]) -> [u8; 32] {
        let mut m = Zeroizing::new(Vec::with_capacity(1 + 16 + parts.iter().map(|p| p.len()).sum::<usize>()));
        m.push(step);
        m.extend_from_slice(lb);
        for p in parts {
            m.extend_from_slice(p);
        }
        keyed_hash(&self.0, &m)
    }

    fn probe(&self, lb: &[u8; 16], nonce_r: &[u8; REINTRO_NONCE_LEN]) -> [u8; REINTRO_PROBE_LEN] {
        let mut p = [0u8; REINTRO_PROBE_LEN];
        p.copy_from_slice(&self.mac(0x01, lb, &[nonce_r])[..REINTRO_PROBE_LEN]);
        p
    }

    fn mac_c(&self, lb: &[u8; 16], nonce_r: &[u8; 16], nonce_c: &[u8; 16]) -> [u8; 32] {
        self.mac(0x02, lb, &[nonce_r, nonce_c])
    }

    fn mac_r(&self, lb: &[u8; 16], nonce_r: &[u8; 16], nonce_c: &[u8; 16], object_ref: &[u8]) -> [u8; 32] {
        self.mac(0x03, lb, &[nonce_r, nonce_c, object_ref])
    }

    fn mac_a(&self, lb: &[u8; 16], nonce_r: &[u8; 16], nonce_c: &[u8; 16], setup: &[u8]) -> [u8; 32] {
        self.mac(0x04, lb, &[nonce_r, nonce_c, &hash(setup)])
    }
}

fn fail() -> IdentityError {
    IdentityError::HandshakeFailed
}

/// A message to send: its part-header type and its body (wiped on drop).
pub type Outgoing = (u8, Zeroizing<Vec<u8>>);

fn out(m: &ReintroMsg) -> Result<Outgoing> {
    Ok((m.msg_type(), m.encode()?))
}

// ------------------------------------------------------------------------------------- R side

enum RState {
    SentHello,
    SentOffer { nonce_c: [u8; 16] },
    Done,
}

/// R's side with one contact device on one link.
pub struct Reintroducer {
    k: PairKey,
    lb: [u8; 16],
    nonce_r: [u8; REINTRO_NONCE_LEN],
    state: RState,
}

impl core::fmt::Debug for Reintroducer {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Reintroducer(<redacted>)")
    }
}

impl Reintroducer {
    /// Starts the handshake: a fresh `nonce_R` and the `Hello` to send.
    pub fn start(reintro_secret: &SecretKey32, lb: [u8; 16], rng: &mut dyn CryptoRng) -> Result<(Self, Outgoing)> {
        let k = PairKey::new(reintro_secret);
        let mut nonce_r = [0u8; REINTRO_NONCE_LEN];
        rng.fill_bytes(&mut nonce_r);
        let hello = ReintroMsg::Hello { nonce_r, probe: k.probe(&lb, &nonce_r) };
        Ok((Self { k, lb, nonce_r, state: RState::SentHello }, out(&hello)?))
    }

    /// C's `Proof`: checks `mac_C` and answers with the `Offer` for `object`.
    pub fn on_proof(&mut self, ty: u8, body: &[u8], object: &ObjectRef) -> Result<Outgoing> {
        let r = self.proof(ty, body, object);
        if r.is_err() {
            self.state = RState::Done;
        }
        r
    }

    fn proof(&mut self, ty: u8, body: &[u8], object: &ObjectRef) -> Result<Outgoing> {
        if !matches!(self.state, RState::SentHello) || ty != msg_type::PROOF {
            return Err(fail());
        }
        let ReintroMsg::Proof { nonce_c, mac_c } = ReintroMsg::decode(ty, body).map_err(|_| fail())? else { return Err(fail()) };
        let want = self.k.mac_c(&self.lb, &self.nonce_r, &nonce_c);
        if !bool::from(want.ct_eq(&mac_c)) {
            return Err(fail());
        }
        let oref = object.encode()?;
        let offer = ReintroMsg::Offer {
            mac_r: self.k.mac_r(&self.lb, &self.nonce_r, &nonce_c, &oref),
            object: ObjectRef { object_key: SecretKey32::from_bytes(*object.object_key.expose_secret()), object_hash: object.object_hash, piece_count: object.piece_count },
        };
        self.state = RState::SentOffer { nonce_c };
        out(&offer)
    }

    /// C's `Answer`: checks `mac_A` over the exact setup bytes and gives the setup to open, or
    /// `None` when C already has a session with R's device. The handshake is then over.
    pub fn on_answer(&mut self, ty: u8, body: &[u8]) -> Result<Option<Box<SetupMessage>>> {
        let RState::SentOffer { nonce_c } = self.state else { return Err(fail()) };
        self.state = RState::Done;
        if ty != msg_type::ANSWER {
            return Err(fail());
        }
        let ReintroMsg::Answer { mac_a, setup } = ReintroMsg::decode(ty, body).map_err(|_| fail())? else { return Err(fail()) };
        // body: ver (1) ‖ mac_A (32) ‖ setup_len (4) ‖ setup
        let setup_bytes = body.get(37..).ok_or_else(fail)?;
        let want = self.k.mac_a(&self.lb, &self.nonce_r, &nonce_c, setup_bytes);
        if !bool::from(want.ct_eq(&mac_a)) {
            return Err(fail());
        }
        Ok(setup)
    }
}

// ------------------------------------------------------------------------------------- C side

enum CState {
    SentProof,
    GotOffer,
    Done,
}

/// C's side with R on one link, made by [`Responder::on_hello`] when a probe matched.
pub struct Responder {
    k: PairKey,
    lb: [u8; 16],
    nonce_r: [u8; REINTRO_NONCE_LEN],
    nonce_c: [u8; REINTRO_NONCE_LEN],
    state: CState,
}

impl core::fmt::Debug for Responder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Responder(<redacted>)")
    }
}

/// The index of the contact whose probe matches, trying every key with no early exit. Each
/// compare is constant-time, and the match is kept with a constant-time select, so the time
/// depends only on `keys.len()`.
pub fn match_probe(keys: &[PairKey], lb: &[u8; 16], nonce_r: &[u8; REINTRO_NONCE_LEN], probe: &[u8; REINTRO_PROBE_LEN]) -> Option<usize> {
    let mut found = Choice::from(0);
    let mut index = 0u64;
    for (i, k) in keys.iter().enumerate() {
        let hit = k.probe(lb, nonce_r).ct_eq(probe) & !found;
        index.conditional_assign(&(i as u64), hit);
        found |= hit;
    }
    if bool::from(found) { usize::try_from(index).ok() } else { None }
}

impl Responder {
    /// R's `Hello`: tries the probe against every contact's key. On a match, gives that contact's
    /// index, the responder and the `Proof` to send; otherwise `None`, and C sends nothing, as a
    /// device that is not a contact would. The caller applies [`HelloRate`] first.
    pub fn on_hello(keys: &[PairKey], lb: [u8; 16], ty: u8, body: &[u8], rng: &mut dyn CryptoRng) -> Option<(usize, Self, Outgoing)> {
        if ty != msg_type::HELLO {
            return None;
        }
        let Ok(ReintroMsg::Hello { nonce_r, probe }) = ReintroMsg::decode(ty, body) else { return None };
        let i = match_probe(keys, &lb, &nonce_r, &probe)?;
        let k = PairKey(SecretBytes::from_array(*keys.get(i)?.0.expose_secret()));
        let mut nonce_c = [0u8; REINTRO_NONCE_LEN];
        rng.fill_bytes(&mut nonce_c);
        let proof = ReintroMsg::Proof { nonce_c, mac_c: k.mac_c(&lb, &nonce_r, &nonce_c) };
        let o = out(&proof).ok()?;
        Some((i, Self { k, lb, nonce_r, nonce_c, state: CState::SentProof }, o))
    }

    /// R's `Offer`: checks `mac_R` over the exact `ObjectRef` bytes and gives the reference.
    /// C then fetches the object over this link and checks it before [`Self::answer`].
    pub fn on_offer(&mut self, ty: u8, body: &[u8]) -> Result<ObjectRef> {
        if !matches!(self.state, CState::SentProof) || ty != msg_type::OFFER {
            self.state = CState::Done;
            return Err(fail());
        }
        let r = (|| {
            let ReintroMsg::Offer { mac_r, object } = ReintroMsg::decode(ty, body).map_err(|_| fail())? else { return Err(fail()) };
            // body: ver (1) ‖ mac_R (32) ‖ ObjectRef (65)
            let oref = body.get(33..33 + OBJECT_REF_LEN).ok_or_else(fail)?;
            let want = self.k.mac_r(&self.lb, &self.nonce_r, &self.nonce_c, oref);
            if !bool::from(want.ct_eq(&mac_r)) {
                return Err(fail());
            }
            Ok(object)
        })();
        self.state = if r.is_ok() { CState::GotOffer } else { CState::Done };
        r
    }

    /// The `Answer`, once the object checked: `setup` is the M1b setup to R's new device, or
    /// `None` when C already has a session with it. The handshake is then over.
    pub fn answer(&mut self, setup: Option<Box<SetupMessage>>) -> Result<Outgoing> {
        if !matches!(self.state, CState::GotOffer) {
            self.state = CState::Done;
            return Err(fail());
        }
        self.state = CState::Done;
        let bytes = match &setup {
            Some(s) => s.encode()?,
            None => Vec::new(),
        };
        let m = ReintroMsg::Answer { mac_a: self.k.mac_a(&self.lb, &self.nonce_r, &self.nonce_c, &bytes), setup };
        out(&m)
    }
}

// ------------------------------------------------------------------------------- hello rate

/// The per-link limit on hellos checked (`LINK_HELLO_RATE` a second, M5a §6.3 and §2.3); the
/// rest are dropped unchecked. One per link, pure (`now_ms`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HelloRate {
    second: u64,
    count: u32,
}

impl HelloRate {
    /// True when this hello may be checked; it is then counted.
    pub fn allow(&mut self, now_ms: u64) -> bool {
        self.allow_at(LINK_HELLO_RATE, now_ms)
    }

    /// The same with another limit: at most `per_second` a second.
    pub fn allow_at(&mut self, per_second: u32, now_ms: u64) -> bool {
        let s = now_ms / 1000;
        if s != self.second {
            self.second = s;
            self.count = 0;
        }
        if self.count >= per_second {
            return false;
        }
        self.count += 1;
        true
    }
}
