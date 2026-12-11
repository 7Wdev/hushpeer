//! ML-KEM Braid (M1b §5.5: Braid §2.5 without the authenticator, R5; `receiving_epoch` R2;
//! pieces per message A6). Transition numbers are Signal's.
//!
//! M4c (spec §2 item 6, D6; S7 §9.4): every epoch `e` with `e mod HQC_REKEY_EPOCHS = 0` is a
//! **rekey epoch**. Its header carries the keygen side's HQC-1 public key after `ek_seed ‖ hek`,
//! its `ct1` carries the HQC ciphertext after the ML-KEM `ct1`, and its epoch key is
//! `KDF_OK_HQC(ss_mlkem, ss_hqc, pk_hqc, ct_hqc, e)`. Nothing is signalled: both sides know `e`.
//! Every other epoch is exactly M1b's.

use hp_crypto::hqc::{check_public_key, rekey_decapsulate, rekey_encapsulate, rekey_public_key};
use hp_crypto::mlkem_incremental::{self as kem, DecapsKey, EncapsState, CT1_LEN, CT2_LEN, EK_VECTOR_LEN};
use hp_crypto::params::{HQC_CIPHERTEXT_LEN, HQC_PUBLIC_KEY_LEN};
use hp_crypto::ratchet::kdf_ok_hqc;
use hp_crypto::SecretBytes;
use hp_wire::consts::HQC_REKEY_EPOCHS;
use hp_wire::session::pq_type;
use rand_core::CryptoRng;

use crate::error::SessionError;
use crate::kdf::{dup, kdf_ok};
use crate::rs::{Decoder, Encoder, Piece};

const HDR_LEN: usize = 64;

/// The HQC rekey's secret key, its 32 B `seed_kem` (keygen side, transitions 1 → 5).
pub type HqcSeed = SecretBytes<32>;
/// A received HQC public key (encapsulating side, transitions 6 → 7).
pub type HqcPk = Box<[u8; HQC_PUBLIC_KEY_LEN]>;
/// A received HQC ciphertext (keygen side, transitions 3 → 5).
pub type HqcCt = Box<[u8; HQC_CIPHERTEXT_LEN]>;

/// `e mod HQC_REKEY_EPOCHS = 0` (S7 §9.4). The first rekey epoch is 30; epoch 1 never is.
pub fn is_rekey(epoch: u64) -> bool {
    epoch.is_multiple_of(HQC_REKEY_EPOCHS)
}

/// The header's length: 64, or 2 305 in a rekey epoch.
pub fn header_len(epoch: u64) -> usize {
    HDR_LEN + if is_rekey(epoch) { HQC_PUBLIC_KEY_LEN } else { 0 }
}

/// `ct1`'s length: 960, or 5 393 in a rekey epoch.
pub fn ct1_len(epoch: u64) -> usize {
    CT1_LEN + if is_rekey(epoch) { HQC_CIPHERTEXT_LEN } else { 0 }
}

/// One Braid message: `(epoch, type, start, pieces)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BraidMsg {
    pub epoch: u64,
    pub kind: u8,
    pub start: u16,
    pub pieces: Vec<Piece>,
}

/// A new epoch key `(epoch, key)`.
pub type EpochKey = (u64, SecretBytes<32>);

