//! A Triple Ratchet session (M1b §4, §5.7, §5.8): classical ratchet with header encryption, SPQR
//! with the Braid, `KDF_HYBRID`, one ratchet envelope per message.

use hp_crypto::labels::{SESSION_ACK, SESSION_HINT};
use hp_crypto::{aead_open, aead_seal, derive_key, SecretBytes};
use hp_wire::consts::{BUNDLE_MAX_LIFETIME, ENVELOPE_LEN, MAX_SKIPPED_KEYS, PQ_PIECES_MAX, PQ_PIECE_LEN, RATCHET_BODY_LEN, SETUP_RESEND, SETUP_RESEND_ENVELOPES};
use hp_wire::session::{decode_body, encode_body, pq_type, Envelope, RatchetEnvelope, RatchetHeader};
use rand_core::CryptoRng;

use crate::braid::BraidMsg;
use crate::ec::{Ec, HkKind};
use crate::error::{SessionError, Trace};
use crate::kdf::kdf_hybrid;
use crate::spqr::Spqr;

/// Session status (M1b §3.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Initiated = 1,
    Established = 2,
    Retired = 3,
}

pub struct Session {
    pub id: [u8; 16],
    pub setup_id: [u8; 16],
    pub peer_account: [u8; 32],
    pub peer_device: [u8; 16],
    /// Alice (A2B) or Bob.
    pub a2b: bool,
    pub status: Status,
    /// `TH`, the setup's transcript hash (M1b §3.2 step 9).
    pub session_ad: [u8; 32],
    pub created_ms: u64,
    pub last_recv_ms: u64,
    pub last_send_ms: u64,
    /// At least one message decrypted in this session: the peer was heard in it.
    pub received_any: bool,
    /// When the setup was last emitted (Alice, while initiated; §3.7 rule 4).
    pub setup_sent_ms: u64,
    /// Its number (§3.7 rule 1): of the sessions with a peer device, the greatest is used. 0: made
    /// before sessions had one.
    pub number: u64,
    /// What its setup said the initiator knew before: the highest number with this peer device.
    pub known: u64,
    /// Envelopes sent in it after `F` while it is unanswered (Alice; §3.7 rule 4).
    pub carried: u32,
    /// Which copy of the setup comes next (`k` of §3.7 rule 4).
    pub step: u8,
    /// How much longer than §3.7 rule 4 says the time to the next copy is (`x` of §6.7 point 3),
    /// drawn when the setup last went.
    pub copy_x: u64,
    /// Leaving (§3.7 rule 3): the days counted since it started to.
    pub leaving: Option<u32>,
    /// The peer has forgotten it (§3.7 rule 7).
    pub forgotten: bool,
    pub ec: Ec,
    pub spqr: Spqr,
}

/// `hint = DERIVE(SESSION_HINT, hk ‖ u32(n_ec), 8)` (M1b §6.3).
pub fn hint(hk: &SecretBytes<32>, n_ec: u32) -> [u8; 8] {
    let mut m = [0u8; 36];
    m[..32].copy_from_slice(hk.expose_secret());
    m[32..].copy_from_slice(&n_ec.to_be_bytes());
    *derive_key::<8>(&SESSION_HINT, &m).expose_secret()
}

/// One day, in ms.
pub(crate) const DAY_MS: u64 = 86_400_000;

/// Past this step the number of envelopes of [`copy_at`] is out of reach (a session carries at most
/// `MAX_SKIPPED_KEYS` while unanswered) and the time is a day.
const STEP_MAX: u8 = 16;

/// `x` of M1b §6.7 point 3: drawn each time a setup goes.
pub(crate) fn draw_x(rng: &mut dyn CryptoRng) -> u64 {
    let mut b = [0u8; 8];
    rng.fill_bytes(&mut b);
    u64::from_be_bytes(b)
}

/// M1b §3.7 rule 4: the envelope of the session with which copy `step` of its setup goes.
fn copy_at(step: u8) -> u32 {
    SETUP_RESEND_ENVELOPES << step.min(STEP_MAX)
}

/// Pieces that fit with a device message of `dm_len` bytes (M1b §7.3).
pub fn pieces_for(next_type: u8, dm_len: usize) -> Option<usize> {
    let free = RATCHET_BODY_LEN.checked_sub(2 + dm_len)?;
    if pq_type::has_data(next_type) {
        let n = (free / PQ_PIECE_LEN).min(PQ_PIECES_MAX);
        if n == 0 { None } else { Some(n) }
    } else {
        Some(0)
    }
}

