# Spike S4 — libcrux on the five targets

Date: 2026-11-28. Code: `spikes/libcrux-check/` (outside the workspace). Run: `cargo run --release`.

**Result: libcrux is usable. No fallback to RustCrypto is needed.** All round trips and cross-checks pass on Windows x86-64 and on the Galaxy S25 Ultra. Every timing is under the T1 figure except ML-DSA-65 verify on the phone (1.05× and 1.09×), far inside the 3× bound. Linux, iOS and macOS type-check but could not be linked or run from this machine. Two findings need an owner decision (end of this page).

## Versions

| Crate | Version | Licence |
|---|---|---|
| `libcrux-ml-kem` | 0.0.12 (features `mlkem768`, `std`; default features off) | Apache-2.0 |
| `libcrux-ml-dsa` | 0.0.12 (features `mldsa65`, `std`; default features off) | Apache-2.0 |
| transitive: `libcrux-intrinsics` 0.0.10, `libcrux-platform` 0.0.4, `libcrux-secrets` 0.0.8, `libcrux-sha3` 0.0.12, `libcrux-traits` 0.0.10, `libcrux-macros` 0.0.4 (proc-macro, ML-DSA only) | | Apache-2.0 |
| transitive: `rand` 0.10.4, `rand_core` 0.10.1, `getrandom` 0.4.3, `chacha20` 0.10.2, `cpufeatures` 0.3.1, `libc`, `cfg-if`; proc-macro: `syn` 3, `quote`, `proc-macro2`, `unicode-ident` | | MIT OR Apache-2.0 (`unicode-ident` also Unicode-3.0) |
| For comparison only: `ml-kem` 0.3.4 (`hazmat`), `ml-dsa` 0.1.2 — the T1 crates | | MIT OR Apache-2.0 |

Toolchain: rustc 1.100.1 stable. NDK 28.2.13676358, `aarch64-linux-android35-clang`.

All libcrux crates are pre-1.0 (0.0.x) and pin each other with `=` requirements, so the workspace must pin them exactly too.

## Checks (identical on both machines that could run them)

```
  [ok] ML-KEM-768 encaps/decaps agree
  [ok] ML-KEM-768 sizes 1184/1088/32
  [ok] ML-KEM-768 public key validates
  [ok] ML-KEM-768 altered ciphertext -> different secret (implicit rejection)
  [ok] ML-KEM-768 public key identical to RustCrypto from the same seed
  [ok] ML-KEM-768 ciphertext and secret identical to RustCrypto for the same m
  [ok] ML-KEM-768 RustCrypto decapsulates libcrux ciphertext
  [ok] ML-DSA-65 sign/verify
  [ok] ML-DSA-65 sizes 1952/3309
  [ok] ML-DSA-65 wrong message rejected
  [ok] ML-DSA-65 wrong context rejected
  [ok] ML-DSA-65 altered signature rejected
  [ok] ML-DSA-65 verification key identical to RustCrypto from the same seed
  [ok] ML-DSA-65 deterministic signature identical to RustCrypto
  [ok] ML-DSA-65 RustCrypto verifies libcrux hedged signature
RESULT: all checks passed
```

The cross-checks are byte-for-byte: the same 64-byte ML-KEM seed `d‖z` and the same encapsulation randomness `m` give identical keys, ciphertexts and secrets in both implementations, and the same 32-byte ML-DSA seed `ξ` gives identical keys and identical deterministic signatures. This is not a substitute for the ACVP known-answer tests M0 requires; those come in step 3.

## Targets

| Target | Built | Ran | Notes |
|---|---|---|---|
| `x86_64-pc-windows-msvc` | yes | yes | AMD Ryzen 7 9800X3D; libcrux selected its AVX2 path at runtime. |
| `aarch64-linux-android` | yes | yes, Galaxy S25 Ultra, Android 17 | libcrux selected its NEON path at runtime. Binary pushed to `/data/local/tmp`, removed afterwards (verified). |
| `x86_64-unknown-linux-gnu` | `cargo check` only | no | Linking fails here: no Linux linker (`linker cc not found`), and WSL is not installed. |
| `aarch64-apple-ios` | `cargo check` only | no | Cannot link or run without macOS and an Apple SDK. |
| `aarch64-apple-darwin` | `cargo check` only | no | Same. |

