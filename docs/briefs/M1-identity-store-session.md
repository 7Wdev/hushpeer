# Brief M1 — `hp-store`, `hp-identity`, `hp-session`

Read `CLAUDE.md`, `docs/HANDOFF.md`, and `HLD.md` §4, §5 (all), §6 (all), §8.1, §8.3, §13, §15, §16 (row M1 and the feature table), §17 before starting. Read `docs/spec/M0-wire-and-crypto.md` for the conventions already fixed (versioning, labels, parser rules, golden vectors, fuzz seeding). This milestone has no networking and no platform code.

## Goal

Two accounts, each with two devices, living in one process, that create identities, exchange an invite, set up post-quantum sessions and exchange messages through a lossy test channel, with all state in an encrypted database. Nothing here sends a byte over a real link; the "network" is a test harness that passes bundles and may drop, reorder and duplicate them.

## Decisions already made by the orchestrator (do not reopen; record them in the spec)

1. **X25519 half of an X-Wing key in session setup (the question M0 flagged).** Allowed. The two Diffie-Hellman terms of HLD §6.1 use the X25519 component of the X-Wing keys `SPK_B` and `DIK_A`. Conditions: the raw DH output is used only as input to the one HKDF call that derives `SK`, under the label `hushpeer/v1/session/setup`, with all four public keys and both ciphertexts in the transcript; `hp-crypto` exposes this as one narrow function (for example `XWingSecretKey::x25519_dh(&self, peer: &XWingPublicKey)` and an ephemeral counterpart), not as access to the raw scalar; all-zero DH outputs are rejected. Reason: X-Wing feeds its X25519 output only into SHA3-256 with its own label, the handshake feeds it only into HKDF-SHA-256 with ours, so the two uses are domain-separated and both rest on the same assumption about a long-lived X25519 key. It is listed for the external audit. HLD §6.1 states this.
2. **Time in pure crates.** `hp-session` and the logic parts of `hp-identity` take the current time as a value (`now_ms: u64`, Unix milliseconds) in each call. No `Clock` trait is needed in them.
3. **Key storage in M1.** Hardware key wrapping (HLD §5.2) comes with the platform milestones. M1 defines the `KeyVault` trait in a new crate `hp-platform` (trait definitions only, no OS code) and ships two implementations: in-memory (tests) and passphrase-based (Argon2id first profile, HLD §4), which is the HLD's Linux fallback.
4. **Multi-device in M1** means: a manifest listing two devices is built directly with the AIK, and sessions fan out to all devices (§6.3). The linking flow (QR, transfer of state to a new device) is M5.
5. **Pre-approved dependencies**: `rusqlite` with bundled SQLCipher (HLD §13), `unicode-normalization` and `unicode-security` (display-name rules of §5.3). Anything else: ask.

## Step 0 — Two short checks before the spec

**Spike S5, SQLCipher build** (`spikes/sqlcipher-check/`, result in `docs/spikes/sqlcipher-check.md`): confirm `rusqlite` with bundled SQLCipher builds and passes open / write / reopen-with-wrong-key-fails on `x86_64-pc-windows-msvc`, Linux (WSL) and `aarch64-linux-android` (run on the phone, clean up). Record which crypto backend the bundle needs (vendored OpenSSL or other), build prerequisites and build time. Measure on desktop and phone: insert of a 1 KiB row in WAL mode with `secure_delete` on (single and in a 100-row transaction), and a point read. If it does not build on a target within reasonable effort, stop and report; do not substitute another database on your own.

**Sources for the ratchet.** Fetch Signal's public specifications: Double Ratchet (the revision that includes header encryption and the Triple Ratchet / post-quantum integration), PQXDH, and the ML-KEM Braid / Sparse Post-Quantum Ratchet. Record for each: URL, revision or date, SHA-256 of the fetched file, and whether test vectors are published. Write this to `docs/spec/M1-sources.md`. **If no test vectors are published for some part, say so and stop for a decision**; do not use libsignal code or its test data (AGPL), and do not invent a replacement check silently.

Report both, with any questions, before writing the spec.

**Step 0 is done.** Its answers are in `docs/spec/M1-step0-answers.md` and are binding; where they differ from this brief (labels "verbatim", vectors, chunking), the answers win. The ratchet is checked against an independent Python reference (`docs/briefs/M1-reference.md`), which a different session writes; the `hp-session` implementor must not read or write it.

