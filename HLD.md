# Hushpeer — High-Level Design (HLD)

Status: planning baseline, v1.1 (2026-11-28; consistency pass after decisions D9–D20). Audience: the implementing agent and human reviewers. Implementation workflow: `CLAUDE.md` and `docs/briefs/`.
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
| D9 | Finding people | No search of any kind: no display-name search, no handle lookup, no directory. Contacts are added only by QR, invite link or nearby. A display name travels inside encrypted messages to label the sender; it is not unique and is never published. |
| D10 | First contact while the inviter is offline | Must work. The data needed to start a conversation is cached when the invite is created, and requests are held by nodes until the inviter's device is next reachable (§5.3, §7.4, §7.5). |
| D11 | Invite kinds | Both: single-use links (default; accepted automatically, no confirmation by the inviter) and reusable links (revocable; the inviter confirms each request). |
| D12 | Blocking | Any account can be blocked: a contact, a group member or a requester (§5.6). |
| D13 | Abuse of reusable links | Genuine requests must not be lost to a flood, and names chosen by unknown requesters must not be pushed at the inviter (§5.3). Mutual-contact proof is on by default. |
| D14 | Group administration | Admin role. Admins can change the group picture, name and description, add admins, remove members, mute members, and make the group read-only for non-admins (§10.4). |
| D15 | Joining groups | By direct add of a contact, and by group invite links (§10.5). |
| D16 | Path upgrade | A connection that started on a slower path must move to a faster one when it becomes available, without audible or visible interruption (§7.6). |
| D17 | Contribution | Mandatory for every user: no switch to turn relaying, carrying or mailbox duty off. The app adapts automatically to battery, charging, heat and metered data (§7.4). |
| D18 | Message features in v1 | Replies, reactions, edit, delete for everyone, forward, link previews built by the sending device, delivered and read receipts (read on by default, can be turned off), typing indicator on live paths only, disappearing messages off by default with a per-chat timer (§6.5). |
| D19 | Attachments | Images, videos and voice notes only; no general files. Maximum 4 GB (§11). |
| D20 | Mailboxes | Automatic and mutual with no prompts; 100 MB per owner (§8.4). |

### 1.2 Requirements that cannot be met exactly as stated

These are physical or platform limits, not design choices. The design gets as close as possible; none requires a server of ours.

1. **"No vulnerabilities or loopholes" cannot be guaranteed by design.** The design uses formally analysed constructions and verified primitive implementations, and §16 mandates fuzzing, property tests and an external audit before release. The custom parts (§7, §8, §11) have had no third-party review.
2. **Bootstrapping uses other people's infrastructure once.** First contact with the Mainline DHT needs a public bootstrap node, and Tor needs its directory authorities. Mitigation: after first run the node caches its routing table; invite links and nearby peers also supply DHT nodes, so a device that joins through a contact never touches a public bootstrap host.
3. **iOS cannot receive over the internet while the app is suspended.** Waking a suspended iOS app from the network requires Apple Push, which requires a server. On iOS, background delivery is limited to Bluetooth (CoreBluetooth background mode) and opportunistic background refresh; messages otherwise arrive when the app is opened (from mailboxes and holding relays, typically within seconds). Android uses a foreground service and is reachable continuously. Nothing in the design requires two devices to be online at the same moment, including the very first contact (D10); the iOS limit only delays delivery until the app next runs. Calls are the exception: they need both sides live.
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

Correction from spike S4: ML-DSA signing time depends on the input, and the T1 sign figures timed a single input. Averaged over 2000 signatures, the RustCrypto crate takes about 1 ms on the phone's efficiency cores. With libcrux, the library the design uses, the averaged figures are: ML-KEM 10–14 µs per operation and ML-DSA sign 91 µs / verify 38 µs on desktop; ML-KEM 23–27 µs, sign 492 µs, verify 114 µs on the phone's efficiency cores. The conclusions below are unchanged.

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

Conclusions: plain spray-and-wait is sufficient when people are close; it fails across communities. Contact mailboxes plus blinded-tag steering recover almost all of the gap to flooding at about a third of its cost and without exposing recipient identity. It is slower than PRoPHET; that is the price of not publishing encounter histories. The model is simplified (static online set, ideal radios, no buffer limits), so use the numbers as relative comparisons. T2 used idealised encounter timers; the mechanism actually specified (blinded filters and heard sketches) was simulated afterwards and matches it: 98.8% delivered at 25.9 transmissions per message with 0% online. That result, the parameter sweep, the per-contact decision cost on the phone (under 4 ms with a full relay store) and the path-selection tests are in `docs/ALGORITHMS.md` §0.1. `hp-sim` (M2) MUST reproduce them.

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
| KEM | **X-Wing** (X25519 + ML-KEM-768) | 1216 B public key, 1120 B ciphertext, 32 B secret. Secure if either component holds. DIKs, HLink (§7.1) and the Braid's per-epoch KEM (§6.2). |
| KEM for prekeys (M4c) | **XWH** = X-Wing + HQC-1 (HQC v5.1.0, level 1) | Signed prekeys and invite prekeys. 3 457 B public key (X-Wing first), 5 553 B ciphertext, 32 B seed. Combiner `SHA3-256(ss_xw ‖ ss_hqc ‖ ct_xw ‖ ct_hqc ‖ SHA3-256(pk_xw ‖ pk_hqc) ‖ "hushpeer/v1/crypto/xwh")`. A non-lattice component on long-lived and first-contact secrets (owner option B; `docs/spec/M4c-crypto.md` D1). |
| Signature | **Ed25519 + ML-DSA-65**, both must verify | 3373 B. DSK signatures: prekey records, group membership ops. |
| AIK signature (M4c) | **Ed25519 + ML-DSA-65 + SLH-DSA-SHA2-128s**, all three must verify | 11 229 B; key 2 016 B. Device manifests and recovery objects. SLH-DSA hedged, with `ctx = label` (M4c spec D2). |
| Per-message group signature | Ed25519 | 64 B. See §10.3 for the PQ caveat. |
| AEAD | ChaCha20-Poly1305 (wire), XChaCha20-Poly1305 (at rest, random nonces) | |
| KDF inside handshakes and ratchets | HKDF-SHA-256 | Matches the analysed Signal/Noise specifications. |
| Hash, MAC, tags, proof-of-work, content IDs | BLAKE3 (keyed and derive-key modes) | |
| Password hardening | Argon2id, 64 MiB, t=3, p=4 (RFC 9106 second profile) | Recovery passphrase, PIN fallback. |
| Request work puzzle (§5.3) | Argon2id, 64 MiB, t=1, p=1 per evaluation | |
| Secret sharing | Shamir over GF(2⁸), per byte | Social recovery. |

Rules:

- **M4c (spec D3):** HQC v5.1.0 comes from the workspace crate **`hp-hqc`** (a port of RustCrypto `hqc-kem` to v5.1.0; level 1 only; software multiply only, no `unsafe`), and SLH-DSA from RustCrypto **`slh-dsa`**, pinned `=0.2.0-rc.5`, parameter set SHA2-128s only. Neither is formally verified. Both are on the external audit's list, with the XWH combiner, `KDF_OK_HQC` (§6.2), the constant-time patch and call-site argument order of `hp-hqc`, and the triple-signature verify rule (`docs/reviews/M4c-ct-review.md`).
- Use **`libcrux-ml-kem` and `libcrux-ml-dsa`** for the lattice primitives (pinned exactly; spike S4, `docs/spikes/libcrux-check.md`); `x25519-dalek`, `ed25519-dalek` (with `hazmat`) and `curve25519-dalek` (scalar arithmetic for key blinding, §7.2), `chacha20poly1305`, `hkdf`, `sha2`, `libcrux-sha3` (SHA3-256 and SHAKE256, needed by X-Wing), `blake3`, `argon2` for the rest.
- **Verified code paths only.** libcrux's formal verification covers its portable and AVX2 implementations, not NEON. `hp-crypto` MUST call the portable implementation on ARM targets and may use AVX2 on x86-64. For ML-DSA the verification covers arithmetic and encoding, not the signing and verification procedures as a whole. For ML-KEM, libcrux's own status table for the pinned version shows some generic modules only partly proven (`docs/spikes/libcrux-check.md`, addendum); "verified" in this document means "the best-verified implementation available", not a complete proof. NEON is switched off for the whole build (`LIBCRUX_DISABLE_SIMD128 = "1"`), with a build-script guard in `hp-crypto`.
- **X-Wing** is built in `hp-crypto` from the current IETF draft (cite the revision in the spec; pass its appendix test vectors) on top of `libcrux-ml-kem`, `x25519-dalek` and `libcrux-sha3`. The `libcrux-kem` X-Wing is not used (older draft, different X25519).
- `hp-bench --check` fails if any gated primitive is slower than 3× its reference: the libcrux figures recorded by spike S4 for ML-KEM-768 and ML-DSA-65, and the T1 figures for X25519, Ed25519, ChaCha20-Poly1305 and the full handshake (the HLink exchange of §7.1). X-Wing, BLAKE3, hybrid signatures and ML-DSA keygen are printed, not gated (`docs/spec/M0-wire-and-crypto.md` §8.1).
- Every KDF call takes a unique ASCII label of the form `hushpeer/v1/<module>/<purpose>`. Labels are constants in `hp-crypto::labels`. No label is reused. Inside the Triple Ratchet (§6.2) Signal's specifications fix only suffixes (for example `"Chain Start"`), which are kept verbatim; the prefixes they leave to the application are Hushpeer labels (`docs/spec/M1-step0-answers.md`, answer 2). Signal publishes no test vectors.
- `hmac` (HMAC-SHA-256) is used where Signal's ratchet specifications call for it.
- **Exception to "verified code paths only": the ML-KEM Braid (§6.2)** needs libcrux's incremental ML-KEM interface, which libcrux marks experimental and whose verification status libcrux does not state. The owner accepted this (2026-11-29). Because NEON is off for the whole build, it runs portable code on ARM. The calls live in one module of `hp-crypto`, are cross-checked against the one-shot functions, and are on the external audit's list.
- BLAKE3 derive-key is used for every derivation outside a handshake or ratchet (invite-seed derivations, `group_tag_key`, salts, tags); HKDF-SHA-256 inside them.
- **Versioning.** Containers (link frame, bundle, symbol payload, cell) start with a 1-byte `ver`, which fixes both layout and suite. Objects that carry keys or signatures (manifest, prekey record, invite, invite bundle, presence record, group operation) start with `suite_id` (`0x02` = the table above, since M4c; `0x01` is retired and accepted nowhere, `docs/spec/M4c-crypto.md` D4) followed by a 1-byte format version.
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
 └─ SPK   signed prekey              XWH (M4c), rotated every 7 days, previous one kept 7 more days
        (no one-time prekeys: with no server there is nowhere to publish and consume them)

per account, random, shared with contacts over sessions:
 ├─ tag_key        derives routing tags (§8.1)            rotated when a contact is removed or blocked
 ├─ addr_key       derives DHT presence keys (§7.2)       rotated together with tag_key
 └─ intro_key      mutual-contact proofs (§5.3)           rotated together with tag_key
