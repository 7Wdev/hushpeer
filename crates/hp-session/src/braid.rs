//! ML-KEM Braid (M1b §5.5: Braid §2.5 without the authenticator, R5; `receiving_epoch` R2;
//! pieces per message A6). Transition numbers are Signal's.

use hp_crypto::mlkem_incremental::{self as kem, DecapsKey, EncapsState, CT1_LEN, CT2_LEN, EK_VECTOR_LEN};
use hp_crypto::SecretBytes;
use hp_wire::session::pq_type;
use rand_core::CryptoRng;

use crate::error::SessionError;
use crate::kdf::kdf_ok;
use crate::rs::{Decoder, Encoder, Piece};

const HDR_LEN: usize = 64;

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

pub enum Braid {
    KeysUnsampled { epoch: u64 },
    KeysSampled { epoch: u64, dk: DecapsKey, ek_vector: Box<[u8; EK_VECTOR_LEN]>, hek: [u8; 32], header_enc: Encoder },
    HeaderSent { epoch: u64, dk: DecapsKey, ct1_dec: Decoder, ek_enc: Encoder },
    Ct1Received { epoch: u64, dk: DecapsKey, ct1: Box<[u8; CT1_LEN]>, ek_enc: Encoder },
    EkSentCt1Received { epoch: u64, dk: DecapsKey, ct1: Box<[u8; CT1_LEN]>, ct2_dec: Decoder },
    NoHeaderReceived { epoch: u64, header_dec: Decoder },
    HeaderReceived { epoch: u64, ek_seed: [u8; 32], hek: [u8; 32], ek_dec: Decoder },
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
        Braid::NoHeaderReceived { epoch: 1, header_dec: Decoder::new(HDR_LEN) }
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
            Braid::KeysSampled { epoch, dk, ek_vector, hek, header_enc } => {
                Braid::KeysSampled { epoch: *epoch, dk: dk_dup(dk), ek_vector: ek_vector.clone(), hek: *hek, header_enc: header_enc.clone() }
            }
            Braid::HeaderSent { epoch, dk, ct1_dec, ek_enc } => Braid::HeaderSent { epoch: *epoch, dk: dk_dup(dk), ct1_dec: ct1_dec.clone(), ek_enc: ek_enc.clone() },
            Braid::Ct1Received { epoch, dk, ct1, ek_enc } => Braid::Ct1Received { epoch: *epoch, dk: dk_dup(dk), ct1: ct1.clone(), ek_enc: ek_enc.clone() },
            Braid::EkSentCt1Received { epoch, dk, ct1, ct2_dec } => Braid::EkSentCt1Received { epoch: *epoch, dk: dk_dup(dk), ct1: ct1.clone(), ct2_dec: ct2_dec.clone() },
            Braid::NoHeaderReceived { epoch, header_dec } => Braid::NoHeaderReceived { epoch: *epoch, header_dec: header_dec.clone() },
            Braid::HeaderReceived { epoch, ek_seed, hek, ek_dec } => Braid::HeaderReceived { epoch: *epoch, ek_seed: *ek_seed, hek: *hek, ek_dec: ek_dec.clone() },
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
                // (1): draws 64
                let mut seed = [0u8; 64];
                rng.fill_bytes(&mut seed);
                let (dk, ek_seed, hek, ek_vector) = kem::keygen(SecretBytes::from_array(seed));
                let mut h = [0u8; HDR_LEN];
                h[..32].copy_from_slice(&ek_seed);
                h[32..].copy_from_slice(&hek);
                let mut header_enc = Encoder::new(&h);
                let (start, pieces) = header_enc.next_pieces(n);
                (Braid::KeysSampled { epoch, dk, ek_vector, hek, header_enc }, BraidMsg { epoch, kind: pq_type::HDR, start, pieces })
            }
            Braid::KeysSampled { epoch, dk, ek_vector, hek, mut header_enc } => {
                let (start, pieces) = header_enc.next_pieces(n);
                (Braid::KeysSampled { epoch, dk, ek_vector, hek, header_enc }, BraidMsg { epoch, kind: pq_type::HDR, start, pieces })
            }
            Braid::HeaderSent { epoch, dk, ct1_dec, mut ek_enc } => {
                let (start, pieces) = ek_enc.next_pieces(n);
                (Braid::HeaderSent { epoch, dk, ct1_dec, ek_enc }, BraidMsg { epoch, kind: pq_type::EK, start, pieces })
            }
            Braid::Ct1Received { epoch, dk, ct1, mut ek_enc } => {
                let (start, pieces) = ek_enc.next_pieces(n);
                (Braid::Ct1Received { epoch, dk, ct1, ek_enc }, BraidMsg { epoch, kind: pq_type::EK_CT1_ACK, start, pieces })
            }
            s @ (Braid::EkSentCt1Received { .. } | Braid::NoHeaderReceived { .. } | Braid::Ct1Acknowledged { .. }) => {
                let e = s.epoch();
                (s, none(e))
            }
            Braid::HeaderReceived { epoch, ek_seed, hek, ek_dec } => {
                // (7): draws 32
                let mut m = [0u8; 32];
                rng.fill_bytes(&mut m);
                let (encaps, ct1, ss) = kem::encaps1(&ek_seed, &hek, SecretBytes::from_array(m)).map_err(|_| SessionError::Braid("encaps1"))?;
                out_key = Some((epoch, kdf_ok(&ss, epoch)));
                let mut ct1_enc = Encoder::new(&ct1);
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
            Braid::KeysSampled { epoch, dk, ek_vector, hek, header_enc } if same && msg.kind == pq_type::CT1 => {
                // (2), then (3) at once if complete
                let mut ct1_dec = Decoder::new(CT1_LEN);
                add(&mut ct1_dec);
                let ek_enc = Encoder::new(&ek_vector[..]);
                let _ = (hek, header_enc);
                match ct1_dec.message() {
                    Some(c) => Braid::Ct1Received { epoch, dk, ct1: arr::<CT1_LEN>(&c)?, ek_enc },
                    None => Braid::HeaderSent { epoch, dk, ct1_dec, ek_enc },
                }
            }
            Braid::HeaderSent { epoch, dk, mut ct1_dec, ek_enc } if same && msg.kind == pq_type::CT1 => {
                add(&mut ct1_dec);
                match ct1_dec.message() {
                    Some(c) => Braid::Ct1Received { epoch, dk, ct1: arr::<CT1_LEN>(&c)?, ek_enc }, // (3)
                    None => Braid::HeaderSent { epoch, dk, ct1_dec, ek_enc },
                }
            }
            Braid::Ct1Received { epoch, dk, ct1, ek_enc } if same && msg.kind == pq_type::CT2 => {
                // (4), then (5) at once if complete
                let _ = ek_enc;
                let mut ct2_dec = Decoder::new(CT2_LEN);
                add(&mut ct2_dec);
                Self::after_ct2(epoch, dk, ct1, ct2_dec, &mut out)?
            }
            Braid::EkSentCt1Received { epoch, dk, ct1, mut ct2_dec } if same && msg.kind == pq_type::CT2 => {
                add(&mut ct2_dec);
                Self::after_ct2(epoch, dk, ct1, ct2_dec, &mut out)?
            }
            Braid::NoHeaderReceived { epoch, mut header_dec } if same && msg.kind == pq_type::HDR => {
                add(&mut header_dec);
                match header_dec.message() {
                    Some(h) => {
                        // (6)
                        let mut ek_seed = [0u8; 32];
                        let mut hek = [0u8; 32];
                        ek_seed.copy_from_slice(&h[..32]);
                        hek.copy_from_slice(&h[32..64]);
                        Braid::HeaderReceived { epoch, ek_seed, hek, ek_dec: Decoder::new(EK_VECTOR_LEN) }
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

    fn after_ct2(epoch: u64, dk: DecapsKey, ct1: Box<[u8; CT1_LEN]>, ct2_dec: Decoder, out: &mut Option<EpochKey>) -> Result<Braid, SessionError> {
        match ct2_dec.message() {
            Some(c2) => {
                // (5): decapsulate, emit, drop dk
                let ct2 = arr::<CT2_LEN>(&c2)?;
                let ss = kem::decaps(&dk, &ct1, &ct2).map_err(|_| SessionError::Braid("decaps"))?;
                drop(dk);
                *out = Some((epoch, kdf_ok(&ss, epoch)));
                Ok(Braid::NoHeaderReceived { epoch: epoch + 1, header_dec: Decoder::new(HDR_LEN) })
            }
            None => Ok(Braid::EkSentCt1Received { epoch, dk, ct1, ct2_dec }),
        }
    }
}
