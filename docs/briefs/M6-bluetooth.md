# Brief M6: Bluetooth (`hp-link-ble`)

Written by a Cloud helper, 2026-12-30, on `main` e52497cb. **A draft: an owner hasn't approved it, and nobody has begun on M6 before it.** It stands beside the first draft of the spec, `docs/spec/M6-bluetooth.md`.

*Two things are called M6.* This is the milestone of HLD §16. "M6" in the M5a texts is a goal of M5a, the restore from the mailboxes.

Read `CLAUDE.md` and `docs/HANDOFF.md`, then:
- `HLD.md`: §1.1 (D1, D5, D6, D17), §1.2, §5.3 (QR and nearby), §7.1, §7.4 (the table of duties), §8.2 to §8.4, §9.1, §14, §16 (row M6, spike S2), §17;
- `docs/ALGORITHMS.md`: §1 to §4, §8;
- what is built and what a link is: M3 §2 (the link manager) and §5.8 (power), M4 §14.1 (`Hello`) and §15.15 (bound links, the exchange), M5a §2 (linking a device), §4.6 (the pair frame), V8 and V9.

## Goal

Two devices within some 30 m of each other find each other and connect, without Wi-Fi, without internet and without a tap. Messages go straight, or over other people's devices, also with the app in the background. Whoever listens nearby learns as little as this radio allows, and what is left is written down.

## What stands

- HLD §7.1's transport, both roles on every device, 512 B frames, the hybrid handshake (X25519 and X-Wing; the owner confirmed on 2026-12-09 that it stays X-Wing alone), rotation every 15 minutes, no dummy traffic on radio (D6), no switch against carrying (D17).
- The router, the frames of 512 B (`FrameSize::S`) and the simulator with Bluetooth's rate: built in M2 and used in all its runs.
- Linking a new device over Bluetooth is allowed for the account's state, **without the history** (the owner, M5a V9).
- iOS, macOS and Wi-Fi Aware are M11.

## What we found while writing it

*From the code, from the documents of the systems and from the simulator. No radio was used.*

1. **How fast two devices connect decides nearly everything; how many links they hold doesn't.** `hp-sim` A1, 400 messages a run, all offline, 4 links at once, all closed every 15 min, three seeds each:

   | From in range to linked | Delivered | Median | Transfers a message |
   |---|---|---|---|
   | at once, any number of links | 100 % | 68 to 96 min | 23.3 to 25.0 |
   | 10 s | 99.2 to 99.8 % | 70 to 100 min | 21.9 to 24.2 |
   | 20 s | 99.0 to 99.5 % | 77 to 112 min | 21.6 to 22.9 |
   | 30 s | 96.8 to 99.5 % | 84 to 132 min | 20.8 to 22.2 |
   | **60 s** | **66 to 87 %** | **161 to 235 min** | 15.3 to 18.6 |

   2, 3, 4 and 7 links at once give the same, since in this model a device has 0.5 to 0.6 neighbours on average and 7 at most. The gate is 97 %. So the first question to a real phone isn't its speed but **how long it takes to find and connect with the screen off.**
2. **A phone tells its name to whoever connects.** Android answers the standard's *Device Name* to any connected device, without pairing (AOSP `gap_ble.cc`, an older version, by reading). "Anna's S24" is a mark that no rotation of ours changes. We can't switch it off. To be tried on the owner's phones.
3. **The 24 h ticket of HLD §7.1 would undo the rotation.** Whoever shows one is known again by the other end for a day, over 96 changes of identity. It also saves the post-quantum step at each reconnect, which the owner doesn't want traded for speed. The step costs 7 frames, 3.6 KB. The spec drops the ticket.
4. **On Linux the address is fixed unless somebody changes a setting** (BlueZ `main.conf`: `Privacy` is "off" by default). A PC like that would send the same address all its life.
5. **Two marks are left in what the router tells a neighbour.** The number of tags in the interest filter stays about the same from hour to hour, and differs from device to device. And a stranger can hand a phone a packet made for the purpose, and know that phone again by it for up to 72 h. Both are there on a LAN today; with radio it's everybody whom one passes in the street. The first can be closed, the second not.
6. **A phone without internet gets nothing out through its neighbour's** (D1), on a LAN neither. `Hello.uplink` is 0 on every link today, and we found nothing in `hp-node` that passes on a bundle taken over in that way. orch makes it a small milestone of its own.
7. **The 6-digit code of HLD §5.3 ("nearby") isn't safe as written.** Whoever stands between two phones can try keys until both show the same 6 digits. It needs a commitment first, as linking a device has. No milestone names it.
8. **Windows** lets an app add our 8 bytes to its announcement only through its GATT server (Windows 10 1903 and later), and has no L2CAP channels. **A 16-bit number for the service costs 3 450 US dollars;** a 128-bit one is free and still fits the 31 bytes of an announcement.

