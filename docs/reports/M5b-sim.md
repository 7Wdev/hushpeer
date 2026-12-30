# M5b, piece S: groups in `hp-sim`

Cloud helper, 2026-12-30, for review by orch. Against `docs/spec/M5b-groups.md` at 6be4e738. No product code. Run on Linux, release build.

**In short**
- **Speed (G1): 11 of the 12 targets hold as the spec stands,** and all with two small changes, when 1 in 10 is wrongly believed to be on. This program shares no code with `speed.py`, and the two agree to within about a second.
- **In a quiet group it doesn't hold.** After an hour without messages a writer believes 3 or 4 of 499 devices to be on. At the slow end of 2018 it takes 33 s with 2 contacts each and 13 s with 4 (targets 12 and 8).
- **What a relay pays to announce tags is about 5 times the spec's number:** some 10 GB a day for 2 000 tags, not 1.8.
- **The DHT does show something.** Whoever runs 1 in 100 of its nodes has 75 to 94 % of a group's tags in one heap after 5 messages.
- **The 6 h of G3 don't hold** with the heads as written, and do with two small changes.
- **20 groups are possible with 1 relay in 10 devices** (G18), if anchors keep room for midnight. 50 aren't at 1 in 20.

## What was built

| Where | What |
|---|---|
| `crates/hp-sim/src/groups/pass.rs` | One message by §1.5: arcs, sharing over links, "took", "served", second round, stamps, each relay's hold and token bucket (from `hp-wire`), lookups, dials |
| `groups/dht.rs` | What a lookup and an announce cost, by the rules of the DHT library in use |
| `groups/load.rs` | Relays with clients, tags and announces, and midnight |
| `groups/see.rs`, `groups/quiet.rs` | What relays and DHT nodes can tie together; the heads of §5.5 |
| `tests/groups.rs` | 16 tests |
| `spikes/dht-cost/` | Counts what the real library sends, on loopback only |

```
cargo test --release -p hp-sim
hp-sim groups g1|g1b|g1c|g2|g3|g18|dht [--runs N]
```

The seeds are 1 to N, and the same seed gives the same run. Here: G1 200 runs, G1b 100, G2 20 groups, G3 100 runs and 1 000 groups for the heads, G18 5 seeds of 20 000 devices, 200 for the tags of a new client. Each takes a few minutes at most.

## G1: how long a message takes

Seconds until 95 % of those who are on have it, S24 / slow end of 2018, the median run. A third is on, 1 in 10 wrongly believed on, 3 of 40 lookups find nothing.

| | 5 members | 30 members | 250 members |
|---|---|---|---|
| **The spec,** 2 contacts each | 2.8 / 3.2 | 4.6 / 7.5 | 7.8 / 11.5 |
| Target | 3 / 4 | 5 / 7 | 8 / 12 |
| With changes 1 and 2 | 2.8 / 3.2 | 4.4 / 6.2 | 7.0 / 10.9 |
| **The spec,** 4 contacts each | 0.3 / 0.3 | 3.8 / 4.6 | 4.7 / 8.0 |
| Target | 1 / 1 | 4 / 5 | 5 / 8 |
| With changes 1 and 2 | 0.3 / 0.3 | 3.7 / 4.5 | 4.6 / 7.5 |

- *One cell of the spec misses:* 30 members with 2 contacts at the slow end, 7.5 s in place of 7. With the changes it holds.
- Without contacts, 250 members: 13.8 / 21.5 s, with the changes 12.9 / 20.6. There's no target for that.
- If the anchor didn't look again, 0.5 to 1.7 % of 250 with contacts, and 4 to 6 % without, would never get it. `GROUP_LOOK_AGAIN` cures that: 0.0 % in all runs.
- With 3 in 10 wrongly believed on, 250 members: 5.1 / 9.0 s with 4 contacts, 8.5 / 14.7 with 2.

**Change 1: look again after 1 s, not 5 s.** 19 of 20 lookups that find something do so within 0.4 s (`docs/spikes/dht-punch.md`).

**Change 2: say "served" after those believed to be on are through,** not after the second round. At the slow end the second round lasts longer than `GROUP_SERVED_WAIT` (15 s), so the giver shares the arc out again for nothing. Stamps for each device, 250 members: 2.2 to 1.4 with 2 contacts, 1.8 to 1.2 with 4, and the writer's fall from 61 to 24 and from 42 to 21.

