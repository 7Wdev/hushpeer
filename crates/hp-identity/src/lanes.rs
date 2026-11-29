//! Request handling on reusable links (D13; M1a spec §7): tokens, access word, classification,
//! eviction, flood detection. Pure logic driven by `now_ms`.

use std::collections::HashSet;

use hp_crypto::labels::INVITE_ACCESS;
use hp_crypto::{derive_key, keyed_hash, SecretBytes};
use hp_wire::consts::{
    ACCESS_WORD_MAX, FLOOD_THRESHOLD_COUNT, FLOOD_THRESHOLD_FACTOR, INTRO_TOKENS, INTRO_TOKEN_LEN, PROTECTED_MODE_QUIET,
    PROTECTED_MODE_WORK_INCREASE, REQUEST_WORK_BASE, REQUEST_WORK_MAX,
};
use hp_wire::RequestBody;
use rand_core::CryptoRng;
use subtle::ConstantTimeEq;
use unicode_normalization::UnicodeNormalization;

use crate::error::{IdentityError, Result};

pub type Token = [u8; INTRO_TOKEN_LEN];

/// `keyed_hash(intro_key_C, "intro" ‖ requester_id ‖ inviter_id)[0..16]` (HLD §5.3 item 2).
pub fn token(intro_key: &SecretBytes<32>, requester_id: &[u8; 32], inviter_id: &[u8; 32]) -> Token {
    let mut m = Vec::with_capacity(5 + 64);
    m.extend_from_slice(hp_crypto::labels::external::INTRO);
    m.extend_from_slice(requester_id);
    m.extend_from_slice(inviter_id);
    let h = keyed_hash(intro_key, &m);
    let mut t = [0u8; INTRO_TOKEN_LEN];
    t.copy_from_slice(&h[..INTRO_TOKEN_LEN]);
    t
}

/// The requester's 48 tokens (M1a §7.2): eligible contacts' intro keys (a random 48 if more),
/// random padding, uniform shuffle.
pub fn make_tokens(eligible_intro_keys: &[&SecretBytes<32>], requester_id: &[u8; 32], inviter_id: &[u8; 32], rng: &mut dyn CryptoRng) -> Vec<Token> {
    let n = INTRO_TOKENS as usize;
    let mut idx: Vec<usize> = (0..eligible_intro_keys.len()).collect();
    // partial Fisher–Yates: the first min(n, len) entries are a uniform random subset
    let take = idx.len().min(n);
    for i in 0..take {
        let j = i + uniform(rng, (idx.len() - i) as u64) as usize;
        idx.swap(i, j);
    }
    let mut out: Vec<Token> = idx[..take].iter().map(|&i| token(eligible_intro_keys[i], requester_id, inviter_id)).collect();
    while out.len() < n {
        let mut t = [0u8; INTRO_TOKEN_LEN];
        rng.fill_bytes(&mut t);
        out.push(t);
    }
    for i in (1..n).rev() {
        let j = uniform(rng, i as u64 + 1) as usize;
        out.swap(i, j);
    }
    out
}

/// Uniform integer in `0..n` by rejection (no modulo bias).
fn uniform(rng: &mut dyn CryptoRng, n: u64) -> u64 {
    if n <= 1 {
        return 0;
    }
    let zone = u64::MAX - (u64::MAX % n);
    loop {
        let mut b = [0u8; 8];
        rng.fill_bytes(&mut b);
        let v = u64::from_be_bytes(b);
        if v < zone {
            return v % n;
        }
    }
}

/// The inviter's matcher: the expected token of every own contact's intro key (newest and, inside
/// its listening period, previous), with the contact each belongs to.
pub struct TokenMatcher {
    expected: Vec<(Token, [u8; 32])>,
    set: HashSet<Token>,
}

impl TokenMatcher {
    pub fn new(contact_intro_keys: &[([u8; 32], &SecretBytes<32>)], requester_id: &[u8; 32], inviter_id: &[u8; 32]) -> Self {
        let expected: Vec<(Token, [u8; 32])> = contact_intro_keys.iter().map(|(c, k)| (token(k, requester_id, inviter_id), *c)).collect();
        let set = expected.iter().map(|(t, _)| *t).collect();
        Self { expected, set }
    }

