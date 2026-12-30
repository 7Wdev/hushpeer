# M5b layouts: groups on the wire and in the stores

**Status: fifth draft, 2026-12-30. Approved by orch (8205259894; the fourth in 8219585102) and the Stand-in (8219597625). New since the fourth: two readings of orch in §4.3, `at_ms` in §4.1, and room for known anchors in §5.5. The reference has tried the key rule of the third draft: it holds with six sentences more (8218446351), which are in here with three of the helpers', tried in our own model. It tries two of these now; the third is new.** It belongs to `docs/spec/M5b-groups.md` (below: "the spec"). Every size here is worked out by `docs/reports/group-models/layouts.py`.

**Conventions,** as everywhere in `hp-wire`:
- Numbers are big-endian. `(n)` is a length in bytes, `×` repeats. Bits are counted from 0. An `ObjectRef` has 65 B, and `object_hash` and `object_tag(i)` are those of M5a §7.4. `anchors` is `count (1, 0..=3) ‖ (endpoint (18) ‖ node_key (32)) × count`, in the order in which they are to be tried.
- `DERIVE(label, input, n)` is BLAKE3's `derive_key` with that label, `n` bytes. `KEYED(key, input)` is BLAKE3 keyed.
- **Signatures and key pairs are M0's.** `SIG_…` below is the `label` of M0's `sign(label, msg)`, with the label's length before it, and `msg` is what follows. *Ed25519 alone does the same:* over `u8(len(label)) ‖ label ‖ sign_pub ‖ msg`. A pair from a seed is `DERIVE(its label, seed, 64)` as M0's `ed_seed ‖ ξ`.
- A decoder refuses an unknown kind, a flag that isn't named here, a list that isn't in the order said, and trailing bytes. An encoder never writes what its own decoder refuses.
- **Numbers** come from orch's table, `docs/wire-numbers.md`: M5b's own ranges. Cover kinds 6 and 7 and AD type `0x12` are in it.
- **A device is always named by account and `device_id`,** in every key of a table, a map or a hash. A device chooses its own id, so somebody can link one with the id of another member's.
- **What one member sends never takes the place of what another one wrote** *(orch)*. Whatever is kept by a name (a hash, a number, a hint, a place) is kept only once it's shown whose it is. What follows from it is said in each place below.
- **Sizes:** `GROUP_OP_MAX` is 40 960 B for a whole operation. An object has at most 98 304 B sealed, as `MANIFEST_OBJECT_MAX`.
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
merged secret       = DERIVE(GROUP_MERGE, smaller ‖ larger, 32)                (spec §4), compared as bytes from the left
```

- A second group with a `group_ref` that the device has already is refused. Nobody makes one by chance or in 2⁶⁴ tries.
- `epoch` is the day, as in `ALGORITHMS.md` §1. The three strings go beside `TAG_DEV`, and none begins with another tag's string.

**The cover** (M1b §6.7), two new rows. Each gets a vector:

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

`seq (8) ‖ part (1, from 0) ‖ parts (1, 1..=8) ‖ state_tag (8) ‖ secret_id (4) ‖ data`

- `seq` ≥ 1 is the device's counter for this group (spec §6.5). All parts of one message have the same. **`seq` 0 is a control object** (§3): never in the graph, no parents.
- `data` of all parts in order is one content object (M1b §9.1). Every part but the last is full. Parts are kept as chunks are (M1b §6.6), for one `(account, device, seq, parts)` at most once.
- **In `0x06` a content of more than one part is always cut at 217 B,** the room beside an `orig_device`, so that another own device can send it again as it was. One of up to 233 B goes as one part, and if another own device sends it again and it's over 217, as two: that's why `parts` is in the key above.
- `message_id = DERIVE(GROUP_MESSAGE_ID, group_id ‖ account_id ‖ device_id ‖ content object, 8)`.
- `state_tag`: §4.4.

**The two ways that it travels**

| | Up to 24 devices | More |
|---|---|---|
| In | a device message (M1b §7.1), one for each receiver | an envelope `0x17`, one for all |
| Layout | `dtype (1) = 0x06 ‖ flags (1) ‖ orig_device (16, only with flag bit 1) ‖ group_ref (8) ‖ GroupPart` | §2.2 |
| `data` in one part | 233 B; 217 with `orig_device`, or if there are more parts | 283 B |
| Text in one part, with one parent | 212 B | 262 B |
| Longest content in 8 parts | 1 736 B | 2 264 B |

- **`0x06`:** flag bit 1 (the value `0x02`) is `resend`, an answer to a gap request, with the device of the same account that wrote it. All other bits are zero. `self_sync` isn't used: own devices are members.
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
signature    = Ed25519 as above, label SIG_GROUP_MESSAGE, msg = ad ‖ plain[64..]
E            = BLAKE3(0x17 ‖ envelope[5..400])[0..16]
```

