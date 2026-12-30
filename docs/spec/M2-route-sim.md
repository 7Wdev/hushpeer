# M2 spec — `hp-route` and `hp-sim`: blinded routing in a deterministic simulator

Status: **approved with corrections C1–C5** (`docs/spec/M2-approval.md`, 2026-11-29); the corrections are applied below and marked *(C<n>)*. Q3–Q12 are approved as proposed. **Amended after the first A1 run by `docs/spec/M2-run1-answers.md` (E1–E4)**, marked *(E<n>)*; the amendments are collected in §16. Brief: `docs/briefs/M2-route-sim.md`. Binding inputs: the brief's decisions 1–10, `docs/spec/M2-step0-answers.md` (A–D and the smaller points), `HLD.md` §6.3, §7.4, §8, §9.1, §16 (row M2), §17, and `docs/ALGORITHMS.md` §0.1, §1–§6 and §16. Step 0 is reported in `docs/reports/M2-step0.md`.

Items marked ⚑ are choices made here where those documents are silent; each needs an explicit yes. §0.3 collects the questions.

---

## 0. Deviations, readings, questions

### 0.1 Deviations from `HLD.md` and `docs/ALGORITHMS.md`

1. **Mailbox tags are chosen per bundle, not per copy** (HLD §8.4, "different mailboxes per copy"). Spray copies of one bundle are the same bytes with the same `bundle_id`, so all of them carry the same tags. The sender chooses 3 of the recipient account's mailboxes for each bundle, as the spike does. Sending distinct bundles per copy would need fresh postage and break deduplication.
2. **The heard sketch differs from the spike's.** The spike's sketch is a timestamped Bloom filter (one bucket number per cell, with a window). Production uses ALGORITHMS §2's four rotating Bloom filters. The two answer the same question, but not bit for bit, so A1 is re-measured rather than matched.
3. **The filter positions differ from the spike's.** The spike derives positions with a 64-bit mix; production uses ALGORITHMS §1's BLAKE3 positions. The statistics are the same; the numbers will differ slightly.
4. **Cases L (live) and G (gateway) exist in production but not in the spike.** The spike's online rule is a direct oracle exchange between online devices. Production adds case G (an offline device hands a copy to an online neighbour) and case L (two-link live delivery). Both can only add deliveries and transmissions. The A1 comparison reports them separately (§12.9).
5. **Acks travel by the ack exchange of step 2, not by gossip** (step-0 answer B). The sim reports transmissions under both rules (§12.9); the gates apply to the production rule.

### 0.2 Readings

- **R1** is replaced by C1: chunks carry the recipient account's **account tag** (§3.1, §5.3).
- **R2, "Hello caps".** `store free` is one of two values: 0, no foreign bundles (the relay store is full, or the device is paused, M4 §14.1 point 3), or 1, there is room. The field was the free KiB until 2026-12-23. The receiver only asks whether it is 0, and the number was a mark: a neighbour could know a device by it after its link identity had changed.

### 0.3 Questions (⚑) for the orchestrator

| # | Question | Proposal |
|---|---|---|
| Q1 | Chunk device-tag rotation (R1) | Replaced by C1 (account tag). |
| Q2 | Is the Bluetooth budget of decision 3 per link or per device? | **C5: per device**, 500 kB per step and direction, shared by the device's links in pair order (gated). Per link is reported beside it, without a gate. |
| Q3 | Where do route messages travel? | In M0 frame type `0x05` (link control), with the first body byte as a channel number: `0x01` = route (this spec); other values are reserved for M3. The frame decoder does not change, so there is no `hp-wire` version bump for frames. |
| Q4 | The wire tap and `ack_secret` | An ack *is* its `ack_secret` (answer B), so opened `AckReply` frames contain it by design. Proposal: a secret may appear in no **sealed** frame, and in no **opened** frame before the recipient produced it. After that, only in `AckReply` messages. |
| Q5 | Priority of a text bundle | 2 (0 is call offers and contact requests, 1 is reserved for M5 group control); copies 8. |
| Q6 | Minimum postage in the sim | 8 bits for every kind under the `sim` feature (mint about 256 BLAKE3 calls); verification is always real. Production: 22 and 16. |
| Q7 | Messages in the 2 000-device run | 4 000 (10× A1, the same per device). |
| Q8 | Store quotas in the A1 runs | Production quotas (200 MB relay, 100 MB per mailbox owner). The A1 traffic never fills them; checks 3, 4 and 7 use small quotas set under the `sim` feature. |
| Q9 | Token-bucket limit on S links: 64 burst, then 2 bundles per second | Applies in the sim as specified. If it limits A1's spray, that will be reported, not tuned. |
| Q10 | Summary-vector contents | The `bundle_id`s of the newest 2 000 held bundles of kinds msg, ack and control (symbol bundles excluded), 10 bits each. |
| Q11 | Ack-offer and ack-request caps | `ACK_OFFER_MAX` 400 commits (0.5 KB at 10 bits); `ACK_REQUESTS_MAX` 64 per message, each charged one token; how many in an hour: §4.4 (M5a). |
| Q12 | Eviction rank | §10.2: symbol bundles rank `7 − priority` (0–7), every other kind `15 − priority` (8–15); then postage bits, remaining-lifetime hour, arrival order. |

---

## 1. Scope

- **`hp-wire`**: the route messages of §6 (`RouteMsg` and its parts), the encoded position set of §3.4, and the new constants of §13.
- **`hp-crypto`**: the labels of §2.3 and `bloom_positions` (§3.6).
- **`hp-session`**: the export of `ack_secret` (§4.2). No envelope byte and no M1 transcript changes.
- **`hp-route`** (new): tags and filters, the heard sketch, the ack table, stores, forwarding, transmit order, the contact procedure, and the `Router` state machine (§11).
- **`hp-sim`** (new; step 0 put the model there): nodes, simulated links, the internet oracle, scenarios, metrics, the wire tap, and the binary `hp-sim` (§12).

Out of scope, as the brief says: real links and the handshake (M3), anchors and the DHT (M4; an oracle here), groups (M5), real media (M7; synthetic symbols here), circuits (M8), and contribution states (M3; full contribution here).

## 2. Conventions

### 2.1 Purity and time

- `hp-route` is `Router::step(&mut self, input, now_ms, rng) -> Vec<Output>` (§11). It holds no clock, does no I/O and keeps no global RNG.
- Time is `now_ms`, Unix milliseconds of the device's clock. In the sim, a device's clock is true time plus its offset (§12.8).
- Derived quantities:
  - `period = floor(now_s / 3600)`;
  - `epoch = floor(now_s / 86400)`;
  - `bucket = floor(now_s / 1800)`;
  - bundle `expiry` in Unix minutes.

### 2.2 Randomness

`hp-route` draws only from the injected `rng`, in this order within one `step`:

1. mix delays of received bundles (§8.3), one `u32` each, in arrival order;
2. the shuffle key of each pending transfer at a transmit-order evaluation (§8.2), one `u64` each, in the order the candidates are enumerated (store order: ascending `bundle_id`);
3. random fill of unused tag slots when building a bundle (§7.1), 8 B per slot.

`hp-sim` derives every stream from the run seed: `DERIVE(SIM_RNG, u64_be(seed) ‖ name)` keys a ChaCha20 DRBG (the M1 testkit generator), with names `"node/<i>"`, `"clock"`, `"symbols"` and `"probe"`. The mobility model and the spike's run setup (online set, friends, mailboxes, messages) use the spike's own SplitMix64, ported exactly (§12.2).

### 2.3 New labels (`hp_crypto::labels`, with the uniqueness test)