    /// The mutual contacts proved by `tokens` (empty: no match).
    pub fn matches(&self, tokens: &[Token]) -> Vec<[u8; 32]> {
        let mut out = Vec::new();
        for t in tokens {
            if self.set.contains(t) {
                for (e, c) in &self.expected {
                    if e == t && !out.contains(c) {
                        out.push(*c);
                    }
                }
            }
        }
        out
    }
}

/// Normalised access word (NFKC, trimmed, 1..=32 bytes, M1a §7.1).
pub fn normalise_access_word(word: &str) -> Result<String> {
    let n: String = word.nfkc().collect::<String>().trim().to_string();
    if n.is_empty() || n.len() > ACCESS_WORD_MAX {
        return Err(IdentityError::InvalidInput("access word"));
    }
    Ok(n)
}

/// `access_key = derive_key::<32>(INVITE_ACCESS, seed ‖ u8(len(word)) ‖ word)`.
pub fn access_key(seed: &SecretBytes<32>, word: &str) -> Result<SecretBytes<32>> {
    let w = normalise_access_word(word)?;
    let mut m = Vec::with_capacity(33 + w.len());
    m.extend_from_slice(seed.expose_secret());
    m.push(w.len() as u8);
    m.extend_from_slice(w.as_bytes());
    Ok(derive_key(&INVITE_ACCESS, &m))
}

/// `access_mac = keyed_hash(access_key, requester_id)`.
pub fn access_mac(access_key: &SecretBytes<32>, requester_id: &[u8; 32]) -> [u8; 32] {
    keyed_hash(access_key, requester_id)
}

/// Request lane (HLD §5.3 item 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    Known = 1,
    Others = 2,
}

/// Classification of M1a §7.1 (blocked accounts are dropped before this is called).
pub fn classify(body: &RequestBody, access_key: Option<&SecretBytes<32>>, matcher: &TokenMatcher) -> (Lane, Vec<[u8; 32]>) {
    if let (Some(k), Some(mac)) = (access_key, &body.access_mac)
        && bool::from(access_mac(k, &body.requester_id).ct_eq(mac))
    {
        return (Lane::Known, vec![]);
    }
    let m = matcher.matches(&body.tokens);
    if m.is_empty() { (Lane::Others, m) } else { (Lane::Known, m) }
}

/// Eviction in *Others* (§7.3): may `new` (work, arrival) displace the lowest stored entry?
pub fn displaces(new: (u8, u64), lowest_stored: (u8, u64)) -> bool {
    new > lowest_stored
}

/// The minimum work level accepted now: the lowest `min_work` advertised in the last 24 h (§7.3).
pub fn work_floor(min_work: u8, min_work_prev: u8, changed_ms: u64, now_ms: u64) -> u8 {
    if changed_ms != 0 && now_ms < changed_ms.saturating_add(24 * 3_600_000) { min_work.min(min_work_prev) } else { min_work }
}

/// Requester escalation (§7.5): the level of the next send.
pub fn next_work_level(current: u8, acked: bool, last_sent_ms: u64, now_ms: u64) -> Option<u8> {
    if acked || now_ms < last_sent_ms.saturating_add(hp_wire::consts::REQUEST_RETRY_ESCALATE.as_millis() as u64) {
        return None;
    }
    Some(current.saturating_add(hp_wire::consts::REQUEST_RETRY_ESCALATE_STEP).min(REQUEST_WORK_MAX))
}

const HOUR_MS: u64 = 3_600_000;
const RING: usize = 168;

/// Per-link flood detector (ALGORITHMS §14; M1a §7.6, Q1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FloodState {
    /// Hourly *Others* admissions; `ring[ring_hour % 168]` is the newest bucket.
    pub ring: [u32; RING],
    /// Absolute hour index of the newest bucket.
    pub ring_hour: u64,
    pub protected: bool,
    pub quiet_hours: u32,
}

/// What the detector asks the caller to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FloodEvent {
    None,
    /// Enter protected mode: `min_work` = base + 3, rebuild the bundle, emit `InviteFlood`.
    EnterProtected,
    /// Leave protected mode: `min_work` = base, rebuild the bundle.
    LeaveProtected,
}

impl FloodState {
    pub fn new(now_ms: u64) -> Self {
        Self { ring: [0; RING], ring_hour: now_ms / HOUR_MS, protected: false, quiet_hours: 0 }
    }

    pub fn protected_min_work() -> u8 {
        (REQUEST_WORK_BASE + PROTECTED_MODE_WORK_INCREASE).min(REQUEST_WORK_MAX)
    }