- **An envelope whose signature doesn't hold changes nothing** *(orch)*: its key, its number and its hint stay as they were, it isn't kept, passed on or acked, and no part of it is stored. `ck_n`, `mk` and a key that was passed over are wiped only once the signature has held, and keys of numbers passed over are kept only then. *Every member has every writer's chain key. So a forged envelope could otherwise use up the key of the real one.*
- **A hint can fit several chains,** since a member can copy another one's `hint_key`. All that fit are tried.
- `ck_n` and `mk` are wiped once used. Kept are the keys of at most `GROUP_SKIP_MAX` (1 000) numbers that were passed over, for 30 days. A chain ends after 1 000 messages or 7 days, so `n` < 1 000.
- **`E` names the envelope without its arc,** the same at everybody. A device's place on the ring is `u16(BLAKE3(E ‖ account_id ‖ device_id)[0..2])`. So a helper that hasn't the writer's chain yet can pass it on as well. **At most `GROUP_BLIND` (10) of these in 10 min for each group,** and none that came under a secret that has been replaced. *Nobody can say who wrote one that doesn't open, so `GROUP_RATE` doesn't hold it, and one stamp of rubbish with a large arc would cost the others up to 500 (orch).*
- **An arc** is all places from `from` up to but without `to`, across 65 535 to 0 if `to` < `from`. `from = to` is the empty arc. Nobody ever gives away the whole ring as one arc: whoever has it cuts it.
- `seen_envelope` has `E`, not the hash of the 400 B, or each arc would be another message. An envelope that's known and comes with another arc isn't shown again, but its arc is served. *Otherwise somebody could send the real one ahead with an empty arc.*
- As a `Flow` frame it's taken only if a chain opens it at once (M3 §6.7). Otherwise the answer is "not taken", §5.

**Its ack.** `ack_secret = KEYED(ack_key, E)[0..16]`, then M1b §6.7 as always (`ack_t`, slot 4). `ack_key` is the one that the *receiver* has told the *sender of this copy* (§3, `Hello`): `ack_key(H) = DERIVE(GROUP_ACK, own ack root (32) ‖ group_id ‖ account_id ‖ device_id of H, 32)`. A receiver finds the sender by trying: 498 hashes, about 0.1 ms. A copy that fits none is taken without an ack.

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
- **Ids in `Ask` and `Heads`** are ascending, none twice.
- **`Heads`** names the 4 operations with the largest `(depth, hash)` if there are more, and `log` covers all of them (§4.4). `unknown` is how many operations in it have a key that the sender doesn't know, 255 at most.
- **M1b §9.2's three questions,** for all eight: none can create a session; the last column says to whom; one that comes before its operation or its session waits with what is held (M1a §6.9's limits), and nothing of it is shown.

---

## 4. The log

### 4.1 An operation

| Field | Len | Rules |
|---|---|---|
| `suite`, `fmt` | 1, 1 | `0x02`, `0x01` |
| `group_id` | 32 | zero in `Create` and in no other |
| `account`, `device` | 32, 16 | the author |
| `manifest_version` | 8 | of the author's manifest |
| `at_ms` | 8 | the author's clock |
| `n`, parents | 1, 32 × n | 0 to 8 `op_hash`es, ascending, none twice. `Create` has `n` = 0 and no other |
| `kind`, `len`, body | 1, 2, len | §4.2 |
| `key` | 1 984 | Ed25519 ‖ ML-DSA-65 |
| `signature` | 3 373 | M0's hybrid `sign(SIG_GROUP_OP, op_hash)` |
| *join key and signature* | 1 984, 3 373 | only in `Devices` with flag bit 0: `sign(SIG_GROUP_JOIN, op_hash)` |

- **`op_hash = DERIVE(GROUP_OP, fields before key ‖ op_key_hash ‖ [join_key_hash, only for a Devices with flag bit 0], 32)`** *(orch, 8217531303)*. `group_id` is the `op_hash` of `Create`, and so holds the founder's key.
  - *Why the keys are in it:* before, Mallory could put a key of her own beside the fields of `Remove(Mallory)`, sign the same hash and send that ahead. Its key doesn't count, so it did nothing, and the real one was "here already". Now hers is another operation.
  - Two signatures by the same key over one hash are one operation.
  - **An operation is kept, also as one that waits, only once its hash and its signatures hold.** Until then every notice about it is followed, whoever sent it: the first one may name an object with something else in it.
