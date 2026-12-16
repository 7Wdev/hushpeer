//! Mailbox choice on the owner side (M5a §5.2, ALGORITHMS §10), pure: the presence rings kept per
//! contact, their merge across own devices, the score, the pick of up to `MAILBOXES_MAX`, the slot
//! plan, and which own device chooses. Asking, answers and the address key set update are the
//! driver's (step 6).
//!
//! ALGORITHMS §10 left these open; orch confirmed them on 2026-12-16, and §10 records them as built
//! (the definitions later versions must reproduce):
//! - **Ring layout.** Bit `i` of `hours`/`unmetered` is the hour `ring_hour − i` (byte `i / 8`,
//!   bit `i % 8`, least significant first); `meets[d]` is the day `ring_hour / 24 − d`.
//! - **Merge** of two devices' rings: aligned to the later `ring_hour`, the hour bits by OR (§5.2)
//!   and the daily counts by the larger of the two (counts cannot be OR'd; the larger is the one
//!   merge that gives the same result in any order and when repeated).
//! - **`internet(c)`**: of the hours `c` was seen, the fraction with an unmetered internet link.
//! - **Cluster** (`overlap`): two contacts whose seen hours share more than half of their union.
//! - **Score** in fixed point (thousandths), so every device and platform computes the same pick;
//!   ties go to the lower `account_id`.

use hp_wire::consts::{DEVICE_ID_LEN, MAILBOXES_MAX, PREKEY_FUTURE_SKEW};
use hp_wire::sync::ContactPresence;

/// Hours in the ring (14 days).
pub const RING_HOURS: u64 = 14 * 24;
/// Days in the encounter ring.
pub const RING_DAYS: u64 = 14;
const RING_BYTES: usize = (RING_HOURS / 8) as usize;

/// ALGORITHMS §10 inputs for one contact account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Presence {
    pub hours: [u8; RING_BYTES],
    pub meets: [u8; RING_DAYS as usize],
    pub unmetered: [u8; RING_BYTES],
    /// The hour since the Unix epoch of bit 0.
    pub ring_hour: u64,
}

fn get_bit(ring: &[u8; RING_BYTES], i: u64) -> bool {
    i < RING_HOURS && ring.get((i / 8) as usize).is_some_and(|b| b >> (i % 8) & 1 == 1)
}

fn set_bit(ring: &mut [u8; RING_BYTES], i: u64) {
    if let Some(b) = ring.get_mut((i / 8) as usize)
        && i < RING_HOURS
    {
        *b |= 1 << (i % 8);
    }
}

/// The ring moved `by` hours later: bit `i` becomes bit `i + by`.
fn shift(ring: &[u8; RING_BYTES], by: u64) -> [u8; RING_BYTES] {
    let mut out = [0u8; RING_BYTES];
    for i in 0..RING_HOURS.saturating_sub(by) {
        if get_bit(ring, i) {
            set_bit(&mut out, i + by);
        }
    }
    out
}

fn ones(ring: &[u8; RING_BYTES]) -> u32 {
    ring.iter().map(|b| b.count_ones()).sum()
}

impl Presence {
    pub fn new(now_hour: u64) -> Self {
        Self { hours: [0; RING_BYTES], meets: [0; RING_DAYS as usize], unmetered: [0; RING_BYTES], ring_hour: now_hour }
    }

    /// Moves the ring to `now_hour`; an earlier hour changes nothing.
    pub fn advance(&mut self, now_hour: u64) {
        if now_hour <= self.ring_hour {
            return;
        }
        let by = now_hour - self.ring_hour;
        self.hours = shift(&self.hours, by);
        self.unmetered = shift(&self.unmetered, by);
        let days = now_hour / 24 - self.ring_hour / 24;
        let mut m = [0u8; RING_DAYS as usize];
        for (d, slot) in m.iter_mut().enumerate() {
            let from = (d as u64).checked_sub(days);
            if let Some(v) = from.and_then(|f| self.meets.get(f as usize)) {
                *slot = *v;
            }
        }
        self.meets = m;
        self.ring_hour = now_hour;
    }

