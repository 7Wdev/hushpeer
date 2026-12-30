# M5b, piece 3: passing a message on

2026-12-30, Cloud helper (groups, passing on). Code: `crates/hp-group/src/pass.rs` and `pass/`, on `claude/m5b-pass-on` from `orch/train-5` b6a02ebc. Orch accepted the first version (2d357c42) as the base; this one has its answers (8217466793, 8217531303, 8219585102) in. It builds `docs/spec/M5b-groups.md` §1.5, rules 1 to 6, and layouts §2.2 and §5.4 as far as they say who does what. Nothing calls it yet.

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
| Limit for one message | After `GROUP_HELP_COPIES` (**96**) copies for a message that isn't its own a device stops and says nothing. It takes no more arcs of it |
| Limit for a minute | `GROUP_HELP_RATE`, **96 stamps for others, and `GROUP_HELP_MORE`, 8 more for each message** whose arc it has taken in that minute. Beyond it no arc is taken, and what is taken already waits. Own messages count for neither limit |
| Few believed on | With fewer than `GROUP_PARTS` *in the whole group* the arcs are cut by all who can ack, and one is drawn from each. Such a copy has mailbox tags. **Asked once for each message:** its own acks would else make a quiet group look like a lively one after the first few, and a slow writer then sent 250 copies itself (88 s in place of 47) |
| Arc life | 5 min |
| "Served" for each part | Told on at once, also for others' parts. After 15 s the giver takes back only what is open. A part that says nothing new is dropped, so a flood of them goes no further |
| When a part is done | Once those believed on are through. *One addition:* whoever has no session with us can't be told on from off, so their copies count too, until they have left |
| `Took` | 1, 2 and 3 as in the layouts' fourth draft |
| No ack in 4.5 s | The device counts as off and gets a copy with mailbox tags in the second round |

**Why 96 for one message:** orch's test was whether 48 costs a quiet group nothing, with arcs of 24 devices. It does cost something: 0.40 % of 250 members with 2 contacts go without (S24), and it takes 20 s in place of 16. With 96 it's 0.02 %.

**Three things that weren't asked for**
- **For others, the message with the fewest copies made comes first.** Without that the attacked messages hold up all: at the slow end of 2018 the honest ones took 120 s in place of 20 while every second message was attacked. With it, 21 s.
- **No arc for relays has more than 24 devices in it** (`GROUP_ARC_DEVICES`), so a slow phone cuts 499 devices into 21 arcs and not 8.
- **Whoever knows few asks nobody, and takes a small part of an arc.** See "Only 10 write".

## Times

**Anybody who is on writes now, as in piece S since 8219553674.** Before it was always the first member, who has the most contacts. So yes, this table changes as well. 250 members, 200 runs each, 1 in 10 wrongly believed to be on or off. Seconds until 95 % of those who are on have the message, S24 / slow end of 2018:

| Contacts for each member | Middle run | One in 20 | Orch's new target | The first member writes (old table) |
|---|---|---|---|---|
| 0 | 11.6 / 19.1 | 15 / 23 | | 11.6 / 20.0 |
| 2 | **7.3 / 11.9** | 10 / 17 | 10 / 15 | 6.0 / 9.4 |
| 4 | **5.1 / 8.1** | 7 / 13 | 7 / 10 | 4.0 / 6.8 |

Nobody was left out, and each device makes 1.1 stamps. The new targets hold.

**A quiet group:** after an hour without messages a writer knows of its links alone that they are on.

| Contacts | Middle run | One in 20 | Left out |
|---|---|---|---|
| 0 | 33.0 / 47.1 | 44 / 65 | 0 |
| 2 | 16.3 / 26.5 | 29 / 41 | 0.02 / 0 % |
| 4 | 7.7 / 14.1 | 18 / 27 | 0 |

Piece S has 18 / 30 and 9 / 15 s for 2 and 4 contacts, so the two agree.

## The limit for a minute

- **It costs a lively group nothing.** 250 members, 2 contacts: 7.6 / 14.3 s at 20 messages a minute, and at 60 a minute 7.7 s on an S24, with the limit and without. The busiest device makes up to 446 stamps in a minute then.
- **It did cost a group in which few write:** 19.6 s in place of 9.5 on an S24 with 10 messages a minute. The next section cures that.

## Only 10 write

By §5.3 only writers have sessions with all, so a reader could ask nobody but them for help. Each link that got an arc went to them, and they carried the group.

**Orch's idea, sessions with 8 members drawn at random, doesn't help here.** With 10 messages a minute and 2 contacts, S24 / slow, no limit for a minute: 9.5 / 37.8 s without them, 8.6 / 52.8 with 8, 8.6 / 19.2 with 16. The runs differ a lot, 8 of each. A reader then knows some 26 of 499, and asks them again and again.

