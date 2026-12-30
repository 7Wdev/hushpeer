# Spikes

Throw-away programs behind the measurements in `docs/ALGORITHMS.md` section 0.1. Each has its own `Cargo.toml` and is not part of the workspace.

- `route-sim`: routing simulator with the real filter and sketch mechanism (A1). `cargo run --release -- main|sweep|final`
- `algo-bench`: cost of the per-contact decisions (A2). `cargo run --release`; cross-compile for the phone as described in `CLAUDE.md`.
- `leg-sim`: path-selection rule against flapping scenarios (A3). `python legsim.py`
- `libcrux-check`: spike S4, libcrux ML-KEM/ML-DSA round trips, cross-check against RustCrypto, timings. `cargo run --release`; result in `docs/spikes/libcrux-check.md`.
- `mint-calib`: calibration of the old-phone model of the M4 latency tests: the 41-bundle 22-bit postage burst on 1–N threads, and two scalar workloads. `cargo run --release [THREADS…]`; cross-compile for the phone as described in `CLAUDE.md`; result in `docs/spikes/mint-calib.md`.
- `ltoprobe`: M4 condition 4, the postage minter under the UI crates' release profile (opt-level 3 vs "z", thin LTO vs none). `sh run.sh`; result in `docs/spikes/ltoprobe.md`.
- `dht-load`: what an anchor's announcements cost its home router: open requests, addresses, bytes, with the real `n0-mainline` in a made-up DHT. Linux, root. `cargo build --release`, then `./run.sh 16 64`; result in `docs/spikes/dht-load.md`.
- `dht-cost`: M5b piece S, what one announce and one lookup of the DHT library in use send, counted on loopback in networks of 200 to 2 000 of its own nodes. `cargo run --release -- 200 500 1000 2000`; Linux only; result in `docs/reports/M5b-sim.md`, G18.
