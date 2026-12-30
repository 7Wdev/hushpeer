# M1a spec — `hp-platform` (traits), `hp-store`, `hp-identity`

Status: **approved with corrections C1–C6** (`docs/spec/M1a-approval.md`, 2026-11-29); the corrections and the answers to Q1–Q8 are applied below. Every ⚑ item not changed by the approval is accepted as written. Brief: `docs/briefs/M1-identity-store-session.md` step 1a. Binding inputs: `docs/spec/M1-step0-answers.md`, `docs/spec/M0-wire-and-crypto.md` (conventions, labels already fixed, layouts of the manifest, prekey record and invite payload), `docs/spikes/sqlcipher-check.md`, `docs/spikes/libcrux-check.md` (addendum of 2026-11-29). Session setup, the ratchet, envelopes, content types and the conversation-graph rules are M1b; this document fixes only the tables that hold them.

Conventions are M0's unless stated:

- Integers are big-endian.
- Wire timestamps are `u64` Unix seconds. Pure logic takes `now_ms: u64`, Unix milliseconds (brief decision 2), and converts with `now_ms / 1000`.
- Labels are `hushpeer/v1/<module>/<purpose>` in `hp_crypto::labels`.
- Key-carrying objects start with `suite_id = 0x01` and `fmt = 0x01`.
- Decoders reject trailing bytes, unknown values and non-zero padding.
- Every new decoder has a golden vector, a seeded fuzz target and a round-trip test.

Items marked ⚑ are choices this spec makes where the HLD, the brief and the answers are silent. Each needs an explicit yes. The questions are collected in §0.3.

---

## 0. Deviations, choices, questions

### 0.1 Deviations from `HLD.md` (HLD updated by the orchestrator with the approval)

| # | HLD text | This spec | Reason |
|---|---|---|---|
| A1 | §15 table: `hp-platform` depends on nothing; `hp-store` on wire, crypto | `hp-platform` depends on `hp-crypto` (for `SecretBytes` and, in the passphrase vault, Argon2id and XChaCha20-Poly1305); `hp-store` also depends on `hp-platform` (it takes a `&mut dyn KeyVault`) | Brief decision 3 puts the `KeyVault` trait and the passphrase implementation in `hp-platform`; both need `hp-crypto` types. No cycle: `hp-crypto` depends on nothing. |
| A2 | §5.1 manifest `version: u64`, "higher version wins" | Unchanged rule, plus a creation rule: a new manifest's `version` is `max(previous_version + 1, now_s)` ⚑ | A device restored from the phrase (§5.5) does not know the last version. With a time floor, its manifest still beats every manifest made before it, without knowing them. |
| A3 | §5.3 contact request carries "its own equivalent key bundle" | The request body carries only the claimed `requester_id`, name, reply tag, access MAC and tokens (§6.6). The device key travels once, encrypted, in the setup message (M1b), and the requester's manifest follows in the session. The contact stays **provisional** until that manifest proves the claim (C1, §6.9). | The inviter answers inside the session the request opens, so it needs no prekey of the requester. An `aik_pub` in the request would authenticate nothing, since it is public to that account's contacts. |
| A4 | §5.3 item 6 / ALGORITHMS §14: two statements of the flood rule | ALGORITHMS §14 is implemented (§7.6); question Q1 | CLAUDE.md: implement ALGORITHMS as written; the HLD's "or" reads differently. |
| A5 | M0 spec §5.2 describes `SAFETY_CODE` input as "sorted pair of `account_id`s ‖ invite or handshake transcript hash"; HLD §5.3 said "6-word / 12-digit" | Ids only, no transcript, and one fingerprint per account. The code is both fingerprints: **12 words or 40 digits** (§10, C3). HLD §5.3 is updated. | A transcript-bound code changes with every session and cannot be compared later or on another device. A single 66-bit value over both ids falls to a collision search. |
| A6 | §17 has no constants for the *Known* lane size, the SPK grace period, the access-word length or the old-key-set listening period | New constants listed in §12 ⚑ | They are needed to implement §5.3 and §5.6; they belong in `consts.rs`. |

### 0.2 Choices made under the step-0 answers (for the record)

