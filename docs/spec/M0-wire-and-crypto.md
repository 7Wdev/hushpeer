# M0 spec — `hp-wire`, `hp-crypto`, `hp-bench`

Status: **approved** (2026-11-28) with the answers in `docs/spec/M0-approval.md`, which are applied below.
Inputs: `HLD.md` v1.1 as amended 2026-11-28 (§4, §5.1, §7.2, §8.1, §8.3, §17), `docs/ALGORITHMS.md` §1, `docs/briefs/M0-foundation.md`, `docs/spikes/libcrux-check.md`.

Conventions in this document: offsets and lengths are in bytes; all integers are **big-endian** and unsigned; `‖` is concatenation; `u64_be(x)` is the 8-byte big-endian encoding; "reject" means the decoder returns an error and produces no value.

---

## 0. Deviations from the HLD, and items needing an explicit yes

### 0.1 Deviations (HLD text that this spec changes; `HLD.md` §8.3 updated for V1 and V2)

| # | HLD text | This spec | Reason |
|---|---|---|---|
| V1 | §8.3 link frame `type (1) ‖ flags (1) ‖ len (2) ‖ …` | A `ver` byte is added in front: `ver (1) ‖ type (1) ‖ flags (1) ‖ len (2)`. S-frame padding shrinks from 12 to 11 bytes. Frame sizes unchanged (512 / 1024). | HLD §4 (amended): containers, the link frame included, start with `ver`. The §8.3 frame line predates that rule. |
| V2 | §8.3 symbol payload `object_id (16) ‖ symbol_index (4) ‖ symbol (320) ‖ MAC (12)` | `ver (1)` added in front; padding 56 → 55 bytes. | Same rule: "symbol payload" is listed as a container in §4. |
| V3 | Brief: `kdf(label, ikm, info) -> [u8; N]` | Returns `SecretBytes<N>`, not a bare array. | CLAUDE.md: secrets are not `Clone`/`Debug` and are zeroized; a bare array is both. |
| V4 | Brief step 1 item 5 lists the manifest but not the prekey record | The prekey record (HLD §5.1, amended) is specified and built as an M0 wire type. | The SPK moved out of the manifest into it (owner answer 5). |

### 0.2 Questions asked and the owner's answers (`docs/spec/M0-approval.md`)

| # | Question | Answer |
|---|---|---|
| Q1 | `ver` byte in front of the link frame and the symbol payload (V1, V2). | Accepted. |
| Q2 | Tor's prefix string `"Derive temporary signing key hash input"` in secret-key blinding is not a Hushpeer label. | Kept verbatim, as a listed exception (§5.4). |
| Q3 | Tor's blinding vectors could not be downloaded. | None will be supplied. Fallback: self-consistency plus the algebraic identities of §4.3. "Check against Tor's vectors" is an open item for the external audit. |
| Q4 | Release profile `opt-level = "z"` also applies to the crypto dependencies. | `opt-level = 3` overrides added for them (§1). After the M0 report (crypto inlined into a crate at `"z"` measured 1.1–1.6× slower): **every `hp-*` crate** also gets `opt-level = 3` (CLAUDE.md "Workspace conventions"). UI crates keep `"z"`. |
| Q5 | `--check` bound for primitives S4 did not measure. | As proposed (§8.1): S4 for ML-KEM and ML-DSA, T1 for X25519, Ed25519, ChaCha20-Poly1305 and the handshake; X-Wing, BLAKE3, hybrid and ML-DSA keygen printed only. |
| Q6 | Composition of "full hybrid handshake". | The HLink exchange of HLD §7.1, both sides, primitives only: 2 X25519 ephemeral keygens; 6 X25519 DH (`ee`, `es`, `se` on each side); 1 X-Wing keygen, encaps, decaps; 8 HKDF calls; 4 ChaCha20-Poly1305 seal/open of the 32 B static keys. |
| Q7 | Units of §17 sizes. | Binary units (KiB, MiB, GiB) everywhere. |
| Q8 | Where the §4 parameters live. | `hp-crypto/src/params.rs` (now in `CLAUDE.md`). |
| Q9 | JSON KAT files. | Checked-in Python conversion script, converted files checked in with the original's provenance; no `serde_json`; tests need no Python at run time. |
| Q10 | Fuzzing on Windows saves no reproducer. | Fuzz in WSL, as the last acceptance step. Also build and run the test suite for `x86_64-unknown-linux-gnu` in WSL. |
| Q11 | T3 model not recorded. | The models of §8.2; differences from T3 reported, not tuned. |

The decisions marked ⚑ below were accepted as written. Notes from the review:

- **N1** (recovery key derivation) is fixed in `HLD.md` §5.5: BLAKE3 derive-key.
- **N2**: `BUNDLE_HOPS_INITIAL = 32`, provisional, in HLD §17. The M0 parser still accepts any `hops_left`.
- The reuse of the X25519 half of an X-Wing key in session setup (HLD §6.1, §2.4 here) is not resolved in M0; it goes at the top of the M1 spec.

---

## 1. Scope and platforms

In scope: `crates/hp-wire`, `crates/hp-crypto`, `crates/hp-bench`, and their tests, golden vectors and fuzz targets. Out of scope: sessions, ratchets, identity logic, storage, I/O, UI crates (brief).

Platforms: tests and benchmarks run on `x86_64-pc-windows-msvc` and on the phone (`aarch64-linux-android`); the test suite also runs on `x86_64-unknown-linux-gnu` in WSL, where fuzzing happens too (Q10). **`aarch64-apple-ios` and `aarch64-apple-darwin` were to be type-checked only; that is blocked** because `blake3`'s build script compiles C/NEON sources and needs a C compiler for the Apple target, which this Windows machine lacks. Accepted by the owner as an open item for the first build on a Mac; `blake3` stays on its default (not `pure`) features.

Workspace changes:

- Root `Cargo.toml`: add the three crates to `members` and to `[workspace.dependencies]`; add the third-party crates of §10 to `[workspace.dependencies]` with exact pins for libcrux.
- `[profile.release.package.<crate>] opt-level = 3` for every `hp-*` crate (`hp-wire`, `hp-crypto`, `hp-bench`) and, per Q4, for the cryptographic dependency crates: `libcrux-ml-kem`, `libcrux-ml-dsa`, `libcrux-sha3`, `libcrux-intrinsics`, `curve25519-dalek`, `ed25519-dalek`, `x25519-dalek`, `chacha20`, `poly1305`, `chacha20poly1305`, `blake3`, `sha2`, `argon2`, `blake2`, `raptorq`. The rest of the release profile is unchanged.
- `[profile.dev.package.<crate>] opt-level = 3` for `libcrux-ml-kem`, `libcrux-ml-dsa`, `libcrux-sha3`, `libcrux-intrinsics`, `curve25519-dalek`, `blake3`, `argon2`, `blake2`, `sha2`, so the known-answer and property tests run in seconds in debug builds (accepted after the build).
- `hp-crypto` features, none enabled by production crates: `test-rng` (the deterministic `TestRng` of §9.1), `test-vectors` (`BlindingFactor::from_raw`, `hazmat_for_tests`), `bench` (§8.1). No app crate depends on `hp-crypto` in M0, so a release build of the app crates enables none of them.
- Each crate: `edition = "2024"`, `license = "MIT"`, `#![forbid(unsafe_code)]`.

Dependency direction: `hp-wire` → `blake3`, `zeroize`. `hp-crypto` → the crates of HLD §4 (no `hp-wire`). `hp-bench` → `hp-crypto`, `raptorq`.

---

## 2. `hp-crypto` public API

### 2.1 Common rules

