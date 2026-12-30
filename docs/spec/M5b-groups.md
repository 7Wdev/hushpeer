# M5b spec: groups (`hp-group`)

**Status: tenth draft, 2026-12-30. Approved by both: orch (8205259894, the ninth in 8219585102) and the Stand-in (8219597625, the ninth, with two sentences that are in §9 now).** So rounds 2 and later may begin, in the order of §12. It goes to `main` piece by piece, each reviewed, once train 5 has landed (8219626856). *Still open:* the reference's word on three sentences of the key rule (layouts §4.3); until then the last part of piece 2 waits. Drafted by a Cloud helper from `docs/briefs/M5b-groups.md` (orch), on `main` a9c430e2.

**What is new since the ninth draft (5c7961f)**
- **The targets for 250 members are drawn anew** (§1.2, G1), since the old ones came from a mistake in the measure: the writer was always the member with the most contacts. The old ones stay as what we want to reach.
- **Two caps** on what a device does for others, with numbers that cost honest groups nothing, and what they need beside them (§1.5, rule 2). A second look after 1 s (rule 7).
- **How members could know each other's anchors,** which would make groups faster and hide them from the DHT: a sketch with its price, nothing to build (§1.7).
- **The key rule closed a circle in one place,** found and cured by the helper on the log: a level needed a later one, and the same operations fitted two states (§6.3, layouts §4.3).
- **Links:** an operation is dated after all that it has seen (§9.2), and whoever V knows already needs no way (§9.3).
- **Who builds what,** and who is in `engine.rs` (§12.1).

**Since the eighth draft (92972568)**
- **An operation's hash holds the key that signed it** (layouts §4.1, §6.4 H11). Before, any member could have sent a worthless copy of an operation ahead of the real one, which then counted as here already (orch, 8217531303). The same thought for messages: a forged envelope uses no key up (layouts §2.2).
- **Whose key counts (layouts §4.3)** has the reference's six sentences, all of which fit our model, and two of ours. The model was run with a stolen phone, too, and that got through in two ways: by dating an act back to before the phone was linked that revokes it, and to before the account's first `Devices`. §6.3 rules 1 and 5(a), (b) and (f) say now by what each key is judged, and `SetRole` to member can list keys.
- **Passing on (§1.5)** has what pieces S and 3 found and orch picked (8217466793): what happens when few are believed on, "served" for each part, a cap on what one device does for others, 5 min for an arc, a third answer to an arc.
- **Three statements were wrong,** measured by piece S (`docs/reports/M5b-sim.md` on `claude/m5b-sim`). An announce costs some 60 to 71 KB and not 12 (§3.2). The DHT does show something: whoever runs 1 in 100 of its nodes can tell that there is a group (§1.6). And a quiet group is slower than §1.2 says.
- The heads are answered by both sides (§5.5), and anchors keep room for midnight (§3.2).

**Since the seventh draft (6be4e738)**
- **Whoever makes somebody an admin or the owner lists that person's keys** (layouts §4.3; §6.2, §6.3 rules 1, 5 and 6). Before, whoever had once added them could act in their name at everybody who had no session with them (orch and the reference, 8205223848 to 8205264498). One sentence of the cure is changed, since a model found a way for an owner of before to act as today's.
- **Rule 1 says in which order a reign's starts are pruned:** from the last to the first. The models had it the other way round and went wrong after four changes of hands (found while building piece 2). The rule itself was right.
- **Counters (§6.5):** a list also in `Leave`, in `SetRole` to member and in a `SetPolicy` that opens the group again, and who ends a `Mute` with an end. From pieces 1 and 2, like the smaller ones in 6(g) and 7 and 16 spots in the layouts.
- Orch's three small ones: §4 (any member after 24 h), §5.3 (30 setups a day), §12 (G4 with piece 7). And §7.2 on an admin or owner who comes back from the 24 words.

**Since the sixth draft (6817a4c4)**
- §6.3 has the last two sentences that orch and the reference asked for (8205002938). *They have nothing more against it:* one state in each of 118 046 random histories, and the same as `reigns.py`.
- Lookups that find nothing are in the times (§1.2), and the anchor looks again (§1.5, rule 7).
- **Orch's review of the layouts (8205053248) is in:** four breaks, the worst in how a key's owner is known. An admin could have taken the owner's voice away with one operation. The rule is orch's now, and tried in a model (layouts §4.3).

**Since the fifth draft (a7652e31)**
- **The exact layouts are written:** `docs/spec/M5b-layouts.md`. They are approved together with this document.
- An open offer can't split an honest group any more (§6.6), from orch (8204710261, point 2).
- **Whose key an operation has** can be told without a session with everybody (§6.1). The layouts showed that this was missing.
- **How it's built,** by several helpers beside each other (§12).

**Since the fourth draft (5d0b3541)**
- **Questions 2 to 12 are decided:** yes to all, by orch (8203037904) and the Stand-in (8203159537). Their remarks are worked in (§13).
- **§6.3 is sharper and closes the reference's five gaps** (orch, 8203560839; `docs/reports/M5b-draft2-log-rules.md` on `orch/ref-sessions`). Two of the cures differ from the ones proposed, and §6.4 says why.
- **Group links use the keys of the blocking design** (§9), and a member can write to another one alone (§9.3).
- **What relays can carry** (§3.2): the interest filter isn't the limit, being found is. So 50 groups for each account aren't fixed yet.