## The pieces

| | What | Needs | Who (proposal) |
|---|---|---|---|
| **0** | **Spike S2:** a test program for Android, Windows and Linux, and its numbers from real devices (spec §11) | nothing | built by a Cloud helper (`claude/m6-ble-spike`); the Stand-in runs it, since a phone and the PC are there |
| **1** | **HLink:** the handshake as a pure state machine in `hp-link`, vectors, fuzz target; a second program from the text alone | the spec's §3 | a Cloud helper; orch's reference |
| **2** | **512 B frames through the node:** `LinkKind::Ble`, frames of either size in `LinkEvent` and in the 7 files of `hp-node` that write M frames by hand today; whatever asks "is it the LAN?" | M5b's and M5c's work on `engine.rs` being on `main`, or it collides with both | the lead Cloud helper |
| **3** | **`hp-link-ble`:** who dials whom, how many, how long, rotation, credits; `BleRadio` and a made-up radio for tests | 1 | a Cloud helper |
| **4** | **Android:** the Kotlin part, the background service, and a small test app that runs a node, since `hp-cli` in `adb shell` has no Bluetooth. An app of its own, so nobody touches `android/` | 0, 3 | a Cloud helper writes it, the Stand-in runs it |
| **5** | **Windows** | 0, 3 | the Stand-in, who has the PC |
| **6** | **Linux** | 0, 3 | a Cloud helper; it needs somebody with a Linux PC and a Bluetooth adapter to run it |
| **7** | **What a neighbour learns:** filters in steps | train 5 being on `main` (the router) | a Cloud helper |
| **8** | **Power:** the duties of HLD §7.4 from the phone's real state, scanning by it | 4 | a Cloud helper, the Stand-in measures |
| **9** | **Linking a device over Bluetooth,** without history | 2 to 4 | a Cloud helper |
| **10** | **Attacks:** a listener and a changed app in the simulator, everything of spec §7; review | each piece | orch and the reference, then the Stand-in |

**No product code before the approval.** Pieces 0 and 10's models only measure and can come at once. **Order:** 0 now, 1 and 7 after the approval, 3, then 2 when `engine.rs` is free, 4 to 6 beside each other, 8 and 9 last.

## Beside M5

M5a and M5b go first for everybody (an owner, 2026-12-30), and M5c with the Stand-in. Nothing here waits on them but piece 2, and nothing there waits on this. Reviews when there is room.

## New dependencies

`windows` and `bluer` are named in HLD §7.1. `jni` isn't: it's in the tree through `vendor/gpui-mobile` (0.22), and piece 4 needs it. *It's approved with the spec; orch and the Stand-in have said yes.*

## Acceptance

HLD §16, row M6, on real devices:
- phone and phone, phone and desktop, with Wi-Fi off;
- a line of three with a stranger in the middle, end to end;
- Android delivers with the app in the background and the screen off.

And beside it, spec §10: a link within 10 s for half of the meetings and 20 s for 95 % of them, both screens off; the battery's share; nothing on the air but frames of one size; a listener who can't tell who is who after a change; every row of HLD §7.4 with the phone's real power states.

**It takes two Android phones beside one PC.** The reports name one phone beside each PC, in two places (spec §10.2).

## Out of scope

iOS, macOS and Wi-Fi Aware (M11), pictures over radio (M7), calls and live paths (M10), any screen of the real app. "Nearby" with the 6-digit code, unless an owner wants it in M6 (spec §12, question 8).
