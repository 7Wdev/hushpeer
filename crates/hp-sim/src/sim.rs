//! The simulation engine (spec §12): the ported model and setup, real `hp-session` devices,
//! `hp-route` routers, sealed simulated links, the internet oracle, metrics and the wire tap.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use hp_crypto::labels::{SIM_KEY, SIM_LINK, SIM_RNG};
use hp_crypto::{ack_tag, derive_key, postage_mint, tag, CounterAead, CoverKey, SecretBytes, TagKind, XWingSecretKey, XwhSecretKey};
use hp_route::{commit_of, drawn_expiry_ms, Case, CopyBack, Input, LinkId, MailboxDuty, Output, RouteEvent, RouteParams, Router, TagSource};
use hp_route::store::StoreKind;
use hp_wire::consts::{BUNDLE_MAX_LIFETIME_MAILBOX, MAILBOX_HOLD_EPOCHS, MBOX_EXPIRY_JITTER, MBOX_HANDOVER_SKIP, TAG_LISTEN_EPOCHS};
use hp_session::testkit::Drbg;
use hp_session::{Device, Event, Known};
use hp_wire::consts::HEARD_SATURATION;
use hp_wire::route::RoutePart;
use hp_wire::session::{ctype, ContentObject};
use hp_wire::{Bundle, BundleFields, BundleKind, Frame, FrameSize, Payload};
use rand_core::Rng;

use crate::model::{self, Setup, Trace, STEP_S, T0_S};

/// Bluetooth budget per step and direction (decision 3): 50 kB/s × 10 s.
pub const SIM_BT_BYTES_PER_STEP: u64 = 500_000;
/// Bluetooth throughput, bytes per second.
pub const SIM_BT_RATE: u64 = 50_000;
/// Minimum postage in the sim (spec Q6).
pub const SIM_MIN_POSTAGE: u8 = 8;
/// A tag epoch (`TAG_EPOCH`), ms.
const DAY_MS: u64 = 86_400_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkMode {
    /// Gated: 500 kB per step per device and direction, shared by its links in pair order (C5).
    BtDevice,
    /// The same budget per link (reported beside it, C5).
    BtLink,
    /// No budget, M frames.
    Unlimited,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AckRule {
    /// Contact step 2 (answer B).
    Production,
    /// The spike's gossip: whole ack sets exchanged at every contact, unverified (comparison).
    Gossip,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub seed: u64,
    pub roam: f64,
    pub online: f64,
    pub mode: LinkMode,
    pub acks: AckRule,
    /// Clock offsets uniform within ±this (check 5); 0 = synchronised.
    pub clock_skew_ms: u64,
    /// Devices, area side, steps and messages (A1: 200, 2000 m, 4320, 400).
    pub devices: usize,
    pub area: f64,
    pub steps: usize,
    pub msgs: usize,
    pub gen_until: usize,
    pub wire_tap: bool,
    /// Relay quota override (checks 3, 4, 7); `None` = production.
    pub relay_quota: Option<u64>,
    /// Diagnostic: re-learn standing neighbours at each sketch rotation (off = production).
    pub relearn_standing: bool,
    /// E4 diagnostics (off = production): usefulness `b ≤ 2`, re-evaluation every 10 s, no mix
    /// delay, focus without the `received_from` skip.
    pub diag_useful3: bool,
    pub diag_reeval10: bool,
    pub diag_no_mix: bool,
    pub diag_focus_back: bool,
    pub diag_no_account_filter: bool,
    /// F2 diagnostics: (5) the spike's sketch, (6) exact summary, (7) keep the last copy.
    pub diag_tbf: bool,
    pub diag_exact: bool,
    pub diag_keep_last: bool,
    /// Check 4: synthetic symbol bundles emitted per step (by random nodes).
    pub symbols_per_step: usize,
    /// F3: case G costs a spray token.
    pub g_costs_token: bool,
    /// M4 C2 deferred delete (production on); off for the before/after comparison.
    pub deferred_delete: bool,
    pub dd_restore_on_down: bool,
    /// M5a: pulls limited by the peer's bucket (production on); bundles that stay with their holder after L and F
    /// (production on), and after which of them a copy comes back when the link ends too early (production: L).
    pub pull_paced: bool,
    /// M5a: contact step 4 waits for the peer's first summary on a new link (production on).
    pub first_summary: bool,
    /// M5a: a stranger's summary counts for own bundles as for relayed ones, and filters fill their
    /// frame (production on).
    pub alike: bool,
    pub stays: bool,
    pub copy_back: CopyBack,
    /// Check-6 diagnostics: focus margin (production 0) and focus only at recency 0.
    pub diag_focus_margin: usize,
    pub diag_focus_fresh: bool,
    /// A1 bisect: M3 router changes switched off (bits: 1 d′, 2 f, 4 h, 8 e re-queue).
    pub m3_off: u8,
    pub m3_h_m_only: bool,
    /// Check-6 diagnostics (d) focus on the device tag only, (g) no revisits.
    pub diag_focus_dev_only: bool,
    pub diag_no_revisit: bool,
    /// G2 (h): the sketch's saturation guard, percent (production since M5a); `None`: off.
    pub sketch_guard_pct: Option<u32>,
    /// M5a §9.2 M9: senders build as M5a §5.3 says (slots 1–3 hold the tags of up to 3 of the
    /// recipient's mailboxes, the first of each of the last day it lists; a 30-day lifetime less the
    /// expiry jitter), and the run measures what a mailbox can guess of the sender ([`M9`]).
    pub m5a: bool,
    /// M6 draft, diagnostics: what real Bluetooth allows of the contact trace (off = every pair in range).
    pub radio: Option<model::Radio>,
}

impl Config {
    /// M5a §9.2 M9: `devices` accounts (one device each) with up to 5 mailboxes among their
    /// friends, the A1 mobility model (community meetings and roaming, Bluetooth budgets), no
    /// device online, `days` of sim time and `msgs_per_day` messages a day, made over all but the
    /// last day (so the last ones can still move). The wire tap is off (time).
    pub fn m9(seed: u64, devices: usize, days: usize, msgs_per_day: usize) -> Self {
        let mut c = Self::a1(seed, 0.05, 0.0, LinkMode::BtDevice, AckRule::Production);
        let k = (devices as f64 / model::N as f64).sqrt();
        c.devices = devices;
        c.area = model::AREA * k;
        c.steps = days * (DAY_MS / 1000 / STEP_S) as usize;
        c.gen_until = if days > 1 { c.steps - (DAY_MS / 1000 / STEP_S) as usize } else { c.steps };
        c.msgs = msgs_per_day * days.saturating_sub(1).max(1);
        c.wire_tap = false;
        c.m5a = true;
        c
    }

    pub fn a1(seed: u64, roam: f64, online: f64, mode: LinkMode, acks: AckRule) -> Self {
        Self { pull_paced: true, first_summary: true, alike: true, stays: true, copy_back: CopyBack::L, seed, roam, online, mode, acks, clock_skew_ms: 0, devices: model::N, area: model::AREA, steps: model::STEPS, msgs: model::MSGS, gen_until: model::GEN_UNTIL, wire_tap: true, relay_quota: None, relearn_standing: false, diag_useful3: false, diag_reeval10: false, diag_no_mix: false, diag_focus_back: false, diag_no_account_filter: false, diag_tbf: false, diag_exact: false, diag_keep_last: true, symbols_per_step: 0, g_costs_token: true, diag_focus_margin: 0, diag_focus_fresh: false, diag_focus_dev_only: false, diag_no_revisit: true, sketch_guard_pct: Some(u32::from(HEARD_SATURATION)), m5a: false, radio: None, m3_off: 0, m3_h_m_only: true, deferred_delete: true, dd_restore_on_down: false }
    }
}

/// Results (spec §12.9).
#[derive(Clone, Debug, Default)]
pub struct Metrics {
    pub msgs: usize,
    pub delivered: usize,
    pub delays_min: Vec<f64>,
    pub tx_by_case: BTreeMap<String, u64>,
    pub tx_total: u64,
    pub false_handovers: u64,
    pub contacts: u64,
    pub contact_bytes: Vec<u64>,
    pub bytes_by_type: BTreeMap<String, u64>,
    pub interest_bytes: (u64, u64, u64),
    pub sketch_bytes: (u64, u64, u64),
    pub max_fill_pct: f64,
    pub quota_violations: u64,
    pub hops_used: BTreeMap<u8, u64>,
    pub probes: u64,
    pub dead_ends: u64,
    pub token_refusals: u64,
    pub ack_requests: u64,
    pub acks_verified: u64,
    pub tap_hits: Vec<String>,
    pub per_msg: Vec<(u32, u32)>,
    pub chunk_tx: u64,
    /// Diagnostics of undelivered messages at the end: (messages, held by any node, held by one
    /// of its chosen mailboxes, total holders).
    pub undelivered_diag: (u64, u64, u64, u64),
    /// E3: acks posted to the oracle's ack board, commit lookups, and purges they caused.
    pub board_posts: u64,
    pub board_lookups: u64,
    pub board_hits: u64,
    /// E1: secrets pushed.
    pub acks_pushed: u64,
    /// Mean fill of the heard sketch's current bucket at the end of each hour, percent.
    pub sketch_fill: (f64, u64),
    /// M4 C2: peak over nodes and hourly samples of held bundles, of held + parked (deferred
    /// delete), and the peak number parked on one node.
    pub peak_held: usize,
    pub peak_held_parked: usize,
    pub peak_parked: usize,
    /// M5a: bundles in each node's own and relay stores at the hourly samples: their sum, how many
    /// of them had no copy left, the samples, and the most on one node (all, without a copy).
    pub store_sum: u64,
    pub store_given_sum: u64,
    pub store_samples: u64,
    pub store_max: usize,
    pub store_given_max: usize,
    /// Check 4: evictions of message and symbol bundles, and message evictions while the node
    /// held a symbol bundle (must be 0).
    pub evicted_msgs: u64,
    pub evicted_symbols: u64,
    pub evict_violations: u64,
    /// Check-6 focus diagnostics: F transfers; of them, to a device that held the bundle before
    /// (revisit), straight back to the device it came from, to one of the message's chosen
    /// mailboxes, to any of the recipient's mailboxes; F transfers per bundle; F transfers that
    /// left the copy with 0 hops.
    pub f_total: u64,
    pub f_revisit: u64,
    pub f_back: u64,
    pub f_to_chosen_mb: u64,
    pub f_to_any_mb: u64,
    pub f_per_bundle: HashMap<[u8; 16], u32>,
    pub f_hops_zero: u64,
    /// F moves by community: (sender in the recipient's home community, receiver in it) → count.
    pub f_community: BTreeMap<(bool, bool), u64>,
    /// F moves by (own recency a, peer recency b).
    pub f_ab: BTreeMap<(u8, u8), u64>,
    /// F moves by the tag slot that gave the peer's recency (0 device, 1–3 mailbox).
    pub f_slot: BTreeMap<u8, u64>,
    /// F moves whose receiver / sender really met the recipient or one of the message's chosen
    /// mailboxes within the last hour (ground truth from the trace).
    pub f_peer_met: u64,
    pub f_self_met: u64,
    /// F moves by the receiver's heard-sketch fill (current and previous bucket, the larger),
    /// in 10 % bands, split by ground truth (receiver met the target in the last hour or not).
    pub f_fill: BTreeMap<(u32, bool), u64>,
    /// M5a §9.2 M9 (with `Config::m5a`).
    pub m9: M9,
}

/// Measured for orch (issue #1, 8205451265): how `hops_left` counts down from its start value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirstHop {
    /// Until 2026-12-30: one off at every hand-over, so the author sends 31 and nobody else does.
    Counts,
    /// The author sends the start value. Whoever else hands on a bundle that still has it takes one
    /// off in one case of so many. Production since 2026-12-30, 1 in 16.
    Relays(u8),
    /// The same for the author too, as for any other holder.
    All(u8),
}

