# M1 review — transcript comparison and decisions (orchestrator, 2026-11-29)

Inputs: `docs/reports/M1.md` (implementor), `docs/reports/M1-reference.md` and `reference/QUESTIONS.md` (reference session). **This file is binding for both sessions**: the implementor folds it into `docs/spec/M1b-session.md`, and the reference session applies it directly, so the two can work in parallel.

## 1. Comparison result

All 20 transcripts differ as files, but the cause is small:

- **Every key agrees.** Setup keys, `ec_mk`, `pq_mk`, `mk`, `hk`, `rk_ec`, `pq_epoch_<e>`, every body ciphertext and every content object are identical in all 20 scripts.
- **Difference 1, header nonce.** The Rust takes the header nonce from `C_b[310..322]`, the last 12 bytes of the body tag, as step-0 answer A8 says. The spec text (§5.7 step 9, §5.8 step 2) says `C_b[306..318]`, and the reference followed the text. Only `C_h` differs. `F` sits inside the setup message, so the setup's fragment `object_id` differs too.
- After the orchestrator patched a scratch copy of the reference to `C_b[310..322]`, 19 of 20 transcripts contained exactly the same records on every script line. What remained:
  - **Difference 2, record order:** the Rust writes `MSG` before `RECV`; §13.5 says `RECV`, then `MSG`. The reference follows the spec.
  - **Difference 3, `skipped_expiry` only:** the setup fragments re-sent on day 31 are `dup` in the Rust and `held` in the reference. The reference purges `seen_envelope` entries older than 30 days at `tick` (Q-R3); the Rust does not purge them.

So the reference matched the spec text in all three places. The decisions below fix the text where it was wrong (1) and keep it where it was right (2, 3).

## 2. Decisions

**D1. Header nonce = `C_b[310..322]`** (the last 12 bytes, A8). Correct §5.7 step 9 and §5.8 step 2. The reference changes.

**D2. Record order is §13.5 as written: `RECV`, then `MSG`.** The Rust changes.

**D3. Answers to `reference/QUESTIONS.md`.** Each one goes into the spec; the reference's reading is confirmed except where stated.

| Q | Decision |
|---|---|
| Q-R1 | `KEY` records only for a decryption that succeeds; a failure writes only `RECV <ref> undecryptable`. |
| Q-R2 | As the reference does: "unsealed" means epoch `< receiving_epoch` with `recv` still set; `last_used_ms` starts at creation; oldest = lowest epoch; the cap is enforced right after `receiving_epoch` advances. |
| Q-R3 | `tick` deletes entries with `now − arrived > 30 d`; no lazy check. The same goes for the 72 h limits (fragments, held envelopes, held chunks). The Rust changes. |
| Q-R4 | A completed object's fragments are deleted, whatever the result. |
| Q-R5 | The `seen_setup` check comes right after decoding; a replay writes only `RECV <last fragment ref> dup`, and that fragment is not added to `seen_envelope`. |
| Q-R6 | `ck` only at the sender. |
| Q-R7 | `<e>` in decimal; the value is the Braid output key after `KDF_OK`. |
| Q-R8 | As the reference does. |
| Q-R9 | Replaced by D4. |
| Q-R10.1, .3, .4, .6 | As the reference does. |
| Q-R10.2 | A non-empty Setup body sent to an own device needs `self_sync = 1`, like Inline. An empty one (`F` between own devices) needs nothing. |
| Q-R10.5 | When `pq_n ≤ chains[r_e].recv.N` and the key is not in `MKSKIPPED_PQ`, fail at once (no key derived). The records are the same as before. |

**D4. Smaller transcripts.** The `ORDER` record becomes `<line> <D> ORDER <conv peer hex> <count> <h>`, with `h` = `BLAKE3(id_1 ‖ id_2 ‖ … ‖ id_count)[0..16]` in display order. After the last script line, each device writes one `<last line> <D> FINAL <conv peer hex> <id hex> <id hex> …` per conversation (devices in script order, conversations ascending by peer account). Measured without `ORDER`, the 20 transcripts are about 13.5 MB.