- `op_key_hash = DERIVE(GROUP_OP_KEY, key, 32)`, and `join_key_hash` the same of a join key.
- 5 459 B without parents and body, about 5.6 KB for a usual one. The largest is a `SetPolicy` for 2 000 devices with 38 KB, so `GROUP_OP_MAX` is 40 960 B.
- **Depth** is 1 for `Create`, else 1 more than the deepest parent. It isn't in the operation; each app works it out.
- **`at_ms` is at least 1 more than the largest among the operations that it has seen.** The writer takes the larger of that and its clock *(Stand-in, 8219597625)*.
- An operation dated more than `PREKEY_FUTURE_SKEW` ahead of the clock waits, **unless it's exactly 1 ms after the latest one that it has seen** *(orch, 8219626856)*. That one is here and doesn't wait, or this one would wait for it. *So nobody waits for having followed the first rule, and a cheat gains 10 min once and then 1 ms for each operation.* No rule of §6.3 uses `at_ms`; it's for the app, for `until`, and for the door of links.

### 4.2 Kinds and bodies

| Kind | Name | Body |
|---|---|---|
| 1 | `Create` | `nonce (16) ‖ who_may_write (1) ‖ who_may_add (1) ‖ timer_s (4) ‖ name (1 + 1..=64 B of UTF-8) ‖ description (2 + 0..=512) ‖ has_picture (1) [‖ ObjectRef ‖ anchors]` |
| 2 | `Add` | `count (1, 1..=16) ‖ (account (32) ‖ manifest_version (8) ‖ manifest_hash (32) ‖ join_key_hash (32)) × count, accounts ascending ‖ by_link (1) [‖ link_id (8) ‖ came_by (4)]` (spec §9.1). With `by_link` = 1 `count` is 1 |
| 3 | `Remove` | `account (32) ‖ flags (1) ‖ cutoffs`. Flags: bit 0 "this one keeps coming back" (spec §9.2), bit 1 "had left already" (spec §6.4) |
| 4 | `Leave` | `cutoffs` of the author's own devices |
| 5 | `SetRole` | `account (32) ‖ role (1: 1 member, 2 admin) ‖ keys`, and for 1 also `‖ cutoffs`. For 2 `keys` names at least one device; **for 1 it may be empty** *(new, orch)* |
| 6 | `Mute` | `account (32) ‖ until_ms (8, 0 = without end) ‖ cutoffs`. `until_ms` is for the apps (spec §6.5); no rule uses it |
| 7 | `Unmute` | `account (32) ‖ cutoffs`: each device is heard again above its counter |
| 8 | `SetPolicy` | `fields (1: bit 0 write, bit 1 add; at least one) ‖ who_may_write (1) ‖ who_may_add (1) ‖ salt (8) ‖ count (2) ‖ (cut_id (8) ‖ seq (8)) × count`, ascending, at most 2 000. A field that isn't named is 0. The list is there only if `who_may_write` is named: with 2 it closes, with 1 it says above which counter each device is heard again. Else `salt` and `count` are 0 |
| 9 | `SetProfile` | `fields (1: bit 0 name, 1 description, 2 picture; at least one) ‖` the named ones, as in `Create`; the picture with its `has_picture`, so that it can be taken away |
| 10 | `SetTimer` | `timer_s (4)`: 0 for off, or 3 600 to 2 419 200, as in M1b's `0x08`. The same in `Create` |
| 11 | `TransferOwner` | `to (32) ‖ good_until_ms (8) ‖ keys`, at least one device |
| 12 | `Accept` | `op_hash (32)` of the offer |
| 13 | `Devices` | `flags (1: bit 0 with the join key) ‖ manifest_hash (32) ‖ ObjectRef ‖ anchors ‖ keys ‖ m (1, 0..=32) ‖ device_id × m` revoked, ascending. `keys` names at least one device. No device is in both lists, none is all zeros. The manifest's version is the header's, and never 0 |
| 14 | `RotateSecret` | `DERIVE(GROUP_SECRET_HASH, group_secret, 32) ‖ the same of door_key (32)`, zero if the door key stays |
| 15, 16, 17 | `CreateLink`, `RevokeLink`, `OpenDoor` | M5b-2: `link_id (8)`, for 15 also `approval (1: 1 required, 2 none) ‖ max_uses (2, 0 = without limit) ‖ expiry_min (4, minutes after its at_ms, 0 = without end) ‖ joins_per_hour (1, at least 1)`. `came_by` in `Add` is the word's 4 plain bytes ^ `KEYED(DERIVE(GROUP_CAME, key secret, 32), account_id)[0..4]`. *Still to be laid out, with piece 11:* `0x0E`, how the link's seed, key secret and prekey reach the admins' devices, and the link itself |

