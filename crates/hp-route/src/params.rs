//! `RouteParams` (spec §11.1). The production constructor reads `hp_wire::consts` only; other
//! values can be set only with the `sim` feature (brief decision 6).

use hp_wire::consts::*;

/// M5a: after which cases a link that ends too early gives one copy back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyBack {
    Never,
    /// L: the peer was a neighbour of the recipient.
    L,
    /// L and F.
    Both,
}

/// HLD §9.1, M2 §7.2: whoever hands on somebody else's bundle that still has the hop count it started
/// with takes one off in one case of so many, by lot, and its author never does. Counted from the first
/// hand-over on, the byte named the author to every neighbour (`docs/reports/spec-audit.md`, 5).
/// Node-local. *Provisional, for orch.*
pub(crate) const FIRST_HOP_ONE_IN: u32 = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteParams {
    pub(crate) min_postage_msg: u8,
    pub(crate) min_postage_symbol: u8,
    pub(crate) spray_copies: u8,
    pub(crate) spray_copies_priority: u8,
    pub(crate) hops_initial: u8,
    pub(crate) heard_bits_log2: u8,
    pub(crate) bucket_s: u64,
    pub(crate) buckets: usize,
    pub(crate) useful: usize,
    pub(crate) focus_margin: usize,
    pub(crate) reach_saturation_pct: u32,
    pub(crate) ack_offer_max: usize,
    pub(crate) ack_requests_max: usize,
    pub(crate) ack_requests_link: u32,
    pub(crate) ack_requests_strangers: u32,
    pub(crate) ack_table_max: usize,
    pub(crate) summary_max: usize,
    pub(crate) own_quota: u64,
    pub(crate) relay_quota: u64,
    pub(crate) mailbox_owner_quota: u64,
    pub(crate) mailbox_total_quota: u64,
    /// M4 §6.3: bytes held per reserved invite tag at an anchor (`INVITE_TAG_QUOTA`, N7).
    pub(crate) invite_tag_quota: u64,
    /// M4 §6.1: bytes held per client at an anchor, outside its reserved tags
    /// (`ANCHOR_HOLD_QUOTA`).
    pub(crate) anchor_hold_quota: u64,
    pub(crate) token_burst: u32,
    pub(crate) token_rate_m: u32,
    pub(crate) token_rate_s: u32,
    pub(crate) mix_delay_min_ms: u64,
    pub(crate) mix_delay_max_ms: u64,
    pub(crate) reevaluate_ms: u64,
    pub(crate) reach_min_interval_ms: u64,
    pub(crate) sketch_cache_ms: u64,
    pub(crate) listen_epochs: u64,
    pub(crate) hold_epochs: u64,
    pub(crate) mailbox_hold_ms: u64,
    /// The longest a relay keeps a foreign bundle, from its arrival (M5a §5.3).
    pub(crate) relay_hold_ms: u64,
    /// Diagnostic, simulator only (off in production): at each heard-sketch rotation, re-learn
    /// the interest filters of neighbours still connected into the new bucket.
    pub(crate) relearn_standing: bool,
    pub(crate) ack_push_max: usize,
    pub(crate) ack_gossip_max: usize,
    pub(crate) gossip_life_ms: u64,
    /// E4 diagnostic, simulator only: no `received_from` skip for case F.
    pub(crate) focus_no_received_skip: bool,
    /// Diagnostic, simulator only: leave the account tag out of the interest filter.
    pub(crate) diag_no_account_in_filter: bool,
    /// F2 diagnostics, simulator only: (5) the spike's timestamped sketch; (6) an exact summary
    /// vector (supplied by the simulator).
    pub(crate) diag_tbf: bool,
    pub(crate) diag_exact_summary: bool,
    /// Case D keeps the last copy until its ack or its expiry (F2 (7), adopted by the
    /// run-2 decision rule). Production: on.
    pub(crate) diag_keep_last: bool,
    /// F3: a case-G transfer costs a spray token (`copies − 1` while above 1; the last copy is
    /// never dropped).
    pub(crate) g_costs_token: bool,
    /// Check-6 diagnostic, simulator only: focus (case F) only when the peer heard a tag in its
    /// current bucket (recency 0).
    pub(crate) diag_focus_fresh: bool,
    /// Check-6 diagnostic (d), simulator only: focus considers the device tag (slot 0) only.
    pub(crate) diag_focus_dev_only: bool,
    /// G1 (production): the summary vector also lists bundle_ids this node released by a
    /// transfer in the last `SUMMARY_RELEASED_S` (after the held ones, within `summary_max`), so
    /// case S skips a hand-back to any earlier holder. Off only as a simulator comparison.
    pub(crate) summary_released: bool,
    pub(crate) summary_released_ms: u64,
    /// G2 (h), in production since M5a: a heard-sketch bucket fuller than this percentage counts as
    /// unknown, in both the own and the peer's sketch. `None` only as a simulator comparison.
    pub(crate) sketch_guard_pct: Option<u32>,
    /// M5a: the limits of an interest filter, ours and a peer's. Off only as a simulator comparison.
    pub(crate) interest_limits: bool,
    /// M3 router changes (spec §14 item 4), on in production; switchable in the simulator to
    /// measure each one: (d′) summary test skipped for fresh foreign bundles, (f) foreign bundles
    /// decided on arrival, (h) "sent since" expiry, and the (e) re-queue on a newer summary.
    pub(crate) m3_dprime: bool,
    /// M4 (C2): an own bundle not yet sent on any link skips the summary Bloom test.
    pub(crate) m4_unsent_skips_summary: bool,
    /// M4c decision 5 (the owner, 2026-12-12): an own bundle queued after a link's plan, or offered
    /// again after a refusal, goes in its class's place in the own queue instead of at the back,
    /// and ahead of the plan's case-R spray copies. Only the order of this router's own queue.
    pub(crate) m4c_late_own_first: bool,
    /// M4 latency pass (stand-in 2026-12-03, provisional for orch): contact step 4 skips what the
    /// peer's last summary lists, as the plan does. Step 4 runs on every new interest; once a
    /// summary has arrived (and cleared "sent since"), it offered every case-D bundle again.
    pub(crate) m4_step4_reads_summary: bool,
    /// M4 §15.33 (4d, orch 2026-12-10): when a summary arrives, a bundle sent on that link less
    /// than this long ago that the summary does not list keeps its "sent since summary" mark: the
    /// peer built that summary before the bundle reached it (one round trip). It is offered again
    /// only if a later summary lacks it too, or when the mark expires (h). 0 = the old behaviour.
    pub(crate) m4_summary_race_ms: u64,
    /// M4 (C2): copies handed over by L, F and R are deleted only once the peer's next summary
    /// lists them; otherwise (or when the link ends first) they are restored.
    pub(crate) m4_deferred_delete: bool,
    /// Variant under measurement: a link that ends before the confirming summary restores the
    /// handed copies (orch's rule) or counts them as delivered (the M3 behaviour).
    pub(crate) m4_dd_restore_on_down: bool,
    /// M5a: a pull takes no more bundles than the peer's token bucket has room for (bound links
    /// have no limit). The rest stay queued here, unmarked, so a link that ends takes nothing
    /// with it that never left.
    pub(crate) m5_pull_paced: bool,
    /// M5a (orch, issue #1): a bundle whose last copies go over by L or F stays with its holder,
    /// whoever that is, with 0 copies: only case D still sends it, until it is acknowledged or
    /// expires. The same for the author and for every relay (HLD §9, origin ambiguity).
    pub(crate) m5_stays: bool,
    /// M5a: when the link ends before the peer confirmed that hand-over, the holder has one copy
    /// again (not all: that is `m4_dd_restore_on_down`). After L only: most radio contacts end before
    /// the peer's next summary, so after F too nearly every hand-over left a copy at both ends, and
    /// A1 at 30 % online was over its limit of traffic (M4-net §14.1).
    pub(crate) m5_copy_back: CopyBack,
    /// M5a (orch, issue #1): on a new link, contact step 4 keeps what was there before the link until
    /// the peer's first summary has come, at most `FIRST_SUMMARY_WAIT`.
    pub(crate) m5_first_summary: bool,
    /// M5a (stand-in, issue #1): a peer's summary counts for an own bundle as for a relayed one,
    /// but for D and D′; and the filters in `Summary` and `AckOffer` fill their frame and are padded, so
    /// that false positives are rare and the counts tell no device from another.
    pub(crate) m5_alike: bool,
    /// M4 (C2): a paused node announces `store_free_kib` = 0 in `Hello`; toward a peer at 0,
    /// senders skip L, G, R and F (D and D′ stay).
    pub(crate) m4_announce_full: bool,
    pub(crate) m3_f: bool,
    pub(crate) m3_h: bool,
    pub(crate) m3_e_requeue: bool,
    /// (h) only on M-frame links (LAN/QUIC): on Bluetooth (S frames, 2 tokens/s) the expiry's
    /// re-offers spent the receiver's tokens and cost A1 3.3 points (bisect, orchestrator
    /// decision). Production: on.
    pub(crate) m3_h_m_only: bool,
    /// M4 §7.1: the receiver names bundles it refused for want of tokens (`Refused`). Production: on.
    pub(crate) m4_refusal_signal: bool,
}

