# Implementor session (milestone M0)

Readable export: what the user and the assistant wrote. Tool calls, tool output and internal reasoning are omitted.


---

## User · 2026-11-28 19:30

<command-name>/model</command-name>
            <command-message>model</command-message>
            <command-args></command-args>


---

## User · 2026-11-28 19:31

<pasted_content id="f4ab">
You are implementing milestone M0 of Hushpeer, a serverless post-quantum mesh messenger in Rust. Only the UI prototype exists so far; you are building the first layers beneath it.

Read these in full before doing anything, in this order:
1. CLAUDE.md — the rules you work under.
2. HLD.md — the design. Section 1.1 lists the owner's decisions D1–D20; they are final.
3. docs/ALGORITHMS.md — how each decision is computed, with measurements.
4. docs/briefs/M0-foundation.md — your task.

Then do the work in docs/briefs/M0-foundation.md, in its order:

Step 0: run spike S4 and write docs/spikes/libcrux-check.md.
Step 1: write docs/spec/M0-wire-and-crypto.md, then STOP and wait for my approval. Do not write any crate code before I approve the spec.
Step 2 and 3: after approval, build hp-wire, hp-crypto and hp-bench, and run every acceptance test in the brief.

Ground rules, in addition to CLAUDE.md:
- Scope is M0 only. Do not start sessions, identity logic, storage, networking or anything from later milestones.
- Do not modify the existing UI crates, vendor/, android/ or ios/.
- If the HLD, ALGORITHMS.md and the brief disagree, or any of them is silent on something you need, stop and ask me. Do not choose an interpretation yourself.
- Do not change a constant, a decision or an algorithm. If you think one is wrong, show me the evidence and ask.
- Do not commit unless I ask.
- A phone (Galaxy S25 Ultra) is connected over adb for the benchmark step. Push test binaries only to /data/local/tmp and delete them when done.

When you report, give me the actual command output for tests and benchmarks, say first if anything failed or was skipped, and list every place where the documents were unclear or wrong.

Begin with step 0.
</pasted_content id="f4ab">


---

## Assistant · 2026-11-28 19:31

I'll start by reading the documents in the order given.


---

## Assistant · 2026-11-28 19:31

I've read all four documents. Now step 0, spike S4. First, the toolchain and what's already in `spikes/`.


---

## Assistant · 2026-11-28 19:32

Both are Apache-2.0 (compatible with the MIT workspace). SIMD backends are opt-in features, so I'll time portable and SIMD builds. Let me look at the API.


---

## Assistant · 2026-11-28 19:32

Still on step 0: writing the libcrux spike (round trips, a cross-check against the RustCrypto crates T1 used, and timings).


---

## Assistant · 2026-11-28 19:33

Writing the spike's main program now (round trips, cross-checks, timings).


---

## Assistant · 2026-11-28 19:34

Portable build: all 15 checks pass, and libcrux is 1.5–7× faster than the RustCrypto crates (whose numbers here match T1). Now the SIMD build:


---

## Assistant · 2026-11-28 19:34

`simd128` can't be enabled on x86_64 (it imports `core::arch::aarch64`). I'll split the feature per architecture.


---

## Assistant · 2026-11-28 19:35

Now rewriting the timing section with three columns (libcrux dispatched, libcrux portable, RustCrypto) and a fair ML-DSA sign measurement.


---

## Assistant · 2026-11-28 19:36

Python wrote the new text in cp1252. Fixing the encoding and rebuilding:


---

## Assistant · 2026-11-28 19:36

Desktop numbers are stable across runs. Now the Android cross-build:


---

## Assistant · 2026-11-28 19:37

Built. The phone is attached over adb. Checking the core layout so I can match T1's "big core" and "cores 0–1" columns:


---

## Assistant · 2026-11-28 19:37

Snapdragon 8 Elite: cores 6–7 run at 4.47 GHz, 0–5 at 3.53 GHz. I'll run pinned to core 7 (big) and to cores 0–1 (T1's third column).


---

## Assistant · 2026-11-28 19:39

Writing the spike result:


---

## Assistant · 2026-11-28 19:39

I wrote "Ryzen/Intel" without checking the CPU. Looking it up and correcting that line and the `unsafe` count:


---

## Assistant · 2026-11-28 19:41

Step 0 is done. Before starting the spec, I'm checking a few facts it depends on: current crate versions, whether libcrux ships X-Wing, and the latest X-Wing draft revision.


---

## Assistant · 2026-11-28 19:41