/// The states of M1b §5.5. The `hqc_*` fields are `Some` exactly in a rekey epoch (S7 §9.4).
pub enum Braid {
    KeysUnsampled { epoch: u64 },
    KeysSampled { epoch: u64, dk: DecapsKey, ek_vector: Box<[u8; EK_VECTOR_LEN]>, hek: [u8; 32], header_enc: Encoder, hqc_seed: Option<HqcSeed> },
    HeaderSent { epoch: u64, dk: DecapsKey, ct1_dec: Decoder, ek_enc: Encoder, hqc_seed: Option<HqcSeed> },
    Ct1Received { epoch: u64, dk: DecapsKey, ct1: Box<[u8; CT1_LEN]>, ek_enc: Encoder, hqc_seed: Option<HqcSeed>, ct_hqc: Option<HqcCt> },
    EkSentCt1Received { epoch: u64, dk: DecapsKey, ct1: Box<[u8; CT1_LEN]>, ct2_dec: Decoder, hqc_seed: Option<HqcSeed>, ct_hqc: Option<HqcCt> },
    NoHeaderReceived { epoch: u64, header_dec: Decoder },
    HeaderReceived { epoch: u64, ek_seed: [u8; 32], hek: [u8; 32], ek_dec: Decoder, pk_hqc: Option<HqcPk> },
    Ct1Sampled { epoch: u64, ek_seed: [u8; 32], hek: [u8; 32], encaps: EncapsState, ct1: Box<[u8; CT1_LEN]>, ct1_enc: Encoder, ek_dec: Decoder },
    EkReceivedCt1Sampled { epoch: u64, encaps: EncapsState, ct1: Box<[u8; CT1_LEN]>, ek_seed: [u8; 32], ek_vector: Box<[u8; EK_VECTOR_LEN]>, ct1_enc: Encoder },
    Ct1Acknowledged { epoch: u64, ek_seed: [u8; 32], hek: [u8; 32], encaps: EncapsState, ct1: Box<[u8; CT1_LEN]>, ek_dec: Decoder },
    Ct2Sampled { epoch: u64, ct2_enc: Encoder },
}

fn dk_dup(k: &DecapsKey) -> DecapsKey {
    k.snapshot()
}
fn es_dup(e: &EncapsState) -> EncapsState {
    e.snapshot()
}

fn arr<const N: usize>(v: &[u8]) -> Result<Box<[u8; N]>, SessionError> {
    let mut b = Box::new([0u8; N]);
    if v.len() != N {
        return Err(SessionError::Braid("length"));
    }
    b.copy_from_slice(v);
    Ok(b)
}

impl Braid {
    pub fn init_alice() -> Self {
        Braid::KeysUnsampled { epoch: 1 }
    }
    pub fn init_bob() -> Self {
        Braid::NoHeaderReceived { epoch: 1, header_dec: Decoder::new(header_len(1)) }
    }

    pub fn epoch(&self) -> u64 {
        match self {
            Braid::KeysUnsampled { epoch }
            | Braid::KeysSampled { epoch, .. }
            | Braid::HeaderSent { epoch, .. }
            | Braid::Ct1Received { epoch, .. }
            | Braid::EkSentCt1Received { epoch, .. }
            | Braid::NoHeaderReceived { epoch, .. }
            | Braid::HeaderReceived { epoch, .. }
            | Braid::Ct1Sampled { epoch, .. }
            | Braid::EkReceivedCt1Sampled { epoch, .. }
            | Braid::Ct1Acknowledged { epoch, .. }
            | Braid::Ct2Sampled { epoch, .. } => *epoch,
        }
    }

    /// Index of the state in the order of M1b §5.5 (serialisation tag, tests).
    pub fn tag(&self) -> u8 {
        match self {
            Braid::KeysUnsampled { .. } => 0,
            Braid::KeysSampled { .. } => 1,
            Braid::HeaderSent { .. } => 2,
            Braid::Ct1Received { .. } => 3,
            Braid::EkSentCt1Received { .. } => 4,
            Braid::NoHeaderReceived { .. } => 5,
            Braid::HeaderReceived { .. } => 6,
            Braid::Ct1Sampled { .. } => 7,
            Braid::EkReceivedCt1Sampled { .. } => 8,
            Braid::Ct1Acknowledged { .. } => 9,
            Braid::Ct2Sampled { .. } => 10,
        }
    }

    /// The type the next `send` produces (M1b §7.3).
    pub fn next_type(&self) -> u8 {
        match self {
            Braid::KeysUnsampled { .. } | Braid::KeysSampled { .. } => pq_type::HDR,
            Braid::HeaderSent { .. } => pq_type::EK,
            Braid::Ct1Received { .. } => pq_type::EK_CT1_ACK,
            Braid::HeaderReceived { .. } | Braid::Ct1Sampled { .. } | Braid::EkReceivedCt1Sampled { .. } => pq_type::CT1,
            Braid::Ct2Sampled { .. } => pq_type::CT2,
            Braid::EkSentCt1Received { .. } | Braid::NoHeaderReceived { .. } | Braid::Ct1Acknowledged { .. } => pq_type::NONE,
        }
    }