/// The rules compared in one run: how the first step down goes, and from how many values the author
/// draws its start.
pub const HOP_RULES: [(&str, FirstHop, u8); 10] = [
    ("one off each time", FirstHop::Counts, 1),
    ("relays 1 in 4", FirstHop::Relays(4), 1),
    ("relays 1 in 8", FirstHop::Relays(8), 1),
    ("relays 1 in 16", FirstHop::Relays(16), 1),
    ("author too, 1 in 4", FirstHop::All(4), 1),
    ("author too, 1 in 8", FirstHop::All(8), 1),
    ("author too, 1 in 16", FirstHop::All(16), 1),
    ("start drawn from 8", FirstHop::Counts, 8),
    ("start drawn from 16", FirstHop::Counts, 16),
    ("start drawn from 16, seen by all", FirstHop::All(8), 16),
];

impl M9 {
    /// For each rule the best guesser by `hops_left`.
    pub fn rule_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (who, cells) in [("chosen mailboxes", &self.rules_mailbox), ("any other device", &self.rules_any)] {
            out.push(format!("  what hops_left says at {who}:"));
            for (v, (name, ..)) in HOP_RULES.iter().enumerate() {
                let m: BTreeMap<u8, (u64, u64)> = cells.iter().filter(|(k, _)| k.0 == v).map(|(k, c)| (k.1, *c)).collect();
                let (n, ok) = m.values().fold((0, 0), |a, c| (a.0 + c.0, a.1 + c.1));
                let base = 100.0 * ok as f64 / n as f64;
                let best: Vec<String> = [10, 50, 90].iter().map(|r| {
                    let (_, g, hit) = Self::best(&m, *r);
                    format!("{:6.2} % ({:.2}x) at {:>5.1} %", 100.0 * hit as f64 / g as f64, 100.0 * hit as f64 / g as f64 / base, 100.0 * hit as f64 / ok as f64)
                }).collect();
                let cells: Vec<String> = m.iter().rev().take(5).map(|(k, c)| format!("{k}: {}/{}", c.1, c.0)).collect();
                out.push(format!("    {name:<34} base {base:5.2} %; precision, times the base, at recall: {}; at most {} off; {}", best.join(", "), self.rules_used[v], cells.join("  ")));
            }
        }
        out
    }
    /// The guesser that names the peer for the values which say the most, in their order, until it has
    /// found at least `recall_pct` of the first-hand receipts: (the values, guesses, correct).
    pub fn best(cells: &BTreeMap<u8, (u64, u64)>, recall_pct: u64) -> (Vec<u8>, u64, u64) {
        let all: u64 = cells.values().map(|c| c.1).sum();
        let mut v: Vec<(u8, u64, u64)> = cells.iter().map(|(k, c)| (*k, c.0, c.1)).collect();
        v.sort_by(|a, b| (b.2 * a.1).cmp(&(a.2 * b.1)).then(a.0.cmp(&b.0)));
        let (mut k, mut n, mut ok) = (Vec::new(), 0, 0);
        for c in v {
            if ok * 100 >= all * recall_pct && !k.is_empty() {
                break;
            }
            k.push(c.0);
            n += c.1;
            ok += c.2;
        }
        (k, n, ok)
    }

    /// The lines on what the header says (orch, issue #1, 8205451265).
    pub fn head_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (who, cells) in [("chosen mailboxes", &self.head_mailbox), ("chosen mailboxes, fresh expiry", &self.head_fresh), ("any other device", &self.head_any)] {
            let (n, ok) = cells.values().fold((0, 0), |a, c| (a.0 + c.0, a.1 + c.1));
            out.push(format!("  {who}: receipts {n}, first-hand {ok}, base rate {:.2} %", 100.0 * ok as f64 / n as f64));
            let by = |f: fn(&(u8, u8)) -> u8| {
                let mut m: BTreeMap<u8, (u64, u64)> = BTreeMap::new();
                for (k, c) in cells {
                    let e = m.entry(f(k)).or_default();
                    e.0 += c.0;
                    e.1 += c.1;
                }
                m
            };
            for (what, m) in [("hops_left", by(|k| k.0)), ("copies", by(|k| k.1))] {
                for recall in [10, 50, 90] {
                    let (k, g, hit) = Self::best(&m, recall);
                    out.push(format!("    {what:<9} at least {recall:>2} % found: precision {:>6.2} %, recall {:>5.1} %, guesses {g:>7}, values {k:?}", 100.0 * hit as f64 / g as f64, 100.0 * hit as f64 / ok as f64));
                }
                let cells: Vec<String> = m.iter().rev().take(8).map(|(k, c)| format!("{k}: {}/{}", c.1, c.0)).collect();
                out.push(format!("    {what:<9} first-hand/receipts by value: {}", cells.join("  ")));
            }
        }
        out
    }

    /// The report's lines (precision of each guesser, the base rate, the Q-6d-1 counts).
    pub fn lines(&self) -> Vec<String> {
        let pct = |a: u64, b: u64| if b == 0 { f64::NAN } else { 100.0 * a as f64 / b as f64 };
        let g = |name: &str, (n, ok): (u64, u64)| format!("  {name:<52} guesses {n:>7}  correct {ok:>7}  precision {:>5.1} %  recall {:>5.1} %", pct(ok, n), pct(ok, self.first_hand));
        vec![
            format!("  receipts at chosen mailboxes {}; first-hand from the sender {} (base rate {:.1} %); of those by case Dm {}", self.receipts, self.first_hand, pct(self.first_hand, self.receipts), self.first_hand_dm),
            g("every bundle from a peer", self.every),
            g("the first 4 bundles on a fresh link", self.first_four),
            g("the first bundle on a fresh link", self.first_one),
            g("within 30 s of link-up", self.within_30s),
            g("expiry within 6 h of the maximum lifetime", self.fresh_expiry),
            format!(
                "  Q-6d-1 at link-ups: carrier-held bundles for a mailbox that lacks them: tag advertised {}, accepted but not advertised {}, neither {}; (mailbox, message) pairs not advertised {}, of them received later {}, message never delivered {}",
                self.q_advertised, self.q_accepted_only, self.q_neither, self.q_pairs, self.q_pairs_got_later, self.q_pairs_undelivered
            ),
        ]
    }
}

