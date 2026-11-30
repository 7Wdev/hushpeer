# Spike S6 — post-quantum QUIC on the LAN (M3 step 0)

Date: 2026-11-30. Code: `spikes/quic-lan/` (one binary: `server`, `client`, `announce`, `browse`). Brief: `docs/briefs/M3-link-node-api.md`, step 0.

Machines:
- PC: Windows 11, wired, 10.0.0.38.
- Phone: Galaxy S25 Ultra on Wi-Fi, 10.0.0.22, running the binary from `/data/local/tmp` through `adb shell` (adb over Wi-Fi).

The phone was cleaned afterwards: no files left, no process running.

Versions:
- quinn 0.11.12 (quinn-proto 0.11.19)
- rustls 0.23.46
- aws-lc-rs 1.19.0 (aws-lc-sys 0.47.0)
- mdns-sd 0.13.11
- tokio 1.54.1

## Results first

| Question | Answer |
|---|---|
| X25519MLKEM768 only, with RFC 7250 raw public keys on both ends | **Works** on PC and phone, in both directions. The negotiated group is X25519MLKEM768 every time (server sees a 1 216 B client share). A client offering only X25519 is refused: `NoKxGroupsInCommon`. |
| One datagram size after the handshake | **Yes**, with a socket-level envelope ("env"): every UDP payload is 1 252 B in both directions on both ends, the handshake included, and also under 5 % induced loss. |
| quinn's own `pad_to_mtu` ("pad") | **Not usable.** One size after the handshake when nothing is lost, but handshake packets keep their own sizes (51 / 424–427 B), loss probes are documented as exempt, and **with any induced loss (1 % or 5 %) the connection dies** (`ConnectionLost(TimedOut)`), every run. The same settings without `pad_to_mtu` survive. |
| Cost of fixed size | env vs plain on the LAN, 3 runs each way: roughly −15 to −25 % throughput, within Wi-Fi noise of the same order. Both are far above messaging needs (env ≥ 186 Mbit/s in the worst run). |
| mDNS-SD from `adb shell` | **Announce and browse both work** on the phone, also with the screen off (dozing). Resolution takes 0.02–0.10 s. |
| aws-lc-rs build | **No CMake, no Go** needed on Windows or for Android. On Windows NASM is not needed either. Android: NDK r28c (clang), cross-built in WSL. |

## 1. TLS: X25519MLKEM768 and raw public keys

Configuration (both ends):
- the `aws_lc_rs` provider with `kx_groups = [X25519MLKEM768]` and the TLS 1.3 suites only;
- `with_protocol_versions(&[TLS13])`;
- ALPN `hushpeer-s6`.

The identity is an Ed25519 key built as PKCS#8 v1 (RFC 8410) from a random 32-byte seed. It is loaded through the provider's `key_provider`, and its SPKI is the "certificate". So production can derive the key from `hp-crypto`'s seed without aws-lc key generation.

Raw public keys use rustls' own RFC 7250 support:
- server side: `AlwaysResolvesServerRawPublicKeys`, plus a `ClientCertVerifier` with `requires_raw_public_keys() = true`;
- client side: `AlwaysResolvesClientRawPublicKeys`, plus a `ServerCertVerifier` with `requires_raw_public_keys() = true`;
- both verify the handshake signature with `verify_tls13_signature_with_raw_key`, Ed25519 only.

The spike accepts any key and prints it. Hushpeer authenticates the node key above TLS, which is for the spec.

To show the negotiated group, the group is wrapped so that each use is recorded. Typical lines:

```
CLIENT mode Env connected to 10.0.0.22:4433 kx ["X25519MLKEM768 (client share)"] …
SERVER connection from 10.0.0.38:58173 kx ["X25519MLKEM768 (server, peer share 1216 B)"] peer key 302a300506032b6570032100…
CLIENT handshake failed: aborted by peer: the cryptographic handshake failed: error 40: peer is incompatible: NoKxGroupsInCommon  kx tried ["X25519 (client share)"]
```

(The last line is a client restricted to classical X25519 against a normal server.)

The Client Hello carries a 1 216 B key share, so the first client flight is 1 326 B in plain quinn: two datagrams, 1 326 + 1 200.

## 2. Fixed-size datagrams

Modes:
- **plain:** quinn defaults (MTU discovery on, GSO on).
- **pad:** `initial_mtu = min_mtu = 1252`, MTU discovery off, GSO off, `pad_to_mtu(true)`.
- **env:** a custom `AsyncUdpSocket` on a plain tokio socket. Every QUIC packet is sent as `len u16 ‖ packet ‖ zeros`, padded to 1 252 B; a datagram of any other size is dropped on receipt. quinn's MTU is fixed at 1 250, MTU discovery off, GSO off. One datagram per send and per receive, so no GSO or GRO.