impl RouteParams {
    /// The production values (spec §11): every field from `hp_wire::consts`.
    pub fn production() -> Self {
        Self {
            min_postage_msg: POSTAGE_BITS_MSG,
            min_postage_symbol: POSTAGE_BITS_SYMBOL,
            spray_copies: SPRAY_COPIES,
            spray_copies_priority: SPRAY_COPIES_PRIORITY,
            hops_initial: BUNDLE_HOPS_INITIAL,
            heard_bits_log2: HEARD_BITS.trailing_zeros() as u8,
            bucket_s: HEARD_BUCKET.as_secs(),
            buckets: HEARD_BUCKET_COUNT as usize,
            useful: HEARD_BUCKET_USEFUL as usize,
            focus_margin: FOCUS_MARGIN as usize,
            reach_saturation_pct: u32::from(REACH_SATURATION),
            ack_offer_max: ACK_OFFER_MAX as usize,
            ack_requests_max: ACK_REQUESTS_MAX as usize,
            ack_requests_link: ACK_REQUESTS_LINK,
            ack_requests_strangers: ACK_REQUESTS_STRANGERS,
            ack_table_max: ACK_TABLE_MAX as usize,
            summary_max: SUMMARY_MAX as usize,
            own_quota: OWN_STORE_MAX,
            relay_quota: RELAY_STORE_DEFAULT,
            mailbox_owner_quota: MAILBOX_QUOTA_PER_OWNER,
            mailbox_total_quota: MAILBOX_TOTAL_CAP_PHONE,
            invite_tag_quota: INVITE_TAG_QUOTA,
            anchor_hold_quota: ANCHOR_HOLD_QUOTA,
            token_burst: TOKEN_BURST,
            token_rate_m: TOKEN_RATE_M,
            token_rate_s: TOKEN_RATE_S,
            mix_delay_min_ms: MIX_DELAY_MIN.as_millis() as u64,
            mix_delay_max_ms: MIX_DELAY_MAX.as_millis() as u64,
            reevaluate_ms: CONTACT_REEVALUATE.as_millis() as u64,
            reach_min_interval_ms: REACH_MIN_INTERVAL.as_millis() as u64,
            sketch_cache_ms: SKETCH_CACHE.as_millis() as u64,
            listen_epochs: u64::from(TAG_LISTEN_EPOCHS),
            hold_epochs: u64::from(MAILBOX_HOLD_EPOCHS),
            mailbox_hold_ms: BUNDLE_MAX_LIFETIME_MAILBOX.as_millis() as u64,
            relay_hold_ms: BUNDLE_MAX_LIFETIME.as_millis() as u64,
            relearn_standing: false,
            ack_push_max: ACK_PUSH_MAX as usize,
            ack_gossip_max: ACK_GOSSIP_MAX as usize,
            gossip_life_ms: BUNDLE_MAX_LIFETIME.as_millis() as u64,
            focus_no_received_skip: false,
            diag_no_account_in_filter: false,
            diag_tbf: false,
            diag_exact_summary: false,
            diag_keep_last: true,
            g_costs_token: true,
            diag_focus_fresh: false,
            diag_focus_dev_only: false,
            summary_released: true,
            summary_released_ms: SUMMARY_RELEASED_S * 1000,
            sketch_guard_pct: Some(u32::from(HEARD_SATURATION)),
            interest_limits: true,
            m3_dprime: true,
            m4_unsent_skips_summary: true,
            m4c_late_own_first: true,
            m4_step4_reads_summary: true,
            m4_summary_race_ms: 2_000,
            m4_deferred_delete: true,
            // orch (C2): a link drop counts as delivered; "restore on drop" gave 99.7% at 1.9x tx
            m4_dd_restore_on_down: false,
            m4_announce_full: true,
            m5_pull_paced: true,
            m5_stays: true,
            m5_copy_back: CopyBack::L,
            m5_first_summary: true,
            m5_alike: true,
            m3_f: true,
            // (h) off for M3 (orchestrator): on LAN links it broke relaying through a node that had
            // been paused (two_nodes::a_paused_relay_carries_only_its_own_traffic). M4 item.
            m3_h: false,
            m3_e_requeue: true,
            m3_h_m_only: true,
            m4_refusal_signal: true,
        }
    }

