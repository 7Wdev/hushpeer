# M5b, piece 3: passing a message on

2026-12-30, Cloud helper (groups, passing on). Code: `crates/hp-group/src/pass.rs` and `pass/`, on `claude/m5b-pass-on` from `orch/train-5` b6a02ebc. It builds `docs/spec/M5b-groups.md` §1.5, rules 1 to 6 (seventh draft, 6be4e738), and layouts §2.2 and §5.4 as far as they say who does what. Nothing calls it yet.

## What it is

`Pass` is one device's part in one group: `step(input, now_ms, rng) -> outputs`, no clock, network, keys or envelopes. The engine tells it what came, by which way and what opened; it says whom to give which envelope with which arc, and when an ack may go.

- **Rule 7 is the engine's and piece 7's.** The outputs hold only "this copy to the own anchor" and "this frame to a device that is linked". The code can't ask for a link to anybody.
- `GROUP_LOOK_AGAIN` isn't in it either, that's the anchor's.
- **All constants are in `pass/params.rs` and provisional.** They move to `hp-wire`'s `consts.rs` when the pieces are joined.
- **A device goes by its account and its own id,** as in the layouts' third draft (not public yet as of this report). A device chooses its id, so with that alone somebody could link one that has another member's, and that one would go without messages.
- **Time is when an input came,** not when the engine gets to it (orch, 8205998903), and nothing asks for a regular tick: without an arc under way there is no next one.
- One copy is stamped at a time, so that what comes to be known meanwhile still saves a stamp.

## Tests

51 tests, and two tables that are run by hand (`cargo test --release -p hp-group tests::table -- --ignored --nocapture`, under a minute). The driver runs a `Pass` for each device, with the drawn times of `docs/reports/group-models/speed.py`. **It is no `hp-sim`:** relays, stamps and lookups are times out of a hat, and nothing is sealed.

250 members, 200 runs each, 1 in 10 wrongly believed to be on or off. Seconds until 95 % of those who are on have the message:

| Contacts for each member | S24 / slow end of 2018 | `speed.py` | Stamps for each device |
|---|---|---|---|
| 0 | 11.7 / 19.3 | 11.6 / 18.6 | 1.04 / 1.09 |
| 2 | 5.9 / 9.3 | 6.0 / 9.7 | 1.02 / 1.19 |
| 4 | 3.9 / 6.5 | 3.9 / 6.9 | 1.01 / 1.09 |
| 7 | 0.9 / 1.0 | 1.8 / 2.5 | 1.00 / 1.02 |

*With 7 contacts* the two differ. Probably that's the edge: about 1 in 20 has no link then, so the 95 % fall now on somebody with one and now on somebody without. I haven't looked further.

Nobody who was on was left out in any of these runs, nor with 3 in 10 wrongly believed.

| 4 contacts for each member | 95 % after, s | Left out | Stamps for each device |
|---|---|---|---|
| 1 in 10 say nothing | 4.2 / 7.6 | 0 | 1.0 / 1.2 |
| 1 in 20 take their part and do nothing | 4.2 / 7.4 | 0.1 / 0.2 % | **1.4 / 1.7** |
| 1 in 5 do that | 17.7 / 20.8 | 0.7 / 1.2 % | 1.6 / 1.9 |
| 1 in 20 say "served" as well | 4.2 / 7.4 | 1.2 / 1.4 % | 0.9 / 1.0 |
| One contact of the writer takes everything (G3) | 6.2 / 10.2 | 0 | 1.3 / 1.5 |
| 3 of 40 lookups find nothing | 4.1 / 7.2 | 0.01 % | 1.0 / 1.2 |
| 2 % of the `Flow` frames are lost | 3.9 / 6.6 | 0 | 1.0 / 1.1 |

**Three faults that the driver found in this code, each with a test now**
- A gives an arc to B, B a part to C, C a part of that to A. The code took it for served, since A had had it once: 0.5 to 2 % went without.
- Three linked devices gave each other an old message for ever. The engine now says whether an envelope is new.
- An ack for an arc that came late told a writer whose clock is behind that all was well (point 3 below).

Piece S's trap has a test: with one device believed to be on, its arc is the ring without the writer's own place, never `from = to`.

## What the text leaves open

*None of it is settled in the code beyond what is said here.*

**1. Arcs can be used as a weapon.** Nobody signs an arc. A member takes anybody's message and sends it to all, each time with nearly the whole ring. Everybody then makes **19 to 109 stamps in place of 1,** within the minute that an arc is good for. The cheat pays one stamp for each device. `GROUP_RATE` counts the writer, who has done nothing.
- *Tried, and worse:* refusing arcs beyond 48 stamps for one message. The givers then serve them, and it's 110 to 159.
- *Tried, and better:* after 48 copies for one message that isn't its own a device stops, and says nothing. That makes 16 stamps on average, and with 24 copies 8. Honest groups lose next to nothing at 48 (0.05 % left out at most), and up to 1.4 % at 24. *Tried together with point 4's cure.* But it needs point 2 cured first: if quiet members know of 10 devices only, 0 to 13 % go without.

**2. Who is on?** "It acknowledged something in the last hour" needs a session, and by §5.3 only writers have one with everybody. A quiet member knows of the writers alone. With 10 devices that write, the slow end of 2018 takes 32 s in place of 19 without contacts, and these 10 make up to 74 stamps for one message. *Piece S found the same from another side: a quiet group is slow.* Its cure, to cut by all devices and draw a helper for each arc, fits here in a few lines.

**3. A clock that is behind.** An arc is good for 60 s after `sent_ms`. A writer whose clock is 70 s behind sends nothing but late arcs. With an ack for them 85 to 95 % went without the message if nobody had contacts, and the writer didn't know. *In the code now:* a late arc isn't acked for 9 s, so the giver goes on and in the end serves all 499 itself: 46 to 150 s, and nobody is left out. *Better:* 5 min in place of 60 s. The price is that somebody who comes on within these 5 min serves an arc that others have served.

**4. Waits inside waits.** A gives to B, B to C, and C does nothing. B notices after 15 s, and so does A, which then gives away all of B's arc, though B is at work. That is where the 1.4 to 1.7 stamps come from.
- *Tried:* B says "served" for each part as soon as it's done, and for C's parts too. `Served` has `from` and `to` already, so nothing changes on the wire. 1.1 / 1.3 stamps, and the same times.
- *Piece S proposes "served" after those believed on, not after the second round.* Both go together.

**5. "Took it: no" says two things:** "I'm paused, but I have the message", and "I can't open it". The giver has to assume the second and sends a bundle. A third value, 2 for "I have it and serve nobody", would save that stamp.

**6. Small**
- An envelope that doesn't open has no `sent_ms`. The code counts its 60 s from when it came.
- `GROUP_RATE` counts messages. The code counts the parts of one message once, and each control object (`seq` 0) as one.
- What a giver does with the number in "served" isn't said. The code adds them up and passes them on.
- Copies have `seems_on`, for the mailbox tags of rule 3. In a 1:1 chat every bundle has them. If only the second round does, somebody wrongly believed to be on gets nothing at a mailbox.
- `Flow` frames are limited to 4 a second for each link once 32 have come (M3 §6.7). Rule 1 and the arcs of a lively group need more. For piece 7.

## Not done

No `hp-sim`, no real link, no phone. The driver has one message at a time and no chains. No full gate: the crate's own tests in debug and release, clippy for it, and the privacy check, on Linux. The trials of points 1 and 4 aren't in the branch.
