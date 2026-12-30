//! Sparse Post-Quantum Ratchet with the PN-based cleanup (M1b §5.6; DR §5, §5.7; R2, R3, R6,
//! C1, C7).

use std::collections::BTreeMap;

use hp_crypto::SecretBytes;
use hp_wire::consts::MAX_SKIPPED_KEYS;
use rand_core::CryptoRng;

use crate::braid::{Braid, BraidMsg, EpochKey};
use crate::error::{SessionError, Trace};
use crate::kdf::{dup, kdf_scka_ck, kdf_scka_init, kdf_scka_rk};

type K = SecretBytes<32>;

pub struct Chain {
    pub ck: K,
    pub n: u32,
    pub last_used_ms: u64,
}

impl Chain {
    fn new(ck: K, now_ms: u64) -> Self {
        Self { ck, n: 0, last_used_ms: now_ms }
    }
    fn snapshot(&self) -> Self {
        Self { ck: dup(&self.ck), n: self.n, last_used_ms: self.last_used_ms }
    }
}

#[derive(Default)]
pub struct Chains {
    pub send: Option<Chain>,
    pub recv: Option<Chain>,
}

pub struct Spqr {
    pub a2b: bool,
    pub rk: K,
    pub epoch: u64,
    pub sending_epoch: u64,
    pub receiving_epoch: u64,
    pub pn: u32,
    pub chains: BTreeMap<u64, Chains>,
    /// `(epoch, n) → (mk, stored_ms)`.
    pub skipped: BTreeMap<(u64, u32), (K, u64)>,
    pub braid: Braid,
}

impl Spqr {
    /// `SPQR.InitAlice` / `InitBob` with `KDF_SCKA_INIT(SKscka)`; the Braid starts as Alice
    /// (`KeysUnsampled(1)`) or Bob (`NoHeaderReceived(1)`).
    pub fn init(sk: &K, a2b: bool, now_ms: u64) -> Self {
        let (rk, c1, c2) = kdf_scka_init(sk);
        let (s, r) = if a2b { (c1, c2) } else { (c2, c1) };
        let mut chains = BTreeMap::new();
        chains.insert(0, Chains { send: Some(Chain::new(s, now_ms)), recv: Some(Chain::new(r, now_ms)) });
        Self {
            a2b,
            rk,
            epoch: 0,
            sending_epoch: 0,
            receiving_epoch: 0,
            pn: 0,
            chains,
            skipped: BTreeMap::new(),
            braid: if a2b { Braid::init_alice() } else { Braid::init_bob() },
        }
    }

    pub fn snapshot(&self) -> Self {
        Self {
            a2b: self.a2b,
            rk: dup(&self.rk),
            epoch: self.epoch,
            sending_epoch: self.sending_epoch,
            receiving_epoch: self.receiving_epoch,
            pn: self.pn,
            chains: self
                .chains
                .iter()
                .map(|(e, c)| (*e, Chains { send: c.send.as_ref().map(Chain::snapshot), recv: c.recv.as_ref().map(Chain::snapshot) }))
                .collect(),
            skipped: self.skipped.iter().map(|(k, (m, t))| (*k, (dup(m), *t))).collect(),
            braid: self.braid.snapshot(),
        }
    }

    fn new_epoch_key(&mut self, (e, key): &EpochKey, now_ms: u64, tr: &mut dyn Trace) -> Result<(), SessionError> {
        if *e != self.epoch + 1 {
            return Err(SessionError::Braid("epoch key out of order"));
        }
        tr.key(&format!("pq_epoch_{e}"), key.expose_secret());
        let (rk, c1, c2) = kdf_scka_rk(&self.rk, key);
        let (s, r) = if self.a2b { (c1, c2) } else { (c2, c1) };
        self.rk = rk;
        self.chains.insert(*e, Chains { send: Some(Chain::new(s, now_ms)), recv: Some(Chain::new(r, now_ms)) });
        self.epoch = *e;
        Ok(())
    }

    /// `SendKey(n)` → `(msg, pq_pn, pq_n, pq_mk)`. Draws what the Braid draws.
    pub fn send_key(&mut self, n_pieces: usize, now_ms: u64, rng: &mut dyn CryptoRng, tr: &mut dyn Trace) -> Result<(BraidMsg, u32, u32, K), SessionError> {
        let (msg, s_e, out) = self.braid.send(n_pieces, rng)?;
        if s_e > self.sending_epoch {
            let prev = self.chains.get_mut(&self.sending_epoch).and_then(|c| c.send.take());
            self.pn = prev.map(|c| c.n).unwrap_or(0);
            self.sending_epoch = s_e;
        }
        if let Some(k) = &out {
            // C1: the key belongs to epoch `msg.epoch`, never to `s_e`, the epoch keying this message.
            debug_assert_eq!(k.0, msg.epoch);
            debug_assert_ne!(k.0, s_e);
            self.new_epoch_key(k, now_ms, tr)?;
        }
        let ch = self.chains.get_mut(&s_e).and_then(|c| c.send.as_mut()).ok_or(SessionError::CannotSend)?;
        ch.n = ch.n.checked_add(1).ok_or(SessionError::SkipLimit)?;
        let (next, mk) = kdf_scka_ck(&ch.ck, ch.n);
        ch.ck = next;
        ch.last_used_ms = now_ms;
        Ok((msg, self.pn, ch.n, mk))
    }