    fn bucket(&self, age: u64) -> u32 {
        // age 0 = newest hour
        self.ring[((self.ring_hour + RING as u64 - age) % RING as u64) as usize]
    }

    fn last24(&self) -> u32 {
        (0..24).map(|a| self.bucket(a)).sum()
    }

    /// `max(20, 5 · mean daily count of the previous 6 days)`, integer.
    pub fn trigger(&self) -> u32 {
        let older: u32 = (24..RING as u64).map(|a| self.bucket(a)).sum();
        (FLOOD_THRESHOLD_FACTOR * older / 6).max(FLOOD_THRESHOLD_COUNT)
    }

    /// Moves the ring to `now_ms`, zeroing skipped buckets and judging each completed hour for
    /// the quiet rule. Returns `LeaveProtected` if 72 consecutive quiet hours were reached.
    fn advance(&mut self, now_ms: u64) -> FloodEvent {
        let h = now_ms / HOUR_MS;
        let mut ev = FloodEvent::None;
        if h > self.ring_hour.saturating_add(2 * RING as u64) {
            // More than two weeks without traffic: every bucket is zero and every judged hour
            // was quiet, so protected mode has ended.
            if self.protected {
                self.protected = false;
                ev = FloodEvent::LeaveProtected;
            }
            self.ring = [0; RING];
            self.ring_hour = h;
            self.quiet_hours = 0;
            return ev;
        }
        while self.ring_hour < h {
            // judge the hour that just ended
            if self.protected {
                if self.last24() < self.trigger() / 2 {
                    self.quiet_hours += 1;
                } else {
                    self.quiet_hours = 0;
                }
                if self.quiet_hours >= (PROTECTED_MODE_QUIET.as_secs() / 3600) as u32 {
                    self.protected = false;
                    self.quiet_hours = 0;
                    ev = FloodEvent::LeaveProtected;
                }
            }
            self.ring_hour += 1;
            let i = (self.ring_hour % RING as u64) as usize;
            self.ring[i] = 0;
        }
        ev
    }

    /// One *Others* admission at `now_ms`.
    pub fn admit(&mut self, now_ms: u64) -> FloodEvent {
        let ev = self.advance(now_ms);
        let i = (self.ring_hour % RING as u64) as usize;
        self.ring[i] = self.ring[i].saturating_add(1);
        if !self.protected && self.last24() > self.trigger() {
            self.protected = true;
            self.quiet_hours = 0;
            return FloodEvent::EnterProtected;
        }
        ev
    }

    /// Time passing with no admission.
    pub fn tick(&mut self, now_ms: u64) -> FloodEvent {
        let ev = self.advance(now_ms);
        if !self.protected && self.last24() > self.trigger() {
            self.protected = true;
            return FloodEvent::EnterProtected;
        }
        ev
    }

    pub fn ring_bytes(&self) -> Vec<u8> {
        self.ring.iter().flat_map(|c| c.to_be_bytes()).collect()
    }