impl Session {
    pub fn snapshot(&self) -> Self {
        Self {
            id: self.id,
            setup_id: self.setup_id,
            peer_account: self.peer_account,
            peer_device: self.peer_device,
            a2b: self.a2b,
            status: self.status,
            session_ad: self.session_ad,
            created_ms: self.created_ms,
            last_recv_ms: self.last_recv_ms,
            last_send_ms: self.last_send_ms,
            received_any: self.received_any,
            setup_sent_ms: self.setup_sent_ms,
            number: self.number,
            known: self.known,
            carried: self.carried,
            step: self.step,
            copy_x: self.copy_x,
            leaving: self.leaving,
            forgotten: self.forgotten,
            ec: self.ec.snapshot(),
            spqr: self.spqr.snapshot(),
        }
    }

    /// M1b §3.7 rule 1: sessions with one peer device compare by this, and the greatest is used.
    pub fn rank(&self) -> (u64, [u8; 16]) {
        (self.number, self.id)
    }

    /// This device started it and has opened nothing of the peer in it.
    pub(crate) fn unanswered(&self) -> bool {
        self.a2b && !self.received_any
    }

    /// M1b §3.7 rule 4: its setup may still have to go again. Also while it is leaving, until it is
    /// deleted: what it carried opens nowhere else. Not once rule 2 has retired it.
    pub(crate) fn wants_copies(&self) -> bool {
        self.unanswered() && (self.status == Status::Initiated || self.leaving.is_some())
    }

    /// M1b §3.7 rule 5: one envelope more could be past what the peer can skip, if everything since
    /// the start of the chain before this one was lost but its first message. A chain ends when the
    /// peer answers after it read something of it, which is the only proof that it reads: an
    /// envelope of the peer that merely opens here is none.
    pub(crate) fn due(&self) -> bool {
        self.ec.pn.saturating_add(self.ec.ns) >= MAX_SKIPPED_KEYS
    }

    /// M1b §3.7 rule 4: whether a copy of the setup goes with the next envelope to the peer device.
    /// `here`: that envelope goes in this session, and counts.
    pub(crate) fn copy_due(&mut self, here: bool, now_ms: u64) -> bool {
        let carried = self.carried.saturating_add(u32::from(here));
        if !self.wants_copies() || carried == 0 {
            return false;
        }
        // a clock read earlier than the last copy starts the time again
        self.setup_sent_ms = self.setup_sent_ms.min(now_ms);
        let wait = (SETUP_RESEND.as_millis() as u64).checked_shl(u32::from(self.step)).map_or(DAY_MS, |w| w.min(DAY_MS));
        // up to a quarter more, drawn: what goes again at the same minute of the next day could be
        // told from everything else
        carried >= copy_at(self.step) || now_ms - self.setup_sent_ms >= wait + self.copy_x % (wait / 4 + 1)
    }

    /// M1b §3.7 rule 4: whether a copy goes by itself at a tick. Only while the peer may still hold
    /// an envelope that needs it: one was sent in the last `BUNDLE_MAX_LIFETIME`.
    pub(crate) fn copy_due_alone(&mut self, now_ms: u64) -> bool {
        if !self.copy_due(false, now_ms) {
            return false;
        }
        // a clock read earlier than that envelope starts the time again
        self.last_send_ms = self.last_send_ms.min(now_ms);
        now_ms - self.last_send_ms <= BUNDLE_MAX_LIFETIME.as_millis() as u64
    }

    /// A copy of the setup goes: the next one comes at the first step whose number of envelopes
    /// isn't reached yet.
    pub(crate) fn copied(&mut self, here: bool, now_ms: u64, rng: &mut dyn CryptoRng) {
        self.copy_x = draw_x(rng);
        let carried = self.carried.saturating_add(u32::from(here));
        self.setup_sent_ms = now_ms;
        self.step = (self.step.saturating_add(1)..STEP_MAX).find(|k| copy_at(*k) > carried).unwrap_or(STEP_MAX);
    }

    /// Whether a device message of `dm_len` bytes fits inline (M1b §7.3).
    pub fn fits(&self, dm_len: usize) -> bool {
        pieces_for(self.spqr.braid.next_type(), dm_len).is_some()
    }

    /// Encrypts one device message (M1b §5.7).
    pub fn encrypt(&mut self, dm: &[u8], now_ms: u64, rng: &mut dyn CryptoRng, tr: &mut dyn Trace) -> Result<[u8; ENVELOPE_LEN], SessionError> {
        self.encrypt_acked(dm, now_ms, rng, tr).map(|(e, _)| e)
    }