/// M5a §9.2 M9 (Q5): what a mailbox can guess of who sent the bundles it receives for its owner,
/// and, for orch's ruling Q-6d-1, how often a mailbox's interest filter (the current epoch and the
/// next `TAG_LISTEN_EPOCHS − 1`) did not list a bundle's tag that the mailbox still accepts.
///
/// A receipt is a bundle of a message received by one of the message's chosen mailboxes over a
/// link, counted once per mailbox and bundle. It is first-hand when the link's peer is the
/// message's sender. A guesser names the peer as the sender for some receipts; its pairs are
/// (guesses, correct).
#[derive(Clone, Debug, Default)]
pub struct M9 {
    pub receipts: u64,
    pub first_hand: u64,
    /// Every receipt (precision = the base rate).
    pub every: (u64, u64),
    /// Among the first `MBOX_HANDOVER_SKIP` (4) bundles the mailbox received on that link.
    pub first_four: (u64, u64),
    /// The first bundle the mailbox received on that link.
    pub first_one: (u64, u64),
    /// Received within 30 s of the link coming up.
    pub within_30s: (u64, u64),
    /// Expiry within 6 h of the maximum lifetime (`BUNDLE_MAX_LIFETIME_MAILBOX` from the
    /// receipt), i.e. the bundle can be at most 6 h old.
    pub fresh_expiry: (u64, u64),
    /// First-hand receipts by the sender's case (`Dm`, or another case).
    pub first_hand_dm: u64,
    /// Q-6d-1, at each link-up: bundles that the carrier holds for a mailbox of their message
    /// which has not received them, the message not yet delivered: one of the mailbox's tags is
    /// advertised in its filter (offered by D); none is advertised but one is accepted (an older
    /// epoch within `MAILBOX_HOLD_EPOCHS`: not offered by D); neither.
    pub q_advertised: u64,
    pub q_accepted_only: u64,
    pub q_neither: u64,
    /// The distinct (mailbox, message) pairs counted in `q_accepted_only`; of them, those the
    /// mailbox received later anyway; and those whose message was never delivered.
    pub q_pairs: u64,
    pub q_pairs_got_later: u64,
    pub q_pairs_undelivered: u64,
    /// What the header's `hops_left` and `copies` say: for each pair of values, (receipts, first-hand).
    /// At the chosen mailboxes, and at every other device that isn't the recipient's (each once for
    /// each bundle, when it first gets it).
    pub head_mailbox: BTreeMap<(u8, u8), (u64, u64)>,
    pub head_any: BTreeMap<(u8, u8), (u64, u64)>,
    /// What `hops_left` would say under each rule of [`HOP_RULES`], at the chosen mailboxes and at any
    /// other device. The rules change nothing else in a run, as long as no copy comes to 0 hops
    /// (`rules_used`: the most that one was below 32), so one run answers for all.
    pub rules_mailbox: BTreeMap<(usize, u8), (u64, u64)>,
    pub rules_any: BTreeMap<(usize, u8), (u64, u64)>,
    pub rules_used: [u8; HOP_RULES.len()],
    /// At the chosen mailboxes, `hops_left` of those with an expiry within 6 h of the maximum.
    pub head_fresh: BTreeMap<(u8, u8), (u64, u64)>,
}

impl Metrics {
    pub fn delivered_pct(&self) -> f64 {
        100.0 * self.delivered as f64 / self.msgs.max(1) as f64
    }
    pub fn median_delay(&self) -> f64 {
        let mut v = self.delays_min.clone();
        v.sort_by(f64::total_cmp);
        if v.is_empty() { f64::NAN } else { v[v.len() / 2] }
    }
    pub fn tx_per_msg(&self) -> f64 {
        self.tx_total as f64 / self.msgs.max(1) as f64
    }
    pub fn mean_contact_bytes(&self) -> f64 {
        self.contact_bytes.iter().sum::<u64>() as f64 / self.contact_bytes.len().max(1) as f64
    }
    pub fn p95_contact_bytes(&self) -> u64 {
        let mut v = self.contact_bytes.clone();
        v.sort_unstable();
        v.get(v.len() * 95 / 100).copied().unwrap_or(0)
    }
    /// Result hash (spec §12.10).
    pub fn result_hash(&self) -> [u8; 32] {
        let mut v = Vec::new();
        for (a, b) in &self.per_msg {
            v.extend_from_slice(&a.to_be_bytes());
            v.extend_from_slice(&b.to_be_bytes());
        }
        for (k, x) in &self.tx_by_case {
            v.extend_from_slice(k.as_bytes());
            v.extend_from_slice(&x.to_be_bytes());
        }
        for x in [self.tx_total, self.false_handovers, self.contacts, self.probes, self.dead_ends, self.token_refusals, self.ack_requests, self.acks_verified, self.contact_bytes.iter().sum()] {
            v.extend_from_slice(&x.to_be_bytes());
        }
        hp_crypto::hash(&v)
    }
}

struct Ident {
    account: [u8; 32],
    device: [u8; 16],
    tag_key: [u8; 32],
    dik_seed: [u8; 32],
    spk_seed: [u8; 32],
}

fn sim_key(seed: u64, node: usize, name: &str) -> [u8; 32] {
    let mut m = seed.to_be_bytes().to_vec();
    m.extend_from_slice(&(node as u16).to_be_bytes());
    m.extend_from_slice(name.as_bytes());
    *derive_key::<32>(&SIM_KEY, &m).expose_secret()
}

/// The epoch of the mailbox tag in slot `k` (from 0) of a bundle built in `build` for a recipient
/// with `n` mailboxes (M5a §5.3; Q-6d-1, variant C; as `mailbox_tags` in hp-node): the first of each
/// mailbox is of the last day that it lists, and the slots left over repeat them under the days before.
fn mbox_tag_epoch(build: u64, k: usize, n: usize) -> u64 {
    build + u64::from(TAG_LISTEN_EPOCHS) - 1 - (k / n) as u64
}

fn mbox_key(seed: u64, owner: usize, i: usize) -> [u8; 32] {
    sim_key(seed, owner, &format!("mbox/{i}"))
}

/// The owner's account id as the router keys its mailbox bucket (M5a §5.4): the node index.
fn owner_id(owner: usize) -> [u8; 32] {
    let mut a = [0u8; 32];
    a[..8].copy_from_slice(&(owner as u64).to_be_bytes());
    a
}

fn rng_for(seed: u64, name: &str) -> Drbg {
    // DERIVE(SIM_RNG, u64(seed) ‖ name) keys the testkit DRBG; the DRBG's own derivation takes
    // the seed and a name, so the name carries the SIM_RNG domain.
    let _ = SIM_RNG;
    Drbg::new(seed, &format!("hushpeer/v1/sim/rng/{name}"))
}

struct Node {
    router: Option<Router>,
    dev: Device,
    rng: Drbg,
    offset_ms: i64,
    online: bool,
    tag_seq: u64,
}

struct LinkState {
    id: LinkId,
    keys: [CounterAead; 2],
    bytes: u64,
    /// The step it came up in.
    since: usize,
}

/// The wire tap (spec §12.11).
struct Tap {
    ids: HashSet<u64>,
    secrets: HashMap<u64, usize>,
    produced: Vec<bool>,
    hits: Vec<String>,
}

impl Tap {
    fn add(&mut self, b: &[u8]) {
        for w in b.windows(8) {
            self.ids.insert(u64::from_ne_bytes(w.try_into().unwrap_or([0; 8])));
        }
    }
    fn scan(&mut self, what: &str, bytes: &[u8], sealed: bool) {
        for (i, w) in bytes.windows(8).enumerate() {
            let x = u64::from_ne_bytes(w.try_into().unwrap_or([0; 8]));
            if self.ids.contains(&x) && self.hits.len() < 20 {
                self.hits.push(format!("{what}: identifier at offset {i}"));
            }
            if let Some(&j) = self.secrets.get(&x)
                && (sealed || !self.produced[j])
                && self.hits.len() < 20
            {
                self.hits.push(format!("{what}: ack secret of message {j} at offset {i}{}", if sealed { " (sealed)" } else { " before it was produced" }));
            }
        }
    }
}

pub struct Sim {
    cfg: Config,
    trace: Trace,
    setup: Setup,
    nodes: Vec<Node>,
    ident: Vec<Ident>,
    /// bundle_id → message index.
    msg_of: HashMap<[u8; 16], usize>,
    /// bundle_id → routing tags (slots 0–3) of message bundles, for the probe check.
    msg_bundle_tags: HashMap<[u8; 16], [[u8; 8]; 4]>,
    delivered: Vec<Option<(u64, u8)>>,
    links: BTreeMap<(u16, u16), LinkState>,
    metrics: Metrics,
    tap: Option<Tap>,
    gossip_seen: HashMap<(u16, u16), (u64, u64)>,
    /// Diagnostic: first step at which each node received each message bundle.
    got_at: HashMap<(usize, usize), usize>,
    /// Check-6 diagnostic: the device each (holder, bundle) copy last came from.
    came_from: HashMap<(usize, [u8; 16]), usize>,
    /// Check-6 diagnostic: step + 1 of the last contact of each ordered pair (n × n).
    last_met: Vec<u32>,
    step: usize,
    /// E3: the oracle's ack board, commit → secret.
    board: HashMap<[u8; 8], [u8; 16]>,
    sym_rng: Drbg,
    /// M9: bundles received by each (device, link); each message's build epoch; each message
    /// bundle's expiry (ms); the (mailbox, message) pairs of `M9::q_pairs`.
    m9_link_rx: HashMap<(usize, LinkId), u32>,
    m9_epoch: Vec<u64>,
    m9_expiry: HashMap<[u8; 16], u64>,
    m9_pairs: HashSet<(usize, usize)>,
    /// M9: the case each message bundle was last sent by on each link.
    m9_case: HashMap<([u8; 16], LinkId), Case>,
    /// `hops_left` of each node's copy under each of [`HOP_RULES`], and of a copy under way.
    rule_hops: HashMap<(usize, [u8; 16]), [u8; HOP_RULES.len()]>,
    rule_sent: HashMap<([u8; 16], LinkId), [u8; HOP_RULES.len()]>,
}

fn now_of(true_ms: u64, off: i64) -> u64 {
    (true_ms as i64 + off).max(0) as u64
}

fn known(d: &Device) -> Known {
    let (spk_id, spk_pub) = d.spk_public();
    Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
}

