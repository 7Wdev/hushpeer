# Spike S7 — a second post-quantum family: HQC and SLH-DSA

Date: 2026-12-01. Brief: `docs/briefs/S7-pq-diversity.md`. Code: `spikes/pq-diversity/` (throw-away, outside the workspace; no `hp-*` crate touched, no workspace dependency added).

## Status, first

- **Done:**
  - library review and sizes;
  - desktop timings (two runs, within 4% except SLH-DSA keygen at 14%);
  - **phone timings** on the S25 Ultra's cpu7 (two runs on 2026-12-01, within 10% except the SHAKE rows, up to 28%; binary removed afterwards);
  - the cost model and the options.
- **The owner chose option (B)** (orchestrator, 2026-12-01).
- **The phone changed one recommendation:** the SLH-DSA crate is now RustCrypto `slh-dsa`, not `fips205` (§1, §3).
- **Constant-time review of `hqc-kem`** (§8): **fixable by a small patch, no need for another implementation.**
  - Two secret-address leaks in the fixed-weight samplers, which run in every decapsulation. A small patch to one file removes them; the official KATs still pass, at a cost of +6–11% on the desktop and +5–14% on the phone.
  - The ARM multiply flagged in §1 turned out not to be secret-indexed at any call site.
- **The attack papers were published on 2026-11-30** (§6). I read the authors' abstract as quoted in reports, and several secondary write-ups. I did not read the 283-page paper itself. On the abstract's own statement, the attack does not change the recommendation; it lowers the urgency.

## Recommendation

**Option (B):**

- **HQC-128 (KEM):** in the **signed prekey and the invite prekey only**. Every session setup and contact request carries one HQC ciphertext.
- **Ratchet:** the ML-KEM Braid stays as it is, plus an **HQC rekey every 30 post-quantum epochs**.
- **SLH-DSA-SHA2-128s:** added as a third signature **on the account key (AIK) only**.
- **Crates:**
  - RustCrypto `hqc-kem` with the small constant-time patch of §8, once FIPS 207 is final;
  - RustCrypto `slh-dsa` for SLH-DSA (revised after the phone run, §3).

Why this is enough against "record now, decrypt later": every key of a session descends from the setup secret.

- The SPQR root key starts from `SKscka`; the classical chain starts from `SKec`.
- Both come from the one setup KDF, so once one HQC secret enters that KDF, nothing derived from it can be recomputed from a recording without breaking HQC.
- That holds even if ML-KEM and X25519 both fall, and it covers all later epochs.

HQC inside every Braid epoch would add something only after a device compromise (post-compromise security against a quantum attacker who also stole the state). That is what the periodic rekey covers, at 10% of the cost.

Costs of (B), against today:

| | Today | (B) |
|---|---|---|
| Contact-mode setup message | 2 751 B, 7 bundles | 7 184 B, **19 bundles** |
| Contact request (invite) | 4 877 B, 13 bundles | 9 310 B, **24 bundles** |
| Requests per reserved invite tag (128 KiB) | 18 | **10** |
| Invite bundle / its DHT items | 4 870 B / 6 | 7 143 B / 8 |
| Prekey record (weekly, to every contact) | 4 619 B, 13 chunks | 6 860 B, 19 chunks |
| Manifest, 1 device / 8 devices | 8 625 / 31 705 B | 16 513 / 39 593 B |
| Braid, pieces per epoch | 72 | 72, plus a 210-piece rekey every 30 epochs (+10%) |
| HLink, QUIC, per-message bytes | — | unchanged |

Option (A), HQC everywhere ML-KEM is used, costs:

- 30 setup bundles and 41 request bundles (only 5 requests fit a reserved tag);
- 8 + ≥12 Bluetooth frames per HLink handshake instead of 3 + 3;
- **3.9× as many messages to heal per post-quantum epoch**;
- QUIC links cannot follow at all, because TLS has no HQC group.

Against a passive recorder, which is the threat the report describes, (A) buys nothing that (B) lacks. The one exception is link metadata, discussed in §5.

---

## 1. Libraries

Neither libcrux nor any formally verified library implements HQC or SLH-DSA. libcrux's published crates (checked on crates.io, 2026-12-01) cover ML-KEM, ML-DSA, SHA-3, curves and AEADs only.

### HQC

| Crate | Version | What it implements | Licence | Maintenance | Unsafe | Constant time | Audit / verification |
|---|---|---|---|---|---|---|---|
| **`hqc-kem` (RustCrypto/KEMs)** | 0.1.0-rc.0 (2026-07-11) | HQC **v5.0.0 spec (2025-08-22)**, tracking the reference code at commit `161cd4f` (2026-02-10, post-v5 sampling update). The README calls it "FIPS 207". | MIT OR Apache-2.0 | RustCrypto org; first release 2026-06; 49 k downloads | **Yes**: `unsafe` PCLMULQDQ intrinsics on x86-64, behind runtime feature detection. None on ARM. | Claimed (`subtle`, zeroize on drop); dudect-style smoke tests, ignored by default. **Corrected by the review in §8.** On non-x86 its carry-less multiply indexes an 8-entry table by operand bits, but at every call site the index comes from the public operand. That makes it safe today, by an undocumented argument order. **The real leaks are in the fixed-weight samplers:** stores, and in one case loads, at secret-dependent addresses, on every decapsulation. A small patch to one file removes them (§8). | None stated. Its test suite passes with the KAT files bundled in the crate. **Those are not the official vectors of any published HQC version** (§8.4): the crate implements an unreleased intermediate between v5.0.0 and the current v5.1.0. |
| `pqcrypto-hqc` | 0.2.2 (2025-08) | PQClean C code of the **2023-04-30 round-4 HQC** (pk 2 249 B). That is not the v5 that NIST selected: it is incompatible and outdated. | MIT OR Apache-2.0 | rustpq | FFI to C | PQClean "clean" | — |
| `lib-q-hqc` | 0.0.12 | HQC, pure Rust | Apache-2.0 | one small org; its own README calls it "not production-ready" in recent versions | not checked | — | — |
| `hqcr` | 0.3.0 | self-described learning project | MIT OR Apache-2.0 | 60 downloads | — | — | — |
| `oqs` | 0.11.0 | liboqs bindings (C) | MIT OR Apache-2.0 | OQS | FFI | liboqs | — |

**Standard status.** NIST selected HQC on 2025-03-11. My searches found no public FIPS 207 draft as of late October 2026. `hqc-kem`'s README links a "FIPS 207 ipd" page I could not confirm exists. Treat the byte format as **v5.0.0, not yet a FIPS**. If FIPS 207 changes it, as FIPS 203 changed Kyber, every stored HQC key would need a version bump.

**Recommendation: `hqc-kem`, pinned exactly; nothing else is current, pure Rust and maintained.** Conditions before adoption:

1. Apply the constant-time sampling patch of §8 (tested: KATs pass, +5–14% cost), ideally upstream. Pin the multiply's secret-operand convention with a comment and test, or move AArch64 to PMULL.
2. Cross-check the KATs against the files from pqc-hqc.org.
3. Wait for FIPS 207, or accept a format bump later.
4. Put it on the external audit list.

It has the same "experimental" standing that the owner accepted for libcrux's incremental ML-KEM.

### SLH-DSA (FIPS 205, final 2024-08-13)

| Crate | Version | Licence | Unsafe | Constant time | Tests | Notes |
|---|---|---|---|---|---|---|
| **`fips205` (IntegrityChain)** | 0.5.0 (2026-10-23), stable API | MIT OR Apache-2.0 | **none** (`#![deny(unsafe_code)]`), `no_std`, no allocation | **Claimed and stated precisely:** keygen and signing never branch or index on secret data; same hash-call count per signature; checked by review, call counting and dudect. Verify makes no claim (it needs none). | NIST ACVP keyGen/sigGen/sigVer and SLotH KATs in the repository's tests (the published crate ships only keyGen) | Uses `rand_core` **0.6**, a second copy next to the workspace's 0.10. Avoidable with `keygen_from_seed` and an adapter for the hedged randomness. |
| RustCrypto `slh-dsa` | 0.2.0-rc.5 (2026-04-28) | Apache-2.0 OR MIT | none found | not claimed | in repo | README: "never been independently audited". `rand_core` 0.10 matches the workspace. **1.6× faster** at SHA2-128s signing on the desktop. |
| `pqcrypto-sphincsplus` | 0.7.2 | MIT OR Apache-2.0 | FFI | — | — | SPHINCS+ round 3, **not FIPS 205**: excluded. |

**Recommendation (revised after the phone run): RustCrypto `slh-dsa`.**

- **Speed on ARM.** On the phone, `fips205` signs SLH-DSA-SHA2-128s in 0.63 s against `slh-dsa`'s 0.13 s (4.9×; 1.6× on the desktop). The cause: `fips205` depends on `sha2` **0.10**, which uses the ARMv8 SHA-2 instructions only with its `asm` feature, a C/assembly crate (`sha2-asm`). Without it SHA-256 runs in software. `slh-dsa` uses `sha2` **0.11**, the version the workspace already has, which uses the instructions natively.
- **Fewer duplicate dependencies.** `slh-dsa` also shares the workspace's `rand_core` 0.10.
- **The cost:** `slh-dsa` makes no constant-time claim and is a release candidate. In SLH-DSA, secret data enters only as hash inputs, and the tree and leaf indices are public in the signature, so the review is small. It should still be done; add it to the M4c brief.
- **When to prefer `fips205`:** if a documented constant-time claim outweighs a C/asm dependency, `fips205` with `sha2/asm` enabled is the alternative.

