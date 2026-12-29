# Questions from the reference implementation (M1-R)

Raised 2026-11-29 by the reference session while implementing `docs/spec/M1b-session.md` (approved, with the post-approval build corrections to §5.3, §6.3, §7.1 and §13.3).

**Answered** by `docs/spec/M1-review.md` (D3, D4), 2026-11-29. The answers are applied in `reference/session/`.

**None of these blocked the work.** Each one is a place where the spec allows more than one reading that would change a transcript byte, or might. The reference took the reading given under "Reference does", and lists the transcripts that would change under another reading. Per the brief, each one is a spec defect: the orchestrator should pick a reading and write it into the spec, and the side that differs is corrected. The reference has **not** read the Rust code or the Rust transcripts. It does not know which questions actually cause mismatches.

## Q-R1. Records written for a failed decryption

§13.5 gives the record order for "Decrypting a ratchet message" (`rk_ec`, `ec_mk`, `pq_mk`, `mk`, `hk`, …, `RECV`). §5.8 step 8 discards the copy on any failure. It does not say whether the `KEY` records computed before the failure (for example `hk`, `ec_mk`, `pq_mk`, `mk` before a body AEAD failure, or `rk_ec` of a first half) are written.

- **Reference does:** writes `KEY` records only for a decryption that succeeds. A failure writes only `RECV <ref> undecryptable`.
- **Affects:** `skip_limit` (line delivering ref 2009), `skipped_expiry` (line delivering ref 8).

## Q-R2. Which post-quantum receive chains are "unsealed" (§5.9 expiry and `PQ_UNSEALED_CHAINS_MAX`)

§5.9: "Unsealed post-quantum receive chains (R3) whose `last_used_ms` is older than 30 d are deleted. A session keeps at most `PQ_UNSEALED_CHAINS_MAX` (8) unsealed receive chains, oldest deleted first." Taken literally, the chain at `receiving_epoch` is also not sealed. Deleting it would make every later message of that epoch undecryptable.

- **Reference does:**
  - An "unsealed chain" is one with epoch `< receiving_epoch` whose `recv` is still set: R3's intermediate chains. The current receiving chain, and chains of epochs above `receiving_epoch` (created by a Braid key but not yet received in), are never deleted by these rules.
  - `last_used_ms` of a new chain starts at the time the chain is created (§5.6 only sets it on use).
  - "Oldest" for the cap means lowest epoch.
  - The cap is enforced right after `receiving_epoch` advances in `ReceiveKey`.
- **Affects:** `skipped_expiry` under the literal reading. After the 31-day tick, B1's epoch-0 receive chain, last used on day 0, would be deleted, and every later A1 message would be `undecryptable`. No script exercises the cap.

## Q-R3. How `seen_envelope` entries expire

§6.3: "Entries are kept 30 days." It does not say whether they are purged by `tick`, checked lazily on lookup, or whether the boundary is `>` or `≥`.

- **Reference does:** `tick` deletes entries with `now − arrived > 30 d`. There is no lazy check.
- **Affects:** `skipped_expiry`. On day 31 A1 re-sends the 7 setup fragments, byte-identical to refs 0–6. If they are still in `seen_envelope`, each is `RECV dup`. The reference purged them at the tick, so they are `held` ×6, then `dup` (Q-R5).

The same question applies to the 72 h limits on fragments, held envelopes and held chunks: the reference purges them in `tick` only.

## Q-R4. Are a reassembled object's fragments kept?

§6.4 does not say what happens to the fragments once the object is complete.

- **Reference does:** deletes the pending object when it completes, whatever the result. A later identical fragment starts a new object.
- **Affects:** `skipped_expiry`, the re-sent setup on day 31.

## Q-R5. Where the `seen_setup` check sits, and what it writes

§3.6: "A setup whose `setup_id` is in `seen_setup` is ignored (result `dup`)." §3.4 lists steps 1–8 but does not place this check.

- **Reference does:**
  - The check comes right after decoding, before the prekey lookup and any decapsulation.
  - A replayed setup therefore writes no `KEY` records, only `RECV <last fragment ref> dup`.
  - The last fragment is then not added to `seen_envelope`, because a `dup` setup was not consumed.
- **Affects:** `skipped_expiry`, the line delivering ref 17.

## Q-R6. The `ck` checkpoint: sender only?

§13.3 lists "per pointer: `ck`". §13.5 places `ck` only for the sender ("Pointer (sender): `ck` comes before the chunk envelopes' `EMIT`s"). The receiver's record order has no place for it.

- **Reference does:** writes `ck` at the sender only.
- **Affects:** `pointer_content`.

## Q-R7. The value and name of `pq_epoch_<e>`

- **Reference does:**
  - `<e>` is the epoch in decimal.
  - The value is the Braid's output key after `KDF_OK` (the `key` given to "New epoch key", §5.6), not the SPQR root key after `KDF_SCKA_RK`.
- **Affects:** every transcript.

## Q-R8. "Oldest stored" skipped keys when the per-session cap is hit

§5.9: when a skip would exceed `SKIPPED_PER_SESSION_MAX` (4000), "the oldest stored keys of that session are deleted first". Keys stored by one message share a `stored_ms`.

- **Reference does:**
  - Ties are broken by storage order: within one message, classical keys before post-quantum ones (§5.8 step 4 order), each in ascending `n`.
  - The oldest key is evicted each time a new one would be the 4001st.
- **Affects:** `skip_limit` internally. At ref 2009, classical keys `n = 1, 2` are evicted. No later delivery uses them, so no transcript byte changes. A script that delivers ref 7 last would show it.

## Q-R9. `ORDER` record size

`ORDER` lists the whole conversation after every line that changes it, so transcripts grow with the square of the conversation's length. The reference's 20 transcripts are **106 MiB**; `skip_limit.hpt` alone is 35 MiB. This is not a correctness question. It is noted because the transcripts are meant to be checked in as golden vectors. A possible change: write only the position of each new id, or a hash of the order.

## Q-R10. Smaller points, no script affected

These are recorded so that the spec can close them.

1. **Held envelope that opens under the new session but fails.** §6.5 retries held envelopes against a newly established session. If one opens the header and then fails, the reference removes it from the held list and writes nothing.
2. **Own-device rule for a Setup device message with no content.** §7.4's own-device rule (`self_sync` must be 1) applies to Inline and Pointer messages. `F` of a setup between two own devices has `flags = 0`, and the reference does not check it. What is a non-empty Setup body sent to an own device: does it need `self_sync`?
3. **Where `NOSESSION` goes.** It is written in recipient order inside the per-recipient loop, after any chunk `EMIT`s. No script produces a `NOSESSION` record.
4. **The own-account check and the ACVP files.** The brief allows reading the ACVP files in `crates/hp-crypto/tests/vectors/`, but the owner's instruction for this session was "never read anything under `crates/`". The reference fetched the same NIST ACVP-Server files directly (`reference/session/vectors/`, source SHA-256 recorded) instead.
5. **ReceiveKey replay in the current post-quantum chain.** When `pq_n ≤ chains[r_e].recv.N` and the key is not in `MKSKIPPED_PQ`, §5.6's pseudo-code (`N += 1`, then `KDF_SCKA_CK(CK, pq_n)`) yields a wrong key, and the body AEAD then fails. The reference follows the pseudo-code literally. Any other handling also ends in failure with the copy discarded, so no record differs (given Q-R1).
6. **Conversation order of `ORDER` records within one device.** The reference writes them in ascending order of the conversation's peer account bytes. Every script has one conversation per device.

---

# M5a device link (raised 2026-12-16 by the reference session)

These are readings of `docs/spec/M5a-devices-mailboxes.md` §2 and §7.2–§7.3 that the Python reference (`reference/session/devlink*.py`) had to choose. Each one changes bytes in `reference/vectors/m5a-devlink.kat`, or the behaviour, if Rust reads it differently. The first two are gaps in the spec rather than readings.

