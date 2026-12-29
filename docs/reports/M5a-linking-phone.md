# M5a: linking a device on a real phone

Stand-in, 2026-12-23. The new device is an S24, unless a row says otherwise. The old device and the contact Bob run on a Windows PC on the same home Wi-Fi. Everybody runs the full engine in release builds, with the app's defaults and **without the internet path**, so a phone without Wi-Fi has no connection to the others at all. All accounts were made for the test.

Builds: `main` `7a1abe92` (6c), `9687378` (6d and the privacy round), and `07ca9c3` (6c on 2026-12-22, for the speed).

## Gaps first

| # | What | Builds | State |
|---|---|---|---|
| 1 | **All messages from the new device to a contact are lost** if the contact's prekey record comes after the old device exported its state. The setup is refused once and never tried again | `7a1abe92`; the same code in `9687378` (read) | closes with the op kinds (the session rule, M5a §2.5 step 6) |
| 2 | **A manifest published before the contact's address key set is here never reaches the contact.** It goes under the joining's reply tag, which the contact drops with the first manifest and prekey record. The new device stays unknown there, and a **revocation** in that time is lost the same way | `7a1abe92`, and the op kinds `e75c37c` | fix agreed: `claude/m5a-reply-tag` |
| 3 | **A history copy whose app is killed never goes on, and nobody is told** (killed after 2 s: 7 490 of 40 000 messages) | `7a1abe92`; the same code in `9687378` (read) | fix agreed: `claude/m5a-history-resume` |

**How often 1 and 2 happen:** in 25 rounds in which a contact was added and a device linked right after it, 2 rounds lost all of the phone's messages to Bob. Both were gap 1. With the linking confirmed the moment Bob's manifest is in, which forces both:

| Build | Rounds with the phone's messages lost (45 s after the last one) |
|---|---|
| `main` `7a1abe92` | 2 of 2 |
| op kinds `e75c37c` | 3 of 3 |
| op kinds, and the contact listens on the reply tag for 7 days (an experiment, not the agreed fix) | 0 of 4 |

## The history copy: 40 000 messages, 80.8 MB

Every copy was complete, and the rows matched the old device's by digest.

**Speed in MB/s, higher is better; target D2: at least 5.** Two rounds each, alternating, on the same Wi-Fi within 8 minutes:

| Build | phone → PC | PC → phone |
|---|---|---|
| `07ca9c3` (2026-12-22) | 3.7, 3.5 | 5.7, 5.5 |
| `7a1abe92` | 5.5, 5.7 | 6.1, 4.5 |
| `9687378` | 3.1, 6.5 | 5.4, 4.6 |

- Two copies each way with `7a1abe92` earlier the same day: 3.1 and 2.5 from the phone, 5.0 and 4.7 to it. On 2026-12-22, `07ca9c3` made 6.9 and 6.0, one copy each.
- **D2 is met in 3 of 6 copies from the phone and 4 of 6 to it.** The same build differs by a factor of two between two copies, so this is the Wi-Fi or the phone, not a change in the code. The cause isn't known.
- The Wi-Fi alone carries 13 to 16 MB/s from the phone (a bare TCP connection). So the copy uses about a third of it.

**The Wi-Fi switched off 3 s into the copy.** The copy went on by itself, complete and exact each time:

| Off for | Direction | Build | Done after the Wi-Fi was back |
|---|---|---|---|
| 10 s | PC → phone | `7a1abe92` | 16 s |
| 10 s | phone → PC | `7a1abe92` | 35 s |
| 60 s | PC → phone | `7a1abe92` | 19 s |
| 10 s | PC → phone | `9687378` | 14 s |
| 10 s | phone → PC | `9687378` | 29 s |

## Messages around the linking

The old device and Bob wrote 60 messages each, two a second, from before the linking until after it, while 8 000 old messages were copied. **None was missing on any of the three devices,** with `7a1abe92` and with `9687378`.

## The phone without Wi-Fi for 49 s, with mobile data

Everybody wrote one message a second for 100 s. The Wi-Fi went off after 15 s and was back after 64 s.

- **`9687378`:** none missing. What was written meanwhile arrived within about 1 s of the Wi-Fi's return, at the PC and at Bob.
- **`7a1abe92`:** Bob got none of the phone's 100 messages. That fits gap 1, but this run's trace wasn't kept, so it isn't proven.

## Not covered

- The phone's hotspot, and a PC whose firewall nobody opens.
- A linked device over the internet path, also when it changes to mobile data.
- Other phones, and other networks than this one.
- Gaps 1 to 3 with their fixes on the phone.
