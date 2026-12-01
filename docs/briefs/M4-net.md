# Brief M4 — `hp-net`: presence, the race, knock, anchors, tag delivery

Read `CLAUDE.md` and `docs/HANDOFF.md`, then:
- `HLD.md` §5.3 (invites and requests), §7 (all of it), §8.1, §8.4 and §16 (row M4 and spike S1), and the §17 constants that §7 names;
- `docs/ALGORITHMS.md` §4.4 and §8;
- what M3 built: `docs/spec/M3-link-node-api.md` (with §14 as-built) and `docs/reports/M3.md`.

## Goal

Two devices on different networks find and reach each other over the internet with no manual configuration, using only the Mainline DHT and other users' devices. A first contact works while either side is offline, through relays that hold bundles. Invites, request flooding and blocking work end to end. Everything stays below the UI: **no UI crate is touched** (owner rule), and `hp-api` and `hp-cli` are the test surface.

## Decisions already made (do not reopen; record them in the spec)

1. **Test machines (owner):**
   - **Home side:** the PC on the home Wi-Fi.
   - **Mobile side:** the Galaxy S25 Ultra on mobile data, driven over **USB adb**, which survives Wi-Fi changes. Use `adb -d` and clean up the phone after every session.
   - **The relay:** the PC, made publicly reachable by the router's port mapping (UPnP IGD / NAT-PMP / PCP). A second `hp-cli` node on the PC sits behind the same router and plays a NATed client.
   - Mobile↔mobile and home↔home across different routers cannot be tested with these machines. Report them as not measured; do not fake them.
2. **Every change on the owner's machines** (firewall prompts, router port mappings, phone files, settings) goes in `docs/handoff/cleanup.md` as it happens. Port mappings are removed at the end of each session, and the test checks that they are gone.
3. **Live feed:** long commands go through `tools/live/run.sh impl …`, and steps through `tools/live/say.sh impl …`. Anything that needs the owner is posted as `OWNER: …` and waits up to 3 h. A missing owner is never a test failure.
4. **No project-run infrastructure.** DHT bootstrap uses the public Mainline bootstrap hosts and cached nodes, as HLD §7.5 says. The relay on the PC is an ordinary Hushpeer node that happens to be reachable. It is not a server, and nothing depends on it existing.
5. **M3 carry-overs, built in M4:**
   - the **refusal signal**: the receiver names the bundle ids it refused for want of tokens, and the sender re-offers only those. The goal is the LAN p95 of 24–29 s; report it before and after;
   - the **"sendable but not queued"** state seen in the M3 paused-relay trace: find it and fix it, or show it is harmless.

   Both are sim-visible, so A1 must still pass its gates.
6. **The crypto may change after spike S7** (HQC, SLH-DSA; the reference session is running it). Keep KEM and signature choices behind the existing `hp-crypto` interfaces. Do not hard-code sizes outside `params.rs` and `consts.rs`, so that a third component can be added without touching `hp-net`.
7. **Pre-approved dependencies:** none beyond M3's. Spike S1 recommends the DHT and port-mapping crates (for example `mainline` for BEP-5/BEP-44, plus one UPnP/NAT-PMP/PCP crate). The owner approves them with the spec.

## Step 0 — Spike S1 before the spec (`spikes/dht-punch/`, result in `docs/spikes/dht-punch.md`)

1. **DHT library.** Compare the candidate crates:
   - BEP-5 `get_peers` and `announce_peer`;
   - BEP-44 mutable items with a caller-supplied signing key (presence needs the blinded key of HLD §7.2);
   - async, with one UDP socket shared with quinn (HLD §7.1 table, "one UDP socket shared with the DHT");
   - licence, maintenance and `unsafe`.

   Then measure on the PC and on the phone (mobile data): bootstrap time, BEP-44 publish and lookup times, and `get_peers` time (HLD T5: publish ~5 s, lookup 0.2–0.3 s).
2. **NAT classification** from reflexive ports seen by different DHT nodes (HLD §7.3), on the home router and on the mobile carrier. Report the class each one gets.
3. **Port mapping** on the owner's router: does UPnP, NAT-PMP or PCP work, and how long does a mapping live? Remove every mapping afterwards and check that they are gone.
4. **Hole-punching:**
   - **tier 4:** DHT knock, home PC ↔ phone on mobile data, 50 attempts: success rate and time to the first QUIC handshake;
   - **tier 3:** anchor-signalled punch, with the PC as the publicly reachable relay, 50 attempts;
   - **tier 5:** a peer relay through the PC.
5. **IPv6:** does the carrier give the phone a global IPv6, and does the home network have one? Does a direct IPv6 connection work?

