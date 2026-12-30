# HLink, a second program (M6 T1)

From `docs/spec/M6-bluetooth.md` at 51af7b8f: section 3, with 2.1, 4.1 (`D`, `s_pub`) and 5. The primitives are those of M0 (`docs/spec/M0-wire-and-crypto.md` §2.4, §2.7, §2.8, §3) and come from `../session/prims.py`. Nothing under `crates/` or `spikes/` was read.

| File | |
|---|---|
| `hlink.py` | both ends (`Dialer`, `Acceptor`), the key schedule of §3.2, the checks of §3.3, the sealed frames (`FrameKey`). `Refused.rule` names the rule that a message breaks |
| `hlink_vectors.py` | `../transcripts/m6-hlink/m6-hlink.kat`: two whole handshakes with every value between, frames, refusals (`R.`), things that are not refused (`N.`), messages of two handshakes mixed (`M.`) |
| `hlink_tests.py` | every byte of each message flipped (bits 01 and 80), random messages, the basics |
| `hlink_attacks.py` | both ends dialing at once, clocks against the `D` check, a repeated counter, what a listener counts, stallers |

```
python hlink_vectors.py
python hlink_tests.py flips | fuzz 600 | all       # all: about 85 s
python hlink_attacks.py dedupe 4000 | skew | nonce | filter | stall | wrongclock | all
HP_HLINK_NO_SLOT=1 python hlink_vectors.py         # orch's variant: D without the slot -> m6-hlink-noslot.kat
```

**orch's variant (2026-12-31):** `D = BLAKE3-keyed(s_pub, "hushpeer/v1/ble/adv")[..8]`, with no slot. Switch `HP_HLINK_NO_SLOT=1`, or `hlink.NO_SLOT`. Choices 7 and 11 go. In its vector file, `R.2.seen_two_slots_ago` and `R.2.A_clock_ahead` become `N.D_clock_3h_ahead` and `N.D_clock_1d_behind`, both taken.

## Choices

Each is a sentence that I couldn't build from without choosing. The code has `CHOICE n` where it applies.

1. **"`kdf(HLINK_CHAIN, c0, X25519(e_D, e_A))`" has three arguments.** Info is empty there, and in "`kdf(HLINK_SEAL, c2, "", 0x01)`" the ikm is empty and the info is the one byte `01`. `kdf` is M0's `kdf_salted`: info' = `u8(len(label)) ‖ label ‖ info`. The labels are §14's: `HLINK_CHAIN` = `hushpeer/v1/hlink/chain`, and likewise `seal` and `split`. `h0` = BLAKE3 of the ASCII name, with no length.
2. **Order of the checks.** A message is taken whole, as its number of frames (3, 3, 1). Then come `ver`, then the filling, then (for message 1) the `x_pub` check, all before any key work. Any other number of frames closes the link, also a frame more before the other end has answered.
3. **"An `x_pub` or `ct` that isn't well-formed".** Only `x_pub` can be: M0's FIPS 203 modulus check on `pk_M`, with `pk_X` as any 32 B. M0 takes a `ct` as any 1 120 B, and ML-KEM rejects implicitly. So the sentence names nothing for `ct`; a changed `ct` fails at the seal of `s_A`. An `x_pub` with `pk_X` = 0 is taken (`N.x_pub_X_zero`).
4. **Frames:** AAD empty, as on QUIC links (M0 §5).
5. **The receiver's counter.** The counter isn't on the air, so the receiver opens with the next one it expects. A frame that repeats a counter, skips one or comes out of order doesn't open, and the link closes.
6. **D's `s` is the one of the quarter hour in which it dialed,** kept to the end of the handshake.
7. **"`s_A` must give the 8 bytes … for the current or the previous quarter hour":** by D's clock when message 2 has come. With A's clock ahead, D refuses A's new announcement for that long after each change (`R.2.A_clock_ahead`; `hlink_attacks.py skew`). I'd take now − 1, now and now + 1.
8. **"`s_D` sealed with ad `H(h4 ‖ ver)`":** the `ver` is message 3's.
9. **"`h5 = H(h4 ‖ ver ‖ sealed s_D)`"** taken literally: not `H(H(h4 ‖ ver) ‖ …)`.
10. **Which `s` A answers with:** the one of the identity whose announcement and listening socket took the connection, also if that identity has ended meanwhile. With the new one, D always refuses (`R.2.other_s_A`).
11. **"A knows what D would announce":** for A's slot and the one before it.
12. **Hashing without the filling.** `h1` is over message 1 without its filling (1 249 B), and `h2` over message 2's first 1 153 B (`ver ‖ e_A ‖ ct`).
13. **When the first frames may go.** D may send frames as soon as message 3 has gone, before it knows that A took it. A may send once message 3 has opened.
14. **`HLINK_TIMEOUT` counts from the connection,** for each end, until the last message it waits for.
15. **"The lower `D`"** (§6.1, §6.2) compares the 8 bytes as an unsigned big-endian number.

## What came out

- **`m6-hlink.kat`:** 31 refusals, each by the rule expected. One thing is not refused, a change that only D itself could make (`N.`). Eight mixes (`M.`). Message 2 of another handshake with the same `e_D` and `x` is **taken**, with the first one's keys, so the second link repeats the first one's nonces. With another `e_D` or another `x` it is refused.
- **`hlink_tests.py all`:** every byte flipped, 7 168 runs: never a link. 600 random messages: never a link. Nothing static is on the air.
- **`hlink_attacks.py`:** its output is in `../transcripts/m6-hlink/attacks.txt`; what follows from it went to orch on 2026-12-31.
