# M5b spec: groups (`hp-group`)

**Status: first draft, 2026-12-29, for review. Nothing is approved and no code is written.** Drafted by a Cloud helper from `docs/briefs/M5b-groups.md` (orch), on `main` a9c430e2.

**How to read it.** §1 is point 1 of the brief, how a message reaches a group over the internet. It stands by itself and is decided first. Everything after it is a proposal that rests on §1's pick; §2.3 says what changes if another way is taken.

**What the numbers are.**
- *Measured* are only the parts the project had before: stamps, signatures and setups (M4c A6, A8; M5a §6.3) and DHT lookups (`docs/spikes/dht-punch.md`).
- *Modelled* are the times of §1 and the attacks of §6.4, in small Python programs (`docs/reports/group-models/`). **They aren't `hp-sim`, which the brief asks for:** its internet is an oracle without anchors, so it can't tell the ways apart today. Step 1 of §12 changes that.
- *Calculated* is all the rest.
- **Stamps** are given for the S24 (0.07 s each on 4 cores, 0.005 s with its GPU) and for 2018 chips (0.185 s at the fast end, 0.385 s at the slow end, both without a GPU).
- A "member" has two devices unless it says otherwise, as in the brief.

---

## 0. Where HLD §10 no longer fits

Each of these is a deviation to be approved with the spec and then written into the HLD.

| # | HLD | This draft | Why |
|---|---|---|---|
| W1 | §10.2: a group message is one bundle under one tag that all members share | Every member has a tag of its own for each group (§3). Bigger groups pass a message on from member to member (§1) | A sender hands a bundle to the first relay that answers for a tag (M4 §6.1), so one bundle reaches the members at one relay. And a shared tag shows a relay, a mailbox and the DHT that people belong together |
| W2 | §10.2: sender keys for every group | Up to `GROUP_PAIRWISE_MAX` (24) devices: the ordinary sessions, as in a 1:1 chat. More: sender keys (§5) | It costs a small group nothing more over the internet, and it's stronger: post-quantum sender authentication, healing with every answer, no signature |
| W3 | §10.2: pairwise sessions "are created from manifests exchanged through the group log" | Members who aren't contacts have no address for each other today: a device tag needs the account's `tag_key`, which only contacts get. The address comes from the group's secret (§3), and the reader sets up the session (§5.3) | Otherwise the sessions can't exist, or strangers get a key that contacts have |
| W4 | §10.2: mailboxes get the `group_tag_key` and learn "how much traffic its owner's groups carry, and nothing else" | A mailbox gets a key that is good for its owner alone (§3.3) | With one key for all, a mailbox that serves two members sees that they share a group, and can test every neighbour for it |
| W5 | §10.1: three rules for operations at the same moment; "a tie goes to the lower hash" | §6.3 | Under the rules as they stand, somebody who has left, was removed or has given the group away can go on acting in it (§6.4) |
| W6 | §10.1: an operation is signed with the device's DSK | With a key made for this group alone (§6.1) | A DSK signature proves to anybody that this account was in this group (brief, point 13) |
| W7 | §10.4: `RotateSecret` has no row; `Leave` changes no key; no operation says that a device was revoked | §4, §6.2 | Somebody who leaves could go on reading, and a stolen device could go on acting |
| W8 | §10.4: a cut-off is a counter for each member | For each device, on a counter that never starts again (§6.5) | A member has up to 8 devices, and chains change every week |
| W9 | §10.5: a newcomer gets the log and the manifests | The state, and manifests only of those who write (§7.1) | 8.4 MB of manifests and prekeys for 250 members |
| W10 | §10.4: `TransferOwner` by the owner alone | Under a key that needs the passphrase, accepted by the new owner, and final once more than half of the members have seen it (§6.6) | A thief with an unlocked phone could give the group away. And two transfers by one owner can't be told apart by a hash that the forger chooses |

Unchanged: the roles and the table of §10.4, 250 members, no history for newcomers, no automatic successor, the content types of the 1:1 chat, every constant of HLD §17.

---

## 1. How a message reaches a group over the internet (point 1)

### 1.1 The ways

| | Way | Stamps |
|---|---|---|
| a | one shared tag; the sender hands the bundle to every relay that answers for it | 1 |
| b | one shared tag; the first relay passes the bundle on to all others that it finds | 1 |
| c | one shared tag; all members register at the same 3 relays, chosen from the group's key and the day | 1 |
| d | one shared tag; members pass the bundle on along the links and anchors that they have anyway | 1 |
| **e** | **a tag for each member; the sender serves 8 devices, and each of these passes the message on to a part of the rest** | 1 for each device, shared among all |
| **f** | **a tag for each member; the sender serves all of them** | 1 for each device, all at the sender |

(a) to (d) are the brief's. (e) is (d) with an order in it and without the shared tag. (f) is what a 1:1 chat does today.

### 1.2 What the model says

200 runs each, 2 devices for each member, a third of all devices on, 2 or 3 anchors for each device. The times are until 95 % of those who are on have it, median. In (e) and (f) the first number is an S24 on 4 cores, the second a 2018 chip at the slow end.

