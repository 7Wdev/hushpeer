# M0 spec — owner approval

`docs/spec/M0-wire-and-crypto.md` is **approved** (2026-11-28) with the answers below. Change its status line to "approved", apply these answers to it, and update `HLD.md` for deviations V1 and V2, the NAT class values and the anchor identity in the presence record, all in the same change. Then proceed to step 2 of `docs/briefs/M0-foundation.md`.

## Answers to §0.2

| # | Answer |
|---|---|
| Q1 | Accepted. Link frame and symbol payload start with `ver`. |
| Q2 | Keep Tor's string `"Derive temporary signing key hash input"` verbatim, as a listed exception like Signal's ratchet labels. |
| Q3 | No vector files will be supplied. Use the fallback: self-consistency plus the algebraic identities of spec §4.3. Say so in the report, and list "check against Tor's vectors" as an open item for the external audit. |
| Q4 | Approved. Add `opt-level = 3` overrides for the cryptographic dependency crates you listed. Do not change any other part of the release profile. |
| Q5 | Approved as proposed. |
| Q6 | Approved: "full handshake" is the HLink exchange of HLD §7.1, composed as you listed. |
| Q7 | Binary units for every §17 size. |
| Q8 | Approved. `CLAUDE.md` now states it: §17 constants in `hp-wire/src/consts.rs`, §4 parameters in `hp-crypto/src/params.rs`. |
| Q9 | Approved: a checked-in Python conversion script; no `serde_json`. Tests must not need Python at run time. Check in the converted files and the original JSON's provenance. |
| Q10 | Fuzzing runs in **WSL** (the owner has enabled it; available after a reboot). Do not fuzz on Windows for acceptance. Build everything else first; run the fuzz targets in WSL as the last acceptance step. With WSL available, also build and run the test suite for `x86_64-unknown-linux-gnu` there, which upgrades that target from type-checked to tested; say so in the report. |
| Q11 | Approved: your models, report differences from T3, do not tune. |

## Notes

- **N1** is fixed in the HLD: the recovery key uses BLAKE3 derive-key (§5.5).
- **N2**: `BUNDLE_HOPS_INITIAL = 32`, provisional, added to HLD §17. The M0 parser still accepts any value.
- NAT class values and "address, port, relay node key" for anchors: accepted as proposed.
- The marked (⚑) decisions inside the spec are accepted as written: big-endian counter nonce; hybrid signature binding of label and whole public key; `hp-wire` verifying `bundle_id` itself; base64url link text and the QR carrying the same URL; `hp-wire` checking structure only for the manifest.
- The reuse of the X25519 half of an X-Wing key in session setup (HLD §6.1), which you flagged in spec §2.4, is a real question. Do not resolve it in M0; raise it at the top of the M1 spec.

## Reminder

Scope stays M0. Report with real command output, failures first. Do not commit unless asked.
