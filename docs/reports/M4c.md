# M4c report: the crypto change (suite `0x02`: XWH, HQC-1, the AIK triple signature)

**Final (2026-12-12).** Steps 1–8, the A6 fix and the speed-ups that measured good are on `main`. The finishing items came from the Cloud helper's branch `claude/m4-finish`, which `main` was fast-forwarded to at `e7c38f3` after both gates (A3). A1–A8 are done. The old low-end profiles, and some chips from 2018 on at their slow ends, miss the first-contact targets. The owner accepted the numbers on 2026-12-12 ("The owner's acceptance", below), and answered every decision.

- Spec: `docs/spec/M4c-crypto.md` (approved by the owner; Q1–Q4 answered). Brief: `docs/briefs/M4c-crypto.md`.
- Who did what: steps 1, 3, 4, 5 and 7, the `hp-hqc` hookup and A8 by the stand-in. Step 2, step 6 and the SLH-DSA half of A5 by orch's implementor. A3 (second gate), A4, A6, A7, the old-phone farm's Linux half and the finishing items by the owner's Cloud helper agent on Linux (issue #1). The farm's other half, the Galaxy S24 and RTX runs and the Windows gates by the stand-in.

## The owner's acceptance

The owner, 2026-12-12, on issue #1 (quoted by the stand-in):

> i am happy with these numbers, just do necessary fixes. finish m4 and m4c completly with the help of the helper

and, as a correction the same day:

> i happy with the numbers but any improvements or fixes that were done to speed up to merge if they are good like do not remove them

- So the misses below are accepted as they stand. Speed-ups that measured good are merged; the ones that didn't help stay off ("Speed-ups", under A6).
- The owner's rule for old phones, earlier the same day, was every target met on chips from 2018 on, with no security sacrifice. "Phones from 2018" (under A6) shows where that holds and where it doesn't. The acceptance above came after those tables.

## Failures, misses, gaps and NOT MEASURED first

### Misses

1. **A6: the three old low-end profiles miss the first-contact targets at suite `0x02`.** On the calibration PC (`8a9c07d`) the joiner's p50 is 6.29–8.42 s against ≤ 5 s. "Old low-end as the joiner" is new: it met the targets at `0x01`. The cause is the minting of 24 request fragments instead of 13. No change that keeps the postage closes it, and "old low-end, cautious" can't meet 5 s by code alone (A6). Accepted by the owner.
2. **A6, phones from 2018 on, at the slow end of the farm's estimates:** the SC9863A, Helio A22 and Snapdragon 429 miss with either GPU estimate; the Snapdragon 439 misses with one of the two. The Snapdragon 215 and SC9832E miss even at their fast ends. Accepted by the owner.
3. **A7: the flood test stopped in its setup in some runs, on both trees** (3 of 8 at `0x02`, 4 of 6 at `0x01`). A requester's engine built its request on the engine thread and answered no command for up to 16 s; that was from M4, not M4c. **Fixed by finishing item 6:** at the tip, 8 runs of 8 pass (A7).

### Not measured

1. **No real-network run at suite `0x02`.** The friend test's accounts are suite `0x01`. `hp-store` migration 7 refuses them (owner Q1, decision 2), so they must be deleted and created again before any real run.
2. **No old phone was measured.** Every old-phone row is the simulator with rates estimated from published specs (A6, "Phones from 2018"). A device farm was offered to the owner and not taken up.
3. **SLH-DSA signing on an old SoC without the ARMv8 SHA-2 instructions** is not measured, because there is no such phone here. The estimate is up to about 6 s (HANDOFF, 2026-12-10). It is paid at account creation, device add and device revoke, not per message.
4. **No microarchitectural measurement of `hp-hqc`** (A5 residual R4). The review reads the source and lists the compiled branches; it does not time cache or address effects.
5. **One farm batch failed without its output:** `sd439-high` (`4,11.1,4.27,43`) exited 101 once on the stand-in's PC, with the PC idle. It didn't happen again in 30 runs there or in 65 runs on the Cloud helper's machine, so the cause is unknown. That row's numbers come from the rerun. `latency_table.py` now prints a failed test's last 40 lines (`7fa6f8f`), so a repeat will show the cause.

### Costs that come with suite `0x02`

| Item | Suite `0x01` | Suite `0x02` | Note |
|---|---|---|---|
| Setup message, contact | 2 751 B | 7 184 B | 2.6× |
| Setup message, invite | 4 847 B | 9 280 B | 1.9× |
| Session setup, initiator / responder (desktop) | 230 / 259 µs | 553 / 1 077 µs | not the same machine: `0x01` from M1's desktop, `0x02` from this PC (A8) |
| Session setup, initiator / responder (phone, little cores) | — | 3 884 / 7 515 µs | the slowest case measured (A8) |
| AIK sign (account, device add or revoke) | — | 101 ms (PC), 149 / 280 ms (phone, prime / little cores) | the SLH-DSA part dominates |

### Decisions (the owner's answers, 2026-12-12)

1. **`INVITE_BUNDLE_MAX` = 7 200 B** (8 × 900, the D7 item count): **confirmed** ("no problem"). The spec no longer calls it provisional.
2. **Migration 7** refuses a v6 store that holds a suite-`0x01` account, so accounts must be created again (owner Q1): **confirmed.** "yea delete all accounts, the app isnt out yet so deleting old accounts is okay app still under dev."
   - **A new owner requirement, for later:** "maybe after m10 (I want u to implement mechanism to migrate accounts into any new changes in the network or cryptography we may introduce)". Recorded in HANDOFF as a future milestone item.