## 2. Sizes (B; "M" = 1024 B link frames)

| Object | HQC-128 | HQC-192 | HQC-256 | for comparison |
|---|---|---|---|---|
| Public key | 2 241 (2.19 M) | 4 514 (4.41 M) | 7 237 (7.07 M) | ML-KEM-768 1 184 (1.16 M); X-Wing 1 216 |
| Ciphertext | 4 433 (4.33 M) | 8 978 (8.77 M) | 14 421 (14.08 M) | ML-KEM-768 1 088 (1.06 M); X-Wing 1 120 |
| Secret key as the crate stores it | 2 321 | 4 602 | 7 333 | storable as a 32 B seed (`generate_key_deterministic`) |
| Shared secret | 32 | 32 | 32 | |

| Signature set | Public key | Signature | for comparison |
|---|---|---|---|
| SLH-DSA-SHA2-128s | 32 | 7 856 (7.67 M) | ML-DSA-65 1 952 / 3 309 (3.23 M); Ed25519+ML-DSA-65 hybrid signature 3 373 |
| SLH-DSA-SHAKE-128s | 32 | 7 856 (7.67 M) | |
| SLH-DSA-SHA2-128f | 32 | 17 088 (16.69 M) | |
| SLH-DSA-SHAKE-128f | 32 | 17 088 (16.69 M) | |

## 3. Speed

### Desktop (AMD Ryzen 7 9800X3D; libcrux with AVX2, `hqc-kem` with PCLMULQDQ), median µs, two runs

| Operation | Run 1 | Run 2 | ×ML-KEM-768 / ×ML-DSA-65 |
|---|---|---|---|
| ML-KEM-768 keygen / encaps / decaps (libcrux 0.0.12) | 12.9 / 11.4 / 12.0 | 13.4 / 11.8 / 12.1 | 1 |
| ML-DSA-65 sign / verify (libcrux; one fixed input, so sign is indicative only, S4) | 100.5 / 38.1 | 100.5 / 38.2 | 1 |
| HQC-128 keygen / encaps / decaps | 78.1 / 155.3 / 259.0 | 78.0 / 155.0 / 258.4 | 6 / 14 / 22 |
| HQC-192 | 230.6 / 461.9 / 729.4 | 230.4 / 460.7 / 728.1 | 18 / 40 / 61 |
| HQC-256 | 434.8 / 874.3 / 1 373.8 | 434.3 / 869.9 / 1 374.3 | 34 / 77 / 114 |
| SLH-DSA-SHA2-128s keygen / sign / verify, `fips205` | 26 967 / 170 966 / 166 | 23 100 / 170 906 / 172 | sign 1 700, verify 4 |
| same, RustCrypto `slh-dsa` (sign / verify) | 107 043 / 113 | 107 190 / 109 | sign 1 070, verify 3 |
| SLH-DSA-SHA2-128f, `fips205` | 344 / 8 197 / 498 | 344 / 9 070 / 493 | |
| same, RustCrypto | — / 5 139 / 320 | — / 5 114 / 314 | |
| SLH-DSA-SHAKE-128s, `fips205` | 134 145 / 1 004 962 / 991 | 131 477 / 1 006 575 / 1 056 | |
| same, RustCrypto | — / 1 042 981 / 967 | — / 1 007 588 / 953 | |
| SLH-DSA-SHAKE-128f, `fips205` | 2 041 / 48 002 / 2 843 | 2 040 / 48 437 / 2 823 | |
| same, RustCrypto | — / 48 148 / 2 858 | — / 48 073 / 2 809 | |

This run's libcrux figures agree with S4's desktop figures (ML-KEM 9.8–10.8 µs, ML-DSA verify 38.2 µs).

- **HQC-128 costs about 0.5 ms for a full exchange** (keygen + encaps + decaps). Per setup that is nothing, so CPU stays irrelevant, as HLD §2.1 concluded.
- **SHA2 beats SHAKE by 6–10× for SLH-DSA** on this CPU (SHA-NI). On the phone, RustCrypto's SHA2-128s signs 6× faster than SHAKE-128s (0.13 vs 0.69–0.76 s), because it uses the ARMv8 SHA-2 instructions. `fips205` does not use them (§1, §3).
- **SLH-DSA-128s signing takes 0.1–0.17 s on the desktop.** It takes 0.13 s on the phone (RustCrypto). That is acceptable for rare objects, and would be tolerable for group operations too; their bytes, not their CPU, are the reason to leave them out (§4.5).

### Phone (Galaxy S25 Ultra, cpu7 at 4.47 GHz, `taskset 80`), median µs, two runs, 2026-12-01

The binary is built with `LIBCRUX_DISABLE_SIMD128=1` and has no NEON symbols, so libcrux runs its portable code, as Hushpeer does. HQC runs its non-x86 multiply (§8).

| Operation | Run 1 | Run 2 | phone / desktop |
|---|---|---|---|
| ML-KEM-768 keygen / encaps / decaps (libcrux portable) | 20.3 / 20.3 / 24.2 | 19.1 / 21.6 / 27.1 | 1.6–2.0 |
| ML-DSA-65 sign / verify | 208.0 / 50.3 | 211.4 / 50.3 | 2.1 / 1.3 |
| **HQC-128 keygen / encaps / decaps** | **129.8 / 259.4 / 418.4** | 130.2 / 268.2 / 430.0 | 1.6–1.7 |
| HQC-192 | 403.4 / 812.0 / 1 270.5 | 417.3 / 837.7 / 1 302.7 | 1.7–1.8 |
| HQC-256 | 771.0 / 1 552.3 / 2 400.0 | 795.1 / 1 590.9 / 2 463.1 | 1.8 |
| SLH-DSA-SHA2-128s keygen / sign / verify, `fips205` | 72 500 / 625 523 / 580 | 73 707 / 636 714 / 618 | 2.7 / 3.7 / 3.5 |
| **SLH-DSA-SHA2-128s sign / verify, RustCrypto** | **126 983 / 125** | 126 382 / 123 | 1.2 / 1.1 |
| SLH-DSA-SHA2-128f, `fips205` | 1 270 / 28 246 / 1 666 | 1 270 / 30 066 / 1 799 | 3.4–3.7 |
| SLH-DSA-SHA2-128f sign / verify, RustCrypto | 5 740 / 348 | 6 078 / 363 | 1.1 |
| SLH-DSA-SHAKE-128s, `fips205` | 111 863 / 861 319 / 1 076 | 113 039 / 875 123 / 922 | 0.8–1.1 |
| SLH-DSA-SHAKE-128s sign / verify, RustCrypto | 761 195 / 687 | 685 249 / 809 | 0.7 |
| SLH-DSA-SHAKE-128f, `fips205` | 1 917 / 45 820 / 2 521 | 2 376 / 51 861 / 3 087 | 0.9 |
| SLH-DSA-SHAKE-128f sign / verify, RustCrypto | 30 124 / 1 744 | 37 685 / 2 231 | 0.6 |

- This run's libcrux figures agree with S4's phone core-7 portable figures (ML-KEM 10.4–14.5 µs; ML-DSA verify 51.6 µs) within about 1.5–2×. This spike measures single calls and S4 measured batches, so read ratios, not absolute values.
- **HQC-128 on the phone: a full exchange costs about 0.8 ms, about 13× ML-KEM.** That is still nothing for once-per-setup work, and the bytes stay the cost. With the constant-time sampling patch of §8 it is 5–14% slower (§8).
- **SLH-DSA-SHA2-128s signing: 0.13 s on the phone with RustCrypto**, fine for manifests and recovery objects. With `fips205` it is 0.63 s, because it hashes in software (§1).
- **On ARM, SHA2 is not faster than SHAKE when the SHA-2 instructions are not used:** `fips205`'s SHA2 and SHAKE sets cost about the same there.

## 4. Cost in Hushpeer (computed, not built; `spikes/pq-diversity/costs.py`, output in `costs-output.txt`)

Units:

- A fragment or bundle carries 393 B of an object (M1b §6.4).
- A content chunk carries 370 B (§6.6).
- Frame bodies are 491 B (S, Bluetooth) and 1 003 B (M).
- Air time uses the 6–12 kbit/s that HLD §12 assumes for 1–2 Bluetooth hops. It is a proxy until spike S2 measures real throughput.

### 4.1 The combined KEM (X-Wing + HQC)

- **Sizes:** public key 1 216 + 2 241 = **3 457 B** (3.38 M); ciphertext 1 120 + 4 433 = **5 553 B** (5.42 M).
- **Proposed secret:** `SHA3-256(label ‖ ss_xwing ‖ ss_hqc ‖ ct_xwing ‖ ct_hqc ‖ SHA3-256(pk_hqc))`.
  - X-Wing itself omits the ML-KEM ciphertext because ML-KEM is ciphertext-binding. HQC's binding properties are less studied, so hashing its whole ciphertext, plus a hash of its public key, is the conservative choice. It costs a few µs.
  - This is a Hushpeer construction, not a standard one, so it belongs on the audit list. If an IETF KEM-combiner draft settles, follow it instead.