**Since the third draft (efb0c25d)**
- A helper that took a part over a link also says when it has served it (§1.5, rule 2), and one anchor alone serves a group (rule 7), both from orch (issue #1, 8202812478).

**Since the second draft (222cfc98)**
- **The owner decided question 1 on 2026-12-30: groups are hidden, and they should be faster.**
- **Faster (§1.2, §1.5, rule 2):** a device shares the work with those it has a direct link to anyway. *The second draft's times were wrong:* they left out that the receiver's relay holds each bundle, too, and held acks, which aren't held.
- Orch's answers to §14 (issue #1, 8202375192): §7.2 at a revoked device, §6.3 on an admin who has left, §6.6 on the majority.

*Since the first (6018dad6),* from orch's review (8198191634 to 8199920368): no member learns a writer's address (§1.5, rule 7); what the time gives away (§1.6); new and simpler rules for operations at the same moment (§6.3); a limit for first messages (§5.3).

**How to read it.** §1 is point 1 of the brief, how a message reaches a group over the internet. It stands by itself and is decided first. Everything after it is a proposal that rests on §1's pick; §2.3 says what changes if another way is taken.

**What the numbers are.**
- *Measured* are only the parts the project had before: stamps, signatures and setups (M4c A6, A8; M5a §6.3) and DHT lookups (`docs/spikes/dht-punch.md`).
- *Modelled* are the times of §1, orch's numbers in §1.6 and the rules of §6.4, in small Python programs (`docs/reports/group-models/`). **They aren't `hp-sim`, which the brief asks for:** its internet is an oracle without anchors, so it can't tell the ways apart today. Piece S of §12 changes that.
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
| W12 | §6.5: a read receipt "in groups, shown as a count with a per-member list" | Only up to 24 devices. Above that the app says once: "In large groups you only see that it was sent." | 250 receipts for each message are 250 times the traffic (question 7) |
| W13 | §10.5: a group link is one secret for all; its prekeys are "rotated" when an admin goes | Each copy is a key of its own, and the whole link closes when an admin goes (§9) | A removed person comes back by the same copy, and an admin who has gone knows the seed |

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

| 250 members | Sends the sender | Sends or gets the busiest relay *(piece S: 3.4 MB in (e), it's the writer's anchor or a helper's, and most of it is dialling)* | One relay sees at most | What the DHT shows |
|---|---|---|---|---|
| **a** | **6.5 MB for each message** | 10 KB | 3 devices of the group (15 with 50 relays) | a tag that about 900 relays announce: that there is a group, and its size |
| **b** | 7 KB | **5.9 MB for each message** | the same, and one relay has the list of all others | the same |
| **c** | 3 KB | 168 KB | **all 500 devices with their addresses,** at each of the 3 relays | an ordinary tag |
| **d** | 5 KB | 3 KB | as (a) | as (a) |
| **e** | 140 KB | 8 KB | **one device by its tag.** One that serves two members can tell by the time (§1.6) | ordinary tags. Who runs many of its nodes can tie them together by the time (§1.6) |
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
- **3 of 40 lookups find nothing** (`docs/spikes/dht-punch.md`: one PC, one day). Then 0.9 % of those who are on don't get the message this way with 4 contacts each, 2 % with 2, and 6 % with none (`miss.py`, 250 members, S24). **If the anchor looks again after 5 s, up to 3 times in all, everybody has it,** in 4.1 / 7.5 s in place of 3.9 / 7.1 with 4 contacts, 7.0 / 11.0 in place of 6.1 / 9.6 with 2, and 13.9 / 20.6 in place of 11.5 / 18.5 with none. *Assumed:* each lookup misses by chance and for itself. Whether that's so hasn't been measured (orch, 8204928714).
- **1 in 10 devices that take a part and do nothing** (they don't say that they took it): 4.2 / 7.7 s for 250 members with 4 contacts, and nobody is left out.
- **Members who say that they took a part and do nothing,** 250 members with 4 contacts each. How many of those who are on don't get the message this way and have to wait for §5.5, on average (S24 / slow end of 2018):

| | 1 in 20 does that | 1 in 5 does that |
|---|---|---|
| By relays alone | 4.3 / 7.9 % | not run |
| Sharing, without "served" | 1.2 / 1.4 % | 4.7 / 5.8 % |
| **Sharing, with "served"** | **0.1 / 0.2 %** | 0.4 / 1.0 % |
| They say "served" as well | 1.2 / 1.4 % | not run |

  Sharing is safer against them than relays alone, since half of the group has the message over the links before any part is served.

**Piece S has run it in `hp-sim`,** with a program that shares no code with `speed.py`. 250 members, S24 / slow end of 2018, 1 in 10 wrongly believed on, 3 of 40 lookups missing: 4.7 / 8.0 s with 4 contacts and 7.8 / 11.5 with 2; with "served" as it is now and a second look after 1 s, 4.6 / 7.5 and 7.0 / 10.9. So the two agree to within about a second.

**All of these times are too good for 250 members** *(piece S, d488112d)*. In both programs the group's first member wrote. Whoever joins is the contact of somebody who is in, so the first one has the most contacts and links. If anybody who is on writes, `hp-sim` has, S24 / slow end of 2018:

| 250 members | 2 contacts | 4 contacts |
|---|---|---|
| 1 in 10 wrongly believed on | **9.4 / 14.1 s** | **6.2 / 9.4 s** |
| After an hour without a message | 18.0 / 30.3 s | 8.5 / 15.2 s |
| 1 in 20 takes arcs and does nothing | 10.3 / 15.9 s | 6.9 / 10.3 s |
| With a look after 1 s and nearly all anchors known (§1.7) | 7.9 / 12.5 s | 5.2 / 8.4 s |

- Groups of 5 hold all targets that were set before, and groups of 30 all but one (2 contacts, slow end: 8.7 s in place of 7).
- *A quiet group is slower,* since a writer then believes only 1 or 2 of 499 to be on.

**Tried and left out**
- *A relay that says "my client is away":* it would save another 2 to 3 s in a quiet group. But a relay can't tell a group's tag from any other, so whoever knows somebody's tag could test at any moment whether they're on.
- *Every part given to two helpers at once:* 8.6 in place of 11.6 s without contacts, and next to nothing with them. It doubles everybody's stamps.
- *A shorter hold at the relays:* it would save the most of all that is left, and it's what makes it hard to follow a message through a relay.
- *Several members' tags in one bundle,* one stamp for four: the relay would see which tags belong together.
- *A sign to the helpers while the user is still typing:* it would tell when somebody writes.

### 1.3 The pick: (f) for small groups, (e) for the others

- **Security first.** With (a) to (d) somebody outside can see that a group exists, how large it is, or who is in it. With (e) and (f) every bundle and every tag looks like one of a 1:1 chat, to relays, mailboxes, carriers and the DHT. *What is left is the time, §1.6, also in the DHT.*
- **(c) is by far the fastest, and the worst:** three strangers would have the list of all members' addresses, for every group and every day. (b) lets one message cost a relay 5.9 MB, which is also a weapon.
- **The price** is one stamp for each device, once in the whole group instead of once in all, and some seconds. In a group of 250 the sender makes about 20 of them, and everybody else one for each message on average; the busiest device made 44 in the median run.
- *For everybody's battery:* a group of 250 with 1 000 messages a day costs each member's device about 1 000 stamps a day: 70 s on the 4 cores of an S24, 5 s with its GPU, 6.4 min at the slow end of 2018. Stamps aren't all of it: each message passed on also wakes the radio. The lookups and dials are the anchor's, over the one link that the device has anyway. *The battery has to be measured on a phone (G17).* A device that is paused by HLD §7.4 (battery below 20 %, battery saver) passes nothing on.
- **The limit between the two is `GROUP_PAIRWISE_MAX` = 24 devices.** There (f) takes the sender at most 23 stamps, 1.6 s on the S24 and 8.9 s at the slow end of 2018. *Orch: yes.*

### 1.4 On a mesh without internet

HLD §10.2's one bundle is right there, above all over Bluetooth. A shared tag for radio links alone could come with M6, when airtime can be measured; the envelope of §5.2 fits under one as it is. **M5b has none.** What that costs until then: members who aren't contacts don't find each other on a LAN without internet. A message still goes from contact to contact.

### 1.5 The rules of (e)

1. **Contacts first.** A device gives a new message at once to every member device it has a direct, bound link to, as `Flow` frames, without a stamp and without a relay. Whoever gets one does the same, once.
2. **Parts.** Every device has a place on a ring of 65 536: the first 2 bytes of `BLAKE3(envelope ‖ account ‖ device_id)` (layouts §2.2). An arc of the ring says whom its receiver is to serve. The sender starts with the whole ring.
   - **Shared over the links first.** Whoever has an arc whose stamps would take more than 0.3 s cuts it into equal arcs, one for itself and one for each linked member device, and gives these out as `Flow` frames. Whoever gets one does the same. *That is where the time goes down:* it takes 0.05 to 0.2 s in place of some 3 s by way of two relays, and a device with a link is certainly on.
   - It leaves out those that it is linked to, since they have the message already.
   - A linked device answers that it took the arc. If it doesn't within 1 s, the arc is shared out again without it. A paused device (HLD §7.4) says that it has the message and serves nobody; one that can't open it says that.
   - **And it says "served" for each part as soon as that is done,** with the number of acks, also for what those have done that it shared with. *Done* is a part once those believed to be on are through, not after the second round (rule 3). If that doesn't come within `GROUP_SERVED_WAIT` (15 s), the giver shares the arc out again among the others. *It can lie about the number.* Then §5.5 finds what is missing.
   - **What is left goes by way of relays:** the arc is cut into `GROUP_PARTS` arcs, each with the same number of the devices that are believed to be on, and each goes to one of them, which does the same. `GROUP_PARTS` is 24 for a device that makes a stamp in less than 0.1 s, else 8. With that many devices or fewer left, each gets its own copy with an empty arc.
   - **If fewer than `GROUP_PARTS` are believed to be on in the whole group,** the arc is cut by *all* the devices in it with whom there is a session, and each part goes to one drawn from it. *In the whole group, not in the arc:* helpers with small arcs would nearly always come out below it, and a busy group would pay 8 to 20 % more stamps. *Only with a session,* since nobody else can ack.
   - **No arc that goes by way of relays has more than `GROUP_ARC_DEVICES` (24) devices in it.** A helper that has sessions with the few writers alone serves its arc by itself, and with 62 devices in it, as a slow phone cut them, the cap below left 14 % out *(piece 3)*.
   - **Nobody ever gives away the whole ring as one arc.** That would be `from` = `to`, the empty one, and nobody would get the message. *With one device believed to be on, piece S's own first version did it.*
   - **A device does only so much for others.** Nobody signs an arc, so a member with a changed app could send anybody's message to all, each time with nearly the whole ring: 19 to 109 stamps for everybody in place of 1. So there are two caps, on what isn't a device's own message *(orch, 8219585102)*:
     - *For one message* `GROUP_HELP_COPIES` (48). After these it stops and says nothing. *Without the limit of 24 devices for an arc, 48 left up to 0.6 % of a quiet group out, and 96 nobody. Piece S tries 48 with that limit; if it still costs something, it's 96.*
     - *For one minute and group* `GROUP_HELP_RATE`: **96 stamps, and 8 more for each message that came in that minute.** What is above it waits, as long as the arc is good. *A fixed number doesn't do it:* with 60 messages a minute 240 slows an honest group, and with 5 it's no limit.
     - **Of others' messages, the one with the fewest copies made comes first.** Otherwise an attack on every second message made the honest ones take 120 s in place of 20 at the slow end of 2018. Now it's 22 *(piece 3)*.
   - An arc and not a list, so two devices whose view of the members differs still leave nobody out that either of them knows.
   - *Believed to be on:* it acknowledged something in the last hour.
3. **Those who seem to be off** come in a second round, after everybody else, with their mailboxes' tags in the slots (§3.3). So does whoever was believed to be on and hasn't acked within `GROUP_HAND_WAIT`.
4. **The ack** is the ordinary one (M1b §6.7), made with a random key for each pair of devices that is told in their session. So no third member can clear away others' copies. A helper without a session with the receiver sends without an ack. A paused device doesn't ack a bundle with an arc until it has served it. If nothing comes in `GROUP_HAND_WAIT` (4.5 s), the arc goes to another device in it.
5. **An arc is good for 5 min** after the message's `sent_ms`. Whoever gets it later, from a mailbox say, serves nobody, and doesn't ack at once, so the giver goes on without them. *With 60 s a writer whose clock is 70 s behind sent late arcs only.*
6. **What is still missing** (a helper went off, or a changed app took an arc and did nothing): §5.5. Whom a helper serves is drawn anew by each message's hash. So a bad member, also one with a link to the writer, can hold up a part of one message, never the same people again and again.
7. **A device never goes anywhere itself for a group,** and never to a member who isn't a contact.
   - *Why:* every member can work out everybody's inbox tags. So Mallory could announce herself under all of them, and each writer and helper would come to her with its address. An operation or a manifest with her relay in it would bring all devices of the group (orch, 8198191634, point 1).
   - **It hands each bundle to its own anchor, and that one looks for the tag and goes there.** If it finds nobody, it looks again after `GROUP_LOOK_AGAIN`: once after 1 s, then after 5 and 15 s *(orch, 8219585102)*. *The look after 1 s brings 0.3 to 0.8 s and costs no more lookups in the model. What it's worth hangs on whether a lookup that missed finds something a second later; the Stand-in measures that.* The same for all that it fetches: operations, manifests, `ObjectRef`s. That is train 5's common piece for 1:1 chats, *"take it there"* (8199698247, 8199861527), and groups wait for it. A relay that has shown a valid `RelayHello` counts against none of its limits, or a chat would stop.
   - The anchor hands a bundle to all of the receiver's relays that answer, 2 or 3, and not only to the first. So somebody who takes it and says nothing stops nobody, and the relay with the shortest hold decides the time. For the same reason the anchor's word "brought" (layouts §5.5) is no ack.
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
- **The DHT shows it, too** *(piece S; the drafts before said that it doesn't)*. An anchor looks up many tags of a group within a second or two, message after message, and each lookup asks some 150 nodes. Whoever runs 1 in 100 of the DHT's nodes has 75 to 94 % of a group's tags in one heap after 5 messages, and nearly all after 20. With 1 in 1 000 it's 3 to 16 %. It shows that these tags are a group, and roughly its size: *no member's address, name or account.* The tags are new each day.
  - *What would close it:* anchors that are known without a lookup. It takes 9 in 10 of all members, readers too (then 2 to 13 %); with half of them it hardly helps. §1.7 says how it could be done. **An anchor that remembers for a day where a tag led doesn't close it** *(piece S)*: each helper has another anchor, and each of them asks for the first time, so in groups of 30 and more it's all in one heap as before.
- *It stays better than (a) to (d):* no single party has the list, and it takes watching instead of one look.
- **Hiding the time is the mixnet's work (M8).** Holding each bundle back by minutes would do it now, and nobody wants to chat like that. This draft leaves it as a stated limit, and question 1 to the owner said it.

### 1.7 Anchors that members know of each other: a sketch

*Asked for by orch (8219585102), so that the layouts have room for it. Nothing to build before it's known how often anchors change.*

**What it's for:** a helper's anchor goes to the receiver's relay straight away, without a lookup. The DHT then sees far less of the group (2 to 13 % of its tags in one heap, §1.6), and a message is 0.5 to 0.7 s faster.

**The trouble is those who only read.** Whoever writes could tell its anchors in each message. A reader would need a chain for that, and a chain costs a key for each device: 498 stamps for each reader, 250 000 in the group, and once more after somebody is removed. So readers don't tell all, but the writers, and these tell all.

1. **`Hello` names the device's anchors,** 1 or 2. Everybody has a session with those who write (§5.3), so each writer hears them all. When one changes, a new `Hello` goes to those who wrote in the last week, at a drawn moment within the hour.
2. **Once a day one of the writers puts all that it knows into one object** (`GroupAnchors`, sealed as every group object) and tells all by a notice, as for an operation. Who does it is drawn from those who wrote the day before, by the day's hash; if it hasn't come after 2 h, the next one does it.
3. **A helper names the relay to its own anchor.** If no ack has come in `GROUP_HAND_WAIT`, the anchor looks the tag up as today. An entry that brought no ack isn't used again that day. So a wrong list, by mistake or by a cheat, costs each device some seconds once for each helper, and no signature is needed.

| 250 members, 2 anchors for each device | Price |
|---|---|
| Each day | 1 stamp and 52 KB for each device, and 26 MB for the anchors where the object lies |
| Each change of an anchor | 1 stamp for each member device that wrote in the last week |

*All of that is calculated and nothing is run.*

- **How often anchors change decides it.** The list is half a day old on average. If an anchor stays for 5 days, 9 in 10 entries are right. If it's enough that one of two is, 1.6 days do *(taken as if they change by chance, each for itself)*. Below that it doesn't hide the group, and more than one list a day would be needed.
- **What members learn:** at which relays each other one is, for more than a day at a time. By the tags they can find that out today, one lookup for each.
- *A group in which nobody writes for a week has no list,* and is looked up as today.
- **Room in the layouts:** `Hello`, an object of kind 8, and `BringThere` as a net message of M5b's own (layouts §5.5).

---

## 2. Scope

### 2.1 Two halves, as in the brief

- **M5b-1:** create, add, write, leave, remove, roles, mute, read-only, transfer, key changes; several devices; mailboxes; restore.
- **M5b-2:** group links and writing to a member alone (§9), on top of M5c.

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
- *Price:* a member can see at which relays another member's tags are, so whether that one is on. A contact can do so today; in a group a stranger can, too, until the next change of the secret after they are gone. **Not the address, and not who is near:** inbox tags never go into the filter that neighbours see, neither the device's own nor its anchor's.

### 3.2 Places at an anchor (point 2)

- **Registered is today's tag,** one for each group with a stranger in it. Yesterday's stays until 2 h after midnight (UTC), for clocks that are behind. A device that was away names the older ones once, to get what its anchors hold, and drops them. *The fourth draft kept two all day.*
- A device needs 13 or 14 of its 64 places without groups. **Proposed: `ANCHOR_CLIENT_TAGS_MAX` 128,** for 50 groups and the two hours with both tags. It isn't in HLD §17.

**Can relays carry it?** *(orch, 8203037904)*

- **Group tags don't have to be in the anchor's interest filter.** It tells neighbours what to bring, and group bundles come by "take it there", straight to the relay that has the tag. So the filter's size sets no limit for them, and leaving them out is what §3.1 needs anyway.
- **The limit is being found.** An anchor announces each tag in the DHT every 20 min. **One announce costs 60 to 71 KB,** since the library asks the 20 closest nodes at once (counted by piece S with the real library on loopback, and by the helper on announcing). *The drafts before said 12, from a small model.* So an anchor with 2 000 tags pays 8.5 to 10 GB a day for this alone, far more than `RELAY_DAILY_CAP` (2 GB) lets it pass on for others. In train 6 the announcing counts against that cap, and how many tags a relay can take follows from it *(orch)*.

*From piece S, 20 000 devices with 3 anchors each, announces at 71 KB:*

| One relay for every | Groups | Clients of a relay | For announcing, a day | Devices without an anchor |
|---|---|---|---|---|
| 10 devices | none | 27 | 2.0 GB | 0 |
| 10 | 20 | 27 | 4.8 GB | 0 |
| 10, with room for midnight | 50 | 16 | 5.5 GB | 0, but each has 1 or 2 only |
| 20 | none | 57 | 4.1 GB | 0 |
| 20, with room for midnight | **20** | 34 | 6.1 GB | **0;** 1 in 5 has 1 anchor, the others 2 |
| 20, with room for midnight | 50 | 16 | 5.5 GB | 16 % |

- **Room for midnight:** an anchor takes no client for whose tags of tomorrow it has no place. Without that, at 1 relay in 20 devices, anchors are full of yesterday's tags for 2 h, and 99 % of the new ones find none.

- *Only groups with strangers count:* two contacts use their ordinary tags.
- **So `GROUPS_MAX` is 20. 50 would need about 1 relay in 5 devices** (question 9). What has to be known for it is how many of the devices can be relays, and nobody has measured that.
- **A new client is found soon:** 16 announces go at once in train 5, new tags first. The last of 8 is found after 6 s and of 64 after 26 s, in place of 248 (8217282792). Tomorrow's tag is registered at a drawn moment in the hour before midnight.

### 3.3 Mailboxes (points 2, 3, 10)

- An account gives up to 3 of its mailboxes one `gmbx` key for each group: `MailboxGroupKey { slot, i, key }`. The mailbox also gets the inbox key, so that it can check the cover before it stores (M5a §5.4). It learns that its owner is in some group and how much comes for them, and nothing of the others.
- It lists 2 tags for each owner and group (tomorrow's is the one that senders use). With 25 owners in 20 groups each these are 1 000 of its 2 000. *Price:* a carrier who meets it later than the next day doesn't recognise it.
- **Group messages are acknowledged,** since each bundle has one receiver. So a mailbox and the carriers drop them, unlike in HLD §8.4.
- **A share of its own:** groups take at most a quarter of an owner's 100 MB, and one group at most half of that. So no group pushes out what contacts write.
- **What stops one member from filling them:** a bundle for each device costs its writer a stamp, unless others pass it on. They do that for one device for at most `GROUP_RATE` (60 messages in 10 min, 1 000 a day). Beyond it the writer has to serve all by itself: 24 000 messages of a full 12.5 MB share for 249 members are 6 million stamps, about 5 days on an S24.
- Anchors hold group bundles as others, within the client's 256 KB, and **one tag gets at most a quarter of these.** So a lively group fills only its own share, and no relay is told which tags are a group's (orch, 8198191634).

---

## 4. The secret changes

**When it is due:** after a member was removed or has left, or a device was revoked. **Who does it:** whoever removed, or the account that revoked its own device, in the same step. After a `Leave`, or if it stays undone, the admins' devices by rank, 10 min apart; after 24 h any member. **A change counts only when one is due:** the changing operation must have seen a removal, leave or revocation that no change before it has seen, or two changes at the same moment. The one after 90 days (doors, below) takes the owner or an admin. *Otherwise one member could keep 498 devices busy once an hour (orch).*

- `RotateSecret` carries only a hash of the new secret. The secret itself goes in sessions: at once to everybody the changing device has a session with, for one stamp each (498 devices: 35 s on the S24, 3.2 min at the slow end of 2018). **Everybody else asks the device from which it got the notice,** and checks the answer against the hash. So the work spreads by itself.
- Nobody is cut off meanwhile: each is addressed under the last secret that it confirmed.
- **Two at the same moment.** Counted is the change whose predecessors contain every removal that stands. If there is none, each of the two is known to one of the removed: then `derive_key(GROUP_MERGE, both, sorted)` is used until a new change is made, which is due at once. *Two removed members who work together can compute the merged one. They get addresses until the next change, and no content.*
- At most one change an hour (`KEY_ROTATION_BATCH`), except after a removal or a revocation.

**Doors: away for long, and restored (point 11).** Somebody who was away for 40 days knows no present address. So a group also has a `door_key`, changed once in 90 days with a change of the secret, and the old one is kept for 90 more. Three devices of owner and admins, by rank, listen on one tag each made from it. Whoever comes back sends one bundle there: a sealed notice with their manifest's `ObjectRef` (M5a §6.3). The door checks that the manifest is that account's and the account still a member, and answers in a new session with the state and the secret. *Price:* a removed member keeps the door key for up to 180 days, and so sees whether these three are on. It gets no answer.

---

## 5. Messages

### 5.1 Up to 24 devices: the sessions of 1:1 chats

A group message is an ordinary ratchet message to each device: new `dtype 0x06`, with the group, the counter, the state's tag and the secret's id before the content (layouts §2.1). That leaves 212 B of text with one parent in one bundle; longer ones go in up to 8 parts, and beyond that as an object at the writer's anchors.

- Own devices are members like any other, so there is no `self_sync` copy.
- Everything built for 1:1 holds: acks, sending again, the copies for a new device, 30 days at mailboxes.
- **A session with a member who isn't a contact is a *member session*.** It takes group messages, keys and operations, and nothing else: no 1:1 message, call, address key set or link binding. It ends when the two share no group.
- A block deletes the contact's session as today. If both are in a group, a member session takes its place. The blocked one can see that, and is told of the block anyway (M5c §2).

### 5.2 More than 24 devices: sender keys

As HLD §10.2: a chain for each device and group, a step for each message, new after 7 days or 1 000 messages. The envelope is one more type, `0x17`, 400 B, under the cover like all others: the arc of §1.5, a hint, and sealed with the message key the signature, the counter, the state's tag and the content (layouts §2.2). The arc isn't signed, since each helper sets it.

262 B of text with one parent; longer ones go in several envelopes. The Ed25519 key that signs is told in sessions only, so the signature proves nothing to outsiders.

- **`SenderKey`** (112 B) tells one device the chain, the hint key and the signing key (layouts §3).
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
- **A notice could be one:** a member with a changed app who links new devices again and again makes 498 devices do 20 stamps each time (orch's question). So a device answers at most 2 notices of one account in a day, and `GROUP_SETUPS_DAY` (30) in all groups together: at most 600 stamps, 42 s on the S24 and 3.9 min at the slow end of 2018. Whoever is over that waits for the writer, who then pays by step 4. *So in a new group of 250 where everybody writes on the first day, the 25 s above hold for the first 30 writers only (orch).*
- A writer keeps its chain as it stood when it learned of an `Add` until the newcomer has asked, so a newcomer reads from its joining on, and nothing before.

### 5.4 Who counts

A message is taken if its device belonged to a member in the receiver's state, wasn't muted (§6.5), and `seq` is new. A second message with the same device (account and id) and `seq` is a changed app: the first one stays, and the member is marked in the app.

- **Delete by an admin:** the deleter must be an admin now and in the state that the message names. It can't be taken back, so a removed admin's late delete does nothing.
- **Disappearing messages** are set by an operation (`SetTimer`), not by a message, so all have the same timer.

### 5.5 What is missing (point 10)

- A message names its parents (M1b §8), so a gap shows with the next message. In a quiet group it shows by the heads: each device sends its own to 2 members when it comes on, and every 6 h. **Both sides then say what the other lacks,** and 4 in 5 heads go to somebody of whom there was a sign lately, the others to anybody. *Of those who lack a message in a group where nobody writes any more, 0.4 % then wait more than 6 h while on. With two drawn from all, and only the one that is told answering, it was 52 % (piece S).*
- **Up to 24 devices:** as in 1:1 chats, the writer sends again until it is acknowledged. Others are not asked, since nobody else can prove who wrote it.
- **More:** any member answers with the envelope as it came, up to 40 at a time. That is safe where M5a §4.5 forbade it for contacts: a restored or stolen account has no old keys and gets ciphertext only. Envelopes are kept 30 days, at most 16 MiB for each group. One whose message was deleted or has expired goes at once.

---

## 6. The log

### 6.1 An operation

Its fields are in the layouts, §4.1: who, when, up to 8 parents, what, a key and a signature.

- About 5.6 KB. `group_id` is the hash of the first one (`Create`), so nobody can make another log for the same group.
- **The key is made for this group by each device** (Ed25519 + ML-DSA-65, as the DSK). Nothing in the log ties it to the account's own keys. So members are sure of each other, by post-quantum means, and what a member shows an outsider could have been made up by anybody (point 13).
  - **How the others know whose it is** *(new; layouts §4.3)*: the adder makes a pair of keys for each account that they add, puts its hash into the `Add` and its seed into the welcome. The newcomer's first `Devices` is signed with it, too, and lists the keys of all its devices. *Before, only a session told it, so 249 members would each have needed one with every newcomer: 20 stamps each, for everybody who joins.*
  - Each device then says its own key once more in every session that it has. If that differs from the log, the session is right.
  - **For admins and owners that isn't enough,** since the adder knows the seed. So `SetRole` to admin and `TransferOwner` list the keys of the target's devices, as the giver has heard them in sessions, and only those count for what they do then *(orch)*.
- **How it travels:** one bundle with the hash and an object key, over the way of §1, for one stamp. The operation itself is fetched by the user's own anchor (§1.5, rule 7), as one piece (two with long cut-offs), from its author's anchors (as M5a §6.3), without a stamp, or from any member who has it. Whoever has a direct link gets it there.
- **The hash** covers everything but the signature; of the key it has the hash (layouts §4.1). The signature covers the hash. So a newcomer can check the whole graph without them (§7.1).

### 6.2 New operations beside HLD §10.4

| Operation | Who | What for |
|---|---|---|
| `Devices { manifest_version, manifest hash, ObjectRef, its devices' keys for this group, removed }` | every account, for itself | a device was linked, revoked or restored. The manifest carries the account key's signature |
| `RotateSecret { hash }` | owner, admins; the account in the case of §4; anybody after 24 h | §4 |
| `Accept` | the new owner | §6.6 |
| `SetTimer` | owner, admins | §5.4 |

`SetRole` to admin and `TransferOwner` list the target's keys, and `SetRole` to member may (layouts §4.3).
`Remove`, `Leave`, `Mute`, `Unmute`, `SetPolicy` and `SetRole` to member carry counters (§6.5). An `Add` may name up to 16 accounts.

### 6.3 Which operations count (point 8)

It takes orch's text (`docs/reports/M5b-levels.md` §3 on `orch/ref-sessions` 9223857) and changes it where §6.4 shows that it failed. The idea is kept: levels, one settled after the other. *Changed in the fifth draft:* rule 1 as a whole, and single sentences in 2, 3, 5 and 6.

**Words used**
- An operation *has seen* another one if that one is among its parents, or their parents, and so on. Two operations are *beside* each other if neither has seen the other.
- An operation *about* X: `Add(X)`, `Remove(X)`, `Mute(X)`, `Unmute(X)`, `SetRole(X, …)`, and X's own `Leave`.
- An *act against* X: `Remove(X)`, `Mute(X)`, `SetRole(X, member)`. A *promotion* of X: `SetRole(X, admin)`. An operation *gives* if it's an `Add` or a promotion.
- The *last* ones of some operations: those that none of the others has seen.

An operation waits until all its parents are here. One whose signature doesn't hold is dropped. **One whose key isn't among those that count for it (layouts §4.3) is in the log and has no effect:** for the rules below it isn't there, but what it has seen counts as seen by those after it. *Which keys count for an operation hangs only on what is settled before it:* on promotions and reigns that it has seen and, for plain members, on `Add`s. **So while levels 1 and 2 are settled, an `Add` of level 3 gives nobody a key** (layouts §4.3).

**1. Reigns.** The first reign starts with `Create`, and its owner is the author of that.
- An `Accept` is *good* for a reign if its offer (`TransferOwner`) is by the reign's owner, has seen a start of the reign, and names the author of the `Accept`, which has seen the offer. Its key is one that the offer lists, or follows from that. **An offer or `Accept` that has seen a `Devices` revoking its own device has no effect.**
- **Of the good ones, the first that the app got says who is the next owner, and with its offer's list, whose keys that owner has.** *The starts* of the next reign are then all good ones by that account whose key is among these, whichever came first. *The ending offers* of this reign are theirs.
- **When that next reign ends in its turn, only those starts are left that one of its own ending offers has seen.** The ending offers of this reign are from then on those of the starts *that are left,* and no others *(orch)*. **So the pruning goes from the last reign back to the first,** since what is left of a later one decides about the one before. *In a group that has changed hands four times or more, the other way round gives another owner (found by the helper on the log).*
- An owner who takes an offer to themself (that withdraws an open one, §6.6) starts a reign as well. There only the first `Accept` that came, and others of the same offer, are its starts.
- All other offers and `Accept`s have no effect.
- To *have seen the start* of a reign is to have seen one of its starts. The *reign of an operation* is the last one whose start it has seen. For an `Accept` that is a start, it's the one that it starts.

**2. These always stand:** `Create`, `Devices`, `Leave`, `TransferOwner`, `Accept`. A `Leave` written by the owner of its reign has no effect anywhere.

**3. The level of any other operation** is 1 if its author is the owner of its reign. Otherwise it's what the author is by rule 6, taken for the operation's reign and from all standing operations that it has seen, of whatever reign: an admin 2, a member 3. Anybody else has no right to it.

**4. An operation stands** if its author had the right to it and nothing in rule 5 makes it void.
- Nobody has a right to an operation about themself, other than `Leave`. The decoder refuses one, also an `Add` that names its author among others.
- *Level 1:* everything.
- *Level 2:* `Add`, `SetPolicy`, `SetProfile`, `SetTimer`. And a promotion, `Remove`, `Mute` and `Unmute`, if the target was neither owner nor admin by what the operation has seen. Whether the target was in the group isn't asked.
- *Level 3:* `Add`, if by what it has seen members may add.

**5. It is void if**
- **(a)** a `Devices` of its author's account revokes its device and hasn't seen it, unless it's settled;
- **(b)** at level 2 or 3, it gives and a `Leave` of its author is beside it, unless it's settled;
- **(c)** at level 1, its reign has ended and none of the ending offers has seen it;
- **(d)** at level 2 or 3, an act against its author stands beside it, comes from a higher level (1 is higher than 2 and 3, and 2 than 3), and counts;
- **(e)** at level 3, a `SetPolicy` that closes adding for members stands beside it;
- **(f)** at level 2 or 3, a promotion of its author at level 1 stands beside it, or the start of a reign of its author is beside it, and its key isn't among those that follow from that one's list, by what the operation has seen; a reign's list is the one of its first `Accept` that came, and a `SetRole` to member at level 1 that lists keys counts here like a promotion. *So the owner ends the use of a false list by promoting that person once more. It costs honest people nothing: their keys are in both.*

In (a) and (b) only a `Devices` or `Leave` counts whose key follows from the list that counts for the operation itself, by what that `Devices` or `Leave` has seen *(ninth draft)*. In rule 1 a revocation is judged the same way. *Not by what the operation has seen:* a thief dates it back to before the phone was linked that revokes the stolen one.

*Settled* against that `Devices` or `Leave` is an operation if somebody higher has drawn a line after it: something has seen the operation and not the `Devices` or `Leave`. At level 1 that is an ending offer of its reign. At levels 2 and 3 it's an act against its author that stands, comes from a higher level, and counts.

*An act counts* if it's of level 1. One of level 2 against X counts unless one of these is beside it:
- a standing operation of level 1 about X;
- a standing promotion of X, except one of level 2 that itself has a standing operation of level 1 about X beside it;
- a reign that X began: none of the offers that led to it has seen the act, and the act hasn't seen its start.

**6. A person X,** from a set of standing operations and a reign:
- **(a)** The reign's owner is in, the owner, and not muted. That's all.
- **(b)** *Start.* If X was the owner of an earlier reign: in and an admin, and only operations that have seen the end of X's last reign go into (c). Otherwise: out.
- **(c)** Take the operations about X. Drop those of level 2 that have one of level 1 *about X* beside them. *Then* drop each `Remove` and `Mute` of level 2 that has a remaining promotion beside it. The rest is used below. A `Leave` has no level and is dropped only if a remaining promotion is beside it and its key isn't among those that follow from that one's list.
- **(d)** *In or out:* the last ones of `Add`, promotion, `Remove` and `Leave`. Out if a `Remove` or `Leave` is among them, else in. If there are none: as the start.
- **(e)** *Admin:* of the `SetRole`s that have seen every remaining `Remove` and `Leave`, the last ones. An admin if all of them are promotions. If there are none: as the start if no `Remove` or `Leave` remains, else a member.
- **(f)** *Muted:* of the `Mute`s and `Unmute`s that no remaining `Remove` or `Leave` has seen, the last ones. Muted if a `Mute` is among them.
- **(g)** *Full:* if more than `GROUP_MAX_MEMBERS` are in, owner and admins included, the owner and all admins stay. Then come members of whom no `Add` or promotion remains (an owner of before), by account id. Then the others by the smallest (level, depth, hash) of their remaining `Add`s and promotions: first those whom an owner added, then admins', then members'. Who finds no room is out for every rule, and waits as a join request.
- *(e) and (f) differ on purpose:* a promotion beside a `Remove` is lost after a new `Add`, and a `Mute` beside one stays. Both take the side that lets less happen.

**7. Settings.** Each field for itself, from the last operations that name it: for who may write and who may add, the stricter value if any of them has it; the shortest timer, and *off* only if all of them say so; name, picture and description from the one with the largest (depth, hash).

**8. The state** is rules 6 and 7 for all standing operations and the last reign.

**The order of work:** the reigns; then levels 1, 2 and 3, and within each those first that others have seen. Nothing in a level needs a later one: at level 1 nobody's role is asked, and a member's `Add` makes nobody an admin.

**What a device has to keep beside the log:** for each reign, which `Accept` came first, so who it was that took it; the order in which the `Devices` came; and what devices have said of themselves in sessions. The first two go with the state to a linked device, to a newcomer and from a door. Everything else follows from the set of operations. *Where nobody lies about keys, the last two change nothing:* the lists say the same.

**What it costs honest people**
- If the owner removes an admin while the two can't reach each other, what that admin did meanwhile is undone, for two weeks if need be. *People who were let in that way aren't thrown out in silence:* they show as join requests, and any admin takes them again with one tap.
- What an owner did after making an offer is void once it's accepted. So the owner's app does nothing while one is open (§6.6), and the new owner's app writes again what it had seen of the rest.
- **Who leaves on one device while accepting the group on another** is the owner, and the `Leave` is lost. Their app says so, and writes it again once they have given the group on.
- **Who takes a group over on two devices that don't know of each other** and later hands it on from the first loses what the second did as the owner. If it had removed somebody, that one is back at a moment when nobody did anything *(orch)*. So the app hands a group on only once its devices have heard from each other, or the user says that the other one is gone.
- **A lost phone's last acts:** what it did before it was lost goes too, if the device that revokes it hadn't heard of that (§7.2).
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

| H11 | The owner removes Mallory. She signs the same fields with a key of her own and sends that ahead of the real one | *eighth draft:* the real one is "here already", and she stays | hers is another operation and does nothing; she's out |

**`Cut` isn't needed any more.** An owner's `Remove` of somebody who is out already does the same: it stands beside everything of theirs that it hasn't seen, and by 5(d) that is void.

**The rules in the model**
- 47 cases, among them H1 to H10, the attacks on the first draft and the reference's findings: all as they should be.
- 12 000 random histories (5 accounts with 2 devices, 9 operations after the start, parents from anywhere in the log). In the 10 952 that were small enough, *every* set of standing operations was tried: **exactly one agrees with itself, and it's the one that the order of work finds.** Always one owner, who is in. Nothing void changes anything.
- *25 184 times* an owner of before made an offer, had it accepted and revoked a device, all dated back: never the owner again.
- *30 255 times* somebody whom the owner had removed wrote up to three operations, dated back, alone or by way of a helper, a `Leave` and `Devices` among them: nothing changed.
- **36 000 other orders of arrival:** if the owners are the same, so is everything else.
- **1 500 histories full of transfers** among few people, 453 of them with a reign that the same account started twice: one solution in each of the 1 474 that were small enough, and the same state in 11 859 other orders with the same owners.
- **9 000 honest groups that changed hands 1 to 9 times,** with things done too late by the owner's other device: owner, roles and mutes as they must be. *With the pruning the other way round, 236 of 900 were wrong. The models of all drafts before had it so, and the reference's as well.*
- **1 140 times** two owners of before slipped in a second offer, dated back, with an operation before it: nothing changed. With offers to oneself: one solution in each of 1 177 histories, and an offer accepted after its withdrawal changed nothing (20 times).
- Four deliberate mistakes in the new rules are each found by a case.
- **With keys** (`key_lists.py`, layouts §4.3): 38 cases, 24 743 honest histories, 10 731 with a cheat who signs for others, 20 706 with a thief who has a true key and dates acts back. In 6 019 every set was tried: one solution each.
- **The order of pruning** in rule 1 was confirmed by the reference (8218274392): 187 774 honest histories with one to nine transfers, none wrong. The other way round, 45 % were wrong at nine.
- **The reference** built the second draft's §6.3 from the text alone: one state in each of 82 527 histories, and the same as this model but for one point where the text was silent (now 6(g)). It then built the fifth draft's as well: one state in each of 118 046, 5 850 of them with three or more reigns and 5 503 with two accepted offers, and no difference from this model (8205002938). *Not with the time limits of §6.6, which are no rules of the log.*
- **Beside the reference's older model,** with the second draft: 4 500 histories without transfers and revocations. The two differ in about 1 of 60. With three changes taken back (rule 6(e) "have seen every", 5's *settled*, and a promotion that has itself lost), 4 498 are the same. In the other two an admin's role hangs on a member's `Add`, which is what 6(e) cures as well.

**The reference's five gaps, and what closes them**

| Gap | Cure |
|---|---|
| A revoked device can still offer or accept | rule 1, as orch says: it has no effect if it has seen the revocation. One that hides that it has seen it needs the passphrase (§6.6) |
| D accepts two offers of one owner on two devices, and it hangs on which came first since when D is the owner | rule 1: the first that came says only *who*. *Orch's cure, "every `Accept` naming them is the same start", needs one more sentence:* O and D, both owners of before by now, could slip in a second offer, dated back, that has seen things O did too late, and so change the group of today's owner. So once D's reign has ended, only the starts count that its ending offer has seen |
| Over the limit of 250, a member pushes out others by an `Add` with old parents | 6(g), orch's pick |
| An offer that lies open for months undoes what the owner did since | orch's pick, in the app (§6.6). *What it needs beside:* taking an offer back is an offer, so it would ask for the passphrase each time, and couldn't happen by itself after 7 days |
| D leaves on one device while the other accepts | D's app writes the `Leave` again (§6.3) |

**What still works for somebody with a changed app**
- **An admin who has *left*, and wasn't removed,** can go on removing and muting members with old parents, and can take back what they did. It ends when the owner removes them. *So the owner's app writes that `Remove` by itself* when it sees an admin's `Leave`, and shows what came late. The log shows it as "*A* has left" and not as "*O* has removed *A*", since the owner tapped nothing (orch, 8202375192).
- An admin can add and remove as many as they like until the owner acts.
- **An open offer can be accepted until it is withdrawn,** by its target alone. The owner's app withdraws it before it does anything else, and after 7 days (§6.6). No rule on the operations can use the time that an offer names, or an owner of before could choose which offers count. *The random search left late accepts of an open offer out; two of the 47 cases have them.*
- **Two offers of one reign that are both accepted:** apps that got different ones first stay apart for good (§6.6).

*Not in the models:* signatures, manifests as such, `RotateSecret`, group links, cut-offs. The limit of 250 has three cases and no random search.

### 6.5 Cut-offs (point 9)

`seq` is a counter for each device and group. It goes on over new chains, and is stored before a message leaves.

**A list names the highest `seq` seen from each device concerned:** 16 B each, 8 KB for 498. A device that isn't on it has 0.

| Operation | What its list does |
|---|---|
| `Mute`, `Remove`, `SetPolicy` to *admins only* | **closes:** nothing above it is heard. So a device that is linked after a mute is muted, too |
| `Unmute`, `SetPolicy` to *all* | **opens:** only what is above it is heard again. What was written in between stays unheard for good, as HLD §10.4 has it |
| `SetRole` to member | closes, while the group is read-only. A `SetPolicy` that closes says nothing about somebody who was owner or admin by what it has seen |
| `Leave` | closes, and the one who leaves writes it. *So a goodbye that comes after the `Leave` is still shown.* Where two lists close, the lower one counts, so a later `Remove` ends it for somebody who names a counter that is too high |

- **An `Add` lifts no list.** While the group is read-only, the list of the `Remove` goes on for a member who is added again *(orch)*.
- **An `Add` of somebody who was out, and a promotion, have none.** What they wrote meanwhile is heard once they may write again. They could write it once more anyway.
- **A `Mute` with an end** stands until an `Unmute`, since no rule goes by the clock. The app of the one who muted writes that `Unmute` when the time comes; if it isn't on, the other admins' by rank, 10 min apart.
- A late message at or below its cut-off is shown. One above it is taken away again where it was shown before, and its writer's app says so.

### 6.6 The owner

- `TransferOwner` is signed with an owner's key of this group. It is kept in the account slot, so it takes the passphrase, as revoking a device does. So a thief with an unlocked phone can't make an offer. It has no effect before the new owner's `Accept`.
- **Before it the app says: "You can't take this back."** *(orch)* The passphrase protects from a thief, not from a mistake.
- **An open offer lasts 5 days, and the owner does nothing else meanwhile.** The offer says until when it's good, and D's app accepts it only until then. After 7 days the owner's app withdraws it by itself. *The two days between are for a yes that is still on its way (orch, 8204710261): else D's yes and the withdrawal could pass each other, some apps would get the one first and some the other, and an honest group would be split for good.* With the offer the device signs a second one, to the owner themself, and keeps it sealed with all own devices. To withdraw, any of them sends that one with an `Accept`: no passphrase. **If the owner wants to do something before that, the app asks: "You've offered the group to *D*. Take that back first?"** It then waits until the withdrawal has reached some members, D among them if D is on, and does the other thing after that. What another own device did meanwhile without knowing of the offer is written again. *All own devices send the same one,* so there is one withdrawal and not several.
  - *A thief who has the phone* can withdraw an offer with it, and nothing more: it ends a reign in which nothing was done since.
  - The app of the one who is offered the group takes no second offer once they own it.
  - *What stays:* D says yes while offline, and that yes travels for more than two days. Then apps can differ, and say so.
- **Two offers in one reign,** by an owner of before with a changed app, or by an honest one who taps on two devices: each app takes the `Accept` that it got first, and keeps to it. No rule on the operations alone can tell which was first (orch, 8199563602). The other choice, a fixed rule such as the lower hash, has everybody agree but lets an owner of before try hashes until they win. *That's question 12 in §13.*
  - If two apps took different ones, their `state_tag`s differ. The app then says: *"This group has two owners. Members see different ones."* A new group is the way out.
  - **A device that was off and gets both at once** has no first one of its own. It asks its other devices, then takes what most of the members say that were in before both offers (each says it with its heads, §5.5). Only those count, or an owner of before could make up members. With a tie the app asks its user, with both names. *Not tried.*

### 6.7 No checkpoints in M5b-1

*Orch, 8198191634, point 6.* 256 operations are 1.4 MB, and only open links make a log grow much, which come in M5b-2. The first draft's `Checkpoint` could let removed people in again, so M5b-2 needs another one: it may never undo a `Remove`, `Mute`, `Leave` or `Devices`, and takes the owner's key.

---

## 7. Members and devices come and go

### 7.1 Joining (point 5)

`Add` by somebody who may, for one of their contacts. The setting "who can add me" stays as HLD §10.5 has it.

- **Somebody whom the owner has removed may be added again by an admin** (question 11). The owner then gets a notice of its own, not a line among many: "*Ann* has added *Tom* again, whom you removed", with "Remove *Tom*" and "Remove both" beside it.
- **The welcome** is the state: for each account its id, role, manifest version and hash, its devices with the hashes of their keys, and an `ObjectRef` with anchors. 338 B each, **84 KB for 250 members in place of 8.4 MB.** It goes over a direct link, or lies at the adder's anchors, where the newcomer's own anchor fetches it: one stamp for the notice.
- **And the log without its keys and signatures,** since the newcomer has to judge operations that come late: about 270 B each, 135 KB for 500. With it go the hash of each one's key, and the order in which they came to the adder. Keys and signatures (5.4 KB each) follow in the background, by way of the own anchor.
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
| **… and was an admin** | the new device has a new key, so it's an admin only for those who have a session with it. The app tells the owner and the admins, and whoever may promotes the account once more. A new `Add` alone isn't enough *(orch)* | until then what it does as an admin has no effect at the others. It has one once they know the key |
| **… and was the owner,** with no other device left | nobody can promote an owner. So every member's app that sees a `Devices` of the owner's with an unknown key sets up a session by itself, within §5.3's limits, the admins first | the same |
| **Whoever has the 24 words** | the same: joins as a new device, reads from then on | every member sees "X has a new device", and X's other devices raise the alert of M5a §3.6 |
| **A member is away** for up to 30 days | mailboxes | — |
| **For longer** | contacts in the group or a door bring state and secret. What was written meanwhile comes from other members if it is less than 30 days old and the group has more than 24 devices | older messages are lost, and the app says that there is a gap |
| **The owner's account is lost** | HLD §10.4: the admins go on | no new owner |

---

## 8. Who learns what

| Part | A member | A removed member | A relay, a carrier, the DHT | The user's mailbox |
|---|---|---|---|---|
| **That there is a group** | yes | knew it | nothing by the tags. **By the time:** one that serves two members can notice it, and so can whoever runs many nodes of the DHT (§1.6). The user's own anchor sees that up to about 40 bundles leave at one moment, and to which tags. The provider of a member's line sees direct links between contacts that carry something together (§1.5) | that its owner is in a group with strangers, and how much comes. If it serves two members, by the time that they share one |
| **Who is in it** | every account id, name, role, the number and ids of the devices | as of the removal. Later ones only if a member tells | no | no |
| **What is written** | all from its joining on | all until each writer knows of the removal | no | no |
| **The user's address (IP)** | no, unless they are contacts (§1.5, rule 7) | no | the user's own anchors, as today | as today |
| **When the user is on** | yes, at the anchors that serve the tag; and by the acks | until the next change of the secret; for the three doors up to 180 days | the user's anchors, as today | as today |
| **Who did what** (operations) | yes | as of the removal | no | no |
| **A proof for outsiders** | none, of messages or operations | none | — | — |
| **That somebody blocked somebody** | no, except the blocked one (§5.1) | no | no | no |

*Not solved:* **who adds somebody can be a plain member in that one's name,** at those who have no session with them (layouts §4.3). **A writer with a changed app can say two things with one envelope:** give two members different chains and make one that opens differently under each. Both see a proper signature. The `message_id`s differ, so it shows as soon as somebody answers or the heads are compared *(orch)*. A member with a changed app can keep everything it could read, tell others, and keep back what it should pass on. A future quantum computer *in the hands of a member* could forge another member's messages in groups of more than 24 devices (HLD §10.3). The operations and the small groups are safe from that.

---

## 9. Group links, and writing to a member alone (M5b-2)

*The blocking design is decided and is being built as M5c (`docs/spec/M5c-blocking.md` on `claude/m5c` 97f676f3, 2026-12-30). M5b-2 stands on it.* As HLD §10.5, with these changes.

### 9.1 Each copy is a key

As M5c §3.1, with the same code (`invitekey.rs`, `door.rs`), as the Stand-in asks (8203159537):

- **A key secret is drawn with the link** (32 B) and goes with its seed to all admins' devices, and to no member.
- Whenever an owner or admin shares the link, their app writes a word of 16 B into it: a copy for somebody, or a public one. A member can pass on a copy that they got, and it stays that copy.
- The request carries the word. A made-up and a closed one get the same answer in the same time.
- **The `Add` says by which copy somebody came,** so all admins know: `link_id ‖ (the word's 4 plain bytes ^ keyed_hash(derive_key(GROUP_CAME, key secret), account_id)[..4])`. Members see by which link, as in HLD, and nothing of the copies, not even that two came by the same one.
- Somebody who is in uses up no further copy.

### 9.2 What closes

- **A `Remove` closes the copy by which that account came,** and every one if there are several. A `Leave` closes nothing. An admin reads the line of M5c §3.4 if others have come by it: "The link that *Ann* shared on *3 January* stops working. Send a new one?"
- **A public copy** isn't closed by a `Remove` alone. "Does this one keep coming back?" is a bit in the `Remove`, and from then on public copies lead through the door of M5c §3.4: 2 hours, a day, 12 days, 60 days.
- **It's worked out from the log, so all admins have the same door:** who came are the `Add`s by the link, the words are the standing `Remove`s, and "Open now" is an operation of its own (`OpenDoor`, owner and admins). The times are the operations' `at_ms`. **An operation is dated at least 1 ms after the latest one that it has seen** (layouts §4.1): the writer takes the larger of its clock and that *(Stand-in, 8219597625)*. *Otherwise an admin whose clock runs ahead dates a `Remove` some minutes ahead, and an honest `OpenDoor` after it counts for nothing.* So an admin can push the group's clock ahead by `PREKEY_FUTURE_SKEW` (10 min) and no further. An `Add` by hand lets somebody in again, and doesn't open their old copy.
- **The whole link closes when an admin is demoted, removed or leaves, or a device of an admin is revoked** (question 8). They know the seed and the key secret, could make copies, and could answer in the group's name with a false group. New prekeys don't help (M5a V5). The app offers to share a new one.
- With *approval required* (HLD's default) an admin sees each request that comes with an open copy, and the door isn't asked.

A request is answered by one admin device, by rank, 10 min apart, so two don't both answer. If they do, two `Add`s of the same account are one. `max_uses` is counted in the order of §6.3, so all agree. `joins_per_hour` is kept by each admin's app and can't be checked by others.

*What it can't do:* the removed person comes in again by every other copy that they get, and by any member while members may add. *Not taken from M5c:* the list of used-up devices (§3.2 there), since its marks would go to all admins and not to one person.

### 9.3 A member writes to V alone

M5c has "a common group" as a way to reach somebody, and needs to know **that a request comes by one, and by which** (8203159537).

- A member session (§5.1) takes one thing more: **a contact request that names the group** (`group_ref`), as M1a §6 has it otherwise. It opens nothing else: no message, call or key set before V has answered, and all of M5c §3.7 holds.
- **V's device doesn't take their word for it.** The session is with a device of that account by its manifest, and account and V are both in that group by V's own log. Else the request ends as every claim does.
- For M5c's door the way is `Way::Group(group_id)`. **Counted are all groups that both are in at that moment,** not only the one that is named, or somebody could name one after another. The request is let in if one of them isn't closed. **It takes this way only if V has never written to that account** *(Stand-in)*: whoever V knows already needs no way. V reads the named one: "*Tom*, from *Climbing*".
- **"This is Tom" works on a member as on a contact.** The account is blocked and told, and its messages in the group are folded in V's app (HLD §5.6). Nobody loses their place in the group by it.
- *Price:* one word of V's closes every group that V shares with that account, for all who are strangers to V there, until V writes to them or says "Let members write to me again".

---

## 10. Storage, wire and constants

- **The rules of §6.3 are worked out once for a batch of operations,** not for each one that comes, and not on the engine's own thread: 0.6 s in the cloud for the worst log is several seconds on a slow phone *(orch)*.
- **`hp-group`:** pure, `step(state, input) -> (state, outputs)`: the log, the rules of §6.3, the arcs of §1.5, chains, cut-offs. No clock, network or files.
- **Main database, migration 10** (layouts §6; 9 is M5c's): groups, operations, members and their devices, own and others' chains (sealed), who has which chain, secrets and door keys (sealed), kept envelopes, cut-offs, who took each reign first. `conversation.kind = 2`; reading, the graph, edits and reactions use the tables of 1:1 chats.
- **Wire: `docs/spec/M5b-layouts.md`,** with the numbers from orch's table (`docs/wire-numbers.md`): envelope `0x17`, cover kinds 6 and 7, `dtype 0x06`, content types `0x0D`, `0x0E` and `0x28` to `0x2F`, 17 kinds of operations, objects, channel `0x06` between linked members, sync ops, records for a device link, one backup section. Each with golden vectors, a fuzz target and the Python reference.
- **New constants, none in HLD §17 but the first two, if the owner wants them there:** `GROUPS_MAX` 20, and 50 once it's shown that relays carry it (§3.2), `GROUP_PAIRWISE_MAX` 24 (back at 16), `GROUP_PARTS` 24 or 8, `GROUP_HAND_WAIT` 4.5 s, `GROUP_SHARE_WAIT` 1 s, `GROUP_SERVED_WAIT` 15 s, `GROUP_LOOK_AGAIN` 1, 5 and 15 s, `GROUP_ARC_DEVICES` 24, `GROUP_HELP_COPIES` 48 (or 96, §1.5), `GROUP_HELP_RATE` 96 a minute and 8 more for each message in it, `GROUP_ARC_FOR` 5 min, `GROUP_SETUP_WAIT` 10 min, `GROUP_SETUPS_DAY` 30, `GROUP_RATE` 60 in 10 min and 1 000 a day, `GROUP_BLIND` 10 in 10 min, `GROUP_KEEP` 30 days and 16 MiB, `GROUP_DOORS` 3 and 90 days, `GROUP_OFFER_FOR` 5 days and `GROUP_OFFER_BACK` 7 days, `GROUP_PARTS_MAX` 8, `GROUP_SKIP_MAX` 1 000, `GROUP_OP_MAX` 40 KB, `GROUP_OBJECT_HOLD` 3 days, `ANCHOR_CLIENT_TAGS_MAX` 128 (was 64).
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
| G1 | 5, 30 and 250 members in `hp-sim` with anchors, a third on, by way of the own anchor, both holds in it, 2 and 4 contacts for each member | anybody who is on writes, 1 in 10 wrongly believed to be on. In the median run 95 % of those who are on have a message, with 4 contacts, within 1 / 4 / **7 s** at the S24's rates and 1 / 5 / **10 s** at the slow end of 2018; with 2 contacts 3 / 5 / **10 s** and 4 / 7 / **15 s**. *The numbers for 250 are drawn anew (orch, 8219585102; the Stand-in agrees). Before they were 5 / 8 and 8 / 12 s, from runs in which the member with the most contacts wrote (§1.2). **These stay as what we want to reach:** a look after 1 s and known anchors come close (§1.7).* **And after an hour without a message:** the report gives the times |
| G2 | The same; a tap at every relay, mailbox and DHT node | by the tags alone none can tie two to one group, and no tag has more announcers than an ordinary one. *By the time:* the report says how many pairs stand out after a day, with 5, 20 and 200 messages (§1.6) |
| G3 | A fifth of the members take arcs and serve nobody. One contact of the writer takes every arc and serves nobody, 250 members | nobody lacks a message for more than 6 h ⚑ after coming on. In the second case 95 % have it within 30 s ⚑ |
| G3b | A member sends somebody's message to all, each time with nearly the whole ring, and does it for every message of a lively group | with both caps nobody makes more than `GROUP_HELP_COPIES` stamps for one message that isn't theirs, nor more than `GROUP_HELP_RATE` in a minute, and honest groups lose nothing by the caps, at 5, 20 and 60 messages a minute. Every second message attacked: the others come within 22 s at the slow end of 2018 |
| G4 | A day with 249 strangers, one of whom announces a relay of theirs under everybody's tags, and writes operations and manifests that name it: no address of the user's reaches one of them; a list of every place that opens a link | none |
| G5 | One member writes 10 000 messages in an hour | the 1:1 messages in the others' mailboxes are all there |
| **The log** | | |
| G6 | 250 members, partitions, random operations | the same state on every device |
| G7 | H1 to H10 of §6.4, the attacks on the first draft, and random histories | as §6.3 says, the same in Rust and in the reference, each built from the text alone |
| G8 | HLD §10.4's table, each row for each role and with a second device | as in the table |
| G9 | 5 000 operations with 500 branches | 1 s ⚑ on the S24, 5 s ⚑ at the slow end of 2018 |
| G9b | The reference's findings: a revoked phone offers; two offers to one account, in each order; a full group and a member's old `Add`; an offer accepted after its withdrawal | as §6.3 and §6.4 say |
| G9c | An admin or member adds somebody, new or in already, the owner too, also dated back, and signs with that join key for devices of their own. The person then becomes an admin, or the owner. An owner of before offers the group to today's owner once more, with keys of their own | nothing that is signed so counts as an admin's or owner's anywhere, the person's own go on counting everywhere, and with sessions all have the same state |
| G9e | A copy of an operation with another key or another join key and signatures that hold comes first; an envelope with a wrong signature under the right key comes first | the real one comes in and counts as always |
| G9d | An offer accepted in its last minute, over 2 days of partition; withdrawn after 7 days, and because the owner does something else | one owner everywhere |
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

| **Relays** | | |
| G18 | Relays in `hp-sim` whose clients have 0, 20 and 50 groups, with 1 in 5, 1 in 10 and 1 in 20 devices a relay: announces, bytes a day, clients turned away, the time until a new tag is found, also at midnight | the report says from how many relays on 50 groups can be allowed. Nobody is without an anchor with 20 ⚑ |

M5b-2 has HLD §16's tests of group links beside these, and:
- a removed person with new accounts tries every copy they have, for a year; the door against M5c's `rule.py`; three admins who hear of things in different orders have the same door;
- a member shows an outsider the log: no word can be made from it, and no two `Add`s can be tied to one copy;
- a request by a group that V isn't in, that the sender has left, or that names one of several, one after another.

---

## 12. Building it, by several helpers at once

**The owner left the approval to orch and the Stand-in (2026-12-30), and both have said yes** (8205259894, 8219585102; 8219597625). All rounds may be built, in this order. **What still waits:** the last part of piece 2 (5(f), 6(c), the lists), for the reference's word on three sentences of layouts §4.3, marked there; whatever raises `SYNC_VERSION`, `DEVLINK_VERSION` or the backup's version, for M5c's piece 2, which goes first; and `main`, for train 5. Piece 1 has `S` (2712cc09) and takes up §9's rows now.

| | Piece | Where | Needs first | Reviewed by |
|---|---|---|---|---|
| **S** | **`hp-sim` with anchors,** a DHT and stamps: G1 to G3 for (e) and (f), the relays (G18) | `hp-sim` alone | nothing | orch |
| **R** | **The reference** from the texts alone: §6.3 of this draft, then the layouts with vectors | `orch/ref-sessions` | nothing | – (orch's implementor) |
| **1** | **The wire:** all of the layouts, labels, constants, vectors, fuzz targets | `hp-wire` (new files), `hp-crypto` labels | the approval | orch |
| **2** | **The log:** §6.3, states and tags, whose key it is, cut-offs. Pure | new crate `hp-group`, `log/` | the approval. It begins with its own types and takes piece 1's when they stand | orch, against R |
| **3** | **Passing on:** arcs, sharing, "took" and "served", rounds, rates. Pure, with a small driver for tests | `hp-group`, `pass/` | the approval; the numbers of S for its constants | orch |
| **4** | **Chains:** sender keys, hints, skipped keys, who has which, when a new one is due | `hp-group`, `chain/` | 1 | orch |
| **5** | **The store:** migration 10, one transaction for an operation and what follows; the state made anew | `hp-store` | 1, 2; M5c's migration 9 | the lead |
| **6** | **Sessions with members:** `0x06`, `Hello`, member sessions and what they refuse, setups by the reader with their limits, cover kinds 6 and 7, acks of `0x17` | `hp-session`, `hp-identity` | 1 | orch |
| **7** | **The way:** group tags at anchors and out of the filter, one anchor for each group, all relays of a tag, objects, mailbox keys and the groups' share, channel `0x06`. **With it G4, the most important test of all** *(orch)* | `hp-net`, `hp-route` | 1; train 5's "take it there" and the announcing | orch |
| **8** | **Groups up to 24 devices, end to end:** create, add, write, leave, remove, roles, mute, transfer, secret changes, `hp-cli` | `hp-node` `engine/group/`, `hp-api`, `hp-cli` | 2, 5, 6, 7 | orch, the lead |
| **9** | **Bigger groups:** the notice of a writer, arcs in the engine, asking for what is missing, doors, coming back after 40 days | `engine/group/big.rs`, `door.rs` | 3, 4, 8 | orch |
| **10** | **Own devices:** linking, revoking, moving, sync ops, backup, restore, for groups | `hp-identity`, `engine/group/own.rs` | 5, 8; M5c's piece 2 (the same files) | the lead |
| **11** | **Links and requests (§9)** | `hp-group` `link/`, `engine/group/link.rs` | 8; M5c's pieces 1, 2 and 4 | the Stand-in, orch |
| **12** | **Attacks and networks:** changed apps in `hp-netsim`, G2 to G5, G10 to G16, crash points | `hp-netsim`, tests | grows with 8 to 11 | orch |
| **13** | **The end:** the Linux and Windows gates, the phone (G17), the report, HLD (§0), HANDOFF, README | – | all | orch, the Stand-in for the phone |

**Which go beside each other**

| Round | At once | Helpers |
|---|---|---|
| 1, nearly through | S, R, 1, 2, 3 | 4, and orch's implementor |
| 2, now | 4, 5, 6, 7 | 4 |
| 3 | 8 | 2: one for the engine, one for `hp-api` and `hp-cli` |
| 4 | 9, 10, 11, 12 | 4 |
| 5 | 13 | 1 |

- **One branch for each piece,** on `claude/m5b`, which the groups helper keeps and joins. It begins on `orch/train-5` and takes `main` in as trains land.
- **No two pieces of a round touch the same file,** but for `lib.rs` lists and `Cargo.toml`. The engine gets a module for each piece and one line in `engine.rs`.
- **Piece 8 comes before 9 on purpose:** most groups are small, and it uses what M5a has built. After it, groups of up to 12 people work, and can be tried by people.
- **What can hold it up:** "take it there" of train 5 (pieces 7 and 8), and M5c's piece 2, whose store and versions come first (5 and 10). If M5c is late, M5b takes the lower numbers and M5c moves up.
- Every piece brings its own tests from §11 and says what it didn't run. `tools/privacy-check.py` runs before each push.

### 12.1 Who builds what, and who is in `engine.rs`

*Asked for by orch (8219626856): `engine.rs` is where everything meets, and most clashes of three trains were there.*

| Piece | Who | Works in | Begins |
|---|---|---|---|
| 1, the rest: §9's rows (`S` is there) | wire helper | `hp-wire` `group*.rs` | now |
| 2, the rest: 5(f), 6(c), lists | log helper | `hp-group` `log/` | with the reference's word |
| 3, the caps, its two holes | passing-on helper | `hp-group` `pass/` | now |
| S, again with both caps | simulator helper | `hp-sim` | now |
| 4, chains | passing-on helper, after 3 | `hp-group` `chain/` | after 3 |
| 5, the store | log helper, after 2 | `hp-store`, a new file | after 2. Its migration is written as 10 and joined after M5c's 9 |
| 6, sessions with members | wire helper, after 1 | `hp-session`, `hp-identity`, new files | after 1. It raises no version; what needs one is piece 10 |
| 7, the way | announcing helper or lead | `hp-net` `node/`, `hp-route` | once train 5's join is green |
| 8 to 13 | as §12 says, named when round 2 is through | `engine/group/` | after 5, 6 and 7 |

**The rules for `engine.rs`**
1. **One at a time, for the whole project and not only for groups.** Whoever has it says so on issue #1, and whoever is done names the commit. The next one starts from that commit.
2. **Until train 5 is on `main` it's the lead's,** with the join and the cures that still go into it.
3. **No piece of round 2 touches it.** What 5, 6 and 7 need from the engine is a function, a command or an event that a test calls until piece 8.
4. **In groups piece 8 goes first and alone.** It puts in all hooks that 9 to 11 need as calls into `engine/group/`, empty ones where there's nothing yet. So these three can work beside each other without touching the file.
5. **In between are M5c's pieces that need it** (the Stand-in's 4, with faults 8 and 15, and piece 6 of the first contact helper). *They're ready sooner than piece 8, so they go before it.*

---

## 13. The questions, all decided

**The owner decided the first and left 2 to 12 to orch and the Stand-in (2026-12-30). Both said yes to all of them** (8203037904, 8203159537), so each stands as picked, with these remarks:
- **4:** the app says before it: "You can't take this back." (§6.6)
- **7:** a deviation from HLD §6.5 (§0, W12).
- **9:** 50 groups only once it's shown that relays can carry them (§3.2). It begins with 20.
- **11:** the owner sees it at once, in words of its own (§7.1).
- **12:** the Stand-in looked for something better, a transfer that is final once more than half of the admins have signed it. Small groups have no admins, and it makes an honest one wait.

| # | Question | Pick and why |
|---|---|---|
| **1** | **Should groups be hidden from outsiders, though that is slower?** | **Decided by the owner, 2026-12-30: hidden, and as fast as that allows.** §1.2 has what was found. What stays visible is in §1.6 and §8 |
| 2 | **Two kinds of encryption by size?** Up to 24 devices (about 12 people) exactly what 1:1 chats have. Above that one key for each writer, as other messengers do. | **Yes.** The strongest where it's possible. It's more to build and to test |
| 3 | **Should nobody be able to prove to outsiders that somebody was in a group or did something there?** | **Nobody can,** as in 1:1 chats. It costs some more data for each change in the group |
| 4 | **Should giving the group to a new owner need the passphrase, and the new owner's yes?** | **Yes.** Otherwise a stolen, unlocked phone is enough to give it away |
| 5 | **An admin is removed while they are offline, and meanwhile let people in. Does that count?** | **No, it is undone,** and these people wait as requests that another admin can take with one tap. Otherwise a removed admin can go on for ever |
| 6 | **Somebody leaves by themself. Must they be shut out in the same second?** | **Within an hour.** Somebody who is *removed* is shut out at once. Otherwise joining and leaving again and again keeps all phones busy |
| 7 | **"Delivered" and "read" in big groups?** 250 receipts for each message are 250 times the traffic. | **Only up to 24 devices.** Above that only "sent" |
| 8 | **Does a group's invite link close when an admin is removed?** It then has to be shared anew. (Second half) | **Yes,** as was decided for lost devices |
| 9 | **The numbers:** at most 50 groups for each account, and the targets marked ⚑ in §11 | **As proposed.** Both can be raised once they are measured |
| 10 | **On the same Wi-Fi without internet, members who aren't contacts don't find each other** until Bluetooth comes (M6). Is that all right? | **Yes.** Otherwise everybody on that Wi-Fi could test who belongs to a group |
| **11** | **The owner has removed somebody. May an admin who knows that add them again?** | **Yes,** as in other messengers. The owner sees who did it, and can remove both |
| **12** | **Two transfers at the same moment,** by a cheating owner of before, or by an honest one on two devices. Either each app keeps the one that it got first: nobody can take a group back later, but if apps got different ones first, the group stays split, and the app says so. Or a fixed rule decides: all agree always, but an owner of before can take the group back at any time. | **Each app keeps the first.** A split is rare and is seen; a group that is taken back isn't |

*A new account of a blocked person in a common group* is answered by M5c and §9.3.

## 14. For orch

*Answered:* 8198191634 (where the anchors go, no mark in `Register`, a key for each pair) and 8202375192 (*settled*, the final `Leave`, the majority, the limits of §5.3). The reference builds §6.3 from the text alone now.

*Answered in 8202812478:* sharing over links is good, with "served" and the word on an arc's size (both in §1.5); 24 parts, with one anchor for each group; both holds stay, and are looked at again with the mixnet (M8).

*Answered in 8203037904 and 8203560839:* questions 2 to 12, and §6.3 with five sentences and five gaps, all worked in.

*Answered in 8204710261:* the starts of a reign as they are now; the withdrawal, with 5 and 7 days (§6.6); 20 groups to begin with; the announcing goes into train 5.

*Answered in 8205002938 and 8205053248:* §6.3, with nothing more against it, and the layouts with four breaks, all closed.

*Answered in 8205259894, 8205264498, 8205272847 and 8205331934:* the approval, round 1, the key rule and 24 open spots in the layouts, all worked in.

*Answered in 8217466793, 8217531303 and 8217539445:* the key rule as the eighth draft changed it, what of pieces S and 3 goes in, and two holes of the same kind, a copy that comes first.

*Answered in 8218274392, 8218446351 and 8219490082:* the order of pruning, §4.3 with its six sentences, a demotion with keys in 5(f), and what "the first" means, all in.

*Answered in 8219585102 and 8219626856:* the targets, both caps, change 3, the look after 1 s; rounds 2 and later; the Stand-in's two sentences, with a limit on the first.

**Two holes in §1.5 that piece 3 found, being measured:** a device that takes an arc by way of relays and does nothing is only acked, so without contacts 5 % go without until §5.5 finds it, and a phone that the system stops right after its ack does the same. *If that takes more than 10 min in the median, the ack has to say more (orch).* And where only 10 devices write, they carry everything, since the readers have sessions with them alone. *Being tried: each device keeps sessions with 8 members drawn at random, too, set up at leisure (orch).*

**Open:** three sentences in §4.3 (marked in rule 1, two at the last row, and in rule 4) in the reference's model, which lets the stolen phone's act through as it stands; its vectors with the new hash; 48 or 96 copies; how often anchors change (one line in the log of the friend test).

**For the Stand-in:** §9.3 is as you said. The 200 lookups, with a second try after 1 and 10 s, decide what the look after 1 s is worth.
