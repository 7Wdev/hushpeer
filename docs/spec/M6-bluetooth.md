# M6 spec: Bluetooth links (`hp-link-ble`, HLink)

**Status: third draft, 2026-12-30, with orch's first review (issue #1, 8205484202: §3, §7 and §13 read), by a Cloud helper from `docs/briefs/M6-bluetooth.md`. Not approved; the owner leaves the approval to orch and the Stand-in (2026-12-30), and no product code before both have given it.** Written against `main` e52497cb. orch and the Stand-in have answered the questions of §12, but for 13, which is new; the phones of 12 are the owners'. orch's answers to §13 stand there.

*How sure a statement is:* **[sim]** ran in `hp-sim`; **[calc]** worked out from constants; **[read]** read in the code or in a system's documents, not tried; **[S2]** only a real radio can tell, and the number stays open until the Bluetooth test (§11) has it. Nothing here was tried on a radio.

**Basis:** HLD §1.1 (D1, D5, D6, D17), §5.3, §7.1, §7.4, §8.2 to §8.4, §9.1, §14, §16, §17; ALGORITHMS §1 to §4, §8; M3 §2 and §5.8; M4 §14.1 and §15.15; M5a §2, §4.6, V8, V9; M4c (HLink stays X-Wing, the owner, 2026-12-09).

---

## 0. Where this differs from the HLD

Recorded in the HLD with the code, if approved.

| # | HLD | This spec | Why |
|---|---|---|---|
| B1 | §7.1: a ticket, good for 24 h, skips the KEM on reconnect; §17 `HLINK_TICKET_LIFETIME` | **No ticket.** Every link makes the whole handshake. The constant goes | A ticket lets the other end know a device again for a day, over 96 changes of identity, and it saves the post-quantum step. The step costs 7 frames, 3 584 B (§3). *Question 1* |
| B2 | §7.1: the node key is a pair, X25519 and Ed25519, made and changed together | **The radio has an X25519 key of its own,** from its own randomness, changed at its own times. The pair stays as it is for the LAN | With one pair, whoever meets a device on the Wi-Fi and by radio could tie the two together, and the LAN one is held for as long as a device is being linked (M5a V13) |
| B3 | §7.1: "one 16-bit service UUID" | **One 128-bit UUID** | A 16-bit one is assigned for 3 450 US dollars, a 128-bit one is anybody's. With our 8 bytes it takes 29 of the 31 bytes of an old-style announcement. *Question 9* |
| B4 | §7.1: the node key changes every 15 min "together with the Bluetooth address" | The app can't set the address; the system draws it. **At each change the app ends its announcement and starts a new one,** which should get a new address, and checks that it did where the system says so. The change comes at the quarter hour of the clock, for all devices at once (§5) | A change of only one of the two ties old and new together |
| B5 | §7.1: `BLAKE3-keyed(node_key, 15-min slot)[..8]` | The same, with a label, and the *public* key as the key (§4.1) | The HLD doesn't say which key. The other end has to check the value, so it must be one that it gets |
| B6 | – | **A device whose Bluetooth address is fixed doesn't use Bluetooth** (§8.3) | It would send one and the same mark all its life. *Question 6* |
| B7 | §8.2: the filter holds the tags a device listens for | It's filled up with random tags to a step: 32, 64, 128, 256, 512, 1 024, 2 000 (§7.3). On every kind of link | The number of tags is a mark |
| B8 | M4 §14.1: `Hello.uplink` is 0 on every link | **Stays 0 in M6.** The way out through a neighbour's internet is a small milestone of its own (orch, §6.3) | D1 needs it, on a LAN as well, and it isn't Bluetooth's |
| B9 | §5.3 "Nearby": a 6-digit code "over the handshake transcript" | Not in M6, or only with a commitment before the keys (§9.2). *Question 8* | Somebody between the two can try keys until both show the same digits: a million tries |
| B10 | M1a §8.3, M4 §6.4: the tags of a replaced key set stay in the filter for 4 days | Not in the one that goes over radio and LAN links; bound links need none (§7.4). *Question 2* | Somebody blocked could tell for 4 more days when the user is near |

HLD §14 gets the new rows of §7, whatever is decided.

---

## 1. Scope

**In:** HLink in `hp-link`; `hp-link-ble` with its parts for Android, Windows and Linux; frames of 512 B through `hp-node`; who is linked with whom; power; linking a device over Bluetooth; the tests of §10.

**Out:** iOS, macOS, Wi-Fi Aware (M11); media (M7); live paths and calls (M10); any screen of the app; "nearby", unless question 8 says otherwise.

**No new state in the stores, no new content type, no new net message.** So nothing is taken from the table of numbers (`docs/wire-numbers.md`) but labels.

---

## 2. The shape

```
hp-node ── LinkEvent / ManagerHandle ── hp-link: manager ─┬─ QUIC (LAN, internet)
                                                          └─ hp-link-ble: RadioManager ── BleRadio (trait, hp-platform)
                                            hp-link: hlink (pure)                          ├ Android (Kotlin + JNI)
                                                                                           ├ Windows (WinRT, GATT)
                                                                                           ├ Linux (BlueZ)
                                                                                           └ made-up radio (tests, hp-sim)
```

- `hp-link::hlink` and `hp-link-ble`'s own part are pure: `step(state, input) -> (state, outputs)`, with time and randomness from outside, and `#![forbid(unsafe_code)]`. What needs `unsafe` (JNI) is in crates of its own, one for each system.
- **For the engine a radio link is a link like any other:** `LinkEvent::Up { id, peer, link_secret, rtt_ms, metered: false, kind: LinkKind::Ble, dialed }`, `Frame`, `Down`. `peer` is the other end's X25519 radio key.

### 2.1 Frames of either size in the node