In every mode an M frame (1 024 B) travels in one QUIC DATAGRAM frame. quinn's `max_datagram_size` is 1 162 (plain), 1 214 (pad) and 1 212 (env), so one M frame always fits.

The tap wraps the socket on both ends and records every datagram's size, direction and time, split at "connection established".

**Tap, the measured connection, phone server / PC client** (counts are datagrams):

| Mode | Phase | PC sent | PC received | Phone sent | Phone received |
|---|---|---|---|---|---|
| plain | handshake | 1326, 1200×3, 138 | 1200×2, 138 | 1326, 1200×2, 203, 138 | 1326, 1200×3, 1053, 138 |
| plain | after | **30 sizes** (1452 … 1053 …) | **57 sizes** | **55 sizes** (incl. 79–80 B ACKs ×469) | **30 sizes** |
| pad | handshake | 1252×6 | 1252×2, 425, 51 | 1252×3, 425, 51 | 1252×5 |
| pad | after | **1252 × 333 879 only** | **1252 × 39 510 only** | **1252 × 39 514 only** | **1252 × 333 455 only** |
| env | handshake | 1252×3 | 1252×3 | 1252×4 | 1252×5 |
| env | after | **1252 × 386 070 only** | **1252 × 57 026 only** | **1252 × 57 025 only** | **1252 × 385 509 only** |

The reverse direction (PC server, phone client) gives the same picture in env mode: one size, 1 252 B, on both ends, handshake included.

**Under loss** (loopback, a test hook dropping 1 % or 5 % of outgoing datagrams on both ends after the handshake):

| Mode | 1 % loss | 5 % loss |
|---|---|---|
| plain | survives; 452 sizes | survives; 250 sizes |
| fixed MTU, GSO off, **no** `pad_to_mtu` | survives, about 1.5 Gbit/s | — |
| pad (`pad_to_mtu`) | **connection lost (TimedOut), 2 of 2 runs** | **lost, 2 of 2** |
| env | — | **survives; one size (1 252 B) on both ends**, 23 of 200 pings lost as expected |

So `pad_to_mtu` itself breaks recovery in quinn-proto 0.11.19. I did not look further into quinn's code.

**Size of the envelope.** 1 252 B per datagram:
- QUIC's own minimum for Initial datagrams is 1 200 B. The envelope must carry it plus its 2-byte length, so the size can't drop below 1 202 B.
- 1 252 B leaves room for a 1 024 B M frame plus QUIC overhead (short header, DATAGRAM frame header, 16 B AEAD tag).
- If the spec picks a different M-frame carrier, the constant can be recomputed.

**What env does not hide:** the number of datagrams and their timing (bursts, idle periods, keep-alives every 5 s in the spike). The size is constant; the volume and the rhythm are not. Hiding those would need cover traffic, which decision 5 does not ask for.

## 3. Handshake time, RTT and throughput (LAN)

**Handshake** (fresh endpoint each time, client measures connect → established):

| Direction | Runs | Median | p95 | Min |
|---|---|---|---|---|
| PC → phone server | plain / pad / env, 20 each | 337 / 440 / 21 ms | 2.1 / 5.1 / 2.0 s | 6.7 / 13.0 / 5.7 ms |
| phone client → PC server | plain / pad / env, 20 each | 28 / 16 / 10–17 ms | 94 / 130 / 89–114 ms | 5–12 ms |

When the phone is the idle, passive side, the first packets wait for its Wi-Fi power save to wake. That produces the long medians and the multi-second tails. The handshake itself costs about 1.1–1.3 ms on loopback. The spec should expect seconds-long first contact to an idle phone.

**RTT:** 1 024 B DATAGRAM echo, 200 pings, and stream echo, 100. The median is 8–10 ms in every mode and direction, p95 10–26 ms with one outlier p95 of 129 ms; quinn's own estimate agrees. Loopback: 0.2 ms.

**Throughput:** 1 024 B frames, 5 s each, three runs per mode and direction. Goodput in Mbit/s; datagram loss in brackets.

| Direction | Mode | Datagrams | Stream |
|---|---|---|---|
| PC → phone | plain | 398 (0.1 %), 474 (0.1 %), 296 (0.7 %) | 528, 439, 352 |
| PC → phone | env | 333 (0.1 %), 254 (1.3 %), 255 (1.8 %) | 392, 357, 295 |
| phone → PC | plain | 313, 400, 258 (0 %) | 315, 403, 289 |
| phone → PC | env | 256, 186, 311 (0 %) | 313, 277, 258 |