```

`tag_key`, `addr_key`, `intro_key` and the mailbox keys `mbox_key_i` (§8.4) are called the **address key set**. They are held by every device of the account, always rotate together, and the new set is sent to all remaining contacts in one message.

- `account_id = BLAKE3(suite_id ‖ AIK_ed_pub ‖ AIK_mldsa_pub ‖ AIK_slh_pub)`, 32 B, with `suite_id = 0x02` (M4c D5: the SLH-DSA key is bound into the identity; `aik_pub` is 2 016 B). This is the only identifier. No phone number, e-mail, username or directory exists anywhere.
- **Device manifest**: `{account_id, AIK_pub (all three keys, M4c), version: u64, devices: [{device_id: 16 B, DSK_pub, DIK_pub, added_at}], revoked: [device_id], sig_AIK}`. Higher version wins. It carries the AIK public keys so anyone, including a group member who is not a contact, can check it against `account_id`. At most 8 devices and 32 revoked entries. It changes only when a device is added or revoked, which is the only time the AIK is unlocked.
- **Prekey record**, one per device, separate from the manifest: `{device_id, spk_id, SPK_pub, created_at, sig_DSK}`. Signed by the device's own DSK, so the weekly prekey rotation never needs the account key. The newest record by `created_at` wins; records for devices not in the current manifest are ignored.
- Manifests and prekey records are distributed over existing sessions and are fetchable by content hash from any contact or group member.
- The AIK private key is present on every linked device, wrapped separately and unwrapped only after user authentication (it is used only to add or revoke devices).

### 5.2 Key storage

Secure hardware on phones cannot hold Ed25519, ML-DSA or ML-KEM keys. Therefore: one non-exportable hardware key per device (Android Keystore/StrongBox AES-256-GCM; iOS/macOS Secure Enclave P-256 used for ECIES; Windows TPM via CNG; Linux Secret Service or TPM2, else Argon2id of a mandatory passphrase) wraps a random `device_master_key`. That key encrypts the database key and the private-key blob. Biometric or PIN gates the hardware key. The AIK blob uses a second hardware key that requires authentication on every use.

### 5.3 Adding contacts

No contact can be reached without first exchanging an invite, so unsolicited messages are impossible by construction. There is no search and no directory (D9).

**Display names.** Each account has a profile (display name up to 64 UTF-8 bytes, optional avatar as a PRM object) sent to contacts and group members inside encrypted sessions and updated the same way. Names are not unique and prove nothing. The UI MUST distinguish verified from unverified contacts, MUST let the user set a local nickname, and in groups MUST disambiguate equal names (for example with a colour and 4 characters derived from `account_id`).

| Method | Carried data | Verification |
|---|---|---|
| QR, in person, both scan | Same content as an invite link (`kind`, `account_id`, `invite_seed`) plus link hints (BLE service data, LAN address) | Mutual scan = verified. A QR scanned by one side only, or a printed reusable QR, is treated exactly like a link. |
| Invite link `hushpeer://i/…` sent over any other channel | `account_id`, 32 B `invite_seed`, expiry, up to 4 DHT node addresses | Unverified until the safety code is compared: 12 words or 40 digits, one half per account (6 words / 20 digits derived from each `account_id`). A shorter code computed from both ids together could be forged by a collision search. |
| Nearby | BLE discovery, then both users confirm the same 6-digit code (short authentication string over the handshake transcript) | Verified. |

The QR and link are under 200 B: they carry no post-quantum keys. In the QR and nearby cases the manifest and prekeys are fetched over the local connection and checked against `account_id`.

**Invite links work while the inviter is offline (D10).** Everything is derived from `invite_seed`, which only the two parties know:

```
invite_psk        = KDF(seed, "psk")        mixed into the session setup; single use
invite_tag        = KDF(seed, "tag")[..8]   where requests for the inviter are sent; constant for the invite's life
reply_tag         = KDF(reply_key, "reply")[..8]  where the inviter's answer is sent; `reply_key` is in the request, so nobody else with the link knows it (M1a §6.6)
invite_knock      = KDF(seed, "knock")      DHT infohash both sides announce on (§7.3 tier 4)
invite_punch_key  = KDF(seed, "punch")     seals a single-use invite's punch request through the inviter's anchor (M4 §15.28)
invite_dht_key    = Ed25519 key from KDF(seed, "dht")   signs the cached bundle's DHT items
invite_onion_key  = Ed25519 key from KDF(seed, "onion") onion service the inviter hosts if nothing else works
bundle_key        = KDF(seed, "bundle")     seals the invite bundle
```

When the invite is created the inviter builds an **invite bundle**, about 7.2 KB (M4c), sealed with `bundle_key`: AIK public keys (so the invitee can check them against `account_id`), the inviting device's DIK public key, a fresh XWH **invite prekey** used only for this invite, display name, and the inviter's current mailbox tags if it has mailboxes. No signature is included: the seal under `bundle_key` authenticates it to exactly the degree the link itself is trusted, and the safety code covers a tampered link. The inviter then caches the bundle in every place available:

1. on each of its anchors, together with a **hold reservation** for `invite_tag` (§7.4);
2. on its mailboxes, if it has contacts already;
3. on the DHT as BEP-44 items of at most 900 B under `invite_dht_key` with salts `0..n` (re-published while the inviter is online; items lapse roughly 2 hours after it goes offline).

The invitee fetches the bundle from whichever source answers first, runs the session setup of §6.1 against the invite prekey and DIK with `invite_psk` mixed in, and sends a **contact request** (its claimed `account_id`, its device key encrypted inside the setup message, display name, and optionally its first messages, already encrypted in the new session; 4 877 B, 13 bundles). The claimed `account_id` is unproven at this point: the resulting contact is provisional, and becomes final only when the requester's AIK-signed manifest arrives in the session, matches the claim and lists the requesting device (`docs/spec/M1a-approval.md`, C1). The request is addressed to `invite_tag` and the inviter's mailbox tags. The request is delivered at once if the inviter is reachable; otherwise it is held (§7.4) and also kept by the invitee's device, which retries until acknowledged. The inviter's device processes it when it is next reachable, replies to `reply_tag`, and both sides then exchange full manifests, `tag_key`, `addr_key` and mailbox lists inside the session. As with any prekey-based setup, the first messages have weaker forward secrecy until the inviter's first reply advances the ratchet.

**Two kinds of invite (D11).** The link and QR carry a 1-byte `kind`.

| | Single-use (default) | Reusable |
|---|---|---|
| Who can use it | The first valid request wins; later ones are rejected | Anyone holding it, until revoked |
| Inviter confirmation | None: a valid request is accepted automatically | Required for every request; the prompt shows the requester's display name, marked unverified. First messages stay hidden until accepted. |
| Lifetime | 7 days | Until revoked, or a user-chosen expiry |
| Invite prekey | Deleted on use or expiry | Rotated every 7 days; the previous one is kept 7 more days for requests in flight. The cached bundle is rebuilt on each rotation. |
| Reply address | `reply_tag` derived from the seed | A random 8 B tag chosen by each requester and carried inside the sealed request, so requesters cannot observe each other |
| Where the bundle is cached | Anchors, mailboxes, DHT | Anchors and mailboxes only; DHT only when it can be published through a mix-circuit exit |
| Live connection during first contact | Yes (`invite_knock`, `invite_onion_key`) | No: requests travel only as held bundles (tag delivery, mailboxes, mesh) |
| Request cost | 22-bit postage | Memory-hard work that escalates on retry (below) |

Reasons for the reusable column: a reusable link may be public, so anyone holding it must not be able to learn the inviter's IP address. Therefore no knock announcement and no direct connection before acceptance, and a publicly reachable inviter MUST register a reusable `invite_tag` with a relay other than itself. Because the tag is long-lived, the inviter renews its hold reservations (maximum 7 days each) whenever it is online; if it stays offline longer than that, requesters' devices keep retrying and the link works again when it returns.

**Changed by an owner on 2026-12-30: one personal link for good, which lets people in by itself.** Every copy of it is a key that only the user's devices can make; a block closes the key by which that person came, and a public copy leads through a door that shuts longer at each comeback (`docs/spec/M5c-blocking.md`, section 3; D11 as well). It takes the place of what this section says of reusable links once M5c is built.

**Abuse resistance for reusable links (D13).** Accounts are free, so abuse cannot be prevented by identity. The design instead guarantees two properties: *a genuine request is delayed at worst, never lost*, and *nothing an unknown requester chose is shown to the inviter without the inviter asking for it*.

1. **Three lanes.** Every request is sorted on the inviter's device into:
   - *Known*: the requester proved a mutual contact (item 2) or supplied the link's access word (item 3). Notifies normally, shows the display name and the mutual contacts' names.
   - *Others*: everything else. Never produces a per-request notification, only a count ("4 requests").
   - *Blocked*: dropped silently (§5.6).
   Lanes have separate storage, so *Others* can never displace *Known*.
2. **Mutual-contact proof.** Each account has an `intro_key` shared with its contacts. A requester attaches 48 tokens of 16 B: `BLAKE3-keyed(intro_key_C, "intro" ‖ requester_id ‖ inviter_id)[..16]` for each of its contacts C that permits this (random subset if more than 48, random padding if fewer, shuffled). The inviter computes the same value for each of its own contacts and matches. A match proves the requester is a contact of that mutual contact; tokens for non-mutual contacts are indistinguishable from padding. A stranger cannot produce a match, so the *Known* lane cannot be flooded from outside the inviter's extended circle. This is on by default (owner decision); each user can turn off "let my contacts show me as a mutual contact".
3. **Optional access word.** A short word set per link and shared separately. The request carries `BLAKE3-keyed(KDF(seed, word), requester_id)`; a match puts the request in *Known*.
4. **Escalating memory-hard work.** A request carries a cheap 12-bit BLAKE3 postage (so verifiers can discard garbage for almost nothing) and an Argon2id puzzle (64 MiB per evaluation, which narrows the advantage of desktops and GPUs over phones) of level `w`: on average 2^w evaluations, about 1 s on a phone's fast core at the base level `w = 5` (measured 0.93 s; 1.7 s on its slow cores). Storage that is full evicts the lowest `w` first, then the oldest. A requester whose request has not been acknowledged within 6 hours re-sends it with `w + 1`, up to `w = 12` (about 2 minutes on a fast core). A flood therefore has to outspend every patient genuine requester, in every slot, for as long as it lasts.
5. **Large inbox on the device, small one at relays.** The inviter's device keeps up to 5000 requests per link (about 25 MB) in *Others*; relays hold a separate 232 KB per reserved invite tag (§7.4; 18 contact requests of 24 bundles, M4c D7). Whenever the inviter's device is reachable it drains the relays, so a relay queue can only be saturated while the inviter is offline, and evicted requests are re-sent by their senders (item 4).
6. **Flood detection, per link.** When the *Others* requests of the last 24 hours exceed `max(20, 5 × the mean daily count of the previous 6 days)`, the link goes into protected mode: the cached bundle is republished with `min_work` raised by 3 (8× the cost), and the UI offers "Revoke this link". Protected mode ends after 72 consecutive hours below half the trigger (`docs/ALGORITHMS.md` §14). Because users can keep one link per place they shared it, the affected link also shows where the abuse comes from.
7. **Names from unknown requesters.** In *Others*, the display name is hidden by default and shown as "Unknown · AB12" (4 characters from `account_id`) with a generated pattern avatar; one tap reveals it. All display names, everywhere, are NFKC-normalised, single-line, stripped of control, bidirectional-override and zero-width characters. If a requester's name has the same Unicode confusable skeleton (UTS #39) as the inviter's own name or an existing contact's name, the request is labelled "Same name as your contact … — this is a different account". Avatars and first messages of any requester are not fetched or shown before acceptance. Notifications never contain a name from the *Others* lane.

What remains possible: someone with large computing resources can keep the relay-side *Others* queue of one link saturated while the inviter is offline, delaying unknown requesters until the inviter returns or revokes the link.

Revoking a reusable link deletes its prekeys, cancels its reservations and removes the cached bundles; later requests cannot be decrypted. Contacts already made through it are unaffected. A user may have several reusable links at once (for example one per community) and revoke them independently.

### 5.4 Multi-device

- Linking: the existing device shows a QR (ephemeral X-Wing public-key hash + LAN/BLE hints). The new device connects directly, runs HLink (§7.1) bound to that hash, generates its own device keys, and receives: a new manifest that includes it, the wrapped AIK and `root_seed`, the address key set, contacts, blocklist, groups, active invite links, settings, and (optionally) message history as a database snapshot sent as a flow.
- Every device is its own ratchet endpoint. Senders encrypt to every device in the recipient's manifest and to their own other devices (§6.3).
- Revocation: any device, after user authentication, publishes manifest `version+1` without the lost device, rotates the address key set and re-issues active invite links' prekeys. Contacts drop sessions with the revoked device on receipt. Groups rotate sender keys (§10.2).
- "Moving to a new phone" is linking followed by revoking the old device.

### 5.5 Recovery

| Situation | Path | Result |
|---|---|---|
| Old device available | QR link (§5.4) | Everything moves, including history. Contacts notice nothing. |
| Old device lost, phrase known | Enter 24 words → `root_seed` → AIK | Same account. New manifest revokes all old devices. Contacts, groups and keys return from the account-state backup. History does not return. |
| Old device lost, no phrase | Trusted-contact approval | As above, after a waiting period. |
| Nothing enabled | — | Account is lost. New account; contacts see a new identity. |

