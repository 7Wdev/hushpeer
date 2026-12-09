# ltoprobe — the postage minter under the UI crates' build profile (M4 condition 4)

Date: 2026-12-09 (implementor). Spike: `spikes/ltoprobe/` (outside the workspace; `run.sh` runs the matrix).

## Question

The workspace's release profile builds the UI crates at `opt-level = "z"` with thin LTO and one codegen unit. `hp-crypto` gets `opt-level = 3` from its package override. Spec §15.16 and `docs/spikes/mint-calib.md` found that the vectorized minter (`lanes`) lost its gain when the final crate was built at `"z"`. Condition 4 asks:
- does it, measured at opt-level 3 against `"z"` and thin LTO against none?
- does `#[inline(never)]` on `lanes::first_hit` and `lanes::words` (beside the existing one on `lanes::batch`) keep the gain under the UI profile?

## Method

- `ltoprobe` calls `hp_crypto::postage_mint` on one thread for 400 fixed bundle ids at 16 bits, and reports ns per try: time over the sum of (found nonce + 1), best of 5 rounds. Every variant does exactly the same 23 896 003 tries.
- The profile mirrors the workspace's: the final crate at the level under test, `[profile.release.package.hp-crypto] opt-level = 3`, `codegen-units = 1`. The variants are set with `--config profile.release.opt-level=…` and `--config profile.release.lto=…`.
- The `inline(never)` variant was a temporary local edit of `crates/hp-crypto/src/postage.rs`, reverted afterwards (not committed).
- Windows x86-64, this PC, release; 3 runs of each cell. Not measured on the phone (aarch64).

## Results (ns per try, 3 runs)

| Final crate | LTO | As committed | + `inline(never)` on `first_hit`, `words` |
|---|---|---|---|
| opt 3 | thin | 21.32, 21.28, 21.27 | **47.39, 47.26, 46.86** |
| opt 3 | none | 20.97, 21.04, 21.00 | 21.07, 21.10, 21.10 |
| `"z"` | thin | **30.60, 30.59, 30.54** | **30.63, 30.76, 30.71** |
| `"z"` | none | 21.02, 21.04, 21.01 | 21.08, 21.11, 21.13 |

## Findings

- **Under the UI profile (`"z"`, thin LTO), the minter is 44 % slower** (30.6 against 21.3 ns per try). That is less than the 47.4 ns of §15.16 (an earlier build of the minter), but still a loss that the latency model (`mint_slowdown`) does not include for the app.
- **Without LTO, the final crate's level does not matter** (21.0 ns at 3 and at `"z"`): `hp-crypto` is compiled at its own level and nothing re-optimizes it.
- **`#[inline(never)]` on `first_hit` and `words` does not help** under `"z"` (30.7), and under opt 3 with thin LTO it **more than doubles** the cost (47.1 against 21.3). So no code-level fix of this kind keeps the gain, and it is not applied.
- Reading: under thin LTO, the LTO pass re-optimizes `hp-crypto`'s code with the final crate's settings, so its `opt-level = 3` override does not survive. The probe does not show *which* pass (inlining or vectorizing) loses the speed; it only shows that a code-level attribute does not prevent it.

## For orch (a profile change in the app crates is outside the implementor's brief)

Either of these keeps the minter at about 21 ns per try:
1. the app's final crates (`hushpeer-desktop`, `hushpeer-mobile`) at `opt-level = 3`, with thin LTO kept; or
2. `lto = false` for the release profile (the final crate's level then does not matter).

Neither the binary-size cost of (1) nor the cost of (2) elsewhere in the app was measured. Until one is chosen, an app built with the current profile mints about 1.44× slower on this PC than the `hp-*` binaries and tests, which are built at 3.
