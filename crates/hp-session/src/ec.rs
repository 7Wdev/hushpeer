//! Classical Double Ratchet with header encryption (M1b §5.1–§5.3; DR §4).

use std::collections::BTreeMap;

use hp_crypto::{SecretBytes, X25519Secret, XWingSecretKey};
use hp_wire::consts::MAX_SKIPPED_KEYS;
use hp_wire::session::RatchetHeader;
use rand_core::CryptoRng;

use crate::error::{SessionError, Trace};
use crate::kdf::{dup, kdf_ck, kdf_rk_he};

type K = SecretBytes<32>;

fn odup(k: &Option<K>) -> Option<K> {
    k.as_ref().map(dup)
}

/// Our current ratchet key pair: a fresh X25519 key, or (Bob, until his first DH step) the X25519
/// half of `SPK_B`, reached only through `XWingSecretKey::x25519_dh` (decision 1, A4).
pub enum Dhs {
    X(X25519Secret),
    Spk(XWingSecretKey),
}

impl Dhs {
    pub fn public(&self) -> [u8; 32] {
        match self {
            Dhs::X(x) => x.public(),
            Dhs::Spk(s) => s.public_key().x25519_public(),
        }
    }
    fn dh(&self, peer: &[u8; 32]) -> Result<K, SessionError> {
        Ok(match self {
            Dhs::X(x) => x.dh(peer)?,
            Dhs::Spk(s) => s.x25519_dh(peer)?,
        })
    }
    fn snapshot(&self) -> Self {
        match self {
            Dhs::X(x) => Dhs::X(X25519Secret::from_seed(SecretBytes::from_array(*x.expose_seed()))),
            Dhs::Spk(s) => Dhs::Spk(XWingSecretKey::from_seed(SecretBytes::from_array(*s.expose_seed()))),
        }
    }
}

/// Which key opened a header (M1b §5.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HkKind {
    Current,
    Next,
    Skipped([u8; 32]),
}

/// The classical part of a header: `(ec_dh, ec_pn, ec_n)`.
pub type SendHeader = ([u8; 32], u32, u32);

pub struct Ec {
    pub dhs: Dhs,
    pub dhr: Option<[u8; 32]>,
    pub rk: K,
    pub cks: Option<K>,
    pub ckr: Option<K>,
    pub ns: u32,
    pub nr: u32,
    pub pn: u32,
    pub hks: Option<K>,
    pub hkr: Option<K>,
    pub nhks: Option<K>,
    pub nhkr: Option<K>,
    /// `(hk, n) → (mk, stored_ms)`.
    pub skipped: BTreeMap<([u8; 32], u32), (K, u64)>,
}

impl Ec {
    /// `RatchetInitAliceHE` (DR §4.4). Draws 32.
    pub fn init_alice(sk: &K, bob_pub: &[u8; 32], hka: K, nhkb: K, rng: &mut dyn CryptoRng, tr: &mut dyn Trace) -> Result<Self, SessionError> {
        let dhs = X25519Secret::generate(rng);
        let (rk, cks, nhks) = kdf_rk_he(sk, &dhs.dh(bob_pub)?);
        tr.key("rk_ec", rk.expose_secret());
        Ok(Self {
            dhs: Dhs::X(dhs),
            dhr: Some(*bob_pub),
            rk,
            cks: Some(cks),
            ckr: None,
            ns: 0,
            nr: 0,
            pn: 0,
            hks: Some(hka),
            hkr: None,
            nhks: Some(nhks),
            nhkr: Some(nhkb),
            skipped: BTreeMap::new(),
        })
    }

    /// `RatchetInitBobHE` (DR §4.4) with Bob's key pair = the X25519 half of `SPK_B`.
    pub fn init_bob(sk: &K, spk: XWingSecretKey, hka: K, nhkb: K) -> Self {
        Self {
            dhs: Dhs::Spk(spk),
            dhr: None,
            rk: dup(sk),
            cks: None,
            ckr: None,
            ns: 0,
            nr: 0,
            pn: 0,
            hks: None,
            hkr: None,
            nhks: Some(nhkb),
            nhkr: Some(hka),
            skipped: BTreeMap::new(),
        }
    }

    pub fn snapshot(&self) -> Self {
        Self {
            dhs: self.dhs.snapshot(),
            dhr: self.dhr,
            rk: dup(&self.rk),
            cks: odup(&self.cks),
            ckr: odup(&self.ckr),
            ns: self.ns,
            nr: self.nr,
            pn: self.pn,
            hks: odup(&self.hks),
            hkr: odup(&self.hkr),
            nhks: odup(&self.nhks),
            nhkr: odup(&self.nhkr),
            skipped: self.skipped.iter().map(|(k, (m, t))| (*k, (dup(m), *t))).collect(),
        }
    }

