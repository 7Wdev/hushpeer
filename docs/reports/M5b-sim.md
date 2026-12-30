# M5b, piece S: groups in `hp-sim`

Cloud helper, 2026-12-30, for review by orch. Against `docs/spec/M5b-groups.md` at 6be4e738; "The second round" has the rules as orch decided them (issue #1, 8217466793). No product code. Run on Linux, release build.

**A correction of the first version (49d79eb5): the times were too good.** Device 0 wrote every message, the group's first member. Whoever joins is the contact of somebody who is in, so the first member has the most contacts and links. Now anybody who is on writes, drawn. With 250 members that takes 1.4 to 2.5 s more, and in a quiet group up to twice as long. `speed.py`, from which the targets come, and the driver of `claude/m5b-pass-on` let the first member write as well.

**In short**
- **Speed (G1): 7 of the 12 targets hold, 5 don't.** All four for 250 members are missed by 1 to 2 s, before and after orch's changes, and so is 30 members with 2 contacts at the slow end of 2018.
- **In a quiet group it's worse.** After an hour without messages a writer believes 1 or 2 of 499 devices to be on. At the slow end it then takes 71 s with 2 contacts each and 29 s with 4. With change 3 it's 30 and 15 s.
- **Arcs as a weapon:** a cap of 96 stamps for one message costs honest groups nothing, 48 costs a quiet group up to 0.6 % of its devices. A cap for a minute has to grow with the group's messages.
- **What a relay pays to announce tags is about 5 times the spec's number:** some 10 GB a day for 2 000 tags, not 1.8.
- **The DHT does show something.** Whoever runs 1 in 100 of its nodes has 75 to 94 % of a group's tags in one heap after 5 messages. An anchor that remembers for a day where a tag led doesn't change that.
- **The 6 h of G3 don't hold** with the heads as written, and do with two small changes.
- **20 groups are possible with 1 relay in 10 devices** (G18), if anchors keep room for midnight. 50 aren't at 1 in 20.

## What was built

| Where | What |
|---|---|
| `crates/hp-sim/src/groups/pass.rs` | One message by §1.5: arcs, sharing over links, "took", "served", second round, stamps, each relay's hold and token bucket (from `hp-wire`), lookups, dials |
| `groups/dht.rs` | What a lookup and an announce cost, by the rules of the DHT library in use |
| `groups/load.rs` | Relays with clients, tags and announces, and midnight |
| `groups/see.rs`, `groups/quiet.rs` | What relays and DHT nodes can tie together; the heads of §5.5 |
| `tests/groups.rs` | 21 tests |
| `spikes/dht-cost/` | Counts what the real library sends, on loopback only |

```
cargo test --release -p hp-sim
hp-sim groups g1|g1b|g1c|g2|g3|g18|dht [--runs N]
hp-sim groups decided|writers|few|cheat|lively|memory [--runs N]
```

The seeds are 1 to N, and the same seed gives the same run. Here: G1 200 runs, G1b 100, G2 20 groups, G3 100 runs and 1 000 groups for the heads, G18 5 seeds of 20 000 devices, 200 for the tags of a new client. The second round: 200 runs for G1 and G3, 100 for the reading of change 3, 40 for the cheat, 20 groups for the memory, 4 for the lively group. Each takes a few minutes at most.

## G1: how long a message takes

Seconds until 95 % of those who are on have it, S24 / slow end of 2018, the median run. A third is on, 1 in 10 wrongly believed on, 3 of 40 lookups find nothing.

| | 5 members | 30 members | 250 members |
|---|---|---|---|
| **The spec,** 2 contacts each | 2.8 / 3.3 | 4.7 / **8.6** | **9.2 / 14.0** |
| Target | 3 / 4 | 5 / 7 | 8 / 12 |
| With changes 1 and 2 | 2.8 / 3.2 | 4.5 / **7.7** | **8.5 / 13.2** |
| **The spec,** 4 contacts each | 0.3 / 0.3 | 3.7 / 4.8 | **6.3 / 9.4** |
| Target | 1 / 1 | 4 / 5 | 5 / 8 |
| With changes 1 and 2 | 0.3 / 0.3 | 3.7 / 4.7 | **5.7 / 9.1** |

- *With the first member as the writer* it's 7.8 / 11.5 and 4.7 / 8.0 s for 250 members, within about a second of `speed.py`, which shares no code with this. So the models agree, and the question was the wrong one.
- Without contacts who writes doesn't matter: 13.8 / 21.6 s for 250 members, with the changes 12.7 / 20.1. There's no target for that.
- If the anchor didn't look again, 0.5 to 1.7 % of 250 with contacts, and 4 to 6 % without, would never get it. `GROUP_LOOK_AGAIN` cures that.

**Change 1: look again after 1 s, not 5 s.** 19 of 20 lookups that find something do so within 0.4 s (`docs/spikes/dht-punch.md`).

**Change 2: say "served" after those believed to be on are through,** not after the second round. At the slow end the second round lasts longer than `GROUP_SERVED_WAIT` (15 s), so the giver shares the arc out again for nothing. Stamps for each device, 250 members: 2.0 to 1.5 with 2 contacts, 1.9 to 1.3 with 4.

### G1b: who is believed to be on

The targets take it that 1 in 10 beliefs is wrong. By the rule itself, *a sign in the last hour*, 250 members, with changes 1 and 2:

| Messages in the hour before | The writer believes on | 2 contacts | 4 contacts |
|---|---|---|---|
| 0 | 1 or 2 of 499 | 18.2 / **71** | 7.8 / **29** |
| 8 | 15 to 17 | 9.2 / 15.3 | 6.8 / 9.8 |
| 40 | 71 to 80 | 8.2 / 12.4 | 6.2 / 8.8 |

- In a quiet group the writer makes 170 to 250 stamps itself. One quiet run in 20 takes 50 / 180 s with 2 contacts.
- **The spec doesn't say what happens with fewer believed on than `GROUP_PARTS`.** I took as many arcs as there are such devices.
- **With exactly one believed on the rule loses the message for everybody.** The one arc is then the whole ring, `from = to`, and that's the empty arc (layouts §2.2). My own first version did just that. The ring has to be cut in two at least. *Piece 3 needs a test for it.*
- **Change 3:** with fewer than `GROUP_PARTS` believed on, cut by all devices and give each arc to one drawn from it. A quiet group then takes 18 / 30 s with 2 contacts and 9 / 16 s with 4. *Which "fewer" is meant matters, see the second round.*
- *Tried beside it and not proposed:* a relay that answers "my client is away". It brings 12.5 / 22.6 s with 2 contacts. A relay can't tell a group's tag from any other, so whoever knows a tag could test at any moment whether somebody is on (the groups helper).

## G2: what others learn

| | 5 members | 30 | 250 |
|---|---|---|---|
| Devices of the group that one relay serves, at most, 2 000 relays (50 relays) | 1 (2) | 2 (7) | 5 (37) |
| Tags that the own anchor sees for one message, at most | 9 | 40 | 82 |
| Share of the group's tags that it knows after 20 messages | 88 % | 64 % | 13 % |
| The busiest relay carries for one message | 0.4 MB | 1.6 MB | 3.4 MB |

- **By the tags** nothing ties two devices together, as the spec says. *But the busiest relay is the writer's own anchor or a helper's, and §1.2's table gives it 8 KB.* Most of it is dialling other relays, 12 datagrams each time.
- **By the time,** pairs of one group at one relay that stand out after a day: with 2 000 relays and 30 or 250 members 0 to 9 % with 1 to 3 messages, 94 to 99 % with 5, and all with 20. With 5 members it takes more, 3 of 5 pairs at 20 messages. Strangers never. *That is orch's result again.*
- **By the lookups (new).** The own anchor looks up many tags of a group within a second or two, and each lookup asks some 150 nodes. Whoever runs some of these nodes puts tags together that were asked for at the same moments, again and again. Share of a group's tags that end in one heap:

| Who watches | after 5 messages | after 20 | after 20, if 9 in 10 anchors are known without a lookup |
|---|---|---|---|
| 1 in 100 of the DHT's nodes | 75 / 94 / 92 % | 97 / 100 / 100 % | 13 / 6 / 2 % |
| 1 in 1 000 | 10 / 3 / 1 % | 16 / 10 / 3 % | 10 / 2 / 0 % |

  *(5 / 30 / 250 members. One tag alone is 10 / 2 / 0 %.)* The heap for 250 members also holds 53 to 213 foreign tags. It shows no member's address or name, but that these tags are a group, and roughly its size. So §1.2 and §1.6 shouldn't say that the DHT shows nothing.
- **Change 4:** members tell each other their anchors inside the group now, and not "later" (§3.2). It has to be nearly all members, also those who only read:

| Anchors known, of the members that are looked for | 1 in 100 nodes, after 20 messages | 95 % have it, 250 members with 2 contacts |
|---|---|---|
| none | 97 / 100 / 100 % | 8.5 / 13.2 s |
| 1 in 10, as if only a few who write were known | 97 / 100 / 100 % | 8.4 / 13.2 s |
| half | 84 / 98 / 94 % | 8.2 / 12.7 s |
| 9 in 10 | 13 / 6 / 2 % | 7.9 / 12.5 s |

  *Price, not worked out:* 50 B for each anchor in a message, so 100 of its 262 B for two, or an object of its own to everybody whenever anchors change. How often they change hasn't been measured, and that decides it.

## G3: members who do nothing

250 members, with changes 1 and 2.

| | 95 % have it after | Never, by this way |
|---|---|---|
| A contact of the writer takes every arc | 20 to 26 s (target 30) | 0.0 to 0.2 % |
| The same, and it lies that it has served | not reached | 12 % with 4 contacts, 20 % with 2 |
| 1 in 5 takes arcs and does nothing | 9 to 29 s | 1.0 to 4.5 % |
| 1 in 5 does that and lies | 9 s with 4 contacts on an S24, else not reached | 5 to 11 % |

Those left out wait for the heads (§5.5). How many wait more than 6 h *while on*, in a group where nobody writes any more, if 1 in 20 lack the message:

| Heads to 2 members | Devices always on | On for 8 h at a time |
|---|---|---|
| every 6 h, only the one that is told answers | **52 %** | 25 % |
| every 6 h, both say what the other lacks | 24 % | 7 % |
| **every 6 h, both, 4 in 5 to somebody with a recent sign** | **0.4 %** (3 % if a fifth answer nothing) | 0.1 % |
| every hour, both | 0.0 % (0.1 %) | 0.0 % |

**Change 5:** both sides answer, and the heads go to members of whom there was a sign lately. Two members drawn from all are mostly off.

## G18: relays

**What announcing costs,** for a DHT of 3.7 million nodes, 1 in 5 silent: 321 datagrams and **71 KB** for each announce, 62 KB for a lookup. *The spec took 24 questions and 12 KB.* The library asks the 20 closest nodes at once, not 3. I counted it in networks of 200 to 2 000 real nodes on loopback: 30 to 49 KB if all answer at once, 37 to 72 KB if answers come late, and the model lies between the two.

20 000 devices with 3 anchors each:

| One relay for every | Groups | Clients | For announcing, a day | At midnight, no place for |
|---|---|---|---|---|
| 10 devices | none | 27 | 2.0 GB | 0 % of the new tags |
| 10 | 20 | 27 | 4.8 GB | 2 %, with room kept 0 % |
| 10 | 50 | 27 | 9.1 GB | **88 %** |
| 10, room kept | 50 | 16 | 5.5 GB | 0 %, but each device has 1 or 2 anchors only |
| 20 | none | 57 | 4.1 GB | 0 % |
| 20 | 20 | 57 | 10.0 GB | **99 %** |
| 20, room kept | 20 | 34 | 6.1 GB | 0 %; 21 % have 1 anchor, 79 % have 2 |
| 20, room kept | 50 | 16 | 5.5 GB | 0 %, but **16 % have no anchor** |

- **G18's target holds:** nobody is without an anchor with 20 groups. *But at 1 in 20 only if anchors keep room.* Otherwise they are full of yesterday's tags for 2 h, and nearly every device can't be found under one of its new ones.
- **Even without groups announcing costs 2 to 4 GB a day,** more than `RELAY_DAILY_CAP` (2 GB) lets a relay carry for others.
- **Change 6:** an anchor takes no client for whose tags of tomorrow it has no place. And each announce starts from the nodes that took the last one: 17 KB in place of 71. *The library can't do that yet,* since it uses old nodes only while their tokens hold.
- **`GROUPS_MAX` 20 is right to begin with, and 50 isn't,** unless about 1 device in 5 is a relay.

**Until a new client's last tag can be found** (for train 5), median and 1 in 20:

| | One announce at a time | 16 at once | 32 at once |
|---|---|---|---|
| 34 tags | 131 / 160 s | 16 / 21 s | 16 / 17 s |
| 64 tags | 245 / 283 s | **21 / 28 s** | 17 / 21 s |
| Midnight, 37 clients with 23 new tags | 54 min | 3.5 min | 1.9 min |

16 at once open some 1 600 questions at the same moment, which a home router may not like. *Not tried on one.*

## The second round: the rules as orch decided them

"Look again" after 5 s, "served" for those believed on and for each part of an arc, change 3, an arc good for 5 min, and nobody sent the same message twice by one device (`Config::decided`). 250 members, S24 / slow end of 2018.

| | 2 contacts | 4 contacts |
|---|---|---|
| Target | 8 / 12 s | 5 / 8 s |
| 1 in 10 wrongly believed on | **9.4 / 14.1** | **6.2 / 9.4** |
| 40 messages in the hour before | 8.5 / 13.6 | 6.5 / 9.5 |
| 8 messages | 12.0 / 15.8 | 7.9 / 10.2 |
| None: a quiet group | **18.0 / 30.3** | **8.5 / 15.2** |
| 1 in 20 takes arcs and does nothing | 10.3 / 15.9 | 6.9 / 10.3 |
| A contact takes every arc (target 30) | 22.7 / 26.8 | 19.6 / 23.5 |

- **Stamps are fewer, times aren't better.** For each device 1.1 to 1.4 in place of 1.2 to 2.0, and with 1 in 20 that do nothing 1.1 to 1.3 in place of 1.2 to 1.7. Smaller groups are as before: 5 members hold all targets, 30 all but one (8.7 s in place of 7).
- **Change 3 has two readings, and the difference is big.** If a device asks how many it believes on *in the arc* that it has to cut, helpers with small arcs nearly always come out below `GROUP_PARTS`, and a busy group pays 8 to 20 % more stamps. **It should ask *in the whole group*.** Then a busy group doesn't notice the rule, and the quiet one is as fast.
- *Tried for the missed targets:* whoever shares over links keeps `GROUP_PARTS` devices at most for itself and gives the rest away. With 4 contacts that's 4.9 / 8.3 s in place of 6.2 / 9.4. With 2 contacts it's 9.7 / 15.6, so worse, and it costs up to 60 % more stamps. Not proposed. *Looking again after 1 s* gives 0.3 to 0.8 s, and nearly all anchors known another 0.5 to 0.7. Both together leave 250 members at 7.9 / 12.5 and 5.2 / 8.4 s, about at the targets.

### Arcs as a weapon

One member sends each message on to everybody who is on, each time with nearly the whole ring. Stamps of each device *that is on* for one message of somebody else (the report on piece 3 counts all devices, so its numbers are a third of these):

| Cap for one message | Honest group: mean, most | What the cap costs it | With the cheat: mean |
|---|---|---|---|
| none | 3 to 4, 149 | | 77 to 336 |
| **96** | 96 | **nothing in any run** | 77 to 96 |
| 48 | 48 | busy up to 0.1 % without the message, quiet up to 0.6 %, and 18 s become 23 | 48 |
| 24 | 24 | quiet up to 6.5 % without it | 22 to 24 |

**A cap for a minute can't be a fixed number.** In an honest group a device makes 4 to 5 stamps in its busiest minute for each message that comes in it, and 1 device in 100 makes 8 to 25. So what's harmless with 60 messages a minute is no limit with 5. What is above the cap waits here, as long as the arc is good. 2 contacts, S24, 96 for one message:

| Messages a minute | Cap for a minute | Honest: stamps in the busiest minute, median and 1 in 100 | Honest: 95 % after, median and 1 in 20 | Cheat: stamps, median |
|---|---|---|---|---|
| 5 | none | 23, 122 | 9.3, 12.7 s | not run |
| 5 | 240 | 23, 122 | 9.3, 12.7 s | 265 |
| 5 | 96 and 4 a message | 23, 120 | 9.6, 20.7 s | 146 |
| 5 | **96 and 8 a message** | 23, 122 | 9.1, 12.6 s | **181** |
| 20 | none | 85, 202 | 9.8, 12.8 s | not run |
| 20 | 240 | 86, 206 | 10.0, 12.8 s | 326 |
| 20 | 96 and 4 a message | 87, 196 | 9.9, 12.8 s | 282 |
| 20 | **96 and 8 a message** | 85, 202 | 10.0, 12.8 s | **470** |
| 60 | none | 233, 470 | 9.7, 12.6 s | not run |
| 60 | 240 | 238, 277 | **12.5, 30.8 s** | not run |
| 60 | 96 and 4 a message | 233, 390 | 10.4, 14.5 s | not run |
| 60 | **96 and 8 a message** | 233, 470 | 9.7, 12.6 s | not run |

- **I'd take 96 for one message, and in a minute 96 and 8 more for each message that came in it.** Honest groups don't notice either. A cheat then makes the others work 5 to 30 times as much as an honest group does, not 25 to 100 times, and pays a stamp for each device each time.
- *Not modelled:* that stamps for several messages wait for each other. At the slow end 20 messages a minute already take a third of the time that such a phone has for stamps.

### An anchor that remembers

It asks once a day for each tag and each client's anchor. 1 in 100 of the DHT's nodes, share of a group's tags in one heap after 5 / 20 / 100 messages, and lookups for one message after 20:

| | 5 members | 30 | 250 |
|---|---|---|---|
| Forgets | 74 / 96 / 98 %, 8 | 96 / 100 / 100 %, 64 | 85 / 100 / 100 %, 613 |
| Remembers | 38 / 48 / 54 %, 2 | 92 / 100 / 100 %, 40 | 85 / 100 / 100 %, 568 |
| Remembers, an anchor changes every 24 h | 46 / 59 / 74 %, 2 | 93 / 100 / 100 %, 44 | 85 / 100 / 100 %, 579 |
| ..., every 4 h | 63 / 92 / 92 %, 5 | 96 / 100 / 100 %, 56 | 86 / 100 / 100 %, 600 |

- **So it hides no group of 30 or more.** Each helper has another anchor, and each of them asks for the first time. It saves lookups only in a small or very lively group.
- What hides a group is members who know each other's anchors (change 4).
- **How often anchors change: nobody has measured it,** and no document in this repository says it. The friend test could: one line in the log for each change of an anchor.

### What "look again after 1 s" costs

**Nothing.** One message in a group of 250 makes 586 lookups with 1 s and 621 with 5 s. Only a lookup that found nothing is followed by another, whenever that is, and that's 3 in 40.

## What I'd change in the spec

*Orch has decided 2, 3, 5 and the first half of 6. 1 and 4 wait for numbers, which are in the second round.*

1. `GROUP_LOOK_AGAIN` 1 s. It costs no lookups.
2. "Served" after those believed to be on.
3. §1.5 says what happens with fewer than `GROUP_PARTS` believed on *in the group*, and that the whole ring is always cut.
4. Members know each other's anchors from the beginning, readers too. How is open. Remembering at the anchor doesn't replace it.
5. Heads: both sides answer, and they go to members with a recent sign.
6. Anchors keep room for midnight, and an announce starts from the last one's nodes.
7. The numbers: 71 KB for an announce and about 10 GB a day for 2 000 tags (§3.2), MB and not 8 KB at the busiest relay (§1.2), and what the DHT shows (§1.2, §1.6).
8. **G1's targets for 250 members:** 10 / 15 s with 2 contacts and 7 / 10 with 4, for a writer who is anybody. Or they stay, and M5b misses them.
9. Two caps: 96 stamps for one message of somebody else, and in a minute 96 and 8 for each message that came.

None of these takes away a stamp that keeps strangers out, a hold, a signature or a post-quantum part. *3 is paid with more stamps, 4 with bytes, 6 with fewer clients for each anchor. I found no price for 1, 2, 5 and 9.*

## What this can't say

- **It's a model of the rules, not the product's router or engine.** "Take it there" doesn't exist yet. G4 and piece 12 have to show the real thing.
- *Assumed:* a third on, 7 in 10 pairs of contacts with a direct link, lookups that miss by chance (3 of 40, one PC, one day), 3.7 million DHT nodes with 1 in 5 silent, and other clients that look something up once in 10 s at each relay.
- *Left out:* relays that come and go, relays' daily caps, batteries, and what the hellos of a new link add to its 12 datagrams.
- The public DHT wasn't touched, and nothing has run on Windows or a phone.
