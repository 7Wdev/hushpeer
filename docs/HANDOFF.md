# Handoff — where Hushpeer stands and how to continue

Last updated: 2026-12-01 (UI session: round 6 (line wrapping, floating style chip, swipe-to-reply badge, layout caches, frame-time harness) merged into main; test build 5 with the owner; the UI branch claude/festive-shannon-hp24yx is deleted locally, its remote deletion is refused by the session proxy. Implementor: M3 acceptance. The final A1 missed the delivery gates; the bisect found (h), now being limited to M-frame links. PC↔phone, Wi-Fi off/on, crash points (16/16) and relay persistence pass. S7 spike (HQC, SLH-DSA) with the reference session.)

**This file must always be true.** Every agent updates it at every stopping point and before the last message of every session; the rule is in `CLAUDE.md` under "Keep the handoff current".

## What this project is

A serverless, post-quantum, mesh messenger in Rust for Android, iOS, Windows, Linux and macOS. The UI prototype exists (`crates/hushpeer-ui`, `-desktop`, `-mobile`). Everything beneath it is being built milestone by milestone from the design documents.

## The documents, in reading order

| File | What it is |
|---|---|
| `CLAUDE.md` | Rules every coding agent works under. |
| `HLD.md` | The design. §1.1 lists the owner's decisions D1–D20, which are final. §16 lists the milestones M0–M12 and their acceptance tests. |
| `docs/ALGORITHMS.md` | How each decision is computed, with the measurements behind it. |
| `docs/briefs/` | One task brief per milestone: `M0-foundation.md`, `M1-identity-store-session.md`, `M1-reference.md`, `M2-route-sim.md` (all done), `M3-link-node-api.md` (current). |
| `docs/spec/` | Per-milestone specifications written by the implementor and approved by the owner. |
| `docs/reports/` | The implementor's report per milestone, with real command output (`M0.md`, `M1a.md`, `M1.md`), and the reference session's `M1-reference.md`. |
| `docs/spikes/`, `spikes/` | Throw-away prototypes and their results. |
| `docs/ui/text-rendering.md` | UI text pipeline: right-to-left text, the 73 supported languages, styled messages, how to check them. |
| `docs/handoff/transcripts/` | Readable exports of the three working sessions (`orchestrator.md`, `implementor.md`, `reference.md`): what was asked and answered; tool output omitted. Regenerate with `docs/handoff/export_transcript.py` (usage in the file; the session logs are in `~/.claude/projects/`). Decisions the owner made through multiple-choice prompts appear only as their results in `HLD.md` §1.1 and the approval files. |

## How the work is organised

Two roles, normally two separate Claude sessions:

- **Orchestrator** (strongest model available): owns `HLD.md`, `docs/ALGORITHMS.md` and the briefs; answers the implementor's questions; reviews specs and results; writes the next brief. Changes design documents, never crate code.
- **Implementor**: executes one brief at a time under `CLAUDE.md`. Writes a spec, stops for approval, builds, proves, reports. Never changes a decision, constant or algorithm without asking.

The human owner relays between the two and makes product decisions. When the implementor asks questions, give them to the orchestrator; paste the orchestrator's answers back.

## Current state

- **Design**: complete for a first implementation. Decisions D1–D20 recorded.
- **M0 (foundation: `hp-wire`, `hp-crypto`, `hp-bench`)**: **complete and accepted** by the orchestrator on 2026-11-29. The orchestrator re-ran the tests, clippy and `hp-bench --check` on the desktop (all pass, same numbers as the report) and read `xwing.rs`, `sig.rs` and `labels.rs`. One hardening item was carried into the M1 brief (temporary copies of lattice private keys). Full results: `docs/reports/M0.md`.
  - Step 0, spike S4 (libcrux): done. `docs/spikes/libcrux-check.md`.
  - Step 1, spec: approved (`docs/spec/M0-approval.md`) and updated to match what was built (`docs/spec/M0-wire-and-crypto.md`, status and §0.2 list every answer and build clarification).
  - Step 2, build: done. `crates/hp-wire`, `crates/hp-crypto`, `crates/hp-bench`; fuzz projects `crates/hp-wire/fuzz` (11 targets) and `crates/hp-crypto/fuzz` (4 targets), each with `make_seeds.py`; KATs in `crates/hp-crypto/tests/vectors/` (`convert.py`, `PROVENANCE.md`); golden vectors in `crates/hp-wire/tests/vectors/` and `crates/hp-crypto/tests/vectors/hushpeer/`.
  - Step 3, acceptance: done within the owner's scoping. Tests green on Windows and on Linux (WSL); all KATs pass; clippy clean on the `hp-*` crates; 15 fuzz targets × 10 min seeded in WSL, no crash; `hp-bench --check` passes on the desktop and on the phone's core 7.
  - Known gaps, all accepted or reported (details in the report): Apple targets cannot even be type-checked on Windows (blake3 build script); the UI crates do not build in WSL without `libfontconfig1-dev`; vendor crates' tests do not compile (pre-existing); key blinding not checked against Tor's vectors; T3 round-robin column differs from the HLD.