- `synchronous = FULL` on the main database and `NORMAL` on the relay store; SQLCipher's logging off; the build fails when OpenSSL lacks its assembly. Mechanisms are in §2.4–§2.6 (answer 9).
- NEON is turned off for the whole build (`LIBCRUX_DISABLE_SIMD128 = "1"` in `.cargo/config.toml [env]`). There is a build-script guard in `hp-crypto` and a symbol check at acceptance (`docs/spikes/libcrux-check.md`, addendum). With this, the HLD §4 exception reduces to "experimental API"; HLD §4 needs that one-line update.
- **libcrux key temporaries (brief carry-over).** `libcrux_ml_kem::MlKemPrivateKey` and `libcrux_ml_dsa::MLDSASigningKey` (0.0.12) derive `Clone`, implement no `Drop` and do not depend on `zeroize`, so **they do not wipe themselves**. Each temporary in `xwing.rs` (decapsulate) and `sig.rs` (sign) is wiped explicitly after the call:
  - ML-KEM through `IndexMut<RangeFrom<usize>>` (`sk[0..].zeroize()`);
  - ML-DSA through its public `as_mut_slice()`.

  A unit test reads the buffer back after the wipe through the same accessor. Copies libcrux makes internally on the stack remain the residual that M0 §2.1 already lists. The incremental `KeyPairBytes` keeps its bytes private and has no mutable accessor, so it cannot be wiped. That residual is recorded for M1b (the Braid's key pair lives for one epoch) and for the audit list.

### 0.3 Questions and the orchestrator's answers (`docs/spec/M1a-approval.md`)

| # | Question (short) | Answer, as applied |
|---|---|---|
| Q1 | Flood trigger: HLD §5.3 and ALGORITHMS §14 disagree | ALGORITHMS §14, including its end condition (§7.6). HLD §5.3 and §17 corrected. |
| Q2 | Zero-width joiner in emoji | Approved: U+200D kept only between two `Extended_Pictographic` code points (§9.1). |
| Q3 | Mailbox tags in the bundle go stale | Approved with a field (C6): eight epochs and `mbox_first_epoch` (§6.3). |
| Q4 | Requester's DIK in the clear | Required: M1b encrypts the initiator's `dik_pub` and `device_id` under a first-stage key from the ephemeral and KEM terms (and `invite_psk`), then mixes in `DH(DIK_A, SPK_B)`. The same applies to every session setup, so no setup message shows a long-term key. |
| Q5 | Argon2id work verified only for *Others* | Approved. The 12-bit postage is checked for every request. |
| Q6 | Size of *Known* | 1000 per link, never evicted, overflow handled as *Others*. |
| Q7 | Testing `secure_delete` | Both tests, with the control run. The unencrypted constructor exists only under `#[cfg(test)]`. |
| Q8 | Manifest fork | Approved as proposed. |

Corrections applied: C1 (§6.6, §6.7, §6.8, §6.9, §7.1), C2 (§3.2, §6.7, §7.3), C3 (§10), C4 (§4), C5 (§5.1), C6 (§6.3).

### 0.4 Open items created by this spec

- **Clock-skewed restore (C5).** A restored device whose clock is behind loses to an older manifest with a higher `version`. Recovery: a `StaleVersion` report from a contact or own device (message format: M1b), or a higher version in the account-state backup, makes the device rebuild with `max + 1`. M1a provides `build_manifest(…, floor)`.
- **Unwipeable incremental `KeyPairBytes`** (libcrux): residual on the audit list; M1b drops it as early as the Braid allows.

---

## 1. Scope, crates and dependencies

| Crate | New in M1a | Contents |
|---|---|---|
| `hp-platform` | yes | `KeyVault` trait, `UserAuth` trait, `InMemoryVault` (tests), `PassphraseVault` (Linux fallback, HLD §5.2). No OS code. |
| `hp-store` | yes | SQLCipher database, sealed columns, schema and migrations, relay store with quotas, vault file. The only crate with filesystem I/O in M1. |
| `hp-identity` | yes | Account and device keys, manifests and prekey records, invites, requests and lanes, display names, blocking and address-key-set rotation, safety code. Pure logic takes `now_ms` and `rng`; persistence goes through `hp-store`. |
| `hp-wire` | extended | New layouts of §5.4, §6.3, §6.5, §6.6, §8.4 and §2.3; constants of §12. |
| `hp-crypto` | extended | New labels (§11), X25519 narrow functions (brief decision 1; specified in M1b), the incremental ML-KEM wrapper module (O2; specified in M1b), libcrux temporaries wiped (§0.2), `aarch64` build guard. |

`hp-platform`, `hp-store` and `hp-identity` are `edition = "2024"`, MIT, `#![forbid(unsafe_code)]`, and get `[profile.release.package.<crate>] opt-level = 3`.

New dependencies (all pre-approved by brief decision 5 or by answer 9):

| Crate | Version | Licence | Used by | Note |
|---|---|---|---|---|
| `rusqlite` | =0.43.0, feature `bundled-sqlcipher-vendored-openssl` | MIT | hp-store | pulls `libsqlite3-sys` 0.40.0 (MIT), `sqlcipher-src` 420.0.0 (SQLCipher 4.20.0, BSD-style; SQLite 3.54.1, public domain), `openssl-sys` 0.9.118 (MIT), `openssl-src` 300.6.1+3.6.3 (MIT/Apache-2.0; OpenSSL 3.6.3, Apache-2.0) |
| `unicode-normalization` | 0.1.26 | MIT OR Apache-2.0 | hp-identity | NFKC |
| `unicode-security` | 0.1.3 | MIT OR Apache-2.0 | hp-identity | UTS #39 skeleton |
| `hmac` | 0.13.0 | MIT OR Apache-2.0 | hp-crypto | approved in answer 8; used by M1b |

Build tools (setup notes, answer 9):

- Windows needs Strawberry Perl and NASM.
- Android builds of `hp-store` are made in WSL with the Linux NDK r28c (spike S5).

---

## 2. Key hierarchy, files and SQLCipher settings

### 2.1 Key hierarchy

```
KeyVault slot Device  ──unwraps──▶ device_master_key DMK (32 B, random)
                                     ├─ db_key        = derive_key(STORE_DB_KEY,       DMK)   SQLCipher raw key, main database
                                     ├─ relay_db_key  = derive_key(STORE_RELAY_DB_KEY, DMK)   SQLCipher raw key, relay store
                                     └─ column_key    = derive_key(STORE_COLUMN_KEY,   DMK)   seals private-key columns (§2.3)
KeyVault slot Account ──unwraps──▶ account_unlock_key AUK (32 B, random)
                                     └─ seals root_seed in table `account` (§3.1); the AIK is re-derived from it when needed
```

- The vault only ever wraps two random 32 B keys ⚑, so a hardware vault (Android Keystore AES-GCM, Secure Enclave ECIES, TPM) has the same narrow job on every platform.
- The AIK and `backup_key` are never stored; they are derived from `root_seed` (§4) for the duration of one operation.
- Unwrapping `AUK` requires user authentication on every use, as HLD §5.2 asks for the AIK blob.
- Device private keys, SPK and invite-prekey seeds, invite seeds, address key sets, ratchet state and skipped message keys are **sealed columns** under `column_key`. They are encrypted twice: by SQLCipher, and per value (brief: "private keys are additionally wrapped by the KeyVault key"). Message bodies, names and the conversation graph are encrypted by SQLCipher only.

### 2.2 `hp-platform`: `KeyVault`

```rust
pub enum VaultSlot { Device, Account }

pub trait UserAuth {
    /// Asks the user for a passphrase (or confirms biometrics in later platform vaults).
    fn passphrase(&mut self, purpose: AuthPurpose) -> Result<hp_crypto::SecretVec, VaultError>;
}
pub enum AuthPurpose { UnlockDevice, UnlockAccount, CreateVault }

pub trait KeyVault {
    /// Wraps a fresh 32 B key for `slot`. The returned blob is opaque, at most 512 B.
    fn wrap(&mut self, slot: VaultSlot, key: &SecretBytes<32>, auth: &mut dyn UserAuth,
            rng: &mut dyn CryptoRng) -> Result<Vec<u8>, VaultError>;
    fn unwrap(&mut self, slot: VaultSlot, blob: &[u8], auth: &mut dyn UserAuth)
            -> Result<SecretBytes<32>, VaultError>;
    fn kind(&self) -> VaultKind;   // InMemory | Passphrase (later: AndroidKeystore, SecureEnclave, …)
}
pub enum VaultError { AuthFailed, Cancelled, Corrupt, Unavailable }
```

- **`InMemoryVault`**: holds one random 32 B key-encryption key per slot in memory, created from an injected RNG. `wrap` is XChaCha20-Poly1305 (`RandomNonceAead`), with AAD = `"hp-vault" ‖ u8(kind) ‖ u8(slot)`. `UserAuth` is not called. Tests can share one instance between "restarts" to simulate a device keystore.
- **`PassphraseVault`**: per blob, salt (16 B, random), then KEK = `argon2id(Argon2Profile::Password, NFKC(passphrase), salt)`, then XChaCha20-Poly1305 of the key, with the same AAD. Blob layout (in `hp-wire`, §2.3): `suite (1) ‖ fmt (1) ‖ kind (1) ‖ slot (1) ‖ salt (16) ‖ nonce (24) ‖ ct (32) ‖ tag (16)` = 92 B. `unwrap` calls `auth.passphrase(…)` every time, so the Account slot asks on every use. The Device slot is unwrapped once per process start.
  - A wrong passphrase gives `AuthFailed`; no retry counter is kept in M1 ⚑.
  - The passphrase is NFKC-normalised, must be 8–1024 bytes, and is otherwise unchanged ⚑.

### 2.3 Files

One directory per device installation:

| File | Content | Format |
|---|---|---|
| `vault.bin` | the two wrapped blobs | `hp-wire` type `VaultFile`: `suite (1) ‖ fmt (1) ‖ device_len (2) ‖ device_blob ‖ account_len (2) ‖ account_blob`; each blob 1–512 B. Written atomically: temp file, `fsync`, rename, `fsync` of the directory. |
| `hushpeer.db` (+ `-wal`, `-shm`) | main database, key `db_key` | SQLCipher 4 |
| `relay.db` (+ `-wal`, `-shm`) | relay store, key `relay_db_key` | SQLCipher 4 |
| `reserve.bin` | room for a full disk (§2.9) | `STORE_RESERVE` random bytes, no content |

File names are fixed ⚑. The relay store can be wiped by deleting `relay.db*`, and is recreated empty on the next open.

**Sealed column format** ⚑: `RandomNonceAead(column_key)`, value = `nonce (24) ‖ ciphertext ‖ tag (16)`, AAD = `u8(len(table)) ‖ table ‖ u8(len(column)) ‖ column ‖ row_key`. `row_key` is the row's primary key in its canonical byte form, given per table in §3. Binding the AAD to the row stops a value being moved to another row or column. Decoding a sealed column with a wrong AAD fails as `StoreError::Corrupt`.

### 2.4 Connection settings (both databases)

Executed in this order on every open:

| # | Statement | Why |
|---|---|---|
| 1 | `PRAGMA key = "x'<64 hex>'"` | raw 256-bit key, no PBKDF2 (key comes from the vault). The SQL text is built in a zeroizing buffer and dropped after the call; SQLite's own internal copy is a residual, listed. |
| 2 | `PRAGMA cipher_compatibility = 4` | pins SQLCipher 4 defaults (AES-256-CBC, HMAC-SHA512, 4096 B pages), so a later SQLCipher with new defaults still opens the file ⚑ |
| 3 | `PRAGMA cipher_memory_security = ON` | SQLCipher wipes memory it frees ⚑ (cost to be measured in the benchmarks; if it exceeds 20% of a message write, report and ask) |
| 4 | `SELECT count(*) FROM sqlite_master` | key check; failure → `StoreError::WrongKey` |
| 4a | `PRAGMA auto_vacuum = INCREMENTAL` (relay only) | the file can give room back (§2.9); it holds from the making of a file, and an older one is written anew once (`VACUUM`) |
| 5 | `PRAGMA journal_mode = WAL` | HLD §13; the result must read back `wal` |
| 6 | `PRAGMA synchronous = FULL` (main) / `NORMAL` (relay) | answer 9 |
| 7 | `PRAGMA secure_delete = ON` | HLD §13; read back |
| 8 | `PRAGMA foreign_keys = ON` | |
| 9 | `PRAGMA temp_store = MEMORY` | no temporary files |
| 10 | `PRAGMA cache_size = -8192` (8 MiB) main, `-2048` relay ⚑ | the spike's reads were bimodal past the 2 MiB default |
| 11 | `PRAGMA busy_timeout = 5000` | one process; protects against a second handle in tests |

Every pragma that returns a value is read back, and a mismatch is `StoreError::Config` (no silent fallback).

### 2.5 SQLCipher logging off

- **Compile time**: `.cargo/config.toml [env] LIBSQLITE3_FLAGS = "-DSQLCIPHER_OMIT_DEFAULT_LOGGING -DSQLITE_SECURE_DELETE"`. `libsqlite3-sys 0.40.0` passes `-D` flags from `LIBSQLITE3_FLAGS` to the C build. With `SQLCIPHER_OMIT_DEFAULT_LOGGING`, SQLCipher 4.20 never switches its log level from `NONE` to its default `WARN` and never opens stderr or logcat. `SQLITE_SECURE_DELETE` makes secure delete the compiled default as a second guard for statement 7.
- **Run time**: `PRAGMA cipher_log_level = NONE` is executed after statement 1 as well (the level is a process-wide variable in `sqlcipher.c`).
- **Test**: open with a wrong key in a child process with stderr captured, and require empty stderr. On Android the same test checks `logcat -d -s sqlcipher` is empty for that PID; this is part of the phone run.

### 2.6 OpenSSL must have its assembly (x86-64)

`openssl-src` adds `no-asm` only for MSVC targets, and only when NASM is not ready (`is_nasm_ready`: env `OPENSSL_RUST_USE_NASM` = `1`/`0`, else `cmd /C where nasm`). Linux and Android builds keep their assembly (spike S5).

`hp-store/build.rs` ⚑:

- When `CARGO_CFG_TARGET_ENV == "msvc"` and `CARGO_CFG_TARGET_ARCH == "x86_64"`, it repeats exactly that decision. It panics with a message naming NASM if the result is "not ready", or if `OPENSSL_RUST_USE_NASM == "0"`.
- It declares `rerun-if-env-changed=OPENSSL_RUST_USE_NASM` and `rerun-if-env-changed=PATH`.
- Since both build scripts see the same environment and the same `PATH`, they decide the same way.
- At acceptance, the `openssl-sys` build-script output is grepped for `Enable the assembly language routines`, and the line is quoted in the report.

### 2.7 Deletion

- Deleting a message key, a skipped key, a session or any sealed column runs inside the transaction that makes it obsolete.
- `secure_delete` overwrites the freed content in the database pages.
- WAL frames holding the old page images are removed by the next checkpoint. `hp-store` runs `PRAGMA wal_checkpoint(TRUNCATE)` after every transaction that deleted key material, at most once per second, and on close ⚑. The rate limit keeps a burst of deletions from costing one checkpoint each.
- **A checkpoint that fails** does not undo the commit before it, which counts (`synchronous = FULL`). It stays owed: it is tried again with the next commit, at least one second later, until one works, and a store that is opened always owes one, since the log may hold what a failed one left there. The app is told once that deleted keys and texts may still lie in the log (orch, issue #1, 7975627787).
- Tests as in Q7.

### 2.8 Transactions and "persist before send"

- `Store::transaction(|tx| …)` is the only way to write. One message's ratchet state, body, graph edges, deleted keys and outgoing bundles are one transaction.
- Outgoing bundles are written to `outbox` in that transaction and released by the driver only after the commit returns (M1b §8).
- The receive path commits a burst of incoming messages in one transaction and acknowledges after the commit (answer 9).

### 2.9 A full disk

(orch, issue #1, 7975627787 and 7978219974; *built 2026-12-27,* `hp-store` `reserve.rs`; what the node does with it is in M3 §5.2.)

- **Why.** A delete needs room as well: `secure_delete` writes each page that it clears into the WAL first.
- **The reserve.** `reserve.bin` holds `STORE_RESERVE` (4 MiB) of random bytes, synced: a file system that compresses, or keeps empty blocks as holes, would give zeros no room. It is made only if the disk has room for two, so that the disk isn't full again at the next commit.
- **Its use.** A step's commit or a checkpoint that finds the disk full, where what strangers left here can't make room (below), deletes the file and is tried once more. So does opening the databases, which needs some room for the WAL's index. The node then tries every `STORE_RESERVE_EVERY` to make the file again.
- **What removes a lot goes in parts.** One commit takes the texts of at most `EXPIRE_PER_COMMIT` expired messages, or `EXPIRE_BYTES_PER_COMMIT` of them; the next ones follow at once. Each part is a state that is fine to stop in.
- **Limits.** A delete frees pages inside the main database file, which doesn't shrink, so the disk gets no space back from it. With the reserve used up as well, every write waits. A start on a full disk without a reserve can't open the databases.
- **What strangers left here makes room first** (the stand-in, issue #1, 8116574800, point 3; *built 2026-12-28, for review:* `RelayStore::empty`, `engine/relay_room.rs`). Bundles carried for others could take a phone's last room, and then the user's own messages stopped. So a write that finds the disk full, the reserve that finds no room, and a relay transaction that does, first have the relay part of `relay.db` emptied down to a lower cap, and its room goes back to the disk. The write is then tried again. The user notices one thing only: the app doesn't answer for as long as it takes, 2 to 4 s for a phone's cap on a PC (*Limits*).
  - *What goes:* what the router's relay quota counts, lowest first by the order of every full store (M2 §10.2), in the router and in `relay.db` alike. That includes an own bundle that was handed over whole (M5a §5.3): it goes when a relay's would and stays in the outbox. So nobody can tell the two apart by what is missing.
  - *What never goes:* own bundles that still have copies, the buckets of mailbox owners, the pieces of their backups, what an anchor holds for its clients' tags and for reserved tags, the table of own bundles, and what the router remembers of bundles and acks it has seen. A bundle that is dropped here counts as any that a full store evicted: it stays among those seen, so nobody brings it back at once, and later it only comes in for a lower one. After a restart an anchor's hold is a relay's copy until its client is back, as before (M4 §6).
  - *The lower cap* is a tenth (`MAILBOX_TOTAL_CAP_FREE_DISK_PERCENT`, the mailboxes' share) of what the part takes together with the free disk, which is nothing now; at least `STORE_RESERVE`, about 7,700 bundles, and never more than the cap before. Not zero: with nothing of others here, whoever is offered a bundle by this device would know that it wrote it (HLD §9).
  - *Only if it gives at least `STORE_RESERVE` back.* Otherwise the reserve is used as before. So it can't happen again and again: each time as much has to have come first, and with the lower cap it doesn't.
  - *The cap comes up again* by itself: once in `RELAY_CAP_RISE_EVERY` (1 day) to at most twice as much, and where the platform tells the free disk, not over a tenth of that and of what the part takes. It is never lowered there. It lies in `relay.db` with the time it was set (§3.3), so it holds over a restart. A cap below what is held drops nothing: a new bundle takes the place of a lower one, or is refused.
  - *How SQLite gives the room.* Deleted pages stay in a file, and overwriting them (`secure_delete`) needs as much room in the log. So one transaction deletes a part of the rows and cuts the file (`incremental_vacuum`): pages behind the new end don't get into the log. The rows that lie last in the file go first. What stays of a part moves together, since SQLite joins only pages that are two thirds empty. Then a checkpoint cuts the file. A part that finds no room is tried with half the rows, down to 32. The room for all this can be what is left in a full disk's last block, or else the reserve's: it is freed, and made again at once from what came back.
  - *A stop between two parts* leaves a whole store that holds more than its cap, which only doesn't grow; the next full disk goes on. The cap is stored with the first part, and what the router had to write besides comes last.
  - *Whoever ends the process meanwhile* waits for it: each part counts as a step of the engine (M3 §7.2).
  - *If it fails,* the reserve is used as before, and the emptying is tried again `STORE_RESERVE_EVERY` later at the earliest.
  - *What others learn or can cause.* Only the state of this disk starts it. A stranger can fill the relay part, as always, and now gets less by it. A neighbour sees that this device has no room for more, as of any full store. It also sees that much of what was here is gone at once, and so that this device's disk has just run full. That's harmless.
  - *Limits.* It runs in one step of the engine, so the app's commands and the links wait meanwhile. Measured on a Linux machine with 4 cores (2026-12-29; one bundle in ten stays, spread over the file): 64 MiB, a phone's cap, in 2.3 s with few mailbox rows between them and 3.7 s with many; 200 MiB, a desktop's, in 16.7 s with many. An old phone will take longer; *not measured*. The pages cut off aren't overwritten on the disk: they hold sealed bundles of strangers, under the store's key. A file from before has to be written anew once, which needs its size in free room; until that works, it gives none back.

---

## 3. Schema

### 3.1 Rules

- **Version**: table `schema_version(version INTEGER NOT NULL)` with exactly one row. The code holds an ordered list of migrations `1..=N`; opening runs every migration with a number greater than the stored version, each in its own transaction, which also updates the row.
- A database whose version is greater than `N` is refused (`StoreError::TooNew`); there are no down-migrations.
- M1 ships migration 1, the whole schema below.
- Binary identifiers are `BLOB` of exact length, enforced with `CHECK(length(x) = n)`.
- Times are `INTEGER` milliseconds when from `now_ms`, seconds when copied from a wire object (column suffix `_s`).
- Sealed columns have suffix `_sealed`; their `row_key` for the AAD is given in each table's note.

### 3.2 Main database (`hushpeer.db`), migration 1

```sql
CREATE TABLE schema_version (version INTEGER NOT NULL);

-- Own account (one row). row_key = account_id.
CREATE TABLE account (
  id              INTEGER PRIMARY KEY CHECK (id = 1),
  account_id      BLOB NOT NULL CHECK (length(account_id) = 32),
  aik_pub         BLOB NOT NULL CHECK (length(aik_pub) = 1984),
  root_seed_sealed BLOB NOT NULL,          -- sealed under AUK (not column_key)
  display_name    TEXT NOT NULL,           -- normalised (§9)
  created_ms      INTEGER NOT NULL
);

-- This device (one row). row_key = device_id.
CREATE TABLE device_self (
  id              INTEGER PRIMARY KEY CHECK (id = 1),
  device_id       BLOB NOT NULL CHECK (length(device_id) = 16),
  dsk_seed_sealed BLOB NOT NULL,           -- 64 B: ed seed ‖ ML-DSA ξ
  dik_seed_sealed BLOB NOT NULL,           -- 32 B X-Wing seed
  created_ms      INTEGER NOT NULL
);

-- Own signed prekeys. row_key = u32_be(spk_id).
CREATE TABLE own_spk (
  spk_id          INTEGER PRIMARY KEY,
  created_s       INTEGER NOT NULL,
  record          BLOB NOT NULL,           -- signed prekey record, 4619 B (M0 §6.6)
  seed_sealed     BLOB NOT NULL,           -- 32 B X-Wing seed
  superseded_ms   INTEGER,                 -- when the next SPK was created
  delete_after_ms INTEGER                  -- superseded_ms + SPK_GRACE
);

-- Manifests of every known account, own included. One row per account: the accepted one.
CREATE TABLE manifest (
  account_id      BLOB PRIMARY KEY CHECK (length(account_id) = 32),
  version         INTEGER NOT NULL,
  bytes           BLOB NOT NULL,           -- 8 625–31 705 B
  hash            BLOB NOT NULL CHECK (length(hash) = 32),   -- BLAKE3(bytes)
  received_ms     INTEGER NOT NULL
);
CREATE TABLE manifest_conflict (            -- Q8 evidence
  account_id BLOB NOT NULL, version INTEGER NOT NULL, bytes BLOB NOT NULL, received_ms INTEGER NOT NULL,
  PRIMARY KEY (account_id, version, bytes)
);

-- Newest prekey record per peer device.
CREATE TABLE prekey (
  account_id      BLOB NOT NULL,
  device_id       BLOB NOT NULL CHECK (length(device_id) = 16),
  spk_id          INTEGER NOT NULL,
  created_s       INTEGER NOT NULL,
  record          BLOB NOT NULL,
  PRIMARY KEY (account_id, device_id),
  FOREIGN KEY (account_id) REFERENCES manifest(account_id) ON DELETE CASCADE
);

-- Contacts. row_key = account_id.
CREATE TABLE contact (
  account_id      BLOB PRIMARY KEY CHECK (length(account_id) = 32),
  display_name    TEXT NOT NULL,           -- as received, normalised (§9)
  name_skeleton   TEXT NOT NULL,           -- UTS #39 skeleton of display_name, for §9.3
  nickname        TEXT,                    -- local, normalised
  nickname_skeleton TEXT,
  verified        INTEGER NOT NULL DEFAULT 0,  -- safety code compared, or mutual QR (M5)
  provisional     INTEGER NOT NULL DEFAULT 0,  -- 1 until the requester's manifest proves its claim (§6.9)
  provisional_until_ms INTEGER,            -- deleted at this time if still provisional
  claimed_device_id BLOB,                  -- device authenticated by the setup (provisional contacts)
  claimed_dik_hash BLOB,                   -- BLAKE3(dik_pub)[0..16] authenticated by the setup
  claimed_account_id BLOB,                 -- §6.9 (main migration 8, in place): the account an unproven contact claims to be; its account_id is then an id of its own
  origin_invite   INTEGER,                 -- invites.invite_id, NULL if not via an own invite
  added_ms        INTEGER NOT NULL
);

-- Address key sets: own (account_id = own) and each contact's. row_key = account_id ‖ u64_be(aks_version).
CREATE TABLE address_key_set (
  account_id      BLOB NOT NULL,
  aks_version     INTEGER NOT NULL,
  effective_epoch INTEGER NOT NULL,        -- first tag epoch in which it is used (§8.3)
  listen_until_epoch INTEGER,              -- own sets only: last epoch still listened on (§8.3)
  intro_permitted INTEGER NOT NULL,        -- 0/1: "let my contacts show me as a mutual contact"
  keys_sealed     BLOB NOT NULL,           -- AddressKeySet payload of §8.4 (tag, addr, intro, mbox keys)
  received_ms     INTEGER NOT NULL,
  PRIMARY KEY (account_id, aks_version)
);

CREATE TABLE blocklist (
  account_id      BLOB PRIMARY KEY CHECK (length(account_id) = 32),
  blocked_ms      INTEGER NOT NULL,
  source          INTEGER NOT NULL         -- 1 contact, 2 group member, 3 request
);
CREATE TABLE rotation_state (               -- one row (§8.2)
  id INTEGER PRIMARY KEY CHECK (id = 1),
  last_rotation_ms INTEGER,                -- NULL before the first rotation
  pending_since_ms INTEGER                 -- NULL when nothing is pending
);

-- Own invites. row_key = u64_be(invite_id).
CREATE TABLE invite (
  invite_id       INTEGER PRIMARY KEY,
  kind            INTEGER NOT NULL CHECK (kind IN (1, 2)),
  seed_sealed     BLOB NOT NULL,           -- 32 B invite_seed
  invite_tag      BLOB NOT NULL UNIQUE CHECK (length(invite_tag) = 8),
  access_key_sealed BLOB,                  -- 32 B, reusable with an access word only
  label           TEXT,                    -- user's note "where I shared it"
  created_ms      INTEGER NOT NULL,
  expiry_min      INTEGER NOT NULL,        -- u32 Unix minutes as in the link; 0 = none (reusable)
  state           INTEGER NOT NULL,        -- 1 open, 2 used (single-use), 3 expired, 4 revoked
  min_work        INTEGER NOT NULL,        -- current advertised work level (reusable)
  bundle_sealed   BLOB NOT NULL            -- current sealed invite bundle (§6.3), for re-caching in M4
);
-- row_key = u64_be(invite_id) ‖ u32_be(prekey_id).
CREATE TABLE invite_prekey (
  invite_id       INTEGER NOT NULL REFERENCES invite(invite_id) ON DELETE CASCADE,
  prekey_id       INTEGER NOT NULL,
  created_s       INTEGER NOT NULL,
  pub             BLOB NOT NULL CHECK (length(pub) = 1216),
  seed_sealed     BLOB NOT NULL,
  superseded_ms   INTEGER,
  delete_after_ms INTEGER,
  PRIMARY KEY (invite_id, prekey_id)
);
-- Single-use: the winning request (§6.7). Kept for INVITE_LIFETIME after use, then deleted.
CREATE TABLE invite_used (
  invite_id       INTEGER PRIMARY KEY REFERENCES invite(invite_id) ON DELETE CASCADE,
  requester_id    BLOB NOT NULL CHECK (length(requester_id) = 32),
  dik_hash        BLOB NOT NULL CHECK (length(dik_hash) = 16),   -- BLAKE3(dik_pub)[0..16] of the winner (C2)
  request_id      BLOB NOT NULL CHECK (length(request_id) = 16),
  reply           BLOB NOT NULL,           -- the acknowledgement, re-sent to the same device (C2)
  used_ms         INTEGER NOT NULL
);
-- Received requests on reusable links (lanes, §7). row_key = request_id.
CREATE TABLE request (
  request_id      BLOB PRIMARY KEY CHECK (length(request_id) = 16),
  invite_id       INTEGER NOT NULL REFERENCES invite(invite_id) ON DELETE CASCADE,
  requester_id    BLOB NOT NULL CHECK (length(requester_id) = 32),  -- claimed (C1)
  dik_hash        BLOB NOT NULL CHECK (length(dik_hash) = 16),      -- authenticated by the setup (C2)
  lane            INTEGER NOT NULL CHECK (lane IN (1, 2)),   -- 1 Known, 2 Others
  work_level      INTEGER NOT NULL,
  arrival_ms      INTEGER NOT NULL,
  size            INTEGER NOT NULL,        -- bytes of body_sealed, for the 25 MB accounting
  display_name    TEXT NOT NULL,           -- normalised; shown only per §9.4
  name_skeleton   TEXT NOT NULL,
  matched         BLOB,                    -- account_ids of matched mutual contacts, 32 B each
  body_sealed     BLOB NOT NULL,           -- request body and the session state it created (M1b)
  UNIQUE (invite_id, requester_id, dik_hash)   -- one live request per authenticated device (§7.3, C2)
);
CREATE INDEX request_evict ON request (invite_id, lane, work_level, arrival_ms);
CREATE TABLE flood_state (                  -- §7.6, per reusable invite
  invite_id       INTEGER PRIMARY KEY REFERENCES invite(invite_id) ON DELETE CASCADE,
  ring            BLOB NOT NULL CHECK (length(ring) = 672),  -- 168 hourly u32_be counts
  ring_hour       INTEGER NOT NULL,        -- absolute hour index of the newest bucket
  protected       INTEGER NOT NULL,
  quiet_hours     INTEGER NOT NULL,
  min_work_prev   INTEGER NOT NULL,        -- min_work before the last change (7.3: 24 h floor)
  min_work_changed_ms INTEGER NOT NULL     -- when min_work last changed; 0 = never
);
-- Requests this device sent, for the escalation schedule (§7.5). row_key = u64_be(out_id).
CREATE TABLE outgoing_request (
  out_id          INTEGER PRIMARY KEY,
  inviter_id      BLOB NOT NULL CHECK (length(inviter_id) = 32),
  link_sealed     BLOB NOT NULL,           -- the invite payload (holds invite_seed)
  work_level      INTEGER NOT NULL,
  last_sent_ms    INTEGER NOT NULL,
  acked           INTEGER NOT NULL DEFAULT 0
);

-- Sessions (layout of the state: M1b). row_key = session_id.
CREATE TABLE session (                      -- amended by M1b §12
  session_id      BLOB PRIMARY KEY CHECK (length(session_id) = 16),  -- derived from the setup (M1b §3.6)
  setup_id        BLOB NOT NULL UNIQUE CHECK (length(setup_id) = 16),
  peer_account_id BLOB NOT NULL CHECK (length(peer_account_id) = 32),
  peer_device_id  BLOB NOT NULL CHECK (length(peer_device_id) = 16),
  status          INTEGER NOT NULL,        -- 1 initiated, 2 established, 3 retired (M1b §3.7)
  state_version   INTEGER NOT NULL,        -- serialisation version (M1b §5.10)
  state_sealed    BLOB NOT NULL,
  last_recv_ms    INTEGER NOT NULL DEFAULT 0,
  updated_ms      INTEGER NOT NULL
);
CREATE INDEX session_peer ON session (peer_account_id, peer_device_id);
-- Skipped message keys and skipped header keys (M1b). row_key = session_id ‖ u8(chain) ‖ u64_be(epoch) ‖ u32_be(n).
CREATE TABLE skipped_key (
  session_id      BLOB NOT NULL REFERENCES session(session_id) ON DELETE CASCADE,
  chain           INTEGER NOT NULL,        -- 1 classical, 2 post-quantum (M1b defines)
  epoch           INTEGER NOT NULL,
  n               INTEGER NOT NULL,
  key_sealed      BLOB NOT NULL,
  expires_ms      INTEGER NOT NULL,        -- stored + 30 days (M1b)
  PRIMARY KEY (session_id, chain, epoch, n)
);
CREATE INDEX skipped_expiry ON skipped_key (expires_ms);

-- Conversations and messages (content types and graph rules: M1b §5, §6).
CREATE TABLE conversation (
  conv_id         BLOB PRIMARY KEY CHECK (length(conv_id) = 16),
  kind            INTEGER NOT NULL,        -- 1 one-to-one (groups: M8)
  peer_account_id BLOB,
  disappearing_s  INTEGER                  -- NULL = off
);
CREATE TABLE message (
  conv_id         BLOB NOT NULL REFERENCES conversation(conv_id) ON DELETE CASCADE,
  message_id      BLOB NOT NULL CHECK (length(message_id) = 8),
  sender_account_id BLOB NOT NULL,
  sender_device_id BLOB NOT NULL,
  sent_ms         INTEGER NOT NULL,
  received_ms     INTEGER NOT NULL,
  content_type    INTEGER NOT NULL,
  body            BLOB NOT NULL,           -- content bytes (SQLCipher only)
  state           INTEGER NOT NULL,        -- queued, sent, delivered, read … (M1b)
  expires_ms      INTEGER,
  PRIMARY KEY (conv_id, message_id)
);
CREATE TABLE message_parent (
  conv_id BLOB NOT NULL, message_id BLOB NOT NULL, parent_id BLOB NOT NULL CHECK (length(parent_id) = 8),
  PRIMARY KEY (conv_id, message_id, parent_id),
  FOREIGN KEY (conv_id, message_id) REFERENCES message(conv_id, message_id) ON DELETE CASCADE
);
CREATE TABLE graph_gap (                    -- referenced but not held (M1b gap requests)
  conv_id BLOB NOT NULL, message_id BLOB NOT NULL CHECK (length(message_id) = 8), first_seen_ms INTEGER NOT NULL,
  PRIMARY KEY (conv_id, message_id)
);
CREATE TABLE seen_envelope (                -- duplicate rejection (M1b): envelope hash → seen time
  hash BLOB PRIMARY KEY CHECK (length(hash) = 16), seen_ms INTEGER NOT NULL
);
CREATE TABLE outbox (                       -- envelopes written before release (§2.8; M1b §12)
  out_id     INTEGER PRIMARY KEY,
  envelope   BLOB NOT NULL CHECK (length(envelope) = 400),   -- 408 before the cover (M1b §6.7), which isn't stored
  to_account BLOB,
  to_device  BLOB,
  created_ms INTEGER NOT NULL
);
CREATE TABLE seen_setup (setup_id BLOB PRIMARY KEY, until_ms INTEGER NOT NULL);           -- M1b §3.6, C3
CREATE TABLE held_envelope (hash BLOB PRIMARY KEY, envelope BLOB NOT NULL, arrived_ms INTEGER NOT NULL);  -- M1b §6.5
CREATE TABLE fragment (object_id BLOB, idx INTEGER, count INTEGER, total_len INTEGER, data BLOB, arrived_ms INTEGER, PRIMARY KEY (object_id, idx));  -- M1b §6.4
CREATE TABLE pending_content (content_id BLOB PRIMARY KEY, ck_sealed BLOB, content_hash BLOB, content_len INTEGER, count INTEGER, conv_id BLOB, sender_account BLOB, sender_device BLOB, flags INTEGER, arrived_ms INTEGER);  -- M1b §7, C4
CREATE TABLE pending_edit (conv_id BLOB, message_id BLOB, target BLOB, body BLOB, arrived_ms INTEGER, PRIMARY KEY (conv_id, message_id));  -- M1b §9.2
-- M1 build: the whole session layer of the device as one sealed blob (deviation recorded in the M1 report).
CREATE TABLE engine_state (id INTEGER PRIMARY KEY CHECK (id = 1), blob_sealed BLOB NOT NULL, saved_ms INTEGER NOT NULL);
```

M1b may change the session, skipped-key, message and graph tables before any code is written. It does so by amending this migration while no database exists, and with migration 2 afterwards.

### 3.3 Relay store (`relay.db`), migration 1

```sql
CREATE TABLE schema_version (version INTEGER NOT NULL);
CREATE TABLE bucket (
  bucket_id   INTEGER PRIMARY KEY,
  kind        INTEGER NOT NULL,     -- 1 general hold per client, 2 reserved invite tag, 3 mailbox owner, 4 carried (M2)
  owner       BLOB NOT NULL,        -- client key, tag or owner id, opaque to hp-store
  quota       INTEGER NOT NULL,     -- bytes
  used        INTEGER NOT NULL,     -- bytes, maintained in the same transaction as item changes
  UNIQUE (kind, owner)
);
CREATE TABLE item (
  bucket_id   INTEGER NOT NULL REFERENCES bucket(bucket_id) ON DELETE CASCADE,
  item_id     BLOB NOT NULL CHECK (length(item_id) = 16),   -- bundle_id
  rank        INTEGER NOT NULL,     -- eviction order inside the bucket: lowest evicted first (caller-defined)
  arrival_ms  INTEGER NOT NULL,
  expires_ms  INTEGER NOT NULL,
  bytes       BLOB NOT NULL,
  PRIMARY KEY (bucket_id, item_id)
);
CREATE INDEX item_evict ON item (bucket_id, rank, arrival_ms);
CREATE INDEX item_expiry ON item (expires_ms);
CREATE TABLE totals (id INTEGER PRIMARY KEY CHECK (id = 1), used INTEGER NOT NULL, cap INTEGER NOT NULL);
```

Migration 2 (M5a §7.7) adds to `totals` the lower cap of the carried bundles after a full disk and its time (`low_cap`, `low_ms`; §2.9).

**Quota mechanism** ⚑ (content comes in M2):

- `put(bucket, item, policy)` charges `len(bytes) + 64` (fixed per-row overhead) to the bucket and to `totals`, in one transaction.
- When the bucket's quota or the total cap would be exceeded, the policy decides. `Reject` refuses the item. `EvictLowest` deletes the bucket's items in `(rank, arrival_ms)` order until the new item fits, but only items whose `rank` is lower than the new item's; otherwise it rejects.
- The total cap defaults to `RELAY_STORE_DEFAULT` (200 MiB) and is a constructor parameter. The node sets a larger one with `set_cap` for the mailbox buckets (M5a §5.4); a cap set below what is stored deletes nothing.
- Expired items are deleted by `expire(now_ms)`.
- **Invariant**, checked after every transaction in debug builds and by a property test: `used = Σ charged sizes` per bucket, `totals.used = Σ used`, `used ≤ quota`, `totals.used ≤ cap`.
- Acceptance "relay-store quota is enforced": 100 000 random puts over 50 buckets never break the invariant. In addition, the file size after `VACUUM` is at most `cap + 1 MiB`.

---

## 4. Derivations from `root_seed` and account creation

All derivations use the labels already fixed in M0 §5.2. `derive_key` is BLAKE3 derive-key mode.

| Value | Derivation | Size |
|---|---|---|
| AIK | `HybridSigningKey::from_seed(derive_key::<64>(ACCOUNT_AIK, root_seed))`, seed = Ed25519 seed (bytes 0..32) ‖ ML-DSA ξ (32..64) | |
| `aik_pub` | `AIK.verifying_key()`, `ed (32) ‖ mldsa (1952)` | 1984 B |
| `account_id` | `BLAKE3(0x01 ‖ aik_pub)`: plain BLAKE3 hash of `suite_id` and the two public keys, as HLD §5.1 | 32 B |
| `backup_key` | `derive_key::<32>(ACCOUNT_BACKUP, root_seed)`, an XChaCha20-Poly1305 key (the backup blob itself is not in M1) | 32 B |
| recovery tag | `derive_key::<32>(RECOVERY_TAG, root_seed)[0..8]` | 8 B |
| recovery DHT key | Ed25519 signing key from seed `derive_key::<32>(RECOVERY_DHT, root_seed)`; its public key is the BEP-44 key | 32 B |

Device keys are random, from the injected RNG:

- `device_id` is 16 B, and must not be all-zero or equal to any `device_id` in the current manifest.
- The DSK is a fresh hybrid seed (64 B), the DIK a fresh X-Wing seed (32 B).

**Create account** (`hp-identity::create_account(store, vault, auth, rng, now_ms, display_name)`), one transaction after the vault file is written:

1. Draw `root_seed`, DMK and AUK.
2. Wrap DMK (Device slot) and AUK (Account slot) and write `vault.bin` atomically.
3. Create both databases.
4. Derive the AIK and `account_id`. Generate the device keys.
5. Build manifest version `max(1, now_s)` with this device, `added_at = now_s`, and sign it.
6. Generate SPK 1 and its prekey record.
7. Generate address key set version 1 (§8.1).
8. Commit.
9. The 24 words are shown from `mnemonic_from_seed(root_seed)` on request (needs AUK).

**Crash safety (C4).** Steps 2–8 build the whole installation in a temporary sibling directory `<dir>.creating-<16 hex random>`. After the commit, both databases are closed, the temporary directory is fsynced and renamed to `<dir>`, and the parent directory is fsynced.

- On open, a leftover `<dir>.creating-*` directory is removed: it never held a committed account.
- `<dir>` itself is never deleted automatically for any reason. An open that fails (wrong key, vault error, `TooNew`, corruption) returns the error and leaves every file in place.
- Creation refuses to start if `<dir>` already exists.

**Restore from phrase**: words → `root_seed` (`seed_from_mnemonic`), then steps 1–8 with that seed instead of a fresh one. The result has the same `account_id` and AIK, and new device keys. The new manifest's version is `max(1, now_s)`; it is greater than every manifest built before, by A2. Everything else (contacts, address key sets) comes from the account-state backup in a later milestone.

- Acceptance: restore on a fresh directory gives byte-identical `account_id` and `aik_pub`, for the BIP-39 test mnemonics and 100 random seeds.

---

## 5. Manifests and prekey records

Wire layouts are M0 §6.5 and §6.6. `hp-wire` checks structure; `hp-identity` checks meaning.

### 5.1 Building (own account; needs the AIK, therefore AUK and user authentication)

- `build_manifest(aik, devices, revoked, floor, now_s)`. `version = max(floor + 1, now_s)`, where `floor` is the highest version the device knows of: its stored manifest's, or a higher one reported by a contact, an own device (`StaleVersion`, message in M1b) or the account-state backup (C5; open item §0.4). `devices` must be 1–8 entries and `revoked` 0–32. Otherwise `IdentityError::TooManyDevices` or `TooManyRevoked`: **a ninth device or a 33rd revocation is refused by the builder and by the parser**.
- The signature is `AIK.sign(SIG_MANIFEST, bytes before the signature)`.
- **Two-device accounts in M1** (brief decision 4): the test harness builds a manifest listing both devices directly. Each device's keys are generated on that device's own store; the AIK is available to both because both are restored from the same `root_seed`.
- **Revoking a device**: remove it from `devices`, add its `device_id` to `revoked`, bump the version, sign. This triggers an address-key-set rotation (§8.2) and the M5 behaviour for invites. A full `revoked` list makes revocation fail with `TooManyRevoked` ⚑; the HLD offers no way out, and a user hitting 32 revocations needs a new account.

### 5.2 Verifying a received manifest (`verify_manifest(bytes, expected_account_id: Option<[u8; 32]>)`)

In order; the first failure is the error:

1. `hp-wire` decode: structure, counts, ascending order, `devices` and `revoked` disjoint, and no all-zero id in either (`OutOfRange`; `encode` refuses the same). *(2026-12-29:)* the store uses the all-zero id for "every device of a contact whose manifest is not here yet" (M5a §6.3 step 3), so none may come from outside.
2. `BLAKE3(0x01 ‖ aik_pub) == account_id` field, else `WrongAccountId`.
3. If `expected_account_id` is given, the field equals it, else `WrongAccountId`.
4. `aik_pub` decodes (`HybridVerifyingKey::from_bytes`), and `sig_aik` verifies under `SIG_MANIFEST` over bytes `0..len−3373`, else `BadSignature`.
5. Every `dsk_pub` and `dik_pub` decodes, else `BadKey`.

### 5.3 Accepting a manifest

Accepting compares the verified manifest with the stored one for that account:

| Case | Action |
|---|---|
| none stored | store |
| `version` > stored | store, if every `device_id` revoked in the stored manifest is still in the new `revoked` list or absent from its `devices` ⚑ (a revoked device can never come back). Devices that disappeared: delete their prekey records, sessions and skipped keys in the same transaction. |
| `version` = stored, same bytes | ignore (duplicate) |
| `version` = stored, other bytes | keep the stored one, record it in `manifest_conflict`, emit `ManifestConflict` (Q8) |
| `version` < stored | reject, `StaleVersion` |

After a restore, a new manifest that omits all old devices makes contacts drop them through the "disappeared" rule; no explicit revocation list is needed for that.

### 5.4 Prekey records

- **Own rotation** (`spk_tick(now_ms)`, pure; the store applies the result):
  - When the newest own SPK's `created_s` ≤ `now_s − SPK_ROTATION`, generate a new SPK: `spk_id` = previous + 1, wrapping is impossible before 2³² weeks.
  - Sign the record with the DSK under `SIG_PREKEY`.
  - Mark the old one `superseded_ms = now_ms`, `delete_after_ms = now_ms + SPK_GRACE`.
  - Delete the seed of every SPK past its `delete_after_ms`.
  - A device that was off for longer than a period rotates once on its next tick, and the previous key still gets its full grace from that moment.
  - On every rotation, the held SPK that contacts use (the latest `created_s` not more than `PREKEY_FUTURE_SKEW` ahead of the clock, before the new one is added) also gets `delete_after_ms = now_ms + SPK_GRACE`, whatever deadline it had. Normally it is the SPK just replaced. After a clock that ran slow it is an older SPK, because contacts ignored the record dated before it (step 6). A reusable invite's prekeys follow the same rule with `REUSABLE_PREKEY_GRACE` (§6.2). *Accepted limit (orch, 2026-12-16):* a device cannot tell that its clock runs slow, so if the slow clock keeps running past the old SPK's grace before it is corrected, that SPK is deleted; the grace is the bound.
  - The new record is sent to contacts over sessions (M1b fan-out). In the harness it is handed over directly.
- **Received record** (`accept_prekey(bytes, now_ms)`):
  1. `hp-wire` decode.
  2. The account's manifest is stored and lists `device_id`; otherwise ignore (`UnknownDevice`; not an error to the sender).
  3. The signature verifies under that device's `dsk_pub` with `SIG_PREKEY`, else `BadSignature`.
  4. `spk_pub` decodes, else `BadKey`.
  5. `created_at ≤ now_s + 600` (10 min clock skew) ⚑, else `FromFuture`.
  6. Stored only if `created_at` is greater than the stored record's. Equal `created_at` with different bytes keeps the stored one.
- **A record that comes before its manifest** (in place, M5a; Stand-in's report on the project issue, 7949612496; ruling of orch, 7949644726 and 7949743550, and the Stand-in, 7949714111). `send_identity` sends `MANIFEST`, `PREKEY` and `ADDRESS_KEY_SET` as three objects, and the prekey record can complete first; dropped at step 2, the next one came only with the contact's next rotation. A record received in a session (`receive_prekey(bytes, now_ms)`, which `hp-node` calls for every `PREKEY` it takes; `accept_prekey` stays the check above) that step 2 refuses **only** because the account's manifest is not stored yet, or does not list `device_id` yet, waits instead:
  - *What waits:* such a record only. A record of a device in the stored manifest's `revoked` list, or of a blocked account, never waits (`UnknownDevice`); nor does one whose `created_at` is more than `PREKEY_FUTURE_SKEW` ahead (`FromFuture`, as step 5).
  - *From whom:* as before, `hp-node` takes a `PREKEY` only from a session with a device of that account (for the own account, a device of the current own manifest, or an own device's copy).
  - *How:* kept as received, sealed under the device key, unchecked, in `prekey_waiting` (M5a §7.7); nothing reads it before its check. Per (account, device) only the newest by `created_at` waits (an older or equal one is `Ignore`); at most `MANIFEST_MAX_DEVICES` devices of one account wait, and a further device's record is refused (`UnknownDevice`) and pushes nothing out.
  - *How long:* `SPK_ROTATION` from its arrival (the upkeep's `spk_tick` deletes it; so does any later step that reads the table); it also goes with its contact (removal, by sync too), on a block, and when its device is revoked.
  - *When a manifest is stored* (§5.3 `Store`), in the same transaction: each waiting record of that account whose device the manifest lists is checked with steps 3 to 6 against it; one that passes and is newer is stored, and every checked one is deleted. One whose device the manifest revokes is deleted; one whose device it neither lists nor revokes keeps waiting. `accept_manifest` reports the devices whose records were stored as `IdentityEvent::PrekeysAcceptedLate { account_id, devices }`, and `confirm_claim` (§6.9) passes that on for the manifest that proves a request; `hp-node` then sets up sessions by the session rule (M5a §2.5 step 6). When an own manifest also closes links (M5a §3.2 step 4), the one event `LinksClosed` names both (`late_prekeys`). A contact's record stored this way goes to the own other devices like one accepted at once (M5a §4.1).
- **Until the contact has it** (in place, M5a; orch, 7980649143, 7989174512). A prekey record is 6 860 B: 19 chunks and a pointer, which go once and expire after 72 h. One lost bundle loses the record, and no routing ack says so, since chunks have none. A manifest is the same, and so is an address key set too long for one bundle. A contact that misses two records in a row, or is away for more than 14 days, has no prekey here that still works. So all three objects go again until they arrive:
  - *The receipt:* a device that has read a `MANIFEST`, `PREKEY` or `ADDRESS_KEY_SET` object of a contact, from that contact's own device, sends the object's id back in `DELIVERED` (`0x06`), with the receipts it sends anyway (M3 §6.4). It says that the object arrived, not that it was taken. An object that comes again in the session, in a new envelope, is answered again: the first receipt was lost *(orch, issue #1, 8015869119)*. *Under a claim that nothing has proven yet* (§6.9) no receipt goes out: it waits for the proof, and goes with a refusal. So the manifest of an impostor is met with the same silence whoever it claims to be. For an object in a single bundle its routing ack is enough.
  - *What waits:* per contact device and type the newest object sent to it, from the commit that writes its outbox rows until the receipt of that same device (`identity_sent`, M5a §7.7). A newer object takes the older one's place. It goes with the contact, on a block, and when the device is revoked.
  - *When it goes again:* the upkeep (once a minute) sends it again to that device only, unchanged, so with the same id (as M5a §4.5 rule B does), once no outbox row of it is left, so at most once in `BUNDLE_MAX_LIFETIME`. The first time it does so by itself. After that, only if the device has shown since the last sending that it is there: a message of it opened, or a link with it was bound. So an account that is gone for good gets each object twice.
  - *After everything else* (orch, 7989174512)*:* these further sendings are up to about 90 bundles, and they become due just when a device comes back. So they are built one bundle at a time, each only while no other outbox row waits to be built and no other postage is minted or due (M4 §15.15, §15.16). A message written meanwhile waits for one bundle at most. The first sending goes as any other object.
  - *What others can see:* no more than of the weekly record or a new manifest today, which go to the same tags in the same envelopes. Over a bound link they go on that link alone. A sending that follows a sign of the device goes at the upkeep's next minute, not with the answer to it.
  - *A new contact whose address key set isn't here yet* (in place, 2026-12-26; orch's ruling of 2026-12-23). Everything goes to it under its reply tag (§6.6), which it listens on only until it has this account's first manifest and prekey record (M4 §15.14, Fix 4). So a manifest, a record or a key set published after that (a device linked, one revoked) is not heard. When its key set comes, each of these that has no ack yet, or is still being built, goes at once under the tags of that set, in the envelopes it had, by the rule of M1b §6.7. The receipts are the net below, and send nothing beside it, since the outbox rows are still there. What had run out by then (72 h) goes by the receipts, at the upkeep's next minute. *Provisional, for orch:* the ruling had a fresh sending of what stands then, by a mark in `identity_due`. The cover came after it and moves the rows themselves, so a mark would send everything twice. With two manifests in between both arrive, and the newer counts (§5.3).
  - *Not covered:* an own other device (it gets records by sync, M5a §4.4).
- **A record that ran out** (orch, 7972740741): `SPK_ROTATION` + `SPK_GRACE` (14 days) after its `created_at`, a device that was on since has deleted the secret. Only the session rule (M5a §2.5 step 6) looks at this: it sends no setup under such a record. The cost: a device that was off for longer still has the secret and could have opened one; it gets its setup when its newer record comes. Nothing else checks a stored record's age.
- Acceptance (identity, brief item 4) over simulated time:
  - rotation at 7 d;
  - setup with the previous SPK accepted until 14 d and rejected after;
  - newest `created_at` wins;
  - records for unlisted devices ignored.

---

## 6. Invites (D11)

### 6.1 Creation

`create_invite(kind, now_ms, rng, options)`, where `options` = expiry (reusable, optional), access word (reusable, optional) and label:

1. Draw `invite_seed` (32 B).
2. Derive the seven values of HLD §5.3 with M0's labels:

| Value | Derivation |
|---|---|
| `invite_psk` | `derive_key::<32>(INVITE_PSK, seed)` |
| `invite_tag` | `derive_key::<32>(INVITE_TAG, seed)[0..8]` |
| `reply_tag` | not from the seed since 2026-12-24: from the requester's `reply_key`, §6.6 |
| `invite_knock` | `derive_key::<20>(INVITE_KNOCK, seed)`; single-use only (M4 uses it) |
| `invite_dht_key` | Ed25519 key from seed `derive_key::<32>(INVITE_DHT, seed)` (M4) |
| `invite_onion_key` | Ed25519 key from seed `derive_key::<32>(INVITE_ONION, seed)`; single-use only (M4) |
| `bundle_key` | `derive_key::<32>(INVITE_BUNDLE, seed)` |

3. Generate invite prekey 1 (an X-Wing key, `prekey_id = 1`).
4. Build and seal the invite bundle (§6.3).
5. Store everything in one transaction.
6. Return the link payload (M0 §6.4):
   - `expiry`: for single-use, `now + INVITE_LIFETIME` in minutes; for reusable, the user's choice or 0.
   - `node_count = 0` in M1.

Values marked M4 are derived and covered by golden vectors, but nothing uses them before M4. They are not stored; they are re-derived from the seed.

### 6.2 Invite prekey rotation and life (reusable)

Rotation uses the same rule as §5.4 with `REUSABLE_PREKEY_ROTATION` and its 7 d grace:

- A new prekey gets `prekey_id + 1`, and the bundle is rebuilt and resealed.
- Requests may use the current or the previous prekey; the setup message names `prekey_id` (M1b).
- Single-use invites have one prekey. It is deleted when the invite is used (after the reply is committed) or when it expires.

### 6.3 Invite bundle: plaintext 4 870 B fixed, sealed 4 912 B

Plaintext (`hp-wire` type `InviteBundle`, key-carrying object):

| Offset | Len | Field | Rules |
|---|---|---|---|
| 0 | 1 | `suite_id` | `0x01` |
| 1 | 1 | `fmt` | `0x01` |
| 2 | 1 | `kind` | `0x01` / `0x02`, must equal the link's |
| 3 | 32 | `account_id` | must equal the link's; `BLAKE3(0x01 ‖ aik_pub)` must equal it (checked by `hp-identity`) |
| 35 | 1984 | `aik_pub` | |
| 2019 | 16 | `device_id` | inviting device |
| 2035 | 1216 | `dik_pub` | inviting device's DIK |
| 3251 | 4 | `prekey_id` | ≥ 1 |
| 3255 | 8 | `prekey_created_at` | Unix seconds |
| 3263 | 1216 | `prekey_pub` | X-Wing |
| 4479 | 1 | `min_work` | single-use: `0`; reusable: `REQUEST_WORK_BASE..=REQUEST_WORK_MAX` |
| 4480 | 1 | `name_len` | `0..=64` |
| 4481 | 64 | `name` | UTF-8, `name_len` bytes, then zero padding; the receiver normalises (§9) |
| 4545 | 1 | `mbox_count` | number of mailboxes, `0..=5` (`MAILBOXES_MAX`); `0` in M1 |
| 4546 | 4 | `mbox_first_epoch` | tag epoch (`unix_s / 86400`) of row 0; `0` iff `mbox_count = 0` (C6) |
| 4550 | 320 | mailbox tags | 8 rows (`INVITE_MBOX_EPOCHS`), one per epoch `mbox_first_epoch + r`; each row 5 slots × 8 B; the first `mbox_count` slots of every row hold tags, the rest are zero. M4 rebuilds the bundle when the inviter is online at an epoch change. |

- Fixed size, so a bundle's length reveals neither the name length nor the mailbox count.
- Sealed (`InviteBundleSealed`): `suite (1) ‖ fmt (1) ‖ nonce (24) ‖ ciphertext (4870) ‖ tag (16)`, XChaCha20-Poly1305 under `bundle_key`, AAD = bytes `0..2`.
- No bundle hash is bound into the setup transcript (M1b approval C2): bundles are rebuilt (C6, M4), and the setup binds the keys themselves.
- No signature (HLD §5.3).
- Validation on open:
  - the AEAD tag;
  - the decode;
  - `kind` and `account_id` equal the link's;
  - the `account_id` hash;
  - the keys decode (`dik_pub`, `prekey_pub` and `aik_pub` through `hp-crypto`);
  - the link has not expired (`now` < `expiry` for single-use).

### 6.4 Contact request: outer object (visible to relays)

`hp-wire` type `ContactRequest`, key-carrying object:

| Offset | Len | Field | Rules |
|---|---|---|---|
| 0 | 1 | `suite_id` | `0x01` |
| 1 | 1 | `fmt` | `0x01` |
| 2 | 1 | `kind` | `0x01` / `0x02` |
| 3 | 8 | `invite_tag` | |
| 11 | 1 | `work_level` | single-use: `0`; reusable: `REQUEST_WORK_BASE..=REQUEST_WORK_MAX` |
| 12 | 8 | `work_nonce` | single-use: `0` |
| 20 | 8 | `postage_nonce` | |
| 28 | 2 | `setup_len` | `1..=16384` |
| 30 | var | `setup` | the session setup message of M1b, invite variant; its first AEAD payload is the request body (§6.6) |

How the request is split into 480 B bundles, and how the bundles are reassembled, is M1b (it is the same problem as the setup message) ⚑.

- **`request_id`** = `BLAKE3(request bytes with postage_nonce set to zero)[0..16]`. It is the deduplication key everywhere (inviter, relays in M4).
- **Postage**: `postage_bits(request_id, postage_nonce)` ≥ `POSTAGE_BITS_MSG` (22) for single-use, ≥ `REQUEST_WORK_POSTAGE_BITS` (12) for reusable. These are M0's `postage_bits`, `postage_mint` and `postage_verify` with `request_id` in place of `bundle_id`.
- **Work puzzle** (reusable only), statement ⚑:
  - `core` = the request bytes with `work_nonce` and `postage_nonce` both set to zero.
  - `c` = `derive_key::<32>(REQUEST_PUZZLE, core)`.
  - One evaluation: `out(n) = argon2id(Argon2Profile::RequestWork, password = c ‖ u64_be(n), salt = c[0..16])`, 32 B.
  - The request is valid at level `w` iff `leading_zero_bits(out(work_nonce)) ≥ w`, counting from the most significant bit of byte 0, as postage does.
  - `mint(core, w)` tries `n = 0, 1, 2, …` and returns the first that is valid; on average 2^w evaluations. `verify(core, w, n)` is one evaluation, about 0.1 s on a phone if HLD §5.3's "3 s at w = 5" holds. Both timings go into `hp-bench` (§13).
  - Because `core` includes `work_level`, a solution is tied to its claimed level, and a resent request at `w + 1` needs a new solution.
  - Order when sending: build the request with both nonces zero, mint the work, write `work_nonce`, then mint the postage.

### 6.5 Request validation (inviter side), in order

Each failing step ends processing; nothing is stored or shown, and no reply is sent.

1. Decode the outer request. Find the invite by `invite_tag`. It must be `open` (single-use) or `open` and not revoked (reusable), and `kind` must match. Otherwise drop.
2. Postage (cheap), checked for every request (Q5), else drop.
3. Duplicate `request_id`:
   - single-use: same `request_id` as `invite_used` → re-send the stored acknowledgement (idempotent; the requester resends identical bytes, §7.5);
   - single-use invite already `used`, other `request_id` → drop;
   - reusable: a stored `request_id` → drop.
4. Decrypt the setup against the named invite prekey (current or in grace) and DIK, with `invite_psk` (M1b). This authenticates the requesting device's `device_id` and `dik_pub` (Q4). Failure → drop.
5. Decode the body (§6.6). `requester_id` ≠ own `account_id`, else drop. **`requester_id` is a claim** (C1): nothing so far proves the device belongs to that account.
6. Blocklist: claimed `requester_id` blocked → the *Blocked* lane, which means dropped silently and counted (HLD §5.3 item 1, §5.6).
7. Single-use (§6.7) or reusable (§7).

Working on the claim is safe here (C1):

- A blocked account claiming another id still has to pass the manifest check of §6.9.
- A stranger cannot compute a token whatever id it claims.
- A requester that claims a third party's id together with valid tokens (it shares a contact with the inviter) reaches *Known*. It is then deleted at the manifest check, with nothing shown.

### 6.6 Request body (inside the session, M1b's first AEAD payload)

`hp-wire` type `RequestBody`, key-carrying object, fixed size **936 B** (C1; 912 B before 2026-12-24, with a `reply_tag` of 8 B in the place of `reply_key`):

| Offset | Len | Field | Rules |
|---|---|---|---|
| 0 | 1 | `suite_id` | `0x01` |
| 1 | 1 | `fmt` | `0x01` |
| 2 | 32 | `requester_id` | the claimed account (§6.9) |
| 34 | 1 | `name_len` | `0..=64` |
| 35 | 64 | `name` | UTF-8 then zero padding |
| 99 | 32 | `reply_key` | random, not all-zero, for single-use links too |
| 131 | 1 | `flags` | bit 0 `has_access_mac`; others zero |
| 132 | 32 | `access_mac` | zero unless `has_access_mac` |
| 164 | 1 | `token_count` | single-use: `0`; reusable: exactly `48` (`INTRO_TOKENS`) |
| 165 | 768 | tokens | `token_count` × 16 B, rest zero |
| 933 | 3 | padding | zero |

- **`reply_key`** *(2026-12-24, for the cover, M1b §6.7)*: the requester's own choice, for either kind of link *(single-use too: the reference, 8021316714 point 5)*. Both ends derive from it `reply_tag = derive_key::<32>(INVITE_REPLY, reply_key)[0..8]` and the cover's key for that tag. So nobody else who has seen the link can recognise the inviter's answer or take the cover off it. The inviter keeps `reply_key` sealed beside the interim route (`contact_route`, 7 days), the requester beside its join, and both delete it with that row.

- The requesting device's `device_id` and `dik_pub` are not repeated here; the setup message carries them, encrypted and authenticated (Q4, M1b).
- The requester's mailbox tags are not carried; how the requester's mailboxes listen for `reply_tag` is M4.

- The requester's first messages are ordinary ratchet messages after the setup (M1b).
- Inside the encrypted body, `reply_tag` is visible only to the inviter, so reusable-link requesters cannot learn each other's reply tags (acceptance, brief item 5).
- A test with two requesters on one link checks that neither's stored state or received bytes contain the other's `reply_tag`.

**Opened again** *(orch, 2026-12-28)*. The same link opened again while its join is under way keeps that join: its row, the `reply_key` and the request. The app hears `JoinStarted` as before. A new join would listen under another reply tag, and the inviter answers only the first request of a single-use link (§6.7), so the second tap would use the link up for nothing.
- *The same* is the same invite, by its seed, not the same text: a link can name other DHT nodes and be the same invite.
- A request that is out and has no answer yet goes again at once, with the same bytes and the same ack secrets. It doesn't while its fragments still wait for their stamps, while it is being rebuilt, or once the link is past its date. An acknowledged one doesn't either.
- *When a join is over, so that the link opens a new one* (orch, 2026-12-29): `INVITE_LIFETIME` after the link's date, when the inviter keeps nothing of the invite any more. For a reusable link also `INVITE_LIFETIME` after the join began, since nobody is told that a request was declined.
- *A join that is done* (orch, 2026-12-29): a single-use link stays with it, since it can give no other. A reusable one opens a new join, as before.
- Another invite of the same account replaces the join under way, as before.

### 6.7 Single-use: first valid request wins

- **Accept.** The first request that passes §6.5 is accepted automatically. In one transaction:
  - create a **provisional** contact (§6.9) and the session (M1b);
  - create `invite_used` with the winner's `requester_id`, `dik_hash = BLAKE3(dik_pub)[0..16]` and `request_id`;
  - set the invite to `used`;
  - queue the **acknowledgement**. This is the session's first message to `reply_tag`, an `Ack` content (M1b) with no keys and no manifest, so the requester stops retrying. Its bytes are stored in `invite_used.reply`.
- **After the commit**, delete the invite prekey seed. Everything else is deleted after `INVITE_LIFETIME` from `used_ms`.
- **Retries** (C2):
  - A request with the winner's `request_id` gets the stored acknowledgement again. The bytes are identical: the single-use requester resends the same request, §7.5. Such a replay is harmless, because the acknowledgement goes to `reply_tag` and opens only in the winner's session.
  - Any other request is dropped (§6.5 step 3). The prekey is gone, so it could not be decrypted anyway.
- **The rest of the reply** is the inviter's address key set (§8.4), manifest and prekey records. It is sent only when the contact becomes final (§6.9).
- **Expiry.** At `expiry` an unused invite becomes `expired`, and its prekey and seed are deleted.

### 6.8 Reusable: confirmation, revocation

- A request that passed §6.5 goes to a lane (§7).
- Nothing reaches the user, and no reply is sent, until the user accepts.
  - **Accept**: create a provisional contact (§6.9) and the session, and send the acknowledgement to the requester's `reply_tag`.
  - **Decline**: delete the request.
- Further requests on the link keep working.
- **Revocation** (`revoke_invite`): in one transaction, delete every invite prekey seed, the seed and the bundle, and every stored request of the link. Set the state to `revoked`. Then checkpoint (§2.7).
  - Afterwards a request cannot be decrypted, because its setup needs a deleted prekey. The acceptance test uses three requests accepted, then revocation, then a fourth that fails at step 1 (state `revoked`), and fails at step 4 even when step 1 is bypassed in the test.
  - Contacts already made are unaffected.
- **Expiry** (a reusable link with an expiry; `invite_tick`; reviewer, upkeep B3, 2026-12-16): at `expiry` the link becomes `expired` (state 3). It takes no new request (§6.5, step 1), and its invite prekeys, seed, bundle and access key are deleted at once. Its tag (the `invite_tag` column, since the seed is gone) is still listened on while something that came through the link is under way:
  - a stored request, which the user can still accept or decline;
  - or a contact made from it (`contact.origin_invite`) that is still provisional, or whose prekey or address key set has not arrived yet. The requester sends its manifest, prekey and address key set as separate objects that may arrive in any order, and addresses the inviter by the invite tag until it has the inviter's address key set (M3 §14, item 3), so the manifest alone (the contact final) is not enough. *Provisional, for orch.*
  - When nothing is under way, and at the latest `INVITE_LIFETIME` after `expiry`, the link becomes `revoked` (state 4, closed) and its stored requests are deleted. A provisional contact accepted late keeps its own deadline (§6.9), but its tag is no longer listened on.
  - The inviter's internet node keeps the tag at the anchors without a bundle meanwhile, and sends `DropBundle` (which purges what an anchor holds on the tag, the requester's identity included) only when the drain ends (M4 §15.4, "Upkeep B3").
  - A link the user revokes is closed at once, also while it drains (orch confirmed, 2026-12-16).

### 6.9 Provisional contacts (C1)

*(In place, M5a; the gap and its fix: project issue, 8005662790; orch's rulings 8005696475 and 8005889815. Until then a request in the name of a contact that was final already left its session under that contact, with nobody to check it: what the requester wrote showed as the contact's, its address key set took the contact's place, and with the contact's `device_id` what the user wrote to the contact was sealed for it.)*

**The claim.** What a request claims (an account), and what its setup authenticated (a device id and a DIK), are kept apart from every other contact until the requester's manifest proves them. An accepted request makes a contact and a session under an **account id of its own**: 32 random bytes `P`, known on this device only. `P` is in nothing that goes out, in no op, backup or copy to a linked device, and the session binds the claimed account from the start (M1b, associated data and the ids inside messages). So a claim can neither read, write nor change anything of the account it names, whether that is a contact here or not.

- `contact.account_id = P`, `contact.provisional = 1`, `provisional_until_ms = now_ms + INVITE_LIFETIME`;
- `claimed_account_id`, `claimed_device_id` and `claimed_dik_hash` hold the claim;
- **at most `UNPROVEN_PER_ACCOUNT_MAX` (4) open claims to one account;** one more ends the oldest. Each took an invite of its own, and on a reusable link the user's yes too, so nobody can push the real person's claim out cheaply.

**Nothing outside depends on what is known here.** Whether the claimed account is a contact, and whether the claim contradicts its manifest, changes nothing that a requester or an onlooker can see before its manifest comes: the same acknowledgement, the same link binding, the same tags listened on, the invite used, its messages taken and acknowledged, over a restart too and whatever manifest of the account comes from elsewhere. Otherwise whoever holds an invite could find out who is a contact here. The **user** may be told at once: the request (reusable) and its acceptance (single-use) say whether the account is new here, is a contact but not proven, or is a contact and contradicted by its manifest (the device id is listed with another DIK, or revoked).

**The requester's side.** The requester sends its manifest (and its prekey record and address key set) in the session:

- when the acknowledgement arrives;
- or, if it writes a first message before that (M4 §15.21), the manifest goes ahead of that message, right after the request. The inviter shows nothing before the manifest, and may accept and read while the requester is away. When the acknowledgement arrives, it isn't sent a second time while its bundles last, unless a link bound to the inviter is there by then, over which it is quicker.

**Until the claim is proven**, of what comes in the session

- only a manifest is taken, and a link binding, for `P` (bundles without postage wait for it, M4 §15.16). Its value is made with the sender's ids (M4 §15.15), so it is checked with the claimed account and the session's device;
- every other content object is **held**, sealed, in the order it came: at most `UNPROVEN_HELD_MAX` (64) objects and `UNPROVEN_HELD_BYTES` (256 KiB) for a session, `UNPROVEN_HELD_TOTAL` (256) and `UNPROVEN_HELD_TOTAL_BYTES` (1 MiB) in all. That goes for the prekey record and the address key set too: a set is not signed, so an impostor's would lead what is written to the contact to the impostor's tags. What finds no room is not acknowledged and is tried again after the proof;
- acks and ephemeral content are dropped.

Nothing is stored in a conversation or shown, no address key set is sent to it, and tokens and lanes are not recomputed. The app cannot write to `P`: it never learns that id.

**The check** (`confirm_claim`, `settle_claims`). A manifest that is valid for the claimed account (§5.2) decides, whatever brought it: the session itself, or, for a contact, any other way a manifest is accepted (§5.3). For each claim to that account:

1. The manifest lists `claimed_device_id` with `BLAKE3(dik_pub)[0..16] == claimed_dik_hash`: **proven**. In one transaction `P` becomes the account: its contact row (or, if that account is a contact already, the row that is there, which keeps its name, verification, key sets and timers, with one device more), the session, what is in the outbox, pending pointers, link endpoints and the reply route; and this account's manifest, prekey records and address key set are marked as due to that device (M5a §4.5). They go under the reply tag that the request named until that device's own address key set is here, since a restored account may not have the former one. What was held is given out in its order, by the rules for any content of that contact: an address key set by its version, a prekey record by its signature.
   The manifest itself does what any newer manifest of a contact does (§5.3, M5a §4.5), if the account is a contact here: the devices it revokes go, with their sessions, and what they never acknowledged goes to the contact's other devices.
2. Anything else: the claim **stays as it is**, also when the manifest contradicts it. If it ended there, whoever made it would see its messages no longer acknowledged, and so that the account is a contact here.

A claim is **refused** by the manifest that its own session brings: one that fails §5.2, isn't the claimed account's, or doesn't list the session's device with its DIK. The contact `P` goes with its session, skipped keys, held content and conversation. `RequestIdentityMismatch` is raised, and the app is told that the claim was false. The contact, if there is one, is as it was, and so is every other claim.

A stop between the manifest's transaction and the claims' leaves a claim unproven, never more: the next start settles it. A stop between the proof and what it gives out leaves the held rows, given out at the start.

**A claim ends without a proof** when `provisional_until_ms` passes (`provisional_tick`), and when the claimed account is **blocked** (§8.5; also by an own device's op), which ends every claim to it. A removal of the real contact neither proves nor ends one.

**A finished join goes with its contact** (orch's ruling, 2026-12-23). When a contact is removed (the two cases above, an own device's `ContactRemoved` (M5a §4.2), and a block, §8.5), the `joining` row of a finished join (state 4) by that account's invite is deleted in the same transaction. The row holds the inviter's bundle, from which the device it names would stay known here, so that a later setup from it would open a session; and the sealed link. Being a contact again takes a new invite. A join under way (states 1 to 3: a new invite of that account opened meanwhile) stays, and so does the session its request made (the one whose `setup_id` is the stored setup's), because the inviter answers in it; every other session with the account goes. That is the rule for a removal only: **a block ends a join under way too** (orch's ruling, 2026-12-23; §8.5).

**Tests**:

- A requester claiming another account's id with valid tokens (it shares a contact with the inviter) reaches *Known*. Its manifest then fails step 1 or 2; the contact and session are deleted and nothing is stored in a conversation.
- A requester that never sends a manifest is deleted at `INVITE_LIFETIME`.
- A request in a contact's name with the contact's device id: nothing it sends shows, no key set of it is taken, nothing written to the contact goes to it, and the contact stays as it was (`hp-identity/tests/claims.rs`, `hp-node` `engine/claims.rs`).
- What goes out, and the tags listened on, are the same for a claim that is contradicted, one to a contact's unknown device, and one to an account that is no contact here.
- A contact that restored its account on a new device, through both kinds of invite, with stops after every step: one contact, all it wrote in its conversation, this account's identity at the new device.
- Two claims to one account: the manifest proves its own, and the other goes on to its own end. A fifth ends the oldest. A block ends all.
- Content past the limits, in number and in bytes, is there after the proof, also over a restart.

---

## 7. Requests on reusable links (D13): lanes, work, flood

### 7.1 Classification (ALGORITHMS §14 order)

1. Blocked account → dropped (§6.5 step 6).
2. Valid access word → *Known*. `access_key = derive_key::<32>(INVITE_ACCESS, seed ‖ u8(len(word)) ‖ word)`; `access_mac = keyed_hash(access_key, requester_id)`. Compared with `subtle`. The word is NFKC-normalised, trimmed of leading and trailing white space, and 1–32 bytes ⚑; the inviter stores `access_key`, not the word.
3. Any token matches → *Known*. The matching contacts are recorded in `matched` for display.
4. Else *Others*.

### 7.2 Mutual-contact tokens

- **Token** for contact C: `keyed_hash(intro_key_C, "intro" ‖ requester_id ‖ inviter_id)[0..16]`. `"intro"` is 5 ASCII bytes. `intro_key_C` is from C's newest address key set that the holder has, with `intro_permitted = 1`.
- **Requester**:
  1. Take the eligible contacts: those whose newest address key set has `intro_permitted = 1`.
  2. If more than 48, pick a uniformly random subset of 48 (partial Fisher–Yates with the injected RNG).
  3. Compute their tokens and fill up to 48 with uniformly random 16 B values.
  4. Shuffle the 48 uniformly (Fisher–Yates).
  - The inviter's own `account_id` is never used as a C.
- **Inviter**:
  1. For each own contact C' with a stored address key set (newest and, if within its listening period, the previous version), compute the expected token with `inviter_id` = own `account_id`, into a set.
  2. Look up the 48 received tokens. A match is a mutual contact.
  - Cost: one keyed hash per contact version per request (0.15 µs, ALGORITHMS §14).
- A requester learns nothing about matches (no reply carries them).
- A user who turns off "let my contacts show me as a mutual contact" triggers an address-key-set rotation with `intro_permitted = 0`, and contacts stop using its old `intro_key`.
- **Acceptance**: a stranger's request carries 48 random tokens; across 10 000 random token sets against an inviter with 500 contacts, nothing matches. The probability of a chance match is 10 000 × 48 × 500 / 2¹²⁸ ≈ 7 × 10⁻³².

### 7.3 Lane storage and eviction

| Lane | Limit per link | When full |
|---|---|---|
| *Known* | `REQUEST_KNOWN_MAX` = 1000 ⚑ (Q6) | the new request is handled as *Others* |
| *Others* | `REQUEST_INBOX_MAX` = 5000 and `REQUEST_INBOX_BYTES` = 25 MiB ⚑ (HLD "about 25 MB") | evict the lowest `(work_level, arrival_ms)`, i.e. the lowest work first, then the oldest. Evict only if that key is lower than the new request's; otherwise the new request is not stored. |
| *Blocked* | not stored; a per-link counter only | — |

- *Others* requests are admitted only after `verify` of their work (Q5). They are rejected when `work_level` is below the minimum `min_work` advertised by this link at any time in the last 24 h ⚑. This means requesters who fetched the bundle before a protected-mode raise are not punished, and an attacker cannot ignore the raise for more than a day.
- **One live request per authenticated device per link** (C2): a newer request replaces a stored one only if it has the same claimed `requester_id` **and** its setup authenticated the same `dik_pub` (`dik_hash` equal). This is how a retry at a higher level is recognised. A request claiming a stored requester's id from another device is a separate entry and never replaces or reaches the other's.
- Test for the attack: an attacker claims the victim's `requester_id` with its own DIK. The victim's stored request is unchanged, and the attacker's is a second entry.
- **Acceptance**: 10 000 junk requests in *Others* never displace a *Known* request. Eviction order is checked with requests of mixed `w` and arrival.

### 7.4 Notifications and display (identity's part)

- *Known*: emits `RequestEvent::Known { invite_id, name, matched_contacts }`.
- *Others*: emits only `RequestEvent::OthersCount { invite_id, count }`; the event never carries a name.
- The display rules are in §9.4.

### 7.5 Requester side: escalation (pure, `request_tick(now_ms)`)

- **First send**: `w = max(REQUEST_WORK_BASE, bundle.min_work)`.
- **Escalation**: if the request is not acknowledged (no reply decrypted on `reply_tag`) and `now_ms ≥ last_sent_ms + REQUEST_RETRY_ESCALATE`, set `w = min(w + REQUEST_RETRY_ESCALATE_STEP, REQUEST_WORK_MAX)`, rebuild the request, mint, and resend.
  - "Rebuild" means a new setup message (M1b decides whether the same ephemeral may be reused), so `request_id` changes.
- **Same level**: at `REQUEST_WORK_MAX` the request is resent at the same level every 6 h.
- **Same device**: a rebuilt request must use the same device, so its setup authenticates the same DIK and it replaces the stored one (C2).
- **Acknowledgement**: the inviter's reply.
- **Single-use**: no escalation; the identical bytes are resent every 6 h until acknowledged, or until the link's expiry (§6.7).

### 7.6 Flood detection and protected mode (pure; ALGORITHMS §14, Q1)

- **Ring**: per reusable link, 168 hourly counters of *Others* admissions (`flood_state.ring`). Hour index `h = now_ms / 3 600 000`; advancing the ring zeroes every skipped bucket.
- **Trigger**: evaluated on every admission and on every `flood_tick(now_ms)`.
  - `last24` = sum of the newest 24 buckets.
  - `mean6` = (sum of buckets 25–168) / 6.
  - `trigger = max(FLOOD_THRESHOLD_COUNT, FLOOD_THRESHOLD_FACTOR × mean6)`, computed in integers as `5 × sum / 6`, rounded down.
  - Enter protected mode when `last24 > trigger`.
- **Protected mode**:
  - `min_work` = `REQUEST_WORK_BASE + PROTECTED_MODE_WORK_INCREASE` (capped at `REQUEST_WORK_MAX`);
  - the bundle is rebuilt and resealed (republished in M4);
  - emit `InviteFlood { invite_id }`;
  - the UI offers "Revoke this link" (M3).
- **Leave**: at every hour boundary, a quiet hour is one with `last24 < trigger / 2`; otherwise `quiet_hours` resets to 0. After `PROTECTED_MODE_QUIET` (72) consecutive quiet hours: leave protected mode, `min_work = REQUEST_WORK_BASE`, rebuild the bundle.
- **Acceptance**: driven by `now_ms`, enter at the stated threshold (21 in 24 h on a quiet link, and the 5× case on a busy one), stay while traffic continues, and leave exactly at 72 quiet hours.

---

## 8. Blocking (D12) and address key sets

### 8.1 Address key set

- **Content**: `tag_key`, `addr_key`, `intro_key` (32 B each, random) and `mbox_key_i` (32 B each, `0..=5`; none in M1).
- **Versions**: `aks_version` (u64) starts at 1 and increases by 1 per rotation. A restored account's first set starts at `now_s` (A2; M5a §6.1): contacts may hold a set of the lost device.
- **When a new set is used**: `effective_epoch` is the tag epoch (`now_s / 86400`) at rotation. The new set is used for sending tags from rotation on.

### 8.2 Rotation and batching (pure, `rotation_tick(now_ms)`)

- **Requests**: block, unblock (no rotation), device revocation, and the intro-permission toggle each set `pending_since_ms` if it is unset.
- **When rotation runs**: when `pending_since_ms` is set and (`last_rotation_ms` is unset or `now_ms ≥ last_rotation_ms + KEY_ROTATION_BATCH`).
  1. Generate the new set.
  2. Store it.
  3. Set `last_rotation_ms = now_ms`.
  4. Clear `pending_since_ms`.
  5. Queue one notice (§8.4) per remaining contact account, and one per own other device. Fan-out to devices is M1b.
- **Batching**: blocks arriving within the hour after a rotation are batched into the next one. There is at most one rotation per `KEY_ROTATION_BATCH`.
- **Who gets the notice**: blocked accounts are excluded at queue time, so a block that arrives after a rotation was queued but before it was sent still removes that account's notice ⚑.

### 8.3 Old sets

The device keeps listening on its previous own set until `listen_until_epoch = effective_epoch_of_new + TAG_LISTEN_EPOCHS − 1` ⚑ (`AKS_OLD_LISTEN`, 4 epochs). This is because remaining contacts that have not yet received the notice still address the old tags (bundles live up to 72 h).

- Messages arriving there from a blocked account are dropped by the blocklist check.
- When the period ends, the old set's sealed keys are deleted.
- Contacts' sets: the newest two versions are kept (for token matching across a rotation); older ones are deleted.

### 8.4 `AddressKeySet` payload: the notice to remaining contacts, and part of the accept reply

`hp-wire` type `AddressKeySet`, key-carrying object, carried as a session content type whose code M1b assigns ⚑. Fixed size 278 B (unused key slots zero). *(Replaced: the layout in use is format 3, 318 B, in M5a §7.4. The rules for the fields below still hold.)*

| Offset | Len | Field | Rules |
|---|---|---|---|
| 0 | 1 | `suite_id` | `0x01` |
| 1 | 1 | `fmt` | `0x01` |
| 2 | 8 | `aks_version` | ≥ 1 |
| 10 | 8 | `effective_epoch` | |
| 18 | 32 | `tag_key` | secret |
| 50 | 32 | `addr_key` | secret |
| 82 | 1 | `flags` | bit 0 `intro_permitted`; others zero |
| 83 | 32 | `intro_key` | secret; all zero iff `intro_permitted = 0` |
| 115 | 1 | `mbox_count` | `0..=5` |
| 116 | 160 | `mbox_keys` | `mbox_count` × 32 B, rest zero |
| 276 | 2 | padding | zero |

- The decoder returns the keys in zeroizing types.
- The notice is identical whether the rotation was caused by a block, a revocation or the intro toggle, so the blocked account learns nothing (HLD §5.6) and remaining contacts cannot tell why.
- **Receiver**: accept only a version greater than the stored newest, from a session with that account (M1b), and store it.

### 8.5 Effects of a block (`block(account_id, source, now_ms)`)

In one transaction:

1. Insert into `blocklist`.
2. Delete every session, skipped key and prekey record of that account's devices.
3. Delete its pending requests, and its contact row if any (its manifest is kept, to recognise its devices), and the join by its invite, finished or under way (§6.9). With a join under way go what it had on its way out: its request's fragments and the rows to the inviter in `outbox`, the first messages waiting in `join_queue` (M4 §15.21) and the `contact_route` to the invite's tag. The driver drops the same from memory (the request being built or re-built, rows not in the outbox yet, the router's bundles). Joining later takes a new invite.
4. Request a rotation (§8.2).

After that:

- **Incoming messages**: in the receive pipeline (M1b), after decryption and before anything is stored or shown, a message whose session peer or sender account is blocked is dropped. Sessions are deleted at block time, so this path matters only for envelopes that open with a session created later, for example a new invite.
- **Unblocking** removes the row only. Nothing of the account is known here then, so its devices' setups are refused: talking again takes a new invite (HLD §5.6).

**Acceptance (brief item 8)**:

- After a block, the blocked account's messages are dropped after decryption and before storage, checked through a store hook that counts writes.
- The rotation produces a new address key set and exactly one notice per remaining contact.
- Two blocks 10 minutes apart produce one rotation; a third block 61 minutes after the first rotation produces a second.

---

## 9. Display names

### 9.1 Normalisation (`normalize_name(raw: &[u8]) -> String`), every name, everywhere

1. Decode UTF-8 lossily: invalid sequences become U+FFFD.
2. NFKC (`unicode-normalization`).
3. Remove:
   - category Cc (controls, including TAB, CR, LF, NEL);
   - U+2028 and U+2029;
   - bidi controls U+061C, U+200E, U+200F, U+202A–U+202E, U+2066–U+2069;
   - zero-width U+200B, U+200C, U+2060, U+FEFF, U+180E;
   - U+200D except between two `Extended_Pictographic` code points (Q2).
4. Replace every remaining White_Space run by one U+0020, and trim both ends ⚑.
5. Truncate to `DISPLAY_NAME_MAX` (64) bytes at a code-point boundary, then trim again.
6. A result that is empty counts as "no name".
7. Steps 2–5 are repeated on their own output until it no longer changes, at most 8 passes (build finding). Removing a control character can bring two combining marks together in an order a second NFKC pass reorders, which the `normalize_name` fuzz target found. In practice two passes suffice.

UTS #39 skeletons do not fold case, so names that differ only in letter case (`paypal` / `PayPal`) are not labelled. This is reported as an observation, not changed.

Received names are stored normalised. The sender applies the same function before sending, so names survive a round trip unchanged. Test: normalising twice gives the same result, over a corpus of the cases above plus 10 000 random strings.

### 9.2 Skeleton

`skeleton(name) = unicode_security::skeleton(normalised name)` (UTS #39 §4), stored next to every contact name and nickname, and the own name.

### 9.3 Same-name label

For a request (and for a contact being added through any path), compare the requester's name skeleton with:

- the own name's skeleton;
- every contact's display-name skeleton;
- every contact's nickname skeleton ⚑.

If any matches, attach `SameNameAs { contact: account_id or Own }`. The UI shows "Same name as your contact … — this is a different account" (M3). Exact equality is a special case of a skeleton match.

Test: "PayPal" vs "PayPaI" (capital i for small l), Latin "a" vs Cyrillic "а", and a name differing only by a zero-width character all match; "Anna" vs "Anne" does not.

### 9.4 "Unknown · AB12"

- For a request in *Others*, the display name is hidden by default (HLD §5.3 item 7). The placeholder is `"Unknown · "` (U+00B7) followed by 4 characters.
- The 4 characters are the first 20 bits of `account_id`, in Crockford base32 (`0123456789ABCDEFGHJKMNPQRSTVWXYZ`), most significant bits first ⚑.
- The same 4 characters serve to disambiguate equal names in groups (HLD §5.3), with the colour index `account_id[3] % 16` ⚑ (M8).
- The pattern avatar is generated from `account_id` by the UI (M3).

---

## 10. Safety code (C3)

- **Fingerprint** of one account: `fp(id) = derive_key::<16>(SAFETY_CODE, id)`.
  - 6 words: the first 66 bits of `fp`, read most significant bit first as six 11-bit indices into the BIP-39 English list (`hp_crypto::public_word`).
  - 20 digits: `u128_be(fp) mod 10²⁰`, zero-padded and shown as five groups of 4.
  - The words and the digits come from the same 16 bytes.
- **Safety code of a pair**: the two fingerprints, the one of the lower `account_id` (byte-string order) first. That is **12 words or 40 digits**, the same on both sides.
- **What it covers**: both `account_id`s, and therefore both AIKs, and through the AIK-signed manifests every device of both accounts.
  - It is the same on every device and for the life of both accounts.
  - Forging it needs a second preimage on one half: about 2⁶⁶ account generations, each costing an ML-DSA key generation.
  - It does not change when devices are added. A device change appears as a manifest event, not as a new code ⚑.
- The 6-digit code of the *nearby* method (HLD §5.3) is a different, interactive mechanism and is not part of M1.
- **Golden vectors**: three ids' fingerprints, and three pair codes, each computed with both argument orders.

## 11. New labels (`hp_crypto::labels`)

| Constant | Label | Kind | Use |
|---|---|---|---|
| `STORE_DB_KEY` | `hushpeer/v1/store/db-key` | derive-key | main database key from DMK |
| `STORE_RELAY_DB_KEY` | `hushpeer/v1/store/relay-db-key` | derive-key | relay store key from DMK |
| `STORE_COLUMN_KEY` | `hushpeer/v1/store/column-key` | derive-key | sealed columns |
| `REQUEST_PUZZLE` | `hushpeer/v1/invite/puzzle` | derive-key | `c` of the work puzzle |

Domain strings that are not labels (M0 §5.4 list), added:

- `"hp-vault"`, the vault AAD prefix;
- `"Unknown · "`, a display string only.

The M1b labels of answer 2 are added by M1b.

---

## 12. Constants (`hp-wire/src/consts.rs`; new, ⚑, for HLD §17)

| Name | Value | Source |
|---|---|---|
| `SPK_GRACE` | 7 d | HLD §5.1 "previous one kept 7 more days" (named here) |
| `REUSABLE_PREKEY_GRACE` | 7 d | HLD §17 "+7 d grace" (split out of `REUSABLE_PREKEY_ROTATION`) |
| `REQUEST_KNOWN_MAX` | 1000 per link | Q6 |
| `REQUEST_INBOX_BYTES` | 25 MiB per link | HLD §5.3 item 5 "about 25 MB" |
| `ACCESS_WORD_MAX` | 32 B | §7.1 |
| `AKS_OLD_LISTEN` | 4 tag epochs (= `TAG_LISTEN_EPOCHS`) | §8.3 |
| `PREKEY_FUTURE_SKEW` | 10 min | §5.4 |
| `SETUP_MAX_LEN` | 16 KiB | §6.4 |
| `RELAY_ITEM_OVERHEAD` | 64 B | §3.3 |
| `VAULT_BLOB_MAX` | 512 B | §2.3 |
| `INVITE_MBOX_EPOCHS` | 8 | §6.3 (C6; an eleventh constant, created by the approval) |

Layout constants (sizes of §6.3, §6.4, §6.6, §8.4, §2.3) go in the "Layout" section with a sum test, as in M0. The 30-day skipped-key lifetime (HLD §6.2) is named in M1b.

---

## 13. Tests, vectors, fuzz targets, benchmarks of M1a

**Golden vectors**:

- `hp-wire`: `InviteBundle` (one per kind), `InviteBundleSealed`, `ContactRequest` (one per kind), `RequestBody` (one per kind), `AddressKeySet` (0 and 5 mailbox keys), `VaultFile`, `PassphraseVault` blob.
- `hp-identity`: root-seed derivations (the 3 BIP-39 test mnemonics → AIK public key, `account_id`, `backup_key`, recovery tag, recovery DHT public key); the seven invite derivations for two seeds; tokens and access MAC; the puzzle (`c` and one solution at `w = 3` for a fixed `core`); safety code (3 fingerprints, 3 pairs); "Unknown · XXXX" (3 ids).

**Fuzz targets** (seeded from the vectors, 10 min each in WSL):

- `invite_bundle`, `invite_bundle_sealed`, `contact_request`, `request_body`, `address_key_set`, `vault_file`, `vault_blob`;
- `normalize_name`: arbitrary bytes; checks idempotence and the 64 B bound;
- `accept_manifest`: arbitrary bytes into §5.2/§5.3 with a fixed stored manifest.

**Unit and property tests**: the acceptance items 4–9 of the brief that fall in M1a, as listed in each section above.

- In addition: the migration runner refuses `TooNew`.
- Sealed-column AAD swap fails.
- Wrong vault passphrase gives `AuthFailed`.
- Wrong `db_key` gives `WrongKey`.
- Plaintext-marker scan of all files for message text, display name and key bytes (brief item 9).

**Benchmarks** added to `hp-bench`, desktop and phone core 7 (lower is better):

- Argon2id `RequestWork` evaluation (one `verify`).
- `mint` at `w = 5`: mean over 20 runs, reported against HLD's "about 3 s".
- `PassphraseVault` unwrap.
- Open of the main database (vault unwrap excluded).
- One sealed-column write and read.
- The relay `put` with eviction.

---

## 14. Not in M1a or M1

- Account-state backup blob (a later milestone distributes it).
- Trusted-contact recovery (M12).
- Device linking and state transfer (M5).
- Caching of bundles on anchors, mailboxes and the DHT, and holding reservations (M4).
- Hardware vaults (platform milestones).
- Attachments (M6/M7).
- Groups (M8).