## Step 1 — Specs (two documents, stop for approval after each)

### 1a. `docs/spec/M1a-store-and-identity.md`

1. Database schema for everything M1 stores (identity, manifests, prekeys, contacts, address key sets, blocklist, invites, request lanes, sessions, skipped keys, conversation graph, message bodies), key hierarchy from `KeyVault` to database key and private-key blob, pragmas, migration rule (a `schema_version` and forward-only migrations).
2. The relay store is a separate database file with quotas (HLD §13). M1 creates the file and the quota mechanism; contents come in M2.
3. Derivations from `root_seed`: AIK, `backup_key`, recovery tag, recovery DHT key; `account_id`. Device keys are random, not derived.
4. Manifest and prekey record life cycle: create, sign, verify against `account_id`, "higher version wins", "newest `created_at` wins", ignore records for devices not in the manifest, SPK rotation every 7 days with 7 days of grace.
5. Invite objects, for both kinds (D11): creation, the seven derivations of §5.3, the invite bundle (byte layout, sealed under `bundle_key`), the contact request (byte layout), validation, single-use "first valid request wins", reusable-link confirmation, prekey rotation, revocation.
6. Request handling (D13): lane sorting, mutual-contact tokens (creation, matching, padding, shuffle), access word, the Argon2id work puzzle (exact statement of the puzzle, `mint` and `verify`, level `w`, escalation schedule), per-lane storage limits and eviction order, flood counters and protected mode as pure logic driven by `now_ms`. Caching on anchors, mailboxes and the DHT is M4 and out of scope.
7. Display names: normalisation, stripping rules, the confusable-skeleton comparison, the "Unknown · AB12" form.
8. Blocking (D12): blocklist, address-key-set rotation (new `tag_key`, `addr_key`, `intro_key`, `mbox_key`s), the one-per-hour batching, the message to remaining contacts (format only; sending is M4).
9. Safety code: exact derivation of the 6 words / 12 digits and what it covers.
10. Not in M1: account-state backup blob (comes with the milestone that distributes it), trusted-contact recovery (M12), device linking (M5).

### 1b. `docs/spec/M1b-session.md`

1. Session setup (HLD §6.1) written out completely: message layout, the KDF input in order with lengths, transcript binding to both manifest hashes, the invite variant (invite prekey in place of `SPK_B`, `invite_psk` mixed in), failure cases, replay handling of a repeated setup message, and what happens when both devices start a session at the same moment.
2. Triple Ratchet (HLD §6.2) as a pure state machine: state fields, every transition, Signal's labels verbatim, header encryption, the sparse post-quantum ratchet with its chunking (chunk size chosen from the space left in the bundle, minimum 32 B), skipped-key store (2000 per chain, 30 days), state serialisation with a version.
3. Sealed envelope (HLD §6.3): layout inside a 480 B bundle, the 8 B rotating hint (derivation and rotation), trial decryption order, what a receiver does with an envelope that matches no session.
4. Multi-device fan-out: content key `CK`, per-device ratchet message carrying `CK` and the content hash, inlining rule for small messages, fan-out to the sender's own other devices.
5. Conversation graph (HLD §6.4): message ID, up to 4 predecessors, ordering rule after a merge, gap detection and the gap request message.
6. Content types of HLD §6.5: byte layout of each, and the validation rules that belong to the receiver (edit only by the original sender and within 24 h, edit before target is held, delete authorisation, reaction rules, disappearing timer bounds). End-to-end behaviour tests are M3; formats, validation and unit tests are M1.
7. Size budget table: bytes used by bundle header, envelope, ratchet header, post-quantum chunk and content framing, and therefore the longest text that fits in one bundle. Setup message size against the HLD's "about 2.4 KB".
8. Persistence rule: the state machine emits "persist this state" before "send this bundle"; the driver must complete the write before releasing the bundle. State how a crash between the two is recovered.

Every new byte layout goes in `hp-wire`, with the M0 rules: `suite_id` + format version or `ver` as HLD §4 says, strict parsers, golden vectors, one fuzz target and seed corpus per decoder.

## Step 2 — Build

In this order, each with its tests: `hp-platform` (trait only) → `hp-store` → `hp-identity` → `hp-session` → the M1 harness (an integration test crate or `tests/` directory, not a new product crate).

Carry-over from the M0 review, to do first:

- `hp-crypto` copies ML-KEM and ML-DSA private keys into temporary libcrux values on every `decapsulate` and `sign` (`xwing.rs`, `sig.rs`). Check whether those libcrux types wipe themselves on drop. If not, keep the libcrux key object inside the secret type or wipe the temporary; add a note in the spec either way.
- Add the narrow X25519 functions of decision 1.

Rules that matter most here:

- `hp-session` is pure: no I/O, no clock, no global RNG. `step(state, input, now_ms, rng) -> (state, outputs)`.
- Secrets are never `Clone` or `Debug`; anything written to the database is encrypted by SQLCipher, and private keys are additionally wrapped by the `KeyVault` key.
- Deleting a message key, a skipped key or a session must remove it from the database file (`secure_delete`), and a test must show the bytes are gone from the file after a checkpoint.
- No libsignal code. Signal's labels verbatim, as HLD §4 allows.

## Step 3 — Acceptance (HLD §16, M1)

1. **Exchange test.** Two accounts with two devices each exchange 10 000 messages (both directions, mixed sizes, all four devices sending) through a channel with random loss (20%, with resend by the harness), reordering (window 50) and duplication (5%). Every message is decrypted exactly once on every intended device; duplicates are rejected; final conversation graphs are identical on all four devices. Deterministic from a seed; run with at least 5 seeds.
2. **Forward secrecy and post-compromise recovery**, as property tests: a full state snapshot taken at step i cannot decrypt any message before i that was already received and whose key was deleted; and cannot decrypt messages after the ratchets have advanced past the documented healing point (state the window in messages and round trips for both the classical and the post-quantum ratchet).
3. **Vectors.** Triple Ratchet / PQXDH-shape checks as decided after step 0. Golden vectors for session setup, one ratchet exchange and every new wire type.
4. **Identity.** Phrase restore yields the same `account_id` and AIK on a fresh database. Manifest: forged signature, wrong `account_id`, lower version, ninth device and 33rd revocation all rejected. Prekey rotation and grace period over simulated time.
5. **Invites.** Single-use: first valid request accepted with no prompt, second rejected. Reusable: three requesters each need confirmation; after revocation a fourth cannot be decrypted. Requesters on a reusable link cannot learn each other's reply tags. All in process, bundles handed over by the harness.
6. **Requests.** Mutual-contact proof puts a request in *Known*; a stranger cannot produce a match (test with 10 000 random token sets); 10 000 junk requests never displace a *Known* request; eviction order is lowest work, then oldest; flood detection enters and leaves protected mode on the stated thresholds.
7. **Names.** NFKC, control / bidi / zero-width stripping, confusable-skeleton match against an existing contact produces the label.
8. **Blocking.** After a block, the blocked account's messages are dropped after decryption and before storage; rotation produces a new address key set and one notice per remaining contact; at most one rotation per hour.
9. **Storage.** Wrong key cannot open the database; a scan of the database files for a set of known plaintext markers (message text, display name, key bytes) finds none; kill-and-restart at every persist point of a 200-message exchange loses no message and reuses no key; relay-store quota is enforced.
10. **Fuzzing.** Every new decoder, seeded, 10 minutes each in WSL, no crash. Also one target that feeds arbitrary bytes to a receiving session as an envelope.
11. **Benchmarks** added to `hp-bench`, desktop and phone core 7, reported next to the HLD figure:
    - trial decryption of a ratchet header: HLD §6.3 says 2 µs per attempt, 4 ms for 2000 sessions (lower is better);
    - with the hint: lookups per second (higher is better);
    - encrypt and decrypt of one text message, including the database write (lower is better);
    - session setup, both sides (lower is better);
    - setup message size and longest single-bundle text (report).
12. All M0 tests still pass. Clippy clean on every `hp-*` crate. Linux run in WSL.

If a target is missed, report the numbers; do not tune constants or loosen a test.

## Out of scope

Any networking, DHT, anchors, mailboxes, mesh routing, groups, media, calls, device linking, trusted-contact recovery, hardware key stores, any change to UI crates or `hushpeer-core`.

## Report at the end

`docs/reports/M1.md`, failures first: what was built, test and fuzz output, benchmark tables (say for each row whether lower or higher is better), spec deviations from the HLD, anything in the HLD found ambiguous or wrong, dependency list with versions and licences. Update `docs/HANDOFF.md` at every stop.