    fn skip(&mut self, e: u64, until: u32, now_ms: u64) -> Result<(), SessionError> {
        let Some(ch) = self.chains.get_mut(&e).and_then(|c| c.recv.as_mut()) else { return Ok(()) };
        if u64::from(ch.n) + u64::from(MAX_SKIPPED_KEYS) < u64::from(until) {
            return Err(SessionError::SkipLimit);
        }
        while ch.n < until {
            ch.n += 1;
            let (next, mk) = kdf_scka_ck(&ch.ck, ch.n);
            ch.ck = next;
            self.skipped.insert((e, ch.n), (mk, now_ms));
        }
        Ok(())
    }

    /// `ReceiveKey(pq_epoch, pq_pn, pq_n)` from header fields only (C1).
    pub fn receive_key(&mut self, pq_epoch: u64, pq_pn: u32, pq_n: u32, now_ms: u64) -> Result<K, SessionError> {
        if pq_epoch == 0 || pq_n == 0 {
            return Err(SessionError::Malformed);
        }
        let r_e = pq_epoch - 1;
        if r_e > self.receiving_epoch {
            if r_e >= 1 && self.chains.get(&(r_e - 1)).is_some_and(|c| c.recv.is_some()) {
                // C7: pq_pn counts the sender's epoch r_e − 1
                self.skip(r_e - 1, pq_pn, now_ms)?;
                if let Some(c) = self.chains.get_mut(&(r_e - 1)) {
                    c.recv = None;
                }
            }
            self.receiving_epoch = r_e;
            self.cap_unsealed();
        }
        if let Some((mk, _)) = self.skipped.remove(&(r_e, pq_n)) {
            return Ok(mk);
        }
        let Some(n) = self.chains.get(&r_e).and_then(|c| c.recv.as_ref()).map(|c| c.n) else {
            return Err(SessionError::SkipLimit);
        };
        if pq_n <= n {
            // Q-R10.5: already used and not skipped (a replay): fail at once, derive nothing
            return Err(SessionError::SkipLimit);
        }
        self.skip(r_e, pq_n - 1, now_ms)?;
        let ch = self.chains.get_mut(&r_e).and_then(|c| c.recv.as_mut()).ok_or(SessionError::SkipLimit)?;
        if ch.n != pq_n - 1 {
            // the key for `pq_n` was already used and deleted (a replay)
            return Err(SessionError::SkipLimit);
        }
        ch.n = pq_n;
        let (next, mk) = kdf_scka_ck(&ch.ck, pq_n);
        ch.ck = next;
        ch.last_used_ms = now_ms;
        Ok(mk)
    }

    /// §5.9 with Q-R2: "unsealed" receive chains are those of epochs below `receiving_epoch` that
    /// still have `recv`; at most `PQ_UNSEALED_CHAINS_MAX` are kept, the lowest epochs dropped
    /// first. Runs right after `receiving_epoch` advances.
    fn cap_unsealed(&mut self) {
        let max = hp_wire::consts::PQ_UNSEALED_CHAINS_MAX as usize;
        let re = self.receiving_epoch;
        let unsealed: Vec<u64> = self.chains.iter().filter(|(e, c)| **e < re && c.recv.is_some()).map(|(e, _)| *e).collect();
        if unsealed.len() > max {
            for e in &unsealed[..unsealed.len() - max] {
                if let Some(c) = self.chains.get_mut(e) {
                    c.recv = None;
                }
            }
        }
    }

    /// `ReceivePieces(msg)` after the body opened (C1).
    pub fn receive_pieces(&mut self, msg: &BraidMsg, keyed_epoch: u64, now_ms: u64, tr: &mut dyn Trace) -> Result<(), SessionError> {
        if let Some(k) = self.braid.receive(msg)? {
            // C1: never the epoch whose chain keyed this message
            if k.0 == keyed_epoch {
                return Err(SessionError::Braid("key independence"));
            }
            self.new_epoch_key(&k, now_ms, tr)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::NoTrace;
    use hp_wire::consts::PQ_UNSEALED_CHAINS_MAX;

    /// §5.9, Q-R2: the chain of an epoch stays open when the message that would have sealed it never
    /// came. At most `PQ_UNSEALED_CHAINS_MAX` of them stay, and the lowest epoch goes first.
    #[test]
    fn of_the_chains_that_were_never_sealed_eight_are_kept_and_the_lowest_goes_first() {
        let max = u64::from(PQ_UNSEALED_CHAINS_MAX);
        let mut s = Spqr::init(&K::from_array([7; 32]), true, 0);
        let open = |s: &Spqr| s.chains.iter().filter(|(e, c)| **e < s.receiving_epoch && c.recv.is_some()).map(|(e, _)| *e).collect::<Vec<_>>();
        let mut want = Vec::new();
        for k in 1..=max + 3 {
            for e in [2 * k - 1, 2 * k] {
                s.new_epoch_key(&(e, K::from_array([e as u8; 32])), k, &mut NoTrace).unwrap();
            }
            // of each two epochs only the second is heard: the one two before it is never sealed
            s.receive_key(2 * k + 1, 0, 1, k).unwrap();
            want.push(2 * k - 2);
            let from = want.len().saturating_sub(max as usize);
            assert_eq!(open(&s), want[from..], "after {k}");
        }
        // what is kept still opens a late message, and what went doesn't
        assert!(s.receive_key(want[3] + 1, 0, 9, 99).is_ok());
        assert!(matches!(s.receive_key(want[2] + 1, 0, 9, 99), Err(SessionError::SkipLimit)));
    }
}