`cargo check` compiles every crate, including libcrux's AVX2 and NEON code paths, but does not link or run anything. Linux, iOS and macOS are therefore unverified at runtime.

## Timings

µs per call. ML-KEM, keygen and verify: median of 15 batches of 100–400 calls. ML-DSA sign: mean over 2000 signatures (20 keys × 100 random messages and random values), because the signing time depends on how many rejection-loop iterations a given input needs, and a single fixed input varied 2–3× between runs (42–215 µs on the desktop) in a first version of this spike. "lc portable" calls libcrux's `portable` module directly, bypassing SIMD dispatch.

### Desktop, AMD Ryzen 7 9800X3D (AVX2), single thread

| Operation | libcrux (AVX2) | libcrux portable | RustCrypto, same run | HLD T1 | libcrux / T1 |
|---|---|---|---|---|---|
| ML-KEM-768 keygen | 9.8 | 15.5 | 38.0 | 41 | 0.24 |
| ML-KEM-768 encaps | 10.3 | 19.6 | 40.4 | 41 | 0.25 |
| ML-KEM-768 decaps | 10.8 | 23.3 | 56.0 | 56 | 0.19 |
| ML-DSA-65 keygen | 35.9 | 66.6 | 167.1 | — | — |
| ML-DSA-65 sign, 64 B | 90.9 | 254.8 | 550.8 | 952 | 0.10 |
| ML-DSA-65 verify, 64 B | 38.2 | 68.7 | 59.8 | 60 | 0.64 |

Second run: within 1% on every row except sign (90.0 / 258.9 / 569.7).

### Galaxy S25 Ultra, pinned to cpu7 (4.47 GHz prime core) — T1 "big core"

| Operation | libcrux (NEON) | libcrux portable | RustCrypto | HLD T1 | libcrux / T1 |
|---|---|---|---|---|---|
| ML-KEM-768 keygen | 13.6 / 10.8 | 10.4 / 11.5 | 23.1 / 24.4 | 26 | 0.52 |
| ML-KEM-768 encaps | 11.4 / 12.1 | 12.7 / 13.3 | 26.8 / 27.8 | 26 | 0.47 |
| ML-KEM-768 decaps | 12.5 / 13.0 | 14.5 / 15.1 | 37.2 / 38.3 | 35 | 0.37 |
| ML-DSA-65 keygen | 48.7 / 49.9 | 49.6 / 51.0 | 132.6 / 136.7 | — | — |
| ML-DSA-65 sign, 64 B | 179.6 / 185.5 | 181.8 / 188.3 | 482.5 / 486.0 | 443 | 0.42 |
| ML-DSA-65 verify, 64 B | 51.1 / 51.8 | 51.6 / 52.1 | 51.4 / 51.8 | 49 | 1.05 |

(two runs, separated by `/`)

### Galaxy S25 Ultra, pinned to cpu0–1 (3.53 GHz cores) — T1 "pinned to cores 0–1"

| Operation | libcrux (NEON) | libcrux portable | RustCrypto | HLD T1 | libcrux / T1 |
|---|---|---|---|---|---|
| ML-KEM-768 keygen | 23.4 | 21.9 | 54.5 | 58 | 0.40 |
| ML-KEM-768 encaps | 25.1 | 25.7 | 59.5 | 60 | 0.42 |
| ML-KEM-768 decaps | 27.3 | 29.6 | 82.9 | 82 | 0.33 |
| ML-DSA-65 keygen | 103.5 | 98.4 | 288.2 | — | — |
| ML-DSA-65 sign, 64 B | 491.6 | 407.6 | 1023.0 | 425 | 1.16 |
| ML-DSA-65 verify, 64 B | 114.2 | 109.0 | 105.3 | 105 | 1.09 |

The sign row is not comparable with T1: the RustCrypto mean in this run is 1023 µs against T1's 425 µs for the same crate, so T1 most likely timed one fixed input that needed few rejection iterations. Against the same-run RustCrypto figure, libcrux signs 2.1× faster.

