# M5b, piece 3: passing a message on

2026-12-30, Cloud helper (groups, passing on). Code: `crates/hp-group/src/pass.rs` and `pass/`, on `claude/m5b-pass-on` from `orch/train-5` b6a02ebc. Orch accepted the first version (2d357c42) as the base; this one has its answers (8217466793, 8217531303) in. It builds `docs/spec/M5b-groups.md` §1.5, rules 1 to 6, and layouts §2.2 and §5.4 as far as they say who does what. Nothing calls it yet.

## What it is

`Pass` is one device's part in one group: `step(input, now_ms, rng) -> outputs`, no clock, network, keys or envelopes. The engine tells it what came, by which way and what opened; it says whom to give which envelope with which arc, and when an ack may go.

- **Rule 7 is the engine's and piece 7's.** The outputs hold only "this copy to the own anchor" and "this frame to a device that is linked". The code can't ask for a link to anybody. `GROUP_LOOK_AGAIN` isn't in it either, that's the anchor's.
- **All constants are in `pass/params.rs` and provisional.** They move to `hp-wire`'s `consts.rs` when the pieces are joined.
- **A device goes by its account and its own id.** A device chooses its id, so with that alone somebody could link one that has another member's, and that one would go without messages.
- **Time is when an input came,** not when the engine gets to it (orch, 8205998903), and nothing asks for a regular tick: without an arc under way there is no next one.
- **New for the engine:** `Input::Sessions`, with whom there is a session. Only they can ack.

## Orch's answers, as they are built

| | |
|---|---|
| Limit for one message | After `GROUP_HELP_COPIES` (48) copies for a message that isn't its own a device stops and says nothing. It takes no more arcs of it |
| Limit for a minute | `GROUP_HELP_RATE`, **240 stamps for others**. Beyond it no arc is taken, and what is taken already waits. Own messages count for neither limit |
| Few believed on | With fewer than `GROUP_PARTS` the arcs are cut by all who can ack, and one is drawn from each. Such a copy has mailbox tags |
| Arc life | 5 min |
| "Served" for each part | Told on at once, also for others' parts. After 15 s the giver takes back only what is open. A part that says nothing new is dropped, so a flood of them goes no further |
| When a part is done | Once those believed on are through. *One addition:* whoever has no session with us can't be told on from off, so their copies count too, until they have left |
| `Took` | 1, 2 and 3 as in the layouts' fourth draft |
| No ack in 4.5 s | The device counts as off and gets a copy with mailbox tags in the second round |

**Two things that weren't asked for, since the limits don't work without them**
- **For others, the message with the fewest copies made comes first.** Without that the attacked messages hold up all: at the slow end of 2018 the honest ones took 120 s in place of 20 while every second message was attacked. With it, 22 s.
- **No arc for relays has more than 24 devices in it** (`GROUP_ARC_DEVICES`), so a slow phone cuts 499 devices into 21 arcs and not 8. A helper that has a session with the group's few writers alone serves its arc by itself, and 62 devices are more than 48 copies: 14 % went without. Now nobody does, and the times are the same (20.0 s in place of 19).

## Why 240

Stamps that one device makes for others in its worst minute, 250 members, S24. The slow end of 2018 can't make more than 156.

| | Busiest device, middle run / worst |
|---|---|
| 10 messages a minute | 165 / 213 |
| 20 messages a minute, no limits | 250 / 297 |
| 20 messages a minute, 240 | 227 / 233, and the same times |
| 10 a minute and only 10 devices ever write, no limits | 433 / 524 |
| The same with 240 | 240, 8.1 s in place of 7.9, 0.04 % left out in place of 0.07 |

With 120, honest messages take up to twice as long while others are attacked, since an honest helper's minute is used up sooner.

## The attack and a quiet group

**The attack:** a member sends somebody's message to all, each time with nearly the whole ring.

| | Before | Now |
|---|---|---|
| Stamps for each device and message, 250 members | 19 to 109 | **16 to 17** |
| Every second message attacked, 15 a minute: most stamps in a minute, S24 / slow | | 240 / 156 |
| Time of the honest ones, no contacts, S24 / slow | 11.6 / 20.0 s without an attack | 16.8 / 22.1 s, nobody left out |

**A quiet group,** 250 members. After an hour without messages a writer knows of its links alone that they are on:

| Contacts for each member | 95 % after, S24 / slow | One in 20 | Left out |
|---|---|---|---|
| 0 | 33.7 / 46.4 s | 48 / 61 s | 0 |
| 2 | 11.3 / 18.2 s | 24 / 38 s | 0.3 / 0.1 % |
| 4 | 5.0 / 10.0 s | 12 / 18 s | 0.05 / 0 % |

