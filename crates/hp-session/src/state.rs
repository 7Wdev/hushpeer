//! Session state serialisation (M1b §5.10), version `0x04` (`0x03` had no drawn time for the next
//! copy of the setup, §6.7 point 3; read as none). `0x03`: `0x02` (M4c, S7 §9.4: the Braid states
//! of a rekey epoch add `hqc_seed opt32`, `pk_hqc opt2241`, `ct_hqc opt4433` after their M1b fields)
//! with the fields of M1b §3.7 (number, `known`, copies of the setup, leaving, forgotten) after the
//! session's own. A `0x02` blob is still read, with those 0.
//! A `0x01` blob is refused (suite `0x01` is retired, M4c D4). Local to this implementation; the
//! blob is sealed before storage (`session.state_sealed`). Deviation recorded in the M1 report:
//! skipped keys are inside the blob in M1 instead of rows of `skipped_key`.

use std::collections::BTreeMap;

use hp_crypto::mlkem_incremental::{DecapsKey, EncapsState, CT1_LEN, CT2_LEN, ENCAPS_STATE_LEN, EK_VECTOR_LEN};
use hp_crypto::params::{HQC_CIPHERTEXT_LEN, HQC_PUBLIC_KEY_LEN};
use hp_crypto::{SecretBytes, X25519Secret, XWingSecretKey};
use hp_wire::Reader;

use crate::braid::{ct1_len, header_len, is_rekey, Braid};
use crate::ec::{Dhs, Ec};
use crate::error::SessionError;
use crate::rs::{Decoder, Encoder};
use crate::session::{Session, Status};
use crate::spqr::{Chain, Chains, Spqr};

const VER: u8 = 0x04;
/// Without `copy_x`.
const VER_NUMBERS: u8 = 0x03;
const VER_M4C: u8 = 0x02;

struct W(Vec<u8>);
impl W {
    fn u8(&mut self, v: u8) {
        self.0.push(v)
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_be_bytes())
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_be_bytes())
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_be_bytes())
    }
    fn b(&mut self, v: &[u8]) {
        self.0.extend_from_slice(v)
    }
    fn opt(&mut self, k: &Option<SecretBytes<32>>) {
        match k {
            Some(k) => {
                self.u8(1);
                self.b(k.expose_secret());
            }
            None => self.u8(0),
        }
    }
    fn optb<const N: usize>(&mut self, v: &Option<Box<[u8; N]>>) {
        match v {
            Some(v) => {
                self.u8(1);
                self.b(&v[..]);
            }
            None => self.u8(0),
        }
    }
    fn enc(&mut self, e: &Encoder) {
        self.u16(e.message().len() as u16);
        self.b(e.message());
        self.u16(e.next_index());
    }
    fn dec(&mut self, d: &Decoder) {
        self.u16(d.len() as u16);
        self.u16(d.pieces().len() as u16);
        for (i, p) in d.pieces() {
            self.u16(*i);
            self.b(p);
        }
    }
    fn chain(&mut self, c: &Option<Chain>) {
        match c {
            Some(c) => {
                self.u8(1);
                self.b(c.ck.expose_secret());
                self.u32(c.n);
                self.u64(c.last_used_ms);
            }
            None => self.u8(0),
        }
    }
}