    /// Deep copy, for the transactional decryption of M1b §5.8.
    pub fn snapshot(&self) -> Self {
        match self {
            Braid::KeysUnsampled { epoch } => Braid::KeysUnsampled { epoch: *epoch },
            Braid::KeysSampled { epoch, dk, ek_vector, hek, header_enc, hqc_seed } => Braid::KeysSampled {
                epoch: *epoch,
                dk: dk_dup(dk),
                ek_vector: ek_vector.clone(),
                hek: *hek,
                header_enc: header_enc.clone(),
                hqc_seed: hqc_seed.as_ref().map(dup),
            },
            Braid::HeaderSent { epoch, dk, ct1_dec, ek_enc, hqc_seed } => {
                Braid::HeaderSent { epoch: *epoch, dk: dk_dup(dk), ct1_dec: ct1_dec.clone(), ek_enc: ek_enc.clone(), hqc_seed: hqc_seed.as_ref().map(dup) }
            }
            Braid::Ct1Received { epoch, dk, ct1, ek_enc, hqc_seed, ct_hqc } => Braid::Ct1Received {
                epoch: *epoch,
                dk: dk_dup(dk),
                ct1: ct1.clone(),
                ek_enc: ek_enc.clone(),
                hqc_seed: hqc_seed.as_ref().map(dup),
                ct_hqc: ct_hqc.clone(),
            },
            Braid::EkSentCt1Received { epoch, dk, ct1, ct2_dec, hqc_seed, ct_hqc } => Braid::EkSentCt1Received {
                epoch: *epoch,
                dk: dk_dup(dk),
                ct1: ct1.clone(),
                ct2_dec: ct2_dec.clone(),
                hqc_seed: hqc_seed.as_ref().map(dup),
                ct_hqc: ct_hqc.clone(),
            },
            Braid::NoHeaderReceived { epoch, header_dec } => Braid::NoHeaderReceived { epoch: *epoch, header_dec: header_dec.clone() },
            Braid::HeaderReceived { epoch, ek_seed, hek, ek_dec, pk_hqc } => {
                Braid::HeaderReceived { epoch: *epoch, ek_seed: *ek_seed, hek: *hek, ek_dec: ek_dec.clone(), pk_hqc: pk_hqc.clone() }
            }
            Braid::Ct1Sampled { epoch, ek_seed, hek, encaps, ct1, ct1_enc, ek_dec } => Braid::Ct1Sampled {
                epoch: *epoch,
                ek_seed: *ek_seed,
                hek: *hek,
                encaps: es_dup(encaps),
                ct1: ct1.clone(),
                ct1_enc: ct1_enc.clone(),
                ek_dec: ek_dec.clone(),
            },
            Braid::EkReceivedCt1Sampled { epoch, encaps, ct1, ek_seed, ek_vector, ct1_enc } => Braid::EkReceivedCt1Sampled {
                epoch: *epoch,
                encaps: es_dup(encaps),
                ct1: ct1.clone(),
                ek_seed: *ek_seed,
                ek_vector: ek_vector.clone(),
                ct1_enc: ct1_enc.clone(),
            },
            Braid::Ct1Acknowledged { epoch, ek_seed, hek, encaps, ct1, ek_dec } => {
                Braid::Ct1Acknowledged { epoch: *epoch, ek_seed: *ek_seed, hek: *hek, encaps: es_dup(encaps), ct1: ct1.clone(), ek_dec: ek_dec.clone() }
            }
            Braid::Ct2Sampled { epoch, ct2_enc } => Braid::Ct2Sampled { epoch: *epoch, ct2_enc: ct2_enc.clone() },
        }
    }

