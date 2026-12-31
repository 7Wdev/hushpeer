# M3 spec — `hp-link` (QUIC + LAN), `hp-node`, `hp-api`, `hp-cli`

Status: **approved** (2026-11-30, `docs/spec/M3-approval.md`) with corrections K1 (no SNI) and K2 (positive LAN-interface selection) and answers Q1–Q7 applied.
Brief: `docs/briefs/M3-link-node-api.md`. Spike: `docs/spikes/quic-lan.md`. Step-0 answers: `docs/spec/M3-step0-answers.md` (H1, (a), (b), batching, MulticastLock).

---

## 0. Deviations, decisions and questions

### 0.1 Deviations from `HLD.md` and earlier specs (HLD §7.1, §6.5, §14, §16 and §17 updated with the approval)

| # | Where | Deviation | Why |
|---|---|---|---|
| V1 | HLD §7.1 "QUIC links … the peer proves its `node_key` by signing the TLS exporter" | A node has a **node identity pair**: X25519 (HLink, M6) and Ed25519. QUIC uses the Ed25519 key as a TLS 1.3 raw public key (RFC 7250). There is no exporter signature. | Brief decision 3. X25519 cannot sign. |
| V2 | HLD §7.1 frame sizes on QUIC; step-0 answer H1 | Every UDP datagram is a **masked envelope** of `QUIC_DATAGRAM_LEN` = 1 252 B (§2.4). The envelope masks **both** the length field and the padding. H1 masked only the length. | H1 asked that an observer learn nothing beyond "a Hushpeer datagram of 1 252 B". With the spike's zero padding, the first zero byte after the packet gives the length as plainly as a clear length field does. The padding is therefore a keyed stream too, and the receiver checks it, which also tells a right key from a wrong one (§2.4.3). |
| V3 | H1 "at the switch the receiver … drops the datagram if both [keys] give an invalid length" | A datagram that no current key opens is **held** for up to `MASK_HOLD` (200 ms, at most 64 per peer address) and retried when a new key for that address is registered. Only then is it dropped. | With plain dropping, the first 1-RTT packets that reach the server before its own key registration completes would be lost, because quinn finishes the handshake before the driver can register the key. The test "no loss at the switch" (H1) needs the hold. |
| V4 | HLD §8.3 "an M frame … carries flow data" on QUIC; spike S6 sent M frames as DATAGRAM frames | On QUIC, M frames (1 024 B, AEAD-sealed as on every link) travel **back to back on one bidirectional QUIC stream**, not in DATAGRAM frames. | `hp-route`'s route-message reassembly requires frames in order and without gaps (M2 §6.1): a gap closes the link. Fixed-size frames need no length prefix. With the masked envelope every UDP datagram is 1 252 B whichever QUIC frame carries the data. |
| V5 | HLD §16 row M3 "two desktops" | The PC and the Galaxy S25 Ultra (`hp-cli` over `adb shell`). | Brief decision 1. |
| V6 | HLD §6.5 typing indicator "sent only when a live flow to the peer exists" | In M3 a "live flow" is a **direct LAN link** to a device of the peer account, recognised by the peer's interest filter matching that device's current device tag (§6.7). The indicator is a ratchet-sealed device message of a new `dtype` (Ephemeral) in a `Flow` frame on that link. It is never a bundle and never enters the graph. M4 generalises flows. *Since 2026-12-26 a live flow is a link of any kind that is bound to the peer's device (§6.7).* | Flows (`hp-net`) are M4. |
| V7 | HLD §6.5 link preview "and one image" | Title and description only; the image waits for PRM (M7). HLD §6.5 says so. | Brief decision 8. |
| V8 | HLD §7.5 caching of the invite bundle (anchors, mailboxes, DHT) | Added for LAN: the inviter's router holds the sealed invite bundle as an **own bundle on the LAN tag of the invite** (§14, item 3; not on `invite_tag`), so a joiner on the same LAN, listening on that tag after opening the link, receives it by case D. Anchors and the DHT come in M4. | It is the only serverless way for a LAN joiner to fetch the invite bundle. It uses `hp-route` unchanged. |
| V9 | M1b §11 "an envelope leaves `outbox` when … the router has taken it"; open item "two commits per send" | The outbox becomes the **own-bundle store**. A row keeps its envelope, then its built bundle, until the bundle's routing ack or its expiry. Rows get their bundle bytes in the engine's *next* transaction, so a send costs **one** commit (§5.3). | Decision 7 (batched releases), and own bundles must survive a restart, for example while the phone's Wi-Fi is off. |

### 0.2 Decisions of the brief recorded here (not reopened)

1. **Machines:** PC and Galaxy S25 Ultra on the same Wi-Fi. `hp-cli` runs on the phone from `/data/local/tmp`, and the phone is cleaned after every session.
2. **UI seam:** removed from M3 by the owner (2026-11-30); `hp-api` is tested headless. §9 keeps the design for a later milestone.
3. **Identity:** the node identity pair (V1), rotated every 15 min on LAN and radio and every 24 h on internet links (M4).
4. **Key exchange:** `X25519MLKEM768` only, through rustls with aws-lc-rs.
5. **Fixed-size traffic:** the masked envelope (V2), proven with the tap.
6. **Discovery:** mDNS-SD; the instance name rotates with the node identity; empty TXT record.
7. **Persistence:** `engine_state` is split into M1b §12's rows, and releases are batched (V9).
8. **Link preview:** title and description only.
9. **Tap:** a test feature in `hp-link`, plus a socket guard.
10. **Dependencies:** the pre-approved list. Anything else is a ⚑ question (§0.3).

Step-0 answers recorded:
- (a) `QUIC_DATAGRAM_LEN` = 1 252 B goes into `consts.rs` and HLD §17.
- (b) Datagram count and timing stay visible in M3 (HLD §14 LAN row; cover traffic is M8).
- The envelope socket batches its sends (§2.4.5).
- MulticastLock is an `hp-platform` hook (§3.2).

### 0.3 Questions and the orchestrator's answers (`docs/spec/M3-approval.md`)

- **Q1:** `webpki-roots`, for the preview fetch only; its licence (CDLA-Permissive-2.0) is recorded in the report.
- **Q2:** own scanner, with a fuzz target (input capped at 1 MB).
- **Q3:** mailbox selection moves to M4.
- **Q4:** `PassphraseVault`; the passphrase comes from a file or stdin, **never argv** (§8).
- **Q5:** replaced by K2 (§3.2).
- **Q6:** yes.
- **Q7:** yes, with golden vectors and fuzz seeds; M1 transcripts unchanged.
- **K1:** no SNI (§2.4.1).
- **K2:** positive interface selection (§3.2).

The original questions follow for the record.

