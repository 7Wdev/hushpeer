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