The engine writes and reads M frames by hand in 7 files (`engine.rs`, `cover.rs`, `devlink.rs`, `engine/{linking, blocked, pairing, push}.rs`), and `LinkEvent::Frame` carries a box of `FRAME_M_PLAIN` bytes. **[read]**
- `LinkEvent::Frame` and `ManagerHandle::send*` take the plaintext at the link's own size. The size of each link is kept with it, and a frame of the other size closes the link.
- What goes on every link fits: the pair frame is 137 B, the four frames of the exchange 400 B each, an S body has 491 B. Longer messages have parts already and take the link's body size.
- **Whoever asks "is it the LAN?"** (`kind == Lan`, 7 places) asks "is it local?" instead (`Lan` or `Ble`): the exchange, the pairing, the bucket on a bound link (`SetBucketed`), no word to `hp-net`. A device link's history is the one place that tells the two apart (§9.1).
- `LINK_KEEPALIVE` and `LINK_IDLE_TIMEOUT` are QUIC's. A radio link needs neither: Bluetooth's own link says within seconds that the other end is gone **[S2: how fast]**.

---

## 3. HLink

A Noise-XX exchange with X-Wing in it, as HLD §7.1 has it. **D** is the end that dialed, **A** the one that accepted. `s` is the radio key of §5, `e` a fresh X25519 key for each handshake, `x` a fresh X-Wing key pair of D's.

### 3.1 Messages

| | Bytes | Length | Frames |
|---|---|---|---|
| **1, D → A** | `ver (1) = 0x01 ‖ e_D (32) ‖ x_pub (1 216)` | 1 249 | 3 |
| **2, A → D** | `ver (1) ‖ e_A (32) ‖ ct (1 120) ‖ seal(k1, s_A) (48) ‖ seal(k2, "") (16)` | 1 217 | 3 |
| **3, D → A** | `ver (1) ‖ seal(k3, s_D) (48) ‖ seal(k4, "") (16)` | 65 | 1 |

Each message is filled with zeros to whole frames of 512 B, and a filling that isn't zero is refused. So a link begins with 3, 3 and 1 frames, and everything on the air has one size from the first byte on. 3 584 B in all; the HLD counted 1 248 B for message 1.

### 3.2 Keys

`H` is BLAKE3, `kdf` is HKDF-SHA-256 as `hp_crypto::kdf_salted(label, salt, ikm, info)`, 32 B out. `seal(k, p)` is ChaCha20-Poly1305 with a zero nonce, each key used once, and the current `h` as associated data.

```
h0 = H("hushpeer/v1/hlink/name")                    c0 = h0
h1 = H(h0 ‖ message 1)
h2 = H(h1 ‖ message 2 up to and with ct)
c1 = kdf(HLINK_CHAIN, c0, X25519(e_D, e_A))
c2 = kdf(HLINK_CHAIN, c1, XWing(ct))                k1 = kdf(HLINK_SEAL, c2, "", 0x01)     s_A sealed with ad h2
h3 = H(h2 ‖ sealed s_A)
c3 = kdf(HLINK_CHAIN, c2, X25519(e_D, s_A))         k2 = kdf(HLINK_SEAL, c3, "", 0x02)     ad h3
h4 = H(h3 ‖ that tag)                               k3 = kdf(HLINK_SEAL, c3, "", 0x03)     s_D sealed with ad H(h4 ‖ ver)
h5 = H(h4 ‖ ver ‖ sealed s_D)
c4 = kdf(HLINK_CHAIN, c3, X25519(s_D, e_A))         k4 = kdf(HLINK_SEAL, c4, "", 0x04)     ad h5
h6 = H(h5 ‖ that tag)
frame key D → A = kdf(HLINK_SPLIT, c4, "", 0x01 ‖ h6)
frame key A → D = kdf(HLINK_SPLIT, c4, "", 0x02 ‖ h6)
link_secret     = kdf(HLINK_SPLIT, c4, "", 0x03 ‖ h6)      (32 B, for the router and the bindings, as the TLS exporter's)
```

Then every frame is `CounterAead` over 496 B of plaintext, counter from 0 in each direction, as on QUIC links. All `e`, `x`, `c` and `k` are wiped at the end.

### 3.3 Checks

- **An `x_pub` or `ct` that isn't well-formed** is refused before anything else is worked out.
- An X25519 result of all zeros, an unknown `ver`, a filling that isn't zero, a seal that doesn't open: the link closes, and nothing is said about why.
- **D knows whom it dialed:** `s_A` must give the 8 bytes of the announcement that it answered (§4.1), for the current or the previous quarter hour. Otherwise it closes.
- **A knows what D would announce,** and so finds a second link to the same device (§6.2).
- The whole handshake has `HLINK_TIMEOUT` = 5 s. A does nothing for a connection before message 1 is there whole.

### 3.4 What it gives, and what not

- Content of a link stays shut as long as X25519 **or** ML-KEM-768 holds, also for somebody who records today and has a quantum computer later. Forward secret with every link.
- `s` is only sent sealed after both, so a listener never sees either key.
- **Whose device it is,** HLink doesn't say, and mustn't. A device in the middle can make a handshake with each side. What belongs to a contact is proven in the session, by a value made from `link_secret` (M4 §15.15, M5a §4.6), and that fits only if the two ends share one link.
- *Checked against a quantum computer that is there today:* it could pose as a radio key during its quarter hour. That brings nothing which a device in the middle doesn't have anyway.
- **It doesn't prove that somebody is near.** Two devices of an attacker can pass the bytes on, from one town to another.

**Tests:** vectors for one whole handshake from fixed seeds; a second program from this text alone; a fuzz target on each message; each byte flipped once; an `x_pub` and a `ct` that aren't well-formed; the messages of two handshakes mixed, and message 2 of one put into another with the same `e_D` (orch).

---