**Ruled by orch on 2026-12-16, and applied to the reference and the vectors** (the spec text is the Cloud helper's delta; see the M5a spec once it is merged):

- **Q-M5a-27:** the reading stands. E answers `ResumeHello` while it holds a resume entry.
- **Q-M5a-6:** new inner `HistoryEnd` (`0x0B`, `count (8)`).
  - It is E's last message of every link; `count` is 0 without history.
  - `count` is the position of the last record in E's order, so a re-sent record counts once.
  - N answers with the final `HistoryAck { upto = count }`, then wipes `resume_secret`. E is done on that ack.
  - A wrong `count` → BadRecord.
- **Q-M5a-14:** replaced. E keeps the resume entry until the final ack, with or without history.
  - N renames its directory only on `HistoryRecords`, `HistoryEnd` or `ResumeOffer`.
  - A sealed `Abort`, or `HISTORY_RESUME` passing unconfirmed, deletes it.
  - Any other sealed message after `Stored` → BadRecord (fail closed).
- **New rule:** a valid `ResumeHello` ends any old session at once, even while its link is up.
- **Q-M5a-9:** BadMac for a wrong counter or a sealed message that does not open; BadRecord for anything malformed, unknown or out of order; BadCommit for the wrong `pk_E`.
- **Q-M5a-11:** N sends `added_at = 0`, and E refuses anything else with BadRecord.
- **Q-M5a-8:** the draw order is free, and the unused code nonce is removed.
- **Versions:** `DEVLINK_VERSION` = `0x02` in every message body, in the sealed AD, in `th_3'` and in every record. `LinkCode` stays `0x01`.
- **Confirmed as read:** Q-M5a-1, -2, -3, -4 (-4b: a receiver accepts any cut of the padding), -5, -7, -10, -12, -13, -16, -17 and -18.
- **After publishing (orch, 2026-12-16):** E decides on `Stored`: it publishes or aborts, never both, and never undoes a publish.
  - If a bad message arrives after publishing, E still sends `Abort` (BadRecord/BadMac) and drops the resume entry at once (resume is for drops, not bad messages).
  - E offers to remove N only if no `HistoryAck` (or normal-session message) came from N by the end of `HISTORY_RESUME`. The same rule now applies when a drop's window runs out.
  - N's own `Abort` stays. Before renaming it deletes its directory; after renaming it stays linked and reports "history copy incomplete".

## Q-M5a-28. How `HISTORY_AHEAD_MAX` is counted (a reading)

§2.5: "E sends ahead at most 4 MiB past the last acknowledged record". The reference needed this so that an `Abort` can reach N in the middle of a copy.

- **Reference does:** "past" counts the record encodings (`kind ‖ ver ‖ len ‖ body`) after the last acknowledged record. E sends a `HistoryRecords` message only if all of its records fit inside the window, and packs as in Q-M5a-5, from the resume point.
- `HistoryEnd` is not counted, and is sent as soon as the last record is.
- This changes no bytes in the vectors, only the interleaving of the two directions. It shows only in histories over 4 MiB: the `post_publish_*` scenarios.

## Q-M5a-29. When the 2 MiB acknowledgement fires (a reading)

Orch ruled on 2026-12-16 (from the Stand-in's deadlock find): N commits and sends `HistoryAck` at `HISTORY_TXN_RECORDS` records, or at `HISTORY_AHEAD_MAX/2` (2 MiB) of record encodings past the last ack, whichever comes first.

- **Reference does:** N counts record encodings (`kind ‖ ver ‖ len ‖ body`) record by record, and acknowledges right after the record that brings the count to 2 MiB or more (`>=`). The count restarts at 0 after every ack and after a link drop.
- Scenario `history_large_messages` (201 records of about 60 KB): the acks fall at 36, 71, 106, 141 and 176, then the final 201.

## Q-M5a-30. SyncLww `undoes`: what the reference checks (a reading)

Orch passed on the layout on 2026-12-17 (the Cloud helper, issue #1, 05:32Z; not on main yet): `undoes (24)` = `counter (8, BE) ‖ device_id (16)`, appended after `tombstone_until_ms`. Kind 6 carries a valid id; every other kind carries zeros. `DEVLINK_VERSION` stays `0x02`.

- **Reference does:** `parse_sync_lww` refuses each of these with `BadRecord`:
  - a zero `undoes` on kind 6, or a non-zero one (even one byte) on any other kind;
  - on kind 6, an `undoes` counter of 0 or `≥ SYNC_COUNTER_MAX`, or a zero `undoes` device;
  - a row counter outside `1..SYNC_COUNTER_MAX`, a zero `device_id`, `key_len` outside `1..=32`, or a length that is not exactly the rest (so the old 35–66 B layout is refused).
- N checks every `SyncLww` record as it arrives in the state stream. Other record bodies stay unchecked (synthetic, `hp-identity`'s).
- **The reading:** §7.3 says "the parser checks the kind" without a range for the op kind inside `SyncLww`. The reference takes 1..=20 (the op kinds). It does not check `key_len` against each kind's key size, and it sets no rule on `tombstone_until_ms`.
- The new size of row 18 is 59–90 B; §7.3 should replace "35–66".

## Q-M5a-31. A `ContactPrekey` key does not fit `SyncLww` (a gap)

§4.2 keys `ContactPrekey` (kind 2) by `account_id, device_id`, which is 48 B (`reference/session/sync_wire.py` uses 48). §7.3 row 18 limits `key_len` to `1..=32`. So a kind 2 `sync_lww` row cannot be sent in a link transfer.

- **Reference does:** follows §7.3 (refuses `key_len` 33 and above) and puts no kind 2 row in the vectors.
- **The spec needs to say** either `key_len 1..=48` (row 18 then 59–106 B) or a kind 2 key of at most 32 B. This changes the sync vectors only if the kind 2 key changes.

## Q-M5a-32. SyncLww grows to 68–123 B, and SyncGone (row 22) is new (orch, 2026-12-18)

The §7.3 bytes passed on by orch:
- **Row 18** is `… ‖ undoes (24) ‖ blocked_ms (8) ‖ source (1)`, with `key_len` 1..=56 (Q-S17; this replaces the 48 of Q-M5a-31).
  - A kind 5 row carries its own `blocked_ms` and a `source` of 1–3.
  - Every other kind carries zeros.
- **Row 22 `SyncGone`** is 33 B: `kind (1: 4, 5, 6, 11) ‖ key_hash (8) ‖ counter (8, 1..SYNC_COUNTER_MAX−1) ‖ device_id (16, not zero)`. The rows come right after the `SyncLww` rows, sorted by kind, key_hash, counter, then device_id.
- **Reference does:** `parse_sync_lww`, `parse_sync_gone` and `StateOrder` refuse every break with `BadRecord`.
  - Any `blocked_ms` is accepted on kind 5, 0 included; the rule names only `source`.
- **Vectors:** the synthetic state carries five sync records:
  - a ContactPrekey row (48 B key);
  - a Block row and the Unblock that names it (56 B keys);
  - two SyncGone rows (kinds 4 and 6).
  
  The named vectors `devrec_sync_lww_prekey`, `devrec_sync_lww_block`, `devrec_sync_lww_unblock` and `devrec_sync_gone` are at the end of the .kat.
- **The reading,** where "right after, sorted" leaves room:
  - the order is strict, so a repeated SyncGone row is malformed;
  - the SyncGone rows form one unbroken run, which starts at the record after the last SyncLww row when there are SyncLww rows;
  - no SyncLww or SyncGone row may follow the run;
  - with no SyncLww rows, the run may stand anywhere in the stream.
- The 33 B body is laid out in sort order, big-endian, so byte order is the sort order.
- **Cross vectors** (orch, 2026-12-18) are built from the Rust side's inputs, with `pat(seed, n)`: byte i = `rotl8(((i·31) + seed) mod 256, 3) XOR (i >> 8)`. Bodies are compared; the framing stays `ver 0x02`, since the Rust golden files' `0x01` is being raised as a test-file mistake.
  - All four match byte for byte: `devrec_sync_lww_block`, `devrec_sync_lww_unblock`, `devrec_sync_gone` and `devrec_sync_lww_prekey` (115 B).

## Q-M5a-33. `LinkedBy`, state kind 23 (orch, 2026-12-21)

The text orch passed on, which the Cloud helper is adding to §7.3:
- **Body:** `device_id (16, not zero)`, E's own device, the one sending the stream.
- **Place:** exactly once, the very next record after `OwnManifest`. The stream goes in the order of the table (RootSeed, OwnManifest, LinkedBy, OwnPrekey, …), so it also comes before the first `OwnPrekey`.
- **Check:** it must be a device of that manifest and not N. Missing, repeated, elsewhere, zero, N's own id or outside the manifest is `BadRecord`. The handshake proves only that E holds the code's sk_E, so that is the whole check.
- **Use:** N uses it for the link-time marks (§4.4) and does not store it. It is counted in `End.count` and covered by the End hash and the padding. A backup never carries it, and `DEVLINK_VERSION` stays 0x02.

**Reference does:**
- **Writer:** `with_linked_by` puts it in E's stream.
- **Checks:** `LinkedByRule` on N. A record of the wrong size is also `BadRecord`.
- **Marks:** `N._link_time_marks` marks each transferred kind 6 row for every other device of the manifest except E. `sync_sm.Device.load_transfer`'s `from_device` is this record's body.
- **Manifest list:** N's manifest device list is an input of the vectors (orch's answer 4). The synthetic `OwnManifest` can't be read, and the .kat says so. The Rust side reads it from the real manifest.

**Scenarios:**
- `linked_by_third_device_same_label` (the stand-in's case a): three own devices all labelled "phone"; the link completes and N marks the third device, not E;
- `cut_after_linked_by` (case b): a test knob ends a message right after LinkedBy and the link drops; N ends with nothing stored, and E publishes nothing;
- `linked_by_names_n`: N aborts with `BadRecord`.

The record vector is `devrec_linked_by`.

## Q-M5a-34. The history copy after a restart (`bb33762`, M5a §2.7; 2026-12-24)

Orch asked whether "never inside a message" and the `resume-node` label change the reference's device-link vectors.

**No vector changes.**
- The reference's history records are synthetic. The largest body is 59 800 B, one `Sealed` each, so no `MessageMore` piece exists, and an ack always falls between two whole items already.
- The reference doesn't model a restart of either end, nor E's LAN identity.
- A check value for the new label, from `history_two_drops`' `resume_secret`, went to orch in a message only, until both sides have posted.

**What the text leaves open:**
1. **Items between the last acknowledged message and the ack.** E's row keeps per conversation "the place of the last message that N has acknowledged", and goes on behind it. Reactions, parent edges and seeks that came after that message, before the ack, are then sent again after E's restart. The text says N leaves out messages it has, not these. They are probably harmless (a reaction is one per account, emoji and target; an edge names its parent), but it isn't said.
2. **"The newer one's" identity** when two copies are open: newer by the commit point? Two codes in a row can't both be under way, since a new code changes the identity first (§2.2). But two copies can be: one waiting for a resume, one new.
3. **N can derive E's LAN private key.** The seed comes from `resume_secret`, which N holds. So for up to 5 minutes N can be E's node to any device on the LAN, not only to itself. That doesn't fit §2.7's "opens nothing but the rest of this copy".
   - N is an own device past the commit point, so this is probably acceptable, but the sentence should say it.
   - The alternative: a seed that only E can make (from E's device key and `resume_secret`), with E sending N the public node id before any restart, e.g. in its first sealed message after `Stored`. That is a field more, a wire change.
4. **The window holds against "never inside a message".** An ack that waits for a message's last piece adds at most one body (64 KiB, two `Sealed`) past the 2 MiB, inside `HISTORY_AHEAD_MAX` (4 MiB), so no new stall. The same holds for the ack at `HISTORY_TXN_RECORDS`.

## Q-M5a-35. `node_again` in `AccountHello` (`0379f98`, M5a §2.7, §7.2; 2026-12-24)

Built: `AccountHello` is 132 B, ending in `node_again` (32 B). N refuses a zero `node_again` with `BadRecord` and keeps it.
- E's seed is `derive_key("hushpeer/v1/devlink/resume-node", dik_seed_E ‖ resume_secret)`.
- `dik_seed_E` is a fixed input in the vectors (32 × `d5`, M1a's 32-byte X-Wing seed of the DIK); my device-link parties had none before.

`m5a-devlink.kat` made again:
- 7 scenarios that end before `AccountHello` are unchanged.
- 18 moved. In each, the `AccountHello` message and its sealed record changed, and four key records were added (E: `dik_seed_E`, the seed, `node_again`; N: `e_node_again`). The five that resume also have an event naming the node that N's `ResumeHello` goes to.
- 2 are new:
  - `history_restart_n_long_messages`: bodies of 65 000 B as a `Message` and a `MessageMore`. An ack due at record 83, inside a message, waits and goes at 84, then N restarts and resumes from its store.
  - `resume_inside_a_message`: a `Resume` naming the place of a `MessageMore`; E aborts with `BadRecord`.

**Readings and open points:**
1. **How the seed gives the node id.**
   - The text says "the LAN identity of the seed" and not how. **Reference reads:** the Ed25519 key pair whose RFC 8032 secret key is the 32-byte seed, `node_again` its public key, since M3 §2.3 makes a node id an Ed25519 public key. `devlink_tests.py` checks the library against RFC 8032 §7.1 test 1.
   - M3's node identity also has an X25519 pair, "generated with independent randomness". After a restart, is it from the seed too (and how), or random? It's unused before M6, but the text should say it.
2. **`dik_seed_E`** isn't named elsewhere in M5a. Reference: M1a's `dik_seed`, the 32-byte X-Wing seed of E's DIK.
3. **An ack inside a message.** The text makes a `Resume` inside a message `BadRecord`, and says nothing of a `HistoryAck` inside one. The reference doesn't refuse it at E. Refusing it the same way would be consistent.
4. **N's window after a restart counts "from the last commit".** Before N's first commit of history (after `Stored`, before any ack), the reference keeps the drop's time. The text doesn't say what counts then.
5. **E's restart is not modelled.** It rests on E's order of the copy (tails first, then the rest, the places per conversation), and the reference's history is a flat list in a fixed order. So "E goes on behind those places" has no vector here.
6. **`node_again` is checked for zero only, not as a point.** N can't do more until it dials it; an unusable value only means the resume after a restart fails.

**Orch's answers (2026-12-24):**
1. Ed25519 as read; the X25519 pair stays random, new at each start.
2. M1a's `dik_seed`; the text will name it.
3. A `HistoryAck` inside a message is `BadRecord` too. Built, with the scenario `ack_inside_a_message`.
4. N's window before its first history commit runs from the commit that wrote its account. Built: the `Stored` write sets the time. It moves nothing in the file: the restart scenario has history commits before it.
5. As read.

## Q-M5a-27. Resume after the code is used: §2.2 contradicts §2.7 (a gap)

§2.2 says "E accepts device-link messages only while it has a live code. Otherwise the channel's messages are dropped without an answer." §2.1 says one code is good for one session. So after the commit point E has no live code, but §2.7's resume needs E to answer a `ResumeHello` on a new link.

- **Reference does:** E accepts `ResumeHello` (and only that message type) while it holds a resume entry (from the commit point until the copy ends), whether or not a code is live.
- **The spec needs to say this.**

## Q-M5a-6. Nothing marks the end of the history copy (a gap)

No message tells N how many history records there are, or that the last one has been sent. So N cannot:

- acknowledge a final partial transaction (`HistoryAck` is sent per `HISTORY_TXN_RECORDS`);
- know it is done;
- show "how many conversations were copied in full";
- wipe `resume_secret` at the end.

E learns completion only from an acknowledgement covering its last record, which N has no rule to send.

- **Reference does:** the scenario tells N the total (a test shortcut, not a protocol rule). N acknowledges early when its count reaches that total, and both wipe `resume_secret` on that acknowledgement.
- **Proposal:** a `HistoryEnd { count }` inner message (E → N), or a total count in the first `HistoryRecords`. N then acknowledges the remainder at once.

## Q-M5a-4. What the 64 KiB padding pads

§2.5: "padded with `Padding` records so that its total length is a multiple of 64 KiB".

- **Reference does:** "total length" is the sum of the record encodings (`kind ‖ ver ‖ len ‖ body`), `End` included. The `StateRecords` framing (`inner_type ‖ count`) and the AEAD tags are not counted.
- **The other possible readings** give different padding: the `StateRecords` plaintexts, the `Sealed` bodies, or the bytes on the wire. Only a wire-level reading would make what an observer sees a multiple of 64 KiB.
- **Q-M5a-4b, edge cases.** If the gap is 1–5 B, smaller than one record header, the reference adds one more step of 64 KiB. Padding larger than one message holds is split into several `Padding` records, each in its own message. §7.3 says "`Padding` comes just before `End`" (singular); several consecutive `Padding` records are the reference's reading.

## Q-M5a-5. How records are packed into messages

`StateRecords` and `HistoryRecords` carry "several" records each, at most 60 KiB of plaintext. The packing is not specified, but it fixes every byte of every sealed message.

- **Reference does:** greedy packing. Records go in order into as few messages as fit, and a new message starts only when the next record would not fit.
- Rust must pack the same way, or the vectors can only be compared after decryption.

## Q-M5a-3. Does `End.count` count the padding?

- **Reference does:** `count` = every record before `End`, the `Padding` records included. This mirrors the hash, which §7.3 says covers them. `End` itself is not counted.

## Q-M5a-8. Order of the random draws, and the "code nonce"

Fixed-seed vectors need the order of every draw. The spec lists none.

- **Reference does (E):** `sk_E` seed (32), then at the first valid `Hello`: `nonce_E` (16) and the encapsulation `eseed` for `ct_1` (64); at a resume, `nonce_E'` (16).
- **Reference does (N):** `sk_N` seed (32), `nonce_N` (16), at `Offer` the `eseed` for `ct_2` (64); at a resume, `nonce_N'` (16).
- Every drawn value is also listed in the vectors as an input, so Rust can inject them instead.
- **§2.1 says E draws "a code nonce", but `LinkCode` has no nonce field**, and no other message uses one. The reference draws none. What is it, and where does it go? Perhaps it is `nonce_E`, drawn early?

## Q-M5a-1. Encoding of the label in `commit`

`commit = BLAKE3(DEVLINK_COMMIT ‖ pk_E)`, "plain hash with the label as prefix".

- **Reference does:** the label's ASCII bytes (`hushpeer/v1/devlink/commit`, 26 B), with no length prefix, then `pk_E`. This is how M1b's `TH1` uses its prefix.
- `derive_key` calls take the label as the BLAKE3 derive-key context, with outputs of 32 B.

## Q-M5a-2. "The `Accept` up to `ct_2`" in `th_3'`

- **Reference does:** `th_3' = BLAKE3(0x01 ‖ Hello body ‖ 0x02 ‖ Offer body ‖ 0x03 ‖ 0x01 ‖ ct_2)`, that is `Accept`'s `msg_type`, its `ver` byte, then `ct_2`.

## Q-M5a-7. `th_r`: encoding, and which base

- **Reference does:** `th_r = BLAKE3(th_hs ‖ 0x07 ‖ ResumeHello body ‖ 0x08 ‖ ResumeOffer body)`, each message as the transcript takes it (`msg_type ‖ body`).
- Every resume starts from `th_hs`, never from an earlier `th_r`. This is the reading of "kept apart" that the scenario `history_two_drops` exercises: two resumes, each from `th_hs`.

## Q-M5a-9. Abort reason for a sealed message that does not open, or a wrong counter

§2.6 says these abort, but §7.2's reason list has no code for them.

- **Reference does:** sends `7` BadRecord for:
  - a sealed message that does not open;
  - a counter that is not the next one;
  - an unknown or wrongly sized inner message;
  - an unknown or wrongly sized plain message;
  - a message out of order.
- Perhaps `12` Internal, or a new code, is meant.

## Q-M5a-10. `expires_min` rounding and the expiry test

- **Reference does:** `expires_min = floor(now_ms / 60 000) + 10`. The code is expired when `floor(now_ms / 60 000) ≥ expires_min`. So a code lives between 9 and 10 minutes, not exactly 10.

## Q-M5a-11. `added_at` in `DeviceOffer`

N sends a full manifest device entry, which ends in `added_at`, but E sets `added_at = now_s` itself (§2.5 step 2).

- **Reference does:** N sends `added_at = 0`, and E ignores the field.
- Should N put its own clock there, and should E check or ignore it?

## Q-M5a-12. `LINK_CONFIRM_TIMEOUT`: which end, and which side

"From `Hello` to both confirmations".

- **Reference does:** "both confirmations" means the correct digits typed on E and an accepting `JoinAnswer`.
- Both sides enforce it: E from its first valid `Hello`, N from sending `Hello`. In `timeout_confirm` both abort at the same moment, and N then also receives E's sealed `Abort`.

## Q-M5a-13. When `HISTORY_RESUME` starts, and whether it restarts

- **Reference does:** the 5-minute window starts at each link drop and restarts at the next drop. E keeps the resume entry while it is inside a window.
- Alternatives: the window could run from the commit point, or the whole copy could have to finish within 5 minutes of the first drop.

## Q-M5a-14. Is there a resume when `copy_history` is off?

- **Reference does:** no. `resume_secret` is wiped at the commit point when no history is copied, and once an acknowledgement covers the last record.

## Q-M5a-17. A plain or a sealed `Abort` between `Accept` and `Confirm`

- **Reference does:** "keys exist" from the moment the side has derived `k_EN` and `k_NE`.
  - E has them once `mac_N` has been checked, and sends `Confirm` with them.
  - N has them only after checking `mac_E`.
- So E aborting on a bad `mac_N`, and N aborting on a bad `mac_E` or a bad commit, send a plain `Abort`. Every abort after that is sealed.

## Q-M5a-18. The `Hello` rate limit and `CodeAttacked`

- **Reference does:**
  - every `Hello` on a link counts toward `LINK_HELLO_RATE` (4 per rolling second), valid or not;
  - Hellos over the rate are dropped unchecked, and are **not** counted toward `LINK_BAD_HELLO_MAX`;
  - `CodeAttacked` is shown once, when the 8th wrong proof is counted.

## Q-M5a-16. A second valid `Hello` after the commit point

§2.3 aborts "while the session is not finished".

- **Reference does:** after the commit point a valid `Hello` gets no answer, since the code is used (§2.6), and nothing is aborted.
- Before the commit point both sessions abort: the first with its plain or sealed `Abort`, the second with a plain one.

## Not modelled (no reading needed for these vectors)

- the M4 part header and `msg_seq`: the transcript takes only `msg_type ‖ body`;
- `HistorySeek` reordering: accepted and ignored;
- the 4 MiB send-ahead limit: the histories in the vectors are smaller than that;
- user authentication: a flag;
- the meaning of state and history record bodies: these are `hp-identity`'s. The vectors use synthetic bodies of the right sizes and framing.

---

# M5a lost-op repair (§4.4; raised 2026-12-17 by the reference session)

Source: `docs/spec/M5a-devices-mailboxes.md` at 64d5ef8 (branch `claude/m5a-spec-4.4`), §4.4 and §7.4–§7.7, plus orch's rulings on issue #1. Reference: `reference/session/sync_*.py`; vectors in `reference/vectors/m5a-sync.kat`.

## Ruled by orch on 2026-12-17, as proposed, and applied

- **Q-S1.** Applying `ContactRemoved` (or `InviteRevoked`) deletes that key's `sync_lww` rows of kinds 1–3 (or 8–10). The reference deletes only rows with a lower op id, so a contact added again by a newer op is kept.
  - **Amended by orch on 2026-12-17,** after the Stand-in's fuzz found a row left with no contact behind it. If no kind 1 (or kind 8) row is left for the key after a removal, its kind 2 and 3 (or 9 and 10) rows are deleted too, whatever their ids.
  - Smallest case: scenario `orphan_update`, an update (3, B) against a removal (3, A), where B's device id is the higher. Without the rule, kind 3 differs for good; with it, the scenario converges.
- **The stored Unblock target on the `sync_pending` path (orch, 2026-12-17):** scenario `pending_unblock_target`, in both orders.
  - A blocks X and unblocks it; before the Unblock leaves for C, B blocks X again.
  - The rebuilt Unblock names A's Block (the stored target), and X ends blocked everywhere.
  - Checked: a rebuild that named the Block stored at the key now leaves X unblocked on C in both orders.
- **Q-S11 wording (orch, 2026-12-17):** the narrower reading is the rule. A peer's kind 7 list triggers the once-re-send only when the comparison says to re-send; the spec text is being changed to say so.
- **BlockState (orch, 2026-12-17):** the newest `Unblock` decides, and it undoes only the Block it names. This was already the reference's rule. The vector in part 6 of the .kat gives the Stand-in's case in all 24 arrival orders, and X is blocked in every one:
  - blocks 5 and 7;
  - C undoes 7 (op 9);
  - A, which never saw 7, undoes 5 (op 10).
- **Q-6d-3 (orch, 2026-12-17, issue #1):** an `AksUpdate` (kind 7) whose maker the current own manifest lists as revoked is refused, even when no kind 7 row is stored. Before, such a set could be stored on a device with no kind 7 row, until a current device's set replaced it.
  - Scenario `aks_revoked_maker`, in both orders: D made a set with the higher pair (9, 9) before it was revoked, and A has (3, 5). Both reach B, which holds no kind 7 row.
    - Order 0: D's set arrives first and is refused, so B holds no row; then A's is taken.
    - Order 1: A's set arrives first and is taken; D's is then refused.
  - **A reading:** the refused op still moves B's clock, since the counter check (§4.2) runs before any kind's own rule, as for every other dropped op. The spec doesn't say whether a refused `AksUpdate` should move it.
- **Known residue (orch):** after more than 90 days, a kind 4 or 11 digest can stay different for good. One device holds a `sync_gone` row, and the other never heard of the contact or invite. Left as it is. `sync_fuzz.py` with `long` shows it: 13 of 1,200 runs, in kinds 4 and 11 only.
- **Q-S2.** Only an op names a key that can match a `sync_gone` row: an op of kinds 1–3 against `key_hash(4, account_id)`, or of kinds 8–10 against `key_hash(11, invite_tag)`.
  - When such an op is dropped against a gone row with a greater id, the holder sends back the removal under the stored id, built from the op's key.
  - A list carries only `key_hash(kind, key)`, so it never matches a gone row.
- **Q-S3.** The send-back goes at once on that session, outside `SYNC_RESEND_MAX`, `sync_pending` and `RepairPace`.
- **Q-S4.** "After one exchange that changes nothing, the round for that kind stops":
  - per (peer, kind), a device remembers the pair (own digest, peer digest) of the last list it sent, and sends no list of that kind while the pair is unchanged;
  - a local change alters the own digest, so it ends the stop by itself;
  - the daily trigger, an offline past `BUNDLE_MAX_LIFETIME` and a restore clear the memory, but a link coming up does not. It lives in memory only.
- **Q-S5.** The 318 B kind 7 set is opaque; a tie goes to the lower BLAKE3 of it, the 32 B hashes compared byte by byte.
- **Q-S6.** The vectors name ops of kinds 1–20 by kind, key and id, not by body bytes.
- **Q-S7.** The three stand-in cases are modelled as proposed. The key_hash collision is tested with crafted entries in `compare` (Rust injects a fixed hash).
- **Later rulings, applied:**
  - the Unblock row stores the id of the Block it names;
  - lists, pending ops and re-sends go in ascending kind order;
  - an op dropped for a missing contact or invite leaves no row;
  - a suppressed digest trigger, or a 256-op cut, sends one digest at the end of the hour;
  - pending ops go before the digest;
  - lists go only over a live link;
  - a SyncList is padded with zeros to a multiple of 64 entries (an empty one to 64; kind 7 unpadded), and `SYNC_LIST_MAX` = 1984.
- **Not modelled:**
  - the mailbox path for lists;
  - the rebuilt `MailboxChoice` release body (key and account zero), since bodies are not encoded (Q-S6).

## Q-S17. An Unblock cancels only its named Block (ruled by orch, 2026-12-17, issue #1)

From the Cloud helper's property test, in which a concurrent block was lost in 107 of 800 orders. This replaces the morning's BlockState ruling.
- **Rows.** One row per `Block`, keyed `account_id ‖ counter ‖ device_id` (56 B). One row per `Unblock`, keyed `account_id ‖` the id it undoes (56 B, the same key as its Block). `SYNC_LWW_KEY_MAX` becomes 56, and §7.3 row 18 is 59–114 B.
- **Blocked** while any Block row of the account has no Unblock row with its key, even an older Block with a smaller id.
- **One user unblock** makes one `Unblock` per live Block (`Device.unblock`).
- **Cleanup.** 90 days after its Unblock, the pair moves to `sync_gone`. An Unblock whose Block never arrived goes too (orch's addition (b)). An op of kind 5 or 6 whose pair is in `sync_gone` is dropped. A freshly made Block skips this check, since a new id can't be gone.
- **Row fields.** `blocked_ms` and `source` are stored with each kind 5 row (its value here). The account's are the newest live Block's (`Device.block_info`).
- **Checks.** A kind 5 op whose key does not end with its own id is dropped, as is a kind 6 op whose key does not end with its `undoes`, or whose `undoes` is not a valid id.
- **Part 6 flips.** Both Blocks are undone, so X is unblocked in all 24 orders.
- **New scenario `older_block_survives`:** the helper's case, in both orders.
- **Fuzz.** `sync_fuzz.py orders N` is the random-order property: 1,000 op sets with 0 failures. Under the old rule, 50 of 800 fail, the helper's case among them. Each fuzz run also checks the end state against the ops made ("blocks wrong").

### Q-S18. A re-sent Block of a gone pair (orch: the reading stands)
When a kind 5 op is dropped because its pair is in `sync_gone`, the holder sends the Unblock back under its stored id, built from the op's key (`undoes` = the key's last 24 B). It is sent at once and only once per round, as Q-S2 and Q-S8 do for removals.

### Q-S19. A pair gone on one device, a live Block on another (ruled by orch, 2026-12-17)
**The case.** `sync_fuzz.py 400 - long` gave "blocks wrong" in 10 of 1,200 runs:
1. Device 0 unblocks, and the Unblock is lost to devices 1 and 2.
2. 90 days later device 0's pair moves to `sync_gone`.
3. Its kind 5 gone entry equals the others' live entry byte for byte, and a gone kind 6 entry can't be rebuilt.
4. So devices 1 and 2 stay blocked for good.

**The ruling** (orch, 2026-12-17; revised the same day to the stand-in's marks, which replace a time compare that a fast clock could defeat). A gone row keeps no key, since that is the account id the shrink removes. Instead:
- **Marks.** Storing a kind 6 row adds a mark on it for each other device in the current own manifest.
- **Clearing.** When a peer's kind 6 digest equals this device's own at the moment they are compared, all kind 6 marks for that peer are cleared.
- **Shrinking.** A pair, or a lone Unblock, shrinks when its 90 days are over and it has no mark left. Until then it stays a full row, so repair can rebuild and re-send the Unblock.
- **State.** Marks are part of the stored state. A revoked device's marks are dropped (`Device.revoke`), and linking a device adds a mark for it on every kind 6 row that exists then (`Device.add_device`).
- A device that never reconnects leaves its marks, so the row waits. This is bounded by the account's own devices.
- **At a device link** (orch, 2026-12-17: (a) plus (c), no wire change). At the commit point N holds exactly E's kind 6 rows. So:
  - N marks each transferred kind 6 row for every other device in the manifest except E (`Device.load_transfer`);
  - E adds no mark for N on its existing kind 6 rows (`add_device(..., linked_here=True)`);
  - any other own device that learns of N adds a mark for N as usual;
  - rows stored after the commit point get marks for everyone.
- **Measured:** `long` gives "blocks wrong" 0 of 1,200. What's left is digest-only:
  - kinds 4 and 11, the known residue;
  - kind 5 in 6 runs (5 alone, 1 with kind 4). One device had a lone Unblock, since the Block never reached it, so only its kind 6 row shrank, while the others hold a kind 5 gone entry. Every device agrees on the block state. This follows from Q-S20.
- **New scenario `unblock_waits_for_match`,** in both orders:
  - A's Unblock is lost to B and C.
  - At 91 days A's pair is still whole, and repair re-sends it, so X is unblocked everywhere.
  - The pair shrinks only after both B and C have matched A's kind 6 digest.
  - Checked: under the old shrink, both orders fail their first assertion.

### Q-S20. A lone Unblock, and a Block that arrives after it is gone (ruled by orch, 2026-12-17; changed the same day)
- A lone Unblock moves only its kind 6 row (its key is the named Block's key). It leaves no kind 5 gone row.
- **Changed (the Cloud helper's choice, now the rule):** a Block that arrives for a gone Unblock is stored as a gone kind 5 row instead of being only dropped. Its kind 5 digest then agrees with a device that held the pair. The Unblock is still sent back (Q-S18), and a second copy adds nothing.
- **Measured:** no vector changes and no fuzz count moves. The kind 5 residue in `long` (5 runs, plus 1 together with kind 4) is a Block that never reached one device before every pair shrank. Nothing re-sends a Block after its pair is gone, so the new rule only applies when a late copy arrives (an old mailbox copy, or a device back after a long time).
- **Scenario `late_block_after_shrink`** (orch asked for it), in both orders:
  - B's Block reaches A, but the original and every re-send to C are lost, so C holds only A's Unblock;
  - every kind 6 digest matches, so the marks clear, and 91 days later A and B have gone pairs while C has a lone gone Unblock;
  - a held copy of the Block then reaches C, from B (order 0) or A (order 1);
  - C stores it as a gone kind 5 row and sends the Unblock back, and the kind 5 digests agree.
  - Checked: without the change, both orders fail on C's kind 5 digest.

### Q-S21. "Since that Unblock was made" (replaced)
Orch first ruled that the reference's time compare was the rule: count from when the row was stored here, with each match strictly later. The stand-in's marks (Q-S19) replaced it the same day, because a fast clock could make a stored match look newer than a later Unblock. No time is compared now.

## Readings the reference had to choose

### Q-S8. One send-back per dropped op

**Ruled by orch on 2026-12-17:** once per key per round, as applied (see Q-S16). In `off_91_days`, A now sends the removal back once.

The question as raised:
In `off_91_days`, B re-sends `ContactAdded` and `ContactUpdate` for the removed contact. Both are dropped against the gone row, so A sends the removal back twice, once per dropped op.
- The second is a repeat, so applying it changes nothing.
- Should the holder send it once per key per round instead?

### Q-S9. When "the end of the hour" is
- **After a suppressed digest trigger:** the next digest goes at `last digest to that peer + SYNC_DIGEST_GAP`, the first moment the pace allows.
- **After a cut:** the digest goes at `max(now, last digest + SYNC_DIGEST_GAP)`.
- It is sent only if the link is up then.

### Q-S10. Error codes for a bad pad
The padding ruling names no codes. The reference uses:
- a pad shorter than its length: `Truncated`;
- a longer one: `TrailingBytes`;
- a non-zero pad byte: `OutOfRange(SyncListPad)`, a new name.

The pad check comes after the entries are read.

### Q-S11. The kind 7 tie needs both sides to start a round

**Ruled by orch on 2026-12-17:** in a kind 7 tie, either side that sees a differing kind 7 digest re-sends its own set once in that round, whether or not it marked "the peer holds newer". Applied; scenario `aks_tie_one_side` has only one side start the round (A, then B), and both converge.

The question as raised:
With equal pairs, neither side marks "the peer holds newer", so neither sends its list in reply. Each side re-sends its set only on receiving the other's list.
- On a link coming up both send a digest, so both get a list and the tie converges (`aks_tie`).
- In a round only one side starts (for example a daily trigger on one device), only the starter's set moves. If the starter's set loses the BLAKE3 tie, nothing changes until the other side starts a round.

### Q-S12. Pending rows whose key is gone
On link up, a `sync_pending` row whose key no longer has a `sync_lww` row (removed meanwhile by Q-S1) is dropped without sending.

### Q-S13. Which kinds need a stored contact or invite
- Kinds 2 and 3 need a kind 1 row for the account.
- Kinds 9 and 10 need a kind 8 row for the invite.
- Kinds 5 and 6 need none, since a block can name a requester who is not a contact.

### Q-S14. When a removal shrinks
A row of kind 4 or 11 shrinks to `sync_gone` when `now_ms ≥ tombstone_until_ms`, which is the time applied plus `SYNC_TOMBSTONE`, on each device's own clock.

### Q-S15. The maker in a kind 7 entry
The `device_id` of a kind 7 entry is the `AksUpdate` op's `device_id`. A re-sent op keeps it, so the maker survives the repair.

### Q-S16. What "a round" is, for Q-S8 and Q-S11
- **Reference does:** for each peer, a round starts when a device sends a `SyncDigest` to that peer, or receives one from it. The "re-sent once" mark for the own kind 7 set and the "sent back" marks of Q-S8 are cleared then.
- So a round of A's and one of B's that overlap on one link can each re-send once.
- A digest held back by the pace starts no round.


## M1b §3.7: which session a device sends in, and when one goes (2026-12-23)

The reference builds rules 2, 3 and 6 and the §5.9 correction from the spec text on `claude/m1b-long-silence` (`1235dba`) only: `session/sessions.py`, wired into `session/harness.py`. The scenarios are in `session/sessions_tests.py`, and the driver behind them is `session/sessions_sim.py`. Each knob in `sessions.py` names its question below. The 23 scripts of §13 still give the agreed transcripts with rules 2 and 3 on. With rule 6 on as well, only `skip_limit` changes, which matches the Cloud helper's `Device::no_renewal`.

**§5.9.** Nothing changes in the reference: `ratchet.tick` already deleted only the unsealed chains, those before `receiving_epoch`. A rest of 40 days at 40 points of the key exchange (epochs up to 8), with and without daily ticks, loses nothing (`rest_weeks`).

### Losses and sides that never agree again (found by the scenarios; not settled)

#### Q-SES-1. A chain after a long first one can be dead in the post-quantum ratchet
- "Until its first answer, it goes on as far as the peer can skip (`PN + Ns = MAX_SKIPPED_KEYS`)": so a session this device started can run its first chain to 2 000.
- When the answer comes, the next chain starts with `PN` = 2 000, and by the rule it is due only at `Ns` = 1 000.
- The peer may have read only the first message of the long chain (`F`, in the setup). Its post-quantum numbers run on over both chains, so it then opens only `pq_n ≤ last + 2 001`: the next chain's first two envelopes.
- If those two are lost, no later envelope of that chain opens, until the renewal 1 000 envelopes later.
- **Reproduced** (`first_answer_after_long_chain`): the setup is delivered; 1 999 envelopes are lost; B answers; A's next 2 envelopes are lost. Then 50 are delivered, and all 50 are `undecryptable`.
- The same holds for the old session gone back to (Q-SES-12), and for any chain that grew past 1 000 under the `PN + Ns` cap and is then followed by a normal one.
- A rule that would close it, not built: due when `Ns ≥ 1 000` **or** `PN + Ns ≥ 2 000`.

#### Q-SES-2. Going back to the old session loses what was sent in the new one, if its setup was lost
- A renewal's setup is lost, and the envelopes sent after it reach the peer and are held there (§6.5).
- The peer answers in the old session, so this device goes back ("an answer in the old session").
- Rule 5 re-sends a setup only with a message in that session, so the new one's setup never goes again. The held envelopes are dropped after 72 h.
- **Reproduced** (`renewal_setup_lost_then_back`): 5 delivered, 0 opened.
- The newer-prekey case loses the same way, besides the loss the spec accepts.
- **Under plain loss it is routine** (`finding_loss_chat`). At 30% loss a setup of 19 fragments almost never gets through at once, and the peer answers in the old session before the next re-send.
  - Both ends renewed in one-way bursts, both went back, and both renewals stayed `initiated`.
  - All 147 delivered envelopes sent in them were held and then lost.
  - A fix would need the new session's setup to go again while it is unanswered, for example with the messages of the old one.

#### Q-SES-3. Both ends renew at once, and a late message makes a fourth session delete the one in use
**Reproduced** (`both_renew_lockstep_delayed`, deterministic: fixed delays, so it can be a §13 script):
1. A and B each write 1 100 envelopes with a 2 h delay, so each renews before reading the other's setup, and each holds three sessions (old O, its own N, the peer's).
2. Writing in lockstep with a 30 s delay, each sends in the session it heard the peer in last. They swap between the two new sessions every round, and the leaving one swaps with them (Q-SES-17).
3. A late envelope of O arrives. By "heard last" each end goes back to O, and O is due (`Ns` = 1 000). B renews again, and that fourth session deletes at once the session that is leaving at B, which A had just been sending in. A does the same when B's setup arrives.
4. Later late envelopes are heard in the session each end deleted, so each end sends where the other no longer has a session.
5. Result: 1 000 delivered messages lost each way, until each side's next renewal 1 000 envelopes later.

With random delays (1.5–2.5 h, then 5–90 s), 16 seeds lose nothing. So it needs equal timing at both ends, but nothing in the rules prevents it.

It breaks the text's claim, "the session that the peer sends in is never the one that goes", in two ways:
- "heard last" counts arrival, so a late message counts as current;
- a fourth session deletes at once.

#### Q-SES-4. 1 000 held envelopes against a renewal that carries up to 2 000 before its answer
- §6.5 holds at most 1 000 envelopes per device, and a lost setup fragment goes again only after `SETUP_RESEND`.
- At 3 envelopes a second, 1 500 envelopes arrive before the re-send, and the oldest 500 are dropped.
- **Reproduced** (`held_overflow_at_renewal`): 501 delivered, not opened.
- Before rule 6 this needed a first setup at that rate. Now it can happen at every 1 000th or 2 000th envelope.
- "Nothing is lost that arrives within three days of a third setup" assumes the setup arrives first.

#### Q-SES-5. How a leaving session counts its 72 h, which has no column
- M5a §7.7 adds only `quiet_days` and `renewal`.
- **Reference does:** a leaving session has its own count, from 0 when it starts to leave, and is deleted at the 4th tick that counts.
- If a reader reuses `quiet_days`, a session that was already counting goes at the next tick that counts, not three days later. Example, B who only reads: O has counted since N1's setup came, and leaves when N2's comes.
- Late envelopes of O are then lost, against "nothing is lost that arrives within three days of a third setup".
- Also: is "leaving" recomputed after a restart (rule 3's choice is a function of the rows), or stored?

### Readings the reference had to choose

#### Q-SES-6. Which counted day retires, deletes, and ends a leaving one
- **Reference does:** retire at `quiet_days ≥ 8`, delete at `≥ 31`, and a leaving one at its 4th counted day, from "retired on the 8th and deleted on the 31st" and "at the 4th tick that counts".
- Confirm that `SESSION_RETIRE_AFTER` (7 d) means 8 counted days, not 7.

#### Q-SES-7. The first tick, with no `session_day` row
- **Reference does:** it only sets `last_ms` and counts nothing.
- The other reading counts a day at once.
- **Reference does:** the row is per device and moves at every tick, also when no session counts.

#### Q-SES-8. "Its peer device sends a newer message in another one"
- **Reference does:** a message that opens, in arrival order. A late message in X stops X's count and starts Y's.
- A receiver can't see the peer's send order across sessions. If "newer" means send order, say how it is known. It decides Q-SES-3.

#### Q-SES-9. A count on the session this device sends in
- **Reference does:** the count goes on, and only the checks skip that session ("whatever was counted on it").
- So once it is no longer the one in use, it may be retired or deleted at the next tick at once.

#### Q-SES-10. Which one leaves
- **Reference does:** sessions never heard in come first, oldest created first; then those heard in, longest ago first. The newest by creation, of all three, is never chosen.
- Other reading: "the newest of these" is the newest of those never heard in only.
- Ties in `last_recv_ms` (the same millisecond) need a rule. The reference orders by its own event counter.

#### Q-SES-11. How a new own session is used under "the one it heard the peer in last"
- **Reference does:** a session this device started counts as heard at its creation. Without that, the session heard last would be the old one, and a renewal would never be sent in.

#### Q-SES-12. Back in the old session: the cap, and what comes after it
- **Reference does:** `PN + Ns ≥ 2 000` caps O as long as a newer own session that was never answered exists, in any status.
- Other readings: only until that session is retired (day 8), or a cap that stays on O.
- **Reference does:** when O reaches the cap, a new session is made (a third).
- Other reading: go back to the unanswered one, which can still run to 2 000.

#### Q-SES-13. A renewal in the transcript
- **Reference does:** `F` carries an empty `Setup` device message, and the content goes in its own envelope in the new session. §3.2 step 12 would also allow the content in `F`.
- **Reference does:** the order is:
  - the sender's `MSG`;
  - then, for each recipient in §7.2 order, whether its session is due; if so, the setup's `KEY` records and the fragments' `EMIT`;
  - then a pointer's `ck` and chunks;
  - then the envelopes.

  The random draws follow the same order.

#### Q-SES-14. "A new session that was never answered is replaced"
- **Reference does:** this applies to any never-answered session this device started, a first one too. The replacement is a renewal, and the old one leaves by rule 3.
- Other readings: renewals only; or the old one is deleted at once.

#### Q-SES-15. Scripts: how §13 says these rules
§13.2 has none of these, so the reference proposes:
- `<t> prekey <D> spk_id <u32> spk_seed <hex32>`: a newer prekey record, known to every device at once (C8). The device keeps its older prekeys.
- `<t> prekey_delete <D> spk_id <u32>`.

Still open:
- How does a script switch rule 6 on? The reference's switch is `Harness(renew=True)`.
- §13.3 has no record for retire, leave, delete or renew. Their effects show only later, as `EMIT` of a setup or as `RECV` results.

#### Q-SES-16. The receiver's renewal flag after a simultaneous start
- If B's setup reaches A after A heard B in A's own session, A marks B's session a renewal, and B doesn't.
- Built as written. Both tested seeds converge on one session, and the other is retired and deleted.

#### Q-SES-17. Two renewals in lockstep
- With "heard last", two ends that always write at the same moment swap sessions every round and don't converge. Rule 4's lower id would converge.
- Harmless alone, but it keeps both sessions in use, which is what Q-SES-3 needs.

## M1b §3.7 rule 6, second version (orch's proposal of 2026-12-23; tried, not spec)

`sessions.py` (`*_v2`) and `harness.py` build the proposal beside rule 6 as written, behind `Harness(rule6="v2")` or the script header `rule6 v2`:
1. a number per session;
2. the greatest (number, id) is in use;
3. due at `PN + Ns ≥ 1 000`, and at `Ns ≥ 2 000` while unanswered;
4. the setup goes again after 10 min or 250 envelopes while unanswered;
5. the smallest of three leaves, and a fourth deletes the smallest of all four;
6. a newer prekey starts a new session.

The number reaches the receiver through a side table keyed by `setup_id`, so F's bytes are unchanged; if the rule stands, the spec places the number in F first. Two runners use it:
- `session/sessions_compare.py` runs every scenario of `sessions_tests.py` under both versions.
- `session/sessions_v2.py` holds the attacks below.

Orch's rulings, the same day:
- Q-SES-5 (a leaving session's own count from 0), 6, 7, 9, 13 and 14 stand as the reference chose.
- Q-SES-15: a header line `rule6 on`, plus records for retire, leave, delete and renew (the format is not yet given).
- 8, 10, 11, 12 and 17 fall away if the number decides, and 16 falls away with rule 4.

### What v2 closes
All the losses below go to 0 under v2:

| Case | v1 lost | v2 lost |
|---|---|---|
| Q-SES-1, with one more message 11 min later | 51 | 0 |
| Q-SES-2 | 5 | 0 |
| Q-SES-2 under 30% loss (`finding_loss_chat`) | 147 | 0 |
| Q-SES-3 | 2 000 | 0 |
| Q-SES-4 | 501 | 0 |
| Lockstep | 378 | 0 |

In lockstep, v2 changes sessions once in 300 rounds, against 29 times for v1.

Two further cases lose nothing:
- **A late setup with a smaller number:** it becomes the third session and the smallest leaves, so its envelopes open within the 72 h.
- **Rule 2 without the lower-id exception:** after a simultaneous start with one setup lost, both ends keep one session and agree after 35 days, nothing lost, with A's session the greater or the smaller. Both ends order the same numbers, and the end that started the greatest session re-sends its setup until it is answered.

**The other scenarios of `sessions_tests.py` under v2** (`sessions_compare.py both`) lose nothing.
- The checks that fail under v2 are v1's own expectations: C5's lower id, a leaving session chosen again, the lower-id exception, and `due` counting `Ns` alone (one envelope earlier with `PN` = 1).
- One check, B who writes but gets nothing, shows 20 envelopes held at its end, because the run stops within 100 s of the link healing. One more message 11 min later brings the re-sent setup: 0 lost, and both ends in one session.
- After a simultaneous start, v2 retires the smaller session on the 8th counted day and deletes it on the 31st, at both ends.

### What v2 opens

#### Q-SES-V2-1. A session superseded before its setup got through
- B's renewal had its setup lost, and its next 20 envelopes were held at A.
- A's renewal, with a greater number, reached B before B's next re-send. B moved to A's session, so B's own was no longer in use, and its re-sends stopped.
- **Reproduced** (`superseded_before_answered`): 20 of 20 delivered envelopes were lost.
- This is the shape of Q-SES-2, triggered by a newer session instead of by going back.
- A rule that would close it: the setup of each own session that is unanswered and carried envelopes goes again, with the messages of the one in use, until it is answered or leaves.

#### Q-SES-V2-2. A peer that forgot its sessions, with a clock behind its old one
- B forgets its sessions and starts again with `max(0 + 1, now)`.
- **Correct clock:** the new number is the greatest; they agree at once and nothing is lost.
- **B's clock was a year ahead when the old sessions were made, or B's clock is set back 30 days:** the new number is smaller than the old session's. A stays in the old session, which B no longer holds.
  - 999 envelopes A→B were lost, until A's renewal at `PN + Ns` = 1 000 (with A's number, the old one + 1).
  - Meanwhile B re-sent its setup 102 times, because its session was in use and unanswered.
- A rule that would close it: the setup also carries the highest number the sender knew with this device (0 after a forget). A receiver that holds a greater session then knows the peer forgot it, and takes the new session as the one in use.

#### Q-SES-V2-3. The cost of "due at PN + Ns ≥ 1 000"
- A chain that ended after 600 leaves only 400 for the next one.
- In 10 bursts of 600, each answered once, v2 made 5 renewals (6 setup copies, about 1.6% more traffic, three sessions held). v1 made none, and neither lost anything.
- B who only reads costs the same under both versions: 52 setup copies for 4 000 envelopes sent 10 s apart. The 10 min re-send comes before 250 envelopes then.

### Readings that v2 still needs
- **Q-SES-V2-4.** "The highest number known with this peer device": the reference keeps it per peer device, also after that device's sessions are deleted, and counts the peer's numbers too. Where is it stored, so that it holds over a restart?
- **Q-SES-V2-5.** "Unanswered" means nothing opened from the peer in the session. So a session opened from the peer's setup is answered at once, by its F. The re-send applies to a first session too, not only to renewals. The 250 count is of envelopes sent in that session since its setup last went, and the envelope that goes with a copy counts as the first.
- **Q-SES-V2-6.** Rule 2's count in v2 still starts by arrival: "its peer device sends a newer message in another one". The session in use may count, while the peer still sends in a smaller one, but it is never retired.
- **Q-SES-V2-7.** In v2 the leaving session stays leaving when a message opens in it, because the smallest leaves.
- **Q-SES-V2-8.** Equal numbers are decided by the id, as the proposal says. Two renewals made in the same second are common.

## M1b §3.7 rule 6 as orch stated it after the Rust side's review ("v3", 2026-12-23; not yet spec text)

`Harness(rule6="v3")`, or the header `rule6 v3`, builds it in `sessions.py` (`*_v3`). The attacks are in `session/sessions_v3.py`.

Orch's rulings: V2-4 is per peer device, kept after its sessions but not after the contact is removed; V2-5 to V2-8 and the fourth session stand as built.

The rule as built:
- **Leaving:** with three live sessions, the smallest one with a number below one the peer was heard in starts to leave (72 h, its own count). A fourth takes a leaving one; otherwise the smallest, never the new one nor the greatest one the peer was heard in.
- **Due** at `PN + Ns ≥ 2 000`.
- **Setup copies** for every own session that is unanswered, carried envelopes and isn't leaving, each by its own count.
- **`known`** marks sessions forgotten.
- **A number ≥ 2⁶²** is malformed.

### What holds
- **Which one leaves.** A renews three times while B is off (2 days and 5 days); B then writes in the oldest one. 0 of 6 106 lost.
- **The exact limit, both ratchets** (`exact_limit`, rule 6 off so chains run long). B reads only the first envelope of chain c−1, and the next envelope comes after `missing` lost ones, all in c−1 or half in each chain.
  - With 1 998, 1 999 and 2 000 missing, the next three open.
  - With 2 001 missing, all three are `undecryptable`.
  - Due at `PN + Ns ≥ 2 000` ends a chain at `PN + Ns` = 1 999 at most, so at most 1 998 can be missing: a margin of 2.
- **Many on their way in both directions.** 3 × 1 999 envelopes each way, delays from 1 min to 1 day, 3 seeds: 0 lost. No renewal came, since both write and the chains end.
- **V2-1 under v3**, with copies for every own session: 0 lost.
- **V2-2 under v3**, for all three clocks: 0 lost, and the ends agree.

### Q-SES-V3-1. The late first setup: orch's reasoning does not hold, because the forgotten session leaves
**Ruled by orch on 2026-12-23:** fix C with the guard. These are now the defaults of `sessions.KNOBS`. V3-2: no limit against the clock, since only a crafted number does harm, and only to its crafter's own chat. V3-3, V3-4 and V3-5 stand as the reference reads them.

The reasoning was: A still holds X, so nothing is lost, and the ends agree at A's next renewal. That needs B to keep Y, the session it now believes forgotten. But Y leaves at B and is gone after 72 h. A goes on sending in Y, its greatest session, until its renewal at 2 000.
- **Deterministic** (`late_first_setup`): A's setup X arrives 2 h late, after A answered in B's Y. With daily ticks, 100 of 208 envelopes A→B are lost, and the loss goes on until A's renewal. Without ticks nothing is lost, but the ends disagree.
- **Rule 3 makes such setups on its own** (`late_first_by_resend`): a simultaneous start at 30% loss, a message every 10 min, a tick a day, 8 days.
  - In 4 of 10 seeds the first copy of one setup is incomplete, its re-send comes after the other session was answered, and the receiver marks the other session forgotten.
  - In each of those seeds 144 to 157 delivered envelopes are lost.
- **After the session has left A** (`late_first_after_left`): A starts Z, so X leaves at A and goes. X's copy, 5 days in transit, then reaches B. B marks Y and Z forgotten and sends in X: 61 lost B→A.
- **Both ends renewing** (`superseded_v3`, V2-1's case) makes it too. B's re-sent copy reaches A after A answered in A's own greater session. A marks that session forgotten, and the ends end in different sessions (0 lost within the run). With fix C and the guard: one more renewal, then both ends in one session.
- **The whole of `sessions_tests.py` under v3** with fix C and the guard (`sessions_compare.py v3`): no check of "nothing delivered was lost" fails. The failing checks are v1's own expectations (due at 1 000, C5, the lower-id exception), and the `finding_*` checks flip as they should.
- **Why `known` cannot tell these apart:** a late first setup and a peer that forgot with its clock behind look the same, with `known` = 0 and a smaller number.

Fixes tried, on all the cases above and V2-2:

| Version | Lost | Ends agree | Cost |
|---|---|---|---|
| orch (forgotten leaves) | 100 / 144–157 / 61 | no | — |
| A: a forgotten session stays until rule 2 | 0 | no | — |
| B: A, and the device that finds a forgotten session renews at once | 0 | yes | one renewal per finding |
| C: it leaves, and the device that finds it renews at once | 0 | yes | one renewal per finding |

- **Fix A** keeps every message, but each end sends where the other doesn't answer, so neither chain ends. There is no ratchet step either way, classical or post-quantum, for up to 2 000 envelopes. A guard is also needed, below.
- **Fix B and fix C** give, in every case: 0 lost, both ends in one session, one renewal per finding (also for a true forget).
- **Guard**, needed by A and B:
  - the session in use never starts to leave;
  - a forgotten session's number makes no other leave.

  Without it, in `late_first_after_left`, B's adopted X started to leave because Y and Z looked heard and greater. B had no session to send in: 61 messages were never sent (`NOSESSION`). With the guard: 0 lost, all sent.
- **Proposed:** fix C with the guard.
- `sessions.KNOBS`: `v3_forgotten_leaves`, `v3_renew_on_forget`, `v3_guard_in_use`.

### Q-SES-V3-2. A number just below 2⁶²
- A setup numbered 2⁶² − 5 is accepted.
- Every later number with that peer must be greater, so after 4 more sessions this device's setups are all malformed. No new session with that peer is possible again.
- Only a crafted setup, or a clock about 10¹¹ years ahead, gets there.
- Should a receiver also refuse a number far above its own clock (for example more than a year ahead)? Or should the sender stop?

### Readings v3 needs
- **Q-SES-V3-3. "After 32, 64, 128 … envelopes, or 10, 20, 40 … minutes up to a day".**
  - **Reference does:** cumulative from the setup's first emission. Copies go at the session's 32nd, 64th, 128th … envelope, or 10, 20, 40 … min after the first emission, with the step growing to one day and then a day each.
  - After a copy, the next step is the first not yet reached.
  - Other reading: the gaps double.
- **Q-SES-V3-4. Leaving, one at a time.**
  - **Reference does:** only with three live sessions; the smallest of those below a session heard in.
  - A fourth takes a leaving one first. "The newest" is the new one.
  - A message that opens in a leaving session doesn't stop it leaving.
- **Q-SES-V3-5. "Started or answered in"** means started by the peer, or a message from the peer opened in it. A session this device started that the peer never answered is never marked forgotten.

## M1b §3.7 as written (`66c37f1`, with the review `ce16955`; 2026-12-23)

The reference builds §3.7 rules 1 to 7 from the text alone. The sources are `claude/m1b-long-silence` `66c37f1` (§3.7, §6.4, §7.1, §7.3, §13.4; M5a §7.7) and its review on `claude/review-long-silence` `ce16955`, which changes when a forgotten session's 72 h begin and adds `HoldFull`.
- The code is `session/sessions.py`, wired into `session/harness.py`.
- v1, v2 and v3 are gone from the code (orch). Their findings stay above.
- The checks are in `session/sessions_tests.py` (0 failures).
- The measurements are in `session/sessions_attacks.py`.
- The §13 scripts of the cases are written by `session/sessions_scripts.py`.
- Each reading the text leaves open is a knob in `sessions.KNOBS`, named after its question below.

### Q-SES-F-0. `skip_limit`: the sum on `claude/m1b-long-silence` is a transcript without rule 5
- **22 of the 23 scripts** give the sums on `claude/m1b-long-silence`.
  - These include the four scripts where rule 4 sends copies: `burst_reversed` (2), `one_sided_burst` (3), `setup_resend` (1) and `skipped_expiry` (1).
  - So F's layout, the numbers and the copies agree with the patched harness that made the sums.
- **`skip_limit` differs.**
  - With rule 5 switched off in the reference, its transcript gives exactly the sum on the branch.
  - With rule 5 on, the difference begins at **script line 2026**. That is A1's 1 999th `send` after the setup: F and 1 999 envelopes make `PN + Ns` = 2 000, so §3.7 rule 5 and §13.4 ("plus the setups that §3.7 asks for (rules 4 to 7)") send that envelope in a new session.
- **The review** (`ce16955`) changes none of the 23 transcripts: no script fills a hold, and no script forgets a session.

### Losses that remain (measured; not settled)

#### Q-SES-F-L1. Copies go only with an envelope, and the held envelopes go after 72 h
(`sessions_attacks.py q_ses_2`, the case of Q-SES-2.)
- A renews; its setup and the 3 envelopes after it are lost, and the next 5 envelopes arrive and are held at B. B answers in the old session, and A sends 5 more in the new one.
  - If A writes again 11 min later, that envelope carries a copy: 0 lost, and the ends agree.
  - If A writes again only after 4 days (ticks daily), the copy comes after B's tick has deleted the held envelopes (72 h): **10 lost**.
- Nothing else sends the setup again: §13.4 has no automatic traffic. In the product, a receipt of B's answer would carry the copy, but only with receipts on.
- **The same in V2-1's script** (`docs/spec/m1-scripts/s37/v2_1.hps`): B's renewal, superseded by A's. B writes 3 times within 6 min, too soon for a copy by time, then nothing for 4 days: **20 lost** B→A. The attack (`sessions_attacks.py v2_1`) writes every 11 min, and loses nothing.

#### Q-SES-F-L2. A device that mostly reads, behind loss, loses what it writes after a late setup
(`only_reads_lossy_late`, orch's case of the review.)
- Y, B's session, is in use at both ends. A's first setup X reaches B late, with `known` = 0, so Y is forgotten at B and B renews with its next envelope.
- Loss from B to A is 70 %. A writes every 10 min, with a tick a day, for 10 days.

  | B writes every | Seed | B→A delivered | Opened | Lost | Ends agree after 10 days |
  |---|---|---|---|---|---|
  | 8 h | 700 | 9 | 9 | 0 | yes |
  | 8 h | 701 | 8 | 0 | **8** | no |
  | 24 h | 700 | 3 | 0 | **3** | no |
  | 24 h | 701 | 3 | 0 | **3** | no |
  | never | both | 0 | 0 | 0 | no |

- **A→B loses nothing** (1 444 of 1 444). The review keeps Y at B: its 72 h don't begin, since A is heard in no greater session that it hasn't forgotten.
- **Why B's messages are lost:**
  - B's renewal Z gets its copies only with B's own envelopes, and the time step doubles up to a day.
  - At 30 % delivery, a 19-fragment setup needs many copies. A drops the incomplete object 72 h after its first fragment, and with it the fragments gathered so far.
  - B's envelopes in Z wait at A for at most 72 h.
- Before the renewal, B's messages went in Y and 30 % of them opened. Rule 7 says nothing more is sent in Y, so B is cut off from A until Z gets through.

#### Q-SES-F-L3. 64 objects that are never completed block every setup to that device for 72 h
(`objects_never_completed`, orch's case of the review.)
- B1 holds 64 incomplete objects; here they are 64 setups of A2, each without its last fragment.
- A1 then starts a session and sends 40 envelopes in 80 min. Its setup and every copy are `HoldFull`.
- After 72 h, B's tick drops the 64 objects, and in the same tick A1's held envelopes, which arrived minutes after them.
- A1's next copy then completes the session: **39 of 44 lost**.
- **Who can do this:** anyone who can hand B envelopes, a carrier included. Fragments are not authenticated before the object completes, so `FRAGMENT_OBJECTS_MAX` can't be counted per sender.
- `HoldFull` lets the same bytes come again, but only setups come again. Ratchet envelopes are never sent twice.

#### Q-SES-F-L4. Every fragment lost for a long time
(`q_ses_4_copies_lost`.) If every fragment from A to B is lost while A sends 4 200 envelopes (11 copies, two renewals), 1 203 envelopes are `HoldFull`, beyond `HELD_ENVELOPES_MAX`, and lost.
- Only a selective loss does this. A carrier can do it, since the type byte (offset 1) is in the clear.

#### Q-SES-F-L5. The five: random runs
(`random_runs`, 181 runs.) Each run lasts 2 to 4 days, with a tick a day.
- **Links:** each direction has its own loss (0 to 40 %) and its own delay (1 s up to 30 s, 1 h, 6 h or 20 h).
- **Extra setups and forgets:** 0.2 % of messages are followed by an extra setup, and 0.05 % by a forget and a new setup.
- **The end of a run:** a day of loss-free chat, one message each way every 15 min, then a tick, so that copies already due get through.
- **Results:**
  - 40 runs lose something.
  - In 39 of them, every lost message was sent in a session that one end had forgotten. A device that forgets can't open what is still on its way in its old sessions, and a sender that forgets stops sending its copies.
  - **One run (124) loses 3 messages to the rules:**
    - A1→B1 has delays up to 20 h and no loss; B1→A1 has 40 % loss and delays up to 1 h.
    - Within 15 h there are four extra setups (A once, B three times) and one renewal of rule 7.
    - At 33.55 h, B's sixth session takes the place of the smallest leaving one at once. That session started to leave only 5.6 h earlier.
    - A sent 3 envelopes in it at 15 to 18.7 h. They arrive at 34.1 to 34.7 h and are lost.
  - This is the case the text names under "Why five". A session deleted at once, rather than after its 72 h, loses what is on its way.
- **An earlier version of the `forget` verb** also dropped held envelopes and fragments, but kept `seen_envelope`. Later copies of a setup were then taken as duplicates, and the setup could never complete (runs 20, 93, 168). The verb now drops only the sessions and `session_number` (Q-SES-F-9).

### What holds (0 lost)
- **Q-SES-1:** a first chain of 2 000, then 50 more and one 11 min later.
- **Q-SES-3:** both renew in lockstep with a 2 h delay, then a 30 s one. The sessions in use changed once.
- **Q-SES-4:** the renewal's setup lost, then 1 500 more envelopes; the copies at 32 … 1 024 get through.
- **V2-1:** a superseded renewal.
- **V2-2:** a peer that forgot, with its clock right, a year ahead before, or set back 30 days.
- **The late first setup**, deterministic, with and without ticks.
- **A simultaneous start at 30 % loss** over 8 days (10 seeds; two of them have a forgotten session and a renewal), and X's late copy after X left A.
- **`sessions_tests.py`:** 30 % loss, delays of 1 min to 6 h, both renewing at once with fixed delays of 1 s, 30 min and 2 h, six weeks of rest, B who only reads, B who writes but gets nothing.
- **The exact limit:** the last envelope before a renewal comes with 1 998 missing (`PN` = 1 000, `Ns` = 1 000) and opens.

### Readings the text leaves open
- **Q-SES-F-1. Rules 3 and 7 at F.** §3.4 step 8 applies "rules 1, 3 and 7" in that order.
  - Under rule 3 first, a session that rule 7 is about to find forgotten still counts as "a session the peer was heard in", and can make another one leave. That goes against "a session the peer has forgotten (rule 7) makes no other one leave".
  - Example: A's own unanswered S1 (5), S2 heard (10), and the peer's new S3 (20) with `known` 3. Rule 3 first makes S1 leave as well as S2; rule 7 first keeps S1.
  - **Reference does:** the order as written. `KNOBS["rule7_before_rule3"]`.
- **Q-SES-F-2. "Below a session the peer was heard in"** (rule 3): does a retired or leaving session the peer was heard in count?
  - **Reference does:** yes. Heard is what happened, not the state.
- **Q-SES-F-3. "Has carried an envelope after F"** (rule 4): does the envelope about to go count, as it does for `32 · 2ᵏ`?
  - **Reference does:** yes.
  - It decides whether a setup line more than 10 min old gets its copy with the first envelope or the second. The 23 transcripts are the same either way.
- **Q-SES-F-4. "Has passed"** (rule 4): `≥` or `>`.
  - **Reference does:** `≥`, as the old `SETUP_RESEND` ("at least"). The 23 transcripts don't decide it.
- **Q-SES-F-5. "Not of the greatest one that the peer was heard in"** (`SESSIONS_HELD_MAX`): of the five held, or with the new one counted? A session the peer started is heard at once, by F.
  - **Reference does:** of the five held.
- **Q-SES-F-6. Flags of a Setup** (§7.1).
  - **Reference does:** rejects bit 1 (`resend`) and bit 2. Accepts `self_sync` only with content, from an own device.
  - "A Setup without content … needs neither" can also mean that either value is allowed.
- **Q-SES-F-7. When a forgotten session's 72 h begin** (review): "once the peer was heard in a greater session that it hasn't forgotten".
  - **Reference does:** checks this at every tick that counts. The state (§5.10, version `0x03`) has no mark that they began.
  - The two readings differ if that greater session is itself forgotten later: latched, the count goes on; checked at each tick, it stops.
- **Q-SES-F-8. Rule 7 and the setup that arrives.** "a session held here" includes, read literally, the new session itself, whose `known` is always below its number.
  - **Reference does:** leaves it out.
- **Q-SES-F-9. Verbs.** §13.2 has no line for a newer prekey, a peer that forgets, or a device's clock.
  - The scripts of `newer_prekey` and `v2_2_*` use the reference's verbs: `prekey`, `prekey_delete`, `forget` and `clock` (`session/README.md`).
  - What `forget` drops is the reference's reading of "removing and adding a contact again": the sessions and `session_number` (M5a §7.7). It keeps held envelopes, pending fragments, `seen_envelope` and `seen_setup`, since none of them is a contact's.
  - If `seen_setup` went too, a later copy of an old setup would make the forgotten session again.
- **Q-SES-F-10. 2⁶² with a renewal owed.** "no session is started and the old one goes on". After rule 7, though, the old ones are forgotten and leaving: nothing more is sent in them.
  - **Reference does:** the renewal stays owed, and the device sends in the greatest session that isn't retired, if any; otherwise `NOSESSION`.
- **Q-SES-F-11. The time of the last copy** isn't in the state of §5.10 (`carried` and `step` are). After a restart, from when does the time count?
- **Q-SES-F-12. `HoldFull`.**
  - **Reference does:**
    - a fragment of an object already pending always finds room; only a 65th object is refused;
    - a chunk is refused once 1 000 chunks are held, over all content ids, even one that would complete a pointer already there.
- **Q-SES-F-13. "A message of its peer device opens in another one"** (rule 2): is F, when the peer starts a new session, such a message?
  - **Reference does:** yes. The older sessions then start their count.
- **Cost, not a loss.** After a simultaneous start, the smaller session's starter never hears the peer in it. Its setup therefore goes again, the time step doubling to a day, until rule 2 retires it after 8 counted days, although the peer holds it already. That is about 7 copies of 19 fragments.

### Orch's rulings on the above (2026-12-23, after `3065c7b`)
- **Readings:**
  - F-1: rule 7 before rule 3.
  - F-2: a retired or leaving session counts.
  - F-3: the envelope about to go counts.
  - F-4: `≥`.
  - F-5, F-6, F-8, F-10 and F-13: as built.
  - F-7: checked at each tick.
  - F-9: the reference's verbs are fine, with `forget` as it is now.
  - F-11: the time of the last copy is stored with the session.
  - F-12: a chunk whose pointer is already here always finds room.
- **Built:** the knobs of `sessions.py` follow the rulings, and `harness.py` gives a chunk room when its pointer is there.
- **`skip_limit`** gets a header line `rule5 off`. The reference reads it now; every other script runs with all rules on.
  - The header line moves every record's line number, so the sum on `claude/m1b-long-silence` can't match the new script.
  - Without the line and with rule 5 off, the reference gives that sum exactly.
- **Losses:**
  - L1 and L2 get a rule each (below, tried as proposals).
  - L3 gets a share per link, on a branch of its own.
  - L4 and L5 are recorded.

### The proposals for L1 and L2, measured (`KNOBS["copy_by_itself"]`, `KNOBS["object_age_from_last_new"]`; off until the text comes)
What each proposal does, as built:
- **L1:** at a tick, a copy goes by itself once its time has come (`SETUP_RESEND · 2ᵏ`, at most a day), if the session carried an envelope in the last 72 h. Peer devices go in `(account, device_id)` order, the smallest number first.
- **L2:** an incomplete object's 72 h count from its last new fragment, rather than from its first.

With both on, none of the 23 transcripts changes. (`sessions_attacks.py proposals`, `gone_for_good`, `proposals_random`.)

| Case | Off | On |
|---|---|---|
| L1: A writes again 4 days after a lost renewal setup | 10 lost | **0** |
| L1: A writes again after 11 min | 0 | 0 |
| L2: B writes every 8 h (seeds 700, 701) | 0, 8 lost | 0, **1** |
| L2: B writes every 24 h | 3, 3 lost | **2, 3** |
| L3: 64 objects never completed | 39 lost | 39 |

**L2 stays.**
- At 70 % loss, a 19-fragment setup needs about 10 copies. With the time step capped at a day, that is about 10 days, and B's own daily message already carries one copy a day.
- With the new count, the object at A does gather its fragments over those days.
- B's envelopes, though, wait only 72 h at A: they are lost before the setup completes.

**The cost** of L1's rule: B is gone for good from the start, A writes a burst and then nothing for 10 days.

| A's burst | Sessions | Copies with the burst | After it, ticks every day / hour / 10 min |
|---|---|---|---|
| 1 | 1 | 0 | 3 / 9 / 9 |
| 300 | 1 | 4 | 3 / 5 / 5 |
| 2 100 | 2 | 8 | 5 / 10 / 10 |
| 8 100 | 5 | 26 | 11 / 19 / 19 |

- The last copy goes 64 to 72 h after the last envelope, then none. So one message to a peer that is gone costs up to 9 setups, 171 fragments, over 3 days.
- **Q-SES-F-14.** "When its time has come": at a tick, or at that moment? The product has a timer, the harness only ticks.
  - **Reference does:** at a tick. How many copies go depends on how often ticks come.

**The random runs** (181) with both proposals on, and the rulings above: 3 runs lose something outside a forgotten session.
- Run 99 (1): its sender forgot the session.
- Run 124 (3): L5.
- **Run 83 (5) is new, and comes from ruling F-1, not from the proposals.** With rule 3 before rule 7 it loses nothing (it lost 1 with the proposals off as well, sent in a session that was forgotten).

#### Q-SES-F-L6. Random run 83: L5 again, not a forgotten session taken too early (corrected)
- **The first account was wrong.** It said 1c44's 72 h hadn't begun. In fact de61, the peer's setup that made 1c44 forgotten at 24.28 h, is greater, heard and not forgotten, so 1c44's 72 h began at once.
- At 34.87 h, B's sixth session takes the smallest leaving one, 1c44. It has been leaving for 10.5 h, and no tick has counted on it yet.
- A sent 5 envelopes in 1c44 at 16 to 19 h. With delays up to 20 h, they arrive at 35 to 38 h and are lost. This is the same loss as run 124: a session deleted at once while envelopes in it are still on their way.
- **Why it appears only with rule 7 before rule 3 (F-1):** the order changes which sessions are leaving at that moment.

**Orch's proposal** for the choice under `SESSIONS_HELD_MAX`: a forgotten session whose 72 h haven't begun doesn't count as leaving; take the smallest leaving one whose 72 h run, else the smallest of the others, never the greatest heard in, nor the one in use before the new one. **Variant b:** in that second step, forgotten ones whose 72 h haven't begun go last. `KNOBS["held_max"]` is "text", "a" or "b". 181 random runs, with every ruling so far and both rules for L1 and L2:

| Choice | Runs losing outside a forgotten session | Messages lost, all runs |
|---|---|---|
| text | 3 (83: 5, 99: 1, 124: 3) | 1 173 |
| a | 3, the same | 1 173 |
| b | 3, the same | 1 173 |
| text, but the leaving one heard in longest ago | 83 and 124 still lose | — |
| **text, `SESSIONS_HELD_MAX` = 6** | **1 (99, whose sender forgot)** | **1 166** |

- **a and b change nothing**: the same runs lose the same messages in all 181. In 83 and 124 the session taken had its 72 h running, so a and b take it too.
- **Every choice among the leaving ones loses in 83 and 124:** A had sent in each of them within the last 20 h.
- Six held cures both, and no new loss appears in the 181. The cost is one more session per peer device, with up to `SKIPPED_PER_SESSION_MAX` keys.

**Ruled by orch on 2026-12-23:** `SESSIONS_HELD_MAX` = 6, with the choice as the text has it. It is now the default in `sessions.py`, and the variants a and b are gone from the code; their results are in the table above. `sessions_tests.py` checks the held maximum from the constant.

## M1b §3.7, the final text (`3839767`, 2026-12-23)

Built from the text's differences to `ce16955`. `sessions_tests.py`: 0 failures. My 16 scripts give the same sums as before this build (`q_ses_2` and `v2_1` differ from the copies last written into `m1b-37-scripts/`, but those were older than the committed code, which gives today's sums too).

**What the build changed**
- Rule 4 by itself: the copies go at the **end** of the tick, after everything it deletes; by peer (`account_id`, `device_id`), the smallest number first. A clock read earlier than the last envelope starts the 72 h again at that reading.
- §6.6: a chunk whose pointer is here finds room only if its `index` is below the pointer's `count`.
- §6.4: an incomplete object's 72 h count from its **first** fragment again (`object_age_from_last_new` off; it comes later with the share per link).
- §3.4 step 8: rules 1, 7 and 3 in that order, so the held maximum (rule 3's) now comes **after** rule 7: `KNOBS["held_max_after_rule7"]` (Q-SES-F-15).

**Already as built:** a `tick` line's copies numbered as `<ref>`; `HoldFull` as a `RECV` result; `rule5 off`; a `Setup` with `resend` or `forward`, or `self_sync` without content, is `Malformed`; a fragment of a pending object always finds room; "below a session the peer was heard in" counts retired and leaving ones; the held choice among those held without the new one; the renewal still owed, with the greatest session that isn't retired used, while no number can be had; F counting as the message that starts the others' days.

### Q-SES-F-0, again. `skip_limit`: the branch's script lacks the line
- §13.2 says `skip_limit` carries `rule5 off`, right after `now`. `docs/spec/m1-scripts/skip_limit.hps` on `3839767` doesn't have it, and the sum there (`6092e38d…`) is still that of the script without the line, run with rule 5 off.
- With the line, every line number moves by one: `3d1befa0…`. The other 22 sums are those on `3839767`.

### Q-SES-F-15. The held maximum after rule 7: a session that rule 7 has just made leave makes room first
- **What the text says:** §3.4 step 8 applies rules 1, 7 and 3 "in this order". The held maximum is under rule 3, and takes "the smallest leaving one if there is one".
- **Consequence:** a session that this very `F` shows forgotten is leaving by then, so it can be the one deleted at once. Before, the new session took its place first, and the forgotten one only started its 72 h.
- **Test:** `t_held_max_after_rule7`. A holds B's session Y, heard, the smallest, and five of its own that B never got, so none is leaving. B forgets and sets up anew. Y goes at once; with the old order the smallest of A's own went. The test fails with the old order.
- **When it matters:** only with six held, none leaving but the forgotten one. In a late first setup the session that looks forgotten is the one the peer still sends in. Its envelopes still on their way would be lost; older leaving ones go first, though, so it needs that no other one is leaving.
- **Measured:** the 181 random runs give exactly the same per-run losses as the six-held row of the table above: 1 run outside a forgotten session (99, 1 message, its sender forgot), 1 166 in all, with the object-age switch on or off. Run 99 alone was also run with `held_max_after_rule7` off and with the old tick order: the same 76 lost (75 in a forgotten session).
- **Reference does:** the text.

## M1b §6.3, §6.4, §6.6: shares and what is held (`claude/m1b-fragment-shares` `f224c451`, 2026-12-24)

Built from the text's differences to `3839767`, with the lines of `m1-scripts/s6` (`deliver … via`, `deliver_changed`, `pieces`, `pending`). Scripts run from `git show`, as the worktree's branch doesn't have them. `sessions_tests.py`: 0 failures, with five new tests (`t_fragment_shares`, `t_draw_mapping`, `t_object_id_mismatch`, `t_chunks_count_once_they_open`, `t_author_limit`); the old `t_chunk_room_by_count` is gone with the rule it checked. The 39 earlier transcripts don't move (`skip_limit` as on `f224c451`, with its line).

**Built:**
- the shares: 16 per bringer, 64 in all, the draw;
- 72 h from the last new fragment (`object_age_from_last_new` on);
- an object whose `object_id` doesn't fit: dropped, `Malformed`, its fragments unseen;
- the chunks of §6.6: open with the pointer, 4 per index and 1 000 without it, the author's 768 KiB, the times, `CONTENT_OBJECT_MAX_LEN`;
- no setup copies to an own device, neither with an envelope nor by itself.

### Q-FS-1. The draw: is it made when only one object may go?
- "Which one goes is drawn, and only then is anything drawn." With a single candidate, `x mod W` always picks it, but whether the 8 bytes are taken changes everything the device draws later.
- **Reference does:** draws, whenever one has to go. Neither script has a single candidate.

### Q-FS-2. A new fragment that nobody is known to have brought
- "The bringer's of its last new fragment" would make the object nobody's. "An envelope of which nobody knows who brought it takes no share" can also mean that nothing changes.
- **Reference does:** the owner stays. Not in the scripts.

### Q-FS-3. One bound account's object, a new fragment over another account's bound link
- The text protects a bound object only against "a link that isn't bound".
- **Reference does:** it moves to the second account, unless that account's share is full. Not in the scripts.

### Q-FS-4. "One that didn't come over a bound link"
- **Reference reads:** its current owner isn't an account. The alternatives are its first fragment, or any of its fragments.
- An object first brought by a link and taken over by an account counts as bound. Not distinguished by the scripts.

### Q-FS-5. A pointer for a content that is pending already
- **Reference does:** keeps the first and ignores the second. The text is silent; not in the scripts.

### Q-FS-6. Do held ratchet envelopes that expire leave `seen_envelope`?
- §6.3 says "what was held and went unused", then names only fragments and chunks.
- **Reference does:** expired held envelopes (§6.5) stay seen, as before.

### Q-FS-7. A completed setup that is refused
- M5a §2.5 step 6 deletes its fragments' `seen_envelope` entries. M1b §6.4 says only "deleted, whatever the result".
- The harness doesn't unsee them; no script has a refused setup.

### Q-FS-8. Wording, not a rule
- **"A pointer never goes because of a chunk"** (§6.6) stands next to the author's limit. Under that limit an author's new chunk can make that author's older pointers go. Read as "because of a made-up chunk", the two agree.

### Q-FS-9. The scripts' comments against the text
- **`pending_draw`, before line 94,** says "the contact takes over an object of link 1". The lines bring a new object over link 9, then 3 pieces of it over account `c3`, whose share is full: by the text it takes over nothing, and the object stays link 9's. The text is built.
- **After the 72 h tick,** both `pending` lines give 0. Every object's last new fragment is 72 h + 2 ms or more before the first tick, so the second tick shows nothing new.

### Q-FS-10. Cheap ways around the limits
- **Taking over an object.** An object belongs to the bringer of its last new fragment. A carrier that has one fragment of a stranger's setup which the device lacks (it carried a copy, say) delivers it over its own link, and the setup is in its share.
  - From then on each new object of its own, with its share full, draws among its 16. With 15 single fragments of its own and the setup at 12 fragments, that is 60 060 / (15 × 720 720 + 60 060) ≈ 1/181 a bundle.
  - Without the takeover a single link can't touch another link's object at all, unless all 64 are taken.
  - Cheap fixes: move an object only to a bringer that has brought more of its fragments than its owner; or keep the first bringer.
- **More links.** The share is per link when no account is bound. An attacker with 4 links fills all 64, and from then on every object that isn't bound is in the draw. How cheap a link is, M3/M4 decide; the reference can't measure that.
- **Chunks.** 1 000 made-up chunks of made-up contents fill the room for chunks without a pointer, and 4 per index preempt one content. Both only delay: once the pointer is here, made-up chunks are undecryptable and the real ones come again (§6.3). This is as the text says.

**Sums of the two scripts** (reference, 2026-12-24):
```
9e4217ed8b250f5a44df34f53a2c9b552fc78b227ee82cfae38a66888020726b  pending_draw.hpt
b2ff2f6728a6877caae1a97f6817dbd6573c3bf1aa8c3f9e992d3242f4184919  made_up_chunks.hpt
```

### Orch's rulings on Q-FS-1 to Q-FS-10 (2026-12-24), and the check for Q-FS-6
- Ruled: pending contents go by (author's account, `content_id`) (Q-FS-5); an object belongs to whoever brought most of its different fragments (Q-FS-2/3/4/10a); the 8 bytes are taken with a single candidate (Q-FS-1); an expired held ratchet envelope leaves `seen_envelope` (Q-FS-6). The build waits for orch's new text.
- **Q-FS-6, checked first.** With `KNOBS["held_expiry_unseen"]` on, none of the 41 transcripts moves (the 23, my 16, and the two of `m1-scripts/s6`). Orch: keep it; it is on.
- **Q-FS-5, withdrawn by orch** after this note, checked in the code: pending contents stay keyed by `content_id`.
- **Q-FS-5, the note.** A pointer never carries `content_id`: both ends derive it from `CK` (§7.1, C4). So a contact can't make a pointer for another author's `content_id` without that content's `CK`, a 128-bit preimage. Only the author and the recipient account's devices hold it. The ruling costs nothing and is defence in depth, but by the text the hole isn't there.

### Q-FS-11. What a contact can do as a carrier (orch's question, 2026-12-24)
A contact knows the receiver's address key set, so it can compute every tag and tell which device each bundle it carries is for (M5a §5.5). In the clear it sees:
- an envelope's type;
- a fragment's `obj`, `object_id`, `index`, `count` and `total_len`;
- a chunk's `content_id`, `index` and `count`.

**A. One made-up fragment per copy keeps a setup out for good (measured).**
- §6.4 keeps the first data for an `(object_id, index)` and drops a later one that differs. A carrier that sees a setup go by delivers, ahead of it, one fragment with that `object_id`, an index the receiver lacks, and other data. The real one is then dropped, the object completes with the made-up one, its `object_id` doesn't fit, and everything leaves `seen_envelope`. The next copy (the same bytes) meets the same.
- On the harness: a setup and 8 copies, each preceded by one made-up fragment, opened no session at all; without them it opens at once. It costs 1 bundle per copy, so at most 9 in the 3 days after the last envelope.
- So "a made-up fragment among a setup's own costs one try of that setup, not the setup: the copies complete it" (§3.7, "What can still be lost") doesn't hold against a carrier that repeats it. Any carrier that sees the receiver's tag in the bundle can do it, a stranger too; a contact needs no postage over a bound link.
- **Ways out:**
  - keep up to 4 different data per index, as §6.6 does for chunks, and at completion try the combinations whose `object_id` fits, up to a bound (each try is one derivation over at most 25 KB);
  - or authenticate each fragment, which is a wire change: e.g. the last fragment, or `object_id`, covering a hash per fragment.
  - The first makes the attack cost a fake for each alternative the bound allows, not stop it.

**B. Four contacts can keep every unbound fragment object out, for half a year.**
- What came over a bound link never goes for a stranger's. With all 64 taken by bound objects, a new unbound one finds no room.
- An object lives 72 h from its last new fragment, and one of `count` 64 can be renewed 63 times, one new fragment each 72 h: about 189 days.
- So 4 contact accounts, 16 objects each, keep every setup and contact request over a relay out of that device, at 64 bundles per 72 h over their own bound links. The router gives a refused one again only "once there is a free place", which never comes.
- One contact alone takes 16 of the 64 for as long.
- **Ways out:** bound objects together at most 48, so 16 always stay for strangers; and/or a whole life per object, e.g. at most 2 × 72 h from its first fragment.

**C. Sizes and kinds in the clear (privacy, any carrier; a contact can name the receiver).**
- A chunk's `count` gives every long content's length to 370 B. Padding `count` to classes (powers of two, made-up chunks) would hide it, at the price of more chunks.
- A fragment's `obj` and `count` tell a contact request (`0x02`) from a session setup (`0x01`): "a device of B gets a contact request now", "B starts a new session with somebody".
- Copies with an envelope go at its 32nd, 64th, 128th … envelope. So the same setup bytes seen again tell a carrier how many envelopes the sender has put into a session that is still unanswered.

**D. Delay only, as the text says.**
- 1 000 ratchet envelopes that open nothing fill the held store for 72 h: envelopes that come before their setup wait, then come again.
- 1 000 made-up chunks of made-up contents, or 4 per index, delay chunks that come before their pointer.

**Orch on Q-FS-11 (2026-12-24):**
- A and B are real.
- B: objects that accounts own get at most 48 of the 64, and an object ends 144 h after its first fragment.
- A: orch proposes a wire change: fragment 0 holds the other fragments' hashes, and `object_id` is the hash of that list. Each fragment is then checked when it comes; before the list, up to 4 per index are held. The reference's view is in Q-FS-12.
- C goes to the owner as a privacy question. D stays as the text says.

### Q-FS-12. Orch's fragment list (the answer to Q-FS-11 A)
**It holds,** and nothing cheaper does without a wire change.
- Any scheme without one keeps a bounded number of different data per index. A carrier then sends one more fake than the bound, before the real one, at each copy: the real one finds no room, and the fakes stay until the object ends.
- With the list, the fakes go as soon as fragment 0 is here, and fragment 0 can be checked by itself.

**Holes to close in its text:**
1. **`object_id` must cover `obj`, `count` and `total_len`, not only the list.** Otherwise a copy of the real fragment 0 under another `count` (the header isn't covered), or any fragment that comes first with another `count`, fixes the pending object's shape. The real fragments are then dropped as not matching.
   - Fragment 0 is checked against `object_id` with its header.
   - Before fragment 0, hold by (`object_id`, `count`, `total_len`, `index`), or let fragment 0 throw out whatever doesn't match it.
2. **Owner and weight only from fragments that were checked.** "Whoever brought most of its different fragments" counted before fragment 0 lets a carrier bring fakes for 18 indices, own a stranger's setup, and then push it out with draws within its own share. The same goes for `n` in the weight.
3. **What found no room at an index must come again when fragment 0 comes** (§6.3), as chunks do with their pointer.
4. **The list must fit.** At 16 B a hash, one fragment of 393 B holds 24, so objects of at most 25 fragments. Today's setups have 19 and contact requests 24. Either cap `count` at 25, or let the list run over more fragments, each checked by the one before.
5. **An 8-byte `object_id` is now the only anchor.**
   - Making a fragment 0 with a made-up list and a given `object_id` is a second preimage of 64 bits, about 2⁶⁴ BLAKE3 calls: some 100 GPU-years. Done once, it serves every copy of that setup, since a copy is the same bytes.
   - Key confirmation would still refuse the setup, but it would never open. That is one setup per 2⁶⁴, so probably acceptable; a 16-byte id costs 8 B a fragment.

**Cheaper: per-fragment hashes of 12 B, and fragment 0 carrying data too.**
- A contact setup (7 184 B) then stays at 19 fragments: 18 × 12 = 216 B of list, 177 B of data in fragment 0, and 177 + 18 × 393 = 7 251 ≥ 7 184.
- 96 bits is ample for a second preimage within 72 h.
- A contact request (9 310 B) needs one more fragment at any hash length that is safe (25 instead of 24).
- `object_id` then covers the header fields, the list and fragment 0's data.

## M1b §6.7 the cover and §6.4 the fragment list (`claude/m1b-cover` `bfd061cc`, 2026-12-24, on paper, nothing built)

### Q-CV-1. The construction holds
- `K`'s input has a fixed length (1 + 32 + 16 + 8 B), so two different `(kind, secret, ctx, epoch)` never give the same input. The label is new. Kinds 3, 4 and 5 share the seed and are kept apart by `kind`.
- `s` and the stream make a deterministic SIV. 8 B are enough here:
  - a made-up cover passes with 2⁻⁶⁴ a try, and each try is a bundle with postage;
  - privacy is lost only when two different inputs get the same `s` under one key: about 2³² bundles under one device's day or one invite. Even then it shows only the exclusive or of two envelopes, which are ciphertext or a setup's public values.
- `s` covers all five tags, so nobody without the key can move an envelope into another bundle. Hops change on the way, so the header can't be covered, and needn't be.
- Two things for the text:
  - **the order of building:** tags, then the cover, then `bundle_id` (it is over the payload), then the postage;
  - **the order of taking it off:** nothing reads the envelope before `s` has matched. The text says this already ("before anything else").

### Q-CV-2. Orch's point 1: how the receiver acks copies that came under other days' tags
- **It doesn't, and it needn't.** Each bundle that arrives is acked with its own slot-0 tag, when it arrives: `ack = DERIVE(<new label>, ack_secret ‖ tag0, 16)`, `ack_commit = BLAKE3(ack)[0..8]`. BLAKE3's keyed mode wants a 32-byte key, and `ack_secret` has 16 B, so `DERIVE` is used rather than `MAC`.
- A copy of another day that reaches the device later is a `dup` for the session. It still gets its own ack at that time: today it is "answered from the ack table", which no longer works, because its commit is new. So the receiver keeps the `ack_secret` of what it consumed as long as `seen_envelope` (30 d). For fragments that is the 19 or 25 per-fragment secrets, or `S`. That is a storage change.
- Copies that never reach the receiver aren't acked and end by their expiry. Copies at a mailbox get acked when the device fetches them, so nothing waits 30 days for nothing. The cost is the spray copies of older days that today's single ack purges. **Measure it in the M2 sim (tx/msg) before deciding.**
- The sender still offers its own commits only after it has heard of them (M2 §4.3 c). So it never releases other days' acks either.
- **What is left:** a carrier that holds copies of two days can see both commits in the same offer once both are acked. That is a time correlation among hundreds of items in a filled filter, not today's equal slot 4.
- **Not only fragments.** A ratchet envelope built again on another day (M5a §5.4) has the same `mk`, so the same `ack_commit`, and slot 4 links the days in the same way. The fix has to cover every acked envelope.

### Q-CV-3. Orch's point 3 goes further: the header contradicts "What it does"
- **M2 §5.1 and M3 §5.4 disagree,** and which one is built decides whether the first claim of §6.7 holds:
  - M2 §5.1 gives fragments priority 0 and `SPRAY_COPIES_PRIORITY` (12), chunks priority 3, and ratchet messages 2 with 8 copies;
  - M3 §5.4 gives priority 2 and `SPRAY_COPIES` to all.
  - With M2's values, the header says what the cover hides.
- **Request and invite bundles:**
  - they use `postage_bits_for(kind)`. If that differs from 22 bits, a burst of 25 shows it in the leading zeros of their postage;
  - the invite bundle's expiry is the invite's (up to 7 d), not 72 h;
  - slot 0 of kinds 3 to 5 is the same tag for the whole life of the invite (epoch 0), so after one day boundary it marks invite traffic.
- **So** "not whether it is a message, a new session, a contact request or a piece of long content" needs the same header values for every kind of envelope, or else it should go, and the header fields should be listed under "What it doesn't do".

### Q-CV-4. A stranger who carries
- **What it sees:** tags, the header (Q-CV-3), how many bundles come at once and when, and slot 4 (Q-CV-2).
- **What it can't do:** make up anything that passes.
- **What it can still do:** bring again genuine bundles that it carried, for as long as the receiver keeps the key (`COVER_KEY_HOLD`).
  - They are `dup`, or they join their own object.
  - An unfinished object that ended has left `seen_envelope`. A stranger holding its fragments can make it pending once more: one object for each such old object it holds, which is not a lever.
- **One line for "What it does":** "Strangers can't make anything up; they can only bring again what they carried."

### Q-CV-5. A contact of the receiver
- It sees everything that was in the clear before (Q-FS-11 C), and it can make covers.
- **What holds against it:**
  - the list (§6.4);
  - opening chunks against their pointer (§6.6);
  - the shares, and the 48 places for accounts.
- **It still fills the held stores:** the 1 000 ratchet envelopes that open nothing (§6.5), and the 1 000 chunks without a pointer. That is delay only, as Q-FS-11 D says, but these stores have no shares, and after the cover only `tag_key` holders reach them.
- **Junk sent over relays** counts in the relays' shares, not the contact's. So §6.4's cost table is now the contact's table: about 260 bundles an hour to keep 9 in 10 setups out.

### Q-CV-6. A blocked contact, and a revoked own device
- **Which epochs of an old set are in the table?** "For each of its keys and every epoch from `COVER_KEY_HOLD` back to 3 ahead" reads as: today's tags of the old set too, for 31 days after the block. Then the blocked contact can make covers that pass, under the old set's tags of today, for 31 days. Two readings:
  - **(a)** an old set's rows stop at the rotation's epoch + `AKS_OLD_LISTEN` (4). Each row still lives 31 days after its own day, for what waited at a mailbox. The cost: a contact that is still on the old set more than 4 days after the rotation, and whose bundles reach the device only through slots 1 to 3, is lost. Before the cover those bundles opened.
  - **(b)** the old set's rows run to 3 ahead for the whole 31 days. The blocked contact has 31 days.
  - **The reference's view:** (a) for a block and a revocation, since those are the rotations that are about the holder of the old key. It needs orch's word on whether a contact that late still reaches the device another way.
- **Orch's point 2 (finished rows of the tag, `k_s` and `k_e` for each day, each deleted 31 days after its day): agreed.** With (a) the rows also say exactly which tags of an old set still open.
- **Is a blocked account's link still bound** (M4 §15.15)? If it is, its objects take places among the 48 for accounts. The proposal: it counts as a link, like a stranger's.
- **A revoked own device** is in the same class as a blocked contact. It also uncovers what goes to an own device that is behind, until that device confirms (the M5a §4.3 residual, now with the type visible to it).

### Q-CV-7. Somebody with a public link
- With the link, anybody can take the cover off and make covers for requests (`0x14`) and the invite bundle (`0x15`). Replies to a single-use link can be uncovered by anybody who has the link; replies to a reusable link only by the two ends.
- **Requests share the 64 places with setups.** With a public link, anybody can make request objects that pass the cover (a random `object_id`, one fragment each), over any relay. They take strangers' places, and §6.4's table then holds against setups at the inviter as well, for as long as the invite lives.
  - **The proposal:** `0x14` and `0x15` get places of their own, so that a holder of the link can reach only requests.
  - The same goes for a joiner, which listens on `invite_tag` for `0x15`.
- **Single-use links: why not a random `reply_key` too?** The field is there, and the requester knows it. Otherwise anybody who saw the link, in a chat log or a screenshot, takes the cover off the reply and can make covers under the reply tag. This holds unless something needs the reply tag before the request goes.
- **Wording:** M3 §5.6 sends the invite bundle on the mesh under `invite_tag` too, so kind 3 is "requests and the invite bundle", and kind 5 is the LAN only.

### Q-CV-8. The list: can a setup still be kept out?
- **Its integrity holds:**
  - once fragment 0 is here, nothing made-up stays;
  - a second fragment 0 with the same `object_id` costs 2⁶⁴ hashes, and a second fragment with the same `h_i` 2⁹⁶;
  - fragment 0 checks itself.
- **Who can try at all:** strangers can't (the cover). That leaves contacts of the receiver and, for requests, holders of the link (Q-CV-7), at the costs of Q-CV-5.
- **New: before fragment 0 comes, a setup is split by bringer.**
  - Over `k` links it is `k` unchecked objects, each with few fragments: `k` places and `k` candidates, each of high weight.
  - Example: 19 fragments over 4 links, about 5 each, weigh 4 × 144 144. One object of 19 weighs 45 045. So a draw hits a part of it about 13 times as often (a model, not a run).
  - A part that goes leaves `seen_envelope`, and a copy brings it back. But the cost table was measured with one object per setup.
  - **Either measure it again with the split, or let an unchecked part weigh by the number of different indices of all parts of its (type, `object_id`) together.** The second is harmless: a contact that adds its own pieces under the real id only makes the setup less likely to go.
- **Ownership: "whoever's brought most of its fragments that fit".** Count only the copy that is kept for each index (the first that fit)?
  - If duplicates count, a contact that carried most of the fragments can deliver its copies again after the others, take the object over, and then push it out by draws within its own full share.
  - With the kept copy only, it owns what it really brought first, and pushing that out is no more than not carrying it.
- **For the transcripts:**
  1. **The order of the checks on fragment 0:** parse (type, `index`, `count ≤ 33`, `count = 1` for `0x16`), then `object_id`, then `count` against `total_len`, then the padding when `count = 1`. Say each one's result, and whether it is seen. Does a `Malformed` fragment 0 that fits its `object_id` end the unchecked parts?
  2. A fragment `i ≥ count` of a checked object: `undecryptable` (it doesn't fit the list). Say so.
  3. A fragment 0 that ends `k` unchecked parts makes one object of them: no draw, since the number falls. One with no parts is a new object, under the shares and the draw. Say so.
  4. When parts end and their fragments leave `seen_envelope`: which records, if any?
  5. "The checked one before unchecked ones" in the draw's order can't happen: once fragment 0 is here, a fragment is compared with the list at once, and no unchecked part of that (type, id) is left or made. This is wording only.

### Q-CV-9. Sizes add up; places that still have the old numbers
**Checked:**
- 9 + 76 + 315; 21 + 379 with 363 B of data; 13 + 387 and 10 + 390, all 400 B;
- `count = 1 + ⌈(len − 387) / 378⌉`, at most 12 483 B;
- 7 176 B in 19 fragments (7 191 B, 15 B to spare); 9 326 B in 25 (9 459 B); 7 185 B in 19 (6 B to spare); 266 B in 1;
- 7 184 − 8 = 7 176; 9 280 − 8 + 24 = 9 296; 9 310 − 8 + 24 = 9 326;
- the longest text 282 − 32n − 8p, typical 242;
- the request body 936 B, and every offset in it;
- 72 + 408 = 480.

**Still old:**
- **HLD §17:** `FRAGMENT_DATA_LEN` 393 and `CONTENT_CHUNK_DATA_LEN` 370 are HLD §17 constants. Changing them needs the owner and an HLD change in the same commit (CLAUDE.md).
- **M1b:**
  - line 5: 7 184 and 9 280 B;
  - §3.2 step 12: "its 408 B envelope `F`";
  - §3.3 gives `F` 400 but keeps the sizes 2 751 and 4 847 B. Either keep suite `0x01`'s table at 408 as history, or change the sizes;
  - §5.8 step 2: `C_b[310 .. 322]`, now `[303 .. 315]`;
  - §5.8 step 5: `306 − 32 n − 2`, now 299;
  - §10's setup parts: fragments of 393 B, `F` 408;
  - the outbox `CHECK (length(envelope) = 408)`: 400, since it is stored without its cover. The same in M1a line 439.
- **M2 §5.1:** "the 408 B envelope" three times; `ToSession { envelope: [u8; 408] }`; and its priorities (Q-CV-3).
- **M5a:** `SETUP_CONTACT_LEN` is 7 184, now 7 176, so `ReintroAnswer` is 7 213 B, not 7 221. M4c's 9 310 B and 24 bundles can stay as history.
- **`INVITE_BUNDLE_MAX` (7 200 B)** is more than 19 fragments hold (7 191 B). That is fine only if the decoder takes exactly 7 185 B.
- **`COVER_KEY_HOLD` (31 epochs) is longer than `seen_envelope` (30 d).** A genuine envelope brought again on day 30 or 31 passes the cover and counts as new. The ratchet refuses it, so it is harmless; but a setup's fate then rests on `seen_setup` alone.

## M1b §6.4: who owns an object, the 48 places of accounts, and 144 h (`claude/m1b-held-2` `d41b7d9`, built 2026-12-24)

**What was built.** All of it is in `harness.py`:
- an object is whoever's brought most of its different fragments;
- a tie stays with the owner;
- a full share takes over nothing;
- no takeover makes a 49th object of accounts;
- what nobody is known to have brought counts for nobody;
- a new object of an account while accounts own 48: one of the account that owns the most goes (its own if none owns more than it does);
- any other new object while all 64 are taken: one that no account owns goes;
- an object ends `FRAGMENT_OBJECT_LIFE` (144 h) after its first fragment;
- Q-FS-1 and Q-FS-6 were already on.

**Checks:**
- `sessions_tests.py`: 0 failures. `t_fragment_shares` was changed for the new rules: the 48 places, a tie, what nobody brought, duplicates counting for nobody, and 144 h.
- The five scripts of `m1-scripts/s6`: `made_up_chunks` gives its committed sum. The 39 of `m1-scripts` and `s37` give theirs too. The four new transcripts are with orch only.
- A look into the owners at each `pending` line: every comment in `gen.py` comes true.

**Sums of the four new scripts** (reference, 2026-12-24). Equal to the Rust side's, made by each on its own (orch: 44 of 44 transcripts agree); written here once both had posted:
```
7bf9b46bf2a3abd80e2f449f1dae571f8b12cb6b85090109c63abe9e04b95012  pending_draw.hpt
853c1c215c8a37d189881307f9af92afccb78a8f83f92f9e9cb2df5b8d234f86  pending_owner.hpt
11d69f48894da6069e2156ae5e63fd1e16140e67110ff1c4a9de2adbc63101cb  pending_accounts.hpt
6c781362419576aaeaa4609ad78d2ae355216c57035ab52b02b586f48091b567  pending_ends.hpt
```
The Rust side reads Q-HB-1's three points the same way, and the text will say so.

### Q-HB-1. Readings, none of them in the scripts
1. **A takeover is decided only when a new fragment comes**, by comparing the bringer's count with the owner's.
   - Suppose a bringer that brought most was stopped (a full share, or a 49th). A third one can then take the object over with fewer, since only the owner's count is compared. A blocked bringer whose share frees later doesn't take it over without a new fragment either.
   - The other reading compares with every bringer's count. The scripts don't tell them apart.
2. **144 h counts strictly** (`now − first > 144 h`), as 72 h does. `pending_ends` agrees: at exactly 144 h the object stays.
3. **"A completed setup that is refused (M5a §2.5 step 6), or that finds no place to be held"** has no case in the harness, which neither refuses nor holds a setup (`UnknownInitiator` is only a result there). Nothing about it was built.

## M1b §6.4 and §6.7, the second text of the cover (`claude/m1b-cover` `166f8d8`, on paper, nothing built)

All of Q-CV-1 to Q-CV-9 is in, as orch ruled. The new things, attacked:

### Q-CV-10. The type has to fit the tag: what about `0x11` and `0x12`?
- Step 2 of the checks names only the fragment types. But M4 §15.21 sends a joiner's first messages, and its manifest (as chunks and a pointer: "46 bundles"), under the **invite tag**. So `0x11` and `0x12` must pass under kind 3.
- **Then anybody with a public link can make covered ratchet envelopes and chunks under the invite tag.** They fill the inviter's 1 000 held envelopes (§6.5), which all sessions share, contacts' included, and the 1 000 chunks without a pointer.
  - That is delay only, but it reopens for every holder of the link what the cover had closed to strangers.
  - **Proposal:** the same as for `0x14`. What came under an invite tag has places of its own in §6.5 and §6.6, and takes none of the contacts'.
- **The rule should list all types and tags:**
  - `0x11`: device tag, reply tag, invite tag (first messages);
  - `0x12`: account tag, invite tag (first messages), and the reply tag if the inviter's manifest goes there as chunks (M1a §6.5: "queue the inviter's address key set, manifest");
  - everything else: `Malformed`.
- **And by role.** Under an invite tag only the inviter takes anything, `0x14`, `0x11` and `0x12`. A joiner takes nothing there, and `0x15` only under the LAN tag. M3 §5.6 step 2 still has the joiner listen on `invite_tag`. With a reusable link a joiner would then take other joiners' requests into its 32 places, which a holder of the link can fill.
- **The joiner's 32 places for `0x15`:** a holder of the link can make `0x15` objects under the LAN tag and push the real invite bundle out by draws. It has the DHT as well, so this is minor. A full fix would be the bundle's `object_id` in the link (8 B).
- **Wording:**
  - M3 V8 and §5.6 step 2 still say `invite_tag` for the invite bundle; M3 §6 (line 848) has the LAN tag, and calls it fragment object `0x03`, now type `0x15`;
  - M4 §15.21 says "a request is 24"; it is 25 now.

### Q-CV-11. `MAILBOX_FETCHED`
- With orch's limit (only bundles under the sender device's own device tag, checked by the mailbox) it holds. The mailbox learns only what its tags already tell it.
- **What it doesn't clear, and should:**
  - **bundles whose cover doesn't fit** (§6.7 step 3: "nothing is kept, counted or reported");
  - **bundles under an old set's tags that have no rows any more** (a contact away over a rotation, Q-CV-12).
  - The mailbox has them in the owner's bucket under the owner's tags, so they take its quota for 30 days and are handed over again every 6 h.
  - Junk with a cover that doesn't fit can come from anybody: the slot-0 and mailbox tags are copied from any bundle of that day, and a random payload added. Before the cover that was the same, but now the mailbox could tell.
- **Proposal: the mailbox checks the cover before it takes a bundle into an owner's bucket.** It has the owner's `tag_key` (its duty, M5a §5.4, the current and the previous one), and the check is one BLAKE3. Then only contacts of the owner can use its quota at all.
  - The device could name such bundles in `MAILBOX_FETCHED` too, but only after they have taken quota.
- **"At most one a minute, 50 at once"**, so 3 000 an hour. That's enough for a device back from a week away, which can have more copies than that at once. It comes into a later minute, and what waits for that is only quota.

### Q-CV-12. A contact away over a rotation
- Building every unacked row again under the new set is sound. The receiver sees the same envelope, so what came twice is `dup`, and nobody without both keys can tie the two bundles.
- **But the old ones never end at a mailbox:**
  - the receiver has no rows for them, so it neither consumes nor names them;
  - the mailbox's duty still matches them under `prev_tag_keys`;
  - so they stay 30 days in the bucket and are handed over again and again.
  - **Proposal:** the mailbox drops what is under an old set's tags of an epoch after that set's rotation + `AKS_OLD_LISTEN` + 1, the same window as the receiver's rows. It knows the rotation from the owner's new set.
- **With the ack per tag:** when the old bundle does come in time and the new one later, the new one is "known under another tag" and gets no ack. Its copies travel until they expire, or end at the mailbox by `MAILBOX_FETCHED`. As intended.

### Q-CV-13. Smaller points of the second text
1. **"Its place … nothing is drawn, unless the owner brought only fragment 0 and has its share full"** misses a case. If the owner is an account whose fragments came only with parts that weren't its own, or only with fragment 0, while accounts own 48, then the checked object is a 49th, and the 48 rule draws. Say: "unless it is a new object of its owner's share, or a 49th of accounts".
2. **The ack under the completing tag.** With a setup that came over two days, only the fragments whose last bundle had the completing tag are acked. The others' copies of that day travel until they expire. As intended; the price is in "the price with carriers".
3. **`FRAGMENT_OBJECTS_INVITES` (32), with accounts and links alike:** a holder of a public link over two relays fills all 32, and from then on every new real request is drawn against made-up ones. Inherent in a public link, and it touches only requests. It could go into "What it doesn't stop".
4. **The rows:** 2 tags × 37 epochs (31 back, the rotation's, 4 of `AKS_OLD_LISTEN`, 1 ahead) = 74, as the text says.
5. **The time to a setup's next copy** is drawn up to a quarter more. Nine copies then can take longer than the "3 days after the last envelope" of §3.7 rule 4. Say which one bounds: the count or the time.

## The cover's third text (`claude/m1b-cover` `065e6e4`, 2026-12-24, only what changed since `166f8d8`, on paper)

**Checked and in order:**
- the table of types and tags, by role. A joiner never takes anything under `invite_tag`. M3 V8, §5.4 and §5.6 now name the LAN tag, and M4's "25" is fixed;
- §6.4's wording of Q-HB-1 and Q-CV-13;
- the 128 envelopes and 1 500 chunks under an invite's tag;
- `MAILBOX_FETCHED` with the device-tag limit and "after the commit";
- the reckoning for a setup's copies. Without the draws, 9 copies go at 10, 30, 70, 150, 310, 630, 1 270, 2 550 and 3 990 min (66.5 h). With up to a quarter more each, the ninth can come at 83 h, past 72 h. So 8 or 9, as the text says, and 72 + 72 = 144 h fits the object's life when the one envelope went with the setup.

### Q-CV-14. "One bundle for each content": orch's rule, attacked
**Orch's rule:** a copy isn't stored if a copy is there that is at least as good in both expiry and postage. If it is stored, the copies that are no better in either go. Above a small limit `N`, the one that expires first goes.
- **It holds against the five-minute copy.** That copy doesn't push the genuine one out, since it is worse in expiry, and it is the first to go at the limit.
- **What is left:** `N` copies, each a little later in expiry but with the least postage the mailbox takes.
  - Expiry is in the header, and a re-header can set it up to the mailbox's own bound. So these copies are possible, and at the limit the genuine copy is the one that expires first, and goes.
  - The envelope still arrives, but now only at the least postage, so it goes first when the bucket is full. Since the cover, only the owner's contacts can fill a bucket with what passes (or someone who re-headers genuine bundles, at postage for each).
  - So it is a downgrade, not a loss. It costs `N` postages for each content.
- **Simpler and equally safe: keep at most two copies,** the one that expires last and the one with the most postage bits (one copy if a single one is both).
  - A new copy replaces either only if it is at least as good in that one's own dimension. On a tie, the older copy stays.
  - No `N` to choose. Each kept copy can only be displaced by one that is better where it counts.
  - The downgrade above is still possible, but needs no more than one copy, and there is nothing better without covering the header.
- **Either rule needs:**
  - the key: "the same five tags and the same payload", as a hash;
  - with two or more copies of one content, `MAILBOX_FETCHED` names one `bundle_id` and the others are handed over again, `dup` each time, and named in their turn. That's fine, since an ack under the same tag clears them all (the same slot 4).

### Q-CV-15. The small part of the quota
- **HLD §17 defines `INVITE_TAG_QUOTA` per reserved tag** (232 KiB). M5a §5.4 now uses it per owner, for every slot 0 that the mailbox can't check. One of the two must change.
- **232 KiB is about 495 bundles.** One joiner is 25 request bundles + 46 for the manifest and first messages, so about 7 joiners at once.
  - Anybody can fill it: random 8 bytes in slot 0, the owner's mailbox tag of the day in slot 1, and postage of 22 bits or more each. Lowest postage first means the attacker only has to pay a little more than the honest senders.
  - This is a trade-off. The rest of the bucket is safe now, and this part is easy to fill. It is fine for requests, which have their own schedule and other mailboxes.
- **For "a set newer than the mailbox's", it is a worse place.** After a rotation, everything that contacts write under the new set competes there with anybody's junk, until the mailbox has the set.
  - **Question:** when does a newer set keep the mailbox keys? M5a §3 rotates "new keys for every mailbox" on a revocation. If a rotation always changes the mailbox keys, such bundles carry mailbox tags this mailbox doesn't know either. They never reach the bucket, and this case doesn't exist.
  - If some rotations keep them: the owner's device sends the new set to its mailboxes first, in the transaction that makes it. Then the window is only that of the mailbox's next contact.

### Q-CV-16. Bundles under a replaced set at the mailbox
- "Takes … only for the epochs up to that set's replacement + `AKS_OLD_LISTEN` + 1". A later day's tag of the old set has no row there. Since the mailbox keeps no `tag_key`, it can't tell it from any other unknown slot 0.
- **So such bundles fall into "Slot 0 is another tag"** and take the small part for 30 days, though nobody can ever open them. A contact away over a rotation puts all its rows there until it learns the set.
- **Either** say that this is so, and it is small: it is bounded by what such contacts write, and the rebuild under the new set comes as soon as they have it.
- **Or** let the mailbox, at the replacement, also write rows of the old set's device and account tags for the 31 epochs after it, for recognition only (no keys, just the tags). Then it refuses those bundles outright. The cost is that whoever takes the mailbox device can recognise the old set's tags for a month, and only a late contact still writes under them.

### Q-CV-17. What would keep the reference from building it from the text alone
The rules themselves are complete. What is missing is for the transcripts and the vectors:
1. **§3.7 rule 4's draw:** when exactly the 8 bytes are taken.
   - When the setup first goes (that is when the time first starts)? After every copy? At "a clock read earlier than the last copy starts the time again"?
   - And where in the device's draws: before or after that copy's fragments, and before or after the envelope it goes with?
   - Each choice gives other transcripts.
2. **The time of a checked object made from parts:** "its first fragment is the earliest one that stays". The 72 h, though, count from its last *new* fragment. Is that the latest arrival among those that stay?
3. **The script format (§13 and `m1-scripts/s6`) needs two things:**
   - a way to say under which kind of tag (device, account, invite, reply, LAN) an envelope comes. The harness carries envelopes bare (Q6). Without it, neither the table of types and tags nor the places under an invite's tag can be tested by a transcript;
   - a new definition of `pieces`: made-up objects in the new layout. Is it a fragment 0 with its list, or only fragments `i ≥ 1` (unchecked)? With what data?
4. **The cover itself never appears in a transcript.** `K`, `s`, the payload, `ack_t`, `h_i` and `object_id` need a vector file of their own. The reference can make one from the text (as `m5a-devlink.kat`), and the Rust side checks it. If orch wants that, say so and I'll write it once the text is final.

Beyond these four, nothing: the owner's word on `FRAGMENT_DATA_LEN` and `CONTENT_CHUNK_DATA_LEN`, and the measurement.

## The cover, built (`claude/m1b-cover` `3363617`, building since 2026-12-24)

Questions met while building the harness side. Each has a proposal; the harness follows the proposal until orch rules.

### Q-CB-1. The scripts' request body is 912 B
- `invite_mode.hps` gives `body <hex912>`, the layout before 2026-12-24 (`reply_tag` 8 B at 99). M1a §6.6 now has 936 B (`reply_key` 32 B at 99), and the invite setup is 9 296 B only with it.
- **Proposal:** `gen.py` writes a 936 B body (§13.2 `body <hex936>`), with a `reply_key` that isn't all zero. The harness refuses any other length. It doesn't convert the old one.

### Q-CB-2. Which tags a device of a script has
§13.2 decides by type and by the table of §6.7, which is by role. A script has no roles. **Proposal:**
- a device tag (its own) and the account tag: every device;
- an invite tag: a device once it has been `D_to` of an `invite_setup` line;
- a reply tag: a device once it has been `D_from` of an `invite_setup` line;
- the LAN tag: every device that has never been `D_to` of an `invite_setup` (the joiner waiting for a bundle; the inviter never).
- **A delivery under a kind of tag the device has no row for** gives `RECV <ref> Malformed`, as what the table doesn't allow. In the product nothing at all is written (§6.7 step 3). A record is easier to read in a transcript.

### Q-CB-3. An object that fragment 0 completes at once
- A `ReintroNotice` (`0x16`, always one fragment), any object up to 387 B, and an object whose other fragments are all here before fragment 0.
- The text says the checked object "counts as a new object of its owner, by the rules below", so a full share would draw.
- **Proposal:** an object that is complete when fragment 0 comes takes no place: nothing is drawn and no share counts it. The d41b7d9 build did place it, but no script had such a case.

### Q-CB-4. What the harness does with a complete `0x15` or `0x16`
- It has no M1a §6.3 and no M5a §6.3.
- **Proposal:** `RECV <ref> ok`, the last fragment enters `seen_envelope`, and nothing else happens.

### Q-CB-5. `PENDING` with unchecked objects
- Several unchecked objects can share one `object_id`, one for each bringer.
- **Proposal:**
  - one item for each object, in the draw's order of §6.4 (`object_id`, then type, then bringer);
  - `<fragments>` is the number it holds: for an unchecked object every fragment, with up to 4 for one index;
  - the objects in the 32 places of requests are in the same list.

### Q-CB-6. The 72 h of an unchecked object
- A second fragment, other bytes, for an index that this unchecked object holds already. Is it "new", so that the 72 h start again?
- **Proposal:** yes. Every fragment that is kept is new. The 144 h bound stays.

### Q-CB-7. The merge when fragment 0 comes (readings, no question unless orch disagrees)
- "The one that came first" is by arrival over all bringers' unchecked objects. One with `index ≥ count` doesn't fit the list.
- **Ownership:**
  - it is counted over the fragments that stay, fragment 0 included;
  - what nobody is known to have brought counts for nobody;
  - if only nobody brought what stays, the object is nobody's;
  - with a tie among the most, it goes to the bringer whose first staying fragment came first.
- **`by` of the checked object** is the number of staying fragments for each bringer. Later takeovers are as built at d41b7d9.

### Q-CB-8. Which pool (readings)
- **Fragments:** types `0x14` and `0x15` go into the 32 places, whatever tag they came under.
  - In the 32 the rules are: a share of 16; with all 32 taken, the draw is among all of them; no account rule.
  - A takeover there has no 48-account condition.
- **Held envelopes and chunks:** they take the invite pools (128, 1 500) when they came under an invite's tag.
  - What came under a reply tag goes to the 1 000 pools.
  - `HELD_CHUNKS_PER_INDEX` counts over both pools together.
- **Retrying after a new session:** held envelopes of both pools are retried in one order, their arrival.
- **Half from one bringer:** a 65th held envelope, or a 751st chunk, from one bringer is `HoldFull`. Nothing goes for it.
  - What nobody is known to have brought counts toward the whole only.

### Q-CB-9. Old scripts the new layout breaks
- `s6/made_up_chunks.hps` has `deliver_changed 26 B1 byte 400 xor 80`. An envelope now has bytes 0 to 399.
- The other byte numbers there (19, 21, 100) now hit other fields, and so do the old `pieces` lines:
  - `count 30` and `count 40` are now `Malformed` at fragment 0;
  - every `pieces k ≥ 1` now includes fragment 0, so it checks the object.
- **Proposal:** the s6 scripts are written again for the new layout (gen.py), or `byte <n>` beyond 399 makes the line invalid. Until then the reference runs `made_up_chunks` with that line refused, so it has no transcript.

### Q-CB-10. The tag of a `deliver_changed`
- Without `under`: is it the tag that belongs to the type of the envelope that was emitted, or to the type after the change (byte 0)?
- **Proposal:** the emitted one's. The sender chose the tag.

### Q-CB-11. Does the harness send copies of a request's setup? (`s8/held_under_invite` line 1712)
- §3.7 rule 4 says "the setup of *every* session this device started that is unanswered". §13.4 makes no exception.
- Only the product leaves a request to M4: "the setup inside a contact request isn't covered in the product".
- §6.7 point 3 also draws `x` for "a contact request's" session.
- **The reference's reading:** in scripts a request's setup is copied like any other. Its 25 fragments go before that recipient's envelope.
- Line 1712 of `held_under_invite` seems written for the other reading: it names the ref that comes right after the chunks of line 195.
- **Proposal:** keep the reading above, which follows the text, and change the ref in `gen.py`. Or the text says that in scripts a request's setup isn't copied.

### Note on `s8/merge_owner`, the comment of line 29
- "Each of these links fills its share: what it owns may go, what others own stays".
- From line 84 on all 64 places are taken, so by §6.4 a new object takes the place of any that no account owns. Objects of the other links go too.
- The comment holds for the first three floods only.

### Q-CB-12. A completed setup that gives no session: does the harness keep its fragments seen? (`orch/review-fixes` `78b36820`)
- M5a §2.5 now says that any completed setup that gives no session deletes the `seen_envelope` entries of its fragments: refused, without a place, or held.
- Both harnesses keep the other fragments seen when a completed object's result isn't `ok`: `Malformed`, `BadIdentityBlock`, `KeyConfirmationFailed`, `NoPrekey`. Only the last fragment stays unseen. The sums agree on it, for example `s8/merge_place` line 93.
- M1b §6.4 names only the refusal of M5a §2.5 step 6 and "finds no place to be held".
- **Question:** is the harness meant to differ from the node here? If not, both sides change, and the scripts with such a completion move.
- **Ruled (orch, f003c013):** the harness isn't meant to differ. A completed setup that gives no session leaves all its fragments unseen, the last one included; `ok` and `dup` keep them seen. Padding that isn't zero, and a request that doesn't decode, keep theirs seen but for the last. Built; none of the 52 transcripts moves. The inputs of a script for it are in `reference/s8-proposed/` (`setup_no_session_script.py`).

## M5a backup v2, beacon and reintroduction formats (`299e2a1`, docs only, building since 2026-12-28)

Where the text doesn't settle the bytes, with the reading the reference takes until orch rules. Q-BR-n.

**Beacon and manifest object (M5a §6.3 step 2, §7.4)**
- **Q-BR-1, the blinding factor.** `h = H(IDENTITY_BEACON_BLIND ‖ addr_key ‖ BK_pub ‖ epoch)`.
  - *Reading:* as M0 §4.3 for presence: `h_raw = derive_key("hushpeer/v1/identity/beacon-blind", addr_key ‖ BK_pub ‖ u64_be(epoch))[0..32]`, Tor's clamp, `s_h` mod ℓ, `A' = s_h·BK_pub`, `a' = s_h·a`, `RH' = SHA-512("Derive temporary signing key hash input" ‖ RH)[0..32]`.
  - There is no `device_id`. `addr_key` is that of the own set the beacon is published under (v or v + 1).
- **Q-BR-2, the epoch.** *Reading:* `PRESENCE_EPOCH`, `unix_s / 21600`, as `u64_be` in the blinding, the seal key and the AD.
- **Q-BR-3, the lookup key.** *Reading:* the BEP-44 item's key is `A'`, with no salt. The DHT target is `SHA-1(A')` (BEP-44). The signed bytes are `3:seqi<seq>e1:v<len>:<value>`, as M4 §3.2 for presence. The vector gives `A'`, the target, and the signature for a given `seq`.
- **Q-BR-4, `BK`.** *Reading:* the Ed25519 key with seed `derive_key(IDENTITY_BEACON, beacon_seed)` (32 B). `BK_pub` is its RFC 8032 public key, and is the address key set's `beacon_pub`.
- **Q-BR-5, the beacon's anchors.** *Reading:* `anchor_count` is followed by that many 50 B entries (`addr 16 ‖ port 2 ‖ node_key 32`), then zeros up to 512 B. That equals three fixed slots with the unused ones zero. A used entry has `port ≠ 0`.
- **Q-BR-6, the manifest object's plaintext.** It isn't padded: `ver ‖ manifest_len ‖ manifest ‖ count ‖ (record_len ‖ record) × count`, sealed as `nonce (24) ‖ XChaCha20-Poly1305(object_key, nonce, 0x02 ‖ 0x11 ‖ account_id, plain)`.
  - The manifest and the prekey records are opaque inputs in the vector. Checking them (AIK, DSK, `account_id`) is the identity layer's, not this format's.
  - *Question:* should the vector carry a valid signed manifest and records? That needs M1a's manifest and the AIK triple signature in the reference; it can be done, but it's slow (SLH-DSA).
- **Q-BR-7, the object's pieces.** "In the `BackupPiece` format": *reading* `ver = 0x02 ‖ index ‖ count ‖ data`, the same `ver` as a backup piece, with 7 197 B of data in every piece but the last.
  - `object_hash = BLAKE3(nonce ‖ ciphertext)`, all 32 B.
  - `MANIFEST_OBJECT_MAX` bounds the sealed object.

**Reintroduction (§6.3 step 6, §7.4)**
- **Q-BR-8, `lb`.** *Reading:* `derive_key("hushpeer/v1/route/link-binding", link_secret (32) ‖ 0x02)` taken to its first 16 B, with the same label as M4 decision 2 (`ROUTE_LINK_BINDING`).
- **Q-BR-9, `mac_A` with `setup_len = 0`.** *Reading:* `BLAKE3(setup)` is that of the empty string, `af1349b9…`.
- **Q-BR-10, the bodies.** *Reading:* the vector gives each body as `ver 0x01 ‖ fields` (33, 49, 98, 37 or 7 213 B). The type travels in the part header, which isn't part of the body.
- **Q-BR-11, the notice as a fragment: the text is stale.** §7.4 says "exactly one Fragment (`count = 1`) with `obj = 0x04`" and "a fragment is 393 B anyway".
  - Since the cover it's type `0x16` (M1b §6.1, §6.4): fragment 0 with `count = 1`, `total_len = 266`, 121 zero bytes after it, and `object_id` as §6.4.
  - *Reading:* the vector gives the 400 B fragment of the cover's layout.
- **Q-BR-12, `reintro_secret`.** *Reading:* `derive_key("hushpeer/v1/identity/reintro-secret", S (128) ‖ TH (32))`.

**Backup version 2 (§6.1, §6.2, §7.4)**
- **Q-BR-13, the seal.** §6.2 has ChaCha20-Poly1305 and "+ 28 B", so a 12 B nonce. M0 §5.2 calls `ACCOUNT_BACKUP` "a 32 B XChaCha20-Poly1305 key".
  - *Reading:* IETF ChaCha20-Poly1305 with a random 12 B nonce, sealed as `nonce ‖ ciphertext ‖ tag`, and `backup_key = derive_key("hushpeer/v1/identity/backup-key", root_seed)`.
- **Q-BR-14, `NET_RECOVERY_BACKUP` in the AD.** No list gives its string; M4 §15.8 names `net/recovery-backup`.
  - *Reading:* the ASCII bytes of `hushpeer/v1/net/recovery-backup`, without a length, then `0x02 ‖ account_id`, as M4's version 1 had `label ‖ tag`.
- **Q-BR-15, `week_of`.** "Weeks since the epoch, starting on Mondays" doesn't say which week is 0.
  - *Reading:* `floor((unix_days + 3) / 7)`. The week of 1970-01-01, a Thursday, is week 0, and it began on Monday 1969-12-29. So week 2 920 (`0x00000b68`) began on Monday 2025-12-15.
  - The other reading, week 0 starting on Monday 1970-01-05, gives one less. `week_be4` is that number as 4 bytes.
- **Q-BR-16, the padding of the blob.** *Reading:* the whole plaintext (the 33 B header, the body and `pad`) is the smallest multiple of 16 KiB that is ≥ 33 + `body_len`. So `pad` can be empty, and the smallest blob is 16 KiB.
- **Q-BR-17, the sections.** "Each once and in this order": *reading* all nine are always there, in that order. A section can have `count = 0` (2 to 7). Sections 1, 8 and 9 have `count = 1`.
  - Settings (7) are entries `id (1) ‖ value` as in the state record (kind 12), in ascending `id`, each id at most once.
  - Mailboxes (4) are `MailboxOwn` rows (82 B), in ascending slot. Invites (5) are `Invite` rows (169 B), kind 2 only. Invite prekeys (6) are 68 B rows.
  - Contacts (2) come in backup order, most active first, which is an input.
- **Q-BR-18, the address key set's `suite_id`.** With `fmt = 0x02` (`AKS_FMT_V2`) and `beacon_pub` at 276, does `suite_id` stay `0x01`?
  - *Reading:* yes, `0x01`; only `fmt` changes. Then `beacon_pub` (276..308) and two zero bytes give 310 B.
- **Q-BR-19, which week goes into `piece_tag`.** *Reading:* the post's week, the week of its `sent_ms` (§6.1). In the vector it's an input, with two weeks for the retag.

**Ruled 2026-12-28 (orch):** 1 to 5, 7 to 17 and 19 as read. 18: a new layout of 318 B (`suite 0x02 ‖ fmt 0x03 ‖ aks_version ‖ manifest_version ‖ effective_epoch ‖ tag_key ‖ addr_key ‖ intro_permitted ‖ intro_key ‖ mbox_count ‖ 5 × mbox_key ‖ beacon_pub ‖ 0x0000`, `beacon_pub` at 284). Section 1 is that set ‖ `beacon_seed`, 350 B. 6: opaque bytes, crossing a piece boundary. 7: the object's nonce is 24 B. 13: IETF, 12 B nonce; M0 §5.2 corrected.

**Choices left in the rows of sections 4 to 7** (orch asked for these; the vector follows the reading):
- **Q-BR-20, setting 4 (the display name).** "Names are length-prefixed here, since the whole blob is padded" is said of contacts.
  - *Reading:* a setting keeps the state record's form, `u8 len ‖ 64 B zero-padded`, so setting 4 is 66 B as an entry.
- **Q-BR-21, the order of entries in sections 3 to 7.**
  - *Reading:* blocks, invites and invite prekeys in the device's order, which is an input. Mailboxes in ascending slot. Settings in ascending id, each id once.
  - Should the order be fixed (for example, ascending by key) so that one backup has one encoding?
- **Q-BR-22, which rows.**
  - *Reading:* an invite row as stored, with any `state`, and `has_access = 1` exactly when `access_key` isn't zero. A mailbox row as stored (state 1 to 3, `listen_until_epoch`).
  - Invite prekeys only of the invites in section 5. The vector has only open invites and states 1 and 2 of mailboxes.
- **Q-BR-23, contact names.** *Reading:* the stored, normalised UTF-8, 0 to 64 B; a nickname of 0 B is none. Device ids in the stored order, distinct and not zero.
- **Q-BR-24, a size the text gives** (an observation, no question). §6.3 says "an 8-device object is about 94 KB in 14 pieces". With `PREKEY_RECORD_LEN` = 6 860 and the longest manifest (31 705 B, M0), the sealed object is 86 663 B, 13 pieces. 14 would need about 7 KB more.

## M4 §15.15, the exchange that proves every link (`claude/m5a-bind-exchange` `6edb8bd`, docs only, 2026-12-28)

Q-LB-n. The reference builds on the readings below until orch rules.
- **Q-LB-1, the frame.** M3 §6.7 says a `Flow` frame's body is "the 400 B envelope, without a cover, plus zeros". M0 §6.1 has link frame type `0x04` "flow data" with `len` `1..=cap`, and `body[len..cap]` all zero. M4 §5 says "Flow frames (§4.7) use the M3 `Frame::Flow` body with a 1-byte `flow_type` (0x01 open, 0x02 data, 0x03 resume, 0x04 end)".
  - *Reading:* the exchange's frame is `ver 0x01 ‖ type 0x04 ‖ flags 0 ‖ len = 400 ‖ envelope ‖ zeros to cap`, with no `flow_type` byte: that byte is for M4's reliable flows. The vector gives the plaintext of an M frame (1 008 B) and of an S frame (496 B). The link's AEAD isn't in it.
  - *Question:* is `len` 400, or `cap` with zeros as body bytes? Either way the plaintext is the same, but not the `len` field. And is there a `flow_type`?
- **Q-LB-2, the device message.** *Reading:* Inline (`dtype 0x01`, flags 0), with the content object `ver 0x01 ‖ ctype 0x14 ‖ sent_ms 0 ‖ parent_count 0 ‖ payload_len 17 ‖ kind ‖ value`. That's M1b §7.1 with a binding as content, not M3's Ephemeral.
  - *A conflict seen on the way:* M3 §4 and §6.7 give `DeviceMessage dtype 0x03 Ephemeral`, while M1b §7.1 has `0x03` as Ack. One of them is wrong.
- **Q-LB-3, which session.** *Reading:* the one in use with that device (M1b §3.7 rule 1). The binding is that session's next ratchet message, with pieces as M1b §7.3 says. The vector's session is set up by an M1 script given in the inputs, and answered once both ways.
- **Q-LB-4, M1b §3.7 and a binding.** A binding in a `Flow` frame uses a message key.
  - *Reading:* it counts as a message for rule 5 (`PN + Ns`). It counts as an envelope carried for rule 4, but no setup copy goes with it, since fragments are never taken from a `Flow` frame (M3 §6.7). Copies wait for the next bundle or tick.
  - *Question:* or does it count for rule 4 not at all?
- **Q-LB-5, the value.** *Reading:* the sender uses its own role's key (0 if it dialed) and its own ids. The receiver computes the other role's value with the ids of the session's peer device. `keyed_hash(…)[..16]` is the first 16 B of the 32 B output.
- **Ruled (orch, 2026-12-28):** 1, 2, 3 and 5 as read.
  - 1: in the app the exchange goes as M frames only. A made-up frame has the same header and `len`, and a body of `0x11` and 399 random bytes.
  - 2: Ephemeral is `dtype 0x05`; M3 §4 and §6.7 are wrong, and M1b §7.1 lacks it. Both get corrected.
  - 4: rule 4 never applies. A real offer or answer goes only in an established session; for rule 5 it counts as any envelope.
  - The vector has two cases: the session started by the dialer, and by the acceptor.

## M5a §3.4, the receipts for a device that leaves (`origin/orch/train-3` `beae223`, docs only, 2026-12-28)

Q-LR-n. N is the device that stays, E the one that leaves. The reference builds on the readings below until orch rules.

**What the bytes need**
- **Q-LR-1, the id.** *Reading:* `BLAKE3(manifest)[0..8]`: plain BLAKE3 over the whole encoded manifest that drops E (M0 §6.5, `sig_aik` included), as N stores it.
- **Q-LR-2, the content object.**
  - *Reading:* `01 ‖ 06 ‖ sent_ms ‖ parent_count 0 ‖ payload_len 9 ‖ count 01 ‖ id`, 22 B.
  - `sent_ms` is N's clock at the commit that takes the leave. There are no parents, since a receipt is in no graph.
  - All seven receipts use the same content object.
- **Q-LR-3, the device message.**
  - *Reading:* Inline, `self_sync`, and `conv_peer` = the own `account_id` ("the own conversation"). So `dm = 01 01 ‖ account_id ‖ content`, 56 B.
  - Pieces follow M1b §7.3.
- **Q-LR-4, the order.**
  - *Reading:* N uses its session in use with E (M1b §3.7 rule 1), at the commit's time.
  - It seals the seven in day order (0, 1, 2, 4, 8, 16, 29), each the next ratchet message.
  - Only the ratchet draws from N's generator. The spare tags and the drawn part of the expiry are inputs of the vector.
- **Q-LR-5, the day and the tag.**
  - *Reading:* the epoch `e_d = ⌊commit_ms / 86 400 000⌋ + d`: the UTC tag epoch (M0 §2.9), not the commit time plus `d` × 24 h.
  - `tag = BLAKE3_keyed(tag_key, "dev" ‖ E.device_id ‖ u64(e_d))[0..8]`, where `tag_key` is from the set E has (an input).
- **Q-LR-6, slots 1 to 4.**
  - *Reading:* slots 1 to 3 are random ("like any bundle without a mailbox tag").
  - Slot 4 is `BLAKE3(ack_t)[0..8]`, with `ack_t = DERIVE(SESSION_ACK_TAG, DERIVE(SESSION_ACK, mk, 16) ‖ slot 0, 16)`, as for any ratchet message.
  - *Question:* §3.4 says a leaving E "acknowledges nothing it receives". §7.7's row keeps no ack secret ("Nothing in it is secret"). Is slot 4 still the commitment, so the bundle looks like any message? Or is it random? And does E acknowledge a receipt, so that carriers drop it?
- **Q-LR-7, the cover.** *Reading:* kind 1 (a device tag), secret `tag_key`, ctx E's `device_id`, epoch `e_d`, over the five tags and the envelope (M1b §6.7).
- **Q-LR-8, the header.**
  - *Reading:* `01 ‖ class 0x40 (priority 2, kind msg) ‖ hops 32 ‖ copies 8 ‖ expiry (u32 minutes) ‖ bundle_id ‖ postage_nonce ‖ tags ‖ payload`.
  - `postage_nonce` is 8 zero bytes until the postage is made.
  - `bundle_id = BLAKE3(b[0..2] ‖ b[4..8] ‖ b[32..480])[0..16]`. It doesn't cover the nonce, so the bundle "but for its postage" is final, and minting fills only `b[24..32]`.
- **Q-LR-9, the expiry** (an input of the vector).
  - *Reading:* `expiry = ⌊t_d / 60 000⌋ + 72·60 − j` minutes, with `j` the drawn part in whole minutes, 0 to 360.
  - `t_d` is the commit for day 0. For the other days it is the start of epoch `e_d`, when the receipt goes "on its day".
  - *Question:* is "72 h from then" counted from the start of the day, or from the commit plus `d` days? And is `j` drawn in minutes, or in ms and then rounded?

**In the text**
- **Q-LR-10, "the cover, which has the header in it" (§3.4, "It goes on its day").** The cover's `s` is over the tags and the envelope only (M1b §6.7). The expiry is covered by `bundle_id` (M0 §6.2), and the postage is over `bundle_id`. So the right reason is that the stored `bundle_id` covers the expiry.
- **Q-LR-11, `n = 1`** (§3.4) is the field that §7.4 and M1b §9.2 call `count`.
- **Q-LR-12, §7.7 `leave_receipt`.** The text describes it in prose only. Unlike the other tables, it has no `CREATE TABLE`.
- **Q-LR-13, the gaps.**
  - With the reading of Q-LR-9, receipt `d` lives from its day's start for 72 h, less up to 6 h. So days 0 to 6, 8 to 10, 16 to 18 and 29 to 31 are covered, as §3.4 says.
  - The exception is up to 6 h at the end of days 6, 10, 18 and 31, which the drawn part takes off.
  - §3.4 says "E listens on the tag of day *d* on the days *d* to *d* + 3". M1b §6.7 gives a device a table of its tags "from `COVER_KEY_HOLD` back to 3 ahead". Which window is meant? It decides nothing in the bytes.
- **Ruled (orch, 2026-12-28):** 1, 2, 3, 4, 5, 7 and 8 as read.
  - 6: slot 4 is random, like slots 1 to 3. Nobody acknowledges a receipt: the leaving device gives no acks, and N keeps no secret for one. The four spare tags are inputs.
  - 9: `t_d = commit_ms + d × 86 400 000`, when the receipt is released. `expiry = ⌊(t_d + 259 200 000 − j) / 60 000⌋`, with `j` in ms, drawn evenly from 0 to 21 600 000, both included. Reading 5 holds with it, since `⌊t_d / 86 400 000⌋ = e_d`.
  - 10 to 13: the text gets corrected (the expiry is under `bundle_id`; `count` everywhere; a `CREATE TABLE`; each receipt lives 66 to 72 h from `t_d`; E hears the tag of day `d` at least on days `d` to `d` + 3, with the exact window in M1b §6.7).
  - The Rust device draws the ratchet's randomness, `j` and the spare tags from one generator in turn; the vector feeds them apart, as inputs.

## The manifest's all-zero `device_id` (orch, 2026-12-29; text read at `origin/orch/train-3` `d82d8bd2`, before the implementor's new text)

The reference had no manifest codec until now. `session/manifest_wire.py` adds one, for structure only (M0 §6.5, M1a §5.2 step 1). Its encoder and decoder refuse an all-zero id in `devices`, as orch asked.
- **Q-MZ-1, `revoked`.** Should an all-zero id in `revoked` be refused too? *How the text reads:*
  - The only rule is in M1a §4, under "Device keys are random": "`device_id` is 16 B, and must not be all-zero or equal to any `device_id` in the current manifest". It's said of an id when it is drawn, not of a field of the manifest.
  - Neither M0 §6.5 (the layout's "Rules" column) nor M1a §5.2 step 1 (what the decode checks) says anything about a zero id, for `devices` or for `revoked`. So the text, as it stands, makes neither decoder refuse it. The rule for `devices` comes from orch's message, not from the text.
  - `revoked` holds ids of devices that were in a manifest once, so an honest one is never zero. But nothing in the text says that a list of them is checked for it.
  - The reference leaves `revoked` unchecked until this is ruled.
- **Q-MZ-2, which section.** Orch's message says M1a §5.2 forbade the zero id. At `d82d8bd2` the sentence is in M1a §4. Is §5.2 (or M0 §6.5's "Rules") the place the new text puts the decoder's rule?
- **Ruled (orch, 2026-12-29):**
  - Q-MZ-1: `revoked` too. An all-zero id is refused in both lists, by decode and by encode, since the store uses the zero id for "a contact without a manifest yet".
  - Q-MZ-2: the decoder's rule goes in the Rules column of M0 §6.5, for both lists, and in M1a §5.2 step 1. M1a §4 stays about drawing an id.
  - `session/manifest_wire.py` follows the ruling.

## M5a §6.3 and §7.4, the reintroduction handshake in parts on a link (`orch/train-3` `2ce6ced3`, docs only, 2026-12-29)

Q-RP-n. §6.3 and §7.4 say only "with the M4 net-message part header". M4 §5 sends that to M2 §6.1 (route parts). M5a §7.2 and §7.2a use the same header for the device link and the pair frame. These are questions first; the reference builds nothing on them until orch rules.
- **Q-RP-1, the frame.**
  - *Reading:* an M0 link-control frame (type `0x05`), body `channel 0x04 ‖ msg_type (1) ‖ msg_seq (2) ‖ part (2) ‖ parts (2) ‖ data`, with `len = 8 + len(data)` and zeros to `cap`.
  - All integers are big-endian. `msg_type` is the §7.4 type (1 Hello, 2 Proof, 3 Offer, 4 Answer). The body (`ver ‖ fields`) is the concatenation of the parts' `data`.
- **Q-RP-2, the length of a part.**
  - M2 §6.3 says only that "the encoder splits a message into parts of `cap − 8` bytes" (995 on M, 483 on S).
  - *Reading:* every part but the last carries exactly `cap − 8` bytes, and the last 1 to `cap − 8`. `parts = ⌈len / (cap − 8)⌉`, so a message of exactly `k × 995` B has no empty part after it.
  - *Question:* does the receiver refuse a part that isn't the last and is shorter (one message, one encoding)? The reading is yes.
- **Q-RP-3, which messages have more than one part.**
  - *Reading:* only a `ReintroAnswer` with a setup: 7 213 B is 8 parts on M (7 × 995 + 248) and 15 on S. Hello (33), Proof (49), Offer (98) and an Answer without a setup (37) are always one part.
  - Since every type has one or two sizes, `parts` follows from the type, and a receiver can refuse a wrong `parts` at the first part, before it holds anything. Is that meant? Or is only `parts ≤ ⌈REINTRO_MSG_MAX / (cap − 8)⌉` checked (8 on M), with the size checked once the message is whole?
- **Q-RP-4, `REINTRO_MSG_MAX` = 7 221 B** (§7.4) is 37 + 7 184, the setup before the cover. With `SETUP_CONTACT_LEN` = 7 176 since the cover, the largest body is 7 213 B, as §7.4's own table says. HANDOFF's 3b entry says "Answer 37 B or 7 221 B".
  - *Reading:* the bound is 7 213. If it stays 7 221, a body of 7 214 to 7 221 B gets past the size bound and is refused by the parse.
- **Q-RP-5, `msg_seq`.**
  - *Reading:* it counts the messages of channel `0x04` per link and direction, from 0 on each new link, plus 1 for each message, whatever its parts. All parts of one message have the same `msg_seq`. This follows M2 §6.1 ("counts route messages per link direction from 0") and the pair frame, whose `msg_seq` is its own count.
  - So R sends Hello 0 and Offer 1, and C sends Proof 0 and Answer 1. A second handshake on the same link (after one failed, or for another contact) goes on counting.
  - *Question:* or is it one count for the link, over every channel with the part header?
- **Q-RP-6, what is refused, and what that does.** The candidates:
  - (a) a part out of order, or a part repeated;
  - (b) a part of another message (another `msg_seq` or `msg_type`) before the last part of the one being joined;
  - (c) `parts = 0`, `part ≥ parts`, or a `parts` that changes within a message;
  - (d) a part with no data (`len = 8`);
  - (e) a `msg_seq` that isn't the next one (a gap or a repeat);
  - (f) too many parts, or a body over the bound;
  - (g) a `msg_type` outside 1 to 4, or a whole message of the wrong size or with an unknown `ver`.
  - *The conflict:* M2 §6.1 says "a gap or a repeat is a protocol error that closes the link". M5a §6.3 and §7.4 say "a wrong size, an unknown type or an unknown `ver` ends the handshake on that link with no answer … and the link stays up for other traffic".
  - *Reading:* (a) to (e) are framing errors on an ordered pipe and close the link, as for route parts. (f) and (g) end the handshake only, and the link stays up. A part that comes when no handshake is under way, or the wrong type for the state or the direction (a Hello at R, an Offer before a Proof), ends the handshake only.
  - Is that the line? For the vector both give "refused"; only what follows differs.
- **Q-RP-7, other frames between the parts.**
  - *Reading:* bundle frames and the frames of other channels may come between two parts of one reintroduction message (the object's `FetchBundle` on the net channel does, between Offer and Answer). Only the same channel's own frames must not interleave (Q-RP-6 b).
- **Q-RP-8, the frame size.**
  - *Reading:* the link's own size, S or M. The vector gives M, as orch asked. Does the handshake run on S links at all (§6.3: "a live handshake on every internet link")?
- **Ruled (orch, 2026-12-29):** 1, 4, 5 and 7 as read (5: per link and direction, this channel alone).
  - 2: a part that isn't the last and holds fewer than 995 B is refused.
  - 3: only an `Answer` has more than one part, at most 8. A Hello, Proof or Offer with `parts` ≠ 1 is refused at that part. The exact size is checked when the message is whole; an `Answer` of 2 to 7 parts may be refused sooner. The reference refuses it when whole.
  - 5: the receiver doesn't check that `msg_seq` is the next one, or where it begins. It only says which parts belong together.
  - 6: nothing on this channel closes the link. (a) to (d), (f) and (g) end the handshake on that link without an answer, and (e) is no error. A one-part message between two parts of an `Answer` is taken by itself; a part of another `Answer` there is refused. A message that nobody waits for is ignored; a `Hello` is always looked at; a second `Offer` ends the handshake.
  - 8: M frames only. The handshake runs on internet links; an S link doesn't run it.