### G1b: who is believed to be on

The targets take it that 1 in 10 beliefs is wrong. By the rule itself, *a sign in the last hour*, 250 members, with changes 1 and 2:

| Messages in the hour before | The writer believes on | 2 contacts | 4 contacts | Stamps of the writer |
|---|---|---|---|---|
| 0 | 3 to 4 of 499 | 9.2 / **32.8** | 5.3 / **13.2** | 115 to 139 |
| 8 | 21 to 24 | 8.0 / 13.2 | 6.1 / 8.9 | 15 to 24 |
| 40 | 87 to 91 | 7.3 / 10.9 | 5.1 / 7.9 | 17 to 36 |

- One quiet run in 20 takes 45 / 152 s with 2 contacts.
- **The spec doesn't say what happens with fewer believed on than `GROUP_PARTS`.** I took as many arcs as there are such devices.
- **With exactly one believed on the rule loses the message for everybody.** The one arc is then the whole ring, `from = to`, and that's the empty arc (layouts §2.2). My own first version did just that. The ring has to be cut in two at least. *Piece 3 needs a test for it.*
- **Change 3:** with fewer than `GROUP_PARTS` believed on, cut by all devices and give each arc to one drawn from it. A quiet group then takes 10.8 / 20.1 s with 2 contacts and 6.0 / 10.6 s with 4, and the one run in 20 that was 152 s is 40. *Price:* up to twice the stamps at the slow end, and 1 to 2 s more on an S24. It misses the target still, by less.
- *Tried beside it and not proposed:* a relay that answers "my client is away". It brings 8.6 / 17.3 and 5.8 / 10.1 s. A relay can't tell a group's tag from any other, so whoever knows a tag could test at any moment whether somebody is on (the groups helper).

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
| none | 97 / 100 / 100 % | 7.0 / 10.9 s |
| 1 in 10, as if only a few who write were known | 97 / 100 / 100 % | 6.7 / 10.7 s |
| half | 84 / 98 / 94 % | 6.5 / 10.4 s |
| 9 in 10 | 13 / 6 / 2 % | 6.4 / 10.2 s |

  *Price, not worked out:* 50 B for each anchor in a message, so 100 of its 262 B for two, or an object of its own to everybody whenever anchors change. How often they change hasn't been measured, and that decides it.

## G3: members who do nothing

250 members, with changes 1 and 2.

| | 95 % have it after | Never, by this way |
|---|---|---|
| A contact of the writer takes every arc | 19 to 27 s (target 30) | 0.0 % |
| The same, and it lies that it has served | not reached | 16 % with 4 contacts, 37 % with 2 |
| 1 in 5 takes arcs and does nothing | 9 to 25 s | 0.5 to 2.9 % |
| 1 in 5 does that and lies | 9 to 25 s with 4 contacts, not reached with 2 | 5 to 13 % |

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

## What I'd change in the spec

1. `GROUP_LOOK_AGAIN` 1 s.
2. "Served" after those believed to be on.
3. §1.5 says what happens with fewer than `GROUP_PARTS` believed on, and that the whole ring is always cut.
4. Members know each other's anchors from the beginning, readers too. How is open.
5. Heads: both sides answer, and they go to members with a recent sign.
6. Anchors keep room for midnight, and an announce starts from the last one's nodes.
7. The numbers: 71 KB for an announce and about 10 GB a day for 2 000 tags (§3.2), MB and not 8 KB at the busiest relay (§1.2), and what the DHT shows (§1.2, §1.6).

None of these takes away a stamp, a hold, a signature or a post-quantum part. *1 and 3 are paid with more lookups and stamps, 4 with bytes, 6 with fewer clients for each anchor. I found no price for 2 and 5.*

## What this can't say

- **It's a model of the rules, not the product's router or engine.** "Take it there" doesn't exist yet. G4 and piece 12 have to show the real thing.
- *Assumed:* a third on, 7 in 10 pairs of contacts with a direct link, lookups that miss by chance (3 of 40, one PC, one day), 3.7 million DHT nodes with 1 in 5 silent, and other clients that look something up once in 10 s at each relay.
- *Left out:* relays that come and go, relays' daily caps, batteries, and what the hellos of a new link add to its 12 datagrams.
- The public DHT wasn't touched, and nothing has run on Windows or a phone.
