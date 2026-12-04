# Calibration of the old-phone model (M4 latency pass)

Date: 2026-12-03 (stand-in session on the friend's PC). Code: `spikes/mint-calib/` (outside the workspace). Used by M4 spec §15.14. Provisional, for orch to confirm.

## What it measures

Every measurement does the same work on every machine. Postage nonces are deterministic per bundle id (M0 §2.13), so a fixed set of ids needs the same number of tries everywhere.

- **Burst:** the 41 bundles a first contact mints at `POSTAGE_BITS_MSG` = 22 bits, one bundle at a time on N threads (`postage_mint_parallel`, as `hp-node` mints since §15.13 fix 5). This is 144 821 961 tries. With 1 thread, `postage_mint_parallel` takes the sequential path (`postage_mint`).
- **Scalar:** single-thread work as a stand-in for the engine thread: sorting 2 M `u64`, and 300 k `BTreeMap` inserts followed by 300 k lookups (median of 5 each).

## Machines

- **PC:** the friend's desktop, Windows 11, x86-64, 24 logical cores, idle apart from the run.
- **Phone:** Galaxy S24 Ultra (SM-S928B, Snapdragon 8 Gen 3 for Galaxy, 8 cores), on the charger at 26 °C. The binary was run from `/data/local/tmp` through `adb shell` and removed afterwards (checked). This is a different phone from the Galaxy S25 Ultra of the earlier spikes.

## Results

| | S24 Ultra | PC | Phone / PC |
|---|---|---|---|
| Sort 2 M `u64` | 30.2 ms | 24.8 ms | 1.22 |
| `BTreeMap` 300 k + 300 k | 56.5 ms | 58.0 ms | 0.97 |
| Burst, 1 thread | 12.09 s | 9.20 s | 1.31 |
| Burst, 2 threads | 6.63 s | 4.11 s | 1.61 |
| Burst, 4 threads | 3.87 s | 2.08 s | 1.86 |
| Burst, 8 threads | 2.57 s | 1.04 s | 2.47 |
| Burst, all threads | 2.57 s (8) | 0.40 s (24) | 6.4 |

One run each. On the phone, each thread added beyond the first adds less: its cores are of three kinds, and the clocks drop under load. The PC scales almost linearly up to 8 threads.

**Finding:** before this pass, the latency suite ran every node at this PC's speed with 24 minting threads. A first contact's 41-bundle burst then takes 0.40 s, against 2.57 s on the flagship phone the friend test uses. Even the "flagship" numbers of §15.13 were therefore optimistic by about 2 s per side of minting.

## The model

`hp-node` `SimCpu { mint_threads, slowdown }` (tests only, spec §15.14). The engine thread's work and each bundle's minting take `slowdown` times as long as on the PC; postage is minted on `mint_threads` threads.

- `slowdown` = the device's per-core speed against the PC. For the S24 Ultra it is the geometric mean of the three single-thread ratios above, **1.16**. For an older phone it is 1.16 × the single-core Geekbench 6 ratio of the S24 Ultra to that phone.
- `mint_threads` = the thread count at which the PC's burst × `slowdown` comes closest to the device's burst. For an older phone, the device's burst is taken as the S24 Ultra's 2.57 s × the multi-core Geekbench 6 ratio.

Geekbench 6 scores (crowd-sourced aggregates; individual devices vary):

| SoC | Example phones | Single | Multi |
|---|---|---|---|
| Snapdragon 8 Gen 3 (Galaxy) | Galaxy S24 Ultra | about 2 300 | about 7 250 |
| Snapdragon 680 (4 × A73 + 4 × A53, 2021) | many 2022–2023 budget phones | about 415 | about 1 420 |
| Snapdragon 625 (8 × A53, 2016) | old low-end phones | 189–294 | 862–941 |

Sources: Tom's Guide's S24 Ultra review benchmarks; Notebookcheck and NanoReview (Snapdragon 680); Duelvs and CPU-Monkey (Snapdragon 625).

| Profile | Single / multi ratio to the S24 Ultra | `slowdown` | `mint_threads` | Burst: model / target |
|---|---|---|---|---|
| Flagship (S24 Ultra) | 1 / 1 | 1.16 | 4 | 2.41 s / 2.57 s (measured) |
| Budget 2022 (Snapdragon 680 class) | 5.5 / 5.1 | 6.4 | 4 | 13.3 s / 13.1 s |
| Old low-end (Snapdragon 625 class) | 9.6 / 8.1 (range 7.8–12.2 single) | 11.1 | 5 | 18.5 s / 20.7 s |

The owner's plan called an A53-class phone "roughly 4–6× slower per core than a flagship". Geekbench 6 puts an A53-only SoC at 8–12× slower, and a 2021 budget SoC with A73 big cores at about 5.5×. Both profiles were run.

Limits of the model:
- Only the engine thread and the minting are slowed. Work on the runtime's tasks (QUIC, the DHT, the link manager) runs at PC speed, so the model is optimistic there.
- It models no thermal throttling over a long session, no slower flash storage, and no Android scheduler effects such as a backgrounded app.

## Re-measured with the lane-search minter (2026-12-04)

`5393c9e` replaced the minter; it finds the same nonces. The same tool was run on the same phone (on USB power, 27 °C) and the same PC; the binary was removed from the phone afterwards (checked).

| | S24 Ultra | PC | Phone / PC |
|---|---|---|---|
| Sort 2 M `u64` | 28.2 ms | 25.3 ms | 1.11 |
| `BTreeMap` 300 k + 300 k | 56.5 ms | 59.3 ms | 0.95 |
| Burst, 1 thread | 7.55 s (was 12.09) | 7.20 s (was 9.20) | 1.05 |
| Burst, 2 threads | 4.83 s (was 6.63) | 3.49 s (was 4.11) | 1.38 |
| Burst, 4 threads | 2.76 s (was 3.87) | 1.67 s (was 2.08) | 1.65 |
| Burst, 8 threads | 1.90 s (was 2.57) | 0.86 s (was 1.04) | 2.21 |

- The new minter is 1.60× faster on one phone core and 1.35–1.40× on 2–8 threads. On the PC it is 1.28× on one core and 1.2× on 4–8 threads in this burst. The 1.6× of spec §15.15 Decision 1 was a single-bundle measurement on this PC.
- **The model holds and is not changed.** With the new minter, the flagship profile (4 threads, `slowdown` 1.16) mints the burst in 1.67 × 1.16 = 1.94 s, against 1.90 s measured.
- Re-deriving the profiles by the method above would give `slowdown` 1.03 with 4 threads for the flagship (1.73 s, 9 % too fast), 5.7 for the budget profile and 9.9 for the old one. As they stand, the budget and old profiles mint the burst in 10.7 s and 16.2 s, against 9.7 s and 15.4 s for the S24 Ultra's new burst × the Geekbench ratios: 5–10 % slow. They are kept as the more cautious choice.
- Not measured: how much the new minter gains on A73 and A53 cores. Their NEON units are narrower than the S24 Ultra's, so the Geekbench scaling may flatter them.