    /// `Send(state, n)` → `(msg, sending_epoch, output_key)`. `n` is the number of pieces that
    /// fit; it must be ≥ 1 when `next_type()` carries data, and is ignored otherwise.
    pub fn send(&mut self, n: usize, rng: &mut dyn CryptoRng) -> Result<(BraidMsg, u64, Option<EpochKey>), SessionError> {
        let epoch = self.epoch();
        let kind = self.next_type();
        if pq_type::has_data(kind) && n == 0 {
            return Err(SessionError::Braid("no room for a piece"));
        }
        let none = |e: u64| BraidMsg { epoch: e, kind: pq_type::NONE, start: 0, pieces: vec![] };
        let mut out_key = None;
        let state = core::mem::replace(self, Braid::KeysUnsampled { epoch });
        let (next, msg) = match state {
            Braid::KeysUnsampled { epoch } => {
                // (1): draws 64; in a rekey epoch then 32 for `seed_kem` (S7 §9.4)
                let mut seed = [0u8; 64];
                rng.fill_bytes(&mut seed);
                let (dk, ek_seed, hek, ek_vector) = kem::keygen(SecretBytes::from_array(seed));
                let mut h = Vec::with_capacity(header_len(epoch));
                h.extend_from_slice(&ek_seed);
                h.extend_from_slice(&hek);
                let hqc_seed = if is_rekey(epoch) {
                    let mut s = [0u8; 32];
                    rng.fill_bytes(&mut s);
                    let s = SecretBytes::from_array(s);
                    h.extend_from_slice(&rekey_public_key(&s)[..]);
                    Some(s)
                } else {
                    None
                };
                let mut header_enc = Encoder::new(&h);
                let (start, pieces) = header_enc.next_pieces(n);
                (Braid::KeysSampled { epoch, dk, ek_vector, hek, header_enc, hqc_seed }, BraidMsg { epoch, kind: pq_type::HDR, start, pieces })
            }
            Braid::KeysSampled { epoch, dk, ek_vector, hek, mut header_enc, hqc_seed } => {
                let (start, pieces) = header_enc.next_pieces(n);
                (Braid::KeysSampled { epoch, dk, ek_vector, hek, header_enc, hqc_seed }, BraidMsg { epoch, kind: pq_type::HDR, start, pieces })
            }
            Braid::HeaderSent { epoch, dk, ct1_dec, mut ek_enc, hqc_seed } => {
                let (start, pieces) = ek_enc.next_pieces(n);
                (Braid::HeaderSent { epoch, dk, ct1_dec, ek_enc, hqc_seed }, BraidMsg { epoch, kind: pq_type::EK, start, pieces })
            }
            Braid::Ct1Received { epoch, dk, ct1, mut ek_enc, hqc_seed, ct_hqc } => {
                let (start, pieces) = ek_enc.next_pieces(n);
                (Braid::Ct1Received { epoch, dk, ct1, ek_enc, hqc_seed, ct_hqc }, BraidMsg { epoch, kind: pq_type::EK_CT1_ACK, start, pieces })
            }
            s @ (Braid::EkSentCt1Received { .. } | Braid::NoHeaderReceived { .. } | Braid::Ct1Acknowledged { .. }) => {
                let e = s.epoch();
                (s, none(e))
            }
            Braid::HeaderReceived { epoch, ek_seed, hek, ek_dec, pk_hqc } => {
                // (7): draws 32; in a rekey epoch then 16 + 16 for HQC.Encaps (S7 §9.4)
                let mut m = [0u8; 32];
                rng.fill_bytes(&mut m);
                let (encaps, ct1, ss) = kem::encaps1(&ek_seed, &hek, SecretBytes::from_array(m)).map_err(|_| SessionError::Braid("encaps1"))?;
                let mut c = ct1.to_vec();
                let key = match (is_rekey(epoch), pk_hqc) {
                    (true, Some(pk)) => {
                        let (ct_hqc, ss_hqc) = rekey_encapsulate(&pk, rng).map_err(|_| SessionError::Braid("hqc public key"))?;
                        c.extend_from_slice(&ct_hqc[..]);
                        kdf_ok_hqc(&ss, &ss_hqc, &pk, &ct_hqc, epoch)
                        // `pk_hqc` is dropped here
                    }
                    (false, None) => kdf_ok(&ss, epoch),
                    _ => return Err(SessionError::Braid("rekey state")),
                };
                out_key = Some((epoch, key));
                let mut ct1_enc = Encoder::new(&c);
                let (start, pieces) = ct1_enc.next_pieces(n);
                (Braid::Ct1Sampled { epoch, ek_seed, hek, encaps, ct1: Box::new(ct1), ct1_enc, ek_dec }, BraidMsg { epoch, kind: pq_type::CT1, start, pieces })
            }
            Braid::Ct1Sampled { epoch, ek_seed, hek, encaps, ct1, mut ct1_enc, ek_dec } => {
                let (start, pieces) = ct1_enc.next_pieces(n);
                (Braid::Ct1Sampled { epoch, ek_seed, hek, encaps, ct1, ct1_enc, ek_dec }, BraidMsg { epoch, kind: pq_type::CT1, start, pieces })
            }
            Braid::EkReceivedCt1Sampled { epoch, encaps, ct1, ek_seed, ek_vector, mut ct1_enc } => {
                let (start, pieces) = ct1_enc.next_pieces(n);
                (Braid::EkReceivedCt1Sampled { epoch, encaps, ct1, ek_seed, ek_vector, ct1_enc }, BraidMsg { epoch, kind: pq_type::CT1, start, pieces })
            }
            Braid::Ct2Sampled { epoch, mut ct2_enc } => {
                let (start, pieces) = ct2_enc.next_pieces(n);
                (Braid::Ct2Sampled { epoch, ct2_enc }, BraidMsg { epoch, kind: pq_type::CT2, start, pieces })
            }
        };
        *self = next;
        Ok((msg, epoch - 1, out_key))
    }

