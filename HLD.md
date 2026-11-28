# Hushpeer — High-Level Design (HLD)

Status: planning baseline, v1.0 (2026-11-28). Audience: the implementing agent and human reviewers.
Scope: everything below the UI. The existing GPUI crates (`hushpeer-ui`, `hushpeer-desktop`, `hushpeer-mobile`) are untouched by this design except for one integration seam (§15).

Normative words: **MUST**, **MUST NOT**, **SHOULD** are requirements on the implementation. All constants are initial values, collected in §17, and live in one file (`hp-wire/src/consts.rs`).

---

## 1. What is being built

A messenger (1:1 and group text, images, video, voice notes, voice/video calls) for Android, iOS, Windows, Linux and macOS, written in Rust, that operates **with no infrastructure operated by us**: no account server, no relay, no TURN, no push server. Devices form one logical mesh across every link they have (Bluetooth LE, Wi-Fi Aware, same-LAN Wi-Fi, direct internet, Tor). Everything on the wire and at rest is protected with hybrid post-quantum cryptography. Where traffic volume allows it, the mesh behaves as a mixnet.

### 1.1 Decisions made by the product owner (final)

| # | Decision | Choice |
|---|---|---|
| D1 | Internet rendezvous | Public BitTorrent Mainline DHT + hole-punch / UPnP / IPv6. Tor only as a bridge when no direct or peer-relayed path exists. A device with no internet uses any nearby device (Bluetooth, Wi-Fi Aware, same Wi-Fi) as a relay. |
| D2 | Account recovery | All three, each optional: QR device-to-device transfer; 24-word phrase; approval by trusted contacts. |
| D3 | Multi-device | Full multi-device in version 1. |
| D4 | Group size | Up to 250 members. |
| D5 | Offline delivery | Any mesh device carries sealed packets within a budget **and** the recipient's contacts act as mailboxes, with several mailboxes per recipient for redundancy. No personal always-on mailbox device. |
| D6 | Mixnet level | Adaptive: 3 onion hops + small random delays for messages and media; dummy traffic only on unmetered power/network; calls bypass delays; Bluetooth mesh uses sealed fixed-size packets re-encrypted per hop, no extra hops. |
| D7 | Networking core | Own routing/mixnet core on proven parts (QUIC, Mainline DHT crate, Arti, native radio shims). Not iroh, libp2p or Veilid. |
| D8 | Media on slow links | Hybrid: preview first, then keep improving quality over the slow mesh when that is predicted to finish in reasonable time, and complete over a fast path when one appears. New coded-transfer scheme combining compression layers (§11). |

### 1.2 Requirements that cannot be met exactly as stated

These are physical or platform limits, not design choices. The design gets as close as possible; none requires a server of ours.

1. **"No vulnerabilities or loopholes" cannot be guaranteed by design.** The design uses formally analysed constructions and verified primitive implementations, and §16 mandates fuzzing, property tests and an external audit before release. The custom parts (§7, §8, §11) have had no third-party review.
2. **Bootstrapping uses other people's infrastructure once.** First contact with the Mainline DHT needs a public bootstrap node, and Tor needs its directory authorities. Mitigation: after first run the node caches its routing table; invite links and nearby peers also supply DHT nodes, so a device that joins through a contact never touches a public bootstrap host.
3. **iOS cannot receive over the internet while the app is suspended.** Waking a suspended iOS app from the network requires Apple Push, which requires a server. On iOS, background delivery is limited to Bluetooth (CoreBluetooth background mode) and opportunistic background refresh; messages otherwise arrive when the app is opened (from mailboxes, typically within seconds). Android uses a foreground service and is reachable continuously.
4. **A mixnet protects only when there is enough traffic to mix.** With arrival rate λ and mean per-hop delay d, a Poisson mix holds λ·d messages on average. A 20-device neighbourhood sending one message every two minutes with d = 5 s holds 0.8 messages: no anonymity. Hence D6: mixing is used on the internet overlay with cover traffic, not on sparse radio meshes.
5. **Sybil resistance without any authority is an open research problem.** An adversary can run many relays. Mitigations are in §9.4; the residual risk is stated in §14.
6. **Calls cannot be both low-latency and mixed.** Calls get onion routing without delays at most.

---

## 2. Evidence base

### 2.1 Measurements made for this design

All test code is in the session scratch directory, not in the repo; M0 re-creates the relevant ones as `hp-bench`.

**T1. Crypto cost** (RustCrypto `ml-kem` 0.3.4, `ml-dsa` 0.1.2, `x25519-dalek` 3.0, `chacha20poly1305` 0.11; single core, release).

| Operation | Desktop x86-64 | Galaxy S25 Ultra, big core | S25 Ultra, pinned to cores 0–1 |
|---|---|---|---|
| X25519 DH | 28 µs | 26 µs | 53 µs |
| ML-KEM-768 keygen / encaps / decaps | 41 / 41 / 56 µs | 26 / 26 / 35 µs | 58 / 60 / 82 µs |
| Ed25519 sign / verify | 11 / 21 µs | 9 / 21 µs | 17 / 48 µs |
| ML-DSA-65 sign / verify | 952 / 60 µs | 443 / 49 µs | 425 / 105 µs |
| ChaCha20-Poly1305, 1200 B | 1.9 µs | 1.5 µs | 2.7 µs |
| Full hybrid handshake, both sides | 0.31 ms | 0.25 ms | — |

Sizes: ML-KEM-768 encapsulation key 1184 B, ciphertext 1088 B; ML-DSA-65 public key 1952 B, signature 3309 B.

Conclusions: (a) CPU is never the bottleneck, including on phone efficiency cores. (b) **Bytes are the bottleneck**: a stateless post-quantum onion layer costs 1120 B per hop, 3360 B for three hops, against a 512 B Bluetooth frame. Therefore PQ key agreement happens once per link/circuit/session and per-packet work is symmetric only. (c) Hybrid signatures (3373 B) are used only on rare, long-lived objects, never per message.

**T2. Delay-tolerant routing simulation** (200 devices, 8 communities on 2×2 km, 30 m radio range, community-biased random waypoint, 12 h, 400 messages, 3 seeds). "hush" is the scheme in §8.

| Scenario | Protocol | Delivered | Median delay | Transmissions / message |
|---|---|---|---|---|
| Recipient usually nearby, 0% online | sender-only | 84.0% | 109 min | 0.8 |
| | spray-and-wait (8 copies) | 98.1% | 40 min | 7.3 |
| | hush | 99.9% | 40 min | 19.3 |
| | epidemic flooding | 100% | 23 min | 69.7 |
| Recipient in another community, 0% online | sender-only | 24.3% | 222 min | 0.2 |
| | spray-and-wait | 71.6% | 141 min | 7.6 |
| | PRoPHET (needs cleartext recipient IDs) | 100% | 55 min | 91.3 |
| | **hush** | **98.7%** | 114 min | **40.6** |
| | epidemic flooding | 100% | 39 min | 111.2 |
| Same, 30% of devices online | spray-and-wait | 79.6% | 55 min | 6.4 |
| | **hush** | **99.6%** | 34 min | 20.3 |
| | epidemic flooding | 100% | 6 min | 92.6 |

Conclusions: plain spray-and-wait is sufficient when people are close; it fails across communities. Contact mailboxes plus blinded-tag steering recover almost all of the gap to flooding at about a third of its cost and without exposing recipient identity. It is slower than PRoPHET; that is the price of not publishing encounter histories. The model is simplified (static online set, ideal radios, no buffer limits), so use the numbers as relative comparisons. `hp-sim` (M2) MUST reproduce this ordering.

**T3. Multi-carrier file delivery** (file split into K pieces, each carrier holds C pieces, carriers arrive at random).

| K, C | Uncoded, random pieces | Uncoded, round-robin | Fountain-coded |
|---|---|---|---|
| 512, 32 | 104 carriers (6.5× bytes) | 48 (3.0×) | 17 (1.06×) |
| 2048, 64 | 254 carriers (7.9×) | 106 (3.3×) | 33 (1.03×) |

