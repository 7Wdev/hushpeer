# Spike S2: Bluetooth LE between real devices

HLD §16 asks for it before M6: "BLE both roles on Android and Windows (GATT fallback) … Throughput and reconnect time." One program for the PC (Rust: Windows and Linux) and one app for the phone (Java) do the same tests, and either can connect to the other. Results go in `docs/spikes/ble.md`, which doesn't exist yet: **nothing here has run on a radio so far.**

## What was checked without a radio, and what never ran

| | |
|---|---|
| Checked | The frames, the counting of lost frames, the tests and the tables, in Rust and in Java; the phone's program against the PC's over sockets, each as the one that connects (`sh selftest.sh`, about 20 s). Windows: builds and links. Linux: builds. The app's Java compiles against Android 16. No clippy warnings. |
| **Never ran** | `win.rs`, `linux.rs`, `DroidRadio.java` and `SpikeService.java`: every line that talks to a radio. The app was never packed into an APK, since the Android SDK could not be downloaded there. Expect to fix something in the first half hour. |

## What it measures

- **Finding:** time until the peer is heard, until it is connected, until the first answer.
- **Answer times:** 512 B there and back; three frames there and three back, as the first two messages of an HLink (HLD §7.1), without the cryptography; and how long a frame waits in the queue at full speed.
- **Speed:** kB/s of whole 512 B frames, counted where they arrive: to the peer, from it, both at once, and both while scanning. Lost and out-of-order frames, the longest gap.
- **Ways:** `gatt` (write without response, notifications), `l2cap` (a channel with a GATT connection beside it, through which speed is asked for), `l2cap-bare` (a channel alone).
- **The link:** MTU, interval, PHY as far as the system tells, and whether a stranger who connects can read the device's name.
- **Coming back,** 10 times after hearing the peer again and 10 times by dialling its old address.
- **The phone's screen off:** a visit every 30 s, with the time until heard, connected and answered, and the misses.
- **The address:** whether it and the 8 B of service data change together. If one changes alone, a listener can follow the device.
- **Several links:** whether the speed is one per link or one for the whole radio (question C5 of M2).

## Safe to post

The results go on a public issue. Devices are "D1", "D2", in the order in which they were heard. Radio addresses, device names and the systems' own ids and error texts are never printed, and a filter masks whatever looks like an address (`out.rs`, `Out.java`, with tests). The app has no INTERNET permission. Don't put a name into `label=`.

## Building

- **PC:** `cargo build --release` in this folder. The program is `target\release\ble-spike.exe`, called `ble-spike` below. Without arguments it lists its commands.
- **Phone:** from the repository's root, with `scripts/env.ps1` loaded:

```
android\gradlew.bat -p spikes\ble\android assembleDebug
adb install -g spikes\ble\android\app\build\outputs\apk\debug\app-debug.apk
```

`-g` gives it the Bluetooth permissions. Android 12 or later.

A command for the phone is one word, with `+` where the PC has a space:

```
adb shell am force-stop dev.hushpeer.blespike
adb shell am start -n dev.hushpeer.blespike/.MainActivity --es do serve+minutes=60
adb exec-out run-as dev.hushpeer.blespike cat files/out.txt
```

The last line of its output is `DONE` when it is through. `force-stop` first, before each command. Where the steps say "phone: X", that is meant.

## The runs

Wi-Fi off on the phone (adb over USB), Bluetooth on, about 1 m apart unless said otherwise. About 2 h for 1 to 6, most of it waiting. If time is short: 1, 2 and 4, about 70 min.

1. **What the radios can do.** PC: `ble-spike about`. If "can be connected to" says no, skip 3, the second half of 4 and the PC's half of 5, and say so: then a phone can never dial this PC.
2. **PC connects to the phone.** Phone: `serve+minutes=60`. PC: `ble-spike measure label=1m out=run2.txt`. Again with `label=next-room`.
3. **Phone connects to the PC.** PC: `ble-spike serve minutes=30`. Phone: `measure+label=1m`.
4. **Phone in the background.** Phone: `serve+minutes=120`. PC, once for each state: `ble-spike cycle every=30 minutes=10 label=STATE`.
   - `app-in-front`; then `home` after `adb shell input keyevent HOME`; then `screen-off` after `adb shell input keyevent SLEEP`.
   - `doze`: after `adb shell dumpsys battery unplug` and `adb shell dumpsys deviceidle force-idle`. **Put it back afterwards:** `adb shell dumpsys deviceidle unforce` and `adb shell dumpsys battery reset`.
   - Once `ble-spike measure label=screen-off` as well.
   - **The phone looks for others with its own screen off,** the run that decides most for M6. PC: `ble-spike serve minutes=40`. Phone: `cycle+every=30+minutes=10+label=phone-looks-screen-off`, then at once `adb shell input keyevent SLEEP`. Again with `+wake=yes`, which keeps the processor on.
5. **The address.** Phone: `serve+minutes=15+slot=120`. PC: `ble-spike watch minutes=10`. Again with `slot=120+restart=no`. Then the other way: PC `ble-spike serve minutes=30 slot=120`, phone `watch+minutes=10`, once with the screen on and once off.
6. **Both roles at once.** Phone: `serve+minutes=60`. PC: `ble-spike measure also=serve label=both-roles`.
7. **Only with a second Android phone or a third device:**
   - Phone to phone: one `serve+minutes=60`, the other `measure+mode=l2cap`, then `mode=l2cap-bare`, then `mode=gatt`.
   - Two links at once: `serve` on two devices, `fan` on the third. The device in the middle of M6's line of three is this one.

Afterwards: `adb uninstall dev.hushpeer.blespike`.

**What to post:** the tables that each run prints at its end, and lines with `failed`, `status` or `code` if something breaks.

## Reading the numbers

- **"Connected" within a few ms** when coming back means that the system never let go of the link. The other end's `link N ended` lines tell.
- **Fewer than about 20 turns** in the runs where the phone looks: it slept through the others. `failed` counts only the turns that began.
- **`status 133`** on Android is its word for "could not connect" and says no more.
- On the phone, more to try: `scan=balanced|low-power`, `adv=balanced|low-power` (the battery's side of finding quickly) and `wake=yes` (keeps the processor on).

## Dependencies

`windows` and `bluer` are named in HLD §7.1. `tokio` and `futures-util` (without its default features) come with `bluer`. The app has none.

## For the design, found while building

- **The 16-bit service id of HLD §7.1** has to be assigned by the Bluetooth SIG. The spike has a random 128-bit one: with the 8 B of service data that is 29 of the 31 B of an advertisement.
- **The L2CAP channel number** is picked by Android, not by the app, and the 8 B of HLD §7.1 have no place for it. Here it is one of the 8 B (`Tag` in `wire.rs`), and `l2cap` against `l2cap-bare` shows what it costs to ask for it over GATT.
- **Windows** adds the PC's name to the advertisement if it is made "discoverable" (Microsoft's documentation). The spike turns that off, and `watch` says whether a name shows all the same.