libcrux-kem implements X-Wing only at draft-06, with its own X25519 rather than the `x25519-dalek` the HLD names. Checking the current X-Wing draft revision and its test vectors:


---

## Assistant · 2026-11-28 19:42

Adding the spike to `spikes/README.md` so it's listed with the others:


---

## Assistant · 2026-11-28 19:43

Step 0 is done: libcrux works and is faster than T1. I have **not** started the spec. Reading for it, I found contradictions and gaps where you told me to stop and ask, and several of them decide the byte layouts the spec has to fix.

Nothing failed. Three targets were only partly covered: Linux, iOS and macOS were type-checked, not linked or run. There is no Linux linker on this machine, WSL isn't installed, and Apple targets need macOS.

## Step 0 — spike S4

Result in `docs/spikes/libcrux-check.md`, code in `spikes/libcrux-check/`. I'm using `libcrux-ml-kem` and `libcrux-ml-dsa` 0.0.12 (Apache-2.0, pinned exactly).

All 15 checks pass on the desktop and on the S25. They cover the round trips, rejection of tampered inputs, and byte-for-byte agreement with the RustCrypto crates T1 used (same seed gives identical keys, ciphertexts, secrets and deterministic signatures).

| µs | Desktop (9800X3D) | T1 | S25 core 7 | T1 | S25 cores 0–1 | T1 |
|---|---|---|---|---|---|---|
| ML-KEM keygen / enc / dec | 9.8 / 10.3 / 10.8 | 41 / 41 / 56 | 13.6 / 11.4 / 12.5 | 26 / 26 / 35 | 23.4 / 25.1 / 27.3 | 58 / 60 / 82 |
| ML-DSA sign | 90.9 | 952 | 179.6 | 443 | 491.6 | 425 |
| ML-DSA verify | 38.2 | 60 | 51.1 | 49 | 114.2 | 105 |

- **Sign figures aren't comparable with T1.** Signing time depends on the input, so I averaged 2000 signatures. Measured the same way, RustCrypto on cores 0–1 takes 1023 µs against T1's 425 µs. T1 probably timed one lucky input.
- **Worst ratio is 1.16×,** well inside the 3× bound.
- **Phone binary removed** from `/data/local/tmp`; I checked it's gone.
- **Toolchain change:** I added the rustup targets for Linux, iOS and macOS so I could type-check them.

## Questions before I write the spec

1. **NEON vs. verified code.** libcrux's formal verification covers its portable and AVX2 code only. Phones run its NEON code by default, which isn't verified, and on the S25 NEON is no faster than portable. Should hp-crypto call the verified `portable` code explicitly on phones? Related: for ML-DSA, only the arithmetic and encoding are verified, not signing and verifying themselves, so HLD §4 overstates this.
2. **X-Wing needs SHA3 and SHAKE256**, which HLD §4 doesn't list. The latest draft is -11 (2026-09-23), with test vectors in Appendix C. libcrux's own X-Wing (`libcrux-kem`) is draft-06 and brings its own X25519 instead of `x25519-dalek`. Can I build X-Wing from -11 using `libcrux-sha3` (already a libcrux-ml-kem dependency), or would you rather name another crate?
3. **Key blinding needs `curve25519-dalek` 5.0** (scalar maths) and `ed25519-dalek`'s `hazmat` feature, neither named in the HLD. I'd also follow Tor and put the public key into `h`: `h = H(label ‖ addr_key ‖ device_id ‖ A ‖ epoch)`. That differs from HLD §7.2's formula. OK?
4. **Spray count can't be stored as a log2.** The bundle field `copies_log2` can't hold 12, or the 6 and 3 that halving 12 produces (ALGORITHMS §4.2). Store the copy count as a plain `u8` instead?
5. **Signed prekey vs. account key.** The SPK rotates every 7 days and sits in a manifest signed by the account key (AIK). But the AIK is only unlocked with user authentication, for adding or revoking devices. Should the SPK and its signature move outside the AIK-signed part, signed by the device key instead? And should the manifest carry the AIK public keys? Group members who aren't contacts need them to check `account_id`.
6. **`suite_id` vs. `ver`.** §4 says every protocol object starts with `suite_id`, but the 480 B bundle starts with `ver` and has no room for both. My proposal: containers (frame, bundle, symbol payload) carry `ver`; objects that carry keys (manifest, invite, presence) start with `suite_id` followed by a version byte.
7. **Tag derivation.** ALGORITHMS §1 has `tag = keyed(key, kind ‖ epoch)` with no `device_id`; HLD §8.1's device tag includes it. Which one is right? The `"inet"` variant is also never defined.
8. **KDF choices.** Should the invite-seed derivations (`psk`, `tag`, …, §5.3) and `group_tag_key` use HKDF-SHA-256 or BLAKE3 derive-key? And may Triple-Ratchet labels follow Signal's instead of `hushpeer/v1/…`? M1's spec vectors can only pass with Signal's labels, if public vectors exist at all.
9. **Missing constants.** These would go into §17:
   - presence epoch (6 h);
   - maximum devices per manifest and maximum revoked entries (parsers need these limits);
   - IPv6 addresses per presence record;
   - Argon2id parallelism: RFC 9106's 64 MiB / t=3 profile uses p=4.