- **Randomness.** Every function that needs randomness takes `rng: &mut R` where `R: rand_core::CryptoRng + ?Sized` (rand_core 0.10.1, the version libcrux and x25519-dalek 3 already share). No global or OS RNG anywhere in `hp-crypto`.
- **Secret types** implement `Zeroize` and `ZeroizeOnDrop`, are not `Clone`, `Copy` or `PartialEq`, and have a manual `Debug` that prints `<redacted>`. Equality is `subtle::ConstantTimeEq`. Raw bytes are reached only through a method named `expose_secret()`.
- **Public types** are `Clone`, `Eq`, `Hash`; a `Debug` prints the type name and the first 4 bytes in hex. Public types of 32 bytes or less are also `Copy`; larger ones are not.
- **Backends (owner answer 1).** A private module `backend` selects the lattice implementation: on `target_arch = "x86_64"` it uses libcrux's top-level functions (runtime AVX2 dispatch with a portable fallback); on every other architecture it uses `libcrux_ml_kem::mlkem768::portable` and `libcrux_ml_dsa::ml_dsa_65::portable` explicitly. libcrux-sha3's top-level `sha256` and `shake256` are portable on all targets (checked in its source).
- **Residual.** libcrux, ed25519-dalek and x25519-dalek make internal copies of keys on the stack that `hp-crypto` cannot zeroize. `hp-crypto` keeps its own copies in zeroizing buffers and builds the libraries' key values only for the duration of a call.
- **Errors.** One `CryptoError` enum, `#[non_exhaustive]`: `InvalidPublicKey`, `InvalidSignature`, `InvalidLength`, `AeadOpenFailed`, `CounterExhausted`, `NonContributoryDh`, `ShamirInvalidShares`, `ShamirInvalidParameters`, `Bip39UnknownWord`, `Bip39WrongWordCount`, `Bip39BadChecksum`, `PostageBitsOutOfRange`, `Argon2`, `SigningFailed`. No error carries secret data.

### 2.2 Generic secret holders

| Type | Content | Secret | Copy |
|---|---|---|---|
| `SecretBytes<const N: usize>` | `[u8; N]` | yes | no |
| `SecretVec` | `Vec<u8>` (Shamir secrets, mnemonic text) | yes | no |