    /// Whether the ring was moved past `now_hour` by more than the allowed clock skew: by a clock
    /// that ran fast, here or on another own device (Stand-in's review of step 5).
    pub fn ahead_of(&self, now_hour: u64) -> bool {
        self.ring_hour > now_hour.saturating_add(PREKEY_FUTURE_SKEW.as_secs().div_ceil(3600))
    }

    /// Brings the ring to the clock's `now_hour`. The driver calls this before it records or scores
    /// (`seen` and `met` take an event's hour, which may be past, so they cannot tell a fast
    /// clock). A ring [`ahead_of`](Self::ahead_of) the clock starts again empty: its bits are
    /// hours that have not come yet, and no hour before its `ring_hour` could be recorded in it.
    pub fn at(&mut self, now_hour: u64) {
        if self.ahead_of(now_hour) {
            *self = Self::new(now_hour);
        }
        self.advance(now_hour);
    }

    /// Any device of the contact answered or was seen in `hour`; `unmetered` when over an
    /// unmetered internet link. An hour outside the ring is ignored.
    pub fn seen(&mut self, hour: u64, unmetered: bool) {
        self.advance(hour);
        if let Some(i) = self.ring_hour.checked_sub(hour) {
            set_bit(&mut self.hours, i);
            if unmetered {
                set_bit(&mut self.unmetered, i);
            }
        }
    }

    /// One encounter (a radio or LAN link) in `hour`; the day's count saturates.
    pub fn met(&mut self, hour: u64) {
        self.advance(hour);
        if let Some(d) = (self.ring_hour / 24).checked_sub(hour / 24)
            && let Some(c) = self.meets.get_mut(d as usize)
        {
            *c = c.saturating_add(1);
        }
    }

    /// Another own device's rings received at `now_hour` (a `ContactPresence` sync op): a ring
    /// [`ahead_of`](Self::ahead_of) the clock is ignored, so one device's fast clock does not
    /// spread to the others; otherwise [`merge`](Self::merge). Returns whether it was merged.
    pub fn merge_received(&mut self, other: &Presence, now_hour: u64) -> bool {
        self.at(now_hour);
        if other.ahead_of(now_hour) {
            return false;
        }
        self.merge(other);
        true
    }

    /// Merges another device's rings for the same contact: commutative, associative, idempotent.
    pub fn merge(&mut self, other: &Presence) {
        let mut o = other.clone();
        if o.ring_hour > self.ring_hour {
            self.advance(o.ring_hour);
        } else {
            o.advance(self.ring_hour);
        }
        for (a, b) in self.hours.iter_mut().zip(o.hours) {
            *a |= b;
        }
        for (a, b) in self.unmetered.iter_mut().zip(o.unmetered) {
            *a |= b;
        }
        for (a, b) in self.meets.iter_mut().zip(o.meets) {
            *a = (*a).max(b);
        }
    }

    /// `uptime(c)` in thousandths.
    pub fn uptime(&self) -> i64 {
        i64::from(ones(&self.hours)) * 1000 / RING_HOURS as i64
    }

    /// `meet(c) = min(1, encounters / 14)` in thousandths.
    pub fn meet(&self) -> i64 {
        let n: i64 = self.meets.iter().map(|&c| i64::from(c)).sum();
        (n * 1000 / RING_DAYS as i64).min(1000)
    }

    /// `internet(c)` in thousandths.
    pub fn internet(&self) -> i64 {
        let seen = i64::from(ones(&self.hours));
        if seen == 0 {
            return 0;
        }
        let both: i64 = self.hours.iter().zip(self.unmetered).map(|(h, u)| i64::from((h & u).count_ones())).sum();
        both * 1000 / seen
    }

    /// Same encounter cluster: the seen hours, aligned, share more than half of their union.
    pub fn same_cluster(&self, other: &Presence) -> bool {
        let (mut a, mut b) = (self.clone(), other.clone());
        let at = a.ring_hour.max(b.ring_hour);
        a.advance(at);
        b.advance(at);
        let and: u32 = a.hours.iter().zip(b.hours).map(|(x, y)| (x & y).count_ones()).sum();
        let or: u32 = a.hours.iter().zip(b.hours).map(|(x, y)| (x | y).count_ones()).sum();
        or > 0 && 2 * and > or
    }
}

