# Reference session (independent Python implementation, M1)

Readable export: what the user and the assistant wrote. Tool calls, tool output, internal reasoning and system reminders are omitted. Decisions made through multiple-choice prompts appear only as their recorded results in the documents.

---

## User · 2026-11-29 14:21

You are the reference implementor for Hushpeer. Read docs/briefs/M1-reference.md and follow it exactly. Your sources are docs/spec/M1b-session.md (approved), docs/spec/M1b-approval.md, the specs it cites and Signal's public texts listed in docs/spec/M1-sources.md. Never read anything under crates/ or spikes/. Put questions in reference/QUESTIONS.md and stop when one blocks you. Do not commit.

---

## Assistant · 2026-11-29 14:21

I've read the brief, the approved M1b spec and its approval; now reading the M0/M1a specs and the provided scripts before writing the Python reference.

---

## Assistant · 2026-11-29 14:24

Checking the Python setup; I'll avoid `crates/` entirely (your instruction overrides the brief's allowance to read the ACVP files there) and fetch ACVP vectors from NIST directly instead.

---

## Assistant · 2026-11-29 14:25

Reading Signal's ML-KEM Braid text (fetched PDFs match the recorded hashes) to check it against the spec's state table.

---

## Assistant · 2026-11-29 14:26

Signal's text checked against the spec's tables. Now fetching external test vectors (NIST ACVP for ML-KEM, X-Wing draft -11) into the scratchpad.

---

## Assistant · 2026-11-29 14:27

Vectors downloaded. Writing the reference now, starting with ML-KEM-768 (FIPS 203) and the primitives.

---

## Assistant · 2026-11-29 14:28

Now the primitives, X-Wing and the deterministic generator.

---

## Assistant · 2026-11-29 14:29

Vectors extracted. Now the known-answer test script.

---

## Assistant · 2026-11-29 14:30

All primitives pass their external vectors (ACVP ML-KEM-768 incl. the incremental path, X-Wing -11, RFC vectors). Now the Braid, SPQR and Double Ratchet.

---

## Assistant · 2026-11-29 14:33

Ratchet layer written. Now the harness: setup, envelopes, fragments, chunks, fan-out, graph, and the script/transcript driver.

---

## Assistant · 2026-11-29 14:35