- **`keys` = `n (1, 0..=8) ‖ (device_id (16) ‖ op_key_hash (32)) × n`,** ascending by device, none twice. What they are for: §4.3. Only `SetRole` to member may have none.
- `cutoffs` = `salt (8) ‖ count (1, 0..=40) ‖ (cut_id (8) ‖ seq (8)) × count`, ascending, none twice. **`cut_id = DERIVE(GROUP_CUT, salt ‖ account_id ‖ device_id, 8)`,** and `salt` is drawn anew for each operation (again if two were alike). *A device chooses its own id. With its first 8 bytes in this place, somebody could link a device that is like another member's there, and the group could never be made read-only again (orch).* Who may write or add: 1 all, 2 owner and admins.
- **`cutoffs` always hold the highest `seq` seen.** What each does: spec §6.5.
- **`Add`, `Remove`, `Mute`, `Unmute` and `SetRole` about the author themself are refused by the decoder,** an `Add` also if it names them among others.
- `TransferOwner` names the author themself only in a withdrawal (spec §6.6). `good_until_ms` is for the app of the one who is asked, and no rule of §6.3 uses it: by a rule on times an owner of before could choose which offers count.

### 4.3 Whose key is it?

*From orch and the reference (8205053248, 8205223848, 8205259894, 8205264498, 8218446351). What our model changed or added is marked.*

**Whoever gives power says whose keys it goes to.** `SetRole` to admin and `TransferOwner` list the keys of the target's devices, as the giver has heard them in sessions. `SetRole` to member can do it, too. So a chain leads from `Create` over the owner to the admins. A join key is worth something for plain members only.

**The join key.** With sessions alone, 249 members would each need one with every newcomer before they could take its first operation. So the adder makes a pair of keys for each account that they add. Its hash is in the `Add`, the seed in the welcome. The newcomer's first `Devices` is signed with it, too, and lists all of its devices.

**1. The list that counts for an operation by X.** It's asked for each operation by itself, from what that one has seen:

| X, by what the operation has seen | The keys are those listed in |
|---|---|
| is the owner of its reign | the offer of **the first `Accept` of that reign that came** *(changed)*, also if that `Accept` is no start any more (spec §6.3, rule 1). In the first reign: the key of `Create` itself |
| was the owner before, and no list was given since the end of that | the same, for X's last reign |
| was given a list by a `SetRole` | the last standing `SetRole`s of X that list keys: every one to admin, and one to member whose `keys` isn't empty. If one by an owner is among them only the owners', else all of them. A later one replaces the ones before it. A `SetRole` to member with no keys changes nothing here |
| none of these | **the first `Devices` that came** which is signed with the join key of a standing `Add` of X that the operation has seen, and has seen that `Add` itself. **The operation needn't have seen the `Devices`** *(added)*. A join key signs this one and no other. If there's none, the list is empty, and sessions alone say whose key it is |

- **What was before X was last out counts no longer** *(orch)*: a reign or a `SetRole` of X that a remaining `Remove` or `Leave` of X has seen, if a standing `Add` of X has seen that one in turn. Then the join key of that `Add` counts. *Not simply "since the last `Add`":* a member may add somebody who is in already, and would replace an admin's keys with their own.
- **While levels 1 and 2 are settled (spec §6.3), an `Add` of level 3 gives nobody a key.** A `Leave` whose key hangs on one alone isn't there for them. For level 3 and for the state it is *(found and cured by the helper on the log)*. *Otherwise a level needs a later one, and the same operations fit two states:* members M and N add B and C, who leave, are promoted by the owner beside that, and remove N and M. If M's `Add` stands, B has left and N stays, so C has left and M stays; if it doesn't, all goes the other way round. *Price:* whoever was added by a member, is made an admin and leaves at the same moment still counts as an admin for what others do at level 2. In the state they're out.
- *Why it needn't have seen the `Devices`:* a stolen phone can date an operation back to between the `Add` and that `Devices`. It would have no list then, so nothing that revokes the phone could be told by one, while a session tells the phone's own key.

