# Questions from the reference implementation (M1-R)

Raised 2026-11-29 by the reference session while implementing `docs/spec/M1b-session.md` (approved, with the post-approval build corrections to §5.3, §6.3, §7.1 and §13.3).

**Answered** by `docs/spec/M1-review.md` (D3, D4), 2026-11-29. The answers are applied in `reference/session/`.

**None of these blocked the work.** Each one is a place where the spec allows more than one reading that would change a transcript byte, or might. The reference took the reading given under "Reference does", and lists the transcripts that would change under another reading. Per the brief, each one is a spec defect: the orchestrator should pick a reading and write it into the spec, and the side that differs is corrected. The reference has **not** read the Rust code or the Rust transcripts. It does not know which questions actually cause mismatches.

## Q-R1. Records written for a failed decryption

§13.5 gives the record order for "Decrypting a ratchet message" (`rk_ec`, `ec_mk`, `pq_mk`, `mk`, `hk`, …, `RECV`). §5.8 step 8 discards the copy on any failure. It does not say whether the `KEY` records computed before the failure (for example `hk`, `ec_mk`, `pq_mk`, `mk` before a body AEAD failure, or `rk_ec` of a first half) are written.

- **Reference does:** writes `KEY` records only for a decryption that succeeds. A failure writes only `RECV <ref> undecryptable`.
- **Affects:** `skip_limit` (line delivering ref 2009), `skipped_expiry` (line delivering ref 8).

## Q-R2. Which post-quantum receive chains are "unsealed" (§5.9 expiry and `PQ_UNSEALED_CHAINS_MAX`)

§5.9: "Unsealed post-quantum receive chains (R3) whose `last_used_ms` is older than 30 d are deleted. A session keeps at most `PQ_UNSEALED_CHAINS_MAX` (8) unsealed receive chains, oldest deleted first." Taken literally, the chain at `receiving_epoch` is also not sealed. Deleting it would make every later message of that epoch undecryptable.

- **Reference does:**
  - An "unsealed chain" is one with epoch `< receiving_epoch` whose `recv` is still set: R3's intermediate chains. The current receiving chain, and chains of epochs above `receiving_epoch` (created by a Braid key but not yet received in), are never deleted by these rules.
  - `last_used_ms` of a new chain starts at the time the chain is created (§5.6 only sets it on use).
  - "Oldest" for the cap means lowest epoch.
  - The cap is enforced right after `receiving_epoch` advances in `ReceiveKey`.
- **Affects:** `skipped_expiry` under the literal reading. After the 31-day tick, B1's epoch-0 receive chain, last used on day 0, would be deleted, and every later A1 message would be `undecryptable`. No script exercises the cap.

## Q-R3. How `seen_envelope` entries expire

§6.3: "Entries are kept 30 days." It does not say whether they are purged by `tick`, checked lazily on lookup, or whether the boundary is `>` or `≥`.

- **Reference does:** `tick` deletes entries with `now − arrived > 30 d`. There is no lazy check.
- **Affects:** `skipped_expiry`. On day 31 A1 re-sends the 7 setup fragments, byte-identical to refs 0–6. If they are still in `seen_envelope`, each is `RECV dup`. The reference purged them at the tick, so they are `held` ×6, then `dup` (Q-R5).

The same question applies to the 72 h limits on fragments, held envelopes and held chunks: the reference purges them in `tick` only.

## Q-R4. Are a reassembled object's fragments kept?

§6.4 does not say what happens to the fragments once the object is complete.

- **Reference does:** deletes the pending object when it completes, whatever the result. A later identical fragment starts a new object.
- **Affects:** `skipped_expiry`, the re-sent setup on day 31.

## Q-R5. Where the `seen_setup` check sits, and what it writes

§3.6: "A setup whose `setup_id` is in `seen_setup` is ignored (result `dup`)." §3.4 lists steps 1–8 but does not place this check.

- **Reference does:**
  - The check comes right after decoding, before the prekey lookup and any decapsulation.
  - A replayed setup therefore writes no `KEY` records, only `RECV <last fragment ref> dup`.
  - The last fragment is then not added to `seen_envelope`, because a `dup` setup was not consumed.
- **Affects:** `skipped_expiry`, the line delivering ref 17.

## Q-R6. The `ck` checkpoint: sender only?

§13.3 lists "per pointer: `ck`". §13.5 places `ck` only for the sender ("Pointer (sender): `ck` comes before the chunk envelopes' `EMIT`s"). The receiver's record order has no place for it.

- **Reference does:** writes `ck` at the sender only.
- **Affects:** `pointer_content`.

## Q-R7. The value and name of `pq_epoch_<e>`

- **Reference does:**
  - `<e>` is the epoch in decimal.
  - The value is the Braid's output key after `KDF_OK` (the `key` given to "New epoch key", §5.6), not the SPQR root key after `KDF_SCKA_RK`.
- **Affects:** every transcript.

## Q-R8. "Oldest stored" skipped keys when the per-session cap is hit

§5.9: when a skip would exceed `SKIPPED_PER_SESSION_MAX` (4000), "the oldest stored keys of that session are deleted first". Keys stored by one message share a `stored_ms`.

- **Reference does:**
  - Ties are broken by storage order: within one message, classical keys before post-quantum ones (§5.8 step 4 order), each in ascending `n`.
  - The oldest key is evicted each time a new one would be the 4001st.
- **Affects:** `skip_limit` internally. At ref 2009, classical keys `n = 1, 2` are evicted. No later delivery uses them, so no transcript byte changes. A script that delivers ref 7 last would show it.

## Q-R9. `ORDER` record size

`ORDER` lists the whole conversation after every line that changes it, so transcripts grow with the square of the conversation's length. The reference's 20 transcripts are **106 MiB**; `skip_limit.hpt` alone is 35 MiB. This is not a correctness question. It is noted because the transcripts are meant to be checked in as golden vectors. A possible change: write only the position of each new id, or a hash of the order.

## Q-R10. Smaller points, no script affected

These are recorded so that the spec can close them.

1. **Held envelope that opens under the new session but fails.** §6.5 retries held envelopes against a newly established session. If one opens the header and then fails, the reference removes it from the held list and writes nothing.
2. **Own-device rule for a Setup device message with no content.** §7.4's own-device rule (`self_sync` must be 1) applies to Inline and Pointer messages. `F` of a setup between two own devices has `flags = 0`, and the reference does not check it. What is a non-empty Setup body sent to an own device: does it need `self_sync`?
3. **Where `NOSESSION` goes.** It is written in recipient order inside the per-recipient loop, after any chunk `EMIT`s. No script produces a `NOSESSION` record.
4. **The own-account check and the ACVP files.** The brief allows reading the ACVP files in `crates/hp-crypto/tests/vectors/`, but the owner's instruction for this session was "never read anything under `crates/`". The reference fetched the same NIST ACVP-Server files directly (`reference/session/vectors/`, source SHA-256 recorded) instead.
5. **ReceiveKey replay in the current post-quantum chain.** When `pq_n ≤ chains[r_e].recv.N` and the key is not in `MKSKIPPED_PQ`, §5.6's pseudo-code (`N += 1`, then `KDF_SCKA_CK(CK, pq_n)`) yields a wrong key, and the body AEAD then fails. The reference follows the pseudo-code literally. Any other handling also ends in failure with the copy discarded, so no record differs (given Q-R1).
6. **Conversation order of `ORDER` records within one device.** The reference writes them in ascending order of the conversation's peer account bytes. Every script has one conversation per device.