impl Sim {
    pub fn new(cfg: Config) -> Self {
        let mut trace = model::trace_sized(cfg.seed, cfg.roam, cfg.devices, cfg.area, cfg.steps);
        if let Some(r) = cfg.radio {
            let (t, [mean, max, linked]) = model::over_radio(&trace, r, cfg.seed);
            eprintln!("radio {r:?}: in range {mean:.1} on average, {max:.0} at most; {:.0} % of the time in range is linked", 100.0 * linked);
            trace = t;
        }
        let setup = model::setup_sized(cfg.seed, &trace.home, cfg.online, cfg.msgs, cfg.gen_until);
        let n = cfg.devices;
        let ident: Vec<Ident> = (0..n)
            .map(|i| {
                let mut device = [0u8; 16];
                device.copy_from_slice(&sim_key(cfg.seed, i, "device")[..16]);
                Ident { account: sim_key(cfg.seed, i, "account"), device, tag_key: sim_key(cfg.seed, i, "tag"), dik_seed: sim_key(cfg.seed, i, "dik"), spk_seed: sim_key(cfg.seed, i, "spk") }
            })
            .collect();
        let t0_ms = T0_S * 1000;
        let mut clock = rng_for(cfg.seed, "clock");
        let mut nodes: Vec<Node> = (0..n)
            .map(|i| {
                let id = &ident[i];
                let dev = Device::new(id.account, id.device, XWingSecretKey::from_seed(SecretBytes::from_array(id.dik_seed)), 1, XwhSecretKey::from_seed(SecretBytes::from_array(id.spk_seed)));
                let offset_ms = if cfg.clock_skew_ms > 0 { (clock.next_u64() % (2 * cfg.clock_skew_ms + 1)) as i64 - cfg.clock_skew_ms as i64 } else { 0 };
                Node { router: None, dev, rng: rng_for(cfg.seed, &format!("node/{i}")), offset_ms, online: setup.online[i], tag_seq: 0 }
            })
            .collect();
        // routers with their duties
        let mut params = RouteParams::production().with_min_postage(SIM_MIN_POSTAGE, SIM_MIN_POSTAGE);
        params = params.with_relearn_standing(cfg.relearn_standing).with_no_account_in_filter(cfg.diag_no_account_filter).with_f2(cfg.diag_tbf, cfg.diag_exact, cfg.diag_keep_last).with_g_costs_token(cfg.g_costs_token).with_m3(cfg.m3_off & 1 == 0, cfg.m3_off & 2 == 0, cfg.m3_off & 4 == 0, cfg.m3_off & 8 == 0).with_m3_h_m_only(cfg.m3_h_m_only).with_deferred_delete(cfg.deferred_delete).with_dd_restore_on_down(cfg.dd_restore_on_down).with_pull_paced(cfg.pull_paced).with_first_summary(cfg.first_summary).with_alike(cfg.alike).with_stays(cfg.stays, cfg.copy_back);
        if cfg.diag_focus_margin != 0 || cfg.diag_focus_fresh {
            params = params.with_focus_diag(cfg.diag_focus_margin, cfg.diag_focus_fresh);
        }
        params = params.with_scale_diag(cfg.diag_focus_dev_only, cfg.diag_no_revisit).with_sketch_diag(cfg.sketch_guard_pct);
        if cfg.diag_useful3 || cfg.diag_reeval10 || cfg.diag_no_mix || cfg.diag_focus_back {
            params = params.with_diag(if cfg.diag_useful3 { 3 } else { 2 }, if cfg.diag_reeval10 { 10_000 } else { 30_000 }, if cfg.diag_no_mix { (0, 0) } else { (200, 2000) }, cfg.diag_focus_back);
        }
        if let Some(q) = cfg.relay_quota {
            params = params.with_quotas(50 << 20, q, 100 << 20, 1 << 30);
        }
        for (i, node) in nodes.iter_mut().enumerate() {
            let now = now_of(t0_ms, node.offset_ms);
            let mut r = Router::new(params.clone(), now);
            let duties: Vec<MailboxDuty> = (0..n)
                .filter_map(|o| setup.mboxes[o].iter().position(|&m| m == i).map(|k| (o, k)))
                .map(|(o, k)| MailboxDuty { owner: owner_id(o), quota: hp_wire::consts::MAILBOX_QUOTA_PER_OWNER, owner_tag_key: SecretBytes::from_array(ident[o].tag_key), prev_tag_keys: vec![], mbox_key: SecretBytes::from_array(mbox_key(cfg.seed, o, k)), owner_devices: vec![ident[o].device], serving: true })
                .collect();
            r.step(Input::SetSources { own: TagSource { tag_key: SecretBytes::from_array(ident[i].tag_key), device_id: ident[i].device }, duties }, now, &mut node.rng);
            node.router = Some(r);
        }
        // sessions before the run (decision 8), outside the measured traffic
        let pairs: BTreeSet<(usize, usize)> = setup.msgs.iter().map(|m| (m.src, m.dst)).collect();
        let mut peers: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); n];
        for &(s, d) in &pairs {
            peers[s].insert(d);
            peers[d].insert(s);
        }
        let knowns: Vec<Known> = nodes.iter().map(|x| known(&x.dev)).collect();
        for (i, node) in nodes.iter_mut().enumerate() {
            node.dev.known = peers[i].iter().map(|&j| knowns[j].clone()).collect();
        }
        let pre = t0_ms - 60_000;
        let mut done: BTreeSet<(usize, usize)> = BTreeSet::new();
        for &(s, d) in &pairs {
            if done.contains(&(s, d)) || done.contains(&(d, s)) {
                continue;
            }
            done.insert((s, d));
            let k = knowns[d].clone();
            let ev = {
                let node = &mut nodes[s];
                node.dev.setup(&k, None, pre, &mut node.rng).unwrap_or_default()
            };
            for e in ev {
                if let Event::Emit { envelope, .. } = e {
                    let node = &mut nodes[d];
                    node.tag_seq += 1;
                    node.dev.deliver(node.tag_seq, &envelope, pre, &mut node.rng);
                }
            }
            // the responder answers once, so the initiator's session is established
            let c = ContentObject { ctype: ctype::TEXT, sent_ms: pre, parents: vec![], payload: b"hello".to_vec() };
            let acc = ident[s].account;
            let ev = {
                let node = &mut nodes[d];
                node.dev.send_content(&acc, &c, pre, &mut node.rng).unwrap_or_default()
            };
            for e in ev {
                if let Event::Emit { envelope, .. } = e {
                    let node = &mut nodes[s];
                    node.tag_seq += 1;
                    node.dev.deliver(node.tag_seq, &envelope, pre, &mut node.rng);
                }
            }
        }
        let tap = cfg.wire_tap.then(|| {
            let mut t = Tap { ids: HashSet::new(), secrets: HashMap::new(), produced: vec![false; setup.msgs.len()], hits: vec![] };
            for (i, id) in ident.iter().enumerate() {
                t.add(&id.account);
                t.add(&id.device);
                t.add(&id.tag_key);
                t.add(nodes[i].dev.dik_public().as_bytes());
                t.add(nodes[i].dev.spk_public().1.as_bytes());
                for k in 0..5 {
                    t.add(&mbox_key(cfg.seed, i, k));
                }
            }
            t
        });
        let msgs = setup.msgs.len();
        Self { cfg, trace, setup, nodes, ident, msg_of: HashMap::new(), msg_bundle_tags: HashMap::new(), delivered: vec![None; msgs], links: BTreeMap::new(), metrics: Metrics { msgs, ..Default::default() }, tap, gossip_seen: HashMap::new(), got_at: HashMap::new(), came_from: HashMap::new(), last_met: vec![0; n * n], step: 0, board: HashMap::new(), sym_rng: rng_for(0, "symbols"), m9_link_rx: HashMap::new(), m9_epoch: vec![0; msgs], m9_expiry: HashMap::new(), m9_pairs: HashSet::new(), m9_case: HashMap::new(), rule_hops: HashMap::new(), rule_sent: HashMap::new() }
    }

    fn node_now(&self, i: usize, true_ms: u64) -> u64 {
        now_of(true_ms, self.nodes[i].offset_ms)
    }

    fn send_message(&mut self, j: usize, true_ms: u64) {
        let m = self.setup.msgs[j].clone();
        let now = self.node_now(m.src, true_ms);
        let acc = self.ident[m.dst].account;
        let c = ContentObject { ctype: ctype::TEXT, sent_ms: now, parents: vec![], payload: format!("message {j}").into_bytes() };
        let ev = {
            let node = &mut self.nodes[m.src];
            node.dev.send_content(&acc, &c, now, &mut node.rng).unwrap_or_default()
        };
        let mut env = None;
        let mut ack = None;
        for e in ev {
            match e {
                Event::Emit { envelope, .. } if env.is_none() => env = Some(envelope),
                Event::Ack { tag: None, ack: a, .. } if ack.is_none() => ack = Some(a),
                _ => {}
            }
        }
        let (Some(env), Some(ack)) = (env, ack) else { return };
        let epoch = now / DAY_MS;
        let mut tags = [[0u8; 8]; 5];
        tags[0] = tag(&SecretBytes::from_array(self.ident[m.dst].tag_key), TagKind::Device(&self.ident[m.dst].device), epoch);
        let mut expiry = (now / 60_000) as u32 + 72 * 60;
        if self.cfg.m5a {
            // M5a §5.3: the tags as `mbox_tag_epoch` says; the lifetime is 30 days less the jitter
            // (rule 5)
            self.m9_epoch[j] = epoch;
            for (k, slot) in tags.iter_mut().enumerate().skip(1).take(3) {
                if m.mb.is_empty() {
                    self.nodes[m.src].rng.fill_bytes(slot);
                    continue;
                }
                let mbn = m.mb[(k - 1) % m.mb.len()];
                let i = self.setup.mboxes[m.dst].iter().position(|&x| x == mbn).unwrap_or(0);
                *slot = tag(&SecretBytes::from_array(mbox_key(self.cfg.seed, m.dst, i)), TagKind::Mailbox, mbox_tag_epoch(epoch, k - 1, m.mb.len()));
            }
            if !m.mb.is_empty() {
                let life = BUNDLE_MAX_LIFETIME_MAILBOX.as_millis() as u64;
                let e = drawn_expiry_ms(now + life, life, &mut self.nodes[m.src].rng);
                expiry = (e / 60_000) as u32;
            }
        }
        for (k, slot) in tags.iter_mut().enumerate().skip(1).take(3) {
            if self.cfg.m5a {
                break;
            }
            if let Some(&mbn) = m.mb.get(k - 1) {
                let i = self.setup.mboxes[m.dst].iter().position(|&x| x == mbn).unwrap_or(0);
                *slot = tag(&SecretBytes::from_array(mbox_key(self.cfg.seed, m.dst, i)), TagKind::Mailbox, epoch);
            } else {
                self.nodes[m.src].rng.fill_bytes(slot);
            }
        }
        // what goes round is made from the ack secret and slot 0, and the envelope goes under the
        // cover for that tag (M1b §6.7)
        let ack = ack_tag(&ack, &tags[0]);
        tags[4] = commit_of(&ack);
        let cover = CoverKey::device(&SecretBytes::from_array(self.ident[m.dst].tag_key), &self.ident[m.dst].device, epoch);
        let Ok(mut b) = Bundle::new(BundleKind::Msg, BundleFields { priority: 2, hops_left: 32, copies: 8, expiry, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new(cover.cover(&tags, &env))) }) else { return };
        if self.cfg.m5a {
            self.m9_expiry.insert(*b.bundle_id(), u64::from(expiry) * 60_000);
        }
        if let Ok(n) = postage_mint(b.bundle_id(), SIM_MIN_POSTAGE) {
            b.set_postage_nonce(n);
        }
        self.msg_of.insert(*b.bundle_id(), j);
        self.msg_bundle_tags.insert(*b.bundle_id(), [tags[0], tags[1], tags[2], tags[3]]);
        if let Some(t) = &mut self.tap {
            for w in ack.windows(8) {
                t.secrets.insert(u64::from_ne_bytes(w.try_into().unwrap_or([0; 8])), j);
            }
        }
        let node = &mut self.nodes[m.src];
        if let Some(r) = node.router.as_mut() {
            r.step(Input::Own { bundle: b, ack_secret: Some(ack) }, now, &mut node.rng);
        }
    }

    /// Handles a router's outputs at node `i` (ToSession answered at once; events counted).
    fn handle(&mut self, i: usize, outs: Vec<Output>, now: u64, true_ms: u64, link: Option<(usize, LinkId)>, frames: &mut Vec<Vec<u8>>) {
        for o in outs {
            match o {
                Output::Frame { plaintext, .. } => frames.push(plaintext),
                Output::ToSession { payload, tags, bundle_id, hops_left } => {
                    // clocks differ, so the tag's day is looked for around this node's
                    let (key, device) = (SecretBytes::from_array(self.ident[i].tag_key), self.ident[i].device);
                    let today = now / 86_400_000;
                    let envelope = (today.saturating_sub(31)..=today + 3)
                        .rev()
                        .find(|e| tag(&key, TagKind::Device(&device), *e) == tags[0])
                        .and_then(|e| CoverKey::device(&key, &device, e).uncover(&tags, &payload))
                        .unwrap_or([0; hp_wire::consts::ENVELOPE_LEN]);
                    let (ok, ack) = {
                        let node = &mut self.nodes[i];
                        node.tag_seq += 1;
                        let tag = node.tag_seq;
                        let ev = node.dev.deliver(tag, &envelope[..], now, &mut node.rng);
                        let ok = ev.iter().any(|e| matches!(e, Event::Recv { tag: t, result: "ok" } if *t == tag));
                        let ack = ev.iter().find_map(|e| if let Event::Ack { tag: Some(t), ack, .. } = e { (*t == tag).then_some(ack_tag(ack, &tags[0])) } else { None });
                        (ok, ack)
                    };
                    if ok
                        && let Some(&j) = self.msg_of.get(&bundle_id)
                        && self.setup.msgs[j].dst == i
                        && self.delivered[j].is_none()
                    {
                        self.delivered[j] = Some((true_ms, hops_left));
                        if let Some(t) = &mut self.tap {
                            t.produced[j] = true;
                        }
                    }
                    if ok
                        && self.nodes[i].online
                        && self.cfg.acks == AckRule::Production
                        && let Some(a) = ack
                    {
                        self.board.insert(commit_of(&a), a);
                        self.metrics.board_posts += 1;
                    }
                    let input = if ok { Input::AckProduced { bundle_id, ack_secret: ack } } else { Input::DecryptFailed { bundle_id } };
                    let node = &mut self.nodes[i];
                    if let Some(r) = node.router.as_mut() {
                        r.step(input, now, &mut node.rng);
                    }
                }
                Output::Event(e) => self.event(i, e, link, true_ms),
            }
        }
    }

    fn event(&mut self, i: usize, e: RouteEvent, link: Option<(usize, LinkId)>, at_ms: u64) {
        match e {
            RouteEvent::Transfer { bundle_id, case, hops_left, focus, .. } => {
                if self.cfg.m5a
                    && let Some((_, l)) = link
                {
                    self.m9_case.insert((bundle_id, l), case);
                    if let Some(&j) = self.msg_of.get(&bundle_id) {
                        let author = self.setup.msgs[j].src == i;
                        let mut h = match self.rule_hops.get(&(i, bundle_id)) {
                            Some(h) => *h,
                            // the author's own: its start, one draw for each rule
                            None => std::array::from_fn(|v| {
                                let d = hp_crypto::hash(&[&bundle_id[..], b"start", &[v as u8]].concat());
                                32 - d[0] % HOP_RULES[v].2
                            }),
                        };
                        self.rule_hops.insert((i, bundle_id), h);
                        for (v, x) in h.iter_mut().enumerate() {
                            let up = *x == 32 && match HOP_RULES[v].1 {
                                FirstHop::Counts => false,
                                FirstHop::Relays(_) if author => true,
                                FirstHop::Relays(k) | FirstHop::All(k) => {
                                    let d = hp_crypto::hash(&[&bundle_id[..], &l.to_be_bytes(), &[v as u8]].concat());
                                    u16::from(d[0]) * u16::from(k) >= 256
                                }
                            };
                            if case != Case::Dp && !up {
                                *x = x.saturating_sub(1);
                            }
                            let used = &mut self.metrics.m9.rules_used[v];
                            *used = (*used).max(32 - *x);
                        }
                        self.rule_sent.insert((bundle_id, l), h);
                    }
                }
                if let Some(&j) = self.msg_of.get(&bundle_id) {
                    self.metrics.tx_total += 1;
                    *self.metrics.tx_by_case.entry(format!("{case:?}")).or_default() += 1;
                    if let Some((peer, l)) = link {
                        let m = &self.setup.msgs[j];
                        if case == Case::F {
                            let fm = &mut self.metrics;
                            fm.f_total += 1;
                            if self.got_at.contains_key(&(peer, j)) {
                                fm.f_revisit += 1;
                            }
                            if self.came_from.get(&(i, bundle_id)) == Some(&peer) {
                                fm.f_back += 1;
                            }
                            if m.mb.contains(&peer) {
                                fm.f_to_chosen_mb += 1;
                            }
                            if self.setup.mboxes[m.dst].contains(&peer) {
                                fm.f_to_any_mb += 1;
                            }
                            *fm.f_per_bundle.entry(bundle_id).or_default() += 1;
                            if hops_left == 0 {
                                fm.f_hops_zero += 1;
                            }
                            let hd = self.trace.home[m.dst];
                            *fm.f_community.entry((self.trace.home[i] == hd, self.trace.home[peer] == hd)).or_default() += 1;
                            let n = self.nodes.len();
                            let now1 = self.step as u32 + 1;
                            let met = |x: usize| std::iter::once(m.dst).chain(m.mb.iter().copied()).any(|y| {
                                let l = self.last_met[x * n + y];
                                l != 0 && now1 - l <= 360
                            });
                            let pm = met(peer);
                            if pm {
                                fm.f_peer_met += 1;
                            }
                            // at the size sent on the link (G3: 2^15 on every link)
                            let wb = hp_wire::consts::HEARD_BITS.trailing_zeros() as u8;
                            let fill = self.nodes[peer].router.as_ref().map(|r| r.sketch().buckets.iter().take(2).map(|(_, f)| f.fill_pct_at(wb)).max().unwrap_or(0)).unwrap_or(0);
                            *fm.f_fill.entry((fill / 10 * 10, pm)).or_default() += 1;
                            if met(i) {
                                fm.f_self_met += 1;
                            }
                            if let Some((a, b, slot)) = focus {
                                *fm.f_ab.entry((a, b)).or_default() += 1;
                                *fm.f_slot.entry(slot).or_default() += 1;
                            }
                        }
                        self.came_from.insert((peer, bundle_id), i);
                        if case == Case::D && peer != m.dst && !m.mb.contains(&peer) {
                            self.metrics.false_handovers += 1;
                        }
                        if case == Case::L {
                            self.metrics.probes += 1;
                            let dead = self.nodes[peer].router.as_mut().is_some_and(|r| {
                                let b = self.msg_bundle_tags.get(&bundle_id).copied().unwrap_or([[0; 8]; 4]);
                                !r.has_live_neighbour(&b, l)
                            });
                            if dead {
                                self.metrics.dead_ends += 1;
                            }
                        }
                    }
                }
                let _ = i;
            }
            RouteEvent::Received { bundle_id, .. } => {
                if self.cfg.m5a
                    && let Some((peer, l)) = link
                {
                    self.m9_receipt(i, peer, l, &bundle_id, at_ms);
                }
                if let Some(&j) = self.msg_of.get(&bundle_id) {
                    let s = self.step;
                    self.got_at.entry((i, j)).or_insert(s);
                }
            }
            RouteEvent::Evicted { bundle_id } => {
                if self.msg_of.contains_key(&bundle_id) {
                    self.metrics.evicted_msgs += 1;
                    let holds_symbol = self.nodes[i].router.as_ref().is_some_and(|r| r.stores().held.values().any(|h| h.bundle.kind() == BundleKind::Symbol));
                    if holds_symbol {
                        self.metrics.evict_violations += 1;
                    }
                } else {
                    self.metrics.evicted_symbols += 1;
                }
            }
            RouteEvent::Refused { reason: "token bucket", .. } => self.metrics.token_refusals += 1,
            RouteEvent::AckRequests { n } => self.metrics.ack_requests += n as u64,
            RouteEvent::AckVerified { n } => self.metrics.acks_verified += n as u64,
            RouteEvent::AckPushed { n } => self.metrics.acks_pushed += n as u64,
            _ => {}
        }
    }
}

