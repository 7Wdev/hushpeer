# M5b layouts: groups on the wire and in the stores

**Status: second draft, 2026-12-30, with orch's review of the first (8205053248) worked in. No code is written.** It belongs to `docs/spec/M5b-groups.md` (below: "the spec") and is approved with it. Every size here is worked out by `docs/reports/group-models/layouts.py`.

**Conventions,** as everywhere in `hp-wire`:
- Numbers are big-endian. `(n)` is a length in bytes, `×` repeats. An `ObjectRef` has 65 B (M5a §7.4). `anchors` is `count (1, 0..=3) ‖ (endpoint (18) ‖ node_key (32)) × count`.
- `DERIVE(label, input, n)` is BLAKE3's `derive_key` with that label, `n` bytes. `KEYED(key, input)` is BLAKE3 keyed.
- A decoder refuses an unknown kind, a flag that isn't named here, a list that isn't in the order said, and trailing bytes. An encoder never writes what its own decoder refuses.
- **Numbers** come from orch's table, `docs/wire-numbers.md`: M5b's own ranges. *Two that the table lacks, please add them:* cover kinds 6 and 7, and AD type 0x12.
- **Where the code goes:** new files, so that M5c's piece 2 isn't in the way. `hp-wire`: `group.rs`, `group_op.rs`, `group_records.rs`. The enums in `session.rs`, `sync.rs`, `devlink.rs` and `backup.rs` get their new values and nothing else.

---

## 1. Keys and tags

```
secret_id           = DERIVE(GROUP_SECRET_ID, group_secret, 4)
group_ref           = group_id[0..8]
inbox_key(account)  = DERIVE(GROUP_INBOX, group_secret ‖ account_id, 32)
mbox_key(i)         = DERIVE(GROUP_MBOX, inbox_key ‖ u8(i), 32)               i = 0, 1, 2
door_sub(s)         = DERIVE(GROUP_DOOR, door_key ‖ u8(s), 32)                 s = 0, 1, 2
device tag          = KEYED(inbox_key,   "gdev" ‖ device_id ‖ u64(epoch))[0..8]
mailbox tag         = KEYED(mbox_key(i), "gmbx" ‖ u64(epoch))[0..8]
door tag            = KEYED(door_sub(s), "gdor" ‖ u64(epoch))[0..8]
merged secret       = DERIVE(GROUP_MERGE, smaller ‖ larger, 32)                (spec §4)
```

- A second group with a `group_ref` that the device has already is refused. Nobody makes one by chance or in 2⁶⁴ tries.
- `epoch` is the day, as in `ALGORITHMS.md` §1. The three strings go beside `TAG_DEV`, and none begins with another tag's string.

**The cover** (M1b §6.7), two new rows:

| Slot 0 is | `kind` | `secret` | `ctx` | Envelope types |
|---|---|---|---|---|
| a group's device tag | 6 | `inbox_key` of the receiver | its `device_id` | `0x11`, `0x13`, `0x17` |
| a door tag | 7 | `door_sub(s)` | zero | `0x16` |

- Under an ordinary device tag (kind 1) `0x17` may come, too: two contacts use their own tags.
- Slots 1 to 3 have up to 3 `gmbx` tags of the receiver, on the days that M5a §5.3 says, or random bytes. A bundle for a group looks like every other one from outside: kind, priority, hops, copies and expiry are those of M1b §6.7.
- **A chunk (`0x12`) never goes under a group's tag.** Long content has a way of its own, §2.3.

---

## 2. Messages

### 2.1 A part of a message, `GroupPart`

`seq (8) ‖ part (1) ‖ parts (1, 1..=8) ‖ state_tag (8) ‖ secret_id (4) ‖ data`

- `seq` ≥ 1 is the device's counter for this group (spec §6.5). All parts of one message have the same. **`seq` 0 is a control object** (§3): never in the graph, no parents.
- `data` of all parts in order is one content object (M1b §9.1). Every part but the last is full. Parts are kept as chunks are (M1b §6.6), for one `(device, seq)` at most once.
- `message_id = DERIVE(GROUP_MESSAGE_ID, group_id ‖ account_id ‖ device_id ‖ content object, 8)`.
- `state_tag`: §4.4.

**The two ways that it travels**