| | 5 members | 30 members | 250 members |
|---|---|---|---|
| **a** | 3.2 s | 4.6 s | 15.5 s |
| **b** | 4.2 s; failed in 2 of 200 runs | 5.4 s; failed in 12 of 200 | 16.3 s |
| **c** | 0.3 s | 0.3 s | 0.3 s |
| **d** | 0.2 s; failed in 9 of 200 runs | 0.6 s; failed in 82 of 200 | 0.7 s; failed in 31 of 200 |
| **e** | 1.4 / 2.7 s | 6.6 / 9.5 s | **9.1 / 19.4 s** |
| **f** | **1.4 / 2.7 s** | 3.6 / 15.7 s | 25 / 135 s |

*Failed* means that fewer than 95 % of those who were on got it at all. The table is for 2 000 relays. With 50 relays (a) and (b) take about 4 s for 250 members, and (d) reaches all of them in every run; with fewer members it still fails now and then. The rest hardly changes. (b) fails because a lookup is taken to find 9 of 10 relays.

| 250 members | Sends the sender | Sends or gets the busiest relay | One relay sees at most | What the DHT shows |
|---|---|---|---|---|
| **a** | **6.5 MB for each message** | 10 KB | 3 devices of the group (15 with 50 relays) | a tag that about 900 relays announce: that there is a group, and its size |
| **b** | 7 KB | **5.9 MB for each message** | the same, and one relay has the list of all others | the same |
| **c** | 3 KB | 168 KB | **all 500 devices with their addresses,** at each of the 3 relays | an ordinary tag |
| **d** | 5 KB | 3 KB | as (a) | as (a) |
| **e** | 140 KB | 8 KB | **one device, and nothing that ties it to another** | ordinary tags |
| **f** | 3.5 MB | 8 KB | the same | the same |

**What the model leaves out:** loss, slow uplinks, a relay's caps, direct links between contacts (they make (e) and (f) faster and cheaper), and links that are already there. It takes a tenth of what a device believes about who is on to be wrong. In (d) a member has links to 4 others on average.

### 1.3 The pick: (f) for small groups, (e) for the others

- **Security first.** With (a) to (d) somebody outside can see that a group exists, how large it is, or who is in it. With (e) and (f) every bundle looks like one of a 1:1 chat, to relays, mailboxes, carriers and the DHT.
- **(c) is by far the fastest, and the worst:** three strangers would have the list of all members' addresses, for every group and every day. (b) lets one message cost a relay 5.9 MB, which is also a weapon.
- **The price** is one stamp for each device, once in the whole group instead of once in all, and some seconds. In a group of 250 the sender makes about 20 of them, and everybody else one for each message on average; the busiest device made 44 in the median run.
- *For everybody's battery:* a group of 250 with 1 000 messages a day costs each member's device about 1 000 stamps a day: 70 s on the 4 cores of an S24, 5 s with its GPU, 6.4 min at the slow end of 2018. A device that is paused by HLD §7.4 (battery below 20 %, battery saver) passes nothing on.
- **The limit between the two is `GROUP_PAIRWISE_MAX` = 24 devices.** There (f) takes the sender at most 23 stamps, 1.6 s on the S24 and 8.9 s at the slow end of 2018.

### 1.4 On a mesh without internet

HLD §10.2's one bundle is right there, above all over Bluetooth. A shared tag for radio links alone could come with M6, when airtime can be measured; the envelope of §5.2 fits under one as it is. **M5b has none.** What that costs until then: members who aren't contacts don't find each other on a LAN without internet. A message still goes from contact to contact.

### 1.5 The rules of (e)

1. **Contacts first.** A device gives a new message at once to every member device it has a direct, bound link to, as `Flow` frames, without a stamp. Whoever gets one does the same, once.
2. **Parts.** Every device has a place on a ring of 65 536: the first 2 bytes of `BLAKE3(message ‖ device_id)`. A bundle says which arc its receiver is to serve. The sender cuts the ring into `GROUP_PARTS` (8) arcs, each with the same number of the devices that it believes to be on, and gives each arc to one of them. That one does the same with its arc. With 8 devices or fewer left, each gets its own copy with an empty arc.
   - An arc and not a list, so two devices whose view of the members differs still leave nobody out that either of them knows.
   - *Believed to be on:* it acknowledged something in the last hour.
3. **Those who seem to be off** come in a second round, after everybody else, with their mailboxes' tags in the slots (§3.3).
4. **The ack** is the ordinary one (M1b §6.7). A paused device doesn't ack a bundle with an arc until it has served it. If nothing comes in `GROUP_HAND_WAIT` (5 s), the arc goes to another device in it.
5. **An arc is good for 60 s** after the message's `sent_ms`. Whoever gets it later, from a mailbox say, serves nobody.
6. **What is still missing** (a helper went off, or a changed app took an arc and did nothing): §5.5. Which devices help is drawn anew by each message's hash, so a bad member can hold up a part of one message, never the same people again and again.
7. **Never a direct link to a member who isn't a contact,** in either direction: no presence, knock or punch, only by way of anchors. Nor is anybody asked who says that they hold something for a group's tag (M4 §6.1, `claude/review-collect`): a device collects from its own anchors and mailboxes. A test lists every place that opens a link.