On the S25 cores 0–5 are not efficiency cores (3.53 GHz, the same core type as 6–7 at a lower clock). The "efficiency cores" wording in HLD T1 and ALGORITHMS A2 describes a pinning, not a different core type.

### Re-run on the phone, portable path (owner decision D-S4-1)

The owner chose the verified portable implementation on ARM (HLD §4). Same binary, re-run 2026-11-28; the "lc portable" column is what `hp-crypto` will run on phones. Two runs per core set.

| Operation | cpu7, portable | cpu0–1, portable | (cpu7 / cpu0–1 NEON, same runs) |
|---|---|---|---|
| ML-KEM-768 keygen | 10.7 / 11.7 | 23.4 / 22.3 | 11.6 / 11.1 · 23.4 / 24.1 |
| ML-KEM-768 encaps | 12.8 / 13.5 | 26.1 / 26.4 | 11.6 / 12.1 · 26.4 / 25.5 |
| ML-KEM-768 decaps | 14.8 / 15.3 | 29.8 / 31.4 | 12.6 / 13.1 · 27.2 / 27.2 |
| ML-DSA-65 keygen | 50.0 / 52.2 | 98.9 / 101.2 | 49.2 / 50.6 · 104.7 / 110.2 |
| ML-DSA-65 sign, 64 B (mean of 2000) | 188.3 / 191.9 | 399.2 / 396.8 | 185.3 / 189.1 · 410.7 / 405.1 |
| ML-DSA-65 verify, 64 B | 52.2 / 53.0 | 103.1 / 102.0 | 51.7 / 52.3 · 109.7 / 108.1 |

Portable is at most 1.2× NEON (decaps) and faster than NEON on cores 0–1 for keygen, sign and verify. Binary removed from the phone afterwards (verified).

**Reference figures for `hp-bench --check`** (HLD §4: fail above 3× these): desktop libcrux AVX2 column above; phone libcrux portable column of this section, using the slower of the two runs.

## Observations

1. **SIMD is always on.** libcrux's `build.rs` enables its AVX2 backend on every x86_64 build and NEON on every aarch64 build, then picks one at runtime from CPU detection (`LIBCRUX_DISABLE_SIMD128/256` turn this off at build time). The crate features `simd128`/`simd256` only force it, and enabling `simd128` on an x86_64 build does not compile (`unresolved import core::arch::aarch64`).
2. **NEON buys nothing on the S25.** libcrux NEON and libcrux portable are within noise of each other on every operation, on both core types. AVX2 on the desktop is 1.6–2.8× faster than portable.
3. **Only part of the code is formally verified.** From the crates' READMEs: for ML-KEM, "the portable and AVX2 code for field arithmetic, NTT polynomial arithmetic, serialization, and the generic code for high-level algorithms is formally verified using hax and F\*". For ML-DSA, only "the portable and AVX2 code for field arithmetic, NTT polynomial arithmetic, and serialization". **The NEON code, which is what runs on phones by default, is not listed as verified for either crate**, and ML-DSA's high-level algorithm code is not listed either.
4. **The API fits the determinism rule.** Every libcrux function takes its randomness as explicit byte arrays (`[u8; 64]` for ML-KEM keygen, `[u8; 32]` for encaps, ML-DSA keygen and hedged signing), so `hp-crypto` can draw from the injected `Rng` without libcrux's `rand` feature.
5. **`unsafe` lives in the dependency.** `libcrux-intrinsics` has about 200 source lines containing `unsafe` (its SIMD intrinsics wrappers). `#![forbid(unsafe_code)]` in `hp-crypto` is unaffected, since it applies to our crate only.
6. ML-DSA signing takes a context string (≤ 255 B, FIPS 204), which gives domain separation for free; the spec will say what goes there.

## Owner decisions needed

