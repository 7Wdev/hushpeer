# Handoff — where Hushpeer stands and how to continue

Last updated: 2026-11-28 (implementor: M0 complete and reported; waiting for the orchestrator's review).

**This file must always be true.** Every agent updates it at every stopping point and before the last message of every session; the rule is in `CLAUDE.md` under "Keep the handoff current".

## What this project is

A serverless, post-quantum, mesh messenger in Rust for Android, iOS, Windows, Linux and macOS. The UI prototype exists (`crates/hushpeer-ui`, `-desktop`, `-mobile`). Everything beneath it is being built milestone by milestone from the design documents.

## The documents, in reading order

| File | What it is |
|---|---|
| `CLAUDE.md` | Rules every coding agent works under. |
| `HLD.md` | The design. §1.1 lists the owner's decisions D1–D20, which are final. §16 lists the milestones M0–M12 and their acceptance tests. |
| `docs/ALGORITHMS.md` | How each decision is computed, with the measurements behind it. |
| `docs/briefs/` | One task brief per milestone. Only `M0-foundation.md` exists so far. |
| `docs/spec/` | Per-milestone specifications written by the implementor and approved by the owner. |
| `docs/reports/` | The implementor's final report per milestone, with real command output (`M0.md`). |
| `docs/spikes/`, `spikes/` | Throw-away prototypes and their results. |
| `docs/handoff/transcripts/` | Readable exports of the two working sessions so far (what was asked and answered; tool output omitted). Decisions the owner made through multiple-choice prompts do not appear there; they are recorded in `HLD.md` §1.1. |

## How the work is organised

Two roles, normally two separate Claude sessions:

- **Orchestrator** (strongest model available): owns `HLD.md`, `docs/ALGORITHMS.md` and the briefs; answers the implementor's questions; reviews specs and results; writes the next brief. Changes design documents, never crate code.
- **Implementor**: executes one brief at a time under `CLAUDE.md`. Writes a spec, stops for approval, builds, proves, reports. Never changes a decision, constant or algorithm without asking.

The human owner relays between the two and makes product decisions. When the implementor asks questions, give them to the orchestrator; paste the orchestrator's answers back.

## Current state

- **Design**: complete for a first implementation. Decisions D1–D20 recorded.
- **M0 (foundation: `hp-wire`, `hp-crypto`, `hp-bench`)**: **complete, reported, not yet reviewed.** Full results: `docs/reports/M0.md`.
  - Step 0, spike S4 (libcrux): done. `docs/spikes/libcrux-check.md`.
  - Step 1, spec: approved (`docs/spec/M0-approval.md`) and updated to match what was built (`docs/spec/M0-wire-and-crypto.md`, status and §0.2 list every answer and build clarification).
  - Step 2, build: done. `crates/hp-wire`, `crates/hp-crypto`, `crates/hp-bench`; fuzz projects `crates/hp-wire/fuzz` (11 targets) and `crates/hp-crypto/fuzz` (4 targets), each with `make_seeds.py`; KATs in `crates/hp-crypto/tests/vectors/` (`convert.py`, `PROVENANCE.md`); golden vectors in `crates/hp-wire/tests/vectors/` and `crates/hp-crypto/tests/vectors/hushpeer/`.
  - Step 3, acceptance: done within the owner's scoping. Tests green on Windows and on Linux (WSL); all KATs pass; clippy clean on the `hp-*` crates; 15 fuzz targets × 10 min seeded in WSL, no crash; `hp-bench --check` passes on the desktop and on the phone's core 7.
  - Known gaps, all accepted or reported (details in the report): Apple targets cannot even be type-checked on Windows (blake3 build script); the UI crates do not build in WSL without `libfontconfig1-dev`; vendor crates' tests do not compile (pre-existing); key blinding not checked against Tor's vectors; T3 round-robin column differs from the HLD.
- **M1**: not started. No brief yet.

## Next action

Start an **orchestrator** session in the repository root with:

```
You are the orchestrator for Hushpeer. Read docs/HANDOFF.md, CLAUDE.md, HLD.md and docs/ALGORITHMS.md. The implementor reports M0 complete in docs/reports/M0.md. Review it against docs/briefs/M0-foundation.md and HLD §16, tell me what to accept or send back, then write docs/briefs/M1-*.md and update docs/HANDOFF.md.
```

Once the M1 brief exists, start an **implementor** session with:

```
You are the implementor for Hushpeer. Read CLAUDE.md, then docs/HANDOFF.md, and follow its "Next action" and the brief it names. Begin with the spec step and stop for approval.
```

## Open items the next people must know

1. **Hole-punching through the DHT is unproven on real networks** (spike S1 in `HLD.md` §16). Run it before M4; it is the result most likely to change the design.
2. **Bluetooth across Android, iOS and Windows** (spike S2) and **Tor onion hosting on a phone** (spike S3) are also unproven.
3. **M1 must settle** whether session setup may reuse the X25519 half of an X-Wing key for Diffie-Hellman (`HLD.md` §6.1; flagged in the M0 spec §2.4).
4. **Key blinding is not yet checked against Tor's published test vectors** (they could not be downloaded). Listed for the external audit.
5. **Apple targets (iOS, macOS) have never been built**, not even type-checked: `blake3`'s build script compiles C/NEON sources and needs an Apple C compiler. Do it on the first build on a Mac (`cargo test -p hp-wire -p hp-crypto -p hp-bench`, then `cargo check --target aarch64-apple-ios`); `blake3` stays on its default features (owner). Linux is tested (WSL Ubuntu 26.04) for the `hp-*` crates and `hushpeer-core`; the UI crates additionally need `libfontconfig1-dev` there.
6. **External security audit** is a release gate (`HLD.md` §1.2, §18). Nothing custom has been reviewed by a third party.
7. **Legal review** of RaptorQ licensing before shipping (`HLD.md` §11.3).
8. Values the owner may still want to revisit: metered relay cap (128 kbit/s, 300 MB/day), devices per account (8), edit window (24 h).
9. `BUNDLE_HOPS_INITIAL = 32` is provisional; M2 measures and proposes the final value.

## Setting up on another machine

- `git pull` on `main`. Rust stable (edition 2024; `rust-toolchain` is not pinned, 1.100 was used) and nightly.
- Check the baseline before any change: `cargo test --workspace --exclude gpui-kit-material-color --exclude gpui-kit-material --exclude gpui-pre-mobile` and `cargo clippy -p hp-wire -p hp-crypto -p hp-bench --all-targets --all-features -- -D warnings` (these exact commands are in `CLAUDE.md`). On Linux without `libfontconfig1-dev`, test the M0 crates with `cargo test -p hp-wire -p hp-crypto -p hp-bench -p hushpeer-core`.
- Fuzzing needs Linux or WSL: `sudo apt-get install -y build-essential python3`, `cargo +nightly install cargo-fuzz --locked`, then in `crates/<crate>/fuzz/`: `python3 -I make_seeds.py` and `cargo +nightly fuzz run <target> -- -max_total_time=600 -max_len=40000`. On Windows libFuzzer saves no reproducer; those runs do not count.
- Known-answer vectors are already converted and checked in; `convert.py` is only needed if a source changes (sources and hashes in `PROVENANCE.md`).
- Android cross-builds and phone benchmarks need the Android NDK and a device on `adb`; paths in `CLAUDE.md` are for the original PC and must be adjusted. Phone benchmarks are optional for continuing; say in the report if they were skipped. Run `hp-bench --check` on a phone pinned to its fastest core, and `--no-gate` on other cores.
- The reference numbers in `HLD.md` §2.1, `docs/ALGORITHMS.md` §0.1, `docs/spikes/libcrux-check.md` and `hp-bench` were measured on a Ryzen 9800X3D desktop and a Galaxy S25 Ultra. On other hardware `--check` may fail for reasons of hardware alone; compare ratios, not absolute values, and say so in the report.