---

## 2. Scope

### 2.1 Two halves, as in the brief

- **M5b-1:** create, add, write, leave, remove, roles, mute, read-only, transfer, key changes; several devices; mailboxes; restore.
- **M5b-2:** group links (§9), after the blocking design is decided.

### 2.2 Out of scope

Group calls, any UI, old messages for newcomers, more than 250 members, a shared tag for radio (§1.4), media (M7).

### 2.3 If another way of §1 is taken

With a shared tag (a to d), §3 becomes HLD §10.2's one key, §5.1 falls away, and §8's table gets a line for each party that then sees the group. §4 to §7 hold as they are.

---

## 3. Addresses in a group

### 3.1 The secret

A group has a `group_secret` (32 B, random). **It gives addresses only. No content is ever protected by it,** so whoever has it wrongly can send junk and look for tags, and reads nothing.

```
inbox_key(member) = derive_key(GROUP_INBOX, group_secret ‖ account_id)
device tag        = tag(inbox_key, "gdev", device_id, epoch)
mailbox tag i     = tag(derive_key(GROUP_MBOX, inbox_key ‖ i), "gmbx", epoch),   i = 0, 1, 2
cover             = as M1b §6.7, a new kind 6, with secret = inbox_key and ctx = device_id
```

- Every member can address every other one. Whoever has only one inbox key can't compute another.
- **Two contacts** use their ordinary tags and sessions, so a group in which all are contacts needs no tag at all.
- **Which secret:** the newest one that the receiver has confirmed. Every group message names its secret by 4 bytes, and that is the confirmation. It's the same rule as for an own device that is behind (M5a §4.3).
- Listened on are the present secret and the one before, that for `AKS_OLD_LISTEN` (4 epochs).
- *Price:* a member can see at which relays another member's tags are, so whether that one is on. A contact can do so today; in a group a stranger can, too, until the next change of the secret after they are gone. **Not the address, and not who is near:** inbox tags never go into the filter that neighbours see.

### 3.2 Places at an anchor (point 2)

- Registered are the tags of **today and yesterday,** 2 for each group with a stranger in it. Older bundles come from the mailboxes.
- A device needs 13 or 14 of its 64 places without groups, so 25 groups fit. **Proposed: `ANCHOR_CLIENT_TAGS_MAX` 128 and `GROUPS_MAX` 50.** Neither is in HLD §17.
- An anchor's own limit of 2 000 tags stays: about 37 clients with 20 groups each, or 17 with 50. Whoever finds one full takes another (M4 §6.1). *To be measured:* the DHT announces of an anchor whose clients have 20 groups each.

### 3.3 Mailboxes (points 2, 3, 10)

