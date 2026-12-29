# M4c spec: a second post-quantum family (HQC-1 and SLH-DSA)

**Status: APPROVED by the owner on 2026-12-10 (relayed by orch), together with the owner's confirmation that the answers to Q1–Q4 in §7 are his. The work split is in `docs/briefs/M4c-crypto.md`.** Earlier status: the owner answered Q1–Q4 on 2026-12-09 (§7); Q3's measurement is done and the intrinsic is dropped. Drafted on 2026-12-09 by the stand-in on the friend's PC, at the owner's request while orch was away. Orch has not briefed M4c yet; **orch's brief overrides this draft wherever they differ.** Nothing is built before approval.

**Basis.**
- The owner's decision of 2026-12-01: option (B) of spike S7.
- The S7 report, `docs/spikes/pq-diversity.md`, with its design note §9, written for this spec "to adopt or change". This spec adopts §9 and decides each of its ⚑ items (§3 below).
- The HQC v5.1.0 port and its constant-time review (S7 §8.4–§8.5, `spikes/pq-diversity/hqc51/`).

Where this spec says "as S7 §9.x", that section's tables and rules are normative as written. Anything this spec changes is said here.

---

## 0. Deviations from `HLD.md` (to be recorded in the HLD in the same change as the code)

| # | HLD | Change | Why |
|---|---|---|---|
| D1 | §4 table, KEM | Signed prekeys and invite prekeys use **XWH** = X-Wing + HQC-1 (HQC v5.1.0, level 1): public key 3 457 B, ciphertext 5 553 B, 32 B seed. DIKs, HLink and the Braid's per-epoch KEM stay X-Wing / ML-KEM. | Owner option (B): a non-lattice component on long-lived and first-contact secrets. |
| D2 | §4 table, Signature | The **AIK** signs with Ed25519 + ML-DSA-65 + SLH-DSA-SHA2-128s; **all three must verify**, 11 229 B. DSK signatures (prekey records, group operations) keep the two-part hybrid, 3 373 B. | Owner option (B). |
| D3 | §4 rules, crates | Two new cryptographic dependencies: HQC v5.1.0 as the new crate **`hp-hqc`** (the S7 port, §5.1), and RustCrypto **`slh-dsa`**, pinned exactly (`=0.2.0-rc.5`). Neither is formally verified. Both join the audit list, as the Braid's incremental ML-KEM did. | S7 §1, §8.5. These are the crates S7 recommended and the owner chose. |
| D4 | §4 rules, versioning | **`suite_id = 0x02`** for every object that carries keys or signatures. Suite `0x01` is retired (owner, Q1, 2026-12-09): a `0x02` build neither produces nor accepts `0x01` objects. Container `ver` bytes are unchanged. | Nothing is deployed. Mixed suites would need a downgrade defence. |
| D5 | §5, `account_id` | `account_id = BLAKE3(0x02 ‖ aik_pub)`, with `aik_pub = ed (32) ‖ mldsa (1952) ‖ slh (32)` = 2 016 B. **Every account id changes.** | The SLH-DSA key must be bound into the identity (S7 §9.5). |
| D6 | §6.2, Braid | An **HQC rekey every 30 epochs** (`HQC_REKEY_EPOCHS = 30`, new §17 constant), as S7 §9.4. | Owner option (B). |
| D7 | §5.3, §7.5, §17 | The contact request grows from 13 to **24** fragments. The invite bundle grows from 6 to **8** DHT items. The prekey record grows from 13 to **19** chunks, and the manifest from 24 to **45** (one device). `INVITE_TAG_QUOTA` rises from 128 to **232 KiB** (owner, Q2, 2026-12-09), so a reserved invite tag still holds 18 requests. | Sizes of S7 §9.6; the quota keeps the flood protection of M4. |

HLink (§7.1) is unchanged. So are group per-message signatures (§10.3) and everything over radio except the larger objects above.

**D4, clarified (orch, 2026-12-10, reference question Q-M4c-1).** "Every object" includes the contact request's `RequestBody` (M1a §6.6): its `suite_id` is `0x02` as well. No `0x01` object of any type exists in a suite-`0x02` build. `docs/spec/m1-scripts/gen.py` writes invite bodies with `0x02`.

---

## 1. Scope

