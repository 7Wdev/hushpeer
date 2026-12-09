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

## The vectorized minter, and a separate minting factor (2026-12-04, spec §15.16)

Spec §15.16 replaced the lane-search minter with one the compiler vectorizes fully (same nonces, same golden vectors). It was measured with the same tool and a per-core probe (`hp-bench-probe`, a throw-away build of the search loop) on the same phone, on USB power, pinned to one core of each kind with `taskset`. Both binaries were removed from the phone afterwards (checked on 2026-12-04: nothing named `hp-*` is left in `/data/local/tmp`).

**One core, nanoseconds per try:**

| Core | Lane search | Vectorized | Gain |
|---|---|---|---|
| S24 Ultra Cortex-X4 (cpu7) | 57.3 | 24.2 | 2.37× |
| S24 Ultra Cortex-A720 (cpu2–6) | 70.0 | 35.8 | 1.96× |
| S24 Ultra Cortex-A520, in-order (cpu0–1) | 166 | 72.4 | 2.29× |
| This PC (Core Ultra 9 275HX) | 38.35 | 16.32 | 2.35× |

**Burst (41 bundles at 22 bits):**

| Threads | S24 Ultra | PC |
|---|---|---|
| 1 | 7.55 → 3.26 s | 7.20 → 2.90 s |
| 2 | 4.83 → 2.31 s | 3.49 → 1.51 s |
| 3 | | 0.79 s |
| 4 | 2.76 → 1.38 s | 1.67 → 0.59 s |
| 5 | | 0.48 s |
| 8 | 1.90 → 1.07 s | 0.86 → 0.36 s |

The PC's speed varies with its power state and thread placement: its 4-thread burst measured 0.77 s in one run and 0.59 s in repeated later runs. The faster value is used below, because it makes the model's phones slower.

**Older cores, not measured.** No A53 or A73 phone was available. `llvm-mca` (LLVM's static pipeline model, through the Compiler Explorer API; only the loops' instructions were sent) predicts these gains for the vectorized loop over the lane-search loop:

| Core | Predicted | Measured |
|---|---|---|
| A520 | 2.67× | 2.29× |
| A720 | 1.54× | 1.96× |
| X4 | 1.85× | 2.37× |
| A53 | 2.09× | |
| A55 | 2.20× | |
| A76 | 1.96× | |
| A73 | 3.30× | |

The A73 figure is not believed. For the in-order A520, the measured gain is 0.86 of the prediction. Applied to the A53 that gives **1.8×**, used as the central estimate; **1.5×** is used as the cautious one.

**The model now has a minting factor of its own.** The new minter gains more on this PC (2.35× on one core, 2.8× on the 4-thread burst) than on the phone (1.78× on the 8-thread burst). With one `slowdown` for both, the flagship profile would mint 17 % faster than the phone. `SimCpu` now has `mint_slowdown`, which stretches minting (the burst on the mint threads, and the request's own postage on the engine thread), while `slowdown` still stretches the rest of the engine thread's work. `HP_SIM_OLD_PHONE=T,S,M` sets it.

| Profile | `mint_threads` | `slowdown` | `mint_slowdown` | How |
|---|---|---|---|---|
| Flagship (S24 Ultra) | 4 | 1.16 | 1.81 | the phone's 8-thread burst over the PC's 4-thread burst: 1.07 / 0.59 |
| Budget 2022 | 4 | 6.4 | 10.1 (cautious 12.1) | the profile's lane-search burst (10.7 s), divided by the phone's gain (1.8, cautious 1.5), over the PC's 4-thread burst |
| Old low-end | 5 | 11.1 | 18.8 (cautious 22.5) | the same with 16.2 s and the PC's 5-thread burst (0.48 s) |

The lane-search bursts of the budget and old profiles were already 5–10 % slower than the Geekbench scaling of the S24 Ultra's measurement (section above), so the cautious side is kept there too.

**A build setting for orch.** The workspace's release profile builds the UI crates at `opt-level = "z"` with thin LTO. Under LTO, the vectorizer runs with the settings of the crate being linked, not those of `hp-crypto`. In a probe on this PC, the same search loop ran at 47.43 ns per try when the final crate was built at `"z"` (not vectorized) and at 21.31 ns at `opt-level = 3`. The `hp-*` binaries and every test are built at 3, so the numbers above hold for them. The mobile app crate, built at `"z"` as it stands, would lose most of the gain. Changing the UI crates' profile is outside this work, so it is listed for orch. Measured in full for condition 4 (2026-12-09): `docs/spikes/ltoprobe.md`.
