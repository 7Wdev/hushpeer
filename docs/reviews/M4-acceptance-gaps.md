# M4 acceptance: evidence and gaps (implementor, 2026-12-08)

Brief `docs/briefs/M4-net.md` step 3, read with the spec's adapted list (`docs/spec/M4-net.md` §9.2, N1). Tree at ea5f47b. Each item gives the evidence in the repository and what is missing. No code changes; nothing was re-run for this document beyond the review of the same day (`M4-stand-in-review.md`: Windows 78/0, WSL 70/0, clippy clean).

Legend: **covered** (a test or recorded run shows it), **partial** (part of the item, or a different setting), **missing** (no evidence).

## Summary

| # | Item | Status | Main gap |
|---|---|---|---|
| 1 | No manual configuration (tiers 3/4, presence) | partial | No real cross-network run (N1: sim instead); friend Phase 2 pending |
| 2 | Symmetric NAT → peer relay | covered (sim) | Real symmetric network not available |
| 3 | Offline first contact (§7.5) | partial | The exact scenario (B offline too, A back through a *different* relay, B back for the reply) has no test |
| 4 | Invites | partial | Single-use reject and revocation shown at the identity layer only; "three accounts through one reusable link" not tested; no two-process PC run for reusable links |
| 5 | Abuse, 10 000 junk requests | missing | No test; `ANCHOR_HOLD_QUOTA` not enforced (review finding 3) |
| 6 | Blocking, survives phrase recovery | partial | "Presence lookups fail" not shown (needs an injected clock past `AKS_OLD_LISTEN`) |
| 7 | M3 carry-overs | partial | A1 not re-run since the latency pass changed the router |
| 8 | Regression and tooling | partial | Fuzz: no target for the backup blob; `content_object` not re-run since `LINK_BINDING`; router mappings cannot be listed |
| 9 | Benchmarks (PC and phone) | missing | No M4 benchmark in `hp-bench`; nothing on the phone |

## 1. No manual configuration

Brief: the PC (home) and the phone (mobile data) connect via tier 3 with a relay, via tier 4 without one in ≤ 40 s, and warm presence lookups take ≤ 1 s. Spec N1 replaces the real two-network run with the NAT sim, plus real runs "when a reachable network exists".

- **Presence, covered.** Live DHT, PC, two nodes, 20 runs: found 20/20, lookup median 268 ms, p95 419 ms (spec §13 item 3).
- **Tier 4 ≤ 40 s, covered in the sim.** `hp-netsim/tests/matrix.rs::nat_matrix_without_a_relay`, plus `one_sided_knock_needs_the_targets_punch` (spec §14.4).
- **Tier 3 with a relay, covered in the sim.** `tier3.rs::tier_3_punch_through_the_targets_anchor`; `matrix.rs::nat_matrix_with_a_relay`.
- **Real networks, partial:**
  - PC-only live runs: two `hp-cli --internet` on the live DHT, 20/20 each way (§14.2).
  - Single-use invites over the internet: contact in 10–16 s, re-link in 8–16 s (§14.3).
  - PC ↔ phone on Wi-Fi, 13 runs (§14.2): these hairpin at the home router and do not cross the internet.
  - The knock across two networks: only the S1 spike, 17/20, median 5.9 s (`docs/spikes/dht-punch.md`).
- **Missing:**
  - Any M4-build run across two real networks. Friend test Phase 2, run 2, waits on orch (HANDOFF "Friend test Phase 2").
  - Tier 3 has never run on a real network.
  - The gym package (`tools/phone/gym/`) was dry-run only.

## 2. Symmetric NAT falls back to the peer relay

