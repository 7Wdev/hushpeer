# Handoff — where Hushpeer stands and how to continue

Last updated: 2026-11-30 (UI session: multilingual text, styled-text fonts, context-aware direction and the smart composer merged into `main`, see "UI workstream" below; implementor: G1 adopted (summary lists released ids); G2 (h)/(i) run at 1 000 devices and on A1, sent to the orchestrator; 2 000-device (i), T=35, (i)+T=35 in progress).

**This file must always be true.** Every agent updates it at every stopping point and before the last message of every session; the rule is in `CLAUDE.md` under "Keep the handoff current".

## What this project is

A serverless, post-quantum, mesh messenger in Rust for Android, iOS, Windows, Linux and macOS. The UI prototype exists (`crates/hushpeer-ui`, `-desktop`, `-mobile`). Everything beneath it is being built milestone by milestone from the design documents.

## The documents, in reading order

| File | What it is |
|---|---|
| `CLAUDE.md` | Rules every coding agent works under. |
| `HLD.md` | The design. §1.1 lists the owner's decisions D1–D20, which are final. §16 lists the milestones M0–M12 and their acceptance tests. |
| `docs/ALGORITHMS.md` | How each decision is computed, with the measurements behind it. |
| `docs/briefs/` | One task brief per milestone: `M0-foundation.md` (done), `M1-identity-store-session.md` (finishing), `M1-reference.md` (done), `M2-route-sim.md` (next). |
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
  - **Steps 2–3 (build, acceptance): done 2026-11-30; report `docs/reports/M2.md`, waiting for the orchestrator's review.** Checkpoints 1–4 are committed; the final F3 rule, the `position_set` canonical-form fix, the report and this update are not.
    - Built: `crates/hp-route` (+ `fuzz/`), `crates/hp-sim`, route wire types in `hp-wire`, M2 rows in `hp-bench` (`--m2-only`).
    - Misses: A1 30 % online tx 26.4 > 25 (delivery 99.5 % passes); scale run 40.8 % delivered at 211 tx/msg (check 6's own criterion passes).
    - Rerun: `cargo run --release -p hp-sim -- a1 --seeds 1,2,3 --online 0,0.1,0.3 --mode all --acks both` (~30 min), `-- scale --devices 2000` (~100 min), `-- check4`.
- **Git:** committed and pushed to `main` regularly by the orchestrator, including both sessions' work and this file. Transcript outputs are git-ignored (D5).

- **UI workstream (separate from the milestones; owner request, 2026-11-30): multilingual text and styled messages.** Built and tested; merged into `main` on 2026-11-30 with the owner's approval (branch `claude/festive-shannon-hp24yx` deleted). Follow-up (owner request): bundled expressive fonts per style, matched across Latin, Cyrillic, Hebrew and Arabic and sized by measured letter height (`crates/hushpeer-ui/assets/fonts/fx/`, 21 OFL fonts, 2.8 MB; `build.py`, `PROVENANCE.md`). Design note: `docs/ui/text-rendering.md`.
  - Root cause of the Arabic/Hebrew bugs: GPUI's Windows backend drew right-to-left glyph runs mirrored (composer input, bubbles, previews). Owner approved a patched copy: `vendor/gpui-pre-windows` (only `src/direct_write.rs` changed, marked `Hushpeer patch`; `HUSHPEER_PATCH.md`), wired in by `[patch.crates-io]` in the root `Cargo.toml`.
  - The old `rtl_shaper` (visual reordering plus Arabic presentation forms) is removed: it only worked on Windows and reversed text a second time on Linux, Android and macOS (seen in a headless Linux screenshot). Text now stays in logical order everywhere. New: `bidi.rs`, `paragraph.rs` (`BidiParagraph`, because GPUI's own wrapper garbles wrapped RTL lines on every platform), `fx_text.rs` (`FxText`, the styled-text element: emoji in every effect layer, never italicised; pixel-snapped 16-direction rims; grayscale AA). Rewritten: `funky_type.rs`, the font table in `lib.rs`.
  - `hushpeer-core`: `ScriptKind` now has 33 scripts; `SUPPORTED_LANGUAGES` lists 73 languages; two new styles, `Glitch` and `Rainbow` (wire codes `glitch`, `rainbow`; older clients decode unknown codes as Neon).
  - Third round (owner request): context-aware writing direction and a new composer. `hushpeer_core::bidi_intent` infers each paragraph's direction from its matrix language (function words, prefixes, punctuation, word balance) plus the conversation's recent direction, with a logistic model trained in Rust on a generated corpus: 100 % on 86 held-out hand-labelled messages, against 38.4 % for UAX #9's first-strong-letter rule and 97.7 % for a 40 % word ratio. It also isolates embedded phrases, numbers, links and codes at display time. The composer is now `SmartInput` (`crates/hushpeer-ui/src/smart_input.rs`): it lays out text like the bubble, grows to 6 lines then scrolls with a scrollbar, has a bidi-aware caret, and Backspace removes one diacritic at a time. Every Arabic and Hebrew diacritic is supported; rare marks (cantillation, Quranic) use mark-complete fonts (Noto Sans Hebrew, Amiri; 21 bundled fonts, 2.8 MB). Design note: `docs/ui/bidi-intent.md`. Verified on Linux, including typing Arabic, Hebrew and English with `xdotool`; Windows type-checked only. Merged into `main`. Fourth round: the context-menu dimming covers only the chat card, with its rounded corners (not the header or title bar); tapping a video or voice message no longer opens the message menu (the long-press timer is now cancelled by a capture-phase mouse-up, and media controls cancel it too).
  - Desktop preview menus for checking: `funky-showcase-styles`, `funky-showcase-mixed`, `funky-showcase-world-<n>`, `chat-showcase-world`, `composer-ar|he|mixed`, plus `--window-size=WxH`.
  - Verified on Linux: `cargo test -p hushpeer-ui -p hushpeer-core` (13 + 8 pass), clippy shows no findings in the changed files, and headless screenshots of all preview menus, light and dark. Type-checked for Windows: `cargo check -p hushpeer-desktop --target x86_64-pc-windows-msvc` and `cargo check -p gpui-pre-windows --target x86_64-pc-windows-msvc --tests`. **Not run on Windows, macOS or a phone.**

## Next action

The three sessions run on one machine and talk directly with `SendMessage`: the orchestrator is `orch`, the others are `implementor` and `reference implementor`. If those sessions are gone, start new ones with the prompts below.

1. **Implementor, M2: scale diagnosis done, waiting for the orchestrator** (orchestrator, after committing the report as d9a5059: M2 not accepted until the 2 000-device result is explained; sim-only, no production rule change). Report `docs/reports/M2.md`; 30 % tx miss (26.4 vs ≤ 25) goes to the owner; hops 32 and the A2 store rows accepted.
   - (a) done: `hp-sim baselines` (new `crates/hp-sim/src/baseline.rs`, spike epidemic / spray-and-wait, reproduces ALGORITHMS §0.1 at 200 devices). 2 000 devices seed 1: epidemic 100 % (61.7 min, 1 088.6 tx/msg), spray-and-wait 8 copies 24.2 % (7.2 tx), production 40.8 % (211.4 tx).
   - (b), (c) done (report addendum). Production: half of all F moves revisit a device that held the bundle; median bundle makes 209 F moves, so copies walk until their 32 hops run out (779 of 1 631 deliveries at 32 hops). FOCUS_MARGIN 1 gives 48.0 % / 201 tx; focus only at b = 0 gives 46.6 % / 199. Neither fixes it. Offered next: count whether F receivers are in the recipient's home community. Waiting for the orchestrator's decision.
   - Round 2 (orchestrator: 30 % gate now ≤ 27, owner-accepted; run (d) focus on device tag only, (g) no revisits via a recently-released set in the summary; sim-only). 1 000 devices: production 75.4 % / 136 tx; (d) 74.0 / 59.6; (g) 76.0 / 95.0; (d)+(g) 73.7 / 42.7. Only 16.6 % of F moves reach a peer that really met the recipient or a chosen mailbox in the last hour; 94.6 % are outside the recipient's community. Hypothesis: heard-sketch false positives at hubs; a fill counter is running. A1 with (g): 98.4/29.6, 99.3/31.3, 99.6/25.3. Flags: `--focus-dev-only`, `--no-revisit` (a1 and scale). Not yet in the report addendum.
   - Round 3 (`docs/spec/M2-scale-answers.md`): **G1 adopted** (`SUMMARY_RELEASED_S` = 6 h in `hp-wire` consts; `RouteParams::summary_released`, pinned; spec §3.6, §18; `--allow-revisit` turns it off in the sim). G2 sim-only: `--sat-guard T` (h), `--sketch-bits 15` (i). (i) needs the new `hp-wire` feature `sim` (only `hp-sim` enables it) widening `SketchReply` to 2^15. At 1 000 devices (i) gives 79.3 % / 39.0 tx with 97.5 % true focus (baseline 76.0 / 95.0 / 24.4 %), costing +50 % bytes per contact; A1 neutral. Tables in the report addendum, round 3. Waiting on the 2 000-device runs and then the orchestrator.
   - Commands: `hp-sim baselines --devices 2000 --seeds 1`; `hp-sim scale --devices 2000 --no-tap [--focus-margin 1 | --focus-fresh]` (about 62 min each; three in parallel fit on this 16-core PC).
   - Uncommitted: baseline.rs, focus counters in sim.rs/main.rs, `diag_focus_fresh` in hp-route params/router.
2. (none)
3. **Orchestrator** reviews the M2 report.
4. Phone benchmarks of M1 (open item 10): done 2026-11-30, copied into `docs/reports/M1.md`.
5. **Owner, UI workstream:** on Windows run `cargo test -p gpui-pre-windows` and `cargo run -p hushpeer-desktop -- --preview-menu=funky-showcase-mixed`, then type Arabic and Hebrew in the composer. The change is merged into `main`; a Windows test build (`hushpeer-desktop.exe`, cross-compiled from Linux) was handed to the owner on 2026-11-30.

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
9a. **Scale behaviour (M2 check 6):** 2 000 devices deliver 40.8 % at 211 tx/message, nearly all case F. Not a stated gate; undecided whether M2 or a later milestone owns it.
10. **M1 phone benchmarks after D9/D10 are deferred.** The phone was not on adb in round 3: no devices, no mDNS services. Run `hp-bench --m1b-only` pinned to core 7 (`taskset 80`) when it is back. The last phone M1b numbers are round 1's (`docs/reports/M1.md`), before the rows of D9 and the two-commit send.

11. **UI: `vendor/gpui-pre-windows` must be re-applied on every GPUI upgrade** (`vendor/gpui-pre-windows/HUSHPEER_PATCH.md`), unless upstream fixes right-to-left glyph runs in DirectWrite.
12. **UI, Linux only:** GPUI's cosmic-text backend ignores an explicitly requested `Noto Color Emoji` run, so an emoji uses the first installed font that has it. With GNU FreeFont installed, some emoji draw as monochrome outlines and flags as boxed letters. Present before the UI work.
13. **UI:** the composer (`SmartInput`) is bidi-aware; other inputs (search, dialogs) still use gpui-kit's `Input`, left-aligned with GPUI's logical caret. The direction model's labelled set is small and implementor-written (`docs/ui/bidi-intent.md`, "Known limits"); a native-speaker labelled set would give a better estimate.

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
