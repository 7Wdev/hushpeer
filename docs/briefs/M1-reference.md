# Brief M1-R — Independent reference implementation of the session layer

**Do not start before `docs/spec/M1b-session.md` is approved.** This brief is for a session that is *not* the implementor of `hp-session`.

## Why

Signal publishes no test vectors for the Double Ratchet, the Sparse Post-Quantum Ratchet or the ML-KEM Braid, and its code is AGPL and may not be used. The owner decided that the ratchet is checked by two independent implementations that must agree byte for byte (`docs/spec/M1-step0-answers.md`, O1).

## Independence rules

- Read: `docs/spec/M1b-session.md`, `docs/spec/M1-step0-answers.md`, `docs/spec/M1-sources.md`, Signal's three specifications at the URLs and hashes recorded there, FIPS 203, the X-Wing draft, `docs/spec/M0-wire-and-crypto.md`.
- **Do not read** anything under `crates/hp-session/`, nor the session-related parts of `crates/hp-wire/` and `crates/hp-crypto/` written for M1b (ratchet, Braid, Reed-Solomon, incremental ML-KEM wrapper). Do not read libsignal or Signal's SPQR repository.
- If the spec is unclear or seems to contradict Signal's text, do not guess and do not look at the Rust: write the question to `reference/QUESTIONS.md` and ask the owner, who passes it to the orchestrator. Every such question is a spec defect to be fixed in the spec.

## What to build

In `reference/session/` (Python 3, outside the Cargo workspace), favouring clarity over speed:

1. ML-KEM-768 from FIPS 203, including the incremental split the Braid uses. Check it against the ACVP vectors already in `crates/hp-crypto/tests/vectors/` (reading those data files is allowed).
2. X-Wing, session setup (HLD §6.1 as specified in M1b), Double Ratchet with header encryption, the Sparse Post-Quantum Ratchet, the ML-KEM Braid, the Reed-Solomon chunk code, the Triple Ratchet combination, the sealed envelope.
3. For X25519, HKDF, HMAC, SHA-3, BLAKE3 and ChaCha20-Poly1305, well-known Python packages may be used; list them with versions.
4. A deterministic driver: from a seed, run a conversation script (who sends, what is lost, reordered, duplicated) with all randomness drawn from a specified deterministic generator, and write every wire message and every derived key that the spec names as a checkpoint to a transcript file. The transcript format is defined in the M1b spec.

## Deliverables

- `reference/session/` with a README: how to run, package versions, what was checked against which external vectors.
- Transcripts for at least 20 scripts, including: in-order chat, long one-sided bursts, heavy reordering across several post-quantum epochs, duplicates, both sides starting at once, loss of every Braid message type, skipped-key limits.
- `docs/reports/M1-reference.md`: what was built, every question raised, every place where Signal's text was ambiguous.

## Acceptance

The Rust `hp-session` replays each script and produces identical transcripts. For every mismatch, the orchestrator decides from the specification text which side is wrong; the spec is corrected if it was the cause. The transcripts that both sides agree on are checked in as the golden vectors of M1.