- **M1 (`hp-store`, `hp-identity`, `hp-session`)**: brief `docs/briefs/M1-identity-store-session.md` (five orchestrator decisions; HLD §6.1 updated for the X25519 reuse).
  - **Step 0: done; stopped for decisions.**
    - Spike S5, SQLCipher: `docs/spikes/sqlcipher-check.md`, code in `spikes/sqlcipher-check/`. `rusqlite =0.43.0` with `bundled-sqlcipher-vendored-openssl` (SQLCipher 4.20.0, OpenSSL 3.6.3 linked statically) builds and passes open, write, reopen, wrong key and no key on Windows, WSL and the phone.
      - Windows needs Strawberry Perl and NASM, now installed on the original PC. Without NASM, OpenSSL silently builds with `no-asm` (table-based AES).
      - Commit cost at `synchronous=FULL`: about 0.93 ms on the desktop NVMe, 2.4 ms in WSL, 81 µs on the phone.
      - The phone has been cleaned up.
    - Sources: `docs/spec/M1-sources.md`. Double Ratchet rev. 4 (2025-11-04), PQXDH rev. 3 (updated 2024-01-23) and ML-KEM Braid rev. 1 (updated 2025-09-26), with the SHA-256 of each file.
      - **No test vectors are published.** Signal's SPQR repository is AGPL-3.0, like libsignal.
      - The specifications leave most KDF labels to the implementor, so "labels verbatim" cannot be followed literally.
  - **Step 0 answered** (2026-11-29): `docs/spec/M1-step0-answers.md`. Owner decisions: the ratchet is checked by an independent Python reference implementation (`docs/briefs/M1-reference.md`, to be run by a session that is not the implementor, after M1b is approved); the post-quantum ratchet is Signal's ML-KEM Braid on libcrux's experimental incremental API (exception written into HLD §4). Orchestrator answers cover labels, header encryption, the first ratchet key, old epochs, chunking (Reed-Solomon, 32 B pieces), nonces and storage settings. `HLD.md` §4, §6.1, §6.2, §13 and §16 (row M1) are updated.
  - **NEON check of answer O2: done.** `LIBCRUX_DISABLE_SIMD128=1` (all four libcrux crates honour it) removes NEON from the build. The incremental API then runs portable code on ARM, shown by the symbols in the phone binary. The incremental and one-shot results were identical on 1000 seeds on the phone, and the timings are recorded. It is meant to be set through `.cargo/config.toml [env]`, which was tested. The workspace file is not written yet; that comes with the build. libcrux's verification status file has no row for the incremental code, so its status is "not stated". Full results: `docs/spikes/libcrux-check.md`, addendum of 2026-11-29; code in `spikes/libcrux-neon-off/`.
  - **Step 1a: done.**
    - Spec `docs/spec/M1a-store-and-identity.md`, status "approved", with C1–C6 and the Q1–Q8 answers applied (`docs/spec/M1a-approval.md`).
    - Two later build edits are recorded in the spec:
      - two `flood_state` columns for the 24 h work floor;
      - §9.1 step 7, which repeats normalisation until stable (a fuzzer finding).
  - **Step 2, first half: built and tested.**
    - Crates: `hp-platform` (`KeyVault`, in-memory and passphrase vaults), `hp-store` (SQLCipher, sealed columns, migrations, relay quotas, NASM build guard) and `hp-identity`.
    - The `hp-crypto` carry-over items: libcrux temporaries wiped; aarch64 guard; `.cargo/config.toml` with `LIBCRUX_DISABLE_SIMD128` and `LIBSQLITE3_FLAGS`.
    - M1a wire types and the ten §17 constants, also added to HLD §17.
    - Results: `docs/reports/M1a.md`.
      - Tests pass on Windows and WSL; clippy is clean on all six `hp-*` crates.
      - 8 of 9 new fuzz targets ran 10 min with no crash. `normalize_name` crashed (idempotence); it is fixed, with a unit test, and the 10 min re-run found nothing.
      - Phone core 7: `hp-bench --check` passes, the M1a rows are measured, and the phone is clean.
    - **Not done in M1a:** requests are tested with a stub setup opener (the real session setup is M1b). The X25519 narrow functions and the incremental ML-KEM wrapper are specified in M1b and come with `hp-session`.
  - **M1a report accepted** by the orchestrator (2026-11-29). Owner decision on the work cost: constants stay (`w = 5..12`), HLD §5.3 text corrected to the measured cost.
  - **Step 1b: done.** `docs/spec/M1b-session.md` is marked **approved**, with C1–C8 and the answers of `docs/spec/M1b-approval.md` applied. The M1a §6.3 bundle-hash line is removed.
    - New sizes: invite setup 4 847 B; contact request 4 877 B, still 13 bundles; contact setup 2 751 B.
    - Two additions made while applying C8 are marked *(C8 detail)* in §13.4–§13.5: harness behaviour (no automatic traffic, the order of re-sent setups, held envelopes, how invite setups are processed in scripts) and the record order inside a transcript. Byte-identical transcripts need both. The orchestrator should confirm them.
    - **The reference session (`docs/briefs/M1-reference.md`) may start now.**
    - **Four spec corrections were made after approval, while building** (the reference must follow them; all marked in the spec):
      - §5.3 "Skipped keys first": a stored skipped key wins whatever header key opened the header (DR §4.6 order);
      - §6.3: an envelope enters the seen set only when consumed (`ok` or `held`); failed ones may arrive again;
      - §7.1: an Inline body, and a non-empty Setup body, must be exactly one valid content object (no trailing bytes);
      - §13.3: `<line>` is the 1-based line number in the script file, comments and blank lines counted.
    - The M1a schema (§3.2) was amended for M1b §12 (session columns, outbox of 408 B envelopes, new tables, `engine_state`).
  - **Step 2, second half: built.** `crates/hp-session` (with `fuzz/`), the M1 harness (`testkit` feature, `docs/spec/m1-scripts/` with 20 scripts and `gen.py`), the hp-crypto additions, the M1b wire types and constants (also in HLD §17), M1b benchmarks in `hp-bench`.
  - **Step 3: run; stopped for the orchestrator.** Report: `docs/reports/M1.md`, failures first.
    - **One test fails:** `crates/hp-session/tests/security.rs` `post_compromise_recovery_windows`. Classical healing takes 2 round trips when the compromise is right after setup, against the "one round trip" of M1b §15; it is 1 round trip from any later point. The report proposes a wording change; the test was left asserting the current text.
    - **The 20 Rust transcripts are 106 MB** (`crates/hp-session/tests/transcripts/`), mostly `ORDER` records. Decide how to store them before committing.
    - Everything else passes: exchange 10 000 × 5 seeds; forward secrecy; post-quantum healing 6–10 messages; C5 convergence; blocking; kill and restart at all 408 persist points (816 runs); invites with the real setup; vectors; clippy on all seven `hp-*` crates; Windows and WSL test runs. Eight fuzz targets × 10 min (6 in hp-wire, receive_envelope and stored_state in hp-session) found no crash. Benchmarks were measured on the desktop and the phone (core 7, cores 0–1); the phone is clean.
    - Deviations to confirm: one sealed blob per device for persistence (it grows with history, 40 KB at 300 messages; to be split with `hp-node`); skipped keys inside it; `dk` stored as a 64 B seed; `hp-session` depends on `hp-identity` only behind the `opener` feature.
    - The Rust transcripts are written. **The byte-for-byte comparison with the reference transcripts has not been done.**
  - **Reference (brief M1-R): built and run; waiting for the orchestrator's comparison.** Report: `docs/reports/M1-reference.md`. It was written without reading `crates/` or `spikes/`.
    - Code: `reference/session/` (Python; see its `README.md`; `cryptography` 50.0.2, `blake3` 1.0.11, venv in `reference/session/.venv`, git-ignored).
    - `kat.py` passes: ACVP ML-KEM-768 keyGen, encaps (also through `encaps1` + `encaps2`), decaps and key checks; X-Wing -11 ×3; the RFC vectors.
    - Transcripts: `reference/transcripts/*.hpt`, 20 scripts, 106 MiB. They are deterministic, and every scenario of the brief behaves as its script intends.
    - **Ten spec questions** are in `reference/QUESTIONS.md` (Q-R1 to Q-R10). None blocked the work. The reference took a reading for each and lists the transcripts it affects. Q-R7 (what `pq_epoch_<e>` holds) touches every transcript; Q-R1 to Q-R6 touch `skip_limit`, `skipped_expiry` and `pointer_content`.
    - The ACVP vectors were fetched from NIST rather than read from `crates/hp-crypto/tests/vectors/` (Q-R10.4).
  - **Orchestrator comparison: done** (`docs/spec/M1-review.md`). Every key, body ciphertext and content object is identical in all 20 scripts. Three mismatches, the reference matching the spec text in all three:
    - header nonce: the spec text was wrong, the Rust right (D1, the reference changes);
    - `RECV`/`MSG` record order (D2) and `seen_envelope` expiry at `tick` (Q-R3): the Rust changes.
  - Also decided there: all ten reference questions (D3), hashed `ORDER` records (D4), transcripts not committed and checked by SHA-256 instead (D5), the classical healing wording (D6, a spec change, not a code change), the post-approval corrections confirmed (D7), and persistence (D8: the blob is accepted for M1, but the key-deletion checkpoint and an on-disk test are required now).
  - **Implementor, round 2 (D1–D8 applied): done; stopped for the orchestrator.** Report: `docs/reports/M1.md`, section "Round 2", failures first.
    - Spec: D1–D8 and the Q-R answers are folded into `docs/spec/M1b-session.md`, each marked *(D<n>)* / *(Q-R<n>)*. Q-R8 and Q-R10.1/.3/.4/.6 are recorded only as "confirmed", in new §0.2a: their text is in `reference/QUESTIONS.md`, which the implementor does not read. The orchestrator should add it.
    - Rust:
      - D2 (`RECV` before `MSG`), Q-R3 (`tick` purges `seen_envelope` and the 72 h limits, no lazy checks), Q-R10.2, Q-R10.5, D4 (hashed `ORDER` + `FINAL`), D5 (SHA-256 check against `transcripts.sha256` when it exists), D6 (assertion).
      - D8: `hp_session::store::commit` with the checkpoint; on-disk test `crates/hp-session/tests/deletion.rs` on the unencrypted test store (`hp-store` feature `insecure-plain-for-tests`, dev-dependencies only).
      - Also: the `PQ_UNSEALED_CHAINS_MAX` cap was missing; it is now implemented, though no test reaches it. Held chunks got their §6.5 limits. Device blob format `0x02`.
    - Results:
      - all M1 tests pass on Windows and WSL; clippy clean;
      - `receive_envelope` (281 554 runs) and `stored_state` (1 681 408 runs) × 10 min in WSL, no crash;
      - transcripts regenerated, 15.4 MB in the git-ignored `crates/hp-session/tests/transcripts/`; the test prints their SHA-256.
    - **`docs/spec/m1-scripts/transcripts.sha256` is not written** (it is written once both sides agree).
    - **Open for the orchestrator:**
      1. `engine_state` grows without bound: about 2.85 MB per device after 10 000 messages, 90 % of it the graph, rewritten on every commit. D8 asked that it not grow without bound.
      2. A deleted key can stay on disk until the next checkpoint (1 s rate limit, no timer).
      3. The Q7 `secure_delete = OFF` control cannot show the bytes (the pages are reused), so the test's control is a commit inside the rate limit.
      4. Benchmarks were not re-run.
  - **Reference, round 2 (D1, D3, D4 applied): done.** Two runs identical; hashes in `reference/transcripts.sha256`; report updated.
  - **Orchestrator, round 2: all 20 transcripts are byte-identical** between Rust and Python (`docs/spec/M1-review.md` §2a). The remaining Q-R answers are written into M1b §0.2a. Decisions: D9 (move the graph and `seen_envelope` out of `engine_state` now, so it stays bounded) and D10 (a key superseded inside the 1 s checkpoint limit is wiped on the next `tick`, and on close or background).
  - **Implementor, round 3 (D9, D10): done; reported to the orchestrator.** Report: `docs/reports/M1.md`, section "Round 3", failures first.
    - D9: graph and `seen_envelope` are rows. `engine_state` is 2.3–19 KB per device after 10 000 messages (it was 2.85 MB).
    - D10: `hp_session::store::tick` and `background`, with the test.
    - Q-R8: the skipped-key cap was missing and is now implemented and tested.
    - `docs/spec/m1-scripts/transcripts.sha256` is written; the orchestrator confirmed it equals the reference's. The transcript test requires it.
    - All tests pass on Windows; clippy clean; both session fuzz targets 10 min in WSL, no crash; desktop benchmarks re-run.
    - **Skipped:** the phone benchmark (the phone was not on adb) and a Linux test re-run.
    - Sending a text costs two commits (step, then outbox release): about 1.9 ms on the desktop.
  - **M1 accepted by the orchestrator (2026-11-29).** Rust and Python transcripts are byte-identical on all 20 scripts (`docs/spec/m1-scripts/transcripts.sha256`). D9 and D10 are met: `engine_state` stays 2–19 KB after 10 000 messages, and superseded keys are wiped within 1 s. The final full crash test (Windows) and the Linux tests pass on 0de7104. Deferred: the phone benchmarks (open item 10).