    pub fn min_postage(&self, symbol: bool) -> u8 {
        if symbol { self.min_postage_symbol } else { self.min_postage_msg }
    }
    pub fn spray_copies(&self, priority: u8) -> u8 {
        if priority == 0 { self.spray_copies_priority } else { self.spray_copies }
    }
    pub fn hops_initial(&self) -> u8 {
        self.hops_initial
    }

    /// Simulator only: switch the M3 router changes off one by one (A1 bisect).
    #[cfg(feature = "sim")]
    /// Each flag can only switch a production change off (the production value stays the default).
    pub fn with_m3(mut self, dprime: bool, f: bool, h: bool, e_requeue: bool) -> Self {
        self.m3_dprime &= dprime;
        self.m3_f &= f;
        self.m3_h &= h;
        self.m3_e_requeue &= e_requeue;
        self
    }
    /// Simulator only: turn (h) on again (it is off in production for M3).
    #[cfg(feature = "sim")]
    pub fn with_m3_h_on(mut self) -> Self {
        self.m3_h = true;
        self
    }
    /// Simulator only: the M4 deferred delete off (before/after comparison).
    #[cfg(feature = "sim")]
    pub fn with_deferred_delete(mut self, on: bool) -> Self {
        self.m4_deferred_delete = on;
        self
    }
    /// Simulator only: the "paused = no free store" announcement off (tests of deferred delete
    /// alone).
    #[cfg(feature = "sim")]
    pub fn with_announce_full(mut self, on: bool) -> Self {
        self.m4_announce_full = on;
        self
    }
    /// Simulator only: orch's first rule, where a link drop restores handed copies (measured:
    /// 99.7% delivered at about 1.9x tx; not adopted).
    #[cfg(feature = "sim")]
    pub fn with_dd_restore_on_down(mut self, on: bool) -> Self {
        self.m4_dd_restore_on_down = on;
        self
    }
    /// Simulator only: bundles stay with their holder after L and F, and one copy comes back when
    /// the link ends too early (before/after comparison).
    #[cfg(feature = "sim")]
    pub fn with_stays(mut self, on: bool, copy_back: CopyBack) -> Self {
        self.m5_stays = on;
        self.m5_copy_back = copy_back;
        self
    }
    /// Simulator only: contact step 4 does not wait for the peer's first summary (before/after
    /// comparison).
    #[cfg(feature = "sim")]
    pub fn with_first_summary(mut self, on: bool) -> Self {
        self.m5_first_summary = on;
        self
    }
    /// Simulator only: own bundles skip a stranger's summary and filters are as small as they can
    /// be, as before M5a (before/after comparison).
    #[cfg(feature = "sim")]
    pub fn with_alike(mut self, on: bool) -> Self {
        self.m5_alike = on;
        self
    }
    /// Simulator only: pulls not limited by the peer's token bucket (before/after comparison).
    #[cfg(feature = "sim")]
    pub fn with_pull_paced(mut self, on: bool) -> Self {
        self.m5_pull_paced = on;
        self
    }
    /// Simulator only: the M4 refusal signal off (before/after comparison).
    #[cfg(feature = "sim")]
    /// M4c decision 5, for comparisons: off appends late own bundles at the back (before M4c).
    pub fn with_late_own_first(mut self, on: bool) -> Self {
        self.m4c_late_own_first = on;
        self
    }