- **Level:** HQC-128 (NIST category 1).
  - Under "secure if any component holds", it is the fallback only if the lattice parts fail. Category 1 is AES-128-equivalent there.
  - HQC-192 would roughly double every number below; it is in `costs-output.txt`.

### 4.2 HLink handshake (HLD §7.1)

| Message | Today | +HQC-128 |
|---|---|---|
| 1: `e, xwing_pk` | 1 248 B: 3 S / 2 M frames | 3 489 B: 8 S / 4 M |
| 2: `e, …, xwing_ct, …` (only the KEM part counted, so a lower bound) | ≥1 152 B: 3 S | ≥5 585 B: 12 S |
| On Bluetooth, messages 1+2 | 3 072 B, 2–4 s | 10 240 B, **7–14 s** |

- The resumption ticket (24 h) avoids repeating this per reconnect. Radio links rotate `node_key` every 15 min, though, and every new link pays the full cost.
- QUIC links use TLS `X25519MLKEM768`. No TLS group with HQC exists, so HQC there would need an extra exchange inside the TLS tunnel.
- **What the link layer protects is metadata only** (tags, timing inside frames): every bundle is already end-to-end encrypted.

### 4.3 First contact and session setup (HLD §5.3, §6.1)

| Variant | Contact-mode setup | Contact request (invite) | Requests per reserved tag (128 KiB; bytes only) |
|---|---|---|---|
| Today | 2 751 B, 7 bundles | 4 877 B, 13 bundles | 18 (21) |
| HQC on both legs, SPK/prekey and DIK; DIK key in `I` grows (option A) | 11 617 B, 30 | 15 984 B, 41 | **5** (6) |
| HQC on the prekey leg only; DIK stays X-Wing (option B) | 7 184 B, **19** | 9 310 B, **24** | **10** (11) |

On Bluetooth, the option (B) request is 12.3 KB on air (8–16 s), against 6.7 KB (4–9 s) today.

Long-lived keys and objects:

- The invite bundle grows by 2 241 B per HQC key: 6 DHT items become 8 in (B) and 11 in (A).
- The prekey record grows from 4 619 to 6 860 B, 13 to 19 chunks. It is sent weekly to every contact, in both options.
- Making the DIK an X-Wing+HQC key (option A) adds 2 241 B per device to every manifest.

### 4.4 ML-KEM Braid (HLD §6.2)

Per epoch today: header 2 + `ek_vector` 36 + `ct1` 30 + `ct2` 4 = **72 pieces** (2 304 B).

**HQC inside every epoch (A).** HQC has no incremental interface: encapsulation needs the whole public key, so its 71 + 139 = 210 pieces run after the key is complete, not in parallel.

- That gives 282 pieces per epoch, **3.9× as many messages before an epoch completes**, so post-compromise healing is 3.9× slower.
- With HQC-192 it would be 6.9×.

**Periodic HQC rekey (B):** a 210-piece exchange whose secret is mixed into the SPQR root key. Every 5 / 10 / 30 epochs that costs +58% / +29% / **+10%** in messages per epoch.

**Its value:** it restores post-compromise security against an attacker who has broken lattices *and* stolen device state. Without that combination, the HQC secret from the setup already protects every later key against a recorder (see the Recommendation).

### 4.5 Manifests, prekeys and group operations with SLH-DSA

| Object | Today | + SLH-DSA-SHA2-128s | + SLH-DSA-SHA2-128f |
|---|---|---|---|
| Hybrid signature | 3 373 B | 11 229 B (Ed25519 + ML-DSA-65 + SLH-DSA) | 20 461 B |
| Manifest, 1 device (signature on the AIK only, DIK unchanged) | 8 625 B, 24 chunks | 16 513 B, 45 chunks | 25 745 B |
| Manifest, 8 devices | 31 705 B, 86 chunks | 39 593 B, 108 chunks | 48 825 B |
| Prekey record, if the DSK also gets SLH-DSA | 4 619 B | 14 716 B with HQC SPK, 40 chunks, **weekly to every contact** | — |
| Group operation | 3 373 B signature | +7 856 B, +21 chunks per operation | +46 chunks |

**On the AIK only.** It signs manifests, which change only when devices change, and recovery objects. That makes the cost rare, and it protects the single most damaging forgery: adding a device to someone's account.

**DSK signatures (prekey records, group operations) are left out.**

- Prekey records are weekly and fan out to every contact; group operations are frequent in active groups. Signing them would cost 2–3× in bytes, and 0.13 s of CPU per signature on the phone (RustCrypto, SHA2-128s).
- Signatures are not exposed to "record now, decrypt later". A forgery needs a working attack at the time it is used. A DSK upgrade can therefore follow later, through `suite_id`, before such an attack is practical.

**The 128s sets, not 128f.** Half the bytes for 20× the signing time, which is the right trade for rare objects. Within 128s, SHA2 is 6–10× faster than SHAKE.

### 4.6 What grows over radio (M6)

On Bluetooth only first-contact and link-setup traffic grows. Chat messages do not grow in either option: the bundle and envelope sizes are unchanged, and the Braid pieces travel in the existing body space.

| Traffic | Today | Option (B) | Option (A) |
|---|---|---|---|
| Contact-mode setup, per device pair | 7 bundles | 19 bundles | 30 bundles |
| Contact request | 13 bundles | 24 bundles | 41 bundles |
| HLink handshake | 3 + 3 S frames | unchanged | ≥8 + ≥12 S frames |
| Braid healing | as today | +10% messages | ×3.9 messages |

## 5. Options

