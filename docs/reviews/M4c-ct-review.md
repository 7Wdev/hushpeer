# M4c constant-time review (acceptance A5)

M4c spec §5.2 and §6 (A5): a constant-time review of `hp-hqc`'s sampler and multiply call sites, and of `slh-dsa`'s signing. Every item found is fixed or put on the audit list.

- **`hp-hqc`:** the stand-in's section, below, to be written with the crate (brief, step 1).
- **`slh-dsa`:** the implementor's section, 2026-12-10.

---

## `hp-hqc` (stand-in)

*To be written with the crate.*

---

## `slh-dsa` =0.2.0-rc.5, SHA2-128s signing (implementor, 2026-12-10)

**Scope.**
- The signing path as `hp-crypto` calls it: `SigningKey::slh_keygen_internal`, then `try_sign_with_context(M', label, Some(addrnd))`.
  - `raw_slh_sign_internal`, `prf_msg`, `h_msg`, `fors_sign`/`fors_node`/`fors_sk_gen`, `ht_sign`, `xmss_sign`/`xmss_node`, `wots_sign`/`wots_pk_gen`/`wots_chain`, and the SHA-2 hash suite (`hashes/sha2.rs`).
- Read from the crate source as published (`~/.cargo/registry/src/*/slh-dsa-0.2.0-rc.5/src/`).
- Verification is out of scope: every input to it is public.

**The secrets** are `SK.seed` and `SK.prf` (16 B each), and every value derived from them before it is published in the signature: the WOTS+ chain heads, the FORS leaf secrets, and the inner tree nodes.

### Verdict: no timing dependency on a secret

1. **Every branch and every index is public.**
   - The FORS leaf indices are cut from `md`, the message digest `H_msg(R, PK.seed, PK.root, M')`. `R` is in the signature, so they are public.
   - `idx_tree` and `idx_leaf` are cut from the same digest.
   - The WOTS+ chain lengths come from the message signed at that layer: the FORS public key at the bottom, then each XMSS root. All of these can be recomputed from the signature, so they are public.
   - The recursion of `fors_node` and `xmss_node` follows only those indices and fixed heights.
   - The number of hash calls varies only with the WOTS+ chain lengths, which are public.
2. **Secrets pass only through SHA-256.**
   - `PRF(PK.seed, SK.seed, ADRS)` is one SHA-256 over a cached prefix.
   - `PRF_msg(SK.prf, addrnd, M')` is HMAC-SHA-256.
   - `F`, `H` and `T` hash secret chain values and tree nodes.
   - The `sha2` crate's SHA-256 (software, and SHA-NI on x86-64) has no secret-dependent branch or table lookup, and `hmac` adds none.
3. **Hedged signing**: 16 B `addrnd` from the injected RNG (M4c spec §3.5). This resists the fault and side-channel attacks on the deterministic variant. Verification does not depend on it.

### Hygiene findings (on the audit list; not fixable without patching the crate)

| # | Finding | Effect in Hushpeer | Disposition |
|---|---|---|---|
| H1 | The secret intermediates are plain `hybrid_array::Array` values, dropped without being wiped: the WOTS+ chain heads (`wots_sign`'s `sk`, `wots_chain`'s `tmp`), the FORS leaf secrets inside `fors_node`, and `prf_msg`'s HMAC state. | Secret material stays on the stack or heap after signing until it is overwritten. Signing runs only when a device is added or revoked (S7 §9.5). | **Audit list.** The same class of gap as libcrux's key types (M1a spec §0.2), which `hp-crypto` wipes where it holds them; these temporaries are internal to the crate. |
| H2 | `SkSeed` and `SkPrf` derive `Debug` (printing the bytes) and `Clone`; `SigningKey` derives both too, and its `PartialEq` compares the seeds with `==` (not constant-time). | Unreachable: `hp-crypto`'s `AikSigningKey` is neither `Clone` nor `Debug` (its `Debug` prints `<redacted>`) and never compares keys. | Wrapped; on the audit list. |
| H3 | `SigningKey::to_bytes` copies both seeds into an array that is not wiped. | `hp-crypto` never calls it. The keys are re-derived from `root_seed` (M4c spec §2.3), never stored as SLH-DSA encodings. | Not used; on the audit list. |
| H4 | The seeds are wiped on drop only with the crate's `zeroize` feature. | Enabled in the workspace (`Cargo.toml`, `slh-dsa` `features = ["zeroize"]`). | Fixed by configuration. |
| H5 | Two `unwrap`s on the signing path: `opt_rand` must be `N` (16) bytes, and `Hmac::new_from_slice` (which accepts any key length). | `hp-crypto` always passes 16 B `addrnd`, so neither can panic. | None needed. |

### Checked by test

- **The ACVP vectors for SHA2-128s** (`crates/hp-crypto/tests/vectors/acvp/slhdsa128s-*.kat`, provenance in `PROVENANCE.md`) pass:
  - 10 key generations;
  - 28 signatures: external "pure" and internal, deterministic and hedged, 14 each;
  - 28 verifications, rejections included.
- The triple-signature tests of S7 §9.5 (`hp-crypto` `sig.rs`, `aik_tests`).