`SecretBytes::<N>::random(rng)`, `SecretBytes::<N>::from_array([u8; N])` (consumes and zeroizes the argument's copy where the caller owns it), `expose_secret(&self) -> &[u8; N]`.

### 2.3 Labels — `hp_crypto::labels`

`pub struct Label(&'static str)` with a private field: values exist only as the constants of `labels.rs` (§5), so no KDF can be called with an ad-hoc string. `Label::as_str()`. A unit test asserts that all labels are distinct, ASCII, at most 64 bytes, and match `^hushpeer/v1/[a-z0-9-]+/[a-z0-9-]+$` (for the exceptions of §5.4, a separate list with its own test).

### 2.4 X-Wing (construction in §3)

| Type | Content | Secret | Copy |
|---|---|---|---|
| `XWingSecretKey` | 32 B seed plus its expansion (ML-KEM private key 2400 B, X25519 scalar 32 B, public key) | yes | no |
| `XWingPublicKey` | 1216 B: `pk_M (1184) ‖ pk_X (32)` | no | no |
| `XWingCiphertext` | 1120 B: `ct_M (1088) ‖ ct_X (32)` | no | no |
| `XWingKeyPair` | `{ secret: XWingSecretKey, public: XWingPublicKey }` | (secret part) | no |
| `SharedSecret` | 32 B | yes | no |

- `XWingKeyPair::generate(rng)`: draws 32 B, expands (§3.1).
- `XWingSecretKey::from_seed(SecretBytes<32>)`: deterministic; used by KATs and by later milestones that derive keys.
- `XWingSecretKey::public_key(&self) -> XWingPublicKey`.
- `XWingSecretKey::decapsulate(&self, &XWingCiphertext) -> SharedSecret`: infallible (ML-KEM implicit rejection; X-Wing has no contributory check).
- `XWingPublicKey::encapsulate(&self, rng) -> (XWingCiphertext, SharedSecret)`: draws a 64 B `eseed`.
- `XWingPublicKey::from_bytes(&[u8; 1216]) -> Result<Self, CryptoError>`: runs the FIPS 203 §7.2 encapsulation-key modulus check on `pk_M` (libcrux `validate_public_key`); `pk_X` is accepted as any 32 bytes, as in the draft. `as_bytes()`.
- `XWingCiphertext::from_bytes(&[u8; 1120])`: infallible, any bytes. `as_bytes()`.

X25519 on its own (HLink ephemeral keys, M3) is not exposed in M0 except to `hp-bench` through the `bench` feature (§8.1), which keeps the secret inside an opaque type; its API is part of the M3 spec. (Session setup's reuse of the X25519 half of an X-Wing key, HLD §6.1, is an M1 spec question and is not provided here.)

### 2.5 Hybrid signatures (format in §4)

| Type | Content | Secret | Copy |
|---|---|---|---|
| `HybridSigningKey` | Ed25519 seed (32) and ML-DSA-65 seed ξ (32), plus their expansions | yes | no |
| `HybridVerifyingKey` | 1984 B: `ed (32) ‖ mldsa (1952)` | no | no |
| `HybridSignature` | 3373 B: `ed_sig (64) ‖ mldsa_sig (3309)` | no | no |
| `Ed25519PublicKey` | 32 B | no | yes |
| `Ed25519Signature` | 64 B | no | no |

- `HybridSigningKey::generate(rng)`; `HybridSigningKey::from_seed(SecretBytes<64>)` with seed = `ed_seed ‖ ξ`.
- `HybridSigningKey::verifying_key(&self) -> HybridVerifyingKey`.
- `HybridSigningKey::sign(&self, label: &Label, msg: &[u8], rng) -> Result<HybridSignature, CryptoError>`. (Build clarification: libcrux's ML-DSA signing returns an error if rejection sampling gives up, which FIPS 204 permits, so `sign` reports it as `SigningFailed` instead of panicking.)
- `HybridVerifyingKey::verify(&self, label: &Label, msg: &[u8], sig: &HybridSignature) -> Result<(), CryptoError>`.
- `HybridVerifyingKey::from_bytes(&[u8; 1984])`: the Ed25519 half must decompress to a point that is not of small order; the ML-DSA half is any 1952 bytes (every bit pattern decodes). `as_bytes()`, `ed25519(&self) -> Ed25519PublicKey`.
- `HybridSignature::from_bytes(&[u8; 3373])`: infallible. `as_bytes()`.

### 2.6 Ed25519 key blinding (construction in §4.3)

| Type | Content | Secret | Copy |
|---|---|---|---|
| `BlindingFactor` | 32 B `h` before clamping | yes (it is derived from `addr_key`) | no |
| `BlindedSigningKey` | expanded secret `(a', RH')`, 64 B, and `A'` | yes | no |

- `BlindingFactor::derive(addr_key: &SecretBytes<32>, device_id: &[u8; 16], a: &Ed25519PublicKey, presence_epoch: u64) -> BlindingFactor`.
- `BlindingFactor::from_raw(SecretBytes<32>)`: test vectors only (`#[cfg(any(test, feature = "test-vectors"))]`).
- `Ed25519PublicKey::blind(&self, &BlindingFactor) -> Result<Ed25519PublicKey, CryptoError>`: rejects a key that does not decompress or is not torsion-free.
- `HybridSigningKey::blind_ed25519(&self, &BlindingFactor) -> BlindedSigningKey`.
- `BlindedSigningKey::public_key() -> Ed25519PublicKey`, `BlindedSigningKey::sign(&self, msg) -> Ed25519Signature`.
- `Ed25519PublicKey::verify_strict(&self, msg, &Ed25519Signature) -> Result<(), CryptoError>`: standard RFC 8032 verification (ed25519-dalek `verify_strict`). A blinded signature verifies with this unchanged, which is what BEP-44 needs.

### 2.7 AEAD

Two key types, so that a counter-nonce key can never be used with random nonces and vice versa.

**`CounterAead`** (ChaCha20-Poly1305, RFC 8439; wire use). Secret. Holds a 32 B key and the next send counter.
- `CounterAead::new(SecretBytes<32>)`.
- `seal(&mut self, aad: &[u8], buf: &mut [u8]) -> Result<(u64, [u8; 16]), CryptoError>`: encrypts in place with nonce `[0u8; 4] ‖ u64_be(counter)`, returns the counter used and the tag, then increments. At `u64::MAX` it returns `CounterExhausted` and never wraps.
- `open(&self, counter: u64, aad: &[u8], buf: &mut [u8], tag: &[u8; 16]) -> Result<(), CryptoError>`: decrypts in place; on failure `buf` is zeroed. Replay windows belong to the caller (link layer, M3).
- ⚑ Nonce byte order: big-endian counter, by the spec-wide rule. Noise uses little-endian; nothing here interoperates with Noise, so I chose consistency.

**`RandomNonceAead`** (XChaCha20-Poly1305; at rest and the presence record). Secret.
- `RandomNonceAead::new(SecretBytes<32>)`.
- `seal(&self, rng, aad, plaintext: &[u8], out: &mut [u8]) -> Result<usize, CryptoError>`: `out = nonce (24, from rng) ‖ ciphertext ‖ tag (16)`; `out.len()` must be `plaintext.len() + 40`.
- `open(&self, aad, sealed: &[u8], out: &mut [u8]) -> Result<usize, CryptoError>`.

### 2.8 KDFs and hashes

- `kdf<const N: usize>(label: &Label, ikm: &[u8], info: &[u8]) -> SecretBytes<N>`: HKDF-SHA-256 (RFC 5869). Extract with the default salt (32 zero bytes); Expand with `info' = u8(len(label)) ‖ label ‖ info`. Compile-time check `N ≤ 8160`.
- `kdf_salted<const N: usize>(label, salt: &[u8], ikm, info) -> SecretBytes<N>`: the same with an explicit salt, for chaining-key handshakes (M1, M3).
- `derive_key<const N: usize>(label: &Label, material: &[u8]) -> SecretBytes<N>`: BLAKE3 derive-key mode, context string = `label`, output extended by BLAKE3's XOF for `N > 32`.
- `keyed_hash(key: &SecretBytes<32>, data: &[u8]) -> [u8; 32]`: BLAKE3 keyed mode. Output is not a secret type (tags and MACs are public).
- `hash(data: &[u8]) -> [u8; 32]`: BLAKE3.

Use: HKDF inside handshakes and ratchets only; `derive_key` for everything else (HLD §4, amended).

### 2.9 Tags (HLD §8.1, ALGORITHMS §1)

- `enum TagKind<'a> { Device(&'a [u8; 16]), Mailbox, Group }`.
- `tag(key: &SecretBytes<32>, kind: TagKind, epoch: u64) -> [u8; 8]` = `BLAKE3_keyed(key, code ‖ ctx ‖ u64_be(epoch))[0..8]`, with `code` = ASCII `"dev"` (3 B), `"mbox"` (4 B) or `"grp"` (3 B), and `ctx` = the 16 B `device_id` for `Device` and empty otherwise. The caller computes `epoch = unix_seconds / 86400` (`TAG_EPOCH`).
- Constant tags (§5.3, §5.5): `invite_tag(seed)`, `reply_tag(reply_key)` = `derive_key::<32>(label, key)[0..8]` with the labels of §5.2. The recovery tag is M1.

### 2.10 Argon2id

- `enum Argon2Profile { Password, RequestWork }`: `Password` = m 65 536 KiB, t 3, p 4 (RFC 9106 second profile); `RequestWork` = m 65 536 KiB, t 1, p 1 (HLD §4). Version 0x13, output 32 B, salt exactly 16 B.
- `argon2id(profile, password: &[u8], salt: &[u8; 16]) -> Result<SecretBytes<32>, CryptoError>`.
- A crate-private `argon2id_raw(m, t, p, secret, ad, …)` exists for the RFC 9106 vector, which uses a secret and associated data and a 32 KiB memory size. It is not public.

### 2.11 Shamir over GF(2⁸)

- Field: GF(2⁸) with the AES polynomial x⁸ + x⁴ + x³ + x + 1 (0x11B). Multiplication is constant-time (shift-and-add over all 8 bits with masks, no lookup tables, since table indices would be secret); inversion is `a^254`.
- `struct Share { x: u8, y: SecretVec }`: secret.
- `split(secret: &[u8], t: u8, n: u8, rng) -> Result<Vec<Share>, CryptoError>`: requires `2 ≤ t ≤ n ≤ 255` and `1 ≤ secret.len() ≤ 1024`; for each byte, a random polynomial of degree `t−1` with that byte as constant term; share `i` has `x = i` for `i = 1..=n`.
- `combine(shares: &[Share]) -> Result<SecretVec, CryptoError>`: Lagrange interpolation at 0. Rejects: an empty list, `x = 0`, duplicate `x`, unequal `y` lengths. It cannot detect wrong shares; that is the caller's AEAD check (brief). With fewer than `t` shares it returns an unrelated value without error, by construction.

### 2.12 BIP-39 (English, 24 words)

- `mnemonic_from_seed(seed: &SecretBytes<32>) -> Mnemonic`; `Mnemonic` is secret (`SecretVec` of the text), `words(&self) -> impl Iterator<Item = &str>`.
- Word lookup in both directions scans the whole list with `subtle` comparisons, so timing does not depend on which word (only a word's length can influence it).
- `seed_from_mnemonic(text: &str) -> Result<SecretBytes<32>, CryptoError>`: splits on ASCII whitespace; exactly 24 words; each must be a word of the English list in lowercase ASCII (no prefix matching or case folding: those are UI concerns); checksum = first 8 bits of SHA-256(entropy).
- The 32 B seed is the BIP-39 entropy itself. BIP-39's PBKDF2 seed stretching is not used (HLD §5.1: the words show `root_seed`).
- Word list: `bip-0039/english.txt` from `bitcoin/bips`, 2048 words, MIT licence (BIP-39 header: "License: MIT"), embedded with `include_str!`. A test checks its BLAKE3 hash and that it is sorted and unique.

### 2.13 Postage (HLD §8.4)

- `postage_bits(bundle_id: &[u8; 16], nonce: &[u8; 8]) -> u32` = number of leading zero bits of `BLAKE3(bundle_id ‖ nonce)`, most significant bit of byte 0 first.
- `postage_verify(bundle_id, nonce, min_bits: u8) -> bool`.
- `postage_mint(bundle_id, bits: u8) -> Result<[u8; 8], CryptoError>`: tries `nonce = u64_be(0), u64_be(1), …` and returns the first that reaches `bits`. Deterministic, no RNG. `bits > 32` is rejected (`PostageBitsOutOfRange`). The caller passes `POSTAGE_BITS_MSG` or `POSTAGE_BITS_SYMBOL` from `hp-wire::consts`.

---

## 3. X-Wing construction

Reference: **draft-connolly-cfrg-xwing-kem-11** (23 September 2026), §5.1–§5.5, test vectors in Appendix C. Sizes: secret key 32, public key 1216, ciphertext 1120, shared secret 32.

### 3.1 Key generation

```
expanded          = SHAKE256(sk, 96 bytes)                 sk = 32 random bytes (the secret key)
(pk_M, sk_M)      = ML-KEM-768.KeyGen_internal(d = expanded[0..32], z = expanded[32..64])
sk_X              = expanded[64..96]
pk_X              = X25519(sk_X, 9)
pk                = pk_M ‖ pk_X
```

With libcrux: `generate_key_pair(expanded[0..64])`, whose 64-byte input is `d ‖ z` (confirmed in S4: identical keys to RustCrypto's `from_seed(d ‖ z)`). SHAKE256 is `libcrux_sha3::shake256::<96>`. X25519 is `x25519-dalek` (`StaticSecret::from(sk_X)`, which clamps as RFC 7748 requires).

### 3.2 Encapsulation

```
eseed             = 64 random bytes
ek_X              = eseed[32..64]
ct_X              = X25519(ek_X, 9)
ss_X              = X25519(ek_X, pk_X)
(ss_M, ct_M)      = ML-KEM-768.EncapsDerand(pk_M, m = eseed[0..32])
ss                = SHA3-256(ss_M ‖ ss_X ‖ ct_X ‖ pk_X ‖ XWingLabel)       XWingLabel = 5c 2e 2f 2f 5e 5c  ("\./" "/^\")
ct                = ct_M ‖ ct_X
```

### 3.3 Decapsulation

```
(sk_M, sk_X, pk_M, pk_X) = expand(sk)
ss_M = ML-KEM-768.Decaps(sk_M, ct[0..1088])
ss_X = X25519(sk_X, ct[1088..1120])
ss   = SHA3-256(ss_M ‖ ss_X ‖ ct_X ‖ pk_X ‖ XWingLabel)
```

### 3.4 Tests

All three Appendix C vectors (seed, pk, eseed, ct, ss), using a crate-private `encapsulate_derand(pk, eseed)`. The vectors are copied from the draft's source repository at the `-11` revision, not transcribed by hand; provenance is recorded next to the file. Check value: vector 1 has `ss = d2df0522128f09dd8e2c92b1e905c793d8f57a54c3da25861f10bf4ca613e384`. Plus: tampered `ct_M` gives a different secret; tampered `ct_X` gives a different secret; a public key failing the modulus check is rejected by `from_bytes`.

---

## 4. Hybrid signatures and key blinding

### 4.1 Hybrid signature format

```
vk   = ed_pk (32) ‖ mldsa_pk (1952)                                   1984 B
M'   = u8(len(label)) ‖ label ‖ vk ‖ msg
sig  = Ed25519.Sign(ed_sk, M') (64) ‖ ML-DSA-65.Sign(mldsa_sk, M', ctx = label, rnd) (3309)     3373 B
```

- Ed25519: pure Ed25519, RFC 8032 §5.1.6, deterministic.
- ML-DSA-65: FIPS 204 Algorithm 2 (external, "pure" interface) with the context string `ctx = label` (≤ 255 B), hedged: `rnd` = 32 bytes from the injected RNG.
- ⚑ Binding: `M'` includes the label (domain separation per object type) and the **whole hybrid public key**, so neither component signature can be lifted into a different hybrid key or a different object type.
- **Verification: both must verify.** `verify` computes both checks (Ed25519 `verify_strict` on `M'`; ML-DSA-65 verify on `M'` with `ctx = label`) and returns `Ok(())` only if both succeed, `InvalidSignature` otherwise. There is no mode that accepts one component.
- Tests: valid signature verifies; flipping any one bit in the Ed25519 part, in the ML-DSA part, in the message, or in either public-key half makes it fail; a signature made under one label fails under another; swapping in the Ed25519 half of a second valid signature over the same message fails.

### 4.2 Labels used for signatures

Listed in §5.1 (`…/manifest-sig`, `…/prekey-sig`).

### 4.3 Ed25519 key blinding (HLD §7.2; Tor rend-spec-v3 Appendix A.2)

Following Tor's "key derivation scheme" (rend-spec-v3 A.2), with Hushpeer's inputs to `h`:

```
A      = the device's DSK Ed25519 public key (32 B), torsion-free
h_raw  = BLAKE3_derive("hushpeer/v1/net/presence-blind", addr_key ‖ device_id ‖ A ‖ u64_be(presence_epoch))[0..32]
                                                                presence_epoch = unix_seconds / 21600   (PRESENCE_EPOCH)
h      = clamp(h_raw):  h[0] &= 248;  h[31] &= 63;  h[31] |= 64          (as Tor)
s_h    = h interpreted little-endian, reduced mod ℓ

Public:   A'  = s_h · A
Secret:   (a, RH) = expanded Ed25519 secret key: SHA-512(seed) → a = clamp(first 32 B) as a scalar, RH = last 32 B
          a'  = s_h · a  mod ℓ
          RH' = SHA-512("Derive temporary signing key hash input" ‖ RH)[0..32]      (Tor's string, Q2)
Sign:     standard RFC 8032 signing with the expanded key (a', RH') and public key A'
          (ed25519-dalek hazmat: ExpandedSecretKey { scalar: a', hash_prefix: RH' } + raw_sign::<Sha512>)
Verify:   standard Ed25519 verification against A'
```

- `H` in the amended HLD §7.2 is BLAKE3 derive-key under the label above (owner answer 8: derive-key outside handshakes). Tor uses SHA3-256 with a different input layout; only the step "from h to A', a', RH'" follows Tor.
- `A` is checked to be a valid, torsion-free point before blinding; otherwise `s_h · A` could leak or collide.
- Tests (Q3: no Tor vectors; the fallback the brief allows):  `verify(blind(A, h), msg, sign_blinded(sk, h, msg))` for 1000 random keys, factors and messages; `blind(A, h)` equals the public key of `blind_ed25519(sk, h)`; different epochs, device IDs or `addr_key`s give different `A'`; a signature under `A'` fails under `A` and under the `A'` of another epoch.

---

## 5. KDF and derivation labels (M0 and M1)

Form `hushpeer/v1/<module>/<purpose>`. All live in `hp_crypto::labels`. M1 labels are fixed now, as the brief asks; they are not used by M0 code except the label-uniqueness test.

### 5.1 Signature labels (domain separation inside `M'`, §4.1)

| Constant | Label | Used for | M |
|---|---|---|---|
| `SIG_MANIFEST` | `hushpeer/v1/identity/manifest-sig` | AIK over a device manifest | M1 (format M0) |
| `SIG_PREKEY` | `hushpeer/v1/identity/prekey-sig` | DSK over a prekey record | M1 (format M0) |

### 5.2 BLAKE3 derive-key labels

| Constant | Label | Input material | Output | M |
|---|---|---|---|---|
| `ROUTE_SALT` | `hushpeer/v1/route/salt` | `u64_be(period)` | 32 B salt key (ALGORITHMS §1) | M2 (fixed by ALGORITHMS) |
| `PRESENCE_BLIND` | `hushpeer/v1/net/presence-blind` | `addr_key ‖ device_id ‖ A ‖ u64_be(presence_epoch)` | 32 B `h_raw` | M0 |
| `PRESENCE_SEAL` | `hushpeer/v1/net/presence-seal` | `addr_key ‖ u64_be(presence_epoch)` | 32 B XChaCha20-Poly1305 key | M0 |
| `INVITE_PSK` | `hushpeer/v1/invite/psk` | `invite_seed` | 32 B | M1 |
| `INVITE_TAG` | `hushpeer/v1/invite/tag` | `invite_seed` | first 8 B = `invite_tag` | M1 |
| `INVITE_REPLY` | `hushpeer/v1/invite/reply` | `reply_key` (M1a §6.6; `invite_seed` for single-use links before the cover, 2026-12-24) | first 8 B = `reply_tag` | M1 |
| `INVITE_KNOCK` | `hushpeer/v1/invite/knock` | `invite_seed` | 20 B DHT infohash | M1 |
| `INVITE_DHT` | `hushpeer/v1/invite/dht` | `invite_seed` | 32 B Ed25519 seed | M1 |
| `INVITE_ONION` | `hushpeer/v1/invite/onion` | `invite_seed` | 32 B Ed25519 seed | M1 |
| `INVITE_BUNDLE` | `hushpeer/v1/invite/bundle` | `invite_seed` | 32 B XChaCha20-Poly1305 key | M1 |
| `INVITE_ACCESS` | `hushpeer/v1/invite/access` | `invite_seed ‖ u8(len(word)) ‖ word` | 32 B key for the access-word MAC | M1 |
| `ACCOUNT_AIK` | `hushpeer/v1/identity/aik` | `root_seed` | 64 B = Ed25519 seed ‖ ML-DSA ξ | M1 |
| `ACCOUNT_BACKUP` | `hushpeer/v1/identity/backup-key` | `root_seed` | 32 B ChaCha20-Poly1305 key (nonce 12 B, M5a §7.4) | M1 |
| `RECOVERY_TAG` | `hushpeer/v1/identity/recovery-tag` | `root_seed` | first 8 B | M1 |
| `RECOVERY_DHT` | `hushpeer/v1/identity/recovery-dht` | `root_seed` | 32 B Ed25519 seed | M1 |
| `SAFETY_CODE` | `hushpeer/v1/identity/safety-code` | sorted pair of `account_id`s ‖ invite or handshake transcript hash | 16 B → 6 words / 12 digits | M1 |
| `SESSION_HINT` | `hushpeer/v1/session/hint` | header key | 8 B rotating hint (HLD §6.3) | M1 |
| `SESSION_CONTENT` | `hushpeer/v1/session/content` | content key `CK` | 32 B AEAD key for the fanned-out content | M1 |

`INVITE_KNOCK`: 20 B because a BEP-5 infohash is 20 bytes.

### 5.3 HKDF labels (inside handshakes and ratchets)

| Constant | Label | Used for | M |
|---|---|---|---|
| `SESSION_SETUP` | `hushpeer/v1/session/setup` | `SK` of HLD §6.1 | M1 |

The Triple Ratchet's own KDF labels and info strings are Signal's, verbatim (owner answer 8). They will be listed, with their sources, in the M1 spec.

### 5.4 Domain strings that are not Hushpeer labels

Kept as written in the HLD or in external specifications; listed so the uniqueness test can cover them separately.

| String | Where | Reason |
|---|---|---|
| `"dev"`, `"mbox"`, `"grp"` | tag kind codes, ALGORITHMS §1 | Fixed by ALGORITHMS. |
| `"intro"` | mutual-contact token, HLD §5.3 item 2 | Fixed by HLD (M1). |
| `5c2e2f2f5e5c` | X-Wing combiner | X-Wing draft. |
| `"Derive temporary signing key hash input"` | blinding, §4.3 | Tor, kept verbatim (Q2). |

---

## 6. Byte layouts

### 6.0 Common rules (all types)

- Big-endian integers. Timestamps: `u64` Unix seconds, except the bundle's `expiry` and the invite's `expiry` (`u32` Unix minutes, as HLD §8.3).
- IP addresses in every M0 format are 16 bytes; IPv4 is written as an IPv4-mapped IPv6 address (`::ffff:a.b.c.d`), except the presence record's dedicated reflexive-IPv4 field. A port is `u16`.
- Lists: a `u8` count followed by fixed-size entries; maximums as stated per type.
- Reserved bits and padding are zero on encode and **rejected if non-zero** on decode, except where noted (bundle tag slots, which are random).
- Every decoder takes the complete input and rejects trailing bytes.
- Containers: `ver = 0x01` for every container in M0. Key-carrying objects: `suite_id = 0x01`, then `fmt = 0x01`.
- Cryptographic content (keys, signatures) is carried as opaque fixed-length bytes by `hp-wire`; validity is checked by `hp-crypto` when the value is used (§7.2).

### 6.1 Link frame (HLD §7.1, §8.3) — container

The AEAD (ChaCha20-Poly1305, `CounterAead`, counter nonce, no nonce on the wire) covers the whole plaintext including the header; `hp-wire` encodes and decodes the **plaintext** only. AAD is empty. Frame size is fixed by the link.

| Offset | Len | Field | Rules |
|---|---|---|---|
| 0 | 1 | `ver` | `0x01` |
| 1 | 1 | `type` | see table |
| 2 | 1 | `flags` | all bits reserved, `0x00` |
| 3 | 2 | `len` | body length, `0..=cap` |
| 5 | cap | body | `body[len..cap]` all zero |
| 5 + cap | 16 | AEAD tag | added by the link layer |

S frame: `cap = 491`, plaintext 496, total 512. M frame: `cap = 1003`, plaintext 1008, total 1024.

| `type` | Name | S | M | `len` rule |
|---|---|---|---|---|
| `0x00` | — | reject | reject | |
| `0x01` | keep-alive / cover | yes | yes | 0 |
| `0x02` | bundles | yes | yes | S: 480; M: 480 or 960. Body is 1 or 2 bundles (§6.2), each decoded and validated. |
| `0x03` | circuit cell | reject | yes | 1003 exactly; body opaque (M8) |
| `0x04` | flow data | yes | yes | 1..=cap; opaque (M4) |
| `0x05` | link control | yes | yes | 1..=cap; opaque (M3) |
| other | — | reject | reject | |

### 6.2 Bundle (HLD §8.3) — container, 480 B fixed

| Offset | Len | Field | Rules |
|---|---|---|---|
| 0 | 1 | `ver` | `0x01` |
| 1 | 1 | `class` | bits 7–5 `priority` (0 = highest … 7); bits 4–2 reserved, zero; bits 1–0 `kind`: 0 msg, 1 symbol, 2 ack, 3 control |
| 2 | 1 | `hops_left` | mutable; any value (N2); encoders default to `BUNDLE_HOPS_INITIAL` |
| 3 | 1 | `copies` | mutable; `1..=255`, 0 rejected |
| 4 | 4 | `expiry` | `u32` Unix minutes; not checked by the decoder (no clock) |
| 8 | 16 | `bundle_id` | must equal `BLAKE3(b[0..2] ‖ b[4..8] ‖ b[32..480])[0..16]` |
| 24 | 8 | `postage_nonce` | not checked by the decoder (policy depends on kind and context; `hp-crypto::postage_verify`) |
| 32 | 40 | `tags` | 5 × 8 B; unused slots random, so no check |
| 72 | 408 | `payload` | `kind = symbol`: must decode as §6.3. Others: opaque sealed envelope (M1) |

⚑ Decision: `hp-wire` depends on `blake3` directly and the bundle decoder verifies `bundle_id`. This answers the brief's "passed in or computed internally". Structural integrity belongs to parsing; postage is policy.

`Bundle::set_hops_left` and `Bundle::set_copies` change the mutable bytes without touching `bundle_id`. `Bundle::seal_id()` computes `bundle_id` on encode.

### 6.3 Symbol-bundle payload (HLD §8.3, §11) — container, 408 B

| Offset | Len | Field | Rules |
|---|---|---|---|
| 0 | 1 | `ver` | `0x01` (V2) |
| 1 | 16 | `object_id` | any |
| 17 | 4 | `symbol_index` | any `u32` |
| 21 | 320 | `symbol` | any (`PRM_SYMBOL_SMALL`) |
| 341 | 12 | `mac` | any; computed and checked by `hp-media` (M7) |
| 353 | 55 | padding | zero |

### 6.4 Invite link and QR payload (HLD §5.3) — key-carrying object

Binary payload:

| Offset | Len | Field | Rules |
|---|---|---|---|
| 0 | 1 | `suite_id` | `0x01` |
| 1 | 1 | `fmt` | `0x01` |
| 2 | 1 | `kind` | `0x01` single-use, `0x02` reusable |
| 3 | 32 | `account_id` | any |
| 35 | 32 | `invite_seed` | secret; held in a zeroizing type after decode |
| 67 | 4 | `expiry` | `u32` Unix minutes. Single-use: non-zero. Reusable: `0` = no expiry |
| 71 | 1 | `node_count` | `0..=4` |
| 72 | 18 × n | DHT nodes | each `addr (16) ‖ port (2)`; port ≠ 0; address not all-zero |
| … | 1 | `hint_count` | link: must be `0`. QR: `0..=2` |
| … | var | hints | each `type (1) ‖ len (1) ‖ value`; type `0x01` BLE service data, `len = 8`; type `0x02` LAN endpoint, `len = 18` (`addr ‖ port`, same rules as nodes); types in strictly ascending order, so each at most once and the encoding canonical (build clarification: required for the fuzz targets' decode → encode identity); other types rejected |

Sizes: link payload 73–145 B; QR payload at most 175 B. Both are under the HLD's 200 B.

⚑ Text form: `hushpeer://i/` followed by the payload in base64url without padding (RFC 4648 §5). Decoding is strict: the prefix exactly as written (lowercase); only the 64 URL-safe characters; no `=`; length ≢ 1 (mod 4); unused trailing bits must be zero (canonical encoding only). Base64url is hand-written in `hp-wire` (no dependency). The longest link is 207 characters.

⚑ The QR code carries the same URL text (with hints) in byte mode, so that a phone's camera app hands it to Hushpeer. `decode_link` rejects hints; `decode_qr` accepts them.

### 6.5 Device manifest (HLD §5.1, amended) — key-carrying object

| Offset | Len | Field | Rules |
|---|---|---|---|
| 0 | 1 | `suite_id` | `0x01` |
| 1 | 1 | `fmt` | `0x01` |
| 2 | 32 | `account_id` | |
| 34 | 1984 | `aik_pub` | hybrid verifying key, `ed (32) ‖ mldsa (1952)` |
| 2018 | 8 | `version` | `≥ 1` |
| 2026 | 1 | `device_count` | `1..=8` (`MANIFEST_MAX_DEVICES`) |
| 2027 | 3224 × d | devices | each `device_id (16) ‖ dsk_pub (1984) ‖ dik_pub (1216) ‖ added_at (8)`; strictly ascending by `device_id` (rejects duplicates and makes the encoding canonical); no `device_id` is all-zero, here or in `revoked` (2026-12-29) |
| … | 1 | `revoked_count` | `0..=32` (`MANIFEST_MAX_REVOKED`) |
| … | 16 × r | revoked | `device_id`s, strictly ascending, none all-zero; none may also appear in `devices` |
| … | 3373 | `sig_aik` | hybrid signature, label `SIG_MANIFEST`, over all preceding bytes |

Size: 8 625 B (1 device, 0 revoked) to 31 705 B (8 and 32).

⚑ `hp-wire` checks structure only. `account_id = BLAKE3(suite_id ‖ AIK_ed_pub ‖ AIK_mldsa_pub)` and the signature are checked by `hp-identity` (M1), so that every semantic check sits in one crate.

### 6.6 Prekey record (HLD §5.1, amended) — key-carrying object

| Offset | Len | Field | Rules |
|---|---|---|---|
| 0 | 1 | `suite_id` | `0x01` |
| 1 | 1 | `fmt` | `0x01` |
| 2 | 16 | `device_id` | |
| 18 | 4 | `spk_id` | any `u32` |
| 22 | 8 | `created_at` | Unix seconds |
| 30 | 1216 | `spk_pub` | X-Wing public key |
| 1246 | 3373 | `sig_dsk` | hybrid signature, label `SIG_PREKEY`, over bytes `0..1246` |

Size: 4 619 B fixed.

### 6.7 Presence record (HLD §7.2, amended) — key-carrying object

Sealed form (the BEP-44 value), 554 B:

| Offset | Len | Field | Rules |
|---|---|---|---|
| 0 | 1 | `suite_id` | `0x01` |
| 1 | 1 | `fmt` | `0x01` |
| 2 | 24 | `nonce` | fresh random per publication |
| 26 | 528 | ciphertext ‖ tag | XChaCha20-Poly1305 over the 512 B plaintext; key = `derive_key(PRESENCE_SEAL, addr_key ‖ u64_be(presence_epoch))`; AAD = bytes `0..2` |

554 B is below BEP-44's 1000 B value limit.

Plaintext, 512 B:

| Offset | Len | Field | Rules |
|---|---|---|---|
| 0 | 8 | `timestamp` | Unix seconds |
| 8 | 1 | `flags` | bit 0 `has_ipv4`, bit 1 `has_mapped_port`, bit 2 `has_onion`; bits 3–7 zero |
| 9 | 1 | `nat_class` | 0 unknown, 1 no NAT, 2 full cone, 3 address-restricted, 4 port-restricted, 5 symmetric; other values rejected. ⚑ The HLD names a "NAT behaviour class" without values; M4 may change this with a format bump. |
| 10 | 4 | `ipv4` | zero unless `has_ipv4` |
| 14 | 2 | `ipv4_port` | zero unless `has_ipv4`; non-zero if `has_ipv4` |
| 16 | 2 | `mapped_port` | zero unless `has_mapped_port`; non-zero if set |
| 18 | 1 | `ipv6_count` | `0..=3` (`PRESENCE_MAX_IPV6`) |
| 19 | 3 × 18 | IPv6 slots | `addr (16) ‖ port (2)`; used slots: port ≠ 0; unused slots all zero |
| 73 | 32 | `node_key` | X25519 public key, any bytes |
| 105 | 1 | `anchor_count` | `0..=3` (`ANCHORS` maximum) |
| 106 | 3 × 50 | anchor slots | `addr (16) ‖ port (2) ‖ relay node_key (32)`; used: port ≠ 0; unused: all zero |
| 256 | 32 | `onion` | v3 onion service public key; zero unless `has_onion` |
| 288 | 224 | padding | zero |

`hp-wire` encodes and decodes the plaintext and the sealed envelope's framing; sealing and opening are done by the caller with `hp-crypto` (M4). The test suite seals and opens a record end to end in `hp-crypto`'s tests, using the `hp-wire` encoder as a dev-dependency only, so the production dependency direction is unchanged.

### 6.8 Tag derivations

Formulas in §2.9 and §5.2. They are functions, not wire types; covered by golden vectors in `hp-crypto` (§9.1).

---

## 7. Parsers

### 7.1 `Reader` / `Writer`

- `Reader<'a>` over `&'a [u8]`: `u8()`, `u16()`, `u32()`, `u64()`, `array::<N>() -> &[u8; N]`, `bytes(n) -> &[u8]`, `zeros(n)` (consumes `n` bytes and rejects any non-zero), `remaining()`, `finish()` (rejects trailing bytes). Every method checks the remaining length first and returns `WireError::Truncated { offset }`; no indexing, `unwrap` or `expect`.
- `Writer<'a>` over `&'a mut [u8]` of exactly the encoded size: the same methods; writing past the end is an error, and `finish()` checks the buffer is exactly full. Variable-size types (`Manifest`, invite) report `encoded_len()` first.
- Allocation: a decoder allocates only after checking `count ≤ max` **and** `remaining() ≥ count × entry_size`, so no allocation exceeds the input length.

### 7.2 Errors

`WireError { kind, offset }`, `kind` one of: `Truncated`, `TrailingBytes`, `UnknownVersion`, `UnknownSuite`, `UnknownFormat`, `UnknownType`, `ReservedNonZero`, `PaddingNonZero`, `OutOfRange(Field)`, `Duplicate(Field)`, `NotSorted(Field)`, `BundleIdMismatch`, `BadPrefix`, `BadBase64`, `HintNotAllowed`, `WrongFrameSize`.

### 7.3 Rejection cases (each is one named unit test)

**All types:** input shorter than the fixed or declared size; one trailing byte; wrong `ver` / `suite_id` / `fmt` (each of 0x00, 0x02, 0xFF).

**Link frame:** wrong total size for S/M; `type` 0x00 and each unassigned value; `flags ≠ 0`; `len > cap`; non-zero byte after `len`; keep-alive with `len ≠ 0`; bundles with `len` not in the allowed set; circuit cell in an S frame; cell with `len ≠ 1003`; flow/control with `len = 0`; an embedded bundle that fails §6.2.

**Bundle:** reserved class bits set (each bit); `copies = 0`; `bundle_id` mismatch after changing any byte of the covered ranges; changes to `hops_left`, `copies`, `postage_nonce` keep the id valid (positive test); symbol kind with an invalid symbol payload.

**Symbol payload:** non-zero padding (first and last byte).

**Invite:** wrong prefix (case, missing slash, `hushpeer://g/`); characters outside the base64url alphabet; `=` padding; length ≡ 1 mod 4; non-zero trailing bits; unknown `kind`; single-use with `expiry = 0`; `node_count = 5`; node with port 0; node with all-zero address; hint in a link; `hint_count = 3`; unknown hint type; wrong hint length; repeated hint type.

**Manifest:** `version = 0`; `device_count` 0 and 9; `revoked_count` 33; devices out of order; duplicate device; revoked out of order; duplicate revoked; a device both present and revoked; truncated inside a device entry and inside the signature.

**Prekey record:** truncation at each field boundary.

**Presence plaintext:** reserved flag bits; `nat_class = 6`; IPv4 fields non-zero without `has_ipv4`; `has_ipv4` with port 0; mapped port inconsistent with its flag; `ipv6_count = 4`; used IPv6 slot with port 0; non-zero unused IPv6 slot; the same three for anchors; onion non-zero without `has_onion`; non-zero padding. **Sealed presence:** wrong length (553, 555).

---

## 8. `hp-bench`

### 8.1 Output and `--check`

`cargo run --release -p hp-bench [-- --check | --no-gate] [--quick]`. Prints a table per section with the target and the lattice backend in use. `--check` exits 1 if a gated row exceeds 3× its reference; `--no-gate` prints the T1 table without references or pass/fail (for cores the references were not measured on, e.g. the phone's cores 0–1); `--quick` skips T3 and T4.

Raw primitives are reached through `hp_crypto::bench_api` (feature `bench`, enabled only by `hp-bench`). The module and every item in it are `#[doc(hidden)]`, and nothing in it returns secret material: keys and DH outputs stay inside opaque types and are consumed with `black_box`; the HLink handshake is one function there, so its intermediate secrets never leave it.

**T1 rows** (µs per call; KEM and verification: median of 15 batches; ML-DSA sign: mean over 2000 signatures with distinct keys and randomness, as in S4): X25519 DH; ML-KEM-768 keygen / encaps / decaps; X-Wing keygen / encaps / decaps; Ed25519 sign / verify; ML-DSA-65 sign / verify; hybrid sign / verify; ChaCha20-Poly1305 seal and open of 1200 B; BLAKE3 of 480 B; full hybrid handshake, both sides (Q6). **Derived per-hop costs** printed under the table: X-Wing ciphertext bytes per hop and for 3 hops (1120 / 3360 B), against the 512 B S frame; symmetric cost per 1024 B cell per hop.

**Reference figures and gate** (Q5). Fail (exit code 1, listing the offending rows) if a gated row exceeds 3× its reference:

| Row | Reference on x86-64 (desktop) | Reference on aarch64 (phone, cpu7 portable) |
|---|---|---|
| ML-KEM-768 keygen / encaps / decaps | 9.8 / 10.3 / 10.8 µs (S4) | 11.7 / 13.5 / 15.3 µs (S4) |
| ML-DSA-65 sign / verify | 90.9 / 38.2 µs (S4) | 191.9 / 53.0 µs (S4) |
| X25519 DH | 28 µs (T1) | 26 µs (T1) |
| Ed25519 sign / verify | 11 / 21 µs (T1) | 9 / 21 µs (T1) |
| ChaCha20-Poly1305, 1200 B | 1.9 µs (T1) | 1.5 µs (T1) |
| Full handshake, both sides | 310 µs (T1) | 250 µs (T1) |
| X-Wing, ML-DSA keygen, hybrid, BLAKE3 | not gated | not gated |

The reference figures live in `hp-bench`, each with its source (S4 table or HLD T1) in a comment.

### 8.2 T3 — multi-carrier delivery (Q11)

An object of `K` pieces; carriers arrive in random order; each carries `C` pieces; count carriers until the recipient can rebuild. 10 000 trials per cell, fixed seed; prints the median carriers and bytes received / object size. Cells `(K, C)` = (512, 32) and (2048, 64).

- *Uncoded, random:* each carrier holds `C` distinct pieces drawn uniformly; done when all `K` are covered.
- *Uncoded, round-robin:* the sender deals pieces in order to carriers, so carrier `j` holds pieces `{(j·C + i) mod K : i < C}`. Carriers drawn uniformly with replacement from the `K/C` distinct assignments; done when all are covered.
- *Fountain-coded:* each carrier holds `C` distinct coded symbols; done when `K + 2` distinct symbols arrived (the RaptorQ overhead observed in T4: K to K+1, plus one for margin; not measured against real decoding in T3).

Reported next to T3's numbers; not gated.

### 8.3 T4 — RaptorQ

`raptorq` 2.0.2: encode, then decode **from repair symbols only**: 256 KiB with 480 B symbols; 1 MiB with 1152 B symbols. Prints encode and decode time (median of 15) and how many symbols decoding needed (K + overhead), over 100 random seeds. Not gated. Also prints the same for 320 B symbols (`PRM_SYMBOL_SMALL`), since that is what the design uses; T4 measured 480 B.

### 8.4 Phone run

Cross-built as in CLAUDE.md, pushed to `/data/local/tmp`, run with `taskset 80` and `taskset 3`, then deleted (checked with `ls`). Output reported next to the S4 and T1 figures.

---

## 9. Golden vectors, KATs, fuzz targets

### 9.1 Golden vectors

`hp-wire` (files in `crates/hp-wire/tests/vectors/`, one `<name>.hex` per vector: lowercase hex, 64 characters per line; inputs are fixed byte patterns, not real keys). Regenerated by `HP_WIRE_REGEN_VECTORS=1 cargo test -p hp-wire`; otherwise the tests compare encoder output with the files byte for byte and decode each file back.

| Vector | Content |
|---|---|
| `frame_s_keepalive` | S frame, type 0x01 |
| `frame_s_bundle` | S frame with `bundle_msg` |
| `frame_m_two_bundles` | M frame with `bundle_msg` and `bundle_symbol` |
| `frame_m_flow` | M frame, flow data, 100 B body |
| `frame_m_cell` | M frame, circuit cell |
| `bundle_msg` | priority 2, kind msg, copies 8, hops 7 |
| `bundle_symbol` | priority 5, kind symbol, with `symbol_payload` |
| `symbol_payload` | |
| `invite_single` | single-use, 2 IPv4-mapped + 1 IPv6 node; payload and URL text (`.txt`) |
| `invite_reusable` | reusable, no expiry, 0 nodes |
| `invite_qr` | single-use with both hints |
| `manifest_min` | 1 device, 0 revoked |
| `manifest_max` | 8 devices, 32 revoked |
| `prekey_record` | |
| `presence_plain_full` | every field used, 3 IPv6, 3 anchors, onion |
| `presence_plain_min` | only timestamp and `node_key` |
| `presence_sealed` | framing of a sealed record (fixed nonce, ciphertext pattern) |

`hp-crypto` derived values (files in `crates/hp-crypto/tests/vectors/hushpeer/`, generated the same way with `HP_CRYPTO_REGEN_VECTORS=1`, from a fixed test DRBG): tag derivations of each kind at two epochs; invite and reply tags; `derive_key` for every label in §5.2; `kdf` for `SESSION_SETUP`; a blinding factor and blinded key; a hybrid signature verified under a fixed key; a sealed presence record; a postage nonce at 16 and 22 bits for a fixed `bundle_id`.

**Test DRBG.** Tests and `hp-bench` need a deterministic `CryptoRng`. `hp-crypto` provides `TestRng` (BLAKE3 XOF over a 32 B seed) behind `#[cfg(any(test, feature = "test-rng"))]`; it is never compiled into production builds. This avoids adding `rand_chacha`.

### 9.2 Known-answer tests

Files in `crates/hp-crypto/tests/vectors/<source>/*.kat`, with one `PROVENANCE.md` giving each source's URL, revision or commit, retrieval date, SHA-256 and licence; converted per Q9 by `convert.py`. Format: records separated by a blank line, one `name = value` per line, value lowercase hex, `int:<decimal>` or `text:<utf-8>`, `#` comments. The KATs run inside the crate (`src/kat_tests.rs`) so they exercise the private backend selection.

| Primitive | Source | Subset |
|---|---|---|
| ML-KEM-768 | NIST ACVP-Server, `ML-KEM-keyGen-FIPS203`, `ML-KEM-encapDecap-FIPS203` | parameter set ML-KEM-768: keyGen, encapsulation, decapsulation (including the invalid-ciphertext cases), and the encapsulation-key check |
| ML-DSA-65 | NIST ACVP-Server, `ML-DSA-keyGen-FIPS204`, `ML-DSA-sigGen-FIPS204`, `ML-DSA-sigVer-FIPS204` | ML-DSA-65; external/pure interface through the public API; internal-interface cases through libcrux's `acvp` feature, enabled in `dev-dependencies` only |
| X-Wing | draft -11 Appendix C | 3 vectors |
| X25519 | RFC 7748 §5.2 (two vectors, 1 and 1 000 iterations; the 1 000 000 iteration case as an `#[ignore]` test) and §6.1 | |
| Ed25519 | RFC 8032 §7.1 | TEST 1, 2, 3, 1024, SHA(abc) |
| HKDF-SHA-256 | RFC 5869 Appendix A.1–A.3 | |
| ChaCha20-Poly1305 | RFC 8439 §2.8.2, Appendix A.5 | |
| XChaCha20-Poly1305 | draft-irtf-cfrg-xchacha-03 Appendix A.3.1 (not in the brief's list; added because the primitive is used) | |
| Argon2id | RFC 9106 §5.3 | |
| BLAKE3 | official `test_vectors/test_vectors.json` (BLAKE3 repository) | hash, keyed_hash, derive_key at all listed input lengths |
| BIP-39 | Trezor `python-mnemonic` `vectors.json` (MIT) | the English 24-word entries: entropy ↔ mnemonic |
| Key blinding | self-consistency and the identities of §4.3 (Q3); Tor's vectors not checked, open item for the audit | |
| Hybrid signature | §4.1 tests | |
| Shamir | properties, below | |

**Shamir tests.** (a) For `(t, n)` in {(2,2), (2,3), (3,5), (5,5), (10,20), (255,255)}: every `t`-subset (or 200 random `t`-subsets where there are more) recovers the secret. (b) Statistical: for `t = 3, n = 5`, two fixed secrets (all `0x00` and all `0xFF`, 32 bytes) and 200 000 splits each, the byte values of shares 1 and 2 (a `t−1` subset) are tallied; a chi-squared test over the 256 values must not distinguish the two secrets' distributions from uniform or from each other (p > 0.001, fixed seed, so the test is deterministic). (c) Combining a wrong share gives a value that an XChaCha20-Poly1305 open under a key derived from it rejects (the caller's check, demonstrated). (d) Rejection cases of §2.11.

### 9.3 Fuzz targets

`crates/hp-wire/fuzz/` and `crates/hp-crypto/fuzz/`, each its own cargo-fuzz project outside the workspace. Each target: decode; if decoding succeeds, encode and assert the bytes are identical (canonical encoding). Each runs 10 minutes with no crash for acceptance.

**Seeds and input size** (found in the first WSL run, where four targets never reached a valid input from an empty corpus within 10 minutes): each project has `make_seeds.py`, which fills `corpus/<target>/` from the checked-in golden vectors and KATs (valid frames, bundles, invites, manifests, prekey and presence records; X-Wing public keys; a valid hybrid signature; Trezor mnemonics; a Shamir share list). Acceptance runs use `-max_len=40000`, because a manifest is up to 31 705 bytes and libFuzzer's default limit is 4096. `hybrid_verify` checks under `SIG_PREKEY`, the label its seed signature was made with, so the success path is covered.

| Crate | Target | Input |
|---|---|---|
| hp-wire | `frame_s`, `frame_m` | 496 / 1008-byte plaintext (other lengths rejected first) |
| hp-wire | `bundle` | bytes |
| hp-wire | `symbol_payload` | bytes |
| hp-wire | `invite_payload` | bytes |
| hp-wire | `invite_link`, `invite_qr` | UTF-8 text (includes the base64url decoder) |
| hp-wire | `manifest` | bytes |
| hp-wire | `prekey_record` | bytes |
| hp-wire | `presence_plain`, `presence_sealed` | bytes |
| hp-crypto | `xwing_public_key` | 1216 B → `from_bytes`, then encapsulate with a fixed RNG |
| hp-crypto | `hybrid_verify` | bytes split into key, signature, message → `from_bytes` + `verify` must not panic |
| hp-crypto | `bip39_decode` | UTF-8 text |
| hp-crypto | `shamir_combine` | bytes interpreted as a share list |

**Where fuzzing runs (Q10).** In WSL (Linux, `x86_64-unknown-linux-gnu`), with nightly and `cargo-fuzz` installed there, as the last acceptance step. On Windows (MSVC) libFuzzer detects a crash but saves no reproducer (tried 2026-11-28: the ASan runtime `clang_rt.asan_dynamic-x86_64.dll` is not on `PATH`; with it added for one diagnostic run a planted panic was found after about 84 000 executions and no artifact was written), so Windows runs do not count.

---

## 10. Dependencies

| Crate | Version | Licence | Used by | Named in |
|---|---|---|---|---|
| `libcrux-ml-kem` | =0.0.12 (`mlkem768`; default features off) | Apache-2.0 | hp-crypto | HLD §4 |
| `libcrux-ml-dsa` | =0.0.12 (`mldsa65`; dev: `acvp`) | Apache-2.0 | hp-crypto | HLD §4 |
| `libcrux-sha3` | =0.0.12 | Apache-2.0 | hp-crypto | HLD §4 (amended) |
| `x25519-dalek` | 3.0.0 (`static_secrets`, `zeroize`) | BSD-3-Clause | hp-crypto | HLD §4 |
| `ed25519-dalek` | 3.0.0 (`hazmat`, `zeroize`) | BSD-3-Clause | hp-crypto | HLD §4 (amended) |
| `curve25519-dalek` | 5.0.0 | BSD-3-Clause | hp-crypto | HLD §4 (amended) |
| `chacha20poly1305` | 0.11.0 (default features off, `zeroize`) | Apache-2.0 OR MIT | hp-crypto | HLD §4 |
| `hkdf` | 0.13.0 | MIT OR Apache-2.0 | hp-crypto | HLD §4 |
| `sha2` | 0.11.2 | MIT OR Apache-2.0 | hp-crypto | HLD §4 |
| `blake3` | 1.8.8 | CC0-1.0 OR Apache-2.0 OR Apache-2.0 WITH LLVM-exception | hp-crypto, hp-wire | HLD §4 |
| `argon2` | 0.6.0 (default features off, `zeroize`) | MIT OR Apache-2.0 | hp-crypto | HLD §4 |
| `rand_core` | 0.10.1 | MIT OR Apache-2.0 | hp-crypto | brief |
| `subtle` | 2.6.1 | BSD-3-Clause | hp-crypto | CLAUDE.md |
| `zeroize` | 1.9.2 (`derive`) | Apache-2.0 OR MIT | hp-crypto, hp-wire | CLAUDE.md |
| `raptorq` | 2.0.2 | Apache-2.0 | hp-bench | HLD T4 |
| `libfuzzer-sys` | as generated by cargo-fuzz | MIT OR Apache-2.0 (and NCSA for libFuzzer) | fuzz crates only | implied by CLAUDE.md (cargo-fuzz) |

All resolve together (checked with `cargo check` on a scratch crate): one `rand_core` (0.10.1); the only duplicated crate is `syn` (2 and 3), build-time only. Transitive crates are all MIT, Apache-2.0, BSD-3-Clause, CC0 or Unicode-3.0 licensed; the full list will be in the M0 report.

---

## 11. `consts.rs`

Every §17 constant, same names. A name with `/` in §17 becomes one constant per part, with the suffix shown in §17 (`SPRAY_COPIES`, `SPRAY_COPIES_PRIORITY`; `HEARD_BITS`, `HEARD_BITS_S`; …); a range becomes `_MIN` / `_MAX` (`ANCHORS_MIN`, `ANCHORS_MAX`); a value with two variants gets one constant each (`NODE_KEY_ROTATION_RADIO`, `NODE_KEY_ROTATION_INTERNET`; `MAILBOX_TOTAL_CAP_PHONE`, `MAILBOX_TOTAL_CAP_DESKTOP`, `MAILBOX_TOTAL_CAP_FREE_DISK_PERCENT`). Types: durations `core::time::Duration`; sizes `u64` bytes (binary units, Q7); counts `u32` or `u8` as fits; rates `u64` bits per second; ratios as `(numerator, denominator)` integer pairs, no floats (`PRM_REDUNDANCY_L1 = (1, 1)`, `PRM_REDUNDANCY_L2 = (3, 10)`, `JITTER_TIMESCALE_MAX = (12, 100)`). Each has a doc comment citing its HLD section. A second section of `consts.rs`, headed "Layout", holds the per-type sizes of §6 (`FRAME_S_CAP = 491`, `MANIFEST_DEVICE_ENTRY_LEN = 3224`, …) and the container versions (`BUNDLE_VER = 1`, …). A test checks the layout sums (e.g. `5 + FRAME_S_CAP + 16 == FRAME_S`).

---

## 12. Acceptance (brief step 3) — what will be run and reported

1. `cargo test --workspace --exclude gpui-kit-material-color --exclude gpui-kit-material --exclude gpui-pre-mobile` (includes `hushpeer-core`; the vendored crates' own tests do not compile, a pre-existing problem outside M0) and `cargo clippy -p <each hp-* crate> --all-targets --all-features -- -D warnings` (owner's scoping after the M0 report; `hushpeer-core` and `vendor/` have pre-existing lint findings and are not touched).
2. The KATs of §9.2 and the golden vectors of §9.1, each listed with pass/fail.
3. Every rejection case of §7.3.
4. Fuzzing: each target of §9.3 for 10 minutes in WSL.
7. `cargo test --workspace` for `x86_64-unknown-linux-gnu` in WSL.
5. `cargo run --release -p hp-bench -- --check` on the desktop; the same binary on the phone, both core sets; tables reported next to S4 and T1.
6. `cargo check` for the two Apple targets: blocked by `blake3`'s build script (§1); recorded as an open item.