| # | Question | Proposal |
|---|---|---|
| Q1 | The link-preview fetch needs TLS root certificates. `hyper-rustls` needs either `webpki-roots` (Mozilla's set compiled in) or `rustls-platform-verifier` (the OS store; on Android through JNI, which `hp-cli` over adb does not have). Neither is on the approved list. | **`webpki-roots`**: works the same on PC, phone and in tests. |
| Q2 | HTML parsing for title and description. | No crate. A bounded scanner of my own (§5.9.3) that reads only `<title>`, `og:title`, `og:description` and `<meta name="description">` from the first 1 MB, with entity decoding for `&amp; &lt; &gt; &quot; &#39; &#N; &#xN;`. |
| Q3 | Mailbox selection (ALGORITHMS §10). With two accounts, each one's only contact would be its own mailbox, which tests nothing. | **Defer to M4.** M3 fills mailbox tag slots with random bytes, as M2 §5 does for unused slots. Mailbox *duty* (serving) is still exercised by the policy tests through the router's `MailboxDuty` input. |
| Q4 | Key vault for `hp-cli` on desktop and phone. | `PassphraseVault` (M1a), with the passphrase from an environment variable or a file given by `--passphrase-file`. OS keystores come with the app shells. |
| Q5 | Which interfaces count as "the routed LAN" for mDNS (spike: `enable_addr_auto` also announced on ZeroTier and the WSL switch). | An `hp-platform::LanInterfaces` hook. The default keeps interfaces that are up, not loopback, with an RFC 1918 IPv4 or an IPv6 ULA/global address, and whose name does not start with `vEthernet`, `ZeroTier`, `zt`, `tun`, `tap`, `wg`, `utun`, `docker`, `br-`, `veth` or `virbr`. On Android: `wlan*`, `eth*`, `ap*`. |
| Q6 | Each typing indicator advances the ratchet (one message key). | Rate limit: at most one "on" per `TYPING_RESEND` (5 s) while typing, and one "off". The receiver clears the indicator after `TYPING_TIMEOUT` (8 s) without an update. |
| Q7 | New content types (a wire addition inside `ContentObject` ver `0x01`; not shipped, so no version bump, as in M2). | `0x0A` Typing (Ephemeral `dtype` only, never in the graph), `0x0B` Text with link preview (§6). |

---

## 1. Scope

**In:**
- `hp-link`: the `Link` trait, the QUIC backend, the masked envelope, mDNS-SD discovery, the link manager, the tap.
- `hp-node`: the runtime, the drivers of `hp-session`, `hp-route`, `hp-store` and `hp-identity`, persistence (decision 7), the scheduler rows that apply on a LAN, the policy engine, the link-preview fetcher.
- `hp-api`: commands, events, threading, versioning.
- `hp-cli`.
- Every message feature of HLD §6.5 end to end, except media.
- `hp-api` tested headless (the UI seam is deferred, §9).
- Additions to `hp-wire`, `hp-crypto`, `hp-session`, `hp-route`, `hp-store`, `hp-platform` (each marked *(addition)*).

**Out:**
- The internet (M4).
- BLE and HLink (M6).
- Media and the preview image (M7).
- Groups (M5): admin deletes and group rows of §6.5 come with M5.
- Calls (M10).
- Mailbox selection (Q3).
- Multi-device linking (M5). Every account has one device in M3, and the code paths keep the fan-out to own devices.

---

## 2. `hp-link`

### 2.1 Crate

`crates/hp-link`, depending on `hp-wire`, `hp-crypto`, `hp-platform`, `tokio`, `quinn`, `rustls` (aws-lc-rs) and `mdns-sd`.

Features:
- `quic`: the QUIC backend, on by default;
- `tap`: a test-only datagram recorder (§2.8).

`#![forbid(unsafe_code)]`.

### 2.2 The `Link` trait (HLD §7.1)

```rust
pub trait Link: Send + Sync {
    fn kind(&self) -> LinkKind;          // Lan (M3); Ble, Aware, Internet, PeerRelay, Tor later
    fn caps(&self) -> LinkCaps;          // frame: M; reliable: true; est_bps; rtt_ms; cost class; metered
    fn send(&self, frame: Box<[u8; FRAME_M]>) -> BoxFuture<'_, Result<(), LinkError>>;  // sealed frame
    fn recv(&self) -> BoxFuture<'_, Result<Box<[u8; FRAME_M]>, LinkError>>;
    fn peer(&self) -> NodeId;            // the peer's current Ed25519 public key (32 B); never an account
    fn link_secret(&self) -> [u8; 32];   // §2.5, given to the router's LinkUp
    fn close(&self, reason: CloseReason);
}
```

`BoxFuture` is `Pin<Box<dyn Future + Send>>`, so the trait stays object-safe.

A link carries **sealed** M frames: `hp-wire` encodes the frame plaintext (1 008 B), and the link manager seals it as in the M2 simulator (`CounterAead`, keys from §2.5). The QUIC backend sees only opaque 1 024 B blocks.

### 2.3 Node identity (decision 3, V1)

```
NodeIdentity { ed: Ed25519 key pair, x: X25519 key pair, created_ms, gen: u32 }
seed_ed = DERIVE(LINK_NODE_ED, rng 32 B)   seed_x = DERIVE(LINK_NODE_X, rng 32 B)   // fresh randomness each rotation
```

- **Rotation:** a new pair every `NODE_KEY_ROTATION_LAN` (15 min), with independent randomness. Nothing about it is stored, linked to the account or logged.
- **TLS key:** the Ed25519 key goes to rustls as PKCS#8 v1 (RFC 8410: `302e020100300506032b657004220420 ‖ seed`). Its SPKI (44 B, `302a300506032b6570032100 ‖ pk`) is the raw public key "certificate" on both sides (spike S6 §1).
- **mDNS name:** `instance = hex(BLAKE3(ed_pk)[0..8])`, 16 lowercase hex characters (§3).
- **X25519:** generated and rotated together with the Ed25519 key. It is unused in M3; HLink is M6.

### 2.4 QUIC backend

#### 2.4.1 TLS configuration (both ends)

- **Provider:** `rustls::crypto::aws_lc_rs::default_provider()`, with:
  - `kx_groups = [X25519MLKEM768]`;
  - only the TLS 1.3 suites;
  - `with_protocol_versions(&[&TLS13])`.
- **Server:** `ClientCertVerifier`, with:
  - `offer_client_auth = true`, `client_auth_mandatory = true`;
  - `requires_raw_public_keys = true`;
  - `verify_tls13_signature_with_raw_key` for Ed25519, the only scheme;
  - TLS 1.2 rejected.

  Cert resolver: `AlwaysResolvesServerRawPublicKeys(own SPKI + key)`.
- **Client:** `ServerCertVerifier`, with:
  - `requires_raw_public_keys = true`, the same signature check, Ed25519 only;
  - TLS 1.2 rejected.

  Cert resolver: `AlwaysResolvesClientRawPublicKeys`. **No SNI (K1):** the client's `ServerName` is the peer's IP address (`ServerName::IpAddress`), so rustls sends no `server_name` extension. A constant SNI would be a plain marker in a ClientHello anyone can unmask. The test checks the ClientHello on the tap for the absence of extension type 0.
- **ALPN:** `hushpeer/1`.
- **0-RTT:** off (`max_early_data_size = 0`). No session tickets.
- **Peer check, after the handshake:** the peer's raw key must be a valid Ed25519 SPKI. A client that dialled a discovered instance `N` also checks `hex(BLAKE3(peer_ed_pk)[0..8]) == N`, and closes with `NAME_MISMATCH` otherwise. TLS accepts any key; who the peer *is* is decided above the link by tags and the ratchet, never by the link key.

#### 2.4.2 Transport configuration

- **MTU and segmentation:** `initial_mtu = min_mtu = QUIC_MTU` (1 250); MTU discovery off; segmentation offload (GSO) on, with the envelope socket rewriting every segment (§2.4.5); `pad_to_mtu` **off** (spike S6: it breaks under loss).
- **Timers:**
  - `keep_alive_interval = LINK_KEEPALIVE` (10 s);
  - `max_idle_timeout = LINK_IDLE_TIMEOUT` (30 s);
  - connect timeout `LINK_CONNECT_TIMEOUT` (10 s, ≥ 5 s: step-0 answers).
- **Streams:** `max_concurrent_bidi_streams = 1`, `max_concurrent_uni_streams = 0`; DATAGRAM frames off.
- **Connection IDs:** quinn's default 8 B.

#### 2.4.3 The masked envelope (V2, H1)

Every UDP payload a node sends or accepts on its LAN socket is exactly `QUIC_DATAGRAM_LEN` = 1 252 B:

```
offset  len          field
0       2            mlen      = u16_be(L) ⊕ S[0..2]
2       L            packet    the QUIC packet as quinn produced it (21 ≤ L ≤ 1 250)
2+L     1 250 − L    pad       = S[2 .. 2 + 1 250 − L]
where
  P = datagram[2 .. 22]                         (the first 20 B of the packet; L ≥ 21 always, RFC 9001 §5.4.2)
  S = BLAKE3-XOF keyed(k, P), the first 2 + (1 250 − L) bytes
  k = the mask key of the direction (below)
```

**Why `L ≥ 21`.** Header protection samples 16 B starting 4 B after the packet-number offset (RFC 9001 §5.4.2), so a short-header packet is at least 1 + 4 + 16 = 21 B even with zero-length connection IDs; quinn pads to meet this. `P` therefore lies inside the packet and is the same bytes on both sides.

**Keys.**

| Phase | `k` |
|---|---|
| handshake (before 1-RTT, or for long-header packets) | `k_pub = BLAKE3-derive-key("hushpeer/v1/link/len-mask-public", "")`, a constant |
| after the handshake, client → server | `export_keying_material(32, "hushpeer/v1/link/len-mask", "c2s")` |
| after the handshake, server → client | the same with context `"s2c"` |

The handshake phase is exempt, as decision 5 allows: its sizes are hidden by the envelope, but its content can be unmasked by anyone.

**Sending.** The socket keeps a `MaskTable`: peer address → up to 4 entries `{ tx_key, rx_key, registered_ms }`, plus the public key.
- Datagrams to a peer are masked with the **newest** registered `tx_key` for that address, or with `k_pub` if there is none.
- The link manager registers a connection's keys right after the connection is established (both directions at once), and removes them when the connection closes.

**Receiving.** For each datagram of 1 252 B (any other size is dropped and counted), the receiver tries every candidate key of the source address: all registered `rx_key`s, newest first, then `k_pub`. For each candidate it computes `S` and `L = mlen ⊕ S[0..2]`. The candidate is **accepted** iff:
- `21 ≤ L ≤ 1 250`, and
- the first `min(16, 1 250 − L)` pad bytes equal `S[2..]`.

The packet is then handed to quinn. A wrong key passes with probability below 2⁻¹⁰⁰ when there is padding to check. When `L = 1 250` there is nothing to check, so it passes with probability 2⁻¹⁶; quinn then rejects the bytes (AEAD) and it looks like loss.

**Hold (V3).** A datagram that no candidate accepts is **held** (per address, at most `MASK_HOLD_MAX` = 64, for `MASK_HOLD` = 200 ms). Each new key registration for that address retries the held datagrams. Expired held datagrams are dropped.

**Retiring `k_pub`.** `k_pub` stays a candidate for an address until `MASK_PUBLIC_GRACE` (10 s) after the first datagram accepted under a registered key from that address. Afterwards a public-masked datagram from that address is dropped. A new connection from the same address (re-registration) re-opens the grace.

**What an observer sees after the handshake:** 1 252 B datagrams whose bytes are: a pseudo-random mask, QUIC packet bytes (the short header's flags and packet number are protected; the 8 B destination connection ID is clear, as in any QUIC), and a pseudo-random pad. Count and timing remain visible (answer (b)).

#### 2.4.4 Frame stream (V4)

- **Opening the stream:** the client opens the one bidirectional stream right after the handshake and sends a `Hello` route message as its first frame. The server accepts it. Either side may then write.
- **Framing:** each side writes sealed M frames (1 024 B) back to back. A reader reads exactly 1 024 B at a time; a partial frame at stream end closes the link.
- **Errors:** any decode or AEAD failure closes the link with `FRAME_ERROR`. The router treats this as `LinkDown`.

#### 2.4.5 Batching (step-0 answers)

The envelope socket wraps quinn's own UDP socket (`quinn-udp`), not a plain tokio socket as in the spike.

- **Send:** a quinn `Transmit` of n segments (`segment_size = s`, the last one possibly shorter) becomes one `Transmit` of n envelopes with `segment_size = 1 252`, sent in **one** call (GSO on Linux and Android, USO or a loop on Windows; `quinn-udp` picks).
- **Receive:** GRO batches (stride 1 252) are split, unmasked one by one, and returned to quinn as separate `RecvMeta` entries. quinn passes `bufs.len()` ≥ the batch size; if fewer slots are free, the remainder stays in a small per-socket queue.
- **Fallback:** where offload is unavailable, one datagram per call.
- **Report:** throughput with and without batching (§10.6). There is no gate.

### 2.5 Per-link keys (exporter)

| Use | Exporter label | Context | Length |
|---|---|---|---|
| mask, client → server | `hushpeer/v1/link/len-mask` | `c2s` | 32 |
| mask, server → client | `hushpeer/v1/link/len-mask` | `s2c` | 32 |
| frame AEAD, client → server | `hushpeer/v1/link/frame` | `c2s` | 32 |
| frame AEAD, server → client | `hushpeer/v1/link/frame` | `s2c` | 32 |
| router `link_secret` (M2 §3.6) | `hushpeer/v1/link/secret` | empty | 32 |

The frame AEAD is `CounterAead` (M0), with a separate counter per direction starting at 0. Counter overflow closes the link (it is unreachable: 2⁶⁴ frames).

### 2.6 Connection lifecycle

```
Discovered(addr, instance) --connect (if allowed §2.7)--> Connecting --ok--> Up --close/idle/error--> Down
Incoming(addr) --accept--> Up
Up: register mask keys; open/accept the frame stream; LinkUp to the router (frame M, link_secret,
    uplink = false, metered = own LAN metered flag)
Down: unregister keys; LinkDown to the router; reconnect policy §2.7
```

Close codes (QUIC application error codes):

| Code | Name |
|---|---|
| 0 | `DONE` |
| 1 | `DUPLICATE` |
| 2 | `NAME_MISMATCH` |
| 3 | `FRAME_ERROR` |
| 4 | `ROTATED` |
| 5 | `SHUTDOWN` |

### 2.7 Link manager

- **One endpoint per identity.** Each node identity has its own quinn `Endpoint` and UDP socket (a new random port). Rotation therefore changes the key, the port and the mDNS instance together.
- **Dial rule.** On discovering instance `N` at address `a`:
  - skip it if `N` is one of our own instances, or a link to `N` exists;
  - otherwise dial if `own_ed_pk < N's key`, where the key is known only after the handshake, so the comparison uses `instance` strings: dial iff `own_instance < N`.

  The other side dials only if no link from the lower side has arrived after `LINK_DIAL_BACKOFF` (3 s). This covers the asymmetric case where only one side's browse works (the spike's fallback).
- **Duplicates.** If two connections between the same identity pair are nevertheless up, the one whose *client* has the lower instance string is kept. The other is closed with `DUPLICATE`.
- **Reconnect.** After `Down` with any code other than `DUPLICATE`, `ROTATED` or `SHUTDOWN`, the manager re-dials the peer's last discovered address under the dial rule. Backoff: 1, 2, 4, 8, 16, 30 s, capped at 30 s, for as long as the instance is still announced.
- **Incoming links are limited** *(the Stand-in, issue #1, 8105373358; orch, 2026-12-27; node-local)*. Anybody on the network can open links under keys that it makes up, and each costs this device a handshake and lets a few frames be tried before anything is proven (M4 §15.15). One address has at most 16 incoming links at once, and 32 new ones in a row, then one a second; 64 handshakes are under way at once from all addresses together. From the 16th on, a peer first has to show that it is at the address it writes (QUIC's Retry), and when all 64 are taken, a newcomer gets the place of the oldest one if that has taken more than a second: otherwise 64 that never go on would keep everybody out for 10 s at a time (the Stand-in, 8106368005). One too many is refused at once (QUIC `CONNECTION_REFUSED`), and the peer comes back by its reconnect rule. Links that this device dials itself aren't counted here, so a peer that finds no place is still reached that way. **Its dials to announced instances have the same limits, counted apart** *(8106368005)*: whoever announces many instances at one address gets no more links by being dialed than by dialing. At most 256 announced instances are remembered; for a new one beyond that, one without a link goes, drawn at random, so nobody who announces thousands keeps a real one out for long. *Not closed:* somebody who takes many addresses on the network, above all IPv6 ones, has the 16 and the 32 for each of them.
- **Rotation, every 15 min** (held while a device link is under way, then done at once: M5a §2.2).
  1. Create the new identity, endpoint and mDNS registration.
  2. For each live link, dial the peer's current address from the new endpoint. The dial rule does not apply: rotation dials always.
  3. When the new link is `Up`, close the old link with `ROTATED`.
  4. Unregister the old mDNS instance, then drop the old endpoint once its links are gone (or after 30 s).

  Both sides rotating at once is harmless: each dials the other's newest instance, and duplicates are resolved as above. The router sees a `LinkDown` and a `LinkUp`. Its interest-filter exchange runs again, as on any new link.

### 2.8 The tap (`feature = "tap"`, decision 9)

- **What it records:** the envelope socket records `{ t_us, out: bool, size, local, remote }` for every datagram, before masking on send and before unmasking on receive. It also records the raw 2 `mlen` bytes and the first 16 pad bytes of each datagram, for the uniformity test (§10.3).
- **Handshake split:** the recorder marks the "established" point per connection.
- **Access:** `hp_link::tap::take() -> Vec<Record>`.
- **Release builds** do not contain the feature. `hp-cli` exposes it only when built with `--features tap`.

---

## 3. LAN discovery (mDNS-SD, decision 6)

### 3.1 Records

| Item | Value |
|---|---|
| Service | `_hushpeer._udp.local.` |
| Instance | `hex(BLAKE3(ed_pk)[0..8])`, 16 hex characters; rotates with the identity |
| Host name | `<instance>.local.`, which also rotates |
| Port | the current identity's endpoint port |
| Addresses | the addresses of the LAN interfaces (Q5) only, not `enable_addr_auto` on every interface |
| TXT | empty |
| TTL | mdns-sd defaults (120 s host, 4 500 s other). The old instance is unregistered (goodbye packet) at rotation. |

### 3.2 Browsing and the platform hooks

- The node browses `_hushpeer._udp.local.` continuously. `ServiceResolved` → `Discovered(addr, instance)` to the link manager, which tries IPv4 first, then IPv6. `ServiceRemoved` → forget the instance; live links are unaffected.
- `hp-platform` gains:
  - `trait Multicast { fn acquire(&self) -> Box<dyn Any + Send>; }`: the guard is held while discovery runs. Android (app shells, later): `WifiManager.MulticastLock`. Elsewhere and in `hp-cli`: no-op.
  - `trait LanInterfaces { fn list(&self) -> Vec<LanIf>; }`. **Default (K2), positive selection:** an interface is chosen if it is up, not loopback, multicast-capable, and either carries the default route or has an RFC 1918 IPv4, an IPv6 ULA (`fc00::/7`) or an IPv6 link-local address. Second filter, the deny list: names starting with `vEthernet`, `ZeroTier`, `zt`, `tun`, `tap`, `wg`, `utun`, `docker`, `br-`, `veth` or `virbr` are dropped. The chosen interfaces (name and address family only) are logged at start-up and reported for the PC and the phone.
- **Fallback (spike S6):** if a node's browse never resolves anything, it keeps announcing, and the other side's browse finds it and dials; the incoming connection gives the address. No manual address is ever needed. For tests only, `hp-cli` also has `--peer <addr:port>`, which feeds a `Discovered` event (it is never used in the acceptance runs).

---

## 4. `hp-wire`, `hp-crypto`, `hp-session`, `hp-route`, `hp-store`, `hp-platform` additions

| Crate | Addition |
|---|---|
| `hp-wire` | Constants §11.<br>`ContentObject` types `0x0A` Typing and `0x0B` TextWithPreview (§6.2), with golden vectors and the content fuzz target extended.<br>`DeviceMessage` dtype `0x05` Ephemeral (§6.7).<br>`MaskedDatagram`: pure `mask(k, packet) -> [u8; 1252]` and `unmask(k, &[u8; 1252]) -> Option<&[u8]>` in `hp-wire::link`, with a fuzz target `masked_datagram` and golden vectors for 3 lengths. |
| `hp-crypto` | `blake3_keyed_xof(key, input, out)`.<br>Labels `LINK_NODE_ED`, `LINK_NODE_X`, `LINK_MASK_PUBLIC` (`hushpeer/v1/link/len-mask-public`).<br>The exporter label strings as constants. |
| `hp-session` | `Device::send_ephemeral(to_account, content)`: one ratchet message per peer device, not added to the graph, not recorded in `seen` for re-send; returns `Emit` events marked ephemeral.<br>`deliver` returns `Event::Ephemeral { from_account, content }` for dtype Ephemeral.<br>**Row split (decision 7):** `RowChange` gains `Session { session_id, state_sealed }`, `SessionGone`, `Skipped { session_id, key_id, sealed }`, `SkippedGone`, `Held`/`HeldGone`, `Fragment`/`FragmentGone`, `Pending`/`PendingGone`, `SeenSetup`.<br>`Device::save` keeps only the bounded rest (known devices, hints, setups, blocklist, PSKs), and `store::commit` writes the rows. |
| `hp-route` | `Input::Restore { bundle, store, copies, arrival_seq, from_internet: bool }` reloads a persisted bundle at start.<br>`Input::SetContribution(Level)` (§5.8).<br>`Router::links_for_tags(&[[u8; 8]]) -> Vec<LinkId>` (links whose peer interest filter holds any of the tags; used for typing, §6.7).<br>`Output::Persist { bundle_id, change }` is emitted with every store change (admit, copies change, remove), so the driver can mirror the relay store. |
| `hp-store` | **Migration 2:**<br>• `outbox` gains `bundle BLOB CHECK (bundle IS NULL OR length(bundle) = 480)`, `bundle_id BLOB`, `ack_secret_sealed BLOB`, `expiry_ms INTEGER`.<br>• `message` gains `edited INTEGER NOT NULL DEFAULT 0`, `deleted INTEGER NOT NULL DEFAULT 0`, `read_ms INTEGER`, `expires_ms INTEGER`, `delivery INTEGER NOT NULL DEFAULT 0` (0 queued, 1 carried, 2 delivered, 3 read).<br>• New `reaction (conv_id, target, account, emoji, op, graph_pos, PRIMARY KEY (conv_id, target, account, emoji))`.<br>• `conversation` gains `disappear_s INTEGER NOT NULL DEFAULT 0`.<br>• `settings (key TEXT PRIMARY KEY, value BLOB)`.<br>• `engine_state` stays, holding only the bounded rest.<br>The relay store uses the existing buckets: `relay`, `mailbox:<owner>`, `invite:<tag>`. |
| `hp-platform` | `PowerState` trait plus `SimulatedPower` (§5.8); `Multicast`; `LanInterfaces`; `Net` (§5.10). |

---

## 5. `hp-node`

### 5.1 Runtime

- **Executor:** tokio, multi-thread on desktop (default worker count) and **2 workers** on mobile (`Config::mobile`).
- **One engine task.** A single task owns the `Store` (main and relay databases), `Account`, `Device`, `Router` and the policy state. All state machines are stepped there, in input order, which keeps them pure and the order deterministic for a given input sequence.
- **I/O tasks around it:**
  - per link, a reader and a writer;
  - mDNS;
  - the link manager;
  - the preview fetcher;
  - a 1 s timer;
  - the API command channel.

  They talk to the engine through one bounded `mpsc` of `EngineInput`.
- **Clock and randomness:** time comes from `hp-platform::Clock` (`SystemClock` in production) and randomness from an injected `CryptoRng` (`OsRng`). `hp-session` and `hp-route` stay free of OS calls.

### 5.2 Engine loop and transactions

```
loop:
  inputs = recv at least one EngineInput, then drain up to 256 more without waiting
  for input in inputs: step the relevant machine(s), collecting outputs
  ONE transaction on the main DB: session rows, graph rows, message states, reactions, outbox
      (new envelopes + bundle bytes built in the previous iteration), settings; then commit
  hand new outbox bundles to the router (Own); emit API events; pull the links' frames from the router
  ONE transaction on the relay DB: Persist outputs of the router (M5a: with what is left of own bundles)
  then send the frames to links
  post-commit work (no I/O on the engine task): postage minting for new envelopes on a blocking pool → its
      result returns as an EngineInput (BundlesBuilt)
```

- **What the user waits for goes ahead** (orch, 2026-12-31; `engine/inputs.rs`): the app's commands and what comes back from minting are taken before all else that waits, in the order they came, in an iteration of their own. The next iteration takes others too. On a slow device in a restore's pull a message waited 2 to 3 s behind other inputs, once as a command and once as a stamped bundle.
  - *What passes nothing:* a command that stops, leaves, revokes, blocks, restores or links something, and whatever else isn't named in `passes`. What came before it is taken in before it, and no later command passes it. So the order among commands stays.
- **One tick an iteration** (2026-12-30): of the ticks that wait, an iteration takes one, after all else that it takes. The timer sends one every 250 ms, whether the last was done or not, so a device whose tick takes longer would fall further and further behind.
- **Receiving.** A burst of incoming bundles is processed in one iteration. Routing acks (`AckProduced`) reach the router only after the commit (M1b §11).
- **The relay transaction comes before the frames** (M5a §5.3, 2026-12-23), also when an iteration had nothing to commit on the main DB, and at the tick. What a neighbour has seen of a bundle, a stop must not undo. If it fails, its frames wait for the next one, and no more are pulled meanwhile (`Engine::store_and_flush`). What it writes: M5a §5.4, "Written: what has changed".
- **A commit that fails has taken nothing** (orch, issue #1, 7975627787; *built 2026-12-26,* `Engine::take_step`, `write_step`, `engine/blocked.rs`).
  - *One step.* What an iteration gives its commit (outbox rows, arrivals, built bundles, marks, the waiting identity ops of M5a §7.7, frames, effects) is one value. If the commit fails, it waits as it is, sealed once, and each tick writes the same one again. The device's row changes wait with it (`hp_session::store::commit_rows` gives them back).
  - *Nothing new meanwhile.* The sessions in memory are ahead of the store, and a message key sealed now would be used again after a stop. So no command that changes something runs (`Error { Storage }` with its id; `MarkRead` and `SetTyping` are dropped), no upkeep, no bundle is opened, `Flow` frames are dropped, and no frame leaves on any link: no message, no typing, no ack. Reading and scrolling go on. A signed revocation and requests built meanwhile wait, and so do invites that were found and the frames of a device link, both together up to `BLOCKED_INPUTS_MAX`; then the link closes and the copy resumes. (A device link seals with keys of its own that no store holds, so what it says when it comes up again may leave.)
  - *What others can put into that list* (the stand-in, 8116574800). Frames of the device-link channel are kept only from the links on which a device is being linked or its copy runs (`ELink::links`, `NLink::link`): each has shown the code's proof or a key of the copy. From any other link they are dropped without an answer, a new `Hello` or `ResumeHello` too: the joining device starts again, or resumes after `LINK_TRANSFER_IDLE`. A found invite can come from any anchor or holder that was asked for one, as often as it likes. What the network says about a contact's device (whether its link is relayed, its last endpoint) isn't counted there: only the newest of each kind is kept for each device, so nothing takes its room, and a link that comes and goes takes none.
  - *What comes for this device meanwhile* gets `Taken::NoRoom` from the engine without being opened (M1b §6.3): the router keeps it, not acknowledged and in `relay.db`. Afterwards it is opened in the order in which it came, `GIVEN_PER_STEP` in a step. One without postage is forgotten; its sender has it and offers it again.
  - *Told once:* `StorageBlocked { on: true }` with an `Error` that says why, and `StorageBlocked { on: false }` when the step is written. What was written in that step goes by itself.
  - *A stop meanwhile* tries once more. If that fails too, nothing was stored, sent or acknowledged: whoever sent something still has it. What the user wrote in that one step is lost.
  - *A checkpoint that fails after a commit* is no failed commit (M1a §2.7).
- **A full disk** (*built 2026-12-27*) is the normal case of a commit that fails. First, what strangers left in `relay.db` makes room, if it is much (M1a §2.9; *2026-12-28*): the same step is then written, and nobody notices. Otherwise the store gives up its reserve, and the same step is written with that room at once, so normally nothing waits. The rules above hold all the same from then on (`StorageBlocked { on: true }`), until the reserve could be made again. A node that finds no room for it at its start begins like that.
  - *Only what removes something is carried out and written meanwhile:* `Delete`, `Block`, `RevokeDevice`, `RevokeInvite`, a declined request, messages whose time is over, checkpoints. `EraseNow` (M5a §3.4) is carried out in any case, also while a step waits.
  - *A block or a revocation* is stored and works here at once: its sessions are gone, and nothing of theirs is opened any more. What tells the others is queued and leaves when there is space again: it goes to every contact, and the reserve may not hold so much. A revocation's manifest goes first, then its new address key set. Its command is told that the manifest waits, and `DeviceRevoked` comes with that commit (M5a §3.2).
  - *`relay.db` isn't written:* the room isn't for what neighbours bring. So no frame leaves either. Only what gives room back is written: each try to make the reserve again first has what strangers left emptied, if it is much.
  - *The backup in the mailboxes* (M5a §6.1): a post or retag that comes to this device as a mailbox is dropped unstored and unanswered, and its owner hands it over again on the next link. What a mailbox says it holds is kept in memory, its last word, and taken when the storage takes it (also when it refuses that one write only).
  - *With the reserve used up too,* the step waits as above, and a delete is refused with its id.
- **Crash recovery.**
  - Rows committed with `bundle IS NULL` are rebuilt at start. The new bundle has a new `bundle_id` and postage, but the same envelope, and receivers drop duplicates by envelope hash.
  - Rows with a bundle are re-fed to the router as `Own`; since M5a as `OwnAgain`, with what `relay.db` kept of them once a stranger had them.
  - The relay DB is re-fed as `Restore`.
  - A received manifest, prekey record or address key set, a contact request, a peer's acknowledgement or a contact's mailbox object is written by the main commit to `identity_pending` and applied after it, by its identity op, which deletes the row in its own transaction, or, when the op sends something, marks it for the next main commit, which writes the sends and deletes it; at the start, rows a stop left are applied, and marked rows have their sends made again, before anything else; an op whose own transaction the storage refuses keeps its row and runs again after the next commit (M5a §7.7; crash points `BeforeIdentityOp`, `BeforeJoinOp`, `AfterIdentityOp`, `BeforeMailboxOp`, `AfterMailboxOp`).

### 5.3 Sending and the outbox (V9)

1. `SendText` (or another content command) → `Device::send_content` → `Emit` envelopes.
2. The same transaction stores the message (`delivery = queued`) and one `outbox` row per envelope, holding the envelope, its destination, `created_ms`, and the sealed `ack_secret` when there is one. This is the **only** commit of the send.
3. After the commit, the bundles are built off the engine task (§5.4). A `BundlesBuilt` input writes the bundle bytes and `bundle_id` into the rows in the next iteration's transaction, and hands each bundle to the router as `Own`.
4. A row is deleted when the router reports the bundle's routing ack verified, or at `expiry_ms`.

`message.delivery` events:
- `carried`: the first `Transfer` of any of the message's bundles;
- `delivered`: a Delivered receipt arrived (§6.4);
- `read`: a Read receipt arrived.

### 5.4 Building a bundle (sender, M2 §5 rules)

| Field | Value |
|---|---|
| `kind` | `msg` |
| priority | 2 (normal) |
| `hops_left` | `BUNDLE_HOPS_INITIAL` |
| `copies` | `SPRAY_COPIES` |
| `expiry` | `now + 72 h`, less a drawn part of up to 6 h (M5a §5.3 rule 5); with mailbox tags `now + 30 d`, less the same |
| tag slot 0 | the recipient device's current device tag (from its address key set). Content chunks: the account tag. Contact requests: `invite_tag`. Invite bundles: the invite's LAN tag. All of them: the table in M1b §6.7. |
| tag slots 1–3 | random (Q3) |
| tag slot 4 | `ack_commit` (ratchet envelopes and fragments; of the ack for this slot 0, M1b §6.7), otherwise random |
| postage | `POSTAGE_BITS_MSG` (22), minted on `spawn_blocking`. Invite and request bundles use `postage_bits_for(kind)` (M1a). |

The builder is one pure function, `hp_node::outbound::build(envelope, dest, now, rng) -> Bundle`, which replaces the M2 simulator's copy. `hp-sim` switches to it in the same change, and its A1 result hash must not change; if it does, the difference is reported.

### 5.5 Receiving

- **Bundles for us.** Router `ToSession { envelope }` → `Device::deliver`.
  - `Msg` → the view rules (§6) → API events.
  - `Ack` / `FragmentAck` → router `AckProduced`.
  - Fragments of a contact request → `hp-identity::process_request` → `ContactRequest` event.
  - Invite bundle (to a joiner) → `open_link_bundle` → the joiner sends its request.
- **Ephemeral.** A `Flow` frame on a link → `Device::deliver_flow` (§6.7) → `Ephemeral` → a typing event. It is never routed.

### 5.6 Identity, tags and invites on the LAN

- **Router sources.** `SetSources { own: TagSource { device tag key, account tag key }, duties: [] }` is sent at start, at every tag epoch and at every address-key-set rotation (`rotation_tick`).
- **Inviter (`CreateInvite`).**
  1. `create_invite` builds the invite.
  2. The sealed invite bundle (`invite_bundle_sealed`) is fragmented into bundles with the invite's LAN tag in slot 0 and inserted as own bundles with `expiry = invite expiry` (at most 7 days, as HLD §7.4 holds). Each has an ack secret of the inviter's own choice, which nobody else has, so the inviter can call it back when its device leaves the account (M5a §3.4).
  3. The router's own interest includes `invite_tag` while the invite is live, so requests reach it.
- **Joiner (`OpenInvite { link }`).**
  1. Parse the link. If its join is under way already, that one goes on (M1a §6.6, "Opened again").
  2. Listen on the invite's LAN tag (added to the router's sources), never on `invite_tag`: with a reusable link the joiner would take other people's requests (M1b §6.7).
  3. Receive the invite bundle by case D.
  4. `open_link_bundle` → `build_request` → send the request fragments to `invite_tag`.
  5. Stop listening on the LAN tag when the bundle is here, or after 7 days.
- **Inviter (`AnswerRequest`).** `accept_request` / `decline_request` → session setup → contact.

### 5.7 Scheduler rows that apply on a LAN (ALGORITHMS §15)

| Item | M3 behaviour |
|---|---|
| Anything, the recipient device is a direct neighbour | Bundles go to the router, which delivers on that link by case D at the next plan. No separate path. |
| Message, receipt, signalling, with a live path (a direct link) | Bundles. The "also emit bundles if no ack in 5 s" rule is moot, because bundles are always emitted. |
| Internet rows | Not in M3. |
| Otherwise | Bundles per §4 (the router as built in M2). |
| Typing | §6.7. Dropped when no link is bound to a device of the peer. |
| Order | Per conversation in causal order (graph parents); across conversations by priority, then age. This is the router's transmit order (M2 §8.2). |

### 5.8 Contribution policy (ALGORITHMS §8, decision 6 of the brief)

```rust
trait PowerState { fn snapshot(&self) -> PowerSnapshot; fn subscribe(&self) -> watch::Receiver<PowerSnapshot>; }
struct PowerSnapshot { battery_pct: u8, charging: bool, battery_saver: bool, thermal_throttled: bool,
                       metered: bool, roaming: bool, os_suspended: bool }
```

`SimulatedPower` lets tests and `hp-cli --sim-power '<json>'` set the snapshot; this simulates the device's state and disables nothing. `contribution(snapshot)` is evaluated exactly as ALGORITHMS §8, on every change and every `POLICY_EVAL` (60 s). The result goes to the router (`SetContribution`) and to the API (`ContributionChanged { level, reason }`).

What each level does in M3:

| Level (HLD §7.4 row) | Router (radio / LAN carriage) | Mailbox duty | Internet relaying |
|---|---|---|---|
| `Full` (unmetered) | all cases | full | reported `Full` (nothing to relay in M3) |
| `Full` with metered caps | all cases; `Hello.metered = true` | full | reported `Full` + metered caps |
| `SignalAndHold` (battery 20–50 %) | all cases | full | reported "signalling and holding" |
| `Paused` (battery < 20 %, saver, thermal) | own traffic only: R, F, L, G and D′ of others' bundles stop; new foreign bundles are refused (`Refused "paused"`); D of own bundles continues | hold, no transfers (D′ stops) | reported `Paused` |
| `RadioOnly` (roaming) | all cases (LAN counts as local) | hand-over on local links only | reported `Paused` |
| OS suspended | the link manager stops; nothing runs | — | — |

The roaming and OS-suspended rows come from the HLD table; they are reproduced here because ALGORITHMS §8 lists only the first four.

**Mandatory contribution (D17):** no command, setting, flag or config field disables relaying, carrying or mailbox duty. A test fails if any `hp-api` command or `hp-cli` option name or help text matches `(?i)(disable|no|stop|off).*(relay|carry|mailbox|forward)`, outside `--sim-power`, which simulates state.

### 5.9 Link-preview fetcher (V7, Q1, Q2)

#### 5.9.1 When

The UI sends `FetchPreview { url }` when the user enters a link and previews are on (setting `link_previews`, default on). The result returns as `PreviewReady { url, title, description }` or `PreviewFailed { url, reason }`. The UI shows it in the composer. The user may remove it, then sends `SendText { …, preview: Some(..) }`.

#### 5.9.2 Rules (HLD §6.5)

- **URL:** `https://` only, with a host, at most `PREVIEW_URL_MAX` (2 048 B). Userinfo and non-default ports are rejected.
- **Resolution:** the host is resolved by the node itself (`Net::resolve`). **Every** resolved address must be public; otherwise the fetch is refused with `NonPublic`. An address is non-public if it is:
  - IPv4: `0.0.0.0/8`, `10/8`, `100.64/10`, `127/8`, `169.254/16`, `172.16/12`, `192.0.0/24`, `192.0.2/24`, `192.88.99/24`, `192.168/16`, `198.18/15`, `198.51.100/24`, `203.0.113/24`, `224/4`, `240/4`, or `255.255.255.255`;
  - IPv6: `::`, `::1`, `::ffff:0:0/96` (judged by the embedded IPv4), `64:ff9b::/96` (likewise), `100::/64`, `2001:db8::/32`, `fc00::/7`, `fe80::/10`, or `ff00::/8`.
- **Connection:** to one of the checked addresses directly; the address is pinned, so DNS rebinding is impossible. TLS through `hyper-rustls` with `webpki-roots` (Q1), the SNI being the host.
- **Request:** `GET`, `User-Agent: Mozilla/5.0`, `Accept: text/html`, no cookies (never read nor sent), `Accept-Encoding: identity`.
- **Redirects:** 301, 302, 303, 307 and 308 are followed by hand, at most `PREVIEW_REDIRECTS_MAX` (5). Each target goes through the same URL and resolution rules.
- **Limits:** the body is read up to `PREVIEW_MAX_BYTES` (1 MB); the whole fetch, redirects included, is limited to `PREVIEW_TIMEOUT` (5 s). Only `text/html` is parsed; anything else → `NotHtml`.
- **Nothing executes:** no scripts, no sub-resources, nothing else fetched.

#### 5.9.3 Parsing (Q2)

A bounded scanner over the bytes as UTF-8, lossy. It picks:
- the title: `og:title`, else `<title>`;
- the description: `og:description`, else `<meta name="description">`.

Entities `&amp; &lt; &gt; &quot; &#39; &#N; &#xN;` are decoded, whitespace collapsed, and the strings truncated at a character boundary to `PREVIEW_TITLE_MAX` (200 B) and `PREVIEW_DESC_MAX` (500 B). An empty title and description → `NoMetadata`.

#### 5.9.4 Receiver

A receiving node renders only the carried title, description and URL. It never fetches, resolves or connects because of a message (HLD §6.5, §14), and the test of §10.4 proves it.

### 5.10 The `Net` hook (socket guard)

```rust
trait Net: Send + Sync {
  fn resolve(&self, host: &str) -> BoxFuture<io::Result<Vec<IpAddr>>>;
  fn connect_tcp(&self, addr: SocketAddr, purpose: Purpose) -> BoxFuture<io::Result<TcpStream>>;
  fn bind_udp(&self, addr: SocketAddr, purpose: Purpose) -> io::Result<std::net::UdpSocket>;
}
enum Purpose { Routing, Discovery, PreviewFetch }
```

Every socket the node opens goes through `Net`. Production uses `OsNet`. The guard test uses `GuardNet`, which records every call; on the receiving node it fails the test on any `PreviewFetch` call, and on any `resolve` or `connect_tcp` at all.

---

## 6. Message features (HLD §6.5)

### 6.1 Rendering model

`hp-node::view` turns the graph (M1b §8) plus the message table into the conversation the UI sees. Rules are applied in graph order (M1b `Graph::order`). Every rule is a pure function, tested without a network.

### 6.2 New content types (Q7)

| ctype | Name | Payload | Rules |
|---|---|---|---|
| `0x0A` | Typing | `on u8` (0 or 1) | only inside an Ephemeral device message (§6.7); in the graph it is rejected |
| `0x0B` | TextWithPreview | `text_len u16 ‖ text ‖ url_len u16 (1..=2048) ‖ url ‖ title_len u8 (≤ 200) ‖ title ‖ desc_len u16 (≤ 500) ‖ desc` | text, url, title and description must be valid UTF-8; the URL must start with `https://`; title and description must not both be empty; no trailing bytes. A sender drops a preview that breaks one of these and sends the text alone (z1, 2026-12-16) |

Objects larger than a single bundle use content chunks (M1b §6.6), as for long texts.

### 6.3 Per-feature behaviour and tests

| Feature | Content type | Sender | Receiver | Test (§10.4) |
|---|---|---|---|---|
| Text | `0x01` | `SendText` | shown; Delivered receipt queued | covered by the chat runs |
| Reply | `0x02` | `SendText { reply_to }`: the target's id and the reply's text, no text of the target (M1b §9.2, 2026-12-22) | rendered with a quote of the own copy as it is now: at most `QUOTE_MAX` (64 B, cut at a character's end); "deleted" or "not available" without text. When the target comes, changes, is deleted or expires, the reply is sent to the app again (`MessageChanged`) | a reply to an absent, present, edited, deleted and expired target; no byte of the target in the reply's object; no text of a deleted message in any store |
| Reaction | `0x03` | `React { target, emoji, add }` | one per (account, emoji, target); the latest in graph order wins; `remove` clears it | add, re-add, remove, and concurrent add/remove from both sides converge |
| Edit | `0x04` | `Edit { target, text }`; refused locally if the target is not ours or is older than 24 h, and `Invalid` for empty text (z1, 2026-12-16) | accepted iff same sender account and `edit.sent_ms − target.sent_ms ≤ 24 h`; body replaced, `edited = 1`, the old body not kept, nor the text of an edit replaced by a later one or not accepted (M5a §4.5, 2026-12-22); **an edit before its target** is held in `pending_edit` (max 1 000 per conversation, 30 d) and applied when the target arrives | edit arriving before its target; edit after 24 h rejected; edit by the other account rejected; the old body is absent from the DB file |
| Delete for everyone | `0x05` | `Delete { target }`; own messages only | accepted iff the deleter's account is the target's sender (admins: M5); the body is removed and `deleted = 1` (a marker), and the texts of the message's edits go with it, as they do when it expires (M5a §4.5, 2026-12-22); held like an edit if the target is missing; the UI's first-use notice belongs to the UI | **delete by a non-sender non-admin rejected**; delete before its target; the body is gone from the DB |
| Forward | new `0x01` / `0x0B` | `Forward { message, to_conv }`: a new content object with the text (and preview), new `sent_ms`, the parents of the target conversation, no reference to the original | an ordinary new message | **shares no identifier**: neither the 8 B `message_id`, the content hash, the content-object bytes, any envelope byte string of 8 B or more, nor any bundle tag or `bundle_id` of the forward equals or contains one of the original's |
| Delivered receipt | `0x06` | always: batched per conversation, at most 50 ids, sent `RECEIPT_BATCH` (1 s) after the first unacknowledged arrival; also for a contact's manifest, prekey record and address key set (M1a §5.4) | the sender's message goes to `delivered`; an identity object stops going again, and the app hears nothing of it | delivered state reaches the sender |
| Read receipt | `0x07` | `MarkRead { conv, up_to }`, sent only if the own setting `read_receipts` is on (default on) | applied only if the own setting is on | **reciprocal**: with own receipts off, none are sent (the tap of the content sees none) and received ones are ignored (no `read` state appears) |
| Typing | `0x0A` Ephemeral | `SetTyping { conv, on }`, rate-limited (Q6), only with a bound link (§6.7), only if `read_receipts` is on (HLD: it follows that setting) | `Typing { conv, on }`; auto-off after 8 s | **never a bundle**: router `Own` inputs, `outbox` rows and bundle frames contain none while typing toggles 20 times; with no link, nothing is sent |
| Disappearing | `0x08` | `SetDisappearing { conv, seconds }` (0, or 3 600–2 419 200) sends the control message and sets `conversation.disappear_s`; the personal default for new chats is setting `disappear_default` | any party in a 1:1; it applies to messages after it in graph order; `expires_ms = read_ms + timer` on receivers (when read), `sent_ms + timer` on the sender | timers with a test clock: the receiver's countdown starts at read; at expiry the body is gone from the DB, and skipped keys older than the timer in that conversation's sessions are deleted |
| Link preview | `0x0B` | §5.9; the setting `link_previews` (default on) gates `FetchPreview` | renders title, description and URL; makes no request | refusals (§10.4); **socket guard** on the receiver |

**Expiry pass.** Each second the engine deletes expired bodies (`message.body = NULL`, `expires_ms` kept) and keeps the graph node, so parents still resolve (M1b §8). It also deletes reactions to expired messages, and skipped keys older than the conversation's timer. It runs in the same transaction as the rest of the iteration.

### 6.4 Receipt and state flow

`queued → carried → delivered → read`, never backwards. Events: `MessageStateChanged { conv, id, state }`.

### 6.5 Settings

Kept in `settings`:
- `read_receipts` (bool, default true);
- `link_previews` (bool, default true);
- `disappear_default` (u32 seconds, default 0);
- `display_name`.

There is no setting about contribution (§5.8).

### 6.6 Ordering

UI order is `Graph::order` (M1b §8); a held edit or delete changes nothing until it applies.

### 6.7 Typing over a bound link (V6)

1. On `SetTyping`, if the rate limit allows, the engine looks up the links that are **bound** to a device of the peer (M4 §15.15), LAN and internet ones alike (orch, issue #1, 8022996461 point 4; 2026-12-26). Until then it took every link whose interest filter had one of the peer's tags, and such a claim is anybody's to make.
2. With no bound link, it drops the indicator.
3. Otherwise `Device::send_ephemeral` makes one ratchet envelope for each such device, and each goes out as a `Flow` frame (body: the 400 B envelope, without a cover (M1b §6.7), plus zeros) on that device's link, and on no other. The frames go out after the commit of the same iteration, since the chain advances: one that is out before it shares its message key with the next message if the commit is lost (until 2026-12-24 they went first). There is no outbox row.

The receiver handles `Flow` frames outside the router: `Device::deliver_flow` → `Ephemeral` → `Typing` event.

**What a `Flow` frame may do** (orch, issue #1, 7972946599). No postage and no token comes with one, and any node with a link can send it. Before, its envelope was delivered as a paid bundle's is, so a neighbour could fill the 64 fragment objects, the 1 000 held envelopes and the 1 000 held chunks for nothing, and keep the engine busy. Now nothing of a `Flow` frame is ever held for later:
- A fragment (a setup, a contact request, an invite bundle) is never taken.
- A ratchet envelope is taken only if a session opens it at once. One that no session opens leaves no trace, so the same envelope still arrives as a bundle.
- A content chunk is taken only if a message that a session opened has named its content, and only if it opens under that message's key. So it does not matter what link it comes on, and a forged chunk can't spoil the content. The sender puts the message before its chunks.
- *Limit (node-local):* a frame that no session opens costs a try with every session (3.4 µs each). Each link may bring 32 of them at once and 4 a second after that. The links that are not proven (bound to a contact's device, or to an own device) may bring 128 at once and 8 a second together, since a node can come back on a new link. Past that, a link's `Flow` frames are dropped unread until there is room again; the link and its bundles stay. On a link that is not proven only the first two frames are tried at all: the exchange's (M4 §15.15, 2026-12-26). An honest neighbour sends no more there, so what is left of the limit is a bound on how fast new links can bring theirs. Of these two, one whose hint names a session is read past the limit, by that session alone (M4 §15.15; orch, 8105419355).
- *Residual:* a neighbour that keeps using up the shared part, with ever new links, takes tries only from frames whose hint names no session here. A real one is such a frame only if its number lies past the hints that are kept (`HINT_WINDOW`, M1b §6.3); its link then stays without a proof, and typing doesn't show on it. A link that is proven already is not affected.

The link observer sees an ordinary 1 252 B datagram.

---

## 7. `hp-api` (HLD §15)

### 7.1 Shape

```rust
pub const API_VERSION: u32 = 2;   // 2: MessageItem.reply_to is ReplyTo { id, quote } (2026-12-22)
pub fn start(config: Config, platform: Platform) -> Result<(CommandSender, EventReceiver), StartError>;
pub struct CommandSender(..);   // Clone; send(Command) -> CommandId (u64); non-blocking
pub struct EventReceiver(..);   // try_recv(); recv().await; blocking_recv()
pub struct Platform { vault, auth, power, multicast, lan_interfaces, net, clock, rng }  // hp-platform trait objects
```

- **No `hp-*` type crosses into the UI.** Every type in commands and events is defined in `hp-api`. Identifiers are fixed-size byte arrays with hex `Display`: `ConvId([u8; 16])`, `MessageId([u8; 8])`, `RequestId([u8; 16])`, `InviteId(i64)`.
- **Threading.** Commands go into a bounded channel (1 024). Events come out of an unbounded channel that the UI drains on its own executor. `hp-api` never calls back into UI code.
- **Versioning.**
  - `API_VERSION` is reported in `Event::Started { api_version, node_version }`.
  - Enums are `#[non_exhaustive]`.
  - A new command or event is a minor addition; a changed field bumps `API_VERSION`.

### 7.2 Commands implemented in M3

The commands are:
- `CreateAccount { display_name }`, `RestoreFromPhrase { words, display_name }`, `ShowPhrase { auth }` (as built since 2026-12-30: `auth` is the user authentication for this command alone, M5a §3.5; a wrong one gives `Error { NotAllowed }`);
- `SetProfile { display_name }`;
- `CreateInvite { kind: Single | Reusable }`, `RevokeInvite { id }`, `ShowInvite { id, on }` (M6 §7.4), `OpenInvite { link }`, `AnswerRequest { id, accept }`;
- `Block { conv }`, `Unblock { conv }`;
- `SendText { conv, text, reply_to: Option<MessageId>, preview: Option<Preview> }`;
- `React { conv, target, emoji, add }`, `Edit { conv, target, text }`, `Delete { conv, target }`, `Forward { from_conv, message, to_conv }`;
- `MarkRead { conv, up_to }`, `SetTyping { conv, on }`, `SetDisappearing { conv, seconds }`;
- `SetSetting { key, value }`, `FetchPreview { url }`;
- `ListConversations`, `LoadMessages { conv, before: Option<MessageId>, limit }`;
- `Shutdown`. `Event::Stopped` answers it, once the databases are closed. **Dropping the `EventReceiver` stops the node too,** without that event, and waits for the engine's thread to end: no process may end while the thread is at work, since the libraries clean up under it and a page read then crashes (2026-12-23). What was queued before is still done. The wait goes on for as long as the engine gets something done; it gives up after 30 s without one input or part of the end done (2026-12-29; before, 5 s in all, which ran out on a busy machine). **An app with a screen doesn't do that on its main thread** (orch, 2026-12-29): it can take longer than Android's 5 s. It sends `Shutdown`, goes on, and waits for `Stopped` elsewhere.

The other HLD commands (`LinkDevice`, groups, calls, attachments) return `Error { kind: NotYet }`.

### 7.3 Events

`Started`, `AccountReady { account_short }`, `Phrase { words }` (only after `ShowPhrase` and re-authentication), `InviteCreated { id, link }`, `ContactRequest { id, lane, display_name, same_name_as }`, `ContactAdded { conv, display_name }`, `Conversations { list }`, `Messages { conv, items }`, `MessageReceived { conv, item }`, `MessageChanged { conv, item }` (edit, delete, reaction, expiry), `MessageStateChanged { conv, id, state }`, `Typing { conv, on }`, `PreviewReady`, `PreviewFailed`, `LinkStateChanged { lan_links: u32 }` (a count only; no addresses or keys), `ContributionChanged { level, reason }`, `StorageBlocked { on }` (§5.2), `Error { command: Option<CommandId>, kind, detail }`.

`Error.detail` never contains keys, tags, addresses or message content (CLAUDE.md "Secrets").

### 7.4 Errors

Every command either produces its result event(s) or exactly one `Error { command: Some(id) }`. Kinds: `NoAccount`, `AlreadyExists`, `NotFound`, `NotAllowed` (edit or delete of another's message, edit window passed), `Invalid` (a bad argument), `Storage`, `NotYet`, `Busy`.

---

## 8. `hp-cli`

```
hp-cli run --dir <path> (--passphrase-file <f> | --passphrase-stdin) [--mobile] [--sim-power <json>]
           [--peer <addr:port>]   (tests only, §3.2)
```

**Passphrase (Q4):** read from the file, or, with `--passphrase-stdin`, from the first line of stdin, before any command. Never from argv or the environment, since process lists and environments can be read.

**Input:** JSON lines on stdin, one command per line, mirroring §7.2, for example:

```json
{"cmd":"SendText","conv":"9f…","text":"hello"}
```

`"id"` is optional; otherwise the CLI numbers the commands.

**Output:** JSON lines on stdout, one event per line, with fields as in §7.3; byte ids are hex. Example:

```json
{"ev":"MessageReceived","conv":"9f…","item":{"id":"ab…","from_me":false,"text":"hi","sent_ms":…,"state":"delivered"}}
```

stderr carries only lifecycle lines; it never logs keys, tags, addresses or content.

**Rules:**
- Exit code 0 on `Shutdown`, 2 on a usage error, 1 on a fatal error.
- `serde` / `serde_json` are used for the CLI and test fixtures only; never on the wire (decision 10).
- No option disables contribution (§5.8; tested).

**Test harness** (`crates/hp-cli/tests/`, plus a script for the phone):
- `TwoNodes` drives two `hp-cli run` processes, local or one over `adb shell`, through stdin and stdout.
- `wait_for(predicate, timeout)` waits on the event stream.
- `wifi(off|on)` on the phone runs `adb shell svc wifi disable|enable`, which needs no root.

---

## 9. UI seam (decision 2) — deferred to a later milestone

**Owner decision (2026-11-30): the UI seam is removed from M3.** No UI crate is touched in M3; `hp-api` is tested headless (§14 item 10). The design below is kept as notes for the milestone that wires the UI. Notes from a prototype that was built and then reverted: keep `EngineHooks` in UI ids only, so `hushpeer-ui` needs no `hp-*` dependency; the adapter binds an own message's engine id when the engine's `MessageChanged` (queued) for it arrives; `create_direct_chat` seeds a demo greeting that an engine contact must clear; until the UI has account and invite screens, setup needs some non-command-line passphrase source.


**`hushpeer-desktop`.**
- `Cargo.toml`: `[features] engine = ["dep:hp-api"]`, with `hp-api` an optional dependency; the default build is unchanged.
- New `src/engine.rs` (the adapter):
  - starts `hp-api` with a data directory under the OS app-data directory, a `PassphraseVault` (Q4) and `SimulatedPower::full()` on desktop;
  - drains events on GPUI's background executor and applies them to the app through the small hooks below;
  - translates the UI's "send" into `SendText`, and its read and typing actions into `MarkRead` and `SetTyping`.
- `src/main.rs`: behind `#[cfg(feature = "engine")]`, wires the adapter into app construction. At most about 15 lines.

**`hushpeer-ui`** (minimal; the UI session may restyle):
- `src/app.rs`:
  - a field `engine: Option<EngineHooks>` (callbacks for send, read and typing);
  - `pub fn engine_incoming(&mut self, conv, msg, cx)`, which appends a received message to the existing list through the same path the demo reply uses;
  - `pub fn engine_state(&mut self, conv, msg, state, cx)`, which maps to `set_delivery`;
  - `pub fn engine_typing(..)`, which maps to `set_typing`.

  When `engine` is `Some`:
  - `auto_reply_enabled` is forced false;
  - **`persist_now` writes nothing** (HLD §13: once `hp-store` is connected, nothing unencrypted is written to disk);
  - the send path calls the hook instead of only the local store.
- `src/lib.rs`: re-exports `EngineHooks`.

No GPUI type enters `hp-*`, and no `hp-*` type other than `hp-api`'s enters the UI crates. The report lists every UI file touched, with the line counts.

**Screenshots:** the desktop with `--features engine` showing messages from the phone arriving live (acceptance 2).

---

## 10. Tests, tap and benchmarks

### 10.1 Unit and property tests (alongside the code)

- **`hp-wire`:** `MaskedDatagram` round trip for every `L` in 21..=1 250; rejection of other sizes, a wrong key, and a bad pad; golden vectors; content types `0x0A` and `0x0B` (round trip, rejections, vectors).
- **`hp-link`:**
  - TLS against a classical-only peer → refused;
  - peer key check and `NAME_MISMATCH`;
  - the dial rule and duplicates (simultaneous dials → exactly one link);
  - rotation (the old link is closed with `ROTATED` only after the new one is up; frames sent across the change are all received, in order);
  - the hold (a datagram arriving before key registration is delivered after it; past 200 ms it is dropped);
  - `k_pub` retirement.
- **`hp-node`:**
  - every row of §6.3 as a two-node in-process test over loopback QUIC;
  - every view rule as a pure test;
  - every policy row (§10.5);
  - preview rules (§10.4);
  - crash and deletion (§10.7).

### 10.2 Acceptance runs (brief step 3)

1. **PC ↔ phone (`hp-cli`):**
   - no manual address;
   - create accounts, an invite, a request, acceptance;
   - **100 messages each way**: every message delivered exactly once and in order on both sides (graph order equals send order, ids compared);
   - then the same with the phone's Wi-Fi off and back on mid-conversation (`svc wifi`): messages sent meanwhile are queued and delivered after the reconnect, exactly once and in order. Reported: the reconnect time and the delivery delay.
2. **UI:** desktop with `engine` ↔ phone; screenshots.
3. **Tap** (§10.3).
4. **§6.5 rows** (§6.3, §10.4).
5. **Link preview** (§10.4).
6. **Policy** (§10.5).
7. **Persistence** (§10.7).
8. **All earlier tests** on Windows and in WSL; clippy on all `hp-*` crates; new fuzz targets 10 min each in WSL.
9. **Benchmarks** (§10.6).

### 10.3 The tap checks (decision 9, H1)

- **One size:** on both nodes, after each connection's "established" mark, every recorded datagram is 1 252 B in both directions. Handshake datagrams are also 1 252 B; they are exempt from masking only.
- **Uniform masked bytes:** over a captured session of at least 10 000 datagrams (the 100-message chat plus a bulk phase), the 2 `mlen` bytes and the first 16 pad bytes of every post-handshake datagram must pass:
  - a chi-square test per byte position over 256 bins at p > 0.001;
  - a test that the 16-bit `mlen` values are independent of the true `L` (a contingency of `L` class — ACK-only, < 200, ≥ 200 — against the top 4 bits of `mlen`, at p > 0.001).
  The statistics and p-values are reported.
- **No loss at the switch:** in 200 fresh loopback connections with no induced loss, the number of datagrams dropped by the envelope socket is 0. Datagrams held and later delivered are reported.
- **Capture:** Wireshark/`tshark` is not installed on the PC (spike S6), so there is no capture comparison unless it is installed; the report says which.

### 10.4 Link preview and the socket guard

- **Fetcher refusals** (with a fake `Net` that resolves names to chosen addresses and connects "public" addresses to a local test TLS server whose certificate the test trusts):
  - `http://` refused;
  - direct targets refused: `https://127.0.0.1/`, `https://[::1]/`, `https://169.254.1.1/`, `https://10.0.0.5/`, `https://[fd00::1]/`, `https://[::ffff:127.0.0.1]/`; <!-- privacy-check: allow (test cases of the preview's address filter, not hosts) -->
  - a name resolving to a private address refused, and so is a name resolving to a mix of public and private;
  - a public name that redirects (302) to a private one: refused at the redirect;
  - a redirect chain of 6: refused;
  - a body of 2 MB: truncated at 1 MB and parsed;
  - a server that stalls: refused at 5 s;
  - a non-HTML response: refused;
  - no `Cookie` header is ever sent, and `Set-Cookie` is ignored.
- **Receiver socket guard:** node B runs with `GuardNet`. A sends a `TextWithPreview` whose URL names a host the test also serves. B receives and renders it. The test passes iff B's `GuardNet` recorded no `resolve`, no `connect_tcp` and no `PreviewFetch` call, and the test server saw no connection.

### 10.5 Contribution policy

For each row of the HLD §7.4 table (and the boundaries 19/20 and 49/50 %), `SimulatedPower` is set on node B, and the test checks:
- the `ContributionChanged` level and reason;
- that a third node's foreign bundle is carried by B (or refused when `Paused`);
- that a mailbox-duty bundle B holds is (or is not) handed over;
- that B's own messages still flow in every row.

Also: the D17 grep test (§5.8), and that `ContributionChanged` arrives within 1 s of a state change, as well as at the 60 s re-evaluation.

### 10.6 Benchmarks (PC and phone core 7)

| What | How |
|---|---|
| Connection set-up | discover → `LinkUp`, and handshake only; median and p95 over 20 runs, both directions |
| RTT | 1 024 B frame echo over the link, 200 samples |
| Message latency | `SendText` → the peer's `MessageReceived`, 100 messages each way, median and p95 |
| Throughput | bulk sealed frames, with and without batching (§2.4.5), both directions |
| Node start-up | `hp-cli run` to `Started` and to the first `LinkUp`, with an existing account |
| Send cost | engine time and commits per `SendText` (target: one commit; reported) |
| `engine_state` size | before (M1 blob) and after the split, with 1 and 50 sessions |

### 10.7 Persistence (decision 7)

- The M1 crash test (kill at every persist point of a 200-message exchange) and the deletion test pass with the split storage, driven through `hp-node`'s engine rather than the M1 harness. The M1 harness tests keep passing unchanged.
- Additional crash points: after the main commit but before the relay commit, and after the commit but before `BundlesBuilt`. Every message is delivered exactly once after restart.
- Reported:
  - `engine_state` bytes;
  - commits per send (1);
  - the send time on the PC and the phone.

### 10.8 Fuzz targets (10 min each, WSL)

- `masked_datagram` (unmask with fixed keys plus quinn-free parsing);
- `content_object` (extended with `0x0A` and `0x0B`);
- `device_message` (the Ephemeral dtype);
- `link_frame_stream`: arbitrary bytes as a received frame stream into the link manager's decoder;
- `preview_html`: the scanner of §5.9.3, input capped at 1 MB (Q2).

---

## 11. Constants (new, for `consts.rs` and HLD §17)

| Name | Value | Where |
|---|---|---|
| `QUIC_DATAGRAM_LEN` | 1 252 B | §2.4.3, answer (a) |
| `QUIC_MTU` | 1 250 B | §2.4.2 |
| `NODE_KEY_ROTATION` (LAN row) | 15 min | §2.3 (radio and LAN; internet 24 h, M4) |
| `LINK_CONNECT_TIMEOUT` | 10 s | §2.4.2 |
| `LINK_IDLE_TIMEOUT` / `LINK_KEEPALIVE` | 30 s / 10 s | §2.4.2 |
| `LINK_DIAL_BACKOFF` | 3 s | §2.7 |
| `LINK_RECONNECT_MAX` | 30 s | §2.7 |
| `MASK_HOLD` / `MASK_HOLD_MAX` | 200 ms / 64 per address | §2.4.3 |
| `MASK_PUBLIC_GRACE` | 10 s | §2.4.3 |
| `RECEIPT_BATCH` | 1 s | §6.3 |
| `TYPING_RESEND` / `TYPING_TIMEOUT` | 5 s / 8 s | Q6 |
| `PREVIEW_MAX_BYTES` / `PREVIEW_TIMEOUT` | 1 MB / 5 s | HLD §6.5 |
| `PREVIEW_REDIRECTS_MAX` | 5 | §5.9 |
| `PREVIEW_URL_MAX` / `_TITLE_MAX` / `_DESC_MAX` | 2 048 / 200 / 500 B | §5.9, §6.2 |
| `POLICY_EVAL` | 60 s | ALGORITHMS §8 |

HLD §14's LAN row says "1 252 B datagrams with the inner packet length masked". The spec reads that as the length **and** the padding (V2).

---

## 12. Build order (brief step 2)

1. **`hp-link`.** Wire and crypto additions; the masked envelope with its tests; then QUIC, mDNS, the link manager and the tap.
2. **`hp-node` persistence first:** `hp-store` migration 2, the `hp-session` row split, the engine loop and the outbox. The M1 crash and deletion tests run on it before any networking.
3. **`hp-node`:** routing, identity and invites, view rules, policy, fetcher.
4. **`hp-api`**, then **`hp-cli`**.
5. **`hp-api` headless tests** (the UI seam is deferred, §9).

Acceptance (§10.2) follows. The report is `docs/reports/M3.md`, failures first. `docs/HANDOFF.md` is updated at every stop.

---

## 13. As built: `hp-link` (checkpoint 1, 2026-11-30)

Clarifications made while building. None changes a byte layout.

1. **`mask()` and `unmask()`** live in `hp-link::envelope`, not in `hp-wire`, because `hp-wire` has no crypto dependency (HLD §15; approved). The golden vectors are in `crates/hp-link/tests/vectors/envelope.txt`, and the fuzz target goes in `crates/hp-link/fuzz`. The byte layout is §2.4.3, unchanged.
2. **The public mask key's label** is `hushpeer/v1/link/len-mask-public`. Labels have exactly four parts (`hp-crypto` label test), so `.../len-mask/public` was not allowed.
3. **The `Link` trait (§2.2)** takes the form of the link manager's interface:
   - `LinkEvent::{Up, Frame, Down, Interfaces, Rotated}` out;
   - `ManagerHandle::send(id, plaintext)` in.

   A link seals and opens its own frames with its exporter keys (`QuicLink::send_plain` / `recv_plain`), since those keys belong to the connection. The node never sees sealed frames.
4. **Rotation overlap.** When the replacement link is up, the old link carries frames for `ROTATE_OVERLAP` (5 s, a code constant, not in HLD §17). Then the old link's queue is flushed, its stream finished, and it is closed with `ROTATED`.

   **Re-homing.** A link that arrives on an *old* identity, because the peer rotated and dialed our old endpoint, is re-homed at once: our current identity dials the address it came from, which is the peer's new endpoint. With simultaneous rotation this gives a link between the two new identities; duplicates are resolved by §2.7.

   Found on the PC: without these two rules, both sides rotating at once left links on old endpoints that died when those retired, and frames queued on a closed link were lost.
5. **Incoming connections are completed in parallel,** one task each. Completing them one at a time delayed the next connection's key registration by more than `MASK_HOLD`.
6. **Check and hold under one lock.** The receive path checks the keys and holds a datagram in one critical section. A key registration between a failed check and the hold used to leave a datagram held after the retry had already run, so it expired: 1–3 drops per 200 connections, found by the "no loss at the switch" test.
7. **Keys stay registered 5 s** after a link is dropped, so the peer's closing packets during QUIC's draining period still open.
8. **Interface capability (K2).** `if-addrs` reports no up or multicast flags; it lists only interfaces that are up. "Multicast-capable" is read as "has an IPv4 address with a broadcast address". An IPv6 address counts when its interface also has such an IPv4 address.
9. **The OS random generator** is `hp_link::rng::OsRng`, the system CSPRNG through aws-lc (already linked by rustls). If the system generator fails, the process aborts.

## 14. As built: `hp-node` and the session, route and identity additions (in progress)

1. **Persistence (decision 7).**
   - The session layer's rows are written by diff. Each commit compares every item's encoding with a fingerprint of what was last written, and writes only changed sessions, held envelopes, fragments, held chunks, pending pointers and `seen_setup` entries. `engine_state` holds only the bounded rest (format `0x04`, 77 B in the M1 benchmark).
   - **Deviation:** a session's skipped keys stay inside its sealed `session.state_sealed` row; there are no `skipped_key` rows. A session row is rewritten only when that session changed. Accepted by the orchestrator.
   - A database written by M1 (format `0x03`) still loads, and its next commit writes the rows.
2. **Edit, delete, expiry.**
   - An edit rewrites the stored content object with the new text, keeping its id and parents, so the old text is gone from the database and the graph still reloads.
   - A deleted or expired message's body becomes a Delete content object that names the message itself.
3. **Invite flow (V8).**
   - The invite bundle travels as fragments (type `0x15`, M1b §6.4; object `0x03` before the cover) on the LAN bundle tag. That tag is `derive_key(hushpeer/v1/invite/lan-bundle, seed)[0..8]`, separate from the invite tag, so the inviter's own router does not keep the bundle as "mine".
   - **A link for many people answers nearby only while the app shows it** (M6 §7.4, since 2026-12-31). At any other time its invite tag isn't in the filter on a LAN link, and the inviter's own pieces of the bundle aren't listed there and don't go over it. `ShowInvite { id, on }` says what's on the screen; 10 minutes after `on: false`, or after the link was made, it's over. A link for one person answers as before.
   - The inviter keeps listening on the invite tags of used single-use invites. Its requester addresses it by that tag until the contact is final.
   - An expired reusable link is listened on, by its `invite_tag` column, while a stored request or a join through it is under way, for at most `INVITE_LIFETIME` after its expiry (M1a §6.8, "Expiry"; reviewer, upkeep B3). `open_invites` returns it with no LAN bundle tag.
   - Until each side has the other's address key set, the requester addresses the inviter by the invite tag, and the inviter addresses the requester by its reply tag (`contact_route`).
   - Requests go to `hp-identity::process_request`, not the M1 harness path.
4. **Router changes found while building:**
   - **(a) Consumed bundles count as released.** A bundle this node's session consumed enters G1's released set, and bundles waiting in `pending_session` are listed in the summary vector. Otherwise unacknowledged kinds (content chunks, request fragments) were offered again by case D at every plan.
   - **(b) Own bundles go out at once.** A new own bundle is decided alone and appended to the own queue of every link that has a plan, instead of waiting up to 30 s for the next re-evaluation. M4c (decision 5, the owner 2026-12-12): it goes after the queued own bundles of its class or a lower one, not at the back, and for case R ahead of the plan's own case-R spray copies; queued bundles to the same destination tag move up with it and stay ahead of it. An own bundle the peer refused goes back the same way; a refused spray copy of the plan goes to the back. Only the order of the router's own queue changes (`place_own` in `hp-route`).
   - **(c) Released ids are duplicates.** An incoming bundle whose id is in the released set is refused as a duplicate.
   - **(d) Fresh own bundles skip the summary test.** An own bundle created after the peer's summary vector arrived skips that summary's Bloom test. A hit there can only be a false positive (about 1 % per item), and it held a fresh bundle back until the next re-evaluation. That was the flaky first contact: one fragment or identity bundle in a burst waited 30 s, and the contact sometimes took more than 120 s. The router records when each peer's summary arrived.
   - **(e) No re-send before a newer summary** (orchestrator). Each link keeps the set of bundle ids sent on it since the peer's last summary vector. A bundle in that set is not sent on that link again; the set is cleared when a newer summary arrives.
   - A1 re-run with (a)–(c): 98.5 % / 28.9, 99.2 % / 30.8 and 99.3 % / 25.0 at 0 / 10 / 30 % online. Gates pass. The re-run with (d) and (e) is in the M3 report.
   - Loopback first contact, 10 runs each:
     - with (d): 9.2, 9.4, 9.1, 7.0, 9.5, 8.9, 8.9, 8.8, 7.5 and 15.0 s; 150–268 duplicates refused per run. The 15 s run is token pacing of a 41-bundle burst behind duplicates;
     - with (d) and (e): 6.0, 6.2, 5.9, 5.0, 6.7, 5.0, 7.3, 6.1, 5.9 and 7.0 s; 26–40 duplicates refused per run, no token refusals.
5. **The node answers the router for every delivered bundle:** `AckProduced` with or without an ack secret when the envelope was consumed, `DecryptFailed` otherwise.
6. **Pacing and minting.**
   - Bundle frames are paced per link to the receiver's token bucket (`TOKEN_BURST`, `TOKEN_RATE_M`); control frames are not. Since 2026-12-22 the router itself hands out no more bundles than that bucket has room for (M4 "Tried and reverted", `m5_pull_paced`), so a bundle waits where it survives its link.
   - Postage (22 bits) is minted in one blocking task per bundle, about 0.1–0.4 s each.
   - Loopback first contact: about 7.5 s, against 152 s before.
7. **Link-preview fetcher (§5.9, Q1, Q2).**
   - `hp-node::preview`, about 300 lines: a bounded HTTP/1.1 GET written on `rustls` (aws-lc-rs provider) with the `webpki-roots` trust store, instead of `hyper`, `hyper-util`, `hyper-rustls` and `http-body-util`. One request, `Connection: close`, `Accept-Encoding: identity`, no cookies; chunked bodies are decoded. **Deviation from Q1's crate list:** fewer dependencies (`webpki-roots` 1.0.12 only, licence CDLA-Permissive-2.0, recorded in the root `Cargo.toml`).
   - The rules: HTTPS on port 443 only, no userinfo; every resolved address must be public (§5.9.2; IPv4-mapped and NAT64 judged by their IPv4), and the connection goes to a checked address, so DNS cannot rebind; redirects are followed by hand (at most `PREVIEW_REDIRECTS_MAX`), each target checked again; at most `PREVIEW_MAX_BYTES` and `PREVIEW_TIMEOUT` in all; `text/html` only.
   - The scanner (Q2) reads `og:title` or `<title>`, and `og:description` or `<meta name="description">`, decodes the common entities, collapses whitespace and truncates at character boundaries to 200 / 500 bytes.
   - All sockets go through the `Net` hook (`Platform::net`; §5.10). Tests: `tests/preview.rs` (a fake `Net` over a local server: non-public targets direct, by name and by redirect, with no connection opened; relative redirects; the redirect limit; non-HTML; 2 MB truncated; a stalling server refused at 5 s; no `Cookie` header), unit tests for addresses, URLs and the scanner, and an ignored test against `https://example.com/` (passes). Receiver guard: `tests/two_nodes.rs::receiver_makes_no_request_for_a_link_preview` (B's `Net` recorded no call).
   - The `preview_html` fuzz target is not written yet.
8. **`hp-api`** re-exports `hp-node`'s commands, events and ids and adds `start(NodeOptions)` with the platform defaults (passphrase vault, system clock, OS randomness, K2 interfaces, the OS network). `NodeOptions` also carries the test-only `peers`, `discovery` and `port`.
9. **`hp-cli`** (§8): `hp-cli run --dir D (--passphrase-file F | --passphrase-stdin) [--mobile] [--sim-power JSON] [--peer A]... [--no-discovery] [--port P]`. Commands are JSON lines on stdin (`{"cmd": "SendText", ...}`, field names as in `hp-api`); each is answered by `{"ev": "Accepted", "command": n}`, and a bad line by an `Error` event of kind `Invalid`. Events are JSON lines on stdout; stderr carries only `started` / `stopped`. Dependencies: `clap` 4 and `serde_json` (decision 10). Tests: `crates/hp-cli/tests/cli.rs` (two processes: account, invite, contact, a message each way, about 9 s) and the D17 test (no `hp-cli` option or help line and no `Command` or `Setting` variant matches the pattern of §5.8).
10. **`hp-api` headless test** (replaces the UI seam, owner decision): `crates/hp-api/tests/headless.rs` starts two nodes with `hp_api::start` (passphrase vault, as in production) and drives them through commands and events only: accounts, invite, contact, a message each way with its delivery state, and a restart that reopens the account.
11. **Contribution policy tests (§10.5)**, `crates/hp-node/tests/two_nodes.rs`:
    - `contribution_follows_power_within_a_second`: every HLD §7.4 row and the 19/20 and 49/50 % boundaries; each change is reported with its reason within 1 s (measured 5–251 ms).
    - `a_paused_relay_carries_only_its_own_traffic`: chain A–B–C. A paused B still delivers its own message to A; for 25 s A receives no request from C through B; when B returns to Full, the request and the contact go through it.
    - Not covered: mailbox-duty hand-over (no duties are assigned on the LAN in M3), and the 60 s re-evaluation event.
12. **Found by these tests, resolved** (orchestrator decisions):
    - **(f) Relayed bundles are decided when their mix delay ends.** A stored foreign bundle is recorded with its eligible time and decided alone at the first `Tick` after it, through the same path as (b), onto the link's others queue. Relay contact went from 157 s to 12–20 s typically.
    - **(g) Invite bundles stay for other openers.** `Input::SetSharedTags`: the node passes the LAN-bundle tags of the invites it is joining. A consumed bundle on one of those tags returns to the relay store instead of the released set (a). Test `a_relay_that_opened_an_invite_carries_it_on` (A–B–C, both B and C open A's reusable invite).
    - **(d′) Fresh foreign bundles skip the summary test**, as (d) does for own ones, when `eligible_at_ms > summary_ms + MIX_DELAY_MAX` (which proves arrival after the summary). At most one duplicate send.
    - **(e) completed:** when a newer summary clears a link's "sent since" set, those bundles are decided again at once.
    - **(h) "Sent since" entries expire after 5 s** (`SENT_SINCE_EXPIRY_MS`), so a copy the receiver refused (token bucket) is offered again without waiting for its next summary. On all links it cost A1 3.3 points (bisect below); restricted to M-frame links it then broke `two_nodes::a_paused_relay_carries_only_its_own_traffic` (3/3; passes with (h) disabled). **(h) is off in production for M3** (orchestrator: delivery beats latency); the flag and the code stay. M4 items: the refusal signal (a receiver naming the ids it refused), and the "sendable but not queued" state seen at A and B in the failing runs, which may be a planning bug that (h) only exposed (traces kept in the session scratchpad, `traces-m4/`).
    - Remaining chain outliers (39–70 s): a summary Bloom false positive on an own fragment created before the peer's summary (not covered by (d)/(d′); cleared at the next summary), and one run where B neither stored nor refused C's request fragments during its own join (not determined from the logs).
13. **A1 bisect and the final run.**
    - `RouteParams::m3_dprime`, `m3_f`, `m3_h`, `m3_e_requeue`, `m3_h_m_only` (all on in production, pinned by `production_values`); in the simulator `--m3-off dprime,f,h,erq` and `--m3-h-all-links`.
    - 0 % online, BtDevice, production acks: all on, (h) on all links 94.7 % / 28.6; all four off 98.5 % / 27.9; (d′) off 94.6 %; (f) off 95.1 %; (h) off 98.0 %; (e) re-queue off 94.7 % (no effect in the simulator). (g) is node-only.
    - With (h) on M-frame links only: BtDevice 98.0 % / 28.4, 99.1 % / 30.0, 99.5 % / 24.4 tx at 0 / 10 / 30 % online; Unlimited 94.7 / 97.2 / 98.1 %. Superseded: (h) is now off; the final A1 with (h) off is in the M3 report.
14. **Receiver graph order.** A message's `graph_pos` was its index at arrival, so an out-of-order arrival left later-stored messages misplaced (failed the PC↔phone order check).
    - A first fix rewrote positions from the first arrival's index. It still failed on the production values: an arrival can also move a message that had been placed early because its parent was missing, which shifts everything after its old slot.
    - Now each conversation's last written order is kept (`Live::last_order`), and positions are rewritten from the first index where the new order differs (`first_changed`, unit test `order_tests`). After a start, each conversation is rewritten once.
15. **Relay persistence (§5.2), built after checkpoint 2.**
    - `Router::persist_changes()`: the non-own held bundles diffed at commit against what was last persisted (a deviation from per-mutation `Output::Persist`; same information). Blob `0x01 ‖ copies ‖ flags ‖ stored_expiry_min (u32) ‖ bundle (480 B)`, flags: bit 0 from the internet, bit 1 a bucket's copy of a bundle that is carried on as well (M5a §5.4); buckets `Carried` and `Mailbox` (owner index, u64 BE).
    - `RelayStore::apply` (one transaction; over-quota puts are skipped and counted) and `items`; `Input::Restore` at start. Test `a_carried_bundle_survives_the_relays_restart`.
    - M5a: `PersistChange::Own` (table `own`), `Router::persist_failed`, and the transaction before the frames (§5.2).
16. **Crash points (§10.7).** Feature `crash-points`: `Config::crash = CrashAt::{MainCommit(n), BeforeRelayCommit(n), BeforeBuilt(n)}` stops the engine dead. `tests/crash.rs`: chain A–B–C, 20 cases. C holds exactly A's committed messages, once each, in order, in every case.
17. **Setup pruning (benchmark finding).** `Device.setups` (each own setup message, about 2.8 KB, kept for re-sending) were never removed, so the `engine_state` rest grew per contact. `Device::prune_setups` keeps a setup only while its session is `Initiated`; it runs in `tick` and before each commit. With 50 established sessions the rest is 77 B, as for an empty device (`tests/state_size.rs`).
18. **Link manager:** on a fresh mDNS `Resolved` for a peer whose dials failed, the redial backoff restarts (attempts 0, dial at once by the dial rule). Not on every announcement, which would keep postponing the higher instance's dial.
19. **Link-preview scanner:** the `preview_html` fuzz target found a title that ended with a space after truncation; fixed, regression test with the fuzz input.
21. **Duplicate links on simultaneous rotation.** A new link dropped as a duplicate still retires the link it was to replace (`rotation_of`): the surviving duplicate already joins the pair from the current identity. Before, a simultaneous rotation could leave the replaced link up (two live links per side; intermittent on Linux). Test `simultaneous_rotation`: 20/20 in WSL and on Windows.
20. **Other additions:** `Event::Stats` gained `commits` and `busy_us` (benchmarks), later `unreadable_rows` (z1, 2026-12-16: stored messages whose content did not decode at this start, loaded without parents; 0 outside a bug); `hp-link::frames` (pure `seal_frame` / `open_frame`, fuzzed by `link_frame_stream`); fuzz crates `crates/hp-link/fuzz` and `crates/hp-node/fuzz`.