impl Sim {
    /// M9: a bundle that device `i` received from `peer` over link `l` at `at_ms` (true time).
    fn m9_receipt(&mut self, i: usize, peer: usize, l: LinkId, id: &[u8; 16], at_ms: u64) {
        let pos = {
            let n = self.m9_link_rx.entry((i, l)).or_default();
            *n += 1;
            *n
        };
        let Some(&j) = self.msg_of.get(id) else { return };
        let m = &self.setup.msgs[j];
        let head = self.nodes[i].router.as_ref().and_then(|r| r.stores().held.get(id)).map(|h| (h.bundle.hops_left(), h.bundle.copies()));
        let rule = self.rule_sent.get(&(*id, l)).copied();
        if let Some(h) = rule {
            self.rule_hops.entry((i, *id)).or_insert(h);
        }
        let rules = |c: &mut BTreeMap<(usize, u8), (u64, u64)>| {
            for (v, h) in rule.iter().flatten().enumerate() {
                let e = c.entry((v, *h)).or_default();
                e.0 += 1;
                e.1 += u64::from(peer == m.src);
            }
        };
        let add = |c: &mut BTreeMap<(u8, u8), (u64, u64)>, h: (u8, u8)| {
            let e = c.entry(h).or_default();
            e.0 += 1;
            e.1 += u64::from(peer == m.src);
        };
        if let Some(h) = head.filter(|_| i != m.src && i != m.dst && !m.mb.contains(&i) && !self.got_at.contains_key(&(i, j))) {
            add(&mut self.metrics.m9.head_any, h);
            rules(&mut self.metrics.m9.rules_any);
        }
        if !m.mb.contains(&i) || self.got_at.contains_key(&(i, j)) {
            return;
        }
        let fh = peer == m.src;
        let up_ms = T0_S * 1000 + (l & 0xFFFF_FFFF) * STEP_S * 1000;
        let now = self.node_now(i, at_ms);
        let fresh = self.m9_expiry.get(id).is_some_and(|&e| e + MBOX_EXPIRY_JITTER.as_millis() as u64 >= now + BUNDLE_MAX_LIFETIME_MAILBOX.as_millis() as u64);
        let dm = self.m9_case.get(&(*id, l)) == Some(&Case::Dm);
        let q = &mut self.metrics.m9;
        let guess = |g: &mut (u64, u64), hit: bool| {
            if hit {
                g.0 += 1;
                g.1 += u64::from(fh);
            }
        };
        if let Some(h) = head {
            add(&mut q.head_mailbox, h);
            rules(&mut q.rules_mailbox);
            if fresh {
                add(&mut q.head_fresh, h);
            }
        }
        q.receipts += 1;
        q.first_hand += u64::from(fh);
        q.first_hand_dm += u64::from(fh && dm);
        guess(&mut q.every, true);
        guess(&mut q.first_four, pos <= MBOX_HANDOVER_SKIP);
        guess(&mut q.first_one, pos == 1);
        guess(&mut q.within_30s, at_ms <= up_ms + 30_000);
        guess(&mut q.fresh_expiry, fresh);
    }