    /// As [`Session::encrypt`], also returning the envelope's routing `ack_secret`
    /// (`DERIVE(SESSION_ACK, mk, 16)`, M2 spec §4.2).
    pub fn encrypt_acked(&mut self, dm: &[u8], now_ms: u64, rng: &mut dyn CryptoRng, tr: &mut dyn Trace) -> Result<([u8; ENVELOPE_LEN], [u8; 16]), SessionError> {
        let n = pieces_for(self.spqr.braid.next_type(), dm.len()).ok_or(SessionError::TooLarge)?;
        let (msg, pq_pn, pq_n, pq_mk) = self.spqr.send_key(n, now_ms, rng, tr)?;
        let ((dh, pn, ec_n), hk, ec_mk) = self.ec.send_key()?;
        let mk = kdf_hybrid(&ec_mk, &pq_mk);
        tr.key("ec_mk", ec_mk.expose_secret());
        tr.key("pq_mk", pq_mk.expose_secret());
        tr.key("mk", mk.expose_secret());
        tr.key("hk", hk.expose_secret());
        let h = RatchetHeader {
            ec_dh: dh,
            ec_pn: pn,
            ec_n,
            pq_epoch: msg.epoch,
            pq_type: msg.kind,
            pq_pn,
            pq_n,
            start: msg.start,
            n: msg.pieces.len() as u8,
        };
        let hb = h.encode()?;
        let p = encode_body(&msg.pieces, dm)?;
        let mut ad = Vec::with_capacity(32 + hb.len());
        ad.extend_from_slice(&self.session_ad);
        ad.extend_from_slice(&hb);
        let c_b = aead_seal(&mk, &[0u8; 12], &ad, &p);
        let hint = hint(&hk, ec_n);
        let mut env = RatchetEnvelope { hint, c_h: [0u8; 76], c_b: Box::new([0u8; RATCHET_BODY_LEN + 16]) };
        env.c_b.copy_from_slice(&c_b);
        let c_h = aead_seal(&hk, &env.header_nonce(), &env.prefix(), &hb);
        env.c_h.copy_from_slice(&c_h);
        self.last_send_ms = now_ms;
        if self.unanswered() {
            self.carried = self.carried.saturating_add(1);
        }
        Ok((Envelope::Ratchet(env).encode()?, ack_secret(&mk)))
    }

    /// Tries to open the header of `env` with this session's keys (M1b §5.3).
    pub fn open_header(&self, env: &RatchetEnvelope) -> Option<(HkKind, RatchetHeader, SecretBytes<32>)> {
        for (kind, hk) in self.ec.candidates() {
            if let Ok(hb) = aead_open(&hk, &env.header_nonce(), &env.prefix(), &env.c_h) {
                if let Ok(h) = RatchetHeader::decode(&hb) {
                    // DR §4.6: skipped keys come first. A late message of the current chain opens
                    // under HKr but must use its stored key (M1b §5.3, build correction).
                    let kind = if self.ec.skipped.contains_key(&(*hk.expose_secret(), h.ec_n)) { HkKind::Skipped(*hk.expose_secret()) } else { kind };
                    return Some((kind, h, hk));
                }
                return None;
            }
        }
        None
    }

    /// §5.9 with Q-R8: at most `SKIPPED_PER_SESSION_MAX` skipped keys per session, classical and
    /// post-quantum together. Beyond that, the oldest are deleted, one per new key: oldest by
    /// `stored_ms`, then classical before post-quantum, then ascending `n` (then the chain, which
    /// only orders keys that the rule leaves tied). Deleting after storing is the same as deleting
    /// before each insertion, since the order is first-in first-out.
    pub(crate) fn cap_skipped(&mut self) {
        let max = hp_wire::consts::SKIPPED_PER_SESSION_MAX as usize;
        let total = self.ec.skipped.len() + self.spqr.skipped.len();
        if total <= max {
            return;
        }
        enum Id {
            Ec([u8; 32], u32),
            Pq(u64, u32),
        }
        // (stored_ms, 0 classical / 1 post-quantum, n, chain)
        type Age = (u64, u8, u32, [u8; 32]);
        let mut all: Vec<(Age, Id)> = Vec::with_capacity(total);
        for ((hk, n), (_, t)) in &self.ec.skipped {
            all.push(((*t, 0, *n, *hk), Id::Ec(*hk, *n)));
        }
        for ((e, n), (_, t)) in &self.spqr.skipped {
            let mut c = [0u8; 32];
            c[..8].copy_from_slice(&e.to_be_bytes());
            all.push(((*t, 1, *n, c), Id::Pq(*e, *n)));
        }
        all.sort_by_key(|a| a.0);
        for (_, id) in all.into_iter().take(total - max) {
            match id {
                Id::Ec(hk, n) => {
                    self.ec.skipped.remove(&(hk, n));
                }
                Id::Pq(e, n) => {
                    self.spqr.skipped.remove(&(e, n));
                }
            }
        }
    }