**2. What follows from it.** Of X's `Devices` that the operation has seen, **each whose key counts by what that `Devices` itself has seen adds the devices that it lists** *(orch)*. By the order in which they came, as the third draft had it, honest apps fell apart where a list named one device only.
- The first key named for a device stays, by the order in which they came. Another one for the same device only warns.
- A `Devices` that has seen a revocation of its own device names nothing.

**A key counts for a device only if the account's manifest names that device,** among its devices or its revoked ones *(orch)*. Until a manifest that does is here, the key doesn't count; then the state is worked out again. *Else an owner of before takes over an app that was off, or a newcomer's:* a second offer to D, dated back, lists a device that D doesn't have, so no key of D's own stands against it.

**3. A session has the last word.** What a device says of itself (`Hello`) counts for that device from then on, in every row, **whether a list names it or not** *(orch)*. It takes the place of whatever is listed for it, whichever came first. If it differs from what the first `Devices` of a join key said, nothing of that one counts any more.

**4. An operation has an effect only if its key is among these, for its device.** Otherwise it's in the log and does nothing. It doesn't wait, and to have seen it still counts as having seen it. Once its key is known the state is worked out again. *Only a missing parent makes an operation wait.*
- **The other `Devices` and `Leave`s of X that could make it void are judged by the same list, each with what follows from it by what that `Devices` or `Leave` has seen itself** *(added; spec §6.3, rules 1, 5(a) and 5(b))*. By the list, because otherwise an adder could revoke an admin's phone, or let them leave. By what *it* has seen, because a phone that was linked after the theft may be the one that revokes the stolen one. The thief's operation, dated back, hasn't seen that phone, so its key doesn't follow there, and the revocation would count for nothing.
- A revoked device's key stays among those that count. 5(a) alone decides about its operations.
- Two more places in spec §6.3 ask for keys *(added)*: 5(f), the owner has listed others since; and 6(c), a `Leave` beside a promotion. What follows from a list is worked out there from the `Devices` that the judged operation has seen. In 5(f) a reign's list is the one of the first row.
- "First" goes by when it came to this app, among those that have an effect by what the app knows today. What has none isn't there for the rules, so it isn't the first either, in no row *(orch, 8219490082)*. One that had none when it came, and has one now, keeps its place. So the order in which `Accept`s and `Devices` came is kept, and goes with the log to linked devices and newcomers.

**What the apps do**
- *The giver's* sets up sessions with the target's devices before it lets the user tap, and lists those that it has heard. It needs one at least. Whoever takes the admin role away lists what it has heard, too, and needs none.
- *The target's* looks at the list. If one of its own devices is missing, a listed one writes a `Devices`. **If there's a key that isn't its own, it says so at once,** and who wrote it. A newcomer's app does the same with a `Devices` of its own account that it didn't write.
- *Everybody's* says who wrote it when an account shows a second join key, or another key for a known device. It then sets up a session with that account, within the limits of spec §5.3.
- **Two members who know different keys notice it:** the keys are in `S` (§4.4). Each sets up one session with that account, and they agree again.

**Changed: a reign's keys come from the first `Accept` that came, not from every start that is left** (8205264498, sentence 3). *Why:* O has given the group to D. Years later O offers it to "D" once more, dated back, lists keys of O's own, and accepts as D. That `Accept` is by D's account, so it would be a start as well, and O would act as today's owner. Now such an `Accept` is a start only if its key is one that counts for D already. Where it came first, the apps differ in `S` until there's a session with D.

**Tried in a small model** (`key_lists.py`, on top of `reigns.py`)
- 38 cases, among them each attack of orch's, the reference's and ours, and a group that changes hands six times: all as they should be.
- 24 743 random honest histories, some with lists that name one device only, some with sessions: the same state as if every key were known. *But for 8, all alike:* somebody was added by one who had no right to it, and left. Such a `Leave` counts for nothing, as the `Add` did, and an `Add` by somebody else stays.
- **20 706 of them with a stolen phone** *(new)*: the account's other phone links a third one, which revokes it, and the thief writes up to three operations with the true key, dated back. Nothing changed. Without either of our two sentences this search finds acts that count.
- 10 731 with up to six operations by a cheat who has no rights today, and signs for the owner, admins and members with made-up keys, lists, devices and join keys, dated back or not: nothing changed.
- 6 019 in which every set of standing operations was tried: exactly one agrees with itself.
- With sessions to everybody, no made-up key was left for a device that the account has (10 731).
- Six of seven sentences, each left out, are found by a case. The seventh, rule 2 by what a `Devices` has seen, makes no difference in this model; the reference's short lists show it (6 of 6 706).
- *With the sentence on levels 1 and 2:* 13 640 honest histories more, 11 309 with the thief and 5 782 with the cheat, and 9 300 small ones made of members' `Add`s, promotions and `Leave`s: nothing found, and always one solution where all sets were tried. *The circle itself is shown by its case alone:* without the sentence these small ones find nothing either. The helper's own search met it once in 11 484.
- *Not in it:* a cheat who is an admin or owner today, but for the cases; a thief who offers or accepts the group, or links and revokes devices (the first is in spec §6.6); the limit of 250.