fn k32(r: &mut Reader<'_>) -> Result<SecretBytes<32>, SessionError> {
    Ok(SecretBytes::from_array(*r.array::<32>()?))
}
fn opt(r: &mut Reader<'_>) -> Result<Option<SecretBytes<32>>, SessionError> {
    match r.u8()? {
        0 => Ok(None),
        1 => Ok(Some(k32(r)?)),
        _ => Err(SessionError::Malformed),
    }
}
fn optb<const N: usize>(r: &mut Reader<'_>) -> Result<Option<Box<[u8; N]>>, SessionError> {
    match r.u8()? {
        0 => Ok(None),
        1 => Ok(Some(Box::new(*r.array::<N>()?))),
        _ => Err(SessionError::Malformed),
    }
}
fn enc(r: &mut Reader<'_>) -> Result<Encoder, SessionError> {
    let l = usize::from(r.u16()?);
    let m = r.bytes(l)?.to_vec();
    let next = r.u16()?;
    Ok(Encoder::with_next(&m, next))
}
/// A stored decoder, whose message length must be `want`: it follows from the state and the
/// epoch (the header and `ct1` are longer in a rekey epoch), so a stored value is checked, not
/// trusted.
fn dec(r: &mut Reader<'_>, want: usize) -> Result<Decoder, SessionError> {
    let l = usize::from(r.u16()?);
    if l != want {
        return Err(SessionError::Malformed);
    }
    let n = r.u16()?;
    let mut d = Decoder::new(l);
    for _ in 0..n {
        let i = r.u16()?;
        d.add(i, r.array::<32>()?);
    }
    Ok(d)
}
fn chain(r: &mut Reader<'_>) -> Result<Option<Chain>, SessionError> {
    match r.u8()? {
        0 => Ok(None),
        1 => Ok(Some(Chain { ck: k32(r)?, n: r.u32()?, last_used_ms: r.u64()? })),
        _ => Err(SessionError::Malformed),
    }
}
fn boxed<const N: usize>(r: &mut Reader<'_>) -> Result<Box<[u8; N]>, SessionError> {
    Ok(Box::new(*r.array::<N>()?))
}
/// A rekey field (`hqc_seed`, `ct_hqc`, `pk_hqc`) is present exactly in a rekey epoch. Without
/// this check a stored state could carry HQC material in an ordinary epoch, and transition (5)
/// would then derive that epoch's key with `KDF_OK_HQC` instead of failing.
fn rekey_field<T>(epoch: u64, v: Option<T>) -> Result<Option<T>, SessionError> {
    if v.is_some() == is_rekey(epoch) { Ok(v) } else { Err(SessionError::Malformed) }
}
fn dk(r: &mut Reader<'_>) -> Result<DecapsKey, SessionError> {
    Ok(DecapsKey::from_seed(SecretBytes::from_array(*r.array::<64>()?)))
}
fn es(r: &mut Reader<'_>) -> Result<EncapsState, SessionError> {
    EncapsState::from_bytes(r.bytes(ENCAPS_STATE_LEN)?).ok_or(SessionError::Malformed)
}

pub fn encode(s: &Session) -> Vec<u8> {
    let mut w = W(Vec::with_capacity(4096));
    w.u8(VER);
    w.u8(s.status as u8);
    w.u8(u8::from(s.a2b));
    w.b(&s.id);
    w.b(&s.setup_id);
    w.b(&s.peer_account);
    w.b(&s.peer_device);
    w.b(&s.session_ad);
    w.u64(s.created_ms);
    w.u64(s.last_recv_ms);
    w.u64(s.last_send_ms);
    w.u8(u8::from(s.received_any));
    w.u64(s.setup_sent_ms);
    w.u64(s.number);
    w.u64(s.known);
    w.u32(s.carried);
    w.u8(s.step);
    match s.leaving {
        Some(d) => {
            w.u8(1);
            w.u32(d);
        }
        None => w.u8(0),
    }
    w.u8(u8::from(s.forgotten));
    w.u64(s.copy_x);
    // classical
    let e = &s.ec;
    match &e.dhs {
        Dhs::X(x) => {
            w.u8(1);
            w.b(x.expose_seed());
        }
        Dhs::Spk(x) => {
            w.u8(2);
            w.b(x.expose_seed());
        }
    }
    match &e.dhr {
        Some(d) => {
            w.u8(1);
            w.b(d);
        }
        None => w.u8(0),
    }
    w.b(e.rk.expose_secret());
    w.opt(&e.cks);
    w.opt(&e.ckr);
    w.u32(e.ns);
    w.u32(e.nr);
    w.u32(e.pn);
    w.opt(&e.hks);
    w.opt(&e.hkr);
    w.opt(&e.nhks);
    w.opt(&e.nhkr);
    w.u32(e.skipped.len() as u32);
    for ((hk, n), (mk, t)) in &e.skipped {
        w.b(hk);
        w.u32(*n);
        w.b(mk.expose_secret());
        w.u64(*t);
    }
    // post-quantum
    let q = &s.spqr;
    w.u8(u8::from(q.a2b));
    w.b(q.rk.expose_secret());
    w.u64(q.epoch);
    w.u64(q.sending_epoch);
    w.u64(q.receiving_epoch);
    w.u32(q.pn);
    w.u16(q.chains.len() as u16);
    for (ep, c) in &q.chains {
        w.u64(*ep);
        w.chain(&c.send);
        w.chain(&c.recv);
    }
    w.u32(q.skipped.len() as u32);
    for ((ep, n), (mk, t)) in &q.skipped {
        w.u64(*ep);
        w.u32(*n);
        w.b(mk.expose_secret());
        w.u64(*t);
    }
    // braid
    let b = &q.braid;
    w.u8(b.tag());
    w.u64(b.epoch());
    match b {
        Braid::KeysUnsampled { .. } => {}
        Braid::KeysSampled { dk, ek_vector, hek, header_enc, hqc_seed, .. } => {
            w.b(dk.expose_seed());
            w.b(&ek_vector[..]);
            w.b(hek);
            w.enc(header_enc);
            w.opt(hqc_seed);
        }
        Braid::HeaderSent { dk, ct1_dec, ek_enc, hqc_seed, .. } => {
            w.b(dk.expose_seed());
            w.dec(ct1_dec);
            w.enc(ek_enc);
            w.opt(hqc_seed);
        }
        Braid::Ct1Received { dk, ct1, ek_enc, hqc_seed, ct_hqc, .. } => {
            w.b(dk.expose_seed());
            w.b(&ct1[..]);
            w.enc(ek_enc);
            w.opt(hqc_seed);
            w.optb(ct_hqc);
        }
        Braid::EkSentCt1Received { dk, ct1, ct2_dec, hqc_seed, ct_hqc, .. } => {
            w.b(dk.expose_seed());
            w.b(&ct1[..]);
            w.dec(ct2_dec);
            w.opt(hqc_seed);
            w.optb(ct_hqc);
        }
        Braid::NoHeaderReceived { header_dec, .. } => w.dec(header_dec),
        Braid::HeaderReceived { ek_seed, hek, ek_dec, pk_hqc, .. } => {
            w.b(ek_seed);
            w.b(hek);
            w.dec(ek_dec);
            w.optb(pk_hqc);
        }
        Braid::Ct1Sampled { ek_seed, hek, encaps, ct1, ct1_enc, ek_dec, .. } => {
            w.b(ek_seed);
            w.b(hek);
            w.b(encaps.expose());
            w.b(&ct1[..]);
            w.enc(ct1_enc);
            w.dec(ek_dec);
        }
        Braid::EkReceivedCt1Sampled { encaps, ct1, ek_seed, ek_vector, ct1_enc, .. } => {
            w.b(encaps.expose());
            w.b(&ct1[..]);
            w.b(ek_seed);
            w.b(&ek_vector[..]);
            w.enc(ct1_enc);
        }
        Braid::Ct1Acknowledged { ek_seed, hek, encaps, ct1, ek_dec, .. } => {
            w.b(ek_seed);
            w.b(hek);
            w.b(encaps.expose());
            w.b(&ct1[..]);
            w.dec(ek_dec);
        }
        Braid::Ct2Sampled { ct2_enc, .. } => w.enc(ct2_enc),
    }
    w.0
}