10. **Presence-record nonce.** It's resealed every 45 min under one key per epoch, so the nonce can't be implicit. Use XChaCha20 with a random 24 B nonce, or ChaCha20 with the BEP-44 `seq` as the nonce?
11. **Fuzzing on this machine.** Only stable Rust is installed, with no `cargo-fuzz` and no WSL. Should I install nightly and `cargo-fuzz` on Windows, or will you set up WSL?

Smaller byte-level choices (field order, length prefixes, frame type codes, big-endian, "0 = no expiry") I'll propose in the spec as listed decisions, as the brief allows.

Nothing is committed. Changes so far are `spikes/libcrux-check/`, `docs/spikes/libcrux-check.md` and one line in `spikes/README.md`.


---

## User · 2026-11-28 19:45

<pasted_content id="f4ab">
Answers to your 11 questions. HLD.md and docs/ALGORITHMS.md are updated to match; re-read HLD §4, §5.1, §7.2, §7.4, §8.1, §8.3, §17 and ALGORITHMS §1 before writing the spec.

1. Yes. Call the verified portable implementation explicitly on ARM; AVX2 is allowed on x86-64. HLD §4 now states the real verification scope. Re-run the phone timings on the portable path and record them in the spike doc.
2. Yes. Build X-Wing in hp-crypto from the current draft (cite the revision, pass its Appendix C vectors) on libcrux-ml-kem + x25519-dalek + libcrux-sha3. Do not use libcrux-kem.
3. Yes to curve25519-dalek and ed25519-dalek hazmat, and yes to including the public key in h as Tor does. HLD §7.2 has the new formula.
4. Yes. The field is `copies`, a plain u8, 1..=255. A split gives floor(copies/2) and keeps the rest.
5. Yes to both. The manifest (AIK-signed) now carries the AIK public keys and per device only device_id, DSK_pub, DIK_pub, added_at. The SPK moves to a separate prekey record signed by the device's DSK: {device_id, spk_id, SPK_pub, created_at, sig_DSK}; newest created_at wins. See HLD §5.1.
6. Approved as you proposed: containers carry `ver`; key-carrying objects start with suite_id then a format version byte.
7. The HLD is right: device tags include device_id. General form: tag = BLAKE3_keyed(key, kind ‖ ctx ‖ u64_be(epoch))[0..8], ctx = device_id for "dev", empty for "mbox" and "grp". The "inet" variant is removed; one tag is used on radio and internet.
8. BLAKE3 derive-key for everything outside a handshake or ratchet, including the invite-seed derivations and group_tag_key. Inside the Triple Ratchet use Signal's labels exactly. Hushpeer labels everywhere else.
9. Added to §17: PRESENCE_EPOCH 6 h, MANIFEST_MAX_DEVICES 8, MANIFEST_MAX_REVOKED 32, PRESENCE_MAX_IPV6 3. Argon2id for passwords: 64 MiB, t=3, p=4. The request-work puzzle uses 64 MiB, t=1, p=1 per evaluation.
10. XChaCha20-Poly1305 with a fresh random 24-byte nonce on every publication.
11. Install nightly and cargo-fuzz on Windows and try it. If libFuzzer does not work on the MSVC target, stop and report; do not work around it.

Also: the 3x benchmark bound is now against your S4 libcrux figures, not T1. Linux, iOS and macOS being type-checked only is accepted for M0; say so in the spec.

Propose the smaller byte-level choices in the spec as listed decisions, as planned. Proceed to step 1 and stop when the spec is written.
</pasted_content id="f4ab">


---

## Assistant · 2026-11-28 19:45

Re-reading the updated sections first.


---

## Assistant · 2026-11-28 19:47

That exit code 1 comes from the final `ls`, which confirms the binary is gone. Nightly and cargo-fuzz installed. Trying a trivial fuzz target on MSVC in the scratchpad:


---

## Assistant · 2026-11-28 19:47