**The reference,** from the text alone, with a list for each of these readings: 10 327 forged histories and 6 823 honest ones, nothing found with its six sentences (8218446351). *It hasn't tried the three that we added.* It then tried cheats from inside, members and admins of today: 9 693 histories, nothing found (8219490082).

**What is left**
- **A lying adder** can be a plain member in the newcomer's name, until a session shows it. They could as well have added an account of their own. The device list must be the one of the manifest, which has the account key's signature, so no foreign device reads anything by it.
- **An admin** can promote X with keys of their own and act as "X". That gives them nothing new (HLD §10.4: they can add an account of theirs and make that one an admin), except that X gets the blame. X's app says so at once. The owner ends it by promoting X once more, or by removing the admin.
- **An admin can remove a plain member, add them again with a join key of their own,** and speak as them where nobody has a session with that member *(orch, accepted)*. It gives a member's voice and no more. The log shows the `Remove` and the `Add`, X's app says so at once, and a session ends it.
- **Restored from the 24 words** means new keys, which only sessions tell (spec §7.2).
- **Whoever hands a newcomer the log also says which `Accept` and which `Devices` came first** (§5.2) *(orch)*. The newcomer can't check that until they have a session with somebody else, and compares `S` with them then.
- *It proves nothing to outsiders:* all these keys are made for this group, and nothing in the log ties them to the account's own.

### 4.4 `log`, `state` and `state_tag`

```
log       = DERIVE(GROUP_LOG_TAG, group_id ‖ the hashes of all heads, ascending, 8)
state     = DERIVE(GROUP_STATE, S, 8)
state_tag = DERIVE(GROUP_STATE_TAG, log ‖ state, 8)
S         = group_id ‖ reigns (2) ‖ owner (32) × reigns ‖ people (2)
            ‖ (account (32) ‖ role (1: 1 member, 2 admin, 3 owner) ‖ muted (1) ‖ manifest_version (8) ‖ keys) × people, ascending
            ‖ who_may_write (1) ‖ who_may_add (1) ‖ timer_s (4)
            ‖ op_hash (32) that gives the name ‖ … the description ‖ … the picture (zero if none)
```

- `reigns` counts the first one, so it's never 0. `manifest_version` is that of the last `Devices` or `Add` that counts. What nobody has set with `SetProfile` has `Create`'s `op_hash`, and no picture is zero.
- **`keys`** are those that count for an operation written now (§4.3), without revoked devices. If two promotions beside each other name two keys for one device, both are in, the smaller first; only here may a device be there twice, and `n` be up to 16. A device that no operation in the log names yet is left out, also if a session has told its key.
- A message with a `state_tag` that the receiver doesn't have is no fault: one of the two is behind. The receiver sends `Heads`, at most once in 10 min for each device.
- **"This group has two owners" is said only if `log` is equal, `state` isn't, and `unknown` is 0 on both sides.** If only `keys` differ, a session settles it (§4.3). With unknown keys the two ask each other first; one that waits for a manifest (§4.3) is unknown, too. Then both know the same operations and got them in another order (spec §6.6).
- Each device keeps the last 64 of its tags with their states, for "an admin in the state that the message names" (spec §5.4).

---

## 5. Objects and direct links

### 5.1 `GroupObject`

`nonce (24) ‖ XChaCha20-Poly1305(object_key, kind (1) ‖ bytes)`, AD `0x02 ‖ 0x12 ‖ group_id (32)`. At most 98 304 B, in pieces under `object_tag(i)` like a manifest object (M5a §7.4). `object_key` is random.

| Kind | Bytes |
|---|---|
| 1 | one operation as in §4.1 |
| 2 | the state, §5.2 |
| 7 | more people of a state: `people (2) ‖ person × people`, §5.2 |
| 3 | operations without keys and signatures *(each `op_hash` can be worked out from it, so a wrong key hash fits no parent)*: `(len (2) ‖ op_key_hash (32) ‖ fields before key ‖ [join_key_hash (32), only for a Devices with flag bit 0]) ×`, `len` being all after itself, **in the order in which they came** to the one who writes it, so parents first |
| 4 | the payload of long content, §2.3 |
| 5 | a picture (M7) |
| 6 | keys and signatures: `count (1) ‖ (op_hash ‖ with_join (1) ‖ key ‖ signature [‖ join key ‖ join signature]) × count` |