    /// `RatchetSendKeyHE`: `(dh, pn, n)`, the header key, the message key.
    pub fn send_key(&mut self) -> Result<(SendHeader, K, K), SessionError> {
        let ck = self.cks.as_ref().ok_or(SessionError::CannotSend)?;
        let hk = self.hks.as_ref().ok_or(SessionError::CannotSend)?;
        let (next, mk) = kdf_ck(ck);
        let header = (self.dhs.public(), self.pn, self.ns);
        let hk = dup(hk);
        self.cks = Some(next);
        self.ns = self.ns.checked_add(1).ok_or(SessionError::SkipLimit)?;
        Ok((header, hk, mk))
    }

    /// Candidate header keys in the order of M1b §5.3.
    pub fn candidates(&self) -> Vec<(HkKind, K)> {
        let mut v = Vec::new();
        if let Some(k) = &self.hkr {
            v.push((HkKind::Current, dup(k)));
        }
        if let Some(k) = &self.nhkr {
            v.push((HkKind::Next, dup(k)));
        }
        // distinct skipped header keys, newest stored first
        let mut hks: Vec<([u8; 32], u64)> = Vec::new();
        for ((hk, _), (_, t)) in &self.skipped {
            match hks.iter_mut().find(|(h, _)| h == hk) {
                Some(e) => e.1 = e.1.max(*t),
                None => hks.push((*hk, *t)),
            }
        }
        hks.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        for (hk, _) in hks {
            v.push((HkKind::Skipped(hk), SecretBytes::from_array(hk)));
        }
        v
    }

    fn skip(&mut self, until: u32, now_ms: u64) -> Result<(), SessionError> {
        if u64::from(self.nr) + u64::from(MAX_SKIPPED_KEYS) < u64::from(until) {
            return Err(SessionError::SkipLimit);
        }
        if let (Some(ck), Some(hk)) = (self.ckr.as_ref(), self.hkr.as_ref()) {
            let hk = *hk.expose_secret();
            let mut ck = dup(ck);
            while self.nr < until {
                let (next, mk) = kdf_ck(&ck);
                self.skipped.insert((hk, self.nr), (mk, now_ms));
                ck = next;
                self.nr += 1;
            }
            self.ckr = Some(ck);
        }
        Ok(())
    }

    /// `RatchetReceiveKeyHE` (M1b §5.2). Returns `(ec_mk, followup)`.
    pub fn receive_key(&mut self, kind: HkKind, h: &RatchetHeader, now_ms: u64, tr: &mut dyn Trace) -> Result<(K, bool), SessionError> {
        if let HkKind::Skipped(hk) = kind {
            let (mk, _) = self.skipped.remove(&(hk, h.ec_n)).ok_or(SessionError::SkipLimit)?;
            return Ok((mk, false));
        }
        let mut followup = false;
        if kind == HkKind::Next {
            self.skip(h.ec_pn, now_ms)?;
            self.pn = self.ns;
            self.ns = 0;
            self.nr = 0;
            self.hks = self.nhks.take();
            self.hkr = self.nhkr.take();
            self.dhr = Some(h.ec_dh);
            let (rk, ckr, nhkr) = kdf_rk_he(&self.rk, &self.dhs.dh(&h.ec_dh)?);
            tr.key("rk_ec", rk.expose_secret());
            self.rk = rk;
            self.ckr = Some(ckr);
            self.nhkr = Some(nhkr);
            followup = true;
        }
        self.skip(h.ec_n, now_ms)?;
        let ck = self.ckr.as_ref().ok_or(SessionError::SkipLimit)?;
        let (next, mk) = kdf_ck(ck);
        self.ckr = Some(next);
        self.nr = self.nr.checked_add(1).ok_or(SessionError::SkipLimit)?;
        Ok((mk, followup))
    }

    /// The second half of `DHRatchetHE`, after the body authenticated. Draws 32.
    pub fn second_half(&mut self, rng: &mut dyn CryptoRng, tr: &mut dyn Trace) -> Result<(), SessionError> {
        let dhs = X25519Secret::generate(rng);
        let dhr = self.dhr.ok_or(SessionError::SkipLimit)?;
        let (rk, cks, nhks) = kdf_rk_he(&self.rk, &dhs.dh(&dhr)?);
        tr.key("rk_ec", rk.expose_secret());
        self.dhs = Dhs::X(dhs);
        self.rk = rk;
        self.cks = Some(cks);
        self.nhks = Some(nhks);
        Ok(())
    }
}