| Name | Value | Use |
|---|---|---|
| `SESSION_ACK` | `hushpeer/v1/session/ack` | §4.2 |
| `SESSION_ACK_FRAGMENT` | `hushpeer/v1/session/ack-fragment` | §4.2 |
| `ROUTE_LINK_SALT` | `hushpeer/v1/route/link-salt` | §3.6 |
| `SIM_RNG` | `hushpeer/v1/sim/rng` | §2.2 |
| `SIM_KEY` | `hushpeer/v1/sim/key` | §12.3 |
| `SIM_LINK` | `hushpeer/v1/sim/link` | §12.4 |

`ROUTE_SALT` (`hushpeer/v1/route/salt`) exists since M0.

---

## 3. Tags, positions, filters, sketches (ALGORITHMS §1–§2)

### 3.1 Tags

- `tag(key, kind, epoch)` as in M0 §2.9 (`hp_crypto::tag`).
- **Account tag** *(C1)*: `tag(tag_key, Account, epoch)`, kind code ASCII `"acct"` (4 B), empty `ctx` (M0 §2.9's fixed-length code rule). `hp_crypto::TagKind` gains `Account`.
- A device listens for each of its tag sources for epochs `e, e−1, e−2, e−3` (`TAG_LISTEN_EPOCHS`), `e` being the current epoch:
  - its own device tag;
  - its account's account tag *(C1)*;
  - for every owner it serves as mailbox, that mailbox tag;
  - constant tags (invite, reply).

### 3.2 Positions

```
salt_key(period)   = DERIVE(ROUTE_SALT, u64_be(period), 32)
h                  = BLAKE3_keyed(salt_key(period), tag)          (32 B)
positions(tag, p)  = [ u16_be(h[2i .. 2i+2]) & 0x7FFF  for i in 0..4 ]     (15-bit)
```

- **Folding to `2^b` bits** (`b ≤ 15`): `position & (2^b − 1)`.
- A device caches, per distinct tag, the positions for the current and the previous period. They are computed lazily when a period first needs them.

### 3.3 Interest filter `I`

- 32 768 bits, the positions of every tag of §3.1 for one period.
- Rebuilt at the first `step` of each period. It is also built on demand for a neighbour's period `p` with `|p − own period| ≤ 1` (clock skew, ALGORITHMS §1); that copy lives for the contact.
- `mine(x)`: some routing tag of `x` (slots 0–3) **equals** one of:
  - the device's own device tag or account tag for epochs `e .. e−30` (`MAILBOX_HOLD_EPOCHS` = 31, so 62 values) *(C4)*;
  - a mailbox tag of an owner it serves, for the same 31 epochs;
  - a constant tag it listens for.

  This is an exact test, not a filter test, so there are no false positives. The interest filter still holds 4 epochs.

### 3.4 Encoded position set (`hp-wire` type `PositionSet`)

| Field | Len | Rules |
|---|---|---|
| `form` | 1 | `0x00` Golomb-Rice, `0x01` dense |
| `log2_bits` | 1 | `b`, `10..=15` |
| `count` | 2 | `n`, number of set positions, `≤ 2^b` |
| Golomb-Rice: `r` | 1 | as below |
| Golomb-Rice: `len` | 2 | bitstream length in bytes |
| Golomb-Rice: bitstream | `len` | |
| dense: bitmap | `2^b / 8` | bit `j` = byte `j >> 3`, mask `0x80 >> (j & 7)` |

- **Parameter**: `r` is the largest integer `≥ 0` with `100 · n · 2^r ≤ 69 · 2^b` (integer form of `floor(log2(0.69 · 2^b / n))`); `r = 0` if `n = 0`.
- **Bitstream**: positions sorted ascending and distinct.
  - The first gap is `p_0`, each next gap `p_i − p_{i−1} − 1`.
  - Each gap is written as `gap >> r` one-bits, a zero bit, then the low `r` bits MSB first.
  - Bits are packed MSB first; the last byte is padded with zeros.
- **Form choice**: Golomb-Rice if `7 + len < 4 + 2^b / 8`, else dense.
- **Decoding rejects**:
  - an unknown form, `b` out of range, or a dense `count` that differs from the popcount;
  - a Golomb-Rice stream that ends early;
  - a decoded position `≥ 2^b`, or more or fewer than `count` positions;
  - non-zero padding, and trailing bytes.

### 3.5 Heard sketch (ALGORITHMS §2)

- `H[0..4]`, each 32 768 bits (`HEARD_BITS`, *G3*; was 16 384) with the period it belongs to. `H[0]` covers the current half hour (`bucket`).
- **Update.** On every contact, when the neighbour's `I` arrives, its positions (2^15, unfolded since G3) are OR-ed into `H[0]`, but only if the neighbour's period equals `H[0].period`. A neighbour one period off is folded into `H[0]` only when its period's positions are the ones `H[0]` uses; otherwise it is ignored for the sketch (rare at half-hour bucket edges).
- **Rotation.** At the first `step` of a new bucket, `H[3]` is dropped, the others shift, and `H[0]` starts empty with `period = floor(bucket_start / 3600)`. Several missed buckets shift several times.
- **Recency.** `recency(H, tag)` = the smallest `k` with every position of `positions(tag, H[k].period)`, folded to `H[k]`'s size, set in `H[k]`; 4 if none.
- **On the wire** (`SketchReply`): four entries, newest first: `u64_be(period)` then a `PositionSet` of exactly 2^15 bits on every link (*G3*: no folding; folding to 2^14, and to 2^13 on S links, saturated the sketch at hubs). Any other size is rejected.
- The reply is cached for the contact and at most 5 min (`SKETCH_CACHE`).

### 3.6 Link salt and Bloom positions for ack offers and summary vectors

- `link_salt = DERIVE(ROUTE_LINK_SALT, link_secret, 32)`. `link_secret` is the link's session secret. In M2 it is the sim's per-link key (§12.4); in M3, the handshake output.
- `bloom_positions(salt, item, m, k)`: `h = BLAKE3_keyed(salt, item)`. With `u1 = u32_be(h[0..4])` and `u2 = u32_be(h[4..8]) | 1`, position `j` is `(u1 + j·u2) mod m`, for `j` in `0..k`.
- **Ack offer**: `item` = the 8 B commit, `k = 7`, `m = 10 · n` rounded up to a multiple of 8, at least 64. Salting per link makes a node's offers unlinkable across contacts even though the set changes slowly. *(M5a: `n` here is the size of the filter, not the number of commits; see "Filled frames".)*
- **Summary vector**: `item` = the 16 B `bundle_id`, with the same `k` and `m` rule. *(G1)* It lists the held bundles (Q10), then the `bundle_id`s this node released by a transfer in the last `SUMMARY_RELEASED_S` (6 h), newest first, `SUMMARY_MAX` in all. A peer therefore never hands a bundle back to an earlier holder.
- **Filled frames** *(M5a, stand-in and orch, issue #1, 2026-12-23; `bloom_filled`)*. Both filters are as large as the frames they take anyway: `n` is the number of items that fit (791 in one M frame, 381 in one S frame; `ACK_OFFER_MAX` for an offer at most), whatever is in them. They are padded with items that are nothing, up to a quarter, half, three quarters or all of what fits. The wire is the same, and so is the number of frames.
  - *False positives* fall from 1 in 120 to about 1 in 50 000 for up to 198 items and 1 in 4 000 for up to 396 (one M frame). Above 791 items they are as before, in more frames. The seven positions come from two numbers, so this is less than seven independent ones would give (1 in 370 000).
  - *The number of items* was on the wire, exactly. It changes slowly, so a neighbour could know a device by it after its link identity had changed. Now the bits set show the quarter, no more.
  - The padding is made of 16 random bytes that the router draws at its first link and tells nobody. A peer that knew them could take the padding off.
  - From one summary to the next the filter is 0 to 3 items smaller, so every position changes and a false positive does not last (before: 0 to 3 items more).

---

## 4. Acknowledgements (step-0 answers B, C, D)

### 4.1 Commit

- `ack_commit = BLAKE3(ack_secret)[0..8]`, written in tag slot 4 (the fifth slot). *(2026-12-24, text for review, with the cover, M1b §6.7: the envelope's secret goes through slot 0 first, `ack_t = DERIVE(SESSION_ACK_TAG, ack_secret ‖ slot 0, 16)`. `ack_t` is what the commitment is of and what goes round, wherever this document says `ack_secret` outside of §4.2.)*
- **Routing never reads slot 4**: filters and `mine()` look at slots 0–3 only.

### 4.2 Secrets (`hp-session` export; additive)

| Envelope | `ack_secret` | Known to |
|---|---|---|
| Ratchet message | `DERIVE(SESSION_ACK, mk, 16)`, `mk` the message key of M1b §5.7 | sender at encryption; recipient on successful decryption |
| Fragment `i` of a setup message or contact request | `DERIVE(SESSION_ACK_FRAGMENT, S ‖ u8(i), 16)`, `S` the 128 B setup secret of M1b §3.2 | initiator at `initiate`; responder when the setup opens |
| Content chunk | none: slot 4 is random, never acknowledged | — |

- **API.** `Session::encrypt` returns the envelope and its `ack_secret`. `Device` events gain `Event::Ack { envelope_ref, ack_secret }`:
  - at the sender, after each ratchet `Emit`, and for each fragment `Emit`;
  - at the recipient, after `RECV ok`, and after a setup opens (one per fragment index).
- `Event::Ack` is not a transcript record, so the M1 transcripts are unchanged (tested against `transcripts.sha256`).
- **The recipient produces** an ack the first time it decrypts. A duplicate delivery is answered from the ack table.

### 4.3 Ack table

- `ack_commit → (ack_secret, expiry_min)`; at most `ACK_TABLE_MAX` (50 000) entries. When full, the entry with the soonest expiry goes first (ties: lowest commit).
- **An entry is created only**:
  - (a) by the recipient, for its own ack, with the bundle's expiry;
  - (b) by a node that holds a bundle with that commit and receives a secret that hashes to it, with the expiry of the held bundle (the latest over the copies it held);
  - (c) by the sender, when it receives such a secret for one of its own bundles.
- The sender keeps its own secrets privately (to verify) and does **not** offer them until (c) happens.
- **Purge (case P).** A held bundle whose commit is in the table is deleted, and admission refuses it (§10.3).
- Entries are dropped at their expiry.

### 4.4 Exchange (contact step 2)

Both sides, symmetric. All of it is counted against the link's byte budget.

1. Each side sends `AckOffer`: a Bloom filter (§3.6) of up to `ACK_OFFER_MAX` commits from its ack table, newest first (by entry creation time, then commit).
2. Each side tests the commits of the bundles it holds (slot 4 of each) against the peer's offer. It sends `AckRequest` with the matches, at most `ACK_REQUESTS_MAX` for one offer, within the limits below. Each request costs one token of the link's bucket (§10.4); without a token it is not sent.
3. Each side answers an `AckRequest` with `AckReply`: the secrets for the requested commits that it holds, in request order. Commits it has no secret for are omitted.
4. The asker hashes each secret, purges the matching bundles, and creates entries by rule (b) or (c). A secret that matches nothing it holds is dropped; nothing unverified is stored.

5. *(E1)* After the peer's `AckOffer`, each side also sends `AckPush`: up to `ACK_PUSH_MAX` (64) secrets from its main and gossip tables whose commits are not in the peer's offer, main table first, each newest first. A received pushed secret that matches a held bundle (or an own secret) is verified as in step 4 (rules b, c). Otherwise it goes to the **gossip table** (§16).

The exchange repeats on a standing link when the ack table gained entries (§6.6).

**What an `AckRequest` must not tell (M5a, 2026-12-23; orch's rulings, issue #1, 7987812276 and 7988123579).** Each commit in it tells the peer of a bundle that this device holds. Before, an offer of 8 bytes with every bit set was answered with the commits of the 64 oldest, an own bundle that had never left the device among them. So:

1. **An own bundle that has not gone out is not asked for.** No ack for it can exist. After a restart that is one of which `relay.db` has no hand-over, until it goes out again.
2. **A bundle in its mix delay is not asked for** until the delay is over.
3. **An offer with more bits set than an honest one counts as empty:** 7 for each of its `n` items, and in a larger one the average (50.4 % of its size) and 6 standard deviations. An honest offer never comes there. Its peer gets the pushes that an empty offer gets.
4. **A limited number,** beyond the commits that the peer knows: those of bundles that it gave to this device, or got from it since its last summary, or that this anchor holds and its client has had.
   - for one link `ACK_REQUESTS_LINK`, for all links together that are not bound (M4 §15.15) `ACK_REQUESTS_STRANGERS`: so many at once, refilled evenly over an hour;
   - which ones are named is drawn at random among those that match, and the message is sorted. The oldest first would be the same list each time, and so a mark of the device.
   - Before, a link had 64 in its whole life: on one that lasted, the sender heard of no delivery after that.

What a stranger learns with an offer a second, of 1 000 bundles held, an author's own as well as a relay's: about 120 in the first hour and 50 in each one after; when it comes back as somebody new each minute, about 220 and 90. An honest device asks for at most 14 on a link in an hour in A1, and 31 on all links. An ack that is not asked for comes with the peer's pushes (point 5).

---

## 5. Bundle building (envelope → bundle → envelope)

### 5.1 Fields

| Field | Ratchet message (text, pointer, ack, setup `F`) | Fragment of a setup or contact request | Content chunk |
|---|---|---|---|
| `kind` | msg | msg | msg |
| `priority` | 2 ⚑ (Q5) | 2 | 2 |
| `copies` | `SPRAY_COPIES` (8) | 8 | 8 |
| `hops_left` | `BUNDLE_HOPS_INITIAL` | same | same |
| `expiry` | `now_min + 72·60`, less a drawn part (M5a §5.3 rule 5) | same | same |
| tags 0–3 | recipient device tag; 3 mailbox tags (§5.2) | contact mode: as a ratchet message. Invite mode: `invite_tag`, then up to 3 of the inviter's mailbox tags for the epoch (M1a invite bundle rows) | account tag; 3 mailbox tags (§5.3, C1) |
| tag 4 | `ack_commit` | `ack_commit` of fragment `i` | random |
| payload | 408 B: the 400 B envelope under its cover (M1b §6.7) | same | same |
| postage | minted to `RouteParams.min_postage_msg` | same | same |

- **The same start values for every envelope** *(2026-12-24; M1b §6.7)*, as built since M3 (`outbound::unstamped_with`). The table had priority 0 and 12 copies for fragments and priority 3 for chunks: values that say what is in the bundle.
- **Fixed by M0 §6.2**: `bundle_id` (over the immutable bytes) and the random fill of unused tag slots.
- **Back**: a received bundle's payload is the envelope under its cover (M1b §6.7), taken off by the node with the tag in slot 0 and handed to `hp-session` unchanged when `mine()` matches an own device or account tag (§7.5).

### 5.2 Mailbox tags of a bundle

- The recipient account's mailboxes are `0..m`, `m ≤ 5`. The sender draws 3 distinct indices uniformly (fewer if `m < 3`) from its rng: a Fisher-Yates shuffle, then the first 3.
- **In the sim**, the spike's per-message choice is used instead (its `mb` list), so the message set equals A1's.
- Unused slots are random (§2.2 step 3).

### 5.3 Content chunks (answer A, R1)

- One set of chunk bundles per recipient **account**. The sender's own other devices form a second account with the own mailbox tags.
- **Every chunk** *(C1)*:
  - tag 0 = the recipient account's account tag for the current epoch;
  - tags 1–3 = 3 of its mailbox tags, drawn once per account and content object;
  - tag 4 random; never acknowledged.
- Every device of the account matches directly. Ratchet messages and fragments carry the device tag, never the account tag.
- **Reported separately** by the sim (§12.9).

---

## 6. Route messages (`hp-wire` module `route`)

### 6.1 Carriage (⚑ Q3)

- M0 frame type `0x05`, body:

  `channel (1) = 0x01 ‖ msg_type (1) ‖ msg_seq (2) ‖ part (2) ‖ parts (2) ‖ data (≤ cap − 8)`

- `msg_seq` counts route messages per link direction from 0. `parts` is `1..=64` and `part < parts`.
- A message is the concatenation of its parts' `data`, in part order. Parts arrive in order because the link is an ordered pipe; a gap or a repeat is a protocol error that closes the link.
- **Bundles** travel in frame type `0x02` (M0 §6.1), one per S frame, up to two per M frame.

### 6.2 Messages

| `msg_type` | Name | Layout | Notes |
|---|---|---|---|
| `0x01` | `Hello` | `ver u8 = 1 ‖ period u64 ‖ frame u8 (0 S, 1 M) ‖ flags u8 (bit 0 uplink, bit 1 metered; others zero) ‖ battery u8 (0 unknown, 1 low, 2 mid, 3 high) ‖ store_free_kib u32 (0 no foreign bundles, else room; sent: 0 or 1)` | 16 B |
| `0x02` | `AckOffer` | `n u16 ‖ m_bits u32 ‖ bitmap (m_bits / 8)` | §4.4; `n ≤ ACK_OFFER_MAX` |
| `0x03` | `AckRequest` | `n u16 ‖ n × commit (8)` | `n ≤ ACK_REQUESTS_MAX` |
| `0x04` | `AckReply` | `n u16 ‖ n × secret (16)` | `n ≤ ACK_REQUESTS_MAX` |
| `0x05` | `Interest` | `period u64 ‖ PositionSet (b = 15)` | §3.3 |
| `0x06` | `Summary` | `n u16 ‖ m_bits u32 ‖ bitmap` | §3.6; `n ≤ SUMMARY_MAX` |
| `0x07` | `SketchRequest` | empty | |
| `0x08` | `SketchReply` | `4 × (period u64 ‖ PositionSet (b = 15))` *(G3)* | newest first; any other `b` rejected |
| `0x09` | `Reach` (`R1`) | `period u64 ‖ PositionSet (b = 14)` | §9 |
| `0x0A` | `AckPush` *(E1)* | `n u16 ‖ n × secret (16)` | `n ≤ ACK_PUSH_MAX` |
| `0x0B` | `GatewayIds` *(F1)* | `n u16 ‖ n × bundle_id (16)` | `1 ≤ n ≤ GATEWAY_IDS_MAX` (64) |
| other | — | rejected | |

Every decoder rejects trailing bytes, out-of-range counts, `m_bits` not a multiple of 8 or outside `64..=SUMMARY_MAX·10` rounded, and unknown versions.

### 6.3 Size and splitting

- The largest message is a dense 2^15 `SketchReply` *(G3)*: 4 × (8 + 4 + 4 096) B = 16 432 B, which is 35 S frames.
- The encoder splits a message into parts of `cap − 8` bytes (483 on S, 995 on M).

### 6.4 Procedure per contact (ALGORITHMS §3)

- At link up, both sides queue, in this order:
  1. `Hello`;
  2. `AckOffer`;
  3. `Interest`;
  4. `Reach` if the device has other neighbours.
- **On receiving the peer's `Interest`**: queue case-D bundles (§7.3) by priority, then oldest first. Then send `Summary`, and `SketchRequest` if the device holds any focus-phase bundle (copies 1, not `mine`, no D match).
- **On receiving the peer's `AckOffer`**: queue an `AckRequest`. On an `AckRequest`: queue an `AckReply`.
- **A peer may ask as often as it likes; what waits for it stays bounded** (orch, 2026-12-27). While `ANSWERS_WAIT_MAX` (128) or more frames of route messages wait for a link, its `SketchRequest` and its `AckOffer` are answered later: once, the newest one, at the first tick at which all of them have gone. Its `AckRequest` is dropped; it names them again after a later offer. Of the ids it lists in `GatewayIds`, `GATEWAY_IDS_KEPT` (16 384) are remembered.
- **On one link the sketch is given at most once in 10 s** (`SKETCH_ANSWER_EVERY`, an implementation constant; the Stand-in's finding 2, 2026-12-27). A `SketchRequest` that comes sooner is answered once, at the first tick at which the time is over and nothing waits for the link. Without this, one small frame asked again and again made the device send up to 16 KiB each time, on mobile data too. A peer that keeps to the protocol asks with its summary, every 30 s, and after an `Interest`. Only if an `Interest` follows another within 10 s does it wait: what it forwards is then planned up to 10 s later. What is for the device itself (case D) goes at once, as before.
- **And its `Interest` and `AckOffer` are answered at most once a second** (the Stand-in, 2026-12-27; provisional, for orch). For each link and each of the two, `ANSWERS_AT_ONCE` (4) are answered at once; after them one in `ANSWER_EVERY` (1 s), the newest one, at the first tick at which it may be and nothing waits for the link. An `Interest` waits, as the other two questions do, while `ANSWERS_WAIT_MAX` frames wait for the link: its summary could pile up without a limit there.
  - *Why:* a filter and an offer are each held against every bundle and ack that is here. Without a limit, a peer with a few hundred small frames a second keeps the device busy, and empties its battery.
  - *What an honest peer notices:* a new filter counts at once for every bundle that comes from then on. Only what was held before waits for up to 1 s, and only after more than four new filters in a few seconds. The acks of a busy neighbour come together once in a second, not at each tick.
- **On receiving the peer's `Summary`** (and `SketchReply` if requested): evaluate the forwarding cases for every held bundle and queue the transfers in transmit order (§8.2).
- Steps 5–7 (`Summary`, sketch, transfers) are re-evaluated every 30 s (`CONTACT_REEVALUATE`) on a standing link. Steps 2–3 (`AckOffer`, `Interest`) are re-sent when their content changed: a new period, or new ack-table entries.

### 6.5 Byte budget and link drop

- Each direction has a budget per sim step: 500 kB on Bluetooth, unlimited in "unlimited" mode. Queued frames go out in order until it is spent; the rest waits for the next step if the link stands.
- **A link drops at the end of the last step in which the pair was in range.** Unsent frames are discarded, and an incomplete multi-part message is discarded at the receiver. A bundle frame is never split, so a bundle is either fully received or not at all.

### 6.6 Standing links

- A link stands while the pair is in range in consecutive steps.
- The 30 s re-evaluation happens at every third step after link up.
- After each step, if either side gained ack-table entries during it, both re-send `AckOffer` at the start of the next step.

---

## 7. Forwarding (ALGORITHMS §4.2)

### 7.1 State per held bundle

- `bytes`, `copies`, `expiry_min`, `priority`, `kind`, `postage_bits`;
- `received_from`: the link id, or `own`;
- `arrival_seq`;
- `eligible_at_ms` (§8.3);
- flags: `uplinked`.

### 7.2 Order of cases for bundle `x` at `A` with neighbour `B`

The first case that applies decides. Slots 0–3 are the routing tags.

```
P  purge     ack_commit(x) ∈ A.acks  or  stored_expiry(x) ≤ now       → delete x
             (stored_expiry: the header expiry; for a mailbox copy arrival + 30 d, C3; for a relay
              copy at most arrival + 72 h, M5a §5.3; an own bundle leaves the store 72 h after it first
              went to a stranger, and is kept aside for case D alone, M5a §5.3)
S  skip      x ∈ B.summary (Bloom test; when it does not count: ALGORITHMS §4.4)  or  x.received_from = this link
             or  now < x.eligible_at
D  deliver   some tag ∈ B.I  and not mine(x)
               → send x with copies 1;  x.copies > 1 ? x.copies −= 1 : keep x   (F2 (7): the last copy
                 stays until its ack or its expiry; a carrier cannot tell a mailbox from the recipient)
D' mailbox   A holds x as mailbox for owner o, and (§7.6, C2):
               per-device x (slot 0 = a device tag of o's device d, any of the last 31 epochs):
                 B.I contains d's current device tag  → send x with copies 1; keep x until its ack or its mailbox expiry
               non-acked x (slot 0 = o's account tag):
                 B.I contains the current device tag of some device d of o, and (bundle_id, d) not yet handed
                 → send x with copies 1; record (bundle_id, d)
L  live      some tag ∈ B.R1, B.R1 not saturated (fill ≤ REACH_SATURATION), and not mine(x)
               → send x with all copies;  keep x with 0 copies (M4 §14.1, M5a: for case D alone)
G  gateway   B.uplink, no tag of x matched D or L on any current neighbour of A,
             (B unmetered or no unmetered uplink neighbour is connected), A has not G'd this
             bundle_id before (E2: once per carrier, not per copy), not mine(x)
               → send x with copies 1;  record bundle_id as uplinked;
                 x.copies > 1 ? x.copies −= 1 : keep   (F3: G costs a spray token)
R  spray     x.copies > 1  and not mine(x)
               → give = floor(x.copies / 2);  send x with copies = give;  x.copies −= give
F  focus     x.copies = 1  and not mine(x)
               a = min over tags of recency(A.H, tag);  b = the same in B's sketch
               b ≤ 1  and  b + FOCUS_MARGIN < a  → send x with copies 1;  keep x with 0 copies (as L)
H  hold      otherwise
```

- **Terminal copies** *(E2, corrected by F1)*: before its case-G transfers on a link, the sender queues `GatewayIds` listing their `bundle_id`s (at plan time in chunks of 64; a G decided later without an announcement gets its own `GatewayIds` first). The receiver flags only listed bundles `via_gateway`. Such a copy takes part only in the oracle exchange (§12.6) and in case D; L, G, R and F never apply to it. Unlisted copies are ordinary. A listed id that never arrives is ignored. The frame `flags` byte stays reserved.
- **P with gossip** *(E1)*: case P and admission also refuse a bundle whose commit is in the gossip table.
- **`hops_left`** *(since 2026-12-30, `docs/reports/spec-audit.md`, fault 5)*: a transfer by D, L, G, R or F sends `hops_left − 1`, but not while the value is `BUNDLE_HOPS_INITIAL`. The author sends that value as it is, and whoever hands it on takes one off in one case of `FIRST_HOP_ONE_IN` = 16 (`hp-route` `params.rs`, node-local, provisional), drawn from the injected `Rng`. Until then each transfer took one off, so the author sent 31 and nobody else did: every neighbour could read who wrote a bundle (HLD §9.1). A bundle with `hops_left = 0` is sent only by D and D'.
- **Effect timing.** A case's effect on `copies`, deletion and flags happens when the bundle frame is sent within the budget (§6.5). A transfer still queued when the link drops has no effect.

### 7.3 Case D first

- On the peer's `Interest`, D (and D') transfers are queued at once, ahead of the summary vector (contact step 4). They therefore skip only on `received_from` and `eligible_at`; the summary vector is not yet known. *(M5a, ALGORITHMS §4.4: those that were there before the link wait for the peer's first summary, at most `FIRST_SUMMARY_WAIT`.)*
- A duplicate at `B` is refused by admission, and the frame still counts as a transmission.

### 7.4 After receiving a bundle

`B` runs admission (§10.3), then:

- if `mine(x)` matches an own device or account tag: hand the envelope to `hp-session` **whatever its header expiry** *(C3)*. If it decrypts, the ack is produced (§4.2) and `x` is not stored. If not (a false positive, or held for a later setup), `x` is stored as a carried bundle, and only while its header expiry has not passed (at most 72 h, M5a §5.3).
  - **Such a copy is not `mine(x)` in §7.2,** so R, G, L, F and D apply to it as to any other, with the copies it came with, from the end of its mix delay *(orch, issue #1, 8014342168)*. As built until 2026-12-24 it was listed in the summary but offered to nobody, so whoever gave it by R, without knowing whose it is, could see that it went no further. The receiver can't tell R from D, and needn't: with one copy only F, L and D are left. Whoever gets it so offers it back once, by D, since this device's filter has the tag; it is refused as a copy that is here.
  - *Exception:* one on a private tag (M4 §6.2) stays. Only this device's anchors get it from its sender, so whoever got it from here would know the inviter.
  - *What stays visible:* a bundle that the session took goes no further either. Two neighbours that compare notes can see that much of every bundle that was received, until its ack comes round;
- if `mine(x)` matches a served mailbox tag: store it in the mailbox store, with expiry `arrival + 30 d`;
- otherwise: store it in the relay store.

### 7.5 Recipient decrypt attempts

A device hands a bundle to `hp-session` only when slot 0, 1, 2 or 3 equals one of its own device or account tags for epochs `e .. e−30` *(C4)*. The trial cost stays with real candidates.

### 7.6 Mailbox duty

- A device serving owner `o` knows `o`'s `mbox_key` for its index and `o`'s `tag_key` and device ids (exchanged inside the session, HLD §8.4). It therefore computes `o`'s current device tags.
- **D'** follows §7.2 *(C2)*:
  - a per-device bundle goes only to the owner device it was addressed to (the mailbox matches slot 0 against that device's tags for 31 epochs) when that device's current tag is in `B.I`; it stays until its ack or its mailbox expiry;
  - a chunk goes at most once to each owner device, recorded as `(bundle_id, device)`.

---

## 8. Transmit order and mix-like forwarding (ALGORITHMS §4.3, brief decision 7)

### 8.1 Sort key

For every pending transfer:

`(class, priority, own_traffic_first, −postage_bits, expiry_min, shuffle)`

- `class`: D and D' = 0, L = 1, G = 2, R = 3, F = 4.
- `own_traffic_first`: 0 if `received_from = own`, else 1.
- `shuffle`: a `u64` drawn per transfer at evaluation (§2.2 step 2). It orders equal keys randomly; this is decision 7's shuffled order.

### 8.2 Deficit round-robin, exact

- Two queues, **own** (`received_from = own`) and **others**, each sorted by the key.
- Every transfer is one bundle frame, so the round-robin reduces to strict alternation: while both queues are non-empty, send one from own, then one from others, starting with own. When one queue is empty, the other goes on alone.
- Route messages are not part of the alternation: a queued route message always goes before the next bundle frame.

### 8.3 Mix delay

- A bundle received from a neighbour gets `eligible_at = arrival_ms + 200 + (u32 mod 1801)` ms, with arrival time as in §12.5.
- It is not forwarded before then (case S); delivery to the device itself (§7.4) is immediate.
- Own bundles are eligible at once.

---

## 9. Live reachability (ALGORITHMS §5)

- `R1(n)` = the OR of the interest filters of `n`'s current neighbours, folded to 2^14. It is sent as `Reach` to each neighbour when it changed, at most every 20 s (`REACH_MIN_INTERVAL`).
- **Fill** = set bits / 16 384. A `Reach` with fill above `REACH_SATURATION` (50 %) is treated as unknown.
- **`PathProbe`, simulated in M2.** A sender with a tag `T ∈ B.R1` sends a probe to `B`, which looks for a current neighbour whose `I` contains `T`:
  - found: the probe succeeds at once;
  - not found: a dead end, which costs `PROBE_TIMEOUT` (2 s) and falls back to bundles.

  The sim counts probes and dead ends (check 2). The probe carries no wire message in M2; M4 and M3 define it.

---

## 10. Stores and admission (ALGORITHMS §6)

### 10.1 Three stores

| Store | Holds | Quota | Eviction |
|---|---|---|---|
| own | bundles this node originated | `OWN_STORE_MAX` 50 MB ⚑ | never evicted; expire only (a full own store refuses new own bundles). M5a: one handed over whole counts against the relay quota too and is evicted there; a full own store drops one past its 72 h, then one with 0 copies, for a new one (M4 §14.1, M5a §5.3) |
| mailbox | bundles held for served owners | `MAILBOX_QUOTA_PER_OWNER` per owner, `MAILBOX_TOTAL_CAP_PHONE` total | per owner by §10.2 key |
| relay | everything else | `RELAY_STORE_DEFAULT`; for a time less after a full disk (M1a §2.9) | §10.2 key |

- A bundle is charged to exactly one store, at 480 B plus `STORE_ITEM_OVERHEAD` 64 B.
- **Invariant**, checked by the sim at every step (check 7): `used ≤ quota` for every store.

### 10.2 Eviction key, lowest evicted first (⚑ Q12)

```
( has_copies,                M5a: a bundle with 0 copies goes first (M4 §14.1), and an anchor's hold
                             that a client has had (M4 §6.1; on a reserved tag's quota the same)
  rank,                      symbol: 7 − priority (0..7);  other kinds: 15 − priority (8..15)
  postage_bits,
  remaining_hours,           floor((expiry_min − now_min) / 60), saturating at 0
  arrival_seq )
```

- Message bundles with a copy left therefore always rank above symbol bundles, whatever their postage (check 4). One with 0 copies does not (ALGORITHMS §6, the exception).

### 10.3 Admission of a received bundle

Refuse when any of these holds:

- decode or `bundle_id` fails (M0 §6.2);
- postage is below `RouteParams.min_postage(kind)`;
- the `bundle_id` is already held;
- `ack_commit` is in the ack table;
- `expiry ≤ now`, except for a bundle with an own tag, which goes to `hp-session` regardless (C3);
- the store is full and the new bundle's key is lower than the lowest held key;
- the link's token bucket is empty.

Otherwise evict the lowest keys until it fits, and store it.

### 10.4 Token buckets per link

- Burst 64, refill 8 per second on M links and 2 per second on S links. One token per received bundle and per `AckRequest` received.
- In M2 there are no authenticated contact sessions at the link level, so no link bypasses the bucket. In M3 the bypass applies to links authenticated as a contact.

---

## 11. `hp-route` API

```rust
pub struct RouteParams { /* §11.1 */ }
impl RouteParams {
    pub fn production() -> Self;                  // from hp_wire::consts only
    #[cfg(feature = "sim")] pub fn with_min_postage(self, msg: u8, symbol: u8) -> Self;
    #[cfg(feature = "sim")] pub fn with_quotas(self, own: u64, relay: u64, mailbox_owner: u64, mailbox_total: u64) -> Self;
}
pub struct Router { /* stores, tag sources, filters, sketch, acks, links */ }

pub enum Input {
    Tick,
    LinkUp { link: LinkId, frame: FrameSize, peer_uplink: bool, peer_metered: bool, link_secret: [u8; 32] },
    LinkDown { link: LinkId },
    Frame { link: LinkId, plaintext: Vec<u8> },
    Budget { link: LinkId, bytes: u64 },            // bytes this direction may send now
    Own { bundle: Bundle, ack_secret: Option<[u8; 16]> },
    AckProduced { ack_secret: [u8; 16], expiry_min: u32 },
    DecryptFailed { bundle_id: [u8; 16] },
    SetSources { own_devices: Vec<TagSource>, mailbox_duties: Vec<MailboxDuty>, constants: Vec<[u8; 8]> },
    OracleBundle { bundle: Bundle },                 // received over the internet (§12.6)
}
pub enum Output {
    Frame { link: LinkId, plaintext: Vec<u8> },
    ToSession { envelope: [u8; 408], bundle_id: [u8; 16] },   // 408 B: with the cover (M1b §6.7)
    OracleSend { bundle: Bundle },                   // an online device's hand-over (§12.6)
    Event(RouteEvent),                               // metrics: transfers by case, purges, evictions, probes
}
```

- **`RouteParams::production()`**:
  - postage `POSTAGE_BITS_MSG` / `POSTAGE_BITS_SYMBOL`;
  - the constants of §13 and HLD §17;
  - quotas `RELAY_STORE_DEFAULT`, `MAILBOX_QUOTA_PER_OWNER`, `MAILBOX_TOTAL_CAP_PHONE` and `OWN_STORE_MAX`.

  A test asserts each value. The `sim` feature is never enabled by a production crate; `hp-sim` enables it.
- **`Router` does not depend on `hp-session`.** The node (in M2, `hp-sim`) passes envelopes between them.

### 11.1 `RouteParams` fields

`min_postage_msg`, `min_postage_symbol`, `spray_copies`, `spray_copies_priority`, `hops_initial`, `filter_bits_log2` (15), `heard_bits_log2` (14), `heard_bits_s_log2` (13), `bucket_s` (1800), `buckets` (4), `useful` (2), `focus_margin` (0), `reach_saturation_pct` (50), `ack_offer_max`, `ack_requests_max`, `ack_table_max`, `summary_max`, the four quotas, the token-bucket burst and rates, `mix_delay_ms` (200, 2000), `reevaluate_ms` (30 000), `reach_min_interval_ms` (20 000), `sketch_cache_ms` (300 000).

---

## 12. Simulator (`hp-sim`)

### 12.1 Binary

```
hp-sim a1        [--seeds 1,2,3] [--mode bt|unlimited|both] [--acks production|gossip|both]
hp-sim checks    [--check 2|3|4|5|6|7|8|9|10]
hp-sim scale     [--devices 2000]
```

- Every run prints its parameters, the metrics table and a result hash (§12.10).
- Seeds run in parallel threads; each seed's result depends only on that seed.

### 12.2 The ported model (decision 2)

- **The trace** is `model::trace(seed, roam)` (step 0, hash-checked).
- **Run setup.** The spike's `run()` setup is ported exactly, with the same SplitMix64 stream `Rng(seed·104729 + 17)` and the same order of draws:
  - the online set;
  - friends (8 per device, 70 % from the home community);
  - mailboxes (up to 5 of the friends);
  - 400 messages `(t, src, dst, mb)`, the recipient in another community, `t < 2160` steps, and `mb` the spike's 3 shuffled mailboxes.
- A test hashes the setup and compares it with a `setup-hash` mode added to the spike, as `trace-hash` was.
- **Start time** `T0 = 300·86400 + 5·3600 + 1234` s, as in the spike.
- **Accounts.** One account with one device per node, as in A1.
- **Identifiers.** The sim derives each node's account id, device id, `tag_key`, `mbox_key_i`, DIK and SPK from `DERIVE(SIM_KEY, u64_be(seed) ‖ u16_be(node) ‖ name)`.

### 12.3 Sessions and payloads (decision 8)

- **Before the run**: for each distinct `(src, dst)` pair of the message list, `src` runs a contact-mode setup with `dst`. The setup fragments are handed directly to `dst`, outside the measured traffic and without the radio.
- **At step `t` of message `j`**: `src`'s `hp-session` device sends a Text `"message <j>"` to `dst`'s account. The single ratchet envelope becomes a bundle (§5), given to the router as `Own`.
- **Delivery** = `dst`'s `hp-session` returned `RECV ok` for that envelope. The time is the step's time plus the receiving frame's offset (§12.5).

### 12.4 Links

- **Link key**: `DERIVE(SIM_LINK, u64_be(seed) ‖ u16_be(a) ‖ u16_be(b) ‖ u32_be(first_step), 32)`. Per direction, it keys a `CounterAead` (M0) with its own counter. `link_secret` is the same value (§3.6).
- **Bluetooth mode** *(C5)*:
  - S frames (512 B on the wire);
  - **gated**: 500 kB per step per device and direction (`SIM_BT_BYTES_PER_STEP`), shared by the device's links in pair order, so its first contact in the order may use it all;
  - **reported beside it, without a gate**: the same budget per link;
  - all route messages and bundle frames count against it.
- **Unlimited mode**: M frames, no budget.
- **Processing order within a step.** Contacts are processed in the sorted pair order of the trace. For each contact, the two directions are exchanged round by round. A round delivers every frame each side had queued at its start, within the remaining budget, A→B then B→A. This continues until neither side queues anything or the budgets are spent.
- A node in several contacts processes them in pair order, its state carrying over between them (as in the spike).

### 12.5 Time within a step

- **Arrival time.** A frame carried in round `r` arrives at `step_start + (bytes sent in this direction before it, including itself) / 50 kB/s`, capped at `step_start + 10 s`. That is the arrival time of §8.3. In unlimited mode, the offset is 0.
- **Mix delay across steps.** A bundle whose `eligible_at` falls in a later step waits for that step.

### 12.6 The internet oracle (decision 4)

- At every step, each online device registers its exact current tags (§3.1) with the oracle.
- **Exchanges.** After all contacts of the step, each online device `a` in ascending index order looks up the routing tags (slots 0–3) of each held bundle `x`:
  - device tag of `x` registered by an online recipient: hand `x` over (copies 1). The recipient decrypts and acks directly within the exchange, so `a` creates its entry by rule (b) or (c);
  - otherwise, if `a` does not hold `x` as a mailbox and `x` is not `mine`: hand one copy to each online mailbox registered for a slot-1–3 tag that does not yet hold `x`, decrementing `copies` while it is above 1 (the spike's rule);
  - a mailbox `a` hands `x` only to the online owner's devices (§7.6).
- **Case G.** A bundle received by an online device through case G enters this exchange in the same step.
- **Counting.** Each hand-over is one transmission. A lookup that finds nothing is free; the holder waits.
- **Ack board** *(E3)*: an online recipient posts each ack it produces to the oracle's ack board, keyed by commit. At each oracle exchange, every online device looks up the commits of the bundles it holds and purges every bundle whose secret comes back (rule b). Posts and lookups are counted separately and are not transmissions. Radio carriers learn those acks from online neighbours through E1.

### 12.7 Symbol bundles (check 4)

- **Source.** A configurable number of nodes emit synthetic symbol bundles, with random `object_id`, symbol and MAC from stream `"symbols"`.
- **Fields.** Priority 0–7 (the media layer), copies 1 and postage at the sim minimum. Their tags are random, so they are carried, not delivered.

### 12.8 Clock offsets (check 5)

- Each node has an offset drawn uniformly from ±10 min (stream `"clock"`). Its `now_ms` for periods, epochs, buckets, expiry and token buckets is true time plus that offset.
- Mobility and links use true time.

### 12.9 Metrics (exact definitions)

| Metric | Definition |
|---|---|
| delivered | messages whose envelope `dst` decrypted by the end of the run, over 400 |
| median delay | median over delivered messages of (decryption time − generation time), minutes |
| transmissions per message | message bundle frames sent over any link, plus oracle hand-overs of message bundles, over the number of messages. A frame counts when sent, accepted or not. Fragments of setups made before the run are excluded |
| transmissions by case | the same, split by D, D', L, G, R, F and oracle |
| chunk transmissions | the same for chunk bundles, reported separately (answer A) |
| false hand-overs | D transfers to a node with no own device tag and no served mailbox tag among the bundle's slots 0–3, per message |
| ack traffic | `AckOffer` bytes, requests, replies and purges per contact |
| bytes per contact | sealed bytes per contact (both directions), mean and 95th percentile, split by message type |
| sizes | encoded `Interest`, `SketchReply` and `Reach` sizes, mean and maximum; sketch fill per bucket |
| store fill | the maximum of `used / quota` per store kind, over all nodes and steps |
| hops used | `hops_initial − hops_left` of each delivered bundle: the distribution and its maximum (check 10). Since 2026-12-30 the hand-overs of the first value mostly don't count (§7.2, `hops_left`), so it's less than the way was long |
| probes | `PathProbe`s sent, dead ends, dead-end rate (check 2) |
| ack rule comparison | the whole table rerun with the spike's gossip acks (full ack-set exchange at every contact, ideal verification) beside the production rule (answer B) |

### 12.10 Result hash and determinism (check 9)

- **Result hash**: BLAKE3 over, for each message in order, `u32(delivery step or u32::MAX) ‖ u32(decryption offset ms)`, followed by the metrics table in a fixed binary order.
- **Check 9**: two runs of each seed must give the same hash.

### 12.11 Wire tap (check 8, ⚑ Q4)

- **Recording.** Every frame is recorded sealed (512 or 1024 B) and opened (the plaintext).
- **Searched for**: every 8-byte window of each node's
  - account id (32 B), device id (16 B);
  - DIK public key (1 216 B), SPK public key (1 216 B), AIK public key (as present in the sim);
  - `tag_key`, `mbox_key_i`;
  - the safety-code input (M1a: both accounts' id and AIK for every contact pair);
  - every `ack_secret`, limited by Q4: in sealed frames always, and in opened frames before the recipient produced it.
- **Method**: a hash set of the windows; every 8-byte window of every recorded frame is looked up. A hit fails the check and is reported with the frame and offset.

### 12.12 Scenarios for the checks

| Check | Scenario |
|---|---|
| 1 (A1) | seeds 1–3; 0 %, 10 % and 30 % online; and the easier mobility (seeds 101–103, 15 % roaming, 0 % online). Bluetooth per device (gated), Bluetooth per link and unlimited; production and gossip acks. The dead-end rate of the probes the A1 runs actually send |
| 2 | a star of 1 node with 8 neighbours, each with 8 of its own, random tags; 10 000 probes for random tags; then 30 neighbours for saturation |
| 3 | a node with a full relay store of strangers' bundles and 20 own bundles meets a neighbour for one 10 s Bluetooth contact; the time at which its last own bundle leaves must be ≤ 5 s |
| 4 | property test on the store, plus a sim run with a small relay quota and symbol sources |
| 5 | check 1 at 0 % online with clock offsets, against the synchronised result |
| 6 | 2 000 devices, area `2000·√10` m, 4 000 messages (⚑ Q7), seed 1, Bluetooth |
| 7 | every run: the store invariant at every step |
| 8 | every run: the wire tap |
| 9 | every run twice: equal result hashes |
| 10 | check 1's hop distribution; a proposed `BUNDLE_HOPS_INITIAL` (the constant is not changed) |

---

## 13. Constants (new, ⚑, for `consts.rs` and HLD §17)

| Name | Value | Use |
|---|---|---|
| `ACK_SECRET_LEN` / `ACK_COMMIT_LEN` | 16 B / 8 B | §4 |
| `MAILBOX_HOLD_EPOCHS` | 31 | §3.3, C4 |
| `ACK_PUSH_MAX` | 64 | §4.4, E1 |
| `ACK_GOSSIP_MAX` | 20 000 | §16, E1 |
| `GATEWAY_IDS_MAX` | 64 | §7.2, F1 |
| `ACK_TABLE_MAX` | 50 000 | §4.3 (ALGORITHMS §6) |
| `ACK_OFFER_MAX` | 400 | §4.4 |
| `ACK_REQUESTS_MAX` | 64 per message | §4.4 |
| `ACK_REQUESTS_LINK` | 64 at once and in an hour, for one link | §4.4 (M5a) |
| `ACK_REQUESTS_STRANGERS` | 128 at once and in an hour, for all links that are not bound | §4.4 (M5a) |
| `SUMMARY_MAX` | 2 000 | §3.6, Q10 |
| `SUMMARY_RELEASED_S` | 6 h | §3.6, G1 |
| `BLOOM_BITS_PER_ITEM` / `BLOOM_HASHES` | 10 / 7 | §3.6 |
| `SKETCH_CACHE` | 5 min | §3.5 |
| `CONTACT_REEVALUATE` | 30 s | §6.4 |
| `REACH_MIN_INTERVAL` | 20 s | §9 |
| `PROBE_TIMEOUT` | 2 s | §9 |
| `MIX_DELAY_MIN` / `_MAX` | 200 ms / 2 s | §8.3 |
| `TOKEN_BURST` / `TOKEN_RATE_M` / `TOKEN_RATE_S` | 64 / 8 per s / 2 per s | §10.4 |
| `OWN_STORE_MAX` | 50 MB | §10.1 |
| `STORE_ITEM_OVERHEAD` | 64 B | §10.1 |
| `ROUTE_MSG_PARTS_MAX` | 64 | §6.1 |
| `POSITION_SET_DENSE_MAX` | 4 096 B | §3.4 |

Sim-only values, which live in `hp-sim` and not in `consts.rs`: `SIM_BT_BYTES_PER_STEP` = 500 kB, `SIM_MIN_POSTAGE` = 8 bits (Q6), `SIM_CLOCK_SKEW` = ±10 min.

## 14. Tests, vectors, fuzz targets, benchmarks

- **Round trips and golden vectors**: every message of §6.2, `PositionSet` (Golomb-Rice and dense; empty; full), and the route-frame body of §6.1 including multi-part messages.
- **Function vectors**: `positions`, `salt_key`, `bloom_positions`, `ack_commit`, both ack derivations, `r` for `n` in {1, 96, 381, 5000}, and folding.
- **Unit and property tests**:
  - forwarding cases P–H, one test per case and per guard;
  - the deficit round-robin alternation;
  - mix-delay eligibility;
  - the eviction key ordering (check 4);
  - the store invariant under random puts;
  - admission refusals;
  - token buckets;
  - the ack exchange: only verified secrets stored, junk ignored, the request cap;
  - the heard-sketch rotation and recency;
  - clock-skew handling of ±1 period;
  - `RouteParams::production()`.
- **`hp-session`**: `Event::Ack` at both ends for ratchet messages and fragments; the M1 transcripts unchanged.
- **Fuzz targets** (10 min each, in WSL): one per decoder of §6 (`route_msg`, `position_set`, `route_frame_body`), and `router_frames` (arbitrary frames into a router with a populated store).
- **Benchmarks (A2 rows with production code)**, desktop and phone core 7 (and cores 0–1):
  - tag and position derivation;
  - building an interest filter;
  - encoding and decoding `Interest`;
  - the 2 000-tag and 100 000-tag scans;
  - the hourly recomputation;
  - store evict + insert at 400 000;
  - the duplicate check;
  - postage verify and mint at 18 bits;
  - plus a full contact evaluation with a full relay store.

## 15. Build order

1. Labels, `hp_session` ack export with the transcript test.
2. `hp-wire` route types with vectors and fuzz targets.
3. `hp-route`: tags and filters, sketch, acks, stores, forwarding, contact procedure, `Router`.
4. `hp-sim`: the run-setup port with its spike hash, links, oracle, metrics, wire tap, checks, binary.
5. The acceptance runs of the brief, step 3.

---

## 16. Amendments after the first A1 run (`docs/spec/M2-run1-answers.md`)

**E1. Verifiable ack gossip.**
- `AckPush` (§6.2), sent after the two `AckOffer`s (§4.4 step 5).
- **The gossip table** holds `commit → (secret, arrival)`, at most `ACK_GOSSIP_MAX` (20 000) entries, oldest arrival dropped first. An entry with no match expires after `BUNDLE_MAX_LIFETIME`. It serves case P, admission, the node's own offers (after the main table's entries, within `ACK_OFFER_MAX`), pushes and `AckReply`.
- **Promotion.** An entry that matches a held bundle moves to the main table under rule (b), with that bundle's expiry.
- **Junk** can push genuine gossip entries out, never main-table entries (tested). The request/reply exchange of §4.4 is unchanged.

**E2. Copies received by G are terminal on radio** (§7.2):
- the `via_gateway` flag, with the reading above;
- `uplinked` per `bundle_id` at a carrier;
- G is evaluated after S.

**E3. The oracle's ack board** (§12.6).

**E4. Sim-only diagnostics of the 0 %-online delivery gap**, each switchable separately (`RouteParams::with_diag`, sim feature only; production values unchanged):
1. usefulness `b ≤ 2` (three buckets, as the spike's window);
2. re-evaluation at every 10 s step;
3. no mix delay;
4. case F allowed back over the link the bundle came from (no `received_from` skip).

Results are reported in `docs/reports/M2.md`. The production code changes only after the orchestrator's decision.

## 17. Amendments after the second A1 run (`docs/spec/M2-run2-answers.md`)

**F1.** `GatewayIds` (§6.2, §7.2) replaces the E2 reading. Only listed copies are terminal.

**F2.** Three sim-only diagnostics, at 0 % online with gossip acks, seeds 1–3:

| Diagnostic | Delivered | Tx per message |
|---|---|---|
| (5) the spike's timestamped sketch | 95.8 % | 27.0 |
| (6) an exact summary vector | 95.4 % | 25.4 |
| (7) case D keeps the last copy | 98.2 % | 32.0 |

Under the fixed decision rule, **(7) is the production rule for case D** (§7.2): a carrier keeps its last copy after a case-D hand-over until it sees the ack or the copy expires. (5) did not close the gap, so ALGORITHMS §2's four-bucket sketch stays. The diagnostics (5) and (6) remain sim-only switches.

**F3** (appended to `docs/spec/M2-run2-answers.md`). With (7), 30 % online cost 28.8 tx/msg, over the ≤ 25 gate, so case G now costs a spray token (§7.2): `copies − 1` while above 1, the last copy never dropped. 30 % online: 99.6 % / 28.8 without F3, 99.5 % / 26.4 with it. It still misses ≤ 25, which is reported, not tuned further.

## 18. Amendments after the scale diagnosis (`docs/spec/M2-scale-answers.md`)

**G1.** The summary vector also lists the bundle_ids the node released in the last `SUMMARY_RELEASED_S` = 6 h, within `SUMMARY_MAX` (§3.6), so case S skips a hand-back to any earlier holder. It is production; `RouteParams::production()` pins it. Measured before adoption: A1 98.4 % / 29.6, 99.3 % / 31.3 and 99.6 % / 25.3 at 0 / 10 / 30 % online. At 1 000 devices, revisits fell from 42.9 % to 1.4 % of F moves and tx from 136 to 95 per message. Focus on the device tag only, (d), was not adopted.

**G3** (`docs/spec/M2-scale-answers.md`). The heard sketch is kept and sent unfolded at 2^15 on every link (`HEARD_BITS` = 32 768; `HEARD_BITS_S` removed), §3.5 and §6.2. `SketchReply` accepts only `b = 15`. Measured at 1 000 devices before adoption: 79.3 % delivered at 39.0 tx/message, with 97.5 % of F moves backed by a real contact in the last hour, against 76.0 % / 95.0 / 24.4 %; bytes per contact +50 % (mean 52.9 kB, p95 190 kB). A1 was neutral. The route wire has not shipped; the frame version stays `0x01`, and the golden vectors `route_sketch_reply` and `route_part_first` are regenerated.
