<p align="center">
  <img src="assets/logo.png" alt="Hushpeer logo" width="120" />
</p>

<h1 align="center">Hushpeer</h1>

<p align="center">
  <strong>Message the people you know, with no company in between.</strong><br/>
  Chats, groups, photos, voice notes and calls. No phone number, no email, no Hushpeer server.
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/app-dark.png" />
    <img src="assets/app-light.png" alt="The Hushpeer app on a computer, with sample chats: a list of chats on the left and an open group chat on the right" width="860" />
  </picture>
</p>

> **Hushpeer is still being built, so you can't install it for everyday use yet.**
> This page describes the finished app. [Where it stands today](#where-it-stands-today) shows what already works.
>
> *Current Progress:* M5 / M12

## Why you'll like it

- **We can't read your chats, because we never get them.** There is no Hushpeer server. Your messages travel between people's own devices, locked the whole way.
- **No phone number and no email.** You add someone by scanning a code, standing next to them, or sending them an invite link. Nobody can look you up, so strangers can't fill your inbox.
- **It works without internet.** At a packed concert, on a mountain or during an outage, phones close by pass your message along.
- **Your friend can be offline.** The message waits, still locked, on the devices of people they know, and arrives when they're back.
- **Locked for the long run.** Someone could copy your messages today and try to open them years from now with a quantum computer. Hushpeer's locks are designed for that too.
- **It looks like you.** Pick from 20 colour themes and 12 message styles, and write in 73 languages, including Arabic and Hebrew.

## How your message gets there

<p align="center">
  <img src="assets/how-it-works.svg" alt="A map with four lines from your phone to your friend's phone: Nearby, Private, Direct and Backup" width="100%" />
</p>

You never have to choose. Hushpeer picks the line, and it can change lines on the way.

- 🟢 **Nearby**, when you have no internet or your friend is close. Your message hops from phone to phone over Bluetooth or Wi-Fi. The first phone with internet can send it on from there.
- 🔵 **Private**, for everyday chats and photos. Your message makes three stops on other people's devices. No single stop knows both who sent it and who it's for.
- 🟠 **Direct**, for calls and big videos. Your two devices connect straight to each other, so it's fast. A call can move to this line while you're talking.
- 🔴 **Backup**, when a network blocks Hushpeer. Your message goes around the block through the Tor network.

The people whose devices help along the way can't open anything. They only ever hold a sealed packet.

## What you can do with it

- **Chat your way:** reply, react, edit, forward, delete for everyone, or let messages disappear after a while.
- **Bring everyone:** groups of up to 250 people, with admins, invite links and an announcements-only mode.
- **Share the moment:** photos and videos up to 4 GB. On a slow connection you see a preview first, and it sharpens as more arrives.
- **Say it out loud:** voice notes, voice calls and video calls, also with a small group (up to 6 people by voice, 4 by video).
- **Use all your devices:** link your phone and your computer to the same account.
- **Get back in:** move to a new phone with a code, or recover your account with 24 words or with help from friends you trust.

<p align="center">
  <img src="assets/message-styles.png" alt="Messages in styles such as Vibes, Retro, Party, Glitch and Candy, shown in a light and a dark theme" width="760" />
</p>

## Where it stands today

- **Works in our tests:** one-to-one chats over the real internet, between two homes with different providers. In five test runs, every message arrived, in order. Chats between a computer and a phone on the same Wi-Fi work too, and so does adding a phone or computer to your account there, with your old messages copied over. All of them use the post-quantum locks.
- **Works in simulation:** messages that wait with friends while you're offline, connections through stricter home routers, and getting your account and contacts back with your 24 words.
- **Ready to look at:** the app itself, with sample chats. It isn't connected to the network yet.
- **Being built now:** groups, and a better way to block people.
- **Still to come:** Bluetooth, photos and voice notes, the Private and Backup lines, calls, iPhone and Mac, getting your account back with help from friends, and an outside security check.

Hushpeer is planned for Windows, Linux, macOS, Android and iPhone.

## Good to know

<details>
<summary><strong>Does my phone carry other people's messages?</strong></summary>

Yes. The network is made of everyone's devices, so each one helps a little, and there's no switch to turn that off. Everything your phone carries is locked, and you can't read it.

It looks after your battery and your data plan: passing on messages over the internet pauses below 20% battery and while you're roaming, and stays under 300 MB a day on mobile data.
</details>

<details>
<summary><strong>What can other people still find out?</strong></summary>

- During a call or a big transfer, your contact's device can see your internet address. A setting will hide it, at the cost of some speed.
- People near you can tell that Hushpeer devices are around, but not what they're saying.
- Someone who can watch the whole internet at once may still work out who is talking to whom, especially while the network is small.
</details>

<details>
<summary><strong>What if I lose my phone?</strong></summary>

If you have another linked device, remove the lost phone from there and carry on. If not, your 24 words or the friends you chose bring back your account and your contacts, but not your old messages. If you set up neither, the account is gone. Nobody can reset it for you, and that includes us.
</details>

<details>
<summary><strong>Will it work the same on an iPhone?</strong></summary>

Almost. Apple doesn't let apps receive messages from the internet in the background without a company's server. On an iPhone, messages that came over the internet will usually appear when you open the app.
</details>

<details>
<summary><strong>Has anyone checked the security?</strong></summary>

Not yet. An independent check is planned before the first release. Until then, please don't rely on Hushpeer for anything where a leak could hurt you.
</details>

## For developers

Hushpeer is written in Rust, from the app's screens down to the network. The full design is in [`HLD.md`](HLD.md), and the current state of the work is in [`docs/HANDOFF.md`](docs/HANDOFF.md).

<details>
<summary><strong>Technology</strong></summary>

- **Cryptography:** X-Wing (X25519 + ML-KEM-768) for key exchange, with HQC added for prekeys; a Triple Ratchet for messages; Ed25519 + ML-DSA-65 signatures, with SLH-DSA added for account keys; ChaCha20-Poly1305 and XChaCha20-Poly1305 for the content.
- **Network:** our own routing and mixing on top of QUIC, the public Mainline DHT, hole punching, Arti (Tor), RaptorQ for media, Bluetooth LE and Wi-Fi Aware.
- **App:** GPUI with Material 3 Expressive components, on top of a compact message store that scrolls through histories of 100,000 messages and more.
</details>

<details>
<summary><strong>Where things are</strong></summary>

- `crates/hushpeer-core`: message store, search, text direction and saving
- `crates/hushpeer-ui`: the shared app screens
- `crates/hushpeer-desktop`, `crates/hushpeer-mobile`: the Windows, Linux, macOS, Android and iOS apps
- `crates/hp-crypto`, `hp-hqc`, `hp-wire`, `hp-identity`, `hp-session`: keys, formats, accounts and sessions
- `crates/hp-link`, `hp-net`, `hp-route`, `hp-node`, `hp-store`: connections, routing, the node and its storage
- `crates/hp-api`, `hp-cli`: the interface for the app, and a command-line client
- `crates/hp-sim`, `hp-netsim`, `hp-bench`: simulators and benchmarks
</details>

<details>
<summary><strong>Build and test</strong></summary>

```bash
# Unit tests for the core and the UI
cargo test -p hushpeer-core
cargo test -p hushpeer-ui --lib

# Build and run the desktop app
cargo run --release -p hushpeer-desktop
```

Scripts for each platform:

- **Windows:** `.\scripts\build-windows.ps1`
- **Linux:** `./scripts/build-linux.sh`
- **macOS and iOS:** `./scripts/build-apple.sh`
- **Android:** `.\scripts\build-android.ps1`
</details>