    pub fn from_parts(ring_bytes: &[u8], ring_hour: u64, protected: bool, quiet_hours: u32) -> Option<Self> {
        if ring_bytes.len() != RING * 4 {
            return None;
        }
        let mut ring = [0u32; RING];
        let (chunks, _) = ring_bytes.as_chunks::<4>();
        for (r, c) in ring.iter_mut().zip(chunks) {
            *r = u32::from_be_bytes(*c);
        }
        Some(Self { ring, ring_hour, protected, quiet_hours })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hp_crypto::test_rng::TestRng;

    const H: u64 = HOUR_MS;

    #[test]
    fn flood_enters_at_21_on_a_quiet_link_and_leaves_after_72_quiet_hours() {
        let t0 = 1000 * H;
        let mut f = FloodState::new(t0);
        for i in 0..20 {
            assert_eq!(f.admit(t0 + i * 60_000), FloodEvent::None);
        }
        assert_eq!(f.admit(t0 + 21 * 60_000), FloodEvent::EnterProtected, "21st in 24 h");
        assert!(f.protected);
        // traffic continues for a day: stays protected
        for i in 0..24 {
            assert_eq!(f.admit(t0 + i * H + 30 * 60_000), FloodEvent::None);
        }
        // quiet from hour 24: the last-24 count must first fall below trigger/2 = 10
        let mut left_at = None;
        for h in 25..200 {
            if f.tick(t0 + h * H) == FloodEvent::LeaveProtected {
                left_at = Some(h);
                break;
            }
        }
        let left_at = left_at.expect("left protected mode");
        // the last admissions were at hour 23; last24 < 10 from hour ~38; then 72 quiet hours
        assert!((100..=115).contains(&left_at), "left at hour {left_at}");
        assert!(!f.protected);
    }

    #[test]
    fn busy_link_needs_five_times_its_mean() {
        let t0 = 2000 * H;
        let mut f = FloodState::new(t0);
        // history: 100 requests a day on relative hours 0..143 (six days), none in the last 24 h
        let base = t0 / H;
        for r in 0..144u64 {
            f.ring[((base + r) % 168) as usize] = if r % 24 < 4 { 5 } else { 4 };
        }
        f.ring_hour = base + 167;
        let t = (base + 167) * H;
        assert_eq!((0..144u64).map(|r| f.ring[((base + r) % 168) as usize]).sum::<u32>(), 600);
        assert_eq!(f.trigger(), 500);
        let mut entered = None;
        for i in 0..600 {
            if f.admit(t + i * 100) == FloodEvent::EnterProtected {
                entered = Some(i + 1);
                break;
            }
        }
        assert_eq!(entered, Some(501));
    }

    #[test]
    fn tokens_match_only_mutual_contacts() {
        let mut rng = TestRng::seeded(3);
        let req = [1u8; 32];
        let inv = [2u8; 32];
        let keys: Vec<SecretBytes<32>> = (0..60).map(|_| SecretBytes::random(&mut rng)).collect();
        let refs: Vec<&SecretBytes<32>> = keys.iter().collect();
        let tokens = make_tokens(&refs[..3], &req, &inv, &mut rng);
        assert_eq!(tokens.len(), 48);
        let c = |i: u8| [i; 32];
        let matcher = TokenMatcher::new(&[(c(10), &keys[1]), (c(11), &keys[50])], &req, &inv);
        assert_eq!(matcher.matches(&tokens), vec![c(10)]);
        // more eligible contacts than 48: still 48 tokens
        assert_eq!(make_tokens(&refs, &req, &inv, &mut rng).len(), 48);
        // a token for another inviter does not match
        let other = make_tokens(&refs[..3], &req, &[3u8; 32], &mut rng);
        assert!(matcher.matches(&other).is_empty());
    }

    #[test]
    fn strangers_never_match() {
        // brief item 6: 10 000 random token sets against 500 contacts
        let mut rng = TestRng::seeded(4);
        let keys: Vec<SecretBytes<32>> = (0..500).map(|_| SecretBytes::random(&mut rng)).collect();
        let ids: Vec<[u8; 32]> = (0..500u32).map(|i| { let mut a = [0u8; 32]; a[..4].copy_from_slice(&i.to_be_bytes()); a }).collect();
        let pairs: Vec<([u8; 32], &SecretBytes<32>)> = ids.iter().copied().zip(keys.iter()).collect();
        let matcher = TokenMatcher::new(&pairs, &[7u8; 32], &[8u8; 32]);
        for _ in 0..10_000 {
            let tokens = make_tokens(&[], &[7u8; 32], &[8u8; 32], &mut rng);
            assert!(matcher.matches(&tokens).is_empty());
        }
    }

    #[test]
    fn access_word_and_escalation() {
        let seed = SecretBytes::from_array([5u8; 32]);
        let k1 = access_key(&seed, "  ｓｅｓａｍｅ ").unwrap();
        let k2 = access_key(&seed, "sesame").unwrap();
        assert_eq!(k1.expose_secret(), k2.expose_secret());
        assert!(access_key(&seed, "   ").is_err());
        assert!(access_key(&seed, &"x".repeat(33)).is_err());
        let six_h = 6 * H;
        assert_eq!(next_work_level(5, false, 0, six_h - 1), None);
        assert_eq!(next_work_level(5, false, 0, six_h), Some(6));
        assert_eq!(next_work_level(12, false, 0, six_h), Some(12));
        assert_eq!(next_work_level(5, true, 0, six_h), None);
        assert_eq!(work_floor(8, 5, 1000, 1000 + 23 * H), 5);
        assert_eq!(work_floor(8, 5, 1000, 1000 + 24 * H), 8);
        assert!(displaces((6, 0), (5, 10)) && displaces((5, 11), (5, 10)) && !displaces((5, 9), (5, 10)));
    }
}
