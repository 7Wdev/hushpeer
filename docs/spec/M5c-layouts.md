# M5c layouts: blocking on the wire and in the stores

**Status: 2026-12-30, by the Stand-in; accepted by orch with four changes (issue #1, 8219843462) and three more after the reference had attacked them (8221655943), all of them in it; piece 2 is built from it.** It belongs to `docs/spec/M5c-blocking.md` (below: "the spec"), which an owner has approved. Nothing here changes what the user sees.

**Conventions,** as everywhere in `hp-wire`: numbers are big-endian, `(n)` is a length in bytes, `×` repeats, `DERIVE(label, input)` is BLAKE3's `derive_key` with 32 B, `KEYED(key, input)` is BLAKE3 keyed. A decoder refuses an unknown kind, a flag that isn't named here, a list that isn't in the order said, padding that isn't zero, and trailing bytes. An encoder never writes what its own decoder refuses. The numbers are M5c's own in `docs/wire-numbers.md`.

## 0. What is new against the spec, and why

| | The spec said | Here | Why |
|---|---|---|---|
| **How an account came** | in `ContactAdded`, and once more in `Block` | **an op of its own, `Came`** | `ContactAdded` has one row for each account, and the newest wins. If two devices let the same account in by two keys at once, one of the two would be lost for good, equal digests included, and that key would stay alive. An op for each time can't lose any, the repair knows it, and nothing has to be copied into the `Block` |
| **A device's mark** | in the `Block` | **an op of its own, `Mark`** | the same; and any device of V's can block |
| **"Not answered yet"** | in `ContactAdded` | there, and **`Answered` as an op of its own** | an answer is given once and for good. As a field of `ContactUpdate`, an older rename could take it back |
| **An op from the future** | the first device that hears it writes down when | it does so **only if its own clock is confirmed** (§4) | else a device whose clock is *behind*, as after an empty battery, would date every block back and open the door |

## 1. Keys

```
INVITE_KEY_LISTEN  "hushpeer/v1/invite/key-listen"
INTRO_WORD         "hushpeer/v1/intro/word"
INTRO_TAG          "hushpeer/v1/intro/tag"
BLOCK_ID           "hushpeer/v1/block/id"
BLOCK_TAG          "hushpeer/v1/block/tag"
BLOCK_SEAL         "hushpeer/v1/block/seal"

s        = KEYED(S, account)                                  what the blocked account gets, 32 B
s_id     = DERIVE(BLOCK_ID, s)[..8]
key tag  = DERIVE(INVITE_KEY_LISTEN, key_secret ‖ u8(i))[..8]  i = 0 to 3, the lowest two bits of the key's number
word     = KEYED(DERIVE(INTRO_WORD, reintro_secret ‖ tag_key), V ‖ day (4) ‖ n (1) ‖ account)[..16]   (spec §3.3)
intro tag= DERIVE(INTRO_TAG, tag_key of V ‖ week (4))[..8]     (spec §3.3)
unblock  tag(w) = DERIVE(BLOCK_TAG, s ‖ w (4))[..8],  key(w) = DERIVE(BLOCK_SEAL, s ‖ w (4));  w = day / 7
```

**Which days V takes for an introduction:** `today − 7 ≤ day ≤ today + 1`, nine values. A word made a minute before midnight is so good for seven whole days, and a friend's clock may run ahead by up to a day.

## 2. The link and what is behind it

**`Invite`** (the link and the code), `fmt = 0x02`: as before, and in a personal link, after `expiry`:

`word_kind (1: 1 a key, 2 an introduction) ‖ word (16) ‖ tag (8)`

- A one-time link has none of it. A personal one always has all of it.
- `tag` is where the request goes: a key tag, or the intro tag. What is behind the link is still found by the tag that follows from the seed.
- **The kind of the word is said openly,** since V has to look for an introduction among all friends, days and numbers, which takes some 20 ms with 500 friends. If V tried a word as a key first and as an introduction then, a made-up one would take longer than a dead one, and the spec wants both to take the same time. Whoever has the link knows from whom it came anyway.

**`RequestBody`** is 952 B, it was 936: after the tokens `word_kind (1) ‖ word (16) ‖ 0 (2)`. With a one-time link all of it is zero.

**`InviteBundle`** of a personal link gets the list at its end: 128 marks of 8 B, strictly ascending. That of a one-time link stays as it is. So the sealed one has 7 185 B or 8 209 B, and `INVITE_BUNDLE_MAX` is 8 224.

## 3. Content objects, in a session with a contact

| Type | Payload | Rule (M1b §9.2) |
|---|---|---|
| `0x1F` `BlockNotice` | `kind (1) = 1 ‖ s (32)`, `s` not zero | to one device; never makes a session; counts only from a device of that account's manifest that stands |
| `0x20` `Marks` | `count (1: 1 or 2) ‖ mark (8) × count`, distinct | to all of the account's devices; the mark is the sending device's |
| `0x21` `DoorList` | 128 marks of 8 B, strictly ascending | with V's first answer, to one device |

A mark is `r (4) ‖ m (4)`. A device has two if its two places for the secret differ (spec §3.2). `0x22` is kept for the door's answer and `0x0C` for "Introduce me to *V*": pieces 4 and 7.

## 4. Sync ops

`SYNC_VERSION` is 3. The header stays. In the digest: all of the new ones.

| Kind | Body | Its key |
|---|---|---|
| 5 `Block` | `account (32) ‖ blocked_ms (8) ‖ source (1) ‖ again (1) ‖ S (32) ‖ told_count (1) ‖ device_id (16) × 8` | as before |
| 23 `Came` | `account (32) ‖ at_ms (8) ‖ way (1) ‖ by (32) ‖ day (4) ‖ n (1) ‖ named (1)` | `account ‖ at_ms ‖ way ‖ by[..15]`, 56 B |
| 24 `Mark` | `account (32) ‖ device_id (16) ‖ count (1) ‖ mark (8) × 2` | `account ‖ device_id` |
| 25 `Answered` | `account (32)` | the same |
| 26 `LinkShared` | `number (4) ‖ link (8) ‖ shared_ms (8) ‖ public (1) ‖ to_kind (1) ‖ to (32) ‖ app (1 + 32) ‖ note (1 + 64)` | `number` |
| 27 `DoorOpened` | `group (32) ‖ at_ms (8)` | the whole body |
| 28 | free: `HeardAhead` was taken out before any release (orch, 8230980270) | |
| 29 `DoorList` | `(mark (8) ‖ until (4)) × 128`, strictly ascending by mark | one zero byte |
| 30 | kept for who waits (piece 4) | |
| 31 `BlockedBy` | `account (32) ‖ s_id (8) ‖ day (4) ‖ state (1) ‖ s (32)` | `account ‖ s_id ‖ state` |
| 13 `Setting`, id 5 | "Ask me first", 0 or 1 | the id |

- **`Block`.** `S` is never zero. Blocks with the same `S` are one person ("This is Tom", spec §3.5). `told` are the devices for which the maker has made a notice, strictly ascending, the free places zero. `blocked_ms` is the maker's clock.
- **`Mark`** with one mark has zeros in the second place. **`app` and `note`** are a length and then a field of fixed size, zeros behind the text.
- **`Came`.** `way`: 1 a given key, 2 a public one, 3 a group, 4 a friend. `by`: the key's number, a u32, and 28 zero bytes; the group's id; the friend's account. Neither of the last two is ever zero. `day`, `n` and `named` (0 or 1: the account stood in the word) are the introduction's, and zero for every other way. *A word is used up if another account has a `Came` with the same friend, day and n.* One-time links and people met nearby have none: V has chosen them.
- **`LinkShared`.** `number` is that of the key, with its kind on top, `link` the invite tag. `public = 1` on a given one: V has made it public by hand, and every `Came` by it counts as by a public one with that number. *`public` says whether the copy counts as a public one. It's 1 for each key whose kind is public, and 0 there is refused; on a given one it's 0, or 1 once V has made it public by hand (orch, 8228106219).* `to_kind`: 0 unknown, 1 an account, 2 a group; `to` is zero exactly when it is unknown, and `link` never is. It isn't in the backup: after a restore a copy is "a link that you shared before", and one that was made public by hand is a given one again. That closes more and never less.
- **`DoorOpened`.** `group` zero is "Open now", else "Let members write to me again".
- **`DoorList`.** The list behind the link as V's devices share it, and the day on which each place ends. Which places are real isn't said: they are those that belong to a blocked account's `Mark`. If two devices change it at once, one of the two wins, and whoever sees that a blocked account's mark is missing puts it in again.
- **`BlockedBy`.** `state`: 1 it stands, 2 ended, and then `s` is zero. A later block has another `s`, so another row, and an old end never ends it. **The state is in the key, and a row with 2 guards and deletes the one with 1:** else a device that was away and hears its notice late would write "it stands" with a higher id after the end (the blocking helper, 8219963508). An ended row stays, some 80 B.

**A `Came` is made only once the account is proven** (orch, 8236584877). An accepted request is a claim: it stands under an id of its own, on one device alone, and may lapse without a word (M1a §6.9). Until then its ways stand in `contact.came` there, each as `at_ms (8) ‖ clock (8) ‖ way (39)`, and go with it. Once it's proven they become `Came`s with the times at which it came, and they do so at a block of the account that it claims to be as well: what it came by is dead then. **A `Came`'s counter is the highest that its device knew when it came, and not a new one** (after orch, 8237528574): rule 3 of the door goes by it, and whoever was here before a word was heard has a lower one.
  - *With the counter of when it's said,* four who came together, each in the name of an account that is never proven, would shut the door for 60 days once they're blocked one after the other.
  - *With a new one taken when it comes,* they'd do it still if the block is made on another device: nobody hears of an id that no op has, so that device's clock stays behind, and its words get counters that the four have already.
  - So the id of a `Came` may be that of another op too. Nothing goes by an id alone: a row stands under its kind and key. Two `Came`s of one key, which takes the same account, millisecond and way, are one; the second is left out, and the block that says it goes through. That counter is at least 1, also on a new account's first device, which knows none yet.
  - **At a block the `Block` comes first, then the `Came`s of whoever claimed to be that account** (orch, 8238571766), here, where it arrives, and in a backup. The other way round nothing keeps them yet, and the device drops its own for good.
  - *Whoever looks whether a friend's word is used up looks there too.* So "is a contact" below means one that is proven.

**`Mark` lives as long as the account is a contact, a `Block` of it is known** (M5a §4.3's *cut:* standing, or undone and not yet in `sync_gone`), **or a `ContactRemoved` of it isn't in `sync_gone` yet. `Came` lives so too, and also as long as the key that it names can still open the door** (orch, 8219843462 and 8221655943):

- An op of these kinds for any other account is dropped and leaves no row.
- **`ContactRemoved` neither guards nor deletes them.** Tom came by a key, was removed without a block, came back by a one-time link and is blocked: the key has to die, since he still has it. Also a removal on one device at the moment of a block on another would else take the key out of the block for good.
- **They outlive the end of a block.** Tom came by a key, was blocked, unblocked, came back by a one-time link and is blocked again: the first key has to die once more, since he still has it.
- **"The key can still open the door"** means: `way` is 1 or 2, and a personal link of V's stands. Tom came by a key, was removed, comes back a year later by a one-time link and is blocked: the key has to die, since he still has it. If V gives up the link, every key dies with it, and these rows go. *The price* is some 135 B for each person who once came in and was removed.
- **Against a flood:** of the rows that nothing but the key keeps, the 4 096 newest stay, by `at_ms` and then by key (`CAME_KEPT_MAX`). That gives the same rows on all devices, in whatever order they come.
- When the last of these ends (the pair of a block or the removal shrinks to `sync_gone`) and it is no contact, they go. Devices shrink by their own clocks, so for a while one may have rows that another lacks: they mean nothing by then.
- `Answered` goes with kinds 1 to 3 in everything, below a removal and below the cut.
- **A device's `Mark` changes at most once a day** (`MARK_EVERY`), the first one at once. A contact's device could else say another one each minute, and each goes to all of V's devices.

**Times and clocks** (orch, 8230980270 and 8231174653). An op says what its maker's clock showed, and no device corrects another one's. The door (spec §3.4) needs three rules for it:

- **"Now" is the device's own clock.** A time of kind 5, 23 or 27 that is later than that counts as now. So a word that lies ahead shuts the door at once, and its time only starts to run when the clock gets there; "Open now" ends it.
- **"Open now", and "Let members write to me again", end exactly the words whose op id is below their own,** whatever the times are. The device that V taps on has heard of the words that it shows, so its op has a higher counter. `at_ms` is only for showing.
- **An account came after a word** if one of its `Came`s by a public copy is at or after the earlier word's time, or has a counter that is at least the earlier word's. *One of them, and not the last one:* else a further way in could take the factor away. The same goes for a friend's rests, with the `Came`s by that friend.
- **While a `Block` stands, every `Came` of its account counts, whenever that was** (orch, 8237161753). By a device that is ahead he came "tomorrow", and one that hadn't heard of the block may have let him in after it. So a block needs to know no `Came` when it's made.

*An earlier version had an op `HeardAhead`, by which a device whose clock two old friends had confirmed told the others when it heard of an op from the future. orch's search found histories in which a plain block by a device that was ahead opened a 60-day door; without the op, and with these rules, there are none, and nothing has to be confirmed.* What is left is in the spec, section 7.

## 5. The unblock object

One fragment (M1b §6.4) of object type `0x18`, under the cover of kind 8: `secret = s`, `ctx` zero, `epoch = w`.

- Sealed: `suite (1) = 0x02 ‖ ver (1) = 0x01 ‖ nonce (24) ‖ ct (54)`, 80 B, XChaCha20-Poly1305 under `key(w)`.
- Associated data: `0x02 ‖ 0x13 ‖ V's account (32) ‖ B's account (32) ‖ w (4)`.
- Plain: `kind (1) = 1 ‖ link (1: 0 none, 1 there is one) ‖ seed (32) ‖ expiry (4)`, 38 B. Without a link the rest is zero, so nobody sees by the length whether there is one. The link is a one-time one of the account that blocked, without nodes.

## 6. A new device, and the backup

**Contacts** say "not answered yet": flag 16 of `ContactRow`, flag 4 of the backup's contact. Not set means answered, as with everybody whom V has invited.

**Links** (`InviteRow`, 201 B, it was 169) have `key_secret (32)` after the access key: not zero in a personal link, zero in a one-time one.

**Device link,** `DEVLINK_VERSION` 3. A new record 24, `Op`: one sync op as it is encoded in §4, header included, of kind 5, 23, 24, 26, 27, 29 or 31. These records stand behind the `SyncGone` ones in one unbroken run, ascending by kind and key as in section 11 of the backup, since what may stand depends on the rows before them (orch, 8229139964). The new device stores each with its id. `SyncLww` no longer has rows of these kinds, nor its fields `blocked_ms` and `source`: it keeps kinds 1 to 4, 6 to 20 and 25. So the body of a block is said once.

**Backup,** `BACKUP_V2_VERSION` 3:

- Section 3, blocks, one entry for each `Block` that stands, strictly ascending: `counter (8) ‖ device_id (16) ‖ account (32) ‖ blocked_ms (8) ‖ source (1) ‖ again (1) ‖ S (32)`, 98 B, in the order of `account ‖ counter ‖ device_id`. An account can have several.
- Section 11, ops as in §4 with their header, each after its length: `len (2) ‖ op`, strictly ascending by kind and key: `Came` of the contacts and blocked accounts that are in this backup, `Mark` of the blocked ones, `DoorOpened`, `DoorList` and `BlockedBy`. The section comes last, after "left out"; 10 is kept for groups.
- The `Came` rows that nothing but the key keeps go in last, the newest first, as far as there is room beside all contacts.
- *Contacts' marks aren't in it:* their devices give them again with a new session.
- **After a restore the blocks are ops again, with the ids that they had.** Before, they had no op, so an unblock never reached a device that was linked later. *Such an op is no decision of the user's on this device:* if the search finds a newer backup without the block, the block goes.
- **A backup from before (version 1) names the blocked accounts and nothing else.** Their blocks stand without an op while the search goes on, and get one of their own, with a new `S`, when it ends. The blocked one had no notice for them, so that the end isn't told at once either is all right there (orch, 8229139964).
- **`BackupPiece` has a version number of its own, 2:** manifests and the groups' objects are cut into the same pieces.

**Store:** migration 9. A store from before is refused, as at migration 7: people make their test accounts anew.

## 7. Versions

`NET_VERSION` 4, `SYNC_VERSION` 3, `DEVLINK_VERSION` 3, `BACKUP_V2_VERSION` 3, `Invite` format 2, main store 9.

## 8. Tests of piece 2

- Vectors, round trips and refusals for each layout; a fuzz target for each decoder.
- **The key is dead** after: a block, an unblock, a return by a one-time link and a second block; a block and a restore on an empty device from the backup; a block and a device linked afterwards; a `Came` that arrives after the `Block`; a removal on one device at the moment of a block on another, in both orders.
- **Two ways at once:** two devices let the same account in by two keys, and after one round of the repair both have both.
- **Three devices, random ops in any order, twice, some lost, and rounds of the repair:** the same rows on all, and the same door as `door.rs` works out from the whole set.
- A key's number is never drawn that any `Came` or `LinkShared` has, whatever its kind.
- Tom came by a key, was removed, and the removal is forgotten; then he comes by a one-time link and is blocked: the key is dead. 5 000 who came and were removed: 4 096 rows, the same on all devices.
- Wrong clocks, behind and ahead: the reference's 314 cases (`m5c-door-ridc-inputs.kat`), and the door's laws on random histories in which any device's clock is wrong.
- Who came by a friend's word, and with which marks, is heard of before the contact: it leaves no row, and comes once more.
- Somebody comes by a friend's word and never proves the account: no op, equal digests, nothing on the way. Then with proof, by two devices at once. And blocked before the proof.
- An old backup with a block and a newer one without it, in both orders.
- A notice that is heard after its end, on another device.