| | (A) HQC wherever ML-KEM is used | (B) HQC on long-lived and first-contact secrets, periodic ratchet rekey |
|---|---|---|
| Recorded messages, if lattices and X25519 fall | protected | **protected** (all keys descend from an HQC-protected setup secret) |
| Recorded link metadata (HLink) | protected on HLink; **not** on QUIC (no TLS group) | not protected: lattice + X25519 only |
| Post-compromise security against a lattice-breaking attacker | every epoch, 3.9× slower healing | every 30 epochs (configurable) |
| Setup / request bundles | 30 / 41 | **19 / 24** |
| Requests per reserved invite tag | 5 | **10** |
| HLink on Bluetooth | 3.3× the bytes, 7–14 s | unchanged |
| Manifest growth per device | +2 241 B (DIK) | none (only +7 888 B per manifest for the AIK's SLH-DSA) |
| New code | HQC in HLink, setup, Braid (non-incremental lane), combiner; QUIC unsolved | combiner; one HQC ciphertext in setup and request; a rekey message type in the ratchet |

**Recommended: (B).**

- **It closes the gap the report raises.** Recorded traffic stays protected if lattices fall, at roughly half of (A)'s extra first-contact bytes (+12 setup and +11 request bundles, against +23 and +28) and with no per-message or per-epoch cost to speak of.
- **What (A) adds is narrow:** recorded link metadata and faster quantum-safe healing after device theft. It does not justify 3.9× slower healing for everyone, 41-bundle requests, or a QUIC gap that cannot be closed anyway.
- **One related open point:** if link metadata becomes a priority later, HQC on HLink can be added on its own.

## 6. The attack papers (published 2026-11-30)

Anthropic published four papers. The lead one is "Galactic quasi-polynomial quantum algorithms for integral and module lattices". From reports quoting the abstract:

- The quantum algorithms solve random search Module-LWE with short secret and error, for module lattices of small rank over power-of-two cyclotomic rings.
- The running time is quasi-polynomial for fixed rank but exponential in the rank.
- The authors state the algorithms are **not practical for ML-KEM or ML-DSA parameters** ("galactic").
- A review group puts the cost at about 2^1000 quantum operations even for the smallest parameter sets.
- There is no classical improvement and nothing against unstructured lattices.

**Effect on this spike:**

- There is no practical threat to the deployed parameters, so there is no emergency, and nothing has to change before M3 is done. The owner's plan, adopt after M3, fits.
- The direction still holds. The result is a new structural weakness in exactly the lattice family Hushpeer depends on for all its post-quantum security, so a second, unrelated family stays prudent. The authors and outside reviewers recommend hybrid, crypto-agile designs, which (B) is.
- It also tilts the choice further towards (B): the residual risk is long-term, which is the recorder threat (B) covers, not an imminent break.

Sources (secondary; the primary text was not read):

- [The Block, 2026-12-01](https://www.theblock.co/news/ecosystems/2026-12-01-a-complete-nothingburger-anthropic-releases-lattice-cryptography-research-says-findings-pose-no-practical-threat-today-448218)
- [Quantum Computing Report](https://quantumcomputingreport.com/anthropic-publishes-ai-discovered-quasi-polynomial-quantum-algorithm-for-structured-lattices/)
- [CSA research note](https://labs.cloudsecurityalliance.org/research/csa-research-note-structured-lattice-monoculture-pqc-2026120/)
- [alphaXiv listing](https://www.alphaxiv.org/abs/2611.quantum-algorithms-module-lattices), which I could not open.

## 7. Open items

1. ~~Phone timings~~: done (§3).
2. **`hqc-kem` constant-time** (review and patch in §8; remaining points below): a constant-time review of the non-x86 multiply; a KAT cross-check against pqc-hqc.org; FIPS 207 status.
3. **The X-Wing+HQC combiner** is a Hushpeer construction and goes on the audit list.
4. **If (B) is adopted:**
   - **Wire changes:** the prekey record, the invite bundle, `SetupMessage` and `ContactRequest` grow, and the ratchet gets a rekey message, each with a version bump.
   - **Constants:** `PREKEY` sizes and an `HQC_REKEY_EPOCHS = 30` would be new §17 constants.
   - **Relay quota:** the reserved-tag quota then holds 10 requests, not 18. The owner may want to raise it.
5. **TLS has no HQC group**, so QUIC links stay lattice + X25519 under both options.

## Owner decision (2026-12-01)

**Option B is adopted:**
- HQC-128, as an X-Wing+HQC combined KEM, on the signed prekey and the invite prekey;
- an HQC rekey of the Braid every 30 epochs;
- SLH-DSA-SHA2-128s as a third signature on the AIK.

Two things come before building:
- a constant-time review of `hqc-kem`, because its ARM carry-less multiply is not access-uniform;
- the phone timings.

It is scheduled as its own milestone right after M4 (call it M4c, the crypto diversity milestone), so it does not collide with the M4 work in `hp-session` and `hp-identity`.

## 8. Constant-time review of `hqc-kem` 0.1.0-rc.0

Asked by the orchestrator after the owner chose (B), 2026-12-01. It is a source review of every function that touches secret data (key generation, encapsulation, decapsulation), followed by a patch and a measurement. It is not a formal analysis, and there was no microarchitectural test. The secrets are:

- the decryption vectors `y`, `x` and their 32 B seed;
- the encryption vectors `r1`, `r2`, `e` and the seed `θ` they come from;
- the message `m` and `m'`;
- the shared secret.

### 8.1 Findings

| # | Where | What | Verdict |
|---|---|---|---|
| 1 | `sampling.rs` `sample_fixed_wt_rej` (`y`, `x`) | Sets bit `pos` with `v[pos >> 6] \|= …`, and detects duplicates by **reading** `v[pos >> 6]`, so the address depends on the secret position. Runs at key generation **and on every decapsulation**, because `pke_decrypt` re-samples `y` from the seed: an attacker can make the victim repeat the identical secret access pattern at will. | **Leak.** Cache-line granularity (about 35 lines for HQC-128) is enough for Prime+Probe or similar from a co-resident process, which on a phone means another app. Fixed by the patch. |
| 2 | `sampling.rs` `sample_fixed_wt_mod` (`r1`, `r2`, `e`) | The same secret-indexed store. Runs in encapsulation **and in the re-encryption inside every decapsulation**, where `θ'` comes from the decrypted `m'`. | **Leak.** This is the class of weakness that earlier HQC timing attacks targeted, in the re-encryption of the FO transform. Fixed by the patch. |
| 3 | `poly.rs` `acc_bgtz::base_mul_acc` (non-x86 carry-less multiply) | Indexes an 8-entry table of multiples of operand `a` with 3-bit windows of operand `b`. At all four call sites (`y·h`, `r2·h`, `r2·s`, `y·u`) the secret is the first argument of `vect_mul`. It becomes `a`, the table *contents*; the index comes from the public `h`, `s` or `u`. Karatsuba keeps the sides apart; the top-bit repair is mask arithmetic. | **Safe today, fragile.** Nothing documents or enforces the argument order, so a future call with the operands swapped would leak. Fix by documentation and a test, or with AArch64 PMULL (`vmull_p64`, constant-time, faster; needs `unsafe` intrinsics as the x86 path already does). |
| 4 | `poly.rs` x86 path | PCLMULQDQ behind runtime detection; the only `unsafe` in the crate. | Constant-time. |
| 5 | `gf256.rs`, `reed_solomon.rs`, `fft.rs`, `reed_muller.rs`, `code.rs` | GF(2⁸) multiplication is bitwise and masked. The `GF_EXP`/`GF_LOG` tables are indexed only by public exponents or subset sums. Berlekamp-Massey uses masks, with a fixed iteration count and a break at a fixed step. The FFT branches on public sizes only. The Reed-Muller encoder and maximum search are masked. | No secret-dependent branch or address found. |
| 6 | `kem.rs` `decaps` | Re-encryption compared with `ctutils::CtEq`; the implicit-rejection key is selected byte by byte with `CtSelect`; intermediates are zeroized. | Constant-time. |
| 7 | `sample_fixed_wt_rej` loop | The number of iterations depends on rejected candidates (`val ≥ n_rej`, probability about 0.07% per candidate) and on duplicates. | **Residual, accepted.** It is a per-key constant and says nothing usable about positions. The reference implementation has the same structure, and making it fixed-length would break the KATs. |
| 8 | Whole-operation timing | The crate's dudect tests time whole operations (valid vs corrupted ciphertext; two keygen seeds). | Cannot see findings 1 and 2, which change addresses, not instruction counts. Not run. |

### 8.2 The patch (`spikes/pq-diversity/hqc-kem-ct/src/sampling.rs`, every change marked `S7 patch`)

- `ct_set_bit(v, len, pos)`: reads and writes every word of the vector and ORs the bit under a mask derived from `pos`, so there is no secret address. Both samplers set their bits with it.
- The rejection sampler keeps its accepted positions in a list:
  - duplicates are found by masked comparison with every slot (sentinel `u32::MAX` in unused ones);
  - the new position is written by a masked scan over all slots, because the slot index, the count, is secret too;
  - the vector is built with `ct_set_bit` at the end;
  - the list is zeroized.
- One file: 53 lines added (35 of code, the rest comments) and 17 removed. The accept/reject sequence and the XOF consumption are unchanged, so outputs are bit-identical.

**Checked:**

- The crate's KAT tests pass with the patch: 100 official vectors per level, HQC-128/192/256. They include many duplicate rejections, since at `w = 66` and `n = 17 669` about 12% of vectors hit one.
- The crate's other tests also pass.

Cost, median µs; the phone runs alternate the original and the patched binary:

| | Desktop original → patched | Phone cpu7 original → patched (two runs each) |
|---|---|---|
| HQC-128 keygen | 78 → 87 (+11%) | 130 / 139 → 144 / 159 (+11–14%) |
| HQC-128 encaps | 155 → 166 (+7%) | 261 / 278 → 283 / 311 (+8–12%) |
| HQC-128 decaps | 259 → 274 (+6%) | 423 / 442 → 445 / 492 (+5–11%) |
| HQC-192 decaps | 729 → 777 (+7%) | 1 293 / 1 294 → 1 543 / 1 441 (+11–19%) |
| HQC-256 decaps | 1 374 → 1 480 (+8%) | 2 418 / 2 618 → 2 929 / 2 739 (+5–21%) |

A full HQC-128 exchange stays under 1 ms on the phone. Raw output: `spikes/pq-diversity/pc-hqc-ct.txt` and `phone-cpu7-hqc-ct.txt`.

### 8.3 Verdict

**Fixable by a small patch; no reason to switch implementations.**

- The leaks sit in one well-delimited place, the samplers.
- The arithmetic, the decoders and the FO check are already constant-time.
- The alternatives are worse:
  - `pqcrypto-hqc`: the outdated 2023 HQC, in C;
  - `oqs`: C, through liboqs;
  - `lib-q-hqc`: self-declared not production-ready.

**For M4c:**

1. Use `hqc-kem` with this patch: upstream it to RustCrypto/KEMs, or vendor the one file until a release carries it. **Superseded by §8.4:** port the crate to HQC v5.1.0 first, then redo this patch there.
2. Make the multiply's operand convention explicit. Name the parameter `secret`, add a test that swapping the operands is never done, or use AArch64 PMULL.
3. Cross-check the KAT files against pqc-hqc.org.
4. Re-check the crate when FIPS 207 is published.
5. Keep it on the external audit list, with the X-Wing+HQC combiner.

### 8.4 Cross-check of the KATs against the official HQC vectors (2026-12-02)

**Result: `hqc-kem` 0.1.0-rc.0 matches neither official HQC release. Its KAT files are not the official ones of any published version. The CT-patched copy gives exactly the crate's outputs, so it matches neither either.**

### Sources

| Source | Where | Version | Fetched |
|---|---|---|---|
| HQC team, official repository | `https://gitlab.com/pqc-hqc/hqc`, linked from `https://pqc-hqc.org/resources.html` | tag **v5.0.0**, commit `f46e54222`, 2025-08-22 | 2026-12-02, through the GitLab API (`repository/files/…/raw?ref=<tag>`) |
| same | same | tag **v5.1.0**, commit `06567ccba`, 2026-10-26: the current release; the site's specification PDF is "v5.1", dated 2026-11-09 | 2026-12-02 |
| `hqc-kem` 0.1.0-rc.0 | `kat/hqc-{1,3,5}.rsp` in the published crate | claims "official reference at commit `161cd4f` (2026-02-10, post-v5.0.0 sampling update)" | crates.io |

The official code is public domain (its `LICENSE`).

The public history has no commit `161cd4f`. It goes straight from v5.0.0 to the v5.1.0 commits, all dated 2026-10-26. `hqc-kem` therefore tracks an **unreleased intermediate** that is no longer reproducible from the official repository.

### SHA-256 of the KAT files (`kats/ref/hqc-N/PQCkemKAT_*.rsp`)

| Level | Official v5.0.0 (`PQCkemKAT_2321/4602/7333.rsp`) | Official v5.1.0 (`PQCkemKAT_32.rsp`) | `hqc-kem` 0.1.0-rc.0 `kat/` |
|---|---|---|---|
| HQC-1 | `84c3812eedbddde674e0a5370ecc9bfd0f71a0006cf7bcf2b1e2e26363d638a7` | `c3f6ce304a00685e3aa356ef7cd81dbb35d985a1ff7123610bed9582e3638c1e` | `f4135530c7c6bab0d2a49eca78118310c06721518d8df3774cc5201e66ae9cd2` |
| HQC-3 | `ba3f3d1e70fe73c666bede150ca7dbd0f332fc02959fe5178f8de8141b712b14` | `7dcb2b670d1e108c0d7dc0c88b466c63c121de5ac4f96fd2e868c7040065a4ff` | `edbb4725ddc4e882fea460c9d04ca6499266be3d6cacd2909c05c744fc45901b` |
| HQC-5 | `43dd50d6f91d9d85085558e66e2ec0168b403ded47c6dad43cd2acfddca2f618` | `e5066df4ec3dbe012d60a4a66ce5e0c2f1996d11af8a8eb66333f15b51095edb` | `68d45adf1528f09554c452a5cde29929f73369b1d5374835252118c55541af5a` |

### Record-by-record comparison (100 records per level)

| | `seed` | `pk` | `sk` | `ct` | `ss` |
|---|---|---|---|---|---|
| crate vs v5.0.0, all three levels | 100/100 equal | **0/100** | **0/100** | **0/100** | **0/100** |
| crate vs v5.1.0, all three levels | 0/100 (new seeds) | 0/100 | 0/100 | 0/100 | 0/100 |

**Direct check.** I replaced the crate's KAT files with the official v5.0.0 ones and ran its own KAT harness. Before the swap it passes; after it, `test_hqc128_kat`, `test_hqc192_kat` and `test_hqc256_kat` all **fail** at the first record. The round-trip tests still pass. The patched copy produces the same outputs as the crate (its KATs pass, §8.2), so the same holds for it.

### Sizes

The size table in §2 is not affected:

- **v5.1.0** keeps the public key and ciphertext sizes: 2 241 / 4 433 (HQC-1), 4 514 / 8 978 (HQC-3), 7 237 / 14 421 (HQC-5).
- The secret key becomes a **32 B seed** (`dk_kem = seed_kem`, "compressed format").

### What v5.1.0 changed (its CHANGELOG)

- HQC-KEM API;
- compressed `dk_kem`;
- `w`, `w_r`, `w_e` (HQC-1: 67 / 76 / 76; HQC-3: 101 / 114 / 114; HQC-5: 132 / 150 / 150);
- the GF(2⁸) polynomial;
- sampling;
- the RM(1,7) generator matrix;
- the XOF domain separator;
- faster RS decoding.

Every one of these changes the bytes.

### Other Rust crates

- **None implements v5.1.0.**
- RustCrypto/KEMs has had no functional `hqc-kem` change since 0.1.0-rc.0 (2026-07-11), and no open issue about v5.1.
- `lib-q-hqc` 0.0.12 targets v5.0.0. Its own audit notes say its KEM KATs are "self-generated … NOT official HQC reference data".
- The NIST FIPS 207 draft is still not found. Whether it will follow v5.1.0 is unknown, but v5.1.0 is the HQC team's current release, after NIST's selection.

### Consequence for M4c (revises §8.3 item 1)

1. **Target HQC v5.1.0, not the crate's intermediate.** The bytes differ from every published version, and Hushpeer keys must be interoperable with a published specification.
2. **Port `hqc-kem` to v5.1.0** inside M4c: vendor it, change the parameters, sampling, GF(2⁸) polynomial, RM matrix, XOF domain separator, 32 B secret key and API, then upstream.
   - The official v5.1.0 KAT files above (hashes recorded), the `intermediates_values` files and `kats/rs/*/rs.tv` give byte-level checks at every stage.
   - The reference is public domain, so a straight port is clean.
3. **Redo the constant-time patch of §8.2 on the v5.1.0 sampler.** "Update sampling" changed that code, so the patch does not carry over verbatim. The finding and its fix do: never index `v` by a secret position.
4. **The Python reference** (M1-R) needs an HQC v5.1.0 implementation of its own for the M4c transcripts. It can be checked against the same official KATs.
5. If FIPS 207 later differs from v5.1.0, the `suite_id` of §9 is bumped again.

---

### 8.5 Port to HQC v5.1.0: `spikes/pq-diversity/hqc51/` (2026-12-02)

**Result: the port passes every official v5.1.0 vector at all three levels.** The constant-time review is redone on it, and it costs the same as the patched crate except in decapsulation, which is 28–40% slower (below).

**What it is.** A copy of `hqc-kem` 0.1.0-rc.0, keeping its MIT OR Apache-2.0 licence, ported to the official reference **v5.1.0**:

- tag `v5.1.0`, commit `06567ccba`;
- source archive SHA-256 `66fa3238403dc45bf3b63d097c05d307407d6bf5655582d536ced4c2a0464c7f`;
- public domain.

Provenance and a per-file table are in `hqc51/PROVENANCE.md`.

| Changed | From → to |
|---|---|
| Weights `w / w_r / w_e` | 66/75/75 → **67/76/76** (and 101/114/114, 132/150/150) |
| Secret key | `pk ‖ dk_pke ‖ sigma ‖ seed_kem` (2 321 B) → **`seed_kem`, 32 B**. Decapsulation re-derives `seed_pke`, `sigma` and the PKE key pair. |
| XOF | always `SHAKE256(seed ‖ 0x01)` → plain `SHAKE256(seed)` for PKE seeds and θ; `SHAKE256(seed_kem ‖ k)` for the KEM seed |
| GF(2⁸) | 0x11D, α = 2 → **0x11B, α = 3**; new RS generator polynomials |
| RS decoding | additive FFT over all positions → evaluation at the k message positions, Forney with one batched inverse (`fft.rs` removed) |
| RM(1,7) | new generator-matrix masks; decoder reads bit `bit ^ 7`; peak sign strictly `> 0` |
| Samplers | rewritten from v5.1.0 `vector.c` (below) |

- The size of the change: 10 source files changed (about 400 lines added), 2 added (a 20-line generated table file and a 226-line test module), and 1 removed (`fft.rs`, 274 lines).
- The tables are copied from the reference headers by `gen_tables.py`. The script also recomputes them independently (generator polynomial as ∏(x − αⁱ), every α power), and aborts on any difference.

**Vectors passed** (`cargo test --release`: 19 tests pass with default features, 28 with `--all-features`, including the crate's own; its 2 dudect timing tests stay ignored, as upstream; clippy clean):

| Vector set (official, v5.1.0) | Result |
|---|---|
| `kats/ref/hqc-{1,3,5}/PQCkemKAT_32.rsp`, 100 records per level | **300/300**. Checked per record: `seed`, `pk`, `sk`, `ct`, `ss`, decapsulation, and the public key re-derived from `sk`. The `seed` check validates the harness's NIST AES-256 CTR_DRBG (`lib/nist-rng/rng.c`). |
| `kats/ref/hqc-{1,3,5}/intermediates_values`, one run per level | **28/28 values per level**: `seed_pke`, `seed_dk`, `seed_ek`, `y`, `x`, `h`, `s`, `ek_pke`, `dk_pke`, `H(ek)`, `θ`, concatenated code word, `r1`, `r2`, `e`, `u`, `v`, `c_kem`, `K`, `sigma`, `m'`, `H(ek_pke)`, `θ'`, `K'` candidate, `K_bar`, `K'` |
| `kats/rs/hqc-{1,3,5}/rs.tv`, 8 scenarios × 100 per level | **2 400/2 400**. Encoding; then, on the corrupted word: syndromes, error-locator polynomial, error positions and decoded message. This includes "exceeds t errors" and "full codeword corruption", so the decoder matches the reference beyond its correction capacity too. |

SHA-256 of the nine vector files:

| File | SHA-256 |
|---|---|
| `hqc-1.rsp` | `c3f6ce304a00685e3aa356ef7cd81dbb35d985a1ff7123610bed9582e3638c1e` |
| `hqc-3.rsp` | `7dcb2b670d1e108c0d7dc0c88b466c63c121de5ac4f96fd2e868c7040065a4ff` |
| `hqc-5.rsp` | `e5066df4ec3dbe012d60a4a66ce5e0c2f1996d11af8a8eb66333f15b51095edb` |
| `intermediates-1.txt` | `03be64cc6b556347b982ba6f3e52aebb694a2b12def4c8856ac86d9b433b449c` |
| `intermediates-3.txt` | `10c5f7aa37be8130ac87db0ee863f8c5f97b59103e384643dc7e21b6b1ac6c95` |
| `intermediates-5.txt` | `9b1f4baae29a7f6661481e694d805789e40066ddf9b0cb186cc26d4491bb2dd8` |
| `rs-1.tv` | `745b727bbbd679649346d41e799bd8d07afd9fab1e955c5a4c8371786b41c2a3` |
| `rs-3.tv` | `57b316d844a53d47dcdc9ee6e120cbe30d815bec4ac0aa753d8c10d0dcc81f76` |
| `rs-5.tv` | `c84b656037b87e1d880ddbee6297a06bb23ebcf4a715da738835947c0be07785` |

The vectors (12 MB) are not committed: `hqc51/fetch_vectors.sh` downloads them and checks these hashes (`kat51/SHA256SUMS`). A fresh fetch was verified.

**Constant-time review, redone on the port:**

1. **Samplers.** v5.1.0 fixed the two leaks of §8.1 itself:
   - `vect_write_support_to_vector` builds every vector by scanning all words for all positions;
   - the rejection sampler checks duplicates by masked comparison against the support list.

   The port follows both. It also writes the support list by a masked scan, because the reference writes `support[i]` at the secret count `i`; the outputs are identical. Residual, as before: the rejection loop's iteration count is a per-key constant, the same as in the reference. **No separate patch is needed any more.**
2. **Reed-Solomon decoder** (new code):
   - syndromes use public-index tables and the bitwise `gf_mul`;
   - Berlekamp-Massey has fixed loop bounds and masked updates (the reference's `volatile` is ported as `black_box`);
   - error positions, the batched inverse (`is_zero` masks, a fixed inversion chain) and the corrections are all masks.

   No secret-dependent branch or address was found.
3. **Reed-Muller and GF(2⁸):** masks and bitwise arithmetic only.
4. **Multiply:** unchanged. The secret operand is first at all four call sites, including the key re-derivation inside decapsulation. **The convention is now pinned:** a doc note on `vect_mul`, and the test `vect_mul_secret_operand_first`, which parses `pke.rs` and fails if any call's first operand is not `y`/`r2` or its second is not `h`/`s`/`u`.
5. **FO comparison and implicit rejection:** unchanged (`ctutils`).

**Timings** (desktop 9800X3D, median µs, two runs alternating the three binaries; raw output in `spikes/pq-diversity/pc-hqc51.txt`):

| HQC-128 | crate 0.1.0-rc.0 | crate + §8.2 patch | **hqc51 (v5.1.0)** |
|---|---|---|---|
| keygen | 77.5 / 77.6 | 87.0 / 90.3 | **87.1 / 86.9** |
| encaps | 154.1 / 154.1 | 166.8 / 166.7 | **167.0 / 166.5** |
| decaps | 256.7 / 257.0 | 280.0 / 274.8 | **353.9 / 352.5** |
| HQC-192 decaps | 724.5 / 1 474* | 778.6 / 779.9 | 1 021.5 / 1 019.5 |
| HQC-256 decaps | 1 363.3 / 1 367.4 | 1 480.7 / 1 485.4 | 1 907.6 / 1 906.4 |

\* An outlier, as is the crate's HQC-256 keygen in its run 2 (877 µs); run 1 is clean.

- Keygen and encapsulation cost the same as the constant-time-patched crate.
- **Decapsulation is 28–40% slower.** This is inherent to v5.1.0's 32 B secret key: every decapsulation re-runs the PKE key generation, which samples `y`, `x` and `h` and multiplies `y·h`.
- Hushpeer can keep the 32 B seed as the stored key and cache the expanded key in memory, the way it already holds X-Wing keys. That recovers the old figure at the cost of keeping `y` in RAM, which is the same exposure as the 2 321 B format had.
- Phone timings were not run (the phone stayed idle tonight, as asked). Expect about 1.6–1.8× the desktop, as in §3.

**For M4c** (revises §8.3 and §9.8):

- Vendor `hqc51` rather than the crate. It is the only Rust implementation shown to match a published HQC.
- Offer it upstream to RustCrypto/KEMs as "HQC v5.1.0".
- Re-check when FIPS 207 is published.
- The XWH design of §9 is unaffected: same public-key and ciphertext sizes, and §9 already assumed the 32 B seed.

## 9. Design note for M4c (option B), for the M4c spec to adopt or change

Everything here uses M1b's terms (`docs/spec/M1b-session.md`) and M0/M1a layouts. Items marked ⚑ are choices made in this note that the M4c spec must confirm. The HQC below is **v5.1.0, HQC-1 (HQC-128)**:

- public key 2 241 B; ciphertext 4 433 B; secret key a 32 B seed; shared secret 32 B;
- `KeyGen(seed_kem 32)`;
- `Encaps(pk, m 16, salt 16)`, drawn in that order, as `crypto_kem_enc` does;
- `Decaps(seed_kem, ct)` with implicit rejection.

### 9.1 Suite

- **New `suite_id = 0x02`** ⚑. Under it:
  - signed prekeys and invite prekeys are XWH keys (§9.2);
  - DIKs stay X-Wing;
  - the AIK signs with three components (§9.5);
  - DSKs keep the two-component hybrid;
  - sessions use the Braid with HQC rekeys (§9.4).
- Objects carrying keys or signatures (manifest, prekey record, invite bundle, setup message, contact request) get `suite_id 0x02`, `fmt 0x01`.
- Containers keep their `ver`: bundle, fragment, ratchet envelope, content chunk. The ratchet envelope layout does not change. The rekey rule applies to every session whose setup message had suite `0x02`.
- No mixed-suite sessions: a `0x02` device accepts only `0x02` setups. Nothing is deployed yet, so suite `0x01` can simply be retired. If the owner prefers to keep it, a downgrade check is needed (out of scope here).

### 9.2 The combined KEM "XWH" (X-Wing + HQC-1)

| Item | Definition |
|---|---|
| Secret key | 32 B seed `s`. `xw_seed ‖ hqc_seed = DERIVE(XWH_SEED, s, 64)` ⚑, with new label `XWH_SEED = "hushpeer/v1/crypto/xwh-seed"`. X-Wing secret = `xw_seed` (M0 §3.1); HQC secret = `hqc_seed` (`seed_kem`). |
| Public key, 3 457 B | `pk_xw (1216) ‖ pk_hqc (2241)`. X-Wing first, so `XW.x25519_pub(SPK_B) = SPK_B[1184..1216]` and every M1b offset into a prekey stays valid. |
| Ciphertext, 5 553 B | `ct_xw (1120) ‖ ct_hqc (4433)` |
| `Encaps(pk)` | Draws **`eseed` 64 B, then `m` 16 B, then `salt` 16 B**. `(ct_xw, ss_xw) = XW.Encaps(pk_xw, eseed)`; `(ct_hqc, ss_hqc) = HQC.Encaps(pk_hqc, m, salt)`. |
| `Decaps(s, ct)` | `ss_xw = XW.Decaps(xw, ct_xw)`; `ss_hqc = HQC.Decaps(hqc_seed, ct_hqc)`. Both always run; there is no early exit. Both use implicit rejection, so decapsulation is infallible. |
| **Combiner** | `ss = SHA3-256( ss_xw (32) ‖ ss_hqc (32) ‖ ct_xw (1120) ‖ ct_hqc (4433) ‖ SHA3-256(pk_xw ‖ pk_hqc) (32) ‖ XWH_LABEL )` ⚑, with `XWH_LABEL = "hushpeer/v1/crypto/xwh"` (22 ASCII bytes, no length prefix, last). Fixed-length inputs first, label last, as X-Wing orders its own combiner. |
| Public key check | `pk_xw` per M0 §2.4 (ML-KEM modulus check). `pk_hqc` per HQC v5.1.0 parsing: the reference's `ek` decode, with the bits above `n` in the last word required to be zero ⚑ (confirm against v5.1.0's `parsing.c` during the port). |

**Why every input.**

- `ss_xw` already binds `ct_X` and `pk_X` (X-Wing). `ss_hqc` binds `H(ek)` through `G(H(ek_kem) ‖ m ‖ salt)`.
- Hashing both whole ciphertexts and both keys again makes the combiner ciphertext- and key-binding whatever the binding properties of each component KEM. That is the conservative choice for a KEM (HQC) whose binding is less studied.
- Cost: one SHA3-256 over 5.6 KB, about 10 µs.
- It is a Hushpeer construction: audit list.

Both labels follow the rule `hushpeer/v1/<module>/<purpose>` and go into `hp_crypto::labels`. `XWH_LABEL` is a hash domain string, listed like X-Wing's label in M0 §5.4.

**Test vectors for the M4c spec:**

- XWH from fixed `s`, `eseed`, `m`, `salt`, with `ss` given;
- the official HQC v5.1.0 KATs (all 100, level 1);
- a tampered `ct_xw`, `ct_hqc` or `pk_hqc` each change `ss`.

### 9.3 Where XWH enters (M1b §3, M0 §6.6, M1a §6.3)

**Signed prekey (M0 §6.6), prekey record, suite `0x02`:**

| Offset | Len | Field |
|---|---|---|
| 0 | 1 | `suite_id` = `0x02` |
| 1 | 1 | `fmt` = `0x01` |
| 2 | 16 | `device_id` |
| 18 | 4 | `spk_id` |
| 22 | 8 | `created_at` |
| 30 | **3 457** | `spk_pub` (XWH) |
| 3 487 | 3 373 | `sig_dsk` (DSK hybrid, unchanged), over bytes `0..3487` |

**Size 6 860 B** (was 4 619).

**Invite prekey (M1a §6.3):** `prekey_pub` becomes XWH (3 457 B), and `aik_pub` becomes 2 016 B (§9.5). The other fields keep their order:

| Offset | Len | Field |
|---|---|---|
| 0 | 3 | `suite_id 0x02`, `fmt`, `kind` |
| 3 | 32 | `account_id` |
| 35 | 2 016 | `aik_pub` |
| 2 051 | 16 | `device_id` |
| 2 067 | 1 216 | `dik_pub` (X-Wing, unchanged) |
| 3 283 | 4 + 8 | `prekey_id`, `prekey_created_at` |
| 3 295 | 3 457 | `prekey_pub` (XWH) |
| 6 752 | 1 + 1 + 64 + 1 + 4 + 320 | `min_work`, `name_len`, `name`, `mbox_count`, `mbox_first_epoch`, mailbox tags |

**Plaintext 7 143 B** (was 4 870); **sealed 7 185 B** (was 4 912), 8 DHT items of 900 B (was 6).

**Setup computation (M1b §3.2).** Only steps 2 and 3 change:

- Step 2: `(ct_s, ss_s) = XWH.Encaps(SPK_B)`, drawing 64 + 16 + 16. Then `(ct_d, ss_d) = XW.Encaps(DIK_B)` as before (64). `ss_s` is the XWH combined secret (§9.2).
- Step 3: `TH1 = BLAKE3("hushpeer/v1/session/th1" ‖ u8(mode) ‖ u32(spk_id) ‖ EK_A ‖ ct_s (5 553) ‖ ct_d ‖ SPK_B (3 457) ‖ DIK_B)`.
- Steps 4–13 are unchanged: `K1`, `I`, `E`, `dh1`, `dh2`, `TH`, `S`, the ratchet initialisation, `F`.
  - `dh1` and Bob's first ratchet key use `XW.x25519_pub(SPK_B)` = bytes `1184..1216`, and on Bob's side `XW.x25519_sk(xw_seed)`.
  - So the HQC secret enters `K1` and `S` only through `ss_s`. **That is the whole point of option (B): `S`, and everything derived from it, needs HQC as well as X-Wing to be recomputed.**
- Bob's side (M1b §3.4 step 3): `ss_s = XWH.Decaps(SPK_B, ct_s)`.

**M1b §2.4 draw table**, new rows ⚑:

| Operation | Draws, in order |
|---|---|
| `XWH.Encaps` | 64 B `eseed`, 16 B `m`, 16 B `salt` |
| Braid `KeyGen` in a rekey epoch | 64 B (`d ‖ z`), then 32 B `seed_kem` |
| Braid `Encaps1` in a rekey epoch | 32 B `m` (ML-KEM), then 16 B `m_hqc`, 16 B `salt` |

The setup's total draw order becomes:

1. `ek` 32;
2. `XWH.Encaps(SPK_B)` 64 + 16 + 16;
3. `XW.Encaps(DIK_B)` 64;
4. `GENERATE_DH` 32;
5. Braid `KeyGen` 64 (epoch 1 is not a rekey epoch).

**Setup message (M1b §3.3), suite `0x02`:**

| Offset | Len | Field |
|---|---|---|
| 0 | 1 | `suite_id` = `0x02` |
| 1 | 1 | `fmt` = `0x01` |
| 2 | 1 | `mode` |
| 3 | 4 | `spk_id` / `prekey_id` |
| 7 | 32 | `EK_A` |
| 39 | **5 553** | `ct_s` (XWH) |
| 5 592 | 1 120 | `ct_d` (X-Wing) |
| 6 712 | 64 / 2 160 | `E` |
| 6 776 / 8 872 | 408 | `F` |

**Sizes: contact 7 184 B = 19 fragments of 393 B; invite 9 280 B.** The contact request is 30 + 9 280 = **9 310 B = 24 fragments** (`setup_len = 9280`), still within `count ≤ 64`.

Requests per 128 KiB reserved tag: 10, at 544 B per bundle (18 before); 11 counting bundle bytes only.

### 9.4 The ML-KEM Braid with an HQC rekey every 30 epochs (M1b §5.5)

**Rule.** Epoch `e` is a **rekey epoch** iff `e mod HQC_REKEY_EPOCHS = 0`, with `HQC_REKEY_EPOCHS = 30` ⚑ (new §17 constant). Both sides know `e` from the Braid state and from `msg.epoch`, so nothing is signalled. The first rekey epoch is 30; epoch 1 never is.

**Where HQC travels** ⚑:

- **The keygen side's HQC public key is appended to the Braid header.**
  - The encapsulating side receives the HQC public key together with `ek_seed ‖ hek` and can encapsulate both at transition 7, the moment it already outputs its epoch key. Signal's key timing (`sending_epoch`, R2) stays exactly as it is.
  - Putting the HQC key with `ek_vector` instead would make the encapsulator learn its key only after `ek_vector` completes, which breaks transition 7's early output.
- **The HQC ciphertext is appended to `ct1`.**
  - The `ct1` stream runs in parallel with `ek_vector`, so the 139 extra pieces overlap it.
  - The decapsulating side needs `ct_hqc` only at transition 5, by which time `ct1` is complete.

| Braid message (M1b §5.4) | Normal epoch: `L` / `k` | Rekey epoch: `L` / `k` | Content |
|---|---|---|---|
| Header | 64 / 2 | **2 305 / 73** | `ek_seed (32) ‖ hek (32) ‖ pk_hqc (2241)` |
| `ek_vector` | 1 152 / 36 | 1 152 / 36 | unchanged |
| `ct1` | 960 / 30 | **5 393 / 169** | `ct1 (960) ‖ ct_hqc (4433)` |
| `ct2` | 128 / 4 | 128 / 4 | unchanged |
| **Total pieces** | **72** | **282 (+210)** | |

The header and `ct1` decoders are created with the rekey `L` when the epoch is a rekey epoch: `Decoder(2305)` in `InitBob` and transition 5's `NoHeaderReceived(e + 1, …)`, `Decoder(5393)` in transition 2.

**Transition changes in a rekey epoch** (all others as in M1b §5.5):

- **(1) `KeysUnsampled.Send`.** Draw 64 for ML-KEM `KeyGen`, then 32 B `seed_kem`. `(pk_hqc, —) = HQC.KeyGen(seed_kem)`. `header_enc = Encode(ek_seed ‖ hek ‖ pk_hqc)`. State `KeysSampled` gains `hqc_seed (32)`, which is carried into `HeaderSent`, `Ct1Received` and `EkSentCt1Received`.
- **(6) `NoHeaderReceived`, header complete.** `ek_seed = h[0..32]`, `hek = h[32..64]`, `pk_hqc = h[64..2305]`. Check `pk_hqc` (§9.2); failure is a Braid **error**. State `HeaderReceived` gains `pk_hqc`.
- **(7) `HeaderReceived.Send`.**
  - Draw 32 for `Encaps1`, then 16 + 16 for `(ct_hqc, ss_hqc) = HQC.Encaps(pk_hqc, m_hqc, salt)`.
  - `ss = KDF_OK_HQC(ss_mlkem, ss_hqc, pk_hqc, ct_hqc, e)`.
  - `ct1_enc = Encode(ct1 ‖ ct_hqc)`. `output_key = (e, ss)`. `pk_hqc` is dropped.
- **(3) `HeaderSent`, `ct1` decoder complete.** `ct1 ‖ ct_hqc = message()`. State `Ct1Received` keeps `ct1` and `ct_hqc` (the latter only for transition 5).
- **(5) `EkSentCt1Received`, `ct2` complete.**
  - `ss_mlkem = Decaps(dk, ct1, ct2)`; `ss_hqc = HQC.Decaps(hqc_seed, ct_hqc)`; `pk_hqc = HQC.KeyGen(hqc_seed).pk`, recomputed from the seed or stored.
  - `ss = KDF_OK_HQC(…, e)`.
  - Wipe `dk`, `hqc_seed` and `ct_hqc`.
- **`KDF_OK_HQC(ss_m, ss_h, pk_h, ct_h, e)`** ⚑ = `HKDF(salt = 32 zero bytes, ikm = ss_m ‖ ss_h ‖ SHA3-256(pk_h ‖ ct_h), info = BRAID_PROTOCOL_INFO ‖ ":SCKA Key HQC" ‖ u64(e), 32)`. The suffix `":SCKA Key HQC"` is Hushpeer's, next to Signal's `":SCKA Key"`.
- **Non-rekey epochs keep `KDF_OK` unchanged.** SPQR (§5.6) is unchanged: the rekey's output is an ordinary epoch key fed to `KDF_SCKA_RK`.
- Key independence (C1) is unaffected, because the rekey changes only the content of the same messages.
- The `SessionState` serialisation (§5.10) gains `hqc_seed opt32`, `pk_hqc opt2241` and `ct_hqc opt4433` in the states above. Its version byte becomes `0x02`.

**Size and time.**

- A rekey epoch needs 282 piece-carrying messages instead of 72.
- Averaged over 30 epochs that is +7 pieces per epoch (+10%), as in §4.4.
- Per message nothing changes: the pieces still use the existing body space (≤ 9 pieces of 32 B), and the envelope stays 408 B.

### 9.5 The AIK triple signature

| Item | Definition |
|---|---|
| Keys | Ed25519 and ML-DSA-65 as now: `derive_key::<64>(ACCOUNT_AIK, root_seed)` (M1a §4). New: SLH-DSA-SHA2-128s from `derive_key::<48>(ACCOUNT_AIK_SLH, root_seed)` = `SK.seed (16) ‖ SK.prf (16) ‖ PK.seed (16)` into FIPS 205 `slh_keygen_internal`. New label `ACCOUNT_AIK_SLH = "hushpeer/v1/identity/aik-slh"` ⚑. |
| `aik_pub`, 2 016 B | `ed (32) ‖ mldsa (1952) ‖ slh (32)` |
| `account_id` | `BLAKE3(0x02 ‖ aik_pub)`. **The SLH-DSA key must be inside the account id.** Otherwise an attacker who can forge both Ed25519 and ML-DSA could pair them with an SLH-DSA key of its own choosing. Account ids therefore change; no account exists yet. |
| Signed message | `M' = u8(len(label)) ‖ label ‖ aik_pub (2016) ‖ msg`, as M0 §4.1 with the three-part key |
| Signature, **11 229 B** | `Ed25519.Sign(M') (64) ‖ ML-DSA-65.Sign(M', ctx = label, rnd 32) (3309) ‖ SLH-DSA-SHA2-128s.Sign(M', ctx = label, addrnd 16) (7856)`. SLH-DSA is FIPS 205 Algorithm 22, pure, with context. Draws: 32 B `rnd`, then 16 B `addrnd` (hedged) ⚑. |
| **Verify rule: all must verify** | `verify` runs all three checks (Ed25519 `verify_strict`; ML-DSA-65 with `ctx = label`; SLH-DSA with `ctx = label`) and returns `Ok(())` only if **all three** succeed, `InvalidSignature` otherwise. There is no mode that accepts a subset, and the length must be exactly 11 229. The order of the checks is not security-relevant, since all inputs are public. All three are computed, so the timing says nothing about which component failed. |
| Where | Only signatures made with the AIK: the manifest (`SIG_MANIFEST`) and recovery objects. DSK signatures (prekey record `SIG_PREKEY`, group operations) keep the 3 373 B hybrid. |
| Crate | RustCrypto `slh-dsa` (§1, §3), `try_sign_with_context(M', label, Some(addrnd))` and `try_verify_with_context`. It needs a constant-time review in M4c (§1). |
| Tests | Those of M0 §4.1, extended: a bit flip in any of the three parts, or in any third of `aik_pub`, fails; and a signature whose SLH-DSA part comes from another valid signature over the same `M'` fails. |

**Manifest (M0 §6.5), suite `0x02`.** `aik_pub` becomes 2 016 at offset 34, and the following offsets shift by +32. `sig_aik` becomes 11 229. Size: **16 513 B** (1 device, 0 revoked; was 8 625) to **39 593 B** (8 devices and 32 revoked; was 31 705). The per-device entry is unchanged (DSK hybrid, DIK X-Wing).

**Cost:** signing 0.13 s on the phone's cpu7 (§3), only when a device is added or revoked. Verification takes 0.12 ms.

### 9.6 New sizes and bundle counts

| Object | Suite 0x01 (M1) | Suite 0x02 (M4c) | Transport |
|---|---|---|---|
| XWH public key / ciphertext | — | 3 457 / 5 553 | — |
| Prekey record | 4 619 | **6 860** | content object: 13 → 19 chunks of 370 B |
| Manifest, 1 device / 8 devices with 32 revoked | 8 625 / 31 705 | **16 513 / 39 593** | 24 / 86 → 45 / 108 chunks |
| `aik_pub` / AIK signature | 1 984 / 3 373 | **2 016 / 11 229** | — |
| Invite bundle, plaintext / sealed | 4 870 / 4 912 | **7 143 / 7 185** | DHT items 6 → 8 |
| Setup message, contact / invite | 2 751 / 4 847 | **7 184 / 9 280** | contact: 7 → **19** fragments |
| Contact request | 4 877 | **9 310** | 13 → **24** fragments; requests per reserved tag 18 → 10 |
| Ratchet envelope, fragment, content chunk, bundle | 408 / 408 / 408 / 480 | unchanged | — |
| Braid pieces per epoch | 72 | 72; **282 in every 30th epoch** | inside the ratchet body |

**Constants for HLD §17 and `consts.rs`** ⚑:

- `HQC_REKEY_EPOCHS = 30`;
- the setup sizes (contact 7 184, invite 9 280);
- `CONTACT_REQUEST_LEN` 9 310;
- the prekey record size 6 860;
- the manifest sizes;
- the invite bundle sizes 7 143 / 7 185.

Cryptographic sizes go in `hp-crypto/src/params.rs`: XWH 3 457 / 5 553, HQC 2 241 / 4 433 / 32, SLH-DSA 32 / 7 856, triple signature 11 229.

### 9.7 What changes in M1's vectors and transcripts

**M1 transcripts: all 20 change, and the scripts themselves must be regenerated first.**

- Every script starts with a setup, and `ct_s`, `TH1`, `K1`, `TH`, `S` and all later keys change.
- `docs/spec/m1-scripts/gen.py` hard-codes 7 fragments per contact setup and 13 per invite setup. They become **19 and 24**, so every `deliver <ref>` after a setup points at a different envelope until the generator is updated.
- Change `pair()`/`setup()`'s `_emit(7)` / `_emit(13)` and the re-send's `_emit(7)`, then re-run `gen.py`.
- `docs/spec/m1-scripts/transcripts.sha256` (M1-review D5) is regenerated once Rust and the reference agree again.

**Rekey coverage is thin.**

- Only `late_across_epochs` reaches epoch 30, and only just: its last epoch key is `pq_epoch_30`, a rekey epoch.
- ⚑ Add at least:
  - a script crossing two rekey epochs (≥ 61 epochs, for example 600 rounds of `chat`);
  - one with loss and reordering inside a rekey epoch (header and `ct1` pieces lost);
  - one where a message from epoch 29 arrives after epoch 31.

**Golden vectors by specification section** (file names are the implementor's; this session does not read `crates/`):

| Spec | Vector | Changes? |
|---|---|---|
| M0 §9.1 | prekey record | **yes** (new layout) |
| M0 §9.1 | device manifest | **yes** |
| M0 §9.1 | hybrid signature | no for DSK. **New:** triple signature vector. |
| M0 §9.1 | invite link and QR, bundle, symbol payload, link frame, presence record | no |
| M0 §9.2 | X-Wing KATs | no. **New:** HQC v5.1.0 KATs (official, §8.4), XWH vectors, SLH-DSA ACVP vectors |
| M1a §13 | account derivation (`aik_pub`, `account_id` from `root_seed`, BIP-39 seeds) | **yes** (`aik_pub` grows; `account_id` suite byte and input) |
| M1a §13 | manifest build/verify, prekey record build/verify | **yes** |
| M1a §13 | invite bundle and sealed bundle | **yes** |
| M1a §13 | contact request | **yes** (it embeds the setup) |
| M1a §13 | safety code | **yes** wherever it uses derived `account_id`s; no where ids are fixed inputs |
| M1a §13 | request body, address key set, display-name vectors | no |
| M1b §15 | setup, both modes | **yes** |
| M1b §15 | exchange of 3 messages each way crossing an epoch | **yes** (setup keys), unless built from fixed root keys |
| M1b §15 | `SetupMessage` | **yes** |
| M1b §15 | `SessionState` | **yes** (new fields, version `0x02`) |
| M1b §15 | KDF vectors (`KDF_SCKA_*`, `KDF_OK`, `KDF_RK_HE`, `KDF_CK`, `KDF_HYBRID`) | no. **New:** `KDF_OK_HQC`. |
| M1b §15 | Reed-Solomon pieces, ratchet envelope (fixed keys), fragment, content chunk, `DeviceMessage`, every `ContentObject` | no |
| M1b §15 | Rekey-epoch Braid vectors | **new**: one full rekey epoch from fixed seeds |

**Benchmarks (`hp-bench`):** new rows for XWH encaps and decaps, HQC v5.1.0 (constant-time patched), the AIK triple sign and verify, and the setup both sides.

### 9.8 Open points for the M4c spec

1. ~~Port HQC v5.1.0 and redo the constant-time review~~: **done in the spike** (§8.5, `spikes/pq-diversity/hqc51/`). M4c vendors it; the remaining item is the in-memory cache of the expanded decapsulation key.
2. Confirm the ⚑ choices: the labels, the combiner input order, the rekey payload placement, `KDF_OK_HQC`, the hedged SLH-DSA, retiring suite `0x01`.
3. Decide the reserved-tag quota: it now holds 10 requests, not 18.
4. The Python reference needs HQC v5.1.0, SLH-DSA (only for M1a-level vectors, not transcripts) and XWH.
5. Audit list: the XWH combiner, `KDF_OK_HQC`, the HQC port and its constant-time patch, `slh-dsa`.