    /// Decrypts one ratchet envelope whose header opened with `kind` (M1b §5.8). On success the
    /// returned session replaces this one; on failure nothing changed and nothing was drawn.
    #[allow(clippy::too_many_arguments)]
    pub fn decrypt(&self, env: &RatchetEnvelope, kind: HkKind, h: &RatchetHeader, hk: &SecretBytes<32>, now_ms: u64, rng: &mut dyn CryptoRng, tr: &mut dyn Trace) -> Result<(Session, Vec<u8>), SessionError> {
        self.decrypt_acked(env, kind, h, hk, now_ms, rng, tr).map(|(s, dm, _)| (s, dm))
    }

    /// As [`Session::decrypt`], also returning the envelope's routing `ack_secret` (M2 spec §4.2).
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    pub fn decrypt_acked(&self, env: &RatchetEnvelope, kind: HkKind, h: &RatchetHeader, hk: &SecretBytes<32>, now_ms: u64, rng: &mut dyn CryptoRng, tr: &mut dyn Trace) -> Result<(Session, Vec<u8>, [u8; 16]), SessionError> {
        let mut copy = self.snapshot();
        let mut pending: Vec<(String, Vec<u8>)> = Vec::new();
        struct Buf<'a>(&'a mut Vec<(String, Vec<u8>)>);
        impl Trace for Buf<'_> {
            fn key(&mut self, name: &str, v: &[u8]) {
                self.0.push((name.to_string(), v.to_vec()));
            }
        }
        let mut buf = Buf(&mut pending);
        let (ec_mk, followup) = copy.ec.receive_key(kind, h, now_ms, &mut buf)?;
        let pq_mk = copy.spqr.receive_key(h.pq_epoch, h.pq_pn, h.pq_n, now_ms)?;
        copy.cap_skipped();
        let mk = kdf_hybrid(&ec_mk, &pq_mk);
        let hb = h.encode()?;
        let mut ad = Vec::with_capacity(32 + hb.len());
        ad.extend_from_slice(&copy.session_ad);
        ad.extend_from_slice(&hb);
        let p = aead_open(&mk, &[0u8; 12], &ad, &env.c_b[..]).map_err(|_| SessionError::Undecryptable)?;
        let (pieces, dm) = decode_body(&p, h.n)?;
        buf.key("ec_mk", ec_mk.expose_secret());
        buf.key("pq_mk", pq_mk.expose_secret());
        buf.key("mk", mk.expose_secret());
        buf.key("hk", hk.expose_secret());
        let msg = BraidMsg { epoch: h.pq_epoch, kind: h.pq_type, start: h.start, pieces };
        // The braid's key, if any, must not belong to the epoch that keyed this message (C1).
        let keyed = h.pq_epoch - 1;
        // §5.8 step 6 before step 7, so a Braid error draws nothing.
        let mut pq_rec: Vec<(String, Vec<u8>)> = Vec::new();
        copy.spqr.receive_pieces(&msg, keyed, now_ms, &mut Buf(&mut pq_rec))?;
        let mut rk_rec: Vec<(String, Vec<u8>)> = Vec::new();
        if followup {
            copy.ec.second_half(rng, &mut Buf(&mut rk_rec))?;
        }
        // Transcript order (M1b §13.5): first-half rk, the four keys, second-half rk, pq epoch key.
        for (n, v) in pending.iter().chain(rk_rec.iter()).chain(pq_rec.iter()) {
            tr.key(n, v);
        }
        copy.last_recv_ms = now_ms;
        copy.received_any = true;
        // the peer answered, or uses a retired session again (M1b §3.7 rule 2)
        // what is leaving goes on leaving (rule 3)
        copy.status = if copy.leaving.is_some() { Status::Retired } else { Status::Established };
        let ack = ack_secret(&mk);
        Ok((copy, dm, ack))
    }
}

/// Routing ack secret of a ratchet message: `DERIVE(SESSION_ACK, mk, 16)` (M2 spec §4.2).
pub fn ack_secret(mk: &SecretBytes<32>) -> [u8; 16] {
    *derive_key::<16>(&SESSION_ACK, mk.expose_secret()).expose_secret()
}
