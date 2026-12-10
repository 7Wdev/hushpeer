# hp-hqc: constant-time review (M4c acceptance A5, the `hp-hqc` part)

**Scope.** `hp-hqc` as of the commit that adds this note. Compiled code: rustc 1.100.0, release
profile, targets `x86_64-pc-windows-msvc` (desktop) and `aarch64-linux-android` (the phones).
`slh-dsa`'s signing, the other half of A5, is not covered here.

**Secrets.** `seed_kem` and everything derived from it: `seed_pke`, `sigma`, the vectors `x` and
`y`; in encapsulation `m`, `θ` and the vectors `r1`, `r2`, `e`; in decapsulation `m'`, `θ'` and
the re-encryption; the shared secret and the rejection key.

**Method.**
1. A source review of every function that touches a secret, redone on this crate. It builds on
   the S7 reviews (`docs/spikes/pq-diversity.md` §8.1 and §8.5).
2. A listing of the conditional branches in the compiled code of the four functions that handle
   secret positions or the multiply: `write_support`, `sample_fixed_wt_rej`, `sample_fixed_wt_mod`
   and `base_mul_acc`. It is made by `ct_asm_check.py`, which keeps them out of line with
   `--cfg hp_hqc_ct_asm`. Each branch was traced to what sets its condition.

It is not a formal analysis, and there was no microarchitectural measurement.

## Findings

| # | Where | What | Verdict |
|---|---|---|---|
| 1 | `sampling.rs` `sample_fixed_wt_rej` (`x`, `y`; runs in key generation **and in every decapsulation**) | The S7 port wrote the support list at the secret count `i` by a masked scan, branch-free in the source. **The compiled code was not.** On both targets the compiler branched on the accept bit and skipped the scan for a rejected candidate. On x86 it also compiled the scan's last three slots into `cmp $64/$65/$66, i; jne`. These branches show *which* draws were rejected. A rejection is a draw at or above the threshold (about 0.03%) or a draw equal to an accepted position, so the pattern says nothing about the positions' values. It is the same class as residual R1. | **Fixed.** An accepted candidate is now shifted in at slot 0 under a mask that `black_box` hides from the optimiser, so neither `i` nor the accept bit reaches an address or a branch. The set of positions is unchanged: the 100 KATs pass. Cost: within noise (5 alternating pairs, release, desktop). |
| 2 | `sampling.rs` `sample_fixed_wt_mod` (`r1`, `r2`, `e`; encapsulation and the re-encryption in decapsulation) | The duplicate replacement is a mask. Today it compiles to `cmov`/`csel`; nothing stopped a branch. | **Hardened:** the mask goes through `black_box`. |
| 3 | `sampling.rs` `write_support` | Scans every word for every position. Compiled: `cmovne` (x86) and `csel` (aarch64); the bit is set by a shift by the position's low bits (`shl %cl` and `lsl`, constant-time on both). Addresses: the public word index and the support slot. | Constant-time. |
| 4 | `poly.rs` `acc_bgtz::base_mul_acc` | Indexes a table of 8 multiples of `a` with 3-bit windows of `b`, so `b` must be public. At all four call sites (`y·h`, `r2·h`, `r2·s`, `y·u`) the secret is the first operand of `vect_mul`, and so `a`. Commented at each site; pinned by the test `vect_mul_secret_operand_first`. Compiled: no branch but the slice-length checks. The software multiply is the only one, on every target. | Constant-time, by convention, which is pinned. |
| 5 | `reed_solomon.rs`, `reed_muller.rs`, `code.rs`, `gf256.rs` (decoding `m'`) | Unchanged from the S7 port (§8.5): `gf_mul` is bitwise; the tables are indexed by public values only; Berlekamp-Massey has fixed bounds and masks; the error positions, the batched inverse and the Reed-Muller maximum are masks. | Constant-time in the source. Not in the compiled-code listing: residual R3. |
| 6 | `kem.rs` `decaps` | The FO comparison is `subtle`'s `ct_eq` over two ciphertexts of public, equal length. The shared secret is chosen byte by byte with `conditional_select`. Intermediates are wiped. | Constant-time. |
| 7 | `shake.rs` | SHA3-256/512 and SHAKE256 by `libcrux-sha3` (portable Keccak-f: no data-dependent branch or table). The concatenation buffers have public lengths and are wiped. | Constant-time. |

The branches left in the four functions (rustc 1.100.0, both targets):

- `write_support`: the word loop (277) and the support loop.
- `sample_fixed_wt_mod`: the sampling loop (76), the duplicate loops (fixed bounds).
- `sample_fixed_wt_rej`:
  - the two slot loops (67 slots);
  - the iteration cap (1 135);
  - the exit when the count reaches the weight (R1).
- `base_mul_acc`: the bounds checks on the output slice's length.

## Residuals (for the audit list)

- **R1.** The rejection sampler's iteration count is the weight plus the number of rejections, as in the reference. It is a per-key constant: decapsulation repeats it. It shows the number of rejections, not the positions.
- **R2.** `black_box` and the masks are best effort: a compiler may turn a mask into a branch, as rustc did in finding 1. CI guards it (`.github/workflows/hp-hqc-ct.yml`): `ct_asm_check.py --check` compares the compiled branches with the reviewed list `ct_asm_allow.txt`, on every change to the crate, `Cargo.lock` or `Cargo.toml`, and every week on the newest stable rustc. Any difference fails it until someone reviews it. Tested: with finding 1's `black_box` removed, it fails on both targets (a new branch on the accept bit).
- **R3.** The decoders (finding 5) were reviewed in the source, not in the compiled code.
- **R4.** No microarchitectural measurement. The dudect tests time whole operations and cannot see address leaks (S7 §8.1, finding 8).
- **R5.** Wiping is best effort: stack copies made by the compiler are not wiped.

`hp-hqc` stays on the external audit list, with the X-Wing + HQC combiner (M4c spec).

## Re-running

```
python -I crates/hp-hqc/ct_asm_check.py [TARGET ...]            # the listing, for a review
python -I crates/hp-hqc/ct_asm_check.py --check [TARGET ...]    # CI: compare with the list
python -I crates/hp-hqc/ct_asm_check.py --update [TARGET ...]   # rewrite the list's lines
```

The listing prints, for each conditional branch in the four functions, the instruction that set
its condition. The default targets are the two above. When `--check` fails (a new toolchain, or a
change to the code): run the listing, trace every new branch to what sets its condition, run
`--update`, and replace each `# REVIEW` mark in `ct_asm_allow.txt` with the reason the branch is
on a public value. A branch on a secret value is a finding: fix the code, not the list.