**In scope:**
- **`hp-hqc`** (new crate): HQC v5.1.0, level 1 only.
- **`hp-crypto`:**
  - XWH;
  - SLH-DSA through `slh-dsa`;
  - the AIK triple signature;
  - new labels (`labels.rs`) and sizes (`params.rs`);
  - `KDF_OK_HQC`.
- **`hp-wire`:** the suite `0x02` layouts and the new §17 constants in `consts.rs`. A version bump and regenerated golden vectors, in the same commit as the layout change (hard rule).
- **`hp-identity`:** the AIK, `account_id`, the manifest, the prekey record, the invite prekey, the invite bundle and the contact request.
- **`hp-session`:** setup steps 2–3, the Braid rekey, and `SessionState` version `0x02`.
- **`hp-node` and `hp-net`:** only where a size or a count is hard-coded (fragments, DHT items, chunk counts, quotas).
- **The Python reference (M1-R):** HQC v5.1.0, XWH and SLH-DSA (for the M1a-level vectors). The scripts and transcripts are regenerated (S7 §9.7).
- **`hp-bench`:** new rows (S7 §9.7, "Benchmarks").
- **Fuzz targets:** every changed wire type.

**Out of scope:** HLink, the DSK, DIKs, groups (M5), radio (M6), and FIPS 207. If FIPS 207 differs from v5.1.0, the suite id is bumped again (S7 §8.4, item 5).

---

## 2. Primitives and layouts

1. **HQC-1, v5.1.0** (`hp-hqc`):
   - public key 2 241 B, ciphertext 4 433 B, secret key a 32 B seed, shared secret 32 B;
   - `KeyGen(seed_kem)`, `Encaps(pk, m 16, salt 16)`, `Decaps(seed_kem, ct)` with implicit rejection;
   - the public key is checked as S7 §9.2, last row. The port confirms it against v5.1.0's `parsing.c` and records the result in this spec.
   - **Hushpeer's own rule, not v5.1.0's** (orch, 2026-12-10, reference question Q-M4c-2): v5.1.0's `parsing.c` copies the public key without any check. Hushpeer rejects a public key whose bits at or above `n` in its last byte are not zero (for HQC-1, the top 3 bits of byte 2 240 of the key). This makes the encoding canonical; every honestly generated key passes. It applies wherever an HQC public key is received: in the XWH prekey and in the Braid header of a rekey epoch (transition 6, where a failure is a Braid error).
2. **XWH** (`hp-crypto`), as S7 §9.2: the seed split, the 3 457 B public key (X-Wing first), the 5 553 B ciphertext, the encapsulation draw order, decapsulation that always runs both components, and the combiner.
3. **The AIK triple signature** (`hp-crypto`), as S7 §9.5: the keys from `root_seed`, the 2 016 B `aik_pub`, the signed message `M'`, the 11 229 B signature, and "all three must verify" with exact length.
   - **EUF-CMA, not strongly unforgeable** (implementor, accepted by orch, 2026-12-10). Signing is hedged: ML-DSA-65 with 32 B `rnd`, SLH-DSA with 16 B `addrnd`. So signing the same `M'` again gives other valid ML-DSA and SLH-DSA parts, and parts of two valid signatures by one key over one `M'` can be recombined into a third that verifies. No one without the key can make a signature over a new message.
     - S7 §9.5's test "a signature whose SLH-DSA part comes from another valid signature over the same `M'` fails" therefore cannot hold. It reads instead: **an SLH-DSA part made by another key over the same `M'` fails.** `hp-crypto` `aik_tests::a_substituted_slh_part_fails` builds it with a second AIK that has the same Ed25519 and ML-DSA keys and its own SLH-DSA key; its SLH-DSA part, put into the first AIK's signature, fails. The Python reference found the same issue independently.
     - **Rule: nothing may derive an id, hash or dedup key from bytes that include a signature; it must use the signed content.** Checked across `hp-identity`, `hp-session`, `hp-node`, `hp-net`, `hp-store` and `hp-route` (2026-12-10):
       - **One place did, and is fixed:** `hp-identity` `manifest::decide` judged a same-version manifest by BLAKE3 of the whole encoding. A re-signed manifest with the same content was recorded as a `Conflict` (Q8 evidence, `ManifestConflict` event) instead of a `Duplicate`. This predates M4c, since ML-DSA was already hedged. It now compares the signed part (`bytes[..signed_len]`). Regression test in `hp-identity` `tests/identity.rs` (`manifest_rules`); it failed before the fix.
       - **Two places store a hash of the whole bytes but use it for nothing else:** the `manifest.hash` column, and the `manifest_conflict` primary key (`account_id, version, bytes`). The latter at most keeps two copies of the same conflicting content signed twice. Both are left as they are.
       - **Not affected:**
         - prekey records are keyed by `(account_id, device_id)` and ordered by `created_s`;
         - `message_id` is derived from the content bytes, but a C6 re-send carries the same bytes, and a re-signed object is a new message anyway;
         - `object_id` and bundle ids hash ciphertext;
         - a pointer's `content_hash` checks the integrity of the same bytes;
         - presence records are signed with deterministic Ed25519.