- An account gives up to 3 of its mailboxes one `gmbx` key for each group: `MailboxGroupKey { slot, i, key }`. The mailbox also gets the inbox key, so that it can check the cover before it stores (M5a §5.4). It learns that its owner is in some group and how much comes for them, and nothing of the others.
- It lists 2 tags for each owner and group (tomorrow's is the one that senders use). With 25 owners in 20 groups each these are 1 000 of its 2 000. *Price:* a carrier who meets it later than the next day doesn't recognise it.
- **Group messages are acknowledged,** since each bundle has one receiver. So a mailbox and the carriers drop them, unlike in HLD §8.4.
- **A share of its own:** groups take at most a quarter of an owner's 100 MB, and one group at most half of that. So no group pushes out what contacts write.
- **What stops one member from filling them:** a bundle for each device costs its writer a stamp, unless others pass it on. They do that for one device for at most `GROUP_RATE` (60 messages in 10 min, 1 000 a day). Beyond it the writer has to serve all by itself: 24 000 messages of a full 12.5 MB share for 249 members are 6 million stamps, about 5 days on an S24.
- Anchors hold group bundles as others, within the client's 256 KB, but **a bundle for a group's tag goes before one for an ordinary tag.** The client marks such tags in `Register`. *Price:* the anchor sees that a tag is a group's, and not which. *For orch:* is that worth it?

---

## 4. The secret changes

**When it is due:** after a member was removed or has left, or a device was revoked. **Who does it:** whoever removed, or the account that revoked its own device, in the same step. After a `Leave`, or if it stays undone, the admins' devices by rank, 10 min apart; after 24 h any member.

- `RotateSecret` carries only a hash of the new secret. The secret itself goes in sessions: at once to everybody the changing device has a session with, for one stamp each (498 devices: 35 s on the S24, 3.2 min at the slow end of 2018). **Everybody else asks the device from which it got the notice,** and checks the answer against the hash. So the work spreads by itself.
- Nobody is cut off meanwhile: each is addressed under the last secret that it confirmed.
- **Two at the same moment.** Counted is the change whose predecessors contain every removal that stands. If there is none, each of the two is known to one of the removed: then `derive_key(GROUP_MERGE, both, sorted)` is used until a new change is made, which is due at once. *Two removed members who work together can compute the merged one. They get addresses until the next change, and no content.*
- At most one change an hour (`KEY_ROTATION_BATCH`), except after a removal or a revocation.

**Doors: away for long, and restored (point 11).** Somebody who was away for 40 days knows no present address. So a group also has a `door_key`, changed once in 90 days with a change of the secret, and the old one is kept for 90 more. Three devices of owner and admins, by rank, listen on one tag each made from it. Whoever comes back sends one bundle there: a sealed notice with their manifest's `ObjectRef` (M5a §6.3). The door checks that the manifest is that account's and the account still a member, and answers in a new session with the state and the secret. *Price:* a removed member keeps the door key for up to 180 days, and so sees whether these three are on. It gets no answer.

---

## 5. Messages

### 5.1 Up to 24 devices: the sessions of 1:1 chats

A group message is an ordinary ratchet message to each device: new `dtype 0x06`, `group_ref (8) ‖ seq (8) ‖ state_tag (8) ‖ secret_id (4) ‖ content object`. That leaves 214 B of text with one parent in one bundle; longer ones go as M1b §7.2 has it.

- Own devices are members like any other, so there is no `self_sync` copy.
- Everything built for 1:1 holds: acks, sending again, the copies for a new device, 30 days at mailboxes.
- **A session with a member who isn't a contact is a *member session*.** It takes group messages, keys and operations, and nothing else: no 1:1 message, call, address key set or link binding. It ends when the two share no group.
- A block deletes the contact's session as today. If both are in a group, a member session takes its place. *The blocked one can see that,* so it belongs into the blocking design's list of what a block shows.

### 5.2 More than 24 devices: sender keys

As HLD §10.2: a chain for each device and group, a step for each message, new after 7 days or 1 000 messages. The envelope is one more type, `0x17`, 400 B, under the cover like all others:

| Offset | Len | Field |
|---|---|---|
| 0 | 1 | type `0x17` |
| 1 | 4 | the arc of §1.5 (from, to). Not signed, since each helper sets it |
| 5 | 8 | hint: `derive(GROUP_HINT, hint_key ‖ n)`, as in M1b §6.3 |
| 13 | 387 | AEAD under the message key, with the group and `n` bound: signature (64) ‖ length (2) ‖ `seq (8) ‖ state_tag (8) ‖ secret_id (4) ‖` content object ‖ zeros; tag (16) |

264 B of text with one parent; longer ones go in several envelopes. The Ed25519 key that signs is told in sessions only, so the signature proves nothing to outsiders.

- **`SenderKey`** (inline, 112 B): `group_ref ‖ gen ‖ n ‖ chain key ‖ hint key ‖ signing key`.
- **A new chain is made before the next message whenever somebody has the old one who shouldn't.** Each device keeps the list of those it gave its chain to. If one of them is no longer a device of a member, for whatever reason (removed, revoked, left, an `Add` that turned out void), the chain is dropped. This one rule covers all cases.
  - *After a `Leave` alone,* at most once an hour. Otherwise somebody who joins and leaves in turn makes every writer send 498 keys each time.
- **What a removed member can still read:** what is written by devices that don't know of the removal yet. Nothing after that.
- **The way back from 25 to 24 devices** is taken at 16, so the two ways don't alternate. Every device reads both at any time, so members who disagree about the number still understand each other.

### 5.3 Sessions are made by the reader (point 6)

A device needs a session with everybody it writes to. For 498 devices, all strangers, that's 9 960 stamps: 12 min on the S24's CPU, 64 min at the slow end of 2018. So:

1. A device that wants to write for the first time says so in one notice, with its `ObjectRef`, over the way of §1.
2. **Each member device that hears it sets up the session,** 20 stamps: 1.4 s on the S24, 7.7 s at the slow end of 2018.
3. The writer answers each with its key, 1 stamp.
4. After `GROUP_SETUP_WAIT` (10 min) the writer sets up with those who haven't come, those seen last first, in the background.

**A first message in a group of 250 strangers** is readable by 95 % of those who are on after about 25 s on an S24 and 90 s at the slow end of 2018 (calculated: the notice, one setup, 166 keys). Later ones take §1's time.

- A newcomer sets up with those who wrote in the last 30 days, in that order. With 30 such members: 1 200 stamps, 84 s on the S24, 7.7 min at the slow end of 2018, in the background. **So joining costs the newcomer and not the group,** and joining and leaving again and again is no weapon.
- A writer keeps its chain as it stood when it learned of an `Add` until the newcomer has asked, so a newcomer reads from its joining on, and nothing before.

### 5.4 Who counts

A message is taken if its device belonged to a member in the receiver's state, wasn't muted (§6.5), and `seq` is new. A second message with the same device and `seq` is a changed app: the first one stays, and the member is marked in the app.

- **Delete by an admin:** the deleter must be an admin now and in the state that the message names. It can't be taken back, so a removed admin's late delete does nothing.
- **Disappearing messages** are set by an operation (`SetTimer`), not by a message, so all have the same timer.

### 5.5 What is missing (point 10)

- A message names its parents (M1b §8), so a gap shows with the next message. In a quiet group it shows by the heads: each device sends its own to 2 random members when it comes on, and every 6 h.
- **Up to 24 devices:** as in 1:1 chats, the writer sends again until it is acknowledged. Others are not asked, since nobody else can prove who wrote it.
- **More:** any member answers with the envelope as it came, up to 40 at a time. That is safe where M5a §4.5 forbade it for contacts: a restored or stolen account has no old keys and gets ciphertext only. Envelopes are kept 30 days, at most 16 MiB for each group. One whose message was deleted or has expired goes at once.

---

## 6. The log

### 6.1 An operation

`suite (1) ‖ fmt (1) ‖ group_id (32) ‖ account (32) ‖ device (16) ‖ manifest_version (8) ‖ at_ms (8) ‖ parents (1 + 32 each, up to 8) ‖ kind (1) ‖ len (2) ‖ body ‖ key (1 984) ‖ signature (3 373)`

- About 5.5 KB. `group_id` is the hash of the first one (`Create`), so nobody can make another log for the same group.
- **The key is made for this group by each device** (Ed25519 + ML-DSA-65, as the DSK). Which account it belongs to is said in sessions only. So members are sure of each other, by post-quantum means, and what a member shows an outsider could have been made up by anybody (point 13).
  - The adder tells a newcomer all of these keys as hashes. Each member's device then says its own in its own session. If the two differ, the app says that the one who added you gave you a false list.
- **How it travels:** one bundle with the hash and an object key, over the way of §1, for one stamp. The operation itself is fetched as one piece (two with long cut-offs) from its author's anchors (as M5a §6.3), without a stamp, or from any member who has it. Whoever has a direct link gets it there.

### 6.2 New operations beside HLD §10.4

| Operation | Who | What for |
|---|---|---|
| `Devices { manifest_version, manifest hash, ObjectRef, removed }` | every account, for itself | a device was linked, revoked or restored. The manifest carries the account key's signature |
| `RotateSecret { hash }` | owner, admins; the account in the case of §4; anybody after 24 h | §4 |
| `Accept`, `Seen` | the new owner; everybody | §6.6 |
| `SetTimer` | owner, admins | §5.4 |
| `Checkpoint { state hash }` | owner | §6.7 |

`Remove`, `Mute` and `SetPolicy` carry cut-offs (§6.5). An `Add` may name up to 16 accounts.

### 6.3 Operations at the same moment (point 8)

The state is a function of the set of operations and of nothing else, so whoever has the same set has the same state. *Concurrent* means that neither has the other among its ancestors.

1. **Park** an operation until all its parents are here, its signature holds, and its key is the author's.
2. **Order:** by (depth, hash), as ALGORITHMS §13.
3. **Rank:** what the author was in the state made by the operation's own ancestors. 0: `Create`, `Devices`, `Leave`. 1: the owner. 2: an admin. 3: a member.
4. **Go through the ranks from 0 to 3,** each in the order of 2. An operation *stands* if its author had the right to it in the state made by **those of its ancestors that stand** (rank 0: by all of them), and none of these is so. Transfers by one owner are settled before this (§6.6).

| It is void if a concurrent operation that stands | |
|---|---|
| is `Devices` of the same account and revokes its device | the thief of a phone |
| is `Leave` of its author | who has left |
| removes, demotes or mutes its author | as HLD |
| is the author's own `TransferOwner`, for what only an owner may do | who gave the group away |
| is the owner's and sets the role of the same target, and this one is an admin's `Remove`, `Mute` or `SetRole` | the owner's word on a person stands above an admin's |
| closes adding for members, and this one is a member's `Add` | |
| removes the same account, or is its `Leave`, and this one is an `Add` | as HLD |
| is a `Mute` of the same account, and this one is an `Unmute` | the safer one, as with blocks (M5a §4.2) |
| is a `Leave` of the account that this one makes the owner | the old owner stays |
| is a `Checkpoint` | §6.7 |

5. If a `Remove` or `Mute` stands only after an `Add` or `Unmute` that it voids, that one goes on a list of void ones and step 4 begins again. The list only grows, so this ends.
6. **Apply** what stands, in the order of 2. A `SetRole` to admin counts as an `Add` too, if the target was a member for its author. An `Add` past 250 has no effect. Of two `SetProfile` or `SetPolicy` the later one counts. An owner's `Leave` has no effect.

`Devices` can't be undone by anybody, and a `Leave` only by the revocation of the device that made it.

- **If the removing operation is void itself,** it voids nothing. An admin can't act against an admin, so "A removes B while B removes C" ends with rank: the owner first, then admins, then members.
- **Different operations to different members:** both reach everybody in the end, since each names its parents, and then they are concurrent.
- **What that costs honest people:** if the owner removes an admin while the two can't reach each other, everything that this admin did in the meantime is undone, for two weeks if need be. *People that were let in that way aren't thrown out in silence:* they show as join requests, and any admin takes them again with one tap.

### 6.4 Tried

Both sets of rules in a small model: HLD §10.1 with ALGORITHMS §13 as I read them, and §6.3. *A changed app writes an operation with old predecessors:*

| Attack | HLD's rules | §6.3 |
|---|---|---|
| an admin leaves, and later removes a member | works | fails |
| an admin removes another one, dated before that one's promotion | works | fails |
| the owner of before makes a second transfer, with a hash that is lower | works | fails |
| the owner of before removes an admin, dated before the transfer | works | fails |
| an admin's revoked phone removes a member | works | fails |
| a member adds somebody, dated to when members could | works | fails |
| a removed admin adds a helper, makes it an admin, and the helper acts | works | fails |
| a revoked phone does the same | works | fails |

Then 20 000 random groups (8 accounts, 2 devices each, partitions, up to 120 operations), with about 45 000 late operations by people who had lost the right, and the same by way of a hidden helper where one could be made: **none changed the state, and there was always exactly one owner.** 300 of the sets, taken in 3 random orders each, gave the same state each time. *Not in the model:* `Checkpoint`, `RotateSecret`, group links, the limit of 250. HLD says nothing about a revoked device or a `Leave`; "works" there means that no rule stops it.

### 6.5 Cut-offs (point 9)

`seq` is a counter for each device and group. It goes on over new chains, and is stored before a message leaves.

- `Mute`, `Remove` and `SetPolicy{send: admins only}` list the highest `seq` seen from each device concerned: 16 B each, 8 KB for 498.
- **A device that isn't on the list has 0,** so one that is linked after a mute is muted, too.
- A late message at or below its cut-off is shown. One above it is taken away again where it was shown before, and its writer's app says so.

### 6.6 The owner

- `TransferOwner` is signed with an owner's key of this group. It is kept in the account slot, so it takes the passphrase, as revoking a device does. It counts once the new owner's `Accept` stands.
- **Two transfers by one owner,** from two devices or by a changed app years later: each member's app signs `Seen` for the first one that it gets, and never for a second. The one with more of them stands. So nobody can take a group back with an operation that is dated back, unless half of the members help. *Price:* one operation from every member, once for each transfer: for 250 about 250 stamps for each device.

### 6.7 A log that doesn't grow for ever

An open link lets 10 join in an hour. If all of them leave again, the log grows by 2.6 MB a day. So the owner's app makes a `Checkpoint` after 256 operations: a hash of the state. Everything that isn't among its ancestors is void, and everything before it can be deleted. If that voids an honest operation, such as a removal by an admin who was away, its author's app makes it again at once.

- Only the owner can, since a checkpoint undoes what others did. If the owner is gone, the log only grows.
- *Not tried in the model. For orch and the reference to attack.*

---

## 7. Members and devices come and go

### 7.1 Joining (point 5)

`Add` by somebody who may, for one of their contacts. The setting "who can add me" stays as HLD §10.5 has it.

- **The welcome** is the state: for each account its id, role, manifest version and hash, its devices with the hashes of their keys, and an `ObjectRef` with anchors. About 385 B each, **96 KB for 250 members in place of 8.4 MB.** Over a direct link, else as chunks (270 stamps).
- **Manifests** (33.5 KB with prekeys for two devices) come from their owner's anchors, and only of those the newcomer gets a session with.
- **What a lying adder can do:** show a false state. The newcomer checks it against the owner's last checkpoint and against the `state_tag` in every message of others. A difference is shown.
- Every account sends its `ObjectRef` anew once a week, when its prekeys change.

### 7.2 What happens when

| What | What the group does | Limit |
|---|---|---|
| **A device is linked** | `Devices`. The old device hands over the state, all chains as they stand, and with the history the group's messages. So it reads at once | — |
| **A device is revoked** | the manifest goes to the contacts first (M5a §3.2), then `Devices` and `RotateSecret` for each group. Every writer makes a new chain | the thief reads until each writer knows of it. With 20 groups of 250: about 10 000 stamps, 12 min on the S24's CPU, 64 min at the slow end of 2018; the smaller groups go first |
| **A device leaves by itself** (M5a §3.4) | a device that stays does the same for it | — |
| **Restored from the 24 words** | the backup has each group's id, secret, door key and name, 170 B. The new device makes `Devices` and brings it to a contact who is a member, or to a door | no old messages, as in 1:1 chats. If the group's door key changed twice since the last backup and no contact is a member, somebody has to add the account again. In a full backup 50 groups take the place of about 20 contacts |
| **Whoever has the 24 words** | the same: joins as a new device, reads from then on | every member sees "X has a new device", and X's other devices raise the alert of M5a §3.6 |
| **A member is away** for up to 30 days | mailboxes | — |
| **For longer** | contacts in the group or a door bring state and secret. What was written meanwhile comes from other members if it is less than 30 days old and the group has more than 24 devices | older messages are lost, and the app says that there is a gap |
| **The owner's account is lost** | HLD §10.4: the admins go on | no checkpoint, no new owner |

---

## 8. Who learns what

| Part | A member | A removed member | A relay, a carrier, the DHT | The user's mailbox |
|---|---|---|---|---|
| **That there is a group** | yes | knew it | nothing by the tags. The first relays that a writer goes to can count that about 8 to 23 bundles leave at one moment | that its owner is in a group with strangers, and how much comes |
| **Who is in it** | every account id, name, role, the number and ids of the devices | as of the removal. Later ones only if a member tells | no | no |
| **What is written** | all from its joining on | all until each writer knows of the removal | no | no |
| **The user's address (IP)** | no, unless they are contacts | no | the user's own anchors, as today | as today |
| **When the user is on** | yes, at the anchors that serve the tag; and by the acks | until the next change of the secret; for the three doors up to 180 days | the user's anchors, as today | as today |
| **Who did what** (operations) | yes | as of the removal | no | no |
| **A proof for outsiders** | none, of messages or operations | none | — | — |
| **That somebody blocked somebody** | no, except the blocked one (§5.1) | no | no | no |

*Not solved:* a member with a changed app can keep everything it could read, tell others, and keep back what it should pass on. A future quantum computer *in the hands of a member* could forge another member's messages in groups of more than 24 devices (HLD §10.3). The operations and the small groups are safe from that.

---

## 9. Group links (M5b-2, after the blocking design)

As HLD §10.5, with three changes that can be said today:

1. **A link closes when an admin is demoted or removed, or a device of an admin is revoked.** They know its seed, and could answer in the group's name with a false group. New prekeys don't help (M5a V5). It's the owner's answer to M5a's Q4, for groups.
2. A request is answered by one admin device, by rank, 10 min apart, so two don't both answer. If they do, two `Add`s of the same account are one.
3. `max_uses` is counted in the order of §6.3, so all agree. `joins_per_hour` is kept by each admin's app and can't be checked by others.

**Open, for the blocking design** (issue #1, 8193997938 point 5): a new account of a blocked person comes through a common group without a link of the user's.
- What it reaches: the group's messages, as every member does.
- What it doesn't reach by this draft: a 1:1 message, a call, the user's address, or the group of contacts. A member session takes none of these (§5.1).
- What the blocking design has to say: how such a newcomer shows in the group for somebody who has blocked a person there, and whether "This is Tom" works on a member. This draft decides nothing about it.

---

## 10. Storage, wire and constants

- **`hp-group`:** pure, `step(state, input) -> (state, outputs)`: the log, the rules of §6.3, the arcs of §1.5, chains, cut-offs. No clock, network or files.
- **Main database, migration 9:** groups, operations, members and their devices, own and others' chains (sealed), who has which chain, secrets and door keys (sealed), kept envelopes, cut-offs. `conversation.kind = 2`; reading, the graph, edits and reactions use the tables of 1:1 chats.
- **Wire:** envelope `0x17`, cover kind 6, `dtype 0x06`, content types for the notice, `SenderKey`, asking for a key, for a secret or for messages, heads, the welcome, the mailbox's group key; new records for a device link; one backup section (10). Each with a version byte, golden vectors, a fuzz target and the Python reference. *The exact layouts come after §1 is decided, since it changes several of them.*
- **New constants, none in HLD §17 but the first two, if the owner wants them there:** `GROUPS_MAX` 50, `GROUP_PAIRWISE_MAX` 24 (back at 16), `GROUP_PARTS` 8, `GROUP_HAND_WAIT` 5 s, `GROUP_SETUP_WAIT` 10 min, `GROUP_RATE` 60 in 10 min and 1 000 a day, `GROUP_KEEP` 30 days and 16 MiB, `GROUP_DOORS` 3 and 90 days, `ANCHOR_CLIENT_TAGS_MAX` 128 (was 64).
- **Crypto:** no new primitive and none left out. Every setup is the one of 1:1 chats, with HQC.

**Ways to save time that were left out, because they lower security**
- *A new chain computed from the old one and the new group secret,* so that a removal costs nobody 498 keys. The content would then hang on the secret, and two members removed at the same moment could read on together.
- *Setups without HQC* for members who aren't contacts (5 fragments instead of 19).
- *Sender keys under the group secret,* one bundle for all. Whoever gets the secret once would read everything until the next change.

---

## 11. Acceptance

All with 2 devices for each member, except where it says 250 members with 1 to 3. ⚑ marks a target to approve.

| # | Test | Goal |
|---|---|---|
| **Delivery** | | |
| G1 | 5, 30 and 250 members in `hp-sim` with anchors, a third on | in the median run, 95 % of those who are on have a message within 3 / 10 / 10 s ⚑ at the S24's rates and 5 / 15 / 25 s ⚑ at the slow end of 2018 |
| G2 | The same; a tap at every relay, mailbox and DHT node | none has two tags that it can tie to one group, and no tag has more announcers than an ordinary one |
| G3 | A fifth of the members take arcs and serve nobody | nobody lacks a message for more than 6 h ⚑ after coming on |
| G4 | A day with 249 strangers: no address of the user's reaches one of them; a list of every place that opens a link | none |
| G5 | One member writes 10 000 messages in an hour | the 1:1 messages in the others' mailboxes are all there |
| **The log** | | |
| G6 | 250 members, partitions, random operations | the same state on every device |
| G7 | §6.4's attacks, and each line of §6.3's table | as in the table, in Rust and in the reference |
| G8 | HLD §10.4's table, each row for each role and with a second device | as in the table |
| G9 | 5 000 operations with 500 branches | 1 s ⚑ on the S24, 5 s ⚑ at the slow end of 2018 |
| G10 | A checkpoint against concurrent removals | whoever was removed is out in the end |
| **Reading** | | |
| G11 | A member removed, a device revoked, an `Add` that turns out void | reads nothing from a device that knows of it |
| G12 | A newcomer | reads nothing from before its `Add`, and all from every writer after it |
| G13 | Muted: a counter above the cut-off, one that goes back, a device linked after the mute | discarded by all |
| **Coming back** | | |
| G14 | Away for 40 days, with two changes of the secret | back in the group within 1 min ⚑ of coming on, with and without a contact in it |
| G15 | Restored from the 24 words; a linked device; a leave; a revocation | each row of §7.2 |
| G16 | "Who can add me", all three | as HLD §10.5 |
| **Real devices** | | |
| G17 | The PC and the S24 in one group with `hp-cli`; a group of 30 simulated members, 1 000 messages | the report gives time, stamps and battery |

M5b-2 has HLD §16's tests of group links beside these.

---

## 12. Steps

| Step | What | Who (proposal) |
|---|---|---|
| 1 | Point 1 in `hp-sim`: anchors, a DHT and stamps, the six ways of §1.1 | a Cloud helper, beside M5a |
| 2 | The owner decides §1; orch and the reference attack §6.3 | owner, orch |
| 3 | The exact layouts; the owner approves the spec | a Cloud helper, owner |
| 4 | `hp-group`: the log, against the reference | a Cloud helper, orch's implementor |
| 5 | Groups up to 24 devices, end to end | shared |
| 6 | Bigger ones: sender keys, §1.5, doors | shared |
| 7 | M5b-2, after the blocking design | shared |
| 8 | Phones, the gate, the report | Stand-in, all |

Step 5 comes before 6 on purpose: most groups are small, and it uses what M5a has built.

---

## 13. For the owner

Each with a pick. The first is needed before the rest goes on.

| # | Question | Pick and why |
|---|---|---|
| **1** | **Should nobody outside a group be able to see that it exists?** That costs time and battery: in a group of 250 a message takes about 9 s to reach those who are on, 19 s if all phones are slow ones from 2018, and members' phones help to pass it on. The fastest way takes 0.3 s and shows three strangers' computers the list of all members' addresses. | **Yes.** Speed is not worth the list of who belongs together. Small groups take 1 to 3 s either way |
| 2 | **Two kinds of encryption by size?** Up to 24 devices (about 12 people) exactly what 1:1 chats have. Above that one key for each writer, as other messengers do. | **Yes.** The strongest where it's possible. It's more to build and to test |
| 3 | **Should nobody be able to prove to outsiders that somebody was in a group or did something there?** | **Yes,** as in 1:1 chats. It costs some more data for each change in the group |
| 4 | **Should giving the group to a new owner need the passphrase, and the new owner's yes?** | **Yes.** Otherwise a stolen, unlocked phone is enough to give it away |
| 5 | **An admin is removed while they are offline, and meanwhile let people in. Does that count?** | **No, it is undone,** and these people wait as requests that another admin can take with one tap. Otherwise a removed admin can go on for ever |
| 6 | **Somebody leaves by themself. Must they be shut out in the same second?** | **Within an hour.** Somebody who is *removed* is shut out at once. Otherwise joining and leaving again and again keeps all phones busy |
| 7 | **"Delivered" and "read" in big groups?** 250 receipts for each message are 250 times the traffic. | **Only up to 24 devices.** Above that only "sent" |
| 8 | **Does a group's invite link close when an admin is removed?** It then has to be shared anew. (Second half) | **Yes,** as was decided for lost devices |
| 9 | **The numbers:** at most 50 groups for each account, and the targets marked ⚑ in §11 | **As proposed.** Both can be raised once they are measured |
| 10 | **On the same Wi-Fi without internet, members who aren't contacts don't find each other** until Bluetooth comes (M6). Is that all right? | **Yes.** Otherwise everybody on that Wi-Fi could test who belongs to a group |

Not asked yet: a new account of a blocked person in a common group (§9). That belongs to the blocking design.

## 14. For orch

1. §1 is a model with assumed dial times and without loss. Is `hp-sim` with anchors the place, or `hp-netsim`? The first has no internet, the second no 500 devices.
2. §6.3 against the reference's findings, and `Checkpoint` (§6.7), which nobody has tried.
3. `Seen` (§6.6) is the only cure found for an owner who signs two transfers. Is there a smaller one?
4. The mark for group tags in `Register` (§3.3): a relay learns that a tag is a group's, and in return a lively group doesn't push out 1:1 messages.
5. The ack secret of a bundle in §1.5 must be known to the helper and the receiver only, not to all members, or one of them could clear away others' copies. *Proposed:* a random key for each pair, told in their session; the receiver tries those of all members, about 500 short hashes. A helper without a session with the receiver sends without an ack.
