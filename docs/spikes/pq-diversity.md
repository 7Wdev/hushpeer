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
| **`hqc-kem` (RustCrypto/KEMs)** | 0.1.0-rc.0 (2026-07-11) | HQC **v5.0.0 spec (2025-08-22)**, tracking the reference code at commit `161cd4f` (2026-02-10, post-v5 sampling update). The README calls it "FIPS 207". | MIT OR Apache-2.0 | RustCrypto org; first release 2026-06; 49 k downloads | **Yes**: `unsafe` PCLMULQDQ intrinsics on x86-64, behind runtime feature detection. None on ARM. | Claimed (`subtle`, zeroize on drop); dudect-style smoke tests, ignored by default. **Corrected by the review in §8.** On non-x86 its carry-less multiply indexes an 8-entry table by operand bits, but at every call site the index comes from the public operand. That makes it safe today, by an undocumented argument order. **The real leaks are in the fixed-weight samplers:** stores, and in one case loads, at secret-dependent addresses, on every decapsulation. A small patch to one file removes them (§8). | None stated. **Its KATs pass:** I ran its test suite, and the 100 official KAT vectors per level pass for HQC-128/192/256, using the KAT files bundled in the crate. I did not cross-check those files against pqc-hqc.org. |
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

1. Use `hqc-kem` with this patch: upstream it to RustCrypto/KEMs, or vendor the one file until a release carries it.
2. Make the multiply's operand convention explicit. Name the parameter `secret`, add a test that swapping the operands is never done, or use AArch64 PMULL.
3. Cross-check the KAT files against pqc-hqc.org.
4. Re-check the crate when FIPS 207 is published.
5. Keep it on the external audit list, with the X-Wing+HQC combiner.
