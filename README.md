<p align="center">
  <img src="assets/logo.png" alt="Hushpeer Logo" width="132" />
</p>

<h1 align="center">Hushpeer</h1>

<p align="center">
  <strong>Private messaging that works anywhere — with no servers in the middle.</strong><br/>
  Fast, expressive 1:1 &amp; group chats, voice notes, photos, videos, and calls across Windows, Linux, macOS, Android, and iOS.
</p>

<p align="center">
  <img alt="Zero Central Servers" src="https://img.shields.io/badge/Servers-Zero%20Central%20Infrastructure-6FE3C1?style=for-the-badge&labelColor=181523" />
  <img alt="Post-Quantum" src="https://img.shields.io/badge/Encryption-Post--Quantum%20Hybrid-C8B6FF?style=for-the-badge&labelColor=181523" />
  <img alt="Hybrid Network" src="https://img.shields.io/badge/Network-Mesh%20%2B%20Mixnet%20%2B%20P2P%20%2B%20Tor-7DD3FC?style=for-the-badge&labelColor=181523" />
  <img alt="Platforms" src="https://img.shields.io/badge/Platforms-Windows%20%7C%20Linux%20%7C%20macOS%20%7C%20Android%20%7C%20iOS-F6B88E?style=for-the-badge&labelColor=181523" />
</p>

---

## Why Hushpeer?

Most messengers still depend on company-owned servers to store your account, look up your phone number, route your messages, or log who you talk to. **Hushpeer removes the middleman completely.**

- **No servers run by us** — no account servers, no central relays, no push servers, and no company database holding your social graph.
- **No phone number, email, or public directory** — you cannot be searched or spammed by strangers. Friends connect only via QR codes, nearby discovery, or private invite links.
- **Works even when the internet doesn't** — nearby devices form a local Bluetooth & Wi-Fi mesh, and friends' devices automatically act as encrypted offline mailboxes so messages still arrive when someone comes back online.
- **Built for tomorrow's privacy** — every chat, voice note, photo, video, and call is locked end-to-end with hybrid post-quantum encryption.
- **Feels like a modern everyday messenger** — fluid animations, 20 customizable color themes, voice notes with live waveforms, zoomable photos & videos, and expressive text styles across 73 languages.

---

*Current Progress:* M4c / M12

## How Hushpeer Connects (One Unified Peer Mesh)

Instead of separate modes or company-run servers, **every Hushpeer device is a peer node in one unified network**. Each hop between two devices automatically uses whichever link is available right now — and a single message can even **chain multiple link types together** on its way to your friend:

<p align="center">
  <img src="assets/hybrid-network.svg" alt="Hushpeer Unified Peer-to-Peer Mesh, Mixnet, Direct P2P, and Tor Network Illustration" width="100%" />
</p>

- **Offline Radio Mesh → Internet Bridge** — Have no signal at a concert, underground, or during an outage? Your phone passes tiny fixed-size encrypted bundles over **Bluetooth LE or Wi-Fi Aware** to any nearby Hushpeer device. As soon as a carrier walks into Wi-Fi or cellular coverage, that gateway node seamlessly bridges the sealed packet onto the internet without ever knowing who sent it or what's inside.
- **3-Hop Adaptive Onion Mixnet** — Over the internet, chats and media hop through **3 peer relay nodes** with subtle random delays (and cover traffic when plugged in on Wi-Fi) so no single relay or network observer can link who is talking to whom or when.
- **Mutual Offline Mailboxes** — Your friends' devices automatically act as mutual encrypted mailboxes for one another (zero prompts, zero servers). Even if both you and your friend are never online at the same moment, sealed messages wait safely at their mailboxes and anchors until their device comes back online or passes nearby over Bluetooth.
- **Direct Peer-to-Peer Fast Lane & Seamless Upgrades** — For live voice/video calls or large media transfers, devices discover each other via the public DHT and punch directly through NAT with encrypted **QUIC** — even upgrading seamlessly mid-call from a slower relayed or local path without dropping audio or video.
- **Automatic Tor Bridge Fallback** — Whenever a strict firewall or censored network blocks direct UDP/QUIC connections, Hushpeer automatically bridges over **built-in Tor (Arti)** right back into the mesh or directly to your friend.

---

## Everyday Features