    /// M9, Q-6d-1: at a link-up between carrier `x` and `y`, the bundles `x` holds for a message
    /// of which `y` is a chosen mailbox that has not received it, the message not yet delivered:
    /// is one of `y`'s tags in its interest filter (the current epoch and the next
    /// `TAG_LISTEN_EPOCHS − 1`), or only accepted (back to `MAILBOX_HOLD_EPOCHS − 1`)?
    fn m9_filter(&mut self, x: usize, y: usize, true_ms: u64) {
        let cur = self.node_now(y, true_ms) / DAY_MS;
        let listen = u64::from(TAG_LISTEN_EPOCHS);
        let hold = u64::from(MAILBOX_HOLD_EPOCHS);
        let Some(r) = self.nodes[x].router.as_ref() else { return };
        let (mut adv, mut acc, mut nei) = (0u64, 0u64, 0u64);
        for id in r.stores().held.keys() {
            let Some(&j) = self.msg_of.get(id) else { continue };
            let m = &self.setup.msgs[j];
            if x == m.dst || !m.mb.contains(&y) || self.delivered[j].is_some() || self.got_at.contains_key(&(y, j)) {
                continue;
            }
            let eb = self.m9_epoch[j];
            let eps: Vec<u64> = (0..3usize).filter(|k| m.mb[k % m.mb.len()] == y).map(|k| mbox_tag_epoch(eb, k, m.mb.len())).collect();
            if eps.iter().any(|&e| e >= cur && e < cur + listen) {
                adv += 1;
            } else if eps.iter().any(|&e| e + hold > cur && e < cur + listen) {
                acc += 1;
                self.m9_pairs.insert((y, j));
            } else {
                nei += 1;
            }
        }
        let q = &mut self.metrics.m9;
        q.q_advertised += adv;
        q.q_accepted_only += acc;
        q.q_neither += nei;
    }