## 4. On the air

### 4.1 The announcement

Connectable, old style (31 bytes), no scan response, no name, no strength, nothing else:

| Bytes | |
|---|---|
| `02 01 06` | flags: general, no classic Bluetooth |
| `19 21 ‖ UUID (16) ‖ D (8)` | service data, 128-bit |

`D = BLAKE3-keyed(s_pub, "hushpeer/v1/ble/adv" ‖ u64_be(slot))[..8]`, `slot = unix time / 900`. Whoever has never been linked with the device can't tie `D` to `s_pub`, and `s_pub` lives for one slot.

- *Android:* `AdvertisingSet`, with the service data; the scan filter takes the same UUID's service data, which a scan with the screen off needs.
- *Windows:* only `GattServiceProvider` with `ServiceData` (1903 and later) does it; the plain publisher refuses service data **[read]**. Whether it all fits, and what else Windows adds: **[S2]**. It adds the PC's name if the service is set "discoverable" (Microsoft's documentation, found by the S2 helper), so that stays off.
- *iOS (M11)* finds a service in the background only if its UUID is in the list of services. That list can go into the scan response later without a change here.

### 4.2 The bearer

A device offers one GATT service with that UUID:

| Characteristic | | |
|---|---|---|
| `INFO` | read | `ver (1) = 0x01 ‖ flags (1) ‖ psm (2, BE)`. Flag bit 0: L2CAP is offered, on `psm`; without it `psm` is 0. Other bits are refused |
| `IN` | write without response | D's bytes to A |
| `OUT` | notify | A's bytes to D |
| `CREDIT` | write without response, notify | `u16 BE`: how many frames this end has taken in all, modulo 65 536 |

1. D connects, asks for an MTU of 517 and reads `INFO`.
2. **L2CAP,** if both can (Android 10 and later, Linux): an *insecure* channel on `psm`, since a secure one would ask the user to pair. Frames follow each other, 512 B each. The channel's own credits hold the sender back.
3. **GATT,** otherwise and always with Windows: a frame is cut into pieces of `min(MTU − 3, 512)` bytes, in order, with nothing added. At an MTU of 515 and more a frame is one piece. Below `BLE_MTU_MIN` = 185 the link closes.
   - A lost piece shifts all that follows, the next seal doesn't open, and the link closes. So nothing is ever taken wrongly, and it costs a new link. **[S2: how often]**
   - At most `BLE_CREDITS` = 8 frames are on their way without a `CREDIT`; it's sent after every 4.
- **`psm` changes with the identity** (the listening socket is opened anew), and it isn't in the announcement. *If the spike shows that phones may read it there,* it goes in as one byte more (30 of 31 bytes; an LE `psm` is 0x80 to 0xFF), and saves the reading of `INFO` (orch). It must then change at the same moment as `D`, or it's a mark.
- **Never pairing, never bonding.** No characteristic asks for encryption, and a request to pair is refused: a bond carries the device's fixed identity. What HLink gives is stronger than what Bluetooth would add.

---

## 5. Identity and its change

- At each full quarter hour by the device's clock (`NODE_KEY_ROTATION_RADIO`, 15 min, as in HLD §17): a new `s`, a new announcement, a new listening socket.
- **All devices change at the same moment.** If each had its own quarter hour, a listener would see one announcement end and one begin, and know that they belong together. With one moment for all, `n` end and `n` begin. Beyond that, a device that keeps its own rhythm can be known by the rhythm itself.
- The order: stop announcing; wait a random 0 to `RADIO_QUIET` (10 s); announce anew. The app checks the new address against the old one where the system tells it, and with the same address it stays silent until the next change.
- **Links of the old identity end too,** each at a random moment within `RADIO_OVERLAP` = 60 s of the change, once nothing is waiting on them. Whoever kept one would know for hours that the same device is still there. [sim]: closing all links every 15 min costs nothing that shows (4 links, 10 s, with and without it: 99.2 and 99.5 %, 99.8 and 99.8, 99.8 and 99.8).
- Nothing about it is stored, and a restart makes a new one.
- **One exception, as on the LAN** (M5a V13): while this device shows a code for linking or is being linked over Bluetooth, the identity stays until that is over, and then changes at once (§9.1).

*What this can't do* is in §7: a lone device in an empty street is the same one before and after, whatever it's called.

---

## 6. Who is linked with whom

### 6.1 Rules

`RadioManager` is pure. Inputs: an announcement seen, a connection up or down, a frame, the tick, the power state. Outputs: announce, scan, dial, close, send.

1. **Everybody announces and looks.** Of two that see each other, the one with the lower `D` dials. The other one dials if nothing has come after `RADIO_DIAL_WAIT` = 3 s and a random 0 to 3 s, since one side may not hear the other.
2. **At most `RADIO_LINKS_MAX` = 4 links,** at most 3 of them accepted, so that a stranger who fills the places can't keep this device from dialing. [sim]: 2 to 7 give the same (§6.4). How many a real phone holds beside a watch and headphones: **[S2]**.
3. **If all places are taken and somebody waits,** the link that is up longest goes, once it's `RADIO_HOLD` = 60 s old. The next is whoever was visited longest ago, and among those never visited a drawn one. "Visited" is kept by `D`, for its slot only.
4. **Whether the other one is a contact never counts** for whom to dial, how long to stay or whom to drop. Otherwise a listener could read from two devices that keep together who knows whom. *Question 10.* What the user says goes at once over the links that are there, as everywhere.
5. **A dial has 5 s to connect.** A failed `D` waits 10 s, then 20, then 40. At most 2 dials at a time, drawn from all that are waiting, so that somebody who announces a hundred made-up devices takes time from us, and not all of it. The real ones among them dial us as well.
6. One who accepted a link has to say message 1 within `HLINK_TIMEOUT`, or it's closed. One address gets at most 4 connections a minute.

