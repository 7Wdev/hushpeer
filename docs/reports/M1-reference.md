# M1-R report — independent Python reference of the session layer

Date: 2026-11-29. Brief: `docs/briefs/M1-reference.md`. Session: the reference implementor, not the `hp-session` implementor.

## Update after the orchestrator's review (`docs/spec/M1-review.md`, 2026-11-29)

**Applied to `reference/session/`:**

| Decision | Change | Where |
|---|---|---|
| D1 | The header nonce is `C_b[310..322]`, the last 12 bytes of the body tag. It was `C_b[306..318]`, as the spec text said. | `ratchet.py` `encrypt`, `open_header` |
| D3, Q-R10.5 | When `pq_n ≤ chains[r_e].recv.N` and the key is not in `MKSKIPPED_PQ`, `ReceiveKey` now fails at once instead of deriving a wrong key. | `ratchet.py` `spqr_receive_key` |
| D3, other answers | Each one confirms the reading the reference already had. Q-R10.2 (a non-empty Setup body to an own device needs `self_sync = 1`) was already enforced on receipt, and the harness never sends one. No other code change. | — |
| D4 | `ORDER` is now `<line> <D> ORDER <conv peer hex> <count> <BLAKE3(ids in display order)[0..16] hex>`. | `harness.py` `write_orders` |
| D4 | After the last script line, each device writes `<last line> <D> FINAL <conv peer hex> <ids…>`, devices in script order and conversations ascending. `<last line>` is the line number of the last directive. In every script that is also the file's last line. | `harness.py` `run` |

**Re-run:**

- `kat.py`: still 0 failures.
- `run_all.py`: all 20 transcripts regenerated. Two consecutive runs gave identical SHA-256 for every file; the list is in `reference/transcripts.sha256`.
- Every `RECV` outcome is the same as before the change, for every script. Each script gained only its `FINAL` records: 2 per script, 4 in `multi_device_fanout`.
- **Size: 15.4 MB** for the 20 transcripts (15 382 957 bytes; `skip_limit.hpt` is 2.8 MB), down from 106 MiB.

**Still not done:**

- This session has not compared its output with the Rust transcripts, because it may not read `crates/`. The orchestrator compares.
- No script produces a `NOSESSION` record, so that path is untested on both sides.
- The ACVP vectors were fetched from NIST rather than read from `crates/` (Q-R10.4, confirmed).

Everything from the next heading down describes the first run. Its tables of `RECV` outcomes still hold. Its statements that the ten questions are open, and its 106 MiB size, are superseded by this section. `docs/spec/M1-review.md` answers all ten questions.

## First run: what was not done or not settled

- **The byte-for-byte comparison with the Rust transcripts had not been run.** This session may not read `crates/`, where the Rust transcripts are.
- **Ten spec questions were open** (`reference/QUESTIONS.md`, Q-R1 to Q-R10); `docs/spec/M1-review.md` D3 now answers all of them.
- **The brief's allowance to read the ACVP files in `crates/hp-crypto/tests/vectors/` was not used**, because this session's instruction was never to read `crates/`. The same NIST files were fetched from the ACVP-Server repository instead (Q-R10.4).
- **No script produces a `NOSESSION` record** (C8). Several harness paths are not implemented because the harness never reaches them; they are listed at the end of `reference/session/README.md`.
- Transcript size at the first run: 106 MiB, almost all of it the full `ORDER` lists (Q-R9; replaced by D4).

## What was built

`reference/session/` (Python 3.14.7; packages `cryptography` 50.0.2 and `blake3` 1.0.11, the rest standard library), outside the Cargo workspace:

| Part | File | Written from |
|---|---|---|
| ML-KEM-768 and the incremental split (`encaps1` → `ct1`, `ss`; `encaps2` → `ct2`) | `mlkem.py` | FIPS 203 |
| X-Wing, HKDF, `KDF_M0`, HMAC, AEAD, `DERIVE`, the ChaCha20 test DRBG | `prims.py` | draft-11, RFC 5869, M0 §2.8, M1b §13.1 |
| Reed-Solomon over GF(2¹⁶), `0x1100B` | `rs.py` | M1b §5.4, Braid §2.2, §3.5–3.6 |
| ML-KEM Braid (R1, R2, R5) | `braid.py` | Braid §2.5, M1b §5.5 |
| Double Ratchet HE, SPQR with the PN cleanup, Triple Ratchet, the 408 B envelope, expiry | `ratchet.py` | DR §4–§6, M1b §5 |
| Setup (contact and invite modes), fragments, content chunks, fan-out, device and content objects, conversation graph, sessions per peer device with C5, harness and transcript writer | `harness.py` | M1b §3, §6–§9, §13; M1a §6.4 |

Everything was written from the M1b spec, its approval, M0, M1a §6.4/§6.6, FIPS 203, the X-Wing draft and Signal's three texts. The PDFs matched the SHA-256 values of `docs/spec/M1-sources.md`; the HTML differs per request in a footer token.

## What was run, and the results

`kat.py` (all pass):

```
ok   HKDF-SHA-256 RFC 5869 A.1
ok   HKDF-SHA-256 RFC 5869 A.3
ok   X25519 RFC 7748 §5.2
ok   ChaCha20-Poly1305 RFC 8439 §2.8.2 tag
ok   ChaCha20 RFC 8439 §2.4.2
ok   BLAKE3 hash(empty)
ok   BLAKE3 derive_key(empty)
ok   Reed-Solomon GF(2^16): systematic, any-k decode, high indices
ok   X-Wing draft-11 Appendix C vector 1
ok   X-Wing draft-11 Appendix C vector 2
ok   X-Wing draft-11 Appendix C vector 3
ok   incremental == one-shot on 20 random seeds 20/20
ok   ACVP ML-KEM-768 keyGen 25/25
ok   ACVP ML-KEM-768 encapsulation 25/25
ok   ACVP ML-KEM-768 encapsulation via Encaps1+Encaps2 25/25
ok   ACVP ML-KEM-768 decapsulation 10/10
ok   ACVP ML-KEM-768 decapsulationKeyCheck 10/10
ok   ACVP ML-KEM-768 encapsulationKeyCheck 10/10
FAILURES: 0
```

`run_all.py` over the 20 scripts of `docs/spec/m1-scripts/`. Two runs gave identical SHA-256 over all transcripts.

```
burst_reversed            records=  1870 recv={'held': 6, 'ok': 131} pq_epochs=1
duplicates                records=  1972 recv={'dup': 120, 'held': 6, 'ok': 121} pq_epochs=7
duplicates_and_reorder    records=  4310 recv={'dup': 79, 'held': 6, 'ok': 296} pq_epochs=5
held_before_setup         records=   413 recv={'held': 11, 'ok': 26} pq_epochs=2
inorder_chat              records=   946 recv={'held': 6, 'ok': 61} pq_epochs=4
invite_mode               records=   656 recv={'held': 12, 'ok': 41} pq_epochs=3
late_across_epochs        records= 12124 recv={'held': 6, 'ok': 831} pq_epochs=30
loss_10pct                records= 11427 recv={'held': 6, 'ok': 741} pq_epochs=28
loss_20pct                records= 10395 recv={'held': 6, 'ok': 631} pq_epochs=25
loss_35pct                records=  9719 recv={'held': 6, 'ok': 532} pq_epochs=22
loss_50pct                records=  8717 recv={'held': 6, 'ok': 394} pq_epochs=19
loss_and_reorder          records= 10129 recv={'dup': 33, 'held': 6, 'ok': 635} pq_epochs=7
multi_device_fanout       records=  2707 recv={'held': 36, 'ok': 186} pq_epochs=2
one_sided_burst           records=  2582 recv={'held': 6, 'ok': 181} pq_epochs=2
pointer_content           records=   258 recv={'held': 10, 'ok': 15} pq_epochs=1
reorder_window50_epochs   records=  8314 recv={'held': 6, 'ok': 586} pq_epochs=6
setup_resend              records=   225 recv={'held': 6, 'ok': 13} pq_epochs=1
simultaneous_start        records=  1290 recv={'held': 12, 'ok': 82} pq_epochs=5
skip_limit                records= 14173 recv={'held': 6, 'ok': 10, 'undecryptable': 1} pq_epochs=1
skipped_expiry            records=   180 recv={'dup': 1, 'held': 12, 'ok': 8, 'undecryptable': 1} pq_epochs=1
```