    /// `Receive(state, msg)` → `output_key`; `receiving_epoch` is `msg.epoch − 1` (R2) and is
    /// computed by the caller. Every combination not listed in M1b §5.5 changes nothing.
    pub fn receive(&mut self, msg: &BraidMsg) -> Result<Option<EpochKey>, SessionError> {
        let epoch = self.epoch();
        let same = msg.epoch == epoch;
        let add = |d: &mut Decoder| {
            for (i, p) in msg.pieces.iter().enumerate() {
                d.add(msg.start.wrapping_add(i as u16), p);
            }
        };
        let state = core::mem::replace(self, Braid::KeysUnsampled { epoch });
        let mut out = None;
        let next = match state {
            Braid::KeysSampled { epoch, dk, ek_vector, hek, header_enc, hqc_seed } if same && msg.kind == pq_type::CT1 => {
                // (2), then (3) at once if complete; `Decoder(5393)` in a rekey epoch
                let mut ct1_dec = Decoder::new(ct1_len(epoch));
                add(&mut ct1_dec);
                let ek_enc = Encoder::new(&ek_vector[..]);
                let _ = (hek, header_enc);
                match ct1_dec.message() {
                    Some(c) => Self::ct1_complete(epoch, dk, &c, ek_enc, hqc_seed)?,
                    None => Braid::HeaderSent { epoch, dk, ct1_dec, ek_enc, hqc_seed },
                }
            }
            Braid::HeaderSent { epoch, dk, mut ct1_dec, ek_enc, hqc_seed } if same && msg.kind == pq_type::CT1 => {
                add(&mut ct1_dec);
                match ct1_dec.message() {
                    Some(c) => Self::ct1_complete(epoch, dk, &c, ek_enc, hqc_seed)?, // (3)
                    None => Braid::HeaderSent { epoch, dk, ct1_dec, ek_enc, hqc_seed },
                }
            }
            Braid::Ct1Received { epoch, dk, ct1, ek_enc, hqc_seed, ct_hqc } if same && msg.kind == pq_type::CT2 => {
                // (4), then (5) at once if complete
                let _ = ek_enc;
                let mut ct2_dec = Decoder::new(CT2_LEN);
                add(&mut ct2_dec);
                Self::after_ct2(epoch, dk, ct1, ct2_dec, hqc_seed, ct_hqc, &mut out)?
            }
            Braid::EkSentCt1Received { epoch, dk, ct1, mut ct2_dec, hqc_seed, ct_hqc } if same && msg.kind == pq_type::CT2 => {
                add(&mut ct2_dec);
                Self::after_ct2(epoch, dk, ct1, ct2_dec, hqc_seed, ct_hqc, &mut out)?
            }
            Braid::NoHeaderReceived { epoch, mut header_dec } if same && msg.kind == pq_type::HDR => {
                add(&mut header_dec);
                match header_dec.message() {
                    Some(h) => {
                        // (6); in a rekey epoch `pk_hqc = h[64..2305]`, checked (S7 §9.2): a
                        // failure is a Braid error
                        let mut ek_seed = [0u8; 32];
                        let mut hek = [0u8; 32];
                        ek_seed.copy_from_slice(&h[..32]);
                        hek.copy_from_slice(&h[32..64]);
                        let pk_hqc = if is_rekey(epoch) {
                            let pk = arr::<HQC_PUBLIC_KEY_LEN>(&h[HDR_LEN..])?;
                            check_public_key(&pk).map_err(|_| SessionError::Braid("hqc public key"))?;
                            Some(pk)
                        } else {
                            None
                        };
                        Braid::HeaderReceived { epoch, ek_seed, hek, ek_dec: Decoder::new(EK_VECTOR_LEN), pk_hqc }
                    }
                    None => Braid::NoHeaderReceived { epoch, header_dec },
                }
            }
            Braid::Ct1Sampled { epoch, ek_seed, hek, encaps, ct1, ct1_enc, mut ek_dec } if same && (msg.kind == pq_type::EK || msg.kind == pq_type::EK_CT1_ACK) => {
                add(&mut ek_dec);
                let ack = msg.kind == pq_type::EK_CT1_ACK;
                match ek_dec.message() {
                    Some(v) => {
                        let ek_vector = arr::<EK_VECTOR_LEN>(&v)?;
                        if !kem::validate(&ek_seed, &hek, &ek_vector) {
                            return Err(SessionError::Braid("ek integrity"));
                        }
                        if ack {
                            // (9)
                            let ct2 = kem::encaps2(&encaps, &ek_vector);
                            Braid::Ct2Sampled { epoch, ct2_enc: Encoder::new(&ct2) }
                        } else {
                            // (10)
                            Braid::EkReceivedCt1Sampled { epoch, encaps, ct1, ek_seed, ek_vector, ct1_enc }
                        }
                    }
                    None if ack => Braid::Ct1Acknowledged { epoch, ek_seed, hek, encaps, ct1, ek_dec }, // (8)
                    None => Braid::Ct1Sampled { epoch, ek_seed, hek, encaps, ct1, ct1_enc, ek_dec },
                }
            }
            Braid::EkReceivedCt1Sampled { epoch, encaps, ct1, ek_seed, ek_vector, ct1_enc } if same && msg.kind == pq_type::EK_CT1_ACK => {
                // (12)
                let _ = (ct1, ek_seed, ct1_enc);
                let ct2 = kem::encaps2(&encaps, &ek_vector);
                Braid::Ct2Sampled { epoch, ct2_enc: Encoder::new(&ct2) }
            }
            Braid::Ct1Acknowledged { epoch, ek_seed, hek, encaps, ct1, mut ek_dec } if same && msg.kind == pq_type::EK_CT1_ACK => {
                add(&mut ek_dec);
                match ek_dec.message() {
                    Some(v) => {
                        let ek_vector = arr::<EK_VECTOR_LEN>(&v)?;
                        if !kem::validate(&ek_seed, &hek, &ek_vector) {
                            return Err(SessionError::Braid("ek integrity"));
                        }
                        let ct2 = kem::encaps2(&encaps, &ek_vector); // (11)
                        Braid::Ct2Sampled { epoch, ct2_enc: Encoder::new(&ct2) }
                    }
                    None => Braid::Ct1Acknowledged { epoch, ek_seed, hek, encaps, ct1, ek_dec },
                }
            }
            Braid::Ct2Sampled { epoch, ct2_enc } => {
                if msg.epoch == epoch + 1 {
                    Braid::KeysUnsampled { epoch: epoch + 1 } // (13)
                } else {
                    Braid::Ct2Sampled { epoch, ct2_enc }
                }
            }
            other => other,
        };
        *self = next;
        Ok(out)
    }