3. **A2's "crossing at least two rekey epochs":** **confirmed** ("yea do all necessay testing !"). The M1 exchange test (3 channel steps per send) reaches only Braid epoch 3–4, because its queue grows for the whole run. A second test at 8 channel steps per send reaches epoch 152–188 on every device pair, and that test is how A2 is met. Both tests stay in the gate.
4. **`hp-api`'s `a_carried_bundle_survives_the_relays_restart` waits 10 s instead of 2 s:** **confirmed.** No assertion changed.
   - The 10 s is a pause in the test, not a delivery time. "Carried" is set when A hands the bundle to the link, not when B has it, and the test stops B right after.
   - Before decision 5's fix, the message reached B about 3 s after the link opened. Real chat in the friend test ran at a 27 ms round-trip p50.
5. **A new message waited behind older copies on a carrier link** (`hp-route`): the owner said "do the fix only if it doesnt affect security or privacy". **Built**, under the conditions the stand-in set (decision 5 below).
6. **A6's old low-end misses: accepted** with the numbers ("The owner's acceptance").

#### Decision 5: a new message ahead of older spray copies

**What the wait was.** In the restart test, A's plan on its new link to B held 87 of A's own bundles, all case R (spray copies for others to carry, class 3):
- 66 content chunks (`Envelope::Chunk`, no ack): A's identity objects for C (manifest, prekey record, address key set; about 24 KB at 370 B a chunk);
- 19 fragments of an invite on its LAN tag (no ack);
- 2 ratchet messages with an ack.

None is a copy that C has acknowledged. Chunks and fragments carry no ack, so they are sprayed until they expire (72 h). B takes 64 bundles at once and then 8 a second (`TOKEN_BURST`, `TOKEN_RATE_M`), and names the rest in a `Refused` every 200 ms. A put each refused bundle at the back of its queue, and a new message joined the back too, so it waited about 18 s in a router test.

**Online contacts too.** The same wait can hit a message to an online contact when it goes through a relay or carrier link that has just come up while spray copies are pending. A message on a direct link (case D) never waited.

**The change** (`hp-route`, `place_own`, `fe571b9`; spec `M3-link-node-api.md` (b)):
- A new own bundle goes after the queued own bundles of its class or a lower one, not at the back; for case R it goes ahead of the current plan's own case-R spray copies.
- Queued own bundles to the same destination tag move up with it and stay ahead of it, so per-destination order on the link is kept.
- A refused own bundle goes back the same way; a refused spray copy of the plan goes to the back, as before.
- Only the order of the router's own queue changes.

**Against the conditions:**
- No constant changes; the token bucket is untouched.
- No new message type or field. Bundles look as before: an ack-less bundle carries a random commitment where an acked one carries its ack, so a peer can't tell messages from setup copies by their fields.
- What a peer could already see: a bundle queued after the plan was already recognisable by its place at the end. Now that same set comes first. No new information.
- Nothing stored, carried or refused changes, nor for how long.
- Order: bundles to the same destination tag keep their order on the link, and the receiver already holds an envelope that comes early (§6.5).
- The rule uses only what the router knows locally: own against carried, this plan's copies against later bundles, and the destination tag, which every bundle carries in the clear. It never reads bundle contents.

**Caveats:**
- A carrier's onward order is its own plan's (postage, expiry, random), so the change speeds the first hop.
- A destination tag can change with its epoch, so two bundles for the same contact in different epochs are not tied together. The receiver's hold for early envelopes covers that case.

**Tests:**
- `a_new_own_message_goes_ahead_of_older_spray_copies_on_a_carrier_link`: the message reaches C 18.3 s after it is sent without the change, 0.3 s with it.
- `a_new_own_message_never_goes_ahead_of_an_older_bundle_to_the_same_tag`: an older bundle to the same tag still arrives first. A version without the same-tag rule fails it.
- The `hp-route` tests and the netsim acceptance tests are in the gate (A3).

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
| 8 | `hp-bench`: XWH, HQC-1 and AIK rows; the desktop and phone runs | `fe842f2` |
| A6 fix | `hp-node`, `hp-route`: the link binding goes first; a bundle the inviter can't keep is named in `Refused` and sent again at once | `93e7c4a` |
| Speed-ups | `hp-mint-gpu`: (b) round 1's fixed part on the CPU once per call; (h) the rotate as a shift and a bit-field insert; (k) a workgroup after a known hit skips its hashes; workgroups of 128 | `bfbe73f`, `9ea6424`, `c12ee9c`, `cb314a1` |

**Finishing items** (Cloud helper, branch `claude/m4-finish`, reviewed and gated on Windows by the stand-in before `main`):

| Item | Work | Commits |
|---|---|---|
| 1 | `hp-mint-gpu`: a lost GPU doesn't stop the app. An uncaptured-error handler and a device-lost callback set `broken`, which is checked before every `submit` and `poll`; the device isn't touched after. The residue (a loss first seen inside `poll`) is on the §8 audit list | `e10e712` |
| 1a | `hp-crypto`, `hp-mint-gpu`: burst stamping, speed-ups (g)+(j), with the S24 fixes (no fence wait under 5 ms; a lost device fails the call) | `c1f4f3a` |
| 1b | `vendor/wgpu-hal`: two upstream fixes for Imagination GPUs (a `vkQueueSubmit` crash on PowerVR drivers, which a signal handler can't catch) | `ad9223e` |
| 1c | `hp-node`: an outbox burst is minted as one `PostageBurst` | `8045689` |
| 2 | `hp-session`: the store-only item encodings are built with the store feature, so `hp-sim`'s clippy passes (M4's open item) | `f1a10dd` |
| 3 | `hp-netsim`: `latency_table.py --phones FILE`, a failed test's last 40 lines, and `old-phones-2018.tsv` with every farm row | `d84341b`, `7fa6f8f`, `2c9bf5d` |
| — | `docs/spec/M4c-crypto.md` §8: the PowerVR case patched; P2 and P3 on the audit list | `31befff` |
| — | `hp-crypto`: the burst test checks the early start without a race (it failed on Windows) | `aa08527` |
| Decision 5 | `hp-route`: a new own message goes ahead of older spray copies on a carrier link | `fe571b9` |
| 4 | This report | `fd1ff28` |
| 6 | `hp-node`: a first request's work and postage are built off the engine thread, so the engine answers commands meanwhile (A7) | `e7c38f3` |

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