| | Up to 24 devices | More |
|---|---|---|
| In | a device message (M1b §7.1), one for each receiver | an envelope `0x17`, one for all |
| Layout | `dtype (1) = 0x06 ‖ flags (1) ‖ orig_device (16, only with flag bit 1) ‖ group_ref (8) ‖ GroupPart` | §2.2 |
| `data` in one part | 233 B (217 with `orig_device`) | 283 B |
| Text in one part, with one parent | 212 B | 262 B |
| Longest content in 8 parts | 1 864 B | 2 264 B |

- **`0x06`:** flag bit 1 is `resend`, an answer to a gap request, with the device of the same account that wrote it. All other bits are zero. `self_sync` isn't used: own devices are members.
- It's valid only if sender and receiver are both in the group by the receiver's log. **In a member session it's the only device message that carries content;** `Ack` and `Setup` stay as they are, and `Setup` has no content there.

### 2.2 Envelope `0x17`

| Offset | Len | Field |
|---|---|---|
| 0 | 1 | type `0x17` |
| 1 | 2 + 2 | the arc: `from`, `to` |
| 5 | 8 | `hint` |
| 13 | 387 | `XChaCha20-Poly1305(mk, nonce, ad, plain)` |

```
plain (371)  = signature (64) ‖ len (2) ‖ GroupPart (22 + data, = len) ‖ zeros
mk ‖ nonce   = DERIVE(GROUP_MESSAGE, ck_n, 32 + 24)
ck_(n+1)     = DERIVE(GROUP_CHAIN, ck_n, 32)
hint         = DERIVE(GROUP_HINT, hint_key ‖ u32(n), 8)
ad           = 0x17 ‖ hint ‖ group_id ‖ account_id ‖ device_id ‖ u32(gen) ‖ u32(n)
signature    = Ed25519(sign_key, SIG_GROUP_MESSAGE ‖ ad ‖ plain[64..])
E            = BLAKE3(0x17 ‖ envelope[5..400])[0..16]
```

- `ck_n` and `mk` are wiped once used. Kept are the keys of at most `GROUP_SKIP_MAX` (1 000) numbers that were passed over, for 30 days. A chain ends after 1 000 messages or 7 days, so `n` < 1 000.
- **`E` names the envelope without its arc,** the same at everybody. A device's place on the ring is `u16(BLAKE3(E ‖ device_id)[0..2])`. So a helper that hasn't the writer's chain yet can pass it on as well. **At most `GROUP_BLIND` (10) of these in 10 min for each group,** and none that came under a secret that has been replaced. *Nobody can say who wrote one that doesn't open, so `GROUP_RATE` doesn't hold it, and one stamp of rubbish with a large arc would cost the others up to 500 (orch).*
- **An arc** is all places from `from` up to but without `to`, across 65 535 to 0 if `to` < `from`. `from = to` is the empty arc. Nobody ever gives away the whole ring as one arc: whoever has it cuts it.
- `seen_envelope` has `E`, not the hash of the 400 B, or each arc would be another message.
- As a `Flow` frame it's taken only if a chain opens it at once (M3 §6.7). Otherwise the answer is "not taken", §5.

**Its ack.** `ack_secret = KEYED(ack_key, E)[0..16]`, then M1b §6.7 as always (`ack_t`, slot 4). `ack_key` is the one that the *receiver* has told the *sender of this copy* (§3, `Hello`): `ack_key(H) = DERIVE(GROUP_ACK, own ack root (32) ‖ group_id ‖ device_id of H, 32)`. A receiver finds the sender by trying: 498 hashes, about 0.1 ms. A copy that fits none is taken without an ack.

### 2.3 Which content

| Content type | In a group |
|---|---|
| `0x01` to `0x05`, `0x0B`: text, reply, reaction, edit, delete, preview | yes. `Delete` also from an admin (spec §5.4) |
| `0x06`, `0x07`: delivered, read | up to 24 devices, to the writer's account alone |
| `0x09`: gap request | up to 24 devices, to the writer's account alone |
| `0x08`: disappearing | no, `SetTimer` |
| `0x0A`: typing | no |
| **`0x0D`, long content:** `inner (1) ‖ ObjectRef ‖ anchors` | more than 8 parts. The object (§5.1, kind 4) is the payload of content type `inner`, one of `0x01`, `0x02`, `0x04`, `0x0B`. Parents and time are those of the outer object, and so is the id |
| `0x0E`: a contact request by the group (spec §9.3) | M5b-2 |

