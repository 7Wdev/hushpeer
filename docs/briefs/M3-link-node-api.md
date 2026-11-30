# Brief M3 — `hp-link` (QUIC + LAN), `hp-node`, `hp-api`, `hp-cli`

Read `CLAUDE.md` and `docs/HANDOFF.md`, then `HLD.md` §6.3–§6.5, §7.1, §7.4 (the contribution table and the unmetered-first rule only), §8.3, §13, §15 and §16 (row M3), and `docs/ALGORITHMS.md` §8 (contribution policy) and §15 (scheduler). Read the M1 and M2 specs for what exists: `hp-store`, `hp-identity`, `hp-session` (its `Device` engine and persistence contract) and `hp-route` (`Router`).

## Goal

The first real network. Two devices on one LAN find each other, connect over post-quantum QUIC, create accounts, exchange an invite, and chat through `hp-cli`. The same engine runs behind `hp-api` and shows live messages in the desktop UI. Every message feature of HLD §6.5 works end to end between them. What travels on the network is only fixed-size frames.

## Decisions already made (do not reopen; record them in the spec)

1. **The test machines (owner).** The Windows PC and the Galaxy S25 Ultra on the same Wi-Fi. The phone runs `hp-cli`, cross-built for `aarch64-linux-android`, from `/data/local/tmp` through `adb shell`. Clean up the phone after every session. If the phone disconnects, say so and continue with what does not need it.
2. **The UI seam (owner) — REMOVED from M3 (owner, 2026-11-30).** Functionality first; the UI is wired in a late milestone. `hp-api` is built and tested headless (unit tests, two-node and PC↔phone through `hp-cli`). No UI crate is touched. The original text, kept for history: the implementor wires `hp-api` into the desktop app through a thin adapter in `hushpeer-desktop`, behind a cargo feature `engine` that is off by default. Touch `hushpeer-ui` only where an event must reach the existing message list, keep it minimal, and list every UI file touched in the report. The UI session owns how things look and may restyle later. This is the only exception to CLAUDE.md's "do not touch the UI crates".
3. **QUIC identity.** HLD §7.1's `node_key` is X25519, which cannot sign. A node therefore has a **node identity pair**: an X25519 key (for HLink, M6) and an Ed25519 key. Both are generated together and rotated together:
   - every 15 minutes on LAN and radio;
   - every 24 h on internet links (M4).

   QUIC uses the Ed25519 key as a TLS 1.3 raw public key (RFC 7250), so no certificates and no separate exporter signature are needed. Neither key is ever linked to the account. HLD §7.1 is updated with the spec.
4. **TLS key exchange:** `X25519MLKEM768` only, through rustls with the aws-lc-rs provider. A Hushpeer peer never accepts a classical-only group.
5. **Fixed-size traffic.** After the handshake, every UDP datagram a node sends carries the same payload size. The HLD's 1024 B M frames are carried so that a capture shows one size only, with padding where needed. The spec chooses the mechanism (QUIC DATAGRAM frames with one M frame each and full-size padding, or a padded stream) and proves it with a tap (decision 9). The QUIC handshake packets are exempt; say what sizes they have.
6. **LAN discovery:** mDNS-SD with a service instance name that rotates with the node identity (decision 3). The TXT record carries nothing stable.
7. **Persistence debts from M1 are paid here** (open items 3l and the two-commit send):
   - `engine_state` is split into the per-session rows of M1b §12;
   - outbox releases are batched.

   The M1 crash and deletion tests keep passing.
8. **Link preview** (HLD §6.5) is built by the sender, under the fetch rules there. **M3 sends title and description only.** The preview image needs PRM (M7); until then it is omitted, and HLD §6.5 says so.
9. **The tap.** `hp-link` has a test-only feature that records every datagram's size, direction and time on both nodes. The acceptance checks use it.
   - Where Wireshark or `tshark` is installed on the PC, also capture once and compare.
   - The "no outbound request because of a received message" check runs the receiving node with a socket guard that fails the test on any connection it did not open for routing.
10. **Pre-approved dependencies:**
    - `tokio`;
    - `quinn`;
    - `rustls` (aws-lc-rs provider, post-quantum group);
    - `mdns-sd`;
    - `hyper`, `hyper-util`, `hyper-rustls` and `http-body-util` (the link-preview fetch only);
    - `clap` (`hp-cli` only);
    - `serde` and `serde_json` (`hp-cli` output and `hp-api` test fixtures only; never on the wire).

    Anything else: ask. `aws-lc-rs` needs CMake and NASM on Windows and the NDK for Android; record what was needed.

## Step 0 — Spike S6 before the spec (`spikes/quic-lan/`, result in `docs/spikes/quic-lan.md`)