**Account-state backup.** A compact encrypted blob (contact list with each contact's `account_id` and address key set; own address key set; group IDs and secrets; mailbox assignments; blocklist; reusable invite link seeds; settings; no messages), encrypted under `backup_key`, versioned, about 150 B per contact. It is replicated to the user's mailboxes (§8.4) and to guardians. A recovering device has only `root_seed`, so it cannot yet compute its old `tag_key` or find its mailboxes. Therefore a **recovery tag** and a **recovery DHT key** are derived from `root_seed` itself, rotating weekly so they are never a lifetime pseudonym (`KDF(root_seed, label ‖ ISO week)`; the blob is re-posted each week; a recovering device scans the current week and the previous 5; M4 P2. **M4 as built (owner, 2026-12-02):** until mailboxes exist (M5), the blob is parked at the device's anchors with a `RECOVERY_BACKUP_HOLD` of 90 days, renewed weekly under the new tag, and a recovering device scans `RECOVERY_LOOKBACK_WEEKS` = 14 weeks, so a lost device's blocklist can be restored up to about 90 days after its last post; M4 restores the blocklist only (`docs/spec/M4-net.md` §15.8)): mailboxes hold the blob addressed to the recovery tag (on radio links and through their anchors), and the recovering device listens for that tag and publishes a presence record under the recovery key so mailboxes can push the blob to it.

**Trusted-contact recovery.** The user picks n guardians and a threshold t (default 3 of 5). `root_seed` is encrypted under `K = BLAKE3_derive(label, K_shamir ‖ Argon2id(recovery_passphrase or empty))` (derive-key, per the §4 rule for derivations outside handshakes); `K_shamir` is split with Shamir t-of-n; each guardian stores one share and the ciphertext. To recover, the new device creates a fresh temporary identity and asks guardians in person or over any channel; each guardian's app shows the request and, once the guardian approves, **starts a 48 h timer**, immediately notifies all devices and all contacts of the account, and releases the share only when the timer ends without a veto from an existing device. Limits, stated plainly: t colluding guardians with modified apps can skip the timer; the optional passphrase is then the only remaining barrier. The UI MUST say this when the feature is enabled.

### 5.6 Blocking (D12)

Blocking targets an `account_id` (all of its devices, present and future) and is available on a contact, a group member, or a pending request.

**Changed by an owner on 2026-12-30: the blocked person is told, within 30 minutes, and hears of an unblock at once; nobody else is told** (`docs/spec/M5c-blocking.md`, section 2). It takes the place of "They are not told" once M5c is built.

| Effect | Mechanism |
|---|---|
| Their messages, calls, requests and group invitations never reach the user | Local blocklist checked after decryption and before anything is stored or shown; sessions with their devices are deleted. |
| They can no longer address the user or locate the user's devices | `tag_key`, `addr_key`, `intro_key` and all `mbox_key`s are rotated and the new values sent to every remaining contact (one small message each). Rotations are batched: at most one per hour. Until the next tag epoch after rotation, the blocked account's packets may still arrive and are dropped. |
| They are not told | No signal is sent. Their messages stay in the "sent" state. |
| Applies on all the user's devices and survives recovery | The blocklist is synchronised between own devices and included in the account-state backup. |
| Repeat requests through invite links | Requests from a blocked `account_id` are dropped in the *Blocked* lane. "Block and revoke link" is offered as one action. |
| Shared groups | Their messages are collapsed locally and their calls ignored. They still receive the user's group messages; only removal by an admin or leaving the group stops that, and the UI says so at the time of blocking. A setting "who can add me to groups" (contacts only by default) prevents being pulled into new groups. |

Unblocking removes the entry; the two accounts must exchange a new invite to talk again, because keys were rotated.

Limit: a block binds an account, not a person. Someone blocked can create a new account, but cannot reach the user with it without a fresh invite link, and arrives as an unknown requester (§5.3).

---

## 6. End-to-end sessions (`hp-session`)

### 6.1 Session setup

A PQXDH-shaped handshake between two devices, using keys from manifests:

```
A → B :  EK_A (X25519 eph), ct = XWH.Encaps(SPK_B) (M4c), ct2 = XWing.Encaps(DIK_B), spk_id, AEAD(first message)
SK = HKDF( DH(EK_A, SPK_B.x25519) ‖ ss(ct) ‖ ss(ct2) ‖ DH(DIK_A.x25519, SPK_B.x25519) ‖ psk_invite? )
     transcript-bound to both manifests' hashes
```

The two DH terms use the X25519 component of the X-Wing keys `SPK_B` (since M4c, of its X-Wing half) and `DIK_A` (orchestrator decision, M1 brief). This is permitted because the raw DH output enters only this one HKDF call under its own label, while X-Wing feeds its X25519 output only into SHA3-256 under the X-Wing label; `hp-crypto` exposes the operation as a single narrow function and rejects all-zero outputs. The X25519 half of `SPK_B` (or of the invite prekey) is also Bob's first Double Ratchet key, as the signed prekey is in Signal's design; its output there enters only the root-key KDF under that KDF's own label. These three uses are the complete list. Listed for the external audit.

B authenticates A through the DIK term and through A's manifest signature chain; A authenticates B through `ct2`. Authentication is KEM/DH-based (deniable), not signature-based. Because every relationship starts from an invite or a group, prekeys travel inside manifests; **there is no prekey server and none is needed**. There are no one-time prekeys, so the first message's forward secrecy is bounded by the prekey's lifetime until the first reply advances the ratchet. For first contact through an invite (§5.3) the invite prekey takes the place of `SPK_B`, the keys come from the invite bundle instead of a manifest, and `invite_psk` is mixed in. The setup message is 2 751 B (seven bundles, once per device pair). It carries the initiator's identity encrypted under a key from the two X-Wing secrets (so no setup message shows a long-term key) and the first ratchet message, which confirms the keys.

### 6.2 Ratchet

Implement Signal's **Triple Ratchet** from the public specifications (Double Ratchet with header encryption, plus the ML-KEM Braid sparse post-quantum ratchet whose key material is erasure-coded into small chunks spread over consecutive messages). Each message carries a whole number (at least one) of 32 B Reed-Solomon pieces over GF(2¹⁶), as many as fit after the content, so a text message stays one bundle. The ratchet header is encrypted under the header key; the post-quantum pieces travel inside the encrypted body under the message key, which mixes both ratchets. Every ratchet envelope has the same layout, so neither the content length nor a key exchange in progress is visible. Message keys are derived from both ratchets; out-of-order tolerance is 2000 skipped keys per chain, kept for 30 days, for both ratchets (the specification's `PN`-based handling of old epochs, not its two-epoch default).

**HQC rekey (M4c).** Every Braid epoch `e` with `e mod HQC_REKEY_EPOCHS = 0` (§17) also carries an HQC-1 public key in its header and an HQC-1 ciphertext in its `ct1`, and that epoch's key mixes both secrets (`KDF_OK_HQC`). It keeps a non-lattice component in the long-running session, at +10 % Braid pieces on average (`docs/spikes/pq-diversity.md` §9.4).

**Checking.** Signal publishes no test vectors. The ratchet is therefore checked by a second, independent implementation written in Python from the specifications (`docs/briefs/M1-reference.md`); both must produce identical bytes on recorded conversations (owner decision). Details of labels, nonces and the Braid options chosen: `docs/spec/M1-step0-answers.md`.

libsignal's implementation is AGPL-3.0 and this workspace is MIT; do not copy or link it. Implement from the specifications and validate against their test vectors.

### 6.3 Sealed envelopes and multi-device fan-out

- The outer packet carries no sender or recipient identifier. Recipients find the session by **trial decryption of the encrypted ratchet header** against their sessions' header keys (2 µs per attempt measured; 2000 sessions cost 4 ms worst case). An 8 B rotating hint derived from the header key avoids most trials.
- A message to an account with d devices is encrypted once under a random content key `CK`; each device receives a small ratchet message carrying `CK` and the content hash. Small messages inline the content. An extra device costs one 480 B bundle, not a copy of the payload.
- The sender's own other devices receive the same fan-out, which is how sent messages, read state and settings synchronise.

### 6.4 Ordering and history