    /// Runs the whole scenario and returns the metrics.
    pub fn run(mut self) -> Metrics {
        let t0_ms = T0_S * 1000;
        let mut next_msg = 0usize;
        let mut prev: BTreeSet<(u16, u16)> = BTreeSet::new();
        let fsize = if self.cfg.mode == LinkMode::Unlimited { FrameSize::M } else { FrameSize::S };
        for t in 0..self.cfg.steps {
            let step_ms = t0_ms + t as u64 * STEP_S * 1000;
            self.step = t;
            // 1. ticks
            for i in 0..self.nodes.len() {
                let now = self.node_now(i, step_ms);
                let node = &mut self.nodes[i];
                let Some(r) = node.router.as_mut() else { continue };
                // a held bundle whose tag became this device's with the new epoch (it was built by a
                // clock that is ahead) goes to the session at the tick; nothing else is read here
                let outs: Vec<Output> = r.step(Input::Tick, now, &mut node.rng).into_iter().filter(|o| matches!(o, Output::ToSession { .. })).collect();
                if !outs.is_empty() {
                    self.handle(i, outs, now, step_ms, None, &mut Vec::new());
                }
            }
            // 2. new messages
            while next_msg < self.setup.msgs.len() && self.setup.msgs[next_msg].t <= t {
                self.send_message(next_msg, step_ms);
                next_msg += 1;
            }
            // 2b. synthetic symbol bundles (check 4)
            for _ in 0..self.cfg.symbols_per_step {
                let src = (self.sym_rng.next_u32() as usize) % self.nodes.len();
                let mut tags = [[0u8; 8]; 5];
                for tg in tags.iter_mut() {
                    self.sym_rng.fill_bytes(tg);
                }
                let mut sym = [0u8; 320];
                self.sym_rng.fill_bytes(&mut sym);
                let mut oid = [0u8; 16];
                self.sym_rng.fill_bytes(&mut oid);
                let prio = (self.sym_rng.next_u32() % 8) as u8;
                let now = self.node_now(src, step_ms);
                let p = hp_wire::SymbolPayload { object_id: oid, symbol_index: 0, symbol: sym, mac: [0; 12] };
                let Ok(mut b) = Bundle::new(BundleKind::Symbol, BundleFields { priority: prio, hops_left: 32, copies: 8, expiry: (now / 60_000) as u32 + 72 * 60, postage_nonce: [0; 8], tags, payload: Payload::Symbol(Box::new(p)) }) else { continue };
                if let Ok(n) = postage_mint(b.bundle_id(), SIM_MIN_POSTAGE) {
                    b.set_postage_nonce(n);
                }
                let node = &mut self.nodes[src];
                if let Some(r) = node.router.as_mut() {
                    r.step(Input::Own { bundle: b, ack_secret: None }, now, &mut node.rng);
                }
            }
            // 3. links
            let pairs: Vec<(u16, u16)> = self.trace.steps[t].clone();
            let now_set: BTreeSet<(u16, u16)> = pairs.iter().copied().collect();
            let prev_links: BTreeSet<(u16, u16)> = if self.cfg.m5a { self.links.keys().copied().filter(|k| now_set.contains(k)).collect() } else { BTreeSet::new() };
            for &(a, b) in prev.difference(&now_set) {
                if let Some(ls) = self.links.remove(&(a, b)) {
                    self.metrics.contact_bytes.push(ls.bytes);
                    for x in [a as usize, b as usize] {
                        let now = self.node_now(x, step_ms);
                        let node = &mut self.nodes[x];
                        if let Some(r) = node.router.as_mut() {
                            r.step(Input::LinkDown { link: ls.id }, now, &mut node.rng);
                        }
                    }
                }
            }
            for &(a, b) in &pairs {
                if self.links.contains_key(&(a, b)) {
                    continue;
                }
                let id = (u64::from(a) << 48) | (u64::from(b) << 32) | t as u64;
                let mut m = self.cfg.seed.to_be_bytes().to_vec();
                m.extend_from_slice(&a.to_be_bytes());
                m.extend_from_slice(&b.to_be_bytes());
                m.extend_from_slice(&(t as u32).to_be_bytes());
                let key = *derive_key::<32>(&SIM_LINK, &m).expose_secret();
                let k1 = CounterAead::new(SecretBytes::from_array(key));
                let k2 = CounterAead::new(derive_key::<32>(&SIM_LINK, &[&m[..], b"/ba"].concat()));
                self.links.insert((a, b), LinkState { id, keys: [k1, k2], bytes: 0, since: t });
                self.metrics.contacts += 1;
                for x in [a as usize, b as usize] {
                    let now = self.node_now(x, step_ms);
                    let up = self.nodes[x].online;
                    let node = &mut self.nodes[x];
                    if let Some(r) = node.router.as_mut() {
                        r.step(Input::LinkUp { link: id, frame: fsize, link_secret: key, uplink: up, metered: false }, now, &mut node.rng);
                    }
                }
            }
            // M5a §4.6: each end's pair frame, when the link comes up and every 15 minutes. Its slots are
            // the node's matter, not the router's, so only its size counts here
            let every = (hp_wire::consts::PAIR_FRAME_EVERY.as_secs() / STEP_S) as usize;
            let pair_bytes = 2 * (fsize.plain_len() as u64 + 16);
            for k in &pairs {
                if let Some(ls) = self.links.get_mut(k)
                    && (t - ls.since).is_multiple_of(every)
                {
                    ls.bytes += pair_bytes;
                    *self.metrics.bytes_by_type.entry("pair".into()).or_default() += pair_bytes;
                }
            }
            prev = now_set;
            if self.cfg.m5a {
                for &(a, b) in &pairs {
                    if !prev_links.contains(&(a, b)) {
                        self.m9_filter(a as usize, b as usize, step_ms);
                        self.m9_filter(b as usize, a as usize, step_ms);
                    }
                }
            }
            // 4. gossip comparison
            if self.cfg.acks == AckRule::Gossip {
                for &(a, b) in &pairs {
                    self.gossip(a as usize, b as usize);
                }
            }
            let n = self.nodes.len();
            for &(a, b) in &pairs {
                self.last_met[a as usize * n + b as usize] = t as u32 + 1;
                self.last_met[b as usize * n + a as usize] = t as u32 + 1;
            }
            // 5. contacts, in pair order, with the step's budgets
            let mut out_left = vec![SIM_BT_BYTES_PER_STEP; self.nodes.len()];
            let mut in_left = vec![SIM_BT_BYTES_PER_STEP; self.nodes.len()];
            for &(a, b) in &pairs {
                self.contact(a as usize, b as usize, step_ms, fsize, &mut out_left, &mut in_left);
            }
            // 6. oracle
            if self.cfg.online > 0.0 {
                self.oracle(step_ms);
            }
            if t % 360 == 359 {
                for n in &self.nodes {
                    if let Some(r) = n.router.as_ref() {
                        self.metrics.sketch_fill.0 += f64::from(r.sketch_fill_pct());
                        self.metrics.sketch_fill.1 += 1;
                        let (h, p) = r.occupancy();
                        self.metrics.peak_held = self.metrics.peak_held.max(h);
                        self.metrics.peak_held_parked = self.metrics.peak_held_parked.max(h + p);
                        self.metrics.peak_parked = self.metrics.peak_parked.max(p);
                        let relayed = r.stores().held.values().filter(|h| matches!(h.store, StoreKind::Own | StoreKind::Relay));
                        let (all, given) = relayed.fold((0usize, 0usize), |(a, g), h| (a + 1, g + usize::from(h.copies == 0)));
                        self.metrics.store_sum += all as u64;
                        self.metrics.store_given_sum += given as u64;
                        self.metrics.store_samples += 1;
                        self.metrics.store_max = self.metrics.store_max.max(all);
                        self.metrics.store_given_max = self.metrics.store_given_max.max(given);
                    }
                }
            }
            // 7. store invariant and fill
            for n in &self.nodes {
                if let Some(r) = n.router.as_ref() {
                    let q = r.quotas();
                    let s = r.stores();
                    if !s.within(&q) {
                        self.metrics.quota_violations += 1;
                    }
                    let fill = 100.0 * s.used_relay as f64 / q.relay as f64;
                    if fill > self.metrics.max_fill_pct {
                        self.metrics.max_fill_pct = fill;
                    }
                }
            }
        }
        for ls in self.links.values() {
            self.metrics.contact_bytes.push(ls.bytes);
        }
        if std::env::var_os("HP_SIM_DEBUG_DPRIME").is_some() {
            self.debug_dprime(t0_ms + self.cfg.steps as u64 * STEP_S * 1000);
        }
        let ids: HashMap<usize, [u8; 16]> = self.msg_of.iter().map(|(id, j)| (*j, *id)).collect();
        for (j, m) in self.setup.msgs.iter().enumerate() {
            if self.delivered[j].is_none()
                && let Some(id) = ids.get(&j)
            {
                let holders: Vec<usize> = (0..self.nodes.len()).filter(|&n| self.nodes[n].router.as_ref().is_some_and(|r| r.holds(id))).collect();
                let d = &mut self.metrics.undelivered_diag;
                d.0 += 1;
                d.1 += u64::from(!holders.is_empty());
                d.2 += u64::from(holders.iter().any(|h| m.mb.contains(h)));
                d.3 += holders.len() as u64;
            }
            match self.delivered[j] {
                Some((ms, hops)) => {
                    self.metrics.delivered += 1;
                    let gen_ms = t0_ms + m.t as u64 * STEP_S * 1000;
                    self.metrics.delays_min.push(ms.saturating_sub(gen_ms) as f64 / 60_000.0);
                    *self.metrics.hops_used.entry(32u8.saturating_sub(hops)).or_default() += 1;
                    let step = ((ms - t0_ms) / (STEP_S * 1000)) as u32;
                    self.metrics.per_msg.push((step, ((ms - t0_ms) % (STEP_S * 1000)) as u32));
                }
                None => self.metrics.per_msg.push((u32::MAX, 0)),
            }
        }
        if let Some(t) = &self.tap {
            self.metrics.tap_hits = t.hits.clone();
        }
        let q = &mut self.metrics.m9;
        q.q_pairs = self.m9_pairs.len() as u64;
        q.q_pairs_got_later = self.m9_pairs.iter().filter(|p| self.got_at.contains_key(p)).count() as u64;
        q.q_pairs_undelivered = self.m9_pairs.iter().filter(|(_, j)| self.delivered[*j].is_none()).count() as u64;
        self.metrics
    }

    /// Diagnostic: for undelivered messages held by a chosen mailbox, connect that mailbox to
    /// the recipient now and report what happens.
    fn debug_dprime(&mut self, end_ms: u64) {
        let ids: HashMap<usize, [u8; 16]> = self.msg_of.iter().map(|(id, j)| (*j, *id)).collect();
        let mut shown = 0;
        for j in 0..self.setup.msgs.len() {
            if self.delivered[j].is_some() || shown >= 3 {
                continue;
            }
            let Some(id) = ids.get(&j).copied() else { continue };
            let m = self.setup.msgs[j].clone();
            let Some(&mb) = m.mb.iter().find(|&&x| self.nodes[x].router.as_ref().is_some_and(|r| r.holds(&id))) else { continue };
            shown += 1;
            let (a, b) = if mb < m.dst { (mb, m.dst) } else { (m.dst, mb) };
            for (k, x) in [a, b].into_iter().enumerate() {
                let _ = k;
                let now = self.node_now(x, end_ms);
                let node = &mut self.nodes[x];
                if let Some(r) = node.router.as_mut() {
                    r.step(Input::LinkDown { link: 0xD0D0 }, now, &mut node.rng);
                    r.step(Input::LinkUp { link: 0xD0D0, frame: FrameSize::S, link_secret: [1; 32], uplink: false, metered: false }, now, &mut node.rng);
                }
            }
            self.links.insert((a as u16, b as u16), LinkState { id: 0xD0D0, keys: [CounterAead::new(SecretBytes::from_array([1; 32])), CounterAead::new(SecretBytes::from_array([2; 32]))], bytes: 0, since: 0 });
            let mut ol = vec![u64::MAX; self.nodes.len()];
            let mut il = vec![u64::MAX; self.nodes.len()];
            let before = self.metrics.tx_by_case.get("Dp").copied().unwrap_or(0);
            self.contact(a, b, end_ms + 5_000, FrameSize::S, &mut ol, &mut il);
            let after = self.metrics.tx_by_case.get("Dp").copied().unwrap_or(0);
            self.links.remove(&(a as u16, b as u16));
            let held = self.nodes[mb].router.as_ref().map(|r| r.stores().held.get(&id).map(|h| format!("{:?} exp {} now {}", h.store, h.stored_expiry_min, end_ms / 60_000))).unwrap_or(None);
            let got = self.got_at.get(&(mb, j)).copied().unwrap_or(0);
            let (pa, pb) = (mb.min(m.dst) as u16, mb.max(m.dst) as u16);
            let met: Vec<usize> = (0..self.cfg.steps).filter(|&s| self.trace.steps[s].binary_search(&(pa, pb)).is_ok()).collect();
            let n_after = met.iter().filter(|&&s| s >= got).count();
            eprintln!("DPRIME msg {j} (sent step {}): mailbox got it at step {got}; mailbox–dst contact steps {} total, {} after that (first {:?}, last {:?})", m.t, met.len(), n_after, met.first(), met.last());
            eprintln!("DPRIME msg {j}: mailbox {mb} dst {}  D' transfers {}  delivered now {}  held {:?}", m.dst, after - before, self.delivered[j].is_some(), held);
        }
    }