1. A quinn connection between the PC and the phone over the LAN, with rustls and aws-lc-rs using `X25519MLKEM768` only, and raw public keys. Show the negotiated group. Measure the handshake time and the round-trip time.
2. Fixed-size datagrams: show that every UDP payload after the handshake has one size (a tap on both ends), and what that costs in throughput, against plain quinn.
3. mDNS-SD from an `adb shell` binary: can the phone announce, and can it browse? Android may drop multicast without the app's multicast lock. Report what works, and propose a fallback if browsing fails on the phone (for example, the PC discovers the phone and the phone learns the PC's address in the first frames).
4. Build notes for aws-lc-rs on Windows and Android, with the binary sizes.

Report to the orchestrator (session `orch`) before writing the spec. If X25519MLKEM768 cannot be made to work with raw public keys on both ends, stop and report.

## Step 1 — Spec `docs/spec/M3-link-node-api.md`, stop for approval

It contains:

- **`hp-link`:**
  - the `Link` trait (HLD §7.1);
  - the QUIC backend: the identity of decision 3, the TLS configuration, connection lifecycle, keep-alive and idle timeout, rotation;
  - framing on QUIC (decision 5), with byte layouts;
  - mDNS-SD names and records;
  - the link manager: dedupe of two connections between the same pair, and reconnect.
- **`hp-node`:**
  - the runtime (tokio; multi-thread on desktop, 2 workers on mobile) and the drivers of `hp-session`, `hp-route` and `hp-store` with their transaction boundaries (M1b §11, decision 7);
  - the scheduler rows of ALGORITHMS §15 that apply on a LAN;
  - the policy engine of ALGORITHMS §8 behind `hp-platform::PowerState`, with simulated states;
  - the link-preview fetcher (decision 8).
- **`hp-api`:** the command and event enums (HLD §15), the subset M3 implements, error and state events, threading (the UI drains a channel), and versioning.
- **`hp-cli`:** its commands and their JSON-lines output, so the tests can script two nodes.
- **The message features of HLD §6.5:** for each row, the content type (M1b §9), the sender and receiver behaviour, and the test.
- **The UI seam** (decision 2): what the adapter does and which UI files it touches.
- **Tests, the tap, benchmarks;** deviations at the top; ⚑ questions.

## Step 2 — Build

Order: `hp-link` (with the S6 results), `hp-node` (persistence first, decision 7), `hp-api`, `hp-cli`, then the UI seam. Write tests alongside the code.

## Step 3 — Acceptance (HLD §16 row M3)

1. **PC and phone** (decision 1) discover each other with no manual address, create accounts, exchange an invite, and chat through `hp-cli`: 100 messages each way, with every message delivered once and in order on both. Then the same with the phone's Wi-Fi turned off and on mid-conversation: messages queue and are delivered after it reconnects.
2. ~~The UI shows the phone's messages live~~ — removed (decision 2). Instead: an `hp-api` test drives two nodes through commands and events only.
3. **The tap:** after the handshake, one datagram size only, on both ends.
4. **Every row of HLD §6.5 has a test,** including:
   - an edit arriving before its target;
   - an edit after 24 h, rejected;
   - a delete by a non-sender non-admin, rejected;
   - a forward that shares no identifier with the original;
   - read receipts that are reciprocal (turned off means neither sent nor shown);
   - a typing indicator never emitted as a bundle;
   - disappearing timers.
5. **Link preview:**
   - the sender refuses private, loopback and link-local targets, also through a redirect, tested against a local test server;
   - the receiving node makes no outbound request because of a message with a link and a preview (socket guard).
6. **Contribution policy:** every row of the HLD §7.4 table is exercised with simulated power and network states. No command, setting or flag disables relaying, carrying or mailbox duty; a test greps the command enum and the CLI.
7. **Persistence** (decision 7): the M1 crash and deletion tests pass on the split storage; the `engine_state` size, and the send cost with batched releases.
8. All earlier tests pass on Windows and in WSL. Clippy is clean on all `hp-*` crates. New wire types have fuzz targets (10 min each, WSL).
9. **Benchmarks:** connection set-up time, round-trip time, message latency PC↔phone, throughput with fixed-size datagrams, and node start-up time. On the PC and the phone (core 7).

## Out of scope

The internet: presence, the DHT, anchors, NAT traversal (M4). Bluetooth and HLink (M6). Media and the preview image (M7). Groups (M5). Calls (M10).

## Report at the end

`docs/reports/M3.md`, failures first, with real output. Update `docs/HANDOFF.md` at every stop. Do not commit; the orchestrator commits.