Earlier single runs agree: pad PC → phone 324 / 264, phone → PC 341 / 318. Loopback on the PC: plain 2.09 Gbit/s datagrams and 2.26 Gbit/s stream; env 1.29 and 1.33; pad 0.86 and 0.34.

The env socket here is a simple one-datagram-per-syscall tokio socket. Batching (`sendmmsg`, or a padded GSO with every segment the same size) could recover part of the loss later. It is not needed for messaging.

## 4. mDNS-SD from `adb shell`

Setup: mdns-sd 0.13.11 announcing `n<random 16 hex>._hushpeer-s6._udp.local.` with an empty TXT record and `enable_addr_auto()`, and browsing the same service.

| Test | Result |
|---|---|
| Phone announces, PC browses | Found and resolved in 0.10 s, at 10.0.0.22:4433 |
| PC announces, phone browses | Found and resolved in 0.02 s, at 10.0.0.38:4433 (reported twice; the PC answers on more than one interface) |
| Screen off (`mWakefulness=Dozing`), phone browses | Resolved in 0.06 s |
| Screen off, phone announces | Resolved by the PC in 0.06 s |

**Caveats for the spec:**
- An `adb shell` process is not an app. A real app must hold `WifiManager.MulticastLock` to receive multicast. The app shell (M3 runs `hp-cli`; the app comes later) needs a platform hook in `hp-platform`.
- adb over Wi-Fi keeps the Wi-Fi radio partly awake, so the dozing result may be better than a real untethered phone in deep doze.
- `enable_addr_auto()` announces on every interface. On the PC that includes ZeroTier (192.168.191.44) and the WSL switch (172.28.144.1), so the service is visible on those networks too. The spec should restrict announcements to the LAN interfaces the node routes on.

**Proposed fallback** (not needed in this test, but cheap): if the phone's browse sees nothing, it keeps announcing. The PC's browse finds it and the PC connects. The phone learns the PC's address from the incoming connection.

## 5. Build notes and sizes

- **Windows (MSVC):** `cargo build --release` works with no CMake installed. aws-lc-sys 0.47 uses its own cc-based builder; the `cmake` crate is compiled as a build dependency but no `cmake` binary is needed.
- **Windows with NASM removed from `PATH`:** the build still succeeds, and the binary has the identical size (4 921 856 B). The Hushpeer workspace needs NASM anyway, for SQLCipher's OpenSSL.
- **Android** (`aarch64-linux-android`, API 35, NDK r28c, cross-built in WSL): it needs the NDK clang, `llvm-ar` and `llvm-ranlib` set through `CC_`, `CXX_`, `AR_`, `RANLIB_aarch64_linux_android`, plus `ANDROID_NDK_ROOT`. No CMake or Go is installed in WSL. Build time 19 s, aws-lc-sys included.
- **Sizes** (the whole spike binary: tokio, quinn, rustls, aws-lc and mdns-sd):
  - Windows: 4.9 MB.
  - Android: 7.0 MB, or 5.1 MB stripped.

## Proposals for the spec

1. **Framing:** the env envelope, at the socket under quinn.
   - Every UDP datagram is exactly `QUIC_DATAGRAM` = 1 252 B: `len u16 ‖ QUIC packet ‖ zeros`.
   - quinn's MTU is fixed at 1 250, with MTU discovery and GSO off.
   - One M frame per QUIC DATAGRAM frame. A datagram of any other size is dropped before quinn sees it.
   - The handshake is not exempt either.
2. **Do not use** quinn's `pad_to_mtu`. It breaks under loss in quinn-proto 0.11.19 and does not pad loss probes.
3. **Identity:** a seed → PKCS#8 Ed25519 raw public key, as above. The X25519 half of the node identity pair (decision 3) does not take part in TLS.
4. **Discovery:** mDNS-SD as tested, restricted to the routed LAN interfaces, with the fallback above. An app build needs a `MulticastLock` hook in `hp-platform`.
5. **Timeouts:** expect first contact to an idle phone to take seconds. Connect timeouts must allow at least 5 s.

## Open questions

- Should the envelope size be a named constant in HLD §17 (`QUIC_DATAGRAM` = 1 252)? It is a new wire-level size.
- Datagram count and timing remain visible (§2). Accept that for M3, or add cover traffic to a later milestone?