### 6.2 Two links to one device

After the handshake both know both values of `D`. If two links to the same `s` are up, the one dialed by the lower `D` stays. With somebody whom this device has on the LAN as well, two links stay: neither side can know that it's the same stranger, and it mustn't be told. For a contact both get bound, and whatever goes to it takes the LAN one first (the router's "bound link" choice, by `rtt_ms`).

### 6.3 `uplink`, not in M6

*orch, 2026-12-30: a small milestone of its own, by the device's own anchor.* What it has to do, so that it isn't lost:
- A device with internet sets `Hello.uplink` on radio and LAN links, and `metered` when its internet is metered, both by D1 and ALGORITHMS §8. `battery` stays at its fixed 3: "best battery class" as a tie-break isn't worth a mark.
- **The other half is missing [read]:** a bundle that comes by case G is kept, but we found no place where `hp-node` then passes it on to the internet. It goes by the device's own anchor, with train 5's "take it there": the neighbour's phone then shows its address to nobody who announces a tag. It costs the carrier's data, under the caps of HLD §7.4.

*Until then* a phone without internet reaches over Bluetooth only whom other phones carry its messages to.

### 6.4 What the simulator says

`hp-sim a1`, 200 devices, 12 h, 400 messages to people in other parts of town, nobody online, 50 kB/s for each device. New: `--radio links,delay,hold,rotate` lays the limits of a radio over the meetings. "Delay" is the time from in range to linked, in steps of 10 s. Links closed every 15 min, held 60 s if somebody waits.

| Limits (links, delay) | Time in range that is linked | Delivered, seeds 1 / 2 / 3 | Median, min |
|---|---|---|---|
| none | 100 % | 100 / 100 / 100 % | 96 / 68 / 69 |
| 4, 10 s | 87 % | 99.2 / 99.8 / 99.8 % | 100 / 70 / 71 |
| 7, 10 s, and any number | 87 % | the same as with 4 | the same |
| 3, 10 s | 86 % | 99.2 / 99.8 / 99.8 % | 100 / 70 / 73 |
| 2, 10 s | 81 % | 99.2 / 99.8 / 99.8 % | 101 / 71 / 73 |
| 4, 20 s | 76 % | 99.0 / 99.5 / 99.5 % | 112 / 78 / 77 |
| 4, 30 s | 65 % | **96.8** / 98.8 / 99.5 % | 132 / 94 / 84 |
| 4, 60 s | 47 % | **66 / 79 / 87 %** | 235 / 165 / 161 |

- **The gate (97 %) holds up to 20 s.** At 30 s one seed of three misses it, at 60 s all do. So a link within 20 s is what the radio has to give, and 10 s is what we aim at.
- **2 links are enough here,** as a device has 0.5 to 0.6 others in range on average, 7 at most. With four times the people (800 in the same town, 1.8 in range on average, 14 at most) the share of time linked is 74 % with 3 links, 81 % with 4 and 87 % with 7. So 4 links there are like 2 here. *What arrives in that crowd wasn't run to the end.*
- **A meeting carries** 24 to 30 KB on average, 80 to 97 KB at the 95th percentile, both ways. At 50 kB/s that's 2 s, at 10 kB/s it would be 10 s. **[S2: what GATT with Windows gives]**
- *Not in the model:* lost frames, connections that fail, walls, two radios in each other's way.

---

## 7. What somebody nearby can see

The honest list. "Closed" means by this spec.

### 7.1 Whoever listens

| Sees | How far it goes | |
|---|---|---|
| That Hushpeer devices are here, and about how many | The UUID is the same for all, so any phone can look for it. HLD §14 says so already | **stays** |
| Address and `D` | One device for up to 15 min, with the signal's strength and direction | **stays**; that is the slot |
| Old and new after a change | With several devices about, only by strength, place or the radio's own sound. **A device alone in range is the same one, plainly** | partly closed by one moment for all |
| Which address is connected with which, and how many frames go each way, when | Not whether they know each other (§6.1, rule 4; the exchange's four frames go on every link) | partly |
| **Who wrote something** | If a frame leaves a device and nothing came in for a while, it wrote it. Relayed bundles wait 0.2 to 2 s, own ones don't, and there is no dummy traffic on radio (D6). HLD §9.1 says that this can't be told; for somebody who hears *all* of a device's frames, it can | **stays**; HLD §9.1 needs the sentence |
| The model of the chip | Bluetooth tells its maker and version when it connects | stays, not ours |
| Contents, tags, names, lengths | Nothing: 512 B each, sealed | closed |

### 7.2 Whoever connects

Anybody can: a changed app, or a small device in a doorway.

| Learns | How long | |
|---|---|---|
| **The phone's name.** Android gives it to any connected device without pairing (AOSP `gap_ble.cc`, an older version, by reading). It's the phone's own, often with the owner's first name, and no change of ours touches it | for good | **not closed.** An app can't switch it off, and changing the name changes it for the user's car and headphones too. *Question 4.* **[S2: which versions, and Windows and Linux]** |
| **That it's the same phone, by the filter,** within one clock hour | 1 h | stays; HLD §8.2 |
| **The same by the number of its tags,** also over the hour | days | closed by B7 |
| **The same by a packet made for it.** A stranger hands a phone one bundle with a tag of their own. Whichever of their devices meets that phone later has the tag in its filter, and gets the bundle handed over. Price: one stamp, 0.3 s | until it expires, 72 h | **not closed,** and it can't be while phones carry for strangers. It works on a LAN today. *Question 3* |
| `uplink`, `metered`, full or paused | while it's so | stays; three bits |
| Whether a certain contact of the attacker's is here (next table) | | |

### 7.3 The filter in steps (B7)

`rebuild_interest` adds random tags until their number is 32, 64, 128, 256, 512, 1 024 or `LISTEN_TAGS_MAX`. They're drawn once an hour with the salt and are the same on all links. 32 tags set 128 of 32 768 bits, 150 B or so on the wire; a foreign tag fits by accident in one case in a million at 256 tags, and far less often below that [calc]. A device without contacts looks like one with a few. It doesn't touch the radio, so it can go to `main` on its own.

### 7.4 A contact, and somebody who was one

**Whoever has the user as a contact can tell when they're near.** A contact can work out the user's device tags, and the filter that every neighbour gets says whether they're in it. It's how a message finds its way, so it can't be taken out. With radio it's no longer "on the same Wi-Fi" but "within some 30 m, anywhere", and a contact who leaves small devices in several places sees where the user goes. HLD §14's row "a contact" doesn't say it. *Question 2.*

**A contact can also tell when one of the user's mailboxes is near,** by its mailbox tags (M5a §5.5 says so for every link). That's a friend of the user's, somewhere else.

**After a block (form A; the Stand-in, 8219597625).** The new key set gives new tags, but the old ones are listened on for `AKS_OLD_LISTEN`, 4 days, and the blocked person knows them. So:
1. **The tags of a replaced set are in no filter that goes over a radio or LAN link,** from the step on that replaces it. That goes for every replaced `tag_key`, also after a device was revoked: a thief has the set as well.
2. **A neighbour whose link is bound to one of the user's devices needs no filter for it.** It holds the set, the old or the new one, and works out that device's tags itself: they count for case D on that link as if they stood in the filter. No new message. They never go into `R1` or the heard sketch: from those the blocked person could read that the user stands one phone further.
3. **What comes all the same is taken as ever:** a stranger who sprays a copy, or a mailbox. The device knows its old tags. A bundle that its session doesn't open is carried on like any other, so a made one tells nothing.
4. The anchors on the internet keep the old tags for the 4 days, as today.

*What's left:*
- The blocked person sees the tags go. The notice tells them of the block anyway (M5c, 5 to 25 minutes).
- With a second block within the hour, the key change waits for `KEY_ROTATION_BATCH`, and with it this.
- They can carry another contact's real message under an old tag to a phone and watch whether it is acknowledged there first. One try for each such message, for as long as other contacts write under the old set.

**What it costs [sim].** `hp-sim` A1, nobody online, 4 links, 10 s to connect, seeds 1 to 3, 400 messages each. All devices have changed their set at the start, so every message goes under an old tag until its writer has the new one. Then what has no ack goes again under the new tag (M1b §6.7, built).

| Until the contacts have the new keys | There before the new keys came: B → A | Median: B → A | There within 4 h: B → A |
|---|---|---|---|
| 1 h | 14 → 8 % | 73 → 88 min | 95 → 93 % |
| 4 h | 61 → 49 % | 77 → 106 min | 95 → 90 % |
| 24 h | 93 → 84 % | 80 → 119 min | 93 → 82 % |
| **until the notice comes,** phone to phone (half after 1 h 34 min, 90 % after 3 h 56 min) | 36 → 23 % | **87 → 113 min** | 93 → 88 % |

*A: the old tags go at once. B: after 4 days, as today.*

- **Nothing is lost by A.** When the runs ended, 7 h or more after the keys came, 11 of 4 162 messages weren't there yet with A, and 7 with B. They're under way, and live for 72 h.
- The slowest tenth takes longest: with 24 h, 6 h 8 min in place of 3 h 34 min.
- *Not in the model:* the mailboxes' own keys change with a block as well, and here they stay.

**The user's lasting invite link says the same as a contact's keys, and to more people [read].** `refresh_extra_tags` puts the tags of all open invites into the filter, and only a relay keeps them for its anchors (`set_private_tags`). So whoever has the link sees its owner nearby: anybody, if it's on a web page, and somebody blocked for as long as the link lives. It's so on a LAN today. *Question 13:* the tag of a link that serves more than one person goes into the filter of radio and LAN links only while the app shows that link, and 10 minutes after. A link for one person keeps its tag, but goes with a block of that person.

A stranger can't tell whether two devices know each other: the exchange and the pair frames are the same on every link.

### 7.5 Whoever wants to disturb

- A jammer stops all radio. Not ours to prevent.
- **Made-up announcements** cost us dials (rule 5), and **connections that say nothing** cost places (rules 2 and 6). Together they can keep a device busy as long as they're near. Messages wait; nothing is lost, and nothing is given away.
- A flood of bundles: the bucket (64, then 2 a second on a radio link) and postage, as on every link.
- **The Bluetooth of the system itself.** Holes there are open to whoever is near, with or without us. But a phone that announces and accepts all day offers more to try at than one that doesn't.

---

## 8. Android, Windows, Linux

### 8.1 Android

- **A service in the foreground** of type `connectedDevice`, with its lasting notification. Android documents no time limit for this type **[read]**. It needs `FOREGROUND_SERVICE_CONNECTED_DEVICE` and one Bluetooth permission granted, and from Android 12 on it can't be started from the background: after a restart of the phone the user has to have opened the app, or the start-up exception has to hold **[S2]**.
- **Permissions:** Android 12 and later: `BLUETOOTH_SCAN` (with `neverForLocation`), `_ADVERTISE`, `_CONNECT`; the user sees one question, "nearby devices". Android filters "some beacons" out for `neverForLocation`; whether ours is among them: **[S2]**. **Android 8 to 11 asks for the location,** and for 10 and 11 in a service also "all the time". *Question 7.*
- **Scanning:** with a filter, or it stops with the screen off. A scan of more than 30 min is slowed down, and more than 5 starts in 30 s are refused (AOSP's defaults) **[read]**, so the app starts it anew at each quarter hour, which it does anyway.
- **L2CAP from Android 10 on,** GATT before.
- Some makers stop apps in the background whatever Android says (HLD §18, risk 2). **[S2]** on what we have, and the rest stays unknown.

### 8.2 Windows

GATT alone. Announcing by `GattServiceProvider`, looking by the advertisement watcher. **Which address Windows announces with, and whether a new start draws a new one, we didn't find written anywhere [S2].** If it's a fixed one, B6 applies, and then a PC can't take part until there is another way. *That would touch HLD §16's "phone ↔ desktop", so it's the first thing to measure on Windows.*

### 8.3 Linux

BlueZ through `bluer`. **Private addresses are off by default** (`main.conf`, `Privacy = off`) **[read]**. The app asks BlueZ what is set. With "off" it neither announces nor dials, since the address is in a dial too, and it says so once, with the line to change. It doesn't change the system's settings itself.

### 8.4 Power

HLD §7.4 says what a phone does for others at each level, and that stays. This is what the radio does. Times and shares are proposals; **[S2] measures what each costs.**

| State | Announces | Looks | Links |
|---|---|---|---|
| The app is open, or it's charging | every 250 ms | always | 4 |
| Background, battery ≥ 20 % | every 1 s | as much as it takes for a link within 10 s | 4 |
| Paused (< 20 %, battery saver, too hot) | every 1 s | Android's "low power" share | 2, own traffic alone |
| Bluetooth is off on the phone | – | – | The app says once what that means. It never switches it on |

- **The two pull against each other:** §6.4 wants a link within 10 to 20 s, and Android's thrifty way of looking listens for about a tenth of the time. One side with its ear open is enough, since the one that announces loses little by it. If the phone lies still and nobody new has come for 10 min, the share may go down.
- **The budget, a target until a phone has shown it:** at most 5 % of the battery in 24 h alone, 10 % among others, screen off. *Question 5.* Whether both can be had: **[S2]**. If they can't, the owner chooses between battery and delivery, with the numbers.

---

## 9. Two uses beside messages

### 9.1 Linking a new device

As in M5a §2, with a radio link in place of the LAN link and no new cryptography: the device-link handshake runs inside HLink, as it runs inside TLS today, and it alone proves the code.
- `LinkCode` gets `ver = 0x02` and one more kind of hint, `0x08 ‖ D (8)`, at most one, after the addresses. The new device tries the LAN first and Bluetooth beside it after 3 s.
- **Never the history** (the owner, V9): over a radio link E sends `HistoryEnd(0)`, whatever was chosen, and the user of E is told before that the history needs the same Wi-Fi.
- **How long it takes [calc]:** a contact with two devices has 33.5 KB of keys. 100 contacts are 3.4 MB: 67 s at 50 kB/s, 5.6 min at 10 kB/s. 1 250 contacts are 42 MB: 14 min and 70 min. So the app shows what's left, and advises Wi-Fi above some 200 contacts.
- The identity is held for as long as that (§5).

### 9.2 "Nearby", if it's wanted

Two phones, no code scanned, both show 6 digits. As HLD §5.3 has it, somebody in the middle makes a handshake with each and tries keys until both show the same: a million tries, a minute or two of work. **It needs a commitment first:** each side sends a hash of its part, and only when both hashes are there, the parts. Then there is one try, one in a million. And the phones must show each other only when both users have opened that screen. *A page of its own, written after M5c: blocking counts by which way somebody came in.*

---

## 10. Tests

### 10.1 Without radios

| # | What | Target |
|---|---|---|
| T1 | HLink: vectors, a second program from §3 alone, fuzzing 10 min for each message, each byte flipped | equal; no crash; never a link |
| T2 | `hp-link-ble` on a made-up radio: pieces lost, late or cut short, MTU 185 to 517, connections that hang, both dial at once | no wrong frame ever; a link again within the times of §6 |
| T3 | A1 with the delays, rates and failures that S2 measured, 3 seeds, 0 %, 10 % and 30 % online | the gates of ALGORITHMS §16 |
| T4 | **A listener:** it gets everything that is on the air (addresses, `D`, connections, times, strength left out), 10 devices in one room over 4 changes, and has to say who is who | no better than guessing |
| T5 | **A changed app,** connected before and after a change, over the hour, with everything that its links gave it but bundles | the same, but for `uplink`, `metered`, paused |
| T5b | **Somebody blocked,** with everything that they had, beside the user's phone from the block on: filters, `R1`, sketches, summaries, a bundle under an old tag, and a contact of the user's standing between the two | nothing tells the phone from a stranger's from the key change on, but for what §7.4 names |
| T5c | A message under an old tag: from a contact on a bound link; by a stranger's spray; from a contact who gets the new set later | arrives each time, once |
| T6 | The same with a bundle of its own | it does know the device again. The test shows how long, so that §7.2 stays true |
| T7 | Contact, stranger, own device: who is dialed, how long links stay, the frames in the first 10 s | no difference |
| T8 | *With the milestone of §6.3:* a phone without internet beside one with: a message to somebody far away and the answer | arrives; the helper's address isn't shown to whoever announces the tag |
| T9 | Two engines over the made-up radio: first contact, 100 messages each way, a long message, typing, a linked device without history | all of M3's and M5a's checks that apply |
| T10 | Fifty announcements and connections of a disturber | real neighbours still get a link; no crash; nothing grows without a limit |

### 10.2 On real devices

Wi-Fi off everywhere, mobile data off where it says so. Each change to a device goes into `docs/handoff/cleanup.md`.

| # | What | Target |
|---|---|---|
| R1 | Phone ↔ phone, new accounts, QR, 100 messages each way | each once, in order |
| R2 | Phone ↔ Windows PC, the same | the same |
| R3 | **A line of three,** the middle one a stranger, no internet. A and B are told by a test switch not to hear each other, or stand far enough apart; the report says which | 20 of 20 arrive, 95 % within 60 s once the middle one is linked with both |
| R4 | **Background:** both screens off for an hour, then a message | it arrives; from in range to linked ≤ 10 s for half, ≤ 20 s for 95 %, 30 meetings |
| R5 | Android's doze (a night on a table, not charging), then a message | it arrives within 5 min |
| R6 | Battery, screen off, 8 h: alone; with 3 others | ≤ 5 % and ≤ 10 % in 24 h |
| R7 | Each row of HLD §7.4 with the phone's real state | as in §8.4 |
| R8 | **A listener's dump** over an hour with 4 changes: addresses, `D`, lengths | no address and no `D` outlives a change; only one length after the connection is set up |
| R9 | A phone of 2018 or later with Android 8 to 10, by GATT | R1; the times are reported |
| R10 | Headphones and a watch in use beside it | no breaks in the sound; links still come up |

**Which devices:** the reports name a Galaxy S24 Ultra beside the Stand-in's PC and a Galaxy S25 Ultra beside orch's, so the two phones aren't in one place. **R1 and R3 need two Android phones beside one PC,** R9 one of 2018 or so. *Question 12.* What can't be tested is reported as such.

---

## 11. What the Bluetooth test (S2) has to measure

In the order of what hangs on it. Phone models and Android versions beside every number.

| # | Number | What it decides |
|---|---|---|
| M1 | **From in range to a link that carries bytes,** both roles: screen on, off for 1 min, off for an hour; for each way of scanning. 30 times each, p50 and p95 | §6.4, the whole of §8.4; whether M6 works in a pocket |
| M2 | **What an unpaired device reads:** the device name, other services | question 4 |
| M3 | **The address:** does a new announcement get a new one, on Android, Windows, Linux? Does the address in a dial change too? Any moment with the new `D` and the old address? | B4, B6; whether PCs can take part |
| M4 | **Bytes a second,** each way and both ways at once: L2CAP between phones, GATT between phones, GATT with Windows; screen on and off; 1 link and 4 | the rate in `hp-sim`; §9.1; §6.4 |
| M5 | **How many links hold** at once, with headphones on | `RADIO_LINKS_MAX` |
| M6 | **Battery:** announcing alone; with each way of scanning; one idle link; four | §8.4, question 5 |
| M7 | Time until a lost link is noticed, and to connect again | §2.1, `RADIO_DIAL_WAIT` |
| M8 | GATT: does "write without response" or a notification ever get lost? With how many on their way? The MTU that comes out | §4.2, `BLE_CREDITS` |
| M9 | Does 128-bit service data show up on all three, in the background, with `neverForLocation`? What else does each system add to the announcement? | §4.1, B3 |
| M10 | Does the service live through a night and a restart? | §8.1, R5 |

**The program is there** (`spikes/ble/` on `claude/m6-ble-spike`, 48a553e8, not yet run on a radio), for the PC and for Android 12 and later. By its README it covers M2, M3, M4, M7, M8 and most of M1 and M9. What it leaves:
- **M1 the other way round:** its step 4 has the PC look and a phone with a dark screen announce. The harder half is the phone that *looks* with its screen off. The app can do it (`cycle` on the phone, `serve` on the PC); it only isn't among the steps.
- **M5** beyond two links, **M6** (battery) and **M10** (a night, a restart). They can wait until the first numbers are here.

---

## 12. Questions for an owner

Each with what we'd pick and why. **The owner leaves them to orch and the Stand-in (2026-12-30).** 12 is about who has a phone to lend, so it stays with the owners. The approval of the whole spec is orch's and the Stand-in's as well; what they want to know from the owner they ask.

**The answers** (orch, 8217466793 and 8219626856; the Stand-in, 8219597625):

| | |
|---|---|
| 1, 3, 6, 8, 9, 10 | our pick, on orch's word |
| 4, the phone's name | our pick, both; once the test shows which phones do it |
| 5, battery | our pick, both, as **targets** until a phone has shown them |
| 7, Android 8 to 11 | our pick, both |
| 11, `jni` | yes, both; it's in `Cargo.lock` through other packages. The owners see it with the whole spec |
| **2, a contact nearby** | **changed: not for somebody who is blocked** (§7.4). Form A, with what it costs; B is written down beside it |
| 12, the phones | the owners |
| 13, the link | open: orch and the Stand-in |

1. **When two phones meet again within a day, may they take a shortcut?** The design has one. It would let any stranger's phone know yours again for 24 hours, and it leaves out the post-quantum step. **Our pick: no shortcut.** The full greeting takes about a tenth of a second at the speed the design counts with.
2. **Every contact of yours can notice when you're within some 30 m of them, also of a small device that they've left somewhere.** It follows from how messages find their way. The other way is to have no Bluetooth. **For a contact, both agents and we would accept it, and say it in the app** where a contact is added. **For somebody you have blocked there are two ways:**
   - **A, over at once.** Until your other contacts have your new keys, a message to you no longer comes by a stranger's phone that happens to know you're there. *Nothing is lost by it.* In the simulator, with no internet at all, a message takes about 2 hours in place of 1½ in the middle, until the new keys are there. With internet nothing changes. **orch, the Stand-in and we would take this one.**
   - **B, over after up to 4 days,** as it is on a Wi-Fi today. No message comes later for it.
3. **A stranger who prepares for it can know your phone again for up to 3 days,** by a packet that they hand it to carry. Three days is how long phones carry strangers' messages. One day would shorten both. **Our pick: stay at three,** since a message to somebody who is offline over the weekend needs them.
4. **Your phone tells its Bluetooth name to whoever connects,** "Anna's S24" for example. We can't switch that off. **Our pick: the app shows the name once** when Bluetooth is set up, says what it means and where to change it. It changes nothing itself. *First the test shows which phones do it.*
5. **How much battery may it take?** **Our pick: 5 % in a day when nobody is near, 10 % among others.** Whether that's enough for fast links, the test shows.
6. **A PC whose Bluetooth address never changes** (Linux as it's delivered; Windows we don't know yet) could be followed for good. **Our pick: such a PC stays off Bluetooth** until its owner changes the setting, and the app says how.
7. **Android 8 to 11 wants the permission for your location before an app may use Bluetooth like this,** partly "all the time", though we never ask where you are. **Our pick: offer it there, explained and never by itself;** without it these phones work over the internet and Wi-Fi as today. From Android 12 on it's only "nearby devices".
8. **Adding somebody next to you without a QR code, by comparing 6 digits:** in M6, or later? **Our pick: later,** after blocking is built, since it needs a safer method than the one written down, and blocking has to know that way in. The QR code does the same meanwhile.
9. **The number by which our devices find each other:** a long one for free, or a short one for 3 450 dollars? **Our pick: the long one.** It fits.
10. **In a crowd each phone talks to 4 others at a time. Should friends go first?** Then your message to a friend beside you is faster, but whoever listens sees who keeps to whom. **Our pick: no difference,** at the price of a wait of a minute or more when many are around.
11. **The new numbers of §14 and the package `jni`** for Android. **Our pick: yes to the package;** the numbers when the test has filled them in.
12. **Do you have a second Android phone, and perhaps an old one?** The goal of M6 names "phone and phone", and a line of three devices. One phone and one PC can't show either. **Our pick: borrow one for a day** when the program is ready; a phone from 2018 or 2019 would cover the old ones as well.
13. **Whoever has your lasting invite link can notice you nearby, too,** also somebody you've blocked, and any stranger if the link is public (§7.4). **Our pick: the link shows over Wi-Fi and Bluetooth only while you have it open on the screen.** Whoever got it in a message uses it over the internet, as today. Without internet they have to stand beside you while you show it. *New; orch and the Stand-in haven't seen it yet.*

---

## 13. For orch: asked, and answered (8205484202)

| | Asked | orch |
|---|---|---|
| 1 | HLink's key schedule (§3.2): `s` under the key after X-Wing, an empty seal after `es` and `se`, the split over `h6` | **Right,** by reading. Two tests more (§3.4) |
| 2 | Two links to one stranger stay (§6.2) | Let them stand |
| 3 | The filter in steps (B7) | **Harmless.** Can go to `main` on its own, after train 5 |
| 4 | The packet made for one phone (§7.2) | No way round it while phones carry for strangers. Question 3 of §12 |
| 5 | `uplink` and its missing half (§6.3) | By the own anchor, a small milestone of its own |
| 6 | A bound radio link keeps its bucket: a contact with two devices (some 90 pieces) takes 64 at once and the rest in 14 s | Keep it |
| 7 | Does `meet(c)` (M5a V8) count radio links and LAN links? | Both |
| 8 | A listener that hears everything can tell a device's own first sending from relaying (§7.1). Should own bundles wait on radio? | **No:** the owner wants no delays before the mixnet. HLD §9.1 gets the sentence |

orch hasn't read the rest yet (§4, §5, §6.1, §8 to §11).

---

## 14. New constants

None changes one of HLD §17's, but `HLINK_TICKET_LIFETIME`, which goes (B1). All provisional until S2.

| Name | Value | Where from |
|---|---|---|
| `RADIO_LINKS_MAX` / accepted | 4 / 3 | [sim]: 2 to 7 alike; [S2] M5 |
| `RADIO_HOLD` | 60 s | a meeting's bytes, with room; the simulator's runs used it |
| `RADIO_DIAL_WAIT` | 3 s | as `LINK_DIAL_BACKOFF` |
| `RADIO_QUIET` / `RADIO_OVERLAP` | 10 s / 60 s | §5 |
| `HLINK_TIMEOUT` | 5 s | 7 frames, even at 2 kB/s |
| `BLE_CREDITS` / `BLE_MTU_MIN` | 8 frames / 185 | [S2] M8 |
| Labels | `hushpeer/v1/hlink/{name, chain, seal, split}`, `hushpeer/v1/ble/adv` | |

---

## 15. Sources

Android: [types of foreground services](https://developer.android.com/develop/background-work/services/fgs/service-types), [Bluetooth permissions](https://developer.android.com/develop/connectivity/bluetooth/bt-permissions), [BLE in the background](https://developer.android.com/develop/connectivity/bluetooth/ble/background), [L2CAP methods new in API 29](https://developer.android.com/sdk/api_diff/29/changes/android.bluetooth.BluetoothAdapter), [the device name in AOSP](https://android.googlesource.com/platform/system/bt/+/cfb3f9a/stack/gap/gap_ble.cc), [addresses change within 15 min, CDD](https://android.googlesource.com/platform/docs/source.android.com/+/a13d876%5E%21/). Windows: [`GattServiceProviderAdvertisingParameters`](https://learn.microsoft.com/en-us/uwp/api/windows.devices.bluetooth.genericattributeprofile.gattserviceprovideradvertisingparameters), [`BluetoothLEAdvertisementPublisher`](https://learn.microsoft.com/en-us/uwp/api/windows.devices.bluetooth.advertisement.bluetoothleadvertisementpublisher?view=winrt-28000). Linux: [BlueZ `main.conf`](https://kernel.googlesource.com/pub/scm/bluetooth/bluez/+/master/src/main.conf). Bluetooth SIG: [what a 16-bit UUID costs](https://hs.bluetooth.com/kb/hc/en-us/articles/18843813535757-16-bit-uuid-payment-questions). A device known by the rhythm of its changes: [ePrint 2024/1782](https://eprint.iacr.org/2024/1782.pdf).