Piece S had 10.8 / 20.1 and 6.0 / 10.6 s for 2 and 4 contacts with the same change. *So the two agree, and G1's target (8 / 12 and 5 / 8 s) is still missed in a quiet group,* but for 4 contacts on an S24. "Left out" is what the 48 copies cost there: a helper that has to guess uses up its copies on devices that are off. §5.5 finds the rest. With 8 messages in the hour before it's between the two, and up to 0.4 % are left out.

## Tests

63 tests, and four tables that are run by hand (`cargo test --release -p hp-group tests::table -- --ignored --nocapture`, some minutes; `ONLY=clock` does single rows of the faults). The driver runs a `Pass` for each device, with the drawn times of `docs/reports/group-models/speed.py`. **It is no `hp-sim`:** relays, stamps and lookups are times out of a hat, and nothing is sealed.

250 members, 200 runs each, 1 in 10 wrongly believed to be on or off. Seconds until 95 % of those who are on have the message:

| Contacts for each member | S24 / slow end of 2018 | `speed.py` | Stamps for each device |
|---|---|---|---|
| 0 | 11.6 / 20.0 | 11.6 / 18.6 | 1.10 / 1.15 |
| 2 | 6.0 / 9.4 | 6.0 / 9.7 | 1.19 / 1.14 |
| 4 | 4.0 / 6.8 | 3.9 / 6.9 | 1.13 / 1.12 |
| 7 | 1.0 / 1.0 | 1.8 / 2.5 | 1.08 / 1.09 |

*More stamps than in the first version (1.0 to 1.2)* where a copy without mailbox tags wasn't acked and a second one follows. At most 0.02 % were left out, with 3 in 10 wrongly believed 0.04 %.

| | 95 % after, s | Left out | Stamps for each device, before |
|---|---|---|---|
| 1 in 10 say nothing, 4 contacts | 4.4 / 7.9 | 0.02 % | 1.2 / 1.2, 1.0 / 1.2 |
| 1 in 20 take their part and do nothing, 4 contacts | 4.3 / 7.7 | 0.1 / 0.3 % | **1.2 / 1.2**, 1.4 / 1.7 |
| **The same without contacts** | 15.3 / 25.7 | **4.8 / 4.6 %** | 1.1 / 1.1, 1.0 / 1.0 |
| 1 in 5 do that, 4 contacts | 17.4 / 20.0 | 0.6 / 1.5 % | 1.2 / 1.3, 1.6 / 1.9 |
| 1 in 20 say "served" as well, 4 contacts | 4.2 / 7.5 | 1.1 / 1.5 % | 1.1 / 1.0, 0.9 / 1.0 |
| One contact of the writer takes everything (G3) | 6.2 / 9.2 | 0.01 % | 1.2 / 1.2, 1.3 / 1.5 |
| 3 of 40 lookups find nothing, 4 contacts | 4.2 / 7.3 | 0 | 1.2 / 1.2, 1.0 / 1.2 |
| 2 % of the `Flow` frames are lost, 4 contacts | 4.0 / 7.0 | 0 | 1.2 / 1.1, 1.0 / 1.1 |
| The writer's clock is 70 s behind, no contacts | 11.6 / 20.0 | 0 | 1.1 / 1.2, *it took 46 to 150 s* |

**The third row was so in the first version too (4.3 / 7.9 %), and that report didn't say it.** An arc that goes by way of relays is only acked, never "served", so nobody notices a helper that acks and does nothing. §5.5 is all that helps there.

## What is open

1. **A busy group in which few write.** By §5.3 only writers have sessions with all, so a helper can ask nobody but them, and they carry all: with 10 writers, 10 messages a minute and 2 contacts, slow phones take 45 s, one message in 20 takes 163 s, and 0.4 % go without. *It is as it was, only seen now.* A way for a reader to ack a helper that it has no session with would cure it. I have none that keeps rule 4, where no third member can clear away others' copies.
2. **An idle helper without links** (the third row above).
3. **"Served" for each part costs frames:** 300 to 1 200 for a message in all of a group of 250, so 1 to 2 for each device, and up to 56 000 under attack. For piece 7, with the limit of 4 `Flow` frames a second (M3 §6.7).
4. An envelope that doesn't open has no `sent_ms`. The code counts its 5 min from when it came.

## Not done

No `hp-sim`, no real link, no phone. The driver has no chains. No full gate: the crate's own tests in debug and release, clippy for it, and the privacy check, on Linux.