- **D-S4-1. NEON or portable on aarch64?** The HLD chose libcrux because it is "formally verified". On phones the default dispatch runs NEON code that is outside the verified set, and it is no faster there (observation 2). Options: (a) keep the default dispatch; (b) on aarch64 call libcrux's `portable` module explicitly, which is verified for ML-KEM and costs nothing measurable; (c) build with `LIBCRUX_DISABLE_SIMD128=1`, which does the same through an environment variable that a build can silently lose. I have not chosen one; (b) is the one that does not depend on the build environment.
- **D-S4-2. ML-DSA's verification is narrower than the HLD implies.** HLD §4 says the lattice primitives are formally verified. For ML-DSA that holds for the arithmetic, NTT and serialization only, not the signing and verification algorithms themselves. This does not block M0; I suggest the HLD wording is made exact.

## What did not work or was not done

- Linux, iOS and macOS: type-checked only (see Targets).
- `simd128` cannot be enabled as a plain feature on a multi-target build (observation 1). Not needed, since `build.rs` enables it.
- WSL is not installed on this machine. CLAUDE.md suggests WSL for `cargo-fuzz`; this will matter for the M0 fuzz runs.

## Addendum, 2026-11-29: turning NEON off for the whole build (M1 step-0 answer O2)

Question: the ML-KEM Braid needs libcrux's `incremental` ML-KEM API (feature `incremental`). In 0.0.12 that API exists only in a multiplexing form, which picks NEON on aarch64 when the CPU has it; its `portable` instantiation is `pub(crate)`. Can NEON be removed from the build so that the multiplexer can only reach portable code?

**Answer: yes.** Set the environment variable `LIBCRUX_DISABLE_SIMD128=1` for the build. Then the incremental API runs portable code on ARM, and the HLD §4 exception is not needed for NEON. Only the "experimental API" part of the exception remains.

Code: `spikes/libcrux-neon-off/` (outside the workspace; `libcrux-ml-kem =0.0.12` with `mlkem768, std, alloc, incremental`, `libcrux-platform =0.0.4`).

### How it works

- The build scripts of `libcrux-ml-kem 0.0.12`, `libcrux-ml-dsa 0.0.12`, `libcrux-sha3 0.0.12` and `libcrux-intrinsics 0.0.10` all do the same thing on `target_arch = "aarch64"`: they emit `cfg feature="simd128"` unless `LIBCRUX_DISABLE_SIMD128` is `1`, `y` or `Y`. Each declares `rerun-if-env-changed` for it. On x86-64 the variable has no effect; `simd256` has its own `LIBCRUX_DISABLE_SIMD256`, which stays unset.
- In `libcrux-ml-kem/src/ind_cca/incremental/multiplexing.rs`, with `simd128` off the names used by the NEON branch are imported from `portable` (`#[cfg(not(feature = "simd128"))] use portable::{… as …_neon}`). The runtime test `libcrux_platform::simd128_support()` still returns `true` on the phone, but both branches then call portable code. The `neon` module is not compiled at all.
- Set for the workspace in `.cargo/config.toml`:

  ```toml
  [env]
  LIBCRUX_DISABLE_SIMD128 = "1"
  ```

  This was tested: with `[env]` in a config file and nothing in the shell, re-using a target directory built without it, cargo rebuilt the four libcrux crates and the NEON symbols were gone.

### Proof of which path runs: symbols in the aarch64 binary

Release builds for `aarch64-linux-android` in WSL (NDK r28c), symbol names counted with `llvm-nm -C`:

| Symbols matching | Default build | `LIBCRUX_DISABLE_SIMD128=1` | Same, set via `.cargo/config.toml [env]` |
|---|---|---|---|
| `ind_cca::incremental::neon` | 4 | **0** | **0** |
| `ind_cca::incremental::portable` | 0 | 4 | 4 |
| `vector::neon` (any NEON vector code) | 10 | **0** | not counted |
| `libcrux_sha3::simd…` / `simd128` | 6 | **0** | not counted |

A runtime test cannot see which path ran: the CPU check says `true` either way, and the outputs are identical. Proposal for `hp-crypto`:

1. A build-script guard. On `target_arch = "aarch64"`, `hp-crypto/build.rs` fails the build unless `LIBCRUX_DISABLE_SIMD128 == "1"` (with `rerun-if-env-changed`). Because cargo gives every build script of one build the same environment, the guard sees what libcrux's build scripts see.
2. A symbol check in the M1 acceptance. Run `llvm-nm -C` on the phone test binary and require zero `::neon` symbols from `libcrux_*`, with the output in the report.

### Equivalence and timings on the phone

Galaxy S25 Ultra, Android 17. For each of 1000 random seeds the spike checks five things:

- `KeyPairBytes::from_seed(seed)` gives the same encapsulation key as one-shot `generate_key_pair(seed)` (`ek` = `pk2` ‖ first 32 B of `pk1`).
- `validate_pk_bytes` accepts it.
- `encapsulate1` + `encapsulate2` with randomness `m` give the same ciphertext (`ct1` ‖ `ct2`) and shared secret as one-shot `encapsulate(ek, m)`.
- `decapsulate_incremental_key` gives the same shared secret.
- One-shot `decapsulate` agrees.

Result: **0 mismatches in all four runs** (two builds × two core sets).

Medians of 9 runs of 2000 calls, µs (lower is better):

| Operation | NEON, core 7 | **portable, core 7** | NEON, core 0 | **portable, core 0** |
|---|---|---|---|---|
| `KeyPairBytes::from_seed` (keygen) | 12.89 | **15.61** | 27.93 | **28.16** |
| `encapsulate1` | 10.42 | **14.31** | 22.65 | **25.99** |
| `encapsulate2` | 0.44 | **1.73** | 1.01 | **3.11** |
| `decapsulate_incremental_key` | 7.83 | **16.12** | 16.41 | **27.25** |
| `validate_pk_bytes` | 2.89 | **2.22** | 5.89 | **3.88** |
| one-shot `portable::encapsulate` (the M0 path) | 21.79 | 17.63 | 31.25 | 32.52 |

- Portable costs at most about 8 µs more per call on core 7. The Braid does one keygen, one `encapsulate1`, one `encapsulate2` and one decapsulation per epoch, over tens of messages, so this is negligible.
- The one-shot row is the same code in both builds; its spread (17.6–21.8 µs on core 7) is run-to-run noise on the phone.
- "Core 0" means `taskset 01`, a single core of the 0–1 pair. The full `hp-bench` rows for the incremental calls (cores 7 and 0–1) come with the M1 build, as O2 asks.

The equivalence was checked on the phone only. The desktop uses AVX2, which the HLD allows, and `hp-crypto` will repeat the check in its tests on every target.

### What libcrux says about verification of the incremental code

- **README** (`libcrux-ml-kem 0.0.12`), on the `incremental` feature: "An experimental API, which allows for incremental encapsulation". Its verification section says "the portable and AVX2 code for field arithmetic, NTT polynomial arithmetic, serialization, and the generic code for high-level algorithms is formally verified" and points to `proofs/verification_status.md`. That file is not in the published crate.
- **`proofs/verification_status.md`** at tag `libcrux-ml-kem-v0.0.12` of `cryspen/libcrux` (Apache-2.0; SHA-256 `32d59d0bee08863828434add5cabfeff9a8f006b25ac1e2c142e8f8e82bc7dfe`). It lists generic modules, including `ind_cca` (27 functions, 26 proved correct), plus portable, AVX2 and NEON vector modules. **It has no row for the incremental module** (`ind_cca/incremental.rs`, `incremental/multiplexing.rs`). The portable vector arithmetic underneath is listed as verified.
- So the verification of the incremental API is **not stated**. This goes on the audit list.
- The same table also shows generic modules with partial or no proofs: `ind_cpa` 0/21, `sampling` 0/5, `matrix` 0/5 correct, `serialize` 2/20. Those modules are under the one-shot API M0 uses too. HLD §4 says "ML-KEM is verified end to end"; by this table that is stronger than libcrux's own status file claims, which calls itself "a rough guide". This is reported, not changed.

### Cleanup

Phone: `/data/local/tmp/neon-default` and `neon-off` removed; `/data/local/tmp` again holds only files that predate these sessions. WSL: `~/neonoff` left for reuse.