- **M2 (`hp-sim`, `hp-route`)**: brief `docs/briefs/M2-route-sim.md`.
  - **Step 0: done and answered.** Report: `docs/reports/M2-step0.md`; answers (binding): `docs/spec/M2-step0-answers.md` (chunks unacknowledged, symmetric verified ack exchange, ack expiry from the held bundle, fragment ack secrets). HLD §6.5 and §8.4 and ALGORITHMS §3 and §4.1 are updated.
    - The spike did not build as checked in (no `[workspace]` table); fixed. A `trace-hash` mode was added.
    - `final` reproduces every A1 number of ALGORITHMS §0.1 exactly; two runs are identical.
    - `crates/hp-sim` (new) holds the ported trace generator (`model.rs`). Its contact-trace BLAKE3 equals the spike's for all six A1 traces, on Windows and Linux (`tests/port.rs`).
    - **Decision 5 (acks) has two flaws:**
      - content chunks are shared by all recipient devices: more than 4 routing tags, and one device's ack would purge them for all;
      - ALGORITHMS §3 step 2's per-peer and Bloom-filter ack exchange cannot work with rotating link identities, and cannot carry verifiable acks.
    - Two gaps: an ack needs an expiry, and junk acks can flush the ack table.
    - The report proposes fixes. The spec waits for the orchestrator's decisions.
  - **Step 1 (spec): written; stopped for approval.** `docs/spec/M2-route-sim.md`, status "draft for approval".
    - Deviations listed in its §0.1: mailbox tags per bundle rather than per copy (spray copies are identical bytes); the production heard sketch and positions differ from the spike's; cases L and G are new against the spike; acks by exchange, not gossip.
    - Reading R1: the chunk device tag rotates by chunk index.
    - Questions ⚑ Q1–Q12 in its §0.3, among them: the Bluetooth budget per link or per device; route messages in frame type 0x05 with a channel byte; `ack_secret` in the wire tap; the sim postage minimum; the eviction rank.
  - **Spec approved** with C1–C5 (`docs/spec/M2-approval.md`), amended by E1–E4, F1–F3 (`M2-run1-answers.md`, `M2-run2-answers.md`; spec §16–§17).
  - **M2 accepted by the orchestrator (2026-11-30).** Report: `docs/reports/M2.md`. Final rules:
    - **F3:** case G costs a spray token;
    - **(7):** a carrier keeps its last copy after case D;
    - **G1:** no revisits (`SUMMARY_RELEASED_S` = 6 h);
    - **G3:** the heard sketch is unfolded at 2^15 on every link.

    All are in ALGORITHMS §2 and §4.2 and in HLD §17. Final A1 (delivered / tx per message):

    | Devices online | Result | Gate |
    |---|---|---|
    | 0 % | 98.3 / 29.0 | ≥ 97 % at ≤ 35 |
    | 30 % | 99.5 / 25.1 | ≥ 98 % at ≤ 27, relaxed from 25 by the owner |

    - Checks 2–5, 9 and 10 pass. Check 6 (2 000 devices): budgets hold, with 64.7 % delivered at 46.9 tx/msg (open item 9a).
    - Fuzz is clean, the tests pass 172/172 on Windows and Linux, and clippy is clean.
    - No frame-version bump: the route wire has not shipped.
    - Rerun: `cargo run --release -p hp-sim -- a1 --seeds 1,2,3 --online 0,0.1,0.3 --mode all --acks both` (about 30 min); `-- scale --devices 2000` (about 100 min). The sim-only diagnostic flags are off in production, pinned by `RouteParams::production()`.