`0x0F` is free.

---

## 3. Control objects

Content types `0x28` to `0x2F`. Each is one part, also in a small group (the largest leaves 9 B). All but `0x2E` and `0x2F` travel in a `GroupPart` with `seq` 0.

| Type | Name | Payload | Len | To |
|---|---|---|---|---|
| `0x28` | `OpNotice` | `op_hash (32) ‖ ObjectRef ‖ anchors (at most 2)` | 198 | all, by §1.5 |
| `0x29` | `SenderKey` | `gen (4) ‖ n (4) ‖ ck_n (32) ‖ hint_key (32) ‖ sign_pub (32) ‖ next_seq (8)` | 112 | one device |
| `0x2A` | `Hello` | `op_key_hash (32) ‖ ack_key (32) ‖ manifest_version (8) ‖ secret_id (4) ‖ flags (1)` | 77 | one device |
| `0x2B` | `Ask` | `what (1) ‖ count (1) ‖ ids` | ≤ 194 | one device |
| `0x2C` | `Heads` | `log (8) ‖ state (8) ‖ unknown (1) ‖ n (1, 0..=4) ‖ op_hash × n ‖ m (1, 0..=8) ‖ message_id × m` | ≤ 211 | one device |
| `0x2D` | `Secret` | `group_secret (32) ‖ door_key (32) ‖ op_hash (32)` of its `RotateSecret` | 96 | one device |
| `0x2E` | `Welcome` | `group_id (32) ‖ ObjectRef ‖ anchors (at most 2)` | 198 | a contact's devices, as an ordinary Inline message |
| `0x2F` | `MailboxGroupKey` | `slot (1) ‖ i (1, 0..=2) ‖ op (1: 1 set, 2 drop) ‖ mbox_key(i) (32) ‖ inbox_key (32)` | 67 | a mailbox contact, Inline. With *drop* both keys are zero |

- **`Hello`** is the first thing that each side says in a member session, and again when one of its fields changes. Flags: bit 0 "please send me your chain". `op_key_hash` is that of §4.1. If it differs from what the log says of that device, the app says so (spec §6.1).
- **`Ask`:** `what` is 1 the present secret, `count` 0; 2 messages, up to 24 `message_id`s; 3 operations, up to 6 `op_hash`es; 4 the keys and signatures of operations, up to 6; 5 a new welcome, `count` 0. The answers are the objects themselves: `Secret`, the `0x17` as it came with an empty arc, an `OpNotice`, a new object of kind 6 in an `OpNotice` with that `op_hash`, a `Welcome`. At most one answer for each kind, asker and minute, and 40 envelopes at a time.
- **`Heads`** names the 4 operations with the largest `(depth, hash)` if there are more, and `log` covers all of them (§4.4). `unknown` is how many operations in it have a key that the sender doesn't know, 255 at most.
- **M1b §9.2's three questions,** for all eight: none can create a session; the last column says to whom; one that comes before its operation or its session waits with what is held (M1a §6.9's limits), and nothing of it is shown.

---

## 4. The log

### 4.1 An operation

| Field | Len | Rules |
|---|---|---|
| `suite`, `fmt` | 1, 1 | `0x02`, `0x01` |
| `group_id` | 32 | zero in `Create` |
| `account`, `device` | 32, 16 | the author |
| `manifest_version` | 8 | of the author's manifest |
| `at_ms` | 8 | the author's clock |
| `n`, parents | 1, 32 × n | 0 to 8 `op_hash`es, ascending, none twice. `n` = 0 only in `Create` |
| `kind`, `len`, body | 1, 2, len | §4.2 |
| `key` | 1 984 | Ed25519 ‖ ML-DSA-65 |
| `signature` | 3 373 | both, over `SIG_GROUP_OP ‖ op_hash` |
| *join key and signature* | 1 984, 3 373 | only in `Devices` with flag bit 0: over `SIG_GROUP_JOIN ‖ op_hash` |