4. **Layouts** (`hp-wire`, `hp-identity`), as S7 §9.3 and §9.5:
   - the signed prekey record, 6 860 B;
   - the invite prekey: plaintext 7 143 B, sealed 7 185 B;
   - the setup message: contact 7 184 B, invite 9 280 B (7 176 B and 9 296 B since the cover, M1b §6.4);
   - the contact request, 9 310 B = 24 fragments;
   - the manifest with the 2 016 B `aik_pub` and 11 229 B `sig_aik`: 16 513 B for one device, up to 39 593 B.
5. **Setup** (`hp-session`), as S7 §9.3: steps 2 and 3 change, and steps 4–13 do not. The HQC secret enters `K1` and `S` only through `ss_s`. M1b §2.4's draw table gets S7's new rows.
6. **The Braid rekey** (`hp-session`), as S7 §9.4:
   - the rekey rule;
   - `pk_hqc` appended to the header, `ct_hqc` appended to `ct1`;
   - the changed transitions (1), (3), (5), (6) and (7);
   - `KDF_OK_HQC`;
   - the `SessionState` additions, version `0x02`.
7. **Sizes** for `consts.rs` and `params.rs`: S7 §9.6's lists, plus `INVITE_TAG_QUOTA = 232 * KIB` (Q2). The HLD §17 row changes from 128 KB to 232 KB in the same commit.
   - **`INVITE_BUNDLE_MAX` (M4 §8) becomes 7 200 B, was 6 144** (stand-in, 2026-12-11, step 3; confirmed by the owner, 2026-12-12). The 7 185 B sealed bundle no longer fits 6 144. 7 200 = 8 × 900 B, so the joiner's `⌈INVITE_BUNDLE_MAX / 900⌉` DHT pieces are exactly D7's 8, with no extra lookups. The recovery backup (M4 §15, "Blob") shares the cap. It is not padded, so a backup now holds about 210 account ids instead of about 180, and small backups stay as small as before.
   - Every `suite_id` byte is `0x02`, including on objects whose layout did not change: invite link and QR payload, presence record, request body, address key set, vault blob and vault file (D4 as clarified: no `0x01` object of any type). Their golden vectors differ from M1's in byte 0 only. Containers (`ver`) and every net and route message are unchanged.

---

## 3. S7's ⚑ items: decided (provisional until the owner approves this spec)