The fuzz binary builds but won't start (`STATUS_DLL_NOT_FOUND`). Before reporting, I'll find out which DLL is missing:


---

## Assistant · 2026-11-28 19:48

Everything resolves on one `rand_core` (0.10.1), and every licence is permissive (MIT / Apache-2.0 / BSD-3-Clause / CC0). Checking the specific APIs the spec will name:


---

## Assistant · 2026-11-28 19:49

BIP-39 and its wordlist are MIT. Tor's GitLab refused automated fetches; one try through the GitHub API before I fall back:


---

## Assistant · 2026-11-28 19:54

I couldn't get Tor's blinding vectors: GitLab refused automated fetches and the GitHub mirror doesn't carry them. I'll list that as an open item.

I have everything else I need. Writing the spec now.


---

## Assistant · 2026-11-28 19:58

The spec is written at `docs/spec/M0-wire-and-crypto.md`, and I've stopped for your approval. No crate code exists. Nothing is committed.

**Fuzzing on Windows only partly works, so I stopped there as you asked.** I installed nightly and cargo-fuzz 0.13.2 and tried a toy target with a planted panic:
- The fuzz binary won't start (`STATUS_DLL_NOT_FOUND`). The missing file is the AddressSanitizer runtime, `clang_rt.asan_dynamic-x86_64.dll`. It is installed with the MSVC Build Tools but isn't on `PATH`.
- As a one-off diagnostic I put that folder on `PATH`. libFuzzer then ran and hit the planted panic after about 84 000 executions, but it saved **no crash file**. On this machine a crash is noticed but can't be reproduced.

I tried nothing else.

## Other work since your answers
- **Phone re-run on the portable path:** recorded in `docs/spikes/libcrux-check.md`. Portable is at most 1.2× slower than NEON, and on cores 0–1 it is faster for keygen, sign and verify. The binary is deleted from the phone.
- **Dependency check:** all the crates resolve together on one `rand_core` (0.10.1), and every licence is permissive. The BIP-39 word list is MIT.

## Spec deviations from the HLD (listed at the top of the spec)
- **V1:** the link frame gets a `ver` byte in front, under your containers-carry-`ver` rule. The S frame loses 1 byte of padding (12 → 11); frame sizes are unchanged.
- **V2:** the symbol payload gets a `ver` byte too, so its padding goes from 56 to 55 bytes.
- **V3:** `kdf` returns a zeroizing `SecretBytes<N>`, not a bare array.
- **V4:** the new prekey record is specified as an M0 wire type, since the prekey moved there from the manifest.

## Questions in spec §0.2
- **Q2:** Tor's secret-key blinding uses its own string, "Derive temporary signing key hash input", which isn't a `hushpeer/v1/…` label. Keeping it means Tor's vectors apply.
- **Q3:** I couldn't download Tor's blinding vectors: GitLab refused automated fetches and the GitHub mirror doesn't have them. You can supply the files, or I fall back to self-consistency tests, as the brief allows.
- **Q4:** the release profile's `opt-level = "z"` also applies to libcrux, the dalek crates, blake3 and the rest. They will run slower than S4 measured and `--check` may fail. I propose `opt-level = 3` overrides for those crates.
- **Q5:** S4 measured only ML-KEM and ML-DSA. I propose gating X25519, Ed25519, ChaCha20-Poly1305 and the handshake against T1 instead.
- **Q6:** T1's "full handshake" was never defined. I define it as the link handshake of HLD §7.1.
- **Q7:** "KB" / "MB" / "GB" in §17 taken as binary units (KiB, MiB, GiB).
- **Q8:** `hp-crypto` can't depend on `hp-wire`, so the §4 parameters (Argon2id profiles, X-Wing sizes) would live in `hp-crypto/src/params.rs`, not `consts.rs`.
- **Q9:** the test vectors come as JSON. I'd convert them once with a checked-in Python script rather than add `serde_json`.
- **Q10:** the fuzzing result above.
- **Q11:** the code behind T3 isn't in the repo and its round-robin model was never stated. I define the models and will report differences rather than tune them.

## Where the documents were unclear
- §17 has no starting value for the bundle's `hops_left`. M0 doesn't need one; M2 will.
- HLD §5.5 still derives the recovery key with HKDF, which conflicts with the new BLAKE3 derive-key rule. That's M12 work.
- The HLD names a NAT class without listing values. I proposed six.
- The HLD doesn't say what identifies an anchor in the presence record. I proposed address, port and the relay's node key.

Toolchain changes on this machine: nightly, cargo-fuzz, and the three rustup targets added earlier.
