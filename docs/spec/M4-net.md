# M4 spec — `hp-net`: presence, the race, knock, anchors, tag delivery

Status: **approved** (2026-12-01, `docs/spec/M4-approval.md`), with conditions P1 (probe anti-amplification, §3.4), P2 (weekly recovery tag, §6.6) and P3 (endpoint retention, §4.1) applied, and ⚑Q1–Q5 answered (§12).
Brief: `docs/briefs/M4-net.md`. Spike: `docs/spikes/dht-punch.md` (S1, accepted). Builds on `docs/spec/M3-link-node-api.md` (with §14 as-built).

---

## 0. Deviations, decisions and questions

### 0.1 Deviations from `HLD.md` and earlier specs (to be written into the HLD with the approval)

| # | Where | Deviation | Why |
|---|---|---|---|
| N1 | HLD §16 row M4 "two machines behind different NATs" | Real-network tiers 3, 4 and 5 are proven in a **NAT sim harness** (§9); real runs are added when a reachable network exists. | S1: the owner's home is behind CGNAT, the carrier NAT does not hairpin, and the phone cannot stay on mobile data. Orchestrator decision. |
| N2 | HLD §7.4 "publicly reachable (open IPv6, successful port mapping, or full-cone NAT verified by an unsolicited probe)" | Reachability is **only** from a verified inbound probe (§3.4). A successful port mapping is not enough: behind CGNAT, a mapping exists but does not reach the internet. | S1 (UPnP external x.x.x.x against public x.x.x.x). Orchestrator decision. |
| N3 | HLD §7.3 tier 1 "QUIC 0-RTT resumption" | Tier 1 dials the last known addresses with a **full 1-RTT handshake**. No 0-RTT. | 0-RTT data is replayable, and the TLS setup uses raw public keys with no session tickets; the gain is one round trip. |
| N4 | HLD §7.1 "one UDP socket shared with the DHT" | The DHT owns the internet socket (`n0-mainline`). QUIC for internet links runs on it through a `quinn` socket adapter over the DHT's datagram hook (§2.2). LAN links keep their M3 sockets. | `n0-mainline` is the only candidate that shares a socket (S1). LAN discovery is per interface (M3 K2). |
| N5 | HLD §7.4 punch signalling "both sides send QUIC Initials simultaneously" | The initiator sends QUIC Initials. The responder first sends **punch datagrams** (random 1 252 B, indistinguishable from masked envelopes) toward the initiator's candidates, then accepts. | Only one side can be the QUIC client. The responder's datagrams open its NAT toward the initiator. |
| N6 | HLD §7.4 tier 5 "a flow through a publicly reachable Hushpeer device" | A relayed leg is an **end-to-end QUIC connection whose masked datagrams are carried inside one QUIC stream** of each of the two anchor links (§4.6). The anchor sees only opaque 1 252 B datagrams. | The M-frame link cannot carry a 1 252 B datagram in a 1 024 B frame. A stream needs no extra framing because every datagram is 1 252 B. |
| N7 | HLD §7.4 holding "the anchor verifies request work and evicts the lowest work level first" | An anchor **cannot** see request work: a request travels as 13 sealed fragments. Anchors evict reserved-tag holds by **postage bits, then age**. Work is verified on the inviter's device (M1). See ⚑Q2. | The bundles are sealed end to end. |
| N8 | `docs/spec/M3-link-node-api.md` §2.2 `LinkKind` | `LinkKind` gains `Internet` and `PeerRelay` (§2.3); frames and the router are unchanged. | M3 had only `Lan`. |
| N9 (C2, amends N2) | §3.2 presence contents "the mapped port only if §3.4 verified it"; §4.1 tier 2 | A port mapping is published as **"mapped, unverified"** when all three hold: the UPnP mapping succeeded; the gateway's external IPv4 equals the DHT reflexive address; and that address is not in 100.64/10 or RFC 1918. Tier 2 dials verified candidates first, then unverified ones. M0's presence layout has no spare flag (the decoder rejects reserved bits), so in M4 a published `mapped_port` **means unverified**; no wire change. A successful inbound QUIC handshake on the mapped port, from a peer that dialed it, is verification evidence for that port, but **not** for the relay role, which still needs a probe-verified Reachable (§3.4, §4.2). | The probe protocol needs a third peer (P1); a two-device home test cannot verify. Orchestrator decision, 2026-12-01. |

### 0.2 Decisions of the brief recorded here (not reopened)

1. **Machines.** The PC on home Ethernet (behind CGNAT, IPv6 enabled by the owner on 2026-12-01). The phone is not available for M4 runs (owner). No machine is publicly reachable yet; the owner has asked the ISP for a static IP.
2. **Every change on the owner's machines** goes in `docs/handoff/cleanup.md` as it happens. Port mappings are removed at the end of each session, and the test checks that they are gone.
3. **Live feed:** `tools/live/run.sh` and `say.sh`; owner needs are posted as `OWNER: …`. A missing owner is never a test failure.
4. **No project-run infrastructure.** Bootstrap: cached nodes, then the public hosts that answer (S1: `dht.transmissionbt.com:6881`, `dht.libtorrent.org:25401`). `router.bittorrent.com` and `router.utorrent.com` never answered (S1); they are tried last.
5. **M3 carry-overs:** the refusal signal (§7.1), and the "sendable but not queued" state (§7.2). A1 must pass its gates.
6. **Crypto may change after S7.** `hp-net` uses `hp-crypto` interfaces only. Sizes live in `params.rs` and `consts.rs`.
7. **Dependencies approved (owner, 2026-12-01):** `n0-mainline` 0.8.0, `igd-next` 0.18.0, `crab_nat` 0.8.x.
8. **No UI work.**

### 0.3 Questions (⚑) are at the end, §12.

---

## 1. Scope

In:
- **`hp-net`** (new crate): the DHT, presence, NAT classification, port mapping, the race (tiers 1–5), the knock, anchors and the relay role, tag delivery, holding, holders announce, punch signalling, data relay, legs and `ResumeAt`.
- **`hp-node` wiring:** start-up, reachability, contribution caps for internet duties, invites end to end (caching, revocation, the address-privacy rule), flooding at relays, blocking with key rotation, and the account-state backup's blocklist (§6.6).
- **`hp-route`:** the refusal signal; anchor holding as a duty kind.
- **`hp-wire`:** the net channel messages and the route message `Refused` (version bump).
- **Sim harness** (`crates/hp-netsim`) for NAT types and abuse.
- `hp-api` and `hp-cli` additions.

Out (brief): Tor (M9), mix circuits and `DhtProxyGet` (M8: lookups go direct in M4), the realtime path upgrade (M10), Bluetooth (M6), groups and multi-device (M5), UI.

---

## 2. `hp-net` structure

### 2.1 Crate

`crates/hp-net`, `edition = 2024`, MIT, `#![forbid(unsafe_code)]`.
- Depends on `hp-crypto`, `hp-wire`, `hp-link`, `hp-route` (types only), `n0-mainline`, `igd-next`, `crab_nat`, `quinn`, `tokio`.
- Pure state machines (the race planner, the anchor table, flood and hold accounting) are `step(state, input) -> (state, outputs)` with injected time and randomness. The I/O shell (the DHT, sockets, QUIC) is separate and swappable for the sim (§9).

Two traits isolate the I/O:

```rust
trait DhtApi: Send + Sync {          // production: n0-mainline; sim: in-memory DHT
    async fn bootstrapped(&self) -> bool;
    async fn public_v4(&self) -> Option<SocketAddrV4>;
    async fn announce(&self, ih: [u8; 20]) -> Result<(), NetError>;                 // implied port
    async fn get_peers(&self, ih: [u8; 20], first_only: bool) -> Vec<SocketAddrV4>;
    async fn put_mutable(&self, item: SignedItem) -> Result<(), NetError>;
    async fn get_mutable(&self, key: [u8; 32], salt: Option<&[u8]>) -> Option<SignedItem>; // first valid
}
trait Datagrams: Send + Sync {       // the socket shared with the DHT
    async fn send(&self, to: SocketAddr, d: &[u8]) -> io::Result<()>;
    fn set_sink(&self, sink: Box<dyn FnMut(&[u8], SocketAddr) -> bool + Send>);    // non-KRPC datagrams
    fn local(&self) -> SocketAddr;
}
```

### 2.2 The shared socket (N4)

- **Production:** one `n0-mainline` `Dht` in client mode, or server mode while the device is reachable. Its datagram hook takes every non-KRPC datagram (KRPC starts with `d`). Datagrams of exactly `QUIC_DATAGRAM_LEN` (1 252 B) go to the internet QUIC endpoint; anything else is dropped.
- **`HookSocket`** implements `quinn::AsyncUdpSocket`: `poll_recv` drains a bounded channel filled by the hook; `try_send` calls `Dht::send_datagram`, which is queued to the actor. No GSO and no batching on this path (rates are capped, §6.5).
- The M3 masked envelope (`hp-link::envelope`, `MaskTable`, hold and keys) wraps `HookSocket` unchanged. Internet links therefore look exactly like LAN links on the wire.
- **IPv6:** `n0-mainline` is IPv4 only (BEP-5). IPv6 QUIC uses a second socket bound to `[::]` on the internet endpoint. HLD §7.1's "same socket" rule concerns NAT mappings, and IPv6 has no NAT here.

### 2.3 `hp-link` additions

- `LinkKind::{Internet, PeerRelay}` (N8).
- `LinkManager::attach(conn: QuicLink, kind, expect: Option<[u8; 32]>)` hands a connection made by `hp-net` to the manager.
  - It gets the M3 lifecycle: frame stream, keep-alive, duplicates, close reasons.
  - `expect` is the peer's `node_key` from presence (or the relay's key); a mismatch closes with `NAME_MISMATCH`.
- Keep-alive by kind:
  - LAN: `LINK_KEEPALIVE` (10 s);
  - anchor links: `ANCHOR_KEEPALIVE_WIFI` (25 s) or `_MOBILE` (55 s), chosen from the platform's metered flag;
  - other internet links: 25 s.
- Node identity on internet links rotates every 24 h (`NODE_KEY_ROTATION_INTERNET`, HLD §7.1), with the M3 overlap and re-homing.

---

## 3. DHT, presence, NAT and port mapping

### 3.1 Bootstrap and the node cache

1. Cached nodes from `net_nodes` (main DB, at most 64 rows, refreshed every hour while online).
2. The nodes in an invite link, if one is being opened.
3. The public hosts, the answering ones first (decision 4).

Bootstrap is complete when the routing table is non-empty. Target: ≤ 4 s warm (S1 PC: 3.0–3.2 s cold).

### 3.2 Presence (HLD §7.2; M0 §6.7 layout unchanged)

- **Epoch** `e = unix_s / PRESENCE_EPOCH` (6 h).
- **Blinding:** M0 already built it (`docs/spec/M0-wire-and-crypto.md` §4.3; rend-spec-v3 A.2 with Tor's clamping):
  - `BlindingFactor::derive(addr_key, device_id, A, e)`;
  - the device signs with `HybridSigningKey::blind_ed25519(h)` (`raw_sign`);
  - contacts compute `A'` with `Ed25519PublicKey::blind(h)`.
  - `hp-net` adds nothing to `hp-crypto` for this. Correction at C1: the draft described a new `blind.rs` with a different formula.
- **Item:** BEP-44 mutable, key `A'`, no salt, `seq = timestamp_s`. The value is `PresenceSealed` (M0 §6.7: 554 B; the 512 B plain value sealed with XChaCha20-Poly1305 under `derive_key(PRESENCE_SEAL, addr_key ‖ u64_be(e))`, with a fresh 24 B nonce per publication and AAD = bytes 0..2). The signable bytes are built by `hp-net` (`3:seqi<seq>e1:v<len>:<value>`), because the crate's encoder is private (S1).
- **Contents:**
  - the reflexive IPv4 from the DHT;
  - up to 3 global IPv6 addresses (non-temporary first);
  - the mapped port only if §3.4 verified it;
  - the NAT class (§3.3);
  - the current internet `node_key`;
  - up to 3 anchors (address, port, relay `node_key`);
  - no onion (M9);
  - the timestamp.
- **Republish** every `PRESENCE_REPUBLISH` (45 min), on any address or anchor change, and at each epoch start. Not published while the contribution level is `Suspended`.
- **Lookup:** for epochs `e` and `e−1`, in parallel; first valid result wins; a newer `timestamp` replaces an older one. Target: ≤ 1 s warm (S1: 250 ms median).
- **Lookups go direct in M4** (brief): no `DhtProxyGet` until M8. The storing and answering DHT nodes see the looker-up's IP next to an opaque key.

### 3.3 NAT classification (HLD §7.3)

At start-up and on every network-change event:

1. **Mapping.** KRPC `ping` to up to 16 routing-table nodes of distinct /16s, from a *separate* ephemeral socket (the DHT's own replies do not expose per-node `ip` fields). Compare the reported reflexive addresses:
   - all equal → `EndpointIndependent`;
   - different ports → `Symmetric`;
   - reflexive address equals the local address → `NoNat`;
   - fewer than 4 reports → `Unknown`.
2. **Filtering.** Learned only from §3.4 probes. An inbound probe from a never-contacted IP gives `FullCone`; from a contacted IP with a new port, `AddressRestricted`; otherwise `PortRestricted`, the default for EIM.

The class goes into presence (`NatClass` of M0) and the race planner (§4.1).

### 3.4 Reachability and port mapping (N2)

- **Port mapping:**
  - UPnP IGD (`igd-next`): SSDP bound to the interface of the default route; S1 found it timed out from `0.0.0.0` on a multi-homed PC.
  - PCP, then NAT-PMP (`crab_nat`, each called directly, because `crab_nat` does not fall back after a PCP timeout).
  - Lease `PORTMAP_LEASE` (2 h), renewed at half-life, removed on shutdown, with description `hushpeer`.
  - If the gateway's external address differs from the DHT reflexive address, or lies in 100.64/10 or RFC 1918, the mapping is **not used** and is removed at once (CGNAT, S1).
- **Probe protocol:**
  - The device asks a connected peer (an anchor, or a contact on a direct link) with `ProbeRequest{nonce, target}` (§5) to have **another** peer send an unsolicited probe datagram to `target` (its reflexive IPv4, mapped port, or IPv6 address).
  - The asked peer forwards `ProbeAsk` to one other connected peer, which sends the probe: 1 252 B, masked with the public key, packet = `"HPPROBE" ‖ nonce ‖ 0…`. The hook recognises it before QUIC.
  - **Anti-amplification (P1).** The asked peer refuses, and answers `ProbeDone{sent: 0}`, unless:
    - an IPv4 `target` equals the requester's address as observed on that link (the port may differ);
    - an IPv6 `target` shares the /64 of the requester's observed IPv6 address, or, on an IPv4 link, the peer has seen the requester on that /64 within 24 h.
  - **Rate limits (P1):**
    - one `ProbeRequest` accepted per link per 60 s;
    - one `ProbeAsk` sent per 10 s per relay;
    - exactly one probe datagram per ask.
  - Each refusal has a test, and the `net_msg` fuzz target's semantics test checks the rules.
  - **Reachable** = a probe arrives at an address from an IP the device never sent to.
- **Relay role** (§4.2) requires `Reachable` on at least one address, re-verified every 6 h and on any network change.

---

## 4. Connecting: the race, the knock, anchors

### 4.1 The race (HLD §7.3 tiers 1–5; 0 is M3, 6 is M9)

`hp-net::Race` is a pure planner. Input: the target (contact device: `addr_key`, `device_id`, `A`), local state, and the contact's presence. Output: dial actions. It starts every applicable tier at once:

| Tier | Start condition | Action |
|---|---|---|
| 1 | last known endpoints (≤ 3, ≤ 24 h old; P3: kept only in the encrypted main DB, at most 3 per contact device, deleted with the contact and on a block) | QUIC dial to each |
| 2 | presence has IPv6 or a verified mapped port | QUIC dial to each |
| 3 | presence has anchors and the local device has an anchor link or can open one | `PunchRequest` via the peer's anchor (§4.5) |
| 4 | always | knock (§4.4) |
| 5 | tier 3 is not done in `PUNCH_WINDOW` + 1 s, or both NAT classes are `Symmetric` | `RelayOpen` via the peer's anchor (§4.6) |

- **The first leg** to complete the handshake with the expected `node_key` is attached (§2.3).
- **Later legs** keep running for 30 s, then re-run every 30 s (backing off to 2 min) and on network change (`LEG_REPROBE`).
- **A better leg** (lower tier number, or a measured RTT better by `LEG_UPGRADE_MARGIN`) becomes the active link; the old one retires after the M3 overlap. M10 extends the scoring.

### 4.2 The relay role and relay identity

- A **reachable** device (§3.4) whose contribution level is `Full` or `FullMetered` takes the relay role. `SignalAndHold` keeps signalling and holding but no data relay.
- **Relay key:** an Ed25519 key per ISO week, `relay_key`.
- **Proof of work** (HLD §7.4): `nonce` such that `Argon2id(relay_key ‖ week_be4 ‖ nonce_be8, salt = LABEL_RELAY_POW, profile REQUEST: 64 MiB)` has `RELAY_POW_BITS` leading zero bits. Target: about 30 s on a desktop. The constant is measured in the build and reported; the initial value is 11.
- **Announce** on `IH_relay(day) = BLAKE3(LABEL_RELAY_SWARM ‖ day_be4)[..20]` every 20 min, with the port implied.

### 4.3 Anchors (HLD §7.4)

- A non-reachable device keeps `ANCHORS` (2–3) anchor links. Relays are found with `get_peers(IH_relay(today))` and yesterday's.
- **Choice** (ALGORITHMS §8 unmetered-first): unmetered first; then relays run by own contacts (none are recognisable in M4, since relay keys are not linked to accounts; ⚑Q4); then distinct /16 (IPv4) or /32 (IPv6) prefixes; then lowest RTT.
  - *Built (`hp-net` `node/choice.rs`, orch, 2026-12-29):* the relays found are drawn at random, every /16 network with the same chance however many relays it has, and anchors come from different networks as long as there are any. Metered relays and round-trip times aren't looked at yet.
  - *Before that* every device took the lowest free addresses that it found. So whoever ran three relays with low addresses became the only anchors of all who found them: they saw when these were on, how much came for them, and could hold it back.
- **On link-up** the relay sends `RelayHello` (§5); the client checks the PoW and the binding signature, then sends `Register` with its current tags (§6.1).

### 4.4 The knock (tier 4)

- **Infohash:** `IH_knock(dev, slot) = BLAKE3(LABEL_KNOCK ‖ addr_key ‖ device_id ‖ slot_be8)[..20]`, with `slot = unix_s / KNOCK_SLOT` (10 min).
- **For invites:** `invite_knock = KDF(seed, "knock")[..20]` (HLD §5.3).
- **Initiator:** announces on the target's `IH_knock` for the current slot (and the next one in the last minute of a slot), then sends QUIC Initials to the target's presence candidates every 500 ms for 35 s.
- **Target:** while reachable, polls `get_peers(own IH_knock)` every `KNOCK_POLL` (30 s; `KNOCK_POLL_FAST` = 3 s while an own invite is open or in the foreground, unless metered, Paused or in battery saver, §8), and also on network change and right after start-up. For each new announcer address it sends punch datagrams for `PUNCH_WINDOW` (5 s) and accepts the initiator's Initial.
- **Whoever is asked on the way of a lookup names whom it likes** (audit of the specs, 2026-12-30; `hp-net` `node/targets.rs`, `dht.rs`). So neither the number nor the kind of the addresses is the DHT's to choose:
  - *Public addresses only* come out of the real DHT, for every `get_peers`. The simulator's are private ones, so the rule stands at the real one.
  - *A lookup gives 8 at most:* 2 of each answer, drawn, and 4 in all before it ends; at the end these and those that most answers named. 4 at most have one IPv4 address, and whoever is linked takes no room. An honest announcement lies with some twenty nodes, so it stands before what one node made up. The same for the lookups of a tag's holders and anchors (§6.1).
  - *A punch is three datagrams,* at once, after 0.4 s and after 1.2 s, in place of 25 in `PUNCH_WINDOW`. The first opens the NAT, for 30 s or more, and the initiator's two Initials a second come through; the others are for one that is lost. So is it for §4.5 and §15.28.
  - *Punches have a budget:* 16 for one IPv4 address and one more every 10 s; 64 in all and one more every 2 s. An announcer without a link is punched again after 15 s (it was 5 s): the way is still open then. That counts the punches of §4.5 and §15.28 too. *Dials for an open single-use link:* 3 for one address and one more every 2 min, 16 in all and one more every 30 s. A lookup's first answers use the upper half only. *Dials for a tag's holders and anchors:* 8 for one address and one more every 10 s, 64 in all and four more a second. All implementation constants.
  - *What stays:* whoever runs a DHT node on the way gets 3.8 KB sent to an address of its choice every 10 s, after 16 times that at first, or some 70 connections every 2 min while a single-use link is open. With many made-up nodes it can also stand before an honest announcer at the end of a lookup, and then keep the budget low: such a contact comes by an anchor or a relay, or a budget's next turn later.
- **S1:** the announce-to-learn step worked on the live DHT in 1.3–8.2 s. The punch itself is proven in the sim (N1).

### 4.5 Punch signalling (tier 3)

1. A opens (or reuses) a link to one of B's anchors.
2. A sends `PunchRequest{target_node_key, sealed}`. `sealed` is XChaCha20-Poly1305 under `derive(LABEL_PUNCH, addr_key_B ‖ e)` and contains A's candidates, A's `node_key`, a 16 B nonce and a timestamp.
3. The anchor sends `PunchForward{sealed, observed_A}` down B's registered link. `observed_A` is the reflexive address of A's link as the anchor sees it.
4. B validates the timestamp (± 60 s) and sends punch datagrams to `observed_A` and the candidates for `PUNCH_WINDOW`. A sends QUIC Initials to B's presence candidates at the same time.
   - **Hardening (2026-12-10, approved by orch; security first):**
     - B punches only `observed_A` and the candidates on its IP. A holder of B's address key, which means a contact, cannot point B's punches at a third party.
     - *That holds because the anchor writes `observed_A`.* So `PunchForward` counts only from an anchor of B's, by its node key, or from an anchor of before that has shown its hello (built 2026-12-30; until then it was taken from any link, and a contact could name anybody). The same for the invite punch. *What stays:* an anchor of B's together with a contact, within the budget of §4.4.
     - B refuses a replay: a nonce cache keeps each nonce for twice the ± 60 s window, holds at most 1,024, and fails closed when full.
     - This is the same rule as the invite punch (§15.28), from the shared helper `punch_targets` in `hp-net` `node.rs`. Tier 3 keeps its own cache.
     - A's real candidates (its reflexive address, its mapped port) share the IP the anchor sees, so nothing is lost. The rare exception is a carrier NAT that uses another public IP per destination, and the knock still covers it.

### 4.6 Data relay (tier 5; N6)

- A sends `RelayOpen{circuit_id, target_node_key}` to B's anchor. The anchor sends `RelayIncoming{circuit_id}` to B, and B answers `RelayAccept{circuit_id}` or `RelayClose`.
- **Data path:**
  - A and B each open one bidirectional QUIC stream on their anchor link, beginning `"HPRC" ‖ circuit_id_be4`.
    A opens its stream as soon as it sends `RelayOpen`, without waiting for `RelayAccept`. The anchor holds a stream whose `RelayOpen` has not come yet for up to 5 s, at most 4 per link (§15.15 Decision 9; provisional, for orch to confirm).
  - The anchor joins the two streams.
  - Each side runs an end-to-end QUIC connection through a `StreamDatagrams` socket adapter. Its 1 252 B masked datagrams are written back to back; no length prefix is needed.
- **Accounting:** the anchor counts relayed bytes against `RELAY_RATE_CAP` and `RELAY_DAILY_CAP` (or the metered caps), and closes with `RelayClose{reason: Cap}` when they are exceeded.
- The relayed leg is attached as `LinkKind::PeerRelay`. The race keeps looking for a direct leg.

### 4.7 Legs, flows and `ResumeAt` (HLD §7.6, reliable flows only)

- **Flow** = (`flow_id` 16 B random, peer device); legs are the links to that peer.
- Reliable flows carry `Flow` frames:
  - `FlowOpen{flow_id, kind}`;
  - `FlowData{flow_id, offset_be8, len_be2, data}`;
  - `ResumeAt{flow_id, offset_be8}`;
  - `FlowEnd{flow_id, total_be8}`.
- On a leg change, the receiver sends `ResumeAt` with its contiguous offset on the new leg. The old leg finishes in-flight frames, then closes.
- **M4 has no product user** of reliable flows; bulk media is M7. They are built and tested with a synthetic 50 MB transfer across a leg change (§9.3).

---

## 5. Wire: the net channel (`hp-wire`, new; version bump)

Link-control frames carry route parts (M2 §6.1). M4 adds **`CHANNEL_NET = 0x02`**, with the same part header (channel, `msg_type`, `msg_seq`, `part`, `parts`), so long messages span frames.
- `NET_VERSION` is the first byte of every net message body: 1, 2 since `InvitePunch` (§15.28, 2026-12-09), and **3 since `AskClient`, `ClientReply` and `FetchPiece` (M5a §6.3) and `TakeThere` (§6.1), 2026-12-29**. A peer refuses the bodies of another version, so both sides of a friend test take the same build.
- Unknown types are ignored; a malformed known type closes the link with `FrameError` (M3 rule).
- **Numbers are big-endian** (M0), and a body ends with its last field: a byte more is malformed.
- **`found`** is 0 or 1; anything else is malformed. **`len`** is 1 to `INVITE_BUNDLE_MAX` (7 200) wherever a message of this channel carries a bundle. A bundle is never empty: an empty answer is `found` = 0. *(These two lines were missing; our reference found it, 2026-12-30.)*
- Endpoints use M0's `Endpoint`: address 16 B (IPv4 as IPv4-mapped IPv6) ‖ port u16 = **18 B**. (Corrected at C2; this line said "family u8 ‖ 16 B ‖ port = 19 B".)

| type | name | direction | body after the version byte |
|---|---|---|---|
| 0x01 | `RelayHello` | relay → client | `relay_key` 32, `week` u32, `pow_nonce` u64, `caps` u8 (bit0 metered, bit1 data relay, bit2 holding), `rate_cap_kbit` u32, `sig` 64 = Ed25519(`relay_key`, `LABEL_RELAY_HELLO` ‖ link `node_key` ‖ week) |
| 0x02 | `Register` | client → anchor | `n` u8 (≤ `REGISTER_MAX` = 20), then n × { `tag` 8, `hold_until_min` u32 (0 = default), `flags` u8 (bit0 reserved invite tag, bit1 invite bundle follows, bit2 *held*, §6.1) } |
| 0x03 | `Registered` | anchor → client | `n` u8, n × { `tag` 8, `status` u8 (0 ok, 1 quota full, 2 refused), `hold_until_min` u32 } |
| 0x04 | `Unregister` | client → anchor | `n` u8, n × `tag` 8 |
| 0x05 | `CacheBundle` | client → anchor | `invite_tag` 8, `len` u16 (≤ `INVITE_BUNDLE_MAX`), sealed invite bundle |
| 0x06 | `FetchBundle` | any → anchor | `invite_tag` 8 |
| 0x07 | `BundleReply` | anchor → any | `invite_tag` 8, `found` u8, then (if found) `len` u16 and the bytes |
| 0x08 | `DropBundle` | client → anchor | `invite_tag` 8 (revocation) |
| 0x09 | `PunchRequest` | A → anchor | `target` 32, `len` u16 (= `PUNCH_SEALED_LEN`, 151: the plaintext has a fixed layout, `PUNCH_PLAIN_LEN` = 111), `sealed` (§4.5) |
| 0x0A | `PunchForward` | anchor → B | `observed` Endpoint 18, `len` u16 (= `PUNCH_SEALED_LEN`, 151), `sealed` |
| 0x0B | `RelayOpen` | A → anchor | `circuit_id` u32, `target` 32 |
| 0x0C | `RelayIncoming` | anchor → B | `circuit_id` u32 |
| 0x0D | `RelayAccept` | B → anchor → A | `circuit_id` u32 |
| 0x0E | `RelayClose` | any | `circuit_id` u32, `reason` u8 (0 done, 1 refused, 2 cap, 3 gone) |
| 0x0F | `ProbeRequest` | device → peer | `nonce` 16, `target` Endpoint 18 |
| 0x10 | `ProbeAsk` | peer → other peer | `nonce` 16, `target` Endpoint 18 |
| 0x11 | `ProbeDone` | peer → device | `nonce` 16, `sent` u8 |
| 0x12 | `InvitePunch` | joiner → anchor | `invite_tag` 8, `len` u16 (= `PUNCH_SEALED_LEN`, 151), `sealed` under `derive_key(LABEL_INVITE_PUNCH, seed)` (§15.28; single-use invites only) |
| 0x13 | `AskClient` | anchor → client | `ask` u32, `tag` 8 (M5a §6.3: somebody's `FetchBundle`, passed on; `ask` tells the askers apart) |
| 0x14 | `ClientReply` | client → anchor | `ask` u32, `tag` 8, `found` u8, then (if found) `len` u16 and the bytes, as `BundleReply`. One whose `ask` and `tag` the anchor didn't ask of this client, or no longer waits for, is dropped |
| 0x15 | `FetchPiece` | any → any | `first` 8, `tag` 8 (M5a §6.3: a further piece of the backup whose first one the other end gave under `first`; answered with `BundleReply` under `tag`, not `first`) |
| 0x16 | `TakeThere` | sender → its anchor | `n` u8 (≤ `REGISTER_MAX`), `flags` u8 (bit 0: `There` is wanted; the others 0), n × `tag` 8: recipients whose anchors it is to look up and take bundles to (§6.1, *Senders*). |
| 0x17 | `FetchThere` | client → its anchor | `relay` endpoint 18, `node_key` 32, `tag` 8: the piece under `tag` at that relay (§6.1, *Errands*). Answered with that relay's `BundleReply`, or with `There` if it couldn't be asked. |
| 0x18 | `There` | anchor → client | `n` u8 (≤ `REGISTER_MAX`), n × (`tag` 8, `status` u8: 0 brought, 1 nobody there, 2 not now) |

- **Relayed circuits are bounded** (orch, 2026-12-28; `hp-net` `node/circuits.rs`; the numbers are implementation constants).
  - *At the relay* a link takes part in at most 16 circuits (`CIRCUITS_PER_LINK`, as many as its streams beside the frame stream), and asks for at most 4 to one target (`CIRCUITS_PER_PAIR`). More are refused as `gone`.
  - A `circuit_id` in use is not given away: whoever else asks for it is refused, and the same question from its initiator changes nothing. Only the circuit's own two links accept and close it.
  - A circuit goes when either link goes (the other end gets `RelayClose`), when its streams end, and when both streams were not there within 30 s (`CIRCUIT_JOIN_WAIT`).
  - *At the called device* at most 16 calls (`RelayIncoming`) are under way on a link; more are dropped without an answer. A call's end-to-end endpoint is given up once neither its handshake nor a link uses it.
  - Before, an entry at the relay stayed until a `RelayClose` with its number, which any link could send; whoever asked for a number in use got the circuit; and a called device kept every endpoint until it stopped.
  - *Residual:* sixteen links that all call one device can keep its 16 places busy, 30 s at a time. Its direct links and its messages by anchors are not affected.
- **What waits for a link is bounded** (the Stand-in's finding, issue #1, 8129323754; *provisional, for orch*). A peer that keeps its link up and reads nothing never empties the queue of its link.
  - `hp-link` counts the urgent frames that wait for each link (`ManagerHandle::urgent_waiting`); net messages are sent as such.
  - A `FetchBundle`, `FetchPiece` or `AskClient` is dropped while 512 frames or more wait for its link (`ANSWERS_WAIT_MAX`). The backup pieces that the engine or a client (M5a §6.3) was asked for and has not given yet count as 8 frames each, the most one answer takes.
  - `Register`, `CacheBundle`, `RelayOpen`, `RelayIncoming` and `RelayAccept` are dropped from 1,024 on (`CONTROL_WAIT_MAX`). What would go to a third peer's link that has as many waiting (`PunchForward`, `RelayIncoming`, `RelayAccept`) is not sent: a circuit to it is refused as `gone`.
  - Dropped means without an answer, as if the frame had been lost. `BundleReply` with nothing would send a restorer away from a holder that has the piece; without an answer it asks again. An honest restorer has at most 44 questions out for one holder, which is 352 frames.
  - *What the router has for a link* (orch, 2026-12-28): the node takes no more frames from it while `LINK_FRAMES_WAIT_MAX` (256) wait, for the peer's tokens or for the link (`ManagerHandle::waiting`). Nothing is dropped: what stays with the router goes when the link has room, or over the next one. Before, a stranger that read nothing and said each second that it holds nothing made the queue grow by 4 frames a second.
- **Flow frames** (§4.7) use the M3 `Frame::Flow` body with a 1-byte `flow_type` (0x01 open, 0x02 data, 0x03 resume, 0x04 end).
- **Route channel:** `Refused` (§7.1) is `msg_type 0x0C`; `ROUTE_VERSION` goes from 1 to 2.
- **Golden vectors** for every type are regenerated in the same commit.
- **Fuzz targets:** `net_msg` (all types; since §15.28 seeded with every type's golden vector by `make_seeds.py`), `flow_frame`, `route_refused`.

---

## 6. `hp-node` wiring

### 6.1 Tag delivery and anchor holding

- **Client side.** The client registers its current tags with each anchor: device tags for the current and listen epochs (M2), `reply_tag`s of pending joins, and reserved invite tags with their hold.
  - A **reachable** device registers with at least one relay other than itself and does **not** announce its own tags (HLD §7.4).
- **Anchor side.** Registered tags become a router **duty**:
  - `hp-route` gains `Input::SetServedTags(Vec<Served { tag, client }>)`, one entry for each client of a tag, and a `StoreKind::Anchor(client)`.
  - Bundles on served tags are pushed on the client's link (case D: the client's interest filter holds them).
  - **Several clients per tag (M5a, 2026-12-23; orch's ruling, issue #1, 7982992451).** Own devices share their account's tags, on which a contact's long message travels once for all of them. An anchor used to serve a tag for one client, so the second own device, if it was away while the contact wrote and the contact was gone when it came back, never got the pieces. Now:
    1. A tag has every client that registers it. **A linked client always gets a place,** so nobody can keep another out, however many devices a contact brings. Of the clients without a link a tag remembers `MANIFEST_MAX_DEVICES` (8); the first to register go first. That costs a device nothing: when it comes back it registers again, with its new key, and gets what is held.
    2. **A hold goes to each client of its tags, once** (`Held::had`: its summary listed the bundle after it was sent on the link), and stays until its ack or its expiry. It does not go when every client has had it: a contact that registers the tag while the owner's device is away for long would otherwise use it up alone. What somebody has had makes room first, before anything that nobody had and whatever its postage, in the client's quota and on a reserved tag.
    3. A hold is **charged once,** to the client of its tags with the most room, so a contact that registers somebody's tag takes none of that one's room. When that client goes, it is charged to another.
    4. The anchor still holds the bundle when the client's ack comes, so it asks for the ack as any relay does. (Before, a hold left at the hand-over; the anchor never asked for its ack, and on links that just stay up the sender heard of the delivery only when something else changed.) **The ack ends the hold.** The anchor passes it on at once in an `AckPush` to the link the bundle came on, or to the link its sender has now if that one has ended, and puts it into the gossip table for a sender that makes contact later. Not into the main table: that renews the offer on every link, 75 frames for each message at an anchor with 80 links. No wire change. In the router tests the sender knows after 1 to 2 s, as over any relay; before, on quiet links not within an hour, and at an anchor with 80 links and a message a second after 133 s in the median, for half of the messages not in the 11 min of the run.
    5. A hold that somebody has had is a relay copy without a copy to give once its tag is served no more, or after the anchor started again: it goes to its recipient only.
    6. **An invite's tag has one client** (a registration with `REG_RESERVED_INVITE_TAG`, or a cached bundle): only the inviter hears how many requests come and when. It is taken over once that client has no link, as before. A tag that a device has registered without the flag cannot become an invite's, not even while the device is away.
    7. `IH_tag` is announced for a tag with a linked client and `IH_held` for one with a client that is away, both if it has both. A client with the mark *held* counts as away all the time.
    8. **The mark *held*** (bit 2 of `Register`'s flags; 2026-12-30). By rule 7 whoever knows a tag can ask the DHT whether its client is on. So a client puts the mark on every tag that others know than its contacts and own devices: the tags of old sets, of open invites and of joins, and all of its tags while somebody who was blocked knows the set that stands. The anchor serves such a tag as any other, and pushes at once if the client is linked. A relay puts it on its invites' tags. Whoever sends looks up both infohashes, as before, so it costs no time. *(Whoever registers a tag of a set at the same anchor is told the same, whether the client is there or not.)* *Residual:* an invite's tag has one client (6). Whoever has the link and registers it at the anchor is refused while the inviter is linked and gets it while the inviter is away, and so still learns it, and has the tag then. The anchor can't tell the inviter's new node key from a stranger's; a registration would have to prove whose invite it is.
    - **What a contact can do with it:** it knows a contact's tags, and can register them at that one's anchor. It then gets a copy of the sealed bundles for them and sees how many come, and when. Before, it was refused while the device was linked, and while the device was away it took the tag over: it saw the same, and the device got nothing. **What it can no longer do:** keep the device out, or take its bundles away. *One way is left:* it can register a tag of a later day as an invite's, before the device does, and stay linked. An anchor cannot tell the two apart. The device is refused that one tag there and asks again (§15.20); its messages come over its other anchor, a direct link or a mailbox, or when the contact goes.
    - **Its cost:** a bundle that nobody acknowledges (a piece of long content, of a request) is held to its expiry, and a device gets it again at each start, since it has a new key and an empty summary; it refuses it by its envelope. At most the quota, 256 KB for a client and 128 KB for an invite's tag.
  - **How many tags (M5a, 2026-12-23).** A client has at most `ANCHOR_CLIENT_TAGS_MAX` (64) tags at an anchor, and registers no more, its own first. All served tags and the anchor's own are at most `LISTEN_TAGS_MAX` (2 000), so that its interest filter stays below the limit above which nobody takes it (ALGORITHMS §1). Beyond either the anchor answers `QuotaFull`. That status was in the format, unused. A tag that is served already needs no room: another own device, or a contact, can always register it.
    - *The client* keeps a full anchor for the tags it did take, but looks for another one at once, as if it had none there. A full one makes way when a third would be one too many, and is not taken again for an hour. It also asks again as after a refusal (§15.20).
    - *An anchor that listens for more tags of its own later* lets clients' tags go: those of clients without a link first, and of these the ones whose hold ends first. It tells a client that is linked, with the same `QuotaFull`.
    - *That limits an anchor* to about 240 clients with 8 tags each. An attacker can take that room at one anchor with 32 or more connections. A client that is there keeps its place; a new one goes elsewhere.
  - If the client is disconnected, the bundles are held until the bundle's expiry or the hold, within the quotas: `ANCHOR_HOLD_QUOTA` (256 KB per client); and `INVITE_TAG_QUOTA` (128 KB per reserved tag), which evicts by postage bits then age (N7).
- **Tag announcements.** The anchor announces `IH_tag(T) = BLAKE3(LABEL_TAG ‖ T)[..20]` for served tags with a connected client. After a client disconnects, it announces `IH_held(T)` (`LABEL_HELD`) for tags with held bundles (holders announce). All of them once in a `RELAY_ANNOUNCE`; between two rounds, after a registration or a link's end, only those that are new (M5a).
  - **How it announces (M5a, 2026-12-30).** One announcement takes about 3 s on the real DHT. One after another, the last of a client's 64 new tags was found after some 4 min, and a full anchor's round took two hours. So:
    1. *One queue for all, and at most 16 are under way.*
    2. *What is new goes first, and the clients take turns,* so that nobody waits for one with many tags. While a repeat is due too, every fourth that starts is one: a client that changes its tags all the time could otherwise keep the others' from being announced until the DHT forgets them.
    3. *The repeats of a round start one each 2 s, a large round's within 15 min all the same.* Nobody waits for them, and each announcement writes to some 150 addresses, for which a home router keeps entries (`docs/spikes/dht-load.md`).
    3a. *Those announced longest ago go first,* since the DHT forgets an address after some 30 min (orch, 8217466412). So 64 tags that come right after a round began are announced again within 24 min, also at a full anchor. Once, after 2 000 tags came at the same moment, some wait 29 min. Those announced within the same 3 min go by infohash.
    4. *A round begins `RELAY_ANNOUNCE` after the last one began, but not before that one is through.*
    5. What a client gives up, or whose hold ends, before its turn isn't announced any more.
    6. *In a tick it costs the same whatever the number of tags,* 60 ns on a PC. What is to be announced is worked out only after a change or for a round: 1.1 ms with 2 000 tags.
    7. It has its limit of its own, beside the lookups' (`lookups.rs`).
    - *Found after, with the DHT's measured times:* the last of 8 new tags 6.5 s, half of 64 9.4 s, the last of 64 26 s (medians of 11 runs).
    - *What it shows:* nothing new. The DHT's nodes see the same announcements from the same address. A client's new tags came right after one another before, too. By the last time alone, each round would tell it anew, to whoever began to watch later: hence the 3 min, in which the clients are mixed.
- **Senders.** *(Changed 2026-12-29, orch, issue #1, 8198191634 and 8199861527.)* A sender whose recipient is on no link **has its own anchors take the bundle to the recipient's.**
  - *Why.* It used to look up `IH_tag(tag0)` and `IH_held(tag0)` and go to whoever was announced there. But all contacts of the recipient know its tags. Each of them could announce an address of its own, and learned who writes to the recipient, from where, and when.
  - *The sender* sends its anchors the tags (`TakeThere`): at once, again after 5 s, then after twice the time before, up to a minute. The anchors have the bundle already as any neighbour does (case R). An anchor that comes when its copies are spent gets it too (case T, `hp-route`): one copy more, from the author alone, and only while no link takes the bundle by D.
  - *The anchor* does it for its registered clients only. It looks up both infohashes and goes to those announced; its router hands over by case D. It tells the client nothing, unless that asked for word (*Errands*, below).
    - **To several, and until the ack.** Whoever is announced may take the bundle and say nothing. The router keeps the last copy at every hand-over by case D (F2 (7)), so the bundle stays until its ack or its expiry as a relay's.
    - **An address where no relay has shown itself yet** (a valid `RelayHello`) gets one try in 10 min, its IP two, and all of them together 120 in an hour; of those that one lookup finds (a tag has two) one as they come and one drawn at random from all the others at its end, so whoever answers first or announces many doesn't take every place. Known relays (for a day) count against none of it. A link to somebody without a valid hello within `HELLO_WAIT` is closed, and one to a relay after 15 min in which no tag led there.
    - A client has 64 tags looked up at once and one a second after that. A tag is looked up again after 5 s, then after twice the time before, up to 5 min, whoever asks: the links to where it led stay, so what comes meanwhile goes there at once. The lookups go through the one queue (`node/lookups.rs`), 16 at a time beside this device's own 32. Known relays are dialed at a lookup's first answer.
  - *Without an anchor.* A device that wants anchors waits for one, 60 s from the first search that found relays (one that finds nobody means that it is offline), and then goes itself, **but only for tags of contacts and of its own account.** Whoever can disturb its anchors would otherwise get the address after all. To anybody else, a member of a group who is no contact or a newcomer without an answer, it never goes itself.
  - *A relay* goes itself: its address is public.
  - *What a sender's anchor learns by it:* to which tags its client sends. A tag changes every day and names nobody to whoever has no key for it; an anchor that is also a contact of the recipient knows it. Before, the recipient's anchor saw the sender's address instead, and now it doesn't.
  - *What is left.* A contact who announces itself sees that some anchor asks for the recipient, and when. A sender's presence race goes to the anchors that the contact's own sealed record names, as before. A joiner still looks up an invite's tag itself (§6.2, *Joiner*): whoever has the link can announce an address there.
- **Errands** *(2026-12-30, for M5b, layouts §5.5; `hp-net` `node/there.rs`)*. Two things that a group needs from a member's own anchor, since a member goes nowhere itself. Nothing in the engine asks for them yet.
  - *Word of what came of a tag.* With bit 0 of `TakeThere` the anchor answers with `There`, once for each tag, several in one message, and at its next tick (500 ms).
    - **Brought:** its router has handed a bundle for the tag over by case D, to somebody with a valid `RelayHello` or to a client that registered the tag here. Or another client is registered here with the tag, not as an invite's: then this is the recipient's anchor.
    - **Nobody there:** both lookups are over and named no address.
    - **Not now:** somebody is announced, but nothing was handed over within 15 s of the lookups' end (60 s in all); or the client has no room for another lookup.
    - A tag that isn't looked up again yet (*Senders*) is answered from what is known of it. The next lookups come after 5, 15 and 35 s, so a client that wants three looks asks at 0, 5 and 15 s.
    - *What "brought" doesn't say.* That anything arrived: whoever is announced may take the bundle and say nothing, and any client may register any tag. And it is said to all clients that wait for word of the tag, for whichever bundle went. Only the ack counts.
  - *A piece at a relay that somebody named* (`FetchThere`: a group's operation, manifest or `ObjectRef`). Otherwise whoever writes a reference to a relay of its own gets the address of each device that follows it *(orch, 8198191634)*.
    - The anchor asks only a relay whose hello it has checked on that link. If it asked any peer with that node key, a client could have another client asked, and would learn that it is here and what it has. Such a request ends as "not now", like one to a relay that doesn't answer.
    - It goes to an address where no relay is known at most once in 10 min, two for an IP, 30 in an hour for one client and 120 for all; public IPv4 only. Apart from the tries of *Senders*, which a client could use up otherwise.
    - A piece costs the client as much of its room as a tag (64 at once, one a second after that). 64 at a time for one client and 1 024 in all, and each counts as an answer of 8 frames on the client's link (`node/bound.rs`). After 30 s it's "not now".
  - *What the anchor learns by it:* which relay the client wants a piece of, its tag, and how large it is. The piece is sealed. The relay learns that some anchor wants it.
- **Coming online.** A device collects through ordinary case D in two ways *(changed 2026-12-29, the Stand-in and orch)*:
  - *At its own anchors of before.* A bundle for a tag waits where the tag was registered. So the device remembers the relays that were its anchors in the last `ANCHOR_HOLD_MAX_RESERVED` (7 days, as long as an anchor holds an invite's tag; at most 16), sealed in its store, and goes back to them: at once, after a minute, then after twice the time before, up to 10 minutes. It shows its private tags there as at its anchors (§6.2) and registers its tags *(2026-12-30)*, once a valid `RelayHello` has come on that link: an address moves on, and whoever has it after a few days may be anybody *(orch, 8197076264)*. A leave empties the list.
    - *Why it registers.* An anchor's hold goes only to the clients of its tag, and a device has a new node key after each start. Until then it was at its anchor of before within 3 s and got nothing there before its search for anchors was over: 27 to 52 s after the start with the DHT's measured times.
    - *What it costs.* That anchor serves and announces the tags for 3 days more after each visit, so up to 10 days after it was one.
  - *At holders in the DHT.* It runs `get_peers(IH_held(T))` (batched, at most 32 per minute) **for the device and account tags of the own set that stands, and for no other.** It connects to whoever is announced there. An open invite's tag is known to everybody with the link, a join's reply tag to the inviter, an old set's to whoever was blocked; each of them could announce an address of their own and learn the device's when it came. (It did so until this change: a device came to whoever had its link within a minute.) While a block's key change is still to come, or another own device's hasn't arrived, it asks for none.
  - *What is left:* between a block, removal or revocation on one own device and its arrival at another, that other one still asks for the old set's tags.

### 6.2 Invites end to end (HLD §5.3, §7.5)

- **Creating an invite.** The inviter caches the sealed invite bundle:
  - on each anchor (`CacheBundle` with a reserved hold of up to 7 days);
  - on its mailboxes (they hold the bundle as a bundle on `invite_tag`, M2 duty);
  - for **single-use** invites only, on the DHT as M0 `InviteBundleSealed` items (≤ 900 B each, key `invite_dht_key`, salts 0..n), republished while online.
  - It also announces `invite_knock` (single-use only).
- **Opening an invite.** Sources are raced: `get_peers(IH_tag(invite_tag))` or `IH_held`, then `FetchBundle`; the DHT items; or a direct link via `invite_knock` (single-use only).
- **Single-use:** the first valid request wins (M1); later ones are rejected and answered with nothing.
- **Reusable:**
  - each request needs confirmation (M1 lanes);
  - **no knock and no DHT items**, and the inviter never dials a requester before acceptance;
  - a publicly reachable inviter registers `invite_tag` with another relay (address-privacy rule, tested with the tap, §9.2). It takes anchors for its manifest object in the same way (M5a §6.3).
- **Revocation:** `DropBundle` and `Unregister` on every anchor; the M1 prekeys are deleted; held requests for the tag are dropped.

### 6.3 Flooding (HLD §5.3 item 4–6, ALGORITHMS §14)

- **M1 already has:** the lanes, escalating work (`w` 5 → 12, retry after 6 h), and protected mode.
- **M4 adds:**
  - on the requester's device, the re-send schedule over the network;
  - at anchors, the 128 KB reserved-tag quota with N7's eviction;
  - on the inviter's return, draining the relays (§6.1).
- **Protected mode** republishes the cached bundle with `min_work + 3`.

### 6.4 Blocking (HLD §5.6)

A block:
1. adds the account to the blocklist (M1);
2. **rotates the own address key set** (new `addr_key` and `tag_key`) and sends it to every remaining contact in their sessions (M1 AKS path), so the blocked account can no longer compute presence keys or tags;
3. republishes presence under the new blinding;
4. unregisters the old tags at the anchors once `AKS_OLD_LISTEN` has passed.

The blocked account's bundles fail at the session (M1). Its presence lookups fail because it cannot derive `A'`.

### 6.5 Contribution policy for internet duties (HLD §7.4 table, ALGORITHMS §8)

| Level | Relay role | Anchor holding and signalling | Data relay | Caps |
|---|---|---|---|---|
| `Full` | yes, if reachable | yes | yes | 256 kbit/s, 2 GB/day |
| `FullMetered` | yes, if reachable; chosen last (unmetered first) | yes | yes | 128 kbit/s, 300 MB/day; `metered` bit set |
| `SignalAndHold` | holding and signalling only | yes | no | — |
| `Paused`, `Suspended` | no | own traffic only | no | — |
| `RadioOnly` (roaming) | no | no | no | — |

Rate caps use one token bucket on relayed bytes; daily caps reset at local midnight.

### 6.6 Account-state backup: the blocklist (HLD §5.5; ⚑Q3)

So that "the block survives phrase recovery" can be tested:
- M4 builds the account-state backup blob **with the blocklist, the own AKS and the contact list** (the other fields wait for M5).
- It is encrypted under `backup_key` and sent as a held bundle to the **recovery tag of the current week** on the device's anchors with a 7-day reserved hold, and to mailboxes if any. It is re-posted each week under the new tag.
- **P2:** the tag rotates weekly: `recovery_tag(w) = KDF(root_seed, LABEL_RECOVERY_TAG ‖ w_be4)[..8]` with `w` the ISO week. It is never a lifetime pseudonym.
- A recovering device:
  1. derives the recovery tags of the current week and the previous 5 from the phrase (the 7-day hold plus slack);
  2. collects via `IH_held(recovery_tag(w))` for each;
  3. restores the blocklist.
- **No presence record and no recovery DHT key in M4.** Collecting through holders announce needs neither: the holder is found by `get_peers` on the held infohash. HLD §5.5's recovery presence lets mailboxes *push* the blob; that waits for M5 mailboxes.

### 6.7 `hp-api` and `hp-cli`

- **Event** `NetState { dht: bool, nat: NatClassApi, reachable: bool, relay_role: bool, anchors: u8, metered: bool }`, sent on change. No addresses, as in M3.
- **No new user commands.** D17: nothing turns relaying off.
- **`hp-cli` test flags:** `--bootstrap <host:port>,…`, `--no-internet`, `--sim-net <harness socket>` (§9).

---

## 7. M3 carry-overs (built first)

### 7.1 The refusal signal

- A receiver that refuses bundles for want of tokens collects their ids and sends `RouteMsg::Refused { ids: Vec<[u8; 16]> }` (route `0x0C`, at most 60 ids, batched every 200 ms) on that link.
- The sender removes each id from the link's "sent since" set and re-decides it once its pacer has tokens (M3 (e) path). Nothing else is re-sent.
- **Measured:** the M3 PC↔phone p95 was 24–29 s. With the phone unavailable, it is measured on the PC with two `hp-cli` nodes over a lossy-pacing harness link, and on the PC↔phone LAN when the phone is back. Before and after are reported.
- **A1 must pass its gates.** In the sim the signal applies to S links too.

### 7.2 "Sendable but not queued"

- Reproduce with the M3 trace (`traces-m4/paused-relay-with-h-fail.txt`), with `why_not_all` extended to also report bundles that are sendable but absent from every queue, and why the last plan skipped them.
- Fix it, or show it is harmless (only transient between plans). The finding and the test are recorded in the as-built.

---

## 8. Constants (new; `consts.rs`, HLD §17)

| Name | Value | Note |
|---|---|---|
| `NODE_KEY_ROTATION_INTERNET` | 24 h | HLD §7.1 |
| `ANCHOR_KEEPALIVE_WIFI` / `_MOBILE` | 25 s / 55 s | HLD §7.4 |
| `KNOCK_SLOT` / `KNOCK_POLL` | 10 min / 30 s | HLD §17 |
| `KNOCK_POLL_FAST` | 3 s | **Owner decision (2026-12-01, C2):** the knock and invite-knock polls run every 3 s while the device has an open invite of its own or the app is in the foreground (`hp-api` `Command::Foreground(bool)`; `hp-cli` counts as foreground). Otherwise, and always on a metered network, when Paused or in battery saver, `KNOCK_POLL` (30 s). |
| `PUNCH_WINDOW` | 5 s | HLD §17 |
| `PRESENCE_EPOCH` / `PRESENCE_REPUBLISH` | 6 h / 45 min | HLD §17 |
| `PORTMAP_LEASE` | 2 h | new |
| `RELAY_POW_BITS` | 11 (measured, then set) | new; Argon2id REQUEST profile |
| `RELAY_ANNOUNCE` | 20 min | new |
| `REGISTER_MAX` | 20 tags per message | new |
| `INVITE_BUNDLE_MAX` | 6 144 B; **7 200 B since M4c** (8 DHT pieces; M4c spec §2 item 7) | new; the invite bundle is about 4.5 KB (7.2 KB since M4c) |
| `NODE_CACHE` | 64 nodes | new |
| `REFUSED_BATCH` / `REFUSED_MAX` | 200 ms / 60 ids | new |
| `ANCHOR_HOLD_QUOTA`, `INVITE_TAG_QUOTA`, `ANCHOR_HOLD_MAX`, `RELAY_RATE_CAP*`, `RELAY_DAILY_CAP*` | as HLD §17 | existing |

Labels (`hp-crypto` `labels.rs`): `PRESENCE_BLIND` and `PRESENCE_SEAL` exist (M0); new: `hushpeer/v1/net/knock`, `net/relay-swarm`, `net/relay-pow`, `net/relay-hello`, `net/tag`, `net/held`, `net/punch`, `net/recovery-tag`. (Corrected at C2: labels have exactly four parts, `hushpeer/v1/<area>/<name>`, so `/relay/swarm` became `relay-swarm`. The relay PoW's Argon2id salt is the first 16 B of BLAKE3(`net/relay-pow`), because the profile takes a 16-byte salt.)

---

## 9. Tests

### 9.1 Sim harness `crates/hp-netsim` (N1)

A deterministic in-process network with an injected clock:
- **Virtual hosts** with IPv4 and/or IPv6 addresses.
- **NAT boxes**, composable for CGNAT chains:
  - mapping: endpoint-independent, address-dependent, address-and-port-dependent (symmetric);
  - filtering: endpoint-independent, address-restricted, port-restricted;
  - hairpinning on or off;
  - mapping lifetime.
- **IPv6** with a stateful firewall (open or blocking).
- **An in-memory DHT** implementing `DhtApi`: BEP-5 stores the observed source address; BEP-44 checks the signature and seq.
- **`Datagrams`** over the virtual network, so the real `quinn` stack and the M3 masked envelope run unmodified.

`hp-net` runs against it through §2.1's traits. Each scenario reports the tier that connected, the time, and the bytes relayed.

### 9.2 Acceptance (brief step 3, adapted by N1)

1. **NAT matrix (sim):**
   - every pair of {no NAT, full cone, address-restricted, port-restricted, symmetric, CGNAT without hairpin, IPv6-open, IPv6-firewalled};
   - **tiers 3 and 4 succeed exactly where RFC 4787 reasoning allows; every remaining pair connects through tier 5** (orchestrator, C2; it replaces "with a relay: tier 3 succeeds wherever the NATs are not both symmetric", which was too strong, §14.5);
   - without one: tier 4 succeeds in ≤ 40 s simulated time wherever it can;
   - symmetric ↔ symmetric falls back to tier 5.
   - Real runs are added when a reachable network exists (N1).
2. **Presence on the live DHT** (PC, two processes): publish and lookup, warm lookup ≤ 1 s, 20 runs.
3. **Offline first contact (§7.5), sim:**
   - A creates an invite and goes offline;
   - B opens it, sends a request and a message, and goes offline;
   - A returns through a different relay and receives both;
   - B returns and receives A's reply;
   - then the same with no relays and both online, through tier 4.
4. **Invites (sim, plus `hp-node` two-process on the PC):**
   - a second single-use request is rejected;
   - three accounts join through one reusable link, each confirmed;
   - after revocation a fourth request fails;
   - **tap:** the inviter's addresses never appear in any datagram, DHT reply or net message a reusable-link requester receives before acceptance.
5. **Abuse (sim):** 10 000 junk requests while the inviter is offline.
   - A mutual-contact-proof request is delivered on return.
   - A stranger's request is delivered within its escalation schedule.
   - Held ordinary messages are unaffected (separate quota).
   - Protected mode triggers.
6. **Blocking (sim and `hp-node`):** after a block and the AKS rotation, the blocked account's bundles are undeliverable and its presence lookups fail; after phrase recovery the blocklist is restored (§6.6).
7. **Carry-overs:** the refusal signal (before and after), A1 gates, and §7.2.
8. **Regression:**
   - all earlier tests on Windows and in WSL;
   - clippy on all `hp-*` crates;
   - fuzz targets 10 min each in WSL;
   - port mappings removed. The owner's router does not list its mappings, so the evidence is each remove call's `Ok` in the trace, with the lease (`PORTMAP_LEASE`, 2 h) as the backstop (orch, 2026-12-08; §15.25). This replaces "the test lists the router's `hushpeer` entries at the end";
   - `cleanup.md` current.
9. **Benchmarks (PC; the phone when it is back):**
   - start-up to "reachable" or "anchored";
   - presence publish and lookup;
   - time to connect per tier (sim and real where possible);
   - relay throughput through `StreamDatagrams`;
   - the relay PoW time.

### 9.3 Unit and property tests

- **Blinding:** `A'` from the public side equals the signing side; signatures verify with `A'`; different epochs give unlinkable keys.
- **Presence:** sealing round trip.
- **The race planner** over a table of states.
- **The knock infohash** and slot rollover.
- **Net messages:** round trip, rejection and golden vectors for every type.
- **`HookSocket` and `StreamDatagrams`:** QUIC handshake and 10 000 frames in order.
- **`ResumeAt`:** a synthetic 50 MB transfer survives a leg change with no gap or duplicate.
- **Anchor quotas and N7 eviction.**
- **Port mapping:** CGNAT detection refuses to use a mapping.

---

## 10. Build order and checkpoints

| Checkpoint | Content | Message to orch |
|---|---|---|
| **C1** | §7 carry-overs with A1; `hp-crypto` blinding; presence publish and lookup on the live DHT (PC); `HookSocket`; NAT classification | numbers: refusal before and after, A1, presence timings |
| **C2** | `hp-netsim`; the race tiers 1, 2, 4; tiers 3 and 5 with anchors; net channel; the NAT matrix | the matrix table |
| **C3** | tag delivery, holding, holders announce; invites end to end; offline first contact; flooding; blocking with recovery; benchmarks; the M4 report | the acceptance list |

---

## 11. Not measured, and why

- Real home ↔ mobile, mobile ↔ mobile and home ↔ home across routers: no second network (S1, owner).
- The router's IPv6 inbound policy: the port check was not completed (S1).
- Mobile NAT class and mobile DHT timings: the phone is unavailable.

These stay in the report as "not measured" until a network exists. The sim results carry acceptance (N1).

---

## 12. Questions (⚑) and answers (`docs/spec/M4-approval.md`)

- **⚑Q1 — a second IPv6 socket:** accepted.
- **⚑Q2 — eviction at anchors:** postage bits, then age. No cleartext work header.
- **⚑Q3 — a partial account-state backup in M4:** accepted, with P2 (§6.6). The rest waits for M5.
- **⚑Q4 — preferring relays run by contacts:** deferred to M5. M4 uses the other ranking keys.
- **⚑Q5 — `RELAY_POW_BITS`:** start at 11, measure on the PC, report at C1. The phone value follows when the phone is back.
- **Also from the approval:** N6 is benchmarked as relayed-leg throughput against a direct leg (stacked congestion control). The IPv6 inbound check stays NOT MEASURED until the owner runs it with a listener started on request.

---

## 13. As built (checkpoint C1, 2026-12-01)

1. **Refusal signal (§7.1).**
   - `RouteMsg::Refused` (0x0C, `n u16 ‖ n × id`, 1..=60) and `ROUTE_VERSION` 2: a version-1 `Hello` is refused. Golden vectors are regenerated (`route_hello`, `route_part_first`, new `route_refused`).
   - The router collects ids refused at the token bucket per link and sends them at each `Tick` (at most every 200 ms) or as soon as 60 are pending. The sender clears them from "sent since" and re-decides them (`requeue`).
   - Flag `m4_refusal_signal`, on, pinned.
   - Router test: within 25 s, 100/100 bundles reach the receiver with the signal and 64/100 without.
   - A1 is unchanged (98.0 / 99.1 / 99.5 % at 28.4 / 30.0 / 24.4 tx): the simulator has no token refusals.
   - Loopback p95 (`hp-api` bench, 100 each way at 20 msg/s): 4.83 s (M3: 5.5 s).
   - **PC↔phone LAN (2026-12-01, `tools/phone/pcphone.py`, 100 messages each way, 2 runs per variant; both ends built from c2c0e40, "off" with `m4_refusal_signal` false on both ends):**

     | variant | PC→phone p50 / p95 / max | phone→PC p50 / p95 / max |
     |---|---|---|
     | signal on, run 1 | 2.73 / **7.39** / 8.42 s | 0.45 / **3.53** / 4.98 s |
     | signal on, run 2 | 3.20 / **8.64** / 9.36 s | 0.85 / **4.44** / 5.10 s |
     | signal off, run 1 | 4.39 / 8.40 / 28.59 s | 0.46 / 27.19 / 28.50 s |
     | signal off, run 2 | 2.32 / 28.63 / 29.68 s | 0.57 / 25.34 / 84.15 s |

     - Every run: 100/100 each way, 0 duplicates, graph order equals send order on both sides; contact 5.3–7.8 s.
     - "Off" reproduces M3's 24–29 s tail. "On" brings p95 to 3.5–8.6 s and the maximum to 9.4 s.
     - Token-bucket refusals per run were similar (34–59), so the gain comes from re-offering refused bundles, not from fewer refusals.
2. **"Sendable but not queued" (§7.2).**
   - Reproduced with a detector over the 5 s diagnostics: a link where held bundles are sendable while every queue is empty, in two consecutive samples.
   - One cause found: a relay that **resumed from Paused** did not re-decide what had become sendable while it was paused (a peer's interest that arrived during the pause), so those bundles waited for the next plan (≤ 30 s).
   - A fix (re-queue all held bundles on every link when leaving Paused) was tried and **reverted**. It gave no measurable gain: slow chain runs were 2/5 before and 2/10 after. The paused-relay test in the full parallel suite failed 2/8 with it and 1/9 without, indistinguishable.
   - Remaining "sendable" residues are bundles sendable by a non-D case that the planner legitimately does not plan.
   - **Judged harmless:** the next plan clears it.
   - **Open:** the paused-relay test is intermittent (about 1 in 10 full-suite runs): C's request occasionally takes more than the test's 120 s through B. This is consistent with the M3 open item (summary Bloom false positives on fragments created before the peer's summary).
3. **Presence.** M0's blinding (§4.3) and seal (§6.7) are used as they are (§3.2 corrected). `hp-net::presence`: `seal`, `open`, `signable`, `signed_item`, `publish`, `lookup`. Unit tests: seal round trip, wrong key or epoch, fresh nonce, blinded item verifies under the contact-derived `A'`.
   - **Live DHT (PC, two nodes, 20 runs):** found 20/20; lookup median **268 ms**, p95 **419 ms** (target ≤ 1 s); publish median 3.3 s, p95 4.5 s.
4. **`HookSocket`.** QUIC (M3 PQ TLS, masked envelope) on the DHT's own socket: handshake 20 ms and 10 000 frames in order in 68 ms on localhost; afterwards the same socket still answers KRPC. `hp-link` gained `QuicNode::with_socket`.
5. **NAT classification.** `hp-net::nat::{classify, sweep}`. Live: `PortRestricted` (endpoint-independent mapping) from 7 agreeing reports. After the ISP removed the CGNAT, the router's external address x.x.x.x equals the DHT reflexive address (22 reports): no CGNAT. A UPnP mapping was added and removed (`cleanup.md`).
6. **⚑Q5 `RELAY_POW_BITS`:** Argon2id REQUEST profile, 20.8 ms per evaluation on the PC, so 11 bits takes about **43 s** expected (10 bits about 21 s). Kept at 11 for the orchestrator's decision.

## 14. As built (checkpoint C2, in progress)

### 14.1 The intermittent paused-relay test: two causes, two router rules

The test is `hp-node` `two_nodes::a_paused_relay_carries_only_its_own_traffic`; it failed in about 1 of 10 full-suite runs. Both causes were found with a temporary id trace.

1. **Unsent own bundles skip the summary Bloom** (`m4_unsent_skips_summary`, accepted by orch, pinned on).
   - The M3 rule "an own bundle created after the peer's summary skips its Bloom test" compares `eligible_at > summary_at`. A summary that arrives in the same engine iteration as a batch of own bundles has an equal time, so the rule missed it.
   - One bundle hit a false positive (about 1%) and waited for the next summary (54 s).
   - Rule: an own bundle that has not yet been sent on any link (`Held::unsent`) skips every summary Bloom test, because no peer can hold it. This is exact (0 false positives for this case), needs no wire change, and costs no bytes. **Since M5a (2026-12-23) for D and D′ only** (ALGORITHMS §4.4, "A stranger's summary counts for own bundles too"): a peer that claimed everything got exactly the bundles this device wrote.
   - After a restart, an own bundle that a peer already holds may be offered once more; the peer refuses it as a duplicate.
2. **Deferred delete of handed-over copies** (`m4_deferred_delete`).
   - **The problem:** L and F hand all copies to the peer and delete the sender's entry; R gives half. A paused peer refuses every foreign bundle ("paused") and says nothing, so an L or F handover to it destroyed the bundle (an invite fragment in the failing run), and R's given copies were lost.
   - **Rule:** a Message bundle handed over by L, F or R is recorded as *handed* to that link: the copies given, and for L and F the sender's whole entry. When the peer's next summary arrives, a handed bundle it lists is confirmed and forgotten. One it does not list is restored: the copies go back to the held entry, or the whole entry is admitted again and removed from the released set (unless acked or expired). It is then decided again on every link.
   - **Symbol bundles are excluded:** summaries do not list Symbols, so they keep the immediate delete. They are erasure-coded, so a lost Symbol costs little.
   - **The end of a contact (orch's rule, as asked):** if the link ends before a newer summary from that peer, the handed copies are restored. Measured on A1, this **misses the tx gates**:

     | online | delivered | tx/msg | peak held+parked |
     |---|---|---|---|
     | 0% | 99.7% | 53.8 | 35 |
     | 10% | 99.7% | 52.1 | 64 |
     | 30% | 99.7% | 39.5 | 39 |

     Gates: 0% ≥ 97% at ≤ 35 tx; 30% ≥ 98% at ≤ 27 tx. Baseline (C1): 98.1% / 28.4, 99.1% / 30.0, 99.5% / 24.4; peak held 21 / 60 / 31. Most Bluetooth contacts end before the next summary (every 30 s, `CONTACT_REEVALUATE`), so R's copies come back and copies multiply. This rule can also create an extra copy when the peer did receive the bundle.
   - **Adopted by orch: the variant** (`m4_dd_restore_on_down` = false, pinned): a link that ends before the confirming summary counts the handover as delivered (the M3 behaviour). Only a newer summary that does not list the bundle restores it. A paused relay keeps its link and keeps sending summaries, so its refusals are still caught.

     | online | delivered | tx/msg | peak held+parked |
     |---|---|---|---|
     | 0% | 98.2% | 28.9 | 21 |
     | 10% | 99.2% | 30.6 | 60 |
     | 30% | 99.6% | 24.7 | 32 |

     All gates pass, and occupancy is at the C1 level. Orch's first rule is kept as a data point: **99.7% delivered at about 1.9× tx** (sim switch `--dd-restore-on-down`).
   - **Chain test with rule 1 and the variant:** the full `two_nodes` suite passed **20/20** (C's request through B in 9–41 s). With rule 1 alone it was 19/20, the failure being cause 2.
   - Router test `copies_refused_by_a_paused_peer_come_back_at_its_next_summary`: A keeps 4 copies after the second spray (restored to 8, then halved). With deferred delete off it fails with 2.
   - **Residual:** a handover that the peer refused, followed by the link ending before its next summary, is still lost, as before M4.
     - **Tried for own bundles on 2026-12-22, and dropped** (M5a, `m5_own_stays`; Stand-in; orch, issue #1, 7970121457). L and F took an own bundle's copies, not the bundle, and one copy came back when the link ended before the handover was confirmed. It broke origin ambiguity (HLD §9): only the author of a bundle offered it again, sent it to its recipient after giving all copies away, or listed it for longer than `SUMMARY_RELEASED_S`, and a neighbour can bring each of these about.
     - **The same rule for every holder, on in production** (M5a; orch's ruling of 2026-12-23: with one copy back after L only; `m5_stays`, `m5_copy_back`; sim switches `--no-stays`, `--copy-back never|l|both`):
       1. **It stays.** L and F take the copies, not the bundle: its holder, the author or any relay, keeps it with 0 copies. Only D (and D′) sends it, to a peer whose interest filter has one of its tags, until its ack or its expiry. Not for symbol bundles; an anchor's holds and mailbox copies are as before.
       2. **One copy comes back** when the link ends before the peer's summary confirmed the handover, unless the bundle got copies back meanwhile. Production: after L only (`l`). The simulator also has `both` (after L and F, the rule first proposed, (a)) and `never`. A summary that does not list the bundle, or a `Refused`, gives every copy back, as before.
       3. **The author acts as a relay from the handover on** (`Held::acts_own`): its place in the queues and plans, the summary exceptions for own bundles, Paused (it is not sent) and the lookup of its recipient's anchor are a relay's. It stays charged to the own store.
       4. **Eviction.** A bundle with 0 copies goes before every bundle with copies, whatever its rank. An own bundle handed over also counts against the relay quota there and is evicted at its place among the relayed ones, so a full store drops it when a relay would. An own store that is full drops its lowest own bundle with 0 copies for a new one. `Hello`'s free store counts bundles with 0 copies as free, and own bundles as used. An ack for an own bundle that a full store dropped goes to the gossip table, as a relay's does.
       5. **Summary.** Bundles with 0 copies are listed while they are held, with the released ids and after the bundles with copies, newest handover first, within `SUMMARY_MAX`. An evicted one stays listed for the rest of its 6 h, as a released one.
       6. **Relay store on disk.** The row stays, with 0 copies; while the handover is not confirmed it is written with the copy that a stop (which ends the link) would give back. No format change.
       - **A1** (BtDevice, seeds 1 / 2 / 3; delivered % / tx per message; limits: 35 tx at 0 %, 27 at 30 %):

         | online | before | (a): stays, copy back after L and F | copy back after L only | no copy back |
         |---|---|---|---|---|
         | 0 % | 98.2/25.5, 99.2/28.3, 98.2/28.5 | 99.2/31.9, 100/33.3, 99.8/33.5 | 99.2/25.5, 100/25.8, 99.8/27.5 | 99.0/25.2, 100/24.8, 99.5/26.2 |
         | 10 % | 98.8/28.0, 100/28.3, 99.2/29.5 | 99.2/33.9, 100/35.4, 99.8/34.2 | 99.2/28.6, 100/28.4, 99.8/28.9 | 99.0/28.2, 100/27.2, 99.8/27.9 |
         | 30 % | 99.0/23.5, 100/23.4, 99.5/22.2 | 99.2/**28.2**, 100/**29.2**, 99.8/26.6 | 99.2/23.8, 100/24.0, 99.8/22.7 | 99.0/23.4, 100/22.8, 99.8/21.7 |
         | mean median delay at 0 % | 105 min | 71 min | 78 min | 78 min |

         **(a) misses the limit at 30 % online** (28.0 on average, 2 of 3 seeds). Most Bluetooth contacts end before the next summary, so after F nearly every handover leaves a copy at both ends. After L only every limit holds, so that is the rule. Measured again with the final production values and both 72 h rules (M5a §5.3) in the build: the same numbers to the seed, 99.2/25.5, 100/25.8, 99.8/27.5 at 0 %, 99.2/28.6, 100/28.4, 99.8/28.9 at 10 %, 99.2/23.8, 100/24.0, 99.8/22.7 at 30 % (no A1 bundle is older than 72 h).
       - **Stores** (own and relay bundles per device, hourly, 3 seeds): 0 % online: mean 3.2, most 23 before; (a) 5.0 and 31, of them 1.3 and 12 with 0 copies; after L only 4.8 and 28 (2.1 and 17). 10 %: 4.3 and 61; (a) 5.4 and 58; L only 5.2 and 55. 30 %: 3.5 and 31; (a) 4.3 and 36; L only 4.1 and 35. Under 0.02 % of the relay quota. Bytes on the air fall by 2 % (a) and 7 % (L only) at 0 %.
       - **With a full store** (`check4`: 64 bundles, 20 symbol bundles a step): 39.5 % delivered before, 46.0 % with (a), 46.8 % with no copy back. 21 and 37 message bundles with 0 copies were evicted while a symbol bundle was held. ALGORITHMS §16 item 4 said 0; orch accepted the exception (ALGORITHMS §6), since such a bundle has copies elsewhere and before, the holder had deleted it at the handover. The final production values: 46.8 %, 37 such evictions.
       - Tests: `hp-route/tests/stays.rs`. The loss itself (E, Bob, N) with every variant; and `an_author_does_nothing_a_relay_in_its_place_would_not_do`, which runs one holder as the author and as a relay, handing over by L and by F, under the same neighbours (links that end early, reconnects, claimed interest, a pause, 7 h, a store that overflows, the ack) and compares every frame it sends.
       - **Residual, F** (accepted with the rule). A handover by F whose link ends before the peer has the bundle stays lost, unless the holder itself meets the recipient or one of its mailboxes (D): no copy comes back, so the holder gives it to no other carrier. As before M5a, except that then the holder could not give it to the recipient either.
       - **A restart** makes no difference between the two: M5a §5.3, "The author's own 72 h", point 4.
       - **Not closed by it:** until its handover, an own bundle is never evicted and goes ahead of relayed ones (as before; ALGORITHMS §4.3); with F, the last class, a peer can see that order: the author's last copy comes before others' sprayed ones, a relay's after them. What happens once 72 h have passed: M5a §5.3.
3. **A paused node announces no free store** (`m4_announce_full`, orch, pinned on). No wire change.
   - A paused node sends `Hello` with `store_free_kib = 0`, and re-sends `Hello` on every link when it enters or leaves Paused. A repeated `Hello` replaces the stored one.
   - Toward a peer whose latest `Hello` says 0, whether paused or genuinely full, senders use only D and D′ (to the peer's own tags), never L, G, R or F.
   - A new flag would have been a wire change, because the flags byte rejects reserved bits.
   - This closes the residual above, except for bundles handed over before the peer's new `Hello` arrives; deferred delete covers those while the link lasts.
   - It tells neighbours no more than refusals already do.
   - **What a pause itself shows** (threat note, orch, 2026-12-23): a paused node carries nothing for others, so every bundle it sends is its own, and its neighbours know that. That is what the pause is for (battery, metered links); nothing in the router hides it.
   - Any other device says 1, however much room it has (M2 §0.2 R2, since 2026-12-23), so `Hello` is the same for every device in an hour, but for "full or paused". Its other fields are fixed today: `uplink` 0, `metered` 0, `battery` 3, and `frame` is the link's. **Whoever fills one of them later** gives a neighbour something to know a device by.
   - Router tests: `a_paused_peer_is_offered_nothing_foreign`, and `copies_refused_by_a_paused_peer_come_back_at_its_next_summary` (which switches the announcement off to test deferred delete alone).
4. **Final measurements, rules 1–3 together (production values):**
   - A1 BtDevice: 98.2% / 28.9 tx, 99.2% / 30.6, 99.6% / 24.7. Gates pass; the simulator has no paused nodes, so rule 3 does not change A1.
   - Peak held+parked per node: 21 / 60 / 32 (C1: 21 / 60 / 31).
   - Full `two_nodes` suite **20/20**; C's request through B 8.8–40.4 s after B resumed.
   - Clippy is clean on all `hp-*` crates. The temporary id trace is removed.

### 14.2 Race tiers 1–2, the internet node, attach (2026-12-01)

- **`hp-link`:**
  - `LinkKind::{Lan, Internet, PeerRelay}`; `LinkEvent::Up` carries `kind`.
  - `ManagerHandle::attach(link, kind, own_node_key)`. Attached links get a sentinel generation: LAN rotation neither re-homes nor retires them. Duplicates resolve by the M3 rule, using the internet endpoint's own instance name.
  - Test `attached_internet_link_carries_frames_and_survives_rotation`.
- **`hp-net::race`:** the pure planner for tiers 1–2.
  - Tier 1 (last known) and IPv6 candidates are dialed at once. N9 "mapped, unverified" ports are dialed only after the rest of the round failed, or at once if there is nothing else.
  - Failed rounds back off from `LEG_REPROBE` to `LEG_REPROBE_MAX`. A link stops the race; its loss restarts it with the backoff reset.
  - 3 unit tests.
- **`hp-net::node`:** the internet actor, one DHT (`n0-mainline`) whose socket carries QUIC (`HookSocket`).
  - The reflexive address is polled until the DHT learns it (on the phone it sometimes came seconds after start-up). Then the UPnP mapping under N9's conditions is made (`hp-net::portmap`), renewed at half-life, and removed at shutdown with the result traced (`net: unmapped ok`).
  - Presence is published at start, every `PRESENCE_REPUBLISH`, at epoch change and on a new mapped port.
  - Contact devices are looked up (e, e−1) every `LEG_REPROBE` while unlinked; candidates feed the race.
  - Dials obey the M3 dial rule by instance name: the lower instance dials at once, the higher one after `LINK_DIAL_BACKOFF` unless linked by then. Dials must reach the presence `node_key`; inbound connections are attached too.
  - Timeouts guard `dht.info()` (2 s) and every gateway call (15 s / 4 s), because `igd-next`'s HTTP calls have none.
  - Events (counts and stages only) go to the node trace, including a 10 s heartbeat.
- **`hp-node`:** `Config::internet` (`InternetConfig`).
  - The engine starts the node after the link manager, gives it this device's presence material and every announced contact's devices (manifest DSK, latest address key set), and forwards `Up`/`Down` of `Internet` links.
  - Shutdown waits up to 5 s for the mapping's removal.
  - `hp-api::NodeOptions::internet`; `hp-cli run --internet [--no-portmap] [--net-port N]`.
- **Tests and runs:**
  - Local DHT testnet (`hp-net/tests/race_local.rs`): link in 0.5 s, exactly one link, 100 frames in order, re-link 1.2 ms after a close (warm localhost handshake).
  - **PC, two `hp-cli` on the live DHT, `--internet --no-discovery`, no address given** (`tools/phone/internet.py … pc`): linked via the public IPv4 x.x.x.x and the UPnP-mapped port (hairpin at the home router). 20/20 each way, 0 duplicates, in 2 runs; link 36–39 s after a simultaneous restart.
  - **PC ↔ phone, same setup, phone on Wi-Fi** (13 runs, 2026-12-01; hairpins at the home router, does not cross the internet):
    - Runs 1–3 (before the reflexive-address fix): 2 linked (212 s, 36 s), 1 no link (the phone's node never learned its reflexive address, so it neither mapped nor published).
    - Runs 4–6 (with the fix and timeouts): 2 linked (190 s, 6.8 s), 1 no link (the phone's node went silent after start-up; cause not found).
    - Runs 7–12 (with the heartbeat): 6/6 linked (34.4–38.4 s; 10.4 s in run 11).
    - Run 13: linked in 7.4 s; cut short when the phone was unplugged.
    - Every completed run: 100/100 each way, 0 duplicates. Latency p50 0.4–7.1 s, p95 3.3–10.8 s.
    - Both sides mapped UPnP ports. The phone's DHT is less reliable than the PC's: its publication failed in 2 runs, and its lookups often fail fast.
  - **About 35 s to link after a simultaneous restart:** each side's first lookup comes before the other has published, and the next lookup is `LEG_REPROBE` later. When one side is already up, the link takes 7–10 s.
- **Open:**
  - the silent-node failure (1 run of 10 since the fix; the heartbeat will show whether the actor stops or never gets its contacts);
  - the reflexive address is read only until first known, so it is not refreshed on a network change. Needed for the gym run.
- **Not built:** tiers 3–5, the knock, anchors, invites over the internet, IPv6 sockets, last-known endpoints (P3), the 24 h internet identity rotation, NAT class in presence (sent as `Unknown`).

### 14.3 Tier 4 (the knock), single-use invites over the internet, re-link speed (2026-12-01)

- **Knock (§4.4):** `hp-net::knock` (infohash, slots, punch datagram) with the new label `hushpeer/v1/net/knock` (`NET_KNOCK`, approved in §8).
  - *Initiator:* announces on the target's infohash (the current slot, plus the next in the slot's last minute), then starts a QUIC connection every 500 ms for 35 s; the first that reaches the presence `node_key` is attached.
  - *Target:* polls its own infohash (current and previous slot) every `KNOCK_POLL`, at start-up and on a network change. Each new announcer gets 1 252 B random punch datagrams every 200 ms for `PUNCH_WINDOW` (never starting with `d`, so the DHT hook does not take them for KRPC).
  - *Race:* the knock runs beside tiers 1 and 2 and holds nothing back. The unverified mapped ports wait only for tier 1 and IPv6 (N9 is an ordering within tier 2). An address that is also a mapped port is dialed as the mapped port. Race unit tests: 6.
  - *Live:* signalling works on the live DHT (announcer found, punches sent). Between two nodes behind the **same** home router no dial succeeded (2/2 runs, `--no-portmap`): the router does not hairpin dynamic NAT entries. The knock can be proven only across two networks: the friend's PC, the gym phone, or the NAT simulator. The S1 spike already showed it across providers (17/20, median 5.9 s, `docs/spikes/dht-punch.md`).
- **Single-use invites over the internet (§6.2, the `invite_knock` part):**
  - The engine gives the node the `invite_knock` of every open single-use invite (`hp-identity::account::invite_knock`) and of every single-use invite being joined.
  - The node announces on each, every 5 min, with the **mapped port** when it has one (otherwise the implied port), and polls each every `KNOCK_POLL` and when the set changes.
  - Each address found (not its own) is punched and dialed with any key accepted, at most once per 2 min. The invite exchange authenticates.
  - The link then carries the M3 invite flow unchanged.
  - Reusable invites have no knock (§6.2). Anchors, `CacheBundle` and the DHT invite items are not built yet.
  - **Live, PC, two `hp-cli`, `--internet --no-discovery`, no address given:** contact made in 9.9–16.3 s after `OpenInvite` (11 runs). Then both restart, re-link through presence and the race, and deliver 20/20 each way, every run.
- **Re-link after a simultaneous restart.** A contact's previous presence record (dead `node_key` and port) is often what the first lookup returns. Three changes:
  - lookups follow `PRESENCE_LOOKUP_RETRY` while unlinked, whatever they found (the counter resets on a link);
  - a record with a new `node_key` restarts the race;
  - a record whose first anchor is another one than before, or the first at all, sends the punch request there at once, and the request for a circuit after `RELAY_GRACE` *(2026-12-30: until then both waited for the race's next round, up to a minute)*;
  - a failed dial brings the next lookup forward.
  - PC re-link: 8.2 / 16.2 / 12.2 s (it was 34–39 s).
- **Other fixes:**
  - presence is republished only when its material changed (the engine resends it on every contact or invite change, which republished every few seconds), compared with `subtle`;
  - the `net: contacts announced …, with address keys …, with manifest …` trace line;
  - the test driver waits 10 s before restarting, because the joiner receives the inviter's manifest last, and a joiner stopped before it arrives has no device to look up.

### 14.4 Net channel wire, the `DhtApi` trait, `hp-netsim`, the NAT matrix without a relay (2026-12-01)

- **Net channel** (`hp-wire::net`): see §5 (corrected to 18 B endpoints and the fixed `PUNCH_SEALED_LEN` = 151).
  - Tests `tests/net_wire.rs` (4); golden vectors `net_*.hex` (18); fuzz target `net_msg` (the WSL run is pending).
- **`hp-net::dht::DhtApi`** (§2.1): `bootstrapped`, `public_v4`, `local_port`, `announce`, `get_peers`, `put_mutable`, `get_mutable_first` (the first item a predicate accepts, so a presence lookup still returns at the first record that opens: live 20/20, median 292 ms), `send_datagram`.
  - Implemented for `n0_mainline::Dht`.
  - The internet node is generic over it: `node::start_with(dht, port, socket, …)`; `node::start` builds the production pair.
  - The node's clock is the runtime's: the wall clock read once, plus tokio's elapsed time. So in the simulator (paused tokio clock) lookups, slots and timeouts follow simulated time.
- **`crates/hp-netsim`** (§9.1, N1):
  - Realms (the internet, or inside a NAT; NATs nest for CGNAT).
  - RFC 4787 NAT boxes: mapping EIM, ADM, APDM; filtering EIF, ADF, APDF; hairpin; lifetime.
  - `SimSocket` implements `quinn::AsyncUdpSocket`, so real quinn and the M3 envelope run unchanged.
  - `SimDht`: every operation is a packet from the node's socket to the DHT's public address, so it opens the same NAT mapping QUIC then uses, and records the observed address (BEP-5) as a real DHT does.
  - 20 ms per packet one way; tokio paused clock.
  - Not yet: IPv6 hosts and firewalls; relays (tier 3/5).
- **NAT matrix without a relay** (`hp-netsim/tests/matrix.rs`; no port mappings or IPv6 in the sim, so the knock is the only path). Kinds: no NAT, full cone, address-restricted, port-restricted, symmetric, CGNAT (port-restricted home NAT inside a port-restricted carrier NAT, no hairpin).
  - *Expected outcome* (RFC 4787 reasoning, checked by the test): a knock from X reaches Y when Y's mapping is endpoint-independent (its reflexive address holds toward X), and Y's filter admits X's packets after Y punched X's announced address. That is always for full cone, by IP for address-restricted, and by IP and port (so only if X's mapping is endpoint-independent) for port-restricted and CGNAT.
  - *Both know each other* (21 pairs): **all match**. Every pair connects through the knock in 0.5–3.5 s simulated (requirement ≤ 40 s), except symmetric↔symmetric, symmetric↔port-restricted and symmetric↔CGNAT, which need tier 5. When both race, their simultaneous Initials open the NATs; the punch is not needed.
  - *One-sided* (only A knows B; 36 directions): **all match**; connected in 0.5–6.5 s.
  - **Mutation check:** with the target's punch disabled, the 16 directions into address-restricted, port-restricted and CGNAT targets fail, as they must. So the harness detects a broken punch.

### 14.5 Anchors (relay role, client), net-channel dispatch, tier 3 (2026-12-02)

- **Labels:** `net/relay-swarm`, `net/relay-pow`, `net/relay-hello`, `net/punch` (four-part rule, §8).
- **Consts:** `RELAY_POW_BITS` = 11, `RELAY_ANNOUNCE` = 20 min.
- **`hp-net::relay`:**
  - Week = `unix_s / 604 800`; `IH_relay(day)`.
  - PoW `Argon2id(relay_key ‖ week ‖ nonce)` with the salt BLAKE3(label)[..16], `RELAY_POW_BITS` leading zeros.
  - `RelayHello` signs `LABEL ‖ link node_key ‖ week` with the weekly Ed25519 relay key (`ed25519-dalek`). It is checked against the link's peer key, the current or previous week, and the PoW.
- **`hp-net::punch`:** the sealed punch plaintext (fixed 111 B), XChaCha20-Poly1305 under `derive_key(NET_PUNCH, addr_key ‖ epoch)`. Opened for the current or previous epoch; timestamp ± 60 s.
- **Relay role** (`NetConfig::relay`, tests only):
  - The probe protocol of §3.4 is not built, so production never takes the role yet.
  - The identity and PoW are made on a blocking thread at start.
  - `RelayHello` is sent on every internet link; the relay announces on `IH_relay(today)` every `RELAY_ANNOUNCE`, with the mapped port if any.
- **Client:**
  - While it has fewer than `ANCHORS_MIN` anchors, it gets the peers of `IH_relay` for today and yesterday every 30 s and dials up to `ANCHORS_MAX` candidates. The two are looked up side by side (§6.1), and the choice (§4.3) is among what both have found, so it comes when the later one has ended, but at most 5 s after the first relay was found (orch, 2026-12-30; before, the two ran one after the other, each to its end). What is found after an early choice is chosen from when the later one has ended, as far as there is room (`ANCHORS_MAX`).
  - A candidate becomes an anchor only after a valid hello within 10 s.
  - Anchors are published in presence (address, relay link key); a change republishes. A lost anchor link triggers a new search.
  - `Register` and tag serving are C3 (§6.1).
- **Net channel in the engine:** control frames whose first byte is `CHANNEL_NET` go to the internet node (`NetCmd::NetFrame`), never to the router. The node keeps reassembly and a sequence number per link; a malformed message closes the link.
- **Tier 3** (§4.5):
  - When the knock toward a contact starts and its presence lists anchors, a sealed `PunchRequest` goes to the first anchor (an existing link is reused, otherwise the anchor is dialed, expecting its presence key, and the request waits for the link).
  - The relay forwards `PunchForward{observed, sealed}` on the link whose peer key is the target; `observed` is the requester's remote address as recorded at accept or dial.
  - The target opens it with its own address key and punches toward `observed` and the candidates for `PUNCH_WINDOW`.
- **Sim tests:**
  - `anchors.rs`: a client behind a symmetric NAT finds the relay, anchors, and its presence lists the anchor.
  - `tier3.rs`: 36 one-sided directions with B anchored and polling only every 30 s. **All match** the knock's RFC 4787 reachability, and link in **0.6–4.1 s**. B acted on a forwarded request in every case.
  - **Mutation:** with the forwarded punch disabled, the 16 directions into restricted targets fail.
- **Correction to §9.2 item 1:** "tier 3 succeeds wherever the NATs are not both symmetric" is too strong. A punch cannot open a port-restricted NAT (or CGNAT) for packets from a *symmetric* NAT, whose mapping toward the target differs from the observed one. Symmetric → port-restricted and symmetric → CGNAT fail at tiers 3 and 4, as predicted; they need tier 5 (relay), like symmetric ↔ symmetric.

### 14.6 Tier 5 (data relay), IPv6, the C2 matrix with a relay (2026-12-02)

- **`hp-link`:**
  - `QuicNode::with_socket_shared` (a second endpoint with the same identity);
  - `QuicLink::open_extra`/`accept_extra`;
  - `ManagerHandle::open_stream` and `LinkEvent::Stream` (internet links only).
  - Internet endpoints allow 17 bidirectional streams: the frame stream plus 16 circuits. **LAN endpoints keep 1** (M3). The cause of the first tier-5 failure was `open_bi` waiting forever on a peer that allowed one stream.
- **`hp-net::stream_dgram::StreamDatagrams`:** a `quinn` socket over one stream. Datagrams of exactly 1 252 B are written back to back and cut in 1 252 B pieces; anything else is dropped as lost. Placeholder addresses.
- **Tier 5** (§4.6):
  - The initiator asks for a circuit (`RelayOpen`) through the contact's anchor if tiers 3/4 have not linked within `PUNCH_WINDOW` + 1 s.
  - The relay offers it (`RelayIncoming`) on the target's link; the target accepts; the relay forwards `RelayAccept`.
  - Each end opens a stream to the relay with the header `"HPRC" ‖ circuit_id`. The relay joins the two streams once both are in, and counts bytes against `RELAY_DAILY_CAP` (closing the circuit when it is exceeded; no rate cap yet).
  - The end-to-end QUIC connection runs over the joined streams with each side's internet identity: the initiator dials and checks the contact's presence key, the target accepts. Both attach the leg as `LinkKind::PeerRelay`.
  - Engine and harness forward `Up` for `PeerRelay` links and `Stream` events to the internet node.
- **IPv6** (N4):
  - The node takes an optional IPv6 socket (production: `[::]:0` when the default IPv6 route's source is global unicast). It runs a second QUIC endpoint on it with the same identity, accepts on it, dials IPv6 candidates through it, and publishes its global addresses in presence (≤ 3).
  - `hp-netsim::net6`: IPv6 hosts, open or behind a stateful firewall (outbound opens a pinhole for that exact peer).
- **Sim tests:**
  - `tier5.rs`: symmetric ↔ symmetric (one-sided, B anchored). Relayed leg 9.7 s after A learned of B (6 s of it the punch window); the relay joined the circuit; 100 frames in order over the leg.
  - `matrix.rs::nat_matrix_with_a_relay`, the C2 acceptance matrix: both anchored, both know each other. **All 21 pairs link**:
    - the 18 pairs RFC 4787 allows through tiers 3/4 in 0.4–3.4 s;
    - port-restricted–symmetric, symmetric–symmetric and symmetric–CGNAT through tier 5 in 6.5–6.6 s.
  - `ipv6.rs`: both open → linked through IPv6; both firewalled and mutual → linked (simultaneous dials open both pinholes); firewalled target, one-sided → no link without a relay (tier 5's case).
- **Not yet:**
  - the relay rate cap, and accounting by metered network;
  - circuits' end-to-end endpoints are kept until shutdown;
  - an IPv6 firewall cannot be punched by tier 3 (the punch goes to IPv4);
  - temporary vs stable IPv6 address choice (the default-route source is used).
- **C2 fuzz batch** (WSL, nightly libFuzzer, 10 min each, 2026-12-02): `net_msg` 253 841 871 runs and `route_msg` 99 559 441 runs, no crash, no artifacts.


## 15. As built (checkpoint C3, in progress)

### 15.1 Test vehicle: full engines on the simulated internet (2026-12-02)

- `hp_net::node::NetFactory` (`ProductionNet` in production) is injected through `hp_node::Platform::internet` (HLD §15). `hp_netsim::SimNetFactory` starts an engine's internet node on a simulated host.
- `InternetConfig` gains the tests-only `relay` and `pow_bits`.
- `hp-netsim/tests/app.rs` runs full `hp-node` engines (router, sessions, identity, stores) whose only network is the simulated internet, in real time.
  - Harness check: a single-use invite opened over the simulated internet, then messages both ways. Contact in 4.8–5.8 s.
- Linux regression of all `hp-*` crates (WSL, C2 tree): **65 test groups pass, 0 fail.**

### 15.2 Tag delivery and anchor holding (§6.1)

- **Router:** `Input::SetServedTags`. Served tags enter the interest filter, so senders hand such bundles over by case D, but they are not the device's own. The bundles are held as ordinary relay copies and go on to the client by case D. No new store kind is needed: the relay store already holds them.
  - Test `an_anchor_holds_bundles_for_its_clients_tags_and_delivers_them`.
  - `Router::own_unlinked_tags()`: the first tags of held own bundles that no link's interest covers.
- **Labels:** `net/tag` and `net/held`; `hp-net::tagdir` (`IH_tag`, `IH_held`, and `Tags`, whose `Debug` shows only a count).
- **Client:** `NetCmd::SetMyTags` (the router's listen tags, every 2 s when changed). It registers them with every anchor (`Register` in chunks of `REGISTER_MAX`), and goes back to its anchors of before (`node/past.rs`, `NetConfig::past_anchors`, `NetEvent::AnchorsHad`). `NetCmd::AskHoldersOf`: the tags of the own set alone, collected every 60 s with `get_peers(IH_held(T))` (≤ 32 lookups), the holders dialed.
- **Anchor:** `Register` adds tags to its served table (hold `ANCHOR_HOLD_MAX`; a tag served for another client was refused, until M5a: §6.1) and answers `Registered`. `NetEvent::ServedTags` goes to the router. It announces `IH_tag(T)` while the client is linked and `IH_held(T)` after it leaves (at once on the client's link-down, then every `RELAY_ANNOUNCE`), and drops expired holds.
- **Sender:** `NetCmd::SeekTags` (the unlinked tags, every 2 s); `get_peers(IH_tag)` and `get_peers(IH_held)`; the addresses found are dialed (any key), and the router hands the bundles over by case D. *Since 2026-12-29 the sender's anchor does this (`node/taking.rs`, `hp-route` case T; §6.1, Senders).*
  - **Lookups run side by side** (`hp-net` `node/lookups.rs`; 2026-12-30, its numbers confirmed by orch). Whoever a lookup finds is dialed at its first answer (0.24 s at the median, §15.26), not at its end.
    - At most 32 run at once: at most 12 for a restore's backup (§6.6) and at most 12 for messages, out and in, so a join, and the search for relays (§4.3), always finds places free. An anchor's for its clients (§6.1) have 16 places of their own beside these.
    - An infohash that waits or runs isn't taken twice. A tag looked up for the first time goes ahead of those looked up again, and one that is no longer sought is dropped while it waits. A lookup keeps its place for 30 s at most.
    - Until then the lookups of a round ran one after another, each to its end, and nobody was dialed before the last was over.
  - A tag still unlinked is looked up again after 5 s, doubling to 60 s. A tag no longer requested (it became linked) is forgotten, so its next loss is looked up at once.
  - The first version (a flat "once per tag per 60 s") failed under load: a lookup made while the contact was being set up blocked the lookup for the later message.
- **Tests-only:** `NetConfig::anchors` (`InternetConfig::no_anchors`) makes a node that anchors nowhere, for the tag-directory test.
- **Engine tests** (`app.rs`): B anchors at R and goes offline; A sends; B comes back.
  - A anchored at R: delivered 0.6 s after B came back.
  - A a relay, so not anchored: A finds R through the tag directory; delivered 0.5 s after B came back.
- **Not yet:** the per-client quota (`ANCHOR_HOLD_QUOTA`) and per-reserved-tag quota (`INVITE_TAG_QUOTA`, N7 eviction); `IH_held` only for tags that actually hold bundles (today: all served tags of a departed client); `Unregister`.

### 15.3 Fix from the friend test: a node dialed itself (2026-12-02)

- **Symptom** (owner side of the friend's Phase 2, with no friend running): 15 failed "Invite" dials and 4 punches.
- **Cause:** a node with a UPnP mapping announces its `invite_knock` with the mapped port (public IP : mapped port), but the "skip myself" filters compared only with the reflexive address (public IP : reflexive port). The node found its own announcement on every poll, and dialed and punched itself.
- **Fix:** `is_self(a)` (the reflexive address, or the public IP with the mapped port), used by every such filter: invite dials, knock punches, forwarded punches, relay candidates, tag holders.
- **Verified on the PC** (live DHT, UPnP): an open invite for 3 min with no partner. 57 polls each found only itself; 0 invite dials (was 15); 0 punches (was 4); mapping removed at shutdown.
- **Remaining by design:** stale announcers from earlier runs (BEP-5 entries have no timestamp and expire after about 30 min) cost at most one dial per address per 2 min.

### 15.4 Invites through anchors (§6.2, 2026-12-02)

- **Inviter:** `NetCmd::SetInviteCache` (the engine's open invites with their sealed bundles, on every net sync). It sends `CacheBundle` to every anchor, and to each new anchor; an invite leaving the list is dropped with `DropBundle`. The invite tag is one of its listen tags, so it is registered too, and a dropped tag is `Unregister`ed.
  - **Upkeep B3 (reviewer, 2026-12-16):** an expired reusable link that is still drained (M1a §6.8, "Expiry") stays in the list with an empty bundle (a bundle is never empty on the wire). Nothing is cached or handed out for it, a relay inviter keeps its tag registered and private, and no `DropBundle` goes until the entry leaves the list at the end of the drain, because `DropBundle` purges what the anchor holds on the tag, the requester's identity included. Dropping only the bundle would need a new message (a wire change), so the anchor keeps its copy of the expired bundle until then, or until its reserved hold (`ANCHOR_HOLD_MAX_RESERVED`) ends. That copy is useless: requesters refuse a link past its expiry, and the inviter refuses every new request on it. Tests: `hp-netsim` `anchors::a_drained_invite_tag_is_dropped_at_the_anchor_only_when_it_leaves_the_list`, `hp-node` `engine::upkeep_tests::an_expired_link_keeps_its_tag_without_its_bundle_while_a_join_drains`.
- **Anchor:** `CacheBundle` is held for `ANCHOR_HOLD_MAX_RESERVED` (7 days) within `ANCHOR_HOLD_QUOTA` per client, the tag and the bundle alike, and each later `Register` of the reserved tag by the same client renews both (since 2026-12-30: before, it cut the tag's hold to 72 h); the invite tag becomes served for the inviter, so requests sent to it are held like any served tag (§15.2). It answers `CacheBundle` with an empty `BundleReply` (an acknowledgement; diagnostics `InviteCached`) and `FetchBundle` from its cache. An inviter answers `FetchBundle` from its own open invites.
- **Joiner:** `NetCmd::FetchInvites` (invite tags of joins still without a bundle, every 2 s). It sends `FetchBundle` on every internet link (and on each new one), and looks up `IH_tag`/`IH_held` of the invite tag (backoff 5 s doubling to 60 s) and dials what it finds. A bundle comes back as `NetEvent::InviteBundle` (`Sealed`, whose `Debug` shows only the length) and opens exactly like a bundle from the router.
- **Engine tests:**
  - `a_reusable_invite_works_while_the_inviter_is_offline`: A caches a reusable invite at R and goes offline. B fetched the bundle in 1.8 s; its request reached A 0.9 s after A came back; contact 6.9 s after that; a message followed.
  - `a_revoked_invite_is_dropped_at_the_anchor`: after revocation, B gets no bundle within 40 s.
- **Single-use bundles on the DHT** (`hp-net::invitedht`):
  - The sealed bundle is cut into pieces of at most `INVITE_DHT_PIECE` = 900 B (HLD §5.3). Each piece is a BEP-44 mutable item under `invite_dht_key` (new `hp_crypto::Ed25519SigningKey`, from `derive_key(INVITE_DHT, seed)`), salt `"0"`, `"1"`, …, `seq` 1, with no header.
  - The joiner gets all `⌈INVITE_BUNDLE_MAX / 900⌉` = 7 salts (8 since M4c) at once and joins the pieces up to the first missing one; the bundle's AEAD decides whether they belong together.
  - **Republishing:** the inviter republishes every `PRESENCE_REPUBLISH` (45 min) while online, a reuse of an existing constant (HLD §5.3 says only "re-published while online"; items lapse about 2 h after the inviter goes away).
  - **Tests:** the unit test checks the items against `n0_mainline`'s own signer (identical signatures and targets). The `DhtApi` gains `get_mutable_salted`, and the sim DHT keys items by (key, salt).
  - **Engine test:** with no relay anywhere and A offline, B fetched the bundle from the DHT in 1.8 s; contact through the knock 5.3 s after A came back.
- **Revocation drops held requests:** the anchor emits `NetEvent::DroppedTags` on `DropBundle`, and the router (`Input::DropTags`) purges held relay copies whose first tag is the invite tag; own bundles are kept. Router test `a_revoked_invite_tag_purges_the_requests_held_for_it`.
- **Address privacy (publicly reachable inviter):**
  - A relay normally anchors nowhere. With an open reusable invite it now looks for anchors (other relays; `is_self` excludes itself), registers there only its reusable invite tags, and caches the bundle there.
  - It never answers `FetchBundle` for a reusable invite itself.
  - **Gap found by the tap:** a requester may use the inviter as one of its own anchors, since the inviter is a public relay found in the swarm. The router's interest filter then showed the invite tag on that link, so the requester could tell which relay was the inviter.
  - **Fix:** `Input::SetPrivateTags { tags, links }`. Private tags enter the interest filter only on the given links: the inviter's reusable invite tags, in relay mode, only on its anchor links (`NetEvent::AnchorLinks`). Requests still reach the inviter through the anchor that holds them. Router test `private_tags_are_shown_only_on_their_links`. *Since 2026-12-31 the engine sets the private tags before the tags themselves:* before, a filter with a new link's tag went to every link once, and the right one behind it.
  - **Tap test** (`a_reusable_link_requester_never_sees_the_inviters_address_before_acceptance`): B is anchored at A and R2. From opening the link until acceptance:
    - 16 of 40 datagrams came from A, all on B's existing anchor link to it;
    - 0 DHT answers outside the relay swarm contained A's address;
    - no punch request reached B;
    - the request reached A in 2.5 s; contact 6.6 s after opening.
  - **Interpretation of acceptance 4 (accepted by the orchestrator, 2026-12-03; to be confirmed by the owner):**
    - Traffic on a link the requester already had to a public relay, which it chose as its own anchor from the swarm, does not reveal that relay as the inviter, provided nothing on that link differs because of the invite:
      - no interest-filter entry (the private-tags fix);
      - no bundle served (a reusable bundle never comes from the inviter);
      - no request delivered over it: the request reaches the inviter through the inviter's anchor, so no timing response is tied to that link.
    - The tap test checks the last point with `Event::Stats::own_off_anchor`: bundles for the inviter that reached its session from a link other than its anchors' without passing an anchor. It must stay 0 before acceptance.
  - **Second gap found by that check:** the first run counted 13 off-anchor bundles, the whole request. B's router gave its own request bundles to A as a carrier (a carry case, not D), and A, seeing its own tag, took them at once. Refusing them would mark A as special, since a normal relay accepts carry copies.
  - **Fix, router "cloak":**
    - An own bundle on a private tag that arrives over a non-private link is held as an ordinary relay copy (`cloaked`), forwarded like any foreign bundle (by case D to the anchor that serves the tag), and released to the session only when it passes a private link: handed to the anchor, or arriving from it.
    - Cloaked bundles are left out of the summaries sent on private links, so the anchor, which usually has them from the sender too, hands them over. Without this the two sides deadlocked ("in peer summary" both ways).
    - Router test `an_own_bundle_on_a_private_tag_from_another_link_is_carried_to_the_anchor_first`. The test helper `contact` now also records a `ToSession` produced on the sending side.
  - **Cost, measured (tap test, 6 runs):** the request reached A in 4.2, 4.3, 4.8, 5.3, 7.2 and 30.9 s, against 2.5–3.0 s before the cloak, when it took the leaking direct path. Contact followed 4–6 s after acceptance. The 30.9 s run waited for the anchor's `CONTACT_REEVALUATE` (30 s). This is for the latency pass; no constant was changed.
- **Not yet:** `INVITE_TAG_QUOTA` and N7's eviction (§6.3): done in §15.5.

### 15.5 Flooding at anchors (§6.3, 2026-12-02; stand-in session while orch and the implementor were away)

Written by a stand-in session on the friend's PC (the owner asked it to continue C3 while both regular sessions were out of usage). Every choice below that the spec leaves open is marked **provisional, for orch to confirm**.

- **Reserved tags (anchor).** `hp-net` emits `NetEvent::ReservedTags` (the tags of the cached invites, `self.cached`) whenever that set changes: on a new `CacheBundle`, on `DropBundle`, and when a reserved hold expires. The engine passes them to the router as `Input::SetReservedTags`.
- **`INVITE_TAG_QUOTA` with N7's eviction (router).** Relay copies are indexed by their first tag (`Stores::relay_by_tag`, key `TagKey { postage_bits, arrival_seq }`). A relay copy arriving on a reserved tag is admitted only within `INVITE_TAG_QUOTA` bytes for that tag (`RouteParams::invite_tag_quota`, production = the constant; `with_invite_tag_quota` under `sim`). When full, the copies with the fewest postage bits go first, then the oldest; a copy that ranks below every copy it would displace is refused (`"invite tag quota"`) and nothing is evicted. The relay quota and its eviction still apply afterwards, as before.
  - **Provisional (orch):** the unit is the bundle, not the request: an anchor cannot tell which sealed fragments form one request. A flood therefore tends to evict whole low-postage requests only statistically. Requests evicted in part are completed by the requester's re-send (below, not built yet).
  - Router test `an_anchor_keeps_each_reserved_invite_tag_within_its_quota_by_postage_then_age`: quota of 5 bundles, 12 arrive (every fourth with 9 postage bits, the rest 4): exactly the top 5 by (postage bits, arrival) are held, 7 refused or displaced; a served tag without a reserved hold is not limited.
- **Protected mode republishes the cached bundle.** M1 already re-seals the bundle with `min_work + 3` on entering protected mode (and back on leaving it). The inviter's net node sent `CacheBundle` only for tags that were new, so the anchors kept the old bundle. Now an entry of `SetInviteCache` whose bytes changed for a tag already cached is sent again, and the anchor replaces its copy (prekey rotations of reusable links benefit the same way).
  - Sim test `a_changed_invite_bundle_is_cached_again_and_its_tag_is_reserved` (`hp-netsim/tests/anchors.rs`, paused time): A caches bundle 1 at R, R reports the tag reserved, A's bundle changes to bundle 2 and is cached again, B fetches bundle 2, and after A drops the invite R reports no reserved tag.
- **Runs (Windows, debug, this PC):** `cargo test -p hp-route` 18 + 1 pass; `cargo test -p hp-net` all pass; `cargo test -p hp-netsim --test anchors` 2/2 pass. The full Windows and WSL regressions were not re-run by the stand-in.
- **Not built yet (next):**
  1. **The requester's re-send schedule** (built since: §15.7). Before it, `Engine::send_request` sends the request once (`joining.state` 2); its fragments stay in the own store until acked or 72 h. Missing: after `REQUEST_RETRY_ESCALATE` (6 h) without an acknowledgement, rebuild the same setup with `lanes::next_work_level` (reusable links: `w + 1`, up to 12) and send it again; the inviter already keeps the higher `work_level` for a repeated request (M1a). Needs `joining` columns for the last send time, the work level and the setup bytes (a `main_v3.sql` migration), and a test with an injected clock (`Platform::clock`).
     - **Open (orch):** HLD §5.3 item 4 says "not acknowledged within 6 hours". The stand-in reads this as the **delivery ack of the request's fragments** (so a request evicted at a relay is re-sent), not the session `PeerAck`: for a reusable link the latter comes only after the inviter accepts, so a request waiting for a person's decision would otherwise escalate every 6 h up to `w = 12`.
  2. The per-client `ANCHOR_HOLD_QUOTA` for held bundles (§15.2 "not yet") is still not enforced at the router (only `CacheBundle` bytes count against it).

### 15.6 Blocking end to end (§6.4, 2026-12-02; stand-in session)

Until now the engine answered `Command::Block` with "blocking end to end is M4". The M1 parts existed (`account::block`, `Device::block`, `account::rotation_tick` with batching, contacts storing a newer address key set); the stand-in wired them:

- **`Command::Block { conv }`:** `account::block` (blocklist with source 1 = contact; the account's sessions, prekeys, requests, address key sets and contact row deleted; a rotation requested), `Device::block` (in-memory sessions gone; later messages from it dropped after decryption), the contact leaves the engine's map, and a due rotation runs at once. New event `Event::Blocked { conv, blocked }`. `Command::Unblock` removes the entry (talking again needs a new invite, HLD §5.6).
- **Rotation (`Live::rotate_keys`):** runs `rotation_tick` on a block and on every engine tick at most once a minute (`ROTATION_CHECK_MS`; the M1 batching still limits rotations to one per `KEY_ROTATION_BATCH`). The new set goes to every remaining final contact as `ADDRESS_KEY_SET` in their session, the router gets `SetSources` with the new `tag_key` at once, and the plaintext encoding is zeroized after sending.
- **The previous set's tags:** `Live::old_own_tags` gives the device and account tags (the last `TAG_LISTEN_EPOCHS` epochs) of own sets whose `listen_until_epoch` has not passed. They are router extra tags (treated as own), recomputed at each new tag epoch. So contacts that have not yet switched still reach this device, and the blocked account's bundles reach the session, where they are dropped.
- **Presence:** `net_sync` sends `SetOwn` with the newest `addr_key`; the net node republishes when it changes (existing behaviour). The blocked account still holds the old `addr_key`, so its lookups find nothing once the old record lapses.
- **Unregistering the old tags (§6.4 item 4):** needs no new code. When the listening period ends, the old tags leave the router's listen set, the engine's 2 s `SetMyTags` sync drops them, and the net node already sends `Unregister` for tags that left the set (§15.2).
- **Receiving side:** a contact that gets the new `ADDRESS_KEY_SET` stores it (`add_contact` keeps the two newest versions); the identity path refreshes its contacts (new `tag_key` for addressing) and `net_sync` (new `addr_key` for presence lookups). Unchanged code.
- **Sim test** `a_block_rotates_the_keys_and_cuts_the_blocked_account_off` (`hp-netsim/tests/app.rs`, full engines, real time, release): A has contacts B and C and blocks B. `Blocked` at once; A→C and C→A messages still arrive after the rotation; B's message sent after the block is not shown at A within 20 s. 36 s per run.
  - **Not covered (needs an injected clock):** the end of `AKS_OLD_LISTEN` (4 epochs) and the lapse of A's presence under the old `addr_key`, so acceptance 6's "presence lookups fail" is not yet shown by a test. Also not shown directly: that C addresses A with the *new* tags (A still listens on the old ones).
- **Runs:** that test and `invite_and_chat_over_the_simulated_internet` pass (Windows, release); clippy `-D warnings` clean on `hp-node`, `hp-netsim`, `hp-api`, `hp-cli` (and earlier `hp-route`, `hp-net`).
- **Open (orch):** the account-state backup that makes the block survive phrase recovery is §6.6, not built yet.

### 15.7 The requester's re-send schedule (§6.3 part 2, 2026-12-02; stand-in session)

- **Storage:** migration `main_v3.sql` adds to `joining` the last send time (`request_ms`), the work level, the setup message and the setup secret (sealed, row key = the inviter's account id). `send_request` fills them on the first send; the session itself is created once, as before.
- **When:** every engine tick, at most once a minute (with the rotation check), `Live::due_resends` takes the requests in state 2 (sent, no `PeerAck`) whose last send is at least `REQUEST_RETRY_ESCALATE` (6 h) ago and whose link has not expired (single-use links: their expiry; reusable: none, HLD §5.3).
- **"Not acknowledged" (provisional, §15.5):** the router still holds an own bundle whose ack commitment is one of the request's fragment acks (`fragment_ack(setup_secret, i)`, indexes 0–31). If none is held, every fragment was acknowledged (delivered to the inviter's device), and nothing is re-sent. Right after a restart the rebuilt own bundles may not be held yet; that only skips one check, since no state is written.
- **Work:** a reusable link's request is rebuilt with `lanes::next_work_level` (`w + 1`, at most 12); a single-use one with its own level. The rebuild (Argon2id, up to about 2 min on a phone at `w = 12`) runs on a blocking thread (`EngineInput::RequestBuilt`), not on the engine thread. The first send still mints at `min_work` on the engine thread, as in M3.
- **Re-send:** the new fragments carry the **same ack secrets**, so the inviter's ack clears every copy (also with M1b §6.7: an invite's tag has no day); the inviter keeps the higher `work_level` for a repeated request from the same requester and device (M1a). `request_ms` and `work_level` are updated.
- **Sim test** `an_unacknowledged_request_is_sent_again_with_more_work_after_6_hours` (`hp-netsim/tests/app.rs`; B's engine runs on a new `OffsetClock`, the network on real time): A caches a reusable invite at R and goes offline; B opens it and sends its request (13 fragments built), which R holds. In 70 s nothing is re-sent; after B's clock moves 6 h + 2 min ahead, 13 more fragments are built within the next check (the rebuild at `w = 6` included). A comes back and gets exactly one `ContactRequest`. About 2 min per run.
- **Runs (Windows, release):** that test; the whole `hp-netsim` `app` suite, 9/9 (block, invites, anchors, tap test, DHT bundle, chat); `hp-store` 14/14 (migrations). Clippy `-D warnings` clean on `hp-store`, `hp-node`, `hp-netsim`, `hp-api`, `hp-cli`.
- **Not done:** a single-use request is never escalated (its link carries no work); requests stop being re-sent only by `PeerAck`, a delivery ack of every fragment, or the link's expiry, so a reusable link revoked by its inviter keeps receiving re-sends every 6 h that it cannot decrypt (cheap for the inviter; the requester spends the work). Orch may want a cap.

### 15.8 Account-state backup and phrase recovery (§6.6, 2026-12-02; stand-in session, owner decisions)

**Owner decisions (2026-12-02, through the stand-in session):**
- Add the user command to restore an account from its 24 words (`Command::RestoreAccount { words, display_name }`), with `Command::ShowPhrase { auth }` → `Event::Phrase`. The words travel in `api::Phrase`, which is wiped on drop and whose `Debug` shows only the word count. This amends §6.7 "no new user commands" (written about relaying, D17).
- Keep the backup recoverable for much longer than the 7-day reserved hold: new HLD §17 constants `RECOVERY_BACKUP_HOLD` = 90 days and `RECOVERY_LOOKBACK_WEEKS` = 14.

**Built:**
- **Keys and tag (`hp_identity::backup`):** `RecoveryKeys::derive(root_seed)` gives `backup_key` (M1a `ACCOUNT_BACKUP`) and `tag_key = derive_key(net/recovery-tag, root_seed)`; `recovery_tag(w) = keyed_hash(tag_key, w_be4)[..8]`, a two-step form of P2's `KDF(root_seed, LABEL ‖ w_be4)` so the root seed does not stay in memory. `week_of` counts weeks since the epoch starting on Mondays (*provisional:* P2 says "ISO week"; a running count does not wrap at the year). New labels `net/recovery-tag` and `net/recovery-backup`.
- **Blob:** `version ‖ blocked ids ‖ own AKS ‖ contact ids` (u16 counts), sealed as `nonce ‖ ChaCha20-Poly1305(backup_key, nonce, label ‖ tag, ·)` and kept within `INVITE_BUNDLE_MAX` (6 144 B; 7 200 B since M4c): blocked accounts first, then contacts while room is left (about 180 ids in all; about 210 since M4c). Strict decoding (version, lengths, no trailing bytes). M4 restores the **blocklist** only; the AKS and contacts are carried for M5.
- **Posting (device):** the engine derives the keys from the root seed once per start (needs user authentication on a real device: *for orch*, a production client may want the derived keys cached sealed instead), and posts the backup on this week's tag when the week changes and after every block, unblock or restore (`NetCmd::SetBackup`). The net node parks it at every anchor (and each new one): a `Register` of the tag with `hold_until_min` = now + 90 d and `REG_INVITE_BUNDLE_FOLLOWS`, then `CacheBundle`. A new week's tag drops the previous one (`DropBundle`, `Unregister`), so each anchor holds one copy per device. **No wire change:** both fields existed.
- **Holding (anchor):** `Register` honours a requested hold only with `REG_INVITE_BUNDLE_FOLLOWS`, clamped to `[ANCHOR_HOLD_MAX, RECOVERY_BACKUP_HOLD]`; `CacheBundle` keeps that longer registered hold (others still get `ANCHOR_HOLD_MAX_RESERVED`). After the device leaves, the anchor announces `IH_held` for the tag, as for any served tag. `NetEvent::BackupCached` acknowledges a post (diagnostics).
- **Restoring (new device):** after `RestoreAccount`, the engine adds the last 14 weeks' tags to its invite fetch (`FetchBundle` on every link, `IH_tag`/`IH_held` lookups) for up to 10 min (`RESTORE_SEARCH_MS`). A fetched bundle that opens under one of those tags is the backup: its blocklist is restored (`INSERT OR IGNORE`, and `Device::block` for each), `Event::BackupRestored { blocked }`, and the device posts its own backup afterwards. Anything else goes on as an invite bundle. It posts nothing while still looking. *Since M5a §6.3 what comes for these tags goes to the search with the link it came on, and never on as an invite bundle; a version 1 copy does not end the search.*
- **What "90 days" means:** a lost device's backup stays at each anchor until 90 days after its last weekly post, **as long as that anchor keeps running**: the anchor's cache (`cached`) is in memory, so an anchor restart loses it. **Owner decision (2026-12-02): the anchor cache is not persisted; durable storage of the backup waits for the M5 mailboxes (HLD §5.5), which keep it on disk.** The restored device's first post may be refused at an anchor for the current week's tag, which the old device's copy still holds; it lands with the next week's tag.

**Tests:**
- `hp-identity` unit tests: weeks start on Monday and tags rotate weekly; a backup seals to its tag and round-trips (another week's tag, another account, trailing bytes, a wrong version and a short input are refused); a large backup keeps every blocked account and drops contacts first.
- Sim test `a_block_survives_phrase_recovery_through_the_backup_at_the_anchor` (full engines, release): A and B become contacts; A shows its phrase (Debug does not reveal it), blocks B, and the backup is parked at R. A's device is deleted. A2 restores from the 24 words and gets `BackupRestored { blocked: 1 }`.
- **Runs (Windows, release):** the `hp-netsim` app suite 10/10 (with the new test), anchors 2/2, `hp-net`, `hp-wire` 44, `hp-identity` backup 3, `hp-crypto` labels. Clippy `-D warnings` clean on `hp-crypto`, `hp-wire`, `hp-identity`, `hp-net`, `hp-node`, `hp-netsim`, `hp-api`, `hp-cli`.
- **Not covered:** the 90-day expiry itself and an anchor restart (in-memory cache) are not tested; restoring after the old device posted to several anchors over weeks is not tested.

### 15.9 Latency pass, part 1: baseline and the knock re-punch (2026-12-02; stand-in session)

**Harness.** Ignored tests in `hp-netsim/tests/app.rs` (full engines, release), run with `cargo test -p hp-netsim --release --test app latency -- --ignored --nocapture --test-threads 1`. The simulated internet has **no delay or loss model**, so these numbers show protocol round trips, timers and sequencing only; real networks add their round trips on top.
- `latency_first_contact_through_a_single_use_invite`: 6 fresh pairs behind port-restricted cone NATs, no relay. The first link (the invite knock) and the contact at both sides, from `OpenInvite`.
- `latency_relink_to_a_known_contact`: B restarts 8 times; time from the restart (engine start included) to B's first link.
- `latency_relink_through_a_relay_behind_symmetric_nats`: both behind symmetric NATs with a relay; time from B's restart to its relayed link to A.
- `latency_relink_timeline`: diagnostic, both sides' events with timestamps after each restart.

**Baseline (before any change):**

| Target (owner) | Measured | |
|---|---|---|
| Knock p50 ≤ 3 s | first link 0.53 s p50, 0.58 s p95 | met |
| First contact via invite p50 ≤ 5 s, p95 ≤ 8 s | 3.84 s / 4.13 s (both sides) | met in the sim |
| Re-link to a known contact p50 ≤ 1 s, p95 ≤ 3 s | 5.17 s / 5.69 s; two modes: 3.1 s (knock dial 78 ms) and 5.2 s (knock dial about 5.15 s) | missed |
| Tier-5 pair ≤ 2 s | 9.28 s p50, 40.7 s worst | missed |

**Finding and fix: the knock re-punch.** The target side punched each knock announcer **once per 10-minute slot** (`knock_seen`). A contact that restarted within the slot behind the same NAT mapping came back with the same reflexive address and was never punched again; its knock could only succeed by luck until the slot changed (the timeline showed no link within 60 s on 4 of 4 restarts). Now an announcer is punched again once the previous `PUNCH_WINDOW` has passed **while no link to its address exists** (the linked check keeps peers that stay in the DHT's announce list, about 30 min, from being punched over and over). No constant changed. *Provisional, for orch.*

**After the fix:**

| | Before | After |
|---|---|---|
| Re-link to a known contact | 5.17 s p50 / 5.69 s p95 | **3.62 s / 3.63 s** (all 8 runs 3.30–3.63 s) |
| Tier-5 re-link | 9.28 s p50 / 40.7 s worst | 9.79 s / 9.80 s (6.80–9.80 s, no outlier) |

**Open, not explained yet:** in `latency_relink_timeline`, B still did not re-link within 60 s after the fix, although both sides now punch each other every ~6.5 s and B's presence lookups succeed. B's knock dial ends `ok: false` after 36 s. The measurement test, with the same setup, links in about 3.6 s every time. Something deterministic differs between the two tests; a QUIC Initial retransmission schedule that misses the other side's punch windows is one candidate. To be found before the latency targets are claimed.

**Where the remaining time goes (from the timelines):** at a restart, B's DHT bootstrap, reflexive address and first presence lookup finish within about 0.5 s; the link then waits for the knock exchange (the other side's `KNOCK_POLL_FAST` = 3 s poll, then a punch window). The relink target of p50 ≤ 1 s cannot be met by the knock alone with a 3 s poll. Levers left: (c) dial last-known endpoints at start (tier 1; `Candidates.last_known` is **never filled** today, so tier 1 is effectively unbuilt), with the linked side keeping a punch toward a lost peer's last address for a while; (a) start tier 5 at once when the NAT classes predict tiers 3/4 fail (the symmetric pair's 6.8–9.8 s is mostly the race waiting before tier 5); (b) pre-walk the knock infohashes.

### 15.10 Latency pass, part 2: where the re-link time goes, and a stale-duplicate fix (2026-12-02; stand-in)

The owner asked to meet all four targets before anything else. Findings so far, in the sim:

- **The re-link time is two timers, not the network.** (1) The internet race inherited the M3 LAN dial rule: the higher instance dials only after `LINK_DIAL_BACKOFF` (3 s). After a restart the lower side is often not dialing at all (it still holds the dead link), so the restarted device just waits. (2) Tier 5 starts `PUNCH_WINDOW` + 1 s (6 s) after the knock dial; with the backoff that is the symmetric pair's 9.3–9.8 s.
- **The numbers are bimodal per run**, because each test run makes new random device keys, and the instance order decides who waits: the same setup gave re-link p50 3.62 s in one run and 5.68 s in another.
- **Fixed (`hp-link`, `DUPLICATE_FRESH` = 10 s):** duplicate resolution between two links of one identity pair used only the instance tie-break, meant for simultaneous dials. After a restart, the peer still held the dead link; when the tie-break favoured it, every new link from the restarted device was closed as `Duplicate` until the dead link's idle timeout (the timeline: no re-link in 60 s on 4 of 4 restarts). Now a new link replaces one that has been up longer than 10 s (not a rotation); and a direct link is always kept over a relayed one. After it: 3 of 4 restarts re-link in 3.1–3.8 s, one took 33 s (a 29.6 s knock dial, not explained yet). *Provisional, for orch.*
- **Tried and reverted:** both sides dialing at once on the internet (no backoff) and tier 5 after 1 s. Re-link then **failed** within 90 s in one run, and tier 5 took 40 s in 3 of 6 runs: when both sides knock-dial each other at the same moment, **neither link survives** for about 36 s. That is a bug of its own (simultaneous knock dials), and it must be fixed before the backoff can go.
- **Plan to meet the targets** (in order): (1) make simultaneous knock dials safe (one connection must survive, deterministically on both sides); (2) drop the internet backoff; (3) tier 5 after about 1 s, with the direct-over-relayed rule above; (4) keep punching a dropped contact's last address for a short time, and fill tier 1 (last-known endpoints, never filled today), so a restarted device's first dial gets through; (5) make the latency tests fix the device keys (seeded) so runs compare like with like, and run each scenario both ways round.
- **Runs with this fix:** the `hp-netsim` app suite 10/10 (Windows, release); `hp-link` 14 of 15 (`envelope_vectors` fails with or without the fix: HANDOFF open item 17); clippy clean on `hp-link`.
- **Current numbers (sim, this fix only):** knock 0.53 s; first contact 3.86 s p50 / 8.20 s p95 (one 8.2 s outlier, just over the 8 s target); re-link 5.68 s / 5.69 s; tier-5 re-link 9.80 s. **Re-link (≤ 1 s / 3 s) and tier 5 (≤ 2 s) are not met.**

### 15.11 Latency pass, part 3: concurrent accept; what blocks the last two targets (2026-12-02; stand-in)

- **Correction to §15.10.** The internet node makes a **new random node key at every start** (`NodeIdentity::generate` in `start_with`), so a restarted device is a different peer to the link manager and never a duplicate of its old link. The `DUPLICATE_FRESH` rule still holds for a same-identity re-dial (a network change), but the timeline improvement credited to it in §15.10 was the run's random instance order, not the rule.
- **Fixed: incoming internet connections were accepted one at a time.** `start_with` used the serial `QuicNode::accept` (documented "tests only"), which waits up to `LINK_CONNECT_TIMEOUT` for the handshake and again for the first stream of each incoming connection before looking at the next. A knock dial starts a connection every 500 ms and abandons the losers, so each abandoned one held up the next one for up to 20 s. Now each incoming connection completes in its own task (`incoming` + `complete`). The 33 s and 36 s+ re-link failures and the 33–40 s tier-5 outliers are gone.
- **Also:** the anchor search and `send_to_anchor` now share one set of relay dials in flight (`relay_dialing`), so a relay is never dialed twice at once from this device; a failed dial drops the messages queued for that relay.
- **Tried and reverted again:** both sides dialing at once (no `LINK_DIAL_BACKOFF` on the internet) with tier 5 after 1 s. With the accept fix, re-link with anchors reached 0.11–0.8 s in half the runs, but `hp-net`'s `race_local` test failed: it asserts the M3 invariant "exactly one link per race, a duplicate is closed and never reported", and with simultaneous dials the second link sometimes wins and is reported (link churn).
- **Runs on the committed state (Windows, release):** `hp-net` all pass (incl. `race_local`); `hp-netsim` app 10/10, anchors 2/2, matrix 3/3, tier3, tier5; clippy clean on `hp-net`, `hp-link`, `hp-netsim`. New ignored test `latency_relink_with_anchors` (cone NATs, both anchored at a relay).
- **Latency now (sim):** knock 0.64 s p50 ✓; first contact 4.45 s p50 / 4.66 s p95 ✓; re-link with anchors 3.12 s / 3.62 s ✗; re-link without relays 3.62 s / 3.81 s ✗; tier-5 re-link 6.3–9.8 s ✗.
- **What blocks re-link ≤ 1 s and tier 5 ≤ 2 s (for orch):** the internet race still waits `LINK_DIAL_BACKOFF` (3 s) on the higher instance (a restart makes a new key, so who waits is random per restart), and tier 5 starts `PUNCH_WINDOW` + 1 s after the knock. Removing the backoff needs a decision on the M3 one-link invariant: either the link manager learns to arbitrate simultaneous dials **before** reporting `Up` (so the engine still sees one link), or the engine accepts a replacement link. With that, tier 5 can start after about 1 s, and the direct-over-relayed rule in `hp-link` keeps the better path. The fast runs above show the protocol itself can meet the targets.

### 15.12 Latency pass, part 4: the link manager settles crossing dials before `Up` (2026-12-03; stand-in, owner-approved design)

The owner chose a hybrid plan for the last two targets (re-link ≤ 1 s / 3 s, tier 5 ≤ 2 s), built in pieces, each committed only after the full gate passes: (1) a safety net in `hp-link` so simultaneous internet dials leave one link, (2) both sides dial at once (drop the internet `LINK_DIAL_BACKOFF`), (3) tier 5 after about 1 s, (4) the tier-5 outlier and seeded, comparable latency runs. Connection swapping in the engine (accepting a replacement link) is out of scope. *All provisional, for orch.*

- **Piece 1, done: the crossing hold (`hp-link` manager, `CROSS_HOLD` = 250 ms, not an HLD §17 constant).** Both ends keep the link whose client has the lower instance (the rule `admit` already applied). An internet link whose client is the higher instance of the pair, whichever way it came, is held for 250 ms before it is reported. If the other direction's link arrives meanwhile, that one is reported and the held one closed as `Duplicate`. Both ends agree on which link is held (they agree on its client), so each end reports exactly one `Up` with the same `link_secret`, and the M3 one-link invariant (`race_local`) holds without the dial backoff. A link dialed by the lower instance is reported at once. A crossing link that arrives after the hold ends still goes through the duplicate rule in `admit` and replaces the held one on both ends (churn, not a lost link).
- **Clock fix found by the gate.** The hold and the duplicate age (`DUPLICATE_FRESH`) now run on `tokio::time::Instant` (the runtime clock), not `std::time::Instant`. The simulation tests run on tokio's paused clock, where wall time barely moves, so a hold measured in wall time never ended there: tier3 and matrix failed on every pair where the higher instance dialed. The hold is released by its own timer, not the next 250 ms tick. The M3 LAN timers keep `std::time::Instant`.
- **New test:** `hp-link` `crossing_internet_dials_leave_the_same_single_link_on_both_ends` (6 seeded rounds, both sides dial and accept, links attached in either order): one `Up` per side, the same `link_secret`, frames flow.
- **Runs (Windows, release):** `hp-link` link tests 10 of 11 (`envelope_vectors` failed only on this Windows checkout, a line-ending artefact fixed by `.gitattributes` on 2026-12-03: HANDOFF open item 17); `hp-net` all pass, including the race test; `hp-netsim` app 10/10, anchors 2/2, matrix 3/3, tier3, tier5; clippy clean on `hp-link`, `hp-net`, `hp-netsim`. Latency is unchanged by this piece on its own (the backoff is still in place); it is measured with piece 2.
- **Piece 2, done (2026-12-03): both sides dial at once.** `dial_all` in `hp-net` no longer applies the M3 LAN dial rule's `LINK_DIAL_BACKOFF` to the higher instance; `Internal::Due` is gone. No wire change and no "I'm dialing" signal were needed: a device whose link still looks up does not race, it only punches, so after a restart the restarted side is the one that dials, and simultaneous dials of two fresh sides are settled by the crossing hold. `race_local` passed 5 of 5 runs (it failed when the backoff was removed without the hold, §15.11).
- **Piece 2 runs (Windows, release):** `hp-net` all pass; `hp-netsim` app 10/10, anchors 2/2, matrix 3/3, tier3, tier5; clippy clean on `hp-link`, `hp-net`, `hp-netsim`.
- **Piece 2 latency (sim; measured to the dial's success, as before):** knock 0.50 s p50 ✓; first contact 4.86 s p50 / 6.44 s p95 ✓; re-link without relays 3.11 s / 3.11 s (was 3.62 / 3.81); re-link with anchors 3.18 s / 3.68 s (was 3.12 / 3.62); tier 5 6.78 s / 6.79 s. **Re-link and tier 5 are still not met.** The re-link time is now the knock dial itself (2.6–3.1 s of it): the restarted side's attempts get through only once the other side punches back. The backoff overlapped with that wait, so removing it gained little; the next step looks at why the target does not punch sooner (tier 3's punch request should make it immediate where there is an anchor).

### 15.13 Latency pass, part 5: what kept re-link and first contact slow, and piece 3 (2026-12-03; stand-in, owner-approved design)

The owner's instruction for this pass: meet all four targets first. Everything below is **provisional, for orch to confirm**. No HLD §17 constant and no wire format changed.

**Fixes (in the order found):**

1. **`hp-link` masking refused a peer coming back from the same address (the 3.1 s re-link).** A device that restarted behind the same NAT mapping reached its contact from an address that still had the old link's mask keys registered (the dead link stays up until its idle timeout, and `UNREGISTER_DELAY` follows). After `MASK_PUBLIC_GRACE` the receiver no longer accepted the public mask from that address, so the new connection's Initials were dropped, and this side's answers went out under the old link's key, which the new client cannot open. The knock dial succeeded only once the old link was gone. Now QUIC **long-header packets** (Initial, 0-RTT, Handshake, Retry) are always masked with the public key and always accepted under it; the link keys mask the short-header (1-RTT) packets only, as before. The mask covers the length field and the padding, not the QUIC bytes (M3 §2.4.3), and the header-form bit is not under QUIC header protection, so an observer learns nothing new. New test `a_peer_back_from_the_same_address_links_while_the_old_link_is_registered` (times out before the fix, passes after).
2. **`hp-link`: the mask key of the link reported up is the one used for sending.** With several connections to one address (crossing dials, a knock's parallel attempts, a held link), the newest registered key took over the masking of every datagram to that address, including the surviving link's, and the peer could not open them (lost frames in first contacts). The manager now marks the key of the link it reports `Up` as preferred (`MaskTable::prefer`); sending uses the preferred key, else the newest, and eviction never removes the preferred entry.
3. **`hp-link`: a live link replaced under the duplicate rule is retired, not closed.** It is retired after `ROTATE_OVERLAP` (5 s) as a rotated link is, so frames in flight on it are not lost; a link being retired is no longer matched as a duplicate. A stale duplicate (`DUPLICATE_FRESH`) is still closed at once.
4. **`hp-net`: the invite's link becomes the contact's link.** When a presence lookup finds the contact's `node_key` and a link to that key is already up (the invite's link, which came up before the contact existed), it is taken as the contact's link and no race starts: a second connection replaced it and lost what was in flight. A contact's link going down while another link to the same contact is up (a replaced duplicate retiring) starts no race either.
   This also fixes a bug that predates the pass. Before, the contact's own dial after a first contact usually met the invite's link in the link manager's duplicate rule, so no second `Up` came, and the race was marked linked by its successful dial. But the invite's link was never recorded as the contact's link. When that link went down, nothing started the race again: the device kept showing the contact as linked (`Alive { linked: 1 }` after the contact had gone) and never re-dialed it. Now the race starts again when the link goes down. Within about a second, tier 5 reaches the contact's anchor through the anchor list of its presence record, and the anchor takes the device's bundles by case D. **Effect on a test:** `a_sender_finds_the_anchor_through_the_tag_directory` had passed only because of that bug. The sender had no other way to the anchor, so it used the tag directory. Now it got a link to the anchor through tier 5 before its message was built, and never needed the directory, so the test's assertion failed (3 of 3 runs). The test now covers the case the directory exists for: the recipient has been away long enough for its presence record to lapse (new sim helper `SimDhtStore::lapse_items`), and the sender has restarted since, so it knows no address or anchor of the recipient. Its assertion is unchanged.
5. **Postage on every core per bundle (`hp-crypto` `postage_mint_parallel`, `hp-node` bundle building).** The engine minted one bundle per blocking task. The search is geometric, so a burst waited for its unluckiest bundle: 13 request fragments took 1.1 s on 24 cores for 0.16 s of work. Now a burst is minted in outbox order with every core on one bundle at a time, and each bundle goes to the router as soon as it is done. `postage_mint_parallel` returns exactly the nonce `postage_mint` returns (M0 §2.13: the first qualifying nonce of the same sequence), so nonces, the golden vectors and the wire are unchanged. Test `postage_parallel_matches_sequential` (1–8 threads, 0–22 bits, the 22-bit golden id). First contact at the joiner: 4.8 s → 3.3 s p50.
6. **`hp-route`: an unchanged `SetExtraTags` is a no-op (the first-contact outliers of 6–10 s).** The engine refreshes the extra tags after every identity step (4–5 times per side in a first contact). Each call rebuilt the interest filter and re-sent it on every link even when the set had not changed. The peer answers a new interest with contact step 4, which offers every case-D bundle not sent in the last 5 s without looking at the peer's summary. Most of those were duplicates (30–55 per side per first contact), and the receiver charges a token for each received bundle (M2 §10.4), so its bucket emptied, a bundle still missing was refused for want of tokens, and it arrived about 4 s later behind more duplicates. Now `SetExtraTags` does nothing when the set is the same, as `SetPrivateTags` already did. Over 16 traced first contacts: duplicate refusals 1 218 → 179, token refusals 43 → 0, contact at the joiner 2.3–3.6 s (was up to 6.8 s). Router test `unchanged_extra_tags_send_nothing_and_changed_ones_send_a_new_interest`.
7. **Piece 3: tier 5 starts `RELAY_GRACE` = 1 s after the knock dial** (owner-approved design; an implementation constant in `hp-net`, not HLD §17). §4.1's "tier 3 is not done in `PUNCH_WINDOW` + 1 s" now reads "within 1 s of the knock dial". A direct link that comes up later still replaces the relayed one (`hp-link`: direct beats relayed).

**Measurement changes.** New net event `ContactLinked`: the link to a contact device is up as the engine sees it (after any crossing hold, or when the invite's link is adopted). The re-link, anchored re-link and tier-5 tests measure to it; before, they measured to the first successful dial or accept, which could be a link the crossing hold then closed. The first-contact test now reads both sides together; before, A's time was taken after waiting for B's, so it was never below B's. Diagnostics: `latency_first_contact_timeline` (8 pairs; both sides' events for runs slower than 4.5 s at the joiner; with `HP_NODE_TRACE=1` the engine's own trace) and `latency_relink_timeline_with_anchors`.

**Tried and reverted:** pulling from the router only as many bundles as the sender's pacer can send at once, so that "sent since" means sent. With the interest churn of fix 6 still present it made things worse (duplicate refusals 1 218 → 2 027, joiner 5–12 s): every new interest replaced the step-4 queue with the full list again while the paced queue drained slowly. Not needed after fix 6. **Taken up again on 2026-12-22** (M5a, `m5_pull_paced`; Stand-in), for another reason: what waited behind the router was lost when its link ended, and on a LAN links are replaced often (a new name every 15 min, crossing dials). `Router::pull` now stops when the peer's bucket, as the router estimates it, has no room (never on a bound link); the engine's pacer stays behind it.

**Open, for orch:**
- The token-bucket bypass for links authenticated as a contact (ALGORITHMS §6; M2 §10.4: "In M3 the bypass applies to links authenticated as a contact") is built neither in M3 nor in M4. After fix 6 the first contact does not need it. Build it, or record that it is dropped.
- Contact step 4 ignores the peer's summary (`decide(.., d_only = true)`). After fix 6 it runs only when the interest really changes, but then it still offers what the peer already holds.
- The receiver charges a token per received `AckRequest`, and the sender's pacer does not count them, so the two budgets can drift apart.
- The simulated internet has no delay or loss model (§15.9); real networks add their round trips to every number below.

**Result on the final tree** (`f317f08`; Windows, release, simulated internet, `cargo test -p hp-netsim --release --test app -- --ignored --nocapture --test-threads 1 latency_first_contact_through latency_relink_to_a_known latency_relink_through_a_relay latency_relink_with_anchors`). With 6–8 runs, "p95" is the slowest run.

| Measure | Target | Before this part (§15.11, §15.12) | Now: p50 / p95 (runs) | Met |
|---|---|---|---|---|
| The knock (first link of a first contact) | p50 ≤ 3 s | 0.64 s | 0.52 / 0.59 s (6) | yes |
| First contact, at the joiner | p50 ≤ 5 s, p95 ≤ 8 s | 4.45 / 4.66 s | 2.11 / 2.61 s (6) | yes |
| First contact, at the inviter | p50 ≤ 5 s, p95 ≤ 8 s | not comparable (it was read after the joiner's) | 1.76 / 2.00 s (6) | yes |
| Re-link to a known contact, cone NATs, no relay | p50 ≤ 1 s, p95 ≤ 3 s | 3.1 s | 0.62 / 0.87 s (8) | yes |
| Re-link, both anchored at a relay | p50 ≤ 1 s, p95 ≤ 3 s | 3.12 / 3.62 s | 0.60 / 1.04 s (8) | yes |
| Re-link of a pair that needs tier 5 | ≤ 2 s | 6.3–9.8 s | 1.81 / 1.97 s (6) | yes, by 0.03 s |

Caveats. The runs are few and not seeded (piece 4 adds seeded, comparable runs). The sim has no delay model, so on a real network each round trip adds to these numbers. The tier-5 pair has almost no margin left: about 1 s of it is `RELAY_GRACE`, and the rest is the circuit set-up through the anchor. The full gate passed on the same tree: hp-crypto, hp-route, hp-link, hp-net, hp-node (two_nodes, crash with `crash-points`), hp-netsim (anchors, matrix, tier3, tier5, app 10/10), and clippy `--all-targets --all-features -D warnings` on those crates.

### 15.14 Latency pass, part 6: realistic paths and slower phones (2026-12-03; stand-in, owner-approved plan)

The owner asked for every open caveat of §15.13 to be fixed or measured, for the simulated internet to have delay and loss, and for the latency suite to run as an old phone: the earlier numbers came from a fast desktop, and the phone tests used a flagship. Everything below is **provisional, for orch to confirm**. No HLD §17 constant and no wire format changed.

**Fix 1: contact step 4 reads the peer's summary (`hp-route`).** Step 4 (`decide(.., d_only = true)`) offered every case-D bundle not sent in the last 5 s, including those the peer's summary vector already listed. Once a summary has arrived, step 4 now skips what the summary lists, as the other steps do. Before the summary arrives, step 4 sends as before; it runs ahead of the summary by design. Router parameter `m4_step4_reads_summary` (true in `RouteParams::production()`, pinned in `production_values`). New router test `a_new_interest_does_not_bring_back_what_the_peers_summary_lists` (3 re-offers before the fix, 0 after). A1 before and after (`hp-sim a1 --seeds 1,2,3 --online 0,0.1,0.3 --mode all --acks both`, 18 scenarios): delivery unchanged in 17, 0.1 point lower in one (99.3 → 99.2 %), tx/msg 0.8–1.4 lower in all 18; at 0 % online 98.2 % at 27.2–28.1 tx/msg (target ≥ 97 % at ≤ 35), at 30 % online 99.5–99.6 % at 22.8–23.3 (target ≥ 98 % at ≤ 27). Commit `a10ce50`.

**Network model (`hp-netsim`).** `PathModel { seed, delay_ms: (min, max), jitter_ms, loss_pct }`, set with `World::set_paths` or from the environment: `HP_NETSIM_PATHS` = `internet` or `MIN-MAX,JITTER,LOSS`, and `HP_NETSIM_SEED` (default 1).
- Each pair of hosts draws one one-way delay in `delay_ms`, the same both ways.
- Each packet adds a jitter in `0..=jitter_ms` and is lost with probability `loss_pct` %. A lost packet still updates the NATs it crossed.
- A path keeps its packets in order: one queue task per directed host pair delivers at the drawn times, never before an earlier packet.
- All draws come from the seed, and each world in a process takes the next seed after the base, so the same command draws the same paths again. Packet timing between tasks still varies with the machine.
- `PathModel::internet` is 30–150 ms one way, 10 ms jitter, 1 % loss: wide-area paths between home networks. The DHT is in memory and is not delayed.
- With no model every packet takes the fixed 20 ms, as before, so every other test is unchanged.

Tests in `tests/paths.rs`: delays, jitter, order and loss follow the model; the same seed repeats; a lossless model delivers everything; `None` restores the fixed delay.

**Old-phone model (`hp-node`, tests only).** `Config::sim_cpu: Option<SimCpu { mint_threads, slowdown }>`.
- Postage is minted on at most `mint_threads` threads.
- The engine thread's work and each bundle's minting take `slowdown` times as long as on the machine running the test. The difference is slept, so wall time scales without loading the machine.
- Work on the runtime's tasks (QUIC, the DHT, the link manager) is not slowed, so the model is optimistic there.
- In `tests/app.rs`, `HP_SIM_OLD_PHONE=THREADS,SLOWDOWN` and `HP_SIM_OLD_SIDE=a|b|both` make the latency tests' apps old phones; relays never are. An old phone also takes the mobile runtime (`mobile = true`, 2 tokio workers). In the first-contact test, `b` is the joiner; in the re-link tests, `b` restarts.

**Calibration** (`spikes/mint-calib`, `docs/spikes/mint-calib.md`). A first contact's 41-bundle burst at 22 bits takes 2.57 s on a Galaxy S24 Ultra (8 threads) and 0.40 s on the test PC (24 threads). On one core it takes 12.1 s and 9.2 s, and scalar work is about the same speed on both.

So the earlier suite modelled a device about 6× faster at minting than the flagship. Profiles, scaled by Geekbench 6 ratios to the S24 Ultra:

| Profile | `HP_SIM_OLD_PHONE` | Burst: model / target |
|---|---|---|
| Flagship (S24 Ultra) | `4,1.16` | 2.41 / 2.57 s |
| Budget 2022 (Snapdragon 680 class, about 5.5× slower per core) | `4,6.4` | 13.3 / 13.1 s |
| Old low-end (Snapdragon 625 class, 8 × A53, 8–12× slower per core) | `5,11.1` | 18.5 / 20.7 s |

**Fix 2: urgent link frames (`hp-link`, `hp-net`): relayed circuits were slow behind bundle bursts.** Under the path model, a tier-5 re-link took 2.6–4.8 s in the diagnostic, and in one latency run it did not link within 90 s. The timeline (`latency_relink_timeline_tier5`, new) showed each circuit control message (`RelayOpen`, `RelayIncoming`, `RelayAccept`) taking 0.7–1.4 s per hop on a 30–150 ms path, with or without loss.

Cause:
- Every frame handed to a link went straight into QUIC's send buffer.
- A link that has just come up sends a burst of about 50 bundle frames (about 60 KB). In QUIC slow start at a 280 ms round trip, that takes up to 1.5 s to drain.
- A control message written behind the burst waited for all of it on the single ordered frame stream. With the fixed 20 ms of the old sim the burst drained in tens of milliseconds.

Fix:
- **`ManagerHandle::send_urgent`.** The link writer keeps two queues; urgent frames go first, and each queue keeps its order.
- **`QuicLink::fit_send_window`.** Before each write, QUIC's send window is set to the congestion window + 8 KiB (at least 16 KiB), so the backlog waits in the writer, not in QUIC. The window stays above the congestion window, so the path stays full.
- **What is urgent.** `hp-net` sends its net-channel messages as urgent: circuit set-up, punch requests, registration, invite fetches. They are small. Router frames (bundles, summaries, acks) are not urgent and keep their order.

The frame format, the frame order within each kind and the sealing are unchanged; only the sending order between the two kinds changes. Unit test `urgent_frames_go_first_and_each_kind_keeps_its_order`. After the fix, the circuit hops take 0.05–0.5 s and the diagnostic re-links in 3.0–3.5 s.

**Fix 3: a new contact is looked up at once (`hp-net`).** `hp-net` looked up contacts only on its 500 ms tick. After a start, the engine hands over the contacts just after the first tick, so every re-link began with up to 0.5 s of waiting (`Looked` at 0.52–0.55 s in most timelines). `SetContacts` now runs the due lookups at once when it adds a device; the race's timers are time-based, so the extra step changes nothing else. Test `a_new_contact_is_looked_up_at_once` (`hp-netsim` matrix, paused time): it fails without the fix (lookup at the next tick, about 400 ms later) and passes with it.

**Finding: `ContactAdded` comes before the contact can be reached.** `ContactAdded` is emitted at the peer's acknowledgement. The contact's manifest and address keys come later in its identity bundles: about 5 s later in the symmetric-NAT pair, and much later on a slow phone. Only then does the engine give `hp-net` a device to look up (`SetContacts`). A device that stops in between has nothing to look up after it restarts, and is reachable only when its contact reaches it. One diagnostic run showed exactly this: no re-link in 60 s.

The re-link tests now start from a pair where both sides have reported `ContactLinked` (helper `reachable`); what they measure is unchanged. The first-contact test also reports when each side's contact becomes reachable. This is information only: no target is attached, and orch should decide whether the first-contact target should be measured there. **Open for orch:** make a contact reachable without its manifest, or emit `ContactAdded` only once it is reachable (an API and UX question).

**Fix 4: a joiner keeps its reply tag until the inviter's manifest and prekey arrive (`hp-node`).** With an old phone as the joiner only (budget and old low-end profiles), the tier-5 test's setup failed both times: the joiner never reported `ContactLinked`, and 120 s after the first contact it still had no device of its contact to look up. A setup diagnostic (`diag_tier5_setup_timeline`, temporary, not committed) failed in 2 of 5 runs at the budget profile; one failing run had the engine trace. It showed why:
- The inviter builds its identity bundles (manifest, prekey, address key set; 41 bundles) all at once, addressed to the joiner's reply tag: it does not know the joiner's address key set yet (`contact_route`, kept 7 days).
- The joiner stopped listening on the reply tag as soon as the inviter's address key set arrived (join state 4).
- In the symmetric pair, these bundles reach the joiner through the relay, which holds each one for its mixing delay. The address key set completed first; the 12 bundles still at the relay were on a tag no longer in the joiner's interest, so the relay never forwarded them ("tag not in peer interest": 12). When the direct relayed link came up, the inviter sent them over it, and the joiner took them as foreign bundles to carry.
- The joiner had the contact (`ContactAdded`) but never its manifest, so it never gave `hp-net` a device to reach. The inviter linked; the joiner did not.

It needs the address key set to complete while manifest fragments are still at the relay. In the suite it happened only with a slow joiner and a fast inviter (2 of 2 runs), not in the other six conditions; any joiner can hit it, so it is a real fault, not a test artefact.

A done join now keeps its reply tag while the inviter's manifest or prekey is missing, for at most 7 days after the join began (`REPLY_TAG_AFTER_JOIN_MS`, the inviter's `contact_route` lifetime; an engine constant, not HLD §17). Its LAN invite-bundle tag still goes at state 4. What the inviter publishes after that and before it has the joiner's key set goes under that set's tags when it comes (M1a §5.4, M1b §6.7), so the joiner doesn't have to listen longer. Unit test `a_done_join_keeps_its_reply_tag_until_the_inviters_manifest_and_prekey_arrive` (hp-node, `listened_joins`). The setup diagnostic after the fix: all 6 runs linked on both sides (4 at the budget profile, 2 at the old low-end), against 2 failures in 5 before.

**Results** (final tree, `HP_NETSIM_SEED=1`; 6 runs for the knock, first contact and tier 5, 8 for each re-link; p50 / worst run, in seconds; ✓ met, ✗ missed). Fixes 1–3 are in every condition. Fix 4 came after the suite. It changes only the joiner's tags after a join, so the two conditions where it mattered (an old phone as the joiner) were run again in full with it; their rows below are from that run.

*Mark (2026-12-31): the rows with a slowed phone were measured with a model that was wrong in two ways: bursts of stamps that overlapped had the whole phone each, and a stamp's time went by how fast the test PC was at that moment. They can be off either way until they are run again (M4 §15.16, "One phone for all bursts").*

| Condition | Knock (p50 ≤ 3) | First contact, joiner (p50 ≤ 5, p95 ≤ 8) | First contact, inviter | Re-link (p50 ≤ 1, p95 ≤ 3) | Re-link, anchored | Tier 5 (≤ 2) |
|---|---|---|---|---|---|---|
| Fixed 20 ms, PC speed (as before) | 0.52 / 0.69 ✓ | 2.21 / 2.75 ✓ | 1.85 / 2.38 ✓ | 0.37 / 0.57 ✓ | 0.11 / 0.38 ✓ | 1.29 / 1.55 ✓ |
| Internet paths (30–150 ms, 1 % loss) | 0.69 / 0.83 ✓ | 2.88 / 4.37 ✓ | 2.50 / 3.42 ✓ | 0.59 / 0.60 ✓ | 0.24 / 0.25 ✓ | 2.78 / 2.99 ✗ |
| 30–150 ms, 3 % loss | 0.69 / 0.80 ✓ | 3.41 / 6.46 ✓ | 2.93 / 6.60 ✓ | 0.34 / 0.60 ✓ | 0.25 / 0.73 ✓ | 3.80 / 4.56 ✗ |
| Internet, flagship on both sides | 0.71 / 0.83 ✓ | 7.45 / 9.34 ✗ | 5.28 / 6.26 ✗ (p95 ✓) | 0.58 / 0.59 ✓ | 0.24 / 0.72 ✓ | 2.24 / 2.31 ✗ |
| Internet, budget 2022 as the joiner | 4.26 / 4.33 ✗ | 18.3 / 19.2 ✗ | 23.2 / 24.0 ✗ | 0.58 / 0.59 ✓ | 0.24 / 0.24 ✓ | 2.38 / 3.14 ✗ |
| Internet, budget 2022 on both sides | 1.71 / 9.39 ✓ | 36.5 / 42.9 ✗ | 26.3 / 32.1 ✗ | 0.59 / 0.60 ✓ | 0.50 / 0.51 ✓ | 2.04 / 2.57 ✗ |
| Internet, old low-end as the joiner | 4.93 / 10.4 ✗ | 30.2 / 34.2 ✗ | 37.4 / 43.0 ✗ | 0.59 / 0.61 ✓ | 0.24 / 0.51 ✓ | 1.81 / 2.21 ✗ |
| Internet, old low-end on both sides | 0.98 / 6.59 ✓ | 46.7 / 53.3 ✗ | 34.9 / 36.3 ✗ | 0.60 / 0.65 ✓ | 0.51 / 0.54 ✓ | 1.94 / 2.98 ✗ |

"Reachable" (each side's `ContactLinked`, information only) was within 0.1 s of "contact" in every run of the first-contact test, whose pair links directly.

What the numbers say:
- **Re-link meets its target in every condition**, including the old low-end phone and 3 % loss (worst run 0.83 s).
- Before fix 4, the two old-phone-as-joiner conditions failed in the tier-5 test's setup; their first run's other numbers were close to the rows above (knock 3.8 / 4.4 s p50, first contact 20.6 / 25.1 s at the joiner).
- **Tier 5 misses ≤ 2 s on wide-area paths**: 1.8–2.8 s p50 at 1 % loss (worst runs 2.2–3.1 s), 3.8 s at 3 %. About 1 s of it is `RELAY_GRACE` (owner-approved: tier 5 starts 1 s after the knock dial); the rest is the circuit's set-up through the relay: `RelayOpen`, `RelayIncoming`, `RelayAccept`, both streams, then the QUIC handshake over them, about 8 one-way trips of 30–150 ms each. Loss adds QUIC's retransmission timeouts. The phone's speed hardly matters here.
- **First contact misses once real minting speed is modelled**, on every phone, the flagship included: 7.45 s p50 at the joiner on the flagship, 18–47 s on the older profiles. Each side mints its postage in turn, at `POSTAGE_BITS_MSG` = 22 bits: the joiner's 13 request bundles, then the inviter's 41 identity bundles, then the joiner's 41. On the flagship the 41-bundle burst alone is 2.6 s per side (`mint-calib`). At PC speed and with the path model, first contact still meets its target (2.9 / 4.4 s).
- **The knock misses with a slow joiner and a fast inviter** (4.3 and 4.9 s p50), and has a slow tail in every old-phone condition. This exposes how the test measures it. The joiner opens the invite right after the inviter created it, and a new invite makes the inviter poll its invite knocks at once. A joiner that announces before that poll is found in under 1 s; one that announces after it (a slow engine) waits for the next poll, every `KNOCK_POLL_FAST` = 3 s. In real use an invite is opened long after it was created, so the knock waits for the inviter's next poll: on average about 1.5 s plus the dial in fast-poll mode, and about 15 s at `KNOCK_POLL` = 30 s. The p50 target is then met only while the inviter polls fast. The suite does not measure this yet.

**Not met, and the options (for the owner; nothing below was changed).**
- *Tier 5 on wide-area paths (≤ 2 s):* (a) a shorter `RELAY_GRACE` (owner-approved at 1 s); (b) open the circuit at once, in parallel with the knock, at the cost of a relay circuit for every re-link; (c) do (b) only when the contact's last link was relayed (needs that remembered per contact); (d) fill presence's `nat_class` (it is always `Unknown` today) and go straight to tier 5 when both sides are symmetric; (e) the joining side opens its stream to the relay together with `RelayOpen` (saves about 2 one-way trips; changes the relay protocol); (f) accept about 2.5–3 s on wide-area paths.
- *First contact on phones (p50 ≤ 5 s, p95 ≤ 8 s):* (a) lower postage for bundles delivered over a direct link to the contact; (b) fewer or larger identity bundles (a wire change); (c) both sides mint at the same time instead of in turn; (d) count the first contact as done when the essentials have arrived (the contact can be shown and messaged) and let the rest follow; (e) accept the numbers for older phones. Changing `POSTAGE_BITS_MSG` or any other HLD §17 constant is the owner's decision.
- *Knock:* measure it with the invite opened at a random time after its creation; whether `KNOCK_POLL` = 30 s is acceptable for an inviter waiting for a contact is the owner's decision.

**Open for orch:** the `ContactAdded` question above; fix 4's rule and its 7-day bound; whether the inviter's own invite tag has the same exposure in the other direction (the joiner addresses the inviter by the invite tag until it knows the inviter's address key set; not seen in any run).

**Next: the owner's direction of 2026-12-03** (relayed by the side session): meet every target on the old-phone profiles too, with no loss of security or privacy, no change to HLD §17 constants, and nothing that games the measurement. The stand-in's decisions on the side session's plan and their results go in §15.15.

### 15.15 Latency pass, part 7: the targets on old phones (owner direction of 2026-12-03; stand-in)

The owner's direction, relayed by the side session: meet every latency target on the old-phone profiles of §15.14 too, without reducing security or privacy, without changing any HLD §17 constant, and without anything that games the measurement. The side session proposed a hybrid plan. The stand-in's decisions follow, each **provisional, for orch to confirm**.

**Where first contact's time goes on an old phone.** Engine trace of the first-contact test, budget profile on both sides, internet paths, with the lane-search minter (run 0: contact at the inviter 13.4 s, at the joiner 21.4 s):

| Step | Time |
|---|---|
| Knock | 0.6 s |
| Invite bundle (13 bundles, minted when the invite is created; the test opens the invite at once) | about 1.4 s |
| Joiner mints the request (13 bundles) | 2.85 s |
| Inviter's ack (1 bundle) | 0.3 s |
| Joiner's identity (41 bundles) | about 9 s |
| Inviter's identity (41 bundles), sent only after the joiner's manifest arrives | about 8 s |

A temporary local experiment with minting removed altogether (0-bit stamps accepted; not committed) gave 1.9 s at the joiner and 1.75 s at the inviter for the same run: **postage minting is about 90 % of first contact on an old phone.** Engine work, crypto and the network fit in the target.

**Decision 1: a faster minter computing the same function (done, `5393c9e`).**
- A search-only BLAKE3 compression over 4 nonces per pass, written as lane loops the compiler vectorizes. Round 1's nonce-independent column steps are computed once per bundle, and the last round is reduced to the two G steps that output word 0 reads.
- Every nonce it finds is checked with the `blake3` crate before use. The minted nonces equal the sequential search's (golden vectors unchanged).
- This PC: 60.4 → 38.1 ns per try (1.6×). On the S24 Ultra (measured 2026-12-04, `docs/spikes/mint-calib.md`) it is 1.60× faster on one core and 1.35–1.40× on 2–8 threads: the 41-bundle burst takes 1.90 s on 8 threads, down from 2.57 s. The model's flagship profile gives 1.94 s with the new minter, so the model holds and is not changed.
- Fuzz target `postage_search`, not run on this PC (no nightly).
- HLD §4 names the `blake3` crate; this re-implements its compression as a filter only, and every stamp is still the crate's. For orch.

**Decision 2: "send first, stamp later" on links bound to a contact.** HLD §8.4 says that bundles arriving over an authenticated contact session need no postage. This decision builds that exemption.

*How a link is bound.*
- Each end of an internet link derives two keys from the link's secret: `derive_key(ROUTE_LINK_BINDING, link_secret ‖ kind)` (32 B), with the kind of the end that sends: 0 for the end that dialed the link, 1 for the end that accepted it (until 2026-12-23: 0 for an offer, 1 for its answer; see the addendum "a value sent back"). A device's value is `keyed_hash(that key, account_id (32) ‖ device_id (16))[..16]` with its own ids (see the addendum "a value passed on"). Only the link's two ends can compute the keys. LAN links are bound too since 2026-12-26 (addendum "the exchange").
- A device sends one of these values to a contact inside the end-to-end session, as a new control content type `0x14` `LINK_BINDING` (payload `kind (1) ‖ value (16)`; never shown). This is a wire addition inside `ContentObject` version `0x01`. As with M3 Q7, nothing has shipped, so there is no version bump (accepted by orch at review, §15.25). It has the golden vectors `content_link_offer` and `content_link_answer`, and the content fuzz target covers it.
- An end sends only its own value of a link, to whatever contact, and the receiver compares what it gets only with the values that the device whose session brought it would have at the other end of its links, in constant time. A match binds that link, and is answered with this end's value of the link unless that went already.
- A value that matches no link (it came through a relay, that link closed, or it is this device's own) is met with this end's value of the link the contact's message came on.
- Stamped bindings are sent only while the contact is in a first contact: a join not yet done, or a provisional contact. Every link has the exchange besides (addendum "the exchange"). Each (contact, link) is sent once, and binding messages are always stamped.
  *Addendum (M5a step 6e, orch on issue #1, 7797045695 and 7969634348):* a device also offers each direct internet link to a device of its active own mailboxes, once per link, in the session with that device (M5a §6.1). The rules above then hold for that link as for any bound one. *Replaced on 2026-12-26 by the exchange, see its addendum.*
- The inviter sends its offer, for the link the request came on, in the session it has just accepted, before its acknowledgement. So the joiner can bind before it builds its identity.

*Sender.*
- An own bundle to a contact with a bound link is built without postage. It goes by case D on that link only: never on another link, never uplinked, carried or sprayed, and never given to the oracle.
- It is stamped later, and from then on routed as any own bundle, in two cases. One is when no acknowledgement has come within `STAMP_LATER_MS` = 20 s; content chunks are never acknowledged, so they are always stamped then, which is the same work as before, done after the contact instead of before it. The other is when the bound link goes down; see Decision 4 for a replacement link. Since M5a also when nothing at all comes on the link for 2 s after such a bundle (addendum "the exchange", *a quiet link*).
- After a restart, an outbox bundle without postage is rebuilt with it.

*Receiver.* A bundle below the minimum postage is accepted only under all of these conditions:
- it comes from a bound link;
- it is addressed to this device's device or account tag, and not to a private or shared tag; symbol bundles never qualify;
- it goes to the session only.

Only ratchet and chunk envelopes are taken this way. Fragment envelopes (a setup, a contact request, an invite bundle) without postage are refused. If the session cannot open the bundle, it is dropped: it is never stored or relayed. A bundle that arrives before its link's binding is parked for up to 3 s, at most 64 per link.

*Token bucket (HANDOFF item 18).* Frames on a bound internet link cost no tokens at the receiver, and the sender's pacer does not count them. A bound LAN link keeps its bucket, and a contact that floods a bound link loses the binding (addendum "the exchange").

*Why security and privacy are unchanged.*
- The session authenticates the contact, and the binding proves, inside that session, that the contact holds this link's secret. So a bundle without postage on a bound link can only come from the contact's device at the other end.
- Such bundles never leave that link, and no other device accepts them. Relays, carriers and the relay store see exactly what they saw before, so postage still guards the relay network.
- The contact request stays minted: its 13 fragments and the request's own postage. Before a session exists, postage is the inviter's protection, and the owner's plan keeps it.
- A bound contact is no longer limited by the token bucket on that link. It could already send any number of stamped bundles at the cost of its own CPU, and a block cuts it off as before.
- The binding values are derived from the link secret under their own label. They reveal nothing about it, and only the session's two ends see them.

**Decision 3: the joiner's request is minted on every mint thread.** The request's own postage nonce is the same as before (`build_request_on`, `postage_mint_parallel`). The fragments go to the router one by one as each is stamped. That was already the case; it was item 3 of the plan.

**Decision 4: a replacement link is bound again.** Crossing dials retire the older of two links 5 s after the newer one came up (`hp-link` `ROTATE_OVERLAP`, §15.13 fix 3). In 2 of 36 budget runs, the joiner had bound the link that was then retired. Its 41 unstamped identity bundles fell back to stamping, and first contact took 33 s.

Now, when a bound link goes down:
- if another bound link to the same contact exists, its direct bundles move there;
- otherwise, in a first contact, every other link to the same device key is offered for binding, and the direct bundles wait up to `REBIND_MS` = 3 s;
- a link that comes up to that device meanwhile is offered too;
- when the contact binds one of these links, the bundles move to it (router `Input::Repoint`, which takes effect only on a bound link);
- with no such link, or after 3 s, they are stamped as before.

Router test: `a_direct_bundle_moves_to_the_replacement_of_its_bound_link`.

**Addendum (M5a, orch, issue #1, 7980774432, 2026-12-23): link bindings are for contacts only.** Two own devices prove their link by the key they share (M5a §4.6): on a LAN too, and without anything stamped first. A link so proven is a bound link in every way of this section, except that it keeps the token bucket. No binding goes to an own device, and one from an own device is ignored.

**Addendum (M5a, orch's ruling on issue #1, 2026-12-17): a bound link belongs to one device of the contact.** A contact with several devices has a bound link per device. `hp-node` keys `bound`, `lost_bound`, the mint workers' `bound_share` and `node_of` by (account, device), so everything above that says "the same contact" reads "the same device of the contact". A ratchet row for one device skips postage only on the link bound to that device. A content chunk goes to every device of the account: it is built once and goes without postage on each bound link of the account (router `Input::OwnDirect` given once per link; the router keeps the set of links and sends it by case D on each), and it is stamped at once when a device listed for the account has no bound link, or later when one of its links is lost for good. Before, a message to a contact's second device waited `STAMP_LATER_MS` (20 s) whenever the first device's link was the bound one. The same keying holds for own devices, but an own device has no bound link yet: link bindings are sent only in a first contact, and `LINK_BINDING` is not an own-conversation type (M5a §4.1), so own-device rows are still stamped. Router test: `an_unstamped_bundle_given_two_bound_links_goes_on_both_and_no_other`; `hp-node` unit tests in `direct_link_tests`.

**Addendum (M5a step 8, orch's rulings on issue #1, 7972913017, 2026-12-23): when the postage is minted.** Neither point changes what is minted or what a receiver checks.
- *A late stamp gives way.* The postage of a bundle that already went without it waits while any bundle that was never sent is still being minted (a contact request's own proof counts too, and the moment between that proof and its fragments, when the request goes through the engine: 2026-12-23), but at most `LATE_STAMP_WAIT` = 60 s from the moment it is due (not an HLD §17 constant), so a device that keeps sending still stamps in the end. Late stamps are minted by one worker, in the order they came due. Before, the about 65 chunks of an identity, which the contact had long had, were stamped beside the next contact request, and it took 15 to 17 s instead of 2 to 8. Code: `hp-node`'s `late`; tests there, and `late_stamps_do_not_slow_the_next_contact_request` (`hp-netsim`).
- *A chunk may still switch.* §15.16 lets a bundle that waits for its minting go without postage once its contact has a bound link. With links per device this had come to cover only rows to one device. It now covers a chunk too, once **every** listed device of the account has a bound link: the rule it is built by, asked again just before the minting. With one device missing it is minted, as before. An old phone's identity, queued just before its link was bound, took 17 to 33 s and now takes 2 to 5. Tests: `a_waiting_chunk_goes_without_postage_once_every_listed_device_has_a_bound_link` (`hp-node`), `an_identitys_pieces_go_without_postage_once_the_link_is_bound` (`hp-netsim`).

**Addendum (orch's ruling, 2026-12-31): whose postage is minted next.** It replaces "a late stamp gives way" above. A stamp takes every core, so a device mints one at a time, and all that wait stand in one queue (`hp-node` `stamps`). Before, each step's bundles had a task of their own, and tasks that overlapped shared the processor. Neither what is minted changes nor what a receiver checks.
- **The order:**
  1. this end's value of a link, to a contact or to whom the user has asked (bundles without postage wait for it), one for each account in 60 s;
  2. what the user writes, their own request, an invite's bundle; a revocation, to the own devices and the mailboxes;
  3. what somebody else causes: the answer to a request, and manifest, prekeys and key set for a newcomer (a provisional contact), its link value first; what is built again for a contact under its new key set (M1b §6.7), since a contact can send sets without end; a text of the user's that has gone before and goes again because a contact's manifest dropped a device (M5a §4.5 rule B); any further link value to an account within the 60 s. The accounts take turns, one stamp each;
  4. a revocation, to the contacts, the most active first;
  5. the own other devices, receipts, a new manifest or key set to the contacts, the mailboxes' asks and answers;
  6. a restore's notices, and an identity that goes again;
  7. the backup's pieces;
  8. late stamps.
- **What a message can't be read without goes along:** a setup, a manifest that the device lacks, or the notice that leads it to one goes as early as the most urgent row to the same contact, also when it was queued before.
- **A stamp that runs is not stopped,** so what the user writes loses one stamp's time at most.
- **Nobody waits for ever:** a rank that had no turn for 60 s while others went before it gets one stamp and waits again (not an HLD §17 constant). One, not all that it has: 32 notices at once would hold up the next message for 12 s on a slow phone. For late stamps this is stricter than before, when all that were overdue went one after another.
- **Why what others cause stands below the user:** a contact request costs its sender little, and this device answers with dozens of stamps. Whoever is a contact can open links without end, send key sets without end, and drop a device again and again; somebody whom the user has asked can leave the join open and write on. None of these gets more than one stamp in 60 s ahead of the user, and nothing but the papers for the join.
- **A bundle that needs no postage any more** (its contact got a bound link while it waited) leaves the queue at once.
- **A revocation is known after a restart too:** it alone writes the own manifest and the own key set in one transaction with the same time, with a device among the revoked ones. A restore does so as well, if a device was ever revoked; its manifest and set then count as one.

**Addendum (2026-12-23): a value passed on binds nothing.** A device offers a contact its value of the link that the contact's message came on, and that link's other end can be someone else: X is linked to E, and a message of B reaches X through E. B then has X's value of the link between E and X. If E is a contact of B too, B could send E that value in its own session, and E took its link to X for B's: B's messages went to X without postage, X's traffic skipped the token bucket, and `hp-net` counted the link as B's (§15.34). Now the value is made with the ids of the device that sends it, and the receiver computes it with those of the device whose session brought it. The payload keeps its layout.
- **Vector:** `link_secret` = the bytes 00 to 1f, `account_id` = 32 × a1, `device_id` = 16 × d1. The dialing end's value (kind 0) is `c1a14dcac9c7a1bc0097e0464694bef9`, the accepting end's (kind 1) `c1e941c8c2db9e33dd72b39bd78bfdbc`. Computed from this text alone, with a BLAKE3 of its own; `hp-node` replays it (`the_value_is_as_written`).
- **What it doesn't stop:** if X, who is at the link's other end, works together with B, X can compute the value with B's ids and give it to B, and the link counts as B's. X could as well pass on everything for B, so no rule about the value would help. It takes X's own help now; before, an honest X was enough.

**Addendum (2026-12-23): a value sent back binds nothing.** Until now kind 0 was "an offer" and kind 1 "an answer", and an end took either of its own link's two values. The value a device offered was the very one that the link's other end would have offered. So when a request came through a neighbour, the requester got the value of the neighbour's link and could send it back: that link then counted as the requester's, skipped the token bucket, got the requester's bundles without postage, and was the requester's for `hp-net` too (§15.34). Now the kind names the sender's role on the link (`LinkEvent::Up::dialed`; the two ends of a QUIC connection agree on which of them opened it). An end never sends the other end's value, and it accepts only that one.
- **The wire is unchanged:** payload, kinds, derivation and golden vectors are the same. New is which end sends which kind. Between a build from before this rule and one from after it, a link is bound only where the kinds happen to fit; otherwise it is not bound, and everything goes with postage.
- **Both ends offering at once** binds on both sides, because their values differ. With offers and answers alone, the other end's own offer could not be told from this end's offer sent back.
- **Residual, for orch:** the value names the link, not the two accounts. A contact R of both ends of a link can hand one end's value to the other in its own session, and that end then binds the link to R. For this, one end must be in a first contact with R through that link (or want to bind one to R again), so that it sends R its value, and the other must have R as a contact; as an end answers a binding with its own value, R can then bind the first end too. Closing it means putting the sender's account and device into the derivation, which changes the value on the wire (not the layout).

**Addendum (2026-12-23): a binding ends with its device.** A link's binding used to end only when the link went down. It now also ends in the step in which its device stops standing: a manifest of its account no longer lists it, its account is blocked or removed, or its first contact lapses or fails its check. `hp-node` (`drop_stale_bindings`, run twice in each step: before any frame of the step goes out, and after its identity work) takes the link out of `bound`, `lost_bound`, `bound_share` and `node_of` and gives the router the new set (`Input::SetBoundLinks`).
- The link stays up as a stranger's: the token bucket applies, and bundles without postage are neither sent on it nor taken from it. No replacement is awaited or offered.
- What was sent without postage for that device alone is due as when the link is lost for good (a dropped device's rows are gone, so nothing is minted for them). A chunk that also goes to other devices of the account waits for those alone.
- The values sent to an account that does not stand any more are forgotten, so a later first contact sends them again.
- A binding that comes in the same step binds nothing and is not answered.

**Addendum (2026-12-23): fragments are always stamped.** The receiver refuses a fragment without postage on a bound link too ("Receiver" above). The sender now keeps the same rule: a setup's fragments to a device whose link is bound, or gets bound while they wait for their mint, are stamped, and they do not ask for a replacement link. Before, they went without postage, were refused, and the setup waited `STAMP_LATER_MS`.

Tests: `hp-node` `binding_step_tests` and `binding_tests`; `hp-link` `one_end_of_a_link_dialed_it_and_the_other_did_not`.

**Addendum (M5a, orch's rulings on issue #1, 8022996461 point 4, 8028687217 and 8028724370, 2026-12-26): the exchange, on every link.** Until now a LAN link was never bound, and an internet link only in a first contact or to a mailbox. So typing and everything else that needs a proven link did not work with a contact on a LAN, or on a new link to an old contact. Now the two ends of **every** link, LAN and internet, exchange two frames each.

*What goes.* Each end sends one **offer** and one **answer**, each a `Flow` frame with one 400 B ratchet envelope (M3 §6.7). A **real** one holds this end's `LINK_BINDING` for the link, sealed in the session with the device at the other end. A **made-up** one has the same type byte and size, and the rest is random (`hp-node`'s `cover::made_up_frame`, the one place that knows the form). Only who has the session can tell them apart. There is no new frame kind and no new type byte: the wire is unchanged.

| Frame | When it goes |
|---|---|
| Offer | 1 s after the link came up (`EXCHANGE_OFFER`), whether the other end's interest filter has come or not |
| Answer | 1 s after the other end's offer came (`EXCHANGE_ANSWER`), or 10 s after the link came up if none came (`EXCHANGE_ANSWER_LATEST`); never before this end's offer |

Every link gets the same four frames at the same times: one to a contact, a stranger, an anchor, a relay, an own device, or somebody who claims a contact's tag. The times are fixed, with no random delay, on the engine's tick (250 ms).

*An end that is held up* (2026-12-30; orch agrees). The answer without an offer went 3 s after the link came up. An engine that was held up for longer than about 2 s made its real offer after the other end's answer had gone, made up, and the link was never proven. So that answer waits 10 s now. It is the same on every link, whoever is at the other end, so it shows nothing; where both ends are on time, nothing changes.

*Commit first.* A frame is made at the first tick from 500 ms before its time (`EXCHANGE_MAKE`) and goes 250 ms after that at the earliest (`EXCHANGE_COMMIT`). In between comes the commit of the session's step that it was sealed from. A made-up frame is made each time, and takes the same tick. If the commit of the real one is not done when its time has come, the made-up one goes and the real one is dropped: it is never sent later, because a late one would show that it was real.

*A commit shows nothing either.* It takes milliseconds, and whoever has a second link here, or asks for something at that moment, sees them. So a made-up frame has a commit of its own like a real one. And so has each of the first two frames on a link that is not proven, whether a session opened it or not, and also if it was not read at all because the limit of M3 §6.7 was used up (Stand-in, 8105451789). Else somebody who claims B's tag could pass A's offer on to B, and see by B's commit that it was a real one.

*Which offer is real.*
- **On a LAN:** only if the link's interest filter has the current **device** tag of a contact's device, and this device has an established session with it. An account tag doesn't count. If several devices match, one is drawn.
- **On an internet link:** only if the link's node key is the one that this very device of the contact has published. The filter is never asked there: an anchor's holds the tags of everybody it serves.
  - *Whose key it is stands in the link's own event* (orch, 8199126055, 2026-12-30; found by M6 under load, `docs/reports/M5a.md`). The internet node gives a contact device's node key to the link manager when it learns it, before it dials (`ManagerHandle::name_node`), and `LinkEvent::Up` carries the devices that have the link's key, whichever end dialed and for what. Before, it stood only in an event of its own (`ContactEndpoint`). A busy engine read that after it had made the offer, and since there is no second one, the link was never proven.
  - *Residual:* a link whose key turns out to be a contact's only later, by a lookup, stays unproven for as long as it is up. So does one between devices that have no session yet when it comes up, like a restored device's.
- **Everybody else** gets a made-up one: anchors, relays, strangers, unknown keys, and own devices, which prove their links by their pair key as before (M5a §4.6).
- A contact without a session gets a made-up one too. First contact stays as it is: a stamped bundle with the request. No offer starts a session, and an offer that is held back gets no stamped bundle in its place.

*Which answer is real.* Only one to a device whose value of this very link has come and fits, and only if this end's offer was not for that device already.

*What is tried.* On a link that is not proven, only the first two `Flow` frames are tried with the sessions, once each; whatever comes after them there is dropped unread. The value names the link and the sender's ids as before, so a frame that somebody passes on to the real device on another link fits nothing there. It binds nothing and gets the made-up answer that everybody gets, at the same time.

*A stranger can't use up a contact's try* (review 8105373358; orch, 8105419355, 2026-12-26). All links that are not proven share one allowance of tries (M3 §6.7). A stranger on the Wi-Fi could use it up with new links and two junk frames on each. Then B dropped A's real frame unread, while A had B's value and had sent its own: the link was bound at A alone, and every message of A's waited 20 s for its postage. So on a link that is not proven, a frame whose **hint** names a session (M1b §6.3) is read whatever the allowance says. Only the two ends of a session can make its hints. It is tried with **that one session only**, and dropped if that one doesn't open it (`Device::hint_opens`), so a contact with good hints on junk gets no trial with all the sessions out of it. It is one of the link's two frames like any other, and takes nothing from the allowance. A frame whose hint names none goes by the allowance as before. Proven links keep their own limit, hint or not.

*In the session.* A binding in a `Flow` frame is in no message graph (`Device::send_binding_to`), since many of them are lost on purpose, and what such a gap holds never comes. Its content object says so with a `sent_ms` of 0 and has no parents. One in a bundle has its time and is in the graph as before. The receiver goes by that and not by the way they came: a contact of B's who got A's offer can put its envelope into a bundle for B, and an envelope from a bundle into a `Flow` frame. Either would leave one of the two with a gap for good.

*When the link is bound.* An end binds the link once the other end's value has come **and** its own has gone. Both go before anything that needs the binding, so the other end has bound the link too when such a thing arrives.

*The wait after an unanswered offer.* A LAN tag is a claim that every contact of the claimed device can make, and each real offer costs a message key of its session (`MAX_SKIPPED_KEYS`). So after a real offer that got no answer, that device gets no other one for 10 min (`OFFER_WAIT_MIN`), then for 20, 40 and so on up to a day (`OFFER_WAIT_MAX`). Anything heard from the device in its session puts the wait back to 10 min; an answer ends it. In that time it gets made-up frames, and its own offer is still answered.
- *Provisional, for orch:* the waits are kept apart for LAN and internet links, so a false claim on a LAN doesn't hold back the offer to the device's own node. They are in memory only: a restart forgets them, and nobody else can cause one.
- *Provisional, for orch:* a second link to the same node key within 5 s (`OFFER_CROSSING`) gets one more real offer that doesn't count for the wait. Crossing dials leave two links for a moment, and the older one is closed.

*A bound LAN link* is a bound link in every way of this section, but it keeps the token bucket in both directions, as an own device's does (orch, 8015927209).

*A contact that floods.* A bound internet link has no bucket, so nothing is refused there. The receiver now counts on every contact's bound link what the bucket would refuse. If that is too much for 10 s (`TOKEN_FLOOD`), the link loses its binding for as long as it is up: it is a stranger's from then on, and this device's bundles for the contact are stamped as when a bound link goes down.
- **The device is barred for 10 min** (`TOKEN_FLOOD_BAR`; orch, 8105419355): in that time no link of that device is bound here, by the exchange or by a stamped binding, and its links get made-up frames. Else each new link would bring it 10 s more of free flood. The bar is in memory only, by the injected clock. A link that comes up in that time stays without a binding for as long as it is up, since the exchange runs only at its start.
- *Provisional, for orch:* the bar takes the binding from **every** link that the device has at that moment, not only from the one it flooded. Else a device could have several bound before it starts. An honest contact with a LAN link and an internet link may then have to find out on each of the two (next paragraph).
- *Provisional, for orch:* "too much" is half a bucket (32 bundles) beyond what the bucket allows, over at least 10 s, in which the bucket was never half full. On an internet link only bundles without postage are counted, since stamped ones have cost their sender something. A bundle that came before its link's binding and waited for it counts once, though it is read a second time then. *Residual:* the sender on a bound internet link still doesn't pace itself, so an honest backlog of more than about 180 unstamped bundles (200 KB) that takes longer than 10 s to arrive, as over a slow uplink, costs the link its binding. Nothing is lost; the rest goes with postage.
- *The receiver's own pause is no flood.* While its app is paused or the device sleeps, what the links bring piles up and is read at once, more than a full bucket on a LAN too. So after a time of 1 s or more without any step the router gives each link, for the next 10 s, the tokens too that a full bucket had no room for: the rate times the pause, at most `LINK_IDLE_TIMEOUT` of it. Over the whole time a link still gets no more than the burst and the rate, and a peer can't cause such a pause; one that sends twice the rate is found out as before.

*A quiet link* (Stand-in, 8116674683; decided while orch was away). A link stays up for up to 30 s after the other device has gone (`LINK_IDLE_TIMEOUT`), and a message without postage would wait there for `STAMP_LATER_MS`. So a bound link is **quiet** when no frame at all has come on it for 2 s (`LINK_QUIET`) after a bundle without postage went there that wants an ack. That is the rule a history copy has already (M5a §2.7). A time in which this device itself was paused doesn't count, since what came then is still to be read.
- What waits there goes to another bound link of that device. If there is none, it gets its postage: one bundle first, then two, four and so on, each time once the ones before are done, and no more once the link speaks. What went since the last frame came is first, since what went before may well have arrived; and of that the user's messages, before manifests and prekey records. (One at a time, as first built, a long message of 67 pieces had postage for 13 of them after 10 s, and the sender was gone.) New bundles don't go there without postage either. Typing isn't sent there.
- The next frame, whatever it is, ends it. So a link that was only slow costs one postage, or a few.
- *Security:* no message without postage goes where it didn't go before. By keeping silent the other side can only make this device pay the postage that it pays on any link that isn't bound.

*A binding that only one end has* (review 8105373358; orch, 8105419355). The end that takes a binding away can't say so, and the other one would go on sending without postage: each message would wait `STAMP_LATER_MS` (20 s). So an end **sends with postage** on a bound link again, by itself, when
- a bundle to **one** device (not a content chunk, which is never acknowledged) went without postage on that very link and had no ack for `STAMP_LATER_MS`, and
- nothing has shown on the link since the bundle went that the other end has it bound.

One message waits 20 s; everything after it is stamped at once. What has just waited goes to another bound link of that device, or gets its postage.
- **Only what this end sends changes** (decided while orch was away; before, it dropped the binding). The link stays bound here, so what the device sends there without postage is still taken: it may have the binding, and knows nothing of all this. Else its next message would wait 20 s in turn. That takes nothing that this end didn't take before, and the count for a flood goes on.
- The next thing that shows that the other end has the link bound ends it, and bundles go without postage again.
- *Provisional, for orch:* **what shows it** is an ack of a bundle that went there without postage, a bundle of the device's that came there without postage, or a `Flow` frame that its session opened. Its bundles *with* postage don't count, nor does the routers' own talk, because a device that took the binding away sends both. If they counted, a contact who goes on writing would keep each of our messages waiting 20 s. A bundle that was moved here from a lost link counts only if it went after this link was bound.
- *If it was wrong:* the other end was only slow, or its app paused. Then everything arrives, later, and once: the stamped copy is the same bundle. The link costs postage, and typing isn't sent there, until the peer's first ack or message there without postage. Nothing waits at the other end.
- *Security:* nobody but the contact can cause it, by holding back its acks, and that makes the sender pay postage as on any link that isn't bound. A neighbour sees a stamped bundle, as before a binding.

*A device that joins again on the same link.* A contact that is blocked loses its bindings, and what the two ends had told each other on a link that stays up counts no more. If it becomes a contact again while the link is up, a stamped `LINK_BINDING` is sent as in any first contact. A device that has a link bound sends no stamped value of it. So one that comes for a link that is bound here means that the other end lost the binding, and this end sends its own value once more, once in the link's life.

*Frames right behind the peer's value.* The engine takes many frames for one commit, and a link is bound after it. A frame that comes in the same step as the value that completes the exchange is read as on a proven link; before, it was dropped unread, and a mailbox's owner doesn't repeat a post on the same link.

*A clock that is set back* takes the waits for an ack and for a lost link's replacement with it, like the times of the exchange.

*What this replaces.* The separate offers to mailboxes (step 6e above) are gone: the exchange binds those links. The stamped `LINK_BINDING` of a first contact stays, now on LAN links too, and is not sent for a link that the exchange has bound to that device already.

*What still shows, and open points.*
- Somebody who claims a contact's tag on a LAN learns nothing from the frames, but costs the claimed device's session one message key per wait, two with a second link at the same time (`OFFER_CROSSING`). While the device is away that is at most 42 of the `MAX_SKIPPED_KEYS` (2 000) in two weeks. While it is heard from all the time, it is at most 2 every 10 min.
- A false positive in a stranger's interest filter costs the same.
- Two contacts can publish the same node key, one of them falsely. Then one of the two is drawn, so the real one may get a made-up offer. Its own offer is still answered.
- **A contact of both ends can keep them from proving a LAN link.** Y, a contact of A and of B on the same LAN, claims A's tag to B and B's tag to A, and so uses up the offers that each has for the other, until both wait up to a day. The link between A and B then stays without a binding. The cost is postage and no typing for up to a day; no message is lost or read. Anything heard from the device puts its wait back to 10 min, and one real offer is enough, since it is always answered. Left so (orch, 8105419355).
- *Open, kept as it is for now by the Stand-in's advice (8105451789):* **the draw on a LAN shows a contact who else is one.** Y, a contact of A and of B, claims its own device's tag and B's on a link to A. If A has no session with B, A's offer is always for Y. If it has one, it is for Y half the time, and otherwise Y gets its value in the answer. Each new link is another try, since Y answers and so has no wait. Any rule for one offer among several devices shows this to one of them. An offer for several needs more frames on every link.
- An exchange never takes a chain past `MAX_SKIPPED_KEYS`: like typing, it goes only while no new session is due (M1b §3.7).
- A frame that a session opens is found faster than one that all sessions are tried with (3.4 µs each). Whoever could measure that apart from the commit would learn what the commit hides. This is older than the review's cures.
- *Provisional, for orch:* `TOKEN_FLOOD`, `EXCHANGE_MAKE` and `OFFER_CROSSING` are this build's numbers, and `LINK_QUIET` is the Stand-in's. The other times are orch's. All are node-local and in `consts.rs`, not in HLD §17.
- *For orch:* on a relayed link (tier 5) `hp-net` doesn't tell the engine the contact's node key, so its offers are made-up. A contact that can only be reached so is bound only in a first contact, and its typing doesn't show.

Tests: `hp-node` `engine::exchange::tests`, `backup_tests::a_mailboxs_internet_link_is_bound_by_the_exchange_and_a_post_goes`; `hp-session` `a_binding_on_a_link_is_in_no_graph`, `a_hint_names_one_session_and_only_that_one_is_asked`; `hp-route` `a_bound_links_peer_that_keeps_asking_for_too_much_is_named`.

**Decision 5: big.LITTLE needs no change.** `postage_mint_parallel` already shares one search between its threads by work stealing, so a slow core takes fewer chunks. The old-phone model's thread count and slowdown were fitted to the whole SoC's multi-core speed (§15.14).

**Decision 6: preparing earlier.**
- The invite bundle is already minted when the invite is created.
- The request cannot be prepared before the invite bundle arrives. Its postage covers its content, which includes the setup made from the bundle's prekey, and a stamp cannot be minted ahead because `bundle_id` covers the content.
- A confirmation screen ("Add Alice?") could mint while the user reads it. That needs an API and UI change, so it is a product decision and is not built. If it is built, times must still be reported from opening the link, and the minting must not be counted as free.

**Decision 7: the tier-5 hint.** This is option (c) of §15.14, which the owner's plan chose.
- `hp-net` reports, for each link to a contact device, whether it is relayed (`NetEvent::ContactPath`). The engine marks a relayed leg with `NetCmd::RelayedLink` before its `LinkUp`.
- The engine keeps, per contact device, "the last link was relayed". It holds for `RELAY_HINT_MS` = 7 days after that link and is cleared when a direct link comes up. It is kept in the settings table (`relay_hint`: `account 32 ‖ device 16 ‖ until_ms 8` per device), so it survives a restart. It is never traced or shown.
- For these devices (`NetCmd::SetRelayFirst`), tier 5 starts together with the knock dial instead of `RELAY_GRACE` = 1 s after it. Tiers 3 and 4 still race, and a direct link that comes up replaces the relayed one (`hp-link`, direct beats relayed).
- Cost: if the hint is stale (the NATs changed and a direct link would now work), the circuit is opened anyway. The contact's anchor then carries the start of a connection it would otherwise not have seen, and sees this device's address as on any tier-5 link. The 7-day bound and the clearing on a direct link limit that.

**Decision 8: handshake and signing costs are already in the model.** The old-phone model slows the engine thread by the same factor as one minting core (§15.14). The engine thread does the session set-up, the KEM and the signatures, so their cost already scales. The QUIC handshake runs on the runtime's tasks and is not slowed. Its cost on a phone is not modelled; it is one handshake per link.

**Fixes found by the hint (`hp-net`).** Starting tier 5 at once exposed three faults:
- *The hint was set one re-link late.* A first contact through a relay brings the relayed link up before the contact exists in `hp-net`. The link was then taken as the contact's when the contact's presence was found, which reported `ContactLinked` but not the path kind. It now reports `ContactPath` there too.
- *A duplicate dial to the relay at start-up.* A device that has just started searches for relays and for its tags' holders at the same moment. Both found the same relay and dialed it, and the link manager kept one of the two connections. `RelayOpen` (and the tier-3 punch request) had been queued for that relay and went on the connection that was closed.
  - Each search now skips an address the other is already dialing.
  - When the relay search finds an address that a holder dial is reaching, it waits for that dial. If it connects, the relay is taken as an anchor candidate exactly as if the relay search had dialed it; if it fails, what waited for it is dropped, as for a failed relay dial.
  - **The same for a dial of `send_to_anchor` (M5a, 2026-12-23, cloud helper).** A device that starts looks up its contact, finds the contact's anchor and dials it for the punch request. If the relay search finds that relay while the dial is under way, it dialed nothing, and that link never became an anchor's: the device had no anchor until the next search 30 s later. In the simulator, with one relay, 3 of 8 starts got what the anchor held after 32 to 37 s instead of 1 to 3 s. Now that link is a candidate too.
  - Messages for that relay wait for the link in both cases, as they already did for a relay-search dial.
- *A lost `RelayOpen` blocked tier 5 for good.* An initiator's circuit stayed pending until it was answered, and a pending circuit stopped every later tier-5 attempt to that contact. One lost request therefore meant no relayed link to that contact until a restart; one base-condition run of the suite hung for 90 s this way.
  - Now an unanswered circuit is given up after `CIRCUIT_RETRY` = 3 s and asked for again, at most `CIRCUIT_TRIES` = 3 times per tier-5 attempt. These are `hp-net` constants, not HLD §17.
  - An answer to a circuit given up is closed at the relay.
  - A circuit that is accepted while the contact is already linked, or while another circuit to it is in its handshake, is closed too.
  - A circuit whose handshake fails no longer blocks the next attempt.

These are not covered by a dedicated test: the simulator has no way to drop one message. They were checked with repeated runs of the tier-5 latency test (below).

**Decision 9: the initiator's circuit stream goes with its `RelayOpen` (option (e) of §15.14).** After the fixes above, tier 5 at PC speed still missed ≤ 2 s on internet paths: 2.04 s p50 at 1 % loss and 2.54 s at 3 %. The phone profiles met it, by the luck of the loss pattern. A trace at 3 % loss shows where the time went (seed 1, three restarts, seconds from the restart):

| Step | Restart 0 | Restart 1 | Restart 2 |
|---|---|---|---|
| Initiator's link to the anchor up | 0.30 | 0.31 | 0.30 |
| `RelayIncoming` at the target | 0.49 | 1.00 | 0.49 |
| Accept forwarded by the anchor | 0.54 | 1.06 | 0.55 |
| Initiator's stream open | 0.68 | 1.96 | 0.69 |
| Circuit joined at the anchor | 0.82 | 2.09 | 0.83 |
| End-to-end link up | 1.52 | 3.42 | 1.75 |

- The initiator opened its stream only when the target's accept came back through the anchor. That cost two one-way trips on the initiator's new link to the anchor, and two more messages that a loss could delay. On a new link, a lost packet waits for QUIC's probe timeout, about three round trips (RFC 9002); in restart 1 the forwarded accept arrived 0.9 s late.
- Now the initiator opens its stream on the anchor link as soon as it sends `RelayOpen`, writes the circuit header, and starts the end-to-end handshake on it.
- The relay holds a stream whose `RelayOpen` has not come yet for `EARLY_STREAM_HOLD` = 5 s, at most `EARLY_STREAMS_PER_LINK` = 4 per link. These are `hp-net` constants, not HLD §17.
- The circuit is joined as soon as the target's stream comes. `RelayAccept` still comes back and counts as the answer for `CIRCUIT_RETRY`.
- A circuit given up after `CIRCUIT_RETRY`, or closed by the relay (`RelayClose`), ends its dial and frees the relay's side. The next try opens a new circuit as before.
- *Security and privacy are unchanged.*
  - The relay gets the same messages and the same bytes, only sooner.
  - The target accepts or ignores the circuit as before, and the end-to-end handshake checks the same `node_key`.
  - If the target never accepts, the initiator's first handshake packets wait at the relay until the hold or the circuit ends. They are the bytes the relay would have carried once the circuit joined.
  - The hold is bounded per link by count and time. A link could already keep one end of a circuit open while the relay waited for the other.
- *Compatibility:* a relay without this change drops a stream that comes before its `RelayOpen`. Nothing has shipped and the wire format is unchanged, so there is no version bump.
- With the same trace after the change (same seed), the circuit joined at 0.60, 0.63 and 0.61 s, and the end-to-end link was up at 0.86, 1.30 and 0.86 s.

**Fixes found by the faster first contact (`hp-route`, the peer's summary).** With the fixes above, the relay pair's first contact took 36–123 s in 6 of 32 runs, against 7.5–12 s otherwise. The tree before this pass had none in 10 runs.
- Each time, the anchor had all 13 request fragments and had sent 12 to the inviter, but held one back: the inviter's summary (a Bloom filter, about 1 % false positives per item) seemed to list it. With 13 request fragments alone, about one first contact in ten has a false positive on one of them.
- In this pass the joiner gets the invite bundle 4–6 s earlier than before, so its request reaches the anchor while the inviter's summaries are still being exchanged. The gap was there before; the new timing exposed it.
- M3's rule (d′) skips the summary test for a foreign bundle that arrived after the peer's summary. It proved that by the bound "eligible time > summary + the largest mix delay (2 s)", so it missed every bundle that arrived within 2 s after a summary (3 runs in 10 waited 56 s for the next summary). It also does not cover a summary that arrives while the bundle is still in its mix delay at the anchor (the inviter's summary was triggered by the anchor's new interest when the joiner registered with it; 2 runs in 12 waited 30 s).
- And M3's rule (e) re-decides, at a new summary, only what was sent on that link since the last one, not what the last summary held back. A held-back fragment waited until the anchor decided that link's bundles again for another reason (123 s in one run).

The router now does two things:
1. **For a bundle addressed to the peer (case D), (d′) asks whether the bundle was still in its mix delay when the summary arrived** (eligible time later than the summary). That is the test rule (d) already applies to own bundles: this router could not have sent it before that summary, so a hit is either a false positive or a copy the peer got by another path. The cost is the one (d′) already accepted, at most one duplicate. A client with two anchors already gets that duplicate unless its summary, built after the other anchor delivered, reaches this anchor before the bundle's mix delay ends. Carried and sprayed bundles keep the old bound, so carriers send no extra duplicates and the M2/M3 traffic figures are unaffected; the A1 runs were not repeated.
2. **A bundle addressed to the peer whose only obstacle is the peer's summary is recorded on that link** (`summary_held`), and is decided again when the peer's next summary arrives, with the bundles of rule (e). A false positive in the next summary is independent of the last one whenever the peer's item count has changed, because the filter's size follows it. A true listing holds it back again, so nothing extra is sent.

This also applies to own bundles. M3 §14 item 12 left "a summary Bloom false positive on an own fragment created before the peer's summary" among the remaining chain outliers (39–70 s), "cleared at the next summary". That was true only when something else re-decided the bundle; it holds now. The M3 chain runs were not repeated.

Router tests, each failing without its part of the fix:
- `a_bundle_that_arrived_after_the_peers_summary_is_offered_despite_a_summary_hit`;
- `a_bundle_still_in_its_mix_delay_when_the_peers_summary_arrives_is_offered_despite_a_summary_hit`;
- `a_bundle_held_back_by_the_peers_summary_is_decided_again_at_its_next_summary`, with a real false positive: the bundle is picked so that the peer's summary of seven items seems to list it and its summary of eight does not.

**Results** (final tree with Decisions 1–9 and every fix above, `HP_NETSIM_SEED=1`; 6 runs for the knock, first contact and tier 5, 8 for each re-link; p50 / worst run, in seconds; ✓ met, ✗ missed; tier 5 is marked by its p50, and its worst runs are discussed below):

*Mark (2026-12-31): the rows with a slowed phone were measured with a model that was wrong in two ways: bursts of stamps that overlapped had the whole phone each, and a stamp's time went by how fast the test PC was at that moment. They can be off either way until they are run again (M4 §15.16, "One phone for all bursts").*

| Condition | Knock (p50 ≤ 3) | First contact, joiner (p50 ≤ 5, p95 ≤ 8) | First contact, inviter | Re-link (p50 ≤ 1, p95 ≤ 3) | Re-link, anchored | Tier 5 (≤ 2) |
|---|---|---|---|---|---|---|
| Fixed 20 ms, PC speed | 0.52 / 0.58 ✓ | 1.43 / 1.64 ✓ | 1.23 / 1.36 ✓ | 0.29 / 0.55 ✓ | 0.38 / 0.56 ✓ | 0.48 / 0.56 ✓ |
| Internet paths (30–150 ms, 1 % loss) | 0.70 / 0.81 ✓ | 2.60 / 3.74 ✓ | 2.52 / 2.79 ✓ | 0.58 / 0.60 ✓ | 0.50 / 0.72 ✓ | 1.21 / 2.27 ✓ |
| 30–150 ms, 3 % loss | 0.70 / 1.10 ✓ | 3.89 / 5.15 ✓ | 3.05 / 5.01 ✓ | 0.33 / 0.60 ✓ | 0.48 / 0.50 ✓ | 1.19 / 2.90 ✓ |
| Internet, flagship on both sides | 0.70 / 0.82 ✓ | 3.28 / 6.91 ✓ | 2.97 / 3.84 ✓ | 0.58 / 0.60 ✓ | 0.24 / 0.51 ✓ | 1.04 / 1.12 ✓ |
| Internet, budget 2022 as the joiner | 3.90 / 4.20 ✗ | 6.70 / 8.41 ✗ | 6.36 / 7.20 ✗ | 0.60 / 0.92 ✓ | 0.50 / 0.52 ✓ | 1.12 / 1.20 ✓ |
| Internet, budget 2022 on both sides | 0.82 / 0.88 ✓ | 8.17 / 10.72 ✗ | 7.62 / 9.27 ✗ | 0.59 / 1.11 ✓ | 0.50 / 0.51 ✓ | 1.21 / 1.31 ✓ |
| Internet, old low-end as the joiner | 4.08 / 4.44 ✗ | 9.72 / 12.78 ✗ | 9.57 / 12.05 ✗ | 0.59 / 0.60 ✓ | 0.51 / 0.54 ✓ | 1.27 / 1.55 ✓ |
| Internet, old low-end on both sides | 0.84 / 1.72 ✓ | 10.68 / 12.49 ✗ | 9.90 / 11.47 ✗ | 0.60 / 0.62 ✓ | 0.26 / 0.52 ✓ | 1.09 / 1.30 ✓ |

Compared with §15.14 (same conditions, same seed):
- **Tier 5** went from 1.3–3.8 s p50 to 0.5–1.3 s, and meets ≤ 2 s at p50 in every condition. Decision 9 did most of it on wide-area paths: before it, this tree measured 2.04 s p50 at 1 % loss and 2.54 s at 3 % loss. Its worst runs still exceed 2 s on lossy paths: 2.27 s at 1 % loss and 2.90 s at 3 % loss, one run of six each. In a loop on the flagship profile (seeds 1–10, 60 restarts, traced), the p50 was 0.75–1.35 s and 4 restarts took 2.37–2.58 s. In the one examined, the restarted device lost a packet on its new link to the anchor, and the anchor received the circuit's stream and `RelayOpen` 1.3 s after they were sent. That is QUIC's probe timeout on a link with one round-trip sample, about three round trips (RFC 9002). Shortening it would mean departing from RFC 9002's loss recovery; that is not done, and it is listed for orch.
- **First contact** went from 7.5 s (flagship) and 18–47 s (budget and old) to 3.1 s and 6.7–10.7 s. It now meets its target on the flagship, and still misses on the budget and old profiles (p50 ≤ 5 s); the p95 ≤ 8 s target is missed there too, except at the inviter with a budget joiner.
- **Re-link** meets its target everywhere, as before; worst run 1.11 s.
- **The knock** misses only with a slow joiner and a fast inviter (3.9 and 4.1 s p50), the test-timing effect of §15.14: the joiner announces just after the inviter's first poll and waits for the next one, `KNOCK_POLL_FAST` = 3 s later. It is unchanged by this pass.

**Loops.**
- Before Decision 9, the router fixes were checked with 12 runs of the relayed first contact and the tier-5 test at fixed 20 ms paths. All 12 passed, first contact through the relay took 7.2–9.9 s, and no fragment was held back by a summary.
- After Decision 9: the same two tests on the flagship profile with internet paths, seeds 1–10, traced. All 10 passed, and first contact through the relay took 11.4–15.1 s. The anchor held a stream that came before its `RelayOpen` 29 times, and each of those circuits joined.
- In the suite's first run of the flagship condition, the relayed pair's first contact did not complete within 180 s, before any tier-5 restart. That run had no trace. It did not happen again in the 11 traced runs or in the re-run of the condition (the row above). It is listed under Open with the other stall.

**Where first contact's time goes now (budget profile on both sides, internet paths).** Engine traces of budget runs taken before Decision 9, which does not change a first contact over a direct link:

| Step | Time |
|---|---|
| Knock | 0.4–1.0 s |
| Invite bundle at the joiner, after the knock | 0.1–2.2 s (usually from the inviter over the knock link; sometimes from the DHT) |
| Joiner mints the request (its own postage, then 13 fragments, each sent as it is stamped) | 3.5–7.0 s; expected about 3.7 s (`mint-calib` at 4 threads × 6.4) |
| Inviter's offer and acknowledgement, joiner's answer | 0.3–0.5 s, plus one mint (0.26 s) on each side |
| Joiner's identity (41 bundles, without postage, on the bound link) | 0.3–1.5 s, mostly transfer on a 250 ms round trip |
| Inviter's identity, sent after the joiner's manifest verifies (M1a C1) | 0.3–2 s |

- The PC's 4-thread minting matches the model: 1.6–1.7 s for the 41-bundle calibration burst, alone or with a second minter running at the same time (`mint-calib 4`). The slow request runs are the geometric spread of the tries.
- On a budget phone, the minted request alone is about 3.7 s of the 5 s budget. Knock, bundle and two transfers on wide-area paths add about 2.5–4 s.
- The p50 ≤ 5 s target on budget and old phones would need the request itself to go without postage, for example over the knock link, which the invite authenticates. That would remove the inviter's only protection before a session exists, and the owner's plan keeps the request minted. It is not done; it is listed for the owner.

**Not met (for the owner).**
- *First contact on the budget and old profiles:* 6.4–10.7 s p50 against 5 s. Worst runs were 7.2–12.8 s; p95 ≤ 8 s is met only at the inviter with a budget joiner. The time is the minted request plus the wide-area paths, as above. The rest needs the owner:
  - (a) send the request without postage over the knock link. This removes the inviter's only protection before a session exists, so it is not recommended;
  - (b) a confirmation screen that mints while the user reads. Times would still be reported from opening the link;
  - (c) was done on 2026-12-04: measured on the S24 Ultra, the new minter matches the model (Decision 1), so the numbers stand;
  - (d) accept these numbers for older phones.
- *The knock with a slow joiner* (3.9–4.1 s p50) is the test-timing effect of §15.14. In a trace (budget joiner, fast inviter), the inviter polled at the invite's creation and 0.4 s later. The joiner opened the link 0.6 s after creation and published its knock 0.46 s after that, just after the second poll. It was found at the next poll, 3.5 s later. Meanwhile the joiner had fetched the invite bundle from the DHT and was minting its request, so first contact did not wait on the knock. The honest fix is to the test: open the invite at a random time after its creation. It is not done.
- *The floor.* The request is 14 mints at 22 bits, about 58.7 M tries expected. At the model's speed that is 4.3 s on the budget profile and 6.6 s on the old one; scaling the phone measurement by Geekbench gives 3.9 s and 6.2 s. With the request minted, first contact cannot reach 5 s on the old profile even with no network time at all. On the budget profile it would need the knock, the bundle and the steps after the request to take under 1 s together; they take 2.5–4 s today.
- *Tier 5's worst runs on lossy paths* (2.3–2.9 s, about one restart in 15) come from QUIC's loss recovery on a new link, as above.

**Open: stalls.** In one budget run out of about 70, first contact never finished within 120 s.
- The request was accepted, both sides bound the link, and the joiner sent its identity without postage.
- About 1 s later, neither side had any link left. With no relay in the test world and the single-use invite used up, nothing could reconnect them.
- The joiner fell back to stamping as designed, but there was no route for the stamped copies.
- Both sides had seen two connections settle as crossing dials 4.5 s earlier (the inviter accepted two at the same instant).
- It was not reproduced in 48 further runs with link up/down tracing. Every link close in those runs was a duplicate before binding, a `Rotated` retire after the contact was done, or the shutdown at the end of the run.
- Before this pass, the same loss of every link would have stalled the same way. For orch: the link manager's handling of a doubled accept during a crossing.
- A second stall, in the relayed pair's first contact on the flagship profile (Loops, above): one untraced run in about 70 relayed first contacts since the router fixes. Its last events show the invite dial failing after 36 s, as expected behind symmetric NATs, and no contact. It may be the same fault.

**Seen, not investigated.** After a restart, the anchor answered most of the device's tag registrations with `refused` (for example 0 accepted, 8 refused) in these traces, as it did in traces taken before this pass. Delivery in the tests was not affected. For orch.

### 15.16 Latency pass, part 8: a faster minter, a truer phone model, and the stalls (2026-12-04; stand-in)

The owner's direction for this part: meet the first-contact target on budget phones without fewer proofs of work and without weakening security, by finding faster algorithms; and simulate an old phone, since none is available. Every decision below is the stand-in's and is **provisional, for orch to confirm**. No HLD §17 constant and no test threshold was changed.

**Decision 10: a vectorized minter (`hp-crypto` `postage`).** It computes the same function and finds the same nonces, so the golden vectors are unchanged. Every nonce it finds is still checked with the `blake3` crate before use.
- The search spends its time on one BLAKE3 compression per try. The `blake3` crate uses SIMD only across chunks of one long input, and a 24-byte input gets one compression at a time.
- The compression is now written as scalar code for one nonce, inside a loop over a batch of nonces. The compiler vectorizes the loop: NEON on aarch64 and SSE2 on x86-64, four nonces per instruction, with two independent groups per pass.
- What does not depend on the nonce is computed once per batch: with the bundle id and the nonce's high word fixed, that is most of round 1. The parts of the last round that word 0 of the output does not read are dropped.
- `unsafe` stays forbidden in `hp-crypto`, so the vector code comes from the compiler, not from intrinsics.
- Measured (`docs/spikes/mint-calib.md`), in nanoseconds per try, lane search → vectorized:

  | Core | Lane search | Vectorized |
  |---|---|---|
  | This PC | 38.35 | 16.32 |
  | S24 Ultra X4 | 57.3 | 24.2 |
  | S24 Ultra A720 | 70.0 | 35.8 |
  | S24 Ultra A520 (in-order) | 166 | 72.4 |

  The 41-bundle burst on the S24 Ultra's 8 threads went from 1.90 s to 1.07 s.
- No A53 or A73 phone was available. A static pipeline model (`llvm-mca`), corrected by the A520's measured-to-predicted ratio, gives about 1.8× for an A53. That is the central estimate; 1.5× is the cautious one.
- **For orch, a build setting.** Under thin LTO the vectorizer runs with the final crate's settings. The UI crates build at `opt-level = "z"`, where the same loop ran at 47.43 ns per try against 21.31 ns at 3. The `hp-*` binaries and all tests build at 3. The mobile app as it is configured would lose most of the gain.

**The phone model, made closer to a phone (tests only, `SimCpu`).**
- *A minting factor of its own.* The new minter gains more on this PC (2.8× on the 4-thread burst) than on the phone (1.78× on 8 threads). With one factor for both, the model's phones would mint too fast. `SimCpu` now has `mint_slowdown`, set by `HP_SIM_OLD_PHONE=T,S,M`.

  | Profile | Threads | `slowdown` | `mint_slowdown` |
  |---|---|---|---|
  | Flagship | 4 | 1.16 | 1.81 |
  | Budget 2022 | 4 | 6.4 | 10.1 (cautious 12.1) |
  | Old low-end | 5 | 11.1 | 18.8 (cautious 22.5) |

  The derivations are in `mint-calib.md`. Bundles sent without postage are stretched by `slowdown`, since they take no minting. Decision 12 adds the device's GPU.
- *One phone for all bursts (2026-12-31, orch's implementor).* Each burst is minted by a task of its own, and the model stretched each one by itself. So two bursts at once had the whole phone each, and together minted faster than the profile. Now all stamps of a device are minted one at a time (§15.15, "whose postage is minted next"), in the model as on a real one. **Numbers measured before that may be too good wherever bursts overlapped;** which ones wasn't checked.
- *The engine's frames now leave when they would on the phone.* Before, the engine thread slept its stretch after each iteration, when the iteration's frames and events had already gone, so the model was optimistic by up to one iteration's work per step. Now the stretch is slept before anything leaves the engine (`sim_catch_up`: before frames are flushed and before effects are emitted).
- *The knock test opens the invite at no particular moment.* This is the honest fix to the test timing of §15.14 and §15.15. The first-contact tests now open the invite one `KNOCK_POLL_FAST` period plus a fraction of a period after its creation; run `i`'s fraction is `frac(0.5 + 0.618034·i)`, so a few runs cover the whole period evenly. Before, the invite was opened at the instant of creation, which put a slow joiner's knock just after the inviter's creation-time polls in every run.

**Decision 11: changes in the engine (`hp-node`).**
- *The invite's bundle is sought as soon as the invite is opened,* rather than at the next 2-s round of the tick (`net_tags_now`).
- *Bundles without postage are built first* in a build job, each class in outbox order. The joiner's identity (41 bundles for its bound link) had waited behind the minting of its link-binding answer, which was in the same job.
- *The inviter's binding counts as the answer to the joiner's request.* The inviter sends bindings only after accepting the request, in the session that acceptance created. So when the joiner, still joining, binds a link from a binding in that session, it sends its identity at once, without postage on the bound link. Before, it waited for the inviter's separately minted acknowledgement. M1a §6.7 already has a single-use requester send its manifest right after the request; the binding is what lets it go without postage. What the joiner learns is unchanged: the session authenticates the inviter, and the acceptance is implied by that session.
- *A lost bound link is replaced whenever bundles sent without postage wait on it* (`wants_rebind`), not only during a first contact. An offer that newly binds a link is answered once, also after the first contact.

**Three stalls, found and fixed.** The last two are the most likely causes of the stalls left open in §15.15; those runs had no trace, so this cannot be proved.
1. *A bound link retired just after the contact was confirmed.* Crossing dials retire the older link `ROTATE_OVERLAP` (5 s) after the newer one comes up. When that happened just after the joiner's manifest confirmed the contact, the contact was no longer in a first contact, so §15.15 Decision 4 did not re-bind. The 41 identity bundles on the link were stamped instead: 18 s on the budget profile. Fixed by `wants_rebind` above; the same run took 5.2 s.
2. *Two connections from one knock dial, and each end kept a different one.* A knock dial starts a QUIC connection every 500 ms. Several could complete at almost the same time. The dialer kept the first and dropped the others, although the other end had completed them too. The link manager's duplicate rule ("keep the link whose client is the lower instance") cannot choose between two links dialed by the same side, so each end kept the one it saw first. When those differed, each end closed the other's choice, and both were left with no link.
   - Now the dialer decides. It keeps its first connection and closes the others explicitly (`hp-net`; in the link manager, a second link this side dialed to the same peer is closed as before).
   - The accepting side cannot tell which one the dialer kept. It reports the first it sees and holds later ones, unreported, for `DUP_HOLD` = 3 s (`hp-link`; not an HLD §17 constant; at most 8 held). If the reported link goes down within the hold, a held one takes its place. A held link that the dialer closes, or whose hold runs out, is dropped.
   - A first attempt at this (both ends keep the link with the lower value of a hash of the link secret, and the dialer attaches every connection) converged, but changed the link up to four times in 3 s, and each change moved the binding. It was replaced.
   - Test: `two_dials_from_one_side_leave_the_same_link_on_both_ends_whatever_the_order` (`hp-link`), six rounds, the two ends attaching the connections in opposite orders and in the same order.
3. *A link's first frames could reach the engine before the link's `Up`.* The link manager started the link's reader before it sent `Up`, on the same channel. A frame the peer had already sent could arrive first. The router dropped it (no such link), took the next part of the route message for a gap (M2 §6.1), and dropped the link silently. The engine kept the link, so the contact stalled with a link up and nothing sent on it.
   - `Up` is now sent before the reader starts (`hp-link`).
   - A gap or repeat still closes the link, as M2 §6.1 says, but now really does. The router reports it (`RouteEvent::LinkFailed`), and the engine closes the link. Its `Down` then cleans up and lets the link be dialed again. Router test: `a_gap_in_a_route_message_drops_the_link_and_says_so`.

**Decision 12 (owner, 2026-12-04): the GPU mints beside the CPU, whichever is faster doing more.** The owner's words: "always do the calculations on whatever is faster".
- New crate `hp-mint-gpu`: a WGSL compute shader that evaluates the postage function for a range of nonces per call and returns the smallest that qualifies. It uses `wgpu` 30.0.1, which the mobile UI already links (Vulkan, Metal, DX12). **This is a dependency the HLD did not name for the `hp-*` crates; the owner approved it, and HLD §8.4 now says so.**
- `hp-crypto` has a `MintHelper` trait and `set_mint_helper`. `postage_mint_parallel` hands the helper ranges from the same counter its CPU threads take blocks from. So the GPU and the CPU share one search, each does as much as it is fast, and the nonce is the one the CPU alone finds.
- The GPU is not trusted. Every nonce it reports is checked with the `blake3` crate at once. (A faulty GPU may still return a valid but later nonce than the smallest: §15.25.) A helper that fails, or reports a wrong nonce, is dropped for that search and its range is searched on the CPU. At start the GPU's answers are compared with the CPU's on eight ranges; a GPU that differs, a software renderer, or a GPU too slow to help is not used.
- Security is unchanged: the same function, the same difficulty, the same stamps, verified by receivers as before. An attacker could always mint on a GPU; now the honest phone can too. Only bundle ids and nonces reach the GPU, and both are on the wire.
- `hp-node` has the feature `gpu-mint` and `Config::gpu_mint`. `hp-api` turns both on, so the apps use it. Tests leave it off, so they do not depend on the test machine's GPU.
- Measured on the S24 Ultra (`docs/spikes/gpu-mint.md`): the 41-bundle burst takes 0.25 s with the GPU against 1.1–1.3 s on 8 CPU threads, with equal nonces. The request's 14 stamps take 0.07–0.09 s against 0.41–0.56 s.
- **The model's budget and old phones are estimates.** No such phone was available. Their GPUs (Adreno 610 and 506) are scaled from the S24 Ultra's by published graphics benchmarks: 32 M tries/s for the budget profile (cautious 22) and 10 M tries/s for the old one (cautious 6), added to CPU rates of about 30 and 20 M tries/s. It is not known whether the Adreno 506's Vulkan 1.0 driver runs the shader; if it does not, that phone mints on its CPU as before.
- In the tests the PC mints on its CPU and `SimCpu::gpu_mint_rate` adds the modelled GPU's rate to the modelled CPU's (`HP_SIM_OLD_PHONE=T,S,M,G`). The flagship's minting with its GPU would be faster than this PC's CPU, so the flagship profile is limited to the PC's speed, which is slower than the phone measured.
- Tests: `a_mint_helper_shares_the_search_and_cannot_change_its_result` (`hp-crypto`, with honest, failing and lying helpers); `hp-mint-gpu` `tests/gpu.rs` against a real GPU (they pass without testing anything on a machine with none, and say so; on this PC they ran on its GPU).

**Results** (final tree, `HP_NETSIM_SEED=1`; 6 runs for the knock, first contact and tier 5, 8 for each re-link; p50 / worst run, in seconds; ✓ met, ✗ missed; with 6 runs the p95 is the worst run). The first-contact tests now open the invite at a spread of moments (above), so the knock and first-contact columns are not comparable with §15.15's: they include the wait for the inviter's next knock poll, up to 3 s.

*Mark (2026-12-31): the rows with a slowed phone were measured with a model that was wrong in two ways: bursts of stamps that overlapped had the whole phone each, and a stamp's time went by how fast the test PC was at that moment. They can be off either way until they are run again (M4 §15.16, "One phone for all bursts").*

| Condition | Knock (p50 ≤ 3) | First contact, joiner (p50 ≤ 5, p95 ≤ 8) | First contact, inviter | Re-link (p50 ≤ 1, p95 ≤ 3) | Re-link, anchored | Tier 5 (≤ 2) |
|---|---|---|---|---|---|---|
| Fixed 20 ms, PC speed | 2.29 / 3.44 ✓ | 3.58 / 4.59 ✓ | 3.21 / 4.47 ✓ | 0.12 / 0.30 ✓ | 0.11 / 0.30 ✓ | 0.55 / 0.79 ✓ |
| Internet paths (30–150 ms, 1 % loss) | 2.18 / 3.78 ✓ | 3.59 ✓ / 8.32 ✗ | 3.31 / 7.08 ✓ | 0.59 / 0.59 ✓ | 0.48 / 0.50 ✓ | 1.03 / 1.79 ✓ |
| 30–150 ms, 3 % loss | 2.01 / 3.41 ✓ | 3.20 / 4.33 ✓ | 3.03 / 4.10 ✓ | 0.38 / 0.38 ✓ | 0.12 / 0.29 ✓ | 0.55 / 1.25 ✓ |
| Internet, flagship on both sides | 2.17 / 3.25 ✓ | 3.86 / 6.53 ✓ | 3.34 / 5.31 ✓ | 0.59 / 0.60 ✓ | 0.24 / 0.25 ✓ | 0.79 / 1.03 ✓ |
| Internet, budget 2022 as the joiner | 2.54 / 3.80 ✓ | 4.15 ✓ / 8.10 ✗ | 3.55 / 6.85 ✓ | 0.34 / 0.60 ✓ | 0.25 / 0.50 ✓ | 1.06 ✓ / 3.81 |
| Internet, budget 2022 on both sides | 2.44 / 3.23 ✓ | 3.85 / 6.37 ✓ | 3.44 / 5.34 ✓ | 0.34 / 0.59 ✓ | 0.24 / 0.52 ✓ | 0.96 / 1.30 ✓ |
| Internet, old low-end as the joiner | 2.41 / 2.72 ✓ | 4.45 / 5.70 ✓ | 3.91 / 4.94 ✓ | 0.60 / 0.61 ✓ | 0.51 / 0.75 ✓ | 1.21 / 1.31 ✓ |
| Internet, old low-end on both sides | 2.18 / 3.30 ✓ | 5.00 ✓ / 9.47 ✗ | 4.55 ✓ / 8.15 ✗ | 0.60 / 0.63 ✓ | 0.48 / 0.56 ✓ | 1.14 / 1.49 ✓ |
| Budget on both sides, cautious (12.1, GPU 22) | 2.51 / 3.26 ✓ | 4.13 ✓ / 8.11 ✗ | 3.82 / 6.77 ✓ | 0.34 / 0.36 ✓ | 0.51 / 0.73 ✓ | 0.97 / 1.10 ✓ |
| Old on both sides, cautious (22.5, GPU 6) | 2.46 / 2.71 ✓ | 6.37 ✗ / 7.47 | 5.56 ✗ / 6.54 | 0.60 / 0.62 ✓ | 0.26 / 0.56 ✓ | 1.07 / 1.38 ✓ |

- **Every p50 target is met in every condition except one:** first contact on the old profile with the cautious estimates (6.4 s at the joiner, 5.6 s at the inviter). The old profile with the central estimates is exactly at 5.00 s at the joiner, with no margin.
- **The knock** is met everywhere now that the test opens the invite at a spread of moments: 2.0–2.5 s p50.
- **First contact's p95 ≤ 8 s** is missed by the worst of six runs in four conditions (8.1–9.5 s). Those runs wait longest for the inviter's knock poll (up to 3.8 s to the first link) and then have an unlucky minting. Six runs do not measure a p95; this needs more runs.
- **Re-link** is met everywhere (worst 0.75 s). **Tier 5** is met at p50 everywhere; one run of six with a budget joiner took 3.81 s (QUIC loss recovery on a new link, §15.15).
- No run stalled, and no run fell back to stamping its identity bundles, in this suite or in the two 6-run loops before it.
- Gate: clippy `-D warnings` on the changed crates, and the tests of `hp-crypto`, `hp-mint-gpu`, `hp-route`, `hp-link`, `hp-net`, `hp-node` (lib, `two_nodes`, `crash`), `hp-netsim` (anchors, matrix, tier3, tier5, paths, app): 15 steps, all passed.

**Open, for orch and the owner.**
- Everything above is provisional. The points most in need of review: the GPU dependency and its place in the build (Decision 12); the dialer-decides duplicate rule and `DUP_HOLD`; `RouteEvent::LinkFailed`; the joiner taking the inviter's binding as the answer to its request.
- The budget and old profiles' GPU rates are estimates from graphics benchmarks. A measurement on a real budget phone (`spikes/gpu-mint`) would replace them.
- The UI crates' `opt-level = "z"` with thin LTO loses most of the vectorized CPU minter's gain (Decision 10).
- ~~The first-contact p95 needs more runs than six per condition.~~ Done in §15.17.
- `hp-mint-gpu` on iOS and macOS (Metal) has never been built or run. Mali and PowerVR phones were not looked at.
- The GPU is probed once at start. A device lost later (driver reset) turns the helper off until the next start.
- Fuzz target `postage_search` still not run (no nightly on this PC).
- ~~Seen once in a trace and not fixed: when a bound link goes down while the bundles for it are still being built, they are stamped at once instead of waiting `REBIND_MS` for a replacement.~~ Fixed in §15.17.

### 15.17 Latency pass, part 9: 30 runs per condition, and bundles built after their link went down (2026-12-08; stand-in)

**The owner's decision (2026-12-08):** the results of §15.16 are accepted for now. The stand-in continued with the two open items it could close alone. Both are **provisional, for orch to confirm**. No HLD §17 constant and no test threshold was changed.

**A bundle built after its bound link went down (`hp-node`).** A build job notes the bound link of each bundle it builds without postage. If that link went down before the bundle came back:
- outside a first contact the link was not replaced, because only bundles already built counted as waiting on it (`wants_rebind`), and the bundle was stamped as soon as it was built;
- if a replacement link had been bound in the meantime, the bundle still went to the dead link and was stamped.

Now the engine keeps the bundles being built without postage (`building_direct`: row → link and contact; since M5a, row → links and (contact, device), see the addendum to §15.15). `wants_rebind` counts them. A bundle that comes back for a link that is gone goes to the contact's other bound link if there is one (`direct_link_now`); otherwise it waits `REBIND_MS` from the loss, as the bundles built before the loss do. Unit test: `a_bundle_built_for_a_lost_bound_link_goes_to_the_contacts_other_bound_link`. The race itself was not reproduced in a test: it needs a link to go down within the build of a burst, and did not occur in the 150 first contacts below.

**A test of part 8 that depended on thread timing (`hp-crypto`).** `a_mint_helper_shares_the_search_and_cannot_change_its_result` required every single search to call its helper at least once. A search can end on the CPU threads before the helper's thread has taken its first range, and the test failed once in this part's gate. It now requires that honest helpers are called at least once over all its searches, and that a failed helper is called at most once. What it proves about the result (always the sequential search's nonce) is unchanged; the minter was not changed.

**First contact, 30 runs per condition** (internet paths, seed 1; `HP_LATENCY_RUNS=30`, a new setting of the first-contact test, default 6). Seconds, p50 / p95 / worst run:

*Mark (2026-12-31): the rows with a slowed phone were measured with a model that was wrong in two ways: bursts of stamps that overlapped had the whole phone each, and a stamp's time went by how fast the test PC was at that moment. They can be off either way until they are run again (M4 §15.16, "One phone for all bursts").*

| Condition | Knock (p50 ≤ 3) | At the joiner (p50 ≤ 5, p95 ≤ 8) | At the inviter |
|---|---|---|---|
| Flagship on both sides | 2.21 / 3.56 / 3.75 ✓ | 4.07 / 5.83 / 6.78 ✓ | 3.75 / 5.39 / 5.55 ✓ |
| Budget 2022 as the joiner | 2.54 / 3.80 / 3.82 ✓ | 4.38 / 6.71 / 7.67 ✓ | 4.03 / 6.02 / 7.12 ✓ |
| Budget 2022 on both sides | 2.44 / 3.72 / 3.76 ✓ | **5.06** / 7.27 / 8.57 ✗ (p50) | 4.35 / 6.49 / 6.94 ✓ |
| Old low-end as the joiner | 2.24 / 3.24 / 3.78 ✓ | 4.86 / 6.08 / 7.19 ✓ | 4.16 / 5.35 / 6.57 ✓ |
| Old low-end on both sides | 2.53 / 3.58 / 3.67 ✓ | **5.42** / 6.93 / 8.55 ✗ (p50) | 4.79 / 6.05 / 7.46 ✓ |

- **The p95 target is met in all five conditions** (5.8–7.3 s at the joiner). Two runs of 150 took longer than 8 s (8.57 and 8.55 s).
- **The p50 is worse than the six-run figures of §15.16 said.** With a slow phone on both sides it is missed at the joiner: 5.06 s on the budget profile (§15.16: 3.85 s) and 5.42 s on the old profile (§15.16: 5.00 s). With the slow phone as the joiner only, and on the flagship, it is met. Six runs were too few for the p50 as well; these figures replace those of §15.16 for these five conditions. The cautious profiles were not rerun; they can only be slower.
- About 2.2–2.5 s of each p50 is the wait for the inviter's knock poll (`KNOCK_POLL_FAST`, an HLD §17 constant), which the stand-in does not change.
- No run stalled, and no run stamped its identity bundles.

**Open, for orch and the owner.** First contact at the joiner with a slow phone on both sides misses its p50 by 0.1–0.4 s (more with the cautious estimates). What is left to gain without touching HLD §17 is in the slow phone's minting of the request and the link-binding answer; the knock poll's period is the larger share and is the owner's to decide.

**Owner decision (2026-12-08, relayed by orch on issue #1):** `KNOCK_POLL_FAST` stays at 3 s, and the p50 miss above is an **accepted miss** (owner, 2026-12-08). Part 10 (§15.18) has since met the p50 in both conditions; the sentence above about minting was wrong (§15.18, "Where the time went").

### 15.18 Latency pass, part 10: the engine's tick and QUIC's slow start (2026-12-08; stand-in)

**Orch's review of §15.5–§15.17 (2026-12-08, issue #1).** Everything in §15.5–§15.17 is confirmed. Four items carry conditions, which the stand-in takes after this part (§15.19):
1. Decision 2 (send first, stamp later): a test where an unbound peer sends 64 or more unstamped bundles; parking stays bounded and frees everything after 3 s.
2. Decisions 1 and 10 (the vectorized search): a differential test against the `blake3` crate on random ids and nonce ranges, batch edges included. Orch's implementor runs the `postage_search` fuzz target in WSL.
3. Decision 12 (GPU minting): (a) `hp-node` and `hp-cli` built without `gpu-mint` do not pull in `wgpu`, and `hp-api`'s default can be switched off; (b) every GPU call has a deadline, and on a timeout the helper is dropped and its range goes back to the CPU.
4. `opt-level = "z"`: try `#[inline(never)]` on the batch search entry and measure it in a z-profile build.

Part 10's two decisions below are new, and **provisional, for orch to confirm**. No HLD §17 constant and no test threshold was changed.

**Where the time went.** §15.17 said that what was left to gain was in the slow phone's minting. A profile said otherwise. 12 first contacts on the budget profile with a slow phone on both sides, traced with only the milestone lines (each trace line costs about 1.8 ms on the test PC, and the phone model stretches that as engine work, so a full trace slows the phones it measures). Median seconds after the joiner's request reached the inviter:

| Build | Joiner's identity sent | Inviter's link bound | Inviter's identity sent | Contact at the joiner |
|---|---|---|---|---|
| Part 9 | 0.44 | 0.95 | 1.17 | 1.69 |
| Decision 13 only | 0.29 | 0.80 | 0.87 | 1.27 |
| Decision 14 only | 0.52 | 0.94 | 1.11 | 1.55 |
| Both | 0.25 | 0.62 | 0.72 | 1.10 |

Minting was a small share of this. Two waits were larger:
- **The engine's tick.** The router queues a link's opening messages (`Hello`, `Interest`, `Summary`, and the bundles they unblock) and hands them out only when the engine pulls its links. An engine iteration with nothing to commit did not pull, so each step of that exchange waited for the next 250 ms tick, and there are several steps before the first bundle can leave.
- **QUIC's slow start.** Each side's identity is a burst of about 44 KB. With quinn's initial congestion window of 10 packets (12 000 bytes), it takes two to three round trips. The link-binding answer is at the end of the joiner's burst, and the inviter sends its identity only after that answer.

**Decision 13: an engine iteration with nothing to commit still pulls its links (`hp-node`).** If the router has store changes from this iteration, they are committed first, as on the full path; then each link is pulled, as on the full path, and the frames are flushed. The full path is unchanged.

**Decision 14: QUIC's initial congestion window is 40 packets (`hp-link`, `INITIAL_WINDOW`).** quinn's Cubic controller, with `initial_window` = 40 × `QUIC_MTU` (50 000 bytes) instead of 10 packets. RFC 9002 §7.2 recommends ten packets; this departs from that recommendation, deliberately, for orch to confirm. Why it is reasonable here: a link carries one pair of peers; the window still shrinks on the first loss, and the pacer still spreads the burst over the round trip; 40 packets is what the identity burst needs to leave in one round trip. Linux has allowed raising the initial window per route for years (`initcwnd`), and RFC 6928 raised it once before, from 4 to 10.

**A diagnostic that cost work without tracing.** The "after own: link queues" trace line scanned every held bundle once per built bundle, also when tracing was off. It now runs only when tracing is on.

**Not changed:** the identity bursts are still sequential (the inviter sends its identity only after the joiner's manifest verifies, M1a C1); the answer binding is still at the end of the joiner's burst; the tail after a lost packet is still QUIC's loss recovery (a shorter probe timeout would depart from RFC 9002 again, and was not tried).

**First contact, 30 runs per condition** (internet paths, seed 1). Seconds, p50 / p95 / worst run:

*Mark (2026-12-31): the rows with a slowed phone were measured with a model that was wrong in two ways: bursts of stamps that overlapped had the whole phone each, and a stamp's time went by how fast the test PC was at that moment. They can be off either way until they are run again (M4 §15.16, "One phone for all bursts").*

| Condition | Knock (p50 ≤ 3) | At the joiner (p50 ≤ 5, p95 ≤ 8) | At the inviter | Part 9, joiner p50 |
|---|---|---|---|---|
| Flagship on both sides | 2.35 / 3.71 / 3.74 ✓ | 3.43 / 5.28 / 5.30 ✓ | 3.27 / 4.67 / 4.96 ✓ | 4.07 |
| Budget 2022 as the joiner | 2.08 / 3.55 / 3.69 ✓ | 3.58 / 5.09 / 5.20 ✓ | 3.31 / 4.75 / 4.95 ✓ | 4.38 |
| Budget 2022 on both sides | 2.50 / 3.63 / 3.75 ✓ | 3.83 / 5.60 / 5.65 ✓ | 3.50 / 4.94 / 5.08 ✓ | 5.06 |
| Budget 2022, cautious, both sides | 2.31 / 3.67 / 3.76 ✓ | 3.78 / 4.89 / 5.27 ✓ | 3.43 / 4.53 / 4.56 ✓ | – |
| Old low-end as the joiner | 2.23 / 3.44 / 3.66 ✓ | 4.20 / 5.51 / 5.66 ✓ | 3.91 / 5.07 / 5.10 ✓ | 4.86 |
| Old low-end on both sides | 2.31 / 3.63 / 3.79 ✓ | 4.69 / 6.32 / 6.39 ✓ | 4.21 / 5.77 / 5.83 ✓ | 5.42 |
| Old low-end, cautious, both sides | 2.25 / 3.23 / 3.27 ✓ | **5.42** / 7.92 / 8.04 ✗ (p50) | 4.73 / 7.26 / 7.55 ✓ | – |

- **Every first-contact target is now met in every condition but one:** the old profile with the cautious estimates on both sides, at 5.42 s against 5 s at the joiner (its p95, 7.92 s, is just inside 8 s; one run of 30 took 8.04 s).
- The two misses of §15.17 (budget and old on both sides) are now met with 1.2 s and 0.3 s to spare.
- No run stalled, and no run stamped its identity bundles.
- Every p50 here still includes about 2.1–2.5 s of waiting for the inviter's knock poll (`KNOCK_POLL_FAST`, which the owner keeps at 3 s; §15.17).

**Re-link and tier 5** (the suite: 6–8 runs per test, at PC speed with and without internet paths, and with the budget and old profiles on both sides): re-link 0.11–0.58 s p50, worst run 0.62 s (target ≤ 1 / 3 s); anchored re-link 0.25–0.49 s p50, worst 0.55 s; tier 5 0.56–1.09 s p50, worst 1.83 s (target ≤ 2 s). All met, as in §15.16.

**Orch's answer (2026-12-08, issue #1):** Decision 13 is **confirmed**. Decision 14 is **confirmed** as a recorded departure from RFC 9002 §7.2, on one condition: a sim condition at 3 % loss behind a 64 KB bottleneck queue must show that 40 packets do not increase loss or retransmits against 10 (§15.19). The cautious old profile's 5.42 s is **covered by the owner's acceptance** of the small miss on slow phones (§15.17).

### 15.19 Orch's conditions and review fixes (2026-12-08; stand-in)

Orch's conditions on §15.15–§15.16 (listed in §15.18), the review of the stand-in's work (`docs/reviews/M4-stand-in-review.md`), and orch's condition on Decision 14, each recorded as it is pushed.

**Condition 1, Decision 2 (send first, stamp later): parking is bounded and freed (`hp-route`).** Router test `unstamped_bundles_on_an_unbound_link_wait_bounded_and_are_freed_after_3_s`. A peer sends 120 bundles without postage on a link the receiver has not bound: 80 at once, then 40 more 2.9 s later, when the link's token bucket has refilled a little. At most `PARK_MAX` = 64 wait (the bucket lets 64 through at once, and those that pass it later find the wait full). None reaches the session or the store. Then one of three endings: a binding within `PARK_MS` delivers exactly the 64 that waited, all from the first sending; a tick at the end of the wait frees all 64; or a binding at the end of the wait, with no tick in between, delivers none. That last case needed a change: a binding used to release parked bundles of any age when no tick had come since their wait ran out. It now drops those as a tick does (`Input::SetBoundLinks`). New accessor `Router::parked(link)`.

**Condition 2, Decisions 1 and 10 (the vectorized search): a differential test against the `blake3` crate (`hp-crypto`, test only).** `the_lane_search_finds_what_a_scan_with_the_crate_finds` compares `lanes::first_hit` with a plain scan that calls `postage_bits` (the `blake3` crate) on each nonce, over 65 536 random cases in release builds (2 048 in debug): random bundle ids; ranges that start anywhere, on a batch's first or last nonce, or inside a batch; lengths of 0, 1, a batch ± 1, whole batches, and up to 20 batches; ranges that cross a multiple of 2^32, and ranges at the top of the nonce space; bit counts 0–10 and, for one case in eight, 0–32. Both outcomes (a hit, no hit) occur in more than an eighth of the cases. It passes; the search was not changed. Orch's implementor ran the `postage_search` fuzz target for 10 minutes in WSL (123 M runs, no crash).

**Review fix 1, with condition 3(a): a runtime switch and a crash gate for GPU minting (`hp-api`, `hp-cli`, `hp-node`, root `Cargo.toml`).**
- `NodeOptions::gpu_mint` (`hp-api`) turns GPU minting on or off at run time. The UI sets it unless the user turned GPU minting off. `hp-api` no longer hard-codes it. `hp-cli run` sets it, and `--no-gpu-mint` turns it off. The `hp-api` headless tests leave it off, like the `hp-node` tests, so they do not depend on the machine's GPU.
- **The crash gate (`hp-node` `gpu_gate`).** Release builds abort on a panic, so a driver that panics or takes the process down during the GPU probe would end the app at every start. Before the probe, a marker file `<dir>.gpu-probe` is written beside the data directory; it is removed when the probe returns, with a GPU or without one. If the marker is found at the next start, GPU minting is off for this install: `<dir>.gpu-off` holds the node's version, and while that version runs, no probe is made. A new version removes the file and probes again (with the marker). If the marker cannot be written, there is no probe either. Both files lie beside the data directory, not in it: the probe can run before an account exists, and `Store::create` requires that the data directory does not exist yet. (A first version put them inside, and the `hp-cli` two-node test caught it: `CreateAccount` failed.) Unit test `a_probe_that_did_not_finish_turns_the_gpu_off_until_the_version_changes`; on this PC the probe passes the gate and leaves no file behind.
- **What the gate does not cover:** a driver failure in a later mint, after a probe that succeeded. The probe runs the same shader, on the same device, with 8 checked calls and the speed calls before any mint uses the GPU, so a driver that fails on this work at all most likely fails there. A user who quits the app during the probe (0.1–1 s after start) also leaves the marker, and turns GPU minting off until the next version. Both are left as they are, as decided.
- **Condition 3(a): builds without `wgpu`.** The workspace's `hp-api` entry has `default-features = false`, and `hp-cli` has its own default feature `gpu-mint` (= `hp-api/gpu-mint`). `cargo tree` (normal dependencies): `hp-node` 0 `wgpu`; `hp-cli` 1, and `--no-default-features` 0; `hp-api` 1, and `--no-default-features` 0. `cargo build -p hp-cli --no-default-features` builds. `hp-api`'s own default is still `gpu-mint`, so a crate that depends on it outside the workspace gets it unless it turns it off.

**Review fix 2, with condition 3(b): a hung GPU does not slow mints (`hp-crypto`, `hp-mint-gpu`).**
- **The search no longer joins the helper (`hp-crypto` `postage_mint_with`).** Before, a mint whose CPU threads had found the nonce still waited for the helper's call in flight, up to its 3 s timeout. Now the helper's thread is not joined. When the CPU threads are done, a range that the helper still holds below the best hit is searched on the CPU, block by block with all threads, until the helper answers for it or the CPU has covered it. Then the search ends, and any later answer from the helper is discarded. Every block below the smallest hit is still searched to its end (by the CPU, or by the helper when it answers in time), so the result is still the sequential search's. A helper that fails, or answers wrongly, leaves its range to the CPU and is not asked again in that search. Before, its thread then became one more CPU thread beside `threads`; now it ends. `postage_mint_with` now takes the helper as an `Arc` (its thread may outlive the search). New test `a_helper_that_hangs_does_not_hold_up_the_search`: a helper that sleeps for 30 s; the mint returns at once with the sequential nonce.
- **Every GPU call has a deadline (`hp-mint-gpu`).** GPU calls are made on the GPU's own thread, one at a time; a caller waits for the answer at most `CALL_TIMEOUT` (3 s), its time in the queue included. A call that misses its deadline, or fails, gives the GPU up for the process: every later call fails at once, without reaching the GPU, and an installed helper uninstalls itself (`set_mint_helper(None)`). A call dequeued after the GPU was given up fails without running: this is the re-check of `broken` after the lock that orch asked for (the lock is now the GPU thread's queue). The probe's own calls go through the same thread and deadline. What runs on the probe's thread before that (adapter, device, shader compilation) has no deadline, but nothing waits for it: no helper is installed until it returns. Unit test `a_hung_gpu_costs_a_search_its_deadline_and_is_given_up`.
- **Measured on this PC (RTX 5090 Laptop, `spikes/gpu-mint`, 41 stamps at 22 bits):** the GPU with one CPU thread 0.029–0.033 s, with four 0.032–0.034 s (before this change: 0.030–0.034 s and 0.035–0.036 s); the same nonces as the CPU alone.

**Review fix 3: an anchor's holds for its clients, apart from the relay store (§6.1, §6.3; `hp-route`, `hp-net`, `hp-node`).** Required before M4 acceptance (orch's decision on finding 3).
- **Two store kinds for an anchor's holds (`hp-route` `store.rs`).**
  - `StoreKind::Anchor(client)`: a bundle on one of a client's served tags. Within `ANCHOR_HOLD_QUOTA` (256 KB) per client, evicted lowest first by the relay store's key (spec §10.2).
  - `StoreKind::Reserved(tag)`: a bundle on a reserved invite tag (a request for a cached invite). Within `INVITE_TAG_QUOTA` (128 KB) per tag, with N7's eviction (postage bits, then age), separate from the client's quota, as HLD §7.4 says ("contact requests can never displace held messages").
  - Neither counts against the relay quota, so relay pressure evicts neither. `Stores::within` checks both quotas.
- **Case D only.** `decide` gives an anchor's hold no case but D: never L, G, R or F. The oracle (`hp-sim`) hands it only to its recipient, never sprays it.
- **Which client.** `Input::SetServedTags` now takes `Vec<Served { tag, client }>`. `hp-net`'s `NetEvent::ServedTags` gives each served tag's client as an opaque key: the first 8 bytes of the client's node key. Its `Debug` prints only the count.
- **Bundles move with the tags.** When the served or reserved tags change, each held foreign bundle moves to where it now belongs:
  - a relay copy on a newly served tag goes into the client's holds;
  - a hold on a newly reserved tag goes onto the tag's own quota, and back when the tag is no longer reserved;
  - a hold whose tag is no longer served (the hold ran out, or the client unregistered) becomes an ordinary relay copy.
  - One that does not fit where it belongs stays where it was.
- **Persistence unchanged.** Holds are persisted as relay copies, so the store format does not change. A restart restores them as relay copies until the clients register again (the anchor's served tags are in memory, as its invite cache is).
- **A hold is freed once the client has it.** Before, case D gave the client one of the bundle's copies and the anchor kept the rest. Request fragments are never acknowledged, so a reserved tag stayed full of delivered requests for up to 72 h, and new requests were refused while the inviter was online.
  - Now a hold handed to its client by case D is removed and kept aside until the client's next summary lists it, through M4's deferred delete, as L, F and R already are.
  - If that summary does not list it, the hold comes back and is offered again.
  - That first summary may have been built before the bundle arrived. So if a later summary on the link lists a hold that came back this way, the hold is freed.
- **The anchor sends its holds no faster than the client's token bucket takes them.** On return, a burst of holds was mostly refused by the client's bucket (64 at once, then 2 a second on S frames, 8 on M). A refused copy waited for the client's next summary, whose Bloom filter can seem to list it (about 1 %); the router test below lost 6 of 340 that way. Three changes:
  - The router keeps the peer's bucket as far as it can tell it: the same burst and rate, full when the link comes up, one token per bundle sent. It sends an anchor's hold only when the peer has a token. The hold waits in its queue, and other bundles are not held back. `hp-sim` serves no tags, so A1 is unchanged.
  - A copy that the peer names in `Refused` comes back at once, in every deferred case, not at the peer's next summary.
  - A router sends the refusals it has not yet named before a summary, so the sender has them first.
- **On return, the client's held messages go before held requests.** Case D's order (contact step 4 and the plan) puts reserved-tag holds after the others; within each, the order is unchanged (priority, then arrival). A request's sender sets its priority, so 240 junk bundles could otherwise go first, taking up to 2 minutes of the client's bucket on S frames.
- **Router tests** (`hp-route/tests/router.rs`):
  - `an_anchors_holds_are_apart_from_the_relay_store_and_go_by_case_d_only`: two clients; one's holds stay within its quota while the other's are untouched; a flood fills the relay store and evicts no hold; a carrier takes relay copies by R and no hold; the client gets its holds by D.
  - `held_bundles_move_with_the_served_and_reserved_tags`: relay → client → reserved tag → client → relay, with no rewrite of the persisted store.
  - `ten_thousand_junk_requests_leave_an_offline_inviters_held_messages_alone` (acceptance 5, the anchor's part, at the real quotas): below.
  - Updated: the tests that serve tags (now with a client), and the reserved-tag quota test, whose unreserved tag now counts against the client's quota.
- **Acceptance 5, the anchor's part.** 10 000 junk requests of 13 bundles each (130 000 bundles at the minimum postage) reach the anchor of an offline inviter, on its reserved invite tag. They arrive from the internet, so the bound is the quota, not the anchor's token buckets.
  - The tag holds 240 bundles (128 KB).
  - The inviter's 100 held ordinary messages are all kept, and the relay store stays empty.
  - When the inviter returns, all 340 holds reach it by case D in 139 s, which is its bucket's pace (64, then 2 a second). Its bucket refuses none, and the anchor frees each hold once a summary lists it.
  - A requester's re-send that arrives while the inviter is online is held whole and handed over within 9 s, with no refusal.
- **Not covered yet: acceptance 5 end to end** (the inviter's side in a sim with full engines). The inviter's side, a mutual-contact request in the Known lane, escalation and protected mode, is covered by `hp-identity` unit tests. A full-engine test needs two things the engine does not have:
  - a way to inject junk requests: a full engine mints 22-bit postage per bundle and Argon2id work per request, so 10 000 are out of reach;
  - an event for protected mode: the engine does not report `InviteFlood`.
  - Proposal, for orch to decide: a sim-only junk input for `hp-netsim` (feature `sim`), and `InviteFlood` reported to the app.
- **Known limits.**
  - An interest-filter false positive on another peer's link makes the anchor hand that peer a hold by case D; the peer keeps it as a relay copy, and its summary frees the anchor's. The bundle survives, carried on by that peer.
  - The anchor's capacity over all clients is not bounded here: `ANCHOR_HOLD_QUOTA` per client, and `INVITE_TAG_QUOTA` per reserved tag, whose number per client is bounded by `CacheBundle`'s quota.

**A held bundle goes to the session when its tag becomes this device's (`hp-route`; found by the fix-3 gate).** `hp-node`'s `a_reusable_invite_serves_a_second_opener` (two nodes on the LAN, then a third) failed in 1 of 2 runs on the commit before fix 3 and in 2 of 5 untraced runs with fix 3. The timeout came either at the first opener's request or at the second's. It is a race, not fix 3:
- The inviter publishes its invite's bundles when it creates the invite. A neighbour that has not yet opened the invite has no interest in their tag, so it takes them as an ordinary relay copy (spray).
- When the neighbour then opens the invite, the tag becomes its own (`SetExtraTags`). Nothing handed the copies it already held to its session. Its summary listed them, so no peer offered them again, and its request was never sent.
- **Now:** when this device's own tags gain a tag (extra tags, sources, a new epoch), each foreign bundle it holds on a new tag goes to the session, as on arrival (`take_newly_mine`, called from `tick`). An invite bundle on a shared tag (g) then stays held to be carried on, as on arrival. One on a private tag from a link that is not private is cloaked instead, as on arrival (§6.2).
- Only tags that are new are scanned, so a bundle the session could not open is not offered to it again at every tag change.
- Router test `a_held_bundle_goes_to_the_session_when_its_tag_becomes_this_devices`. The two-node test then passed 12 of 12 times.

**Orch's acceptance item 4 (third joiner through one reusable link): fixed by review fix 3.** In orch's trace (`docs/reviews/traces/item4-third-joiner.txt`):
- A's acceptance for D reached R, D's anchor.
- R handed its one copy to another peer by a carry case. That peer had no link to D.
- When the copy came back, R refused it as a duplicate, since it had released it within `SUMMARY_RELEASED_S`. So D never got it.

Fix 3 holds a client's bundles at its anchor and sends them by case D only. With fix 3 the test passed in full (B, C and D joined in 14.9, 13.5 and 15.7 s; after revocation, E fetched nothing and A saw no request). Its `#[ignore]` is removed.

### 15.20 The gate on 490764a: four fixes (2026-12-09; implementor, accepted by orch)

The gate on 490764a had 5 failures: the three `acceptance` tests `offline_first_contact_*`, and in `app`, `a_reusable_invite_works_while_the_inviter_is_offline` and the tap test. All passed on the tree before review fix 3. Four causes:

1. **A restarted client lost its tags at its anchor** (`hp-net`, `NetMsg::Register`).
   - A device gets a new internet node key at each start. Its anchor refused the re-registration (`Registered { ok: 0, refused: 10 }`) under §6.1's rule that "a tag served for another client is not taken over".
   - Since fix 3, holds go to the client only, so the returned device never got them.
   - Now a tag whose current client **has no link** may be taken over, and the cached invite bundle on it moves to the new client. A client that is online keeps its tags. Held bundles are end-to-end encrypted, so a misuse could only divert them.
   - **Completed 2026-12-23 (cloud helper, for orch to confirm):** the old key has a link until its idle timeout (30 s) when the device stopped without closing it, was killed, or changed networks. A device back earlier was refused, and asked again only when its tags changed or it found another anchor. Meanwhile the anchor held everything for the old key, which nobody has any more. Now a client that is refused some of its tags registers again on that link after `REGISTER_AGAIN_MS` (5 s), then after twice the time before, at most every `REGISTER_AGAIN_MAX_MS` (10 min), until all are taken or the link ends (implementation constants in `hp-net`). *From the review (2026-12-23):* the wait goes on growing when a part of the tags is taken, since more than 20 go in several messages and a good answer to the first one had reset it; a backup whose tag was refused is posted again with the retry; and an anchor that refuses a whole registration announces nothing again and sends no new interest. In the simulator the tags are back 36 s after the refusal. Since a tag has several clients (§6.1) only an invite's tag is refused: a second device that asks for it asks about 11 times in the first hour, then 6 times an hour, and takes it over when the first one leaves. A device that is back before its old link has gone has its own tags at once, and those of its invites after 36 to 77 s in the simulator.
2. **The tests waited for the wrong event** (tests only).
   - Since bc69770, a joiner that already carried the inviter's invite-bundle fragments gets the bundle through the router when it opens the link, and the net node's `InviteBundle` event never comes.
   - The tests now wait for the end condition: the joiner's request is built (13 outbox rows), whichever way the bundle came (`request_built` in `acceptance.rs` and `app.rs`).
3. **Two anchors of one client passed its holds to each other** (`hp-route`, `hp-node`). Traced hop by hop:
   - B's identity bundles for A reached both of A's anchors.
   - Each anchor's interest also covers A's tags, since each serves A, so each handed its only copy to the other by case D. Both then refused the other's copy as a duplicate, and A never got them.
   - New router input `SetLinkClient { link, client }`: the engine sets it for every internet link, with the same 8-byte key the net node uses in `ServedTags`.
   - An anchor or reserved hold goes by case D only on a link whose device is its client (M5a: a client of one of its tags, §6.1). A link with no known device (LAN, radio, the router's own tests) is decided by interest as before.
   - Router test `two_anchors_of_one_client_do_not_pass_its_holds_to_each_other`.
4. **Privacy, a relay inviter's own bundle fragments** (`hp-route`, `hp-node`; orch's rule for acceptance 4).
   - The trace showed an inviter handing its own invite-bundle fragments (the M3 V8 LAN-tag fragments) to other links by the carry cases R and L. A requester linked to a relay inviter could get the reusable bundle from the inviter itself.
   - Now an own bundle on a private tag goes on private (anchor) links only, by any case. In relay mode the engine marks each reusable invite's LAN-bundle tag private, next to its invite tag.
   - A non-relay inviter has no private tags, so its LAN delivery is unchanged. A relay inviter's LAN neighbours fetch the bundle through its anchor.
   - Router test `own_bundles_on_a_private_tag_go_to_the_anchors_only`.

**Runs (Windows, release):**
- `acceptance` `offline_first_contact_*` 3/3: contact 1.3–3.1 s after B's return.
- `app`: reusable-offline and the tap test pass. Tap: 0 bundles for A outside its anchor link, A's 9 datagrams all on B's anchor link to it, 0 A-addresses in DHT answers.
- `hp-route` 36/36.
- clippy `-D warnings` clean on `hp-route`, `hp-node`, `hp-net`, `hp-netsim`.
- The full gate and the item-4 test 5×: see HANDOFF.

### 15.21 First messages, and a summary false positive that stalled an anchor's holds (2026-12-09; implementor)

**First messages (HLD §5.3 "optionally its first messages, already encrypted in the new session"; M1a §6.7: "ordinary ratchet messages after the setup").**
- `Event::JoinStarted { conv }` (additive, `hp-api` unchanged otherwise): sent when an invite is opened; `conv` is the inviter's conversation.
- **Joiner:** `SendText` to that conversation before the contact exists is a first message.
  - Before the request is sent (the join waits for the bundle), it is queued in `join_queue` (store migration 4: `main_v4.sql`; bodies under SQLCipher like `message.body`).
  - After the request, it is sent at once.
  - The queue is flushed right after `send_request`, in the request's session.
  - *(In place, 2026-12-24; M1a §6.9.)* The joiner's manifest goes ahead of the first of them, written before the request went or after it, since the inviter shows nothing before it: 46 bundles with one device (a request is 25 with the cover's fragments, M1b §6.4; 24 before). A join without a first message sends it when the acknowledgement comes, as before.
  - **Addressing:** first-message rows carry the inviter's `contact_route` tag (the invite tag), as the request's rows do. The inviter is not yet a contact, so `address` knows no tag for it, and the rows would otherwise wait unbuilt until the identity exchange: a joiner that went offline meanwhile would take its first message with it.
- **Inviter:** the messages arrive before any session opens them and are held by `hp-session` (§6.5).
  - New `Device::retry_held_now`, called when the engine inserts a session from outside `deliver`: at acceptance of a reusable request (`adopt_session`), and for a single-use request's provisional acceptance.
  - So a reusable request's first messages appear only once it is accepted (HLD §5.3 "first messages stay hidden until accepted"), and in both kinds once the manifest that came with them has proven the claim.
- **Acceptance item 3, complete:** `offline_first_contact_*` (reusable, single use, a different relay).
  - Right after opening the link, B writes a first message, which is queued while the bundle is fetched; B goes offline.
  - A, back, must show it **while B is still away**. Then B returns and gets A's reply.

**A stall in fix 3's holds (`hp-route`):**
- With the first message added, A's held request took about 30 s in some runs (once more than 120 s) instead of about 1 s.
- **Cause:** a Bloom false positive in the client's summary holds a hold back. The link's salt is fixed, so for a hold that came before the link (every hold a returning client collects), the false positive does not clear with time. The earlier rules ((d), (d′)) exempt only bundles that arrived after the summary.
- **Fix:** per link, `anchor_sent` records the anchor's holds sent on it at least once. Until a hold has been sent once on a link, the peer's summary does not hold it back (at most one duplicate, which the client refuses). After that, the summary confirms it as before.
- The router test that pinned the old behaviour, a hold held back by a false positive until a later summary, now asserts the new rule: `an_anchors_hold_is_not_held_back_by_a_summary_false_positive_before_it_was_sent`.

### 15.22 Decision 14's condition: IW 40 against IW 10 behind a tail-drop bottleneck (2026-12-09; implementor)

**The bottleneck (`hp-netsim`, tests only):**
- `PathModel` gains `rate_kbps: Option<u32>` and `queue_kb` (64 by default). Each directed path then has a bottleneck at that rate with a tail-drop queue: a packet leaves once those ahead of it are serialised, and one that would overfill the queue is dropped. It comes before the path's delay, jitter and random loss.
- `HP_NETSIM_PATHS` takes `MIN-MAX,JITTER,LOSS[,RATE_KBPS[,QUEUE_KB]]`.
- Test `paths::a_bottleneck_queues_at_its_rate_and_tail_drops`: 80 kbit/s, 4 KiB queue, 100 × 1000 B at once. Exactly 4 fit and 96 are dropped; a drained queue takes packets again.

**The comparison:**
- Harness: `latency_first_contact_through_a_single_use_invite`, 20 runs per condition, seed 1.
- Paths: `30-150,10,3,RATE,64` (30–150 ms one way, 10 ms jitter, **3 % loss**, a 64 KiB queue).
- IW 10 by a temporary edit of `hp-link` `INITIAL_WINDOW`, restored afterwards.
- Seconds from opening the link:

| Rate | IW | Knock p50 / p95 | Contact at joiner p50 / p95 / max | Contact at inviter p50 / p95 |
|---|---|---|---|---|
| 1 Mbit/s | **40** | 2.32 / 3.78 | **4.99 / 6.18** / 7.04 | 4.35 / 5.32 |
| 1 Mbit/s | 10 | 2.34 / 3.81 | 5.86 / 8.65 / 10.45 | 4.96 / 7.97 |
| 4 Mbit/s | **40** | 2.28 / 3.58 | **3.85 / 5.55** / 6.60 | 3.33 / 5.27 |
| 4 Mbit/s | 10 | 2.32 / 3.50 | 4.79 / 6.23 / 6.44 | 4.03 / 5.65 |

**Result:**
- IW 40 is faster in every condition: at the joiner, p50 0.9 s lower and p95 0.7–2.5 s lower.
- At 1 Mbit/s with IW 10 the joiner's p95 (8.65 s) misses the 8 s target; with IW 40 it meets it (6.18 s).
- The knock is unaffected (no burst before the link).
- **A shallow buffer (orch, 2026-12-09: measured, recorded, no change).** Paths `30-150,10,3,1000,16` (a 16 KiB queue), 20 runs each:

| Rate, queue | IW | Knock p50 / p95 | Contact at joiner p50 / p95 / max | Contact at inviter p50 / p95 |
|---|---|---|---|---|
| 1 Mbit/s, 16 KiB | 40 | 2.20 / 3.34 | **4.40** / 9.30 / 9.77 | **3.48** / 7.41 |
| 1 Mbit/s, 16 KiB | 10 | 2.35 / 3.32 | 5.63 / **7.93** / 10.73 | 4.75 / **6.38** |

  - IW 40 keeps the lower median (1.2 s less at the joiner).
  - **Its tail is worse:** p95 9.30 s against 7.93 s at the joiner, so the 8 s target is missed, and 7.41 s against 6.38 s at the inviter. A 40-packet burst (about 48 KB) overfills a 16 KiB queue, and the tail-dropped part costs loss-recovery round trips in some runs.
  - Decision 14 first stayed at IW 40 (orch); then IW 20 was measured.

**IW 20 (orch, 2026-12-09), and Decision 14 amended: 40 → 20.** 1 Mbit/s, 3 % loss, 20 runs each. Contact at the joiner, p50 / p95 (max):

| Queue | IW 10 | IW 20 | IW 40 |
|---|---|---|---|
| 64 KiB | 5.86 / 8.65 (10.45) | 5.22 / 6.05 (6.76) | 4.99 / 6.18 (7.04) |
| 16 KiB | 5.63 / 7.93 (10.73) | 5.04 / 7.73 (7.84) | 4.40 / 9.30 (9.77) |

- IW 20 meets the 8 s p95 behind both queues.
- It keeps most of IW 40's median gain over IW 10 at 64 KiB (0.64 of 0.87 s) and about half at 16 KiB (0.59 of 1.23 s).
- At 1 Mbit/s with 3 % loss its joiner p50 is 0.04–0.22 s over the 5 s target, a small miss the owner has accepted for slow conditions.
- **Orch's decision:** robustness behind shallow buffers is worth more; `INITIAL_WINDOW` = 20 packets (`hp-link` `quic.rs`).
- **Confirmation on the committed constant,** same conditions, joiner p50 / p95 / max (inviter p50 / p95):
  - 64 KiB: 5.23 / 6.59 / 7.38 s (4.55 / 5.63 s);
  - 16 KiB: 5.29 / 7.07 / 7.61 s (4.04 / 6.15 s).
- `hp-link` tests 6 + 13 pass; clippy clean.
- quinn still paces, and halves the window at the first loss.

**The §15.18 first-contact table at IW 20, and IW 40 on the same code (stand-in, 2026-12-09; orch asked for it here).**
- Harness: `latency_first_contact_through_a_single_use_invite` at the code of `434434e`, with §15.18's settings (internet paths, seed 1, 30 runs per condition, the same phone profiles).
- IW 40 is a temporary local edit of `INITIAL_WINDOW` in a separate worktree, not committed.
- Seconds, p50 / p95 / worst run; ✗ marks a missed target (joiner and inviter: p50 ≤ 5, p95 ≤ 8; knock: p50 ≤ 3):

*Mark (2026-12-31): the rows with a slowed phone were measured with a model that was wrong in two ways: bursts of stamps that overlapped had the whole phone each, and a stamp's time went by how fast the test PC was at that moment. They can be off either way until they are run again (M4 §15.16, "One phone for all bursts").*

| Condition | Knock p50/p95, IW 40 → IW 20 | At the joiner, IW 40 | At the joiner, IW 20 | At the inviter, IW 40 | At the inviter, IW 20 |
|---|---|---|---|---|---|
| Flagship on both sides | 2.55/3.25 → 2.30/3.55 | 3.66 / 4.94 / 5.10 | 3.70 / 5.61 / 5.97 | 3.44 / 4.46 / 4.65 | 3.34 / 4.95 / 5.29 |
| Budget 2022 as the joiner | 1.80/3.41 → 2.39/3.47 | 3.25 / 4.85 / 5.08 | 3.77 / 5.12 / 5.23 | 3.01 / 4.29 / 4.80 | 3.14 / 4.52 / 4.79 |
| Budget 2022 on both sides | 1.99/3.38 → 2.30/3.57 | 3.69 / 5.45 / 5.52 | 4.08 / 5.37 / 5.41 | 3.15 / 4.75 / 5.01 | 3.48 / 4.61 / 4.99 |
| Budget 2022, cautious, both sides | 2.29/3.32 → 2.29/3.59 | 3.80 / 5.32 / 5.75 | 4.10 / 5.08 / 5.48 | 3.42 / 4.77 / 5.17 | 3.51 / 4.62 / 4.63 |
| Old low-end as the joiner | 1.82/3.64 → 2.17/3.29 | 4.07 / 5.18 / 6.08 | 4.53 / 5.71 / 5.93 | 3.72 / 4.81 / 5.71 | 3.97 / 5.16 / 5.51 |
| Old low-end on both sides | 1.97/3.50 → 2.02/3.64 | 4.64 / 5.93 / 6.10 | 5.10 / 6.47 / 7.30 ✗ | 4.15 / 5.16 / 5.51 | 4.41 / 5.66 / 6.35 |
| Old low-end, cautious, both sides | 2.32/3.62 → 2.30/3.41 | 5.30 / 8.91 / 32.48 ✗ | 5.78 / 9.28 / 10.73 ✗ | 4.79 / 8.33 / 32.10 ✗ | 5.19 / 8.19 / 9.85 ✗ |

- **IW 20 alone costs 0.3–0.5 s at the joiner's p50** in six of seven conditions (flagship +0.04 s), and −0.1 to +0.4 s at the inviter. p95 moves both ways (−0.24 to +0.67 s); at n = 30 it is essentially the second-slowest run.
- **The 23 commits between §15.18 (`671a612`) and `434434e` did not slow first contact.** At IW 40 the joiner's p50 is 3.25–4.64 s in the six passing conditions (§15.18: 3.43–4.69 s), and 5.30 s in the slowest (§15.18: 5.42 s).
- **"Old low-end on both sides" passes at IW 40 (4.64 s) and misses at IW 20 (5.10 s).** **Orch, 2026-12-09:** IW stays at 20, and the 5.10 s is an accepted miss. The owner has accepted small p50 misses on slow phones, and IW 40's p95 behind a 16 KiB buffer is the larger risk for a messenger.
  - The cautious old condition misses at both: joiner p50 5.30 → 5.78 s, p95 8.91 → 9.28 s.
- **One stall, open.** Cautious old condition, IW 40, run 9: the link came up at 1.14 s, but the contact arrived at 32.48 s at the joiner and 32.10 s at the inviter.
  - It is 1 run in 420 (210 at each IW); no other run exceeded 10.73 s.
  - No trace was on, and the cause is unknown.
  - Orch's implementor reproduces it with a trace after the phone benchmark (orch, 2026-12-09).

### 15.23 Review fixes 4 and 5 (2026-12-09; implementor)

**Fix 4, the secret-type rule (`hp-node` `api.rs`, `hp-identity` `backup.rs`):**
- `Phrase` is now a handle: an `Arc` around a cell that holds the words in `Zeroizing<String>` and is wiped when the last handle is dropped. The cell is neither `Clone` nor `Debug`.
- Cloning the handle shares the cell and never copies the words, so `Command` and `Event` stay `Clone`.
- `PartialEq` is identity (`Arc::ptr_eq`), never a comparison of the words.
- The words are read with `with_words(|w| …)`, and `word_count()` gives their number. `Debug` shows only the number.
- `Backup`'s `PartialEq` (over the secret `own_aks`) exists only under `cfg(test)`.

**Fix 5, recovery tags not shown to every link (`hp-net`, `hp-node`):**
- New `NetCmd::FetchRecovery(Tags)`: the engine sends a restored device's recent recovery tags there, no longer inside `FetchInvites`.
- The node asks for them (`FetchBundle`) only on its anchor links and on links whose peer showed a valid relay hello, and looks up `IH_tag`/`IH_held`. A holder found is a relay, asked once its hello checks out.
- The hello check costs one Argon2id evaluation, so a hello from a peer that is not an anchor candidate is checked only while recovery tags are sought.

**Runs:**
- `hp-identity`, `hp-api`, `hp-net`, `hp-node` (lib, two_nodes): all pass.
- `app` 10/10, including `a_block_survives_phrase_recovery_through_the_backup_at_the_anchor` (backup restored 0.57 s after the restore); `acceptance` 8/8.
- clippy `-D warnings` clean on `hp-node`, `hp-net`, `hp-identity`, `hp-netsim`, `hp-api`, `hp-cli`.

### 15.24 Acceptance 5 end to end: 10 000 junk requests while the inviter is offline (2026-12-09; implementor)

**Engine and API:**
- `Event::InviteFlood { invite }` (additive; HLD §15 lists it).
- A request that tips an invite into protected mode now emits it, and the engine caches the resealed bundle again (`min_work` + 3). Before, the identity layer's flood event was dropped.
- `flood_tick` runs once a minute; a changed `min_work`, including leaving protected mode after 72 quiet hours, also re-caches.

**Test-only postage floor (orch's condition: never in a production build):**
- `hp-node` feature `sim` = `hp-route/sim`, and `Config::sim_min_postage` (cfg `sim`) into `RouteParams::with_min_postage`. Enabled only as `hp-netsim`'s dev-dependency.
- Guard test `hp-cli` `sim_feature_never_reaches_a_production_build`: it fails if a normal dependency of a non-sim crate enables `sim` on `hp-route` or `hp-node`, if a production crate's feature forwards to them, or if `sim` is in any default feature set. Checked to fail on a planted `features = ["sim"]` in `hp-api`.

**The junk (orch, accepted):**
- A junk request is one malformed bundle on the invite tag (random sealed payload), which is what an anchor sees of a junk request. 13-bundle junk would need 130 000 bundles, hours through the anchor's per-link token bucket.
- The junk sender (test helper in `acceptance.rs`) is an `hp-net` node with a bare `hp-route` router. It anchors at the relay like any client and hands it the junk by case D, stamped at the test floor (8 bits).
- Ten senders send 1 000 each, keeping on until the anchor's bucket (8 per second per link) could have taken them all.
- Every bucket and quota is unchanged.

**Test** `acceptance::ten_thousand_junk_requests_while_the_inviter_is_offline` (ignored by default: about 35 engines and nodes, about 4.5 min):
- **Setup:** relay R (floor 8 bits); inviter A anchored at R with a reusable link cached there; A's contacts B and M; C a contact of M (C's request carries a mutual-contact proof); stranger S.
- **While A is offline:**
  - B sends A a message, held at R;
  - the junk is injected;
  - 22 requesters with valid work, C and S open the link. They stay online: R's `INVITE_TAG_QUOTA` holds about 18 requests, and a requester's device keeps its request.

**Results** (Windows, release, the traced run of 263 s):
- **R's side** (its refusals by reason, from the trace):
  - 160 621 junk hand-overs from the senders, of which 128 047 were refused at R's token bucket (offered again) and 408 as duplicates;
  - 10 525 refused at the invite-tag quota (N7: fewer postage bits than every held request);
  - the remaining **about 32 000 junk arrivals** went into R's reserved store, where they evicted each other. These are the 10 000 junk bundles taken repeatedly: an evicted one is offered again by its sender.
- **At A, back:**
  - B's held message after 0.31 s;
  - C's mutual-contact request after 0.44 s;
  - S's stranger request after 16.4 s;
  - protected mode (`InviteFlood`) after 32.1 s.
- Earlier, unpaced runs passed the same assertions (0.59–0.79 s, 5.8–18.5 s, 39 s), with less pressure at R.

**What this shows, and what it does not (orch):**
- **Protected mode is triggered at A** by the requests stored in the *Others* lane: 21 before `InviteFlood`. The rule is `last24 > max(20, 5 × mean of the previous 6 days)` = 20 on a new invite; the test asserts more than 20 stored before the event.
- **The junk cannot trigger it:** a malformed bundle never opens into a request, so it never reaches that count. The junk's effect is pressure on the anchor's reserved store, which the requests and the held message survived.
- **C's request reached A,** but the API does not show the lane (Known or Others), so that C was put in the *Known* lane is shown only by `hp-identity`'s unit tests, not here.
- **S's request is delivered at its first send:** within 24 h of entering protected mode the work floor is still the earlier `min_work` (`work_floor`), so S needs no escalation. The escalation itself is the re-send test of §15.7.

### 15.25 Notes from the review (2026-12-09; implementor, decisions by orch)

Three points of the stand-in review (`docs/reviews/M4-stand-in-review.md`, findings 5 and 6) and of orch's item-8 decision, recorded here as decided. None changes code.

1. **`LINK_BINDING` (content type `0x14`) was added without a version bump** (§15.13). Accepted, as M3 Q7: nothing has shipped, and its golden vectors and fuzz coverage were added with it. **From the first public release, every wire change gets a version bump** in `hp-wire`, as CLAUDE.md requires.
2. **A GPU may return a valid nonce that is not the smallest** (Decision 12, §15.16).
   - Every nonce the GPU reports is checked with the `blake3` crate before use, so every stamp is valid at its difficulty: correctness and security are unaffected.
   - But a faulty GPU that skips a hit in its range, and reports a later one, makes the stamp differ from the one the CPU alone would find. "The same nonce as the CPU" therefore holds for a correct GPU, not for every GPU.
   - Nothing depends on the smallest nonce: receivers check only the bits, and the golden vectors are produced on the CPU. Accepted (orch); not detected at run time.
3. **Port mappings at the end of a session (§9.2 item 8, amended).** The owner's router does not list its mappings, so the test cannot list them. The evidence that they were removed is each remove call's `Ok` in the trace. The lease (`PORTMAP_LEASE`, 2 h) is the backstop for a remove that failed or was never made (a crash). Orch's decision, 2026-12-08.

### 15.26 Real first contact: the DHT's lookups on the critical path (2026-12-09; stand-in, decisions by orch)

**Why.** Friend run 2 (M4 report, "Real internet") made first contact in 5.78 s against a p50 target of 5 s. The sim says about 3.7 s for a fast PC, because `hp-netsim`'s DHT answers every operation at once. The owner on the friend's side asked both sides to bring the real numbers under every target. Orch agreed to the split on issue #1: the DHT node cache and the friend harness go to orch's implementor, first contact to the stand-in.

**Measured** on the friend's PC, on the real DHT (`docs/spikes/dht-punch.md`, "Lookups to their end"; 20 rounds):
- `announce_peer`: 3.00 s median, 6.55 s p95.
- `get_peers`, first result: 0.23 s median, 0.33 s p95.
- `get_peers` to the end of the lookup, which is what `DhtApi::get_peers` waits for: 2.53 s median, 10.66 s p95.
- The same lookup by the node that has just announced: 2.00 s median, 4.71 s p95.

**The joiner's critical path.**
- `OpenInvite` sends `SetInviteKnocks`, and `poll_invites` runs at once.
- `poll_invites` announces on the invite knock, then looks it up, one after the other: about 3.0 + 2.0 s at the median before the joiner learns the inviter's address.
- In run 2 the inviter was reachable on its mapped port (the dial took 31 ms), so that sequence was most of the 5.78 s.
- The inviter's address was already on the DHT: it announced when the invite was created and renews every 5 min.

**Approved by orch (2026-12-09, issue #1); the stand-in builds it after orch's implementor pushes the node cache, so `node.rs` has one writer at a time:**
- (a) In `poll_invites`, the announce runs on its own task, and the lookup does not wait for it.
- (b) The knock lookups of `poll_invites` and `poll_knocks` act on the first non-empty result plus 300 ms, or on the end of the lookup if that comes first. If the addresses found fail to dial (a stale announcer), the rest of the same stream is used, not a new lookup (orch). `get_peers` keeps its whole-stream meaning for the relay swarm.
- Expected: with the inviter reachable, the joiner learns its address after about 0.25–0.55 s instead of about 5 s, and first contact comes in about 1.0–1.5 s.
- With neither side reachable (a hole punch needed), the inviter learns the joiner's address only once the joiner's announce has landed (3.0 s median), plus its poll wait (0–3 s, `KNOCK_POLL_FAST`). That case stays at about 5 s. **Orch:** the better route is a punch request through the inviter's anchor, which the joiner reaches anyway to fetch the bundle, so no DHT is on the path. It is measured after (a) and (b). `KNOCK_POLL_FAST` stays with the owners.


**As built (2026-12-09, stand-in), on top of the node cache (`cd09dc9`):**
- `DhtApi::get_peers_each(ih, each)` gives each non-empty batch of a `get_peers` lookup as it arrives and returns at the lookup's end. `get_peers` is unchanged (the whole stream, for the relay swarm). The trait's default gives everything at once at the end of `get_peers`, so other implementations, such as the wrapper in `tests/node_cache.rs`, keep the old behaviour.
- `poll_invites`: (a) the announce runs on its own task. (b) All infohashes are looked up at once (`lookup_each`), and each new address goes to `InviteFound` as it arrives; it is dialed and punched once per `INVITE_REDIAL`, as before.
- `poll_knocks`: the two slots are looked up at once, and each new batch goes to `Knocked` (punched) as it arrives.
- **One difference from the approval, for orch to confirm:** there is no fixed 300 ms grace. Every answer is acted on as it arrives, which covers what a grace would have collected. An answer later in the same lookup is acted on too: this is the fallback for a stale first answer, with no new lookup.
- **The sim's DHT timing** (`hp-netsim` `dht.rs`, `DhtTiming::REAL`; on with `HP_NETSIM_DHT=real`, instant by default, so every other test is unchanged). Each operation is a lognormal through a median and a p95 fitted to spike S1 (both sets pooled), drawn from a seeded generator, in real time:

| Operation | median | p95 | Notes |
|---|---|---|---|
| bootstrap, from the node's start | 3.0 s | 3.9 s | |
| put (visible when done) | 3.6 s | 5.6 s | |
| announce (visible when done) | 3.3 s | 6.0 s | and 2.5 % at 15.7 s |
| lookup, first answer, when the value is there | 0.235 s | 0.40 s | |
| lookup, end, when it found something | 2.55 s | 8.5 s | |
| lookup, end, when nothing was there | 3.0 s | 10.0 s | |
| lookup that finds nothing although the value is there | 7.5 % | | |

  - A lookup gives what is stored at its first answer, then what was stored since, at its end. The test is `tests/dht_timing.rs`.
- **Two knobs in `latency_first_contact_through_a_single_use_invite`:** `HP_SIM_INVITER_NAT=open` puts the inviter behind a full-cone NAT, reachable as through a router's port mapping (run 2); `HP_SIM_OPEN_AFTER_S` opens the link that long after the invite's creation (plus the usual phase), as when it is passed by hand.
- **The sim with the real DHT's timing, before this change** (the code of `88219f7`; internet paths, seed 1, 20 runs, a PC on both sides, the link opened 15–18 s after creation, inviter reachable): knock p50 4.57 s, p95 7.83 s; contact at the joiner p50 6.63 s, p95 9.81 s; at the inviter p50 6.03 s, p95 8.90 s. Friend run 2 took 5.78 s, in one run, so **the sim with this timing reproduces the real miss.**
- **After this change** (the same condition, seed and runs; code of this change on `263634c`):

| 20 runs, the inviter reachable | before p50 | before p95 | after p50 | after p95 | target |
|---|---|---|---|---|---|
| knock (first link) | 4.57 s | 7.83 s | **0.52 s** | **0.87 s** | p50 ≤ 3 s |
| contact at the joiner | 6.63 s | 9.81 s | **2.45 s** | **3.59 s** | p50 ≤ 5 s, p95 ≤ 8 s |
| contact at the inviter | 6.03 s | 8.90 s | **1.91 s** | **2.60 s** | p50 ≤ 5 s, p95 ≤ 8 s |
| contact reachable at the joiner (information) | 11.48 s | 14.15 s | 5.88 s | 16.28 s | none |
| contact reachable at the inviter (information) | 10.90 s | 19.80 s | 4.61 s | 14.98 s | none |

  - The joiner learns the inviter's address at the lookup's first answer (about 0.25 s) instead of after an announce and a lookup run to its end (about 5 s).
  - "Reachable" (each side has the other as a network contact; information, no target) improved at p50 but still has a long tail (p95 15–16 s). Not traced yet; it is the step after first contact, which this change does not touch.
- **The no-mapping case and the floor** (same seed, runs and opening; a PC on both sides):

| 20 runs | knock p50 / p95 | joiner p50 / p95 | inviter p50 / p95 |
|---|---|---|---|
| both port-restricted (a hole punch), real DHT, before | 6.70 / 9.98 s | 9.04 / 11.24 s | 8.45 / 10.94 s |
| both port-restricted, real DHT, **after** | 4.89 / 7.14 s | **6.93 / 9.18 s** | 6.45 / 8.61 s |
| inviter reachable, **instant DHT**, after (the floor) | 0.29 / 0.64 s | 2.11 / 2.46 s | 1.60 / 2.12 s |

  - With the inviter reachable, the real DHT now costs about 0.3 s at the joiner's p50 against the instant DHT (2.45 against 2.11 s).
  - **With neither side reachable, first contact still misses** (joiner p50 6.93 s against 5 s, p95 9.18 s against 8 s; knock p50 4.89 s against 3 s).
    - The joiner punches at once, but the inviter learns the joiner's address only from the DHT: the joiner's announce (3.3 s median) and then the inviter's next knock poll (0–3 s, `KNOCK_POLL_FAST`) and its first answer.
    - Orch's route for this case: a punch request through the inviter's anchor, which the joiner reaches anyway to fetch the bundle, so no DHT is on that path. The latency test's world has no relays, so it cannot act there.
    - **Orch's decisions (2026-12-09):**
      - the anchor route is a wire change, written first as a design note for review;
      - next, profile the identity exchange (about 2 s after the knock on every path), measurement only;
      - drop a faster joiner announce. In `n0-mainline` the announce shares the joiner's own lookup and stores at its end, so at most about 0.5 s is to gain.
  - Old phones are not measured with the real DHT timing yet.

### 15.27 The DHT node cache of §3.1, built late (2026-12-09; implementor, asked by orch)

§3.1's node cache had not been built: every start bootstrapped the DHT from the public hosts. It was found while explaining the 6.2 s re-link of friend test Phase 2.

**Built as §3.1 says, with one addition:**
- Migration 5 adds `net_nodes`: `addr` is 6 bytes (IPv4 and port), and `seen_ms`. It holds at most 64 rows (`hp_net::dht::NODE_CACHE_MAX`).
- At start-up the engine reads the cache and passes it to the internet node (`NetConfig::cached_nodes`), which adds it to the bootstrap list with `extra_bootstrap`.
  - The public hosts stay in the list.
  - A node configured with no bootstrap at all (`bootstrap: Some([])`) gets no cached nodes either.
  - The invite link's nodes (§3.1 item 2) are still not built: invite links carry no DHT nodes.
- The node sends the routing table's nodes (`NetEvent::NodesCached`), and the engine replaces the table with them in one transaction.
  - It sends them every hour, as §3.1 says, **and also once at start-up, as soon as the bootstrap is done.** Without that, a session shorter than an hour (the friend test's, one minute) would never leave a warm cache.
- `NetEvent::Ready` now also reports `cached`, the number of cache entries the start was given.
- The addresses are public DHT nodes, never contacts. They are kept under SQLCipher like the rest of the main database. `NodeCache`'s `Debug` prints only the count, so no trace or `NetStage` event carries an address.
- Tests:
  - `hp-net` unit tests: the row encoding, and that only IPv4, unique, ≤ 64 nodes are cached;
  - `hp-netsim` `tests/node_cache.rs`: a full engine saves the routing table's nodes, and its next start is given them (`Ready { cached: 2 }`).
  - The simulator's DHT has no routing table; the `DhtApi::nodes` default is empty.

**Live, on the owner's PC** (two `hp-cli run --internet --no-discovery` pairs on this PC, the build before and after; the joiner of each restarted 6 times, alternating):

| | DHT bootstrap, median (range) | Link after the restart, median (range) |
|---|---|---|
| No cache (before) | 3.18 s (2.29–4.99) | 6.02 s (4.25–6.97) |
| With the cache (64 nodes) | 2.22 s (2.19–3.59) | 4.46 s (3.91–5.61) |

- The cache saves about 1 s of bootstrap and about 1.5 s of re-link. It does not reach the re-link target (p50 ≤ 1 s).
- **Where the remaining 4.5 s goes** (stage times of the same runs):
  1. About 0.15 s of engine start-up.
  2. About 2.2 s of bootstrap even with the cache. `n0-mainline`'s `bootstrapped()` waits for a complete `find_node` on the node's own (new) id, not for the first answer; §3.1 defines the bootstrap as done when the routing table is non-empty.
  3. 1.5–2.2 s for the presence lookup, which starts right after: the routing table is still thin then (the warm-table median of §13 is 268 ms).
  4. 1–2 ms for the dial (IPv6, both nodes on one PC).
- **Levers not built (for orch):**
  - Start lookups and dials when the routing table is non-empty, as §3.1 defines the bootstrap, instead of waiting for the full self-lookup.
  - At start-up, dial each contact's last known endpoint and `node_key` from the previous session, before any DHT step. The contact that did not restart still has the same key and address.

### 15.28 The identity exchange profiled, and lever 1: an invite punch through the inviter's anchor (2026-12-09; stand-in; design approved by orch, built: see "Built" at the end)

**Why.** After §15.26, first contact still misses when neither side is reachable: joiner p50 6.93 s, p95 9.18 s (20 runs, no relay). Two measurements say where the time goes.

**1. The identity exchange after the link (lever 4), profiled.** 8 traced runs of `latency_first_contact_timeline`, inviter reachable, instant DHT (the floor). Contact at A 0.99–2.03 s, at B 1.19–2.82 s. Building and processing are small: 41 identity bundles are built in about 30 ms, and a request is accepted in about 20 ms. The time is in four serial waits:
- **The identity bursts are sequential** (M1a C1 as built): B sends its identity only after A's ack, and A sends its own only after B's manifest verifies. Each burst takes 0.3–0.8 s.
- **The first own bundle on a new link waits** 0.16–0.45 s, about one round trip of hello, interest and summary.
- **The ack round trip:** 0.10–0.42 s.
- **Echoed duplicates:** in 6 of 8 runs, 12–14 bundles were sent straight back to the side they came from, and that side refused them as duplicates.

The options (4a–4d) and their constraints, including the owner's C1, are on issue #1 (stand-in, 2026-12-09). Together they would save perhaps 0.7–1.2 s at the joiner, which is not enough for the no-mapping case on its own.

**Decisions (2026-12-09):**
- **4a** (the inviter's manifest and prekey record with the ack): proposed, **refused by the owner**. M1a C1 stays as written.
- **4b** (the joiner binds the link and sends its identity before the ack): approved by orch, then **withdrawn by the stand-in** under the friend-side owner's rule that security comes first. It changes the order of link binding (authentication) for 0.1–0.4 s.
- **4c** (the request bundles with the hello): approved. Its gain is at most one one-way delay, and it needs `engine.rs` to mark the invite's link for the router, so it is deferred until `engine.rs` is free.
- **4d** (stop echoing bundles back): approved; orch's implementor identifies the router case.

**2. The anchors' path today, with a relay.** A new knob, `HP_SIM_RELAY=1`, in `latency_first_contact_through_a_single_use_invite` adds a public relay R, at which both sides anchor before the invite is created. 10 runs, no mapping on either side, real DHT timing:

| | knock / first link p50 / p95 | joiner p50 / p95 | inviter p50 / p95 |
|---|---|---|---|
| no relay (§15.26, 20 runs) | 4.89 / 7.14 s | 6.93 / 9.18 s | 6.45 / 8.61 s |
| relay R, both anchored | 5.79 / 11.55 s | 7.05 / 8.36 s | 5.79 / 6.61 s |

- The relay hardly helps. In a traced run where the contact came entirely through R (link only at 12.3 s), the four steps took:
  - the request: 2.7 s;
  - the ack: 2.3 s;
  - B's identity: 2.5 s;
  - A's identity: 1.5 s.
- **Each step through R waits for the relay's mix delay.** Every foreign bundle gets a random 0.2–2 s (`MIX_DELAY_MIN`, `MIX_DELAY_MAX`, HLD §17; the trace shows "not yet eligible"), and a step needs all of its 2–41 fragments, so it waits close to the maximum.
- The mix delay is the owner's privacy constant and is not touched here.
- **So the anchor should carry only the signal that opens a direct link,** not the exchange itself. The net channel is not mixed, as punch signalling (§4.5) already shows.

**Design (lever 1, single-use invites only).**
- **Wire** (`hp-wire`, a new net-channel message, so `NET_VERSION` 1 → 2, and golden vectors in the same commit):
  - `InvitePunch { invite_tag: [u8; 8], sealed: [u8; PUNCH_SEALED_LEN] }`, type `0x12`.
  - `sealed` has the plaintext of `PunchRequest` (`hp-net::punch`: up to 3 IPv4 candidates, the joiner's `node_key`, a 16 B nonce, a timestamp), sealed with XChaCha20-Poly1305 under `invite_punch_key = derive_key(INVITE_PUNCH, seed)`.
  - The new label is `hushpeer/v1/invite/punch`, derived with the other invite keys in `hp-identity`'s `InviteSecrets` (`punch_key`); `seed` is the invite link's seed. (The first draft said `hushpeer/v1/net/invite-punch`; changed for consistency with the other invite keys, same security.)
  - Only holders of the link can make one. The anchor sees `invite_tag`, which it already serves, and learns nothing else.
- **Joiner:**
  - Sends `InvitePunch` on every internet link where it sends `FetchBundle` (§15.4), in the same flight, and again with each `FetchInvites` round (every 2 s) until it has a link to the inviter, at most 5 times per link.
  - It needs only the seed, not the bundle, so the punch starts before the bundle has arrived.
  - Its candidates are those of a knock: its mapped port if any, and its reflexive address.
- **Anchor (relay role):**
  - If `invite_tag` is a reserved tag it serves (`CacheBundle`) and that client is connected, it sends the existing `PunchForward { observed, sealed }` down the client's registered link, with `observed` = the joiner's address as the anchor sees it.
  - Otherwise it drops the message without an answer: a prober learns no more than `FetchBundle` already tells it.
  - Rate limits (implementation constants, not HLD §17): per invite tag, a burst of 4, then 1 per second; per link, 1 per 2 s.
- **Inviter:**
  - A `PunchForward` that does not open under its address key is tried under the punch keys of its open single-use invites (a handful of AEAD opens), with the same ± `PUNCH_CLOCK_SKEW_S` timestamp check, and a nonce cache for that window.
  - If one opens, it punches `observed` and the candidates for `PUNCH_WINDOW` and accepts the joiner's Initial, exactly as for a knock announcer (the same code as `Internal::Knocked`).
  - **Hardening (stand-in, 2026-12-09, security first):** the inviter punches only `observed` and the candidates on the same IP as `observed`.
    - Otherwise a holder of the link could name a victim's address as a candidate and make the inviter send punch datagrams there for `PUNCH_WINDOW`, a small reflection.
    - The joiner's real candidates (its mapped port, its reflexive address) share its public IP, so nothing is lost. A carrier NAT that uses a different public address per destination is the rare exception, and the knock still covers it.
- **Reusable invites: never.** The inviter never punches or dials a requester before acceptance (§6.2, address privacy).
- **Privacy:**
  - The inviter learns the joiner's address, as it does from the knock's announce today.
  - The anchor learns nothing new: it already sees `FetchBundle` and the request bundles for that tag.
  - Sending on every internet link tells unrelated relays no more than `FetchBundle` on every link already does.
  - Without the seed, a forged `InvitePunch` costs the inviter one AEAD open per open invite, bounded by the anchor's rate limit.

**Expected:** the joiner reaches A's anchor about as fast as it fetches the bundle from it (an existing link, or one `IH_tag` lookup plus a dial). A punches about one anchor round trip later, so the link comes about 1–1.5 s after opening instead of 4.9 s. Contact follows about 2 s after the link (the identity exchange above), about 3–3.5 s at the joiner.
**Not covered:**
- no relay anywhere, as in an early network: the DHT path stays, and lever 4 helps there;
- reusable invites.

**Tests, with the build:**
- `latency_first_contact_through_a_single_use_invite` with `HP_SIM_RELAY=1`, no mapping, real DHT timing: targets p50 ≤ 5 s, p95 ≤ 8 s at both sides;
- an engine test: no mapping, one relay, the link made through the invite punch (`NetEvent::PunchedOnRequest` at A before any knock announcer);
- unit tests: a forged or replayed `InvitePunch` is dropped; a reusable invite's tag is never forwarded; the rate limits; the wire round trip and fuzz target.

**Questions for orch:**
1. A new message, or `PunchRequest` with a flag? I'd prefer a new message: the anchor's lookup is by tag, not by node key.
2. Should the joiner also send it on links it opens only to fetch the bundle (`IH_tag` / `IH_held` answers)? The design says yes.
3. Who builds it? It touches `hp-wire`, `hp-net` (anchor and client) and `hp-crypto` (label), not `hp-node`'s `engine.rs`.

**Built (2026-12-09, stand-in; orch: "Q3: you build it").** As designed, with these details:
- **Wire:** `NET_VERSION` 2, type `0x12`. Every net vector changed only in its version byte; `net_invite_punch.hex` is new, and the identity KAT has an `invite_punch_key` line per vector. The decoder's known-type range now ends at `0x12`.
- **Keys from the engine:** `NetCmd::SetInvitePunch { own, joins }` carries (invite tag, punch key) for open invites with `kind = 1` (single-use) and single-use joins not yet done. It is sent with `SetInviteKnocks` in `net_sync`, from the same sets. A reusable invite never has a punch key on either side, so the joiner never sends one and the inviter never acts on one.
- **Joiner (`send_invite_punches`):** sends on every internet link when it comes up (with `FetchBundle`), when a new join appears, and with each `FetchInvites` round. At most `INVITE_PUNCH_PER_LINK` (5) per link and invite, at least `INVITE_PUNCH_GAP_MS` (2 s) apart.
- **Anchor (`forward_invite_punch`):** forwards only if the tag is in its bundle cache with an unexpired hold, and that client is linked here and is not the sender. The forward is a `PunchForward` with the sender's address as seen here.
  - Rate limits: per link, a burst of 2, then 1 per 2 s, checked first so a prober's refused messages cost the tag nothing; then per tag, a burst of 4, then 1 per s.
  - The per-link limit allows a burst of 2, not the design's flat 1 per 2 s, so jitter on the joiner's 2 s rounds is not refused. The long-run rate is the same.
  - Otherwise the message is dropped without an answer (`InvitePunchForwarded { ok: false }`, a count only).
- **Inviter (`on_invite_punch`, `invite_punch_targets`):** only a `PunchForward` that arrives on one of its anchor links and does not open under its address key is tried under the open invites' punch keys. It is acted on only if it is in time (± `PUNCH_CLOCK_SKEW_S`) and not a replay.
  - The nonce cache keeps each nonce for 121 s and holds at most 1,024. When full, it fails closed.
  - Targets: `observed` and the candidates on its IP only.
  - The inviter punches for `PUNCH_WINDOW` and dials each target expecting the joiner's `node_key` from the sealed request, so a dial to a wrong address cannot link to another key. The knock path's dials still accept any key, as before.
- **Unchanged:** tier 3's `PunchForward` handling (punches all candidates, no nonce cache). The same two hardenings would fit there; they are proposed to orch separately, as security changes.
- **Tests:**
  - `hp-wire`: golden vector and round trip for `0x12`; unknown types now start at `0x13`.
  - `hp-identity`: the KAT, with `invite_punch_key`.
  - `hp-net` `punch.rs`: seal and open, with stale, early, tampered, wrong-key and cross-kind cases.
  - `hp-net` `node.rs` (`invite_punch_tests`): the inviter punches only the observed IP; forged, stale, early, replayed, IPv6-observed and no-open-invite punches are not acted on; a full nonce cache fails closed; the anchor's rate limits.
  - `hp-netsim/tests/invite_punch.rs`, both sides behind port-restricted NATs and anchored at R:
    - the punch links them through A's anchor;
    - the control, without it, does not link within 5 s, because A waits for its next poll;
    - an unknown tag is dropped at R;
    - a key A no longer holds is forwarded but not acted on.
- **Results** (`latency_first_contact_through_a_single_use_invite`, 10 runs, `HP_SIM_RELAY=1`, real DHT timing, both sides PCs behind port-restricted NATs).
  - The control is main (`e705ae5`), measured in the same session. Main has improved since the table above: most runs already link in about 0.5 s.

*Mark (2026-12-31): the rows with a slowed phone were measured with a model that was wrong in two ways: bursts of stamps that overlapped had the whole phone each, and a stamp's time went by how fast the test PC was at that moment. They can be off either way until they are run again (M4 §15.16, "One phone for all bursts").*

| 10 runs | first link p50 / p95 | contact at B p50 / p95 | contact at A p50 / p95 |
|---|---|---|---|
| main `e705ae5` | 0.53 / 10.75 s | 1.12 / **8.08** s | 1.01 / 5.84 s |
| with the invite punch | 0.44 / 0.57 s | 0.83 / 1.27 s | 0.72 / 1.16 s |
| two budget phones on `lte` (`HP_SIM_ACCESS=lte`, `HP_SIM_OLD_PHONE=4,6.4,10.1,32`), main `e705ae5` | 0.45 / 1.73 s | 1.58 / 2.80 s | 1.42 / 2.62 s |
| the same phones, `8cd9e88` (the punch, and orch's `6d51191`), 20 runs | 0.52 / 2.19 s | 2.25 / 3.17 s | 1.96 / 2.86 s |

  - The punch removes the tail. On main, 2 of 10 runs waited for the inviter's next poll (first link 2.63 s and 10.75 s). With the punch, every run linked in 0.32–0.57 s.
  - **Phones meet the targets.** The two phone rows are on different bases, so their median difference does not isolate the punch.
    - A first 10-run phone measurement, before the rebase onto `6d51191`, gave 3.28 / 14.18 s at B. Its 4 slow runs did not recur in 20 runs.
    - When the tail happens, it is B's own lookup. In the slowest traced run (link 4.41 s), A had punched at 0.06 s, but B's first invite lookup found nothing; its next poll found A, and B's dial took 68 ms.
    - A reply leg (the inviter's candidates sent back through the anchor, sealed) would remove that wait. It was **proposed, then refused by both owners (2026-12-10)**: the targets are met without it, and it would add a small reflection risk at the joiner.
  - **One dial loop per address (`needs_dial`, 2026-12-10):** the joiner resends its punch every 2 s, and each valid resend made the inviter start another dial loop to the same address. A traced run ended with three connections between A and B. The inviter now punches on every valid resend, but starts a dial loop toward an address only if none was started within `KNOCK_DIAL`.

### 15.29 Re-link levers (c) and (d), with security notes (2026-12-09; implementor, approved by orch under the owners' rule "security first")

**(c) Lookups start when the routing table is non-empty (§3.1's own definition).**
- The node no longer waits for `n0-mainline`'s `bootstrapped()`, a complete lookup of its own new id.
  - That lookup runs in the background (`Internal::Bootstrapped`).
  - The actor polls the routing table's size, through the new `DhtApi::table_size`, and goes on as soon as it is non-empty.
  - The simulator's DHT has no table, so its default waits for `bootstrapped`.
- `Ready { bootstrap_ms }` now measures the time to a non-empty table.
- The node cache (§15.27) is saved when the full lookup ends, so it holds a fuller table.
- **Security:**
  - Nothing is trusted on the strength of the routing table. Presence records are signed and sealed (§3.2), and every dial authenticates the peer's `node_key` in the QUIC handshake.
  - So the first nodes cannot impersonate a contact, read a record, or redirect a link to themselves.
  - What a hostile set of early nodes can do: withhold or delay answers for the first lookups. That is a denial of service, already possible against the public bootstrap hosts. The lookup retries on `PRESENCE_LOOKUP_RETRY`, and the full self-lookup keeps filling the table meanwhile.
  - They learn the blinded lookup key that any queried node learns anyway.
  - No security property is weakened.

**(d) Last known endpoints, dialed at start before any DHT step (§4.1 tier 1, P3).**
- **Recording:** when a direct link to a contact device comes up, the node reports its address and its authenticated `node_key` (`NetEvent::ContactEndpoint`). Relayed legs are never reported.
- **Storage:** the engine keeps the endpoint in migration 6's `contact_endpoint`, encrypted main DB only.
  - It keeps only endpoints of contacts.
  - At most 3 per device (the newest), at most 24 h old.
  - The table cascades from `contact`, so deleting or blocking a contact deletes its endpoints.
- **At start**, the node gets the endpoints (`NetConfig::last_endpoints`) and, before the DHT, dials each node key's addresses at once (`LINK_CONNECT_TIMEOUT` each).
  - A link is attached only if the peer proves exactly the stored `node_key`, and only the first per key. Every other connection is closed (`NameMismatch`, `Duplicate`).
  - `KnownEndpoint` and `ContactEndpoint` print nothing identifying in `Debug`, so endpoints never reach a trace or a stage event.
- **Security:**
  - The address is never trusted, only the key. Whoever holds a stale address cannot become the contact: it cannot prove the contact's node key.
  - What such a party gains: the handshake shows it this device's current address and its node key, which is new at every start, within 24 h of the last link. The contact already sees that address on every direct link.
  - A local attacker with the unlocked database learns the contacts' recent addresses. P3 bounds that: 3 per device, 24 h, encrypted at rest, deleted with the contact.
  - No other property changes.

**Tests:**
- `hp-node` `endpoints.rs` (2): the address encoding, and P3 end to end: contacts only, 3 newest, 24 h, deleted by a block.
- `hp-netsim/tests/relink.rs`: B, behind a NAT, keeps A's endpoint. After a restart it links through `LastKnown` within 0.3 s.
- The existing suites pass (see the report).

### 15.30 The simulator closer to phones on real networks (2026-12-09; stand-in, asked by the owner on the friend's side)

The owner on the friend's side asked for the sim to emulate real networks and real old phones. Everything here is in `hp-netsim`, opt-in, with the defaults unchanged. No HLD §17 constant changed, and nothing outside the sim and its tests.

**Access links per host** (`World::set_access(host, Option<Access>)`, `hp_netsim::{Access, Radio}`). `PathModel` draws a delay per pair of hosts and leaves out the last hop of each device. An access link adds it on top, for every IPv4 datagram the host sends or receives:
- an uplink and a downlink rate, each with its own tail-drop queue: a phone's uplink is the narrow one, and cellular queues are deep (bufferbloat);
- an extra one-way delay, drawn once per host, plus a per-packet jitter and a per-packet loss, each way;
- optionally a cellular **radio** (`Radio`):
  - After `idle_after_ms` without a packet either way, the radio is idle.
  - The next packet it sends waits for a promotion.
  - A packet to it waits for the next paging occasion and then the promotion.
  - Packets that come while a promotion runs wait for its end.

Profiles (`Access::named`). These are typical published figures, **not measured on a device yet**; they're to be replaced when a phone can be measured:

| Profile | One way (extra) | Jitter | Loss | Up / down | Queue | Radio |
|---|---|---|---|---|---|---|
| `wifi` (home broadband) | 2–8 ms | 4 ms | 0.2 % | 20 / 100 Mbit/s | 256 KiB | none |
| `lte` (a fair signal) | 15–35 ms | 12 ms | 0.5 % | 5 / 20 Mbit/s | 256 KiB | idle after 11.6 s, promotion 0.2–0.4 s, paging 1.28 s |
| `lte-weak` (weak signal, 3G-class) | 40–90 ms | 30 ms | 2 % | 0.8 / 2.5 Mbit/s | 128 KiB | idle after 5 s, promotion 1–2 s, paging 1.28 s |

Sources: the LTE promotion (about 260 ms) and inactivity timer (about 11.6 s) are from Huang et al., "A Close Examination of Performance and Power Characteristics of 4G LTE Networks" (MobiSys 2012). The 3G-class promotions (1.5–2 s) are from Qian et al. (MobiSys 2011). The 1.28 s paging cycle is the common default.

**The DHT on a phone.** The DHT's timing (§15.26) was measured from a PC on broadband. A host with an access link now adds to each timed operation:
- its own round trip per round of the operation (`World::dht_access`): twice its delay plus its mean jitter;
- and, if its radio is idle, the promotion first.

The rounds are assumed from the iterative lookup, not measured: 2 to the first answer, 6 to a lookup's end or a bootstrap, and 7 for a store.

**Latency-test knobs** (`tests/app.rs`; side `a` is the inviter, or the contact that stays; side `b` is the joiner, or the one that restarts):
- `HP_SIM_ACCESS` = a profile for both sides, or `a=PROFILE,b=PROFILE`. Relays never have one (a server in a data centre).
- `HP_SIM_INVITER_NAT` / `HP_SIM_JOINER_NAT` = `open` (a full cone, as through a port mapping) or `symmetric` (address-and-port-dependent mapping and filtering, as many carriers' NATs); unset, a port-restricted cone.
- The report line now names every knob in force.
- `HP_LATENCY_RUNS` also sets the number of restarts of `latency_relink_timeline` (4 if unset).
- `HP_SIM_DNS_MS` (added 2026-12-10, asked by orch) = the blocking DNS at node start, in ms as measured from a PC on broadband; default 0, none. See **DNS at start** below.

**DNS at start (2026-12-10).**
- **What production does:** `hp_net::node::start` builds the DHT first. `n0-mainline` 0.8.0's `Actor::new` resolves the four default bootstrap hosts with blocking `getaddrinfo`, one after another, so the node does not run (tier 1 included) until that ends.
- **What the sim did:** it called `start_with` at once, so it missed this.
- **The evidence:** friend test Phase 3 run 3 re-linked in 1.93 s, against 0.80–0.87 s in runs 1–2. The tier-1 dial took 15 ms in every run, but it started 0.9 s later in run 3, after slower DNS.
- **The model:** `SimNetFactory` binds the socket and starts the DHT's clock, then waits `HP_SIM_DNS_MS` before `start_with`.
  - `t0` is taken before the wait, so `bootstrap_ms` includes it, as in production.
  - The DHT's timing (`DhtTiming::REAL`) was measured from before `Dht::client()`, so it already includes DNS and is not delayed again.
  - A host with an access link adds its radio promotion and one round trip per host (`World::dht_access`).
- **Measured on a PC** (2026-12-10), for the four hosts:
  - 0.46–0.84 s through the resolver, without the local cache;
  - 0.6 s through `getaddrinfo` with a warm cache. The two hosts with only an A record cost about 270 ms each while their negative AAAA answer is not cached.
- **Re-link with it** (`latency_relink_to_a_known_contact`, 8 runs, measured DHT, cone NATs, no relay):

| | p50 | p95 |
|---|---|---|
| PCs, no DNS delay (as before) | 0.34 s | 0.53 s |
| PCs, `HP_SIM_DNS_MS=600` | 0.70 s | 0.88 s |
| budget phones on `lte` (`HP_SIM_OLD_PHONE=4,6.4,10.1,32`), `HP_SIM_DNS_MS=600` | **1.24 s** | 1.44 s |

- The real PC runs (0.80 / 0.87 / 1.93 / 1.15 s) sit at the second row's level or above.
- On phones, the DNS wait alone puts re-link over the 1 s p50 target.
- **The fix came with §15.35** (orch's implementor): a fresh node cache alone at bootstrap, so no DNS on the start path, and the contacts in `NetConfig` at start.
- **The sim follows it (2026-12-10, stand-in, asked by the implementor):**
  - The factory skips the wait for a `cached_only` start; only a start with the public hosts pays it.
  - The sim DHT has no routing table, so its `nodes()` gave nothing, and every simulated restart took the first-start path with the hosts. It now reports `NODE_CACHE_MAX` addresses from the benchmarking range 198.18.0.0/15 once bootstrapped, never dialed.
  - A restart then has a fresh cache, as a real device does: the friend's PC restarted with 64 cached nodes in Phase 3.
  - Tests that need another cache wrap the DHT (`node_cache.rs`, `cache_fallback.rs`).
- **Re-link after §15.35** (same test, `HP_SIM_DNS_MS=600`):

| | before (DNS at every start) | after (restart from the cache) |
|---|---|---|
| PCs | 0.70 / 0.88 s | **0.27 / 0.35 s** |
| budget phones on `lte` | 1.24 / 1.44 s | **0.34 / 0.55 s** |

**Tests:**
- `tests/paths.rs`: an uplink serialises at its rate, adds its delay and tail-drops beyond its queue; an idle radio promotes before it sends and stays up while busy; a packet to an idle radio waits for paging and promotion; the named profiles exist.
- `tests/dht_timing.rs`: an access link adds its round trips and its radio to the DHT, and a host without one keeps the measured timing.

**Results** (2026-12-09, `e7ffc31` plus this change, before the first-message fix `c16ef3f`, which changes no timing). All with the measured DHT (`HP_NETSIM_DHT=real`), the `internet` paths and 15 runs; A is the inviter, B the joiner. The phone CPU profiles are §15.16's: "budget 2022" `4,6.4,10.1,32` and "old low-end" `5,11.1,18.8,10`.

*Mark (2026-12-31): the rows with a slowed phone were measured with a model that was wrong in two ways: bursts of stamps that overlapped had the whole phone each, and a stamp's time went by how fast the test PC was at that moment. They can be off either way until they are run again (M4 §15.16, "One phone for all bursts").*

| Condition | knock p50 / p95 | contact at B p50 / p95 | contact at A p50 / p95 | targets |
|---|---|---|---|---|
| PC, broadband, A reachable (§15.26, for comparison) | 0.52 / 0.87 s | 2.45 / 3.59 s | 1.91 / 2.60 s | met |
| B a budget phone on `lte`, A a PC on `wifi`, A reachable | 0.77 / 1.42 s | 4.35 / 6.19 s | 3.60 / 5.63 s | met |
| B an old low-end phone on `lte-weak`, A as above | 1.08 / 1.66 s | **7.36 / 8.46 s** | **6.14** / 6.92 s | **missed** (B both, A p50) |
| B a budget phone on `lte` behind a carrier's symmetric NAT, A as above | 0.79 / 3.63 s | 4.62 / 7.50 s | 3.82 / 6.66 s | met, with little margin |
| Both budget phones on `lte`, both port-restricted (a hole punch) | **5.56** / 7.16 s | **9.85 / 11.16 s** | **8.83 / 10.63 s** | **missed** |
| PC, broadband, both port-restricted (§15.26, for comparison) | 4.89 / 7.14 s | 6.93 / 9.18 s | 6.45 / 8.61 s | missed |

| Re-link (8 runs, measured DHT) | p50 | p95 | target |
|---|---|---|---|
| B a budget phone on `lte` restarts, A a PC on `wifi` (both port-restricted, no relay) | **8.90 s** | **20.71 s** | p50 ≤ 1 s, p95 ≤ 3 s: **missed** |

Reading:
- A reachable inviter keeps first contact within the targets on a budget phone, and behind a carrier's symmetric NAT. The phone costs about 1.7–1.9 s at the median against a PC (CPU for the request's postage and the radio's round trips).
- An old phone on a weak signal misses by about 2.4 s at the median. The hole-punch case on phones misses by about 4.9 s, about 2.9 s worse than on a PC.

**The split, CPU against network** (8 runs each, same settings):

*Mark (2026-12-31): the rows with a slowed phone were measured with a model that was wrong in two ways: bursts of stamps that overlapped had the whole phone each, and a stamp's time went by how fast the test PC was at that moment. They can be off either way until they are run again (M4 §15.16, "One phone for all bursts").*

| B | contact at B p50 / p95 |
|---|---|
| budget phone on `lte` (above, 15 runs) | 4.35 / 6.19 s |
| old low-end phone on `wifi` | 6.15 / 9.43 s |
| budget phone on `lte-weak` | 6.12 / 8.23 s |
| old low-end phone on `lte-weak` (above, 15 runs) | 7.36 / 8.46 s |

The old CPU and the weak radio each cost about 1.8 s against the budget phone on LTE, and about 3.0 s together.

**The steps** (`latency_first_contact_timeline` with `HP_NODE_TRACE=1`, medians of 8 runs, seconds from B opening the link):

*Mark (2026-12-31): the rows with a slowed phone were measured with a model that was wrong in two ways: bursts of stamps that overlapped had the whole phone each, and a stamp's time went by how fast the test PC was at that moment. They can be off either way until they are run again (M4 §15.16, "One phone for all bursts").*

| Step | budget, `lte` | old, `lte-weak` |
|---|---|---|
| open → punch → dialed → the invite bundle | 1.2 | 1.8 |
| B mints and sends the 13 request fragments (22-bit postage each) | 1.5 | 2.5 |
| A's ack → B | 0.2 | 0.25 |
| B's identity (42 bundles) → A | 0.7 | 1.3 |
| A's identity (41 bundles) → B | 0.8 | 1.0 |

- The minting is the postage's work (the anti-spam rule). It's already minted with every core and sent fragment by fragment (§15.16); it stays.
- The identity transfers are bytes on a slow link. The router sent one 480 B bundle per 1024 B M frame, although HLD §5 says an M frame carries two. Pairing them is approved by orch (2026-12-09) and is measured before its push (§15.32, with that commit).
- B refuses 13 echoed duplicates in every run (lever 4d, orch's implementor).

**Re-link on the phone** (`latency_relink_to_a_known_contact`, 8 runs, measured DHT, both port-restricted, no relay):

| | p50 | p95 |
|---|---|---|
| PC, broadband | 6.97 s | 11.20 s |
| B a budget phone on `lte`, A a PC on `wifi` (above) | 8.90 s | 20.71 s |

The trace (`latency_relink_timeline`, 10 restarts with `HP_LATENCY_RUNS=10`) shows:
- **In every restart, B links by its own knock dial right after its own presence lookup of A completes.** Re-link ≈ B's bootstrap (2.9–4.1 s) + B's lookup of A (2.0–9.5 s) + the dial (about 0.2 s).
- **The 20.2 s restart:** B's first lookup of A ended "found: false" after 8.96 s (the 7.5 % miss of §15.26). The next one started about 5 s later and found A in 1.9 s.
- **A's dials are lost:** A finds B's new presence in 1.6–1.8 s and knock-dials B. B accepts (at 3.5–4.7 s in 5 of 10 restarts), but every such link goes down in the same millisecond.
- **Leads, given to orch's implementor** (this trace predates its (c)/(d), §15.29):
  1. Find why B drops A's dial. B may not yet know A's `node_key`; if so, B keeps each contact's last verified `node_key` across a restart, still authenticated as now.
  2. Retry a missed lookup at once, or hedge a second lookup past the measured p95.

**Not modelled:**
- the phone's OS: background limits, Doze, a frozen app;
- network changes (Wi-Fi to cellular);
- IPv6 paths (the IPv6 world has no path model);
- slow storage: the engine thread's slowdown scales this PC's fast disk, not an old phone's eMMC.

### 15.31 The dropped incoming link after a restart; lever (e) and an immediate retry (2026-12-09; implementor; decisions by orch and the owner)

**The cause** of the friend's phone trace (a restarted B accepts the contact's links, and each goes down in the same millisecond):
- B restarts, so A's link to B goes down. `NetCmd::LinkDown` starts a new race round at once with the node key A already has, B's *old* key.
- A's knock reaches the new B through the same NAT mapping, and B accepts.
- A's `knock_connect` expects the old key, sees another, and closes the connection (`NameMismatch`). It does this every 500 ms for 35 s, until a lookup gives A B's new record.
- Reproduced in the sim on `main` before (d): real DHT timing, slow paths, the old-phone CPU model on B. B's accepts came before it had even published its new presence.
- A's close is correct and stays: a link to an unexpected key is never kept.

**Lever (e), approved by orch** (`hp-net` `node.rs`):
- When a knock or direct dial reaches the address but the peer proves another key, the contact device has restarted (`Internal::KeyMismatch`).
- The knock loop stops at once.
- The device's presence is looked up again at once (`next_lookup_ms = now`, the miss count reset), at most once per device per `REKEY_LOOKUP_EVERY_MS` (10 s). So whoever holds the old address cannot trigger lookups on demand.
- **Security:** the mismatched link stays closed. The only effect is one more DHT lookup, rate-limited.

**An immediate retry after a missed lookup (owner decision, 2026-12-09):**
- A presence lookup that found nothing is retried once at once.
- Then `PRESENCE_LOOKUP_RETRY` (5, 10, 20 s) applies unchanged. HLD §17's note is updated.
- A lookup misses about 7.5 % of the time on the real DHT (§15.26). In the friend's trace, the next lookup started about 5 s after a miss.
- **Security:** one more lookup, nothing else.

**Tests:** `hp-net` `relink_tests`: the retry happens once, only after a miss and only while unlinked; the mismatch lookup is limited to once per 10 s.

**Sim, slow-B condition** (`latency_relink_timeline`, `HP_NETSIM_DHT=real`, paths 150–300 ms with 2 % loss, old-phone CPU on B), B's first link after each restart:
- `main` before (d): 4.8–20.3 s over 12 restarts.
- With (c), (d) and (e): 0.43–0.90 s over 4 restarts.
- Most of the gain is (d). (e) matters when the restarting side has no endpoint from the last 24 h.

**Addendum: tier 1 was not counted after a restart; two fixes (2026-12-09; implementor, for orch's gate):**
- **What happened.** Under the phone profile of §15.30, tier 1 linked about 0.2 s after every restart (`Dialed { tier: LastKnown, ok: true }`). But the contact was reported linked (`ContactLinked`) only after the restarted device's own presence lookup, 5–10 s later: until then the actor did not know the contact's node key, so it could not match the link to the contact.
- **Fix 1:**
  - A contact device starts with the node key of its newest last known endpoint (`KnownEndpoint` now names the account and device).
  - If a link with that key is already up, the device is linked at once.
  - A stale key is replaced by the next lookup, as before.
- **Fix 2:** the actor's start-up wait (a non-empty routing table, then the reflexive address and the relay identity) is a branch of its main loop.
  - Commands, such as the contact list and links already up, are handled from the first moment.
  - The timers and the DHT lookups wait for start-up (`started`); the contacts that arrived meanwhile are looked up then.
- **Security:** the stored key is a hint used to match a link to a contact. Every link is still authenticated by the QUIC handshake against that key, and nothing is accepted that was not before. The key comes from a link the contact authenticated in the last 24 h (P3).
- **Phone profile `lte`** (B a budget phone on `lte` restarts, A a PC on `wifi`, measured DHT, 8 runs, this PC):

  | | Re-link p50 / p95 |
  |---|---|
  | before (`c16ef3f` with the phone sim) | 7.95 / 15.04 s |
  | `d58fb47` | 7.71 / 20.48 s |
  | with both fixes | 0.48 / 1.14 s (targets ≤ 1 / 3 s: met) |

  The absolute numbers depend on the machine, since the phone CPU model is a slowdown relative to it.

### 15.32 Two bundles per M frame (2026-12-09; stand-in, approved by orch)

HLD §5 (link framing): "An M frame carries two bundles". The wire has `Frame::Bundles(a, Some(b))`, with the golden vector `frame_m_two_bundles`. The receiver reads both (`Router::on_frame`), and the engine's pacer counts tokens per bundle. But `Router::pull` always sent `Frame::Bundles(b, None)`: one 480 B bundle per 1024 B M frame, so a burst of bundles took twice the frames it needed. On a phone's weak uplink, the identity exchange (42 and 41 bundles, §15.29) spent about 1 s each way.

**Change (`hp-route` `router.rs`):**
- On an M link, `pull` puts a bundle that is ready alongside the next one in the same frame. S links (Bluetooth) keep one bundle per frame.
- **A bundle never waits for a partner beyond its pull.** If no second bundle comes in that pull, it goes alone at the end.
- **The order of everything sent is unchanged.** A bundle waiting for a partner goes out alone before any route message, and before a gateway's announcement of the next bundle. Pairing only merges two bundles that would have been adjacent frames, so a route message is never put behind a bundle that came after it.
- Each bundle still takes one of the peer's tokens. Every per-bundle decision (the case, the deferred delete, holds, the `Transfer` event) runs per bundle as before.
- `send_bundle` returns the bundle to frame instead of the frame. `push_bundles` encodes one or two bundles: bundles have a fixed size and two fit an M frame, so the encoding does not fail; if it did, each bundle would go alone.

**Security note:**
- No wire change and no version bump.
- Frames stay 1024 B, padded and sealed: an observer sees the same frames, only fewer of them for the same data.
- What each bundle carries, and every rule applied to it, are unchanged.
- This brings the code in line with the HLD; the HLD does not change.

**Tests (`hp-route/tests/router.rs`):**
- `an_m_frame_carries_two_bundles_and_a_lone_one_goes_alone`: three bundles for B go in two M frames (a pair, and one alone), or in three S frames. Each is sent once, and B's session gets all three. Every frame, with one bundle or two, has the same padded length.
- `a_paired_frame_takes_a_token_per_bundle_at_the_receiver`: 40 frames of two bundles at once against the 64-token bucket: 16 refused.
- `pairing_keeps_each_announcement_before_its_bundle`: with an online neighbour, every `GatewayIds` announcement goes before the frame of the bundle it names.

**Results** (the sim, 15 runs per condition, measured DHT, `internet` paths, A a PC on `wifi` and reachable, B the joiner; before and after on the same code, `c16ef3f` plus §15.30; seconds, p50 / p95):

*Mark (2026-12-31): the rows with a slowed phone were measured with a model that was wrong in two ways: bursts of stamps that overlapped had the whole phone each, and a stamp's time went by how fast the test PC was at that moment. They can be off either way until they are run again (M4 §15.16, "One phone for all bursts").*

| Condition | contact at B, before → after | contact at A, before → after | knock (not affected) |
|---|---|---|---|
| B a budget phone on `lte` | 4.33 / 6.74 → **3.87 / 6.41** | 3.66 / 4.83 → 3.47 / 6.06 | 0.75 / 1.25 and 0.78 / 2.99 |
| B an old low-end phone on `lte-weak` | 7.57 / 9.18 → **6.42 / 7.61** | 6.63 / 7.98 → **5.91 / 6.87** | 1.11 / 1.68 and 1.10 / 1.71 |

- On the weak link the joiner gains 1.15 s at the median and 1.57 s at the p95; its p95 now meets the 8 s target. Its median (6.42 s) and the inviter's (5.91 s) still miss 5 s.
- On LTE the joiner gains 0.46 s at the median.
- The inviter's p95 on LTE rose (4.83 → 6.06 s), together with two slow knocks in the after run (up to 3.12 s). The knock comes before any bundle is sent, so it isn't pairing's doing; it is the run-to-run spread at n = 15.
- The full `hp-netsim` suite passes with the change (acceptance 8/8), as do `hp-route` (39), `hp-node` and `hp-sim`; `hp-route` clippy is clean.

### 15.33 4d: own bundles sent twice in a first contact, a summary race (2026-12-10; implementor, approved by orch)

**What the friend's traces showed** (§15.28): in 6 of 8 first contacts, 12–14 bundles went to one side twice, and it refused the second copies as duplicates.

**The cause**, from temporary diagnostics in the router (removed; 8 traced first contacts, inviter reachable, 101 refusals):
- The duplicates are not an echo across two links: each copy came back on the link it first arrived on.
- The inviter A sends its own bundles to the joiner B by case D and marks them "sent since summary".
- B's next summary, built in answer to A's new interest before those bundles reached B, arrives at A. The summary handler cleared every mark, the summary did not list the bundles, and A offered them again.
- The first guess (an echo over the second of two crossing links, because `from_here` compares links rather than peers) was wrong; that check never fired.

**The fix** (`hp-route`):
- When a summary arrives, a bundle sent on that link less than `m4_summary_race_ms` (2 s, a `RouteParams` value pinned in `production_values`) ago keeps its mark if the summary does not list it: the peer built that summary before the bundle reached it.
- Such a bundle is offered again only if a later summary also lacks it, or when its mark expires (h).
- A bundle the summary lists, or one sent earlier, is decided again at once, as before.
- 2 s is a fixed bound for one round trip, since the router has no measure of a link's round trip.

**Security:** none weakened. It only removes duplicate sends. A bundle the peer really lost (a link that drops) still goes again: a link that goes down requeues its bundles, and otherwise the mark expires after 5 s (h).

**Tests:**
- `hp-route` `tests/echo.rs`: a bundle in flight when the peer's summary was built is not sent twice. It failed before the fix and passes after.
- `production_values` pins the 2 s.

**Measured:**
- `latency_first_contact_timeline`, 8 runs, inviter reachable: duplicate refusals went from 101 to 0.
- A1 is re-run in the gate (see the report).

### 15.34 An inbound link matched to its contact by the session-authenticated link binding (2026-12-10; implementor, approved by orch)

**Why.** In friend test Phase 3 (both runs), the owner counted the friend as linked about 15 s after accepting the friend's link (15.9 s and 15.2 s). It waited for its own presence lookup of the friend, which took several tries. The link carried messages from the start, but until then:
- the owner's race kept dialing the friend (4 failed dials in run 1);
- it had no last known endpoint for the friend.

**What changed:**
- `hp-node`: when a link binding (§15.15) newly binds a link inside the session with a contact, the engine tells the internet node: `NetCmd::ContactBound { link, account, device_id }`.
  - The device is the sender's device from the session's own message graph.
  - The binding check is unchanged and now a pure function, `binding_link`.
- `hp-net`:
  - the internet node keeps such a binding while its link is up (`bound_links`);
  - the device is linked at once, with the link's node key, either when it is a contact device here or as soon as it becomes one (`set_contacts`, for a first contact, where the binding verifies before the manifest makes the device a contact device);
  - nothing changes for a device that is already linked.

**Security** (orch's condition: matched only when the binding verifies under an existing session with that contact; nothing unauthenticated, no new trust):
- A binding counts only if both hold:
  - its value is the other end's, derived by this device from that link's secret (compared in constant time; since 2026-12-23 never this device's own value, §15.15), which only the link's two ends hold;
  - it arrived in a message the session with that contact decrypted, whose sender and device come from the session's own graph.
- These are the checks §15.15 already used to send bundles without postage; this adds no new trust.
- A forged or unknown value matches no link, a value presented under the other kind matches nothing, and a binding for a device that is not a contact device here, or on a link that is down, is ignored.
- The node key used is the link's own, authenticated by its handshake.
- Nothing here is taken from the network unauthenticated.

**Tests:**
- `hp-node` `binding_tests`: a forged or unknown value, a value presented under the other kind, or this end's own value matches no link.
- `hp-net` `relink_tests`: a binding for an unknown device, another device of the contact, or a link that is down matches nothing.

**Measured** (the Phase 3 harness, both roles on one PC, 10 messages): the owner's contact linked **0.11 s** after accepting the link, before its first presence lookup had found the friend (26.3 s). Without the change it waited for that lookup: 1.7–2.9 s on one PC, and about 15 s in both real runs.

### 15.35 Tier 1 at the very start: no DNS on the start path, contacts at start, re-sent bindings refused (2026-12-10; implementor, approved by orch)

**Why** (friend test Phase 3 runs 3 and 4):
- **Run 3:** re-link took 1.93 s, although the tier-1 dial itself took 15 ms. It started only at 1.68 s, because `n0-mainline`'s `Dht::builder().build()` resolves the public bootstrap hosts with blocking `getaddrinfo`, one after another (0.6–1.5 s), and the internet node is built on the DHT's socket: QUIC shares it, so that the knock's punch datagrams open the QUIC port.
- **Run 4:** re-link took 1.15 s, with the dial done at 0.90 s. The contact counted only once `SetContacts` arrived through the engine's `NetReady`, about 0.25 s later.

**What changed:**
1. **No DNS on the start path when the node cache is fresh** (orch's option A; no vendored patch).
   - The engine sets `NetConfig::cached_only` when the cache holds at least `NODE_CACHE_ONLY_MIN` (16) nodes saved less than `NODE_CACHE_FRESH_MS` (24 h) ago.
   - The DHT then bootstraps from those IP literals alone (`bootstrap`, not `extra_bootstrap`), so `build` resolves no hostname and tier 1 dials at once.
   - Otherwise the public hosts are used as before.
2. **Fallback within the session.** If the routing table is still empty `NODE_CACHE_FALLBACK` (20 s) after a start from the cache alone, the node reports `NetEvent::CacheStale`. The engine then:
   - ages the cache (`seen_ms` = 0), so the next start uses the hosts;
   - restarts the internet node once with the public hosts (`start_net(links, true)`).
   Tier 1 dials the contacts again, so their links come back. A dead cache costs at most 20 s of DHT, not the session.
3. **The contact devices at start** (`NetConfig::contacts`, the same list as `SetContacts`): a tier-1 link is matched to its contact as soon as it is up.
4. **A link binding counts only from the session's own peer device** (the friend's review of §15.34).
   - A C6 re-send names its device in `orig_device`, a claim any device of the same account can set. So a sibling device could have bound its own link to another device of the account: that device would be marked linked with the wrong key, and the wrong endpoint stored for it.
   - `hp-session`'s `Event::Msg` now says whether the content came inline from the session's own peer device (`direct`): not a re-send, and not reassembled from a pointer (a binding is small and always inline).
   - The engine ignores a binding that is not direct.

**The trade-off:**
- With a fresh but entirely dead cache (for example after a long time on another network), the DHT is unusable for up to 20 s of that session; tier 1 and links already up are not affected.
- In exchange, a normal restart no longer waits 0.6–1.5 s for DNS.
- The 24 h and 16-node guards keep the case rare. The fallback bounds it, and the aged cache keeps it from recurring at the next start.

**Security:**
- 1–3 change no trust. The same nodes and hosts are used, only at another moment, and tier 1 still keeps a link only if the peer proves the stored node key in the handshake.
- The contact devices passed at start are the same data `SetContacts` passes, only earlier.
- 4 removes trust: a device ID that only the account vouches for no longer binds a link.

**Tests:**
- `hp-session` `behaviour`: a re-sent message is not direct, so its link binding binds nothing.
- `hp-netsim` `tests/cache_fallback.rs`: a fresh cache of 16 nodes is used alone, the routing table stays empty (dead nodes), and after 20 s the cache is reported stale and the node restarts exactly once with the hosts.

**Measured** (two local owner/friend pairs, `hp-cli friend-test`, real DHT, this PC; the friend's restart used the cache alone, 64 nodes):

| | re-link | tier-1 dial done | DHT ready |
|---|---|---|---|
| Five earlier local pairs, before §15.35 | 1.84–2.79 s | at the re-link | 0.42–0.55 s |
| Pair 1 | **0.38 s** | 0.13 s | 0.21 s |
| Pair 2 | **0.39 s** | 0.14 s | 0.22 s |

**The remaining 0.25 s is not the contact list but `hp-link`'s `CROSS_HOLD`.** A trace (temporary, since removed) showed:
- the contact list was in place, and the net handle was set, before the link came up;
- the link manager reported the dialed link 250 ms after `attach`.

The cause: an internet link dialed by the higher instance of the pair is held for `CROSS_HOLD` (250 ms, M3's crossing-dial rule) before it is reported. Which side is higher follows from the node keys, which change at every start, so about half the re-links pay it (both pairs here did, and most likely run 4's 0.25 s gap too). Item 3 above is kept (same data, earlier) but does not remove that gap.

**Known and kept deliberately (orch, 2026-12-10):** about half of all re-links include 0.25 s of `CROSS_HOLD`. The hold protects M3's single-link invariant (one link per pair, no replacement after crossing dials), and the re-link (0.38 s live) is well under its 1 s target, so the hold stays as it is.
