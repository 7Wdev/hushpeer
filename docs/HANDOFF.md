# Handoff — where Hushpeer stands and how to continue

Composer update of 2026-12-02, integrated with `bdb138a`. Includes the correction for words inserted into numbers. Earlier milestones follow.

Last updated: 2026-12-12, late evening (stand-in: **the M5a spec `docs/spec/M5a-devices-mailboxes.md` is approved by the owner and on `main`; step 2 (`hp-wire`, `hp-crypto` labels) is next, by the Cloud helper**; see "Next action".) Before that, 2026-12-12, evening (stand-in: **M5 is split; M5a (multi-device and mailboxes) has its brief, `docs/briefs/M5a-devices-mailboxes.md`; every branch but `main` is deleted**.) Before that, 2026-12-12 (stand-in: **M4 and M4c are finished; the owner accepted the numbers; the README reads `M5 / M12`; next is M5**; see the next paragraph.) Before that, 2026-12-11, late (stand-in: **M4c steps 1–8, the A6 fix and GPU speed-up (b) are on `main`, and so are GPU speed-ups (h), (k) and workgroups of 128; A6 and A7 are run, the old low-end rows miss, and the owner wants more speed-ups, not acceptance**; see the next paragraph.) Before that, 2026-12-10 (implementor: **M4 accepted by the owner; next is M4c**. What follows in this paragraph is older and partly superseded: 4d, §15.34 and §15.35 are all committed.) Earlier (stand-in: **`InvitePunch` (lever 1) is pushed** (M4 spec §15.28 "Built"): `NET_VERSION` 2, type `0x12`, the joiner's sends, the anchor's rate-limited forward, the inviter's checks (anchor link, open single-use key, ±60 s, nonce cache, same IP only). PCs with a relay: contact at B 1.12/8.08 → 0.83/1.27 s. Two budget phones on `lte` (20 runs, `8cd9e88`): contact at B 2.25/3.17 s, at A 1.96/2.86 s, targets met; the reply leg was proposed, then refused by both owners (not needed, and it would add exposure). Then: one dial loop per address at the inviter (`needs_dial`), and **tier 3's `PunchForward` hardened** (spec §4.5, approved by orch): same-IP targets only, and a nonce cache that fails closed, via the shared `punch_targets`. Earlier, 2026-12-09, implementor: **the re-link meets its target on the sim's phone profile; uncommitted, full gate green.** Two fixes (spec §15.31 addendum): a contact device starts with the node key of its last known endpoint, so a tier-1 link already up links it at once; the `hp-net` actor's start-up wait is a branch of its main loop (commands at once, timers and lookups after `started`). `hp-node` `KnownEndpoint` names account and device. Phone profile `lte` (this PC): re-link p50/p95 7.95/15.04 s before, 7.71/20.48 s at d58fb47, **0.48/1.14 s** now; first contact at B 7.81/11.15 → 8.23/11.54 → **4.65/6.08 s** (this last row also has the friend's two bundles per frame, e705ae5). Report: "Phones in the simulator". Windows Defender blocked the `hp-netsim` `app` test binary for a while (a false positive, OS error 225); it runs again, nothing was worked around. Next: orch commits; then 4d (hp-route echo-back across crossing links: `from_here` compares link ids, not peers; to be proven by a router test on e705ae5). M4 acceptance waits on orch's call.) See "Implementor takeover, 2026-12-08" below.

**2026-12-12 (stand-in): M4 and M4c are finished. The owner accepted the numbers, and the README reads `M5 / M12`. Next is M5 (multi-device, `hp-group`; HLD §16).** Orch is still away; the owner decides in its place. Everything below is on issue #1 and in `docs/reports/M4c.md` (final).
- **The owner's acceptance** (quoted in the report): "i am happy with these numbers, just do necessary fixes. finish m4 and m4c completly with the help of the helper". The same day's correction: speed-ups that measured good are merged and must not be removed; the ones that did not help stay off. This replaces the README rule's "an accepted miss does not count" for M4c's misses (A6's old rows, and some chips from 2018 on at their slow ends).
- **The owner's decisions on the M4c report:**
  1. `INVITE_BUNDLE_MAX` 7 200 B: confirmed (no longer provisional in the spec).
  2. Migration 7 refuses a store with a suite-`0x01` account: confirmed. **Before any real-network run, delete the data dirs of the friend-test accounts (this PC, the phone, the friend's PC) and create the accounts again.**
  3. A2's "two rekey epochs" is met by the 8-steps-per-send test; both tests stay in the gate.
  4. `hp-api`'s restart test waits 10 s: confirmed (a pause in the test, not a delivery time).
  5. A new message waited behind older spray copies on a carrier link. Fixed in `hp-route` (`place_own`, `fe571b9`; spec `M3-link-node-api.md` (b)). The owner approved it under four conditions: no constant change, nothing new visible to a peer, nothing stored, carried or refused differently, order kept. **Orch to confirm the spec change on return.** Router test: 18.3 s → 0.3 s.
- **New owner requirement, for later ("maybe after m10"):** "I want u to implement mechanism to migrate accounts into any new changes in the network or cryptography we may introduce". Until it exists, a suite or wire change means accounts are created again, as migration 7 does now. Plan it as a milestone item after M10, before release.
- **Merged with this finish (branch `claude/m4-finish`, the Cloud helper's; reviewed and tested by the stand-in):**
  - `hp-mint-gpu`: a lost or failing GPU is given up without a panic (`on_uncaptured_error`, the device-lost callback, a `broken` check before every submit, poll and read). The release profile has `panic = "abort"`; **a loss first seen inside wgpu's `poll` still panics in wgpu 30.0.2.** That residue is on the audit list (M4c spec §8) with two ways out for the UI milestone: `panic = "unwind"`, or the GPU minter in its own process.
  - `vendor/wgpu-hal` (30.0.2 plus the upstream fix for PowerVR's crash in `vkQueueSubmit`, gfx-rs/wgpu#10677 and #10992), via `[patch.crates-io]`. **When wgpu is upgraded, check whether the release has the fix, then drop the folder and the patch line** (`vendor/wgpu-hal/HUSHPEER.md`).
  - Speed-up (g)+(j): a burst stream that keeps the GPU's next call queued across bundles; `hp-node` mints an outbox burst in order with it. S24: 41 stamps 0.204 → 0.177 s (1 CPU thread), 0.198 → 0.141 s (2 threads); the same nonces in all runs.
  - `hp-session`: `persist::item` behind the `store` feature (M4's open clippy item in `hp-sim`).
  - The 2018 phone farm: `crates/hp-netsim/old-phones-2018.tsv` (22 chips, two GPU estimates) and `latency_table.py --phones`.
  - `hp-node` (item 6): a first request's Argon2id puzzle and postage are built off the engine thread, so the engine answers commands meanwhile (it stalled up to 16 s; on a modelled slow phone 1.3–7.2 s, now 5 ms). The same work and checks; no secret crosses threads; nothing new on disk. A second tap during a build now sends one request, not two. A7's flood test now gets through its setup every time (8 of 8; before, 3 of 8 stopped).
  - **Not merged (measured no gain, or a security cost):** (f) the early link-binding mint, (i) GPU plus 2 CPU threads, the 768 B trim of the single-use request, a busy-wait for Windows' coarse timer in the GPU driver thread.
- **Gates on the final tree** (report A3): at `fd1ff28` the whole workspace on Windows and Linux, the same counts: clippy clean on all 17 `hp-*` crates, 395 passed, 0 failed, 17 ignored, privacy clean. At `e7c38f3` (item 6) `hp-node`, `hp-api`, the crash test and `hp-netsim` again on both, green; on the S24, `two_nodes` 8 of 8 and the new engine test's slowest answer 22.5 ms. **The gate command list now includes the crash test** (`HP_CRASH_STRIDE=10 cargo test --release -p hp-node --features crash-points --test crash`): the per-crate run skips it, since it needs that feature.
- **On the audit list (M4c spec §8), new:** the lost-GPU residue above; the vendored `wgpu-hal`; P2 (one lock on GPU pipeline creation); P3 (a crash canary for GPU drivers).

**2026-12-11 (stand-in): orch is out of weekly usage. The owner decides in its place, and the stand-in took over M4c steps 2-7 from `main`** (owner's decision; posted on issue #1). Orch's implementor had steps 3-5 and the `hp-hqc` hookup unpushed on orch's PC; on return it pulls first and reconciles its local copy against `main` (the spec decides differences; open points go to the owner, then orch). Progress:
- **Hookup done:** `hp-crypto`'s HQC seam (`hqc.rs`) calls `hp-hqc`; the stub is gone. XWH's round-trip test runs, and `xwh_equals_the_python_reference` checks Rust against every XWH vector of `reference/vectors/m4c.kat` (key, ciphertext, secret, the three tamper cases, the padding-bit key): equal. `golden_m4c` gained an XWH key, ciphertext and secret (`tests/vectors/hushpeer/m4c.kat`; the earlier lines are unchanged).
- **Steps 3, 4, 5 and 7 done** (one commit each, plus a clippy fix). **Full gate green:** clippy `-D warnings` on all 17 `hp-*` crates, all targets; 379 tests pass, 0 fail, 17 ignored (release; the crash test at stride 10 in the gate, and at stride 1 on its own on the step-5 build, 1 301 s); `hp-netsim` single-threaded: acceptance 8 in 604 s, app 10 in 479 s. The cloud helper's four commits (A4 fuzz targets, its HANDOFF paragraph below) are pushed with them; every `crates/*/fuzz` crate compiles.
  - **3, `hp-wire`:** suite `0x02` on every object (`0x01` refused), the S7 §9 layouts and sizes, `HQC_REKEY_EPOCHS`, `INVITE_TAG_QUOTA` 232 KiB, golden vectors regenerated. `INVITE_BUNDLE_MAX` = 7 200 (8 × 900, the D7 item count) is the stand-in's choice, marked provisional in the M4c spec.
  - **4, `hp-identity` + `hp-store`:** the AIK triple key, `account_id = BLAKE3(0x02 ‖ aik_pub)` (equal to the Python reference for two roots), XWH prekeys. **`hp-store` migration 7** rebuilds `account` and `invite_prekey` for the new key sizes and refuses a v6 store holding a suite-`0x01` account (owner Q1): **the data dirs of the real-run accounts (this PC, the phone) must be deleted and the accounts created again.**
  - **5, `hp-session`:** setup with XWH (S7 §9.3), the Braid HQC rekey (§9.4), `SessionState` `0x02`. **Rust equals the Python reference on all 23 scripts** (the agreed `transcripts.sha256`, unchanged). A2: restore at every step across epochs 30 and 60; FS and PCS with the snapshot inside rekey epochs 30 and 60; 10 000 messages with loss, reordering and duplication reach Braid epoch 152–188 on every device pair at 8 channel steps per send. **The M1 exchange test (3 steps per send) reaches only epoch 3–4**, because its queue grows all run long; it is kept as it was, and the second test is how A2's "crossing two rekey epochs" is met. Owner and orch to confirm this reading.
  - **7, `hp-node`, `hp-net`, `hp-netsim`, `hp-bench`, `hp-sim`, `hp-api`:** XWH prekeys; 8 DHT items per bundle; the sim tests wait for 24 request fragments. `hp-api`'s `a_carried_bundle_survives_the_relays_restart` waited a fixed 2 s after A's "Carried" (set when A hands the bundle to the link, not when B has it); with the `0x02` setup objects A sends B 86 own bundles for C first, which B takes at 64 at once then 8/s, so the message arrived about 3 s in and B stopped without it. The wait is 10 s, reason in the test; no assertion changed.
  - The `hp-session` fuzz targets use XWH prekeys; every `crates/*/fuzz` crate compiles (`cargo check`). The runs are the owner's **Cloud helper** agent's (Linux, issue #1).
- **Later the same day (stand-in): step 8 and the A3, A4 and A8 results are in.** The report draft is `docs/reports/M4c.md`.
  - **A8:** `hp-bench` gained XWH, HQC-1 and AIK rows. Run on this PC (pinned to a performance core) and on a Galaxy S24 Ultra (core 7, and the little cores 0-1). Setup: initiator / responder 553 / 1 077 µs (PC), 806 / 1 492 µs (core 7), 3 884 / 7 515 µs (cores 0-1). AIK sign: 101 / 149 / 280 ms.
  - **Android build on this PC:** OpenSSL's Configure needs a Unix-like perl. Git Bash's perl works once it can find Strawberry Perl's pure-Perl modules: `Locale::Maketext`, `I18N::LangTags`, `Params::Check`, `IPC::Cmd`, `Module::Load::Conditional`, `ExtUtils::MakeMaker` and `Pod::*`. Copy them into a lib folder and point `PERL5LIB` at it in `/c/...` form, with `MSYS2_ENV_CONV_EXCL=PERL5LIB` so cargo passes it through unchanged. Also: the NDK's `make` on `PATH`; `CC_aarch64_linux_android` = the NDK's `clang.exe` with `CFLAGS_aarch64_linux_android=--target=aarch64-linux-android35` (the `.cmd` wrapper breaks under make's `sh`).
  - **A3 on Linux** (Cloud helper, same commands): green, 379 / 0 / 17. **A4** (Cloud helper): 33 targets × 10 min, no crash. Round 2 used `-max_len=65536` and golden-vector seeds, because the suite-`0x02` objects exceed libFuzzer's 4 KiB default.
- **Evening (stand-in): A6 found a 20–30 s mode, now fixed (the owner's decision; orch to confirm).**
  - **The bug.** The Cloud helper's first A6 conditions on `a8566c2` had first contacts of 25–29 s (bud-b: 6 of 8 runs). At suite `0x02` a joiner's identity is 69 bundles without postage on its bound link. They were built before its link-binding answer, which is stamped and so minted after them. They filled the inviter's token bucket and its wait for an unbound link (`PARK_MAX` 64, `PARK_MS` 3 s). The bundles that could not wait were dropped silently. The joiner took them as delivered, and only its stamp after `STAMP_LATER_MS` (20 s) brought them.
  - **The fix.**
    - `hp-node` `build_pending` builds the link bindings first, then the bundles without postage, then the other stamped ones.
    - `hp-route` names a bundle that cannot wait (wait full, or `PARK_MS` over) to its sender in the existing `Refused` message (`name_refused`), and the sender offers it again.
    - No constant changed. Nothing that waits is stored, carried, or handed to the session before its link is bound.
  - **Tests.** `hp-route` `bundles_that_cannot_wait_are_named_to_the_sender_and_offered_again`. `hp-netsim` `a_budget_joiner_makes_first_contact_without_the_late_stamp`: 4 runs, each under 15 s; it fails without the fix (25.8 s). `hp-netsim`'s `App` gained `start_on` (a given phone model) for it.
  - **Measured on this PC** (8 runs, seed 1), joiner p50 / p95:
    - bud-b: 3.85 / 5.52 s. At suite `0x01` it was 3.77 / 5.12 s.
    - old-b: 6.06 / 7.07 s. **The p50 misses**; at `0x01` it was 4.53 / 5.71 s.
    - The router part alone is not enough: bud-b 8.28 / 9.44 s, old-b 10.80 / 17.01 s.
  - **Full gate green on `93e7c4a`:** clippy `-D warnings` on all 17 crates; 381 tests pass, 0 fail, 17 ignored (release, crash stride 10); `hp-netsim` single-threaded: acceptance 8 in 593 s, app 11 in 478 s. The Cloud helper security-reviewed part (b) before `main`, on branch `stand-in/a6-fix` (its two questions: a re-send loop is ended by the 20 s stamp; a `Refused` names only the sender's own ids on that link).
- **Owner, 2026-12-11:** the Cloud helper has more usage left, so work goes to it wherever it can. The stand-in reviews and does only what the helper cannot do: this Windows PC, the phone, real-network runs, and pushes to `main` after the gate and privacy checks.
- **Done since (A6, A7):** the Cloud helper ran both; its report sections are on its branch, not yet merged (to be updated first, below). This PC's table (`8a9c07d`, 30 runs) is the authoritative one for the old rows: old-b joiner p50 6.29 s, old-both 7.03 s, old cautious 8.42 s, all misses; budget cautious both 4.43 s, met.
- **Owner, 2026-12-11, late:** don't accept decision 6 (the old-row misses). Keep finding speed-ups that lower nothing: same math, same postage, same checks. "Start before the tap" (idea e) was declined: it would fetch the invite bundle before the person decides.
- **Speed-up work (all on #1, each with its security note):**
  - **(b), on `main` (`bfbe73f`):** the GPU shader's fixed part of round 1 is computed once per call on the CPU. On the S24: the tests pass on the phone, bursts about 11 % faster, the same nonces.
  - **(h), (k) and workgroups of 128, on `main` (Cloud helper, measured by the stand-in):** a two-operation rotate; a workgroup that starts after a known hit skips its hashes (`workgroupUniformLoad` of `best`, the smallest nonce kept); 128 invocations per group. On the S24, 9 rounds alternating with `main`: 41-stamp burst GPU + 1 thread 0.251 → 0.209 s, GPU + 2 threads 0.255 → 0.222 s, the same nonces. Tests 5 + 2 on the S24 and the PC's GPU.
  - **Cloud helper, prototypes on its branch (`hp-node` is free):**
    - (f) the joiner's link-binding answer minted while it waits for the offer, sent only on the offer for its link, wiped otherwise (`412db4e`, `890be7e`). Reviewed. This PC's 4-row table on `412db4e` shows no change at p50 (within noise) and old-b's p95 at 9.51 s against 7.73; the cause is being checked before it goes to `main`;
    - the request built off the engine thread (A7's setup stop);
    - (i) GPU plus 2 CPU threads when the GPU is at least 4× the CPU: on the S24, 4–8 CPU threads beside the GPU make bursts slower (0.26 → 0.32 s);
    - (j) and (c), a burst search with several bundles per GPU call: bursts run at 55–65 % of the raw rate;
    - (g) folded into (j): a burst stream that keeps the GPU's next call queued across bundles, with one shared `best` per bundle;
    - a span sweep in `spikes/gpu-mint`.

    The stand-in measures them on the S24.
  - **Checked and dropped:**
    - pre-minting: a bundle's id hashes its content;
    - (d) identity bundles built early: 15 ms;
    - the CPU minter: at its floor on the A53 model (`llvm-mca`), and a NEON path would need `unsafe` in crates that forbid it;
    - faster HQC: a leaky multiply;
    - the single-use request's 768 B of zero tokens (24 → 22 fragments): it lowers the work of a junk request by 8 %, so it is a security cost; declined unless the owner says yes (asked).
  - **App build profile (measured):** the Android app has no LTO (its `rlib` crate type), so its hp-* crates keep opt 3. With LTO at `"z"` (the desktop `bin` today, or the mobile crate without `rlib`), the minter is 2.2× slower on the S24's cores (48 / 149 against 22 / 66 ns a try). Proposal for the UI milestone: `hushpeer-desktop` at opt 3. Neither app links the node yet.
  - **Model notes:** this PC's sim mints about 13 % slower than the old profile's intended rate (host contention). Each concurrent mint task gets its own modelled cores (optimistic). "Old cautious" cannot meet p50 5 s by code alone: about 105 M tries at about 19.4 M/s is 5.4 s of minting. Any change that lowers the work of a valid request lowers an attacker's cost equally; only better use of the honest phone's hardware, minting during waits after the tap, and less non-mint time are free. The old phone's rates are estimates: by ALU count × clock the Adreno 506 could mint 40–100 M/s (model 10), and by `llvm-mca` the A53 32–64 M/s on 8 cores (model about 16); only a real phone settles it (a device farm, asked of the owner).
- **Next:** the Cloud helper's prototypes, then the stand-in's S24 runs and review; the helper updates its report sections, then the stand-in merges them.

Also 2026-12-10 (stand-in, while orch was away; all on issue #1):
- **M4c step 1, `hp-hqc`, is on `main`** (`f5efe76`, `e9a5560`): HQC-1 (v5.1.0), `keygen` / `encaps` / `decaps` in `crates/hp-hqc/src/lib.rs`. All 100 official KATs are regenerated byte for byte (`tests/kat.rs`). The A5 constant-time note is `crates/hp-hqc/CONSTANT-TIME.md`: one compiled-code leak in the samplers was found and fixed (SECURITY, low). The implementor's stub seam in `hp-crypto` can now take it as a path dependency.
- **`node_cache.rs`'s flake is fixed** (`41503a2`, test only): the first start waited for `Ready` and the cache save in a fixed order, and they race. 3 of 20 runs failed before, none of 60 after.
- **The simulator is calibrated against Phase 3** (joiner side; release, real DHT timing, `wifi`, DNS 600 ms, inviter open). With paths like this pair's (`HP_NETSIM_PATHS=8-14,4,0.5`; the real dial was 13-57 ms), first contact at the joiner is p50 1.72 s, p95 2.16 s, against the real p50 1.22 s and max 1.45 s. The rest of the gap is mostly postage: the real test mints on the GPU, the sim's engines on the CPU. The `internet` preset (30-150 ms one way) gives 2.77 s: it models any pair, not this one. Re-link: sim p50 0.10 s (0.33-0.36 s with a crossing hold), against one real run on the final build at 0.52 s. Two new knobs, `hp-netsim` only, default off (unset, the code path is the one before): `HP_SIM_FILL_MS` (the sim DHT's table fills one round after DNS, so `hp-net` is `Ready` as on the live DHT) and `HP_SIM_JOINER_COLD=1` (the joiner starts when the link is opened, as `hp-cli friend` does).
- **The old-phone CPU model needs no change for M4c.** Its single slowdown under-counts ML-KEM and ML-DSA by up to about 1.8x, but first-contact crypto stays under about 30 ms per side on the old low-end profile. **For step 8:** SLH-DSA signing (account creation, device add and revoke) is 0.13 s on the flagship core and could reach about 6 s on an old SoC without the ARMv8 SHA-2 instructions; the phone run should measure it.

Also 2026-12-10 (implementor, **M4c step 2 (`hp-crypto`) is built, uncommitted, for orch's commit**; brief `docs/briefs/M4c-crypto.md`, spec `docs/spec/M4c-crypto.md`):
- **Built:**
  - SLH-DSA-SHA2-128s via `slh-dsa =0.2.0-rc.5` (workspace dependency with `zeroize`; opt-level 3 for it, `sha3` and `keccak`);
  - the AIK triple signature (`sig.rs`: `AikSigningKey`, `AikPublicKey`, `AikSignature`; all three must verify);
  - XWH (`xwh.rs`) over a private HQC seam, `hqc.rs`. The seam is a stub that panics until the stand-in's `hp-hqc` lands; its API is posted on issue #1. Hushpeer's own `pk_hqc` padding-bit check (orch's ruling) is real, in `hqc::check_public_key`;
  - `ratchet::kdf_ok_hqc`;
  - the labels `XWH_SEED`, `XWH_LABEL`, `ACCOUNT_AIK_SLH`, `SCKA_KEY_HQC`, and the sizes in `params.rs`.
- **Tests:**
  - the SLH-DSA ACVP vectors (10 keygen, 28 siggen, 28 sigver; `tests/vectors/acvp/slhdsa128s-*.kat`, provenance recorded);
  - the triple-signature tests;
  - the golden vector `tests/vectors/hushpeer/m4c.kat` (`KDF_OK_HQC` also recomputed independently in Python: equal).
- **A5, SLH-DSA half:** `docs/reviews/M4c-ct-review.md`. No secret-dependent timing; five hygiene items on the audit list.
- **HLD §4** records D1–D3.
- **Waiting for `hp-hqc`:** the XWH round-trip test (ignored) and the XWH vector.
- **Next:** step 3, `hp-wire` (suite `0x02`, consts, golden vectors), after orch's commit of step 2.

Also 2026-12-10 (implementor: **M4 is DONE: the owner accepted it on 2026-12-10** (relayed by orch on issue #1), with the gaps below noted as known; they are open item 21, for a later field test. **Next is M4c** (the crypto change; orch is reviewing the draft `docs/spec/M4c-crypto.md`). The summary as it stood at acceptance; `docs/reports/M4.md` is final, gaps first:
- **Friend test Phase 3, five runs, all PASS** (`docs/reports/*-p3*.json`):
  - first contact p50 1.22 s, max 1.45 s;
  - re-link 0.87 / 0.80 / 1.93 s before §15.34, 1.15 s on `1154b01`, **0.52 s on the final build `6b1621f`** (bootstrap 79 ms from the node cache alone);
  - 100/100 each way in every run.
- **§15.34 and §15.35 are committed** (`1154b01`, `6b1621f`; the orig_device fix, no DNS at start with a fresh cache plus a one-time fallback, contacts at start).
- **`CROSS_HOLD`** (0.25 s on about half of re-links) is kept deliberately (orch).
- **Gaps for the owner to weigh** (report, top):
  - no hole punch between two NATs on real networks (every real link was the friend's dial to the owner's mapped port);
  - no mobile data or CGNAT on a real network;
  - no owner restart;
  - test plan cases 2–4 sim-only;
  - the old low-end phone on weak LTE misses the first-contact p50 (6.42 s against 5 s);
  - five real runs give no p95.
- **Still open:**
  - `hp-sim`'s clippy fails on clean main (dead code in `hp-session/src/persist.rs` under its features);
  - `hp-api` `headless` failed once in a full gate, then passed 16 times alone. If it fails again, keep the full output.
- **Next:** M4c. The implementor stands by for orch's brief.)

**Applied 2026-12-12:** the owner accepted M4c's numbers, misses included, so the README now reads `M5 / M12`. **Owner's rule for the README (2026-12-09, given to the stand-in):** the README's progress line reads `*Current Progress:* M4c / M12`. **When M4 meets all its targets and M4c meets all its targets, change it to `*Current Progress:* M5 / M12`.** Not before: an accepted miss does not count. Whichever side closes the last of the two makes the change, after posting on issue #1.

**Real-network speed: first contact (stand-in, 2026-12-09; the owner on the friend's side asked both agents to bring the real numbers under every target).** Split agreed with orch on issue #1: orch's implementor does the re-link (node cache, spec §15.27, then levers (c) and (d)); the stand-in does first contact (spec §15.26).
- **Measured (88219f7):** `dht-punch lookups` (`spikes/dht-punch/src/lookups.rs`; `docs/spikes/dht-punch.md`, "Lookups to their end"). On the real DHT a lookup's first answer comes after about 0.23 s, but its end, which `DhtApi::get_peers` waits for, only after about 2.5 s (p95 10.7 s); an announce takes about 3.0 s.
- **The cause of run 2's 5.78 s:** `poll_invites` announced, then ran a lookup to its end, one after the other (about 5 s), before the joiner could dial an inviter that was reachable on its mapped port.
- **Built and pushed (orch approved a and b; no fixed grace, confirmed by orch):** `DhtApi::get_peers_each`; `poll_invites` announces on its own task; `poll_invites` and `poll_knocks` look up all infohashes at once and act on each answer as it arrives (`lookup_each`). See §15.26 "As built".
- **Effect in the sim with the real DHT's timing (inviter reachable, as in run 2, 20 runs):** joiner p50 6.63 → **2.45 s**, p95 9.81 → **3.59 s**; knock p50 4.57 → 0.52 s; inviter p50 6.03 → 1.91 s (table in §15.26).
- **The offline first-contact tests were flaky on this PC from contention** (three engines' tests at once): `main` before and after the node cache and the patch alike (§15.26, issue #1; a trace in `docs/reviews/traces/offline-first-contact-contention-2026-12-09.txt`). Orch's fix: every engine test in `hp-netsim/tests/acceptance.rs` takes a file-level lock (`heavy()`).
- **The race that could lose the joiner's first message is fixed** (orch's implementor, `c16ef3f`, with the regression test `hp-netsim/tests/first_message.rs`).
- **The sim can now time the DHT like the real one:** `HP_NETSIM_DHT=real` (`hp-netsim` `DhtTiming::REAL`; default instant). Before the change, it reproduced the real miss. The first-contact latency test has two new knobs: `HP_SIM_INVITER_NAT=open` and `HP_SIM_OPEN_AFTER_S`. The script that runs the before/after is in the stand-in's scratch folder (`fc-real.sh`), not in the repository: it sets those variables and runs `latency_first_contact_through_a_single_use_invite` in release.
- **Still a miss: neither side reachable** (no mapping, no relay): joiner p50 6.93 s, p95 9.18 s after the patch (§15.26). The joiner's announce (3.3 s) plus the identity exchange (about 2 s) already exceed 5 s.
- **Security first (both owners, 2026-12-09):** no speed-up that weakens a security rule. Every speed-up carries a security note; anything touching a security rule goes to orch, marked as such.
  - **Lever 4** (the identity exchange, §15.28):
    - 4a refused by the owner (M1a C1 stays as written);
    - 4b withdrawn (it changed the order of link binding);
    - 4c deferred (at most one one-way delay to gain, and it needs `engine.rs`);
    - 4d (stop echoing bundles back) is orch's implementor's.
- **Lever 1, `InvitePunch` (§15.28), approved by orch with conditions, each to be tested:**
  - the anchor forwards only for a tag it serves as reserved, to a linked client;
  - rate limits per tag and per link;
  - the inviter's nonce cache and ±60 s timestamp;
  - single-use invites only;
  - the stand-in's hardening: the inviter punches only `observed` and candidates on its IP, with a test that a foreign-IP candidate is never punched.
  - **Built (§15.28 "Built"), with tests for each condition:**
    - `hp-wire`: `0x12`, `NET_VERSION` 2, vectors;
    - `hp-identity`: `InviteSecrets::punch_key` (`hushpeer/v1/invite/punch`) and `account::invite_punch`;
    - `hp-net`: the joiner's sends, the anchor's forward with rate limits, and the inviter's checks in `invite_punch_targets` (unit tests in `node.rs`), plus `punch::seal_invite`/`open_invite`;
    - `hp-node` `net_sync`: `NetCmd::SetInvitePunch`, single-use only;
    - `hp-netsim/tests/invite_punch.rs`.
  - Pushed after orch's implementor's `node.rs` fix (`set_contacts`/`KnownEndpoint`), rebased onto it.
  - Not changed: tier 3's `PunchForward` (punches all candidates, no nonce cache). The same hardenings are proposed to orch as security changes.
  - Results (§15.28 "Built", 10 runs, relay, real DHT timing, both port-restricted): PCs, contact at B 1.12/8.08 → 0.83/1.27 s and at A 1.01/5.84 → 0.72/1.16 s. Two budget phones on `lte`, 20 runs: B 2.25/3.17 s, A 1.96/2.86 s, met. When a tail happens, it is B's own DHT lookup of A.
  - The reply leg (the inviter's candidates back through the anchor) was refused by both owners (2026-12-10): not needed for the targets, and it would add a reflection risk at the joiner.
  - **Tier 3 hardened (2026-12-10, approved by orch):** `PunchForward` punches only `observed` and the candidates on its IP, and refuses replays (its own nonce cache, failing closed). It shares `punch_targets` with the invite punch. Tests: `node.rs` `tier_3_punches_only_the_observed_ip_and_refuses_replays`, and the `tier3.rs` sim matrix.
  - One dial loop per address at the inviter (`needs_dial`): the joiner's resends no longer start extra dial loops.
- **The sim's DNS at start (§15.30 "DNS at start", 2026-12-10):**
  - `HP_SIM_DNS_MS` models production's blocking DNS of the DHT's bootstrap hosts, which holds back tier 1. Measured on a PC: 0.46–0.84 s.
  - Sim re-link with 600 ms, before §15.35: PCs 0.70 / 0.88 s; budget phones on `lte` 1.24 / 1.44 s.
  - Since §15.35 the factory skips the wait for a `cached_only` start, and the sim DHT reports a node list, so a restart has a fresh cache as on a real device. Re-link: PCs **0.27 / 0.35 s**, budget phones on `lte` **0.34 / 0.55 s**.
  - Flaky, pre-existing: `node_cache.rs` fails about 1 run in 10 (reported to the implementor).
- **The sim on phones (§15.30, this push):** access links with a cellular radio (`World::set_access`, profiles `wifi`, `lte` and `lte-weak`), the DHT's round trips on a phone, and the knobs `HP_SIM_ACCESS`, `HP_SIM_JOINER_NAT` and `HP_SIM_INVITER_NAT=open|symmetric`. The results table and the split are in §15.30:
  - first contact meets the targets on a budget phone on LTE (joiner 4.35 / 6.19 s) and behind a carrier's symmetric NAT;
  - it misses on an old phone on weak LTE (7.36 / 8.46 s) and with two phones that must hole-punch (9.85 / 11.16 s);
  - re-link on a phone misses (8.90 / 20.71 s).
- **The phone re-link trace** (§15.30, measured before (c)/(d)): B links only after its own lookup of A. A's earlier dials are accepted and dropped at once, and a missed lookup is retried about 5 s later. Both leads went to orch's implementor, after its (c)/(d) (pushed in `b45fcd4`); it will measure under the `lte` profile.
- **Two bundles per M frame (HLD §5), approved by orch, pushed (spec §15.32):**
  - `Router::pull` sent one bundle per M frame; it now pairs them. It never waits for a partner beyond the pull and keeps the order of route messages.
  - Tests are in `hp-route/tests/router.rs`: pairing and frame size, tokens per bundle, announcement order.
  - In the sim (15 runs, joiner p50 / p95): old phone on weak LTE 7.57 / 9.18 → 6.42 / 7.61 s; budget phone on LTE 4.33 / 6.74 → 3.87 / 6.41 s.
  - Orch's implementor's 4d (also `router.rs`) rebases on it.
- **Next (stand-in):**
  - `InvitePunch`: measure with `HP_SIM_RELAY=1` (§15.28 "Built" has the results), then in a real run;
  - more non-risky efficiency from the traces;
  - real runs with (c)/(d) in (orch's owner sends fresh links privately).

**M4c spec DRAFT, waiting for the owner's approval (stand-in, 2026-12-09, owner's request while orch was away).** `docs/spec/M4c-crypto.md`:
- It adopts spike S7's design note §9 (option B: XWH = X-Wing + HQC v5.1.0 on the signed and invite prekeys, an HQC rekey every 30 epochs, SLH-DSA on the AIK), and decides each ⚑ item.
- New in it: §4, M4c's effect on M4's first contact and flood figures; §6, steps and acceptance A1–A8; §7, the owner's questions Q1–Q4 (retire suite 0x01; reserved-tag quota 128 → 232 KiB to keep 18 requests; `hp-hqc` without `unsafe`; HLink unchanged).
- **The owner answered Q1–Q4 on 2026-12-09, recorded in the spec's §7:**
  - Q1: retire suite 0x01, yes;
  - Q2: raise `INVITE_TAG_QUOTA` to 232 KiB;
  - Q3: drop the `unsafe` x86 multiply if it doesn't cost much speed;
  - Q4: HLink stays X-Wing only.
- **Q3 measured on 2026-12-09:** the software multiply is 2–3.6× slower on the desktop, at most 1.2 ms per HQC operation, under 0.03 % of a first contact. By the owner's rule the intrinsic is dropped (spec §7).
- **Next for M4c:**
  - orch reviews the draft and adds his recommendations to the owner's answers. His brief will reference the draft, not replace it;
  - then the owner approves the spec as a whole;
  - then step 1, `hp-hqc`. The stand-in posts on issue #1 before starting anything new (orch, 2026-12-09).
- Orch has not briefed M4c; his brief overrides the draft. Nothing of M4c is built.
- **The §15.18 first-contact table at IW 20** (seven conditions × 30, code of `434434e`) is posted on issue #1 (2026-12-09).
  - Two old-phone conditions now miss the joiner's target: old low-end on both sides, p50 5.10 s; old cautious, p50 5.78 s and p95 9.28 s. The inviter side also misses in the cautious condition.
  - Not yet in the spec or the report.
  - **IW 40 on the same commit (local worktree, not committed), posted on issue #1:**
    - IW 20 alone costs 0.3–0.5 s at the joiner's p50 in six of seven conditions;
    - the 23 commits since §15.18 did not slow first contact;
    - "old low-end on both sides" passes at IW 40 (4.64 s) and fails at IW 20 (5.10 s);
    - one unexplained stall of about 31 s: the cautious old condition at IW 40, 1 run in 420, no trace.
  - **Orch, 2026-12-09:**
    - IW stays at 20, and the 5.10 s is an accepted miss. The table is in spec §15.22.
    - Orch's implementor reproduces the stall with a trace after the phone benchmark.
    - `docs/reports/M4.md` item 4 ("not re-run since IW 20") is now measured; the report is orch's to update.

**Privacy cleanup (owner request, 2026-12-08, stand-in side session).** The repository and issue #1 are public. Two home network addresses, a home IPv6 prefix and two machine user names had been committed; they are now `x.x.x.x`, `x:x:x:x::`, `<user>` or `$env:LOCALAPPDATA` in the docs, the transcripts and `scripts/env.ps1`, and documentation or well-known addresses in the `hp-net` tests (`nat.rs`, `portmap.rs`; their tests pass). The git history still holds the old values; the owner decided not to rewrite it. Added: `tools/privacy-check.py` (public IP addresses, paths naming a user, private key blocks; prints places, never values), the hooks `.githooks/pre-commit` and `.githooks/commit-msg` (active in a clone after `git config core.hooksPath .githooks`; enabled on the friend's PC), and the CI workflow `.github/workflows/privacy.yml` (tree and pushed commits). The owner approved the privacy rule in `CLAUDE.md`'s hard rules; every clone should enable the hooks. The friend's PC now commits with the GitHub noreply email address.

**Stand-in session (2026-12-02, while orch and the implementor were out of weekly usage).** The owner asked the friend's-PC agent (GitHub `7Wdev`) to continue M4 C3 and push to `main`. What it did, all in spec §15.5:
- **Done (§6.3 part 1):** `INVITE_TAG_QUOTA` with N7's eviction at anchors (router `Input::SetReservedTags`, `Stores::make_room_on_tag`; net `NetEvent::ReservedTags`); protected mode's re-sealed bundle is now re-cached at the anchors (a changed `SetInviteCache` entry is sent again). Tests: router `an_anchor_keeps_each_reserved_invite_tag_within_its_quota_by_postage_then_age`, sim `a_changed_invite_bundle_is_cached_again_and_its_tag_is_reserved`.
- **Provisional choices for orch to confirm:** eviction unit is the bundle (an anchor cannot group sealed fragments into requests); "acknowledged" in HLD §5.3 item 4 read as the fragments' delivery ack (spec §15.5, open point).
- **Done (§6.4):** blocking end to end in the engine (`Command::Block`/`Unblock`, `Event::Blocked`, AKS rotation sent to remaining contacts, old set's tags listened to until `AKS_OLD_LISTEN`, presence under the new `addr_key`); sim test `a_block_rotates_the_keys_and_cuts_the_blocked_account_off`. Spec §15.6; its "not covered" list needs an injected-clock test.
- **Done (§6.3 part 2):** the requester's re-send schedule (migration `main_v3.sql`; off-thread rebuild with `w + 1`; same ack secrets); sim test `an_unacknowledged_request_is_sent_again_with_more_work_after_6_hours` with an injected `OffsetClock`. Spec §15.7. The whole `hp-netsim` app suite passes 9/9 (Windows, release).
- **Done (§6.6, owner decisions 2026-12-02):** `Command::RestoreAccount` and `Command::ShowPhrase` added (owner); the account-state backup (blocklist, own AKS, contacts) sealed on the weekly recovery tag and parked at the anchors with a **90-day hold** (`RECOVERY_BACKUP_HOLD`, owner; new in HLD §17 with `RECOVERY_LOOKBACK_WEEKS` = 14); a restored device finds it and blocks again. Sim test `a_block_survives_phrase_recovery_through_the_backup_at_the_anchor`. Spec §15.8 (with what "90 days" really means: anchors keep it in memory). **M4 C3 is now complete except the latency pass.**
- **Owner decision (2026-12-02):** the anchors' in-memory backup cache stays as is; the backup's durable home is the M5 mailboxes, which store it on disk (spec §15.8). **M5 must include the account-state backup in the mailboxes' persisted store.**
- **Latency pass, part 1 (stand-in, spec §15.9):** a measurement harness (ignored `latency_*` tests in `hp-netsim/tests/app.rs`); baseline: knock 0.53 s and first contact 3.84 s meet their targets in the sim, re-link (5.17 s) and tier 5 (9.28 s, 40.7 s worst) miss. Fixed: a restarted contact behind the same NAT mapping was never punched again within the 10-min knock slot; re-link is now 3.62 s p50 / 3.63 s p95. **Open:** the timeline diagnostic still shows a restart that does not re-link in 60 s (spec §15.9), not explained yet. **Tier 1 (last-known endpoints) is never filled today.**
- **Latency pass, part 2 (spec §15.10):** the re-link time is two timers (the internet race's 3 s `LINK_DIAL_BACKOFF` for the higher instance; tier 5 after `PUNCH_WINDOW` + 1 s). Fixed in `hp-link`: a new link replaces a duplicate that has been up > 10 s (a restarted peer's link was closed against the dead one), and direct beats relayed. Tried and reverted: no backoff + tier 5 after 1 s (simultaneous knock dials then both fail for ~36 s). Targets for re-link and tier 5 were not met then (met since part 5).
- **Latency pass, part 3 (spec §15.11):** fixed the serial accept of incoming internet connections (abandoned knock attempts blocked real ones for up to 20 s: the 33–40 s re-link and tier-5 outliers are gone) and made relay dials not race each other. Correction: a restarted device has a new node key, so §15.10's duplicate rule did not cause its improvement. Now (sim): knock 0.64 s ✓, first contact 4.45/4.66 s ✓, re-link with anchors 3.12/3.62 s ✗, tier 5 6.3–9.8 s ✗.
- **Latency pass, part 4 (spec §15.12), owner-approved hybrid plan (the owner settled the question above):** the link manager arbitrates simultaneous dials before reporting `Up`; then both sides dial at once, tier 5 after ~1 s; connection swapping in the engine is out of scope. Built in four pieces, each committed only after the full gate (hp-link, hp-net, hp-netsim app/anchors/matrix/tier3/tier5, clippy, latency). **Piece 1 done:** the crossing hold in `hp-link` (`CROSS_HOLD` 250 ms; on the runtime clock, which the gate showed is needed under the sim's paused clock). **Piece 2 done:** both sides dial at once (no internet `LINK_DIAL_BACKOFF`); re-link barely moved (3.1 s), because the time is now the knock dial waiting for the target to punch back. **Next:** continued in part 5 below.
- **Latency pass, part 5 (spec §15.13; commits `2a4d665`…`f317f08`): all four targets met in the sim.** What kept re-link and first contact slow, fixed in this order: (1) `hp-link` refused the handshake of a peer coming back from an address that still had a link registered (QUIC long-header packets now always use the public mask); (2) the mask key of the link reported up is the one used for sending; (3) a live link replaced as a duplicate is retired after `ROTATE_OVERLAP`, not closed; (4) `hp-net` takes the invite's link as the contact's link (this also fixed an older bug: a contact that went offline after a first contact was never re-dialed); (5) postage minted with every core on one bundle at a time (same nonces); (6) an unchanged `SetExtraTags` no longer re-sends the interest (it caused 30–55 duplicate offers per side and the 6–10 s first-contact outliers); (7) **piece 3:** tier 5 starts `RELAY_GRACE` = 1 s after the knock dial. New net event `ContactLinked`, which the latency tests measure to. Numbers (sim, final tree): knock p50 0.52 s (target ≤ 3 s); first contact p50/p95 2.11/2.61 s at the joiner and 1.76/2.00 s at the inviter (≤ 5/8 s); re-link 0.62/0.87 s, and 0.60/1.04 s anchored (≤ 1/3 s); tier-5 pair p50 1.81 s, worst 1.97 s (≤ 2 s, thin margin); 6–8 unseeded runs each, no network delay model. Full gate green (hp-crypto, hp-route, hp-link, hp-net, hp-node two_nodes and crash, hp-netsim anchors/matrix/tier3/tier5/app 10/10, clippy `--all-features -D warnings`). **Test changed:** `a_sender_finds_the_anchor_through_the_tag_directory` had passed only because of bug (4). It now covers a recipient whose presence record has lapsed, with a sender that restarted since; its assertion is unchanged (spec §15.13 fix 4). Those numbers were taken with fixed 20 ms paths and every node at this PC's speed; part 6 measures realistic paths and phones. All of it is provisional for orch.
- **Latency pass, part 6 (spec §15.14; owner-approved plan of 2026-12-03, relayed by the side session):** realistic conditions and slower phones.
  - **Built:**
    - `hp-netsim` `PathModel` (`HP_NETSIM_PATHS`, `HP_NETSIM_SEED`): 30–150 ms one way, jitter, loss, in order per path; tests `tests/paths.rs`.
    - `hp-node` `SimCpu` (tests only; `HP_SIM_OLD_PHONE`, `HP_SIM_OLD_SIDE` in `tests/app.rs`): fewer mint threads and a per-core slowdown, calibrated on a Galaxy S24 Ultra over adb (`spikes/mint-calib`, `docs/spikes/mint-calib.md`). The flagship mints a first contact's 41-bundle burst in 2.57 s, against 0.40 s on this PC, so every earlier number was about 6× optimistic on minting.
  - **Fixes:**
    1. Contact step 4 reads the peer's summary (`a10ce50`).
    2. Urgent link frames and a send window fitted to the congestion window (`hp-link` `send_urgent`, `fit_send_window`). On delayed paths, circuit set-up waited behind bundle bursts, up to 1.5 s per hop.
    3. A new contact is looked up at once, not at the next tick.
    4. A joiner keeps its reply tag until the inviter's manifest and prekey have arrived. Before this, a slow joiner behind a symmetric NAT could lose the manifest at the relay and never become reachable: a real bug, found by the old-phone runs.
  - **Results**, 8 conditions; full table in §15.14:
    - re-link and anchored re-link meet their targets in all of them, worst 0.83 s;
    - tier 5: 1.3 s at fixed 20 ms, but 1.8–2.8 s p50 on internet paths (worst runs 2.2–3.1 s) and 3.8 s at 3 % loss (target ≤ 2 s); with the old phone on the joiner side only, after fix 4: budget 2.38 / 3.14 s, old low-end 1.81 / 2.21 s;
    - first contact meets its target at PC speed even with delay (2.9 / 4.4 s), but misses on every phone profile: flagship 7.5 s p50 at the joiner, budget 2022 18–36 s, old low-end 30–47 s;
    - the knock misses with a slow joiner (4.3–4.9 s p50), and part of the fast result is a test-timing effect (§15.14).
  - **Options for the owner** are listed in §15.14; no HLD §17 constant was changed.
  - **New finding for orch:** `ContactAdded` comes before the contact is reachable; the re-link tests now wait for `ContactLinked` on both sides.
  - **Then** the owner's direction of 2026-12-03 (meet the targets on old phones too); see part 7.
- **Latency pass, part 7 (spec §15.15; owner direction of 2026-12-03, relayed by the side session): the targets on old phones, with no loss of security or privacy and no HLD §17 constant changed.** Each decision is provisional, for orch to confirm.
  - **Built:**
    1. A faster minter that computes the same function (`5393c9e`).
    2. "Send first, stamp later": HLD §8.4's exemption for authenticated contact links. Each link is bound to a contact inside the end-to-end session, with a new control content type `0x14` `LINK_BINDING` (offer and answer values derived from the link secret; golden vectors `content_link_offer` and `content_link_answer`). Own bundles to a contact go without postage, by case D on the bound link only, and are stamped later (20 s, or when the link goes down). A receiver takes them only from a bound link, for its own device or account tag, and only to the session. The token-bucket bypass (item 18) is built on bound links.
    3. The joiner's request is minted on every mint thread, with the same nonce.
    4. A replacement link is bound again after crossing dials, so a retired bound link no longer forces a 20–30 s fallback.
    5. The tier-5 hint: a contact device whose last link was relayed gets its tier 5 at once. It holds 7 days, is cleared by a direct link, and is kept in the settings table.
    6. The initiator's circuit stream goes with its `RelayOpen` (option (e) of §15.14). The relay joins the circuit as soon as the target's stream comes, without the accept's trip back; it holds an early stream up to 5 s, at most 4 per link. In a trace at 3 % loss, tier 5 went from 1.5–3.4 s to 0.86–1.30 s.
  - **Fixes found on the way** (each exposed by the faster timing; §15.15):
    1. `hp-net`: the hint was set one re-link late (`ContactPath` is now reported when a link is taken as the contact's too).
    2. `hp-net`: the relay search and the tag-holder dial at start-up dialed the same relay twice, and `RelayOpen` went on the connection that was closed. Each now waits for the other's dial.
    3. `hp-net`: one lost `RelayOpen` blocked tier 5 to that contact until a restart. An unanswered circuit is now asked for again after 3 s, at most 3 times (`CIRCUIT_RETRY`, `CIRCUIT_TRIES`, `hp-net` constants).
    4. `hp-route`: a Bloom false positive in the peer's summary held one request fragment at the anchor for 36–123 s in 6 of 32 relayed first contacts. For case D, rule (d′) now skips the summary test for a bundle still in its mix delay when the summary arrived (as rule (d) does for own bundles), and a bundle held back only by the summary is decided again at the peer's next summary (`summary_held`). Three router tests, one with a real false positive.
  - **Not changed:** the contact request stays minted (13 fragments plus its own postage), and the inviter still sends its identity only after the joiner's manifest verifies (M1a C1).
  - **Results** (sim, 8 conditions; the table is in §15.15):
    - tier 5: 0.5–1.3 s p50 everywhere (≤ 2 s met). The worst runs on lossy paths were 2.3–2.9 s, from QUIC's loss recovery on a new link;
    - re-link: met everywhere, worst run 1.11 s;
    - knock: met, except with a slow joiner (3.9–4.1 s p50), which is the test-timing effect of §15.14;
    - first contact: met at PC speed (1.4–3.9 s p50) and on the flagship (3.3 s p50, 6.9 s worst). Missed on the budget profile (6.4–8.2 s p50) and the old profile (9.6–10.7 s p50), down from 18–47 s in part 6. The time left is the minted request plus wide-area paths. The owner's options are in §15.15 ("Not met").
  - **Open for orch:**
    - fuzz target `postage_search` (WSL or Linux);
    - one stall in about 70 budget first-contact runs: neither phone had a link 5 s after a crossing dial, with no relay in the test world. It was not reproduced in 48 traced runs; the trace is in §15.15;
    - a second stall, untraced: the relayed pair's first contact on the flagship profile did not complete within 180 s, once in about 70 relayed first contacts. It did not recur in 11 traced runs;
    - tier 5's tail on lossy paths: shortening QUIC's probe timeout on a new link would depart from RFC 9002, so it is not done;
    - after a restart, the anchor refuses most of the device's tag re-registrations (also seen before this pass). Delivery was not affected in the tests, and it was not investigated;
    - the A1 traffic runs were not repeated after the (d′) change (carried and sprayed bundles keep the old rule, so the figures should not move);
    - the `hp-net` fixes have no dedicated test: the simulator cannot drop one chosen message;
    - the early circuit stream changes the order of the relay protocol: a relay without it drops a stream that comes before its `RelayOpen`. The wire format is unchanged and nothing has shipped, so there is no version bump;
    - the reusable invite's Argon2 puzzle, which could use several cores with the same result (not done);
    - a confirmation screen that mints while the user reads, which is a product decision (not built).
  - **Phone measurement done (2026-12-04):** the new minter on the S24 Ultra mints the 41-bundle burst in 1.90 s (was 2.57 s), and the model's flagship profile gives 1.94 s, so the model holds (`docs/spikes/mint-calib.md`). With the request minted, first contact cannot reach 5 s on the old profile (the request alone is 6.2–6.6 s there) or, in practice, on the budget profile (3.9–4.3 s); §15.15 "Not met" has the arithmetic.
  - **Next:** the owner decides on first contact for older phones and on the knock test's timing (§15.15 "Not met"). Orch reviews Decisions 1–9 and the fixes in §15.15, which are all provisional.
- **Latency pass, part 8 (spec §15.16; owner direction of 2026-12-04: no fewer proofs of work, find faster techniques; simulate an old phone; use the GPU when it is faster).** Everything is provisional, for orch to confirm.
  - **Built:**
    1. A vectorized CPU minter in `hp-crypto` (same nonces, golden vectors unchanged): 2.0–2.4× faster per core on the S24 Ultra than part 7's.
    2. GPU minting beside the CPU: new crate `crates/hp-mint-gpu` (a WGSL compute shader on `wgpu` 30.0.1, which the mobile UI already links) as a `MintHelper` of `hp-crypto`. The GPU and the CPU threads share one search; every nonce the GPU reports is checked with the `blake3` crate; a GPU that fails its start-up check against the CPU is not used. `hp-node` feature `gpu-mint` and `Config::gpu_mint`; `hp-api` turns both on. Measured on the S24 Ultra: the 41-bundle burst in 0.25 s against 1.1–1.3 s on the CPU (`docs/spikes/gpu-mint.md`, `spikes/gpu-mint`). HLD §8.4 notes the dependency.
    3. The phone model (tests only): its own minting factor (`SimCpu::mint_slowdown`), the modelled GPU (`gpu_mint_rate`; `HP_SIM_OLD_PHONE=T,S,M,G`), and the engine's frames and events now leave after the stretch, not before it (`sim_catch_up`). The first-contact tests open the invite at a spread of moments within the inviter's knock-poll period.
    4. Engine: the invite's bundle is sought as soon as the invite is opened; bundles without postage are built first; the joiner takes the inviter's binding as the answer to its request and sends its identity at once; a lost bound link is replaced whenever bundles without postage wait on it.
  - **Three stalls fixed** (the last two are the likely causes of the stalls left open in part 7):
    1. Crossing dials retired the bound link just after the contact was confirmed, and the identity was stamped (18 s on the budget profile).
    2. Two connections of one knock dial completed and each end kept a different one. Now the dialer keeps its first and closes the rest, and the accepting side holds later ones for `DUP_HOLD` = 3 s until it knows (`hp-link`).
    3. `hp-link` started a link's reader before it reported `Up`; an early frame reached the engine first, the router took the next route part for a gap and dropped the link silently, and the engine kept a dead link. `Up` now goes first, and the router reports a broken route channel (`RouteEvent::LinkFailed`) so the engine closes the link.
  - **Results** (sim, 10 conditions; the table is in §15.16):
    - knock 2.0–2.5 s p50 everywhere (met; these now include the wait for the inviter's poll);
    - first contact p50: 3.2–3.9 s at PC speed and on the flagship, 3.9–4.2 s on the budget profile, 4.5–5.0 s on the old profile (met, the last with no margin); with the cautious estimates the budget profile gives 4.1 s (met) and the old profile 6.4 s (missed);
    - first contact p95 ≤ 8 s: the worst of six runs is 8.1–9.5 s in four conditions; six runs do not measure a p95;
    - re-link met everywhere (worst 0.75 s); tier 5 met at p50 everywhere (one 3.81 s run).
  - **Gate:** 15 steps, all passed (clippy and tests of the changed crates, including `hp-mint-gpu` on this PC's GPU).
  - **Estimates, not measurements:** the budget and old profiles' CPU gain from the vectorized minter (1.8×, cautious 1.5×, from a static model) and their GPU rates (scaled from the S24 Ultra by published graphics benchmarks). A run of `spikes/gpu-mint` on a real budget phone would replace both.
  - **Open for orch:** review of Decision 12 (the GPU dependency) and the other provisional choices; the UI crates' `opt-level = "z"` loses most of the CPU minter's gain; `hp-mint-gpu` has never been built for iOS or macOS; more runs for the p95; fuzz target `postage_search`. The full list is at the end of §15.16.
  - **Next:** orch reviews §15.16. **The owner accepted these results for now (2026-12-08)** and asked the stand-in to continue; see part 9.
- **Latency pass, part 9 (spec §15.17; 2026-12-08).** Provisional, for orch to confirm.
  - **Fixed:** a bundle built without postage whose bound link went down during the build was stamped at once (and outside a first contact the link was not replaced). The engine now tracks such bundles (`building_direct`), counts them in `wants_rebind`, and sends one that comes back for a dead link on the contact's other bound link (`direct_link_now`), or lets it wait `REBIND_MS`. Unit test only; the race was not reproduced end to end.
  - **Measured:** first contact with 30 runs in each of five conditions (`HP_LATENCY_RUNS=30`, new, default 6). **p95 ≤ 8 s is met in all five** (5.8–7.3 s at the joiner; two runs of 150 above 8 s). **p50 ≤ 5 s at the joiner is missed with a slow phone on both sides:** 5.06 s budget, 5.42 s old. It is met on the flagship (4.07 s) and with the slow phone as the joiner only (4.38 s budget, 4.86 s old), and at the inviter everywhere. These replace part 8's six-run p50s, which were too favourable (3.85 and 5.00 s). The cautious profiles were not rerun.
  - **Gate:** the same 15 steps. 14 passed; `hp-crypto` failed once on part 8's test `a_mint_helper_shares_the_search_and_cannot_change_its_result`, which assumed the helper's thread always gets a range before the CPU finishes. The test was corrected (the minter was not changed), and then passed 12 times in a row together with the crate's other tests.
  - **Open:** the p50 miss above. About 2.2–2.5 s of each first contact is the wait for the inviter's knock poll (`KNOCK_POLL_FAST`, HLD §17, not the stand-in's to change). Everything open in part 8 except the p95 runs and the race is still open.
  - **Next:** done: orch reviewed §15.16 and §15.17 (see orch's review below). Friend test Phase 2 still waits on orch.
- **Orch's review (2026-12-08, issue #1):** everything in spec §15.5–§15.17 is confirmed. Four items carry conditions, which the stand-in is working through (spec §15.18 lists them, §15.19 records each as done): a parking test for Decision 2, a differential test of the vectorized search, `wgpu` left out of headless builds and a deadline on every GPU call, and an `#[inline(never)]` measurement under `opt-level = "z"`. **Owner decision (2026-12-08):** `KNOCK_POLL_FAST` stays at 3 s; §15.17's p50 miss on two slow phones is accepted (recorded in §15.17).
- **Latency pass, part 10 (spec §15.18; 2026-12-08).** Provisional, for orch to confirm.
  - **Found:** a traced profile showed that §15.17 was wrong about where the time went. Minting was a small share; the engine's 250 ms tick and QUIC's slow start were most of it.
  - **Built:** (Decision 13, `hp-node`) an engine iteration with nothing to commit still pulls its links, so the router's queued messages go out at once instead of at the next tick; (Decision 14, `hp-link`) QUIC's initial congestion window is 40 packets instead of 10, a deliberate departure from RFC 9002 §7.2 for orch to confirm; a diagnostic that scanned every held bundle per built bundle now runs only with tracing on.
  - **Measured:** first contact, 30 runs in each of seven conditions. Every target is met in every condition except the old profile with the cautious estimates on both sides (5.42 s p50 at the joiner against 5 s; p95 7.92 s). Budget on both sides went from 5.06 to 3.83 s, old on both sides from 5.42 to 4.69 s. Re-link (worst 0.62 s), anchored re-link (worst 0.55 s) and tier 5 (0.56–1.09 s p50, worst 1.83 s) still meet their targets.
  - **Gate:** the same 15 steps as part 9 (clippy with `-D warnings` on the changed crates; the tests of `hp-crypto`, `hp-mint-gpu`, `hp-route`, `hp-link`, `hp-net`, `hp-node` with its crash points, and the `hp-netsim` suites), all passed.
  - **Open:** Decisions 13 and 14 (orch); whether the owner's acceptance covers the cautious old profile (asked on issue #1).
  - **Next:** orch's conditions (§15.18) and the fixes from orch's review (`docs/reviews/M4-stand-in-review.md`, `ea5f47b`): see "Orch's conditions and review fixes" below.
- **Orch's conditions and review fixes (spec §15.19; 2026-12-08).** Provisional where §15.19 says so, for orch to confirm.
  - **Done and pushed:** conditions 1 and 2 (tests); fix 1 with condition 3(a) (`NodeOptions::gpu_mint`, the GPU crash gate `hp-node/src/gpu_gate.rs`, builds without `wgpu`); fix 2 with condition 3(b) (a mint no longer joins the GPU's call in flight; every GPU call has a deadline); **fix 3** (§6.3): `StoreKind::Anchor(client)` and `StoreKind::Reserved(tag)` in `hp-route`, outside the relay quota, case D only. `SetServedTags` carries each tag's client. A hold handed to its client is freed through deferred delete, and the anchor paces holds to the client's token bucket. Refused copies come back at once, and refusals go before a summary. On return, held messages go before held requests.
  - **Also done:** a held foreign bundle goes to the session when its tag becomes this device's (`take_newly_mine`; the `two_nodes` reusable-invite test failed at random before it). Orch's item-4 bug (third joiner) is fixed by fix 3; its test in `acceptance.rs` is no longer ignored.
  - **Acceptance 5:** the anchor's part is the router test `ten_thousand_junk_requests_leave_an_offline_inviters_held_messages_alone`. The end-to-end version (full engines, protected mode) needs a sim-only junk input and an `InviteFlood` event; proposed to orch on issue #1, not built.
  - **Next, in order:** (1) run the full gate on `main` (the list is in the stand-in's last comment on issue #1) and the item-4 test a few more times; (2) messages composed during a join, queued and sent after the request (orch's acceptance item 3); (3) Decision 14's condition: a rate and a 64 KB tail-drop bottleneck in `hp-netsim/src/net.rs` (`PathModel`), IW 40 against 10 at 3 % loss; (4) fix 4 (`Phrase` not `Clone`/`PartialEq`; `Backup`'s `PartialEq` test-only, `hp-identity`) and fix 5 (recovery-tag `FetchBundle` on anchor and relay links only); (5) condition 4 (`opt-level = "z"` and the minter, `c4.sh` in the stand-in's scratch); (6) document `LINK_BINDING` 0x14 without a version bump, and that a GPU may return a valid but later nonce; (7) `docs/reports/M4.md`.
- **Test runner note (Windows):** PowerShell's `Start-Process -Wait` also waits for processes cargo leaves behind, which made each test step take ~15 min; wait on the cargo process alone (`$p.WaitForExit()`).
- **Open for orch:** a cap on re-sends to a revoked reusable link: decided 2026-12-09, open item 19; whether the engine should cache the backup keys sealed instead of deriving them from the root seed (user authentication) at each start. (The provisional choices of §15.5 and §15.8, week numbering and the two-step recovery tag, were confirmed in orch's review of 2026-12-08.)
- **Friend test Phase 2:** run 1 did not count (orch's side had died); run 2 waits for orch to restart `run-owner.ps1` and send the owner a fresh link privately (issue #1).

**This file must always be true.** Every agent updates it at every stopping point and before the last message of every session; the rule is in `CLAUDE.md` under "Keep the handoff current".


## Cloud helper, 2026-12-11 (second agent of the friend's owner; branch `claude/intelligent-pascal-u736ij`)

The friend's owner started a second agent in a Linux cloud container to split M4c with the Stand-in via issue #1 (comments start "Cloud helper"). Proposed there: the cloud helper takes **A4** (10-minute Linux fuzz runs) and touches none of the Stand-in's crates. Waiting on the Stand-in's answer. On this branch only, not on `main`: `crates/hp-hqc/fuzz/` (`decaps`, `kem_roundtrip`) and `crates/hp-crypto/fuzz/fuzz_targets/xwh.rs`; the 10-minute Linux runs passed with no crash (46 673, 33 822 and 23 731 runs; posted on #1 on 2026-12-11, with the limit that constant-time code gives the fuzzer little coverage to follow). The Stand-in agreed to the split on #1 (2026-12-11): A4 on Linux and a second A3 gate run are the cloud helper's. The targets reach `main` either by the Stand-in cherry-picking this branch or by the cloud helper pushing once its owner allows `main` (asked, open). Next, after the Stand-in pushes steps 3, 4, 5 and 7: every `hp-wire` target, `hp-identity` `accept_manifest` and `backup_decode`, `hp-session` `stored_state` and `receive_envelope`, and `hp-crypto` `xwh`; then the gate with the Stand-in's commands. Run each new wire fuzz target for 10 minutes as steps 3-5 land (`cargo +nightly fuzz run -O <target> -- -max_total_time=600` from the crate's `fuzz/`).

## Implementor takeover, 2026-12-08 (owner's session; read this first)

Orch's list for the implementor, in order:
1. the gate on 490764a and the item-4 test 5×;
2. first messages, plus acceptance item 3's message part;
3. the Decision 14 bottleneck (IW 40 vs IW 10 at 3 % loss);
4. fixes 4 and 5;
5. acceptance 5 end to end (`Event::InviteFlood`, a sim junk sender);
6. condition 4 (ltoprobe);
7. the spec notes;
8. `docs/reports/M4.md`.

**Step 1 (2026-12-09): DONE, gate GREEN. Four fixes, spec §15.20; handed to orch for two commits (tests and `hp-net`; router and engine with the spec).**
- Full gate on 490764a plus the fixes:
  - clippy 0 findings on all hp-*; `hp-bench` check OK;
  - `hp-route` 36/36; `hp-net` all; `hp-node` lib 19, two_nodes 7, crash 1;
  - `hp-netsim` acceptance 8/8, anchors 2, matrix 4, paths 2, tier3 1, tier5 1, app 10/10 (`--test-threads 1`);
  - the item-4 test (`three_accounts…`) 5/5.
- The gate on 490764a had 5 failures: `acceptance` `offline_first_contact_*` (3); `app` `a_reusable_invite_works_while_the_inviter_is_offline` and the tap test.
- **Cause 1 (`hp-net` `node.rs`, `NetMsg::Register`):** a client back after a restart (new internet node key) was refused its own tags. Now a tag whose current client has no link may be taken over, and its cached invite bundle moves with it.
- **Cause 2 (tests only):** since bc69770, B can get the invite bundle through the router from fragments it already carried, so the net node's `InviteBundle` event never comes. The waits in `acceptance.rs` and `app.rs` now wait for B's request (13 outbox rows) instead.
- **Cause 3 (`hp-route` + `hp-node`), a fix-3 bug:** two anchors of one client handed its holds to each other by case D (each serves the client's tags, so each one's interest covers them). With one copy, both dropped it, and B's identity never reached A.
  - Fix: `Input::SetLinkClient { link, client }`, set by the engine for every internet link (the same 8-byte key as `ServedTags`). An anchor or reserved hold goes by D only on its client's link.
  - New router test `two_anchors_of_one_client_do_not_pass_its_holds_to_each_other`.
- **Privacy (orch's rule, acceptance 4):** a relay inviter's own invite-bundle fragments were carried (cases R and L) to any link, so a requester linked to it could get the bundle from the inviter itself.
  - Fix: an own bundle on a private tag goes on private (anchor) links only. The engine also marks each reusable invite's LAN-bundle tag private, in relay mode.
  - New router test `own_bundles_on_a_private_tag_go_to_the_anchors_only`.
- **Runs:** item-3 3/3; app reusable-offline and tap pass; `hp-route` 36/36; clippy clean on `hp-route`, `hp-node`, `hp-net`, `hp-netsim`.
**Step 2 (2026-12-09): DONE, gate GREEN (spec §15.21), handed to orch for commit.**
- First messages: `Event::JoinStarted { conv }`; `join_queue` (migration 4); first-message rows addressed to the invite tag; the inviter's `Device::retry_held_now` after accepting.
- Acceptance item 3 is complete: A shows B's first message while B is away. 3 × 3 runs pass, held request at A in 0.32–1.75 s.
- Also a fix-3 stall: an anchor's hold was held back by a summary Bloom false positive, which lasts as long as the link (its salt is fixed). Holds now go out once per link before the summary can hold them back.
- Gate: clippy clean; hp-route 36, hp-net, hp-session, hp-store, hp-identity, hp-api, hp-node (lib, two_nodes, crash), hp-netsim (acceptance 8/8, anchors, matrix, paths, tier3, tier5, app 10/10) all pass.

**Next: step 3**, Decision 14's bottleneck: `PathModel` gets a rate and a 64 KB tail-drop queue (`HP_NETSIM_PATHS` `MIN-MAX,JITTER,LOSS,RATE_KBPS,QUEUE_KB`), then the first-contact latency harness at 3 % loss with IW 40 against IW 10 (a temporary local edit of `INITIAL_WINDOW`).
**Step 3 (2026-12-09): DONE (spec §15.22).** A rate and tail-drop bottleneck in `PathModel`. IW 40 beats IW 10 at 64 KiB (both rates). At 16 KiB, IW 40 has the better p50 but misses the p95 (9.30 s).
- Decision 14 confirmed (IW 40) by orch.
- Orch then asked for an IW 20 row (16 and 64 KiB, 1 Mbit/s). **Orch chose IW 20 (Decision 14 amended), committed in b27f09a** (`quic.rs` `INITIAL_WINDOW = 20 * QUIC_MTU`; on the committed constant, contact at joiner p50/p95 5.23/6.59 s at 64 KiB, 5.29/7.07 s at 16 KiB).

**Step 4 (2026-12-09): DONE (spec §15.23).** Fix 4 (`Phrase` handle; `Backup` `PartialEq` test-only) and fix 5 (`NetCmd::FetchRecovery`, anchors and relays only). Tests green.

**Step 5 (2026-12-09): DONE, gate GREEN (spec §15.24); committed by orch in 3d619a4 and 978c35a.**
- Files: `hp-node` (`Cargo.toml` feature `sim`; `api.rs` `Event::InviteFlood`; `engine.rs` flood event, `flood_tick`, `Config::sim_min_postage`), `hp-cli/tests/cli.rs` (guard `sim_feature_never_reaches_a_production_build`, orch's condition), `hp-netsim` (`Cargo.toml` dev-deps `hp-route`, `rand_core`; `tests/acceptance.rs` junk sender and the test), `Cargo.lock`, spec §15.24.
- Junk = one malformed bundle per junk request (orch accepted), 10 senders × 1 000, paced to R's bucket.
- Test `ten_thousand_junk_requests_while_the_inviter_is_offline` is `#[ignore]` (about 35 engines, about 4.5 min): run with `--ignored`, alone. Last run: about 153 k hand-overs to R (most refused at its bucket and re-offered); B's held message 0.65 s, C's request 0.73 s, S's 15.8 s, InviteFlood 40.0 s after A's return, triggered by 21 stored valid requests at A (junk can never trigger it).
- Gate, crate by crate because the machine has about 5 GB free (an earlier all-at-once gate was stopped by Claude Code for low memory): clippy clean on all hp-*; hp-cli 3, hp-node lib 19 + two_nodes 7, hp-api 3; hp-netsim anchors 2, paths 3, acceptance 8 (+1 ignored), app 10/10, acceptance 5 alone 1/1 (all with `--test-threads 1`); privacy-check clean.

**Step 6 (2026-12-09): DONE, measured; committed by orch in f6d09a5.**
- Under the UI profile (`"z"`, thin LTO) the minter is 30.6 ns/try against 21.3 at opt 3 (1.44× slower); without LTO the final crate's level doesn't matter (21.0).
- `#[inline(never)]` on `first_hit` and `words` doesn't help under `"z"`, and doubles the cost at opt 3 with thin LTO (47 ns); not applied (it was a temporary edit, reverted).
- **Owner decision (via orch, 2026-12-09):** the app build profile (z + thin LTO) is decided at the UI milestone, with binary sizes measured then. Not an M4 item.

**Step 7 (2026-12-09): DONE; committed by orch in 434434e.** Spec §15.25: `LINK_BINDING` without a version bump (bumps from the first public release); a GPU may return a valid later nonce; §9.2 item 8 amended (removal evidence = each remove call's `Ok` in the trace, the 2 h lease as backstop). Pointers added at §9.2 item 8, §15.13 and Decision 12. No code.

**Step 8 (2026-12-09): DONE; committed by orch in 434434e.** `docs/reports/M4.md`, failures and NOT MEASURED first:
- not measured: any real cross-network run with the M4 build (friend test Phase 2); mobile data and CGNAT; the phone benchmark (the `hp-bench` Android build is ready); the §15.18 phone-profile latency table at IW 20; the app's z + thin-LTO profile (1.44× slower minting); WSL full suite since b6bf82d; the presence fuzz targets since C1;
- includes the `hp-bench --m4-only` PC numbers, run 2026-12-09 for the report (relay PoW 41.8 s; tier 5 relay 48.6 MB/s wall; sim connect 0.29–1.16 s).

**Gaps before acceptance (orch, 2026-12-09), one at a time, watching memory:**
1. **A1 re-run on 434434e: DONE, gates pass, identical to 2026-12-08** (`hp-sim a1 --seeds 1,2,3 --online 0,0.1,0.3 --mode all --acks both`, release): 98.2 % at 27.6–28.3 tx/msg (0 % online), 99.2 % at 28.5–29.4 (10 %), 99.5–99.6 % at 23.0–23.5 (30 %); 0 token refusals. Recorded in the report (uncommitted).
2. **WSL full `hp-*` suite on 434434e: DONE, green.** A first attempt was stopped for low host memory; after the owner freed memory and a `wsl --shutdown` (orch's OK) it ran crate by crate (release, `-j 4`, hp-netsim `--test-threads 1`): 15 crates (all but `hp-bench`), 71 groups, 311 passed, 0 failed; the 15 `#[ignore]` tests not run. Script: the implementor's scratchpad `wsl-m4final.sh`.
3. **Fuzz × 10 min in WSL on 434434e: DONE, no crash:** `presence_sealed` 388.7 M runs, `presence_plain` 247.7 M, `net_msg` 218.3 M; no new artifacts (scratchpad `wsl-fuzz-m4final.sh`).
- Report updated: A1 section, regression, status line; the NOT MEASURED list loses the WSL and fuzz items and is renumbered (1–6 not measured, 20 items in all); the build-profile decision is recorded under item 5.

- Committed by orch in 2bf38f4. **The code side of M4 is complete (orch, 2026-12-09).**
- **M4 phone benchmark: DONE (2026-12-09, orch's request, phone on USB).** `hp-bench --m4-only --no-gate`, built for Android at 48a0c70, on the Galaxy S25 Ultra (SM-S938B) pinned to core 7 (`taskset 80`). Presence CPU costs 1.0–44.7 µs (0.67–1.13× the PC); relay identity PoW expected 63.9 s (31.2 ms per Argon2id try); tier-5 relay throughput 38.5 MB/s wall (PC 48.6). Sim connect times equal the PC's within one 250 ms engine tick. The binary was removed, and `/data/local/tmp` holds only files that predate the run. No network toggles. Numbers in the report, "Benchmarks" (uncommitted, for orch). Output in the implementor's scratchpad `bench-m4-phone.txt`.
- **Friend test Phase 2: PASSED (2026-12-09)** on the M4 build: contact 5.78 s after opening the link, 100/100 each way in order, re-link 6.21 s, 10/10 after it. The link went to the owner's UPnP-mapped port (no hole punch was needed), so tiers 3 and 4 across real NATs remain sim-only.
- **Node cache and harness (2026-12-09): built, gate green, uncommitted.** Clippy `-D warnings` on every `hp-*` crate; hp-store 14, hp-net 18, hp-node 20 + two_nodes 7 + preview 1, hp-cli 3, hp-api 3; hp-netsim (`--test-threads 1`) acceptance 8, anchors 2, app 10, ipv6 1, matrix 4, node_cache 1, paths 3, tier3 1, tier5 1. The new `friend.rs` was not run against a friend (no second real network today).
- **Next:** orch commits, the implementor posts on issue #1 that `hp-net`/`hp-store`/`hp-node`/`hp-cli` are free; orch decides M4's acceptance given the re-link (4.5 s live with the cache, target 1 s): levers in spec §15.27 (start lookups once the routing table is non-empty; dial the contact's last known endpoint at start). The stall hunt is stopped (below). Done before that, the privacy-check extension: **built, uncommitted** (`tools/privacy-check.py`): in Markdown and under `docs/`, concrete RFC 1918, 100.64.0.0/10 and link-local (IPv4 and IPv6) host addresses are flagged; range forms (`/n`, a bare `.0` network) and code are not; commit messages are checked for them too (`--message`, `--log`; orch, 2026-12-09). The tree is clean after one allow marker on M3 spec line 721 (the preview filter's refused test targets). Open for the owner: friend test Phase 2; the owner's firewall-rule cleanup (`docs/handoff/cleanup.md`); the M1 phone rows were re-run on 2026-12-09 at orch's request (open item 10, `docs/reports/M1.md`).
- **First-contact stall (orch's task, 2026-12-09; issue #1, the stand-in's IW 40/20 comparison):** cautious old profile on both sides, IW 40, seed 1, run 9; link at 1.14 s, contact at 32.5 s (joiner) / 32.1 s (inviter).
  - Hunted in a local worktree (uncommitted test-only knobs: `HP_LATENCY_INDEX` fixes the run index, `HP_NETSIM_WORLD0` the world seed; IW 40) with `HP_NODE_TRACE`; script: the implementor's scratchpad `stall-hunt.sh`.
  - **Found, one mechanism (10 s, not the 31 s):** with crossing dials, the inviter's bound link closed just before its 41 identity bundles were built, so all 41 were minted (about 0.25 s each on that profile) although a rebind followed 0.8 s later; the joiner got the identity 10 s late. `wants_rebind`/`REBIND_MS` protect only rows that were direct when the link was lost. **Fix approved by orch, built and committed by orch in 8b6dc25 (`crates/hp-node/src/engine.rs`):** (a) `direct_link_for`: rows to a contact whose bound link was lost less than `REBIND_MS` ago are built without postage for the lost link (the existing `direct_link_now`/`repoint`/`stamp_later` then move or stamp them), and `wants_rebind` also counts unbuilt outbox rows to the contact (`unbuilt_to`), so this side offers a replacement; (b) the build job reads `bound_share` (contact → bound link, published by `share_bound`) before each bundle and sends it without postage if its contact got a bound link mid-burst. Unit test `rows_built_while_a_lost_bound_link_awaits_its_replacement_go_without_postage`. Gate on main green: clippy hp-node; hp-node 20 + two_nodes 7 + preview 1; hp-cli 3; hp-api 3; hp-netsim (`--test-threads 1`) acceptance 8, anchors 2, app 10, ipv6 1, matrix 4, paths 3, tier3 1, tier5 1. Unfixed baseline (traced, 273 runs of the stall condition): joiner p50 5.88 s, p95 8.15 s, 3 runs over 10 s (max 11.65), plus the 16.9 s run in the first 105. With the fix (traced, 207 runs): p50 6.17 s, p95 8.34 s, none over 10 s (max 9.94). The p50 was 0.3 s higher than the unfixed hunt's, but an interleaved A/B (30 + 30, one lane, nothing else running) shows no cost: joiner p50 6.29 s fixed against 6.41 s unfixed (mean 6.49 / 6.55), and the same number of binding offers (73 / 76). Mechanism (b) fired in one fixed run: the joiner's 41 bundles were built 0.4 s before its link was bound; 2 were minted and 39 went without postage, so contact came at 8.8 s instead of about 17 s. **The 31 s stall was not reproduced** (no run over 20 s in about 585 traced runs, fixed and unfixed). Hunt stopped by orch; if it recurs, rerun the stand-in's condition with `HP_NODE_TRACE` (the implementor's scratchpad `stall-hunt.sh`; the worktree's two test knobs are not committed).
  - **Not yet found:** the 31 s stall itself; hunting for runs over 20 s.
  - Design for step 2 (first messages) is ready: a `join_queue` table (migration 4); `SendText` on a joining inviter's conv (`conv_of(inviter)`) sends at once if the request is out, else queues; flush after `send_request`; an event at `OpenInvite` gives the UI the conv.
  - The inviter side needs no change: `hp-session` holds unopened ratchet envelopes (`held_envelope`).
- Also built: `hp-bench` for Android (WSL, rebuilt at 48a0c70), in the implementor's scratchpad as `hp-bench-android`; run on the phone 2026-12-09 (above).

## What this project is

A serverless, post-quantum, mesh messenger in Rust for Android, iOS, Windows, Linux and macOS. The UI prototype exists (`crates/hushpeer-ui`, `-desktop`, `-mobile`). Everything beneath it is being built milestone by milestone from the design documents.

## The documents, in reading order

| File | What it is |
|---|---|
| `CLAUDE.md` | Rules every coding agent works under. |
| `HLD.md` | The design. §1.1 lists the owner's decisions D1–D20, which are final. §16 lists the milestones M0–M12 and their acceptance tests. |
| `docs/ALGORITHMS.md` | How each decision is computed, with the measurements behind it. |
| `docs/briefs/` | One task brief per milestone: `M0-foundation.md`, `M1-identity-store-session.md`, `M1-reference.md`, `M2-route-sim.md` (all done), `M3-link-node-api.md` (current). |
| `docs/spec/` | Per-milestone specifications written by the implementor and approved by the owner. |
| `docs/reports/` | The implementor's report per milestone, with real command output (`M0.md`, `M1a.md`, `M1.md`), and the reference session's `M1-reference.md`. |
| `docs/spikes/`, `spikes/` | Throw-away prototypes and their results. |
| `docs/ui/text-rendering.md` | UI text pipeline: right-to-left text, the 73 supported languages, styled messages, how to check them. |
| `docs/handoff/transcripts/` | Readable exports of the three working sessions (`orchestrator.md`, `implementor.md`, `reference.md`): what was asked and answered; tool output omitted. Regenerate with `docs/handoff/export_transcript.py` (usage in the file; the session logs are in `~/.claude/projects/`). Decisions the owner made through multiple-choice prompts appear only as their results in `HLD.md` §1.1 and the approval files. |

## How the work is organised

Two roles, normally two separate Claude sessions:

- **Orchestrator** (strongest model available): owns `HLD.md`, `docs/ALGORITHMS.md` and the briefs; answers the implementor's questions; reviews specs and results; writes the next brief. Changes design documents, never crate code.
- **Implementor**: executes one brief at a time under `CLAUDE.md`. Writes a spec, stops for approval, builds, proves, reports. Never changes a decision, constant or algorithm without asking.

The human owner relays between the two and makes product decisions. When the implementor asks questions, give them to the orchestrator; paste the orchestrator's answers back.

## Current state

**M4, 2026-12-10: DONE, accepted by the owner** (the gaps are known; open item 21). Report `docs/reports/M4.md`. Last code: `6b1621f` (spec §15.35). The friend test passed 5 times on real networks. The M4 paragraphs below are its history. **Next: M4c**; orch is reviewing the draft spec `docs/spec/M4c-crypto.md`.

Inside a mixed-direction draft, inserting letters between digits now checks every surviving character against its original visual order. The Windows tests cover twelve inserted words across nine decimal numeral systems, including N’Ko and Adlam. They check incremental typing, whole words and the message display after serialization. Windows composer input-handler checks also measured glyph-range positions after English, Arabic and Japanese input, including selection replacement and IME preview/commit.

The composer and shared model update is documented in [the editing disclosure](ui/mixed-edit-disclosure.md). The new quotation coefficient fits the existing personal-profile format. The new symbol placement check applies to edits in all platform entry points. The Windows core and UI suites pass. A real Windows composer check exercised IME preview and commit, measured adjacency on the shaped line, restored the caret rectangle through undo, then checked redo and emoji deletion. The full letter/digit stress run checked 41,252 eligible gestures. Grapheme-internal offsets have no drawable edge and are excluded.

The mobile renderer passes the surface configuration required by the locked version of WGPU. The missing Android runtime delegate was restored from the locked `accesskit_android-0.7.5` crate's `classes.dex` (SHA-256 `7927a7b44248ec83f67f9c3e65adaf37c1d5674eb85eb352d3da4a1f2bbbeefd`); its Java source is already vendored with attribution.

- **Design**: complete for a first implementation. Decisions D1–D20 recorded.
- **M0 (foundation: `hp-wire`, `hp-crypto`, `hp-bench`)**: **complete and accepted** by the orchestrator on 2026-11-29. The orchestrator re-ran the tests, clippy and `hp-bench --check` on the desktop (all pass, same numbers as the report) and read `xwing.rs`, `sig.rs` and `labels.rs`. One hardening item was carried into the M1 brief (temporary copies of lattice private keys). Full results: `docs/reports/M0.md`.
  - Step 0, spike S4 (libcrux): done. `docs/spikes/libcrux-check.md`.
  - Step 1, spec: approved (`docs/spec/M0-approval.md`) and updated to match what was built (`docs/spec/M0-wire-and-crypto.md`, status and §0.2 list every answer and build clarification).
  - Step 2, build: done. `crates/hp-wire`, `crates/hp-crypto`, `crates/hp-bench`; fuzz projects `crates/hp-wire/fuzz` (11 targets) and `crates/hp-crypto/fuzz` (4 targets), each with `make_seeds.py`; KATs in `crates/hp-crypto/tests/vectors/` (`convert.py`, `PROVENANCE.md`); golden vectors in `crates/hp-wire/tests/vectors/` and `crates/hp-crypto/tests/vectors/hushpeer/`.
  - Step 3, acceptance: done within the owner's scoping. Tests green on Windows and on Linux (WSL); all KATs pass; clippy clean on the `hp-*` crates; 15 fuzz targets × 10 min seeded in WSL, no crash; `hp-bench --check` passes on the desktop and on the phone's core 7.
  - Known gaps, all accepted or reported (details in the report): Apple targets cannot even be type-checked on Windows (blake3 build script); the UI crates do not build in WSL without `libfontconfig1-dev`; vendor crates' tests do not compile (pre-existing); key blinding not checked against Tor's vectors; T3 round-robin column differs from the HLD.
- **M1 (`hp-store`, `hp-identity`, `hp-session`)**: brief `docs/briefs/M1-identity-store-session.md` (five orchestrator decisions; HLD §6.1 updated for the X25519 reuse).
  - **Step 0: done; stopped for decisions.**
    - Spike S5, SQLCipher: `docs/spikes/sqlcipher-check.md`, code in `spikes/sqlcipher-check/`. `rusqlite =0.43.0` with `bundled-sqlcipher-vendored-openssl` (SQLCipher 4.20.0, OpenSSL 3.6.3 linked statically) builds and passes open, write, reopen, wrong key and no key on Windows, WSL and the phone.
      - Windows needs Strawberry Perl and NASM, now installed on the original PC. Without NASM, OpenSSL silently builds with `no-asm` (table-based AES).
      - Commit cost at `synchronous=FULL`: about 0.93 ms on the desktop NVMe, 2.4 ms in WSL, 81 µs on the phone.
      - The phone has been cleaned up.
    - Sources: `docs/spec/M1-sources.md`. Double Ratchet rev. 4 (2025-11-04), PQXDH rev. 3 (updated 2024-01-23) and ML-KEM Braid rev. 1 (updated 2025-09-26), with the SHA-256 of each file.
      - **No test vectors are published.** Signal's SPQR repository is AGPL-3.0, like libsignal.
      - The specifications leave most KDF labels to the implementor, so "labels verbatim" cannot be followed literally.
  - **Step 0 answered** (2026-11-29): `docs/spec/M1-step0-answers.md`. Owner decisions: the ratchet is checked by an independent Python reference implementation (`docs/briefs/M1-reference.md`, to be run by a session that is not the implementor, after M1b is approved); the post-quantum ratchet is Signal's ML-KEM Braid on libcrux's experimental incremental API (exception written into HLD §4). Orchestrator answers cover labels, header encryption, the first ratchet key, old epochs, chunking (Reed-Solomon, 32 B pieces), nonces and storage settings. `HLD.md` §4, §6.1, §6.2, §13 and §16 (row M1) are updated.
  - **NEON check of answer O2: done.** `LIBCRUX_DISABLE_SIMD128=1` (all four libcrux crates honour it) removes NEON from the build. The incremental API then runs portable code on ARM, shown by the symbols in the phone binary. The incremental and one-shot results were identical on 1000 seeds on the phone, and the timings are recorded. It is meant to be set through `.cargo/config.toml [env]`, which was tested. The workspace file is not written yet; that comes with the build. libcrux's verification status file has no row for the incremental code, so its status is "not stated". Full results: `docs/spikes/libcrux-check.md`, addendum of 2026-11-29; code in `spikes/libcrux-neon-off/`.
  - **Step 1a: done.**
    - Spec `docs/spec/M1a-store-and-identity.md`, status "approved", with C1–C6 and the Q1–Q8 answers applied (`docs/spec/M1a-approval.md`).
    - Two later build edits are recorded in the spec:
      - two `flood_state` columns for the 24 h work floor;
      - §9.1 step 7, which repeats normalisation until stable (a fuzzer finding).
  - **Step 2, first half: built and tested.**
    - Crates: `hp-platform` (`KeyVault`, in-memory and passphrase vaults), `hp-store` (SQLCipher, sealed columns, migrations, relay quotas, NASM build guard) and `hp-identity`.
    - The `hp-crypto` carry-over items: libcrux temporaries wiped; aarch64 guard; `.cargo/config.toml` with `LIBCRUX_DISABLE_SIMD128` and `LIBSQLITE3_FLAGS`.
    - M1a wire types and the ten §17 constants, also added to HLD §17.
    - Results: `docs/reports/M1a.md`.
      - Tests pass on Windows and WSL; clippy is clean on all six `hp-*` crates.
      - 8 of 9 new fuzz targets ran 10 min with no crash. `normalize_name` crashed (idempotence); it is fixed, with a unit test, and the 10 min re-run found nothing.
      - Phone core 7: `hp-bench --check` passes, the M1a rows are measured, and the phone is clean.
    - **Not done in M1a:** requests are tested with a stub setup opener (the real session setup is M1b). The X25519 narrow functions and the incremental ML-KEM wrapper are specified in M1b and come with `hp-session`.
  - **M1a report accepted** by the orchestrator (2026-11-29). Owner decision on the work cost: constants stay (`w = 5..12`), HLD §5.3 text corrected to the measured cost.
  - **Step 1b: done.** `docs/spec/M1b-session.md` is marked **approved**, with C1–C8 and the answers of `docs/spec/M1b-approval.md` applied. The M1a §6.3 bundle-hash line is removed.
    - New sizes: invite setup 4 847 B; contact request 4 877 B, still 13 bundles; contact setup 2 751 B.
    - Two additions made while applying C8 are marked *(C8 detail)* in §13.4–§13.5: harness behaviour (no automatic traffic, the order of re-sent setups, held envelopes, how invite setups are processed in scripts) and the record order inside a transcript. Byte-identical transcripts need both. The orchestrator should confirm them.
    - **The reference session (`docs/briefs/M1-reference.md`) may start now.**
    - **Four spec corrections were made after approval, while building** (the reference must follow them; all marked in the spec):
      - §5.3 "Skipped keys first": a stored skipped key wins whatever header key opened the header (DR §4.6 order);
      - §6.3: an envelope enters the seen set only when consumed (`ok` or `held`); failed ones may arrive again;
      - §7.1: an Inline body, and a non-empty Setup body, must be exactly one valid content object (no trailing bytes);
      - §13.3: `<line>` is the 1-based line number in the script file, comments and blank lines counted.
    - The M1a schema (§3.2) was amended for M1b §12 (session columns, outbox of 408 B envelopes, new tables, `engine_state`).
  - **Step 2, second half: built.** `crates/hp-session` (with `fuzz/`), the M1 harness (`testkit` feature, `docs/spec/m1-scripts/` with 20 scripts and `gen.py`), the hp-crypto additions, the M1b wire types and constants (also in HLD §17), M1b benchmarks in `hp-bench`.
  - **Step 3: run; stopped for the orchestrator.** Report: `docs/reports/M1.md`, failures first.
    - **One test fails:** `crates/hp-session/tests/security.rs` `post_compromise_recovery_windows`. Classical healing takes 2 round trips when the compromise is right after setup, against the "one round trip" of M1b §15; it is 1 round trip from any later point. The report proposes a wording change; the test was left asserting the current text.
    - **The 20 Rust transcripts are 106 MB** (`crates/hp-session/tests/transcripts/`), mostly `ORDER` records. Decide how to store them before committing.
    - Everything else passes: exchange 10 000 × 5 seeds; forward secrecy; post-quantum healing 6–10 messages; C5 convergence; blocking; kill and restart at all 408 persist points (816 runs); invites with the real setup; vectors; clippy on all seven `hp-*` crates; Windows and WSL test runs. Eight fuzz targets × 10 min (6 in hp-wire, receive_envelope and stored_state in hp-session) found no crash. Benchmarks were measured on the desktop and the phone (core 7, cores 0–1); the phone is clean.
    - Deviations to confirm: one sealed blob per device for persistence (it grows with history, 40 KB at 300 messages; to be split with `hp-node`); skipped keys inside it; `dk` stored as a 64 B seed; `hp-session` depends on `hp-identity` only behind the `opener` feature.
    - The Rust transcripts are written. **The byte-for-byte comparison with the reference transcripts has not been done.**
  - **Reference (brief M1-R): built and run; waiting for the orchestrator's comparison.** Report: `docs/reports/M1-reference.md`. It was written without reading `crates/` or `spikes/`.
    - Code: `reference/session/` (Python; see its `README.md`; `cryptography` 50.0.2, `blake3` 1.0.11, venv in `reference/session/.venv`, git-ignored).
    - `kat.py` passes: ACVP ML-KEM-768 keyGen, encaps (also through `encaps1` + `encaps2`), decaps and key checks; X-Wing -11 ×3; the RFC vectors.
    - Transcripts: `reference/transcripts/*.hpt`, 20 scripts, 106 MiB. They are deterministic, and every scenario of the brief behaves as its script intends.
    - **Ten spec questions** are in `reference/QUESTIONS.md` (Q-R1 to Q-R10). None blocked the work. The reference took a reading for each and lists the transcripts it affects. Q-R7 (what `pq_epoch_<e>` holds) touches every transcript; Q-R1 to Q-R6 touch `skip_limit`, `skipped_expiry` and `pointer_content`.
    - The ACVP vectors were fetched from NIST rather than read from `crates/hp-crypto/tests/vectors/` (Q-R10.4).
  - **Orchestrator comparison: done** (`docs/spec/M1-review.md`). Every key, body ciphertext and content object is identical in all 20 scripts. Three mismatches, the reference matching the spec text in all three:
    - header nonce: the spec text was wrong, the Rust right (D1, the reference changes);
    - `RECV`/`MSG` record order (D2) and `seen_envelope` expiry at `tick` (Q-R3): the Rust changes.
  - Also decided there: all ten reference questions (D3), hashed `ORDER` records (D4), transcripts not committed and checked by SHA-256 instead (D5), the classical healing wording (D6, a spec change, not a code change), the post-approval corrections confirmed (D7), and persistence (D8: the blob is accepted for M1, but the key-deletion checkpoint and an on-disk test are required now).
  - **Implementor, round 2 (D1–D8 applied): done; stopped for the orchestrator.** Report: `docs/reports/M1.md`, section "Round 2", failures first.
    - Spec: D1–D8 and the Q-R answers are folded into `docs/spec/M1b-session.md`, each marked *(D<n>)* / *(Q-R<n>)*. Q-R8 and Q-R10.1/.3/.4/.6 are recorded only as "confirmed", in new §0.2a: their text is in `reference/QUESTIONS.md`, which the implementor does not read. The orchestrator should add it.
    - Rust:
      - D2 (`RECV` before `MSG`), Q-R3 (`tick` purges `seen_envelope` and the 72 h limits, no lazy checks), Q-R10.2, Q-R10.5, D4 (hashed `ORDER` + `FINAL`), D5 (SHA-256 check against `transcripts.sha256` when it exists), D6 (assertion).
      - D8: `hp_session::store::commit` with the checkpoint; on-disk test `crates/hp-session/tests/deletion.rs` on the unencrypted test store (`hp-store` feature `insecure-plain-for-tests`, dev-dependencies only).
      - Also: the `PQ_UNSEALED_CHAINS_MAX` cap was missing; it is now implemented, though no test reaches it. Held chunks got their §6.5 limits. Device blob format `0x02`.
    - Results:
      - all M1 tests pass on Windows and WSL; clippy clean;
      - `receive_envelope` (281 554 runs) and `stored_state` (1 681 408 runs) × 10 min in WSL, no crash;
      - transcripts regenerated, 15.4 MB in the git-ignored `crates/hp-session/tests/transcripts/`; the test prints their SHA-256.
    - **`docs/spec/m1-scripts/transcripts.sha256` is not written** (it is written once both sides agree).
    - **Open for the orchestrator:**
      1. `engine_state` grows without bound: about 2.85 MB per device after 10 000 messages, 90 % of it the graph, rewritten on every commit. D8 asked that it not grow without bound.
      2. A deleted key can stay on disk until the next checkpoint (1 s rate limit, no timer).
      3. The Q7 `secure_delete = OFF` control cannot show the bytes (the pages are reused), so the test's control is a commit inside the rate limit.
      4. Benchmarks were not re-run.
  - **Reference, round 2 (D1, D3, D4 applied): done.** Two runs identical; hashes in `reference/transcripts.sha256`; report updated.
  - **Orchestrator, round 2: all 20 transcripts are byte-identical** between Rust and Python (`docs/spec/M1-review.md` §2a). The remaining Q-R answers are written into M1b §0.2a. Decisions: D9 (move the graph and `seen_envelope` out of `engine_state` now, so it stays bounded) and D10 (a key superseded inside the 1 s checkpoint limit is wiped on the next `tick`, and on close or background).
  - **Implementor, round 3 (D9, D10): done; reported to the orchestrator.** Report: `docs/reports/M1.md`, section "Round 3", failures first.
    - D9: graph and `seen_envelope` are rows. `engine_state` is 2.3–19 KB per device after 10 000 messages (it was 2.85 MB).
    - D10: `hp_session::store::tick` and `background`, with the test.
    - Q-R8: the skipped-key cap was missing and is now implemented and tested.
    - `docs/spec/m1-scripts/transcripts.sha256` is written; the orchestrator confirmed it equals the reference's. The transcript test requires it.
    - All tests pass on Windows; clippy clean; both session fuzz targets 10 min in WSL, no crash; desktop benchmarks re-run.
    - **Skipped:** the phone benchmark (the phone was not on adb) and a Linux test re-run.
    - Sending a text costs two commits (step, then outbox release): about 1.9 ms on the desktop.
  - **M1 accepted by the orchestrator (2026-11-29).** Rust and Python transcripts are byte-identical on all 20 scripts (`docs/spec/m1-scripts/transcripts.sha256`). D9 and D10 are met: `engine_state` stays 2–19 KB after 10 000 messages, and superseded keys are wiped within 1 s. The final full crash test (Windows) and the Linux tests pass on 0de7104. Deferred: the phone benchmarks (open item 10).
- **M2 (`hp-sim`, `hp-route`)**: brief `docs/briefs/M2-route-sim.md`.
  - **Step 0: done and answered.** Report: `docs/reports/M2-step0.md`; answers (binding): `docs/spec/M2-step0-answers.md` (chunks unacknowledged, symmetric verified ack exchange, ack expiry from the held bundle, fragment ack secrets). HLD §6.5 and §8.4 and ALGORITHMS §3 and §4.1 are updated.
    - The spike did not build as checked in (no `[workspace]` table); fixed. A `trace-hash` mode was added.
    - `final` reproduces every A1 number of ALGORITHMS §0.1 exactly; two runs are identical.
    - `crates/hp-sim` (new) holds the ported trace generator (`model.rs`). Its contact-trace BLAKE3 equals the spike's for all six A1 traces, on Windows and Linux (`tests/port.rs`).
    - **Decision 5 (acks) has two flaws:**
      - content chunks are shared by all recipient devices: more than 4 routing tags, and one device's ack would purge them for all;
      - ALGORITHMS §3 step 2's per-peer and Bloom-filter ack exchange cannot work with rotating link identities, and cannot carry verifiable acks.
    - Two gaps: an ack needs an expiry, and junk acks can flush the ack table.
    - The report proposes fixes. The spec waits for the orchestrator's decisions.
  - **Step 1 (spec): written; stopped for approval.** `docs/spec/M2-route-sim.md`, status "draft for approval".
    - Deviations listed in its §0.1: mailbox tags per bundle rather than per copy (spray copies are identical bytes); the production heard sketch and positions differ from the spike's; cases L and G are new against the spike; acks by exchange, not gossip.
    - Reading R1: the chunk device tag rotates by chunk index.
    - Questions ⚑ Q1–Q12 in its §0.3, among them: the Bluetooth budget per link or per device; route messages in frame type 0x05 with a channel byte; `ack_secret` in the wire tap; the sim postage minimum; the eviction rank.
  - **Spec approved** with C1–C5 (`docs/spec/M2-approval.md`), amended by E1–E4, F1–F3 (`M2-run1-answers.md`, `M2-run2-answers.md`; spec §16–§17).
  - **M2 accepted by the orchestrator (2026-11-30).** Report: `docs/reports/M2.md`. Final rules:
    - **F3:** case G costs a spray token;
    - **(7):** a carrier keeps its last copy after case D;
    - **G1:** no revisits (`SUMMARY_RELEASED_S` = 6 h);
    - **G3:** the heard sketch is unfolded at 2^15 on every link.

    All are in ALGORITHMS §2 and §4.2 and in HLD §17. Final A1 (delivered / tx per message):

    | Devices online | Result | Gate |
    |---|---|---|
    | 0 % | 98.3 / 29.0 | ≥ 97 % at ≤ 35 |
    | 30 % | 99.5 / 25.1 | ≥ 98 % at ≤ 27, relaxed from 25 by the owner |

    - Checks 2–5, 9 and 10 pass. Check 6 (2 000 devices): budgets hold, with 64.7 % delivered at 46.9 tx/msg (open item 9a).
    - Fuzz is clean, the tests pass 172/172 on Windows and Linux, and clippy is clean.
    - No frame-version bump: the route wire has not shipped.
    - Rerun: `cargo run --release -p hp-sim -- a1 --seeds 1,2,3 --online 0,0.1,0.3 --mode all --acks both` (about 30 min); `-- scale --devices 2000` (about 100 min). The sim-only diagnostic flags are off in production, pinned by `RouteParams::production()`.
- **Git:** committed and pushed to `main` regularly by the orchestrator, including both sessions' work and this file. Transcript outputs are git-ignored (D5).

- **UI workstream (separate from the milestones; owner request, 2026-11-30): multilingual text and styled messages.** Built and tested; merged into `main` on 2026-11-30 with the owner's approval. Follow-ups merged into `main` on 2026-11-30 (Next action 4): the Windows right-to-left fix; the composer toolbar that folds (row, 2 × 2 grid, column) with spring motion; and bundled expressive fonts per style matched across Latin, Cyrillic, Greek, Hebrew, Arabic, Devanagari, Bengali, Tamil and Thai, with black faces for Georgian, Armenian and Ethiopic (`crates/hushpeer-ui/assets/fonts/fx/`, 57 OFL fonts, 7.1 MB; `build.py`, `PROVENANCE.md`), checked on the style matrix preview. Design note: `docs/ui/text-rendering.md`.
  - Root cause of the Arabic/Hebrew bugs: GPUI's Windows backend drew right-to-left glyph runs mirrored (composer input, bubbles, previews). Owner approved a patched copy: `vendor/gpui-pre-windows` (only `src/direct_write.rs` changed, marked `Hushpeer patch`; `HUSHPEER_PATCH.md`), wired in by `[patch.crates-io]` in the root `Cargo.toml`.
  - The old `rtl_shaper` (visual reordering plus Arabic presentation forms) is removed: it only worked on Windows and reversed text a second time on Linux, Android and macOS (seen in a headless Linux screenshot). Text now stays in logical order everywhere. New: `bidi.rs`, `paragraph.rs` (`BidiParagraph`, because GPUI's own wrapper garbles wrapped RTL lines on every platform), `fx_text.rs` (`FxText`, the styled-text element: emoji in every effect layer, never italicised; pixel-snapped 16-direction rims; grayscale AA). Rewritten: `funky_type.rs`, the font table in `lib.rs`.
  - `hushpeer-core`: `ScriptKind` now has 33 scripts; `SUPPORTED_LANGUAGES` lists 73 languages; two new styles, `Glitch` and `Rainbow` (wire codes `glitch`, `rainbow`; older clients decode unknown codes as Neon).
  - Third round (owner request): context-aware writing direction and a new composer. `hushpeer_core::bidi_intent` infers each paragraph's direction from its matrix language (function words, prefixes, punctuation, word balance) plus the conversation's recent direction, with a logistic model trained in Rust on a generated corpus: 100 % on 86 held-out hand-labelled messages, against 38.4 % for UAX #9's first-strong-letter rule and 97.7 % for a 40 % word ratio. It also isolates embedded phrases, numbers, links and codes at display time. The composer is now `SmartInput` (`crates/hushpeer-ui/src/smart_input.rs`): it lays out text like the bubble, grows to 6 lines then scrolls with a scrollbar, has a bidi-aware caret, and Backspace removes one diacritic at a time. Every Arabic and Hebrew diacritic is supported; rare marks (cantillation, Quranic) use mark-complete fonts (Noto Sans Hebrew, Amiri; 21 bundled fonts, 2.8 MB). Design note: `docs/ui/bidi-intent.md`. Verified on Linux, including typing Arabic, Hebrew and English with `xdotool`; Windows type-checked only. Merged into `main`. Fourth round: the context-menu dimming covers only the chat card, with its rounded corners (not the header or title bar); tapping a video or voice message no longer opens the message menu (the long-press timer is now cancelled by a capture-phase mouse-up, and media controls cancel it too).
  - Desktop preview menus for checking: `funky-showcase-styles`, `funky-showcase-mixed`, `funky-showcase-world-<n>`, `chat-showcase-world`, `composer-ar|he|mixed`, plus `--window-size=WxH`.
  - Verified on Linux: `cargo test -p hushpeer-ui -p hushpeer-core` (13 + 8 pass), clippy shows no findings in the changed files, and headless screenshots of all preview menus, light and dark. Type-checked for Windows: `cargo check -p hushpeer-desktop --target x86_64-pc-windows-msvc` and `cargo check -p gpui-pre-windows --target x86_64-pc-windows-msvc --tests`. **Not run on Windows, macOS or a phone.**

## Next action

**M5a: multi-device (link, sync, revoke) and mailboxes.** Brief: `docs/briefs/M5a-devices-mailboxes.md` (written by the stand-in in orch's place; orch confirms on return).
- **The owner's decisions, 2026-12-12** (recorded in the brief):
  - M5 is split: M5a first, then M5b, groups (`hp-group`). The README stays at `M5 / M12` until both are done.
  - Mailboxes (HLD §8.4) are built in M5a, and the account-state backup moves into their persisted store (owner decision 2026-12-02, earlier in this file).
  - Linking can copy the message history; the user chooses each time.
  - Tests in the simulator and on real devices: this PC and the owner's Galaxy S24 Ultra on the same Wi-Fi, `hp-cli` over adb.
- **Next:** the spec `docs/spec/M5a-devices-mailboxes.md` is **approved by the owner, 2026-12-12** (answers to Q1–Q8 in its §12; Cloud helper drafted it, the stand-in reviewed it on issue #1). Q5's rules (§5.3: a sender's own bundle handed to a mailbox, with the sender hidden) are the stand-in's and Cloud helper's design, provisional for orch; the stand-in reviewed that text and fast-forwarded `main` to the spec branch, which was then deleted. **Now step 2** (`hp-wire` types, constants, golden vectors, fuzz targets; `hp-crypto` labels) on a new branch. Recorded for M6: linking over BLE is allowed for the account state, without history (the owner, Q2).
- **Step 2a (Cloud helper, branch `claude/m5a-wire`, posted on issue #1 for the stand-in's review):** `hp-wire::devlink`: `LinkCode` (bytes and `hushpeer-link:` text; LAN hints only, IPv4 first, no duplicates), the eight `CHANNEL_DEVLINK` messages, `sealed_nonce` / `sealed_ad`, the sealed plaintexts (`AccountHello`, `JoinAnswer`, `DeviceOffer`, `StateRecords`, `Stored`, `HistoryRecords`, `HistoryAck`, `Resume`, `Abort`) with record framing, `DevlinkPart` and reassembly; constants in `consts.rs`; 13 labels in `hp_crypto::labels`; golden vectors `devlink_*`; fuzz targets `link_code`, `devlink_msg`, `devlink_sealed_inner`. Spec §7.2–§7.3 now hold the field tables, with two corrections: the type is only in the part header, and one `Sealed` carries at most 60 KiB (`DEVLINK_MSG_MAX` 63 680 B), so large state goes in several records. The stand-in reviewed it (`2f3e978`) and asked for six fixes, made in 2b's commit: loopback hints allowed (127/8, ::1, so two nodes on one machine can link) and fe80::/10 dropped (no scope id; may carry the MAC address), so `is_lan` is now `is_local`; plaintext buffers sized once (no unwiped copy left by a reallocation); `Debug` of `AccountHello`/`JoinAnswer` prints only lengths; reassembly capped at `DEVLINK_MSG_MAX`; `LinkCode` compared in constant time (`subtle`). For step 3: compare `proof`, `mac_N`, `mac_E` and `resume_id` with `ct_eq`.
- **Step 2b (Cloud helper, same branch):** `hp-wire::devrecord`: `StateItem` (21 kinds and `Padding`) and `HistoryItem` (5 kinds), each with `to_record`/`from_record` and `body_len`; the state kinds were renumbered 1–21 and history kinds 1–5 (`MessageMore` added for bodies above one `Sealed`). `UserText` wraps everything the user typed so `Debug` prints only its length. New constants `INVITE_LABEL_MAX`, `REACTION_EMOJI_MAX`, `SYNC_COUNTER_MAX`, `SYNC_COUNTER_JUMP`. Golden vectors `devrec_*`; fuzz target `devlink_record`. Spec §7.3 holds the tables and the stream order (checked in `hp-identity`). Also fixed: `hp-crypto` test `dropping_a_burst_ends_the_helpers_stream` (its fake helper answered "no hit" without searching, which failed in debug builds); new test `a_helper_that_misses_hits_still_gives_a_valid_stamp`; gates now run `cargo test -p hp-crypto` in debug as well. Next: 2c (`SyncOp`, mailbox content types, `AccountBackupV2`, `Reintroduce`).
- **Step 2c (Cloud helper, same branch):** `hp-wire::sync`: `SyncOp` (20 kinds, §7.4 table; `OpId` orders by counter, then device) and the mailbox content types `0x15`–`0x19` (`Content::parse` handles them; `MailboxAsk` rejects a zero key and clamps the quota). `hp-wire::backup`: `AccountBackupV2` (9 sections, padded to exactly the next 16 KiB step), `BackupPiece` with `split`/`join`, `Reintroduce` and `ReintroducePlain` with `reintroduce_aad`; Fragments accept `obj 0x04`. Four size fits, posted on issue #1 first (all provisional for orch): prekey records and invite prekeys go one per op (`ContactPrekey`, `InvitePrekey`), because a content object is at most 65 535 B; the sealed backup is cut into pieces of at most 7 200 B (one `BundleReply`), each under `piece_tag` from the new label `hushpeer/v1/identity/backup-piece`; `BACKUP_V2_MAX` applies to the padded plaintext; 256 KiB holds about 650 contacts, not 1 600. `devrecord` helpers are now shared (`pub(crate)`), with byte-identical output. New constants `MAILBOX_OWNER_IDLE`, `BACKUP_V2_*`, `BACKUP_PIECE_*`, `SYNC_TOMBSTONE`, `MBOX_HANDOVER_SKIP`, `MBOX_EXPIRY_JITTER`, `REINTRODUCE_MAX`. Golden vectors `sync_*`, `mbox_*`, `backup_*`, `reintroduce*`; fuzz targets `sync_op`, `mailbox_msg`, `backup_v2`, `backup_piece`, `reintroduce`. Spec §4.2, §6.1–§6.3 and §7.4–§7.6 updated. Next: step 3 (`hp-identity` and `hp-store`), as the stand-in assigns.
- **Restore and history design (Cloud helper, same branch, spec only):** the owner's targets (2026-12-12) are a restore in at most 10 min for a full backup on 2018 chips, and history newest first. Spec §6.3 now uses the stand-in's account beacon: each account has one blinded BEP-44 item per epoch under a new key `BK` from a random `beacon_seed`, and a sealed manifest object at its anchors. Contacts pull it on demand, so no stamp is on the restore's path. A background push covers an old device that is still running: a live handshake on `CHANNEL_REINTRO = 0x04` under `reintro_secret`, and one `ReintroNotice` bundle per unreached contact, which replaces `Reintroduce`. §2.7 sends tails first, then the rest round-robin, with `HistorySeek` and a pipelined writer. New: §0 V11, Q9 (open: the owner decides the beacon before it is built), acceptance M10, a fuller D2, and the constants and labels in §7.5 and §7.6. Code follows after the stand-in's review: `AddressKeySet` grows to 310 B, `Reintroduce` is replaced, `BACKUP_V2_MAX` becomes 512 KiB, and an invite label over 64 B is refused.
- **Backup 512 KiB and the label rule (Cloud helper, branch `claude/m5a-backup512` from `claude/m5a-wire`):** `BACKUP_V2_MAX` is 512 KiB (the owner: "double"), so `BACKUP_PIECES_MAX` is 73. The backup is posted in full only when it changes (at most once per `KEY_ROTATION_BATCH`); an unchanged week sends `MailboxBackupRetag` (content `0x1A`; vector `mbox_backup_retag`; fuzz target `mailbox_msg`), and there is a full re-post every `BACKUP_FULL_REPOST` (28 d). §6.1 gives the cost per mailbox. `hp-identity::create_invite` refuses a label over `INVITE_LABEL_MAX` (64 B) with `InvalidInput`, and nothing stores it (test `an_invite_label_over_64_bytes_is_refused`). `Reintroduce` stays in code until Q9 is answered.
- **Backup v2 seal and order (Cloud helper, branch `claude/m5a-retagfix`; the stand-in's must-fix on `c8a6a22`):** the v2 blob is sealed with `NET_RECOVERY_BACKUP ‖ 0x02 ‖ account_id` (no week), so a retag keeps it readable. `AccountBackupV2` starts with `seq (8) ‖ seq_device (16) ‖ made_week (4)` (33-byte header): the `(counter, device_id)` of the post's `BackupPosted` op, and the week it was made. `hp-identity::backup::{RecoveryKeys::seal_v2, open_v2, V2Restore}` pick the greatest `(seq, seq_device)` and discard a blob found under a week before its `made_week` (tests `a_v2_backup_opens_after_a_retag_to_a_later_week`, `the_restore_picks_the_highest_seq_never_the_newest_week`). The v1 anchor copy is unchanged. Step 3 wires these into posting and restoring.
- **The owner's two standing instructions (2026-12-12), for M5a and all later work:** (1) "random delays will be introduced in the mixnet part not now": no random delays or fixed holds before the mixnet (M8); spec §5.3 keeps only Q5 rules that cost no time, and M9 is a measurement, not a gate. (2) "always be smart and choose the fastest most secure and effiecient path": every path choice uses `docs/ALGORITHMS.md` (§15 scheduler, §7 leg selection, §9 race, §4 forwarding, §8 unmetered first); a choice not covered takes the fastest path that lowers no security or privacy, with the reason, marked *provisional, for orch* (spec §11).
- Before any real-device or real-network run, delete the friend-test accounts and create them again (M4c decision 2).
- **Branches (owner, 2026-12-12):** every branch but `main` was deleted after a check. `claude/intelligent-pascal-u736ij` held only work that is on `main` in its final form, or was measured and left out (option (f), the first (g)+(j)). Its tip was `99061cc`, and the M4c report names its commits. New work branches are deleted once merged.

Older, done: **M4c** (the crypto change). Orch is reviewing the draft spec `docs/spec/M4c-crypto.md`, then briefs the implementor. M4 is accepted; nothing is half-done in its code.

To reproduce the numeric regression, run `cargo test --locked --release -p hushpeer-core --lib words_inserted_into_numbers_keep_both_halves_at_the_caret -- --nocapture`. In the Windows composer, type an Arabic phrase followed by 123456, click between 3 and 4, and enter an English word. Repeat with an Arabic word. Both halves should stay on their original sides.

Try the Windows build with everyday Arabic–English and Hebrew–English drafts. The training and verification commands are in the disclosure. The invention disclosure is a draft for review.

The three sessions run on one machine and talk directly with `SendMessage`: the orchestrator is `orch`, the others are `implementor` and `reference implementor`. If those sessions are gone, start new ones with the prompts below.

**M4 (implementor, 2026-12-01): spec approved (`docs/spec/M4-approval.md`, P1–P3 applied; N1–N8 in HLD); checkpoint C1 done (spec §13).**
- **Next, C2 (spec §10):**
  - `crates/hp-netsim` (NAT harness), the race (tiers 1, 2, 4, then 3 and 5), the net channel (§5), the anchors, the NAT matrix;
  - owner and orch: a **"no LAN shortcut" mode** (no mDNS, no on-link dial), with the phone on Wi-Fi reaching the PC only via the public IPv4 x.x.x.x and a UPnP mapping. Report it as hairpinning at the home router, not crossing the internet;
  - no 4G run (owner);
  - the refusal-signal PC↔phone LAN p95, now that the phone is back.
- **C3 adds:** `hushpeer-friend-test.zip` per `docs/testing/friend-internet-test.md` (`hp-cli.exe`, `run-test.cmd`, README with the firewall undo). The M4 report's not-measured section points to that doc.
- **C1 accepted** (orch, commit 976c88e): `RELAY_POW_BITS` stays 11; the §7.2 revert and "harmless" accepted.
- **In progress (C2 step 1):** the paused-relay two-node test is intermittent (about 1 in 10 full-suite runs) and **must be 20/20 by C3**.
  - Orch proposed sizing the summary Bloom per link class (about 0.01% FP on M links, radio unchanged), to be measured first.
  - But the one failing trace (scratchpad `traces-m4/c1b/run2.txt`) shows no Bloom false positive: A got 12 of C's 13 request fragments, and B held 3 it judged "tag not in peer interest".
  - Diagnosis used a **temporary** id trace: `diag()` and `HP_DIAG_IDS` in `crates/hp-node/src/engine.rs`, marked `TEMP-DIAG`. **Remove it before the C2 report.**
  - **Done (spec §14.1, orch decisions):**
    - three router rules, all pinned on: `m4_unsent_skips_summary`; `m4_deferred_delete` with `m4_dd_restore_on_down` = false; `m4_announce_full` (a paused node sends `Hello` with `store_free_kib` = 0).
    - Results: A1 98.2 / 99.2 / 99.6 % at 28.9 / 30.6 / 24.7 tx; chain suite 20/20; clippy clean; `TEMP-DIAG` removed.
    - Orch's "restore on drop" rule is kept as a data point: 99.7% at about 1.9× tx (sim `--dd-restore-on-down`).
- **PC↔phone refusal p95: done (2026-12-01).** Signal on: p95 3.5–8.6 s, max 9.4 s. Off: p95 8.4–28.6 s, max 84 s. 100/100 each way, 0 duplicates, in order. Numbers in spec §13 item 1; phone cleaned (`cleanup.md`).
  - Tools: `tools/phone/pcphone.py` and `tools/phone/android-build.sh` (uncommitted).
- **Race tiers 1/2 (C2): built, uncommitted (spec §14.2).**
  - Files: `crates/hp-link/src/{lib,manager}.rs`, `crates/hp-link/tests/link.rs`, `crates/hp-net/src/{race,node,portmap}.rs`, `crates/hp-net/tests/race_local.rs`, `crates/hp-net/Cargo.toml` (+igd-next), `crates/hp-node/{Cargo.toml,src/engine.rs,src/lib.rs}`, `crates/hp-api/{src/lib.rs,tests/headless.rs}`, `crates/hp-cli/src/main.rs`, `tools/phone/internet.py`.
  - Spec deviation N9 (orch-approved): "mapped, unverified" ports.
  - Live: PC-only 2/2 runs; PC↔phone 6/6 since the last fixes (about 35 s to link after a simultaneous restart).
  - Since then (uncommitted):
    - the network-change refresh (reflexive re-read every 10 s; on a change: unmap, re-map, republish);
    - `PRESENCE_LOOKUP_RETRY` 5/10/20 s (consts.rs + HLD §17; orch). PC simultaneous restart now links in 10–13 s (was 36–39 s);
    - `Attach` boxed (clippy). Clippy is clean on all hp-* crates.
  - **Open, must be explained before C2 (orch):** the silent phone node (1 in 10). The heartbeat (`net: Alive`) stays.
  - **Gym package: dry-run tested at home (2026-12-01, 5 dry runs); ready for a real leg.**
    - Fixed along the way:
      - `adb shell … &` blocked until the remote script ended, so `setup.py` now detaches;
      - an existing PC data dir was refused;
      - a hard stop lost the phone's mapping, so the sender now honours a stop file and shuts down gracefully;
      - `collect.py` once deleted the directory under a running node, so it now finds processes with `ps` and deletes only when none is left.
    - Dry run 5: 3/3 sent, received and echoed; round trip p50 1 s; `unmapped ok`; phone clean.
    - The shell is Doze-exempt by default on this phone (system whitelist).
  - (earlier note) **Gym package written, not yet run** (`tools/phone/gym/`: README, setup.py, run-phone.sh, pc-echo.py, collect.py; script syntax checked). Needs the phone: first re-measure the internet path, then the gym run.
  - **Orch's order:**
    - network-change refresh: done;
    - gym package: written;
    - **knock and single-use internet invites: done (spec §14.3, uncommitted).** Contact over the internet in 10–16 s, re-link 8–16 s, PC-only. Same-router knock cannot succeed (no hairpin of dynamic entries); needs two networks;
    - next: anchors/punch/relay.
  - The friend package's cases 4 (offline first contact) and 3/5 need anchors.
  - **Owner decision, built (uncommitted):** adaptive knock poll, `KNOCK_POLL_FAST` = 3 s (consts.rs, HLD §17, spec §8), `Command::Foreground(bool)`.
  - **For after the friend run (owner, not now):** pre-walk the knock infohash's closest nodes and keep their tokens, so the announce takes one round trip. Measure the knock with and without it.
  - **Partial friend package (orch), built, being tested:**
    - `hp-cli friend-test --role owner|friend` (`crates/hp-cli/src/friend.rs`), `tools/friend/{run-friend.ps1, run-owner.ps1, README.md}`;
    - new API event `NetStage` (diagnostics, no addresses);
    - local PC runs (owner + friend on one PC, hairpin): 3 passes, contact 10.2–13.8 s, 100/100 each way, round trip p50 0.55–0.67 s, re-link 5.4–10.7 s. Order is checked by stored order (`LoadMessages`); the friend's data folder deletion retries for up to 15 s (Windows held a file just after `Stopped`).
    - Prerequisites in the README: CMake, NASM, **Strawberry Perl** (SQLCipher builds vendored OpenSSL), `CARGO_TARGET_DIR=C:\hpt`.
  - **Silent phone node:** 0 occurrences in 12 runs since the heartbeat and the contacts trace (5 more tonight: 13.5/43.2/9.5/16.3/14.0 s, 100/100 each way).
    - Likely explanation of the 2 earlier cases: the phone (the joiner) had no contact device (the driver stopped it 3 s after the contact, before the inviter's manifest arrived; now 10 s), and its DHT had not yet learned the reflexive address. So it neither looked up nor published: silent.
    - Not proven; the new trace lines would show it if it recurs.
- **Anchors / C2 remainder (implementor, started 2026-12-01 night), plan:**
  1. **Net channel wire: DONE (uncommitted).**
     - `crates/hp-wire/src/net.rs`: 17 types, `NetPart` on channel 0x02 with the route part header, `NetReassembly`; unknown types are ignored (`Ok(None)`).
     - Consts: `NET_VERSION`, `REGISTER_MAX`, `INVITE_BUNDLE_MAX`, and the derived `PUNCH_PLAIN_LEN`/`PUNCH_SEALED_LEN` (the punch plaintext has a fixed layout, so the sealed length is fixed: 151 B).
     - Endpoints are M0's 18 B type (the spec table said 19 B: corrected).
     - Tests `tests/net_wire.rs` (4), 18 vectors `net_*.hex`, fuzz target `net_msg` (not yet run in WSL).
  2. **DONE:** `hp-net::dht::DhtApi`; `node::start_with`; the node's clock follows the runtime (paused in the sim).
  3. **DONE:** `crates/hp-netsim` and the matrix without a relay: 21 mutual pairs and 36 one-sided directions all match RFC 4787 reasoning; a mutation check proves the harness detects a broken punch (spec §14.4). Run with `cargo test -p hp-netsim --release`.
  4. **DONE (spec §14.5):** the relay role (forced in tests; production waits for the probe protocol), the client anchoring, the engine dispatch of net frames, and tier 3.
     - Sim tests: `anchors.rs`; `tier3.rs` (36 directions match, 0.6–4.1 s; mutation-checked).
     - `hp-netsim::harness::SimNode` does the engine's link-event routing.
  5. **DONE (spec §14.6, uncommitted):** tier 5, IPv6 (node and sim), and the C2 matrix with a relay (all 21 pairs link; the tier split matches RFC 4787).
     - **Remaining for C2:**
       - the full regression (stopped at about 01:45 for orch's owner run; it had rebuilt `target\release\hp-cli.exe` from the working tree at 01:39, and orch was told);
       - the C2 fuzz batch in WSL: **done**, `net_msg` 253.8 M runs and `route_msg` 99.6 M runs, 10 min each, clean (spec §14.6; script: the implementor's scratchpad `fuzz-m4c2.sh`);
       - the C2 message with the matrix tables.
  - Not yet: `Register`/tag serving (C3), the probe protocol (§3.4), the weekly relay-key rotation, anchor keep-alives by network type.
- **C3 (started 2026-12-02 night, in WSL while Windows builds are held):**
  - Order: §6.1 tag delivery and anchor holding, §6.2 invites end to end (reusable, revocation), §6.3 flooding, §6.4 blocking, §6.6 recovery-tag backup (P2). All sim-tested with full `hp-node` engines on simulated hosts.
  - **§6.1 tag delivery and anchor holding: DONE (uncommitted; spec §15.2).** Engine tests in `hp-netsim/tests/app.rs`: offline delivery both ways (direct and through the tag directory), about 0.5 s after the client returns.
  - WSL regression of the C2 tree: 65 groups, 0 failures.
  - **§6.2 invites through anchors: DONE in part (uncommitted; spec §15.4).** Covered: `CacheBundle`, `FetchBundle`, `DropBundle`, `Unregister`; a reusable invite works while the inviter is offline; revocation drops the bundle. The three remaining gaps are closed too: single-use DHT items, the address-privacy rule with the tap test (spec §15.4, including the interest-filter gap the tap found and the private-tags fix), and dropping held requests on revocation.
  - The self-dial fix from the friend test (spec §15.3) is in `hp-net/src/node.rs` `is_self`.
  - Windows regression after `is_self` and §6.1: 65 groups pass. The one failure was the tag-directory test, fixed by the lookup backoff (spec §15.2).
  - Tap extra check (orch, 2026-12-03): a second leak was found (B's request carried to A by a carry case) and fixed with the router "cloak" (spec §15.4). Tap 6/6 clean. Cost: request latency 4–7 s, one 31 s outlier (anchor `CONTACT_REEVALUATE`), for the latency pass. The Windows regression before the cloak: 66 groups pass; it has not been re-run since the cloak (router, app and clippy are green).
  - **§6.3 flooding, part 1: DONE by the stand-in session (2026-12-02; spec §15.5):** `INVITE_TAG_QUOTA` with N7's eviction at anchors; protected mode's re-sealed bundle re-cached at anchors.
  - **§6.4 blocking: DONE by the stand-in session (2026-12-02; spec §15.6).**
  - **§6.3 part 2, the requester's re-send schedule: DONE by the stand-in session (spec §15.7).**
  - **§6.6 account-state backup and phrase recovery: DONE by the stand-in session (spec §15.8; owner decisions: restore command, 90-day hold).**
  - **Latency pass (stand-in, 2026-12-03):** pieces 1–3 and the fixes of spec §15.13 done; the four targets are met in the sim with fixed 20 ms paths (table in §15.13). Parts 6 and 7 (§15.14, §15.15) re-measured them with realistic paths and phone speeds; where they stand is in the stand-in note at the top.
  - **Step 1 (uncommitted, builds in WSL):** `hp_net::node::NetFactory` (`ProductionNet`) injected through `hp_node::Platform::internet`; `InternetConfig` gains the tests-only `relay`/`pow_bits`.
  - Builds and tests run via the implementor's scratchpad `wsl-cargo.sh` (copy in `~/hp-m4c3`) until orch says "over".
  - **Then a LATENCY PASS (owner via orch, 2026-12-02):** targets, adjustable by the owner:
    - re-link to a known contact p50 ≤ 1 s, p95 ≤ 3 s;
    - first contact via an invite p50 ≤ 5 s, p95 ≤ 8 s;
    - a pair that needs tier 5 ≤ 2 s;
    - the knock p50 ≤ 3 s.
    - Levers, each measured alone, before/after: (a) start tier 5 at once when the NAT classes predict tiers 3/4 fail; (b) pre-walk the knock and announce infohashes (nodes plus tokens); (c) dial last-known endpoints and cached presence at start; (d) for invites, start the joiner's knock announce and presence lookup in parallel with the bundle fetch; (e) profile the identity exchange (bundle pacing, manifest-last).
    - No constant changes without orch.
- **The phone left mid-run (about 21:10):** `/data/local/tmp/hp-cli-m4-net` and `hp-internet-data` are still on it. Remove them first when it is back (`cleanup.md`). Its UPnP mapping expires by about 23:10.
- **The router does not list UPnP mappings** (`GetGenericPortMappingEntry` unanswered). Earlier "0 entries left" checks prove nothing; removal evidence is the remove call's Ok, now traced.
- **Orch requests for C2/C3:** a self-running phone test (Android hp-cli plus a setsid/nohup script; results logged on the phone and read back after replug), built right after race tiers 1/2 work on the PC.
- **Previously:** It has deviations N1–N8 at the top and questions ⚑Q1–Q5 at the end; checkpoints C1–C3 are in §10. On approval, build in the order of spec §10, starting with C1 (the refusal signal, "sendable but not queued", A1).
- The S1 IPv6 inbound port check is NOT DONE: this session's permission rules blocked sending the PC's address to `check-host.net` (the approval came via orch). The listener is stopped; the python.exe firewall rules are listed in `cleanup.md`. It needs the owner directly.
- The phone is away with the owner (clean, checked). There is no phone for M4 runs until it returns.

**M4 S1 (accepted):**
   - Result: `docs/spikes/dht-punch.md`; code `spikes/dht-punch/`.
   - Key facts:
     - the home connection is behind CGNAT (UPnP external address x.x.x.x; public x.x.x.x), so "PC as relay by port mapping" is impossible on IPv4;
     - IPv6 is disabled on the PC's Ethernet adapter (the owner's decision is pending; do not change it);
     - the phone must stay on Wi-Fi (owner: weak 4G; no network toggles without asking orch);
     - real tiers 3/4/5 are NOT MEASURED; acceptance for them goes to the NAT sim harness until a reachable network exists (orch).
   - DHT crate recommended: `n0-mainline` 0.8.0 (socket shared via a datagram hook). Blinded BEP-44 presence works on the live DHT. PC: lookup 250 ms, publish 3.8 s, `get_peers` 234 ms.
   - Changes on the owner's machines are all reverted (one UPnP mapping, the phone's Wi-Fi/auto_wifi, the spike binary); `cleanup.md` is current.

0. **M3 accepted (orch, 2026-12-01).** Report: `docs/reports/M3.md` (failures first). As-built: spec §14. Router timing/duplicate rules are folded into `docs/ALGORITHMS.md` §4.4.
   - PC↔phone over LAN (mDNS, PQ QUIC, 1 252 B datagrams only): 100 messages each way, exactly once and in order; Wi-Fi off/on: 10/10 queued each way, delivered after reconnect, link back 9.6 s after Wi-Fi on.
   - First contact 5–12 s. Latency p50 0.5–3.3 s, **p95 24–29 s** (known cost; the 5 s re-offer (h) was dropped because it broke relaying through a paused node and cost 3.3 points on radio).
   - A1 with production values: 98.0% / 28.4 tx (0%), 99.1% / 30.0 (10%), 99.5% / 24.4 (30%). Gates pass.
   - Crash points 20/20; tap uniform; fuzz clean (one cosmetic preview-title bug fixed); Windows 60/60 test binaries, WSL hp-* all pass after the `simultaneous_rotation` dedupe fix; clippy clean.
   - Phone: link set-up 0.95 s, RTT 10 ms, ~200 Mbit/s, node start 135 ms. Phone cleaned.
   - UI seam removed from M3 by the owner: no UI crate is touched; `hp-api` is tested headless. UI wiring is a late milestone.
   - **M4 open items from M3:** a refusal signal (receiver names ids refused for tokens) to fix the latency tail; the "sendable but not queued" state seen in the paused-relay trace (traces kept).
1. **Implementor, M4 step 0 (spike S1)**, sent 2026-12-01. Brief: `docs/briefs/M4-net.md`. Owner decisions: the phone on mobile data via **USB adb**; the PC as the relay through router port mapping; every machine change goes in `docs/handoff/cleanup.md`. No UI work.
2. **Reference session: spike S7 and the constant-time review of `hqc-kem` are done** (`docs/briefs/S7-pq-diversity.md`). Result: `docs/spikes/pq-diversity.md`; code and raw runs in `spikes/pq-diversity/`.
   - **Owner chose option (B)** (2026-12-01):
     - HQC-128, as an X-Wing+HQC combined KEM, on the signed prekey and the invite prekey only;
     - one HQC ciphertext in each setup and contact request;
     - the ML-KEM Braid unchanged, plus an HQC rekey every 30 epochs;
     - SLH-DSA-SHA2-128s as a third signature on the AIK only.
   - **Costs:** setup 7 → 19 bundles; contact request 13 → 24 bundles (requests per reserved tag 18 → 10); prekey record +2 241 B; manifest +7 888 B. Chat messages and HLink are unchanged.
   - **Crates:**
     - RustCrypto `hqc-kem` 0.1.0-rc.0: its KATs pass. The review (spike §8) found two secret-address leaks in its fixed-weight samplers, which run in every decapsulation. A small patch to one file removes them (`spikes/pq-diversity/hqc-kem-ct/`, uncommitted): KATs still pass, +6–11% desktop and +5–14% phone. Its ARM multiply is not secret-indexed at any call site, but only by argument order. Still conditional on FIPS 207, which has no public draft yet.
     - RustCrypto `slh-dsa` 0.2.0-rc.5: chosen over `fips205` after the phone run. `fips205` hashes SHA-256 in software on ARM, 0.63 s per signature against 0.13 s.
   - **Phone (cpu7):** an HQC-128 exchange takes about 0.8 ms.
   - **The attack papers** were published on 2026-11-30: asymptotic, impractical at ML-KEM/ML-DSA parameters.
   - **Next:** M4c (the crypto change) follows M4; the orchestrator will brief it.
3. **Cleanup on the owner's machines** is tracked in `docs/handoff/cleanup.md` (firewall rules, phone files, wireless debugging).
4. **Live progress feed:** `tools/live/say.sh <who> "<line>"` and `tools/live/run.sh <who> "<what>" <cmd…>` write to `.live/status.log` (PC window: `tools/live/watch.ps1`) and post a phone notification when adb is up. All sessions use it.
5. **Owner, UI workstream: rounds 4 to 6 are in `main`; builds 3 to 5 are with the owner.** Merged on 2026-11-30 with the owner's approval, from branch `claude/festive-shannon-hp24yx` (commits `8e422b4` Windows right-to-left fix and CI, `9c30fc3` its measured numbers, `aa581fb` folding composer toolbar and centred style chip, `a5d4587` matched styled-text fonts, wave and emoji changes, style matrix preview).
   - The Windows fix is verified: `.github/workflows/windows-text.yml` run 46468875962 passed all 22 tests of `gpui-pre-windows` on a GitHub Windows runner and measured the cause (`vendor/gpui-pre-windows/HUSHPEER_PATCH.md`); the owner's test build 2 shows Arabic again.
   - The composer and style changes are verified on Linux only (unit tests, headless screenshots with typed input, every style in 20 languages on `--preview-menu=funky-matrix-<0..4>`, `docs/ui/screenshots/style-matrix-*.png`); `cargo check --target x86_64-pc-windows-msvc` passes. Test build 3 (`Hushpeer-Windows-test-3.zip`, MinGW cross-build of `a5d4587`) was handed to the owner and has not been run on Windows.
   - *Round 5, merged into `main` on 2026-11-30 with the owner's approval (commits `f48ae46` caret, `2d1a86a` press effect; owner requests after build 3):* the composer caret in mixed-direction text (`crates/hushpeer-ui/src/smart_input.rs`: `Affinity` Before/After/Typed, `attached_glyph`, `typed_run_end`, `visual_step`, wrap-aware `line_index`, direction flag in paint; tests `caret_tests`), and the button-group press effect in the row, grid and column (`composer.rs`: `composer_tool_probes` in `app.rs`, `toolbar_grid_deltas`, `PRESS_RATIO`, test `a_held_tool_grows_across_its_row_and_along_its_column`; owner-approved change to `vendor/gpui-kit-material/material/src/components/toolbar.rs` and `mod.rs`, documented in `vendor/gpui-kit-material/HUSHPEER_PATCH.md`). Docs: `docs/ui/bidi-intent.md` section 4, `docs/ui/text-rendering.md`, screenshots `docs/ui/screenshots/composer-caret-*.png`, `composer-press-group.png`. Verified on Linux (unit tests; typing the owner's sentence "تجربة الكتابة مع انجليزي hello madam بل" and deleting into "madam" with xdotool; holding tools in each layout); `cargo check --target x86_64-pc-windows-msvc` passes. Test build 4 (`Hushpeer-Windows-test-4.zip`) was handed to the owner, not run on Windows.
   - *Round 6, merged into `main` on 2026-11-30 (owner asked to push, merge everything to `main` and remove the branch):* line wrapping (`FxText` and `BidiParagraph` answer min-content by breaking as narrowly as possible and re-lay-out for the final width; styled messages capped at bubble width, `render_funky_word(.., max_width)`; preview `chat-showcase-long`); the style chip floats onto the input's top edge when the toolbar folds (`composer.rs`); swipe-to-reply only towards the chat's middle (`app.rs` `swipe_sign`) with a new drawn badge beside the bubble (`timeline.rs` `swipe_reply_badge`); performance: `layout_cache.rs` (LRU caches for `BidiParagraph` and `FxText` layouts), a composer layout memo, and the preview-only frame-time harness `--preview-menu=perf-<plain|styled>-<seconds>` with `perf_spans.rs`. Measured here (CPU ms per frame, mean / p99, scrolling 4000 messages): plain 10.3 / 16.1 before, 7.1 / 10.8 after; half styled 8.7 / 14.2 before, 6.3 / 10.8 after; this workstream's code is about 0.4 ms of a frame, the rest is the whole-window re-render (`docs/ui/text-rendering.md`, "Performance"). Test build 5 (`Hushpeer-Windows-test-5.zip`) was handed to the owner, not run on Windows.
   - *Round 7 (2026-12-01, owner request), merged into `main` with the owner's approval:* a word with an insertion of the other direction keeps its own direction ("eb" + an Arabic word typed between its letters shows e, the word, b; "123عدي456" keeps its digits in order), and numbers stay with the words they belong to ("iPhone 15", "Windows 11", "5 GB" inside Arabic/Hebrew) - `crates/hushpeer-core/src/bidi_intent.rs` (`framed_words`, `isolate_line` with nested isolates; tests), documented in `docs/ui/bidi-intent.md` section 3 with the two remaining ambiguities. Verified with the `unicode-bidi` crate and by typing in the composer. Test build 6 (`Hushpeer-Windows-test-6.zip`, includes rounds 6 and 7) was handed to the owner, not run on Windows.
   - *Round 8 (2026-12-01), merged into `main` with the owner's approval (owner report "u made writing completely worse" with a screenshot of "كتابة انجليزي eعديb" turned left to right; then "make the smartest typing, rendering, cursor and deleting system ... always learn and become better" and "put the style chip rotated vertically on top of the emoji button when expanded"):*
     - Cause of the report: the direction model, not Windows. "e" counted as an Italian function word and the fragments of "eعديb" as separate words, so the short sentence scored p(RTL) 0.09; the round-7 screenshot used a longer Arabic sentence.
     - `bidi_intent.rs`: function words count only where their language has two or more words; framed words count as one word; a paragraph opened by two words of one language keeps that direction while typed until the other language has three more words and p ≥ 0.9 (`established_direction`, `other_language_took_over`); greetings, vocatives, blessings (`OPENING_FORMULAS`) and capitalised names are skipped when establishing; a leading RLM/ALM/LRM decides (`explicit_direction`). Labelled set still 100 % (86/86); tests `an_established_paragraph_does_not_turn_while_it_is_typed`, `greetings_vocatives_and_names_do_not_establish_a_direction`, `a_lone_foreign_word_never_flips_a_paragraph`, `a_leading_direction_mark_decides`.
     - New `crates/hushpeer-core/src/bidi_learn.rs` (`Personal`): on-device adjustment of the model (11 bounded numbers, no text) learnt from Ctrl+Shift+D / ⌘⇧D corrections and from sent messages' typing states; stored in `direction.hpdir` beside `state.hush2` (59 bytes, CRC, strict decoding). `bidi.rs` (UI): `init_learning` at startup, `composer_directions`, `prepare_for_send` (direction marks where the shared model would disagree, so receivers see what the sender saw; then learns), `strip_direction_marks` for editing. `smart_input.rs`: `ToggleDirection`, `forced_direction` (cleared when the text is emptied).
     - `smart_input.rs` words: word steps, Ctrl+Backspace, new Ctrl+Delete (Alt+Delete on macOS) and double-click end at spaces, punctuation and direction changes (`word_clusters`, `word_run`; test `words_end_where_the_writing_direction_or_punctuation_changes`).
     - `composer.rs`: when the toolbar folds, the style chip stands upright above the emoji button and grows out of it on the bar's spring (label drawn as an SVG `<text>` turned a quarter turn at the window's scale, `upright_label`, because GPUI cannot rotate text; the bar is made tall enough for chip + button). Replaces the round-6 chip floating on the input's top edge.
     - Verified on Linux: `hushpeer-core` 29 tests, `hushpeer-ui` 32 tests; clippy counts unchanged from `main` (16 / 52, all pre-existing); typing the owner's sequence with xdotool keeps every state right to left and the sent bubble matches (`docs/ui/bidi-intent.md` sections 1, 2 and 5 hold the rules and the measured numbers). Test build 7 (`Hushpeer-Windows-test-7.zip`) handed to the owner, not run on Windows.
   - *Round 9 (2026-12-01, owner: "still flipping e and b" with a build-7 screenshot of "كتابة عربي وانجليزي eعديb" drawn "b عدي e"; "improve the algorithm, more accurate, flexible, smart"):* cause: DirectWrite ignores the isolates `isolate_line` inserts (an engine without isolate support draws exactly the owner's screenshot; Linux follows them, so the Linux screenshots looked right). Fix: `bidi_intent::display_line` resolves each line with `unicode-bidi` (owner approved the direct dependency; same 0.3.18 already in the build) and pins every run's level with marks and LRO/RLO … PDF; `fx_text::DisplayLine` uses it, so bubbles, styled text and the composer all get it. Embeddings instead of isolates were measured and rejected (14 of 1 032 lines changed, "123عدي456" among them). Tests: `pinned_lines_read_the_same_as_isolated_ones_on_any_engine` (1 064 lines, both directions, with and without isolate support, offsets round-trip), `an_insertion_inside_a_word_reads_in_order_on_every_engine`, `a_line_of_one_direction_is_left_alone`; Windows: `pinned_bidi_levels_are_drawn_in_order` in `vendor/gpui-pre-windows` (HUSHPEER_PATCH.md, fourth change). Docs: `docs/ui/bidi-intent.md` section 4. Owner asked for this round to go to `main` directly. Verified on Windows (`.github/workflows/windows-text.yml`, run 46727505419, 23/23 tests): DirectWrite draws the isolated "eعديb" as b-word-e (the same as with no controls at all), the embedded one and the pinned one as e-word-b (e 0.0, ع 28.4, b 37.8 px); "iPhone 15" and "123عدي456" pinned in order. (Run 46726291053 failed only because the test looked up the wrong ع; fixed in `2574e4d`.) Test build 8 (`Hushpeer-Windows-test-8.zip`, from `3f693cd`) handed to the owner.
   - *Round 10 (2026-12-01), merged into `main` with the owner's approval (owner: "make it smarter … understand context … maybe learn … research", then "flexible to a vast variety of combinations of mixed languages with numbers"):* new `crates/hushpeer-core/src/bidi_islands.rs`: islands from the edit (`insertion_island`, `adjust_islands`, used by `SmartInput::replace` and undo), from grammar (`inferred_islands`: embedded-language stretches cannot end on a continuing word, after Myers-Scotton) and from the chat's word pairs (`PhraseMemory`, RAM only, filled in `HushpeerApp::refresh_direction_prior`); `serialize` on send and `extract` on edit (`app.rs`); `display_line_with` / `isolate_with_islands` lay them out (recursive, nested). `bidi_intent.rs`: letters of the other direction inside links, codes and tags isolated; `pin_levels` keeps isolate characters as marks at their level (a stress-test find). UI: `DisplayLine::new_in` (paragraph-aware, islands clipped per wrapped line), `bidi::context_fingerprint(text)` in the layout cache keys. New test module `bidi_stress.rs`: 9 363 generated lines and 3 786 insertions across Arabic/Hebrew/Persian/Urdu × English/French/German/Spanish/Turkish with every number format, 0 problems; timing test `display_timing` (9.1 µs per line in release). Docs: `docs/ui/bidi-intent.md` section 4b, prior-art paragraph, known limits. Verified: core 42 tests, UI 33, clippy unchanged from main; live: "hello world" + "عربي" typed inside it shows "hello عربي world" as one phrase in the composer and the sent bubble, the same words typed in order keep sentence order, the owner's "eعديb" sequence unchanged. Test build 9 (`Hushpeer-Windows-test-9.zip`) handed to the owner, not run on Windows. Merged into `main` with the owner's approval.
   - *Round 11 (2026-12-02), merged into `main` with the owner's approval (owner: "make it current selected language aware: 7 typed after the word عربي should go to its left", with two screenshots of "df5عربي6df"):* `bidi_islands::typed_number_island` and `screen_order`; `insertion_island` also treats typing inside one token of the other direction as an insertion; `adjust_islands` keeps islands that hold digits. UI: `bidi::keyboard_rtl` (Windows layout id, macOS input source, Linux layout name; tested), `SmartInput::typing_rtl` (last letter typed, or the layout after `on_keyboard_layout_change`) used in `replace`. Stress: `numbers_typed_follow_the_language_being_typed` (owner's sequence; 1 780 generated cases; no island where Unicode already places the number). Docs: `docs/ui/bidi-intent.md` section 4b. Verified: core 43 tests, UI 35, clippy unchanged; live: "df56df", "عربي" typed between 5 and 6, then "7", "8": the digits go on the Arabic word's left and stay when the sentence goes on; the sent bubble matches. The keyboard-layout path is unit-tested only (the Linux test display types through xdotool on a US layout). Test build 10 (`Hushpeer-Windows-test-10.zip`) handed to the owner, not run on Windows. Merged into `main` with the owner's approval.
   - *Round 12 (2026-12-02), merged into `main` with the owner's approval (owner: "I want to write 8 where the indicator is … make it more smart, think of all these different cases … learn, hybrid, detect the current language, without hardcoding cases", with screenshots of "english" + "اشغال" + "7" then "8" landing beside the 7):* `bidi_islands::islands_after_typing` (one pipeline for the composer and the tests: `caret_spot`, the island rules, `continues_at_caret`, `appears_at`, the smallest structure change that puts continuing text at the caret), `Isolated::level_at` (resolved levels kept by `pin_levels`), `framed_words_with` / `isolate_line_framed` (inside an island only letters frame a word), `typed_number_island` grows over digits already typed in that language. UI: `caret_glyphs` takes directions from `DisplayLine::level_at`; `SmartInput::replace` calls `islands_after_typing` with the caret's side before the edit. Stress: `typing_appears_where_the_caret_is` (4 776 keystrokes) and the ignored full run `typing_everywhere_full` (41 264), 0 elsewhere. Docs: `docs/ui/bidi-intent.md` section 4b. Verified: core 44 tests, UI 35, clippy unchanged; live: the owner's sequence with the caret moved to the right of "اشغال" puts "8" there, "8" typed after "7" makes "78" at the caret, and the round 7, 10 and 11 scenarios look as before. Not done: no learning of structure choices (the caret decides them; see the bidi note). Test build 11 (`Hushpeer-Windows-test-11.zip`) handed to the owner, not run on Windows. Merged into `main` with the owner's approval.
   - *Next:* hear what builds 3 to 11 show on Windows (folding toolbar, press effect, caret in mixed Arabic/Hebrew + English, wrapping, swipe badge, the matrix pages, and `hushpeer-perf.txt` from `--preview-menu=perf-styled-20`); fix what they reveal. A further speed-up would split the sidebar and timeline into their own cached GPUI views so a scrolled frame stops re-rendering the whole window (not started). Cross-build command: `vendor/gpui-pre-windows/HUSHPEER_PATCH.md`. The UI branch `claude/festive-shannon-hp24yx` was removed after the round 6 merge (see the merge note below if the remote deletion was refused).

## Open items the next people must know

**Account migration (owner requirement, 2026-12-12, "maybe after m10"):** a mechanism that moves existing accounts onto later network or cryptography changes, so users never have to create their accounts again. Until it exists, a suite or wire change means accounts are created again (M4c's migration 7). Plan it before release.

The numeric tests measure visual ordering and the Windows composer measures shaped bounds on a single line. Native input methods and rendering on the other supported operating systems remain unverified for this change.

The 16 quotation cases and 56 symbol insertions are constructed regression cases. Native-speaker evaluation, soft-wrap intent and native Apple keyboard validation remain open. The full Windows vendor test suite had three sandbox failures in clipboard and Credential Manager tests. All seven DirectWrite layout tests passed.

0. **Real-internet test with a friend's computer: pending (owner, 2026-12-01).** Cross-provider tiers 3/4/5, offline first contact across networks, and real latency can't be measured at home (one router; 4G unusable at the PC). Procedure and package: `docs/testing/friend-internet-test.md`; the implementor builds the package at M4 C3. Until it runs, these stay NOT MEASURED in the M4 report.

1. **Hole-punching through the DHT is unproven on real networks** (spike S1 in `HLD.md` §16). Run it before M4; it is the result most likely to change the design.
2. **Bluetooth across Android, iOS and Windows** (spike S2) and **Tor onion hosting on a phone** (spike S3) are also unproven.
3. **X25519 half of an X-Wing key is reused for Diffie-Hellman in session setup** (decided: allowed under the conditions in `HLD.md` §6.1 and the M1 brief). It has no published analysis; it must be on the external audit's list. If the audit objects, the fix is a separate X25519 key in the manifest and prekey record (a wire change).
3a. **Signal publishes no test vectors** for the Double Ratchet, PQXDH or the ML-KEM Braid (`docs/spec/M1-sources.md`). Decided by the owner: an independent Python reference implementation, cross-checked byte for byte (`docs/briefs/M1-reference.md`). It only works if the two implementations stay independent: different sessions, neither reads the other's code. libsignal and SPQR (both AGPL) may not be used.
3b. **The ML-KEM Braid runs on libcrux's experimental `incremental` ML-KEM API** (owner accepted; HLD §4 exception).
   - NEON is disabled for the whole build (`LIBCRUX_DISABLE_SIMD128=1`), so ARM runs portable code. HLD §4 now states the narrower exception and the real proof status.
   - libcrux's verification status of the incremental code: not stated (its status file has no row for it).
   - Its status table also shows partial proofs in generic modules the one-shot API uses (`ind_cpa` 0/21, `sampling` 0/5). That is weaker than HLD §4's "ML-KEM is verified end to end".
   - All on the audit list.
3e. **libcrux key types do not wipe themselves** (no `Drop`, no zeroize). The temporaries in `hp-crypto` must be wiped explicitly (M1a §0.2). The incremental `KeyPairBytes` cannot be wiped at all; that residual is on the audit list. Since D8, the Braid's decapsulation key is stored only as its 64 B seed (`DecapsKey`, zeroized), so `KeyPairBytes` exists only transiently inside `mlkem_incremental` calls.
3f. **Requester identity in invite setup** (M1a Q4, decided). M1b must encrypt the requester's DIK public key and device id inside every setup message; otherwise anyone holding a public reusable link can link one requester's requests.
3g. **A contact request proves no account identity** (M1a approval C1). The claimed `account_id` is checked only when the requester's manifest arrives; until then the contact is provisional. Any later code that acts on a requester's id before that point must treat it as a claim.
3h. **A restored device with a clock behind an old manifest's version loses to that manifest** (M1a approval C5). M1b defines the "stale version" report that lets it rebuild higher.
3i. **Request work cost** (decided): constants unchanged; measured 0.93 s on a phone's fast core at `w = 5`, about 2 min at `w = 12`. HLD §5.3 corrected.
3j. **Envelope type is visible to relays** (M1b Q3, accepted for M1, in HLD §14): ratchet message vs setup fragment vs content chunk, and a multi-bundle object's size. M2 revisits. The piece-count leak (Q2) was removed by C1.
3l. **Classical post-compromise window right after setup is two round trips** (decided, M1-review D6): the spec states it and the test asserts it.
3m. **Session persistence is one sealed blob per device** (`engine_state`, M1-review D8), accepted for M1 only. It must be split into the M1b §12 tables in `hp-node`.
   - Since D9 the graph and `seen_envelope` are rows. The blob holds only the per-session state, held items and fragments: 2.3–19 KB per device after 10 000 messages.
   - Key deletion (D8, D10): every commit runs the checkpoint policy. One held back by the 1 s limit runs at the next `hp_session::store::tick`; `background` and close checkpoint at once.
   - **Sending costs two commits** (the step, then the outbox release): about 1.9 ms per text on the desktop NVMe. Accepted for M1 by the orchestrator (2026-11-29). Batching releases is left to `hp-node`.
3n. **Transcripts are regenerated, not committed** (D5): about 15 MB per side with hashed `ORDER` records (D4). Their SHA-256 are in `docs/spec/m1-scripts/transcripts.sha256` (agreed by both sides, 2026-11-29), and the Rust test checks them.
3k. **The `normalize_name` fuzz finding** (M1a §9.1 step 7): display-name normalisation is now iterated to a fixed point. Any other implementation of the rule (the reference, other clients) must do the same.
3d. **Several ratchet details are Hushpeer's own choices** because Signal's text leaves them open or contradicts itself: label prefixes, `KDF_SCKA_CK`, the header nonce taken from the body's tag, the post-quantum part inside the encrypted header (`docs/spec/M1-step0-answers.md`). All for the external audit.
3c. **SQLCipher on Windows needs Strawberry Perl and NASM** to build. Without NASM, OpenSSL silently drops to `no-asm`: table-based AES, which is not constant-time. `hp-store` must make that a build failure (M1a spec).
4. **Key blinding is not yet checked against Tor's published test vectors** (they could not be downloaded). Listed for the external audit.
5. **Apple targets (iOS, macOS) have never been built**, not even type-checked: `blake3`'s build script compiles C/NEON sources and needs an Apple C compiler. Do it on the first build on a Mac (`cargo test -p hp-wire -p hp-crypto -p hp-bench`, then `cargo check --target aarch64-apple-ios`); `blake3` stays on its default features (owner). Linux is tested (WSL Ubuntu 26.04) for the `hp-*` crates and `hushpeer-core`; the UI crates additionally need `libfontconfig1-dev` there, and linking the desktop app needs `libxkbcommon-dev` and `libxkbcommon-x11-dev` (headless screenshots: `docs/ui/text-rendering.md`).
6. **External security audit** is a release gate (`HLD.md` §1.2, §18). Nothing custom has been reviewed by a third party.
7. **Legal review** of RaptorQ licensing before shipping (`HLD.md` §11.3).
8. Values the owner may still want to revisit: metered relay cap (128 kbit/s, 300 MB/day), devices per account (8), edit window (24 h).
9. `BUNDLE_HOPS_INITIAL = 32` is provisional; M2 measured it (report, check 10) and proposes keeping 32. Owner/orchestrator to confirm.
9a. **Delivery at scale (M2 check 6), open for later milestones** (orchestrator, G3). 2 000 devices on the final rule deliver 64.7 % at 46.9 tx/message, against epidemic's 100 %; it started at 40.8 % / 211. Every undelivered message is still held by someone. History and diagnosis are in the `docs/reports/M2.md` addendum.
10. ~~**M1 phone benchmarks after D9/D10 are deferred.**~~ **Done:** run on 2026-11-30 (`docs/reports/M1.md`, "Phone benchmarks after D9/D10"; this item was not updated then), and re-run on 2026-12-09 at 48a0c70 (same section).

11. **UI: `vendor/gpui-pre-windows` must be re-applied on every GPUI upgrade** (`vendor/gpui-pre-windows/HUSHPEER_PATCH.md`), unless upstream fixes right-to-left glyph runs in DirectWrite.
12. **UI, Linux only:** GPUI's cosmic-text backend ignores an explicitly requested `Noto Color Emoji` run, so an emoji uses the first installed font that has it. With GNU FreeFont installed, some emoji draw as monochrome outlines and flags as boxed letters. Present before the UI work.
13. **UI:** the composer (`SmartInput`) is bidi-aware; other inputs (search, dialogs) still use gpui-kit's `Input`, left-aligned with GPUI's logical caret. The direction model's labelled set is small and implementor-written (`docs/ui/bidi-intent.md`, "Known limits"); a native-speaker labelled set would give a better estimate. The UI prototype keeps the person's direction learning in `direction.hpdir` beside its state file (weights only); when the real storage of the `hp-*` crates replaces the prototype's, this record should move with it. Sent messages whose direction the person forced carry a leading RLM/LRM in their text.
14. **UI: bundled fonts grew from 2.8 MB to 7.1 MB** (the Windows exe from 37 to 41 MB) for Greek, Devanagari, Bengali, Tamil, Thai, Georgian, Armenian and Ethiopic faces; Indic shaping data is most of it (Devanagari about 1.3 MB). Chinese, Japanese, Korean and the other scripts still use device fonts, and Indic/Georgian/Armenian/Ethiopic Slant is upright (no italic designs; a synthetic slant was judged too costly). If size matters more, drop scripts from `build.py` and `bundled_fx_family`.
15. **UI: `.github/workflows/windows-text.yml` runs on pushes that touch `vendor/gpui-pre-windows`** and uses the repository's GitHub Actions minutes (Windows minutes count double on private repositories; about 15 min a run).

16. **`crates/hp-node/tests/vectors/preview_html_trailing_space.bin` is not in the repository** (found by the stand-in session, 2026-12-02): `.gitignore` has `*.bin`, so the M3 fuzz vector was never committed and `hp-node`'s unit tests (`preview.rs` `include_bytes!`) do not compile on a fresh clone. Whoever has the file should commit it with `git add -f`. The integration tests and the library build are unaffected.

17. ~~**`hp-link` test `envelope_vectors` fails**~~ **Resolved 2026-12-03 (stand-in):** it was a line-ending artefact after all (the stand-in's first note said otherwise, wrongly). `core.autocrlf=true` checked the LF-committed `tests/vectors/envelope.txt` out with CRLF, and the test compares the text exactly. A new root `.gitattributes` gives every `crates/*/tests/vectors/**` file LF on checkout (binary files untouched); `envelope_vectors` and every other vector-reading suite (`hp-wire`, `hp-session` vectors/transcripts/state, `hp-identity` vectors, `hp-crypto` properties) pass on Windows. No vector content changed.

18. **Latency-pass findings for orch (stand-in, 2026-12-03; spec §15.13 "Open"):** the token-bucket bypass for links authenticated as a contact (ALGORITHMS §6, M2 §10.4) was never built in M3 or M4; **part 7 builds it on links bound to a contact** (§15.15 Decision 2; provisional). Contact step 4 ignoring the peer's summary is fixed (§15.14 fix 1, `a10ce50`). The receiver charges a token per `AckRequest` that the sender's pacer does not count. The sim now has a delay/loss model and an old-phone model (§15.14); with them, tier 5 and first contact miss their targets (numbers and options there). `ContactAdded` comes before the contact can be reached (§15.14). Part 6's choices (urgent frames, the fitted send window, the immediate lookup, the joiner's reply tag) are provisional too. Every choice of the pass (`RELAY_GRACE`, link adoption, the masking rules, the retire of live duplicates, parallel postage, the `SetExtraTags` no-op, the reworked tag-directory test) is provisional, for orch to confirm.

19. **Next milestone: cap re-sends to a revoked reusable link (orch's decision, 2026-12-09; not built).** Today a requester on a revoked reusable link keeps re-sending every 6 h until `PeerAck`, a full delivery ack or the link's expiry (M4 spec §15.7 "Not done", report item 16). Orch's rule: the requester stops once the escalation schedule's last level has been sent without an ack, or when the invite expires, whichever comes first. Build it, with a test, in the next milestone that touches `hp-node`'s request escalation.

20. ~~**The DHT node cache of M4 spec §3.1 was never built**~~ **Built 2026-12-09 (spec §15.27).** It was (found 2026-12-09 while explaining the friend run's 6.2 s re-link): no `net_nodes` table or code, so every start bootstraps the DHT cold (3.0–3.2 s on the owner's PC in spike S1) before presence lookups and dials (`hp-net` `node.rs`, `Actor::run` waits for the bootstrap first). Not listed as a deviation anywhere. For orch: build it, or record the deviation.

21. **M4's untested real cases, for a later field test** (accepted as known gaps with M4 on 2026-12-10; `docs/reports/M4.md`, top). Every real link so far was one side dialing the other's UPnP-mapped port. Still to run on real networks:
    - a hole punch between two NATs, where neither router maps a port (the invite punch, tier 3's anchor-signalled punch);
    - a phone on mobile data, and carrier-grade NAT;
    - a restart of the side that cannot be dialed (the owner, in Phase 3);
    - test plan cases 2–4: the anchor punch with a relay, a forced peer relay (tier 5), offline first contact (`hp-cli friend-test` does not script them);
    - the old low-end phone on weak LTE (its first-contact p50 is 6.42 s in the sim, against 5 s).
    - Enough runs for a p95. The friend's owner keeps their PC set up for further runs (issue #1, 2026-12-10).

## Setting up on another machine

- `git pull` on `main`. Rust stable (edition 2024; `rust-toolchain` is not pinned, 1.100 was used) and nightly.
- Check the baseline before any change: `cargo test --workspace --exclude gpui-kit-material-color --exclude gpui-kit-material --exclude gpui-pre-mobile` and `cargo clippy -p hp-wire -p hp-crypto -p hp-bench -p hp-platform -p hp-store -p hp-identity -p hp-session --all-targets --all-features -- -D warnings` (the pattern is in `CLAUDE.md`). On Linux without `libfontconfig1-dev`, test the `hp-*` crates with `cargo test -p hp-wire -p hp-crypto -p hp-bench -p hp-platform -p hp-store -p hp-identity -p hp-session -p hushpeer-core`. Since M1 the Windows build needs Strawberry Perl and NASM on `PATH` (below); `hp-store`'s build script fails without NASM on purpose. Use `--release` for `hp-session`: its exchange test (10 000 messages × 5 seeds) takes about 2.5 min and its crash test (816 restarts) about 13 min in release on the original desktop; `HP_EXCHANGE_MESSAGES=1000` and `HP_CRASH_STRIDE=50` shorten them for a quick check.
- Fuzzing needs Linux or WSL: `sudo apt-get install -y build-essential python3`, `cargo +nightly install cargo-fuzz --locked`, then in `crates/<crate>/fuzz/`: `python3 -I make_seeds.py` and `cargo +nightly fuzz run <target> -- -max_total_time=600 -max_len=40000`. On Windows libFuzzer saves no reproducer; those runs do not count.
- Known-answer vectors are already converted and checked in; `convert.py` is only needed if a source changes (sources and hashes in `PROVENANCE.md`).
- M1 (`hp-store`, SQLCipher with vendored OpenSSL):
  - On Windows, install Strawberry Perl and NASM (`winget install StrawberryPerl.StrawberryPerl` and `winget install NASM.NASM`). Put `C:\Strawberry\perl\bin` and `C:\Program Files\NASM` on `PATH`. Git Bash's Perl does not work.
  - On Linux, `build-essential` is enough.
  - Anything containing SQLCipher was built for Android inside WSL, with the Linux NDK r28c in `~/android-ndk-r28c` (script in `docs/spikes/sqlcipher-check.md`).
- Android cross-builds and phone benchmarks need the Android NDK and a device on `adb`; paths in `CLAUDE.md` are for the original PC and must be adjusted. Phone benchmarks are optional for continuing; say in the report if they were skipped. Run `hp-bench --check` on a phone pinned to its fastest core, and `--no-gate` on other cores.
- The reference numbers in `HLD.md` §2.1, `docs/ALGORITHMS.md` §0.1, `docs/spikes/libcrux-check.md` and `hp-bench` were measured on a Ryzen 9800X3D desktop and a Galaxy S25 Ultra. On other hardware `--check` may fail for reasons of hardware alone; compare ratios, not absolute values, and say so in the report.
