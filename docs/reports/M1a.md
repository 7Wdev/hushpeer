# M1a build report — `hp-platform`, `hp-store`, `hp-identity` (interim, part of M1)

Date: 2026-11-29. Spec: `docs/spec/M1a-store-and-identity.md` (approved with C1–C6, applied). This is an interim report for the M1a half of milestone M1. The full M1 report (`docs/reports/M1.md`) comes after `hp-session`.

## Failures and findings first

1. **Fuzzing found a bug in display-name normalisation.** `normalize_name` was not idempotent: deleting a control character between two combining marks can leave them in an order that a second NFKC pass reorders.
   - Crash input: `crash-7de3cb637ef5c4af208e42f15dac6b99a55878a2`; it is now a unit test.
   - Fix: the pass is repeated until stable, at most 8 passes (M1a §9.1 step 7).
   - Re-run for 10 minutes after the fix: 3 201 952 runs, no crash.
2. **HLD §5.3's work cost is about 3× too high.** It says request work at `w = 5` takes "about 3 s on a phone"; measured, it takes **0.93 s on core 7** (31 ms per Argon2id evaluation) and 1.69 s on cores 0–1. Reported, not tuned.
3. **Case differences are not caught.** UTS #39 skeletons do not fold case, so `paypal` and `PayPal` are not labelled as the same name. The spec example was corrected to `PayPal` / `PayPaI`.
4. **Requests could not be tested end to end.** Session setup is M1b, so the invite and request tests use a stub `SetupOpener` (format in `crates/hp-identity/tests/common/mod.rs`) in place of the real setup decryption. They check identity's half: postage, lanes, tokens, the C1 and C2 attacks, provisional contacts, the flood detector and revocation. The real setup comes in with `hp-session`.
5. **The 10 000 junk requests carry no solved work.** Minting real work for that many would take hours. They have valid 12-bit postage and fail at step 4, which is what cheap junk does. Eviction order is tested with real-work requests on a lane whose stored sizes were inflated to the 25 MiB budget.
6. **Phone core 7, ML-KEM rows:** 1.17–1.19× of S4, against 1.00–1.10× in the M0 report, with NEON now off for the whole build. ML-KEM was already portable-only on ARM in M0, so this is probably run-to-run variation. The gate (3×) passes.
7. **One cores 0–1 row is noisy:** a single Argon2id evaluation measured 218 ms (median of 9), against about 61 ms per evaluation in the mint row of the same run. It is probably frequency ramp-up on the first calls; reported as measured.

## What was built

| Item | Where |
|---|---|
| libcrux temporaries wiped after `decapsulate` / `sign`, with tests | `crates/hp-crypto/src/xwing.rs`, `sig.rs` |
| aarch64 build guard (`LIBCRUX_DISABLE_SIMD128` must be `1`) | `crates/hp-crypto/build.rs` |
| `.cargo/config.toml`: `LIBCRUX_DISABLE_SIMD128 = "1"`, `LIBSQLITE3_FLAGS = "-DSQLCIPHER_OMIT_DEFAULT_LOGGING -DSQLITE_SECURE_DELETE"` | repository root |
| New labels (`STORE_*`, `REQUEST_PUZZLE`); `Ed25519PublicKey::from_seed`; `public_word` | `hp-crypto` |
| M1a wire types: `InviteBundle`, `InviteBundleSealed`, `ContactRequest`, `RequestBody`, `AddressKeySet`, `VaultBlob`, `VaultFile`; ten §17 constants and the layout sizes | `crates/hp-wire/src/identity.rs`, `consts.rs` |
| `KeyVault`, `UserAuth`, `InMemoryVault`, `PassphraseVault` | `crates/hp-platform` |
| SQLCipher store: pragmas with read-back, migrations (schema generated from the spec), sealed columns, temporary-directory creation, checkpoints, relay store with quotas, NASM build guard | `crates/hp-store` |
| Identity: derivations, account create/restore/load, manifests, prekeys, invites, requests, lanes, tokens, access word, work puzzle, flood detector, provisional contacts, blocking and rotation, names, safety code | `crates/hp-identity` |
| M1a benchmarks (`--m1a-only`, `--dir`) | `crates/hp-bench/src/m1a.rs` |
| Fuzz targets: 7 in `crates/hp-wire/fuzz`, 2 in `crates/hp-identity/fuzz`, each with `make_seeds.py` | |