- `op_hash = DERIVE(GROUP_OP, all fields before key, 32)`. `group_id` is the `op_hash` of `Create`. `op_key_hash = DERIVE(GROUP_OP_KEY, key, 32)`.
- 5 459 B without parents and body, about 5.6 KB for a usual one. The largest is a `SetPolicy` for 2 000 devices with 38 KB, so `GROUP_OP_MAX` is 40 KB.
- **Depth** is 1 for `Create`, else 1 more than the deepest parent. It isn't in the operation; each app works it out.
- An operation dated more than `PREKEY_FUTURE_SKEW` ahead of the clock waits. No rule of §6.3 uses `at_ms`; it's for the app, for `until`, and for the door of links.

### 4.2 Kinds and bodies

| Kind | Name | Body |
|---|---|---|
| 1 | `Create` | `nonce (16) ‖ who_may_write (1) ‖ who_may_add (1) ‖ timer_s (4) ‖ name (1 + 1..=64) ‖ description (2 + 0..=512) ‖ has_picture (1) [‖ ObjectRef ‖ anchors]` |
| 2 | `Add` | `count (1, 1..=16) ‖ (account (32) ‖ manifest_version (8) ‖ manifest_hash (32) ‖ join_key_hash (32)) × count, accounts ascending ‖ by_link (1) [‖ link_id (8) ‖ came_by (4)]`. With `by_link` = 1 `count` is 1 |
| 3 | `Remove` | `account (32) ‖ flags (1) ‖ cutoffs`. Flags: bit 0 "this one keeps coming back" (spec §9.2), bit 1 "had left already" (spec §6.4) |
| 4 | `Leave` | nothing |
| 5 | `SetRole` | `account (32) ‖ role (1: 1 member, 2 admin)` |
| 6 | `Mute` | `account (32) ‖ until_ms (8, 0 = without end) ‖ cutoffs` |
| 7 | `Unmute` | `account (32) ‖ cutoffs`: from which counter each device is heard again |
| 8 | `SetPolicy` | `fields (1: bit 0 write, bit 1 add; at least one) ‖ who_may_write (1) ‖ who_may_add (1) ‖ salt (8) ‖ count (2) ‖ (cut_id (8) ‖ seq (8)) × count`. A field that isn't named is 0 |
| 9 | `SetProfile` | `fields (1: bit 0 name, 1 description, 2 picture; at least one) ‖` the named ones, as in `Create` |
| 10 | `SetTimer` | `timer_s (4, 0 = off)` |
| 11 | `TransferOwner` | `to (32) ‖ good_until_ms (8)` |
| 12 | `Accept` | `op_hash (32)` of the offer |
| 13 | `Devices` | `flags (1: bit 0 with the join key) ‖ manifest_hash (32) ‖ ObjectRef ‖ anchors ‖ n (1, 1..=8) ‖ (device_id (16) ‖ op_key_hash (32)) × n ‖ m (1, 0..=32) ‖ device_id × m` revoked, both ascending. The manifest's version is the header's |
| 14 | `RotateSecret` | `DERIVE(GROUP_SECRET_HASH, group_secret, 32) ‖ the same of door_key (32)`, zero if the door key stays |
| 15, 16, 17 | `CreateLink`, `RevokeLink`, `OpenDoor` | M5b-2: `link_id (8)`, for 15 also `approval (1) ‖ max_uses (2) ‖ expiry_min (4) ‖ joins_per_hour (1)` |

- `cutoffs` = `salt (8) ‖ count (1, 0..=40) ‖ (cut_id (8) ‖ seq (8)) × count`, ascending, none twice. **`cut_id = DERIVE(GROUP_CUT, salt ‖ account_id ‖ device_id, 8)`,** and `salt` is drawn anew for each operation (again if two were alike). *A device chooses its own id. With its first 8 bytes in this place, somebody could link a device that is like another member's there, and the group could never be made read-only again (orch).* Who may write or add: 1 all, 2 owner and admins.
- **`Remove`, `Mute`, `Unmute` and `SetRole` about the author themself are refused by the decoder.**
- `TransferOwner` names the author themself only in a withdrawal (spec §6.6). `good_until_ms` is for the app of the one who is asked, and no rule of §6.3 uses it: by a rule on times an owner of before could choose which offers count.

### 4.3 Whose key is it?

*New: the spec said that a key's owner is told in sessions only. With that alone, 249 members would each need a session with every newcomer before they could take its first operation.*