impl Presence {
    /// From a `ContactPresence` sync op (its `account_id` is the key).
    pub fn from_wire(p: &ContactPresence) -> Self {
        Self { hours: p.hours, meets: p.meets, unmetered: p.unmetered, ring_hour: p.ring_hour }
    }

    pub fn to_wire(&self, account_id: [u8; 32]) -> ContactPresence {
        ContactPresence { account_id, hours: self.hours, meets: self.meets, unmetered: self.unmetered, ring_hour: self.ring_hour }
    }
}

/// A contact that may be chosen: not excluded, not blocked, not provisional, and not `full` (or
/// silent for 72 h) today. The caller filters; [`choose`] only ranks.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub account_id: [u8; 32],
    pub presence: Presence,
}

/// `score(c)` in millionths: `0.5·uptime + 0.3·meet + 0.2·internet − 0.3·overlap`.
pub fn score(c: &Presence, chosen: &[&Presence]) -> i64 {
    let overlap = if chosen.iter().any(|p| p.same_cluster(c)) { 1000 } else { 0 };
    500 * c.uptime() + 300 * c.meet() + 200 * c.internet() - 300 * overlap
}

/// The pick, best first: greedily the highest score given those already chosen (the overlap term
/// depends on them), up to `MAILBOXES_MAX`; ties to the lower `account_id`.
pub fn choose(candidates: &[Candidate]) -> Vec<[u8; 32]> {
    let mut left: Vec<&Candidate> = candidates.iter().collect();
    left.sort_by_key(|c| c.account_id);
    left.dedup_by_key(|c| c.account_id);
    let mut chosen: Vec<&Candidate> = Vec::new();
    while chosen.len() < MAILBOXES_MAX as usize && !left.is_empty() {
        let ps: Vec<&Presence> = chosen.iter().map(|c| &c.presence).collect();
        let mut best = 0;
        let mut best_score = i64::MIN;
        for (i, c) in left.iter().enumerate() {
            let s = score(&c.presence, &ps);
            if s > best_score {
                best = i;
                best_score = s;
            }
        }
        chosen.push(left.remove(best));
    }
    chosen.into_iter().map(|c| c.account_id).collect()
}

/// What to send after a pick: a `MailboxAsk` per new contact (with its slot) and a
/// `MailboxRelease` per dropped slot. A kept mailbox keeps its slot, so its key and tags do not
/// change; new ones take the free slots, lowest first.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SlotPlan {
    pub ask: Vec<(u8, [u8; 32])>,
    pub release: Vec<(u8, [u8; 32])>,
}

/// `current` holds `(slot, account_id)` of today's asked and active mailboxes; `picked` is
/// [`choose`]'s result. A released slot is free at once: its key moves to the held keys and is
/// listened on there (§5.2, `account::apply_mailbox_plan`), so a new mailbox can take it in the
/// same plan.
pub fn plan(current: &[(u8, [u8; 32])], picked: &[[u8; 32]]) -> SlotPlan {
    let mut p = SlotPlan::default();
    let mut used = [false; MAILBOXES_MAX as usize];
    for &(slot, id) in current {
        if picked.contains(&id) {
            if let Some(u) = used.get_mut(usize::from(slot)) {
                *u = true;
            }
        } else {
            p.release.push((slot, id));
        }
    }
    let mut free = (0..MAILBOXES_MAX as u8).filter(|s| !used.get(usize::from(*s)).copied().unwrap_or(true));
    for id in picked {
        if current.iter().any(|(_, c)| c == id) {
            continue;
        }
        if let Some(s) = free.next() {
            p.ask.push((s, *id));
        }
    }
    p.release.sort();
    p
}

/// Which own device runs the daily choice: the lowest `device_id` among those that saw the
/// account's newest sync op in the last 24 h (§5.2). `seen` holds `(device_id, ms it last saw the
/// newest op)`.
pub fn chooser(seen: &[([u8; DEVICE_ID_LEN], u64)], now_ms: u64) -> Option<[u8; DEVICE_ID_LEN]> {
    seen.iter().filter(|(_, at)| now_ms.saturating_sub(*at) <= 24 * 3_600_000).map(|(d, _)| *d).min()
}
