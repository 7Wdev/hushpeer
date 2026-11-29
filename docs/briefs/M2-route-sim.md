# Brief M2 — `hp-sim`, `hp-route`

Read `CLAUDE.md` and `docs/HANDOFF.md`, then `HLD.md` §6.3, §7.4 (tag delivery only), §8 (all), §9.1, §16 (row M2) and §17, and `docs/ALGORITHMS.md` §0.1 (A1, A2), §1–§6, §9.1 and §16. Also read `docs/spec/M0-wire-and-crypto.md` §6 (bundle and frames), and `docs/spec/M1b-session.md` §6 (envelopes) and the M1 review's decision Q6 (the harness carries envelopes; M2 wraps them into bundles). Read `spikes/route-sim/src/main.rs`: it produced A1, and M2 must reproduce A1 with production code.

## Goal

The production routing layer, `hp-route`, run inside a deterministic simulator, `hp-sim`, reproduces measurement A1 and passes the six checks of ALGORITHMS §16, using real bundles that carry real `hp-session` envelopes. No real radio, socket or internet link is used: links are simulated byte pipes, and the internet is an oracle.

## Decisions already made by the orchestrator (do not reopen; record them in the spec)

1. **Purity.** `hp-route` is a pure state machine like `hp-session`: `step(state, input, now_ms, rng) → (state, outputs)`, with no clock, I/O, threads or global RNG. `hp-sim` is deterministic: the same seed gives the same results, byte for byte (seeds may run in parallel threads).
2. **The simulation model is the spike's, ported exactly.** Mobility, the contact rule (pairs within 30 m in each 10 s step), communities, friends, mailboxes (5 per account, chosen among friends), message generation, online devices and the RNG are those of `spikes/route-sim`. Step 0 proves the port: for every A1 seed, the contact trace's hash equals the spike's.
3. **Links in the simulator.** A contact step carries real M0 §6.1 frames. The default link is Bluetooth: S frames (512 B), 50 kB/s per direction, so 500 kB per direction per 10 s step. The procedure of ALGORITHMS §3 runs over these frames, and its bytes count against the budget. Frames are sealed with a per-link key that the simulator derives from the seed; the real link handshake (HLD §7.1) comes with `hp-link` in M3. A second mode, "unlimited", drops the byte budget, for comparison with the spike. **The gates apply to the default Bluetooth mode.**
4. **The internet in M2 is an oracle.** An online device registers its current interest tags with the oracle; case G (gateway) and an online sender's delivery look tags up there and hand the bundle over at once, counting one transmission per hand-over, as the spike does. Anchors, DHT and circuits are M4 and M8.
5. **Acknowledgements (the HLD leaves the mechanism open).** "Only the recipient can produce an ack" needs a commitment that carriers can check. Use this design unless step 0 finds a flaw:
   - the sender derives a 16 B `ack_secret` per bundle, and puts `ack_commit = BLAKE3(ack_secret)[0..8]` in tag slot 5. A random-looking value is indistinguishable from an unused slot, so routing uses at most 4 real tags: the device tag and up to 3 mailbox tags;
   - the ack is `ack_secret` (16 B, as ALGORITHMS §3 step 2 sizes it). A carrier hashes it and purges the bundle whose slot 5 matches; its ack table is keyed by `ack_commit`;
   - `ack_secret` comes from what only the two ends hold. For a ratchet envelope, `hp-session` exports `DERIVE("hushpeer/v1/session/ack", mk, 16)`. Chunks and setup fragments get their own derivations in the spec. This is additive: no envelope byte and no M1 transcript changes;
   - group bundles are never acknowledged in M2 (one member's receipt says nothing about the others); M5 decides.
6. **Postage.** Verification is always real. Minting 22 bits for every bundle of a 200-device run is too slow, so `RouteParams` takes the minimum postage bits as a field. `RouteParams::production()` builds it from `hp-wire::consts` only, and a different value can be set only behind a `sim` cargo feature, which production crates never enable. A test proves the production constructor's values.
7. **Mix-like forwarding (HLD §9.1).** A bundle received from a neighbour becomes eligible to forward only after a uniform random delay of 0.2–2 s. Transfers with equal §4.3 sort keys go out in shuffled order. Own bundles are not delayed.
8. **Real payloads.** Every message bundle carries a real `hp-session` ratchet envelope. Sessions between each sender–recipient device pair are established before the run, outside the measured traffic, so the numbers stay comparable with A1. Recipients decrypt, acknowledge and count deliveries from what they actually decrypt.
9. **Everything runs at full contribution level** (no power or metered states). The contribution policy is M3.
10. **Pre-approved dependencies:** none needed beyond the workspace's. If one seems necessary (for example a Golomb-Rice crate), write it yourself or ask.

## Step 0 — Port check before the spec

- Build the spike (`spikes/route-sim`, `cargo run --release -- final`) and record its numbers next to A1's. If they differ from `docs/ALGORITHMS.md` §0.1, stop and report.
- Port the trace generator into `hp-sim` and show that the contact-trace hashes equal the spike's for the A1 seeds (both roaming settings).
- Check decision 5 against HLD §8.3 and ALGORITHMS §3–§4: any case where 4 routing tags are not enough, or an ack design flaw. Report it before the spec.

## Step 1 — Spec `docs/spec/M2-route-sim.md`, stop for approval

The same rigour as M1b: byte layouts, state machines, error cases, every random draw, test vectors. It contains:

- **Tags, filters, sketches** (ALGORITHMS §1, §2): exact derivations, Golomb-Rice encoding with its parameters and the dense fallback, folding, period handling with clock skew of ±1 period.
- **Contact procedure** (§3): every message as an `hp-wire` type (`Hello`, ack list and ack Bloom filter, interest filter, summary vector, sketch request and reply, `R1`), with byte layouts, carried in S/M frames; what happens when a contact ends mid-step; re-evaluation on a standing link.
- **Forwarding** (§4.2 cases P to H), transmit order (§4.3) with the deficit round-robin made exact, and decision 7.
- **Live reachability** (§5): `R1`, the saturation guard and `PathProbe` (simulated: a probe succeeds or dead-ends with a 2 s timeout).
- **Stores** (§6): the three stores and their quotas, the eviction key, admission, per-link token buckets, the ack table and its cap.
- **Bundle building**: from an envelope to a bundle (tags, mailbox choice per copy, priority and kind, copies, `hops_left`, expiry, postage, `bundle_id`, `ack_commit`), and back.
- **Simulator**: the ported model, both link modes, the oracle, symbol bundles for check 4 (synthetic payloads), clock offsets for check 5, the 2 000-device scenario for check 6, and the metrics with their exact definitions (delivered, delay, transmissions per message, bytes per contact, sketch and filter sizes, store fill, false hand-overs).
- **Wire tap** (HLD row M2): the simulator records every frame, sealed and opened. The check: no account id, device id, public key, safety-code input or `ack_secret` appears in any of them as a substring of 8 bytes or more. List what is searched for.
- Deviations from the HLD and ALGORITHMS at the top; questions marked ⚑.

## Step 2 — Build

Order: `hp-wire` types, then `hp-route`, then `hp-sim`, with tests written alongside. The `hp-session` export of decision 5 comes first, with a test that the M1 transcripts are unchanged.

## Step 3 — Acceptance (HLD §16 row M2; ALGORITHMS §16)

1. **A1 reproduced** with production code, default Bluetooth mode, 3 seeds per row: the table of ALGORITHMS §0.1 (hush rows at 0, 10 and 30% online, and easier mobility), plus the unlimited mode beside it. Gates: **≥ 97% delivered at ≤ 35 transmissions per message with 0% online; ≥ 98% at ≤ 25 with 30% online.** If a gate is missed, report the numbers before tuning anything.
2. **Live reachability:** false dead-ends below 5% of probes at 8 neighbours; the horizon collapses under saturation (fill above 50%).
3. **Fairness:** with a relay store full of strangers' bundles, the node's own messages leave within the first half of a 10 s contact.
4. **Eviction:** no message bundle is dropped while a symbol bundle of lower rank is stored (property test plus a sim run).
5. **Clock error:** device clocks uniform within ±10 min; delivery within 1 point of the synchronised result.
6. **Scale:** 2 000 devices at the same density (area scaled by √10); report sketch fill, filter sizes, bytes per contact and run time.
7. **Relay store** never exceeds its quota in any run (checked at every step).
8. **Wire tap:** no identifier found, in any scenario.
9. **Determinism:** the same seed gives the same result hash twice.
10. **`hops_left`:** report the distribution of hops actually used, and propose a final `BUNDLE_HOPS_INITIAL` (open item 9 of the handoff). Do not change the constant.
11. Every new wire type has round-trip tests, golden vectors and a fuzz target (10 min each, in WSL). Clippy clean on all `hp-*` crates; all tests pass on Windows and in WSL.
12. **Benchmarks** of the A2 rows with production code, on the desktop and the phone's core 7 (cores 0–1 as well). Clean up the phone.

## Out of scope

Real links and the link handshake (M3); presence, anchors, DHT and tag delivery over the internet (M4; an oracle here); groups (M5); real media symbols (M7; synthetic here); circuits and cover traffic (M8); the contribution policy and power states (M3).

## Report at the end

`docs/reports/M2.md`, failures first: what was built, what was run, the tables with real numbers, and every deviation. Update `docs/HANDOFF.md` at every stop.