- The adder makes a **join key** for each account that they add: a pair like an operation's, from a seed of 32 B. Its hash is in the `Add`, the seed in the welcome.
- **The newcomer's first `Devices` is signed with it, too,** and lists the `op_key_hash` of each of its devices. So everybody can tell that it comes from whoever got the welcome, with post-quantum signatures.
- Every later device of that account is listed in a `Devices` by one that is there already. A device that comes back without any other (from the 24 words) needs a new `Add`, whose join key counts from then on. A door or a contact in the group sees to that (spec §7.2).
- **Which keys an app takes for an account's:** *(orch, 8205053248; the first draft had it otherwise)*
  1. **What the device itself says in a session** (`Hello`). That has the last word. `Create`'s key counts like it for that device of the first owner.
  2. What a `Devices` lists that is signed by a key known already.
  3. **What a `Devices` lists that is signed with *the first join key by which this account has shown one,*** in the order in which they came to this app. Each app keeps which one it was, as with the first `Accept` of a reign, and hands it on with the state. Never for the first owner.
  - If a session says another key for a device than that `Devices` did, 3 is over for this account, and with it all that rested on it.
- **A second join key changes nothing** but two things. The app says who wrote the second `Add`. And it makes a session with that account, within the limits of spec §5.3: after a removal and a new `Add`, or a restore from the 24 words, the new devices are known from then on.
- **An operation whose key isn't known is in the log and has no effect. It doesn't wait.** What builds on it goes on, and to have seen it still counts as having seen it. Once its key is known, the state is worked out again; an `Accept` counts as having come at that moment. *Only a missing parent makes an operation wait.*
  - *Why not wait:* one made-up operation that some take and others don't would stop all that honest people write after it.
- *Why not "two join keys, so only sessions" (first draft):* an admin about to be removed could add the owner once more and show a made-up `Devices`. Then nearly nobody would have known the owner's key any more, and the removal would have had no effect.
- **Tried in a small model** (`whose_key.py`, 20 000 random logs with a cheat who adds members and the owner again and signs for them):

| | First draft | Now |
|---|---|---|
| A true key that was known isn't any more | **14 513 logs** | **0** |
| A cheat's key is taken for somebody who had shown a `Devices` before | 0 | 0 |
| … for somebody of whom the app has heard nothing yet | 0 | 3 715, until there's a session |
| With a session to everybody: a false key left, a true one missing, two apps that differ | 0 | 0 |

  - *What is left:* a member who was added and hasn't been heard of yet. So the app offers "make admin" and "give the group to" only for people who have been heard in a session.
  - Operations without effect leave exactly one state as well: 2 100 random histories with 15 % of them hidden (the rules of `reigns.py`).
- *What a lying adder can do:* sign in the newcomer's name until that one has been heard in a session, since they know the seed. They could as well have added an account of their own. The device list must be the one of the manifest, which has the account key's signature, so no foreign device reads anything by it.
- *It proves nothing to outsiders:* both keys are made for this group, and nothing in the log ties them to the account's own keys.

### 4.4 `log`, `state` and `state_tag`

```
log       = DERIVE(GROUP_LOG_TAG, group_id ‖ the hashes of all heads, ascending, 8)
state     = DERIVE(GROUP_STATE, S, 8)
state_tag = DERIVE(GROUP_STATE_TAG, log ‖ state, 8)
S         = group_id ‖ reigns (2) ‖ owner (32) × reigns ‖ people (2)
            ‖ (account (32) ‖ role (1: 1 member, 2 admin, 3 owner) ‖ muted (1) ‖ manifest_version (8)) × people, ascending
            ‖ who_may_write (1) ‖ who_may_add (1) ‖ timer_s (4)
            ‖ op_hash (32) that gives the name ‖ … the description ‖ … the picture (zero if none)
```

- A message with a `state_tag` that the receiver doesn't have is no fault: one of the two is behind. The receiver sends `Heads`, at most once in 10 min for each device.
- **"This group has two owners" is said only if `log` is equal, `state` isn't, and `unknown` is 0 on both sides.** With unknown keys the two ask each other first. Then both know the same operations and got them in another order (spec §6.6).
- Each device keeps the last 64 of its tags with their states, for "an admin in the state that the message names" (spec §5.4).