    fn contact(&mut self, a: usize, b: usize, step_ms: u64, fsize: FrameSize, out_left: &mut [u64], in_left: &mut [u64]) {
        let fbytes = if fsize == FrameSize::S { 512u64 } else { 1024 };
        let key = (a as u16, b as u16);
        let Some(link) = self.links.get(&key).map(|l| l.id) else { return };
        if self.cfg.diag_tbf || self.cfg.diag_exact {
            for (x, y) in [(a, b), (b, a)] {
                let (tbf, ids) = {
                    let r = self.nodes[y].router.as_ref();
                    (if self.cfg.diag_tbf { r.map(|r| r.diag_tbf()) } else { None }, if self.cfg.diag_exact { r.map(|r| r.held_ids()) } else { None })
                };
                if let Some(r) = self.nodes[x].router.as_mut() {
                    r.diag_set_peer(link, tbf, ids);
                }
            }
        }
        let mode = self.cfg.mode;
        let mut link_left = [SIM_BT_BYTES_PER_STEP; 2];
        let mut dir_bytes = [0u64; 2];
        for _round in 0..10_000 {
            let mut any = false;
            for (d, (x, y)) in [(a, b), (b, a)].into_iter().enumerate() {
                let max = match mode {
                    LinkMode::Unlimited => usize::MAX,
                    LinkMode::BtLink => (link_left[d] / fbytes) as usize,
                    LinkMode::BtDevice => (out_left[x].min(in_left[y]) / fbytes) as usize,
                };
                if max == 0 {
                    continue;
                }
                let now_x = self.node_now(x, step_ms + (dir_bytes[d] * 1000 / SIM_BT_RATE).min(STEP_S * 1000));
                let outs = {
                    let node = &mut self.nodes[x];
                    let Some(r) = node.router.as_mut() else { continue };
                    r.step(Input::Pull { link, max_frames: max.min(4096) }, now_x, &mut node.rng)
                };
                let mut frames = Vec::new();
                self.handle(x, outs, now_x, step_ms, Some((y, link)), &mut frames);
                if frames.is_empty() {
                    continue;
                }
                any = true;
                for pt in frames {
                    dir_bytes[d] += fbytes;
                    match mode {
                        LinkMode::Unlimited => {}
                        LinkMode::BtLink => link_left[d] = link_left[d].saturating_sub(fbytes),
                        LinkMode::BtDevice => {
                            out_left[x] = out_left[x].saturating_sub(fbytes);
                            in_left[y] = in_left[y].saturating_sub(fbytes);
                        }
                    }
                    self.account_frame(&pt, fsize);
                    let mut sealed = pt.clone();
                    if let Some(ls) = self.links.get_mut(&key) {
                        ls.bytes += fbytes;
                        if let Ok((_, tg)) = ls.keys[d].seal(&[], &mut sealed) {
                            sealed.extend_from_slice(&tg);
                        }
                    }
                    if let Some(tp) = &mut self.tap {
                        tp.scan("sealed frame", &sealed, true);
                        tp.scan("opened frame", &pt, false);
                    }
                    let offset = if mode == LinkMode::Unlimited { 0 } else { (dir_bytes[d] * 1000 / SIM_BT_RATE).min(STEP_S * 1000) };
                    let true_at = step_ms + offset;
                    let now_y = self.node_now(y, true_at);
                    let outs = {
                        let node = &mut self.nodes[y];
                        let Some(r) = node.router.as_mut() else { continue };
                        r.step(Input::Frame { link, plaintext: pt }, now_y, &mut node.rng)
                    };
                    let mut back = Vec::new();
                    self.handle(y, outs, now_y, true_at, Some((x, link)), &mut back);
                }
            }
            if !any {
                break;
            }
        }
    }

    fn account_frame(&mut self, pt: &[u8], size: FrameSize) {
        match Frame::decode(size, pt) {
            Ok(Frame::Bundles(..)) => *self.metrics.bytes_by_type.entry("bundle".into()).or_default() += pt.len() as u64 + 16,
            Ok(Frame::Control(body)) => {
                if let Ok(p) = RoutePart::decode(&body) {
                    let name = match p.msg_type {
                        1 => "hello",
                        2 => "ack_offer",
                        3 => "ack_request",
                        4 => "ack_reply",
                        5 => "interest",
                        6 => "summary",
                        7 => "sketch_request",
                        8 => "sketch_reply",
                        9 => "reach",
                        _ => "other",
                    };
                    *self.metrics.bytes_by_type.entry(name.into()).or_default() += pt.len() as u64 + 16;
                    if p.parts == 1 && p.msg_type == 5 {
                        let n = p.data.len() as u64;
                        let e = &mut self.metrics.interest_bytes;
                        *e = (e.0 + n, e.1 + 1, e.2.max(n));
                    }
                    if p.msg_type == 8 && p.part == 0 {
                        let n = u64::from(p.parts) * (size.cap() as u64 - 8);
                        let e = &mut self.metrics.sketch_bytes;
                        *e = (e.0 + n, e.1 + 1, e.2.max(n));
                    }
                }
            }
            _ => {}
        }
    }

    fn gossip(&mut self, a: usize, b: usize) {
        let va = self.nodes[a].router.as_ref().map(|r| r.acks().version).unwrap_or(0);
        let vb = self.nodes[b].router.as_ref().map(|r| r.acks().version).unwrap_or(0);
        if self.gossip_seen.get(&(a as u16, b as u16)) == Some(&(va, vb)) {
            return;
        }
        let ea = self.nodes[a].router.as_ref().map(|r| r.ack_entries()).unwrap_or_default();
        let eb = self.nodes[b].router.as_ref().map(|r| r.ack_entries()).unwrap_or_default();
        if let Some(r) = self.nodes[b].router.as_mut() {
            for (s, e) in ea {
                r.gossip_ack(s, e);
            }
        }
        if let Some(r) = self.nodes[a].router.as_mut() {
            for (s, e) in eb {
                r.gossip_ack(s, e);
            }
        }
        let va = self.nodes[a].router.as_ref().map(|r| r.acks().version).unwrap_or(0);
        let vb = self.nodes[b].router.as_ref().map(|r| r.acks().version).unwrap_or(0);
        self.gossip_seen.insert((a as u16, b as u16), (va, vb));
    }

    fn oracle(&mut self, step_ms: u64) {
        let mut reg: HashMap<[u8; 8], Vec<u32>> = HashMap::new();
        for (i, n) in self.nodes.iter().enumerate() {
            if n.online
                && let Some(r) = n.router.as_ref()
            {
                for t in r.listen_tags() {
                    reg.entry(t).or_default().push(i as u32);
                }
            }
        }
        for i in 0..self.nodes.len() {
            if !self.nodes[i].online {
                continue;
            }
            let now = self.node_now(i, step_ms);
            // E3: look up the commits of held bundles on the ack board; purge by rule (b)
            if self.cfg.acks == AckRule::Production {
                let commits = self.nodes[i].router.as_ref().map(|r| r.held_commits()).unwrap_or_default();
                for c in commits {
                    self.metrics.board_lookups += 1;
                    if let Some(&s) = self.board.get(&c) {
                        self.metrics.board_hits += 1;
                        let node = &mut self.nodes[i];
                        if let Some(r) = node.router.as_mut() {
                            r.step(Input::OracleAck { ack_secret: s }, now, &mut node.rng);
                        }
                    }
                }
            }
            let Some(mut r) = self.nodes[i].router.take() else { continue };
            let handovers = {
                let nodes = &self.nodes;
                let mut lookup = |t: &[u8; 8], id: &[u8; 16]| -> Vec<u32> {
                    reg.get(t).map(|v| v.iter().copied().filter(|&x| x as usize != i && nodes[x as usize].router.as_ref().is_some_and(|rr| !rr.holds(id))).collect()).unwrap_or_default()
                };
                r.oracle_round(now, &mut lookup)
            };
            self.nodes[i].router = Some(r);
            for (target, bundle) in handovers {
                let id = *bundle.bundle_id();
                let commit = bundle.tags()[4];
                if self.msg_of.contains_key(&id) {
                    self.metrics.tx_total += 1;
                    *self.metrics.tx_by_case.entry("Oracle".into()).or_default() += 1;
                }
                let tgt = target as usize;
                let now_t = self.node_now(tgt, step_ms);
                let outs = {
                    let node = &mut self.nodes[tgt];
                    let Some(rt) = node.router.as_mut() else { continue };
                    rt.step(Input::OracleBundle { bundle }, now_t, &mut node.rng)
                };
                let mut f = Vec::new();
                self.handle(tgt, outs, now_t, step_ms, None, &mut f);
                let secret = self.nodes[tgt].router.as_ref().and_then(|rt| rt.ack_secret(&commit));
                if let Some(s) = secret {
                    let node = &mut self.nodes[i];
                    if let Some(rg) = node.router.as_mut() {
                        rg.step(Input::OracleAck { ack_secret: s }, now, &mut node.rng);
                    }
                }
            }
        }
    }
}