Golden vectors:

- `crates/hp-wire/tests/vectors/`: `invite_bundle_*`, `invite_bundle_sealed`, `contact_request_*`, `request_body_*`, `address_key_set_*`, `vault_blob`, `vault_file`.
- `crates/hp-identity/tests/vectors/identity.kat`: the three BIP-39 test seeds' derivations, safety codes, invite derivations, token, access MAC, puzzle.

## Tests

### Windows

`cargo test --workspace --exclude gpui-kit-material-color --exclude gpui-kit-material --exclude gpui-pre-mobile`: all pass.

| Crate | Suite | Result |
|---|---|---|
| hp-crypto | lib | 20 passed, 1 ignored |
| hp-crypto | properties | 16 passed |
| hp-identity | lib | 13 passed (after the names fix) |
| hp-identity | `identity` | 15 passed, 16.66 s |
| hp-identity | `vectors` | 1 passed |
| hp-platform | lib | 2 passed |
| hp-store | lib | 5 passed |
| hp-store | `store` | 8 passed, 12.15 s |
| hp-wire | lib | 7 passed |
| hp-wire | `identity_wire` | 8 passed |
| hp-wire | `wire` | 15 passed |
| hushpeer-core | lib | 5 passed |

### Linux (WSL Ubuntu 26.04, kernel 6.18.58.1)

`cargo test -p hp-wire -p hp-crypto -p hp-bench -p hp-platform -p hp-store -p hp-identity -p hushpeer-core`: the same suites and counts, all pass (`identity` 28.17 s, `store` 11.35 s). That was before the names fix, so the hp-identity lib suite had 12 tests.

### Acceptance items (brief) covered in M1a

| Item | Test | Result |
|---|---|---|
| 4, phrase restore | `phrase_restore_gives_the_same_account` (full restore on a fresh store; 100 random seeds) | pass |
| 4, manifest rejections (forged signature, wrong `account_id`, lower version, 9th device, 33rd revocation) and revived device | `manifest_rules` | pass |
| 4, prekey rotation and grace over simulated time | `prekey_rotation_and_grace_over_simulated_time` | pass |
| 5, single-use first wins; reusable confirmation; revocation | `single_use_*`, `reusable_requests_need_confirmation_and_revocation_ends_them` | pass (stub setup) |
| 5, reply tags not visible to other requesters | inside the reusable test: no reply tag in any file | pass |
| 6, mutual contact and access word → *Known* | `mutual_contact_and_access_word_reach_known` | pass |
| 6, stranger cannot match (10 000 token sets, 500 contacts) | `lanes::tests::strangers_never_match` | pass |
| 6, 10 000 junk requests never displace *Known*; eviction order | `junk_never_displaces_known_*`, `others_eviction_order_*` | pass |
| 6, flood detection enters at 21 and leaves after 72 quiet hours; busy link at 5× | `flood_enters_protected_mode_*`, `lanes::tests::flood_*`, `busy_link_*` | pass |
| C1, false claim dropped at the manifest; provisional expiry | `a_false_claim_is_dropped_at_the_manifest_check`, `provisional_contacts_expire` | pass |
| C2, attacker claiming a victim's id cannot replace its request | in `others_eviction_order_*` | pass |
| 7, names: NFKC, stripping, skeleton label | `names::tests::*`, `same_name_label` | pass |
| 8, blocking: rotation, one notice per remaining contact, one rotation per hour, *Blocked* lane | `blocking_rotates_keys_once_per_hour_and_drops_requests`, `aks::tests::*` | pass. "Dropped after decryption, before storage" is M1b's receive path. |
| 9, wrong key; plaintext scan; secure delete with control run; relay quota | `hp-store` tests, `no_identity_plaintext_in_files` | pass |
| SQLCipher writes nothing on a wrong key | `wrong_key_writes_no_log` (child process) | pass on Windows and Linux; logcat not checked |
| `LIBSQLITE3_FLAGS` reached the C build | `compile_options_and_pragmas` (`SECURE_DELETE` listed) | pass |

