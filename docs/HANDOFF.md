# Handoff — where Hushpeer stands and how to continue

Last updated: 2026-11-28.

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
| `docs/spikes/`, `spikes/` | Throw-away prototypes and their results. |
| `docs/handoff/transcripts/` | Readable exports of the two working sessions so far (what was asked and answered; tool output omitted). Decisions the owner made through multiple-choice prompts do not appear there; they are recorded in `HLD.md` §1.1. |

## How the work is organised

Two roles, normally two separate Claude sessions:

- **Orchestrator** (strongest model available): owns `HLD.md`, `docs/ALGORITHMS.md` and the briefs; answers the implementor's questions; reviews specs and results; writes the next brief. Changes design documents, never crate code.
- **Implementor**: executes one brief at a time under `CLAUDE.md`. Writes a spec, stops for approval, builds, proves, reports. Never changes a decision, constant or algorithm without asking.

The human owner relays between the two and makes product decisions. When the implementor asks questions, give them to the orchestrator; paste the orchestrator's answers back.

## Current state

- **Design**: complete for a first implementation. Decisions D1–D20 recorded.
- **M0 (foundation: `hp-wire`, `hp-crypto`, `hp-bench`)**: in progress.
  - Step 0, spike S4 (libcrux): **done**. `docs/spikes/libcrux-check.md`.
  - Step 1, spec: **written and approved**. `docs/spec/M0-wire-and-crypto.md`, approval and answers in `docs/spec/M0-approval.md`. The implementor has not yet applied the approval answers to the spec or the HLD.
  - Step 2, build: **not started**. No `hp-*` crate exists yet.
  - Step 3, acceptance: not started.
- **Machine setup on the original PC**: Rust stable and nightly, `cargo-fuzz`, Rust targets for Android, Linux, iOS and macOS, Android NDK 28.2. WSL was enabled and needs a reboot before first use; fuzzing must run there.

## Next action

Start an **implementor** session in the repository root with:

```
Continue milestone M0. Read CLAUDE.md, then docs/HANDOFF.md, HLD.md, docs/ALGORITHMS.md, docs/briefs/M0-foundation.md, docs/spec/M0-wire-and-crypto.md and docs/spec/M0-approval.md. The spec is approved with the answers in M0-approval.md: apply them, then do steps 2 and 3 of the brief. Stop and ask if anything is unclear. Do not commit unless I ask.
```

When M0 is reported complete, start an **orchestrator** session with:

```
You are the orchestrator for Hushpeer. Read docs/HANDOFF.md, CLAUDE.md, HLD.md and docs/ALGORITHMS.md. The implementor reports M0 complete; its report follows. Review it against docs/briefs/M0-foundation.md and HLD §16, tell me what to accept or send back, then write docs/briefs/M1-*.md.
```

## Open items the next people must know

1. **Hole-punching through the DHT is unproven on real networks** (spike S1 in `HLD.md` §16). Run it before M4; it is the result most likely to change the design.
2. **Bluetooth across Android, iOS and Windows** (spike S2) and **Tor onion hosting on a phone** (spike S3) are also unproven.
3. **M1 must settle** whether session setup may reuse the X25519 half of an X-Wing key for Diffie-Hellman (`HLD.md` §6.1; flagged in the M0 spec §2.4).
4. **Key blinding is not yet checked against Tor's published test vectors** (they could not be downloaded). Listed for the external audit.
5. **Linux, iOS and macOS** builds are only type-checked so far. Linux becomes testable through WSL; Apple targets need a Mac.
6. **External security audit** is a release gate (`HLD.md` §1.2, §18). Nothing custom has been reviewed by a third party.
7. **Legal review** of RaptorQ licensing before shipping (`HLD.md` §11.3).
8. Values the owner may still want to revisit: metered relay cap (128 kbit/s, 300 MB/day), devices per account (8), edit window (24 h).

## Setting up on another machine

- Rust stable (edition 2024) and nightly; `cargo install cargo-fuzz` on Linux or WSL.
- `cargo test --workspace` must pass before any change.
- Android cross-builds and phone benchmarks need the Android NDK and a device on `adb`; paths in `CLAUDE.md` are for the original PC and must be adjusted. Phone benchmarks are optional for continuing; say in the report if they were skipped.
- The reference numbers in `HLD.md` §2.1 and `docs/ALGORITHMS.md` §0.1 were measured on a Ryzen 9800X3D desktop and a Galaxy S25 Ultra. On other hardware, compare ratios, not absolute values.