**T4. RaptorQ cost** (`raptorq` 2.0.2, decoding from repair symbols only): 256 KiB with 480 B symbols decodes in 1.0 ms on desktop and 6.0 ms on the phone (44 MB/s); 1 MiB with 1152 B symbols in 9.8 ms on the phone. Decoding succeeded with K to K+1 symbols.

**T5. Mainline DHT, live network, from behind a home NAT** (`mainline` 8.0.1): estimated 7.1 million nodes; cold bootstrap 3.3–3.9 s; publishing a 900 B signed mutable item 4.6–4.9 s; lookup, time to first valid result, 0.18–0.30 s; 33 replicas answered. The node correctly reported itself as firewalled and learned its public address from the DHT.

**T6. Tor via Arti** (`arti-client` 0.48, desktop): cold bootstrap 8.5 s with an empty cache; first onion-service connection 3.7 s, later ones 0.4–0.6 s; request round trip over the 6-hop rendezvous circuit 236–248 ms typical with spikes to 550–740 ms. The target was a well-provisioned public onion service; a phone-hosted one will be no better.

**T7. Device capabilities** (Galaxy S25 Ultra, Android 17): Bluetooth LE, Wi-Fi Aware (8 data-path sessions, 1 data interface, pairing supported, 6 GHz), Wi-Fi Direct, UWB, NFC, global IPv6 addresses present on Wi-Fi.

### 2.2 Findings from the literature and ecosystem

- **Post-quantum ratchets.** Signal shipped the Triple Ratchet (Double Ratchet + Sparse Post-Quantum Ratchet, "SPQR") in October 2025; the ML-KEM Braid specification is public and the design was formally analysed with Cryspen. PQXDH alone gives no post-quantum post-compromise security. Apple PQ3 rekeys with ML-KEM only rarely because of key size. A USENIX Security 2025 paper shows no ratchet is optimal under all messaging patterns and bandwidth limits.
- **Group key agreement.** MLS/TreeKEM assumes a server that orders commits. Decentralised variants (DCGKA, CCS 2021; DeCAF; BeeKEM, ePrint 2026/1434) exist but have no audited Rust implementation. MLS PQ ciphersuites are still an IETF draft (rev. 06, July 2026) and give PQ confidentiality only.
- **Mixnets.** Loopix-style Poisson mixing with cover traffic is the deployed state of the art (Nym: about 50 ms per hop, 500–800 ms end to end). Outfox and Katzenpost/Echomix add post-quantum KEMs to the packet format. All assume a known relay set and enough traffic.
- **NAT traversal.** A 2025 large-scale measurement found about 70% hole-punch success once coordination succeeds; QUIC punching completes in 2–2.5 round trips. Every deployed system coordinates through a server or relay; no deployed system uses a DHT or Tor for coordination.
- **Existing serverless messengers.** Briar: Bluetooth/Wi-Fi/Tor, contact-only sync, no multi-hop relaying by strangers, no PQ, no calls. Berty: BLE + IPFS. Cwtch: Tor only. Bitchat (2025): BLE flood mesh; Trail of Bits and others found real identity and parsing flaws in its first release. Reticulum: transport-agnostic routing with announces, cleartext destination hashes. Veilid: DHT + private routes, no offline mesh. None combines offline multi-hop DTN, an internet overlay, post-quantum ratchets and calls.
- **Radios.** BLE L2CAP channels reach roughly 0.6–1.2 Mbit/s on Android at 2M PHY and about half on iOS; apps cannot set connection parameters on iOS. iOS 26 added Wi-Fi Aware, but iOS↔Android interoperability is reported as unreliable in Apple developer forums. Windows does not expose BLE L2CAP channels to apps.
- **Libraries.** iroh 1.0 is stable but relay-centric and its custom-transport API is unstable. Arti supports hosting onion services, with vanguards; running one on a phone keeps circuits open continuously and costs battery.

---

## 3. Architecture overview

```
┌──────────────────────────────────────────────────────────────────────────┐
│ UI (existing GPUI crates)                                                │
└───────────────▲──────────────────────────────────────────────────────────┘
                │ hp-api: Command enum in, Event stream out (§15)
┌───────────────┴──────────────────────────────────────────────────────────┐
│ hp-node   runtime, policy engine (power / metered / privacy), scheduler   │
├──────────────┬───────────────┬───────────────┬───────────────────────────┤
│ hp-call      │ hp-media      │ hp-group      │ hp-identity               │
│ calls        │ PRM transfer  │ sender keys,  │ account, devices,         │
│              │ codecs        │ membership    │ recovery, contacts        │
├──────────────┴───────────────┴───────────────┴───────────────────────────┤
│ hp-session   PQXDH-style setup, Triple Ratchet, sealed envelopes, fan-out │
├──────────────────────────────────────────────────────────────────────────┤
│ hp-mix       onion circuits, Poisson delays, cover traffic                │
│ hp-route     blinded tags, interest filters, DTN store, live paths        │
│ hp-net       DHT presence, knock, NAT traversal, anchors, relay swarm     │
├──────────────────────────────────────────────────────────────────────────┤
│ hp-link      Link trait, HLink PQ handshake, link manager                 │
│   quic (internet, LAN, Wi-Fi Aware) │ ble │ tor │ platform shims          │
├──────────────────────────────────────────────────────────────────────────┤
│ hp-store (SQLCipher, blobs, relay store) · hp-crypto · hp-wire            │
└──────────────────────────────────────────────────────────────────────────┘
```

Two traffic classes run over the same links:

- **Bundles**: fixed 480 B sealed packets, store-carry-forward, no end-to-end path needed. Used for text, receipts, signalling, key distribution, and coded media symbols on slow meshes.
- **Flows**: ordered or datagram streams over a live path (a direct link, or a circuit of 1–3 hops). Used for calls, bulk media, device sync and mixed messaging on the internet overlay.

The scheduler in `hp-node` picks, per item, the cheapest class and path that meets its deadline and privacy level, and re-plans when links appear or disappear.

---

## 4. Cryptographic foundation (`hp-crypto`)

| Purpose | Construction | Notes |
|---|---|---|
| KEM | **X-Wing** (X25519 + ML-KEM-768) | 1216 B public key, 1120 B ciphertext, 32 B secret. Secure if either component holds. |
| Signature | **Ed25519 + ML-DSA-65**, both must verify | 3373 B. Only for device manifests, group membership ops, recovery objects. |
| Per-message group signature | Ed25519 | 64 B. See §10.3 for the PQ caveat. |
| AEAD | ChaCha20-Poly1305 (wire), XChaCha20-Poly1305 (at rest, random nonces) | |
| KDF inside handshakes and ratchets | HKDF-SHA-256 | Matches the analysed Signal/Noise specifications. |
| Hash, MAC, tags, proof-of-work, content IDs | BLAKE3 (keyed and derive-key modes) | |
| Password hardening | Argon2id (64 MiB, t=3) | Recovery passphrase, PIN fallback. |
| Secret sharing | Shamir over GF(2⁸), per byte | Social recovery. |

Rules:

- Use **`libcrux-ml-kem` and `libcrux-ml-dsa`** (formally verified, the implementation Signal uses) for the lattice primitives; `x25519-dalek`, `ed25519-dalek`, `chacha20poly1305`, `hkdf`, `sha2`, `blake3`, `argon2` for the rest. T1 used the RustCrypto lattice crates; M0 re-runs the benchmark on libcrux and the build fails if any operation is more than 3× the T1 figure.
- Every KDF call takes a unique ASCII label of the form `hushpeer/v1/<module>/<purpose>`. Labels are constants in `hp-crypto::labels`. No label is reused.
- Every protocol object starts with a 1-byte `suite_id` (`0x01` = the table above) so algorithms can be replaced without a format break.
- All secret types implement `Zeroize` + `ZeroizeOnDrop`, are not `Clone`/`Debug`, and comparisons use `subtle`.
- No custom primitives. No `unsafe` in `hp-crypto`, `hp-session`, `hp-wire`.