---

## 5. Objects and direct links

### 5.1 `GroupObject`

`nonce (24) ‖ XChaCha20-Poly1305(object_key, kind (1) ‖ bytes)`, AD `0x02 ‖ 0x12 ‖ group_id (32)`. At most 96 KB, in pieces under `object_tag(i)` like a manifest object (M5a §7.4). `object_key` is random.

| Kind | Bytes |
|---|---|
| 1 | one operation as in §4.1 |
| 2 | the state, §5.2 |
| 3 | operations without keys and signatures: `(len (2) ‖ fields before key) ×`, parents first |
| 4 | the payload of long content, §2.3 |
| 5 | a picture (M7) |
| 6 | keys and signatures: `count (1) ‖ (op_hash ‖ with_join (1) ‖ key ‖ signature [‖ join key ‖ join signature]) × count` |

It lies at the author's 2 or 3 anchors for `GROUP_OBJECT_HOLD` (3 days), and is fetched by the reader's own anchor (`FetchPiece` by "take it there"). Whoever finds it gone asks a member (`Ask`), who puts it into an object of their own.

### 5.2 The welcome

The object of a `Welcome`, kind 2:

`ver (1) = 1 ‖ group_secret (32) ‖ the one before (32, zero if none) ‖ door_key (32) ‖ the one before (32) ‖ join_seed (32) ‖ log (8) ‖ state (8) ‖ reigns (2) ‖ first Accept (32) × (reigns − 1) ‖ joins (2) ‖ (account (32) ‖ hash of its first join key (32)) × joins, only where there was a second ‖ refs (1) ‖ (what (1: 3 log, 6 keys, 7 more people) ‖ ObjectRef) × refs ‖ people (2) ‖ person × people, ascending`

`person = account (32) ‖ role (1) ‖ muted (1) ‖ manifest_version (8) ‖ manifest_hash (32) ‖ ObjectRef ‖ anchors (at most 2) ‖ n (1) ‖ (device_id (16) ‖ op_key_hash (32)) × n`

- 337 B for a person with 2 devices, so 250 are 84 KB in one object. More than 96 KB go on in objects of kind 2 that hold `people` alone (`what` 7).
- A usual operation in the log object has about 240 B, so 250 `Add`s are 60 KB.
- The newcomer works the state out from the log by itself and compares it with `state`.

### 5.3 The door's notice (spec §4)

A `ReintroNotice` fragment (`0x16`) with `ver = 0x03`: `0x02 ‖ 0x03 ‖ nonce (24) ‖ XChaCha20-Poly1305(DERIVE(GROUP_DOOR_SEAL, door_key, 32), account_id (32) ‖ manifest_version (8) ‖ ObjectRef ‖ anchors ‖ zeros to 3 anchors)`, AD `0x02 ‖ 0x03 ‖ group_id`. 298 B, one fragment.

### 5.4 Between two linked members, channel `0x06`

Only on a link that is bound to a device of the group. Each message is `ver (1) = 1 ‖ type (1) ‖ group_ref (8) ‖` fields. No stamp, no session: the link's encryption and its proof are enough, and nothing here is believed further than §1.5 says.

| Type | Name | Fields |
|---|---|---|
| 1 | `Took` | `E (16) ‖ from (2) ‖ to (2) ‖ yes (1)` |
| 2 | `Served` | `E (16) ‖ from (2) ‖ to (2) ‖ acks (2)` |
| 3 | `AskObject` | `count (1, 1..=8) ‖ object_hash (32) × count` |
| 4 | `Object` | `object_hash (32) ‖` a sealed `GroupObject` |

A device that isn't in the group answers nothing, as if the channel weren't there.

### 5.5 What M5b needs from "take it there"

No net message of its own so far (`0x20` to `0x27` stay free). Three things from train 5's: **bring this to *all* relays that announce the tag,** and not only the first; **fetch this piece** from a named anchor; and an answer that tells "brought", "nobody there" and "not now" apart.

---

## 6. Own devices, backup, stores

**Sync ops** (`SYNC_VERSION` 4), each in the digest of M5a §4.4 except 45:

| Kind | Name | Body |
|---|---|---|
| 40 | `GroupJoined` | a `Welcome` payload |
| 41 | `GroupGone` | `group_id (32) ‖ why (1: 1 left, 2 removed, 3 deleted here)` |
| 42 | `GroupOpKey` | `group_id (32) ‖ op_key_hash (32)`: a new device's own, so that an old one can list it |
| 43 | `GroupSecretHeld` | `group_id (32) ‖` a `Secret` payload |
| 44 | `GroupOfferBack` | `group_id (32) ‖ op_hash (32)` of the offer `‖ ObjectRef` of the withdrawal, signed with it (spec §6.6), kind 1 |
| 45 | `GroupRead` | `group_id (32) ‖ message_id (8)`: read up to here |
| 46 | `GroupSetting` | `group_id (32) ‖ silent_until_ms (8) ‖ flags (1)` |

`Block` and `Unblock` don't change. A block by "This is Tom" is M5c's.

**Device link, state records** (`DEVLINK_VERSION` 4), after `MailboxDuty`: 32 `Group` (`group_id ‖ secret ‖ the one before ‖ door_key ‖ the one before ‖ next_seq (8) ‖ joined_ms (8) ‖ flags (1)`), 33 `GroupOp` (as in §4.1), 34 `GroupReign` (`group_id ‖ number (2) ‖ op_hash` of the first `Accept`), 38 `GroupJoin` (`group_id ‖ account ‖ hash of the first join key ‖ over (1)`), 35 `GroupChain` (`group_id ‖ account ‖ device ‖ SenderKey payload`), 36 `GroupCutoff` (`group_id ‖ device ‖ highest seq (8)`), 37 `GroupMailbox` (a `MailboxGroupKey` payload with the owner's `account_id`). *History:* 1 `Conversation` gets kind 2 with `peer` = `group_id`; 6 `GroupEnvelope` (`group_id ‖ received_ms (8) ‖ 400 B`).

**Backup section 10** (`BACKUP_V2_VERSION` 4): `group_id (32) ‖ group_secret (32) ‖ door_key (32) ‖ name (1 + 64) ‖ joined_ms (8) ‖ flags (1)`, 170 B for each group.

**Main store, migration 10**

| Table | Key | Holds |
|---|---|---|
| `grp` | `group_id` | secrets and door keys (sealed), next `seq`, ack root (sealed), own operation key (sealed), flags |
| `grp_op` | `op_hash` | group, depth, arrival number, bytes before the key, key and signature or null, whether they were checked, whether the key is known |
| `grp_reign` | group, number | the first `Accept` |
| `grp_waiting` | `op_hash` | operations whose parents aren't here, at most 256 for each group and 1 MB |
| `grp_join` | group, account | the first join key that showed a `Devices`, and whether a session has said otherwise |
| `grp_person`, `grp_device` | group, account / device | the state as worked out. *Can be made anew from `grp_op` and `grp_reign` at any time,* and a test does so |
| `grp_chain` | group, device, gen | own and others' chains (sealed), skipped keys (sealed), who has which own one |
| `grp_cutoff` | group, device | highest `seq` seen, and the cut-off if there is one |
| `grp_envelope` | `E` | envelopes kept for others, 30 days, 16 MiB for each group |
| `grp_mailbox` | owner, slot, i | keys that this device serves |
| `grp_offer` | group | the open offer and its withdrawal (sealed) |

A message is a row of `message`, with `conversation.kind = 2`. An operation, the state that follows from it and what goes out because of it are one transaction.

---

## 7. Labels

`hushpeer/v1/group/…`: `inbox`, `mbox`, `door`, `door-seal`, `merge`, `secret-id`, `secret-hash`, `message-id`, `message`, `chain`, `hint`, `ack`, `cut`, `op`, `op-key`, `state`, `state-tag`, `log-tag`; signatures `message-sig`, `op-sig`, `join-sig`. M5b-2: `came-by`.

## 8. Vectors, and what the reference gets

One golden vector and one round trip for each row of §2 to §6, a fuzz target for each decoder, and for the reference: this document alone, `reigns.py`'s cases as bytes, and the state `S` of each. It sends its vectors before it sees ours.

*Reviewed by orch (8205053248):* the sizes, the trial of `ack_key`s, passing on what doesn't open, and the four breaks, which are closed above. The reference puts §4.3's rules into its own model.