The first transcript looks right (setup keys agree on both sides, F confirms, epoch-1 key appears at B1's first send). Running all 21 scripts now.

---

## Assistant · 2026-11-29 14:36

All 21 scripts run. Checking the specific behaviours each script targets (pointer delivery, convergence in simultaneous start, setup resend).

---

## Assistant · 2026-11-29 14:37

Convergence works (both sides settle on the lower `session_id`). Checking determinism and a few field details.

---

## Assistant · 2026-11-29 14:37

Deterministic across runs; `x` generates GF(2¹⁶) under 0x1100B. Now writing QUESTIONS.md, the README and the report, then the handoff.

---

## Assistant · 2026-11-29 14:37

Before writing the docs, a quick coverage check: which Braid message types are actually lost in the scripts (the brief requires loss of every type).

---

## Assistant · 2026-11-29 14:37

Every Braid message type that is ever sent is lost at least 9 times across the loss scripts. Now the documentation: questions, README, report.

---

## Assistant · 2026-11-29 14:39

Correcting one claim in the report (DR does define `RatchetSendKey`, only for the non-header-encrypted form), then updating the handoff.

---

## Assistant · 2026-11-29 14:40

I miscounted: there are 20 scripts (the 21st file is `gen.py`). Fixing that everywhere I wrote 21.

---

## Assistant · 2026-11-29 14:40

I built the Python reference and ran all 20 scripts, but I haven't compared its transcripts with the Rust ones. Those are under `crates/`, which you told me not to read, so the comparison is for the orchestrator. Nothing is committed.

**What was built** (`reference/session/`, Python 3.14 with `cryptography` 50.0.2 and `blake3` 1.0.11; everything else written from its spec):
- **Crypto:** ML-KEM-768 from FIPS 203, including the two-step encapsulation the Braid uses, and X-Wing.
- **Erasure code:** Reed-Solomon over GF(2¹⁶).
- **Ratchets:** the ML-KEM Braid, the Sparse Post-Quantum Ratchet with its PN-based cleanup, the Double Ratchet with header encryption, and the Triple Ratchet with the 408-byte envelope.
- **Protocol around them:** setup in both modes, fragments, content chunks, fan-out, the conversation graph, the simultaneous-start convergence rule, and the script runner that writes transcripts.

**What was run:**
- **`kat.py`: everything passes.**
  - The NIST ML-KEM-768 vectors pass for key generation, encapsulation (also through the two-step path, 25/25), decapsulation and the key checks.
  - All 3 X-Wing draft-11 vectors and the RFC vectors for HKDF, X25519 and ChaCha20-Poly1305 pass.
  - Signal's PDFs match the hashes recorded in `docs/spec/M1-sources.md`.
- **`run_all.py`: all 20 transcripts are written to `reference/transcripts/`.** Two runs give identical bytes.
- **Each scenario behaves as its script intends:**
  - every delivered message decrypts and every duplicate is reported as one;
  - every Braid message type that is ever sent gets lost in the loss scripts;
  - a message held back from post-quantum epoch 1 still decrypts after epoch 30;
  - the skip limit rejects at 2002 skips and accepts at 1999;
  - a skipped key is gone after the 31-day tick;
  - in the simultaneous start, both devices settle on the session with the lower id.

**Things to know:**
- **Ten spec questions are open, none blocking** (`reference/QUESTIONS.md`). For each I took a reading and listed the transcripts it affects, so any mismatch can be settled against the spec text.
  - Q-R7, what the `pq_epoch_<e>` checkpoint holds, affects every transcript.
  - The others mostly affect `skip_limit`, `skipped_expiry` and `pointer_content`. Examples: whether a failed decryption writes key records, which post-quantum chains count as "unsealed" for expiry, and how the 30-day seen-envelope list expires.
- **I didn't use the ACVP files in `crates/hp-crypto/tests/vectors/`,** although the brief allows it, because of your instruction not to read `crates/`. I fetched the same NIST files directly instead.
- **The transcripts total 106 MiB, 35 MiB of it `skip_limit`**, almost all from the `ORDER` records. That matters if they are to be checked in as golden vectors.
- **No script produces a `NOSESSION` record,** so that path is untested on both sides.

I wrote `docs/reports/M1-reference.md`; it also lists 14 places where Signal's text is ambiguous or inconsistent. I updated `docs/HANDOFF.md` with the state and the orchestrator's next prompt.

---

## User · 2026-11-29 14:54

Read docs/spec/M1-review.md. It is binding and answers your questions in reference/QUESTIONS.md. Apply D1 (header nonce = C_b[310..322]), D3 and D4 (hashed ORDER records plus FINAL records) to reference/session/, regenerate all 20 transcripts, check that two runs are identical, update docs/reports/M1-reference.md, and stop. Do not edit docs/HANDOFF.md; the orchestrator will. Never read anything under crates/ or spikes/. Do not commit.

---

## Assistant · 2026-11-29 14:54

The changes are small. Applying D1 (nonce), Q-R10.5 (fail at once) and D4 (hashed ORDER, FINAL records).

---

## Assistant · 2026-11-29 14:54

Now regenerating the transcripts twice and comparing.

---

## Assistant · 2026-11-29 14:55

Two runs are identical, the RECV outcomes are unchanged, and the size is 15.4 MB. Checking the new record formats.

---

## Assistant · 2026-11-29 14:55

Formats match D4. Now updating the report.

---

## Assistant · 2026-11-29 14:56

I applied D1, D3 and D4 to `reference/session/` and regenerated all 20 transcripts; two consecutive runs gave identical SHA-256 for every file. I haven't compared them with the Rust transcripts, since those are under `crates/`.

**Changes:**
- **D1:** the header nonce is now `C_b[310..322]`, the last 12 bytes of the body tag, both when sealing and when opening (`ratchet.py`).
- **D3:**
  - **Q-R10.5:** `ReceiveKey` now fails at once when `pq_n ≤ chains[r_e].recv.N` and the key isn't in the skipped store, instead of deriving a wrong key.
  - **Q-R10.2:** the receive side already required `self_sync = 1` for a non-empty Setup body from an own device, and the harness never sends one, so nothing changed.
  - **The other answers:** they confirm what the reference already did, so no code changed.
- **D4:**
  - `ORDER` records are now `<conv peer> <count> <BLAKE3(ids)[0..16]>`.
  - After the last script line, each device writes one `FINAL` record per conversation with the full list of message ids. Devices are in script order, conversations ascending by peer account, and the line number is the last directive's (in every script that is also the file's last line).

**Results:**
- `kat.py` still passes with no failures.
- Every `RECV` outcome is unchanged in every script. The only new records are the `FINAL` ones: 2 per script, 4 in `multi_device_fanout`.
- The 20 transcripts total 15.4 MB, down from 106 MiB; `skip_limit.hpt` is 2.8 MB.
- The per-file hashes are in `reference/transcripts.sha256`, for your comparison.

I added an "Update after the orchestrator's review" section at the top of `docs/reports/M1-reference.md`. I also added one line to the top of `reference/QUESTIONS.md` saying the questions are answered by `docs/spec/M1-review.md`; you didn't ask for that. `docs/HANDOFF.md` is untouched, and nothing is committed.