- **Git:** committed and pushed to `main` regularly by the orchestrator, including both sessions' work and this file. Transcript outputs are git-ignored (D5).

- **UI workstream (separate from the milestones; owner request, 2026-11-30): multilingual text and styled messages.** Built and tested; merged into `main` on 2026-11-30 with the owner's approval. Follow-ups merged into `main` on 2026-11-30 (Next action 4): the Windows right-to-left fix; the composer toolbar that folds (row, 2 × 2 grid, column) with spring motion; and bundled expressive fonts per style matched across Latin, Cyrillic, Greek, Hebrew, Arabic, Devanagari, Bengali, Tamil and Thai, with black faces for Georgian, Armenian and Ethiopic (`crates/hushpeer-ui/assets/fonts/fx/`, 57 OFL fonts, 7.1 MB; `build.py`, `PROVENANCE.md`), checked on the style matrix preview. Design note: `docs/ui/text-rendering.md`.
  - Root cause of the Arabic/Hebrew bugs: GPUI's Windows backend drew right-to-left glyph runs mirrored (composer input, bubbles, previews). Owner approved a patched copy: `vendor/gpui-pre-windows` (only `src/direct_write.rs` changed, marked `Hushpeer patch`; `HUSHPEER_PATCH.md`), wired in by `[patch.crates-io]` in the root `Cargo.toml`.
  - The old `rtl_shaper` (visual reordering plus Arabic presentation forms) is removed: it only worked on Windows and reversed text a second time on Linux, Android and macOS (seen in a headless Linux screenshot). Text now stays in logical order everywhere. New: `bidi.rs`, `paragraph.rs` (`BidiParagraph`, because GPUI's own wrapper garbles wrapped RTL lines on every platform), `fx_text.rs` (`FxText`, the styled-text element: emoji in every effect layer, never italicised; pixel-snapped 16-direction rims; grayscale AA). Rewritten: `funky_type.rs`, the font table in `lib.rs`.
  - `hushpeer-core`: `ScriptKind` now has 33 scripts; `SUPPORTED_LANGUAGES` lists 73 languages; two new styles, `Glitch` and `Rainbow` (wire codes `glitch`, `rainbow`; older clients decode unknown codes as Neon).
  - Third round (owner request): context-aware writing direction and a new composer. `hushpeer_core::bidi_intent` infers each paragraph's direction from its matrix language (function words, prefixes, punctuation, word balance) plus the conversation's recent direction, with a logistic model trained in Rust on a generated corpus: 100 % on 86 held-out hand-labelled messages, against 38.4 % for UAX #9's first-strong-letter rule and 97.7 % for a 40 % word ratio. It also isolates embedded phrases, numbers, links and codes at display time. The composer is now `SmartInput` (`crates/hushpeer-ui/src/smart_input.rs`): it lays out text like the bubble, grows to 6 lines then scrolls with a scrollbar, has a bidi-aware caret, and Backspace removes one diacritic at a time. Every Arabic and Hebrew diacritic is supported; rare marks (cantillation, Quranic) use mark-complete fonts (Noto Sans Hebrew, Amiri; 21 bundled fonts, 2.8 MB). Design note: `docs/ui/bidi-intent.md`. Verified on Linux, including typing Arabic, Hebrew and English with `xdotool`; Windows type-checked only. Merged into `main`. Fourth round: the context-menu dimming covers only the chat card, with its rounded corners (not the header or title bar); tapping a video or voice message no longer opens the message menu (the long-press timer is now cancelled by a capture-phase mouse-up, and media controls cancel it too).
  - Desktop preview menus for checking: `funky-showcase-styles`, `funky-showcase-mixed`, `funky-showcase-world-<n>`, `chat-showcase-world`, `composer-ar|he|mixed`, plus `--window-size=WxH`.
  - Verified on Linux: `cargo test -p hushpeer-ui -p hushpeer-core` (13 + 8 pass), clippy shows no findings in the changed files, and headless screenshots of all preview menus, light and dark. Type-checked for Windows: `cargo check -p hushpeer-desktop --target x86_64-pc-windows-msvc` and `cargo check -p gpui-pre-windows --target x86_64-pc-windows-msvc --tests`. **Not run on Windows, macOS or a phone.**

## Next action

The three sessions run on one machine and talk directly with `SendMessage`: the orchestrator is `orch`, the others are `implementor` and `reference implementor`. If those sessions are gone, start new ones with the prompts below.

0. **Implementor, M3 build in progress** (spec approved with K1–K2, `docs/spec/M3-approval.md`; HLD §6.5, §7.1, §14, §16, §17 updated).
   - **Checkpoint 1 passed (PC↔phone `hp-link`):**
     - mDNS discovery with no address: link up in 1.05 s;
     - 1 000 frames in order each way; RTT median 10 ms;
     - 50 000 bulk frames each way at about 170 Mbit/s;
     - both sides rotated mid-run with 200/200 frames in order;
     - the tap shows only 1 252 B datagrams on both ends.

     The example is `crates/hp-link/examples/lan_test.rs`.
   - **Built and tested:**
     - `crates/hp-link`: envelope, identity, TLS, masked socket with hold, QUIC, mDNS, manager, tap, `OsRng`. 13 tests, among them: no loss at the switch, uniformity and independence of the masked bytes, no SNI, classical-only refused, duplicates, rotation.
     - `hp-platform` LAN hooks (`DefaultLanInterfaces`, K2; `Multicast`).
     - `hp-crypto` `keyed_xof` plus the link labels.
     - The M3 constants in `consts.rs`.

     As-built notes are in spec §13.
   - **Since checkpoint 1:**
     - Persistence split done. The M1 crash, deletion and transcript tests pass.
     - Wire additions (`0x0A`, `0x0B`, dtype `0x05`, fragment `0x03`).
     - `hp-session`: request hand-off, invite-bundle events, `send_ack`, `send_ephemeral`.
     - `hp-identity` accessors.
     - `hp-route`: extra tags, contribution, `links_for_tags`, and router fixes (a)–(c) of spec §14. A1 re-run passes.
     - `crates/hp-node` (engine, view rules, policy, outbound, API types): `tests/two_nodes.rs` passes. Single-use invite over the LAN → contact in about 7.5 s → chat both ways.
   - **Debugging aid:** set `HP_NODE_TRACE=1` (stages and counts only).
   - **§6.5 tests (all pass):**
     - View-rule unit tests, 10/10 (`cargo test -p hp-node --lib`).
     - `crates/hp-node/tests/two_nodes.rs`: `invite_contact`, `message_features_end_to_end` (reply, reaction, edit, refused and accepted delete, forward with a new id, read receipts both ways, typing with no bundle built (via `Command::Stats`), the disappearing timer reaching the peer) and `receiver_makes_no_request_for_a_link_preview`.
   - **Flaky first contact: fixed.** Cause: summary-vector Bloom false positives on fresh own bundles, which then waited for the 30 s re-evaluation. Router fix (d), then (e) at the orchestrator's request (no re-send on a link before a newer summary). Both are in spec §14 item 4, with the timings: 10/10 contacts in 5.0–7.3 s; 26–40 refused duplicates per run (150–268 before (e)). Diagnostic `Router::why_not(link)` is printed in the `HP_NODE_TRACE` "after own" line.
   - **Built since:** the link-preview fetcher (`hp-node/src/preview.rs`, `tests/preview.rs`), `crates/hp-api` (`tests/headless.rs`: two nodes through commands and events only, restart, wrong passphrase), `crates/hp-cli` (`tests/cli.rs`: two processes chat; the D17 test). Spec §14 items 7–10, with the deviation "no hyper". Clippy clean on hp-identity, hp-link, hp-route, hp-session, hp-node, hp-api, hp-cli. Dead code removed.
   - **UI seam: removed from M3 (owner decision, 2026-11-30).** A prototype was built, run live against `hp-cli` and then reverted: `hushpeer-desktop/Cargo.toml`, `src/main.rs`, `src/engine.rs` (deleted), `hushpeer-ui/src/app.rs`, `src/lib.rs` restored with `git checkout --` after checking that their diffs held only the seam; its two screenshots deleted. No UI file differs from `main` now. Design notes kept in spec §9 for a later milestone. Do not touch UI crates in M3.
   - **Policy tests pass** (spec §14 item 11), plus `a_reusable_invite_serves_a_second_opener`.
   - **Checkpoint 2 accepted** and committed by orch (972a142). Since then, uncommitted:
     - **Router** (`crates/hp-route/src/router.rs`), all orch-approved:
       - (f) foreign bundles decided when their mix delay ends (`arrived`, `queue_now`);
       - (g) `Input::SetSharedTags`: a consumed invite bundle stays in the relay store for other openers;
       - (d′) the summary test is skipped for foreign bundles that arrived after the summary;
       - (e) completed: a newer summary re-queues what it unblocks (`requeue`);
       - (h) "sent since" entries expire after 5 s (`SENT_SINCE_EXPIRY_MS`).
       - Diagnostic `why_not_all`, printed every 5 s under `HP_NODE_TRACE`.
     - **hp-node:** `SetSharedTags` sent with the extra tags. Receiver `graph_pos` rewritten after out-of-order arrivals (`Live::reorder`; it failed the PC↔phone order check before).
     - **hp-link:** `frames.rs` (pure `seal_frame` / `open_frame`, used by `QuicLink`); fuzz crate `crates/hp-link/fuzz` (`masked_datagram`, `link_frame_stream`).
     - **hp-node:** fuzz crate `crates/hp-node/fuzz` (`preview_html`).
     - **Tests:** `a_relay_that_opened_an_invite_carries_it_on` (orch's (g) test).
   - **Chain timings** (5 runs each, before (h)): paused relay, contact after B resumes 17–19 s typical, outliers 39–48 s; (g) test 11–13 s typical, one 70 s.
     - Outlier causes from the traces: (1) a summary Bloom false positive on an own fragment created before the peer's summary (not covered by (d)/(d′)), cleared at the next summary after about 30 s; (2) in one (g) run B neither stored nor refused C's request fragments during its own join. Not determined from the logs; candidate: frames on a link being closed.
   - **A1: gates MISSED with (d)–(h)+(d′).** BtDevice/production: 94.7 % / 28.6 tx (0 %), 96.6 % / 28.8 (10 %), 97.1 % / 22.1 (30 %). Gates: 0 % ≥ 97 % at ≤ 35; 30 % ≥ 98 % at ≤ 27. With (d)+(e) alone it was 98.5 / 99.2 / 99.3 %.
     - Orch's decision: bisect (d′), (f), (h) and the (e) re-queue on the 0 % row; a change that hurts A1 doesn't ship as is; then propose a fix that keeps the LAN gain. (g) is node-only and cannot affect the simulation.
     - The flags are `RouteParams::m3_dprime/m3_f/m3_h/m3_e_requeue` (production on) and `hp-sim a1 … --m3-off dprime,f,h,erq`.
     - Bisect output: `/tmp/bisect.txt`. The baseline reproduces 94.7 %.
   - **Android `hp-cli`:** built in WSL with `~/android-m3.sh`, copy in the session scratchpad (NDK r28c, rsync to `~/hp-m3`, excluding `reference/`). On Windows, SQLCipher's vendored OpenSSL needs a Unix Perl plus `make`, so it is not built there. adb is wireless and gets a new port after every Wi-Fi toggle (last: 10.0.0.22:41893); ask the owner via say.sh.
   - **PC↔phone 100 each way (spec §10.2 item 1): PASS** in 4 runs: 100/100, exactly once, graph order = send order on both sides; contact 5.6–33.1 s.
     - Latency p50 0.4–4.7 s. p95 26–29 s before (h) and 8–15 s after; reported, not tuned.
     - Cause of the tail: token refusals at the receiver. (h) raised duplicate refusals at the PC from 14 to 80–233 per run.
     - Driver: `pcphone.py`.
   - **Wi-Fi off/on: PASS** (re-run on 2026-11-30, 23:13): 10/10 each way queued while off, delivered exactly once, in order on both sides.
     - Wi-Fi was off 112.3 s; link loss detected after 39.2 s; link back 64.6 s after Wi-Fi on; delivery within 1 s of the link coming back.
     - The 64.6 s recovery: by code reading, the redial backoff (up to `LINK_RECONNECT_MAX` 30 s) is not reset when mDNS re-resolves a known peer. To report to orch with a proposal; no tuning.
     - Driver: `wifi.py` (the phone node runs detached; cleanup kills by PID; PC events recorded locally).
     - Phone leftovers to clean: `/data/local/tmp/hpw-*`, the `hp-cli-m3` process, `/data/local/tmp/hp-cli-m3`.
   - **Relay persistence (spec §5.2), built after checkpoint 2, accepted by orch:**
     - `Router::persist_changes` (a diff at commit; a deviation from per-mutation `Output::Persist`) and `Input::Restore`;
     - `RelayStore::apply` (one transaction) and `items`;
     - the engine writes the relay DB after the main commit and restores at start.
     - Test `hp-api` `a_carried_bundle_survives_the_relays_restart` passes.
   - **Crash points (spec §10.7): 16/16 PASS** (`cargo test -p hp-node --release --features crash-points --test crash`): C holds exactly A's committed messages, each once, in order.
     - Points covered: main commit k (A, B, C), before the relay commit (B), before `BundlesBuilt` (A).
     - Four mid-send cases for A (main commit 8, 12, 16, 24) were just added; not run yet.
   - **Fuzzing (WSL, 10 min each):** `masked_datagram` 59 M runs, `link_frame_stream` 19 M, `content_object` 222 M, `device_message` 208 M: no findings.
     - `preview_html` found a bug: a title truncated right after a separator ended with a space. Fixed in `preview.rs::clean`, regression test `truncation_leaves_no_trailing_space` with the input in `crates/hp-node/tests/vectors/`.
     - The re-fuzz is running (`fuzz-preview.sh`).
   - **Clippy clean on all 13 hp-* crates** (2026-12-01).
   - **Not done yet:**
     - §10.6 benchmarks (most need the phone);
     - tap checks (§10.3);
     - workspace tests on Windows and WSL;
     - `docs/reports/M3.md`;
     - the as-built spec entries for (f) to (h), (d′), persistence, crash points and the graph_pos fix.
   - **Live progress:** use `tools/live/run.sh` and `tools/live/say.sh` (orchestrator request).
   - **`TOKEN_RATE_LAN`:** not added (orchestrator decision).
1. **Implementor, M3 step 0** (sent 2026-11-30). Brief: `docs/briefs/M3-link-node-api.md`. Step 0 is spike S6 (`spikes/quic-lan/`): post-quantum QUIC between the PC and the phone, fixed-size datagrams, mDNS from `adb shell`, aws-lc-rs builds. It reports to `orch` before the spec.

```
M2 is accepted. Read CLAUDE.md, docs/HANDOFF.md and docs/briefs/M3-link-node-api.md, and do step 0 (spike S6). The phone is on adb. Report to the orchestrator (session "orch") before writing the spec. Do not commit.
```
2. (none)
3. **Reference session:** idle.
4. **Owner, UI workstream: rounds 4 to 6 are in `main`; builds 3 to 5 are with the owner.** Merged on 2026-11-30 with the owner's approval, from branch `claude/festive-shannon-hp24yx` (commits `8e422b4` Windows right-to-left fix and CI, `9c30fc3` its measured numbers, `aa581fb` folding composer toolbar and centred style chip, `a5d4587` matched styled-text fonts, wave and emoji changes, style matrix preview).
   - The Windows fix is verified: `.github/workflows/windows-text.yml` run 46468875962 passed all 22 tests of `gpui-pre-windows` on a GitHub Windows runner and measured the cause (`vendor/gpui-pre-windows/HUSHPEER_PATCH.md`); the owner's test build 2 shows Arabic again.
   - The composer and style changes are verified on Linux only (unit tests, headless screenshots with typed input, every style in 20 languages on `--preview-menu=funky-matrix-<0..4>`, `docs/ui/screenshots/style-matrix-*.png`); `cargo check --target x86_64-pc-windows-msvc` passes. Test build 3 (`Hushpeer-Windows-test-3.zip`, MinGW cross-build of `a5d4587`) was handed to the owner and has not been run on Windows.
   - *Round 5, merged into `main` on 2026-11-30 with the owner's approval (commits `f48ae46` caret, `2d1a86a` press effect; owner requests after build 3):* the composer caret in mixed-direction text (`crates/hushpeer-ui/src/smart_input.rs`: `Affinity` Before/After/Typed, `attached_glyph`, `typed_run_end`, `visual_step`, wrap-aware `line_index`, direction flag in paint; tests `caret_tests`), and the button-group press effect in the row, grid and column (`composer.rs`: `composer_tool_probes` in `app.rs`, `toolbar_grid_deltas`, `PRESS_RATIO`, test `a_held_tool_grows_across_its_row_and_along_its_column`; owner-approved change to `vendor/gpui-kit-material/material/src/components/toolbar.rs` and `mod.rs`, documented in `vendor/gpui-kit-material/HUSHPEER_PATCH.md`). Docs: `docs/ui/bidi-intent.md` section 4, `docs/ui/text-rendering.md`, screenshots `docs/ui/screenshots/composer-caret-*.png`, `composer-press-group.png`. Verified on Linux (unit tests; typing the owner's sentence "تجربة الكتابة مع انجليزي hello madam بل" and deleting into "madam" with xdotool; holding tools in each layout); `cargo check --target x86_64-pc-windows-msvc` passes. Test build 4 (`Hushpeer-Windows-test-4.zip`) was handed to the owner, not run on Windows.
   - *Round 6, merged into `main` on 2026-11-30 (owner asked to push, merge everything to `main` and remove the branch):* line wrapping (`FxText` and `BidiParagraph` answer min-content by breaking as narrowly as possible and re-lay-out for the final width; styled messages capped at bubble width, `render_funky_word(.., max_width)`; preview `chat-showcase-long`); the style chip floats onto the input's top edge when the toolbar folds (`composer.rs`); swipe-to-reply only towards the chat's middle (`app.rs` `swipe_sign`) with a new drawn badge beside the bubble (`timeline.rs` `swipe_reply_badge`); performance: `layout_cache.rs` (LRU caches for `BidiParagraph` and `FxText` layouts), a composer layout memo, and the preview-only frame-time harness `--preview-menu=perf-<plain|styled>-<seconds>` with `perf_spans.rs`. Measured here (CPU ms per frame, mean / p99, scrolling 4000 messages): plain 10.3 / 16.1 before, 7.1 / 10.8 after; half styled 8.7 / 14.2 before, 6.3 / 10.8 after; this workstream's code is about 0.4 ms of a frame, the rest is the whole-window re-render (`docs/ui/text-rendering.md`, "Performance"). Test build 5 (`Hushpeer-Windows-test-5.zip`) was handed to the owner, not run on Windows.
   - *Next:* hear what builds 3 to 5 show on Windows (folding toolbar, press effect, caret in mixed Arabic/Hebrew + English, wrapping, swipe badge, the matrix pages, and `hushpeer-perf.txt` from `--preview-menu=perf-styled-20`); fix what they reveal. A further speed-up would split the sidebar and timeline into their own cached GPUI views so a scrolled frame stops re-rendering the whole window (not started). Cross-build command: `vendor/gpui-pre-windows/HUSHPEER_PATCH.md`. The UI branch `claude/festive-shannon-hp24yx` was removed after the round 6 merge (see the merge note below if the remote deletion was refused).

## Open items the next people must know

1. **Hole-punching through the DHT is unproven on real networks** (spike S1 in `HLD.md` §16). Run it before M4; it is the result most likely to change the design.
2. **Bluetooth across Android, iOS and Windows** (spike S2) and **Tor onion hosting on a phone** (spike S3) are also unproven.
3. **X25519 half of an X-Wing key is reused for Diffie-Hellman in session setup** (decided: allowed under the conditions in `HLD.md` §6.1 and the M1 brief). It has no published analysis; it must be on the external audit's list. If the audit objects, the fix is a separate X25519 key in the manifest and prekey record (a wire change).
3a. **Signal publishes no test vectors** for the Double Ratchet, PQXDH or the ML-KEM Braid (`docs/spec/M1-sources.md`). Decided by the owner: an independent Python reference implementation, cross-checked byte for byte (`docs/briefs/M1-reference.md`). It only works if the two implementations stay independent: different sessions, neither reads the other's code. libsignal and SPQR (both AGPL) may not be used.
3b. **The ML-KEM Braid runs on libcrux's experimental `incremental` ML-KEM API** (owner accepted; HLD §4 exception).
   - NEON is disabled for the whole build (`LIBCRUX_DISABLE_SIMD128=1`), so ARM runs portable code. HLD §4 now states the narrower exception and the real proof status.
   - libcrux's verification status of the incremental code: not stated (its status file has no row for it).
   - Its status table also shows partial proofs in generic modules the one-shot API uses (`ind_cpa` 0/21, `sampling` 0/5). That is weaker than HLD §4's "ML-KEM is verified end to end".
   - All on the audit list.
3e. **libcrux key types do not wipe themselves** (no `Drop`, no zeroize). The temporaries in `hp-crypto` must be wiped explicitly (M1a §0.2). The incremental `KeyPairBytes` cannot be wiped at all; that residual is on the audit list. Since D8, the Braid's decapsulation key is stored only as its 64 B seed (`DecapsKey`, zeroized), so `KeyPairBytes` exists only transiently inside `mlkem_incremental` calls.
3f. **Requester identity in invite setup** (M1a Q4, decided). M1b must encrypt the requester's DIK public key and device id inside every setup message; otherwise anyone holding a public reusable link can link one requester's requests.
3g. **A contact request proves no account identity** (M1a approval C1). The claimed `account_id` is checked only when the requester's manifest arrives; until then the contact is provisional. Any later code that acts on a requester's id before that point must treat it as a claim.
3h. **A restored device with a clock behind an old manifest's version loses to that manifest** (M1a approval C5). M1b defines the "stale version" report that lets it rebuild higher.
3i. **Request work cost** (decided): constants unchanged; measured 0.93 s on a phone's fast core at `w = 5`, about 2 min at `w = 12`. HLD §5.3 corrected.
3j. **Envelope type is visible to relays** (M1b Q3, accepted for M1, in HLD §14): ratchet message vs setup fragment vs content chunk, and a multi-bundle object's size. M2 revisits. The piece-count leak (Q2) was removed by C1.
3l. **Classical post-compromise window right after setup is two round trips** (decided, M1-review D6): the spec states it and the test asserts it.
3m. **Session persistence is one sealed blob per device** (`engine_state`, M1-review D8), accepted for M1 only. It must be split into the M1b §12 tables in `hp-node`.
   - Since D9 the graph and `seen_envelope` are rows. The blob holds only the per-session state, held items and fragments: 2.3–19 KB per device after 10 000 messages.
   - Key deletion (D8, D10): every commit runs the checkpoint policy. One held back by the 1 s limit runs at the next `hp_session::store::tick`; `background` and close checkpoint at once.
   - **Sending costs two commits** (the step, then the outbox release): about 1.9 ms per text on the desktop NVMe. Accepted for M1 by the orchestrator (2026-11-29). Batching releases is left to `hp-node`.
3n. **Transcripts are regenerated, not committed** (D5): about 15 MB per side with hashed `ORDER` records (D4). Their SHA-256 are in `docs/spec/m1-scripts/transcripts.sha256` (agreed by both sides, 2026-11-29), and the Rust test checks them.
3k. **The `normalize_name` fuzz finding** (M1a §9.1 step 7): display-name normalisation is now iterated to a fixed point. Any other implementation of the rule (the reference, other clients) must do the same.
3d. **Several ratchet details are Hushpeer's own choices** because Signal's text leaves them open or contradicts itself: label prefixes, `KDF_SCKA_CK`, the header nonce taken from the body's tag, the post-quantum part inside the encrypted header (`docs/spec/M1-step0-answers.md`). All for the external audit.
3c. **SQLCipher on Windows needs Strawberry Perl and NASM** to build. Without NASM, OpenSSL silently drops to `no-asm`: table-based AES, which is not constant-time. `hp-store` must make that a build failure (M1a spec).
4. **Key blinding is not yet checked against Tor's published test vectors** (they could not be downloaded). Listed for the external audit.
5. **Apple targets (iOS, macOS) have never been built**, not even type-checked: `blake3`'s build script compiles C/NEON sources and needs an Apple C compiler. Do it on the first build on a Mac (`cargo test -p hp-wire -p hp-crypto -p hp-bench`, then `cargo check --target aarch64-apple-ios`); `blake3` stays on its default features (owner). Linux is tested (WSL Ubuntu 26.04) for the `hp-*` crates and `hushpeer-core`; the UI crates additionally need `libfontconfig1-dev` there, and linking the desktop app needs `libxkbcommon-dev` and `libxkbcommon-x11-dev` (headless screenshots: `docs/ui/text-rendering.md`).
6. **External security audit** is a release gate (`HLD.md` §1.2, §18). Nothing custom has been reviewed by a third party.
7. **Legal review** of RaptorQ licensing before shipping (`HLD.md` §11.3).
8. Values the owner may still want to revisit: metered relay cap (128 kbit/s, 300 MB/day), devices per account (8), edit window (24 h).
9. `BUNDLE_HOPS_INITIAL = 32` is provisional; M2 measured it (report, check 10) and proposes keeping 32. Owner/orchestrator to confirm.
9a. **Delivery at scale (M2 check 6), open for later milestones** (orchestrator, G3). 2 000 devices on the final rule deliver 64.7 % at 46.9 tx/message, against epidemic's 100 %; it started at 40.8 % / 211. Every undelivered message is still held by someone. History and diagnosis are in the `docs/reports/M2.md` addendum.
10. **M1 phone benchmarks after D9/D10 are deferred.** The phone was not on adb in round 3: no devices, no mDNS services. Run `hp-bench --m1b-only` pinned to core 7 (`taskset 80`) when it is back. The last phone M1b numbers are round 1's (`docs/reports/M1.md`), before the rows of D9 and the two-commit send.

11. **UI: `vendor/gpui-pre-windows` must be re-applied on every GPUI upgrade** (`vendor/gpui-pre-windows/HUSHPEER_PATCH.md`), unless upstream fixes right-to-left glyph runs in DirectWrite.
12. **UI, Linux only:** GPUI's cosmic-text backend ignores an explicitly requested `Noto Color Emoji` run, so an emoji uses the first installed font that has it. With GNU FreeFont installed, some emoji draw as monochrome outlines and flags as boxed letters. Present before the UI work.
13. **UI:** the composer (`SmartInput`) is bidi-aware; other inputs (search, dialogs) still use gpui-kit's `Input`, left-aligned with GPUI's logical caret. The direction model's labelled set is small and implementor-written (`docs/ui/bidi-intent.md`, "Known limits"); a native-speaker labelled set would give a better estimate.
14. **UI: bundled fonts grew from 2.8 MB to 7.1 MB** (the Windows exe from 37 to 41 MB) for Greek, Devanagari, Bengali, Tamil, Thai, Georgian, Armenian and Ethiopic faces; Indic shaping data is most of it (Devanagari about 1.3 MB). Chinese, Japanese, Korean and the other scripts still use device fonts, and Indic/Georgian/Armenian/Ethiopic Slant is upright (no italic designs; a synthetic slant was judged too costly). If size matters more, drop scripts from `build.py` and `bundled_fx_family`.
15. **UI: `.github/workflows/windows-text.yml` runs on pushes that touch `vendor/gpui-pre-windows`** and uses the repository's GitHub Actions minutes (Windows minutes count double on private repositories; about 15 min a run).

## Setting up on another machine

- `git pull` on `main`. Rust stable (edition 2024; `rust-toolchain` is not pinned, 1.100 was used) and nightly.
- Check the baseline before any change: `cargo test --workspace --exclude gpui-kit-material-color --exclude gpui-kit-material --exclude gpui-pre-mobile` and `cargo clippy -p hp-wire -p hp-crypto -p hp-bench -p hp-platform -p hp-store -p hp-identity -p hp-session --all-targets --all-features -- -D warnings` (the pattern is in `CLAUDE.md`). On Linux without `libfontconfig1-dev`, test the `hp-*` crates with `cargo test -p hp-wire -p hp-crypto -p hp-bench -p hp-platform -p hp-store -p hp-identity -p hp-session -p hushpeer-core`. Since M1 the Windows build needs Strawberry Perl and NASM on `PATH` (below); `hp-store`'s build script fails without NASM on purpose. Use `--release` for `hp-session`: its exchange test (10 000 messages × 5 seeds) takes about 2.5 min and its crash test (816 restarts) about 13 min in release on the original desktop; `HP_EXCHANGE_MESSAGES=1000` and `HP_CRASH_STRIDE=50` shorten them for a quick check.
- Fuzzing needs Linux or WSL: `sudo apt-get install -y build-essential python3`, `cargo +nightly install cargo-fuzz --locked`, then in `crates/<crate>/fuzz/`: `python3 -I make_seeds.py` and `cargo +nightly fuzz run <target> -- -max_total_time=600 -max_len=40000`. On Windows libFuzzer saves no reproducer; those runs do not count.
- Known-answer vectors are already converted and checked in; `convert.py` is only needed if a source changes (sources and hashes in `PROVENANCE.md`).
- M1 (`hp-store`, SQLCipher with vendored OpenSSL):
  - On Windows, install Strawberry Perl and NASM (`winget install StrawberryPerl.StrawberryPerl` and `winget install NASM.NASM`). Put `C:\Strawberry\perl\bin` and `C:\Program Files\NASM` on `PATH`. Git Bash's Perl does not work.
  - On Linux, `build-essential` is enough.
  - Anything containing SQLCipher was built for Android inside WSL, with the Linux NDK r28c in `~/android-ndk-r28c` (script in `docs/spikes/sqlcipher-check.md`).
- Android cross-builds and phone benchmarks need the Android NDK and a device on `adb`; paths in `CLAUDE.md` are for the original PC and must be adjusted. Phone benchmarks are optional for continuing; say in the report if they were skipped. Run `hp-bench --check` on a phone pinned to its fastest core, and `--no-gate` on other cores.
- The reference numbers in `HLD.md` §2.1, `docs/ALGORITHMS.md` §0.1, `docs/spikes/libcrux-check.md` and `hp-bench` were measured on a Ryzen 9800X3D desktop and a Galaxy S25 Ultra. On other hardware `--check` may fail for reasons of hardware alone; compare ratios, not absolute values, and say so in the report.
