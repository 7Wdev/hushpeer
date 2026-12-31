# Numbers on the wire and in the stores: who has which

*orch, 2026-12-30, from the code of `orch/train-5` 35f5cce8. M5c (blocking) and M5b (groups) are built at the same time, and both need new ones.*

**How to use it.** Take the next free number of your own range, write it here in the same commit, and don't reuse one that was dropped. The code is right where the two differ. Whoever needs more than their range says so on issue #1 first.

| What | Where | Taken | Train 5 | M5c | M5b |
|---|---|---|---|---|---|
| **Content types,** the user's (below 0x10: they go before control objects, M1b §6.7) | `hp-wire` `session.rs` `ctype` | 0x01 to 0x0B | – | 0x0C | 0x0D to 0x0F |
| **Content types,** control objects | the same | 0x10 to 0x1E | – | 0x1F to 0x27 | 0x28 to 0x2F |
| **Sync ops** | `sync.rs` `sync_kind` | 1 to 22 | – | 23 to 39 | 40 to 59 |
| **Net messages** (`CHANNEL_NET`) | `net.rs` `msg_type` | 0x01 to 0x15 | 0x16 to 0x1B ("take it there", circuits) | 0x1C to 0x1F | 0x20 to 0x27 |
| **Register flags** | `net.rs` | bits 0 and 1 | bit 2 (*held*) | – | – |
| **Envelope types** | `session.rs` `ETYPE_*` | 0x11 to 0x16 | – | – | 0x17 (sender keys) |
| **Device message types** | `session.rs` `dtype` | 0x01 to 0x05 | – | – | 0x06 (group message) |
| **Backup sections** | `backup.rs` | 1 to 9 | – | 11 to 15 | 10, 16 to 19 |
| **Device link, state records** | `devlink.rs` | 1 to 23, 0xFF | – | 24 to 31 | 32 to 47 |
| **Device link, history records** | `devlink.rs` | 1 to 5 | – | – | 6 to 9 |
| **Cover kinds** (M1b §6.7) | `hp-crypto` `cover.rs` `CoverKind` | 1 to 5 | – | 8, 9 | 6, 7 |
| **Associated data, second byte** (objects sealed under the suite) | `beacon.rs` `*_AD_TYPE` | 0x10, 0x11 | – | 0x13 to 0x15 | 0x12 |
| **Link channels** | `net.rs`, `devlink.rs`, `reintro.rs`, `pair.rs` | 0x02 to 0x05 | – | – | 0x06 |

**What M5b's piece 1 has taken** (`hp-wire` `group*.rs`; not yet in the enums): content types 0x0D and 0x28 to 0x2F (0x0E is kept for M5b-2), sync ops 40 to 46, envelope 0x17, device message 0x06, backup section 10, state records 32 to 38, history record 6, associated data 0x12, link channel 0x06. Also `ver` 0x03 of a notice in a fragment `0x16`, beside `ReintroNotice`'s 0x02 (`group.rs` `DOOR_NOTICE_VERSION`).

**And its piece 6:** cover kinds 6 (a member's device) and 7 (the door), both in `CoverKind`.

**Versions.** Each milestone raises what it changes, once. Whoever comes to `main` second moves up by one.

| | Now | Train 5 | M5c | M5b |
|---|---|---|---|---|
| `NET_VERSION` | 2 on `main` | **3** | 4 | 5 |
| `SYNC_VERSION` | 2 | – | 3 | 4 |
| `DEVLINK_VERSION` | 2 | – | 3 | 4 |
| `BACKUP_V2_VERSION` | 2 | – | 3 | 4 |
| Main store, migration | 8 | – | 9 | 10 |
| Relay store, migration | 2 | – | 3, if needed | 4, if needed |

- **A new content type needs its rule beside it:** may it create a session, does it go to one device or to all, is it kept when it comes too early? The places are in M1b §9.2.
- **Labels** (`hp-crypto` `labels.rs`) have no numbers, but each string is there once. A test in that file finds doubles.
- **Every new number gets** a golden vector, a round trip, a fuzz target and, for our reference, its line in the spec's layout.