    /// (3): `ct1` is complete. In a rekey epoch the message is `ct1 ‖ ct_hqc`, and `ct_hqc` is kept
    /// for transition 5.
    fn ct1_complete(epoch: u64, dk: DecapsKey, c: &[u8], ek_enc: Encoder, hqc_seed: Option<HqcSeed>) -> Result<Braid, SessionError> {
        let ct1 = arr::<CT1_LEN>(c.get(..CT1_LEN).ok_or(SessionError::Braid("length"))?)?;
        let ct_hqc = match (is_rekey(epoch), &hqc_seed) {
            (true, Some(_)) => Some(arr::<HQC_CIPHERTEXT_LEN>(&c[CT1_LEN..])?),
            (false, None) if c.len() == CT1_LEN => None,
            _ => return Err(SessionError::Braid("rekey state")),
        };
        Ok(Braid::Ct1Received { epoch, dk, ct1, ek_enc, hqc_seed, ct_hqc })
    }

    #[allow(clippy::too_many_arguments)]
    fn after_ct2(epoch: u64, dk: DecapsKey, ct1: Box<[u8; CT1_LEN]>, ct2_dec: Decoder, hqc_seed: Option<HqcSeed>, ct_hqc: Option<HqcCt>, out: &mut Option<EpochKey>) -> Result<Braid, SessionError> {
        match ct2_dec.message() {
            Some(c2) => {
                // (5): decapsulate, emit, drop dk (and in a rekey epoch `hqc_seed`, `ct_hqc`)
                let ct2 = arr::<CT2_LEN>(&c2)?;
                let ss = kem::decaps(&dk, &ct1, &ct2).map_err(|_| SessionError::Braid("decaps"))?;
                drop(dk);
                let key = match (hqc_seed, ct_hqc) {
                    (Some(seed), Some(ct)) => {
                        let ss_hqc = rekey_decapsulate(&seed, &ct);
                        let pk = rekey_public_key(&seed);
                        drop(seed);
                        kdf_ok_hqc(&ss, &ss_hqc, &pk, &ct, epoch)
                    }
                    (None, None) => kdf_ok(&ss, epoch),
                    _ => return Err(SessionError::Braid("rekey state")),
                };
                *out = Some((epoch, key));
                Ok(Braid::NoHeaderReceived { epoch: epoch + 1, header_dec: Decoder::new(header_len(epoch + 1)) })
            }
            None => Ok(Braid::EkSentCt1Received { epoch, dk, ct1, ct2_dec, hqc_seed, ct_hqc }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hp_crypto::test_rng::TestRng;
    use std::collections::BTreeMap;

    fn keys(m: &mut BTreeMap<u64, [u8; 32]>, k: Option<EpochKey>) {
        if let Some((e, k)) = k {
            assert!(m.insert(e, *k.expose_secret()).is_none(), "epoch {e} twice");
        }
    }

    /// Epoch keys by epoch.
    type Keys = BTreeMap<u64, [u8; 32]>;

    /// Two Braids, lossless and in order, `pieces` per message, until both have left `last`:
    /// both sides' epoch keys, and the most pieces any header and `ct1` of each epoch took.
    fn drive(last: u64, pieces: usize) -> (Keys, Keys, BTreeMap<(u64, u8), usize>) {
        let mut rng = TestRng::seeded(9);
        let (mut a, mut b) = (Braid::init_alice(), Braid::init_bob());
        let (mut ka, mut kb) = (BTreeMap::new(), BTreeMap::new());
        let mut sent: BTreeMap<(u64, u8), usize> = BTreeMap::new();
        type Keys = BTreeMap<u64, [u8; 32]>;
        let mut step = |from: &mut Braid, to: &mut Braid, kf: &mut Keys, kt: &mut Keys| {
            let (m, _, k) = from.send(pieces, &mut rng).unwrap();
            keys(kf, k);
            *sent.entry((m.epoch, m.kind)).or_default() += m.pieces.len();
            keys(kt, to.receive(&m).unwrap());
        };
        while a.epoch() <= last || b.epoch() <= last {
            step(&mut a, &mut b, &mut ka, &mut kb);
            step(&mut b, &mut a, &mut kb, &mut ka);
        }
        (ka, kb, sent)
    }

    /// S7 §9.4 table: with one piece per message (lossless, alternating) every stream sends exactly
    /// its `k` pieces, so the header and `ct1` of epochs 30 and 60 take 73 and 169 pieces, every
    /// other epoch M1b's 2 and 30; `ek_vector` (36) and `ct2` (4) never change. Both sides agree on
    /// every epoch key, and no two epochs share one.
    #[test]
    fn rekey_epochs_carry_hqc_and_agree() {
        let (ka, kb, sent) = drive(61, 1);
        assert_eq!(ka, kb);
        assert!(ka.contains_key(&30) && ka.contains_key(&60) && ka.contains_key(&61));
        for e in 1..=61u64 {
            let got = (sent[&(e, pq_type::HDR)], sent[&(e, pq_type::CT1)], sent[&(e, pq_type::CT2)]);
            let want = if is_rekey(e) { (73, 169, 4) } else { (2, 30, 4) };
            assert_eq!(got, want, "epoch {e}");
        }
        let distinct: std::collections::BTreeSet<_> = ka.values().collect();
        assert_eq!(distinct.len(), ka.len());
    }

    /// Nine pieces per message (the most a body holds): the same agreement through epoch 61.
    #[test]
    fn rekey_with_nine_pieces_per_message() {
        let (ka, kb, _) = drive(61, 9);
        assert_eq!(ka, kb);
        assert!(ka.contains_key(&30) && ka.contains_key(&60));
    }

    /// Transition 6 (S7 §9.2, §9.4): a rekey header whose HQC key has a padding bit set is a Braid
    /// error; the same header with the bit clear is accepted.
    #[test]
    fn rekey_header_with_a_non_canonical_hqc_key_is_an_error() {
        let pk = rekey_public_key(&SecretBytes::from_array([0x31; 32]));
        for (bit, ok) in [(None, true), (Some(5u8), false), (Some(7u8), false)] {
            let mut h = vec![0x11u8; HDR_LEN];
            let mut k = pk.clone();
            if let Some(b) = bit {
                k[HQC_PUBLIC_KEY_LEN - 1] |= 1 << b;
            }
            h.extend_from_slice(&k[..]);
            let mut enc = Encoder::new(&h);
            let mut b = Braid::NoHeaderReceived { epoch: 30, header_dec: Decoder::new(header_len(30)) };
            let mut res = Ok(None);
            while b.tag() == 5 && res.is_ok() {
                let (start, pieces) = enc.next_pieces(9);
                res = b.receive(&BraidMsg { epoch: 30, kind: pq_type::HDR, start, pieces });
            }
            match ok {
                true => assert!(res.is_ok() && matches!(&b, Braid::HeaderReceived { pk_hqc: Some(_), .. }), "{bit:?}"),
                false => assert!(matches!(res, Err(SessionError::Braid("hqc public key"))), "{bit:?}"),
            }
        }
    }

    #[test]
    fn rekey_rule() {
        assert!(!is_rekey(1) && !is_rekey(29) && is_rekey(30) && !is_rekey(31) && is_rekey(60));
        assert_eq!((header_len(29), header_len(30)), (64, 2_305));
        assert_eq!((ct1_len(29), ct1_len(30)), (960, 5_393));
    }
}