### Chats & Groups
- **1:1 & Group Chats (up to 250 members)** with replies, emoji reactions, message editing, delete for everyone, forwarding, pinned messages, link previews, optional read receipts, live typing indicators, and per-chat disappearing timers.
- **Private Invite-Only Contacts** — Add people in person by scanning a mutual QR code, via nearby Bluetooth verification, or by sharing a **single-use** or **revocable reusable invite link** (which even works while you're offline).
- **Group Controls** — Admins can update the group name and description, share or reset invite links, add or remove members, mute members, or toggle announcement-only (read-only) mode.

### Photos, Videos & Voice Notes
- **Rich Media Sharing (up to 4 GB)** — Over slow or mesh links, photos and videos deliver a fast preview first and progressively sharpen as faster links appear.
- **Fullscreen Zoomable Media Viewer** — Open any photo or video to zoom (`100%–400%`), pan smoothly, and scrub videos to any moment using a draggable **Material 3 Expressive wavy progress bar**.
- **Voice Messages** — Record with a live microphone-reactive halftone waveform and frosted glass HUD, then listen back with an expressive draggable waveform and **`1× / 1.5× / 2×`** playback speed.

### Calls, Personalization & Multi-Device
- **Private & Group Voice / Video Calls** — Low-latency peer-to-peer calls with an expandable floating mini-bar so you can keep browsing chats while talking.
- **Expressive Design & 73 Languages** — Choose from **20 Material 3 Expressive color palettes**, smooth light/dark switching, contrast levels, a full-page Settings view, and 12 animated display text styles supporting 73 languages (including full right-to-left Arabic and Hebrew).
- **Multi-Device & Flexible Recovery** — Link multiple devices under one account and recover safely using any combination of **QR device transfer**, a **24-word recovery phrase**, or **trusted-contact social recovery**.

---

## Under the Hood (Brief Technical Overview)

Hushpeer is written in **Rust** end-to-end — both its GPU-accelerated cross-platform UI and its serverless networking & cryptography core:

- **Hybrid Post-Quantum Cryptography**: Key exchange uses **X-Wing** (X25519 + ML-KEM-768), ongoing message sessions advance with a **Triple Ratchet** (Double Ratchet + Sparse Post-Quantum Ratchet), long-lived device/account manifests use hybrid **Ed25519 + ML-DSA-65** signatures, and payloads are encrypted with **ChaCha20-Poly1305 / XChaCha20-Poly1305**.
- **Transport & Routing Stack**: Custom routing & adaptive mixing built on proven primitives (**QUIC**, public **Mainline DHT** rendezvous + NAT hole-punching, **Arti** Tor client, **RaptorQ** fountain-coded media recovery, and native BLE / Wi-Fi Aware shims). See [`HLD.md`](HLD.md) for the complete protocol design.
- **GPU-Native Multiplatform UI**: Built with **GPUI** and **Material 3 Expressive** components (`hushpeer-ui`), backed by an arena-allocated 24-byte `CompactMessage` store (`hushpeer-core`) that scrolls 100,000+ message histories smoothly at native display refresh rates (60–360 Hz+) in just a few megabytes of RAM.

<details>
<summary><strong>Workspace Layout &amp; Developer Build Commands</strong></summary>

### Key Crates
- `crates/hushpeer-core` — Low-RAM arena store, 24-byte `CompactMessage`, `O(log N)` prefix-sum virtualizer, full-text search, bidirectional text intent engine, and binary persistence.
- `crates/hushpeer-ui` — Shared Material 3 Expressive UI (adaptive rail/bar navigation, chats, media lightbox, voice recorder, calls, full-page settings, 20 themes).
- `crates/hushpeer-desktop` & `crates/hushpeer-mobile` — Native runners for Windows, Linux, macOS, Android (`arm64-v8a` Vulkan), and iOS (Metal).
- `crates/hp-crypto`, `crates/hp-wire`, `crates/hp-identity`, `crates/hp-link`, `crates/hp-net`, `crates/hp-node`, `crates/hp-api`, `crates/hp-cli` — Serverless P2P networking, post-quantum cryptography, DHT rendezvous, NAT traversal, and node runtime (see [`HLD.md`](HLD.md)).

### Quick Commands
```bash
# Run core & UI unit tests
cargo test -p hushpeer-core
cargo test -p hushpeer-ui --lib

# Build & run desktop app
cargo run --release -p hushpeer-desktop
```

Platform helper scripts:
- **Windows**: `.\scripts\build-windows.ps1`
- **Linux**: `./scripts/build-linux.sh`
- **macOS & iOS**: `./scripts/build-apple.sh`
- **Android**: `.\scripts\build-android.ps1`

</details>
