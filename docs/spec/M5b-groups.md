# M5b spec: groups (`hp-group`)

**Status: fourth draft, 2026-12-30, for review. Nothing is approved and no code is written.** Drafted by a Cloud helper from `docs/briefs/M5b-groups.md` (orch), on `main` a9c430e2.

**What is new since the third draft (efb0c25d)**
- A helper that took a part over a link also says when it has served it (§1.5, rule 2), and one anchor alone serves a group (rule 7), both from orch (issue #1, 8202812478).
- The owner leaves questions 2 to 12 to orch and the Stand-in (§13).

**Since the second draft (222cfc98)**
- **The owner decided question 1 on 2026-12-30: groups are hidden, and they should be faster.**
- **Faster (§1.2, §1.5, rule 2):** a device shares the work with those it has a direct link to anyway. *The second draft's times were wrong:* they left out that the receiver's relay holds each bundle, too, and held acks, which aren't held.
- Orch's answers to §14 (issue #1, 8202375192): §7.2 at a revoked device, §6.3 on an admin who has left, §6.6 on the majority.

*Since the first (6018dad6),* from orch's review (8198191634 to 8199920368): no member learns a writer's address (§1.5, rule 7); what the time gives away (§1.6); new and simpler rules for operations at the same moment (§6.3); a limit for first messages (§5.3).

**How to read it.** §1 is point 1 of the brief, how a message reaches a group over the internet. It stands by itself and is decided first. Everything after it is a proposal that rests on §1's pick; §2.3 says what changes if another way is taken.

**What the numbers are.**
- *Measured* are only the parts the project had before: stamps, signatures and setups (M4c A6, A8; M5a §6.3) and DHT lookups (`docs/spikes/dht-punch.md`).
- *Modelled* are the times of §1, orch's numbers in §1.6 and the rules of §6.4, in small Python programs (`docs/reports/group-models/`). **They aren't `hp-sim`, which the brief asks for:** its internet is an oracle without anchors, so it can't tell the ways apart today. Step 1 of §12 changes that.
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
| W5 | §10.1: three rules for operations at the same moment; "a tie goes to the lower hash" | §6.3 | Under the rules of HLD, somebody who has left, was removed or has given the group away can go on acting in it (§6.4) |
| W6 | §10.1: an operation is signed with the device's DSK | With a key made for this group alone (§6.1) | A DSK signature proves to anybody that this account was in this group (brief, point 13) |
| W7 | §10.4: `RotateSecret` has no row; `Leave` changes no key; no operation says that a device was revoked | §4, §6.2 | Somebody who leaves could go on reading, and a stolen device could go on acting |
| W8 | §10.4: a cut-off is a counter for each member | For each device, on a counter that never starts again (§6.5) | A member has up to 8 devices, and chains change every week |
| W9 | §10.5: a newcomer gets the log and the manifests | The state, and manifests only of those who write (§7.1) | 8.4 MB of manifests and prekeys for 250 members |
| W10 | §10.4: `TransferOwner` by the owner alone | Under a key that needs the passphrase, accepted by the new owner, and each app keeps the first one that it got (§6.6) | A thief with an unlocked phone could give the group away. And two transfers by one owner can't be told apart by a hash that the forger chooses |
| W11 | A sender goes to the relay that answers for a tag (M4 §6.1) | In a group only the user's own anchor goes there (§1.5) | Every member knows everybody's tags, could announce itself under them, and would get the address of all who write |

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
| **e** | 140 KB | 8 KB | **one device by its tag.** One that serves two members can tell by the time (§1.6) | ordinary tags |
| **f** | 3.5 MB | 8 KB | the same | the same |

**What the model leaves out:** loss, slow uplinks, a relay's caps, direct links between contacts (they make (e) and (f) faster and cheaper), and links that are already there. It takes a tenth of what a device believes about who is on to be wrong. In (d) a member has links to 4 others on average.

**All of these times are too low, by the same omission:** a relay holds every bundle that it gets for 0.2 to 2 s before it passes it on (M2 §8.3), and with the cure for the addresses (§1.5, rule 7) the user's own anchor does so as well. That is for privacy, and nothing here touches it. (c) then takes about 2.5 s in place of 0.3 (calculated). For (e) and (f) this is the model with both (`speed.py`, 200 runs each). S24 / slow end of 2018, seconds until 95 % of those who are on have the message:

| | 5 members | 30 members | 250 members |
|---|---|---|---|
| The second draft, corrected | 3.6 / 4.6 | 10.0 / 12.7 | 16.0 / 20.2 |
| **Now,** nobody has a contact in the group | 3.2 / 4.1 | 6.3 / 11.6 | 11.6 / 18.6 |
| **Now,** 2 contacts for each member | 2.3 / 2.7 | 3.5 / 5.5 | **6.0 / 9.7** |
| **Now,** 4 contacts for each member | 0.2 / 0.2 | 3.1 / 4.0 | **3.9 / 6.9** |
| **Now,** 7 contacts for each member | 0.2 / 0.2 | 0.5 / 0.5 | 1.8 / 2.5 |

*If 3 in 10 are believed to be on and aren't,* in place of 1 in 10: 250 members with 4 contacts 4.4 / 8.2 s, with 2 contacts 7.6 / 13.8 s, with none 19.3 / 29.5 s. The second draft would take 28.6 / 33.7 s.

- **2 contacts for each member is the least that there is while people are added directly:** whoever is added was a contact of somebody who was in. Half of a group with 4 contacts each has the message after 0.8 s. *With group links (M5b-2) there can be fewer.*
- The stamps are the same, about 1 for each device and message. The busiest device makes up to 41 on the S24 and 23 at the slow end of 2018, where it was 16.
- *Assumed:* 7 in 10 pairs of contacts who are both on have a direct link, the rest sit behind NATs that let none through. How many are asleep on real phones hasn't been measured.
- **1 in 10 devices that take a part and do nothing** (they don't say that they took it): 4.2 / 7.7 s for 250 members with 4 contacts, and nobody is left out.
- **Members who say that they took a part and do nothing,** 250 members with 4 contacts each. How many of those who are on don't get the message this way and have to wait for §5.5, on average (S24 / slow end of 2018):

| | 1 in 20 does that | 1 in 5 does that |
|---|---|---|
| By relays alone | 4.3 / 7.9 % | not run |
| Sharing, without "served" | 1.2 / 1.4 % | 4.7 / 5.8 % |
| **Sharing, with "served"** | **0.1 / 0.2 %** | 0.4 / 1.0 % |
| They say "served" as well | 1.2 / 1.4 % | not run |

  Sharing is safer against them than relays alone, since half of the group has the message over the links before any part is served.

**Tried and left out**
- *Every part given to two helpers at once:* 8.6 in place of 11.6 s without contacts, and next to nothing with them. It doubles everybody's stamps.
- *A shorter hold at the relays:* it would save the most of all that is left, and it's what makes it hard to follow a message through a relay.
- *Several members' tags in one bundle,* one stamp for four: the relay would see which tags belong together.
- *A sign to the helpers while the user is still typing:* it would tell when somebody writes.

### 1.3 The pick: (f) for small groups, (e) for the others

- **Security first.** With (a) to (d) somebody outside can see that a group exists, how large it is, or who is in it. With (e) and (f) every bundle looks like one of a 1:1 chat, to relays, mailboxes, carriers and the DHT. *What is left is the time, §1.6.*
- **(c) is by far the fastest, and the worst:** three strangers would have the list of all members' addresses, for every group and every day. (b) lets one message cost a relay 5.9 MB, which is also a weapon.
- **The price** is one stamp for each device, once in the whole group instead of once in all, and some seconds. In a group of 250 the sender makes about 20 of them, and everybody else one for each message on average; the busiest device made 44 in the median run.
- *For everybody's battery:* a group of 250 with 1 000 messages a day costs each member's device about 1 000 stamps a day: 70 s on the 4 cores of an S24, 5 s with its GPU, 6.4 min at the slow end of 2018. Stamps aren't all of it: each message passed on also wakes the radio. The lookups and dials are the anchor's, over the one link that the device has anyway. *The battery has to be measured on a phone (G17).* A device that is paused by HLD §7.4 (battery below 20 %, battery saver) passes nothing on.
- **The limit between the two is `GROUP_PAIRWISE_MAX` = 24 devices.** There (f) takes the sender at most 23 stamps, 1.6 s on the S24 and 8.9 s at the slow end of 2018. *Orch: yes.*

### 1.4 On a mesh without internet

HLD §10.2's one bundle is right there, above all over Bluetooth. A shared tag for radio links alone could come with M6, when airtime can be measured; the envelope of §5.2 fits under one as it is. **M5b has none.** What that costs until then: members who aren't contacts don't find each other on a LAN without internet. A message still goes from contact to contact.

### 1.5 The rules of (e)

1. **Contacts first.** A device gives a new message at once to every member device it has a direct, bound link to, as `Flow` frames, without a stamp and without a relay. Whoever gets one does the same, once.
2. **Parts.** Every device has a place on a ring of 65 536: the first 2 bytes of `BLAKE3(message ‖ device_id)`. An arc of the ring says whom its receiver is to serve. The sender starts with the whole ring.
   - **Shared over the links first.** Whoever has an arc whose stamps would take more than 0.3 s cuts it into equal arcs, one for itself and one for each linked member device, and gives these out as `Flow` frames. Whoever gets one does the same. *That is where the time goes down:* it takes 0.05 to 0.2 s in place of some 3 s by way of two relays, and a device with a link is certainly on.
   - It leaves out those that it is linked to, since they have the message already.
   - A linked device answers that it took the arc. If it doesn't within 1 s, the arc is shared out again without it. A paused device (HLD §7.4) says no.
   - **And it says "served", with the number of acks,** when it's through and has heard the same from those that it shared with. If that doesn't come within `GROUP_SERVED_WAIT` (15 s), the giver shares the arc out again among the others. *It can lie about the number.* Then §5.5 finds what is missing.
   - **What is left goes by way of relays:** the arc is cut into `GROUP_PARTS` arcs, each with the same number of the devices that are believed to be on, and each goes to one of them, which does the same. `GROUP_PARTS` is 24 for a device that makes a stamp in less than 0.1 s, else 8. With that many devices or fewer left, each gets its own copy with an empty arc.
   - An arc and not a list, so two devices whose view of the members differs still leave nobody out that either of them knows.
   - *Believed to be on:* it acknowledged something in the last hour.
3. **Those who seem to be off** come in a second round, after everybody else, with their mailboxes' tags in the slots (§3.3).
4. **The ack** is the ordinary one (M1b §6.7), made with a random key for each pair of devices that is told in their session. So no third member can clear away others' copies. A helper without a session with the receiver sends without an ack. A paused device doesn't ack a bundle with an arc until it has served it. If nothing comes in `GROUP_HAND_WAIT` (4.5 s), the arc goes to another device in it.
5. **An arc is good for 60 s** after the message's `sent_ms`. Whoever gets it later, from a mailbox say, serves nobody.
6. **What is still missing** (a helper went off, or a changed app took an arc and did nothing): §5.5. Whom a helper serves is drawn anew by each message's hash. So a bad member, also one with a link to the writer, can hold up a part of one message, never the same people again and again.
7. **A device never goes anywhere itself for a group,** and never to a member who isn't a contact.
   - *Why:* every member can work out everybody's inbox tags. So Mallory could announce herself under all of them, and each writer and helper would come to her with its address. An operation or a manifest with her relay in it would bring all devices of the group (orch, 8198191634, point 1).
   - **It hands each bundle to its own anchor, and that one looks for the tag and goes there.** The same for all that it fetches: operations, manifests, `ObjectRef`s. That is train 5's common piece for 1:1 chats, *"take it there"* (8199698247, 8199861527), and groups wait for it. A relay that has shown a valid `RelayHello` counts against none of its limits, or a chat would stop.
   - The anchor hands a bundle to all of the receiver's relays that answer, 2 or 3, and not only to the first. So somebody who takes it and says nothing stops nobody, and the relay with the shortest hold decides the time.
   - **Without an anchor just now it waits for one.** It doesn't go itself, however long that takes.
   - **One anchor for each group.** The device picks one of its 2 or 3 anchors for it and changes only when that one goes. Otherwise all of them would get the list of the group's tags.
   - It collects from its own anchors and mailboxes alone (M4 §6.1, `claude/review-collect`). No presence, knock or punch. A test lists every place that opens a link.
   - *Price:* some seconds (§1.2), and the user's own anchor sees that this client sends to up to about 40 tags at one moment, and to which. *With arcs of 8 it was 8 to 23 for each message;* over a few dozen messages an anchor sees all tags of the group either way.
   - **Whoever watches a member's line,** its internet provider say, sees that several direct links carry something at the same moment. It sees these links in 1:1 chats as well, and now also that they belong together. The first draft's rule 1 had that already and didn't say so.
   - **A member that is given an arc** sees by its size about how many member devices the giver is linked to. They are in one group and it's a number, so it stands (orch).

### 1.6 What the time gives away

The tags differ, but the bundles of one message come within seconds of each other. **A relay or mailbox that serves two members of a group can notice that they belong together,** by watching for a while. Orch's numbers, from a model with both reached within 15 s:

| Messages a day in the group | Pairs of one group that stand out from strangers |
|---|---|
| 5 | 99 % after one day |
| 20 and more | all after one day |

- With 2 000 relays and 250 members, 46 % of a member's places at relays have another device of the group beside them. With fewer relays it's more.
- *It stays better than (a) to (d):* the DHT shows nothing, no single party has the list, and it takes watching instead of one look.
- **Hiding the time is the mixnet's work (M8).** Holding each bundle back by minutes would do it now, and nobody wants to chat like that. This draft leaves it as a stated limit, and question 1 to the owner says it.

---

## 2. Scope

### 2.1 Two halves, as in the brief

- **M5b-1:** create, add, write, leave, remove, roles, mute, read-only, transfer, key changes; several devices; mailboxes; restore.
- **M5b-2:** group links (§9), after the blocking design is decided.

### 2.2 Out of scope

Group calls, any UI, old messages for newcomers, more than 250 members, a shared tag for radio (§1.4), media (M7).

### 2.3 If another way of §1 is taken

With a shared tag (a to d), rule 7 of §1.5 is needed all the same. §3 becomes HLD §10.2's one key, §5.1 falls away, and §8's table gets a line for each party that then sees the group. §4 to §7 hold as they are.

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
- Anchors hold group bundles as others, within the client's 256 KB, and **one tag gets at most a quarter of these.** So a lively group fills only its own share, and no relay is told which tags are a group's (orch, 8198191634).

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
- **A notice could be one:** a member with a changed app who links new devices again and again makes 498 devices do 20 stamps each time (orch's question). So a device answers at most 2 notices of one account in a day, and `GROUP_SETUPS_DAY` (30) in all groups together: at most 600 stamps, 42 s on the S24 and 3.9 min at the slow end of 2018. Whoever is over that waits for the writer, who then pays by step 4.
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
- **How it travels:** one bundle with the hash and an object key, over the way of §1, for one stamp. The operation itself is fetched by the user's own anchor (§1.5, rule 7), as one piece (two with long cut-offs), from its author's anchors (as M5a §6.3), without a stamp, or from any member who has it. Whoever has a direct link gets it there.
- **The hash** covers everything but the key and the signature, and the signature covers the hash. So a newcomer can check the whole graph without them (§7.1).

### 6.2 New operations beside HLD §10.4

| Operation | Who | What for |
|---|---|---|
| `Devices { manifest_version, manifest hash, ObjectRef, removed }` | every account, for itself | a device was linked, revoked or restored. The manifest carries the account key's signature |
| `RotateSecret { hash }` | owner, admins; the account in the case of §4; anybody after 24 h | §4 |
| `Accept` | the new owner | §6.6 |
| `SetTimer` | owner, admins | §5.4 |

`Remove`, `Mute` and `SetPolicy` carry cut-offs (§6.5). An `Add` may name up to 16 accounts.

### 6.3 Which operations count (point 8)

*New in this draft.* It takes orch's text (`docs/reports/M5b-levels.md` §3 on `orch/ref-sessions` 9223857) and changes it where §6.4 shows that it failed. The idea is kept: levels, one settled after the other.

**Words used**
- An operation *has seen* another one if that one is among its parents, or their parents, and so on. Two operations are *beside* each other if neither has seen the other.
- An operation *about* X: `Add(X)`, `Remove(X)`, `Mute(X)`, `Unmute(X)`, `SetRole(X, …)`, and X's own `Leave`.
- An *act against* X: `Remove(X)`, `Mute(X)`, `SetRole(X, member)`. A *promotion* of X: `SetRole(X, admin)`. An operation *gives* if it's an `Add` or a promotion.
- The *last* ones of some operations: those that none of the others has seen.

An operation waits until all its parents are here, its signature holds and its key is the author's.

**1. Reigns.** The first reign starts with `Create`, and its owner is the author of that.
- A reign ends with an `Accept` whose offer (`TransferOwner`) is by the reign's owner, has seen the reign's start, and names the author of the `Accept`, which has seen the offer. **Of all these the app takes the first one that it got.** The next reign starts there, and its owner is that author. An `Accept` of the same offer from another device of that author is the same start.
- All other offers and `Accept`s have no effect.
- The *reign of an operation* is the last one whose start it has seen. For an `Accept` that is a start, it's the one that it starts.

**2. These always stand:** `Create`, `Devices`, `Leave`, `TransferOwner`, `Accept`. A `Leave` written by the owner of its reign has no effect.

**3. The level of any other operation** is 1 if its author is the owner of its reign. Otherwise rule 6 says what the author was, from the standing operations that it has seen, in its reign: an admin 2, a member 3. Anybody else has no right to it.

**4. An operation stands** if its author had the right to it and nothing in rule 5 makes it void.
- Nobody has a right to an operation about themself, other than `Leave`.
- *Level 1:* everything.
- *Level 2:* `Add`, `SetPolicy`, `SetProfile`, `SetTimer`. And a promotion, `Remove`, `Mute` and `Unmute`, if the target was neither owner nor admin by what the operation has seen. Whether the target was in the group isn't asked.
- *Level 3:* `Add`, if by what it has seen members may add.

**5. It is void if**
- **(a)** a `Devices` of its author's account revokes its device and hasn't seen it, unless it's settled;
- **(b)** at level 2 or 3, it gives and a `Leave` of its author is beside it, unless it's settled;
- **(c)** at level 1, its reign has ended and the offer that ended it hasn't seen it;
- **(d)** at level 2 or 3, an act against its author stands beside it, comes from a level above (1 is above 2, 2 above 3), and counts;
- **(e)** at level 3, a `SetPolicy` that closes adding for members stands beside it.

*Settled* against that `Devices` or `Leave` is an operation if somebody above has drawn a line after it: something has seen the operation and not the `Devices` or `Leave`. At level 1 that is the offer that ended its reign. At levels 2 and 3 it's an act against its author that stands, comes from a level above, and counts.

*An act counts* if it's of level 1. One of level 2 against X counts unless one of these is beside it:
- a standing operation of level 1 about X;
- a standing promotion of X, except one of level 2 that itself has a standing operation of level 1 about X beside it;
- a reign that X began or gave away: its offer hasn't seen the act, and the act hasn't seen its start.

**6. A person X,** from a set of standing operations and a reign:
- **(a)** The reign's owner is in, the owner, and not muted. That's all.
- **(b)** *Start.* If X was the owner of an earlier reign: in and an admin, and only operations that have seen the end of X's last reign go into (c). Otherwise: out.
- **(c)** Take the operations about X, without a `Leave` that X wrote as the owner. Drop those of level 2 that have one of level 1 beside them. *Then* drop each `Remove` and `Mute` of level 2 that has a remaining promotion beside it. The rest is used below. A `Leave` has no level and is never dropped here.
- **(d)** *In or out:* the last ones of `Add`, promotion, `Remove` and `Leave`. Out if a `Remove` or `Leave` is among them, else in. If there are none: as the start.
- **(e)** *Admin:* of the `SetRole`s that have seen every remaining `Remove` and `Leave`, the last ones. An admin if all of them are promotions. If there are none: as the start if no `Remove` or `Leave` remains, else a member.
- **(f)** *Muted:* of the `Mute`s and `Unmute`s that no remaining `Remove` or `Leave` has seen, the last ones. Muted if a `Mute` is among them.
- **(g)** *Full:* if more than `GROUP_MAX_MEMBERS` are in, the owner and all admins stay, then members by the smallest (depth, hash) of the remaining `Add`s and promotions of each. The others are out for every rule, and wait as join requests.

**7. Settings.** Each field for itself, from the last operations that name it: for who may write and who may add, the stricter value if any of them has it; the shortest timer; name, picture and description from the one with the largest (depth, hash).

**8. The state** is rules 6 and 7 for all standing operations and the last reign.

**The order of work:** the reigns; then levels 1, 2 and 3, and within each those first that others have seen. Nothing in a level needs a later one: at level 1 nobody's role is asked, and a member's `Add` makes nobody an admin.

**What a device has to keep beside the log** is one thing: for each reign, which `Accept` came first. It goes with the state to a linked device, to a newcomer and from a door. Everything else follows from the set of operations.

**What it costs honest people**
- If the owner removes an admin while the two can't reach each other, what that admin did meanwhile is undone, for two weeks if need be. *People who were let in that way aren't thrown out in silence:* they show as join requests, and any admin takes them again with one tap.
- What an owner did after making an offer is void once it's accepted. So the new owner's app writes again what it had seen of that.
- **A `Leave` can't be taken back.** Whoever steals an unlocked phone can leave its groups, and somebody has to add the account again. The owner can't be made to leave.
- **Two devices of one owner that promote and remove the same person at once:** out, and after a new `Add` a member and no admin.

### 6.4 Tried

*In a small model (`docs/reports/group-models/reigns.py`), not in `hp-group`.* The histories that broke the first draft are orch's (issue #1, 8198191634 and 8198660490).

**What fails under orch's text of 9223857.** The shortest histories, run in the reference's own model, reading `decided_out`:

| # | What happens | Orch's text | §6.3 |
|---|---|---|---|
| H1 | One device of the owner removes admin A. Beside it the other gives the group to D, whom A had added; D accepts | **two outcomes,** each agreeing with itself | D is the owner |
| H2 | O gives the group to D, D gives it back | **no end:** following the transfers goes round for ever. And by 3(d) O could never act as the owner again | O is the owner and acts |
| H3 | O offers it to D, then to E, who accepts. Much later D accepts the old offer | D takes the group from E, also after E has removed D | E stays |
| H4 | O gave it to D, who removed and cut O. O revokes the phone that made the offer, dated back | **O is the owner again** | D stays |
| H4b | O to D to E. D leaves, dated back to before the `Accept` | **O is the owner again,** E a member | E stays |
| H5 | The new owner demotes the old one, or removes them and somebody adds them again | an admin for ever | a member |
| H6 | An admin removed V and added Y, and is then removed and cut. They revoke a device of theirs, or leave, dated back | by the revocation V is back in and Y out, by the `Leave` Y is out | nothing changes |
| H7 | Somebody who is muted becomes the owner | a muted owner | not muted |
| H8 | X is muted; A removes X while the owner promotes X | text and model differ: "in S" would unmute X, the model doesn't | X is a muted admin |
| H9 | D was removed once, while adding Z. Years later D becomes the owner | text and model differ on whether Z is in | Z stays out |
| H10 | The owner's two devices promote and remove X and Y; two members add them again; X and Y remove these two members | **two outcomes** | one: X and Y are members and can't remove anybody |

**`Cut` isn't needed any more.** An owner's `Remove` of somebody who is out already does the same: it stands beside everything of theirs that it hasn't seen, and by 5(d) that is void.

**The rules in the model**
- 32 cases, among them H1 to H10 and the attacks on the first draft: all as they should be.
- 12 000 random histories (5 accounts with 2 devices, 9 operations after the start, parents from anywhere in the log). In the 11 049 that were small enough, *every* set of standing operations was tried: **exactly one agrees with itself, and it's the one that the order of work finds.** Always one owner, who is in. Nothing void changes anything.
- *26 264 times* an owner of before made an offer, had it accepted and revoked a device, all dated back: never the owner again.
- *29 314 times* somebody whom the owner had removed wrote up to three operations, dated back, alone or by way of a helper, a `Leave` and `Devices` among them: nothing changed.
- **Beside the reference's model:** 4 500 histories without transfers and revocations. The two differ in about 1 of 60. With three changes taken back (rule 6(e) "have seen every", 5's *settled*, and a promotion that has itself lost), 4 498 are the same. In the other two an admin's role hangs on a member's `Add`, which is what 6(e) cures as well.

**What still works for somebody with a changed app**
- **An admin who has *left*, and wasn't removed,** can go on removing and muting members with old parents, and can take back what they did. It ends when the owner removes them. *So the owner's app writes that `Remove` by itself* when it sees an admin's `Leave`, and shows what came late. The log shows it as "*A* has left" and not as "*O* has removed *A*", since the owner tapped nothing (orch, 8202375192).
- An admin can add and remove as many as they like until the owner acts.
- **An open offer can be accepted at any time,** by its target alone, also after the owner has removed them. To withdraw it the owner offers the group to themself and accepts, which ends the reign. The owner's app does so before it removes somebody who has an open offer. *The random search left this case out; withdrawing is one of the 32 cases.*
- **Two offers of one reign that are both accepted:** apps that got different ones first stay apart for good (§6.6).

*Not in the model:* signatures, manifests as such, `RotateSecret`, group links, cut-offs. The limit of 250 has one case and no random search.

### 6.5 Cut-offs (point 9)

`seq` is a counter for each device and group. It goes on over new chains, and is stored before a message leaves.

- `Mute`, `Remove` and `SetPolicy{send: admins only}` list the highest `seq` seen from each device concerned: 16 B each, 8 KB for 498.
- **A device that isn't on the list has 0,** so one that is linked after a mute is muted, too.
- A late message at or below its cut-off is shown. One above it is taken away again where it was shown before, and its writer's app says so.

### 6.6 The owner

- `TransferOwner` is signed with an owner's key of this group. It is kept in the account slot, so it takes the passphrase, as revoking a device does. So a thief with an unlocked phone can't make an offer. It has no effect before the new owner's `Accept`.
- **Two offers in one reign,** by an owner of before with a changed app, or by an honest one who taps on two devices: each app takes the `Accept` that it got first, and keeps to it. No rule on the operations alone can tell which was first (orch, 8199563602). The other choice, a fixed rule such as the lower hash, has everybody agree but lets an owner of before try hashes until they win. *That's question 12 in §13.*
  - If two apps took different ones, their `state_tag`s differ. The app then says: *"This group has two owners. Members see different ones."* A new group is the way out.
  - **A device that was off and gets both at once** has no first one of its own. It asks its other devices, then takes what most of the members say that were in before both offers (each says it with its heads, §5.5). Only those count, or an owner of before could make up members. With a tie the app asks its user, with both names. *Not tried.*

### 6.7 No checkpoints in M5b-1

*Orch, 8198191634, point 6.* 256 operations are 1.4 MB, and only open links make a log grow much, which come in M5b-2. The first draft's `Checkpoint` could let removed people in again, so M5b-2 needs another one: it may never undo a `Remove`, `Mute`, `Leave` or `Devices`, and takes the owner's key.

---

## 7. Members and devices come and go

### 7.1 Joining (point 5)

`Add` by somebody who may, for one of their contacts. The setting "who can add me" stays as HLD §10.5 has it.

- **The welcome** is the state: for each account its id, role, manifest version and hash, its devices with the hashes of their keys, and an `ObjectRef` with anchors. About 385 B each, **96 KB for 250 members in place of 8.4 MB.** Over a direct link, else as chunks (270 stamps).
- **And the log without its keys and signatures,** since the newcomer has to judge operations that come late: about 200 B each, 100 KB for 500. With it goes which `Accept` came first in each reign. Keys and signatures (5.4 KB each) follow in the background, by way of the own anchor.
- **Manifests** (33.5 KB with prekeys for two devices) come from their owner's anchors, and only of those the newcomer gets a session with.
- **What a lying adder can do:** show a false state, until the signatures are here. The newcomer also checks it against the `state_tag` in every message of others. A difference is shown.
- Every account sends its `ObjectRef` anew once a week, when its prekeys change.

### 7.2 What happens when

| What | What the group does | Limit |
|---|---|---|
| **A device is linked** | `Devices`. The old device hands over the state, all chains as they stand, and with the history the group's messages. So it reads at once | — |
| **A device is revoked** | the manifest goes to the contacts first (M5a §3.2), then `Devices` and `RotateSecret` for each group. **The device first brings its log up to date, for at most 1 min,** or what the lost phone did as an admin before is undone with the rest. Every writer makes a new chain. *If the thief's deeds were settled before the revocation* (§6.3, rule 5), the owner's app shows what this device did since a day that the owner picks, and takes it back with one tap | the thief reads until each writer knows of it. With 20 groups of 250: about 10 000 stamps, 12 min on the S24's CPU, 64 min at the slow end of 2018; the smaller groups go first |
| **A thief leaves the group** with an unlocked phone | the account is out, and somebody adds it again (§6.3) | the owner can't be made to leave |
| **A device leaves by itself** (M5a §3.4) | a device that stays does the same for it | — |
| **Restored from the 24 words** | the backup has each group's id, secret, door key and name, 170 B. The new device makes `Devices` and brings it to a contact who is a member, or to a door | no old messages, as in 1:1 chats. If the group's door key changed twice since the last backup and no contact is a member, somebody has to add the account again. In a full backup 50 groups take the place of about 20 contacts |
| **Whoever has the 24 words** | the same: joins as a new device, reads from then on | every member sees "X has a new device", and X's other devices raise the alert of M5a §3.6 |
| **A member is away** for up to 30 days | mailboxes | — |
| **For longer** | contacts in the group or a door bring state and secret. What was written meanwhile comes from other members if it is less than 30 days old and the group has more than 24 devices | older messages are lost, and the app says that there is a gap |
| **The owner's account is lost** | HLD §10.4: the admins go on | no new owner |

---

## 8. Who learns what

| Part | A member | A removed member | A relay, a carrier, the DHT | The user's mailbox |
|---|---|---|---|---|
| **That there is a group** | yes | knew it | nothing by the tags. **By the time:** one that serves two members can notice it (§1.6). The user's own anchor sees that up to about 40 bundles leave at one moment, and to which tags. The provider of a member's line sees direct links between contacts that carry something together (§1.5) | that its owner is in a group with strangers, and how much comes. If it serves two members, by the time that they share one |
| **Who is in it** | every account id, name, role, the number and ids of the devices | as of the removal. Later ones only if a member tells | no | no |
| **What is written** | all from its joining on | all until each writer knows of the removal | no | no |
| **The user's address (IP)** | no, unless they are contacts (§1.5, rule 7) | no | the user's own anchors, as today | as today |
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
- **Main database, migration 9:** groups, operations, members and their devices, own and others' chains (sealed), who has which chain, secrets and door keys (sealed), kept envelopes, cut-offs, the first `Accept` of each reign. `conversation.kind = 2`; reading, the graph, edits and reactions use the tables of 1:1 chats.
- **Wire:** envelope `0x17`, cover kind 6, `dtype 0x06`, content types for the notice, `SenderKey`, asking for a key, for a secret or for messages, heads, the welcome, the mailbox's group key; new records for a device link; one backup section (10). Each with a version byte, golden vectors, a fuzz target and the Python reference. *The exact layouts come after §1 is decided, since it changes several of them.*
- **New constants, none in HLD §17 but the first two, if the owner wants them there:** `GROUPS_MAX` 50, `GROUP_PAIRWISE_MAX` 24 (back at 16), `GROUP_PARTS` 24 or 8, `GROUP_HAND_WAIT` 4.5 s, `GROUP_SHARE_WAIT` 1 s, `GROUP_SERVED_WAIT` 15 s, `GROUP_SETUP_WAIT` 10 min, `GROUP_SETUPS_DAY` 30, `GROUP_RATE` 60 in 10 min and 1 000 a day, `GROUP_KEEP` 30 days and 16 MiB, `GROUP_DOORS` 3 and 90 days, `ANCHOR_CLIENT_TAGS_MAX` 128 (was 64).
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
| G1 | 5, 30 and 250 members in `hp-sim` with anchors, a third on, by way of the own anchor, both holds in it, 2 and 4 contacts for each member | with 4 contacts and 1 in 10 wrongly believed to be on: in the median run 95 % of those who are on have a message within 1 / 4 / 5 s ⚑ at the S24's rates and 1 / 5 / 8 s ⚑ at the slow end of 2018. With 2 contacts: 3 / 5 / 8 s ⚑ and 4 / 7 / 12 s ⚑ |
| G2 | The same; a tap at every relay, mailbox and DHT node | by the tags none can tie two to one group, and no tag has more announcers than an ordinary one. *By the time:* the report says how many pairs stand out after a day, with 5, 20 and 200 messages (§1.6) |
| G3 | A fifth of the members take arcs and serve nobody. One contact of the writer takes every arc and serves nobody, 250 members | nobody lacks a message for more than 6 h ⚑ after coming on. In the second case 95 % have it within 30 s ⚑ |
| G4 | A day with 249 strangers, one of whom announces a relay of theirs under everybody's tags, and writes operations and manifests that name it: no address of the user's reaches one of them; a list of every place that opens a link | none |
| G5 | One member writes 10 000 messages in an hour | the 1:1 messages in the others' mailboxes are all there |
| **The log** | | |
| G6 | 250 members, partitions, random operations | the same state on every device |
| G7 | H1 to H10 of §6.4, the attacks on the first draft, and random histories | as §6.3 says, the same in Rust and in the reference, each built from the text alone |
| G8 | HLD §10.4's table, each row for each role and with a second device | as in the table |
| G9 | 5 000 operations with 500 branches | 1 s ⚑ on the S24, 5 s ⚑ at the slow end of 2018 |
| G10 | An owner of before, and somebody whom the owner removed, write all kinds of operations, dated back | nothing changes |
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
| — | *Before step 5:* "take it there" (§1.5, rule 7), for 1:1 chats in train 5 | the lead of the Cloud helpers |
| 3 | The exact layouts; the owner approves the spec | a Cloud helper, owner |
| 4 | `hp-group`: the log, against the reference | a Cloud helper, orch's implementor |
| 5 | Groups up to 24 devices, end to end | shared |
| 6 | Bigger ones: sender keys, §1.5, doors | shared |
| 7 | M5b-2, after the blocking design | shared |
| 8 | Phones, the gate, the report | Stand-in, all |

Step 5 comes before 6 on purpose: most groups are small, and it uses what M5a has built.

---

## 13. For the owner

**The first is decided by the owner, who leaves 2 to 12 to orch and the Stand-in (2026-12-30).** Each has a pick. Where the two agree, it counts as decided. Where they don't, it goes back to the owner. 11 and 12 are orch's, with orch's picks.

| # | Question | Pick and why |
|---|---|---|
| **1** | **Should groups be hidden from outsiders, though that is slower?** | **Decided by the owner, 2026-12-30: hidden, and as fast as that allows.** §1.2 has what was found. What stays visible is in §1.6 and §8 |
| 2 | **Two kinds of encryption by size?** Up to 24 devices (about 12 people) exactly what 1:1 chats have. Above that one key for each writer, as other messengers do. | **Yes.** The strongest where it's possible. It's more to build and to test |
| 3 | **Should nobody be able to prove to outsiders that somebody was in a group or did something there?** | **Yes,** as in 1:1 chats. It costs some more data for each change in the group |
| 4 | **Should giving the group to a new owner need the passphrase, and the new owner's yes?** | **Yes.** Otherwise a stolen, unlocked phone is enough to give it away |
| 5 | **An admin is removed while they are offline, and meanwhile let people in. Does that count?** | **No, it is undone,** and these people wait as requests that another admin can take with one tap. Otherwise a removed admin can go on for ever |
| 6 | **Somebody leaves by themself. Must they be shut out in the same second?** | **Within an hour.** Somebody who is *removed* is shut out at once. Otherwise joining and leaving again and again keeps all phones busy |
| 7 | **"Delivered" and "read" in big groups?** 250 receipts for each message are 250 times the traffic. | **Only up to 24 devices.** Above that only "sent" |
| 8 | **Does a group's invite link close when an admin is removed?** It then has to be shared anew. (Second half) | **Yes,** as was decided for lost devices |
| 9 | **The numbers:** at most 50 groups for each account, and the targets marked ⚑ in §11 | **As proposed.** Both can be raised once they are measured |
| 10 | **On the same Wi-Fi without internet, members who aren't contacts don't find each other** until Bluetooth comes (M6). Is that all right? | **Yes.** Otherwise everybody on that Wi-Fi could test who belongs to a group |
| **11** | **The owner has removed somebody. May an admin who knows that add them again?** | **Yes,** as in other messengers. The owner sees who did it, and can remove both |
| **12** | **Two transfers at the same moment,** by a cheating owner of before, or by an honest one on two devices. Either each app keeps the one that it got first: nobody can take a group back later, but if apps got different ones first, the group stays split, and the app says so. Or a fixed rule decides: all agree always, but an owner of before can take the group back at any time. | **Each app keeps the first.** A split is rare and is seen; a group that is taken back isn't |

Not asked yet: a new account of a blocked person in a common group (§9). That belongs to the blocking design.

## 14. For orch

*Answered:* 8198191634 (where the anchors go, no mark in `Register`, a key for each pair) and 8202375192 (*settled*, the final `Leave`, the majority, the limits of §5.3). The reference builds §6.3 from the text alone now.

*Answered in 8202812478:* sharing over links is good, with "served" and the word on an arc's size (both in §1.5); 24 parts, with one anchor for each group; both holds stay, and are looked at again with the mixnet (M8).

Open: questions 2 to 12 of §13, for you and the Stand-in.