(`held` counts setup fragments and content chunks waiting for the rest of their object, and in `held_before_setup` five early ratchet messages.)

Each scenario the brief requires behaves as its script intends:

- **In-order chat, bursts, reversed bursts, reordering over several epochs, duplicates:** every delivered message decrypts. Every duplicate is `dup`, and no message is lost to a skip.
- **`late_across_epochs`:** a message from post-quantum epoch 1, delivered after epoch 30, still decrypts, from the skipped store that sealing chain 0 filled.
- **Both sides starting at once (`simultaneous_start`):**
  - each device first sends in the session it has received in;
  - from the first message decrypted in the second session on, both send only in the session with the lower `session_id` (`0f24…`), until the end (C5);
  - every message decrypts once.
- **Loss of every Braid message type.** The number of ratchet messages never delivered, per type sent:

  | Script | None | Hdr | Ek | EkCt1Ack | Ct1 | Ct2 |
  |---|---|---|---|---|---|---|
  | `loss_10pct` | 14 | 9 | 9 | 24 | 17 | 11 |
  | `loss_20pct` | 31 | 17 | 20 | 33 | 42 | 17 |
  | `loss_35pct` | 50 | 32 | 31 | 49 | 75 | 32 |
  | `loss_50pct` | 66 | 45 | 52 | 70 | 116 | 58 |
  | `loss_and_reorder` | 24 | 30 | 11 | 30 | 36 | 23 |

  `Ct1Ack` is never sent (M1b §5.5).
- **Skipped-key limits (`skip_limit`):**
  - a message needing 2002 skips is `undecryptable`;
  - one needing 1999 is `ok`;
  - after that the first one is `ok`;
  - an old message comes from the skipped store.
- **Expiry (`skipped_expiry`):**
  - after a 31-day tick the skipped key is gone, and that message is `undecryptable`;
  - A1, still `initiated`, re-sends its setup, which B1 reports as `dup`;
  - the chat then continues.
- **`held_before_setup`, `setup_resend`, `invite_mode`, `pointer_content`, `multi_device_fanout`:** held messages decrypt right after the setup completes. The re-sent setup establishes the session. Both 600 B texts arrive through their pointer and two chunks, with chunks before and after the pointer. Fan-out reaches every other device.

## Questions raised

All are in `reference/QUESTIONS.md`, with the reference's reading and the transcripts each one affects:

| # | Topic |
|---|---|
| Q-R1 | `KEY` records for a failed decryption (reference: none) |
| Q-R2 | which post-quantum chains count as "unsealed" for expiry and the cap of 8 (reference: epochs below `receiving_epoch` only); `last_used_ms` of a new chain |
| Q-R3 | how `seen_envelope` (30 d) and the 72 h stores expire (reference: purged by `tick`, `now − t > limit`) |
| Q-R4 | whether a reassembled object's fragments are kept (reference: no) |
| Q-R5 | where the `seen_setup` check sits, and what a replayed setup writes (reference: right after decoding; only `RECV dup`) |
| Q-R6 | `ck` written by the receiver of a pointer too? (reference: sender only) |
| Q-R7 | what `pq_epoch_<e>` holds (reference: the Braid's output key after `KDF_OK`, decimal `e`) |
| Q-R8 | tie order of "oldest" skipped keys at the 4000 cap |
| Q-R9 | transcript size (106 MiB) |
| Q-R10 | six smaller points no script exercises |

## Where Signal's text is ambiguous or inconsistent

Found while implementing from Signal's texts and checking them against M1b's readings:

1. **Braid §1.2.1 and §2.1, `hek = SHA3-256(ek_seed ‖ ek_vector)`.** FIPS 203 hashes `ek = ek_vector ‖ ek_seed` (t̂ then ρ) into `(K, r) = G(m ‖ H(ek))`. With Signal's order, `Encaps1` cannot reproduce FIPS 203 encapsulation. M1b R1 uses `H(ek)`. The reference confirms that this choice reproduces the ACVP ciphertexts through `encaps1` + `encaps2` (25/25).
2. **Braid §1.2, the signature `Encaps2(encaps_secret, ek_header, ek_vector)`.** It takes the header, but ML-KEM's second half needs only t̂ (`ek_vector`) and the state from `Encaps1`. M1b's `Encaps2(state, ek_vector)` is enough.
3. **Braid §2.5, every `Receive` returns `receiving_epoch = state.epoch − 1`**, the receiver's own epoch. SCKA's definition (DR §5.1) makes it the sender's `sending_epoch`. The two agree only when delivery is in order. M1b R2 uses `msg.epoch − 1`. In `Ct2Sampled.Receive`, Signal also computes it after the state change.
4. **Braid §2.5 `Ct1Received.Receive`** does not check whether the first `ct2` chunk already completes the decoder. With Signal's sizes it cannot (ct2 and MAC are 5 chunks). With M1b's 4-piece `ct2` and up to 9 pieces per message, it can, and M1b adds the check.
5. **Braid §2.5 `Ct1Sampled.Receive`** checks only the hash of a received `ek_vector`, not FIPS 203's modulus check. M1b adds the modulus check.
6. **Braid §2.6 `InitAlice` and `InitBob`** take a shared secret that is used only by the optional authenticator (§2.4, §3.3). Without the authenticator, as in M1b R5, they take nothing.
7. **DR §5.2 against §7.2, `KDF_SCKA_CK`.** §5.2 says it is keyed by `ck` and applied to `ctr` with a constant. §7.2 repeats `KDF_SCKA_INIT` (ikm `sk`, info "Chain Start", 64 B). §7.2 is taken as an erratum (A2).
8. **DR §5.6 off by one.** `SkipMessageKeys(state, receiving_epoch, header.n)` then derives key `N + 1`. The sender numbers keys from 1 (`N += 1` before deriving, §5.5), so the receiver would use key `n + 1` for message `n`. M1b R6 skips to `n − 1`.
9. **DR §5.7, the PN alternative, asserts `receiving_epoch == state.receiving_epoch + 1`.** A sender that sent nothing during an epoch never carries that epoch's PN, so the assertion rejects a legitimate message. M1b R3 allows jumps. §5.7 also leaves open how skipped keys of old epochs are removed ("some other means").
10. **DR §5.5, `SCKARatchetSendKey`, unconditionally runs `kdfchains[sending_epoch − 1].send = None`**, which is undefined at epoch 0. In §5.7 the PN variant's `SCKASend` returns a four-tuple, which differs from §5.1's three-tuple.
11. **DR §4.6, `TrySkippedMessageKeysHE`,** tries every stored `(hk, n)`, up to 2000 AEAD attempts. M1b R4 tries each distinct key once. The result is the same.
12. **DR §6.5 is silent about header encryption.** It defines the Triple Ratchet header (`ec_header ‖ scka_header`) but says nothing about encrypting it. Header encryption exists only for the Double Ratchet (§4).
13. **DR §6.5–§6.6 call `RatchetSendKey` / `RatchetReceiveKey`,** which DR defines only without header encryption (§3.4–§3.5). The header-encryption forms exist only as whole encrypt/decrypt functions (§4.5–§4.6). M1b §5.2 defines the split header-encryption form (`RatchetSendKeyHE`, `RatchetReceiveKeyHE`, with the random draw moved after authentication), and the reference follows it.
14. **Labels.** Every KDF info string is "application-specific". Only the suffixes are fixed (`"Chain Start"`, `"Chain Add Epoch"`, `":SCKA Key"`, and the authenticator suffixes, which are unused here). This is already recorded in `docs/spec/M1-sources.md`.

Points 1, 3, 7, 8 and 9 are already handled by M1b (R1, R2, A2, R6, R3). The others are listed for the audit and need no spec change.

## Files

- `reference/session/`: the code, `README.md`, `requirements.txt` and `vectors/` (the external vectors, extracted unchanged).
- `reference/transcripts/*.hpt`: 20 transcripts, 106 MiB.
- `reference/QUESTIONS.md`.
- This report.

Nothing was committed.