1. **Labels:** `XWH_SEED = "hushpeer/v1/crypto/xwh-seed"`, `XWH_LABEL = "hushpeer/v1/crypto/xwh"` and `ACCOUNT_AIK_SLH = "hushpeer/v1/identity/aik-slh"`, all in `hp_crypto::labels`. **Adopted.** They follow the HLD §4 rule, and none is reused.
2. **The XWH combiner:** input order `ss_xw ‖ ss_hqc ‖ ct_xw ‖ ct_hqc ‖ SHA3-256(pk_xw ‖ pk_hqc) ‖ label`. **Adopted.** It binds both ciphertexts and both keys whatever the binding properties of HQC. It costs about 10 µs.
3. **Where the rekey travels:** `pk_hqc` goes in the Braid header and `ct_hqc` in `ct1`. **Adopted.** It keeps Signal's key timing at transition 7 (S7 §9.4).
4. **`KDF_OK_HQC`:** HKDF with `ikm = ss_m ‖ ss_h ‖ SHA3-256(pk_h ‖ ct_h)` and info suffix `":SCKA Key HQC"`. **Adopted.** Non-rekey epochs keep `KDF_OK` exactly.
5. **Hedged SLH-DSA** (16 B `addrnd`, drawn after ML-DSA's 32 B `rnd`). **Adopted.** Hedging costs nothing measurable, and it resists fault and side-channel attacks on the deterministic variant. Verification does not depend on it.
6. **Retiring suite `0x01`.** **Adopted; confirmed by the owner (Q1, 2026-12-09).** The accounts on the test machines (friend test, phone) are lost and must be created again.
7. **The expanded HQC decapsulation key.** v5.1.0 re-derives it in every decapsulation (+28–40 %, S7 §8.5). **Decided: no cache.**
   - Stored keys remain the 32 B seed.
   - A signed prekey or invite prekey is decapsulated once per first contact; a rekey, once every 30 epochs.
   - About 0.3 ms on the desktop and 0.5–0.6 ms estimated on the phone (S7 §8.5) is not worth keeping the expanded `y` in RAM.
8. **`HQC_REKEY_EPOCHS = 30`.** **Adopted** (S7 §4.4: +10 % Braid pieces on average). It becomes an HLD §17 constant, in `consts.rs`.
9. **The new transcripts** of S7 §9.7: two rekey epochs crossed; loss and reordering inside a rekey epoch; epoch 29 arriving after epoch 31. **Adopted.** Rust and the Python reference must match on all 23 scripts.

---

## 4. What M4c changes in M4's behaviour (new; not in S7)

M4 measured first contact with suite `0x01` sizes. M4c makes every first-contact object larger:

| Per first contact | Suite 0x01 | Suite 0x02 | Change |
|---|---|---|---|
| Contact request | 13 bundles (4 877 B) | 24 bundles (9 310 B) | +11 bundles, each with 22-bit postage |
| Each side's identity burst over the link (manifest + prekey record + the rest) | about 44 KB (§15.18) | about 54 KB | +10.1 KB per side |
| Invite bundle on the DHT | 6 items | 8 items | +2 puts and gets |
| Requests per reserved invite tag | 18 (at 128 KiB) | 18 (at 232 KiB) | quota raised (Q2) |

Consequences, to be measured rather than assumed:
1. **Minting.**
   - The joiner stamps 11 more bundles before its request is complete. On the slow phone profiles minting was a small but real share (§15.18), so the first-contact p50 will grow.
   - Identity bundles over a bound link are sent first and stamped later (§15.15, Decision 2), so they do not add to minting on the critical path.
2. **QUIC.** 54 KB is more than two initial windows at IW 20 (2 × 25 000 B). Each identity burst may need one more round trip.
3. **Flood.** With the quota raised to 232 KiB (Q2), an offline inviter's reserved tag still keeps 18 legitimate requests under flood. Each anchor holds up to 104 KiB more per reserved tag.

The M4 targets (first contact p50 ≤ 5 s and p95 ≤ 8 s at the joiner; knock p50 ≤ 3 s) are not changed by M4c. They are re-measured (§6, A6). A miss is reported with its numbers, not tuned away (CLAUDE.md).

---

## 5. Crates

### 5.1 `hp-hqc`: the HQC v5.1.0 port

- **Source:** `spikes/pq-diversity/hqc51/`. It is a port of RustCrypto `hqc-kem` 0.1.0-rc.0 (MIT OR Apache-2.0) to the official v5.1.0 reference (public domain), and passes all official v5.1.0 KATs (S7 §8.5).
- The constant-time patch of S7 §8.2 is redone on the v5.1.0 sampler. The finding and its fix: never index by a secret position.
- **Licence:** MIT, from the dual licence, with the original notices and `PROVENANCE.md` kept. `edition = "2024"`.
- **Level 1 only.** HQC-192 and HQC-256 are left out, so there is less code to audit.
- **`#![forbid(unsafe_code)]`** (hard rule). The port's x86-64 path calls the PCLMULQDQ intrinsic through `unsafe`. **Owner (Q3, 2026-12-09): drop that path and keep only the safe software multiply, if that does not cost much speed.** Measured on 2026-12-09 (§7, Q3): 2–3.6× slower on the desktop, at most 1.2 ms per operation. **Dropped.**
  - ARM (the phones) never used PCLMULQDQ, so phone speed does not change.
  - Desktop HQC becomes slower. HQC runs once per first contact and once per rekey.
  - The alternative is to keep the intrinsic in a crate outside the `hp-*` rule, as libcrux is.
- **Constant time:** S7 §8.1, row 3, found the software multiply (`acc_bgtz`) not secret-indexed. At all four call sites (`y·h`, `r2·h`, `r2·s`, `y·u`) the secret is the first argument of `vect_mul`, which becomes the table's *contents*. The windows that index the table come from the public operand. This holds only because of argument order, so `hp-hqc` documents the order at each call site, and a test pins it.
- **Upstreaming** to RustCrypto/KEMs as "HQC v5.1.0" is offered after M4c. It is not a dependency of this milestone.

### 5.2 `slh-dsa`

RustCrypto `slh-dsa`, pinned `=0.2.0-rc.5`, parameter set SHA2-128s only:
- `try_sign_with_context(M', label, Some(addrnd))`;
- `try_verify_with_context`.

M4c includes a constant-time review of its signing path (S7 §1), recorded in `docs/reviews/M4c-ct-review.md`. `hp-bench --check` prints its timings but does not gate them (as for the hybrids, HLD §4).

---

## 6. Steps and acceptance

**Step 0.** The owner approves this spec and answers Q1–Q4. Orch's brief, if it differs, wins.

| Step | Work | Done when |
|---|---|---|
| 1 | `hp-hqc`: the port, level 1, safe multiply, the constant-time patch on the v5.1.0 sampler | all 100 official v5.1.0 KATs pass; v5.1.0's `parsing.c` has no public-key check (confirmed); Hushpeer's padding rule is in `hp-crypto`; the constant-time review note written |
| 2 | `hp-crypto`: XWH, SLH-DSA, the triple signature, `KDF_OK_HQC`, labels, params | XWH vectors from fixed inputs; a tampered `ct_xw`, `ct_hqc` or `pk_hqc` each changes `ss`; SLH-DSA ACVP vectors (SHA2-128s); the triple-signature tests of S7 §9.5 |
| 3 | `hp-wire`: suite `0x02` layouts, the version bump, consts, golden vectors | a round-trip test for every changed type; its fuzz target added |
| 4 | `hp-identity`: AIK, `account_id`, manifest, prekey record, invite prekey and bundle, contact request | M1a §13 vectors regenerated (the "yes" rows of S7 §9.7); phrase restore gives the same new `account_id` |
| 5 | `hp-session`: setup, the Braid rekey, `SessionState` `0x02` | M1b §15 vectors regenerated; new rekey-epoch Braid vectors |
| 6 | Python reference, scripts and transcripts | `gen.py` emits 19 and 24 fragments; 20 old scripts and 3 new ones; Rust equals Python on all 23; `transcripts.sha256` regenerated |
| 7 | `hp-node`, `hp-net`: sizes and counts | every M2–M4 test passes |
| 8 | `hp-bench` rows; the phone run | desktop and phone rows recorded |
| 9 | Report `docs/reports/M4c.md`, failures and NOT MEASURED first | — |

**Acceptance (all must hold, numbers reported as measured):**
- **A1.** HQC v5.1.0 official KATs (level 1, 100 records), XWH vectors, SLH-DSA ACVP vectors and the triple-signature tests pass.
- **A2.** M1's acceptance holds again with suite `0x02`:
  - 10 000 messages between two accounts of two devices each, with random loss, reordering and duplication, **crossing at least two rekey epochs**;
  - the forward-secrecy and post-compromise property tests, including a snapshot taken inside a rekey epoch;
  - Rust ≡ Python on 23 scripts;
  - phrase restore yields the same `account_id`.
- **A3.** Every earlier milestone's tests pass (M0–M4: the full gate as used on 2026-12-09, including `hp-netsim` `acceptance` and `app`).
- **A4.** Round trip plus a 10-minute fuzz run (in WSL or Linux) for every changed wire type and for `hp-hqc`'s decoders, with no crash.
- **A5.** A constant-time review of `hp-hqc`'s sampler and multiply call sites, and of `slh-dsa`'s signing, is recorded. Every item found is fixed or listed on the audit list.
- **A6.** First contact is re-measured with the §15.18 harness: seven phone-profile conditions × 30 runs, IW 20, at suite `0x02` sizes. It is compared with the same table at suite `0x01` (measured 2026-12-09 on `434434e`). Targets: knock p50 ≤ 3 s; joiner p50 ≤ 5 s, p95 ≤ 8 s. A miss is reported, not tuned.
- **A7.** Acceptance 5 of M4 (the flood) re-run at the new request size, with the reserved-tag quota of Q2.
- **A8.** `hp-bench` desktop and phone rows: XWH encaps and decaps, HQC v5.1.0, AIK triple sign and verify, setup on both sides.

---

## 7. Questions for the owner (step 0)

- **Q1. Retire suite `0x01`?** Recommended: yes (§3, item 6). The test accounts on the PC and the phone are then created again. **Owner, 2026-12-09: yes.**
- **Q2. The reserved invite tag at the larger request.** At `INVITE_TAG_QUOTA` = 128 KiB it holds 10 requests, not 18. Recommended: raise it to **232 KiB**, which keeps 18 (18 × 24 × 544 B = 235 008 B ≤ 237 568 B). It is an HLD §17 constant, so this is the owner's call. The anchor's memory cost per reserved tag grows by 104 KiB. **Owner, 2026-12-09: raise it to 232 KiB.**
- **Q3. `hp-hqc` without `unsafe`, or the x86 intrinsic in a crate outside the `hp-*` rule?** Recommended: without `unsafe` (§5.1). The phones are unaffected, and the audit is simpler. **Owner, 2026-12-09: drop it if it does not affect speed much.** **Measured on 2026-12-09:**
  - Setup: the friend's desktop (x86-64), `hqc51` Criterion benches, three rounds each, alternating.
  - The software copy differs only in the two `is_x86_feature_detected!("pclmulqdq")` checks, forced to `false`.
  - Medians, in µs:

    | HQC-1 | With PCLMULQDQ | Software multiply | Ratio |
    |---|---|---|---|
    | keygen | 94–101 | 283–369 | about 3× |
    | encaps | 184–197 | 439–690 | 2.4–3.6× |
    | decaps | 389–408 | 769–1 141 | 2–2.9× |

  - The software rounds are noisy. Absolute cost is at most 1.2 ms per operation.
  - Per first contact, that adds under 1 ms on each side, against a first contact of 3–6 s (under 0.03 %).
  - A rekey, every 30 epochs, adds under 2 ms.
  - Phones (ARM) already use the software multiply.
  - **Applying the owner's rule: dropped.** `hp-hqc` is `forbid(unsafe_code)` with the software multiply only.
- **Q4. HLink stays X-Wing only** (option B as chosen). Confirm. **Owner, 2026-12-09: confirmed.**

---

## 8. Audit list additions

- the XWH combiner;
- `KDF_OK_HQC`;
- `hp-hqc` (the port, the constant-time patch, the call-site argument order);
- `slh-dsa`;
- the triple-signature verify rule.
- **`hp-mint-gpu` and a lost GPU** (the stand-in's finding on the S24, 2026-12-12). The release profile has `panic = "abort"` (`Cargo.toml`), so a panic inside wgpu ends the app, not only the GPU's thread. Fixed: an uncaptured wgpu error and a lost device each set the minter's `broken` flag instead of panicking, and the GPU's thread checks the flag before every `submit`, `poll` and read, so a device known to be lost is not touched again (wgpu's `Device::poll` panics on a lost device). No fence wait is shorter than 5 ms: the S24's Adreno driver lost the device with 250 µs waits. The search then goes on on the CPU, as for a hung GPU (M4 §15.19). **What remains:** a loss that wgpu 30.0.2 first sees *inside* a `poll` still panics there. In `maintain`, a HAL wait error becomes `Err(Device(Lost))`, and only `Timeout` and `WrongSubmissionIndex` map to a `PollError`; anything else goes to `handle_error_fatal`. Under `panic = "abort"` that aborts the app. The postage is unaffected: a stamp is checked on the CPU either way. **For the owner to choose, for the UI milestone:**
  1. the app's release profile at `panic = "unwind"`, with the GPU's thread catching the panic (a larger binary, and every other panic then unwinds too); or
  2. the GPU minting in a separate process, so a lost device or a driver crash ends that process only (more moving parts, and the process has to be started and spoken to on each platform).
  A crash inside the driver itself (a signal, such as the SIGSEGV in `vkQueueSubmit` reported on PowerVR Rogue with wgpu ≤ 30.0.2, gfx-rs/wgpu#10677) is not a panic, and only option 2 contains it. The known case (gfx-rs/wgpu#10677, #10992) is patched in `vendor/wgpu-hal` (item 1b, approved by the owner on 2026-12-12); a separate process is still the only general containment. Two more items for the UI milestone, from the same research: one lock on pipeline creation (the Rogue shader compiler is not thread-safe, as Godot found), and a crash canary that turns the GPU off after a crash during minting.