Each conversation is a hash-linked causal graph: every message names up to 4 predecessor message IDs (8 B truncated hashes). This gives a consistent order after network splits merge, lets a device detect and request gaps from any device that has them (the peer's or its own), and is the basis of group state (§10).

### 6.5 Message content and features (D18)

Every item below is a typed message inside the ratchet (or the group sender-key channel), so it inherits encryption, ordering, multi-device fan-out and store-and-forward delivery.

| Feature | Behaviour |
|---|---|
| Text, image, video, voice note | §11 for media. |
| Reply | Carries the target `message_id` and no text of the target (the owner, 2026-12-22). Each device builds the quote from its own copy of the message, as it is now: edited text after an edit, no text once it is deleted or has expired, and "not available" when the device does not have it. So a delete reaches every quote, a new device or a later group member gets no deleted text through a reply, and nobody can put words into a quote. It cannot stop someone who has received a message from keeping a copy with a modified app. |
| Reaction | `{target message_id, emoji, add \| remove}`; one reaction per account per emoji per message; latest in causal order wins. |
| Edit | `{target, new body}` from the original sender only, within 24 h of the original; receivers show "edited" and keep no earlier versions. An edit that arrives before its target is held until the target arrives. |
| Delete for everyone | `{target}` from the original sender, or from a group admin for any message in that group. Receivers remove body and media and show a "deleted" marker. Best-effort: it cannot reach a device that never comes back, and a modified app can ignore it; the UI says so on first use. |
| Forward | Re-sent as a new message. Media is re-encrypted under a new content key, so the two conversations share no identifier. No "forwarded from" identity is attached. |
| Delivered receipt | Always sent. It is the end-to-end receipt the sender sees; carriers and mailboxes purge copies by the separate routing ack of §8.4, which the recipient device emits for each bundle it decrypts. |
| Read receipt | On by default; a user can turn it off, and then also stops seeing others' read state. In groups, shown as a count with a per-member list. |
| Typing indicator | Sent only when a live flow to the peer exists; never as a bundle. Follows the read-receipt setting. |
| Disappearing messages | Off by default. Any party in a 1:1 chat, or an admin in a group, sets a timer from 1 hour to 4 weeks with a control message; the timer starts at read time on receivers and send time on the sender. The timer that a message was sent under decides, whatever the chat's timer is when it arrives or is read. Users can set a personal default for new chats. Best-effort in the same sense as delete. |
| Link preview | **Built by the sending device** (owner decision). When the user enters a link, the sender's app fetches the page's title, description and one image, shows the preview in the composer where the user can remove it, and sends it inside the encrypted message: title and description as text, the image as a PRM L1 object (§11). Until PRM exists (M7) the image is omitted and only title and description are sent (M3). A device that receives a message MUST NOT make any network request because of its content; it renders only what the message carries. Fetch rules on the sender: HTTPS only; no cookies, no scripts, generic user agent; at most 1 MB and 5 s; the target and every redirect must resolve to a public address (never loopback, private or link-local), so a pasted link cannot pull local-network content into a message. On by default; a setting turns it off. The website sees the sender's IP address, as it would if the sender opened the link. |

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

- **Node identity.** Each device uses a short-lived X25519 `node_key`, rotated every 15 minutes on radio links (together with the Bluetooth address) and every 24 hours on internet links. Link-level identity never reveals the account. **One exception (the owners, 2026-12-22; M5a spec §2.2):** while a device link (§5.4) is under way, both devices keep their LAN identity until the link is over, however long that takes, and change it at once then: a change closes the link the session runs on, and the code names the old endpoint.
- **HLink handshake** (non-QUIC links): a 3-message Noise-XX-shaped exchange with hybrid forward secrecy: `→ e, xwing_pk` / `← e, ee, xwing_ct, s, es` / `→ s, se`. Message 1 is 1248 B (three Bluetooth frames), paid once per link. A resumption ticket (PSK, valid 24 h) skips the KEM on reconnect.
- **Node identity pair** (M3): the `node_key` is a pair, an X25519 key (HLink) and an Ed25519 key, generated and rotated together. Neither is ever linked to the account.
- **QUIC links** use TLS 1.3 with the `X25519MLKEM768` hybrid group only (rustls + aws-lc-rs) and the node's Ed25519 key as an RFC 7250 raw public key on both ends. There is no certificate, no exporter signature and no SNI.
  - **Datagrams:** every UDP datagram is a masked envelope of `QUIC_DATAGRAM_LEN` (1 252 B). Its length field and padding are XORed with a keyed BLAKE3 stream from the TLS exporter (a public key during the handshake), so the bytes reveal nothing beyond "a Hushpeer datagram of 1 252 B".
  - **Frames:** M frames travel back to back on one QUIC stream.
  - Exact layout: `docs/spec/M3-link-node-api.md` §2.4.
- **Link kinds** (M4 N8): `Lan`, `Internet`, `PeerRelay` so far. Frames and the router are the same on all of them.
- After the handshake every frame is AEAD-sealed with a counter nonce and is exactly **512 B** (S, Bluetooth) or **1024 B** (M, everything else), padding included. An M frame carries two bundles.

| Transport | Used for | Implementation |
|---|---|---|
| Bluetooth LE | Universal offline baseline | L2CAP channels; GATT write/notify fallback (required on Windows). Platform shims: Kotlin (Android), CoreBluetooth via Swift/objc2 (iOS, macOS), WinRT via `windows` crate, `bluer` (Linux). Both central and peripheral roles everywhere. |
| LAN | Same Wi-Fi, hotspot, Ethernet | mDNS-SD discovery with a rotating service instance name; QUIC. |
| Wi-Fi Aware | Fast offline link, Android and iOS 26+ | Discovery + data path, then QUIC over the data-path interface. Opportunistic: BLE negotiates the upgrade. Treat iOS↔Android as best-effort. |
| Internet | Direct device-to-device | QUIC over UDP (`quinn`), IPv6 first. For IPv4, one UDP socket is shared with the DHT, so NAT mappings coincide: the DHT (`n0-mainline`) owns the socket, and QUIC runs on it through its datagram hook (M4 N4). IPv6 uses a second socket, because the DHT is IPv4-only and IPv6 has no NAT. |
| Peer relay | When hole-punching fails | A flow through a publicly reachable Hushpeer device (§7.4). |
| Tor | Last-resort bridge, UDP-blocked networks, "hide my IP" | `arti-client`; onion service hosted by desktops and by phones only while no other inbound path exists. |

BLE discovery: one 16-bit service UUID plus 8 B of service data = `BLAKE3-keyed(node_key, 15-min slot)[..8]`; nothing stable is advertised. On connect, peers run HLink, then exchange capabilities and interest filters (§8.2).

### 7.2 Presence on the DHT

Each device publishes one BEP-44 mutable item per 6-hour epoch.

- **Key blinding** (as in Tor v3 onion services, rend-spec-v3 A.2): `pk_epoch = h · A`, where `A = DSK_ed_pub` and `h = H(label ‖ addr_key ‖ device_id ‖ A ‖ epoch)`, with the public key included in the hash as Tor does. Contacts, who hold `addr_key` and the manifest, compute `pk_epoch` and can look the item up; only the device can sign it; nobody else can link epochs or tell that the item belongs to Hushpeer.
- **Value**, padded to 512 B, sealed with XChaCha20-Poly1305 under a key derived from `addr_key` and the epoch, with a fresh random 24 B nonce on every publication (the record is re-sealed many times per epoch under one key): reflexive IPv4 address and port (learned from DHT replies), up to 3 IPv6 addresses, mapped port (UPnP / NAT-PMP / PCP), NAT behaviour class (unknown, no NAT, full cone, address-restricted, port-restricted, symmetric), current `node_key`, up to 3 anchor relays (§7.4), each given as address, port and the relay's `node_key`, onion address if one is being hosted, timestamp. Byte layout: `docs/spec/M0-wire-and-crypto.md` §6.7.
- Republish on address change and every 45 minutes. T5: publish about 5 s, lookup about 0.2–0.3 s.

**Privacy of lookups.** Storing nodes see the publisher's IP next to an opaque rotating key; that is unavoidable under D1. Lookups, which would otherwise reveal "IP X is interested in the record published by IP Y", are sent through a mix circuit's exit (§9.2, `DhtProxyGet`) whenever a circuit exists, and directly otherwise.

### 7.3 Connecting two devices: the race

To open a flow to a contact device, start these in parallel. The flow begins on the first that completes the HLink/QUIC handshake. The remaining attempts that could yield a better path are **not** cancelled: they continue, and the flow moves to a better path when one is established (§7.6).

| Tier | Method | Expected time | Works when |
|---|---|---|---|
| 0 | Local links (BLE, LAN, Wi-Fi Aware) | under 1 s | In radio range or same network |
| 1 | Last known addresses, full 1-RTT QUIC handshake (no 0-RTT: replayable data; M4 N3). At most 3 per contact device, kept only in the encrypted main DB, deleted with the contact and on a block. | 1 round trip | Address unchanged |
| 2 | Presence record → IPv6 or mapped-port address | 0.3 s + 1 RT | Peer has open IPv6 or a port mapping |
| 3 | **Anchor-signalled hole-punch**: send a sealed `PunchRequest{my addrs, nonce}` to the peer through one of its anchors; for 5 s the initiator sends QUIC Initials while the responder sends punch datagrams (random 1 252 B, indistinguishable from masked envelopes) toward the initiator and accepts (M4 N5) | about 1 s | Peer has an anchor, and the target's NAT has endpoint-independent mapping, with filtering that the target's punch opens for the initiator: full cone or address-restricted for any initiator; port-restricted only if the initiator's NAT also has endpoint-independent mapping (corrected M4 C2, measured in `hp-netsim`) |
| 4 | **DHT knock**: announce yourself (BEP-5 `announce_peer`) on `infohash = H(addr_key_peer ‖ device_id ‖ 10-min slot)`; the peer polls `get_peers` on its own knock infohash every 30 s while reachable, learns your reflexive address from the DHT itself, and both sides punch | 5–35 s | No anchors exist (small network) |
| 5 | Peer relay through an anchor | about 1 s | Every pair tiers 3 and 4 cannot connect: symmetric on both sides, or a symmetric initiator toward a port-restricted or CGNAT target (M4 C2) |
| 6 | Tor onion service | 4–12 s (T6) | UDP blocked, or privacy setting |

Tier 4 is the fully serverless fallback: the DHT stores the announcer's observed IP and port, which is exactly the reflexive address a STUN server would have returned. Forged entries cost a few probe packets and fail the handshake.

NAT behaviour is classified at start-up by comparing the reflexive ports reported by different DHT nodes.

**Measured (spike S1, `docs/spikes/dht-punch.md`).** The owner's home connection is behind carrier-grade NAT and the carrier NAT does not hairpin; no second network was available. Tiers 3, 4 and 5 are therefore proven in a NAT simulation (full cone, restricted, port-restricted, symmetric, CGNAT without hairpinning, IPv6 open or firewalled), and real-network results are added when a reachable network exists (M4 N1). On the live DHT, the tier-4 announce-to-learn step took 1.3–8.2 s.

### 7.4 Anchors and the relay swarm

- A device that is **publicly reachable** takes the **relay role**. Desktops are the typical case. Reachability is established **only** by an unsolicited inbound probe that a peer arranges from an IP the device never sent to (M4 N2). A successful port mapping is not enough: behind carrier-grade NAT a mapping exists but does not reach the internet (spike S1). Probes cannot be used as an amplifier: the target must be the requester's observed address (or its IPv6 /64), with one request per link per minute and one probe per ask.
- **Contribution is mandatory and automatic (D17).** There is no setting to turn relaying, carrying or mailbox duty off. The policy engine in `hp-node` decides how much a device contributes from its current state; the settings screen shows what the device is contributing and why, read-only.

| Device state | Internet relaying for others (anchor, mix hop, data relay, holding) | Radio carriage (§8.4) | Mailbox duty |
|---|---|---|---|
| Charging, or battery ≥ 50%; unmetered network | Full, capped at 256 kbit/s and 2 GB/day (relay role only if publicly reachable) | Full | Full |
| Battery 20–50%, not charging | Signalling and holding only; no data relay, no mix hop | Full | Full |
| Battery < 20%, OS battery saver on, or thermal throttling | Paused | Paused; own traffic only | Hold what is stored; no transfers |
| Metered network (mobile data, metered Wi-Fi) | Yes (owner decision): same duties as unmetered, under the metered caps (128 kbit/s, 300 MB/day), and marked `metered` to peers | Full (radio is free) | Full |
| Roaming | Paused | Full | Hand-over over radio only |
| Mobile OS has suspended the app | Whatever the OS permits (§1.2) | Bluetooth background mode only | — |

  **Unmetered first.** Every device states in its link capabilities whether its internet path is metered. Wherever there is a choice (which neighbour's uplink carries a bundle to the internet, which relay becomes an anchor, a mix hop or a data relay, which mailbox hands over, which of a device's own interfaces carries relayed traffic), unmetered candidates are used first and a metered one is used only when no unmetered candidate is available at that moment. Cover traffic (§9.2) is never sent through or by a metered device. Exact rule: `docs/ALGORITHMS.md` §8.

  Thresholds are constants (§17). The app's store listing and first-run screen MUST state that the app relays other users' encrypted traffic.
- Relays announce on `infohash = H("hushpeer/v1/relay" ‖ UTC day)`. Any node finds relays with `get_peers`.
- A device that is not publicly reachable keeps 2–3 QUIC connections to relays, its **anchors**, preferring relays run by its own contacts, then relays of differing /16 (IPv4) or /32 (IPv6) prefixes. Keep-alive every 25 s on Wi-Fi, 55 s on mobile data.
- Anchors provide: punch signalling (tier 3), data relay (tier 5), **tag delivery** (below), mix hops (§9), DHT proxying. A data-relay leg is an end-to-end QUIC connection whose 1 252 B datagrams travel inside one QUIC stream on each of the two anchor links; the anchor sees only opaque datagrams (M4 N6).
- **Tag delivery.** A device registers its current tags (§8.1) with its anchors. A publicly reachable device registers them with at least one relay other than itself and does not announce them from its own address, so that a tag lookup yields a relay's address, not the device's. Each anchor announces `infohash = H("hushpeer/v1/tag" ‖ tag)` for the tags it serves. Anyone holding a bundle (a contact, a mailbox, or a stranger's gateway phone that carried it out of an offline area) resolves a tag to an anchor with one `get_peers` and hands the bundle over; the anchor pushes it down the registered connection. A publicly reachable device is its own anchor.
- **Holding for offline devices.** When a client disconnects, its anchor keeps the tag registrations and stores arriving bundles until each bundle's expiry, within a per-client quota (default 256 KB, enough for several hundred messages or contact requests). Ordinary bundles expire within 72 h; a client may reserve a longer hold, up to 7 days, for specific tags (used for `invite_tag` and `reply_tag`, §5.3), and the anchor then also serves the cached invite bundle for that tag. Each reserved invite tag has its own 128 KB quota, separate from the client's general quota, so contact requests can never displace held messages. When it is full the anchor evicts the lowest postage first, then the oldest: a request travels as sealed fragments, so an anchor cannot see its work (M4 N7). The inviter's device verifies the work. Mailboxes apply the same separate quota to invite tags.
- **Holders announce.** Every node that holds bundles for a tag whose owner is not connected to it (an anchor after disconnect, a mailbox, a gateway that could not resolve the tag) announces `infohash = H("hushpeer/v1/held" ‖ tag)`. A device that comes online runs `get_peers` for the `held` infohash of each of its current and recent tags (0.2–0.3 s each, T5, batched), connects to the holders and collects. This is how a request left at one relay reaches a device that returns through a different relay, and how the "search" for an offline device is kept alive without either party being online. Mailboxes use the same mechanism, so internet delivery from mailboxes does not depend on the owner's presence record.
- A device with internet that also has radio neighbours sets the `uplink` capability bit; neighbours hand it bundles whose tags were not found locally. This is how an offline device "uses a nearby device as a relay" (D1).
- Relay identities require a proof of work (Argon2id, about 30 s of CPU, bound to the relay key and the week) to make mass creation costly.

### 7.5 First contact between two distant devices (walk-through)

Alice and Bob have just installed the app, are on different networks behind NAT, and share nothing but an invite link.

1. **Start-up, each device (about 4 s, T5).** Generate keys; join the DHT (from cached nodes, the nodes in an invite link, or public bootstrap hosts); learn own public address and NAT class; try IPv6 and port mapping; find relays in the relay swarm and connect to 2–3 as anchors if any exist.
2. **Alice creates the invite.** Her device builds the invite bundle and caches it on her anchors (with a 7-day hold for `invite_tag`), on her mailboxes if any, and on the DHT; it announces on `invite_knock`. She sends the link over any channel.
3. **Bob opens the link, possibly days later, Alice possibly offline.** His device fetches the invite bundle: `get_peers` on the `tag`/`held` infohash of `invite_tag` → an anchor or holder → bundle (about 1 s); or the DHT items directly (about 0.3 s each); or from Alice herself if step 4 connects first.
4. **In parallel, Bob tries to reach Alice live** with the race of §7.3, using `invite_knock` for tier 4 and `invite_onion_key` for tier 6. For a single-use invite he also sends an `InvitePunch` sealed with `invite_punch_key` to any anchor that serves `invite_tag`; the anchor forwards it down Alice's link, and Alice punches towards him (tier 3 signalling over the anchor, which mixes no net-channel message; M4 §15.28). If Alice is online this succeeds in 1–35 s depending on the tier and the rest happens over the direct flow.
5. **Bob sends the contact request** (and any first messages) to `invite_tag`. If Alice is offline it is held by her anchors, by any relay that accepted it, and by mesh carriers; Bob's device also keeps it and re-sends until acknowledged. Bob registers `reply_tag` with a hold at his own anchors.
6. **Alice's device becomes reachable** (Android: any time in the background; iOS: when the app is opened or a Bluetooth neighbour wakes it). It re-registers its tags, queries the `held` infohashes, collects Bob's request, validates `invite_psk`, creates the session and replies to `reply_tag`.
7. **Bob's device collects the reply** the same way. Both now hold each other's `tag_key`, `addr_key` and mailbox lists; all later traffic uses presence records, mailboxes and the normal routing of §8.
8. **Safety code.** The contact stays "unverified" until the users compare the code.

Limits: with no relays at all in the network and no mailboxes, the cached bundle exists only on the DHT and lapses about 2 hours after Alice goes offline; Bob's request then waits on his own device, and the two connect when both are online (his knock announcements persist while his app runs). Holding relays are other users' devices and may disappear; this is why the bundle and the request are placed on several.

### 7.6 Path upgrade and failover (D16)

A flow is not tied to the path it started on. A **flow** is an end-to-end object (`flow_id`, keys derived from the session, end-to-end sequence numbers); a **leg** is one concrete path carrying it (a direct QUIC connection, a peer-relay circuit, a Bluetooth live path, a Tor stream). A flow can have several legs at once. Every leg is bound to the flow by a proof of the flow key during its handshake, so a leg cannot be attached by anyone else.

**Finding better legs.** After the first leg is up, the race of §7.3 keeps running for 30 s, then re-runs every 30 s (backing off to 2 min) and immediately on any network-change event from the OS (Wi-Fi joined or lost, mobile data up, address change, new Bluetooth or Wi-Fi Aware neighbour). Candidate addresses are exchanged over the existing leg. Only tiers permitted by the flow's privacy setting are tried ("hide my IP" excludes all direct tiers).

**Ranking.** Each leg has a measured score from round-trip time, loss, jitter and available rate (per-leg congestion control), with fixed penalties for metered and battery-costly links. Static tier order is only the tie-break. Three rules decide switches (`docs/ALGORITHMS.md` §7, measured there): an *elective upgrade* needs the candidate to be better by 20% or 30 ms on a slow average for 2 s, with the required margin doubling after each recent switch; an *escape* leaves a leg that has gone silent for 300 ms or sharply worse than its own norm at once; a *return* goes back to the escaped leg when it has recovered for 3 s. In simulation this cut switches between two equal noisy paths from 13.5 to 1.4 per 10 minutes while still upgrading within 2 s when a clearly better path appeared.

**Upgrade, make-before-break** (realtime flows: calls):

1. *Probe* (1 s): the new leg carries duplicates of live media packets. This measures it under real load without risking the call.
2. *Overlap* (at least 1 s and at least twice the current jitter-buffer depth): every packet is sent on both legs. The receiver plays whichever copy of each sequence number arrives first and drops the other. No packet depends on the old leg any more, and none has yet been entrusted only to the new one.
3. *Switch*: the sender stops using the old leg. The receiver's jitter buffer now sees packets arriving earlier; it shortens its delay gradually by time-scaling audio (at most 12% faster, pitch preserved) and skipping no frames, so there is no audible jump. Video continues without a keyframe, because the packet sequence is unbroken; the sending rate starts at the old leg's rate and is raised by the new leg's congestion controller.
4. *Standby*: the old leg is kept alive with keep-alives only, as long as it costs nothing significant (not on metered data unless it is the only alternative).

**Failover.** If the active leg delivers nothing for 300 ms during media, the sender switches to the standby leg at once and re-runs the race for a replacement. With a standby the interruption is at most the detection time and is concealed by Opus loss concealment and DRED redundancy. With no standby the call shows "reconnecting", conceals up to 1 s of audio, and resumes when the race yields a leg; it ends after 30 s without one.

**Reliable flows** (bulk media, device sync): no duplication. The transfer opens on the new leg with `ResumeAt{offset}`; the old leg finishes what is in flight and closes. PRM transfers (§11) need nothing at all: symbols are path-independent.

**Limits.** An upgrade is seamless because both legs exist during the change. The sudden loss of the only path cannot be seamless; it is bounded as described under failover. Mixed message circuits (§9.2) are never "upgraded" to direct paths, since their purpose is to avoid them.

---

## 8. Routing (`hp-route`)

### 8.1 Blinded tags

Routing never sees an account or device identifier. It sees 8-byte **tags**:

```
device tag   = BLAKE3-keyed(tag_key_A,  "dev"  ‖ device_id ‖ epoch)[..8]
account tag  = BLAKE3-keyed(tag_key_A,  "acct" ‖ epoch)[..8]             (content chunks only, §8.4)
mailbox tag  = BLAKE3-keyed(mbox_key_A_i, "mbox" ‖ epoch)[..8]          (i = mailbox index, §8.4)
group tag    = BLAKE3-keyed(group_tag_key, "grp" ‖ epoch)[..8]          group_tag_key = KDF(group_secret, "tag")
invite tag, reply tag   constant for the life of one invite (§5.3)
recovery tag            derived from root_seed, used only during recovery (§5.5)
```

Epoch = 24 hours. Only holders of the relevant key (A's contacts; a group's members) can compute a tag, so only they can address A, and nobody else can link tags across epochs. A device listens for its tags of the current and the previous 3 epochs (at least 72 h, the maximum bundle lifetime on strangers' devices). Exact derivation: `docs/ALGORITHMS.md` §1. The same tags are used on radio links and for tag delivery over the internet (§7.4): a gateway that carried a bundle out of an offline area must be able to resolve the tags it sees, so a separate internet derivation is not possible. Consequence: whoever carries a bundle can look up which relay currently serves its tags.

### 8.2 Interest filters and the tag horizon

The algorithms and their measurements are in `docs/ALGORITHMS.md` §1, §2 and §5; this is the summary.

- After link setup each side sends an **interest filter**: a Bloom filter of 32 768 bits, 4 positions per tag, containing every tag it listens for: its own, those of contacts it serves as mailbox, its groups'. Positions are derived with a public salt that changes every hour, so filters can be combined across neighbours but cannot be compared across hours. It is sent as a compressed position list, about 390 B. One with more than a quarter of its bits set counts as none, because it would match nearly every bundle.
- Each node keeps a **heard sketch**: four Bloom filters, one per half hour, each the union of the interest filters of the devices it met in that half hour. A carrier uses a neighbour's sketch to ask "were you recently near a device that listens for tag T?" without either side learning who that device is. This is the steering signal that replaces cleartext encounter histories. Knowledge is first-hand only; sketches are never merged from neighbours.
- For live paths, each node also tells its neighbours the union of its current neighbours' interest filters, which gives a **live horizon of 2 links**.
- Limit: because the salt is public and hourly, a node that connects to the same device twice within one hour can recognise it by its filter, even though the device's link identity rotated in between.

### 8.3 Bundle format (480 B, fixed)

```
 0   1  ver
 1   1  class: priority (3 bits) | kind (msg, symbol, ack, control)
 2   1  hops_left            mutable
 3   1  copies               mutable; spray tokens as a plain count (1..=255). Splitting gives floor(copies/2) and keeps the rest
 4   4  expiry               unix time / 60
 8  16  bundle_id            BLAKE3(bytes 0..2 ‖ 4..8 ‖ 32..480)[..16]   (everything except the two mutable bytes, itself and the nonce)
24   8  postage_nonce        proof of work over bundle_id
32  40  5 × 8 B tags         unused slots are random
72 408  sealed payload       (§6.3), padded
```

Relays verify `bundle_id` and postage, deduplicate on `bundle_id`, and never learn anything else. The payload of `msg`, `ack` and `control` bundles is a sealed envelope (§6.3). The payload of a `symbol` bundle is `ver (1) ‖ object_id (16) ‖ symbol_index (4) ‖ symbol (320) ‖ MAC (12)` plus 55 B of zero padding (§11); it does not pass through the ratchet.

Link framing: an S frame (512 B) is `ver (1) ‖ type (1) ‖ flags (1) ‖ len (2) ‖ body (491: one bundle of 480 plus 11 zero bytes) ‖ AEAD tag (16)`; an M frame (1024 B) is the same header with a 1003 B body holding up to two bundles, or one circuit cell, or flow data. The AEAD covers the header. Exact layout: `docs/spec/M0-wire-and-crypto.md` §6.1.

### 8.4 HushRoute: delivery without a path

For each bundle a carrier holds, on meeting neighbour N (exact decision order, contact procedure and transmit order: `docs/ALGORITHMS.md` §3–§4):

1. **Deliver** if any bundle tag is in N's interest filter. Recipients acknowledge with an `ack` that carriers use to purge copies. Each bundle carries `ack_commit = BLAKE3(ack_secret)[0..8]` in tag slot 5; the 16 B `ack_secret` is derived from keys only the two ends hold, so only the recipient (or the sender) can produce it. A carrier accepts an ack only for a bundle it holds and checks it against that bundle's commitment (`docs/ALGORITHMS.md` §3). Content chunks and group bundles are not acknowledged; they expire.
2. **Live path**: if one of N's current neighbours listens for a tag, hand the bundle to N.
3. **Uplink**: if N advertises `uplink` and no tag was found locally, give N one copy for tag delivery over the internet (§7.4), preferring an unmetered uplink.
4. **Spray**: if `copies > 1`, give N half (binary spray, initial 8 copies, 12 for the highest priority).
5. **Focus**: with one copy left, hand it over if N's heard sketch shows a more recent encounter with any of the bundle's tags than the carrier's own.

**Mailboxes (D20).** Mailbox duty is automatic and mutual: being someone's contact means holding messages for them when asked, with no prompt on either side. Each account's app picks up to 5 mailbox contacts by uptime and encounter frequency and re-evaluates the choice daily; the user can exclude specific contacts from being their mailbox but cannot refuse to serve. A device stops accepting new owners when its total mailbox storage reaches `MAILBOX_TOTAL_CAP`; the asking account then picks another contact. The account gives each mailbox i a key `mbox_key_i` and gives all its contacts the list of `mbox_key`s. Senders put the device tag plus up to 3 mailbox tags (and for groups the group tag) in the bundle's 5 tag slots. A mailbox stores bundles for up to 30 days within a per-owner quota (100 MB), re-derives current tags, and hands over on encountering the owner by any link or over the internet. Carriers cannot tell mailbox tags from device tags. Senders choose **3 of the recipient's mailboxes per bundle** for redundancy (D5); spray copies of one bundle are identical bytes, so the choice is per bundle, not per copy. Content chunks of a large message are addressed to the recipient account's **account tag** (one tag that all of its devices listen for) and its mailbox tags, so every device receives them directly.

**Budgets and abuse control.**

- Relay store: 200 MB, evict by (priority, remaining lifetime, postage bits). Per-neighbour token bucket. How much a device carries follows the contribution policy of §7.4; there is no user switch.
- **Postage**: `BLAKE3(bundle_id ‖ nonce)` must have at least 22 leading zero bits for message-kind bundles (about 0.3 s on a phone; 18 bits measured at 18 ms) and 16 for symbol bundles (about 5 ms); more bits buy higher eviction priority. Bundles arriving over an authenticated contact session need none (M4 spec §15.15: a link counts as authenticated once the contact has named, inside the end-to-end session, a value derived from that link's secret; such bundles stay on that link and are stamped later if not acknowledged within 20 s or if the link goes down; provisional, for orch). Minting may use the device's GPU beside its CPU (crate `hp-mint-gpu` on `wgpu`, owner decision of 2026-12-04; M4 spec §15.16): the same function and difficulty, and every nonce is checked on the CPU with the `blake3` crate.
- Random forwarding delay 0.2–2 s and shuffled transmit order per contact event (§9.1).

### 8.5 Live paths on the local mesh

When a tag is within the live horizon (2 links), the sender can open a **flow**: a `PathProbe` follows it, each hop installs a circuit entry (incoming link, 4 B circuit ID → outgoing link), the destination answers along the reverse path, and the endpoints run an end-to-end handshake over it. Used for voice over 1–2 Bluetooth hops, quick interactive chat, and symbol streaming. Paths are torn down after 30 s idle and re-probed on break.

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

A group is a 32 B `group_id`, a `group_secret` (derives group tags and the state-encryption key), and a **membership log**: a hash-linked causal graph of operations (listed in §10.4), each carrying a hybrid signature from the acting device's DSK and the hashes of its predecessors. Any member can replay the log and reach the same state. An operation is valid only if its author held the required role in the state formed by the operation's own predecessors. Concurrent conflicting operations resolve deterministically: an operation by a member whose removal, demotion or mute is concurrent is void; `Remove` beats `Add` of the same member; ties break by the lower operation hash. Operations are rare, so the 3.4 KB signature is acceptable.

### 10.2 Encryption: sender keys over pairwise PQ sessions

- Each member device holds, per group, a **sender key**: a symmetric chain key (ratcheted per message for forward secrecy) and an Ed25519 signing key. It distributes them to every other member device through the pairwise Triple Ratchet sessions (about 100 B each, batched with other traffic).
- A group message is encrypted once, signed once (64 B), and addressed with the group tag alone (the other tag slots are random). It costs one bundle regardless of group size.
- **Offline members.** Each member gives its mailboxes the `group_tag_key` of each of its groups. This key derives tags only; it cannot decrypt anything. Mailboxes add those group tags to their interest filters and hold group bundles for their owner within the owner's quota. A mailbox therefore learns how much traffic its owner's groups carry, and nothing else.
- **Removal or device revocation**: `RotateSecret` changes `group_secret`; every remaining device generates a new sender key lazily before its next send and distributes it to the remaining members only. Cost: n−1 small pairwise messages per active sender. For 250 members this is the dominant group cost and is why D4 caps the size.
- **Post-compromise security**: sender keys also rotate every 7 days or 1000 messages.
- New members receive current sender keys from each sender on that sender's next message, never past keys. Earlier history is not shared with newcomers (owner decision); no history-sharing feature is to be built.
- Pairwise sessions between group members who are not contacts are created from manifests exchanged through the group log.

### 10.3 Stated limits

- Authenticity between group members rests on Ed25519, so a future quantum-capable *member* could forge another member's group messages. Confidentiality is fully post-quantum. `suite_id` allows moving to a compact PQ signature when one is standardised and implemented.
- Devices that share a group tag insert the same tag into their interest filters. Per-link salting hides this from passive observers; a relay that carries a group bundle and tests each neighbour's filter can learn which nearby devices listen for that tag during that epoch.
- A removed member keeps everything received before removal.
- Mute and read-only (§10.4) are enforced by every honest member's app, not by a server. A modified app can still transmit a forbidden message, but every other member's app discards it unseen; it cannot be forced onto anyone's screen.

### 10.4 Roles, permissions and group settings (D14)

Three roles: **owner** (the creator; exactly one), **admin**, **member**.

| Action | Operation | Owner | Admin | Member |
|---|---|---|---|---|
| Change name (≤ 64 B), description (≤ 512 B), picture (a PRM object reference) | `SetProfile` | yes | yes | no |
| Add a member directly | `Add` | yes | yes | only if `add_members = all` |
| Remove a member | `Remove` (+ `RotateSecret`) | yes | yes | no |
| Mute / unmute a member, optionally until a time | `Mute{member, until, cutoff}` / `Unmute` | yes | yes | no |
| Make the group read-only for non-admins, or reopen it | `SetPolicy{send: all \| admins_only, cutoffs}` | yes | yes | no |
| Choose who may add members | `SetPolicy{add_members: admins \| all}` | yes | yes | no |
| Promote a member to admin | `SetRole` | yes | yes | no |
| Demote or remove an admin | `SetRole` / `Remove` | yes | **no** | no |
| Create or revoke a group invite link, approve join requests | `CreateLink` / `RevokeLink` / `Add` | yes | yes | no |
| Transfer ownership | `TransferOwner` | yes | no | no |
| Leave | `Leave` | after transferring ownership | yes | yes |

Rules:

- Only the owner can act against an admin. Admins therefore cannot remove each other, and no pair of concurrent operations can leave the roles in a cycle; the conflict rules of §10.1 are sufficient.
- If the owner's account is lost for good, the group continues with its admins; nobody can then demote an admin. There is no automatic successor (owner decision); ownership changes only by an explicit `TransferOwner` from the current owner.
- **Mute** means the member still receives everything but cannot post. **Read-only** means only the owner and admins can post. In both states the affected members' apps disable the composer, and may still send receipts and `Leave`.
- **Cut-offs make restrictions exact and impossible to evade by back-dating.** `Mute` carries the muted member's last sender-chain counter seen by the acting admin; `SetPolicy{send: admins_only}` carries that counter for every non-admin member (about 6 B per member, at most 1.5 KB). Every receiver discards messages from a restricted sender whose counter is above the cut-off, until an `Unmute` or reopening operation, which carries the counters from which sending resumes. A message that was in flight when the restriction was issued and has a counter above the cut-off is discarded for everyone, and its sender's app marks it "not delivered: you were muted" or "group is read-only".
- Restrictions need no key rotation. `Remove` does (§10.2).
- A muted or removed member, and a non-admin in a read-only group, cannot be told apart by relays; relays never see roles.

### 10.5 Joining a group (D15)

**Direct add.** An authorised member issues `Add` for one of their own contacts and sends that contact a **welcome** over their pairwise session: `group_id`, `group_secret`, the log, the roster's manifest hashes. The added user's setting "who can add me to groups" applies: *contacts* (default; joins immediately), *contacts, ask me first* (the group appears as an invitation to accept or decline; declining emits `Leave`), or *nobody* (links only). Adds from blocked accounts are dropped.

**Group invite link** `hushpeer://g/…`: carries `group_id`, a 32 B `ginvite_seed`, expiry and a few DHT nodes. It uses the reusable-link machinery of §5.3 with these differences:

| Aspect | Group link |
|---|---|
| Created by | Owner or an admin, with a `CreateLink{link_id, approval: required \| none, max_uses, expiry, joins_per_hour}` operation in the log, so every member's app knows which links are valid. |
| Who answers requests | **Any admin device**, not only the creator's. The link seed and the link's invite prekey are sent to all admin devices over pairwise sessions and re-sent when an admin is added; they are rotated when an admin is demoted or removed. All admin devices listen on the link's tag and hold reservations for it at their anchors, so a join works whenever any one admin is reachable, or is held until one is. |
| Cached preview | Group name, picture placeholder (ThumbHash), member count, and whether approval is required. The creator can reduce this to the name only. |
| Join request | The joiner's key bundle, display name, mutual-contact tokens (checked against the handling admin's contacts), optional access word, and escalating work, exactly as in §5.3. |
| `approval: none` | The first admin device that receives a valid request issues `Add` and sends the welcome automatically, subject to `max_uses`, the 250-member cap and `joins_per_hour` (default 10; further requests wait). |
| `approval: required` (default) | Requests appear in the group's "Join requests" for all admins with the *Known* / *Others* lanes and hidden names of §5.3; any one admin approves or rejects. Two admins approving the same request produce two identical `Add` operations, which merge. |
| After joining | Each member's app sends the newcomer its sender key before its next message (§10.2). The newcomer sees messages from that point on, not earlier history. |
| Revocation | `RevokeLink`; prekeys are deleted and reservations cancelled. Members who joined through the link stay. |
| Abuse | Lanes, escalating work, per-link flood detection and protected mode as in §5.3. In addition, `joins_per_hour` and `max_uses` bound how fast an open link can fill a group, and "revoke link and remove everyone who joined through it in the last N hours" is offered as one admin action (each `Add` records its `link_id`). |

As with reusable personal links, no live connection is made before acceptance, so holders of a group link cannot learn any admin's IP address. Group invite links never reveal the member list; a joiner learns the roster only from the welcome.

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
| Text | zstd with a shipped dictionary (ID in header) before encryption, then padded to the bundle | | | |

Attachments are images, videos and voice notes only (D19); there is no general file transfer. The largest attachment is 4 GB. Above the 256 KB stranger cap (item 6), data is carried only by the parties' contacts and mailboxes within their quotas and over live paths; a layer larger than 8 MB travels only over a live path between the two parties' own devices, so large media never burdens anyone else. Objects above 32 MB are split into RaptorQ source blocks; over a direct flow they are streamed uncoded (item 7) and resumed by offset.

2. **Sealing.** Each layer is encrypted with XChaCha20-Poly1305 in 64 KiB segments under a key derived from the message's content key, giving `object_id = BLAKE3(ciphertext)[..16]`.
3. **Rateless coding.** Each sealed layer is expanded with RaptorQ (RFC 6330) into an unbounded stream of symbols; any K (+0 to 2) distinct symbols rebuild it. Symbol size 320 B for layers up to 256 KB (one symbol per bundle), 960 B above (fast links only). Each symbol carries `object_id`, symbol index and a 12 B MAC keyed by the object key so receivers discard forged symbols before decoding; relays never re-code. `object_id` is visible to carriers, so a carrier can tell that several symbol bundles belong to one object and estimate its size; it learns nothing about content, sender or recipient.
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

- **Signalling**: `Offer{call_id, media, expires_at}`, `Answer`, `Candidates`, `Cancel`, `Hangup`, `AnsweredElsewhere` as highest-priority messages over the existing sessions, sent on every available path at once. Ringing starts when the offer arrives; media starts when the §7.3 race yields a flow, and moves to better paths during the call (§7.6).
- **Who can call**: offers are accepted only from contacts by default; a setting extends this to members of shared groups. Offers from blocked accounts and from anyone else are dropped without ringing and without any reply. Calls from a contact can be silenced per contact.
- **Several devices**: the offer goes to every device of the callee, and all ring. The first `Answer` wins: the caller sends `Cancel` to the callee's other devices, and the answering device sends `AnsweredElsewhere` to them through own-device sync as a second route. The caller's other devices show "call in progress on another device". If both parties call each other at the same moment, the offer from the lower `account_id` stands and the other side answers it automatically.
- **Ringing time and missed calls**: an offer expires 45 s after it was created. An offer that arrives after `expires_at` does not ring and is shown as a missed call. Independently, when a call is not answered the caller's device writes a *call attempt* entry into the conversation; it is an ordinary message, so it is stored, carried and delivered like one and reaches the callee even if the offer never did. Completed calls leave an entry with duration, synchronised to both parties' devices.
- **Changing network mid-call**: handled by §7.6. An address change on the same link uses QUIC connection migration; a change of link (Wi-Fi to mobile data, or losing internet while a Bluetooth neighbour is in range) adds a new leg and overlaps before the old one is dropped when the old one is still alive, and fails over when it is not.
- **Keys**: `call_key = HKDF(ratchet exporter, call_id)`; media packets use ChaCha20-Poly1305 with a 4 B truncated counter, which is also the flow's end-to-end sequence number used for de-duplication across legs (§7.6). Post-quantum because the session is.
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

- One SQLCipher database (`rusqlite`, bundled SQLCipher, AES-256, key from §5.2) holding identity, manifests, sessions, groups, conversation graphs, message bodies, routing state. Write-ahead log on, `secure_delete` on, `synchronous = FULL` (measured commit: 0.9 ms desktop NVMe, 81 µs phone; spike S5). SQLCipher's own logging is off. The bundle is SQLCipher 4.20.0 with statically linked OpenSSL 3.6.3 (`rusqlite` feature `bundled-sqlcipher-vendored-openssl`); a build in which OpenSSL lacks its assembly AES on x86-64 MUST fail rather than fall back to table-based AES.
- Attachments: files encrypted with XChaCha20-Poly1305 in 64 KiB segments, named by `object_id`.
- Relay store (other people's bundles, mailbox contents): a separate database file (`synchronous = NORMAL`) with hard quotas so it can be wiped independently and can never starve the user's own data.
- Disappearing messages: per-conversation timer; expiry deletes rows, blobs and skipped-message keys.
- Session state is written before a message is released to the network (crash safety for ratchets).
- The existing `hushpeer-core` (`TextArena`, `CompactMessage`, plaintext `HUSH02` files) remains the UI's in-memory view model. Its on-disk persistence MUST be disabled once `hp-store` is connected; nothing unencrypted is written to disk.

---

## 14. Threat model summary

| Adversary | Outcome |
|---|---|
| Records all traffic today, has a quantum computer later | Learns no content: every key agreement is hybrid ML-KEM-768 + X25519, at link, circuit, session and ratchet level. |
| Bluetooth/Wi-Fi eavesdropper nearby, or LAN observer | Sees fixed-size encrypted frames (on QUIC links, 1 252 B datagrams whose inner packet length and padding are masked; no SNI) between rotating identifiers. Learns that Hushpeer devices are present, and how many datagrams flow and when (no cover traffic on LAN or radio links). |
| Malicious mesh relay or mailbox | Cannot read, forge or attribute bundles. Can drop them (countered by multi-copy and multiple mailboxes), can learn which neighbour accepts a given tag for one epoch, can track a tag it has seen for up to 4 days, and can recognise a device it connects to twice within one hour by its interest filter. A carrier can look up which relay serves a bundle's tags (not the recipient's own address). Can tell a ratchet message from a session-setup fragment or a content chunk, and a multi-bundle object's size to 370 B (M1; M2 revisits). |
| Malicious internet relay / anchor | Sees its clients' IPs and opaque tags; one hop of a circuit. Guard + exit collusion links sender and recipient. |
| DHT observer | Sees IPs publishing and fetching opaque rotating keys. Can enumerate relay IPs (public by design). Cannot enumerate users or the social graph without `addr_key`s. |
| A contact | Can learn your IP when a direct flow is used (unless "hide my IP"), can see your presence and can address you. Can register your address tags at your anchor, since it knows them (M4 §6.1): it then gets copies of the sealed bundles that reach you there, which it cannot open, and sees how many come and when; you still get all of them. Can be cut off by rotating `tag_key`/`addr_key`. |
| Holder of a reusable invite link | Cannot learn the inviter's IP, show the inviter any content, or flood the *Known* lane. Can delay unknown requesters on that link while the inviter is offline, at a compute cost that grows with every genuine retry; ends on revocation. |
| Holder of an invite who claims to be someone else (a contact's account and device ids are known to that contact's contacts) | Can be asked about and accepted, as anyone can, but nothing it sends is shown or takes effect, and nothing meant for the real contact goes to it, before a manifest signed by the claimed account lists its device. Cannot tell from how the inviter's device answers whether that account is a contact there. |
| A contact who sends a link to a site they control | Learns nothing: a receiving device never makes a network request because of message content (§6.5). The receiver contacts the site only by choosing to open the link. |
| Blocked account | Loses the ability to address, locate or call the user after key rotation. Still receives the user's messages in shared groups. Can return only as a new, unknown account through a fresh invite. |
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
| `hp-store` | wire, crypto, platform | §13. |
| `hp-identity` | wire, crypto, store | §5. |
| `hp-session` | identity | §6. |
| `hp-link` | wire, crypto | `Link` trait, HLink, link manager, `quic` and `tor` backends (features). |
| `hp-link-ble` | link | Shared BLE framing/state machine + per-OS shim behind a `BleRadio` trait. |
| `hp-platform` | crypto | Trait definitions for OS services: `KeyVault`, `BleRadio`, `WifiAware`, `PortMapper`, `PowerState`, `AudioIo`, `VideoCodec`, `BackgroundRunner`; and their Android (JNI + Kotlin in `android/`), iOS/macOS (Swift + C ABI in `ios/`), Windows, Linux implementations. |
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

**UI seam (`hp-api`).** `Node::start(config, platform) -> (CommandSender, EventReceiver)`. Commands (`CreateAccount`, `RestoreAccount{words, display_name}` and `ShowPhrase` → `Phrase` (owner, 2026-12-02, M4 spec §15.8; written `RestoreFromPhrase` here before), `LinkDevice`, `RevokeDevice`, `CreateInvite{kind}`, `RevokeInvite`, `OpenInvite`, `AnswerRequest`, `Block`, `Unblock`, `SetProfile`, `SendText`, `SendAttachment`, `CreateGroup`, `GroupOp{…}`, `CreateGroupLink`, `StartCall`, `AnswerCall`, …) are plain enums; events (`MessageReceived`, `MessageStateChanged{queued, carried, in_mailbox, delivered, read}`, `TransferProgress{layer, percent}`, `ContactRequest{lane}`, `InviteFlood`, `GroupChanged`, `LinkStateChanged`, `CallState{…, leg_kind}`, …) arrive on a channel the GPUI side drains on its own executor. No `hp-*` type other than `hp-api`'s crosses into UI crates, and no GPUI type enters `hp-*`.

**Engineering rules for the implementer.**

1. All time comes from an injected `Clock`; all randomness from an injected `Rng`. Nothing in `hp-route`, `hp-session`, `hp-group`, `hp-mix`, `hp-media` calls the OS clock, the network or the filesystem directly. This is what makes `hp-sim` and deterministic tests possible.
2. Every state machine (HLink, session setup, ratchet, circuit, connection race, PRM transfer, call) is a pure `fn step(state, input) -> (state, Vec<Output>)` with I/O performed by a thin driver.
3. Parsers reject trailing bytes, unknown versions and out-of-range lengths; no parser allocates more than its input length; no `unwrap`/`expect`/indexing on network-derived data.
4. No logging of keys, tags, addresses or message content at any level in release builds.
5. A wire-format change requires a `hp-wire` version bump and a golden-vector update in the same commit.
6. **Specification first.** This document fixes behaviour and structure, not every byte. Before code for a milestone is written, its exact formats, state machines and error cases are written to `docs/spec/M<n>-<topic>.md` and approved by the owner. Where the spec has to deviate from this document, the deviation is listed at the top of the spec and this document is updated in the same change.
7. Where this document is silent or contradicts itself, stop and ask; do not pick an interpretation silently.

---

## 16. Milestones and acceptance tests

Each milestone ends with all earlier tests still passing. "Sim" tests run in CI without radios.

| M | Deliverable | Acceptance |
|---|---|---|
| M0 | Workspace, `hp-wire`, `hp-crypto`, `hp-bench` | Known-answer tests for X-Wing, ML-DSA, HKDF, key blinding; round-trip + fuzz (10 min each, no crash) for every wire type; benchmark within 3× of T1. |
| M1 | `hp-store`, `hp-identity`, `hp-session` | Two in-process accounts with 2 devices each exchange 10 000 messages with random loss, reordering and duplication; property tests for forward secrecy and post-compromise recovery (state snapshot at step i cannot decrypt step j outside the allowed window); the Rust session layer and the independent Python reference produce identical transcripts on at least 20 conversation scripts; phrase restore yields the same `account_id`. |
| M2 | `hp-sim`, `hp-route` | Reproduce measurement A1 of `docs/ALGORITHMS.md` with the production `hp-route` code, and run the six checks of its §16 (if a target is missed, report before tuning): in the cross-community scenario, delivery ≥ 97% at ≤ 35 transmissions/message with 0% online, and ≥ 98% at ≤ 27 with 30% online (owner decision 2026-11-30: the gate was ≤ 25; production measured 99.5% at 26.4, the cost of keeping last copies and verified acks); relay store never exceeds quota; no account or device identifier appears in any frame (checked by a wire tap in the simulator). |
| M3 | `hp-link` (QUIC + LAN), `hp-node`, `hp-api`, `hp-cli` | A desktop and a phone (owner decision: the PC and the Galaxy S25 Ultra, `hp-cli` over `adb`) on one LAN discover each other and chat through `hp-cli`; UI shows live messages through `hp-api`; captured traffic contains only fixed-size frames. Every row of §6.5 has a test, including: edit arriving before its target, edit after 24 h rejected, delete by a non-sender non-admin rejected, forward shares no identifier with the original, read receipts reciprocal, typing never emitted as a bundle; the sender's link-preview fetch refuses private, loopback and link-local targets, including by redirect; a network tap on a device receiving a message with a link and a preview records no outbound request caused by it. Contribution policy: each row of the §7.4 table is exercised with simulated power and network states, and no command exists that disables it. |
| M4 | `hp-net`: presence, race, knock, anchors, tag delivery | (M4 N1: tiers 3/4/5 are proven in a NAT simulation until a reachable network exists; see §7.3.) Two machines behind different NATs connect with no manual configuration: via tier 3 with a relay present, via tier 4 with none (≤ 40 s); presence lookup ≤ 1 s warm; symmetric-NAT pair falls back to peer relay. Offline first contact (§7.5): A creates an invite and goes offline; B opens the link, sends a request and a message, goes offline; A returns through a different relay and receives both; B returns and receives A's reply. Same test with no relays and both online completes through tier 4. Invites: a second request on a single-use link is rejected; three accounts join through one reusable link, each needing confirmation; after revocation a fourth request fails; a wire tap confirms the inviter's address never appears to a reusable-link requester before acceptance. Abuse (sim): with 10 000 junk requests injected while the inviter is offline, a request with a mutual-contact proof is delivered on the inviter's return, and a stranger's request is delivered within its escalation schedule; held ordinary messages are unaffected; protected mode triggers. Blocking: after a block and key rotation, the blocked account's bundles are undeliverable and its presence lookups fail; the block survives phrase recovery. |
| M5 | Multi-device, `hp-group` | Link, sync, revoke; 250-member simulated group with partitions that merge to identical state on every member; removed member cannot decrypt later messages; concurrent add/remove cases from §10.1 covered by tests. Roles (§10.4): every row of the permission table is tested for each role, including rejection of an admin's attempt to demote an admin; a muted member's message with a counter above the cut-off, and a back-dated one, are discarded by all members; read-only mode and reopening converge across a partition. Joining (§10.5): direct add under each "who can add me" setting; join through a group link handled by an admin other than the link's creator while the creator is offline; approval and open modes; `max_uses` and `joins_per_hour` enforced; revoked link rejects; "revoke and remove recent joiners" works. |
| M6 | `hp-link-ble` on Android, Windows, Linux | Phone ↔ phone and phone ↔ desktop over BLE with Wi-Fi off; a 3-device line delivers a message end to end with the middle device a stranger; Android delivers with the app in background. |
| M7 | `hp-media` | Sim: 150 KB image over 20 intermittent carriers reaches L1 before L2 and completes at ≤ 1.15× bytes received; real: photo over 2 BLE hops shows preview in < 5 s; switching Wi-Fi on mid-transfer completes without resending held symbols. |
| M8 | `hp-mix` | 3-hop circuits between `hp-cli` relays; measured mean added latency 1.5 s ± 20%; a relay's view contains no end-to-end identifiers; cover traffic respects the power/metered policy. |
| M9 | Tor link | Two nodes with UDP blocked exchange messages over onion services; onion hosting stops when another inbound path exists. |
| M10 | `hp-call` | LAN call: one-way latency < 150 ms, intelligible at 5% loss; internet call across NATs; BLE 1-hop voice call; packet sizes constant on the wire. Path upgrade (§7.6), with virtual links in `hp-sim` and on real devices: a call starts on a peer relay and a direct path appears 3 s later: the call moves to it with zero lost sequence numbers, zero concealed audio frames and no playout gap above 20 ms; two paths within the margin do not cause a switch; killing the active leg with a standby present interrupts audio for at most 400 ms; Wi-Fi switched off mid-call continues on mobile data. Multi-device: all callee devices ring, one answers, the rest stop within 1 s; simultaneous mutual calls merge into one. An expired offer shows as missed and does not ring; an unanswered call leaves a call-attempt entry on the callee after it was offline. Offers from blocked and unknown accounts never ring. |
| M11 | iOS, macOS, Wi-Fi Aware | BLE interop iOS ↔ Android in foreground and iOS-background ↔ Android; Wi-Fi Aware upgrade Android ↔ Android; iOS ↔ Android attempted and result recorded. **Every direct radio a platform has** (7Wdev, 2026-12-31; issue #1, 8237550039, 8237565426), Wi-Fi Direct and Apple's own link too: Bluetooth finds, and the best one that both share carries. Each gets a sheet before code: what it shows (address, name, the app), what the system asks the user, battery, background. *To be decided first:* if only contacts move up, the move tells everybody near who knows whom (M6 spec §6.1, rule 4). |
| M12 | Recovery, hardening | Trusted-contact recovery end to end with veto; all fuzzers 24 h clean; `cargo deny` and `cargo audit` clean; threat-model review; package for external audit of `hp-crypto`, `hp-session`, `hp-identity`, `hp-wire`. |

**Where each feature is built.**

| Feature | Crate | Milestone |
|---|---|---|
| Account, device keys, manifests, phrase restore, profile and display-name rules | `hp-identity` | M1 |
| Blocklist and address-key-set rotation | `hp-identity` (logic), `hp-node` (distribution) | M1 logic, M4 end to end |
| Invite objects (single-use, reusable), request lanes, mutual-contact proof, access word, request work | `hp-identity` | M1 objects and validation, M4 caching, holding and flood handling |
| Flows and legs, `ResumeAt` for reliable flows | `hp-net` | M4 |
| Realtime path upgrade and failover | `hp-net`, `hp-call` | M10 |
| Device linking, own-device sync | `hp-identity`, `hp-session`, `hp-node` | M5 |
| Group log, roles, restrictions, group links | `hp-group` | M5 |
| Message features of §6.5 | `hp-session` (content types), `hp-store`; sender-side link-preview builder in `hp-node` | M1 formats, M3 end to end |
| Contribution policy (§7.4) | `hp-node` policy engine, `hp-platform::PowerState` | M3 engine with simulated power states, M6 on devices |
| Trusted-contact recovery | `hp-identity` | M12 |

**Risk spikes.** Throw-away prototypes outside the workspace (`spikes/`), run early because their results can change the design. Each ends with a one-page result in `docs/spikes/`.

| Spike | Question | Needed before | If it fails |
|---|---|---|---|
| S1 | Does DHT-coordinated hole-punching (tier 4) work between real networks: home NAT ↔ home NAT, home ↔ mobile carrier, mobile ↔ mobile? Success rate and time over 50 attempts each. | M4 | Tier 4 becomes "works on some networks"; peer relays and Tor carry more; document the measured rate in §7.3. |
| S2 | BLE both roles on Android and Windows (GATT fallback), then iOS foreground and background as seen from Android. Throughput and reconnect time. | M6 (Android, Windows), M11 (iOS) | Narrow the supported background behaviour on iOS in §1.2; adjust frame pacing. |
| S3 | Arti onion-service hosting inside an Android app: start time, idle battery cost over 8 h. | M9 | Phones never host; Tor is outbound-only on mobile and desktops host. |
| S4 | `libcrux` crates build and meet the T1 bound on all five targets. | M0 | Fall back to the RustCrypto crates used in T1. |

---

## 17. Constants (initial values)

| Name | Value | Name | Value |
|---|---|---|---|
| `FRAME_S` / `FRAME_M` | 512 B / 1024 B | `BUNDLE_LEN` | 480 B |
| `TAG_LEN` / `TAG_SLOTS` | 8 B / 5 | `TAG_EPOCH` | 24 h |
| `TAG_LISTEN_EPOCHS` | 4 (current + 3) | `BUNDLE_MAX_LIFETIME` | 72 h (30 d in mailboxes) |
| `SPRAY_COPIES` / `_PRIORITY` | 8 / 12 | `LIVE_HORIZON` | 2 links |
| `FILTER_BITS` / `FILTER_HASHES` | 32 768 / 4 | `FILTER_SALT_PERIOD` | 1 h |
| `HEARD_BITS` (every link, unfolded; M2 G3) | 32 768 | `HEARD_BUCKET` / count / useful | 30 min / 4 / 2 |
| `FOCUS_MARGIN` | 0 buckets | `REACH_SATURATION` | 50% fill |
| `NODE_KEY_ROTATION` | 15 min radio and LAN (the LAN one is held while a device link is under way, §7.1), 24 h internet | `HLINK_TICKET_LIFETIME` | 24 h |
| `POSTAGE_BITS_MSG` / `_SYMBOL` | 22 / 16 | `RELAY_STORE_DEFAULT` | 200 MB |
| `MAILBOXES_MAX` / per bundle | 5 / 3 | `MAILBOX_QUOTA_PER_OWNER` | 100 MB |
| `MAILBOX_TOTAL_CAP` | 1 GB phone, 4 GB desktop, never above 10% of free disk | `ATTACHMENT_MAX` | 4 GB (images and video only) |
| `RELAY_RATE_CAP_METERED` / `_DAILY_CAP_METERED` | 128 kbit/s / 300 MB | | |
| `RELAY_RATE_CAP` / `_DAILY_CAP` | 256 kbit/s / 2 GB | `CONTRIB_BATTERY_REDUCED` / `_PAUSED` | < 50% / < 20% |
| `EDIT_WINDOW` | 24 h | `LINK_PREVIEW_MAX` | 1 MB, 5 s |
| `PRESENCE_EPOCH` | 6 h | `PRESENCE_MAX_IPV6` | 3 |
| `BUNDLE_HOPS_INITIAL` | 32 (provisional; M2 measures the hop counts actually used and proposes a final value) | | |
| `MANIFEST_MAX_DEVICES` | 8 | `MANIFEST_MAX_REVOKED` | 32 |
| `PRESENCE_REPUBLISH` | 45 min | `KNOCK_SLOT` / poll | 10 min / 30 s; 3 s (`KNOCK_POLL_FAST`) while an own invite is open or in the foreground, unless metered, Paused or in battery saver (owner, M4 C2) |
| `PRESENCE_LOOKUP_RETRY` | 5 s, 10 s, 20 s after a lookup that found no fresh presence, then `LEG_REPROBE` (M4 C2, orchestrator). A lookup that found nothing at all is first retried once at once (owner, 2026-12-09; M4 spec §15.31) | | |
| `ANCHORS` | 2–3 | `PUNCH_WINDOW` | 5 s |
| `CIRCUIT_HOPS` / lifetime | 3 / 10 min | `MIX_DELAY_MEAN_PER_HOP` | 0.5 s |
| `COVER_RATE` | 0.5 cells/s | `GUARD_LIFETIME` | 30 d |
| `SPK_ROTATION` | 7 d | `SENDER_KEY_ROTATION` | 7 d or 1000 msgs |
| `HQC_REKEY_EPOCHS` | 30: every 30th Braid epoch also carries an HQC rekey (M4c D6) | | |
| `MAX_SKIPPED_KEYS` | 2000 | `GROUP_MAX_MEMBERS` | 250 |
| `PRM_SYMBOL_SMALL` / `_LARGE` | 320 B / 960 B | `PRM_REDUNDANCY_L1` / `_L2` | 1.0 / 0.3 |
| `PRM_STRANGER_CAP` | 256 KB per message | `PRM_PROMOTE_HORIZON` | 10 min |
| `RECOVERY_DELAY` | 48 h | `GUARDIANS` default | 3 of 5 |
| `INVITE_LIFETIME` | 7 d | `ANCHOR_HOLD_QUOTA` | 256 KB per client |
| `REUSABLE_PREKEY_ROTATION` | 7 d (+7 d grace) | `REQUEST_INBOX_MAX` | 5000 per link on device |
| `REQUEST_WORK_BASE` / `_MAX` | w = 5 / 12, Argon2id 64 MiB, plus 12-bit postage | `REQUEST_RETRY_ESCALATE` | 6 h, w + 1 |
| `INVITE_TAG_QUOTA` | 232 KiB per reserved tag (M4c D7; was 128 KB) | `INTRO_TOKENS` | 48 × 16 B |
| `FLOOD_THRESHOLD` | 20 / 24 h or 5× weekly mean | `PROTECTED_MODE` | `min_work` + 3, ends after 72 quiet h |
| `KEY_ROTATION_BATCH` | 1 h | `GROUP_LINK_JOINS_PER_HOUR` | 10 |
| `GROUP_NAME_MAX` / `GROUP_DESC_MAX` | 64 B / 512 B | `GROUP_LINK_APPROVAL` default | required |
| `LEG_REPROBE` | 30 s, backoff to 2 min, and on network change | `LEG_UPGRADE_MARGIN` | 20% or 30 ms, ×2 per elective switch in the last 120 s (max ×16) |
| `LEG_PROBE` / `LEG_OVERLAP` | 2 s / max(1 s, 2× jitter buffer) | `LEG_HOLD` elective / escape | 10 s / 3 s |
| `LEG_EST_ALPHA` slow / fast | 1/32 / 1/4 | `LEG_RETURN_AFTER` | 3 s |
| `LEG_DEAD_AFTER` | 300 ms without packets | `CALL_RECONNECT_LIMIT` | 30 s |
| `JITTER_TIMESCALE_MAX` | 12% | `CALL_RING_TIMEOUT` | 45 s |
| `ANCHOR_HOLD_MAX` | 72 h (7 d for reserved tags) | `DISPLAY_NAME_MAX` | 64 B |
| `RECOVERY_BACKUP_HOLD` | 90 d (anchor hold of an account-state backup; owner, 2026-12-02, M4 §6.6) | `RECOVERY_LOOKBACK_WEEKS` | 14 (weeks of recovery tags a restoring device looks up; owner, 2026-12-02, M4 §6.6) |
| `SPK_GRACE` | 7 d | `REQUEST_KNOWN_MAX` | 1000 per link, never evicted |
| `DOOR_FIRST` / `DOOR_FACTOR` / `DOOR_MAX` | 2 h / 12 / 60 d (owner, 2026-12-30, M5c §3.4) | `DOOR_HALF` | 30 d |
| `INTRO_REST` | 90 d, then 365 d (owner, 2026-12-30, M5c §3.3) | `INVITE_KEY_LEN` / `_TAG_LEN` | 16 B / 12 B |
| `REQUEST_INBOX_BYTES` | 25 MiB per link (*Others*) | `ACCESS_WORD_MAX` | 32 B |
| `AKS_OLD_LISTEN` | 4 tag epochs | `PREKEY_FUTURE_SKEW` | 10 min |
| `SETUP_MAX_LEN` | 16 KiB | `RELAY_ITEM_OVERHEAD` | 64 B per item |
| `VAULT_BLOB_MAX` | 512 B | `INVITE_MBOX_EPOCHS` | 8 |
| `SKIPPED_KEY_LIFETIME` | 30 d | `SKIPPED_PER_SESSION_MAX` | 4000 |
| `PQ_UNSEALED_CHAINS_MAX` | 8 | `HINT_WINDOW` | 32 |
| `HELD_ENVELOPES_MAX` | 1000 per device, 72 h | `FRAGMENT_OBJECTS_MAX` | 64 |
| `FRAGMENT_DATA_LEN` | 390 B; 387 B with the list in the first one (owner, 2026-12-24; was 393) | `CONTENT_CHUNK_DATA_LEN` | 363 B (owner, 2026-12-24; was 370) |
| `SESSIONS_PER_PEER_DEVICE` | 2 not leaving; 6 held in all (`SESSIONS_HELD_MAX`, implementation) | `SESSION_RETIRE_AFTER` | 7 d |
| `SETUP_RESEND` | 10 min | `GAP_REQUEST_DELAY` | 60 s |
| `PENDING_EDITS_MAX` | 1000 per conversation | `PQ_PIECE_LEN` / `PQ_PIECES_MAX` | 32 B / 9 per message |
| `MAILBOX_HOLD_EPOCHS` | 31 (own and served tags recognised) | `ACK_SECRET_LEN` / `ACK_COMMIT_LEN` | 16 B / 8 B |
| `ACK_TABLE_MAX` | 50 000 | `ACK_OFFER_MAX` / `ACK_REQUESTS_MAX` | 400 / 64 per contact |
| `SUMMARY_MAX` | 2 000 | `BLOOM_BITS_PER_ITEM` / `BLOOM_HASHES` | 10 / 7 |
| `SKETCH_CACHE` | 5 min | `CONTACT_REEVALUATE` | 30 s |
| `REACH_MIN_INTERVAL` | 20 s | `PROBE_TIMEOUT` | 2 s |
| `MIX_DELAY_MIN` / `_MAX` | 200 ms / 2 s | `TOKEN_BURST` / `_RATE_M` / `_RATE_S` | 64 / 8 per s / 2 per s |
| `OWN_STORE_MAX` | 50 MB | `STORE_ITEM_OVERHEAD` | 64 B |
| `SUMMARY_RELEASED_S` | 6 h (released ids kept in the summary vector; M2 G1) | | |
| `QUIC_DATAGRAM_LEN` / `QUIC_MTU` | 1 252 B / 1 250 B (M3) | `LINK_CONNECT_TIMEOUT` | 10 s |
| `LINK_IDLE_TIMEOUT` / `LINK_KEEPALIVE` | 30 s / 10 s | `LINK_DIAL_BACKOFF` / `LINK_RECONNECT_MAX` | 3 s / 30 s |
| `MASK_HOLD` / `MASK_HOLD_MAX` | 200 ms / 64 per address | `MASK_PUBLIC_GRACE` | 10 s |
| `RECEIPT_BATCH` | 1 s | `TYPING_RESEND` / `TYPING_TIMEOUT` | 5 s / 8 s |
| `PREVIEW_MAX_BYTES` / `PREVIEW_TIMEOUT` | 1 MB / 5 s | `PREVIEW_REDIRECTS_MAX` | 5 |
| `PREVIEW_URL_MAX` / `_TITLE_MAX` / `_DESC_MAX` | 2 048 / 200 / 500 B | `POLICY_EVAL` | 60 s |
| `ROUTE_MSG_PARTS_MAX` | 64 | `POSITION_SET_DENSE_MAX` | 4 096 B |

The last eight rows were added with M2 (`docs/spec/M2-route-sim.md` §13); the seven before them with M1b (`docs/spec/M1b-session.md` §14); the ten rows before them with M1a (`docs/spec/M1a-store-and-identity.md` §12).

---

## 18. Open risks, in priority order

1. **Unaudited cryptographic composition.** Triple Ratchet re-implementation, sealed fan-out, blinded tags and HLink are new code. External audit is a release gate.
2. **Background execution on iOS** (§1.2 item 3) and aggressive battery management on some Android vendors.
3. **BLE interoperability and throughput** across five operating systems, particularly iOS background advertising as seen from Android and the GATT fallback on Windows.
4. **Small-network bootstrap.** With few relays, tier 3/5 paths and mix circuits are unavailable; the system degrades to tier 4 (slow connect) and Tor. The first desktop users matter disproportionately.
5. **Sybil relays** against circuits and tag delivery (§9.4).
6. **RaptorQ licensing** (§11.3).
7. **Mainline DHT dependence**: networks that block it, and the public visibility of relay IPs.
8. **Tracking windows**: up to 4 days for a relay that has seen a tag, and 1 hour for any node that reads a device's interest filter. Both follow from parameters chosen for filter size and delivery (`docs/ALGORITHMS.md` §0.1); shorter epochs and salt periods are possible at a measured cost.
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