**D5. What is checked in.** Transcripts are not committed: both sides regenerate them in seconds. `docs/spec/m1-scripts/transcripts.sha256` lists the SHA-256 of each agreed transcript, in `sha256sum` format. A Rust test regenerates every transcript and compares it with that file. On a mismatch, run the reference and `diff`. The output directories `crates/hp-session/tests/transcripts/` and `reference/transcripts/` are git-ignored.

**D6. Classical healing window (report finding 1): the spec wording changes, not the code.** Bob's first sending chain starts from his signed prekey, so a state stolen before Bob's first reply still opens that chain. §15 becomes: "classical: one round trip after the compromise; two if the compromise is before the responder's first reply". The test asserts exactly that: `(2, 1)` from any later point, at most `(3, 2)` at setup. Restoring the assertion after briefly widening it was the right call.

**D7. Post-approval corrections and C8 details (finding 3): confirmed.** That covers the §5.3, §6.3, §7.1 and §13.3 corrections, and §13.4–§13.5. The reference already follows them.

**D8. Persistence (finding 4).**

- Accepted for M1: one sealed `engine_state` blob per device; skipped keys inside it; `dk` stored as its 64 B seed (better than the unwipeable `KeyPairBytes`, so note it in open item 3e); `hp-session` depending on `hp-identity` only behind the `opener` feature.
- **Required before M1 is accepted:** wire the key-deletion checkpoint (M1a §2.7) after every commit that replaces `engine_state` or deletes keys. Add a test on the unencrypted test store (M1a Q7 method, with its control run): after a message is received and committed, an earlier chain key taken from the previous state is in no database, WAL or journal file.
- Splitting the blob into the spec's tables is deferred to `hp-node`, and is listed as an open item. The blob must not grow without bound: report its size after 10 000 messages from the exchange test.

## 2a. Round 2 (2026-11-29)

**Result: all 20 transcripts are byte-identical** between Rust and Python (15.4 MB in total; `cmp` per file, Rust files regenerated with `FINAL` records). The ratchet, setup, envelopes, fan-out and graph agree on every byte. The remaining Q-R answers are written into M1b §0.2a.

Two items from the implementor's round-2 report:

**D9. Move the conversation graph and `seen_envelope` out of `engine_state` now (round-2 finding 1).** At 2.85 MB after 10 000 messages, rewritten on every commit, the blob fails D8 and would make every message cost megabytes of flash writes. Store graph messages, `graph_gap`, `pending_edit` and `seen_envelope` as rows (the M1a `message` table and M1b §12 tables, amended as needed; no database exists yet). `engine_state` keeps only what is per session and bounded: the ratchet states, skipped keys, held items and fragments. Report its size after the 10 000-message exchange; it must not grow with the number of messages. The remaining split (per-session rows) stays with `hp-node` (open item 3l).

**D10. A deleted key reaches the wipe within 1 s (round-2 finding 2).** The driver remembers that a commit superseded key material while the 1 s checkpoint limit held it back, and runs that checkpoint on its next `tick` at least 1 s later. It also checkpoints at once on close and when the app goes to the background. Test: commit inside the window, find the old state (the control); advance the clock 1 s and `tick`; it is gone.

Then: re-run the D8 test, the crash test, the exchange test, clippy, both session fuzz targets (the blob format changes again) and the M1b benchmarks (desktop and phone core 7). Write `docs/spec/m1-scripts/transcripts.sha256` from the agreed transcripts (the reference's `reference/transcripts.sha256` must match it), make the Rust test check it, and report.

## 3. Next

- **Implementor:** fold D1–D8 into `docs/spec/M1b-session.md`; change the Rust (D2, Q-R3, Q-R10.2, Q-R10.5, D4, D5, D6, D8); regenerate the transcripts.
- **Reference:** apply D1, D3 and D4; regenerate.
- **Orchestrator:** compare. When all 20 are byte-identical, the implementor writes `transcripts.sha256` and M1 can be accepted.