pub fn decode(bytes: &[u8]) -> Result<Session, SessionError> {
    let mut r = Reader::new(bytes);
    let ver = r.u8()?;
    if ver != VER && ver != VER_NUMBERS && ver != VER_M4C {
        return Err(SessionError::Malformed);
    }
    let status = match r.u8()? {
        1 => Status::Initiated,
        2 => Status::Established,
        3 => Status::Retired,
        _ => return Err(SessionError::Malformed),
    };
    let a2b = r.u8()? == 1;
    let id = *r.array::<16>()?;
    let setup_id = *r.array::<16>()?;
    let peer_account = *r.array::<32>()?;
    let peer_device = *r.array::<16>()?;
    let session_ad = *r.array::<32>()?;
    let created_ms = r.u64()?;
    let last_recv_ms = r.u64()?;
    let last_send_ms = r.u64()?;
    let received_any = r.u8()? == 1;
    let setup_sent_ms = r.u64()?;
    let (number, known, carried, step, leaving, forgotten) = if ver != VER_M4C {
        let (number, known, carried, step) = (r.u64()?, r.u64()?, r.u32()?, r.u8()?);
        let leaving = match r.u8()? {
            0 => None,
            1 => Some(r.u32()?),
            _ => return Err(SessionError::Malformed),
        };
        (number, known, carried, step, leaving, r.u8()? == 1)
    } else {
        (0, 0, 0, 0, None, false)
    };
    let copy_x = if ver == VER { r.u64()? } else { 0 };
    let dhs = match r.u8()? {
        1 => Dhs::X(X25519Secret::from_seed(k32(&mut r)?)),
        2 => Dhs::Spk(XWingSecretKey::from_seed(k32(&mut r)?)),
        _ => return Err(SessionError::Malformed),
    };
    let dhr = match r.u8()? {
        0 => None,
        1 => Some(*r.array::<32>()?),
        _ => return Err(SessionError::Malformed),
    };
    let rk = k32(&mut r)?;
    let cks = opt(&mut r)?;
    let ckr = opt(&mut r)?;
    let (ns, nr, pn) = (r.u32()?, r.u32()?, r.u32()?);
    let (hks, hkr, nhks, nhkr) = (opt(&mut r)?, opt(&mut r)?, opt(&mut r)?, opt(&mut r)?);
    let n = r.u32()? as usize;
    let mut skipped = BTreeMap::new();
    for _ in 0..n {
        let hk = *r.array::<32>()?;
        let nn = r.u32()?;
        let mk = k32(&mut r)?;
        skipped.insert((hk, nn), (mk, r.u64()?));
    }
    let ec = Ec { dhs, dhr, rk, cks, ckr, ns, nr, pn, hks, hkr, nhks, nhkr, skipped };
    let qa2b = r.u8()? == 1;
    let qrk = k32(&mut r)?;
    let (epoch, sending_epoch, receiving_epoch, qpn) = (r.u64()?, r.u64()?, r.u64()?, r.u32()?);
    let nc = r.u16()?;
    let mut chains = BTreeMap::new();
    for _ in 0..nc {
        let ep = r.u64()?;
        chains.insert(ep, Chains { send: chain(&mut r)?, recv: chain(&mut r)? });
    }
    let ns2 = r.u32()? as usize;
    let mut qskipped = BTreeMap::new();
    for _ in 0..ns2 {
        let ep = r.u64()?;
        let nn = r.u32()?;
        let mk = k32(&mut r)?;
        qskipped.insert((ep, nn), (mk, r.u64()?));
    }
    let tag = r.u8()?;
    let be = r.u64()?;
    let braid = match tag {
        0 => Braid::KeysUnsampled { epoch: be },
        1 => Braid::KeysSampled {
            epoch: be,
            dk: dk(&mut r)?,
            ek_vector: boxed::<EK_VECTOR_LEN>(&mut r)?,
            hek: *r.array::<32>()?,
            header_enc: enc(&mut r)?,
            hqc_seed: rekey_field(be, opt(&mut r)?)?,
        },
        2 => Braid::HeaderSent {
            epoch: be,
            dk: dk(&mut r)?,
            ct1_dec: dec(&mut r, ct1_len(be))?,
            ek_enc: enc(&mut r)?,
            hqc_seed: rekey_field(be, opt(&mut r)?)?,
        },
        3 => Braid::Ct1Received {
            epoch: be,
            dk: dk(&mut r)?,
            ct1: boxed::<CT1_LEN>(&mut r)?,
            ek_enc: enc(&mut r)?,
            hqc_seed: rekey_field(be, opt(&mut r)?)?,
            ct_hqc: rekey_field(be, optb::<HQC_CIPHERTEXT_LEN>(&mut r)?)?,
        },
        4 => Braid::EkSentCt1Received {
            epoch: be,
            dk: dk(&mut r)?,
            ct1: boxed::<CT1_LEN>(&mut r)?,
            ct2_dec: dec(&mut r, CT2_LEN)?,
            hqc_seed: rekey_field(be, opt(&mut r)?)?,
            ct_hqc: rekey_field(be, optb::<HQC_CIPHERTEXT_LEN>(&mut r)?)?,
        },
        5 => Braid::NoHeaderReceived { epoch: be, header_dec: dec(&mut r, header_len(be))? },
        6 => Braid::HeaderReceived {
            epoch: be,
            ek_seed: *r.array::<32>()?,
            hek: *r.array::<32>()?,
            ek_dec: dec(&mut r, EK_VECTOR_LEN)?,
            pk_hqc: rekey_field(be, optb::<HQC_PUBLIC_KEY_LEN>(&mut r)?)?,
        },
        7 => Braid::Ct1Sampled {
            epoch: be,
            ek_seed: *r.array::<32>()?,
            hek: *r.array::<32>()?,
            encaps: es(&mut r)?,
            ct1: boxed::<CT1_LEN>(&mut r)?,
            ct1_enc: enc(&mut r)?,
            ek_dec: dec(&mut r, EK_VECTOR_LEN)?,
        },
        8 => Braid::EkReceivedCt1Sampled {
            epoch: be,
            encaps: es(&mut r)?,
            ct1: boxed::<CT1_LEN>(&mut r)?,
            ek_seed: *r.array::<32>()?,
            ek_vector: boxed::<EK_VECTOR_LEN>(&mut r)?,
            ct1_enc: enc(&mut r)?,
        },
        9 => Braid::Ct1Acknowledged { epoch: be, ek_seed: *r.array::<32>()?, hek: *r.array::<32>()?, encaps: es(&mut r)?, ct1: boxed::<CT1_LEN>(&mut r)?, ek_dec: dec(&mut r, EK_VECTOR_LEN)? },
        10 => Braid::Ct2Sampled { epoch: be, ct2_enc: enc(&mut r)? },
        _ => return Err(SessionError::Malformed),
    };
    r.finish()?;
    let spqr = Spqr { a2b: qa2b, rk: qrk, epoch, sending_epoch, receiving_epoch, pn: qpn, chains, skipped: qskipped, braid };
    Ok(Session { id, setup_id, peer_account, peer_device, a2b, status, session_ad, created_ms, last_recv_ms, last_send_ms, received_any, setup_sent_ms, number, known, carried, step, copy_x, leaving, forgotten, ec, spqr })
}