**What helps: such a reader asks nobody.** Whoever has a session with fewer than 1 in 8 of the others (`GROUP_ASK_SHARE`) serves 24 devices by itself, shares with its own links, and answers an arc with `Took` for *the first part of it.* `Took` has `from` and `to` already, so nothing changes on the wire. The giver gives the rest to others at once, and in the end the writer does, who has sessions with all.

| 250 members, 10 write, 2 contacts, S24 / slow | Before | Now |
|---|---|---|
| One message | 8.1 / 18.4 s | 6.4 / 13.6 s |
| 10 a minute | 19.6 / 37.8 s | 8.2 / 29.9 s |

*The last number stays:* three or four slow phones that write all 10 messages make 26 to 43 stamps, 10 to 16 s, for each of their own. That's their own work and no hub's.

## The attack

A member sends somebody's message to all, each time with nearly the whole ring.

- **19 to 32 stamps for each device and message,** with 48 for a message 16 to 17, before any limit 19 to 109.
- **Every second message attacked, 15 a minute, no contacts:** the honest ones take 22 / 21 s in place of 11.6 / 19.1, and nobody is left out. The most stamps in a minute are 208 / 156.

## A helper that takes an arc by relay and does nothing

1 in 20 of them: **4.7 / 4.5 %** go without if nobody has contacts, 0.8 / 1.1 % with 2, 0.3 / 0.5 % with 4. 1 in 5: 18 / 19 % without contacts.

**How long until §5.5 heals it (calculated, not simulated):** somebody who lacks a message learns it from the next message, or by a head: its own two every 6 h, or one of others that reaches it. 95 % have the message, and each head finds one of them.

| Messages an hour in the group | 0 | 1 | 2 | 4 | 10 |
|---|---|---|---|---|---|
| Middle one waits | 82 min | 28 min | 17 min | 9 min | 4 min |
| One in 20 | 4.7 h | 2 h | 72 min | 40 min | 17 min |

**So with fewer than 4 messages an hour it's more than orch's 10 min, and the ack has to say more.** *Tried, and not in the branch:* **a second ack when the arc is served.** It costs no stamp. The giver waits 15 s for it and then gives the arc to another device. With 1 in 20 idle nobody is left out any more (0.00 % with 0 and 2 contacts), with 1 in 5 neither, in 29 / 38 s, and 0.05 % in a quiet group. Where all is well the times stay the same. At 20 messages a minute with 1 in 20 idle it's 1.3 % in place of 5.2. A cheat who acks twice and does nothing is as before.

## Tests

67 tests, and tables that are run by hand (`cargo test --release -p hp-group tests::table -- --ignored --nocapture`, some minutes; `ONLY=clock` does single rows of the faults, and `row_by_hand` one row by the environment). The driver runs a `Pass` for each device, with the drawn times of `docs/reports/group-models/speed.py`. **It is no `hp-sim`:** relays, stamps and lookups are times out of a hat, and nothing is sealed.

| 250 members, 4 contacts, S24 / slow | 95 % after, s | Left out | Stamps for each device |
|---|---|---|---|
| 1 in 10 say nothing | 5.6 / 9.6 | 0 | 1.1 / 1.2 |
| 1 in 20 take their part and do nothing | 6.0 / 9.3 | 0.3 / 0.5 % | 1.1 / 1.1 |
| 1 in 5 do that | 17.9 / 22.5 | 1.7 / 2.7 % | 1.1 / 1.1 |
| 1 in 20 say "served" as well | 5.9 / 9.2 | 1.2 / 1.7 % | 1.0 / 1.0 |
| One contact of the writer takes everything (G3) | 10.1 / 17.2 | 0.01 % | 1.1 / 1.2 |
| 3 of 40 lookups find nothing | 5.8 / 8.9 | 0 | 1.2 / 1.2 |
| 2 % of the `Flow` frames are lost | 5.2 / 8.3 | 0 | 1.1 / 1.1 |
| The writer's clock is 70 s behind | 5.1 / 8.1 | 0 | 1.1 / 1.1 |

## What is open

1. **The second ack** (above), for orch. It changes rule 4 and the engine, and not the layouts of groups.
2. **"Served" for each part costs frames:** 150 to 800 for a message in all of a group of 250, up to 57 000 under attack. For piece 7, with the limit of 4 `Flow` frames a second (M3 §6.7).
3. An envelope that doesn't open has no `sent_ms`. The code counts its 5 min from when it came.

## Not done

No `hp-sim`, no real link, no phone. The driver has no chains and no heads. No full gate: the crate's own tests in debug and release, clippy for it, and the privacy check, on Linux.
