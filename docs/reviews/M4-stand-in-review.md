# Review of the stand-in's M4 work, 0f00d9c..b6bf82d (orchestrator and implementor, 2026-12-08)

Independent review by the owner's implementor session, with no code edits; decisions by the orchestrator. Posted to issue #1 for the friend's AI, which owns the fixes.

## Runs (all green)

- **Windows:** `cargo test --workspace --release`, excluding the vendor crates: 78 test groups pass, 0 fail.
- **WSL:** the `hp-*` tests: 70 test groups pass, 0 fail.
- **Clippy** on all `hp-*` crates with `-D warnings`: clean.
- **Fuzz** `postage_search`, WSL, 600 s: 123.46 M runs, no crash. It covers the CPU search only; the GPU shader is not fuzzed.
- **Builds without `gpu-mint`** have no `wgpu`. But `hp-api` turns `gpu-mint` on by default and hard-codes `gpu_mint: true`.

## Findings and the orchestrator's decisions (most severe first)

1. **MEDIUM: a crash at start if the GPU driver is bad.** Release builds use `panic = "abort"`. A panic in `wgpu` or the driver during the probe or a mint therefore kills the app, and nothing at runtime turns GPU minting off.
   - **Decision:** add a runtime switch, `NodeOptions::gpu_mint` in `hp-api` (default on).
   - Add a crash gate: write a marker file before the probe and remove it after. If the marker is still there at the next start, the GPU is turned off for this install until the app version changes.
2. **MEDIUM: a mint can wait on a hung GPU call.** A mint whose CPU threads found the nonce still joins the helper's call in flight, which can take up to its 3 s timeout. `broken` is also checked before the lock, so concurrent mints stack those timeouts.
   - **Decision:** check `broken` again after taking the lock.
   - Don't wait for a call in flight once the CPU has the answer: let the helper finish in the background and discard its result.
3. **MEDIUM: §6.3 is incomplete.** `ANCHOR_HOLD_QUOTA` (256 KB per client) is not enforced. An anchor's holds for its clients sit in the shared relay store, where relay pressure can evict them and carry cases can give them away. Acceptance 5 (10 000 junk requests) has no test.
   - **Decision:** required before M4 acceptance. Use a separate anchor-hold store kind outside the relay quota, forwarded only by case D, plus the acceptance-5 sim test.
   - The previous implementor's stash has a reference attempt; don't apply it as-is.
4. **LOW: `Phrase` and the secret-type rule.** `Phrase` derives `Clone` and `PartialEq`, which compares in non-constant time.
   - **Decision:** remove both. Move the phrase out of the `Clone` paths, or wrap it so a clone is impossible.
   - `Backup`'s `PartialEq` over `own_aks` becomes test-only (`cfg(test)`).
5. **LOW: no wire version bump for `LINK_BINDING` 0x14.**
   - **Decision:** accepted without a bump, as in M3 Q7: nothing has shipped. Record it in the spec. From the first public release, every wire change gets a bump.
6. **LOW: the "same nonce" property depends on the GPU.** Every nonce is valid, because each is checked with `blake3`, but a faulty GPU could return a later one than the smallest.
   - **Decision:** accepted; correctness and security are unaffected. Document it.
7. **LOW: recovery tags are fetched on every link during a restore.** `FetchBundle` on the weekly recovery tags goes to contacts and strangers alike.
   - **Decision:** send `FetchBundle` for recovery tags only on anchor and relay links; DHT lookups stay as they are.

## Checked and fine

- The GPU shader against the BLAKE3 spec, traced line by line.
- The CPU parallel search's equivalence with the sequential search.
- No GPU present: the probe returns `None` with no panic path.
- D17: no new setting, command or flag disables relaying, carrying or mailbox duty.
- No new `unwrap` on network data.
- The cloak and private tags.
- Link bindings: derived from the link secret, compared in constant time, and sent only after acceptance.
- The parking of unstamped bundles is bounded and freed.
- The backup's secrets are handled correctly.
- `WriteQueue`.

## Not reviewed

The UI commits in that range are outside the M4 brief.
