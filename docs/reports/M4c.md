# M4c report: the crypto change (suite `0x02`: XWH, HQC-1, the AIK triple signature)

**DRAFT (stand-in, 2026-12-11).** Steps 1–8 are on `main`. A1–A5 and A8 are done; A6 and A7 are pending (Cloud helper). This draft is completed when they are in. Orch and the owner then confirm the decisions under "Decisions to confirm".

- Spec: `docs/spec/M4c-crypto.md` (approved by the owner; Q1–Q4 answered). Brief: `docs/briefs/M4c-crypto.md`.
- Who did what: steps 1, 3, 4, 5 and 7, the `hp-hqc` hookup and A8 by the stand-in. Step 2, step 6 and the SLH-DSA half of A5 by orch's implementor. A3 (second gate), A4, A6 and A7 by the owner's Cloud helper agent on Linux (issue #1).

## Failures, misses, gaps and NOT MEASURED first

### Pending (this draft)

1. **A6**, first contact at suite `0x02` against `0x01`, both trees on the same Linux machine (Cloud helper).
2. **A7**, the flood at the new request size and the 232 KiB quota (Cloud helper).

### Not measured

1. **No real-network run at suite `0x02`.** The friend test's accounts are suite `0x01`. `hp-store` migration 7 refuses them (owner Q1), so they must be deleted and created again before any real run.
2. **SLH-DSA signing on an old SoC without the ARMv8 SHA-2 instructions** is not measured, because there is no such phone here. The estimate is up to about 6 s (HANDOFF, 2026-12-10). It is paid at account creation, device add and device revoke, not per message.
3. **No microarchitectural measurement of `hp-hqc`** (A5 residual R4). The review reads the source and lists the compiled branches; it does not time cache or address effects.

### Costs that come with suite `0x02`

| Item | Suite `0x01` | Suite `0x02` | Note |
|---|---|---|---|
| Setup message, contact | 2 751 B | 7 184 B | 2.6× |
| Setup message, invite | 4 847 B | 9 280 B | 1.9× |
| Session setup, initiator / responder (desktop) | 230 / 259 µs | 553 / 1 077 µs | not the same machine: `0x01` from M1's desktop, `0x02` from this PC (A8) |
| Session setup, initiator / responder (phone, little cores) | — | 3 884 / 7 515 µs | the slowest case measured (A8) |
| AIK sign (account, device add or revoke) | — | 101 ms (PC), 149 / 280 ms (phone, prime / little cores) | the SLH-DSA part dominates |

### Decisions to confirm (orch, owner)

1. **`INVITE_BUNDLE_MAX` = 7 200 B** (8 × 900, the D7 item count). This is the stand-in's choice and is marked provisional in the spec.
2. **Migration 7** refuses a v6 store that holds a suite-`0x01` account. Accounts must be created again (owner Q1).
3. **A2's "crossing at least two rekey epochs".** The M1 exchange test (3 channel steps per send) reaches only Braid epoch 3–4, because its queue grows for the whole run. It is kept as it was. A second test at 8 channel steps per send reaches epoch 152–188 on every device pair, and that test is how A2 is met.
4. **`hp-api`'s `a_carried_bundle_survives_the_relays_restart`** now waits 10 s instead of 2 s; no assertion changed.
   - "Carried" is set when A hands the bundle to the link, not when B has it.
   - At suite `0x02` sizes, A sends B 86 own bundles for C first. B takes 64 at once, then 8 a second (`TOKEN_BURST`, `TOKEN_RATE_M`).
   - So the message reached B about 3 s after the link opened, and B stopped without it.
5. **For orch (`hp-route`, not changed in M4c):** a new message waits behind older setup copies on a carrier link. This is item 4 seen from the router. The §17 constants were not touched.

## What was built

| Step | Work | Commits |
|---|---|---|
| 1 | `hp-hqc`: HQC-1 (v5.1.0), the safe multiply, the constant-time sampler; all 100 official KATs | `f5efe76`, `e9a5560` |
| 2 | `hp-crypto`: XWH, SLH-DSA-SHA2-128s, the AIK triple signature, `KDF_OK_HQC`, the labels and sizes; the HQC seam calls `hp-hqc` | `b38c171` |
| 3 | `hp-wire`: suite `0x02` on every object (`0x01` refused), the S7 §9 layouts, `HQC_REKEY_EPOCHS`, `INVITE_TAG_QUOTA` 232 KiB, golden vectors | `fd875dc` |
| 4 | `hp-identity`, `hp-store`: the AIK, `account_id = BLAKE3(0x02 ‖ aik_pub)`, XWH prekeys, migration 7 | `2a9e904` |
| 5 | `hp-session`: setup with XWH (S7 §9.3), the Braid HQC rekey (§9.4), `SessionState` `0x02` | `18371a8` |
| 6 | Python reference: XWH, setup, the rekey, ML-DSA-65, SLH-DSA, the AIK; 23 scripts at suite `0x02` (3 new) | `1d4a24c`, `ff307f9` |
| 7 | `hp-node`, `hp-net`, `hp-netsim`, `hp-bench`, `hp-sim`, `hp-api`: sizes and counts | `17a7ab9`, `b85db11` |
| A4 | fuzz targets for `hp-hqc` (`decaps`, `kem_roundtrip`) and XWH (Cloud helper) | `5aa2954`, `f46b9cf`, `3ef3052`, `a3b4674` |
| 8 | `hp-bench`: XWH, HQC-1 and AIK rows; the desktop and phone runs | this commit |

## Acceptance (spec §6)

### A1: vectors

Pass, in the gate below:
- HQC v5.1.0 official KATs, level 1, 100 records (`crates/hp-hqc/tests/kat.rs`).
- XWH: `xwh_equals_the_python_reference` checks every XWH vector of `reference/vectors/m4c.kat`. These are the key, ciphertext and secret, the three tamper cases (`ct_xw`, `ct_hqc`, `pk_hqc`), and the padding-bit key.
- SLH-DSA-SHA2-128s ACVP: 10 keygen, 28 siggen, 28 sigver.
- The triple-signature tests of S7 §9.5, including a substituted SLH-DSA part.

### A2: M1's acceptance at suite `0x02`

Pass, with item 3 above to confirm:
- 10 000 messages between two accounts of two devices each, with loss, reordering and duplication, reach Braid epoch 152–188 on every device pair.
- Forward secrecy and post-compromise security, with the snapshot taken inside rekey epochs 30 and 60.
- Rust equals Python on all 23 scripts; `transcripts.sha256` is the agreed one.
- Phrase restore gives the same `account_id` (`phrase_restore_gives_the_same_account`); restore was also checked at every step across epochs 30 and 60.

### A3: every earlier milestone's tests

**Windows (stand-in, release, on the pushed tree):**
- clippy `-D warnings` on all 17 `hp-*` crates, all targets;
- 379 tests passed, 0 failed, 17 ignored;
- the crash test at stride 10 in the gate, and at stride 1 on its own (1 301 s);
- `hp-netsim` single-threaded: acceptance 8 passed (604 s), app 10 passed (479 s).

**Linux (Cloud helper, `a8566c2`, run alone on the machine):** green, with the same counts.
- Linux x86-64, 4 cores, rustc 1.100.1, clippy 0.1.100. The same commands as on Windows:
  - `cargo clippy -p <crate> --all-targets --all-features -- -D warnings` over the 17 `hp-*` crates;
  - `HP_CRASH_STRIDE=10 cargo test --release -p <crate> --no-fail-fast` per crate;
  - `cargo test --release -p hp-netsim --no-fail-fast -- --test-threads 1`.
- clippy clean; 379 passed, 0 failed, 17 ignored.
- `hp-netsim` single-threaded: acceptance 8 passed, 1 ignored (the flood, A7), in 674 s; app 10 passed, 8 ignored, in 533 s; every other test file passed.
- `hp-api`'s `a_carried_bundle_survives_the_relays_restart` passed with the 10 s wait.
- `hp-mint-gpu`: its 3 tests passed in a container without a GPU device. Which adapter they ran on was not checked.
- Older toolchains: rustc 1.97's clippy flags `needless_range_loop` three times in `hp-hqc/src/reed_solomon.rs`; 1.100 does not. The workspace pins no toolchain and declares no `rust-version`, and that code is under the A5 review, so it was not changed.

### A4: fuzz, 10 minutes per target, Linux

**Pass: no crash, no leak report, no panic in any target** (Cloud helper, `a8566c2`).

**Method**, repeatable:
- Linux x86-64, 4 cores, rustc nightly (2026-12-10), `cargo fuzz` 0.13.2, AddressSanitizer on, four targets side by side.
- `cargo +nightly fuzz run -O <target> <corpus> -- -max_total_time=600 -max_len=65536`.
- **Round 2** (16 targets; it counts where a target ran twice):
  - each corpus is seeded with the matching golden vectors from `crates/hp-wire/tests/vectors/`, matched by prefix: `frame_m_*` for `frame_m`, `manifest_*` for `manifest` and `accept_manifest`, `setup_*` for `setup_message`, `invite_*.txt` for `invite_link`;
  - plus what round 1 kept.
- **Round 1** (the other 17): empty corpus, libFuzzer's default `-max_len` of 4 096 B. That limit does not bind for these targets: their objects are smaller and their coverage was already high.
- **Why round 2 was needed.** In round 1 the suite-`0x02` objects were larger than 4 096 B: manifest 16 513 / 39 593 B, setup 7 184 / 9 280 B, invite bundle 7 143 / 7 185 B sealed, prekey record 6 860 B. Their decoders only saw inputs that fail the length check.
- **Earlier runs that stand.** `hp-hqc` `decaps` and `kem_roundtrip` ran on `b38c171`: 46 673 and 33 822 runs in 601 s, no crash. `crates/hp-hqc/src` has not changed since.

| Crate | Target | Round | Runs in 601 s | Edges (round 1 → used) | Result |
|---|---|---|---|---|---|
| `hp-wire` | `contact_request` | 2 | 166 267 689 | 190 → 190 | no crash |
| `hp-wire` | `envelope` | 2 | 174 616 397 | 130 → 130 | no crash |
| `hp-wire` | `frame_m` | 2 | 101 729 926 | 25 → 383 | no crash |
| `hp-wire` | `frame_s` | 2 | 138 288 129 | 80 → 353 | no crash |
| `hp-wire` | `invite_bundle` | 2 | 47 994 115 | 52 → 331 | no crash |
| `hp-wire` | `invite_bundle_sealed` | 2 | 142 783 539 | 39 → 47 | no crash |
| `hp-wire` | `invite_link` | 2 | 125 981 783 | 99 → 344 | no crash |
| `hp-wire` | `manifest` | 2 | 27 485 438 | 43 → 196 | no crash |
| `hp-wire` | `prekey_record` | 2 | 128 917 012 | 56 → 75 | no crash |
| `hp-wire` | `presence_sealed` | 2 | 207 487 772 | 49 → 49 | no crash |
| `hp-wire` | `ratchet_body` | 2 | 171 830 410 | 81 → 81 | no crash |
| `hp-wire` | `request_body` | 2 | 120 289 243 | 170 → 170 | no crash |
| `hp-wire` | `setup_message` | 2 | 157 186 282 | 50 → 72 | no crash |
| `hp-wire` | `vault_blob` | 2 | 233 352 085 | 73 → 73 | no crash |
| `hp-wire` | `vault_file` | 2 | 228 733 276 | 75 → 75 | no crash |
| `hp-identity` | `accept_manifest` | 2 | 19 405 368 | 54 → 357 | no crash |
| `hp-wire` | `address_key_set` | 1 | 93 795 214 | 305 | no crash |
| `hp-wire` | `bundle` | 1 | 139 277 107 | 260 | no crash |
| `hp-wire` | `content_object` | 1 | 154 115 450 | 452 | no crash |
| `hp-wire` | `device_message` | 1 | 136 387 487 | 597 | no crash |
| `hp-wire` | `invite_payload` | 1 | 90 772 031 | 363 | no crash |
| `hp-wire` | `invite_qr` | 1 | 153 711 141 | 103 | no crash |
| `hp-wire` | `net_msg` | 1 | 150 033 115 | 729 | no crash |
| `hp-wire` | `position_set` | 1 | 53 124 867 | 302 | no crash |
| `hp-wire` | `presence_plain` | 1 | 130 776 564 | 363 | no crash |
| `hp-wire` | `ratchet_header` | 1 | 187 508 879 | 142 | no crash |
| `hp-wire` | `route_frame_body` | 1 | 43 687 800 | 783 | no crash |
| `hp-wire` | `route_msg` | 1 | 69 967 486 | 820 | no crash |
| `hp-wire` | `symbol_payload` | 1 | 148 940 880 | 148 | no crash |
| `hp-identity` | `backup_decode` | 1 | 154 850 365 | 136 | no crash |
| `hp-session` | `stored_state` | 1 | 372 919 | 3 644 | no crash |
| `hp-session` | `receive_envelope` | 1 | 84 836 | 3 792 | no crash |
| `hp-crypto` | `xwh` | 1 | 17 722 | 2 576 | no crash |

- **Round 2 closed round 1's gap.** Every suite-`0x02` decoder saw full-size objects and mutations of them: `manifest` 43 → 196 edges, `accept_manifest` 54 → 357, `invite_bundle` 52 → 331, `frame_m` 25 → 383.
- **Some targets stay low:** `invite_bundle_sealed` 47, `presence_sealed` 49, `setup_message` 72, `prekey_record` 75. These decoders are fixed layouts: a length check, then fixed-size fields with nothing to branch on. The low count reflects the decoder's size, not a coverage gap.
- **The crypto targets are slow:** `hp-session`'s two and `xwh` (84 836 to 372 919 runs), because each input does real crypto. As with `hp-hqc`'s targets, this is mostly random testing with memory and panic checks.

### A5: constant-time review

Done, recorded in two places:
- **`hp-hqc`** (`crates/hp-hqc/CONSTANT-TIME.md`):
  - One compiled-code leak in the rejection sampler was found and fixed (SECURITY, low). It was branch-free in the source, but rustc branched on the accept bit on both targets.
  - The other masks are hardened with `black_box`.
  - CI compares the compiled branches with a reviewed list on every change and every week.
  - Residuals R1–R5 are on the audit list.
- **`slh-dsa` 0.2.0-rc.5, signing** (`docs/reviews/M4c-ct-review.md`): no timing dependency on a secret. Five hygiene items are on the audit list.

### A6: first contact at suite `0x02`

*Pending (Cloud helper):* seven phone-profile conditions × 30 runs, IW 20, `crates/hp-netsim/latency_table.py`. The tree at suite `0x02` and `75f5aa4` (suite `0x01`) run on the same machine. Targets: knock p50 ≤ 3 s; joiner p50 ≤ 5 s, p95 ≤ 8 s.

### A7: the flood

*Pending (Cloud helper):* `ten_thousand_junk_requests_while_the_inviter_is_offline` at the new request size and the 232 KiB reserved-tag quota.

### A8: benchmarks

**Done.** `hp-bench --quick`, release, built at `a8566c2` plus the step-8 rows. The rows are printed and not gated (spec §5.2). The gated rows were within 3× of their reference on the desktop (0.90–1.40×) and on the phone's core 7 (1.19–1.96×).
- **Desktop:** this PC, Intel Core Ultra 9 275HX, Windows 11, on AC power, Performance plan. Pinned to one performance core (logical 12) at high priority, with Windows' power throttling off for the process.
- **Phone:** Galaxy S24 Ultra (SM-S928B, Snapdragon 8 Gen 3), over USB, on AC power.
  - Core 7 (`taskset 80`, the prime core, 3.40 GHz), gated.
  - Cores 0–1 (`taskset 3`, the little in-order cores, 2.27 GHz), `--no-gate`.
  - Portable libcrux code (`LIBCRUX_DISABLE_SIMD128=1`; 0 `libcrux…::neon` symbols), as in M1 and M4.
  - The CPU reached about 52 °C at the end of the core-7 run.
  - The binary and its data directory were removed afterwards; `/data/local/tmp` holds only what was there before.

| Operation | Desktop | Phone, core 7 | Phone, cores 0–1 |
|---|---|---|---|
| XWH keygen | 174 µs | 193 µs | 1 020 µs |
| XWH encaps | 365 µs | 407 µs | 2 237 µs |
| XWH decaps | 684 µs | 745 µs | 3 960 µs |
| HQC-1 keygen | 146 µs | 163 µs | 833 µs |
| HQC-1 encaps | 290 µs | 324 µs | 1 645 µs |
| HQC-1 decaps | 614 µs | 675 µs | 3 434 µs |
| AIK triple sign | 101 ms | 149 ms | 280 ms |
| AIK triple verify | 182 µs | 272 µs | 931 µs |
| X-Wing keygen / encaps / decaps | 24.9 / 55.9 / 44.9 µs | 30.9 / 68.3 / 63.6 µs | 234 / 622 / 517 µs |
| Hybrid sign / verify | 128 / 86 µs | 276 / 118 µs | 1 369 / 676 µs |
| Session setup, initiator | 553 µs | 806 µs | 3 884 µs |
| Session setup, responder | 1 077 µs | 1 492 µs | 7 515 µs |

- **XWH costs about the sum of its parts.** On the desktop, encaps is 365 µs against HQC 290 + X-Wing 56, and decaps is 684 µs against 614 + 45.
- **HQC-1 decaps is the largest cost in a setup.** It runs the full re-encryption that the Fujisaki–Okamoto transform requires. The responder decapsulates, which is why its setup costs about twice the initiator's.
- **First contact's crypto stays small next to the network.** The worst case here is a responder on the phone's little cores, at 7.5 ms. A6's targets are seconds.
- **AIK triple sign is about 99.9 % SLH-DSA.** It is paid at account creation, device add and device revoke: 149 ms on the prime core and 280 ms on the little cores. Both cores have the ARMv8 SHA-2 instructions. An old SoC without them is not measured ("Not measured", item 2).
- **Against suite `0x01`, on different machines:**
  - M1's session setup was 230 / 259 µs on the owner's desktop and 205 / 294 µs on a Galaxy S25 Ultra's core 7.
  - At suite `0x02` it is 553 / 1 077 µs on this PC and 806 / 1 492 µs on this phone's core 7.
  - So about 2.4× / 4.2× on desktops and 3.9× / 5.1× on the prime cores. That is a rough ratio, since neither pair is the same machine.
- **The first desktop run was not pinned** and Windows most likely ran it on an efficiency core (inferred from the numbers, not traced). That run read: X25519 69.8 µs (pinned 30.6), XWH decaps 1 557 µs, HQC-1 keygen 353 µs, setup 1 245 / 2 487 µs. AIK triple sign was the exception: 86.5 ms unpinned against 101 ms pinned. It is 7 single samples of SHA-256 work, and the efficiency cores have their own SHA instructions.
- **Header trial decryption (not changed by M4c)** goes over HLD §6.3's estimate of 4 ms for 2 000 sessions on two of the three runs. The per-attempt figure stays within its 2 µs everywhere.
  - Desktop, performance core: 4.42 ms (1.09 µs per attempt).
  - Phone, cores 0–1: 4.54 ms (0.93 µs).
  - Phone, core 7: 2.17 ms (0.48 µs).
  - M1 measured 3.85 ms on its desktop and 1.73 ms on the S25 Ultra's cores 0–1. The S25 Ultra has no in-order little cores, so this phone's cores 0–1 are a slower class.
  - This is an observation about these machines, not an M4c change. The cause is not investigated: M1's note 6 suggests a fixed per-key setup cost in the ChaCha20-Poly1305 backends.

## Regression

See A3. Privacy check (`tools/privacy-check.py --tree`): clean at `a8566c2`.
