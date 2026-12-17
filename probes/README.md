# Review tests for M5a step 6 (stand-in, 2026-12-17)

Not for `main`. Each test fails on the reviewed commit and should pass once its point is fixed.
Take a test into the branch that fixes it. Points: issue #1, comments 7801525084 (A) and 7801677280 (B).

| File | Goes to | Reviewed commit | Tests and points |
|---|---|---|---|
| `probe_si_seen.rs` | end of `crates/hp-identity/tests/upkeep.rs` | `cd8a879` | `si_a`: A1 |
| `probe_si_repair.rs` | end of `crates/hp-node/src/engine.rs` | `cd8a879` | `s1` to `s3`: A2, `s4`: A3 (calls `block_with_op`, so from `7b1f882` on), `s5`: A4, `s6`: control |
| `probe_si_stop.rs` | end of `crates/hp-node/src/engine.rs` | `cd8a879` | `g1`: B1, `g0`: control |
| `probe_si_devlink.rs` | end of `crates/hp-node/src/devlink/tests.rs` | `4890383` | `d1`: B2 |
| `probe_si_linking.rs` | inside `tests` in `crates/hp-node/src/engine/linking.rs` | `4890383` | `d2`: B3 (needs `Pair`'s `ns`, `nvault`, `ndir` as `pub(crate)`) |
| `probe_si_forward.rs` | inside `forward_tests` in `crates/hp-node/src/engine.rs`, in place of its last `}` | `ddcc068` | `f1`: B5, `f2`: B6, `f3` and `f4`: B7, `f6`: B8, `f5`: B9 |
| `probe_si_readd.rs` | end of `crates/hp-identity/tests/syncstore.rs` | `cd8a879` | `r1`: an older `ContactRemoved` after a newer `ContactAdded`, `r2`: control |
| `probe_lh.rs` | end of `crates/hp-session/tests/setup_hold.rs` | `3a322fd` | `lh_1` to `lh_3`: a setup that left the hold (or was refused) never opens when it is sent again (comment 7808478619, point 2), `lh_0`: control |

Run with `cargo test --release -p hp-node --lib --features crash-points si_`.
