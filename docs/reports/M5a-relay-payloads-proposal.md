# M5a: the router without the payloads, which are read from `relay.db` when they are sent

**A proposal for orch. Nothing of it is built, and nothing here is decided.** Cloud helper, 2026-12-26, on `main` at `2bcf9f7`. It answers 8028580938, point 2 (issue #1): "the router keeps only what it decides by (id, tags, expiry, postage, copies), and the payload is read from `relay.db` when it's sent […] what `decide` needs, and how a payload that can't be read is treated". Line numbers are those of `2bcf9f7`.

## In short

1. **It can be done, and `decide` needs no payload.** Four things outside `decide` do: sending, giving a bundle to the session, the mailbox's check of the cover, and the hash that finds the same content under another header.
2. **It does not lift the lower cap by itself.** A mailbox bundle takes about **1,510 bytes** in memory today, not 480, and its payload is 416 of them. Without payloads a full 4 GiB would still take 8.6 GB. The indexes have to shrink as well; then the present caps (1 GiB and 256 MiB) take 0.8 and 0.2 GB instead of 3.0 and 0.75 GB. The HLD's 4 GiB would still take about 3.2 GB: for that the headers of the mailbox bundles have to leave memory too (step 6, open).
3. **The present caps already take more than they were meant to:** 1 GiB of stored bundles is about 3.0 GB of memory on a desktop, 256 MiB about 0.75 GB on a phone (calculated from the measured bytes for each bundle).
4. **A read happens inside the pull, before the bundle's first change, and before the relay transaction.** One that can't be read has then changed nothing.

## What reads what

`Held` is in `store.rs` 90–130. "Header" is what stays in memory: priority, kind, hops, copies, expiry, id, postage nonce and the five tags (72 bytes on the wire).

### `decide` and the plan: no payload

| Where (`router.rs`) | What of the bundle it reads |
|---|---|
| `decide_why` 3214–3389 | the id (3217, 3224, 3241, 3286, 3361); `tags[4]`, the commitment (3227); `tags[0..4]` (3243, 3254, 3303, 3356, 3365); `hops_left` (3343); of `Held`: `stored_expiry_min`, `from`, `handed_on` (`acts_own`), `eligible_at_ms`, `unsent`, `store`, `had`, `copies`, `via_gateway` |
| `dp_applies` 1561, `duty_targets` | `tags[0..4]`, `handed` |
| `focus` 3391, `focus_info` 3419 | `copies`, `tags[0..4]` |
| `build_plan` 3468, `order` 3956, `place_own` 3944 | `priority`, `store`, `postage_bits`, `expiry`, `tags[0]` |
| `pull` 3541 (what is next, tokens, `GatewayIds`) | `store`, and `decide` |
| `mine_of` 1427, `mailbox_owners_of` 1434, `under_held_key` 888, `anchor_kind` 1579, `hold_clients` 1594 | `tags[0..4]` |
| `queue_summary` 2294, `own_unlinked_tags` 1115, `verify_ack` 2765, `tick` 2082–2104, `first_given` 3780 | `kind`, `arrival_seq`, `tags[0]`, `expiry`, `stored_expiry_min` |
| `Input::Stamp` 1841 | `kind`, the id; writes the postage nonce, which is in the header |
| `store.rs`: `rank` 81, `key` 133, `commit` 136, `ends` 149, `place` 163 | `kind`, `priority`, `postage_bits`, `stored_expiry_min`, `arrival_seq`, `copies`, `had`, `tags[4]`, `expiry` |

So the list in the ruling (id, tags, expiry, postage, copies) needs these too: `priority`, `kind`, `hops_left`, and what `Held` has beside the bundle.

### What needs the payload

| Where | What for | When | Proposed |
|---|---|---|---|
| `router.rs` 3699 `send_bundle` | the frame | at a pull | **read** |
| 3725 `Handed.whole`, 2894–2909 `restore_handed` | the sender's entry as it was before L or F took its copies | when the link ends | header only; the row is still there (M5a: the bundle stays) |
| 3684 the cloaked copy, 3796–3814 `release_cloaked` | an own-tag bundle handed to this device's anchor also goes to the session | at a pull; also when the anchor gives it back (3106) | the bytes just read; those that came, in hand |
| 926–938 `hand_to_session` (from 921 and `GiveAgain` 1945) | a carried bundle that is now for this device | new tags; room in the session | **read** |
| 942–952 `no_room` | the session tries again what it had no room for | after a commit with new room; since `3cb61d8` in rounds, until a round finds nothing | returns ids and tags; the engine reads each once for all the rounds |
| 3142–3151 `receive_bundle` | to the session | at the arrival | in hand |
| 1440–1459 `cover_fits` at the arrival (1464, 1474) | whether the cover fits the owner's tag | at the arrival | in hand |
| the same from `check_again` 1485, `take_newly_theirs` 970–1010 | what could not be checked before; a tag that is valid from today | new duties or keys, a new day | **read**, for the unchecked and the newly matching ones only |
| `store.rs` 140–147 `content()`, used at 351, 416, 639 | the same payload under a new header (§5.4) | each time a mailbox bundle is put, taken or changed | hashed once at the arrival, and the 16 bytes kept |
| 1199–1230 `persist_changes` | the row, also when only the copies or the time changed (1216) | at each relay transaction | the payload only for a new row (below) |
| 1306–1364 `restore` | the start | once | row by row, header kept |
| 3821–3889 `oracle_round` | `hp-sim` only | | from the simulator's own map |

`parked` (562) and `pending_session` (463) hold whole bundles that are in no row yet. They stay as they are: both are small and end within the step or the next commit.

## Memory for each bundle

**Measured** with a counting allocator (glibc's rounding), 200,000 bundles put in one by one, release, x86-64; a throwaway test, not committed.

| Bytes for each bundle | Relay copy | Mailbox bundle |
|---|---:|---:|
| the payload (408, on the heap) | 416 | 416 |
| `Held` without it (240) and its place in the map | 381 | 381 |
| commitment → ids (`by_commit`) | 243 | 243 |
| content → ids (`by_content`) | 0 | 250 |
| eviction order and the rest | 85 | 100 |
| **`Stores` together** | **1,125** | **1,390** |
| `persisted` and `persisted_before`, 60 each | 120 | 120 |
| **together** | **1,245** | **1,510** |

A bundle counts as 544 bytes for the quotas, so 1 GiB is 1,973,790 bundles.

| Mailbox bundles at | Today | Payload out | And smaller indexes |
|---|---:|---:|---:|
| bytes for each | 1,510 | 1,094 | about 400 |
| 256 MiB (a phone now) | 0.75 GB | 0.54 GB | 0.20 GB |
| 1 GiB (a desktop now; the HLD's for a phone) | 2.98 GB | 2.16 GB | 0.79 GB |
| 4 GiB (the HLD's for a desktop) | 11.9 GB | 8.6 GB | 3.2 GB |

These are the bytes for each bundle times the count, not runs at that size. **Smaller indexes** means: `by_commit` and `by_content` as flat sets of pairs (measured 26 and 35 bytes instead of 243 and 250: today each id has a set of its own); a mark in `Held` and a list of what changed instead of the two `persisted` maps (−120); and `Held` in 144 instead of 240 bytes, with the empty sets `handed` and `had` beside it (−141, measured with a stand-in of that size).

## Speed

**Measured** on a shared 4-core Linux machine under load (load average 8 to 11), `relay.db` through SQLCipher with the product's settings (2 MiB page cache, `synchronous = NORMAL`), 487-byte rows, random reads. The file was in the system's cache, so a cold disk is slower. A phone was not measured.

| Rows | File | One read: median | mean | 95 % | 99 % | longest |
|---:|---:|---:|---:|---:|---:|---:|
| 20,000 | 11 MiB | 13 µs | 15 µs | 22 µs | 40 µs | 0.09 ms |
| 200,000 | 124 MiB | 31 µs | 62 µs | 130 µs | 0.26 ms | 5.5 ms |
| 1,000,000 | 620 MiB | 78 µs | 158 µs | 137 µs | 1.4 ms | 167 ms |

- **A pull** takes 64 frames of two bundles at most (`engine.rs` 5935): 128 reads, about 10 to 20 ms with a million rows. To a stranger it is far less: the token bucket allows 64 at once and 8 a second. An own device's link keeps that bucket too (`SetBucketed`, 4595). Only a contact's bound link, such as that of a mailbox's owner, gets full pulls.
- Checking the id of what was read (one BLAKE3 over 454 bytes) takes about 0.5 µs.
- **Less work than today:** a bundle whose copies or time changed is deleted and inserted again, whole. It would be an update of the row's first bytes.
- **What costs more already, and grows with what is held:** `persist_pending` (1252) and `to_persist` (1268) go through every held bundle, and the engine asks at every step, also an idle one (`store_and_flush`, `engine.rs` 2696). Measured with nothing to write: 6 ms at 20,000 bundles, 49 ms at 200,000, 85 ms at 380,000 (a full 200 MiB relay store); `persist_changes` 207 ms at 380,000. At 1 GiB that would be about half a second for each step. So the list of what changed (above) is needed for speed too, and is worth building even if nothing else here is.

## Where the read happens

Today: main commit → inputs to the router → `pull_links` (the router decides, changes its state and makes the frames) → `persist_relay`, one transaction on `relay.db` → `flush_frames` (`engine.rs` 2720, 5930, 4211, 5941).

**Proposed: in `send_bundle`, after `decide` has said yes and before the first change** (`router.rs` 3676, `unseen.remove`; then `first_given`, `sent_since`, the copies). In case G the first change comes sooner: `pull` tells the gateway the id (`announced`, `GatewayIds`, 3620–3633) before `send_bundle`. So there the read goes before that, and `send_bundle` gets the bytes. Otherwise the gateway would be told of a bundle that never comes. The router gets a reader with the step, a small trait of `hp-route` with one method, "the 408 bytes of this id, or why not"; the engine's reads `relay.db`, the simulator's and the tests' a map. The router stays without files and deterministic: the same inputs and the same answers give the same outputs.

- **Not after the relay transaction:** the same transaction deletes the row of a bundle whose last copy went by D (3738, 3763).
- **Not from the frame's end** (a frame with a gap that the engine fills): the copies would be gone and the mark set before anybody knew that there is nothing to send. It would need an undo of every effect.
- **Not as a question and an answer** (an output "I need these", an input with the bytes): the state can change between the two, and each pull would take two rounds.
- **The order "store, then send" does not change.** The frame holds the bytes, and waits for the relay transaction as today. If that fails, the frames wait (`relay_behind`) and nothing is read again.
- **A bundle not written yet** keeps its payload in memory until the transaction with its row has succeeded: one that came in this step, or while `relay.db` refuses writes. So does one that the store's backstop refused; for that `RelayStore::apply` must say which ones it refused, not only how many (`relay.rs` 210).
- **What is sent** is the header from memory with 408 bytes from the row. The row's own header may have older copies, hops or nonce; only its payload is used. The id covers the unchanging part of the header with the payload (`hp-wire` `bundle.rs` 284), so the check is: the id made from the header in memory and these bytes must be this id.

**The rows.** Two new operations in the same transaction: *change* (copies and time of a row, without its payload) and *copy* (a relay's bundle that becomes an owner's, or one that a second owner's bucket takes, 994–1010). The table stays as it is.

**The own bundles** are not in `relay.db` but in the outbox (`main.db`); `relay.db` has only what was given of them. *Proposed: their payloads stay in memory,* 50 MiB at most (`OWN_STORE_MAX`) and few in practice. The difference must not show who wrote a bundle: see "Privacy".

**The start.** Today all rows are read into one list and then given to the router (`engine.rs` 1189–1202), so for a moment everything is in memory twice. Proposed: row by row, and the router keeps the header and the content hash. One thing is needed for it: every restored mailbox bundle counts as unchecked until the duties are set, and is then checked (1355, 873). That would read every payload a second time. So the row says whether the cover was checked for this owner (one bit beside `from_internet`), and only the others are read.

## A payload that can't be read

| What | How it shows | What happens to the bundle | And else |
|---|---|---|---|
| **Missing** | no row in any bucket that should have it | it goes from the router, as one that was evicted; it is in no summary any more, and not among the released ones, so a neighbour may give it again | the next bundle takes its place in the pull; a count in the trace, without ids |
| **Corrupt** | a row of another length or version, or the id doesn't fit | the same, and the row is deleted; another owner's row of the same id is tried first | the bytes are never sent: the peer would refuse them, and they would be a mark of this device |
| **Database locked** (`SQLITE_BUSY`, `SQLITE_LOCKED`) | an error, not an answer | nothing: no copy, no mark, its place in the queue stays | **the pull ends here for every bundle, the own ones too**; again at the next tick |
| **The file can't be read** (I/O error, `SQLITE_CORRUPT`, `NOTADB`) | an error | nothing, as above | as above, and the user is told once, as for a relay commit that fails |

- **"Not now" and "never" must not be mixed up.** A lock says nothing about the bundle. If it counted as missing, one busy moment would empty a mailbox.
- **Why the own ones stop too:** if only the stored bundles waited, a neighbour would get just what this device wrote. Today a relay commit that fails stops everything as well.
- `relay.db` has one connection, on the engine's thread, so a lock should not happen in practice. Its `busy_timeout` is 5 s (`db.rs` 85), which would stop the engine for as long. A read in a pull should wait 50 ms at most.
- For an owner a missing row is a lost message at this mailbox. Its other mailboxes and the sender's outbox still have it, and it is no worse than a row lost today, which shows at the next start.

## The cover (M1b §6.7)

The payload is 408 bytes under a cover made from a tag, and it is stored as it came. A relay can't take the cover off and must not change it, so for sending nothing changes: the same 408 bytes, under the id. What does change is the mailbox:

- before the cover the header alone said which bucket a bundle goes to. Now the payload is needed for it, though only when it comes, and later for those that couldn't be checked: 1 MiB for each owner at most (`MAILBOX_UNCHECKED_QUOTA`, 1,927 bundles, 0.1 to 0.3 s to read at the speeds above), and those that a new day's tag makes an owner's;
- `uncover` authenticates the payload, but only with the owner's keys. It is no replacement for the check of the id, which every device can make.

## Privacy

- **At rest** nothing changes: the payloads are in `relay.db` today, and they are under a cover and sealed for somebody else.
- **In time:** an own bundle, or one that has just come, needs no read; a stored one does. All frames of a step leave together after the relay transaction, and a read is about 0.1 ms, so a neighbour sees at most the sum. *For orch:* if that is not enough, a pull can read a row for each own bundle too and throw it away.
- **A bundle that goes because it can't be read** looks like an eviction, which every relay has. An own one never goes that way.

## Tests it would need

1. `hp-route`: every existing test and golden trace with the reader gives the same frames, byte for byte, as with the payloads in memory (both kept side by side until step 4 is through).
2. For each case (D, Dm, D′, L, F, G, R): missing, corrupt and "not now". The first two: the bundle is gone, no mark or copy of another changed, the next one goes. "Not now": the whole state is as before the pull, and the next pull sends the same.
3. "Not now" with own and carried bundles waiting: nothing goes, of either kind.
4. A link that ends after L or F gives its one copy back, and it can be sent (`restore_handed` without a payload).
5. A bundle that came, was decided and sent in one step; one while `relay.db` refuses writes (`fail_writes_for_test`), then after it accepts them again; one that the backstop refused.
6. The same bundle in two owners' buckets, with one row damaged.
7. `hp-store`: *change* and *copy* keep the invariant of the quotas (`check_invariant`), and do nothing for a missing row.
8. `hp-node`, crash points: before, in and after the relay transaction, an author and a relay come back alike (`an_author_that_stops_at_any_step_comes_back_as_a_relay_does`, with rows changed in place).
9. The start with a full bucket: the peak of memory, and no second read of what was checked. New keys of an owner: only the unchecked ones are read.
10. Memory and time at 256 MiB and 1 GiB with real rows, on a phone too: bytes for each bundle, a pull of 128, an idle step.
11. `hp-sim`: the delivery numbers of the M2 and M5a runs do not move.

## Steps

Each is a branch of its own that can go to `main` alone.

1. **A list of what changed** instead of comparing all rows at each step, and one `persisted` mark for each bundle. No format changes. It takes away the half second for each step at 1 GiB, and 120 bytes for each bundle.
2. **Flat indexes** (`by_commit`, `by_content`), the content hash kept, `Held` smaller. With 1, a mailbox bundle takes about 820 bytes instead of 1,510, still with its payload.
3. **`relay.db`:** *change* and *copy*, the refused ids, the bit for the checked cover, reading row by row at the start.
4. **The reader:** the payload leaves `Held` once its row is written; the rules for what can't be read.
5. **The measurements** of test 10; then orch decides about the caps in `duty.rs` (119–129). By the table above the present ones would then be what they were meant to be, and a phone's 1 GiB would take 0.8 GB, which is too much.
6. *Open, a proposal of its own if the HLD's caps are wanted:* the headers of the mailbox bundles in `relay.db` too, and in memory only those of owners with a device on a link. `decide` gives a mailbox's bundle to its owner's devices only, but the summary, the commitments of acks and the eviction order need an answer from the store for the others.

Steps 1 and 2 bring more than the payload does, and change nothing in the order of storing and sending. So I would build them first, whatever is decided about the rest.

## Questions for orch

1. Are steps 1 and 2 to be built first, on their own?
2. The own bundles' payloads: kept in memory (proposed), or read from the outbox?
3. A lock or a file that can't be read stops the whole pull, own bundles too (proposed). For how long, before the user is told?
4. Until then: should the caps go down, since 1 GiB of bundles takes about 3 GB of memory, and 256 MiB on a phone about 0.75 GB?