It lies at the author's 2 or 3 anchors for `GROUP_OBJECT_HOLD` (3 days), and is fetched by the reader's own anchor (`FetchPiece` by "take it there"). Whoever finds it gone asks a member (`Ask`), who puts it into an object of their own.

### 5.2 The welcome

The object of a `Welcome`, kind 2:

`ver (1) = 1 ‖ group_secret (32) ‖ the one before (32, zero if none) ‖ door_key (32) ‖ the one before (32) ‖ join_seed (32) ‖ log (8) ‖ state (8) ‖ reigns (2) ‖ first Accept (32) × (reigns − 1) ‖ refs (1) ‖ (what (1: 3 log, 6 keys, 7 more people) ‖ ObjectRef) × refs ‖ people (2) ‖ person × people, ascending`

`person = account (32) ‖ role (1) ‖ muted (1) ‖ manifest_version (8) ‖ manifest_hash (32) ‖ has_ref (1) [‖ ObjectRef ‖ anchors (at most 2)] ‖ keys`

- `join_seed` is zero if the writer doesn't know it, as in a new welcome by somebody other than the adder. The newcomer then keeps the one that it has. One that never got any asks the adder first; without a seed only sessions tell its keys (§4.3), or somebody adds the account again: the first join key that shows a `Devices` counts.
- `has_ref` is 0 for somebody who was added and hasn't written a `Devices` yet: the `Add` says no place of their manifest. `keys` as in §4.2, at most 8 and no device twice; where two count for one device (§4.3), the smaller. `reigns` is at least 1.
- 338 B for a person with 2 devices, so 250 are 84 KB in one object. What doesn't fit goes on in objects of kind 7 (`what` 7), and `people` in each counts its own.
- A usual operation in the log object has about 270 B, so 250 `Add`s are 69 KB. *Its key's hash is new in this draft:* without it the newcomer couldn't say which operations have an effect. The order says which `Devices` came first.
- The newcomer works the state out from the log by itself and compares it with `state`.

### 5.3 The door's notice (spec §4)

A `ReintroNotice` fragment (`0x16`) with `ver = 0x03`: `0x02 ‖ 0x03 ‖ nonce (24) ‖ XChaCha20-Poly1305(DERIVE(GROUP_DOOR_SEAL, door_key, 32), account_id (32) ‖ manifest_version (8) ‖ ObjectRef ‖ anchors ‖ zeros to 3 anchors)`, AD `0x02 ‖ 0x03 ‖ group_id`. 298 B, one fragment.

### 5.4 Between two linked members, channel `0x06`

Only on a link that is bound to a device of the group. The part header is the net channel's (M4 §2.2), and the type stands there and not in the body. The body is `ver (1) = 1 ‖ group_ref (8) ‖` fields. No stamp, no session: the link's encryption and its proof are enough, and nothing here is believed further than §1.5 says.

| Type | Name | Fields |
|---|---|---|
| 1 | `Took` | `E (16) ‖ from (2) ‖ to (2) ‖ answer (1)`: 1 took it, 2 has the message and serves nobody (paused), 3 can't open it |
| 2 | `Served` | `E (16) ‖ from (2) ‖ to (2) ‖ acks (2)`, for each part of an arc as it's done |
| 3 | `AskObject` | `count (1, 1..=8) ‖ object_hash (32) × count` |
| 4 | `Object` | `object_hash (32) ‖` one piece of the sealed `GroupObject`, in the form of M5a's `BackupPiece` (§7.4). One message for each piece, 14 at most. Pieces are kept by who sent them until the hash over all holds |

A device that isn't in the group answers nothing, as if the channel weren't there.

### 5.5 What M5b needs from "take it there"

No net message of its own so far (`0x21` to `0x27` stay free, `0x20` see below). Three things from train 5's: **bring this to *all* relays that announce the tag,** and not only the first; **fetch this piece** from a named anchor; and an answer that tells "brought", "nobody there" and "not now" apart. *The last two are built* (`claude/m5b-there` 68330726, M4 §5): bit 0 of `TakeThere` asks for word, `There` (`0x18`) brings it, and `FetchThere` (`0x17`) fetches a piece.