---

## 5. Identity, devices and recovery (`hp-identity`)

### 5.1 Key hierarchy

```
root_seed (32 B, random; optionally shown as 24 BIP-39 words)
 ├─ AIK   account identity key      Ed25519 + ML-DSA-65   signs device manifests, recovery objects
 ├─ backup_key                       encrypts the account-state backup (§5.5)
 └─ (nothing else; device keys are NOT derived from the seed)

per device (random, never leaves the device):
 ├─ DSK   device signing key         Ed25519 + ML-DSA-65   signs prekeys, group ops
 ├─ DIK   device identity KEM key    X-Wing                authenticates sessions
 ├─ SPK   signed prekey              X-Wing, rotated every 7 days
 └─ OPK   one-time prekeys           X25519, batch of 100, replenished through sessions

per account, random, shared with contacts over sessions:
 ├─ tag_key        derives routing tags (§8.1)            rotated when a contact is removed or blocked
 └─ addr_key       derives DHT presence keys (§7.2)       rotated together with tag_key
```

- `account_id = BLAKE3(suite_id ‖ AIK_ed_pub ‖ AIK_mldsa_pub)`, 32 B. This is the only identifier. No phone number, e-mail, username or directory exists anywhere.
- **Device manifest**: `{account_id, version: u64, devices: [{device_id: 16 B, DSK_pub, DIK_pub, SPK_pub, spk_sig, added_at}], revoked: [device_id], sig_AIK}`. Higher version wins. Manifests are distributed over existing sessions and are fetchable by content hash from any contact or group member.
- The AIK private key is present on every linked device, wrapped separately and unwrapped only after user authentication (it is used only to add or revoke devices).

### 5.2 Key storage

Secure hardware on phones cannot hold Ed25519, ML-DSA or ML-KEM keys. Therefore: one non-exportable hardware key per device (Android Keystore/StrongBox AES-256-GCM; iOS/macOS Secure Enclave P-256 used for ECIES; Windows TPM via CNG; Linux Secret Service or TPM2, else Argon2id of a mandatory passphrase) wraps a random `device_master_key`. That key encrypts the database key and the private-key blob. Biometric or PIN gates the hardware key. The AIK blob uses a second hardware key that requires authentication on every use.

### 5.3 Adding contacts

No contact can be reached without first exchanging an invite, so unsolicited messages are impossible by construction.

| Method | Carried data | Verification |
|---|---|---|
| QR, in person, both scan | `account_id`, 16 B one-time invite token, link hints (BLE service data, LAN address) | Mutual scan = verified. |
| Invite link `hushpeer://i/…` sent over any other channel | `account_id`, invite token, `knock` seed (§7.3), up to 4 DHT node addresses | Unverified until a 6-word / 12-digit safety code is compared. |
| Nearby | BLE discovery, then both users confirm the same 6-digit code (short authentication string over the handshake transcript) | Verified. |

The QR and link are under 200 B: they carry no post-quantum keys. The manifest and prekeys are fetched over the first connection and checked against `account_id`. The contact handshake is the session setup of §6.1 with the invite token mixed in as a pre-shared key; the token is single-use and expires after 7 days.

### 5.4 Multi-device

- Linking: the existing device shows a QR (ephemeral X-Wing public-key hash + LAN/BLE hints). The new device connects directly, runs HLink (§7.1) bound to that hash, generates its own device keys, and receives: a new manifest that includes it, the wrapped AIK and `root_seed`, `tag_key`, `addr_key`, contacts, groups, and (optionally) message history as a database snapshot sent as a flow.
- Every device is its own ratchet endpoint. Senders encrypt to every device in the recipient's manifest and to their own other devices (§6.3).
- Revocation: any device, after user authentication, publishes manifest `version+1` without the lost device and rotates `tag_key`/`addr_key`. Contacts drop sessions with the revoked device on receipt. Groups rotate sender keys (§10.2).
- "Moving to a new phone" is linking followed by revoking the old device.

### 5.5 Recovery

| Situation | Path | Result |
|---|---|---|
| Old device available | QR link (§5.4) | Everything moves, including history. Contacts notice nothing. |
| Old device lost, phrase known | Enter 24 words → `root_seed` → AIK | Same account. New manifest revokes all old devices. Contacts, groups and keys return from the account-state backup. History does not return. |
| Old device lost, no phrase | Trusted-contact approval | As above, after a waiting period. |
| Nothing enabled | — | Account is lost. New account; contacts see a new identity. |

**Account-state backup.** A compact encrypted blob (contact list with their `account_id`, `tag_key`, `addr_key`; group IDs and secrets; own `tag_key`/`addr_key`; mailbox assignments; no messages), encrypted under `backup_key`, versioned, about 150 B per contact. It is replicated to the user's mailboxes (§8.4) and to guardians. A recovering device has only `root_seed`, so it cannot yet compute its old `tag_key` or find its mailboxes. Therefore a **recovery tag** and a **recovery DHT key** are derived from `root_seed` itself: mailboxes hold the blob addressed to the recovery tag (on radio links and through their anchors), and the recovering device listens for that tag and publishes a presence record under the recovery key so mailboxes can push the blob to it.

**Trusted-contact recovery.** The user picks n guardians and a threshold t (default 3 of 5). `root_seed` is encrypted under `K = HKDF(K_shamir ‖ Argon2id(recovery_passphrase or empty))`; `K_shamir` is split with Shamir t-of-n; each guardian stores one share and the ciphertext. To recover, the new device creates a fresh temporary identity and asks guardians in person or over any channel; each guardian's app shows the request and, once the guardian approves, **starts a 48 h timer**, immediately notifies all devices and all contacts of the account, and releases the share only when the timer ends without a veto from an existing device. Limits, stated plainly: t colluding guardians with modified apps can skip the timer; the optional passphrase is then the only remaining barrier. The UI MUST say this when the feature is enabled.

---

## 6. End-to-end sessions (`hp-session`)

### 6.1 Session setup

A PQXDH-shaped handshake between two devices, using keys from manifests:

```
A → B :  EK_A (X25519 eph), ct = XWing.Encaps(SPK_B), ct2 = XWing.Encaps(DIK_B), [OPK id], AEAD(first message)
SK = HKDF( DH(EK_A, SPK_B.x25519) ‖ DH(EK_A, OPK_B) ‖ ss(ct) ‖ ss(ct2) ‖ DH(DIK_A.x25519, SPK_B.x25519) ‖ psk_invite? )
     transcript-bound to both manifests' hashes
```

B authenticates A through the DIK term and through A's manifest signature chain; A authenticates B through `ct2`. Authentication is KEM/DH-based (deniable), not signature-based. Because every relationship starts from an invite or a group, prekeys travel inside manifests; **there is no prekey server and none is needed**. The setup message is about 2.4 KB (five bundles on Bluetooth, once per device pair).

### 6.2 Ratchet

Implement Signal's **Triple Ratchet** from the public specifications (Double Ratchet with header encryption, plus the ML-KEM Braid sparse post-quantum ratchet whose key material is erasure-coded into small chunks spread over consecutive messages). Chunk size is chosen per message from the remaining space in the bundle (minimum 32 B), so a text message stays one bundle. Message keys are derived from both ratchets; out-of-order tolerance is 2000 skipped keys per chain, kept for 30 days.

libsignal's implementation is AGPL-3.0 and this workspace is MIT; do not copy or link it. Implement from the specifications and validate against their test vectors.

### 6.3 Sealed envelopes and multi-device fan-out

- The outer packet carries no sender or recipient identifier. Recipients find the session by **trial decryption of the encrypted ratchet header** against their sessions' header keys (2 µs per attempt measured; 2000 sessions cost 4 ms worst case). An 8 B rotating hint derived from the header key avoids most trials.
- A message to an account with d devices is encrypted once under a random content key `CK`; each device receives a small ratchet message carrying `CK` and the content hash. Small messages inline the content. An extra device costs one 480 B bundle, not a copy of the payload.
- The sender's own other devices receive the same fan-out, which is how sent messages, read state and settings synchronise.

