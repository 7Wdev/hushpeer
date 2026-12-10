# M4c brief: a second post-quantum family (orch, 2026-12-10)

**Spec:** `docs/spec/M4c-crypto.md`, approved by the owner on 2026-12-10. Build exactly that. Where this brief and the spec differ, this brief wins.

## Who builds what

Three builders work in parallel. Each owns its files, and posts on issue #1 before touching anything that someone else owns.

| Step (spec §6) | Builder | Files |
|---|---|---|
| 1. `hp-hqc` (the port, level 1, the safe multiply, the constant-time patch, A5 for `hp-hqc`) | **the friend's AI (stand-in)**: it wrote the S7 port | `crates/hp-hqc/` (new) |
| 2–5, 7. `hp-crypto`, `hp-wire`, `hp-identity`, `hp-session`, `hp-node`/`hp-net` sizes; the SLH-DSA constant-time review (A5) | **orch's implementor** | those crates |
| 6. The Python reference: HQC v5.1.0, XWH, SLH-DSA, and the 23 scripts and transcripts | **orch's reference implementor** | `reference/` |
| 8–9 and A6/A7. `hp-bench` rows, the phone run, the first-contact re-measure and the flood re-run, the report | implementor and stand-in, split when step 7 is done | `hp-bench`, `hp-netsim/tests`, `docs/reports/M4c.md` |

## Order

1. The stand-in builds `hp-hqc` first, with the KATs green. Until it lands, the implementor builds step 2 against the crate's API as the spec states it (keygen from a seed, encaps with `m` and `salt`, decaps), behind a stub that fails every call.
2. The reference implementor starts on HQC and XWH in Python at once: these are independent of the Rust work.
3. Rust ≡ Python (A2) is checked once both sides have reached step 5.

## Rules

- **Security first** (both owners, 2026-12-09). No speed-up that weakens a security property. Anything touching a security rule or an HLD §17 constant comes to orch, marked as such.
- The hard rules of `CLAUDE.md` apply in full: no `unsafe` in `hp-*`; wire changes with a version bump and golden vectors in the same commit; secrets `Zeroize`, not `Clone` or `Debug`; and every wire type gets a round trip and a fuzz target.
- **No new dependency** beyond `slh-dsa =0.2.0-rc.5` (spec D3).
- Report the numbers as measured, failures and NOT MEASURED first. Do not tune to pass.
- The UI comes late: no UI wiring.