**Final gate, on the finished tree (2026-12-12).** Both machines ran the Linux command list below, crash test included, in release mode.
- **At `fd1ff28`, the whole workspace, both machines, the same counts:**
  - clippy `-D warnings`: clean on all 17 `hp-*` crates;
  - tests per crate at `HP_CRASH_STRIDE=10`: 349 passed, 0 failed, 8 ignored;
  - `hp-netsim` single-threaded: 46 passed, 0 failed, 9 ignored. Acceptance 8 passed in 552 s (Windows) / 568 s (Linux); app 11 passed in 483 s / 525 s;
  - in all, 395 passed, 0 failed, 17 ignored. Privacy `--tree`: clean.
- **At `e7c38f3` (item 6 changes only `hp-node`):**
  - **Windows (stand-in):**
    - clippy clean on `hp-node` and `hp-api`;
    - at stride 10: `hp-node` 33 passed, 1 ignored; `hp-api` 3 passed, 1 ignored;
    - `the_engine_answers_while_a_request_is_built`: 3 of 3;
    - the crash test (`crash-points`, stride 10): passed in 185 s;
    - `hp-netsim` single-threaded: 46 passed, 9 ignored (acceptance 8 in 556 s, app 11 in 481 s);
    - privacy: clean.
  - **Linux (Cloud helper):**
    - clippy clean on all 17 crates;
    - `hp-node` 33 passed, 1 ignored; `hp-api` 3 passed, 1 ignored;
    - `two_nodes` 8 of 8;
    - the crash test: passed in 200 s;
    - `hp-netsim`: 46 passed, 9 ignored (acceptance 574 s, app 514 s);
    - A7: 8 of 8;
    - privacy: clean.
  - **The Galaxy S24 (stand-in):** `two_nodes` built for Android at `e7c38f3`, 8 of 8 passed. `the_engine_answers_while_a_request_is_built` passed 4 of 4, with the test's slow-minting model on the phone's own cores. One run with output: the request reached A after 15.3 s; 141 `Stats` were answered meanwhile, the slowest in 22.5 ms (the test's bound is 1 s).
- The earlier gates follow.

**Windows (stand-in, release, on the pushed tree):**
- clippy `-D warnings` on all 17 `hp-*` crates, all targets;
- 379 tests passed, 0 failed, 17 ignored;
- the crash test at stride 10 in the gate, and at stride 1 on its own (1 301 s);
- `hp-netsim` single-threaded: acceptance 8 passed (604 s), app 10 passed (479 s).

**Linux (Cloud helper, `a8566c2`, run alone on the machine):** green, with the same counts.
- Linux x86-64, 4 cores, rustc 1.100.1, clippy 0.1.100. The same commands as on Windows:
  - `cargo clippy -p <crate> --all-targets --all-features -- -D warnings` over the 17 `hp-*` crates;
  - `HP_CRASH_STRIDE=10 cargo test --release -p <crate> --no-fail-fast` per crate;
  - `cargo test --release -p hp-netsim --no-fail-fast -- --test-threads 1`;
  - `HP_CRASH_STRIDE=10 cargo test --release -p hp-node --features crash-points --test crash` (the per-crate run skips it: it needs that feature).
- clippy clean; 379 passed, 0 failed, 17 ignored.
- `hp-netsim` single-threaded: acceptance 8 passed, 1 ignored (the flood, A7), in 674 s; app 10 passed, 8 ignored, in 533 s; every other test file passed.
- `hp-api`'s `a_carried_bundle_survives_the_relays_restart` passed with the 10 s wait.
- `hp-session`'s crash test at stride 1 on its own, at `93e7c4a`: 840 restarts (420 persist points, before and after commit), passed in 374 s.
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

**Met on the flagship and budget profiles, missed on the three old low-end profiles. Accepted by the owner, 2026-12-12.** `crates/hp-netsim/latency_table.py`, phone-profile conditions × 30 runs, IW 20, seed 1, internet paths. Targets: knock p50 ≤ 3 s; joiner and inviter p50 ≤ 5 s, p95 ≤ 8 s. Cells are p50 / p95 for the knock and p50 / p95 / worst for contact, in seconds.

**The stand-in's calibration PC, `8a9c07d` (the authoritative table for these four rows):**

*Mark (2026-12-31): the rows with a slowed phone were measured with a model that was wrong in two ways: bursts of stamps that overlapped had the whole phone each, and a stamp's time went by how fast the test PC was at that moment. They can be off either way until they are run again (M4 §15.16, "One phone for all bursts").*

| Condition | Knock (p50 ≤ 3) | At the joiner (p50 ≤ 5, p95 ≤ 8) | At the inviter (p50 ≤ 5, p95 ≤ 8) |
|---|---|---|---|
| Budget 2022, cautious, both sides | 2.27 / 3.77 | 4.43 / 5.63 / 5.68 | 4.15 / 5.00 / 5.22 |
| Old low-end as the joiner | 2.22 / 3.52 | 6.29 / 7.73 / 8.22 ✗ | 5.95 / 7.23 / 7.83 ✗ |
| Old low-end on both sides | 2.41 / 3.47 | 7.03 / 9.35 / 9.98 ✗ | 6.24 / 8.84 / 9.49 ✗ |
| Old low-end, cautious, both sides | 2.31 / 3.75 | 8.42 / 11.04 / 11.21 ✗ | 7.87 / 10.54 / 10.79 ✗ |

- The GPU shader changes since `8a9c07d` ((b), (h), (k), workgroups of 128, the burst) don't change the sim, which models the GPU by its rate.

**The Cloud helper's Linux machine (x86-64, 4 cores), all seven rows: the cross-check.** Each tree ran alone. This machine is slower than the calibration PC on the CPU-bound rows ("old low-end as the joiner": 7.77 s here against 6.29 s there), so its old rows count only as a cross-check.

`93e7c4a` (suite `0x02`, with the A6 fix; the same sim as `8a9c07d`):

*Mark (2026-12-31): the rows with a slowed phone were measured with a model that was wrong in two ways: bursts of stamps that overlapped had the whole phone each, and a stamp's time went by how fast the test PC was at that moment. They can be off either way until they are run again (M4 §15.16, "One phone for all bursts").*

| Condition | Knock (p50 ≤ 3) | At the joiner (p50 ≤ 5, p95 ≤ 8) | At the inviter (p50 ≤ 5, p95 ≤ 8) |
|---|---|---|---|
| Flagship on both sides | 1.87 / 3.56 | 3.22 / 5.35 / 5.55 | 2.98 / 4.73 / 5.08 |
| Budget 2022 as the joiner | 2.13 / 3.24 | 4.01 / 4.97 / 5.16 | 3.54 / 4.56 / 4.60 |
| Budget 2022 on both sides | 2.07 / 3.26 | 4.17 / 5.42 / 5.46 | 3.64 / 4.85 / 5.13 |
| Budget 2022, cautious, both sides | 2.03 / 3.46 | 4.95 / 6.37 / 6.78 | 4.68 / 5.88 / 6.52 |
| Old low-end as the joiner | 1.72 / 3.14 | 7.77 / 9.17 / 9.93 ✗ | 7.61 / 8.86 / 8.98 ✗ |
| Old low-end on both sides | 1.91 / 3.21 | 7.92 / 9.86 / 10.64 ✗ | 7.35 / 9.42 / 10.17 ✗ |
| Old low-end, cautious, both sides | 2.13 / 3.12 | 11.08 / 14.05 / 14.98 ✗ | 10.69 / 13.48 / 14.70 ✗ |

`75f5aa4` (suite `0x01`), the baseline on the same machine:

*Mark (2026-12-31): the rows with a slowed phone were measured with a model that was wrong in two ways: bursts of stamps that overlapped had the whole phone each, and a stamp's time went by how fast the test PC was at that moment. They can be off either way until they are run again (M4 §15.16, "One phone for all bursts").*

| Condition | Knock (p50 ≤ 3) | At the joiner (p50 ≤ 5, p95 ≤ 8) | At the inviter (p50 ≤ 5, p95 ≤ 8) |
|---|---|---|---|
| Flagship on both sides | 2.15 / 3.25 | 3.17 / 4.90 / 5.32 | 2.78 / 4.47 / 5.09 |
| Budget 2022 as the joiner | 2.07 / 3.14 | 3.24 / 3.96 / 4.93 | 2.99 / 3.78 / 4.70 |
| Budget 2022 on both sides | 2.17 / 3.23 | 3.37 / 4.70 / 5.63 | 3.00 / 4.41 / 5.18 |
| Budget 2022, cautious, both sides | 2.16 / 3.24 | 3.50 / 5.00 / 5.32 | 3.17 / 4.67 / 4.70 |
| Old low-end as the joiner | 1.97 / 3.25 | 4.45 / 6.21 / 6.38 | 4.17 / 5.97 / 6.13 |
| Old low-end on both sides | 1.78 / 3.23 | 5.04 / 6.31 / 8.51 ✗ | 4.64 / 6.01 / 7.91 |
| Old low-end, cautious, both sides | 1.88 / 3.59 | 7.03 / 8.63 / 9.79 ✗ | 6.76 / 8.30 / 9.79 ✗ |

- **The first run at suite `0x02` (`a8566c2`, before the fix) missed in every row**, at the joiner, the inviter or both; the inviter's p95 was 25–46 s. The knock met its target everywhere.
  - The cause (stand-in): the joiner sent its identity (69 bundles at `0x02`, without postage) ahead of its link-binding answer. That was more than the inviter lets wait on a link it has not bound (`PARK_MAX`, `PARK_MS` in `hp-route`).
  - The bundles that could not wait were dropped without a word, and came again only with their stamp, 20 s later (`STAMP_LATER_MS`).
  - The fix (`93e7c4a`, approved by the owner): the link binding goes first; a bundle the inviter cannot keep is named in a `Refused` message and sent again at once; a regression test (`a_budget_joiner_makes_first_contact_without_the_late_stamp`). No §17 constant changed, and every bundle is checked and stamped or not as before.
  - Security review of the fix (Cloud helper, issue #1): nothing weakened.
- **With the fix, no contact waits for the 20 s stamp.** The flagship and the four budget rows meet every target.
- **The three old low-end rows miss.** "Old low-end as the joiner" is a new miss: it met the targets at `0x01`. The other two also missed at `0x01`, by less.
- **The added time follows the phone's minting speed, not the network.** The joiner's p50 against `0x01` (the Linux machine): flagship +0.05 s, budget +0.77 / +0.80 / +1.45 s, old low-end +3.32 / +2.88 / +4.05 s.
- **The cause is the contact request's postage** (`latency_first_contact_timeline`, 8 runs on each tree with the "old low-end as the joiner" profile and `HP_NODE_TRACE=1`):
  - The request is 24 fragments at `0x02` against 13 at `0x01`. Each is a bundle stamped at `POSTAGE_BITS_MSG` (22 bits).
  - The cost per fragment did not change (about 0.22 s on average on that profile, on both trees). 11 more fragments ≈ 2.4 s, close to the 2.9–3.3 s added.
  - At `0x02` the link to the inviter was up 1–7 s before the last fragment was minted in all 8 runs, and contact followed the last fragment by 0.2–0.4 s. At `0x01` the network was the limit in 2 of 8 runs.
- **Per run** (old low-end as the joiner, the Linux machine; seconds from the moment the joiner starts building the request, about 0.3 s after it has the invite bundle; "contact" is when the joiner starts building its identity bundles):

| Run | `93e7c4a`: fragments | last minted | link up | contact | `75f5aa4`: fragments | last minted | link up | contact |
|---|---|---|---|---|---|---|---|---|
| 0 | 24 | 4.16 | 1.90 | 4.34 | 13 | 3.19 | 1.45 | 3.34 |
| 1 | 24 | 6.17 | 2.82 | 6.54 | 13 | 2.23 | 0.73 | 2.56 |
| 2 | 24 | 4.05 | 1.90 | 4.32 | 13 | 3.77 | 1.51 | 4.01 |
| 3 | 24 | 7.64 | 2.73 | 8.00 | 13 | 2.22 | 2.39 | 3.13 |
| 4 | 24 | 4.02 | 0.91 | 3.91 | 13 | 3.11 | 0.58 | 3.36 |
| 5 | 24 | 3.28 | 1.37 | 3.54 | 13 | 2.65 | 2.04 | 2.97 |
| 6 | 24 | 7.33 | 0.05 | 7.53 | 13 | 2.63 | 2.95 | 3.27 |
| 7 | 24 | 7.66 | 1.01 | 8.04 | 13 | 3.96 | 1.16 | 4.82 |

- **The model, measured per bundle on the calibration PC** (stand-in; a temporary print, reverted; old-b, 8 runs):
  - The joiner mints 26 stamps: the request's own, its 24 fragments, and the link binding, minted in its own task beside the fragments.
  - The modelled rate is 22.2–26.0 M tries/s, 22.8 typical, against the 26.1 the profile means: the host's contention makes the sim on that PC about 13 % pessimistic in the minting. No model change was made.
  - So minting is 4.4–5.7 s of each run's 5.3–6.5 s. Before it: about 0.35 s (bundle, request built). After it: about 0.45 s to `ContactAdded`.
  - Each concurrent mint task gets its own modelled cores, which is optimistic.
- **A bound for "old low-end, cautious"** (stand-in): the inviter's contact needs 25 stamps at 2^22 expected tries each, about 105 M tries. At the profile's 13.4 (CPU) + 6 (GPU) = 19.4 M tries/s, minting alone averages 5.4 s, above the 5 s p50 target before any network. With the CPU minter at its floor, only the GPU share can move: +30 % on the GPU still leaves about 5.0 s. So that row needs other rates or the owner's decision; code alone can't close it.
- **Ruled out because they lower security or can't work:**
  1. **Pre-minting the stamps before the invite is opened:** a bundle's id is a hash of its content, and the content needs the inviter's bundle.
  2. **Minting the fragments in parallel instead of all cores on one:** the same total work, and it waits on the unluckiest fragment (the reason for the M4 latency pass's one-at-a-time order).
  3. **One stamp for the whole request at higher bits:** the same expected work with a worse p95 (one geometric draw instead of the sum of 24), and a wire change.
  4. **No stamp on fragments sent over the invite's punched link:** lowers the postage for anyone who holds a link.
  5. **Fewer, larger fragments (`FRAGMENT_DATA_LEN`):** a constant change that lowers the work per request, so a flood gets cheaper.
  - Any change that lowers the work of a valid request lowers an attacker's cost equally. Only better use of the honest phone's hardware, and less time that isn't minting, are free. "Speed-ups" below lists what was tried.

#### Phones from 2018 (the owner's acceptance)

The owner's rule (2026-12-12): every target met on chips from 2018 on, with no security sacrifice. The owner then accepted the numbers below as they are. Every row runs `main` `2f7fdfb` at full security, both sides old, 30 runs, with `latency_table.py --phones crates/hp-netsim/old-phones-2018.tsv`.

**Method.** No old phone was measured. Each chip's rates are estimates from published specs, run in the simulator at a slow end and a fast end (`HP_SIM_OLD_PHONE` = threads, slowdown, mint slowdown, GPU rate).
- **CPU minting:** the S24's A520 measures 151 cycles a nonce. An A53 runs a 128-bit integer vector op at about one a cycle (llvm-project#237523, measured on a Raspberry Pi 3). So the A53 takes 250–360 cycles a nonce, × 0.7 for a hot phone at the slow end. An A55 is taken as an A53, which is cautious.
- **Calibration:** the stand-in's PC at 58.9 M tries/s per minter thread. Mint slowdown = 4 × 58.9 ÷ the phone's CPU rate. The Cloud helper's rows ran at 2 threads on a machine at 37.31 M/s per thread, with the slowdown × 1.579, so the same phone rate is modelled. The two machines agree within 0.13 s at p50 on the Snapdragon 625 and 0.01 s on the SC9863A with its GPU.
- **GPU minting, two estimates** (`M tries/s` in the GPU column):
  - **Lane-cycles:** the Adreno 750 measures 1.63–1.90 G nonces/s, which is 808–851 lane-cycles a nonce (1536 lanes at 903–1000 MHz). Each GPU's rate = its integer lanes × clock ÷ those cycles; the slow end takes the lowest clock × 0.7. A PowerVR Rogue lane has one INT32 multiply-add slot a clock against two FP32, so this is the lower estimate for PowerVR.
  - **Per GFLOPS:** FP32 GFLOPS × the Adreno 750's measured 0.53–0.68 M/s per GFLOPS; the slow end is halved. This is the lower estimate for the Adreno 504 and 505.
  - Both assume Adreno 5xx and PowerVR do the same integer work per lane-cycle as Adreno 7xx, which nothing published confirms.
- **GPU support:** Geekbench 5 Vulkan compute scores show compute kernels running on the GE8320 (88–101) and IMG8322 (114; one kernel scored 0) drivers, and on the Mali-G52 MP1 (602). The Adreno 308 (Snapdragon 425 and 215) has no compute shaders (GLES 3.0, no Vulkan). The Mali-T820 (SC9832E) has compute only through GLES 3.1, which needs wgpu's `gles` backend, not built today. The CPU re-checks every GPU nonce either way.
- **Sources:** per row in `old-phones-2018.tsv`. Release dates: Qualcomm's announcement of the Snapdragon 632/439/429 (2018-06-26); Notebookcheck for the Helio P35 (late 2018) and SC9863A (2018-11-27); GSMArena for the Helio A22 (2018-07-17) and the Snapdragon 215 (2019); Notebookcheck for the Exynos 850 (2020). GPU figures: Wikipedia's Adreno and PowerVR tables, Notebookcheck's GE8320 and GE8322 pages, WikiChip, Imagination's Rogue USC guide.
- "Made in 2018 and up" is read as the chip's release year, not the year a phone was built.

**Slow end** (joiner p50 / p95 / worst; ✗ marks a miss at the joiner or the inviter). "C" is the Cloud helper's machine, "S" the stand-in's PC.

*Mark (2026-12-31): the rows with a slowed phone were measured with a model that was wrong in two ways: bursts of stamps that overlapped had the whole phone each, and a stamp's time went by how fast the test PC was at that moment. They can be off either way until they are run again (M4 §15.16, "One phone for all bursts").*

| Chip (year) | GPU | Lane-cycles: GPU, knock, joiner, inviter | Per GFLOPS: GPU, knock, joiner, inviter |
|---|---|---|---|
| Exynos 850 (2020) | Mali-G52 MP1 | — | 9: 2.41 / 3.23; 4.85 / 5.86 / 6.01; 4.24 / 5.23 / 5.37 (C) |
| Helio P35 (2018) | GE8320 | 8: 2.15 / 3.39; 4.92 / 6.20 / 6.25; 4.32 / 5.58 / 5.79 (C) | 11: 2.29 / 3.51; 4.65 / 5.83 / 7.71; 4.18 / 5.33 / 7.34 (S) |
| Snapdragon 439 (2018) | Adreno 505 | 17: 2.24 / 3.32; 4.57 / 5.54 / 6.91; 4.08 / 5.03 / 5.49 (C) | 11: 2.26 / 3.80; 5.38 / 6.43 / 6.44 ✗; 4.67 / 5.81 / 5.82 (S) |
| SC9863A (2018) | IMG8322 | 7: 2.12 / 3.26; 5.94 / 7.44 / 9.81 ✗; 5.39 / 6.97 / 9.49 ✗ (C) | 9: 2.06 / 3.30; 5.93 / 8.30 / 8.44 ✗; 5.45 / 7.46 / 7.69 ✗ (S) |
| Snapdragon 429 (2018) | Adreno 504 | 12: 1.81 / 3.08; 5.90 / 6.98 / 7.92 ✗; 5.36 / 6.50 / 7.55 ✗ (C) | 8: 1.96 / 3.31; 6.89 / 8.62 / 8.81 ✗; 6.34 / 8.03 / 8.21 ✗ (S) |
| Helio A22 (2018) | GE8320 | 8: 2.07 / 3.63; 6.48 / 8.31 / 9.17 ✗; 5.86 / 7.92 / 8.44 ✗ (C) | 11: 2.13 / 3.28; 6.28 / 7.85 / 8.60 ✗; 5.69 / 7.40 / 8.07 ✗ (S) |
| Snapdragon 215 (2019) | Adreno 308, no compute | not run: the fast end misses | |
| SC9832E (2018) | Mali-T820, GLES only | not run: the fast end misses | |

- A first P35 run with the lane-cycle GPU (C) read 4.83 / 7.52 / 8.72 with a stray build on the machine for about 2 minutes; the row above is the clean rerun.
- **Without a GPU** the slow ends are: P35 5.19 / 6.59 / 7.03 ✗ (C), SC9863A 7.35 / 8.79 / 9.22 ✗ (C).

**Fast end:**

*Mark (2026-12-31): the rows with a slowed phone were measured with a model that was wrong in two ways: bursts of stamps that overlapped had the whole phone each, and a stamp's time went by how fast the test PC was at that moment. They can be off either way until they are run again (M4 §15.16, "One phone for all bursts").*

| Chip | GPU (M/s) | Knock | At the joiner | At the inviter |
|---|---|---|---|---|
| Helio P35 | none | 2.10 / 3.46 | 3.76 / 5.65 / 6.16 | 3.26 / 5.12 / 5.37 (C) |
| SC9863A | IMG8322, lane-cycles (11) | 2.04 / 3.29 | 4.66 / 6.16 / 6.75 | 4.14 / 5.42 / 5.68 (C) |
| SC9863A | none | 1.96 / 3.38 | 4.49 / 5.63 / 6.24 | 3.94 / 5.15 / 5.39 (C) |
| Snapdragon 439 | Adreno 505, per GFLOPS (43) | 2.56 / 3.77 | 4.51 / 6.76 / 7.23 | 3.95 / 5.88 / 6.85 (S, the rerun) |
| Snapdragon 429 | Adreno 504, per GFLOPS (21) | 2.28 / 3.65 | 4.40 / 5.43 / 6.42 | 3.90 / 5.03 / 5.50 (S) |
| Helio A22 | GE8320, lane-cycles (13) | 2.12 / 3.43 | 4.65 / 5.97 / 6.13 | 4.05 / 5.30 / 5.60 (C) |
| Helio A22 | GE8320, per GFLOPS (28) | 2.08 / 3.51 | 4.37 / 5.91 / 6.61 | 3.55 / 5.21 / 5.85 (S) |
| Helio A22 | none | 2.06 / 3.53 | 5.33 / 6.82 / 8.35 ✗ | 4.60 / 6.43 / 8.48 (S) |
| Snapdragon 215 | none (no compute) | 1.69 / 3.13 | 9.06 / 12.46 / 12.69 ✗ | 8.56 / 11.64 / 12.00 ✗ (S) |
| SC9832E | none | 2.37 / 3.75 | 7.74 / 10.04 / 10.35 ✗ | 7.25 / 9.65 / 9.66 ✗ (S) |
| SC9832E | Mali-T820 via `gles`, per GFLOPS (7) | 1.94 / 3.53 | 6.63 / 8.13 / 8.43 ✗ | 5.95 / 7.43 / 7.67 ✗ (S) |

- The SC9863A's two fast-end rows (with and without the GPU) differ by 0.17 s at p50 in the wrong direction. That's run-to-run spread, about the size of the GPU's share at that end.
- **Where the chips from 2018 on stand:**
  - **Slow end:** the Exynos 850 and Helio P35 pass. The Snapdragon 439 passes with the lane-cycle estimate and misses by 0.38 s with the per-GFLOPS one. The SC9863A (+0.9 s), Snapdragon 429 (+0.9 s) and Helio A22 (+1.3 s) miss with either.
  - **Fast end:** the P35, SC9863A, Snapdragon 439, Snapdragon 429 and Helio A22 pass (the A22 only with its GPU). The Snapdragon 215 and SC9832E miss: their GPUs can't help today, and their CPUs are the slowest in the farm.
  - The misses follow the minting rate: a faster GPU or CPU estimate gives a faster row, and the knock, which mints little, meets its target everywhere. In the P35 slow-end trace (issue #1), minting the 24 request stamps took 3.2 s of the joiner's 5.2 s p50, and no other step took over 0.5 s.
- **Open, for the owner:** many Snapdragon 215 and SC9832E phones shipped Android Go with a 32-bit-only userspace, which can't install an `arm64-v8a`-only app. Whether those two chips count for the rule is the owner's call.

**Chips from before 2018, for context** (slow end unless marked):

| Chip (year) | GPU (M/s) | Knock | At the joiner | At the inviter |
|---|---|---|---|---|
| Snapdragon 625 (2016) | Adreno 506 (15) | 2.05 / 3.27 | 4.41 / 6.36 / 6.43 | 3.84 / 5.41 / 5.56 (C) |
| Snapdragon 625 (2016) | Adreno 506 (15) | 1.81 / 3.76 | 4.28 / 5.83 / 6.23 | 3.74 / 5.60 / 5.92 (S) |
| Snapdragon 450 (2017) | Adreno 506 (15) | 2.09 / 3.28 | 4.38 / 5.63 / 6.56 | 3.85 / 4.97 / 6.05 (S) |
| Exynos 7870 (2016) | none | 2.16 / 3.19 | 6.65 / 7.45 / 8.15 ✗ | 5.97 / 7.07 / 7.56 ✗ (C) |
| Exynos 7870, fast end | Mali-T830 (15) | 1.79 / 3.11 | 3.99 / 5.35 / 5.48 | 3.43 / 4.65 / 4.88 (C) |
| Snapdragon 425 (2016) | none | 2.20 / 3.54 | 12.61 / 15.40 / 16.02 ✗ | 11.99 / 14.58 / 15.40 ✗ (S) |

- The Snapdragon 425's Adreno 308 has no compute shaders, so its 105 M tries run on the CPU alone; even at an optimistic 22.4 M/s that is 4.7 s of minting.

#### Speed-ups

The owner's rule for all of them: "always speed things up, but never at the cost of security". Each one below keeps the same math, the same postage per bundle, the same smallest nonce and the same checks. Every GPU nonce is re-checked on the CPU.

**Built, on `main`** (`hp-mint-gpu`; the stand-in measured on the Galaxy S24, 41 stamps at 22 bits, alternating builds, the same nonces):
- **(b)** round 1's fixed part computed once per call on the CPU (`bfbe73f`): GPU + 1 thread 0.271 → 0.242 s, 9 rounds each (−11 %).
- **(h)** the rotate as a shift and a bit-field insert, **(k)** a workgroup that starts after a known hit skips its hashes (the smallest nonce is still kept), and workgroups of 128 (`9ea6424`, `c12ee9c`, `cb314a1`): GPU + 1 thread 0.251 → 0.209 s, GPU + 2 threads 0.255 → 0.222 s, 9 rounds each.

**Built, on `main` (from `claude/m4-finish`):**
- **(g)+(j), burst stamping** (`c1f4f3a`, `8045689`): a first contact's stamps are minted as one burst. While the CPU finishes one bundle, the GPU helper already searches the next, with two calls queued and smaller ranges a call. Before it, the call that found a hit ran to its end, so bursts ran at 55–65 % of the GPU's raw rate. The S24 at `aa08527` (stand-in; 41 stamps at 22 bits, 3 alternating rounds per thread count, n = 9 a cell, mean seconds):

  | CPU threads | GPU + 1 thread | GPU + threads, one call at a time | Burst + threads |
  |---|---|---|---|
  | 1 | 0.214 | 0.204 | **0.177** (−13 %) |
  | 2 | 0.208 | 0.198 | **0.141** (−29 %) |

  - Every probe found the Adreno 750 (Vulkan, 1.17–1.27 G nonces/s). The same nonces in all 18 runs, no device loss, no panic. The `hp-mint-gpu` tests pass on the phone (`gpu.rs` 2/2, lib 9/9), the lost-device and uncaptured-error tests included.
  - A burst saves a few hundredths of a second per first contact on the S24, where the GPU is fast. The same share of GPU time is worth more on a slow GPU.
  - While a second call could be queued, the GPU's thread waits up to 250 µs on its channel for the next call (`NEXT_CALL_WAIT`). Windows rounds such a wait up to its timer's granularity (1 ms or more), so the next call can come later there; the stand-in kept the wait, since a spin would cost CPU and battery on phones, where the wait is precise.
  - Two bugs the S24 found were fixed first: the Adreno 750's driver lost the device on fence waits of 250 µs, so no fence wait is now under 5 ms; and a lost device fails its call instead of being touched again.
  - Nothing is minted before the tap, and nothing is kept after a dropped burst.

**Tried, not merged:**
- **(f), the joiner's link-binding answer minted while it waits for the offer** (`412db4e`, `890be7e`, `48da85b`, kept on the Cloud helper's branch for the record). It was sent only on a session-authenticated offer for its link, and dropped and wiped otherwise, with a test for each.
  - **An ordering bug, found and fixed in `48da85b`:** when the offer arrived during the early mint (11 of 30 runs), the inviter's ack came with it and sent the joiner's 68 identity bundles at once, ahead of the answer, on a link the inviter hadn't bound. The inviter parked them and its bucket filled: the answer took up to 8.34 s to arrive, and the two slowest runs were 17.00 and 10.95 s. With the fix (old-b, 30 runs, the Linux machine): joiner 7.37 / 10.95 / 17.00 → 7.11 / 9.60 / 10.11, inviter 7.04 / 10.63 / 16.46 → 6.74 / 9.26 / 9.92.
  - **Paired against `main`, old-b:**

    | Machine | Tree | Joiner p50 / p95 / worst | Inviter p50 / p95 / worst |
    |---|---|---|---|
    | Calibration PC, 30 runs each | `main` `2f7fdfb` | 5.89 / 7.93 / 8.23 | 5.64 / 7.53 / 7.75 |
    | | (f) with the fix | 6.07 / 7.62 / 10.14 | 5.67 / 7.42 / 9.71 |
    | | `main` again | 5.92 / 7.78 / 8.94 | 5.52 / 7.28 / 8.44 |
    | Linux machine, 2 rounds × 15, alternating | `main` | 7.38 / 9.24 / 9.49 | 7.10 / 8.72 / 8.78 |
    | | (f) with the fix | 7.29 / 9.71 / 10.60 | 6.79 / 9.33 / 10.34 |

  - No measured gain at p50 and a worse worst run, for 400 lines that hold session secrets between steps and a new ordering rule. Not merged (the stand-in's decision, under "security first"). Why the shorter wait for the answer didn't reach the totals is not known.
- **(i), the GPU plus 2 CPU threads when the GPU is at least 4× the CPU:** on the S24 with (b), CPU threads beside the GPU make bursts slower (1–2 threads about 0.26 s, 4 threads 0.29 s, 6–8 threads 0.32 s). Not merged.
- **The single-use request's 768 B of zero tokens (24 → 22 fragments):** lowers the work of a junk request by 8 %, so it is a security cost. Declined by the owner.

**Built after the acceptance:**
- **The request built off the engine thread** (A7's setup stop; finishing item 6): the same work and checks, only the thread changes. The engine now answers commands while a request is built (A7).

**Ideas, not built:**
- **The desktop app's build profile:** with LTO at `"z"` the minter is 2.2× slower on the S24's cores (48.0 / 149.1 against 22.2 / 66.3 ns a try, big / little core), 1.44× on x86. The Android app is built without LTO (its `rlib` crate type), so its hp-* crates keep opt 3 and lose nothing. `hushpeer-desktop` is a `bin` at `"z"` with thin LTO. Proposal for the UI milestone: `hushpeer-desktop` at opt 3 (+0.3 MB). Neither app links the node yet.

**Checked and dropped:**
- Pre-minting: a bundle's id hashes its content.
- (d) Identity bundles built early: they take 15 ms.
- (e) "Start before the tap": declined by the owner, because it would fetch the invite bundle before the person decides.
- A faster CPU minter: at its floor on the A53 model (`llvm-mca`), and a NEON path would need `unsafe` in crates that forbid it.
- A faster HQC multiply: the faster ones leak timing.

### A7: the flood

**Passes every time at the tip, 8 runs of 8: every run got through its setup** (Cloud helper). Finishing item 6 builds the request off the engine thread, so a requester's engine answers commands while its request is built. `cargo test --release -p hp-netsim --test acceptance -- --ignored --exact ten_thousand_junk_requests_while_the_inviter_is_offline --test-threads 1`, alone on the same machine as A6.

| | tip, item 6 (`0x02`) | `93e7c4a` (`0x02`) | `75f5aa4` (`0x01`) |
|---|---|---|---|
| Runs | 8 | 8 | 6 |
| Passed | 8 | 5 | 2 |
| Stopped in setup | 0 | 3 | 4 |
| B's held message at A | 0.30–0.67 s | 0.42–0.52 s | 0.18–0.19 s |
| C's request at A | 0.30–0.67 s | 0.42–0.52 s | 0.18–0.19 s |
| S's request at A | 69.4–80.7 s | 78.7–82.0 s | 37.7–39.1 s |
| Protected mode | at 21 stored requests, every run | at 21 stored requests, every pass | at 21 stored requests, every pass |

- Times are after A's return. Every run handed R over a million junk requests in 145 s (1.05–1.13 M at the tip). A run takes 320–330 s.
- **S's request reaches A about twice as late at `0x02`** as at `0x01`, inside the test's 300 s. That fits the request's 24 fragments against 13.
- **The setup stops before item 6:** a requester's engine (S, once a valid requester) did not answer the test's `Stats` command within the 10 s that `request_built` allows.
  - One run with `HP_NODE_TRACE=1` showed why. After a requester got the invite bundle, its engine wrote nothing for up to 16.1 s. Over the 24 requesters: 0.0–16.1 s, five of them over 7 s.
  - That time was the request built on the engine thread: for a reusable invite, the Argon2id puzzle (64 MiB a try, `REQUEST_WORK_BASE` 5 bits) and the 12-bit postage (M4 §15.15). The test starts 24 such requesters at once on 4 cores. This was from M4 and showed on both trees.
- **Item 6:** the puzzle and the postage now run in a blocking task, as a re-sent request's already did; the body, the tokens and the session setup stay on the engine thread. The same work and checks; no secret crosses threads; the session and the setup secret wait in memory until the request goes. `two_nodes`' `the_engine_answers_while_a_request_is_built` shows it: with item 6 every `Stats` is answered within 5 ms during the build; on `fd1ff28` the slowest answer took 1.3–7.2 s.
- The test and the constants were not changed.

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

See A3. Privacy check (`tools/privacy-check.py --tree`): clean at `a8566c2`, `fd1ff28` and `e7c38f3` (A3).