### 6.4 Ordering and history

Each conversation is a hash-linked causal graph: every message names up to 4 predecessor message IDs (8 B truncated hashes). This gives a consistent order after network splits merge, lets a device detect and request gaps from any device that has them (the peer's or its own), and is the basis of group state (§10).

---

## 7. Links and the internet overlay (`hp-link`, `hp-net`)

### 7.1 Link abstraction and link security

```rust
trait Link: Send + Sync {
    fn kind(&self) -> LinkKind;              // Ble, Lan, Aware, Internet, PeerRelay, Tor
    fn caps(&self) -> LinkCaps;              // frame size (512 or 1024), reliable?, est. bps, rtt, cost class, metered
    async fn send(&self, frame: Frame) -> Result<()>;
    async fn recv(&self) -> Result<Frame>;
    fn peer(&self) -> NodeId;                // ephemeral link identity, NOT an account
}
```

- **Node identity.** Each device uses a short-lived X25519 `node_key`, rotated every 15 minutes on radio links (together with the Bluetooth address) and every 24 hours on internet links. Link-level identity never reveals the account.
- **HLink handshake** (non-QUIC links): a 3-message Noise-XX-shaped exchange with hybrid forward secrecy: `→ e, xwing_pk` / `← e, ee, xwing_ct, s, es` / `→ s, se`. Message 1 is 1248 B (three Bluetooth frames), paid once per link. A resumption ticket (PSK, valid 24 h) skips the KEM on reconnect.
- **QUIC links** use TLS 1.3 with the `X25519MLKEM768` hybrid group (rustls + aws-lc-rs) and raw public keys; the peer proves its `node_key` by signing the TLS exporter.
- After the handshake every frame is AEAD-sealed with a counter nonce and is exactly **512 B** (S, Bluetooth) or **1024 B** (M, everything else), padding included. An M frame carries two bundles.

| Transport | Used for | Implementation |
|---|---|---|
| Bluetooth LE | Universal offline baseline | L2CAP channels; GATT write/notify fallback (required on Windows). Platform shims: Kotlin (Android), CoreBluetooth via Swift/objc2 (iOS, macOS), WinRT via `windows` crate, `bluer` (Linux). Both central and peripheral roles everywhere. |
| LAN | Same Wi-Fi, hotspot, Ethernet | mDNS-SD discovery with a rotating service instance name; QUIC. |
| Wi-Fi Aware | Fast offline link, Android and iOS 26+ | Discovery + data path, then QUIC over the data-path interface. Opportunistic: BLE negotiates the upgrade. Treat iOS↔Android as best-effort. |
| Internet | Direct device-to-device | QUIC over UDP (`quinn`), IPv6 first, one UDP socket shared with the DHT so NAT mappings coincide. |
| Peer relay | When hole-punching fails | A flow through a publicly reachable Hushpeer device (§7.4). |
| Tor | Last-resort bridge, UDP-blocked networks, "hide my IP" | `arti-client`; onion service hosted by desktops and by phones only while no other inbound path exists. |

BLE discovery: one 16-bit service UUID plus 8 B of service data = `BLAKE3-keyed(node_key, 15-min slot)[..8]`; nothing stable is advertised. On connect, peers run HLink, then exchange capabilities and interest filters (§8.2).

### 7.2 Presence on the DHT

Each device publishes one BEP-44 mutable item per 6-hour epoch.

- **Key blinding** (as in Tor v3 onion services): `pk_epoch = h · DSK_ed_pub`, `h = H(addr_key ‖ device_id ‖ epoch)`. Contacts, who hold `addr_key` and the manifest, compute `pk_epoch` and can look the item up; only the device can sign it; nobody else can link epochs or tell that the item belongs to Hushpeer.
- **Value**, padded to 512 B, sealed with `HKDF(addr_key, epoch)`: reflexive IPv4 address and port (learned from DHT replies), IPv6 addresses, mapped port (UPnP / NAT-PMP / PCP), NAT behaviour class, current `node_key`, up to 3 anchor relays (§7.4), onion address if one is being hosted, timestamp.
- Republish on address change and every 45 minutes. T5: publish about 5 s, lookup about 0.2–0.3 s.

**Privacy of lookups.** Storing nodes see the publisher's IP next to an opaque rotating key; that is unavoidable under D1. Lookups, which would otherwise reveal "IP X is interested in the record published by IP Y", are sent through a mix circuit's exit (§9.2, `DhtProxyGet`) whenever a circuit exists, and directly otherwise.

### 7.3 Connecting two devices: the race

To open a flow to a contact device, start these in parallel and keep the first that completes the HLink/QUIC handshake; cancel the rest.

| Tier | Method | Expected time | Works when |
|---|---|---|---|
| 0 | Local links (BLE, LAN, Wi-Fi Aware) | under 1 s | In radio range or same network |
| 1 | Last known addresses, QUIC 0-RTT resumption | 1 round trip | Address unchanged |
| 2 | Presence record → IPv6 or mapped-port address | 0.3 s + 1 RT | Peer has open IPv6 or a port mapping |
| 3 | **Anchor-signalled hole-punch**: send a sealed `PunchRequest{my addrs, nonce}` to the peer through one of its anchors; both sides send QUIC Initials simultaneously for 5 s | about 1 s | Peer has an anchor; NATs are not both symmetric |
| 4 | **DHT knock**: announce yourself (BEP-5 `announce_peer`) on `infohash = H(addr_key_peer ‖ device_id ‖ 10-min slot)`; the peer polls `get_peers` on its own knock infohash every 30 s while reachable, learns your reflexive address from the DHT itself, and both sides punch | 5–35 s | No anchors exist (small network) |
| 5 | Peer relay through an anchor | about 1 s | Symmetric NAT on both sides |
| 6 | Tor onion service | 4–12 s (T6) | UDP blocked, or privacy setting |

Tier 4 is the fully serverless fallback: the DHT stores the announcer's observed IP and port, which is exactly the reflexive address a STUN server would have returned. Forged entries cost a few probe packets and fail the handshake.

NAT behaviour is classified at start-up by comparing the reflexive ports reported by different DHT nodes.

### 7.4 Anchors and the relay swarm

- A device that is **publicly reachable** (open IPv6, successful port mapping, or full-cone NAT verified by an unsolicited probe from a peer) and on unmetered power/network offers the **relay role**. Desktops are the typical case. The role is on by default and has a bandwidth cap (default 256 kbit/s, 2 GB/day).
- Relays announce on `infohash = H("hushpeer/v1/relay" ‖ UTC day)`. Any node finds relays with `get_peers`.
- A device that is not publicly reachable keeps 2–3 QUIC connections to relays, its **anchors**, preferring relays run by its own contacts, then relays of differing /16 (IPv4) or /32 (IPv6) prefixes. Keep-alive every 25 s on Wi-Fi, 55 s on mobile data.
- Anchors provide: punch signalling (tier 3), data relay (tier 5), **tag delivery** (below), mix hops (§9), DHT proxying.
- **Tag delivery.** A device registers its current internet tags (§8.1) with its anchors. Each anchor announces `infohash = H("hushpeer/v1/tag" ‖ tag)` for the tags it serves. Anyone holding a bundle (a contact, a mailbox, or a stranger's gateway phone that carried it out of an offline area) resolves a tag to an anchor with one `get_peers` and hands the bundle over; the anchor pushes it down the registered connection. A publicly reachable device is its own anchor.
- A device with internet that also has radio neighbours sets the `uplink` capability bit; neighbours hand it bundles whose tags were not found locally. This is how an offline device "uses a nearby device as a relay" (D1).
- Relay identities require a proof of work (Argon2id, about 30 s of CPU, bound to the relay key and the week) to make mass creation costly.

---

## 8. Routing (`hp-route`)

### 8.1 Blinded tags

Routing never sees an account or device identifier. It sees 8-byte **tags**:

```
device tag   = BLAKE3-keyed(tag_key_A,  "dev"  ‖ device_id ‖ epoch)[..8]
mailbox tag  = BLAKE3-keyed(mbox_key_A_i, "mbox" ‖ epoch)[..8]          (i = mailbox index, §8.4)
group tag    = BLAKE3-keyed(group_secret, "grp" ‖ epoch)[..8]
```

Epoch = 6 hours. Only holders of the relevant key (A's contacts; a group's members) can compute a tag, so only they can address A, and nobody else can link tags across epochs. A device listens for its tags of the current and the previous 12 epochs (72 h, the maximum bundle lifetime on strangers' devices). Internet tags (`"inet"` variant) are a separate derivation so that radio observations and DHT observations cannot be joined.

### 8.2 Interest filters and the tag horizon

- After link setup each side sends an **interest filter**: a Bloom filter (up to 3840 bits, 1% false positives, salted with a per-link random value) containing every tag it listens for: its own, those of contacts it serves as mailbox, its groups'. Because of the per-link salt, filters cannot be compared across links or time.
- Each node also maintains a **horizon filter set**: for hop distance 1..4, the union of interest filters heard from neighbours at that distance, re-salted and aged out after 10 minutes. This is a bounded distance-vector table over blinded tags: "tag T is probably reachable through neighbour N in d hops", without anyone learning what T is.
- For each tag seen in the last hour the node remembers `(last_heard, min_distance)`. This is the steering signal that replaced cleartext encounter histories in T2.

### 8.3 Bundle format (480 B, fixed)

```
 0   1  ver
 1   1  class: priority (3 bits) | kind (msg, symbol, ack, control)
 2   1  hops_left            mutable
 3   1  copies_log2          mutable (spray tokens)
 4   4  expiry               unix time / 60
 8  16  bundle_id            BLAKE3(bytes 4..8 ‖ 32..480)[..16]
24   8  postage_nonce        proof of work over bundle_id
32  40  5 × 8 B tags         unused slots are random
72 408  sealed payload       (§6.3), padded
```

Relays verify `bundle_id` and postage, deduplicate on `bundle_id`, and never learn anything else.

### 8.4 HushRoute: delivery without a path

For each bundle a carrier holds, on meeting neighbour N:

1. **Deliver** if any bundle tag is in N's interest filter. Recipients acknowledge with an `ack` bundle that carriers use to purge copies (`ack_id = H(bundle_id ‖ secret in payload)`, so only the recipient can produce it).
2. **Live path**: if a tag is in the horizon set at distance ≤ 4 through N, forward toward it (single copy, hop by hop).
3. **Spray**: if `copies > 1`, give N half (binary spray, initial 8 copies).
4. **Focus**: with one copy left, hand it over if N's `(last_heard, distance)` for any bundle tag is better than the carrier's by a margin (6 minutes or 1 hop).
5. **Uplink**: if N advertises `uplink` and no tag was found locally, give N one copy for tag delivery over the internet (§7.4).

**Mailboxes.** Each account designates up to 5 mailbox contacts (default: chosen automatically among contacts by encounter frequency and uptime, with consent prompts; the user can edit). The account gives each mailbox i a key `mbox_key_i` and gives all its contacts the list of `mbox_key`s. Senders put the device tag plus up to 3 mailbox tags (and for groups the group tag) in the bundle's 5 tag slots. A mailbox stores bundles for up to 30 days within a per-owner quota (default 50 MB), re-derives current tags, and hands over on encountering the owner by any link or over the internet. Carriers cannot tell mailbox tags from device tags. Senders choose **different mailboxes per copy** for redundancy (D5).

**Budgets and abuse control.**

- Relay store: default 200 MB, evict by (priority, remaining lifetime, postage bits). Per-neighbour token bucket. User-visible daily caps for relayed data on mobile and for battery.
- **Postage**: `BLAKE3(bundle_id ‖ nonce)` must have at least 18 leading zero bits for message-kind bundles (about 0.25 s on a phone) and 12 for symbol bundles; more bits buy higher eviction priority. Bundles arriving over an authenticated contact session need none.
- Random forwarding delay 0.2–2 s and shuffled transmit order per contact event (§9.1).

### 8.5 Live paths on the local mesh

When the horizon set shows a tag within 4 hops, the sender can open a **flow**: a `PathProbe` follows the horizon gradient, each hop installs a circuit entry (incoming link, 4 B circuit ID → outgoing link), the destination answers along the reverse path, and the endpoints run an end-to-end handshake over it. Used for voice over 1–2 Bluetooth hops, quick interactive chat, and symbol streaming. Paths are torn down after 30 s idle and re-probed on break.

---

## 9. Mixnet behaviour (`hp-mix`)

### 9.1 On radio meshes: mix-like forwarding

No extra hops (they would cost airtime and add nothing with so little traffic). Properties provided: identical fixed-size frames; per-hop re-encryption so a packet looks different on every link; no addresses, only rotating tags; rotating link identities; randomised delay and order; and **origin ambiguity**, since every device forwards others' bundles, a device's own first transmission is indistinguishable from a relay transmission.

### 9.2 On the internet overlay: onion circuits with Poisson mixing

- **Circuit**: 3 relays. Built by telescoping: HLink with hop 1, then through it with hop 2, then hop 3. Each hop holds one symmetric key pair per circuit. Per cell and per hop the work is one ChaCha20 layer and one 16 B MAC check (2 µs, T1). This is the design consequence of T1: a stateless PQ Sphinx/Outfox header would add 3360 B to every packet.
- **Cell**: 1024 B on the wire, 4 B circuit ID, layered encryption, fixed size.
- **Mixing**: for message-class cells each relay holds each cell for an independent exponential delay (mean 0.5 s per hop, about 1.5 s over the path) and emits in the resulting order across all circuits. Call-class circuits (1–2 hops) set a `no_delay` flag at build time.
- **Cover traffic** (only when unmetered and charging, or on desktop): loop cells through a circuit back to self and drop cells to random relays, Poisson, combined mean rate 0.5 cells/s (about 44 MB/day). Loop cells double as liveness and tamper probes.
- **Rotation**: new circuits every 10 minutes; separate circuits per conversation peer class so one exit cannot link all of a user's conversations.
- **Exit services**: deliver bundle to an anchor by tag; `DhtProxyGet`; open a flow to a relay-registered tag (rendezvous: both ends build circuits to the same relay and are spliced, so neither learns the other's IP).

### 9.3 Path selection

Hop 1 (guard): a relay operated by one of the user's own contacts if any exists, else a relay first seen at least 7 days ago; kept for 30 days. Hops 2 and 3: random from the swarm, all three in different /16 (IPv4) or /32 (IPv6) prefixes, none equal to the peer's anchor.

### 9.4 What this does and does not protect

Protects the social graph and message timing from: individual relays, the user's ISP, the recipient's ISP, Wi-Fi/Bluetooth eavesdroppers, and DHT observers. Does not protect against: an adversary operating both guard and exit of a circuit; a global passive observer when cover traffic is off or the network is small; anyone during calls (timing and volume are visible). Relay proof of work and prefix diversity raise the cost of Sybil attacks but do not eliminate them.

---

## 10. Groups (`hp-group`)

### 10.1 Model

A group is a 32 B `group_id`, a `group_secret` (derives group tags and the state-encryption key), and a **membership log**: a hash-linked causal graph of operations (`Create`, `Add`, `Remove`, `SetRole`, `Rename`, `RotateSecret`), each carrying a hybrid signature from the acting device's DSK and the hashes of its predecessors. Any member can replay the log and reach the same state. Concurrent conflicting operations resolve deterministically: an operation by a member whose removal is concurrent is void; `Remove` beats `Add` of the same member; ties break by the lower operation hash. Operations are rare, so the 3.4 KB signature is acceptable.

### 10.2 Encryption: sender keys over pairwise PQ sessions

- Each member device holds, per group, a **sender key**: a symmetric chain key (ratcheted per message for forward secrecy) and an Ed25519 signing key. It distributes them to every other member device through the pairwise Triple Ratchet sessions (about 100 B each, batched with other traffic).
- A group message is encrypted once, signed once (64 B), and addressed with the group tag plus the sender's choice of mailbox tags. It costs one bundle regardless of group size.
- **Removal or device revocation**: `RotateSecret` changes `group_secret`; every remaining device generates a new sender key lazily before its next send and distributes it to the remaining members only. Cost: n−1 small pairwise messages per active sender. For 250 members this is the dominant group cost and is why D4 caps the size.
- **Post-compromise security**: sender keys also rotate every 7 days or 1000 messages.
- New members receive current sender keys from each sender on that sender's next message, never past keys; history sharing is an explicit, optional re-encryption by an existing member.
- Pairwise sessions between group members who are not contacts are created from manifests exchanged through the group log.

### 10.3 Stated limits

- Authenticity between group members rests on Ed25519, so a future quantum-capable *member* could forge another member's group messages. Confidentiality is fully post-quantum. `suite_id` allows moving to a compact PQ signature when one is standardised and implemented.
- Devices that share a group tag insert the same tag into their interest filters. Per-link salting hides this from passive observers; a relay that carries a group bundle and tests each neighbour's filter can learn which nearby devices listen for that tag during that epoch.
- A removed member keeps everything received before removal.

---

## 11. Media: Progressive Rateless Media (PRM) (`hp-media`)

Goal (D8): something useful arrives immediately on any path; quality keeps improving over slow multi-carrier meshes without waste; a fast path, when it appears, transfers only what is still missing.

### 11.1 Scheme

1. **Layering.** Each attachment becomes independently decodable layers of increasing quality.

| Type | L0 (inline in the message) | L1 | L2 | L3 |
|---|---|---|---|---|
| Image | 28 B ThumbHash placeholder | AVIF, 256 px long edge, 4–8 KB | AVIF, 1280 px, 60–150 KB | Original bytes |
| Voice note | waveform peaks, 64 B | Opus 6 kbit/s mono (0.75 KB/s) | Opus 16 kbit/s | — |
| Video | ThumbHash | Poster AVIF + Opus 12 kbit/s audio | H.264 240p, about 150 kbit/s | H.264/HEVC 720p; original on request |
| File | name, size | — | — | zstd-compressed bytes |
| Text | zstd with a shipped dictionary (ID in header) before encryption, then padded to the bundle | | | |

2. **Sealing.** Each layer is encrypted with XChaCha20-Poly1305 in 64 KiB segments under a key derived from the message's content key, giving `object_id = BLAKE3(ciphertext)[..16]`.
3. **Rateless coding.** Each sealed layer is expanded with RaptorQ (RFC 6330) into an unbounded stream of symbols; any K (+0 to 2) distinct symbols rebuild it. Symbol size 320 B for layers up to 256 KB (one symbol per bundle), 960 B above (fast links only). Each symbol carries `object_id`, symbol index and a 12 B MAC keyed by the object key so receivers discard forged symbols before decoding; relays never re-code.
4. **Unequal protection and spreading.** The sender emits K·(1+ρ) symbols with ρ = 1.0 for L1 and 0.3 for L2, and deals them across different first-hop neighbours, mailboxes and paths. Lower layers get higher bundle priority, so under pressure relays shed the highest-quality data first.
5. **Deficit feedback.** The receiver sends a 1-bundle report per object: symbols held, symbols needed. Any party holding symbols (the sender, a mailbox, the sender's other device) answers with *new* symbols only. Nothing is ever "retransmitted"; duplicates cannot occur by construction.
6. **Adaptive promotion.** The sender starts the next layer over the mesh when `estimated_goodput_to_recipient × 10 min ≥ layer size` and its relay budget allows; otherwise the layer waits. The user can force it ("send full quality over mesh"), which shows the estimated time. Strangers' devices carry at most 256 KB per message; beyond that only contacts, mailboxes and live paths are used.
7. **Fast-path completion.** On any direct flow the receiver requests `object_id` with its symbol count; the sender streams systematic (uncoded) symbols for what is missing, with zero coding overhead.

### 11.2 Why

T3: with independent carriers, coded delivery needs 1.03–1.06× the file size to arrive, against 3–8× without coding, and needs 17 carriers where round-robin chunks need 48. T4: the phone decodes 256 KiB in 6 ms, so the coding cost is nil. Layering turns "all or nothing after 40 minutes" into "thumbnail in one bundle, viewable image soon after".

### 11.3 Notes for the owner

- This combines known techniques (scalable layers, fountain codes, unequal error protection, DTN multi-copy routing, receiver deficit reports). Whether the combination is patentable needs a prior-art search by a patent attorney; candidate claims are the priority-coupled spraying of rateless symbols over blinded-tag carriers and deficit-driven completion across heterogeneous paths.
- RaptorQ is covered by IPR declarations (Qualcomm) attached to RFC 6330. Get legal review before shipping. The codec is behind a `FountainCode` trait; the fallback is a systematic random linear fountain over GF(2⁸) in generations of 128 symbols.

---

## 12. Calls (`hp-call`)

- **Signalling**: `Offer`, `Answer`, `Candidates`, `Hangup` as highest-priority messages over the existing session, sent on every available path at once. Ringing starts when the offer arrives; media starts when the §7.3 race yields a flow.
- **Keys**: `call_key = HKDF(ratchet exporter, call_id)`; media packets use ChaCha20-Poly1305 with a 4 B truncated counter. Post-quantum because the session is.
- **Audio**: Opus, 20 ms frames, 6–32 kbit/s adaptive, constant bitrate with fixed packet size (variable bitrate leaks speech content), in-band FEC and DRED redundancy for loss; adaptive jitter buffer; echo cancellation, noise suppression and gain control through platform voice-processing I/O on mobile and the WebRTC audio processing module on desktop.
- **Video**: platform hardware encoders (H.264 baseline everywhere, HEVC when both sides support it), 180p–720p adaptive, only on paths above 300 kbit/s.
- **Path policy**:

| Path | Voice | Video | Expected mouth-to-ear |
|---|---|---|---|
| Direct QUIC (LAN, Wi-Fi Aware, internet) | yes | yes | 80–200 ms |
| 1 peer relay or 1–2 hop no-delay circuit ("hide my IP from this contact") | yes | up to 360p | 150–300 ms |
| Bluetooth, 1–2 hops (§8.5) | 6–12 kbit/s, 60 ms packets | no | 200–400 ms |
| Tor | 6–12 kbit/s, 400 ms jitter buffer | no | 500–900 ms (T6) |
| No live path | Not possible; offer a voice note instead | | |

- **Group calls** (v1): full mesh, audio up to 6 participants, video up to 4. Larger calls would need a participant-hosted forwarding unit and are out of scope.
- Direct paths reveal each party's IP address to the other. This follows from D1; the per-contact "hide my IP" switch forces the relayed row.

---

## 13. Storage (`hp-store`)

- One SQLCipher database (`rusqlite`, bundled SQLCipher, AES-256, key from §5.2) holding identity, manifests, sessions, groups, conversation graphs, message bodies, routing state. Write-ahead log on, `secure_delete` on.
- Attachments: files encrypted with XChaCha20-Poly1305 in 64 KiB segments, named by `object_id`.
- Relay store (other people's bundles, mailbox contents): a separate database file with hard quotas so it can be wiped independently and can never starve the user's own data.
- Disappearing messages: per-conversation timer; expiry deletes rows, blobs and skipped-message keys.
- Session state is written before a message is released to the network (crash safety for ratchets).
- The existing `hushpeer-core` (`TextArena`, `CompactMessage`, plaintext `HUSH02` files) remains the UI's in-memory view model. Its on-disk persistence MUST be disabled once `hp-store` is connected; nothing unencrypted is written to disk.

---

## 14. Threat model summary

| Adversary | Outcome |
|---|---|
| Records all traffic today, has a quantum computer later | Learns no content: every key agreement is hybrid ML-KEM-768 + X25519, at link, circuit, session and ratchet level. |
| Bluetooth/Wi-Fi eavesdropper nearby | Sees fixed-size encrypted frames between rotating identifiers. Learns that Hushpeer devices are present. |
| Malicious mesh relay or mailbox | Cannot read, forge or attribute bundles. Can drop them (countered by multi-copy and multiple mailboxes), can learn which neighbour accepts a given tag for one epoch, can track a tag it has seen for up to 72 h. |
| Malicious internet relay / anchor | Sees its clients' IPs and opaque tags; one hop of a circuit. Guard + exit collusion links sender and recipient. |
| DHT observer | Sees IPs publishing and fetching opaque rotating keys. Can enumerate relay IPs (public by design). Cannot enumerate users or the social graph without `addr_key`s. |
| A contact | Can learn your IP when a direct flow is used (unless "hide my IP"), can see your presence and can address you; can be cut off by rotating `tag_key`/`addr_key`. |
| Thief with a locked device | Hardware-wrapped keys; database unreadable. |
| Thief with an unlocked device | Full account access until another device revokes it. AIK use still needs re-authentication. |
| Compromised device, later cleaned | Triple Ratchet restores secrecy for pairwise sessions; group sender keys heal at next rotation (≤ 7 days). |
| Colluding recovery guardians (≥ t) | Can take over the account if no recovery passphrase is set. |
| Global passive observer | Can correlate calls and, when cover traffic is off or the network is small, messages. |
| Network that blocks UDP, DHT and Tor | No internet path. Radio mesh still works. |

---

## 15. Workspace and interfaces

New crates under `crates/` (all `edition = "2024"`, MIT, `#![forbid(unsafe_code)]` except platform shims):

| Crate | Depends on | Responsibility |
|---|---|---|
| `hp-wire` | — | Every byte layout: frames, bundles, cells, envelopes, manifests, DHT records. Hand-written encode/decode with explicit lengths, no reflection-based serialisation on the wire, one fuzz target per type. Constants. |
| `hp-crypto` | — | §4. |
| `hp-store` | wire, crypto | §13. |
| `hp-identity` | wire, crypto, store | §5. |
| `hp-session` | identity | §6. |
| `hp-link` | wire, crypto | `Link` trait, HLink, link manager, `quic` and `tor` backends (features). |
| `hp-link-ble` | link | Shared BLE framing/state machine + per-OS shim behind a `BleRadio` trait. |
| `hp-platform` | — | Trait definitions for OS services: `KeyVault`, `BleRadio`, `WifiAware`, `PortMapper`, `PowerState`, `AudioIo`, `VideoCodec`, `BackgroundRunner`; and their Android (JNI + Kotlin in `android/`), iOS/macOS (Swift + C ABI in `ios/`), Windows, Linux implementations. |
| `hp-net` | link, session | §7.2–7.4. |
| `hp-route` | link, store | §8. |
| `hp-mix` | link, net | §9. |
| `hp-group` | session | §10. |
| `hp-media` | session, route | §11. |
| `hp-call` | session, net, platform | §12. |
| `hp-node` | all | Runtime (tokio, multi-thread on desktop, 2 workers on mobile), scheduler, policy engine. |
| `hp-api` | node | The only crate the UI imports. |
| `hp-sim` | route, link | Deterministic discrete-event simulator with virtual links, virtual clock, mobility models; runs real `hp-route`/`hp-session` code. |
| `hp-cli` | api | Headless node for integration tests and for desktop relays. |
| `hp-bench` | crypto, media | T1, T3, T4 as repeatable benchmarks. |

**UI seam (`hp-api`).** `Node::start(config, platform) -> (CommandSender, EventReceiver)`. Commands (`CreateAccount`, `RestoreFromPhrase`, `LinkDevice`, `CreateInvite`, `AcceptInvite`, `SendText`, `SendAttachment`, `CreateGroup`, `StartCall`, …) are plain enums; events (`MessageReceived`, `MessageStateChanged{queued, carried, in_mailbox, delivered, read}`, `TransferProgress{layer, percent}`, `LinkStateChanged`, `CallState`, …) arrive on a channel the GPUI side drains on its own executor. No `hp-*` type other than `hp-api`'s crosses into UI crates, and no GPUI type enters `hp-*`.

**Engineering rules for the implementer.**

1. All time comes from an injected `Clock`; all randomness from an injected `Rng`. Nothing in `hp-route`, `hp-session`, `hp-group`, `hp-mix`, `hp-media` calls the OS clock, the network or the filesystem directly. This is what makes `hp-sim` and deterministic tests possible.
2. Every state machine (HLink, session setup, ratchet, circuit, connection race, PRM transfer, call) is a pure `fn step(state, input) -> (state, Vec<Output>)` with I/O performed by a thin driver.
3. Parsers reject trailing bytes, unknown versions and out-of-range lengths; no parser allocates more than its input length; no `unwrap`/`expect`/indexing on network-derived data.
4. No logging of keys, tags, addresses or message content at any level in release builds.
5. A wire-format change requires a `hp-wire` version bump and a golden-vector update in the same commit.

---

## 16. Milestones and acceptance tests

Each milestone ends with all earlier tests still passing. "Sim" tests run in CI without radios.

| M | Deliverable | Acceptance |
|---|---|---|
| M0 | Workspace, `hp-wire`, `hp-crypto`, `hp-bench` | Known-answer tests for X-Wing, ML-DSA, HKDF, key blinding; round-trip + fuzz (10 min each, no crash) for every wire type; benchmark within 3× of T1. |
| M1 | `hp-store`, `hp-identity`, `hp-session` | Two in-process accounts with 2 devices each exchange 10 000 messages with random loss, reordering and duplication; property tests for forward secrecy and post-compromise recovery (state snapshot at step i cannot decrypt step j outside the allowed window); Triple Ratchet spec vectors pass; phrase restore yields the same `account_id`. |
| M2 | `hp-sim`, `hp-route` | Reproduce T2: in the cross-community scenario, delivery ≥ 95% at ≤ 50 transmissions/message with 0% online, and ≥ 98% with 30% online; relay store never exceeds quota; no account or device identifier appears in any frame (checked by a wire tap in the simulator). |
| M3 | `hp-link` (QUIC + LAN), `hp-node`, `hp-api`, `hp-cli` | Two desktops on one LAN discover each other and chat through `hp-cli`; UI shows live messages through `hp-api`; captured traffic contains only fixed-size frames. |
| M4 | `hp-net`: presence, race, knock, anchors, tag delivery | Two machines behind different NATs connect with no manual configuration: via tier 3 with a relay present, via tier 4 with none (≤ 40 s); presence lookup ≤ 1 s warm; symmetric-NAT pair falls back to peer relay. |
| M5 | Multi-device, `hp-group` | Link, sync, revoke; 250-member simulated group with partitions that merge to identical state on every member; removed member cannot decrypt later messages; concurrent add/remove cases from §10.1 covered by tests. |
| M6 | `hp-link-ble` on Android, Windows, Linux | Phone ↔ phone and phone ↔ desktop over BLE with Wi-Fi off; a 3-device line delivers a message end to end with the middle device a stranger; Android delivers with the app in background. |
| M7 | `hp-media` | Sim: 150 KB image over 20 intermittent carriers reaches L1 before L2 and completes at ≤ 1.15× bytes received; real: photo over 2 BLE hops shows preview in < 5 s; switching Wi-Fi on mid-transfer completes without resending held symbols. |
| M8 | `hp-mix` | 3-hop circuits between `hp-cli` relays; measured mean added latency 1.5 s ± 20%; a relay's view contains no end-to-end identifiers; cover traffic respects the power/metered policy. |
| M9 | Tor link | Two nodes with UDP blocked exchange messages over onion services; onion hosting stops when another inbound path exists. |
| M10 | `hp-call` | LAN call: one-way latency < 150 ms, intelligible at 5% loss; internet call across NATs; BLE 1-hop voice call; packet sizes constant on the wire. |
| M11 | iOS, macOS, Wi-Fi Aware | BLE interop iOS ↔ Android in foreground and iOS-background ↔ Android; Wi-Fi Aware upgrade Android ↔ Android; iOS ↔ Android attempted and result recorded. |
| M12 | Recovery, hardening | Trusted-contact recovery end to end with veto; all fuzzers 24 h clean; `cargo deny` and `cargo audit` clean; threat-model review; package for external audit of `hp-crypto`, `hp-session`, `hp-identity`, `hp-wire`. |

---

## 17. Constants (initial values)

| Name | Value | Name | Value |
|---|---|---|---|
| `FRAME_S` / `FRAME_M` | 512 B / 1024 B | `BUNDLE_LEN` | 480 B |
| `TAG_LEN` / `TAG_SLOTS` | 8 B / 5 | `TAG_EPOCH` | 6 h |
| `TAG_LISTEN_EPOCHS` | 12 (72 h) | `BUNDLE_MAX_LIFETIME` | 72 h (30 d in mailboxes) |
| `SPRAY_COPIES` | 8 | `HORIZON_HOPS` | 4 |
| `FOCUS_MARGIN` | 6 min or 1 hop | `FILTER_BITS_MAX` / FP | 3840 / 1% |
| `NODE_KEY_ROTATION` | 15 min radio, 24 h internet | `HLINK_TICKET_LIFETIME` | 24 h |
| `POSTAGE_BITS_MSG` / `_SYMBOL` | 18 / 12 | `RELAY_STORE_DEFAULT` | 200 MB |
| `MAILBOXES_MAX` / per bundle | 5 / 3 | `MAILBOX_QUOTA_PER_OWNER` | 50 MB |
| `PRESENCE_REPUBLISH` | 45 min | `KNOCK_SLOT` / poll | 10 min / 30 s |
| `ANCHORS` | 2–3 | `PUNCH_WINDOW` | 5 s |
| `CIRCUIT_HOPS` / lifetime | 3 / 10 min | `MIX_DELAY_MEAN_PER_HOP` | 0.5 s |
| `COVER_RATE` | 0.5 cells/s | `GUARD_LIFETIME` | 30 d |
| `SPK_ROTATION` | 7 d | `SENDER_KEY_ROTATION` | 7 d or 1000 msgs |
| `MAX_SKIPPED_KEYS` | 2000 | `GROUP_MAX_MEMBERS` | 250 |
| `PRM_SYMBOL_SMALL` / `_LARGE` | 320 B / 960 B | `PRM_REDUNDANCY_L1` / `_L2` | 1.0 / 0.3 |
| `PRM_STRANGER_CAP` | 256 KB per message | `PRM_PROMOTE_HORIZON` | 10 min |
| `RECOVERY_DELAY` | 48 h | `GUARDIANS` default | 3 of 5 |

---

## 18. Open risks, in priority order

1. **Unaudited cryptographic composition.** Triple Ratchet re-implementation, sealed fan-out, blinded tags and HLink are new code. External audit is a release gate.
2. **Background execution on iOS** (§1.2 item 3) and aggressive battery management on some Android vendors.
3. **BLE interoperability and throughput** across five operating systems, particularly iOS background advertising as seen from Android and the GATT fallback on Windows.
4. **Small-network bootstrap.** With few relays, tier 3/5 paths and mix circuits are unavailable; the system degrades to tier 4 (slow connect) and Tor. The first desktop users matter disproportionately.
5. **Sybil relays** against circuits and tag delivery (§9.4).
6. **RaptorQ licensing** (§11.3).
7. **Mainline DHT dependence**: networks that block it, and the public visibility of relay IPs.
8. **Tag tracking window** of up to 72 h by a relay that has seen a tag; shortening `TAG_EPOCH` trades delivery for privacy and should be tuned in `hp-sim`.
9. **Wi-Fi Aware iOS↔Android** interoperability is unproven; nothing depends on it.

---

## 19. Sources

- Signal, "Signal Protocol and Post-Quantum Ratchets" — https://signal.org/blog/spqr/ ; ML-KEM Braid specification — https://signal.org/docs/specifications/mlkembraid/ ; Double Ratchet — https://signal.org/docs/specifications/doubleratchet/
- Auerbach et al., "How to Compare Two-Party Secure Messaging Protocols", USENIX Security 2025 — https://www.usenix.org/conference/usenixsecurity25/presentation/auerbach ; ePrint 2025/2267 — https://eprint.iacr.org/2025/2267
- Dodis et al., Triple Ratchet — https://cims.nyu.edu/~dodis/ps/triple-rwc.pdf ; Quarkslab analysis — https://blog.quarkslab.com/triple-threat-signals-ratchet-goes-post-quantum.html
- MLS PQ ciphersuites draft — https://datatracker.ietf.org/doc/html/draft-ietf-mls-pq-ciphersuites-06 ; Cryspen, "Post-Quantum Group Messaging" — https://cryspen.com/post/pq-mls/
- Weidner et al., "Key Agreement for Decentralized Secure Group Messaging", CCS 2021 — https://eprint.iacr.org/2020/1281 ; DeCAF — https://eprint.iacr.org/2022/559 ; BeeKEM — https://eprint.iacr.org/2026/1434
- Outfox — https://arxiv.org/pdf/2412.19937 ; Echomix/Katzenpost — https://arxiv.org/abs/2501.02933 ; OptiMix — https://eprint.iacr.org/2026/1863 ; low-latency mixnet reliability (Nym latency figures) — https://arxiv.org/html/2406.06760v2
- NAT traversal measurement campaign — https://arxiv.org/html/2510.27500v1 ; QUIC hole punching — https://arxiv.org/abs/2604.12484 ; Ford et al. — https://bford.info/pub/net/p2pnat/ ; tor-dev, onion services and NAT punching — https://lists.torproject.org/pipermail/tor-dev/2015-September/009602.html
- iroh 1.0 — https://iroh.computer/blog/the-road-to-iroh-1-0 ; custom transports — https://iroh.computer/blog/iroh-0-97-0-custom-transports-and-noq ; DHT discovery — https://docs.iroh.computer/connecting/dht-discovery.md
- Arti — https://arti.torproject.org/FAQs ; Arti 2.5.1 — https://blog.torproject.org/arti_2_5_1_released/ ; onion service implementations — https://onionservices.torproject.org/dev/implementations/ ; Arti timers / Android hidden service battery — https://lists.torproject.org/pipermail/tor-dev/2024-January/014876.html
- BEP-44 / DHT store — https://libtorrent.org/dht_store.html ; pkarr design — https://pubky.github.io/pkarr/design/base.html ; `mainline` crate — https://docs.rs/crate/mainline/7.0.0/source/src/common/mutable.rs
- Trail of Bits on Bitchat — https://blog.trailofbits.com/2025/07/18/building-secure-messaging-is-hard-a-nuanced-take-on-the-bitchat-security-debate/
- Briar evaluation (TUM) — https://www.net.in.tum.de/fileadmin/TUM/NET/NET-2021-05-1/NET-2021-05-1_01.pdf ; Reticulum — https://github.com/markqvist/Reticulum ; Veilid private routing — https://veilid.com/how-it-works/private-routing/
- Privacy in DTN routing — https://www.cs.virginia.edu/~hs6ms/publishedPaper/Conference/2017/DTN_Privacy_SECON17%20-%20Camera.pdf ; MIRAGE, NDSS 2026 — https://www.ndss-symposium.org/wp-content/uploads/2026-s237-paper.pdf
- Wi-Fi Aware on iOS 26 — https://developer.apple.com/documentation/wifiaware.md ; iOS↔Android reports — https://developer.apple.com/forums/thread/790195 ; heise — https://heise.de/-10446649
- BLE throughput — https://interrupt.memfault.com/blog/ble-throughput-primer ; https://docs.silabs.com/gecko-os/1/bgx/1.0/throughput ; https://developer.apple.com/forums/thread/845711
- Opus DRED — https://datatracker.ietf.org/doc/draft-ietf-mlcodec-opus-dred/ ; Opus 1.5 — https://opus-codec.org/demo/opus-1.5