- **Covered (sim):**
  - `tier5.rs::symmetric_to_symmetric_connects_through_the_relay`;
  - `matrix.rs::nat_matrix_with_a_relay` (every pair tiers 3/4 cannot reach connects through tier 5; orch's C2 rule, §14.5–14.6);
  - `anchors.rs::a_client_behind_a_symmetric_nat_anchors_to_a_relay`;
  - `app.rs::latency_relink_through_a_relay_behind_symmetric_nats` (ignored latency harness).
- **Missing:** a real symmetric network (none available, N1).

## 3. Offline first contact (§7.5)

Required:
- A creates an invite and goes offline;
- B opens the link, sends a request **and a message**, and goes offline;
- A returns **through a different relay** and receives both;
- B returns and receives A's reply;
- then the same with no relays, both online, through tier 4.

- **Partial:**
  - `app.rs::a_reusable_invite_works_while_the_inviter_is_offline`: A caches the bundle at R and goes offline; B fetches it and its request is held at R; A returns (same relay) and accepts; contact and a message. **B stays online**, A returns through the **same** relay, and B sends no first message with the request.
  - `app.rs::a_single_use_bundle_is_fetched_from_the_dht_while_the_inviter_is_offline`: no relay; A offline; B fetches the bundle from the DHT; A returns and the knock links them. That is the tier-4 variant, though there A is offline first, not "both online".
  - `app.rs::invite_and_chat_over_the_simulated_internet`: both online, the single-use invite's knock (tier 4).
  - `app.rs::an_anchor_holds_a_message_for_an_offline_client` and `a_sender_finds_the_anchor_through_the_tag_directory`: held delivery to a client that comes back (0.5–1.2 s after its return).
- **Missing:** one sim test of the full sequence, with B offline after sending, the request carrying a first message, A back through a different relay (A's new anchor must collect what the old one holds, via `IH_held`), and B back for the reply.

## 4. Invites

- **A second single-use request is rejected, partial.**
  - `hp-identity/tests/identity.rs` (around line 166): the same request again gets the same acknowledgement; another requester is rejected and not even decrypted.
  - No end-to-end test over the network (two joiners on one single-use link).
- **Three accounts through one reusable link, each confirmed, partial.**
  - `hp-node/tests/two_nodes.rs::a_reusable_invite_serves_a_second_opener`: two openers (B, C), each accepted, on the LAN.
  - Over the internet, `a_reusable_invite_works_while_the_inviter_is_offline` has one opener.
  - Missing: three accounts, and an internet run.
- **After revocation a fourth request fails, partial.**
  - `identity.rs` (around line 222): `revoke_invite`, then a request fails at the identity layer.
  - `app.rs::a_revoked_invite_is_dropped_at_the_anchor`: the anchor no longer serves the bundle.
  - Router test `a_revoked_invite_tag_purges_the_requests_held_for_it`.
  - Missing: an end-to-end "fourth request fails" after three accepted ones.
- **Tap, covered (sim).** `app.rs::a_reusable_link_requester_never_sees_the_inviters_address_before_acceptance`:
  - checks datagram sources, DHT answers outside the relay swarm, punch requests, and `own_off_anchor` = 0;
  - router tests `private_tags_are_shown_only_on_their_links` and `an_own_bundle_on_a_private_tag_from_another_link_is_carried_to_the_anchor_first`;
  - interpretation accepted by orch, pending the owner (§15.4).
  - "Net messages" are covered by reasoning (the only address-carrying ones are `PunchForward` and the probes) plus the punch check, not by a tap on decoded net messages.
- **Two-process `hp-node` run on the PC (§9.2 item 4), partial.** Single-use invites only (§14.3). No reusable-link or revocation run.

## 5. Abuse: 10 000 junk requests while the inviter is offline

Required: a request with a mutual-contact proof is delivered on return; a stranger's is delivered within its escalation schedule; held ordinary messages are unaffected (separate quota); protected mode triggers.

- **Missing: no test.**
- **Building blocks that exist:**
  - `INVITE_TAG_QUOTA` with N7 eviction at anchors (§15.5; `store.rs::make_room_on_tag`);
  - the requester's re-send schedule, `app.rs::an_unacknowledged_request_is_sent_again_with_more_work_after_6_hours` (§15.7);
  - protected mode republishing the rebuilt bundle, `anchors.rs::a_changed_invite_bundle_is_cached_again_and_its_tag_is_reserved`;
  - the M1 lanes and flood detector (unit tests in `hp-identity`).
- **Blocking the "unaffected" claim:** `ANCHOR_HOLD_QUOTA` is not enforced, and anchor holds share the relay store (review finding 3; orch decision: a separate anchor-hold store, forwarded by case D only).
- **Also open:** a single-use request is never escalated; reusable re-sends never stop after revocation (§15.7 "Not done").

## 6. Blocking

- **Covered:** `app.rs::a_block_rotates_the_keys_and_cuts_the_blocked_account_off`. Keys rotate; the remaining contact still talks both ways; the blocked account's message is not shown within 20 s (§15.6).
- **Covered:** `app.rs::a_block_survives_phrase_recovery_through_the_backup_at_the_anchor`, which yields `BackupRestored { blocked: 1 }` (§15.8). The `hp-identity` backup unit tests cover seal, round trip and strict decoding.
- **Missing:**
  - "Its presence lookups fail": needs an injected clock past `AKS_OLD_LISTEN` and the old record's lapse (§15.6 "Not covered").
  - That remaining contacts address the device with the new tags.
  - Restore after several weekly posts to several anchors.
  - An anchor restart: its cache is in memory (owner decision; durable storage waits for M5).
- **Not shown:** the §9.2 item 6 "`hp-node`" variant, outside the sim.

## 7. M3 carry-overs

- **Refusal signal before and after, covered.** Router test: 100/100 within 25 s with the signal, against 64/100 without. PC↔phone LAN p95 3.5–8.6 s with the signal, against 25–29 s without; 2 runs per variant (§13 item 1).
- **§7.2 "sendable but not queued", covered.** Found, fixed, then reverted as no gain, and judged harmless (§13 item 2).
- **A1 gates, partial.**
  - Last measured at C2 with BtDevice: 98.2 % / 28.9 tx, 99.2 % / 30.6, 99.6 % / 24.7 (§14.1).
  - Since then the router has changed in ways A1 can see:
    - the (d′) rule for case D (§15.16);
    - contact step 4 reading the summary (§15.13);
    - "send first, stamp later" and the parking;
    - the cloak and private tags;
    - the anchor quota.
  - §15.16 states "the A1 runs were not repeated". **A1 must be re-run on the current tree.**
- **Open:** the paused-relay test was intermittent, about 1 in 10 full-suite runs (§13 item 2). The review's runs passed.

## 8. Regression and tooling

- **Covered:**
  - all earlier tests, Windows (78 groups) and WSL (70 groups), at b6bf82d;
  - clippy `-D warnings` on all `hp-*` crates.
- **Fuzz, partial:**
  - Run for 10 min in WSL:
    - `net_msg`: 253.8 M runs;
    - `route_msg`, for the new `Refused`: 99.6 M runs (§14.6, C2 batch);
    - `postage_search`: 123.5 M runs (review).
  - Missing: a fuzz target for the backup blob (`hp_identity::backup::Backup::decode`, a new format that arrives from the network).
  - Missing: a 10-min run of `content_object` since `LINK_BINDING` 0x14 was added (the target already parses `Content`).
  - Missing: a recorded M4-era run of the DHT-facing targets (`presence_sealed`, `presence_plain`) since the C1 changes.
  - The invite DHT pieces have no format of their own (raw slices, the AEAD decides), so no target is needed.
- **Port mappings, partial.** Every run removes its own mapping, and a graceful `hp-cli` shutdown logs `unmapped ok`. But the home router does not answer `GetGenericPortMappingEntry` (`cleanup.md`, correction of 2026-12-01). So §9.2's "the test lists the router's `hushpeer` entries at the end" cannot be met as written. Only the remove call's result and the 2 h lease are evidence. Needs an orch decision on the wording.
- **`cleanup.md` current, partial.**
  - Outstanding: the two inbound "Python" firewall rules from spike S1, and the repository executables' firewall rules (removal needs elevated PowerShell by the owner).
  - The Phase 2 hard-stopped owner instance's mappings expired by their leases.
  - The phone's `/data/local/tmp` was last checked clean after the implementor's runs (2026-12-01/02). It must be checked again at the end.

## 9. Benchmarks (PC and phone)

Required: start-up to "reachable", presence publish and lookup, time to connect per tier, relay throughput.

- **Missing: no M4 section in `hp-bench`** (its modules are `m1a`, `m1b`, `m2`). Nothing measured on the phone.
- **Numbers that exist elsewhere** (not benchmarks):
  - presence publish median 3.3 s and lookup 268 ms (§13);
  - `RELAY_POW_BITS` = 11, about 43 s on the PC (§13 item 6);
  - per-tier connect times from the latency harness (`app.rs` ignored tests, §15.9–§15.17: sim, with seeded delay and loss models and phone CPU models);
  - the minter on the S24 Ultra (`docs/spikes/gpu-mint.md`, `docs/spikes/mint-calib.md`).
- **Not measured anywhere:** start-up to "reachable", and relay throughput (tier-5 bytes per second through a relay).

## Not acceptance items, but open before the M4 report

- Review findings 1–4 and 7 (`M4-stand-in-review.md`), to be fixed by the friend's AI and then re-verified.
- The latency targets (owner, via orch): per HANDOFF (2026-12-08), first contact's p50 at the joiner still misses with a slow phone on both sides (5.06 s budget profile, 5.42 s old profile, against 5 s); everything else is met in the sim.
- **The report itself, `docs/reports/M4.md`, does not exist yet.** It needs the C2 matrix tables (orch: folded into the C3 report).