    /// The relay store's quota alone: a phone's is smaller than `RELAY_STORE_DEFAULT`.
    pub fn with_relay_quota(mut self, relay: u64) -> Self {
        self.relay_quota = relay;
        self
    }

    pub fn with_refusal_signal(mut self, on: bool) -> Self {
        self.m4_refusal_signal = on;
        self
    }
    /// Simulator only: (h) on M-frame links only (proposal under measurement).
    #[cfg(feature = "sim")]
    pub fn with_m3_h_m_only(mut self, on: bool) -> Self {
        self.m3_h_m_only = on;
        self
    }
    /// Simulator only: minimum postage bits (spec Q6).
    #[cfg(feature = "sim")]
    pub fn with_min_postage(mut self, msg: u8, symbol: u8) -> Self {
        self.min_postage_msg = msg;
        self.min_postage_symbol = symbol;
        self
    }
    /// Simulator only, diagnostic: re-learn standing neighbours at each sketch rotation.
    #[cfg(feature = "sim")]
    pub fn with_relearn_standing(mut self, on: bool) -> Self {
        self.relearn_standing = on;
        self
    }
    /// E4 diagnostics, simulator only: usefulness (buckets accepted, production 2), the
    /// re-evaluation interval, the mix delay, and focus without the `received_from` skip.
    #[cfg(feature = "sim")]
    pub fn with_diag(mut self, useful: usize, reevaluate_ms: u64, mix_ms: (u64, u64), focus_no_received_skip: bool) -> Self {
        self.useful = useful;
        self.reevaluate_ms = reevaluate_ms;
        self.mix_delay_min_ms = mix_ms.0;
        self.mix_delay_max_ms = mix_ms.1;
        self.focus_no_received_skip = focus_no_received_skip;
        self
    }
    /// Diagnostic, simulator only: interest filter without the account tag.
    #[cfg(feature = "sim")]
    pub fn with_no_account_in_filter(mut self, on: bool) -> Self {
        self.diag_no_account_in_filter = on;
        self
    }
    /// F2 diagnostics, simulator only.
    #[cfg(feature = "sim")]
    pub fn with_f2(mut self, tbf: bool, exact_summary: bool, keep_last: bool) -> Self {
        self.diag_tbf = tbf;
        self.diag_exact_summary = exact_summary;
        self.diag_keep_last = keep_last;
        self
    }
    /// F3 switch, simulator only (the production value is fixed after the run).
    #[cfg(feature = "sim")]
    pub fn with_focus_diag(mut self, margin: usize, only_fresh: bool) -> Self {
        self.focus_margin = margin;
        self.diag_focus_fresh = only_fresh;
        self
    }
    #[cfg(feature = "sim")]
    pub fn with_scale_diag(mut self, focus_dev_only: bool, no_revisit: bool) -> Self {
        self.diag_focus_dev_only = focus_dev_only;
        self.summary_released = no_revisit;
        self
    }
    /// M5a: a router that takes any interest filter, however full.
    #[cfg(feature = "sim")]
    pub fn with_interest_limits(mut self, on: bool) -> Self {
        self.interest_limits = on;
        self
    }
    /// G2 (h): the saturation guard at another percentage, or off.
    #[cfg(feature = "sim")]
    pub fn with_sketch_diag(mut self, guard_pct: Option<u32>) -> Self {
        self.sketch_guard_pct = guard_pct;
        self
    }
    #[cfg(feature = "sim")]
    pub fn with_g_costs_token(mut self, on: bool) -> Self {
        self.g_costs_token = on;
        self
    }
    pub fn diag_tbf(&self) -> bool {
        self.diag_tbf
    }
    pub fn diag_exact_summary(&self) -> bool {
        self.diag_exact_summary
    }
    /// Simulator only: store quotas (spec Q8; checks 3, 4, 7).
    #[cfg(feature = "sim")]
    pub fn with_quotas(mut self, own: u64, relay: u64, mailbox_owner: u64, mailbox_total: u64) -> Self {
        self.own_quota = own;
        self.relay_quota = relay;
        self.mailbox_owner_quota = mailbox_owner;
        self.mailbox_total_quota = mailbox_total;
        self
    }
    /// Simulator and tests only: the per-reserved-tag quota (M4 §6.3).
    #[cfg(feature = "sim")]
    pub fn with_invite_tag_quota(mut self, bytes: u64) -> Self {
        self.invite_tag_quota = bytes;
        self
    }
    /// Simulator and tests only: the per-client anchor hold quota (M4 §6.1).
    #[cfg(feature = "sim")]
    pub fn with_anchor_hold_quota(mut self, bytes: u64) -> Self {
        self.anchor_hold_quota = bytes;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_values() {
        let p = RouteParams::production();
        assert_eq!((p.min_postage_msg, p.min_postage_symbol), (22, 16));
        assert_eq!((p.spray_copies, p.spray_copies_priority, p.hops_initial), (8, 12, 32));
        assert_eq!(p.heard_bits_log2, 15, "sketch unfolded at 2^15 on every link (G3)");
        assert_eq!((p.bucket_s, p.buckets, p.useful, p.focus_margin), (1800, 4, 2, 0));
        assert_eq!(p.reach_saturation_pct, 50);
        assert_eq!((p.ack_offer_max, p.ack_requests_max, p.ack_table_max, p.summary_max), (400, 64, 50_000, 2000));
        assert_eq!((p.own_quota, p.relay_quota, p.mailbox_owner_quota, p.mailbox_total_quota), (50 << 20, 200 << 20, 100 << 20, 1 << 30));
        assert_eq!((p.token_burst, p.token_rate_m, p.token_rate_s), (64, 8, 2));
        assert_eq!((p.mix_delay_min_ms, p.mix_delay_max_ms), (200, 2000));
        assert_eq!((p.reevaluate_ms, p.reach_min_interval_ms, p.sketch_cache_ms), (30_000, 20_000, 300_000));
        assert_eq!((p.listen_epochs, p.hold_epochs), (4, 31));
        assert_eq!((p.mailbox_hold_ms, p.relay_hold_ms), (30 * 86_400_000, 72 * 3_600_000));
        assert!(!p.relearn_standing && !p.focus_no_received_skip);
        assert!(p.diag_keep_last && !p.diag_tbf && !p.diag_exact_summary, "case D keeps the last copy (F2 (7))");
        assert!(p.g_costs_token, "case G costs a spray token (F3)");
        assert!(!p.diag_focus_fresh && !p.diag_focus_dev_only);
        assert!(p.sketch_guard_pct == Some(35) && p.interest_limits, "no filter that is nearly full counts (M5a)");
        assert!(p.summary_released && p.summary_released_ms == 6 * 3600 * 1000, "summary lists released ids (G1)");
        assert_eq!((p.ack_push_max, p.ack_gossip_max, p.gossip_life_ms), (64, 20_000, 72 * 3_600_000));
        assert!(p.m3_dprime && p.m3_f && p.m3_e_requeue, "M3 router changes (d′) (f) (e) on");
        assert!(!p.m3_h, "(h) off for M3: it broke relaying through a paused node on LAN links");
        assert!(p.m3_h_m_only, "(h) on M-frame links only (A1 bisect)");
        assert!(p.m4_refusal_signal, "M4 §7.1 refusal signal on");
        assert!(p.m4_unsent_skips_summary, "M4: unsent own bundles skip the summary Bloom test");
        assert!(p.m4c_late_own_first, "M4c decision 5: a late own bundle goes ahead of the plan's spray copies");
        assert!(p.m5_first_summary, "M5a: a new link waits for the peer's first summary");
        assert!(p.m5_alike, "M5a: a stranger's summary counts for an own bundle as for a relayed one");
        assert!(p.m4_step4_reads_summary, "M4: contact step 4 skips what the peer's summary lists");
        assert_eq!(p.m4_summary_race_ms, 2_000, "M4 §15.33: a bundle sent within 2 s of a summary that misses it keeps its mark");
        assert!(p.m4_deferred_delete, "M4: deferred delete of handed-over copies");
        assert!(!p.m4_dd_restore_on_down, "M4: a link drop counts a handover as delivered");
        assert!(p.m4_announce_full, "M4: a paused node announces no free store");
        assert!(p.m5_pull_paced, "M5a: a pull takes no more than the peer's bucket has room for");
        assert!(p.m5_stays, "M5a: a bundle handed over whole by L or F stays with its holder for its recipient (orch, 2026-12-23)");
        assert_eq!(p.m5_copy_back, CopyBack::L, "M5a: a copy comes back after L only: after F too, A1 at 30 % online takes 28.0 tx a message, over its limit of 27");
    }
}