The relay quota property ran 100 000 puts over 50 buckets under a 2 MiB cap:

```
relay puts 100000: stored 23509, rejected 76491, evicted 16512; charged 2096989 B of cap 2097152; file 2478080 B
```

The file is 2.36 MiB after `VACUUM`, within cap + 1 MiB.

### Clippy

`cargo clippy -p hp-wire -p hp-crypto -p hp-bench -p hp-platform -p hp-store -p hp-identity --all-targets --all-features -- -D warnings`: exit 0. The only remaining warning is cargo's "unused workspace dependency `hmac`": it is used by `hp-session` in M1b.

## Fuzzing (WSL, seeded, `-max_total_time=600 -max_len=40000`, all in parallel)

| Target | Runs | Result |
|---|---|---|
| invite_bundle | 92 460 484 | exit 0, no crash |
| invite_bundle_sealed | 260 968 589 | exit 0 |
| contact_request | 186 883 510 | exit 0 |
| request_body | 156 059 378 | exit 0 |
| address_key_set | 134 920 221 | exit 0 |
| vault_blob | 322 047 405 | exit 0 |
| vault_file | 289 154 567 | exit 0 |
| accept_manifest | 25 835 604 | exit 0 |
| normalize_name | — | **crash** (finding 1), then fixed |
| normalize_name, re-run after the fix (crash input in the corpus) | 3 201 952 | exit 0, no crash, 601 s |

## Benchmarks (lower is better for every row; not gated)

| Row | Desktop (Ryzen 9800X3D, Windows, NVMe) | Phone core 7 | Phone cores 0–1 | HLD |
|---|---|---|---|---|
| Argon2id RequestWork evaluation (one verify) | 21.8 ms | 31.0 ms | 218.2 ms (noisy, finding 7) | — |
| Request work mint, `w = 5` (mean of 20; 27.8 evaluations each) | 0.60 s | **0.93 s** | 1.69 s | about 3 s on a phone |
| PassphraseVault unwrap (Argon2id 64 MiB, t=3, p=4) | 54.6 ms | 78.5 ms | 142.5 ms | — |
| `Store::open`, in-memory vault | 2.66 ms | 0.80 ms | 1.26 ms | — |
| Sealed column write, one `FULL` transaction | 931 µs | 88.4 µs | 103.4 µs | — |
| Same, `cipher_memory_security` off | 926 µs (+0.5 %) | 88.1 µs (+0.3 %) | 108.0 µs (−4.2 %) | rule: report if > 20 % |
| Sealed column read | 3.8 µs | 2.8 µs | 4.7 µs | — |
| Relay put with one eviction | 100.3 µs | 83.1 µs | 131.5 µs | — |

Phone run: Galaxy S25 Ultra, Android 17, `hp-bench --check --quick` pinned to core 7, then `--m1a-only` on cores 0–1. The T1 gate passed on core 7: "check: all gated rows within 3× of their reference". The binary has 0 `libcrux…::neon` symbols and 25 `libcrux…::portable` ones. Files pushed to `/data/local/tmp` were removed afterwards.

## Dependencies added

| Crate | Version | Licence |
|---|---|---|
| rusqlite | =0.43.0, `bundled-sqlcipher-vendored-openssl` | MIT |
| libsqlite3-sys | 0.40.0 | MIT |
| sqlcipher-src | 420.0.0 (SQLCipher 4.20.0 community, BSD-style; SQLite 3.54.1, public domain) | — |
| openssl-sys | 0.9.118 | MIT |
| openssl-src | 300.6.1+3.6.3 (OpenSSL 3.6.3, Apache-2.0) | MIT/Apache-2.0 |
| unicode-normalization | 0.1.26 | MIT OR Apache-2.0 |
| unicode-security | 0.1.3 | MIT OR Apache-2.0 |
| hmac | 0.13.0 (workspace only, used in M1b) | MIT OR Apache-2.0 |