**Room for known anchors** (spec §1.7), *kept free and not built:*
- `Hello` with flag bit 1 has `anchors (1 + 50 × 1..=2)` at its end: 128 or 178 B, one part also in a small group. Until then bit 1 is refused like every unknown one, so it takes a version of the groups that both sides have.
- `GroupObject` kind 8, `GroupAnchors`: `state (8) ‖ day (4) ‖ count (2) ‖ (place (2) ‖ anchors) × count`. `place` is the device's number among all devices of the group in that `state` (§4.4), by account and device id. 103 B for a device with 2 anchors, 52 KB for 500.
- Net message `0x20`, `BringThere`: `relay (18) ‖ node_key (32) ‖ n (1) ‖ flags (1) ‖ tag (8) × n`, client → its anchor: as `TakeThere`, but to this relay and without a lookup. Answered by `There`.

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

**Device link, state records** (`DEVLINK_VERSION` 4), after `MailboxDuty`: 32 `Group` (`group_id ‖ secret ‖ the one before ‖ door_key ‖ the one before ‖ next_seq (8) ‖ joined_ms (8) ‖ flags (1)`), 33 `GroupOp` (as in §4.1, in the order in which they came), 34 `GroupReign` (`group_id ‖ number (2) ‖ op_hash` of the first `Accept`), 38 `GroupSaid` (`group_id ‖ account ‖ device ‖ op_key_hash`): what a device has said of itself in a session, 35 `GroupChain` (`group_id ‖ account ‖ device ‖ SenderKey payload`), 36 `GroupCutoff` (`group_id ‖ account ‖ device ‖ highest seq (8)`), 37 `GroupMailbox` (the owner's `account_id (32) ‖` a `MailboxGroupKey` payload with `op` 1). *History:* 1 `Conversation` gets kind 2 with `peer` = `group_id`; 6 `GroupEnvelope` (`group_id ‖ received_ms (8) ‖ 400 B`).

**Backup section 10** (`BACKUP_V2_VERSION` 4): `group_id (32) ‖ group_secret (32) ‖ door_key (32) ‖ name (1 + 64, zeros after it) ‖ joined_ms (8) ‖ flags (1)`, 170 B for each group.

**The `flags` of 32, 46 and the backup** have no bit yet: always zero, and all others are refused.

**Main store, migration 10**

| Table | Key | Holds |
|---|---|---|
| `grp` | `group_id` | secrets and door keys (sealed), next `seq`, ack root (sealed), own operation key (sealed), flags |
| `grp_op` | `op_hash` | group, depth, arrival number, bytes before the key, key and signature or null, whether they were checked, whether the key is known |
| `grp_reign` | group, number | the first `Accept` |
| `grp_waiting` | `op_hash` | operations whose parents aren't here, at most 256 for each group and 1 MB. Over that, the oldest goes that is in the name of the account with most waiting |
| `grp_said` | group, account, device | the key that the device has named for itself in a session |
| `grp_person`, `grp_device` | group, account / device | the state as worked out. *Can be made anew from `grp_op`, `grp_reign` and `grp_said` at any time,* and a test does so |
| `grp_chain` | group, account, device, gen | own and others' chains (sealed), skipped keys (sealed), who has which own one |
| `grp_cutoff` | group, account, device | highest `seq` seen, and the cut-off if there is one |
| `grp_envelope` | `E` | envelopes kept for others, 30 days, 16 MiB for each group |
| `grp_mailbox` | owner, slot, i | keys that this device serves |
| `grp_offer` | group | the open offer and its withdrawal (sealed) |

A message is a row of `message`, with `conversation.kind = 2`. An operation, the state that follows from it and what goes out because of it are one transaction.

---

## 7. Labels

`hushpeer/v1/group/…`: `inbox`, `mbox`, `door`, `door-seal`, `merge`, `secret-id`, `secret-hash`, `message-id`, `message`, `chain`, `hint`, `ack`, `cut`, `op`, `op-key`, `join-key`, `state`, `state-tag`, `log-tag`; signatures `message-sig`, `op-sig`, `join-sig`. M5b-2: `came-by`.

## 8. Vectors, and what the reference gets

One golden vector and one round trip for each row of §2 to §6, a fuzz target for each decoder, and for the reference: this document alone, `reigns.py`'s cases as bytes, and the state `S` of each. It sends its vectors before it sees ours.

*Reviewed by orch (8205053248):* the sizes, the trial of `ack_key`s, passing on what doesn't open, and the four breaks, which are closed above. *Approved by orch (8205259894, 8205272847),* with the change that §4.3 has now. **Next:** the reference's vectors for this draft, with the new hash, and our two sentences in its model.