Report to the orchestrator (session `orch`) before writing the spec. If tier 4 fails on these networks, report the measured rate. Per HLD §16 S1, tier 4 then becomes "works on some networks", and the spec plans for relays and Tor to carry more.

## Step 1 — Spec `docs/spec/M4-net.md`, stop for approval

It contains:

- **`hp-net`:**
  - presence (BEP-44 item, blinded key, sealed 512 B value as in M0 §6.7, republish rules);
  - the race (tiers 0–5 of §7.3; tier 6, Tor, is M9) and how it hands a QUIC link to the M3 link manager;
  - the knock;
  - NAT classification and port mapping;
  - flows, legs and `ResumeAt` for reliable flows (§7.6 "reliable flows" only; realtime upgrade is M10).
- **Anchors and the relay role:**
  - becoming a relay;
  - the relay proof of work;
  - anchor selection with the unmetered-first rule;
  - keep-alives;
  - punch signalling;
  - data relay;
  - tag registration and delivery;
  - holding with its quotas (general, and per reserved invite tag);
  - "holders announce".
- **Message layouts** for every new wire type, with the version bump in `hp-wire`.
- **Invites end to end (§5.3, §7.5):**
  - caching on anchors, mailboxes and the DHT;
  - single-use rejection and reusable confirmation;
  - revocation;
  - the address-privacy rule for reusable links.
- **Flooding:** escalation schedule, mutual-contact proof, protected mode.
- **Blocking:** key rotation, presence after a block, survival of phrase recovery.
- **The contribution policy** applied to internet duties (the HLD §7.4 table, metered caps).
- **Tests:** a sim harness for NAT types (full cone, restricted, port-restricted, symmetric) and for the 10 000-junk abuse case; the real-device plan of decision 1; the wire tap. Put deviations at the top and ⚑ questions at the end.
- **Checkpoints:** propose 2–3 build checkpoints, each with a message to orch.

## Step 2 — Build

Order:
1. the M3 carry-overs (decision 5), with A1 re-run;
2. presence and NAT;
3. the race (tiers 1, 2, 4, then 3 and 5 once anchors exist);
4. anchors, tag delivery and holding;
5. invites and offline first contact;
6. flooding and blocking.

Write tests alongside the code.

## Step 3 — Acceptance (HLD §16 row M4)

1. **No manual configuration.** The PC (home) and the phone (mobile data) connect:
   - via tier 3 with a relay present;
   - via tier 4 with none, in ≤ 40 s;
   - and warm presence lookups take ≤ 1 s.
2. **Symmetric NAT** falls back to the peer relay. Test it in the sim harness, and on real networks if one of them is symmetric.
3. **Offline first contact (§7.5):**
   - A creates an invite and goes offline;
   - B opens the link, sends a request and a message, and goes offline;
   - A returns through a different relay and receives both;
   - B returns and receives A's reply.

   Then the same with no relays and both online, through tier 4.
4. **Invites:**
   - a second request on a single-use link is rejected;
   - three accounts join through one reusable link, each needing confirmation;
   - after revocation a fourth request fails;
   - a wire tap shows that the inviter's address never reaches a reusable-link requester before acceptance.
5. **Abuse (sim):** 10 000 junk requests are injected while the inviter is offline.
   - A request with a mutual-contact proof is delivered on the inviter's return.
   - A stranger's request is delivered within its escalation schedule.
   - Held ordinary messages are unaffected.
   - Protected mode triggers.
6. **Blocking:** after a block and key rotation, the blocked account's bundles are undeliverable and its presence lookups fail. The block survives phrase recovery.
7. **The M3 carry-overs:** the LAN p95 latency with the refusal signal, and A1 passing its gates.
8. **Regression and tooling:**
   - all earlier tests pass on Windows and in WSL;
   - clippy is clean on all `hp-*` crates;
   - every new wire type has a fuzz target (10 min each, WSL);
   - every port mapping and phone file is cleaned up, and `cleanup.md` is current.
9. **Benchmarks:** start-up to "reachable", presence publish and lookup, time to connect per tier, and relay throughput. Run them on the PC and the phone.

## Out of scope

- Tor (M9).
- Mix circuits and `DhtProxyGet` through a circuit (M8). Lookups go direct in M4; say so in the spec.
- Realtime path upgrade (M10).
- Bluetooth (M6).
- Groups and multi-device (M5).
- Any UI work.

## Report at the end

`docs/reports/M4.md`, failures first, with real output. Update `docs/HANDOFF.md` at every stop. Do not commit; the orchestrator commits.
